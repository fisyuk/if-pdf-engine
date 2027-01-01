//! A run over a list of chosen images: the check of the list, the masks that an image outside of
//! it uses too, the outcome of each item.
//!
//! A mask goes with its image, so it is decided when every image that uses it is in the list. One
//! that something else uses too is left as shared; if it has a `/Matte`, its size is that of its
//! images (ISO 32000-2, Table 143), so they are left with it.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ifpdf_content::edit::Selection;
use ifpdf_content::{Image, Pos, Span, Src, StreamRef};
use ifpdf_model::{Body, Dict, Document, ErrorKind, ObjId, Object};

use super::{Decided, Known, MaskRoute, event_dict, known, mask_known, mask_route};
use crate::reads::{Lent, Reads, deref, end};
use crate::scan::{Painted, Scan};
use crate::{Error, ImagePlan, Item, Limits, Outcome, Place, Reason, Report, Target, codes, write};

/// The keys of an image that name its masks; `true`: a soft mask.
const MASKS: [(&[u8], bool); 2] = [(b"SMask", true), (b"Mask", false)];

/// The list and what follows from it before any decision.
pub(crate) struct Chosen<'l> {
    list: &'l Selection,
    /// Objects reachable from the trailer.
    pub reached: BTreeSet<ObjId>,
    /// The images drawn with each mask that a named image uses or that is named, with whether it is
    /// their `/SMask`.
    drawn_by: BTreeMap<ObjId, Vec<(ObjId, bool)>>,
    /// The `/Matte` masks of named images, with these images.
    tied: BTreeMap<ObjId, BTreeSet<ObjId>>,
    /// What is left for something that is not named, with the lowest number of that; not one in
    /// `ImagePlan::skip`.
    shared: BTreeMap<ObjId, ObjId>,
    /// Those of `shared` that the plan may change.
    pub left: BTreeSet<ObjId>,
}

impl<'l> Chosen<'l> {
    /// Checks the list and finds what is shared.
    pub fn new(
        doc: &Document,
        plan: &ImagePlan,
        limits: &Limits,
        scan: &Scan,
        list: &'l Selection,
        reads: &Reads,
    ) -> Result<Chosen<'l>, Error> {
        check(doc, scan, list)?;
        let reached =
            write::reachable(doc.store(), limits.reachable).map_err(write::limit_error)?;
        let mut users: BTreeMap<ObjId, BTreeSet<ObjId>> = BTreeMap::new();
        for &id in &reached {
            if is_image(doc, scan, id) {
                for (mask, _) in masks_of(doc, id) {
                    users.entry(mask).or_default().insert(id);
                }
            }
        }
        users.retain(|mask, images| {
            list.has_object(*mask) || images.iter().any(|id| list.has_object(*id))
        });
        let mut chosen = Chosen {
            list,
            reached,
            drawn_by: BTreeMap::new(),
            tied: BTreeMap::new(),
            shared: BTreeMap::new(),
            left: BTreeSet::new(),
        };
        for (&mask, images) in &users {
            chosen.uses(doc, limits, scan, reads, mask, images)?;
        }
        chosen.share(scan, &users);
        chosen.shared.retain(|id, _| !plan.skip.contains(id));
        let mut left = BTreeSet::new();
        for &id in chosen.shared.keys() {
            if chosen.may_change(doc, plan, limits, scan, reads, id)? {
                left.insert(id);
            }
        }
        chosen.left = left;
        Ok(chosen)
    }

    /// Notes the images that are drawn with `mask`, and those whose size it follows.
    fn uses(
        &mut self,
        doc: &Document,
        limits: &Limits,
        scan: &Scan,
        reads: &Reads,
        mask: ObjId,
        images: &BTreeSet<ObjId>,
    ) -> Result<(), Error> {
        let mut by_dict = None;
        for &id in images {
            for (_, soft) in masks_of(doc, id).into_iter().filter(|(m, _)| *m == mask) {
                let matte = match event(scan, id) {
                    Some(image) => {
                        // The notes are of the decision, which reads the mask again.
                        let Some(value) = doc.value(mask).ok().flatten() else {
                            continue;
                        };
                        let (src, note) = (Src::Value(value), &mut |_| {});
                        let route = mask_route(doc, image, soft, mask, &src, limits, reads, note)?;
                        let Ok(MaskRoute::Target { matte }) = route else {
                            continue;
                        };
                        self.drawn_by.entry(mask).or_default().push((id, soft));
                        matte
                    }
                    None => soft && *by_dict.get_or_insert_with(|| matte_by_dict(doc, mask)),
                };
                if matte && self.list.has_object(id) {
                    self.tied.entry(mask).or_default().insert(id);
                }
            }
        }
        Ok(())
    }

    /// Fills `shared`: masks that an unnamed image uses, masks that are drawn by a `Do` of their own
    /// and not named, and from these through each `/Matte` mask to its images and back.
    fn share(&mut self, scan: &Scan, users: &BTreeMap<ObjId, BTreeSet<ObjId>>) {
        for (&mask, images) in users {
            let unnamed = images.iter().find(|id| !self.list.has_object(**id));
            let own = scan.painted.contains_key(&Target::Object(mask));
            if let Some(&by) = unnamed {
                self.shared.insert(mask, by);
            } else if own && !self.list.has_object(mask) {
                self.shared.insert(mask, mask);
            }
        }
        let mut masks: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
        for (&mask, images) in &self.tied {
            for &id in images {
                masks.entry(id).or_default().push(mask);
            }
        }
        // By the number of what they are shared with, so that the lowest one reaches the others.
        let mut seeds: Vec<(ObjId, ObjId)> =
            self.shared.iter().map(|(id, by)| (*by, *id)).collect();
        seeds.sort();
        let mut queue: VecDeque<(ObjId, ObjId)> = VecDeque::new();
        for seed in seeds {
            queue.push_back(seed);
            while let Some((by, id)) = queue.pop_front() {
                let images = self.tied.get(&id).into_iter().flatten();
                for next in images.chain(masks.get(&id).into_iter().flatten()) {
                    if !self.shared.contains_key(next) {
                        self.shared.insert(*next, by);
                        queue.push_back((by, *next));
                    }
                }
            }
        }
    }

    /// Whether the object is named.
    pub fn has(&self, id: ObjId) -> bool {
        self.list.has_object(id)
    }

    /// Whether the loops over the images pass `id` over: it is not named, or it is a `/Matte` mask,
    /// which its image decides.
    pub fn passes(&self, id: ObjId) -> bool {
        !self.list.has_object(id) || self.tied.contains_key(&id)
    }

    /// Whether the inline image at `offset` of `stream` is named.
    pub fn has_inline(&self, stream: ObjId, offset: u64) -> bool {
        self.list.has_operator(stream, offset)
    }

    /// Left as shared, though the plan would not change it: it only counts.
    pub fn idle(&self, id: ObjId) -> bool {
        self.shared.contains_key(&id) && !self.left.contains(&id)
    }

    /// The drawings of the object: its own and, for a mask, those of every image drawn with it.
    fn drawings<'s>(&self, scan: &'s Scan, id: ObjId) -> Vec<&'s Painted> {
        let images = self.drawn_by.get(&id).into_iter().flatten();
        std::iter::once(id)
            .chain(images.map(|(image, _)| *image))
            .filter_map(|id| scan.painted.get(&Target::Object(id)))
            .collect()
    }

    /// The matrices of [`Chosen::drawings`].
    pub fn matrices(&self, scan: &Scan, id: ObjId) -> Vec<[f64; 4]> {
        self.drawings(scan, id)
            .into_iter()
            .flat_map(|painted| painted.matrices.iter().copied())
            .collect()
    }

    /// Whether the plan may change the object, by all its drawings and without its samples.
    fn may_change(
        &self,
        doc: &Document,
        plan: &ImagePlan,
        limits: &Limits,
        scan: &Scan,
        reads: &Reads,
        id: ObjId,
    ) -> Result<bool, Error> {
        let images = self.drawn_by.get(&id).map_or(&[][..], Vec::as_slice);
        // On a page with an incomplete run not all drawings are seen.
        let incomplete = std::iter::once(id)
            .chain(images.iter().map(|(image, _)| *image))
            .any(|id| scan.kept(&Target::Object(id)) == Some(Reason::IncompleteRun));
        let matrices = self.matrices(scan, id);
        if matrices.is_empty() && !incomplete {
            return Ok(false);
        }
        let mut kinds: Vec<Known> = Vec::new();
        if let Some(image) = event(scan, id)
            && let Some(dict) = event_dict(image)
        {
            let reading = reads.image(image, Target::Object(id));
            kinds.push(known(doc, image, dict, None, limits, reading)?);
        }
        for (_, soft) in MASKS {
            if let Some((image, _)) = images.iter().find(|(_, s)| *s == soft) {
                let image = Some(*image);
                kinds.extend(mask_known(doc, scan, id, soft, image, limits, reads)?);
            }
        }
        if kinds.is_empty()
            && let Some(stream) = Lent::of(doc, id).as_ref().and_then(Lent::stream)
        {
            kinds.push(Known::dict(doc, &stream.dict, false));
        }
        let seen = (!incomplete).then_some(matrices.as_slice());
        Ok(kinds.iter().any(|kind| kind.changes(plan, seen)))
    }

    /// The items with their outcome: each named image and each mask that a named image is drawn
    /// with.
    #[allow(clippy::too_many_arguments)]
    pub fn items(
        &self,
        doc: &Document,
        plan: &ImagePlan,
        limits: &Limits,
        scan: &Scan,
        decided: &Decided,
        reads: &Reads,
        report: &Report,
    ) -> Result<Vec<Item>, Error> {
        let written = decided.written();
        let kept: BTreeMap<Target, &Reason> = report.kept.iter().map(|(t, r)| (*t, r)).collect();
        let mut targets: BTreeSet<Target> = self.list.objects().map(Target::Object).collect();
        targets.extend(decided.masks.iter().copied().map(Target::Object));
        targets.extend(
            self.list
                .operators()
                .map(|(stream, offset)| Target::Inline { stream, offset }),
        );
        let outcomes = Outcomes {
            chosen: self,
            scan,
            plan,
            written: &written,
            kept: &kept,
        };
        targets
            .into_iter()
            .map(|target| {
                let mut outcome = outcomes.of(target);
                if let Target::Object(id) = target
                    && outcome.is_none()
                    && let Some(images) = self.tied.get(&id)
                {
                    outcome = outcomes.of_images(id);
                    // The size of the image that no page shows stays, and with it the mask.
                    let mut images = images.iter().map(|id| Target::Object(*id));
                    if outcome.is_none()
                        && scan.painted.contains_key(&target)
                        && !images.any(|image| scan.painted.contains_key(&image))
                        && self.may_change(doc, plan, limits, scan, reads, id)?
                    {
                        outcome = Some(Outcome::Left(Reason::Matte));
                    }
                }
                let drawings = match target {
                    Target::Object(id) => self.drawings(scan, id),
                    Target::Inline { .. } => scan.painted.get(&target).into_iter().collect(),
                };
                Ok(Item {
                    target,
                    pages: pages(&drawings),
                    outcome: outcome.unwrap_or_else(|| outcomes.unchanged(target)),
                })
            })
            .collect()
    }
}

/// The pages of the drawings, ascending, each once.
fn pages(drawings: &[&Painted]) -> Vec<usize> {
    let mut ranges: Vec<_> = drawings.iter().flat_map(|painted| &painted.pages).collect();
    ranges.sort_unstable_by_key(|range| *range.start());
    let mut out: Vec<usize> = Vec::new();
    for range in ranges {
        let next = out.last().map_or(0, |last| last + 1);
        out.extend(next.max(*range.start())..=*range.end());
    }
    out
}

/// What the outcomes follow from.
struct Outcomes<'a> {
    chosen: &'a Chosen<'a>,
    scan: &'a Scan,
    plan: &'a ImagePlan,
    written: &'a BTreeSet<Target>,
    kept: &'a BTreeMap<Target, &'a Reason>,
}

impl Outcomes<'_> {
    /// Changed, or left with a reason of its own.
    fn of(&self, target: Target) -> Option<Outcome> {
        let id = match target {
            Target::Object(id) => id,
            Target::Inline { stream, .. } => stream,
        };
        if self.written.contains(&target) {
            return Some(Outcome::Changed);
        }
        if self.plan.skip.contains(&id) {
            return Some(Outcome::Left(Reason::Skip));
        }
        let kept = self.kept.get(&target).copied();
        // An image with a mask of a forbidden shape is drawn by no reader, whoever uses it.
        if let Target::Object(id) = target
            && kept != Some(&Reason::NotDrawn)
            && self.chosen.left.contains(&id)
            && let Some(by) = self.chosen.shared.get(&id)
        {
            return Some(Outcome::Shared(*by));
        }
        kept.cloned().map(Outcome::Left)
    }

    /// The outcome of the `/Matte` mask `mask` by its named images.
    fn of_images(&self, mask: ObjId) -> Option<Outcome> {
        let images = self.chosen.tied.get(&mask)?;
        let outcomes: Vec<Outcome> = images
            .iter()
            .map(|id| Target::Object(*id))
            .filter_map(|image| self.of(image).or_else(|| self.hidden(image)))
            .collect();
        let shared = outcomes.iter().find_map(|outcome| match outcome {
            Outcome::Shared(by) => Some(self.chosen.shared.get(&mask).unwrap_or(by)),
            _ => None,
        });
        if let Some(by) = shared {
            return Some(Outcome::Shared(*by));
        }
        outcomes
            .iter()
            .any(|outcome| matches!(outcome, Outcome::Left(_)))
            .then_some(Outcome::Left(Reason::Matte))
    }

    /// The outcome of what the decisions say nothing of.
    fn unchanged(&self, target: Target) -> Outcome {
        let drawn = match target {
            Target::Object(id) => !self.chosen.drawings(self.scan, id).is_empty(),
            Target::Inline { .. } => self.scan.painted.contains_key(&target),
        };
        if drawn {
            Outcome::Unchanged
        } else {
            self.hidden(target).unwrap_or(Outcome::NotPainted)
        }
    }

    /// Left, as it is not drawn and the pass over the pages says why.
    fn hidden(&self, target: Target) -> Option<Outcome> {
        if self.scan.painted.contains_key(&target) {
            return None;
        }
        self.scan.kept(&target).map(Outcome::Left)
    }
}

/// Each item is there and is an image. What the pass over the drawings has met is not looked for: it
/// also draws an inline image whose `EI` the scanner of operators does not find.
fn check(doc: &Document, scan: &Scan, list: &Selection) -> Result<(), Error> {
    for id in list.objects() {
        if is_image(doc, scan, id) {
            continue;
        }
        let object = doc.get(id);
        let what = match object.as_ref().map(|found| found.as_ref().map(|p| &p.body)) {
            Err(error) => format!("cannot be read: {error}"),
            Ok(None) => "is not there".to_string(),
            Ok(Some(Body::Object(_))) => "is not a stream".to_string(),
            Ok(Some(Body::Stream(stream))) => {
                match subtype(doc, &stream.dict).as_ref().and_then(Lent::name) {
                    Some(name) => format!("has the /Subtype {}", String::from_utf8_lossy(name)),
                    None => "is a stream without a /Subtype".to_string(),
                }
            }
        };
        return Err(Error::at(
            codes::IMAGE_PLAN,
            format!("the list names an object that is no image: it {what}"),
            Place::Image(Target::Object(id)),
        ));
    }
    let mut rest = Selection::default();
    for (stream, offset) in list.operators() {
        if !scan
            .painted
            .contains_key(&Target::Inline { stream, offset })
        {
            let at = Pos {
                stream: StreamRef::Object(stream),
                offset,
            };
            rest.add_operator(Span { from: at, to: at });
        }
    }
    rest.check_operators(doc, &[b"BI"]).map_err(|error| {
        let place = match (error.object, error.offset) {
            (Some(stream), Some(offset)) if error.kind == ErrorKind::Argument => {
                Place::Image(Target::Inline {
                    stream,
                    offset: offset as u64,
                })
            }
            _ => Place::Plan("only"),
        };
        if error.kind == ErrorKind::Limit {
            return Error::at(codes::LIMIT, error.to_string(), place);
        }
        Error::at(
            codes::IMAGE_PLAN,
            format!(
                "the list names an operator that is no inline image: {}",
                error.message
            ),
            place,
        )
    })
}

/// Whether the object is an image: the pass met it as one, or it is a stream whose `/Subtype`,
/// direct or by reference, is `Image`.
pub(crate) fn is_image(doc: &Document, scan: &Scan, id: ObjId) -> bool {
    scan.painted.contains_key(&Target::Object(id))
        || Lent::of(doc, id)
            .as_ref()
            .and_then(Lent::stream)
            .and_then(|stream| subtype(doc, &stream.dict))
            .is_some_and(|name| name.name() == Some(b"Image"))
}

fn subtype<'d>(doc: &Document, dict: &'d Dict) -> Option<Lent<'d>> {
    end(doc, dict.get(b"Subtype")?)
}

/// The masks that the image names, with whether each is its `/SMask`.
fn masks_of(doc: &Document, id: ObjId) -> Vec<(ObjId, bool)> {
    let object = Lent::of(doc, id);
    let Some(dict) = object.as_ref().and_then(Lent::stream).map(|s| &s.dict) else {
        return Vec::new();
    };
    MASKS
        .into_iter()
        .filter_map(|(key, soft)| Some((dict.get(key)?.as_ref_id()?, soft)))
        .collect()
}

fn event(scan: &Scan, id: ObjId) -> Option<&Image> {
    scan.painted.get(&Target::Object(id))?.image.as_ref()
}

/// Whether the mask has a `/Matte` that counts, an array of numbers (Table 144), by its dictionary:
/// for a mask whose image no page draws.
fn matte_by_dict(doc: &Document, mask: ObjId) -> bool {
    let object = Lent::of(doc, mask);
    let matte = object
        .as_ref()
        .and_then(Lent::stream)
        .and_then(|stream| deref(doc, stream.dict.get(b"Matte")?));
    let number = |item: &Object| {
        let item = deref(doc, item);
        let item = item.as_ref().and_then(Lent::object);
        matches!(item, Some(Object::Int(_) | Object::Real(_)))
    };
    matte
        .as_ref()
        .and_then(Lent::array)
        .is_some_and(|items| items.iter().all(number))
}
