//! The page geometry: the box by `-dUse<Box>Box`, the raster size, the initial device matrix, the
//! rotation, the shift to the box origin, `/UserUnit`, the default clip and CropBox. The gs fit of
//! a page to a format is only recognized: the raster size is from the page box (ISO 32000-1 Table
//! 30, §14.11.2), a `pdf.by_standard` record. The canvas [`Media`] — as `-g`, `-dFIXEDMEDIA` and
//! `-dPDFFitPage` of gs.
//!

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
    /// The default device matrix [r 0 0 f32(−ppi/72) 0 H], `f32` values; with [`Options::turn`] the
    /// turned one of its formula. The stroke takes its mirroring flag from it.
    pub default: [f64; 6],
    /// The initial CTM of the page, after the rotation, the shift to the box origin and `/UserUnit`
    /// (§1.3), `f32` values: the interpreter gets it in `Options::device`. Upright or by quarter
    /// turns, and slanted with [`Options::turn`].
    pub device: [f64; 6],
    /// A page outside the gs reference (wider or taller than 524 292 pt, or numbers beyond the gs
    /// reading
    /// limit): drawn by the standard, with `pdf.gs_limit`.
    pub beyond_gs: bool,
    /// The format to which gs fits the page and the engine does not.
    pub gs_media: Option<GsMedia>,
    /// The target media of the print (ISO 32000-2 §12.5.6.22, Table 193): the box the render maps,
    /// with its sides after `/UserUnit` and the `/Rotate` swap, upright as printed, its matrix
    /// [`Geometry::default`] (the origin at the lower left corner of the raster). With
    /// [`Options::turn`] the sheet turns: the sides stay those of the upright page, the matrix is the
    /// turned [`Geometry::default`]. None on a canvas ([`Media::Fixed`], [`Media::Fit`]), whose
    /// default clip stays the page box, and in the page space.
    pub media: Option<ifpdf_content::TargetMedia>,
}

/// The page canvas; the sides are in pt.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Media {
    /// The raster equals the page box.
    #[default]
    Page,
    /// The raster equals the page box; this size is entry 0 of the candidates of the §24 warning
    /// instead of Letter, as `-sPAPERSIZE` and `-dDEVICEWIDTHPOINTS`/`-dDEVICEHEIGHTPOINTS` of
    /// gs without `-dFIXEDMEDIA`.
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

/// The rotation when fitting (measurement `s0b`): a quarter turn is needed if the box before
/// `/Rotate` (w0 × h0) is strictly landscape and the canvas strictly portrait, or the other way
/// round; if needed — 270 at `/Rotate` 270, otherwise 90; if not — 180 at `/Rotate` 180, otherwise 0.
/// The standard defines only `/Rotate` (ISO 32000-2, Table 31), the rotation when fitting is
/// behaviour of the gs command line.
///
pub(crate) fn fit_turn(w0: f64, h0: f64, cw: f64, ch: f64, rotate: u16) -> u16 {
    let quarter = (w0 > h0 && cw < ch) || (w0 < h0 && cw > ch);
    match (quarter, rotate) {
        (true, 270) => 270,
        (true, _) => 90,
        (false, 180) => 180,
        (false, _) => 0,
    }
}

/// The gs fitting of a page to a format of its table: the medium is the format, the raster size
/// follows it, and the content is shifted by ((mw − Pw)/2, (mh − Ph)/2) pt. By ISO 32000-1 the
/// medium size is the page box (Table 30: MediaBox 'shall define the boundaries of the physical
/// medium'; §14.11.2), and the engine does not fit: the page is a `pdf.by_standard` record, and the
/// test stand checks it against the twin reference.
///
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

/// The formats of the gs table, width × height in pt: one name per size; entry 0 (Letter 612 × 792)
/// — the same as `letter`. The other names of the table — repeats of these sizes: the choice
/// goes by size.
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

/// The gs fit to a format: a candidate m if f32((Pw − mw)² + (Ph − mh)²) ≤ f32(0.001) — the
/// mismatch of 'any size'; of the suitable ones — the smallest mismatch, on a tie — the smaller
/// number. Entry 0 — `paper` ([`Media::Paper`]) or Letter (the same as `letter` of the table),
/// then the formats of the table. The sum — in `f64` of P in `f32`. A rotated match (+0.01) never
/// wins; P equal to the winner — without a record (no shift).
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
    /// The default clip: the page rectangle snapped to pixels (§1.6), of the finished picture where
    /// the raster is averaged ([`Options::output_pixel`]). The whole raster for a turned page,
    /// which [`Layout::turned`] clips.
    pub(crate) clip: PixelRect,
    /// The clip holds a row or a column that the clip of gs leaves out.
    pub(crate) widened: bool,
    /// The CropBox clip (§1.6): the rectangle `re` and the matrix after the rotation.
    pub(crate) crop: Option<Crop>,
    /// The finished picture of a raster that is averaged by [`Options::output_pixel`], in pixels of
    /// this raster: the raster itself.
    pub(crate) picture: PixelRect,
    /// The clip of the page box of a page drawn with [`Options::turn`]; none at 0.
    pub(crate) turned: Option<Crop>,
}

/// The clip of a box of the page: a rectangle on whole pixels of the finished picture, or for a
/// turned page a slanted path on the raster's own pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Crop {
    /// The matrix at the resolution of the finished picture; of the raster for a turned page.
    pub(crate) matrix: [f32; 6],
    /// x, y, width, height.
    pub(crate) rect: [f64; 4],
    /// [`Options::output_pixel`]: the clip on the raster is that on the finished picture times it.
    /// 1 for a turned page: a slanted edge has no whole pixels of the picture.
    pub(crate) times: u8,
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

/// The page box by a chosen box (Crop, Trim, Bleed, Art) with the `corners` of the file, within the
/// normalized MediaBox `media`: along each axis lo = max(the lower corner, the bottom of `media`),
/// hi = min(the upper corner, the top of `media`), the box from the smaller to the larger. The
/// corners are any two diagonally opposite ones (ISO 32000-2 7.9.5), so they are put in order
/// first; gs takes them in the order of the file, and the second value is the box it gets, where
/// that is another one. The caller takes a box of zero area as none.
///
#[doc(hidden)]
pub fn page_box(corners: [f64; 4], media: [f64; 4]) -> ([f64; 4], Option<[f64; 4]>) {
    let within = |c: [f64; 4]| {
        let (lx, hx) = (c[0].max(media[0]), c[2].min(media[2]));
        let (ly, hy) = (c[1].max(media[1]), c[3].min(media[3]));
        [lx.min(hx), ly.min(hy), lx.max(hx), ly.max(hy)]
    };
    let ordered = normalized(corners);
    let own = within([ordered.x0, ordered.y0, ordered.x1, ordered.y1]);
    let gs = within(corners);
    (own, (gs != own).then_some(gs))
}

/// The text of the `pdf.by_standard` note on the box `kind` where [`page_box`] gives a box of gs
/// beside its own.
#[doc(hidden)]
pub fn page_box_note(kind: BoxKind) -> String {
    let key = match kind {
        BoxKind::Media => "MediaBox",
        BoxKind::Crop => "CropBox",
        BoxKind::Bleed => "BleedBox",
        BoxKind::Trim => "TrimBox",
        BoxKind::Art => "ArtBox",
    };
    format!(
        "by the standard (ISO 32000-2 7.9.5: a rectangle is given by any two diagonally opposite corners): the corners of /{key} are put in order; taken in the order of the file they give a page of another size"
    )
}

/// `rect` of the finished picture in pixels of a raster `times` as fine.
pub(crate) fn finer(rect: PixelRect, times: u8) -> PixelRect {
    let by = |v: i32| v.saturating_mul(i32::from(times));
    PixelRect {
        x0: by(rect.x0),
        y0: by(rect.y0),
        x1: by(rect.x1),
        y1: by(rect.y1),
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
    // Page size by boxes': no needed box or it has zero area — MediaBox; otherwise [`page_box`].
    // The gs mode takes the corners as gs does.
    let mut chosen = None;
    // The page space: only MediaBox, without rotation and CropBox.
    let page_space = options.page_space;
    if options.page_box != BoxKind::Media && !page_space {
        let read = page.gs_box(options.page_box)?;
        warnings.extend(read.warnings);
        if let Some(b) = read.value {
            let [x1, y1, x2, y2] = scaled(b.corners);
            if x1 != x2 && y1 != y2 {
                let (own, gs) = page_box([x1, y1, x2, y2], [m.x0, m.y0, m.x1, m.y1]);
                if gs.is_some() && !options.gs_mode {
                    warnings.push(crate::warning(
                        ifpdf_content::BY_STANDARD,
                        page_box_note(options.page_box),
                    ));
                }
                chosen = Some(normalized(match gs {
                    Some(gs) if options.gs_mode => gs,
                    _ => own,
                }));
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
    // (`Fixed`, `Fit`) there is no fit in gs either.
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
    // The resolution by axes: W = trunc(Pw·rx/72 + ½), H — the same by ry.
    //
    let [rx, ry] = options.axes();
    // The size — to the nearest (§1.2); in the page space — up: the raster covers MediaBox
    // entirely. A side in `f32` carries an error of up to 2⁻²⁴ of the value: a whole number of
    // pixels with an error of no more than 10⁻⁶ of the value is whole (100.3 pt at 720 ppi — 1003,
    // not 1004).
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
    // The box about the turned page; none at 0, which goes as before.
    let around = Around::new(options.turn, w, h);
    let (box_w, box_h) = around.as_ref().map_or((w, h), |a| (a.width, a.height));
    // The canvas (`Fixed`, `Fit`) — its own size, otherwise — from the page box.
    let sides = |[rx, ry]: [f64; 2]| match options.media.pixels([rx, ry]) {
        Some([cw, ch]) => (cw, ch),
        None => (side(box_w, rx), side(box_h, ry)),
    };
    // A raster that is averaged is the finished picture times k, so that no block of it lacks a
    // row or a column.
    let k = f64::from(options.output_pixel);
    let (across, down) = sides([rx / k, ry / k]);
    let (width, height) = (k * across, k * down);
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
    let (across, down) = (across.max(0.0) as u32, down.max(0.0) as u32);
    let picture = PixelRect {
        x0: 0,
        y0: 0,
        x1: width as i32,
        y1: height as i32,
    };
    // §1.3 item 1.
    let initial_at = |[rx, ry]: [f64; 2], height: u32| match &around {
        Some(around) => around.initial([rx / 72.0, ry / 72.0], height),
        None => [
            (rx / 72.0) as f32,
            0.0,
            0.0,
            (-ry / 72.0) as f32,
            0.0,
            height as f32,
        ],
    };
    let initial = initial_at([rx, ry], height);
    // The target media: the page box sides before a canvas match; a canvas (`Fixed`, `Fit`) is known
    // media itself, its sides and its raster matrix.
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
    // Fitting: the rotation R′ instead of `/Rotate`, the box after it — Pw′ × Ph′; s = min(Cw/Pw′,
    // Ch/Ph′), the translation ((Cw − s·Pw′)/2, (Ch − s·Ph′)/2) pt. The matrix 'scale ×
    // translation × initial' — `base`; from it and Pw′ × Ph′ — the default clip.
    let placed = |initial: [f32; 6]| match options.media {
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
        // A translated page: the page moves on the medium, before the `/Rotate` turn, by the
        // same rule as the centring of `Fit`.
        _ => match options.translate {
            Some([tx, ty]) => (translate(initial, tx, ty), rotate, w, h),
            None => (initial, rotate, w, h),
        },
    };
    // §1.3 item 2: the page rotation.
    let turned = |(base, rotate, w, h): ([f32; 6], u16, f64, f64)| match rotate {
        90 => turn(translate(base, 0.0, h), -1),
        180 => turn(translate(base, w, h), 2),
        270 => turn(translate(base, w, 0.0), 1),
        _ => base,
    };
    let rotated = turned(placed(initial));
    // The clips are those of the finished picture, times k: gs clips on whole pixels of it.
    //
    let fine_initial = initial_at([rx / k, ry / k], down);
    let fine = placed(fine_initial);
    // §1.3 item 3, §1.6: the CropBox clip when the page box is MediaBox. The rectangle — CropBox
    // minus the origin of the normalized MediaBox, both without `/UserUnit`, then × UserUnit
    // (at UserUnit 2 and 2.5, with the MediaBox origin not at zero and with `/Rotate 90` — so).
    // Without `crop_clip` the CropBox is not read: nothing is told of its numbers.
    //
    let mut crop = None;
    if from_media && !page_space && options.crop_clip {
        let read = page.gs_box(BoxKind::Crop)?;
        warnings.extend(read.warnings);
        if let Some(c) = read.value {
            let c = normalized(c.corners);
            let o = normalized(media.corners);
            // The slanted clip of a turned page is made on the raster.
            let (matrix, times) = match &around {
                Some(_) => (rotated, 1),
                None => (turned(fine), options.output_pixel),
            };
            crop = Some(Crop {
                matrix,
                times,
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
    let (clip, widened) = if page_space || around.is_some() {
        let whole = PixelRect {
            x0: 0,
            y0: 0,
            x1: i32::try_from(width).unwrap_or(i32::MAX),
            y1: i32::try_from(height).unwrap_or(i32::MAX),
        };
        (whole, false)
    } else {
        // The canvas (fitting and fixed) — outward: the pixel that the box touches (gs measurement:
        // edges at fractional pixels).
        let canvas = matches!(options.media, Media::Fit { .. } | Media::Fixed { .. });
        // A translated page: the moved box clips outward; on `Page` and `Paper` the raster's own
        // clip of the untranslated page stays as well.
        //
        //
        // Outward on `Page` and `Paper` too, but in the gs mode. ISO 32000-2 10.7.4: a clip holds
        // the pixels that a fill of it would paint, every one it touches; to the nearest pixel, as
        // in gs, a page of k + ½ pixels loses the row at its top.
        let (base, _, w, h) = fine;
        let clip = |nearest: bool| {
            let moves = options.translate.is_some();
            let moved = default_clip(&base, w, h, across, down, !nearest || canvas || moves);
            if moves && !canvas {
                moved.intersect(&default_clip(&fine_initial, w, h, across, down, !nearest))
            } else {
                moved
            }
        };
        let own = clip(options.gs_mode);
        let widened = !options.gs_mode && own != clip(true);
        (finer(own, options.output_pixel), widened)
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
            widened,
            crop,
            picture,
            turned: around.map(|_| Crop {
                matrix: initial,
                rect: [0.0, 0.0, w, h],
                times: 1,
            }),
        },
        warnings,
    })
}

/// The box about a page of w × h pt, as seen, turned by [`Options::turn`]: in points, x to the
/// right and y up, (x, y) goes to (x·cos + y·sin, −x·sin + y·cos).
struct Around {
    sin: f64,
    cos: f64,
    /// How far the page lies left of its lower left corner and below it, pt.
    left: f64,
    below: f64,
    width: f64,
    height: f64,
}

impl Around {
    /// None at 0 (−0.0 too): an upright page has no such box.
    fn new(turn: f64, w: f64, h: f64) -> Option<Around> {
        if turn == 0.0 {
            return None;
        }
        // From `libm`: the same bits on every platform.
        let (sin, cos) = libm::sincos(turn.to_radians());
        Some(Around {
            sin,
            cos,
            left: (-h * sin).max(0.0),
            below: (w * sin).max(0.0),
            width: w * cos + h * sin.abs(),
            height: w * sin.abs() + h * cos,
        })
    }

    /// The initial matrix at `sx` and `sy` pixels a point: the lower left corner of the box is that
    /// of a raster of `height` rows. The turn stands before the scales, so unequal ones do not shear
    /// the page.
    fn initial(&self, [sx, sy]: [f64; 2], height: u32) -> [f32; 6] {
        [
            (self.cos * sx) as f32,
            (self.sin * sy) as f32,
            (self.sin * sx) as f32,
            (-self.cos * sy) as f32,
            (self.left * sx) as f32,
            (f64::from(height) - self.below * sy) as f32,
        ]
    }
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
/// `fixed` with the fraction dropped toward zero, then to the nearest whole pixel (a half up), as gs
/// has it; `outward` — the start down, the end up (ISO 32000-2 10.7.4; in gs a canvas); within the
/// raster.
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

    /// ISO 32000-2 10.7.4: the clip of a page of k + ½ pixels holds the row the page covers by half
    /// at its top (A02: 100.5 pt at 72 ppi), on the finished picture and on a raster averaged by 4,
    /// and so does a translated page's own clip. The gs mode leaves the row out.
    ///
    #[test]
    fn half_pixel_height_keeps_row_zero() {
        let doc = one_page("0 0 100 100.5", "");
        let page = doc.page(1).unwrap().unwrap();
        for translate in [None, Some([0.25, 0.25])] {
            for k in [1u8, 4] {
                let top = |gs_mode: bool| {
                    let mut options = Options::new(72 * u32::from(k));
                    options.output_pixel = k;
                    options.gs_mode = gs_mode;
                    options.translate = translate;
                    let layout = layout(&page, &options).unwrap().value;
                    let rows = (layout.clip.y1, layout.widened);
                    assert_eq!(rows, (101 * i32::from(k), !gs_mode), "{translate:?} {k}");
                    layout.clip.y0
                };
                assert_eq!(top(false), 0, "{translate:?} {k}");
                assert_eq!(top(true), i32::from(k), "{translate:?} {k}, gs mode");
            }
        }
    }

    /// A one-page file with `/MediaBox [media]` and `entry` in its page.
    fn one_page(media: &str, entry: &str) -> ifpdf_model::Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for object in [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [{media}] {entry} >>"),
        ] {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{object}\nendobj\n", offsets.len()).bytes());
        }
        let xref = out.len();
        out.extend(b"xref\n0 4\n0000000000 65535 f\r\n");
        for offset in offsets {
            out.extend(format!("{offset:010} 00000 n\r\n").bytes());
        }
        out.extend(format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF").bytes());
        let limits = ifpdf_model::Limits::default();
        let bytes = ifpdf_model::Bytes::from(out);
        ifpdf_model::Document::open(bytes, &limits).unwrap()
    }

    /// The size, the `device` matrix and the notes `pdf.by_standard` of a one-page file at 72 ppi.
    fn boxed(
        media: &str,
        entry: &str,
        page_box: BoxKind,
        gs_mode: bool,
    ) -> ([u32; 2], [f64; 6], Vec<String>) {
        let doc = one_page(media, entry);
        let mut options = Options::new(72);
        options.page_box = page_box;
        options.gs_mode = gs_mode;
        let read = geometry(&doc.page(1).unwrap().unwrap(), &options).unwrap();
        let notes = read.warnings.into_iter();
        let notes = notes.filter(|w| w.code == ifpdf_content::BY_STANDARD);
        let found = read.value;
        (
            [found.width, found.height],
            found.device,
            notes.map(|w| w.text).collect(),
        )
    }

    /// The raster that is averaged by 4, its clip and its matrices are those of the finished picture
    /// times 4, exactly: a factor of 4 loses nothing in `f32`. 40.5 and 30.5 pt end inside a pixel
    /// at 72 ppi; the branches of [`layout`] by the medium, and the matrix of the CropBox by
    /// `/Rotate`.
    #[test]
    fn averaged_raster_is_the_picture_times_k() {
        let canvas = [50.25, 40.25];
        let [width, height] = canvas;
        let rows = [
            (Media::Page, None),
            (Media::Page, Some([0.6, -0.6])),
            (Media::Fixed { width, height }, None),
            (Media::Fit { width, height }, None),
        ];
        for entry in ["", "/Rotate 90 "] {
            let entry = format!("{entry}/CropBox [3.3 2.6 35.4 27.7]");
            let doc = one_page("0 0 40.5 30.5", &entry);
            let page = doc.page(1).unwrap().unwrap();
            for (media, translate) in rows {
                let at = |ppi: u32, k: u8| {
                    let mut options = Options::new(ppi);
                    options.media = media;
                    options.translate = translate;
                    options.output_pixel = k;
                    layout(&page, &options).unwrap().value
                };
                let (small, large) = (at(72, 1), at(288, 4));
                let row = format!("{entry} {media:?} {translate:?}");
                let (a, b) = (&small.geometry, &large.geometry);
                assert_eq!([b.width, b.height], [a.width * 4, a.height * 4], "{row}");
                assert_eq!(b.default, a.default.map(|v| v * 4.0), "{row}");
                assert_eq!(b.device, a.device.map(|v| v * 4.0), "{row}");
                assert_eq!(large.clip, finer(small.clip, 4), "{row}");
                assert_eq!(large.picture, finer(small.picture, 4), "{row}");
                let crop = |layout: &Layout| {
                    let crop = layout.crop.expect("the CropBox");
                    (crop.matrix, crop.rect)
                };
                assert_eq!(crop(&large), crop(&small), "{row}");
            }
        }
    }

    /// The raster and the matrices of a turned page box, measured at its four corners. The sides
    /// are the formulas of [`Options::turn`] by hand, at unequal resolutions; at 0 and −0 the page
    /// is upright, and the refusals.
    #[test]
    fn turned_box() {
        let doc = one_page("0 0 144.3 108.3", "");
        let page = doc.page(1).unwrap().unwrap();
        let (w, h) = (144.3, 108.3);
        let (sx, sy) = (300.0 / 72.0, 150.0 / 72.0);
        let near = |a: f64, b: f64| (a - b).abs() <= 0.01;
        let options = |turn: f64, k: u8| {
            let mut options = Options::new(72);
            options.resolution = Some([300.0, 150.0]);
            options.output_pixel = k;
            options.turn = turn;
            options
        };
        let read = |turn, k| geometry(&page, &options(turn, k)).unwrap().value;
        let rows = [
            (0.3, 1, [604, 227]),
            (0.3, 4, [604, 228]),
            (-0.3, 1, [604, 227]),
            (-0.3, 4, [604, 228]),
            (45.0, 1, [744, 372]),
            (45.0, 4, [744, 372]),
        ];
        for (turn, k, size) in rows {
            let row = format!("{turn} degrees, k {k}");
            let found = read(turn, k);
            assert_eq!([found.width, found.height], size, "{row}");
            let m = found.device;
            let corners = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
            let at = |axis: usize| {
                corners.map(|[x, y]: [f64; 2]| x * m[axis] + y * m[axis + 2] + m[axis + 4])
            };
            let least = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
            let greatest = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
            let (x, y) = (at(0), at(1));
            assert!(near(least(x), 0.0), "{row}: x {x:?}");
            assert!(near(greatest(y), f64::from(size[1])), "{row}: y {y:?}");
            let (sin, cos) = turn.to_radians().sin_cos();
            let across = (w * cos + h * sin.abs()) * sx;
            let down = (w * sin.abs() + h * cos) * sy;
            assert!(near(greatest(x) - least(x), across), "{row}: x {x:?}");
            assert!(near(greatest(y) - least(y), down), "{row}: y {y:?}");
            // Clockwise as seen, the right end of the lower side sinks.
            assert_eq!(y[1] > y[0], turn > 0.0, "{row}: y {y:?}");
            let media = found.media.expect("the target media");
            assert_eq!(media.size, read(0.0, k).media.unwrap().size, "{row}");
            assert_eq!(media.device, found.default, "{row}");
        }
        let mut upright = options(0.0, 1);
        assert_eq!(read(-0.0, 1), read(0.0, 1));
        assert_eq!(
            read(0.0, 1).default,
            [sx, 0.0, 0.0, -sy, 0.0, 226.0].map(|v| f64::from(v as f32))
        );
        type Set = fn(&mut Options);
        let with: [Set; 4] = [
            |o| o.translate = Some([1.0, 0.0]),
            |o| {
                o.resolution = None;
                o.page_space = true;
            },
            |o| {
                o.media = Media::Paper {
                    width: 200.0,
                    height: 200.0,
                }
            },
            |o| {
                o.media = Media::Fixed {
                    width: 200.0,
                    height: 200.0,
                }
            },
        ];
        for set in with {
            let mut options = options(0.0, 1);
            set(&mut options);
            geometry(&page, &options).expect("without a turn");
            options.turn = 0.3;
            let error = geometry(&page, &options).expect_err("with a turn");
            assert_eq!(error.code(), "render.options", "{error}");
        }
        for turn in [f64::NAN, f64::INFINITY, 45.1, -45.1] {
            upright.turn = turn;
            let error = geometry(&page, &upright).expect_err("the angle");
            assert_eq!(error.code(), "render.options", "{error}");
        }
    }

    /// `crop_clip` lifts the clip of a raster of the MediaBox, also where the page lacks the
    /// named box, and never chooses the raster. With it off that CropBox is not read: a number
    /// past the reading limit of gs is not told of.
    #[test]
    fn crop_clip_lifts_the_clip_alone() {
        let plain = "/CropBox [15 9 80 70]";
        let far = "/CropBox [10 10 4294967296 90]";
        // The box asked for, the page's entry, the clip by default, `pdf.gs_limit` by default.
        let rows = [
            (BoxKind::Media, plain, true, 0),
            (BoxKind::Trim, plain, true, 0),
            (BoxKind::Crop, plain, false, 0),
            (BoxKind::Media, far, true, 1),
        ];
        for (kind, entry, clipped, limits) in rows {
            let doc = one_page("0 0 100 100", entry);
            let page = doc.page(1).unwrap().unwrap();
            let read = |crop_clip| {
                let mut options = Options::new(72);
                options.page_box = kind;
                options.crop_clip = crop_clip;
                let read = layout(&page, &options).unwrap();
                let told = read.warnings.iter().filter(|w| w.code == "pdf.gs_limit");
                (read.value.crop.is_some(), told.count(), read.value.geometry)
            };
            let (on, off) = (read(true), read(false));
            let row = format!("{kind:?} {entry}");
            assert_eq!((on.0, on.1), (clipped, limits), "{row}: by default");
            assert_eq!((off.0, off.1), (false, 0), "{row}: without the clip");
            assert_eq!(on.2.beyond_gs, limits > 0, "{row}: by default");
            assert!(!off.2.beyond_gs, "{row}: without the clip");
            let same = Geometry {
                beyond_gs: on.2.beyond_gs,
                ..off.2
            };
            assert_eq!(on.2, same, "{row}: the geometry");
        }
    }

    /// The note is there exactly where the two differ. Sizes and origins of the gs mode: by that
    /// formula, which the raster of gs confirms.
    ///
    ///
    #[test]
    fn inverted_boxes_take_their_corners_in_order() {
        let (crop, trim) = (BoxKind::Crop, BoxKind::Trim);
        let wide = "0 0 200 100";
        // MediaBox, key, kind, the box inverted and in order, the size and the lower left corner
        // of the box gs takes.
        type Row<'a> = (
            &'a str,
            &'a str,
            BoxKind,
            &'a str,
            &'a str,
            [u32; 2],
            [f64; 2],
        );
        let rows: [Row; 5] = [
            (
                wide,
                "CropBox",
                crop,
                "250 10 50 90",
                "50 10 250 90",
                [200, 80],
                [50.0, 10.0],
            ),
            (
                wide,
                "CropBox",
                crop,
                "250 -50 50 150",
                "50 -50 250 150",
                [200, 100],
                [50.0, 0.0],
            ),
            (
                wide,
                "CropBox",
                crop,
                "150 10 50 90",
                "50 10 150 90",
                [100, 80],
                [50.0, 10.0],
            ),
            (
                wide,
                "TrimBox",
                trim,
                "250 10 50 90",
                "50 10 250 90",
                [200, 80],
                [50.0, 10.0],
            ),
            (
                "0 0 100 100",
                "CropBox",
                crop,
                "90 10 -50 90",
                "-50 10 90 90",
                [140, 80],
                [-50.0, 10.0],
            ),
        ];
        for (media, key, kind, inverted, ordered, size, [x, y]) in rows {
            let entry = |corners: &str| format!("/{key} [{corners}]");
            let own = boxed(media, &entry(inverted), kind, false);
            let twin = boxed(media, &entry(ordered), kind, false);
            assert_eq!((own.0, own.1), (twin.0, twin.1), "{inverted}");
            assert_eq!(twin.2, [""; 0], "{ordered}: a note");

            let gs = boxed(media, &entry(inverted), kind, true);
            let place = [1.0, 0.0, 0.0, -1.0, -x, f64::from(size[1]) + y];
            assert_eq!((gs.0, gs.1), (size, place), "{inverted}: the gs mode");
            assert_eq!(gs.2, [""; 0], "{inverted}: a note in the gs mode");

            let differ = (own.0, own.1) != (gs.0, gs.1);
            assert_eq!(own.2.len(), usize::from(differ), "{inverted}: {:?}", own.2);
            assert!(own.2.iter().all(|note| note.contains(key)), "{:?}", own.2);
        }
    }
}
