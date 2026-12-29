//! Colour in transparency groups — process Separations and DeviceN in a group with its own space
//! (P), `/All` in a group (A) and in a mask (MA), a soft mask group with a CIE `/CS` (MS, the
//! 'without `/CS`' path), Cal in a mask; the render against the hashes of `group_color.tsv` and the
//! gs reference (`tiffsep`, the `gsref` recipe: the reference one or with the PSO CMYK,
//! `Recipe::Pso`). Regenerating the file — `PDFE_RENDER_REGEN=1`, only from the gs references:
//!
//!
//! ```sh
//! PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test group_color
//! ```
//!
//! The families and seeds are set by a commit before the first comparison with gs.
//!
//!
//! Catches: a colour of a transparency group with its own space ≠ gs; axes: 72 and 300 ppi; 600 ppi
//! for families MS and MA; `psdcmyk16` at 72 ppi — 16-bit samples.

mod common;
#[path = "group_color/scene.rs"]
mod scene;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_content::{Feature, Interpreter};
use ifpdf_render::{Bits, ColorKind, Error, Options};
use scene::{
    CONTEXTS, Doc, MaskSpec, byte_tone, f2, grid, in_context, mask_page, tiles, width, wrap,
};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/group_color.tsv");
const HINT: &str =
    "recompute: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test group_color";

/// The expectation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Expect {
    /// 'Matched' with gs.
    Match,
    /// `NotReady`, the task label in the list.
    ///
    #[allow(dead_code)]
    NotReady(&'static str),
    /// By the standard where gs contradicts it (the decision of 2026-11-29): the own hash and
    /// `pdf.by_standard`; the gs reference of the page differs, the gs reference of the twin
    /// matches.
    StandardAs(&'static str),
    /// Allowed by the standard and drawn by it, where gs draws otherwise (the difference is
    /// written down, not followed; no note speaks of gs): the own hash, no note asserted, no twin.
    /// `with_gs` reports the difference per plate and does not fail on it; the case is stale only
    /// when every job of it equals gs (a note of the kind, as `pdf.by_standard` of an image,
    /// belongs to no resolution).
    Allowed(&'static str),
}

/// A Cal colour painted into a soft mask group: converted into the group's space by colour
/// management (ISO 32000-2 §11.6.5.1, §10.3).
const CAL_IN_MASK: &str = "§11.6.5.1, §10.3";

struct Case {
    name: String,
    pdf: Vec<u8>,
    expect: Expect,
    /// The gs complaint flag.
    complaint: bool,
    twin: Option<Vec<u8>>,
    /// The `psdcmyk16` twin, if the `tiffsep` twin at 16 bit is not equal to the case by
    /// construction ([`non_paint`]); `None` — the same [`Case::twin`].
    twin16: Option<Vec<u8>>,
    /// The profile set of the recipe and the render.
    set: Recipe,
}

fn case(name: impl Into<String>, pdf: Vec<u8>) -> Case {
    Case {
        name: name.into(),
        pdf,
        expect: Expect::Match,
        complaint: false,
        twin: None,
        twin16: None,
        set: Recipe::Gsref,
    }
}

impl Case {
    fn expect(mut self, expect: Expect) -> Case {
        self.expect = expect;
        self
    }

    fn complaint(mut self) -> Case {
        self.complaint = true;
        self
    }

    fn set(mut self, set: Recipe) -> Case {
        self.set = set;
        self
    }

    fn standard_as(mut self, clause: &'static str, twin: Vec<u8>) -> Case {
        self.expect = Expect::StandardAs(clause);
        self.twin = Some(twin);
        self
    }

    fn twin16(mut self, twin: Vec<u8>) -> Case {
        self.twin16 = Some(twin);
        self
    }

    /// The twin for the device `device`.
    fn twin_for(&self, device: Device) -> Option<&Vec<u8>> {
        match device {
            Device::Psd16 => self.twin16.as_ref().or(self.twin.as_ref()),
            Device::Tiffsep => self.twin.as_ref(),
        }
    }
}

/// The profile set of the recipe and the render: the reference one (`Set::Gsref`) or the recipe
/// CMYK ≠ the output — PSO Uncoated. `Set::Foreign` (CGATS micro) does not fit the group `/CS
/// /DeviceCMYK`: gs does not draw DeviceCMYK into it ('error executing PDF token'), the link sRGB →
/// CGATS is not built.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Recipe {
    Gsref,
    Pso,
}

impl Recipe {
    fn recipe(self) -> gsref::Profiles {
        match self {
            Recipe::Gsref => Set::Gsref.recipe(),
            Recipe::Pso => {
                let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
                let profile = |path: &str, bytes: &[u8]| gsref::recipe::Profile {
                    path: root.join(path),
                    sha256: gsref::sha256(bytes),
                };
                gsref::Profiles {
                    gray: profile("ifpdf-color/profiles/sGrey-v4.icc", GREY),
                    rgb: profile("ifpdf-color/profiles/sRGB.icc", SRGB),
                    cmyk: profile(
                        "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC",
                        PSO,
                    ),
                    output: profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC", ISOCOATED),
                }
            }
        }
    }

    fn render(self) -> ifpdf_render::Profiles {
        use std::sync::{Arc, OnceLock};
        static PSO_SET: OnceLock<ifpdf_render::Profiles> = OnceLock::new();
        match self {
            Recipe::Gsref => Set::Gsref.render(),
            Recipe::Pso => PSO_SET
                .get_or_init(|| {
                    ifpdf_render::Profiles::new(
                        Arc::from(GREY),
                        Arc::from(SRGB),
                        Arc::from(PSO),
                        Arc::from(ISOCOATED),
                    )
                })
                .clone(),
        }
    }
}

/// §11.7.3: a process colourant in a group with its own space — through the alternate.
const P_CLAUSE: &str = "ISO 32000-1 §11.7.3";

/// Resolutions: 72 ppi for every case; pages up to 100 × 100 pt also 300 and, in the
/// families of [`ALL_PPIS`], 600 (150 ppi dropped for every case, 600 ppi kept only for
/// these families).
const PPIS: [u32; 3] = [72, 300, 600];

/// Families kept at 600 ppi by the audit A rule: MS and MA.
const ALL_PPIS: [&str; 2] = ["МС", "МА"];

/// Family of a case: its name up to the first `-` (`P-SepCm-page` — P).
fn family(name: &str) -> &str {
    name.split('-').next().unwrap_or(name)
}

/// The reference device: `tiffsep` — 8 bit at [`PPIS`], `psdcmyk16` — 16 bit only at 72 ppi (as in
/// the `transparency` harness).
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

struct Job<'a> {
    case: &'a Case,
    ppi: u32,
    device: Device,
}

impl Job<'_> {
    fn key(&self) -> String {
        format!("{}\t{}\t{}", self.case.name, self.device.name(), self.ppi)
    }

    fn options(&self) -> Options {
        let mut o = options(self.case, self.ppi);
        o.bits = self.device.bits();
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), self.ppi);
        r.profiles = Some(self.case.set.recipe());
        r
    }
}

fn options(case: &Case, ppi: u32) -> Options {
    let mut o = common::gs_options(ppi);
    o.profiles = case.set.render();
    o
}

/// The spot colourant order of the `psdcmyk16` reference — as for the own render (as in the
/// `transparency` harness).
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

/// The page size, pt: from `/MediaBox [0 0 w h]` of the builder's file.
fn media(pdf: &[u8]) -> (u32, u32) {
    let text = String::from_utf8_lossy(pdf);
    let k = text.find("/MediaBox [0 0 ").expect("MediaBox") + 15;
    let mut it = text[k..].split([' ', ']']);
    let w = it.next().unwrap().parse().unwrap();
    let h = it.next().unwrap().parse().unwrap();
    (w, h)
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let gs_cases = || cases.iter();
    let mut jobs = Vec::new();
    for case in gs_cases() {
        let (w, h) = media(&case.pdf);
        for ppi in PPIS {
            // The PSO recipe — up to 300 ppi: at 600 ppi the gs reference by the keys of the
            // `gsref` recipe (`-dMaxBitmap=2000000000` and `-dFirstPage`) gives DeviceCMYK in a
            // `/CS /DeviceCMYK` group a different colour than gs without either of these keys and
            // than gs at 72–550 ppi.
            if case.set == Recipe::Pso && ppi > 300 {
                continue;
            }
            if ppi == 600 && !ALL_PPIS.contains(&family(&case.name)) {
                continue;
            }
            if ppi == 72 || (w <= 100 && h <= 100) {
                jobs.push(Job {
                    case,
                    ppi,
                    device: Device::Tiffsep,
                });
            }
        }
    }
    // `psdcmyk16` — 72 ppi, rows after all `tiffsep` rows (the former rows of the file stay in
    // their places).
    for case in gs_cases() {
        jobs.push(Job {
            case,
            ppi: 72,
            device: Device::Psd16,
        });
    }
    jobs
}

fn ours(pdf: &[u8], options: &Options) -> Result<(gsref::Rendered, Vec<&'static str>), Error> {
    ours_spent(pdf, options).map(|(r, codes, _, _)| (r, codes))
}

/// The raster of [`ours_spent`] as the checks take it: plate hash, size, plate names.
#[derive(Clone)]
struct Hashed {
    hash: String,
    width: u32,
    height: u32,
    names: Vec<Vec<u8>>,
}

/// What [`ours_spent`] gives, the raster reduced to [`Hashed`].
type Seen = (Hashed, Vec<&'static str>, ifpdf_render::Spent, bool);

/// [`ours_spent`] reduced to [`Seen`], once per process for an input and options (`hashes`
/// and `with_gs` take one render).
fn own_seen(pdf: &[u8], options: &Options) -> Result<Seen, Error> {
    common::shared::memo(pdf, options, |pdf, options| {
        ours_spent(pdf, options).map(|(r, codes, spent, beyond)| {
            let hashed = Hashed {
                hash: plates_hash(&r),
                width: r.width,
                height: r.height,
                names: r.plates.iter().map(|p| p.name.clone()).collect(),
            };
            (hashed, codes, spent, beyond)
        })
    })
}

/// [`ours`], the render's work and whether there is a `pdf.by_standard` entry beyond the
/// 'first event' Ts1.
fn ours_spent(
    pdf: &[u8],
    options: &Options,
) -> Result<
    (
        gsref::Rendered,
        Vec<&'static str>,
        ifpdf_render::Spent,
        bool,
    ),
    Error,
> {
    let doc = open(pdf);
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let beyond = by_standard_beyond_first(&r.warnings);
        let rendered = match options.bits {
            Bits::Eight => to_gsref(&r.plates),
            Bits::Sixteen => to_gsref_psd(&r.plates),
        };
        (rendered, codes, r.spent, beyond)
    })
}

//
//
//
const KIND_ROWS: &[KindRow] = &[
    // DeviceN `[/All]` in a `/CS /DeviceGray` form as Separation `/All` there: the render by the
    // standard differs from the gs hash on its three jobs, the render with the Ts1 kind equals
    // it (the buffer conversion of `ifpdf-color` `convert.rs`, one event at `Do`).
    KindRow {
        case: "А-DnAll-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "А-DnAll-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "А-AllM-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "А-AllM-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "А-рампа-k256-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "А-рампа-k256-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-DnCA-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-DnCA-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-DnCMY-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-DnCMY-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-IdxC-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-IdxC-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepCm-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepCm-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepKg-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepKg-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepKk-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepKk-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepMr-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-SepMr-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-изобр-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-изобр-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-DnCMY-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-DnCMY-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-SepCm-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-SepCm-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-SepKg-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-рампа-SepKg-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-случай-05-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-случай-05-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-случай-06-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-случай-06-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-шейд-fGray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "П-шейд-fGray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: GRAY_BUFFER,
    },
    KindRow {
        case: "Cal-CalRGB-fRGB",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-IdxCal-fRGB",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-image-fRGB",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-CalRGB-fRGB",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-CalGray-fRGB",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-IdxCal-fRGB",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "Cal-image-fRGB",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "П-SepMr-ficcW",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-SepMr-ficcW",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-01-ficcW",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-01-ficcW",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-07-ficcW",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-07-ficcW",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-12-ficcW",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-12-ficcW",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-21-ficcW",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-21-ficcW",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-23-ficcW",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
    KindRow {
        case: "П-случай-23-ficcW",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::GroupCie,
        also: &[],
        why: GROUP_CIE_WHY,
    },
];

/// Reason for the rows of the `/CS /DeviceGray` forms (kind Ts1): the buffer is not white.
/// Kind C10 rows (no gs code, "by the standard without gs reproduction"): a DeviceRGB paint
/// (a Separation alternate too) in the isolated form group `/CS [/ICCBased WideGamut]` is in
/// the group's space (ISO 32000-2 §11.7.2 (b)); gs links it from its default RGB profile.
///
const GROUP_CIE_WHY: &str = "DeviceRGB in an ICCBased RGB group: the group's space, identity \
     (ISO 32000-2 §11.7.2 (b)); gs — a link from its default RGB profile";

const GRAY_BUFFER: &str = "буфер изолированной группы формы /CS /DeviceGray — K = 1 − b, \
     C = M = Y = 0 (ISO 32000-2 §11.7.2: результат группы — в её пространстве; DeviceGray → \
     CMYK — §10.3.2 → §10.4.2.3); gs — связь sGrey → выход, четыре краски";

/// The work row in [`KIND_ROWS`].
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.ppi)
}

/// Rows (case, device, ppi) of [`KIND_ROWS`] that differ from gs by the pixel centres too (ISO
/// 32000-2, 10.7.4): the right edge of the image, 45 pt, lies at 187.5 px, on the centres of a
/// column that gs paints and the engine does not. They equal gs with the kind in the gs mode only.
///
const CENTRES_ROWS: &[(&str, &str, u32)] = &[("Cal-image-fRGB", "tiffsep", 300)];

fn by_centres(job: &Job<'_>) -> bool {
    CENTRES_ROWS.contains(&(job.case.name.as_str(), job.device.name(), job.ppi))
}

/// The render with the row's kind in the set, of [`CENTRES_ROWS`] in the gs mode: the hash.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    kind_hash_in(job, row, by_centres(job))
}

fn kind_hash_in(job: &Job<'_>, row: &KindRow, gs_mode: bool) -> Result<String, String> {
    let mut options = with_kind(&job.options(), row);
    options.gs_mode |= gs_mode;
    own_seen(&job.case.pdf, &options)
        .map(|(r, ..)| r.hash)
        .map_err(|e| format!("render with the kind: {e}"))
}

/// Check of the variant row against the gs hash of `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let (own, _, spent, _) =
        own_seen(&job.case.pdf, &job.options()).map_err(|e| format!("рендер: {e}"))?;
    if by_centres(job) && kind_hash_in(job, row, false)? == file {
        return Err("equals gs without the gs mode: the line of CENTRES_ROWS is stale".into());
    }
    kind_row_check(row, &own.hash, &spent, &kind_hash(job, row)?, file)
}

fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let result = own_seen(&job.case.pdf, &job.options());
    //
    if let (Expect::Match, Ok((_, _, spent, _)), None) = (job.case.expect, &result, kind_of(job))
        && !BY_STANDARD_SAME
            .iter()
            .any(|(name, _)| job.case.name == *name)
        && let Some(e) = kinds_on_match(spent)
    {
        return Err(e);
    }
    // A 'matched' row with an entry ([`BY_STANDARD_SAME`]) — without the exact Ts1 sub-count,
    // except the white DeviceGray buffer ([`WHITE_GRAY`]: the event on `Do` by the rule).
    if let (Expect::Match, Ok((_, _, spent, _)), None) = (job.case.expect, &result, kind_of(job))
        && BY_STANDARD_SAME
            .iter()
            .any(|(name, why)| job.case.name == *name && *why != WHITE_GRAY)
        && spent.color.gray_exact > 0
    {
        return Err(format!(
            "row BY_STANDARD_SAME, but the exact Ts1 count {}",
            spent.color.gray_exact
        ));
    }
    let result = result.map(|(r, codes, _, beyond)| {
        // An entry of the Ts1 'first event' on a 'matched' row is lawful.
        let codes = if beyond && kind_of(job).is_none() {
            codes
        } else {
            codes
                .into_iter()
                .filter(|c| *c != ifpdf_color::BY_STANDARD)
                .collect()
        };
        (r, codes)
    });
    match (job.case.expect, result) {
        (Expect::NotReady(label), Err(Error::NotReady(missing))) => {
            if missing.iter().any(|m| m.task == label) {
                Ok(("not_ready".into(), "-".into()))
            } else {
                Err(format!("ждали NotReady «{label}», вышло {missing:?}"))
            }
        }
        (Expect::NotReady(label), other) => Err(format!(
            "ждали NotReady «{label}», вышло {:?}",
            other.map(|_| "Ok")
        )),
        (Expect::StandardAs(_), Ok((r, codes))) => {
            if codes.contains(&ifpdf_color::BY_STANDARD) {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!(
                    "by the standard without pdf.by_standard: {codes:?}"
                ))
            }
        }
        (Expect::Match, Ok((_, codes)))
            if codes.contains(&ifpdf_color::BY_STANDARD)
                && !BY_STANDARD_SAME
                    .iter()
                    .any(|(name, _)| job.case.name == *name) =>
        {
            Err(format!(
                "a match with gs, but pdf.by_standard (the output does not differ from gs — an entry is not needed): {codes:?}"
            ))
        }
        (_, Ok((r, _))) => Ok((r.hash.clone(), format!("{}x{}", r.width, r.height))),
        (_, Err(e)) => Err(format!("рендер: {e}")),
    }
}

/// A `/CS /DeviceGray` form with spot colourants only: the gray buffer is white, the link sGrey →
/// output and K = 1 − b on it match; the Ts1 event of the buffer conversion is one per `Do` by the
/// rule (phase A of the buffer does not see it), the entry of the exact sub-count exists.
///
const WHITE_GRAY: &str = "the buffer of a DeviceGray group is white (the form holds spots alone): the \
     sGrey link and K = 1 − b are equal, the event Ts1 at Do is by the rule";

/// The 'matched' cases that do have a `pdf.by_standard` entry after all, and why (where the
/// alternate gives the same tones as the direct gs write).
const BY_STANDARD_SAME: &[(&str, &str)] = &[
    ("П-SpA-fGray", WHITE_GRAY),
    (
        "П-cmyk-SepKg-fCMYK-pso",
        "gray 1 − t in a CMYK group — only K by the gray curve: at tints 1.0 and 0.5 the same values as the T path of gs",
    ),
    (
        "П-cmyk-SepKk-fCMYK-pso",
        "alternate DeviceCMYK (0, 0, 0, t) in a DeviceCMYK group — the identity; the C path at 8 bits matches the T path of gs",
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
            panic!("line of group_color.tsv: {line}")
        };
        rows.insert(
            format!("{name}\t{device}\t{ppi}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

static GS: Mutex<()> = Mutex::new(());

fn parallel<T: Send, J: Sync>(jobs: &[J], f: impl Fn(&J) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    // At most 4 threads, gs one process each ([`GS`]; decision 2026-11-29).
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
        eprintln!("hashes: skipped — the file is being regenerated");
        return;
    }
    let cases = all();
    let (jobs, _) = common::shared::sample("group_color hashes", jobs(&cases), false);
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
    let total = jobs.len();
    assert!(
        errors.is_empty(),
        "synthetics of group colour: {} of {total} wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("synthetics of group colour: {total} of {total} by the file");
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "regeneration of the file — only with gs on macOS");
        return;
    }
    // Selection by name prefix for debugging (`PDFE_A3_ONLY=P-`): without comparison with the file.
    let only = std::env::var("PDFE_A3_ONLY").ok();
    assert!(
        !(regen && only.is_some()),
        "regeneration of the file — for all cases"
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
            if let Some(twin) = &c.twin16 {
                fs::write(dir.join(format!("{}-двойник16.pdf", c.name)), twin).unwrap();
            }
        }
    }
    // The jobs of each case before sampling: an `Allowed` case is stale only when all of them ran
    // and every one equals gs.
    let mut per_case: BTreeMap<String, usize> = BTreeMap::new();
    for job in jobs(&cases) {
        *per_case.entry(job.case.name.clone()).or_default() += 1;
    }
    let (jobs, _) = common::shared::sample("group_color with_gs", jobs(&cases), only.is_some());
    let cache = cache();
    let inputs = Temp::new("group-color-inputs");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    let reference = |name: &str, pdf: &[u8], job: &Job<'_>| {
        let input = input(&inputs.0, name, pdf);
        let reference = common::shared::reference(&cache, &input, &job.recipe(), &GS);
        if job.device == Device::Tiffsep {
            return reference;
        }
        let own = own_seen(pdf, &job.options())
            .map(|(o, ..)| o.names)
            .unwrap_or_default();
        reference.map(|(r, complaint)| (in_order_of(&r, &own), complaint))
    };
    let results = parallel(&jobs, |job| -> (String, Option<String>, Option<bool>) {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let own = own_result(job);
        // `Allowed`: whether this job equals gs; the difference reported, not followed (R5).
        let mut allowed_same = None;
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
            Err(e) => {
                errors.push(format!("нет эталона gs: {e:?}"));
                None
            }
        };
        if let (Expect::StandardAs(clause), Some((_, hash)), Ok((own_hash, _))) =
            (job.case.expect, &gs, &own)
        {
            if own_hash == hash {
                errors.push(format!(
                    "по стандарту ({clause}), а свой совпал с gs: строка устарела"
                ));
            }
            match job.case.twin_for(job.device) {
                Some(twin) => match reference(&format!("{}-двойник", job.case.name), twin, job)
                {
                    Ok((r, _)) => {
                        let twin_hash = plates_hash(&r);
                        if *own_hash != twin_hash {
                            let side = ours(&job.case.pdf, &job.options()).ok();
                            let diff = side.map_or(String::new(), |(side, _)| {
                                units(&gsref::compare(&side, &r, &thresholds))
                            });
                            errors.push(format!(
                                "by the standard ({clause}): the own {own_hash} ≠ gs of the twin {twin_hash}: {diff}"
                            ));
                        }
                    }
                    Err(e) => errors.push(format!("нет эталона gs двойника: {e:?}")),
                },
                None => errors.push(format!("по стандарту ({clause}) без двойника")),
            }
        }
        if let (Expect::Allowed(clause), Some((reference, hash)), Ok((own_hash, _))) =
            (job.case.expect, &gs, &own)
        {
            allowed_same = Some(own_hash == hash);
            if own_hash != hash {
                match ours(&job.case.pdf, &job.options()) {
                    Ok((side, _)) => eprintln!(
                        "{key}: allowed ({clause}), own ≠ gs: {}",
                        units(&gsref::compare(&side, reference, &thresholds))
                    ),
                    Err(e) => errors.push(format!("рендер: {e}")),
                }
            }
        }
        // A variant row: the render with the kind in the set is compared with gs, while the own
        // one must differ.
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
                match &gs {
                    // A kind without gs code: no render reproduces gs; own ≠ gs (above) and
                    // the count ([`hashes`]) are the row's check.
                    Some((_, hash)) if !row.kind.has_gs_code() => Ok((hash.clone(), String::new())),
                    _ => kind_hash(job, row).map(|hash| (hash, String::new())),
                }
            }
            None => own.clone(),
        };
        let line_value = if job.case.expect == Expect::Match {
            match &gs {
                Some((reference, hash)) => {
                    match &compared {
                        Ok((own_hash, _)) if own_hash == hash => {}
                        Ok(_) => {
                            let side = ours(&job.case.pdf, &options).ok();
                            let diff = side.map_or(String::new(), |(side, _)| {
                                units(&gsref::compare(&side, reference, &thresholds))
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
        (line, error, allowed_same)
    });
    if regen {
        let mut text = String::from(
            "# Synthetics of group colour: name\tdevice\tppi\tsha256 of the input\tsize\thash \
             of the plates or the expectation. Recomputed only from the gs references.\n",
        );
        for (line, ..) in &results {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("group_color.tsv regenerated");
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
        if equal && per_case.get(name) == Some(&ran) {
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
        "synthetics of group colour with gs{kept}: {} of {total} wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("synthetics of group colour with gs: {total} of {total}");
}

/// Plates with a difference: name, largest difference, number of points.
fn units(results: &gsref::UnitResults) -> String {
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
}

// ---------------------------------------------------------------- census ⇔ render

/// The not-ready state of the page census is the render's: the `inks` flags and the compositor by
/// resources (`ifpdf_render::compositor_enabled`).
pub fn census_missing(pdf: &[u8]) -> Vec<ifpdf_render::Missing> {
    let doc = open(pdf);
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("interpreter")
        .value;
    let outcome = interpreter.inks(&page).expect("census");
    let mut features: BTreeSet<Feature> = outcome.features.clone();
    if ifpdf_render::compositor_enabled(
        &doc,
        &page,
        ifpdf_model::AnnotationChoice::Print,
        &features,
    )
    .expect("compositor")
    {
        features.insert(Feature::GsCompositor);
    }
    ifpdf_render::missing(&features)
}

/// A3 'census ⇔ render': the census is ready ⇔ the render without a 'draft' (`tiffsep`, 8 bit, 72
/// ppi) is not `NotReady`. No gs.
#[test]
fn census_matches_render() {
    // Not-ready after a pass that the census does not see: (case, why). None now: `/All` in a
    // nested mask group with a service RGB is painted without its CMYK alternate.
    const KNOWN: &[(&str, &str)] = &[];
    let cases = all();
    for (name, _) in KNOWN {
        assert!(
            cases.iter().any(|c| c.name == *name),
            "exception {name}: no such case"
        );
    }
    let errors: Vec<String> = parallel(&cases, |case| {
        let ready = census_missing(&case.pdf).is_empty();
        let rendered = ours(&case.pdf, &options(case, 72));
        let not_ready = matches!(rendered, Err(Error::NotReady(_)));
        let known = KNOWN.iter().any(|(name, _)| *name == case.name);
        // An exception without a discrepancy is an error too.
        let differ = ready == not_ready;
        if known && !differ {
            return Some(format!(
                "{}: no difference — the exception is no longer needed",
                case.name
            ));
        }
        (differ && !known).then(|| {
            format!(
                "{}: census {}, render {:?}",
                case.name,
                if ready {
                    "готова"
                } else {
                    "не готова"
                },
                rendered.map(|_| "Ok")
            )
        })
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        errors.is_empty(),
        "census ⇔ render: {} of {}:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
}

// ---------------------------------------------------------------- cases

fn all() -> Vec<Case> {
    let mut cases = Vec::new();
    cases.extend(process());
    cases.extend(process_paths());
    cases.extend(process_ramps());
    cases.extend(process_state());
    cases.extend(process_random());
    cases.extend(process_cmyk());
    cases.extend(one_object());
    cases.extend(all_group());
    cases.extend(all_mask());
    cases.extend(all_nested_mask());
    cases.extend(mask_cie());
    cases.extend(cal_mask());
    cases
}

/// Tones of the operand row.
fn tones(text: &str) -> Vec<f64> {
    text.split(' ').map(|t| t.parse().unwrap()).collect()
}

/// An object of kinds P and A: the resource space, two sets of tones, the 'alternate' twin (the
/// colour of the alternate space = the output of the tint transform; `None` — no twin).
struct Obj {
    space: &'static str,
    tones: [&'static str; 2],
    twin: Option<fn(&[f64]) -> String>,
}

/// Objects of kind P.
fn process_objects() -> Vec<Obj> {
    vec![
        Obj {
            space: "SepCm",
            tones: ["1", "0.5"],
            twin: Some(|t| format!("0 {} 0 0 k", fmt(t[0]))),
        },
        Obj {
            space: "SepKg",
            tones: ["1", "0.5"],
            twin: Some(|t| format!("{} g", fmt(1.0 - t[0]))),
        },
        Obj {
            space: "SepKk",
            tones: ["1", "0.5"],
            twin: Some(|t| format!("0 0 0 {} k", fmt(t[0]))),
        },
        Obj {
            space: "SepMr",
            tones: ["1", "0.5"],
            twin: Some(|t| format!("1 {} 1 rg", fmt(1.0 - t[0]))),
        },
        Obj {
            space: "DnCMY",
            tones: ["1 0.5 0", "0.2 0.4 0.6"],
            twin: Some(|t| format!("{} {} {} 0 k", fmt(t[2]), fmt(t[0]), fmt(t[1]))),
        },
        Obj {
            space: "DnCA",
            tones: ["1 0.5", "0.3 1"],
            twin: Some(|t| format!("{} {} 0 0 k", fmt(t[1]), fmt(t[0]))),
        },
        Obj {
            space: "IdxC",
            tones: ["1", "0"],
            twin: Some(|t| format!("0 {} 0 0 k", fmt(t[0]))),
        },
        Obj {
            space: "SpA",
            tones: ["1", "0.5"],
            twin: None,
        },
    ]
}

/// Two tiles of the object (tones 1 and 2) or of its twin.
fn obj_paints(doc: &mut Doc, obj: &Obj, twin: bool) -> Vec<String> {
    obj.tones
        .iter()
        .map(|t| match (twin, obj.twin) {
            (true, Some(f)) => f(&tones(t)),
            _ => format!("{} {t} scn", doc.cs(obj.space)),
        })
        .collect()
}

/// Painting of the `psdcmyk16` twin: the same alternate colour through Separation `/Non`.
///
/// The `tiffsep` twin writes the alternate colour directly (`k`, `rg`, `g` — path K), while the
/// case goes through the alternate (path C). At 8 bits the paths of the case tones match after `≫
/// 8`, at 16 they do not (732 of 2,268 tones). The name prefix `None` is painted by gs through the
/// alternate in any context, in a CMYK group too — by path C, like the case by the standard.
/// Separation — the same alternate and the same function with the same tones; DeviceN (the
/// functions `DnCMY`, `DnCA` only permute the tones and append zeros) — a constant function with
/// the same output numbers, tone 1.
fn non_paint(doc: &mut Doc, space: &'static str, tones: &str) -> String {
    let t: Vec<&str> = tones.split(' ').collect();
    let (name, array) = match space {
        "DnCMY" | "DnCA" => {
            let out = if space == "DnCMY" {
                [t[2], t[0], t[1], "0"]
            } else {
                [t[1], t[0], "0", "0"]
            }
            .join(" ");
            let array = format!("[/Separation /Non /DeviceCMYK {}]", f2(&out, &out));
            return format!(
                "{} 1 scn",
                doc.custom(&format!("Non{}", out.replace(' ', "_")), array)
            );
        }
        _ => {
            let array = doc.array(space);
            let rest = array
                .strip_prefix("[/Separation /")
                .unwrap_or_else(|| panic!("{space}: not a Separation"));
            let k = rest.find(' ').expect("colourant name");
            (
                format!("Non{space}"),
                format!("[/Separation /Non{}", &rest[k..]),
            )
        }
    };
    format!("{} {tones} scn", doc.custom(&name, array))
}

/// A page of the `psdcmyk16` twin ([`non_paint`]): the object's tiles in context.
fn obj_page_non(obj: &Obj, ctx: &str) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints: Vec<String> = obj
        .tones
        .iter()
        .map(|t| non_paint(&mut doc, obj.space, t))
        .collect();
    let w = width(paints.len());
    in_context(doc, ctx, &tiles(&paints), w, 30)
}

/// A page: the object's tiles in context.
fn obj_page(obj: &Obj, ctx: &str, twin: bool) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints = obj_paints(&mut doc, obj, twin);
    let w = width(paints.len());
    in_context(doc, ctx, &tiles(&paints), w, 30)
}

/// P: objects × contexts (recipe `gsref`; `ficcP` — its own family).
fn process() -> Vec<Case> {
    let mut cases = Vec::new();
    for obj in process_objects() {
        for ctx in CONTEXTS {
            cases.push(case(
                format!("П-{}-{ctx}", obj.space),
                obj_page(&obj, ctx, false),
            ));
        }
    }
    cases
}

/// P of a 2 × 1 image (tones 1.0 and 0.5) and an axial shading: Separation `/Cyan` with the
/// alternate DeviceCMYK (0, t, 0, 0); the twin — the same through the alternate. The twin of the
/// image — Indexed with base DeviceCMYK (one component, as for Separation): for a DeviceCMYK image
/// gs paints an extra column of the right edge at 300 ppi (measurement of step 4); the colour of
/// the entries — the output of the tint transform.
fn image_page(ctx: &str, twin: bool) -> Vec<u8> {
    let mut doc = Doc::new();
    let image = if twin {
        doc.image("[/Indexed /DeviceCMYK 1 <00FF000000800000>]", 2, 1, &[0, 1])
    } else {
        let space = doc.array("SepCm");
        doc.image(&space, 2, 1, &[255, 128])
    };
    in_context(
        doc,
        ctx,
        &format!("q 40 0 0 20 5 5 cm /{image} Do Q"),
        70,
        30,
    )
}

fn shading_page(ctx: &str, twin: bool) -> Vec<u8> {
    let mut doc = Doc::new();
    let (space, function) = if twin {
        ("/DeviceCMYK".to_string(), f2("0 0 0 0", "0 1 0 0"))
    } else {
        (doc.array("SepCm"), f2("0", "1"))
    };
    let shading = doc.shading(&format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [5 0 65 0] /Function {function} >>"
    ));
    in_context(
        doc,
        ctx,
        &format!("q 5 5 60 20 re W n /{shading} sh Q"),
        70,
        30,
    )
}

/// A shading of an even tone (1.0 and 0.5 — two bands) for a non-native CMYK group: the tint
/// gradient of Separation through the alternate is interpolated by gs differently from the four
/// components of the DeviceCMYK twin (±1–3 at 72–300 ppi; own twin = gs of the twin, own gradient =
/// gs in RGB groups — measurement of step 4), so the twin checks the 'shading through the
/// alternate' path, not the interpolation.
fn flat_shading_page(ctx: &str, twin: bool) -> Vec<u8> {
    let mut doc = Doc::new();
    let space = if twin {
        "/DeviceCMYK".to_string()
    } else {
        doc.array("SepCm")
    };
    let mut body = String::new();
    for (i, t) in ["1", "0.5"].iter().enumerate() {
        let function = if twin {
            f2(&format!("0 {t} 0 0"), &format!("0 {t} 0 0"))
        } else {
            f2(t, t)
        };
        let shading = doc.shading(&format!(
            "<< /ShadingType 2 /ColorSpace {space} /Coords [5 0 65 0] /Function {function} >>"
        ));
        let x = 5 + 30 * i;
        body.push_str(&format!("q {x} 5 25 20 re W n /{shading} sh Q\n"));
    }
    in_context(doc, ctx, &body, 70, 30)
}

fn process_paths() -> Vec<Case> {
    let mut cases = Vec::new();
    for (kind, page, standard) in [
        (
            "изобр",
            image_page as fn(&str, bool) -> Vec<u8>,
            image_page as fn(&str, bool) -> Vec<u8>,
        ),
        ("шейд", shading_page, flat_shading_page),
    ] {
        for ctx in ["page", "pgRGB", "fRGB", "fGray", "ficcS"] {
            cases.push(case(format!("П-{kind}-{ctx}"), page(ctx, false)));
        }
        let page = standard;
        let kind = if kind == "шейд" {
            "шейд-ровный"
        } else {
            kind
        };
        // ICCBased CMYK group: Cyan…Black are its components (ISO 32000-2 §11.7.2 (a)), as
        // gs paints them — a "match" row.
        cases.push(case(format!("П-{kind}-ficcP"), page("ficcP", false)));
        cases.push(
            case(format!("П-{kind}-fCMYK-pso"), page("fCMYK", false))
                .set(Recipe::Pso)
                .standard_as(P_CLAUSE, page("fCMYK", true)),
        );
    }
    cases
}

/// Painting of a ramp cell of tone i/255.
type Paint = fn(&mut Doc, u32) -> String;

/// A 256-tone ramp: a 16 × 16 grid of 5 pt cells; `paint(i)` — painting of tone i/255.
///
fn ramp_page(ctx: &str, paint: impl Fn(&mut Doc, u32) -> String) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints: Vec<String> = (0..256).map(|i| paint(&mut doc, i)).collect();
    in_context(doc, ctx, &grid(&paints), 80, 80)
}

/// Ramps of step 1: P (`SepKg`, `SepCm`, `DnCMY`) in RGB, Gray, ICCBased sRGB, WideGamut, sGrey
/// groups; P (`SepCm`, `DnCMY`, `DnCA`) in `/CS /DeviceCMYK` on `Recipe::Pso` (by the standard —
/// the alternate, the twin — the alternate colour).
fn process_ramps() -> Vec<Case> {
    let t = byte_tone;
    let u = |i: u32| byte_tone(255 - i);
    let mut cases = Vec::new();
    for ctx in ["fRGB", "fGray", "ficcS", "ficcW", "ficcG"] {
        cases.push(case(
            format!("П-рампа-SepKg-{ctx}"),
            ramp_page(ctx, |d, i| format!("{} {} scn", d.cs("SepKg"), t(i))),
        ));
        cases.push(case(
            format!("П-рампа-SepCm-{ctx}"),
            ramp_page(ctx, |d, i| format!("{} {} scn", d.cs("SepCm"), t(i))),
        ));
        cases.push(case(
            format!("П-рампа-DnCMY-{ctx}"),
            ramp_page(ctx, |d, i| {
                format!("{} {} {} 0.5 scn", d.cs("DnCMY"), t(i), u(i))
            }),
        ));
    }
    let foreign: [(&str, Paint, Paint, Paint); 3] = [
        (
            "SepCm",
            |d, i| format!("{} {} scn", d.cs("SepCm"), byte_tone(i)),
            |_, i| format!("0 {} 0 0 k", byte_tone(i)),
            |d, i| non_paint(d, "SepCm", &byte_tone(i)),
        ),
        (
            "DnCMY",
            |d, i| {
                format!(
                    "{} {} {} 0.5 scn",
                    d.cs("DnCMY"),
                    byte_tone(i),
                    byte_tone(255 - i)
                )
            },
            |_, i| format!("0.5 {} {} 0 k", byte_tone(i), byte_tone(255 - i)),
            |d, i| {
                let tones = format!("{} {} 0.5", byte_tone(i), byte_tone(255 - i));
                non_paint(d, "DnCMY", &tones)
            },
        ),
        (
            "DnCA",
            |d, i| {
                format!(
                    "{} {} {} scn",
                    d.cs("DnCA"),
                    byte_tone(i),
                    byte_tone(255 - i)
                )
            },
            |_, i| format!("{} {} 0 0 k", byte_tone(255 - i), byte_tone(i)),
            |d, i| {
                non_paint(
                    d,
                    "DnCA",
                    &format!("{} {}", byte_tone(i), byte_tone(255 - i)),
                )
            },
        ),
    ];
    for (name, page, twin, twin16) in foreign {
        cases.push(
            case(
                format!("П-рампа-{name}-fCMYK-pso"),
                ramp_page("fCMYK", page),
            )
            .set(Recipe::Pso)
            .standard_as(P_CLAUSE, ramp_page("fCMYK", twin))
            .twin16(ramp_page("fCMYK", twin16)),
        );
    }
    cases
}

/// P with `ca 0.5`, the blend modes Multiply and Difference over a background, with `op`/`OPM 1`
/// over a spot colourant, in an RGB knockout group and in a non-isolated group inside an isolated
/// RGB one.
fn process_state() -> Vec<Case> {
    let background = "q 0.3 0.6 0.9 rg 0 0 70 30 re f Q\n";
    let mut cases = Vec::new();
    for obj in process_objects()
        .into_iter()
        .filter(|o| matches!(o.space, "SepCm" | "SepKg" | "DnCMY" | "DnCA"))
    {
        for (variant, ctx, prefix, under) in [
            ("ca", "fRGB", "/Half gs ", ""),
            ("mul", "fRGB", "/Mul gs ", background),
            ("dif", "fRGB", "/Dif gs ", background),
            ("op", "fRGB", "/Op gs ", "spot"),
            ("ko", "koRGB", "/Half gs ", background),
            ("ni", "niRGB", "/Half gs ", background),
        ] {
            let mut doc = Doc::new();
            let paints: Vec<String> = obj_paints(&mut doc, &obj, false)
                .into_iter()
                .map(|p| format!("{prefix}{p}"))
                .collect();
            let under = if under == "spot" {
                let spa = doc.cs("SpA");
                tiles(&[format!("{spa} 0.5 scn"), format!("{spa} 0.5 scn")])
            } else {
                under.to_string()
            };
            let body = format!("{under}{}", tiles(&paints));
            let name = format!("П-{variant}-{}", obj.space);
            let page = in_context(doc, ctx, &body, 70, 30);
            cases.push(if variant == "op" {
                case(name, page)
                    .standard_as(OP_CLAUSE, op_twin(&obj, ctx))
                    .twin16(op_twin_non(&obj, ctx))
            } else {
                case(name, page)
            });
        }
    }
    cases
}

/// Separation and DeviceN through the alternate under OP — the process colourants of the alternate
/// are painted, the spot colourants are kept (§8.6.7; in a group — CompatibleOverprint,
/// §11.7.4.3); gs knocks out all planes, in an RGB group — for DeviceCMYK too (measurement of step
/// 1, `state`).
const OP_CLAUSE: &str = "ISO 32000-1 §8.6.7, S10";

/// The `op` twin: tiles — with the alternate colour in Multiply mode over the same SpotA backdrop.
/// The SpotA backdrop erases the process channels of the RGB group to white (§11.7.4.2), so the
/// process channels of the tile are the alternate's colour (B = cₛ), and an unmentioned spot
/// colourant (cₛ = 1.0) is the backdrop (B = c_b): what S10 gives.
fn op_twin(obj: &Obj, ctx: &str) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints: Vec<String> = obj_paints(&mut doc, obj, true)
        .into_iter()
        .map(|p| format!("/Mul gs {p}"))
        .collect();
    let spa = doc.cs("SpA");
    let under = tiles(&[format!("{spa} 0.5 scn"), format!("{spa} 0.5 scn")]);
    let body = format!("{under}{}", tiles(&paints));
    in_context(doc, ctx, &body, 70, 30)
}

/// The `op` twin for `psdcmyk16`: as [`op_twin`], tiles — [`non_paint`].
fn op_twin_non(obj: &Obj, ctx: &str) -> Vec<u8> {
    let mut doc = Doc::new();
    let paints: Vec<String> = obj
        .tones
        .iter()
        .map(|t| format!("/Mul gs {}", non_paint(&mut doc, obj.space, t)))
        .collect();
    let spa = doc.cs("SpA");
    let under = tiles(&[format!("{spa} 0.5 scn"), format!("{spa} 0.5 scn")]);
    let body = format!("{under}{}", tiles(&paints));
    in_context(doc, ctx, &body, 70, 30)
}

/// P and A, random scenes (≥ 20): the context, objects, tones, `ca` and modes — the seed is here.
fn process_random() -> Vec<Case> {
    const SEED: u64 = 0x5129_0001;
    const CTX: [&str; 13] = [
        "page", "pgRGB", "fRGB", "fGray", "ficcS", "ficcW", "ficcG", "ficcI", "fCMYK", "fRGBni",
        "fnone", "nest", "niRGB",
    ];
    const SPACES: [(&str, usize); 9] = [
        ("SepCm", 1),
        ("SepKg", 1),
        ("SepKk", 1),
        ("SepMr", 1),
        ("DnCMY", 3),
        ("DnCA", 2),
        ("IdxC", 1),
        ("SpA", 1),
        ("AllM", 1),
    ];
    const PREFIX: [&str; 4] = ["", "/Half gs ", "/Mul gs ", "/Dif gs "];
    let mut rng = Lcg(SEED);
    let mut cases = Vec::new();
    for k in 0..24 {
        let ctx = CTX[rng.below(CTX.len() as u64) as usize];
        let mut doc = Doc::new();
        let mut paints = vec!["0.8 0.5 0.2 rg".to_string()];
        for _ in 0..3 {
            let (space, n) = SPACES[rng.below(SPACES.len() as u64) as usize];
            let prefix = PREFIX[rng.below(PREFIX.len() as u64) as usize];
            let values: Vec<String> = (0..n)
                .map(|_| {
                    if space == "IdxC" {
                        rng.below(2).to_string()
                    } else {
                        rng.grid(0.0, 1.0)
                    }
                })
                .collect();
            paints.push(format!(
                "{prefix}{} {} scn",
                doc.cs(space),
                values.join(" ")
            ));
        }
        let w = width(paints.len());
        cases.push(case(
            format!("П-случай-{k:02}-{ctx}"),
            in_context(doc, ctx, &tiles(&paints), w, 30),
        ));
    }
    cases
}

/// P in a CMYK group that is not the output: ICCBased PSO (`ficcP`, the `gsref` recipe) gives the
/// group's components (ISO 32000-2 §11.7.2 (a)), as gs: "match"; `/CS /DeviceCMYK` with the
/// recipe's CMYK not equal to the output (`fCMYK`, `Recipe::Pso`) goes through the alternate by the
/// standard.
fn process_cmyk() -> Vec<Case> {
    let mut cases = Vec::new();
    for obj in process_objects() {
        for (ctx, set, suffix) in [("ficcP", Recipe::Gsref, ""), ("fCMYK", Recipe::Pso, "-pso")] {
            let name = format!("П-cmyk-{}-{ctx}{suffix}", obj.space);
            let c = case(&name, obj_page(&obj, ctx, false)).set(set);
            let same = BY_STANDARD_SAME.iter().any(|(n, _)| *n == name);
            cases.push(match obj.twin {
                _ if ctx == "ficcP" => c,
                Some(_) if !same && obj.space.starts_with(['S', 'D']) => c
                    .standard_as(P_CLAUSE, obj_page(&obj, ctx, true))
                    .twin16(obj_page_non(&obj, ctx)),
                Some(_) if !same => c.standard_as(P_CLAUSE, obj_page(&obj, ctx, true)),
                _ => c,
            });
        }
    }
    cases
}

/// One Separation `/Cyan` object (`SepCm`, one resource entry) on a page, in the native and in a
/// non-native group of one page; the twin — the object only in the non-native group replaced by the
/// alternate. `parts` — which of the three parts (page, native, non-native) paint tiles; the groups
/// are always there.
fn one_object_parts(native: &str, foreign: &str, twin: bool, parts: [bool; 3]) -> Vec<u8> {
    let mut doc = Doc::new();
    doc.cs("SpA");
    let cyan = doc.cs("SepCm");
    let paints = [format!("{cyan} 1 scn"), format!("{cyan} 0.5 scn")];
    let alternate = ["0 1 0 0 k".to_string(), "0 0.5 0 0 k".to_string()];
    let part = |on: bool, paints: &[String]| if on { tiles(paints) } else { String::new() };
    let a = wrap(&mut doc, native, &part(parts[1], &paints), 70, 30);
    let b = wrap(
        &mut doc,
        foreign,
        &part(parts[2], if twin { &alternate } else { &paints }),
        70,
        30,
    );
    let content = format!(
        "{}\n{}q 1 0 0 1 70 0 cm /{a} Do Q\nq 1 0 0 1 140 0 cm /{b} Do Q",
        scene::SPOT_REG,
        part(parts[0], &paints)
    );
    doc.finish("", &content, 210, 30)
}

fn one_object_page(native: &str, foreign: &str, twin: bool) -> Vec<u8> {
    one_object_parts(native, foreign, twin, [true; 3])
}

/// With gs — only on the `gsref` recipe (page, native `/CS /DeviceCMYK`, non-native ICCBased PSO).
///
///
///
///
fn one_object() -> Vec<Case> {
    vec![
        // The ICCBased PSO part paints Cyan into its component, as gs: "match".
        case(
            "П-один-объект-fCMYK-ficcP",
            one_object_page("fCMYK", "ficcP", false),
        ),
    ]
}

/// One `/Cyan` object by one reference on a page, in the native and in a non-native group — each
/// part as for a page where only it paints tiles (the decision is prepared for the target, the
/// shared cache entry is right). Both recipes; without gs.
#[test]
fn one_object_parts_as_single_pages() {
    for (native, foreign, set) in [
        ("fCMYK", "ficcP", Recipe::Gsref),
        ("ficcI", "fCMYK", Recipe::Pso),
    ] {
        let mut c = case("one object", one_object_page(native, foreign, false)).set(set);
        let (all, _) = ours(&c.pdf, &options(&c, 72)).unwrap();
        for part in 0..3 {
            let mut parts = [false; 3];
            parts[part] = true;
            c.pdf = one_object_parts(native, foreign, false, parts);
            let (single, _) = ours(&c.pdf, &options(&c, 72)).unwrap();
            assert_eq!(all.width, 210);
            let columns = part * 70..(part + 1) * 70;
            for (a, b) in all.plates.iter().zip(&single.plates) {
                assert_eq!(a.name, b.name);
                let (gsref::Samples::U8(x), gsref::Samples::U8(y)) = (&a.ink, &b.ink) else {
                    panic!("8 bits")
                };
                let differ = x
                    .iter()
                    .zip(y)
                    .enumerate()
                    .filter(|(i, (p, q))| columns.contains(&(i % 210)) && p != q)
                    .count();
                assert_eq!(
                    differ,
                    0,
                    "{native}+{foreign}: part {part}, {}",
                    String::from_utf8_lossy(&a.name)
                );
            }
        }
    }
}

/// A: `AllM` and `DnAll` × the P contexts (DeviceN `[/All]` — G, as now); `ca 0.5`; a spot
/// colourant registered after `/All`; the ramps of step 1 in an RGB group, ICCBased PSO and `/CS
/// /DeviceCMYK` on `Recipe::Pso`; a non-output CMYK — as gs.
fn all_group() -> Vec<Case> {
    let all_m = Obj {
        space: "AllM",
        tones: ["1", "0.5"],
        twin: None,
    };
    let dn_all = Obj {
        space: "DnAll",
        tones: ["1", "0.5"],
        twin: None,
    };
    let mut cases = Vec::new();
    for ctx in CONTEXTS {
        cases.push(case(format!("А-AllM-{ctx}"), obj_page(&all_m, ctx, false)));
        // gs still warns.
        cases.push(case(format!("А-DnAll-{ctx}"), obj_page(&dn_all, ctx, false)).complaint());
    }
    for ctx in ["fRGB", "pgRGB"] {
        let mut doc = Doc::new();
        let paints: Vec<String> = obj_paints(&mut doc, &all_m, false)
            .into_iter()
            .map(|p| format!("/Half gs {p}"))
            .collect();
        let body = format!("q 0.3 0.6 0.9 rg 0 0 70 30 re f Q\n{}", tiles(&paints));
        cases.push(case(
            format!("А-ca-{ctx}"),
            in_context(doc, ctx, &body, 70, 30),
        ));
    }
    // A spot colourant after `/All`: the registration of `SpotA` — after painting `/All` in an RGB
    // group.
    {
        let mut doc = Doc::new();
        let paints = obj_paints(&mut doc, &all_m, false);
        let form = wrap(&mut doc, "fRGB", &tiles(&paints), 70, 30);
        let spa = doc.cs("SpA");
        let content = format!("/{form} Do\nq {spa} 0.3 scn 0 0 2 2 re f Q");
        cases.push(case("А-плашка-после", doc.finish("", &content, 70, 30)));
    }
    for (ctx, set, suffix) in [
        ("fRGB", Recipe::Gsref, ""),
        ("ficcP", Recipe::Gsref, ""),
        ("fCMYK", Recipe::Pso, "-pso"),
    ] {
        cases.push(
            case(
                format!("А-рампа-{ctx}{suffix}"),
                ramp_page(ctx, |d, i| format!("{} {} scn", d.cs("AllM"), byte_tone(i))),
            )
            .set(set),
        );
    }
    for (ctx, set, suffix) in [("ficcP", Recipe::Gsref, ""), ("fCMYK", Recipe::Pso, "-pso")] {
        cases.push(
            case(
                format!("А-cmyk-{ctx}{suffix}"),
                obj_page(&all_m, ctx, false),
            )
            .set(set),
        );
    }
    // Path T of the `/All` value (measurement `allpath`): tones k/256 tell path T from path K of
    // 1 − t (at i/255 they coincide).
    for ctx in ["fRGB", "fGray", "ficcP"] {
        cases.push(case(
            format!("А-рампа-k256-{ctx}"),
            ramp_page(ctx, |d, k| format!("{} {} scn", d.cs("AllM"), k256(k))),
        ));
    }
    // `/All` under `op true /OPM 1` over a SpotA backdrop in an RGB group.
    {
        let mut doc = Doc::new();
        let paints: Vec<String> = obj_paints(&mut doc, &all_m, false)
            .into_iter()
            .map(|p| format!("/Op gs {p}"))
            .collect();
        let spa = doc.cs("SpA");
        let under = tiles(&[format!("{spa} 0.5 scn"), format!("{spa} 0.5 scn")]);
        let body = format!("{under}{}", tiles(&paints));
        cases.push(case("А-op-fRGB", in_context(doc, "fRGB", &body, 70, 30)));
    }
    cases
}

/// Tone k/256 (measurement `allpath`).
fn k256(k: u32) -> String {
    format!("{}", f64::from(k) / 256.0)
}

/// Three `/All` tiles (tones 0; 0.5; 1) of the space `space` in a mask.
fn mask_tiles(doc: &mut Doc, space: &'static str) -> String {
    let cs = doc.cs(space);
    tiles(&[
        format!("{cs} 0 scn"),
        format!("{cs} 0.5 scn"),
        format!("{cs} 1 scn"),
    ])
}

/// MA: `/All` (`AllM`, `AllKi`, `AllG`) in a `/CS /DeviceGray` mask with `/BC [0]` and `[1]`,
/// without `/CS`; the `AllM` ramp in a mask without `/CS` and with `/CS /DeviceGray`.
fn all_mask() -> Vec<Case> {
    let mut cases = Vec::new();
    for space in ["AllM", "AllKi", "AllG"] {
        for (name, mask) in [
            ("g0", MaskSpec::luminosity(Some("/DeviceGray"), Some("[0]"))),
            ("g1", MaskSpec::luminosity(Some("/DeviceGray"), Some("[1]"))),
            ("нет", MaskSpec::luminosity(None, None)),
        ] {
            let mut doc = Doc::new();
            let body = mask_tiles(&mut doc, space);
            cases.push(case(
                format!("МА-{space}-{name}"),
                mask_page(doc, &mask, &body, width(3), 40),
            ));
        }
    }
    for (name, cs) in [("нет", None), ("g", Some("/DeviceGray"))] {
        let mut doc = Doc::new();
        let paints: Vec<String> = (0..256)
            .map(|i| format!("{} {} scn", doc.cs("AllM"), byte_tone(i)))
            .collect();
        cases.push(case(
            format!("МА-рампа-{name}"),
            mask_page(doc, &MaskSpec::luminosity(cs, None), &grid(&paints), 80, 80),
        ));
    }
    // Path T in a mask: tones k/256, the mask `/CS /DeviceGray`.
    let mut doc = Doc::new();
    let paints: Vec<String> = (0..256)
        .map(|k| format!("{} {} scn", doc.cs("AllM"), k256(k)))
        .collect();
    let mask = MaskSpec::luminosity(Some("/DeviceGray"), None);
    cases.push(case(
        "МА-рампа-k256",
        mask_page(doc, &mask, &grid(&paints), 80, 80),
    ));
    cases
}

/// A in a nested isolated group `/CS /DeviceGray`, `/DeviceRGB`, `/DeviceCMYK` inside a mask `/CS
/// /DeviceGray`. The expectation — by the measurement of step 1.
fn all_nested_mask() -> Vec<Case> {
    let mut cases = Vec::new();
    for space in ["AllM", "AllKi", "AllG"] {
        for (name, cs) in [
            ("Gray", "/DeviceGray"),
            ("RGB", "/DeviceRGB"),
            ("CMYK", "/DeviceCMYK"),
        ] {
            let mut doc = Doc::new();
            let body = mask_tiles(&mut doc, space);
            let group = doc.group(Some(cs), true, false);
            let inner = doc.form(&body, width(3), 40, Some(&group));
            let mask = MaskSpec::luminosity(Some("/DeviceGray"), None);
            let c = case(
                format!("МА-вложенная-{space}-{name}"),
                mask_page(doc, &mask, &format!("/{inner} Do"), width(3), 40),
            );
            cases.push(c);
        }
    }
    cases
}

/// MS: the mask `/CS` ICCBased, CalRGB, CalGray, Lab × the mask `/S` Luminosity, Alpha; a mask
/// `/Group` dictionary with `/S /Foo` and without `/S`; `/ColorSpace` instead of `/CS`. A mask with
/// a CIE `/CS` is built by the 'without `/CS`' path, as gs: we expect a match with gs.
///
fn mask_cie() -> Vec<Case> {
    let body = |_: &mut Doc| tiles(&["0.5 g".to_string(), "0.2 0.4 0.6 rg".to_string()]);
    let mut cases = Vec::new();
    for cs in ["iccS", "CalRGB", "CalGray", "Lab"] {
        for subtype in ["Luminosity", "Alpha"] {
            let mut doc = Doc::new();
            let b = body(&mut doc);
            let mask = MaskSpec {
                subtype,
                ..MaskSpec::luminosity(Some(cs), None)
            };
            cases.push(case(
                format!("МС-{cs}-{subtype}"),
                mask_page(doc, &mask, &b, 70, 30),
            ));
        }
    }
    for (name, group_s, key) in [
        ("Foo", Some("Foo"), "CS"),
        ("без-S", None, "CS"),
        ("ColorSpace", Some("Transparency"), "ColorSpace"),
    ] {
        let mut doc = Doc::new();
        let b = body(&mut doc);
        let mask = MaskSpec {
            group_s,
            key,
            ..MaskSpec::luminosity(Some("iccS"), None)
        };
        cases.push(case(
            format!("МС-iccS-{name}"),
            mask_page(doc, &mask, &b, 70, 30),
        ));
    }
    cases
}

/// Cal in a mask: CalRGB, CalGray — as a fill, as an Indexed base, as a Separation alternate, as a
/// Separation `/All` alternate, as an image — in a `/CS /DeviceGray` mask (`AllCal` 'matched') and
/// outside a mask in an RGB group ('matched').
///
fn cal_mask() -> Vec<Case> {
    let mut cases = Vec::new();
    for kind in ["CalRGB", "CalGray", "IdxCal", "SepCal", "AllCal", "image"] {
        for inside in [true, false] {
            let mut doc = Doc::new();
            let body = match kind {
                "image" => {
                    let space = doc.array("CalRGB");
                    let image = doc.image(&space, 2, 1, &[40, 120, 200, 220, 60, 10]);
                    format!("q 40 0 0 20 5 5 cm /{image} Do Q\n")
                }
                _ => {
                    let values = match kind {
                        "CalRGB" => "0.2 0.5 0.8",
                        "CalGray" => "0.4",
                        "IdxCal" => "1",
                        "SepCal" => "0.7",
                        _ => "0.6",
                    };
                    let space: &'static str = match kind {
                        "CalRGB" => "CalRGB",
                        "CalGray" => "CalGray",
                        "IdxCal" => "IdxCal",
                        "SepCal" => "SepCal",
                        _ => "AllCal",
                    };
                    tiles(&[format!("{} {values} scn", doc.cs(space))])
                }
            };
            let name = format!("Cal-{kind}-{}", if inside { "маска" } else { "fRGB" });
            let pdf = if inside {
                let mask = MaskSpec::luminosity(Some("/DeviceGray"), None);
                mask_page(doc, &mask, &body, 70, 30)
            } else {
                in_context(doc, "fRGB", &body, 70, 30)
            };
            // `AllCal`: `/All` paints the tint without its Cal alternate (R1), as gs.
            let c = case(name, pdf);
            cases.push(if inside && kind != "AllCal" {
                c.expect(Expect::Allowed(CAL_IN_MASK))
            } else {
                c
            });
        }
    }
    cases
}

/// The warnings (code and text) and the plate hash of the own render of `pdf` at 72 ppi.
fn notes_and_hash(pdf: &[u8]) -> (Vec<(&'static str, String)>, String) {
    let doc = open(pdf);
    let page = doc.page(1).expect("page 1").expect("page 1");
    let r = render(&doc, &page, &gs_options(72)).expect("render");
    let warnings = r
        .warnings
        .iter()
        .map(|w| (w.code, w.text.clone()))
        .collect();
    (warnings, plates_hash(&to_gsref(&r.plates)))
}

/// A Lab space: excluded from group spaces by ISO 32000-2 §11.6.6.
const GROUP_LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] >>]";

/// The warnings of `code` whose text starts with `start`.
fn count(warnings: &[(&'static str, String)], code: &str, start: &str) -> usize {
    warnings
        .iter()
        .filter(|(c, t)| *c == code && t.starts_with(start))
        .count()
}

/// A page group whose space §11.6.6 excludes: only the key that gives the space is checked
/// (`/CS`, else `/ColorSpace`), and an excluded one clears both.
///
#[test]
fn page_group_forbidden_effective_key() {
    let page = |group: &str| {
        let mut pdf = Pdf::new(
            "0 0 40 20",
            "/H gs 1 0 0 0 k 2 2 24 14 re f 0 0 1 0 k 14 4 24 14 re f",
        );
        pdf.resources = "/ExtGState << /H << /ca 0.5 >> >>".into();
        pdf.page.push_str(&format!(" /Group {group}"));
        pdf.bytes()
    };
    let note = |w: &[(&'static str, String)]| count(w, "pdf.content", "page group:");
    let (_, none) = notes_and_hash(&page("<< /S /Transparency /I true >>"));
    let (_, gray) = notes_and_hash(&page("<< /S /Transparency /I true /CS /DeviceGray >>"));
    let (_, gray_key) = notes_and_hash(&page(
        "<< /S /Transparency /I true /ColorSpace /DeviceGray >>",
    ));
    assert_ne!(none, gray, "the page group space is honoured");
    assert_eq!(gray_key, gray, "/ColorSpace gives the space without /CS");
    let (w, both) = notes_and_hash(&page(&format!(
        "<< /S /Transparency /I true /CS {GROUP_LAB} /ColorSpace /DeviceGray >>"
    )));
    assert_eq!(note(&w), 1, "an excluded /CS: one note: {w:?}");
    assert_eq!(both, none, "an excluded /CS clears /ColorSpace too");
    let (w, cs) = notes_and_hash(&page(&format!(
        "<< /S /Transparency /I true /CS /DeviceGray /ColorSpace {GROUP_LAB} >>"
    )));
    assert_eq!(
        note(&w),
        0,
        "an excluded /ColorSpace under /CS: no note: {w:?}"
    );
    assert_eq!(cs, gray, "drawn by /CS");
    // The render composes any `/Group` dictionary as the page group (the gs rule of
    // `page_group`), so a group that is not a transparency group is checked too: its excluded
    // `/CS` is ignored with the note, not refused.
    let (_, other) = notes_and_hash(&page("<< /S /Other >>"));
    let (w, other_lab) = notes_and_hash(&page(&format!("<< /S /Other /CS {GROUP_LAB} >>")));
    assert_eq!(note(&w), 1, "not a transparency group: one note: {w:?}");
    assert_eq!(
        other_lab, other,
        "not a transparency group: drawn as without /CS"
    );
}
