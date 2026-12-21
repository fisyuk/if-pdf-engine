//! The answer of the render device to [`ifpdf_content::Sink::marked`] (S1-171 P2,
//! `docs/tasks/S1-171/design.md` "Text piece: model → run", step 2): the box that glyph images
//! mark in the space of [`ifpdf_content::MARK_PPI`], drawn by the device's own glyph placement
//! (`Fonts::glyph`, a bitmap at an integer origin or an outline).
use std::sync::Arc;

use ifpdf_content::{Font, Glyph};
use ifpdf_font::{GlyphBitmap, GlyphImage, Seg};
use ifpdf_raster::Work;

use crate::Error;

/// The fonts of the marked-box query: its own font memory, made at the first query (a page
/// without the text of own appearances never makes it).
pub(crate) struct Marks<'d> {
    doc: &'d ifpdf_model::Document,
    library: Option<&'d ifpdf_font::Library>,
    limits: ifpdf_font::Limits,
    fonts: Option<ifpdf_font::Fonts<'d, 'd>>,
}

impl<'d> Marks<'d> {
    pub(crate) fn new(
        doc: &'d ifpdf_model::Document,
        library: Option<&'d ifpdf_font::Library>,
        limits: ifpdf_font::Limits,
    ) -> Marks<'d> {
        Marks {
            doc,
            library,
            limits,
            fonts: None,
        }
    }

    /// The font memory, made at the first call: `None` without a library or on a refusal.
    fn fonts(&mut self) -> Option<&mut ifpdf_font::Fonts<'d, 'd>> {
        if self.fonts.is_none() {
            let library = self.library?;
            self.fonts = ifpdf_font::Fonts::new(self.doc, library, &self.limits).ok();
        }
        self.fonts.as_mut()
    }

    /// The answer of one glyph of the gauge, its outline filled under `limits` (the remainder of
    /// the page's work and memory); the work of that fill goes back for the page's count.
    fn glyph(
        &mut self,
        font: &Arc<Font>,
        glyph: &Glyph,
        limits: &ifpdf_raster::Limits,
    ) -> Result<(Mark, Work), ifpdf_raster::Error> {
        let (Some(fonts), Some(gs)) = (self.fonts(), glyph.gs) else {
            return Ok((Mark::Unknown, Work::default()));
        };
        let res = ifpdf_font::Resolution([ifpdf_content::MARK_PPI; 2]);
        let Ok(image) = fonts.glyph(font, glyph.code, gs.matrix, res) else {
            return Ok((Mark::Unknown, Work::default()));
        };
        let [ox, oy] = gs.origin.map(|c| c.saturating_add(128) >> 8);
        Ok(match &image {
            GlyphImage::Empty => (Mark::Empty, Work::default()),
            GlyphImage::Bitmap(b) => (
                bitmap_box(b, ox, oy).map_or(Mark::Empty, Mark::Box),
                Work::default(),
            ),
            GlyphImage::Outline(segments) => {
                let flatness = super::text::char_flatness(gs.matrix, 1.0);
                outline_pixels(segments, ox, oy, flatness, limits)?
            }
        })
    }
}

/// The answer of one glyph to the gauge.
enum Mark {
    /// The box the glyph marks, `[x0, y0, x1, y1]` in pixels of the measuring space.
    Box([f64; 4]),
    /// The glyph marks nothing.
    Empty,
    /// No library, a font refusal, or a glyph without a position.
    Unknown,
    /// An outline whose frame exceeds [`FRAME_MAX`]: not measured.
    Refused,
}

/// The largest side of the frame an outline glyph is filled in, in pixels of
/// [`ifpdf_content::MARK_PPI`]: two ems at the largest size the run draws
/// ([`ifpdf_model::OWN_TEXT_MAP_FONT_SIZES`], 97 pt; brief S1-179 P1, coordinator decision P1 (2)).
/// The "Hy" of every map face measured lies within one em at that size (h 86.65 of Helvetica at
/// 97, measure `s1179_p1`); a larger outline comes only from a broken font matrix, size or `Tz`.
const FRAME_MAX: f64 =
    2.0 * ifpdf_model::OWN_TEXT_MAP_FONT_SIZES[1] * ifpdf_content::MARK_PPI / 72.0;

/// The box of an outline whose frame exceeds [`FRAME_MAX`] (coordinator decision P1 (2)): an
/// unbounded box, which the run reads as a refused gauge (*not drawn here*).
pub(crate) const REFUSED: [f64; 4] = [
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
    f64::INFINITY,
    f64::INFINITY,
];

/// The device's answer to [`ifpdf_content::Sink::marked`]: the union of the boxes the glyphs mark,
/// `[x0, y0, x1, y1]` in pixels of the measuring space. Each outline is filled under the page's
/// raster limits and its work added to the page's count, as the device's own glyph fill does; a
/// limit is a page error (the run stops at the next event) and `None`. `None` also: no library, a
/// font refusal, a glyph without a position, or nothing marked; [`REFUSED`]: an outline too large
/// to measure.
pub(super) fn marked<'d>(
    device: &mut impl Meter<'d>,
    font: &Arc<Font>,
    glyphs: &[Glyph],
) -> Option<[f64; 4]> {
    let mut union: Option<[f64; 4]> = None;
    for glyph in glyphs {
        let limits = device.raster_limits();
        let (mark, work) = match device.marks().glyph(font, glyph, &limits) {
            Ok(found) => found,
            Err(error) => {
                let error = device.raster_error(error);
                device.fail(error);
                return None;
            }
        };
        if let Err(error) = device.account(&work) {
            device.fail(error);
            return None;
        }
        let [x0, y0, x1, y1] = match mark {
            Mark::Box(found) => found,
            Mark::Empty => continue,
            Mark::Unknown => return None,
            Mark::Refused => return Some(REFUSED),
        };
        union = Some(match union {
            None => [x0, y0, x1, y1],
            Some(u) => [u[0].min(x0), u[1].min(y0), u[2].max(x1), u[3].max(y1)],
        });
    }
    union
}

/// What [`marked`] needs of its caller: the page's device, or a [`Gauge`] with no page raster.
pub(super) trait Meter<'d> {
    fn marks(&mut self) -> &mut Marks<'d>;
    /// The raster limits left for one fill.
    fn raster_limits(&self) -> ifpdf_raster::Limits;
    /// A rasterizer refusal in the caller's numbers.
    fn raster_error(&self, error: ifpdf_raster::Error) -> Error;
    /// The work of a fill added to the caller's count.
    fn account(&mut self, work: &Work) -> Result<(), Error>;
    /// A limit reached: the caller keeps the first.
    fn fail(&mut self, error: Error);
}

/// The font library of a [`Gauge`] (brief S1-179 P2, D10): made once by the caller of the
/// flattening, which holds it while the document changes; [`GaugeFonts::gauge`] makes the sink for
/// the document the census reads.
pub struct GaugeFonts {
    library: ifpdf_font::Library,
    fonts: ifpdf_font::Limits,
    limits: crate::Limits,
}

impl GaugeFonts {
    /// The library under the font limits of `options`; the gauge's raster limits are
    /// `options.limits`, as the device's.
    pub fn new(options: &crate::Options) -> Result<GaugeFonts, Error> {
        let fonts = options.fonts.limits();
        let library = ifpdf_font::Library::new(&fonts.freetype).map_err(|e| {
            Error::Pdf(ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Unsupported,
                format!("gauge fonts: {e}"),
            ))
        })?;
        Ok(GaugeFonts {
            library,
            fonts,
            limits: options.limits,
        })
    }

    /// The gauge of `doc`'s fonts.
    pub fn gauge<'d>(&'d self, doc: &'d ifpdf_model::Document) -> Gauge<'d> {
        Gauge {
            marks: Marks::new(doc, Some(&self.library), self.fonts.clone()),
            limits: self.limits,
            work: 0,
            error: None,
        }
    }
}

/// The glyph gauge of own appearance text without a page raster (brief S1-179 P2, D10): a
/// [`ifpdf_content::Sink`] that answers [`ifpdf_content::Sink::marked`] and the program widths
/// ([`ifpdf_content::Sink::width`]) as the render device does, with the device's raster limits;
/// the work of its fills is counted over its life against [`crate::Limits::work`]. After a limit or
/// a font error every box it answers is unbounded (a refused gauge), so the text is *not drawn here*. Every other
/// event has the default answer.
pub struct Gauge<'d> {
    marks: Marks<'d>,
    limits: crate::Limits,
    work: u64,
    error: Option<Error>,
}

impl Gauge<'_> {
    /// The first limit or font error the gauge met.
    pub fn error(&self) -> Option<&Error> {
        self.error.as_ref()
    }
}

impl<'d> Meter<'d> for Gauge<'d> {
    fn marks(&mut self) -> &mut Marks<'d> {
        &mut self.marks
    }

    fn raster_limits(&self) -> ifpdf_raster::Limits {
        ifpdf_raster::Limits {
            edges: self.limits.edges,
            records: self.limits.records,
            work: self.limits.work.saturating_sub(self.work),
            memory: self.limits.memory,
        }
    }

    fn raster_error(&self, error: ifpdf_raster::Error) -> Error {
        let ifpdf_raster::Error::Limit { what, need, limit } = error;
        match what {
            "work" => Error::Limit {
                what,
                need: self.work.saturating_add(need),
                limit: self.limits.work,
            },
            _ => Error::Limit { what, need, limit },
        }
    }

    fn account(&mut self, work: &Work) -> Result<(), Error> {
        self.work = self.work.saturating_add(work.total());
        if self.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.work,
                limit: self.limits.work,
            });
        }
        Ok(())
    }

    fn fail(&mut self, error: Error) {
        self.error.get_or_insert(error);
    }
}

impl ifpdf_content::Sink for Gauge<'_> {
    fn omitted(&mut self, _: ifpdf_model::Omitted) {}

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        let fonts = self.marks.fonts()?;
        match fonts.metrics(font, code) {
            Ok(metrics) => Some(metrics.advance),
            Err(ifpdf_font::Refusal::Pdf(_)) if hidden => None,
            Err(ifpdf_font::Refusal::Limit { limit, .. }) => {
                self.fail(Error::Limit {
                    what: "font_gauge",
                    need: limit.saturating_add(1),
                    limit,
                });
                None
            }
            Err(ifpdf_font::Refusal::Pdf(error)) => {
                self.fail(Error::Pdf(error));
                None
            }
            Err(_) => None,
        }
    }

    fn marked(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Option<[f64; 4]> {
        if self.error.is_some() {
            return Some(REFUSED);
        }
        let found = marked(self, font, glyphs);
        if self.error.is_some() {
            return Some(REFUSED);
        }
        found
    }
}

/// The box of the set pixels of a bitmap at the integer origin (ox, oy), as the device places it
/// (`device/text.rs`: an uncached glyph shifts the edge n ≤ −1 by +1).
fn bitmap_box(b: &GlyphBitmap, ox: i64, oy: i64) -> Option<[f64; 4]> {
    let quirk = |n: i64| if !b.cached && n <= -1 { n + 1 } else { n };
    let left = quirk(ox + i64::from(b.x));
    let top = quirk(oy + i64::from(b.y));
    let (mut c0, mut r0, mut c1, mut r1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for row in 0..b.rows {
        let start = (row as usize).checked_mul(b.pitch as usize)?;
        let line = b.bits.get(start..start.checked_add(b.pitch as usize)?)?;
        for column in 0..b.width {
            let byte = line.get((column / 8) as usize)?;
            if byte & (0x80 >> (column % 8)) != 0 {
                c0 = c0.min(column);
                c1 = c1.max(column + 1);
                r0 = r0.min(row);
                r1 = r1.max(row + 1);
            }
        }
    }
    if c0 == u32::MAX {
        return None;
    }
    Some([
        (left + i64::from(c0)) as f64,
        (top + i64::from(r0)) as f64,
        (left + i64::from(c1)) as f64,
        (top + i64::from(r1)) as f64,
    ])
}

/// The box an outline glyph marks (brief S1-179 P1, step 4, rule 1): the box of the pixels the
/// device's own outline fill marks (`device/text.rs`: the device path, the nonzero rule, pixel
/// centres, the glyph flatness at the initial flatness 1.0 of the graphics state, ISO 32000-2
/// Table 52), its top edge at the centre of its top pixel row. The fill runs under `limits` in a
/// frame of the outline's box; a frame wider or taller than [`FRAME_MAX`] is not filled.
fn outline_pixels(
    segments: &[Seg],
    ox: i64,
    oy: i64,
    flatness: f64,
    limits: &ifpdf_raster::Limits,
) -> Result<(Mark, Work), ifpdf_raster::Error> {
    let Some([x0, y0, x1, y1]) = outline_box(segments, ox, oy) else {
        return Ok((Mark::Empty, Work::default()));
    };
    let frame = ifpdf_raster::Frame {
        x0: x0.floor() - 2.0,
        y0: y0.floor() - 2.0,
        x1: x1.ceil() + 2.0,
        y1: y1.ceil() + 2.0,
    };
    let fits = |side: f64| side.is_finite() && side <= FRAME_MAX;
    if !fits(frame.x1 - frame.x0) || !fits(frame.y1 - frame.y0) {
        return Ok((Mark::Refused, Work::default()));
    }
    let to_pixel = |v: f64| v.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    let clip = ifpdf_raster::Area::Rect(ifpdf_raster::PixelRect {
        x0: to_pixel(frame.x0),
        y0: to_pixel(frame.y0),
        x1: to_pixel(frame.x1),
        y1: to_pixel(frame.y1),
    });
    let mut path = ifpdf_raster::Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    super::text::device_path(
        segments,
        [ox.saturating_mul(256), oy.saturating_mul(256)],
        &mut path,
    );
    let fill = ifpdf_raster::Fill {
        rule: ifpdf_raster::Rule::NonZero,
        coverage: ifpdf_raster::Coverage::Center,
        variant: ifpdf_raster::Variant::Opaque,
        flatness,
        clip: &clip,
        frame: &frame,
        limits,
    };
    let (runs, work) = ifpdf_raster::fill(&path, &fill)?;
    let mark = runs.bounds().map_or(Mark::Empty, |marked| {
        Mark::Box([
            f64::from(marked.x0),
            f64::from(marked.y0) + 0.5,
            f64::from(marked.x1),
            f64::from(marked.y1),
        ])
    });
    Ok((mark, work))
}

/// The box of an outline (24.8, relative to the integer origin (ox, oy)): its end points and the
/// extremes of its curves.
fn outline_box(segments: &[Seg], ox: i64, oy: i64) -> Option<[f64; 4]> {
    let mut union: Option<[f64; 4]> = None;
    let mut add = |x: f64, y: f64| {
        union = Some(match union {
            None => [x, y, x, y],
            Some(u) => [u[0].min(x), u[1].min(y), u[2].max(x), u[3].max(y)],
        });
    };
    let mut current = [0.0f64; 2];
    let point = |p: &[i64; 2]| [p[0] as f64, p[1] as f64];
    for segment in segments {
        match segment {
            Seg::Move(p) | Seg::Line(p) => {
                current = point(p);
                add(current[0], current[1]);
            }
            Seg::Cubic(a, b, c) => {
                let ([x1, y1], [x2, y2], [x3, y3]) = (point(a), point(b), point(c));
                let [x0, y0] = current;
                add(x3, y3);
                let xs = extremes(x0, x1, x2, x3);
                let ys = extremes(y0, y1, y2, y3);
                for t in xs.into_iter().chain(ys).flatten() {
                    add(cubic(x0, x1, x2, x3, t), cubic(y0, y1, y2, y3, t));
                }
                current = [x3, y3];
            }
        }
    }
    let [x0, y0, x1, y1] = union?;
    let at = |v: f64, o: i64| v / 256.0 + o as f64;
    Some([at(x0, ox), at(y0, oy), at(x1, ox), at(y1, oy)])
}

/// The value at `t` of the cubic with the coefficients p0…p3.
fn cubic(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
}

/// The parameters in (0, 1) where the cubic p0…p3 has a zero derivative.
fn extremes(p0: f64, p1: f64, p2: f64, p3: f64) -> [Option<f64>; 2] {
    // B'(t)/3 = a t² + b t + c.
    let a = -p0 + 3.0 * p1 - 3.0 * p2 + p3;
    let b = 2.0 * (p0 - 2.0 * p1 + p2);
    let c = p1 - p0;
    let inside = |t: f64| (t > 0.0 && t < 1.0).then_some(t);
    if a.abs() < 1e-12 {
        return [(b.abs() > 1e-12).then(|| -c / b).and_then(inside), None];
    }
    let d = b * b - 4.0 * a * c;
    if d < 0.0 {
        return [None, None];
    }
    let r = d.sqrt();
    [inside((-b + r) / (2.0 * a)), inside((-b - r) / (2.0 * a))]
}
