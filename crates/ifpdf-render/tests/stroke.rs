//! A3 of the stroke: the reference plate hashes are in `tests/stroke.tsv`, a row per case × device
//! × resolution: name, device, ppi, sha256 of the input, size, hash of the plate set. The cases are
//! in `tests/stroke/cases.rs`.
//!
//! - `hashes`: everywhere, without gs: the own render against the file.
//! - `with_gs`: on macOS: the gs reference (the cache of the main copy or `PDFE_GSREF_CACHE`)
//!   against the file and against the own render; a difference gives the classes of
//!   `gsref::compare` and the rasters in a temporary folder. Outside macOS it is skipped;
//!   `PDFE_GSREF_SKIP=1` is an explicit skip. gs is one process at a time, the own render is in
//!   four threads.
//! - The file is recomputed only from the gs references: `PDFE_RENDER_REGEN=1 cargo test --release
//!   -p ifpdf-render --test stroke`.
//! - A gs input (the sha256 in the file) below 150 ppi is the case with an explicit `/SA false` at
//!   the start ([`sa_false`]: the initial `/SA` by ISO 32000-1 is `false`, gs turns the adjustment
//!   on by itself there); for a known difference, the equivalent input `cases::Standard` (for a
//!   thin non-zero stroke, the contour of the pieces by a fill at 72 ppi, [`contour`]).
//! - `PDFE_RENDER_SEED=<n>`: its cases are compared with gs without a file.
//!
//!
//! Relations without gs (A2) and determinism (A7) are the tests below.
//!
//! Catches: a stroke raster of the own render ≠ gs (widths, dashes, joins, stroke adjust); axes:
//! every case's resolutions on `tiffsep` — stroke adjust reads the scale; `psdcmyk16` for the first
//! case of every family — 16-bit samples.

#[path = "stroke/cases.rs"]
mod cases;
mod common;
#[path = "stroke/contour.rs"]
mod contour;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Equivalent};
use common::*;
use ifpdf_render::{Bits, Error, Options, Rendered, Samples};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/stroke.tsv");
/// The reference lock: at most one gs process at a time.
static GS_ONE: Mutex<()> = Mutex::new(());

const HINT: &str =
    "recompute: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test stroke";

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

    fn options(&self) -> Options {
        let mut o = common::gs_options(self.ppi);
        o.bits = self.device.bits();
        o.draft = self.case.draft;
        o
    }

    fn recipe(&self, ppi: u32) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), ppi);
        r.profiles = Some(Set::Gsref.recipe());
        r
    }
}

/// Family of a case: its name up to the first `-` (`S-A1` — S, `T-Z1-1` — T, `L-porog-72` — L).
fn family(name: &str) -> &str {
    name.split('-').next().unwrap_or(name)
}

/// The jobs: `psdcmyk16` only for the first case of every family, at all its resolutions — a
/// stroke in K changes only the sample type at 16 bits; `tiffsep` for every case and resolution
/// (stroke adjust below 150 ppi reads the scale).
fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for case in cases {
        let first = seen.insert(family(&case.name).to_string());
        for device in Device::ALL {
            if device != Device::Tiffsep && !first {
                continue;
            }
            for &ppi in &case.ppis {
                jobs.push(Job { case, device, ppi });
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
            panic!("row of stroke.tsv: {line}")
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

fn rendered(pdf: &[u8], options: &Options) -> Result<Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options)
}

fn ours(pdf: &[u8], options: &Options) -> Result<gsref::Rendered, Error> {
    rendered(pdf, options).map(|r| to_gsref(&r.plates))
}

/// [`rendered`] reduced to what the checks take, once per process for an input and options
/// (`hashes` and `with_gs` share it).
fn own(pdf: &[u8], options: &Options) -> Result<common::shared::Seen, Error> {
    common::shared::seen(pdf, options, rendered)
}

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

/// The own render of a case (the plate hash, the size) and the relations: below 150 ppi the result
/// equals the result on the input with an explicit `/SA false` (ISO 32000-1, Table 52), the count
/// `stroke_gs_differs` on it is by the list `cases::STANDARD` ([`differs`]); for a contour, the own
/// render of the contour at 72 ppi equals the own render of the case.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let r = own(&job.case.pdf, &job.options()).map_err(|e| format!("рендер: {e}"))?;
    let hash = r.hash.clone();
    let count = if job.ppi < 150 {
        let explicit = own(&sa_false(&job.case.pdf), &job.options())
            .map_err(|e| format!("рендер с /SA false: {e}"))?;
        if explicit.hash != hash {
            return Err("итог ≠ итогу с явным /SA false".into());
        }
        if explicit.spent.stroke_gs_differs > r.spent.stroke_gs_differs {
            return Err("счёт с явным /SA false больше".into());
        }
        explicit.spent.stroke_gs_differs
    } else {
        r.spent.stroke_gs_differs
    };
    differs(job, count)?;
    if let Some((input, options)) = gs_mode(job) {
        let render =
            |pdf: &[u8], options: &Options| own(pdf, options).map_err(|e| format!("рендер: {e}"));
        let gs = render(&input, &options)?;
        if gs.hash == hash {
            return Err("by the standard = the gs mode, but the case is by the gs mode".into());
        }
        if gs.spent.stroke_gs_differs != 0 {
            return Err("a difference counted in the gs mode".into());
        }
        if render(&input, &job.options())?.hash != hash {
            return Err("the gs input gives another picture than the case".into());
        }
        return Ok((gs.hash.clone(), gs.size()));
    }
    if matches!(
        standard(job),
        Some(cases::Standard {
            gs_input: Equivalent::Contour,
            ..
        })
    ) {
        let mut o = common::gs_options(72);
        o.bits = job.device.bits();
        let theirs = own(&contour(job), &o).map_err(|e| format!("contour render: {e}"))?;
        if theirs.hash != hash {
            return Err("own render of the contour ≠ own render of the case".into());
        }
    }
    Ok((hash, r.size()))
}

/// The gs input and the options of the gs mode for a case whose reference is that mode's
/// ([`cases::Standard::gs_mode`]).
fn gs_mode(job: &Job<'_>) -> Option<(Vec<u8>, Options)> {
    standard(job).filter(|s| s.gs_mode)?;
    let mut options = job.options();
    options.gs_mode = true;
    Some((gs_input(job).0, options))
}

/// The known difference of a case at the resolution of the job.
fn standard<'c>(job: &Job<'c>) -> Option<&'c cases::Standard> {
    job.case
        .standard
        .as_ref()
        .filter(|s| s.ppis.is_none_or(|d| d.contains(&job.ppi)))
}

/// Below 150 ppi with an explicit `/SA false` ([`sa_false`]), otherwise as is.
fn below150(pdf: &[u8], ppi: u32) -> Vec<u8> {
    if ppi < 150 {
        sa_false(pdf)
    } else {
        pdf.to_vec()
    }
}

/// The contour of the pieces of the own stroke at the resolution of the job ([`contour::contour`]).
fn contour(job: &Job<'_>) -> Vec<u8> {
    contour::contour(&job.case.pdf, 1, &job.options())
        .1
        .expect("render of the case")
}

/// The input for gs and its resolution: the equivalent one for a known difference
/// (`cases::Standard`), otherwise the case itself; below 150 ppi with an explicit `/SA false`.
fn gs_input(job: &Job<'_>) -> (Vec<u8>, u32) {
    match standard(job).map(|s| &s.gs_input) {
        Some(Equivalent::Contour) => (contour(job), 72),
        Some(Equivalent::Bytes(pdf)) => (below150(pdf, job.ppi), job.ppi),
        _ => (below150(&job.case.pdf, job.ppi), job.ppi),
    }
}

/// A known difference has no equivalent input in gs: the comparison is by the count only.
fn unmatched(job: &Job<'_>) -> bool {
    matches!(
        standard(job),
        Some(cases::Standard {
            gs_input: Equivalent::None,
            ..
        })
    )
}

/// The count `stroke_gs_differs` (below 150 ppi, on the input with an explicit `/SA false`): for
/// the cases from `cases::STANDARD` at their resolutions it is not 0, for the others it is 0 (this
/// keeps the list of differences complete).
fn differs(job: &Job<'_>, count: u64) -> Result<(), String> {
    match (standard(job), count) {
        (Some(standard), 0) => Err(format!(
            "known difference not counted ({})",
            standard.reason
        )),
        (None, n) if n > 0 => Err(format!(
            "stroke_gs_differs {n}: difference from gs is not in the list cases::STANDARD"
        )),
        _ => Ok(()),
    }
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: skipped, the file is being regenerated");
        return;
    }
    let cases = cases::all();
    let (jobs, sampled) = common::shared::sample("stroke hashes", jobs(&cases), false);
    let file = read_file();
    let names: std::collections::BTreeSet<&str> = cases.iter().map(|c| c.name.as_str()).collect();
    for name in cases::standard_names() {
        let known = names.iter().any(|case| cases::named(name, case));
        assert!(known, "cases::STANDARD or WIDTHS: no case {name}");
    }
    let errors: Vec<String> = parallel(&jobs, |job| {
        let sha = gsref::hex(&gsref::sha256(&gs_input(job).0));
        let (name, device, ppi) = job.key();
        let Some(row) = file.get(&(name.clone(), device.to_string(), ppi)) else {
            return Err(format!("{name} {device} {ppi}: no row in the file; {HINT}"));
        };
        if row.sha256 != sha {
            return Err(format!("{name} {device} {ppi}: вход изменился; {HINT}"));
        }
        match own_result(job) {
            Ok(_) if unmatched(job) => Ok(()),
            Ok((hash, size)) if hash == row.hash && size == row.size => Ok(()),
            Ok((hash, size)) => Err(format!(
                "{name} {device} {ppi}: свой {hash} {size}, файл {} {}",
                row.hash, row.size
            )),
            Err(e) => Err(format!("{name} {device} {ppi}: {e}")),
        }
    })
    .into_iter()
    .filter_map(Result::err)
    .collect();
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "stroke synthetics: {} of {total} are wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    // A sample leaves rows of the file without a job: the count of the file is the whole run's.
    assert!(
        sampled || file.len() == total,
        "extra rows in the file; {HINT}"
    );
    eprintln!("stroke synthetics: {total} of {total} by the file");
}

/// Plane rasters as PGM: the own and the reference.
fn dump(dir: &Path, name: &str, ours: &gsref::Rendered, reference: &gsref::Rendered) {
    for (tag, r) in [("ours", ours), ("gs", reference)] {
        for plane in &r.plates {
            let bytes: Vec<u8> = match &plane.ink {
                gsref::Samples::U8(v) => v.iter().map(|x| 255 - x).collect(),
                gsref::Samples::U16(v) => v.iter().map(|x| 255 - (x >> 8) as u8).collect(),
            };
            let mut out = format!("P5\n{} {}\n255\n", r.width, r.height).into_bytes();
            out.extend_from_slice(&bytes);
            let plane_name = String::from_utf8_lossy(&plane.name).into_owned();
            let _ = fs::write(dir.join(format!("{name}-{tag}-{plane_name}.pgm")), out);
        }
    }
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "regenerating the file: only with gs on macOS");
        return;
    }
    let mut cases = cases::all();
    let base = cases.len();
    if let Some(seed) = std::env::var("PDFE_RENDER_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    {
        cases.extend(cases::family_l(seed, &format!("Л{seed}")));
    }
    let base_names: std::collections::BTreeSet<String> =
        cases[..base].iter().map(|c| c.name.clone()).collect();
    let (jobs, _) = common::shared::sample("stroke with_gs", jobs(&cases), false);
    let cache = cache();
    let inputs = Temp::new("stroke-inputs");
    let out = Temp::new("stroke-diff");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    let results: Vec<(Option<String>, Option<String>)> = parallel(&jobs, |job| {
        let (name, device, ppi) = job.key();
        let (gs_pdf, gs_ppi) = gs_input(job);
        let sha = gsref::hex(&gsref::sha256(&gs_pdf));
        let in_file = base_names.contains(&name);
        let input = input(&inputs.0, &format!("{name}-{ppi}"), &gs_pdf);
        // gs is one process at a time; from the cache also one at a time.
        //
        let reference = common::shared::reference(&cache, &input, &job.recipe(gs_ppi), &GS_ONE);
        let reference = match reference {
            Ok((r, _)) => r,
            Err(e) => {
                return (
                    None,
                    Some(format!("{name} {device} {ppi}: нет эталона gs: {e:?}")),
                );
            }
        };
        let gs_hash = plates_hash(&reference);
        let size = format!("{}x{}", reference.width, reference.height);
        let line = in_file.then(|| format!("{name}\t{device}\t{ppi}\t{sha}\t{size}\t{gs_hash}"));
        let mut errors = Vec::new();
        if in_file && !regen {
            match file.get(&(name.clone(), device.to_string(), ppi)) {
                Some(row) if row.sha256 == sha && row.hash == gs_hash => {}
                Some(row) if row.sha256 != sha => errors.push(format!("вход изменился; {HINT}")),
                Some(_) => errors.push(format!("reference changed; {HINT}")),
                None => errors.push(format!("no row in the file; {HINT}")),
            }
        }
        if let Err(e) = own_result(job) {
            errors.push(e);
        }
        // The own render once per job; the raster again only for a difference to dump
        // (principle 5).
        let (pdf, options) = gs_mode(job).unwrap_or_else(|| (job.case.pdf.clone(), job.options()));
        let side = match own(&pdf, &options) {
            Ok(seen) if unmatched(job) || seen.hash == gs_hash => Ok(None),
            Ok(_) => ours(&pdf, &options).map(Some),
            Err(e) => Err(e),
        };
        match side {
            Ok(None) => {}
            Ok(Some(side)) => {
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
                dump(&out.0, &format!("{name}-{device}-{ppi}"), &side, &reference);
                errors.push(format!(
                    "own ≠ gs: {:?}, size {}x{} / {size}; {}",
                    results.verdict(),
                    side.width,
                    side.height,
                    diff.join(", ")
                ));
            }
            Err(e) => errors.push(format!("рендер: {e}")),
        }
        (
            line,
            (!errors.is_empty()).then(|| format!("{name} {device} {ppi}: {}", errors.join("; "))),
        )
    });
    let errors: Vec<String> = results.iter().filter_map(|r| r.1.clone()).collect();
    if regen {
        let mut text = String::from(
            "# Synthetics of strokes: name\tdevice\tppi\tsha256 of the input\tsize\thash of \
             the gs plates. Recomputed only from the gs references.\n",
        );
        for line in results.iter().filter_map(|r| r.0.clone()) {
            text.push_str(&line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("stroke.tsv regenerated");
    }
    let total = jobs.len();
    if errors.is_empty() {
        eprintln!("stroke synthetics with gs: {total} of {total}");
        return;
    }
    let kept: PathBuf = out.keep();
    panic!(
        "stroke synthetics with gs: {} of {total} are wrong (rasters: {}):\n{}",
        errors.len(),
        kept.display(),
        errors.join("\n")
    );
}

// ---------- A2: relations without gs ----------

fn page(content: &str) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 60 60", content);
    pdf.resources = "/ExtGState << /S0 << /SA false >> /S1 << /SA true >> >>".into();
    pdf.bytes()
}

fn hash_of(pdf: &[u8], options: &Options) -> String {
    plates_hash(&ours(pdf, options).unwrap())
}

const PATHS: [&str; 3] = [
    "10 10 m 50 15 l 30 50 l 20 30 l",
    "12.3 8.7 m 48.1 40.2 l 20 52 l 30 10 l 41 33 l",
    "5 30 m 30 5 55 55 30 55 c 20 50 l",
];

/// `B` = `f`, then `S`; `b` = `h`, `f`, `S` (and `*`): pixel by pixel.
#[test]
fn fill_stroke_equals_fill_then_stroke() {
    for path in PATHS {
        for ppi in [72, 150, 300] {
            let o = common::gs_options(ppi);
            for (op, fill, close) in [
                ("B", "f", false),
                ("B*", "f*", false),
                ("b", "f", true),
                ("b*", "f*", true),
            ] {
                let colors = "0 0.4 0 0 k 1 0 0 0 K 3 w 1 j";
                let h = if close { "h " } else { "" };
                let one = page(&format!("{colors} {path} {op}"));
                let two = page(&format!("{colors} q {path} {h}{fill} Q {path} {h}S"));
                assert_eq!(hash_of(&one, &o), hash_of(&two, &o), "{op} {ppi} {path}");
            }
        }
    }
}

/// Stroke adjust by default is `/SA false` at any resolution (ISO 32000-1, Table 52: 'Initial
/// value: false', the parameter does not depend on the device). Below 150 ppi gs turns the
/// adjustment on by itself: a stroke where the adjustment applies (an axial transverse vector) is
/// counted in `stroke_gs_differs`; with an explicit `/SA`, it is not.
///
#[test]
fn default_stroke_adjust_is_false() {
    for ppi in [72, 100, 149, 150, 151, 300] {
        let o = common::gs_options(ppi);
        // Axial lines with the centre at the pixel centre: with the adjustment, round½↑(W) + 1
        // pixels across (§5.2), without it, as many as the interval crosses: W = 1.2 px gives 2 and
        // 3, W = 2.6 px gives 4 and 3.
        let s = f64::from(ppi) / 72.0;
        let mut body = String::from("0 G 0 J ");
        for (k, w) in [(10.0, 1.2), (20.0, 2.6)] {
            let x = fmt((k + 0.5) / s);
            body.push_str(&format!("{} w {x} 5 m {x} 55 l S ", fmt(w / s)));
        }
        let count = |pdf: &[u8]| rendered(pdf, &o).unwrap().spent.stroke_gs_differs;
        let plain = hash_of(&page(&body), &o);
        let off = hash_of(&page(&format!("/S0 gs {body}")), &o);
        let on = hash_of(&page(&format!("/S1 gs {body}")), &o);
        assert_eq!(plain, off, "{ppi}");
        assert_ne!(plain, on, "{ppi}: the page must distinguish the fitting");
        let expected = if ppi < 150 { 2 } else { 0 };
        assert_eq!(count(&page(&body)), expected, "{ppi}");
        assert_eq!(count(&page(&format!("/S0 gs {body}"))), 0, "{ppi}");
        // By the standard the fitting is another than that of gs (10.7.5).
        assert_eq!(count(&page(&format!("/S1 gs {body}"))), 2, "{ppi}");
    }
}

/// The 'smooth colour' mask: a record by another drawing removes the pixel's source. A stroke over
/// a gray image with `/Interpolate` removes it exactly at its own pixels (the stroke pixels are by
/// the page with one stroke), at the others the mask is the same as for the page without the
/// stroke.
#[test]
fn stroke_clears_smooth_mask() {
    let image = |content: &str| {
        let mut pdf = Pdf::new("0 0 60 60", content);
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        let data: Vec<u8> = (0..7 * 5).map(|i| (i * 37 % 256) as u8).collect();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Image /Width 7 /Height 5 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &data,
        ));
        pdf.bytes()
    };
    let strokes = "0 0 0 1 K 3 w 1 J 1 j 5 10 m 50 45 l 20 55 l S 0 w 8 50 m 52 6 l S";
    let picture = "q 50 0 0 50 5 5 cm /Im0 Do Q";
    for ppi in [72, 150] {
        let mut o = common::gs_options(ppi);
        o.smooth_mask = true;
        let mask = |pdf: &[u8]| {
            rendered(pdf, &o)
                .unwrap()
                .smooth
                .expect("the mask is requested")
                .sources
        };
        let under = mask(&image(picture));
        let over = mask(&image(&format!("{picture} {strokes}")));
        let alone = ours(&page(strokes), &o).unwrap();
        let black = alone.plates.iter().find(|p| p.name == b"Black").unwrap();
        let stroked: Vec<bool> = match &black.ink {
            gsref::Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        };
        assert_eq!(under.len(), stroked.len(), "{ppi}");
        let (mut cleared, mut kept) = (0, 0);
        for (i, &hit) in stroked.iter().enumerate() {
            if hit {
                assert_eq!(over[i], None, "{ppi}: pixel {i} under the stroke");
                cleared += usize::from(under[i].is_some());
            } else {
                assert_eq!(over[i], under[i], "{ppi}: pixel {i} outside the stroke");
                kept += usize::from(under[i].is_some());
            }
        }
        assert!(
            cleared > 0 && kept > 0,
            "{ppi}: removed {cleared}, left {kept}"
        );
    }
}

/// The stroke's `pdf.by_standard`: once per page, the number in the text is
/// `Spent::stroke_gs_differs`; without strokes by the standard, none. Axial strokes at 72 ppi
/// without `/SA`: gs adjusts, the engine does not (ISO 32000-2 table 51): each is in the count,
/// the note names the adjustment and nothing else; with an explicit `/SA false`, none. A fine
/// dash and a `0.2 w` stroke with `/SA false`, the dash first: the thin item, then the dash
/// item, no adjustment item.
#[test]
fn by_standard_warning_once_per_page() {
    //
    const LEAD: &str = "by the standard (ISO 32000-2: ";
    const ADJUST: &str = "table 51 and 10.7.5, no stroke adjustment unless /SA is set";
    const THIN: &str = "10.7.4, a stroke thinner than a pixel marks every pixel it touches";
    const DASH: &str = "8.4.3.6, dashes at any length and the array in order";
    let notes = |r: &Rendered| -> Vec<String> {
        r.warnings
            .iter()
            .filter(|w| w.code == "pdf.by_standard")
            .map(|w| w.text.clone())
            .collect()
    };
    let o = common::gs_options(72);
    for (n, noun) in [
        (1u32, "stroke"),
        (2, "strokes"),
        (5, "strokes"),
        (11, "strokes"),
        (21, "strokes"),
        (22, "strokes"),
    ] {
        let mut body = String::from("0 G 1.2 w 0 J ");
        for k in 0..n {
            let x = fmt(2.5 + 2.5 * f64::from(k));
            body.push_str(&format!("{x} 5 m {x} 55 l S "));
        }
        let r = rendered(&page(&body), &o).unwrap();
        assert_eq!(r.spent.stroke_gs_differs, u64::from(n), "{n}");
        assert_eq!(notes(&r), [format!("{LEAD}{ADJUST}): {n} {noun}")], "{n}");
        let r = rendered(&page(&format!("/S0 gs {body}")), &o).unwrap();
        assert_eq!(r.spent.stroke_gs_differs, 0, "{n}");
        assert!(
            r.warnings.iter().all(|w| w.code != "pdf.by_standard"),
            "{n}"
        );
    }
    let dash = "/S0 gs 0 G 3 w [0.3 0.2] 0 d 5 40 m 55 40 l S";
    let r = rendered(&page(dash), &o).unwrap();
    assert_eq!(notes(&r), [format!("{LEAD}{DASH}): 1 stroke")]);
    let body = format!("{dash} [] 0 d 0.2 w 5 10 m 55 20 l S");
    let r = rendered(&page(&body), &o).unwrap();
    assert_eq!(notes(&r), [format!("{LEAD}{THIN}; {DASH}): 2 strokes")]);
}

/// Dash `[]` = no dash. `[x]` below the gs threshold §10.2 is solid in gs, in the engine dashes by
/// ISO 32000-1 §8.4.3.6 (the standard is stronger than gs): the stroke is counted in
/// `stroke_gs_differs`; the drawing of the dashes is compared with gs by the family 'St' of the
/// synthetics (`cases::standard_cases`).
#[test]
fn empty_dash_equals_solid_small_dash_counted() {
    let body = "0 G 1 w 2 J 1 j 5 5 m 40 12 l 30 50 l S";
    for ppi in [72, 300] {
        let o = common::gs_options(ppi);
        let solid = hash_of(&page(body), &o);
        assert_eq!(hash_of(&page(&format!("[] 0 d {body}")), &o), solid);
        let small = if ppi == 72 { "0.2" } else { "0.05" };
        let counted = |dash: &str| {
            rendered(&page(&format!("[{dash}] 0 d {body}")), &o)
                .unwrap()
                .spent
                .stroke_gs_differs
        };
        assert_eq!(counted(small), 1, "{ppi}");
        assert_eq!(counted("3"), 0, "{ppi}");
        assert_ne!(hash_of(&page(&format!("[3] 0 d {body}")), &o), solid);
    }
}

/// The examples of Table 56 of ISO 32000-1:2008 (§8.4.3.6): the array and the phase give the same
/// 'on' spans as the table. A line along x from 2 to 26 pt at 72 ppi, `1 w 0 J`, without
/// adjustment: a span [a, b) paints the columns 2 + a … 2 + b − 1.
#[test]
fn dash_examples_of_table_56() {
    let examples: [(&str, &[(u32, u32)]); 6] = [
        ("[] 0", &[(0, 24)]),
        ("[3] 0", &[(0, 3), (6, 9), (12, 15), (18, 21)]),
        (
            "[2] 1",
            &[
                (0, 1),
                (3, 5),
                (7, 9),
                (11, 13),
                (15, 17),
                (19, 21),
                (23, 24),
            ],
        ),
        (
            "[2 1] 0",
            &[
                (0, 2),
                (3, 5),
                (6, 8),
                (9, 11),
                (12, 14),
                (15, 17),
                (18, 20),
                (21, 23),
            ],
        ),
        ("[3 5] 6", &[(2, 5), (10, 13), (18, 21)]),
        ("[2 3] 11", &[(0, 1), (4, 6), (9, 11), (14, 16), (19, 21)]),
    ];
    for (dash, on) in examples {
        let r = ours(
            &page(&format!("/S0 gs 0 G 1 w 0 J {dash} d 2 30.5 m 26 30.5 l S")),
            &common::gs_options(72),
        )
        .unwrap();
        let black = r.plates.iter().find(|p| p.name == b"Black").unwrap();
        let gsref::Samples::U8(ink) = &black.ink else {
            panic!("8 bits")
        };
        let width = r.width as usize;
        let columns: Vec<u32> = (0..width)
            .filter(|&x| ink.chunks(width).any(|row| row[x] != 0))
            .map(|x| x as u32)
            .collect();
        let expected: Vec<u32> = on.iter().flat_map(|&(a, b)| 2 + a..2 + b).collect();
        assert_eq!(columns, expected, "{dash}");
    }
}

/// A degenerate subpath (ISO 32000-1 §8.5.3.2): with a butt and a square cap `S` draws nothing,
/// with a round one a circle; a lone `m` draws nothing even with a round cap; `m h` is a circle. A
/// zero dash is drawn with any cap.
#[test]
fn degenerate_subpaths_by_standard() {
    let ink = |content: &str| {
        let r = ours(
            &page(&format!("0 G 6 w {content}")),
            &common::gs_options(72),
        )
        .unwrap();
        let black = r.plates.iter().find(|p| p.name == b"Black").unwrap();
        match &black.ink {
            gsref::Samples::U8(v) => v.iter().filter(|&&x| x != 0).count(),
            gsref::Samples::U16(v) => v.iter().filter(|&&x| x != 0).count(),
        }
    };
    for cap in [0, 2] {
        assert_eq!(ink(&format!("{cap} J 20 20 m 20 20 l S")), 0, "{cap} J");
        assert_eq!(ink(&format!("{cap} J 20 20 m h S")), 0, "{cap} J h");
        assert!(
            ink(&format!("{cap} J [0 10] 0 d 10 20 m 40 20 l S")) > 0,
            "{cap} J dash"
        );
    }
    assert!(ink("1 J 20 20 m 20 20 l S") > 0);
    assert!(ink("1 J 20 20 m h S") > 0);
    assert_eq!(ink("1 J 20 20 m S"), 0);
}

/// The set of painted pixels of a stroke of one colour is the same at 8 and 16 bits.
#[test]
fn eight_and_sixteen_stroke_same_pixels() {
    let pdf = page(
        "0 0 0 1 K 0 w 3 3 m 57 40 l S 2.5 w 1 J 1 j 10 50 m 30 10 l 50 50 l S [3 2] 0 d 4 w 5 30 m 55 32 l S",
    );
    let painted = |bits: Bits| -> Vec<bool> {
        let mut o = common::gs_options(150);
        o.bits = bits;
        let r = rendered(&pdf, &o).unwrap();
        match &r.plates.planes[3].samples {
            Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
            Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        }
    };
    let eight = painted(Bits::Eight);
    assert!(eight.iter().any(|&p| p));
    assert_eq!(eight, painted(Bits::Sixteen));
}

/// The 'draft' of a page where everything is ready = the normal render; nothing is skipped.
#[test]
fn draft_of_ready_page_equals_render() {
    for path in PATHS {
        let pdf = page(&format!("1 0 0 0 K 4 w 1 J [5 2] 1 d {path} b"));
        let normal = rendered(&pdf, &common::gs_options(150)).unwrap();
        let mut o = common::gs_options(150);
        o.draft = true;
        let rough = rendered(&pdf, &o).unwrap();
        assert_eq!(
            plates_hash(&to_gsref(&normal.plates)),
            plates_hash(&to_gsref(&rough.plates))
        );
        assert!(rough.skipped.is_empty());
    }
}

/// A page with an unused `/CA 0.5` in the resources goes through the compositor, and an opaque
/// stroke in it is the same as without it: `S`, `B`, `b` with dashes and joins, without gaps
/// both in the 'draft' and without it. The rollback (a stroke under the compositor is not
/// drawn, as before step 5v) fails the test.
#[test]
fn opaque_stroke_under_compositor_equals_plain() {
    let with = |content: &str, compositor: bool| {
        let mut pdf = Pdf::new("0 0 60 60", content);
        if compositor {
            pdf.resources = "/ExtGState << /T << /CA 0.5 >> >>".into();
        }
        pdf.bytes()
    };
    for path in PATHS {
        for op in ["S", "B", "b*"] {
            let content = format!("0 1 0 0 k 0 0 0 1 K 4 w 0 j 3 M 1 J [5 2] 1 d {path} {op}");
            for ppi in [72, 150] {
                let o = common::gs_options(ppi);
                let plain = rendered(&with(&content, false), &o).unwrap();
                let composed = rendered(&with(&content, true), &o).unwrap();
                assert!(composed.skipped.is_empty(), "{:?}", composed.skipped);
                assert_eq!(
                    plates_hash(&to_gsref(&plain.plates)),
                    plates_hash(&to_gsref(&composed.plates)),
                    "{path} {op} {ppi} ppi"
                );
            }
        }
    }
}

/// The count of gs adjustment for a thin line: at 72 ppi without `/SA` gs adjusts by itself, but a
/// thin line without the 'transparent painting' feature never, and with the feature it moves only
/// the axial polygon. Without the compositor, and with the feature for a slanted one: neither a
/// count nor `pdf.by_standard`; for an axial with the feature: a count.
///
#[test]
fn thin_adjust_counted_only_axial_with_flag() {
    let with = |content: &str, compositor: bool| {
        let mut pdf = Pdf::new("0 0 60 60", content);
        if compositor {
            pdf.resources = "/ExtGState << /T << /CA 0.5 >> >>".into();
        }
        pdf.bytes()
    };
    let o = common::gs_options(72);
    let count = |pdf: &[u8]| {
        let r = rendered(pdf, &o).unwrap();
        let noted = r.warnings.iter().any(|w| w.code == "pdf.by_standard");
        (r.spent.stroke_gs_differs, noted)
    };
    let slant = "0 G 0 w 5.3 10.7 m 52.6 31.1 l 12.2 48.8 l S";
    let axial = "0 G 0 w 5 20 m 50 20 l S";
    for body in [slant, axial] {
        assert_eq!(count(&with(body, false)), (0, false), "{body}");
    }
    assert_eq!(count(&with(&format!("/T gs {slant}"), true)), (0, false));
    assert_eq!(count(&with(&format!("/T gs {axial}"), true)), (1, true));
}

/// Under a soft mask the box of the gs temporary group is the box of the whole stroke contour: a
/// thin line outside it disappears, while the thick pieces of the same stroke are not cut by the
/// box. A stroke with a non-uniform matrix and `/SA true`: a vertical is a piece of 2 px, a
/// horizontal is a thin segment (§3 item 6). Under a white mask all the pixels of the piece (the
/// same vertical alone) stay.
#[test]
fn masked_thin_frame_keeps_thick_pieces() {
    let page = |path: &str| {
        let mut pdf = Pdf::new(
            "0 0 60 60",
            &format!("/M gs 0 0 0 1 K q 1 0 0 0.02 0 0 cm 2 w 0 J {path} S Q"),
        );
        pdf.resources =
            "/ExtGState << /M << /SA true /SMask << /S /Luminosity /G 5 0 R >> >> >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 60 60] /Group << /S /Transparency \
             /CS /DeviceGray >>",
            b"1 g 0 0 60 60 re f",
        ));
        pdf.bytes()
    };
    let inked = |pdf: &[u8], ppi: u32| -> Vec<bool> {
        let r = ours(pdf, &common::gs_options(ppi)).unwrap();
        let black = r.plates.iter().find(|p| p.name == b"Black").unwrap();
        match &black.ink {
            gsref::Samples::U8(v) => v.iter().map(|&x| x != 0).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        }
    };
    for ppi in [72, 150] {
        let mixed = inked(&page("30.3 500 m 30.3 2500 l 50.4 2500 l"), ppi);
        let piece = inked(&page("30.3 500 m 30.3 2500 l"), ppi);
        let lost = piece
            .iter()
            .zip(&mixed)
            .filter(|(p, m)| **p && !**m)
            .count();
        assert!(piece.iter().any(|&p| p), "{ppi}");
        assert_eq!(
            lost, 0,
            "{ppi} ppi: the frame clipped {lost} pixels of the piece"
        );
    }
}

/// Double application: a U-stroke `2 w` with a slit of 0.03 pt between the legs: gs applies the
/// slit column twice; by the standard (ISO 32000-1 §11.6.2) once, with the record `pdf.by_standard`
/// where a repeat would change the result. In the temporary group of a mask it is the same: with
/// Multiply the record is there, as without the mask; under a mask with Normal there is no feature:
/// no double application.
#[test]
fn double_paint_noted_in_temporary_group() {
    let page = |gs: &str| {
        let mut pdf = Pdf::new(
            "0 0 20 20",
            "/E gs 0 0 0 0.5 K 2 w 0 j 4.46 9 m 4.46 1 l 6.49 1 l 6.49 9 l S",
        );
        pdf.resources = format!("/ExtGState << /E << /SA false {gs} >> >>");
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Group << /S /Transparency \
             /CS /DeviceGray >>",
            b"1 g 0 0 20 20 re f",
        ));
        pdf.bytes()
    };
    let noted = |gs: &str| {
        let r = rendered(&page(gs), &common::gs_options(72)).unwrap();
        r.warnings
            .iter()
            .any(|w| w.code == "pdf.by_standard" && w.text.contains("two segments of a line"))
    };
    let mask = "/SMask << /S /Luminosity /G 5 0 R >>";
    assert!(noted("/BM /Multiply"));
    assert!(noted(&format!("/BM /Multiply {mask}")));
    assert!(noted("/CA 0.5"));
    assert!(!noted(&format!("/CA 0.5 {mask}")));
    assert!(!noted(mask));
}

/// `B` with a shading pattern fill under the compositor: without the implicit group of ISO 32000-1
/// §11.7.4.4 (`ca` = `CA` = 1, Normal): the shading, then the stroke: the same plates as `f` with
/// the pattern and `S` separately; in the group (`CA 0.5`) it draws.
///
#[test]
fn shaded_fill_stroke_under_compositor() {
    let page = |gs: &str, ops: &str| {
        let mut pdf = Pdf::new(
            "0 0 60 60",
            &format!("/T gs /Pattern cs /P0 scn 0 1 0 0 K 4 w {gs}{ops}"),
        );
        pdf.resources = "/ExtGState << /T << /SA false >> /H << /CA 0.5 >> /On << /ca 0.999 >> \
                         >> /Pattern << /P0 5 0 R >>"
            .into();
        pdf.objects
            .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
        pdf.objects.push(
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 60 0] /Extend [true true] \
              /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >>"
                .to_vec(),
        );
        pdf.bytes()
    };
    let o = common::gs_options(72);
    let b = rendered(&page("", "10 10 40 40 re B"), &o).unwrap();
    let apart = rendered(&page("", "10 10 40 40 re f 10 10 40 40 re S"), &o).unwrap();
    assert_eq!(
        plates_hash(&to_gsref(&b.plates)),
        plates_hash(&to_gsref(&apart.plates))
    );
    // In the group (`CA 0.5`) the `B` draws: its stroke covers the pixels of the stroke
    // without the group; the draft skips nothing.
    let magenta = |r: &ifpdf_render::Rendered| {
        let plane = r
            .plates
            .planes
            .iter()
            .find(|p| p.name.as_bytes() == b"Magenta");
        match &plane.expect("Magenta").samples {
            ifpdf_render::Samples::U8(v) => v.iter().map(|&x| x != 0).collect::<Vec<_>>(),
            ifpdf_render::Samples::U16(v) => v.iter().map(|&x| x != 0).collect(),
        }
    };
    let grouped = rendered(&page("/H gs ", "10 10 40 40 re B"), &o).unwrap();
    assert!(magenta(&grouped) == magenta(&b));
    let mut draft = common::gs_options(72);
    draft.draft = true;
    let drafted = rendered(&page("/H gs ", "10 10 40 40 re B"), &draft).unwrap();
    assert!(drafted.skipped.is_empty(), "{:?}", drafted.skipped);
}

/// R13: a line from the page to 10⁹ px = the same line cut beforehand by the test with the page box
/// plus a margin (2¹⁶ + 2R px); the warning `pdf.gs_limit` only on the first.
#[test]
fn far_line_equals_cut_line() {
    let o = common::gs_options(72);
    // 72 ppi: 1 pt = 1 px. The end at 10⁹ along x; the cut box is the page guard box (margin 2¹⁶
    // px) plus 2R, R = hw·√2 = 2√2 (R13 items 1–2).
    let far = page("0 G 4 w 0 J 10 20 m 1000000000 30 l S");
    let edge = 60.0 + 65_536.0 + 2.0 * (2.0 * std::f64::consts::SQRT_2);
    let y = 20.0 + 10.0 * (edge - 10.0) / (1e9 - 10.0);
    let cut = page(&format!("0 G 4 w 0 J 10 20 m {} {} l S", fmt(edge), fmt(y)));
    let a = rendered(&far, &o).unwrap();
    let b = rendered(&cut, &o).unwrap();
    assert_eq!(
        plates_hash(&to_gsref(&a.plates)),
        plates_hash(&to_gsref(&b.plates))
    );
    assert!(a.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
    assert!(!b.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
}

// ---------- A7: determinism ----------

/// Two renders give equal hashes; a render of one page in four threads gives the same.
#[test]
fn deterministic_across_threads() {
    let pdf = page(
        "0 G 3 w 1 j 1 J [4 1 2] 3 d 5 30 m 30 5 55 55 30 55 c 20 50 l S 0.2 w 0 J 5 5 m 55 \
         7 l S 6 w 0 j 10 M 10 50 m 30 40 l 12 30 l S",
    );
    let doc = open(&pdf);
    let one = {
        let page = doc.page(1).unwrap().unwrap();
        plates_hash(&to_gsref(
            &render(&doc, &page, &common::gs_options(300))
                .unwrap()
                .plates,
        ))
    };
    let hashes: std::collections::BTreeSet<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let page = doc.page(1).unwrap().unwrap();
                    plates_hash(&to_gsref(
                        &render(&doc, &page, &common::gs_options(300))
                            .unwrap()
                            .plates,
                    ))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(hashes, std::collections::BTreeSet::from([one]));
}

// ---------- count and limits (R14) ----------

/// The stroke count of a page in `Spent`, the work of the piece fills is in the work of the page;
/// the limit `stroke_segments` one below the count is a refusal, exactly the count is `Ok` with the
/// same count.
#[test]
fn stroke_spent_and_limits() {
    let pdf = page("0 G 3 w 1 j [2 1] 0 d 5 30 m 30 5 55 55 30 55 c S 0 w 5 5 m 55 7 l S");
    let full = rendered(&pdf, &common::gs_options(300)).unwrap();
    let s = full.spent;
    assert_eq!(s.strokes, 2);
    assert!(s.stroke_segments > 0 && s.stroke_edges > 0 && s.stroke_thin_pixels > 0);
    let fills_only = rendered(&page("0 G 5 5 50 50 re f"), &common::gs_options(300))
        .unwrap()
        .spent;
    assert!(
        s.work > fills_only.work,
        "the work of the pieces is in the work of the page"
    );
    for (what, value) in [
        ("stroke_segments", s.stroke_segments),
        ("stroke_edges", s.stroke_edges),
        ("stroke_thin_pixels", s.stroke_thin_pixels),
    ] {
        let mut o = common::gs_options(300);
        match what {
            "stroke_segments" => o.limits.stroke_segments = value,
            "stroke_edges" => o.limits.stroke_edges = value,
            _ => o.limits.stroke_thin_pixels = value,
        }
        assert_eq!(rendered(&pdf, &o).unwrap().spent, s, "{what}");
        match what {
            "stroke_segments" => o.limits.stroke_segments = value - 1,
            "stroke_edges" => o.limits.stroke_edges = value - 1,
            _ => o.limits.stroke_thin_pixels = value - 1,
        }
        let Err(Error::Limit {
            what: got, limit, ..
        }) = rendered(&pdf, &o)
        else {
            panic!("limit {what}")
        };
        assert_eq!((got, limit), (what, value - 1));
    }
    let mut o = common::gs_options(300);
    o.limits.work = s.work - 1;
    let Err(Error::Limit { what, .. }) = rendered(&pdf, &o) else {
        panic!("limit work")
    };
    assert_eq!(what, "work");
}

/// The 'draft' mark of a case is necessary and sufficient: without the 'draft' a marked one is
/// `NotReady`, the others render.
#[test]
fn draft_marks_match_readiness() {
    let mut errors = Vec::new();
    for case in cases::all() {
        let Some(&ppi) = case.ppis.first() else {
            continue;
        };
        let result = ours(&case.pdf, &common::gs_options(ppi));
        match (case.draft, &result) {
            (true, Err(Error::NotReady(_))) | (false, Ok(_)) => {}
            (_, other) => errors.push(format!(
                "{} (draft: {}): {:?}",
                case.name,
                case.draft,
                other.as_ref().map(|_| "Ok").map_err(|e| e.to_string())
            )),
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

//
#[test]
fn family_sizes() {
    let all = cases::all();
    let count = |prefix: &str| all.iter().filter(|c| c.name.starts_with(prefix)).count();
    eprintln!(
        "§15: {}, measurements: {}, L: {}, P: {}",
        count("S-"),
        count("\u{422}-"),
        count("\u{41b}-"),
        count("\u{41f}-")
    );
    assert!(count("Л-") >= 30 && count("П-") >= 15);
}
