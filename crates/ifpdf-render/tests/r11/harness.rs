//! The shared stand `tests/layers.rs` and `tests/annots.rs`. A line of the `.tsv` file — case ×
//! mode × device at 72 ppi (or the case's ppi, [`Case::at_ppi`]): name, mode (`normal`, `draft`),
//! device, ppi, sha256 of the input, size, hash of the plate set (as `tests/color.rs`) or an
//! expectation (`not_ready`, `error:<code>`).
//!
//! - `hashes` — everywhere, without gs: the own render against the file.
//! - `with_gs` — on macOS: the gs reference (the `gsref` recipe with the profiles of `gsref.txt`,
//!   the cache of the main copy or `PDFE_GSREF_CACHE`) against the file and the own render; the
//!   complaint flag — as for the case. 'By the standard' — own ≠ gs, own = gs of the twin. 'As
//!   the twin' — gs on the input has no reference (a refusal line), own = gs of the twin.
//!   'Allowed' — own ≠ gs in some job of the case, the difference reported; own = gs of the twin
//!   if there is one.
//!   Outside macOS — skipped.
//! - Regeneration of the file — only from the gs references: `PDFE_RENDER_REGEN=1`.
//! - Preview composite: for `tiffsep` works where the plates matched gs, the `ifpdf-preview`
//!   composite (the module `composite.rs` as is) equals the `tiffsep` composite.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options, render};

/// Preview composite: the `ifpdf-preview` module as is.
#[path = "../../../ifpdf-preview/src/composite.rs"]
mod preview_composite;

/// Expectation of the normal mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Expect {
    /// 'Matched' with gs.
    Match,
    /// `NotReady`, in the list — the label of the task.
    NotReady(&'static str),
    /// By the standard, where gs contradicts it (R1, R2): its own hash and `pdf.by_standard`; gs on
    /// the input — differently, gs on the twin — as its own. The line — an item of the standard.
    StandardAs(&'static str),
    /// Allowed by the standard and drawn by it, where gs draws otherwise (the difference is
    /// written down, not followed): its own hash, neither `pdf.gs_*` nor `pdf.by_standard`.
    /// `with_gs` reports the difference from gs per plate and does not fail on it; the case is
    /// stale only when every job of it equals gs. With a twin ([`Case::allowed`]) gs on the twin
    /// equals its own ([`Case::twin_tiffsep_only`]: on `tiffsep`). The line — an item of the
    /// standard.
    Allowed(&'static str),
    /// By the standard with the record of this code in `GS_MODE_RECORDS`, where no twin is drawn
    /// alike by gs (as `Expect::StandardRec` of `tests/transparency.rs`): its own hash and the
    /// record; gs on the input — differently, the gs mode — as gs.
    StandardRec(&'static str),
    /// Outside the reference (gs fails): its own hash and `pdf.gs_limit`.
    Own,
    /// Read by the standard where gs draws the same picture but prints a refusal line, so `gsref`
    /// has no reference (a null `/Annots` or one referring to an undefined object, ISO 32000-2
    /// §7.3.7, §7.3.10): its own hash, neither `pdf.by_standard` nor `pdf.gs_limit`; gs on the
    /// input — `gs.error` with the case's complaint flag; gs on the twin (the entry removed) — as
    /// its own.
    AsTwin,
    /// A refusal of the model or the interpreter with a code.
    Error,
    /// Left out with its record where gs draws (a kind with no model, the masked object never
    /// drawn without its mask): its own hash and at least one record; `with_gs` reports the
    /// difference from gs per plate, and the line is stale when the own equals gs.
    ///
    LeftOut,
    /// '16-bit quantization': only for `psdcmyk16` ([`Case::on_psd`]). The file holds its own
    /// hash; with gs — |Δ| not above the tolerance per plate at every pixel (not by hash);
    /// byte-equal to gs — the line is stale.
    Quant16(u16),
}

/// Expectation of the 'draft'.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Draft {
    No,
    /// 'Matched' with gs.
    Match,
    /// By the standard in the 'draft', while the normal mode waits for a task (R2: annotations
    /// before part 2): like `Expect::StandardAs`, but in the 'draft'.
    StandardAs(&'static str),
}

pub struct Case {
    pub name: String,
    pub pdf: Vec<u8>,
    pub expect: Expect,
    pub draft: Draft,
    /// The `gsref` complaint flag of the reference: `tiffsep`, `psdcmyk16`.
    pub complaint: [bool; 2],
    pub twin: Option<Vec<u8>>,
    /// gs on the twin is checked on `psdcmyk16` too ([`Case::twin_tiffsep_only`]: on `tiffsep`
    /// only).
    pub twin_psd: bool,
    /// Warning codes that the own render must give (the normal mode or, if there is none, the
    /// 'draft').
    pub codes: Vec<&'static str>,
    /// `NotReady` has none of these flags in any task of the not-ready list.
    pub forbid: Vec<ifpdf_content::Feature>,
    /// Expectation of the normal mode for `psdcmyk16`, if it differs (the neighbour's not-ready
    /// only at 16 bits).
    pub psd: Option<Expect>,
    /// Printable annotations: `Options::annotations` and `-dShowAnnots` (`gsref` `annots`).
    pub annotations: ifpdf_model::AnnotationChoice,
    /// Resolution of the case's works: [`PPI`] or [`Case::at_ppi`].
    pub ppi: u32,
    /// A declared `pdf.by_standard` for 'matched' ([`Case::match_counted`]): a part of its text.
    pub counted: Option<&'static str>,
    /// A `psdcmyk16` job besides the `tiffsep` one (a suite may keep one per family).
    ///
    pub psd_job: bool,
}

pub fn case(name: impl Into<String>, pdf: Vec<u8>) -> Case {
    Case {
        name: name.into(),
        pdf,
        expect: Expect::Match,
        draft: Draft::No,
        complaint: [false; 2],
        twin: None,
        twin_psd: true,
        codes: Vec::new(),
        forbid: Vec::new(),
        psd: None,
        annotations: ifpdf_model::AnnotationChoice::Print,
        ppi: PPI,
        counted: None,
        psd_job: true,
    }
}

impl Case {
    pub fn expect(mut self, expect: Expect) -> Case {
        self.expect = expect;
        self
    }

    /// `NotReady` with a label and 'matched' in the 'draft'.
    pub fn draft(mut self, label: &'static str) -> Case {
        self.expect = Expect::NotReady(label);
        self.draft = Draft::Match;
        self
    }

    //
    //
    pub fn draft_too(mut self) -> Case {
        self.expect = Expect::Match;
        self.draft = Draft::Match;
        self
    }

    pub fn standard_as(mut self, clause: &'static str, twin: Vec<u8>) -> Case {
        self.expect = Expect::StandardAs(clause);
        self.twin = Some(twin);
        self
    }

    /// [`Expect::Allowed`] by `clause`, with the optional twin that gs draws as its own.
    pub fn allowed(mut self, clause: &'static str, twin: Option<Vec<u8>>) -> Case {
        self.expect = Expect::Allowed(clause);
        self.twin = twin;
        self
    }

    /// The twin of [`Expect::Allowed`] on `tiffsep` only: on `psdcmyk16` gs draws it otherwise,
    /// while the engine draws it as the input (a per-device expectation).
    pub fn twin_tiffsep_only(mut self) -> Case {
        self.twin_psd = false;
        self
    }

    /// `NotReady` with a label and 'by the standard' in the 'draft' with a twin.
    pub fn draft_standard(
        mut self,
        label: &'static str,
        clause: &'static str,
        twin: Vec<u8>,
    ) -> Case {
        self.expect = Expect::NotReady(label);
        self.draft = Draft::StandardAs(clause);
        self.twin = Some(twin);
        self
    }

    /// [`Expect::AsTwin`] with the twin.
    pub fn by_twin(mut self, twin: Vec<u8>) -> Case {
        self.expect = Expect::AsTwin;
        self.twin = Some(twin);
        self
    }

    pub fn complaint(mut self) -> Case {
        self.complaint = [true; 2];
        self
    }

    /// The `feature` flag is not in the not-ready list.
    pub fn forbid(mut self, feature: ifpdf_content::Feature) -> Case {
        self.forbid.push(feature);
        self
    }

    /// Expectation of the normal mode for `psdcmyk16`.
    pub fn on_psd(mut self, expect: Expect) -> Case {
        self.psd = Some(expect);
        self
    }

    pub fn warns(mut self, code: &'static str) -> Case {
        self.codes.push(code);
        self
    }

    /// Without annotations: `Options::annotations` = `None`, for gs `-dShowAnnots=false`.
    pub fn without_annotations(mut self) -> Case {
        self.annotations = ifpdf_model::AnnotationChoice::None;
        self
    }

    /// The case's works at `ppi` instead of [`PPI`] (rules that are not visible at 72 ppi).
    pub fn at_ppi(mut self, ppi: u32) -> Case {
        self.ppi = ppi;
        self
    }

    /// 'Matched' with gs with a declared `pdf.by_standard`: by the rule the standard and gs differ,
    /// but the pixels matched (like 'with a count). The own hash must equal gs; `pdf.by_standard`
    /// is exactly one and contains `fragment`. Anything else, extra or not issued — an error
    /// ([`standard_warnings`]).
    ///
    pub fn match_counted(mut self, fragment: &'static str) -> Case {
        self.expect = Expect::Match;
        self.counted = Some(fragment);
        self
    }
}

/// Lines 'matched' with an entry of the exact sub-count Ts1: the count by the rule, but the
/// pixels matched; the case name, the device, the reason.
///
const GRAY_SAME: &[(&str, &str, &str)] = &[];

//
//
//
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "dgc-page-g-dev",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY16,
    },
    KindRow {
        case: "dgc-page-g-dev@300",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY16,
    },
    KindRow {
        case: "dgc-group-g-form-own",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_GROUP,
    },
    KindRow {
        case: "dgc-group-g-form-own",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_GROUP,
    },
    KindRow {
        case: "dgc-group-g-form-own@300",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_GROUP,
    },
    KindRow {
        case: "dgc-group-g-form-own@300",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_GROUP,
    },
    KindRow {
        case: "dr-cal-rg",
        device: "tiffsep",
        ppi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-rg",
        device: "psdcmyk16",
        ppi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-image",
        device: "tiffsep",
        ppi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-image",
        device: "psdcmyk16",
        ppi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-indexed",
        device: "tiffsep",
        ppi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dr-cal-indexed",
        device: "psdcmyk16",
        ppi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dgc-page-g-cal",
        device: "tiffsep",
        ppi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dgc-page-g-cal",
        device: "psdcmyk16",
        ppi: 72,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dgc-page-g-cal@300",
        device: "tiffsep",
        ppi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "dgc-page-g-cal@300",
        device: "psdcmyk16",
        ppi: 300,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "АГ-group_only",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::PageCs,
        also: &[],
        why: PAGE_CS_WHY,
    },
    KindRow {
        case: "АГ-group_only",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::PageCs,
        also: &[],
        why: PAGE_CS_WHY,
    },
];

/// The page group `/CS /DeviceRGB` acts without transparency in the resources (ISO 32000-2
/// §11.4.7, Table 145): K of the view is composed in RGB and converted back; gs uses the
/// page group only with transparency in the resources.
const PAGE_CS_WHY: &str = "page group /CS /DeviceRGB without transparency in the resources: \
     by the standard the page is composed in RGB";

/// `/DefaultGray /DeviceGray` of the page: DeviceGray (ISO 32000-2 §8.6.5.6 — replacement by the
/// same space) — K = 1 − g (§10.3.2 → §10.4.2.3). Only Black at 16 bits differs, for the fill and
/// for an Indexed image with a DeviceGray base, entry 0x80: the exact K = 127/255 — 32639 (given by
/// gs and by the curve at R, 65535 − u), while u = ⌊f32(1 − g)·65535⌋ = 32638, and the path C of
/// the Indexed base gives 32637 — quantization, not another rule.
///
const GRAY16: &str = "Indexed with a DeviceGray base, entry 0x80: K = 1 − g without the curve (ISO 32000-2 §10.3.2 → §10.4.2.3), u = ⌊f32(1 − g)·65535⌋ = 32638, path C — K 32637; gs and the curve at R — 32639 (= 127/255): the unit is lost on ⌊f32⌋ before path C, at 16 bits";
/// The isolated group of a form `/CS /DeviceGray` (the form's own `/DefaultGray` does not change
/// the `/CS` of the group — this is how the engine draws before part 7).
///
const GRAY_GROUP: &str = "буфер изолированной группы формы /CS /DeviceGray — K = 1 − b, \
     C = M = Y = 0 (ISO 32000-2 §11.7.2; §10.3.2 → §10.4.2.3); gs — связь sGrey → выход";

/// A work line in [`KIND_ROWS`]: the normal mode only, checked against gs.
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    (!job.draft && job.by_gs())
        .then(|| kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.case.ppi))
        .flatten()
}

/// A render with the kind of the line in the set: the hash and the size.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<(String, String), String> {
    own_seen(
        &job.case.pdf,
        &with_kind(&job.options(), row),
        job.device == Device::Psd16,
    )
    .map(|(r, ..)| (r.hash, format!("{}x{}", r.width, r.height)))
    .map_err(|e| format!("render with the kind: {e}"))
}

/// The own render by the standard: the hash of the plates and the work of the render.
fn own_spent(job: &Job<'_>) -> Result<(String, ifpdf_render::Spent), String> {
    own_seen(&job.case.pdf, &job.options(), job.device == Device::Psd16)
        .map(|(r, ..)| (r.hash, r.spent))
        .map_err(|e| format!("рендер: {e}"))
}

/// Check of a variant line against the gs hash `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let (own, spent) = own_spent(job)?;
    kind_row_check(row, &own, &spent, &kind_hash(job, row)?.0, file)
}

/// Check of `pdf.by_standard` of a 'matched' line: without a declaration — none; with a declaration
/// ([`Case::match_counted`]) — exactly one, with a part of the text `fragment`.
pub fn standard_warnings(counted: Option<&str>, texts: &[String]) -> Result<(), String> {
    match (counted, texts) {
        (None, []) => Ok(()),
        // 'By the standard' — only where the picture differs from gs: a 'matched' one has no
        // `pdf.by_standard`.
        (None, _) => Err(format!(
            "pdf.by_standard on a row 'matched with gs': {texts:?}"
        )),
        (Some(fragment), [one]) if one.contains(fragment) => Ok(()),
        (Some(fragment), _) => Err(format!(
            "expected one pdf.by_standard with '{fragment}', got {texts:?}"
        )),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Device {
    Tiffsep,
    Psd16,
}

impl Device {
    pub const ALL: [Device; 2] = [Device::Tiffsep, Device::Psd16];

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

pub const PPI: u32 = 72;

struct Job<'a> {
    case: &'a Case,
    draft: bool,
    device: Device,
}

impl Job<'_> {
    fn key(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}",
            self.case.name,
            if self.draft { "draft" } else { "normal" },
            self.device.name(),
            self.case.ppi,
        )
    }

    fn options(&self) -> Options {
        let mut o = gs_options(self.case.ppi);
        o.bits = self.device.bits();
        o.draft = self.draft;
        o.profiles = Set::Gsref.render();
        o.annotations = self.case.annotations;
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), self.case.ppi);
        r.profiles = Some(Set::Gsref.recipe());
        if self.case.annotations == ifpdf_model::AnnotationChoice::None {
            r.annots = gsref::Annots::None;
        }
        r
    }

    fn by_gs(&self) -> bool {
        if self.draft {
            self.case.draft == Draft::Match
        } else {
            self.expect() == Expect::Match
        }
    }

    /// Expectation of the normal mode of this work.
    fn expect(&self) -> Expect {
        match (self.device, self.case.psd) {
            (Device::Psd16, Some(expect)) => expect,
            _ => self.case.expect,
        }
    }

    /// The item of the standard, if this work is 'by the standard'.
    fn standard(&self) -> Option<&'static str> {
        match (self.draft, self.expect(), self.case.draft) {
            (false, Expect::StandardAs(clause), _) | (true, _, Draft::StandardAs(clause)) => {
                Some(clause)
            }
            _ => None,
        }
    }

    /// Whether to check the mandatory codes in this work: in the normal mode, if it draws,
    /// otherwise in the 'draft'.
    fn checks_codes(&self) -> bool {
        let normal_draws = !matches!(self.expect(), Expect::NotReady(_) | Expect::Error);
        if self.draft {
            !normal_draws
        } else {
            normal_draws
        }
    }
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        for device in Device::ALL {
            if device == Device::Psd16 && !case.psd_job {
                continue;
            }
            jobs.push(Job {
                case,
                draft: false,
                device,
            });
            if case.draft != Draft::No {
                jobs.push(Job {
                    case,
                    draft: true,
                    device,
                });
            }
        }
    }
    jobs
}

/// The own render: the `gsref` raster (for `psdcmyk16` — with free slots) and the warning codes.
pub fn ours(
    pdf: &[u8],
    options: &Options,
    psd: bool,
) -> Result<(gsref::Rendered, Vec<&'static str>), Error> {
    ours_standard(pdf, options, psd).map(|(rendered, codes, _)| (rendered, codes))
}

/// The own render: the plates, the warning codes and the texts of `pdf.by_standard`.
type Own = (gsref::Rendered, Vec<&'static str>, Vec<String>);

/// The raster of the own render as the checks take it: plate hash, size, plate names, the
/// render's counts and, for `tiffsep`, the preview composite (size, `sha256` of its CMYK
/// bytes) that `composite_differs` compares.
#[derive(Clone)]
struct Hashed {
    hash: String,
    width: u32,
    height: u32,
    names: Vec<Vec<u8>>,
    spent: ifpdf_render::Spent,
    composite: Option<(String, [u8; 32])>,
    /// The records of the render ([`Expect::LeftOut`]).
    left_out: usize,
}

/// The own render reduced: [`Hashed`], warning codes, texts of `pdf.by_standard`.
type OwnSeen = (Hashed, Vec<&'static str>, Vec<String>);

fn reduced(pdf: &[u8], options: &Options, psd: bool) -> Result<OwnSeen, Error> {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .map_err(Error::Pdf)?;
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let standard = r
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.by_standard")
            .map(|w| w.text.clone())
            .collect();
        let raster = if psd {
            to_gsref_psd(&r.plates)
        } else {
            to_gsref(&r.plates)
        };
        let composite = (!psd).then(|| {
            let plates = &r.plates;
            let own = preview_composite::compose(plates, 1, plates.width, plates.height, false);
            (
                format!("{}x{}", own.width, own.height),
                gsref::sha256(&own.cmyk),
            )
        });
        let hashed = Hashed {
            hash: plates_hash(&raster),
            width: raster.width,
            height: raster.height,
            names: raster.plates.iter().map(|p| p.name.clone()).collect(),
            spent: r.spent,
            composite,
            left_out: r.omitted.list.len(),
        };
        (hashed, codes, standard)
    })
}

/// [`reduced`], once per process for an input, options and depth (`hashes` and
/// `with_gs` take one render).
fn own_seen(pdf: &[u8], options: &Options, psd: bool) -> Result<OwnSeen, Error> {
    if psd {
        crate::common::shared::memo(pdf, options, |pdf, options| reduced(pdf, options, true))
    } else {
        crate::common::shared::memo(pdf, options, |pdf, options| reduced(pdf, options, false))
    }
}

/// Plate names of the own render, for [`in_order_of`]; none on a refusal.
fn own_names(pdf: &[u8], options: &Options, psd: bool) -> Vec<Vec<u8>> {
    own_seen(pdf, options, psd)
        .map(|(r, ..)| r.names)
        .unwrap_or_default()
}

fn ours_standard(pdf: &[u8], options: &Options, psd: bool) -> Result<Own, Error> {
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .map_err(Error::Pdf)?;
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let standard = r
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.by_standard")
            .map(|w| w.text.clone())
            .collect();
        let rendered = if psd {
            to_gsref_psd(&r.plates)
        } else {
            to_gsref(&r.plates)
        };
        (rendered, codes, standard)
    })
}

/// The text of the record `code` ([`Expect::StandardRec`]).
fn record_of(code: &str) -> &'static str {
    (ifpdf_render::GS_MODE_RECORDS.iter())
        .find(|record| record.code == code)
        .unwrap_or_else(|| panic!("no record {code}"))
        .text
}

fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let options = job.options();
    let result = own_seen(&job.case.pdf, &options, job.device == Device::Psd16);
    if let Ok((_, codes, _)) = &result
        && job.checks_codes()
    {
        for code in &job.case.codes {
            if !codes.contains(code) {
                return Err(format!("no warning {code}: {codes:?}"));
            }
        }
    }
    match (job.draft, job.expect(), result) {
        (false, Expect::Error, Err(Error::Pdf(error))) => {
            Ok((format!("error:{}", error.kind.code()), "-".into()))
        }
        (false, Expect::Error, other) => Err(format!(
            "expected a model error, got {:?}",
            other.map(|_| "Ok")
        )),
        (false, Expect::NotReady(label), Err(Error::NotReady(missing))) => {
            let forbidden = missing
                .iter()
                .any(|m| m.features.iter().any(|f| job.case.forbid.contains(f)));
            if forbidden {
                Err(format!(
                    "in the not-ready one the flags {:?}: {missing:?}",
                    job.case.forbid
                ))
            } else if missing.iter().any(|m| m.task == label) {
                Ok(("not_ready".into(), "-".into()))
            } else {
                Err(format!("ждали NotReady «{label}», вышло {missing:?}"))
            }
        }
        (false, Expect::NotReady(label), other) => Err(format!(
            "ждали NotReady «{label}», вышло {:?}",
            other.map(|_| "Ok")
        )),
        (false, Expect::AsTwin, Ok((r, codes, _))) => {
            if codes.contains(&"pdf.by_standard") || codes.contains(&"pdf.gs_limit") {
                Err(format!(
                    "as the twin with pdf.by_standard or pdf.gs_limit: {codes:?}"
                ))
            } else {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            }
        }
        (false, Expect::Own, Ok((r, codes, _))) => {
            if codes.contains(&"pdf.gs_limit") {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!(
                    "outside the reference without pdf.gs_limit: {codes:?}"
                ))
            }
        }
        (false, Expect::StandardAs(_), Ok((r, codes, _)))
        | (true, Expect::NotReady(_), Ok((r, codes, _)))
            if job.standard().is_some() =>
        {
            if codes.contains(&"pdf.by_standard") {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!(
                    "by the standard without pdf.by_standard: {codes:?}"
                ))
            }
        }
        (false, Expect::StandardRec(code), Ok((r, _, texts))) => {
            if texts.iter().any(|t| t == record_of(code)) {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!(
                    "by the standard without the record {code}: {texts:?}"
                ))
            }
        }
        // `pdf.by_standard` of a 'matched' one — only the declared one (`standard_warnings`); the
        // hash against gs and the file is checked by `with_gs` and `hashes`.
        (false, Expect::Match | Expect::Quant16(_), Ok((r, _, texts))) => {
            // Entries of kind Ts1: 'of the first event' on a 'matched' line is legitimate; of the
            // exact sub-count — only for the lines of [`GRAY_SAME`].
            //
            let same = GRAY_SAME
                .iter()
                .any(|(name, device, _)| job.case.name == *name && job.device.name() == *device);
            let texts: Vec<String> = texts
                .into_iter()
                .filter(|t| {
                    !t.starts_with(ifpdf_render::GRAY_FIRST_BY_STANDARD)
                        && !(same
                            && [
                                ifpdf_render::GRAY_BY_STANDARD,
                                ifpdf_render::GRAY_PROFILE_BY_STANDARD,
                            ]
                            .iter()
                            .any(|text| t.starts_with(text)))
                })
                .collect();
            standard_warnings(job.case.counted, &texts)?;
            Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
        }
        // `Allowed`: no note speaks of gs or sets the standard against it.
        (false, Expect::Allowed(_), Ok((r, codes, _))) => {
            let gs: Vec<&str> = codes
                .into_iter()
                .filter(|c| c.starts_with("pdf.gs_") || *c == "pdf.by_standard")
                .collect();
            if gs.is_empty() {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!("allowed with {gs:?}"))
            }
        }
        (false, Expect::LeftOut, Ok((r, ..))) if r.left_out == 0 => {
            Err("left out, but no record".into())
        }
        (_, _, Ok((r, ..))) => Ok((r.hash.clone(), format!("{}x{}", r.width, r.height))),
        (_, _, Err(e)) => Err(format!("рендер: {e}")),
    }
}

/// The order of the spot colourants of the `psdcmyk16` reference — as in the own render (see
/// `tests/color.rs`).
fn in_order_of(reference: &gsref::Rendered, own: &[Vec<u8>]) -> gsref::Rendered {
    let names: Vec<&[u8]> = own
        .iter()
        .map(Vec::as_slice)
        .filter(|n| !n.is_empty())
        .collect();
    let rank = |plane: &gsref::Plane| {
        if plane.name.is_empty() {
            return usize::MAX;
        }
        names
            .iter()
            .position(|n| *n == plane.name.as_slice())
            .unwrap_or(usize::MAX - 1)
    };
    let mut ordered = reference.clone();
    ordered.plates.sort_by_key(rank);
    ordered
}

fn read_file(path: &str) -> BTreeMap<String, (String, String, String)> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, mode, device, ppi, sha, size, value] = cols[..] else {
            panic!("row {path}: {line}")
        };
        rows.insert(
            format!("{name}\t{mode}\t{device}\t{ppi}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

/// gs — one process at a time (load decision 2026-11-29).
static GS: Mutex<()> = Mutex::new(());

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

/// No repeated case names.
pub fn unique(cases: &[Case]) {
    let mut seen = std::collections::BTreeSet::new();
    for case in cases {
        assert!(seen.insert(&case.name), "repeat of the name {}", case.name);
    }
}

/// The own render against the file (without gs).
pub fn hashes(cases: &[Case], path: &str, title: &str, hint: &str) {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("{title}: skipped — the file is being regenerated");
        return;
    }
    unique(cases);
    let suite = format!("{title} hashes");
    let (jobs, _) = crate::common::shared::sample(&suite, jobs(cases), false);
    let file = read_file(path);
    let errors: Vec<String> = parallel(&jobs, |job| {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let Some((file_sha, size, value)) = file.get(&key) else {
            return Some(format!("{key}: no row in the file; {hint}"));
        };
        if *file_sha != sha {
            return Some(format!("{key}: вход изменился; {hint}"));
        }
        if let Some(row) = kind_of(job) {
            return kind_result(job, row, value)
                .err()
                .map(|e| format!("{key}: {e}"));
        }
        match own_result(job) {
            Ok((hash, own_size)) if hash == *value && (own_size == "-" || own_size == *size) => {
                None
            }
            Ok((hash, own_size)) => Some(format!(
                "{key}: свой {hash} {own_size}, файл {value} {size}"
            )),
            Err(e) => Some(format!("{key}: {e}")),
        }
    })
    .into_iter()
    .flatten()
    .collect();
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "{title}: {} of {total} wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("{title}: {total} of {total} by the file");
}

/// The gs reference against the file and the own render; regeneration of the file with
/// `PDFE_RENDER_REGEN=1`.
pub fn with_gs(cases: &[Case], path: &str, title: &str, hint: &str) {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready(title) {
        assert!(!regen, "regeneration of the file — only with gs on macOS");
        return;
    }
    unique(cases);
    let suite = format!("{title} with_gs");
    // The `Allowed` jobs of each case before sampling: such a case is stale only when all of them
    // ran and every one equals gs (as `group_color.rs`).
    let mut allowed_jobs: BTreeMap<&str, usize> = BTreeMap::new();
    for job in jobs(cases) {
        if !job.draft && matches!(job.expect(), Expect::Allowed(_)) {
            *allowed_jobs.entry(job.case.name.as_str()).or_default() += 1;
        }
    }
    let (jobs, _) = crate::common::shared::sample(&suite, jobs(cases), false);
    let cache = cache();
    let inputs = Temp::new("r11-inputs");
    let file = read_file(path);
    let thresholds = gsref::Thresholds::default();
    let reference_of = |job: &Job<'_>, name: &str, pdf: &[u8]| {
        let input = input(&inputs.0, name, pdf);
        // For `tiffsep` — also the composite `p1.tif` (A4).
        crate::common::shared::reference_full(&cache, &input, &job.recipe(), &GS)
    };
    // gs on the twin: the hash of its plates (for `psdcmyk16` — in the order of the own ones).
    let twin_reference = |job: &Job<'_>, twin: &[u8]| -> Result<gsref::Rendered, String> {
        let psd = job.device == Device::Psd16;
        let (reference, _) = reference_of(job, &format!("{}-двойник", job.case.name), twin)
            .map_err(|e| format!("нет эталона gs двойника: {e:?}"))?;
        Ok(if psd {
            in_order_of(&reference, &own_names(&job.case.pdf, &job.options(), psd))
        } else {
            reference
        })
    };
    let twin_hash = |job: &Job<'_>, twin: &[u8]| -> Result<String, String> {
        twin_reference(job, twin).map(|reference| plates_hash(&reference))
    };
    let composites = AtomicUsize::new(0);
    let results = parallel(&jobs, |job| -> (String, Option<String>, Option<bool>) {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        // A variant line: the render with the kind in the set is checked against gs.
        let kind = kind_of(job);
        let own = match kind {
            Some(row) => kind_hash(job, row),
            None => own_result(job),
        };
        let options = match kind {
            Some(row) => with_kind(&job.options(), row),
            None => job.options(),
        };
        let psd = job.device == Device::Psd16;
        let mut errors = Vec::new();
        // `Allowed`: whether this job equals gs; the difference reported, not followed (R5).
        let mut allowed_same = None;
        let gs = if matches!(job.expect(), Expect::Own | Expect::Error) {
            None
        } else if job.expect() == Expect::AsTwin {
            // No reference on the input: a gs refusal line; a reference — the row is stale.
            match reference_of(job, &job.case.name, &job.case.pdf) {
                Err(gsref::RefError::NoReference {
                    code: "gs.error",
                    complaint,
                }) => {
                    let want = job.case.complaint[usize::from(psd)];
                    if complaint != want {
                        errors.push(format!("флаг жалобы gs {complaint}, ждали {want}"));
                    }
                }
                Ok(_) => {
                    errors.push("as the twin, but gs gives a reference: the row is stale".into())
                }
                Err(e) => errors.push(format!("as the twin, gs on the input: {e:?}")),
            }
            None
        } else {
            match reference_of(job, &job.case.name, &job.case.pdf) {
                Ok((reference, complaint)) => {
                    let want = job.case.complaint[usize::from(psd)];
                    if complaint != want {
                        errors.push(format!("флаг жалобы gs {complaint}, ждали {want}"));
                    }
                    let reference = if psd {
                        in_order_of(&reference, &own_names(&job.case.pdf, &job.options(), psd))
                    } else {
                        reference
                    };
                    let hash = plates_hash(&reference);
                    Some((reference, hash))
                }
                Err(e) => {
                    errors.push(format!("нет эталона gs: {e:?}"));
                    None
                }
            }
        };
        if let (Some(clause), Some((_, hash)), Ok((own_hash, _))) = (job.standard(), &gs, &own) {
            if own_hash == hash {
                errors.push(format!(
                    "по стандарту ({clause}), а свой совпал с gs: строка устарела"
                ));
            }
            match &job.case.twin {
                Some(twin) => match twin_hash(job, twin) {
                    Ok(twin_hash) if *own_hash != twin_hash => errors.push(format!(
                        "по стандарту ({clause}): свой {own_hash} ≠ gs двойника {twin_hash}"
                    )),
                    Ok(_) => {}
                    Err(e) => errors.push(e),
                },
                None => errors.push(format!("по стандарту ({clause}) без двойника")),
            }
        }
        if let (false, Expect::StandardRec(code), Some((reference, hash)), Ok((own_hash, _))) =
            (job.draft, job.expect(), &gs, &own)
        {
            if own_hash == hash {
                errors.push(format!(
                    "by the standard ({code}), but the own matched gs: the line is stale"
                ));
            }
            let mut gs_mode = job.options();
            crate::common::gs_rules(&mut gs_mode, true);
            match ours(&job.case.pdf, &gs_mode, psd) {
                Ok((side, _)) if plates_hash(&side) == *hash => {}
                Ok((side, _)) => errors.push(format!(
                    "the gs mode ≠ gs: {}",
                    per_plate(&side, reference, &thresholds)
                )),
                Err(e) => errors.push(format!("the gs mode: {e}")),
            }
        }
        if let (false, Expect::AsTwin, Ok((own_hash, _))) = (job.draft, job.expect(), &own) {
            match job.case.twin.as_deref().map(|twin| twin_hash(job, twin)) {
                Some(Ok(twin_hash)) if *own_hash != twin_hash => errors.push(format!(
                    "as the twin: own {own_hash} ≠ gs of the twin {twin_hash}"
                )),
                Some(Ok(_)) => {}
                Some(Err(e)) => errors.push(e),
                None => errors.push("as the twin without a twin".into()),
            }
        }
        if let (false, Expect::Allowed(clause), Some((reference, hash)), Ok((own_hash, _))) =
            (job.draft, job.expect(), &gs, &own)
        {
            allowed_same = Some(own_hash == hash);
            // One render for the report and the difference from the twin: the shared render of
            // `own_seen` keeps only its hash.
            let rendered = std::cell::OnceCell::new();
            let side = || {
                rendered.get_or_init(|| {
                    ours(&job.case.pdf, &options, psd)
                        .map(|(side, _)| side)
                        .map_err(|e| format!("рендер: {e}"))
                })
            };
            if own_hash != hash {
                // The difference is written down, not followed.
                match side() {
                    Ok(side) => eprintln!(
                        "{key}: allowed ({clause}), own ≠ gs: {}",
                        per_plate(side, reference, &thresholds)
                    ),
                    Err(e) => errors.push(e.clone()),
                }
            }
            match job
                .case
                .twin
                .as_deref()
                .filter(|_| !psd || job.case.twin_psd)
                .map(|twin| twin_reference(job, twin))
            {
                Some(Ok(theirs)) if *own_hash != plates_hash(&theirs) => {
                    let diff = side()
                        .as_ref()
                        .map_or(String::new(), |side| per_plate(side, &theirs, &thresholds));
                    errors.push(format!("allowed ({clause}): own ≠ gs of the twin: {diff}"));
                }
                Some(Ok(_)) | None => {}
                Some(Err(e)) => errors.push(e),
            }
        }
        if let (false, Expect::LeftOut, Some((reference, hash)), Ok((own_hash, _))) =
            (job.draft, job.expect(), &gs, &own)
        {
            if own_hash == hash {
                errors.push("left out, but the own matched gs: the line is stale".into());
            } else if let Ok((side, _)) = ours(&job.case.pdf, &options, psd) {
                eprintln!(
                    "{key}: left out, own ≠ gs: {}",
                    per_plate(&side, reference, &thresholds)
                );
            }
        }
        if let (false, Expect::Quant16(tolerance), Some((reference, hash)), Ok((own_hash, _))) =
            (job.draft, job.expect(), &gs, &own)
        {
            if own_hash == hash {
                errors
                    .push("16-bit quantization, but the own matched gs: the line is stale".into());
            } else {
                match ours(&job.case.pdf, &job.options(), psd) {
                    Ok((side, _)) => {
                        if let Some(e) = beyond(&side, reference, tolerance) {
                            errors.push(e);
                        }
                    }
                    Err(e) => errors.push(format!("рендер: {e}")),
                }
            }
        }
        // A variant line: the own one by the standard must differ from gs.
        if kind.is_some()
            && let Some((_, hash)) = &gs
            && own_spent(job).is_ok_and(|(own, _)| own == *hash)
        {
            errors.push("by the standard = gs, but the row is in KIND_ROWS".into());
        }
        let line_value = if job.by_gs() {
            match &gs {
                Some((reference, hash)) => {
                    let size = format!("{}x{}", reference.width, reference.height);
                    match &own {
                        Ok((own_hash, _)) if own_hash == hash => {
                            // The composite of the shared own render first; the render
                            // again only to count a difference.
                            let same = job.device == Device::Tiffsep
                                && own_seen(&job.case.pdf, &options, false).is_ok_and(|(r, ..)| {
                                    reference.composite.as_ref().is_some_and(|theirs| {
                                        r.composite
                                            == Some((
                                                format!("{}x{}", theirs.width, theirs.height),
                                                gsref::sha256(&theirs.cmyk),
                                            ))
                                    })
                                });
                            if job.device == Device::Tiffsep && same {
                                composites.fetch_add(1, Ordering::Relaxed);
                            } else if job.device == Device::Tiffsep {
                                match composite_differs(job, &options, reference) {
                                    None => {
                                        composites.fetch_add(1, Ordering::Relaxed);
                                    }
                                    Some(e) => errors.push(e),
                                }
                            }
                        }
                        Ok(_) => {
                            let side = ours(&job.case.pdf, &options, psd).ok();
                            let diff = side.map_or(String::new(), |(side, _)| {
                                per_plate(&side, reference, &thresholds)
                            });
                            errors.push(format!("own ≠ gs: {diff}"));
                        }
                        Err(e) => errors.push(e.clone()),
                    }
                    Some((hash.clone(), size))
                }
                None => None,
            }
        } else {
            match &own {
                Ok(value) => Some(value.clone()),
                Err(e) => {
                    errors.push(e.clone());
                    None
                }
            }
        };
        let line = match &line_value {
            Some((value, size)) => format!("{key}\t{sha}\t{size}\t{value}"),
            None => format!("{key}\t{sha}\t-\tошибка"),
        };
        if !regen {
            match (file.get(&key), &line_value) {
                (Some((file_sha, _, _)), _) if *file_sha != sha => {
                    errors.push(format!("вход изменился; {hint}"))
                }
                (Some((_, _, value)), Some((want, _))) if value != want => {
                    errors.push(format!("файл {value} ≠ {want}; {hint}"))
                }
                (None, _) => errors.push(format!("no row in the file; {hint}")),
                _ => {}
            }
        }
        let error = (!errors.is_empty()).then(|| format!("{key}: {}", errors.join("; ")));
        (line, error, allowed_same)
    });
    if regen {
        let mut text = format!(
            "# {title}: name\tmode\tdevice\tppi\tsha256 of the input\tsize\thash of the \
             plates or the expectation. Recomputed only from the gs references.\n"
        );
        for (line, ..) in &results {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(path, text).unwrap();
        eprintln!("{path} regenerated");
    }
    // `Allowed`: the case is stale when every one of its jobs ran and equals gs.
    let mut same: BTreeMap<&str, (usize, bool)> = BTreeMap::new();
    for (job, (.., allowed)) in jobs.iter().zip(&results) {
        if let Some(equal) = allowed {
            let entry = same.entry(job.case.name.as_str()).or_insert((0, true));
            entry.0 += 1;
            entry.1 &= *equal;
        }
    }
    let mut errors: Vec<String> = results.into_iter().filter_map(|(_, e, _)| e).collect();
    for (name, (ran, equal)) in same {
        if equal && allowed_jobs.get(name) == Some(&ran) {
            errors.push(format!(
                "{name}: allowed, but every job equals gs: the case is stale"
            ));
        }
    }
    let total = jobs.len();
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    assert!(
        errors.is_empty(),
        "{title} with gs{kept}: {} of {total} wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!(
        "{title} with gs: {total} of {total}; the preview composite = tiffsep: {}",
        composites.into_inner()
    );
}

/// The own raster against the reference by `gsref::compare`: the verdict, the plane counts and the
/// differing samples (`diff`, `real`) of each plate.
pub fn per_plate(
    side: &gsref::Rendered,
    reference: &gsref::Rendered,
    thresholds: &gsref::Thresholds,
) -> String {
    let results = gsref::compare(side, reference, thresholds);
    let units: Vec<String> = results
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
    format!(
        "{:?}; planes {} / {}; {}",
        results.verdict(),
        side.plates.len(),
        reference.plates.len(),
        units.join(", ")
    )
}

/// The own raster against the reference with a tolerance of `tolerance` samples per plate at every
/// pixel: `None` — within tolerance (the same plates, the same size).
pub fn beyond(
    own: &gsref::Rendered,
    reference: &gsref::Rendered,
    tolerance: u16,
) -> Option<String> {
    if (own.width, own.height) != (reference.width, reference.height) {
        return Some(format!(
            "размер {}x{} ≠ gs {}x{}",
            own.width, own.height, reference.width, reference.height
        ));
    }
    let names = |r: &gsref::Rendered| {
        let mut n: Vec<Vec<u8>> = r.plates.iter().map(|p| p.name.clone()).collect();
        n.sort();
        n
    };
    if names(own) != names(reference) {
        return Some("the plates are not those of gs".into());
    }
    let samples = |p: &gsref::Plane| -> Vec<u32> {
        match &p.ink {
            gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
        }
    };
    let mut worst = Vec::new();
    for theirs in &reference.plates {
        let Some(mine) = own.plates.iter().find(|p| p.name == theirs.name) else {
            return Some("the plates are not those of gs".into());
        };
        let (a, b) = (samples(mine), samples(theirs));
        if a.len() != b.len() {
            return Some(format!(
                "{}: samples {} ≠ {}",
                String::from_utf8_lossy(&theirs.name),
                a.len(),
                b.len()
            ));
        }
        let max = a
            .iter()
            .zip(&b)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        if max > u32::from(tolerance) {
            worst.push(format!(
                "{} |Δ| {max}",
                String::from_utf8_lossy(&theirs.name)
            ));
        }
    }
    (!worst.is_empty()).then(|| {
        format!(
            "16-bit quantization: |Δ| > {tolerance}: {}",
            worst.join(", ")
        )
    })
}

/// The preview composite against the `tiffsep` composite (A4): `None` — byte-equal.
fn composite_differs(
    job: &Job<'_>,
    options: &Options,
    reference: &gsref::Rendered,
) -> Option<String> {
    let Some(theirs) = &reference.composite else {
        return Some("the tiffsep reference has no composite".into());
    };
    // Failing to open a file or a page is a divergence, not 'the composite is equal'.
    //
    let doc = match ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(job.case.pdf.clone()),
        &ifpdf_model::Limits::default(),
    ) {
        Ok(doc) => doc,
        Err(e) => return Some(format!("composite: the file did not open: {e}")),
    };
    let page = match doc.page(1) {
        Some(Ok(page)) => page,
        Some(Err(e)) => return Some(format!("composite: page 1 did not open: {e}")),
        None => return Some("composite: no page 1".into()),
    };
    let rendered = match render(&doc, &page, options) {
        Ok(r) => r,
        Err(e) => return Some(format!("composite: render {e}")),
    };
    let plates = &rendered.plates;
    let own = preview_composite::compose(plates, 1, plates.width, plates.height, false);
    if (own.width, own.height) != (theirs.width, theirs.height) {
        return Some(format!(
            "композит {}x{} ≠ tiffsep {}x{}",
            own.width, own.height, theirs.width, theirs.height
        ));
    }
    let diff = own
        .cmyk
        .as_chunks::<4>()
        .0
        .iter()
        .zip(theirs.cmyk.as_chunks::<4>().0)
        .filter(|(a, b)| a != b)
        .count();
    (diff > 0).then(|| {
        format!(
            "the preview composite ≠ tiffsep in {diff} pixels; warnings {:?}",
            own.warnings.iter().map(|w| w.code).collect::<Vec<_>>()
        )
    })
}

/// The own render of a page with the warning codes (for rollbacks and spot checks).
pub fn render_codes(pdf: &[u8], draft: bool) -> Result<(String, Vec<&'static str>), Error> {
    let mut o = gs_options(PPI);
    o.draft = draft;
    o.profiles = Set::Gsref.render();
    ours(pdf, &o, false).map(|(r, codes)| (plates_hash(&r), codes))
}
