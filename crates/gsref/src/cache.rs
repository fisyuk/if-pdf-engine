//! Cache of the references and building a reference with the result 'no reference' (R5).
//!
//!
//! Layout: `<root>/<manifest hash, 12>/<sha256 of the input>/<recipe key, 16>/p<N>/`. In `p<N>/` —
//! the gs files as they are (PSD — `p1.psd.gz`) and `index.txt`. A write is atomic: a build
//! directory `<root>/tmp/<pid>-<counter>/` with `out/` and `log/`; the ready `out/` is moved to
//! `p<N>` through `rename`. Only stable refusals are cached. gs runs read by their text: [`text`].
mod text;

pub use text::TextRun;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};

use crate::inks;
use crate::manifest::{self, Manifest};
use crate::read::rows::{Opener, PageError, PageRows, Source};
use crate::read::{self, ReadError, ReadErrorKind};
use crate::recipe::Device;
use crate::{
    Bits, Composite, Error, Input, Plane, Recipe, RefError, Rendered, hex, parse_sha256,
    plane_hash, sha256,
};
use crate::{fonts, gs};

/// Format of `index.txt`.
const INDEX_FORMAT: &str = "gsref-index-1";
const INDEX: &str = "index.txt";

/// Settings of building the reference.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options {
    /// Timeout of one gs run.
    pub timeout: Duration,
    /// Build anew without reading the cache.
    pub rebuild: bool,
    /// Limit of the sum of pixels of all planes of the page (`stand.limit`).
    pub max_pixels: u64,
    /// RSS budget of gs, bytes: the watchdog kills gs above it.
    pub gs_memory: u64,
    /// Root of the cache of high-resolution references (frame `single`/`bands`); `None` — the
    /// same entries in the common root.
    pub hi_root: Option<PathBuf>,
    /// Limit of the high-resolution root, bytes: beyond it — eviction by its own access mark.
    pub cache_max: u64,
    /// The reference is in a temporary directory, without writing to the cache or reading from it
    /// (`--no-cache`).
    pub no_cache: bool,
    /// Memory budget of the stand process for a `single` frame task, bytes: if the estimate 'side +
    /// reference + arbiter bands + comparison reserve' is greater — `stand.limit` before gs.
    ///
    pub stand_memory: u64,
}

/// Default limit of the high-resolution cache root: 200 GB.
pub const CACHE_MAX: u64 = 200_000_000_000;

/// Access log of the high-resolution root: lines `<UNIX seconds>\t<entry directory>`.
const ACCESS: &str = "access.tsv";

/// Default RSS budget of gs: 32 GB — the machine RSS watchdog; more — only explicitly
/// (`--gs-memory`), in the runs of K4.
pub const GS_MEMORY: u64 = 32_000_000_000;

/// Default memory budget of the stand process: 28 GB — below the machine watchdog of 32 GB (the
/// first A4 run with the former defaults was killed by the watchdog at 38.8 GB RSS of the stand).
///
pub const STAND_MEMORY: u64 = 28_000_000_000;

/// Reference of a page with what the stand knows about it.
#[derive(Clone, Debug)]
pub struct Fetched {
    pub rendered: Rendered,
    /// The gs complaint flag.
    pub complaint: bool,
    /// Peak RSS of gs, bytes (0 — from the cache or not measured).
    pub peak: u64,
    /// The single-pass reference is marked 'incomplete' by the arbiter.
    pub incomplete: bool,
}

/// A page reference read by bands of rows ([`fetch_rows`]).
#[derive(Debug)]
pub struct FetchedRows {
    pub rows: PageRows,
    /// Flag of a gs complaint.
    pub complaint: bool,
    /// Peak RSS of gs, bytes (0 — from the cache or not measured).
    pub peak: u64,
    /// A one-pass reference marked incomplete by the arbiter.
    pub incomplete: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(300),
            rebuild: false,
            max_pixels: 1_000_000_000,
            gs_memory: GS_MEMORY,
            hi_root: None,
            cache_max: CACHE_MAX,
            no_cache: false,
            stand_memory: STAND_MEMORY,
        }
    }
}

/// Counters of the run.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Stats {
    /// gs runs.
    pub gs_runs: u64,
    /// Entries read from the cache.
    pub hits: u64,
    /// gs time.
    pub gs_time: Duration,
}

/// The number of the next temporary name: one counter for all caches of the process, because the
/// names hold only its PID beside it (two caches of one root took the same folder).
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Cache of the references of one gs build.
#[derive(Debug)]
pub struct Cache {
    root: PathBuf,
    /// The high-resolution root (canonical), if given.
    hi: Option<PathBuf>,
    access: std::sync::Mutex<()>,
    gs: PathBuf,
    manifest: Manifest,
    warnings: Vec<String>,
    options: Options,
    gs_runs: AtomicU64,
    hits: AtomicU64,
    gs_nanos: AtomicU64,
}

fn cache_error(message: impl Into<String>) -> Error {
    Error::new("cache", message)
}

fn io_error(path: &Path, error: std::io::Error) -> Error {
    cache_error(format!("{}: {error}", path.display()))
}

impl Cache {
    /// Check the gs manifest and open the cache in `root`. A manifest mismatch is an error with
    /// recovery steps.
    pub fn open(root: &Path, gs: &Path, options: Options) -> Result<Self, Error> {
        let (manifest, mut warnings) = manifest::verify(gs)?;
        fs::create_dir_all(root).map_err(|e| io_error(root, e))?;
        let root = fs::canonicalize(root).map_err(|e| io_error(root, e))?;
        if root.to_string_lossy().contains('%') {
            return Err(Error::new(
                "args",
                format!("`%` in the cache path: {}", root.display()),
            ));
        }
        let base = root.join(manifest.short());
        fs::create_dir_all(&base).map_err(|e| io_error(&base, e))?;
        let hi = match &options.hi_root {
            None => None,
            Some(hi) => {
                let base = hi.join(manifest.short());
                fs::create_dir_all(&base).map_err(|e| io_error(&base, e))?;
                Some(fs::canonicalize(hi).map_err(|e| io_error(hi, e))?)
            }
        };
        let cache = Self {
            root,
            hi,
            access: std::sync::Mutex::new(()),
            gs: gs.to_path_buf(),
            manifest,
            warnings: Vec::new(),
            options,
            gs_runs: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            gs_nanos: AtomicU64::new(0),
        };
        let stored = base.join("manifest.txt");
        match fs::read_to_string(&stored) {
            Ok(text) => {
                let old = Manifest::parse(&text)?;
                if old.os != cache.manifest.os {
                    warnings.push(format!(
                        "the macOS build is not the cache's: cache '{}', now '{}'",
                        old.os.as_deref().unwrap_or("—"),
                        cache.manifest.os.as_deref().unwrap_or("—")
                    ));
                }
            }
            Err(_) => cache.write_atomic(&stored, cache.manifest.text().as_bytes())?,
        }
        cache.clean_tmp();
        // gs processes of the previous run that outlived the death of the session.
        //
        let reaped = gs::reap(&cache.pid_dir());
        if reaped > 0 {
            warnings.push(format!("gs processes of the previous run killed: {reaped}"));
        }
        Ok(Self { warnings, ..cache })
    }

    /// Directory of the gs PID files: `<root>/gs-pids`.
    pub fn pid_dir(&self) -> PathBuf {
        self.root.join("gs-pids")
    }

    /// RSS budget of gs.
    pub fn gs_memory(&self) -> u64 {
        self.options.gs_memory
    }

    /// Memory budget of the stand process for a `single` frame task (S2).
    pub fn stand_memory(&self) -> u64 {
        self.options.stand_memory
    }

    /// References without a cache (`--no-cache`): an entry cannot be re-read.
    pub fn no_cache(&self) -> bool {
        self.options.no_cache
    }

    /// Mark a refusal of the single-pass gs (`gs.error`, `gs.memory`) with an 'incomplete' entry:
    /// `index.txt` with the refusal code and the line `incomplete=1`, without files; the next run
    /// takes the bands without running the single-pass one again. For `gs.memory` the entry keeps
    /// the watchdog budget (`budget=`): a run with a larger budget builds the single-pass one anew.
    /// `--no-cache` or the entry already exists (not `--rebuild`) — nothing.
    ///
    pub fn mark_failed(
        &self,
        input: &Input,
        page: u32,
        recipe: &Recipe,
        code: &str,
        complaint: bool,
    ) -> Result<(), Error> {
        let dir = self.entry_dir(input, page, recipe);
        if self.options.no_cache || (!self.options.rebuild && dir.is_dir()) {
            return Ok(());
        }
        let scratch = self.scratch_in(self.root_for(recipe))?;
        let out = scratch.join("out");
        let result = fs::create_dir_all(&out)
            .map_err(|e| io_error(&out, e))
            .and_then(|()| {
                let index = Index {
                    result: code.to_string(),
                    complaint,
                    incomplete: true,
                    budget: (code == "gs.memory").then_some(self.options.gs_memory),
                    ..Index::default()
                };
                let path = out.join(INDEX);
                fs::write(&path, index.text()).map_err(|e| io_error(&path, e))
            })
            .and_then(|()| commit(self, &out, &dir, recipe));
        let _ = fs::remove_dir_all(&scratch);
        result
    }

    /// A `gs.memory` mark with a budget smaller than the current one: the single-pass one is
    /// built anew.
    fn outgrown(&self, dir: &Path) -> bool {
        fs::read_to_string(dir.join(INDEX))
            .ok()
            .and_then(|text| Index::parse(&text))
            .is_some_and(|index| {
                index.result == "gs.memory"
                    && index.budget.is_some_and(|b| b < self.options.gs_memory)
            })
    }

    /// Mark the entry of the single-pass reference 'incomplete': `index.txt` gets the line
    /// `incomplete=1`; the entry stays, the next run takes the bands without running the
    /// single-pass gs again. No entry — nothing.
    pub fn mark_incomplete(&self, input: &Input, page: u32, recipe: &Recipe) -> Result<(), Error> {
        let path = self.entry_dir(input, page, recipe).join(INDEX);
        let Ok(text) = fs::read_to_string(&path) else {
            return Ok(());
        };
        let mut index = Index::parse(&text)
            .ok_or_else(|| cache_error(format!("{}: not parsed", path.display())))?;
        index.incomplete = true;
        self.write_atomic(&path, index.text().as_bytes())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Warnings of the manifest (`ignored`, `os`).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn stats(&self) -> Stats {
        Stats {
            gs_runs: self.gs_runs.load(Ordering::Relaxed),
            hits: self.hits.load(Ordering::Relaxed),
            gs_time: Duration::from_nanos(self.gs_nanos.load(Ordering::Relaxed)),
        }
    }

    /// Root of the recipe entries: for the frame `single`/`bands` — the high-resolution root.
    pub fn root_for(&self, recipe: &Recipe) -> &Path {
        match (&self.hi, recipe.frame) {
            (Some(hi), crate::Frame::Single | crate::Frame::Bands) => hi,
            _ => &self.root,
        }
    }

    fn is_hi(&self, recipe: &Recipe) -> bool {
        self.root_for(recipe) != self.root
    }

    /// Access mark of an entry of the high-resolution root (its own, not the volume atime).
    ///
    fn touch(&self, dir: &Path) {
        let Some(hi) = &self.hi else { return };
        let Ok(rel) = dir.strip_prefix(hi) else {
            return;
        };
        let secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let _guard = self.access.lock();
        if let Ok(mut file) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(hi.join(ACCESS))
        {
            let _ = writeln!(file, "{secs}\t{}", rel.display());
        }
    }

    /// Evict from the high-resolution root the entries oldest by access mark while the sum is
    /// greater than [`Options::cache_max`]; `keep` — the one just written — stays.
    fn evict(&self, keep: &Path) -> Result<(), Error> {
        let Some(hi) = &self.hi else { return Ok(()) };
        let _guard = self.access.lock();
        let log = fs::read_to_string(hi.join(ACCESS)).unwrap_or_default();
        let mut stamps: BTreeMap<PathBuf, u64> = BTreeMap::new();
        for line in log.lines() {
            if let Some((secs, rel)) = line.split_once('\t')
                && let Ok(secs) = secs.parse::<u64>()
            {
                let slot = stamps.entry(hi.join(rel)).or_insert(0);
                *slot = (*slot).max(secs);
            }
        }
        let mut entries = Vec::new();
        let mut total = 0u64;
        for dir in entry_dirs(&hi.join(self.manifest.short())) {
            let size = dir_size(&dir);
            total += size;
            let stamp = stamps.get(&dir).copied().unwrap_or(0);
            entries.push((stamp, dir, size));
        }
        entries.sort();
        for (_, dir, size) in &entries {
            if total <= self.options.cache_max {
                break;
            }
            if dir == keep {
                continue;
            }
            fs::remove_dir_all(dir).map_err(|e| io_error(dir, e))?;
            stamps.remove(dir);
            total -= size;
        }
        let mut text = String::new();
        for (dir, secs) in &stamps {
            if dir.is_dir()
                && let Ok(rel) = dir.strip_prefix(hi)
            {
                text.push_str(&format!("{secs}\t{}\n", rel.display()));
            }
        }
        self.write_atomic(&hi.join(ACCESS), text.as_bytes())
    }

    /// Directory of the page entry.
    pub fn entry_dir(&self, input: &Input, page: u32, recipe: &Recipe) -> PathBuf {
        self.root_for(recipe)
            .join(self.manifest.short())
            .join(hex(&input.sha256))
            .join(recipe.key())
            .join(format!("p{page}"))
    }

    /// A new temporary directory `<root>/tmp/<pid>-<counter>/`.
    ///
    /// The directory is always new and empty: a leftover of a killed run with the same pid
    /// (`out/*.tif`) would replace the reference, so a found directory is deleted and created anew.
    pub fn scratch(&self) -> Result<PathBuf, Error> {
        self.scratch_in(&self.root)
    }

    /// A new temporary directory in `<root>/tmp` (the same volume as the entries — for `rename`).
    fn scratch_in(&self, root: &Path) -> Result<PathBuf, Error> {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let tmp = root.join("tmp");
        fs::create_dir_all(&tmp).map_err(|e| io_error(&tmp, e))?;
        let dir = tmp.join(format!("{}-{n}", std::process::id()));
        fresh_dir(&dir).map_err(|e| io_error(&dir, e))?;
        Ok(dir)
    }

    /// A file through a temporary one and `rename`.
    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), Error> {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let temp = path.with_file_name(format!(".{name}.{}-{n}", std::process::id()));
        fs::write(&temp, bytes)
            .and_then(|()| fs::rename(&temp, path))
            .map_err(|e| {
                let _ = fs::remove_file(&temp);
                io_error(path, e)
            })
    }

    /// Delete from `tmp/` of the common root and of the high-resolution root (the gs output of a
    /// killed run — up to 25 GB per page) foreign entries older than a day.
    ///
    fn clean_tmp(&self) {
        for root in std::iter::once(&self.root).chain(&self.hi) {
            clean_tmp_in(&root.join("tmp"), Duration::from_secs(24 * 3600));
        }
    }
}

/// Delete from `tmp` the foreign (not of this process) entries older than `age`.
fn clean_tmp_in(tmp: &Path, age: Duration) {
    let Ok(entries) = fs::read_dir(tmp) else {
        return;
    };
    let own = format!("{}-", std::process::id());
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&own) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|a| a > age);
        if old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Create an empty directory `dir`; if it exists — delete it and create it anew.
pub fn fresh_dir(dir: &Path) -> std::io::Result<()> {
    match fs::create_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            fs::remove_dir_all(dir)?;
            fs::create_dir(dir)
        }
        other => other,
    }
}

/// Reference of a page: from the cache or built by gs. The second element is the gs complaint flag.
pub fn reference(
    cache: &Cache,
    input: &Input,
    page: u32,
    recipe: &Recipe,
) -> Result<(Rendered, bool), RefError> {
    reference_with(cache, input, page, recipe, false).map(|f| (f.rendered, f.complaint))
}

/// Reference with the gs peak RSS and the mark 'incomplete'; `composite` — as in
/// [`reference_full`].
pub fn fetch(
    cache: &Cache,
    input: &Input,
    page: u32,
    recipe: &Recipe,
    composite: bool,
) -> Result<Fetched, RefError> {
    reference_with(cache, input, page, recipe, composite)
}

/// The same as [`reference`], and for the recipe `tiffsep` also the composite `p1.tif` with the
/// numbers `%%SeparationColor` in [`Rendered::composite`]; other devices have no composite.
///
pub fn reference_full(
    cache: &Cache,
    input: &Input,
    page: u32,
    recipe: &Recipe,
) -> Result<(Rendered, bool), RefError> {
    reference_with(cache, input, page, recipe, true).map(|f| (f.rendered, f.complaint))
}

fn reference_with(
    cache: &Cache,
    input: &Input,
    page: u32,
    recipe: &Recipe,
    composite: bool,
) -> Result<Fetched, RefError> {
    let device = recipe.device;
    let max_pixels = cache.options.max_pixels;
    let got = fetch_with(
        cache,
        input,
        page,
        recipe,
        |dir| read_entry(cache, dir, device, composite),
        |out, names, spots, colors| {
            let mut from_disk = |name: &[u8]| -> Result<Vec<u8>, ReadError> {
                let path = out.join(name_path(name));
                fs::read(&path).map_err(|e| ReadError {
                    kind: ReadErrorKind::Unreadable,
                    message: format!("{}: {e}", path.display()),
                })
            };
            load(
                device,
                names,
                spots,
                colors,
                max_pixels,
                composite,
                &mut from_disk,
            )
        },
    )?;
    Ok(Fetched {
        rendered: got.page,
        complaint: got.complaint,
        peak: got.peak,
        incomplete: got.incomplete,
    })
}

/// The same as [`fetch`], but the reference is a reader by rows: no file of it is read into
/// memory whole. `max_bytes` bounds the readers and a band ([`PageRows::read`]); over it —
/// `stand.limit`, not cached. The files are opened before any move or removal and stay
/// open; nothing is removed on `Drop`. `png16m` is not read by rows (`args`).
///
pub fn fetch_rows(
    cache: &Cache,
    input: &Input,
    page: u32,
    recipe: &Recipe,
    composite: bool,
    max_bytes: u64,
) -> Result<FetchedRows, RefError> {
    recipe.check()?;
    let device = recipe.device;
    if device == Device::Png16m {
        return Err(Error::new("args", "png16m is not read by rows").into());
    }
    let got = fetch_with(
        cache,
        input,
        page,
        recipe,
        |dir| read_entry_rows(cache, dir, device, composite, max_bytes),
        |out, names, spots, colors| {
            let mut open = |name: &[u8]| open_source(&out.join(name_path(name)));
            let mut rows = load_rows(
                device, names, spots, colors, composite, max_bytes, &mut open,
            )?;
            let planes = hash_pass(&mut rows)?;
            Ok(Hashed { rows, planes })
        },
    )?;
    Ok(FetchedRows {
        rows: got.page.rows,
        complaint: got.complaint,
        peak: got.peak,
        incomplete: got.incomplete,
    })
}

/// Plane names and hashes, as `index.txt` lists them.
type PlaneHashes = Vec<(Vec<u8>, [u8; 32])>;

/// A reference as the cache gives it.
struct Got<P> {
    page: P,
    complaint: bool,
    peak: u64,
    incomplete: bool,
}

/// What `store_ok` needs of a loaded reference.
trait Page {
    fn size(&self) -> (u32, u32);
    /// Plane names and hashes in the order of `Rendered::planes`.
    fn plane_hashes(&self) -> PlaneHashes;
}

impl Page for Rendered {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn plane_hashes(&self) -> PlaneHashes {
        self.planes()
            .map(|p| {
                (
                    p.name.clone(),
                    plane_hash(self.width, self.height, self.bits, p),
                )
            })
            .collect()
    }
}

/// A page read by rows with the hashes of its planes (empty on a cache hit).
struct Hashed {
    rows: PageRows,
    planes: PlaneHashes,
}

impl Page for Hashed {
    fn size(&self) -> (u32, u32) {
        (self.rows.width(), self.rows.height())
    }

    fn plane_hashes(&self) -> PlaneHashes {
        self.planes.clone()
    }
}

/// The path of [`fetch`] and [`fetch_rows`]: entry, `rebuild`, `outgrown`, `touch`,
/// counters; `hit` reads an entry, `load` — the files gs wrote in `out/` (names, spots and
/// `%%SeparationColor` numbers).
fn fetch_with<P: Page>(
    cache: &Cache,
    input: &Input,
    page: u32,
    recipe: &Recipe,
    hit: impl FnOnce(&Path) -> Result<Got<P>, RefError>,
    load: impl FnOnce(&Path, &[Vec<u8>], &[Vec<u8>], &[[u16; 4]]) -> Result<P, Load>,
) -> Result<Got<P>, RefError> {
    recipe.check()?;
    let dir = cache.entry_dir(input, page, recipe);
    if !cache.options.rebuild && !cache.options.no_cache && dir.is_dir() {
        if !cache.outgrown(&dir) {
            cache.hits.fetch_add(1, Ordering::Relaxed);
            cache.touch(&dir);
            return hit(&dir);
        }
        fs::remove_dir_all(&dir).map_err(|e| io_error(&dir, e))?;
    }
    let scratch = cache.scratch_in(cache.root_for(recipe))?;
    let result = build(cache, input, page, recipe, &scratch, &dir, load);
    let _ = fs::remove_dir_all(&scratch);
    result
}

fn build<P: Page>(
    cache: &Cache,
    input: &Input,
    page: u32,
    recipe: &Recipe,
    scratch: &Path,
    dir: &Path,
    load: impl FnOnce(&Path, &[Vec<u8>], &[Vec<u8>], &[[u16; 4]]) -> Result<P, Load>,
) -> Result<Got<P>, RefError> {
    let out = scratch.join("out");
    let log = scratch.join("log");
    for d in [&out, &log] {
        fs::create_dir_all(d).map_err(|e| io_error(d, e))?;
    }
    // Font map: copies of the TTF with a sum — before each run; with symbol fonts — its own
    // map and copies of the `.pfa`.
    let fonts = match recipe.fonts {
        true => Some(fonts::prepare_with(&cache.root, &recipe.symbol_fonts)?),
        false => None,
    };
    // The TTF of the CID substitution of the twin: a copy with a sum — before the run.
    //
    let cid = match &recipe.cid_font {
        Some(font) => Some(fonts::prepare_cid(&cache.root, font)?),
        None => None,
    };
    let run = gs::run(
        &cache.gs,
        &input.path,
        page,
        recipe,
        gs::FontPaths {
            map: fonts.as_ref().map(|(map, _)| map.as_path()),
            cid: cid.as_deref(),
        },
        &out,
        &log,
        cache.options.timeout,
        &gs::Watch {
            memory: cache.options.gs_memory,
            pids: Some(cache.pid_dir()),
        },
    )?;
    cache.gs_runs.fetch_add(1, Ordering::Relaxed);
    cache.gs_nanos.fetch_add(
        u64::try_from(run.elapsed.as_nanos()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    fs::remove_dir_all(&log).map_err(|e| io_error(&log, e))?;
    let complaint = run.said.complaint;
    let refuse = |code: &'static str, stable: bool| -> Result<Got<P>, RefError> {
        if stable && !cache.options.no_cache {
            store_refusal(cache, &out, dir, recipe, code, complaint)?;
        }
        Err(RefError::NoReference { code, complaint })
    };
    let names = list_files(&out)?;
    if let Some((code, stable)) = gs::refusal(run.exit, &run.said, names.is_empty()) {
        return refuse(code, stable);
    }
    // The gs font map took a font not from the cache copy — the reference is not accepted and not
    // cached.
    if let Some((_, named)) = &fonts
        && fonts::check(&run.said.loaded, named).is_err()
    {
        return refuse("gs.fontmap", false);
    }
    // gs substituted the CID font not from a copy — the twin is not accepted and not cached.
    if let Some(cid) = &cid
        && fonts::check_cid(&run.said.cid_loaded, cid).is_err()
    {
        return refuse("gs.cidfont", false);
    }
    let loaded = match load(&out, &names, &run.said.spots, &run.said.colors) {
        Ok(loaded) => loaded,
        Err(Load::Inks) => return refuse("gs.inks", true),
        Err(Load::Read(e)) if e.kind == ReadErrorKind::Limit => {
            return refuse("stand.limit", false);
        }
        Err(Load::Read(_)) => return refuse("gs.unreadable", false),
    };
    // `--no-cache`: the reference from a temporary directory, no entry is written (R8 (z)).
    if !cache.options.no_cache {
        store_ok(
            cache,
            &out,
            dir,
            recipe,
            &names,
            (&run.said.spots, &run.said.colors),
            (loaded.size(), loaded.plane_hashes()),
            complaint,
        )?;
    }
    Ok(Got {
        page: loaded,
        complaint,
        peak: run.peak,
        incomplete: false,
    })
}

/// Open a file of `out/` for rows.
fn open_source(path: &Path) -> Result<Box<dyn Source>, ReadError> {
    fs::File::open(path)
        .map(|file| Box::new(file) as Box<dyn Source>)
        .map_err(|e| ReadError {
            kind: ReadErrorKind::Unreadable,
            message: format!("{}: {e}", path.display()),
        })
}

/// One pass over a page built by gs, by bands as high as `max_bytes` allows (64 rows at
/// most): the plane hashes; with a composite, its strips are unpacked too, so an LZW error
/// is `gs.unreadable` as with [`fetch`].
fn hash_pass(rows: &mut PageRows) -> Result<PlaneHashes, ReadError> {
    let room = rows.max_bytes().saturating_sub(rows.bound());
    let band = u32::try_from((room / rows.row_bytes().max(1)).clamp(1, 64)).unwrap_or(1);
    let (hashes, _) = rows.hashes(band)?;
    Ok(rows.names().map(<[u8]>::to_vec).zip(hashes).collect())
}

/// Readers by rows over the files of a page, put together as [`load`] does whole planes.
fn load_rows(
    device: Device,
    names: &[Vec<u8>],
    spots: &[Vec<u8>],
    colors: &[[u16; 4]],
    composite: bool,
    max_bytes: u64,
    open: &mut Opener<'_>,
) -> Result<PageRows, Load> {
    let page = match device {
        Device::Tiffsep => {
            PageRows::tiffsep(names, spots, composite.then_some(colors), max_bytes, open)
        }
        Device::Psdcmyk16 => PageRows::psdcmyk16(names, max_bytes, open),
        Device::Png16m => {
            return Err(Load::Read(ReadError {
                kind: ReadErrorKind::Unsupported,
                message: "png16m is not read by rows".into(),
            }));
        }
    };
    page.map_err(|e| match e {
        PageError::Inks => Load::Inks,
        PageError::Read(e) => Load::Read(e),
    })
}

/// File name (bytes) → path.
fn name_path(name: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(name).into_owned())
}

/// File names of a directory in byte order.
fn list_files(dir: &Path) -> Result<Vec<Vec<u8>>, Error> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| io_error(dir, e))? {
        let entry = entry.map_err(|e| io_error(dir, e))?;
        names.push(entry.file_name().as_encoded_bytes().to_vec());
    }
    names.sort();
    Ok(names)
}

enum Load {
    /// The set of files is not the expected one (`gs.inks`).
    Inks,
    Read(ReadError),
}

impl From<ReadError> for Load {
    fn from(error: ReadError) -> Self {
        Self::Read(error)
    }
}

fn unreadable(message: impl Into<String>) -> Load {
    Load::Read(ReadError {
        kind: ReadErrorKind::Unreadable,
        message: message.into(),
    })
}

/// Reading a page file by logical name.
type FileSource<'a> = dyn FnMut(&[u8]) -> Result<Vec<u8>, ReadError> + 'a;

/// Assemble the raster of the reference from the gs files. `names` — the logical names of the page
/// files; `composite` — whether to also read the `tiffsep` composite (`p1.tif`).
fn load(
    device: Device,
    names: &[Vec<u8>],
    spots: &[Vec<u8>],
    colors: &[[u16; 4]],
    max_pixels: u64,
    composite: bool,
    read: &mut FileSource<'_>,
) -> Result<Rendered, Load> {
    let mut rendered = load_planes(device, names, spots, max_pixels, read)?;
    if !composite || device != Device::Tiffsep {
        return Ok(rendered);
    }
    if colors.len() != spots.len() {
        return Err(unreadable(
            "the number of %%SeparationColor values is not the number of spot colourants",
        ));
    }
    let (width, height, cmyk) = read::tiff_composite(&read(b"p1.tif")?, max_pixels)?;
    if (width, height) != (rendered.width, rendered.height) {
        return Err(unreadable(
            "the composite is of a different size than the plates",
        ));
    }
    rendered.composite = Some(Composite {
        width,
        height,
        cmyk,
        colors: colors.to_vec(),
    });
    Ok(rendered)
}

fn load_planes(
    device: Device,
    names: &[Vec<u8>],
    spots: &[Vec<u8>],
    max_pixels: u64,
    read: &mut FileSource<'_>,
) -> Result<Rendered, Load> {
    match device {
        Device::Tiffsep => {
            let plates = inks::tiffsep_plates(names, spots).ok_or(Load::Inks)?;
            let mut budget = max_pixels;
            let mut size = None;
            let mut out = Vec::with_capacity(plates.len());
            for plate in plates {
                let gray = read::tiff(&read(&plate.file)?, budget)?;
                budget = budget.saturating_sub(u64::from(gray.width) * u64::from(gray.height));
                if *size.get_or_insert((gray.width, gray.height)) != (gray.width, gray.height) {
                    return Err(unreadable("the plates are of different sizes"));
                }
                if gray.ink.bits() != Bits::Eight {
                    return Err(unreadable("the tiffsep plate is not 8 bit"));
                }
                out.push(Plane {
                    name: plate.name,
                    ink: gray.ink,
                });
            }
            let (width, height) = size.ok_or(Load::Inks)?;
            Ok(Rendered {
                width,
                height,
                bits: Bits::Eight,
                plates: out,
                rgb: None,
                composite: None,
            })
        }
        Device::Psdcmyk16 => {
            if names != [b"p1.psd".to_vec()] {
                return Err(Load::Inks);
            }
            let image = read::psd(&read(b"p1.psd")?, max_pixels)?;
            if image.bits != Bits::Sixteen {
                return Err(unreadable("PSD is not 16 bit"));
            }
            Ok(read::psd_rendered(image)?)
        }
        Device::Png16m => {
            if names != [b"p1.png".to_vec()] {
                return Err(Load::Inks);
            }
            read::png(&read(b"p1.png")?, max_pixels)?
                .into_rgb()
                .ok_or_else(|| unreadable("png16m дал серый PNG"))
        }
    }
}

// ---------- index.txt ----------

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Index {
    result: String,
    complaint: bool,
    size: Option<(u32, u32)>,
    spots: Vec<Vec<u8>>,
    /// The `%%SeparationColor` numbers in the order of `spots` (recipe `tiffsep`).
    ///
    colors: Vec<[u16; 4]>,
    /// Stored file name and sha256 of the content (for `.gz` — before compression).
    files: Vec<(Vec<u8>, [u8; 32])>,
    planes: Vec<(Vec<u8>, [u8; 32])>,
    /// The single-pass reference is 'incomplete'; the line is written only for `true`.
    ///
    incomplete: bool,
    /// Budget of the watchdog of the `gs.memory` mark; the line is written only for `Some`.
    ///
    budget: Option<u64>,
}

impl Index {
    fn text(&self) -> String {
        let mut text = format!(
            "format={INDEX_FORMAT}\nresult={}\ncomplaint={}\n",
            self.result,
            u8::from(self.complaint)
        );
        if let Some((w, h)) = self.size {
            text.push_str(&format!("size={w} {h}\n"));
        }
        for spot in &self.spots {
            text.push_str(&format!("spot {}\n", inks::encode(spot)));
        }
        for [c, m, y, k] in &self.colors {
            text.push_str(&format!("color {c} {m} {y} {k}\n"));
        }
        for (name, sha) in &self.files {
            text.push_str(&format!("file {} {}\n", hex(sha), inks::encode(name)));
        }
        for (name, sha) in &self.planes {
            text.push_str(&format!("plane {} {}\n", hex(sha), inks::encode(name)));
        }
        if self.incomplete {
            text.push_str("incomplete=1\n");
        }
        if let Some(budget) = self.budget {
            text.push_str(&format!("budget={budget}\n"));
        }
        text
    }

    fn parse(text: &str) -> Option<Self> {
        let mut index = Self::default();
        let mut lines = text.lines();
        if lines.next()? != format!("format={INDEX_FORMAT}") {
            return None;
        }
        for line in lines {
            if let Some(result) = line.strip_prefix("result=") {
                index.result = result.to_string();
            } else if let Some(flag) = line.strip_prefix("complaint=") {
                index.complaint = match flag {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                };
            } else if line == "incomplete=1" {
                index.incomplete = true;
            } else if let Some(budget) = line.strip_prefix("budget=") {
                index.budget = Some(budget.parse().ok()?);
            } else if let Some(size) = line.strip_prefix("size=") {
                let (w, h) = size.split_once(' ')?;
                index.size = Some((w.parse().ok()?, h.parse().ok()?));
            } else if let Some(spot) = line.strip_prefix("spot ") {
                index.spots.push(inks::decode(spot.as_bytes()));
            } else if let Some(color) = line.strip_prefix("color ") {
                let mut numbers = [0u16; 4];
                let mut words = color.split(' ');
                for slot in &mut numbers {
                    *slot = words
                        .next()?
                        .parse()
                        .ok()
                        .filter(|&n| n <= inks::FRAC_MAX)?;
                }
                if words.next().is_some() {
                    return None;
                }
                index.colors.push(numbers);
            } else if let Some(rest) = line.strip_prefix("file ") {
                let (sha, name) = rest.split_once(' ')?;
                index
                    .files
                    .push((inks::decode(name.as_bytes()), parse_sha256(sha)?));
            } else {
                let rest = line.strip_prefix("plane ")?;
                let (sha, name) = rest.split_once(' ')?;
                index
                    .planes
                    .push((inks::decode(name.as_bytes()), parse_sha256(sha)?));
            }
        }
        (!index.result.is_empty()).then_some(index)
    }
}

/// Write `recipe.txt` next to the recipe entries, if it is not there.
fn ensure_recipe(cache: &Cache, dir: &Path, recipe: &Recipe) -> Result<(), Error> {
    let parent = dir
        .parent()
        .ok_or_else(|| cache_error("the record folder has no parent"))?;
    fs::create_dir_all(parent).map_err(|e| io_error(parent, e))?;
    let path = parent.join("recipe.txt");
    if !path.is_file() {
        cache.write_atomic(&path, recipe.canonical().as_bytes())?;
    }
    Ok(())
}

/// Move the ready `out/` to `p<N>`. If the directory exists, a parallel run built it, and our own
/// result is discarded; with `--rebuild` the old one first goes to `tmp/`.
fn commit(cache: &Cache, out: &Path, dir: &Path, recipe: &Recipe) -> Result<(), Error> {
    ensure_recipe(cache, dir, recipe)?;
    if cache.options.rebuild && dir.exists() {
        let scratch = cache.scratch_in(cache.root_for(recipe))?;
        let old = scratch.join("old");
        fs::rename(dir, &old).map_err(|e| io_error(dir, e))?;
        let _ = fs::remove_dir_all(&scratch);
    }
    match fs::rename(out, dir) {
        Ok(()) => {}
        Err(_) if dir.is_dir() => {}
        Err(e) => return Err(io_error(dir, e)),
    }
    if cache.is_hi(recipe) {
        cache.touch(dir);
        cache.evict(dir)?;
    }
    Ok(())
}

/// Directories of the entries `<base>/<sha256>/<key>/p<N>`.
fn entry_dirs(base: &Path) -> Vec<PathBuf> {
    let subdirs = |dir: &Path| -> Vec<PathBuf> {
        fs::read_dir(dir)
            .map(|r| {
                r.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for input in subdirs(base) {
        for key in subdirs(&input) {
            out.extend(subdirs(&key));
        }
    }
    out
}

/// Bytes in the files of a directory (without nested ones).
fn dir_size(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

fn store_refusal(
    cache: &Cache,
    out: &Path,
    dir: &Path,
    recipe: &Recipe,
    code: &str,
    complaint: bool,
) -> Result<(), Error> {
    for name in list_files(out)? {
        let path = out.join(name_path(&name));
        fs::remove_file(&path).map_err(|e| io_error(&path, e))?;
    }
    let index = Index {
        result: code.to_string(),
        complaint,
        ..Index::default()
    };
    let path = out.join(INDEX);
    fs::write(&path, index.text()).map_err(|e| io_error(&path, e))?;
    commit(cache, out, dir, recipe)
}

#[allow(clippy::too_many_arguments)]
fn store_ok(
    cache: &Cache,
    out: &Path,
    dir: &Path,
    recipe: &Recipe,
    names: &[Vec<u8>],
    (spots, colors): (&[Vec<u8>], &[[u16; 4]]),
    (size, planes): ((u32, u32), PlaneHashes),
    complaint: bool,
) -> Result<(), Error> {
    let mut files = Vec::with_capacity(names.len());
    for name in names {
        let path = out.join(name_path(name));
        let mut file = fs::File::open(&path).map_err(|e| io_error(&path, e))?;
        // The PSD of the high-resolution root is raw (R8 (z)): a row over all channels cannot be
        // read from a planar gzip without C passes.
        if recipe.device == Device::Psdcmyk16 && !cache.is_hi(recipe) {
            let mut gz_name = name.clone();
            gz_name.extend_from_slice(b".gz");
            let gz_path = out.join(name_path(&gz_name));
            let packed = fs::File::create(&gz_path).map_err(|e| io_error(&gz_path, e))?;
            let mut encoder = GzEncoder::new(packed, Compression::new(1));
            let sha = copy_hashed(&mut file, &mut encoder)
                .and_then(|sha| encoder.finish().map(|_| sha))
                .map_err(|e| io_error(&gz_path, e))?;
            fs::remove_file(&path).map_err(|e| io_error(&path, e))?;
            files.push((gz_name, sha));
        } else {
            let sha =
                copy_hashed(&mut file, &mut std::io::sink()).map_err(|e| io_error(&path, e))?;
            files.push((name.clone(), sha));
        }
    }
    let index = Index {
        result: "ok".into(),
        complaint,
        size: Some(size),
        spots: spots.to_vec(),
        colors: colors.to_vec(),
        files,
        planes,
        incomplete: false,
        budget: None,
    };
    let path = out.join(INDEX);
    fs::write(&path, index.text()).map_err(|e| io_error(&path, e))?;
    commit(cache, out, dir, recipe)
}

/// Copy `from` into `to` by blocks of 1 MiB; sha256 of the bytes copied.
fn copy_hashed(from: &mut dyn Read, to: &mut dyn Write) -> std::io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut block = vec![0u8; 1 << 20];
    loop {
        let n = match from.read(&mut block) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let bytes = block.get(..n).unwrap_or_default();
        hasher.update(bytes);
        to.write_all(bytes)?;
    }
    Ok(hasher.finalize().into())
}

/// How [`verify_entry`] keeps the files of an entry: in memory ([`fetch`]) or behind open
/// descriptors ([`fetch_rows`]).
#[derive(Clone, Copy)]
enum Keep {
    Memory,
    Descriptor,
}

enum Body {
    Memory(Vec<u8>),
    File(fs::File),
}

fn bad_entry(dir: &Path, what: impl std::fmt::Display) -> RefError {
    RefError::Cache(cache_error(format!("{}: {what}", dir.display())))
}

/// An empty file for an unpacked `.gz`, in a new folder of `<root>/tmp`; the folder is
/// removed at once (the descriptor outlives it), so nothing is left behind.
fn unpacked_file(cache: &Cache) -> Result<fs::File, RefError> {
    let scratch = cache.scratch_in(&cache.root)?;
    let path = scratch.join("unpacked");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| io_error(&path, e));
    let _ = fs::remove_dir_all(&scratch);
    Ok(file?)
}

/// Files of a cache entry with sha256 checked against `index.txt` (a `.gz` — by its
/// unpacked bytes); a refusal kept in the cache is `NoReference`.
fn verify_entry(
    cache: &Cache,
    dir: &Path,
    keep: Keep,
) -> Result<(Index, BTreeMap<Vec<u8>, Body>), RefError> {
    let bad = |what: String| bad_entry(dir, what);
    let index_path = dir.join(INDEX);
    let text = fs::read_to_string(&index_path).map_err(|e| bad(e.to_string()))?;
    let index = Index::parse(&text).ok_or_else(|| bad("index.txt not parsed".into()))?;
    let mut listed: Vec<Vec<u8>> = index.files.iter().map(|(n, _)| n.clone()).collect();
    listed.push(INDEX.as_bytes().to_vec());
    listed.sort();
    if list_files(dir)? != listed {
        return Err(bad("the folder contents are not equal to index.txt".into()));
    }
    let mut contents = BTreeMap::new();
    for (name, sha) in &index.files {
        let path = dir.join(name_path(name));
        let gz = |e: std::io::Error| bad(format!("{}: {e}", path.display()));
        let (logical, got, body) = match (name.strip_suffix(b".gz"), keep) {
            (Some(stem), Keep::Memory) => {
                let bytes = fs::read(&path).map_err(|e| bad(e.to_string()))?;
                let mut raw = Vec::new();
                GzDecoder::new(bytes.as_slice())
                    .read_to_end(&mut raw)
                    .map_err(gz)?;
                (stem.to_vec(), sha256(&raw), Body::Memory(raw))
            }
            (None, Keep::Memory) => {
                let bytes = fs::read(&path).map_err(|e| bad(e.to_string()))?;
                (name.clone(), sha256(&bytes), Body::Memory(bytes))
            }
            (Some(stem), Keep::Descriptor) => {
                let packed = fs::File::open(&path).map_err(|e| bad(e.to_string()))?;
                let mut file = unpacked_file(cache)?;
                let got = copy_hashed(&mut GzDecoder::new(packed), &mut file)
                    .and_then(|got| file.seek(SeekFrom::Start(0)).map(|_| got))
                    .map_err(gz)?;
                (stem.to_vec(), got, Body::File(file))
            }
            (None, Keep::Descriptor) => {
                let mut file = fs::File::open(&path).map_err(|e| bad(e.to_string()))?;
                let got = copy_hashed(&mut file, &mut std::io::sink())
                    .and_then(|got| file.seek(SeekFrom::Start(0)).map(|_| got))
                    .map_err(|e| bad(e.to_string()))?;
                (name.clone(), got, Body::File(file))
            }
        };
        if got != *sha {
            return Err(bad(format!(
                "sha256 {} is not equal to index.txt",
                String::from_utf8_lossy(name)
            )));
        }
        contents.insert(logical, body);
    }
    if index.result != "ok" {
        let code = stable_code(&index.result)
            .or_else(|| index.incomplete.then(|| marked_code(&index.result))?)
            .ok_or_else(|| bad(format!("result '{}'", index.result)))?;
        return Err(RefError::NoReference {
            code,
            complaint: index.complaint,
        });
    }
    Ok((index, contents))
}

/// The result of loading a verified entry.
fn entry_result<P>(dir: &Path, index: &Index, loaded: Result<P, Load>) -> Result<Got<P>, RefError> {
    match loaded {
        Ok(page) => Ok(Got {
            page,
            complaint: index.complaint,
            peak: 0,
            incomplete: index.incomplete,
        }),
        Err(Load::Read(e)) if e.kind == ReadErrorKind::Limit => Err(RefError::NoReference {
            code: "stand.limit",
            complaint: index.complaint,
        }),
        Err(Load::Inks) => Err(bad_entry(dir, "the set of files is wrong")),
        Err(Load::Read(e)) => Err(bad_entry(dir, e.message)),
    }
}

/// Read a cache entry: the sha256 of the files are checked against `index.txt`.
fn read_entry(
    cache: &Cache,
    dir: &Path,
    device: Device,
    composite: bool,
) -> Result<Got<Rendered>, RefError> {
    let (index, mut contents) = verify_entry(cache, dir, Keep::Memory)?;
    let names: Vec<Vec<u8>> = contents.keys().cloned().collect();
    let mut from_memory = |name: &[u8]| match contents.remove(name) {
        Some(Body::Memory(bytes)) => Ok(bytes),
        _ => Err(ReadError {
            kind: ReadErrorKind::Unreadable,
            message: "no file".into(),
        }),
    };
    let loaded = load(
        device,
        &names,
        &index.spots,
        &index.colors,
        cache.options.max_pixels,
        composite,
        &mut from_memory,
    );
    entry_result(dir, &index, loaded)
}

/// An entry read by rows: the checks of [`read_entry`] over the descriptors the readers
/// keep.
fn read_entry_rows(
    cache: &Cache,
    dir: &Path,
    device: Device,
    composite: bool,
    max_bytes: u64,
) -> Result<Got<Hashed>, RefError> {
    let (index, mut contents) = verify_entry(cache, dir, Keep::Descriptor)?;
    let names: Vec<Vec<u8>> = contents.keys().cloned().collect();
    let mut open = |name: &[u8]| match contents.remove(name) {
        Some(Body::File(file)) => Ok(Box::new(file) as Box<dyn Source>),
        _ => Err(ReadError {
            kind: ReadErrorKind::Unreadable,
            message: "no file".into(),
        }),
    };
    let loaded = load_rows(
        device,
        &names,
        &index.spots,
        &index.colors,
        composite,
        max_bytes,
        &mut open,
    )
    .map(|rows| Hashed {
        rows,
        planes: Vec::new(),
    });
    entry_result(dir, &index, loaded)
}

/// Codes of stable refusals that are kept in the cache.
fn stable_code(text: &str) -> Option<&'static str> {
    ["gs.exit", "gs.nopage", "gs.inks", "gs.spots"]
        .into_iter()
        .find(|code| *code == text)
}

/// Refusal codes of the single-pass gs that the cache keeps only as the mark 'incomplete'
/// ([`Cache::mark_failed`]).
fn marked_code(text: &str) -> Option<&'static str> {
    ["gs.error", "gs.memory"]
        .into_iter()
        .find(|code| *code == text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_round_trip() {
        let index = Index {
            result: "ok".into(),
            complaint: true,
            size: Some((10, 20)),
            spots: vec![b"a\"b\nc".to_vec(), "Ä".as_bytes().to_vec()],
            colors: vec![[0, 16380, 32760, 0], [1, 2, 3, 4]],
            files: vec![(b"p1(a%2Fb).tif".to_vec(), [7; 32])],
            planes: vec![(b"Cyan".to_vec(), [9; 32])],
            incomplete: false,
            budget: None,
        };
        assert!(!index.text().contains("incomplete"));
        assert!(!index.text().contains("budget"));
        let marked = Index {
            incomplete: true,
            ..index.clone()
        };
        assert_eq!(Index::parse(&marked.text()), Some(marked));
        // Mark of a single-pass gs refusal with a watchdog budget (question 1).
        let failed = Index {
            result: "gs.memory".into(),
            incomplete: true,
            budget: Some(32_000_000_000),
            ..Index::default()
        };
        assert_eq!(Index::parse(&failed.text()), Some(failed));
        let text = index.text();
        assert!(text.lines().all(|l| l.is_ascii()));
        assert_eq!(Index::parse(&text), Some(index));
        assert_eq!(Index::parse("format=other\nresult=ok\n"), None);
        // A colour number greater than 32 760 — the entry is not parsed.
        //
        let over = text.replacen("color 0 16380 32760 0", "color 0 16380 32761 0", 1);
        assert_ne!(over, text);
        assert_eq!(Index::parse(&over), None);
        assert_eq!(stable_code("gs.error"), None);
        assert_eq!(stable_code("gs.spots"), Some("gs.spots"));
    }

    // ---------- P5: `fetch_rows` against `fetch` on cache entries, without gs ----------

    use crate::read::tests::{noise, spec, write_composite, write_psd, write_tiff};
    use crate::{Band, Samples};

    impl Cache {
        /// A cache without gs: the expected manifest, no `gs` run (P5).
        fn without_gs(root: &Path) -> Self {
            let manifest = manifest::expected().unwrap();
            fs::create_dir_all(root.join(manifest.short())).unwrap();
            Self {
                root: fs::canonicalize(root).unwrap(),
                hi: None,
                access: std::sync::Mutex::new(()),
                gs: PathBuf::from("/nonexistent/gs"),
                manifest,
                warnings: Vec::new(),
                options: Options::default(),
                gs_runs: AtomicU64::new(0),
                hits: AtomicU64::new(0),
                gs_nanos: AtomicU64::new(0),
            }
        }
    }

    /// The cache folder of a test, removed at the end.
    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gsref-p5-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn input() -> Input {
        Input {
            path: PathBuf::from("/nonexistent/in.pdf"),
            label: None,
            sha256: [5; 32],
            tags: Vec::new(),
        }
    }

    /// An `ok` entry of `files` (logical name and bytes) as `store_ok` lays it out; `gz` —
    /// the files packed as `<name>.gz`.
    fn put_entry(
        cache: &Cache,
        recipe: &Recipe,
        files: &[(Vec<u8>, Vec<u8>)],
        (spots, colors): (&[Vec<u8>], &[[u16; 4]]),
        gz: bool,
    ) -> PathBuf {
        let names: Vec<Vec<u8>> = files.iter().map(|(n, _)| n.clone()).collect();
        let mut from = |name: &[u8]| {
            files
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, b)| b.clone())
                .ok_or_else(|| ReadError {
                    kind: ReadErrorKind::Unreadable,
                    message: "no file".into(),
                })
        };
        let Ok(rendered) = load(
            recipe.device,
            &names,
            spots,
            colors,
            1 << 30,
            true,
            &mut from,
        ) else {
            panic!("entry does not load")
        };
        let dir = cache.entry_dir(&input(), 1, recipe);
        fs::create_dir_all(&dir).unwrap();
        let mut listed = Vec::new();
        for (name, bytes) in files {
            let mut stored = name.clone();
            let body = match gz {
                true => {
                    stored.extend_from_slice(b".gz");
                    let mut encoder = GzEncoder::new(Vec::new(), Compression::new(1));
                    encoder.write_all(bytes).unwrap();
                    encoder.finish().unwrap()
                }
                false => bytes.clone(),
            };
            fs::write(dir.join(name_path(&stored)), body).unwrap();
            listed.push((stored, sha256(bytes)));
        }
        let index = Index {
            result: "ok".into(),
            size: Some((rendered.width, rendered.height)),
            spots: spots.to_vec(),
            colors: colors.to_vec(),
            files: listed,
            planes: rendered.plane_hashes(),
            ..Index::default()
        };
        fs::write(dir.join(INDEX), index.text()).unwrap();
        dir
    }

    /// Planes and composite of `rows`, read by bands of 4 and stacked.
    fn stacked(rows: &mut PageRows) -> (Vec<Samples>, Option<Vec<u8>>) {
        let mut planes: Vec<Samples> = Vec::new();
        let mut composite: Option<Vec<u8>> = None;
        let mut band = Band::new();
        let mut y = 0;
        while y < rows.height() {
            let n = 4.min(rows.height() - y);
            rows.read(y, n, &mut band).unwrap();
            if planes.is_empty() {
                planes = band
                    .planes()
                    .iter()
                    .map(|p| Samples::blank(p.bits(), 0))
                    .collect();
            }
            for (all, part) in planes.iter_mut().zip(band.planes()) {
                match (all, part) {
                    (Samples::U8(a), Samples::U8(b)) => a.extend_from_slice(b),
                    (Samples::U16(a), Samples::U16(b)) => a.extend_from_slice(b),
                    _ => panic!("depth"),
                }
            }
            if let Some(cmyk) = band.composite() {
                composite.get_or_insert_default().extend_from_slice(cmyk);
            }
            y += n;
        }
        (planes, composite)
    }

    fn same_as_whole(rows: &mut PageRows, whole: &Rendered) {
        let names: Vec<&[u8]> = whole.plates.iter().map(|p| p.name.as_slice()).collect();
        assert_eq!(rows.names().collect::<Vec<_>>(), names);
        let (planes, composite) = stacked(rows);
        let inks: Vec<Samples> = whole.plates.iter().map(|p| p.ink.clone()).collect();
        assert_eq!(planes, inks);
        assert_eq!(composite, whole.composite.as_ref().map(|c| c.cmyk.clone()));
        assert_eq!(
            rows.composite(),
            whole.composite.as_ref().map(|c| c.colors.as_slice())
        );
    }

    fn cache_code(result: Result<impl std::fmt::Debug, RefError>) -> &'static str {
        match result {
            Err(RefError::Cache(e)) => e.code,
            other => panic!("{other:?}"),
        }
    }

    /// The tests of one binary open a cache each, over one root.
    #[test]
    fn caches_of_one_root_share_no_scratch() {
        let root = Root::new("scratch");
        let (one, two) = (Cache::without_gs(&root.0), Cache::without_gs(&root.0));
        let first = one.scratch().unwrap();
        fs::write(first.join("p1.tif"), b"one").unwrap();
        let second = two.scratch().unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(first.join("p1.tif")).unwrap(), b"one");
    }

    #[test]
    fn rows_from_entry_equal_fetch() {
        let root = Root::new("tiffsep");
        let cache = Cache::without_gs(&root.0);
        let recipe = Recipe::new(Device::Tiffsep, 72);
        let (w, h) = (9u32, 14u32);
        let spots = vec![b"Die".to_vec()];
        let colors = [[1, 2, 3, 4]];
        let mut files = Vec::new();
        for (k, name) in ["Cyan", "Magenta", "Yellow", "Black", "Die"]
            .iter()
            .enumerate()
        {
            let values: Vec<u16> = noise((w * h) as usize, k as u32)
                .into_iter()
                .map(u16::from)
                .collect();
            let file = write_tiff(spec(k % 2 == 0, w, h, k % 2 == 1, 3), &values);
            files.push((format!("p1({name}).tif").into_bytes(), file));
        }
        let cmyk = noise((w * h * 4) as usize, 11);
        files.push((
            b"p1.tif".to_vec(),
            write_composite(false, w, h, true, 2, &cmyk, &[]),
        ));
        let dir = put_entry(&cache, &recipe, &files, (&spots, &colors), false);
        let whole = fetch(&cache, &input(), 1, &recipe, true).unwrap();
        let mut rows = fetch_rows(&cache, &input(), 1, &recipe, true, 1 << 26).unwrap();
        same_as_whole(&mut rows.rows, &whole.rendered);
        assert_eq!(
            (rows.complaint, rows.peak, rows.incomplete),
            (whole.complaint, whole.peak, whole.incomplete)
        );
        let mut plain = fetch_rows(&cache, &input(), 1, &recipe, false, 1 << 26).unwrap();
        assert_eq!(stacked(&mut plain.rows).1, None);
        assert_eq!(cache.stats().hits, 3);
        assert_eq!(cache.stats().gs_runs, 0);
        // A damaged byte of a file of the entry: an error `cache` on both paths.
        let path = dir.join("p1(Die).tif");
        let mut bytes = fs::read(&path).unwrap();
        bytes[10] ^= 0xff;
        fs::write(&path, bytes).unwrap();
        assert_eq!(
            cache_code(fetch(&cache, &input(), 1, &recipe, true)),
            "cache"
        );
        assert_eq!(
            cache_code(fetch_rows(&cache, &input(), 1, &recipe, true, 1 << 26)),
            "cache"
        );
    }

    #[test]
    fn rows_from_gz_entry_leave_no_scratch() {
        let root = Root::new("psd");
        let cache = Cache::without_gs(&root.0);
        let recipe = Recipe::new(Device::Psdcmyk16, 72);
        let (w, h) = (6u32, 5u32);
        let mut channels: Vec<Vec<u16>> = (0..5)
            .map(|c| {
                noise((w * h * 2) as usize, 20 + c)
                    .chunks(2)
                    .map(|p| u16::from_be_bytes([p[0], p[1]]))
                    .collect()
            })
            .collect();
        channels.push(vec![65535; (w * h) as usize]);
        let psd = write_psd(w, h, 16, &channels, Some(&[3, b'D', b'i', b'e', 0, 0]));
        let dir = put_entry(
            &cache,
            &recipe,
            &[(b"p1.psd".to_vec(), psd.clone())],
            (&[], &[]),
            true,
        );
        assert!(dir.join("p1.psd.gz").is_file());
        let whole = fetch(&cache, &input(), 1, &recipe, false).unwrap();
        let mut rows = fetch_rows(&cache, &input(), 1, &recipe, false, 1 << 26).unwrap();
        let tmp = cache.root().join("tmp");
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 0, "{}", tmp.display());
        same_as_whole(&mut rows.rows, &whole.rendered);
        assert_eq!(whole.rendered.plates.len(), 5);
        // png16m is not read by rows.
        let png = Recipe::new(Device::Png16m, 72);
        assert_eq!(
            cache_code(fetch_rows(&cache, &input(), 1, &png, false, 1 << 26)),
            "args"
        );
        // A damaged byte of channel data in the packed PSD (the index untouched): an
        // error `cache` on both paths, not samples of the damaged file.
        let mut damaged = psd;
        *damaged.last_mut().unwrap() ^= 0xff;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::new(1));
        encoder.write_all(&damaged).unwrap();
        fs::write(dir.join("p1.psd.gz"), encoder.finish().unwrap()).unwrap();
        assert_eq!(
            cache_code(fetch(&cache, &input(), 1, &recipe, false)),
            "cache"
        );
        assert_eq!(
            cache_code(fetch_rows(&cache, &input(), 1, &recipe, false, 1 << 26)),
            "cache"
        );
    }
}
