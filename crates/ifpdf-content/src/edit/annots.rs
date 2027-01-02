//! Document annotations: keep, flatten or remove by subtype, as the gs 10.08.0 `pdfwrite`
//! does with the keys `-dPreserveAnnots`, `-dShowAnnots`, `-dPrinted`,
//! `/PreserveAnnotTypes`, `/ShowAnnotTypes`.
//!
//! Selection (T1): a subtype in `keep` is kept; otherwise one in `stamp` and visible in `purpose`
//! (T4) is flattened; otherwise it is removed. A popup annotation whose parent goes away is lost by
//! `keep` (T9, §12.5.6.14: 'shall not appear alone'), and the `/Popup` key of a kept parent that
//! points to a popup that went away is removed; the links of a pair where both stayed are not
//! touched. `/AcroForm` is removed as a whole ⇔ `Widget` ∉ `keep` (T3). The operation is over all
//! pages (T2).
//!
//! Flattening (part 2, T5–T8): a visible candidate is judged by the shared placement function
//! [`ifpdf_model::Annotation::placement`]; the appearance is called as a form after the isolated
//! page content, in the order of `/Annots`: `q [/OC /pdfeM BDC] A cm /pdfeN Do [EMC] Q`. What
//! cannot be flattened correctly (T6) refuses the whole operation with a list; an invisible
//! candidate is removed.
//!
//! The verbs are as for [`super::Rewrite`]: [`prepare`] on `&Document` (the choice, all checks and
//! refusals), [`Prepared::commit`] in the caller's transaction without refusals except memory and
//! limits, [`apply`] both in one `edit_pages`. On an error the document is as before.
use std::collections::{BTreeMap, BTreeSet, btree_map};
use std::sync::Arc;

use ifpdf_cos::write::content::{Operand, Ops};
use ifpdf_model::{
    Annotation, Appearance, Body, Bytes, Category, Dict, Document, EditOptions, Error, ErrorKind,
    Name, ObjId, Object, Page, PageEdit, Pending, Place, Put, Real, StreamData, Value, Warning,
};

use super::names::Taken;
use super::place::plans;
use super::{Held, LEAD, PREFIX, end_of, part};
use crate::memo::{Notes, limit};
use crate::own_run::{Answer, Kept, KeptFont, Look, OwnColor, Ready, ReadyKind, by_reference};
use crate::{Interpreter, NoSink, Options, Sink, Unread, Visibility};

pub use ifpdf_model::Purpose;
pub use unlink::{Unlink, Unlinked, unlink};

mod unlink;

/// The subtypes: all, none or a list (`Name` without `/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Types {
    All,
    None,
    Only(BTreeSet<Name>),
}

impl Types {
    /// Whether the subtype is included.
    pub fn contains(&self, subtype: &Name) -> bool {
        match self {
            Types::All => true,
            Types::None => false,
            Types::Only(names) => names.contains(subtype),
        }
    }
}

/// What to do with the annotations of all pages of the document (T1, T2). There is no default
/// (decision 2026-12-02): the gs mode is [`Annotations::gs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotations {
    /// They stay annotations.
    pub keep: Types,
    /// Of the rest, those visible in `purpose` are flattened; the others are removed.
    pub stamp: Types,
    /// The visibility mode of the candidates for flattening (T4).
    pub purpose: Purpose,
}

/// The values of the gs keys; without a key, the gs default: `-dPreserveAnnots=true`,
/// `-dShowAnnots=true`, `-dPrinted=true`, without `/PreserveAnnotTypes` and `/ShowAnnotTypes` (the
/// gs documentation `VectorDevices.html`, `Use.html`; measurement §1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GsKeys {
    pub preserve: bool,
    pub show: bool,
    pub printed: bool,
    pub preserve_types: Option<Vec<Name>>,
    pub show_types: Option<Vec<Name>>,
}

impl Default for GsKeys {
    fn default() -> Self {
        GsKeys {
            preserve: true,
            show: true,
            printed: true,
            preserve_types: None,
            show_types: None,
        }
    }
}

/// Set D: the subtypes that the gs 10.08.0 `pdfwrite` keeps as annotations without
/// `/PreserveAnnotTypes`.
pub const GS_KEPT: [&str; 18] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Ink",
    "FileAttachment",
    "Sound",
    "Popup",
    "Movie",
    "TrapNet",
];

impl Annotations {
    /// The gs mode (T12): `show = false` gives `keep: None, stamp: None`; otherwise `keep` is
    /// `preserve_types` without `Widget` (gs never preserves a widget, §1 item 7) or [`GS_KEPT`],
    /// and with `preserve = false` it is `None`; `stamp` is `show_types` or `All`; `purpose` is
    /// `Print` with `printed`, otherwise `View`.
    pub fn gs(keys: &GsKeys) -> Annotations {
        let purpose = if keys.printed {
            Purpose::Print
        } else {
            Purpose::View
        };
        if !keys.show {
            return Annotations {
                keep: Types::None,
                stamp: Types::None,
                purpose,
            };
        }
        let keep = if keys.preserve {
            Types::Only(match &keys.preserve_types {
                Some(names) => names
                    .iter()
                    .filter(|name| name.as_bytes() != b"Widget")
                    .cloned()
                    .collect(),
                None => GS_KEPT.iter().map(|name| Name::new(*name)).collect(),
            })
        } else {
            Types::None
        };
        let stamp = match &keys.show_types {
            Some(names) => Types::Only(names.iter().cloned().collect()),
            None => Types::All,
        };
        Annotations {
            keep,
            stamp,
            purpose,
        }
    }
}

/// The result of the operation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Kept as annotations, by subtype (by the elements of `/Annots`). With `keep: All` the
    /// operation is empty and does not count: the report is empty.
    pub kept: BTreeMap<Name, usize>,
    /// The appearance is flattened.
    pub stamped: BTreeMap<Name, usize>,
    /// Nothing to flatten: empty, or an appearance of zero area.
    pub stamped_empty: BTreeMap<Name, usize>,
    /// Removed without an appearance.
    pub dropped: BTreeMap<Name, usize>,
    /// `/AcroForm` is removed (T3).
    pub acroform_removed: bool,
    /// The pages with changed content (by flattening): `/LastModified` is set for them by
    /// [`Prepared::commit`] itself, and with [`Prepared::commit_untouched`] by the caller. An edit
    /// of `/Annots` alone does not change the content: the pages where the candidates were only
    /// removed or gave `stamped_empty` are not included.
    pub pages: Vec<usize>,
    /// At least one annotation was removed or flattened, or `/AcroForm` was removed: the caller
    /// does not write what is unreachable, `SaveOptions { strip_unreachable: true, .. }` (T11).
    pub content_removed: bool,
    /// The `annots.*` warnings.
    pub warnings: Vec<Warning>,
}

/// The prepared operation ([`prepare`]): written by [`Prepared::commit`] in the caller's
/// transaction.
#[derive(Debug, Default)]
pub struct Prepared {
    /// The pages where `/Annots` changes: the page number, the elements before the edit, which the
    /// pages of one array share, and their fates. The new array is built in [`Prepared::write`],
    /// one page at a time.
    annots: Vec<(usize, Arc<Vec<Item>>, Vec<Fate>)>,
    /// Kept indirect parents whose popup annotation went away: remove `/Popup` (T9).
    unlink: BTreeSet<ObjId>,
    /// The catalog, if `/AcroForm` is removed.
    acroform: Option<ObjId>,
    /// The pages with flattening, in order.
    stamps: Vec<PageStamps>,
    /// The appearance streams without `/Subtype` (T8).
    subtype: BTreeSet<ObjId>,
    report: Report,
}

/// Flattening of a page: the isolation plan, the taken names, the calls of appearances.
#[derive(Debug)]
struct PageStamps {
    number: usize,
    prefix: bool,
    tail: Vec<u8>,
    /// [`super::PagePlan::operands`].
    operands: bool,
    /// The taken `/XObject` names (the plan) and `/Properties` names (`taken_names`); with a
    /// blend mode to write, the `/ExtGState` names too. Pages with equal names share the set.
    avoid: Arc<BTreeSet<Name>>,
    calls: Vec<Call>,
}

/// A flattened annotation in the page content, inside `q … Q` and its `/OC` marked-content
/// wrapper.
#[derive(Debug)]
struct Call {
    drawn: Drawn,
    /// The blend mode the annotation is painted in (ISO 32000-2 Table 166, `/BM`).
    mode: Option<Name>,
    /// The `/OC` of the annotation ([`ifpdf_model::Annotation::stamp_oc`]).
    oc: Option<Object>,
}

/// What a [`Call`] writes.
#[derive(Debug)]
enum Drawn {
    /// The appearance form with the matrix A (§12.5.5). `group`: painted in a mode, and the form
    /// has no transparency group: called inside a new form that has one, of this `/BBox`.
    ///
    Form {
        appearance: ObjId,
        matrix: [f64; 6],
        group: Option<ifpdf_model::Rect>,
    },
    /// The appearance form without `/BBox` with the matrix the run placed it by: a new form of its
    /// bytes and dictionary, clipped as the run clips it, with a transparency group where the run
    /// gave it one (`group`).
    Boxed {
        appearance: ObjId,
        matrix: [f64; 6],
        group: bool,
    },
    /// The border of a `Link` without `/AP`, the twin operators inline
    /// ([`ifpdf_model::LinkBorder::content`]), after the `cm` of its turn.
    Border(String),
    /// An own appearance the census run drew, a new form called with the identity matrix.
    ///
    Own(Box<OwnForm>),
}

/// The new form of an own appearance: the pieces in order, each in the initial graphics state
/// (`q … Q`), in the page's default user space as the run draws them.
#[derive(Debug)]
struct OwnForm {
    content: Vec<u8>,
    bbox: ifpdf_model::Rect,
    /// A transparency group: the drawing is painted in a blend mode.
    group: bool,
    /// `/ExtGState`: the opacity of a piece (`/CA`, `/ca`), the Multiply compositing of a group.
    states: Vec<(Name, Dict)>,
    /// The transparency group forms of the grouped pieces: name, `/BBox`, content.
    groups: Vec<(Name, [f64; 4], Vec<u8>)>,
    /// `/Font`, one per text piece.
    fonts: Vec<(Name, OwnFont)>,
    /// `/ColorSpace`: the named spaces of `/DA`.
    spaces: Vec<(Name, Object)>,
}

/// A font of an [`OwnForm`]'s `/Font`.
#[derive(Debug)]
enum OwnFont {
    /// A font dictionary of the document: a reference, or a direct dictionary as found.
    Found(Object),
    /// A new non-embedded simple font of a name ([`KeptFont::Named`]) and its font descriptor,
    /// written as a new object (ISO 32000-2 Table 109: an indirect reference).
    Named { font: Dict, descriptor: Dict },
}

/// The font descriptor values of a font of a name: the published metrics of the font `/BaseFont`
/// names (ISO 32000-2 §9.8), not of a program a reader substitutes. From Adobe's Core 14 AFM
/// files, version 002.000 (`Helvetica.afm`, `Times-Bold.afm`): `FontBBox`, `Ascender`,
/// `Descender`, `CapHeight`, `XHeight`, and `StdVW` as `/StemV`; `/ItalicAngle` 0. `/Flags` by
/// Table 121: Nonsymbolic (32), with Serif (2) for Times-Bold.
///
struct Metrics {
    name: &'static str,
    flags: i64,
    bbox: [i64; 4],
    ascent: i64,
    descent: i64,
    cap_height: i64,
    x_height: i64,
    stem_v: i64,
}

/// The fonts of a name an own appearance uses ([`crate::own_run::Source::Named`]).
const NAMED: [Metrics; 2] = [
    Metrics {
        name: "Helvetica",
        flags: 32,
        bbox: [-166, -225, 1000, 931],
        ascent: 718,
        descent: -207,
        cap_height: 718,
        x_height: 523,
        stem_v: 88,
    },
    Metrics {
        name: "Times-Bold",
        flags: 34,
        bbox: [-168, -218, 1000, 935],
        ascent: 683,
        descent: -217,
        cap_height: 676,
        x_height: 461,
        stem_v: 139,
    },
];

/// The descriptor values of the font of the name `name`.
fn metrics(name: &str) -> Option<&'static Metrics> {
    NAMED.iter().find(|metrics| metrics.name == name)
}

/// The non-embedded simple font of `metrics`' name as the run read it: `/WinAnsiEncoding`, as the
/// run's synthetic dictionary of the name; `/FirstChar`, `/LastChar` and `/Widths` of the widths
/// the run used (0 for the codes between), and a descriptor with Table 120's required keys.
///
fn named_font(metrics: &Metrics, widths: &BTreeMap<u8, f64>) -> OwnFont {
    let name = |text: &str| Object::Name(Name::new(text));
    let first = widths.keys().next().copied().unwrap_or(0);
    let last = widths.keys().next_back().copied().unwrap_or(first);
    let mut font = Dict::default();
    font.insert(Name::new("Type"), name("Font"));
    font.insert(Name::new("Subtype"), name("Type1"));
    font.insert(Name::new("BaseFont"), name(metrics.name));
    font.insert(Name::new("Encoding"), name("WinAnsiEncoding"));
    font.insert(Name::new("FirstChar"), Object::Int(i64::from(first)));
    font.insert(Name::new("LastChar"), Object::Int(i64::from(last)));
    font.insert(
        Name::new("Widths"),
        Object::Array(
            (first..=last)
                .map(|code| number(widths.get(&code).copied().unwrap_or(0.0)))
                .collect(),
        ),
    );
    let mut descriptor = Dict::default();
    descriptor.insert(Name::new("Type"), name("FontDescriptor"));
    descriptor.insert(Name::new("FontName"), name(metrics.name));
    descriptor.insert(Name::new("Flags"), Object::Int(metrics.flags));
    descriptor.insert(
        Name::new("FontBBox"),
        Object::Array(
            metrics
                .bbox
                .iter()
                .map(|value| Object::Int(*value))
                .collect(),
        ),
    );
    for (key, value) in [
        ("ItalicAngle", 0),
        ("Ascent", metrics.ascent),
        ("Descent", metrics.descent),
        ("CapHeight", metrics.cap_height),
        ("XHeight", metrics.x_height),
        ("StemV", metrics.stem_v),
    ] {
        descriptor.insert(Name::new(key), Object::Int(value));
    }
    OwnFont::Named { font, descriptor }
}

impl Prepared {
    /// Nothing to change.
    pub fn is_empty(&self) -> bool {
        self.annots.is_empty()
            && self.unlink.is_empty()
            && self.acroform.is_none()
            && self.stamps.is_empty()
            && self.subtype.is_empty()
    }

    /// Whether a drawing of the engine's own is written, a `Link` border included, or a blend mode:
    /// page content the colour steps must see.
    pub fn draws(&self) -> bool {
        self.stamps
            .iter()
            .flat_map(|page| &page.calls)
            .any(|call| call.mode.is_some() || !matches!(call.drawn, Drawn::Form { .. }))
    }

    /// The write in the caller's transaction: the objects are re-read from it and edited by the
    /// difference (the pages' `/Annots`, the parents' `/Popup`, the catalog's `/AcroForm`);
    /// `/LastModified` is one `touch_contents` of the pages [`Report::pages`].
    pub fn commit(self, edit: &mut PageEdit<'_>, options: &EditOptions) -> Result<Report, Error> {
        let mut report = self.write(edit, &mut BTreeMap::new())?;
        if !report.pages.is_empty() {
            let touched = edit.touch_contents(&report.pages, &[], options)?;
            report.warnings.extend(touched.warnings);
        }
        Ok(report)
    }

    /// The same without `/LastModified`: the pages are in [`Report::pages`], the caller sets the
    /// date.
    pub fn commit_untouched(self, edit: &mut PageEdit<'_>) -> Result<Report, Error> {
        self.write(edit, &mut BTreeMap::new())
    }

    /// `closing`: the tail of each page that leaves operands.
    fn write(
        self,
        edit: &mut PageEdit<'_>,
        closing: &mut BTreeMap<usize, ObjId>,
    ) -> Result<Report, Error> {
        if self.is_empty() {
            return Ok(self.report);
        }
        for (page, items, row) in self.annots {
            let left = items
                .iter()
                .zip(row)
                .filter_map(|(item, fate)| item.after(fate))
                .collect();
            edit.set_annots(page, left)?;
        }
        for id in &self.unlink {
            edit.batch().edit(*id, |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.remove(b"Popup");
                }
                Ok(())
            })?;
        }
        if let Some(root) = self.acroform {
            edit.batch().edit(root, |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.remove(b"AcroForm");
                }
                Ok(())
            })?;
        }
        // T8: `Do` requires `/Subtype /Form` (§8.10.1, Table 93).
        for id in &self.subtype {
            edit.batch().edit(*id, |put| {
                if let Put::Stream { dict, .. } = put {
                    dict.insert(Name::new("Subtype"), Object::Name(Name::new("Form")));
                    if !dict.contains_key(b"Type") {
                        dict.insert(Name::new("Type"), Object::Name(Name::new("XObject")));
                    }
                }
                Ok(())
            })?;
        }
        let mut parts = BTreeMap::new();
        let mut boxed: BTreeMap<(ObjId, bool), ObjId> = BTreeMap::new();
        for page in &self.stamps {
            let mut list = Vec::new();
            if page.prefix {
                list.push(part(edit, &mut parts, PREFIX.to_vec())?);
            }
            list.extend(edit.contents(page.number)?);
            if !page.tail.is_empty() {
                let mut tail = LEAD.to_vec();
                tail.extend_from_slice(&page.tail);
                let id = part(edit, &mut parts, tail)?;
                list.push(id);
                if page.operands {
                    closing.insert(page.number, id);
                }
            }
            // The new page resources accumulate in the order of the calls and are written by one
            // edit (`add_resources`: the same names as one by one, without quadratic growth). An
            // appearance and a layer by reference go by object number; a direct `/OC` dictionary by
            // linear search.
            let mut wanted: Vec<(Category, Object, Option<Name>)> = Vec::new();
            let mut forms: BTreeMap<ObjId, usize> = BTreeMap::new();
            let mut layers: BTreeMap<ObjId, usize> = BTreeMap::new();
            let mut direct: Vec<(Object, usize)> = Vec::new();
            let mut modes: BTreeMap<&Name, usize> = BTreeMap::new();
            let mut slots: Vec<(Option<usize>, Option<usize>, Option<usize>)> =
                Vec::with_capacity(page.calls.len());
            for call in &page.calls {
                let form = match &call.drawn {
                    Drawn::Form {
                        appearance,
                        matrix,
                        group: Some(bbox),
                    } => {
                        let id = add_grouped(edit, *appearance, *matrix, bbox)?;
                        wanted.push((Category::XObject, Object::Ref(id), None));
                        Some(wanted.len() - 1)
                    }
                    Drawn::Form { appearance, .. } => {
                        Some(*forms.entry(*appearance).or_insert_with(|| {
                            wanted.push((Category::XObject, Object::Ref(*appearance), None));
                            wanted.len() - 1
                        }))
                    }
                    Drawn::Boxed {
                        appearance, group, ..
                    } => {
                        let id = match boxed.get(&(*appearance, *group)) {
                            Some(id) => *id,
                            None => {
                                let id = add_boxed(edit, *appearance, *group)?;
                                boxed.insert((*appearance, *group), id);
                                id
                            }
                        };
                        Some(*forms.entry(id).or_insert_with(|| {
                            wanted.push((Category::XObject, Object::Ref(id), None));
                            wanted.len() - 1
                        }))
                    }
                    Drawn::Border(_) => None,
                    Drawn::Own(own) => {
                        let id = add_own(edit, own)?;
                        wanted.push((Category::XObject, Object::Ref(id), None));
                        Some(wanted.len() - 1)
                    }
                };
                let layer = match &call.oc {
                    None => None,
                    Some(Object::Ref(id)) => Some(*layers.entry(*id).or_insert_with(|| {
                        wanted.push((Category::Properties, Object::Ref(*id), None));
                        wanted.len() - 1
                    })),
                    Some(other) => Some(match direct.iter().find(|(value, _)| value == other) {
                        Some((_, slot)) => *slot,
                        None => {
                            wanted.push((Category::Properties, other.clone(), None));
                            direct.push((other.clone(), wanted.len() - 1));
                            wanted.len() - 1
                        }
                    }),
                };
                let mode = call.mode.as_ref().map(|mode| {
                    *modes.entry(mode).or_insert_with(|| {
                        let mut state = Dict::default();
                        state.insert(Name::new("Type"), Object::Name(Name::new("ExtGState")));
                        state.insert(Name::new("BM"), Object::Name(mode.clone()));
                        wanted.push((Category::ExtGState, Object::Dict(state), None));
                        wanted.len() - 1
                    })
                });
                slots.push((form, layer, mode));
            }
            let names = edit.add_resources(page.number, wanted, &page.avoid)?;
            let named = |slot: usize| {
                // `add_resources` gives a name to every element: the branch is unreachable.
                names.get(slot).ok_or_else(|| {
                    Error::new(
                        ErrorKind::Unsupported,
                        format!("page {}: resource without a name", page.number),
                    )
                })
            };
            let mut bytes = LEAD.to_vec();
            for (call, (form, layer, mode)) in page.calls.iter().zip(&slots) {
                let mut ops = Ops::new();
                ops.op(&[], "q")?;
                if let Some(layer) = layer {
                    let property = named(*layer)?;
                    ops.op(
                        &[Operand::Name(b"OC"), Operand::Name(property.as_bytes())],
                        "BDC",
                    )?;
                }
                if let Some(mode) = mode {
                    ops.op(&[Operand::Name(named(*mode)?.as_bytes())], "gs")?;
                }
                match &call.drawn {
                    Drawn::Form {
                        matrix,
                        group: None,
                        ..
                    }
                    | Drawn::Boxed { matrix, .. } => {
                        // A form call always has its slot: no slot is no name.
                        let name = named(form.unwrap_or(usize::MAX))?;
                        ops.op(&matrix.map(Operand::Num), "cm")?;
                        ops.op(&[Operand::Name(name.as_bytes())], "Do")?;
                        bytes.extend_from_slice(ops.as_bytes());
                    }
                    // The matrix of a form in a group is inside it.
                    Drawn::Own(_) | Drawn::Form { .. } => {
                        let name = named(form.unwrap_or(usize::MAX))?;
                        ops.op(&[Operand::Name(name.as_bytes())], "Do")?;
                        bytes.extend_from_slice(ops.as_bytes());
                    }
                    // The twin operators in the page resources, as the render runs them.
                    Drawn::Border(text) => {
                        bytes.extend_from_slice(ops.as_bytes());
                        bytes.extend_from_slice(text.as_bytes());
                        bytes.push(b'\n');
                    }
                }
                let mut ops = Ops::new();
                if layer.is_some() {
                    ops.op(&[], "EMC")?;
                }
                ops.op(&[], "Q")?;
                bytes.extend_from_slice(ops.as_bytes());
            }
            list.push(part(edit, &mut parts, bytes)?);
            edit.set_contents(page.number, &list)?;
        }
        Ok(self.report)
    }
}

/// A number of a written dictionary: an integer as such.
fn number(value: f64) -> Object {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return Object::Int(value as i64);
    }
    match Real::new(value) {
        Ok(real) => Object::Real(real),
        Err(_) => Object::Int(0),
    }
}

/// A form XObject dictionary of `bbox` (§8.10.2, Table 93).
fn form_dict(bbox: [f64; 4]) -> Dict {
    let mut dict = Dict::default();
    dict.insert(Name::new("Type"), Object::Name(Name::new("XObject")));
    dict.insert(Name::new("Subtype"), Object::Name(Name::new("Form")));
    dict.insert(
        Name::new("BBox"),
        Object::Array(bbox.iter().map(|value| number(*value)).collect()),
    );
    dict
}

/// A new form of the bytes and the dictionary of the appearance stream `original`, which has no
/// `/BBox` (required, ISO 32000-2 Table 93), with the clip of the run, `[0 0 1 1]`; the original
/// stays as it is, it may be used elsewhere. `group`: with [`plain_group`].
fn add_boxed(edit: &mut PageEdit<'_>, original: ObjId, group: bool) -> Result<ObjId, Error> {
    let parsed = edit.batch().get(original)?;
    let Some(Body::Stream(stream)) = parsed.as_deref().map(|parsed| &parsed.body) else {
        return Err(error(
            ErrorKind::Malformed,
            "annots.unsupported",
            Some(original),
            String::from("the appearance is not a stream"),
        ));
    };
    let mut dict = stream.dict.clone();
    dict.remove(b"Length");
    for (key, value) in form_dict([0.0, 0.0, 1.0, 1.0]).iter() {
        dict.insert(key.clone(), value.clone());
    }
    if group {
        dict.insert(Name::new("Group"), Object::Dict(plain_group()));
    }
    edit.batch().add(Put::Stream {
        dict,
        data: StreamData::Encoded(stream.data.clone()),
    })
}

/// The `/Group` of a non-isolated, non-knockout transparency group without a colour space (ISO
/// 32000-2 Tables 94, 145).
fn plain_group() -> Dict {
    let mut group = Dict::default();
    group.insert(Name::new("S"), Object::Name(Name::new("Transparency")));
    group
}

/// A new form with a [`plain_group`] that calls the appearance form `original` with `matrix`: the
/// mode of the annotation is of the appearance as one group (ISO 32000-2 12.5.5). The original
/// stays as it is.
fn add_grouped(
    edit: &mut PageEdit<'_>,
    original: ObjId,
    matrix: [f64; 6],
    bbox: &ifpdf_model::Rect,
) -> Result<ObjId, Error> {
    let mut xobjects = Dict::default();
    xobjects.insert(Name::new("Fm"), Object::Ref(original));
    let mut resources = Dict::default();
    resources.insert(Name::new("XObject"), Object::Dict(xobjects));
    let mut dict = form_dict([bbox.left, bbox.bottom, bbox.right, bbox.top]);
    dict.insert(Name::new("Group"), Object::Dict(plain_group()));
    dict.insert(Name::new("Resources"), Object::Dict(resources));
    let mut ops = Ops::new();
    ops.op(&matrix.map(Operand::Num), "cm")?;
    ops.op(&[Operand::Name(b"Fm")], "Do")?;
    edit.batch().add(Put::Stream {
        dict,
        data: StreamData::Plain(Bytes::from(ops.as_bytes().to_vec())),
    })
}

/// The objects of `own`: its group forms, then the form; the form's number.
fn add_own(edit: &mut PageEdit<'_>, own: &OwnForm) -> Result<ObjId, Error> {
    let mut resources = Dict::default();
    let mut xobjects = Dict::default();
    for (name, bbox, content) in &own.groups {
        // A non-isolated, non-knockout transparency group (§11.6.6, Table 94), its initial blend
        // mode Multiply as the run enters it (`own_run::enter`).
        let mut group = plain_group();
        group.insert(Name::new("I"), Object::Bool(false));
        group.insert(Name::new("K"), Object::Bool(false));
        let mut multiply = Dict::default();
        multiply.insert(Name::new("Type"), Object::Name(Name::new("ExtGState")));
        multiply.insert(Name::new("BM"), Object::Name(Name::new("Multiply")));
        let mut states = Dict::default();
        states.insert(Name::new("M"), Object::Dict(multiply));
        let mut inner = Dict::default();
        inner.insert(Name::new("ExtGState"), Object::Dict(states));
        let mut dict = form_dict(*bbox);
        dict.insert(Name::new("Group"), Object::Dict(group));
        dict.insert(Name::new("Resources"), Object::Dict(inner));
        let id = edit.batch().add(Put::Stream {
            dict,
            data: StreamData::Plain(Bytes::from(content.clone())),
        })?;
        xobjects.insert(name.clone(), Object::Ref(id));
    }
    let mut states = Dict::default();
    for (name, state) in &own.states {
        states.insert(name.clone(), Object::Dict(state.clone()));
    }
    let mut spaces = Dict::default();
    for (name, space) in &own.spaces {
        spaces.insert(name.clone(), space.clone());
    }
    let mut fonts = Dict::default();
    for (name, font) in &own.fonts {
        let font = match font {
            OwnFont::Found(font) => font.clone(),
            OwnFont::Named { font, descriptor } => {
                let id = edit
                    .batch()
                    .add(Put::Object(Object::Dict(descriptor.clone())))?;
                let mut font = font.clone();
                font.insert(Name::new("FontDescriptor"), Object::Ref(id));
                Object::Dict(font)
            }
        };
        fonts.insert(name.clone(), font);
    }
    for (key, value) in [
        ("ExtGState", states),
        ("XObject", xobjects),
        ("ColorSpace", spaces),
        ("Font", fonts),
    ] {
        if !value.is_empty() {
            resources.insert(Name::new(key), Object::Dict(value));
        }
    }
    let bbox = &own.bbox;
    let mut dict = form_dict([bbox.left, bbox.bottom, bbox.right, bbox.top]);
    if own.group {
        dict.insert(Name::new("Group"), Object::Dict(plain_group()));
    }
    dict.insert(Name::new("Resources"), Object::Dict(resources));
    edit.batch().add(Put::Stream {
        dict,
        data: StreamData::Plain(Bytes::from(own.content.clone())),
    })
}

/// The form of a kept drawing: each piece in the initial graphics state; a plain or text piece its
/// content, its opacity by an `ExtGState`, a text piece's font and size by `Tf` first (the run sets
/// them in the initial state); a grouped piece a transparency group form of its opacity, composited
/// by Multiply where the builder says so. Where the annotation has a blend mode (`blended`), which
/// the call sets, the form is a transparency group and every piece in it is composited by Normal,
/// as in the run. Its `/BBox` is `media`: the run does not clip an own drawing; so `turn`
/// ([`turned`]) stands inside, before the pieces.
fn own_form(
    pieces: &[Ready],
    fonts: &[KeptFont],
    media: ifpdf_model::Rect,
    turn: &str,
    blended: bool,
) -> OwnForm {
    let mut form = OwnForm {
        content: turn.as_bytes().to_vec(),
        bbox: media,
        group: blended,
        states: Vec::new(),
        groups: Vec::new(),
        fonts: Vec::new(),
        spaces: Vec::new(),
    };
    let mut alphas: Vec<u64> = Vec::new();
    let mut spaces: Vec<&Value> = Vec::new();
    let mut fonts = fonts.iter();
    let mut state = |form: &mut OwnForm, alpha: Option<f64>| -> String {
        let Some(alpha) = alpha else {
            return String::new();
        };
        let index = match alphas.iter().position(|bits| *bits == alpha.to_bits()) {
            Some(index) => index,
            None => {
                let mut dict = Dict::default();
                dict.insert(Name::new("Type"), Object::Name(Name::new("ExtGState")));
                dict.insert(Name::new("CA"), number(alpha));
                dict.insert(Name::new("ca"), number(alpha));
                form.states
                    .push((Name::new(format!("A{}", alphas.len())), dict));
                alphas.push(alpha.to_bits());
                alphas.len() - 1
            }
        };
        format!("/A{index} gs ")
    };
    fn color<'p>(
        spaces: &mut Vec<&'p Value>,
        form: &mut OwnForm,
        color: Option<&'p OwnColor>,
        ops: [&str; 2],
    ) -> String {
        let Some(color) = color else {
            return String::new();
        };
        let kept = &color.kept;
        // The same object of the file is known by its place: the objects are not compared.
        let found = spaces
            .iter()
            .position(|space| space.holder() == kept.holder() && space.path() == kept.path());
        let index = found.unwrap_or_else(|| {
            let name = Name::new(format!("C{}", spaces.len()));
            form.spaces.push((name, by_reference(kept)));
            spaces.push(kept);
            spaces.len() - 1
        });
        let [select, set] = ops;
        let mut out = format!("/C{index} {select} ");
        if let Some(components) = &color.components {
            for component in components.iter() {
                out.push_str(&format!("{} ", crate::own_number(*component)));
            }
            out.push_str(&format!("{set} "));
        }
        out
    }
    for piece in pieces {
        let mut out = String::from("q ");
        match &piece.kind {
            ReadyKind::Plain => {
                out.push_str(&state(&mut form, piece.opacity));
                out.push_str(&color(
                    &mut spaces,
                    &mut form,
                    piece.color.as_ref(),
                    ["CS", "SCN"],
                ));
                out.push_str(&piece.text);
            }
            ReadyKind::Text { size, widths, .. } => {
                out.push_str(&state(&mut form, piece.opacity));
                out.push_str(&color(
                    &mut spaces,
                    &mut form,
                    piece.color.as_ref(),
                    ["cs", "scn"],
                ));
                let name = format!("F{}", form.fonts.len());
                let font = match fonts.next() {
                    Some(KeptFont::Found(font)) => OwnFont::Found(by_reference(font)),
                    Some(KeptFont::Named(named)) => match metrics(named) {
                        Some(metrics) => named_font(metrics, widths),
                        // `choose` refuses a font of a name without metrics before this.
                        None => OwnFont::Found(Object::Null),
                    },
                    None => OwnFont::Found(Object::Null),
                };
                out.push_str(&format!("/{name} {} Tf ", crate::own_number(*size)));
                form.fonts.push((Name::new(name), font));
                out.push_str(&piece.text);
            }
            ReadyKind::Group { bbox, multiply } => {
                out.push_str(&state(&mut form, piece.opacity));
                if *multiply && !blended {
                    let name = Name::new("Multiply");
                    if !form.states.iter().any(|(key, _)| *key == name) {
                        let mut dict = Dict::default();
                        dict.insert(Name::new("Type"), Object::Name(Name::new("ExtGState")));
                        dict.insert(Name::new("BM"), Object::Name(Name::new("Multiply")));
                        form.states.push((name, dict));
                    }
                    out.push_str("/Multiply gs ");
                }
                let name = format!("G{}", form.groups.len());
                out.push_str(&format!("/{name} Do"));
                let content = format!("/M gs\n{}\n", piece.text).into_bytes();
                form.groups.push((Name::new(name), *bbox, content));
            }
        }
        out.push_str("\nQ\n");
        form.content.extend_from_slice(out.as_bytes());
    }
    form
}

/// The `cm` of a drawing the run turned (`NoRotate` on a rotated page, ISO 32000-2 §12.5.3), a line
/// of content; empty without a turn.
fn turned(look: &Look) -> Result<String, Error> {
    let Some(turn) = &look.turn else {
        return Ok(String::new());
    };
    let mut ops = Ops::new();
    ops.op(&turn.exact.map(Operand::Num), "cm")?;
    Ok(String::from_utf8_lossy(ops.as_bytes()).into_owned())
}

/// The blend mode to write for the `/BM` the run painted in: none for `/Normal` and its twin
/// `/Compatible` (ISO 32000-2 Table 134), the mode a call starts in.
fn mode(blend: Option<&Object>) -> Option<Name> {
    let mode = crate::ops::blend_effective(blend?);
    (!matches!(mode, b"Normal" | b"Compatible")).then(|| Name::new(mode))
}

/// [`prepare`] and [`Prepared::commit`] in one `edit_pages`; an empty operation does not touch the
/// document.
pub fn apply(
    doc: &mut Document,
    plan: &Annotations,
    options: &EditOptions,
) -> Result<Report, Error> {
    let prepared = prepare(doc, plan, options)?;
    if prepared.is_empty() {
        return Ok(prepared.report);
    }
    doc.edit_pages(|edit| prepared.commit(edit, options))
}

/// An error with the operation code at the start of the text.
fn error(kind: ErrorKind, code: &str, object: Option<ObjId>, message: impl AsRef<str>) -> Error {
    Error {
        kind,
        message: format!("{code}: {}", message.as_ref()),
        object,
        offset: None,
    }
}

fn warning(code: &'static str, object: Option<ObjId>, text: String) -> Warning {
    Warning {
        code,
        text,
        object,
        offset: None,
    }
}

/// How many lines of the refusal list to show.
const LISTED: usize = 50;

/// The refusals of a call: the first [`LISTED`] and the number of all.
#[derive(Default)]
struct Refusals {
    listed: Vec<(&'static str, String)>,
    total: usize,
}

impl Refusals {
    fn push(&mut self, code: &'static str, line: String) {
        self.total += 1;
        if self.listed.len() < LISTED {
            self.listed.push((code, line));
        }
    }
}

/// An element of `/Annots`, read raw.
#[derive(Debug)]
struct Item {
    /// The element as in the array; `None` in the direct array of a page that is a direct
    /// dictionary in `/Kids`: that array is never written.
    object: Option<Object>,
    /// The object number of the annotation (the element is a reference), that at the end of a
    /// reference chain (ISO 32000-2, 7.3.10).
    id: Option<ObjId>,
    /// `None` is not an annotation dictionary: it stays as it was.
    entry: Option<Entry>,
}

impl Item {
    /// The element in the array after the edit; `None`: it leaves.
    fn after(&self, fate: Fate) -> Option<Object> {
        match fate {
            Fate::Other | Fate::Keep => self.object.clone(),
            Fate::Bare => {
                let mut object = self.object.clone();
                if let Some(Object::Dict(dict)) = &mut object {
                    dict.remove(b"Popup");
                }
                object
            }
            Fate::Candidate | Fate::Stamp | Fate::Empty | Fate::Drop => None,
        }
    }
}

/// An annotation dictionary: what the selection needs.
#[derive(Clone, Debug)]
struct Entry {
    /// `None`: absent or not a name, under a plan where the type decides nothing.
    subtype: Option<Name>,
    /// `/Parent` is a reference to a dictionary, at the end of its chain.
    parent: Option<ObjId>,
    /// `/Popup` is a reference: the end of its chain.
    popup: Option<ObjId>,
}

/// The fate of an element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fate {
    /// Not an annotation: it stays.
    Other,
    Keep,
    /// A kept direct annotation whose popup annotation went away: it stays without `/Popup` (T9).
    Bare,
    /// A candidate for flattening (visibility is by the page model).
    Candidate,
    /// The appearance is flattened.
    Stamp,
    /// Nothing to flatten (T6): it leaves `/Annots`.
    Empty,
    Drop,
}

/// A page: the elements of `/Annots` and their fates.
struct PageItems {
    number: usize,
    /// The object number of the page; `None` is a direct dictionary in `/Kids`.
    id: Option<ObjId>,
    items: Arc<Vec<Item>>,
    popups: Arc<BTreeMap<ObjId, usize>>,
}

/// The elements of an `/Annots` array and what depends on them alone, found once with
/// them.
struct List {
    items: Arc<Vec<Item>>,
    /// The first annotation for each `/Popup`.
    popups: Arc<BTreeMap<ObjId, usize>>,
    /// The elements that are no annotation.
    others: usize,
}

/// The `/Annots` lists of a call, read once each: a list by the place of its array, the object at
/// the end of the reference chain or, for a direct array, the page object.
#[derive(Default)]
struct Arrays {
    lists: BTreeMap<ObjId, Arc<List>>,
    /// The subtypes of the annotations by number (the T9 parents).
    subtypes: BTreeMap<ObjId, Name>,
    /// The large objects read for an element or a `/Parent` (`Store::heavy`), which
    /// may not stay in the cache of values: the entry, and whether it is a dictionary.
    large: BTreeMap<ObjId, Option<Entry>>,
    parents: BTreeMap<ObjId, bool>,
    /// `/Subtype` decides nothing ([`entry`]).
    typeless: bool,
}

#[cfg(test)]
thread_local! {
    /// The elements of `/Annots` that the passes of [`prepare_within`] looked at.
    static LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The charge of the row of fates of `items`, kept until the edit.
fn row_charge(items: &[Item], id: Option<ObjId>, held: &mut Held) -> Result<(), Error> {
    held.charge(size_of::<Fate>().saturating_mul(items.len()), id)
}

/// One more call of a page, kept until the edit: charged with its direct `/OC`.
fn push_call(calls: &mut Vec<Call>, call: Call, held: &mut Held) -> Result<(), Error> {
    let mut size = size_of::<Call>();
    let mut stack: Vec<&Object> = call
        .oc
        .iter()
        .filter(|oc| oc.as_ref_id().is_none())
        .collect();
    while let Some(object) = stack.pop() {
        size = size.saturating_add(64);
        match object {
            Object::Str(text) => size = size.saturating_add(text.len()),
            Object::Array(items) => stack.extend(items),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    held.charge(size, None)?;
    calls.push(call);
    Ok(())
}

/// Everything before the transaction: the choice by T1 with T9, reading the model on the pages with
/// flattening candidates, refusals, `/AcroForm` (T3), warnings (T3, T10). The document does not
/// change; on an error there are no edits.
///
/// `options.modified` is handled by `touch_contents` in [`Prepared::commit`]; `/PieceInfo` and the
/// trailer `/Info` are checked here.
pub fn prepare(
    doc: &Document,
    plan: &Annotations,
    options: &EditOptions,
) -> Result<Prepared, Error> {
    prepare_gauged(doc, plan, options, None)
}

/// [`prepare`] with a glyph gauge: the census lays out the text of own appearances with `gauge`
/// ([`crate::Sink::marked`], [`crate::Sink::width`] as the render device answers them), so a
/// drawing with text is flattened. Without one (`None`, and [`prepare`]) such a drawing refuses
/// with `annots.own_view`.
pub fn prepare_gauged(
    doc: &Document,
    plan: &Annotations,
    options: &EditOptions,
    gauge: Option<&mut dyn Sink>,
) -> Result<Prepared, Error> {
    let _ = options;
    prepare_within(doc, plan, gauge, super::limits(doc))
}

/// [`prepare_gauged`] within `limits`: what the call keeps for all pages until the edit shares one
/// budget, `limits.held`.
fn prepare_within(
    doc: &Document,
    plan: &Annotations,
    gauge: Option<&mut dyn Sink>,
    limits: crate::Limits,
) -> Result<Prepared, Error> {
    if plan.keep == Types::All {
        // Everything stays, `Widget` ∈ keep: `/AcroForm` is not touched.
        return Ok(Prepared::default());
    }
    let popup = Name::new("Popup");
    // Pass 1: the raw elements of all pages. The row of fates of each page is charged here, before a
    // loop over what the pages share: all later loops are over the rows.
    let mut pages = Vec::with_capacity(doc.page_count());
    let mut occurrences: BTreeMap<ObjId, usize> = BTreeMap::new();
    let mut others = 0usize;
    let mut held = Held::new(&limits);
    let mut arrays = Arrays {
        // `/Subtype` decides nothing when no type is kept or flattened.
        typeless: plan.keep == Types::None && plan.stamp == Types::None,
        ..Arrays::default()
    };
    for number in 1..=doc.page_count() {
        // The page dictionary without the page model: the operation needs only `/Annots`
        // here; a page with a flattening candidate is read by the model in `choose`.
        let page = page_value_of(doc, number)?;
        let (id, holder) = (page.id(), page.holder());
        if let Some(id) = id {
            *occurrences.entry(id).or_default() += 1;
        }
        let annots = page.dict().and_then(|page| page.get(b"Annots"));
        let list = arrays.raw_items(doc, annots, (number, id, holder), &mut held)?;
        row_charge(&list.items, id, &mut held).map_err(|failure| on_page(failure, number))?;
        others = others.saturating_add(list.others);
        pages.push(PageItems {
            number,
            id,
            items: Arc::clone(&list.items),
            popups: Arc::clone(&list.popups),
        });
    }
    let subtypes = arrays.subtypes;
    // Pass 2: the fates by T1 with T9; the candidates are by the model of their own page.
    let mut fates: Vec<Vec<Fate>> = Vec::with_capacity(pages.len());
    let mut refusals = Refusals::default();
    let mut report = Report::default();
    let mut budget = super::Budget::new(limits.decoded);
    let mut ctx = Context::new(doc, &mut budget);
    ctx.gauge = gauge.map(|gauge| gauge as &mut dyn Sink);
    let mut stamping: Vec<(usize, Vec<Call>)> = Vec::new();
    for page in &pages {
        let mut row = Vec::with_capacity(page.items.len());
        for item in page.items.iter() {
            #[cfg(test)]
            LOOKED.set(LOOKED.get() + 1);
            let Some(entry) = &item.entry else {
                row.push(Fate::Other);
                continue;
            };
            // No type: only under a plan that keeps and flattens none, so it leaves.
            let Some(subtype) = &entry.subtype else {
                row.push(Fate::Drop);
                continue;
            };
            let mut kept = plan.keep.contains(subtype);
            if kept && *subtype == popup {
                // The parent is by `/Parent`; without it, the page annotation whose `/Popup` points
                // at it; a parent outside `/Annots` does not leave by the operation.
                let parent = match entry.parent {
                    Some(parent) => subtypes.get(&parent),
                    None => item
                        .id
                        .and_then(|me| page.popups.get(&me))
                        .and_then(|at| page.items.get(*at))
                        .and_then(|other| other.entry.as_ref())
                        .and_then(|other| other.subtype.as_ref()),
                };
                if parent.is_some_and(|parent| !plan.keep.contains(parent)) {
                    kept = false;
                }
            }
            row.push(if kept {
                Fate::Keep
            } else if plan.stamp.contains(subtype) {
                Fate::Candidate
            } else {
                Fate::Drop
            });
        }
        if row.contains(&Fate::Candidate) {
            let calls = choose(
                doc,
                page,
                plan.purpose,
                &mut row,
                &mut ctx,
                &mut refusals,
                &mut held,
            )?;
            if !calls.is_empty() {
                stamping.push((page.number, calls));
            }
        }
        fates.push(row);
    }
    // The isolation plan and the taken names of the pages with flattening (T7).
    let mut stamps = Vec::with_capacity(stamping.len());
    let numbers: Vec<usize> = stamping.iter().map(|(number, _)| *number).collect();
    let mut names = Taken::spending(doc, &numbers, true, limits, held)?;
    for (number, calls) in stamping {
        let isolation = match plans(&mut names, &[number], true, true) {
            Ok(mut plans) if plans.len() == 1 => plans.remove(0),
            Ok(plans) => {
                return Err(error(
                    ErrorKind::Unsupported,
                    "annots.internal",
                    None,
                    format!(
                        "page {number}: isolation plan: one plan expected, got {}",
                        plans.len()
                    ),
                ));
            }
            Err(failure) if failure.kind == ErrorKind::Unsupported => {
                refusals.push(
                    "annots.isolate",
                    format!("page {number}: isolation plan: {}", failure.message),
                );
                continue;
            }
            Err(failure) => return Err(on_page(failure, number)),
        };
        let (page, warnings) = stamps_of(&mut names, number, isolation, calls)?;
        report.warnings.extend(warnings);
        stamps.push(page);
    }
    if refusals.total > 0 {
        let total = refusals.total;
        let code = refusals
            .listed
            .first()
            .map_or("annots.unsupported", |(code, _)| *code);
        let mut text = format!(
            "annotations cannot be flattened correctly, the document is unchanged; refusals: {total}"
        );
        for (each, line) in &refusals.listed {
            text.push('\n');
            text.push_str(each);
            text.push_str(": ");
            text.push_str(line);
        }
        if total > LISTED {
            text.push_str(&format!("\n… and {} more", total - LISTED));
        }
        return Err(error(ErrorKind::Unsupported, code, None, text));
    }
    if !stamps.is_empty() {
        touch_ready(doc, &stamps)?;
    }
    // The leaving and the kept numbers: the `/Popup` of a kept parent is removed if its popup
    // annotation left and stayed nowhere (T9).
    let mut leaving: BTreeSet<ObjId> = BTreeSet::new();
    let mut staying: BTreeSet<ObjId> = BTreeSet::new();
    for (page, row) in pages.iter().zip(&fates) {
        for (item, fate) in page.items.iter().zip(row) {
            if let Some(id) = item.id {
                match fate {
                    Fate::Keep | Fate::Bare => {
                        staying.insert(id);
                    }
                    Fate::Drop | Fate::Candidate | Fate::Stamp | Fate::Empty => {
                        leaving.insert(id);
                    }
                    Fate::Other => {}
                }
            }
        }
    }
    let gone = |target: ObjId| leaving.contains(&target) && !staying.contains(&target);
    let mut prepared = Prepared::default();
    // The dictionaries with no type that leave: counted under no subtype.
    let mut untyped = 0usize;
    for (page, mut row) in pages.into_iter().zip(fates) {
        let mut changed = false;
        for (item, fate) in page.items.iter().zip(&mut row) {
            let subtype = item.entry.as_ref().and_then(|entry| entry.subtype.clone());
            if item
                .entry
                .as_ref()
                .is_some_and(|entry| entry.subtype.is_none())
            {
                untyped += 1;
            }
            match *fate {
                Fate::Other => {}
                Fate::Keep | Fate::Bare => {
                    if let Some(subtype) = subtype {
                        *report.kept.entry(subtype).or_default() += 1;
                    }
                    let unlink = item
                        .entry
                        .as_ref()
                        .and_then(|entry| entry.popup)
                        .is_some_and(gone);
                    match item.id {
                        Some(id) if unlink => {
                            prepared.unlink.insert(id);
                        }
                        None if unlink => {
                            *fate = Fate::Bare;
                            changed = true;
                        }
                        _ => {}
                    }
                }
                Fate::Drop | Fate::Candidate | Fate::Stamp | Fate::Empty => {
                    if let Some(subtype) = subtype {
                        let counter = match *fate {
                            Fate::Stamp => &mut report.stamped,
                            Fate::Empty => &mut report.stamped_empty,
                            _ => &mut report.dropped,
                        };
                        *counter.entry(subtype).or_default() += 1;
                    }
                    changed = true;
                }
            }
        }
        if changed {
            let repeated = page
                .id
                .is_none_or(|id| occurrences.get(&id).copied().unwrap_or(0) > 1);
            if repeated {
                return Err(error(
                    ErrorKind::Unsupported,
                    "annots.page",
                    page.id,
                    format!(
                        "page {}: direct dictionary in /Kids or appears in the tree more than once: /Annots is not edited",
                        page.number
                    ),
                ));
            }
            prepared.annots.push((page.number, page.items, row));
        }
    }
    // `/AcroForm` (T3): removed entirely ⇔ `Widget` ∉ keep.
    let catalog = doc.catalog();
    let acro = present(doc, catalog.get(b"AcroForm"))?;
    if let Some(acro) = acro
        && !plan.keep.contains(&Name::new("Widget"))
    {
        prepared.acroform = doc.store().root();
        report.acroform_removed = prepared.acroform.is_some();
        if let Some(acro) = acro.dict() {
            let warnings = acroform_warnings(doc, acro, &report);
            report.warnings.extend(warnings);
        }
    }
    let removed: usize = untyped
        + report.dropped.values().sum::<usize>()
        + report.stamped.values().sum::<usize>()
        + report.stamped_empty.values().sum::<usize>();
    if others > 0 {
        report.warnings.push(warning(
            "annots.not_annotation",
            None,
            format!(
                "/Annots elements that are not an annotation dictionary (null, a reference to a missing object, not a dictionary): {others}; they stay as they were"
            ),
        ));
    }
    if removed > 0 && present(doc, catalog.get(b"StructTreeRoot"))?.is_some() {
        report.warnings.push(warning(
            "annots.structure",
            None,
            format!(
                "annotations removed or flattened: {removed}; references to them from the structure tree (OBJR, /StructParent) are not edited (ISO 32000-2 §14.7.5.3)"
            ),
        ));
    }
    report.warnings.extend(ctx.warnings());
    report.pages = stamps.iter().map(|page| page.number).collect();
    report.content_removed = removed > 0 || report.acroform_removed;
    prepared.stamps = stamps;
    prepared.subtype = std::mem::take(&mut ctx.subtype);
    prepared.report = report;
    Ok(prepared)
}

/// The warnings of removing `/AcroForm` (T3).
fn acroform_warnings(doc: &Document, acro: &Dict, report: &Report) -> Vec<Warning> {
    let mut out = removal_warnings(doc, acro);
    let widgets = report
        .stamped
        .get(&Name::new("Widget"))
        .copied()
        .unwrap_or(0);
    if widgets > 0
        && matches!(
            acro_value(doc, acro, b"NeedAppearances"),
            Some(Object::Bool(true))
        )
    {
        out.push(warning(
            "annots.need_appearances",
            None,
            format!(
                "/NeedAppearances true: widgets flattened: {widgets}; the appearances are taken as they are, not built from /V (Table 224: the key is deprecated in PDF 2.0)"
            ),
        ));
    }
    out
}

/// Value of `key` of `/AcroForm`, past a reference chain (a stream: `null`).
fn acro_value(doc: &Document, acro: &Dict, key: &[u8]) -> Option<Object> {
    match acro.get(key)? {
        Object::Ref(id) => match doc.get(end_or(doc, *id).ok()?).ok()??.body.clone() {
            Body::Object(object) => Some(object),
            Body::Stream(_) => Some(Object::Null),
        },
        other => Some(other.clone()),
    }
}

/// Whether `/AcroForm` has `/XFA`, "stream or array" (ISO 32000-2, Table 224).
fn has_xfa(doc: &Document, acro: &Dict) -> bool {
    if let Some(Object::Ref(id)) = acro.get(b"XFA")
        && let Ok(end) = end_or(doc, *id)
        && let Ok(Some(parsed)) = doc.get(end)
        && matches!(parsed.body, Body::Stream(_))
    {
        return true;
    }
    acro_value(doc, acro, b"XFA").is_some_and(|xfa| !matches!(xfa, Object::Null))
}

//
//
fn removal_warnings(doc: &Document, acro: &Dict) -> Vec<Warning> {
    let mut out = Vec::new();
    if matches!(acro_value(doc, acro, b"SigFlags"), Some(Object::Int(flags)) if flags & 1 != 0) {
        out.push(warning(
            "annots.signature",
            None,
            String::from(
                "/AcroForm removed while /SigFlags says there are signatures (Table 225): the signatures are invalid after a full save anyway; /Perms is not edited",
            ),
        ));
    }
    if has_xfa(doc, acro) {
        out.push(warning(
            "annots.xfa",
            None,
            String::from("/AcroForm with /XFA removed: the XFA form is gone"),
        ));
    }
    out
}

/// The page `number` of the model; an error carries the page number.
fn page_of(doc: &Document, number: usize) -> Result<Page<'_>, Error> {
    match doc.page(number) {
        Some(Ok(page)) => Ok(page),
        Some(Err(failure)) => Err(on_page(failure, number)),
        None => Err(error(
            ErrorKind::Malformed,
            "annots.page",
            None,
            format!("no page {number}"),
        )),
    }
}

/// The flattening of the page `number` with its isolation plan, and the notes of the plan. The
/// names come from the walk of the call; the plan's set is kept where they add none to it: equal
/// sets of a walk are one.
fn stamps_of(
    names: &mut Taken<'_>,
    number: usize,
    isolation: super::PagePlan,
    calls: Vec<Call>,
) -> Result<(PageStamps, Vec<Warning>), Error> {
    let modes = calls.iter().any(|call| call.mode.is_some());
    let of: &'static [Category] = if modes {
        &[Category::XObject, Category::Properties, Category::ExtGState]
    } else {
        &[Category::XObject, Category::Properties]
    };
    let avoid = names.avoid(number, of)?;
    let page = PageStamps {
        number,
        prefix: isolation.prefix,
        tail: isolation.tail,
        operands: isolation.operands,
        avoid,
        calls,
    };
    Ok((page, isolation.warnings))
}

/// What [`flatten_for_drawing`] did with the pages that have a printed annotation without `/AP`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawing {
    /// The pages whose annotations are page content now, with the notes the render would give of
    /// the annotations written and of the end of the page's own content: it no longer sees them.
    pub pages: BTreeMap<usize, Vec<Warning>>,
    /// The pages left as they were.
    pub left: BTreeSet<usize>,
    /// The pages whose own content ends with operands without an operator, with the part the edit
    /// added after it ([`leftover`]). The part paints nothing, so a later step on colours leaves
    /// it as it is.
    pub closing: BTreeMap<usize, ObjId>,
}

/// The place (stream, byte offset) of the first of the operands that the content of the page
/// `number` leaves before `closing`, a part of [`Drawing::closing`]: the first operator of that part
/// gets them, and the render notes them as extra operands of it at this place. That is no fault of
/// the file; its fault, operands without an operator, has its own note in [`Drawing::pages`].
pub fn leftover(doc: &Document, number: usize, closing: ObjId) -> Option<(ObjId, usize)> {
    let page = page_of(doc, number).ok()?;
    let mut found = None;
    super::each_operator(doc, super::OpTarget::Page(&page), &mut |record| {
        if record.span.to.stream.id() != closing {
            return true;
        }
        found = Some(record.span.from);
        false
    })
    .ok()?;
    let first = found.filter(|first| first.stream.id() != closing)?;
    Some((first.stream.id(), first.offset as usize))
}

/// The shown annotations of `pages` made page content in a document that is drawn and never written
/// (the black step of the raster devices converts page content only). A page takes part if it has a
/// printed annotation without `/AP`; then every shown annotation of it is written, those with `/AP`
/// too, else the paint order changes. Purpose Print; `gauge` gives the glyph gauge of
/// [`prepare_gauged`] over `fonts`, and is asked only if a page takes part.
///
/// Each page is decided alone: one with an annotation that cannot be written, one that cannot be
/// edited and one with a valid `/FixedPrint`, placed by the media only the device knows, stays as
/// it was. An annotation of which nothing is written stays in `/Annots`, so the render answers for
/// it. `/AcroForm` stays: a page left as it was reads it. No date is written, no undo is kept. The
/// caller has declared the document a drawing copy ([`Document::edits_for_drawing`]).
///
/// The drawings of all pages are held until the one edit, so they share one budget
/// (`Limits::decoded`), and so do their plans (`Limits::held`); a page that either does not suffice
/// for stays as it was.
pub fn flatten_for_drawing<F>(
    doc: &mut Document,
    pages: &BTreeSet<usize>,
    fonts: &F,
    gauge: impl for<'g> Fn(&'g F, &'g Document) -> Option<Box<dyn Sink + 'g>>,
) -> Drawing {
    let mut budget = super::Budget::new(super::limits(doc).decoded);
    let held = super::limits(doc).held;
    flatten_within(doc, pages, fonts, gauge, &mut budget, held)
}

/// [`flatten_for_drawing`] within `budget` and `held` bytes of plans: what a page spent before an
/// error stays spent.
fn flatten_within<F>(
    doc: &mut Document,
    pages: &BTreeSet<usize>,
    fonts: &F,
    gauge: impl for<'g> Fn(&'g F, &'g Document) -> Option<Box<dyn Sink + 'g>>,
    budget: &mut super::Budget,
    held: usize,
) -> Drawing {
    let mut drawing = Drawing::default();
    let mut prepared = Prepared::default();
    {
        let doc: &Document = doc;
        let own: Vec<usize> = pages
            .iter()
            .copied()
            .filter(|&number| draws_own(doc, number))
            .collect();
        if own.is_empty() {
            return drawing;
        }
        let limits = crate::Limits {
            held,
            ..super::limits(doc)
        };
        let Ok(names) = Taken::within(doc, &own, true, limits) else {
            drawing.left.extend(own);
            return drawing;
        };
        let mut run = Run {
            occurrences: BTreeMap::new(),
            boxed: BTreeSet::new(),
            arrays: Arrays::default(),
            names,
        };
        for number in 1..=doc.page_count() {
            if let Ok(page) = page_value_of(doc, number)
                && let Some(id) = page.id()
            {
                *run.occurrences.entry(id).or_default() += 1;
            }
        }
        for number in own {
            let mut sink = gauge(fonts, doc);
            let sink = sink.as_deref_mut().map(|sink| sink as &mut dyn Sink);
            match page_for_drawing(doc, number, sink, budget, &mut run) {
                Ok(page) => {
                    drawing.pages.insert(number, page.notes);
                    if let Some((stamps, items, row)) = page.written {
                        prepared.stamps.push(stamps);
                        prepared.annots.push((number, items, row));
                        prepared.subtype.extend(page.subtype);
                    }
                }
                Err(_) => {
                    drawing.left.insert(number);
                }
            }
        }
    }
    if prepared.is_empty() {
        return drawing;
    }
    let mut closing = BTreeMap::new();
    if doc
        .edit_pages(|edit| prepared.write(edit, &mut closing))
        .is_ok()
    {
        drawing.closing = closing;
    } else {
        // Nothing of the edit stays: memory or a limit.
        drawing.left.extend(drawing.pages.keys());
        drawing.pages.clear();
    }
    drawing
}

/// Whether the page has a printed annotation without an appearance stream; a page that cannot be
/// read has none: its render gives the error.
fn draws_own(doc: &Document, number: usize) -> bool {
    page_of(doc, number)
        .and_then(|page| page.annotations_without_nulls(Purpose::Print))
        .is_ok_and(|read| {
            read.value.iter().any(|annotation| {
                annotation.printed() && matches!(annotation.appearance(), Appearance::Own)
            })
        })
}

/// What the pages of a [`flatten_for_drawing`] share.
struct Run<'d> {
    /// How many times a page object stands in the tree.
    occurrences: BTreeMap<ObjId, usize>,
    /// [`Context::boxed`].
    boxed: BTreeSet<(ObjId, bool)>,
    arrays: Arrays,
    names: Taken<'d>,
}

/// A page of [`flatten_for_drawing`].
struct ForDrawing {
    /// The flattening, the elements of `/Annots` and their fates; `None`: nothing is written.
    written: Option<(PageStamps, Arc<Vec<Item>>, Vec<Fate>)>,
    subtype: BTreeSet<ObjId>,
    notes: Vec<Warning>,
}

/// The page `number` for [`flatten_for_drawing`]; an error leaves it as it was.
fn page_for_drawing<'g>(
    doc: &Document,
    number: usize,
    gauge: Option<&'g mut dyn Sink>,
    budget: &'g mut super::Budget,
    run: &mut Run<'_>,
) -> Result<ForDrawing, Error> {
    let left = |why: &str| {
        error(
            ErrorKind::Unsupported,
            "annots.page",
            None,
            format!("page {number}: {why}"),
        )
    };
    let page = page_value_of(doc, number)?;
    let (id, holder) = (page.id(), page.holder());
    if id.is_none_or(|id| run.occurrences.get(&id).copied().unwrap_or(0) > 1) {
        return Err(left("a direct dictionary in /Kids or repeated in the tree"));
    }
    let annots = page.dict().and_then(|page| page.get(b"Annots"));
    let held = run.names.held();
    let list = run
        .arrays
        .raw_items(doc, annots, (number, id, holder), held)?;
    row_charge(&list.items, id, held)?;
    let page = PageItems {
        number,
        id,
        items: Arc::clone(&list.items),
        popups: Arc::clone(&list.popups),
    };
    let mut row: Vec<Fate> = page
        .items
        .iter()
        .map(|item| match item.entry {
            Some(_) => Fate::Candidate,
            None => Fate::Other,
        })
        .collect();
    let mut ctx = Context::new(doc, budget);
    ctx.gauge = gauge;
    ctx.drawing = true;
    ctx.boxed = std::mem::take(&mut run.boxed);
    let mut refusals = Refusals::default();
    let calls = choose(
        doc,
        &page,
        Purpose::Print,
        &mut row,
        &mut ctx,
        &mut refusals,
        run.names.held(),
    );
    run.boxed = std::mem::take(&mut ctx.boxed);
    let calls = calls?;
    if ctx.unfit || refusals.total > 0 {
        return Err(left("an annotation only its render answers for"));
    }
    let mut written = None;
    let mut notes = Vec::new();
    if !calls.is_empty() {
        // The edit closes what the page content leaves open and fills an empty `/Contents`, so the
        // render of the page no longer finds these faults.
        let content = page_of(doc, number)?;
        notes.extend(content.contents()?.warnings);
        notes.retain(|note| note.code == "pdf.contents");
        if ctx.ended.is_none() {
            ctx.census(&content, &Arc::default())?;
        }
        notes.extend(ctx.ended.take().unwrap_or_default());
        let isolation = plans(&mut run.names, &[number], true, true)?
            .pop()
            .ok_or_else(|| left("no isolation plan"))?;
        let (mut stamps, _) = stamps_of(&mut run.names, number, isolation, calls)?;
        if stamps.operands && stamps.tail.is_empty() {
            // A part of its own for the operator that gets the operands ([`Drawing::closing`]).
            stamps.tail = b"q\nQ\n".to_vec();
        }
        touch_ready(doc, std::slice::from_ref(&stamps))?;
        // What is not flattened stays an annotation.
        for fate in row.iter_mut().filter(|fate| **fate != Fate::Stamp) {
            *fate = Fate::Keep;
        }
        written = Some((stamps, page.items, row));
    }
    notes.append(&mut ctx.notes);
    Ok(ForDrawing {
        written,
        subtype: ctx.subtype,
        notes,
    })
}

/// The page `number` without the page model and without a copy of its dictionary
/// ([`Document::page_value`]); an error carries the page number.
fn page_value_of(doc: &Document, number: usize) -> Result<ifpdf_model::Value, Error> {
    match doc.page_value(number) {
        Some(Ok(page)) => Ok(page),
        Some(Err(failure)) => Err(on_page(failure, number)),
        None => Err(error(
            ErrorKind::Malformed,
            "annots.page",
            None,
            format!("no page {number}"),
        )),
    }
}

/// A model error of the same kind, with the page number.
fn on_page(failure: Error, number: usize) -> Error {
    Error {
        kind: failure.kind,
        message: format!("page {number}: {}", failure.message),
        object: failure.object,
        offset: failure.offset,
    }
}

/// The object at the end of the reference chain of `id`; `id` itself for a chain that loops.
fn end_or(doc: &Document, id: ObjId) -> Result<ObjId, Error> {
    Ok(end_of(doc, id)?.unwrap_or(id))
}

/// A value that is there ([`present`]), borrowed from its dictionary or from the parsed object: a
/// question copies nothing.
enum Present<'o> {
    Direct(&'o Object),
    Object(ifpdf_model::Value),
    /// A chain that loops: a key that is there, of no type. For [`asked`] a large object too.
    Untyped,
}

impl Present<'_> {
    /// The object; `None` for a stream and a value of no type.
    fn object(&self) -> Option<&Object> {
        match self {
            Present::Direct(object) => Some(object),
            Present::Object(value) => value.object(),
            Present::Untyped => None,
        }
    }

    /// The dictionary, that of a stream too.
    fn dict(&self) -> Option<&Dict> {
        match self {
            Present::Direct(object) => object.as_dict(),
            Present::Object(value) => value.dict(),
            Present::Untyped => None,
        }
    }

    /// The items read for it.
    fn items(&self) -> usize {
        match self {
            Present::Object(value) => value.items(),
            _ => 0,
        }
    }
}

/// A value: a reference is followed to the end of its chain; `null` and a missing object give
/// `None` (ISO 32000-2, 7.3.10); a stream gives its dictionary; a chain that loops is a key that is
/// there, of no type.
fn present<'o>(doc: &Document, object: Option<&'o Object>) -> Result<Option<Present<'o>>, Error> {
    let found = match object {
        None => return Ok(None),
        Some(Object::Ref(id)) => match end_of(doc, *id)? {
            Some(end) => doc.value(end)?.map(Present::Object),
            None => Some(Present::Untyped),
        },
        Some(object) => Some(Present::Direct(object)),
    };
    Ok(found.filter(|found| !matches!(found.object(), Some(Object::Null))))
}

/// [`present`] for a question that a name, a number or presence answers: an object read before and
/// found large (`Store::heavy`) is there and is neither, and is not parsed again.
fn asked<'o>(doc: &Document, object: Option<&'o Object>) -> Result<Option<Present<'o>>, Error> {
    if let Some(Object::Ref(id)) = object
        && let Some(end) = end_of(doc, *id)?
        && doc.store().heavy(end)
    {
        return Ok(Some(Present::Untyped));
    }
    present(doc, object)
}

/// The category dictionary `category` of `resources`; one behind a reference is read once into
/// `read`, for `1 + items` of the steps `work`. Past them, `Limit`.
fn names_in<'r>(
    doc: &Document,
    resources: &'r Dict,
    category: Category,
    read: &'r mut BTreeMap<Category, Result<Option<Present<'static>>, Error>>,
    work: &mut u64,
) -> Result<Option<&'r Dict>, Error> {
    match resources.get(super::category_key(category)) {
        Some(Object::Dict(names)) => Ok(Some(names)),
        Some(reference @ Object::Ref(_)) => {
            if let btree_map::Entry::Vacant(slot) = read.entry(category) {
                let found = present(doc, Some(&reference.clone())).map(|found| match found {
                    Some(Present::Object(value)) => Some(Present::Object(value)),
                    _ => None,
                });
                let items = found.as_ref().ok().and_then(Option::as_ref);
                let items = items.map_or(0, Present::items);
                slot.insert(found);
                spend(work, 1 + items)?;
            }
            match read.get(&category) {
                Some(Ok(found)) => Ok(found.as_ref().and_then(Present::dict)),
                Some(Err(failure)) => Err(failure.clone()),
                None => Ok(None),
            }
        }
        _ => Ok(None),
    }
}

/// `steps` of `work`; past it `Limit`, and ever after.
fn spend(work: &mut u64, steps: usize) -> Result<(), Error> {
    match work.checked_sub(steps as u64) {
        Some(left) => {
            *work = left;
            Ok(())
        }
        None => {
            *work = 0;
            Err(Error::new(
                ErrorKind::Limit,
                "the walk of /DR is over its limit of work",
            ))
        }
    }
}

impl Arrays {
    /// The `/Annots` elements `annots` of the page `page` (its number, object and holder) from the
    /// table of the call. The direct array of a page that is a direct dictionary in `/Kids` has no
    /// place: its elements are charged to `held` and keep no object, since it is never written.
    fn raw_items(
        &mut self,
        doc: &Document,
        annots: Option<&Object>,
        page: (usize, Option<ObjId>, ObjId),
        held: &mut Held,
    ) -> Result<Arc<List>, Error> {
        let (number, id, holder) = page;
        let place = match annots {
            Some(Object::Ref(target)) => Some(end_or(doc, *target)?),
            _ => id,
        };
        if let Some(known) = place.and_then(|place| self.lists.get(&place)) {
            return Ok(Arc::clone(known));
        }
        let charge = match place {
            Some(_) => None,
            None => Some(held),
        };
        let items = self.read_items(doc, annots, holder, number, charge)?;
        let mut popups = BTreeMap::new();
        let mut others = 0;
        for (index, item) in items.iter().enumerate() {
            #[cfg(test)]
            LOOKED.set(LOOKED.get() + 1);
            let Some(entry) = &item.entry else {
                others += 1;
                continue;
            };
            if let Some(popup) = entry.popup {
                popups.entry(popup).or_insert(index);
            }
            if let (Some(id), Some(subtype)) = (item.id, &entry.subtype) {
                self.subtypes.insert(id, subtype.clone());
            }
        }
        let list = Arc::new(List {
            items: Arc::new(items),
            popups: Arc::new(popups),
            others,
        });
        if let Some(place) = place {
            self.lists.insert(place, Arc::clone(&list));
        }
        Ok(list)
    }

    /// The `/Annots` elements of a page, raw: the subtype is a name (missing or not a name gives
    /// `annots.subtype`, but with `typeless`, where the type decides nothing: no subtype); a
    /// non-dictionary is an element without an entry, a reference chain that loops too. `/Annots`
    /// `null`, or a reference to a `null` or undefined object, is no annotations (§7.3.7, §7.3.10);
    /// `/Annots` of another type, or a chain that loops, gives `annots.malformed`. With `charge`
    /// the elements are charged to it and keep no object.
    fn read_items(
        &mut self,
        doc: &Document,
        annots: Option<&Object>,
        holder: ObjId,
        number: usize,
        charge: Option<&mut Held>,
    ) -> Result<Vec<Item>, Error> {
        let bad = |what: &str| {
            error(
                ErrorKind::Malformed,
                "annots.malformed",
                Some(holder),
                format!("page {number}: {what}"),
            )
        };
        let parsed;
        let items: &[Object] = match annots {
            None | Some(Object::Null) => return Ok(Vec::new()),
            Some(Object::Array(items)) => items,
            Some(Object::Ref(id)) => {
                parsed = doc.get(end_or(doc, *id)?)?;
                match parsed.as_deref().map(|parsed| &parsed.body) {
                    None | Some(Body::Object(Object::Null)) => return Ok(Vec::new()),
                    Some(Body::Object(Object::Array(items))) => items,
                    _ => return Err(bad("/Annots is not an array")),
                }
            }
            Some(_) => return Err(bad("/Annots is not an array")),
        };
        let written = charge.is_none();
        if let Some(held) = charge {
            held.charge(size_of::<Item>().saturating_mul(items.len()), Some(holder))?;
        }
        let mut out = Vec::with_capacity(items.len());
        for object in items {
            let id = object
                .as_ref_id()
                .map(|target| end_or(doc, target))
                .transpose()?;
            let entry = match (object, id) {
                (Object::Ref(_), Some(id)) => match self.large.get(&id) {
                    Some(known) => known.clone(),
                    None => {
                        let parsed = doc.get(id)?;
                        let found = match parsed.as_deref().map(|parsed| &parsed.body) {
                            Some(Body::Object(Object::Dict(dict))) => {
                                Some(self.entry(doc, dict, Some(id), number)?)
                            }
                            _ => None,
                        };
                        if doc.store().heavy(id) {
                            self.large.insert(id, found.clone());
                        }
                        found
                    }
                },
                (Object::Dict(dict), _) => Some(self.entry(doc, dict, Some(holder), number)?),
                _ => None,
            };
            out.push(Item {
                object: written.then(|| object.clone()),
                id,
                entry,
            });
        }
        Ok(out)
    }

    /// An entry of an annotation dictionary: `/Subtype`, `/Parent`, `/Popup`; with `typeless` a
    /// `/Subtype` absent or not a name is no subtype.
    fn entry(
        &mut self,
        doc: &Document,
        dict: &Dict,
        place: Option<ObjId>,
        number: usize,
    ) -> Result<Entry, Error> {
        let subtype = asked(doc, dict.get(b"Subtype"))?;
        let subtype = match subtype.as_ref().and_then(Present::object) {
            Some(Object::Name(name)) => Some(name.clone()),
            _ if self.typeless => None,
            _ => {
                return Err(error(
                    ErrorKind::Malformed,
                    "annots.subtype",
                    place,
                    format!(
                        "page {number}: an annotation has no /Subtype or it is not a name (Table 166)"
                    ),
                ));
            }
        };
        let parent = match dict.get(b"Parent") {
            Some(Object::Ref(parent)) => {
                let parent = end_or(doc, *parent)?;
                let found = match self.parents.get(&parent) {
                    Some(known) => *known,
                    None => {
                        let parsed = doc.get(parent)?;
                        let body = parsed.as_deref().map(|parsed| &parsed.body);
                        let found = matches!(body, Some(Body::Object(Object::Dict(_))));
                        if doc.store().heavy(parent) {
                            self.parents.insert(parent, found);
                        }
                        found
                    }
                };
                found.then_some(parent)
            }
            _ => None,
        };
        let popup = dict
            .get(b"Popup")
            .and_then(Object::as_ref_id)
            .map(|popup| end_or(doc, popup))
            .transpose()?;
        Ok(Entry {
            subtype,
            parent,
            popup,
        })
    }
}

/// Common to the pages: the interpreter and the layers (on demand), the counters of the warnings
/// T7, T8, T10, appearances without `/Subtype`.
struct Context<'d, 'g> {
    doc: &'d Document,
    interpreter: Option<Interpreter<'d>>,
    layers: Option<Visibility<'d>>,
    /// PDF 2.0 and above.
    v2: bool,
    opacity_1x: usize,
    order: usize,
    /// `annots.order` on at least one page: an upper estimate ([`Overlap`]).
    order_estimated: bool,
    redact: usize,
    trapnet: usize,
    subtype: BTreeSet<ObjId>,
    /// `/AcroForm /DR` (T5): `None` means not read.
    dr: Option<Option<Dict>>,
    /// Its category dictionaries behind references, held for the call, and the steps left for the
    /// reads of this count: an eighth of `Limits::work`. Past them nothing more is counted.
    dr_names: BTreeMap<Category, Result<Option<Present<'static>>, Error>>,
    dr_work: u64,
    /// Appearances already checked for names only from `/DR`: a shared appearance is parsed once.
    dr_seen: BTreeMap<ObjId, bool>,
    dr_count: usize,
    /// The appearances without `/BBox` whose copy the budget has paid for: one per operation, one
    /// with a group beside one without.
    boxed: BTreeSet<(ObjId, bool)>,
    /// Those of `boxed` without `/Subtype`: the copy has it, the original stays.
    boxed_subtype: BTreeSet<ObjId>,
    /// Appearances on a `/Rect` of zero width or height, stamped as the raster draws them.
    zero_rect: usize,
    /// The decompression budget of the call (`Limits::decoded`): the appearances read for T5 and
    /// the `Link` border texts written. Held by the caller: the pages of [`flatten_for_drawing`]
    /// have a context each and one budget.
    budget: &'g mut super::Budget,
    /// The notes of the annotations flattened or left with nothing drawn, as the render gives
    /// them: those of the read of the list and of the page run ([`choose`]).
    notes: Vec<Warning>,
    /// The document is drawn, not written ([`flatten_for_drawing`]): the census reads as the raster
    /// does, and only the notes of the annotations written are kept: the others stay annotations,
    /// and the render notes them.
    drawing: bool,
    /// An annotation is placed by the media, or one written has an omission record: the page's
    /// render answers for it, not this operation.
    unfit: bool,
    /// The notes of the page run on the end of the page content; `None`: no run yet. Only a
    /// drawing takes them: its render finds the content closed ([`page_for_drawing`]).
    ended: Option<Vec<Warning>>,
    /// The glyph gauge the census lays own appearance text out with; without one, a drawing
    /// with text is not written.
    gauge: Option<&'g mut dyn Sink>,
}

impl<'d, 'g> Context<'d, 'g> {
    fn new(doc: &'d Document, budget: &'g mut super::Budget) -> Self {
        Context {
            doc,
            interpreter: None,
            layers: None,
            v2: doc.version().major >= 2,
            opacity_1x: 0,
            order: 0,
            order_estimated: false,
            redact: 0,
            trapnet: 0,
            subtype: BTreeSet::new(),
            dr: None,
            dr_names: BTreeMap::new(),
            dr_work: super::limits(doc).work / 8,
            dr_seen: BTreeMap::new(),
            dr_count: 0,
            boxed: BTreeSet::new(),
            boxed_subtype: BTreeSet::new(),
            zero_rect: 0,
            budget,
            notes: Vec::new(),
            drawing: false,
            unfit: false,
            ended: None,
            gauge: None,
        }
    }

    /// Counts `annotation`, flattened with its stream `appearance`, for the warnings.
    fn count_stamped(
        &mut self,
        annotation: &Annotation,
        appearance: ObjId,
        overlap: &mut Overlap,
    ) -> Result<(), Error> {
        if !self.v2 && translucent(self.doc, annotation.dict())? {
            self.opacity_1x += 1;
        }
        if annotation.rect.is_some_and(|rect| overlap.hits(&rect)) {
            self.order += 1;
            self.order_estimated |= overlap.estimated;
        }
        if annotation.subtype.as_bytes() == b"Redact" {
            self.redact += 1;
        }
        // Only for a warning, which a drawing does not give: it spends no budget there.
        if !self.drawing && self.dr_only(appearance)? {
            self.dr_count += 1;
        }
        Ok(())
    }

    /// T5: an appearance refers to a resource name that is not in its `/Resources` but is in
    /// `/AcroForm /DR` (the render and gs do not take it from there, §1 item 9). Only for the
    /// warning: what cannot be read (a stream, `/DR`, `/Resources`, a subdictionary) does not count
    /// and does not abort the operation.
    fn dr_only(&mut self, appearance: ObjId) -> Result<bool, Error> {
        Ok(match self.dr_only_read(appearance) {
            Ok(found) => found,
            Err(_) => {
                self.dr_seen.insert(appearance, false);
                false
            }
        })
    }

    fn dr_only_read(&mut self, appearance: ObjId) -> Result<bool, Error> {
        if self.dr.is_none() {
            let acro = present(self.doc, self.doc.catalog().get(b"AcroForm")).unwrap_or(None);
            let dr = acro
                .as_ref()
                .and_then(Present::dict)
                .and_then(|acro| present(self.doc, acro.get(b"DR")).unwrap_or(None));
            self.dr = Some(dr.as_ref().and_then(Present::dict).cloned());
        }
        let Some(Some(dr)) = &self.dr else {
            return Ok(false);
        };
        if let Some(seen) = self.dr_seen.get(&appearance) {
            return Ok(*seen);
        }
        if self.dr_work == 0 {
            return Ok(false);
        }
        let Some(value) = self.doc.value(appearance)? else {
            return Ok(false);
        };
        spend(&mut self.dr_work, 1 + value.items())?;
        let Some(stream) = value.stream() else {
            return Ok(false);
        };
        let own = present(self.doc, stream.dict.get(b"Resources"))?;
        let none = Dict::default();
        let own = match &own {
            Some(own) => {
                spend(&mut self.dr_work, 1 + own.items())?;
                own.dict().unwrap_or(&none)
            }
            // Without `/Resources` the appearance takes the page's (§7.8.3), which differ per
            // page while this count is kept per appearance: not counted.
            None => {
                self.dr_seen.insert(appearance, false);
                return Ok(false);
            }
        };
        let Ok(bytes) = self.budget.decode(self.doc, stream, appearance) else {
            self.dr_seen.insert(appearance, false);
            return Ok(false);
        };
        let scan = super::buffer_names(self.doc, &bytes, own, super::limits(self.doc).held)?;
        let mut read = BTreeMap::new();
        let mut found = false;
        for use_ in &scan.names {
            if use_.category == Category::Properties {
                continue;
            }
            let (category, name) = (use_.category, use_.name.as_bytes());
            let work = &mut self.dr_work;
            let names = names_in(self.doc, own, category, &mut read, work)?;
            if names.is_some_and(|names| names.contains_key(name)) {
                continue;
            }
            let names = names_in(self.doc, dr, category, &mut self.dr_names, work)?;
            if names.is_some_and(|names| names.contains_key(name)) {
                found = true;
                break;
            }
        }
        self.dr_seen.insert(appearance, found);
        Ok(found)
    }

    /// A `census` run of the page (`annotations: true`): this is how the render learns its
    /// appearance (T6). With the viewer appearances on, as the render draws: the border of a
    /// `Link` without `/AP` and every other own appearance as the render answers it, the answer
    /// kept per annotation of `list`.
    fn census(
        &mut self,
        page: &Page<'d>,
        list: &Arc<Vec<Annotation>>,
    ) -> Result<Vec<Answer>, Error> {
        let interpreter = match self.interpreter.take() {
            Some(interpreter) => interpreter,
            None => {
                let mut interpreter = Interpreter::new(self.doc, Options::default())?.value;
                interpreter.set_viewer_appearances(true);
                interpreter.set_gs_reading(self.drawing);
                interpreter
            }
        };
        let mut kept = Vec::new();
        let mut ended = Vec::new();
        let mut none = NoSink;
        let sink: &mut dyn Sink = match self.gauge.as_deref_mut() {
            Some(gauge) => gauge,
            None => &mut none,
        };
        let outcome = interpreter.census_kept(page, Arc::clone(list), sink, &mut kept, &mut ended);
        self.interpreter = Some(interpreter);
        self.ended = Some(ended);
        outcome.map(|_| kept)
    }

    /// Whether the page run does not execute `annotation`: not printed or its layer is off.
    fn not_run(&mut self, annotation: &Annotation, number: usize) -> Result<bool, Error> {
        let off = match annotation.oc() {
            Some(oc) => self.off(oc).map_err(|failure| on_page(failure, number))?,
            None => false,
        };
        Ok(!annotation.printed() || off)
    }

    /// Whether the `/OC` layer is off for printing, by the same path as in the interpreter.
    fn off(&mut self, oc: &Object) -> Result<bool, Error> {
        let layers = match self.layers.take() {
            Some(layers) => layers,
            None => Visibility::new(self.doc, self.doc.layers()?, LAYER_WORK),
        };
        match self.layers.insert(layers).visible(oc) {
            Ok(visible) => Ok(!visible),
            Err(Unread::File(error)) => Err(error),
            Err(Unread::Limit) => Err(limit(
                format!(
                    "optional content of the annotations: more than {LAYER_WORK} elements of \
                     membership dictionaries"
                ),
                None,
            )),
        }
    }

    fn warnings(&self) -> Vec<Warning> {
        let order = if self.order_estimated {
            "annotations flattened under the kept ones that came earlier in /Annots and overlap them; the kept ones are now above them; on some pages there are too many pairs for an exact check, the number is an upper estimate"
        } else {
            "annotations flattened under the kept ones that came earlier in /Annots and overlap them; the kept ones are now above them"
        };
        let mut out = Vec::new();
        let mut add = |code: &'static str, n: usize, text: &str| {
            if n > 0 {
                out.push(warning(code, None, format!("{text}: {n}")));
            }
        };
        add(
            "annots.opacity_1x",
            self.opacity_1x,
            "annotations with /CA or /ca not 1 flattened in PDF 1.x: an appearance stream does not use them (ISO 32000-2 Table 166)",
        );
        add("annots.order", self.order, order);
        add(
            "annots.dr",
            self.dr_count,
            "annotations flattened whose appearance takes a resource name only from /AcroForm /DR: the appearance is not completed, the name will not be found, as in the renderer",
        );
        add(
            "annots.redact",
            self.redact,
            "Redact marks flattened: the content under them is not removed",
        );
        add(
            "annots.appearance_subtype",
            self.subtype.len() + self.boxed_subtype.len(),
            "appearances without /Subtype got /Subtype /Form and /Type /XObject (§8.10.1, Table 93)",
        );
        add(
            "pdf.gs_repair",
            self.zero_rect,
            "annotation /Rect of zero width or height: the appearance drawn without scaling; flattened so, at the /Rect corner",
        );
        add(
            "annots.trapnet_stale",
            self.trapnet,
            "TrapNet kept on pages with changed content: the net describes the previous one (§14.11.6)",
        );
        out.extend(self.notes.iter().cloned());
        out
    }
}

/// `/CA` or `/ca` is a number other than 1.
fn translucent(doc: &Document, dict: &Dict) -> Result<bool, Error> {
    for key in [&b"CA"[..], b"ca"] {
        let value = asked(doc, dict.get(key))?;
        let value = match value.as_ref().and_then(Present::object) {
            Some(Object::Int(value)) => *value as f64,
            Some(Object::Real(value)) => value.value(),
            _ => continue,
        };
        if value != 1.0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn intersects(a: &ifpdf_model::Rect, b: &ifpdf_model::Rect) -> bool {
    a.left < b.right && b.left < a.right && a.bottom < b.top && b.bottom < a.top
}

/// The work limit of [`Overlap`] per page: a constant part and a share per annotation, so the page
/// time is linear in the number of its annotations.
const ORDER_WORK: usize = 1 << 20;
const ORDER_WORK_PER_ANNOT: usize = 64;

/// The elements of optional content arrays a [`Context`] reads for the `/OC` of the annotations
/// ([`Visibility`]).
const LAYER_WORK: usize = 1 << 24;

/// The largest number of cells of [`Overlap`] per page.
const ORDER_CELLS: usize = 1 << 18;

/// T7, `annots.order`: whether a flattened annotation intersects a kept one that was earlier in
/// `/Annots`. A grid over the enclosing rectangle of the page's `/Rect` values (the number of cells
/// is about the number of `/Rect` values, the columns to rows as the width to the height): for
/// intersecting `/Rect` values a common point lies in a cell of both (the cell number does not
/// decrease along the coordinate), so the count is exact, and pairs in different cells are not
/// enumerated. The work (cells and pairs) is bounded by the page limit: beyond it the flattened
/// annotation is checked against the enclosing rectangle of the kept ones: an intersection with a
/// kept one also gives an intersection with it, the number is an upper estimate (`estimated`).
struct Overlap {
    origin: (f64, f64),
    cell: (f64, f64),
    /// Columns and rows.
    size: (usize, usize),
    cells: Vec<Vec<usize>>,
    kept: Vec<ifpdf_model::Rect>,
    bound: Option<ifpdf_model::Rect>,
    work: usize,
    limit: usize,
    estimated: bool,
}

impl Overlap {
    /// `rects` are all `/Rect` values of the page (`normalized`): the grid bounds and the limit
    /// come from them.
    fn new(rects: impl Iterator<Item = ifpdf_model::Rect>) -> Self {
        let mut bound: Option<ifpdf_model::Rect> = None;
        let mut count = 0usize;
        for rect in rects {
            count += 1;
            bound = Some(join(bound, rect));
        }
        let total = count.clamp(1, ORDER_CELLS) as f64;
        let (origin, width, height) = match bound {
            Some(b) => ((b.left, b.bottom), b.right - b.left, b.top - b.bottom),
            None => ((0.0, 0.0), 0.0, 0.0),
        };
        let cols = if width > 0.0 && height > 0.0 {
            (total * width / height).sqrt().round()
        } else if width > 0.0 {
            total
        } else {
            1.0
        };
        let cols = cols.clamp(1.0, total) as usize;
        let rows = ((total / cols as f64).ceil() as usize).max(1);
        Overlap {
            origin,
            cell: (width / cols as f64, height / rows as f64),
            size: (cols, rows),
            cells: vec![Vec::new(); cols * rows],
            kept: Vec::new(),
            bound: None,
            work: 0,
            limit: ORDER_WORK.saturating_add(count.saturating_mul(ORDER_WORK_PER_ANNOT)),
            estimated: false,
        }
    }

    fn over(&self) -> bool {
        self.work > self.limit
    }

    /// The cell number along an axis of `count` cells: it does not decrease with `value`; a
    /// degenerate axis is one cell.
    fn index(value: f64, origin: f64, cell: f64, count: usize) -> usize {
        if cell.is_nan() || cell <= 0.0 {
            return 0;
        }
        let at = ((value - origin) / cell).floor();
        if at >= 0.0 {
            (at as usize).min(count - 1)
        } else {
            0
        }
    }

    /// The cells of `rect`: columns and rows, inclusive.
    fn span(&self, rect: &ifpdf_model::Rect) -> (usize, usize, usize, usize) {
        let (cols, rows) = self.size;
        (
            Self::index(rect.left, self.origin.0, self.cell.0, cols),
            Self::index(rect.right, self.origin.0, self.cell.0, cols),
            Self::index(rect.bottom, self.origin.1, self.cell.1, rows),
            Self::index(rect.top, self.origin.1, self.cell.1, rows),
        )
    }

    /// A kept one.
    fn keep(&mut self, rect: ifpdf_model::Rect) {
        self.bound = Some(join(self.bound, rect));
        if self.over() {
            return;
        }
        let (x0, x1, y0, y1) = self.span(&rect);
        let at = self.kept.len();
        self.kept.push(rect);
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.work += 1;
                if self.over() {
                    return;
                }
                if let Some(cell) = self.cells.get_mut(y * self.size.0 + x) {
                    cell.push(at);
                }
            }
        }
    }

    /// A flattened one: whether it intersects a kept one that was earlier.
    fn hits(&mut self, rect: &ifpdf_model::Rect) -> bool {
        if !self.over() {
            let (x0, x1, y0, y1) = self.span(rect);
            'scan: for y in y0..=y1 {
                for x in x0..=x1 {
                    self.work += 1;
                    if self.over() {
                        break 'scan;
                    }
                    for &at in self.cells.get(y * self.size.0 + x).into_iter().flatten() {
                        self.work += 1;
                        if self.kept.get(at).is_some_and(|each| intersects(each, rect)) {
                            return true;
                        }
                        if self.work > self.limit {
                            break 'scan;
                        }
                    }
                }
            }
            if !self.over() {
                return false;
            }
        }
        let hit = self.bound.is_some_and(|bound| intersects(&bound, rect));
        self.estimated |= hit;
        hit
    }
}

/// The enclosing rectangle.
fn join(bound: Option<ifpdf_model::Rect>, rect: ifpdf_model::Rect) -> ifpdf_model::Rect {
    match bound {
        None => rect,
        Some(b) => ifpdf_model::Rect {
            left: b.left.min(rect.left),
            bottom: b.bottom.min(rect.bottom),
            right: b.right.max(rect.right),
            top: b.top.max(rect.top),
        },
    }
}

/// Whether an annotation with an appearance stream is written as the page run places it: a turn, a
/// media, a mode, a repair, or a `Link` gs draws its own border of. Every other one keeps the
/// model's placement.
fn asks_the_run(annotation: &Annotation) -> bool {
    matches!(annotation.appearance(), Appearance::Stream(_))
        && (annotation.pending() != Pending::default()
            || annotation.link_ap_border().is_some()
            || annotation.repair().is_some())
}

/// The appearance stream of `annotation` where it lacks `/BBox` (absent, null or missing) and has
/// `/Resources`: the run places it, a copy with a `/BBox` is written.
fn boxless(doc: &Document, annotation: &Annotation) -> Result<Option<ObjId>, Error> {
    let Appearance::Stream(value) = annotation.appearance() else {
        return Ok(None);
    };
    let (Some(id), Some(dict)) = (value.id(), value.dict()) else {
        return Ok(None);
    };
    let boxless =
        asked(doc, dict.get(b"BBox"))?.is_none() && asked(doc, dict.get(b"Resources"))?.is_some();
    Ok(boxless.then_some(id))
}

/// The answer of the page run to `annotation`, by its place in `/Annots`; `None`: the run ended
/// before it.
fn answer_of<'a>(answers: &'a [Answer], annotation: &Annotation) -> Option<&'a Answer> {
    let at = answers
        .binary_search_by_key(&annotation.index, |answer| answer.index)
        .ok()?;
    answers.get(at)
}

/// The candidates of a page by the model in mode `purpose` (T4, T6): an invisible one is removed; a
/// visible one goes by the place of its appearance: flatten, nothing to flatten or a refusal (into
/// the list). A model error is an operation error of the same kind with the page number.
fn choose<'d>(
    doc: &'d Document,
    page: &PageItems,
    purpose: Purpose,
    row: &mut [Fate],
    ctx: &mut Context<'d, '_>,
    refusals: &mut Refusals,
    held: &mut Held,
) -> Result<Vec<Call>, Error> {
    let model_page = page_of(doc, page.number)?;
    // The null and undefined items stay `Fate::Other` with `annots.not_annotation`; the model
    // reads the dictionaries.
    let read = model_page
        .annotations_without_nulls(purpose)
        .map_err(|failure| on_page(failure, page.number))?;
    let model = Arc::new(read.value);
    let dicts: Vec<usize> = page
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.entry.is_some())
        .map(|(index, _)| index)
        .collect();
    if model.len() != dicts.len() {
        return Err(error(
            ErrorKind::Malformed,
            "annots.malformed",
            page.id,
            format!(
                "page {}: the model read {} annotations out of {} /Annots dictionaries",
                page.number,
                model.len(),
                dicts.len()
            ),
        ));
    }
    let mut calls = Vec::new();
    let mut census: Option<Result<Vec<Answer>, Error>> = None;
    // The notes of the annotations written or left with nothing drawn.
    let mut told: Vec<Warning> = Vec::new();
    let mut overlap = Overlap::new(model.iter().filter_map(|annotation| annotation.rect));
    for (&index, annotation) in dicts.iter().zip(model.iter()) {
        let Some(fate) = row.get_mut(index) else {
            continue;
        };
        if *fate == Fate::Keep {
            if let Some(rect) = annotation.rect {
                overlap.keep(rect);
            }
            continue;
        }
        if *fate != Fate::Candidate {
            continue;
        }
        if !annotation.shown() {
            // gs stamps it.
            if annotation.hidden_by_invisible() && !ctx.drawing {
                told.push(departs(annotation, crate::ops::INVISIBLE_HIDES));
            }
            *fate = Fate::Drop;
            continue;
        }
        // A shown widget with no field gs `pdfwrite` writes nothing of, with a warning: it
        // leaves `/Annots`, with the raster's note; a kept one stayed above, as copied.
        //
        if annotation.no_field() {
            if !ctx.drawing {
                told.push(Warning {
                    code: "pdf.gs_repair",
                    text: ifpdf_model::WIDGET_NO_FIELD.into(),
                    object: Some(annotation.id.unwrap_or_else(|| annotation.value.holder())),
                    offset: None,
                });
            }
            *fate = Fate::Empty;
            continue;
        }
        let place = match page.items.get(index).and_then(|item| item.id) {
            Some(id) => format!("object {} {}", id.num, id.r#gen),
            None => format!("direct dictionary (element {} of /Annots)", index + 1),
        };
        let subtype = crate::run::quoted(annotation.subtype.as_bytes());
        let number = page.number;
        let mut refuse = |code: &'static str, why: &str| {
            refusals.push(code, format!("page {number}, {place}, {subtype}: {why}"));
        };
        // A page only drawn shows nothing of it, whatever its appearance; its render answers for
        // it.
        if ctx.drawing && ctx.not_run(annotation, number)? {
            *fate = Fate::Empty;
            continue;
        }
        let place = annotation
            .placement_on_page(doc)
            .map_err(|failure| on_page(failure, number))?;
        // An appearance the model alone does not place is written as the page run placed it.
        //
        let mut placed = None;
        let boxless = match &place {
            Place::Refuse(_) => {
                boxless(doc, annotation).map_err(|failure| on_page(failure, number))?
            }
            _ => None,
        };
        if boxless.is_some() || asks_the_run(annotation) && !matches!(place, Place::Refuse(_)) {
            let (code, why) = match annotation.placement(doc) {
                Ok(Place::Synth) => (
                    "annots.own_view",
                    "an own drawing over the appearance or instead of it",
                ),
                Ok(Place::Refuse(why)) => ("annots.unsupported", why),
                _ => ("annots.unsupported", "an entry only the page run reads"),
            };
            if ctx.not_run(annotation, number)? {
                refuse(
                    code,
                    &format!(
                        "{why}, and the renderer does not execute it (not printable or switched off by a layer)"
                    ),
                );
                continue;
            }
            let census = census.get_or_insert_with(|| ctx.census(&model_page, &model));
            let answer = match census {
                Ok(answers) => answer_of(answers, annotation),
                Err(failure) => {
                    refuse(code, &format!("{why}: the page run: {}", failure.message));
                    continue;
                }
            };
            ctx.unfit |= answer.is_some_and(|answer| answer.media);
            match answer.map(|answer| (&answer.kept, answer)) {
                Some((
                    Some(Kept::Placed {
                        matrix,
                        blend,
                        grouped,
                    }),
                    answer,
                )) => {
                    told.extend(answer.notes.iter().cloned());
                    ctx.unfit |= answer.omits;
                    placed = Some((*matrix, mode(blend.as_deref()), *grouped));
                }
                Some((Some(Kept::Nothing), answer)) => {
                    if !ctx.drawing {
                        told.extend(answer.notes.iter().cloned());
                    }
                    *fate = Fate::Empty;
                    continue;
                }
                // As below: the run ended at a cut before it.
                None => {
                    *fate = Fate::Empty;
                    continue;
                }
                Some(_) => {
                    refuse(code, why);
                    continue;
                }
            }
        }
        // The clip and the place are those of the run.
        if let (Some(id), Some((matrix, mode, group))) = (boxless, &placed) {
            let (length, typed) = match doc.get(id)?.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Stream(stream)) => {
                    (stream.data.len(), stream.dict.contains_key(b"Subtype"))
                }
                _ => (0, true),
            };
            if !typed {
                ctx.boxed_subtype.insert(id);
            }
            if ctx.boxed.insert((id, *group)) {
                ctx.budget
                    .charge(length, Some(id))
                    .map_err(|failure| on_page(failure, number))?;
            }
            ctx.count_stamped(annotation, id, &mut overlap)
                .map_err(|failure| on_page(failure, number))?;
            let call = Call {
                drawn: Drawn::Boxed {
                    appearance: id,
                    matrix: *matrix,
                    group: *group,
                },
                mode: mode.clone(),
                oc: annotation.stamp_oc(doc),
            };
            push_call(&mut calls, call, held).map_err(|failure| on_page(failure, number))?;
            *fate = Fate::Stamp;
            continue;
        }
        // A `/Rect` of zero width or height is stamped as the raster draws it.
        let zero_rect = matches!(place, Place::ZeroRect { .. });
        match place {
            Place::Stamp {
                appearance,
                matrix,
                subtype_missing,
                oc,
                ..
            }
            | Place::ZeroRect {
                appearance,
                matrix,
                subtype_missing,
                oc,
                ..
            } => {
                if zero_rect {
                    ctx.zero_rect += 1;
                }
                if subtype_missing {
                    ctx.subtype.insert(appearance);
                }
                ctx.count_stamped(annotation, appearance, &mut overlap)
                    .map_err(|failure| on_page(failure, number))?;
                let (matrix, mode, grouped) = placed.unwrap_or((matrix, None, false));
                let call = Call {
                    drawn: Drawn::Form {
                        appearance,
                        matrix,
                        group: grouped.then(|| model_page.media_box()),
                    },
                    mode,
                    oc,
                };
                push_call(&mut calls, call, held).map_err(|failure| on_page(failure, number))?;
                *fate = Fate::Stamp;
            }
            Place::Empty | Place::FlatBBox => *fate = Fate::Empty,
            Place::Synth => refuse(
                "annots.own_view",
                "an own drawing over the appearance or instead of it",
            ),
            Place::Refuse(why) => refuse("annots.unsupported", why),
            Place::Own => {
                if ctx.not_run(annotation, number)? {
                    refuse(
                        "annots.own_view",
                        "without /AP, and the renderer does not execute it (not printable or switched off by a layer): its own appearance cannot be known",
                    );
                    continue;
                }
                let here = annotation.id.unwrap_or_else(|| annotation.value.holder());
                let census = census.get_or_insert_with(|| ctx.census(&model_page, &model));
                let answers = match census {
                    Ok(answers) => answers,
                    Err(failure) => {
                        refuse(
                            "annots.own_view",
                            &format!("without /AP, the page run: {}", failure.message),
                        );
                        continue;
                    }
                };
                // The answer of the page run, by the place in `/Annots`, is the only source of
                // what is written and noted.
                let Some(answer) = answer_of(answers, annotation) else {
                    // The run ended at a cut in an earlier appearance: the page shows nothing
                    // of this one.
                    *fate = Fate::Empty;
                    continue;
                };
                match &answer.kept {
                    // The drawing the census run drew is written at its place in the `/Annots`
                    // order, inside the wrapper of a stamp; a `Halted` one up to its stop, its
                    // note kept.
                    Some(Kept::Drawing {
                        pieces,
                        fonts,
                        direct,
                        look,
                    }) => {
                        if ctx.gauge.is_none() && pieces.iter().any(Ready::is_text) {
                            refuse(
                                "annots.own_view",
                                "without /AP, its own appearance has text, and no glyph gauge lays it out here",
                            );
                            continue;
                        }
                        if fonts.iter().any(
                            |font| matches!(font, KeptFont::Named(name) if metrics(name).is_none()),
                        ) {
                            refuse(
                                "annots.own_view",
                                "without /AP, its own appearance has text in a font of a name without published metrics here",
                            );
                            continue;
                        }
                        let turn = turned(look)?;
                        // The border of a `Link` is written inline.
                        let (drawn, written) = match pieces.as_slice() {
                            [border]
                                if annotation.subtype.as_bytes() == b"Link"
                                    && border.opacity.is_none()
                                    && look.blend.is_none()
                                    && border.color.is_none()
                                    && matches!(border.kind, ReadyKind::Plain) =>
                            {
                                let text = format!("{turn}{}", border.text);
                                let written = text.len();
                                (Drawn::Border(text), written)
                            }
                            _ => {
                                // Before the form copies them.
                                ctx.budget
                                    .charge(*direct, Some(here))
                                    .map_err(|failure| on_page(failure, number))?;
                                let blended = look.blend.is_some();
                                let media = model_page.media_box();
                                let form = own_form(pieces, fonts, media, &turn, blended);
                                let written = form.content.len()
                                    + form
                                        .groups
                                        .iter()
                                        .map(|(_, _, content)| content.len())
                                        .sum::<usize>();
                                (Drawn::Own(Box::new(form)), written)
                            }
                        };
                        // Many annotations may share one dash array: the written text grows as
                        // their product, so each is charged to the call budget.
                        ctx.budget
                            .charge(written, Some(here))
                            .map_err(|failure| on_page(failure, number))?;
                        told.extend(answer.notes.iter().cloned());
                        ctx.unfit |= answer.omits;
                        if annotation.rect.is_some_and(|rect| overlap.hits(&rect)) {
                            ctx.order += 1;
                            ctx.order_estimated |= overlap.estimated;
                        }
                        let call = Call {
                            drawn,
                            mode: mode(look.blend.as_deref()),
                            oc: annotation.stamp_oc(doc),
                        };
                        push_call(&mut calls, call, held)
                            .map_err(|failure| on_page(failure, number))?;
                        *fate = Fate::Stamp;
                    }
                    // Nothing drawn, the run's notes at the annotation: gs `pdfwrite` writes
                    // nothing either.
                    Some(Kept::Nothing) => {
                        if !ctx.drawing {
                            told.extend(answer.notes.iter().cloned());
                        }
                        *fate = Fate::Empty;
                    }
                    Some(Kept::Synth | Kept::Placed { .. }) | None => refuse(
                        "annots.own_view",
                        "without /AP, the page does not draw all of its own appearance, or shows a character of it in another face",
                    ),
                }
            }
        }
    }
    // A note of the read names its annotation by the object, a direct one by the holder;
    // `LINK_AP` names none, the model marks the `Link`; the note of a `3D` without Print names
    // none either, and stands once per page where such an annotation leaves the file, which gs
    // writes (measure `s316_pw`, `d3_np`). A page only drawn keeps it.
    let unprinted = !ctx.drawing
        && dicts.iter().zip(model.iter()).any(|(index, annotation)| {
            row.get(*index) == Some(&Fate::Drop) && annotation.subtype.as_bytes() == b"3D"
        });
    let mut done: BTreeSet<ObjId> = BTreeSet::new();
    let mut over = false;
    for (index, annotation) in dicts.iter().zip(model.iter()) {
        let fate = row.get(*index);
        if fate == Some(&Fate::Stamp) || !ctx.drawing && fate == Some(&Fate::Empty) {
            done.insert(annotation.id.unwrap_or_else(|| annotation.value.holder()));
        }
        over |= fate == Some(&Fate::Stamp) && annotation.link_ap_noted();
        // gs writes nothing of it.
        if fate == Some(&Fate::Stamp) && annotation.link_c_empty() {
            told.push(departs(annotation, crate::ops::LINK_C_EMPTY));
        }
    }
    // The page's notes merge as those of a page run.
    let mut notes = Notes::new(super::limits(doc).warnings);
    for note in read.warnings {
        if note.object.is_some_and(|object| done.contains(&object))
            || unprinted && note.object.is_none() && note.text == ifpdf_model::ANNOT_NOT_PRINTED_3D
        {
            notes.push(note);
        }
    }
    if over {
        notes.push(warning(
            crate::BY_STANDARD,
            None,
            ifpdf_model::ANNOT_LINK_AP.into(),
        ));
    }
    for note in told {
        notes.push(note);
    }
    notes.finish();
    ctx.notes.append(&mut notes.warnings);
    ctx.notes.append(&mut notes.repairs);
    if !calls.is_empty() {
        ctx.trapnet += dicts
            .iter()
            .zip(model.iter())
            .filter(|(index, annotation)| {
                row.get(**index) == Some(&Fate::Keep) && annotation.subtype.as_bytes() == b"TrapNet"
            })
            .count();
    }
    Ok(calls)
}

/// The `pdf.by_standard` note `text` at `annotation`.
fn departs(annotation: &Annotation, text: &str) -> Warning {
    Warning {
        code: crate::BY_STANDARD,
        text: text.into(),
        object: Some(annotation.id.unwrap_or_else(|| annotation.value.holder())),
        offset: None,
    }
}

/// `/PieceInfo` is fit for `touch_contents`: a direct dictionary, `null`, a reference chain to a
/// dictionary, to `null` or to a missing object; a stream, a chain that loops and anything else is
/// not (`dict_value` of the model).
fn piece_ready(doc: &Document, piece: &Object) -> Result<bool, Error> {
    Ok(match piece {
        Object::Null | Object::Dict(_) => true,
        Object::Ref(id) => matches!(
            doc.get(end_or(doc, *id)?)?
                .as_deref()
                .map(|parsed| &parsed.body),
            None | Some(Body::Object(Object::Null | Object::Dict(_)))
        ),
        _ => false,
    })
}

/// The refusals of `touch_contents` (`handle.rs`) before the transaction: the `/PieceInfo` of a
/// page with flattening or of the catalog is not a dictionary (a stream too) (T14). The trailer
/// `/Info` never refuses: one that is no information gives a new object.
fn touch_ready(doc: &Document, stamps: &[PageStamps]) -> Result<(), Error> {
    let bad = |object: Option<ObjId>, what: String| {
        error(ErrorKind::Malformed, "annots.piece_info", object, what)
    };
    for page in stamps {
        let model = page_of(doc, page.number)?;
        if let Some(piece) = model.dict().get(b"PieceInfo")
            && !piece_ready(doc, piece)?
        {
            return Err(bad(
                model.id(),
                format!("page {}: /PieceInfo is not a dictionary", page.number),
            ));
        }
    }
    let catalog = doc.catalog();
    let Some(piece) = catalog.get(b"PieceInfo") else {
        return Ok(());
    };
    let root = doc.store().root();
    if !piece_ready(doc, piece)? {
        return Err(bad(
            root,
            String::from("catalog /PieceInfo is not a dictionary"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Budget, Held, page_content};
    use super::{
        Annotations, Call, EditOptions, Error, Item, Overlap, Types, flatten_within, page_of,
        prepare_within,
    };
    use super::{
        Arrays, Context, Drawn, Fate, LOOKED, PageItems, Purpose, Refusals, choose, intersects,
        page_value_of,
    };
    use ifpdf_model::{Bytes, Dict, Document, ErrorKind, Limits, Name, ObjId, Object, Rect};
    use std::sync::Arc;

    use super::super::files::stream;

    /// The flattening of `-dPreserveAnnots=false` on the page `number` with a call budget of
    /// `budget` bytes: the borders written, or the error.
    fn flattened(
        doc: &Document,
        number: usize,
        budget: Option<usize>,
    ) -> Result<Vec<String>, Error> {
        let page = page_value_of(doc, number)?;
        let mut held = Held::new(&super::super::limits(doc));
        let (id, place) = (page.id(), (number, page.id(), page.holder()));
        let annots = page.dict().and_then(|page| page.get(b"Annots"));
        let list = Arrays::default().raw_items(doc, annots, place, &mut held)?;
        let page = PageItems {
            number,
            id,
            items: Arc::clone(&list.items),
            popups: Arc::clone(&list.popups),
        };
        let mut row = vec![Fate::Candidate; page.items.len()];
        let mut budget = Budget::new(budget.unwrap_or(super::super::limits(doc).decoded));
        let mut ctx = Context::new(doc, &mut budget);
        let calls = choose(
            doc,
            &page,
            Purpose::Print,
            &mut row,
            &mut ctx,
            &mut Refusals::default(),
            &mut held,
        )?;
        assert!(row.iter().all(|fate| *fate == Fate::Stamp), "{row:?}");
        Ok(calls
            .into_iter()
            .map(|call| match call.drawn {
                Drawn::Border(text) => text,
                other => panic!("{other:?}"),
            })
            .collect())
    }

    /// The border text the flattening writes is charged to the call budget. 16 print `Link`s
    /// without `/AP` share one indirect dash array of 1 000 numbers: a budget of the bytes written
    /// passes, one byte less is `Limit` at the last `Link`. The fixed budget of the call
    /// (`Limits::decoded`, 256 MiB) has no option, so the call is run here with its budget set.
    /// `prepare` reads the document only: an error leaves it as it was.
    #[test]
    fn link_border_text_is_charged_to_the_call_budget() {
        const LINKS: u32 = 16;
        let dash = format!("[{}]", "7 ".repeat(1000));
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [{}] >>",
            (0..LINKS)
                .map(|k| format!("{} 0 R ", 10 + k))
                .collect::<String>()
        );
        let links: Vec<String> = (0..LINKS)
            .map(|k| {
                format!(
                    "<< /Type /Annot /Subtype /Link /Rect [10 {0} 190 {1}] /F 4 \
                     /BS << /S /D /D 5 0 R >> >>",
                    10 * k + 5,
                    10 * k + 12
                )
            })
            .collect();
        let mut objects: Vec<(u32, u16, &[u8])> = vec![
            (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (3, 0, page.as_bytes()),
            (4, 0, b"<< /Length 0 >>\nstream\n\nendstream"),
            (5, 0, dash.as_bytes()),
        ];
        objects.extend((0..LINKS).map(|k| (10 + k, 0, links[k as usize].as_bytes())));
        let bytes = ifpdf_cos::testing::flat("1.7", &objects);
        let doc = Document::open(Bytes::from(bytes), &Limits::default()).expect("the input opens");
        let written: usize = flattened(&doc, 1, None)
            .expect("the default budget")
            .iter()
            .map(String::len)
            .sum();
        assert!(written > LINKS as usize * 2000, "{written}");
        let borders = flattened(&doc, 1, Some(written)).expect("the budget of the bytes written");
        assert_eq!(borders.len(), LINKS as usize);
        let error = flattened(&doc, 1, Some(written - 1)).expect_err("one byte less");
        assert_eq!(
            (error.kind, error.object),
            (ErrorKind::Limit, Some(ObjId::new(10 + LINKS - 1, 0))),
            "{error}"
        );
        assert!(error.message.ends_with("edit decompression limit exceeded"));
        assert!(doc.store().changed().next().is_none());
    }

    /// The drawings of all pages are held until one edit, so they share one budget. Four pages,
    /// each with the same `Link` border of `size` bytes; page 2 also has a `FreeText` that refuses
    /// without a gauge, after its border is charged; page 1 has an appearance read only for a
    /// warning of `/DR`. Three borders fit: 1, that of the refused page and 3.
    #[test]
    fn drawings_of_all_pages_share_one_budget() {
        let dash = format!("[{}]", "7 ".repeat(1000));
        let content = "0 g ".repeat(1000);
        let look = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << >> /Length {} >>\n\
             stream\n{content}\nendstream",
            content.len()
        );
        let page = |annots: &str| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 7 0 R \
                 /Annots [{annots}] >>"
            )
        };
        let (first, second, plain) = (page("8 0 R 10 0 R"), page("8 0 R 11 0 R"), page("8 0 R"));
        let bytes = ifpdf_cos::testing::flat(
            "1.7",
            &[
                (
                    1,
                    0,
                    b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [] /DR << >> >> >>",
                ),
                (
                    2,
                    0,
                    b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R 6 0 R] /Count 4 >>",
                ),
                (3, 0, first.as_bytes()),
                (4, 0, second.as_bytes()),
                (5, 0, plain.as_bytes()),
                (6, 0, plain.as_bytes()),
                (7, 0, b"<< /Length 0 >>\nstream\n\nendstream"),
                (
                    8,
                    0,
                    b"<< /Type /Annot /Subtype /Link /Rect [10 15 190 22] /F 4 \
                      /BS << /S /D /D 9 0 R >> >>",
                ),
                (9, 0, dash.as_bytes()),
                (
                    10,
                    0,
                    b"<< /Type /Annot /Subtype /Stamp /Rect [50 50 59 59] /F 4 \
                      /AP << /N 12 0 R >> >>",
                ),
                (
                    11,
                    0,
                    b"<< /Type /Annot /Subtype /FreeText /Rect [50 50 150 80] /F 4 \
                      /DA (/Helv 12 Tf 0 g) /Contents (text) >>",
                ),
                (12, 0, look.as_bytes()),
            ],
        );
        let open = || {
            Document::open(Bytes::from(bytes.clone()), &Limits::default()).expect("the input opens")
        };
        let border = flattened(&open(), 3, None)
            .expect("the default budget")
            .concat();
        let size = border.len();
        assert!(size > 2000, "{size}");
        for (budget, pages) in [(3 * size, vec![1, 3]), (3 * size - 1, vec![1])] {
            let mut doc = open();
            doc.edits_for_drawing();
            let drawing = flatten_within(
                &mut doc,
                &(1..=4).collect(),
                &(),
                |_, _| None,
                &mut Budget::new(budget),
                super::super::limits(&open()).held,
            );
            assert!(drawing.pages.keys().eq(&pages), "{budget}: {drawing:?}");
            let left: Vec<usize> = (1..=4).filter(|number| !pages.contains(number)).collect();
            assert!(drawing.left.iter().eq(&left), "{budget}: {drawing:?}");
            // The border is content of exactly the pages written.
            for number in 1..=4 {
                let page = page_of(&doc, number).expect("the page");
                let content =
                    page_content(&doc, &page, &mut Budget::new(1 << 20)).expect("the content");
                let drawn = content
                    .bytes
                    .windows(size)
                    .any(|window| window == border.as_bytes());
                assert_eq!(drawn, pages.contains(&number), "{budget}: page {number}");
            }
        }
    }

    /// A document of the objects `rest`, numbered from 3, with the `/Kids` entries `kids`.
    fn tree(kids: &[String], rest: &[String]) -> Document {
        let mut all = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids.join(" "),
                kids.len()
            ),
        ];
        all.extend_from_slice(rest);
        let numbered: Vec<(u32, u16, &[u8])> = (1..)
            .zip(&all)
            .map(|(number, body)| (number, 0, body.as_bytes()))
            .collect();
        let bytes = ifpdf_cos::testing::flat("1.7", &numbered);
        Document::open(Bytes::from(bytes), &Limits::default()).expect("the input opens")
    }

    fn page(entries: &str) -> String {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {entries} >>")
    }

    /// What the flattened pages keep until the edit shares one budget. Three pages, each with one
    /// large share: of the closing part, of the fates, of the calls, of the items of a page direct
    /// in `/Kids`. The budget has room for two shares and a half: the operation is `Limit`; a
    /// drawing leaves the third page as it was.
    #[test]
    fn plans_of_flattened_pages_share_one_budget() {
        let link = "<< /Type /Annot /Subtype /Link /Rect [10 15 190 22] /F 4 >>".to_string();
        let nulls = "null ".repeat(20_000);
        let calls = "4 0 R ".repeat(400);
        let three = |entries: &str, content: &str, array: &str| {
            let kids: Vec<String> = (6..9).map(|number| format!("{number} 0 R")).collect();
            let mut rest = vec![stream("", content), link.clone(), format!("[{array}]")];
            rest.extend(vec![page(&format!("/Contents 3 0 R {entries}")); 3]);
            tree(&kids, &rest)
        };
        let array = "/Annots 5 0 R";
        let direct = page(&format!("/Annots [{}]", "null ".repeat(1_000)));
        let rows = [
            (
                "tails",
                2 * 10_000,
                three(array, &"q ".repeat(10_000), "4 0 R"),
            ),
            (
                "fates",
                20_001 * size_of::<Fate>(),
                three(array, "", &format!("4 0 R {nulls}")),
            ),
            ("calls", 400 * size_of::<Call>(), three(array, "", &calls)),
            (
                "items",
                1_000 * size_of::<Item>(),
                tree(&vec![direct; 3], &[]),
            ),
        ];
        let plan = Annotations {
            keep: Types::None,
            stamp: Types::All,
            purpose: Purpose::Print,
        };
        for (row, share, mut doc) in rows {
            let prepared = |held: usize| {
                let limits = crate::Limits {
                    held,
                    ..super::super::limits(&doc)
                };
                prepare_within(&doc, &plan, None, limits)
                    .map(|_| ())
                    .map_err(|error| error.kind)
            };
            let budget = share * 5 / 2;
            assert_eq!(prepared(crate::Limits::default().held), Ok(()), "{row}");
            assert_eq!(prepared(budget), Err(ErrorKind::Limit), "{row}");
            assert_eq!(prepared(budget + share), Ok(()), "{row}");
            if row == "items" {
                continue;
            }
            let dict = |doc: &Document| page_of(doc, 3).expect("the page").dict().clone();
            let before = dict(&doc);
            doc.edits_for_drawing();
            let pages = (1..=3).collect();
            let mut decoded = Budget::new(1 << 28);
            let drawing = flatten_within(&mut doc, &pages, &(), |_, _| None, &mut decoded, budget);
            assert!(drawing.pages.keys().eq(&[1, 2]), "{row}: {drawing:?}");
            assert!(drawing.left.iter().eq(&[3]), "{row}: {drawing:?}");
            assert_eq!(dict(&doc), before, "{row}");
        }
    }

    /// An `/Annots` array is one list for all its pages, by its place and not by its value; an edit
    /// of one page does not take an element out of the list of the next.
    #[test]
    fn one_annots_list_per_array() {
        let items = "[<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /Popup 3 0 R >> 3 0 R]";
        let popup = "<< /Type /Annot /Subtype /Popup /Rect [0 0 9 9] >>";
        let shared = |annots: [&str; 2]| {
            let mut kids: Vec<String> = (6..8).map(|number| format!("{number} 0 R")).collect();
            // A page object that stands in `/Kids` twice, with a direct array.
            kids.extend(vec!["8 0 R".to_string(); 2]);
            let mut rest = vec![popup.to_string(), items.to_string(), items.to_string()];
            rest.extend(annots.map(|annots| page(&format!("/Annots {annots}"))));
            rest.push(page("/Annots [null]"));
            tree(&kids, &rest)
        };
        let (one, own) = (shared(["4 0 R", "4 0 R"]), shared(["4 0 R", "5 0 R"]));
        let lists = |doc: &Document| {
            let nothing = crate::Limits {
                held: 0,
                ..crate::Limits::default()
            };
            let (mut arrays, mut held) = (Arrays::default(), Held::new(&nothing));
            [1, 2, 3, 4].map(|number| {
                let page = page_value_of(doc, number).expect("the page");
                let annots = page.dict().and_then(|page| page.get(b"Annots"));
                let place = (number, page.id(), page.holder());
                arrays
                    .raw_items(doc, annots, place, &mut held)
                    .expect("the list")
            })
        };
        let [first, second, third, fourth] = lists(&one);
        assert!(Arc::ptr_eq(&first, &second) && Arc::ptr_eq(&third, &fourth));
        let [first, second, ..] = lists(&own);
        assert!(!Arc::ptr_eq(&first, &second));
        let plan = Annotations {
            keep: Types::Only([Name::new("Square")].into()),
            stamp: Types::None,
            purpose: Purpose::Print,
        };
        let written = |mut doc: Document| {
            super::apply(&mut doc, &plan, &EditOptions::default()).expect("the edit");
            [1, 2].map(|number| {
                let page = page_value_of(&doc, number).expect("the page");
                let annots = page.dict().and_then(|page| page.get(b"Annots"));
                let annots = annots.expect("/Annots");
                super::super::resolve(&doc, annots).expect("the array")
            })
        };
        let result = written(one);
        assert_eq!(result, written(own));
        let Some(Object::Array(left)) = &result[1] else {
            panic!("{result:?}");
        };
        let bare = |object: &Object| {
            object
                .as_dict()
                .is_some_and(|dict: &Dict| !dict.contains_key(b"Popup"))
        };
        assert!(left.len() == 1 && left.iter().all(bare), "{left:?}");
    }

    /// The fates of the pages are charged before the elements are looked at: 1,000 pages over one
    /// `/Annots` of 1,000 are over a budget of 100,000 at the hundred and first page.
    #[test]
    fn the_rows_of_fates_are_charged_first() {
        const N: usize = 1_000;
        let annot = "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] >>";
        let mut rest = vec![annot.to_string(), format!("[{}]", "3 0 R ".repeat(N))];
        rest.extend(vec![page("/Annots 4 0 R"); N]);
        let kids: Vec<String> = (5..5 + N).map(|number| format!("{number} 0 R")).collect();
        let doc = tree(&kids, &rest);
        let plan = Annotations {
            keep: Types::None,
            stamp: Types::None,
            purpose: Purpose::Print,
        };
        let limits = crate::Limits {
            held: 100_000,
            ..super::super::limits(&doc)
        };
        let before = LOOKED.get();
        let error = prepare_within(&doc, &plan, None, limits).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
        let looked = LOOKED.get() - before;
        assert!(looked <= 100_000 + N, "{looked}");
    }

    /// The `annots.order` grid answers as the enumeration of all pairs with the kept ones
    /// earlier (within the work limit, without an estimate).
    #[test]
    fn overlap_equals_all_pairs() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n) as f64
        };
        for round in 0..300u64 {
            let count = 1 + round % 80;
            let wide = if round % 3 == 0 { 400 } else { 30 };
            let tall = if round % 5 == 0 { 1 } else { 30 };
            let rects: Vec<(bool, Rect)> = (0..count)
                .map(|_| {
                    let (x, y) = (next(500), next(if round % 7 == 0 { 2 } else { 500 }));
                    let (w, h) = (next(wide), next(tall));
                    let rect = Rect {
                        left: x,
                        bottom: y,
                        right: x + w,
                        top: y + h,
                    };
                    (next(2) == 0.0, rect)
                })
                .collect();
            let mut overlap = Overlap::new(rects.iter().map(|(_, rect)| *rect));
            let mut kept = Vec::new();
            for (keep, rect) in &rects {
                if *keep {
                    overlap.keep(*rect);
                    kept.push(*rect);
                } else {
                    let all = kept.iter().any(|each| intersects(each, rect));
                    assert_eq!(overlap.hits(rect), all, "round {round}, {rect:?}");
                }
            }
            assert!(!overlap.estimated, "round {round}");
        }
    }
}
