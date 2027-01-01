//! A3: gs synthetics of images. The plate hashes are in `tests/images.tsv`: a row per case × mode ×
//! device × resolution — the name, the mode (`normal`, `draft`), the device, ppi, the sha256 of the
//! input, the size, the hash of the plate set (as in `tests/synthetic.rs`; for `psdcmyk16` — with
//! the free slots of the shared buffer, as in `tests/color.rs`) or the expectation (`not_ready`).
//!
//!
//!
//!
//!
//! - `hashes` — everywhere, without gs: the own render against the file.
//! - `with_gs` — on macOS: the gs reference (the recipe with the profiles `gsref.txt`, the cache
//!   `PDFE_GSREF_CACHE` or `target/tmp/gsref-images`, one gs at a time) against the file and the
//!   own render. Off macOS — skipped; `PDFE_GSREF_SKIP=1` — an explicit skip.
//! - Regeneration of the file — only from the gs references: `PDFE_RENDER_REGEN=1 cargo test
//!   --release -p ifpdf-render --test images`.
//!
//! A case `Expect::StandardAs` is drawn by the standard where gs contradicts it: the file row is
//! the hash of the gs reference of the twin (equal to the own), and `with_gs` additionally requires
//! that the gs reference of the page itself differ from the own.
//!
//!
//! Catches: an image raster of the own render ≠ gs (decode, masks, `/Matte`, colour key,
//! interpolation); axes: 72/150/300/600 ppi — image resampling and interpolation read the scale;
//! `psdcmyk16` — 16-bit samples of the image colour path.

#[path = "images/cases.rs"]
mod cases;
mod common;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use cases::{Case, Expect};
use common::*;
use ifpdf_render::{Bits, ColorKind, Error, Options, Rendered};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/images.tsv");
const HINT: &str =
    "recompute: PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-render --test images";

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

/// A work: case × mode × device × resolution.
struct Job<'a> {
    case: &'a Case,
    draft: bool,
    device: Device,
    ppi: u32,
}

impl Job<'_> {
    fn key(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}",
            self.case.name,
            if self.draft { "draft" } else { "normal" },
            self.device.name(),
            self.ppi
        )
    }

    /// Whether the row is in [`TOP_ROWS`].
    fn by_gs_mode(&self) -> bool {
        TOP_ROWS.contains(&(self.case.name.as_str(), self.ppi))
    }

    /// The options of the job; the rules of gs for the page's clip in a row of [`TOP_ROWS`].
    fn options(&self) -> Options {
        let mut o = self.standard_options();
        o.gs_mode = self.by_gs_mode();
        o
    }

    fn standard_options(&self) -> Options {
        let mut o = common::gs_options(self.ppi);
        o.bits = self.device.bits();
        o.draft = self.draft;
        o
    }

    fn recipe(&self) -> gsref::Recipe {
        let mut r = gsref::Recipe::new(self.device.gsref(), self.ppi);
        r.profiles = Some(Set::Gsref.recipe());
        r
    }

    /// The expectation of the row: that of the case, or [`CENTRES_ROWS`].
    fn expect(&self) -> Expect {
        let key = (self.case.name.as_str(), self.device.name(), self.ppi);
        if CENTRES_ROWS.contains(&key) {
            Expect::StandardRec("image_centres")
        } else {
            self.case.expect
        }
    }

    /// The row's truth is the gs reference: 'matched', the G kinds in both modes.
    fn by_gs(&self) -> bool {
        match self.expect() {
            Expect::Match | Expect::StandardAs(_) | Expect::Repair => true,
            Expect::NotReady(_) | Expect::LeftOut | Expect::StandardRec(_) => false,
        }
    }
}

fn jobs(cases: &[Case]) -> Vec<Job<'_>> {
    let mut jobs = Vec::new();
    for case in cases {
        for device in Device::ALL {
            for &ppi in &case.ppis {
                jobs.push(Job {
                    case,
                    draft: false,
                    device,
                    ppi,
                });
                if case.expect == Expect::Repair {
                    jobs.push(Job {
                        case,
                        draft: true,
                        device,
                        ppi,
                    });
                }
            }
        }
    }
    jobs
}

/// The own render: the `render` result and the `gsref` raster (for `psdcmyk16` — with free slots),
/// with the parameters `options` (a variant row — with the kind in the set).
fn ours_with(
    job: &Job<'_>,
    smooth: bool,
    mut options: Options,
) -> Result<(gsref::Rendered, Rendered), Error> {
    options.smooth_mask = smooth;
    rendered(&job.case.pdf, &options).map(|r| {
        let rendered = match job.device {
            Device::Tiffsep => to_gsref(&r.plates),
            Device::Psd16 => to_gsref_psd(&r.plates),
        };
        (rendered, r)
    })
}

/// Page 1 of `pdf` rendered with `options`.
fn rendered(pdf: &[u8], options: &Options) -> Result<Rendered, Error> {
    // An open error is the job's outcome; an opened document is opened again through
    // `common::open`, so the kept check of `common::render` reaches it.
    ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(pdf.to_vec()),
        &ifpdf_model::Limits::default(),
    )
    .map_err(Error::Pdf)?;
    let doc = common::open(pdf);
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    render(&doc, &page, options)
}

/// The own render of a job as the checks take it: plate hash, size, plate names, warning
/// codes and counts. `hashes` and `with_gs` share one render per input and options
/// ([`common::shared::memo`]); a difference renders again for its dump.
#[derive(Clone)]
struct Seen {
    hash: String,
    width: u32,
    height: u32,
    names: Vec<Vec<u8>>,
    codes: Vec<&'static str>,
    spent: ifpdf_render::Spent,
    /// The records of objects left out.
    left_out: usize,
    /// The records of `GS_MODE_RECORDS` that the render gave ([`Expect::StandardRec`]).
    records: Vec<&'static str>,
}

impl Seen {
    fn of(g: &gsref::Rendered, r: &Rendered) -> Seen {
        Seen {
            hash: plates_hash(g),
            width: g.width,
            height: g.height,
            names: g.plates.iter().map(|p| p.name.clone()).collect(),
            codes: r.warnings.iter().map(|w| w.code).collect(),
            spent: r.spent,
            left_out: r.omitted.list.len(),
            records: (ifpdf_render::GS_MODE_RECORDS.iter())
                .map(|record| record.text)
                .filter(|text| r.warnings.iter().any(|w| w.text == *text))
                .collect(),
        }
    }
}

fn seen_tiffsep(pdf: &[u8], options: &Options) -> Result<Seen, Error> {
    rendered(pdf, options).map(|r| Seen::of(&to_gsref(&r.plates), &r))
}

fn seen_psd(pdf: &[u8], options: &Options) -> Result<Seen, Error> {
    rendered(pdf, options).map(|r| Seen::of(&to_gsref_psd(&r.plates), &r))
}

/// [`Seen`] of the job with `options` and the smooth mask flag `smooth`.
fn seen(job: &Job<'_>, smooth: bool, mut options: Options) -> Result<Seen, Error> {
    options.smooth_mask = smooth;
    let own = match job.device {
        Device::Tiffsep => seen_tiffsep,
        Device::Psd16 => seen_psd,
    };
    common::shared::memo(&job.case.pdf, &options, own)
}

/// The rows whose page is k + ½ pixels high (3 pt at 300 ppi, 30 pt at 150). By the standard the
/// row that the page covers by half at its top is painted (ISO 32000-2 10.7.4), in gs it stays
/// white: the row is 'matched' in the gs mode, and by default gives another picture, counted
/// ([`top_row`]).
const TOP_ROWS: [(&str, u32); 2] = [("§9-I6", 300), ("§9-I7d6", 150)];

/// A row of [`TOP_ROWS`] by default: not the picture of the gs mode, and counted.
fn top_row(job: &Job<'_>) -> Result<(), String> {
    let render = |options| seen(job, false, options).map_err(|e| format!("render: {e}"));
    let (mine, gs) = (render(job.standard_options())?, render(job.options())?);
    if mine.hash == gs.hash {
        return Err("by the standard = the gs mode, but the row is in TOP_ROWS".into());
    }
    if mine.spent.fill_gs_differs == 0 || gs.spent.fill_gs_differs != 0 {
        return Err("the row at the page's top is not counted, or is in the gs mode".into());
    }
    Ok(())
}

/// Rows (case, device, ppi) that left 'matched' by the pixel centres ([`Expect::StandardRec`],
/// `image_centres`): an outer edge of the image on a centre, held by the upper edge along the row
/// in gs, or a side of one sample that gs fits or moves.
const CENTRES_ROWS: &[(&str, &str, u32)] = &[
    ("§9-A2", "tiffsep", 72),
    ("§9-A2", "psdcmyk16", 72),
    ("§9-A3", "tiffsep", 72),
    ("§9-A3", "psdcmyk16", 72),
    ("§9-A4", "tiffsep", 72),
    ("§9-A4", "psdcmyk16", 72),
    ("§9-A10", "tiffsep", 72),
    ("§9-A10", "psdcmyk16", 72),
    ("§9-A13", "tiffsep", 72),
    ("§9-A13", "psdcmyk16", 72),
    ("§9-A19", "tiffsep", 72),
    ("§9-A19", "psdcmyk16", 72),
    ("§9-A21", "tiffsep", 72),
    ("§9-A21", "psdcmyk16", 72),
    ("§9-B1", "tiffsep", 72),
    ("§9-B1", "psdcmyk16", 72),
    ("§9-B3", "tiffsep", 72),
    ("§9-B3", "tiffsep", 300),
    ("§9-B3", "tiffsep", 600),
    ("§9-B3", "psdcmyk16", 72),
    ("§9-B3", "psdcmyk16", 300),
    ("§9-B3", "psdcmyk16", 600),
    ("§9-B4", "tiffsep", 72),
    ("§9-B4", "tiffsep", 150),
    ("§9-B4", "psdcmyk16", 72),
    ("§9-B4", "psdcmyk16", 150),
    ("§9-B5", "tiffsep", 72),
    ("§9-B5", "tiffsep", 150),
    ("§9-B5", "psdcmyk16", 72),
    ("§9-B5", "psdcmyk16", 150),
    ("§9-B7", "tiffsep", 72),
    ("§9-B7", "tiffsep", 300),
    ("§9-B7", "psdcmyk16", 72),
    ("§9-B7", "psdcmyk16", 300),
    ("§9-B9", "tiffsep", 150),
    ("§9-B9", "tiffsep", 300),
    ("§9-B9", "psdcmyk16", 150),
    ("§9-B9", "psdcmyk16", 300),
    ("§9-B10", "tiffsep", 150),
    ("§9-B10", "tiffsep", 300),
    ("§9-B10", "psdcmyk16", 150),
    ("§9-B10", "psdcmyk16", 300),
    ("§9-B12", "tiffsep", 72),
    ("§9-B12", "tiffsep", 300),
    ("§9-B12", "psdcmyk16", 72),
    ("§9-B12", "psdcmyk16", 300),
    ("§9-B13", "tiffsep", 72),
    ("§9-B13", "tiffsep", 150),
    ("§9-B13", "tiffsep", 300),
    ("§9-B13", "tiffsep", 600),
    ("§9-B13", "psdcmyk16", 72),
    ("§9-B13", "psdcmyk16", 150),
    ("§9-B13", "psdcmyk16", 300),
    ("§9-B13", "psdcmyk16", 600),
    ("§9-B14", "tiffsep", 72),
    ("§9-B14", "tiffsep", 150),
    ("§9-B14", "psdcmyk16", 72),
    ("§9-B14", "psdcmyk16", 150),
    ("§9-M12", "tiffsep", 72),
    ("§9-M12", "psdcmyk16", 72),
    ("§9-M23", "tiffsep", 300),
    ("§9-M23", "psdcmyk16", 300),
    ("Г000", "tiffsep", 72),
    ("Г000", "psdcmyk16", 72),
    ("Г035", "tiffsep", 150),
    ("Г035", "psdcmyk16", 150),
    ("Г063", "tiffsep", 72),
    ("Г063", "psdcmyk16", 72),
    ("Г064", "tiffsep", 300),
    ("Г064", "psdcmyk16", 300),
    ("Г066", "tiffsep", 600),
    ("Г066", "psdcmyk16", 600),
    ("Г071", "tiffsep", 600),
    ("Г071", "psdcmyk16", 600),
    ("Г077", "tiffsep", 300),
    ("Г077", "psdcmyk16", 300),
    ("Г082", "tiffsep", 300),
    ("Г082", "psdcmyk16", 300),
    ("Г096", "tiffsep", 300),
    ("Г096", "psdcmyk16", 300),
    ("Г097", "tiffsep", 300),
    ("Г097", "psdcmyk16", 300),
    ("Г102", "tiffsep", 600),
    ("Г102", "psdcmyk16", 600),
    ("Г177", "tiffsep", 72),
    ("Г177", "psdcmyk16", 72),
    ("Г189", "tiffsep", 150),
    ("Г189", "psdcmyk16", 150),
    ("Г230", "tiffsep", 150),
    ("Г230", "psdcmyk16", 150),
    ("Г258", "tiffsep", 150),
    ("Г258", "psdcmyk16", 150),
    ("Г265", "tiffsep", 72),
    ("Г265", "psdcmyk16", 72),
    ("Г273", "tiffsep", 150),
    ("Г273", "psdcmyk16", 150),
    ("Г280", "tiffsep", 72),
    ("Г280", "psdcmyk16", 72),
    ("Г303", "tiffsep", 72),
    ("Г303", "psdcmyk16", 72),
    ("Г314", "tiffsep", 72),
    ("Г314", "psdcmyk16", 72),
    ("Г345", "tiffsep", 600),
    ("Г345", "psdcmyk16", 600),
    ("Г356", "tiffsep", 600),
    ("Г356", "psdcmyk16", 600),
    ("Г357", "tiffsep", 300),
    ("Г357", "psdcmyk16", 300),
    ("Г444", "tiffsep", 72),
    ("Г444", "psdcmyk16", 72),
    ("Г445", "tiffsep", 150),
    ("Г445", "psdcmyk16", 150),
    ("Г473", "tiffsep", 600),
    ("Г473", "psdcmyk16", 600),
    ("Г483", "tiffsep", 300),
    ("Г483", "psdcmyk16", 300),
    ("Г548", "tiffsep", 150),
    ("Г548", "psdcmyk16", 150),
    ("Г549", "tiffsep", 150),
    ("Г549", "psdcmyk16", 150),
    ("Г591", "tiffsep", 72),
    ("Г591", "psdcmyk16", 72),
    ("Г592", "tiffsep", 72),
    ("Г592", "psdcmyk16", 72),
];

//
//
//
//
const KIND_ROWS: &[KindRow] = &[
    KindRow {
        case: "Д-jpx01-gray8_97_0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx01-gray8_97_0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx03-gray8_97_2",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx03-gray8_97_2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx05-gray8_tp_tnsot",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx05-gray8_tp_tnsot",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx19-gray_alpha_cdef",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx19-gray_alpha_cdef",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx20-alpha_first_cdef",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx20-alpha_first_cdef",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx-colr17-decode",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx-colr17-decode",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx23-gray8_raw",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx07-gray12",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx07-gray12",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx09-gray4",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "Д-jpx09-gray4",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY_JPX17,
    },
    KindRow {
        case: "§9-A20",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-A22",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-A26",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-A27",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-A7",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-E6",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-E9",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I1",
        device: "tiffsep",
        ppi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I1",
        device: "tiffsep",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I10",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I11",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I12",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I12",
        device: "tiffsep",
        ppi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I12",
        device: "tiffsep",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I13",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I13",
        device: "tiffsep",
        ppi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I13",
        device: "tiffsep",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I14",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I15",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I16",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I17",
        device: "psdcmyk16",
        ppi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I17",
        device: "psdcmyk16",
        ppi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I17",
        device: "psdcmyk16",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I18",
        device: "psdcmyk16",
        ppi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I18",
        device: "psdcmyk16",
        ppi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I18",
        device: "psdcmyk16",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I19",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I19",
        device: "tiffsep",
        ppi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I19",
        device: "tiffsep",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I2",
        device: "psdcmyk16",
        ppi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I2",
        device: "psdcmyk16",
        ppi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I2",
        device: "psdcmyk16",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I2",
        device: "tiffsep",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "§9-I22",
        device: "psdcmyk16",
        ppi: 72,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I22",
        device: "psdcmyk16",
        ppi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I22",
        device: "psdcmyk16",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I3",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I9",
        device: "psdcmyk16",
        ppi: 150,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I9",
        device: "psdcmyk16",
        ppi: 300,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-I9",
        device: "psdcmyk16",
        ppi: 600,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-K27",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-K28",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-K29",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-K31",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-M13",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-M14",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-M15",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-M16",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R11",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R12",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R3",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R4",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R5",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R6",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-R8",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "§9-V26",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г007",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г020",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г042",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г054",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г060",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г065",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г068",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г069",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г076",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г087",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г088",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г091",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г111",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г112",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г116",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г124",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г125",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г155",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г167",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г171",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г175",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г178",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г193",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г198",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г200",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г205",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г209",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г214",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г227",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г237",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г241",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г245",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г247",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г249",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г252",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г264",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г266",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г274",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г283",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г285",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г296",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г300",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г316",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г322",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г326",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г331",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г332",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г353",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г361",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г363",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г372",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г377",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г378",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г379",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г386",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г387",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г390",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г391",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г401",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г411",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г413",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г414",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г416",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г417",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г426",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г433",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г438",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г440",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г455",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г480",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г502",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г505",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г507",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г516",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г525",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г527",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г559",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г560",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г565",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г568",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г569",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г571",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г576",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г580",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г596",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г601",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г613",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г615",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г617",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г619",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г622",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г624",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г627",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г628",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Г632",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct-серый-decode",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct-серый0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct-серый1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct_gray_arith",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct_gray_progressive",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-dct_gray_restart",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx-gray12-cs-std",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx-gray12-cs-std",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Д-jpx00-gray8_53",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx02-gray8_97_1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx04-gray8_tiles",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx06-gray8_raw",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx08-gray16_97",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-jpx08-gray16_97",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Д-lzw-0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-lzw-1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-lzw-сброс",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-png-серое16-0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-png-серое16-0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Д-png-серое16-4",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-png-серое16-4",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Д-png-серое8-0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-png-серое8-4",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Д-tiff2-серое8",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode01",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode09",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode13",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode17",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode18",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode26",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode29",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode31",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode35",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode36",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-decode38",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-indexed09",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-рампа16-aG",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-рампа16-aG",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "З-рампа16-bG",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-рампа16-cG",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-рампа16-cG",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "З-рампа8-серое",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья3",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья4",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-ничья5",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-пространство1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И-пространство1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "И-пространство4",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И00",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И01",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И10",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И10",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "И14",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И24",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И29",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И29",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "И30",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "И30",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "М-ключ0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-ключ2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-ключ4",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-ключ6",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-оп30",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "М-оп31",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-dn0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-dn0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-dn1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-dn1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-dn2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-dn2",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-dn3",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-ix0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-ix0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-ix1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-ix1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-ix2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-ix2",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-ix3",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-sep0",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-sep0",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-sep1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-sep1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-sep2",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "Р-sep2",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY8,
    },
    KindRow {
        case: "Р-sep3",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::Gray,
        also: &[],
        why: WHY16,
    },
    KindRow {
        case: "З-цвет1",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет1",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет4",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет4",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет7",
        device: "tiffsep",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
    KindRow {
        case: "З-цвет7",
        device: "psdcmyk16",
        ppi: 0,
        kind: ColorKind::LabWhite,
        also: &[],
        why: LAB_WHITE_WHY,
    },
];

/// Reason for the `tiffsep` rows (kind Ts1).
const WHY8: &str = "DeviceGray of images (samples, Indexed base, alternate) — K = 1 − g (ISO 32000-2 §10.3.2 → §10.4.2.3); gs — the K curve: at 8 bits they differ on the samples of 16 bits, on interpolation and at an intent other than Relative";
/// Reason for the JPX `colr` 17 rows (kind Ts1).
const WHY_JPX17: &str = "JPX colr 17 drawn in its space (ISO 32000-2 §7.4.9), an ICCBased of sGrey-v4.icc by its profile; gs draws 8 bits by another curve (up to 19 levels on png16m) and no other precision (K11), and the twin over the gray profile's bytes as DeviceGray, the K curve";
/// Reason for the `psdcmyk16` rows (kind Ts1).
const WHY16: &str = "DeviceGray of images (samples, Indexed base, alternate) — K = 1 − g (ISO 32000-2 §10.3.2 → §10.4.2.3); gs — the K curve, at 16 bits it differs from the light edge and at an intent other than Relative";

/// 'Matched' rows with an exact Ts1 sub-count: an 8-bit DeviceGray image — an event by the table
/// of 2^bpc tones, and the visible samples by the gs curve and by K = 1 − g are equal.
///
const GRAY_SAME: &[SameRow] = &[
    SameRow {
        case: "Г051",
        device: "psdcmyk16",
        ppi: 72,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г108",
        device: "psdcmyk16",
        ppi: 600,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г128",
        device: "psdcmyk16",
        ppi: 300,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г132",
        device: "psdcmyk16",
        ppi: 72,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г250",
        device: "psdcmyk16",
        ppi: 72,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г275",
        device: "psdcmyk16",
        ppi: 300,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г376",
        device: "psdcmyk16",
        ppi: 72,
        why: TABLE_SAME,
    },
    SameRow {
        case: "Г599",
        device: "psdcmyk16",
        ppi: 300,
        why: TABLE_SAME,
    },
];

/// Reason for the rows of [`GRAY_SAME`].
const TABLE_SAME: &str = "a DeviceGray image of 8 bits under /Mask: the count Ts1 is by the table of \
     2^bpc tones, and the visible samples are equal by the gs curve and by K = 1 − g";

/// The work row in [`GRAY_SAME`].
fn same_of(job: &Job<'_>) -> Option<&'static SameRow> {
    job.by_gs()
        .then(|| same_row(GRAY_SAME, &job.case.name, job.device.name(), job.ppi))
        .flatten()
}

/// The work row in [`KIND_ROWS`].
fn kind_of(job: &Job<'_>) -> Option<&'static KindRow> {
    job.by_gs()
        .then(|| kind_row(KIND_ROWS, &job.case.name, job.device.name(), job.ppi))
        .flatten()
}

/// The render with the row's kind in the set: the hash.
fn kind_hash(job: &Job<'_>, row: &KindRow) -> Result<String, String> {
    seen(job, false, with_kind(&job.options(), row))
        .map(|s| s.hash)
        .map_err(|e| format!("render with the kind: {e}"))
}

/// Check of the variant row against the gs hash of `file`.
fn kind_result(job: &Job<'_>, row: &KindRow, file: &str) -> Result<(), String> {
    let own = seen(job, false, job.options()).map_err(|e| format!("рендер: {e}"))?;
    kind_row_check(row, &own.hash, &own.spent, &kind_hash(job, row)?, file)
}

/// The text of the record of [`Expect::StandardRec`]; empty for the others.
fn record_of(expect: Expect) -> &'static str {
    let Expect::StandardRec(code) = expect else {
        return "";
    };
    (ifpdf_render::GS_MODE_RECORDS.iter())
        .find(|record| record.code == code)
        .unwrap_or_else(|| panic!("no record {code}"))
        .text
}

/// The own work outcome: the hash or the expectation, the size.
fn own_result(job: &Job<'_>) -> Result<(String, String), String> {
    if job.by_gs_mode() {
        top_row(job)?;
    }
    let label = match (job.draft, job.case.expect) {
        (false, Expect::NotReady(label)) => Some(label),
        _ => None,
    };
    match (label, seen(job, false, job.options())) {
        (Some(label), Err(Error::NotReady(missing))) if missing.iter().any(|m| m.task == label) => {
            Ok(("not_ready".into(), "-".into()))
        }
        (Some(label), Err(e)) => Err(format!("ждали NotReady «{label}», вышло {e}")),
        (Some(label), Ok(_)) => Err(format!("ждали NotReady «{label}», вышло Ok")),
        (None, Ok(r))
            if matches!(job.expect(), Expect::StandardRec(_))
                && !r.records.contains(&record_of(job.expect())) =>
        {
            Err(format!("by the standard without the record: {:?}", r.codes))
        }
        (None, Ok(r)) if job.case.expect == Expect::LeftOut && r.left_out == 0 => {
            Err("left out (R7+), but no record".into())
        }
        (None, Ok(r))
            if matches!(job.case.expect, Expect::StandardAs(_))
                && !r.codes.contains(&"pdf.by_standard") =>
        {
            Err(format!(
                "by the standard without pdf.by_standard: {:?}",
                r.codes
            ))
        }
        //
        //
        (None, Ok(r))
            if matches!(job.expect(), Expect::Match | Expect::Repair)
                && !job.draft
                && kind_of(job).is_none() =>
        {
            let wrong = if same_of(job).is_some() {
                kinds_on_same(&r.spent)
            } else {
                kinds_on_match(&r.spent)
            };
            match wrong {
                Some(e) => Err(e),
                None => Ok((r.hash, format!("{}x{}", r.width, r.height))),
            }
        }
        (None, Ok(r)) => Ok((r.hash, format!("{}x{}", r.width, r.height))),
        (None, Err(e)) => Err(format!("рендер: {e}")),
    }
}

/// The `psdcmyk16` channels of gs go by the spot colourants of the page `/Resources`, the A3 hash —
/// in the `tiffsep` order (as `tests/color.rs`): the plates of the reference — in the order of the
/// names of the own render.
fn in_order_of(reference: &gsref::Rendered, own: Option<&[Vec<u8>]>) -> gsref::Rendered {
    let names: Vec<&[u8]> = own.map_or(Vec::new(), |names| {
        names
            .iter()
            .map(Vec::as_slice)
            .filter(|n| !n.is_empty())
            .collect()
    });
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

/// The 'smooth colour' mask of a side in the `gsref` form.
fn smooth_of(rendered: &Rendered) -> Option<gsref::Smooth> {
    let mask = rendered.smooth.as_ref()?;
    let mut out = gsref::Smooth::new(mask.width, mask.height);
    for (i, source) in mask.sources.iter().enumerate() {
        if source.is_some() {
            let (x, y) = (i as u32 % mask.width, i as u32 / mask.width);
            out.set(x, y, Some(gsref::Source::Interpolate));
        }
    }
    Some(out)
}

fn read_file() -> BTreeMap<String, (String, String, String)> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    let mut rows = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, mode, device, ppi, sha, size, value] = cols[..] else {
            panic!("line of images.tsv: {line}")
        };
        rows.insert(
            format!("{name}\t{mode}\t{device}\t{ppi}"),
            (sha.to_string(), size.to_string(), value.to_string()),
        );
    }
    rows
}

fn parallel<T: Send>(jobs: &[Job<'_>], f: impl Fn(&Job<'_>) -> T + Sync) -> Vec<T> {
    parallel_indexed(jobs, f)
}

/// In parallel in 4 threads (load rules), the outcomes in order.
fn parallel_indexed<J: Sync, T: Send>(jobs: &[J], f: impl Fn(&J) -> T + Sync) -> Vec<T> {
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

/// The reference cache: `PDFE_GSREF_CACHE` or `target/tmp/gsref-images` — not the `corpus-private`
/// of the main copy (its references of `tests/synthetic.rs` and `tests/color.rs` are not touched by
/// these).
fn images_cache() -> gsref::Cache {
    let root = std::env::var_os("PDFE_GSREF_CACHE")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("gsref-images"));
    fs::create_dir_all(&root).expect("folder of the reference cache");
    gsref::Cache::open(&root, std::path::Path::new(GS), gsref::Options::default())
        .expect("gsref cache")
}

/// Whether the debugging filter `PDFE_RENDER_ONLY` is set: then it alone picks the rows that run.
fn only() -> bool {
    std::env::var_os("PDFE_RENDER_ONLY").is_some()
}

/// The cases of the run: all or those whose name starts with `PDFE_RENDER_ONLY`.
fn selected() -> Vec<Case> {
    let only = std::env::var("PDFE_RENDER_ONLY").ok();
    cases::all()
        .into_iter()
        .filter(|c| only.as_ref().is_none_or(|o| c.name.starts_with(o.as_str())))
        .collect()
}

//
//
#[test]
fn families_have_brief_sizes() {
    let all = cases::all();
    let count = |prefix: &str| all.iter().filter(|c| c.name.starts_with(prefix)).count();
    for (prefix, min) in [("Г", 600), ("З", 80), ("М", 40), ("И", 60), ("Д", 80)] {
        assert!(count(prefix) >= min, "{prefix}: {} < {min}", count(prefix));
    }
    let names: std::collections::BTreeSet<&str> = all.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names.len(), all.len(), "repeat of the case name");
}

#[test]
fn hashes() {
    if std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1") {
        eprintln!("hashes: skipped — the file is being regenerated");
        return;
    }
    // The seed cases 'G-seed…' — only comparison with gs (`with_gs`).
    let cases: Vec<Case> = selected().into_iter().filter(|c| !c.gs_only).collect();
    let (jobs, _) = common::shared::sample("images hashes", jobs(&cases), only());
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
        let value = value
            .strip_prefix("smooth:")
            .or_else(|| value.strip_prefix("close:"))
            .or_else(|| value.strip_prefix("std:"))
            .unwrap_or(value);
        if let Some(row) = kind_of(job) {
            return kind_result(job, row, value)
                .err()
                .map(|e| format!("{key}: {e}"));
        }
        match own_result(job) {
            Ok((hash, own_size)) if hash == value && (own_size == "-" || own_size == *size) => None,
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
        "synthetics of images: {} of {total} wrong:\n{}",
        errors.len(),
        errors.join("\n")
    );
    eprintln!("synthetics of images: {total} of {total} by the file");
}

/// Comparison of the own raster with the reference: `Ok(None)` — byte for byte, `Ok(Some(hash))` —
/// 'matched within tolerance' by the 'smooth colour' (the own hash), `Err` — a discrepancy.
fn against(job: &Job<'_>, reference: &gsref::Rendered) -> Result<Option<String>, String> {
    let thresholds = gsref::Thresholds::default();
    // A variant row: the render with the kind in the set is compared with gs.
    let options = match kind_of(job) {
        Some(row) => with_kind(&job.options(), row),
        None => job.options(),
    };
    let own = seen(job, job.case.smooth, options.clone()).map_err(|e| format!("рендер: {e}"))?;
    let reference = if job.device == Device::Psd16 {
        in_order_of(reference, Some(&own.names))
    } else {
        reference.clone()
    };
    if own.hash == plates_hash(&reference) {
        return Ok(None);
    }
    let own = own.hash;
    let (side, rendered) =
        ours_with(job, job.case.smooth, options).map_err(|e| format!("рендер: {e}"))?;
    let mask = smooth_of(&rendered);
    let results = gsref::compare_smooth(&side, &reference, mask.as_ref(), &thresholds);
    if job.case.smooth && results.verdict() == gsref::Verdict::Tolerance {
        return Ok(Some(own));
    }
    // JPX `colr` 16: 'rounding' on `tiffsep`, on `psdcmyk16` — a discrepancy of at most 257
    // (measurement M4 of step 7: 1 and 20).
    let close = match job.device {
        Device::Tiffsep => results.verdict() == gsref::Verdict::Tolerance,
        Device::Psd16 => results.units.iter().all(|u| u.real_maxd <= 257),
    };
    if job.case.close && close {
        return Ok(Some(own));
    }
    let units: Vec<String> = results
        .units
        .iter()
        .filter(|u| u.diff > 0)
        .map(|u| {
            let first = first_diff(&side, &reference, &u.name);
            format!(
                "{} diff {} real {} {first}",
                String::from_utf8_lossy(&u.name),
                u.diff,
                u.real
            )
        })
        .collect();
    Err(format!(
        "own ≠ gs: {:?}; {}x{} / {}x{}; planes {} / {}; {}",
        results.verdict(),
        side.width,
        side.height,
        reference.width,
        reference.height,
        side.plates.len(),
        reference.plates.len(),
        units.join(", ")
    ))
}

/// The first differences of the plate `name`: '(x, y) own/gs'.
fn first_diff(side: &gsref::Rendered, reference: &gsref::Rendered, name: &[u8]) -> String {
    let find = |r: &gsref::Rendered| r.plates.iter().find(|p| p.name == name).cloned();
    let (Some(a), Some(b)) = (find(side), find(reference)) else {
        return String::new();
    };
    let values = |p: &gsref::Plane| -> Vec<u32> {
        match &p.ink {
            gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
            gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
        }
    };
    let (a, b) = (values(&a), values(&b));
    let w = side.width.max(1) as usize;
    let diffs: Vec<String> = a
        .iter()
        .zip(&b)
        .enumerate()
        .filter(|(_, (x, y))| x != y)
        .take(6)
        .map(|(i, (x, y))| format!("({},{}) {x}/{y}", i % w, i / w))
        .collect();
    format!("[{}]", diffs.join(" "))
}

#[test]
fn with_gs() {
    let regen = std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1");
    if !gs_ready("with_gs") {
        assert!(!regen, "regeneration of the file — only with gs on macOS");
        return;
    }
    let cases = selected();
    let (jobs, _) = common::shared::sample("images with_gs", jobs(&cases), only());
    let cache = images_cache();
    let inputs = Temp::new("images-inputs");
    let file = read_file();
    // References — one gs process at a time (load rules): first all in order, then the comparison
    // of the own render in 4 threads.
    let references: Vec<Option<Result<gsref::Rendered, String>>> = jobs
        .iter()
        .map(|job| {
            job.by_gs().then(|| {
                // An equivalent input if the standard and gs diverge on the original.
                let pdf = job.case.gs_pdf.as_deref().unwrap_or(&job.case.pdf);
                let input = input(&inputs.0, &job.case.name, pdf);
                gsref::reference(&cache, &input, 1, &job.recipe())
                    .map(|(reference, _)| reference)
                    .map_err(|e| format!("{e:?}"))
            })
        })
        .collect();
    // `Expect::StandardAs`, `Expect::StandardRec`, `Expect::LeftOut`: the gs reference of the page itself must differ from
    // the own.
    let pages: Vec<Option<Result<gsref::Rendered, String>>> = jobs
        .iter()
        .map(|job| {
            matches!(
                job.expect(),
                Expect::StandardAs(_) | Expect::StandardRec(_) | Expect::LeftOut
            )
            .then(|| {
                let input = input(
                    &inputs.0,
                    &format!("{}-страница", job.case.name),
                    &job.case.pdf,
                );
                gsref::reference(&cache, &input, 1, &job.recipe())
                    .map(|(reference, _)| reference)
                    .map_err(|e| format!("{e:?}"))
            })
        })
        .collect();
    let indexed: Vec<usize> = (0..jobs.len()).collect();
    let results = parallel_indexed(&indexed, |&k| -> (Option<String>, Option<String>) {
        let job = &jobs[k];
        let key = job.key();
        let sha = gsref::hex(&gsref::sha256(&job.case.pdf));
        let mut errors = Vec::new();
        if job.by_gs_mode()
            && let Err(e) = top_row(job)
        {
            errors.push(e);
        }
        let what = match job.expect() {
            Expect::StandardAs(clause) => Some(format!("by the standard ({clause})")),
            Expect::StandardRec(code) => Some(format!("by the standard ({code})")),
            Expect::LeftOut => Some("left out (R7+, a gap)".to_string()),
            _ => None,
        };
        if let Some(what) = what {
            if let Expect::StandardAs(clause) = job.case.expect
                && job.case.gs_pdf.is_none()
            {
                errors.push(format!("по стандарту ({clause}) без двойника"));
            }
            match (&pages[k], own_result(job)) {
                (Some(Ok(page)), Ok((own, _))) => {
                    let page = if job.device == Device::Psd16 {
                        let side = seen(job, false, job.options()).ok();
                        in_order_of(page, side.as_ref().map(|s| s.names.as_slice()))
                    } else {
                        page.clone()
                    };
                    let theirs = plates_hash(&page);
                    if theirs == own {
                        errors.push(format!(
                            "{what}, but the gs reference of the page matched the own"
                        ));
                    }
                    if matches!(job.expect(), Expect::StandardRec(_)) {
                        let mut options = job.options();
                        common::gs_rules(&mut options, true);
                        match seen(job, false, options) {
                            Ok(mode) if mode.hash == theirs => {}
                            Ok(_) => errors.push(format!("{what}, the gs mode ≠ gs")),
                            Err(e) => errors.push(format!("{what}, the gs mode: {e}")),
                        }
                    }
                }
                (Some(Err(e)), _) => errors.push(format!("no gs reference of the page: {e}")),
                (_, Err(e)) => errors.push(e),
                (None, _) => {}
            }
        }
        let line_value = if let Some(reference) = &references[k] {
            match reference {
                Ok(reference) => {
                    let ordered = if job.device == Device::Psd16 {
                        let own = seen(job, false, job.options()).ok();
                        in_order_of(reference, own.as_ref().map(|s| s.names.as_slice()))
                    } else {
                        reference.clone()
                    };
                    let hash = plates_hash(&ordered);
                    let size = format!("{}x{}", ordered.width, ordered.height);
                    // A variant row: the own by the standard must differ from gs.
                    if kind_of(job).is_some()
                        && seen(job, false, job.options()).is_ok_and(|own| own.hash == hash)
                    {
                        errors.push("by the standard = gs, but the row is in KIND_ROWS".into());
                    }
                    match against(job, reference) {
                        Ok(None) => Some((hash, size)),
                        Ok(Some(own)) => {
                            let prefix = if job.case.close { "close" } else { "smooth" };
                            Some((format!("{prefix}:{own}"), size))
                        }
                        // By the standard there is no equivalent input: a known discrepancy.
                        // A variant row: the file holds the own hash with the kind in the set.
                        //
                        Err(_) if job.case.standard.is_some() => match kind_of(job) {
                            Some(row) => match kind_hash(job, row) {
                                Ok(own) => Some((format!("std:{own}"), size)),
                                Err(e) => {
                                    errors.push(e);
                                    None
                                }
                            },
                            None => match own_result(job) {
                                Ok((own, _)) => Some((format!("std:{own}"), size)),
                                Err(e) => {
                                    errors.push(e);
                                    None
                                }
                            },
                        },
                        Err(e) => {
                            errors.push(e);
                            Some((hash, size))
                        }
                    }
                }
                Err(e) => {
                    errors.push(format!("нет эталона gs: {e}"));
                    None
                }
            }
        } else {
            match own_result(job) {
                Ok(value) => Some(value),
                Err(e) => {
                    errors.push(e);
                    None
                }
            }
        };
        let line = match &line_value {
            Some((value, size)) => format!("{key}\t{sha}\t{size}\t{value}"),
            None => format!("{key}\t{sha}\t-\tошибка"),
        };
        if !regen && !job.case.gs_only {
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
        // The file rows are without the seed cases.
        (if job.case.gs_only { None } else { Some(line) }, error)
    });
    if regen && std::env::var_os("PDFE_RENDER_ONLY").is_none() {
        let mut text = String::from(
            "# Synthetics of images: name\tmode\tdevice\tppi\tsha256 of the input\tsize\thash \
             of the gs plates, smooth:<own hash> or the expectation. Recomputed only from the \
             gs references.\n",
        );
        for line in results.iter().filter_map(|(line, _)| line.as_ref()) {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("images.tsv regenerated");
    }
    let errors: Vec<String> = results.into_iter().filter_map(|(_, e)| e).collect();
    let total = jobs.len();
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    let shown: Vec<String> = errors.iter().take(200).cloned().collect();
    assert!(
        errors.is_empty(),
        "synthetics of images with gs{kept}: {} of {total} wrong:\n{}",
        errors.len(),
        shown.join("\n")
    );
    eprintln!("synthetics of images with gs: {total} of {total}");
}
