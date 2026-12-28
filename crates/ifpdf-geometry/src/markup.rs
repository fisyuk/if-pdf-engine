//! Where a page with the comments of a viewer differs from the page without them.
use std::sync::Arc;

use ifpdf_content::compositor::{content_composes, signs};
use ifpdf_content::{Flow, Font, Glyph, Interpreter, Operator, Paint, PaintKind, Scope, Sink};
use ifpdf_model::{AnnotationChoice, Appearance, Document, Page};

use crate::store::{quad_box, rect_quad};
use crate::walk::{EMPTY, Walk};
use crate::{Error, Kind, Options, unready};

/// How far own text may stand from its place in the render for the height or the width it is placed
/// by, in pixels of [`ifpdf_content::MARK_PPI`]: the device measures the pixels of a glyph,
/// [`Walk::marks`] its outline. Measured on 12 fonts, 4 to 97 pt: the height differs by under 4
/// pixels, the width by under 6, and a caption moves by half of it. Above
/// [`ifpdf_content::MARK_SIZE`] the height is that of this size scaled, and its error with it.
///
pub(crate) const MARK_ERROR: f64 = 6.0;

/// The answer of [`markup_on_screen`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum MarkupArea {
    /// Boxes `[x0, y0, x1, y1]` in default user space, one for each markup annotation that is
    /// drawn, in the order of `/Annots`; empty when none paints anything.
    Boxes(Vec<[f64; 4]>),
    /// The whole page.
    Page,
}

/// Where the page with its comments on the screen ([`AnnotationChoice::MarkupOnScreen`]) differs
/// from the page without them ([`AnnotationChoice::WithoutMarkup`]): what a viewer that switches
/// between the two draws again.
///
/// The contract. Two renders whose options differ only in these two choices, of continuous tone,
/// with `Options::keys` left at the default, have equal samples in every pixel that lies outside all
/// boxes of [`MarkupArea::Boxes`], each box grown by two output pixels per side: one for the rule
/// that a touched pixel is painted, one for the least width of a stroke. A halftone made from the
/// raster by error diffusion is outside the contract. Layers are not looked at: the box of a comment
/// that a layer hides is only superfluous, and the answer holds for every [`crate::LayerChoice`].
///
/// [`MarkupArea::Page`] is the answer when a comment changes the page beyond its own place: its
/// drawing alone makes the page a composed one, or it paints a spot colourant, which can add a plane
/// to the page. It is also the answer when what a comment paints has no bounds here, and for a
/// document read by the stop variant of gs.
///
/// An error says nothing about the area: the caller then draws the whole page. A comment too
/// broken to draw is one, as the render of the page with it refuses too.
///
/// `options.annotations`, `options.layers` and `options.marked` are not read; the limits and the
/// cancel are. The work does not depend on the length of the page content.
///
/// ```no_run
/// # fn run(doc: &ifpdf_model::Document, page: &ifpdf_model::Page<'_>) {
/// use ifpdf_geometry::{MarkupArea, Options, markup_on_screen};
///
/// match markup_on_screen(doc, page, &Options::default()) {
///     // Draw the tiles that touch a box, grown by two pixels.
///     Ok(MarkupArea::Boxes(boxes)) => println!("{} boxes", boxes.len()),
///     // The whole page: `MarkupArea::Page`, or the area is not known.
///     _ => println!("the whole page"),
/// }
/// # }
/// ```
pub fn markup_on_screen(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
) -> Result<MarkupArea, Error> {
    let found = area(doc, page, options);
    if options.cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    found
}

fn area(doc: &Document, page: &Page<'_>, options: &Options) -> Result<MarkupArea, Error> {
    if doc.gs_stop() {
        return Ok(MarkupArea::Page);
    }
    let limits = ifpdf_font::Limits::default();
    let library = ifpdf_font::Library::new(&limits.freetype).map_err(|e| unready(&e))?;
    let fonts = ifpdf_font::Fonts::new(doc, &library, &limits).map_err(|e| unready(&e))?;
    let content = options.limits.content;
    let mut interpreter = Interpreter::with_layers(
        doc,
        doc.layers_ignored(),
        ifpdf_content::Options {
            limits: content,
            annotations: AnnotationChoice::MarkupOnScreen,
            ..ifpdf_content::Options::default()
        },
    );
    interpreter.set_gs_reading(true);
    interpreter.set_viewer_appearances(true);
    interpreter.set_cancel(options.cancel.clone());
    let mut own = options.clone();
    own.marked = false;
    let media = page.media_box();
    let media = [media.left, media.bottom, media.right, media.top];
    let mut comments = Comments {
        walk: Walk::new(doc, fonts, doc.layers_ignored(), &own, media),
        boxes: Vec::new(),
        open: None,
        unbounded: false,
    };
    let outcome = interpreter.markup(page, &mut comments);
    if let Some(error) = comments.walk.error.take() {
        return Err(error);
    }
    let outcome = outcome?;
    if comments.unbounded || comments.walk.unbounded() {
        return Ok(MarkupArea::Page);
    }
    // A plane more: `/All` of the page paints it too.
    if !outcome.inks.spots.is_empty() || !outcome.inks.dropped.is_empty() {
        return Ok(MarkupArea::Page);
    }
    if content_composes(&outcome.features) {
        let choice = AnnotationChoice::MarkupOnScreen;
        let walked = signs(doc, page, choice, false, &content).map_err(|over| Error::Limit {
            what: format!("the walk of the page resources: {}", over.what),
            need: over.need,
            limit: over.limit,
        })?;
        if !walked.found {
            return Ok(MarkupArea::Page);
        }
    }
    let boxes = comments.boxes.into_iter().map(|(_, found)| found);
    Ok(MarkupArea::Boxes(
        boxes
            .filter(|found| found[0] <= found[2] && found[1] <= found[3])
            .collect(),
    ))
}

/// An annotation under way.
#[derive(Clone, Copy)]
struct Open {
    /// It has an appearance stream: the clip of its `/BBox` bounds it, whatever it paints.
    stream: bool,
    /// The scopes open inside the annotation's own.
    depth: usize,
    /// The objects of the walk before it.
    from: usize,
    /// The shows of text so far, and how far any of them may lie from its place in the render.
    shows: u32,
    reach: f64,
}

/// The boxes of the annotations of a run: the clip of an appearance stream, and of an appearance the
/// engine makes the union of the bounds of what it paints.
struct Comments<'d, 'l> {
    walk: Walk<'d, 'l>,
    /// By the index in `/Annots`: the pieces of one own appearance are scopes of their own.
    boxes: Vec<(usize, [f64; 4])>,
    open: Option<Open>,
    unbounded: bool,
}

impl Comments<'_, '_> {
    /// Whether the walk takes the events: not those of an appearance stream.
    fn walks(&self) -> bool {
        self.open.is_none_or(|open| !open.stream)
    }

    fn grow(&mut self, by: [f64; 4]) {
        if let Some((_, found)) = self.boxes.last_mut() {
            *found = [
                found[0].min(by[0]),
                found[1].min(by[1]),
                found[2].max(by[2]),
                found[3].max(by[3]),
            ];
        }
    }
}

impl Sink for Comments<'_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}

    fn draws_broken_cmaps(&self) -> bool {
        self.walk.draws_broken_cmaps()
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        if !self.walks() {
            return Flow::Continue;
        }
        self.walk.operator(op)
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if !self.walks() {
            return Flow::Continue;
        }
        // The lines of an own text stand one measured height below the other, so the error of the
        // measure ([`MARK_ERROR`]) adds up over them; each line is a show at least.
        if let (Some(open), PaintKind::Text { .. }) = (&mut self.open, &paint.kind) {
            open.shows = open.shows.saturating_add(1);
            let [a, b, c, d, ..] = paint.state.ctm.exact;
            let scale = libm::hypot(a, b).max(libm::hypot(c, d));
            let grown = (paint.state.text.size.abs() / ifpdf_content::MARK_SIZE).max(1.0);
            let error = MARK_ERROR * grown * 72.0 / ifpdf_content::MARK_PPI;
            open.reach = open.reach.max(f64::from(open.shows) * error * scale);
        }
        Sink::paint(&mut self.walk, paint)
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Annotation { annotation, .. } = scope {
            self.open = Some(Open {
                stream: matches!(annotation.appearance(), Appearance::Stream(_)),
                depth: 0,
                from: self.walk.objects.len(),
                shows: 0,
                reach: 0.0,
            });
            if self.boxes.last().map(|(index, _)| *index) != Some(annotation.index) {
                self.boxes.push((annotation.index, EMPTY));
            }
        } else if let Some(open) = &mut self.open {
            open.depth += 1;
            // The appearance itself runs as a form with the clip of its `/BBox`.
            if let (true, 1, Scope::Form { matrix, bbox, .. }) = (open.stream, open.depth, scope) {
                let quad = rect_quad(
                    [bbox.left, bbox.bottom, bbox.right, bbox.top],
                    &matrix.exact,
                );
                self.unbounded |= !quad.iter().flatten().all(|v| v.is_finite());
                self.grow(quad_box(&quad));
            }
        }
        if !self.walks() {
            return Flow::Continue;
        }
        self.walk.enter(scope)
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if self.walks() {
            self.walk.leave(scope);
        }
        if matches!(scope, Scope::Annotation { .. }) {
            let open = self.open.take();
            let (from, reach) = open.map_or((usize::MAX, 0.0), |open| (open.from, open.reach));
            let own = self.walk.objects.get(from..).unwrap_or_default().iter();
            // A form gives objects of its own; its `/BBox` paints nothing.
            let found: Vec<_> = own
                .filter(|object| object.kind != Kind::Form)
                .map(|object| {
                    let [x0, y0, x1, y1] = object.bounds;
                    if x0 > x1 || y0 > y1 {
                        return EMPTY;
                    }
                    [x0 - reach, y0 - reach, x1 + reach, y1 + reach]
                })
                .collect();
            for bounds in found {
                self.grow(bounds);
            }
        } else if let Some(open) = &mut self.open {
            open.depth = open.depth.saturating_sub(1);
        }
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        self.walk.width(font, code, hidden)
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        self.walk.font_matrix(font)
    }

    fn substitute_type1(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        self.walk.substitute_type1(font)
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.walk.cid_matrix(font, code)
    }

    /// The height and the width an own text is placed by. The text of a font without a measure here
    /// may stand elsewhere in the render.
    fn marked(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Option<[f64; 4]> {
        match self.walk.marks(font, glyphs) {
            Ok(found) => found,
            Err(error) => {
                self.unbounded = true;
                if let Some(error) = error {
                    self.walk.error.get_or_insert(error);
                }
                None
            }
        }
    }

    /// One execution per cell.
    fn tiles(&mut self, _: &ifpdf_content::Tiling<'_>) -> Option<usize> {
        None
    }
}
