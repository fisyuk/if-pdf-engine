//! The compared side: the engine colour proof (`ifpdf -difPDFProof`; before it — the preview of
//! the product binary) or ready files in the format `dir` (R6).
//!
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::classes::stream::{Head, Rows};
use crate::inks::{self, PROCESS};
use crate::read::{self, PngImage, ReadError, ReadErrorKind};
use crate::recipe::{Annots, Device, PageBox};
use crate::smooth::Smooth;
use crate::{Bits, Composite, Input, Plane, Recipe, Rendered, Samples, hex};

/// The compared side: a render of a page by a recipe.
pub trait Side: Sync {
    fn name(&self) -> String;
    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal>;

    /// Render with the 'smooth colour' mask: the mask is of the raster size. By default there is
    /// no mask: the comparison is as in `compare`.
    fn render_smooth(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<Smooth>), Refusal> {
        self.render(input, page, recipe)
            .map(|rendered| (rendered, None))
    }

    /// Render with a mask and the 'by the standard' count ([`ByStandard`]): objects drawn by the
    /// standard where gs does otherwise — those that have a rule of the gs mode, and their kinds.
    /// A count greater than 0 on a page not equal to the reference leads to a comparison of the
    /// render in the gs mode ([`Side::render_gs_mode`]). By default — 0, no kinds.
    ///
    fn render_standard(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Result<(Rendered, Option<Smooth>, ByStandard), Refusal> {
        self.render_smooth(input, page, recipe)
            .map(|(rendered, smooth)| (rendered, smooth, ByStandard::default()))
    }

    /// Render in the gs mode: where the side draws by the standard and gs otherwise — the gs rule.
    /// The result 'by the standard' ([`crate::Verdict::Standard`]) — only if this render is
    /// byte-equal to the reference; otherwise — the result of its comparison. `None` — the side has
    /// no mode (the default).
    fn render_gs_mode(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
    ) -> Option<Result<(Rendered, Option<Smooth>), Refusal>> {
        let _ = (input, page, recipe);
        None
    }

    /// The size of a page P that gs fits to the format of its table and the side does not
    /// (ISO 32000-1 Table 30, §14.11.2). For a page not equal to the reference the stand builds a
    /// twin reference — the same recipe with [`crate::Recipe::media`] = P, where gs does not fit:
    /// equal to the render of the side — the result 'by the standard', otherwise — the result of
    /// the comparison with the twin. `None` — no fitting (the default).
    ///
    fn gs_media(&self, input: &Input, page: u32, recipe: &Recipe) -> Option<crate::Media> {
        let _ = (input, page, recipe);
        None
    }

    /// Size of the page raster in pixels by the geometry of the side — before gs: by it the stand
    /// chooses the reference frame and estimates the gs peak. `None` — the side does not know
    /// (the default): the frame is by dpi.
    fn page_pixels(&self, input: &Input, page: u32, recipe: &Recipe) -> Option<(u32, u32)> {
        let _ = (input, page, recipe);
        None
    }

    /// Settings of the side from the keys of the stand: the render memory limit. By default the
    /// side takes none.
    fn configure(&self, config: &SideConfig) {
        let _ = config;
    }

    /// Own settings of the side that change the result (rollback of the rules
    /// `PDFE_STAND_ROLLBACK`): 'name → value' into the header of the per-line results and into
    /// `report.json`. By default — none.
    fn settings(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// The side renders `recipe` in passes ([`Side::render_stream`]) and the stand reads the
    /// reference by rows. By default it does not: the stand compares whole pages.
    ///
    fn streams(&self, recipe: &Recipe) -> bool {
        let _ = recipe;
        false
    }

    /// Render a page in passes into `sink`: [`Sink::head`] first, then per pass
    /// [`Sink::rows`] in row order with the plates, the 8-bit composite (`tiffsep`) and the
    /// mask. An `Err` of the sink stops the render: [`Stopped::Sink`]. `repeat`: a
    /// re-comparison of the same page (no remembered output). [`Mode::Standard`] renders as
    /// [`Side::render_standard`], [`Mode::Gs`] as [`Side::render_gs_mode`]. `None`: no
    /// stream in this mode (the default).
    fn render_stream(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        mode: Mode,
        repeat: bool,
        sink: &mut dyn Sink,
    ) -> Option<Result<StreamEnd, Stopped>> {
        let _ = (input, page, recipe, mode, repeat, sink);
        None
    }
}

/// What a side stream renders.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// By the standard: the mask and the "by standard" count.
    Standard,
    /// By the rules of the gs mode.
    Gs,
}

/// The sink stopped the stream; the reason stays with the sink.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stop;

/// Receiver of a side stream ([`Side::render_stream`]).
pub trait Sink {
    /// Width, height, bits and plate names in plate order; the first call.
    fn head(&mut self, head: Head) -> Result<(), Stop>;
    /// Rows `y0..y0 + rows.rows` of the plates, the composite and the mask.
    fn rows(&mut self, y0: u32, rows: &Rows<'_>) -> Result<(), Stop>;
}

/// End of a side stream.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StreamEnd {
    /// The "by standard" count ([`Mode::Standard`]; default in [`Mode::Gs`]).
    pub by_standard: ByStandard,
    /// `psdcmyk16`: the shared free-slot buffer had ink. With unnamed plates in the head
    /// and no ink the stand repeats the comparison without them (E3).
    pub shared_ink: bool,
}

/// Why a side stream ended early.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Stopped {
    Refused(Refusal),
    /// The sink returned `Err`.
    Sink,
}

/// Push a whole page into `sink` in passes of `passes()` rows (at least 1): the stream of a
/// side that renders whole pages.
pub fn push_whole(
    rendered: &Rendered,
    smooth: Option<&Smooth>,
    passes: &mut dyn FnMut() -> u32,
    sink: &mut dyn Sink,
) -> Result<(), Stop> {
    sink.head(Head {
        width: rendered.width,
        height: rendered.height,
        bits: rendered.bits,
        names: rendered.plates.iter().map(|p| p.name.clone()).collect(),
        composite: rendered.composite.is_some(),
        mask: smooth.is_some(),
    })?;
    let w = rendered.width as usize;
    let mut y = 0;
    while y < rendered.height {
        let n = passes().clamp(1, rendered.height - y);
        let (a, b) = (y as usize * w, (y + n) as usize * w);
        let plates: Vec<Samples> = rendered
            .plates
            .iter()
            .map(|p| match &p.ink {
                Samples::U8(v) => Samples::U8(v.get(a..b).unwrap_or_default().to_vec()),
                Samples::U16(v) => Samples::U16(v.get(a..b).unwrap_or_default().to_vec()),
            })
            .collect();
        let rows = Rows {
            rows: n,
            plates: &plates,
            composite: rendered
                .composite
                .as_ref()
                .map(|c| c.cmyk.get(a * 4..b * 4).unwrap_or_default()),
            mask: smooth.map(|m| m.sources.get(a..b).unwrap_or_default()),
        };
        sink.rows(y, &rows)?;
        y += n;
    }
    Ok(())
}

/// Settings of the side from the keys of the stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SideConfig {
    /// Memory limit of the side render, bytes (`--side-memory`).
    pub memory: u64,
    /// Render threads of the side: cores / `--jobs`, not less than 1. The output does not
    /// depend on it.
    pub threads: usize,
}

/// The 'by the standard' count of the side ([`Side::render_standard`]): the gate of the comparison
/// in the gs mode.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ByStandard {
    /// Objects drawn by the standard where gs does otherwise, for the kinds with a rule of the gs
    /// mode; 0 — no gate.
    pub count: u64,
    /// Kinds that opened the gate, as short side codes (`stroke`, …): into the report for the
    /// result 'by the standard' ([`crate::run::DpiResult::gate`]).
    pub kinds: Vec<String>,
    /// Notes of the render about substituting a non-embedded simple font outside the map — by flags
    /// or a gs alias (the notes are collapsed by text, their number per page is limited): the
    /// report line 'text by substitution'; does not change the result. 0 — none or the side does
    /// not count.
    pub substituted: u64,
    /// Bytes of the TTF with which the side substituted a non-embedded CID font on the page: for a
    /// page not equal to the reference the stand builds a twin reference — gs with the same TTF
    /// (`-sCIDFSubstFont`); equal to the render of the side — the result 'by decision'. `None` —
    /// there was no CID substitution or the side does not keep it.
    pub cid_font: Option<Arc<[u8]>>,
    /// Names of the substituted CID fonts (without `/`) — into the report for the result 'by
    /// decision'.
    pub cid_fonts: Vec<String>,
    /// Symbol fonts with which the side substituted the non-embedded `Symbol` and `ZapfDingbats` on
    /// the page: the map name and the bytes of the same Type 1 program, without repeats. For a page
    /// not equal to the reference the stand builds a twin reference — gs with these programs in the
    /// map ([`crate::Recipe::symbol_fonts`]); equal — the result 'by decision'. Empty — there was
    /// no substitution or the side does not keep it.
    pub symbol_fonts: Vec<crate::fonts::SymbolFont>,
}

/// Refusal of the side.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refusal {
    pub kind: RefusalKind,
    /// Code (`side.kind`, `preview.limit`…) or the reason 'not ready'.
    pub reason: String,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefusalKind {
    /// Not ready by the decision of 2026-11-27 ('A page with what the render cannot do yet').
    NotReady,
    Failed,
}

fn failed(reason: &str, detail: impl Into<String>) -> Refusal {
    Refusal {
        kind: RefusalKind::Failed,
        reason: reason.to_string(),
        detail: detail.into(),
    }
}

fn from_read(error: ReadError) -> Refusal {
    let reason = match error.kind {
        ReadErrorKind::Alpha => "side.alpha",
        ReadErrorKind::Limit => "side.limit",
        ReadErrorKind::Unsupported => "side.format",
        ReadErrorKind::Unreadable => "side.unreadable",
    };
    failed(reason, error.message)
}

/// RGB raster from the PNG of the side.
fn rgb_rendered(image: PngImage) -> Result<Rendered, Refusal> {
    image
        .into_rgb()
        .ok_or_else(|| failed("side.format", "the side PNG is gray, but RGB is needed"))
}

// ---------- preview ----------

/// Engine colour proof through its binary: `ifpdf -q -sDEVICE=png16m -difPDFProof -dFirstPage=N
/// -dLastPage=N -r<dpi> [-dUse<Box>Box] [-dShowAnnots=false] -dTextAlphaBits=<aa>
/// -dGraphicsAlphaBits=<aa> -o p.png <input>`. The colour proof gives RGB: the recipe is `png16m`
/// (with `simulate` or without: overprint is simulated always) and the profiles of the set (it
/// converts colour with the engine's embedded set — the same files as
/// `crates/ifpdf-color/profiles/gsref.txt`). The refusal `render.not_ready` — 'not ready' with the
/// text of the refusal, the others — a side refusal with a code.
pub struct Preview {
    /// The binary `ifpdf`.
    pub engine: PathBuf,
    /// Directory for the temporary directories of a call (`<cache>/tmp`).
    pub scratch: PathBuf,
    pub timeout: Duration,
    pub max_pixels: u64,
    counter: AtomicU64,
}

impl Preview {
    pub fn new(engine: PathBuf, scratch: PathBuf, timeout: Duration, max_pixels: u64) -> Self {
        Self {
            engine,
            scratch,
            timeout,
            max_pixels,
            counter: AtomicU64::new(0),
        }
    }

    /// Engine arguments by recipe and page, the input last: `-dUse<Box>Box` — for any box except
    /// `media`; `-dShowAnnots=false` — with `annots none`; both AlphaBits — always, the `aa` value
    /// of the recipe (the default depends on the device).
    pub fn args(page: u32, recipe: &Recipe, input: &Path) -> Vec<std::ffi::OsString> {
        let mut args: Vec<std::ffi::OsString> = vec![
            "-q".into(),
            "-sDEVICE=png16m".into(),
            "-difPDFProof".into(),
            format!("-dFirstPage={page}").into(),
            format!("-dLastPage={page}").into(),
            format!("-r{}", recipe.dpi).into(),
        ];
        let page_box = match recipe.page_box {
            PageBox::Media => None,
            PageBox::Crop => Some("Crop"),
            PageBox::Trim => Some("Trim"),
            PageBox::Bleed => Some("Bleed"),
            PageBox::Art => Some("Art"),
        };
        if let Some(name) = page_box {
            args.push(format!("-dUse{name}Box").into());
        }
        if recipe.annots == Annots::None {
            args.push("-dShowAnnots=false".into());
        }
        args.push(format!("-dTextAlphaBits={}", recipe.aa).into());
        args.push(format!("-dGraphicsAlphaBits={}", recipe.aa).into());
        args.extend(["-o".into(), "p.png".into(), input.as_os_str().to_owned()]);
        args
    }

    /// The call command in the directory `dir`: the engine and the input are absolute (the paths of
    /// the list may be relative), the working directory is `dir` (there is no `%` in the output
    /// name), without `GS_OPTIONS` and `GS_DEVICE` (the engine reads them); stdin is empty, stdout
    /// and stderr go to the files `dir/stdout`, `dir/stderr` (a pipe without draining would hang
    /// the call). The PNG is `dir/p.png`.
    pub fn command(
        engine: &Path,
        input: &Path,
        page: u32,
        recipe: &Recipe,
        dir: &Path,
    ) -> std::io::Result<Command> {
        let engine = std::path::absolute(engine)?;
        let input = std::path::absolute(input)?;
        let mut command = Command::new(engine);
        command
            .args(Self::args(page, recipe, &input))
            .current_dir(dir)
            .env_remove("GS_OPTIONS")
            .env_remove("GS_DEVICE")
            .stdin(Stdio::null())
            .stdout(File::create(dir.join("stdout"))?)
            .stderr(File::create(dir.join("stderr"))?);
        Ok(command)
    }

    /// A refusal by the last line of the engine stderr `Error: <code>: <text>`: `render.not_ready`
    /// — 'not ready' with the text, the others — a side refusal with the code; no line —
    /// `side.exit`. The prefix `<input>: page N: ` of the call is removed from the 'not ready' text
    /// (`input` is the input as the engine got it): the report groups 'not ready' by reason, as for
    /// the side `dir`.
    pub fn refusal(stderr: &str, status: &str, input: &Path, page: u32) -> Refusal {
        let last = stderr.lines().rev().find(|l| !l.trim().is_empty());
        let parsed = last
            .and_then(|l| l.strip_prefix("Error: "))
            .and_then(|l| l.split_once(": "));
        match parsed {
            Some(("render.not_ready", text)) => {
                let prefix = format!("{}: page {page}: ", input.display());
                Refusal {
                    kind: RefusalKind::NotReady,
                    reason: text.strip_prefix(&prefix).unwrap_or(text).to_string(),
                    detail: String::new(),
                }
            }
            Some((code, text)) => failed(code, format!("ifpdf: {status}: {text}")),
            None => failed("side.exit", format!("ifpdf: {status}")),
        }
    }

    fn call(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        tmp: &Path,
    ) -> Result<Rendered, Refusal> {
        let io = |e: std::io::Error| failed("side.io", e.to_string());
        let mut command =
            Self::command(&self.engine, &input.path, page, recipe, tmp).map_err(io)?;
        let path = std::path::absolute(&input.path).map_err(io)?;
        let started = Instant::now();
        let mut child = command
            .spawn()
            .map_err(|e| failed("side.io", format!("{}: {e}", self.engine.display())))?;
        let status = crate::gs::wait(&mut child, started, self.timeout)
            .map_err(io)?
            .ok_or_else(|| failed("side.timeout", "ifpdf did not finish within the timeout"))?;
        if !status.success() {
            let text = fs::read_to_string(tmp.join("stderr")).unwrap_or_default();
            return Err(Self::refusal(&text, &status.to_string(), &path, page));
        }
        let bytes = fs::read(tmp.join("p.png")).map_err(io)?;
        rgb_rendered(read::png(&bytes, self.max_pixels).map_err(from_read)?)
    }
}

impl Side for Preview {
    fn name(&self) -> String {
        "preview".into()
    }

    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal> {
        if recipe.device != Device::Png16m {
            return Err(failed(
                "side.kind",
                "the colour proof `ifpdf -difPDFProof` gives RGB: the recipe png16m is needed",
            ));
        }
        if recipe.profiles.is_none() {
            return Err(failed(
                "side.profiles",
                "the colour proof `ifpdf -difPDFProof` converts colour by the engine's set: a recipe with profiles is needed (--profiles crates/ifpdf-color/profiles/gsref.txt)",
            ));
        }
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .scratch
            .join(format!("{}-preview-{n}", std::process::id()));
        fs::create_dir_all(&self.scratch)
            .and_then(|()| crate::cache::fresh_dir(&tmp))
            .map_err(|e| failed("side.io", e.to_string()))?;
        let result = self.call(input, page, recipe, &tmp);
        let _ = fs::remove_dir_all(&tmp);
        result
    }
}

// ---------- dir ----------

/// Ready files: `<root>/<sha256 of the input>/p<N>-<recipe key>/`. Process ones — `p(Cyan).tif` …
/// `p(Black).tif`, spot ones — `s<k>(<name>).tif|png`, RGB — `p.png`, the 8-bit CMYK composite —
/// `p.tif`. The file `NOT_READY` — 'not ready', its text is the reason.
pub struct DirSide {
    pub root: PathBuf,
    pub max_pixels: u64,
}

impl DirSide {
    pub fn page_dir(&self, input: &Input, page: u32, recipe: &Recipe) -> PathBuf {
        self.root
            .join(hex(&input.sha256))
            .join(format!("p{page}-{}", recipe.key()))
    }
}

enum Entry {
    Process(usize),
    Spot(u64, Vec<u8>),
    Rgb,
    Composite,
}

/// Parsing the name of a file of the side `dir`.
fn entry(name: &[u8]) -> Option<(Entry, &'static str)> {
    if name == b"p.png" {
        return Some((Entry::Rgb, "png"));
    }
    if name == b"p.tif" {
        return Some((Entry::Composite, "tif"));
    }
    let (stem, ext) = if let Some(stem) = name.strip_suffix(b".tif") {
        (stem, "tif")
    } else if let Some(stem) = name.strip_suffix(b".png") {
        (stem, "png")
    } else {
        (name.strip_suffix(b".psd")?, "psd")
    };
    let inner = stem.strip_suffix(b")")?;
    if let Some(process) = inner.strip_prefix(b"p(") {
        let k = PROCESS.iter().position(|p| *p == process)?;
        return Some((Entry::Process(k), ext));
    }
    let rest = inner.strip_prefix(b"s")?;
    let open = rest.iter().position(|&b| b == b'(')?;
    let number = std::str::from_utf8(rest.get(..open)?).ok()?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let k = number.parse().ok()?;
    let encoded = rest.get(open + 1..)?;
    Some((Entry::Spot(k, inks::decode(encoded)), ext))
}

impl Side for DirSide {
    fn name(&self) -> String {
        "dir".into()
    }

    fn render(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<Rendered, Refusal> {
        let dir = self.page_dir(input, page, recipe);
        if !dir.is_dir() {
            return Err(failed("side.missing", format!("нет {}", dir.display())));
        }
        let not_ready = dir.join("NOT_READY");
        if not_ready.exists() {
            let text = fs::read_to_string(&not_ready).unwrap_or_default();
            return Err(Refusal {
                kind: RefusalKind::NotReady,
                reason: text.trim().to_string(),
                detail: String::new(),
            });
        }
        let io = |e: std::io::Error| failed("side.io", e.to_string());
        let mut process: Vec<(usize, Plane)> = Vec::new();
        let mut spots: Vec<(u64, Plane)> = Vec::new();
        let mut rgb = None;
        let mut composite = None;
        let mut size = None;
        let mut bits = None;
        let mut names = Vec::new();
        let mut listing: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(io)?
            .map(|e| e.map(|e| e.path()))
            .collect::<Result<_, _>>()
            .map_err(io)?;
        listing.sort();
        for path in listing {
            let file_name = path
                .file_name()
                .map(|n| n.as_encoded_bytes().to_vec())
                .unwrap_or_default();
            let (kind, ext) = entry(&file_name).ok_or_else(|| {
                failed(
                    "side.format",
                    format!("файл {}", String::from_utf8_lossy(&file_name)),
                )
            })?;
            let bytes = fs::read(&path).map_err(io)?;
            if let Entry::Composite = kind {
                // The composite is always 8 bit: it does not set the bit depth of the plates.
                let (width, height, cmyk) =
                    read::tiff_composite(&bytes, self.max_pixels).map_err(from_read)?;
                if *size.get_or_insert((width, height)) != (width, height) {
                    return Err(failed(
                        "side.format",
                        "the side files are of different sizes",
                    ));
                }
                composite = Some(Composite {
                    width,
                    height,
                    cmyk,
                    colors: Vec::new(),
                });
                continue;
            }
            let rendered = match (&kind, ext) {
                (Entry::Rgb, _) => {
                    rgb_rendered(read::png(&bytes, self.max_pixels).map_err(from_read)?)?
                }
                (_, "tif") => {
                    let gray = read::tiff(&bytes, self.max_pixels).map_err(from_read)?;
                    single(gray.width, gray.height, gray.ink)
                }
                (_, "png") => match read::png(&bytes, self.max_pixels).map_err(from_read)? {
                    PngImage::Gray(gray) => single(gray.width, gray.height, gray.ink),
                    PngImage::Rgb { .. } => {
                        return Err(failed("side.format", "a plate in a colour PNG"));
                    }
                },
                _ => {
                    return Err(failed(
                        "side.format",
                        "a PSD is never a single plate: the PSD reader is CMYK only",
                    ));
                }
            };
            if *size.get_or_insert((rendered.width, rendered.height))
                != (rendered.width, rendered.height)
            {
                return Err(failed(
                    "side.format",
                    "the side files are of different sizes",
                ));
            }
            if *bits.get_or_insert(rendered.bits) != rendered.bits {
                return Err(failed(
                    "side.bits",
                    "the side files are of different bit depths",
                ));
            }
            match kind {
                Entry::Rgb => rgb = rendered.rgb,
                Entry::Composite => {}
                Entry::Process(k) => {
                    let name = PROCESS.get(k).map(|p| p.to_vec()).unwrap_or_default();
                    for plane in rendered.plates {
                        names.push(name.clone());
                        process.push((
                            k,
                            Plane {
                                name: name.clone(),
                                ink: plane.ink,
                            },
                        ));
                    }
                }
                Entry::Spot(k, name) => {
                    for plane in rendered.plates {
                        names.push(name.clone());
                        spots.push((
                            k,
                            Plane {
                                name: name.clone(),
                                ink: plane.ink,
                            },
                        ));
                    }
                }
            }
        }
        // A refusal only for byte-equal names: `p(Black)` and `s1(BLACK)`, `s1(Die)` and `s2(DIE)`
        // are different files even on a volume that ignores case. The case-insensitive comparison
        // is only for the gs file names.
        names.sort();
        if names
            .windows(2)
            .any(|pair| matches!(pair, [a, b] if a == b))
        {
            return Err(failed("side.names", "two plate names are byte-equal"));
        }
        let (width, height) = size.ok_or_else(|| failed("side.format", "нет файлов"))?;
        process.sort_by_key(|(k, _)| *k);
        spots.sort_by_key(|(k, _)| *k);
        Ok(Rendered {
            width,
            height,
            bits: bits.unwrap_or(Bits::Eight),
            plates: process
                .into_iter()
                .map(|(_, plane)| plane)
                .chain(spots.into_iter().map(|(_, p)| p))
                .collect(),
            rgb,
            composite,
        })
    }
}

fn single(width: u32, height: u32, ink: Samples) -> Rendered {
    Rendered {
        width,
        height,
        bits: ink.bits(),
        plates: vec![Plane {
            name: Vec::new(),
            ink,
        }],
        rgb: None,
        composite: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_names() {
        assert!(matches!(
            entry(b"p(Cyan).tif"),
            Some((Entry::Process(0), "tif"))
        ));
        assert!(matches!(
            entry(b"p(Black).png"),
            Some((Entry::Process(3), "png"))
        ));
        assert!(entry(b"p(cyan).tif").is_none());
        assert!(matches!(entry(b"p.png"), Some((Entry::Rgb, _))));
        match entry(b"s12(a%2Fb (x)).tif") {
            Some((Entry::Spot(12, name), "tif")) => assert_eq!(name, b"a/b (x)"),
            _ => panic!(),
        }
        assert!(entry(b"s(Die).tif").is_none());
        assert!(entry(b"sx(Die).tif").is_none());
        assert!(entry(b"other.txt").is_none());
        assert!(matches!(entry(b"p.tif"), Some((Entry::Composite, "tif"))));
    }

    #[test]
    fn dir_side_reads_composite() {
        let root = std::env::temp_dir().join(format!("gsref-dircomp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let side = DirSide {
            root: root.clone(),
            max_pixels: 1 << 20,
        };
        let input = Input {
            path: PathBuf::from("/x.pdf"),
            label: None,
            sha256: [2; 32],
            tags: Vec::new(),
        };
        let recipe = Recipe::new(Device::Tiffsep, 72);
        let dir = side.page_dir(&input, 1, &recipe);
        fs::create_dir_all(&dir).unwrap();
        plate_file(&dir, "p(Black).tif", 9);
        let without = side.render(&input, 1, &recipe).unwrap();
        assert_eq!(without.composite, None);
        let cmyk = [1, 2, 3, 4, 5, 6, 7, 8];
        let file = crate::read::tests::write_composite(false, 2, 1, true, 1, &cmyk, &[]);
        fs::write(dir.join("p.tif"), file).unwrap();
        let with = side.render(&input, 1, &recipe).unwrap();
        let composite = with.composite.expect("composite p.tif");
        assert_eq!((composite.width, composite.height), (2, 1));
        assert_eq!(composite.cmyk, cmyk);
        assert_eq!(with.plates, without.plates);
        // A composite of another size — `side.format`.
        let wide = crate::read::tests::write_composite(false, 3, 1, false, 1, &[0; 12], &[]);
        fs::write(dir.join("p.tif"), wide).unwrap();
        assert_eq!(
            side.render(&input, 1, &recipe).unwrap_err().reason,
            "side.format"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    fn plate_file(dir: &Path, name: &str, ink: u8) {
        let spec = crate::read::tests::TiffSpec {
            big: false,
            width: 2,
            height: 1,
            bits: 8,
            photometric: 1,
            lzw: false,
            rows_per_strip: 1,
        };
        let data = crate::read::tests::write_tiff(spec, &[u16::from(255 - ink), 255]);
        fs::write(dir.join(name), data).unwrap();
    }

    #[test]
    fn dir_side_reads_plates_and_refuses_twins() {
        let root = std::env::temp_dir().join(format!("gsref-dirside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let side = DirSide {
            root: root.clone(),
            max_pixels: 1 << 20,
        };
        let input = Input {
            path: PathBuf::from("/x.pdf"),
            label: None,
            sha256: [1; 32],
            tags: Vec::new(),
        };
        let recipe = Recipe::new(Device::Tiffsep, 72);
        let missing = side.render(&input, 1, &recipe).unwrap_err();
        assert_eq!(
            (missing.kind, missing.reason.as_str()),
            (RefusalKind::Failed, "side.missing")
        );
        let dir = side.page_dir(&input, 1, &recipe);
        fs::create_dir_all(&dir).unwrap();
        for (name, ink) in [
            ("p(Black).tif", 200),
            ("p(Cyan).tif", 10),
            ("s2(Die%2F1).tif", 5),
            ("s1(Varnish).tif", 7),
        ] {
            plate_file(&dir, name, ink);
        }
        let rendered = side.render(&input, 1, &recipe).unwrap();
        let names: Vec<&[u8]> = rendered.plates.iter().map(|p| p.name.as_slice()).collect();
        assert_eq!(names, [b"Cyan".as_slice(), b"Black", b"Varnish", b"Die/1"]);
        assert_eq!(rendered.plates[1].ink, Samples::U8(vec![200, 0]));
        // `Varnish` and `VARNISH`, `Black` and `BLACK` — different files, the names are legal.
        plate_file(&dir, "s3(VARNISH).tif", 1);
        plate_file(&dir, "s4(BLACK).tif", 2);
        let cased = side.render(&input, 1, &recipe).unwrap();
        assert_eq!(cased.plates.len(), 6);
        // Byte-equal names — the refusal `side.names`.
        plate_file(&dir, "s5(Varnish).tif", 3);
        let twins = side.render(&input, 1, &recipe).unwrap_err();
        assert_eq!(twins.reason, "side.names");
        fs::remove_file(dir.join("s5(Varnish).tif")).unwrap();
        plate_file(&dir, "s5(Black).tif", 3);
        let process_twin = side.render(&input, 1, &recipe).unwrap_err();
        assert_eq!(process_twin.reason, "side.names");
        fs::write(dir.join("NOT_READY"), "прозрачность — R10\n").unwrap();
        let not_ready = side.render(&input, 1, &recipe).unwrap_err();
        assert_eq!(not_ready.kind, RefusalKind::NotReady);
        assert_eq!(not_ready.reason, "прозрачность — R10");
        fs::remove_dir_all(&root).unwrap();
    }
}
