//! Inline images of a list: `BI … EI` is written anew, its space named in it.
use std::sync::Arc;

use ifpdf_content::{ColorSpace, GState, Image, Span, Src};
use ifpdf_model::{Document, Name, Object, Resources};

use super::shading::{Around, Fate, Verdict};
use super::{Chosen, Reason, Target};
use crate::error::{Error, code};
use crate::images::inline_chosen;
use crate::pass::{Frame, Held, InlineUse, KeepList, KeepMap, Kind, Way, bpc_key};
use crate::run::Limits;

/// A chosen inline image over its runs.
pub(super) struct Inline {
    pub span: Span,
    /// The ways and spaces seen, each judged once.
    seen: Vec<(Way, Arc<ColorSpace>, Around)>,
    /// What it was converted from: all gave `result`.
    made: Vec<(Way, Arc<ColorSpace>, Kind)>,
    pub result: Written,
    /// The space alone changes.
    pub space_only: bool,
}

/// The new text, `None` where the image stays; or why it is left.
type Written = Result<Option<Arc<[u8]>>, Reason>;

impl Held for Inline {}

/// The work of a conversion in units of 64 bytes: the data, and where they are decoded the samples
/// that the image declares.
fn cost(image: &Image, kind: Kind) -> u64 {
    let data = image.inline_data().map_or(0, <[u8]>::len) as u64;
    let samples = match &image.space {
        Some(space) if kind == Kind::Translate => {
            let bits = space.components() as f64 * image.bits.unwrap_or(8) as f64;
            // A value that is no size counts as none: such an image is refused.
            (image.width * bits / 8.0).ceil() as u64
        }
        _ => 0,
    };
    let samples = samples.saturating_mul(image.height as u64);
    1 + data / 64 + samples / 64
}

impl Chosen<'_, '_, '_> {
    /// A paint of the chosen `BI` at `at`, which has samples.
    pub(super) fn inline_paint(
        &mut self,
        at: Target,
        span: Span,
        image: &Image,
        space: &Arc<ColorSpace>,
        state: &GState<'_>,
        resources: &Resources<'_>,
    ) {
        self.drawn_here(at);
        let Src::Inline(Object::Dict(dict)) = &image.dict else {
            return;
        };
        if self.pass.frame() != Frame::Plain {
            return;
        }
        let own = dict.get(b"Intent").and_then(Object::as_name).map(Name::new);
        let intent = own.as_ref().unwrap_or(&state.intent);
        let way = self.pass.colors.way(intent, bpc_key(state.black_point));
        let defaults = self.defaults_in(resources);
        let around = (self.pass.group_state(), defaults);
        if let Some(known) = self.inlines.get(&at) {
            if known.result.is_err() {
                return;
            }
            let count = known.seen.len() as u64;
            let same = |(w, s, a): &(Way, Arc<ColorSpace>, Around)| {
                *w == way && *a == around && s.same(space)
            };
            let seen = known.seen.iter().any(same);
            self.pass.spend(count);
            if seen {
                return;
            }
        }
        let (kind, verdict) = self.verdict(space, &around.1);
        let mut new = false;
        let result = match verdict {
            Verdict::Refused(reason) => Ok(Err(reason)),
            Verdict::Converts if kind == Kind::Translate && image.masks.color_key => Ok(Err(
                self.reason(code::COLOR_KEY, "inline image with color key")
            )),
            Verdict::Converts => match self.converted(at, space, kind, way) {
                Some(known) => Ok(known),
                None => {
                    new = true;
                    self.inline_text(span, image, space, kind, way)
                }
            },
            _ => Ok(Ok(None)),
        };
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                self.failure.get_or_insert(error);
                self.pass.stopped = true;
                return;
            }
        };
        let differ = self.reason(code::CONTEXT, "inline image in different contexts");
        let stored = &mut self.pass.out.stored;
        let first = !self.inlines.contains_key(&at);
        let known = self.inlines.keep_at(at, stored, || Inline {
            span,
            seen: Vec::new(),
            made: Vec::new(),
            result: result.clone(),
            space_only: kind != Kind::Translate,
        });
        known.seen.keep_bare((way, space.clone(), around), stored);
        if new {
            known.made.keep_bare((way, space.clone(), kind), stored);
        }
        if !first && known.result != result {
            known.result = Err(result.err().unwrap_or(differ));
        }
    }

    /// The result for this way and space, where another state around it asked for it before.
    fn converted(
        &mut self,
        at: Target,
        space: &Arc<ColorSpace>,
        kind: Kind,
        way: Way,
    ) -> Option<Written> {
        let known = self.inlines.get(&at)?;
        self.pass.spend(known.made.len() as u64);
        let same =
            |(w, s, k): &(Way, Arc<ColorSpace>, Kind)| *w == way && *k == kind && s.same(space);
        known.made.iter().any(same).then(|| known.result.clone())
    }

    fn inline_text(
        &mut self,
        span: Span,
        image: &Image,
        space: &Arc<ColorSpace>,
        kind: Kind,
        way: Way,
    ) -> Result<Written, Error> {
        super::work(&mut self.pass, cost(image, kind))?;
        let used = InlineUse {
            span,
            image: image.clone(),
            space: space.clone(),
            kind,
            way,
            place: crate::pass::place_of(&span),
            places: Default::default(),
        };
        let memory = self.pass.memory_limit.saturating_sub(self.pass.out.stored);
        let doc: &Document = self.pass.colors.doc;
        let pdf2 = doc.version().major >= 2;
        self.images.bytes = 0;
        #[cfg(test)]
        super::tests::count(|counts| counts.made += 1);
        let made = inline_chosen(self.pass.colors, &used, &mut self.images, memory, pdf2)?;
        self.pass.out.store(self.images.bytes);
        let given = std::mem::take(&mut self.images.given);
        super::work(&mut self.pass, given)?;
        match made {
            Ok(text) => Ok(Ok(text)),
            Err((code::LIMIT, text)) => Err(Error::new(code::LIMIT, text)),
            Err((code, text)) => Ok(Err(self.refused(code, &text))),
        }
    }

    /// What becomes of the chosen inline images.
    pub(super) fn settle_inlines(&mut self, limits: &Limits) -> Result<(), Error> {
        let masked = self.reason(code::CONTEXT, super::shading::MASKED);
        for (at, inline) in &self.inlines {
            let Some(item) = self.items.get_mut(at) else {
                continue;
            };
            item.fate = Some(match &inline.result {
                _ if item.masked => Fate::Left(masked.clone()),
                Err(reason) => Fate::Left(reason.clone()),
                Ok(Some(_)) => Fate::Place,
                Ok(None) => Fate::Same,
            });
        }
        match self.pass.out.stored > limits.memory {
            true => Err(Error::new(code::LIMIT, "memory limit exceeded")),
            false => Ok(()),
        }
    }
}
