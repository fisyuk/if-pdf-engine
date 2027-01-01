//! A3: synthetics with gs. The hashes of the reference planes are in `tests/synthetic.tsv`: a row
//! per case × device × resolution: name, device, ppi, sha256 of the input, size, the hash of the
//! plane set (sha256 of the `gsref::plane_hash` of the planes in the order C, M, Y, K, then the
//! spot colourants in the `tiffsep` order) or an expectation (`not_ready`, `relation`).
//!
//!
//! - `hashes`: everywhere, without gs: the own render against the file.
//! - `with_gs`: on macOS: the gs reference (the cache of the main copy or `PDFE_GSREF_CACHE`)
//!   against the file and against the own render; a difference gives the classes of
//!   `gsref::compare` and the rasters in a temporary folder. Outside macOS a skip;
//!   `PDFE_GSREF_SKIP=1` is an explicit skip.
//! - Regenerating the file is only from the gs references: `PDFE_RENDER_REGEN=1 cargo test -p
//!   ifpdf-render --test synthetic`.
//! - `PDFE_RENDER_SEED=<n>`: its cases are compared with gs without the file.
//!
//!
//! Catches: a raster of the own render ≠ gs on the synthetic families (paint, colour, clip, far
//! coordinates); axes: resolution 72–300 and each case's own ppi — scale and the 2²³ px limit;
//! `psdcmyk16` — 16-bit samples of colour families H, K, the `KIND_ROWS` cases and one case per
//! other family.

#[path = "synthetic/cases.rs"]
mod cases;
mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Expect};
use common::*;
use ifpdf_model::BoxKind;
use ifpdf_render::{Bits, ColorKind, Error, Options};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/synthetic.tsv");
const HINT: &str = "recompute: PDFE_RENDER_REGEN=1 cargo test -p ifpdf-render --test synthetic";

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

/// The job: case × device × resolution.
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
        o.page_box = self.case.page_box;
        // The names (a) in the set are only a tool (`XG`).
        o.unavailable = common::names_means();
        o
    }

    //
    //
    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), self.ppi);
        r.profiles = Some(Set::Gsref.recipe());
        r.page_box = match self.case.page_box {
            BoxKind::Media => gsref::PageBox::Media,
            BoxKind::Crop => gsref::PageBox::Crop,
            BoxKind::Trim => gsref::PageBox::Trim,
            BoxKind::Bleed => gsref::PageBox::Bleed,
            BoxKind::Art => gsref::PageBox::Art,
        };
        r
    }
}

/// Family of a case: the letters its name starts with (`H15` — H, `K-G08` — K, `Z7-…` — Z).
fn family(name: &str) -> &str {
    let end = name
        .char_indices()
        .find(|(_, c)| !c.is_alphabetic())
        .map_or(name.len(), |(i, _)| i);
    &name[..end]
}

/// Colour families: 16-bit rows matter only for colour conversion (audit A).
const COLOUR_FAMILIES: [&str; 2] = ["H", "К"];

//
//
const FAR_AT_600: [&str; 2] = ["C02", "C03"];

/// Whether a job runs (a high resolution or 16 bits catch a defect only where the code reads
/// the scale beyond the matrix, or converts colour; a job's cost is mostly fixed, so the cut
/// drops whole jobs). 600 ppi: the case's own resolution (`own21`, or its only one), the
/// far-coordinate cases of [`FAR_AT_600`] (`far21`: they cross the 2²³ px limit by resolution)
/// and the [`KIND_ROWS`] cases. `psdcmyk16`: the colour families ([`COLOUR_FAMILIES`]), the
/// [`KIND_ROWS`] cases and the first case of every other family at 72 ppi (`first`).
///
fn kept(case: &Case, device: Device, ppi: u32, first: bool) -> bool {
    let kind = KIND_ROWS.iter().any(|row| row.case == case.name);
    let resolution = ppi != 600
        || case.ppis == [600]
        || cases::own21(&case.name) == Some(600)
        || (cases::far21(&case.name) && FAR_AT_600.contains(&case.name.trim_end_matches("-far")))
        || kind;
    let depth = device == Device::Tiffsep
        || COLOUR_FAMILIES.contains(&family(&case.name))
        || kind
        || (first && ppi == 72);
    resolution && depth
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for case in cases {
        let first = case.ppis.contains(&72) && seen.insert(family(&case.name).to_string());
        for device in Device::ALL {
            for &ppi in &case.ppis {
                if kept(case, device, ppi, first) {
                    jobs.push(Job { case, device, ppi });
                }
            }
        }
    }
    jobs
}

/// A file row.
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
            panic!("row of synthetic.tsv: {line}")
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

/// The own render: the hash of the planes and the `gsref` raster.
fn ours(pdf: &[u8], options: &Options) -> Result<gsref::Rendered, Error> {
    rendered(pdf, options).map(|r| to_gsref(&r.plates))
}

fn rendered(pdf: &[u8], options: &Options) -> Result<ifpdf_render::Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options)
}

/// [`rendered`] reduced to what the checks take, once per process for an input and options
/// (`hashes` and `with_gs` share it).
fn own(pdf: &[u8], options: &Options) -> Result<common::shared::Seen, Error> {
    common::shared::seen(pdf, options, rendered)
}

/// In parallel over the jobs, the results in order. The gs reference is built by one process at a
/// time: a cache miss does not start a pool of gs.
static GS: Mutex<()> = Mutex::new(());

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    // At most 4 threads; gs runs one process at a time ([`GS`]), the maintainer's decision on
    // the load of 2026-11-29.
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

//
//
//
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "H15",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "H20",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    // The Device `/Alternate` of a not processed profile is DeviceGray at `/Perceptual`:
    // gs paints it as `/Perceptual ri 0.5625 g` (K 28 572 of 65 535 both; step-3
    // measurement, gs 10.08 `psdcmyk16` with its default profiles), the standard as 1 − g.
    //
    KindRow {
        case: "К-icc-broken",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G08",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G09",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G10",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G10",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-G11",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G12",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G12",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-G13",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G14",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G15",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G15",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-G16",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G17",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G17",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-G18",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G18",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-G19",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G19",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-G20",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-G22",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-RI-AbsoluteColorimetric",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-RI-AbsoluteColorimetric",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-gray-RI-Perceptual",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-RI-Perceptual",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-gray-RI-RelativeColorimetric",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-RI-RelativeColorimetric",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-gray-RI-Saturation",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-RI-Saturation",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-gray-cs",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-cs",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-gray-g",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-g",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-gray-ri-AbsoluteColorimetric",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-ri-AbsoluteColorimetric",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-gray-ri-Perceptual",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-ri-Perceptual",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-gray-ri-RelativeColorimetric",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-ri-RelativeColorimetric",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-gray-ri-Saturation",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-gray-ri-Saturation",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "К-long",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-strips",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "К-strips",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
];

/// The reason for the `tiffsep` rows (kind Ts1; the tones `g`).
const WHY8: &str = "DeviceGray (a sheet, the alternate of Separation, the base of Indexed): K = 1 − g without a curve and without an intent (ISO 32000-2 §10.3.2 → §10.4.2.3; the intent is only for CIE, §8.6.5.8); gs has the curve K by the intent: at 8 bits it differs for an intent other than Relative and at individual tones for Relative";
/// The reason for the `psdcmyk16` rows (kind Ts1).
const WHY16: &str = "DeviceGray (a sheet, the alternate of Separation, the base of Indexed): K = 1 − g without a curve and without an intent (ISO 32000-2 §10.3.2 → §10.4.2.3; the intent is only for CIE, §8.6.5.8); gs has the curve K by the intent: at 16 bits it differs from the light edge and for an intent other than Relative";

/// The job row in [`KIND_ROWS`].
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.ppi)
}

/// The check of a variant row against the gs hash of the file.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let options = job.options();
    let mine = own(&job.case.pdf, &options).map_err(|e| format!("рендер: {e}"))?;
    let gs = own(&job.case.pdf, &with_kind(&options, row))
        .map_err(|e| format!("render with the kind: {e}"))?;
    kind_row_check(row, &mine.hash, &mine.spent, &gs.hash, file)
}

/// The row of the job in `cases::GS_MODE`.
fn gs_mode_row<'c>(job: &Job<'c>) -> Option<&'c (u32, Option<Vec<u8>>)> {
    job.case.gs_mode.iter().find(|(ppi, _)| *ppi == job.ppi)
}

/// The options of the job with the rules of gs for paths ([`Options::gs_mode`]).
fn gs_mode_options(job: &Job<'_>) -> Options {
    let mut options = job.options();
    options.gs_mode = true;
    options
}

/// The result of a job of `cases::GS_MODE`: that of the gs mode. By default the picture is another,
/// counted, and that of the page `equal`, which is 'matched' itself.
fn gs_mode_result(job: &Job<'_>, equal: Option<&[u8]>) -> Result<(String, String), String> {
    let render =
        |pdf: &[u8], options: &Options| own(pdf, options).map_err(|e| format!("рендер: {e}"));
    let gs = render(&job.case.pdf, &gs_mode_options(job))?;
    let mine = render(&job.case.pdf, &job.options())?;
    if (mine.hash == gs.hash) != cases::gs_mode_same(&job.case.name, job.ppi) {
        return Err("by the standard = the gs mode, or not, against GS_MODE_SAME".into());
    }
    if mine.spent.fill_gs_differs == 0 && mine.spent.stroke_gs_differs == 0 {
        return Err("the difference from gs is not counted".into());
    }
    if gs.spent.fill_gs_differs != 0 || gs.spent.stroke_gs_differs != 0 {
        return Err("a difference counted in the gs mode".into());
    }
    if let Some(equal) = equal
        && render(equal, &job.options())?.hash != mine.hash
    {
        return Err("by the standard ≠ the page on which gs draws so".into());
    }
    Ok((gs.hash.clone(), gs.size()))
}

/// The result of the own side for a job: a hash or an expectation.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let options = job.options();
    if let Some((_, equal)) = gs_mode_row(job) {
        return gs_mode_result(job, equal.as_deref());
    }
    match &job.case.expect {
        //
        //
        //
        Expect::Match => match own(&job.case.pdf, &options) {
            Ok(r) if r.spent.stroke_gs_differs > 0 => Err(format!(
                "stroke_gs_differs {}: известное расхождение с gs, а ждали «совпал»",
                r.spent.stroke_gs_differs
            )),
            Ok(r) if kinds_on_match(&r.spent).is_some() => {
                Err(kinds_on_match(&r.spent).unwrap_or_default())
            }
            Ok(r) => Ok((r.hash.clone(), r.size())),
            Err(e) => Err(format!("рендер: {e}")),
        },
        Expect::NotReady(label) => match own(&job.case.pdf, &options) {
            Err(Error::NotReady(missing)) if missing.iter().any(|m| m.task == *label) => {
                Ok(("not_ready".into(), "-".into()))
            }
            Err(e) => Err(format!("ждали NotReady «{label}», вышло {e}")),
            Ok(_) => Err(format!("ждали NotReady «{label}», вышло Ok")),
        },
        Expect::Standard => match own(&job.case.pdf, &options) {
            Ok(r) if r.spent.stroke_gs_differs > 0 => Ok(("standard".into(), "-".into())),
            Ok(_) => Err("известное расхождение с gs не сосчитано".into()),
            Err(e) => Err(format!("рендер: {e}")),
        },
        Expect::Relation(clipped) => {
            let a = own(&job.case.pdf, &options).map_err(|e| format!("рендер: {e}"))?;
            let b = own(clipped, &options).map_err(|e| format!("рендер обрезанного: {e}"))?;
            if a.hash == b.hash {
                Ok(("relation".into(), "-".into()))
            } else {
                Err("отношение Р4: пластины не равны пластинам обрезанного пути".into())
            }
        }
    }
}

/// Groups: the cases of one group give the same planes.
fn groups_equal(jobs: &[Job<'_>], hashes: &[Option<String>], side: &str) -> Vec<String> {
    let mut seen: BTreeMap<(String, &'static str, u32), (String, String)> = BTreeMap::new();
    let mut errors = Vec::new();
    for (job, hash) in jobs.iter().zip(hashes) {
        let (Some(group), Some(hash)) = (&job.case.group, hash) else {
            continue;
        };
        let key = (group.clone(), job.device.name(), job.ppi);
        match seen.get(&key) {
            Some((first, name)) if first != hash => errors.push(format!(
                "{side}: group {group} {} {} ppi: {} ≠ {name}",
                job.device.name(),
                job.ppi,
                job.case.name
            )),
            Some(_) => {}
            None => {
                seen.insert(key, (hash.clone(), job.case.name.clone()));
            }
        }
    }
    errors
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: skipped, the file is being regenerated");
        return;
    }
    let cases = cases::all();
    let (jobs, _) = common::shared::sample("synthetic hashes", jobs(&cases), false);
    let file = read_file();
    let results = parallel(&jobs, |job| {
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let (name, device, ppi) = job.key();
        let Some(row) = file.get(&(name.clone(), device.to_string(), ppi)) else {
            return (
                Err(format!("{name} {device} {ppi}: no row in the file; {HINT}")),
                None,
            );
        };
        if row.sha256 != sha {
            return (
                Err(format!("{name} {device} {ppi}: вход изменился; {HINT}")),
                None,
            );
        }
        if let Some(kind) = kind_of(job) {
            return match kind_result(job, kind, &row.hash) {
                Ok(()) => (Ok(()), Some(row.hash.clone())),
                Err(e) => (Err(format!("{name} {device} {ppi}: {e}")), None),
            };
        }
        match own_result(job) {
            Ok((hash, size)) if hash == row.hash && (size == "-" || size == row.size) => {
                (Ok(()), Some(hash))
            }
            Ok((hash, size)) => (
                Err(format!(
                    "{name} {device} {ppi}: свой {hash} {size}, файл {} {}",
                    row.hash, row.size
                )),
                Some(hash),
            ),
            Err(e) => (Err(format!("{name} {device} {ppi}: {e}")), None),
        }
    });
    let hashes: Vec<Option<String>> = results.iter().map(|(_, h)| h.clone()).collect();
    let mut errors: Vec<String> = results.into_iter().filter_map(|(r, _)| r.err()).collect();
    errors.extend(groups_equal(&jobs, &hashes, "свой"));
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "synthetics: {} of {total} are wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("synthetics: {total} of {total} by the file");
}

/// The plane rasters in PGM: the own and the reference.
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
    let extra: Option<u64> = std::env::var("PDFE_RENDER_SEED")
        .ok()
        .and_then(|s| s.parse().ok());
    let base = cases.len();
    if let Some(seed) = extra {
        cases.extend(cases::fills(seed, &format!("З{seed}")));
    }
    let (jobs, _) = common::shared::sample("synthetic with_gs", jobs(&cases), false);
    let cache = cache();
    let inputs = Temp::new("inputs");
    let out = Temp::new("diff");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    struct Res {
        line: Option<String>,
        error: Option<String>,
        gs_hash: Option<String>,
    }
    let base_names: std::collections::BTreeSet<String> =
        cases[..base].iter().map(|c| c.name.clone()).collect();
    let results = parallel(&jobs, |job| {
        let (name, device, ppi) = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let in_file = base_names.contains(&name);
        if !matches!(job.case.expect, Expect::Match) {
            let line = in_file.then(|| match own_result(job) {
                Ok((hash, size)) => format!("{name}\t{device}\t{ppi}\t{sha}\t{size}\t{hash}"),
                Err(e) => format!("{name}\t{device}\t{ppi}\t{sha}\t-\tошибка: {e}"),
            });
            return Res {
                line,
                error: None,
                gs_hash: None,
            };
        }
        let input = input(&inputs.0, &name, &job.case.pdf);
        let reference = common::shared::reference(&cache, &input, &job.recipe(), &GS);
        let reference = match reference {
            Ok((r, _)) => r,
            Err(e) => {
                return Res {
                    line: None,
                    error: Some(format!("{name} {device} {ppi}: нет эталона gs: {e:?}")),
                    gs_hash: None,
                };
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
        // A variant row: the render with the kind in the set is compared with gs, and the own one
        // must differ.
        let kind = kind_of(job);
        let options = match kind {
            Some(row) => with_kind(&job.options(), row),
            None if gs_mode_row(job).is_some() => gs_mode_options(job),
            None => job.options(),
        };
        if gs_mode_row(job).is_some()
            && let Err(e) = own_result(job)
        {
            errors.push(e);
        }
        if kind.is_some() && own(&job.case.pdf, &job.options()).is_ok_and(|s| s.hash == gs_hash) {
            errors.push("by the standard = gs, but the row is in KIND_ROWS".into());
        }
        match own(&job.case.pdf, &options) {
            Ok(seen) if seen.hash != gs_hash => {
                // The raster of the difference: the same render again (principle 5).
                match ours(&job.case.pdf, &options) {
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
                        dump(&out.0, &stem, &side, &reference);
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
            }
            Ok(_) => {}
            Err(e) => errors.push(format!("рендер: {e}")),
        }
        Res {
            line,
            error: (!errors.is_empty())
                .then(|| format!("{name} {device} {ppi}: {}", errors.join("; "))),
            gs_hash: Some(gs_hash),
        }
    });
    let gs_hashes: Vec<Option<String>> = results.iter().map(|r| r.gs_hash.clone()).collect();
    let mut errors: Vec<String> = results.iter().filter_map(|r| r.error.clone()).collect();
    errors.extend(groups_equal(&jobs, &gs_hashes, "gs"));
    if regen {
        let mut text = String::from(
            "# Synthetics: name\tdevice\tppi\tsha256 of the input\tsize\thash of the gs plates \
             or the expectation. Recomputed only from the gs references.\n",
        );
        for line in results.iter().filter_map(|r| r.line.clone()) {
            text.push_str(&line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("synthetic.tsv regenerated");
    }
    let total = jobs.len();
    if errors.is_empty() {
        eprintln!("synthetics with gs: {total} of {total}");
        return;
    }
    let kept: PathBuf = out.keep();
    panic!(
        "synthetics with gs: {} of {total} are wrong (rasters: {}):\n{}",
        errors.len(),
        kept.display(),
        errors.join("\n")
    );
}

//

/// A plane of the own render: width, height and the colourant values in 8 or 16 bits.
struct Plate {
    width: usize,
    values: Vec<u32>,
}

impl Plate {
    fn painted(&self) -> std::collections::BTreeSet<(usize, usize)> {
        self.values
            .iter()
            .enumerate()
            .filter(|(_, v)| **v != 0)
            .map(|(i, _)| (i / self.width, i % self.width))
            .collect()
    }
}

fn plates(pdf: &[u8], (ppi, gs_mode): (u32, bool), bits: Bits) -> Vec<Plate> {
    let mut options = common::gs_options(ppi);
    options.gs_mode = gs_mode;
    options.bits = bits;
    let r = ours(pdf, &options).expect("render");
    r.plates
        .iter()
        .map(|p| Plate {
            width: r.width as usize,
            values: match &p.ink {
                gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
                gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
            },
        })
        .collect()
}

/// 'a–b' or 'a' → [a, b].
fn range(text: &str) -> (usize, usize) {
    let text = text.trim();
    match text.split_once('–') {
        Some((a, b)) => (a.trim().parse().unwrap(), b.trim().parse().unwrap()),
        None => {
            let v = text.parse().unwrap();
            (v, v)
        }
    }
}

/// A set of pixels from 'rows a–b: columns c–d, e–f; rows …' or 'rows a–b c–d'.
fn region(text: &str) -> std::collections::BTreeSet<(usize, usize)> {
    let mut set = std::collections::BTreeSet::new();
    for part in text.split("; ") {
        let part = part.trim().strip_prefix("стр. ").expect("row.");
        let (rows, cols) = match part.split_once(": стлб. ") {
            Some((rows, cols)) => (rows, cols.to_string()),
            None => {
                let (rows, cols) = part.split_once(' ').expect("row a–b c–d");
                (rows, cols.to_string())
            }
        };
        let (r0, r1) = range(rows);
        for cols in cols.split(", ") {
            let (c0, c1) = range(cols);
            for r in r0..=r1 {
                for c in c0..=c1 {
                    set.insert((r, c));
                }
            }
        }
    }
    set
}

/// The check of one result at a resolution, in the gs mode or not; `Err` says how they differed.
fn check_outcome(pdf: &[u8], ppi: (u32, bool), outcome: &str) -> Result<(), String> {
    let eight = plates(pdf, ppi, Bits::Eight);
    let index = |name: &str| match name {
        "C" => 0,
        "M" => 1,
        "Y" => 2,
        _ => 3,
    };
    for part in outcome.split(" | ") {
        let part = part.trim();
        if part == "пусто" {
            if eight.iter().any(|p| p.values.iter().any(|&v| v != 0)) {
                return Err("ждали пусто".into());
            }
        } else if let Some(rest) = part.strip_prefix("C = ") {
            let want: u32 = rest.split(' ').next().unwrap().parse().unwrap();
            if eight[0].values.iter().any(|&v| v != want) {
                return Err(format!("C ≠ {want}: {:?}", &eight[0].values[..1]));
            }
        } else if let Some(rest) = part.strip_prefix("C,M,Y,K (16 бит, краска) = ") {
            let sixteen = plates(pdf, ppi, Bits::Sixteen);
            let want = rest.split(';').next().unwrap();
            for (k, v) in want.split(',').enumerate() {
                let v: u32 = v.trim().parse().unwrap();
                if sixteen[k].values.iter().any(|&x| x != v) {
                    return Err(format!("plate {k} (16 bits) ≠ {v}"));
                }
            }
        } else if let Some(rest) = part.strip_prefix("C,M,Y,K = ") {
            for (k, v) in rest.split(',').enumerate() {
                let v: u32 = v.trim().parse().unwrap();
                if eight[k].values.iter().any(|&x| x != v) {
                    return Err(format!("пластина {k} ≠ {v}"));
                }
            }
        } else if part.contains(" пикс.; рамка стр. ") {
            let k = &eight[3];
            let painted = k.painted();
            let mut fields = part.split("; ");
            let count: usize = fields
                .next()
                .unwrap()
                .strip_suffix(" пикс.")
                .unwrap()
                .parse()
                .unwrap();
            let frame = fields.next().unwrap().strip_prefix("рамка стр. ").unwrap();
            let (rows, cols) = frame.split_once(" × стлб. ").unwrap();
            let ((r0, r1), (c0, c1)) = (range(rows), range(cols));
            let got = (
                painted.len(),
                painted.iter().map(|p| p.0).min(),
                painted.iter().map(|p| p.0).max(),
                painted.iter().map(|p| p.1).min(),
                painted.iter().map(|p| p.1).max(),
            );
            if got != (count, Some(r0), Some(r1), Some(c0), Some(c1)) {
                return Err(format!(
                    "expected {count} px in the frame {r0}–{r1} × {c0}–{c1}, got {got:?}"
                ));
            }
            if let Some(pixel) = fields.next() {
                let pixel = pixel.strip_prefix("пиксель стр. ").unwrap();
                let (r, rest) = pixel.split_once(", стлб. ").unwrap();
                let (c, state) = rest.split_once(' ').unwrap();
                let at = (r.parse::<usize>().unwrap(), c.parse::<usize>().unwrap());
                let want = state == "закрашен";
                if painted.contains(&at) != want {
                    return Err(format!("пиксель {at:?}: ждали «{state}»"));
                }
            }
        } else {
            let (plate, spec) = match part.split_once(": стр. ") {
                Some((p, rest)) if p.len() <= 2 => (index(p), format!("стр. {rest}")),
                _ => (3, part.to_string()),
            };
            let want = region(&spec);
            let got = eight[plate].painted();
            if want != got {
                let extra: Vec<_> = got.difference(&want).take(5).collect();
                let lost: Vec<_> = want.difference(&got).take(5).collect();
                return Err(format!("plate {plate}: extra {extra:?}, missing {lost:?}"));
            }
        }
    }
    Ok(())
}

//
//
//
#[test]
fn research21_table() {
    let rows = cases::table21();
    let mut errors = Vec::new();
    for (name, pdf, ppi, outcome) in &rows {
        let gs_mode = cases::gs_mode(name, *ppi);
        if let Err(e) = check_outcome(pdf, (*ppi, gs_mode), outcome) {
            errors.push(format!("{name} ({ppi} ppi, «{outcome}»): {e}"));
        }
    }
    assert!(
        errors.is_empty(),
        "result of the table §9.3: {} of {}:\n{}",
        errors.len(),
        rows.len(),
        errors.join("\n")
    );
    eprintln!("result of the table §9.3: {} of {}", rows.len(), rows.len());
}

/// The shared render cache ([`common::shared::seen`]) gives what a render without it gives:
/// all jobs of every 23rd case — one input with different options (device, resolution),
/// refusals among them; the second call takes the cache. One test for the helper of every
/// suite: the key holds the render path, the input and the whole `Options`, and the render
/// gets exactly them.
#[test]
fn seen_cache_equals_render() {
    let cases: Vec<Case> = cases::all().into_iter().step_by(23).collect();
    let mut checked = 0;
    for job in jobs(&cases) {
        let options = job.options();
        let direct = rendered(&job.case.pdf, &options)
            .map(|r| common::shared::Seen::of(&r))
            .map_err(|e| e.to_string());
        for _ in 0..2 {
            let cached = own(&job.case.pdf, &options).map_err(|e| e.to_string());
            assert_eq!(cached, direct, "{:?}", job.key());
        }
        checked += 1;
    }
    eprintln!("render cache: {checked} jobs = render without it");
}
