//! A page: inheritable attributes (§7.7.3.3, Table 30), boxes (§14.11.2), rotation, `/UserUnit`,
//! resources.
use std::borrow::Cow;
use std::collections::BTreeMap;

use ifpdf_cos::{Body, Dict, Error, Name, ObjId, Object, Store, Warning};

use crate::Read;
use crate::document::Document;
use crate::omitted::{Omissions, Omitted, Painted};
use crate::read::{
    ABSENT, GS_REPAIR, Got, NullItem, Nulls, Reach, Reader, STOP, Unusable, kind_of, loop_refusal,
    malformed, missing_note, number, warning,
};
use crate::resources::Resources;
use crate::tree::{
    CROP, Deref, Link, MEDIA, NoBox, PageEntry, RESOURCES, ROTATE, Raw, Record, Target, chain_of,
    follow, other_object, other_type, target,
};
use crate::value::{Step, Value, empty};

/// The greatest page side that Ghostscript 10.08.0 still draws: 524,292 pt with `/UserUnit` in a
/// `float`, as in gs: 524,292.03 in a `float` is 524,292, gs is clean; 524,292.05 — no longer.
///
const GS_PAGE_LIMIT: f32 = 524_292.0;

/// The warning of an external stream file that gives no data: the stream is skipped (ISO
/// 32000-2, 7.3.8.2).
const EXTERNAL_FILE: &str = "pdf.external_file";

/// Whether a `/Contents` stream is skipped under the gs reading, its note written. An external file
/// that gives no data (7.3.8.2) skips it with `pdf.external_file`; a filter the engine cannot read
/// ([`ifpdf_cos::File::unreadable_filter`]) skips it with `pdf.gs_repair`, as gs draws no such
/// stream. The stop variant refuses both. Without the gs reading the part stays listed: the
/// interpreter skips a part whose external file gives no data before decoding it, and Transfer and
/// the content edits still see it. The external file is checked against the file size limit only:
/// the interpreter checks it again against what its run left of the decode budget (ruling 6).
///
fn skipped_part(
    reader: &mut Reader<'_>,
    doc: &Document,
    place: Option<ObjId>,
    part: &Value,
    skipped: &mut Omissions,
) -> Result<bool, Error> {
    let file = reader.file();
    let Some(stream) = part.stream().filter(|_| reader.gs_reading) else {
        return Ok(false);
    };
    let (code, text) = match doc.external_file(&stream.dict, usize::MAX) {
        Some(Err(text)) => (
            EXTERNAL_FILE,
            format!("/Contents: external stream file {text}"),
        ),
        Some(Ok(_)) => return Ok(false),
        None => {
            let unreadable = file.file().and_then(|f| f.unreadable_filter(&stream.dict));
            let Some(name) = unreadable else {
                return Ok(false);
            };
            (
                GS_REPAIR,
                format!("/Contents: stream with the filter {name}"),
            )
        }
    };
    if reader.gs_stop {
        return Err(malformed(file, place, format!("{text}{STOP}")));
    }
    let (text, reason, clause) = match code {
        GS_REPAIR => (format!("{text} skipped"), "stream_data", "ISO 32000-2 7.4"),
        _ => (
            format!("{text}: the stream is skipped"),
            "external_file",
            "ISO 32000-2 7.3.8.2",
        ),
    };
    let note = warning(file, code, place, text);
    skipped.push(Omitted::read(
        Painted::Stream,
        reason,
        Some(clause),
        &note,
        part.id(),
    ));
    reader.warn(note);
    Ok(true)
}

/// The record of a content stream the page names and the file does not have, with the note `note`.
fn absent_stream(note: &Warning, object: Option<ObjId>) -> Omitted {
    let clause = Some("ISO 32000-2 7.7.3.3");
    Omitted::read(Painted::Stream, "resource_kind", clause, note, object)
}

/// A page side outside the gs reference. As in gs, in a `float`: the corners, their difference and
/// the multiplication by `/UserUnit` (`[0.03 0 524292.06 100]` — in `f64` 524,292.03, in a `float`
/// 524,292.0625, gs does not draw). The order of the multiplication by `/UserUnit` in gs is not
/// measured. A `float` overflow is also outside the reference.
fn beyond_gs(first: f64, second: f64, user_unit: f64) -> bool {
    let side = (second as f32 - first as f32).abs() * user_unit as f32;
    side.is_nan() || side > GS_PAGE_LIMIT
}

/// A page box (§14.11.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum BoxKind {
    Media,
    Crop,
    Bleed,
    Trim,
    Art,
}

impl BoxKind {
    pub(crate) fn key(self) -> &'static str {
        match self {
            BoxKind::Media => "MediaBox",
            BoxKind::Crop => "CropBox",
            BoxKind::Bleed => "BleedBox",
            BoxKind::Trim => "TrimBox",
            BoxKind::Art => "ArtBox",
        }
    }
}

/// Normalized: left ≤ right, bottom ≤ top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
    pub top: f64,
}

impl Rect {
    pub(crate) fn width(&self) -> f64 {
        self.right - self.left
    }

    pub(crate) fn height(&self) -> f64 {
        self.top - self.bottom
    }

    /// All four numbers are finite (neither infinite nor NaN).
    pub fn is_finite(&self) -> bool {
        [self.left, self.bottom, self.right, self.top]
            .iter()
            .all(|value| value.is_finite())
    }

    /// The rectangle has zero area: `left == right` or `bottom == top`, compared as stored. An
    /// inverted rectangle (`left > right` or `bottom > top`) is not of zero area, and a NaN never
    /// compares equal.
    pub fn is_zero_area(&self) -> bool {
        self.left == self.right || self.bottom == self.top
    }
}

/// As in the file: `[x1 y1 x2 y2]`, the order of corners does not change (§7.9.5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corners(pub [f64; 4]);

impl Corners {
    pub fn normalized(&self) -> Rect {
        let [x1, y1, x2, y2] = self.0;
        Rect {
            left: x1.min(x2),
            bottom: y1.min(y2),
            right: x1.max(x2),
            top: y1.max(y2),
        }
    }
}

/// Each coordinate into the MediaBox limits along its axis: for a non-empty intersection that is
/// the intersection, for an empty one — a rectangle of zero area at the edge (§14.11.2).
fn clip(corners: Corners, media: Rect) -> Rect {
    let rect = corners.normalized();
    let x = |value: f64| value.max(media.left).min(media.right);
    let y = |value: f64| value.max(media.bottom).min(media.top);
    Rect {
        left: x(rect.left),
        bottom: y(rect.bottom),
        right: x(rect.right),
        top: y(rect.top),
    }
}

/// A document page: the attributes of the `page` step are checked, the rest is read by its own
/// calls. The page dictionary is not copied.
#[derive(Clone, Debug)]
pub struct Page<'a> {
    doc: &'a Document,
    number: usize,
    value: Value,
    media: Corners,
    crop: Option<Corners>,
    rotate: u16,
    user_unit: f64,
    /// The numbers of MediaBox, CropBox and `/UserUnit` as gs reads them ([`Page::gs_box`]).
    gs: GsNumbers,
    resources: Resources<'a>,
    warnings: Vec<Warning>,
}

#[derive(Clone, Copy, Debug)]
struct GsNumbers {
    media: [Num; 4],
    crop: Option<[Num; 4]>,
    user_unit: Num,
}

/// A page dictionary read without the page model ([`Document::page_dict`]): the dictionary, its
/// object number (`None` for a dictionary direct in `/Kids`) and the object that holds it.
pub type PageDict = (Dict, Option<ObjId>, ObjId);

impl Document {
    /// Page `number` from 1; outside `1..=page_count()` — `None`.
    pub fn page(&self, number: usize) -> Option<Result<Page<'_>, Error>> {
        let entry = self.tree.pages.get(number.checked_sub(1)?)?;
        Some(Page::read(self, number, entry))
    }

    /// The dictionary of the page `number` from 1, its object number (`None` for a dictionary
    /// direct in `/Kids`) and the object that holds it ([`Page::holder`]), read without the page
    /// model: no inherited attribute, box, rotation or resource is read, so a page whose box
    /// [`Document::page`] refuses reads here. Outside `1..=page_count()` — `None`. The
    /// dictionary is a copy; [`Document::page_value`] gives the page without one.
    pub fn page_dict(&self, number: usize) -> Option<Result<PageDict, Error>> {
        let page = self.page_value(number)?;
        Some(page.map(|page| {
            let dict = page.dict().cloned().unwrap_or_default();
            (dict, page.id(), page.holder())
        }))
    }

    /// The page `number` from 1 as a value, read as [`Document::page_dict`] reads it, without a
    /// copy of its dictionary: [`Value::dict`], [`Value::id`] (`None` for a dictionary direct in
    /// `/Kids`) and [`Value::holder`]. Outside `1..=page_count()` — `None`.
    pub fn page_value(&self, number: usize) -> Option<Result<Value, Error>> {
        let entry = self.tree.pages.get(number.checked_sub(1)?)?;
        let file = &self.store;
        let read = || {
            let record = self
                .tree
                .records
                .get(entry.record)
                .ok_or_else(|| malformed(file, None, "no page entry"))?;
            let parsed = match &record.pinned {
                Some(pinned) => pinned.0.clone(),
                None => self.reader().get(record.holder)?.ok_or_else(|| {
                    malformed(file, Some(record.holder), "page object is missing")
                })?,
            };
            Ok(Value::new(parsed, record.holder, record.path.clone()))
        };
        Some(read())
    }

    /// Checks that the `/MediaBox` and `/CropBox` the page `number` from 1 takes, as
    /// [`Document::page`] finds them (its own entry or one inherited by the run, a reference or a
    /// chain followed to its end), are not arrays of other than four items (ISO 32000-2 §7.9.5:
    /// a rectangle is an array of four numbers): such an array is the `pdf.malformed` error
    /// [`Document::page`] gives there. Every other value, absent, null, of another type or with
    /// bad items included, is `Ok`: no other entry of the page is read, so a page whose box
    /// [`Document::page`] refuses for another reason passes. Outside `1..=page_count()` — `None`.
    ///
    pub fn check_box_arrays(&self, number: usize) -> Option<Result<(), Error>> {
        let entry = self.tree.pages.get(number.checked_sub(1)?)?;
        let check = |key: usize, name: &str| -> Result<(), Error> {
            let Some(record) = self
                .tree
                .holding(entry, key)
                .and_then(|link| self.tree.records.get(link.record))
            else {
                return Ok(());
            };
            let raw = match record.attrs.get(key) {
                Some(Raw::Value(Object::Ref(id))) => {
                    match follow(&mut self.reader(), Some(&self.tree.derefs), *id) {
                        Target::At(_, Deref::Object(raw)) => Cow::Owned(raw),
                        _ => return Ok(()),
                    }
                }
                Some(raw) => Cow::Borrowed(raw),
                None => return Ok(()),
            };
            let len = match raw.as_ref() {
                Raw::Value(Object::Array(items)) => items.len(),
                Raw::Bad { kind, len } if *kind == "array" => *len,
                _ => return Ok(()),
            };
            if len == 4 {
                return Ok(());
            }
            Err(malformed(
                &self.store,
                Some(record.holder),
                format!("/{name} is an array of {len} items, not of 4"),
            ))
        };
        Some(check(MEDIA, "MediaBox").and_then(|()| check(CROP, "CropBox")))
    }

    /// The page `number` that Ghostscript does not draw, with its `pdf.gs_repair` note, in the
    /// default reading ([`Document::open`], [`Document::open_with`]) and the gs reading
    /// ([`Document::open_gs_reading`]): the `/MediaBox` it takes in the run
    /// ([`Document::set_run`]), own or inherited, is a direct array of 4 items, numbers but at
    /// least one direct `null` or reference to an undefined object (ISO 32000-2 §7.9.5,
    /// §7.3.10), or numbers but at least one reference to a reference chain that loops, or numbers
    /// but at least one reference to a reference chain that ends at an object-stream member that
    /// is a single reference. Judged from the open view, no object read. `None` for any other
    /// page, a number outside the pages, and under the stop variant of the gs reading
    /// ([`Document::open_gs_reading_stop`]: such a page refuses). [`Document::page`] still refuses
    /// such a page in every reading.
    ///
    pub fn skipped_by_gs(&self, number: usize) -> Option<Warning> {
        if self.gs_stop() {
            return None;
        }
        let entry = self.tree.pages.get(number.checked_sub(1)?)?;
        let link = self.tree.holding(entry, MEDIA)?;
        let holder = self.tree.records.get(link.record)?.holder;
        let text = match self.tree.gs_null_item(&self.store, link.record, MEDIA) {
            Some(item) => format!(
                "page {number}: /MediaBox item {item} is null or refers to an undefined object: \
                 the page is not drawn"
            ),
            None => match self.tree.gs_loop_item(link.record, MEDIA) {
                Some((item, at)) => format!(
                    "page {number}: /MediaBox item {item} refers to a reference chain that loops \
                     at object {}: the page is not drawn",
                    crate::read::number(at)
                ),
                None => {
                    let (item, member) = self.tree.gs_member_item(link.record, MEDIA)?;
                    let what = format!("page {number}: /MediaBox item {item}");
                    format!("{}: the page is not drawn", member_text(&what, member))
                }
            },
        };
        Some(warning(&self.store, GS_REPAIR, Some(holder), text))
    }
}

/// A box number: exact (`f64` by the standard) and as Ghostscript reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Num {
    exact: f64,
    //
    //
    gs: f64,
    /// Beyond the gs reading limit: for a real |integer part| ≥ 2³¹, for an integer |n| > 2³² − 1.
    beyond: bool,
}

fn num_of(object: &Object) -> Option<Num> {
    match object {
        Object::Int(value) => Some(Num {
            exact: *value as f64,
            gs: *value as f64,
            beyond: value.unsigned_abs() > u64::from(u32::MAX),
        }),
        Object::Real(real) => {
            let (gs, beyond) = real.gs();
            Some(Num {
                exact: real.value(),
                gs: if beyond { real.value() } else { f64::from(gs) },
                beyond,
            })
        }
        _ => None,
    }
}

/// A rectangle: an array of exactly 4 numbers, the items may be references. `derefs` — the objects
/// read at open; a reference outside them is read by `reader`.
pub(crate) fn rect_of(
    reader: &mut Reader<'_>,
    object: Option<&Object>,
    key: &str,
    place: Option<ObjId>,
    derefs: Option<&BTreeMap<ObjId, Deref>>,
) -> Result<Corners, Error> {
    rect_nums(reader, object, key, place, derefs, None).map(|nums| Corners(nums.map(|n| n.exact)))
}

/// What a page box read met past its item references.
struct Met {
    /// The page: the note of a member read as an integer stands there.
    page: ObjId,
    /// The first item that refers to a reference chain: the object it names and the object at the
    /// chain's end.
    chain: Option<(ObjId, ObjId)>,
    /// An item that refers to a reference chain that loops makes the box absent, not a refusal:
    /// the page's own `/CropBox`, `/BleedBox`, `/TrimBox`, `/ArtBox` and an ancestor's
    /// `/CropBox`; never a `/MediaBox`.
    loops: bool,
    /// The first such item: its index and the object where the chain loops. The numbers read are
    /// then no box.
    looped: Option<(usize, ObjId)>,
    /// The box is the page's own (with `loops`): an item that refers to a reference chain ending
    /// at a single-reference member makes it absent; under an ancestor's `/CropBox` that member
    /// is the integer N (D1 (c)).
    own: bool,
    /// The first item of the page's own box that refers to a reference chain ending at a
    /// single-reference member: its index and the member. The numbers read are then no box.
    ends: Option<(usize, ObjId)>,
}

impl Met {
    fn new(page: ObjId) -> Met {
        Met {
            page,
            chain: None,
            loops: false,
            looped: None,
            own: false,
            ends: None,
        }
    }

    /// A box whose item loop reads as no box; `own`: the page's own box.
    fn boxed(page: ObjId, own: bool) -> Met {
        Met {
            loops: true,
            own,
            ..Met::new(page)
        }
    }

    /// An item read makes the box absent: a loop, or a chain that ends at a member under the
    /// page's own box.
    fn absent(&self) -> bool {
        self.looped.is_some() || self.ends.is_some()
    }
}

/// The same with the numbers as gs reads them. `met`: the rectangle is a page box, whose item
/// references are followed past a chain and, under the gs reading, read a member that is a single
/// reference as an integer (D3); without it an item reference is read one level.
fn rect_nums(
    reader: &mut Reader<'_>,
    object: Option<&Object>,
    key: &str,
    place: Option<ObjId>,
    derefs: Option<&BTreeMap<ObjId, Deref>>,
    mut met: Option<&mut Met>,
) -> Result<[Num; 4], Error> {
    let file = reader.file();
    let Some(Object::Array(items)) = object else {
        return Err(malformed(
            file,
            place,
            format!("/{key} is not an array: {}", kind_of(object)),
        ));
    };
    if items.len() != 4 {
        return Err(malformed(
            file,
            place,
            format!("/{key} is an array of {} items, not of 4", items.len()),
        ));
    }
    let mut corners = [Num {
        exact: 0.0,
        gs: 0.0,
        beyond: false,
    }; 4];
    for (index, (slot, item)) in corners.iter_mut().zip(items).enumerate() {
        let missing = |id: ObjId| {
            malformed(
                file,
                place,
                format!("/{key} item refers to a missing object {}", number(id)),
            )
        };
        let value = match (item, met.as_deref_mut()) {
            (Object::Ref(id), Some(met)) => {
                let value = item_num(reader, derefs, (index, *id), key, place, met)?;
                // An item loop under a box gs reads as absent, or a chain that ends at a member
                // under the page's own box: no box, the caller's reading.
                if met.absent() {
                    return Ok(corners);
                }
                value
            }
            //
            //
            (Object::Ref(id), None) if derefs.is_some_and(|derefs| derefs.contains_key(id)) => {
                match derefs.and_then(|derefs| derefs.get(id)) {
                    Some(Deref::Missing) => return Err(missing(*id)),
                    Some(Deref::Failed(error)) => return Err(error.clone()),
                    Some(Deref::Object(Raw::Value(object))) => num_of(object),
                    _ => None,
                }
            }
            (Object::Ref(id), None) => {
                let parsed = reader.get(*id)?.ok_or_else(|| {
                    malformed(
                        file,
                        place,
                        format!("/{key} item refers to a missing object {}", number(*id)),
                    )
                })?;
                match &parsed.body {
                    Body::Object(object) => num_of(object),
                    Body::Stream(_) => None,
                }
            }
            (other, _) => num_of(other),
        };
        *slot = value
            .filter(|value| value.exact.is_finite())
            .ok_or_else(|| malformed(file, place, format!("/{key} item is not a number")))?;
    }
    Ok(corners)
}

/// What the reference `id` gives past a chain: from the objects read at open, else walked through
/// `reader`.
fn reach<'a>(
    reader: &mut Reader<'_>,
    derefs: Option<&'a BTreeMap<ObjId, Deref>>,
    id: ObjId,
) -> Target<Cow<'a, Deref>> {
    match derefs.and_then(|derefs| target(derefs, id)) {
        Some(Target::At(end, deref)) => Target::At(end, Cow::Borrowed(deref)),
        Some(Target::Loop(at)) => Target::Loop(at),
        None => match follow(reader, derefs, id) {
            Target::At(end, deref) => Target::At(end, Cow::Owned(deref)),
            Target::Loop(at) => Target::Loop(at),
        },
    }
}

/// An item reference of a page box, past a chain: a direct reference to an undefined object
/// refuses as before, a chain that ends at null or at an undefined object is no number, a loop
/// refuses, or with `met.loops` is recorded in `met.looped`. A member of an object stream that
/// is a single reference `N G R`, named by the item itself, is the integer N, with its note at
/// the page, in every reading (D3). At the end of a chain such a member is recorded in
/// `met.ends` under the page's own box, is the integer N under an ancestor's `/CropBox` (D1 (c))
/// and refuses under a `/MediaBox`, under the stop variant with [`STOP`] (D1 (d)).
///
fn item_num(
    reader: &mut Reader<'_>,
    derefs: Option<&BTreeMap<ObjId, Deref>>,
    (index, id): (usize, ObjId),
    key: &str,
    place: Option<ObjId>,
    met: &mut Met,
) -> Result<Option<Num>, Error> {
    let file = reader.file();
    let (end, deref) = match reach(reader, derefs, id) {
        Target::Loop(at) if met.loops => {
            met.looped = Some((index, at));
            return Ok(None);
        }
        Target::Loop(at) => return Err(loop_refusal(file, place, &format!("/{key} item"), at)),
        Target::At(end, deref) => (end, deref),
    };
    if end != id && met.chain.is_none() {
        met.chain = Some((id, end));
    }
    Ok(match deref.as_ref() {
        Deref::Missing if end == id => {
            return Err(malformed(
                file,
                place,
                format!("/{key} item refers to a missing object {}", number(id)),
            ));
        }
        Deref::Failed(error) => match single_of(reader, error, id, end, met.loops && !met.own) {
            Some(reference) => {
                reader.warn(single_note(file, met.page, end, reference));
                num_of(&Object::Int(i64::from(reference.num)))
            }
            None if end != id && error.is_single_reference() && met.loops => {
                met.ends = Some((index, end));
                return Ok(None);
            }
            None if end != id && error.is_single_reference() && reader.gs_stop => {
                let text = member_text(&format!("/{key} item {index}"), end);
                return Err(malformed(file, place, format!("{text}{STOP}")));
            }
            None => return Err(error.clone()),
        },
        Deref::Object(Raw::Value(object)) => num_of(object),
        _ => None,
    })
}

/// The reference `N G` the member `member` of an object stream holds when the refusal `error` of
/// its read says its value is a single reference: gs reads it as the integer N, and so does every
/// reading. Only when the reference `entry` names the member itself, or with `chained` at the end
/// of a chain (the page's own `/CropBox`; an ancestor's `/CropBox` or `/Rotate`); a chain that
/// ends at one under the page's own `/BleedBox`, `/TrimBox`, `/ArtBox`, `/Rotate` or `/UserUnit`
/// is the absent key, its caller's reading ([`member_chain`]), and any other keeps the refusal, as
/// the standard (§7.5.7). `None` for another error or such a chain.
///
fn single_of(
    reader: &Reader<'_>,
    error: &Error,
    entry: ObjId,
    member: ObjId,
    chained: bool,
) -> Option<ObjId> {
    if !error.is_single_reference() || (entry != member && !chained) {
        return None;
    }
    reader.file().single_reference(member)
}

/// Where [`Attributes::resolve_raw`] reads a member of an object stream that is a single
/// reference as the integer N, in every reading.
#[derive(Clone, Copy, PartialEq)]
enum Single {
    /// Nowhere: its read refuses.
    No,
    /// Named by the entry's reference or at the end of its chain.
    Chained,
    /// Named by the entry's reference itself; at the end of its chain the page's own key `/KEY`
    /// is absent, with [`member_chain`] at the page.
    Own(&'static str),
}

/// A loop under a page box key read as no box in every reading, as gs reads it: the note at the
/// object that holds it.
fn looped_box(file: &Store, place: Option<ObjId>, key: &str, at: ObjId) -> Warning {
    warning(
        file,
        "pdf.gs_reading",
        place,
        format!(
            "/{key} refers to a reference chain that loops at object {}: read as no /{key}",
            number(at)
        ),
    )
}

/// The page's own key `/KEY` that refers to a reference chain ending at the single-reference
/// member `member`, read as no `/KEY` in every reading, as gs reads it: the note at the page.
///
fn member_chain(file: &Store, page: Option<ObjId>, key: &str, member: ObjId) -> Warning {
    warning(
        file,
        "pdf.gs_reading",
        page,
        format!(
            "/{key} refers to a reference chain that ends at object {}, a compressed object that \
             is a single reference: read as no /{key}",
            number(member)
        ),
    )
}

/// The start of a note or refusal of `what` that refers to a reference chain ending at the
/// single-reference member `member`.
pub(crate) fn member_text(what: &str, member: ObjId) -> String {
    format!(
        "{what} refers to a reference chain that ends at object {}, a compressed object that is a \
         single reference",
        number(member)
    )
}

/// An item of the box `/KEY` that refers to a reference chain ending at the single-reference
/// member `member`, read as no `/KEY` in every reading, as gs reads it: the note at the object
/// that holds it.
fn member_item(
    file: &Store,
    place: Option<ObjId>,
    key: &str,
    (item, member): (usize, ObjId),
) -> Warning {
    let text = member_text(&format!("/{key} item {item}"), member);
    warning(
        file,
        "pdf.gs_reading",
        place,
        format!("{text}: read as no /{key}"),
    )
}

/// An item of the box `/KEY` that refers to a reference chain looping at `at`, read as no `/KEY`
/// in every reading, as gs reads it: the note at the object that holds it.
fn looped_item(
    file: &Store,
    place: Option<ObjId>,
    key: &str,
    (item, at): (usize, ObjId),
) -> Warning {
    warning(
        file,
        "pdf.gs_reading",
        place,
        format!(
            "/{key} item {item} refers to a reference chain that loops at object {}: read as no \
             /{key}",
            number(at)
        ),
    )
}

/// The page-level note of a member read as an integer.
fn single_note(file: &Store, page: ObjId, member: ObjId, reference: ObjId) -> Warning {
    warning(
        file,
        GS_REPAIR,
        Some(page),
        format!(
            "object {} is a compressed object that is a single reference to {}: read as the \
             integer {}",
            number(member),
            number(reference),
            reference.num
        ),
    )
}

/// A box of another type than an array, read as no box in every reading: the note at the object
/// that holds it.
fn not_a_rectangle(file: &Store, place: Option<ObjId>, key: &str, kind: &str) -> Warning {
    warning(
        file,
        "pdf.gs_reading",
        place,
        format!(
            "/{key} is not an array: {kind} (ISO 32000-2 Table 31: a rectangle): read as no \
             /{key}"
        ),
    )
}

/// `pdf.by_standard` at the page `page` for its own entry, or a box item, `what` that refers to a
/// reference chain: the standard reads the object at the chain's end; what gs does is in
/// `docs/guide/compatibility.md`.
fn chained(file: &Store, page: ObjId, what: &str, (first, end): (ObjId, ObjId)) -> Warning {
    warning(
        file,
        "pdf.by_standard",
        Some(page),
        format!(
            "standard: {what} refers to object {}, whose value is a reference: the value is object \
             {} at the chain's end (§7.3.10)",
            number(first),
            number(end)
        ),
    )
}

/// The box and `/UserUnit` by Ghostscript's number reading: a real is the `float32` value of the gs
/// parse, an integer is exact. The render reference needs it; exact numbers are in
/// [`Page::declared`] and [`Page::user_unit`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GsBox {
    /// Corners in file order.
    pub corners: [f64; 4],
    /// The page `/UserUnit`; missing — 1.
    pub user_unit: f64,
}

/// The rotation by the Ghostscript rule in the working range: the integer part toward zero, a
/// multiple of 90 toward zero, modulo 360. Exact on the whole `i64` and in `f64`.
fn rotate_int(value: i64) -> u16 {
    let rest = (value % 360).abs();
    let quarter = rest / 90 * 90;
    let signed = if value < 0 { -quarter } else { quarter };
    signed.rem_euclid(360) as u16
}

fn rotate_real(value: f64) -> u16 {
    let whole = value.trunc();
    // `%` on `f64` is fmod: exact for integer values of any size.
    let rest = whole.abs() % 360.0;
    let quarter = (rest / 90.0).floor() as i64 * 90;
    let signed = if whole < 0.0 { -quarter } else { quarter };
    signed.rem_euclid(360) as u16
}

impl<'a> Page<'a> {
    fn read(doc: &'a Document, number: usize, entry: &'a PageEntry) -> Result<Page<'a>, Error> {
        let file = &doc.store;
        let mut reader = doc.reader();
        let record = doc
            .tree
            .records
            .get(entry.record)
            .ok_or_else(|| malformed(file, None, "no page entry"))?;
        // A direct page — from the holder pinned at open: the node is not parsed anew on each
        // page. An indirect one — its own object, its parse is paid for by the run.
        let parsed = match &record.pinned {
            Some(pinned) => pinned.0.clone(),
            None => reader
                .get(record.holder)?
                .ok_or_else(|| malformed(file, Some(record.holder), "page object is missing"))?,
        };
        let value = Value::new(parsed, record.holder, record.path.clone());
        let (media_gs, crop_gs, rotate, user_unit_gs, resources) = {
            let mut attributes = Attributes {
                doc,
                number,
                entry,
                page: record,
                reader: &mut reader,
            };
            let media = attributes.media()?;
            (
                media,
                attributes.crop(media)?,
                attributes.rotate()?,
                attributes.user_unit()?,
                attributes.resources(&value)?,
            )
        };
        let media = Corners(media_gs.map(|n| n.exact));
        let crop = crop_gs.map(|nums| Corners(nums.map(|n| n.exact)));
        let user_unit = user_unit_gs.exact;
        let [x1, y1, x2, y2] = media.0;
        if beyond_gs(x1, x2, user_unit) || beyond_gs(y1, y2, user_unit) {
            reader.warn(warning(
                file,
                "pdf.gs_limit",
                Some(record.holder),
                "MediaBox width or height with /UserUnit exceeds 524 292 pt; size by the standard",
            ));
        }
        Ok(Page {
            doc,
            number,
            value,
            media,
            crop,
            rotate,
            user_unit,
            gs: GsNumbers {
                media: media_gs,
                crop: crop_gs,
                user_unit: user_unit_gs,
            },
            resources,
            warnings: reader.warnings,
        })
    }

    /// The page number from 1.
    pub fn number(&self) -> usize {
        self.number
    }

    /// `None` — a direct dictionary in `/Kids`.
    pub fn id(&self) -> Option<ObjId> {
        self.value.id()
    }

    /// The object that holds the page dictionary: its number, and for a direct dictionary in
    /// `/Kids` the nearest indirect object it lies in: a node, an indirect `/Kids` array (`/Kids 7
    /// 0 R`) or, if the node is direct too, the nearest indirect object above it. Taken from the
    /// opening tree, does not depend on the cache.
    pub fn holder(&self) -> ObjId {
        self.value.holder()
    }

    pub fn dict(&self) -> &Dict {
        self.value.dict().unwrap_or_else(|| empty())
    }

    /// The page dictionary as a value.
    pub(crate) fn value(&self) -> &Value {
        &self.value
    }

    pub(crate) fn document(&self) -> &'a Document {
        self.doc
    }

    /// MediaBox, normalized.
    pub fn media_box(&self) -> Rect {
        self.media.normalized()
    }

    /// The effective CropBox: the given one or the MediaBox, clamped to the MediaBox.
    pub fn crop_box(&self) -> Rect {
        clip(self.crop.unwrap_or(self.media), self.media.normalized())
    }

    /// 0, 90, 180 or 270.
    pub fn rotate(&self) -> u16 {
        self.rotate
    }

    pub fn user_unit(&self) -> f64 {
        self.user_unit
    }

    pub fn resources(&self) -> &Resources<'a> {
        &self.resources
    }

    /// Warnings of the `page` step.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    fn place(&self) -> Option<ObjId> {
        Some(self.value.holder())
    }

    /// The given box with corners in file order. Media and Crop — with inheritance, checked at
    /// `page`; Bleed, Trim, Art — the page's own keys, `null` — no key.
    pub fn declared(&self, kind: BoxKind) -> Result<Read<Option<Corners>>, Error> {
        let mut reader = self.doc.reader();
        let value = self.own_box(&mut reader, kind)?;
        Ok(reader.finish(value))
    }

    fn own_box(&self, reader: &mut Reader<'_>, kind: BoxKind) -> Result<Option<Corners>, Error> {
        match kind {
            BoxKind::Media => Ok(Some(self.media)),
            BoxKind::Crop => Ok(self.crop),
            _ => Ok(self
                .own_nums(reader, kind)?
                .map(|nums| Corners(nums.map(|n| n.exact)))),
        }
    }

    /// The page's own `/BleedBox`, `/TrimBox` or `/ArtBox` `kind` with numbers as gs reads them:
    /// one reading for [`Page::declared`], [`Page::effective`] and [`Page::gs_box`]. Absent,
    /// `null`, a reference to an undefined object and a chain that ends at one of these: no box. A
    /// value of another type than an array: no box with `pdf.gs_reading`, in every reading, as gs
    /// reads it. A reference chain is followed to its end, with `pdf.by_standard` where the box is
    /// read (D2); a chain that loops, or an item that refers to one, is no box, with
    /// `pdf.gs_reading`, in every reading. A member of an object stream that is a single
    /// reference, named by the entry itself, is the integer N, in every reading (D3); a chain that
    /// ends at one is no box, with `pdf.gs_reading`.
    ///
    fn own_nums(&self, reader: &mut Reader<'_>, kind: BoxKind) -> Result<Option<[Num; 4]>, Error> {
        let key = kind.key();
        let file = reader.file();
        let page = self.value.holder();
        let place = self.place();
        let derefs = &self.doc.tree.derefs;
        let other = |reader: &mut Reader<'_>, kind: &str| {
            reader.warn(not_a_rectangle(file, place, key, kind));
            Ok(None)
        };
        let Some(entry) = self.dict().get(key.as_bytes()) else {
            return Ok(None);
        };
        let mut chain = None;
        let value: Cow<'_, Object> = match entry {
            Object::Null => return Ok(None),
            Object::Ref(id) => {
                let (end, deref) = match reach(reader, Some(derefs), *id) {
                    Target::Loop(at) => {
                        reader.warn(looped_box(file, place, key, at));
                        return Ok(None);
                    }
                    Target::At(end, deref) => (end, deref),
                };
                if end != *id {
                    chain = Some((*id, end));
                }
                match deref.as_ref() {
                    Deref::Missing => {
                        reader.missing(place, &format!("/{key}"), end, ABSENT);
                        return Ok(None);
                    }
                    Deref::Failed(error) => match single_of(reader, error, *id, end, false) {
                        Some(reference) => {
                            reader.warn(single_note(file, page, end, reference));
                            return other(reader, "integer");
                        }
                        None if end != *id && error.is_single_reference() => {
                            reader.warn(member_chain(file, place, key, end));
                            return Ok(None);
                        }
                        None => return Err(error.clone()),
                    },
                    Deref::Stream => return other(reader, kind_of(None)),
                    Deref::Object(Raw::Value(Object::Null)) | Deref::Chain(_) => return Ok(None),
                    Deref::Object(raw) => {
                        if let Some(kind) = other_type(raw) {
                            return other(reader, kind);
                        }
                        match raw {
                            Raw::Value(object) => Cow::Owned(object.clone()),
                            Raw::Bad { len, .. } => {
                                return Err(malformed(
                                    file,
                                    place,
                                    format!("/{key} is an array of {len} items, not of 4"),
                                ));
                            }
                            Raw::Absent | Raw::Holder => return Ok(None),
                        }
                    }
                }
            }
            direct => match other_object(direct) {
                Some(kind) => return other(reader, kind),
                None => Cow::Borrowed(direct),
            },
        };
        let mut met = Met::boxed(page, true);
        let nums = rect_nums(
            reader,
            Some(&value),
            key,
            place,
            Some(derefs),
            Some(&mut met),
        )?;
        if let Some(looped) = met.looped {
            reader.warn(looped_item(file, place, key, looped));
            return Ok(None);
        }
        if let Some(ends) = met.ends {
            reader.warn(member_item(file, place, key, ends));
            return Ok(None);
        }
        if let Some(chain) = chain {
            let what = format!("/{key}");
            reader.warn(chained(file, page, &what, chain));
        }
        // An item by a chain: gs reads no such box.
        if let Some(item) = met.chain {
            let what = format!("a /{key} item");
            reader.warn(chained(file, page, &what, item));
        }
        Ok(Some(nums))
    }

    /// The given box and `/UserUnit` with numbers as gs reads them ([`GsBox`]); no box — `None`. A
    /// number beyond the gs reading limit is taken exact, with `pdf.gs_limit`.
    pub fn gs_box(&self, kind: BoxKind) -> Result<Read<Option<GsBox>>, Error> {
        let mut reader = self.doc.reader();
        let nums = match kind {
            BoxKind::Media => Some(self.gs.media),
            BoxKind::Crop => self.gs.crop,
            _ => self.own_nums(&mut reader, kind)?,
        };
        let Some(nums) = nums else {
            return Ok(reader.finish(None));
        };
        let unit = self.gs.user_unit;
        if nums.iter().chain([&unit]).any(|n| n.beyond) {
            let file = reader.file();
            reader.warn(warning(
                file,
                "pdf.gs_limit",
                self.place(),
                format!(
                    "number /{} or /UserUnit with |integer part| ≥ 2^31; value by the standard",
                    kind.key()
                ),
            ));
        }
        Ok(reader.finish(Some(GsBox {
            corners: nums.map(|n| n.gs),
            user_unit: unit.gs,
        })))
    }

    /// The effective box (§14.11.2, Table 30): Crop — the given one or Media; Bleed, Trim, Art —
    /// the given one or the effective Crop; everything except Media is clamped to the MediaBox.
    pub fn effective(&self, kind: BoxKind) -> Result<Read<Rect>, Error> {
        let mut reader = self.doc.reader();
        let media = self.media.normalized();
        let rect = match kind {
            BoxKind::Media => media,
            BoxKind::Crop => self.crop_box(),
            _ => match self.own_box(&mut reader, kind)? {
                Some(corners) => clip(corners, media),
                None => self.crop_box(),
            },
        };
        Ok(reader.finish(rect))
    }

    /// The `/Contents` streams in order (Table 30): a reference to a stream or an array of
    /// references to streams, direct or by reference. An empty array — `pdf.contents`; `null` and
    /// a reference to a missing object — the absent key, no streams (§7.3.7, §7.3.10); a
    /// dictionary, a non-stream in the array and an array item that refers to a missing object — a
    /// refusal. Under the gs reading ([`crate::Document::open_gs_reading`]) a null item of the
    /// array is skipped wherever it stands and the other streams are returned in array order, as
    /// for the array without the null items (ISO 32000-2 §7.7.3.3: the streams of the array are
    /// concatenated in order); Ghostscript draws no stream after such an item, so a stream read
    /// after one is reported with `pdf.beyond_gs`.
    pub fn contents(&self) -> Result<Read<Vec<Value>>, Error> {
        self.contents_omitted().map(|(read, _)| read)
    }

    /// [`Page::contents`] with the records of what the reader leaves out of the page content,
    /// each with the warning it gives: a part skipped (an external file that gives no data, a
    /// filter the engine cannot read, an unusable array item) or the whole content (an unusable
    /// `/Contents`, a direct integer).
    pub fn contents_omitted(&self) -> Result<(Read<Vec<Value>>, Omissions), Error> {
        let mut skipped = Omissions::default();
        let read = self.read_contents(&mut skipped)?;
        Ok((read, skipped))
    }

    fn read_contents(&self, skipped: &mut Omissions) -> Result<Read<Vec<Value>>, Error> {
        let mut reader = self.doc.reader();
        let file = reader.file();
        let place = self.place();
        let mut streams = Vec::new();
        // Under the stop variant null and a number past /Size refuse (`contents_n`,
        // `contents_beyond`), a free entry does not (`contents_m`). Under the gs reading a
        // member that is a single reference or a chain that loops is no content, as gs draws
        // it; the stop variant refuses.
        let got = match reader.key_or_unusable(&self.value, b"Contents")? {
            Ok(got) => got,
            Err(unusable) => {
                let text = unusable.text("/Contents");
                if reader.gs_stop {
                    return Err(malformed(file, place, format!("{text}{STOP}")));
                }
                let note = warning(
                    file,
                    GS_REPAIR,
                    place,
                    format!("{text}: no content is drawn"),
                );
                let record = Omitted::read(Painted::Stream, "resource_kind", None, &note, None);
                skipped.push(record);
                reader.warn(note);
                return Ok(reader.finish(streams));
            }
        };
        let absent = match got {
            Got::Missing(target) => Some(target),
            _ => None,
        };
        let Some(found) = reader.present_or_stop_got(got, place, "/Contents", false)? else {
            // The page names a content stream the file does not have: the note is the reader's.
            if let Some(target) = absent {
                let note = missing_note(file, place, "/Contents", target, ABSENT);
                skipped.push(absent_stream(&note, Some(target)));
            }
            return Ok(reader.finish(streams));
        };
        if found.stream().is_some() {
            if !skipped_part(&mut reader, self.doc, place, &found, skipped)? {
                streams.push(found);
            }
            return Ok(reader.finish(streams));
        }
        let len = match found.object() {
            Some(Object::Array(items)) => items.len(),
            // A direct integer under the gs reading is no content, as gs draws it; the stop
            // variant refuses.
            Some(Object::Int(_))
                if reader.gs_reading
                    && matches!(self.dict().get(b"Contents"), Some(Object::Int(_))) =>
            {
                let text = "/Contents is a direct integer";
                if reader.gs_stop {
                    return Err(malformed(file, place, format!("{text}{STOP}")));
                }
                let note = warning(
                    file,
                    GS_REPAIR,
                    place,
                    format!("{text}: no content is drawn"),
                );
                let record = Omitted::read(Painted::Stream, "resource_kind", None, &note, None);
                skipped.push(record);
                reader.warn(note);
                return Ok(reader.finish(streams));
            }
            other => {
                return Err(malformed(
                    file,
                    place,
                    format!(
                        "/Contents is neither a stream nor an array: {}",
                        kind_of(other)
                    ),
                ));
            }
        };
        if len == 0 {
            reader.warn(warning(
                file,
                "pdf.contents",
                place,
                "empty /Contents array (Table 30): no streams",
            ));
        }
        // A stream by number — once per call: a repeat is a clone.
        let mut known: BTreeMap<ObjId, usize> = BTreeMap::new();
        // The null items under the gs reading: skipped wherever they stand. gs draws no stream
        // after the first of them: the collector is told of each stream read, and its note says
        // whether the array is read as gs reads it or beyond it.
        let mut nulls = Nulls::read_past("/Contents");
        for index in 0..len {
            let raw = match found.object() {
                Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
                _ => None,
            };
            if let Some(seen) = raw
                .and_then(|id| known.get(&id))
                .and_then(|&at| streams.get(at))
            {
                nulls.passed();
                let seen = seen.clone();
                streams.push(seen);
                continue;
            }
            // Under the gs reading an item that names a member that is a single reference is
            // skipped as a null item; a loop too.
            let got = match reader.item_or_unusable(&found, index, true)? {
                Ok(got) => got,
                Err(unusable) => {
                    let text = unusable.text("/Contents item");
                    if reader.gs_stop {
                        return Err(malformed(file, place, format!("{text}{STOP}")));
                    }
                    let note = warning(
                        file,
                        GS_REPAIR,
                        place,
                        format!("{text}: the item is skipped"),
                    );
                    let record = Omitted::read(Painted::Stream, "resource_kind", None, &note, raw);
                    skipped.push(record);
                    reader.warn(note);
                    nulls.add(
                        index,
                        match unusable {
                            Unusable::Member(member, reference) => {
                                NullItem::Member(member, reference)
                            }
                            Unusable::Loop(at) => NullItem::Loop(at),
                        },
                    );
                    continue;
                }
            };
            // Under the stop variant the item refuses as in the default reading.
            let mut tail = "";
            if let Some(item) = reader.null_item(&got, raw.is_none()) {
                if !reader.stops(item) {
                    nulls.add(index, item);
                    continue;
                }
                tail = STOP;
            }
            match got {
                Got::Found(item) if item.stream().is_some() => {
                    // The item alone is skipped (`uf_cont_arr`).
                    if skipped_part(&mut reader, self.doc, place, &item, skipped)? {
                        continue;
                    }
                    nulls.passed();
                    // An item by a reference chain: gs draws no stream from it on.
                    if let (Some(first), Some(end)) = (raw, item.id())
                        && first != end
                    {
                        nulls.chained(index, first, end);
                    }
                    if let Some(id) = raw {
                        known.insert(id, streams.len());
                    }
                    streams.push(item);
                }
                Got::Found(item) => {
                    return Err(malformed(
                        file,
                        place,
                        format!(
                            "/Contents item is not a stream: {}{tail}",
                            kind_of(item.object())
                        ),
                    ));
                }
                Got::Missing(target) => {
                    return Err(malformed(
                        file,
                        place,
                        format!(
                            "/Contents item refers to a missing object {}{tail}",
                            number(target)
                        ),
                    ));
                }
                Got::Absent => return Err(malformed(file, place, "no /Contents item")),
            }
        }
        // One record for each item without its object, under the one note of the array.
        if let Some(absent) = nulls.absent(file, place) {
            for item in 0..absent.count {
                let object = (item == 0).then_some(absent.first);
                skipped.push(absent_stream(&absent.note, object));
            }
        }
        nulls.finish(&mut reader, place, None);
        Ok(reader.finish(streams))
    }

    /// The page `/Group`; `null` and a reference to a missing object — the absent key (§7.3.7,
    /// §7.3.10); a non-dictionary — a refusal.
    pub fn group(&self) -> Result<Read<Option<Value>>, Error> {
        let mut reader = self.doc.reader();
        let file = reader.file();
        // Under the stop variant null and undefined refuse (`group_m`, `group_n`).
        let group =
            match reader.present_or_stop(&self.value, b"Group", self.place(), "/Group", true)? {
                None => None,
                Some(found)
                    if found.stream().is_none()
                        && matches!(found.object(), Some(Object::Dict(_))) =>
                {
                    Some(found)
                }
                Some(found) => {
                    return Err(malformed(
                        file,
                        self.place(),
                        format!(
                            "page /Group is not a dictionary: {}",
                            kind_of(found.object())
                        ),
                    ));
                }
            };
        Ok(reader.finish(group))
    }
}

/// The inheritable attributes of one page from the entries of the source nodes.
struct Attributes<'r, 'd> {
    doc: &'d Document,
    /// The page number from 1.
    number: usize,
    entry: &'d PageEntry,
    page: &'d Record,
    reader: &'r mut Reader<'d>,
}

/// `null` for a value by reference without a copy.
static NULL: Object = Object::Null;

/// The attribute value after dereferencing a reference from an entry. It refers to the document's
/// entry, not copies it: a huge name in an attribute is not copied on each page.
///
enum Resolved<'d> {
    Null,
    /// A reference to an undefined object: null (§7.3.10); the caller warns or refuses.
    Missing(ObjId),
    Object(&'d Object),
    /// An object by reference, past a reference chain: the object at its end.
    Parsed(ObjId, std::sync::Arc<ifpdf_cos::Parsed>),
    /// A value made by the reader: the integer N of a member of an object stream that is a single
    /// reference `N G R`, under the gs reading.
    Owned(Object),
    Stream,
    Bad {
        kind: &'static str,
        len: usize,
    },
    Holder,
    /// A reference chain that loops at this object.
    Loop(ObjId),
}

impl<'d> Resolved<'d> {
    /// A value of the raw kind: direct from the entry or read by reference at open.
    fn of(raw: &'d Raw) -> Resolved<'d> {
        match raw {
            Raw::Absent | Raw::Value(Object::Null) => Resolved::Null,
            Raw::Value(object) => Resolved::Object(object),
            Raw::Bad { kind, len } => Resolved::Bad { kind, len: *len },
            Raw::Holder => Resolved::Holder,
        }
    }

    /// The word of a box value of another type than an array; `None` for an array, null, a
    /// missing object and a loop.
    fn other(&self) -> Option<&'static str> {
        match self {
            Resolved::Object(object) => other_object(object),
            Resolved::Owned(object) => other_object(object),
            Resolved::Parsed(_, parsed) => match &parsed.body {
                Body::Object(object) => other_object(object),
                Body::Stream(_) => Some(kind_of(None)),
            },
            Resolved::Stream => Some(kind_of(None)),
            Resolved::Bad { kind, .. } => (*kind != "array").then_some(*kind),
            Resolved::Null | Resolved::Missing(_) | Resolved::Holder | Resolved::Loop(_) => None,
        }
    }
}

/// The entries a page attribute was taken past: some null, some a reference to an undefined
/// object.
#[derive(Clone, Copy, Default)]
struct Passed {
    null: bool,
    missing: bool,
}

impl Passed {
    fn any(self) -> bool {
        self.null || self.missing
    }
}

impl<'d> Attributes<'_, 'd> {
    /// The entry the page takes for the attribute `key` — MediaBox, CropBox or `/Rotate`
    /// (§7.7.3.4): the first entry of its chain whose value is not passed. The entries were judged
    /// at open (`Link`): no walk of the chain. Passed references to an undefined object give one
    /// `pdf.missing_object` per key: the nearest one with the tail of the absent key, and the count
    /// of the further ones on the path when there are any (a page read does not cost one note per
    /// passed entry).
    fn taken(&mut self, key: usize, what: &str) -> (Option<&'d Record>, Passed) {
        let doc = self.doc;
        let tree = &doc.tree;
        let chain = self.entry.read.get(key).copied().flatten();
        let Some(top) = chain.and_then(|index| tree.links.get(index)) else {
            return (None, Passed::default());
        };
        let passed = Passed {
            null: top.null,
            missing: top.missing.is_some(),
        };
        let nearest = top
            .missing
            .and_then(|index| tree.links.get(index))
            .and_then(|link| tree.records.get(link.record))
            .and_then(|record| match record.attrs.get(key) {
                // The undefined object at the end of a chain.
                Some(Raw::Value(Object::Ref(id))) => match target(&tree.derefs, *id) {
                    Some(Target::At(end, _)) => Some((record.holder, end)),
                    _ => Some((record.holder, *id)),
                },
                _ => None,
            });
        if let Some((holder, target)) = nearest {
            let mark = self.reader.mark();
            self.nearest_missing(what, (mark, holder, target), top.missed);
        }
        let record = top
            .held
            .and_then(|index| tree.links.get(index))
            .and_then(|link| tree.records.get(link.record));
        (record, passed)
    }

    /// `pdf.missing_object` of the nearest of the `missed` entries of the key `what` that refer to
    /// missing objects: its place among the warnings, its holder and the undefined object.
    fn nearest_missing(
        &mut self,
        what: &str,
        (mark, holder, target): (usize, ObjId, ObjId),
        missed: usize,
    ) {
        let tail = match missed.saturating_sub(1) {
            0 => ABSENT.into(),
            further => format!(
                "{ABSENT}; further {what} entries above it on the page's path that refer to missing objects: {further}"
            ),
        };
        let note = missing_note(&self.doc.store, Some(holder), what, target, &tail);
        self.reader.warn_at(mark, note);
    }

    /// `pdf.by_standard` at the page: `name` taken from an ancestor past `passed`; `gs` is
    /// what Ghostscript does there.
    fn by_standard(&mut self, name: &str, passed: Passed) {
        let why = match (passed.null, passed.missing) {
            (true, true) => "null and a reference to a missing object (§7.3.10) are",
            (false, true) => "a reference to a missing object is null (§7.3.10), so it is",
            _ => "null is",
        };
        self.reader.warn(warning(
            &self.doc.store,
            "pdf.by_standard",
            Some(self.page.holder),
            format!(
                "standard: /{name} {why} an absent key (§7.3.7), /{name} is inherited from an ancestor (§7.7.3.4)"
            ),
        ));
    }

    /// The raw value of the source; a reference is dereferenced, a missing one is
    /// `Resolved::Missing`. `single`: [`Attributes::resolve_raw`].
    fn resolve(
        &mut self,
        record: &'d Record,
        key: usize,
        single: Single,
    ) -> Result<Resolved<'d>, Error> {
        match record.attrs.get(key) {
            Some(raw) => self.resolve_raw(raw, single),
            None => Ok(Resolved::Null),
        }
    }

    /// The raw value; a reference — by the objects read at open, past a chain to its end, and
    /// outside them (`/Resources`) — through `reader`. By `single`, in every reading a member of
    /// an object stream that is a single reference `N G R` is the integer N, with its note at the
    /// page (D3), or, at the end of a chain under the page's own key, `Resolved::Null` with
    /// [`member_chain`]; otherwise its read refuses.
    fn resolve_raw(&mut self, raw: &'d Raw, single: Single) -> Result<Resolved<'d>, Error> {
        let doc = self.doc;
        if let Raw::Value(Object::Ref(id)) = raw
            && let Some(found) = target(&doc.tree.derefs, *id)
        {
            let (end, deref) = match found {
                Target::Loop(at) => return Ok(Resolved::Loop(at)),
                Target::At(end, deref) => (end, deref),
            };
            return match deref {
                Deref::Missing => Ok(Resolved::Missing(end)),
                Deref::Failed(error) => {
                    match (single != Single::No)
                        .then(|| single_of(self.reader, error, *id, end, single == Single::Chained))
                        .flatten()
                    {
                        Some(reference) => {
                            let note = single_note(&doc.store, self.page.holder, end, reference);
                            self.reader.warn(note);
                            Ok(Resolved::Owned(Object::Int(i64::from(reference.num))))
                        }
                        None => match single {
                            Single::Own(key) if end != *id && error.is_single_reference() => {
                                let page = Some(self.page.holder);
                                self.reader.warn(member_chain(&doc.store, page, key, end));
                                Ok(Resolved::Null)
                            }
                            _ => Err(error.clone()),
                        },
                    }
                }
                Deref::Stream => Ok(Resolved::Stream),
                Deref::Object(Raw::Value(Object::Null)) | Deref::Chain(_) => {
                    Ok(Resolved::Object(&NULL))
                }
                Deref::Object(raw) => Ok(Resolved::of(raw)),
            };
        }
        Ok(match raw {
            Raw::Absent => Resolved::Null,
            Raw::Value(Object::Null) => Resolved::Null,
            // Past a reference chain.
            Raw::Value(Object::Ref(id)) => match self.reader.reach(*id, true)? {
                Reach::At(end, Some(parsed)) => Resolved::Parsed(end, parsed),
                Reach::At(end, None) => Resolved::Missing(end),
                Reach::Loop(at) => Resolved::Loop(at),
            },
            Raw::Value(object) => Resolved::Object(object),
            Raw::Bad { kind, len } => Resolved::Bad { kind, len: *len },
            Raw::Holder => Resolved::Holder,
        })
    }

    /// A rectangle from a resolved value; its item references past a chain.
    fn rect(
        &mut self,
        resolved: &Resolved<'_>,
        name: &str,
        place: ObjId,
        met: &mut Met,
    ) -> Result<[Num; 4], Error> {
        let file = &self.doc.store;
        let derefs = Some(&self.doc.tree.derefs);
        let met = Some(met);
        match resolved {
            Resolved::Object(object) => {
                rect_nums(self.reader, Some(object), name, Some(place), derefs, met)
            }
            Resolved::Owned(object) => {
                rect_nums(self.reader, Some(object), name, Some(place), derefs, met)
            }
            Resolved::Loop(at) => Err(loop_refusal(file, Some(place), &format!("/{name}"), *at)),
            Resolved::Parsed(_, parsed) => match &parsed.body {
                Body::Object(object) => {
                    rect_nums(self.reader, Some(object), name, Some(place), derefs, met)
                }
                Body::Stream(_) => {
                    Err(malformed(file, Some(place), format!("/{name} is a stream")))
                }
            },
            Resolved::Stream => Err(malformed(file, Some(place), format!("/{name} is a stream"))),
            Resolved::Missing(id) => Err(malformed(
                file,
                Some(place),
                format!("/{name} refers to a missing object {}", number(*id)),
            )),
            Resolved::Bad { kind, len } if *kind == "array" => Err(malformed(
                file,
                Some(place),
                format!("/{name} is an array of {len} items, not of 4"),
            )),
            Resolved::Bad { kind, .. } => Err(malformed(
                file,
                Some(place),
                format!("/{name} is not an array: {kind}"),
            )),
            Resolved::Null | Resolved::Holder => Err(malformed(
                file,
                Some(place),
                format!("/{name} has no value"),
            )),
        }
    }

    /// MediaBox: required, inherited past passed entries; none — a refusal; a zero width or height
    /// — a refusal. Taken past a passed entry — `pdf.by_standard`: gs uses its own page size with
    /// an error. Under the gs reading a page with no `/MediaBox` as gs reads it takes `[0 0 W H]`,
    /// W × H the current page size of [`Document::set_page_sizes`], with `pdf.gs_repair`. The
    /// page's own entry or an item, own or an ancestor's, that refers to a reference chain is read
    /// at the chain's end, with `pdf.by_standard`.
    ///
    fn media(&mut self) -> Result<[Num; 4], Error> {
        let file = &self.doc.store;
        let (record, passed) = self.taken(MEDIA, "/MediaBox");
        if let Some(corners) = self.gs_no_box() {
            return Ok(corners);
        }
        let Some(record) = record else {
            let text = if passed.any() {
                "the page and its ancestors have no /MediaBox but null or a missing object (§7.3.7, §7.3.10)"
            } else {
                "the page and its ancestors have no /MediaBox"
            };
            return Err(malformed(file, Some(self.page.holder), text));
        };
        let place = record.holder;
        // A `/MediaBox` entry that refers to a member that is a single reference refuses here:
        // the gs reading takes such a page as L2 above.
        let resolved = self.resolve(record, MEDIA, Single::No)?;
        let mut met = Met::new(self.page.holder);
        let corners = self.rect(&resolved, "MediaBox", place, &mut met)?;
        let rect = Corners(corners.map(|n| n.exact)).normalized();
        if rect.width() == 0.0 || rect.height() == 0.0 {
            return Err(malformed(
                file,
                Some(place),
                "/MediaBox has zero width or height",
            ));
        }
        if passed.any() {
            self.by_standard("MediaBox", passed);
        }
        if std::ptr::eq(record, self.page)
            && let Some(chain) = record.attrs.get(MEDIA).and_then(|raw| self.chain(raw))
        {
            self.reader
                .warn(chained(file, self.page.holder, "/MediaBox", chain));
        }
        // An item by a chain, own or an ancestor's: gs does not draw the page.
        if let Some(chain) = met.chain {
            let what = "a /MediaBox item";
            self.reader
                .warn(chained(file, self.page.holder, what, chain));
        }
        Ok(corners)
    }

    /// The reference chain the raw value `raw` refers to.
    fn chain(&self, raw: &Raw) -> Option<(ObjId, ObjId)> {
        chain_of(&self.doc.tree.derefs, raw)
    }

    /// The media box of a page with no `/MediaBox` as Ghostscript reads it: `[0 0 W H]`, W × H
    /// the current page size, with its page-level note. Such pages are recorded only under the gs
    /// reading ([`crate::tree::NoBox`]).
    fn gs_no_box(&mut self) -> Option<[Num; 4]> {
        let doc = self.doc;
        let kind = *doc.tree.no_box.get(&self.number.checked_sub(1)?)?;
        let [width, height] = doc.page_size(self.number);
        let size = format!("the current page size {width} x {height} is used");
        let text = match kind {
            NoBox::Absent => format!("page has no /MediaBox: {size}"),
            NoBox::SingleReference(id) => format!(
                "/MediaBox refers to object {}, a compressed object that is a single reference: \
                 read as no /MediaBox; {size}",
                number(id)
            ),
            NoBox::Other(kind) => {
                format!("/MediaBox is not an array: {kind}: read as no /MediaBox; {size}")
            }
            NoBox::Loop(at) => format!(
                "/MediaBox refers to a reference chain that loops at object {}: read as no \
                 /MediaBox; {size}",
                number(at)
            ),
        };
        self.reader
            .warn(warning(&doc.store, GS_REPAIR, Some(self.page.holder), text));
        let num = |value: f64| Num {
            exact: value,
            gs: f64::from(value as f32),
            beyond: false,
        };
        Some([num(0.0), num(0.0), num(width), num(height)])
    }

    /// CropBox, inherited past passed entries; none — no CropBox. Taken past a passed entry and not
    /// equal to the MediaBox `media` — `pdf.by_standard`: gs has no CropBox there. The entry it
    /// takes of another type than an array: no CropBox, with `pdf.gs_reading`, in every reading.
    /// The page's own entry that refers to a reference chain is read at the chain's end, with
    /// `pdf.by_standard` where its clip differs from the MediaBox (D2). The entry it takes that
    /// refers to a chain that loops: no CropBox, not inherited past it, with `pdf.gs_reading`, in
    /// every reading; so is an item that refers to such a chain. The entry it takes by a chain that
    /// ends at a single-reference member is the integer N, a CropBox of another type, in every
    /// reading (the page's own). A direct array with an item gs reads as no number is the MediaBox,
    /// with `pdf.gs_repair`, in every reading, when no `/CropBox` stands above its entry on the
    /// path the run gives the page (also where `/CropBox` differs on the page's paths).
    ///
    ///
    fn crop(&mut self, media: [Num; 4]) -> Result<Option<[Num; 4]>, Error> {
        let (record, passed) = self.taken(CROP, "/CropBox");
        let Some(record) = record else {
            return Ok(None);
        };
        if let Some(item) = self.gs_null_crop() {
            self.reader.warn(warning(
                &self.doc.store,
                GS_REPAIR,
                Some(self.page.holder),
                format!(
                    "/CropBox item {item} is null or refers to an undefined object: the media box \
                     is used"
                ),
            ));
            return Ok(Some(media));
        }
        let file = &self.doc.store;
        let media = Corners(media.map(|n| n.exact));
        let place = record.holder;
        // A chain that ends at a single-reference member too: the page's own entry and an
        // ancestor's.
        let resolved = self.resolve(record, CROP, Single::Chained)?;
        // A loop: no CropBox, not inherited past it, in every reading.
        if let Resolved::Loop(at) = resolved {
            self.reader
                .warn(looped_box(file, Some(place), "CropBox", at));
            return Ok(None);
        }
        if let Some(kind) = resolved.other() {
            self.reader
                .warn(not_a_rectangle(file, Some(place), "CropBox", kind));
            return Ok(None);
        }
        let own = std::ptr::eq(record, self.page);
        let mut met = Met::boxed(self.page.holder, own);
        let corners = self.rect(&resolved, "CropBox", place, &mut met)?;
        if let Some(looped) = met.looped {
            self.reader
                .warn(looped_item(file, Some(place), "CropBox", looped));
            return Ok(None);
        }
        // An item of the page's own `/CropBox` by a chain that ends at a member: no CropBox, not
        // inherited past it.
        if let Some(ends) = met.ends {
            self.reader
                .warn(member_item(file, Some(place), "CropBox", ends));
            return Ok(None);
        }
        let media = media.normalized();
        let clipped = clip(Corners(corners.map(|n| n.exact)), media) != media;
        if passed.any() && clipped {
            self.by_standard("CropBox", passed);
        }
        if clipped
            && own
            && let Some(chain) = record.attrs.get(CROP).and_then(|raw| self.chain(raw))
        {
            self.reader
                .warn(chained(file, self.page.holder, "/CropBox", chain));
        }
        // An item by a chain, own or an ancestor's; the run order does not enter.
        if clipped && let Some(item) = met.chain {
            self.reader
                .warn(chained(file, self.page.holder, "a /CropBox item", item));
        }
        Ok(Some(corners))
    }

    /// The item of the page's `/CropBox` that gs reads as no number, where gs draws the page at its
    /// MediaBox: in every reading, nothing above the entry that holds it, that entry the one the
    /// run gives the page, also where `/CropBox` differs on the page's paths.
    ///
    fn gs_null_crop(&self) -> Option<usize> {
        let tree = &self.doc.tree;
        let link = tree.holding(self.entry, CROP)?;
        if link.up.is_some() {
            return None;
        }
        tree.gs_null_item(&self.doc.store, link.record, CROP)
    }

    /// `/Rotate`, inherited past passed entries; none — 0. Taken past a passed entry and not 0 —
    /// `pdf.by_standard`: gs rotates by 0 there.
    fn rotate(&mut self) -> Result<u16, Error> {
        let (record, passed) = self.taken(ROTATE, "/Rotate");
        // Under the stop variant a page without its own `/Rotate` that passes an ancestor's null or
        // undefined one refuses; the page's own passed entry does not stop (`rot_m`, `rot_n`,
        // `rot_n_anc`; `p95-rotate_m_anc`).
        if self.reader.gs_stop
            && passed.any()
            && matches!(self.page.attrs.get(ROTATE), Some(Raw::Absent))
        {
            return Err(malformed(
                &self.doc.store,
                Some(self.page.holder),
                format!(
                    "/Rotate inherited from an ancestor whose entry is null or refers to a missing object{STOP}"
                ),
            ));
        }
        let Some(record) = record else {
            return Ok(0);
        };
        let rotate = self.rotate_of(record)?;
        if passed.any() && rotate != 0 {
            self.by_standard("Rotate", passed);
        }
        // The page's own entry that refers to a reference chain.
        if rotate != 0
            && std::ptr::eq(record, self.page)
            && let Some(chain) = record.attrs.get(ROTATE).and_then(|raw| self.chain(raw))
        {
            let file = &self.doc.store;
            self.reader
                .warn(chained(file, self.page.holder, "/Rotate", chain));
        }
        Ok(rotate)
    }

    /// The `/Rotate` of the entry `record` by the Ghostscript rule: a name and other types — 0; not
    /// a multiple of 90 or real — `pdf.rotate`; outside the Ghostscript working range — also
    /// `pdf.gs_limit`, the value exact by the formula. A reference chain is read at its end; one
    /// that loops — 0 with `pdf.rotate`. One that ends at a single-reference member is the integer
    /// N under an ancestor's entry and 0 (no `/Rotate`) under the page's own, as gs reads them
    /// (`cos_anc_rot90` 90, `cos_rot90` 0).
    fn rotate_of(&mut self, record: &'d Record) -> Result<u16, Error> {
        let file = &self.doc.store;
        let place = Some(record.holder);
        let single = if std::ptr::eq(record, self.page) {
            Single::Own("Rotate")
        } else {
            Single::Chained
        };
        let resolved = self.resolve(record, ROTATE, single)?;
        if let Resolved::Null = resolved {
            return Ok(0);
        }
        if let Resolved::Loop(at) = resolved {
            self.reader.warn(warning(
                file,
                "pdf.rotate",
                place,
                format!(
                    "/Rotate refers to a reference chain that loops at object {}: rotation 0",
                    number(at)
                ),
            ));
            return Ok(0);
        }
        let object = match &resolved {
            Resolved::Object(object) => Some(*object),
            Resolved::Owned(object) => Some(object),
            Resolved::Parsed(_, parsed) => match &parsed.body {
                Body::Object(object) => Some(object),
                Body::Stream(_) => None,
            },
            _ => None,
        };
        let mut warn = |code: &'static str, text: String| {
            self.reader.warn(warning(file, code, place, text));
        };
        let (rotate, exact, limit) = match object {
            Some(Object::Int(value)) => (
                rotate_int(*value),
                value % 90 == 0,
                value.unsigned_abs() > 2_000_000_000,
            ),
            Some(Object::Real(value)) => {
                let value = value.value();
                if !value.is_finite() {
                    warn(
                        "pdf.rotate",
                        String::from(
                            "/Rotate is not an integer multiple of 90 (Table 30): rotation 0",
                        ),
                    );
                    warn(
                        "pdf.gs_limit",
                        String::from("/Rotate is outside the number range; rotation 0"),
                    );
                    return Ok(0);
                }
                (rotate_real(value), false, value.abs() >= 16_777_216.0)
            }
            other => {
                let kind = match (&resolved, other) {
                    (Resolved::Bad { kind, .. }, _) => kind,
                    (_, other) => kind_of(other),
                };
                warn(
                    "pdf.rotate",
                    format!("/Rotate is not a number ({kind}): rotation 0"),
                );
                return Ok(0);
            }
        };
        if !exact {
            warn(
                "pdf.rotate",
                format!("/Rotate is not an integer multiple of 90 (Table 30): rotation {rotate}"),
            );
        }
        if limit {
            warn(
                "pdf.gs_limit",
                format!(
                    "/Rotate above 2 000 000 000 in absolute value (a real: at least 2^24); rotation {rotate} exactly by the formula"
                ),
            );
        }
        Ok(rotate)
    }

    /// `/UserUnit` — only on a page (Table 30): none or `null` — 1.0; ≤ 0 — a refusal; another type
    /// — `pdf.user_unit` and 1.0, as in Ghostscript. The raw value is from the page entry, the
    /// reference was read at open. A reference chain is read at its end, with `pdf.by_standard`
    /// when the value is not 1; one that loops — 1.0 with `pdf.user_unit`; one that ends at a
    /// single-reference member — 1.0, no `/UserUnit`, as gs reads it.
    fn user_unit(&mut self) -> Result<Num, Error> {
        const ONE: Num = Num {
            exact: 1.0,
            gs: 1.0,
            beyond: false,
        };
        let file = &self.doc.store;
        let place = Some(self.page.holder);
        let resolved = self.resolve_raw(&self.page.user_unit, Single::Own("UserUnit"))?;
        let kind = match &resolved {
            Resolved::Loop(at) => {
                self.reader.warn(warning(
                    file,
                    "pdf.user_unit",
                    place,
                    format!(
                        "/UserUnit refers to a reference chain that loops at object {}: 1.0",
                        number(*at)
                    ),
                ));
                return Ok(ONE);
            }
            Resolved::Null => return Ok(ONE),
            Resolved::Missing(target) => {
                self.reader.missing(place, "/UserUnit", *target, ABSENT);
                return Ok(ONE);
            }
            Resolved::Object(Object::Null) => return Ok(ONE),
            Resolved::Object(object) => kind_of(Some(object)),
            Resolved::Owned(object) => kind_of(Some(object)),
            Resolved::Parsed(_, parsed) => match &parsed.body {
                Body::Object(Object::Null) => return Ok(ONE),
                Body::Object(object) => kind_of(Some(object)),
                Body::Stream(_) => kind_of(None),
            },
            Resolved::Stream => kind_of(None),
            Resolved::Bad { kind, .. } => kind,
            Resolved::Holder => kind_of(None),
        };
        let number = match &resolved {
            Resolved::Object(object) => num_of(object),
            Resolved::Owned(object) => num_of(object),
            Resolved::Parsed(_, parsed) => match &parsed.body {
                Body::Object(object) => num_of(object),
                Body::Stream(_) => None,
            },
            _ => None,
        };
        let value = match number {
            Some(value) => Some(value),
            None => {
                self.reader.warn(warning(
                    file,
                    "pdf.user_unit",
                    place,
                    format!("/UserUnit is not a number ({kind}): 1.0"),
                ));
                return Ok(ONE);
            }
        };
        match value {
            Some(value) if value.exact > 0.0 && value.exact.is_finite() => {
                if value.exact != 1.0
                    && let Some(chain) = self.chain(&self.page.user_unit)
                {
                    let page = self.page.holder;
                    self.reader.warn(chained(file, page, "/UserUnit", chain));
                }
                Ok(value)
            }
            _ => Err(malformed(
                file,
                place,
                "/UserUnit is not a positive number (Table 30)",
            )),
        }
    }

    /// `/Resources` (§7.7.3.4): the nearest entry along the `/Kids` path whose value is neither
    /// null nor a reference to a null or to an undefined object (§7.3.7, §7.3.10); nowhere —
    /// `pdf.resources` and empty resources; a non-dictionary — a refusal. An ancestor's value
    /// taken past a null or missing entry — `pdf.by_standard`: gs draws such a page with no
    /// resources. Under the gs reading the entry the page takes, its own or an ancestor's taken
    /// past no such entry, that refers to a single-reference member or a loop is no resources,
    /// not inherited past it, with `pdf.gs_repair`; the stop variant refuses it.
    ///
    fn resources(&mut self, page: &Value) -> Result<Resources<'d>, Error> {
        let doc = self.doc;
        let file = &doc.store;
        // Passed entries: some null, some a reference to an undefined object.
        let mut null = false;
        let mut missed = 0usize;
        // The nearest missing one: the place of its note, its holder and the undefined object.
        let mut nearest = None;
        let mut at = self.entry.read.get(RESOURCES).copied().flatten();
        while let Some(Link { record, up, .. }) = at.and_then(|index| doc.tree.links.get(index)) {
            at = *up;
            let missing = missed > 0;
            #[cfg(test)]
            crate::steps::walked(1);
            let Some(record) = doc.tree.records.get(*record) else {
                continue;
            };
            // The page's own entry that is a direct integer, under the gs reading, is no
            // resources and the ancestors' are not inherited, as gs draws it; the stop variant
            // refuses.
            if std::ptr::eq(record, self.page)
                && self.reader.gs_reading
                && let Some(Raw::Value(Object::Int(_))) = record.attrs.get(RESOURCES)
            {
                let place = Some(record.holder);
                let text = "/Resources is a direct integer";
                if self.reader.gs_stop {
                    return Err(malformed(file, place, format!("{text}{STOP}")));
                }
                self.reader.warn(warning(
                    file,
                    GS_REPAIR,
                    place,
                    format!("{text}: read as no resources"),
                ));
                return Ok(Resources::empty(doc));
            }
            // A plain chain refuses under the stop variant on the page's own entry only
            // (`ch_res_root`: gs follows an ancestor's).
            //
            //
            //
            let own = std::ptr::eq(record, self.page);
            if self.reader.gs_reading
                && (own || !(null || missing))
                && let Some(Raw::Value(Object::Ref(id))) = record.attrs.get(RESOURCES)
            {
                let place = Some(record.holder);
                match self.reader.usable(*id, true)? {
                    Err(unusable) => {
                        let text = unusable.text("/Resources");
                        if self.reader.gs_stop {
                            return Err(malformed(file, place, format!("{text}{STOP}")));
                        }
                        self.reader.warn(warning(
                            file,
                            GS_REPAIR,
                            place,
                            format!("{text}: read as no resources"),
                        ));
                        return Ok(Resources::empty(doc));
                    }
                    Ok(got) if own => {
                        let end = match &got {
                            Got::Found(found) => found.id(),
                            Got::Missing(end) => Some(*end),
                            Got::Absent => None,
                        };
                        self.reader
                            .chain_stop(Some(*id), end, place, "/Resources")?;
                    }
                    Ok(_) => {}
                }
            }
            let resolved = self.resolve(record, RESOURCES, Single::No)?;
            let resolved = match resolved {
                Resolved::Null => {
                    null = true;
                    None
                }
                Resolved::Missing(target) => {
                    nearest = nearest.or(Some((self.reader.mark(), record.holder, target)));
                    missed += 1;
                    None
                }
                Resolved::Parsed(_, parsed)
                    if matches!(parsed.body, Body::Object(Object::Null)) =>
                {
                    null = true;
                    None
                }
                // The same null, already read for a page attribute (`tree.derefs`).
                Resolved::Object(Object::Null) => {
                    null = true;
                    None
                }
                other => Some(other),
            };
            let Some(resolved) = resolved else {
                // The entries above it are judged once for the document.
                let walked = doc.tree.above(*up, &mut self.reader.aside());
                let mark = doc.tree.tell(&walked, self.reader);
                let above = walked.all;
                null |= above.null;
                missed += above.missed;
                if nearest.is_none()
                    && let Some((record, target)) = above.missing
                    && let Some(record) = doc.tree.records.get(record)
                {
                    nearest = Some((mark, record.holder, target));
                }
                at = above.stop;
                continue;
            };
            if let Some(nearest) = nearest {
                self.nearest_missing("/Resources", nearest, missed);
            }
            let resources = self.found(page, record, resolved)?;
            if null || missing {
                let why = match (null, missing) {
                    (true, true) => "null and a reference to a missing object (§7.3.10) are",
                    (false, true) => "a reference to a missing object is null (§7.3.10), so it is",
                    _ => "null is",
                };
                self.reader.warn(warning(
                    file,
                    "pdf.by_standard",
                    Some(self.page.holder),
                    format!(
                        "standard: /Resources {why} an absent key (§7.3.7), resources are inherited from an ancestor (§7.7.3.4)"
                    ),
                ));
            }
            return Ok(resources);
        }
        if let Some(nearest) = nearest {
            self.nearest_missing("/Resources", nearest, missed);
        }
        let text = if null || missed > 0 {
            "the page and its ancestors have no /Resources but null or a missing object (§7.3.7, §7.3.10): resources are empty"
        } else {
            "the page and its ancestors have no /Resources (Table 30): resources are empty"
        };
        self.reader
            .warn(warning(file, "pdf.resources", Some(self.page.holder), text));
        Ok(Resources::empty(doc))
    }

    /// The resources of a holder whose value is neither null nor missing; a non-dictionary — a
    /// refusal.
    fn found(
        &mut self,
        page: &Value,
        record: &'d Record,
        resolved: Resolved<'d>,
    ) -> Result<Resources<'d>, Error> {
        let doc = self.doc;
        let file = &doc.store;
        let place = Some(record.holder);
        let refuse = |kind: &str| {
            malformed(
                file,
                place,
                format!("page /Resources is not a dictionary: {kind}"),
            )
        };
        match resolved {
            Resolved::Null => Err(refuse("null")),
            Resolved::Missing(target) => Err(malformed(
                file,
                place,
                format!("/Resources refers to a missing object {}", number(target)),
            )),
            Resolved::Parsed(id, parsed) => match &parsed.body {
                Body::Object(Object::Dict(_)) => Ok(Resources::new(doc, Value::whole(parsed, id))),
                Body::Object(other) => Err(refuse(kind_of(Some(other)))),
                Body::Stream(_) => Err(refuse("stream")),
            },
            Resolved::Holder if std::ptr::eq(record, self.page) => Ok(Resources::new(
                doc,
                page.child(Step::key(page.dict(), b"Resources")),
            )),
            Resolved::Holder => {
                // An inherited direct `/Resources` — from the node's pinned holder.
                //
                let parsed = match &record.pinned {
                    Some(pinned) => pinned.0.clone(),
                    None => self.reader.get(record.holder)?.ok_or_else(|| {
                        malformed(file, place, "object with /Resources is missing")
                    })?,
                };
                let mut path = record.path.clone();
                path.push(Step::Key(Name::new(b"Resources").into()));
                Ok(Resources::new(doc, Value::new(parsed, record.holder, path)))
            }
            Resolved::Object(object) => Err(refuse(kind_of(Some(object)))),
            Resolved::Owned(object) => Err(refuse(kind_of(Some(&object)))),
            Resolved::Loop(at) => Err(loop_refusal(file, place, "/Resources", at)),
            Resolved::Stream => Err(refuse("stream")),
            Resolved::Bad { kind, .. } => Err(refuse(kind)),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::{Duration, Instant};

    use crate::{Bytes, Document, Limits, Omissions, Repair};

    /// One page whose `/Contents` names a loop (4 → 5 → 4) `items` times and whose `/Annots`
    /// names one annotation with a looping `/AP` (7 → 8 → 7) `items` times, opened with the gs
    /// reading: every item is left out.
    pub(crate) fn repeats(items: usize) -> Document {
        let contents = "4 0 R ".repeat(items);
        let annots = "6 0 R ".repeat(items);
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents [{contents}] /Annots [{annots}] >>"
        );
        let objects: Vec<Vec<u8>> = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
            &page,
            "5 0 R",
            "4 0 R",
            "<< /Type /Annot /Subtype /Square /Rect [0 0 5 5] /AP 7 0 R >>",
            "8 0 R",
            "7 0 R",
        ]
        .iter()
        .map(|body| body.as_bytes().to_vec())
        .collect();
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
            .expect("the file opens")
    }

    /// The bound of a reader list: at most [`Omissions::MAX`] records, the rest counted, each
    /// item one occurrence.
    pub(crate) fn bounded(set: &Omissions, items: usize) {
        assert!(set.list.len() <= Omissions::MAX, "{}", set.list.len());
        assert_eq!(set.total(), items as u64);
    }

    /// The same bad `/Contents` item 10^4 times: one record per item, the list within its bound,
    /// in a fixed time.
    #[test]
    fn contents_repeats_stay_bounded() {
        let items = 10_000;
        let doc = repeats(items);
        let page = doc.page(1).expect("page 1").expect("page 1 reads");
        let start = Instant::now();
        let (read, set) = page.contents_omitted().expect("the contents read");
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(read.value.is_empty());
        bounded(&set, items);
        assert!(
            set.list
                .iter()
                .all(|record| record.reason == "resource_kind")
        );
    }
}
