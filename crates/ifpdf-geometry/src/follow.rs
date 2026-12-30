//! The follower of `ifpdf-text`: a tee that feeds the events of the text walk's interpreter to a
//! geometry walk too, the look of each paint the walk stores, and the outcome of each text paint
//! by its ordinal. For `ifpdf-text` only: nothing here is documented.
use std::collections::HashMap;
use std::sync::Arc;

use ifpdf_content::{
    Caller, Color, ColorSpace, Flow, Font, FormRegion, GState, Glyph, Group, Lookup, Matrix,
    OcValue, Operator, Paint, PaintKind, Scope, Sink, SoftMask, Tile, Tiling,
};
use ifpdf_font::Fonts;
use ifpdf_model::{
    Annotation, AnnotationChoice, Document, LayerChoice, LayerChoiceError, Object as Obj, Omitted,
    Page, Rect, Repaired, Value,
};

use crate::clip::Node;
use crate::index::Grid;
use crate::store::{GlyphOutline, Stored, rect_quad};
use crate::walk::Walk;
use crate::{Error, Limits, Object, Options};

/// The class of a part of a later paint against a glyph (D3.3), ordered so that the larger wins:
/// Clear, then Unsure, then Hides.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Class {
    /// Hides what it covers; for a caller: no effect.
    #[default]
    Hides,
    /// May hide: the test does not evaluate it.
    Unsure,
    /// Never hides.
    Clear,
}

/// A soft mask in effect: its frame, or none (the interpreter entered no scope for it).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mask {
    Frame(u32),
    Unknown,
}

/// A group frame (D3.1): a form with a `/Group`, an annotation drawn with an opacity the painter
/// does not apply, or the page.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GroupFrame {
    pub(crate) parent: Option<u32>,
    /// The caller's class.
    pub(crate) class: Class,
    /// The caller's `ca`.
    pub(crate) alpha: f64,
    /// The caller's soft mask.
    pub(crate) mask: Option<Mask>,
    pub(crate) knockout: bool,
}

/// A mask frame (D3.2).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MaskFrame {
    /// `/BBox` through the mask's matrix.
    pub(crate) quad: [[f64; 2]; 4],
    /// The clip node at `gs`.
    pub(crate) clip: Option<u32>,
    /// The mask has a group: the painter builds it.
    pub(crate) built: bool,
    /// The mask is 0 outside its frame.
    pub(crate) zero_outside: bool,
}

/// The look of a stored object (D3): its innermost group frame, the class, alpha and own white
/// overprint of its fill part (an image's, a shading's) and of its stroke part, its own soft mask.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Look {
    pub(crate) group: u32,
    pub(crate) class: [Class; 2],
    pub(crate) alpha: [f64; 2],
    pub(crate) mask: Option<Mask>,
    pub(crate) white: [bool; 2],
}

/// What the follower made of a text paint (D2.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    /// The object stored for it.
    Object(u32),
    /// It paints nothing: no fill or stroke part.
    Nothing,
    /// Hidden, Type 3, in a tiling cell, withheld, not finite, or the follower dropped.
    NotJudged,
}

/// The follower's own state inside the walk.
pub(crate) struct State<'d> {
    doc: &'d Document,
    pub(crate) looks: Vec<Look>,
    pub(crate) outcomes: Vec<Outcome>,
    pub(crate) groups: Vec<GroupFrame>,
    pub(crate) masks: Vec<MaskFrame>,
    by_address: HashMap<usize, u32>,
    /// The masks met, held so that their addresses stay theirs.
    held: Vec<Arc<SoftMask>>,
    /// The look of the object the paint under way stores.
    pub(crate) next: Look,
    /// The text paint under way paints nothing.
    pub(crate) nothing: bool,
    /// The group frames kept, the page's included, at most this many (`Limits::objects`).
    frames: u32,
}

/// What the follower keeps after the walk, without the document.
#[derive(Debug, Default)]
pub(crate) struct Looks {
    pub(crate) looks: Vec<Look>,
    pub(crate) outcomes: Vec<Outcome>,
    pub(crate) groups: Vec<GroupFrame>,
    pub(crate) masks: Vec<MaskFrame>,
}

const PAGE: GroupFrame = GroupFrame {
    parent: None,
    class: Class::Hides,
    alpha: 1.0,
    mask: None,
    knockout: false,
};

/// The blend modes of ISO 32000-2 11.3.5 and the two the interpreter knows besides them.
const MODES: [&[u8]; 18] = [
    b"Normal",
    b"Compatible",
    b"Multiply",
    b"Screen",
    b"Overlay",
    b"Darken",
    b"Lighten",
    b"ColorDodge",
    b"ColorBurn",
    b"HardLight",
    b"SoftLight",
    b"Difference",
    b"Exclusion",
    b"Hue",
    b"Saturation",
    b"Color",
    b"Luminosity",
    b"CompatibleOverprint",
];

/// `/BM` is Normal as the interpreter reads it (D3.3): a name, or the first name of an array that
/// it knows (11.3.5), else Normal; Normal when that name is `/Normal` or `/Compatible`. An unknown
/// single name is not Normal.
fn normal(blend: &Obj) -> bool {
    let name = match blend {
        Obj::Name(name) => Some(name.as_bytes()),
        Obj::Array(items) => items
            .iter()
            .filter_map(Obj::as_name)
            .find(|name| MODES.contains(name)),
        _ => None,
    };
    name.is_none_or(|name| name == b"Normal" || name == b"Compatible")
}

fn number(object: &Obj) -> Option<f64> {
    match object {
        Obj::Int(v) => Some(*v as f64),
        Obj::Real(v) => Some(v.value()),
        _ => None,
    }
}

/// A process white in DeviceCMYK or a four-component `ICCBased` space: all components 0.
fn white(color: &Color<'_>) -> bool {
    let cmyk = match &*color.space {
        ColorSpace::DeviceCMYK => true,
        ColorSpace::IccBased { n, .. } => *n == 4,
        _ => false,
    };
    cmyk && color.pattern.is_none()
        && color.components.len() == 4
        && color.components.iter().all(|v| *v == 0.0)
}

/// A space of the grey or RGB family.
fn grey_or_rgb(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::DeviceGray | ColorSpace::DeviceRGB => true,
        ColorSpace::CalGray(_) | ColorSpace::CalRGB(_) => true,
        ColorSpace::IccBased { n, .. } => *n == 1 || *n == 3,
        _ => false,
    }
}

impl<'d> State<'d> {
    /// `frames`: the group frames kept at most, the page's included.
    pub(crate) fn new(doc: &'d Document, frames: u32) -> State<'d> {
        State {
            doc,
            looks: Vec::new(),
            outcomes: Vec::new(),
            groups: vec![PAGE],
            masks: Vec::new(),
            by_address: HashMap::new(),
            held: Vec::new(),
            next: Look::default(),
            nothing: false,
            frames,
        }
    }

    /// The object behind a chain of references.
    fn resolved(&self, value: &Value) -> Option<Obj> {
        let mut value = value.clone();
        for _ in 0..8 {
            match value.object()? {
                Obj::Ref(id) => value = self.doc.value(*id).ok()??,
                object => return Some(object.clone()),
            }
        }
        None
    }

    fn mask_of(&self, mask: Option<&Arc<SoftMask>>) -> Option<Mask> {
        let mask = mask?;
        let address = Arc::as_ptr(mask).cast::<()>() as usize;
        Some(match self.by_address.get(&address) {
            Some(at) => Mask::Frame(*at),
            None => Mask::Unknown,
        })
    }

    /// The class of a part whose own alpha is `alpha` and that is Unsure by its kind when
    /// `unsure` (D3.3).
    fn class(&self, alpha: f64, unsure: bool, overprint: bool, state: &GState<'_>) -> Class {
        if alpha < 1.0 {
            Class::Clear
        } else if unsure || overprint || state.soft_mask.is_some() || !normal(&state.blend) {
            Class::Unsure
        } else {
            Class::Hides
        }
    }

    /// The look of a paint (D3.3, D4); its group is set where the object is stored.
    pub(crate) fn look(&self, state: &GState<'_>, kind: &PaintKind<'_>) -> Look {
        let alpha = [state.alpha.fill, state.alpha.stroke];
        let op = state.overprint;
        let fill_unsure = match kind {
            PaintKind::Path { .. } => state.fill.pattern.is_some(),
            PaintKind::Image(image) => {
                let masks = &image.masks;
                masks.stencil || masks.color_key || masks.explicit || masks.soft
            }
            PaintKind::Shading { .. } => true,
            PaintKind::Text { .. } => false,
        };
        Look {
            group: 0,
            class: [
                self.class(alpha[0], fill_unsure, op.fill, state),
                // A stroke is Unsure whatever else holds.
                self.class(alpha[1], true, op.stroke, state),
            ],
            alpha,
            mask: self.mask_of(state.soft_mask.as_ref()),
            white: [
                op.fill && op.mode == 1 && white(&state.fill),
                op.stroke && op.mode == 1 && white(&state.stroke),
            ],
        }
    }

    /// `enter` of the page: its group's knockout.
    pub(crate) fn page(&mut self, group: Option<&Group>) {
        if let (Some(page), Some(group)) = (self.groups.first_mut(), group) {
            page.knockout = group.knockout;
        }
    }

    /// A new group frame, within the cap of the frames kept.
    fn push(&mut self, frame: GroupFrame) -> Result<u32, Error> {
        let at = u32::try_from(self.groups.len()).unwrap_or(u32::MAX);
        if at >= self.frames {
            return Err(Error::Limit {
                what: String::from("group frames of the visibility test"),
                need: u64::from(at) + 1,
                limit: u64::from(self.frames),
            });
        }
        self.groups.push(frame);
        Ok(at)
    }

    /// `enter` of a form with a group: its frame inside `parent`.
    pub(crate) fn form(
        &mut self,
        parent: u32,
        caller: &Caller,
        group: &Group,
    ) -> Result<u32, Error> {
        let mask = self.mask_of(caller.soft_mask.as_ref());
        let class = if caller.alpha.fill < 1.0 {
            Class::Clear
        } else if mask.is_some() || caller.overprint.fill || !normal(&caller.blend) {
            Class::Unsure
        } else {
            Class::Hides
        };
        self.push(GroupFrame {
            parent: Some(parent),
            class,
            alpha: caller.alpha.fill,
            mask,
            knockout: group.knockout,
        })
    }

    /// `enter` of an annotation: a frame of class Unsure when its `/CA` or `/ca` is not 1 or its
    /// `/BM` is not Normal, which the painter does not apply (D3.1); else `parent`.
    pub(crate) fn annotation(
        &mut self,
        parent: u32,
        annotation: &Annotation,
    ) -> Result<u32, Error> {
        let read = |key: &[u8]| {
            let value = annotation.value.key(key)?;
            self.resolved(&value)
        };
        let opaque = [b"CA".as_slice(), b"ca"]
            .iter()
            .all(|key| read(key).as_ref().and_then(number).is_none_or(|v| v == 1.0));
        let blend = read(b"BM").as_ref().is_none_or(normal);
        if opaque && blend {
            return Ok(parent);
        }
        self.push(GroupFrame {
            parent: Some(parent),
            class: Class::Unsure,
            ..PAGE
        })
    }

    /// `enter` of a soft mask group: one frame per mask.
    pub(crate) fn mask(
        &mut self,
        mask: &Arc<SoftMask>,
        (matrix, bbox): (&Matrix, &Rect),
        clip: Option<u32>,
        group: Option<&Group>,
    ) {
        let address = Arc::as_ptr(mask).cast::<()>() as usize;
        if self.by_address.contains_key(&address) {
            return;
        }
        let quad = rect_quad(
            [bbox.left, bbox.bottom, bbox.right, bbox.top],
            &matrix.exact,
        );
        let finite = quad.iter().flatten().all(|v| v.is_finite());
        let identity = mask.transfer.as_ref().is_none_or(|transfer| {
            matches!(self.resolved(transfer), Some(Obj::Name(name)) if name.as_bytes() == b"Identity")
        });
        let backdrop = mask.backdrop.as_ref().is_none_or(|backdrop| {
            matches!(self.resolved(backdrop), Some(Obj::Array(items))
                if items.iter().all(|item| number(item) == Some(0.0)))
        });
        let shape = match mask.subtype.as_bytes() {
            b"Alpha" => true,
            b"Luminosity" => {
                backdrop
                    && group
                        .and_then(|group| group.space.as_deref())
                        .is_some_and(grey_or_rgb)
            }
            _ => false,
        };
        let at = u32::try_from(self.masks.len()).unwrap_or(u32::MAX);
        self.masks.push(MaskFrame {
            quad,
            clip,
            built: group.is_some(),
            zero_outside: finite && identity && shape,
        });
        self.by_address.insert(address, at);
        self.held.push(Arc::clone(mask));
    }

    pub(crate) fn into_looks(self) -> Looks {
        Looks {
            looks: self.looks,
            outcomes: self.outcomes,
            groups: self.groups,
            masks: self.masks,
        }
    }
}

/// A follower of the tee.
pub trait Follow: Sink {
    /// A text paint of a withheld scope: its outcome is "not judged".
    fn withheld_text(&mut self);
    /// The error that stopped the follower, once.
    fn failure(&mut self) -> Option<Error>;
}

/// The tee (D2): every event to the lead, and to the follower unless it is withheld or dropped;
/// every answer and every flow the lead's.
pub struct Tee<'a, L: Sink + ?Sized, F: Follow + ?Sized> {
    lead: &'a mut L,
    follower: Option<&'a mut F>,
    /// The depth inside a scope the follower skips and the lead runs; 0: not withheld.
    withheld: u64,
    /// The text paints sent.
    texts: u64,
    dropped: bool,
    error: Option<Error>,
}

impl<'a, L: Sink + ?Sized, F: Follow + ?Sized> Tee<'a, L, F> {
    pub fn new(lead: &'a mut L, follower: Option<&'a mut F>) -> Tee<'a, L, F> {
        Tee {
            lead,
            follower,
            withheld: 0,
            texts: 0,
            dropped: false,
            error: None,
        }
    }

    /// The text paints the interpreter sent: the ordinals `0..texts`.
    pub fn texts(&self) -> u64 {
        self.texts
    }

    /// The follower was dropped: its error, when it gave one, is [`Tee::failure`].
    pub fn dropped(&self) -> bool {
        self.dropped
    }

    /// The follower's error, once.
    pub fn failure(&mut self) -> Option<Error> {
        self.error.take()
    }

    /// An event to the follower, unless withheld or dropped; a `Stop` drops it.
    fn follow(&mut self, event: impl FnOnce(&mut F) -> Flow) -> Option<Flow> {
        if self.withheld > 0 {
            return None;
        }
        let follower = self.follower.as_deref_mut()?;
        let flow = event(follower);
        if flow == Flow::Stop {
            if let Some(error) = follower.failure() {
                self.error.get_or_insert(error);
            }
            self.follower = None;
            self.dropped = true;
        }
        Some(flow)
    }
}

impl<L: Sink + ?Sized, F: Follow + ?Sized> Sink for Tee<'_, L, F> {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        let flow = self.lead.operator(op);
        self.follow(|follower| follower.operator(op));
        flow
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let text = matches!(paint.kind, PaintKind::Text { .. });
        if text {
            self.texts += 1;
        }
        let flow = self.lead.paint(paint);
        if self.withheld > 0 {
            if text && let Some(follower) = self.follower.as_deref_mut() {
                follower.withheld_text();
            }
        } else {
            self.follow(|follower| follower.paint(paint));
        }
        flow
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let flow = self.lead.enter(scope);
        if self.withheld > 0 {
            self.withheld += 1;
            return flow;
        }
        if self.follow(|follower| follower.enter(scope)) == Some(Flow::Skip)
            && flow == Flow::Continue
        {
            self.withheld = 1;
        }
        flow
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.lead.leave(scope);
        if self.withheld > 0 {
            self.withheld -= 1;
            if self.withheld > 0 {
                return;
            }
        }
        // The follower's frame of a withheld scope was pushed at its `enter`.
        if let Some(follower) = self.follower.as_deref_mut() {
            follower.leave(scope);
        }
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.lead.lookup(lookup);
        if self.withheld == 0
            && let Some(follower) = self.follower.as_deref_mut()
        {
            follower.lookup(lookup);
        }
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        self.lead.width(font, code, hidden)
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        self.lead.font_matrix(font)
    }

    fn substitute_type1(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        self.lead.substitute_type1(font)
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.lead.cid_matrix(font, code)
    }

    fn tiles(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
        self.lead.tiles(tiling)
    }

    fn tile(&mut self, index: usize) -> Option<Tile> {
        self.lead.tile(index)
    }

    fn tiles_again(&mut self) -> Option<usize> {
        self.lead.tiles_again()
    }

    fn marked(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Option<[f64; 4]> {
        self.lead.marked(font, glyphs)
    }

    fn omitted(&mut self, record: Omitted) {
        self.lead.omitted(record);
    }

    fn takes_records(&self) -> bool {
        self.lead.takes_records()
    }

    /// The lead alone: a follower that draws must not put a stand-in into the text of its lead.
    fn draws_broken_cmaps(&self) -> bool {
        self.lead.draws_broken_cmaps()
    }

    fn takes_repairs(&self) -> bool {
        self.lead.takes_repairs()
    }

    fn repaired(&mut self, record: Repaired) {
        self.lead.repaired(record);
    }

    fn form_region(&mut self, region: &FormRegion<'_>) {
        self.lead.form_region(region);
    }

    fn oc_mark(&mut self, oc: Option<OcValue<'_>>) {
        self.lead.oc_mark(oc);
    }

    fn oc_unmark(&mut self) {
        self.lead.oc_unmark();
    }
}

/// The geometry walk as a follower (D2.1): built with the text call's layers and annotations; its
/// text paints store light objects (D2.6) and the look of each paint.
pub struct Follower<'d, 'l> {
    walk: Walk<'d, 'l>,
    media: [f64; 4],
}

impl<'d, 'l> Follower<'d, 'l> {
    pub fn new(
        doc: &'d Document,
        page: &Page<'_>,
        fonts: Fonts<'d, 'l>,
        (layers, annotations): (&LayerChoice, AnnotationChoice),
        limits: Limits,
        cancel: ifpdf_host::Cancel,
    ) -> Result<Follower<'d, 'l>, Error> {
        let chosen = match doc.chosen_layers(layers) {
            Ok((chosen, _)) => chosen,
            Err(LayerChoiceError::Pdf(_)) => doc.layers_absent(),
            Err(unknown) => return Err(Error::Options(unknown.to_string())),
        };
        let options = Options {
            annotations,
            layers: layers.clone(),
            limits,
            cancel,
            marked: false,
            // The run that feeds the follower leaves out what its caller names.
            left_out: ifpdf_content::PaintNames::default(),
        };
        let media = page.media_box();
        let media = [media.left, media.bottom, media.right, media.top];
        let mut walk = Walk::new(doc, fonts, chosen, &options, media);
        walk.follow = Some(Box::new(State::new(doc, limits.objects)));
        Ok(Follower { walk, media })
    }

    /// The stored page; `fixed`: the objects inside a `Watermark` with `/FixedPrint` are left
    /// out, and the outcomes follow the renumbering.
    pub fn finish(self, fixed: bool) -> Result<Followed, Error> {
        let walked = self.walk.finish(fixed)?;
        let index = Grid::new(
            self.media,
            walked.objects.iter().map(|object| object.bounds),
        );
        Ok(Followed {
            objects: walked.objects,
            stored: walked.stored,
            clips: walked.clips,
            outlines: walked.outlines,
            media: self.media,
            index,
            looks: walked.follow.unwrap_or_default(),
        })
    }
}

impl Sink for Follower<'_, '_> {
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.walk.operator(op)
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        Sink::paint(&mut self.walk, paint)
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.walk.enter(scope)
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.walk.leave(scope);
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.walk.lookup(lookup);
    }

    fn omitted(&mut self, record: Omitted) {
        self.walk.omitted(record);
    }

    fn takes_repairs(&self) -> bool {
        self.walk.takes_repairs()
    }

    fn repaired(&mut self, record: Repaired) {
        self.walk.repaired(record);
    }

    fn draws_broken_cmaps(&self) -> bool {
        self.walk.draws_broken_cmaps()
    }
}

impl Follow for Follower<'_, '_> {
    fn withheld_text(&mut self) {
        if let Some(follow) = self.walk.follow.as_deref_mut() {
            follow.outcomes.push(Outcome::NotJudged);
        }
    }

    fn failure(&mut self) -> Option<Error> {
        self.walk.error.take()
    }
}

/// The page as the follower stored it.
pub struct Followed {
    pub(crate) objects: Vec<Object>,
    pub(crate) stored: Vec<Stored>,
    pub(crate) clips: Vec<Node>,
    pub(crate) outlines: Vec<GlyphOutline>,
    pub(crate) media: [f64; 4],
    pub(crate) index: Grid,
    pub(crate) looks: Looks,
}

impl Followed {
    /// The outcome of the text paint `k`: not judged past those the follower saw.
    pub(crate) fn outcome(&self, k: u64) -> Outcome {
        usize::try_from(k)
            .ok()
            .and_then(|k| self.looks.outcomes.get(k))
            .copied()
            .unwrap_or(Outcome::NotJudged)
    }

    /// The text paints the follower gave an outcome.
    pub fn outcomes(&self) -> u64 {
        self.looks.outcomes.len() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lead that records its events and skips every form.
    #[derive(Default)]
    struct Lead {
        events: Vec<String>,
    }

    impl Sink for Lead {
        fn omitted(&mut self, _: Omitted) {}

        fn operator(&mut self, op: &Operator<'_>) -> Flow {
            self.events
                .push(format!("op {}", String::from_utf8_lossy(op.name)));
            Flow::Continue
        }

        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            let text = matches!(paint.kind, PaintKind::Text { .. });
            self.events.push(format!("paint {text}"));
            Flow::Continue
        }

        fn enter(&mut self, scope: &Scope<'_>) -> Flow {
            self.events.push(String::from("enter"));
            match scope {
                Scope::Form { .. } => Flow::Skip,
                _ => Flow::Continue,
            }
        }

        fn leave(&mut self, _: &Scope<'_>) {
            self.events.push(String::from("leave"));
        }
    }

    fn page() -> Document {
        let content = b"/Fm Do BT /F 12 Tf 10 10 Td (A) Tj (B) Tj (C) Tj (D) Tj (E) Tj ET";
        let stream = |dict: &str, data: &[u8]| {
            let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream");
            out
        };
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
               /Resources << /XObject << /Fm 5 0 R >> /Font << /F 6 0 R >> >> >>"
                .to_vec(),
            stream("", content),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 50 50] \
                 /Resources << /Font << /F 6 0 R >> >>",
                b"BT /F 12 Tf (F) Tj ET 0 0 5 5 re f",
            ),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        )
        .expect("a document")
    }

    /// Runs the page with `lead`, and the follower when `follow`, whose objects are limited to 2.
    fn run(doc: &Document, lead: &mut Lead, follow: bool) -> (u64, Option<Error>, Vec<Outcome>) {
        let page = doc.page(1).expect("page 1").expect("page");
        let limits = ifpdf_font::Limits::default();
        let library = ifpdf_font::Library::new(&limits.freetype).expect("a library");
        let fonts = Fonts::new(doc, &library, &limits).expect("fonts");
        let geometry = Limits {
            objects: 2,
            ..Limits::default()
        };
        let layers = (&LayerChoice::default(), AnnotationChoice::Print);
        let mut follower = Follower::new(doc, &page, fonts, layers, geometry, Default::default())
            .expect("a follower");
        let options = ifpdf_content::Options::default();
        let interpreter =
            ifpdf_content::Interpreter::with_layers(doc, doc.layers_ignored(), options);
        let mut tee = Tee::new(lead, follow.then_some(&mut follower));
        interpreter.run(&page, &mut tee).expect("a run");
        let (texts, error, again) = (tee.texts(), tee.failure(), tee.failure());
        assert!(again.is_none(), "the error is kept once");
        assert_eq!(tee.dropped(), error.is_some());
        let outcomes = follower
            .walk
            .follow
            .as_deref()
            .map(|state| state.outcomes.clone())
            .unwrap_or_default();
        (texts, error, outcomes)
    }

    /// A follower that fails, the geometry walk past its object limit, neither stops nor alters
    /// the lead: the lead gets the events it gets alone and its flows rule (the form, met first
    /// while the follower is alive, is skipped though the follower would run it); the error is
    /// kept once; the paints after it have no outcome, which reads as "not judged".
    #[test]
    fn follower_error_keeps_the_lead() {
        let doc = page();
        let mut alone = Lead::default();
        let (texts, error, _) = run(&doc, &mut alone, false);
        assert!(error.is_none());
        let mut lead = Lead::default();
        let (teed, error, outcomes) = run(&doc, &mut lead, true);
        assert_eq!(lead.events, alone.events);
        assert_eq!((texts, teed), (5, 5));
        assert_eq!(error.as_ref().map(Error::code), Some("geometry.limit"));
        // The limit of 2 objects: the form's record is object 0, A object 1, B the third.
        assert_eq!(
            outcomes.first().copied(),
            Some(Outcome::Object(1)),
            "{outcomes:?}"
        );
        assert!(
            outcomes.iter().skip(1).all(|o| *o == Outcome::NotJudged),
            "{outcomes:?}"
        );
        assert!((outcomes.len() as u64) < teed);
    }
}
