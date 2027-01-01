//! Editing the page content: the operator scanner, the taken resource names, the content isolation.
//! The document is read before the transaction (`&Document`); the edits go in one
//! `Document::edit_pages`. Underlay and overlay are a product (`pdfe-overlay`): the isolation plan
//! ([`plan_pages`]), the writing helpers, the scanner of a foreign buffer ([`scan_buffer`]) and the
//! resource names ([`CATEGORIES`], [`category_key`], [`resolve`], [`resolve_dict`]) are open to it.
//!
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, Category, Chain, Dict, Document, Error, ErrorKind, Name, ObjId, Object, Page, Resources,
    Stream, Value,
};

use crate::content::Content;
use crate::events::StreamRef;
use crate::memo::decode_charge;
use crate::read::Reads;
use crate::space::{Node, device, parse};

pub mod annots;
mod names;
mod place;
mod rewrite;
mod scan;
mod select;
pub mod states;

pub use names::taken_names;
pub use place::{Isolated, LEAD, PREFIX, PagePlan, check_pages, isolate, part, plan_pages, spread};
pub use rewrite::{Prepared, Rewrite, Rewritten, Scope};
pub use scan::{Inline, NameUse, OpRecord, Scan};
pub use select::Selection;

/// The resource categories (Table 33) and their keys in `/Resources`.
pub const CATEGORIES: [(Category, &[u8]); 7] = [
    (Category::ExtGState, b"ExtGState"),
    (Category::ColorSpace, b"ColorSpace"),
    (Category::Pattern, b"Pattern"),
    (Category::Shading, b"Shading"),
    (Category::XObject, b"XObject"),
    (Category::Font, b"Font"),
    (Category::Properties, b"Properties"),
];

/// The category key in `/Resources`.
pub fn category_key(category: Category) -> &'static [u8] {
    CATEGORIES
        .iter()
        .find(|(each, _)| *each == category)
        .map_or(&b""[..], |(_, key)| *key)
}

/// The page content scanner (R10): the `/Contents` parts are joined with LF, the places are by
/// parts; the components of a named colour space of an inline image come from the page's effective
/// `/Resources`.
pub fn scan(doc: &Document, page: &Page<'_>) -> Result<Scan, Error> {
    let limits = limits(doc);
    let mut budget = Budget::new(limits.decoded);
    let content = page_content(doc, page, &mut budget)?;
    let steps = Steps::new();
    let frame = Frame::page(page, &steps);
    let lookup = Lookup::Frame(&frame);
    let space = |object: &Object| inline_components(doc, &lookup, object);
    let found = scan::scan_content(&content, &limits.operands, &space);
    steps.check()?;
    Ok(found)
}

/// The scanner of a foreign buffer: the content `content` outside a document with its resource
/// dictionary `resources`, as [`scan`] does; the components of a named colour space of an inline
/// image come from `/ColorSpace` in `resources` (if absent, not found), the parse limits are the
/// document's. The places are those of a stream without a number (`StreamRef::Object` 0 0). The
/// steps of the call ([`STEPS`]) bound the reads for the colour spaces: past them a space that is
/// no device name is as one that does not parse.
pub fn scan_buffer(doc: &Document, content: &[u8], resources: &Dict) -> Scan {
    let limits = limits(doc);
    let content = Content::single(content.into(), StreamRef::Object(ObjId::new(0, 0)));
    let steps = Steps::new();
    let lookup = Lookup::Dict(resources, &steps);
    let space = |object: &Object| inline_components(doc, &lookup, object);
    scan::scan_content(&content, &limits.operands, &space)
}

/// Whose stream [`operators`] reads.
#[derive(Clone, Copy)]
pub enum OpTarget<'p, 'd> {
    /// The parts of the page's `/Contents` joined with LF (as in [`scan`]); the places are by
    /// parts.
    Page(&'p Page<'d>),
    /// The stream of an object (a form, a pattern cell, a Type 3 glyph, an annotation appearance):
    /// the components of a named colour space of an inline image come from its own `/Resources`.
    Stream(ObjId),
}

/// The operators of a stream in order: the name, the operands and the place; `BI … EI` is one entry
/// with the dictionary and the tail. The tokens and the ends of inline images are as in [`scan`]
/// and [`Rewrite`]; the decompression budget is `Limits::decoded`. A stream with a truncated token
/// is `Unsupported` (an edit by span does not accept it).
pub fn operators(doc: &Document, target: OpTarget<'_, '_>) -> Result<Vec<OpRecord>, Error> {
    let mut records = Vec::new();
    each_operator(doc, target, &mut |record| {
        records.push(record);
        true
    })?;
    Ok(records)
}

/// The same as [`operators`], without the vector of entries: each entry is given to `visit` in
/// order, memory does not grow with the number of operators. `visit` returned `false`: the pass is
/// stopped, the result is `Ok` (the caller knows the reason). A truncated token is seen only at the
/// end of the stream: the entries before it are already given, the result is `Unsupported`, as for
/// [`operators`].
pub fn each_operator(
    doc: &Document,
    target: OpTarget<'_, '_>,
    visit: &mut dyn FnMut(OpRecord) -> bool,
) -> Result<(), Error> {
    let limits = limits(doc);
    let mut budget = Budget::new(limits.decoded);
    let steps = Steps::new();
    let (content, frame, id) = match target {
        OpTarget::Page(page) => (
            page_content(doc, page, &mut budget)?,
            Frame::page(page, &steps),
            page.id(),
        ),
        OpTarget::Stream(id) => {
            let parsed = doc.get(id)?.ok_or_else(|| Error {
                kind: ErrorKind::Argument,
                message: format!("no object {}", id.num),
                object: Some(id),
                offset: None,
            })?;
            let Body::Stream(stream) = &parsed.body else {
                return Err(Error {
                    kind: ErrorKind::Argument,
                    message: format!("object {} is not a stream", id.num),
                    object: Some(id),
                    offset: None,
                });
            };
            let bytes = budget.decode(doc, stream, id)?;
            let own = match doc.value(id)? {
                Some(value) => Resources::of(doc, &value)?.value,
                None => None,
            };
            (
                Content::single(bytes, StreamRef::Object(id)),
                Frame::alone(own, &steps),
                Some(id),
            )
        }
    };
    let lookup = Lookup::Frame(&frame);
    let space = |object: &Object| inline_components(doc, &lookup, object);
    let (broken, stopped) = scan::records(&content, &limits.operands, &space, visit);
    if stopped {
        return Ok(());
    }
    steps.check()?;
    if broken {
        return Err(Error {
            kind: ErrorKind::Unsupported,
            message: "stream ends with a truncated token: edit by span is not supported".into(),
            object: id,
            offset: None,
        });
    }
    Ok(())
}

/// Edit limits: the parse limits are the document's (`Store::limits`, it is opened with them), the
/// decompression budget is `crate::Limits::default().decoded` (the document has none).
pub(crate) fn limits(doc: &Document) -> crate::Limits {
    crate::Limits {
        operands: *doc.store().limits(),
        ..crate::Limits::default()
    }
}

/// The decompression budget (`Limits::decoded`): per page (the isolation plan, `taken_names`) or
/// per stream (`Rewrite`), as in the interpreter, per page run.
pub(crate) struct Budget {
    left: usize,
    what: &'static str,
}

impl Budget {
    pub(crate) fn new(total: usize) -> Budget {
        Budget {
            left: total,
            what: "edit decompression",
        }
    }

    /// The budget for re-reading streams that the call has already read (the callers' lookup
    /// answers differ): shared by the call.
    pub(crate) fn repeats(total: usize) -> Budget {
        Budget {
            left: total,
            what: "edit call shared-stream re-read",
        }
    }

    /// The unpacked data of a stream; beyond the budget, `Limit`. The work of the decode is spent,
    /// also where it gave less than it took or failed ([`decode_charge`]); a failure is returned as
    /// it is, and the next decode finds what it left.
    pub(crate) fn decode(
        &mut self,
        doc: &Document,
        stream: &Stream,
        id: ObjId,
    ) -> Result<Arc<[u8]>, Error> {
        let mut work = Work::new(self.left);
        let mut bytes = Vec::new();
        let result = doc.decode(stream, self.left, &mut work, |block| {
            bytes.extend_from_slice(block)
        });
        let used = self.left - work.left();
        match result {
            Ok(decoded) => {
                let whole = decoded.image.is_none();
                let charge = decode_charge(used, bytes.len(), decoded.external, whole);
                self.charge(charge, Some(id))?;
                Ok(bytes.into())
            }
            Err(error) => {
                let charge = decode_charge(used, bytes.len(), 0, false);
                self.left = self.left.saturating_sub(charge);
                Err(Error {
                    object: error.object.or(Some(id)),
                    ..error
                })
            }
        }
    }

    /// Spend `bytes` bytes; beyond the budget, `Limit`.
    pub(crate) fn charge(&mut self, bytes: usize, id: Option<ObjId>) -> Result<(), Error> {
        self.left = self.left.checked_sub(bytes).ok_or_else(|| Error {
            kind: ErrorKind::Limit,
            message: format!("{} limit exceeded", self.what),
            object: id,
            offset: None,
        })?;
        Ok(())
    }
}

/// The bytes that one edit call keeps by file data: the plans of its pages, the sets of names, the
/// lists of streams and the results of passes, at most `Limits::held` together. A charge comes
/// before the memory is taken; equal sets are one set ([`Held::set`], D2).
pub(crate) struct Held {
    left: usize,
    sets: Sets<Name>,
    pairs: Sets<(Category, Name)>,
}

/// The distinct sets of names that a call keeps.
type Sets<T> = BTreeSet<Arc<BTreeSet<T>>>;

/// The charge of a kept name of `length` bytes.
pub(crate) fn name_weight(length: usize) -> usize {
    length.saturating_add(64)
}

impl Held {
    pub(crate) fn new(total: usize) -> Held {
        Held {
            left: total,
            sets: Sets::new(),
            pairs: Sets::new(),
        }
    }

    /// Spend `bytes` bytes for the page or the stream `id`; beyond the budget, `Limit`.
    pub(crate) fn charge(&mut self, bytes: usize, id: Option<ObjId>) -> Result<(), Error> {
        self.left = self.left.checked_sub(bytes).ok_or_else(|| Error {
            kind: ErrorKind::Limit,
            message: "edit plan memory limit exceeded".into(),
            object: id,
            offset: None,
        })?;
        Ok(())
    }

    /// Give back `bytes` bytes charged before: what they paid for is released.
    pub(crate) fn release(&mut self, bytes: usize) {
        self.left = self.left.saturating_add(bytes);
    }

    /// The one kept set equal to `set`: a new one is charged, an equal one of another page is taken.
    pub(crate) fn set(
        &mut self,
        set: BTreeSet<Name>,
        id: Option<ObjId>,
    ) -> Result<Arc<BTreeSet<Name>>, Error> {
        if let Some(known) = self.sets.get(&set) {
            return Ok(Arc::clone(known));
        }
        self.charge(set_weight(set.iter()), id)?;
        let set = Arc::new(set);
        self.sets.insert(Arc::clone(&set));
        Ok(set)
    }

    /// [`Held::set`] of names with their categories.
    pub(crate) fn pairs(
        &mut self,
        set: BTreeSet<(Category, Name)>,
        id: Option<ObjId>,
    ) -> Result<Arc<BTreeSet<(Category, Name)>>, Error> {
        if let Some(known) = self.pairs.get(&set) {
            return Ok(Arc::clone(known));
        }
        self.charge(set_weight(set.iter().map(|(_, name)| name)), id)?;
        let set = Arc::new(set);
        self.pairs.insert(Arc::clone(&set));
        Ok(set)
    }
}

/// The charge of a kept set of names.
fn set_weight<'n>(names: impl Iterator<Item = &'n Name>) -> usize {
    names.fold(0, |sum, name| {
        sum.saturating_add(name_weight(name.as_bytes().len()))
    })
}

/// The `/Contents` parts of a page as one stream (as in the interpreter).
pub(crate) fn page_content(
    doc: &Document,
    page: &Page<'_>,
    budget: &mut Budget,
) -> Result<Content, Error> {
    let parts = page.contents()?.value;
    let page_id = page.id().unwrap_or(ObjId::new(0, 0));
    let mut decoded = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        let id = part.id().unwrap_or_else(|| part.holder());
        let Some(stream) = part.stream() else {
            return Err(Error {
                kind: ErrorKind::Malformed,
                message: "/Contents part is not a stream".into(),
                object: Some(id),
                offset: None,
            });
        };
        let bytes = budget.decode(doc, stream, id)?;
        decoded.push((
            bytes,
            StreamRef::Contents {
                part: index as u32,
                id,
            },
        ));
    }
    Ok(Content::joined(decoded, StreamRef::Object(page_id)))
}

/// The value by reference (the object body), past a reference chain to the object at its end (ISO
/// 32000-2, 7.3.10); a direct one as it is; a stream is `None`, an absent value and `null` are
/// `None`. A chain that loops has no value: `None`. An end that cannot be read is its error, as it
/// is behind one reference.
pub fn resolve(doc: &Document, object: &Object) -> Result<Option<Object>, Error> {
    match object {
        Object::Ref(id) => match end_of(doc, *id)?
            .map(|end| doc.get(end))
            .transpose()?
            .flatten()
            .as_deref()
            .map(|parsed| &parsed.body)
        {
            Some(Body::Object(Object::Null)) | None | Some(Body::Stream(_)) => Ok(None),
            Some(Body::Object(object)) => Ok(Some(object.clone())),
        },
        Object::Null => Ok(None),
        other => Ok(Some(other.clone())),
    }
}

/// The object at the end of the reference chain of `id`, `id` itself where it is no reference;
/// `None` for a chain that loops.
pub(crate) fn end_of(doc: &Document, id: ObjId) -> Result<Option<ObjId>, Error> {
    Ok(match doc.follow(id)? {
        Chain::End(end) => Some(end),
        Chain::Loop(_) => None,
    })
}

/// A dictionary by reference, past a reference chain as [`resolve`] reads it, or a direct one;
/// anything else and a chain that loops are `None`, an end that cannot be read is its error.
pub fn resolve_dict(doc: &Document, object: &Object) -> Result<Option<Dict>, Error> {
    Ok(match resolve(doc, object)? {
        Some(Object::Dict(dict)) => Some(dict),
        _ => None,
    })
}

/// Where the `/CS` name of an inline image is looked up.
pub(crate) enum Lookup<'a> {
    /// A stream frame in the document and its callers (page, form, pattern, ...).
    Frame(&'a Frame<'a>),
    /// A resource dictionary outside the document (a foreign buffer, [`scan_buffer`]); no resources
    /// means empty. With the steps of the call.
    Dict(&'a Dict, &'a Steps),
}

/// Steps of the name lookup through the callers per edit call: a step is one frame of the chain
/// and 64 bytes of the name, since the result is remembered with the name on every frame passed
/// ([`name_steps`]); so steps are spent only on new (frame, name) pairs, and 2^22 steps hold at
/// most the 256 MiB of `Limits::held` in names. Beyond that, `Limit`. 2^22 is about 1.5 s of the
/// worst case (bomb A7 `lookups_through_a_deep_chain`: 2^24 is 5.7 s). A page of a shared content
/// spends them as well, one frame for each kept answer that it compares (`same_answers` in
/// `names.rs`): 2^22 are about 4 s there.
///
/// The colour spaces of inline images take them too: a step for each item past [`LIGHT`] of an
/// object read for them, and for each element of a list a parse goes through ([`Reads::walked`]).
/// Past the steps nothing is read.
const STEPS: u64 = 1 << 22;

/// The items of an object that a read for a colour space takes free of charge: the bound past
/// which [`Document::follow`] does not read an object again. What a legal space reads is lighter.
const LIGHT: usize = 1024;

/// The steps of one frame for a name of `length` bytes.
fn name_steps(length: usize) -> u64 {
    1 + length as u64 / 64
}

/// The counter of lookup steps [`STEPS`] of a call: shared by all frames of the call.
pub(crate) struct Steps {
    left: Cell<u64>,
    over: Cell<bool>,
    /// The answers that took steps, by what is written: known before any read. The document does
    /// not change in a call, and a parse looks nothing up in the resources.
    spaces: RefCell<BTreeMap<Written, Answer>>,
}

/// Where the `/ColorSpace` resources write the space of a name, when not in themselves.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Written {
    /// The reference to the space.
    Space(ObjId),
    /// The reference that is `/ColorSpace`, and the name.
    Named(ObjId, Vec<u8>),
}

impl Written {
    fn of(resources: &Dict, name: &[u8]) -> Option<Written> {
        match resources.get(b"ColorSpace")? {
            Object::Ref(id) => Some(Written::Named(*id, name.to_vec())),
            Object::Dict(spaces) => match spaces.get(name)? {
                Object::Ref(id) => Some(Written::Space(*id)),
                _ => None,
            },
            _ => None,
        }
    }
}

/// The components of the space of a name; `None`: the resources do not hold the name.
type Answer = Result<Option<usize>, NoSpace>;

/// The space does not parse, or an object on the way to it is not read: the search ends.
#[derive(Clone, Copy, Debug)]
struct NoSpace;

impl From<Error> for NoSpace {
    fn from(_: Error) -> NoSpace {
        NoSpace
    }
}

impl Steps {
    pub(crate) fn new() -> Rc<Steps> {
        Rc::new(Steps {
            left: Cell::new(STEPS),
            over: Cell::new(false),
            spaces: RefCell::new(BTreeMap::new()),
        })
    }

    /// Take `steps`; an error where they do not suffice, and ever after.
    fn spend(&self, steps: u64) -> Result<(), Error> {
        if self.over.get() || !self.take(steps) {
            return Err(Error::new(ErrorKind::Limit, "no steps left"));
        }
        Ok(())
    }

    /// Take the steps of an object of `items` items that was read.
    fn read(&self, items: usize) -> Result<(), Error> {
        self.spend(items.saturating_sub(LIGHT) as u64)
    }

    /// The answer for `name` in `resources`: a kept one, or that of `find`, kept where it took
    /// steps and where what is written names it. A kept one pays for its name.
    fn answer(&self, resources: &Dict, name: &[u8], find: impl FnOnce() -> Answer) -> Answer {
        let written = Written::of(resources, name);
        if let Some(known) = written
            .as_ref()
            .and_then(|written| self.spaces.borrow().get(written).copied())
        {
            return known;
        }
        let before = self.left.get();
        let answer = find();
        if self.over.get() {
            return Err(NoSpace);
        }
        if let Some(written) = written
            && self.left.get() != before
        {
            self.spend(match &written {
                Written::Space(_) => 1,
                Written::Named(_, name) => name_steps(name.len()),
            })?;
            self.spaces.borrow_mut().insert(written, answer);
        }
        answer
    }

    fn take(&self, steps: u64) -> bool {
        match self.left.get().checked_sub(steps) {
            Some(left) => {
                self.left.set(left);
                true
            }
            None => {
                self.over.set(true);
                false
            }
        }
    }

    /// The steps ran out: the pass where the lookup was cut off is unreliable, `Limit`.
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.over.get() {
            return Err(Error::new(
                ErrorKind::Limit,
                format!(
                    "step limit exceeded in the search for a colour space name in the calling streams and pages, or in the colour spaces of inline images ({STEPS} per edit call)"
                ),
            ));
        }
        Ok(())
    }
}

/// The frame of a stream call for the lookup of a resource name, as in the interpreter (`ops.rs`,
/// `resolve`; decision 2026-11-28): the stream's own `/Resources`; for a bound frame (a pattern
/// cell, a Type 3 glyph, a soft mask group, an annotation appearance) and for a form without its
/// own `/Resources` (ISO 32000-2 §7.8.3) straight the page resources; then the callers from the
/// nearest one towards the page; behind a bound caller or a form without its own, the page
/// resources. The page frame has no caller, its resources are the page resources.
///
///
/// The depth of the chain is at most `Limits::depth` of the interpreter (the nesting of regions),
/// beyond that `Limit`; the chain is released without recursion.
///
pub(crate) struct Frame<'a> {
    pub(crate) resources: Option<Resources<'a>>,
    bound: bool,
    caller: Option<Rc<Frame<'a>>>,
    /// The page frame of the chain (`None` means it is itself).
    root: Option<Rc<Frame<'a>>>,
    depth: usize,
    steps: Rc<Steps>,
    /// The result of the lookup from this frame downwards (its own, the page for a bound one, the
    /// callers) by name, the components of the space: each frame is passed once per name.
    memo: RefCell<BTreeMap<Vec<u8>, Option<usize>>>,
    /// The name lookup went beyond its own resources, or the frame is a page: the result of the
    /// pass depends on the callers or on the page.
    pub(crate) borrowed: Cell<bool>,
}

impl Drop for Frame<'_> {
    /// The chain of callers is released by a loop: a long chain does not exhaust the stack.
    fn drop(&mut self) {
        let mut next = self.caller.take();
        while let Some(frame) = next {
            next = match Rc::try_unwrap(frame) {
                Ok(mut frame) => frame.caller.take(),
                Err(_) => None,
            };
        }
    }
}

impl<'a> Frame<'a> {
    /// The page frame; `steps` is the step counter of the call.
    pub(crate) fn page(page: &Page<'a>, steps: &Rc<Steps>) -> Frame<'a> {
        Frame::alone(Some(page.resources().clone()), steps)
    }

    /// A frame without callers with the resources `resources`: a page or a stream not reachable
    /// from the pages (an edit by span).
    pub(crate) fn alone(resources: Option<Resources<'a>>, steps: &Rc<Steps>) -> Frame<'a> {
        Frame {
            resources,
            bound: false,
            caller: None,
            root: None,
            depth: 0,
            steps: Rc::clone(steps),
            memo: RefCell::new(BTreeMap::new()),
            borrowed: Cell::new(false),
        }
    }

    /// A stream frame with its own resources `resources` (`None` if none), called from `caller`;
    /// deeper than `limits.depth`, `Limit`.
    pub(crate) fn called(
        resources: Option<Resources<'a>>,
        bound: bool,
        caller: &Rc<Frame<'a>>,
        limits: &crate::Limits,
    ) -> Result<Frame<'a>, Error> {
        let depth = caller.depth + 1;
        if depth > limits.depth {
            return Err(Error::new(
                ErrorKind::Limit,
                format!(
                    "nesting of streams from the page deeper than {} (Limits::depth)",
                    limits.depth
                ),
            ));
        }
        let root = match &caller.root {
            Some(root) => Rc::clone(root),
            None => Rc::clone(caller),
        };
        Ok(Frame {
            resources,
            bound,
            caller: Some(Rc::clone(caller)),
            root: Some(root),
            depth,
            steps: Rc::clone(&caller.steps),
            memo: RefCell::new(BTreeMap::new()),
            borrowed: Cell::new(false),
        })
    }

    /// Whether the frame looks straight at the page's resources after its own: a bound frame and a
    /// form without its own `/Resources`.
    fn takes_page(&self) -> bool {
        self.bound || self.resources.is_none()
    }

    /// The space of a `/ColorSpace` name in the frame's own resources.
    fn own(&self, doc: &Document, name: &[u8]) -> Answer {
        let Some(resources) = &self.resources else {
            return Ok(None);
        };
        let steps = &*self.steps;
        steps.answer(resources.dict(), name, || {
            steps.spend(0)?;
            // As `Resources::lookup`, by its two reads.
            let Some(spaces) = resources.category(Category::ColorSpace)?.value else {
                return Ok(None);
            };
            steps.read(spaces.items())?;
            let Some(found) = spaces.lookup(name)?.value else {
                return Ok(None);
            };
            if found.id().is_some() {
                steps.read(found.items())?;
            }
            let mut reads = DocReads { doc, steps };
            let value = crate::read::resolve(&mut reads, found)?.ok_or(NoSpace)?;
            reads.components(Node::File(value))
        })
    }

    /// A `/ColorSpace` resource by name: its own resources, then along the call chain. Going beyond
    /// its own sets the feature [`Frame::borrowed`]; a read error, a space that does not parse and
    /// running out of steps give `None`. A page has no callers, but pages that share their content
    /// differ in their own resources: each lookup there sets the feature, so a kept pass serves
    /// only a page with the same answers.
    fn find(&self, doc: &Document, name: &[u8]) -> Option<usize> {
        if self.caller.is_none() {
            self.borrowed.set(true);
        }
        if let Some(found) = self.own(doc, name).ok()? {
            return Some(found);
        }
        // The page frame: no callers.
        let caller = self.caller.as_deref()?;
        self.borrowed.set(true);
        if self.takes_page()
            && let Some(root) = &self.root
            && let Some(found) = root.own(doc, name).ok()?
        {
            return Some(found);
        }
        caller.chain(doc, name)
    }

    /// The result of the lookup from this frame downwards: its own, for a bound one the page, then
    /// the callers. A loop along the chain; the result is remembered on every frame passed.
    fn chain(&self, doc: &Document, name: &[u8]) -> Option<usize> {
        let mut path: Vec<&Frame<'a>> = Vec::new();
        let mut at = Some(self);
        let mut answer = None;
        while let Some(frame) = at {
            if let Some(known) = frame.memo.borrow().get(name) {
                answer = *known;
                break;
            }
            if !self.steps.take(name_steps(name.len())) {
                return None;
            }
            path.push(frame);
            let mut found = frame.own(doc, name);
            if matches!(found, Ok(None))
                && frame.takes_page()
                && let Some(root) = &frame.root
            {
                found = root.own(doc, name);
            }
            match found {
                Ok(None) => at = frame.caller.as_deref(),
                found => {
                    answer = found.ok().flatten();
                    break;
                }
            }
        }
        for frame in path {
            frame.memo.borrow_mut().insert(name.to_vec(), answer);
        }
        answer
    }
}

/// Reading the document's objects for parsing a space (`space::parse`), counted by the steps of
/// the call; without steps nothing is read.
struct DocReads<'d> {
    doc: &'d Document,
    steps: &'d Steps,
}

impl DocReads<'_> {
    /// The components of the space `node`.
    fn components(&mut self, node: Node) -> Answer {
        match parse(self, node, 0)? {
            Ok(space) => Ok(Some(space.components())),
            Err(_) => Err(NoSpace),
        }
    }

    /// The object at the end of the reference `id`.
    fn end(&mut self, id: ObjId) -> Result<Value, NoSpace> {
        match self.follow(id)? {
            Chain::End(end) => self.fetch(end)?.ok_or(NoSpace),
            Chain::Loop(_) => Err(NoSpace),
        }
    }
}

impl Reads for DocReads<'_> {
    fn fetch(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        self.steps.spend(0)?;
        let value = self.doc.value(id)?;
        self.steps.read(value.as_ref().map_or(0, Value::items))?;
        Ok(value)
    }

    fn follow(&mut self, id: ObjId) -> Result<Chain, Error> {
        self.steps.spend(0)?;
        self.doc.follow(id)
    }

    fn walked(&mut self, elements: usize) -> Result<(), Error> {
        self.steps.spend(elements as u64)
    }
}

/// The components of the `/CS` space of an inline image, as in the interpreter (`ops.rs`,
/// `inline_image`): `/I` and `/Indexed` by name is a refusal; a device name and an abbreviation is
/// a device; another name is a `/ColorSpace` resource along the chain of frames ([`Frame`]; the
/// file value is parsed by `space::parse`); an array is the parse of the inline one. A parse
/// refusal is `None`, and so is every resource name and array once the steps of the call are over;
/// a device name reads nothing and keeps its answer.
pub(crate) fn inline_components(
    doc: &Document,
    lookup: &Lookup<'_>,
    object: &Object,
) -> Option<usize> {
    let steps = match lookup {
        Lookup::Frame(frame) => &*frame.steps,
        Lookup::Dict(_, steps) => steps,
    };
    let mut reads = DocReads { doc, steps };
    let Object::Name(name) = object else {
        if steps.over.get() {
            return None;
        }
        return reads.components(Node::Inline(object.clone())).ok()?;
    };
    let name = name.as_bytes();
    if matches!(name, b"I" | b"Indexed") {
        return None;
    }
    if let Some(space) = device(name, true) {
        return Some(space.components());
    }
    if steps.over.get() {
        return None;
    }
    match lookup {
        Lookup::Frame(frame) => frame.find(doc, name),
        Lookup::Dict(resources, _) => {
            let found = steps.answer(resources, name, || {
                let value;
                let spaces = match resources.get(b"ColorSpace") {
                    Some(Object::Ref(id)) => {
                        value = reads.end(*id)?;
                        value.object().and_then(Object::as_dict)
                    }
                    Some(other) => other.as_dict(),
                    None => None,
                };
                let node = match spaces.and_then(|spaces| spaces.get(name)) {
                    Some(Object::Ref(id)) => Node::File(reads.end(*id)?),
                    Some(other) => Node::Inline(other.clone()),
                    None => return Ok(None),
                };
                reads.components(node)
            });
            found.ok()?
        }
    }
}

/// Small files for the unit tests of the edit plan.
#[cfg(test)]
pub(crate) mod files {
    use ifpdf_model::{Bytes, Document, Limits};

    /// A stream with the dictionary entries `dict`.
    pub(crate) fn stream(dict: &str, data: &str) -> String {
        format!(
            "<< {dict} /Length {} >>\nstream\n{data}\nendstream",
            data.len()
        )
    }

    /// A form with the dictionary entries `dict`.
    pub(crate) fn form(dict: &str, data: &str) -> String {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 9 9] {dict}"),
            data,
        )
    }

    /// A document of the objects `objects`, numbered from 3, and of the pages with the entries
    /// `pages`.
    pub(crate) fn document(objects: &[String], pages: &[String]) -> Document {
        document_within(objects, pages, &Limits::default())
    }

    /// [`document`] opened with `limits`.
    pub(crate) fn document_within(
        objects: &[String],
        pages: &[String],
        limits: &Limits,
    ) -> Document {
        let first = 3 + objects.len();
        let kids: String = (first..first + pages.len())
            .map(|number| format!("{number} 0 R "))
            .collect();
        let mut all = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
        ];
        all.extend_from_slice(objects);
        all.extend(pages.iter().map(|entries| {
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] {entries} >>")
        }));
        let numbered: Vec<(u32, u16, &[u8])> = (1..)
            .zip(&all)
            .map(|(number, body)| (number, 0, body.as_bytes()))
            .collect();
        let bytes = ifpdf_cos::testing::flat("1.7", &numbered);
        Document::open(Bytes::from(bytes), limits).expect("the input opens")
    }

    /// The least `Limits::held` with which `run` passes.
    pub(crate) fn least(run: impl Fn(usize) -> bool) -> usize {
        let (mut low, mut high) = (0, crate::Limits::default().held);
        assert!(run(high), "the default budget");
        while low < high {
            let middle = low + (high - low) / 2;
            if run(middle) {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        high
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use ifpdf_model::{Document, ErrorKind, Limits, Name, ObjId, Object};

    use super::files::{document, document_within, stream};
    use super::{Budget, Frame, Lookup, STEPS, Steps, inline_components};

    /// A decode with 1 MiB in the middle of its chain and nothing at the end spends the middle,
    /// also where it fails at its end.
    #[test]
    fn a_decode_spends_the_work_of_its_chain() {
        const MIB: usize = 1 << 20;
        // 1 MiB of spaces by runs of 128, then the end of the hexadecimal data.
        let chain = |end: &str| {
            let filter = "/Filter [/ASCIIHexDecode /RunLengthDecode /ASCIIHexDecode]";
            stream(filter, &format!("{}00{end}80>", "8120".repeat(MIB / 128)))
        };
        // `>`, and a character that is no digit.
        let objects = [chain("3E"), chain("3E"), chain("5A")];
        let doc = document(&objects, &[String::new()]);
        let decode = |budget: &mut Budget, doc: &Document, number: u32| {
            let id = ObjId::new(number, 0);
            let value = doc.value(id).expect("read").expect("an object");
            let found = budget.decode(doc, value.stream().expect("a stream"), id);
            found.map(|bytes| bytes.len()).map_err(|error| error.kind)
        };
        for (first, result) in [(3, Ok(0)), (5, Err(ErrorKind::Malformed))] {
            let mut budget = Budget::new(3 * MIB / 2);
            assert_eq!(decode(&mut budget, &doc, first), result);
            assert_eq!(decode(&mut budget, &doc, 4), Err(ErrorKind::Limit));
        }
    }

    /// The result of a lookup is kept with the name on every frame passed, so the length of the
    /// name is paid: past ten frames 10 · (1 + 6,400 / 64) steps for a name of 6,400 bytes, 10 for
    /// one of 63.
    #[test]
    fn a_long_name_costs_its_length() {
        let doc = document(&[], &[String::new()]);
        for (length, spent) in [(6_400, 1_010), (63, 10)] {
            let steps = Steps::new();
            let mut frame = Rc::new(Frame::alone(None, &steps));
            for _ in 0..10 {
                let limits = crate::Limits::default();
                frame = Rc::new(Frame::called(None, false, &frame, &limits).unwrap());
            }
            assert!(frame.find(&doc, &vec![b'a'; length]).is_none());
            assert_eq!(STEPS - steps.left.get(), spent, "{length}");
        }
    }

    /// What the inline images of a page cost: the components of the spaces `names` asked `times`
    /// times in turn, by the page's frame or by its resource dictionary; the parses, and the steps
    /// left. The page writes `resources` over `objects`, numbered from 3, and nothing is cached.
    fn asked(
        objects: &[String],
        resources: &str,
        by_frame: bool,
        steps: &Rc<Steps>,
        names: &[&str],
        times: usize,
    ) -> (Vec<Option<usize>>, usize, u64) {
        let page = format!("/Resources << {resources} >>");
        let limits = Limits {
            cache_items: 0,
            ..Limits::default()
        };
        let doc = document_within(objects, &[page], &limits);
        let page = doc.page(1).expect("page").expect("page 1");
        let frame = Frame::page(&page, steps);
        let lookup = match by_frame {
            true => Lookup::Frame(&frame),
            false => Lookup::Dict(page.resources().dict(), steps),
        };
        let parses = || doc.store().file().expect("a file").parse_count();
        let before = parses();
        let mut found = Vec::new();
        for _ in 0..times {
            for name in names {
                let name = Object::Name(Name::new(name.as_bytes().to_vec()));
                found.push(inline_components(&doc, &lookup, &name));
            }
        }
        (found, parses() - before, steps.left.get())
    }

    /// 2,000 elements, past which an object is no light one.
    fn many() -> String {
        "0 ".repeat(2_000)
    }

    /// Once the steps are over nothing is read, and the object that ends them is the last; a
    /// device name needs no step.
    #[test]
    fn a_space_without_steps_is_not_read() {
        let base = format!("[/CalGray << /WhitePoint [0.95 1 1.09] /Z [{}] >>]", many());
        let tint = format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 /Z [{}] >>",
            many()
        );
        let indexed = "[/Indexed 3 0 R 0 <00>]".to_string();
        let objects = [base, tint, indexed];
        for by_frame in [true, false] {
            let run = |steps: &Rc<Steps>, name| {
                let resources = "/ColorSpace << /S 5 0 R >>";
                let (found, parses, _) = asked(&objects, resources, by_frame, steps, &[name], 1);
                (found[0], parses)
            };
            let (found, parses) = run(&Steps::new(), "S");
            assert!(found == Some(1) && parses >= 2, "the space and its base");
            let steps = Steps::new();
            steps.over.set(true);
            assert_eq!(run(&steps, "S"), (None, 0), "without steps");
            let device = run(&Steps::new(), "RGB");
            assert_eq!(run(&steps, "RGB"), device, "a device name without steps");
        }
        let run = |left| {
            let steps = Steps::new();
            steps.left.set(left);
            let resources = "/ColorSpace << /S [/DeviceN [/A] 3 0 R 4 0 R] >>";
            let (found, parses, _) = asked(&objects, resources, true, &steps, &["S"], 3);
            (found, parses)
        };
        let (found, parses) = run(STEPS);
        assert!(
            found == [Some(1); 3] && parses >= 6,
            "{found:?}, {parses} parses"
        );
        assert_eq!(run(1), (vec![None; 3], 1), "one step");
    }

    /// An answer that took steps is kept by what is written, so two heavy spaces asked in turn
    /// are read once each, and so is the object of 2,000 names that holds two light ones.
    ///
    #[test]
    fn a_heavy_space_is_read_once_a_call() {
        let indexed = format!("[/Indexed /DeviceGray 0 <00> [{}]]", many());
        let light = "[/CalRGB << /WhitePoint [0.95 1 1.09] >>]".to_string();
        let names: String = (2..2_000)
            .map(|at| format!("/N{at} /DeviceGray "))
            .collect();
        let rows = [
            (
                vec![indexed.clone(), indexed],
                "/ColorSpace << /N0 3 0 R /N1 4 0 R >>",
                Some(1),
            ),
            (
                vec![
                    light.clone(),
                    light,
                    format!("<< /N0 3 0 R /N1 4 0 R {names} >>"),
                ],
                "/ColorSpace 5 0 R",
                Some(3),
            ),
        ];
        for (objects, resources, components) in rows {
            for by_frame in [true, false] {
                let run = |times| {
                    let steps = Steps::new();
                    asked(&objects, resources, by_frame, &steps, &["N0", "N1"], times)
                };
                let (_, first, left) = run(1);
                assert!(STEPS - left >= 2 * (2_000 - 1_024), "{resources}: {left}");
                assert_eq!(run(10), (vec![components; 20], first, left), "{resources}");
            }
        }
    }

    /// A chain of a million frames is released without recursion: a recursive release would
    /// exhaust the stack of the test thread.
    #[test]
    fn long_chain_drops_without_recursion() {
        let steps = Steps::new();
        let limits = crate::Limits {
            depth: usize::MAX,
            ..crate::Limits::default()
        };
        let mut frame = Rc::new(Frame::alone(None, &steps));
        for _ in 0..1_000_000 {
            frame = Rc::new(Frame::called(None, false, &frame, &limits).unwrap());
        }
        assert_eq!(frame.depth, 1_000_000);
        drop(frame);
    }
}
