//! A5: synthetics of text with gs. The hashes of the reference planes are in `tests/text.tsv`: a
//! row per case × device × resolution: name, device, ppi, sha256 of the input, size, the hash of
//! the plane set (as `tests/synthetic.tsv`; `left:` the own hash of a show left out where gs
//! draws, [`Expect::LeftOut`]).
//!
//! - `hashes`: everywhere, without gs: the own render against the file.
//! - `with_gs`: on macOS: the gs reference by the recipe with the font map (R13) against the file
//!   and against the own render; the gs result from the table §19 (K, box) is one more check.
//!   Outside macOS a skip; `PDFE_GSREF_SKIP=1` is an explicit skip.
//! - Regenerating the file is only from the gs references: `PDFE_RENDER_REGEN=1 cargo test -p
//!   ifpdf-render --test text`.
//! - `PDFE_TEXT_ONLY=<substring>`: only the cases with the substring in the name (debugging).
//!
//! Catches: a glyph raster of the own render ≠ gs (fonts, render modes, Type 3); axes: 300 ppi
//! everywhere — sub-pixel advance; 600 ppi and up for family T, §19 Type 3 and the explicit
//! 1200/2400/4800 rows — the glyph cache threshold; `psdcmyk16` at 72 ppi — 16-bit samples.
//!

#[path = "text/build.rs"]
mod build;
#[path = "text/cases.rs"]
mod cases;
mod common;
#[path = "stroke/contour.rs"]
mod contour;
#[path = "text/families.rs"]
mod families;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Check, Equivalent, Expect};
use common::*;
use ifpdf_render::{Bits, Error, Options};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/text.tsv");
const HINT: &str = "recompute: PDFE_RENDER_REGEN=1 cargo test -p ifpdf-render --test text";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Device {
    Tiffsep,
    Psd16,
}

impl Device {
    const ALL: [Device; 2] = [Device::Tiffsep, Device::Psd16];

    fn name(self) -> &'static str {
        match self {
            Device::Tiffsep => "tiffsep",
            Device::Psd16 => "psdcmyk16",
        }
    }

    fn bits(self) -> Bits {
        match self {
            Device::Tiffsep => Bits::Eight,
            Device::Psd16 => Bits::Sixteen,
        }
    }

    /// Bytes per component of the gs frame.
    fn bytes(self) -> u64 {
        match self {
            Device::Tiffsep => 1,
            Device::Psd16 => 2,
        }
    }

    fn gsref(self) -> gsref::Device {
        match self {
            Device::Tiffsep => gsref::Device::Tiffsep,
            Device::Psd16 => gsref::Device::Psdcmyk16,
        }
    }
}

struct Job<'a> {
    case: &'a Case,
    device: Device,
    ppi: u32,
}

impl Job<'_> {
    fn key(&self) -> (String, &'static str, u32) {
        (self.case.name.clone(), self.device.name(), self.ppi)
    }

    /// Whether the row is in [`WIDTH_ROWS`].
    fn by_gs_mode(&self) -> bool {
        let mut rows = WIDTH_ROWS.iter();
        rows.any(|(name, ppis)| self.case.name == *name && ppis.contains(&self.ppi))
    }

    /// The options of the job; the rules of gs for a row of [`WIDTH_ROWS`].
    fn options(&self, draft: bool) -> Options {
        let mut o = self.standard_options(draft);
        if self.by_gs_mode() {
            common::gs_rules(&mut o, true);
        }
        o
    }

    fn standard_options(&self, draft: bool) -> Options {
        let mut o = common::gs_options(self.ppi);
        o.bits = self.device.bits();
        o.draft = draft;
        o
    }

    /// The reference recipe at `ppi`: the `gsref.txt` profiles and the font map (R13); for
    /// [`Case::symbolic`] with the symbolic fonts of the engine.
    ///
    fn recipe(&self, ppi: u32) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), ppi);
        r.profiles = Some(Set::Gsref.recipe());
        assert!(r.fonts);
        if self.case.symbolic {
            r.symbol_fonts = symbol_fonts();
        }
        r
    }

    /// The gs input and its resolution: for the contour it is the contour of the pieces of its own
    /// stroke at 72 ppi ([`Equivalent::Contour`]), otherwise [`Case::gs_pdf`] at the resolution of
    /// the job.
    fn gs_input(&self) -> Result<(Vec<u8>, u32), String> {
        match self.case.gs_pdf() {
            Some(pdf) => Ok((pdf.to_vec(), self.ppi)),
            None => contour::contour(&self.case.pdf, 1, &self.options(false))
                .1
                .map(|pdf| (pdf, 72))
                .ok_or_else(|| "contour: the render of the case failed".to_string()),
        }
    }
}

/// The symbolic fonts of the engine: the name `/BaseFont` → the bytes of the substitute `.pfa`
/// (`ifpdf_content::substitute::SYMBOLIC`, `ifpdf_font::fontmap::SYMBOLIC_FILES`).
///
fn symbol_fonts() -> Vec<gsref::fonts::SymbolFont> {
    ifpdf_content::substitute::SYMBOLIC
        .iter()
        .map(|(name, file)| {
            let (_, bytes) = ifpdf_font::fontmap::SYMBOLIC_FILES
                .iter()
                .find(|(f, _)| f == file)
                .expect("the file of the symbolic substitution");
            let name = std::str::from_utf8(name).expect("the name of the symbolic font");
            gsref::fonts::SymbolFont::new(name, std::sync::Arc::from(*bytes))
        })
        .collect()
}

/// Whether the debugging filter `PDFE_TEXT_ONLY` is set: then it alone picks the rows that run.
fn only() -> bool {
    std::env::var("PDFE_TEXT_ONLY").is_ok_and(|part| !part.is_empty())
}

fn selected(cases: Vec<Case>) -> Vec<Case> {
    match std::env::var("PDFE_TEXT_ONLY") {
        Ok(part) if !part.is_empty() => cases
            .into_iter()
            .filter(|c| part.split(',').any(|p| c.name.contains(p)))
            .collect(),
        _ => cases,
    }
}

/// Whether a job runs (a job's cost is mostly fixed, so the cut drops whole jobs): the
/// resolution rule [`families::at_resolution`] (shared with `substitute.rs`); `psdcmyk16` at
/// 72 ppi and at the explicit 1200/2400/4800-ppi rows only — glyphs in K change only the
/// sample type at 16 bits.
fn kept(case: &Case, device: Device, ppi: u32) -> bool {
    let resolution = families::at_resolution(&case.name, ppi);
    let depth = device == Device::Tiffsep || ppi == 72 || ppi >= 1200;
    resolution && depth
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        for device in Device::ALL {
            for &ppi in &case.ppis {
                if kept(case, device, ppi) {
                    jobs.push(Job { case, device, ppi });
                }
            }
        }
    }
    jobs
}

#[derive(Clone, Debug, PartialEq)]
struct Row {
    sha256: String,
    size: String,
    hash: String,
}

fn read_file() -> BTreeMap<(String, String, u32), Row> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, device, ppi, sha256, size, hash] = cols[..] else {
            panic!("row of text.tsv: {line}")
        };
        rows.insert(
            (name.to_string(), device.to_string(), ppi.parse().unwrap()),
            Row {
                sha256: sha256.into(),
                size: size.into(),
                hash: hash.into(),
            },
        );
    }
    rows
}

fn ours(pdf: &[u8], options: &Options) -> Result<gsref::Rendered, Error> {
    rendered(pdf, options).map(|r| to_gsref(&r.plates))
}

fn rendered(pdf: &[u8], options: &Options) -> Result<ifpdf_render::Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options)
}

/// The own render reduced to what the checks take (the hash, the size, the `pdf.by_standard`
/// texts), once per process for the input and settings (`hashes` and `with_gs` take one render).
///
fn own(pdf: &[u8], options: &Options) -> Result<common::shared::Seen, Error> {
    common::shared::seen(pdf, options, rendered)
}

/// The runs whose gs frame ([`Case::gs_frame`]) is at most 4 GB, and the rest: those are not run
/// with gs, their file rows remain.
fn fit(jobs: Vec<Job<'_>>) -> (Vec<Job<'_>>, Vec<Job<'_>>) {
    jobs.into_iter()
        .partition(|job| job.case.gs_frame(job.ppi, job.device.bytes()) <= cases::FRAME_LIMIT)
}

/// The gs reference: one gs process at a time, the own render in the threads of [`parallel`].
///
fn reference(
    cache: &gsref::Cache,
    input: &gsref::Input,
    recipe: &gsref::Recipe,
) -> Result<gsref::Rendered, String> {
    // `PDFE_TEXT_CACHE_ONLY=1`: only the cache entries, gs is not started (debugging while the only
    // gs is busy with another measurement).
    if std::env::var_os("PDFE_TEXT_CACHE_ONLY").is_some()
        && !cache.entry_dir(input, 1, recipe).is_dir()
    {
        return Err("not in the cache (PDFE_TEXT_CACHE_ONLY)".into());
    }
    static GS: Mutex<()> = Mutex::new(());
    common::shared::reference(cache, input, recipe, &GS)
        .map(|(r, _)| r)
        .map_err(|e| format!("{e:?}"))
}

/// The jobs in threads: at most 4.
fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(4);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(k) else { break };
                    let value = f(job);
                    out.lock().unwrap()[k] = Some(value);
                }
            });
        }
    });
    out.into_inner()
        .unwrap()
        .into_iter()
        .map(Option::unwrap)
        .collect()
}

/// The number of records of a refused font of the own render ([`Expect::LeftOut`]).
fn font_records(pdf: &[u8], options: &Options) -> Result<usize, Error> {
    rendered(pdf, options).map(|r| {
        (r.omitted.list.iter())
            .filter(|o| matches!(o.reason, "font" | "unmodelled"))
            .count()
    })
}

/// The rows with a stem along an axis stroked under `/SA true`, a pixel thick and more. By the
/// standard such a line is as thick as its width asks (ISO 32000-2 10.7.5), in gs up to a pixel
/// thicker: the row is 'matched' in the gs mode, and by default gives another picture with its
/// record.
const WIDTH_ROWS: [(&str, &[u32]); 2] = [("О-tr1-sa", &[72, 150, 300]), ("О-tr1-thin-sa", &[300])];

/// The result of the own side: a hash or an expectation. A
/// 'matched' row has `pdf.by_standard` exactly for a known difference from the standard: a
/// behaviour by the standard where gs differs always comes with a warning, and without a
/// difference there is none.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    if job.by_gs_mode() {
        let render = |options: &Options| {
            own(&job.case.pdf, options).map_err(|e| format!("render by width: {e}"))
        };
        let mine = render(&job.standard_options(false))?;
        if mine.hash == render(&job.options(false))?.hash {
            return Err("by the standard = the gs mode, but the row is in WIDTH_ROWS".into());
        }
        if !mine.noted.iter().any(|text| text.contains("10.7.5")) {
            return Err("no pdf.by_standard with 10.7.5".into());
        }
    }
    let draft = |r: common::shared::Seen| (r.hash.clone(), r.size());
    match &job.case.expect {
        Expect::Match => {
            let r = own(&job.case.pdf, &job.options(false)).map_err(|e| format!("рендер: {e}"))?;
            let noted = r.noted.clone();
            match (&job.case.standard, noted.is_empty()) {
                // The clauses of the difference ('§9.6.6.4', 'table 115') are in the text of the
                // warning.
                (Some((_, clause)), _)
                    if !clause
                        .trim_start_matches("ISO 32000-1 ")
                        .split(", ")
                        .all(|item| noted.iter().any(|text| text.contains(item))) =>
                {
                    return Err(format!(
                        "no pdf.by_standard with {clause}: {}",
                        noted.join(" | ")
                    ));
                }
                // Below 150 ppi the initial `/SA` in gs is `true`, by the standard `false`: a
                // stroke without an explicit `/SA` goes into the count of differences also where
                // the pixels are the same. As in `stroke.rs`: the same result and no warning on the
                // input with an explicit `/SA false`; the comparison with gs is by the file
                // (`hashes`, `with_gs`).
                (None, false) if job.ppi < 150 => {
                    let explicit = own(&sa_false(&job.case.pdf), &job.options(false))
                        .map_err(|e| format!("рендер с /SA false: {e}"))?;
                    if explicit.hash != r.hash || !explicit.noted.is_empty() {
                        return Err(format!(
                            "pdf.by_standard without a difference: {}",
                            noted.join(" | ")
                        ));
                    }
                }
                (None, false) => {
                    return Err(format!(
                        "pdf.by_standard without a difference: {}",
                        noted.join(" | ")
                    ));
                }
                _ => {}
            }
            Ok(draft(r))
        }
        Expect::LeftOut => {
            let r = own(&job.case.pdf, &job.options(false)).map_err(|e| format!("рендер: {e}"))?;
            let records = common::shared::memo(&job.case.pdf, &job.options(false), font_records)
                .map_err(|e| format!("рендер: {e}"))?;
            if records == 0 {
                return Err("left out, but no font record".into());
            }
            Ok(draft(r))
        }
    }
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: skipped, the file is being regenerated");
        return;
    }
    let cases = selected(cases::all());
    let (jobs, _) = common::shared::sample("text hashes", jobs(&cases), only());
    let file = read_file();
    let results = parallel(&jobs, |job| {
        let sha = job.case.input_sha();
        let (name, device, ppi) = job.key();
        let Some(row) = file.get(&(name.clone(), device.to_string(), ppi)) else {
            return Err(format!("{name} {device} {ppi}: no row in the file; {HINT}"));
        };
        if row.sha256 != sha {
            return Err(format!("{name} {device} {ppi}: вход изменился; {HINT}"));
        }
        // The contour is an equivalent input only if the own render of it is the same as that of
        // the case.
        if job.case.gs_pdf().is_none() {
            let mut o = common::gs_options(72);
            o.bits = job.device.bits();
            let same = job
                .gs_input()
                .and_then(|(pdf, _)| own(&pdf, &o).map_err(|e| format!("contour render: {e}")))
                .and_then(|theirs| {
                    let mine = own(&job.case.pdf, &job.options(false))
                        .map_err(|e| format!("рендер: {e}"))?;
                    Ok(theirs.hash == mine.hash)
                });
            match same {
                Ok(true) => {}
                Ok(false) => {
                    return Err(format!(
                        "{name} {device} {ppi}: own render of the contour ≠ own render of the case"
                    ));
                }
                Err(e) => return Err(format!("{name} {device} {ppi}: {e}")),
            }
        }
        match own_result(job) {
            Ok((hash, size))
                if hash
                    == (row.hash.strip_prefix("std:"))
                        .or_else(|| row.hash.strip_prefix("left:"))
                        .unwrap_or(&row.hash)
                    && (size == "-" || size == row.size) =>
            {
                Ok(())
            }
            Ok((hash, size)) => Err(format!(
                "{name} {device} {ppi}: свой {hash} {size}, файл {} {}",
                row.hash, row.size
            )),
            Err(e) => Err(format!("{name} {device} {ppi}: {e}")),
        }
    });
    let errors: Vec<String> = results.into_iter().filter_map(Result::err).collect();
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "text synthetics: {} of {total} are wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("text synthetics: {total} of {total} by the file");
}

//
//
#[test]
fn counts() {
    let cases = cases::all();
    let mut numbers = std::collections::BTreeSet::new();
    for case in &cases {
        if let Some(rest) = case.name.strip_prefix("§19-") {
            let n: u32 = rest.split('-').next().unwrap().parse().unwrap();
            numbers.insert(n);
        }
    }
    let want: std::collections::BTreeSet<u32> =
        (1..=231).filter(|n| !(213..=220).contains(n)).collect();
    let lost: Vec<u32> = want.difference(&numbers).copied().collect();
    assert!(lost.is_empty(), "no cases of §19: {lost:?}");
    let mut line = Vec::new();
    for (family, least) in [
        ("П", 40),
        ("Р", 20),
        ("Ш", 35),
        ("К", 30),
        ("О", 15),
        ("Т", 15),
        ("Н", 18),
    ] {
        let count = cases
            .iter()
            .filter(|c| c.name.starts_with(&format!("{family}-")))
            .count();
        assert!(count >= least, "family {family}: {count} < {least}");
        line.push(format!("{family} {count}"));
    }
    let jobs = jobs(&cases).len();
    eprintln!(
        "cases: {} (§19: {} numbers; {}); runs: {jobs}",
        cases.len(),
        numbers.len(),
        line.join(", ")
    );
}

/// The page frame of each run is at most 4 GB (the load rule of 2026-11-29): a high density goes on
/// a small MediaBox; the page frame in gs ([`Case::gs_page`], `psdcmyk16`) is at most the recipe's
/// `-dMaxBitmap`: gs draws the page in one pass, without bands. It prints the largest frame and the
/// runs whose gs frame ([`Case::gs_frame`]) is above 4 GB.
#[test]
fn frames_fit() {
    let cases = cases::all();
    let mut worst = (0u64, String::new());
    let mut over = Vec::new();
    for case in &cases {
        for &ppi in &case.ppis {
            let frame = case.frame(ppi);
            if frame > cases::FRAME_LIMIT {
                over.push(format!("{} {ppi}: {frame} байт", case.name));
            }
            let page = case.gs_page(ppi, Device::Psd16.bytes());
            if page > cases::gs_max_bitmap() {
                over.push(format!("{} {ppi}: gs frame {page} bytes, bands", case.name));
            }
            if frame > worst.0 {
                worst = (frame, format!("{} {ppi}", case.name));
            }
        }
    }
    eprintln!("largest page frame: {} bytes: {}", worst.0, worst.1);
    let all = jobs(&cases);
    let total = all.len();
    let (_, heavy) = fit(all);
    let mut by: std::collections::BTreeMap<(&str, u32), usize> = Default::default();
    for job in &heavy {
        *by.entry((job.device.name(), job.ppi)).or_default() += 1;
    }
    eprintln!("gs frame over 4 GB: {} of {total} runs {by:?}", heavy.len());
    if let Some(dir) = std::env::var_os("PDFE_TEXT_DUMP") {
        for case in selected(cases.clone()) {
            fs::write(
                Path::new(&dir).join(format!("{}.pdf", case.name)),
                &case.pdf,
            )
            .unwrap();
            // The equivalent file of a known difference from the standard is next to it.
            match &case.standard {
                Some((Equivalent::Page(pdf), _)) => {
                    fs::write(Path::new(&dir).join(format!("{}.std.pdf", case.name)), pdf).unwrap();
                }
                // The contour is at the 72 ppi of the case.
                Some((Equivalent::Contour, _)) => {
                    if let Some(pdf) = contour::contour(&case.pdf, 1, &common::gs_options(72)).1 {
                        fs::write(
                            Path::new(&dir).join(format!("{}.std72.pdf", case.name)),
                            pdf,
                        )
                        .unwrap();
                    }
                }
                None => {}
            }
        }
    }
    if std::env::var_os("PDFE_TEXT_FRAMES").is_some() {
        for case in &cases {
            for &ppi in case.ppis.iter().filter(|d| **d >= 1200) {
                eprintln!(
                    "{} {ppi}: {:?} pt, {} байт",
                    case.name,
                    case.size,
                    case.frame(ppi)
                );
            }
        }
    }
    assert!(
        over.is_empty(),
        "frame not by the rule:\n{}",
        over.join("\n")
    );
}

/// Method e12 (family N): a non-embedded font by the map and the embedded Liberation give the same
/// pixels: in the file (the gs references) the hashes of the pairs are equal; the own ones equal
/// the file (`hashes`).
#[test]
fn same_pixels() {
    let cases = cases::all();
    let file = read_file();
    let mut pairs = 0;
    for case in cases.iter().filter(|c| c.same.is_some()) {
        let other = case.same.as_deref().unwrap();
        for device in Device::ALL {
            // The jobs of the axis rule ([`kept`]) only: the file has no other rows.
            for &ppi in case.ppis.iter().filter(|&&ppi| kept(case, device, ppi)) {
                let row = |name: &str| file.get(&(name.to_string(), device.name().into(), ppi));
                let (Some(a), Some(b)) = (row(&case.name), row(other)) else {
                    panic!(
                        "{} {} {ppi}: no rows of the pair; {HINT}",
                        case.name,
                        device.name()
                    );
                };
                assert_eq!(
                    a.hash,
                    b.hash,
                    "{} = {other}, {} {ppi}",
                    case.name,
                    device.name()
                );
                pairs += 1;
            }
        }
    }
    assert!(pairs > 0);
}

/// The plane rasters in PGM: the own and the reference.
fn dump(dir: &Path, name: &str, ours: &gsref::Rendered, reference: &gsref::Rendered) {
    for (tag, r) in [("ours", ours), ("gs", reference)] {
        for (k, plane) in r.plates.iter().enumerate() {
            let bytes: Vec<u8> = match &plane.ink {
                gsref::Samples::U8(v) => v.iter().map(|x| 255 - x).collect(),
                gsref::Samples::U16(v) => v.iter().map(|x| 255 - (x >> 8) as u8).collect(),
            };
            let mut out = format!("P5\n{} {}\n255\n", r.width, r.height).into_bytes();
            out.extend_from_slice(&bytes);
            let _ = fs::write(dir.join(format!("{name}-{tag}-{k}.pgm")), out);
        }
    }
}

/// The painted pixels of the plate `k` (0 is C, 1 is M, 3 is K) and the box (columns, rows). The
/// box: (first, last) column and row.
type Frame = ((i32, i32), (i32, i32));

fn painted(r: &gsref::Rendered, k: usize) -> (u64, Option<Frame>) {
    let Some(plane) = r.plates.get(k) else {
        return (0, None);
    };
    let w = r.width as usize;
    let on: Vec<usize> = match &plane.ink {
        gsref::Samples::U8(v) => v
            .iter()
            .enumerate()
            .filter(|(_, x)| **x != 0)
            .map(|(i, _)| i)
            .collect(),
        gsref::Samples::U16(v) => v
            .iter()
            .enumerate()
            .filter(|(_, x)| **x != 0)
            .map(|(i, _)| i)
            .collect(),
    };
    if on.is_empty() {
        return (0, None);
    }
    let cols = on.iter().map(|i| (i % w) as i32);
    let rows = on.iter().map(|i| (i / w) as i32);
    let frame = (
        (cols.clone().min().unwrap(), cols.max().unwrap()),
        (rows.clone().min().unwrap(), rows.max().unwrap()),
    );
    (on.len() as u64, Some(frame))
}

/// The result of the table §19 against the gs reference.
fn table(check: &Check, r: &gsref::Rendered) -> Result<(), String> {
    let mut errors = Vec::new();
    for (k, want, name) in [(3, check.k, "K"), (0, check.c, "C"), (1, check.m, "M")] {
        if let Some(want) = want {
            let (got, _) = painted(r, k);
            if got != want {
                errors.push(format!("{name} {got}, in the table {want}"));
            }
        }
    }
    let (_, frame) = painted(r, 3);
    if let Some(cols) = check.cols
        && frame.map(|f| f.0) != Some(cols)
    {
        errors.push(format!(
            "columns K {:?}, in the table {cols:?}",
            frame.map(|f| f.0)
        ));
    }
    if let Some(rows) = check.rows
        && frame.map(|f| f.1) != Some(rows)
    {
        errors.push(format!(
            "rows K {:?}, in the table {rows:?}",
            frame.map(|f| f.1)
        ));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join(", "))
    }
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "regenerating the file: only with gs on macOS");
        return;
    }
    let cases = selected(cases::all());
    let (jobs, _) = common::shared::sample("text with_gs", jobs(&cases), only());
    let (jobs, heavy) = fit(jobs);
    let cache = cache();
    let inputs = Temp::new("text-inputs");
    let out = Temp::new("text-diff");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    struct Res {
        line: Option<String>,
        error: Option<String>,
        table: Option<String>,
    }
    let results = parallel(&jobs, |job| {
        let (name, device, ppi) = job.key();
        let sha = job.case.input_sha();
        let (pdf, gs_ppi) = match job.gs_input() {
            Ok(v) => v,
            Err(e) => {
                return Res {
                    line: None,
                    error: Some(format!("{name} {device} {ppi}: {e}")),
                    table: None,
                };
            }
        };
        let input = input(&inputs.0, &name, &pdf);
        let reference = match reference(&cache, &input, &job.recipe(gs_ppi)) {
            Ok(r) => r,
            Err(e) => {
                return Res {
                    line: None,
                    error: Some(format!("{name} {device} {ppi}: нет эталона gs: {e}")),
                    table: None,
                };
            }
        };
        let gs_hash = plates_hash(&reference);
        let size = format!("{}x{}", reference.width, reference.height);
        let left_out = matches!(job.case.expect, Expect::LeftOut);
        let mut errors = Vec::new();
        let stored = if left_out {
            // A show left out where gs draws: the own hash, with its `font` record.
            match own_result(job) {
                Ok((hash, _)) => format!("left:{hash}"),
                Err(e) => {
                    errors.push(e);
                    "-".into()
                }
            }
        } else if job.case.standard.is_some() {
            // A known difference of gs from the standard: the gs hash on the equivalent file.
            format!("std:{gs_hash}")
        } else {
            gs_hash.clone()
        };
        let line = format!("{name}\t{device}\t{ppi}\t{sha}\t{size}\t{stored}");
        if !regen {
            match file.get(&(name.clone(), device.to_string(), ppi)) {
                Some(row) if row.sha256 == sha && row.hash == stored => {}
                Some(row) if row.sha256 != sha => errors.push(format!("вход изменился; {HINT}")),
                Some(_) => errors.push(format!("reference changed; {HINT}")),
                None => errors.push(format!("no row in the file; {HINT}")),
            }
        }
        // The text stroke by the standard: the gs mode (`Options::gs_mode`) on the original file
        // is byte for byte gs, and the rule of the standard changes the result.
        //
        if let Some((_, clause)) = &job.case.standard
            && *clause == cases::TEXT_STROKE
            && let Err(e) = gs_mode_check(job, &cache, &inputs.0)
        {
            errors.push(e);
        }
        if let Some(page) = &job.case.gs_reading
            && let Err(e) = gs_reading_check(job, page, &cache, &inputs.0)
        {
            errors.push(e);
        }
        match own(&job.case.pdf, &job.options(false)) {
            Ok(seen) if seen.hash != gs_hash => {
                // The raster of the difference: the same render again (principle 5).
                match ours(&job.case.pdf, &job.options(false)) {
                    Ok(side) => {
                        let results = gsref::compare(&side, &reference, &thresholds);
                        let diff: Vec<String> = results
                            .units
                            .iter()
                            .filter(|u| u.diff > 0)
                            .map(|u| {
                                format!(
                                    "{} diff {} real {}",
                                    String::from_utf8_lossy(&u.name),
                                    u.diff,
                                    u.real
                                )
                            })
                            .collect();
                        let stem = format!("{name}-{device}-{ppi}");
                        if left_out {
                            eprintln!("{stem}: left out, own ≠ gs: {}", diff.join(", "));
                        } else {
                            dump(&out.0, &stem, &side, &reference);
                            errors.push(format!(
                                "own ≠ gs: {:?}, size {}x{} / {size}; {}",
                                results.verdict(),
                                side.width,
                                side.height,
                                diff.join(", ")
                            ));
                        }
                    }
                    Err(e) => errors.push(format!("рендер: {e}")),
                }
            }
            Ok(_) if left_out => {
                errors.push("left out, but the own matched gs: the line is stale".into());
            }
            Ok(_) => {}
            Err(e) => errors.push(format!("рендер: {e}")),
        }
        let table = match &job.case.check {
            Some(check) if check.ppi == ppi && job.device == Device::Tiffsep => {
                table(check, &reference)
                    .err()
                    .map(|e| format!("{name}: {e}"))
            }
            _ => None,
        };
        Res {
            line: Some(line),
            error: (!errors.is_empty())
                .then(|| format!("{name} {device} {ppi}: {}", errors.join("; "))),
            table,
        }
    });
    let errors: Vec<String> = results.iter().filter_map(|r| r.error.clone()).collect();
    let tables: Vec<String> = results.iter().filter_map(|r| r.table.clone()).collect();
    if !tables.is_empty() {
        eprintln!(
            "result of gs against the table of cases: {} differences:\n{}",
            tables.len(),
            tables.join("\n")
        );
    }
    if regen {
        // Regenerating a part (`PDFE_TEXT_ONLY`) keeps the other rows of the file; the order is the
        // order of the cases.
        let fresh: BTreeMap<(String, String, u32), String> = results
            .iter()
            .filter_map(|r| r.line.clone())
            .map(|line| {
                let cols: Vec<&str> = line.split('\t').collect();
                (
                    (
                        cols[0].to_string(),
                        cols[1].to_string(),
                        cols[2].parse().unwrap(),
                    ),
                    line,
                )
            })
            .collect();
        let all = cases::all();
        let mut text = String::from(
            "# Synthetics of text: name\tdevice\tppi\tsha256 of the input\tsize\thash of the \
             gs plates or the expectation; std: — the hash of gs on an equivalent file (where \
             gs differs from the standard). Recomputed only from the gs references.\n",
        );
        for job in self::jobs(&all) {
            let (name, device, ppi) = job.key();
            let key = (name, device.to_string(), ppi);
            let line = match (fresh.get(&key), file.get(&key)) {
                (Some(line), _) => line.clone(),
                (None, Some(row)) => format!(
                    "{}\t{}\t{}\t{}\t{}\t{}",
                    key.0, key.1, key.2, row.sha256, row.size, row.hash
                ),
                (None, None) => continue,
            };
            text.push_str(&line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("text.tsv regenerated");
    }
    let total = jobs.len();
    if !heavy.is_empty() {
        eprintln!(
            "not run with gs: the gs frame is over 4 GB: {} runs",
            heavy.len()
        );
    }
    if errors.is_empty() {
        eprintln!("text synthetics with gs: {total} of {total}");
        return;
    }
    let kept: PathBuf = out.keep();
    panic!(
        "text synthetics with gs: {} of {total} are wrong (rasters: {}):\n{}",
        errors.len(),
        kept.display(),
        errors.join("\n")
    );
}

/// The gs mode for the known difference of the text stroke: the own render of the original file
/// with the gs rules (the pen Trm × CTM, the dash in text space, the string by fill, then by
/// stroke) equals gs on it, and the render by the standard does not.
fn gs_mode_check(job: &Job<'_>, cache: &gsref::Cache, dir: &Path) -> Result<(), String> {
    let (name, ..) = job.key();
    let input = input(dir, &name, &job.case.pdf);
    let reference = reference(cache, &input, &job.recipe(job.ppi))
        .map_err(|e| format!("no gs reference of the original: {e}"))?;
    let mut o = job.options(false);
    common::gs_rules(&mut o, true);
    let gs_mode = own(&job.case.pdf, &o).map_err(|e| format!("режим gs: {e}"))?;
    let mine = own(&job.case.pdf, &job.options(false)).map_err(|e| format!("рендер: {e}"))?;
    if gs_mode.hash != plates_hash(&reference) {
        return Err("the gs mode ≠ gs on the original file".into());
    }
    if gs_mode.hash == mine.hash {
        return Err("by the standard = the gs mode: the rule changes nothing".into());
    }
    Ok(())
}

/// gs on the original file is byte for byte the own render of the page of the gs reading, and the
/// rule of the standard changes the result.
fn gs_reading_check(
    job: &Job<'_>,
    page: &[u8],
    cache: &gsref::Cache,
    dir: &Path,
) -> Result<(), String> {
    let (name, ..) = job.key();
    let input = input(dir, &name, &job.case.pdf);
    let reference = reference(cache, &input, &job.recipe(job.ppi))
        .map_err(|e| format!("no gs reference of the original: {e}"))?;
    let reading = own(page, &job.options(false)).map_err(|e| format!("gs reading: {e}"))?;
    let mine = own(&job.case.pdf, &job.options(false)).map_err(|e| format!("рендер: {e}"))?;
    if reading.hash != plates_hash(&reference) {
        return Err("gs reading ≠ gs on the original file".into());
    }
    if reading.hash == mine.hash {
        return Err("by the standard = gs reading: the rule changes nothing".into());
    }
    Ok(())
}

/// A5, one run: the reference of the cases without non-embedded fonts by the recipe without the map
/// is the same as in the file (the map changes only the non-embedded ones). `cargo test -p
/// ifpdf-render --test text -- --ignored without_map`.
#[test]
#[ignore]
fn without_map() {
    if !gs_ready("without_map") {
        return;
    }
    let cases: Vec<Case> = selected(cases::all())
        .into_iter()
        .filter(|c| !c.unembedded && !matches!(c.expect, Expect::LeftOut))
        .collect();
    let (jobs, _) = fit(jobs(&cases));
    let cache = cache();
    let inputs = Temp::new("text-nomap");
    let file = read_file();
    let errors: Vec<String> = parallel(&jobs, |job| {
        let (name, device, ppi) = job.key();
        let (pdf, gs_ppi) = match job.gs_input() {
            Ok(v) => v,
            Err(e) => return Some(format!("{name} {device} {ppi}: {e}")),
        };
        let input = input(&inputs.0, &name, &pdf);
        let mut recipe = job.recipe(gs_ppi);
        recipe.fonts = false;
        let reference = match reference(&cache, &input, &recipe) {
            Ok(r) => r,
            Err(e) => return Some(format!("{name} {device} {ppi}: нет эталона: {e}")),
        };
        let hash = plates_hash(&reference);
        let row = file.get(&(name.clone(), device.to_string(), ppi))?;
        let stored = row
            .hash
            .strip_prefix("draft:")
            .or_else(|| row.hash.strip_prefix("std:"))
            .unwrap_or(&row.hash);
        (stored != hash)
            .then(|| format!("{name} {device} {ppi}: another reference without the map"))
    })
    .into_iter()
    .flatten()
    .collect();
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "without the map: {} of {total} are wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("without the map: {total} of {total}: the same reference");
}

/// The text stroke under the compositor: for text without its own transparency (`ca`, `CA` 1,
/// Normal) modes 1 and 2 on a page with the compositor (`/ca 0.999` in the resources, not used)
/// give the same planes as on a page without it: the glyph stroke as a union of pieces built once
/// (ISO 32000-1 §11.6.2), and a fill, then a stroke along the glyph (§9.3.6) with different
/// colours and overlapping glyphs; in the gs mode the same. Under the compositor there is neither
/// a refusal nor a skip.
#[test]
fn text_stroke_under_compositor_equals_plain() {
    let page = |mode: u8, compositor: bool| {
        let mut page = build::Page::new(
            120.0,
            60.0,
            vec![cases::ls_font()],
            format!("0 1 0 0 k 0 0 0 1 K 3 w BT /F0 40 Tf -12 Tc 10 12 Td {mode} Tr (HAV) Tj ET"),
        );
        if compositor {
            page.resources = "/ExtGState << /On << /ca 0.999 >> >>".into();
        }
        page.bytes()
    };
    for mode in [1u8, 2] {
        for gs in [false, true] {
            let mut options = common::gs_options(150);
            common::gs_rules(&mut options, gs);
            let rendered = |pdf: &[u8]| {
                let doc = open(pdf);
                let page = doc.page(1).unwrap().unwrap();
                render(&doc, &page, &options).unwrap()
            };
            let plain = rendered(&page(mode, false));
            let composed = rendered(&page(mode, true));
            assert!(
                composed.skipped.is_empty(),
                "mode {mode}, gs {gs}: {:?}",
                composed.skipped
            );
            assert_eq!(
                plates_hash(&to_gsref(&composed.plates)),
                plates_hash(&to_gsref(&plain.plates)),
                "mode {mode}, gs {gs}"
            );
        }
    }
}

/// The painting of plate K: yes/no per pixel, the width and the height.
fn black(plates: &ifpdf_render::Plates) -> (Vec<bool>, usize, usize) {
    let ink = match &plates.planes[3].samples {
        ifpdf_render::Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
        ifpdf_render::Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
    };
    (ink, plates.width as usize, plates.height as usize)
}

/// The colourant runs of a row `y`: `[start, end)`.
fn row_runs(ink: &[bool], width: usize, y: usize) -> Vec<(usize, usize)> {
    let row = &ink[y * width..(y + 1) * width];
    let mut runs = Vec::new();
    let mut x = 0;
    while x < width {
        if row[x] {
            let start = x;
            while x < width && row[x] {
                x += 1;
            }
            runs.push((start, x));
        } else {
            x += 1;
        }
    }
    runs
}

/// The stroke of a glyph path under a Trm that is not a similarity: the pen is the CTM with the
/// thickness `w` (ISO 32000-1 §9.3.6: 'parameters affecting those operations, such as line width,
/// shall be interpreted in user space rather than in text space'). `4 w`, `50 Tz`, a slanted Tm
/// (the vertical edge of the glyph is tilted by θ, tan θ = 0.25; the horizontal one stays
/// horizontal), `1 Tr (I) Tj`: the stroke band along the normal to the edge, across the stem and
/// across the top edge, is the same, W = 4·ppi/72, at 72 and 300 ppi. A run of pixels across a band
/// of width W' (along a row at the stem W' = W / cos θ, along a column at the edge W' = W) when a
/// stroke piece is painted by 'any part' is from ⌈W'⌉ to ⌈W'⌉ + 1, that is W' + 1 ± 1. The gs pen
/// (Trm × CTM: a circle of radius h' = |Trm⁻¹·(hw, 0)| = 2h / size in text space) at `50 Tz` is
/// twice as thick across the horizontal edge: the rollback 'pen Trm × CTM' fails the test.
///
#[test]
fn text_stroke_pen_in_user_space() {
    const SKEW: f64 = 0.25;
    let content = format!("0 0 0 1 K 4 w BT /F0 300 Tf 50 Tz 1 0 {SKEW} 1 40 50 Tm 1 Tr (I) Tj ET");
    let pdf = build::Page::new(200.0, 300.0, vec![cases::ls_font()], content).bytes();
    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    let cos = 1.0 / (1.0 + SKEW * SKEW).sqrt();
    for ppi in [72u32, 300] {
        let rendered = render(&doc, &page, &common::gs_options(ppi)).unwrap();
        let (ink, width, height) = black(&rendered.plates);
        let band = 4.0 * f64::from(ppi) / 72.0;
        let rows: Vec<usize> = (0..height)
            .filter(|&y| ink[y * width..(y + 1) * width].iter().any(|&on| on))
            .collect();
        let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) else {
            panic!("{ppi} ppi: no stroke");
        };
        // The stem: in the middle of the height there are two bands (the left and right edges).
        let mid = row_runs(&ink, width, (top + bottom) / 2);
        assert_eq!(mid.len(), 2, "{ppi} ppi: the middle row {mid:?}");
        let any_part = |run: usize, exact: f64| (run as f64 - (exact + 1.0)).abs() <= 1.0;
        for (a, b) in &mid {
            assert!(
                any_part(b - a, band / cos),
                "{ppi} ppi: the stem band along the row {} px, expected {:.2} + 1 ± 1",
                b - a,
                band / cos
            );
        }
        // The top edge: the column in the middle between the stem bands, below the edge (by three
        // thicknesses: the band of the gs pen, twice as thick, is lower too).
        let below = row_runs(&ink, width, top + (3.0 * band).ceil() as usize);
        assert_eq!(
            below.len(),
            2,
            "{ppi} ppi: the row below the edge {below:?}"
        );
        let x = (below[0].1 + below[1].0) / 2;
        let Some(start) = (0..height).find(|&y| ink[y * width + x]) else {
            panic!("{ppi} ppi: no colourant in the column {x}");
        };
        let across = (start..height).take_while(|&y| ink[y * width + x]).count();
        assert!(
            any_part(across, band),
            "{ppi} ppi: the band of the top edge {across} px, expected {band:.2} + 1 ± 1"
        );
    }
}

/// The stroke of a glyph path that drew nothing (a glyph beyond the page) is not counted in the
/// differences and has no `pdf.by_standard` record; the same stroke on the page is counted and
/// recorded.
#[test]
fn text_stroke_off_page_not_counted() {
    let page = |x: u32| {
        build::Page::new(
            200.0,
            300.0,
            vec![cases::ls_font()],
            format!("0 0 0 1 K 4 w BT /F0 300 Tf 50 Tz 1 0 0.25 1 {x} 50 Tm 1 Tr (I) Tj ET"),
        )
        .bytes()
    };
    let noted = |r: &ifpdf_render::Rendered| {
        r.warnings.iter().any(|w| {
            w.code == ifpdf_content::BY_STANDARD && w.text.contains("9.3.6, glyphs stroked")
        })
    };
    let run = |pdf: &[u8]| {
        let doc = open(pdf);
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &common::gs_options(72)).unwrap()
    };
    let on = run(&page(40));
    assert!(
        on.spent.text_stroke_gs_differs > 0 && noted(&on),
        "{:?}",
        on.warnings
    );
    let off = run(&page(1000));
    assert_eq!(off.spent.text_stroke_gs_differs, 0);
    assert!(!noted(&off), "{:?}", off.warnings);
}

/// The gs pen beyond the f32 limit (Trm of the order of 10⁻³⁹: h' = |Trm⁻¹·(hw, 0)| = ∞) is the
/// branch of the standard, not a page refusal by the thickness limit; in the gs mode as well.
///
#[test]
fn text_stroke_tiny_trm_renders() {
    let tiny = format!("0.{}1", "0".repeat(19));
    let pdf = build::Page::new(
        100.0,
        100.0,
        vec![cases::ls_font()],
        format!("0 0 0 1 K 4 w BT /F0 {tiny} Tf {tiny} 0 0 {tiny} 50 50 Tm 1 Tr (I) Tj ET"),
    )
    .bytes();
    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    for gs in [false, true] {
        let mut options = common::gs_options(72);
        common::gs_rules(&mut options, gs);
        if let Err(e) = render(&doc, &page, &options) {
            panic!("gs mode {gs}: {e:?}");
        }
    }
}

/// Modes 2 and 6 under the compositor: each glyph is its own object (fill and stroke as one), as in
/// mode 0. Under a soft mask with `/TK false` the overlap of two glyphs of a show is a 'by the
/// standard' record (§9.3.8), not 'parts of one glyph' without a model: the records and skips of
/// the compositor are the same as in mode 0.
#[test]
fn text_fill_stroke_glyphs_under_compositor() {
    let page = |mode: u8| {
        let mut page = build::Page::new(
            200.0,
            100.0,
            vec![cases::ls_font()],
            format!("/M gs 0 0 0 1 k 0 0 0 1 K BT /F0 60 Tf -20 Tc 10 20 Td {mode} Tr (HH) Tj ET"),
        );
        page.resources = "/ExtGState << /M << /SMask << /S /Luminosity /G {o0} 0 R >> \
                          /TK false >> >>"
            .into();
        page.objects = vec![build::stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency \
             /CS /DeviceGray >>",
            b"0.6 g 0 0 200 100 re f",
        )];
        page.bytes()
    };
    let mut options = common::gs_options(72);
    options.draft = true;
    let notes = |mode: u8| {
        let doc = open(&page(mode));
        let page = doc.page(1).unwrap().unwrap();
        let r = render(&doc, &page, &options).unwrap();
        let standard: Vec<String> = r
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains("§9.3.8"))
            .map(|w| w.text.clone())
            .collect();
        let kinds: Vec<String> = r
            .skipped
            .iter()
            .flat_map(|m| m.kinds.iter().cloned())
            .collect();
        (standard, kinds)
    };
    let fill = notes(0);
    assert!(!fill.0.is_empty(), "mode 0: no record of §9.3.8");
    assert_eq!(notes(2), fill);
}

/// The check of the overlaps of the glyphs of a show in mode 2 under the compositor: 'H' 40 pt,
/// glyphs on top of each other (`Tc` = −width), `ca CA 0.5`, 150 ppi.
/// - `TK` false, one colourant: the overlap is a record at the second glyph, no check after that:
///   the growth of work from 8 to 16 glyphs is the same as with `TK` true (no check at all);
/// - `TK` true, different colourants (a fill over the stroke of the previous one is without a
///   record, the check goes to the end): the intersections are in the work, the copies of the
///   glyphs in the page memory: more than for the same page with one colourant;
/// - under a soft mask (`TK` false; the compositor's own check): the growth of work and memory from
///   8 to 16 glyphs is larger than without a mask.
#[test]
fn glyph_overlap_watch_counted() {
    let spent = |tk: bool, inks: &str, n: usize, mask: bool| -> ifpdf_render::Spent {
        let show = "H".repeat(n);
        let mut page = build::Page::new(
            120.0,
            60.0,
            vec![cases::ls_font()],
            format!("/E gs {inks} 1 w BT /F0 40 Tf -28.88 Tc 10 12 Td 2 Tr ({show}) Tj ET"),
        );
        let smask = if mask {
            "/SMask << /S /Luminosity /G {o0} 0 R >> "
        } else {
            ""
        };
        page.resources = format!("/ExtGState << /E << /ca 0.5 /CA 0.5 {smask}/TK {tk} >> >>");
        if mask {
            page.objects = vec![build::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 120 60] /Group << /S /Transparency \
                 /CS /DeviceGray >>",
                b"0.6 g 0 0 120 60 re f",
            )];
        }
        let doc = open(&page.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut options = common::gs_options(150);
        options.draft = true;
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        assert!(result.is_ok(), "{:?}", result.err());
        spent
    };
    let one = "0 0 0 1 k 0 0 0 1 K";
    let two = "1 0 0 0 k 0 0 0 1 K";
    let grow = |tk: bool, inks: &str, mask: bool| {
        let (a, b) = (spent(tk, inks, 8, mask), spent(tk, inks, 16, mask));
        (b.work - a.work, b.memory as i64 - a.memory as i64)
    };
    let plain = grow(true, one, false);
    assert_eq!(
        grow(false, one, false).0,
        plain.0,
        "comparison after the record"
    );
    let (watched, quiet) = (spent(true, two, 16, false), spent(true, one, 16, false));
    assert!(
        watched.work > quiet.work,
        "intersections outside the work: {} = {}",
        watched.work,
        quiet.work
    );
    assert!(
        watched.memory > quiet.memory,
        "glyph copies outside the memory: {} = {}",
        watched.memory,
        quiet.memory
    );
    let masked = grow(false, one, true);
    assert!(
        masked.0 > plain.0,
        "under a mask: work {} against {}",
        masked.0,
        plain.0
    );
    assert!(
        masked.1 > plain.1,
        "under a mask: memory {} against {}",
        masked.1,
        plain.1
    );
}

/// Class 2 warnings about fonts: 2 000 dictionaries of a non-embedded `/Helvetica` give one record
/// of substitution (the same text); 150 dictionaries with different `/BaseFont` and one TrueType
/// program under the key `/FontFile3 /Type1C` (the type is not by the key) give 100 records and a
/// count line 'another 50'.
#[test]
fn font_notes_bounded() {
    let notes = |pdf: &Pdf| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let r = render(&doc, &page, &common::gs_options(72)).unwrap();
        r.warnings
            .into_iter()
            .filter(|w| w.code == "pdf.content")
            .map(|w| w.text)
            .collect::<Vec<_>>()
    };
    let shows = |n: usize| -> String {
        (0..n)
            .map(|k| format!("BT /F{k} 10 Tf 10 10 Td (a) Tj ET "))
            .collect()
    };
    let mut same = Pdf::new("0 0 100 100", &shows(2_000));
    let fonts: String = (0..2_000)
        .map(|k| format!("/F{k} << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> "))
        .collect();
    same.resources = format!("/Font << {fonts}>>");
    let same = notes(&same);
    let substituted = same
        .iter()
        .filter(|t| t.contains("is not embedded: substituted"))
        .count();
    assert_eq!(substituted, 1, "{same:?}");
    let mut many = Pdf::new("0 0 100 100", &shows(150));
    let fonts: String = (0..150)
        .map(|k| {
            format!(
                "/F{k} << /Type /Font /Subtype /Type1 /BaseFont /PdfeKey{k} /FirstChar 97 \
                 /LastChar 97 /Widths [556] /FontDescriptor 6 0 R >> "
            )
        })
        .collect();
    many.resources = format!("/Font << {fonts}>>");
    many.objects = vec![
        stream("/Subtype /Type1C", &build::ls()),
        b"<< /Type /FontDescriptor /FontName /PdfeKey /Flags 32 /FontBBox [0 0 1000 1000] \
           /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 \
           /FontFile3 5 0 R >>"
            .to_vec(),
    ];
    let many = notes(&many);
    let keyed = many
        .iter()
        .filter(|t| t.contains("is not of the type"))
        .count();
    assert_eq!(keyed, 100, "{}", many.len());
    assert!(
        many.iter().any(|t| t.starts_with("50 more font warnings")),
        "{:?}",
        many.iter()
            .filter(|t| !t.contains("is not of the type"))
            .collect::<Vec<_>>()
    );
}

/// A10: a text page of four kinds (TrueType, Type 1, CFF, Type 3; sizes 3–40 pt, rotations): two
/// renders and eight threads give equal hashes; the font cache capacity of 1 MiB and 64 MiB gives
/// equal hashes.
#[test]
fn deterministic_threads_and_cache() {
    let mut content = String::from("BT ");
    for k in 0..40u32 {
        let font = k % 4;
        let size = 3.0 + f64::from(k) * 0.93;
        let angle = f64::from(k) * 0.37;
        let (s, c) = angle.sin_cos();
        content.push_str(&format!(
            "/F{font} {size:.2} Tf {:.4} {:.4} {:.4} {:.4} {} {} Tm (Hamburgefonstiv) Tj ",
            c,
            s,
            -s,
            c,
            30 + (k * 37) % 500,
            30 + (k * 53) % 700
        ));
    }
    content.push_str("ET");
    let type3 = cases::type3(&[(b'H', "500 0 0 0 400 700 d1 0 0 400 700 re f")]);
    let page = build::Page::new(
        595.0,
        842.0,
        vec![cases::ls_font(), cases::t1_font(), cases::cff_font(), type3],
        content,
    );
    let pdf = page.bytes();
    let doc = open(&pdf);
    let hash = |options: &Options| {
        let page = doc.page(1).unwrap().unwrap();
        plates_hash(&to_gsref(&render(&doc, &page, options).unwrap().plates))
    };
    let base = common::gs_options(150);
    let one = hash(&base);
    assert_eq!(hash(&base), one);
    let threads: std::collections::BTreeSet<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| hash(&base))).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(threads.into_iter().collect::<Vec<_>>(), vec![one.clone()]);
    for cache in [1 << 20, 64 << 20] {
        let mut o = common::gs_options(150);
        o.fonts.cache = cache;
        assert_eq!(hash(&o), one, "cache capacity {cache}");
    }
    // The capacity of 16 KiB: faces are evicted and opened again (`programs` grows), the result is
    // the same.
    let programs = |options: &Options| {
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, options).unwrap().spent.fonts.programs
    };
    let mut small = common::gs_options(150);
    small.fonts.cache = 16 << 10;
    assert_eq!(hash(&small), one);
    assert!(programs(&small) > programs(&base));
}
