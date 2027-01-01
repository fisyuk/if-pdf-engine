//! The Form XObjects the pages paint, with each placement (`Data::forms`). The census sink feeds
//! it page by page, as it feeds the layer inks: the scopes, the form regions and the marked
//! content levels of each run; at the end of a page whose census succeeds the regions recorded
//! are expanded into placements.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_content::OcValue;
use ifpdf_model::{Chain, Dict, Document, Error, ErrorKind, Layers, ObjId, Object};

use crate::data::{FormData, FormOc, FormParent, FormPlacement};

/// The most items `Data::forms` costs (D5): per page, form regions recorded plus placements
/// visited; per call, placements listed and reads of the layers of optional content; each with 1 +
/// its optional content entries and the layers they name. The elements of the `/OCGs` and `/VE`
/// arrays read for them are bounded by the same number in a count of their own.
pub const FORM_ITEMS: usize = 1 << 20;

/// A region kind of the census stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Page,
    Form,
    Pattern,
    Glyph,
    SoftMask,
    Annotation,
}

/// Where a node recorded directly in a stack frame goes (D3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Place {
    /// Only `Page` and `Annotation` scopes below: a root.
    Root,
    /// A child of the recorded node.
    Child(usize),
    /// Neither a root nor a child: kept only as an entry that skipped nodes may repeat.
    Neither,
}

struct Frame {
    kind: Kind,
    place: Place,
    /// `held` before the frame: what its leave gives back.
    held: usize,
}

/// A form region as the census reports it, in plain values (D3).
pub struct Record {
    /// The form's object; `None`: not recorded.
    pub id: Option<ObjId>,
    /// Form space to the page's default user space, in the run's numbers.
    pub matrix: [f64; 6],
    pub bbox: [f64; 4],
    pub piece_info: bool,
    pub number: u64,
    pub skipped: bool,
    pub visible: bool,
    /// The region's own optional content entries.
    pub oc: Vec<Mark>,
}

struct Node {
    form: ObjId,
    matrix: [f64; 6],
    number: u64,
    skipped: bool,
    visible: bool,
    /// The optional content list at the event, its own entries last.
    oc: Vec<Mark>,
    children: Vec<usize>,
}

/// The nodes of one census run of a page.
#[derive(Default)]
struct Run {
    nodes: Vec<Node>,
    roots: Vec<usize>,
    /// The entered nodes by their region number.
    entries: BTreeMap<u64, usize>,
    /// The per-page items spent.
    items: usize,
    /// The per-page bound was hit: nothing further is recorded or visited.
    limited: bool,
}

/// A node to visit in the expansion (D4): the matrix T, the base B and its cut c.
struct Visit {
    node: usize,
    t: [f64; 6],
    base: Rc<Vec<Mark>>,
    cut: usize,
    /// The enclosing placement: its form and its index in that form's placements; `None` for a
    /// root.
    parent: Option<(ObjId, usize)>,
}

/// What an optional content value says, read once per indirect object.
#[derive(Default)]
struct Entry {
    layers: Vec<usize>,
    printed: Option<bool>,
    expression: bool,
}

/// An optional content value in effect, a [`FormOc`] whose layers are shared: only a placement
/// that is listed copies them.
#[derive(Clone)]
pub struct Mark {
    object: Option<[u32; 2]>,
    membership: bool,
    entry: Arc<Entry>,
}

impl Mark {
    fn data(&self) -> FormOc {
        #[cfg(test)]
        crate::texts::count::add(crate::texts::count::Kind::Layers, self.entry.layers.len());
        FormOc {
            object: self.object,
            membership: self.membership,
            layers: self.entry.layers.clone(),
            printed: self.entry.printed,
            expression: self.entry.expression,
        }
    }
}

/// The forms of a call.
pub struct Forms<'a> {
    /// The layers as the first run reads them, in a reading of their own: clones of the call's
    /// share its memory of intents, so a verdict would take the note on a group's `/Intent` from
    /// the run that meets the group later.
    verdicts: &'a Layers<'a>,
    bound: usize,
    /// The layer index of each group of `layers` (the first index for a repeat).
    index: BTreeMap<ObjId, usize>,
    /// Each indirect optional content value read.
    read: BTreeMap<ObjId, Arc<Entry>>,
    read_failed: bool,
    verdict_failed: bool,
    page: u32,
    stack: Vec<Frame>,
    /// The marked content levels of the run: an entry, or `None` for a neutral one.
    marks: Vec<Option<Mark>>,
    /// The positions in `marks` of the entries.
    at: Vec<usize>,
    /// The entries the open form regions hold, each with the marks depth at its region's entry.
    held: Vec<(usize, Mark)>,
    run: Run,
    /// The first run's nodes while the page runs a second time (D8).
    aside: Option<Run>,
    page_said: bool,
    call_items: usize,
    call_limited: bool,
    /// The elements of the arrays read for the entries of the call.
    walked: usize,
    /// The `/BBox` and `/PieceInfo` flag of each form, from its first record.
    info: BTreeMap<ObjId, ([f64; 4], bool)>,
    listed: BTreeMap<ObjId, FormData>,
    /// The notes of the page so far: the caller takes them.
    pub notes: Vec<(&'static str, String)>,
}

/// The size of an optional content list (D5): its entries plus the layers they name.
fn size(list: &[Mark]) -> usize {
    list.iter().fold(0usize, |sum, mark| {
        sum.saturating_add(1 + mark.entry.layers.len())
    })
}

/// `a × b`, the row-vector product of ISO 32000-2 §8.10.1 (`Matrix::then`).
fn mul(a: &[f64; 6], b: &[f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

/// The inverse of `m`, when it is finite.
fn inverse(m: &[f64; 6]) -> Option<[f64; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    let inverse = [
        m[3] / det,
        -m[1] / det,
        -m[2] / det,
        m[0] / det,
        (m[2] * m[5] - m[3] * m[4]) / det,
        (m[1] * m[4] - m[0] * m[5]) / det,
    ];
    (det != 0.0 && inverse.iter().all(|value| value.is_finite())).then_some(inverse)
}

/// Charges `items` elements about to be read to `walked`; past `bound`, `limited` and a refusal
/// that the caller drops: its note is that of the call's bound.
fn walk(walked: &mut usize, bound: usize, items: usize, limited: &mut bool) -> Result<(), Error> {
    let need = walked.saturating_add(items);
    if need > bound {
        *limited = true;
        return Err(Error {
            kind: ErrorKind::Limit,
            message: format!("more than {bound} elements of optional content"),
            object: None,
            offset: None,
        });
    }
    *walked = need;
    Ok(())
}

/// The object of `oc` for a note.
fn named(oc: &OcValue<'_>) -> String {
    oc.object.map_or_else(
        || "a direct dictionary".to_string(),
        |id| format!("{} {}", id.num, id.r#gen),
    )
}

/// The membership dictionary `oc` has a `/VE` other than null (ISO 32000-2 Table 97; §7.3.7,
/// §7.3.10); one that cannot be read counts as one. `false` for a group.
fn expression(doc: &Document, oc: &OcValue<'_>) -> bool {
    if !oc.membership {
        return false;
    }
    let has = |dict: &Dict| match dict.get(b"VE") {
        None | Some(Object::Null) => false,
        Some(Object::Ref(id)) => match doc.follow(*id) {
            Ok(Chain::End(end)) => match doc.value(end) {
                Ok(Some(value)) => !matches!(value.object(), Some(Object::Null)),
                Ok(None) => false,
                Err(_) => true,
            },
            Ok(Chain::Loop(_)) | Err(_) => true,
        },
        Some(_) => true,
    };
    match (oc.raw, oc.object) {
        (Object::Dict(dict), _) => has(dict),
        (_, Some(id)) => doc.value(id).is_ok_and(|value| {
            value
                .as_ref()
                .and_then(|value| value.dict())
                .is_some_and(has)
        }),
        _ => false,
    }
}

const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

impl<'a> Forms<'a> {
    /// The forms of a call whose `layers` are the groups `groups`, in order, under the bound
    /// `bound` ([`FORM_ITEMS`] in production); `verdicts` gives what prints.
    pub fn new(groups: &[ObjId], verdicts: &'a Layers<'a>, bound: usize) -> Forms<'a> {
        let mut index = BTreeMap::new();
        for (at, group) in groups.iter().enumerate() {
            index.entry(*group).or_insert(at);
        }
        Forms {
            verdicts,
            bound,
            index,
            read: BTreeMap::new(),
            read_failed: false,
            verdict_failed: false,
            page: 0,
            stack: Vec::new(),
            marks: Vec::new(),
            at: Vec::new(),
            held: Vec::new(),
            run: Run::default(),
            aside: None,
            page_said: false,
            call_items: 0,
            call_limited: false,
            walked: 0,
            info: BTreeMap::new(),
            listed: BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    /// The scope stack and the marked content mirror of a new run: a run's marked content stack
    /// starts empty, and a run that fails or ends inside a `BDC` sends no pop for what it left.
    fn new_run(&mut self) {
        self.stack.clear();
        self.marks.clear();
        self.at.clear();
        self.held.clear();
    }

    pub fn start_page(&mut self, page: u32) {
        self.page = page;
        self.run = Run::default();
        self.aside = None;
        self.new_run();
    }

    /// The page runs a second time (D8): the first run's nodes are set aside, and the second's
    /// are counted afresh.
    pub fn set_aside(&mut self) {
        self.aside = Some(std::mem::take(&mut self.run));
        self.new_run();
    }

    /// The second run failed: the first run's nodes come back.
    pub fn restore(&mut self) {
        if let Some(first) = self.aside.take() {
            self.run = first;
        }
    }

    /// A page that fails: its nodes go.
    pub fn drop_page(&mut self) {
        self.run = Run::default();
        self.aside = None;
        self.new_run();
    }

    /// The end of a page whose census succeeds: its nodes are expanded into placements (D4).
    pub fn end_page(&mut self) {
        self.aside = None;
        let run = std::mem::take(&mut self.run);
        self.expand(run);
        self.new_run();
    }

    pub fn enter(&mut self, kind: Kind) {
        let below = self.stack.last().map(|frame| frame.place);
        let place = match kind {
            Kind::Page => Place::Root,
            Kind::Annotation => below.unwrap_or(Place::Root),
            Kind::Pattern | Kind::Glyph | Kind::SoftMask => Place::Neither,
            // Not recorded (yet): its nested nodes go to the nearest recorded form below.
            Kind::Form => match below {
                Some(Place::Child(parent)) => Place::Child(parent),
                _ => Place::Neither,
            },
        };
        self.stack.push(Frame {
            kind,
            place,
            held: self.held.len(),
        });
    }

    pub fn leave(&mut self) {
        if let Some(frame) = self.stack.pop() {
            self.held.truncate(frame.held);
        }
    }

    /// A marked content level pushed: an entry, or `None` for a neutral one.
    pub fn mark(&mut self, entry: Option<Mark>) {
        if entry.is_some() {
            self.at.push(self.marks.len());
        }
        self.marks.push(entry);
    }

    pub fn unmark(&mut self) {
        if let Some(Some(_)) = self.marks.pop() {
            self.at.pop();
        }
    }

    /// The optional content list in effect, ordered as `ifpdf_geometry` orders `Object::oc`: a
    /// held entry stands after the marks open at its region's entry.
    fn list(&self) -> Vec<Mark> {
        let mut list = Vec::with_capacity(self.at.len() + self.held.len());
        let mut rest = self.held.iter().peekable();
        for &position in &self.at {
            while let Some((depth, entry)) = rest.peek() {
                if *depth > position {
                    break;
                }
                list.push(entry.clone());
                rest.next();
            }
            if let Some(Some(entry)) = self.marks.get(position) {
                list.push(entry.clone());
            }
        }
        list.extend(rest.map(|(_, entry)| entry.clone()));
        list
    }

    /// A form region (D3).
    pub fn region(&mut self, record: Record) {
        let entered =
            !record.skipped && self.stack.last().map(|frame| frame.kind) == Some(Kind::Form);
        let own = if entered {
            let depth = self.marks.len();
            Some(depth)
        } else {
            None
        };
        let recorded = self.record(&record, entered);
        if let Some(depth) = own {
            if let (Some(node), Some(frame)) = (recorded, self.stack.last_mut()) {
                frame.place = Place::Child(node);
            }
            self.held
                .extend(record.oc.into_iter().map(|entry| (depth, entry)));
        }
    }

    /// The node of `record`, when the bounds let it in.
    fn record(&mut self, record: &Record, entered: bool) -> Option<usize> {
        let id = record.id?;
        if self.call_limited || self.run.limited {
            return None;
        }
        let mut oc = self.list();
        oc.extend(record.oc.iter().cloned());
        let cost = size(&oc).saturating_add(1);
        if self.run.items.saturating_add(cost) > self.bound {
            self.page_limit();
            return None;
        }
        self.run.items += cost;
        self.info
            .entry(id)
            .or_insert((record.bbox, record.piece_info));
        let below = if entered {
            self.stack.len().checked_sub(2)
        } else {
            self.stack.len().checked_sub(1)
        };
        let place = below
            .and_then(|at| self.stack.get(at))
            .map_or(Place::Root, |frame| frame.place);
        let at = self.run.nodes.len();
        self.run.nodes.push(Node {
            form: id,
            matrix: record.matrix,
            number: record.number,
            skipped: record.skipped,
            visible: record.visible,
            oc,
            children: Vec::new(),
        });
        match place {
            Place::Root => self.run.roots.push(at),
            Place::Child(parent) => {
                if let Some(parent) = self.run.nodes.get_mut(parent) {
                    parent.children.push(at);
                }
            }
            Place::Neither => {}
        }
        if entered {
            self.run.entries.insert(record.number, at);
        }
        Some(at)
    }

    fn page_limit(&mut self) {
        self.run.limited = true;
        if !self.page_said {
            self.page_said = true;
            self.notes.push((
                crate::pages::LIMIT,
                format!(
                    "forms: more than {} items (form regions, placements, optional content) on page {}; the rest of its forms are not listed",
                    self.bound, self.page
                ),
            ));
        }
    }

    /// The placements of a page's nodes (D4): the roots in record order, depth first, with an
    /// explicit stack. A node whose placement is not listed visits no children, so the
    /// enclosing placement of every placement listed is listed before it.
    fn expand(&mut self, mut run: Run) {
        let empty = Rc::new(Vec::new());
        let mut stack: Vec<Visit> = run
            .roots
            .iter()
            .rev()
            .map(|&node| Visit {
                node,
                t: IDENTITY,
                base: Rc::clone(&empty),
                cut: 0,
                parent: None,
            })
            .collect();
        while let Some(visit) = stack.pop() {
            if self.call_limited {
                break;
            }
            let Some(node) = run.nodes.get(visit.node) else {
                continue;
            };
            let mut list: Vec<Mark> = visit.base.as_ref().clone();
            list.extend(node.oc.iter().skip(visit.cut).cloned());
            let cost = size(&list).saturating_add(1);
            if run.items.saturating_add(cost) > self.bound {
                self.run.limited = true;
                self.page_limit();
                break;
            }
            run.items += cost;
            // Optional content hides what the node nests too.
            if !node.visible {
                continue;
            }
            let placed = mul(&node.matrix, &visit.t);
            let index = if placed.iter().all(|value| value.is_finite()) {
                self.place(node.form, placed, &list, visit.parent)
            } else {
                None
            };
            let Some(index) = index else {
                continue;
            };
            if inverse(&placed).is_none() {
                continue;
            }
            let parent = Some((node.form, index));
            if !node.skipped {
                for &child in node.children.iter().rev() {
                    stack.push(Visit {
                        node: child,
                        t: visit.t,
                        base: Rc::clone(&visit.base),
                        cut: visit.cut,
                        parent,
                    });
                }
                continue;
            }
            // A repeat: the entry's nested nodes, carried by T′ = M₁⁻¹ × (X × T), under the
            // repeat's own list.
            let Some(entry) = run
                .entries
                .get(&node.number)
                .and_then(|&at| run.nodes.get(at))
            else {
                continue;
            };
            let Some(back) = inverse(&entry.matrix) else {
                continue;
            };
            let t = mul(&back, &placed);
            let base = Rc::new(list);
            for &child in entry.children.iter().rev() {
                stack.push(Visit {
                    node: child,
                    t,
                    base: Rc::clone(&base),
                    cut: entry.oc.len(),
                    parent,
                });
            }
        }
        run.nodes.clear();
    }

    /// A placement listed under the enclosing placement `parent`, when the call's bound lets it
    /// in: its index in the form's placements.
    fn place(
        &mut self,
        form: ObjId,
        matrix: [f64; 6],
        oc: &[Mark],
        parent: Option<(ObjId, usize)>,
    ) -> Option<usize> {
        if !self.charge(size(oc).saturating_add(1)) {
            return None;
        }
        let (bbox, piece_info) = self.info.get(&form).copied().unwrap_or_default();
        let placements = &mut self
            .listed
            .entry(form)
            .or_insert_with(|| FormData {
                id: [form.num, u32::from(form.r#gen)],
                bbox,
                piece_info,
                placements: Vec::new(),
            })
            .placements;
        placements.push(FormPlacement {
            page: self.page,
            matrix,
            oc: oc.iter().map(Mark::data).collect(),
            parent: parent.map(|(form, placement)| FormParent {
                form: [form.num, u32::from(form.r#gen)],
                placement,
            }),
        });
        Some(placements.len() - 1)
    }

    /// Charges `cost` per-call items; `false`: past the bound, nothing further is listed or read.
    fn charge(&mut self, cost: usize) -> bool {
        if self.call_limited || self.call_items.saturating_add(cost) > self.bound {
            self.call_limited = true;
            return false;
        }
        self.call_items += cost;
        true
    }

    /// The entry of an `/OC` value the run evaluated (D3): the layers it names, as indexes into
    /// `layers`, and whether content under it prints.
    pub fn entry(&mut self, doc: &Document, oc: &OcValue<'_>) -> Mark {
        let object = oc.object.map(|id| [id.num, u32::from(id.r#gen)]);
        let indirect = oc.object.filter(|_| matches!(oc.raw, Object::Ref(_)));
        let entry = match indirect.and_then(|id| self.read.get(&id)) {
            Some(entry) => Arc::clone(entry),
            None => {
                let entry = self.members(doc, oc).map(Arc::new);
                if let (Some(id), Some(entry)) = (indirect, &entry) {
                    self.read.insert(id, Arc::clone(entry));
                }
                entry.unwrap_or_default()
            }
        };
        Mark {
            object,
            membership: oc.membership,
            entry,
        }
    }

    /// A read of what `oc` says, charged to the call; `None`: past the bound. `Layers::members`
    /// names the same groups whatever the states, so the reading without `/OCProperties` serves
    /// for the layers.
    fn members(&mut self, doc: &Document, oc: &OcValue<'_>) -> Option<Entry> {
        if !self.charge(1) {
            return None;
        }
        let bound = self.bound;
        let walked = &mut self.walked;
        let mut limited = false;
        let read = doc.layers_ignored().members_metered(oc.raw, &mut |items| {
            walk(walked, bound, items, &mut limited)
        });
        if limited {
            self.call_limited = true;
            return None;
        }
        match read {
            Ok(groups) => {
                if !self.charge(groups.len()) {
                    return None;
                }
                let mut layers: Vec<usize> = groups
                    .iter()
                    .filter_map(|group| self.index.get(group).copied())
                    .collect();
                layers.sort_unstable();
                layers.dedup();
                let printed = self.printed(oc)?;
                Some(Entry {
                    layers,
                    printed,
                    expression: expression(doc, oc),
                })
            }
            Err(error) => {
                if !self.read_failed {
                    self.read_failed = true;
                    self.notes.push((
                        error.code(),
                        format!(
                            "forms: the layers of optional content {} are not read: {error}",
                            named(oc)
                        ),
                    ));
                }
                Some(Entry {
                    expression: expression(doc, oc),
                    ..Entry::default()
                })
            }
        }
    }

    /// Content under `oc` prints, as the engine draws the page; `Some(None)` when that is not
    /// read, with one note per call; `None`: past the bound. The warnings of the evaluation are
    /// dropped: the first run gives those of what prints.
    fn printed(&mut self, oc: &OcValue<'_>) -> Option<Option<bool>> {
        let bound = self.bound;
        let walked = &mut self.walked;
        let mut limited = false;
        let read = self.verdicts.visible_metered(oc.raw, &mut |items| {
            walk(walked, bound, items, &mut limited)
        });
        if limited {
            self.call_limited = true;
            return None;
        }
        Some(match read {
            Ok(read) => Some(read.value.visible),
            Err(error) => {
                if !self.verdict_failed {
                    self.verdict_failed = true;
                    self.notes.push((
                        error.code(),
                        format!(
                            "forms: whether optional content {} prints is not read: {error}",
                            named(oc)
                        ),
                    ));
                }
                None
            }
        })
    }

    /// The `info.limit` note of the call, once, if a placement or a read was past the bound.
    pub fn note(&self) -> Option<String> {
        self.call_limited.then(|| {
            format!(
                "forms: more than {} items (placements, optional content) in the call; further ones are not listed",
                self.bound
            )
        })
    }

    /// The forms listed, ordered by id.
    pub fn finish(self) -> Vec<FormData> {
        self.listed.into_values().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(number: u64, skipped: bool) -> Record {
        Record {
            id: Some(ObjId::new(10, 0)),
            matrix: IDENTITY,
            bbox: [0.0, 0.0, 1.0, 1.0],
            piece_info: false,
            number,
            skipped,
            visible: true,
            oc: Vec::new(),
        }
    }

    /// Recording is charged to the per-page bound.
    #[test]
    fn recording_is_bounded() {
        let doc = crate::pages::tests::file(&[]);
        let verdicts = doc.layers_absent();
        let mut forms = Forms::new(&[], &verdicts, 8);
        forms.start_page(1);
        forms.enter(Kind::Page);
        for _ in 0..9 {
            forms.region(root(0, true));
        }
        assert_eq!(forms.run.nodes.len(), 8);
        assert_eq!(forms.notes.len(), 1);
        assert!(forms.notes[0].1.contains("more than 8 items"));
        assert!(forms.notes[0].1.contains("on page 1"));
    }

    /// T3 `oc_reset_per_run`: a marked content level left open by one run (page 1; the first run
    /// of page 2) reaches no placement of the next.
    #[test]
    fn oc_reset_per_run() {
        let open = Mark {
            object: Some([20, 0]),
            membership: false,
            entry: Arc::new(Entry {
                layers: vec![0],
                printed: Some(true),
                expression: false,
            }),
        };
        let doc = crate::pages::tests::file(&[]);
        let verdicts = doc.layers_absent();
        let mut forms = Forms::new(&[ObjId::new(20, 0)], &verdicts, FORM_ITEMS);
        forms.start_page(1);
        forms.enter(Kind::Page);
        forms.mark(Some(open.clone()));
        forms.end_page();
        forms.start_page(2);
        forms.enter(Kind::Page);
        forms.region(root(0, true));
        assert!(forms.run.nodes[0].oc.is_empty(), "page 2 after page 1");
        forms.mark(Some(open));
        forms.set_aside();
        forms.enter(Kind::Page);
        forms.region(root(0, true));
        assert!(
            forms.run.nodes[0].oc.is_empty(),
            "the second run after the first"
        );
        forms.end_page();
        let listed = forms.finish();
        assert_eq!(listed.len(), 1);
        let placements = &listed[0].placements;
        assert_eq!(placements.len(), 1, "page 2: the second run's root");
        assert!(placements.iter().all(|placed| placed.oc.is_empty()));
    }
    /// The entries of the marked content of a run.
    struct Marks<'f, 'd> {
        forms: Forms<'f>,
        doc: &'d Document,
        entries: Vec<Mark>,
    }

    impl ifpdf_content::Sink for Marks<'_, '_> {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}

        fn oc_mark(&mut self, oc: Option<OcValue<'_>>) {
            self.entries
                .extend(oc.map(|oc| self.forms.entry(self.doc, &oc)));
        }
    }

    /// The arrays read for an entry are charged, twice an entry (its groups, its answer),
    /// whatever they leave: the second OCMD on the shared array is not read.
    #[test]
    fn walked_arrays_are_bounded() {
        let ocmd = b"<</Type /OCMD /OCGs 12 0 R>>".to_vec();
        let content = "/OC /A BDC EMC /OC /B BDC EMC";
        let doc = crate::pages::tests::file(&[
            (
                3,
                b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
                  /Resources <</Properties <</A 10 0 R /B 11 0 R>>>>>>"
                    .to_vec(),
            ),
            (
                4,
                format!(
                    "<</Length {}>>\nstream\n{content}\nendstream",
                    content.len()
                )
                .into_bytes(),
            ),
            (10, ocmd.clone()),
            (11, ocmd),
            (12, format!("[{}]", "20 0 R ".repeat(1_000)).into_bytes()),
            (20, b"<</Type /OCG /Name (L)>>".to_vec()),
        ]);
        let verdicts = doc.layers_ignored();
        let mut marks = Marks {
            forms: Forms::new(&[ObjId::new(20, 0)], &verdicts, 3_000),
            doc: &doc,
            entries: Vec::new(),
        };
        let page = doc.page(1).expect("page 1").expect("the page");
        let mut interpreter =
            ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
                .expect("interpreter")
                .value;
        interpreter.set_census_forms(true);
        interpreter
            .census_measured(&page, &mut marks)
            .0
            .expect("run");
        let read: Vec<_> = marks
            .entries
            .iter()
            .map(|mark| (&mark.entry.layers[..], mark.entry.printed))
            .collect();
        assert_eq!(read, [(&[0][..], Some(true)), (&[][..], None)]);
        let note = marks.forms.note().expect("the note of the call");
        assert!(note.contains("more than 3000 items"), "{note}");
    }

    /// 200 marks on one membership dictionary of 500 layers share its entry.
    #[test]
    fn marks_share_the_entry_of_their_value() {
        use crate::texts::count::{Kind, take};
        let groups: Vec<ObjId> = (0..500).map(|at| ObjId::new(1_000 + at, 0)).collect();
        let list: String = groups.iter().map(|id| format!("{} 0 R ", id.num)).collect();
        let mut objects = vec![
            (
                4,
                crate::pages::tests::stream("", &"/OC /A BDC EMC ".repeat(200)),
            ),
            (10, format!("<</Type /OCMD /OCGs [{list}]>>").into_bytes()),
        ];
        for id in &groups {
            objects.push((id.num, b"<</Type /OCG /Name (L)>>".to_vec()));
        }
        let keys = "/Contents 4 0 R /Resources <</Properties <</A 10 0 R>>>>".to_string();
        let doc = crate::pages::tests::paged(&[keys], &objects);
        let verdicts = doc.layers_ignored();
        let mut marks = Marks {
            forms: Forms::new(&groups, &verdicts, FORM_ITEMS),
            doc: &doc,
            entries: Vec::new(),
        };
        let page = doc.page(1).expect("page 1").expect("the page");
        let mut interpreter =
            ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
                .expect("interpreter")
                .value;
        interpreter.set_census_forms(true);
        take(Kind::Layers);
        interpreter
            .census_measured(&page, &mut marks)
            .0
            .expect("run");
        let layers = take(Kind::Layers);
        assert_eq!(marks.entries.len(), 200);
        assert!(
            marks
                .entries
                .iter()
                .all(|mark| mark.entry.layers.len() == 500)
        );
        assert!(layers <= 2_000, "{layers}");
    }
}
