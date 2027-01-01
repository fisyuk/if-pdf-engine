//! The file is recomputed with `PDFE_RENDER_REGEN=1`, only from gs references.
//!
//!
//!
//!
//!
//! 16 bits: the same cases on `psdcmyk16` at 72 ppi (the coverage does not depend on the bit depth,
//! §19.15) with an expectation per device ([`Case::on_psd`]) and the new cases of step 0
//! (`sixteen`).
//!
//! The seeds and the number of cases of the families are fixed here by a commit before the first
//! comparison with gs.
//!
//! Catches: a blend, group or soft-mask raster of the own render ≠ gs; axes: 72 and 300 ppi for
//! every case; 150/300/600 for families Sh, ShM, Iz and the `TIFFSEP_WITHIN`/`KIND_ROWS` rows —
//! mask scale and image interpolation; `psdcmyk16` — 16-bit samples.

mod common;
#[path = "transparency/scene.rs"]
mod scene;
#[path = "transparency/t5.rs"]
mod t5;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options, Samples};
use scene::{
    Col, Face, Fill, Group, Img, ImgSpace, Item, Mask, Page, Scene, Shade, Shading, Smask, Stroke,
    Text, Tr,
};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/transparency.tsv");
const SCENES: &str = include_str!("../../ifpdf-blend/tests/scenes.tsv");
const HINT: &str =
    "recompute: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test transparency";

/// The expectation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Expect {
    /// 'Matched' with gs.
    Match,
    /// By the standard where gs contradicts it (the decision of 2026-11-29): the own hash and
    /// `pdf.by_standard`; the gs reference of the page differs, the gs reference of the twin
    /// matches.
    StandardAs(&'static str),
    /// By the standard without a twin: a former case that fell into a gs error of kind O(k + 1) on
    /// `psdcmyk16`, and a twin cannot be built by a transformation. Own ≠ gs, the gs mode = gs, the
    /// kind count > 0 and not less than the number of differing pixels of the plates;
    /// `pdf.by_standard` is present. The second is the reason.
    StandardBy(usize, &'static str),
    /// By the standard by a record of the gs-mode kind ([`ifpdf_render::GS_MODE_RECORDS`],
    /// the code is here): own ≠ gs, the gs mode = gs, `pdf.by_standard` is present; the
    /// text of the record is checked by [`case1_rules`].
    StandardRec(&'static str),
    /// A match with a tolerance: own ≠ gs, but the difference of each sample of the plates is not
    /// more than the first number; there is no rule: the second is the reason. The gs mode is not
    /// compared.
    Within(u32, &'static str),
    /// The own hash by the file, own ≠ gs (a row that comes to equal gs is stale), no
    /// `pdf.by_standard` (R5: no page line speaks of gs). `Some(clause)`: D2's object not drawn,
    /// or its key read as absent, with a `pdf.content` warning naming the clause; the own render =
    /// the gs reference of [`Case::twin`] (the page without the object, or the object without the
    /// key), as for [`Expect::StandardAs`]. `None`: an allowed reading gs does not follow (D8, the
    /// de-matte of 11.6.5.2), no `pdf.content` warning; with a twin ([`Case::dematted`]) the own
    /// render = its gs reference. The gs mode is not compared.
    ///
    Reading(Option<&'static str>),
}

struct Case {
    name: String,
    pdf: Vec<u8>,
    expect: Expect,
    /// The gs complaint flag.
    complaint: bool,
    twin: Option<Vec<u8>>,
    /// A twin on `psdcmyk16` if the `tiffsep` twin does not fit there (a knockout group at 16
    /// bits rounds differently from a single application).
    twin16: Option<Vec<u8>>,
    /// Printable annotations (`Options::annotations`, `-dShowAnnots`).
    annotations: ifpdf_model::AnnotationChoice,
    /// 'Draft' (`Options::draft`): the not-ready is skipped, the result is compared with gs.
    draft: bool,
    /// A 'by the standard' case whose gs mode (`Options::gs_mode`) repeats gs: its result is
    /// compared with the reference of the page itself.
    gs_mode: bool,
    /// The expectation on `psdcmyk16` if it differs from `tiffsep`.
    psd: Option<Expect>,
    /// Without `psdcmyk16` rows (the cases that 16 bits do not touch: `sixteen` already gives their
    /// 16-bit twin).
    eight_only: bool,
    /// Without `tiffsep` rows.
    ///
    sixteen_only: bool,
    /// Only 72 ppi (the rows of the step 0 synthetics are `tiffsep` and `psdcmyk16` at
    /// 72).
    only72: bool,
    /// [`Expect::StandardAs`] on `psdcmyk16`: the largest sample difference from the gs twin and
    /// its reason, when the twin itself differs from gs there by a known tolerance (the mask
    /// CMYK difference [`MASK_CMYK`] lies in the twin's own mask).
    twin16_within: Option<(u32, &'static str)>,
}

fn case(name: impl Into<String>, sc: &Scene) -> Case {
    case_pdf(name, scene::pdf(sc))
}

/// A case as a ready PDF (the step 0 synthetics are not a scene).
fn case_pdf(name: impl Into<String>, pdf: Vec<u8>) -> Case {
    Case {
        name: name.into(),
        pdf,
        expect: Expect::Match,
        complaint: false,
        twin: None,
        twin16: None,
        annotations: ifpdf_model::AnnotationChoice::Print,
        draft: false,
        gs_mode: false,
        psd: None,
        eight_only: false,
        sixteen_only: false,
        only72: false,
        twin16_within: None,
    }
}

impl Case {
    fn gs_mode_as_gs(mut self) -> Case {
        self.gs_mode = true;
        self
    }

    fn expect(mut self, expect: Expect) -> Case {
        self.expect = expect;
        self
    }

    fn draft(mut self) -> Case {
        self.draft = true;
        self
    }

    fn without_annotations(mut self) -> Case {
        self.annotations = ifpdf_model::AnnotationChoice::None;
        self
    }

    fn complaint(mut self) -> Case {
        self.complaint = true;
        self
    }

    fn standard_as(mut self, clause: &'static str, twin: &Scene) -> Case {
        self.expect = Expect::StandardAs(clause);
        self.twin = Some(scene::pdf(twin));
        self
    }

    /// [`Case::standard_as`] with a ready PDF as the twin (the t5 scenes).
    fn standard_as_pdf(mut self, clause: &'static str, twin: Vec<u8>) -> Case {
        self.expect = Expect::StandardAs(clause);
        self.twin = Some(twin);
        self
    }

    /// A `/Matte` image by ISO 32000-2 11.6.5.2 ([`Expect::Reading`] `None`): no warning, the twin
    /// is the page with the de-matted data and no `/Matte`.
    fn dematted(mut self, twin: &Scene) -> Case {
        self.expect = Expect::Reading(None);
        self.twin = Some(scene::pdf(twin));
        self
    }

    //
    //
    fn reading(mut self, clause: &'static str, twin: &Scene) -> Case {
        self.expect = Expect::Reading(Some(clause));
        self.twin = Some(scene::pdf(twin));
        self
    }

    /// A twin on `psdcmyk16` ([`Case::twin16`]).
    fn twin_psd(mut self, twin: &Scene) -> Case {
        self.twin16 = Some(scene::pdf(twin));
        self
    }

    /// The expectation on `psdcmyk16` (as `on_psd` of the `r11` harness).
    fn on_psd(mut self, expect: Expect) -> Case {
        self.psd = Some(expect);
        self
    }

    /// By the standard only on `psdcmyk16` (the gs 16-bit errors O1–O4, R4): the twin and the gs
    /// mode = gs; on `tiffsep` 'matched'.
    fn standard_psd(mut self, clause: &'static str, twin: &Scene) -> Case {
        self.psd = Some(Expect::StandardAs(clause));
        self.twin = Some(scene::pdf(twin));
        self.gs_mode = true;
        self
    }
}

/// The reference device: `tiffsep` is 8 bits at all [`PPIS`]; `psdcmyk16` is 16 bits only at 72
/// ppi (decision 17, §19.15).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Device {
    Tiffsep,
    Psd16,
}

impl Device {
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

/// Resolutions: 72 ppi for all; 10 × 20 pt pages also 150, 300, 600 (A3).
const PPIS: [u32; 4] = [72, 150, 300, 600];

struct Job<'a> {
    case: &'a Case,
    ppi: u32,
    device: Device,
}

impl Job<'_> {
    fn key(&self) -> String {
        format!("{}\t{}\t{}", self.case.name, self.device.name(), self.ppi)
    }

    /// Whether the row is in [`WIDTH_ROWS`].
    fn by_gs_mode(&self) -> bool {
        WIDTH_ROWS.contains(&self.case.name.as_str())
    }

    /// The options of the job; the rules of gs for a row of [`WIDTH_ROWS`].
    fn options(&self) -> Options {
        let mut o = self.standard_options();
        if self.by_gs_mode() {
            common::gs_rules(&mut o, true);
        }
        o
    }

    fn standard_options(&self) -> Options {
        let mut o = common::gs_options(self.ppi);
        o.bits = self.device.bits();
        o.annotations = self.case.annotations;
        o.draft = self.case.draft;
        o
    }

    fn psd(&self) -> bool {
        self.device == Device::Psd16
    }

    /// The twin of this job: on `psdcmyk16` it is [`Case::twin16`], if there is one.
    fn twin(&self) -> Option<&Vec<u8>> {
        match (self.psd(), &self.case.twin16) {
            (true, Some(twin)) => Some(twin),
            _ => self.case.twin.as_ref(),
        }
    }

    /// Whether the row is in [`MASK_FIT_ROWS`].
    fn mask_fit(&self) -> bool {
        MASK_FIT_ROWS.iter().any(|(names, device, ppis)| {
            self.device == *device
                && ppis.contains(&self.ppi)
                && names.contains(&self.case.name.as_str())
        })
    }

    /// The expectation of this job.
    fn expect(&self) -> Expect {
        if self.by_gs_mode() {
            return Expect::Match;
        }
        if self.mask_fit()
            && !matches!(
                self.case.expect,
                Expect::StandardRec(_) | Expect::StandardAs(_) | Expect::Reading(_)
            )
        {
            return Expect::StandardRec("image_mask_fit");
        }
        if self.device == Device::Tiffsep
            && let Some((.., most, why)) = TIFFSEP_WITHIN
                .iter()
                .find(|(name, ppi, ..)| self.case.name == *name && self.ppi == *ppi)
        {
            return Expect::Within(*most, why);
        }
        match (self.device, self.case.psd) {
            (Device::Psd16, Some(expect)) => expect,
            _ => self.case.expect,
        }
    }

    /// Whether to compare the gs mode with the reference of the page: the cases
    /// [`Case::gs_mode_as_gs`], the rows of [`MASK_FIT_ROWS`], and on `psdcmyk16` also every 'matched' and [`Expect::StandardBy`]
    /// (the gs mode differs from the job only by the gs errors O1–O11). Never for an
    /// [`Expect::Reading`]: the gs mode repeats gs's errors, not its reading of broken input. Not for
    /// the 'matched' rows of [`GS_MODE_NOT16`] on `psdcmyk16`.
    fn gs_mode(&self) -> bool {
        !matches!(self.expect(), Expect::Reading(_) | Expect::StandardAs(_))
            && (self.case.gs_mode
                || self.mask_fit()
                || (self.psd()
                    && !self.gs_mode_not16()
                    && matches!(self.expect(), Expect::Match | Expect::StandardBy(..))))
    }

    /// A 'matched' row of [`GS_MODE_NOT16`] on `psdcmyk16`: its gs mode is not compared with gs,
    /// and must differ from it (a row whose gs mode comes to equal gs is stale).
    fn gs_mode_not16(&self) -> bool {
        self.psd()
            && self.expect() == Expect::Match
            && GS_MODE_NOT16
                .iter()
                .any(|(name, _)| self.case.name == *name)
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), self.ppi);
        r.profiles = Some(Set::Gsref.recipe());
        if self.case.annotations == ifpdf_model::AnnotationChoice::None {
            r.annots = gsref::Annots::None;
        }
        r
    }
}

/// The cases with a line along an axis under `/SA true`. By the standard it is as thick as its
/// width asks (ISO 32000-2 10.7.5), in gs up to a pixel thicker, and what the case tests (the frame
/// of an implicit group) is of the thicker line. So the case is 'matched' in the gs mode, and by
/// default gives another picture with its record ([`by_width`]).
///
const WIDTH_ROWS: [&str; 10] = [
    "О-градиент-память",
    "О-B-SA-ca-CA",
    "О-B-SA-multiply",
    "О-B-SA-op-OP",
    "О-B-SA-маска",
    "О-B-SA-маска-multiply",
    "О-B-SA-угол",
    "О-B-SA-квадратный-конец",
    "О-B-SA-плоский-конец",
    "О-закраска-распознаватель-маска",
];

/// The row of [`WIDTH_ROWS`] whose picture is that of gs all the same, and its resolution: the row
/// that gs' line has more is the one that its frame cuts.
const WIDTH_SAME: (&str, u32) = ("О-B-SA-плоский-конец", 72);

/// A row of [`WIDTH_ROWS`] by default: not the picture of the gs mode, with a record, and that of
/// its twin, if there is one.
fn by_width(job: &Job<'_>) -> Result<(), String> {
    let render =
        |pdf: &[u8], options: &Options| own_seen(pdf, options).map_err(|e| format!("render: {e}"));
    let (mine, codes, ..) = render(&job.case.pdf, &job.standard_options())?;
    let same = mine.hash == render(&job.case.pdf, &job.options())?.0.hash;
    if same != ((job.case.name.as_str(), job.ppi) == WIDTH_SAME) {
        return Err("by the standard = the gs mode, or not, against WIDTH_SAME".into());
    }
    if !codes.contains(&ifpdf_color::BY_STANDARD) {
        return Err("by the standard without pdf.by_standard".into());
    }
    match job.twin() {
        Some(twin) if render(twin, &job.standard_options())?.0.hash != mine.hash => {
            Err("by the standard ≠ its twin by the standard".into())
        }
        _ => Ok(()),
    }
}

/// Families at every resolution of [`PPIS`]: shadings in masks (Sh, ShM) and images (Iz,
/// interpolation and resampling read the scale).
const ALL_PPIS: [&str; 3] = ["Ш", "ШМ", "Из"];

/// Whether a case runs at every resolution of [`PPIS`] (a job's cost is mostly fixed, so the cut
/// drops whole jobs): the families of [`ALL_PPIS`] and the cases of [`TIFFSEP_WITHIN`] and
/// [`KIND_ROWS`], and the cases of [`pattern_b_parts`] (prefix `B-uzor-`: `pattern_b_rollback`
/// reads their file rows at every ppi); the others at 72 and 300 ppi — their compositing reads no
/// scale beyond the matrix.
fn all_ppis(case: &Case) -> bool {
    ALL_PPIS.contains(&case.name.split('-').next().unwrap_or(""))
        || case.name.starts_with("Б-узор-")
        || TIFFSEP_WITHIN.iter().any(|(name, ..)| *name == case.name)
        || KIND_ROWS.iter().any(|row| row.case == case.name)
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        let all = all_ppis(case);
        for ppi in PPIS.iter().copied().filter(|&ppi| {
            !case.sixteen_only && (!case.only72 || ppi == 72) && (all || ppi == 72 || ppi == 300)
        }) {
            jobs.push(Job {
                case,
                ppi,
                device: Device::Tiffsep,
            });
        }
        if !case.eight_only {
            jobs.push(Job {
                case,
                ppi: 72,
                device: Device::Psd16,
            });
        }
    }
    jobs
}

fn ours(pdf: &[u8], options: &Options) -> Result<(gsref::Rendered, Vec<&'static str>), Error> {
    ours_spent(pdf, options).map(|(r, codes, _)| (r, codes))
}

/// The count of the gs errors O1–O13 (`Spent::compose_gs_differs`).
type Counts = [u64; ifpdf_blend::GS_ERRORS];

/// Plate names of a raster, in its order.
fn names_of(r: &gsref::Rendered) -> Vec<Vec<u8>> {
    r.plates.iter().map(|p| p.name.clone()).collect()
}

/// The raster of [`ours_full`] as the checks take it: plate hash, size, plate names.
#[derive(Clone)]
struct Hashed {
    hash: String,
    width: u32,
    height: u32,
    names: Vec<Vec<u8>>,
}

/// What [`ours_full`] gives, the raster reduced to [`Hashed`].
type Seen = (
    Hashed,
    Vec<&'static str>,
    Counts,
    ifpdf_render::Spent,
    (bool, bool),
);

/// [`ours_full`] reduced to [`Seen`], once per process for an input and options (`hashes`
/// and `with_gs` take one render).
fn own_seen(pdf: &[u8], options: &Options) -> Result<Seen, Error> {
    common::shared::memo(pdf, options, |pdf, options| {
        ours_full(pdf, options).map(|(r, codes, counts, spent, beyond)| {
            let hashed = Hashed {
                hash: plates_hash(&r),
                width: r.width,
                height: r.height,
                names: names_of(&r),
            };
            (hashed, codes, counts, spent, beyond)
        })
    })
}

/// The own render: the `gsref` raster (at 16 bits as the `pdfe` side of `psdcmyk16`, with the free
/// places of the shared buffer), the warning codes and the count of the 16-bit gs errors.
fn ours_spent(
    pdf: &[u8],
    options: &Options,
) -> Result<(gsref::Rendered, Vec<&'static str>, Counts), Error> {
    ours_full(pdf, options).map(|(r, codes, counts, _, _)| (r, codes, counts))
}

/// [`ours_spent`], the render's work and whether there is a `pdf.by_standard` record beyond
/// the 'first event' of Ts1 and beyond both records of Ts1.
#[allow(clippy::type_complexity)]
fn ours_full(
    pdf: &[u8],
    options: &Options,
) -> Result<
    (
        gsref::Rendered,
        Vec<&'static str>,
        Counts,
        ifpdf_render::Spent,
        (bool, bool),
    ),
    Error,
> {
    let doc = open(pdf);
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let beyond = (
            by_standard_beyond_first(&r.warnings),
            by_standard_beyond_gray(&r.warnings),
        );
        let rendered = match options.bits {
            Bits::Eight => to_gsref(&r.plates),
            Bits::Sixteen => to_gsref_psd(&r.plates),
        };
        (rendered, codes, r.spent.compose_gs_differs, r.spent, beyond)
    })
}

/// The texts of the `pdf.content` warnings of the own render (an [`Expect::Reading`] names its
/// clause there).
fn content_notes(pdf: &[u8], options: &Options) -> Result<Vec<String>, Error> {
    coded_notes(pdf, options, "pdf.content")
}

/// The texts of the own render's warnings of the code `code`.
fn coded_notes(pdf: &[u8], options: &Options, code: &str) -> Result<Vec<String>, Error> {
    let doc = open(pdf);
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        r.warnings
            .into_iter()
            .filter(|w| w.code == code)
            .map(|w| w.text)
            .collect()
    })
}

//
//
//
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "ОП-calrgb-плашка",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "ОП-calrgb-плашка",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "С1-spaces-nomask-CR-op",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "С1-spaces-nomask-CR-op",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "С1-spaces-own-CR-op",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "С1-spaces-own-CR-op",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "16-М1-gray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Darken-0.25",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Darken-0.25",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "16-О1г-Darken-0.7",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Darken-0.7",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "16-О1г-Multiply-0.2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Multiply-0.2",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "16-О1г-Multiply-0.5",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Multiply-0.5",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "16-О1г-Screen-0.3",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "16-О1г-Screen-0.3",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "G3",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "G3",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-C",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-C",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-K",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-K",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-K50",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-K50",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-X",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "P-gray-X",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "ВК-page-gray-knockout",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "ВК-page-gray-knockout",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-cs-1-2",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Гр-р-cs-1-2",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Из-isolated",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-mask-ключ",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-matte-gray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-matte-gray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Из-multiply",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-op-multiply",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-smask-decode",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-smask-тонкая",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-интерполяция",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-интерполяция",
        device: "tiffsep",
        ppi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Из-интерполяция",
        device: "tiffsep",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Из-маска-состояния-ca",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-р-19",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Из-р-29",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "ОП-03",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "ОП-07",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "ОП-11",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "ОП-27",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "С1-spaces-nomask-IG-op",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-nomask-IG-op",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-noop-mul",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-noop-mul",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-op",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-op",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-op-mul",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-IG-op-mul",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-XIG-noop",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-XIG-noop",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-XIG-op",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "С1-spaces-own-XIG-op",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_ICC,
    },
    KindRow {
        case: "Т-изобр-в-глифе",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Т-изобр-в-глифе-tk-false",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Ш-CMYK-в-группе-Gray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-CMYK-в-группе-Gray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-Gray-в-группе-Gray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-Gray-в-группе-Gray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-RGB-в-группе-Gray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-RGB-в-группе-Gray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-sRGB-в-группе-Gray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
    KindRow {
        case: "Ш-sRGB-в-группе-Gray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_GROUP,
    },
];

/// The reason of the `tiffsep` rows (kind Ts1): DeviceGray: sheet, image, shading, fallback.
const WHY8: &str = "DeviceGray (a sheet, an image, a shading): K = 1 − g without a curve and without an intent (ISO 32000-2 §10.3.2 → §10.4.2.3; the intent is only for CIE, §8.6.5.8); gs has the curve K by the intent: at 8 bits it differs for an intent other than Relative and at individual tones for Relative";
/// The reason of the `psdcmyk16` rows (kind Ts1).
const WHY16: &str = "DeviceGray (a sheet, an image, a shading): K = 1 − g without a curve and without an intent (ISO 32000-2 §10.3.2 → §10.4.2.3; the intent is only for CIE, §8.6.5.8); gs has the curve K by the intent: at 16 bits it differs from the light edge and for an intent other than Relative";
/// The reason of the rows with a group `/CS /DeviceGray` (kind Ts1).
const WHY_GROUP: &str = "a group with /CS /DeviceGray (of the page or a form): the buffer in CMYK is \
     K = 1 − b, C = M = Y = 0 (ISO 32000-2 §11.7.2, §10.3.2 → §10.4.2.3), DeviceCMYK in the group \
     is a gray by §10.4.2.3; gs links sGrey → output and output → sGrey";
/// The reason of the rows with an ICCBased byte for byte equal to the gray profile of the set (kind
/// Ts1).
const WHY_ICC: &str = "ICCBased with the bytes of the gray profile of the set: by its own profile (ISO 32000-2 §8.6.5.5, §10.3.1), without the Device kind by the bytes; gs treats it as DeviceGray (the curve K)";

/// Every resolution of the set (`ppi` 0).
///
///
const C8_ROWS: &[KindRow] = &[
    c8("§15-S112", "psdcmyk16"),
    c8("§15-S114", "psdcmyk16"),
    c8("§15-S116", "psdcmyk16"),
    c8("§15-S121", "psdcmyk16"),
    c8("§15-S124", "psdcmyk16"),
    c8("§15-S127", "psdcmyk16"),
    c8("§15-S130", "psdcmyk16"),
    c8("§15-S71", "psdcmyk16"),
    c8("§15-S71", "tiffsep"),
    c8("§15-S72", "psdcmyk16"),
    c8("§15-S73", "psdcmyk16"),
    c8("§15-S73", "tiffsep"),
    c8("§15-S75", "psdcmyk16"),
    c8("§15-S76", "psdcmyk16"),
    c8("§15-S79", "psdcmyk16"),
    c8("§15-S80", "psdcmyk16"),
    c8("§15-S81", "psdcmyk16"),
    c8("§15-S83", "psdcmyk16"),
    c8("§15-S84", "psdcmyk16"),
    c8("§15-S85", "psdcmyk16"),
    c8("§15-S85", "tiffsep"),
    c8("§15-S86", "psdcmyk16"),
    c8("ВГ-05", "psdcmyk16"),
    c8("ВГ-15", "psdcmyk16"),
    c8("Гр-01", "psdcmyk16"),
    c8("Гр-02", "psdcmyk16"),
    c8("Гр-11", "psdcmyk16"),
    c8("Гр-17", "psdcmyk16"),
    c8("Гр-17", "tiffsep"),
    c8("Гр-23", "psdcmyk16"),
    c8("Гр-р-03", "psdcmyk16"),
    c8("Гр-р-07", "psdcmyk16"),
    c8("Гр-р-08", "psdcmyk16"),
    c8("Гр-р-12", "psdcmyk16"),
    c8("Гр-р-12", "tiffsep"),
    c8("Гр-р-13", "psdcmyk16"),
    c8("Гр-р-14", "psdcmyk16"),
    c8("Из-luminosity", "psdcmyk16"),
    c8("Из-luminosity", "tiffsep"),
    c8("Из-оп-режим-cmyk-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-icc-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-lab-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-rgb-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-cmyk-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-cmyk-Luminosity", "tiffsep"),
    c8("Из-оп-режим-изобр-icc-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-rgb-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-плашка-icc-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-плашка-icc-Luminosity", "tiffsep"),
    c8("Из-оп-режим-изобр-плашка-rgb-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-изобр-плашка-rgb-Luminosity", "tiffsep"),
    c8("Из-оп-режим-плашка-cmyk-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-плашка-icc-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-плашка-lab-Luminosity", "psdcmyk16"),
    c8("Из-оп-режим-плашка-rgb-Luminosity", "psdcmyk16"),
    c8("Из-р-18", "psdcmyk16"),
    c8("Из-р-31", "psdcmyk16"),
    c8("Из-р-31", "tiffsep"),
    c8("Из-р-39", "psdcmyk16"),
    c8("О-luminosity", "psdcmyk16"),
    c8("О-luminosity", "tiffsep"),
    c8("ОП-15", "psdcmyk16"),
    c8("Р-11-0", "psdcmyk16"),
    c8("Р-11-0", "tiffsep"),
    c8("Р-12-0", "psdcmyk16"),
    c8("Р-12-0", "tiffsep"),
    c8("Р-13-0", "psdcmyk16"),
    c8("Р-14-0", "psdcmyk16"),
    c8("Р-14-1", "psdcmyk16"),
    c8("Р-sep-0-0", "psdcmyk16"),
    c8("Р-sep-1-0", "psdcmyk16"),
    c8("Р-sep-1-1", "psdcmyk16"),
    c8("Р-sep-2-0", "psdcmyk16"),
    c8("Р-sep-2-1", "psdcmyk16"),
    c8("Р-sep-3-0", "psdcmyk16"),
    c8("Р-sep-3-1", "psdcmyk16"),
    c8("С1-main-own-K-op-lum", "psdcmyk16"),
    c8("Ш-радиальный-M-luminosity-ca", "psdcmyk16"),
    c8("Ш-радиальный-M-luminosity-ca", "tiffsep"),
];

/// A [`C8_ROWS`] row.
const fn c8(case: &'static str, device: &'static str) -> KindRow {
    KindRow {
        case,
        device,
        ppi: 0,
        kind: ColorKind::Luminosity,
        also: &[],
        why: "non-separable modes by ISO 32000-2 §11.3.5.3 (Table 135) in real numbers, rounded \
              once; gs — integer arithmetic with weights 77/151/28 of 256",
    }
}

/// The work row in [`KIND_ROWS`] or [`C8_ROWS`].
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.ppi)
        .or_else(|| kind_row(C8_ROWS, &job.case.name, job.device.name(), job.ppi))
        .or_else(|| C9_CASES.contains(&&*job.case.name).then_some(&C9_ROW))
}

/// Cases whose page group colour space now acts without transparency in the resources (ISO
/// 32000-2 §11.4.7, Table 145) — every device and resolution leaves "match" by kind
/// `page_cs` ([`C9_ROW`]); the gs rule (`page_cs` in the set) gives the gs hash.
const C9_CASES: &[&str] = &[
    "V1",
    "V4",
    "V6a",
    "V6b",
    "V8",
    "V9",
    "V11a",
    "V11b",
    "V11c",
    "V13b",
    "V17",
    "V19",
    "P6-C",
    "P6-K",
    "З7-broken-alone",
    "З7-broken-then-sign",
];

/// The [`KindRow`] of every [`C9_CASES`] row (case and device are not read for it).
const C9_ROW: KindRow = KindRow {
    case: "C9_CASES",
    device: "any",
    ppi: 0,
    kind: ColorKind::PageCs,
    also: &[],
    why: "page group colour space without transparency in the resources: by the standard \
          the page is composed in it; gs uses it only with transparency",
};

/// 'Matched' rows with an exact Ts1 sub-count: the event values by the standard and by the gs curve
/// differ at the render depth, while the pixels of the row equal gs.
///
///
const GRAY_SAME: &[SameRow] = &[
    SameRow {
        case: "Т-изобр-в-глифе-под-маской",
        device: "psdcmyk16",
        ppi: 72,
        why: GLYPH_IMAGE_GRAY,
    },
    SameRow {
        case: "Т-изобр-в-глифе-под-маской-tk-false",
        device: "psdcmyk16",
        ppi: 72,
        why: GLYPH_IMAGE_GRAY,
    },
    SameRow {
        case: "Из-интерполяция",
        device: "tiffsep",
        ppi: 72,
        why: "изображение DeviceGray 8 бит с /Interpolate: событие Ц1 — по значениям, которые \
              переводит рендер (отсчёты и промежуточные значения интерполяции); на 72 ppi \
              расходящиеся значения в видимые пиксели 8 бит не попали",
    },
    SameRow {
        case: "Из-р-20",
        device: "psdcmyk16",
        ppi: 72,
        why: "DeviceGray image at 8 bits: the count Ts1 is by the table of 2^bpc tones, and the 16 visible samples are equal by the gs curve and by K = 1 − g",
    },
    SameRow {
        case: "ОП-15",
        device: "psdcmyk16",
        ppi: 72,
        why: "fill `0.956863 g` with op under its own ExtGState: K by the gs curve and by 1 − g differs at 16 bits (the light edge), but after composition with the background the pixels are equal",
    },
];

/// The reason of the two glyph-image rows of [`GRAY_SAME`].
const GLYPH_IMAGE_GRAY: &str = "a DeviceGray image of 8 bits in a Type 3 d0 glyph: the \
    count Ts1 is by the table of 2^bpc tones, and the plates are equal by the gs curve and by \
    K = 1 − g";

/// A job row in [`GRAY_SAME`].
fn same_of(job: &Job<'_>) -> Option<&'static SameRow> {
    same_row(GRAY_SAME, &job.case.name, job.device.name(), job.ppi)
}

/// A render with the row's kind in the set: the hash.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    own_seen(&job.case.pdf, &with_kind(&job.options(), row))
        .map(|(r, ..)| r.hash)
        .map_err(|e| format!("render with the kind: {e}"))
}

/// A check of a variant row against the gs hash `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let (own, _, _, spent, _) =
        own_seen(&job.case.pdf, &job.options()).map_err(|e| format!("рендер: {e}"))?;
    kind_row_check(row, &own.hash, &spent, &kind_hash(job, row)?, file)
}

/// The order of the spot colourants of the `psdcmyk16` reference is as in the own render (as in the
/// `r11` harness).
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

/// Pixels where at least one plate differs (`None` means a different set of plates).
fn pixels_differ(a: &gsref::Rendered, b: &gsref::Rendered) -> Option<u64> {
    if (a.width, a.height) != (b.width, b.height) || a.plates.len() != b.plates.len() {
        return None;
    }
    let n = a.width as usize * a.height as usize;
    let mut differ = vec![false; n];
    for (p, q) in a.plates.iter().zip(&b.plates) {
        if p.name != q.name {
            return None;
        }
        let value = |s: &gsref::Samples, i: usize| match s {
            gsref::Samples::U8(v) => v.get(i).map(|&x| u32::from(x)),
            gsref::Samples::U16(v) => v.get(i).map(|&x| u32::from(x)),
        };
        for (i, d) in differ.iter_mut().enumerate() {
            if value(&p.ink, i) != value(&q.ink, i) {
                *d = true;
            }
        }
    }
    Some(differ.iter().filter(|&&d| d).count() as u64)
}

/// Rows equal to gs with a C8 count > 0 (the [`GRAY_SAME`] rule for C8): the count is per
/// blend point where ISO 32000-2 §11.3.5.3 and the gs integer rule differ
/// (`ifpdf_blend::Work::luminosity_differs`), and the composited device pixels are equal.
const C8_SAME: &[SameRow] = &[
    SameRow {
        case: "§15-S72",
        device: "tiffsep",
        ppi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "Гр-р-14",
        device: "tiffsep",
        ppi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "Гр-р-29",
        device: "psdcmyk16",
        ppi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "ВГ-05",
        device: "tiffsep",
        ppi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "ВГ-15",
        device: "tiffsep",
        ppi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "Из-оп-режим-изобр-icc-Luminosity",
        device: "tiffsep",
        ppi: 0,
        why: C8_SAME_WHY,
    },
    SameRow {
        case: "Из-оп-режим-изобр-rgb-Luminosity",
        device: "tiffsep",
        ppi: 0,
        why: C8_SAME_WHY,
    },
];

const C8_SAME_WHY: &str = "the blend results differ by the rounding of one rule against the \
     other; after compositing (alpha below 1, a group, a mask) the device pixels are equal";

/// The work row in [`C8_SAME`].
fn c8_same_of(job: &Job<'_>) -> Option<&'static SameRow> {
    same_row(C8_SAME, &job.case.name, job.device.name(), job.ppi)
}

//
//
fn c8_same_result(job: &Job<'_>) -> Result<(String, String), String> {
    kind_same_result(job, ColorKind::Luminosity)
}

//
//
fn kind_same_result(job: &Job<'_>, kind: ColorKind) -> Result<(String, String), String> {
    let (r, codes, _, mut spent, _) =
        ours_full(&job.case.pdf, &job.options()).map_err(|e| format!("рендер: {e}"))?;
    let c8 = std::mem::take(&mut spent.color_gs_differs[kind.index()]);
    if c8 == 0 {
        return Err(format!("row of {} without its count", kind.name()));
    }
    if let Some(e) = kinds_on_match(&spent) {
        return Err(e);
    }
    if !codes.contains(&ifpdf_color::BY_STANDARD) {
        return Err(format!(
            "{} count {c8} without pdf.by_standard",
            kind.name()
        ));
    }
    Ok((plates_hash(&r), format!("{}x{}", r.width, r.height)))
}

fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    if c8_same_of(job).is_some() {
        return c8_same_result(job);
    }
    if job.by_gs_mode() {
        by_width(job)?;
    }
    let result = own_seen(&job.case.pdf, &job.options());
    if let (Expect::StandardBy(kind, _), Ok((_, _, counts, _, _))) = (job.expect(), &result)
        && counts[kind] == 0
    {
        return Err(format!(
            "by the standard O{} without a count: {counts:?}",
            kind + 1
        ));
    }
    //
    let same = BY_STANDARD_SAME
        .iter()
        .any(|(name, _)| job.case.name == *name)
        || (job.psd()
            && BY_STANDARD_SAME16
                .iter()
                .any(|(name, _)| job.case.name == *name));
    // For a [`GRAY_SAME`] row the exact Ts1 sub-count is mandatory, a record of it is legal.
    let gray_same = same_of(job).is_some();
    // A 'matched' row with a record ([`BY_STANDARD_SAME`], [`BY_STANDARD_SAME16`]) has no exact Ts1
    // sub-count, except the [`GRAY_SAME`] rows.
    if let (Expect::Match | Expect::Within(..), Ok((_, _, _, spent, _)), None, true, false) =
        (job.expect(), &result, kind_of(job), same, gray_same)
        && spent.color.gray_exact > 0
    {
        return Err(format!(
            "row BY_STANDARD_SAME, but the exact Ts1 count {}",
            spent.color.gray_exact
        ));
    }
    if let (Expect::Match | Expect::Within(..), Ok((_, _, _, spent, _)), None, false) =
        (job.expect(), &result, kind_of(job), same)
        && let Some(e) = if gray_same {
            kinds_on_same(spent)
        } else {
            kinds_on_match(spent)
        }
    {
        return Err(e);
    }
    let result = result.map(|(r, codes, _, _, (beyond_first, beyond_gray))| {
        // A record of the 'first event' of Ts1 on a 'matched' row is legal.
        let beyond = if gray_same { beyond_gray } else { beyond_first };
        let codes = if (beyond && kind_of(job).is_none()) || job.expect() != Expect::Match {
            codes
        } else {
            codes
                .into_iter()
                .filter(|c| *c != ifpdf_color::BY_STANDARD)
                .collect()
        };
        (r, codes)
    });
    match (job.expect(), result) {
        (
            Expect::StandardAs(_) | Expect::StandardBy(..) | Expect::StandardRec(_),
            Ok((r, codes)),
        ) => {
            if codes.contains(&ifpdf_color::BY_STANDARD) {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!(
                    "by the standard without pdf.by_standard: {codes:?}"
                ))
            }
        }
        (Expect::Reading(clause), Ok((r, codes))) => {
            if codes.contains(&ifpdf_color::BY_STANDARD) && !job.mask_fit() {
                return Err(format!(
                    "a reading of the standard's table with pdf.by_standard: {codes:?}"
                ));
            }
            if clause.is_none() && job.mask_fit() && !codes.contains(&ifpdf_color::BY_STANDARD) {
                return Err(format!("MASK_FIT_ROWS without pdf.by_standard: {codes:?}"));
            }
            let notes =
                content_notes(&job.case.pdf, &job.options()).map_err(|e| format!("рендер: {e}"))?;
            match clause {
                Some(clause) if !notes.iter().any(|n| n.contains(clause)) => Err(format!(
                    "a reading of the standard's table without pdf.content naming {clause}: {notes:?}"
                )),
                None if !notes.is_empty() => Err(format!(
                    "an allowed reading of the standard's table with pdf.content: {notes:?}"
                )),
                _ => Ok((r.hash.clone(), format!("{}x{}", r.width, r.height))),
            }
        }
        (Expect::Match | Expect::Within(..), Ok((_, codes)))
            if codes.contains(&ifpdf_color::BY_STANDARD)
                && !BY_STANDARD_SAME
                    .iter()
                    .any(|(name, _)| job.case.name == *name)
                && !(job.psd()
                    && BY_STANDARD_SAME16
                        .iter()
                        .any(|(name, _)| job.case.name == *name)) =>
        {
            Err(format!(
                "match with gs, but pdf.by_standard (the output does not differ from gs, so no record is needed): {codes:?}"
            ))
        }
        (_, Ok((r, _))) => Ok((r.hash.clone(), format!("{}x{}", r.width, r.height))),
        (_, Err(e)) => Err(format!("рендер: {e}")),
    }
}

/// The reason of the first two rows of [`BY_STANDARD_SAME`]: one at 150 and 600 ppi, the other at 150.
const MASK_FIT_SAME: &str = "an image in a group under a mask: the record image_mask_fit is by the placement, the fit of gs takes other samples, but on this input they are of the same value or under the mask, so the output by the standard matched gs";

/// The 'matched' cases whose gs mode is not compared with gs on `psdcmyk16` ([`Job::gs_mode`]),
/// and why.
const GS_MODE_NOT16: &[(&str, &str)] = &[];

/// The reason of a row of [`BY_STANDARD_SAME`] and [`BY_STANDARD_SAME16`].
const MASK_AFTER_Q_SAME: &str = "the last object under the mask gs lost at a Q is a ColorBurn of yellow over magenta in a knockout group: it gives the backdrop with the mask and without it";

/// The reason of the `d0` glyph row of [`BY_STANDARD_SAME16`].
const GLYPH_GROUP_O6: &str = "the overlapping fills of a Type 3 d0 glyph shown under \
    a soft mask at /TK false compose once in the glyph's knockout group; at 16 bits the compositor \
    counts the gs error O6 (the knockout group alpha from the top object) in that group, while gs, \
    which does not compose the glyph as a knockout group, matches the own output \
    (each paint under its own mask in the group; within one 8-bit step before)";

/// The 'matched' cases that still have a `pdf.by_standard` record, and why (the other 'matched'
/// cases must have no record).
const BY_STANDARD_SAME: &[(&str, &str)] = &[
    (
        "ВК-form-foo",
        "a form whose /Group has /S /Foo defines no group (Table 94), the \
         note says so; gs composites it as a group, but one object at the caller's state gives \
         the same output on tiffsep (on psdcmyk16 it does not: Expect::StandardAs)",
    ),
    ("16-после-маска", MASK_AFTER_Q_SAME),
    ("Из-р-06", MASK_FIT_SAME),
    ("Из-р-20", MASK_FIT_SAME),
    ("16-О3-matte", MASK_FIT_SAME),
    ("Т-tk-false-d0", GLYPH_D0_GROUP_SAME),
    ("Т-изобр-в-глифе-tk-false", GLYPH_D0_GROUP_SAME),
    ("О-глиф-текст-d0-1-ca", GLYPH_D0_GROUP_SAME),
    (
        "Из-р-22",
        "an image with op under a state mask with spot colourants: the record image_state_mask_op (gs loses op; the record is per object), but on this input the output by the standard matched gs",
    ),
    (
        "С1-nospot-own-K-op-lum",
        "a K image with op, an /SMask of its own and Luminosity, without spots: the record \
         image_smask_op_mode (the gs mode does not apply the blend mode), but the output by the \
         standard matched gs",
    ),
    (
        "С1-main-own-K-op-lum",
        "a K image with op, an /SMask of its own and Luminosity over spots: the record \
         image_smask_op_mode (the gs mode does not apply the blend mode), but at 8 bits the \
         output by the standard matched gs (at 16 bits it did not)",
    ),
    (
        "З7-highlight-hidden",
        "the record of layers: a layer that is off hides the annotation by the standard \
         (/OC, §8.11.3.3), and its flag hides it too: the output is that of gs",
    ),
    (
        "Из-оп-режим-плашка-icc-Luminosity",
        "M4 with spot colourants, a non-separable mode: the path of the standard (a temporary group) differs from the gs path only by rounding; on this input it matched (for Lab and images it did not)",
    ),
    (
        "Из-оп-режим-плашка-rgb-Luminosity",
        "the same as for Iz-op-rezhim-plashka-icc-Luminosity",
    ),
    (
        "21-О9-tk-07",
        "O9 is counted by the area of the path (an upper estimate); at 8 bits on this input a nested glyph group gives the same as a direct application",
    ),
    (
        "О-глиф-текст-d0-1-op",
        "O9 is counted by the area of the path (an upper estimate); at ca 1 over an opaque background a nested glyph group gives the same as a direct application",
    ),
    (
        "Т-t3-признак-d0-op",
        "O9 is counted by the area of the path (an upper estimate); at ca 1 over an opaque background a nested glyph group gives the same as a direct application",
    ),
    (
        "21-О10-op-OP-false",
        "O10 is counted by the area of the stroke (an upper estimate); at 8 bits on this input the overprint by op gave the same plates",
    ),
    (
        "Ш-узор-B-ca",
        "the shading fill part of the implicit group keeps the record of its single \
         pattern object (SHADING_PATTERN_GROUP: at 150 ppi and above the shading paints outside \
         the gs §18.5 frame); on this input those pixels leave the plates equal to gs",
    ),
];

/// The same on `psdcmyk16`: the record of a gs error O1–O13 is present, while the plates
/// matched gs.
const BY_STANDARD_SAME16: &[(&str, &str)] = &[
    ("Т-d0-полосы-под-маской-tk-false", GLYPH_GROUP_O6),
    (
        "Из-оп-режим-плашка-lab-Luminosity",
        "M4 with spot colourants, Luminosity (as Iz-op-rezhim-plashka-icc-Luminosity at 8 bits): the path of the standard and the gs path at 16 bits differ only by rounding; on this input it matched",
    ),
    (
        "Из-оп-режим-изобр-плашка-icc-Luminosity",
        "the same as for Iz-op-rezhim-plashka-lab-Luminosity",
    ),
    (
        "Из-оп-режим-изобр-плашка-rgb-Luminosity",
        "the same as for Iz-op-rezhim-plashka-lab-Luminosity",
    ),
    (
        "М-02",
        "the record of an input on a /Bounds border of a type 3 function: at 16 bits a \
         sample of the mask fell on the border, and the plates matched gs: the subfunctions on \
         its left and right give one value there",
    ),
    ("М-17", "the same as for M-02"),
    ("М-36", "the same as for M-02"),
    ("16-после-маска", MASK_AFTER_Q_SAME),
    (
        "SL-О13-равен-gs",
        "the count O13 is an upper estimate (by β): β by ISO and by §16.4 differ in every pixel, but at ca 0.01 the result is the same: the output matched gs",
    ),
];

fn read_file() -> BTreeMap<String, (String, String, String)> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, device, ppi, sha, size, value] = cols[..] else {
            panic!("row of transparency.tsv: {line}")
        };
        rows.insert(
            format!("{name}\t{device}\t{ppi}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

static GS: Mutex<()> = Mutex::new(());

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    // No more than 4 threads, gs one process each ([`GS`]; the decision of 2026-11-29).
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

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: skipped, the file is being regenerated");
        return;
    }
    let cases = all();
    let (jobs, _) = common::shared::sample("transparency hashes", jobs(&cases), false);
    let file = read_file();
    let errors: Vec<String> = parallel(&jobs, |job| {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let Some((file_sha, size, value)) = file.get(&key) else {
            return Some(format!("{key}: no row in the file; {HINT}"));
        };
        if *file_sha != sha {
            return Some(format!("{key}: вход изменился; {HINT}"));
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
    // The own render of the frame of the shading group is by the hash file.
    //
    let mut errors = errors;
    errors.extend(frame_errors());
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "transparency synthetics: {} of {total} are wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("transparency synthetics: {total} of {total} by the file");
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "regenerating the file: only with gs on macOS");
        return;
    }
    // Selection by the start of the name for debugging (`PDFE_A3_ONLY=Iz-`): without a comparison
    // with the file.
    let only = std::env::var("PDFE_A3_ONLY").ok();
    assert!(
        !(regen && only.is_some()),
        "regenerating the file: for all cases"
    );
    let mut cases = all();
    if let Some(prefix) = &only {
        cases.retain(|c| c.name.starts_with(prefix.as_str()));
    }
    // The inputs of the selected cases go to a folder for analysis (`PDFE_A3_DUMP=<folder>`).
    if let (Some(dir), Some(_)) = (std::env::var_os("PDFE_A3_DUMP"), &only) {
        let dir = std::path::PathBuf::from(dir);
        for c in &cases {
            fs::write(dir.join(format!("{}.pdf", c.name)), &c.pdf).unwrap();
            if let Some(twin) = &c.twin {
                fs::write(dir.join(format!("{}-двойник.pdf", c.name)), twin).unwrap();
            }
        }
    }
    let (jobs, _) = common::shared::sample("transparency with_gs", jobs(&cases), only.is_some());
    let cache = cache();
    let inputs = Temp::new("transparency-inputs");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    let reference = |name: &str, pdf: &[u8], job: &Job<'_>| {
        let input = input(&inputs.0, name, pdf);
        let found = common::shared::reference(&cache, &input, &job.recipe(), &GS);
        // The `psdcmyk16` spot colourants are in the order of the own render of the page.
        found.map(|(r, complaint)| {
            if job.psd() {
                let own = own_seen(&job.case.pdf, &job.options())
                    .map(|(o, ..)| o.names)
                    .unwrap_or_default();
                (in_order_of(&r, &own), complaint)
            } else {
                (r, complaint)
            }
        })
    };
    let results = parallel(&jobs, |job| -> (String, Option<String>) {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let own = own_result(job);
        let mut errors = Vec::new();
        let gs = match reference(&job.case.name, &job.case.pdf, job) {
            Ok((r, complaint)) => {
                if complaint != job.case.complaint {
                    errors.push(format!(
                        "флаг жалобы gs {complaint}, ждали {}",
                        job.case.complaint
                    ));
                }
                let hash = plates_hash(&r);
                Some((r, hash))
            }
            // A case by standard whose page gs refuses with a complaint (gs ends with an
            // error): no gs reference of the page; the twin is still compared below.
            //
            Err(gsref::RefError::NoReference {
                complaint: true, ..
            }) if job.case.complaint && matches!(job.expect(), Expect::StandardAs(_)) => None,
            Err(e) => {
                errors.push(format!("нет эталона gs: {e:?}"));
                None
            }
        };
        if let (true, Some((_, hash))) = (job.gs_mode(), &gs) {
            let mut options = job.options();
            common::gs_rules(&mut options, true);
            match ours(&job.case.pdf, &options) {
                Ok((r, _)) if plates_hash(&r) == *hash => {}
                Ok(_) => errors.push("режим gs ≠ gs".into()),
                Err(e) => errors.push(format!("режим gs: {e}")),
            }
        }
        if let (true, Some((_, hash))) = (job.gs_mode_not16(), &gs) {
            let mut options = job.options();
            common::gs_rules(&mut options, true);
            match ours(&job.case.pdf, &options) {
                Ok((r, _)) if plates_hash(&r) == *hash => {
                    errors.push("GS_MODE_NOT16, but the gs mode = gs: the row is stale".into())
                }
                Ok(_) => {}
                Err(e) => errors.push(format!("режим gs: {e}")),
            }
        }
        // R11: own ≠ gs, the differing pixels are not more than the kind count (the gs mode and the
        // count > 0 are above and in `own_result`).
        if let (Expect::StandardBy(kind, why), Some((reference, hash)), Ok((own_hash, _))) =
            (job.expect(), &gs, &own)
        {
            if own_hash == hash {
                errors.push(format!(
                    "по стандарту О{} ({why}), а свой совпал с gs: строка устарела",
                    kind + 1
                ));
            }
            match ours_spent(&job.case.pdf, &job.options()) {
                Ok((side, _, counts)) => match pixels_differ(&side, reference) {
                    Some(n) if n <= counts[kind] => {}
                    other => errors.push(format!(
                        "by the standard O{}: differing pixels {other:?}, count {counts:?}",
                        kind + 1
                    )),
                },
                Err(e) => errors.push(format!("рендер: {e}")),
            }
        }
        // Own ≠ gs (the gs mode = gs is above, the record is in `own_result`).
        if let (Expect::StandardRec(code), Some((_, hash)), Ok((own_hash, _))) =
            (job.expect(), &gs, &own)
            && own_hash == hash
        {
            errors.push(format!(
                "по стандарту записью {code}, а свой совпал с gs: строка устарела"
            ));
        }
        // Tolerance: own ≠ gs, the sample difference is not more than the given one.
        if let (Expect::Within(most, why), Some((reference, hash)), Ok((own_hash, _))) =
            (job.expect(), &gs, &own)
        {
            if own_hash == hash {
                errors.push(format!(
                    "с допуском ({why}), а свой совпал с gs: строка устарела"
                ));
            }
            match ours(&job.case.pdf, &job.options()) {
                Ok((side, _)) => match max_differ(&side, reference) {
                    Some(d) if d <= most => {}
                    other => errors.push(format!("с допуском {most}: отличие {other:?}")),
                },
                Err(e) => errors.push(format!("рендер: {e}")),
            }
        }
        //
        if let (Expect::Reading(None), Some((_, hash)), Ok((own_hash, _))) =
            (job.expect(), &gs, &own)
            && own_hash == hash
        {
            errors.push("a reading of the standard's table, but own = gs: the row is stale".into());
        }
        //
        //
        let twinned = match job.expect() {
            Expect::StandardAs(clause) | Expect::Reading(Some(clause)) => Some(clause),
            Expect::Reading(None) if job.twin().is_some() => Some("ISO 32000-2 11.6.5.2"),
            _ => None,
        };
        if let (Some(clause), Ok((own_hash, _))) = (twinned, &own) {
            if let Some((_, hash)) = &gs
                && own_hash == hash
            {
                errors.push(format!(
                    "по стандарту ({clause}), а свой совпал с gs: строка устарела"
                ));
            }
            match job.twin() {
                Some(twin) => match reference(&format!("{}-двойник", job.case.name), twin, job)
                {
                    Ok((r, _)) => {
                        let twin_hash = if job.mask_fit()
                            && matches!(job.expect(), Expect::StandardAs(_) | Expect::Reading(None))
                        {
                            let mut gs_opts = job.options();
                            common::gs_rules(&mut gs_opts, true);
                            match ours(twin, &gs_opts) {
                                Ok((gr, _)) if plates_hash(&gr) == plates_hash(&r) => {}
                                Ok(_) => errors.push("режим gs двойника ≠ gs".into()),
                                Err(e) => errors.push(format!("режим gs двойника: {e}")),
                            }
                            match ours(twin, &job.options()) {
                                Ok((or, _)) => plates_hash(&or),
                                Err(e) => {
                                    errors.push(format!("свой двойника: {e}"));
                                    String::new()
                                }
                            }
                        } else {
                            plates_hash(&r)
                        };
                        // A variant row: the render with the kind in the set is compared with
                        // the gs twin.
                        let own_hash = match kind_of(job).map(|row| kind_hash(job, row)) {
                            Some(Ok(hash)) => hash,
                            Some(Err(e)) => e,
                            None => own_hash.clone(),
                        };
                        let within = job.case.twin16_within.filter(|_| job.psd());
                        match within {
                            _ if own_hash == twin_hash => {}
                            Some((most, _)) => match ours(&job.case.pdf, &job.options()) {
                                Ok((side, _)) => match max_differ(&side, &r) {
                                    Some(d) if d <= most => {}
                                    other => errors.push(format!(
                                        "by the standard ({clause}): the twin within {most}: \
                                         difference {other:?}"
                                    )),
                                },
                                Err(e) => errors.push(format!("render: {e}")),
                            },
                            None => errors.push(format!(
                                "по стандарту ({clause}): свой {own_hash} ≠ gs двойника {twin_hash}"
                            )),
                        }
                    }
                    Err(e) => errors.push(format!("нет эталона gs двойника: {e:?}")),
                },
                None => errors.push(format!("по стандарту ({clause}) без двойника")),
            }
        }
        // A variant row: the render with the kind in the set is compared with gs, and the own one
        // must differ.
        let kind = kind_of(job);
        let options = match kind {
            Some(row) => with_kind(&job.options(), row),
            None => job.options(),
        };
        let compared = match kind {
            Some(row) => {
                if let (Ok((own_hash, _)), Some((_, hash))) = (&own, &gs)
                    && own_hash == hash
                {
                    errors.push("by the standard = gs, but the row is in KIND_ROWS".into());
                }
                kind_hash(job, row).map(|hash| (hash, String::new()))
            }
            None => own.clone(),
        };
        let line_value = if job.expect() == Expect::Match {
            match &gs {
                Some((reference, hash)) => {
                    match &compared {
                        Ok((own_hash, _)) if own_hash == hash => {}
                        Ok(_) => {
                            let side = ours(&job.case.pdf, &options).ok();
                            let diff = side.map_or(String::new(), |(side, _)| {
                                let results = gsref::compare(&side, reference, &thresholds);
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
                                format!("{:?}; {}", results.verdict(), units.join(", "))
                            });
                            errors.push(format!("own ≠ gs: {diff}"));
                        }
                        Err(e) => errors.push(e.clone()),
                    }
                    Some((
                        hash.clone(),
                        format!("{}x{}", reference.width, reference.height),
                    ))
                }
                None => None,
            }
        } else {
            // A variant row: the file holds the hash by the gs rule of the kind (the render with
            // the kind in the set), not the own.
            match (&own, kind.map(|_| &compared)) {
                (Ok((_, size)), Some(Ok((hash, _)))) => Some((hash.clone(), size.clone())),
                (Ok(_), Some(Err(e))) | (Err(e), _) => {
                    errors.push(e.clone());
                    None
                }
                (Ok(value), None) => Some(value.clone()),
            }
        };
        let line = match &line_value {
            Some((value, size)) => format!("{key}\t{sha}\t{size}\t{value}"),
            None => format!("{key}\t{sha}\t-\tошибка"),
        };
        if !regen && only.is_none() {
            match (file.get(&key), &line_value) {
                (Some((file_sha, _, _)), _) if *file_sha != sha => {
                    errors.push(format!("вход изменился; {HINT}"))
                }
                (Some((_, _, value)), Some((want, _))) if value != want => {
                    errors.push(format!("файл {value} ≠ {want}; {HINT}"))
                }
                (None, _) => errors.push(format!("no row in the file; {HINT}")),
                _ => {}
            }
        }
        let error = (!errors.is_empty()).then(|| format!("{key}: {}", errors.join("; ")));
        (line, error)
    });
    if regen {
        let mut text = String::from(
            "# Synthetics of transparency: name\tdevice\tppi\tsha256 of the input\tsize\thash \
             of the plates or the expectation. Recomputed only from the gs references.\n",
        );
        for (line, _) in &results {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("transparency.tsv regenerated");
    }
    let errors: Vec<String> = results.into_iter().filter_map(|(_, e)| e).collect();
    let total = jobs.len();
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    assert!(
        errors.is_empty(),
        "transparency synthetics with gs{kept}: {} of {total} are wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("transparency synthetics with gs: {total} of {total}");
}

/// Scenes of §15 at 72 ppi without gs: a sample pixel of the render equals the gs value from the
/// measurement of step 0 (`scenes.tsv`, column 4: gs 10.08.0, the `gsref` recipe `tiffsep`). The
/// scene PDF is built by this test, not by `scene.py`; it is equivalent in content (the colourant
/// bytes are b/255, as in `scene.py`).
///
/// A scene with a C8 count > 0 equals gs with kind `luminosity` in the set, and its own render
/// equals the ISO 32000-2 §11.3.5.3 oracle ([`iso_scene`]); a scene the oracle covers where the
/// oracle and gs differ must have a C8 count.
#[test]
fn scenes_match_measured() {
    let mut bad = Vec::new();
    let (mut n, mut counted) = (0, 0);
    for (id, text, want) in measured() {
        n += 1;
        let pdf = scene::pdf(&scene::parse(&text));
        let options = common::gs_options(72);
        let (got, c8) = match ours_full(&pdf, &options) {
            Ok((r, _, _, spent, _)) => (
                sample(&r),
                spent.color_gs_differs[ColorKind::Luminosity.index()],
            ),
            Err(e) => {
                bad.push(format!("{id} {text}: {e}"));
                continue;
            }
        };
        // The spot colourants that are not on the page of one scene (in the measurement one page is
        // shared by many scenes, `scene.py`) are not compared.
        let same = |got: &[u8]| {
            want.iter()
                .enumerate()
                .all(|(i, w)| got.get(i).is_none_or(|g| g == w))
        };
        let iso = iso_scene(&text);
        if c8 == 0 {
            if !same(&got) {
                bad.push(format!("{id} {text}: gs {want:?}, свой {got:?}"));
            }
            if let Some((iso, tol)) = &iso
                && !iso_near(&want, iso, *tol)
            {
                bad.push(format!(
                    "{id} {text}: ISO {iso:?} ≠ gs {want:?} without a C8 count"
                ));
            }
            continue;
        }
        counted += 1;
        let mut with = options.clone();
        with.color_gs = with.color_gs.with(ColorKind::Luminosity);
        match ours(&pdf, &with) {
            Ok((r, _)) if same(&sample(&r)) => {}
            Ok((r, _)) => bad.push(format!(
                "{id} {text}: with luminosity {:?} ≠ gs {want:?}",
                sample(&r)
            )),
            Err(e) => bad.push(format!("{id} {text}: with luminosity: {e}")),
        }
        match &iso {
            Some((iso, tol)) if iso_near(&got, iso, *tol) => {}
            Some((iso, _)) => bad.push(format!("{id} {text}: own {got:?}, ISO {iso:?}")),
            None => bad.push(format!("{id} {text}: C8 count {c8} without an ISO oracle")),
        }
    }
    assert!(counted > 0, "no scene with a C8 count");
    assert!(bad.is_empty(), "{} of {n}:\n{}", bad.len(), bad.join("\n"));
}

/// ISO 32000-2 §11.3.5.3 in `f64` — own writing of Lum, SetLum, ClipColor, Sat, SetSat and
/// Table 135 by the standard's text (as `ifpdf-blend/tests/nonsep_iso.rs`).
fn iso_lum(c: [f64; 3]) -> f64 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn iso_clip_color(c: [f64; 3]) -> [f64; 3] {
    let l = iso_lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut c = c;
    if n < 0.0 {
        c = c.map(|v| l + (v - l) * l / (l - n));
    }
    if x > 1.0 {
        c = c.map(|v| l + (v - l) * (1.0 - l) / (x - l));
    }
    c
}

fn iso_set_lum(c: [f64; 3], l: f64) -> [f64; 3] {
    let d = l - iso_lum(c);
    iso_clip_color(c.map(|v| v + d))
}

fn iso_sat(c: [f64; 3]) -> f64 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn iso_set_sat(c: [f64; 3], s: f64) -> [f64; 3] {
    let mut i = [0usize, 1, 2];
    i.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let (min, mid, max) = (i[0], i[1], i[2]);
    let mut out = [0.0; 3];
    if c[max] > c[min] {
        out[mid] = (c[mid] - c[min]) * s / (c[max] - c[min]);
        out[max] = s;
    }
    out
}

/// Table 135: `B(Cb, Cs)` of a non-separable mode; `None` for any other mode.
fn iso_table135(mode: &str, cb: [f64; 3], cs: [f64; 3]) -> Option<[f64; 3]> {
    Some(match mode {
        "Hue" => iso_set_lum(iso_set_sat(cs, iso_sat(cb)), iso_lum(cb)),
        "Saturation" => iso_set_lum(iso_set_sat(cb, iso_sat(cs)), iso_lum(cb)),
        "Color" => iso_set_lum(cs, iso_lum(cb)),
        "Luminosity" => iso_set_lum(cb, iso_lum(cs)),
        _ => return None,
    })
}

/// The ISO expectation of a scene `f(P); f(Q, [ca α,] Mode)` with P, Q DeviceCMYK and a
/// non-separable mode (§11.3.5.3: C, M, Y blend as the complementary R, G, B; K of Cb for
/// Hue, Saturation, Color, of Cs for Luminosity), composited over the opaque backdrop by
/// §11.3.6 with αb = 1: `Cr = (1 − α)·Cb + α·B(Cb, Cs)`. The bytes of the colourants are those of
/// the scene model (`ifpdf_blend::scene`). Tolerance: ½ for α = 1 (one rounding); 1 for
/// α < 1, where the alpha and the compositing are the gs integer rules outside C8.
///
fn iso_scene(text: &str) -> Option<(Vec<f64>, f64)> {
    use ifpdf_blend::scene::{ColorKind as Ink, Item};
    let sc = ifpdf_blend::scene::parse(text).ok()?;
    if sc.page.is_some() {
        return None;
    }
    let [Item::Fill(b, pb), Item::Fill(s, ps)] = sc.items.as_slice() else {
        return None;
    };
    if b.kind != Ink::Cmyk || s.kind != Ink::Cmyk || pb.mode.is_some() || pb.ca.is_some() {
        return None;
    }
    if pb.op || ps.op || pb.ais || ps.ais || pb.out || ps.out {
        return None;
    }
    let mode = ps.mode.as_ref()?.0.as_str();
    let unit = |c: &[u8]| -> [f64; 4] { [0, 1, 2, 3].map(|i| f64::from(c[i]) / 255.0) };
    let (cb, cs) = (unit(&b.v), unit(&s.v));
    let rgb = |c: [f64; 4]| [1.0 - c[0], 1.0 - c[1], 1.0 - c[2]];
    let blend = iso_table135(mode, rgb(cb), rgb(cs))?;
    let k = if mode == "Luminosity" { cs[3] } else { cb[3] };
    let mixed = [1.0 - blend[0], 1.0 - blend[1], 1.0 - blend[2], k];
    let alpha = ps.ca.map_or(1.0, f64::from);
    let out = (0..4)
        .map(|i| 255.0 * ((1.0 - alpha) * cb[i] + alpha * mixed[i]))
        .collect();
    Some((out, if alpha < 1.0 { 1.0 } else { 0.5 }))
}

/// Process channels of `got` within `tol` of the ISO values.
fn iso_near(got: &[u8], iso: &[f64], tol: f64) -> bool {
    iso.iter()
        .zip(got)
        .all(|(w, g)| (f64::from(*g) - w).abs() <= tol + 1e-9)
}

/// The plates at the sample pixel: C, M, Y, K, spot colourants.
fn sample(r: &gsref::Rendered) -> Vec<u8> {
    let (x, y) = scene::SAMPLE;
    r.plates
        .iter()
        .map(|p| match &p.ink {
            gsref::Samples::U8(v) => v[y * r.width as usize + x],
            gsref::Samples::U16(v) => (v[y * r.width as usize + x] >> 8) as u8,
        })
        .collect()
}

/// The rows of the measurement: id, scene, gs values.
fn measured() -> Vec<(String, String, Vec<u8>)> {
    SCENES
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let cols: Vec<&str> = l.split('\t').collect();
            let want = cols[3].split(' ').map(|v| v.parse().unwrap()).collect();
            (cols[0].to_string(), cols[1].to_string(), want)
        })
        .collect()
}

fn softlight(text: &str) -> bool {
    text.contains("SoftLight")
}

/// SoftLight: 8 bits is gs (the integer arithmetic of §5.1, 'matched'); 16 bits is ISO 32000-1
/// §11.3.5 where the gs rule of §16.4 differs (gs error O13, 'by the standard').
///
const SOFTLIGHT16: &str = "SoftLight 16 bits by ISO 32000-1 §11.3.5, gs: §16.4";

/// Scenes of §15 with SoftLight where at 16 bits the gs and ISO formulas give the same (O13 = 0):
/// the colourant 0 or 100 % (S61), a spot colourant ½ over ½ (S105). The model is
/// `ifpdf-blend/tests/model16.rs`.
const SOFTLIGHT16_SAME: [&str; 2] = ["S61", "S105"];

/// The new SoftLight scenes (the same records are in `ifpdf-blend/tests/model16.rs`,
/// `SOFTLIGHT_NEW`) and their expectation at 16 bits: an isolated group (SoftLight of the group
/// and inside), a knockout non-isolated and an isolated one, a spot colourant with the process
/// ones, `ca 0.5` of the group.
const SOFTLIGHT_NEW: [(&str, bool); 6] = [
    ("f(X); g[f(Z); I SoftLight]", true),
    ("f(X); g[f(K½); f(Z, SoftLight); I]", true),
    ("f(X); g[f(Z, ca 0.6); f(M, SoftLight); ¬I K]", true),
    // In an isolated knockout group the background of each object is transparent: there is no
    // blending.
    ("f(X); g[f(Z, ca 0.6); f(M, ca 0.5, SoftLight); I K]", false),
    (
        "f(n[51 102 153 25 128 0]); f(n[230 60 90 30 204 0], SoftLight)",
        true,
    ),
    ("f(X); g[f(Z); I ca 0.5 SoftLight]", true),
];

/// Pairs of C of the background and the source (numbers in the PDF, DeviceCMYK) where the gs rule
/// of §16.4 and ISO diverge (the first two are unreachable by the colour chain, so the nearest
/// (848, 18) and (39999, 50000) are taken).
///
const PAIRS_O13: [(&str, &str); 3] = [
    ("0.98705", "0.99972"),
    ("0.38966", "0.23704"),
    ("0.98473", "0.08445"),
];

/// Pairs where the gs rule of §16.4 and ISO give the same (both branches s): the count O13 is 0.
const PAIRS_SAME: [(&str, &str); 3] = [("0.13", "0.15"), ("0.08", "0.39"), ("0.10", "0.60")];

/// A 10k × 10 pt page: in the strip k the background is C = `pairs[k].0`, over it C = `pairs[k].1`
/// in SoftLight mode (`source`), otherwise only the background or only the source (Normal).
fn softlight_pairs_pdf(pairs: &[(&str, &str)], background: bool, source: bool) -> Vec<u8> {
    let mut content = String::new();
    for (k, (b, s)) in pairs.iter().enumerate() {
        let x = 10 * k;
        if background {
            content.push_str(&format!("q {b} 0 0 0 k {x} 0 10 10 re f Q\n"));
        }
        if source {
            let gs = if background { "/SL gs " } else { "" };
            content.push_str(&format!("q {gs}{s} 0 0 0 k {x} 0 10 10 re f Q\n"));
        }
    }
    let mut pdf = Pdf::new(&format!("0 0 {} 10", 10 * pairs.len()), &content);
    pdf.resources = "/ExtGState << /SL << /BM /SoftLight >> >>".into();
    pdf.bytes()
}

/// SoftLight `ca 0.01` over a flat background across the whole 10 × 20 pt page: at 16 bits β
/// by ISO and by §16.4 differ in every pixel (the O13 count > 0, a `pdf.by_standard` record),
/// yet at such an alpha the result is the same: the output equals gs byte for byte
/// ([`BY_STANDARD_SAME16`]).
fn softlight_small_alpha_pdf() -> Vec<u8> {
    let mut pdf = Pdf::new(
        "0 0 10 20",
        "0.5 0.5 0.5 0.5 k 0 0 10 20 re f q /SL gs 0.3 0.3 0.3 0.3 k 0 0 10 20 re f Q",
    );
    pdf.resources = "/ExtGState << /SL << /BM /SoftLight /ca 0.01 >> >>".into();
    pdf.bytes()
}

/// Family SL: the new scenes and the pair strips.
fn family_softlight() -> Vec<Case> {
    let mut cases: Vec<Case> = SOFTLIGHT_NEW
        .iter()
        .enumerate()
        .map(|(i, (text, differs))| {
            let c = case(format!("SL-{}", i + 1), &scene::parse(text));
            if *differs {
                c.on_psd(Expect::StandardBy(12, SOFTLIGHT16))
            } else {
                c
            }
        })
        .collect();
    cases.push(
        case_pdf("SL-пары-О13", softlight_pairs_pdf(&PAIRS_O13, true, true))
            .on_psd(Expect::StandardBy(12, SOFTLIGHT16)),
    );
    cases.push(case_pdf(
        "SL-пары-равны",
        softlight_pairs_pdf(&PAIRS_SAME, true, true),
    ));
    cases.push(case_pdf("SL-О13-равен-gs", softlight_small_alpha_pdf()));
    cases
}

/// C (a 16-bit colourant) in the middle of strip k of the page [`softlight_pairs_pdf`] at 72 ppi.
fn c_in_strip(r: &gsref::Rendered, k: usize) -> i64 {
    let (x, y) = (10 * k + 5, 5);
    match &r.plates[0].ink {
        gsref::Samples::U16(v) => i64::from(v[y * r.width as usize + x]),
        gsref::Samples::U8(_) => panic!("expected 16 bits"),
    }
}

/// B(b, s) of ISO 32000-1 §11.3.5, table 136: 65535·B for additive 16 bits.
fn iso_softlight(b: i64, s: i64) -> f64 {
    let (b, s) = (b as f64 / 65535.0, s as f64 / 65535.0);
    let d = if b <= 0.25 {
        ((16.0 * b - 12.0) * b + 4.0) * b
    } else {
        b.sqrt()
    };
    let v = if s <= 0.5 {
        b - (1.0 - 2.0 * s) * b * (1.0 - b)
    } else {
        b + (2.0 * s - 1.0) * (d - b)
    };
    65535.0 * v
}

/// The gs rule for additive 16 bits; T(i) = round(255·(D(i/255) − i/255)) by the ISO formula.
///
fn gs_softlight(b: i64, s: i64) -> i64 {
    let e = |x: i64| x + (x >> 15);
    if s < 32768 {
        b - (((65535 - 2 * s) * e(b - ((b * e(b)) >> 16)) + 32768) >> 16)
    } else {
        let x = (b >> 8) as f64 / 255.0;
        let d = if x <= 0.25 {
            ((16.0 * x - 12.0) * x + 4.0) * x
        } else {
            x.sqrt()
        };
        let t = (255.0 * (d - x)).round() as i64;
        b + (((2 * s - 65535) * 257 * t + 32768) >> 16)
    }
}

/// Record O13: 16 bits, the pair strips: own render = ⌊65535·B_ISO + ½⌋ of the values that the
/// blending received (background and source as separate pages), the gs mode = the §16.4 rule; for
/// the pairs [`PAIRS_O13`] they differ, the O13 count is > 0 and there is a `pdf.by_standard`
/// record, for [`PAIRS_SAME`] they are the same, the count is 0 and there is no record.
///
#[test]
fn softlight_o13_pixels() {
    let mut o = common::gs_options(72);
    o.bits = Bits::Sixteen;
    let mut gs = o.clone();
    common::gs_rules(&mut gs, true);
    for (pairs, differs) in [(&PAIRS_O13, true), (&PAIRS_SAME, false)] {
        let only = |background, source| {
            let pdf = softlight_pairs_pdf(pairs, background, source);
            ours(&pdf, &o).expect("render").0
        };
        let (bg, src) = (only(true, false), only(false, true));
        let pdf = softlight_pairs_pdf(pairs, true, true);
        let (own, codes, counts) = ours_spent(&pdf, &o).expect("render");
        let (gs_side, _, gs_counts) = ours_spent(&pdf, &gs).expect("gs mode");
        assert_eq!(gs_counts, [0; ifpdf_blend::GS_ERRORS]);
        for k in 0..pairs.len() {
            let (b, s) = (65535 - c_in_strip(&bg, k), 65535 - c_in_strip(&src, k));
            let iso = iso_softlight(b, s);
            let (got, got_gs) = (65535 - c_in_strip(&own, k), 65535 - c_in_strip(&gs_side, k));
            assert_eq!(got, (iso + 0.5).floor() as i64, "band {k}: b {b}, s {s}");
            assert_eq!(
                got_gs,
                gs_softlight(b, s),
                "gs mode, band {k}: b {b}, s {s}"
            );
            assert_eq!(got != got_gs, differs, "band {k}: b {b}, s {s}, ISO {iso}");
            if differs {
                assert!((got_gs as f64 - iso).abs() > 0.5, "band {k}: ISO {iso}");
            }
        }
        assert_eq!(counts[12] > 0, differs, "count {counts:?}");
        assert_eq!(counts.iter().take(12).sum::<u64>(), 0, "count {counts:?}");
        assert_eq!(
            codes.contains(&ifpdf_color::BY_STANDARD),
            differs,
            "{codes:?}"
        );
        // The rollback `softlight16_iso`: the §16.4 rule in the job as well: the output of the gs
        // mode, no count.
        let mut rolled = o.clone();
        rolled.rollback.softlight16_iso = true;
        let (back, _, back_counts) = ours_spent(&pdf, &rolled).expect("rollback");
        assert_eq!(plates_hash(&back), plates_hash(&gs_side));
        assert_eq!(back_counts, [0; ifpdf_blend::GS_ERRORS]);
    }
}

// ---------------------------------------------------------------- cases

/// t5 (scenes in `transparency/t5.rs`): `TK` set by `gs` inside a text object is ignored (ISO
/// 32000-2 §9.3.8), gs applies it at once. t5_def and t5_out match gs. t5_in and t5_after
/// render as t5_def, gs mode as gs. t5_mid renders as t5_def; gs leaves the page blank with a
/// complaint, which gs mode does not repeat.
fn tk_in_text() -> Vec<Case> {
    let def = t5::scene("t5_def");
    vec![
        case_pdf("t5_def", def.clone()),
        case_pdf("t5_out", t5::scene("t5_out")),
        case_pdf("t5_in", t5::scene("t5_in"))
            .standard_as_pdf("§9.3.8", def.clone())
            .gs_mode_as_gs(),
        case_pdf("t5_after", t5::scene("t5_after"))
            .standard_as_pdf("§9.3.8", def.clone())
            .gs_mode_as_gs(),
        case_pdf("t5_mid", t5::scene("t5_mid"))
            .standard_as_pdf("§9.3.8", def)
            .complaint(),
    ]
}

fn all() -> Vec<Case> {
    let mut cases = Vec::new();
    cases.extend(section15());
    cases.extend(enabling());
    cases.extend(page_groups());
    cases.extend(luminosity());
    cases.extend(family_modes());
    cases.extend(family_groups());
    cases.extend(family_masks());
    cases.extend(family_overprint());
    cases.extend(family_temp());
    cases.extend(fixed());
    cases.extend(family_softlight());
    cases.extend(review());
    cases.extend(standard());
    cases.extend(images());
    cases.extend(family_images());
    cases.extend(case1());
    cases.extend(case3());
    cases.extend(texts());
    cases.extend(strokes());
    cases.extend(text_strokes());
    cases.extend(shadings());
    cases.extend(mask_shadings());
    cases.extend(pattern_b_parts());
    cases.extend(gs_pattern_op());
    cases.extend(gs_pattern_cut());
    cases.extend(gs_double_paint());
    cases.extend(sixteen());
    cases.extend(section21());
    cases.extend(tk_in_text());
    for case in &mut cases {
        if let Some((_, kind, why)) = PSD_BY.iter().find(|(name, ..)| case.name == *name) {
            case.psd = Some(Expect::StandardBy(*kind, why));
        }
        if let Some((_, most, why)) = PSD_WITHIN.iter().find(|(name, ..)| case.name == *name) {
            case.psd = Some(Expect::Within(*most, why));
        }
        if let Some((_, eight)) = GLYPH_D0_GROUP_CASES
            .iter()
            .find(|(name, _)| case.name == *name)
        {
            let by = Expect::StandardRec("glyph_d0_group");
            if *eight {
                case.expect = by;
            }
            case.psd = Some(by);
            case.gs_mode = true;
        }
    }
    cases
}

/// The cases a Type 3 `d0` glyph shown at `/TK false` with no soft mask in force makes differ from
/// gs: the glyph is one elementary object (ISO 32000-2 9.3.8), its paints compose as a knockout
/// group (11.4.6), gs composes them one by one; by the standard with the record `glyph_d0_group` on
/// `psdcmyk16`, and on `tiffsep` too where the flag is set (the overlap composed once against gs's
/// twice); the gs mode opens no group and equals gs.
///
const GLYPH_D0_GROUP_CASES: &[(&str, bool)] = &[
    ("Т-d0-полосы-tk-false", true),
    ("Т-tk-false-d0", false),
    ("Т-изобр-в-глифе-tk-false", false),
    ("О-глиф-текст-d0-1-ca", false),
    ("О-глиф-текст-d0-1-op", false),
    ("21-О9-tk-false-05", false),
    ("21-О9-tk-false-03", false),
];

/// The reason of the `tiffsep` rows of [`GLYPH_D0_GROUP_CASES`] in [`BY_STANDARD_SAME`].
const GLYPH_D0_GROUP_SAME: &str = "the d0 glyph's knockout group at /TK false \
    with no soft mask records glyph_d0_group at every such glyph (an upper estimate); one part, or \
    parts that do not overlap, give at 8 bits the same as gs's paints one by one";

/// gs errors O8–O11: the twin is the same scene where gs acts by the standard.
///
/// - O8: the `TK` group of text with `op`: the twin is an explicit non-isolated knockout group with
///   the same text at `TK` false (gs composes it as Normal, by copying).
/// - O9: a Type 3 glyph without a cache (`c`, `d0`) with `op`: the twin is the same square as a
///   glyph with a cache (`a`, `d1`); at `TK` true also in an explicit knockout group (as O8).
/// - O10: a text stroke in a `TK` group at `op` ≠ `OP`: the twin is an explicit knockout group with
///   the text at `TK` false (without a `TK` group the stroke overprint is by `OP`).
/// - O11: a stroke under a state mask at `ca` ≠ `CA`: the twin is `ca` = `CA`.
fn section21() -> Vec<Case> {
    let mut cases = Vec::new();
    let page_box = || Some("[0 0 10 20]".to_string());
    let explicit = |items: Vec<Item>| {
        Item::Group(
            items,
            Group {
                knockout: true,
                bbox: page_box(),
                ..Group::default()
            },
        )
    };
    let square = |shows: &str, tk: Option<bool>| Text {
        shows: vec![shows.to_string()],
        tk,
        ..Text::default()
    };
    // O8.
    let backs = |k: usize| -> Vec<Item> {
        match k {
            0 => vec![fill(Col::SepA(180))],
            1 => vec![fill_with(C, |p| p.ca = Some("0.5".into()))],
            2 => vec![fill(Col::Cmyk([100, 50, 0, 30]))],
            _ => vec![
                fill(C),
                fill_with(Col::SepA(120), |p| p.ca = Some("0.6".into())),
            ],
        }
    };
    // On `tiffsep`: `Twin` is by the standard with a twin at both bit depths; `Match`: on this
    // input the standard and gs branches matched at 8 bits; `By`: the twin does not fit at 8 bits
    // (an explicit knockout group with `op` over a background with alpha < 1 itself differs from
    // gs within the tolerance: Cyan, 48 points at 72 ppi, real 0), by the standard without a twin
    // (R11).
    #[derive(Clone, Copy, PartialEq)]
    enum Eight {
        Match,
        Twin,
        By,
    }
    const BY8: &str = "the twin (an explicit knockout group with op over a background with alpha < 1) at 8 bits also differs from gs within the tolerance";
    let o8 = [
        (
            "m-opm1-05",
            0,
            Col::Cmyk([0, 255, 0, 0]),
            "0.5",
            "aa",
            Eight::Match,
        ),
        (
            "m-opm1-05-фон-05",
            1,
            Col::Cmyk([0, 255, 0, 0]),
            "0.5",
            "aa",
            Eight::By,
        ),
        (
            "смесь-opm1-03",
            2,
            Col::Cmyk([0, 200, 80, 0]),
            "0.3",
            "aa",
            Eight::Match,
        ),
        (
            "два-цвета",
            1,
            Col::Cmyk([0, 255, 0, 0]),
            "0.6",
            "a) Tj 0 0 1 0 k (a",
            Eight::By,
        ),
        (
            "два-цвета-плашка",
            3,
            Col::Cmyk([0, 255, 0, 0]),
            "0.4",
            "a) Tj 1 0 0 0 k (a",
            Eight::Twin,
        ),
    ];
    let expect =
        |c: Case, clause: &'static str, twin: &Scene, eight: Eight, kind: usize| match eight {
            Eight::Twin => c.standard_as(clause, twin).gs_mode_as_gs(),
            Eight::Match => c.standard_psd(clause, twin),
            Eight::By => c
                .standard_psd(clause, twin)
                .expect(Expect::StandardBy(kind, BY8)),
        };
    for (name, back, col, ca, shows, eight) in o8 {
        let opm = Some(1);
        let ink = |p: &mut Fill| {
            p.op = true;
            p.opm = opm;
            p.ca = Some(ca.into());
        };
        let mut items = backs(back);
        items.push(text(square(shows, None), col.clone(), ink));
        let mut twin = backs(back);
        twin.push(explicit(vec![text(square(shows, Some(false)), col, ink)]));
        cases.push(expect(
            case(format!("21-О8-{name}"), &on(items)),
            "§9.3.8 (O8: the TK group is Normal, alpha 1)",
            &on(twin),
            eight,
            7,
        ));
    }
    // O9.
    for (name, tk, back, ca, eight) in [
        ("tk-false-05", Some(false), 1, "0.5", Eight::Twin),
        ("tk-false-03", Some(false), 1, "0.3", Eight::Twin),
        ("tk-05", None, 1, "0.5", Eight::By),
        ("tk-07", None, 0, "0.7", Eight::Match),
    ] {
        let opm = Some(1);
        let ink = |p: &mut Fill| {
            p.op = true;
            p.opm = opm;
            p.ca = Some(ca.into());
        };
        let m = Col::Cmyk([0, 255, 0, 0]);
        let mut items = backs(back);
        items.push(text(square("cc", tk), m.clone(), ink));
        let mut twin = backs(back);
        if tk == Some(false) {
            twin.push(text(square("aa", tk), m, ink));
        } else {
            twin.push(explicit(vec![text(square("aa", Some(false)), m, ink)]));
        }
        cases.push(expect(
            case(format!("21-О9-{name}"), &on(items)),
            "§11.7.4.3–4 (О9: путь глифа Type 3 — элементарный объект)",
            &on(twin),
            eight,
            8,
        ));
    }
    // O10: a text stroke (`Tr` 1) in a `TK` group (`CA` ≠ 1).
    let bg = || stroke("0 0 200 40 re", "f", K, Some(C), "", "");
    let sans = |tk: Option<bool>| Text {
        face: Face::Sans,
        shows: vec!["HIH".into()],
        size: 30,
        render: 1,
        tk,
        tm: Some("1 0 0 1 4 10 Tm".into()),
        stroke: Some("2 w 0 0 0 1 K".into()),
        ..Text::default()
    };
    let wide = |items: Vec<Item>| {
        let mut sc = on(items);
        sc.size = Some((200, 40));
        sc
    };
    // The twin is `op` = `OP`: in an explicit knockout group without a `TK` group gs also takes the
    // text stroke overprint by `op` (a twin with `op` ≠ `OP` diverged from the standard).
    //
    for (name, keys, twin_keys, eight) in [
        (
            "OP-op-false",
            "/SA false /OP true /op false /OPM 1 /CA 0.5",
            "/SA false /OP true /op true /OPM 1 /CA 0.5",
            Eight::Twin,
        ),
        (
            "op-OP-false",
            "/SA false /OP false /op true /OPM 1 /CA 0.5",
            "/SA false /OP false /op false /OPM 1 /CA 0.5",
            Eight::Match,
        ),
    ] {
        let ink = |p: &mut Fill| p.extra = Some(keys.into());
        let twin_ink = |p: &mut Fill| p.extra = Some(twin_keys.into());
        let one = wide(vec![bg(), text(sans(None), M.clone(), ink)]);
        let twin = wide(vec![
            bg(),
            Item::Group(
                vec![text(sans(Some(false)), M.clone(), twin_ink)],
                Group {
                    knockout: true,
                    bbox: Some("[0 0 200 40]".into()),
                    ..Group::default()
                },
            ),
        ]);
        cases.push(expect(
            case(format!("21-О10-{name}"), &one),
            "Table 58 (O10: the stroke overprint is OP)",
            &twin,
            eight,
            9,
        ));
    }
    // Conditions of O7 (§21.4; the rollbacks R3): a group under a mask in a knockout parent. A
    // non-isolated parent, the group triangle (its extent is its circumscribed square) inside the
    // parent fill: gs does not write π into the alpha (no O7, 'matched' without a record); an
    // isolated parent, the group has α_G = 0 (`ca 0`) at shape 1: gs skips without a π record, by
    // §11.4.6 the group knocks out the fill below it, and its page is the twin, the backdrop alone.
    //
    for (name, isolated, small) in [
        ("неизол-родитель", false, true),
        ("пропуск-ca0", true, false),
    ] {
        let inner = if small {
            Item::Raw("0 0 0 1 k 2 2 m 8 2 l 2 8 l f".into())
        } else {
            fill_with(K, |p| p.ca = Some("0".into()))
        };
        let row = case(
            format!("21-О7-{name}"),
            &on(vec![
                fill(C),
                Item::Group(
                    vec![
                        fill_with(M, |p| p.ca = Some("0.6".into())),
                        Item::Mask(vec![fill(Col::Gray(128))], Mask::default()),
                        Item::Group(
                            vec![inner],
                            Group {
                                isolated: true,
                                ..Group::default()
                            },
                        ),
                    ],
                    Group {
                        isolated,
                        knockout: true,
                        ..Group::default()
                    },
                ),
            ]),
        );
        cases.push(if small {
            row
        } else {
            row.standard_as(
                "§11.4.6 (opacity 0 at shape 1 knocks out)",
                &on(vec![fill(C)]),
            )
            .gs_mode_as_gs()
        });
    }
    // O11: a stroke under a state mask (Luminosity 200).
    for (name, keys, twin_keys) in [
        ("CA-05-ca-1", "/CA 0.5 /ca 1", "/CA 0.5 /ca 0.5"),
        ("CA-1-ca-05", "/CA 1 /ca 0.5", "/CA 1 /ca 1"),
        ("CA-03-ca-08", "/CA 0.3 /ca 0.8", "/CA 0.3 /ca 0.3"),
    ] {
        let scene = |keys: &str| {
            on(vec![
                fill(C),
                Item::Mask(vec![fill(Col::Gray(200))], Mask::default()),
                stroke("2 2 6 6 re", "S", K, None, "2 w", keys),
            ])
        };
        cases.push(
            case(format!("21-О11-{name}"), &scene(keys))
                .standard_as(
                    "Table 58, §11.6.4.4 (O11: the stroke alpha is CA)",
                    &scene(twin_keys),
                )
                .gs_mode_as_gs(),
        );
    }
    cases
}

/// `psdcmyk16` cases with a tolerance ([`Expect::Within`]): name, the largest sample difference,
/// reason.
const PSD_WITHIN: &[(&str, u32, &str)] = &[
    ("ШМ-5-cmyk-rgb-вложенная", 16, NESTED_16),
    ("L5-31", 2, MASK_CMYK),
    ("L3-64", 2, MASK_CMYK),
    ("L5-64", 2, MASK_CMYK),
    ("L3-100", 2, MASK_CMYK),
    ("L5-100", 2, MASK_CMYK),
    ("L4-127", 2, MASK_CMYK),
    ("L5-127", 2, MASK_CMYK),
    ("L4-128", 2, MASK_CMYK),
    ("L5-128", 2, MASK_CMYK),
    ("L3-170", 2, MASK_CMYK),
    ("L5-170", 2, MASK_CMYK),
    ("L3-200", 2, MASK_CMYK),
    ("L5-200", 2, MASK_CMYK),
    ("L6-200", 2, MASK_CMYK),
    ("L4-230", 2, MASK_CMYK),
    ("L5-230", 2, MASK_CMYK),
    ("L4-255", 2, MASK_CMYK),
    ("L5-255", 2, MASK_CMYK),
    ("М-03", 1, MASK_CMYK),
    ("М-16", 1, MASK_CMYK),
    ("М-38", 1, MASK_CMYK),
    ("Ш-в-маске-ca", 2, MASK_CMYK),
    ("ШМ-5-cmyk-gray", 2, MASK_CMYK),
    ("ШМ-6-цвет-cmyk", 2, MASK_CMYK),
    ("ШМ-6-цвет-cmyk-cs-gray", 2, MASK_CMYK),
    ("ШМ-8-плашка", 2, MASK_CMYK),
    ("ШМ-8-плашка-только-в-маске", 2, MASK_CMYK),
    ("16-М2-в-маске-cmyk16", 2, MASK_CMYK),
    ("16-М2-в-маске-indexed8", 2, MASK_CMYK),
    ("16-М2-в-маске-sep8", 2, MASK_CMYK),
    ("16-М2-в-маске-sep16", 2, MASK_CMYK),
    ("16-М2-в-маске-devicen8", 2, MASK_CMYK),
    ("16-М2-в-маске-devicen16", 2, MASK_CMYK),
];

/// The nodes of the CMYK profile of the mask without corrections: the node's Y is the PostScript
/// formula, the difference from gs is the measured largest row shift.
///
const MASK_CMYK: &str = "the Δ of the mask are removed: Y of the node of the mask CMYK profile by the PostScript formula without corrections; the tolerance is a measurement";

/// The twin of a `/Matte` case holds its de-matted data at 8 bits; the engine de-mattes the case
/// unrounded. Half an 8-bit level in 16-bit units: 65535 / 255 / 2 = 128.5.
const DEMATTED_16: u32 = 129;
const DEMATTED_8BIT: &str = "the twin's de-matted data are rounded to 8 bits, the engine's are not; at most half an 8-bit level apart";

/// `tiffsep` cases with a tolerance at one resolution ([`Expect::Within`]): name, ppi, the largest
/// sample difference, reason. At the other ppi, the expectation of the case.
const TIFFSEP_WITHIN: &[(&str, u32, u32, &str)] = &[
    ("Ш-в-маске-ca", 300, 1, MASK_CMYK),
    ("Ш-в-маске-ca", 600, 1, MASK_CMYK),
    ("ШМ-8-плашка", 600, 1, MASK_CMYK),
    ("ШМ-8-плашка-только-в-маске", 600, 1, MASK_CMYK),
];

/// An RGB group nested in a CMYK group of a soft mask on `psdcmyk16`: the 16-bit compositor
/// converts nested buffers by the same links on 16-bit values; research 38 measured 8 bits only
/// (§9: 16 bits not established); the measured largest difference, 16 of 65535.
const NESTED_16: &str = "a nested RGB buffer into a nested CMYK mask group at 16 bits by the links of the internal mask profiles; gs at 16 bits is not established: the measured difference";

/// The rows of images under a soft mask that gs fits to whole pixels and the engine lays by the
/// pixel centres (ISO 32000-2, 10.7.4): names, device, ppi. They are [`Expect::StandardRec`]; the
/// gs mode keeps the fit and equals gs. The other rows of these cases equal gs by the standard
/// too.
const MASK_FIT_ROWS: &[(&[&str], Device, &[u32])] = &[
    (
        &[
            "Из-маска-состояния",
            "Из-маска-состояния-ca-multiply",
            "Из-16бит-в-маске",
            "Из-р-08",
        ],
        Device::Tiffsep,
        &[150, 300],
    ),
    (
        &[
            "Из-маска-состояния-ca",
            "Из-в-маске",
            "Из-в-маске-тонкое",
            "Из-р-22",
        ],
        Device::Tiffsep,
        &[150, 300, 600],
    ),
    (&MASK_FIT_GROUPS, Device::Tiffsep, &PPIS),
    (&MASK_FIT_GROUPS, Device::Psd16, &[72]),
    (
        &["Из-р-09", "Из-р-19", "Из-р-20", "Из-р-36"],
        Device::Tiffsep,
        &[300, 600],
    ),
    (
        &[
            "Из-р-06",
            "Из-р-14",
            "16-М2-в-маске-gray8",
            "16-М2-в-маске-gray16",
            "16-М2-в-маске-indexed8",
            "16-М2-в-маске-sep8",
            "16-М2-в-маске-sep16",
            "16-М2-в-маске-devicen8",
            "16-М2-smask16",
        ],
        Device::Tiffsep,
        &[300],
    ),
    (&MASK_FIT_OWN_ALL, Device::Tiffsep, &PPIS),
    (&MASK_FIT_OWN_ALL, Device::Psd16, &[72]),
    (&["Из-smask-16бит"], Device::Tiffsep, &[150, 300]),
    (&MASK_FIT_OWN_FRAC, Device::Tiffsep, &[150, 300, 600]),
];

const MASK_FIT_GROUPS: [&str; 3] = [
    "Из-форма-под-маской",
    "Из-mask-в-группе-под-маской-дробь",
    "Из-mask-в-группе-под-маской-поворот",
];

const MASK_FIT_OWN_ALL: [&str; 2] = ["Из-smask-тонкая-рамка", "Из-smask-ландшафт"];

const MASK_FIT_OWN_FRAC: [&str; 28] = [
    "Из-smask",
    "Из-smask-ca-multiply",
    "Из-smask-грубая",
    "Из-smask-тонкая",
    "Из-smask-1бит",
    "Из-smask-decode",
    "Из-matte-cmyk",
    "Из-smask-imagemask-false",
    "Из-matte-icc",
    "Из-matte-cmyk-k",
    "Из-matte-ca",
    "Из-matte-gray",
    "Из-matte-rgb",
    "Из-smask-op",
    "Из-в-маске-smask",
    "Из-smask-обтравка",
    "Из-группа-страницы-rgb",
    "Из-smask-под-маской",
    "Из-smask-и-mask",
    "Из-smask-и-ключ",
    "Из-smask-под-маской-и-заливка",
    "Из-matte-в-маске",
    "Из-matte-sep",
    "Из-р-05",
    "Из-р-10",
    "Из-р-12",
    "Из-р-18",
    "Из-р-27",
];

/// The largest sample difference of the plates (`None` means a different set of plates).
fn max_differ(a: &gsref::Rendered, b: &gsref::Rendered) -> Option<u32> {
    if (a.width, a.height) != (b.width, b.height) || a.plates.len() != b.plates.len() {
        return None;
    }
    let mut most = 0;
    for (p, q) in a.plates.iter().zip(&b.plates) {
        if p.name != q.name {
            return None;
        }
        let values = |s: &gsref::Samples| -> Vec<u32> {
            match s {
                gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
                gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
            }
        };
        for (x, y) in values(&p.ink).into_iter().zip(values(&q.ink)) {
            most = most.max(x.abs_diff(y));
        }
    }
    Some(most)
}

/// Former cases that fell into a gs 16-bit error on `psdcmyk16` without a twin by a
/// transformation: name, kind (O1 is 0 … O7 is 6), reason.
const PSD_BY: &[(&str, usize, &str)] = &[
    ("§15-MK10b", 1, MASK_OUTSIDE),
    ("§15-MK16c", 1, MASK_OUTSIDE),
    ("М-14", 1, MASK_OUTSIDE),
    ("М-23", 1, MASK_OUTSIDE),
    ("М-24", 1, MASK_OUTSIDE),
    ("М-25", 1, MASK_OUTSIDE),
    ("М-30", 1, MASK_OUTSIDE),
    ("М-32", 1, MASK_OUTSIDE),
    ("ТО-1-маска", 1, MASK_OUTSIDE),
    ("ТО-2-маска", 1, MASK_OUTSIDE),
    ("Гр-cs-1-0", 0, GRAY_BUFFER),
    ("Гр-cs-1-1", 0, GRAY_BUFFER),
    ("Гр-cs-1-2", 0, GRAY_BUFFER),
    ("Гр-р-cs-1-0", 0, GRAY_BUFFER),
    ("Гр-р-cs-1-1", 0, GRAY_BUFFER),
    ("Гр-р-cs-1-2", 0, GRAY_BUFFER),
    ("Из-matte-cmyk-k", 2, MATTE),
    ("Из-matte-ca", 2, MATTE),
    ("Из-р-28", 6, MASK_SKIP),
    ("Т-оп-ca", 7, TEXT_CO),
    ("Т-tk-оп-цвета", 7, TEXT_CO),
    ("ТО-1-OP-CA", 7, TEXT_CO),
];

const TEXT_CO: &str = "O8: the TK group of a text with op: gs composes it in CompatibleOverprint; at 8 bits on this input the branches matched, the twins are the cases 21-O8-*";

const MASK_OUTSIDE: &str = "О2: маска с /BC вне рамки группы маски; двойник с фоном маски \
     внутри рамки меняет рамку и содержимое сцены";
const GRAY_BUFFER: &str = "О1: группа /CS /DeviceGray без плашек на странице; двойник с \
     плашкой меняет набор пластин";
const MATTE: &str = "О3: краска изображения меньше /Matte в части каналов; двойник без /Matte \
     меняет и остальные каналы";
const MASK_SKIP: &str = "О7: изображение со своей /SMask и сдвигом в изолированной выбивающей \
     группе — gs пишет π на всём охвате; двойник без маски или сдвига \
     меняет охват";

/// A mask group with `/S /Foo`, without `/S`, with `/ColorSpace`; a page group without `/S`; Z7:
/// non-printable and hidden by the `/Highlight` layer, broken resource entries; DeviceRGB, CalRGB
/// and Lab with `op` over a spot colourant.
fn review() -> Vec<Case> {
    let mut cases = Vec::new();
    let masked = |mask: Mask, content: Col| Scene {
        items: vec![fill(C), Item::Mask(vec![fill(content)], mask), fill(K)],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case(
        "ВК-mask-foo",
        &masked(
            Mask {
                group_subtype: Some("Foo".into()),
                ..Mask::default()
            },
            Col::Gray(127),
        ),
    ));
    cases.push(case(
        "ВК-mask-no-s",
        &masked(
            Mask {
                group_subtype: Some("-".into()),
                ..Mask::default()
            },
            Col::Gray(127),
        ),
    ));
    cases.push(case(
        "ВК-mask-colorspace",
        &masked(
            Mask {
                cs: Some("/DeviceRGB".into()),
                color_space_key: true,
                ..Mask::default()
            },
            Col::Rgb([200, 30, 30]),
        ),
    ));
    let page = |subtype: &str| Scene {
        page: Some(Page {
            cs: Some("/DeviceRGB".into()),
            subtype: Some(subtype.into()),
            ..Page::default()
        }),
        items: vec![fill(K), fill_with(C, |p| p.ca = Some("0.5".into()))],
        enabler: false,
        ..Scene::default()
    };
    cases.push(case("ВК-page-no-s", &page("-")));
    // Z7: the feature only in an annotation: non-printable (`/F 0`) and hidden by a layer.
    let rgb = Some("/DeviceRGB");
    let highlight = |flags: u8, oc: &str| {
        format!(
            "<< /Type /Annot /Subtype /Highlight /Rect [1 1 9 9] /F {flags} \
             /QuadPoints [1 9 9 9 1 1 9 1] {oc} >>"
        )
        .into_bytes()
    };
    let mut sc = page_scene(rgb, "", vec![fill(K)]);
    sc.extra_objects = vec![highlight(0, "")];
    sc.extra_page = "/Annots [{0} 0 R]".into();
    cases.push(case("З7-highlight-noprint", &sc));
    let mut sc = page_scene(rgb, "", vec![fill(K)]);
    sc.extra_objects = vec![
        highlight(4, "/OC {1} 0 R"),
        b"<< /Type /OCG /Name (L) >>".to_vec(),
    ];
    sc.extra_page = "/Annots [{0} 0 R]".into();
    sc.extra_catalog = "/OCProperties << /OCGs [{1} 0 R] /D << /OFF [{1} 0 R] >> >>".into();
    cases.push(case("З7-highlight-hidden", &sc).draft());
    // Z7: broken resource entries during the §1 scan. gs complains about the missing objects but
    // draws as without them: a broken entry is not a feature and does not stop the scan.
    cases.push(
        case(
            "З7-broken-alone",
            &page_scene(rgb, "/A 999 0 R", vec![fill(K)]),
        )
        .complaint(),
    );
    cases.push(
        case(
            "З7-broken-then-sign",
            &page_scene(rgb, "/A 999 0 R /B 4 /G << /CA 0.5 >>", vec![fill(K)]),
        )
        .complaint(),
    );
    let mut sc = page_scene(rgb, "/B << /CA 0.5 >>", vec![fill(K)]);
    sc.extra_resources = "/Pattern << /P 999 0 R >> /Font 999 0 R".into();
    cases.push(case("З7-broken-categories", &sc).complaint());
    // DeviceRGB, CalRGB, Lab with `op` over a spot colourant in the compositor.
    for (name, col) in [
        ("ОП-rgb-плашка", Col::Rgb([200, 40, 90])),
        ("ОП-calrgb-плашка", Col::CalRgb([200, 40, 90])),
        ("ОП-lab-плашка", Col::Lab([60, 40, -20])),
    ] {
        let sc = Scene {
            items: vec![fill(Col::SepA(255)), fill_with(col, |p| p.op = true)],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(name, &sc));
    }
    cases
}

/// Fixed cases outside the families: Indexed and ICCBased under overprint in the compositor, masks
/// that gs does not build (the gs complaint is 'gs-repair').
fn fixed() -> Vec<Case> {
    let mut cases = Vec::new();
    // ICCBased with `op` in the compositor: the process colourants from the source, the spot
    // colourant is kept (table 149).
    //
    let icc = Col::Icc([200, 40, 90]);
    let sc = Scene {
        items: vec![
            fill(Col::SepA(255)),
            fill_with(icc.clone(), |p| p.op = true),
        ],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case("ОП-icc-плашка", &sc));
    let sc = Scene {
        items: vec![fill(C), fill_with(icc, |p| p.op = true)],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case("ОП-icc-без-плашек", &sc));
    // ICCBased without `op` over a spot colourant: the spot colourant is knocked out (§4).
    let sc = Scene {
        items: vec![fill(Col::SepA(255)), fill(Col::Icc([200, 40, 90]))],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case("ОП-icc-плашка-без-op", &sc));
    // Indexed over DeviceCMYK with `op` and OPM 0: all the process colourants of the base, as in
    // gs.
    let sc = Scene {
        items: vec![
            fill(C),
            fill_with(Col::Indexed(1), |p| {
                p.op = true;
                p.opm = Some(0);
            }),
        ],
        enabler: true,
        ..Scene::default()
    };
    cases.push(case("ОП-indexed-opm0", &sc));
    for (name, gs, with, _) in skipped_masks() {
        if gs {
            // A mask group without `/Group`: gs ignores the mask with an error; drawn as the draft
            // draws, a drawn kind.
            cases.push(case(format!("М-{name}"), &with).complaint());
        } else {
            //
            //
            cases.push(case(format!("М-{name}"), &with));
        }
    }
    cases
}

/// §15 in the notation of R15: S1–S155, O, MK, KN, KS, Q, Z, F, H (`scenes.tsv`).
fn section15() -> Vec<Case> {
    measured()
        .into_iter()
        .map(|(id, text, _)| {
            let c = case(format!("§15-{id}"), &scene::parse(&text));
            if softlight(&text) && !SOFTLIGHT16_SAME.contains(&id.as_str()) {
                c.on_psd(Expect::StandardBy(12, SOFTLIGHT16))
            } else {
                c
            }
        })
        .collect()
}

fn fill(col: Col) -> Item {
    Item::Fill(col, Fill::default())
}

fn fill_with(col: Col, f: impl FnOnce(&mut Fill)) -> Item {
    let mut p = Fill::default();
    f(&mut p);
    Item::Fill(col, p)
}

const K: Col = Col::Cmyk([0, 0, 0, 255]);
const C: Col = Col::Cmyk([255, 0, 0, 0]);
const M: Col = Col::Cmyk([0, 255, 0, 0]);
const X: Col = Col::Cmyk([51, 102, 153, 25]);
const K50: Col = Col::Cmyk([0, 0, 0, 127]);

/// A page with a group `/CS cs` and the feature `extra` in the resources, the content is `items`.
fn page_scene(cs: Option<&str>, gstates: &str, items: Vec<Item>) -> Scene {
    Scene {
        page: Some(Page {
            cs: cs.map(str::to_string),
            ..Page::default()
        }),
        items,
        enabler: false,
        extra_gstates: gstates.into(),
        ..Scene::default()
    }
}

/// A stream with the dictionary `dict` and the content `content`.
fn form_like(dict: &str, content: &str) -> Vec<u8> {
    let mut s = format!("<< {dict} /Length {} >>\nstream\n", content.len()).into_bytes();
    s.extend_from_slice(content.as_bytes());
    s.extend_from_slice(b"\nendstream");
    s
}

/// V1–V19 (§1) and the family VK: switching on by the resources.
fn enabling() -> Vec<Case> {
    let rgb = Some("/DeviceRGB");
    let v = |name: &str, gstates: &str| case(name, &page_scene(rgb, gstates, vec![fill(K)]));
    let mut cases = vec![
        v("V1", ""),
        v("V2", "/A << /CA 0.99 >>"),
        v("V3", "/A << /ca 0.999999 >>"),
        v("V4", "/A << /ca 1 >>"),
        v("V5a", "/A << /ca 1.5 >>"),
        v("V5b", "/A << /ca -1 >>"),
        v("V6a", "/A << /BM /Normal >>"),
        v("V6b", "/A << /BM /Compatible >>"),
        v("V7a", "/A << /BM /Multiply >>"),
        v("V7b", "/A << /BM /Foo >>"),
        v("V8", "/A << /BM [/Multiply] >>"),
        v("V9", "/A << /SMask /None >>"),
        v("V10a", "/A << /SMask /Foo >>"),
        v("V11a", "/A << /AIS true >>"),
        v("V11b", "/A << /TK false >>"),
        v("V11c", "/A << /OP true >>"),
        v("V17", "/A << >>"),
    ];
    // V12–V16: an image with `/SMask`, `/SMaskInData`, forms, patterns, Type 3.
    let with_xobject = |name: &str, body: &[u8]| {
        let mut sc = page_scene(rgb, "", vec![fill(K)]);
        sc.extra_xobjects = vec![("Q".into(), body.to_vec())];
        case(name, &sc)
    };
    let image = |dict: &str| {
        let mut s = format!(
            "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 {dict} /Length 1 >>\nstream\n"
        )
        .into_bytes();
        s.push(0);
        s.extend_from_slice(b"\nendstream");
        s
    };
    let form = |dict: &str, content: &str| {
        let mut s = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] {dict} /Length {} >>\nstream\n",
            content.len()
        )
        .into_bytes();
        s.extend_from_slice(content.as_bytes());
        s.extend_from_slice(b"\nendstream");
        s
    };
    cases.push(with_xobject("V12", &image("/SMask 4 0 R")));
    cases.push(with_xobject("V13a", &image("/SMaskInData 1")));
    cases.push(with_xobject("V13b", &image("/SMaskInData 0")));
    cases.push(with_xobject(
        "V14a",
        &form("/Group << /S /Transparency >>", ""),
    ));
    cases.push(with_xobject("V14b", &form("/Group << /S /Foo >>", "")));
    cases.push(with_xobject(
        "V15",
        &form("/Resources << /ExtGState << /G << /ca 0.5 >> >> >>", ""),
    ));
    cases.push(v("V10b", "/A << /SMask << /S /Luminosity /G 4 0 R >> >>"));
    // V16: a pattern with `ca` in the cell resources; a shading pattern with `/ExtGState`; Type 3
    // with `ca`.
    let with_resources = |name: &str, objects: Vec<Vec<u8>>, resources: &str, page: &str| {
        let mut sc = page_scene(rgb, "", vec![fill(K)]);
        sc.extra_objects = objects;
        sc.extra_resources = resources.into();
        sc.extra_page = page.into();
        case(name, &sc)
    };
    let tiling = form_like(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
         /Resources << /ExtGState << /G << /ca 0.5 >> >> >>",
        "",
    );
    cases.push(with_resources(
        "V16a",
        vec![tiling],
        "/Pattern << /P {0} 0 R >>",
        "",
    ));
    let shading = b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
        /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
        /C1 [1 0 0 0] /N 1 >> >> /ExtGState << /ca 0.5 >> >>"
        .to_vec();
    cases.push(with_resources(
        "V16b",
        vec![shading],
        "/Pattern << /P {0} 0 R >>",
        "",
    ));
    let type3 = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] \
        /FontMatrix [1 0 0 1 0 0] /CharProcs << >> /Encoding << /Differences [] >> \
        /FirstChar 0 /LastChar 0 /Widths [0] \
        /Resources << /ExtGState << /G << /ca 0.5 >> >> >> >>"
        .to_vec();
    cases.push(with_resources(
        "V16c",
        vec![type3],
        "/Font << /T3 {0} 0 R >>",
        "",
    ));
    // V18: a Square annotation with `/CA 0.5`, with `/BM /Multiply`; Highlight. V19: V18 without
    // printing the annotations: there is no feature.
    //
    //
    let annotation = |extra: &str| {
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [1 1 9 9] /F 4 {extra} \
             /AP << /N {{1}} 0 R >> >>"
        )
        .into_bytes()
    };
    let appearance = form_like(
        "/Type /XObject /Subtype /Form /BBox [1 1 9 9]",
        "0 0 1 rg 1 1 8 8 re f",
    );
    for (name, extra, subtype) in [
        ("V18a", "/CA 0.5", "Square"),
        ("V18b", "/BM /Multiply", "Square"),
        ("V18c", "", "Highlight"),
    ] {
        let body = String::from_utf8(annotation(extra))
            .unwrap()
            .replace("/Square", &format!("/{subtype}"));
        let case = with_resources(
            name,
            vec![body.into_bytes(), appearance.clone()],
            "",
            "/Annots [{0} 0 R]",
        );
        // `/BM` in every version, as in the page content; gs does not read it.
        cases.push(if name == "V18b" {
            let twin = Item::Raw("q /M gs 0 0 1 rg 1 1 8 8 re f Q".into());
            let twin = page_scene(rgb, "/M << /BM /Multiply >>", vec![fill(K), twin]);
            case.standard_as("ISO 32000-2 Table 166", &twin)
                .gs_mode_as_gs()
        } else {
            case
        });
    }
    cases.push(
        with_resources(
            "V19",
            vec![annotation("/CA 0.5"), appearance.clone()],
            "",
            "/Annots [{0} 0 R]",
        )
        .without_annotations(),
    );
    // VK: a page group and a mask with `/S /Foo`, without `/S`, `/ColorSpace`; the feature deeper.
    let pg = |name: &str, page: Page, gstates: &str| {
        let sc = Scene {
            page: Some(page),
            items: vec![fill(K), fill_with(C, |p| p.ca = Some("0.5".into()))],
            enabler: false,
            extra_gstates: gstates.into(),
            ..Scene::default()
        };
        case(name, &sc)
    };
    cases.push(pg(
        "ВК-page-foo",
        Page {
            cs: Some("/DeviceRGB".into()),
            subtype: Some("Foo".into()),
            ..Page::default()
        },
        "",
    ));
    cases.push(pg(
        "ВК-page-colorspace",
        Page {
            cs: Some("/DeviceRGB".into()),
            color_space_key: true,
            ..Page::default()
        },
        "",
    ));
    cases.push(pg(
        "ВК-page-gray-knockout",
        Page {
            cs: Some("/DeviceGray".into()),
            knockout: true,
            ..Page::default()
        },
        "",
    ));
    cases.push(pg(
        "ВК-page-none-unused",
        Page::default(),
        "/U << /ca 0.3 >>",
    ));
    cases.push(pg(
        "ВК-page-cmyk",
        Page {
            cs: Some("/DeviceCMYK".into()),
            ..Page::default()
        },
        "",
    ));
    // A form with a group `/S /Foo` defines no transparency group (Table 94): drawn as the form
    // without `/Group`, the state kept, with the `pdf.by_standard` note: gs composites such a
    // form as a group. On tiffsep the output equals gs ([`BY_STANDARD_SAME`]); on psdcmyk16 gs
    // departs from the twin, the same form without `/Group` (the dictionary blanked, measure
    // `p3_formfoo`).
    let foreign = Scene {
        items: vec![
            fill(C),
            Item::Group(
                vec![fill(M)],
                Group {
                    isolated: true,
                    ca: Some("0.5".into()),
                    subtype: Some("Foo".into()),
                    ..Group::default()
                },
            ),
        ],
        enabler: true,
        ..Scene::default()
    };
    let pdf = scene::pdf(&foreign);
    let group: &[u8] = b"/Group << /S /Foo /I true >>";
    let at = pdf.windows(group.len()).position(|w| w == group);
    let mut twin = pdf.clone();
    if let Some(at) = at {
        twin[at..at + group.len()].fill(b' ');
    }
    assert_ne!(twin, pdf, "the /S /Foo form case: no /Group to blank");
    let mut form_foo = case_pdf("ВК-form-foo", pdf);
    form_foo.psd = Some(Expect::StandardAs("Table 94"));
    form_foo.twin = Some(twin);
    cases.push(form_foo);
    // The feature in the resources of a form without a group.
    for (i, gstate) in ["/ca 0.25", "/CA 0.4", "/BM /Screen", "/SMask /X"]
        .iter()
        .enumerate()
    {
        let sc = page_scene(rgb, "", vec![fill(X)]);
        let mut sc = sc;
        sc.extra_xobjects = vec![(
            "Q".into(),
            form(
                &format!("/Resources << /ExtGState << /G << {gstate} >> >> >>"),
                "",
            ),
        )];
        cases.push(case(format!("ВК-deep-{i}"), &sc));
    }
    cases
}

/// P1–P6 (§11, §12), G1–G4 (§2.5).
fn page_groups() -> Vec<Case> {
    let mut cases = Vec::new();
    for (cs, label) in [
        (Some("/DeviceRGB"), "rgb"),
        (Some("/DeviceGray"), "gray"),
        (Some("/DeviceCMYK"), "cmyk"),
        (None, "none"),
    ] {
        for (col, cname) in [(K, "K"), (C, "C"), (K50, "K50"), (X, "X")] {
            cases.push(case(
                format!("P-{label}-{cname}"),
                &page_scene(cs, "/A << /ca 0.99 >>", vec![fill(col)]),
            ));
        }
    }
    for (col, cname) in [(K, "K"), (C, "C")] {
        cases.push(case(
            format!("P6-{cname}"),
            &page_scene(Some("/DeviceRGB"), "", vec![fill(col)]),
        ));
    }
    let g = |isolated: bool, cs: &str, inner: Col, pre: Vec<Item>| {
        let mut items = pre;
        items.push(Item::Group(
            vec![fill(inner)],
            Group {
                isolated,
                cs: Some(cs.into()),
                ..Group::default()
            },
        ));
        Scene {
            items,
            enabler: true,
            ..Scene::default()
        }
    };
    let c50 = || vec![fill_with(C, |p| p.ca = Some("0.5".into()))];
    cases.push(case("G1", &g(true, "/DeviceRGB", K, c50())));
    cases.push(case("G2", &g(false, "/DeviceRGB", K, c50())));
    cases.push(case("G3", &g(true, "/DeviceGray", C, vec![])));
    cases.push(case("G4", &g(true, "/DeviceCMYK", C, vec![])));
    cases
}

/// L1–L8 (§8.3): ramps in a mask by fills, an object K 100 %.
fn luminosity() -> Vec<Case> {
    let mut cases = Vec::new();
    let steps = [0u8, 31, 64, 100, 127, 128, 170, 200, 230, 255];
    for &v in &steps {
        let ramps: Vec<(String, Col, Option<&str>)> = vec![
            (format!("L1-{v}"), Col::Gray(v), Some("/DeviceGray")),
            (format!("L2-{v}"), Col::Gray(v), None),
            (
                format!("L3-{v}"),
                Col::Cmyk([v, 0, 0, 0]),
                Some("/DeviceCMYK"),
            ),
            (
                format!("L4-{v}"),
                Col::Cmyk([0, v, 0, 0]),
                Some("/DeviceCMYK"),
            ),
            (
                format!("L5-{v}"),
                Col::Cmyk([0, 0, v, 0]),
                Some("/DeviceCMYK"),
            ),
            (format!("L6-{v}"), Col::Cmyk([0, 0, 0, v]), None),
            (format!("L7r-{v}"), Col::Rgb([v, 0, 0]), Some("/DeviceRGB")),
            (format!("L7g-{v}"), Col::Rgb([0, v, 0]), Some("/DeviceRGB")),
            (format!("L7b-{v}"), Col::Rgb([0, 0, v]), Some("/DeviceRGB")),
            (format!("L8-{v}"), Col::Rgb([v, v, v]), Some("/DeviceRGB")),
        ];
        for (name, col, cs) in ramps {
            let sc = Scene {
                items: vec![
                    Item::Mask(
                        vec![fill(col)],
                        Mask {
                            cs: cs.map(str::to_string),
                            ..Mask::default()
                        },
                    ),
                    fill(K),
                ],
                enabler: true,
                ..Scene::default()
            };
            cases.push(case(name, &sc));
        }
    }
    cases
}

/// The family generator (the seeds are in the names of the family functions).
struct Lcg2(u64);

impl Lcg2 {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn byte(&mut self) -> u8 {
        self.below(256) as u8
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }

    fn ca(&mut self) -> String {
        format!("{:.3}", self.below(1001) as f64 / 1000.0)
    }

    fn cmyk(&mut self) -> Col {
        Col::Cmyk([self.byte(), self.byte(), self.byte(), self.byte()])
    }

    fn color(&mut self, spots: bool) -> Col {
        match self.below(if spots { 5 } else { 2 }) {
            0 | 1 => self.cmyk(),
            2 => Col::SepA(self.byte()),
            3 => Col::SepB(self.byte()),
            _ => Col::N([
                self.byte(),
                self.byte(),
                self.byte(),
                self.byte(),
                self.byte(),
                self.byte(),
            ]),
        }
    }
}

const MODES: [&str; 15] = [
    "Normal",
    "Multiply",
    "Screen",
    "Overlay",
    "HardLight",
    "ColorDodge",
    "ColorBurn",
    "Darken",
    "Lighten",
    "Difference",
    "Exclusion",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
];

/// R: modes: 15 modes on CMYK and spot colourants, `ca`, `AIS`; non-separable ones at the
/// thresholds; `/BM` as an array. Seed 4001.
fn family_modes() -> Vec<Case> {
    let mut rng = Lcg2(4001);
    let mut cases = Vec::new();
    for (i, mode) in MODES.iter().enumerate() {
        for spots in [false, true] {
            let back = rng.color(spots);
            let top = rng.color(spots);
            let ca = if rng.below(2) == 0 {
                None
            } else {
                Some(rng.ca())
            };
            let ais = rng.below(4) == 0;
            let sc = Scene {
                items: vec![
                    fill(back),
                    fill_with(top, |p| {
                        p.mode = Some(mode.to_string());
                        p.ca = ca;
                        p.ais = ais;
                    }),
                ],
                enabler: true,
                ..Scene::default()
            };
            cases.push(case(format!("Р-{i:02}-{}", u8::from(spots)), &sc));
        }
    }
    // Non-separable at the SetLum/SetSat thresholds: grays and near grays.
    for (i, mode) in ["Hue", "Saturation", "Color", "Luminosity"]
        .iter()
        .enumerate()
    {
        for k in 0..2u8 {
            let v = 120 + k * 7;
            let sc = Scene {
                items: vec![
                    fill(Col::Cmyk([v, v, v.wrapping_add(1), 0])),
                    fill_with(Col::Cmyk([v + 3, v, v, 10]), |p| {
                        p.mode = Some(mode.to_string())
                    }),
                ],
                enabler: true,
                ..Scene::default()
            };
            cases.push(case(format!("Р-sep-{i}-{k}"), &sc));
        }
    }
    // `/BM` as an array with the compositor switched on.
    for (i, array) in ["[/Multiply]", "[/Foo /Screen]", "[/Foo]", "[]"]
        .iter()
        .enumerate()
    {
        let sc = Scene {
            items: vec![
                fill(C),
                fill_with(M, |p| p.mode_array = Some(array.to_string())),
            ],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(format!("Р-array-{i}"), &sc));
    }
    cases
}

/// A random group of depth up to `depth`.
fn random_group(rng: &mut Lcg2, depth: u32, spots: bool) -> Item {
    let mut items = Vec::new();
    for _ in 0..1 + rng.below(2) {
        if depth > 0 && rng.below(3) == 0 {
            items.push(random_group(rng, depth - 1, spots));
        } else {
            let col = rng.color(spots);
            let ca = if rng.below(2) == 0 {
                None
            } else {
                Some(rng.ca())
            };
            let mode = if rng.below(3) == 0 {
                Some(rng.pick(&MODES).to_string())
            } else {
                None
            };
            items.push(fill_with(col, |p| {
                p.ca = ca;
                p.mode = mode;
            }));
        }
    }
    let ca = if rng.below(2) == 0 {
        None
    } else {
        Some(rng.ca())
    };
    let mode = if rng.below(3) == 0 {
        Some(rng.pick(&MODES).to_string())
    } else {
        None
    };
    Item::Group(
        items,
        Group {
            isolated: rng.below(2) == 0,
            knockout: rng.below(3) == 0,
            ca,
            mode,
            ..Group::default()
        },
    )
}

/// Gr: groups: nesting up to 4, `I`/`K`, `ca`, modes, spot colourants, `/CS` by Z3, a page group
/// with `/K`.
fn family_groups() -> Vec<Case> {
    let mut cases = groups_seeded(4002, "Гр");
    cases.extend(groups_seeded(0x5120_D1FF, "Гр-р"));
    cases
}

fn groups_seeded(seed: u64, prefix: &str) -> Vec<Case> {
    let mut rng = Lcg2(seed);
    let mut cases = Vec::new();
    for i in 0..32 {
        let spots = i % 3 == 0;
        let back = rng.color(spots);
        let page = match i % 8 {
            0 => Some(Page {
                knockout: true,
                ..Page::default()
            }),
            1 => Some(Page::default()),
            _ => None,
        };
        let sc = Scene {
            page,
            items: vec![fill(back), random_group(&mut rng, 3, spots)],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(format!("{prefix}-{i:02}"), &sc));
    }
    // The `/CS` of groups by Z3: RGB, Gray, CMYK isolated with `ca` and modes.
    for (i, cs) in ["/DeviceRGB", "/DeviceGray", "/DeviceCMYK"]
        .iter()
        .enumerate()
    {
        for k in 0..3 {
            let mode = MODES[(i * 3 + k) % MODES.len()].to_string();
            let sc = Scene {
                items: vec![
                    fill(rng.cmyk()),
                    Item::Group(
                        vec![
                            fill(rng.cmyk()),
                            fill_with(Col::Rgb([rng.byte(), rng.byte(), rng.byte()]), |p| {
                                p.ca = Some("0.6".into());
                                p.mode = Some(mode);
                            }),
                        ],
                        Group {
                            isolated: true,
                            ca: Some("0.7".into()),
                            cs: Some(cs.to_string()),
                            ..Group::default()
                        },
                    ),
                ],
                enabler: true,
                ..Scene::default()
            };
            cases.push(case(format!("{prefix}-cs-{i}-{k}"), &sc));
        }
    }
    cases
}

/// M: masks: Alpha and Luminosity, `/BC`, `/TR` (types 0, 2, 3, 4), a frame, a mask on a form
/// group, nested, content CMYK, RGB, Gray, Separation. Seed 4003.
fn family_masks() -> Vec<Case> {
    let mut rng = Lcg2(4003);
    let mut cases = Vec::new();
    let trs = [
        Tr::None,
        Tr::Identity,
        Tr::Square,
        Tr::Invert,
        Tr::Sampled,
        Tr::Stitched,
        Tr::Calculator,
    ];
    for i in 0..40 {
        let content = match i % 5 {
            0 => Col::Gray(rng.byte()),
            1 => rng.cmyk(),
            2 => Col::Rgb([rng.byte(), rng.byte(), rng.byte()]),
            3 => Col::SepA(rng.byte()),
            _ => Col::Gray(rng.byte()),
        };
        let cs = match i % 5 {
            0 | 4 => Some("/DeviceGray"),
            1 | 3 => Some("/DeviceCMYK"),
            _ => Some("/DeviceRGB"),
        };
        let alpha = i % 7 == 0;
        let bc = if !alpha && rng.below(3) == 0 {
            match cs {
                Some("/DeviceGray") => vec![rng.ca()],
                Some("/DeviceRGB") => vec![rng.ca(), rng.ca(), rng.ca()],
                _ => vec![rng.ca(), rng.ca(), rng.ca(), rng.ca()],
            }
        } else {
            Vec::new()
        };
        let mask = Mask {
            alpha,
            bc,
            tr: *rng.pick(&trs),
            out: rng.below(4) == 0,
            cs: cs.map(str::to_string),
            no_group: false,
            group_subtype: None,
            color_space_key: false,
            extra: None,
        };
        let inner_ca = if rng.below(3) == 0 {
            Some(rng.ca())
        } else {
            None
        };
        let mut mask_items = vec![fill_with(content, |p| p.ca = inner_ca)];
        if i % 9 == 0 {
            // A nested mask in a mask group.
            mask_items.insert(
                0,
                Item::Mask(vec![fill(Col::Gray(rng.byte()))], Mask::default()),
            );
        }
        let object = if i % 4 == 0 {
            Item::Group(
                vec![
                    fill(rng.cmyk()),
                    fill_with(rng.cmyk(), |p| p.ca = Some("0.5".into())),
                ],
                Group {
                    isolated: rng.below(2) == 0,
                    ca: Some(rng.ca()),
                    ..Group::default()
                },
            )
        } else {
            fill_with(rng.cmyk(), |p| {
                if rng.below(2) == 0 {
                    p.ca = Some(rng.ca());
                }
            })
        };
        let sc = Scene {
            items: vec![fill(rng.cmyk()), Item::Mask(mask_items, mask), object],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(format!("М-{i:02}"), &sc));
    }
    cases
}

/// OP: overprint: §9 × OPM × modes × spot colourants (DeviceCMYK, DeviceGray, Separation, DeviceN).
/// Seed 4004.
fn family_overprint() -> Vec<Case> {
    let mut rng = Lcg2(4004);
    let mut cases = Vec::new();
    for i in 0..28 {
        let spots = i % 2 == 0;
        let back = rng.color(spots);
        let top = match i % 4 {
            0 => rng.color(true),
            1 => rng.cmyk(),
            2 => Col::Cmyk([rng.byte(), 0, rng.byte(), 0]),
            _ => Col::Gray(rng.byte()),
        };
        let mode = if i % 3 == 0 {
            Some(rng.pick(&MODES).to_string())
        } else {
            None
        };
        let ca = if rng.below(2) == 0 {
            None
        } else {
            Some(rng.ca())
        };
        let opm = (rng.below(2)) as u8;
        let sc = Scene {
            items: vec![
                fill(back),
                fill_with(top, |p| {
                    p.op = true;
                    p.opm = Some(opm);
                    p.mode = mode;
                    p.ca = ca;
                }),
            ],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(format!("ОП-{i:02}"), &sc));
    }
    cases
}

/// The clause of the rows whose mask gs loses at a `Q`: by the standard it stays in the state.
/// The twin sets the mask anew after that `Q`.
const MASK_AFTER_Q: &str = "§8.4.2, §11.6.4.3";

/// VG: temporary groups: an object under a mask (paths and fills; `B`, shading, text, image: step
/// 5). Seed 4005.
fn family_temp() -> Vec<Case> {
    let mut rng = Lcg2(4005);
    let mut cases = Vec::new();
    for i in 0..20 {
        let mode = if i % 2 == 0 {
            None
        } else {
            Some(rng.pick(&MODES).to_string())
        };
        let ca = Some(rng.ca());
        let op = i % 5 == 0;
        let back = fill(rng.color(i % 3 == 0));
        let mask = Item::Mask(vec![fill(Col::Gray(rng.byte()))], Mask::default());
        let under = fill_with(rng.color(i % 3 == 0), |p| {
            p.ca = ca;
            p.mode = mode;
            p.op = op;
            p.opm = op.then_some(1);
        });
        let last = fill_with(rng.cmyk(), |p| p.ca = Some("0.5".into()));
        let scene = |items: Vec<Item>| Scene {
            items,
            enabler: true,
            ..Scene::default()
        };
        // A mask taken deeper than the `gs` level: after `Q` gs paints `last` without the mask
        // (rule 2).
        let sc = scene(vec![
            back.clone(),
            mask.clone(),
            under.clone(),
            last.clone(),
        ]);
        let twin = scene(vec![back, mask.clone(), under, mask, last]);
        cases.push(
            case(format!("ВГ-{i:02}"), &sc)
                .standard_as(MASK_AFTER_Q, &twin)
                .gs_mode_as_gs(),
        );
    }
    cases
}

/// By the standard against gs (the decision of 2026-11-29): each has a twin that gs draws by
/// the standard.
fn standard() -> Vec<Case> {
    let mut cases = Vec::new();
    // 1. Indexed over DeviceCMYK with `op` and OPM 1 in the compositor: by tables 148–149, all the
    //    process colourants of the base, OPM 1 has no effect; gs 10.08.0 draws otherwise. The twin
    //    is the same colour in DeviceCMYK with OPM 0: gs draws all the process ones (O3). With OPM
    //    0 gs matches the standard: `OP-indexed-opm0`.
    for (name, opm, ca) in [
        ("СТ-indexed-opm1", 1, None),
        ("СТ-indexed-opm1-ca", 1, Some("0.5")),
    ] {
        let sc = Scene {
            items: vec![
                fill(C),
                fill_with(Col::Indexed(1), |p| {
                    p.op = true;
                    p.opm = Some(opm);
                    p.ca = ca.map(str::to_string);
                }),
            ],
            enabler: true,
            ..Scene::default()
        };
        let twin = Scene {
            items: vec![
                fill(C),
                fill_with(M, |p| {
                    p.op = true;
                    p.opm = Some(0);
                    p.ca = ca.map(str::to_string);
                }),
            ],
            enabler: true,
            ..Scene::default()
        };
        cases.push(case(name, &sc).standard_as("§11.7.4.3, Table 148–149", &twin));
    }
    // 2. `/BM` as an array without other features: by the standard, blending (§11.3.5); gs does not
    //    switch on the compositor. The twin is the same mode by name.
    let array = Scene {
        items: vec![
            fill(C),
            fill_with(M, |p| p.mode_array = Some("[/Multiply]".into())),
        ],
        enabler: false,
        ..Scene::default()
    };
    let named = Scene {
        items: vec![fill(C), fill_with(M, |p| p.mode = Some("Multiply".into()))],
        enabler: false,
        ..Scene::default()
    };
    cases.push(case("СТ-bm-array", &array).standard_as("§11.3.5", &named));
    cases
}

/// The new 16-bit cases: twins of the gs errors O1–O4 (R4), the OPM 1 threshold (R6), images M1,
/// M2 and in the gray of the mask, `AIS` in knockout groups (M3), the state 'after the mask' in a
/// knockout group with `/SMask /None` and without. The cases O1–O4 are 'matched' on `tiffsep`
/// (16-bit errors only), on `psdcmyk16` by the standard with a twin and the gs mode = gs.
///
///
fn sixteen() -> Vec<Case> {
    let mut cases = Vec::new();
    let with = |items: Vec<Item>, f: &dyn Fn(&mut Scene)| {
        let mut sc = on(items);
        f(&mut sc);
        sc
    };
    // O1m: a gray mask buffer (`/BC [1]`, no spot colourants) with a mode other than Normal; the
    // twin is Normal.
    for (mode, ca, v) in [
        ("Multiply", "0.5", 115),
        ("Multiply", "0.3", 179),
        ("Multiply", "0.8", 200),
        ("Darken", "0.5", 51),
        ("Darken", "0.8", 115),
    ] {
        let masked = |mode: &str| {
            on(vec![
                Item::Mask(
                    vec![fill_with(Col::Gray(v), |p| {
                        p.mode = Some(mode.into());
                        p.ca = Some(ca.into());
                    })],
                    Mask {
                        bc: vec!["1".into()],
                        ..Mask::default()
                    },
                ),
                fill(K),
            ])
        };
        cases.push(
            case(format!("16-О1м-{mode}-{ca}-{v}"), &masked(mode)).standard_psd(
                "§11.3.6 (O1: the gray buffer of the mask)",
                &masked("Normal"),
            ),
        );
    }
    // O1p: a non-isolated group in a mask (Normal with the plane of the group alpha); the twin is
    // the same fill without a wrapper.
    for (ca, v) in [("0.5", 115), ("0.3", 179), ("0.8", 51)] {
        let content = || fill_with(Col::Gray(v), |p| p.ca = Some(ca.into()));
        let masked = |wrap: bool| {
            let inner = if wrap {
                Item::Group(vec![content()], Group::default())
            } else {
                content()
            };
            on(vec![
                Item::Mask(
                    vec![inner],
                    Mask {
                        bc: vec!["1".into()],
                        ..Mask::default()
                    },
                ),
                fill(K),
            ])
        };
        cases.push(
            case(format!("16-О1п-{ca}-{v}"), &masked(true)).standard_psd(
                "§11.3.6 (O1: the gray buffer of the mask, a group in the mask)",
                &masked(false),
            ),
        );
    }
    // O1g: an isolated group `/CS /DeviceGray` on a page without spot colourants (M5); the twin is
    // an unused `/Separation` in the page resources.
    for (mode, ca) in [
        ("Multiply", "0.5"),
        ("Screen", "0.3"),
        ("Darken", "0.7"),
        ("Multiply", "0.2"),
        ("Darken", "0.25"),
    ] {
        let items = || {
            vec![Item::Group(
                vec![
                    fill(Col::Gray(128)),
                    fill_with(Col::Gray(77), |p| {
                        p.mode = Some(mode.into());
                        p.ca = Some(ca.into());
                    }),
                ],
                Group {
                    isolated: true,
                    cs: Some("/DeviceGray".into()),
                    ..Group::default()
                },
            )]
        };
        let twin = with(items(), &|sc| {
            sc.extra_spaces = "/CSY [/Separation /SpotX /DeviceCMYK << /FunctionType 2 \
                               /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>]"
                .into();
        });
        cases.push(
            case(format!("16-О1г-{mode}-{ca}"), &on(items()))
                .standard_psd("§11.3.6 (O1: a gray group without spot colourants)", &twin),
        );
    }
    // O2: a mask on the left part of a tile, the sample point outside the frame; the twin is a
    // frame over the whole tile with the same content (GB at which ⌊·⌋ = ⌊·+½⌋).
    let trs = [("id", Tr::None), ("x2", Tr::Square), ("inv", Tr::Invert)];
    let mut o2 = Vec::new();
    for gb in [None, Some("0.2"), Some("0.75"), Some("1")] {
        for (tr_name, tr) in trs {
            o2.push((false, gb, tr_name, tr));
        }
    }
    for (tr_name, tr) in trs {
        o2.push((true, None, tr_name, tr));
    }
    for (alpha, gb, tr_name, tr) in o2 {
        let masked = |out: bool| {
            on(vec![
                Item::Mask(
                    vec![Item::Raw("0.6 g 0 0 3 10 re f".into())],
                    Mask {
                        alpha,
                        bc: gb.map(|g| vec![g.to_string()]).unwrap_or_default(),
                        tr,
                        out,
                        cs: Some("/DeviceGray".into()),
                        ..Mask::default()
                    },
                ),
                fill(K),
            ])
        };
        let kind = if alpha { "Alpha" } else { "Lum" };
        cases.push(
            case(
                format!("16-О2-{kind}-bc{}-{tr_name}", gb.unwrap_or("-")),
                &masked(true),
            )
            .standard_psd("§11.6.5.2 (O2: the mask outside the frame)", &masked(false)),
        );
    }
    // O3: an image K 128 with `/SMask` and `/Matte [0 0 0 1]` (c′ < m → 0 by the standard) on a
    // page with a group; the twin is K 0 without `/Matte`.
    let matted = |k: u8, matte: Option<&str>| Scene {
        page: Some(Page::default()),
        items: vec![image(Img {
            space: Some(ImgSpace::Cmyk),
            width: 16,
            height: 1,
            bits: 8,
            data: [0, 0, 0, k].repeat(16),
            smask: Some(Smask {
                width: 16,
                height: 1,
                bits: 8,
                data: (0..16).map(|i| 1 + 7 * i).collect(),
                matte: matte.map(str::to_string),
                ..Smask::default()
            }),
            ..Img::default()
        })],
        enabler: true,
        ..Scene::default()
    };
    cases.push(
        case("16-О3-matte", &matted(128, Some("[0 0 0 1]")))
            .standard_psd("§11.6.5.3 (О3: /Matte при c′ < m)", &matted(0, None)),
    );
    // O4: CMYK OPM 1 (t, 0, 0, 0) over a semi-transparent backing; the twin is DeviceN `[/Cyan
    // /SpotX]` (t, 0). `SpotX` on both pages is a fill with tone 0 outside the point.
    let spaces = "/CSY [/Separation /SpotX /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                  /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] \
                  /CSZ [/DeviceN [/Cyan /SpotX] /DeviceCMYK {0} 0 R]";
    let program = "{pop 0.5 mul 0 0 0}";
    let tint = format!(
        "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length {} >>\n\
         stream\n{program}\nendstream",
        program.len()
    );
    for (t, ca, bca) in [
        ("0.5", "0.7", "0.5"),
        ("0.6", "0.3", "0.25"),
        ("1", "0.7", "0.25"),
        ("0.5", "0.3", "0.5"),
    ] {
        let page = |twin: bool| {
            let object = if twin {
                format!("/CSZ cs {t} 0 scn")
            } else {
                format!("{t} 0 0 0 k")
            };
            Scene {
                items: vec![
                    Item::Raw("q /CSY cs 0 scn 9 19 1 1 re f Q".into()),
                    fill_with(Col::Cmyk([77, 153, 102, 51]), |p| p.ca = Some(bca.into())),
                    Item::Raw(format!("q /Eo gs {object} 1 1 8 8 re f Q")),
                ],
                enabler: true,
                extra_gstates: format!("/Eo << /ca {ca} /op true /OP true /OPM 1 >>"),
                extra_spaces: spaces.into(),
                extra_objects: vec![tint.clone().into_bytes()],
                ..Scene::default()
            }
        };
        cases.push(
            case(format!("16-О4-{t}-{ca}-{bca}"), &page(false))
                .standard_psd("§11.7.4.2–3 (O4: undrawn channels)", &page(true)),
        );
    }
    // The OPM 1 threshold (R6): a backing C 100 %, an OPM 1 object C = t under the compositor. At t
    // ≤ 0.5/255 gs does not draw the component; by the standard (§8.6.7, §11.7.4.3) it is drawn, at
    // both bit depths, without the gs mode; the twin is OPM 0. Above the threshold, 'matched'.
    for t in ["0.001", "0.0019", "0.00196", "0.002", "0.003"] {
        let page = |opm: u8| Scene {
            items: vec![
                fill(C),
                Item::Raw(format!("q /Ep gs {t} 0 0 0 k 1 1 8 8 re f Q")),
            ],
            enabler: true,
            extra_gstates: format!("/Ep << /op true /OP true /OPM {opm} >>"),
            ..Scene::default()
        };
        let c = case(format!("16-OPM1-{t}"), &page(1));
        cases.push(if ["0.002", "0.003"].contains(&t) {
            c
        } else {
            c.standard_as("§8.6.7, §11.7.4.3 (the OPM 1 threshold)", &page(0))
        });
    }
    // M1: 16-bit images under the compositor (`ca` 0.5).
    for (name, space) in [
        ("gray", ImgSpace::Gray),
        ("rgb", ImgSpace::Rgb),
        ("cmyk", ImgSpace::Cmyk),
    ] {
        let data = pattern(
            8 * 2 * space.components() * 2,
            60 + space.components() as u32,
        );
        cases.push(case(
            format!("16-М1-{name}"),
            &on(vec![
                fill(C),
                image_with(
                    Img {
                        bits: 16,
                        data,
                        ..img(space, 8, 2, 0)
                    },
                    |p| p.ca = Some("0.5".into()),
                ),
            ]),
        ));
    }
    // M2: `/SMask` with 16-bit samples; images in a Luminosity mask group: gray 8 and 16 bits (M2),
    // RGB and CMYK 8 and 16 bits (M2g), Indexed, Lab, Separation, DeviceN (the rule is a colour
    // conversion, as for a fill; the comparison with gs).
    cases.push(case(
        "16-М2-smask16",
        &on(vec![
            fill(C),
            image(Img {
                smask: Some(Smask {
                    width: 8,
                    height: 2,
                    bits: 16,
                    data: pattern(8 * 2 * 2, 71),
                    ..Smask::default()
                }),
                ..img(ImgSpace::Cmyk, 8, 2, 70)
            }),
        ]),
    ));
    for (name, space, bits) in [
        ("gray8", ImgSpace::Gray, 8),
        ("gray16", ImgSpace::Gray, 16),
        ("rgb8", ImgSpace::Rgb, 8),
        ("rgb16", ImgSpace::Rgb, 16),
        ("cmyk8", ImgSpace::Cmyk, 8),
        ("cmyk16", ImgSpace::Cmyk, 16),
        ("indexed8", ImgSpace::Indexed, 8),
        ("sep8", ImgSpace::SepA, 8),
        ("sep16", ImgSpace::SepA, 16),
        ("devicen8", ImgSpace::SpotsAb, 8),
        ("devicen16", ImgSpace::SpotsAb, 16),
    ] {
        let seed = 80 + cases.len() as u32;
        let n = 8 * 2 * space.components() * usize::from(bits / 8);
        let mut data = pattern(n, seed);
        if space == ImgSpace::Indexed {
            data.iter_mut().for_each(|x| *x %= 4);
        }
        let mut c = case(
            format!("16-М2-в-маске-{name}"),
            &on(vec![
                fill(C),
                Item::Mask(
                    vec![image(Img {
                        bits,
                        data,
                        ..img(space, 8, 2, 0)
                    })],
                    Mask::default(),
                ),
                fill(K),
            ]),
        );
        // RGB, CMYK and DeviceN 16 bits in a mask at 8 bits differ from gs (a gap of the 8-bit
        // engine): only `psdcmyk16`. Lab in a mask differs at both bit depths: no cases.
        //
        c.sixteen_only = matches!(name, "rgb8" | "rgb16" | "cmyk8" | "cmyk16" | "devicen16");
        cases.push(c);
    }
    // M3: a fractional shape (`AIS`) in knockout groups.
    for (name, text) in [
        ("стр-K-0.5", "page[K]; f(C); g[g[f(M); I AIS ca 0.5]; I K]"),
        ("стр-K-0.3", "page[K]; f(C); g[g[f(M); I AIS ca 0.3]; ¬I K]"),
        ("стр-0.5", "page[]; f(C); g[g[f(M); I AIS ca 0.5]; I K]"),
        ("стр-0.3", "page[]; f(C); g[g[f(M); I AIS ca 0.3]; ¬I K]"),
        (
            "вложенные-0.5",
            "page[K]; f(C); g[g[f(M); I K AIS ca 0.5]; K]",
        ),
        (
            "вложенные-0.7",
            "page[K]; f(C); g[g[f(M); ¬I K AIS ca 0.7]; K]",
        ),
    ] {
        cases.push(case(format!("16-М3-{name}"), &scene::parse(text)));
    }
    // The state 'after the mask' (N3, the rule `after_mask`): a mask, then objects in a knockout
    // group: without `/SMask /None`, with it, and a mask under `q … Q` with `/SMask /None` after
    // `Q` and without it (gs clears the state only by `/SMask /None`).
    let mask = || {
        Item::Mask(
            vec![fill_with(Col::Gray(215), |p| p.ca = Some("0.9".into()))],
            Mask::default(),
        )
    };
    let knockout = |inner: Vec<Item>| {
        on(vec![
            fill(M),
            Item::Group(
                inner,
                Group {
                    knockout: true,
                    ..Group::default()
                },
            ),
        ])
    };
    let c_half = || fill_with(C, |p| p.ca = Some("0.5".into()));
    let y_burn = || {
        fill_with(Col::Cmyk([0, 0, 255, 0]), |p| {
            p.mode = Some("ColorBurn".into())
        })
    };
    let y_half = || fill_with(Col::Cmyk([0, 0, 255, 0]), |p| p.ca = Some("0.5".into()));
    let after: [(&str, Vec<Item>); 6] = [
        ("маска", vec![mask(), c_half(), y_burn()]),
        ("маска-none", vec![mask(), c_half(), Item::NoMask, y_burn()]),
        (
            "маска-q",
            vec![
                Item::Raw("q".into()),
                mask(),
                c_half(),
                Item::Raw("Q".into()),
                y_burn(),
            ],
        ),
        (
            "маска-q-none",
            vec![
                Item::Raw("q".into()),
                mask(),
                c_half(),
                Item::Raw("Q".into()),
                Item::NoMask,
                y_burn(),
            ],
        ),
        ("маска-normal", vec![mask(), c_half(), y_half()]),
        (
            "маска-q-none-normal",
            vec![
                Item::Raw("q".into()),
                mask(),
                c_half(),
                Item::Raw("Q".into()),
                Item::NoMask,
                y_half(),
            ],
        ),
    ];
    for (name, inner) in after {
        let c = case(format!("16-после-{name}"), &knockout(inner.clone()));
        // gs loses the mask at the `Q` of `c_half`, by the standard the last object lies under it
        // (`y_burn` paints nothing over magenta: [`MASK_AFTER_Q_SAME`]).
        cases.push(
            if let ("маска-normal", [set, under, last]) = (name, &inner[..]) {
                let twin = vec![set.clone(), under.clone(), set.clone(), last.clone()];
                c.standard_as(MASK_AFTER_Q, &knockout(twin)).gs_mode_as_gs()
            } else {
                c
            },
        );
    }
    cases
}

/// A3, a relation: an unused `/ca 0.99` on a page without a group with CMYK fills without
/// overprint: the same plates as without it (a compositor in colourant = the direct path).
#[test]
fn unused_alpha_is_invisible() {
    for ppi in [72, 300] {
        let items = || vec![fill(C), fill(X), fill(K50)];
        let with = Scene {
            items: items(),
            enabler: true,
            ..Scene::default()
        };
        let without = Scene {
            items: items(),
            enabler: false,
            ..Scene::default()
        };
        let a = ours(&scene::pdf(&with), &common::gs_options(ppi))
            .unwrap()
            .0;
        let b = ours(&scene::pdf(&without), &common::gs_options(ppi))
            .unwrap()
            .0;
        assert_eq!(plates_hash(&a), plates_hash(&b), "{ppi} ppi");
    }
}

/// A7: two renders and a render in four threads give the same hashes and the same work.
#[test]
fn deterministic() {
    let cases: Vec<Case> = section15().into_iter().take(40).collect();
    let run = |c: &Case| {
        let doc = open(&c.pdf);
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &common::gs_options(150))
            .map(|r| (plates_hash(&to_gsref(&r.plates)), r.spent))
            .map_err(|e| e.to_string())
    };
    let first: Vec<_> = cases.iter().map(run).collect();
    let second: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = cases
            .chunks(10)
            .map(|chunk| s.spawn(move || chunk.iter().map(run).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    assert_eq!(first, second);
}

/// A 16-bit render of 20 cases of A5 (the families of step 6 with masks, knockout, overprint,
/// `/Matte`): three repeats in a row and a parallel run in 8 threads give the same plate hashes
/// and the same `Spent` (with the count of O1–O11).
#[test]
fn deterministic16() {
    let cases: Vec<Case> = sixteen().into_iter().step_by(3).take(20).collect();
    assert_eq!(cases.len(), 20);
    let run = |c: &Case| {
        let doc = open(&c.pdf);
        let page = doc.page(1).unwrap().unwrap();
        let mut options = common::gs_options(72);
        options.bits = Bits::Sixteen;
        render(&doc, &page, &options)
            .map(|r| (plates_hash(&to_gsref(&r.plates)), r.spent))
            .map_err(|e| e.to_string())
    };
    let first: Vec<_> = cases.iter().map(run).collect();
    for _ in 0..2 {
        let again: Vec<_> = cases.iter().map(run).collect();
        assert_eq!(first, again, "repeat");
    }
    let parallel: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = cases
            .chunks(cases.len().div_ceil(8))
            .map(|chunk| s.spawn(move || chunk.iter().map(run).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    assert_eq!(first, parallel, "parallel run");
    assert!(first.iter().all(Result::is_ok), "{first:?}");
}

/// The plates are given as 8-bit planes of the buffer (output in place, R4).
#[test]
fn plates_are_eight_bit() {
    let doc = open(&scene::pdf(&scene::parse("f(C); f(M, ca 0.5)")));
    let page = doc.page(1).unwrap().unwrap();
    let r = render(&doc, &page, &common::gs_options(72)).unwrap();
    assert!(
        r.plates
            .planes
            .iter()
            .all(|p| matches!(p.samples, Samples::U8(_)))
    );
}

/// A rollback: a rule, a flag, a case.
type Row = (&'static str, fn(&mut ifpdf_render::Rollback), &'static str);

/// Render rollbacks: with the rule switched off the case hash at 72 ppi is not equal to the file
/// hash (the gs reference or the own by the standard), without gs.
#[test]
fn rollbacks() {
    let file = read_file();
    let cases = all();
    let rows: [Row; 6] = [
        (
            "switching on by resources → by what is drawn",
            |r| r.by_drawn = true,
            "V2",
        ),
        (
            "/BM массивом — не признак → признак",
            |r| r.array_sign = true,
            "V8",
        ),
        (
            "/CS неизолированной игнорируется → действует",
            |r| r.nonisolated_space = true,
            "G2",
        ),
        (
            "under a mask: the group alpha → the object alpha",
            |r| r.mask_object_alpha = true,
            "§15-MK12",
        ),
        (
            "ICCBased with op: the spot colourant is kept → knocked out",
            |r| r.process_no_overprint = true,
            "ОП-icc-плашка",
        ),
        (
            "TK text: a knockout group → without it",
            |r| r.no_text_group = true,
            "Т-tk-перекрытие",
        ),
    ];
    let mut bad = Vec::new();
    for (rule, set, name) in rows {
        let case = cases.iter().find(|c| c.name == name).expect(name);
        let key = format!("{name}\ttiffsep\t72");
        let (_, _, want) = file
            .get(&key)
            .unwrap_or_else(|| panic!("{key}: no row; {HINT}"));
        let mut options = common::gs_options(72);
        // The gs rule of the page group `/CS` (only with transparency in the
        // resources), else a page group turns the compositor on by itself and hides the
        // rollbacks of the compositor decision (V2).
        options.color_gs = ifpdf_render::ColorGs::NONE.with(ColorKind::PageCs);
        set(&mut options.rollback);
        let got = ours(&case.pdf, &options).map(|(r, _)| plates_hash(&r));
        match got {
            Ok(hash) if hash != *want => {}
            other => bad.push(format!(
                "{rule} ({name}): rollback is not caught: {other:?}"
            )),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A stand rollback by names (`PDFE_STAND_ROLLBACK`): an empty string and empty names mean no
/// rollback; an unknown name is an error with it; the name of a task flag sets it.
#[test]
fn stand_rollback_names() {
    for empty in ["", " ", ",", " , "] {
        let rollback = ifpdf_render::Rollback::from_stand(empty).unwrap();
        assert_eq!(rollback, ifpdf_render::Rollback::default());
        assert!(rollback.stand_names().is_empty());
    }
    let error = ifpdf_render::Rollback::from_stand("нет_такого").unwrap_err();
    assert!(error.contains("'нет_такого'"), "{error}");
    let error =
        ifpdf_render::Rollback::from_stand("pattern_b_stroke_alone,нет_такого").unwrap_err();
    assert!(error.contains("'нет_такого'"), "{error}");
    // R1: a field name sets its flag.
    let rollback = ifpdf_render::Rollback::from_stand(" pattern_b_stroke_alone ,").unwrap();
    assert_eq!(
        rollback,
        ifpdf_render::Rollback {
            pattern_b_stroke_alone: true,
            ..ifpdf_render::Rollback::default()
        }
    );
    assert_eq!(rollback.stand_names(), ["pattern_b_stroke_alone"]);
    // R2: the gs mode flag.
    let rollback = ifpdf_render::Rollback::from_stand("gs_pattern_keeps_op").unwrap();
    assert_eq!(
        rollback,
        ifpdf_render::Rollback {
            gs_pattern_keeps_op: true,
            ..ifpdf_render::Rollback::default()
        }
    );
    assert_eq!(rollback.stand_names(), ["gs_pattern_keeps_op"]);
    // R3.
    let rollback = ifpdf_render::Rollback::from_stand("gs_pattern_uncut").unwrap();
    assert_eq!(
        rollback,
        ifpdf_render::Rollback {
            gs_pattern_uncut: true,
            ..ifpdf_render::Rollback::default()
        }
    );
    assert_eq!(rollback.stand_names(), ["gs_pattern_uncut"]);
    // R4.
    let rollback = ifpdf_render::Rollback::from_stand("gs_single_paint").unwrap();
    assert_eq!(
        rollback,
        ifpdf_render::Rollback {
            gs_single_paint: true,
            ..ifpdf_render::Rollback::default()
        }
    );
    assert_eq!(rollback.stand_names(), ["gs_single_paint"]);
}

/// The stand gate: [`ifpdf_render::gs_mode_gate`] in the standard mode: a `pdf.by_standard` record
/// of a kind outside [`ifpdf_render::GS_MODE_RECORDS`] does not open the gate; a thin stroke by
/// the standard is the kind `stroke`; each record of the list is given by the render on its own
/// case (and the list of cases covers the whole list of kinds).
///
#[test]
fn gs_mode_gate_kinds() {
    let cases = all();
    let named = |name: &str| {
        cases
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("{name}"))
            .pdf
            .clone()
    };
    let gate = |pdf: &[u8], ppi: u32| {
        let doc = open(pdf);
        let page = doc.page(1).expect("page 1").expect("page");
        let r = render(&doc, &page, &common::gs_options(ppi)).expect("render");
        let records = r
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_color::BY_STANDARD)
            .count();
        (ifpdf_render::gs_mode_gate(&r), records)
    };
    // A record of a kind without a gs-mode rule (M4 with spot colourants): no gate.
    let (open_gate, records) = gate(&named("Из-оп-режим-плашка-icc-Luminosity"), 72);
    assert!(records > 0, "expected a pdf.by_standard record");
    assert_eq!(open_gate, (0, vec![]));
    // A thin stroke by the standard without records of the list.
    let ((count, kinds), _) = gate(&thin_pattern_b(true), 72);
    assert!(count > 0, "expected a stroke count");
    assert_eq!(kinds, ["stroke"]);
    // What the standard draws and gs does not, and in the gs mode none of it.
    let by_standard = |pdf: &[u8], kind: &str| {
        let ((count, kinds), _) = gate(pdf, 72);
        assert!(count > 0, "{kind}");
        assert_eq!(kinds, [kind]);
        let doc = open(pdf);
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = common::gs_options(72);
        let notes = render(&doc, &page, &options).expect("render").warnings;
        options.gs_mode = true;
        let gs = render(&doc, &page, &options).expect("render");
        assert_eq!(ifpdf_render::gs_mode_gate(&gs), (0, vec![]), "{kind}");
        notes
    };
    // A line with `/SA true` as thick as it is wide.
    let mut line = Pdf::new("0 0 60 40", "/Sa gs 1 w 10 5 m 10 35 l S");
    line.resources = "/ExtGState << /Sa << /SA true >> >>".into();
    let notes = by_standard(&line.bytes(), "stroke");
    assert!(notes.iter().any(|w| w.text.contains("10.7.5, a line")));
    // A page of k + ½ pixels: the row at its top.
    by_standard(&Pdf::new("0 0 60 100.5", "0 0 60 101 re f").bytes(), "fill");
    // A rectangle without a width at a whole pixel.
    by_standard(&Pdf::new("0 0 60 40", "10 10 0 20 re f").bytes(), "fill");
    // Each record of the list on its own case.
    //
    let own: &[(&str, &str)] = &[
        ("image_smask_op_space", "Из-р-31"),
        ("image_smask_op_mode", "С1-main-own-A-op-mul"),
        ("image_state_mask_op", "Из-р-09"),
        ("image_mask_fit", "Из-форма-под-маской"),
        ("pattern_group", "Б-op-normal-ca"),
        ("pattern_mask_cut", "Б-срез-маска-multiply"),
        ("double_paint", "Б-двойной-две"),
        ("glyph_d0_group", "Т-d0-полосы-tk-false"),
    ];
    let listed: Vec<&str> = ifpdf_render::GS_MODE_RECORDS
        .iter()
        .map(|r| r.code)
        .collect();
    let mut covered: Vec<&str> = own.iter().map(|(code, _)| *code).collect();
    // Tiling patterns: TT 1 outside the constant-step mode at a fractional step (`BBox` 5.3 × 10.3,
    // step 10.3, 72 ppi; the scenes are in `tests/tiling.rs`).
    covered.push("tiling_tt1_spacing");
    let mut tiling = Pdf::new("0 0 200 100", "/Pattern cs /P scn 0 0 200 100 re f");
    tiling.resources = "/Pattern << /P 5 0 R >>".into();
    tiling.objects.push(stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5.3 10.3] \
         /XStep 10.3 /YStep 10.3 /Resources << >>",
        b"1 0 0 0 k 0 0 3 3 re f",
    ));
    let ((count, kinds), _) = gate(&tiling.bytes(), 72);
    assert!(
        count > 0 && kinds.contains(&"tiling_tt1_spacing"),
        "tiling pattern: expected the kind tiling_tt1_spacing, got {count} {kinds:?}"
    );
    // Tiling patterns under the compositor: the tile overlap at `ca 0.5` of the fill, the pattern
    // resources empty (`tiling_overlap_alpha`) and with `ca 0.5` (`tiling_inherit_alpha`); the
    // scenes are in `tests/tiling.rs`, `ALPHA_RECORDS`.
    for (code, res) in [
        ("tiling_overlap_alpha", ""),
        ("tiling_inherit_alpha", "/ExtGState << /U << /ca 0.5 >> >>"),
    ] {
        covered.push(code);
        let mut alpha = Pdf::new("0 0 200 100", "/S gs /Pattern cs /P scn 0 0 200 100 re f");
        alpha.resources = "/Pattern << /P 5 0 R >> /ExtGState << /S << /ca 0.5 >> >>".into();
        alpha.objects.push(stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 30 10] \
                 /XStep 20 /YStep 20 /Resources << {res} >>"
            ),
            b"1 0 0 0 k 0 0 30 10 re f",
        ));
        let ((count, kinds), _) = gate(&alpha.bytes(), 72);
        assert!(
            count > 0 && kinds.contains(&code),
            "tiling pattern: expected the kind {code}, got {count} {kinds:?}"
        );
    }
    // An image with a `/Mask` stream in a tiling pattern cell; the scenes are in
    // `tests/tiling.rs`, `images_of_a_cell_under_a_mask_around_the_pattern`.
    covered.push("image_cell_fit");
    let mut cell = Pdf::new("0 0 200 100", "/Pattern cs /P scn 0 0 200 100 re f");
    cell.resources = "/Pattern << /P 5 0 R >>".into();
    cell.objects.push(stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] \
         /XStep 20 /YStep 20 /Resources << /XObject << /I 6 0 R >> >>",
        b"q 12.6 0 0 12.6 3.3 3.3 cm /I Do Q",
    ));
    cell.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 3 /Height 3 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Mask 7 0 R",
        &[0, 37, 74, 91, 128, 165, 182, 219, 0],
    ));
    cell.objects.push(stream(
        "/Type /XObject /Subtype /Image /ImageMask true /Width 8 /Height 8 /BitsPerComponent 1",
        &[0xB5, 0x6A, 0xD3, 0x2C, 0x97, 0x5E, 0x69, 0xF0],
    ));
    let ((count, kinds), _) = gate(&cell.bytes(), 72);
    assert!(
        count > 0 && kinds.contains(&"image_cell_fit"),
        "tiling pattern: expected the kind image_cell_fit, got {count} {kinds:?}"
    );
    // A stencil mask of one sample on the page itself; the scenes are in
    // `tests/standard/image.rs`, `images_paint_the_centres_they_cover`.
    covered.push("image_centres");
    let mut centres = Pdf::new("0 0 20 20", "q 12.2 0 0 12.2 3.6 3.6 cm /I Do Q");
    centres.resources = "/XObject << /I 5 0 R >>".into();
    centres.objects.push(stream(
        "/Type /XObject /Subtype /Image /ImageMask true /Width 1 /Height 1 /BitsPerComponent 1",
        &[0],
    ));
    let ((count, kinds), _) = gate(&centres.bytes(), 72);
    assert!(
        count > 0 && kinds.contains(&"image_centres"),
        "image_centres: expected kind, got {count} {kinds:?}"
    );
    // Stroke after `/SMask` missing `/G` with `CA != ca`.
    covered.push("mask_no_g_stroke_ca");
    let mut nog = Pdf::new("0 0 16 16", "/GS gs 0 1 0 0 K 4 w 2 8 m 14 8 l S");
    nog.resources =
        "/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity >> /CA 0.5 /ca 1 >> >>".into();
    let ((count, kinds), _) = gate(&nog.bytes(), 72);
    assert!(
        count > 0 && kinds.contains(&"mask_no_g_stroke_ca"),
        "mask_no_g_stroke_ca: expected kind, got {count} {kinds:?}"
    );
    // Isolated group with only `ca 0` fill inside a knockout group at `ca 0.5`.
    covered.push("ko_iso_zero");
    let mut ko_zero = Pdf::new("0 0 16 16", "1 0 0 0 k 0 0 16 16 re f /FmK Do");
    ko_zero.resources = "/XObject << /FmK 5 0 R >>".into();
    ko_zero.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 16] /Group << /S /Transparency /K true >> \
         /Resources << /XObject << /FmI 6 0 R >> /ExtGState << /A5 << /ca 0.5 >> >> >>",
        b"0 1 0 0 k 2 2 12 12 re f /A5 gs /FmI Do",
    ));
    ko_zero.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 16] /Group << /S /Transparency /I true >> \
         /Resources << /ExtGState << /A0 << /ca 0 >> >> >>",
        b"0 0 1 0 k /A0 gs 4 4 8 8 re f",
    ));
    let ((count, kinds), _) = gate(&ko_zero.bytes(), 72);
    assert!(
        count > 0 && kinds.contains(&"ko_iso_zero"),
        "ko_iso_zero: expected kind, got {count} {kinds:?}"
    );
    // A mask used under `q … Q`, then by an object after the `Q`.
    covered.push("mask_after_q");
    let mut after_q = Pdf::new(
        "0 0 16 16",
        "/GS gs q 1 0 0 0 k 2 2 4 12 re f Q 0 1 0 0 k 8 2 6 12 re f",
    );
    after_q.resources =
        "/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >> >>".into();
    after_q.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 16] \
         /Group << /S /Transparency /CS /DeviceGray >>",
        b"0.5 g 0 0 16 16 re f",
    ));
    let ((count, kinds), _) = gate(&after_q.bytes(), 72);
    assert!(
        count > 0 && kinds.contains(&"mask_after_q"),
        "mask_after_q: expected kind, got {count} {kinds:?}"
    );
    // The text of a field without `/AP`, an empty `/C` and the flag Invisible; the scenes are in
    // `tests/annots.rs`, `field_rows`.
    let field = "/Subtype /Widget /FT /Tx /T (a) /F 4 /DA (/H 24 Tf 0 0 1 rg) /DR << /Font << /H << \
                 /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> >> >>";
    for (code, keys) in [
        ("own_unmarked", format!("{field} /V <92>")),
        (
            "own_comb",
            format!("{field} /V (Hy) /Ff 16777216 /MaxLen 5 /Q 1"),
        ),
        ("own_mk_r", format!("{field} /V (Hy) /MK << /R 270 >>")),
        (
            "link_c_empty",
            "/Subtype /Link /F 4 /C [] /AP << /N 5 0 R >>".into(),
        ),
        ("invisible", "/Subtype /Foo /F 5 /AP << /N 5 0 R >>".into()),
    ] {
        covered.push(code);
        let mut annotated = Pdf::new("0 0 200 100", "");
        annotated.page.push_str(&format!(
            " /Annots [<< /Type /Annot /Rect [10 10 190 90] {keys} >>]"
        ));
        annotated.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 180 80]",
            b"1 0 0 0 k 0 0 90 40 re f",
        ));
        let ((count, kinds), _) = gate(&annotated.bytes(), 72);
        assert!(
            count > 0 && kinds.contains(&code),
            "{code}: expected kind, got {count} {kinds:?}"
        );
    }
    // A `Link` without `/AP` whose frame gs draws solid and square.
    for (code, keys) in [
        ("link_underline", "/BS << /S /U /W 2 >> /C [1 0 0]"),
        ("link_rounded", "/Border [10 6 2]"),
    ] {
        covered.push(code);
        let mut link = Pdf::new("0 0 60 40", "");
        link.page.push_str(" /Annots [5 0 R]");
        link.objects.push(
            format!("<< /Type /Annot /Subtype /Link /Rect [10 10 50 30] /F 4 {keys} >>")
                .into_bytes(),
        );
        let ((count, kinds), _) = gate(&link.bytes(), 72);
        assert!(
            count > 0 && kinds.contains(&code),
            "{code}: expected kind, got {count} {kinds:?}"
        );
    }
    // What gs neither applies nor composes the page for.
    for (code, states, annotation) in [
        ("annotation_blend", "", "/C [1 0 0] /BM /Multiply"),
        ("annotation_composes", "", "/AP << /N 5 0 R >>"),
        ("content_composes", "/A 99 0 R /G << /ca 0.5 >>", "/F 2"),
        ("blend_array", "/G << /BM [/Multiply] >>", "/F 2"),
        ("far_chain", "/G 6 0 R", "/F 2"),
    ] {
        covered.push(code);
        let mut composed = Pdf::new("0 0 60 40", "/G gs 0 1 0 0 k 5 5 20 20 re f");
        composed.resources = format!("/ExtGState << {states} >>");
        composed.page.push_str(&format!(
            " /Annots [<< /Type /Annot /Subtype /Square /Rect [10 10 50 30] /F 4 {annotation} >>]"
        ));
        composed.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Group << /S /Transparency /I true >>",
            b"1 0 0 0 k 0 0 9 9 re f",
        ));
        let chain = [&b"7 0 R"[..], b"8 0 R", b"<< /ca 0.5 >>"];
        composed.objects.extend(chain.map(<[u8]>::to_vec));
        let ((count, kinds), _) = gate(&composed.bytes(), 72);
        assert!(
            count > 0 && kinds.contains(&code),
            "{code}: expected kind, got {count} {kinds:?}"
        );
    }
    // A pattern colour at the start of a cell of the same object (scene t6s in `tests/tiling.rs`):
    // the kind `pattern_nested` is by the count `Spent::pattern_nested`, a record with a number is
    // not in the list.
    let mut nested = Pdf::new("0 0 100 100", "1 0 0 0 k /F0 Do");
    nested.resources = "/XObject << /F0 5 0 R >>".into();
    let form = |res: &str, content: &[u8]| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {res} >>"),
            content,
        )
    };
    nested.objects.push(form(
        "/Pattern << /P 7 0 R >> /XObject << /Fm 6 0 R >>",
        b"/Pattern cs /P scn /Fm Do",
    ));
    nested.objects.push(form(
        "/Pattern << /P 7 0 R >>",
        b"/Pattern cs /P scn 0 0 100 100 re f",
    ));
    nested.objects.push(stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] \
         /XStep 10 /YStep 10 /Resources << >>",
        b"0 0 5 5 re f",
    ));
    let doc = open(&nested.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let r = render(&doc, &page, &common::gs_options(72)).expect("render");
    assert!(r.spent.pattern_nested > 0, "expected the count T6");
    assert_eq!(
        ifpdf_render::gs_mode_gate(&r),
        (r.spent.pattern_nested, vec!["pattern_nested"])
    );
    // `TK` set by `gs` inside a text object (scene t5_in): kind `tk_in_text` by the
    // count `Spent::tk_in_text`, like `pattern_nested`.
    let doc = open(&t5::scene("t5_in"));
    let page = doc.page(1).expect("page 1").expect("page");
    let r = render(&doc, &page, &common::gs_options(72)).expect("render");
    assert!(r.spent.tk_in_text > 0, "expected the T4 count");
    assert_eq!(
        ifpdf_render::gs_mode_gate(&r),
        (r.spent.tk_in_text, vec!["tk_in_text"])
    );
    assert_eq!(listed, covered, "each kind of the list has its own case");
    for (code, name) in own {
        let ((count, kinds), _) = gate(&named(name), 72);
        assert!(
            count > 0 && kinds.contains(code),
            "{name}: expected the kind {code}, got {count} {kinds:?}"
        );
    }
}

/// Each is inside a group with `ca` and `/BM` and inside a group of another mask; the twin is the
/// same scene without this mask.
///
///
///
fn skipped_masks() -> Vec<(String, bool, Scene, Scene)> {
    let white = || vec![fill(Col::Gray(255))];
    let broken = [
        (
            "без-group",
            true,
            Mask {
                no_group: true,
                ..Mask::default()
            },
        ),
        (
            "cie",
            false,
            Mask {
                cs: Some("[/CalGray << /WhitePoint [0.9505 1 1.089] >>]".into()),
                ..Mask::default()
            },
        ),
    ];
    let mut out = Vec::new();
    for (name, gs, mask) in broken {
        let in_group = |with: bool| {
            let mut inner = Vec::new();
            if with {
                inner.push(Item::Mask(white(), mask.clone()));
            }
            inner.push(fill_with(M, |p| p.ca = Some("0.6".into())));
            Scene {
                items: vec![
                    fill(C),
                    Item::Group(
                        inner,
                        Group {
                            ca: Some("0.5".into()),
                            mode: Some("Multiply".into()),
                            ..Group::default()
                        },
                    ),
                    fill_with(K50, |p| p.ca = Some("0.3".into())),
                ],
                enabler: true,
                ..Scene::default()
            }
        };
        out.push((
            format!("группа-{name}"),
            gs,
            in_group(true),
            in_group(false),
        ));
        let in_mask = |with: bool| {
            let mut inner = Vec::new();
            if with {
                inner.push(Item::Mask(white(), mask.clone()));
            }
            inner.push(fill(Col::Gray(128)));
            Scene {
                items: vec![fill(C), Item::Mask(inner, Mask::default()), fill(K)],
                enabler: true,
                ..Scene::default()
            }
        };
        out.push((format!("маска-{name}"), gs, in_mask(true), in_mask(false)));
    }
    out
}

/// A skipped mask does not touch the outer area: the 'draft' of a scene with it equals the render
/// of the twin without it (leaving the skipped mask area dropped the record of the outer group or
/// mask).
#[test]
fn skipped_mask_keeps_outer_region() {
    let mut bad = Vec::new();
    for (name, _, with, without) in skipped_masks() {
        for ppi in [72, 150] {
            let mut draft = common::gs_options(ppi);
            draft.draft = true;
            let got = ours(&scene::pdf(&with), &draft).map(|(r, _)| plates_hash(&r));
            let want =
                ours(&scene::pdf(&without), &common::gs_options(ppi)).map(|(r, _)| plates_hash(&r));
            match (got, want) {
                (Ok(got), Ok(want)) if got == want => {}
                (got, want) => bad.push(format!(
                    "{name} {ppi} ppi: with the mask {got:?}, without {want:?}"
                )),
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The same against gs: gs ignores a mask without `/Group` with a complaint: the 'draft' equals the
/// reference.
#[test]
fn skipped_mask_matches_gs() {
    if !gs_ready("skipped_mask_matches_gs") {
        return;
    }
    let cache = cache();
    let inputs = Temp::new("transparency-skipped");
    let mut bad = Vec::new();
    for (name, gs, with, _) in skipped_masks() {
        if !gs {
            continue;
        }
        let pdf = scene::pdf(&with);
        let mut draft = common::gs_options(72);
        draft.draft = true;
        let own = ours(&pdf, &draft).map(|(r, _)| plates_hash(&r));
        let input = input(&inputs.0, &name, &pdf);
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
        recipe.profiles = Some(Set::Gsref.recipe());
        let reference = {
            let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
            gsref::reference(&cache, &input, 1, &recipe)
        };
        match (own, reference) {
            (Ok(own), Ok((r, complaint))) => {
                if !complaint {
                    bad.push(format!("{name}: gs without a complaint"));
                }
                if own != plates_hash(&r) {
                    bad.push(format!("{name}: свой {own}, gs {}", plates_hash(&r)));
                }
            }
            (own, reference) => bad.push(format!(
                "{name}: свой {own:?}, gs {:?}",
                reference.map(|(_, c)| c)
            )),
        }
    }
    let kept = if bad.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    assert!(bad.is_empty(), "{kept}{}", bad.join("\n"));
}

/// The link of the group buffer is not built (an ICC profile of the group without tags, `/N 3`, no
/// `/Alternate`). By ISO 32000-2 8.6.5.5, Table 65 (`Alternate`) the group takes DeviceRGB by
/// `/N`: with and without the draft the page = the same page with `/CS /DeviceRGB`, one
/// `pdf.by_standard` note naming 8.6.5.5, no record, no `render.unmodelled` note; not a page error
/// (without the fix of step 4: `Limit` `links`: every fill in the group built a link to the broken
/// profile).
///
#[test]
fn unlinked_group_space_takes_device_by_n() {
    let mut icc = vec![0u8; 132];
    icc[0..4].copy_from_slice(&132u32.to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..16].copy_from_slice(b"mntr");
    icc[16..20].copy_from_slice(b"RGB ");
    icc[20..24].copy_from_slice(b"XYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    icc[68..72].copy_from_slice(&63190u32.to_be_bytes());
    icc[72..76].copy_from_slice(&65536u32.to_be_bytes());
    icc[76..80].copy_from_slice(&54061u32.to_be_bytes());
    let page = |cs: &str| {
        let mut pdf = Pdf::new("0 0 10 20", "/F Do");
        pdf.resources = "/XObject << /F 6 0 R >>".into();
        pdf.objects = vec![
            stream("/N 3", &icc),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                     /Group << /S /Transparency /I true /CS {cs} >>"
                ),
                "0 0 0 1 k 1 1 8 8 re f 1 0 0 0 k 2 2 4 4 re f".as_bytes(),
            ),
        ];
        pdf.bytes()
    };
    let bytes = page("[/ICCBased 5 0 R]");
    let twin = page("/DeviceRGB");
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    for draft in [false, true] {
        let mut options = common::gs_options(72);
        options.draft = draft;
        let r = render(&doc, &page, &options).expect("the page draws");
        assert!(r.omitted.list.is_empty(), "{draft}: {:#?}", r.omitted);
        let by_standard = r
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.by_standard" && w.text.contains("8.6.5.5, Table 65"))
            .count();
        assert_eq!(by_standard, 1, "{draft}: {:?}", r.warnings);
        assert!(
            !r.warnings.iter().any(|w| w.code == "render.unmodelled"),
            "{draft}: {:?}",
            r.warnings
        );
        assert!(r.skipped.is_empty(), "{draft}: {:?}", r.skipped);
        let (drawn, _) = ours(&bytes, &options).expect("the page draws");
        let (expected, _) = ours(&twin, &options).expect("the twin draws");
        assert_eq!(plates_hash(&drawn), plates_hash(&expected), "{draft}");
    }
}

/// At 16 bits a soft mask is drawn by the compositor without a 'draft' too; the 'draft' skips
/// nothing and gives the same render; the mask works: the render is not equal to the scene without
/// it. The match with gs is the `psdcmyk16` rows in `transparency.tsv`.
///
#[test]
fn sixteen_bit_soft_mask() {
    let with = scene::pdf(&scene::parse("f(C); s[f(G[0])]; f(M, out)"));
    let without = scene::pdf(&scene::parse("f(C); f(M, out)"));
    for ppi in [72, 150] {
        let mut o = common::gs_options(ppi);
        o.bits = Bits::Sixteen;
        let run = |pdf: &[u8], o: &Options| {
            let doc = open(pdf);
            let page = doc.page(1).unwrap().unwrap();
            render(&doc, &page, o).expect("16 bits is Ok")
        };
        let a = run(&with, &o);
        assert!(a.skipped.is_empty(), "{:?}", a.skipped);
        let hash = plates_hash(&to_gsref(&a.plates));
        let c = run(&without, &o);
        assert_ne!(
            hash,
            plates_hash(&to_gsref(&c.plates)),
            "{ppi} ppi: the mask works"
        );
        o.draft = true;
        let b = run(&with, &o);
        assert!(b.skipped.is_empty(), "{:?}", b.skipped);
        assert_eq!(
            hash,
            plates_hash(&to_gsref(&b.plates)),
            "{ppi} ppi: 'draft'"
        );
    }
}

/// `/TR` tables: `ifpdf-color` on the PDF functions id, x², 1 − x and without a key = the
/// `ifpdf-blend` model on the same functions in closed form: 8 bits, 256 nodes (the former table),
/// and 16 bits, 257 nodes (§19.9).
///
#[test]
fn transfer_tables_match_model() {
    use ifpdf_blend::{D8, D16, Depth};
    type Transfer = (&'static str, fn(f32) -> f32);
    let functions: [Transfer; 3] = [
        ("/C0 [0] /C1 [1] /N 1", |x| x),
        ("/C0 [0] /C1 [1] /N 2", |x| x * x),
        ("/C0 [1] /C1 [0] /N 1", |x| 1.0 - x),
    ];
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] >>".to_string(),
    ];
    for (body, _) in &functions {
        objects.push(format!("<< /FunctionType 2 /Domain [0 1] {body} >>"));
    }
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f\r\n", objects.len() + 1).as_bytes(),
    );
    for o in &offsets {
        pdf.extend_from_slice(format!("{o:010} 00000 n\r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    let doc = open(&pdf);
    let planes = ifpdf_color::planes(
        &ifpdf_content::Inks::default(),
        &ifpdf_color::Limits::default(),
    )
    .expect("planes");
    let mut converter =
        ifpdf_color::Converter::new(&doc, &planes, &ifpdf_color::Options::default())
            .expect("translator");
    assert_eq!(converter.transfer(None).unwrap(), Some(D8::identity()));
    assert_eq!(converter.transfer16(None).unwrap(), Some(D16::identity()));
    for (i, (body, f)) in functions.iter().enumerate() {
        let id = ifpdf_model::ObjId {
            num: 4 + i as u32,
            r#gen: 0,
        };
        let value = doc.value(id).unwrap().expect("function");
        assert_eq!(
            converter.transfer(Some(&value)).unwrap(),
            Some(D8::transfer_table(f)),
            "8 bits, {body}"
        );
        assert_eq!(
            converter.transfer16(Some(&value)).unwrap(),
            Some(D16::transfer_table(f)),
            "16 bits, {body}"
        );
    }
}

/// A 'draft' with a gs compositor complaint (a soft-mask group without `/Group`) writes it to
/// `repairs` with the code `pdf.gs_repair`.
#[test]
fn draft_reports_compositor_repair() {
    for (name, gs, with, _) in skipped_masks() {
        if !gs {
            continue;
        }
        let doc = open(&scene::pdf(&with));
        let page = doc.page(1).unwrap().unwrap();
        let mut o = common::gs_options(72);
        o.draft = true;
        let r = render(&doc, &page, &o).expect("'draft' is Ok");
        assert!(
            r.repairs.iter().any(|w| w.code == "pdf.gs_repair"
                && w.text
                    .starts_with("compositor: soft mask group without /Group")),
            "{name}: {:?}",
            r.repairs
        );
    }
}

/// A 10 × 10 pt page: the spot colourant `SpotA` (Separation, alternate DeviceCMYK, type 2), the
/// transparency features in `ExtGState`, an isolated knockout form `F` and a mask `SM`.
fn spot_page(content: &str) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 10 10", content);
    pdf.resources = "/ExtGState << /H << /ca 0.5 >> /M << /ca 0.5 /BM /Multiply >> \
        /D << /BM /Difference >> /SM << /SMask << /S /Luminosity /G 6 0 R >> >> >> \
        /ColorSpace << /A [/Separation /SpotA /DeviceCMYK 5 0 R] >> /XObject << /F 7 0 R >>"
        .into();
    pdf.objects = vec![
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.7 0.3 0.1] /N 1 >>".to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
             /Group << /S /Transparency /CS /DeviceGray >>",
            b"0.2 g 0 0 5 10 re f 0.8 g 5 0 5 10 re f",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
             /Group << /S /Transparency /I true /K true >> \
             /Resources << /ExtGState << /D << /BM /Difference >> /H << /ca 0.5 >> >> \
             /ColorSpace << /A [/Separation /SpotA /DeviceCMYK 5 0 R] >> >>",
            b"/A cs 0.5 scn 1 1 8 8 re f /D gs /A cs 0.5 scn 3 3 4 4 re f \
              /H gs 0 0.5 0 0 k 2 2 6 6 re f",
        ),
    ];
    pdf.bytes()
}

/// Transparency and a spot colourant → equivalents and composite: with the compositor switched on
/// the plates come from its buffer (output in place, R4) and reach `Plane::equivalent` and the
/// composite. On macOS with gs: the equivalents = the numbers of `%%SeparationColor` of `tiffsep`,
/// the plates = the reference, the composite is `tiff_composite` of the plates and their
/// `Plane::equivalent`, as in the operation `separate` = the gs composite byte for byte.
///
///
#[test]
fn spots_reach_equivalents_and_composite() {
    if !gs_ready("spots_reach_equivalents_and_composite") {
        return;
    }
    let pages = [
        (
            "плашка-difference",
            spot_page("/A cs 0.5 scn 0 0 10 10 re f /D gs /A cs 0.5 scn 2 2 6 6 re f"),
        ),
        (
            "плашка-multiply-над-cmyk",
            spot_page("0.2 0.4 0.6 0.1 k 0 0 10 10 re f /M gs /A cs 1 scn 2 2 6 6 re f"),
        ),
        (
            "плашка-в-выбивающей-группе",
            spot_page("/A cs 1 scn 0 0 10 10 re f /H gs /F Do"),
        ),
        (
            "плашка-под-маской",
            spot_page("0.3 0 0 0 k 0 0 10 10 re f /SM gs /A cs 1 scn 1 1 8 8 re f"),
        ),
    ];
    let cache = cache();
    let inputs = Temp::new("transparency-spots");
    let mut bad = Vec::new();
    for (name, pdf) in pages {
        let doc = open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        let enabled = ifpdf_render::compositor_enabled(
            &doc,
            &page,
            ifpdf_model::AnnotationChoice::Print,
            &Default::default(),
        );
        if !matches!(enabled, Ok(true)) {
            bad.push(format!("{name}: the compositor is not on: {enabled:?}"));
            continue;
        }
        let rendered = match render(&doc, &page, &common::gs_options(72)) {
            Ok(rendered) => rendered,
            Err(e) => {
                bad.push(format!("{name}: рендер {e}"));
                continue;
            }
        };
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, 72);
        recipe.profiles = Some(Set::Gsref.recipe());
        let input = input(&inputs.0, name, &pdf);
        let reference = {
            let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
            gsref::reference_full(&cache, &input, 1, &recipe)
        };
        let (reference, composite) = match reference {
            Ok((reference, _)) => match reference.composite.clone() {
                Some(composite) => (reference, composite),
                None => {
                    bad.push(format!("{name}: у эталона нет композита"));
                    continue;
                }
            },
            Err(e) => {
                bad.push(format!("{name}: нет эталона gs: {e:?}"));
                continue;
            }
        };
        let planes = &rendered.plates.planes;
        let ours: Vec<Option<[u16; 4]>> = planes[4..].iter().map(|p| p.equivalent).collect();
        let theirs: Vec<Option<[u16; 4]>> = composite.colors.iter().map(|c| Some(*c)).collect();
        if ours.is_empty() || ours != theirs {
            bad.push(format!(
                "{name}: equivalents {ours:?}, %%SeparationColor {theirs:?}"
            ));
            continue;
        }
        if plates_hash(&to_gsref(&rendered.plates)) != plates_hash(&reference) {
            bad.push(format!("{name}: plates ≠ gs"));
            continue;
        }
        let mut inks = Vec::new();
        for plane in planes {
            match (&plane.samples, plane.equivalent) {
                (Samples::U8(values), Some(equivalent)) => inks.push((
                    ifpdf_plates::Ink::U8(values),
                    ifpdf_plates::Equivalent(equivalent),
                )),
                _ => bad.push(format!(
                    "{name}: plate {:?} without an equivalent",
                    plane.name
                )),
            }
        }
        let (w, h) = (rendered.plates.width, rendered.plates.height);
        let tiff = ifpdf_plates::tiff_composite(
            w,
            h,
            &inks,
            72,
            ifpdf_plates::TiffCompression::Lzw,
            1 << 32,
        )
        .expect("composite");
        let (w, h, cmyk) =
            gsref::read::tiff_composite(&tiff, 1 << 32).expect("TIFF of the composite");
        if (w, h) != (composite.width, composite.height) || cmyk != composite.cmyk {
            let diff = cmyk
                .iter()
                .zip(&composite.cmyk)
                .filter(|(a, b)| a != b)
                .count();
            bad.push(format!("{name}: composite ≠ gs, bytes {diff}"));
        }
    }
    let kept = if bad.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    assert!(bad.is_empty(), "{kept}{}", bad.join("\n"));
}

// ---------- images in the compositor (step 5a) ----------

/// Samples: `n` bytes in a pattern of the seed `seed`.
fn pattern(n: usize, seed: u32) -> Vec<u8> {
    let mut rng = Lcg2(u64::from(seed) * 7919 + 17);
    (0..n).map(|_| rng.byte()).collect()
}

/// An image `w` × `h`, 8 bits, samples as a pattern.
fn img(space: ImgSpace, w: u32, h: u32, seed: u32) -> Img {
    Img {
        space: Some(space),
        width: w,
        height: h,
        bits: 8,
        data: pattern((w * h) as usize * space.components(), seed),
        ..Img::default()
    }
}

/// A mask ramp `w` × `h`, 8 bits: by rows from 0 to 255.
fn ramp(w: u32, h: u32) -> Smask {
    let n = (w * h) as usize;
    Smask {
        width: w,
        height: h,
        bits: 8,
        data: (0..n).map(|i| (i * 255 / (n - 1).max(1)) as u8).collect(),
        ..Smask::default()
    }
}

fn image(i: Img) -> Item {
    Item::Image(Box::new(i), Fill::default())
}

fn image_with(i: Img, f: impl FnOnce(&mut Fill)) -> Item {
    let mut p = Fill::default();
    f(&mut p);
    Item::Image(Box::new(i), p)
}

fn on(items: Vec<Item>) -> Scene {
    Scene {
        items,
        enabler: true,
        ..Scene::default()
    }
}

//
//
//
//
fn images() -> Vec<Case> {
    let mut cases = Vec::new();
    let half = |p: &mut Fill| p.ca = Some("0.5".into());
    let cmyk = img(ImgSpace::Cmyk, 4, 4, 1);
    let gray = img(ImgSpace::Gray, 4, 4, 2);
    let rgb = img(ImgSpace::Rgb, 4, 4, 3);
    let with_smask = |mut i: Img, sm: Smask| {
        i.smask = Some(sm);
        i
    };
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("Из-{name}"), &sc));
    add("ca", on(vec![fill(C), image_with(cmyk.clone(), half)]));
    add(
        "multiply",
        on(vec![
            fill(C),
            image_with(gray.clone(), |p| p.mode = Some("Multiply".into())),
        ]),
    );
    add(
        "screen-rgb",
        on(vec![
            fill(X),
            image_with(rgb.clone(), |p| {
                p.mode = Some("Screen".into());
                p.ca = Some("0.7".into());
            }),
        ]),
    );
    add(
        "luminosity",
        on(vec![
            fill(X),
            image_with(cmyk.clone(), |p| p.mode = Some("Luminosity".into())),
        ]),
    );
    add(
        "ais",
        on(vec![
            fill(C),
            image_with(cmyk.clone(), |p| {
                p.ca = Some("0.4".into());
                p.ais = true;
            }),
        ]),
    );
    add(
        "icc",
        on(vec![fill(M), image_with(img(ImgSpace::Icc, 3, 5, 4), half)]),
    );
    add(
        "indexed",
        on(vec![
            fill(M),
            image_with(img(ImgSpace::Indexed, 4, 4, 5), |p| {
                p.mode = Some("Darken".into());
            }),
        ]),
    );
    add(
        "sep-op",
        on(vec![
            fill(X),
            image_with(img(ImgSpace::SepA, 4, 4, 6), |p| {
                p.op = true;
                p.ca = Some("0.6".into());
            }),
        ]),
    );
    add(
        "cmyk-op-spot",
        on(vec![
            fill(Col::SepA(200)),
            image_with(cmyk.clone(), |p| {
                p.op = true;
                p.opm = Some(1);
            }),
        ]),
    );
    add(
        "op-multiply",
        on(vec![
            fill(C),
            image_with(gray.clone(), |p| {
                p.op = true;
                p.mode = Some("Multiply".into());
            }),
        ]),
    );
    let group = |items: Vec<Item>, f: fn(&mut Group)| {
        let mut g = Group::default();
        f(&mut g);
        Item::Group(items, g)
    };
    add(
        "knockout",
        on(vec![
            fill(C),
            group(
                vec![
                    fill_with(M, half),
                    image_with(cmyk.clone(), |p| p.ca = Some("0.6".into())),
                ],
                |g| g.knockout = true,
            ),
        ]),
    );
    add(
        "isolated",
        on(vec![
            fill(C),
            group(
                vec![image_with(gray.clone(), |p| {
                    p.mode = Some("Multiply".into())
                })],
                |g| {
                    g.isolated = true;
                    g.ca = Some("0.7".into());
                },
            ),
        ]),
    );
    let state_mask = |content: Vec<Item>| Item::Mask(content, Mask::default());
    add(
        "маска-состояния",
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(150))]),
            image_with(cmyk.clone(), |p| p.mode = Some("Multiply".into())),
        ]),
    );
    // An isolated group under a state mask (§7.2): the background in all channels, `ca` and
    // Multiply: without isolation it differs from gs.
    add(
        "маска-состояния-ca-multiply",
        on(vec![
            fill(Col::Cmyk([129, 71, 120, 56])),
            state_mask(vec![fill(Col::Gray(150))]),
            image_with(cmyk.clone(), |p| {
                p.mode = Some("Multiply".into());
                p.ca = Some("0.778".into());
            }),
        ]),
    );
    add(
        "маска-состояния-ca",
        on(vec![
            fill(Col::SepA(120)),
            state_mask(vec![fill(Col::Gray(200))]),
            image_with(gray.clone(), half),
        ]),
    );
    add(
        "smask",
        on(vec![fill(C), image(with_smask(cmyk.clone(), ramp(4, 4)))]),
    );
    add(
        "smask-ca-multiply",
        on(vec![
            fill(C),
            image_with(with_smask(cmyk.clone(), ramp(4, 4)), |p| {
                p.ca = Some("0.5".into());
                p.mode = Some("Multiply".into());
            }),
        ]),
    );
    add(
        "smask-грубая",
        on(vec![fill(M), image(with_smask(rgb.clone(), ramp(2, 2)))]),
    );
    add(
        "smask-тонкая",
        on(vec![fill(M), image(with_smask(gray.clone(), ramp(7, 5)))]),
    );
    let bits = |b: u8, data: Vec<u8>| Smask {
        width: 4,
        height: 4,
        bits: b,
        data,
        ..Smask::default()
    };
    add(
        "smask-1бит",
        on(vec![
            fill(C),
            image(with_smask(
                cmyk.clone(),
                bits(1, vec![0xa0, 0x50, 0xf0, 0x30]),
            )),
        ]),
    );
    add(
        "smask-16бит",
        on(vec![
            fill(C),
            image(with_smask(cmyk.clone(), bits(16, pattern(32, 9)))),
        ]),
    );
    add(
        "smask-decode",
        on(vec![
            fill(C),
            image(with_smask(
                gray.clone(),
                Smask {
                    decode: Some("[1 0]".into()),
                    ..ramp(4, 4)
                },
            )),
        ]),
    );
    let k128 = Img {
        space: Some(ImgSpace::Cmyk),
        width: 4,
        height: 4,
        bits: 8,
        data: [0, 0, 0, 128].repeat(16),
        ..Img::default()
    };
    let matte = |m: &str| Smask {
        matte: Some(m.into()),
        ..ramp(4, 4)
    };
    add(
        "matte-cmyk",
        on(vec![image(with_smask(k128.clone(), matte("[0 0 0 0]")))]),
    );
    // `/Matte` in the mask content is `R10+`; 16-bit gray in a mask group; `/ImageMask false` in
    // the `/SMask` dictionary.
    add(
        "smask-imagemask-false",
        on(vec![
            fill(C),
            image(with_smask(
                cmyk.clone(),
                Smask {
                    extra: Some("/ImageMask false".into()),
                    ..ramp(4, 4)
                },
            )),
        ]),
    );
    add(
        "16бит-в-маске",
        on(vec![
            fill(C),
            Item::Mask(
                vec![image(Img {
                    bits: 16,
                    data: pattern(4 * 4 * 2, 41),
                    ..img(ImgSpace::Gray, 4, 4, 41)
                })],
                Mask::default(),
            ),
            fill(K),
        ]),
    );
    add(
        "16бит-ca",
        on(vec![
            fill(C),
            image_with(
                Img {
                    bits: 16,
                    data: pattern(4 * 4 * 4 * 2, 13),
                    ..cmyk.clone()
                },
                half,
            ),
        ]),
    );
    add(
        "matte-icc",
        on(vec![
            fill(C),
            image(with_smask(
                img(ImgSpace::Icc, 4, 4, 14),
                matte("[0.5 0.2 1]"),
            )),
        ]),
    );
    add(
        "matte-cmyk-k",
        on(vec![
            fill(C),
            image(with_smask(cmyk.clone(), matte("[0 0 0 1]"))),
        ]),
    );
    add(
        "matte-ca",
        on(vec![
            fill(C),
            image_with(with_smask(cmyk.clone(), matte("[0.2 0 0.5 0]")), |p| {
                p.ca = Some("0.6".into());
                p.mode = Some("Multiply".into());
            }),
        ]),
    );
    add(
        "matte-gray",
        on(vec![fill(C), image(with_smask(gray.clone(), matte("[1]")))]),
    );
    add(
        "matte-rgb",
        on(vec![
            fill(C),
            image(with_smask(rgb.clone(), matte("[1 1 1]"))),
        ]),
    );
    add(
        "mask-поток",
        on(vec![
            fill(C),
            image_with(
                Img {
                    mask: Some((4, 4, vec![0x90, 0x60, 0xf0, 0x00])),
                    ..cmyk.clone()
                },
                half,
            ),
        ]),
    );
    add(
        "mask-ключ",
        on(vec![
            fill(C),
            image_with(
                Img {
                    color_key: Some("[0 120]".into()),
                    ..gray.clone()
                },
                |p| p.mode = Some("Multiply".into()),
            ),
        ]),
    );
    let stencil = |col: Col| Img {
        stencil: Some(col),
        width: 4,
        height: 4,
        bits: 1,
        data: vec![0x50, 0xa0, 0x30, 0xc0],
        ..Img::default()
    };
    add(
        "трафарет-ca",
        on(vec![fill(C), image_with(stencil(K), half)]),
    );
    add(
        "трафарет-плашка-op",
        on(vec![
            fill(X),
            image_with(stencil(Col::SepA(255)), |p| {
                p.op = true;
                p.mode = Some("Multiply".into());
            }),
        ]),
    );
    add(
        "трафарет-opm1",
        on(vec![
            fill(C),
            image_with(stencil(Col::Cmyk([0, 200, 0, 0])), |p| {
                p.op = true;
                p.opm = Some(1);
                p.ca = Some("0.5".into());
            }),
        ]),
    );
    add(
        "smask-op",
        on(vec![
            fill(C),
            image_with(with_smask(img(ImgSpace::Cmyk, 4, 4, 11), ramp(4, 4)), |p| {
                p.op = true;
            }),
        ]),
    );
    add(
        "в-маске",
        on(vec![
            fill(C),
            state_mask(vec![image(gray.clone())]),
            fill(K),
        ]),
    );
    add(
        "в-маске-smask",
        on(vec![
            fill(C),
            state_mask(vec![image(with_smask(gray.clone(), ramp(4, 4)))]),
            fill(K),
        ]),
    );
    add(
        "в-маске-тонкое",
        on(vec![
            fill(C),
            state_mask(vec![image(Img {
                cm: Some("0.6 0 0 7.3 3.2 0.4".into()),
                ..gray.clone()
            })]),
            fill(K),
        ]),
    );
    add(
        "трафарет-под-маской",
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(170))]),
            image_with(
                Img {
                    cm: Some("6.3 0 0 7.1 0.4 0.3".into()),
                    ..stencil(M)
                },
                half,
            ),
        ]),
    );
    add(
        "форма-под-маской",
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(220))]),
            group(
                vec![image(Img {
                    cm: Some("7.3 0 0 5.4 0.2 0.7".into()),
                    ..cmyk.clone()
                })],
                |g| g.isolated = true,
            ),
        ]),
    );
    add(
        "smask-тонкая-рамка",
        on(vec![
            fill(C),
            image(Img {
                cm: Some("5.3 0 0 6.7 0.3 0.6".into()),
                ..with_smask(cmyk.clone(), ramp(3, 3))
            }),
        ]),
    );
    add(
        "smask-поворот",
        on(vec![
            fill(C),
            image_with(
                Img {
                    cm: Some("5 3 -3 5 3 0".into()),
                    ..with_smask(cmyk.clone(), ramp(4, 4))
                },
                half,
            ),
        ]),
    );
    add(
        "smask-обтравка",
        on(vec![
            fill(C),
            image(Img {
                clip: Some("0 0 5 6 re".into()),
                ..with_smask(rgb.clone(), ramp(4, 4))
            }),
        ]),
    );
    add(
        "интерполяция",
        on(vec![
            fill(C),
            image_with(
                Img {
                    interpolate: true,
                    ..img(ImgSpace::Gray, 2, 2, 12)
                },
                half,
            ),
        ]),
    );
    add(
        "группа-страницы-rgb",
        Scene {
            page: Some(Page {
                cs: Some("/DeviceRGB".into()),
                ..Page::default()
            }),
            ..on(vec![
                fill(C),
                image_with(with_smask(cmyk.clone(), ramp(4, 4)), half),
            ])
        },
    );
    // `R10+` failures: an own mask under a state mask (R8), a stencil with filter coverage. An own
    // `/SMask` cancels `/Mask` and the state mask (ISO 32000-1, table 89): the twin is the same
    // without `/Mask`; an image before the state mask.
    let own = with_smask(cmyk.clone(), ramp(4, 4));
    let with_mask = Img {
        mask: Some((4, 4, vec![0x90, 0x60, 0xf0, 0x00])),
        ..own.clone()
    };
    let with_key = Img {
        color_key: Some("[0 120 0 255 0 255 0 255]".into()),
        ..own.clone()
    };
    for (name, masked) in [("smask-и-mask", with_mask), ("smask-и-ключ", with_key)] {
        cases.push(
            case(format!("Из-{name}"), &on(vec![fill(C), image(masked)])).standard_as(
                "ISO 32000-1, табл. 89, SMask: /Mask не действует",
                &on(vec![fill(C), image(own.clone())]),
            ),
        );
    }
    cases.push(case(
        "Из-smask-под-маской",
        &on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(128))]),
            image(own.clone()),
        ]),
    ));
    cases.push(
        case(
            "Из-smask-под-маской-и-заливка",
            &on(vec![
                fill(C),
                state_mask(vec![fill(Col::Gray(128))]),
                image(own.clone()),
                fill_with(K50, half),
            ]),
        )
        .standard_as(
            "ISO 32000-1, Table 89, SMask: the state mask of the following objects",
            &on(vec![
                fill(C),
                image(own.clone()),
                state_mask(vec![fill(Col::Gray(128))]),
                fill_with(K50, half),
            ]),
        ),
    );
    // ISO 32000-2 11.6.5.2: the image's colour de-matted, then painted as any image colour of the
    // mask content: "the results shall be the same as if the original, unblended image data were
    // used". The twin holds those data (c = m + (c' - m) / a, clipped to the range; a = 0 takes m,
    // the NOTE of 11.6.5.2) and no `/Matte`. gs draws the twin as the engine draws the case, and
    // the case off its own twin (one level on three samples at 72 ppi; at 150 ppi also one column
    // at a sample edge, four levels).
    let matted = img(ImgSpace::Rgb, 4, 4, 9);
    let alpha = ramp(4, 4);
    let matte_color = [0.9f64, 0.1, 0.4];
    let dematted = Img {
        data: matted
            .data
            .chunks(3)
            .zip(&alpha.data)
            .flat_map(|(rgb, &a)| {
                rgb.iter().zip(matte_color).map(move |(&v, m)| {
                    let c = if a == 0 {
                        m
                    } else {
                        m + (f64::from(v) / 255.0 - m) / (f64::from(a) / 255.0)
                    };
                    (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
                })
            })
            .collect(),
        ..matted.clone()
    };
    let in_mask = |image_item: Img, smask: Smask| {
        on(vec![
            fill(C),
            Item::Mask(vec![image(with_smask(image_item, smask))], Mask::default()),
            fill(K),
        ])
    };
    cases.push(
        case(
            "Из-matte-в-маске",
            &in_mask(
                matted,
                Smask {
                    matte: Some("[0.9 0.1 0.4]".into()),
                    ..alpha.clone()
                },
            ),
        )
        .dematted(&in_mask(dematted, alpha)),
    );
    if let Some(last) = cases.last_mut() {
        last.twin16_within = Some((DEMATTED_16, DEMATTED_8BIT));
    }
    // `/Mask` (by stream or by key) cancels the state mask (ISO 32000-1 §11.6.4.3).
    let stream_mask = Img {
        mask: Some((4, 4, vec![0x90, 0x60, 0xf0, 0x00])),
        ..cmyk.clone()
    };
    let key_mask = Img {
        color_key: Some("[0 120 0 255 0 255 0 255]".into()),
        ..cmyk.clone()
    };
    for (name, masked) in [("mask", stream_mask.clone()), ("ключ", key_mask)] {
        cases.push(
            case(
                format!("Из-{name}-под-маской-состояния"),
                &on(vec![
                    fill(C),
                    state_mask(vec![fill(Col::Gray(128))]),
                    image(masked.clone()),
                ]),
            )
            .standard_as(
                "ISO 32000-1 §11.6.4.3: /Mask отменяет маску состояния",
                &on(vec![fill(C), image(masked)]),
            ),
        );
    }
    // M1 for `/Mask` and landscape: `/Mask` in a group under a mask with a fractional `cm` and
    // a rotation; an own `/SMask` with a rotation.
    let in_masked_group = |inner: Item| {
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(200))]),
            Item::Group(vec![inner], Group::default()),
        ])
    };
    for (name, cm) in [
        ("дробь", "7.3 0 0 6.1 0.35 0.65"),
        ("поворот", "0 7.3 -6.1 0 7 0.4"),
    ] {
        cases.push(case(
            format!("Из-mask-в-группе-под-маской-{name}"),
            &in_masked_group(image(Img {
                cm: Some(cm.into()),
                ..stream_mask.clone()
            })),
        ));
    }
    cases.push(case(
        "Из-smask-ландшафт",
        &on(vec![
            fill(C),
            image(Img {
                cm: Some("0 7.3 -6.1 0 7 0.4".into()),
                ..own.clone()
            }),
        ]),
    ));
    // `op` and a mode other than Normal outside the overprint spaces of §9.1: fills and an image
    // (M4). The background in all four channels and `ca` 0.778: the rollback 'without M4' differs
    // from gs.
    let back = Col::Cmyk([129, 71, 120, 56]);
    for (name, col, space) in [
        ("icc", Col::Icc([200, 40, 90]), Some(ImgSpace::Icc)),
        ("rgb", Col::Rgb([30, 200, 120]), Some(ImgSpace::Rgb)),
        ("lab", Col::Lab([60, 20, -30]), None),
        ("cmyk", Col::Cmyk([20, 200, 0, 30]), Some(ImgSpace::Cmyk)),
    ] {
        for mode in ["Multiply", "Screen", "Luminosity"] {
            let set = |p: &mut Fill| {
                p.op = true;
                p.mode = Some(mode.into());
                p.ca = Some("0.778".into());
            };
            let top = || fill_with(col.clone(), set);
            cases.push(case(
                format!("Из-оп-режим-{name}-{mode}"),
                &on(vec![fill(back.clone()), fill_with(X, half), top()]),
            ));
            if let Some(space) = space {
                cases.push(case(
                    format!("Из-оп-режим-изобр-{name}-{mode}"),
                    &on(vec![
                        fill(back.clone()),
                        image_with(img(space, 5, 6, 38), set),
                    ]),
                ));
            }
            let spots = case(
                format!("Из-оп-режим-плашка-{name}-{mode}"),
                &on(vec![fill(Col::SepA(180)), fill_with(X, half), top()]),
            );
            // With spot colourants outside the overprint spaces: by the standard (§11.7.4.3, table
            // 149): a temporary non-isolated group; the twin is an explicit form group with the
            // same `/BM` and `ca`, with the object with `op` inside.
            let explicit = |inner: Item| {
                Item::Group(
                    vec![inner],
                    Group {
                        ca: Some("0.778".into()),
                        mode: Some(mode.into()),
                        ..Group::default()
                    },
                )
            };
            // A Luminosity fill over this background is the same in gs and by the standard; at 16
            // bits also for Lab (`BY_STANDARD_SAME16`).
            let luminosity16 = mode == "Luminosity";
            cases.push(
                if name == "cmyk" || (mode == "Luminosity" && name != "lab") {
                    spots
                } else {
                    let spots = spots.standard_as(
                        "ISO 32000-1 §11.7.4.3, Table 149: a temporary group with spot colourants",
                        &on(vec![
                            fill(Col::SepA(180)),
                            fill_with(X, half),
                            explicit(fill_with(col.clone(), |p| p.op = true)),
                        ]),
                    );
                    if luminosity16 {
                        spots.on_psd(Expect::Match)
                    } else {
                        spots
                    }
                },
            );
            if let Some(space) = space.filter(|_| name != "cmyk") {
                let image_spots = case(
                    format!("Из-оп-режим-изобр-плашка-{name}-{mode}"),
                    &on(vec![
                        fill(Col::SepA(180)),
                        image_with(img(space, 5, 6, 38), set),
                    ]),
                )
                .standard_as(
                    "ISO 32000-1 §11.7.4.3, Table 149: a temporary group with spot colourants",
                    &on(vec![
                        fill(Col::SepA(180)),
                        explicit(image_with(img(space, 5, 6, 38), |p| p.op = true)),
                    ]),
                );
                cases.push(if luminosity16 {
                    image_spots.on_psd(Expect::Match)
                } else {
                    image_spots
                });
            }
        }
    }
    // Over a Separation parent the image is de-matted by ISO 32000-2 11.6.5.2 (the relation with
    // the twin before pre-blending: `image_kinds.rs`, module `matte`), gs draws it otherwise (R5:
    // written down, not followed); over an Indexed DeviceCMYK parent the matte counts against the
    // base, so one number breaks Table 144: the image is not drawn, gs draws it.
    //
    let matted = |space| {
        on(vec![
            fill(C),
            image(with_smask(img(space, 4, 4, 15), matte("[0.5]"))),
        ])
    };
    cases.push(case("Из-matte-sep", &matted(ImgSpace::SepA)).expect(Expect::Reading(None)));
    cases.push(
        case("Из-matte-indexed", &matted(ImgSpace::Indexed))
            .reading("Table 144", &on(vec![fill(C)])),
    );
    cases.push(
        case(
            "Из-трафарет-интерполяция",
            &on(vec![
                fill(C),
                image_with(
                    Img {
                        interpolate: true,
                        ..stencil(K)
                    },
                    half,
                ),
            ]),
        )
        // `/Interpolate` is a hint (ISO 32000-2 8.9.5.3, Table 87): the mask in the compositor
        // is drawn as the same page without it, with the `pdf.by_standard` note.
        .standard_as(
            "ISO 32000-2 §8.9.5.3",
            &on(vec![fill(C), image_with(stencil(K), half)]),
        ),
    );
    cases
}

/// Iz-r: images at random (seed 4006): space, size, own mask and `/Matte`, `ca`, mode, overprint,
/// group, state mask.
/// The cases of the image family with `op` under a mask where the standard diverges from gs are a
/// kind of gs-mode record (R1a, R3); for the others with `op` under a mask the standard = gs
/// (measured with gs 10.08.0).
const IMAGES_OP_MASK: &[(&str, &str)] = &[
    ("Из-р-09", "image_state_mask_op"),
    ("Из-р-14", "image_state_mask_op"),
    ("Из-р-31", "image_smask_op_space"),
];

//
//
//
const IMAGES_MATTE_SIZE: &[&str] = &["Из-р-17", "Из-р-30"];

/// The items without their images (the twin of an image not drawn).
fn without_images(items: &[Item]) -> Vec<Item> {
    items
        .iter()
        .filter(|item| !matches!(item, Item::Image(..)))
        .map(|item| match item {
            Item::Group(inner, g) => Item::Group(without_images(inner), g.clone()),
            Item::Mask(inner, m) => Item::Mask(without_images(inner), m.clone()),
            other => other.clone(),
        })
        .collect()
}

fn family_images() -> Vec<Case> {
    let mut rng = Lcg2(4006);
    // `op` of an image under a mask by its own seed (the `rng` stream is as before).
    //
    let mut op_rng = Lcg2(4040);
    let spaces = [
        ImgSpace::Gray,
        ImgSpace::Rgb,
        ImgSpace::Cmyk,
        ImgSpace::SepA,
        ImgSpace::Icc,
        ImgSpace::Indexed,
    ];
    let mut cases = Vec::new();
    for i in 0..40u32 {
        let space = *rng.pick(&spaces);
        let (w, h) = (1 + rng.below(6) as u32, 1 + rng.below(6) as u32);
        let mut im = img(space, w, h, 100 + i);
        let smask = rng.below(3) == 0;
        let state = !smask && rng.below(4) == 0;
        if smask {
            let (sw, sh) = (1 + rng.below(6) as u32, 1 + rng.below(6) as u32);
            let mut sm = Smask {
                width: sw,
                height: sh,
                bits: 8,
                data: pattern((sw * sh) as usize, 200 + i),
                ..Smask::default()
            };
            let matte_space = !matches!(space, ImgSpace::SepA | ImgSpace::Indexed);
            if rng.below(3) == 0 && matte_space {
                let m: Vec<String> = (0..space.components())
                    .map(|_| format!("{:.3}", rng.below(1001) as f64 / 1000.0))
                    .collect();
                sm.matte = Some(format!("[{}]", m.join(" ")));
            }
            im.smask = Some(sm);
        }
        if rng.below(4) == 0 {
            im.cm = Some(format!(
                "{} {} {} {} {} {}",
                3 + rng.below(6),
                rng.below(3),
                rng.below(3),
                3 + rng.below(6),
                rng.below(2),
                rng.below(2)
            ));
        }
        let ca = (rng.below(2) == 0).then(|| rng.ca());
        let mode = (rng.below(2) == 0).then(|| rng.pick(&MODES).to_string());
        // `op` without a mask comes from the former `rng` stream; under an own `/SMask` or a state
        // mask by its own seed `op_rng` (the `R10+` failure is removed).
        let op = !smask && !state && rng.below(4) == 0;
        let back = rng.color(!op || space != ImgSpace::SepA);
        let op = op || ((smask || state) && op_rng.below(2) == 0);
        let mut items = vec![fill(back)];
        if state {
            items.push(Item::Mask(
                vec![fill(Col::Gray(rng.byte()))],
                Mask::default(),
            ));
        }
        let picture = image_with(im, |p| {
            p.ca = ca;
            p.mode = mode;
            p.op = op;
        });
        if rng.below(4) == 0 {
            let mut g = Group {
                isolated: rng.below(2) == 0,
                knockout: rng.below(2) == 0,
                ..Group::default()
            };
            if rng.below(2) == 0 {
                g.ca = Some(rng.ca());
            }
            items.push(Item::Group(
                vec![
                    fill_with(rng.cmyk(), |p| p.ca = Some("0.5".into())),
                    picture,
                ],
                g,
            ));
        } else {
            items.push(picture);
        }
        let twin = on(without_images(&items));
        let mut c = case(format!("Из-р-{i:02}"), &on(items));
        // A4: the gs mode = gs for an image with `op` under a mask too.
        if op && (smask || state) {
            c = c.gs_mode_as_gs();
        }
        if let Some((_, code)) = IMAGES_OP_MASK.iter().find(|(name, _)| c.name == *name) {
            c = c.expect(Expect::StandardRec(code));
        }
        if IMAGES_MATTE_SIZE.contains(&c.name.as_str()) {
            c = c.reading("Table 143", &twin);
        }
        cases.push(c);
    }
    cases
}

// An image and a stencil with `op` under a mask (A1–A3) ----------

/// The image space, the mask (`own` is an own `/SMask`, `state` is a soft state mask, `""` is
/// none), the `ExtGState` entry, the kind (`img` is an image, `stencil` is a stencil, `fill` is
/// fills, `form` is an image in a form without `/Group`, `formgrp` is with `/Group`).
///
struct S140Row {
    space: String,
    mask: &'static str,
    gs: String,
    what: &'static str,
}

const S140_GS: &str = "/OP true /op true /OPM 1";
const S140_NOOP: &str = "/OP false /op false";

//
fn s140_row(name: &str) -> S140Row {
    let row = |space: &str, mask, gs: &str, what| S140Row {
        space: space.into(),
        mask,
        gs: gs.into(),
        what,
    };
    let base = name
        .strip_prefix("tr-")
        .or_else(|| name.strip_prefix("trp-"))
        .unwrap_or(name);
    let base = base
        .strip_suffix("-niso")
        .or_else(|| base.strip_suffix("-ko"))
        .or_else(|| base.strip_suffix("-matte"))
        .unwrap_or(base);
    match base {
        "own-K-op-opm0" => return row("K", "own", "/OP true /op true /OPM 0", "img"),
        "sm-stencilA-op" => return row("A", "state", S140_GS, "stencil"),
        "sm-stencilM-op" => return row("M", "state", S140_GS, "stencil"),
        "nomask-stencilM-op" => return row("M", "", S140_GS, "stencil"),
        "own-A-op-ca05" => return row("A", "own", "/OP true /op true /OPM 1 /ca 0.5", "img"),
        "sm-fillA-op" if name.starts_with("tr-") => return row("A", "", S140_GS, "fill"),
        "sm-fillA-op" => return row("A", "state", S140_GS, "fill"),
        "sm-fillK-op" => return row("K", "state", S140_GS, "fill"),
        "sm-form-A-op" => return row("A", "state", S140_GS, "form"),
        "sm-formgrp-A-op" => return row("A", "state", S140_GS, "formgrp"),
        _ => {}
    }
    // own|sm|nomask - space - op|noop [- mode]
    let mut parts = base.split('-');
    let mask = match parts.next() {
        Some("own") => "own",
        Some("sm") => "state",
        _ => "",
    };
    let space = parts.next().expect("space");
    let op = if parts.next() == Some("op") {
        S140_GS
    } else {
        S140_NOOP
    };
    let mode = match parts.next() {
        Some("mul") => " /BM /Multiply",
        Some("dark") => " /BM /Darken",
        Some("screen") => " /BM /Screen",
        Some("lum") => " /BM /Luminosity",
        _ => "",
    };
    row(space, mask, &format!("{op}{mode}"), "img")
}

const S140_TINT: [u8; 7] = [0, 128, 255, 0, 128, 255, 255];
const S140_MASK: [u8; 7] = [255, 255, 255, 128, 128, 128, 0];

/// An ICC Gray profile γ 1.0 (as `gray_icc()` of the measurement; not the recipe profile).
fn s140_gray_icc() -> Vec<u8> {
    let be = |v: u32| v.to_be_bytes();
    let fixed = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let desc = {
        let text = b"S1-40 gray gamma 1\0";
        let mut d = b"desc".to_vec();
        d.extend([0; 4]);
        d.extend(be(text.len() as u32));
        d.extend(text);
        d.extend([0; 4 + 4 + 3 + 67]);
        d
    };
    let xyz = |x: f64, y: f64, z: f64| {
        let mut d = b"XYZ ".to_vec();
        d.extend([0; 4]);
        for v in [x, y, z] {
            d.extend(fixed(v));
        }
        d
    };
    let mut trc = b"curv".to_vec();
    trc.extend([0; 4]);
    trc.extend(be(1));
    trc.extend(256u16.to_be_bytes());
    trc.extend([0; 2]);
    let mut cprt = b"text".to_vec();
    cprt.extend([0; 4]);
    cprt.extend(b"PD\0\0");
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", desc),
        (b"wtpt", xyz(0.9642, 1.0, 0.8249)),
        (b"kTRC", trc),
        (b"cprt", cprt),
    ];
    let count = tags.len() as u32;
    let off = 128 + 4 + 12 * tags.len();
    let (mut table, mut body) = (Vec::new(), Vec::new());
    for (sig, mut data) in tags {
        while data.len() % 4 != 0 {
            data.push(0);
        }
        table.extend_from_slice(sig);
        table.extend(be((off + body.len()) as u32));
        table.extend(be(data.len() as u32));
        body.extend(data);
    }
    let size = off + body.len();
    let mut head = be(size as u32).to_vec();
    head.extend([0; 4]);
    head.extend([2, 0x10, 0, 0]);
    head.extend(b"mntrGRAYXYZ ");
    for v in [2026u16, 1, 1, 0, 0, 0] {
        head.extend(v.to_be_bytes());
    }
    head.extend(b"acsp");
    head.extend([0; 24]);
    head.extend([0; 4]);
    for v in [0.9642, 1.0, 0.8249] {
        head.extend(fixed(v));
    }
    head.extend([0; 4 + 16 + 28]);
    assert_eq!(head.len(), 128);
    head.extend(be(count));
    head.extend(table);
    head.extend(body);
    head
}

//
//
fn s140_write(
    objects: &BTreeMap<u32, Vec<u8>>,
    size: (u32, u32),
    content: &str,
    resources: &str,
) -> Vec<u8> {
    let mut all = objects.clone();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    all.insert(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec());
    all.insert(
        3,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources {resources} /Contents 4 0 R >>",
            size.0, size.1
        )
        .into_bytes(),
    );
    all.insert(4, stream("", content.as_bytes()));
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = BTreeMap::new();
    for (n, body) in &all {
        offsets.insert(*n, out.len());
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let max = *all.keys().last().unwrap_or(&4);
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", max + 1).as_bytes());
    for n in 1..=max {
        match offsets.get(&n) {
            Some(o) => out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            max + 1
        )
        .as_bytes(),
    );
    out
}

/// The image space of a row (`space_objects` of the measurement): a reference or a name and 7
/// samples; the needed objects go to `extra`.
fn s140_space(sp: &str, extra: &mut BTreeMap<u32, Vec<u8>>) -> (String, Vec<u8>) {
    let t1 = S140_TINT.to_vec();
    let cmyk: Vec<u8> = S140_TINT.iter().flat_map(|&t| [0, 0, 0, t]).collect();
    let gray: Vec<u8> = S140_TINT.iter().map(|&t| 255 - t).collect();
    let rgb: Vec<u8> = S140_TINT
        .iter()
        .flat_map(|&t| [255, 255 - t, 255 - t])
        .collect();
    let wide: &[u8] = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");
    let icc = |sp: &str| -> Option<(u32, Vec<u8>, u8)> {
        Some(match sp {
            "IR" => (22, SRGB.to_vec(), 3),
            "IW" => (23, wide.to_vec(), 3),
            "IK" => (24, ISOCOATED.to_vec(), 4),
            "IP" => (25, PSO.to_vec(), 4),
            "IG" => (26, GREY.to_vec(), 1),
            "IG1" => (27, s140_gray_icc(), 1),
            _ => return None,
        })
    };
    let put_icc = |extra: &mut BTreeMap<u32, Vec<u8>>, sp: &str| -> (u32, u8) {
        let (num, data, n) = icc(sp).expect("profile");
        let alt = match n {
            1 => "/DeviceGray",
            3 => "/DeviceRGB",
            _ => "/DeviceCMYK",
        };
        extra.insert(num, stream(&format!("/N {n} /Alternate {alt}"), &data));
        (num, n)
    };
    if icc(sp).is_some() {
        let (num, n) = put_icc(extra, sp);
        let data = match n {
            1 => gray,
            3 => rgb,
            _ => cmyk,
        };
        return (format!("[/ICCBased {num} 0 R]"), data);
    }
    let lut = |f: &dyn Fn(u8) -> Vec<u8>| -> Vec<u8> { (0..=255u8).flat_map(f).collect() };
    match sp {
        "XK" => {
            extra.insert(28, stream("", &lut(&|i| vec![0, 0, 0, i])));
            ("[/Indexed /DeviceCMYK 255 28 0 R]".into(), t1)
        }
        "XR" => {
            extra.insert(29, stream("", &lut(&|i| vec![255, 255 - i, 255 - i])));
            ("[/Indexed /DeviceRGB 255 29 0 R]".into(), t1)
        }
        "XG" => {
            extra.insert(30, stream("", &lut(&|i| vec![255 - i])));
            ("[/Indexed /DeviceGray 255 30 0 R]".into(), t1)
        }
        "XN" => {
            extra.insert(31, stream("", &lut(&|i| vec![i, 255 - i])));
            ("[/Indexed 13 0 R 255 31 0 R]".into(), t1)
        }
        "XIG" | "XIK" => {
            let (num, n) = put_icc(extra, &sp[1..]);
            let (at, data) = if n == 1 {
                (32, lut(&|i| vec![255 - i]))
            } else {
                (33, lut(&|i| vec![0, 0, 0, i]))
            };
            extra.insert(at, stream("", &data));
            (format!("[/Indexed [/ICCBased {num} 0 R] 255 {at} 0 R]"), t1)
        }
        "XA" => {
            extra.insert(19, stream("", &lut(&|i| vec![i])));
            ("[/Indexed 10 0 R 255 19 0 R]".into(), t1)
        }
        "A" => ("10 0 R".into(), t1),
        "B" => ("11 0 R".into(), t1),
        "C" => ("12 0 R".into(), t1),
        "Bk" => ("15 0 R".into(), t1),
        "N" => (
            "13 0 R".into(),
            S140_TINT.iter().flat_map(|&t| [t, 255 - t]).collect(),
        ),
        "NMK" => (
            "16 0 R".into(),
            S140_TINT.iter().flat_map(|&t| [t, t]).collect(),
        ),
        "K" | "M" => ("/DeviceCMYK".into(), cmyk),
        "G" => ("/DeviceGray".into(), gray),
        "R" => ("/DeviceRGB".into(), rgb),
        "CG" => (
            "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 1 >>]".into(),
            gray,
        ),
        "CR" => ("[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]".into(), rgb),
        "L" => (
            "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]".into(),
            S140_TINT
                .iter()
                .flat_map(|&t| [255 - t, 128, 128])
                .collect(),
        ),
        _ => panic!("space {sp}"),
    }
}

/// The difference from the measurement: the knockout form of the row `-ko` takes resources
/// without forms (in the measurement, with itself: gs on a page of this one row alone complains
/// about a circular reference and does not draw the image).
///
///
fn s140_pdf(kind: &str, names: &[&str], matte: Option<&str>) -> Vec<u8> {
    const H: u32 = 24;
    let n = names.len() as u32;
    let height = 20 + n * H;
    let sep = |name: &str, alt: &str| {
        format!(
            "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [{alt}] /N 1 >>]"
        )
        .into_bytes()
    };
    let mut extra: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    extra.insert(10, sep("SpotA", "0 0.6 1 0"));
    extra.insert(11, sep("SpotB", "1 0.86 0.2 0.1"));
    extra.insert(12, sep("SpotC", "0 0 0 1"));
    extra.insert(
        13,
        b"[/DeviceN [/SpotA /SpotC] /DeviceCMYK 14 0 R]".to_vec(),
    );
    extra.insert(15, sep("Black", "0 0 0 1"));
    extra.insert(
        14,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ add 0 0 0 4 -1 roll }",
        ),
    );
    extra.insert(
        16,
        b"[/DeviceN [/Magenta /Black] /DeviceCMYK 17 0 R]".to_vec(),
    );
    extra.insert(
        17,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0 3 1 roll 0 exch }",
        ),
    );
    let matte_key = matte.map_or(String::new(), |m| format!(" /Matte {m}"));
    extra.insert(
        20,
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 7 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace /DeviceGray{matte_key}"
            ),
            &S140_MASK,
        ),
    );
    extra.insert(
        21,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency /CS \
             /DeviceGray >>",
            b"1 g 0 0 0.428571 1 re f 0.5 g 0.428571 0 0.428571 1 re f 0 g 0.857143 0 \
              0.142857 1 re f",
        ),
    );
    let mut gsd: Vec<(String, String)> = vec![("GOP".into(), "<< /OP true /op true >>".into())];
    let mut xo: Vec<(String, String)> = Vec::new();
    let band = n * H;
    let mut content = match kind {
        "nospot" => format!("q 0.5 0 0 0 k 10 10 180 {band} re f Q\n"),
        "trans" => {
            gsd.push(("GH".into(), "<< /ca 0.5 >>".into()));
            String::new()
        }
        _ => format!(
            "q 0.5 0 0 0 k 10 10 180 {band} re f /GOP gs /CA cs 0.7 scn 10 10 180 {band} re f \
             /CB cs 0.4 scn 10 10 180 {band} re f Q\n"
        ),
    };
    let mut obj = 40u32;
    for (i, name) in names.iter().enumerate() {
        let i = i as u32;
        let S140Row {
            space: sp,
            mask,
            gs: g,
            what,
        } = s140_row(name);
        let sp = sp.as_str();
        let y = 10 + (n - 1 - i) * H;
        let (space, data) = s140_space(sp, &mut extra);
        let gd = if mask == "state" {
            format!("{g} /SMask << /Type /Mask /S /Luminosity /G 21 0 R >>")
        } else {
            g
        };
        gsd.push((format!("G{i}"), format!("<< {gd} >>")));
        let mut row = if what == "fill" {
            let fill: String = S140_TINT
                .iter()
                .enumerate()
                .map(|(k, &t)| {
                    let col = if sp == "A" {
                        format!("/CA cs {} scn", fmt(f64::from(t) / 255.0))
                    } else {
                        format!("0 0 0 {} k", fmt(f64::from(t) / 255.0))
                    };
                    format!("{col} {} 0 {} 1 re f ", fmt(k as f64 / 7.0), fmt(1.0 / 7.0))
                })
                .collect();
            format!("q 140 0 0 16 20 {y} cm /G{i} gs {fill}Q\n")
        } else {
            let (head, data) = if what == "stencil" {
                (
                    "/Type /XObject /Subtype /Image /Width 7 /Height 1 /BitsPerComponent 1 \
                     /ImageMask true"
                        .to_string(),
                    vec![0u8],
                )
            } else {
                (
                    format!(
                        "/Type /XObject /Subtype /Image /Width 7 /Height 1 /BitsPerComponent 8 \
                         /ColorSpace {space}{}",
                        if mask == "own" { " /SMask 20 0 R" } else { "" }
                    ),
                    data,
                )
            };
            extra.insert(obj, stream(&head, &data));
            xo.push((format!("I{i}"), format!("{obj} 0 R")));
            obj += 1;
            let mut draw = format!("/I{i} Do");
            if what == "form" || what == "formgrp" {
                let grp = if what == "formgrp" {
                    " /Group << /S /Transparency >>"
                } else {
                    ""
                };
                extra.insert(
                    obj,
                    stream(
                        &format!(
                            "/Type /XObject /Subtype /Form /BBox [0 0 1 1]{grp} /Resources 8 0 R"
                        ),
                        format!("/I{i} Do").as_bytes(),
                    ),
                );
                xo.push((format!("F{i}"), format!("{obj} 0 R")));
                obj += 1;
                draw = format!("/F{i} Do");
            }
            let fill = match (what, sp) {
                ("stencil", "M") => "0 1 0 0 k ",
                ("stencil", _) => "/CA cs 1 scn ",
                _ => "",
            };
            format!("q 140 0 0 16 20 {y} cm /G{i} gs {fill}{draw} Q\n")
        };
        if name.ends_with("-ko") {
            extra.insert(
                obj,
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [10 {y} 190 {}] /Group << /S \
                         /Transparency /I false /K true >> /Resources 8 0 R",
                        y + 20
                    ),
                    row.as_bytes(),
                ),
            );
            xo.push((format!("F{i}"), format!("{obj} 0 R")));
            obj += 1;
            row = format!("/F{i} Do\n");
        }
        let back_color = if *name == "tr-own-R-op" {
            "/CA cs 0.5 scn"
        } else {
            "0.5 0 0 0 k"
        };
        let back = format!("q /GH gs {back_color} 10 {y} 180 20 re f Q\n");
        if name.starts_with("tr-") {
            let iso = if name.ends_with("-niso") {
                "false"
            } else {
                "true"
            };
            extra.insert(
                obj,
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [10 {y} 190 {}] /Group << /S \
                         /Transparency /I {iso} >> /Resources 7 0 R",
                        y + 20
                    ),
                    format!("{back}{row}").as_bytes(),
                ),
            );
            xo.push((format!("T{i}"), format!("{obj} 0 R")));
            obj += 1;
            row = format!("/T{i} Do\n");
        } else if name.starts_with("trp-") {
            row = format!("{back}{row}");
        }
        content.push_str(&row);
    }
    let res = |keep: &str| -> Vec<u8> {
        let g: Vec<String> = gsd.iter().map(|(k, v)| format!("/{k} {v}")).collect();
        let x: Vec<String> = xo
            .iter()
            .filter(|(k, _)| keep.contains(&k[..1]))
            .map(|(k, v)| format!("/{k} {v}"))
            .collect();
        format!(
            "<< /ColorSpace << /CA 10 0 R /CB 11 0 R /CC 12 0 R /CN 13 0 R >> /ExtGState << {} \
             >> /XObject << {} >> >>",
            g.join(" "),
            x.join(" ")
        )
        .into_bytes()
    };
    extra.insert(7, res("IF"));
    extra.insert(8, res("I"));
    extra.insert(9, res("IFT"));
    s140_write(&extra, (200, height), &content, "9 0 R")
}

/// The rows of case 1 by the sets of `case1_syn.py`: (set, row names).
type Case1Rows = &'static [(&'static str, &'static [&'static str])];

/// The rows of case 1 by the result classes. The Lab rows (`own-L-*`, `nomask-L-op`) are not
/// included: a Lab image differs from gs even without a mask.
///
const CASE1_MATCH: Case1Rows = &[
    (
        "main",
        &[
            "own-A-op",
            "own-C-op",
            "own-B-op",
            "own-K-op",
            "own-K-op-opm0",
            "own-G-op",
            "own-N-op",
            "own-A-noop",
            "nomask-A-op",
            "own-A-op-ca05",
            "own-A-noop-mul",
            "nomask-A-op-mul",
            "sm-A-noop",
            "sm-fillA-op",
            "sm-fillK-op",
            "own-K-noop-mul",
            "nomask-stencilM-op",
            "own-Bk-op",
            "own-K-op-matte",
        ],
    ),
    (
        "nospot",
        &[
            "own-K-op",
            "own-K-noop-mul",
            "own-G-op",
            "sm-K-op",
            "nomask-stencilM-op",
            "sm-fillK-op",
            "own-Bk-op",
            "own-NMK-op",
            "own-NMK-noop",
        ],
    ),
    (
        "spaces",
        &[
            "own-IK-op",
            "own-IG-op",
            "own-XA-op",
            "own-NMK-op",
            "own-XN-op",
            "nomask-R-op",
            "nomask-IR-op",
            "nomask-IW-op",
            "nomask-IK-op",
            "nomask-IP-op",
            "nomask-IG-op",
            "nomask-IG1-op",
            "nomask-CG-op",
            "nomask-CR-op",
            "nomask-XK-op",
            "nomask-XR-op",
            "nomask-XA-op",
            "own-R-noop",
            "own-XK-noop",
            "own-R-noop-mul",
            "own-XK-noop-mul",
            "own-IK-noop-mul",
            "own-IG-noop-mul",
            "own-IR-noop",
            "own-IP-noop",
            "own-CG-noop",
            "own-XR-noop",
            "own-IR-noop-mul",
            "own-XG-noop",
            "own-XN-noop",
            "own-XIG-noop",
            "own-XIK-noop",
            "sm-formgrp-A-op",
        ],
    ),
    (
        "trans",
        &[
            "tr-nomask-A-op",
            "tr-sm-fillA-op",
            "tr-own-K-op",
            "tr-own-A-op-ko",
            "trp-own-K-op",
            "trp-own-G-op",
        ],
    ),
];

/// R1a: an own `/SMask` + `op` outside the gs overprint space.
const CASE1_SPACE: Case1Rows = &[
    (
        "spaces",
        &[
            "own-R-op",
            "own-IR-op",
            "own-IW-op",
            "own-IP-op",
            "own-IG1-op",
            "own-CG-op",
            "own-CR-op",
            "own-XK-op",
            "own-XR-op",
            "own-XG-op",
            "own-XIG-op",
            "own-XIK-op",
            "own-R-op-mul",
            "own-XK-op-mul",
            "own-IR-op-mul",
        ],
    ),
    ("trans", &["tr-own-R-op"]),
];

/// R2: an own `/SMask` + `op` + a mode other than Normal in the gs overprint space.
const CASE1_MODE: Case1Rows = &[
    (
        "main",
        &[
            "own-A-op-mul",
            "own-A-op-dark",
            "own-K-op-mul",
            "own-A-op-screen",
            "own-K-op-lum",
        ],
    ),
    ("nospot", &["own-K-op-mul", "own-Bk-op-mul", "own-K-op-lum"]),
    (
        "spaces",
        &[
            "own-IK-op-mul",
            "own-IG-op-mul",
            "own-Bk-op-mul",
            "own-G-op-mul",
            "own-N-op-mul",
        ],
    ),
];

/// R3: an image or a stencil with `op` under a state mask.
const CASE1_STATE: Case1Rows = &[
    (
        "main",
        &[
            "sm-A-op",
            "sm-K-op",
            "sm-stencilA-op",
            "sm-A-op-mul",
            "sm-stencilM-op",
            "sm-Bk-op",
        ],
    ),
    ("nospot", &["sm-stencilM-op"]),
    ("spaces", &["sm-R-op", "sm-form-A-op"]),
    ("trans", &["tr-sm-A-op"]),
];

/// O12: an image group with `op` and an own `/SMask` over a transparent background. The rows `trp-`
/// (here and in [`CASE1_MATCH`]) are a background and an image directly on a page without spot
/// colourants and without a page group: the only place where the former path went through U′ at 16
/// bits.
const CASE1_O12: Case1Rows = &[(
    "trans",
    &[
        "tr-own-A-op",
        "tr-own-A-op-niso",
        "tr-own-Bk-op",
        "trp-own-A-op",
        "trp-own-Bk-op",
    ],
)];

const O12_WHY: &str = "О12: группа изображения с op и своей /SMask над прозрачным фоном — gs \
                       не меняет цвет нерисуемых каналов (§11.3.6, §11.7.4.2)";

/// The PDF of a case 1 row: one row per page; `-matte` is the `/Matte` of the own mask (for
/// Separation `/Matte` is `R10+`, hence DeviceCMYK; a zero one: the colourant is not less than
/// `/Matte`, no O3 at 16 bits).
fn case1_pdf(set: &str, name: &str) -> Vec<u8> {
    let matte = name.ends_with("-matte").then_some("[0 0 0 0]");
    s140_pdf(set, &[name], matte)
}

/// The rows of the step 0 synthetics, `tiffsep` and `psdcmyk16` at 72 ppi; the gs mode = gs for
/// each. Classes: standard = gs ([`CASE1_MATCH`]); a gs-mode kind record ([`CASE1_SPACE`],
/// [`CASE1_MODE`], [`CASE1_STATE`]); O12 ([`CASE1_O12`]). `own-K-op-lum` = gs with the R2 record
/// ([`BY_STANDARD_SAME`]): of the set `main` at 8 bits, of `nospot` at both bit depths.
///
fn case1() -> Vec<Case> {
    let classes: [(Case1Rows, Expect); 5] = [
        (CASE1_MATCH, Expect::Match),
        (CASE1_SPACE, Expect::StandardRec("image_smask_op_space")),
        (CASE1_MODE, Expect::StandardRec("image_smask_op_mode")),
        (CASE1_STATE, Expect::StandardRec("image_state_mask_op")),
        (CASE1_O12, Expect::StandardBy(11, O12_WHY)),
    ];
    let mut cases = Vec::new();
    for (rows, expect) in classes {
        for (set, names) in rows {
            for name in *names {
                let mut c = case_pdf(format!("С1-{set}-{name}"), case1_pdf(set, name))
                    .expect(expect)
                    .gs_mode_as_gs();
                c.only72 = true;
                match c.name.as_str() {
                    "С1-main-own-K-op-lum" => c = c.expect(Expect::Match).on_psd(expect),
                    "С1-nospot-own-K-op-lum" => c = c.expect(Expect::Match),
                    _ => {}
                }
                cases.push(c);
            }
        }
    }
    cases
}

/// The own render of a case 1 row: the plates, the codes of the records
/// [`ifpdf_render::GS_MODE_RECORDS`], the count of O12 and of the image group closings by the set
/// of the drawn ones (`Spent::image_drawn_close`, decision 4).
fn case1_run(
    pdf: &[u8],
    bits: Bits,
    gs_mode: bool,
    rollback: ifpdf_render::Rollback,
) -> (gsref::Rendered, Vec<&'static str>, u64, u64) {
    let doc = open(pdf);
    let page = doc.page(1).expect("page 1").expect("page 1");
    let mut options = common::gs_options(72);
    options.bits = bits;
    common::gs_rules(&mut options, gs_mode);
    options.rollback = rollback;
    let r = render(&doc, &page, &options).expect("render");
    let records = ifpdf_render::GS_MODE_RECORDS
        .iter()
        .filter(|g| {
            r.warnings
                .iter()
                .any(|w| w.code == ifpdf_color::BY_STANDARD && w.text == g.text)
        })
        .map(|g| g.code)
        .collect();
    let plates = match bits {
        Bits::Eight => to_gsref(&r.plates),
        Bits::Sixteen => to_gsref_psd(&r.plates),
    };
    (
        plates,
        records,
        r.spent.compose_gs_differs[11],
        r.spent.image_drawn_close,
    )
}

//
//
fn case1_kinds(pdf: &[u8], bits: Bits) -> ([u64; ifpdf_render::COLOR_KINDS], gsref::Rendered) {
    let doc = open(pdf);
    let page = doc.page(1).expect("page 1").expect("page 1");
    let mut options = common::gs_options(72);
    options.bits = bits;
    let counts = render(&doc, &page, &options)
        .expect("render")
        .spent
        .color_gs_differs;
    for kind in ColorKind::ALL {
        if counts[kind.index()] > 0 {
            options.color_gs = options.color_gs.with(kind);
        }
    }
    let r = render(&doc, &page, &options).expect("render with the kinds");
    let plates = match bits {
        Bits::Eight => to_gsref(&r.plates),
        Bits::Sixteen => to_gsref_psd(&r.plates),
    };
    (counts, plates)
}

/// The sample of the plate `plate` in the column `col` of a case 1 row (72 ppi: columns of 20 px
/// from x 20, the middle of the row is y 26).
fn case1_at(r: &gsref::Rendered, plate: &str, col: u32) -> u32 {
    let p = r
        .plates
        .iter()
        .find(|p| p.name == plate.as_bytes())
        .unwrap_or_else(|| panic!("no plate {plate}"));
    let i = (26 * r.width + 30 + 20 * col) as usize;
    match &p.ink {
        gsref::Samples::U8(v) => u32::from(v[i]),
        gsref::Samples::U16(v) => u32::from(v[i]),
    }
}

//
//
//
//
#[test]
fn case1_rules() {
    let none = ifpdf_render::Rollback::default;
    let classes: [(Case1Rows, Option<&str>, bool); 5] = [
        (CASE1_MATCH, None, false),
        (CASE1_SPACE, Some("image_smask_op_space"), false),
        (CASE1_MODE, Some("image_smask_op_mode"), false),
        (CASE1_STATE, Some("image_state_mask_op"), false),
        (CASE1_O12, None, true),
    ];
    let mut bad = Vec::new();
    for (rows, code, o12) in classes {
        for (set, names) in rows {
            for name in *names {
                let pdf = case1_pdf(set, name);
                for bits in [Bits::Eight, Bits::Sixteen] {
                    let (r, records, n, _) = case1_run(&pdf, bits, false, none());
                    let want: Vec<&str> = code.into_iter().collect();
                    if records != want || (n > 0) != o12 {
                        bad.push(format!(
                            "{set}/{name} {bits:?}: записи {records:?}, ждали {want:?}; О12 {n}"
                        ));
                    }
                    // B6: a repeat gives the same plates; the gs mode without a count.
                    let (again, ..) = case1_run(&pdf, bits, false, none());
                    let (gs, _, gs_n, _) = case1_run(&pdf, bits, true, none());
                    let (gs_again, ..) = case1_run(&pdf, bits, true, none());
                    if plates_hash(&r) != plates_hash(&again)
                        || plates_hash(&gs) != plates_hash(&gs_again)
                        || gs_n != 0
                    {
                        bad.push(format!(
                            "{set}/{name} {bits:?}: repeat or count of the gs mode"
                        ));
                    }
                    // Standard ≠ the gs mode is legal only if the kind count > 0 and the standard
                    // with all kinds with a count in the set = the gs mode.
                    //
                    if code.is_none() && !o12 && plates_hash(&r) != plates_hash(&gs) {
                        let (counts, with_kinds) = case1_kinds(&pdf, bits);
                        if counts.iter().all(|&n| n == 0)
                            || plates_hash(&with_kinds) != plates_hash(&gs)
                        {
                            bad.push(format!(
                                "{set}/{name} {bits:?}: standard ≠ gs mode (count of kinds {counts:?})"
                            ));
                        }
                    }
                }
            }
        }
    }
    // The standard values, step 0 (an opaque mask), 8 bits: (set, row, gs mode, [(plate, sample)]).
    type Value = (
        &'static str,
        &'static str,
        bool,
        &'static [(&'static str, u32)],
    );
    let values: [Value; 7] = [
        // A2: §11.7.4.3, Multiply at SpotA 0.7 under the drawn Cyan: C191 A179 B163.
        (
            "main",
            "own-A-op-mul",
            false,
            &[("Cyan", 191), ("SpotA", 179), ("SpotB", 163)],
        ),
        // A1a: the spot colourants are kept.
        (
            "spaces",
            "own-R-op",
            false,
            &[("Cyan", 0), ("SpotA", 179), ("SpotB", 102)],
        ),
        // A3: = R1.
        (
            "main",
            "sm-A-op",
            false,
            &[("Cyan", 127), ("SpotA", 0), ("SpotB", 102)],
        ),
        (
            "main",
            "sm-K-op",
            false,
            &[("Cyan", 0), ("Black", 0), ("SpotA", 179), ("SpotB", 102)],
        ),
        // A2 without spot colourants: the standard and the gs mode.
        ("nospot", "own-K-op-mul", false, &[("Cyan", 127)]),
        ("nospot", "own-Bk-op-mul", false, &[("Cyan", 191)]),
        ("nospot", "own-Bk-op-mul", true, &[("Cyan", 127)]),
    ];
    for (set, name, gs_mode, want) in values {
        let (r, ..) = case1_run(&case1_pdf(set, name), Bits::Eight, gs_mode, none());
        for (plate, v) in want {
            let have = case1_at(&r, plate, 0);
            if have != *v {
                bad.push(format!(
                    "{set}/{name} режим gs {gs_mode}: {plate} {have}, ждали {v}"
                ));
            }
        }
    }
    // A1, the set `trans`: the standard is the formula of §11.3.6 over a transparent background (C
    // 0.5 × ½: 64, 16 bits 16384) ± 1 in each column.
    for (bits, want) in [(Bits::Eight, 64), (Bits::Sixteen, 16384)] {
        for name in ["tr-own-A-op", "tr-own-A-op-niso", "tr-own-A-op-ko"] {
            let (r, ..) = case1_run(&case1_pdf("trans", name), bits, false, none());
            for col in 0..7 {
                let have = case1_at(&r, "Cyan", col);
                if have.abs_diff(want) > 1 {
                    bad.push(format!(
                        "trans/{name} {bits:?} ст. {col}: C {have}, ждали {want} ± 1"
                    ));
                }
            }
        }
    }
    // Rollbacks: the flag changes the gs mode (otherwise it ≠ gs) and does not touch the standard.
    type Flag = (&'static str, &'static str, fn(&mut ifpdf_render::Rollback));
    let flags: [Flag; 3] = [
        ("spaces", "own-R-op", |r| r.image_smask_op_space_kept = true),
        ("main", "own-A-op-mul", |r| {
            r.image_smask_op_mode_kept = true
        }),
        ("main", "sm-A-op", |r| r.image_state_mask_op_kept = true),
    ];
    for (set, name, set_flag) in flags {
        let pdf = case1_pdf(set, name);
        for bits in [Bits::Eight, Bits::Sixteen] {
            let mut rollback = none();
            set_flag(&mut rollback);
            let hash = |gs, rb| plates_hash(&case1_run(&pdf, bits, gs, rb).0);
            if hash(true, rollback) == hash(true, none()) {
                bad.push(format!(
                    "{set}/{name} {bits:?}: the rollback does not change the gs mode"
                ));
            }
            if hash(false, rollback) != hash(false, none()) {
                bad.push(format!(
                    "{set}/{name} {bits:?}: the rollback changes the standard"
                ));
            }
        }
    }
    // A1a: the same object on a page without spot colourants: no record.
    let (_, records, ..) = case1_run(&case1_pdf("nospot", "own-R-op"), Bits::Eight, false, none());
    if !records.is_empty() {
        bad.push(format!("nospot/own-R-op: records {records:?}"));
    }
    // Decision 4: the image group is closed by the set of the drawn ones
    // (`Spent::image_drawn_close` > 0) only when it is not all the channels of the layer; for a
    // process object on a page without spot colourants all are drawn: no closings.
    let drawn_close: [(&str, &str, bool); 5] = [
        ("nospot", "own-Bk-op", true),
        ("nospot", "own-NMK-op", true),
        ("main", "own-A-op", true),
        ("nospot", "own-K-op", false),
        ("nospot", "own-K-noop-mul", false),
    ];
    for (set, name, closes) in drawn_close {
        let pdf = case1_pdf(set, name);
        for bits in [Bits::Eight, Bits::Sixteen] {
            let (.., n) = case1_run(&pdf, bits, false, none());
            if (n > 0) != closes {
                bad.push(format!(
                    "{set}/{name} {bits:?}: closes by the set of drawn ones {n}, expected {}",
                    if closes { "> 0" } else { "0" }
                ));
            }
        }
    }
    //
    //
    //
    //
    let pairs: [(&str, &str, &str); 7] = [
        ("main", "sm-A-op", "own-A-op"),
        ("main", "sm-K-op", "own-K-op"),
        ("main", "sm-Bk-op", "own-Bk-op"),
        ("spaces", "sm-R-op", "own-R-op"),
        ("trans", "tr-sm-A-op", "tr-own-A-op"),
        ("main", "sm-A-op-mul", "own-A-op-mul"),
        ("spaces", "sm-form-A-op", "own-A-op"),
    ];
    for (set, state, own) in pairs {
        let (a, ..) = case1_run(&case1_pdf(set, state), Bits::Eight, false, none());
        let (b, ..) = case1_run(&case1_pdf(set, own), Bits::Eight, false, none());
        match max_differ(&a, &b) {
            Some(d) if d <= 1 => {}
            other => bad.push(format!(
                "{set}: {state} ≠ {own} (R3 = R1, tolerance 1): difference {other:?}"
            )),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ---------------------------------------------------------------- case 3

/// An ICC profile with Lab data: v2.1, class `spac`, the data and PCS are Lab, `A2B0` and `B2A0`
/// are an identity lut16 (grid 2).
///
fn s140_lab_icc() -> Vec<u8> {
    let be = |v: u32| v.to_be_bytes();
    let s15 = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let mut desc = b"desc".to_vec();
    let text = b"S1-40 Lab identity\0";
    desc.extend([0; 4]);
    desc.extend(be(text.len() as u32));
    desc.extend(text);
    desc.extend([0; 4 + 4 + 3 + 67]);
    let mut cprt = b"text".to_vec();
    cprt.extend([0; 4]);
    cprt.extend(b"PD\0");
    let mut wtpt = b"XYZ ".to_vec();
    wtpt.extend([0; 4]);
    for v in [0.9642, 1.0, 0.8249] {
        wtpt.extend(s15(v));
    }
    let mft2 = || {
        let mut d = b"mft2".to_vec();
        d.extend([0; 4]);
        d.extend([3, 3, 2, 0]);
        for i in 0..3 {
            for j in 0..3 {
                d.extend(s15(if i == j { 1.0 } else { 0.0 }));
            }
        }
        d.extend(2u16.to_be_bytes());
        d.extend(2u16.to_be_bytes());
        for _ in 0..3 {
            d.extend([0, 0, 0xff, 0xff]);
        }
        for i in 0..2u16 {
            for j in 0..2u16 {
                for k in 0..2u16 {
                    for v in [i, j, k] {
                        d.extend((v * 65535).to_be_bytes());
                    }
                }
            }
        }
        for _ in 0..3 {
            d.extend([0, 0, 0xff, 0xff]);
        }
        d
    };
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", desc),
        (b"cprt", cprt),
        (b"wtpt", wtpt),
        (b"A2B0", mft2()),
        (b"B2A0", mft2()),
    ];
    let count = tags.len() as u32;
    let off = 128 + 4 + 12 * tags.len();
    let (mut table, mut body) = (Vec::new(), Vec::new());
    for (sig, mut data) in tags {
        while data.len() % 4 != 0 {
            data.push(0);
        }
        table.extend_from_slice(sig);
        table.extend(be((off + body.len()) as u32));
        table.extend(be(data.len() as u32));
        body.extend(data);
    }
    let mut head = be((off + body.len()) as u32).to_vec();
    head.extend([0; 4]);
    head.extend([2, 0x10, 0, 0]);
    head.extend(b"spacLab Lab ");
    for v in [2026u16, 1, 1, 0, 0, 0] {
        head.extend(v.to_be_bytes());
    }
    head.extend(b"acsp");
    head.extend([0; 24 + 4]);
    for v in [0.9642, 1.0, 0.8249] {
        head.extend(s15(v));
    }
    head.extend([0; 4 + 16 + 28]);
    assert_eq!(head.len(), 128);
    head.extend(be(count));
    head.extend(table);
    head.extend(body);
    head
}

/// The `/CS` space of the mask group of case 3: the value of `/CS` (Device by name, CIE by a page
/// object) and the number of components; `none` is without `/CS`.
fn case3_space(cs: &str) -> (Option<&'static str>, usize) {
    match cs {
        "none" => (None, 0),
        "gray" => (Some("/DeviceGray"), 1),
        "rgb" => (Some("/DeviceRGB"), 3),
        "cmyk" => (Some("/DeviceCMYK"), 4),
        "iccS" => (Some("10 0 R"), 3),
        "iccW" => (Some("11 0 R"), 3),
        "iccG" => (Some("12 0 R"), 1),
        "iccP" => (Some("13 0 R"), 4),
        "iccL" => (Some("14 0 R"), 3),
        "CalRGB" => (Some("15 0 R"), 3),
        "CalGray" => (Some("16 0 R"), 1),
        "Lab" => (Some("17 0 R"), 3),
        other => panic!("no space {other}"),
    }
}

/// The Device twin of a CIE `/CS` space with the same number of components (R4: the mask `/CS`
/// profile is not applied: the mask is the same); for a Device space and without `/CS`: `None`.
fn case3_twin(cs: &str) -> Option<&'static str> {
    match cs {
        "none" | "gray" | "rgb" | "cmyk" => None,
        _ => Some(match case3_space(cs).1 {
            1 => "gray",
            3 => "rgb",
            _ => "cmyk",
        }),
    }
}

/// The `/CS` of the mask group is Lab or ICCBased with Lab data (the note of §11.6.6).
fn case3_lab(cs: &str) -> bool {
    matches!(cs, "Lab" | "iccL")
}

/// The mask content: tiles of 20 × 20 pt.
///
///
fn case3_content(kind: &str) -> Vec<String> {
    let lab = [
        "50 0 0",
        "100 0 0",
        "0 0 0",
        "50 60 0",
        "70 -40 50",
        "30 20 -60",
        "90 -10 80",
    ];
    match kind {
        "dev" => [
            "0.5 0.5 0.5 rg",
            "1 0 0 rg",
            "0 1 0 rg",
            "0 0 1 rg",
            "0.2 0.4 0.6 rg",
            "0.5 g",
            "0 0 0 0.5 k",
            "/S cs 0.5 0.5 0.5 sc",
            "/S cs 0.2 0.4 0.6 sc",
        ]
        .map(String::from)
        .to_vec(),
        "lab" => lab.iter().map(|v| format!("/L cs {v} sc")).collect(),
        "iccl" => lab.iter().map(|v| format!("/IL cs {v} sc")).collect(),
        "mk2" => [
            "0.5 0.5 0.5",
            "1 0 0",
            "0 1 0",
            "0 0 1",
            "0.2 0.2 0.2",
            "0.8 0.8 0.8",
        ]
        .iter()
        .map(|v| format!("/C cs {v} sc"))
        .collect(),
        other => panic!("no content {other}"),
    }
}

/// The page of case 3: K 100 % under a state mask (`/S /Luminosity`, with `alpha` `/Alpha` and
/// tiles with `ca` 0.5), a mask group with `/CS cs` and `/BC bc`, the content `kind`; the last
/// column of the mask frame is empty: the background `/BC`. The K value at the tile centre is the
/// mask.
fn case3_pdf(cs: &str, bc: Option<&str>, kind: &str, alpha: bool) -> Vec<u8> {
    const CAL_RGB: &str = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] \
                           /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 \
                           0.9505] >>]";
    const CAL_GRAY: &str = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]";
    const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]";
    let wide: &[u8] = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");
    let paints = case3_content(kind);
    let (space, _) = case3_space(cs);
    let mut objects: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    // Spaces and profiles: those named in `/CS` or in the content.
    let mut used = Vec::new();
    if let Some(space) = space.filter(|s| s.ends_with(" R")) {
        used.push(space.split(' ').next().unwrap().parse::<u32>().unwrap());
    }
    let text = paints.join(" ");
    for (name, num) in [("/S cs", 10), ("/IL cs", 14), ("/L cs", 17)] {
        if text.contains(name) && !used.contains(&num) {
            used.push(num);
        }
    }
    for num in &used {
        let (array, profile): (String, Option<Vec<u8>>) = match num {
            10 => ("[/ICCBased 20 0 R]".into(), Some(stream("/N 3", SRGB))),
            11 => ("[/ICCBased 21 0 R]".into(), Some(stream("/N 3", wide))),
            12 => ("[/ICCBased 22 0 R]".into(), Some(stream("/N 1", GREY))),
            13 => ("[/ICCBased 23 0 R]".into(), Some(stream("/N 4", PSO))),
            14 => (
                "[/ICCBased 24 0 R]".into(),
                Some(stream(
                    "/N 3 /Range [0 100 -128 127 -128 127]",
                    &s140_lab_icc(),
                )),
            ),
            15 => (CAL_RGB.into(), None),
            16 => (CAL_GRAY.into(), None),
            _ => (LAB.into(), None),
        };
        objects.insert(*num, array.into_bytes());
        if let Some(profile) = profile {
            objects.insert(num + 10, profile);
        }
    }
    let cols = paints.len() as u32 + 1;
    let (x0, y0, width) = (20, 10, 20 * cols);
    let mut tiles = String::new();
    for (k, paint) in paints.iter().enumerate() {
        let pre = if alpha { "/H gs " } else { "" };
        tiles.push_str(&format!(
            "q {pre}{paint} {} {y0} 20 20 re f Q\n",
            x0 + 20 * k as u32
        ));
    }
    let mut spaces = String::new();
    for (name, num) in [("S", 10), ("IL", 14), ("L", 17)] {
        if used.contains(&num) {
            spaces.push_str(&format!("/{name} {num} 0 R "));
        }
    }
    if let Some(space) = space {
        spaces.push_str(&format!("/C {space}"));
    }
    let group = match space {
        Some(space) => format!("/S /Transparency /CS {space}"),
        None => "/S /Transparency".into(),
    };
    objects.insert(
        5,
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{x0} {y0} {} {}] /Group << {group} >> \
                 /Resources << /ColorSpace << {spaces} >> /ExtGState << /H << /ca 0.5 >> >> >>",
                x0 + width,
                y0 + 20
            ),
            tiles.as_bytes(),
        ),
    );
    let mut smask = format!(
        "/Type /Mask /S /{} /G 5 0 R",
        if alpha { "Alpha" } else { "Luminosity" }
    );
    if let Some(bc) = bc {
        smask.push_str(&format!(" /BC {bc}"));
    }
    objects.insert(6, format!("<< /SMask << {smask} >> >>").into_bytes());
    s140_write(
        &objects,
        (x0 + width + 20, 40),
        &format!("q /M gs 0 0 0 1 k {x0} {y0} {width} 20 re f Q"),
        "<< /ExtGState << /M 6 0 R >> >>",
    )
}

/// Name, the mask group `/CS`, `/BC`, the content, `/S /Alpha`.
///
///
const CASE3: &[(&str, &str, Option<&str>, &str, bool)] = &[
    ("m-none", "none", None, "dev", false),
    ("m-gray-0", "gray", Some("[0]"), "dev", false),
    ("m-gray-1", "gray", Some("[1]"), "dev", false),
    ("m-rgb-0", "rgb", Some("[0 0 0]"), "dev", false),
    ("m-rgb-bc", "rgb", Some("[0.2 0.4 0.6]"), "dev", false),
    ("m-cmyk-k", "cmyk", Some("[0 0 0 1]"), "dev", false),
    ("m-iccS-0", "iccS", Some("[0 0 0]"), "dev", false),
    ("m-iccS-bc", "iccS", Some("[0.2 0.4 0.6]"), "dev", false),
    ("m-iccS", "iccS", None, "dev", false),
    ("m-iccW-0", "iccW", Some("[0 0 0]"), "dev", false),
    ("m-iccG-0", "iccG", Some("[0]"), "dev", false),
    ("m-iccG-1", "iccG", Some("[1]"), "dev", false),
    ("m-iccP-k", "iccP", Some("[0 0 0 1]"), "dev", false),
    ("m-iccP", "iccP", None, "dev", false),
    ("m-CalRGB-0", "CalRGB", Some("[0 0 0]"), "dev", false),
    ("m-CalRGB-bc", "CalRGB", Some("[0.2 0.4 0.6]"), "dev", false),
    ("m-CalGray-0", "CalGray", Some("[0]"), "dev", false),
    ("m-Lab-0", "Lab", Some("[0 0 0]"), "dev", false),
    ("mk2-iccS", "iccS", None, "mk2", false),
    ("mk2-rgb", "rgb", None, "mk2", false),
    ("lab-none", "none", None, "lab", false),
    ("lab-rgb-bc", "rgb", Some("[50 40 -30]"), "lab", false),
    ("lab-Lab", "Lab", None, "lab", false),
    ("lab-Lab-100", "Lab", Some("[100 0 0]"), "lab", false),
    ("lab-Lab-bc", "Lab", Some("[50 40 -30]"), "lab", false),
    ("lab-Lab-half", "Lab", Some("[0.5 0.5 0.5]"), "lab", false),
    ("lab-iccL", "iccL", None, "iccl", false),
    ("lab-iccL-bc", "iccL", Some("[50 40 -30]"), "iccl", false),
    ("lab-rgb-iccl", "rgb", Some("[50 40 -30]"), "iccl", false),
    ("alpha-none", "none", None, "lab", true),
    ("alpha-rgb", "rgb", None, "dev", true),
    ("alpha-iccS", "iccS", None, "dev", true),
    ("alpha-CalRGB", "CalRGB", Some("[0 0 0]"), "dev", true),
    ("alpha-Lab", "Lab", Some("[50 0 0]"), "lab", true),
    ("alpha-iccL", "iccL", None, "iccl", true),
];

/// The masks of case 3 ([`CASE3`]), `tiffsep` and `psdcmyk16` at 72 ppi: own = gs, the gs mode =
/// gs (a mask without colour management, as gs, no record).
///
fn case3() -> Vec<Case> {
    CASE3
        .iter()
        .map(|(name, cs, bc, kind, alpha)| {
            let mut c =
                case_pdf(format!("С3-{name}"), case3_pdf(cs, *bc, kind, *alpha)).gs_mode_as_gs();
            c.only72 = true;
            c
        })
        .collect()
}

/// For a mask with a CIE `/CS` space (ICCBased, CalRGB, CalGray, Lab) the plates are the same as
/// for the Device twin with the same number of components (R4: the `/CS` profile is not applied),
/// at 8 and 16 bits, in both modes; the gs mode = the standard mode; there is no `pdf.by_standard`
/// record; for Lab and ICCBased Lab there is one mask warning — the §11.6.6 `pdf.content` note of
/// a luminosity mask and of an alpha mask, never `pdf.gs_reading` — for the others there is none;
/// a render repeat gives the same plates.
///
#[test]
fn case3_rules() {
    let run = |pdf: &[u8], bits: Bits, gs_mode: bool| {
        let doc = open(pdf);
        let page = doc.page(1).expect("page 1").expect("page 1");
        let mut options = common::gs_options(72);
        options.bits = bits;
        common::gs_rules(&mut options, gs_mode);
        let r = render(&doc, &page, &options).expect("render");
        let plates = match bits {
            Bits::Eight => to_gsref(&r.plates),
            Bits::Sixteen => to_gsref_psd(&r.plates),
        };
        (plates_hash(&plates), r.warnings)
    };
    let mut bad = Vec::new();
    for (name, cs, bc, kind, alpha) in CASE3 {
        let pdf = case3_pdf(cs, *bc, kind, *alpha);
        let twin = case3_twin(cs).map(|device| case3_pdf(device, *bc, kind, *alpha));
        for bits in [Bits::Eight, Bits::Sixteen] {
            let (hash, warnings) = run(&pdf, bits, false);
            let (gs_hash, _) = run(&pdf, bits, true);
            let (again, _) = run(&pdf, bits, false);
            if gs_hash != hash {
                bad.push(format!("{name} {bits:?}: gs mode ≠ standard mode"));
            }
            if again != hash {
                bad.push(format!(
                    "{name} {bits:?}: a repeated render gives other plates"
                ));
            }
            if let Some(twin) = &twin
                && run(twin, bits, false).0 != hash
            {
                bad.push(format!(
                    "{name} {bits:?}: ≠ the Device twin ({:?})",
                    case3_twin(cs)
                ));
            }
            if warnings.iter().any(|w| w.code == ifpdf_color::BY_STANDARD) {
                bad.push(format!("{name} {bits:?}: there is pdf.by_standard"));
            }
            let reading = warnings.iter().any(|w| {
                w.code == "pdf.gs_reading"
                    && w.text.starts_with("soft mask: the /CS of the mask group")
            });
            let excluded = warnings
                .iter()
                .any(|w| w.code == "pdf.content" && w.text.starts_with("soft mask group: /"));
            let lab = case3_lab(cs);
            let want = (false, lab);
            if (reading, excluded) != want {
                bad.push(format!(
                    "{name} {bits:?}: Lab mask warnings (gs_reading, §11.6.6) {:?}, expected \
                     {want:?}",
                    (reading, excluded)
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

fn text(t: Text, col: Col, f: impl FnOnce(&mut Fill)) -> Item {
    let mut p = Fill::default();
    f(&mut p);
    Item::Text(Box::new(t), col, p)
}

/// T: text in the compositor (step 5b): a glyph is an object, like a fill; `TK` knockout (§10,
/// T1–T5 §15); a show under a state mask (§7.2, Z5); overprint; a text clip; Type 3 glyphs with
/// `d1` and `d0` and TrueType.
fn texts() -> Vec<Case> {
    let mut cases = Vec::new();
    let m = Col::Cmyk([0, 255, 0, 0]);
    let half = |p: &mut Fill| p.ca = Some("0.5".into());
    let square = |shows: &[&str], tk: Option<bool>| Text {
        shows: shows.iter().map(|s| s.to_string()).collect(),
        tk,
        ..Text::default()
    };
    let state_mask = |content: Vec<Item>| Item::Mask(content, Mask::default());
    let mut standard = Vec::new();
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("Т-{name}"), &sc));
    // T1–T5 §15: two squares with an overlap on cyan.
    for (name, tk) in [
        ("tk", None),
        ("tk-false", Some(false)),
        ("tk-true", Some(true)),
    ] {
        add(
            &format!("{name}-перекрытие"),
            on(vec![fill(C), text(square(&["aa"], tk), m.clone(), half)]),
        );
        add(
            &format!("{name}-два-показа"),
            on(vec![
                fill(C),
                text(square(&["a", "a"], tk), m.clone(), half),
            ]),
        );
        add(
            &format!("{name}-multiply"),
            on(vec![
                fill(C),
                text(square(&["aa"], tk), m.clone(), |p| {
                    p.ca = Some("0.5".into());
                    p.mode = Some("Multiply".into());
                }),
            ]),
        );
        add(
            &format!("{name}-полосы"),
            on(vec![fill(C), text(square(&["b"], tk), m.clone(), half)]),
        );
        add(
            &format!("{name}-d0"),
            on(vec![fill(C), text(square(&["cc"], tk), m.clone(), half)]),
        );
        if tk == Some(false) {
            add(
                &format!("{name}-под-маской"),
                on(vec![
                    fill(C),
                    state_mask(vec![fill(Col::Gray(150))]),
                    text(square(&["a", "a"], tk), m.clone(), half),
                ]),
            );
        }
        let multiply = |p: &mut Fill| p.mode = Some("Multiply".into());
        let masked_multiply = |shows: &[&str]| {
            on(vec![
                fill(X),
                state_mask(vec![fill(Col::Gray(200))]),
                text(square(shows, tk), m.clone(), multiply),
            ])
        };
        if tk == Some(false) {
            // `TK` false under a mask: by the standard (ISO 32000-1 §9.3.8, §11.6.4.3 NOTE) the
            // glyphs are separate objects under the mask, the overlap is masked twice; gs puts a
            // show into one group. The twin is the same glyphs as separate shows.
            standard.push(
                case(
                    format!("Т-{name}-под-маской-multiply"),
                    &masked_multiply(&["aa"]),
                )
                .standard_as(
                    "ISO 32000-1 §9.3.8: TK false: the glyphs are their own objects under a mask",
                    &masked_multiply(&["a", "a"]),
                ),
            );
        } else {
            add(
                &format!("{name}-под-маской-multiply"),
                masked_multiply(&["aa"]),
            );
        }
        add(
            &format!("{name}-sans"),
            on(vec![
                fill(C),
                text(
                    Text {
                        face: Face::Sans,
                        shows: vec!["AV".into()],
                        tk,
                        ..Text::default()
                    },
                    m.clone(),
                    half,
                ),
            ]),
        );
    }
    add(
        "ca1",
        on(vec![
            fill(C),
            text(square(&["aa"], None), m.clone(), |_| {}),
        ]),
    );
    // `TK` true under a state mask: by the standard (ISO 32000-1 §9.3.8) each glyph is masked, a
    // later one knocks out an earlier one; where shows overlap, gs draws the later one without the
    // mask. The twin is `TK` false, one show: the glyphs of one show are one group (§7.2).
    for tk in [None, Some(true)] {
        let name = if tk.is_some() { "tk-true" } else { "tk" };
        standard.push(
            case(
                format!("Т-{name}-под-маской"),
                &on(vec![
                    fill(C),
                    state_mask(vec![fill(Col::Gray(150))]),
                    text(square(&["a", "a"], tk), m.clone(), half),
                ]),
            )
            .standard_as(
                "ISO 32000-1 §9.3.8: TK true: the glyphs are masked each",
                &on(vec![
                    fill(C),
                    state_mask(vec![fill(Col::Gray(150))]),
                    text(square(&["aa"], Some(false)), m.clone(), half),
                ]),
            ),
        );
    }
    // `TK` true, `ca` 1 under a mask: by the standard a `TK` group, each glyph under the mask, a
    // later show knocks out an earlier one; gs masks the later show over the earlier one. The twin
    // is `TK` false, one show.
    standard.push(
        case(
            "Т-ca1-под-маской",
            &on(vec![
                fill(C),
                state_mask(vec![fill(Col::Gray(150))]),
                text(square(&["a", "a"], None), m.clone(), |_| {}),
            ]),
        )
        .standard_as(
            "ISO 32000-1 §9.3.8: TK true: the TK group also at ca 1",
            &on(vec![
                fill(C),
                state_mask(vec![fill(Col::Gray(150))]),
                text(square(&["aa"], Some(false)), m.clone(), |_| {}),
            ]),
        ),
    );
    add(
        "sans-ca1",
        on(vec![
            fill(X),
            text(
                Text {
                    face: Face::Sans,
                    shows: vec!["Hg".into()],
                    ..Text::default()
                },
                K.clone(),
                |_| {},
            ),
        ]),
    );
    // A glyph in the compositor is an outline in an integer origin with a 'centre' fill (T1):
    // sizes, rotation, a glyph larger than the bitmap threshold.
    for (name, size, tm) in [
        ("sans-5", 5, None),
        ("sans-13", 13, None),
        ("sans-поворот", 7, Some("0.8 0.6 -0.6 0.8 3 1.5 Tm")),
        ("sans-большой", 400, Some("1 0 0 1 -120 -60 Tm")),
    ] {
        add(
            name,
            on(vec![
                fill(X),
                text(
                    Text {
                        face: Face::Sans,
                        shows: vec!["Hgo".into()],
                        size,
                        tm: tm.map(Into::into),
                        ..Text::default()
                    },
                    K.clone(),
                    |_| {},
                ),
            ]),
        );
    }
    // The feature 'transparent painting' of a FreeType glyph (measurement of step 5g): it is given
    // by alphas (`ca`, `CA`) and a mode outside Normal, Darken, Lighten; `op` only together with
    // Darken or Lighten. A row of slanted edges, size 24, on a 200 × 40 pt page.
    //
    type Set = fn(&mut Fill);
    let flags: [(&str, Set); 6] = [
        ("ca", |p| p.ca = Some("0.9999999".into())),
        ("CA", |p| p.extra = Some("/CA 0.9999999".into())),
        ("op", |p| {
            p.op = true;
            p.opm = Some(1);
        }),
        ("multiply", |p| p.mode = Some("Multiply".into())),
        ("darken", |p| p.mode = Some("Darken".into())),
        ("darken-op", |p| {
            p.mode = Some("Darken".into());
            p.op = true;
            p.opm = Some(1);
        }),
    ];
    for (name, f) in flags {
        let mut sc = on(vec![text(
            Text {
                face: Face::Sans,
                shows: vec!["WAVMNKXZWAVMN".into()],
                size: 24,
                tm: Some("0.99 0.12 -0.12 0.99 3 6 Tm".into()),
                ..Text::default()
            },
            K.clone(),
            f,
        )]);
        sc.size = Some((200, 40));
        add(&format!("sans-признак-{name}"), sc);
    }
    // Type 3: `d0`: the procedure draws directly on the compositor device, the feature is at its
    // fill and stroke (as for a path, with `op`); `d1` with a cache: without the feature; `d1` with
    // a cache refusal (300 pt): with the feature.
    //
    let ca: Set = |p| p.ca = Some("0.9999999".into());
    let op: Set = |p| {
        p.op = true;
        p.opm = Some(1);
    };
    let tilted = "0.99 0.12 -0.12 0.99 3 4 Tm";
    for (name, shows, size, tm, f) in [
        ("d0-ca", "bbbbbb", 30, tilted, ca),
        ("d0-op", "bbbbbb", 30, tilted, op),
        ("d1-ca", "aaaaaa", 30, "1 0 0 1 3 4 Tm", ca),
        ("d1-op", "aaaaaa", 30, "1 0 0 1 3 4 Tm", op),
        (
            "d1-большой-ca",
            "a",
            300,
            "0.99 0.12 -0.12 0.99 -40 -100 Tm",
            ca,
        ),
    ] {
        let mut sc = on(vec![text(
            Text {
                face: Face::Slanted,
                shows: vec![shows.into()],
                size,
                tm: Some(tm.into()),
                stroke: Some("0 0 0 1 K".into()),
                ..Text::default()
            },
            K.clone(),
            f,
        )]);
        sc.size = Some((200, 40));
        add(&format!("t3-признак-{name}"), sc);
    }
    // A nested `BT…ET`: a Type 3 glyph calls a form with `/Group`, with its own text inside. The
    // `BT…ET` records are by levels: the `ET` of the form does not close the `TK` group of the
    // outer text (ISO 32000-1 §9.3.8: the group is the whole outer text object). gs complains
    // ('Text group pushed but no ET found'): the `ET` of the form removes its text group. The twin
    // is `TK` false, one glyph: there is no `TK` group, the standard output is the same.
    //
    let nested = |tk: Option<bool>, shows: &[&str], ca: Option<&str>| {
        on(vec![
            fill(C),
            text(
                Text {
                    face: Face::Nested,
                    shows: shows.iter().map(|s| s.to_string()).collect(),
                    size: 9,
                    tk,
                    ..Text::default()
                },
                m.clone(),
                |p| p.ca = ca.map(Into::into),
            ),
        ])
    };
    standard.push(
        case("Т-вложенный-bt", &nested(None, &["d"], Some("0.5")))
            .standard_as(
                "ISO 32000-1 §9.3.8: группа TK — весь внешний текст, вложенный ET её не снимает",
                &nested(Some(false), &["d"], Some("0.5")),
            )
            .complaint(),
    );
    add("вложенный-bt-ca1", nested(None, &["dd"], None));
    // A `d0` glyph with overlapping fills and an image in a `d0` glyph (item 5): without a mask and
    // under a state mask, `TK` true and false.
    let nested_masked = |tk: Option<bool>, shows: &[&str]| {
        on(vec![
            fill(C),
            state_mask(vec![fill(Col::Gray(150))]),
            text(
                Text {
                    face: Face::Nested,
                    shows: shows.iter().map(|s| s.to_string()).collect(),
                    size: 9,
                    tk,
                    ..Text::default()
                },
                m.clone(),
                half,
            ),
        ])
    };
    // Measurement: a `d0` glyph under a mask at `TK` true and an image without a mask matched gs.
    // The overlap of the fills of one `d0` glyph under a mask at `TK` false (by the standard a
    // glyph is one object) composes once in the glyph's knockout group (gs agrees, measure `p4`
    // `t3_d0_parts_sm`). An image in a glyph shown under a mask is drawn as on the page, its own
    // object under the mask (ISO 32000-2 11.6.4.3); it matches gs.
    //
    for (name, glyph) in [("d0-полосы", "e"), ("изобр-в-глифе", "i")] {
        add(name, nested(None, &[glyph], Some("0.5")));
        add(
            &format!("{name}-tk-false"),
            nested(Some(false), &[glyph], Some("0.5")),
        );
        standard.push(case(
            format!("Т-{name}-под-маской"),
            &nested_masked(None, &[glyph]),
        ));
        // Each paint under the show's mask in the glyph's group, the group at mask 1:
        // `psdcmyk16` equals gs too (it was within 257 with the group under the mask).
        standard.push(case(
            format!("Т-{name}-под-маской-tk-false"),
            &nested_masked(Some(false), &[glyph]),
        ));
    }
    // A group and a soft mask inside a `d1` glyph with a cache (item 9): the glyph's transparency
    // is ignored (ISO 32000-2 9.6.4). gs = the glyph without the mask (measure `p4`, `t3_d1_sm*`):
    // the mask cases match. gs draws nothing of a glyph whose form is a transparency group and
    // complains (`t3_d1_grp*`): by the standard as the same glyph whose form has no `/Group` (the
    // dictionary blanked, the offsets kept).
    let group: &[u8] = b"/Group << /S /Transparency >> /Resources << /ExtGState";
    for (suffix, ca) in [("", Some("0.5")), ("-ca1", None)] {
        standard.push(case(
            format!("Т-маска-в-глифе-d1{suffix}"),
            &nested(None, &["m"], ca),
        ));
        let pdf = scene::pdf(&nested(None, &["g"], ca));
        let mut twin = pdf.clone();
        if let Some(at) = pdf.windows(group.len()).position(|w| w == group) {
            twin[at..at + "/Group << /S /Transparency >>".len()].fill(b' ');
        }
        assert_ne!(twin, pdf, "the d1 group case: no /Group to blank");
        standard.push(
            case_pdf(format!("Т-группа-в-глифе-d1{suffix}"), pdf)
                .standard_as_pdf("ISO 32000-2 9.6.4", twin)
                .complaint(),
        );
    }
    // A mask in a glyph and one strip: `d1` with a cache ignores the mask (as above); `d0` is drawn
    // by the mask path, by the standard. The test `glyph_collects_own_level`: the 'draft' draws
    // `d1` as without it.
    standard.push(case(
        "Т-маска-полоса-d1",
        &nested(None, &["n"], Some("0.5")),
    ));
    // gs paints the mask of the `d0` glyph `o` with the first device component of the text colour
    // (gs 153, the twin 208). The twin is the same mask and strip outside a glyph, the text colour
    // set before `gs`, the glyph matrix (size 9, `1 1 Td`, FontMatrix 0.001) written out; the mask
    // group in page space with its fill under that matrix. On `psdcmyk16` the twin itself differs
    // from gs by at most 2 in the masked pixels, as the other masks with a CMYK colour
    // ([`MASK_CMYK`]; measured with the twin as a 'matched' case).
    let glyph = "0.009 0 0 0.009 1 1 cm";
    let d0_twin = on(vec![
        fill(C),
        Item::Raw("q".into()),
        Item::State("/ca 0.5".into()),
        Item::Raw("0 1 0 0 k".into()),
        Item::Mask(
            vec![Item::Raw(format!("q {glyph} 0 0 500 1000 re f Q"))],
            Mask {
                bc: vec!["1".into()],
                ..Mask::default()
            },
        ),
        Item::Raw(format!("{glyph} 0 0 900 700 re f Q")),
    ]);
    let mut d0 = case("Т-маска-полоса-d0", &nested(None, &["o"], Some("0.5")))
        .standard_as("ISO 32000-2 §9.6.4, §11.6.5.1, §11.6.6", &d0_twin);
    d0.twin16_within = Some((2, MASK_CMYK));
    standard.push(d0);
    // Type 1 (`/FontFile`): the same FreeType path.
    for (name, size, ca) in [("type1", 9, None), ("type1-ca", 13, Some("0.5"))] {
        add(
            name,
            on(vec![
                fill(X),
                text(
                    Text {
                        face: Face::Type1,
                        shows: vec!["AA".into()],
                        size,
                        ..Text::default()
                    },
                    K.clone(),
                    |p| p.ca = ca.map(Into::into),
                ),
            ]),
        );
    }
    // Overprint: over a spot colourant; with `ca` 0.5, a `TK` group at overprint (§10).
    for (name, ca) in [("оп", None), ("оп-ca", Some("0.5"))] {
        add(
            name,
            on(vec![
                fill(Col::SepA(180)),
                text(square(&["aa"], None), m.clone(), |p| {
                    p.op = true;
                    p.ca = ca.map(Into::into);
                }),
            ]),
        );
    }
    // The show string is inserted into `(…) Tj` as is: `a) Tj <operators> (a` is a second show
    // after the operators. `TK` with `op` and different show colours (over a spot colourant, `ca`
    // 0.5).
    add(
        "tk-оп-цвета",
        on(vec![
            fill(Col::SepA(180)),
            text(square(&["a) Tj 1 0 0 0 k (a"], None), m.clone(), |p| {
                p.op = true;
                p.ca = Some("0.5".into());
            }),
        ]),
    );
    // A `Tr` 4 → 0 change inside `BT…ET` (`ca` 0.5, `TK` true).
    add(
        "tk-tr4-tr0",
        on(vec![
            fill(C),
            text(
                Text {
                    shows: vec!["a) Tj 0 Tr (a".into()],
                    render: 4,
                    ..Text::default()
                },
                m.clone(),
                half,
            ),
        ]),
    );
    // `ca` outside [0, 1] at a `TK` group (`unit()`): gs complains and clamps, 1.5 is drawn as 1
    // with a drawn note.
    standard.push(
        case(
            "Т-tk-ca-1.5",
            &on(vec![
                fill(C),
                text(square(&["a", "a"], None), m.clone(), |p| {
                    p.ca = Some("1.5".into())
                }),
            ]),
        )
        .complaint(),
    );
    // A text clip: `Tr` 7 and 4 with a fill under it.
    for (name, render, ca) in [("tr7", 7, None), ("tr4-ca", 4, Some("0.5"))] {
        add(
            name,
            on(vec![
                fill(C),
                text(
                    Text {
                        face: Face::Sans,
                        shows: vec!["HV".into()],
                        render,
                        clip_fill: Some(Col::Cmyk([0, 0, 255, 0])),
                        ..Text::default()
                    },
                    m.clone(),
                    |p| p.ca = ca.map(Into::into),
                ),
            ]),
        );
    }
    add(
        "tr3",
        on(vec![
            fill(C),
            text(
                Text {
                    shows: vec!["aa".into()],
                    render: 3,
                    ..Text::default()
                },
                m.clone(),
                half,
            ),
        ]),
    );
    // In groups and in a mask.
    add(
        "в-выбивающей-группе",
        on(vec![
            fill(C),
            Item::Group(
                vec![
                    fill_with(K50, half),
                    text(square(&["aa"], None), m.clone(), half),
                ],
                Group {
                    knockout: true,
                    ..Group::default()
                },
            ),
        ]),
    );
    add(
        "в-маске",
        on(vec![
            fill(C),
            state_mask(vec![text(square(&["aa"], None), Col::Gray(255), half)]),
            fill(K),
        ]),
    );
    cases.extend(standard);
    cases
}

/// `pdf.by_standard` about a state mask at an own `/SMask` only if something is drawn after the
/// image under the same mask (otherwise there is no difference from gs).
///
#[test]
fn glyph_collects_own_level() {
    // A `d1` glyph with a cache accumulates only the fills of the level of its own `d1`.
    // Transparency set inside a `d1` glyph is ignored (ISO 32000-2 9.6.4), so the mask strip is
    // the glyph's shape: the 'draft' path collects it at its own level and gives the plates of the
    // path without the 'draft'.
    let cases = all();
    let case = cases
        .iter()
        .find(|c| c.name == "Т-маска-полоса-d1")
        .expect("case");
    let plates = |ppi: u32, draft: bool| {
        let mut options = common::gs_options(ppi);
        options.draft = draft;
        ours(&case.pdf, &options).expect("render").0
    };
    for ppi in [72, 300] {
        let (draft, plain) = (plates(ppi, true), plates(ppi, false));
        assert_eq!(draft.plates.len(), plain.plates.len(), "{ppi} ppi: plates");
        for (a, b) in draft.plates.iter().zip(&plain.plates) {
            assert!(
                a.name == b.name && a.ink == b.ink,
                "{ppi} ppi, {}: d1 in the draft ≠ d1 without it",
                String::from_utf8_lossy(&a.name)
            );
        }
    }
}

#[test]
fn smask_state_note_only_with_later_object() {
    let cases = all();
    let codes = |name: &str| {
        let case = cases.iter().find(|c| c.name == name).expect("case");
        ours(&case.pdf, &common::gs_options(72)).expect("render").1
    };
    assert!(!codes("Из-smask-под-маской").contains(&ifpdf_color::BY_STANDARD));
    assert!(codes("Из-smask-под-маской-и-заливка").contains(&ifpdf_color::BY_STANDARD));
}

/// A stroke: a path from the tile corner, the operator, the stroke colour, fills (`B`, `b`), a
/// line, the `ExtGState` body.
/// `/SA` is not set: an explicit `false`: otherwise below 150 ppi gs adjusts by itself, and the own
/// render does not (the `pdf.by_standard` record of the stroke count, table 52). A shading `shade`
/// by an operation: `sh` under a clip `path` (`1 1 8 8 re` by default) or a path fill with a
/// pattern (`pattern`) with the state `f`.
fn shade(shade: Shade, pattern: bool, path: Option<&str>, f: impl FnOnce(&mut Fill)) -> Item {
    let mut p = Fill::default();
    f(&mut p);
    Item::Shade(
        Box::new(Shading {
            shade,
            pattern,
            path: path.map(str::to_string),
            stroke: None,
        }),
        p,
    )
}

/// A triangle with fractional vertices inside the operation: the edge is off the grid at every ppi.
const TRIANGLE: &str = "1.3 1.2 m 8.7 2.1 l 4.4 8.6 l h";

/// A rectangle with edges x = 1.88 and 8.2: at 72, 150, 300 and 600 ppi the edge touches a column
/// by less than a half; with a pattern in a shading group gs loses it (measurement `pat`: pixels
/// outside the path frame rounded to the nearest integers).
const QUAD: &str = "1.88 1.2 m 8.2 1.2 l 8.2 8.7 l 1.88 8.7 l h";

/// Sh: shadings in the compositor (step 5g): H1–H5 and SP4 of §15, axial and radial with alpha and
/// modes (idempotent and not), overprint (OPM of a shading is 0), under a soft mask, in groups and
/// in the mask content; a shading pattern as in gs without a temporary shading group, in it by the
/// standard (gs trims the edge and loses overprint; the twin is `sh` under a clip by the same
/// path); `B` with a shading pattern without an implicit group and in it (`R10+`).
///
fn shadings() -> Vec<Case> {
    let mut cases = Vec::new();
    let ca = |v: &'static str| move |p: &mut Fill| p.ca = Some(v.into());
    let mode = |m: &'static str| move |p: &mut Fill| p.mode = Some(m.into());
    let mode_ca = |m: &'static str, v: &'static str| {
        move |p: &mut Fill| {
            p.mode = Some(m.into());
            p.ca = Some(v.into());
        }
    };
    let op = |opm: u8, extra: Option<&'static str>| {
        move |p: &mut Fill| {
            p.op = true;
            p.opm = Some(opm);
            if let Some(extra) = extra {
                p.extra = Some(extra.into());
            }
        }
    };
    let none = |_: &mut Fill| {};
    let mut add = |name: &str, items: Vec<Item>| cases.push(case(format!("Ш-{name}"), &on(items)));
    // §15: H1–H3, H5 are `sh` with solid K; H4 is a pattern (in a shading group, below).
    add(
        "H1",
        vec![fill(C), shade(Shade::FlatK, false, None, ca("0.5"))],
    );
    add(
        "H2",
        vec![
            fill(C),
            shade(Shade::FlatK, false, None, mode_ca("Multiply", "0.5")),
        ],
    );
    add(
        "H3",
        vec![fill(C), shade(Shade::FlatK, false, None, mode("Screen"))],
    );
    add(
        "H3-ca",
        vec![
            fill(C),
            shade(Shade::FlatK, false, None, mode_ca("Screen", "0.5")),
        ],
    );
    for v in ["0.3", "0.1", "0.998"] {
        add(
            &format!("H5-ca{v}"),
            vec![shade(Shade::FlatK, false, None, ca(v))],
        );
    }
    // Axial and radial: alpha, modes idempotent (directly) and not (a knockout group).
    add("рампа-K", vec![shade(Shade::RampK, false, None, none)]);
    add(
        "рампа-K-ca",
        vec![fill(C), shade(Shade::RampK, false, None, ca("0.5"))],
    );
    add(
        "рампа-C-multiply",
        vec![fill(M), shade(Shade::RampC, false, None, mode("Multiply"))],
    );
    add(
        "рампа-C-darken",
        vec![fill(X), shade(Shade::RampC, false, None, mode("Darken"))],
    );
    add(
        "рампа-C-darken-ca",
        vec![
            fill(X),
            shade(Shade::RampC, false, None, mode_ca("Darken", "0.5")),
        ],
    );
    add(
        "радиальный-M",
        vec![fill(C), shade(Shade::RadialM, false, None, none)],
    );
    add(
        "радиальный-M-luminosity-ca",
        vec![
            fill(C),
            shade(Shade::RadialM, false, None, mode_ca("Luminosity", "0.7")),
        ],
    );
    add(
        "радиальный-M-screen",
        vec![
            fill(K50),
            shade(Shade::RadialM, false, None, mode("Screen")),
        ],
    );
    add(
        "радиальный-M-difference-ca",
        vec![
            fill(X),
            shade(Shade::RadialM, false, None, mode_ca("Difference", "0.6")),
        ],
    );
    add(
        "рампа-K-AIS",
        vec![
            fill(C),
            shade(Shade::RampK, false, None, |p| {
                p.ca = Some("0.5".into());
                p.ais = true;
            }),
        ],
    );
    add(
        "треугольник-ca",
        vec![
            fill(C),
            shade(Shade::RampK, false, Some(TRIANGLE), ca("0.5")),
        ],
    );
    // Overprint: a spot colourant keeps C; CMYK is OPM 0, and at OPM 1 too (all process ones).
    add(
        "рампа-B-op",
        vec![fill(C), shade(Shade::RampB, false, None, op(1, None))],
    );
    add(
        "рампа-B-op-ca",
        vec![
            fill(C),
            shade(Shade::RampB, false, None, op(1, Some("/ca 0.5"))),
        ],
    );
    add(
        "рампа-B-op-multiply",
        vec![
            fill(C),
            shade(Shade::RampB, false, None, op(1, Some("/BM /Multiply"))),
        ],
    );
    // An idempotent mode with `op` is a temporary group of §9.1 (otherwise the mode is lost).
    add(
        "рампа-B-op-darken",
        vec![
            fill(Col::N([51, 102, 153, 25, 0, 180])),
            shade(Shade::RampB, false, None, op(1, Some("/BM /Darken"))),
        ],
    );
    add(
        "рампа-B-op-screen-ca",
        vec![
            fill(C),
            shade(
                Shade::RampB,
                false,
                None,
                op(1, Some("/BM /Screen /ca 0.5")),
            ),
        ],
    );
    add(
        "рампа-C-op-opm1",
        vec![fill(M), shade(Shade::RampC, false, None, op(1, None))],
    );
    add(
        "рампа-C-op-opm0-ca",
        vec![
            fill(M),
            shade(Shade::RampC, false, None, op(0, Some("/ca 0.5"))),
        ],
    );
    // SP4: the spot colourant B only in the shading: plate B (`sh`).
    add("SP4-sh", vec![shade(Shade::FlatB, false, None, ca("0.5"))]);
    // Under a soft mask (§7.2): a mask group, alpha 1 inside.
    let half = || {
        Item::Mask(
            vec![
                Item::Fill(Col::Gray(255), Fill::default()),
                fill(Col::Gray(100)),
            ],
            Mask::default(),
        )
    };
    add(
        "маска-рампа-K",
        vec![fill(C), half(), shade(Shade::RampK, false, None, none)],
    );
    add(
        "маска-рампа-K-ca",
        vec![fill(C), half(), shade(Shade::RampK, false, None, ca("0.5"))],
    );
    add(
        "маска-рампа-C-multiply",
        vec![
            fill(M),
            half(),
            shade(Shade::RampC, false, None, mode("Multiply")),
        ],
    );
    add(
        "маска-рампа-C-darken",
        vec![
            fill(X),
            half(),
            shade(Shade::RampC, false, None, mode("Darken")),
        ],
    );
    add(
        "маска-рампа-B-op",
        vec![
            fill(C),
            half(),
            shade(Shade::RampB, false, None, op(1, None)),
        ],
    );
    add(
        "маска-узор-K-ca",
        vec![
            fill(C),
            half(),
            shade(Shade::RampK, true, Some(TRIANGLE), ca("0.5")),
        ],
    );
    // In groups and in the mask content.
    let group = |items: Vec<Item>, isolated: bool, knockout: bool, ca: Option<&str>| {
        Item::Group(
            items,
            Group {
                isolated,
                knockout,
                ca: ca.map(str::to_string),
                ..Group::default()
            },
        )
    };
    add(
        "группа-изолированная",
        vec![
            fill(C),
            group(
                vec![fill(M), shade(Shade::RampK, false, None, ca("0.5"))],
                true,
                false,
                Some("0.7"),
            ),
        ],
    );
    add(
        "группа-выбивающая",
        vec![
            fill(C),
            group(
                vec![
                    fill(M),
                    shade(Shade::RadialM, false, None, mode_ca("Multiply", "0.5")),
                ],
                false,
                true,
                None,
            ),
        ],
    );
    add(
        "в-маске",
        vec![
            fill(C),
            Item::Mask(
                vec![shade(Shade::RampK, false, None, none)],
                Mask::default(),
            ),
            fill(K),
        ],
    );
    add(
        "в-маске-ca",
        vec![
            fill(C),
            Item::Mask(
                vec![
                    fill(Col::Gray(200)),
                    shade(Shade::RadialM, false, None, ca("0.5")),
                ],
                Mask::default(),
            ),
            fill(K),
        ],
    );
    // A shading pattern without a shading group is as in gs (the extent as for a fill, overprint is
    // present).
    add(
        "узор-рампа-K",
        vec![fill(C), shade(Shade::RampK, true, Some(TRIANGLE), none)],
    );
    add(
        "узор-радиальный-M",
        vec![fill(C), shade(Shade::RadialM, true, None, none)],
    );
    add(
        "узор-рампа-B-op",
        vec![
            fill(C),
            shade(Shade::RampB, true, Some(TRIANGLE), op(1, None)),
        ],
    );
    add(
        "узор-darken",
        vec![
            fill(X),
            shade(Shade::RampC, true, Some(TRIANGLE), mode("Darken")),
        ],
    );
    // `B` with a shading pattern without an implicit group: the shading, then the stroke.
    let fill_stroke = |shade: Shade, extra: Option<&'static str>| {
        let p = Fill {
            extra: extra.map(str::to_string),
            ..Fill::default()
        };
        Item::Shade(
            Box::new(Shading {
                shade,
                pattern: true,
                path: Some(TRIANGLE.into()),
                stroke: Some("1.5 w 0 0 0 1 K".into()),
            }),
            p,
        )
    };
    add(
        "узор-B",
        vec![fill(C), fill_stroke(Shade::RampC, Some("/SA false"))],
    );
    // The implicit group of a shading `B` (rule R1) draws.
    cases.push(case(
        "Ш-узор-B-ca",
        &on(vec![
            fill(C),
            fill_stroke(Shade::RampC, Some("/SA false /ca 0.5")),
        ]),
    ));
    // A shading pattern in a shading group (§7.4): by the standard, the twin is `sh` under a clip
    // by the same path with the same state (gs draws it as by the standard).
    let twin_pair = |name: &str, under: Option<Col>, kind: Shade, f: &dyn Fn(&mut Fill)| {
        let items = |pattern: bool| {
            let mut v = Vec::new();
            if let Some(c) = under.clone() {
                v.push(fill(c));
            }
            v.push(shade(kind, pattern, Some(QUAD), |p| f(p)));
            on(v)
        };
        case(format!("Ш-{name}"), &items(true))
            .standard_as("ISO 32000-1 §8.7.4.4, §11.7.4.3", &items(false))
            .gs_mode_as_gs()
    };
    cases.push(twin_pair("H4", Some(C), Shade::FlatK, &|p| {
        p.ca = Some("0.5".into())
    }));
    cases.push(twin_pair("SP4", None, Shade::FlatB, &|p| {
        p.ca = Some("0.5".into())
    }));
    cases.push(twin_pair(
        "узор-рампа-K-ca",
        Some(C),
        Shade::RampK,
        &|p| p.ca = Some("0.5".into()),
    ));
    cases.push(twin_pair(
        "узор-multiply",
        Some(M),
        Shade::RampC,
        &|p| p.mode = Some("Multiply".into()),
    ));
    // `B` with a pattern with `OP` without an implicit group; a pattern with `/Background` and
    // `sh` with a `/BBox` smaller than the clip at `ca 0.5`.
    cases.push(case(
        "Ш-узор-B-OP",
        &on(vec![
            fill(C),
            fill_stroke(Shade::RampC, Some("/SA false /OP true /op true /OPM 1")),
        ]),
    ));
    // A pattern with a background at `ca 0.5` is the `QUAD` path (the edge is touched by less than
    // a half at all ppi): gs cuts the background too with the frame of the shading group (§18.5):
    // by the standard; the twin is the same fill at `ca` 1 in a non-isolated knockout group of a
    // form with `ca 0.5` (the frame of the form group does not cut, there is no shading group).
    let background = |group: bool| {
        let paint = |p: &mut Fill| p.ca = (!group).then(|| "0.5".into());
        let item = shade(Shade::RampCBackground, true, Some(QUAD), paint);
        let item = if group {
            Item::Group(
                vec![item],
                Group {
                    knockout: true,
                    ca: Some("0.5".into()),
                    ..Group::default()
                },
            )
        } else {
            item
        };
        on(vec![fill(M), item])
    };
    cases.push(
        case("Ш-узор-фон-ca", &background(false))
            .standard_as("ISO 32000-1 §8.7.4.4, §11.7.4.3", &background(true))
            .gs_mode_as_gs(),
    );
    cases.push(case(
        "Ш-узор-фон",
        &on(vec![
            fill(M),
            shade(Shade::RampCBackground, true, None, |_| {}),
        ]),
    ));
    for (name, kind, pattern) in [
        ("sh-фон", Shade::RampCBackground, false),
        ("sh-BBox", Shade::RampCBBox, false),
        ("узор-BBox", Shade::RampCBBox, true),
    ] {
        for alpha in [None, Some("0.5")] {
            let suffix = if alpha.is_some() { "-ca" } else { "" };
            cases.push(case(
                format!("Ш-{name}{suffix}"),
                &on(vec![
                    fill(M),
                    shade(kind, pattern, None, |p| p.ca = alpha.map(Into::into)),
                ]),
            ));
        }
    }
    cases.push(twin_pair("узор-B-op-ca", Some(C), Shade::RampB, &|p| {
        p.op = true;
        p.opm = Some(1);
        p.ca = Some("0.5".into());
    }));
    cases.push(twin_pair(
        "узор-B-op-screen",
        Some(C),
        Shade::RampB,
        &|p| {
            p.op = true;
            p.opm = Some(1);
            p.mode = Some("Screen".into());
        },
    ));
    // A shading in ICCBased sRGB under a page group with its own space: the colours go by a link to
    // the group space, and by it also the linearity check (A4 of step 5g). For an RGB group the
    // link is the identity.
    for cs in ["/DeviceGray", "/DeviceRGB"] {
        cases.push(case(
            format!("Ш-sRGB-в-группе-{}", &cs[7..]),
            &Scene {
                page: Some(Page {
                    cs: Some(cs.into()),
                    ..Page::default()
                }),
                items: vec![shade(Shade::RampIcc, false, None, none)],
                enabler: true,
                ..Scene::default()
            },
        ));
    }
    // The linearity check under a group with its own space is by the link 'shading space → group';
    // the identity is only for equal profiles; gray into CMYK is the K curve.
    //
    let page_cs = |name: &str, kind: Shade, cs: &str| {
        case(
            format!("Ш-{name}-в-группе-{}", &cs[7..]),
            &Scene {
                page: Some(Page {
                    cs: Some(cs.into()),
                    ..Page::default()
                }),
                items: vec![shade(kind, false, None, none)],
                enabler: true,
                ..Scene::default()
            },
        )
    };
    for (name, kind) in [
        ("CMYK", Shade::RampCmyk),
        ("Gray", Shade::RampGray),
        ("RGB", Shade::RampRgb),
    ] {
        for cs in ["/DeviceGray", "/DeviceRGB", "/DeviceCMYK"] {
            cases.push(page_cs(name, kind, cs));
        }
    }
    cases.push(page_cs("B2", Shade::RampB2, "/DeviceRGB"));
    // Without a page group: gray is the K curve, CMYK is the identity.
    for (name, kind) in [("CMYK", Shade::RampCmyk), ("Gray", Shade::RampGray)] {
        cases.push(case(
            format!("Ш-{name}-без-группы"),
            &on(vec![shade(kind, false, None, none)]),
        ));
    }
    // A form group `/CS /DeviceRGB`: an isolated one is by the group link, for a non-isolated one
    // `/CS` has no effect (G5).
    for isolated in [true, false] {
        cases.push(case(
            format!("Ш-CMYK-в-форме-RGB-{}", if isolated { "I" } else { "не-I" }),
            &on(vec![Item::Group(
                vec![shade(Shade::RampCmyk, false, None, none)],
                Group {
                    isolated,
                    cs: Some("/DeviceRGB".into()),
                    ..Group::default()
                },
            )]),
        ));
    }
    cases
}

/// ShM: a shading in a soft mask and under it (step 6): a Luminosity mask, `/G` holds an axial
/// shading over the whole operation, under the mask is K 100 % over C (the K plate is the mask,
/// §8.3). The cases and their number are fixed by a commit before the first comparison with gs.
///
fn mask_shadings() -> Vec<Case> {
    let mut cases = Vec::new();
    let none = |_: &mut Fill| {};
    let sm = |v: &'static str| move |p: &mut Fill| p.extra = Some(format!("/SM {v}"));
    // `before` is before `gs` with the mask, `after` is between it and the object under the mask.
    let scene = |inner: Vec<Item>, mask: Mask, before: Vec<Item>, after: Vec<Item>| {
        let mut items = vec![fill(C)];
        items.extend(before);
        items.push(Item::Mask(inner, mask));
        items.extend(after);
        items.push(fill(K));
        on(items)
    };
    let knee = || shade(Shade::KneeCmyk, false, None, none);
    let iso = |items: Vec<Item>, cs: &str| {
        Item::Group(
            items,
            Group {
                isolated: true,
                cs: Some(cs.into()),
                ..Group::default()
            },
        )
    };
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("ШМ-{name}"), &sc));
    // M1: the `/CS` of the mask group does not affect the check.
    for (name, cs) in [
        ("gray", Some("/DeviceGray")),
        ("rgb", Some("/DeviceRGB")),
        ("cmyk", Some("/DeviceCMYK")),
        ("без-cs", None),
    ] {
        let mask = Mask {
            cs: cs.map(Into::into),
            ..Mask::default()
        };
        add(
            &format!("1-{name}"),
            scene(vec![knee()], mask, vec![], vec![]),
        );
    }
    // M2: RGB is practically linear; `/SM` inside the mask.
    for v in ["0.02", "0.001"] {
        add(
            &format!("2-rgb-sm{v}"),
            scene(
                vec![shade(Shade::RampRgb, false, None, sm(v))],
                Mask::default(),
                vec![],
                vec![],
            ),
        );
    }
    // M3: ICCBased is a service profile by the number of components.
    add(
        "3-icc-wide",
        scene(
            vec![shade(Shade::RampIccWide, false, None, none)],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "3-icc-cmyk",
        scene(
            vec![shade(Shade::RampIccCmyk, false, None, none)],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // M4: gray is the identity; a stitching function is divided only at its own boundary.
    add(
        "4-gray-sm0.2",
        scene(
            vec![shade(Shade::RampGray, false, None, sm("0.2"))],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "4-gray-сшитая-sm0.2",
        scene(
            vec![shade(Shade::StitchedGray, false, None, sm("0.2"))],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // M5: an isolated group with `/CS` in a mask: the service profile of its space. CMYK into the
    // service RGB of a group straight in the mask's gray by the 16-bit mask link with the
    // chromatic forward table of the internal CMYK profile, as under another nested group
    // (research 39 §0, §4), the §6.9 check by the same values.
    cases.push(case(
        "ШМ-5-rgb-cmyk",
        &scene(
            vec![iso(vec![knee()], "/DeviceRGB")],
            Mask::default(),
            vec![],
            vec![],
        ),
    ));
    // An RGB buffer into the internal CMYK: the 8-bit end link through the inverse table of
    // research 38 §3, then the CMYK buffer into the mask gray (§6).
    cases.push(case(
        "ШМ-5-cmyk-rgb-вложенная",
        &scene(
            vec![iso(
                vec![iso(
                    vec![
                        fill(Col::Rgb([230, 40, 10])),
                        shade(Shade::RampRgb, false, None, none),
                    ],
                    "/DeviceRGB",
                )],
                "/DeviceCMYK",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    ));
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("ШМ-{name}"), &sc));
    add(
        "5-rgb-rgb",
        scene(
            vec![iso(
                vec![shade(Shade::RampRgb, false, None, none)],
                "/DeviceRGB",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-rgb-заливки",
        scene(
            vec![iso(
                vec![
                    fill(Col::Rgb([230, 40, 10])),
                    fill_with(Col::Rgb([20, 90, 250]), |p| p.ca = Some("0.5".into())),
                ],
                "/DeviceRGB",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-cmyk-cmyk",
        scene(
            vec![iso(vec![knee()], "/DeviceCMYK")],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // Gray in a nested CMYK mask group: a link of the service profiles or only K, as for gray in a
    // CMYK group outside a mask: §18.3 does not say.
    add(
        "5-cmyk-gray",
        scene(
            vec![iso(
                vec![shade(Shade::RampGray, false, None, none)],
                "/DeviceCMYK",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-cmyk-серые-заливки",
        scene(
            vec![iso(
                vec![
                    fill(Col::Gray(200)),
                    fill_with(Col::Gray(60), |p| p.ca = Some("0.5".into())),
                ],
                "/DeviceCMYK",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-gray-rgb",
        scene(
            vec![iso(
                vec![shade(Shade::RampRgb, false, None, none)],
                "/DeviceGray",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-rgb-не-I",
        scene(
            vec![Item::Group(
                vec![knee()],
                Group {
                    cs: Some("/DeviceRGB".into()),
                    ..Group::default()
                },
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // M6: the mask state is the one captured at `gs`: (a) `/SM` after `gs` with the mask, (b)
    // before it, (v) in the same `ExtGState`; the same with `/RI`.
    for (name, keys) in [("sm", "/SM 0.2"), ("ri", "/RI /Perceptual")] {
        add(
            &format!("6а-{name}"),
            scene(
                vec![knee()],
                Mask::default(),
                vec![],
                vec![Item::State(keys.into())],
            ),
        );
        add(
            &format!("6б-{name}"),
            scene(
                vec![knee()],
                Mask::default(),
                vec![Item::State(keys.into())],
                vec![],
            ),
        );
        add(
            &format!("6в-{name}"),
            scene(
                vec![knee()],
                Mask {
                    extra: Some(keys.into()),
                    ..Mask::default()
                },
                vec![],
                vec![],
            ),
        );
    }
    // The fill colour before `gs` with the mask and a fill without a colour in the mask: what else
    // is taken from the captured state (§18.3 item 6: 'a copy of the state').
    add(
        "6-цвет",
        scene(
            vec![Item::Raw("1 1 8 8 re f".into())],
            Mask::default(),
            vec![Item::Raw("0.6 g".into())],
            vec![],
        ),
    );
    // The caller's colour at `/CS` of the mask group and in a form group with `/CS`.
    for (name, cs, color) in [
        ("6-цвет-cs-gray", Some("/DeviceGray"), "0.6 g"),
        ("6-цвет-cs-rgb", Some("/DeviceRGB"), "0.6 g"),
        ("6-цвет-cmyk", None, "0 1 0 0 k"),
        ("6-цвет-cmyk-cs-gray", Some("/DeviceGray"), "0 1 0 0 k"),
    ] {
        add(
            name,
            scene(
                vec![Item::Raw("1 1 8 8 re f".into())],
                Mask {
                    cs: cs.map(Into::into),
                    ..Mask::default()
                },
                vec![Item::Raw(color.into())],
                vec![],
            ),
        );
    }
    for (name, isolated, cs) in [
        ("6-цвет-группа-формы-cs", true, Some("/DeviceRGB")),
        ("6-цвет-группа-формы", true, None),
    ] {
        add(
            name,
            on(vec![
                fill(C),
                Item::Raw("0 0.6 0 0 k".into()),
                Item::Group(
                    vec![Item::Raw("1 1 4 8 re f".into())],
                    Group {
                        isolated,
                        cs: cs.map(Into::into),
                        ..Group::default()
                    },
                ),
            ]),
        );
    }
    // A clip at `gs` is also from the captured state: the mask shading is drawn under it, and the
    // split of the shading into trapezoids goes by its frame (corpus page `78c88a21512e` p. 1176:
    // without the caller's clip, a difference of 1 level). The mask shading is rotated; `RampGray`
    // outside the page is only for the sake of the resource `/SRampGray`.
    for (name, cm) in [
        ("6-обтравка-повёрнутый", "0.6 0.8 -0.8 0.6 3.3 -0.7"),
        ("6-обтравка-прямой", "1 0 0 1 0 0"),
    ] {
        add(
            name,
            scene(
                vec![
                    shade(Shade::RampGray, false, Some("-20 -20 1 1 re"), none),
                    Item::Raw(format!("q {cm} cm /SRampGray sh Q")),
                ],
                Mask::default(),
                vec![Item::Raw(
                    "1.3 1.2 m 9 1.6 l 8.7 6 l 7 9.2 4 8.9 1.4 7.3 c h W n".into(),
                )],
                vec![],
            ),
        );
    }
    // M7: `/BC` and `/TR` do not take part in the check.
    add(
        "7-bc",
        scene(
            vec![knee()],
            Mask {
                bc: vec!["0.3".into()],
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    );
    add(
        "7-tr",
        scene(
            vec![knee()],
            Mask {
                tr: Tr::Square,
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    );
    // M8: a page spot colourant in a mask goes through the alternate in the gray levels of the
    // mask; the same spot colourant on the page (over a tile) is 'always linear'.
    let mut spot = scene(
        vec![shade(Shade::RampB3, false, None, none)],
        Mask::default(),
        vec![shade(Shade::RampB3, false, Some("1 11 8 8 re"), none)],
        vec![],
    );
    add("8-плашка", spot.clone());
    spot.items.remove(1);
    add("8-плашка-только-в-маске", spot);
    // The object under the mask, the target of the check, is the parent buffer (§18.3): an RGB page
    // group.
    let rgb_page = |items: Vec<Item>| Scene {
        page: Some(Page {
            cs: Some("/DeviceRGB".into()),
            ..Page::default()
        }),
        items,
        enabler: true,
        ..Scene::default()
    };
    let gray_mask = || {
        Item::Mask(
            vec![fill(Col::Gray(255)), fill(Col::Gray(100))],
            Mask::default(),
        )
    };
    for (name, kind) in [("rgb", Shade::RampRgb), ("cmyk", Shade::KneeCmyk)] {
        add(
            &format!("под-маской-{name}-в-группе-rgb"),
            rgb_page(vec![fill(C), gray_mask(), shade(kind, false, None, none)]),
        );
    }
    // As in the corpus: an RGB page group; (1) in the mask a stitched gray, under it RGB; (2) a
    // mask `/BC [0]` `/CS /DeviceGray`, in it an isolated RGB group with an RGB shading, under the
    // mask a non-isolated group.
    add(
        "как-корпус-1",
        rgb_page(vec![
            fill(C),
            Item::Mask(
                vec![shade(Shade::StitchedGray, false, None, none)],
                Mask {
                    cs: Some("/DeviceGray".into()),
                    ..Mask::default()
                },
            ),
            shade(Shade::RampRgb, false, None, none),
        ]),
    );
    add(
        "как-корпус-2",
        rgb_page(vec![
            fill(C),
            Item::Mask(
                vec![iso(
                    vec![shade(Shade::RampRgb, false, None, none)],
                    "/DeviceRGB",
                )],
                Mask {
                    bc: vec!["0".into()],
                    ..Mask::default()
                },
            ),
            Item::Group(vec![fill(Col::Rgb([200, 60, 30]))], Group::default()),
        ]),
    );
    // S1a: a reset of the mask group by ISO 32000-1 §11.6.6: at `gs` with the mask `/ca 0.5 /BM
    // /Multiply` and the former state mask are already in effect; in the new mask two
    // overlapping fills are Normal mode, alpha 1, no mask.
    //
    add(
        "6-сброс",
        scene(
            vec![
                fill(Col::Gray(230)),
                fill_with(Col::Gray(60), |p| p.out = true),
            ],
            Mask::default(),
            vec![
                Item::State("/ca 0.5 /BM /Multiply".into()),
                Item::Mask(vec![fill(Col::Gray(120))], Mask::default()),
            ],
            vec![],
        ),
    );
    // S2: overprint in a nested CMYK mask group works (the buffer is subtractive): C over the whole
    // operation, then `op` OPM 1 and M as a strip: in the strip the luminosity is C + M.
    add(
        "5-cmyk-op",
        scene(
            vec![iso(
                vec![
                    fill(C),
                    Item::State("/op true /OP true /OPM 1".into()),
                    Item::Raw("0 1 0 0 k 3 1 4 8 re f".into()),
                ],
                "/DeviceCMYK",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // Zh2: a gray object in a mask group with the service RGB (Gray → Rgb) and an isolated gray
    // group inside such a group (buffer Gray → Rgb).
    add(
        "5-rgb-серые-полосы",
        scene(
            vec![iso(
                vec![Item::Raw(
                    "0.2 g 1 1 3 8 re f 0.55 g 4 1 2 8 re f 0.9 g 6 1 3 8 re f".into(),
                )],
                "/DeviceRGB",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    add(
        "5-rgb-серая-группа",
        scene(
            vec![iso(
                vec![iso(
                    vec![Item::Raw("0.3 g 1 1 4 8 re f 0.7 g 5 1 4 8 re f".into())],
                    "/DeviceGray",
                )],
                "/DeviceRGB",
            )],
            Mask::default(),
            vec![],
            vec![],
        ),
    );
    // Zh3: `AIS` and `TK` of the same `ExtGState` as `/SMask` come after `/SMask` by the gs key
    // order and do not enter the mask snapshot. `AIS` is distinguishable only by the shape plane in
    // knockout (§6.5): a knockout group in the mask, in it a white fill, then under its own mask
    // (gray 128) an isolated group with a `ca 0.5` fill in the corner. With `AIS` the group shape
    // 128 is a skip (the white stays), without `AIS` the shape is 255 and the group knocks out the
    // white. `ShM-6-ais-v-maske`: `AIS` is set in the mask stream. The former inputs (a gs
    // measurement after the commit of the expectations): the knockout of the fills of one group
    // does not look at the shape, so `AIS` is not distinguishable; a group of one `ca 0` fill in a
    // knockout parent does not knock out in gs even without `AIS`: replaced before the recompute.
    //
    let ais = |state: Option<&str>| {
        let mut inner: Vec<Item> = state.map(|s| Item::State(s.into())).into_iter().collect();
        inner.push(Item::Group(
            vec![
                fill(Col::Gray(255)),
                Item::Mask(vec![fill(Col::Gray(128))], Mask::default()),
                Item::Group(
                    vec![fill_with(Col::Gray(0), |p| {
                        p.ca = Some("0.5".into());
                        p.out = true;
                    })],
                    Group {
                        isolated: true,
                        ..Group::default()
                    },
                ),
            ],
            Group {
                knockout: true,
                ..Group::default()
            },
        ));
        inner
    };
    add(
        "6-ais",
        scene(
            ais(None),
            Mask {
                extra: Some("/AIS true".into()),
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    );
    add(
        "6-ais-в-маске",
        scene(ais(Some("/AIS true")), Mask::default(), vec![], vec![]),
    );
    // `TK`: two overlapping `ca 0.5` squares in a mask.
    add(
        "6-tk",
        scene(
            vec![text(
                Text {
                    shows: vec!["aa".into()],
                    ..Text::default()
                },
                Col::Gray(255),
                |p| p.ca = Some("0.5".into()),
            )],
            Mask {
                extra: Some("/TK false".into()),
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    );
    //
    //
    cases.push(case(
        "ШМ-1-icc",
        &scene(
            vec![knee()],
            Mask {
                cs: Some("[/ICCBased {icc} 0 R]".into()),
                ..Mask::default()
            },
            vec![],
            vec![],
        ),
    ));
    cases
}

/// The frame of the shading group for a pattern fill. A rectangle with a K pattern (`FlatK`) over
/// C; the sides are in device pixels at the case's own ppi, the fraction `d` at one side, the
/// others on integers. The twin is the same fill at `ca` 1 in a non-isolated knockout group of a
/// form with `ca 0.5` (or `/BM`) where gs does not cut. The own render is by the standard and
/// equals the gs of the twin; the `pdf.by_standard` record is present exactly when gs cuts (its
/// page reference ≠ the twin reference).
struct Frame {
    name: String,
    ppi: u32,
    page: Scene,
    twin: Scene,
}

fn frame_cases() -> Vec<Frame> {
    let mut out = Vec::new();
    // A 24 × 72 pt page is a whole number of pixels at 72, 150 and 300 ppi. Device pixels → pt: x =
    // px·72/ppi; y is from the top of the page.
    let pt = |px: f64, ppi: u32| px * 72.0 / f64::from(ppi);
    let ypt = |px: f64, ppi: u32| 72.0 - px * 72.0 / f64::from(ppi);
    let sized = |mut sc: Scene| {
        sc.size = Some((24, 72));
        sc
    };
    let rect = |l: f64, r: f64, t: f64, b: f64, ppi: u32| {
        format!(
            "{:.6} {:.6} m {:.6} {:.6} l {:.6} {:.6} l {:.6} {:.6} l h",
            pt(l, ppi),
            ypt(b, ppi),
            pt(r, ppi),
            ypt(b, ppi),
            pt(r, ppi),
            ypt(t, ppi),
            pt(l, ppi),
            ypt(t, ppi)
        )
    };
    // The integer sides at ppi: the left ≈ 2 pt, the right ≈ 7 pt, the top ≈ 65 pt from the top of
    // the page (y 7 pt), the bottom ≈ 70 (y 2 pt): inside the C fill of the tile.
    let sides = |ppi: u32| {
        let k = f64::from(ppi) / 72.0;
        (
            (2.0 * k).round(),
            (7.0 * k).round(),
            (65.0 * k).round(),
            (70.0 * k).round(),
        )
    };
    let pattern_page = |path: String, f: &dyn Fn(&mut Fill)| {
        sized(on(vec![
            fill(C),
            shade(Shade::FlatK, true, Some(&path), |p| f(p)),
        ]))
    };
    let twin_page = |path: String, group: Group| {
        sized(on(vec![
            fill(C),
            Item::Group(vec![shade(Shade::FlatK, true, Some(&path), |_| {})], group),
        ]))
    };
    let ca_group = || Group {
        knockout: true,
        ca: Some("0.5".into()),
        ..Group::default()
    };
    let half = |p: &mut Fill| p.ca = Some("0.5".into());
    let one_side = |side: usize, d: f64, ppi: u32| {
        let (l, r, t, b) = sides(ppi);
        let mut v = [l, r, t, b];
        v[side] += d;
        v
    };
    const SIDE: [&str; 4] = ["лев", "прав", "верх", "низ"];
    // R1: 72 ppi, d ∈ {¼, ½, ½ + 1/256, ¾}; R2: 150 and 300 ppi, d ∈ {¼, ¾}.
    for (ppi, ds) in [
        (72, &[0.25, 0.5, 0.5 + 1.0 / 256.0, 0.75][..]),
        (150, &[0.25, 0.75][..]),
        (300, &[0.25, 0.75][..]),
    ] {
        for (side, side_name) in SIDE.iter().enumerate() {
            for &d in ds {
                let [l, r, t, b] = one_side(side, d, ppi);
                let path = rect(l, r, t, b, ppi);
                out.push(Frame {
                    name: format!("Р1-{side_name}-{d}-{ppi}"),
                    ppi,
                    page: pattern_page(path.clone(), &half),
                    twin: twin_page(path, ca_group()),
                });
            }
        }
    }
    // R3: `sh` under a clip by the same rectangle: there is no loss at any d.
    for (side, side_name) in SIDE.iter().enumerate().take(2) {
        for d in [0.25, 0.75] {
            let [l, r, t, b] = one_side(side, d, 72);
            let path = rect(l, r, t, b, 72);
            out.push(Frame {
                name: format!("Р3-sh-{side_name}-{d}"),
                ppi: 72,
                page: sized(on(vec![
                    fill(C),
                    shade(Shade::FlatK, false, Some(&path), half),
                ])),
                twin: twin_page(path, ca_group()),
            });
        }
    }
    // R4: the left side is a curve (x0, t) → (x0, b) with the control points (x0 − a, t), (x0, b):
    // the visible edge is x0 − 4a/9 (s = ⅓), the fraction ¾ (it would be lost without the control
    // points); the first control point is 2 px left of the visible edge (a = 3.6). The path is
    // inside the tile: in the twin the `/BBox` of the form is the tile (measurement of step 6: a
    // second control point far to the right took the fill beyond the `/BBox` of the twin).
    {
        let (l, r, t, b) = sides(72);
        let a = 3.6;
        let x0 = l + 0.75 + 4.0 * a / 9.0;
        let path = format!(
            "{:.6} {:.6} m {:.6} {:.6} {:.6} {:.6} {:.6} {:.6} c {:.6} {:.6} l {:.6} {:.6} l h",
            pt(x0, 72),
            ypt(t, 72),
            pt(x0 - a, 72),
            ypt(t, 72),
            pt(x0, 72),
            ypt(b, 72),
            pt(x0, 72),
            ypt(b, 72),
            pt(r, 72),
            ypt(b, 72),
            pt(r, 72),
            ypt(t, 72)
        );
        out.push(Frame {
            name: "Р4-кривая".into(),
            ppi: 72,
            page: pattern_page(path.clone(), &half),
            twin: twin_page(path, ca_group()),
        });
    }
    // R5: `ca` 1: with Normal there is no shading group, no loss; with Multiply there is.
    for ppi in [72, 300] {
        let [l, r, t, b] = one_side(1, 0.25, ppi);
        let path = rect(l, r, t, b, ppi);
        out.push(Frame {
            name: format!("Р5-normal-{ppi}"),
            ppi,
            page: pattern_page(path.clone(), &|_| {}),
            twin: twin_page(
                path.clone(),
                Group {
                    knockout: true,
                    ..Group::default()
                },
            ),
        });
        out.push(Frame {
            name: format!("Р5-multiply-{ppi}"),
            ppi,
            page: pattern_page(path.clone(), &|p| p.mode = Some("Multiply".into())),
            twin: twin_page(
                path,
                Group {
                    knockout: true,
                    mode: Some("Multiply".into()),
                    ..Group::default()
                },
            ),
        });
    }
    // R6: a stroke with a pattern with `CA 0.5` (`2 w`, an axis-aligned segment) is a shading
    // object (before P2: 'R10'); gs measurement: the page = the twin (a stroke at `CA` 1 in a group
    // with `ca 0.5`), the group frame of a stroke is by the points with an extension, it does not
    // cut.
    for d in [0.25, 0.75] {
        let stroke = |head: &str| {
            format!(
                "q {head}/Pattern CS /PFlatK SCN 2 w {:.6} {:.6} m {:.6} {:.6} l S Q",
                pt(2.0 + d, 72),
                ypt(67.0 + d, 72),
                pt(7.0 + d, 72),
                ypt(67.0 + d, 72)
            )
        };
        let base = |items: Vec<Item>| {
            // The patterns are in the scene resources if it has a shading: a point outside the
            // tile.
            let mut v = vec![
                fill(C),
                shade(Shade::FlatK, false, Some("0 0 0 0 re"), |_| {}),
            ];
            v.extend(items);
            sized(on(v))
        };
        let page = base(vec![Item::State("/CA 0.5".into()), Item::Raw(stroke(""))]);
        let twin = base(vec![Item::Group(vec![Item::Raw(stroke(""))], ca_group())]);
        out.push(Frame {
            name: format!("Р6-обводка-{d}"),
            ppi: 72,
            page,
            twin,
        });
    }
    out
}

/// Whether the own render of the page has a `pdf.by_standard` record about the shading group frame
/// (the extent of the shading pattern is trimmed in gs).
fn frame_noted(page: &[u8], ppi: u32) -> bool {
    let doc = common::open(page);
    let page = doc.page(1).expect("page").expect("the page can be read");
    ifpdf_render::render(&doc, &page, &common::gs_options(ppi)).is_ok_and(|r| {
        r.warnings.iter().any(|w| {
            w.code == ifpdf_color::BY_STANDARD && w.text.contains("with a shading pattern")
        })
    })
}

/// The hashes R1–R5: the own render of the page: the gs plate hash of the twin and a
/// `pdf.by_standard` record ⇔ gs cuts; `pattern_frame_against_gs` writes and compares, without gs
/// `hashes` compares. The gs mode is compared with the gs of the page there too.
///
const FRAME_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/pattern_frame.tsv");

/// A row of the hash file R1–R5: name, ppi, the sha256 of the page input, the plate hash, the
/// `pdf.by_standard` record (the Russian words for yes and no).
fn frame_line(f: &Frame, page: &[u8], hash: &str, noted: bool) -> String {
    format!(
        "{}\t{}\t{}\t{hash}\t{}",
        f.name,
        f.ppi,
        gsref::hex(&gsref::sha256(page)),
        if noted { "да" } else { "нет" }
    )
}

fn read_frame_file() -> BTreeMap<String, String> {
    let text = fs::read_to_string(FRAME_FILE).unwrap_or_default();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let name = l.split('\t').next().unwrap_or_default();
            (name.to_string(), l.to_string())
        })
        .collect()
}

/// R1–R5 without gs (Zh1): the own render and the `pdf.by_standard` record are by the hash file.
fn frame_errors() -> Vec<String> {
    let file = read_frame_file();
    let mut errors = Vec::new();
    let mut seen = 0;
    for f in frame_cases().iter() {
        seen += 1;
        let page = scene::pdf(&f.page);
        let Some(want) = file.get(&f.name) else {
            errors.push(format!("{}: no row in pattern_frame.tsv; {HINT}", f.name));
            continue;
        };
        match ours(&page, &common::gs_options(f.ppi)) {
            Ok((r, _)) => {
                let noted = frame_noted(&page, f.ppi);
                let line = frame_line(f, &page, &plates_hash(&r), noted);
                if line != *want {
                    errors.push(format!("{}: свой {line}, файл {want}", f.name));
                }
            }
            Err(e) => errors.push(format!("{}: рендер {e}", f.name)),
        }
    }
    if file.len() != seen {
        errors.push(format!(
            "pattern_frame.tsv: rows {}, cases {seen}; {HINT}",
            file.len()
        ));
    }
    errors
}

/// R1–R6 against gs: the own render = gs of the twin; `pdf.by_standard` ⇔ gs of the page ≠ gs of
/// the twin (gs cuts by the shading group frame). The rows of the hash file are from the gs
/// references (the twin hash and 'cuts'); the recompute is `PDFE_RENDER_REGEN=1`.
#[test]
fn pattern_frame_against_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("pattern_frame_against_gs") {
        assert!(!regen, "regenerating the file: only with gs on macOS");
        return;
    }
    let cache = cache();
    let inputs = Temp::new("transparency-frame");
    let mut bad = Vec::new();
    let mut cut = 0;
    let cases = frame_cases();
    let file = read_frame_file();
    let mut lines = Vec::new();
    for f in &cases {
        let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, f.ppi);
        recipe.profiles = Some(Set::Gsref.recipe());
        let reference = |name: &str, pdf: &[u8]| {
            let input = input(&inputs.0, name, pdf);
            let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
            gsref::reference(&cache, &input, 1, &recipe).map(|(r, _)| plates_hash(&r))
        };
        let page = scene::pdf(&f.page);
        let twin = scene::pdf(&f.twin);
        let (Ok(gs_page), Ok(gs_twin)) = (
            reference(&f.name, &page),
            reference(&format!("{}-двойник", f.name), &twin),
        ) else {
            bad.push(format!("{}: нет эталона gs", f.name));
            continue;
        };
        let differs = gs_page != gs_twin;
        cut += usize::from(differs);
        let line = frame_line(f, &page, &gs_twin, differs);
        if !regen && file.get(&f.name) != Some(&line) {
            bad.push(format!("{}: file ≠ gs ({line}); {HINT}", f.name));
        }
        lines.push(line);
        match ours(&page, &common::gs_options(f.ppi)) {
            Ok((r, _)) => {
                let own = plates_hash(&r);
                if own != gs_twin {
                    bad.push(format!("{}: свой {own} ≠ gs двойника {gs_twin}", f.name));
                }
                // The record about the shading group frame is for fills (or strokes) with a
                // shading pattern; the other `pdf.by_standard` records are not about it.
                //
                let noted = frame_noted(&page, f.ppi);
                if noted != differs {
                    bad.push(format!(
                        "{}: pdf.by_standard record {noted}, but gs cuts {differs}",
                        f.name
                    ));
                }
            }
            Err(e) => bad.push(format!("{}: рендер {e}", f.name)),
        }
        // The gs mode: the shading group frame cuts, as in the gs of the page.
        //
        let mut options = common::gs_options(f.ppi);
        common::gs_rules(&mut options, true);
        match ours(&page, &options) {
            Ok((r, _)) if plates_hash(&r) == gs_page => {}
            Ok((r, _)) => bad.push(format!(
                "{}: режим gs {} ≠ gs страницы {gs_page}",
                f.name,
                plates_hash(&r)
            )),
            Err(e) => bad.push(format!("{}: режим gs {e}", f.name)),
        }
    }
    if regen {
        let mut text = String::from(
            "# Pattern frames: name\tppi\tsha256 of the input of the page\thash of the gs \
             plates of the twin\tgs cuts (pdf.by_standard). Recomputed only from the gs \
             references.\n",
        );
        for line in &lines {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FRAME_FILE, text).unwrap();
        eprintln!("pattern_frame.tsv regenerated");
    } else if file.len() != lines.len() {
        bad.push(format!(
            "pattern_frame.tsv: rows {}, cases {}; {HINT}",
            file.len(),
            lines.len()
        ));
    }
    let kept = if bad.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    assert!(
        bad.is_empty(),
        "R1–R6{kept}: {} of {}:\n{}",
        bad.len(),
        cases.len(),
        bad.join("\n")
    );
    eprintln!("R1–R6: {} cases, gs cuts in {cut}", cases.len());
}

fn stroke(path: &str, op: &str, color: Col, fill: Option<Col>, line: &str, gs: &str) -> Item {
    let gs = if gs.contains("/SA") {
        gs.to_string()
    } else {
        format!("/SA false {gs}").trim_end().to_string()
    };
    Item::Stroke(Box::new(Stroke {
        path: path.into(),
        op: op.into(),
        color,
        fill,
        line: line.into(),
        gs,
    }))
}

/// TO: text stroke in the compositor (step 5g): modes 1, 2, 5, 6, Liberation Sans 30 pt on a 200 ×
/// 40 pt page over a cyan background. Glyphs without overlap ('HIH') are as in gs: alphas, mode,
/// overprint, mask, the implicit group of modes 2 and 6, clip of 5 and 6. With overlap ('HH', `-14
/// Tc`) by the standard where gs (the whole show is one path) does otherwise: at `TK` false the
/// glyphs are composed with each other (ISO 32000-1 §9.3.8), the fill and the stroke are per glyph
/// (§9.3.6); the twin is the same glyphs as separate shows. The feature of a glyph path is the
/// glyph rule (`op`, `OP` at Normal do not give it).
///
fn text_strokes() -> Vec<Case> {
    let mut cases = Vec::new();
    let bg = || stroke("0 0 200 40 re", "f", K, Some(C), "", "");
    let sans = |shows: &[&str], render: u8, ops: &str, tk: Option<bool>| Text {
        face: Face::Sans,
        shows: shows.iter().map(|s| s.to_string()).collect(),
        size: 30,
        render,
        tk,
        tm: Some("1 0 0 1 4 10 Tm".into()),
        stroke: Some(ops.into()),
        ..Text::default()
    };
    let gs_of = |keys: &'static str| {
        move |p: &mut Fill| {
            p.extra = Some(format!("/SA false {keys}").trim_end().to_string());
        }
    };
    let scene = |items: Vec<Item>| {
        let mut sc = on(items);
        sc.size = Some((200, 40));
        sc
    };
    // Width 2: thinner ones at 72 ppi get the gs adjustment.
    let k_stroke = "2 w 0 0 0 1 K";
    let m_fill = M.clone();
    let mut add = |name: &str, sc: Scene| cases.push(case(format!("ТО-{name}"), &sc));
    // Without overlap: as gs.
    for (name, render, keys, tk) in [
        ("1", 1, "", None),
        ("1-CA", 1, "/CA 0.5", None),
        ("1-CA-tk-false", 1, "/CA 0.5", Some(false)),
        ("1-ca", 1, "/ca 0.5", None),
        ("1-multiply", 1, "/BM /Multiply /CA 0.7", None),
        ("1-OP", 1, "/OP true /OPM 1", None),
        ("1-OP-CA", 1, "/OP true /OPM 1 /CA 0.5", None),
        ("2", 2, "", None),
        ("2-ca-CA", 2, "/ca 0.5 /CA 0.5", None),
        ("2-ca-CA-tk-false", 2, "/ca 0.5 /CA 0.5", Some(false)),
        ("2-ca", 2, "/ca 0.5", None),
        ("2-CA", 2, "/CA 0.5", None),
        ("2-multiply", 2, "/BM /Multiply", None),
        ("2-AIS", 2, "/AIS true /ca 0.5 /CA 0.5", None),
    ] {
        add(
            name,
            scene(vec![
                bg(),
                text(
                    sans(&["HIH"], render, k_stroke, tk),
                    m_fill.clone(),
                    gs_of(keys),
                ),
            ]),
        );
    }
    // Mode 2 with `op`, `OP` and `ca` = `CA` (§11.7.4.4: a non-knockout group with
    // `CompatibleOverprint`): over a painted background gs loses the stroke. The twin is the
    // same group as a form with `/ca 0.5`: a fill by mode 2 with an invisible stroke and `op`,
    // then a stroke by mode 1 with `OP`.
    let op_keys = "/op true /OP true /OPM 1";
    let one = scene(vec![
        bg(),
        text(
            sans(&["HIH"], 2, k_stroke, None),
            m_fill.clone(),
            gs_of("/op true /OP true /OPM 1 /ca 0.5 /CA 0.5"),
        ),
    ]);
    let twin = scene(vec![
        bg(),
        Item::Group(
            vec![
                text(
                    sans(&["HIH"], 2, "[0.001 1000] 500 d 2 w 0 0 0 1 K", None),
                    m_fill.clone(),
                    gs_of(op_keys),
                ),
                text(
                    sans(&["HIH"], 1, k_stroke, None),
                    m_fill.clone(),
                    gs_of(op_keys),
                ),
            ],
            Group {
                ca: Some("0.5".into()),
                bbox: Some("[0 0 200 40]".into()),
                ..Group::default()
            },
        ),
    ]);
    let mut extra = vec![case("ТО-2-op-OP-ca-CA", &one).standard_as(
        "ISO 32000-1 §11.7.4.4: op, OP, ca = CA: a group with CompatibleOverprint",
        &twin,
    )];
    // Under a soft state mask.
    for (name, render) in [("1-маска", 1), ("2-маска", 2)] {
        add(
            name,
            scene(vec![
                bg(),
                Item::Mask(vec![fill(Col::Gray(127))], Mask::default()),
                text(
                    sans(&["HIH"], render, k_stroke, None),
                    m_fill.clone(),
                    gs_of(""),
                ),
            ]),
        );
    }
    // Clip of 5 and 6.
    for (name, render) in [("5-CA", 5), ("6-ca-CA", 6)] {
        let mut t = sans(&["HIH"], render, k_stroke, None);
        t.clip_fill = Some(Col::Cmyk([0, 0, 255, 0]));
        add(
            name,
            scene(vec![
                bg(),
                text(t, m_fill.clone(), gs_of("/ca 0.5 /CA 0.5")),
            ]),
        );
    }
    // The feature of a glyph path: alpha gives it, `OP` at Normal does not, with Darken it does;
    // for the parts of mode 2 the rule is `B` (`ca` at `CA` 1 does not give it to the stroke, `ca`
    // with `OP` does).
    let tilted = "0.99 0.12 -0.12 0.99 3 6 Tm";
    for (name, render, keys) in [
        ("признак-1-CA", 1, "/CA 0.9999999"),
        ("признак-1-OP", 1, "/OP true /OPM 1"),
        ("признак-1-darken-OP", 1, "/BM /Darken /OP true /OPM 1"),
        ("признак-2-ca", 2, "/ca 0.9999999"),
        ("признак-2-ca-OP", 2, "/ca 0.9999999 /OP true /OPM 1"),
    ] {
        let mut t = sans(&["WAVMNKXZWAVMN"], render, "2 w 0 0 0 1 K", None);
        t.tm = Some(tilted.into());
        let fill_col = if render == 2 {
            Col::Cmyk([0, 0, 0, 0])
        } else {
            K
        };
        add(name, scene(vec![text(t, fill_col, gs_of(keys))]));
    }
    // Overlap of the glyphs of a show: at `TK` true (a knockout group) and one colourant the same
    // as gs; at `TK` false or different colourants of the fill and the stroke by the standard.
    // Straight edges: for slanted ones gs also composes the pixels of narrow notches twice (§17.2
    // item 3). Size 48 on a 200 × 60 pt page: inside the strokes the fill is visible at 72 ppi too.
    let overlap = "2 w 0 0 0 1 K -20 Tc";
    let big = |shows: &[&str], render: u8, tk: Option<bool>| Text {
        size: 48,
        ..sans(shows, render, overlap, tk)
    };
    let tall = |items: Vec<Item>| {
        let mut sc = on(items);
        sc.size = Some((200, 60));
        sc
    };
    add(
        "1-CA-внахлёст",
        tall(vec![
            bg(),
            text(big(&["HH"], 1, None), m_fill.clone(), gs_of("/CA 0.5")),
        ]),
    );
    add(
        "2-ca-CA-внахлёст-одна-краска",
        tall(vec![
            bg(),
            text(big(&["HH"], 2, None), K, gs_of("/ca 0.5 /CA 0.5")),
        ]),
    );
    let standard = [
        (
            "1-CA-внахлёст-tk-false",
            1,
            "/CA 0.5",
            Some(false),
            m_fill.clone(),
            "ISO 32000-1 §9.3.8: TK false: the glyphs are composed with each other",
        ),
        (
            "2-внахлёст",
            2,
            "",
            None,
            m_fill.clone(),
            "ISO 32000-1 §9.3.6: fill and stroke per glyph",
        ),
        (
            "2-ca-CA-внахлёст",
            2,
            "/ca 0.5 /CA 0.5",
            None,
            m_fill.clone(),
            "ISO 32000-1 §9.3.6, §11.7.4.4: a glyph is its own object of fill and stroke",
        ),
        (
            "2-ca-CA-внахлёст-tk-false",
            2,
            "/ca 0.5 /CA 0.5",
            Some(false),
            K,
            "ISO 32000-1 §9.3.8, §11.7.4.4: TK false: the glyphs are composed with each other",
        ),
    ];
    for (name, render, keys, tk, col, clause) in standard {
        let one = tall(vec![
            bg(),
            text(big(&["HH"], render, tk), col.clone(), gs_of(keys)),
        ]);
        let twin = tall(vec![
            bg(),
            text(big(&["H", "H"], render, tk), col, gs_of(keys)),
        ]);
        // The gs mode is the whole show as one object, as gs.
        extra.push(
            case(format!("ТО-{name}"), &one)
                .standard_as(clause, &twin)
                .gs_mode_as_gs(),
        );
    }
    cases.extend(extra);
    cases
}

/// O: a stroke in the compositor: a stroke is one object (ISO 32000-1 §11.6.2), `CA`, `OP`,
/// mode, mask, spot colourants, groups; `B` and `b` are the implicit group of §11.7.4.4 and its
/// frame in gs; a stroke in a Type 3 glyph with `d1`; the memory of the recognizer 'gradient
/// from strokes' under the compositor. The paths are axis-aligned: the row-by-row painting
/// variant of gs under transparency does not change them.
///
fn strokes() -> Vec<Case> {
    let mut cases = Vec::new();
    let y = Col::Cmyk([0, 0, 255, 0]);
    let square = "3 3 4 4 re";
    let cross = "2 5 m 8 5 l 5 2 m 5 8 l";
    let s = |color: Col, gs: &str| stroke(square, "S", color, None, "2 w", gs);
    let b = |color: Col, gs: &str| stroke(square, "B", color, Some(M), "2 w", gs);
    let half_mask = || Item::Mask(vec![fill(Col::Gray(127))], Mask::default());
    let mut add = |name: &str, items: Vec<Item>| cases.push(case(format!("О-{name}"), &on(items)));
    // One object, alpha, mode (A, B).
    add("CA", vec![fill(C), s(K, "/CA 0.5")]);
    add(
        "крест",
        vec![fill(C), stroke(cross, "S", K, None, "2 w", "/CA 0.5")],
    );
    add(
        "пунктир-внахлёст",
        vec![
            fill(C),
            stroke("2 5 m 8 5 l", "S", K, None, "2 w 2 J [1 1] 0 d", "/CA 0.5"),
        ],
    );
    add("ca-CA", vec![fill(C), s(K, "/ca 0.3 /CA 0.7")]);
    add("AIS", vec![fill(C), s(K, "/AIS true /CA 0.5")]);
    add("multiply", vec![fill(C), s(M, "/BM /Multiply /CA 0.7")]);
    add("luminosity", vec![fill(C), s(M, "/BM /Luminosity")]);
    // Overprint (V).
    add("OP", vec![fill(C), s(M, "/OP true /op false /OPM 1")]);
    add(
        "OP-CA",
        vec![fill(C), s(M, "/OP true /op false /OPM 1 /CA 0.5")],
    );
    add(
        "op-без-OP",
        vec![fill(C), s(M, "/op true /OP false /OPM 1")],
    );
    add("OP-OPM0", vec![fill(C), s(M, "/OP true /OPM 0 /CA 0.5")]);
    add(
        "OP-пусто",
        vec![fill(C), s(Col::Cmyk([0, 0, 0, 0]), "/OP true /OPM 1")],
    );
    add(
        "OP-rgb",
        vec![fill(C), s(Col::Rgb([255, 0, 0]), "/OP true /OPM 1 /CA 0.5")],
    );
    add(
        "OP-multiply",
        vec![fill(C), s(M, "/OP true /OPM 1 /BM /Multiply")],
    );
    add(
        "плашка",
        vec![fill(Col::SepA(200)), s(Col::SepA(100), "/CA 0.5")],
    );
    add(
        "плашка-OP",
        vec![
            fill(C),
            s(Col::N([0, 0, 0, 0, 255, 0]), "/OP true /OPM 1 /CA 0.5"),
        ],
    );
    // `/BM /CompatibleOverprint`: rule 4 (K1–K12).
    add("CO-без-OP", vec![fill(C), s(M, "/BM /CompatibleOverprint")]);
    add(
        "CO-после-op",
        vec![
            fill_with(C, |p| {
                p.op = true;
                p.opm = Some(1);
            }),
            s(M, "/BM /CompatibleOverprint"),
        ],
    );
    add(
        "CO-OP",
        vec![
            fill(C),
            s(
                M,
                "/BM /CompatibleOverprint /OP true /OPM 1 /ca 0.5 /CA 0.5",
            ),
        ],
    );
    // A state mask (G).
    add("маска", vec![fill(C), half_mask(), s(K, "/ca 0.5 /CA 0.5")]);
    add(
        "маска-multiply",
        vec![fill(C), half_mask(), s(M, "/BM /Multiply")],
    );
    // Groups (E).
    add(
        "в-выбивающей",
        vec![
            fill(C),
            Item::Group(
                vec![fill(M), s(K, "/CA 0.5")],
                Group {
                    knockout: true,
                    ..Group::default()
                },
            ),
        ],
    );
    add(
        "в-изолированной-multiply",
        vec![
            fill(C),
            Item::Group(
                vec![
                    s(M, "/CA 0.5"),
                    stroke(cross, "S", K, None, "2 w", "/BM /Multiply"),
                ],
                Group {
                    isolated: true,
                    mode: Some("Multiply".into()),
                    ..Group::default()
                },
            ),
        ],
    );
    add(
        "в-маске",
        vec![
            fill(C),
            Item::Mask(
                vec![
                    fill(Col::Gray(255)),
                    stroke(cross, "S", Col::Gray(0), None, "2 w", "/CA 0.5"),
                ],
                Mask::default(),
            ),
            fill(K),
        ],
    );
    // A thin line: opaque under the compositor, as without it.
    add("0w", vec![fill(C), stroke(square, "S", K, None, "0 w", "")]);
    // The memory of the recognizer 'gradient from strokes': under the compositor a fill
    // between strokes erases it.
    let comb = |x: &str| {
        stroke(
            &format!("{x} 9 m {x} 3 l"),
            "S",
            Col::Gray(0),
            None,
            "2.4 w 0 J",
            "/SA true",
        )
    };
    add(
        "градиент-память",
        vec![
            fill(C),
            comb("5.95"),
            fill_with(M, |p| p.out = true),
            comb("7.95"),
        ],
    );
    // `B`, `b` (D, Zh).
    add("B-ca-CA", vec![fill(C), b(K, "/ca 0.5 /CA 0.5")]);
    add("B-ca.3-CA.7", vec![fill(C), b(K, "/ca 0.3 /CA 0.7")]);
    add("B-AIS", vec![fill(C), b(K, "/AIS true /ca 0.3 /CA 0.7")]);
    add("B-multiply", vec![fill(C), b(K, "/BM /Multiply")]);
    add("B-darken", vec![fill(C), b(K, "/BM /Darken")]);
    add("B-непрозрачная", vec![fill(C), b(K, "")]);
    add(
        "B-op-OP",
        vec![
            fill(C),
            b(y.clone(), "/op true /OP true /OPM 1 /ca 0.5 /CA 0.5"),
        ],
    );
    add(
        "B-op-OP-multiply",
        vec![
            fill(C),
            b(
                y.clone(),
                "/op true /OP true /OPM 1 /BM /Multiply /ca 0.3 /CA 0.3",
            ),
        ],
    );
    add(
        "B-op-OP-разные",
        vec![
            fill(C),
            b(y.clone(), "/op true /OP true /OPM 1 /ca 0.5 /CA 0.3"),
        ],
    );
    add(
        "B-OP",
        vec![
            fill(C),
            b(y.clone(), "/OP true /op false /OPM 1 /ca 0.5 /CA 0.5"),
        ],
    );
    add(
        "B-op",
        vec![
            fill(C),
            b(y.clone(), "/op true /OP false /OPM 1 /ca 0.5 /CA 0.5"),
        ],
    );
    add(
        "B-op-OP-rgb",
        vec![
            fill(C),
            stroke(
                square,
                "B",
                y.clone(),
                Some(Col::Rgb([255, 0, 0])),
                "2 w",
                "/op true /OP true /OPM 1 /ca 0.5 /CA 0.5",
            ),
        ],
    );
    add(
        "b*-дыра",
        vec![
            fill(C),
            stroke(
                "2 2 6 6 re 4 4 2 2 re",
                "b*",
                K,
                Some(M),
                "1 w",
                "/ca 0.5 /CA 0.5",
            ),
        ],
    );
    // The frame of the implicit group of `B` in gs cuts the 'ceiling' pixel of a stroke with an
    // integer boundary: it is present with adjustment (`/SA true`; below 150 ppi gs adjusts even
    // without it, measurement D1 against D15). Under a mask at Normal there is no `B` group: the
    // frame of the temporary mask group does not cut.
    for (name, gs, masked) in [
        ("ca-CA", "/SA true /ca 0.5 /CA 0.5", false),
        ("multiply", "/SA true /BM /Multiply", false),
        (
            "op-OP",
            "/SA true /op true /OP true /OPM 1 /ca 0.5 /CA 0.5",
            false,
        ),
        ("маска", "/SA true /ca 0.5 /CA 0.5", true),
        ("маска-multiply", "/SA true /BM /Multiply", true),
    ] {
        let mut items = vec![fill(C)];
        if masked {
            items.push(half_mask());
        }
        items.push(b(K, gs));
        add(&format!("B-SA-{name}"), items);
    }
    //
    //
    //
    for (name, path, line) in [
        ("угол", "2 2 m 2 8 l 8 8 l", "2 w 0 j 4 M"),
        ("квадратный-конец", "2 5 m 8 5 l", "2 w 2 J"),
        ("плоский-конец", "2 5 m 8 5 l", "2 w 0 J"),
    ] {
        add(
            &format!("B-SA-{name}"),
            vec![
                fill(C),
                stroke(path, "B", K, Some(M), line, "/SA true /ca 0.5 /CA 0.5"),
            ],
        );
    }
    add(
        "B-маска",
        vec![fill(C), half_mask(), b(K, "/ca 0.5 /CA 0.5")],
    );
    add(
        "B-маска-multiply",
        vec![fill(C), half_mask(), b(K, "/BM /Multiply")],
    );
    add(
        "B-маска-op-OP",
        vec![
            fill(C),
            half_mask(),
            b(y.clone(), "/op true /OP true /OPM 1 /ca 0.5 /CA 0.5"),
        ],
    );
    // A Type 3 glyph: a stroke in `d1` is part of the glyph (the text fill colour), in `d0` it is
    // its own.
    for (name, show) in [("d1", "a"), ("d0", "b")] {
        add(
            &format!("глиф-{name}"),
            vec![
                fill(C),
                text(
                    Text {
                        face: Face::Stroked,
                        shows: vec![show.into()],
                        ..Text::default()
                    },
                    M,
                    |p| {
                        p.ca = Some("0.5".into());
                        p.extra = Some("/SA false".into());
                    },
                ),
            ],
        );
    }
    // A text stroke (`Tr` 1, 2) inside a Type 3 glyph: in `d1` with a cache it is part of the
    // glyph (the cache mask, the fill colour of the outer text), in `d0` an own object with the
    // colour and `CA` of the state. The outer text is `TK` false: a nested `ET` at a `TK` group is
    // removed by gs with a complaint (`T-vlozhennyy-*`).
    for (name, show) in [("d1-1", "a"), ("d1-2", "b"), ("d0-1", "c")] {
        for (alpha, gs) in [
            ("ca", "/SA false /ca 0.5 /CA 0.5"),
            ("op", "/SA false /op true /OP true /OPM 1"),
        ] {
            add(
                &format!("глиф-текст-{name}-{alpha}"),
                vec![
                    fill(C),
                    text(
                        Text {
                            face: Face::Outlined,
                            shows: vec![show.into()],
                            tk: Some(false),
                            ..Text::default()
                        },
                        M,
                        move |p| p.extra = Some(gs.into()),
                    ),
                ],
            );
        }
    }
    // A thin line in a transparent state is a polygon.
    add(
        "0w-CA",
        vec![fill(C), stroke(square, "S", K, None, "0 w", "/CA 0.5")],
    );
    add(
        "B-0w",
        vec![
            fill(C),
            stroke(square, "B", K, Some(M), "0 w", "/ca 0.5 /CA 0.5"),
        ],
    );
    // `B` with `/BM /CompatibleOverprint`, a blend mode ISO 32000-2 11.6.3 does not name: drawn as
    // its fill, then its stroke, each by the mode's arm of a lone `f` and `S`, with the 11.6.3
    // note. gs draws the fill and not the stroke here; the own render is gs's of the same `B` with
    // the key read as absent (`/Normal`).
    let compatible = |mode: &str| {
        on(vec![
            fill(C),
            b(y.clone(), &format!("/BM {mode} /op true /OP true /OPM 1")),
        ])
    };
    cases.push(
        case("О-B-CO", &compatible("/CompatibleOverprint"))
            .reading("ISO 32000-2 11.6.3", &compatible("/Normal")),
    );
    // By the standard: the stroke alpha is `CA` in the temporary object group too (ISO 32000-1
    // §11.6.4.4, table 58), gs takes `ca`; the twin is the same with `ca` = `CA`.
    let ca = "ISO 32000-1 §11.6.4.4";
    for (name, before, gs, twin) in [
        ("маска-CA", true, "/CA 0.5", "/CA 0.5 /ca 0.5"),
        (
            "OP-multiply-CA",
            false,
            "/OP true /OPM 1 /BM /Multiply /CA 0.5",
            "/OP true /OPM 1 /BM /Multiply /CA 0.5 /ca 0.5",
        ),
        (
            "CO-OP-CA",
            false,
            "/BM /CompatibleOverprint /OP true /OPM 1 /CA 0.5",
            "/BM /CompatibleOverprint /OP true /OPM 1 /CA 0.5 /ca 0.5",
        ),
    ] {
        let items = |gs: &str| {
            let mut items = vec![fill(C)];
            if before {
                items.push(half_mask());
            }
            items.push(s(M, gs));
            items
        };
        cases.push(case(format!("О-{name}"), &on(items(gs))).standard_as(ca, &on(items(twin))));
    }
    // `B` under a mask at `ca` ≠ `CA`: a knockout group of §11.7.4.4 with the mask; gs puts both
    // parts into the temporary mask group with `ca`. The twin is a form `/K true` under the same
    // mask.
    let knockout = Group {
        knockout: true,
        ..Group::default()
    };
    cases.push(
        case(
            "О-B-маска-разные",
            &on(vec![fill(C), half_mask(), b(K, "/ca 0.5 /CA 0.3")]),
        )
        .standard_as(
            "ISO 32000-1 §11.7.4.4",
            &on(vec![
                fill(C),
                half_mask(),
                Item::Group(
                    vec![
                        stroke(square, "f", K, Some(M), "2 w", "/ca 0.5"),
                        stroke(square, "S", K, None, "2 w", "/CA 0.3"),
                    ],
                    knockout,
                ),
            ]),
        ),
    );
    cases.extend(paint_variants());
    cases
}

/// B: the `B` stroke with a shading pattern fill without an implicit group: the stroke is part of
/// `B`, without the 'transparent painting' feature and with `OP` in Separation or DeviceN (a
/// single `S` with `OP` in the same state has the feature; that is what the R1 rollback draws).
/// Paths with sharp vertices and `0 j` joins, where the painting variants differ (as in
/// `O-zakraska-*`); the gs mode is the same render. The controls are the same `B` with `OP` false
/// and '`f`, then `S`' with `OP`: R1 does not touch them ([`pattern_b_rollback`]).
///
fn pattern_b_parts() -> Vec<Case> {
    let tri = "1.3 1.7 m 8.6 2.2 l 4.1 8.9 l h";
    let zig4 = "1.1 8.3 m 4.7 1.6 l 6.2 7.9 l 9.1 2.2 l";
    let sep = "/CSB CS 1 SCN";
    let devn = "/CSN CS 0 0 0 0 0 1 SCN";
    // The spot colourant SpotA under the pattern; with it also in the spot colourant resources. A
    // SpotB Separation stroke with `OP` keeps it; the DeviceN `/CSN` names all the page colourants
    // (C M Y K SpotA SpotB): with it `OP` keeps nothing, and the case only catches a change of the
    // painting variant.
    let under = || fill(Col::SepA(153));
    let b = |path: &str, line: &str, color: &str, gs: &str| {
        Item::Shade(
            Box::new(Shading {
                shade: Shade::RampC,
                pattern: true,
                path: Some(path.into()),
                stroke: Some(format!("{line} {color}")),
            }),
            Fill {
                extra: Some(format!("/SA false {gs}").trim_end().to_string()),
                ..Fill::default()
            },
        )
    };
    let mut cases = Vec::new();
    //
    //
    //
    for (geometry, path, line) in [
        ("вершины", tri, "1.1 w 0 j 10 M"),
        ("стык", zig4, "1.9 w 0 j 4 M"),
    ] {
        for (space, color) in [("sep", sep), ("devn", devn)] {
            cases.push(
                case(
                    format!("Б-узор-B-OP-{geometry}-{space}"),
                    &on(vec![under(), b(path, line, color, "/OP true")]),
                )
                .gs_mode_as_gs(),
            );
        }
        cases.push(
            case(
                format!("Б-узор-B-{geometry}-sep"),
                &on(vec![under(), b(path, line, sep, "")]),
            )
            .gs_mode_as_gs(),
        );
        let f = shade(Shade::RampC, true, Some(path), |p| {
            p.extra = Some("/SA false".into())
        });
        let s = stroke(path, "S", Col::SepB(255), None, line, "/OP true");
        cases.push(
            case(
                format!("Б-узор-fS-OP-{geometry}-sep"),
                &on(vec![under(), f, s]),
            )
            .gs_mode_as_gs(),
        );
    }
    // After `B` with a pattern a separate `S` of SpotB with `OP` by the same triangle shifted up
    // by a tile (not under the `B` stroke): the flag of the `B` part, not cleared after it, would
    // give this `S` the variant of the `B` part, which at 72 ppi differs by 1 pixel of SpotB from
    // gs.
    let up = "1.3 11.7 m 8.6 12.2 l 4.1 18.9 l h";
    cases.push(
        case(
            "Б-узор-B-OP-затем-S-вершины-sep",
            &on(vec![
                under(),
                b(tri, "1.1 w 0 j 10 M", sep, "/OP true"),
                stroke(up, "S", Col::SepB(255), None, "1.1 w 0 j 10 M", "/OP true"),
            ]),
        )
        .gs_mode_as_gs(),
    );
    cases
}

/// A path wider than the page: the gs shading group frame is the clip frame, an integer one;
/// there are no cuts at any ppi.
const WIDE: &str = "-5 -5 20 30 re";

/// A neutral soft mask: white Luminosity over the whole tile.
fn neutral_mask() -> Item {
    Item::Mask(
        vec![Item::Raw("q 1 g 0 0 10 10 re f Q".into())],
        Mask::default(),
    )
}

/// B-op: the gs mode, `op` of a shading pattern in a shading group: the spot colourant SpotA under
/// an axial SpotB pattern with `op`, path [`WIDE`]. In a shading group (`ca` ≠ 1 or a mode that is
/// not idempotent for a shading) gs loses `op`: by the standard, the twin is `sh` under a clip by
/// the same path with the same state (gs draws it by the standard); the gs mode = gs. The 'matched'
/// controls without a record: Normal and Lighten at `ca 1` (there is no group; Lighten tells apart
/// a wrong loss of `op`: SpotA would become 0) and under a neutral mask (there gs does not lose
/// `op`). For Lighten the pattern is SpotB 100 % → 100 %: for an axial SpotB 0 → 100 % gs composes
/// the overlap of the shading pieces with `op` at Lighten otherwise. Under a mask the page is one
/// tile: the mask covers the whole page (otherwise at 16 bits there is the gs error O2).
///
///
fn gs_pattern_op() -> Vec<Case> {
    let state = |mode: Option<&'static str>, ca: Option<&'static str>| {
        move |p: &mut Fill| {
            p.op = true;
            p.mode = mode.map(Into::into);
            p.ca = ca.map(Into::into);
        }
    };
    let items = |kind: Shade, pattern: bool, masked: bool, mode, ca| {
        let mut v = vec![fill(Col::SepA(179))];
        if masked {
            v.push(neutral_mask());
        }
        v.push(shade(kind, pattern, Some(WIDE), state(mode, ca)));
        let mut sc = on(v);
        if masked {
            sc.size = Some((scene::TILE, scene::TILE));
        }
        sc
    };
    let mut cases = Vec::new();
    for (name, mode, ca) in [
        ("normal-ca", None, Some("0.5")),
        ("multiply", Some("Multiply"), None),
        ("multiply-ca", Some("Multiply"), Some("0.5")),
        ("screen", Some("Screen"), None),
    ] {
        cases.push(
            case(
                format!("Б-op-{name}"),
                &items(Shade::RampB, true, false, mode, ca),
            )
            .standard_as(
                "ISO 32000-1 §8.7.4.4, §11.7.4.3",
                &items(Shade::RampB, false, false, mode, ca),
            )
            .gs_mode_as_gs(),
        );
    }
    for (name, kind, masked, mode, ca) in [
        ("normal", Shade::RampB, false, None, None),
        ("lighten", Shade::FlatB, false, Some("Lighten"), None),
        (
            "маска-multiply-ca",
            Shade::RampB,
            true,
            Some("Multiply"),
            Some("0.5"),
        ),
        ("маска-normal-ca", Shade::RampB, true, None, Some("0.5")),
    ] {
        cases.push(
            case(format!("Б-op-{name}"), &items(kind, true, masked, mode, ca)).gs_mode_as_gs(),
        );
    }
    cases
}

/// B-srez: the gs mode, the gs shading group frame for a pattern fill: the path [`QUAD`]: gs cuts
/// the edges 1.88 and 8.2 at all ppi. Under a neutral mask with a mode that is not idempotent for
/// a shading (Multiply, Screen, Multiply `ca 0.5`): by the standard with a new record; with Normal
/// `ca 0.5` under a mask gs does not cut: 'matched' without a record. Under a mask a K 100 % → 100
/// % pattern over C: the cut is visible at both edges in any mode. An axial pattern without a mask
/// (`ca 0.5`): a colour row per pixel, a cut on the left shifts its start. The twin is `sh` under
/// a clip by the same path with the same state (the `sh` frame is the clip, an integer one).
///
///
fn gs_pattern_cut() -> Vec<Case> {
    let state = |mode: Option<&'static str>, ca: Option<&'static str>| {
        move |p: &mut Fill| {
            p.mode = mode.map(Into::into);
            p.ca = ca.map(Into::into);
        }
    };
    let items = |kind: Shade, under: Col, pattern: bool, masked: bool, mode, ca| {
        let mut v = vec![fill(under)];
        if masked {
            v.push(neutral_mask());
        }
        v.push(shade(kind, pattern, Some(QUAD), state(mode, ca)));
        on(v)
    };
    let mut cases = Vec::new();
    for (name, kind, under, masked, mode, ca) in [
        (
            "маска-multiply",
            Shade::FlatK,
            C,
            true,
            Some("Multiply"),
            None,
        ),
        ("маска-screen", Shade::FlatK, C, true, Some("Screen"), None),
        (
            "маска-multiply-ca",
            Shade::FlatK,
            C,
            true,
            Some("Multiply"),
            Some("0.5"),
        ),
        ("осевой-ca", Shade::RampC, M, false, None, Some("0.5")),
    ] {
        cases.push(
            case(
                format!("Б-срез-{name}"),
                &items(kind, under.clone(), true, masked, mode, ca),
            )
            .standard_as(
                "ISO 32000-1 §8.7.4.4",
                &items(kind, under, false, masked, mode, ca),
            )
            .gs_mode_as_gs(),
        );
    }
    cases.push(
        case(
            "Б-срез-маска-normal-ca",
            &items(Shade::FlatK, C, true, true, None, Some("0.5")),
        )
        .gs_mode_as_gs(),
    );
    cases
}

/// Two fill parts with a gap 5.07…5.13 pt inside the window 5.04…5.16 pt (at 72, 150, 300 and 600
/// ppi: inside the columns 5, 10, 21, 42): two segments touch the row.
const TWO_PARTS: &str = "1 1 m 5.07 1 l 5.07 9 l 1 9 l h 5.13 1 m 9 1 l 9 9 l 5.13 9 l h";
/// Three parts, gaps 5.06…5.08 and 5.12…5.14 pt in the same window.
const THREE_PARTS: &str = "1 1 m 5.06 1 l 5.06 9 l 1 9 l h 5.08 1 m 5.12 1 l 5.12 9 l 5.08 9 l \
     h 5.14 1 m 9 1 l 9 9 l 5.14 9 l h";

/// B-dvoynoy: the gs mode, a pixel of k segments of a row is k applications: one `f` of two or
/// three parts, Multiply, K 0.6: gs composes the common column two or three times (at 72 ppi 214
/// and 239 instead of 153); the same in the temporary mask group. By the standard a pixel is
/// composed once; the twin is the same fill in a non-isolated knockout form group (the repeat there
/// is onto the same background). With `ca 0.5` in a knockout group a repeat does not change the
/// result: 'matched' without a record.
///
fn gs_double_paint() -> Vec<Case> {
    let part = |path: &str, gs: &str| {
        stroke(
            path,
            "f",
            Col::Cmyk([0, 0, 0, 255]),
            Some(Col::Cmyk([0, 0, 0, 153])),
            "",
            gs,
        )
    };
    let knockout = |items: Vec<Item>| {
        Item::Group(
            items,
            Group {
                knockout: true,
                ..Group::default()
            },
        )
    };
    let mut cases = Vec::new();
    for (name, path, masked) in [
        ("две", TWO_PARTS, false),
        ("три", THREE_PARTS, false),
        ("маска-две", TWO_PARTS, true),
    ] {
        let page = |grouped: bool| {
            let mut v = Vec::new();
            if masked {
                v.push(neutral_mask());
            }
            let fill = part(path, "/BM /Multiply");
            v.push(if grouped { knockout(vec![fill]) } else { fill });
            on(v)
        };
        cases.push(
            case(format!("Б-двойной-{name}"), &page(false))
                .standard_as("ISO 32000-1 §11.3.3, §11.6.2", &page(true))
                .gs_mode_as_gs(),
        );
    }
    cases.push(
        case(
            "Б-двойной-выбивающая-ca",
            &on(vec![knockout(vec![part(
                TWO_PARTS,
                "/BM /Multiply /ca 0.5",
            )])]),
        )
        .gs_mode_as_gs(),
    );
    cases
}

/// Rollbacks of the gs-mode rules R2–R4, without gs, at the ppi of the case: the render in the gs
/// mode with the rollback ≠ without it (and without the rollback the gs mode = gs: `with_gs`); in
/// the standard mode the flag changes nothing.
#[test]
fn gs_rule_rollbacks() {
    let cases = all();
    let rows: &[(&str, &[&str], u32)] = &[
        (
            "gs_pattern_keeps_op",
            &[
                "Б-op-normal-ca",
                "Б-op-multiply",
                "Б-op-multiply-ca",
                "Б-op-screen",
            ],
            72,
        ),
        (
            "gs_pattern_uncut",
            &[
                "Б-срез-маска-multiply",
                "Б-срез-маска-screen",
                "Б-срез-маска-multiply-ca",
                "Б-срез-осевой-ca",
            ],
            72,
        ),
        (
            "gs_single_paint",
            &["Б-двойной-две", "Б-двойной-три", "Б-двойной-маска-две"],
            72,
        ),
    ];
    let mut bad = Vec::new();
    for &(flag, names, ppi) in rows {
        let rollback = ifpdf_render::Rollback::from_stand(flag).expect("flag");
        for name in names {
            let case = cases.iter().find(|c| c.name == *name).expect(name);
            let hash = |gs_mode: bool, rolled: bool| {
                let mut options = common::gs_options(ppi);
                common::gs_rules(&mut options, gs_mode);
                if rolled {
                    options.rollback = rollback;
                }
                ours(&case.pdf, &options)
                    .map(|(r, _)| plates_hash(&r))
                    .map_err(|e| e.to_string())
            };
            let (gs, gs_rolled) = (hash(true, false), hash(true, true));
            if gs.is_err() || gs == gs_rolled {
                bad.push(format!(
                    "{flag} ({name}, {ppi} ppi): the rollback is not caught: {gs:?}"
                ));
            }
            let (standard, standard_rolled) = (hash(false, false), hash(false, true));
            if standard.is_err() || standard != standard_rolled {
                bad.push(format!(
                    "{flag} ({name}, {ppi} ppi): the rollback changes the standard mode: {standard:?} → {standard_rolled:?}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The R1 rollback: a `B` stroke with a pattern as a single `S` with the feature. Without gs,
/// against the file hashes (from the gs reference): for each `B` case with `OP` the hash with the
/// rollback ≠ the file hash at at least one ppi (where the painting variants differ); for the
/// controls (`OP` false, '`f`, then `S`') the rollback changes the hash at no ppi.
#[test]
fn pattern_b_rollback() {
    let file = read_file();
    let mut bad = Vec::new();
    for case in pattern_b_parts() {
        let control = !case.name.starts_with("Б-узор-B-OP-");
        let mut caught = Vec::new();
        for ppi in PPIS {
            let key = format!("{}\ttiffsep\t{ppi}", case.name);
            let (_, _, want) = file
                .get(&key)
                .unwrap_or_else(|| panic!("{key}: no row; {HINT}"));
            let mut options = common::gs_options(ppi);
            options.rollback =
                ifpdf_render::Rollback::from_stand("pattern_b_stroke_alone").expect("flag R1");
            match ours(&case.pdf, &options).map(|(r, _)| plates_hash(&r)) {
                Ok(hash) if hash == *want => {}
                Ok(_) if !control => caught.push(ppi),
                other => bad.push(format!("{key}: с откатом {other:?}, файл {want}")),
            }
        }
        if !control && caught.is_empty() {
            bad.push(format!(
                "{}: the R1 rollback is not caught at any ppi",
                case.name
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The spot colourant SpotB under `B` with an axial pattern fill and a thin SpotB stroke of 0.213
/// pt, `OP` true, `op` false, `ca` = `CA` = 1, Normal; the compositor is switched on by an object
/// with `ca 0.5`. `b` = false is '`f`, then `S`'.
///
fn thin_pattern_b(b: bool) -> Vec<u8> {
    let path = "95.32418 151.3707 m 81.37008 155.1075 68.19388 152.503 65.89358 145.5523 c \
                63.59378 138.6016 73.04148 129.9371 86.99508 126.2002 c \
                100.94868 122.4634 114.12598 125.0684 116.42528 132.0186 c \
                118.72558 138.9693 109.27778 147.6333 95.32418 151.3707 c h";
    let paint = if b {
        format!("{path} B")
    } else {
        format!("{path} f {path} S")
    };
    let content = format!(
        "q /GA gs 0 0 0 1 k 0 0 5 5 re f Q\n/SB cs 0.5 scn 50 110 90 60 re f\n\
         /G9 gs /Pattern cs /P scn /SB CS 1 SCN 0.213 w\n{paint}\n"
    );
    let mut pdf = Pdf::new("0 0 200 200", &content);
    pdf.resources = "/ColorSpace << /SA 5 0 R /SB 6 0 R >> /Pattern << /P 7 0 R >> \
                     /ExtGState << /GA << /ca 0.5 >> /G9 << /OP true /op false >> >>"
        .into();
    pdf.objects = vec![
        b"[/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
           /C1 [0.6 0 1 0] /N 1 >>]"
            .to_vec(),
        b"[/Separation /SpotB /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
           /C1 [1 0.86 0.2 0.1] /N 1 >>]"
            .to_vec(),
        b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace 5 0 R /Coords [60 0 120 0] \
           /Function << /FunctionType 2 /Domain [0 1] /C0 [0.2] /C1 [0.9] /N 1 >> \
           /Extend [true true] >> >>"
            .to_vec(),
    ];
    pdf.bytes()
}

/// A thin `B` stroke with a shading pattern ([`thin_pattern_b`]): the stroke is part of `B`
/// without the feature; the gs mode = gs at 72, 300 and 600 ppi (before R1, at 300 ppi 4 pixels
/// of SpotB differed), '`f`, then `S`' too.
///
#[test]
fn thin_pattern_b_against_gs() {
    if !gs_ready("thin_pattern_b_against_gs") {
        return;
    }
    let cache = cache();
    let inputs = Temp::new("transparency-thin-b");
    let mut bad = Vec::new();
    for (name, pdf) in [
        ("Б-тонкий-B", thin_pattern_b(true)),
        ("Б-тонкий-fS", thin_pattern_b(false)),
    ] {
        for ppi in [72, 300, 600] {
            let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, ppi);
            recipe.profiles = Some(Set::Gsref.recipe());
            let gs = {
                let input = input(&inputs.0, name, &pdf);
                let _gs = GS.lock().unwrap_or_else(|e| e.into_inner());
                gsref::reference(&cache, &input, 1, &recipe).map(|(r, _)| plates_hash(&r))
            };
            let mut options = common::gs_options(ppi);
            common::gs_rules(&mut options, true);
            match (gs, ours(&pdf, &options)) {
                (Ok(gs), Ok((r, _))) if plates_hash(&r) == gs => {}
                (Ok(gs), Ok((r, _))) => bad.push(format!(
                    "{name} {ppi} ppi: режим gs {} ≠ gs {gs}",
                    plates_hash(&r)
                )),
                (gs, own) => bad.push(format!(
                    "{name} {ppi} ppi: gs {gs:?}, свой {:?}",
                    own.map(|_| ())
                )),
            }
        }
    }
    let kept = if bad.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    assert!(bad.is_empty(), "thin B{kept}:\n{}", bad.join("\n"));
}

/// O-zakraska: the painting variant of `ifpdf-raster` under transparency: an area row by row, a
/// thin line without extra pixels and without the 1/256 shift, for an object that a repeated
/// application would change (`ca` or `CA` ≠ 1, a mode other than Normal, Darken, Lighten, the
/// overprint flag of its own operation); a soft mask and `AIS` at alpha 1 as without transparency,
/// a thin line under a mask in the frame of the path points. A pixel that row-by-row painting
/// touches twice (a narrow notch) gs composes twice; by the standard once; the twin is the same
/// fill opaque row by row in a group with alpha.
///
fn paint_variants() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut add =
        |name: &str, items: Vec<Item>| cases.push(case(format!("О-закраска-{name}"), &on(items)));
    // Paths with sharp vertices: the variants differ (72–600 ppi).
    let tri = "1.3 1.7 m 8.6 2.2 l 4.1 8.9 l h";
    let quad = "0.7 9.3 m 9.1 5.2 l 2.4 0.8 l 6.6 4.9 l h";
    let zig = "1.5 1.5 m 5.3 8.2 l 8.7 1.9 l";
    let zig4 = "1.1 8.3 m 4.7 1.6 l 6.2 7.9 l 9.1 2.2 l";
    let f = |path: &str, gs: &str| stroke(path, "f", K, Some(K), "", gs);
    let half_mask = || Item::Mask(vec![fill(Col::Gray(127))], Mask::default());
    add("вершины-ca", vec![fill(C), f(tri, "/ca 0.5")]);
    add("вершины-четыре-ca", vec![fill(C), f(quad, "/ca 0.5")]);
    add("вершины-ca-0.999", vec![fill(C), f(tri, "/ca 0.999")]);
    add("вершины-CA-заливка", vec![fill(C), f(tri, "/CA 0.5")]);
    add("вершины-multiply", vec![fill(C), f(tri, "/BM /Multiply")]);
    add("вершины-darken", vec![fill(C), f(tri, "/BM /Darken")]);
    add("вершины-op", vec![fill(C), f(tri, "/op true /OPM 1")]);
    add(
        "вершины-OP-заливка",
        vec![fill(C), f(tri, "/OP true /OPM 1")],
    );
    add("вершины-маска", vec![fill(C), half_mask(), f(tri, "")]);
    // Under a mask the alphas go to a temporary group: no feature.
    add(
        "вершины-маска-ca",
        vec![fill(C), half_mask(), f(tri, "/ca 0.5")],
    );
    // The comparison is in `f32`: 0.99999999 is 1, no feature.
    add(
        "вершины-ca-0.99999999",
        vec![fill(C), f(tri, "/ca 0.99999999")],
    );
    add("вершины-AIS", vec![fill(C), f(tri, "/AIS true")]);
    // Overprint in the mask content: gs sets the feature by `op` there too, row by row; the
    // values are as without `op` (the composition does not account for overprint in a mask).
    //
    for (name, color) in [
        ("маска-op-внутри-серый", Col::Gray(153)),
        ("маска-op-внутри-cmyk", Col::Cmyk([0, 0, 0, 102])),
    ] {
        let inner = stroke(tri, "f", K, Some(color), "", "/op true /OPM 1");
        add(
            &format!("вершины-{name}"),
            vec![fill(C), Item::Mask(vec![inner], Mask::default()), fill(K)],
        );
    }
    let st = |path: &str, line: &str, gs: &str| stroke(path, "S", K, None, line, gs);
    let miter = "1.6 w 0 j 10 M";
    add("стык-CA", vec![fill(C), st(zig, miter, "/CA 0.5")]);
    add(
        "стык-ca",
        vec![fill(C), st(zig4, "2.3 w 0 j 10 M", "/ca 0.5")],
    );
    add("стык-OP", vec![fill(C), st(zig, miter, "/OP true /OPM 1")]);
    add("стык-op", vec![fill(C), st(zig, miter, "/op true /OPM 1")]);
    add("стык-маска", vec![fill(C), half_mask(), st(zig, miter, "")]);
    add(
        "B-стык",
        vec![
            fill(C),
            stroke(zig4, "B", K, Some(M), "2.3 w 0 j 10 M", "/ca 0.5 /CA 0.5"),
        ],
    );
    // A thin line with the feature: a 1 px polygon across the main axis, the ends by `J` at the
    // start and end of an open subpath, no joins, at the pixel centre; with adjustment across to
    // the pixel middle.
    let one = "1.3 2.7 m 8.6 7.1 l";
    let slant = "1.3 2.7 m 8.6 7.1 l 2.2 8.8 l";
    let flat = "2 5.3 m 8 5.3 l";
    let thin = [
        ("отрезок-CA", one, "0 w", "/CA 0.5"),
        ("горизонталь-CA", "2 5 m 8 5 l", "0 w", "/CA 0.5"),
        ("вертикаль-CA", "5 2 m 5 8 l", "0 w", "/CA 0.5"),
        ("J1-CA", flat, "0 w 1 J", "/CA 0.5"),
        ("J2-CA", flat, "0 w 2 J", "/CA 0.5"),
        ("точка-J1-CA", "5.2 5.3 m 5.2 5.3 l", "0 w 1 J", "/CA 0.5"),
        (
            "пунктир-CA",
            "2 5.3 m 8.4 5.3 l",
            "0 w [1 0.6] 0 d",
            "/CA 0.5",
        ),
        ("ломаная-CA", slant, "0 w", "/CA 0.5"),
        ("re-CA", "2 2 6 6 re", "0 w", "/CA 0.5"),
        ("multiply", one, "0 w", "/BM /Multiply"),
        ("OP", one, "0 w", "/OP true /OPM 1"),
        ("op", slant, "0 w", "/op true /OPM 1"),
        ("ломаная-SA-CA", slant, "0 w", "/SA true /CA 0.5"),
        ("re-SA-CA", "2 2 6 6 re", "0 w", "/SA true /CA 0.5"),
        (
            "горизонталь-SA-CA",
            "2 5 m 8 5 l",
            "0 w",
            "/SA true /CA 0.5",
        ),
        (
            "короткая-SA-CA",
            "4.2 5.3 m 4.9 5.3 l",
            "0 w",
            "/SA true /CA 0.5",
        ),
        (
            "короткая-J2-SA-CA",
            "4.2 5.3 m 4.9 5.3 l",
            "0 w 2 J",
            "/SA true /CA 0.5",
        ),
        (
            "точка-J1-SA-CA",
            "5.2 5.3 m 5.2 5.3 l",
            "0 w 1 J",
            "/SA true /CA 0.5",
        ),
        ("SA-толщина-CA", slant, "0.1 w", "/SA true /CA 0.5"),
    ];
    for (name, path, line, gs) in thin {
        add(&format!("тонкая-{name}"), vec![fill(C), st(path, line, gs)]);
    }
    // `op` with RGB does not give the feature: a thin line is as without transparency.
    add(
        "тонкая-op-RGB",
        vec![
            fill(C),
            stroke(
                one,
                "S",
                Col::Rgb([255, 0, 0]),
                None,
                "0 w",
                "/op true /OPM 1",
            ),
        ],
    );
    // Under a mask there is no feature: an opaque thin line in the frame of its polygons: an end
    // on an integer boundary (72 ppi) loses an extra pixel, on a fractional one and with a round
    // end it does not; a point of another subpath extends the frame.
    let masked = [
        ("целый", "2 5.5 m 8 5.5 l", "0 w"),
        ("дробный", "2.3 5.5 m 8.3 5.5 l", "0 w"),
        ("J1", "2 5.5 m 8 5.5 l", "0 w 1 J"),
        ("вертикаль", "5.3 2.25 m 5.3 8 l", "0 w"),
        ("рамка-шире", "2 5.5 m 8 5.5 l 9 3 m 9.5 3 l", "0 w"),
    ];
    for (name, path, line) in masked {
        add(
            &format!("тонкая-маска-{name}"),
            vec![fill(C), half_mask(), st(path, line, "")],
        );
    }
    // `B`: without a group (alphas 1, Normal, `op` and `OP`) the stroke has no feature; in a
    // knockout group by `CA`, the mode and `OP`. A fill with `op` at RGB and Darken has no
    // feature.
    let open = "1.6 2.3 m 8.4 2.9 l 4.6 8.2 l";
    let b_thin = [
        ("op-OP", "/op true /OP true /OPM 1"),
        ("ca", "/ca 0.5"),
        ("CA", "/CA 0.5"),
    ];
    for (name, gs) in b_thin {
        add(
            &format!("B-тонкая-{name}"),
            vec![fill(C), stroke(open, "B", K, Some(M), "0 w", gs)],
        );
    }
    add(
        "f-op-darken-RGB",
        vec![
            fill(C),
            stroke(
                quad,
                "f",
                Col::Rgb([0, 255, 255]),
                Some(Col::Rgb([0, 255, 255])),
                "",
                "/BM /Darken /op true /OPM 1",
            ),
        ],
    );
    // A narrow notch: two segments of a row touch one pixel. With overprint at alpha 1 a repeat
    // changes nothing: 'matched' without a record.
    let notch = "1 1 m 9 1 l 9 9 l 5.7 9 l 5.5 3 l 5.3 9 l 1 9 l h";
    add("вырез-op", vec![fill(C), f(notch, "/op true /OPM 1")]);
    let mut out = cases;
    // Double application: a gap narrower than a pixel between the segments of a row of one stroke:
    // gs applies the column twice; by the standard (§11.6.2) once. The twin is the same stroke in a
    // non-isolated knockout group: the repeat is not visible there (§17.2 item 4).
    //
    let u = "4.46 9 m 4.46 1 l 6.49 1 l 6.49 9 l";
    // At 16 bits the composition of a group rounds differently from a single application of an
    // object (§19.8, §16.5): the `psdcmyk16` twin is without a knockout group. `CA`: a fill with
    // the same alpha on the same pixels (a rectangle with the feature: columns 3…7, rows 0…8, §17.2
    // item 1, as the stroke pixels at 72 ppi); Multiply: a Normal stroke with alpha 1 (the repeat
    // is not visible) in an isolated group with the mode.
    for (name, color, gs) in [
        ("CA", K, "/CA 0.5"),
        ("multiply", Col::Cmyk([0, 0, 0, 128]), "/BM /Multiply"),
    ] {
        let item = || stroke(u, "S", color.clone(), None, "2 w 0 j", gs);
        let twin16 = if name == "CA" {
            on(vec![fill(C), f("3 0 m 8 0 l 8 9 l 3 9 l h", "/ca 0.5")])
        } else {
            on(vec![
                fill(C),
                Item::Group(
                    vec![stroke(u, "S", color.clone(), None, "2 w 0 j", "")],
                    Group {
                        isolated: true,
                        mode: Some("Multiply".into()),
                        ..Group::default()
                    },
                ),
            ])
        };
        out.push(
            case(
                format!("О-закраска-двойной-{name}"),
                &on(vec![fill(C), item()]),
            )
            .standard_as(
                "ISO 32000-1 §11.3.3, §11.6.2",
                &on(vec![
                    fill(C),
                    Item::Group(
                        vec![item()],
                        Group {
                            knockout: true,
                            ..Group::default()
                        },
                    ),
                ]),
            )
            .twin_psd(&twin16),
        );
    }
    out.push(
        case(
            "О-закраска-вырез-ca",
            &on(vec![fill(C), f(notch, "/ca 0.5")]),
        )
        .standard_as(
            "ISO 32000-1 §11.3.3, §11.6.2",
            &on(vec![
                fill(C),
                Item::Group(
                    vec![stroke(
                        &format!("1 1 m 1 1 1 1 1 1 c {}", &notch[6..]),
                        "f",
                        K,
                        Some(K),
                        "0.5 i",
                        "",
                    )],
                    Group {
                        ca: Some("0.5".into()),
                        ..Group::default()
                    },
                ),
            ]),
        )
        // The gs mode: a notch pixel is two applications, as in gs.
        .gs_mode_as_gs(),
    );
    // Under a mask the memory of the recognizer 'gradient from strokes' is erased before a stroke.
    // gs loses the mask at the `Q` of the first one.
    let strokes = |between: Vec<Item>| {
        let mut items = vec![fill(C), half_mask()];
        items.push(st("5.95 9 m 5.95 3 l", "2.4 w 0 J", "/SA true"));
        items.extend(between);
        items.push(st("7.95 9 m 7.95 3 l", "2.4 w 0 J", "/SA true"));
        on(items)
    };
    out.push(
        case("О-закраска-распознаватель-маска", &strokes(Vec::new()))
            .standard_as(MASK_AFTER_Q, &strokes(vec![half_mask()]))
            .gs_mode_as_gs(),
    );
    out
}

/// For all cases of this file the census is ready (`ifpdf_render::missing` by the `inks` features
/// and the compositor by the resources) ⇔ a render without a 'draft' (`tiffsep`, 8 bits, 72 ppi) is
/// not `NotReady`. Without gs.
///
#[test]
fn census_matches_render_s129() {
    use std::collections::BTreeSet;
    // None left (the soft mask group without `/Group` is drawn, a drawn kind).
    //
    //
    const KNOWN: &[(&str, &str)] = &[(
        "V18b",
        //
        "annotation_opacity stands for the /BM of an annotation in every version; the page's own \
         census leaves the feature out, `missing` names it",
    )];
    let cases = all();
    let next = AtomicUsize::new(0);
    let errors: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let seen: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(k) else { break };
                    let doc = open(&case.pdf);
                    let page = doc.page(1).unwrap().unwrap();
                    let content = ifpdf_content::Options {
                        annotations: case.annotations,
                        ..ifpdf_content::Options::default()
                    };
                    let interpreter = ifpdf_content::Interpreter::new(&doc, content)
                        .unwrap()
                        .value;
                    let mut features = interpreter.inks(&page).unwrap().features;
                    if ifpdf_render::compositor_enabled(&doc, &page, case.annotations, &features)
                        .unwrap()
                    {
                        features.insert(ifpdf_content::Feature::GsCompositor);
                    }
                    let ready = ifpdf_render::missing(&features).is_empty();
                    let mut options = common::gs_options(72);
                    options.annotations = case.annotations;
                    let rendered = render(&doc, &page, &options);
                    let not_ready = matches!(rendered, Err(Error::NotReady(_)));
                    let known = KNOWN.iter().any(|(name, _)| *name == case.name);
                    if known {
                        seen.lock().unwrap().insert(case.name.clone());
                    }
                    // An exception without a difference is an error too.
                    let differ = ready == not_ready;
                    if differ && !known {
                        errors.lock().unwrap().push(format!(
                            "{}: census {}, render {:?}",
                            case.name,
                            if ready {
                                "готова"
                            } else {
                                "не готова"
                            },
                            rendered.map(|_| "Ok")
                        ));
                    } else if known && !differ {
                        errors.lock().unwrap().push(format!(
                            "{}: no difference — the exception is no longer needed",
                            case.name
                        ));
                    }
                }
            });
        }
    });
    let errors = errors.into_inner().unwrap();
    assert!(
        errors.is_empty(),
        "census ⇔ render: {} of {}:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
    let seen = seen.into_inner().unwrap();
    for (name, _) in KNOWN {
        assert!(seen.contains(*name), "exception {name}: no such case");
    }
}

/// A soft mask established in a Type 3 `d0` glyph is drawn by the mask path, by the standard, with
/// one `pdf.by_standard` note. The text colour `0.6 0 0 0 k`, the glyph paints `0 0 0 1 k` under a
/// Luminosity mask whose `/DeviceGray` group fills the left half. K at (20,70): 208 when the mask
/// paints with the inherited text colour (the twin outside a glyph, gs and the engine; gs in the
/// glyph gives 153), 102 when the glyph sets `0.4 g` before `gs`, 76 when the mask content sets
/// `0.3 g` (gs agrees on both); K 255 outside the mask's fill. Catches the refusal kept, the mask
/// taking gs's first device component instead of the standard conversion, or losing the colour its
/// glyph or content sets (three paths of the mask colour in the state at `gs`).
///
///
#[test]
fn glyph_d0_mask_by_standard() {
    let font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 \
                0.001 0 0] /CharProcs << /o 6 0 R >> /Encoding << /Type /Encoding /Differences \
                [111 /o] >> /FirstChar 111 /LastChar 111 /Widths [1000] /Resources << /ExtGState \
                << /SM 7 0 R >> >> >>";
    let group = "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000] /Group << /S /Transparency \
                 /CS /DeviceGray >>";
    // The case, the glyph procedure, the mask content, K at (20,70), the point of full K.
    type Row = (&'static str, &'static [u8], &'static [u8], u8, (u32, u32));
    let cases: [Row; 3] = [
        (
            "t3_inherit_cmyk",
            b"1000 0 d0 /SM gs 0 0 0 1 k 0 0 900 700 re f",
            b"0 0 500 1000 re f",
            208,
            (60, 70),
        ),
        (
            "t3_glyph_sets",
            b"1000 0 d0 0.4 g /SM gs 0 0 0 1 k 0 0 900 700 re f",
            b"0 0 500 1000 re f",
            102,
            (50, 70),
        ),
        (
            "t3_mask_sets",
            b"1000 0 d0 /SM gs 0 0 0 1 k 0 0 900 700 re f",
            b"0.3 g 0 0 500 1000 re f",
            76,
            (50, 70),
        ),
    ];
    for (name, glyph, mask, k, full) in cases {
        let mut pdf = Pdf::new("0 0 100 100", "BT /F 72 Tf 0.6 0 0 0 k 10 10 Td (o) Tj ET");
        pdf.resources = "/Font << /F 5 0 R >>".into();
        pdf.objects = vec![
            font.as_bytes().to_vec(),
            stream("", glyph),
            b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 8 0 R /BC [1] >> >>"
                .to_vec(),
            stream(group, mask),
        ];
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let rendered = ifpdf_render::render(&doc, &page, &common::gs_options(72))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let plates = &rendered.plates;
        let black = |x: u32, y: u32| {
            let plane = plates
                .planes
                .iter()
                .find(|p| p.name.as_bytes() == b"Black")
                .expect("Black");
            match &plane.samples {
                Samples::U8(v) => v[(y * plates.width + x) as usize],
                Samples::U16(v) => (v[(y * plates.width + x) as usize] >> 8) as u8,
            }
        };
        let got = black(20, 70);
        assert!(
            got.abs_diff(k) <= 1,
            "{name}: K {got} at (20,70), expected {k}"
        );
        assert_eq!(black(full.0, full.1), 255, "{name}: K at {full:?}");
        let standard = rendered
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_content::BY_STANDARD)
            .count();
        assert_eq!(standard, 1, "{name}: {:?}", rendered.warnings);
    }
}

/// A fill and a stroke by one operator with both overprint flags are one object in a knockout
/// group, that of the file, of the page or of the engine's own for a Type 3 glyph at `/TK false`.
/// Each page is its twin with the operator in a plain group (for the glyph at `/TK true`, where it
/// opens no knockout group), and not the page with two paints. A row per path: the solid `B`, the
/// page group, a pattern fill of a path and of text, the arm of `/CompatibleOverprint`, the glyph.
/// Catches the stroke that knocks out the fill of its own operator.
///
#[test]
fn fill_and_stroke_is_one_object_in_a_knockout_group() {
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100]";
    let tiling = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] \
                  /XStep 20 /YStep 20 /Resources << >>";
    let resources = |blend: &str| {
        format!(
            "/ExtGState << /O << /OP true /op true /OPM 1 {blend} >> /U << /TK false >> \
             /V << /TK true >> /N << /ca 0.5 >> >> \
             /XObject << /K 5 0 R /P 6 0 R >> /Font << /F 8 0 R /T 9 0 R >> \
             /Pattern << /T 7 0 R /S << /PatternType 2 /Shading << /ShadingType 2 \
             /ColorSpace /DeviceCMYK /Coords [0 0 100 0] /Extend [true true] \
             /Function << /FunctionType 2 /N 1 /Domain [0 1] /C0 [0.7 0 0 0] /C1 [0.7 0 0 0] >> \
             >> >> >>"
        )
    };
    let paint = |content: &str, page_group: &str, blend: &str, inner: &str, plain: &str| {
        let resources = resources(blend);
        let of = |dict: &str, data: &str| {
            let dict = format!("{dict} /Resources << {resources} >>");
            stream(&dict, data.as_bytes())
        };
        let group = |knockout: &str| format!("{form} /Group << /S /Transparency {knockout} >>");
        let mut pdf = Pdf::new("0 0 100 100", content);
        pdf.resources = resources.clone();
        pdf.page.push_str(page_group);
        pdf.objects = vec![
            of(&group("/K true"), inner),
            of(&group(""), plain),
            stream(tiling, b"0.7 0 0 0 k 0 0 20 20 re f"),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix \
                 [0.01 0 0 0.01 0 0] /CharProcs << /a 10 0 R >> /Encoding << /Differences \
                 [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [100] /Resources << {resources} >> >>"
            )
            .into_bytes(),
            stream("", format!("100 0 d0 {inner}").as_bytes()),
        ];
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let rendered = render(&doc, &page, &common::gs_options(72)).expect("render");
        plates_hash(&to_gsref(&rendered.plates))
    };
    let path = ["25 25 50 50 re B", "25 25 50 50 re f 25 25 50 50 re S"];
    let text = [
        "BT /F 60 Tf 15 25 Td 2 Tr (H) Tj ET",
        "BT /F 60 Tf 15 25 Td (H) Tj ET BT /F 60 Tf 15 25 Td 1 Tr (H) Tj ET",
    ];
    let solid = "0.7 0 0 0 k";
    let [shading, tiles] = ["/S", "/T"].map(|name| format!("/Pattern cs {name} scn"));
    let ground = "0.4 0.2 0 0 k 0 0 100 100 re f";
    let page_group = " /Group << /S /Transparency /K true >>";
    for (name, color, [one, two], page_group, blend) in [
        ("B", solid, path, "", ""),
        ("the page group", solid, path, page_group, ""),
        ("a shading fill", &shading, path, "", ""),
        ("a tiling fill", &tiles, path, "", ""),
        ("text, a shading fill", &shading, text, "", ""),
        ("text, a tiling fill", &tiles, text, "", ""),
        ("a mode", solid, path, "", "/BM /CompatibleOverprint"),
    ] {
        let [one, two] = [one, two].map(|ops| format!("{color} /O gs 0 0.7 0 0 K 8 w {ops}"));
        let of = |inner: &str, plain: &str| match page_group {
            "" => paint(&format!("{ground} /K Do"), "", blend, inner, plain),
            group => paint(inner, group, blend, "", plain),
        };
        let drawn = of(&one, "");
        assert_eq!(drawn, of("/P Do", &one), "{name}: the twin");
        assert_ne!(drawn, of(&two, ""), "{name}: two paints");
    }
    let glyph = |knockout: &str, ops: &str| {
        let content = format!("{ground} {knockout} gs BT /T 100 Tf (a) Tj ET");
        let inner = format!("{solid} /O gs 0 0.7 0 0 K 8 w {ops}");
        paint(&content, "", "", &inner, "")
    };
    let drawn = glyph("/U", path[0]);
    assert_eq!(drawn, glyph("/V", path[0]), "a glyph: the twin");
    assert_ne!(drawn, glyph("/U", path[1]), "a glyph: two paints");
}
