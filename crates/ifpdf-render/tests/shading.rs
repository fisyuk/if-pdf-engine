//! A3 S1-19: shadings of types 2 and 3 against gs. The reference plate hashes are in
//! `tests/shading.tsv` (one row per case × device × resolution, like `synthetic.tsv` of S1-14).
//!
//! - `hashes`: everywhere, without gs: the own render against the file.
//! - `with_gs`: on macOS: the gs reference (the stand recipe with the profiles `gsref.txt`) against
//!   the file and the own render; the file is recomputed with `PDFE_RENDER_REGEN=1`.
//! - `built_as_described`: on macOS: gs run by the command line of the description (`research/26`,
//!   'Sources') gives the `sha` of the §17 row (a check of the build, R15).
//! - `PDFE_SHADE_ONLY=<substring>`: only the cases with the substring in the name (debugging).
//! - Check A2 of S1-36 (`common::render_with`): the full set of band heights (1, 2, 3, 7, 64,
//!   random) and the passes are for all jobs of the cases in [`full_a2`] (the first case with each
//!   feature of [`A2_FEATURES`]); for the others, bands of 7 rows on the jobs of the first
//!   resolution, without the 'draft' at 8 and 16 bits; an input with the same settings is checked
//!   once per process, with the deepest of the requested depths ([`render_case`]).
//! - The list of known differences `tests/shading_known.tsv`: [`KNOWN_DEFAULT`],
//!   `PDFE_SHADE_KNOWN=1|0`; the rules are in [`settle`].

#[path = "shading/branches.rs"]
mod branches;
#[path = "shading/cases.rs"]
mod cases;
mod common;
#[path = "shading/families.rs"]
mod families;
#[path = "shading/mesh_families.rs"]
mod mesh_families;
#[path = "shading/meshes.rs"]
mod meshes;
#[path = "shading/random_r11.rs"]
mod random_r11;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Expect};
use common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/shading.tsv");
const HINT: &str = "recompute: PDFE_RENDER_REGEN=1 cargo test -p ifpdf-render --test shading";
const KNOWN_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/shading_known.tsv");

/// Whether the list of known differences of types 2 and 3 (`KNOWN_FILE`) is on by default. Until
/// Ilya has decided whether to land part 2 with the remainder (the coordinator's answer to
/// `stop.md` c90860ac, item 5): no, A3 requires all jobs to match. `PDFE_SHADE_KNOWN=1` turns the
/// list on, `PDFE_SHADE_KNOWN=0` turns it off; any other value is an error.
const KNOWN_DEFAULT: bool = false;

/// A3 job: case, device, resolution.
type Key = (String, String, u32);

/// Result of the comparison of a job: `differs`: the own render differs from the reference (the
/// only thing the known list forgives), `own`: the hash of the own render, `other`: other errors
/// (input, reference, render, expectation).
struct Verdict {
    key: Key,
    differs: Option<String>,
    own: Option<String>,
    other: Vec<String>,
}

impl Verdict {
    fn new(job: &Job<'_>) -> Verdict {
        let (name, device, ppi) = job.key();
        Verdict {
            key: (name, device.to_string(), ppi),
            differs: None,
            own: None,
            other: Vec::new(),
        }
    }
}

/// The list of known differences: job → the hash of the own render at the time of landing.
type Known = BTreeMap<Key, String>;

/// Rows of the list of known differences: case, device, ppi, reason, own hash.
fn read_known(text: &str) -> Known {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let [name, device, ppi, _why, own] = cols[..] else {
                panic!("row of shading_known.tsv: {line}")
            };
            let key = (name.to_string(), device.to_string(), ppi.parse().unwrap());
            (key, own.to_string())
        })
        .collect()
}

/// The list of known differences, if it is on (`KNOWN_DEFAULT`, `PDFE_SHADE_KNOWN`).
fn known() -> Option<Known> {
    known_switch(std::env::var("PDFE_SHADE_KNOWN"))
        .unwrap()
        .then(|| read_known(&fs::read_to_string(KNOWN_FILE).unwrap()))
}

/// Value of `PDFE_SHADE_KNOWN`: '1' is on, '0' is off, absent is [`KNOWN_DEFAULT`], anything else
/// is an error.
fn known_switch(value: Result<String, std::env::VarError>) -> Result<bool, String> {
    match value {
        Ok(v) if v == "1" => Ok(true),
        Ok(v) if v == "0" => Ok(false),
        Err(std::env::VarError::NotPresent) => Ok(KNOWN_DEFAULT),
        other => Err(format!("PDFE_SHADE_KNOWN: expected 1 or 0, got {other:?}")),
    }
}

/// A3 errors by jobs (one row per job), with the known list `known` taken into account: a
/// difference from the list is forgiven only if the own hash equals the recorded one, otherwise the
/// error is 'changed'; one not in the list is an error; a job from the list that matched is an
/// error too (remove the row: the list only shrinks as the hunt goes on); with `whole` (without
/// `PDFE_SHADE_ONLY`) a list row without a job is an error. The second item is the number of
/// forgiven ones.
fn settle(verdicts: &[Verdict], known: Option<&Known>, whole: bool) -> (Vec<String>, usize) {
    let mut errors = Vec::new();
    let mut forgiven = 0;
    for v in verdicts {
        let listed = known.and_then(|k| k.get(&v.key));
        let mut parts = v.other.clone();
        match (&v.differs, listed) {
            (Some(_), Some(own)) if v.own.as_ref() == Some(own) => forgiven += 1,
            (Some(d), Some(own)) => parts.push(format!(
                "известное расхождение изменилось: {d}; свой {}, в shading_known.tsv {own}",
                v.own.as_deref().unwrap_or("-")
            )),
            (Some(d), None) => parts.push(d.clone()),
            (None, Some(_)) if v.other.is_empty() => parts
                .push("известное расхождение сошлось — убрать строку из shading_known.tsv".into()),
            _ => {}
        }
        if !parts.is_empty() {
            let (name, device, ppi) = &v.key;
            errors.push(format!("{name} {device} {ppi}: {}", parts.join("; ")));
        }
    }
    if whole && let Some(known) = known {
        let seen: BTreeSet<&Key> = verdicts.iter().map(|v| &v.key).collect();
        for (name, device, ppi) in known.keys().filter(|k| !seen.contains(k)) {
            errors.push(format!(
                "{name} {device} {ppi}: row of shading_known.tsv without a job"
            ));
        }
    }
    (errors, forgiven)
}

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
}

struct Job<'a> {
    case: &'a Case,
    device: Device,
    ppi: u32,
    /// The 'draft' job (`Case::draft`): a render with `draft`, compared against gs.
    draft: bool,
    /// The depth of the A2 check of the renders of the job ([`full_a2`]).
    a2: A2,
}

impl Job<'_> {
    fn key(&self) -> (String, &'static str, u32) {
        let name = if self.draft {
            format!("{}:draft", self.case.name)
        } else {
            self.case.name.clone()
        };
        (name, self.device.name(), self.ppi)
    }

    /// A refusal at 16 bits instead of the expectation of the case (`Case::sixteen`).
    fn sixteen(&self) -> Option<&'static str> {
        if self.draft || self.device != Device::Psd16 {
            return None;
        }
        self.case.sixteen
    }

    /// The label of the expected refusal of the normal mode: 16 bits (`Case::sixteen`) or
    /// `Expect::NotReady`.
    fn not_ready(&self) -> Option<&'static str> {
        if self.draft {
            return None;
        }
        self.sixteen().or(self.case.expect.not_ready())
    }

    fn options(&self) -> Options {
        let mut o = common::gs_options(self.ppi);
        o.draft = self.draft;
        o.bits = match self.device {
            Device::Tiffsep => Bits::Eight,
            Device::Psd16 => Bits::Sixteen,
        };
        // The names (a) in the set are only a means (146–148, the tints and tones of `branches.rs`,
        // S1-50 Ts5a).
        o.unavailable = common::names_means();
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let device = match self.device {
            Device::Tiffsep => gsref::Device::Tiffsep,
            Device::Psd16 => gsref::Device::Psdcmyk16,
        };
        let mut r = gsref::Recipe::new(device, self.ppi);
        r.profiles = Some(Set::Gsref.recipe());
        r
    }
}

fn selected() -> Vec<Case> {
    let only = std::env::var("PDFE_SHADE_ONLY").ok();
    all_cases()
        .into_iter()
        .filter(|c| only.as_ref().is_none_or(|o| c.name.contains(o.as_str())))
        .collect()
}

/// All A3 cases: §17 of types 2 and 3, the families, §17 of types 1, 4–7.
fn all_cases() -> Vec<Case> {
    cases::all()
        .into_iter()
        .chain(families::all())
        .chain(meshes::research26())
        .chain(mesh_families::all())
        .chain(meshes::review())
        // The R11 branches (S1-28).
        .chain(branches::all())
        // The start of a shading pattern (brief S1-73 P1, T3).
        .chain(cases::starts())
        // Text with a shading pattern (brief S1-73 P2, step 1).
        .chain(cases::text_patterns())
        // Fill and stroke with a shading part in the implicit group (brief S1-85, check 2).
        .chain(cases::fill_strokes())
        .map(drawn_since_p5)
        .collect()
}

/// The gs complaint kinds (R8, 'Ilya') refused the page before S1-263 P5 and are drawn since: the
/// normal mode is 'matched' with gs, but the cases whose shading is left out with its record where
/// gs draws (`with_gs` at S1-263 P5: own 0 where gs paints); the 'draft' rows stay as they were.
fn drawn_since_p5(mut case: Case) -> Case {
    const LEFT_OUT: &[&str] = &["r26-167", "r26-168", "r26-169", "ос-018", "ос-024"];
    if matches!(case.expect, Expect::NotReady("Ilya")) {
        case.expect = if LEFT_OUT.contains(&case.name.as_str()) {
            Expect::LeftOut
        } else {
            Expect::Match
        };
    }
    case
}

/// Cases rendered at every resolution of [`Case::ppis`] (S1-81-P4, step (e)); every other case only
/// at its first resolution, with its A2 depth. The cases whose gs rows changed at 150, 300 or 600
/// ppi while their 72 ppi rows did not (`pdf-e` history of `shading.tsv`, `f8be8bbdd` and
/// `9d2b5f81a`; `docs/tasks/S1-81-P4/measurements.md`), then one case per shading type and per
/// mechanism that reads the device pixel size: type 1 (`f-000`), type 2 with a sampled function and
/// `Extend` (`os-002`), type 3 with `Extend` (`r-002`), type 4 (`s-000`), type 5 (`s-001`; types 6
/// and 7: the first list, patch subdivision), smoothness `/SM` (`r11-f-r1`), the draft path
/// (`os-041`).
const ALL_PPIS: [&str; 18] = [
    "с-002",
    "с-007",
    "с-010",
    "с-018",
    "с-022",
    "с-026",
    "с-030",
    "с-042",
    "с-055",
    "цс-003",
    "цс-011",
    "ф-000",
    "os-002",
    "r-002",
    "с-000",
    "с-001",
    "р11-ф-р1",
    "os-041",
];

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    // The choice is over all cases, not over those selected by `PDFE_SHADE_ONLY`: a case has one
    // depth under any selection.
    static FULL: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    let names = FULL.get_or_init(|| {
        let all = all_cases();
        all.iter()
            .zip(full_a2(&all))
            .filter(|(_, full)| *full)
            .map(|(case, _)| case.name.clone())
            .collect()
    });
    for case in cases {
        let full = names.contains(&case.name);
        for device in Device::ALL {
            for (i, &ppi) in case.ppis.iter().enumerate() {
                if i > 0 && !ALL_PPIS.contains(&case.name.as_str()) {
                    continue;
                }
                for draft in [false, true] {
                    if !draft || case.draft {
                        // The other cases: one band height per job of the first resolution, without
                        // the 'draft' at 8 and at 16 bits: two jobs of the case.
                        let a2 = match (full, i == 0 && !draft) {
                            (true, _) => A2::Full,
                            (false, true) => A2::Light,
                            (false, false) => A2::Off,
                        };
                        jobs.push(Job {
                            case,
                            device,
                            ppi,
                            draft,
                            a2,
                        });
                    }
                }
            }
        }
    }
    jobs
}

fn read_file() -> BTreeMap<(String, String, u32), (String, String, String)> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, device, ppi, sha256, size, hash] = cols[..] else {
            panic!("row of shading.tsv: {line}")
        };
        rows.insert(
            (name.to_string(), device.to_string(), ppi.parse().unwrap()),
            (sha256.to_string(), size.to_string(), hash.to_string()),
        );
    }
    rows
}

/// The 'smooth colour' mask of a side in the form of `gsref`.
fn smooth_of(rendered: &ifpdf_render::Rendered) -> Option<gsref::Smooth> {
    let mask = rendered.smooth.as_ref()?;
    let mut out = gsref::Smooth::new(mask.width, mask.height);
    for (i, source) in mask.sources.iter().enumerate() {
        let source = match source {
            Some(ifpdf_render::Smooth::Shade) => gsref::Source::Shade,
            Some(ifpdf_render::Smooth::Patch) => gsref::Source::Patch,
            Some(ifpdf_render::Smooth::Interpolate) => gsref::Source::Interpolate,
            _ => continue,
        };
        let (x, y) = (i as u32 % mask.width.max(1), i as u32 / mask.width.max(1));
        out.set(x, y, Some(source));
    }
    Some(out)
}

/// The hash of the 'smooth colour' mask: the source per pixel by rows (0 is outside the mask).
fn mask_hash(rendered: &ifpdf_render::Rendered) -> String {
    let Some(mask) = rendered.smooth.as_ref() else {
        return "-".into();
    };
    let bytes: Vec<u8> = mask
        .sources
        .iter()
        .map(|s| match s {
            None => 0,
            Some(ifpdf_render::Smooth::Shade) => 1,
            Some(ifpdf_render::Smooth::Patch) => 2,
            Some(_) => 3,
        })
        .collect();
    gsref::hex(&gsref::sha256(&bytes))
}

/// The own result of 'smooth colour': a render with the mask and a render of the twin.
fn own_smooth(
    job: &Job<'_>,
    twin: &[u8],
) -> Result<(ifpdf_render::Rendered, ifpdf_render::Rendered), String> {
    own_smooth_with(job, twin, &job.options())
}

/// [`own_smooth`] with the parameters `base` (a row of the variant: with the kind in the set, brief
/// S1-50).
fn own_smooth_with(
    job: &Job<'_>,
    twin: &[u8],
    base: &Options,
) -> Result<(ifpdf_render::Rendered, ifpdf_render::Rendered), String> {
    own_smooth_on(job, &job.case.pdf, twin, base)
}

/// [`own_smooth_with`] on the page `page` of the case (the case page or [`compared_page`]).
fn own_smooth_on(
    job: &Job<'_>,
    page: &[u8],
    twin: &[u8],
    base: &Options,
) -> Result<(ifpdf_render::Rendered, ifpdf_render::Rendered), String> {
    let mut options = base.clone();
    options.smooth_mask = true;
    let own = render_case(page, &options, job.a2).map_err(|e| format!("рендер: {e}"))?;
    if let Some(code) = job.case.warning
        && !job.draft
        && !own
            .warnings
            .iter()
            .chain(&own.repairs)
            .any(|w| w.code == code)
    {
        return Err(format!("no warning {code}"));
    }
    let twin = render_case(twin, base, job.a2).map_err(|e| format!("twin render: {e}"))?;
    Ok((own, twin))
}

/// The page of the own side in the comparison with gs. A type 1 [`Expect::SmoothStandard`] case
/// draws its `equivalent`, the page of the gs side: the strip count of the page `/SM` moves single
/// edge pixels in gs and in the engine alike, so both sides draw one page (S1-197, measure
/// `s197_f1`; coordinator ruling of 2026-12-14). The twin and the blank of such a case are at the
/// `/SM` of the equivalent. The file row keeps the own hash of the case page.
fn compared_page<'a>(job: &Job<'a>) -> &'a [u8] {
    let pdf = &job.case.pdf;
    let type1 = pdf
        .windows(b"/ShadingType 1 ".len())
        .any(|w| w == b"/ShadingType 1 ");
    match &job.case.expect {
        Expect::SmoothStandard { equivalent, .. } if !job.draft && type1 => equivalent,
        _ => pdf,
    }
}

/// A type 1 [`Expect::SmoothStandard`] job of [`random_r11::LIST_COLORS`]: it may differ from gs
/// without `pdf.by_standard`, which the type 1 paint pass does not write (case 2 of `f1` in `random_r11.rs`, the gs
/// list-end colour of `research/26` §20.4 item 4; coordinator ruling of 2026-12-14 on S1-197).
fn listed(job: &Job<'_>, device: &str, ppi: u32) -> bool {
    !std::ptr::eq(compared_page(job), job.case.pdf.as_slice())
        && random_r11::LIST_COLORS
            .iter()
            .any(|(name, jobs)| *name == job.case.name && jobs.contains(&(device, ppi)))
}

/// The value of a 'smooth colour' file row: `smooth:<plates>:<mask>:<twin>`.
fn smooth_value(own: &ifpdf_render::Rendered, twin: &ifpdf_render::Rendered) -> String {
    format!(
        "smooth:{}:{}:{}",
        plates_hash(&to_gsref(&own.plates)),
        mask_hash(own),
        plates_hash(&to_gsref(&twin.plates))
    )
}

/// A render of a case with the A2 check of depth `depth`; an input with the same settings (for
/// jobs: resolution, bit depth, 'draft', the 'smooth colour' mask) is checked once per process with
/// each depth that is deeper than the one already passed: `with_gs` draws a job twice, `hashes` and
/// `with_gs` use the same jobs, and the input of the 'smooth colour' twin can be a job of another
/// case with another depth. The result is the deepest of the requested depths in any order of
/// requests (decision of the coordinator, narrow review of landing 3, item 5).
fn render_case(pdf: &[u8], options: &Options, depth: A2) -> Result<ifpdf_render::Rendered, Error> {
    render_at(pdf, options, a2_depth(pdf, options, depth))
}

/// The A2 depth [`render_case`] runs for `depth`: `depth` when it is deeper than the depths
/// this input with these settings was already checked with in the process, else `Off`.
fn a2_depth(pdf: &[u8], options: &Options, depth: A2) -> A2 {
    /// Hash and length of the input; resolution; 16 bits, 'draft', the 'smooth colour' mask.
    type Key = (u64, usize, u32, bool, bool, bool);
    static CHECKED: Mutex<BTreeMap<Key, A2>> = Mutex::new(BTreeMap::new());
    let key = {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        pdf.hash(&mut h);
        (
            h.finish(),
            pdf.len(),
            options.ppi,
            options.bits == Bits::Sixteen,
            options.draft,
            options.smooth_mask,
        )
    };
    let mut checked = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    let done = checked.entry(key).or_insert(A2::Off);
    if depth > *done {
        *done = depth;
        depth
    } else {
        A2::Off
    }
}

/// Render with the A2 check of `depth` as given.
fn render_at(pdf: &[u8], options: &Options, depth: A2) -> Result<ifpdf_render::Rendered, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    render_with(&doc, &page, options, depth)
}

/// What the checks take from a render (S1-81-P4): the plate hash, the size, the warning and
/// repair codes, «by the standard», the counts.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    hash: String,
    size: String,
    codes: Vec<&'static str>,
    by_standard: bool,
    spent: ifpdf_render::Spent,
    /// The records of objects left out.
    left_out: usize,
}

impl Seen {
    fn of(r: &ifpdf_render::Rendered) -> Seen {
        let g = to_gsref(&r.plates);
        Seen {
            hash: plates_hash(&g),
            size: format!("{}x{}", g.width, g.height),
            codes: r
                .warnings
                .iter()
                .chain(&r.repairs)
                .map(|w| w.code)
                .collect(),
            by_standard: by_standard(r),
            spent: r.spent,
            left_out: r.omitted.list.len(),
        }
    }
}

/// Cell of [`render_seen`]: filled once, the other callers wait for it.
type SeenCell = std::sync::Arc<std::sync::OnceLock<Result<Seen, Error>>>;

/// [`render_case`] reduced to [`Seen`], once per process for an input with the same options
/// (S1-81-P4): `hashes` and `with_gs` render the same jobs, `with_gs` some of them twice;
/// the same input with the same options gives the same render (principle 5), so the second
/// caller takes the first one's result. The key is the input bytes and the whole `Options`.
/// The A2 check is not cached: a depth [`a2_depth`] still asks for renders again with it.
/// `seen_cache_equals_render` compares the cache with a render without it.
fn render_seen(pdf: &[u8], options: &Options, depth: A2) -> Result<Seen, Error> {
    type Memo = BTreeMap<Vec<u8>, Vec<(Options, SeenCell)>>;
    static MEMO: Mutex<Memo> = Mutex::new(BTreeMap::new());
    let cell = {
        let mut memo = MEMO.lock().unwrap_or_else(|e| e.into_inner());
        let list = memo.entry(pdf.to_vec()).or_default();
        match list.iter().find(|(o, _)| o == options) {
            Some((_, cell)) => cell.clone(),
            None => {
                let cell = SeenCell::default();
                list.push((options.clone(), cell.clone()));
                cell
            }
        }
    };
    let depth = a2_depth(pdf, options, depth);
    let mut filled = false;
    let seen = cell
        .get_or_init(|| {
            filled = true;
            render_at(pdf, options, depth).map(|r| Seen::of(&r))
        })
        .clone();
    if depth != A2::Off && !filled {
        return render_at(pdf, options, depth).map(|r| Seen::of(&r));
    }
    seen
}

/// Features that select the full A2 set ([`a2_features`]; coordinator's decision 'A10 and the time
/// of `shading`', item 3, and narrow review of landing 3, item 2): the kind of shading (types 1–7)
/// and the band code branches that the case sets.
const A2_FEATURES: [&str; 20] = [
    "тип 1",
    "тип 2",
    "тип 3",
    "тип 4",
    "тип 5",
    "тип 6",
    "тип 7",
    "узор",
    "sh",
    "маска",
    "смешение",
    "группа",
    "фон",
    "продолжение",
    "плашка",
    "заливка",
    "черновик",
    "плавный цвет",
    "left out",
    "предупреждение",
];

/// The features of a case from [`A2_FEATURES`]: the shading kind `/ShadingType` 1–7; a pattern
/// (`/PatternType 2`) and the `sh` operator; the compositor: `/SMask`, `/BM`, `/Group`;
/// `/Background`; `/Extend [true`; a spot colourant: `/Separation` or `/DeviceN` (more plates than
/// CMYK: bands and assembly with spot colourants); a fill: without the compositor, a content stream
/// with a path-fill operator (`f`, `f*`, `F`, `B`, `B*`, `b`, `b*`) and a device colour (`k`, `g`,
/// `rg`): the band command `Put`; 'draft'; a 'smooth colour' mask with a twin; a shading left out
/// with its record (an expected refusal before S1-263 P5);
/// a warning. The operators are searched only in streams (the word `f` is in the `xref` table). 8
/// and 16 bits, the resolutions of the case and a result-error are jobs of the case: the full set
/// runs on all of them.
fn a2_features(case: &Case) -> Vec<&'static str> {
    let has = |pattern: &[u8]| case.pdf.windows(pattern.len()).any(|w| w == pattern);
    let streams = content_streams(&case.pdf);
    // The operator `op` as a separate word in the stream `s`: a space or a line feed before and
    // after.
    let word = |s: &[u8], op: &[u8]| {
        s.windows(op.len() + 2).any(|w| {
            w[0].is_ascii_whitespace()
                && &w[1..=op.len()] == op
                && w[op.len() + 1].is_ascii_whitespace()
        })
    };
    let any = |s: &[u8], ops: &[&[u8]]| ops.iter().any(|op| word(s, op));
    let composing = has(b"/SMask") || has(b"/BM") || has(b"/Group");
    let fill: [&[u8]; 7] = [b"f", b"f*", b"F", b"B", b"B*", b"b", b"b*"];
    let device: [&[u8]; 3] = [b"k", b"g", b"rg"];
    A2_FEATURES
        .into_iter()
        .filter(|&name| match name {
            "узор" => has(b"/PatternType 2"),
            "sh" => streams.iter().any(|s| word(s, b"sh")),
            "маска" => has(b"/SMask"),
            "смешение" => has(b"/BM"),
            "группа" => has(b"/Group"),
            "фон" => has(b"/Background"),
            "продолжение" => has(b"/Extend [true"),
            "плашка" => has(b"/Separation") || has(b"/DeviceN"),
            "заливка" => {
                !composing && streams.iter().any(|s| any(s, &fill) && any(s, &device))
            }
            "черновик" => case.draft,
            "плавный цвет" => case.expect.smooth(false).is_some(),
            "left out" => matches!(case.expect, Expect::LeftOut),
            "предупреждение" => case.warning.is_some(),
            kind => has(format!("/ShadingType {}", &kind["тип ".len()..]).as_bytes()),
        })
        .collect()
}

/// The data of PDF streams with a line feed at the edges: from the end of `stream` to `endstream`.
fn content_streams(pdf: &[u8]) -> Vec<&[u8]> {
    let find = |from: usize, what: &[u8]| {
        pdf[from..]
            .windows(what.len())
            .position(|w| w == what)
            .map(|at| from + at)
    };
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = find(at, b"stream") {
        if start >= 3 && &pdf[start - 3..start] == b"end" {
            at = start + 6;
            continue;
        }
        let Some(end) = find(start + 6, b"endstream") else {
            break;
        };
        out.push(&pdf[start + 6..end]);
        at = end + 9;
    }
    out
}

/// The cases with the full A2 set: for each feature of [`a2_features`], the first case in order
/// that has it (the choice is deterministic: the order of the cases is the order of [`all_cases`]);
/// the others get bands of 7 rows (`A2::Light`) on two jobs ([`jobs`]).
fn full_a2(cases: &[Case]) -> Vec<bool> {
    let mut seen = BTreeSet::new();
    cases
        .iter()
        .map(|case| {
            a2_features(case)
                .into_iter()
                .fold(false, |full, f| seen.insert(f) | full)
        })
        .collect()
}

/// The full A2 set covers every selection feature of [`A2_FEATURES`], the shading kind (types 1–7)
/// and the band code branches: a feature that is no longer found in the bytes and fields of the
/// cases fails the test instead of silently moving its cases to the light check (narrow review of
/// landing 3, item 4).
#[test]
fn full_a2_covers_kinds_and_branches() {
    let cases = all_cases();
    let full: Vec<&Case> = cases
        .iter()
        .zip(full_a2(&cases))
        .filter_map(|(case, full)| full.then_some(case))
        .collect();
    let covered: BTreeSet<&str> = full.iter().flat_map(|case| a2_features(case)).collect();
    eprintln!(
        "full A2 set: {} of {} cases, {:?}",
        full.len(),
        cases.len(),
        full.iter().map(|c| c.name.as_str()).collect::<Vec<_>>()
    );
    let missing: Vec<&str> = A2_FEATURES
        .into_iter()
        .filter(|need| !covered.contains(need))
        .collect();
    assert!(
        missing.is_empty(),
        "full A2 set without {missing:?}: {covered:?}"
    );
}

static GS_LOCK: Mutex<()> = Mutex::new(());

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    // Threads: by `RUST_TEST_THREADS` if it is set (on the Mac the Claude Code environment sets it,
    // the load rule), otherwise by the number of cores: in CI the jobs take all the cores.
    let threads = std::env::var("RUST_TEST_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
        });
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

/// The own render did something by the standard against gs.
fn by_standard(r: &ifpdf_render::Rendered) -> bool {
    r.warnings.iter().any(|w| w.code == "pdf.by_standard")
}

/// The result of the expected refusal `NotReady` with the label `label`.
fn not_ready_result<T>(result: Result<T, Error>, label: &str) -> Result<(String, String), String> {
    match result {
        Err(Error::NotReady(missing)) if missing.iter().any(|m| m.task == label) => {
            Ok(("not_ready".into(), "-".into()))
        }
        Err(e) => Err(format!("ждали NotReady «{label}», вышло {e}")),
        Ok(_) => Err(format!("ждали NotReady «{label}», вышло Ok")),
    }
}

/// The rows that left 'matched' by the S1-50 kind (brief S1-50, 'Sets with gs references'; a
/// variant by row, [`common::KindRow`]): the file holds the gs hash; own ≠ it, the kind count > 0,
/// the render with the kind in the set = it.
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "c-005",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "c-005",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "c-015",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "c-015",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "c-025",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "c-025",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-002",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-002",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-003",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-003",
        device: "tiffsep",
        ppi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-003",
        device: "tiffsep",
        ppi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-003",
        device: "tiffsep",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-005",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-005",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-009",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-009",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-013",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-013",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "р11-т45-018",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "р11-т45-018",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "цс-005",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "цс-005",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "c-009",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "c-009",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "c-019",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "c-019",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "r26-132",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "r26-132",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "r26-150",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "r26-150",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-002",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-002",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-004",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-004",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-007",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-007",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-008",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-008",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-012",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-012",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-013",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-013",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-014",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-014",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-015",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-015",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-017",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-017",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-000",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-000",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-003",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-003",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-004",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-004",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-005",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-005",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-007",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-007",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-013",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-013",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-016",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-016",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-018",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-018",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-019",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-lab-шире-019",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-инд-lab",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-инд-lab",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-инд-lab-128",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-инд-lab-128",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-bm-л-132",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-bm-л-132",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-ca-bm-л-132",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-ca-bm-л-132",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-ca-л-132",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-комп-ca-л-132",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-132",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-132",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-150",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-150",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-р2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-р2",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-р3",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-р3",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-сплошь",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-л-сплошь",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-маска-л-132",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-маска-л-132",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-маска-л-р2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "р11-маска-л-р2",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
];

/// The reason of the `tiffsep` rows (kind Ts1).
const WHY8: &str = "DeviceGray shading (vertices, function): K = 1 − g without a curve (ISO 32000-2 §10.3.2 → §10.4.2.3; §8.7.4.3: the colours of a shading are in its ColorSpace); gs has the curve K: at 8 bits it differs at individual tones that the interpolation passes through";
/// The reason of the `psdcmyk16` rows (kind Ts1).
const WHY16: &str = "DeviceGray shading (vertices, function): K = 1 − g without a curve (ISO 32000-2 §10.3.2 → §10.4.2.3; §8.7.4.3: the colours of a shading are in its ColorSpace); gs has the curve K: at 16 bits it differs from the light edge";

/// The job row in [`KIND_ROWS`] (the 'draft' has none).
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    (!job.draft)
        .then(|| kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.ppi))
        .flatten()
}

/// A render with the kind of the row in the set: the hash.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    render_seen(&job.case.pdf, &with_kind(&job.options(), row), A2::Off)
        .map(|r| r.hash)
        .map_err(|e| format!("render with the kind: {e}"))
}

/// Parameters of the comparison with gs: for a variant row, with the kind in the set (brief S1-50).
fn compared_options(job: &Job<'_>) -> Options {
    match kind_of(job) {
        Some(row) => with_kind(&job.options(), row),
        None => job.options(),
    }
}

/// A check of a variant row against the gs hash `file` (for 'smooth colour', against the file's
/// value `smooth:…`: it is its own, with the kind in the set).
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    if let Some((twin, _)) = job.case.expect.smooth(job.draft) {
        let (own, own_twin) = own_smooth(job, twin)?;
        let (kinded, kinded_twin) = own_smooth_with(job, twin, &with_kind(&job.options(), row))?;
        return kind_row_check(
            row,
            &smooth_value(&own, &own_twin),
            &own.spent,
            &smooth_value(&kinded, &kinded_twin),
            file,
        );
    }
    let own =
        render_seen(&job.case.pdf, &job.options(), job.a2).map_err(|e| format!("рендер: {e}"))?;
    kind_row_check(row, &own.hash, &own.spent, &kind_hash(job, row)?, file)
}

/// The own result: hash and size, or the expectation.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let options = job.options();
    let result = render_seen(&job.case.pdf, &options, job.a2);
    if let Some(label) = job.sixteen() {
        return not_ready_result(result, label);
    }
    if let Some((twin, _)) = job.case.expect.smooth(job.draft) {
        drop(result);
        let (own, twin) = own_smooth(job, twin)?;
        let g = to_gsref(&own.plates);
        let size =
            if matches!(job.case.expect, Expect::SmoothOrStandard { .. }) && by_standard(&own) {
                "std".to_string()
            } else {
                format!("{}x{}", g.width, g.height)
            };
        return Ok((smooth_value(&own, &twin), size));
    }
    if job.draft {
        return match result {
            Ok(r) => Ok((r.hash, r.size)),
            Err(e) => Err(format!("'draft': {e}")),
        };
    }
    match &job.case.expect {
        Expect::Smooth { twin, .. }
        | Expect::SmoothStandard { twin, .. }
        | Expect::SmoothOrStandard { twin, .. } => {
            drop(result);
            let (own, twin) = own_smooth(job, twin)?;
            let g = to_gsref(&own.plates);
            Ok((
                smooth_value(&own, &twin),
                format!("{}x{}", g.width, g.height),
            ))
        }
        Expect::Match | Expect::Standard { .. } | Expect::MatchOrStandard => match result {
            Ok(r) => {
                if let Some(code) = job.case.warning
                    && !r.codes.contains(&code)
                {
                    return Err(format!("no warning {code}"));
                }
                let size = if matches!(job.case.expect, Expect::MatchOrStandard) && r.by_standard {
                    "std".to_string()
                } else {
                    r.size
                };
                Ok((r.hash, size))
            }
            Err(e) => Err(format!("рендер: {e}")),
        },
        Expect::NotReady(label) => not_ready_result(result, label),
        Expect::LeftOut => match result {
            Ok(r) if r.left_out > 0 => Ok((r.hash, r.size)),
            Ok(_) => Err("left out ('Ilya', a gap), but no record".into()),
            Err(e) => Err(format!("рендер: {e}")),
        },
    }
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: skipped, the file is being regenerated");
        return;
    }
    let cases = selected();
    let only = std::env::var_os("PDFE_SHADE_ONLY").is_some();
    let (jobs, sampled) = common::shared::sample("shading hashes", jobs(&cases), only);
    let file = read_file();
    // `PDFE_SHADE_DUMP=<file>`: the own hashes of all jobs (rollbacks of A2,
    // `method/rollbacks.py`).
    let dump_to = std::env::var_os("PDFE_SHADE_DUMP");
    let own: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let verdicts: Vec<Verdict> = parallel(&jobs, |job| {
        let mut verdict = Verdict::new(job);
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let (name, device, ppi) = job.key();
        let Some((s, size0, hash0)) = file.get(&(name.clone(), device.to_string(), ppi)) else {
            verdict.other.push(format!("no row in the file; {HINT}"));
            return verdict;
        };
        let hash0 = own_part(hash0);
        if *s != sha {
            verdict.other.push(format!("вход изменился; {HINT}"));
            return verdict;
        }
        if let Some(row) = kind_of(job) {
            if let Err(e) = kind_result(job, row, hash0) {
                verdict.other.push(e);
            }
            return verdict;
        }
        let result = own_result(job);
        if dump_to.is_some() {
            let got = match &result {
                Ok((hash, _)) => hash.clone(),
                Err(e) => e.clone(),
            };
            own.lock()
                .unwrap()
                .push(format!("{name}\t{device}\t{ppi}\t{got}\t{}", got == *hash0));
        }
        if let Ok((hash, _)) = &result {
            verdict.own = Some(hash.clone());
        }
        match result {
            Ok((hash, size)) if hash == *hash0 && (size == "-" || size == *size0) => {}
            Ok((hash, size)) => {
                verdict.differs = Some(format!("свой {hash} {size}, файл {hash0} {size0}"));
            }
            Err(e) => verdict.other.push(e),
        }
        verdict
    });
    if let Some(path) = dump_to {
        let mut lines = own.into_inner().unwrap();
        lines.sort();
        fs::write(path, lines.join("\n") + "\n").unwrap();
    }
    let total = jobs.len();
    let known = known();
    let whole = std::env::var_os("PDFE_SHADE_ONLY").is_none() && !sampled;
    let (errors, forgiven) = settle(&verdicts, known.as_ref(), whole);
    assert!(
        errors.is_empty(),
        "shadings: {} of {total} are wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("shadings: {total} of {total} by the file, known differences {forgiven}");
}

fn dump(dir: &std::path::Path, name: &str, ours: &gsref::Rendered, reference: &gsref::Rendered) {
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

/// Pixels where the plates differ: the count, the largest |Δ| (8 bits) and the first places.
fn differ(a: &gsref::Rendered, b: &gsref::Rendered) -> String {
    let mut out = Vec::new();
    for (pa, pb) in a.plates.iter().zip(&b.plates) {
        let (va, vb): (Vec<i64>, Vec<i64>) = match (&pa.ink, &pb.ink) {
            (gsref::Samples::U8(x), gsref::Samples::U8(y)) => (
                x.iter().map(|&v| i64::from(v)).collect(),
                y.iter().map(|&v| i64::from(v)).collect(),
            ),
            (gsref::Samples::U16(x), gsref::Samples::U16(y)) => (
                x.iter().map(|&v| i64::from(v)).collect(),
                y.iter().map(|&v| i64::from(v)).collect(),
            ),
            _ => continue,
        };
        let mut n = 0;
        let mut max = 0;
        let mut first = Vec::new();
        for (k, (x, y)) in va.iter().zip(&vb).enumerate() {
            if x != y {
                n += 1;
                max = max.max((x - y).abs());
                if first.len() < 4 {
                    first.push(format!(
                        "({},{}) {x}/{y}",
                        k as u32 % a.width,
                        k as u32 / a.width
                    ));
                }
            }
        }
        if n > 0 {
            out.push(format!(
                "{} {n} px max {max} [{}]",
                String::from_utf8_lossy(&pa.name),
                first.join(" ")
            ));
        }
    }
    out.join("; ")
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "regenerating the file: only with gs on macOS");
        return;
    }
    let cases = selected();
    let only = std::env::var_os("PDFE_SHADE_ONLY").is_some();
    let (jobs, sampled) = common::shared::sample("shading with_gs", jobs(&cases), only);
    let cache = cache();
    let inputs = Temp::new("shade-inputs");
    let out = Temp::new("shade-diff");
    let file = read_file();
    let results: Vec<(Option<String>, Verdict)> = parallel(&jobs, |job| {
        let mut verdict = Verdict::new(job);
        let (name, device, ppi) = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let standard = !job.draft
            && matches!(job.case.expect, Expect::MatchOrStandard)
            && render_seen(&job.case.pdf, &job.options(), job.a2).is_ok_and(|r| r.by_standard);
        let left_out = !job.draft && matches!(job.case.expect, Expect::LeftOut);
        if standard || left_out || job.not_ready().is_some() {
            return match own_result(job) {
                Ok((hash, size)) => {
                    // A gap: the gs reference of the page differs from the own.
                    if left_out {
                        let input = input(&inputs.0, &name.replace(':', "_"), &job.case.pdf);
                        match common::shared::reference(&cache, &input, &job.recipe(), &GS_LOCK) {
                            Ok((r, _)) if plates_hash(&r) == hash => verdict
                                .other
                                .push("left out (a gap), but own = gs: the row is stale".into()),
                            Ok(_) => {}
                            Err(e) => verdict.other.push(format!("нет эталона gs: {e:?}")),
                        }
                    }
                    (
                        Some(format!("{name}\t{device}\t{ppi}\t{sha}\t{size}\t{hash}")),
                        verdict,
                    )
                }
                Err(e) => {
                    verdict.other.push(e);
                    (None, verdict)
                }
            };
        }
        let input = input(&inputs.0, &name.replace(':', "_"), &job.case.pdf);
        let gs = |path: &gsref::Input| {
            common::shared::reference(&cache, path, &job.recipe(), &GS_LOCK)
                .map(|(r, _)| r)
                .map_err(|e| format!("нет эталона gs: {e:?}"))
        };
        let reference = match gs(&input) {
            Ok(r) => r,
            Err(e) => {
                verdict.other.push(e);
                return (None, verdict);
            }
        };
        let reference = match &job.case.expect {
            Expect::Standard { equivalent, window } if !job.draft => {
                let path = self::input(&inputs.0, &format!("{name}-equivalent"), equivalent);
                match gs(&path).and_then(|e| compose(&reference, &e, *window)) {
                    Ok(r) => r,
                    Err(e) => {
                        verdict.other.push(e);
                        return (None, verdict);
                    }
                }
            }
            Expect::SmoothStandard { equivalent, .. } if !job.draft => {
                let path = self::input(&inputs.0, &format!("{name}-equivalent"), equivalent);
                match gs(&path) {
                    Ok(r) => r,
                    Err(e) => {
                        verdict.other.push(e);
                        return (None, verdict);
                    }
                }
            }
            _ => reference,
        };
        if let Some((twin, blank)) = job.case.expect.smooth(job.draft) {
            // By the standard where gs is wrong in colour (S1-28): the own render writes
            // `pdf.by_standard`: a difference from gs is allowed, the size is `std`.
            let or_standard = matches!(job.case.expect, Expect::SmoothOrStandard { .. })
                && own_smooth(job, twin).is_ok_and(|(own, _)| by_standard(&own));
            let size = if or_standard {
                "std".to_string()
            } else {
                format!("{}x{}", reference.width, reference.height)
            };
            let twin_input = self::input(&inputs.0, &format!("{name}-twin"), twin);
            let blank_input = self::input(&inputs.0, &format!("{name}-blank"), blank);
            let refs = gs(&twin_input).and_then(|t| gs(&blank_input).map(|b| (t, b)));
            let (twin_ref, blank_ref) = match refs {
                Ok(r) => r,
                Err(e) => {
                    verdict.other.push(e);
                    return (None, verdict);
                }
            };
            // A difference only in the jobs of the measurement list (diff review of S1-28, item 4).
            let allowed = match &job.case.expect {
                Expect::SmoothOrStandard { allowed, .. } => allowed.contains(&(device, ppi)),
                _ => false,
            };
            let on_list = listed(job, device, ppi);
            let compared = match smooth_against(job, twin, &reference, &twin_ref, &blank_ref) {
                Err(e) if (or_standard && allowed) || on_list => {
                    let why = if on_list { "listed" } else { "std" };
                    own_smooth_with(job, twin, &compared_options(job)).map(|(own, own_twin)| {
                        (smooth_value(&own, &own_twin), format!("{why}\t{e}"))
                    })
                }
                other => other,
            };
            match compared {
                Ok((value, stats)) => {
                    if let Some(path) = std::env::var_os("PDFE_SHADE_STATS") {
                        let _gs = GS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                        use std::io::Write;
                        if let Ok(mut f) =
                            fs::OpenOptions::new().create(true).append(true).open(path)
                        {
                            let _ = writeln!(f, "{name}\t{device}\t{ppi}\t{stats}");
                        }
                    }
                    verdict.own = Some(value.clone());
                    if !regen {
                        match file.get(&(name.clone(), device.to_string(), ppi)) {
                            Some((s, _, h)) if *s == sha && *h == value => {}
                            Some((s, _, _)) if *s != sha => {
                                verdict.other.push(format!("вход изменился; {HINT}"))
                            }
                            Some(_) => verdict.other.push(format!("own result changed; {HINT}")),
                            None => verdict.other.push(format!("no row in the file; {HINT}")),
                        }
                    }
                    let line = format!("{name}\t{device}\t{ppi}\t{sha}\t{size}\t{value}");
                    return (Some(line), verdict);
                }
                Err(e) => {
                    // The own value, so `settle` reports a known row's real difference.
                    verdict.own = own_smooth_with(job, twin, &compared_options(job))
                        .ok()
                        .map(|(own, own_twin)| smooth_value(&own, &own_twin));
                    let own = render_case(compared_page(job), &job.options(), job.a2);
                    if let Ok(r) = own {
                        dump(
                            &out.0,
                            &format!("{}-{device}-{ppi}", name.replace(':', "_")),
                            &to_gsref(&r.plates),
                            &reference,
                        );
                    }
                    verdict.differs = Some(e);
                    return (None, verdict);
                }
            }
        }
        let gs_hash = plates_hash(&reference);
        let size = format!("{}x{}", reference.width, reference.height);
        let line = format!("{name}\t{device}\t{ppi}\t{sha}\t{size}\t{gs_hash}");
        if !regen {
            let other = &mut verdict.other;
            match file.get(&(name.clone(), device.to_string(), ppi)) {
                Some((s, _, h)) if *s == sha && *h == gs_hash => {}
                Some((s, _, _)) if *s != sha => other.push(format!("вход изменился; {HINT}")),
                Some(_) => other.push(format!("reference changed; {HINT}")),
                None => other.push(format!("no row in the file; {HINT}")),
            }
        }
        // A variant row (brief S1-50): the render with the kind in the set is compared with gs, and
        // the own one must differ.
        let kind = kind_of(job);
        let options = match kind {
            Some(row) => with_kind(&job.options(), row),
            None => job.options(),
        };
        if kind.is_some()
            && render_seen(&job.case.pdf, &job.options(), A2::Off).is_ok_and(|r| r.hash == gs_hash)
        {
            verdict
                .other
                .push("by the standard = gs, but the row is in KIND_ROWS".into());
        }
        match render_seen(&job.case.pdf, &options, job.a2) {
            Ok(r) => {
                verdict.own = Some(r.hash.clone());
                if r.hash != gs_hash {
                    // The raster of the difference: the same render again (principle 5).
                    let side = match render_at(&job.case.pdf, &options, A2::Off) {
                        Ok(r) => to_gsref(&r.plates),
                        Err(e) => {
                            verdict.other.push(format!("рендер: {e}"));
                            return (Some(line), verdict);
                        }
                    };
                    dump(
                        &out.0,
                        &format!("{}-{device}-{ppi}", name.replace(':', "_")),
                        &side,
                        &reference,
                    );
                    verdict.differs = Some(format!("own ≠ gs: {}", differ(&side, &reference)));
                }
            }
            Err(e) => verdict.other.push(format!("рендер: {e}")),
        }
        (Some(line), verdict)
    });
    let (lines, verdicts): (Vec<Option<String>>, Vec<Verdict>) = results.into_iter().unzip();
    let known = known();
    let whole = std::env::var_os("PDFE_SHADE_ONLY").is_none() && !sampled;
    let (errors, forgiven) = settle(&verdicts, known.as_ref(), whole);
    if regen {
        let mut text = String::from(
            "# Шейдинги S1-19 (бриф A3): имя\tустройство\tppi\tsha256 входа\tразмер\t\
             хеш пластин gs или ожидание. Пересчёт — только из эталонов gs.\n",
        );
        for line in lines.iter().flatten() {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("shading.tsv regenerated");
    }
    let total = jobs.len();
    if errors.is_empty() {
        eprintln!("shadings with gs: {total} of {total}, known differences {forgiven}");
        return;
    }
    let kept: PathBuf = out.keep();
    panic!(
        "shadings with gs: {} of {total} are wrong (rasters: {}):\n{}",
        errors.len(),
        kept.display(),
        errors.join("\n")
    );
}

/// The 'smooth colour' comparison (brief R12, A3): the side's twin = the gs twin ('matched'), the
/// side's mask M = the pixels where the gs twin differs from the page without shading, the own
/// render against gs with the mask: 'matched' or 'matched within tolerance'. The result is the
/// value of the file row and a summary (the largest |Δ| in M, the 'smooth colour' pixels).
fn smooth_against(
    job: &Job<'_>,
    twin: &[u8],
    reference: &gsref::Rendered,
    twin_ref: &gsref::Rendered,
    blank_ref: &gsref::Rendered,
) -> Result<(String, String), String> {
    let page = compared_page(job);
    let (own, own_twin) = own_smooth_on(job, page, twin, &compared_options(job))?;
    let side_twin = to_gsref(&own_twin.plates);
    let thresholds = gsref::Thresholds::default();
    let mut errors = Vec::new();
    let twin_result = gsref::compare(&side_twin, twin_ref, &thresholds);
    if twin_result.verdict() != gsref::Verdict::Match {
        errors.push(format!(
            "twin ≠ gs ({:?}): {}",
            twin_result.verdict(),
            differ(&side_twin, twin_ref)
        ));
    }
    let own_mask = smooth_of(&own).ok_or("нет маски стороны")?;
    let side = to_gsref(&own.plates);
    let (mask, check) = class_area(
        &job.case.pdf,
        own_mask,
        twin_ref,
        blank_ref,
        &side,
        reference,
    );
    if check.wrong > 0 {
        errors.push(format!(
            "mask M ≠ gs: {} px [{}]",
            check.wrong,
            check.first.join(" ")
        ));
    }
    let results = gsref::compare_smooth(&side, reference, Some(&mask), &thresholds);
    let v = results.verdict();
    if let Some(e) = forgiven_needs_match(&check, v) {
        errors.push(e);
    }
    if !matches!(v, gsref::Verdict::Match | gsref::Verdict::Tolerance) {
        let units: Vec<String> = results
            .units
            .iter()
            .filter(|u| u.diff > 0)
            .map(|u| {
                let s: Vec<String> = u
                    .smooth
                    .iter()
                    .map(|s| {
                        format!(
                            "{} M {} smooth {} above {} max {}×{} spots {}/{}",
                            s.source.code(),
                            s.mask,
                            s.smooth,
                            s.above,
                            s.max_delta,
                            s.at_max,
                            s.spots,
                            s.spot_max
                        )
                    })
                    .collect();
                format!(
                    "{} diff {} real {} real_maxd {} [{}]",
                    String::from_utf8_lossy(&u.name),
                    u.diff,
                    u.real,
                    u.real_maxd,
                    s.join("; ")
                )
            })
            .collect();
        errors.push(format!(
            "own ≠ gs ({v:?}): {}; {}",
            units.join(", "),
            differ(&side, reference)
        ));
    }
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    let stats: Vec<String> = results
        .units
        .iter()
        .map(|u| {
            let s: Vec<String> = u
                .smooth
                .iter()
                .map(|s| {
                    let hist: Vec<String> = s
                        .histogram
                        .iter()
                        .map(|(d, n)| format!("{d}={n}"))
                        .collect();
                    format!(
                        "{}:M={}:smooth={}:above={}:max={}x{}:hist={}",
                        s.source.code(),
                        s.mask,
                        s.smooth,
                        s.above,
                        s.max_delta,
                        s.at_max,
                        hist.join(",")
                    )
                })
                .collect();
            format!(
                "{}:diff={}:{}",
                String::from_utf8_lossy(&u.name),
                u.diff,
                s.join("|")
            )
        })
        .collect();
    let mut value = if std::ptr::eq(page, job.case.pdf.as_slice()) {
        smooth_value(&own, &own_twin)
    } else {
        // The file row: the own hash of the case page ([`compared_page`]).
        let (case, case_twin) = own_smooth_with(job, twin, &compared_options(job))?;
        smooth_value(&case, &case_twin)
    };
    if check.forgiven > 0 {
        value.push_str(&format!("{M_EQ}{}", check.forgiven));
    }
    Ok((
        value,
        format!("{v:?}\tM_eq={}\t{}", check.forgiven, stats.join(" ")),
    ))
}

/// Pixels with M ≠ M gs forgiven by the rule of item 1 (a) ([`mask_against`]) are admissible only
/// with the verdict 'matched' (decision of the coordinator on the diff review of part 3, item 3):
/// otherwise it is an error.
fn forgiven_needs_match(check: &MaskCheck, v: gsref::Verdict) -> Option<String> {
    (check.forgiven > 0 && v != gsref::Verdict::Match).then(|| {
        format!(
            "mask M: {} px forgiven at the verdict {v:?} (Match needed)",
            check.forgiven
        )
    })
}

/// The tail of the 'smooth colour' row value in `shading.tsv`: the number of forgiven mask pixels
/// ([`mask_against`]); it cannot be known without gs: `hashes` compares the value without the tail.
const M_EQ: &str = ":M_eq=";

/// The value of a `shading.tsv` row without the tail [`M_EQ`]: what `hashes` computes.
fn own_part(value: &str) -> &str {
    value.split(M_EQ).next().unwrap_or(value)
}

/// The result of comparing the side's mask M with M gs ([`mask_against`]).
struct MaskCheck {
    /// The number of pixels with M ≠ M gs where the own render of the case ≠ the gs render: an
    /// error.
    wrong: u64,
    /// The number of pixels with M ≠ M gs where the own render of the case equals the gs render
    /// byte for byte on all plates: not an error.
    forgiven: u64,
    /// The first erroneous pixels (for the message).
    first: Vec<String>,
}

/// The sample of the plate of the `n`-th occurrence of the name `name` in `r` at pixel `k`; no such
/// plate: 0.
fn plate_value(r: &gsref::Rendered, name: &[u8], n: usize, k: usize) -> u32 {
    r.plates
        .iter()
        .filter(|p| p.name == name)
        .nth(n)
        .map_or(0, |p| match &p.ink {
            gsref::Samples::U8(v) => v.get(k).copied().map_or(0, u32::from),
            gsref::Samples::U16(v) => v.get(k).copied().map_or(0, u32::from),
        })
}

/// The rasters `a` and `b` are equal byte for byte at pixel `k` on all plates of both (pairs by
/// name and occurrence number of the name; a plate that one of them lacks has the sample 0).
fn equal_at(a: &gsref::Rendered, b: &gsref::Rendered, k: usize) -> bool {
    let one_way = |x: &gsref::Rendered, y: &gsref::Rendered| {
        x.plates.iter().enumerate().all(|(i, p)| {
            let n = x.plates[..i].iter().filter(|q| q.name == p.name).count();
            plate_value(x, &p.name, n, k) == plate_value(y, &p.name, n, k)
        })
    };
    one_way(a, b) && one_way(b, a)
}

/// The side's mask M against M gs (brief R12; the coordinator's decision on `stop.md` 5ce74640,
/// item 1 (a)). M gs is the pixels where the gs twin `twin_ref` differs from the page without
/// shading `blank_ref` (any plate). A pixel with M ≠ M gs is an error if the own render of the case
/// `side` there is not equal byte for byte to the gs render `reference` on all plates; if equal, it
/// is not an error: in gs the division of a folded piece of a patch depends on the colour, and the
/// coverage of the coloured case there ≠ the coverage of the twin (`measurements.md`, 'A3 of part
/// 3').
fn mask_against(
    mask: &gsref::Smooth,
    twin_ref: &gsref::Rendered,
    blank_ref: &gsref::Rendered,
    side: &gsref::Rendered,
    reference: &gsref::Rendered,
) -> MaskCheck {
    let (w, h) = (twin_ref.width, twin_ref.height);
    let mut check = MaskCheck {
        wrong: 0,
        forgiven: 0,
        first: Vec::new(),
    };
    for y in 0..h {
        for x in 0..w {
            let k = (y * w + x) as usize;
            let gs_m = in_gs_m(twin_ref, blank_ref, k);
            let own_m = mask.get(x, y).is_some();
            if gs_m == own_m {
                continue;
            }
            if equal_at(side, reference, k) {
                check.forgiven += 1;
                continue;
            }
            check.wrong += 1;
            if check.first.len() < 4 {
                check.first.push(format!("({x},{y}) gs {gs_m}"));
            }
        }
    }
    check
}

/// Pixel `k` is in M gs: the gs twin `twin_ref` differs there from the page without shading
/// `blank_ref` on some plate.
fn in_gs_m(twin_ref: &gsref::Rendered, blank_ref: &gsref::Rendered, k: usize) -> bool {
    twin_ref
        .plates
        .iter()
        .any(|p| plate_value(twin_ref, &p.name, 0, k) != plate_value(blank_ref, &p.name, 0, k))
}

/// The case `pdf` draws its shading inside a soft mask: its page holds a soft mask dictionary
/// (`/Type /Mask`), which runs under the compositor, and the compositor keeps no 'smooth colour'
/// mask (`shading/fill.rs`). The answer is the source of the shading's pixels (types 6, 7: the
/// patches, else the shading, as the render's own mask). Decided by the case's setup, never by an
/// empty own M (coordinator's ruling on the S1-263 P3 stop, (A)).
fn soft_masked(pdf: &[u8]) -> Option<gsref::Source> {
    let has = |pattern: &[u8]| pdf.windows(pattern.len()).any(|w| w == pattern);
    has(b"/SMask << /Type /Mask").then(|| {
        if has(b"/ShadingType 6") || has(b"/ShadingType 7") {
            gsref::Source::Patch
        } else {
            gsref::Source::Shade
        }
    })
}

/// The area of the class for the case `pdf` and the check of its mask M. A case drawn inside a soft
/// mask ([`soft_masked`]) takes M gs as the area (the source of the shading) and checks no own M;
/// any other case takes its own M, checked against M gs by [`mask_against`].
fn class_area(
    pdf: &[u8],
    own: gsref::Smooth,
    twin_ref: &gsref::Rendered,
    blank_ref: &gsref::Rendered,
    side: &gsref::Rendered,
    reference: &gsref::Rendered,
) -> (gsref::Smooth, MaskCheck) {
    let Some(source) = soft_masked(pdf) else {
        let check = mask_against(&own, twin_ref, blank_ref, side, reference);
        return (own, check);
    };
    let (w, h) = (twin_ref.width, twin_ref.height);
    let mut area = gsref::Smooth::new(w, h);
    for y in 0..h {
        for x in 0..w {
            if in_gs_m(twin_ref, blank_ref, (y * w + x) as usize) {
                area.set(x, y, Some(source));
            }
        }
    }
    let check = MaskCheck {
        wrong: 0,
        forgiven: 0,
        first: Vec::new(),
    };
    (area, check)
}

/// The reference of a 'by the standard' case: inside `window`, the gs samples on an equivalent file
/// (the same pixel of the same coordinates), outside, gs on the case itself.
fn compose(
    case: &gsref::Rendered,
    equivalent: &gsref::Rendered,
    window: [u32; 4],
) -> Result<gsref::Rendered, String> {
    let [x0, y0, x1, y1] = window;
    // `WHOLE` is the whole page.
    let (x1, y1) = if window == cases::WHOLE {
        (case.width, case.height)
    } else {
        (x1, y1)
    };
    if x1 > case.width.min(equivalent.width) || y1 > case.height.min(equivalent.height) {
        return Err(format!(
            "window {window:?} is wider than the rasters {}x{} and {}x{}",
            case.width, case.height, equivalent.width, equivalent.height
        ));
    }
    let mut out = case.clone();
    for plane in &mut out.plates {
        let Some(other) = equivalent.plates.iter().find(|p| p.name == plane.name) else {
            return Err(format!(
                "the equivalent file has no plate {}",
                String::from_utf8_lossy(&plane.name)
            ));
        };
        for y in y0..y1 {
            for x in x0..x1 {
                let to = (y * case.width + x) as usize;
                let from = (y * equivalent.width + x) as usize;
                match (&mut plane.ink, &other.ink) {
                    (gsref::Samples::U8(a), gsref::Samples::U8(b)) => a[to] = b[from],
                    (gsref::Samples::U16(a), gsref::Samples::U16(b)) => a[to] = b[from],
                    _ => return Err("different depths of plates".into()),
                }
            }
        }
    }
    Ok(out)
}

/// Check of the build (R15): gs run by the command line of the description gives the `sha` of §17.
#[test]
fn built_as_described() {
    if !gs_ready("built_as_described") {
        return;
    }
    let cases = selected();
    let temp = Temp::new("shade-built");
    let mut errors = Vec::new();
    let mut checked = 0;
    for case in &cases {
        let Some((plate, sha)) = case.built else {
            continue;
        };
        let ppi = case.ppis[0];
        let dir = temp.0.join(&case.name);
        fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("in.pdf");
        fs::write(&pdf, &case.pdf).unwrap();
        let status = {
            let _gs = GS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            Command::new(common::GS)
                .args([
                    "-q",
                    "-dSAFER",
                    "-dBATCH",
                    "-dNOPAUSE",
                    "-sDEVICE=tiffsep",
                    "-dTIFFDateTime=false",
                    "-sCompression=none",
                ])
                .arg(format!("-r{ppi}"))
                .arg(format!("-sOutputFile={}", dir.join("out.tif").display()))
                .arg(&pdf)
                .output()
                .expect("gs")
        };
        let _ = status;
        let path = dir.join(format!("out({plate}).tif"));
        let got = match fs::read(&path) {
            Ok(bytes) => match gsref::read::tiff(&bytes, 1 << 28) {
                Ok(gray) => {
                    let ink: Vec<u8> = match gray.ink {
                        gsref::Samples::U8(v) => v,
                        gsref::Samples::U16(v) => v.iter().map(|x| (x >> 8) as u8).collect(),
                    };
                    gsref::hex(&gsref::sha256(&ink))[..12].to_string()
                }
                Err(e) => format!("чтение: {e:?}"),
            },
            Err(_) => "no plate".into(),
        };
        checked += 1;
        if got != sha {
            errors.push(format!("{}: gs {got}, §17 {sha}", case.name));
        }
    }
    assert!(
        errors.is_empty(),
        "construction: {} of {checked} are wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("construction: {checked} of {checked} = §17");
}

/// The shared render cache ([`render_seen`]) gives what a render without it gives (S1-81-P4,
/// addition 1, p. 3): all jobs up to 150 ppi of every 31st case — one input with different
/// options (device, resolution, draft), refusals among them; the second call takes the cache.
#[test]
fn seen_cache_equals_render() {
    let cases: Vec<Case> = all_cases().into_iter().step_by(31).collect();
    let mut checked = 0;
    for job in jobs(&cases).iter().filter(|job| job.ppi <= 150) {
        let options = job.options();
        let direct = render_at(&job.case.pdf, &options, A2::Off)
            .map(|r| Seen::of(&r))
            .map_err(|e| e.to_string());
        for _ in 0..2 {
            let cached = render_seen(&job.case.pdf, &options, A2::Off).map_err(|e| e.to_string());
            assert_eq!(cached, direct, "{:?}", job.key());
        }
        checked += 1;
    }
    eprintln!("render cache: {checked} jobs = render without it");
}

/// The mask rule ([`mask_against`]; the coordinator's decision on `stop.md` 5ce74640, item 1 (a)):
/// a pixel with M ≠ M gs (in either direction) is not an error only if the own render of the case
/// there equals the gs render byte for byte on all plates; otherwise it is an error.
#[test]
fn mask_rule_forgives_only_equal_pixels() {
    // A row of four pixels: 0 is in M of both, 1 only in M gs, 2 only in the side's M, 3 in
    // neither.
    let raster = |planes: &[(&str, [u8; 4])]| gsref::Rendered {
        width: 4,
        height: 1,
        bits: gsref::Bits::Eight,
        plates: planes
            .iter()
            .map(|(name, v)| gsref::Plane {
                name: name.as_bytes().to_vec(),
                ink: gsref::Samples::U8(v.to_vec()),
            })
            .collect(),
        rgb: None,
        composite: None,
    };
    let blank = raster(&[("Cyan", [0; 4]), ("Magenta", [0; 4])]);
    let twin = raster(&[("Cyan", [9, 9, 0, 0]), ("Magenta", [0; 4])]);
    let mut mask = gsref::Smooth::new(4, 1);
    mask.set(0, 0, Some(gsref::Source::Patch));
    mask.set(2, 0, Some(gsref::Source::Patch));
    let reference = raster(&[("Cyan", [10, 20, 30, 0]), ("Magenta", [1, 2, 3, 0])]);
    let run = |side: &gsref::Rendered| {
        let c = mask_against(&mask, &twin, &blank, side, &reference);
        (c.wrong, c.forgiven)
    };
    // The own render = gs byte for byte: both pixels with M ≠ M gs (1 and 2) are not an error.
    assert_eq!(run(&reference), (0, 2));
    // Not equal on one plate at pixel 1 (only in M gs): an error.
    let side = raster(&[("Cyan", [10, 20, 30, 0]), ("Magenta", [1, 7, 3, 0])]);
    assert_eq!(run(&side), (1, 1));
    // Not equal at pixel 2 (only in the side's M): an error.
    let side = raster(&[("Cyan", [10, 20, 31, 0]), ("Magenta", [1, 2, 3, 0])]);
    assert_eq!(run(&side), (1, 1));
    // The side lacks the plate, gs has it non-zero at pixel 1: not equal, an error.
    let side = raster(&[("Cyan", [10, 20, 30, 0])]);
    assert_eq!(run(&side), (2, 0));
    // A difference outside the pixels with M ≠ M gs (0 and 3) does not touch the mask.
    let side = raster(&[("Cyan", [11, 20, 30, 5]), ("Magenta", [1, 2, 3, 0])]);
    assert_eq!(run(&side), (0, 2));
}

/// The forgiven mask pixels are admissible only with 'matched' ([`forgiven_needs_match`]); `hashes`
/// does not see the tail [`M_EQ`] of the row value ([`own_part`]).
#[test]
fn forgiven_pixels_need_match() {
    let check = |forgiven| MaskCheck {
        wrong: 0,
        forgiven,
        first: Vec::new(),
    };
    assert!(forgiven_needs_match(&check(2), gsref::Verdict::Match).is_none());
    assert!(forgiven_needs_match(&check(2), gsref::Verdict::Tolerance).is_some());
    assert!(forgiven_needs_match(&check(0), gsref::Verdict::Tolerance).is_none());
    assert_eq!(own_part("smooth:a:b:c:M_eq=2"), "smooth:a:b:c");
    assert_eq!(own_part("smooth:a:b:c"), "smooth:a:b:c");
}

/// A case drawn inside a soft mask takes M gs as the class area whatever its own M ([`class_area`];
/// ruling (A) on the S1-263 P3 stop): a difference within the threshold there passes, one over it
/// fails; a case without a soft mask whose own M is empty fails by the mask.
#[test]
fn soft_mask_takes_gs_area() {
    let raster = |v: [u8; 4]| gsref::Rendered {
        width: 4,
        height: 1,
        bits: gsref::Bits::Eight,
        plates: vec![gsref::Plane {
            name: b"Black".to_vec(),
            ink: gsref::Samples::U8(v.to_vec()),
        }],
        rgb: None,
        composite: None,
    };
    // M gs: pixels 0 to 2 (the twin differs from the blank there).
    let (blank, twin) = (raster([0; 4]), raster([50, 50, 50, 0]));
    let reference = raster([100, 100, 100, 0]);
    let soft = b"/SMask << /Type /Mask /S /Luminosity /G 5 0 R >> /ShadingType 2".as_slice();
    let plain = b"/ShadingType 2".as_slice();
    let run = |pdf: &[u8], side: [u8; 4]| {
        let side = raster(side);
        let empty = gsref::Smooth::new(4, 1);
        let (area, check) = class_area(pdf, empty, &twin, &blank, &side, &reference);
        let t = gsref::Thresholds::default();
        let v = gsref::compare_smooth(&side, &reference, Some(&area), &t).verdict();
        (
            check.wrong,
            matches!(v, gsref::Verdict::Match | gsref::Verdict::Tolerance),
        )
    };
    // Every pixel of M gs at the threshold, then one level over it (a blob of three: no spot).
    let at = |d: u32| {
        let v = u8::try_from(100 + d).unwrap_or(u8::MAX);
        [v, v, v, 0]
    };
    let (within, over) = (at(gsref::SMOOTH_SHADE), at(gsref::SMOOTH_SHADE + 1));
    assert_eq!(run(soft, within), (0, true));
    assert_eq!(run(soft, over), (0, false));
    assert_eq!(run(plain, within).0, 3);
}

/// The rows of the list `list` that are not in `base` (with the same hash): the list only shrinks.
fn grown<'a>(list: &'a Known, base: &Known) -> Vec<(&'a Key, &'a String)> {
    list.iter()
        .filter(|(key, own)| base.get(*key) != Some(*own))
        .collect()
}

/// The rules of the list of known differences ([`settle`], [`known_switch`], [`grown`]) on jobs
/// without a render; the rows of `shading_known.tsv` are A3 jobs (the list is read even when it is
/// off), and the list only shrinks: each of its rows, with the same hash, is in `origin/main`, if
/// the file is already there.
#[test]
fn known_list_rules() {
    let key = |name: &str| (name.to_string(), "tiffsep".to_string(), 72);
    let verdict = |name: &str, differs: bool| Verdict {
        key: key(name),
        differs: differs.then(|| "own ≠ gs".to_string()),
        own: Some("h".to_string()),
        other: Vec::new(),
    };
    let verdicts = [
        verdict("известное", true),
        verdict("новое", true),
        verdict("сошлось", false),
        verdict("ровно", false),
        verdict("изменилось", true),
    ];
    let list: Known = [
        (key("известное"), "h".to_string()),
        (key("сошлось"), "h".to_string()),
        (key("лишняя"), "h".to_string()),
        (key("изменилось"), "g".to_string()),
    ]
    .into();
    let names = |errors: &[String]| -> Vec<String> {
        errors
            .iter()
            .map(|e| e.split(' ').next().unwrap().to_string())
            .collect()
    };
    // The list is off: an error for every difference.
    let (errors, forgiven) = settle(&verdicts, None, true);
    assert_eq!(
        (names(&errors), forgiven),
        (
            vec!["известное".into(), "новое".into(), "изменилось".into()],
            0
        )
    );
    // On: a known one with the same hash is forgiven; a new one, one that matched, and a known one
    // with another hash are errors, a row without a job is an error with the full set.
    let (errors, forgiven) = settle(&verdicts, Some(&list), true);
    assert_eq!(
        (names(&errors), forgiven),
        (
            vec![
                "новое".into(),
                "сошлось".into(),
                "изменилось".into(),
                "лишняя".into()
            ],
            1
        )
    );
    assert!(errors[2].contains("известное расхождение изменилось"));
    let (errors, _) = settle(&verdicts, Some(&list), false);
    assert_eq!(
        names(&errors),
        vec!["новое".to_string(), "сошлось".into(), "изменилось".into()]
    );
    // Another error of a job from the list is not forgiven and not counted as 'matched'.
    let mut broken = verdict("известное", true);
    broken.other.push("вход изменился".into());
    let (errors, forgiven) = settle(&[broken], Some(&list), false);
    assert_eq!((errors.len(), forgiven), (1, 1));
    assert!(errors[0].contains("вход изменился") && !errors[0].contains("сошлось"));
    // The switch: 1, 0, absent is the default; anything else is an error.
    assert_eq!(known_switch(Ok("1".into())), Ok(true));
    assert_eq!(known_switch(Ok("0".into())), Ok(false));
    assert_eq!(
        known_switch(Err(std::env::VarError::NotPresent)),
        Ok(KNOWN_DEFAULT)
    );
    for bad in ["", "yes", "true", " 1"] {
        assert!(
            known_switch(Ok(bad.into())).is_err(),
            "PDFE_SHADE_KNOWN={bad:?}"
        );
    }
    // 'Only shrinks': a removed row is fine; a new row or another hash is not.
    let base: Known = [(key("а"), "h".to_string()), (key("б"), "h".to_string())].into();
    let fewer: Known = [(key("а"), "h".to_string())].into();
    let rehashed: Known = [(key("а"), "g".to_string())].into();
    let more: Known = [(key("в"), "h".to_string())].into();
    assert!(grown(&fewer, &base).is_empty());
    assert_eq!(grown(&rehashed, &base).len(), 1);
    assert_eq!(grown(&more, &base).len(), 1);

    // The rows of the file are A3 jobs (a name with ':draft' is the 'draft').
    let file = read_known(&fs::read_to_string(KNOWN_FILE).unwrap());
    let cases = all_cases();
    let all: BTreeSet<Key> = jobs(&cases)
        .iter()
        .map(|job| {
            let (name, device, ppi) = job.key();
            (name, device.to_string(), ppi)
        })
        .collect();
    let stray: Vec<&Key> = file.keys().filter(|k| !all.contains(*k)).collect();
    assert!(
        stray.is_empty(),
        "rows of shading_known.tsv without a job: {stray:?}"
    );

    // The list only shrinks relative to `origin/main`.
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(env!("CARGO_MANIFEST_DIR"))
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
    };
    if git(&["rev-parse", "--verify", "-q", "origin/main^{commit}"]).is_none() {
        eprintln!("known_list_rules: no git or origin/main, 'only shrinks' not checked");
        return;
    }
    let Some(base) = git(&["show", "origin/main:./tests/shading_known.tsv"]) else {
        eprintln!("known_list_rules: the list is not yet in origin/main");
        return;
    };
    let base = read_known(&String::from_utf8(base.stdout).unwrap());
    let added = grown(&file, &base);
    assert!(
        added.is_empty(),
        "shading_known.tsv only shrinks: rows (or hashes) not in origin/main: {added:?}"
    );
}

/// T3, diff review of S1-73 P1 (finding 1): the `/SM` of a shading pattern without `/SM` in its
/// `/ExtGState` is taken from the start of the frame where the pattern is set as a colour (ISO
/// 32000-2 §8.7.4.1, Table 75; §11.6.7). Two paths to one answer: `/SM 0.5` in `gs` before the `Do`
/// of the form and `/SM 0.5` in the pattern's `/ExtGState` give the same plates; without `/SM` they
/// give different ones (the tolerance 0.5 changes the steps).
#[test]
fn shading_pattern_smoothness_from_frame_start() {
    let sh = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << \
              /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> \
              /Extend [true true] >>";
    let scene = |page: &str, ext: &str| {
        let mut pdf = Pdf::new("0 0 100 100", &format!("{page}/Fm Do"));
        pdf.resources = "/XObject << /Fm 5 0 R >> /ExtGState << /G << /SM 0.5 >> >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
             /Resources << /Pattern << /S 6 0 R >> >>",
            b"/Pattern cs /S scn 0 0 100 100 re f",
        ));
        pdf.objects
            .push(format!("<< /PatternType 2 /Shading {sh} {ext} >>").into_bytes());
        let bytes = pdf.bytes();
        let doc = open(&bytes);
        let page = doc.page(1).expect("page").expect("the page can be read");
        let rendered = render(&doc, &page, &Options::new(72)).expect("render");
        plates_hash(&to_gsref(&rendered.plates))
    };
    let start = scene("/G gs ", "");
    let own = scene("", "/ExtGState << /SM 0.5 >>");
    let none = scene("", "");
    assert_eq!(
        start, own,
        "/SM from the start of the frame = /SM of the pattern"
    );
    assert_ne!(start, none, "/SM 0.5 changes the plates");
}
