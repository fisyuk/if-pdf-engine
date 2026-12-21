//! The page geometry (brief S1-14, R3; `research/21` §1.2, §1.3, §1.6): the box by `-dUse<Box>Box`,
//! the raster size, the initial device matrix, the rotation, the shift to the box origin,
//! `/UserUnit`, the default clip and CropBox. The gs fit of a page to a format (`research/25` §24)
//! is only recognized: the raster size is from the page box (ISO 32000-1 Table 30, §14.11.2), a
//! `pdf.by_standard` record. The canvas [`Media`] — as `-g`, `-dFIXEDMEDIA` and `-dPDFFitPage` of
//! gs (brief S1-78 P2a, items 2–3).

use ifpdf_content::Matrix;
use ifpdf_model::{BoxKind, Page, Read, Warning};
use ifpdf_raster::{MAX_SIDE, Path, PixelRect};

use crate::{Error, Options};

/// The page geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    /// The raster size in pixels (§1.2).
    pub width: u32,
    pub height: u32,
    /// The default device matrix [r 0 0 f32(−ppi/72) 0 H], `f32` values (§1.3
    /// item 1); S1-24 takes the stroke mirroring flag from it.
    pub default: [f64; 6],
    /// The initial CTM of the page, after the rotation, the shift to the box origin and `/UserUnit`
    /// (§1.3), `f32` values: the interpreter gets it in `Options::device`.
    pub device: [f64; 6],
    /// A page outside the gs reference (wider or taller than 524 292 pt, or numbers beyond the gs
    /// reading
    /// limit): drawn by the standard, with `pdf.gs_limit`.
    pub beyond_gs: bool,
    /// The format to which gs fits the page (`research/25` §24) and the engine does not.
    pub gs_media: Option<GsMedia>,
    /// The target media of the print (ISO 32000-2 §12.5.6.22, Table 193; brief S1-172 P2, D10a):
    /// the box the render maps, with its sides after `/UserUnit` and the `/Rotate` swap, upright as
    /// printed, its matrix [`Geometry::default`] (the origin at the lower left corner of the
    /// raster). None on a canvas ([`Media::Fixed`], [`Media::Fit`]), whose default clip stays the
    /// page box, and in the page space.
    pub media: Option<ifpdf_content::TargetMedia>,
}

/// The page canvas (brief S1-78 P2a, items 2–3); the sides are in pt.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Media {
    /// The raster equals the page box.
    #[default]
    Page,
    /// The raster equals the page box; this size is entry 0 of the candidates of the §24 warning
    /// instead of Letter (`research/25` §24.1, §24.3), as `-sPAPERSIZE` and
    /// `-dDEVICEWIDTHPOINTS`/`-dDEVICEHEIGHTPOINTS` of gs without `-dFIXEDMEDIA`.
    Paper { width: f64, height: f64 },
    /// The canvas: the page box after `/Rotate` sits in the lower left corner, without a scale; the
    /// part
    /// beyond the canvas is not visible (`-g`, `-dFIXEDMEDIA`).
    Fixed { width: f64, height: f64 },
    /// The canvas: the page is fitted in, with a quarter-turn rotation by orientation, a scale and
    /// centring (`-dPDFFitPage`).
    Fit { width: f64, height: f64 },
}

impl Media {
    /// The sides in pt; none for `Page`.
    pub(crate) fn size(&self) -> Option<[f64; 2]> {
        match *self {
            Media::Page => None,
            Media::Paper { width, height }
            | Media::Fixed { width, height }
            | Media::Fit { width, height } => Some([width, height]),
        }
    }

    /// The canvas in pixels for `Fixed` and `Fit` (measurement: A4 at 10 ppi — 83 × 117): W =
    /// trunc(width·rx/72 + ½), H — the same by ry.
    pub(crate) fn pixels(&self, [rx, ry]: [f64; 2]) -> Option<[f64; 2]> {
        match *self {
            Media::Fixed { width, height } | Media::Fit { width, height } => Some([
                (width * rx / 72.0 + 0.5).floor(),
                (height * ry / 72.0 + 0.5).floor(),
            ]),
            Media::Page | Media::Paper { .. } => None,
        }
    }
}

/// The rotation when fitting (ruling of the coordinator on `stop.md` of S1-78, `design.md`;
/// measurement `s0b`): a quarter turn is needed if the box before `/Rotate` (w0 × h0) is strictly
/// landscape and the canvas strictly portrait, or the other way round; if needed — 270 at `/Rotate`
/// 270, otherwise 90; if not — 180 at `/Rotate` 180, otherwise 0. The standard defines only
/// `/Rotate` (ISO 32000-2, Table 31), the rotation when fitting is behaviour of the gs command
/// line.
pub(crate) fn fit_turn(w0: f64, h0: f64, cw: f64, ch: f64, rotate: u16) -> u16 {
    let quarter = (w0 > h0 && cw < ch) || (w0 < h0 && cw > ch);
    match (quarter, rotate) {
        (true, 270) => 270,
        (true, _) => 90,
        (false, 180) => 180,
        (false, _) => 0,
    }
}

/// The gs fitting of a page to a format of its table (`research/25` §24): the medium is the format,
/// the raster size follows it, and the content is shifted by ((mw − Pw)/2, (mh − Ph)/2) pt. By ISO
/// 32000-1 the medium size is the page box (Table 30: MediaBox 'shall define the boundaries
/// of the physical medium'; §14.11.2), and the engine does not fit (coordinator's decision of S1-18
/// on §24): the page is a `pdf.by_standard` record, and the test stand checks it against the twin
/// reference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GsMedia {
    /// The name of the gs table format (the first of the names of this size).
    pub name: &'static str,
    /// The format size (mw, mh), pt.
    pub format: [f32; 2],
    /// The page size P = (Pw, Ph), pt: the page box in `f32` after `/UserUnit` and
    /// `/Rotate` (§24.2).
    pub page: [f32; 2],
}

/// The formats of the gs table (`research/25` §24.3), width × height in pt: one name per size;
/// entry 0 (Letter 612 × 792) — the same as `letter`. The other names of the table — repeats of
/// these sizes: the choice goes by size.
const GS_FORMATS: [(&str, u16, u16); 49] = [
    ("11x17", 792, 1224),
    ("ledger", 1224, 792),
    ("legal", 612, 1008),
    ("letter", 612, 792),
    ("a0", 2384, 3370),
    ("a1", 1684, 2384),
    ("a2", 1191, 1684),
    ("a3", 842, 1191),
    ("a4", 595, 842),
    ("a5", 420, 595),
    ("a6", 297, 420),
    ("a7", 210, 297),
    ("a8", 148, 210),
    ("a9", 105, 148),
    ("a10", 73, 105),
    ("isob0", 2835, 4008),
    ("isob1", 2004, 2835),
    ("isob2", 1417, 2004),
    ("isob3", 1001, 1417),
    ("isob4", 709, 1001),
    ("isob5", 499, 709),
    ("isob6", 354, 499),
    ("jisb0", 2920, 4127),
    ("jisb1", 2064, 2920),
    ("jisb2", 1460, 2064),
    ("jisb3", 1032, 1460),
    ("jisb4", 729, 1032),
    ("jisb5", 516, 729),
    ("jisb6", 363, 516),
    ("c0", 2599, 3677),
    ("c1", 1837, 2599),
    ("c2", 1298, 1837),
    ("c3", 918, 1298),
    ("c4", 649, 918),
    ("c5", 459, 649),
    ("c6", 323, 459),
    ("archE", 2592, 3456),
    ("archD", 1728, 2592),
    ("archC", 1296, 1728),
    ("archB", 864, 1296),
    ("archA", 648, 864),
    ("flsa", 612, 936),
    ("halfletter", 396, 612),
    ("pa4", 595, 792),
    ("hagaki", 283, 420),
    ("ansi_c", 1224, 1585),
    ("ansi_d", 1585, 2448),
    ("ansi_e", 2448, 3168),
    ("ansi_f", 2016, 2880),
];

/// The name of entry 0 in [`GsMedia::name`] when its size is set by [`Media::Paper`].
const PAPER: &str = "media from the keys";

/// The gs fit to a format (`research/25` §24.4): a candidate m if f32((Pw − mw)² + (Ph − mh)²) ≤
/// f32(0.001) — the mismatch of 'any size'; of the suitable ones — the smallest mismatch, on a tie
/// — the smaller number. Entry 0 — `paper` ([`Media::Paper`]) or Letter (the same as `letter` of
/// the table), then the formats of the table. The sum — in `f64` of P in `f32`. A rotated match
/// (+0.01) never wins; P equal to the winner — without a record (no shift).
pub(crate) fn gs_media(page: [f32; 2], paper: Option<[f64; 2]>) -> Option<GsMedia> {
    let [pw, ph] = page.map(f64::from);
    let any = 0.001f32;
    let zero = paper.map(|[w, h]| (PAPER, w, h));
    let table = GS_FORMATS
        .iter()
        .map(|&(name, mw, mh)| (name, f64::from(mw), f64::from(mh)));
    let mut best: Option<(f32, &'static str, f64, f64)> = None;
    for (name, mw, mh) in zero.into_iter().chain(table) {
        let (dw, dh) = (pw - mw, ph - mh);
        let d = (dw * dw + dh * dh) as f32;
        if dw.abs() <= 5.0 && dh.abs() <= 5.0 && d <= any && best.is_none_or(|b| d < b.0) {
            best = Some((d, name, mw, mh));
        }
    }
    let (_, name, mw, mh) = best?;
    ((pw, ph) != (mw, mh)).then_some(GsMedia {
        name,
        format: [mw as f32, mh as f32],
        page,
    })
}

/// The geometry and what the render needs beyond it: the default clip and CropBox.
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    pub(crate) geometry: Geometry,
    /// The default clip: the page rectangle snapped to pixels (§1.6).
    pub(crate) clip: PixelRect,
    /// The CropBox clip (§1.6): the rectangle `re` and the matrix after the rotation.
    pub(crate) crop: Option<Crop>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Crop {
    pub(crate) matrix: [f32; 6],
    /// x, y, width, height.
    pub(crate) rect: [f64; 4],
}

impl Crop {
    pub(crate) fn path(&self) -> Path {
        let mut path = Path::new(self.matrix);
        let [x, y, w, h] = self.rect;
        path.rect(x, y, w, h);
        path
    }
}

/// The page geometry by the render parameters.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_render::{Options, geometry};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let read = geometry(&page, &Options::new(300))?;
/// println!("{} x {} pixels", read.value.width, read.value.height);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn geometry(page: &Page<'_>, options: &Options) -> Result<Read<Geometry>, Error> {
    let read = layout(page, options)?;
    Ok(Read {
        value: read.value.geometry,
        warnings: read.warnings,
    })
}

/// The box rectangle: the start and end along the axes, the start no greater than the end.
#[derive(Clone, Copy, Debug)]
struct Box2 {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

fn normalized(c: [f64; 4]) -> Box2 {
    Box2 {
        x0: c[0].min(c[2]),
        y0: c[1].min(c[3]),
        x1: c[0].max(c[2]),
        y1: c[1].max(c[3]),
    }
}

pub(crate) fn layout(page: &Page<'_>, options: &Options) -> Result<Read<Layout>, Error> {
    crate::check_geometry(options)?;
    let mut warnings: Vec<Warning> = page
        .warnings()
        .iter()
        .filter(|w| w.code == "pdf.gs_limit")
        .cloned()
        .collect();
    let media = page.gs_box(BoxKind::Media)?;
    warnings.extend(media.warnings);
    let Some(media) = media.value else {
        return Err(Error::Pdf(ifpdf_model::Error {
            kind: ifpdf_model::ErrorKind::Malformed,
            message: "the page has no MediaBox".into(),
            object: page.id(),
            offset: None,
        }));
    };
    let unit = media.user_unit;
    let scaled = |c: [f64; 4]| c.map(|v| v * unit);
    let m = normalized(scaled(media.corners));
    // §1.2 item 1 and FACTS 'Ghostscript: page size by boxes': no needed box or it has zero area —
    // MediaBox; otherwise along each axis lo = max(the first, the bottom of MediaBox), hi = min(the
    // second, the top of MediaBox), the box — from the smaller to the larger.
    let mut chosen = None;
    // The page space (brief S1-59, T3): only MediaBox, without rotation and CropBox.
    let page_space = options.page_space;
    if options.page_box != BoxKind::Media && !page_space {
        let read = page.gs_box(options.page_box)?;
        warnings.extend(read.warnings);
        if let Some(b) = read.value {
            let [x1, y1, x2, y2] = scaled(b.corners);
            if x1 != x2 && y1 != y2 {
                let (lx, hx) = (x1.max(m.x0), x2.min(m.x1));
                let (ly, hy) = (y1.max(m.y0), y2.min(m.y1));
                chosen = Some(Box2 {
                    x0: lx.min(hx),
                    y0: ly.min(hy),
                    x1: lx.max(hx),
                    y1: ly.max(hy),
                });
            }
        }
    }
    let from_media = chosen.is_none();
    let b = chosen.unwrap_or(m);
    // §1.2 items 2–3.
    let w = f64::from((b.x1 - b.x0) as f32);
    let h = f64::from((b.y1 - b.y0) as f32);
    let rotate = if page_space { 0 } else { page.rotate() };
    let (w, h) = if rotate == 90 || rotate == 270 {
        (h, w)
    } else {
        (w, h)
    };
    // §24: gs would fit the page to a format — by the standard no, only a record. On the canvas
    // (`Fixed`, `Fit`) there is no fit in gs either (`research/25` §24.1).
    let gs_media = match options.media {
        Media::Page => gs_media([w as f32, h as f32], None),
        Media::Paper { width, height } => gs_media([w as f32, h as f32], Some([width, height])),
        Media::Fixed { .. } | Media::Fit { .. } => None,
    };
    if let Some(m) = &gs_media {
        warnings.push(crate::warning(
            ifpdf_content::BY_STANDARD,
            format!(
                "by the standard (ISO 32000-1 Table 30, §14.11.2: the media size is the page box): the page {} × {} pt is kept, not fitted to the paper size {} ({} × {} pt)",
                m.page[0], m.page[1], m.name, m.format[0], m.format[1]
            ),
        ));
    }
    // The resolution by axes (brief S1-78 P2a, item 1): W = trunc(Pw·rx/72 + ½), H — the same by
    // ry.
    let [rx, ry] = options.axes();
    // The size — to the nearest (§1.2); in the page space — up (brief S1-59, T3): the raster covers
    // MediaBox entirely. A side in `f32` carries an error of up to 2⁻²⁴ of the value: a whole
    // number of pixels with an error of no more than 10⁻⁶ of the value is whole (100.3 pt at 720
    // ppi — 1003, not 1004; measurement of step 0 P1b of S1-59).
    let side = |v: f64, ppi: f64| {
        let v = v * ppi / 72.0;
        if !page_space {
            (v + 0.5).floor()
        } else if (v - v.round()).abs() <= v.abs() * 1e-6 {
            v.round()
        } else {
            v.ceil()
        }
    };
    // The canvas (`Fixed`, `Fit`) — its own size, otherwise — from the page box.
    let (width, height) = match options.media.pixels([rx, ry]) {
        Some([cw, ch]) => (cw, ch),
        None => (side(w, rx), side(h, ry)),
    };
    let max = f64::from(MAX_SIDE);
    if !(width <= max && height <= max) {
        let need = if width.is_finite() && height.is_finite() {
            width.max(height) as u64
        } else {
            u64::MAX
        };
        return Err(Error::Limit {
            what: "size",
            need,
            limit: u64::from(MAX_SIDE),
        });
    }
    let (width, height) = (width.max(0.0) as u32, height.max(0.0) as u32);
    // §1.3 item 1.
    let initial = [
        (rx / 72.0) as f32,
        0.0,
        0.0,
        (-ry / 72.0) as f32,
        0.0,
        height as f32,
    ];
    // The target media (brief S1-172 P2, D10a): the page box sides before a canvas match; a canvas
    // (`Fixed`, `Fit`) is known media itself, its sides and its raster matrix (brief S1-280 P1, S2).
    let target = match options.media {
        Media::Page | Media::Paper { .. } if !page_space => Some(ifpdf_content::TargetMedia {
            size: [w, h],
            device: initial.map(f64::from),
        }),
        Media::Fixed { width, height } | Media::Fit { width, height } if !page_space => {
            Some(ifpdf_content::TargetMedia {
                size: [width, height],
                device: initial.map(f64::from),
            })
        }
        _ => None,
    };
    // Fitting (brief S1-78 P2a, item 3): the rotation R′ instead of `/Rotate`, the box after it —
    // Pw′ × Ph′; s = min(Cw/Pw′, Ch/Ph′), the translation ((Cw − s·Pw′)/2, (Ch − s·Ph′)/2) pt. The
    // matrix 'scale × translation × initial' — `base`; from it and Pw′ × Ph′ — the default clip.
    let (base, rotate, w, h) = match options.media {
        Media::Fit {
            width: cw,
            height: ch,
        } => {
            let (w0, h0) = if rotate == 90 || rotate == 270 {
                (h, w)
            } else {
                (w, h)
            };
            let turned = fit_turn(w0, h0, cw, ch, rotate);
            let (pw, ph) = if turned == 90 || turned == 270 {
                (h0, w0)
            } else {
                (w0, h0)
            };
            let s = (cw / pw).min(ch / ph);
            let moved = translate(initial, (cw - s * pw) / 2.0, (ch - s * ph) / 2.0);
            (scale(moved, s), turned, pw, ph)
        }
        // A translated page (brief S1-177 P2, decision 2): the page moves on the medium, before
        // the `/Rotate` turn, by the same rule as the centring of `Fit`.
        _ => match options.translate {
            Some([tx, ty]) => (translate(initial, tx, ty), rotate, w, h),
            None => (initial, rotate, w, h),
        },
    };
    // §1.3 item 2: the page rotation.
    let rotated = match rotate {
        90 => turn(translate(base, 0.0, h), -1),
        180 => turn(translate(base, w, h), 2),
        270 => turn(translate(base, w, 0.0), 1),
        _ => base,
    };
    // §1.3 item 3, §1.6: the CropBox clip when the page box is MediaBox. The rectangle — CropBox
    // minus the origin of the normalized MediaBox, both without `/UserUnit`, then × UserUnit
    // (measurement S1-14, `measurements.md`: at UserUnit 2 and 2.5, with the MediaBox origin not at
    // zero and with `/Rotate 90` — so; the description by the code in `research/21` §1.6 is refined
    // by this).
    let mut crop = None;
    if from_media && !page_space {
        let read = page.gs_box(BoxKind::Crop)?;
        warnings.extend(read.warnings);
        if let Some(c) = read.value {
            let c = normalized(c.corners);
            let o = normalized(media.corners);
            crop = Some(Crop {
                matrix: rotated,
                rect: [
                    (c.x0 - o.x0) * unit,
                    (c.y0 - o.y0) * unit,
                    (c.x1 - c.x0) * unit,
                    (c.y1 - c.y0) * unit,
                ],
            });
        }
    }
    // §1.3 items 4–5: the shift to the box origin, then `/UserUnit` on the left, as `cm`.
    let shifted = translate(rotated, -b.x0, -b.y0);
    let device = Matrix::new([unit, 0.0, 0.0, unit, 0.0, 0.0])
        .then(&Matrix {
            exact: shifted.map(f64::from),
            gs: shifted,
        })
        .gs;
    let clip = if page_space {
        PixelRect {
            x0: 0,
            y0: 0,
            x1: i32::try_from(width).unwrap_or(i32::MAX),
            y1: i32::try_from(height).unwrap_or(i32::MAX),
        }
    } else {
        // The canvas (fitting and fixed) — outward: the pixel that the box touches (gs measurement:
        // edges at fractional pixels, `measurements.md`, 'P2a, steps 4–6').
        let outward = matches!(options.media, Media::Fit { .. } | Media::Fixed { .. });
        // A translated page (brief S1-177 P2, decision 3; gs measures `s177_clip`, `s177_half`):
        // the moved box clips outward; on `Page` and `Paper` the raster's own clip of the
        // untranslated page stays as well.
        let moved = default_clip(
            &base,
            w,
            h,
            width,
            height,
            outward || options.translate.is_some(),
        );
        if options.translate.is_some() && !outward {
            moved.intersect(&default_clip(&initial, w, h, width, height, false))
        } else {
            moved
        }
    };
    let beyond_gs = warnings.iter().any(|w| w.code == "pdf.gs_limit");
    Ok(Read {
        value: Layout {
            geometry: Geometry {
                width,
                height,
                default: initial.map(f64::from),
                device: device.map(f64::from),
                beyond_gs,
                gs_media,
                media: target,
            },
            clip,
            crop,
        },
        warnings,
    })
}

/// The shift by (dx, dy) by §1.3: dx·xx + dy·yx and dx·xy + dy·yy in `f64` (a term with a zero
/// coefficient is not added), tx' = f32(f32(the first) + tx), likewise ty.
fn translate(m: [f32; 6], dx: f64, dy: f64) -> [f32; 6] {
    let [xx, xy, yx, yy, tx, ty] = m;
    let sum = |a: f32, b: f32| {
        let mut s = 0.0;
        if a != 0.0 {
            s += dx * f64::from(a);
        }
        if b != 0.0 {
            s += dy * f64::from(b);
        }
        s
    };
    let ntx = f64::from(sum(xx, yx) as f32) + f64::from(tx);
    let nty = f64::from(sum(xy, yy) as f32) + f64::from(ty);
    [xx, xy, yx, yy, ntx as f32, nty as f32]
}

/// The scale s along both axes on the left (S × M): xx, xy, yx, yy — f32(value · s), the
/// translation as before.
fn scale(m: [f32; 6], s: f64) -> [f32; 6] {
    let [xx, xy, yx, yy, tx, ty] = m;
    let by = |v: f32| (f64::from(v) * s) as f32;
    [by(xx), by(xy), by(yx), by(yy), tx, ty]
}

/// A rotation by 90°·k by §1.3: sin and cos exact; xx' = cos·xx + sin·yx, xy' = cos·xy + sin·yy,
/// yx' = cos·yx − sin·xx, yy' = cos·yy − sin·xy, each — `f32`.
fn turn(m: [f32; 6], k: i32) -> [f32; 6] {
    let (cos, sin) = match k.rem_euclid(4) {
        1 => (0.0, 1.0),
        2 => (-1.0, 0.0),
        3 => (0.0, -1.0),
        _ => (1.0, 0.0),
    };
    let [xx, xy, yx, yy, tx, ty] = m.map(f64::from);
    [
        (cos * xx + sin * yx) as f32,
        (cos * xy + sin * yy) as f32,
        (cos * yx - sin * xx) as f32,
        (cos * yy - sin * xy) as f32,
        tx as f32,
        ty as f32,
    ]
}

/// The default clip (§1.6): the corners (0, 0) and (w, h) by the initial matrix in `f32`, into
/// `fixed` with the fraction dropped toward zero, then to the nearest whole pixel (a half up);
/// `outward` — the start down, the end up (canvas, measurement S1-78 P2a); within the raster.
fn default_clip(m: &[f32; 6], w: f64, h: f64, width: u32, height: u32, outward: bool) -> PixelRect {
    let [xx, _, _, yy, tx, ty] = *m;
    let x = |v: f64| (v * f64::from(xx)) as f32 + tx;
    let y = |v: f64| (v * f64::from(yy)) as f32 + ty;
    // The shift to a whole: 128 — to the nearest, 0 — down, 255 — up.
    let pixel = |v: f32, up: i64| -> i64 {
        let fixed = (f64::from(v) * 256.0).trunc();
        if fixed.is_nan() {
            return 0;
        }
        let fixed = fixed.clamp(-1_099_511_627_776.0, 1_099_511_627_776.0) as i64;
        (fixed + up).div_euclid(256)
    };
    let fixed = |a: f32, b: f32| {
        if outward {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            (pixel(lo, 0), pixel(hi, 255))
        } else {
            (pixel(a, 128), pixel(b, 128))
        }
    };
    let (x0, x1) = fixed(x(0.0), x(w));
    let (y0, y1) = fixed(y(h), y(0.0));
    let fit = |v: i64, hi: u32| v.clamp(0, i64::from(hi)) as i32;
    PixelRect {
        x0: fit(x0.min(x1), width),
        y0: fit(y0.min(y1), height),
        x1: fit(x0.max(x1), width),
        y1: fit(y0.max(y1), height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §1.3: a 90° rotation twice — the same as 180°; a shift with zero coefficients does not touch
    /// tx.
    #[test]
    fn turn_and_translate() {
        let m = [1.5f32, 0.0, 0.0, -1.5, 0.0, 300.0];
        assert_eq!(turn(turn(m, 1), 1), turn(m, 2));
        assert_eq!(turn(turn(turn(turn(m, 1), 1), 1), 1), m);
        let t = translate(m, 10.0, 20.0);
        assert_eq!(t[4], 15.0);
        assert_eq!(t[5], 270.0);
    }

    /// §1.6: a height of k + ½ pixel loses row 0 (A02: 100.5 pt at 72 ppi).
    #[test]
    fn half_pixel_height_loses_row_zero() {
        let m = [1.0f32, 0.0, 0.0, -1.0, 0.0, 101.0];
        let clip = default_clip(&m, 100.0, 100.5, 100, 101, false);
        assert_eq!(
            clip,
            PixelRect {
                x0: 0,
                y0: 1,
                x1: 100,
                y1: 101
            }
        );
        let clip = default_clip(&m, 100.0, f64::from(100.6f32), 100, 101, false);
        assert_eq!(clip.y0, 0);
    }
}
