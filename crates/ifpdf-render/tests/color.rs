//! A3: colour synthetics against gs (brief S1-15). The plate hashes are in `tests/color.tsv`: one
//! line per case × mode × device × resolution × profile set — name, mode (`normal`, `draft`),
//! device, ppi, set (`gsref`, `foreign`), sha256 of the input, size, the hash of the plate set (as
//! in `tests/synthetic.rs`; for `psdcmyk16` — with free slots, if a colourant is in the shared
//! buffer) or an expectation (`not_ready`).
//!
//! - `hashes` — everywhere, without gs: the own render against the file.
//! - `with_gs` — on macOS: the gs reference (the recipe with the set's `--profiles`, the cache of
//!   the main copy or `PDFE_GSREF_CACHE`) against the file and the own render; the `gsref`
//!   complaint flag — as for the case. Off macOS — skipped; `PDFE_GSREF_SKIP=1` — an explicit skip.
//! - Regenerating the file — only from the gs references: `PDFE_RENDER_REGEN=1 cargo test --release
//!   -p ifpdf-render --test color`. For the 'outside the reference' and 'draft' rows, where gs
//!   draws differently by the brief, the file holds the own hash.
//!
//! Cases: all cases of `research/23` §10 (pages by family; the A3 exceptions — own pages) and own
//! families KP, F, I, P, O, R (brief A3; the counts — `cases::own`).
//!
//! Catches: a colour conversion of the own render ≠ gs (spaces of `research/23` §10, own families);
//! axes: `tiffsep`/`psdcmyk16` — 8- and 16-bit conversion; `normal`/`draft` — the draft colour
//! path; profile sets `gsref`/`foreign` — the profile choice; 72 ppi — colour reads no scale
//! (S1-81-P6).

#[path = "color/cases.rs"]
mod cases;
#[path = "../../ifpdf-color/tests/common/mod.rs"]
mod colorkit;
mod common;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::*;
use common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options, render};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/color.tsv");
const HINT: &str =
    "recompute: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test color";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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

const PPI: u32 = 72;

/// Job: case × mode × device.
struct Job<'a> {
    case: &'a Case,
    draft: bool,
    device: Device,
}

impl Job<'_> {
    fn key(&self) -> String {
        format!(
            "{}\t{}\t{}\t{PPI}\t{}",
            self.case.name,
            if self.draft { "draft" } else { "normal" },
            self.device.name(),
            self.case.set.name()
        )
    }

    fn options(&self) -> Options {
        let mut o = common::gs_options(PPI);
        o.bits = self.device.bits();
        o.draft = self.draft;
        o.profiles = self.case.set.render();
        // Names (a) in the set are only a means (S1-50 Ts5a; the rows where they are the subject
        // have left).
        o.unavailable = common::names_means();
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), PPI);
        r.profiles = Some(self.case.set.recipe());
        r
    }

    /// The row's truth is the gs reference.
    fn by_gs(&self) -> bool {
        if self.draft {
            self.case.draft == Draft::Match
        } else {
            matches!(self.case.expect, Expect::Match | Expect::MatchKind(..))
        }
    }
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        for device in Device::ALL {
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

/// The own render: the `gsref` raster (for `psdcmyk16` — with free slots) or an error.
fn ours(
    pdf: &[u8],
    options: &Options,
    device: Device,
) -> Result<(gsref::Rendered, Vec<&'static str>), Error> {
    ours_spent(pdf, options, device).map(|(r, codes, _)| (r, codes))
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
type Seen = (Hashed, Vec<&'static str>, ifpdf_render::Spent);

fn hashed(
    result: Result<(gsref::Rendered, Vec<&'static str>, ifpdf_render::Spent), Error>,
) -> Result<Seen, Error> {
    result.map(|(r, codes, spent)| {
        let hashed = Hashed {
            hash: plates_hash(&r),
            width: r.width,
            height: r.height,
            names: r.plates.iter().map(|p| p.name.clone()).collect(),
        };
        (hashed, codes, spent)
    })
}

/// [`ours_spent`] reduced to [`Seen`], once per process for an input, options and device
/// (S1-81-P6, pattern 1: `hashes` and `with_gs` take one render).
fn own_seen(pdf: &[u8], options: &Options, device: Device) -> Result<Seen, Error> {
    match device {
        Device::Tiffsep => common::shared::memo(pdf, options, |pdf, options| {
            hashed(ours_spent(pdf, options, Device::Tiffsep))
        }),
        Device::Psd16 => common::shared::memo(pdf, options, |pdf, options| {
            hashed(ours_spent(pdf, options, Device::Psd16))
        }),
    }
}

/// Plate names of the own render, for [`in_order_of`]; none on a refusal.
fn own_names(pdf: &[u8], options: &Options, device: Device) -> Vec<Vec<u8>> {
    own_seen(pdf, options, device)
        .map(|(r, ..)| r.names)
        .unwrap_or_default()
}

/// [`ours`] and the render's work (the kind count of S1-50).
fn ours_spent(
    pdf: &[u8],
    options: &Options,
    device: Device,
) -> Result<(gsref::Rendered, Vec<&'static str>, ifpdf_render::Spent), Error> {
    // A refusal of the model is an error, not a panic.
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .map_err(Error::Pdf)?;
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    render(&doc, &page, options).map(|r| {
        let codes = r.warnings.iter().map(|w| w.code).collect();
        let rendered = match device {
            Device::Tiffsep => to_gsref(&r.plates),
            Device::Psd16 => to_gsref_psd(&r.plates),
        };
        (rendered, codes, r.spent)
    })
}

/// Rows that left 'matched' by the S1-50 kind (brief S1-50, 'Sets with gs references'; the variant
/// by row, [`common::KindRow`]; mode `normal`): the file holds the gs hash; the own differs from
/// it, the kind count > 0, the render with the kind in the set = it.
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "§10-G",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[ColorKind::Cal],
        why: "§10, family G: DeviceGray — K = 1 − g without an intent, ICCBased sGrey — by its own profile (ISO 32000-2 §10.3.2 → §10.4.2.3, §8.6.5.5); gs — the K curve by the intent, sGrey as DeviceGray",
    },
    KindRow {
        case: "§10-G",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[ColorKind::Cal],
        why: "§10, family G: DeviceGray — K = 1 − g without an intent, ICCBased sGrey — by its own profile (ISO 32000-2 §10.3.2 → §10.4.2.3, §8.6.5.5); gs — the K curve by the intent, sGrey as DeviceGray",
    },
    KindRow {
        case: "§10-I",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "§10, Indexed base DeviceGray — K = 1 − g; gs — the K curve (differs at 16 bits)",
    },
    KindRow {
        case: "§10-G18",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "unknown intent → R, tint 0.0625: K = 1 − g; gs — the K curve",
    },
    KindRow {
        case: "§10-G18",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "unknown intent → R, tint 0.0625: K = 1 − g; gs — the K curve",
    },
    KindRow {
        case: "Ф-t4-reversed",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "inverted tint /Range (Table 38): the cs skipped, the cells in the previous DeviceGray as gs (S1-263 P5); K = 1 − g (ISO 32000-2 §10.3.2 → §10.4.2.3); gs — the K curve (differs at 16 bits)",
    },
    KindRow {
        case: "Ф-t3-reversed",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "inverted tint /Range (Table 38): the cs skipped, the cells in the previous DeviceGray as gs (S1-263 P5); K = 1 − g (ISO 32000-2 §10.3.2 → §10.4.2.3); gs — the K curve (differs at 16 bits)",
    },
    KindRow {
        case: "КП-CG-Perceptual",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "Separation ramp with an alternate DeviceGray — K = 1 − g without an intent; gs — the K curve by the intent (the ramp tints differ at R too)",
    },
    KindRow {
        case: "КП-CG-Perceptual",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "Separation ramp with an alternate DeviceGray — K = 1 − g without an intent; gs — the K curve by the intent (the ramp tints differ at R too)",
    },
    KindRow {
        case: "КП-CG-RelativeColorimetric",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "Separation ramp with an alternate DeviceGray — K = 1 − g without an intent; gs — the K curve by the intent (the ramp tints differ at R too)",
    },
    KindRow {
        case: "КП-CG-RelativeColorimetric",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "Separation ramp with an alternate DeviceGray — K = 1 − g without an intent; gs — the K curve by the intent (the ramp tints differ at R too)",
    },
    KindRow {
        case: "КП-CG-Saturation",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "Separation ramp with an alternate DeviceGray — K = 1 − g without an intent; gs — the K curve by the intent (the ramp tints differ at R too)",
    },
    KindRow {
        case: "КП-CG-Saturation",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "Separation ramp with an alternate DeviceGray — K = 1 − g without an intent; gs — the K curve by the intent (the ramp tints differ at R too)",
    },
    KindRow {
        case: "КП-CG-AbsoluteColorimetric",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "Separation ramp with an alternate DeviceGray — K = 1 − g without an intent; gs — the K curve by the intent (the ramp tints differ at R too)",
    },
    KindRow {
        case: "КП-CG-AbsoluteColorimetric",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "Separation ramp with an alternate DeviceGray — K = 1 − g without an intent; gs — the K curve by the intent (the ramp tints differ at R too)",
    },
    KindRow {
        case: "КП-indexed",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "Indexed base DeviceGray — K = 1 − g; gs — the K curve (differs at 16 bits)",
    },
    KindRow {
        case: "И-icc-gray",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "ICCBased with sGrey bytes — by its own profile (ISO 32000-2 §8.6.5.5, §10.3.1); gs — as DeviceGray (the K curve)",
    },
    KindRow {
        case: "И-icc-gray",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "ICCBased with sGrey bytes — by its own profile (ISO 32000-2 §8.6.5.5, §10.3.1); gs — as DeviceGray (the K curve)",
    },
    KindRow {
        case: "И-icc-gray-ramp-RelativeColorimetric",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "ICCBased with sGrey bytes at R — by its own profile; gs — the K curve",
    },
    KindRow {
        case: "И-icc-gray-ramp-RelativeColorimetric",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "ICCBased with sGrey bytes at R — by its own profile; gs — the K curve",
    },
    KindRow {
        case: "И-gray-icc-first",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-icc-first",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-dev-first",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-dev-first",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-alt-first",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-alt-first",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-idx-icc",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-idx-icc",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-icc-abs",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-icc-abs",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "the 'first event' of gray at an intent other than R: by the standard there is no order — DeviceGray K = 1 − g, ICCBased by its own profile; gs — the sGrey link or the curve by the first event",
    },
    KindRow {
        case: "И-gray-cs",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "registration of a spot colourant with an alternate DeviceGray at P: by the standard builds no link, DeviceGray — K = 1 − g; gs — the sGrey → output link",
    },
    KindRow {
        case: "И-gray-cs",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "registration of a spot colourant with an alternate DeviceGray at P: by the standard builds no link, DeviceGray — K = 1 − g; gs — the sGrey → output link",
    },
    KindRow {
        case: "И-gray-cs-after",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "registration of a spot colourant with an alternate DeviceGray at P: by the standard builds no link, DeviceGray — K = 1 − g; gs — the sGrey → output link",
    },
    KindRow {
        case: "И-gray-cs-after",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "registration of a spot colourant with an alternate DeviceGray at P: by the standard builds no link, DeviceGray — K = 1 − g; gs — the sGrey → output link",
    },
    KindRow {
        case: "И-gray-cs-other",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "registration of a spot colourant with an alternate DeviceGray at P: by the standard builds no link, DeviceGray — K = 1 − g; gs — the sGrey → output link",
    },
    KindRow {
        case: "И-gray-cs-other",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "registration of a spot colourant with an alternate DeviceGray at P: by the standard builds no link, DeviceGray — K = 1 − g; gs — the sGrey → output link",
    },
    KindRow {
        case: "И-gray-cs-fill",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "registration of a spot colourant with an alternate DeviceGray at P: by the standard builds no link, DeviceGray — K = 1 − g; gs — the sGrey → output link",
    },
    KindRow {
        case: "И-gray-cs-fill",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "registration of a spot colourant with an alternate DeviceGray at P: by the standard builds no link, DeviceGray — K = 1 − g; gs — the sGrey → output link",
    },
    KindRow {
        case: "О-gray-OP0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "DeviceGray under overprint — K = 1 − g; gs — the K curve (differs at 16 bits)",
    },
    KindRow {
        case: "О-gray-OP1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "DeviceGray under overprint — K = 1 − g; gs — the K curve (differs at 16 bits)",
    },
    KindRow {
        case: "О-cache-intent",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "gray at P — K = 1 − g without an intent; gs — the K curve by the intent",
    },
    KindRow {
        case: "О-cache-intent",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: "gray at P — K = 1 − g without an intent; gs — the K curve by the intent",
    },
    KindRow {
        case: "§10-R",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "§10-R",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[ColorKind::Cal],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "И-calrgb-0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calrgb-0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calgray-0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calgray-0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calrgb-1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calrgb-1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calgray-1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "И-calgray-1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Cal,
        also: &[],
        why: CAL_WHY,
    },
    KindRow {
        case: "О-lab-OP0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "О-lab-OP0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "О-lab-OP1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "О-lab-OP1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "И-icc-pso-saturation",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::BpcIso,
        also: &[],
        why: BPC_ISO_WHY,
    },
    KindRow {
        case: "И-icc-pso-saturation",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::BpcIso,
        also: &[],
        why: BPC_ISO_WHY,
    },
];

/// S1-50 landing 8: PSO → output at Saturation is an ISO 18619 link (ISO 32000-2 §8.6.5.9;
/// PSO black point L* 0.53 by ISO 18619 §4.2.3 against 0 of lcms); gs uses the lcms one.
const BPC_ISO_WHY: &str = "C12: ISO 18619 black point compensation at Saturation";

/// The job's row in [`KIND_ROWS`].
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    (!job.draft)
        .then(|| kind_row(KIND_ROWS, &job.case.name, job.device.name(), PPI))
        .flatten()
}

/// The render with the row's kind in the set: the hash.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    own_seen(&job.case.pdf, &with_kind(&job.options(), row), job.device)
        .map(|(r, ..)| r.hash)
        .map_err(|e| format!("render with the kind: {e}"))
}

/// Checking the variant row against the gs hash `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let (own, _, spent) =
        own_seen(&job.case.pdf, &job.options(), job.device).map_err(|e| format!("рендер: {e}"))?;
    kind_row_check(row, &own.hash.clone(), &spent, &kind_hash(job, row)?, file)
}

/// The own result of the job: a hash or an expectation, the size.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    let options = job.options();
    let result = own_seen(&job.case.pdf, &options, job.device);
    // By the standard with a kind without a gs rule, or "matched" with it (S1-50 C5c): the
    // kind is counted.
    if let (Expect::StandardKind(kind, clause) | Expect::MatchKind(kind, clause), Ok((_, _, spent))) =
        (job.case.expect, &result)
        && !job.draft
        && spent.color_gs_differs[kind.index()] == 0
    {
        return Err(format!(
            "by the standard ({clause}) without a {} count: {:?}",
            kind.name(),
            spent.color_gs_differs
        ));
    }
    // 'Matched' — without the S1-50 kind count, except the 'first event' Ts1 (brief S1-50). The
    // check runs before the hash comparison: its message names the row's expectation, not a hash
    // match (S1-50 C5c analysis, `measurements.md`).
    if let (Expect::Match, Ok((_, _, spent)), None) = (job.case.expect, &result, kind_of(job))
        && !job.draft
        && let Some(e) = kinds_on_match(spent)
    {
        return Err(e);
    }
    let result = result.map(|(r, codes, _)| (r, codes));
    match (job.draft, job.case.expect, result) {
        (false, Expect::Own, Ok((r, codes))) => {
            if codes.contains(&"pdf.gs_limit") {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!(
                    "outside the reference without pdf.gs_limit: {codes:?}"
                ))
            }
        }
        (false, Expect::StandardAs(_), Ok((r, codes))) => {
            if codes.contains(&ifpdf_color::BY_STANDARD) {
                Ok((r.hash.clone(), format!("{}x{}", r.width, r.height)))
            } else {
                Err(format!(
                    "by the standard without pdf.by_standard: {codes:?}"
                ))
            }
        }
        (_, _, Ok((r, _))) => Ok((r.hash.clone(), format!("{}x{}", r.width, r.height))),
        (_, _, Err(e)) => Err(format!("рендер: {e}")),
    }
}

/// gs orders the `psdcmyk16` channels by the page's `/Resources` spot colourants (S1-13, Z3), while
/// the A3 hash is in `tiffsep` order (registration): the reference plates are in the order of the
/// own render's names (its registration order is checked by `tiffsep`); unknown names come after
/// them, unnamed ones at the end, the order within groups is kept.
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

fn read_file() -> BTreeMap<String, (String, String, String)> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, mode, device, ppi, set, sha, size, value] = cols[..] else {
            panic!("line of color.tsv: {line}")
        };
        rows.insert(
            format!("{name}\t{mode}\t{device}\t{ppi}\t{set}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

/// The gs reference is built by one process at a time: a cache miss does not start a gs pool.
static GS: Mutex<()> = Mutex::new(());

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    // At most 4 threads; gs — one process at a time ([`GS`]), Ilya's decision on load
    // of 2026-11-29.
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
    let (jobs, _) = common::shared::sample("color hashes", jobs(&cases), false);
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
        "colour synthetics: {} of {total} wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("colour synthetics: {total} of {total} by the file");
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "regeneration of the file — only with gs on macOS");
        return;
    }
    let cases = all();
    let (jobs, _) = common::shared::sample("color with_gs", jobs(&cases), false);
    let cache = cache();
    let inputs = Temp::new("color-inputs");
    let file = read_file();
    let thresholds = gsref::Thresholds::default();
    let results = parallel(&jobs, |job| -> (String, Option<String>) {
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let own = own_result(job);
        let mut errors = Vec::new();
        // The reference exists for everything gs draws by the recipe (outside the reference —
        // without it).
        let gs = if matches!(job.case.expect, Expect::Own) {
            None
        } else {
            let input = input(&inputs.0, &job.case.name, &job.case.pdf);
            let reference = common::shared::reference(&cache, &input, &job.recipe(), &GS);
            match reference {
                Ok((reference, complaint)) => {
                    let want = job.case.complaint[usize::from(job.device == Device::Psd16)];
                    if complaint != want {
                        errors.push(format!("флаг жалобы gs {complaint}, ждали {want}"));
                    }
                    Some(reference)
                }
                Err(e) => {
                    errors.push(format!("нет эталона gs: {e:?}"));
                    None
                }
            }
        };
        // The reference in the plane order of the own render (`psdcmyk16`) and its hash.
        let gs = gs.map(|reference| {
            let reference = if job.device == Device::Psd16 {
                in_order_of(
                    &reference,
                    &own_names(&job.case.pdf, &job.options(), job.device),
                )
            } else {
                reference
            };
            let hash = plates_hash(&reference);
            (reference, hash)
        });
        if let (false, Expect::StandardAs(clause), Some((_, hash)), Ok((own_hash, _))) =
            (job.draft, job.case.expect, &gs, &own)
        {
            if own_hash == hash {
                errors.push(format!(
                    "по стандарту ({clause}), а свой совпал с gs: строка устарела"
                ));
            }
            match &job.case.twin {
                Some(twin) => {
                    let input = input(&inputs.0, &format!("{}-двойник", job.case.name), twin);
                    let reference = common::shared::reference(&cache, &input, &job.recipe(), &GS);
                    match reference {
                        Ok((reference, _)) => {
                            let reference = if job.device == Device::Psd16 {
                                in_order_of(
                                    &reference,
                                    &own_names(&job.case.pdf, &job.options(), job.device),
                                )
                            } else {
                                reference
                            };
                            let twin_hash = plates_hash(&reference);
                            if *own_hash != twin_hash {
                                // The own hash of the twin: where the discrepancy is — in the gs
                                // reading or in the own one by the standard.
                                let own_twin = ours(twin, &job.options(), job.device)
                                    .map(|(r, _)| plates_hash(&r));
                                errors.push(format!(
                                    "by the standard ({clause}): the own {own_hash} ≠ gs of the twin {twin_hash} (the own of the twin {own_twin:?})"
                                ));
                            }
                        }
                        Err(e) => errors.push(format!("нет эталона gs двойника: {e:?}")),
                    }
                }
                None => errors.push(format!("по стандарту ({clause}) без двойника")),
            }
        }
        // By the standard with a kind without a gs rule (S1-50 C5c): own ≠ gs.
        if let (false, Expect::StandardKind(kind, clause), Some((_, hash)), Ok((own_hash, _))) =
            (job.draft, job.case.expect, &gs, &own)
            && own_hash == hash
        {
            errors.push(format!(
                "by the standard ({clause}, kind {}), but own equals gs: the row is stale",
                kind.name()
            ));
        }
        // A variant row (brief S1-50): the render with the kind in the set is compared with gs, and
        // the own must differ.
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
        let line_value = if job.by_gs() {
            match &gs {
                Some((reference, hash)) => {
                    let hash = hash.clone();
                    let size = format!("{}x{}", reference.width, reference.height);
                    match &compared {
                        Ok((own_hash, _)) if *own_hash == hash => {}
                        Ok(_) => {
                            let ours = ours(&job.case.pdf, &options, job.device).ok();
                            let diff = ours.map_or(String::new(), |(side, _)| {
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
                                format!(
                                    "{:?}; planes {} / {}; {}",
                                    results.verdict(),
                                    side.plates.len(),
                                    reference.plates.len(),
                                    units.join(", ")
                                )
                            });
                            errors.push(format!("own ≠ gs: {diff}"));
                        }
                        Err(e) => errors.push(e.clone()),
                    }
                    Some((hash, size))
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
            "# Синтетика цвета S1-15 (бриф A3): имя\tрежим\tустройство\tppi\tнабор\tsha256 \
             входа\tразмер\tхеш пластин или ожидание. Пересчёт — только из эталонов gs.\n",
        );
        for (line, _) in &results {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("color.tsv regenerated");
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
        "colour synthetics with gs{kept}: {} of {total} wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("colour synthetics with gs: {total} of {total}");
}

/// S7, ISO 32000-1 §8.6.6.3 and Annex C: the Indexed index goes to the nearest integer of the
/// number as written, not of the float of the gs parse: 2.4999999 in float is exactly 2.5 (gs and
/// float rounding give 3), by the standard it is 2, with `pdf.by_standard`. A colour that came back
/// after `Q` also takes the exact number (by `set_by`).
#[test]
fn indexed_index_from_lexeme() {
    let run = |cell: &str| {
        let pdf = pdf10("0 0 2 2", &format!("q {cell} 0 0 1 1 re f Q"), "");
        let case = case("index", pdf.clone());
        let job = Job {
            case: &case,
            draft: false,
            device: Device::Psd16,
        };
        let (rendered, codes) = ours(&pdf, &job.options(), Device::Psd16).expect("render");
        (plates_hash(&rendered), codes)
    };
    let (two, _) = run("/IC cs 2 sc");
    let (three, _) = run("/IC cs 3 sc");
    assert_ne!(two, three);
    for cell in ["/IC cs 2.4999999 sc", "/IC cs 2.4999999 sc q /IC cs 1 sc Q"] {
        let (got, codes) = run(cell);
        assert_eq!(got, two, "{cell}");
        assert!(
            codes.contains(&ifpdf_color::BY_STANDARD),
            "{cell}: {codes:?}"
        );
    }
    let (half, codes) = run("/IC cs 2.5 sc");
    assert_eq!(half, three);
    assert!(!codes.contains(&ifpdf_color::BY_STANDARD), "{codes:?}");
}

/// The case count by family (brief A3: §10 — all; own — at least 100).
#[test]
fn families_are_complete() {
    let cases = all();
    let count = |prefix: &str| cases.iter().filter(|c| c.name.starts_with(prefix)).count();
    // §10: 146 cases of the table (without P02, N05, P01) and P02 — on pages.
    let in_pages: usize = section10()
        .iter()
        .map(|(_, ids, _)| ids.len())
        .sum::<usize>();
    // N05 and P01 left the set with gs references (S1-50 Ts5a).
    assert_eq!(
        in_pages,
        colorkit::table::CASES.len() + 1 - cases::NAMES_A.len()
    );
    for (family, least) in [
        ("КП-", 8),
        ("Ф-", 30),
        ("И-", 20),
        // P-none-prefix moved to `color_standard.rs` (S1-50 Ts5a, K3).
        ("П-", 19),
        ("О-", 25),
        ("Р-", 8),
    ] {
        assert!(count(family) >= least, "{family}: {}", count(family));
    }
    let own: usize = ["КП-", "Ф-", "И-", "П-", "О-", "Р-"]
        .iter()
        .map(|f| count(f))
        .sum();
    assert!(own >= 100, "own {own}");
    let mut names: Vec<&str> = cases.iter().map(|c| c.name.as_str()).collect();
    names.sort_unstable();
    let total = names.len();
    names.dedup();
    assert_eq!(names.len(), total, "case names repeat");
}

/// R14 limits on the synthetics: the greatest colour count and spot colourant plane count among the
/// 'matched' cases at 600 ppi (16 bit, the case's set) — a table in stderr. The margin (the
/// coordinator's answer in `review.md` of S1-15): `function_ops` — at least 1000×; `decoded` and
/// `cache` — at least 16× (one CMYK profile and its link set them); `links` and `spots` — only in
/// the table. `#[ignore]`, release: `cargo test --release -p ifpdf-render --test color -- --ignored
/// color_spent_at_600 --nocapture`.
#[test]
#[ignore]
fn color_spent_at_600() {
    let limits = ifpdf_render::ColorLimits::default();
    let mut max: [(u64, String); 5] = Default::default();
    for case in all() {
        if case.expect != Expect::Match {
            continue;
        }
        let mut options = common::gs_options(600);
        options.bits = Bits::Sixteen;
        options.profiles = case.set.render();
        options.unavailable = common::names_means();
        let doc = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(case.pdf.clone()),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let r = render(&doc, &page, &options).unwrap();
        let spent = &r.spent.color;
        let spots =
            (r.plates.planes.len() as u64).saturating_sub(4) + r.plates.shared.is_some() as u64;
        let values = [
            spent.function_ops,
            spent.links as u64,
            spent.decoded,
            spent.memory,
            spots,
        ];
        for (slot, v) in max.iter_mut().zip(values) {
            if v > slot.0 {
                *slot = (v, case.name.clone());
            }
        }
    }
    // The smallest margin: `None` — only in the table.
    let rows = [
        ("function_ops", limits.function_ops, Some(1000)),
        ("links", limits.links as u64, None),
        ("decoded", limits.decoded as u64, Some(16)),
        ("cache", limits.cache as u64, Some(16)),
        ("spots", limits.spots as u64, None),
    ];
    eprintln!("colour synthetics: count\tmaximum\tlimit\tmargin\twhere");
    let mut short = Vec::new();
    for ((what, limit, least), (value, at)) in rows.iter().zip(&max) {
        let margin = limit / (*value).max(1);
        eprintln!("colour synthetics: {what}\t{value}\t{limit}\t{margin}×\t{at}");
        if let Some(least) = least
            && margin < *least
        {
            short.push(format!("{what} {margin}× < {least}× ({at})"));
        }
    }
    assert!(
        short.is_empty(),
        "the margin is below the threshold: {}",
        short.join(", ")
    );
}

/// A6 (brief S1-15): replacements of a byte of the A3 synthetics, like A6 of S1-14 — the file body
/// (content, resources, functions, profiles) before the xref table; the file length is the same.
/// The render of both modes without a panic: the outcome is `Ok` or `Err`.
///
/// Replacements per case (S1-81-P7, decision 3): 1 in a debug build — the count of every test
/// run (`full.sh` and CI test in debug), 6 in release — run only by hand, `cargo test --release
/// -p ifpdf-render --test color -- --exact byte_replacements`. The relations (no panic; both
/// outcomes seen) do not depend on the count; the mode still alternates by case.
#[test]
fn byte_replacements() {
    const REPLACEMENTS: [u8; 8] = [0x00, b'(', b'[', b'<', b'9', b'/', b'{', b'}'];
    const PER_CASE: usize = if cfg!(debug_assertions) { 1 } else { 6 };
    let mut rng = Lcg(0x5115_a6b1);
    let cases = all();
    let (mut ok, mut failed) = (0, 0);
    for (k, case) in cases.iter().enumerate() {
        let body = case
            .pdf
            .windows(5)
            .rposition(|w| w == b"xref\n")
            .unwrap_or(case.pdf.len());
        for j in 0..PER_CASE {
            let mut pdf = case.pdf.clone();
            let at = 15 + rng.below((body - 15) as u64) as usize;
            pdf[at] = REPLACEMENTS[rng.below(REPLACEMENTS.len() as u64) as usize];
            let mut options = common::gs_options(PPI);
            options.draft = (k + j) % 2 == 1;
            match ours(&pdf, &options, Device::Tiffsep) {
                Ok(_) => ok += 1,
                Err(_) => failed += 1,
            }
        }
    }
    eprintln!("byte replacements of A3: Ok {ok}, refusals {failed}");
    assert!(ok > 0 && failed > 0);
}

/// `Profiles::bytes` (brief S1-21, R5 item 3): the preview converts the composite with the same
/// bytes as the render — those given to the set or the built-in ones (`cmyk` and `output` — one
/// file).
#[test]
fn profile_bytes() {
    let foreign = Set::Foreign.render();
    let b = foreign.bytes();
    assert_eq!(
        (b.gray, b.rgb, b.cmyk, b.output),
        (GREY, SRGB, CGATS, ISOCOATED)
    );
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    assert_eq!(
        (b.gray, b.rgb, b.cmyk, b.output),
        (GREY, SRGB, ISOCOATED, ISOCOATED)
    );
}
