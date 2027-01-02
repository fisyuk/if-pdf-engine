//! Page annotations (§12.5) and their display in print by the Ghostscript 10.08.0 rule.
//!
//! The Ghostscript rule in print: `Hidden` — never; the others — with `Print`; `Popup` — also with
//! `/Open true`; `NoView` does not act. A widget without `/FT` or `/T` along the `/Parent` chain
//! Ghostscript does not draw and complains — where by the rule above it would be printed. Under the
//! gs reading the list keeps it, marked ([`Annotation::no_field`]); in the default reading it
//! refuses the list.
//!
//!
//! A 3D without `Print` is not printed (Table 165, `pdf.by_standard`); a `Link` with an appearance
//! and a border — the appearance only (§12.5.5). gs repairs with a message —
//! [`Annotation::repair`], the not-ready 'R11+' — [`Annotation::pending`].
//!
//! The screen mode (gs `-dPrinted=false`) — [`Page::annotations_for`] with [`Purpose::View`]:
//! visible is not `Hidden` and not `NoView`; `Popup` — with `/Open true`; `ToggleNoView` does not
//! act, as in print. In both `Invisible` hides an annotation of a type the standard does not define
//! (ISO 32000-2 Table 167, bit 1). The repairs, the not-ready, the widget check and the appearance
//! choice warnings are counted for the visible ones in their own mode ([`Annotation::shown`]).
//!
//!
//! Which annotations a page run draws is an [`AnnotationChoice`]: [`rule`] gives, for each entry,
//! the purpose its flags are read by or that the choice leaves it out.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::{Dict, Error, Name, ObjId, Object};

use crate::Read;
use crate::document::Document;
use crate::layers::Wrong;
use crate::omitted::{Omissions, Omitted, Painted};
use crate::page::{Page, Rect, rect_of};
use crate::read::{
    Copies, GS_REPAIR, Got, NullItem, Nulls, Reach, Reader, STOP, Unusable, kind_of, malformed,
    number, warning,
};
use crate::value::{Step, Value, empty};
use border::{Dash, dash_of, number_of, numbers_of};

mod border;
mod own;

pub use border::{
    BorderNote, LINK_AP, LINK_AP_BORDER_BAD, LINK_AP_BORDER_NULL, LINK_AP_BORDER_SHORT,
    LINK_AP_C_NULL, LINK_BORDER_SHORT, LINK_DASH_SCALAR, LINK_NO_STYLE, LINK_RD, LINK_RD_FORM,
    LINK_ROUNDED, LINK_UNDERLINE, LinkBorder, LinkView, Resolve,
};
pub use own::{
    OWN_CIRCLE, OWN_DA_LAST_GRAY, OWN_DA_SHORT, OWN_FREETEXT, OWN_FREETEXT_DA, OWN_FREETEXT_FONT,
    OWN_FREETEXT_RD_ORDER, OWN_FREETEXT_ROTATE, OWN_INK, OWN_LINE, OWN_POLYGON, OWN_POLYGON_PATH,
    OWN_POLYLINE, OWN_RD_ORDER, OWN_SQUARE, OWN_SQUIGGLY, OWN_STAMP_UNKNOWN, OWN_STRIKEOUT,
    OWN_TEXT, OWN_UNDERLINE, OWN_WIDGET, OWN_WIDGET_FONT, OwnAppearance, OwnDrawing, OwnFont,
    OwnPiece,
};
pub use own::{
    OWN_FREETEXT_DA_LINE, OWN_FREETEXT_IC, OWN_FREETEXT_LE, OWN_HIGHLIGHT, OWN_LINE_IC,
    OWN_LINE_NEGATIVE, OWN_LOOP, OWN_LOOP_DRAWN, OWN_NULL_ALPHA, OWN_NULL_KEY, OWN_OPACITY,
    OWN_POLYLINE_IC, OWN_POLYLINE_LE, OWN_POPUP_PAGE, OWN_STAMP, OWN_STOP, OWN_WIDGET_Q2,
    OWN_WRONG_COLOR, OwnField, OwnKind, OwnLayout, OwnSpace, OwnText, OwnTextFont, own_form,
};

/// The memory of one `annotations` call over shared objects: a shared object is read once per call,
/// even if the `ifpdf-cos` cache evicted it.
#[derive(Default)]
struct Memo {
    /// The result of the widget's `/Parent` chain by the parent's number and its own `/FT`, `/T`:
    /// whether both keys are there; `Err` — the refusal text.
    fields: BTreeMap<(ObjId, bool, bool), Result<bool, String>>,
    /// `/AP /N` by the number of the indirect `/AP`.
    normals: BTreeMap<ObjId, Normal>,
    /// The `/AS` states by the place of the `/N` dictionary.
    states: BTreeMap<(ObjId, Vec<Step>), States>,
    /// `/N`, `/R`, `/D` by reference from a direct `/AP`: the value by number.
    ///
    views: BTreeMap<ObjId, Value>,
    /// The records of the annotations the reader leaves undrawn, bounds not yet set.
    skipped: Vec<Omitted>,
}

/// The found states of one `/N` dictionary. An `/AS` by reference is looked up by object number: a
/// shared huge name is not compared anew on every annotation. A direct name — by bytes, one copy
/// per name.
#[derive(Default)]
struct States {
    by_ref: BTreeMap<ObjId, Option<Value>>,
    by_name: BTreeMap<Vec<u8>, Option<Value>>,
}

/// `/AP /N` (without `/N` — `/R`, then `/D`, as gs does): no `/AP`, an `/AP` without all three, a
/// stream or a state dictionary. `fallback` — there is no `/N`: gs writes a message (measurement
/// Z2, `no_n_d`, `no_n_r`, `ap_empty`).
#[derive(Clone)]
enum Normal {
    Absent,
    /// No appearance: the repair text.
    Empty(&'static str),
    /// The stream or the state dictionary, and the repair text where it is not `/N`.
    Stream(Value, Option<&'static str>),
    States(Value, Option<&'static str>),
}

/// The text after `text` that every refusal of the stop variant ends with ([`STOP`]), as a
/// literal: the repair of an annotation is a `&'static str`.
macro_rules! stopped {
    ($text:literal) => {
        concat!($text, "; under -dPDFSTOPONERROR reading stops here")
    };
}

/// The repair of an annotation with no `/AP /N`: gs `pdfwrite` under `-dPDFSTOPONERROR` writes
/// the file where the key is absent.
pub const NO_N: &str =
    "no /AP /N: the /R appearance is taken, then /D, else an own appearance is drawn";
const NO_N_STOP: &str =
    stopped!("no /AP /N: the /R appearance is taken, then /D, else an own appearance is drawn");

/// The repair of a Link with an appearance (`/AP`) and `/C` of 2 or ≥ 5 numbers: gs draws nothing
/// of it and stops under `-dPDFSTOPONERROR`, with `/AP /N` and with `/AP` without `/N` alike;
/// without `/AP` the builder answers ([`LINK_NO_STYLE`]).
pub const LINK_C_COUNT: &str =
    "/C of a Link of 2 or ≥ 5 numbers (ISO 32000-2 Table 166: 0, 1, 3 or 4): the link is not drawn";

/// The repair of an `/AP /N` state dictionary with no `/AS`: gs `pdfwrite` under
/// `-dPDFSTOPONERROR` writes the file where the key is absent.
pub const NO_AS: &str = "/AP /N state dictionary without /AS: an own appearance is drawn";
const NO_AS_STOP: &str =
    stopped!("/AP /N state dictionary without /AS: an own appearance is drawn");

/// The refusal of a shown widget with no `/FT` or `/T` along its `/Parent` chain: gs `pdfwrite`
/// under `-dPDFSTOPONERROR` writes the file where the chain ends at an absent `/Parent`. Under
/// the gs reading the widget is marked instead ([`Annotation::no_field`]) and the text is the
/// note of the run that draws nothing of it.
///
pub const WIDGET_NO_FIELD: &str = "widget has no /FT or /T along the /Parent chain: not drawn";

/// The `pdf.gs_reading` note of an annotation with an appearance stream whose `/Subtype` is
/// absent, null, undefined or not a name (ISO 32000-2 Table 166: required, a name), in the gs
/// reading: nothing of it is drawn, as gs 10.08 skips it, silently, also under
/// `-dPDFSTOPONERROR`.
///
pub const NO_SUBTYPE: &str =
    "annotation /Subtype absent or not a name (ISO 32000-2 Table 166: required, a name): not drawn";

/// The drawn `pdf.gs_repair` note of such an annotation without `/AP`, in the gs reading: nothing
/// is drawn, as gs 10.08 does, which reports it and does not stop under `-dPDFSTOPONERROR`.
///
///
pub const NO_SUBTYPE_NO_AP: &str = "annotation without /AP whose /Subtype is absent or not a name (ISO 32000-2 Table 166: required, a name): nothing drawn";

/// The `pdf.content` note of a shown annotation without `/AP` in a PDF 2.0 file: ISO 32000-2
/// Table 166 requires it there; it is drawn as in a file below 2.0.
const NO_AP_V2: &str = "annotation without /AP in a PDF 2.0 file (ISO 32000-2 Table 166: required from PDF 2.0): drawn as without it";

/// The chosen appearance.
struct Chosen {
    stream: Option<Value>,
    view: View,
    repair: Option<&'static str>,
    /// `/AS` names a missing state.
    missing_state: bool,
    /// `/AP` absent, null or referring to an undefined object (ISO 32000-2 §7.3.10).
    absent: bool,
}

/// The `/F` bits (§12.5.3, Table 165).
const INVISIBLE: u32 = 1;
const HIDDEN: u32 = 1 << 1;
const PRINT: u32 = 1 << 2;
const NO_ZOOM: u32 = 1 << 3;
const NO_ROTATE: u32 = 1 << 4;
const NO_VIEW: u32 = 1 << 5;
/// Bits 1–10 of Table 165; the others 'shall be set to 0'.
const KNOWN: u32 = (1 << 10) - 1;

/// The annotation types of ISO 32000-2 Table 171.
const STANDARD: [&[u8]; 28] = [
    b"Text",
    b"Link",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Polygon",
    b"PolyLine",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Stamp",
    b"Caret",
    b"Ink",
    b"Popup",
    b"FileAttachment",
    b"Sound",
    b"Movie",
    b"Widget",
    b"Screen",
    b"PrinterMark",
    b"TrapNet",
    b"Watermark",
    b"3D",
    b"Redact",
    b"Projection",
    b"RichMedia",
];

/// The markup annotation types (ISO 32000-2 Table 171; ISO 32000-1 Table 169 has no `Projection`).
const MARKUP: [&[u8]; 18] = [
    b"Text",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Polygon",
    b"PolyLine",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Caret",
    b"Stamp",
    b"Ink",
    b"FileAttachment",
    b"Sound",
    b"Redact",
    b"Projection",
];

/// The appearance of an annotation when printing (§12.5.5).
#[derive(Clone, Copy, Debug)]
pub enum Appearance<'a> {
    /// The appearance stream.
    Stream(&'a Value),
    /// No appearance: gs draws its own, as without `/AP`.
    Own,
    /// Nothing: `/AS` names a missing state; a `Link` with `/C []` and no appearance stream.
    Empty,
}

/// An appearance by keys: the stream lies in `Annotation::appearance`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum View {
    Stream,
    Own,
    Empty,
}

/// Not-ready items of a printed annotation — the 'R11+' marks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Pending {
    /// The own drawing of gs: the border of a `Link` with an appearance without `/BS`. The page run
    /// draws the appearance alone; the mark stays for [`Annotation::placement`] and for the
    /// annotation operation, which asks the page run about such an annotation.
    pub synth: bool,
    /// `/FixedPrint` of a `Watermark`: gs does not read it.
    pub fixed_print: bool,
    /// `/BM` not `Normal` and not `Compatible`, or a reference chain that loops, in every PDF
    /// version (ISO 32000-2 Table 166, errata #23 and #34).
    pub blend: bool,
    /// PDF 2.0: `/CA` or `/ca` not 1, or a reference chain that loops. An appearance stream does
    /// not use them (Table 166): the mark gives only the note.
    pub opacity: bool,
    /// `NoRotate` on a page with `/Rotate` not 0: gs does not read the flag.
    pub no_rotate: bool,
}

/// The annotation reading mode (ISO 32000-2 §12.5.3, Table 167): print (`Print` and not `Hidden`)
/// or screen (not `Hidden` and not `NoView`) — as `-dPrinted` of gs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Purpose {
    Print,
    View,
}

impl Purpose {
    /// The choice that reads the flags of every entry by this purpose.
    fn choice(self) -> AnnotationChoice {
        match self {
            Purpose::Print => AnnotationChoice::Print,
            Purpose::View => AnnotationChoice::Screen,
        }
    }
}

/// Which annotations of a page are drawn. A markup annotation, a comment, is one of the types
/// of ISO 32000-2 Table 171: `Text`, `FreeText`, `Line`, `Square`, `Circle`, `Polygon`,
/// `PolyLine`, `Highlight`, `Underline`, `Squiggly`, `StrikeOut`, `Caret`, `Stamp`, `Ink`,
/// `FileAttachment`, `Sound`, `Redact`, `Projection`.
///
/// [`WithoutMarkup`] and [`MarkupOnScreen`] are the two pages of a viewer: the page itself, and the
/// page with its comments. A broken item of `/Annots` that these two do not draw does not refuse
/// the page; [`Print`] and [`Screen`] refuse what they always did.
///
/// [`Print`]: AnnotationChoice::Print
/// [`Screen`]: AnnotationChoice::Screen
/// [`WithoutMarkup`]: AnnotationChoice::WithoutMarkup
/// [`MarkupOnScreen`]: AnnotationChoice::MarkupOnScreen
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum AnnotationChoice {
    /// Nothing; `/Annots` is not read.
    None,
    /// As Ghostscript prints: `Print` and not `Hidden`, a `Popup` with `/Open true` only.
    #[default]
    Print,
    /// As Ghostscript draws for the screen (`-dPrinted=false`): neither `Hidden` nor `NoView`, a
    /// `Popup` with `/Open true` only. Replies and states are drawn too.
    Screen,
    /// As [`AnnotationChoice::Print`], less the markup annotations and less `Popup`.
    WithoutMarkup,
    /// As [`AnnotationChoice::WithoutMarkup`], and in their places in `/Annots` the markup
    /// annotations with neither `Hidden` nor `NoView`, whatever `Print` says. Left out are the
    /// replies, `/IRT` a dictionary without `/RT /Group` (Table 172: a reply is not displayed
    /// individually), and the states, a `Text` with a `/StateModel` (12.5.6.3).
    MarkupOnScreen,
}

impl AnnotationChoice {
    /// Whether a broken item of `/Annots` that the choice does not draw is passed over instead of
    /// refusing the page.
    #[doc(hidden)]
    pub fn passes_broken(self) -> bool {
        matches!(
            self,
            AnnotationChoice::WithoutMarkup | AnnotationChoice::MarkupOnScreen
        )
    }
}

/// How `choice` reads the flags of the entry `value` of the type `subtype`; `None`: it does not
/// draw the entry, whatever its flags. The one rule of every reader.
fn rule(
    reader: &mut Reader<'_>,
    choice: AnnotationChoice,
    value: &Value,
    subtype: &[u8],
) -> Result<Option<Purpose>, Error> {
    Ok(match choice {
        AnnotationChoice::None => None,
        AnnotationChoice::Print => Some(Purpose::Print),
        AnnotationChoice::Screen => Some(Purpose::View),
        _ if subtype == b"Popup" => None,
        _ if !MARKUP.contains(&subtype) => Some(Purpose::Print),
        AnnotationChoice::WithoutMarkup => None,
        AnnotationChoice::MarkupOnScreen => {
            (!answers(reader, value, subtype)?).then_some(Purpose::View)
        }
    })
}

/// Whether the markup annotation `value` is a reply or a state: by the entry alone, never by
/// its parent. A key that cannot be read is one of another kind.
fn answers(reader: &mut Reader<'_>, value: &Value, subtype: &[u8]) -> Result<bool, Error> {
    if subtype == b"Text" {
        let state = match unless_limit(reader.key(value, b"StateModel"))? {
            Some(Got::Found(found)) => !matches!(found.object(), Some(Object::Null)),
            Some(Got::Absent | Got::Missing(_)) => false,
            None => true,
        };
        if state {
            return Ok(true);
        }
    }
    let parent = match unless_limit(reader.key(value, b"IRT"))? {
        Some(Got::Found(found)) => found.stream().is_none() && found.dict().is_some(),
        _ => false,
    };
    if !parent {
        return Ok(false);
    }
    Ok(match unless_limit(reader.key(value, b"RT"))? {
        Some(Got::Found(found)) => found.object().and_then(Object::as_name) != Some(b"Group"),
        _ => true,
    })
}

/// What was read, `None` where it cannot be; an error of the kind `Limit` goes out.
fn unless_limit<T>(read: Result<T, Error>) -> Result<Option<T>, Error> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(error) if error.kind == ifpdf_cos::ErrorKind::Limit => Err(error),
        Err(_) => Ok(None),
    }
}

/// What is known about the annotations page.
#[derive(Clone, Copy)]
struct Context {
    /// The page `/Rotate` is not 0.
    rotated: bool,
    /// The document version is 2.0 and above (the greater of the header and the catalog
    /// `/Version`).
    v2: bool,
    /// Which entries are drawn.
    choice: AnnotationChoice,
    /// The page run's read ([`Page::annotations_omitted`]): an entry without a usable `/Subtype`
    /// stays in the list, marked, in the default reading too.
    marks: bool,
}

/// A page annotation.
#[derive(Clone, Debug)]
pub struct Annotation {
    /// `None` — a direct dictionary in `/Annots`.
    pub id: Option<ObjId>,
    /// The index of its item in `/Annots`, skipped items counted.
    pub index: usize,
    pub subtype: Name,
    /// `/F`: the low 32 bits of the integer.
    pub flags: u32,
    /// `/Rect`, normalized; missing — `pdf.annots`.
    pub rect: Option<Rect>,
    /// The appearance stream: `/AP /N` or its state by `/AS` (§12.5.5); without `/N` — `/R`, then
    /// `/D`, as in gs. What is drawn — [`Annotation::appearance()`].
    pub appearance: Option<Value>,
    /// The annotation dictionary.
    pub value: Value,
    printed: bool,
    /// Visible in the reading mode (`printed` when printing).
    shown: bool,
    view: View,
    repair: Option<&'static str>,
    pending: Pending,
    no_field: bool,
    /// No usable `/Subtype` in the gs reading or in the page run's read of the default reading:
    /// whether there is an appearance stream (`/AP` with `/N`).
    ///
    no_subtype: Option<bool>,
    /// The document reads with the gs reading: the code of [`Annotation::subtype_note`].
    gs_reading: bool,
    /// [`Annotation::no_field_stream`].
    no_field_stream: bool,
    entry_stop: Option<Box<(EntryStop, Error)>>,
    link_ap_border: Option<LinkApBorder>,
    /// [`Annotation::link_ap_noted`].
    link_ap_noted: bool,
    /// A print `Link` with an appearance stream gs runs no appearance stream for: `/Border`
    /// null (D1 (c)), `/C` null ([`LINK_AP_C_NULL`]), or `/C []`.
    gs_no_stream: bool,
    /// [`Annotation::link_c_empty`].
    link_c_empty: bool,
    /// [`Annotation::hidden_by_invisible`].
    hidden_by_invisible: bool,
    /// [`Annotation::omitted`]; a repeat of the item shares it.
    omitted: Option<std::sync::Arc<[Omitted]>>,
}

/// The `/Border` of a print `Link` with an appearance stream that gs reads with a message: `/BS`
/// absent or null, `/C` absent or of 1, 3 or 4 numbers. The page run notes it
/// ([`LinkApBorder::text`]); [`Annotation::placement`] answers it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkApBorder {
    /// 0, 1 or 2 items: the appearance is drawn with the drawn `pdf.gs_repair` note
    /// [`LINK_AP_BORDER_SHORT`], never stopping (`k_b_short`); the flattening does the same, the
    /// transfer refuses it ([`Place::Refuse`]).
    Short,
    /// A number or a dictionary, a third item that is a name or a string, a fourth that is a dash
    /// array with a negative item or only zeros: nothing is drawn, the `pdf.gs_repair` note
    /// [`LINK_AP_BORDER_BAD`], refused with [`crate::GS_STOP`] under `-dPDFSTOPONERROR`, else drawn,
    /// as an own appearance gs stops on (`k_b_num`, `k_b_dict`, `k_b_wname`, `k_b_wstr`,
    /// `k_b_dneg`, `k_b_dzero`); the flattening writes nothing of it and removes it, the transfer
    /// answers [`Place::Synth`].
    Stop,
}

impl LinkApBorder {
    /// The text of its `pdf.gs_repair` note.
    pub fn text(self) -> &'static str {
        match self {
            LinkApBorder::Short => LINK_AP_BORDER_SHORT,
            LinkApBorder::Stop => LINK_AP_BORDER_BAD,
        }
    }
}

/// The kind of an entry gs stops on under `-dPDFSTOPONERROR` that the stop variant of the gs
/// reading ([`Document::open_gs_reading_stop`]) reads as a mark on the annotation instead of a
/// refusal of the list:
///
/// | Kind | Entry |
/// |---|---|
/// | `Rect` | `/Rect` null or referring to an undefined object |
/// | `Parent` | a shown widget whose `/Parent` chain ends at an undefined or null object (not a direct `null`); the widget is also [`Annotation::no_field`] |
/// | `Flags` | in the kept form ([`Page::annotations_kept`]), a kept annotation whose `/F` refers to an undefined object |
///
/// [`Document::open_gs_reading_stop`]: crate::Document::open_gs_reading_stop
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryStop {
    Rect,
    Flags,
    Parent,
}

impl Annotation {
    pub fn dict(&self) -> &Dict {
        self.value.dict().unwrap_or_else(|| empty())
    }

    /// The records of what the reader of [`Page::annotations_omitted`] left out of this
    /// annotation (an unusable `/AP` or `/N`: bounds its `/Rect`), each with the warning it gave:
    /// the page run births them where it reaches the annotation and draws it, not for one the
    /// flags, the reading mode or `/OC` hide.
    pub fn omitted(&self) -> &[Omitted] {
        self.omitted.as_deref().unwrap_or_default()
    }

    /// `/OC` as it is. Ghostscript does not read it for annotations; by §8.11.3.3 a layer that
    /// is off hides the annotation — `ifpdf-content` takes it so.
    ///
    pub fn oc(&self) -> Option<&Object> {
        self.dict().get(b"OC")
    }

    /// Whether the annotation is printed: the Ghostscript rule with a few differences; one that
    /// `Invisible` hides is not ([`Annotation::hidden_by_invisible`]).
    pub fn printed(&self) -> bool {
        self.printed
    }

    /// Whether it is a markup annotation, a comment: one of the types of ISO 32000-2 Table 171
    /// ([`AnnotationChoice`]).
    pub fn is_markup(&self) -> bool {
        MARKUP.contains(&self.subtype.as_bytes())
    }

    /// Whether it is visible in the reading mode ([`Page::annotations_for`],
    /// [`Page::annotations_chosen`]): when printing —
    /// [`printed`], on screen — not `Hidden` and not `NoView`, `Popup` — with `/Open true`; in both
    /// not one that `Invisible` hides. The appearance, repairs and not-ready items are counted for
    /// visible ones and for those that `Invisible` alone hides.
    ///
    /// [`printed`]: Annotation::printed
    pub fn shown(&self) -> bool {
        self.shown
    }

    /// What is drawn when printing: the appearance stream, the own appearance of gs or nothing.
    pub fn appearance(&self) -> Appearance<'_> {
        match (self.view, &self.appearance) {
            (View::Stream, Some(stream)) => Appearance::Stream(stream),
            (View::Empty, _) => Appearance::Empty,
            _ => Appearance::Own,
        }
    }

    /// The states this annotation does not show: a copy of it for each stream of a dictionary of
    /// states in `/AP /N` (ISO 32000-2, 12.5.5) but the one in effect, each stream once. The copy
    /// shows that stream, whatever `/AS` says, and carries no repair, mark or record. An item that is
    /// no stream is passed over. Without a valid `/AS` no state is in effect, so all are given.
    ///
    /// Many annotations can name one large dictionary of states: `enter` gets it before the first of its
    /// entries is read, to count them or to know the dictionary again; on `false` no state is given.
    pub fn unshown_states(
        &self,
        doc: &Document,
        enter: &mut dyn FnMut(&Value) -> bool,
    ) -> Result<Vec<Annotation>, Error> {
        let mut reader = doc.reader();
        let mut out = Vec::new();
        let Got::Found(ap) = reader.key(&self.value, b"AP")? else {
            return Ok(out);
        };
        if ap.stream().is_some() || ap.dict().is_none() {
            return Ok(out);
        }
        let Got::Found(normal) = reader.key(&ap, b"N")? else {
            return Ok(out);
        };
        let Some(states) = normal.dict().filter(|_| normal.stream().is_none()) else {
            return Ok(out);
        };
        if !enter(&normal) {
            return Ok(out);
        }
        let mut given = BTreeSet::new();
        if let Appearance::Stream(shown) = self.appearance() {
            given.insert(shown.id());
        }
        for (name, _) in states.iter() {
            let Got::Found(state) = reader.key(&normal, name.as_bytes())? else {
                continue;
            };
            if state.stream().is_none() || !given.insert(state.id()) {
                continue;
            }
            out.push(Annotation {
                rect: self.rect,
                appearance: Some(state),
                printed: self.printed,
                shown: self.shown,
                view: View::Stream,
                ..blank(
                    self.value.clone(),
                    (self.index, self.subtype.clone(), self.flags),
                    self.gs_reading,
                )
            });
        }
        Ok(out)
    }

    /// A Ghostscript repair with a message for an annotation visible in the reading mode: the kind is
    /// in the text. A page with it is not ready ('gs-repair').
    ///
    pub fn repair(&self) -> Option<&'static str> {
        self.repair
    }

    /// Not-ready 'R11+' of an annotation visible in the reading mode.
    pub fn pending(&self) -> Pending {
        self.pending
    }

    /// The `/Border` of a print `Link` with an appearance stream that gs reads with a message,
    /// for an annotation visible in the reading mode ([`LinkApBorder`]). Not a
    /// [`Annotation::repair`]: the run notes it, drawn or stopping by its kind.
    pub fn link_ap_border(&self) -> Option<LinkApBorder> {
        self.link_ap_border
    }

    /// A `Link` with an appearance stream over which, or instead of which, gs strokes its own
    /// border: a page run gives its `pdf.by_standard` note [`LINK_AP`] once per page, without an
    /// object, so its text names no annotation. The flattening gives the note where it writes such
    /// a `Link`.
    pub fn link_ap_noted(&self) -> bool {
        self.link_ap_noted
    }

    /// A print `Link` with an appearance stream that gs draws nothing for, running no appearance
    /// stream, where the engine draws the appearance by the standard: a `/Border` null (D1 (c),
    /// [`LINK_AP_BORDER_NULL`]) or a `/C` null ([`LINK_AP_C_NULL`]), with `/BS` absent or null, or a
    /// `/C []` ([`Annotation::link_c_empty`]). After a cut of the page content gs does not stop on it
    /// (`s1179_p2b`, `cut_k_cnull`).
    pub fn gs_runs_no_stream(&self) -> bool {
        self.gs_no_stream
    }

    /// A visible `Link` with an appearance stream and `/C []`: the border is transparent (ISO 32000-2
    /// Table 166, `C`) and the appearance is drawn; gs draws nothing of it. The run of a page and the
    /// flattening note it.
    pub fn link_c_empty(&self) -> bool {
        self.link_c_empty
    }

    /// An annotation that would be visible in the reading mode but for the flag `Invisible` (bit 1 of
    /// `/F`), its `/Subtype` a name that ISO 32000-2 Table 171 does not list: by Table 167 it is
    /// neither printed nor shown; gs draws it. The run of a page and the flattening note it.
    ///
    pub fn hidden_by_invisible(&self) -> bool {
        self.hidden_by_invisible
    }

    /// A shown widget with no `/FT` or `/T` along its `/Parent` chain, read in the kept form
    /// ([`Page::annotations_kept`]) or in a document with the gs reading: the list keeps it, with
    /// nothing to draw, where the default reading refuses with [`WIDGET_NO_FIELD`].
    ///
    pub fn no_field(&self) -> bool {
        self.no_field
    }

    /// Whether an entry with no field ([`Annotation::no_field`]) read in the gs reading has an
    /// appearance stream it would draw: `/AP` with `/N`, as an entry with no `/Subtype` notes
    /// ([`Annotation::subtype_note`]); an `/AP` gs reads as no value has none. The run leaves
    /// such an entry out with a record only then: without one there is nothing to draw.
    ///
    pub fn no_field_stream(&self) -> bool {
        self.no_field_stream
    }

    /// The note of an entry whose `/Subtype` is absent, null, undefined or not a name, read in a
    /// document with the gs reading or by the page run's read [`Page::annotations_omitted`] in
    /// the default reading: such an entry stays in the list with the mark
    /// [`Annotation::no_field`] and an empty [`Annotation::subtype`], where
    /// [`Page::annotations_for`] of the default reading, the kept form and
    /// [`Page::annotations_without_nulls`] refuse the list. In the gs reading with an appearance
    /// stream `pdf.gs_reading` [`NO_SUBTYPE`]; without, the drawn `pdf.gs_repair`
    /// [`NO_SUBTYPE_NO_AP`]; neither stops under `-dPDFSTOPONERROR`. In the default reading the
    /// same texts: with an appearance stream `pdf.content` (Table 166 forbids the shape; the
    /// annotation is left out, the page drawn), without one the drawn `pdf.gs_repair`, as gs
    /// reports an error there and draws nothing (R7). `None` for every other entry.
    ///
    pub fn subtype_note(&self) -> Option<BorderNote> {
        self.no_subtype.map(|appearance| {
            let text = if appearance {
                NO_SUBTYPE
            } else {
                NO_SUBTYPE_NO_AP
            };
            let code = match (self.gs_reading, appearance) {
                (false, true) => "pdf.content",
                (true, true) => "pdf.gs_reading",
                (_, false) => "pdf.gs_repair",
            };
            BorderNote { code, text }
        })
    }

    /// The mark of an entry gs stops on ([`EntryStop`]) and the refusal it is, with today's text
    /// of the list refusal (it ends with [`STOP`]). One mark per annotation: `Rect` wins over
    /// `Flags` and `Parent`, `Flags` over `Parent`. The rest of the annotation is read as without
    /// the stop variant. Its readers raise it: the page run of the content interpreter where it
    /// reaches the annotation, before the flags, the reading mode and `/OC`, and the `pdfwrite`
    /// check of the command line by the cuts before it on the page.
    pub fn entry_stop(&self) -> Option<(EntryStop, &Error)> {
        self.entry_stop
            .as_deref()
            .map(|(kind, error)| (*kind, error))
    }

    /// How to flatten the appearance into the page content (§12.5.5) — common to the transfer of a
    /// page as a form and to the operation on annotations. Visibility is not checked: that is the
    /// caller's business. The order of checks: appearance (`Own`, `Empty`), `Synth`, not-ready
    /// items and repairs, `/BM`, the appearance stream and numbers, then `FlatBBox` before
    /// `ZeroRect` (as in the interpreter). `TrapNet` is not a refusal here: the standard does not
    /// forbid flattening it, the transfer refusal is its own check.
    ///
    pub fn placement(&self, doc: &Document) -> Result<Place, Error> {
        self.place(doc, false)
    }

    /// [`Annotation::placement`] for an annotation flattened into the content of its own page (the
    /// annotation operation). What the page run answers is no refusal here:
    /// [`Annotation::pending`], a `/Border` gs reads with a message and `/AP` without `/N`; the
    /// placement is then that of the appearance alone, without the turn, the media and the mode,
    /// which the operation takes from the run. `/BM` is not read: before PDF 2.0 it is no key of an
    /// annotation. It differs in three more places. An appearance without `/Resources` is stamped:
    /// it takes the resources of the page on which it is used (ISO 32000-2 §7.8.3), the page whose
    /// content calls it. A `/Rect` absent, `null` or undefined (Table 166 requires it) gives
    /// [`Place::Empty`], checked before the appearance stream; a `/Rect` of another shape still
    /// refuses. [`Place::ZeroRect`] is returned as by [`Annotation::placement`]: its matrix places
    /// the appearance at the `/Rect` corner, as the raster draws it.
    ///
    pub fn placement_on_page(&self, doc: &Document) -> Result<Place, Error> {
        self.place(doc, true)
    }

    /// The `/OC` a flattened annotation carries into the content (`/OC … BDC … EMC`): its own,
    /// as it is, if the catalog has `/OCProperties` (§8.11.4: `/OC` acts only with it), else
    /// none. The [`Place::Stamp`] and [`Place::ZeroRect`] of [`Annotation::placement`] carry it;
    /// so does the inline border of a `Link` without `/AP`.
    pub fn stamp_oc(&self, doc: &Document) -> Option<Object> {
        if geometry::present(doc, doc.catalog().get(b"OCProperties")) {
            self.oc().cloned()
        } else {
            None
        }
    }

    /// The refusal of an annotation with an appearance stream whose appearance alone, placed by
    /// §12.5.5, is not what the page shows, or shows with a repair.
    fn not_alone(&self, doc: &Document) -> Result<Option<Place>, Error> {
        let pending = self.pending();
        if pending.synth {
            return Ok(Some(Place::Synth));
        }
        // gs draws nothing, as for its own drawing; (d): a gs repair.
        match self.link_ap_border {
            Some(LinkApBorder::Stop) => return Ok(Some(Place::Synth)),
            Some(LinkApBorder::Short) => return Ok(Some(Place::Refuse(LINK_AP_BORDER_SHORT))),
            None => {}
        }
        let why = if pending.fixed_print {
            Some("/FixedPrint on Watermark")
        } else if pending.blend {
            Some("/BM is not /Normal")
        } else if pending.no_rotate {
            Some("NoRotate on a rotated page")
        } else {
            self.repair()
        };
        if why.is_none()
            && let Some(mode) = geometry::past(doc, self.dict().get(b"BM"))?
            && mode.object().as_name() != Some(b"Normal")
        {
            return Ok(Some(Place::Refuse("/BM is not /Normal")));
        }
        Ok(why.map(Place::Refuse))
    }

    /// [`Annotation::placement`], `own`: [`Annotation::placement_on_page`].
    fn place(&self, doc: &Document, own: bool) -> Result<Place, Error> {
        use geometry::{IDENTITY, flat, framed, numbers, rect_of, resolve};
        let appearance = match self.appearance() {
            Appearance::Stream(value) => value,
            Appearance::Own => return Ok(Place::Own),
            Appearance::Empty => return Ok(Place::Empty),
        };
        if !own && let Some(refusal) = self.not_alone(doc)? {
            return Ok(refusal);
        }
        if own
            && matches!(
                resolve(doc, self.dict().get(b"Rect"))?,
                None | Some(Object::Null)
            )
        {
            return Ok(Place::Empty);
        }
        let Some(id) = appearance.id() else {
            return Ok(Place::Refuse("appearance without an object number"));
        };
        let Some(app) = appearance.dict() else {
            return Ok(Place::Refuse("appearance is not a stream"));
        };
        if !own && !app.contains_key(b"Resources") {
            return Ok(Place::Refuse("appearance without /Resources"));
        }
        let Some((bbox_exact, bbox_gs)) = numbers(doc, app.get(b"BBox"), 4)? else {
            return Ok(Place::Refuse("appearance without a /BBox of 4 numbers"));
        };
        let (matrix_exact, matrix_gs) = match numbers(doc, app.get(b"Matrix"), 6)? {
            Some(pair) => pair,
            None if app.get(b"Matrix").is_none() => (IDENTITY.to_vec(), IDENTITY.to_vec()),
            None => return Ok(Place::Refuse("appearance /Matrix is not of 6 numbers")),
        };
        let as_matrix = |values: &[f64]| <[f64; 6]>::try_from(values).unwrap_or(IDENTITY);
        let (Some(bbox), Some(bbox_f32)) = (rect_of(&bbox_exact), rect_of(&bbox_gs)) else {
            return Ok(Place::Refuse("appearance without a /BBox of 4 numbers"));
        };
        let b_exact = framed(&bbox, &as_matrix(&matrix_exact));
        let b_gs = framed(&bbox_f32, &as_matrix(&matrix_gs));
        let Some((rect_exact, rect_gs)) = numbers(doc, self.dict().get(b"Rect"), 4)? else {
            return Ok(Place::Refuse("/Rect is not of 4 numbers"));
        };
        let (Some(rect), Some(rect_f32)) = (rect_of(&rect_exact), rect_of(&rect_gs)) else {
            return Ok(Place::Refuse("/Rect is not of 4 numbers"));
        };
        if flat(&b_exact) || flat(&b_gs) {
            return Ok(Place::FlatBBox);
        }
        let oc = self.stamp_oc(doc);
        if rect_f32.left == rect_f32.right || rect_f32.bottom == rect_f32.top {
            // The raster's translation only (`ifpdf-content` `ops.rs`).
            return Ok(Place::ZeroRect {
                appearance: id,
                matrix: [1.0, 0.0, 0.0, 1.0, rect.left, rect.bottom],
                type_missing: !app.contains_key(b"Type"),
                subtype_missing: !app.contains_key(b"Subtype"),
                oc,
            });
        }
        // The §12.5.5 algorithm: the appearance box after `/Matrix` lands in `/Rect` (A).
        let ex = (rect.right - rect.left) / (b_exact.right - b_exact.left);
        let ey = (rect.top - rect.bottom) / (b_exact.top - b_exact.bottom);
        let matrix = [
            ex,
            0.0,
            0.0,
            ey,
            rect.left - b_exact.left * ex,
            rect.bottom - b_exact.bottom * ey,
        ];
        Ok(Place::Stamp {
            appearance: id,
            matrix,
            type_missing: !app.contains_key(b"Type"),
            subtype_missing: !app.contains_key(b"Subtype"),
            oc,
        })
    }
}

/// How to flatten the annotation appearance ([`Annotation::placement`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// A call of the appearance form `appearance` with matrix A (§12.5.5) after content isolation.
    Stamp {
        appearance: ObjId,
        matrix: [f64; 6],
        /// The appearance stream has no `/Type`.
        type_missing: bool,
        /// The appearance stream has no `/Subtype` (`Do` requires it, §8.10.1 Table 93).
        subtype_missing: bool,
        /// The annotation's `/OC`, if the catalog has `/OCProperties`.
        oc: Option<Object>,
    },
    /// No appearance: gs draws its own ([`Appearance::Own`]).
    Own,
    /// Nothing to draw ([`Appearance::Empty`]).
    Empty,
    /// The own drawing of gs over the appearance or instead of it ([`Pending::synth`]); not given
    /// by [`Annotation::placement_on_page`].
    Synth,
    /// A `/Rect` of zero width or height with an appearance: gs draws the appearance without
    /// scaling (a repair), as the raster does: `matrix` is the translation to the `/Rect` corner,
    /// the other fields as in [`Place::Stamp`]. The transfer of a page as a form drops it; the
    /// annotation operation stamps it ([`Annotation::placement_on_page`]).
    ZeroRect {
        appearance: ObjId,
        matrix: [f64; 6],
        type_missing: bool,
        subtype_missing: bool,
        oc: Option<Object>,
    },
    /// The appearance box after `/Matrix` has zero area: not drawn.
    FlatBBox,
    /// Cannot be flattened correctly: the reason.
    Refuse(&'static str),
}

/// The `pdf.by_standard` note of the read of a page whose `3D` annotation lacks the Print flag, once
/// per page: gs prints it.
pub const NOT_PRINTED_3D: &str = "annotation: by the standard a 3D annotation without Print is not printed (ISO 32000-2 Table 167, 'If clear, never print the annotation')";

impl Page<'_> {
    /// The `/Annots` annotations in order when printing. No `/Annots` — empty. The same as
    /// [`Page::annotations_for`] with [`Purpose::Print`].
    pub fn annotations(&self) -> Result<Read<Vec<Annotation>>, Error> {
        self.annotations_for(Purpose::Print)
    }

    /// The `/Annots` annotations in order in the reading mode `purpose`. No `/Annots`, `null` and
    /// a reference to a missing object (§7.3.7, §7.3.10) — empty. A shown widget with no `/FT` or
    /// `/T` along its `/Parent` chain refuses the list with [`WIDGET_NO_FIELD`]; in a document
    /// with the gs reading it stays in the list, marked ([`Annotation::no_field`]), as gs draws
    /// nothing of it and the annotations after it. Under the stop variant the entries of
    /// [`EntryStop`] mark the annotation ([`Annotation::entry_stop`]) instead of refusing the
    /// list. An entry without a usable `/Subtype` refuses the list in the default reading and is
    /// marked in the gs reading; only the page run's read [`Page::annotations_omitted`] marks it
    /// in the default reading too.
    ///
    pub fn annotations_for(&self, purpose: Purpose) -> Result<Read<Vec<Annotation>>, Error> {
        let choice = purpose.choice();
        self.read_annotations((choice, false), None, false, &mut Omissions::default())
    }

    /// [`Page::annotations`] with the records of what the reader leaves undrawn of `/Annots`, each
    /// with the warning it gives: an unusable `/Annots` or item. The records of an annotation's own
    /// read stay with it ([`Annotation::omitted`]). The page run's read: in the default reading
    /// too an entry whose `/Subtype` is absent, undefined or not a name stays in the list, marked
    /// ([`Annotation::no_field`], [`Annotation::subtype_note`]), where [`Page::annotations_for`]
    /// refuses the list (Table 166 forbids it, the run leaves the annotation out, not the page); a
    /// widget without a field still refuses it.
    pub fn annotations_omitted(&self) -> Result<(Read<Vec<Annotation>>, Omissions), Error> {
        self.annotations_chosen(AnnotationChoice::Print)
    }

    /// The page run's read for `choice` ([`Page::annotations_omitted`] is the one for
    /// [`AnnotationChoice::Print`]): [`Annotation::shown`] says what the choice draws. With
    /// [`AnnotationChoice::None`] the list is empty and `/Annots` is not read.
    ///
    /// A choice that passes broken items ([`AnnotationChoice::passes_broken`]) reads of an entry it
    /// does not draw only what says so. The entry stays in the list as a stub, not
    /// [`Annotation::shown`], without `/Rect` and appearance. A null item or a reference to a
    /// missing object is skipped, with the note of the null items under the gs reading. An item
    /// that is no dictionary, or whose reference cannot be followed, is skipped with one
    /// `pdf.annots` note per page; under the gs reading the second keeps its `pdf.gs_repair` note.
    /// `/Annots` that is no array, a broken entry that is drawn, an `/F` that leaves open whether it
    /// is, and every error of the kind `Limit` refuse the list (D4).
    pub fn annotations_chosen(
        &self,
        choice: AnnotationChoice,
    ) -> Result<(Read<Vec<Annotation>>, Omissions), Error> {
        let mut skipped = Omissions::default();
        let read = self.read_annotations((choice, true), None, false, &mut skipped)?;
        Ok((read, skipped))
    }

    /// [`Page::annotations_for`] without the `/Annots` items that are `null` or refer to a `null`
    /// or undefined object (§7.3.7, §7.3.10): they are skipped, with no note, where the default
    /// reading refuses them; the list holds the annotation dictionaries of `/Annots` in order. The
    /// flattening of the annotation operation reads its page so, as the gs reading does; the
    /// caller reports the skipped items. A shown widget with no `/FT` or `/T` along its `/Parent`
    /// chain stays in the list, marked ([`Annotation::no_field`]), as the gs reading and the kept
    /// form read it, where [`Page::annotations_for`] refuses the list with [`WIDGET_NO_FIELD`] (gs
    /// `pdfwrite` writes nothing of it, with a warning, and exits 0).
    ///
    pub fn annotations_without_nulls(
        &self,
        purpose: Purpose,
    ) -> Result<Read<Vec<Annotation>>, Error> {
        let choice = purpose.choice();
        self.read_annotations((choice, false), None, true, &mut Omissions::default())
    }

    /// [`Page::annotations_for`] in the kept form of the stop variant: an annotation whose
    /// `/Subtype` `kept` takes stays an annotation in the output of a converter, so its `/F`
    /// referring to an undefined object stops with [`STOP`] (gs `pdfwrite` stops on it): a mark
    /// ([`EntryStop::Flags`]) the caller raises; its null `/AS` reads as without the variant (gs
    /// `pdfwrite` writes it, `annot_as_n`). A shown widget with no field stays in the list,
    /// marked ([`Annotation::no_field`]), where [`Page::annotations_for`] refuses the list with
    /// [`WIDGET_NO_FIELD`]. Outside the stop variant otherwise the same as
    /// [`Page::annotations_for`].
    ///
    pub fn annotations_kept(
        &self,
        purpose: Purpose,
        kept: &dyn Fn(&Name) -> bool,
    ) -> Result<Read<Vec<Annotation>>, Error> {
        self.read_annotations(
            (purpose.choice(), false),
            Some(kept),
            false,
            &mut Omissions::default(),
        )
    }

    fn read_annotations(
        &self,
        (choice, marks): (AnnotationChoice, bool),
        kept: Option<&dyn Fn(&Name) -> bool>,
        skip_nulls: bool,
        skipped: &mut Omissions,
    ) -> Result<Read<Vec<Annotation>>, Error> {
        let doc = self.document();
        let mut reader = doc.reader();
        let file = reader.file();
        let place = Some(self.value().holder());
        let mut annotations = Vec::new();
        if choice == AnnotationChoice::None {
            return Ok(reader.finish(annotations));
        }
        let passes = choice.passes_broken();
        // Under the gs reading an `/Annots` that refers to a compressed object that is a single
        // reference, or to a chain that loops, is no annotation, as gs draws it; the stop
        // variant refuses.
        if reader.gs_reading
            && let Some(Object::Ref(id)) = self.value().dict().and_then(|dict| dict.get(b"Annots"))
            && let Err(unusable) = reader.usable(*id, true)?
        {
            let text = unusable.text("/Annots");
            if reader.gs_stop {
                return Err(malformed(file, place, format!("{text}{STOP}")));
            }
            let note = warning(file, GS_REPAIR, place, format!("{text}: no annotation"));
            let record = Omitted::read(Painted::Annotation, "resource_kind", None, &note, None);
            skipped.push(record);
            reader.warn(note);
            return Ok(reader.finish(annotations));
        }
        // Under the stop variant null and undefined refuse (`annots_m`, `annots_n`).
        let Some(array) =
            reader.present_or_stop(self.value(), b"Annots", place, "/Annots", true)?
        else {
            return Ok(reader.finish(annotations));
        };
        // gs follows a chain here with an error and stops on it under the switch.
        let first = self
            .value()
            .dict()
            .and_then(|dict| dict.get(b"Annots"))
            .and_then(Object::as_ref_id);
        reader.chain_stop(first, array.id(), place, "/Annots")?;
        let len = match array.object() {
            Some(Object::Array(items)) => items.len(),
            other => {
                return Err(malformed(
                    file,
                    place,
                    format!("/Annots is not an array: {}", kind_of(other)),
                ));
            }
        };
        // A repeat of one indirect annotation in `/Annots` does not repeat the parse: a shared
        // reference does not multiply the work. A clone copies the `/Subtype` name; value paths —
        // `Arc`. The number in the result, not a copy: there is no second copy of the `/Subtype`
        // name in memory.
        let mut known: BTreeMap<ObjId, usize> = BTreeMap::new();
        let mut memo = Memo::default();
        let version = doc.version();
        let context = Context {
            rotated: self.rotate() != 0,
            v2: version.major >= 2,
            choice,
            marks,
        };
        let mut copies = Copies::new(doc.limits.file_bytes);
        // The null items under the gs reading: skipped wherever they stand.
        let mut nulls = Nulls::new("/Annots");
        // The items that are no annotation dictionary, passed over by the choice.
        let mut wrong = Wrong::default();
        for index in 0..len {
            // A repeat is recognized by number before reading.
            let raw = match array.object() {
                Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
                _ => None,
            };
            if let Some(id) = raw
                && let Some(&at) = known.get(&id)
                && let Some(seen) = annotations.get(at)
            {
                copies.spend(file, place, seen.subtype.as_bytes().len(), "annotations")?;
                // Each item is drawn on its own: a repeat shares the records of its read.
                let seen = seen.clone();
                annotations.push(Annotation { index, ..seen });
                continue;
            }
            // Under the gs reading an item that refers to a single-reference member or a loop is
            // skipped, the later items read; the stop variant refuses.
            //
            let got = if passes {
                reader.kids_item_or_unusable(&array, index, true)?
            } else {
                reader.item_or_unusable(&array, index, true)?
            };
            let got = match got {
                Ok(got) => got,
                Err(unusable) if passes && (reader.gs_stop || !reader.gs_reading) => {
                    let kind = match unusable {
                        Unusable::Loop(_) => "a reference chain that loops",
                        Unusable::Member(..) => "a compressed object that is a single reference",
                    };
                    wrong.add(index, kind);
                    continue;
                }
                Err(unusable) => {
                    let text = unusable.text("an /Annots item");
                    if reader.gs_stop {
                        return Err(malformed(file, place, format!("{text}{STOP}")));
                    }
                    let note = warning(
                        file,
                        GS_REPAIR,
                        place,
                        format!("{text}: the item is skipped"),
                    );
                    let record =
                        Omitted::read(Painted::Annotation, "resource_kind", None, &note, raw);
                    skipped.push(record);
                    reader.warn(note);
                    continue;
                }
            };
            let mut chained = match &got {
                Got::Found(found) => reader.chain_stop(raw, found.id(), place, "an /Annots item"),
                Got::Absent | Got::Missing(_) => Ok(()),
            };
            let null = match &got {
                Got::Missing(_) => true,
                Got::Found(found) => matches!(found.object(), Some(Object::Null)),
                Got::Absent => false,
            };
            if passes {
                if null {
                    if reader.gs_reading {
                        let item = reader.kids_null_item(&got, raw.is_none());
                        nulls.add(index, item.unwrap_or(NullItem::Direct));
                    }
                    continue;
                }
            } else {
                std::mem::replace(&mut chained, Ok(()))?;
            }
            // Under the stop variant the item refuses as in the default reading.
            let mut tail = "";
            if let Some(item) = reader.null_item(&got, raw.is_none()) {
                if !reader.stops(item) {
                    nulls.add(index, item);
                    continue;
                }
                tail = STOP;
            } else if skip_nulls && null {
                continue;
            }
            let value = match got {
                Got::Found(value) => value,
                Got::Missing(target) => {
                    return Err(malformed(
                        file,
                        place,
                        format!(
                            "/Annots item refers to a missing object {}{tail}",
                            number(target)
                        ),
                    ));
                }
                Got::Absent => return Err(malformed(file, place, "no /Annots item")),
            };
            if value.stream().is_some() || value.dict().is_none() {
                if passes {
                    wrong.add(index, kind_of(value.object()));
                    continue;
                }
                return Err(malformed(
                    file,
                    place,
                    format!(
                        "/Annots item is not a dictionary: {}{tail}",
                        kind_of(value.object())
                    ),
                ));
            }
            if value.id().is_none() {
                reader.warn(warning(
                    file,
                    "pdf.annots",
                    place,
                    "direct annotation dictionary in /Annots instead of an indirect reference (Table 30)",
                ));
            }
            if let Some(id) = value.id() {
                let parsed = annotation(
                    &mut reader,
                    &mut memo,
                    value,
                    context,
                    (kept, skip_nulls),
                    (index, doc.limits.depth),
                )?;
                if parsed.shown {
                    chained?;
                }
                copies.spend(file, place, parsed.subtype.as_bytes().len(), "annotations")?;
                known.insert(id, annotations.len());
                annotations.push(own_records(parsed, &mut memo));
                continue;
            }
            let parsed = annotation(
                &mut reader,
                &mut memo,
                value,
                context,
                (kept, skip_nulls),
                (index, doc.limits.depth),
            )?;
            // Each annotation has its own copy of the `/Subtype` name: by a reference to a shared
            // name it would repeat on every item.
            copies.spend(file, place, parsed.subtype.as_bytes().len(), "annotations")?;
            annotations.push(own_records(parsed, &mut memo));
        }
        nulls.finish(&mut reader, place, None);
        if let Some(text) = wrong.text(
            "items are not annotation dictionaries",
            "item is not an annotation dictionary",
            |index| format!("at index {index}"),
            |part, _| format!("/Annots: {part}: skipped (ISO 32000-2 Table 31)"),
        ) {
            reader.warn(warning(file, "pdf.annots", place, text));
        }
        Ok(reader.finish(annotations))
    }
}

/// `parsed` with the records its read left in `memo` ([`Annotation::omitted`]), bounds its
/// `/Rect`.
fn own_records(parsed: Annotation, memo: &mut Memo) -> Annotation {
    if memo.skipped.is_empty() {
        return parsed;
    }
    let own: Vec<Omitted> = memo
        .skipped
        .drain(..)
        .map(|record| Omitted {
            bounds: parsed.rect,
            ..record
        })
        .collect();
    Annotation {
        omitted: Some(own.into()),
        ..parsed
    }
}

/// The kept form's choice of subtypes ([`Page::annotations_kept`]); `None`: not the kept form.
type Kept<'a> = Option<&'a dyn Fn(&Name) -> bool>;

fn annotation(
    reader: &mut Reader<'_>,
    memo: &mut Memo,
    value: Value,
    context: Context,
    (kept, skip_nulls): (Kept<'_>, bool),
    (index, depth): (usize, usize),
) -> Result<Annotation, Error> {
    let file = reader.file();
    let place = Some(value.holder());
    let refuse = |message: String| malformed(file, place, message);
    let missing = |key: &str, target: ObjId| {
        malformed(
            file,
            place,
            format!(
                "/{key} of the annotation refers to a missing object {}",
                number(target)
            ),
        )
    };
    // In the gs reading (not the kept form, not the list without nulls) an entry without a
    // usable `/Subtype` stays, marked, as gs skips it; so does the page run's read in the
    // default reading (Table 166 forbids the shape, the run leaves the annotation out, not the
    // page).
    let skips = (reader.gs_reading || context.marks) && kept.is_none() && !skip_nulls;
    let subtype = match reader.key(&value, b"Subtype")? {
        Got::Absent if skips => None,
        Got::Absent => return Err(refuse(String::from("annotation has no /Subtype"))),
        Got::Missing(_) if skips => None,
        Got::Missing(target) => return Err(missing("Subtype", target)),
        Got::Found(found) => match found.object().and_then(Object::as_name) {
            Some(name) => Some(Name::new(name)),
            None if skips => None,
            None => {
                return Err(refuse(format!(
                    "annotation /Subtype is not a name: {}",
                    kind_of(found.object())
                )));
            }
        },
    };
    let no_subtype = match subtype {
        Some(_) => None,
        None => Some(match reader.key(&value, b"AP")? {
            Got::Found(found) => found.dict().is_some_and(|dict| dict.get(b"N").is_some()),
            Got::Absent | Got::Missing(_) => false,
        }),
    };
    let subtype = subtype.unwrap_or_else(|| Name::new(b""));
    let drawn_by = rule(reader, context.choice, &value, subtype.as_bytes())?;
    let kept_form = kept.is_some();
    let kept = kept.is_some_and(|kept| kept(&subtype));
    // `/F`, `/Rect`: null and a reference to a missing object are the absent key (§7.3.7,
    // §7.3.10).
    let got = match drawn_by {
        Some(_) => reader.key(&value, b"F")?,
        // The choice leaves the entry out whatever `/F` is.
        None => unless_limit(reader.key(&value, b"F"))?.unwrap_or(Got::Absent),
    };
    //
    //
    let mut mark = None;
    if kept && matches!(got, Got::Missing(_)) && reader.stop_got(&got, true) {
        let error = reader.stop_error(&got, place, "/F of the annotation");
        mark = Some((EntryStop::Flags, error));
    }
    let flags = match reader.absent(got, place, "/F of the annotation") {
        Got::Absent | Got::Missing(_) => 0,
        Got::Found(found) => match found.object() {
            Some(Object::Int(raw)) => flags(reader, *raw, place),
            _ if drawn_by.is_none() => 0,
            other => {
                return Err(refuse(format!(
                    "annotation /F is not an integer: {}",
                    kind_of(other)
                )));
            }
        },
    };
    // The popup's `/Open` is read at most once: both modes ask for it.
    let mut opened = None;
    let name = subtype.as_bytes();
    // An entry the choice does not draw is left out before `/Rect`, `/FT` and `/AP` are read. One
    // without a usable `/Subtype` goes on: the run notes it.
    let unseen = flags & INVISIBLE != 0 && no_subtype.is_none() && !STANDARD.contains(&name);
    let early = if context.choice.passes_broken() {
        let (printed, shown) = visible(reader, drawn_by, &value, (name, flags), &mut opened)?;
        if !shown && no_subtype.is_none() {
            if let Some(purpose) = drawn_by {
                not_printed(reader, purpose, name, flags);
            }
            let gs_reading = reader.gs_reading;
            return Ok(Annotation {
                printed: printed && !unseen,
                ..blank(value, (index, subtype, flags), gs_reading)
            });
        }
        Some((printed, shown))
    } else {
        None
    };
    let purpose = drawn_by.unwrap_or(Purpose::Print);
    let got = reader.key(&value, b"Rect")?;
    //
    //
    if reader.stop_got(&got, true) {
        let error = reader.stop_error(&got, place, "/Rect of the annotation");
        mark = Some((EntryStop::Rect, error));
    }
    let rect = match reader.absent(got, place, "/Rect of the annotation") {
        Got::Absent | Got::Missing(_) => {
            reader.warn(warning(
                file,
                "pdf.annots",
                place,
                "annotation has no /Rect (Table 164)",
            ));
            None
        }
        Got::Found(found) => {
            Some(rect_of(reader, found.object(), "Rect", place, None)?.normalized())
        }
    };
    let (printed, shown) = match early {
        Some(early) => early,
        None => visible(reader, drawn_by, &value, (name, flags), &mut opened)?,
    };
    // An invisible widget without `/FT` or `/T` is skipped silently by Ghostscript.
    let no_field = no_subtype.is_some()
        || (name == b"Widget"
            && shown
            && match field(reader, memo, &value, depth) {
                Ok(found) => !found,
                // The chain ended at an undefined or null object under the stop variant: the
                // widget without a field, with the mark.
                Err(error)
                    if reader.gs_stop
                        && error.message.strip_suffix(STOP) == Some(WIDGET_NO_FIELD) =>
                {
                    mark.get_or_insert((EntryStop::Parent, error));
                    true
                }
                Err(error) => return Err(error),
            });
    let entry_stop = mark.map(Box::new);
    if no_field {
        // The kept form marks the widget alone, so the annotations beside it are still read
        // ([`Annotation::no_field`]); so does the gs reading (gs draws nothing of it and the
        // annotations after it), and the read of the edit (gs `pdfwrite` writes nothing of it).
        // An entry without `/Subtype` the run's read marks passes; a widget without a field keeps
        // the default-reading refusal.
        //
        //
        if !kept_form && !reader.gs_reading && !skip_nulls && no_subtype.is_none() {
            return Err(refuse(String::from(WIDGET_NO_FIELD)));
        }
        // The widget's `/AP` read as for an entry with no `/Subtype`, in the gs reading the run
        // takes.
        let no_field_stream = match no_subtype {
            Some(stream) => stream,
            None if skips => match reader.key_or_unusable(&value, b"AP")? {
                Ok(Got::Found(found)) => found.dict().is_some_and(|dict| dict.get(b"N").is_some()),
                Ok(Got::Absent | Got::Missing(_)) | Err(_) => false,
            },
            None => false,
        };
        return Ok(Annotation {
            rect,
            printed,
            shown,
            no_field: true,
            no_subtype,
            no_field_stream,
            entry_stop,
            ..blank(value, (index, subtype, flags), reader.gs_reading)
        });
    }
    not_printed(reader, purpose, name, flags);
    let chosen = appearance(reader, memo, &value, kept)?;
    let mut view = chosen.view;
    let mut repair = None;
    let mut pending = Pending::default();
    let mut link_ap_border = None;
    let mut link_ap_noted = false;
    let mut gs_no_stream = false;
    let mut link_c_empty = false;
    if shown {
        repair = chosen.repair;
        // ISO 32000-2 Table 166 requires `/AP` from PDF 2.0 only (ISO 32000-1 makes it
        // optional), except for a `Popup`, `Projection` or `Link` and for a `/Rect` that is
        // a point; such a 2.0 file is broken input, drawn as without it.
        let point = rect.is_some_and(|r| r.left == r.right && r.bottom == r.top);
        if chosen.absent
            && context.v2
            && !point
            && ![&b"Popup"[..], b"Projection", b"Link"].contains(&name)
        {
            reader.warn(warning(file, "pdf.content", place, NO_AP_V2));
        }
        if chosen.missing_state {
            reader.warn(warning(
                file,
                "pdf.annots",
                place,
                "/AS names a state that is not in /AP /N (Table 164): nothing is drawn",
            ));
        }
        if name == b"Link" {
            let link = link(reader, &value, view, chosen.absent)?;
            if link.empty {
                view = View::Empty;
            }
            // A Link's repair that empties it (`LINK_C_COUNT`) wins over `NO_N`: nothing of it
            // is drawn. Any other Link repair yields to `NO_N`, as at the base (the short
            // `/Border` of a Link with `/AP /R` only stays drawn).
            repair = if link.empty {
                link.repair.or(repair)
            } else {
                repair.or(link.repair)
            };
            pending.synth |= link.synth;
            link_ap_border = link.mark;
            link_ap_noted = link.noted || link.synth;
            gs_no_stream = link.no_stream;
            link_c_empty = link.transparent;
        }
        if name == b"Popup" {
            match view {
                View::Stream => reader.warn(warning(
                    file,
                    "pdf.annots",
                    place,
                    "open Popup with /AP (§12.5.6.14: 'shall have no appearance stream'): the appearance is drawn",
                )),
                // An open `Popup` without `/AP` is answered by the own appearance builder; where
                // it answers *not drawn here*, the caller's `annotation_synth`.
                //
                View::Own | View::Empty => {}
            }
        }
        if flags & NO_ZOOM != 0 {
            reader.warn(warning(
                file,
                "pdf.gs_reading",
                place,
                "standard: NoZoom — the appearance does not scale with page magnification (Table 165); taken: the flag is not read",
            ));
        }
        pending.no_rotate = flags & NO_ROTATE != 0 && context.rotated;
        pending.fixed_print = name == b"Watermark" && present(reader, &value, b"FixedPrint")?;
        pending.blend = blend(reader, &value, context.v2)?;
        pending.opacity = context.v2 && opacity(reader, &value)?;
    }
    Ok(Annotation {
        id: value.id(),
        index,
        subtype,
        flags,
        rect,
        appearance: chosen.stream,
        value,
        // Table 167, bit 1: the appearance is read as of a visible one, for a run as gs draws it.
        printed: printed && !unseen,
        shown: shown && !unseen,
        view,
        repair,
        pending,
        no_field: false,
        no_subtype: None,
        gs_reading: reader.gs_reading,
        no_field_stream: false,
        entry_stop,
        link_ap_border,
        link_ap_noted,
        gs_no_stream,
        link_c_empty,
        hidden_by_invisible: shown && unseen,
        omitted: None,
    })
}

/// Whether the entry `value` of the type `name` is printed and whether it is drawn, its flags read by
/// `drawn_by`; with `None` it is not, and a popup whose `/Open` cannot be read counts as closed.
fn visible(
    reader: &mut Reader<'_>,
    drawn_by: Option<Purpose>,
    value: &Value,
    (name, flags): (&[u8], u32),
    opened: &mut Option<bool>,
) -> Result<(bool, bool), Error> {
    let mut open = |reader: &mut Reader<'_>| {
        if name != b"Popup" {
            return Ok(true);
        }
        let read = open(reader, value, opened);
        match drawn_by {
            Some(_) => read,
            None => Ok(unless_limit(read)?.unwrap_or(false)),
        }
    };
    // gs: 3D is printed without `Print` too; by Table 165 — not. `Popup` — only with `/Open
    // true`.
    let printed = flags & HIDDEN == 0 && flags & PRINT != 0 && open(reader)?;
    // Screen: not `Hidden` and not `NoView`.
    //
    let shown = match drawn_by {
        None => false,
        Some(Purpose::Print) => printed,
        Some(Purpose::View) => flags & (HIDDEN | NO_VIEW) == 0 && open(reader)?,
    };
    Ok((printed, shown))
}

/// The `pdf.by_standard` note of a `3D` annotation without Print ([`NOT_PRINTED_3D`]).
fn not_printed(reader: &mut Reader<'_>, purpose: Purpose, name: &[u8], flags: u32) {
    if purpose == Purpose::Print && name == b"3D" && flags & (PRINT | HIDDEN) == 0 {
        let file = reader.file();
        // Once per page per mode (R10): without an object number.
        reader.warn(warning(file, "pdf.by_standard", None, NOT_PRINTED_3D));
    }
}

/// The annotation `value` with nothing to draw, neither printed nor shown.
fn blank(
    value: Value,
    (index, subtype, flags): (usize, Name, u32),
    gs_reading: bool,
) -> Annotation {
    Annotation {
        id: value.id(),
        index,
        subtype,
        flags,
        rect: None,
        appearance: None,
        value,
        printed: false,
        shown: false,
        view: View::Empty,
        repair: None,
        pending: Pending::default(),
        no_field: false,
        no_subtype: None,
        gs_reading,
        no_field_stream: false,
        entry_stop: None,
        link_ap_border: None,
        link_ap_noted: false,
        gs_no_stream: false,
        link_c_empty: false,
        hidden_by_invisible: false,
        omitted: None,
    }
}

/// `/Open true` of a `Popup`; another value or none — closed (Table 183). What was read is kept in
/// `opened`.
fn open(reader: &mut Reader<'_>, value: &Value, opened: &mut Option<bool>) -> Result<bool, Error> {
    if let Some(known) = *opened {
        return Ok(known);
    }
    let known = match reader.key(value, b"Open") {
        Ok(Got::Found(found)) => matches!(found.object(), Some(Object::Bool(true))),
        Ok(_) => false,
        // Without `/AP`, a chain that loops goes on to the own appearance, which ends there.
        //
        Err(error) => {
            let raw = value.key(b"Open");
            if error.kind != ifpdf_cos::ErrorKind::Malformed
                || value.key(b"AP").is_some()
                || !raw.is_some_and(|raw| Resolve::loops(reader, &raw).unwrap_or(false))
            {
                return Err(error);
            }
            true
        }
    };
    *opened = Some(known);
    Ok(known)
}

/// The key is there and is not `null`.
fn present(reader: &mut Reader<'_>, value: &Value, key: &[u8]) -> Result<bool, Error> {
    Ok(match reader.key(value, key)? {
        Got::Found(found) => !matches!(found.object(), Some(Object::Null)),
        _ => false,
    })
}

/// The object number.
fn real(object: Option<&Object>) -> Option<f64> {
    match object {
        Some(Object::Int(value)) => Some(*value as f64),
        Some(Object::Real(value)) => Some(value.value()),
        _ => None,
    }
}

/// Whether the value of `key` is a reference chain that loops.
fn loops(reader: &mut Reader<'_>, value: &Value, key: &[u8]) -> Result<bool, Error> {
    match value.key(key) {
        Some(raw) => Resolve::loops(reader, &raw),
        None => Ok(false),
    }
}

/// `/CA` or `/ca` is not 1. A value that is not a number is also 'not 1'. So is a reference chain
/// that loops: the run reads the key as absent, with its note.
///
fn opacity(reader: &mut Reader<'_>, value: &Value) -> Result<bool, Error> {
    for key in [b"CA".as_slice(), b"ca"] {
        if loops(reader, value, key)? {
            return Ok(true);
        }
        if let Got::Found(found) = reader.key(value, key)?
            && real(found.object()) != Some(1.0)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `/BM` is not `Normal` and not `Compatible`: another value than a name too, and a reference chain
/// that loops, as in [`opacity`]. A `/BM` that cannot be read is the error of the read in PDF 2.0
/// (`v2`); an older file keeps its annotations, drawn as without the key.
fn blend(reader: &mut Reader<'_>, value: &Value, v2: bool) -> Result<bool, Error> {
    if loops(reader, value, b"BM")? {
        return Ok(true);
    }
    Ok(match reader.key(value, b"BM") {
        // A null value is an absent key (ISO 32000-2 7.3.7).
        Ok(Got::Found(found)) if matches!(found.object(), Some(Object::Null)) => false,
        Ok(Got::Found(found)) => !matches!(
            found.object().and_then(Object::as_name),
            Some(b"Normal" | b"Compatible")
        ),
        Ok(_) => false,
        Err(error) if !v2 && error.kind == ifpdf_cos::ErrorKind::Malformed => false,
        Err(error) => return Err(error),
    })
}

/// A printable `Link` in gs.
#[derive(Default)]
struct Link {
    /// `/C []` without an appearance stream or a gs error by `/C`: neither a border nor an
    /// appearance.
    empty: bool,
    repair: Option<&'static str>,
    /// The gs border over an appearance of a shape the reading does not answer.
    synth: bool,
    /// A `/Border` gs reads with a message.
    mark: Option<LinkApBorder>,
    /// [`LINK_AP`] is given.
    noted: bool,
    /// gs runs no appearance stream: D1 (c), `/C` null, or `/C []`.
    no_stream: bool,
    /// `/C []` with an appearance stream ([`Annotation::link_c_empty`]).
    transparent: bool,
}

//
//
enum ApBorder {
    /// (a): absent, or 3 or more items, the first three numbers, the third above 0, a fourth, if
    /// any, a usable dash array, a number or a name; items past the fourth are not read.
    Border,
    /// (b): a third item that is 0, or a number below 0 after two number items.
    NoBorder,
    /// (c): null, or a reference to a missing object (ISO 32000-2 §7.3.9, §7.3.10).
    Null,
    /// (d): an array of 0, 1 or 2 items.
    Short,
    /// (e): a number or a dictionary, a third item that is a name or a string after two number
    /// items, a fourth that is a dash array with a negative item or only zeros.
    Stop,
    /// (f): any other shape (not measured).
    Other,
}

/// The objects of the annotation reading, for the border readers of `annots/border.rs`.
impl Resolve for Reader<'_> {
    fn resolve(&mut self, value: Value) -> Result<Option<Value>, Error> {
        let Some(Object::Ref(id)) = value.object() else {
            return Ok(Some(value));
        };
        let id = *id;
        Ok(
            match self.reference(id, Some(value.holder()), "/Border item")? {
                Got::Found(found) => Some(found),
                Got::Absent | Got::Missing(_) => None,
            },
        )
    }

    fn loops(&mut self, value: &Value) -> Result<bool, Error> {
        Ok(match value.object() {
            Some(Object::Ref(id)) => matches!(self.reach(*id, false)?, Reach::Loop(_)),
            _ => false,
        })
    }
}

/// The [`ApBorder`] row of the `/Border` of `value`.
fn ap_border(reader: &mut Reader<'_>, value: &Value) -> Result<ApBorder, Error> {
    let border = match reader.key(value, b"Border")? {
        Got::Absent => return Ok(ApBorder::Border),
        Got::Missing(_) => return Ok(ApBorder::Null),
        Got::Found(border) => border,
    };
    if border.stream().is_some() {
        return Ok(ApBorder::Other);
    }
    let count = match border.object() {
        Some(Object::Null) => return Ok(ApBorder::Null),
        Some(Object::Int(_) | Object::Real(_) | Object::Dict(_)) => return Ok(ApBorder::Stop),
        Some(Object::Array(items)) => items.len(),
        _ => return Ok(ApBorder::Other),
    };
    if count < 3 {
        return Ok(ApBorder::Short);
    }
    let third = match border.item(2) {
        Some(item) => Resolve::resolve(reader, item)?,
        None => None,
    };
    let third = third.as_ref().and_then(Value::object);
    // A width of exactly 0 draws no border whatever the corners, as before D1.
    if real(third) == Some(0.0) {
        return Ok(ApBorder::NoBorder);
    }
    // The corners before the rest of the third item: a non-number corner is row (f), not
    // measured, whatever the width.
    for index in 0..2 {
        let corner = match border.item(index) {
            Some(item) => number_of(reader, item)?,
            None => None,
        };
        if corner.is_none() {
            return Ok(ApBorder::Other);
        }
    }
    let width = match third {
        Some(Object::Name(_) | Object::Str(_)) => return Ok(ApBorder::Stop),
        Some(object) => match real(Some(object)) {
            Some(width) => width,
            None => return Ok(ApBorder::Other),
        },
        None => return Ok(ApBorder::Other),
    };
    if width <= 0.0 {
        return Ok(ApBorder::NoBorder);
    }
    Ok(match border.item(3) {
        None => ApBorder::Border,
        Some(dash) => match dash_of(reader, dash)? {
            Dash::Usable(_) | Dash::Scalar => ApBorder::Border,
            Dash::Bad => ApBorder::Stop,
            Dash::Other => ApBorder::Other,
        },
    })
}

//
//
//
//
//
//
//
//
fn link(
    reader: &mut Reader<'_>,
    value: &Value,
    view: View,
    no_appearance: bool,
) -> Result<Link, Error> {
    let file = reader.file();
    let place = Some(value.holder());
    let mut link = Link::default();
    // Without `/AP` (absent, null or undefined: `no_appearance`) the builder answers a `/C`
    // of 2 or ≥ 5 numbers.
    let own = view == View::Own && no_appearance;
    if let Got::Found(color) = reader.key(value, b"C")?
        && let Some(Object::Array(items)) = color.object()
    {
        match items.len() {
            0 => {
                link.transparent = view == View::Stream;
                link.no_stream = link.transparent;
                link.empty = !link.transparent;
                return Ok(link);
            }
            2 | 5.. if !own => {
                link.repair = Some(LINK_C_COUNT);
                link.empty = true;
                return Ok(link);
            }
            _ => {}
        }
    }
    if view != View::Stream {
        return Ok(link);
    }
    if let Got::Found(style) = reader.key(value, b"BS")?
        && style.stream().is_none()
        && style.dict().is_some()
    {
        let width = match reader.key(&style, b"W")? {
            Got::Found(found) => real(found.object()),
            _ => Some(1.0),
        };
        if width != Some(0.0) {
            link.noted = true;
            reader.warn(warning(
                file,
                "pdf.by_standard",
                // Once per page per mode (R10): without an object number.
                None,
                LINK_AP,
            ));
        }
        return Ok(link);
    }
    // `/BS` absent or null (a reference to a missing object is null, ISO 32000-2 §7.3.10),
    // `/C` absent or of 1, 3 or 4 numbers.
    let style_null = match reader.key(value, b"BS")? {
        Got::Absent | Got::Missing(_) => true,
        Got::Found(style) => {
            style.stream().is_none() && matches!(style.object(), Some(Object::Null))
        }
    };
    let color_read = match reader.key(value, b"C")? {
        Got::Absent => true,
        Got::Missing(_) => false,
        Got::Found(color) => {
            matches!(numbers_of(reader, &color)?, Some(numbers) if matches!(numbers.len(), 1 | 3 | 4))
        }
    };
    if style_null && color_read {
        match ap_border(reader, value)? {
            ApBorder::Border => {
                link.noted = true;
                reader.warn(warning(
                    file,
                    "pdf.by_standard",
                    // Once per page per mode (R10): without an object number.
                    None,
                    LINK_AP,
                ));
            }
            ApBorder::NoBorder => {}
            ApBorder::Null => {
                reader.warn(warning(file, "pdf.by_standard", place, LINK_AP_BORDER_NULL));
                link.no_stream = true;
            }
            ApBorder::Short => link.mark = Some(LinkApBorder::Short),
            ApBorder::Stop => link.mark = Some(LinkApBorder::Stop),
            ApBorder::Other => link.synth = true,
        }
        return Ok(link);
    }
    // `/C` null with a `/Border` of D1 (a) is absent by §7.3.9, the appearance only, one note; gs
    // draws nothing and runs no appearance stream. With another `/Border` (not measured) as
    // before.
    let color_null = matches!(
        reader.key(value, b"C")?,
        Got::Found(color) if color.stream().is_none() && matches!(color.object(), Some(Object::Null))
    );
    if style_null && color_null && matches!(ap_border(reader, value)?, ApBorder::Border) {
        reader.warn(warning(file, "pdf.by_standard", place, LINK_AP_C_NULL));
        link.no_stream = true;
        return Ok(link);
    }
    let width = match reader.key(value, b"Border")? {
        Got::Found(border) => match border.object() {
            Some(Object::Array(items)) if items.len() < 3 => {
                link.repair =
                    Some("/Border of a Link has fewer than three numbers: the border is not drawn");
                return Ok(link);
            }
            Some(Object::Array(items)) => match items.get(2) {
                Some(Object::Ref(_)) => match reader.item(&border, 2)? {
                    Got::Found(found) => real(found.object()),
                    _ => None,
                },
                item => real(item),
            },
            _ => None,
        },
        _ => Some(1.0),
    };
    link.synth = width != Some(0.0);
    Ok(link)
}

/// `/F`: the low 32 bits in two's complement. Bits outside Table 165, a negative value and one
/// outside `u32` — `pdf.annots` (§12.5.3); where Ghostscript writes `integer overflowed`, also
/// `pdf.gs_limit`.
fn flags(reader: &mut Reader<'_>, raw: i64, place: Option<ObjId>) -> u32 {
    let file = reader.file();
    let flags = raw as u32;
    if !(0..=i64::from(u32::MAX)).contains(&raw) || flags & !KNOWN != 0 {
        reader.warn(warning(
            file,
            "pdf.annots",
            place,
            "annotation /F: negative, outside 32 bits or with bits outside Table 165 (§12.5.3: other bits are 0); the low 32 bits are read",
        ));
    }
    // Ghostscript reads the low 32 bits silently from −2^31 − 1 to 2^32 + 3.
    if !(-(1_i64 << 31) - 1..=(1_i64 << 32) + 3).contains(&raw) {
        reader.warn(warning(
            file,
            "pdf.gs_limit",
            place,
            "annotation /F far outside 32 bits: the low 32 bits are read",
        ));
    }
    flags
}

/// Whether a widget has `/FT` and `/T` — in itself or in its ancestors by `/Parent`. The depth is
/// at most `limits.depth`; a cycle, a `/Parent` that is not a dictionary or a reference to a
/// missing one — a refusal.
fn field(
    reader: &mut Reader<'_>,
    memo: &mut Memo,
    value: &Value,
    depth: usize,
) -> Result<bool, Error> {
    let file = reader.file();
    let place = Some(value.holder());
    let present = |value: &Value, key: &[u8]| {
        value
            .dict()
            .and_then(|dict| dict.get(key))
            .is_some_and(|object| !matches!(object, Object::Null))
    };
    let (own_ft, own_t) = (present(value, b"FT"), present(value, b"T"));
    if own_ft && own_t {
        return Ok(true);
    }
    // The chain from an indirect parent was already passed in this call — its result.
    let parent = value
        .dict()
        .and_then(|dict| dict.get(b"Parent"))
        .and_then(Object::as_ref_id);
    let key = parent.map(|parent| (parent, own_ft, own_t));
    if let Some(known) = key.and_then(|key| memo.fields.get(&key)) {
        return known
            .clone()
            .map_err(|message| malformed(file, place, message));
    }
    let chain = chain(reader, value, (own_ft, own_t), depth)?;
    if let Some(key) = key {
        memo.fields.insert(key, chain.clone());
    }
    chain.map_err(|message| malformed(file, place, message))
}

/// The `/Parent` chain from the widget `value` with its `/FT` and `/T`; `Err` — the refusal text.
fn chain(
    reader: &mut Reader<'_>,
    value: &Value,
    (mut ft, mut t): (bool, bool),
    depth: usize,
) -> Result<Result<bool, String>, Error> {
    let present = |value: &Value, key: &[u8]| {
        value
            .dict()
            .and_then(|dict| dict.get(key))
            .is_some_and(|object| !matches!(object, Object::Null))
    };
    let mut current = value.clone();
    let mut visited = BTreeSet::new();
    if let Some(id) = value.id() {
        visited.insert(id);
    }
    let mut level = 0;
    while !(ft && t) {
        // Null and a reference to a missing object end the chain as the absent key (§7.3.7,
        // §7.3.10).
        let got = reader.key(&current, b"Parent")?;
        // Under the stop variant a `/Parent` referring to an undefined or null object ends the
        // chain with [`STOP`] (`widget_parent_m`; the absent key does not, `widget_parent_a`); a
        // direct `null` ends it as the absent key (gs exits 0).
        //
        let direct_null = matches!(
            current.dict().and_then(|dict| dict.get(b"Parent")),
            Some(Object::Null)
        );
        if !direct_null && reader.stop_got(&got, true) {
            return Ok(Err(format!("{WIDGET_NO_FIELD}{STOP}")));
        }
        let place = Some(current.holder());
        let parent = match reader.absent(got, place, "widget /Parent") {
            Got::Absent | Got::Missing(_) => break,
            Got::Found(parent) => parent,
        };
        if parent.stream().is_some() || parent.dict().is_none() {
            return Ok(Err(format!(
                "widget /Parent is not a dictionary: {}",
                kind_of(parent.object())
            )));
        }
        if let Some(id) = parent.id()
            && !visited.insert(id)
        {
            return Ok(Err(String::from("cycle in the widget /Parent chain")));
        }
        level += 1;
        if level > depth {
            return Ok(Err(String::from("widget /Parent chain is too long")));
        }
        ft |= present(&parent, b"FT");
        t |= present(&parent, b"T");
        current = parent;
    }
    Ok(Ok(ft && t))
}

/// The appearance (§12.5.5): `/AP /N` — a stream or a state dictionary by `/AS`. No `/N` — `/R`,
/// then `/D` with the gs repair (none of them — an own appearance with the same); no `/AP` — an
/// own appearance; a state dictionary without `/AS` — an own appearance with the gs repair; `/AS`
/// not in the dictionary — empty. `null` and a reference to a missing object are the absent key
/// (§7.3.7, §7.3.10). Other types — a refusal. Under the stop variant a null or undefined `/AP
/// /N` gives [`NO_N`] with [`STOP`], and so does `/AS` for a state dictionary, but a null one in
/// the kept form (`kept`); the absent keys keep [`NO_N`] and [`NO_AS`].
///
fn appearance(
    reader: &mut Reader<'_>,
    memo: &mut Memo,
    value: &Value,
    kept: bool,
) -> Result<Chosen, Error> {
    let file = reader.file();
    let place = Some(value.holder());
    let refuse = |what: &str, got: &Got| {
        let detail = match got {
            Got::Missing(target) => {
                format!("refers to a missing object {}", number(*target))
            }
            Got::Found(found) => format!("has the wrong type: {}", kind_of(found.object())),
            Got::Absent => String::from("is missing"),
        };
        malformed(file, place, format!("{what} of the annotation {detail}"))
    };
    // A shared indirect `/AP` — once per call.
    let shared = value
        .dict()
        .and_then(|dict| dict.get(b"AP"))
        .and_then(Object::as_ref_id);
    let known = shared.and_then(|id| memo.normals.get(&id)).cloned();
    // Under the gs reading an `/AP` or its `/N` that refers to a compressed object that is a
    // single reference, or to a chain that loops: the annotation is not drawn, as gs draws it;
    // the stop variant refuses.
    let unusable = |reader: &mut Reader<'_>, memo: &mut Memo, unusable: Unusable, what: &str| {
        let text = unusable.text(what);
        if reader.gs_stop {
            return Err(malformed(file, place, format!("{text}{STOP}")));
        }
        let note = warning(
            file,
            GS_REPAIR,
            place,
            format!("{text}: the annotation is not drawn"),
        );
        memo.skipped.push(Omitted::read(
            Painted::Annotation,
            "annotation_appearance",
            None,
            &note,
            value.id(),
        ));
        reader.warn(note);
        Ok(Chosen {
            stream: None,
            view: View::Empty,
            repair: None,
            missing_state: false,
            absent: false,
        })
    };
    if known.is_none()
        && reader.gs_reading
        && let Some(id) = shared
        && let Err(gone) = reader.usable(id, true)?
    {
        return unusable(reader, memo, gone, "/AP of the annotation");
    }
    let normal = match known {
        Some(normal) => normal,
        None => {
            let got = reader.key(value, b"AP")?;
            // Under the stop variant null and undefined refuse (`annot_ap_m`, `_n`); an absent
            // `/AP` does not (`annot_ap_a`).
            if reader.stop_got(&got, true) {
                return Err(reader.stop_error(&got, place, "/AP of the annotation"));
            }
            let normal = match reader.absent(got, place, "/AP of the annotation") {
                Got::Absent => Normal::Absent,
                Got::Found(ap) if ap.stream().is_none() && ap.dict().is_some() => {
                    let mut normal = Normal::Empty(NO_N);
                    let mut fallback = None;
                    for (key, what) in [(b"N", "/AP /N"), (b"R", "/AP /R"), (b"D", "/AP /D")] {
                        // An appearance by reference — once per call.
                        let target = ap
                            .dict()
                            .and_then(|dict| dict.get(key))
                            .and_then(Object::as_ref_id);
                        if key == b"N"
                            && reader.gs_reading
                            && let Some(id) = target
                            && !memo.views.contains_key(&id)
                            && let Err(gone) = reader.usable(id, true)?
                        {
                            return unusable(reader, memo, gone, "/AP /N of the annotation");
                        }
                        let got = match target.and_then(|id| memo.views.get(&id)) {
                            Some(found) => Got::Found(found.clone()),
                            None => {
                                let got = reader.key(&ap, key)?;
                                if let (Some(id), Got::Found(found)) = (target, &got) {
                                    memo.views.insert(id, found.clone());
                                }
                                got
                            }
                        };
                        if key == b"N" {
                            let text = if reader.stop_got(&got, true) {
                                NO_N_STOP
                            } else {
                                NO_N
                            };
                            normal = Normal::Empty(text);
                            fallback = Some(text);
                        }
                        let named = format!("{what} of the annotation");
                        normal = match reader.absent(got, Some(ap.holder()), &named) {
                            Got::Absent => continue,
                            Got::Found(found) if found.stream().is_some() => {
                                Normal::Stream(found, fallback.filter(|_| key != b"N"))
                            }
                            Got::Found(found) if found.dict().is_some() => {
                                Normal::States(found, fallback.filter(|_| key != b"N"))
                            }
                            other => return Err(refuse(what, &other)),
                        };
                        break;
                    }
                    normal
                }
                other => return Err(refuse("/AP", &other)),
            };
            if let Some(id) = shared {
                memo.normals.insert(id, normal.clone());
            }
            normal
        }
    };
    let own = |repair| Chosen {
        stream: None,
        view: View::Own,
        repair,
        missing_state: false,
        absent: false,
    };
    let (normal, fallback) = match normal {
        Normal::Absent => {
            return Ok(Chosen {
                absent: true,
                ..own(None)
            });
        }
        Normal::Empty(text) => return Ok(own(Some(text))),
        Normal::Stream(stream, fallback) => {
            return Ok(Chosen {
                stream: Some(stream),
                view: View::Stream,
                repair: fallback,
                missing_state: false,
                absent: false,
            });
        }
        Normal::States(normal, fallback) => (normal, fallback),
    };
    // A state in a shared `/N` dictionary — once per call: an `/AS` by reference is recognized by
    // number before reading.
    let states = memo
        .states
        .entry((normal.holder(), normal.path().to_vec()))
        .or_default();
    let shared = value
        .dict()
        .and_then(|dict| dict.get(b"AS"))
        .and_then(Object::as_ref_id);
    let chosen = |found: Option<Value>| Chosen {
        view: if found.is_some() {
            View::Stream
        } else {
            View::Empty
        },
        missing_state: found.is_none(),
        stream: found,
        repair: fallback,
        absent: false,
    };
    if let Some(found) = shared.and_then(|id| states.by_ref.get(&id)) {
        return Ok(chosen(found.clone()));
    }
    let got = reader.key(value, b"AS")?;
    let stop = reader.stop_got(&got, true) && !(kept && matches!(got, Got::Found(_)));
    let holder = match reader.absent(got, place, "/AS of the annotation") {
        Got::Absent if stop => return Ok(own(Some(NO_AS_STOP))),
        Got::Absent => return Ok(own(fallback.or(Some(NO_AS)))),
        Got::Found(state) => state,
        other => return Err(refuse("/AS", &other)),
    };
    // The `/AS` name — without a copy: by reference it may be shared and huge.
    let Some(state) = holder.object().and_then(Object::as_name) else {
        return Err(refuse("/AS", &Got::Found(holder.clone())));
    };
    let found = match states.by_name.get(state) {
        Some(found) => found.clone(),
        None => {
            let got = reader.key(&normal, state)?;
            let what = "/AP /N state of the annotation";
            let found = match reader.absent(got, Some(normal.holder()), what) {
                Got::Absent => None,
                Got::Found(stream) if stream.stream().is_some() => Some(stream),
                other => return Err(refuse("/AP /N state", &other)),
            };
            states.by_name.insert(state.to_vec(), found.clone());
            found
        }
    };
    if let Some(id) = shared {
        states.by_ref.insert(id, found.clone());
    }
    Ok(chosen(found))
}

/// Appearance-place helpers: an annotation value past a reference chain, the presence of a key, and
/// the box of a rectangle after a matrix (ISO 32000-2 §12.5.5). The engine places appearances and
/// transferred forms with them; a product that places its own uses the same rules
/// (`ifpdf_model::geometry`).
pub mod geometry {
    use ifpdf_cos::{Body, Error, ObjId, Object};

    use crate::document::{Chain, Document};
    use crate::page::Rect;
    use crate::read::Held;
    use crate::transfer::malformed;

    /// A value, past references (not a stream).
    ///
    /// A missing value or `null` gives `Ok(None)`, a direct value its clone. A reference is
    /// followed to its chain's end (ISO 32000-2 §7.3.10; [`Document::follow`]), and a `null` or
    /// undefined end gives `Ok(None)`.
    ///
    /// # Errors
    ///
    /// - A chain that loops: `Malformed` with object the reference, offset `None`, and the text
    ///   `a value refers to a reference chain that loops at object N G` (`N G` is the
    ///   [`Display`](std::fmt::Display) of [`ObjId`], here of the object where the chain loops).
    /// - A stream at the end: `Malformed` with object the reference, offset `None`, and the text
    ///   `a non-stream was expected`.
    /// - Read errors pass through.
    pub fn resolve(source: &Document, object: Option<&Object>) -> Result<Option<Object>, Error> {
        Ok(past(source, object)?.map(|value| {
            #[cfg(test)]
            crate::steps::copied(match value.object() {
                Object::Array(items) => items.len(),
                _ => 1,
            });
            value.object().clone()
        }))
    }

    /// [`resolve`] without a copy: the value where it lies.
    pub(crate) fn past<'v>(
        source: &Document,
        object: Option<&'v Object>,
    ) -> Result<Option<Held<'v>>, Error> {
        match object {
            None | Some(Object::Null) => Ok(None),
            // Past a reference chain; one that loops refuses (D4).
            Some(Object::Ref(id)) => {
                let Some(parsed) = source.get(chain_end(source, *id)?)? else {
                    return Ok(None);
                };
                match &parsed.body {
                    Body::Object(Object::Null) => Ok(None),
                    Body::Object(_) => Ok(Some(Held::Read(parsed))),
                    Body::Stream(_) => Err(malformed(Some(*id), "a non-stream was expected")),
                }
            }
            Some(other) => Ok(Some(Held::Here(other))),
        }
    }

    /// The object at the end of the reference chain of `id`; a loop refuses (D4).
    fn chain_end(source: &Document, id: ObjId) -> Result<ObjId, Error> {
        match source.follow(id)? {
            Chain::End(end) => Ok(end),
            Chain::Loop(at) => Err(malformed(
                Some(id),
                format!(
                    "a value refers to a reference chain that loops at object {} {}",
                    at.num, at.r#gen
                ),
            )),
        }
    }

    /// The key is present: its value is neither missing nor `null` (ISO 32000-2 §7.3.7). A
    /// reference counts as missing when its object is undefined or `null` (§7.3.10).
    ///
    /// The reference is read once and no chain is walked: a reference to an object whose value is
    /// a reference to `null` counts as present. A read error counts as present, so a broken object
    /// does not turn a presence check into a refusal.
    ///
    /// Unlike [`sign::present`](crate::sign::present), which walks reference chains and takes a
    /// dictionary and a key, this one takes the value itself.
    pub fn present(source: &Document, value: Option<&Object>) -> bool {
        match value {
            None | Some(Object::Null) => false,
            Some(Object::Ref(id)) => match source.get(*id) {
                Ok(parsed) => !matches!(
                    parsed.as_deref().map(|p| &p.body),
                    None | Some(Body::Object(Object::Null))
                ),
                Err(_) => true,
            },
            Some(_) => true,
        }
    }

    /// A number by reference or direct: exact and as gs reads it into a `float`.
    pub(crate) fn number(
        source: &Document,
        object: Option<&Object>,
    ) -> Result<Option<(f64, f64)>, Error> {
        let value = past(source, object)?;
        Ok(match value.as_ref().map(Held::object) {
            Some(Object::Int(value)) => Some((*value as f64, f64::from(*value as f32))),
            Some(Object::Real(real)) => Some((real.value(), f64::from(real.gs().0))),
            _ => None,
        })
    }

    /// The numbers of an array: exact and as gs reads them into a `float`.
    pub(crate) type Numbers = (Vec<f64>, Vec<f64>);

    /// An array of `n` numbers: exact and as gs reads them; otherwise `None`.
    pub(crate) fn numbers(
        source: &Document,
        object: Option<&Object>,
        n: usize,
    ) -> Result<Option<Numbers>, Error> {
        let value = past(source, object)?;
        let Some(Object::Array(items)) = value.as_ref().map(Held::object) else {
            return Ok(None);
        };
        if items.len() != n {
            return Ok(None);
        }
        let (mut exact, mut gs) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for item in items {
            let Some((value, rounded)) = number(source, Some(item))? else {
                return Ok(None);
            };
            exact.push(value);
            gs.push(rounded);
        }
        Ok(Some((exact, gs)))
    }

    pub(crate) fn rect_of(values: &[f64]) -> Option<Rect> {
        let [x1, y1, x2, y2] = <[f64; 4]>::try_from(values).ok()?;
        Some(Rect {
            left: x1.min(x2),
            bottom: y1.min(y2),
            right: x1.max(x2),
            top: y1.max(y2),
        })
    }

    pub(crate) fn apply(m: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = *m;
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// The box of a rectangle after a matrix: the smallest upright rectangle around its four
    /// corners mapped by `[a b c d e f]` as `(a·x + c·y + e, b·x + d·y + f)`. This is the
    /// "transformed appearance box" of ISO 32000-2 §12.5.5, algorithm step 1.
    pub fn framed(rect: &Rect, m: &[f64; 6]) -> Rect {
        let corners = [
            (rect.left, rect.bottom),
            (rect.right, rect.bottom),
            (rect.left, rect.top),
            (rect.right, rect.top),
        ]
        .map(|(x, y)| apply(m, x, y));
        Rect {
            left: corners.iter().map(|p| p.0).fold(f64::INFINITY, f64::min),
            bottom: corners.iter().map(|p| p.1).fold(f64::INFINITY, f64::min),
            right: corners
                .iter()
                .map(|p| p.0)
                .fold(f64::NEG_INFINITY, f64::max),
            top: corners
                .iter()
                .map(|p| p.1)
                .fold(f64::NEG_INFINITY, f64::max),
        }
    }

    pub(crate) fn flat(rect: &Rect) -> bool {
        let (w, h) = (rect.right - rect.left, rect.top - rect.bottom);
        w == 0.0 || h == 0.0 || !w.is_finite() || !h.is_finite()
    }

    /// `[1 0 0 1 0 0]`, the default `/Matrix` of a form XObject (ISO 32000-2 §8.10.2).
    pub const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use super::{AnnotationChoice, STOP, WIDGET_NO_FIELD};
    use crate::page::tests::repeats;
    use crate::{Annotation, Bytes, Document, Error, Limits, Read};

    /// The choices that read `/Annots`, in the order of the columns below.
    const CHOICES: [AnnotationChoice; 4] = [
        AnnotationChoice::Print,
        AnnotationChoice::Screen,
        AnnotationChoice::WithoutMarkup,
        AnnotationChoice::MarkupOnScreen,
    ];

    /// A page with `annots` in `/Annots`. Object 4 is an annotation, 5 a reference to itself, 6 and 7
    /// are appearances, 99 is missing.
    fn page_with(annots: &str) -> Document {
        let page =
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [{annots}] >>");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            &page,
            "<< /Type /Annot /Subtype /Text /Rect [0 0 9 9] /F 4 >>",
            "5 0 R",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /Length 0 >>\nstream\n\nendstream",
            "<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /Length 0 >>\nstream\n\nendstream",
        ]
        .map(|body| body.as_bytes().to_vec());
        let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
        Document::open(bytes, &Limits::default()).expect("the file opens")
    }

    /// The states given are the streams of the `/N` dictionary but the one in effect; a bad `/AS`
    /// puts none in effect.
    #[test]
    fn unshown_states_are_all_but_the_one_in_effect() {
        let states = "<< /On 6 0 R /Off 7 0 R /Null null /Gone 99 0 R /Dict << >> /Again 7 0 R >>";
        for (keys, numbers) in [
            (format!("/AS /On /AP << /N {states} >>"), &[7][..]),
            (format!("/AS /Off /AP << /N {states} >>"), &[6]),
            (format!("/AP << /N {states} >>"), &[6, 7]),
            (format!("/AS /Other /AP << /N {states} >>"), &[6, 7]),
            (String::from("/AS /On /AP << /N 6 0 R >>"), &[]),
            (String::from("/AP << /D << /On 6 0 R >> >>"), &[]),
        ] {
            let doc = page_with(&format!(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 {keys} >>"
            ));
            let list = chosen(&doc, AnnotationChoice::Print).expect("the list reads");
            let given = list.value[0].unshown_states(&doc, &mut |_| true);
            let given = given.expect("the states read");
            let mut found: Vec<u32> = given
                .iter()
                .map(|state| match state.appearance() {
                    super::Appearance::Stream(stream) => stream.id().expect("a number").num,
                    other => panic!("{keys}: {other:?}"),
                })
                .collect();
            found.sort_unstable();
            assert_eq!(found, numbers, "{keys}");
            for state in &given {
                assert!(state.shown() && state.repair().is_none(), "{keys}");
                assert_eq!(state.pending(), super::Pending::default(), "{keys}");
            }
        }
    }

    fn chosen(doc: &Document, choice: AnnotationChoice) -> Result<Read<Vec<Annotation>>, Error> {
        let page = doc.page(1).expect("page 1").expect("page 1 reads");
        Ok(page.annotations_chosen(choice)?.0)
    }

    /// What each choice draws, by D1 (the table), D2 (ISO 32000-2 Table 171) and D3 (Tables 172,
    /// 175).
    ///
    #[test]
    fn choices_draw() {
        let mut rows: Vec<(String, [bool; 4])> = Vec::new();
        // `/F` absent, Hidden, Print, NoView, Print and NoView: printed, on the screen.
        let flags = [
            ("", false, true),
            ("/F 2", false, false),
            ("/F 4", true, true),
            ("/F 32", false, false),
            ("/F 36", true, false),
        ];
        let markup = "Text FreeText Line Square Circle Polygon PolyLine Highlight Underline \
                      Squiggly StrikeOut Caret Stamp Ink FileAttachment Sound Redact Projection";
        for (flag, print, screen) in flags {
            for name in markup.split_whitespace() {
                let row = [print, screen, false, screen];
                rows.push((format!("/Subtype /{name} {flag}"), row));
            }
            for name in [
                "Widget /FT /Tx /T (a)",
                "Link",
                "Watermark",
                "RichMedia",
                "Own",
            ] {
                rows.push((
                    format!("/Subtype /{name} {flag}"),
                    [print, screen, print, print],
                ));
            }
        }
        for (popup, print, screen) in [
            ("/F 4", false, false),
            ("/F 4 /Open true", true, true),
            ("/Open true", false, true),
        ] {
            rows.push((
                format!("/Subtype /Popup {popup}"),
                [print, screen, false, false],
            ));
        }
        // Replies and states: gs draws them in both modes.
        for (keys, drawn) in [
            ("/Text /IRT 4 0 R", false),
            ("/Text /IRT << /Subtype /Text >>", false),
            ("/Square /IRT 4 0 R", false),
            ("/Text /IRT 4 0 R /RT /R", false),
            ("/Text /IRT 4 0 R /RT /X", false),
            ("/Text /IRT 4 0 R /RT null", false),
            ("/Text /IRT 4 0 R /RT (Group)", false),
            ("/Text /IRT 4 0 R /RT 5 0 R", false),
            ("/Text /IRT 4 0 R /RT /Group", true),
            ("/Text /RT /R", true),
            ("/Text /IRT null", true),
            ("/Text /IRT 99 0 R", true),
            ("/Text /IRT 42", true),
            ("/Text /IRT 6 0 R", true),
            ("/Text /IRT 5 0 R", true),
            ("/Text /StateModel (Review)", false),
            ("/Text /StateModel 5 0 R", false),
            ("/Text /StateModel (Review) /IRT 4 0 R /RT /Group", false),
            ("/Text /StateModel null", true),
            ("/Text /StateModel 99 0 R", true),
            ("/Square /StateModel (Review)", true),
        ] {
            rows.push((format!("/Subtype {keys} /F 4"), [true, true, false, drawn]));
        }
        // No markup annotation: `/IRT` has no meaning.
        rows.push((String::from("/Subtype /Link /IRT 4 0 R /F 4"), [true; 4]));
        let annots: Vec<String> = rows
            .iter()
            .map(|(keys, _)| format!("<< /Type /Annot /Rect [0 0 9 9] {keys} >>"))
            .collect();
        let doc = page_with(&annots.join(" "));
        for (at, choice) in CHOICES.into_iter().enumerate() {
            let list = chosen(&doc, choice).expect("the list reads").value;
            assert_eq!(list.len(), rows.len(), "{choice:?}");
            for (entry, (keys, row)) in list.iter().zip(&rows) {
                assert_eq!(entry.shown(), row[at], "{choice:?} {keys}");
                assert_eq!(entry.printed(), row[0], "{choice:?} {keys}: printed()");
            }
        }
        let none = chosen(&doc, AnnotationChoice::None).expect("nothing is read");
        assert!(none.value.is_empty() && none.warnings.is_empty());
    }

    /// A broken item refuses the page by the choices that draw it, and by the two gs modes, which
    /// keep their refusals (D4).
    #[test]
    fn broken_items_by_choice() {
        let annot = |keys: &str| format!("<< /Type /Annot {keys} >>");
        let entry = |keys: &str| annot(&format!("/Rect [0 0 9 9] {keys}"));
        // The item, whether each choice reads the page, whether the item stays in the list.
        let rows = [
            (String::from("42"), [false, false, true, true], false),
            (String::from("6 0 R"), [false, false, true, true], false),
            (String::from("null"), [false, false, true, true], false),
            (String::from("99 0 R"), [false, false, true, true], false),
            (String::from("5 0 R"), [false, false, true, true], false),
            (
                entry("/Subtype /Square /F (a)"),
                [false, false, true, false],
                true,
            ),
            (entry("/Subtype /Link /F (a)"), [false; 4], true),
            (
                annot("/Subtype /Square /F 4 /Rect (a)"),
                [false, false, true, false],
                true,
            ),
            (annot("/Subtype /Link /F 4 /Rect (a)"), [false; 4], true),
            // Hidden, and a reply: not drawn by the choice.
            (
                annot("/Subtype /Square /F 2 /Rect (a)"),
                [false, false, true, true],
                true,
            ),
            (
                annot("/Subtype /Link /F 2 /Rect (a)"),
                [false, false, true, true],
                true,
            ),
            (
                annot("/Subtype /Text /IRT 4 0 R /F 4 /Rect (a)"),
                [false, false, true, true],
                true,
            ),
            (entry("/Subtype /Widget /F 4"), [false; 4], true),
            (
                entry("/Subtype /Popup /F 4 /AP << /N 6 0 R >> /Open 5 0 R"),
                [false, false, true, true],
                true,
            ),
        ];
        let sound = entry("/Subtype /Link /F 4");
        for (item, reads, kept) in rows {
            let doc = page_with(&format!("{item} {sound}"));
            for (choice, reads) in CHOICES.into_iter().zip(reads) {
                let read = chosen(&doc, choice);
                assert_eq!(read.is_ok(), reads, "{choice:?} {item}");
                let Ok(read) = read else { continue };
                let shown: Vec<bool> = read.value.iter().map(Annotation::shown).collect();
                let expected: &[bool] = if kept { &[false, true] } else { &[true] };
                assert_eq!(shown, expected, "{choice:?} {item}");
            }
        }
    }

    /// One annotation with an unusable `/AP` named 10^4 times in `/Annots`: one record per
    /// item, all items sharing the one read's records, in a fixed time.
    #[test]
    fn annotation_repeats_stay_bounded() {
        let items = 10_000;
        let doc = repeats(items);
        let page = doc.page(1).expect("page 1").expect("page 1 reads");
        let start = Instant::now();
        let (read, set) = page.annotations_omitted().expect("the annotations read");
        assert!(start.elapsed() < Duration::from_secs(20));
        assert_eq!(read.value.len(), items);
        assert_eq!(set.total(), 0, "no record of /Annots itself");
        let first = read.value[0].omitted();
        assert!(
            read.value.iter().all(|annotation| {
                let own = annotation.omitted();
                own.len() == 1
                    && own[0].reason == "annotation_appearance"
                    && std::ptr::eq(own, first)
            }),
            "each item one record, the repeats sharing the first's"
        );
    }

    /// [`STOP`], which refusals of the stop variant end with, occurs in two literals of the
    /// non-test code of `ifpdf-model`, its definition and the `stopped!` copy, and
    /// [`WIDGET_NO_FIELD`] in one, its definition: a reworded note never ends with or holds a key.
    ///
    #[test]
    fn keys_held_by_their_definition_only() {
        assert_eq!(stopped!(""), STOP);
        let mut all = Vec::new();
        literals(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
        for (key, copies) in [(STOP, 2), (WIDGET_NO_FIELD, 1)] {
            let holders: Vec<&str> = all
                .iter()
                .map(String::as_str)
                .filter(|l| l.contains(key))
                .collect();
            assert_eq!(holders, vec![key; copies], "{key:?}");
        }
    }

    /// The string literals of the non-test code of the `.rs` files under `dir`, as their values:
    /// comments skipped, each file cut at its `#[cfg(test)]` module, files named `tests.rs` and
    /// folders named `tests` left out, a `\` line continuation joined with the next line's leading
    /// whitespace removed.
    fn literals(dir: &Path, out: &mut Vec<String>) {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        paths.sort();
        for path in paths {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "tests" {
                    literals(&path, out);
                }
            } else if name.ends_with(".rs") && name != "tests.rs" {
                let text = std::fs::read_to_string(&path).unwrap();
                let cut = text
                    .match_indices("#[cfg(test)]")
                    .map(|(i, m)| (i, text[i + m.len()..].trim_start()))
                    .find(|(_, after)| {
                        after.starts_with("mod ")
                            && after.lines().next().is_some_and(|l| l.contains('{'))
                    })
                    .map_or(text.len(), |(i, _)| i);
                scan(&text[..cut].chars().collect::<Vec<char>>(), out);
            }
        }
    }

    fn scan(c: &[char], out: &mut Vec<String>) {
        let ident = |i: usize| i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_');
        let at = |i: usize| c.get(i).copied().unwrap_or('\0');
        let mut i = 0;
        while i < c.len() {
            match c[i] {
                '/' if at(i + 1) == '/' => {
                    while i < c.len() && c[i] != '\n' {
                        i += 1;
                    }
                }
                '/' if at(i + 1) == '*' => {
                    let mut depth = 0;
                    while i < c.len() {
                        if c[i] == '/' && at(i + 1) == '*' {
                            depth += 1;
                            i += 2;
                        } else if c[i] == '*' && at(i + 1) == '/' {
                            depth -= 1;
                            i += 2;
                            if depth == 0 {
                                break;
                            }
                        } else {
                            i += 1;
                        }
                    }
                }
                // A character literal (`'"'`, `'\''`) or a lifetime.
                '\'' if at(i + 1) == '\\' => {
                    i += 3;
                    while i < c.len() && c[i] != '\'' {
                        i += 1;
                    }
                    i += 1;
                }
                '\'' if at(i + 2) == '\'' => i += 3,
                'r' if !ident(i) || (c[i - 1] == 'b' && !ident(i - 1)) => {
                    let hashes = c[i + 1..].iter().take_while(|&&h| h == '#').count();
                    if at(i + 1 + hashes) != '"' {
                        i += 1;
                        continue;
                    }
                    let start = i + 2 + hashes;
                    let mut end = start;
                    while end < c.len()
                        && !(c[end] == '"'
                            && c[end + 1..].iter().take_while(|&&h| h == '#').count() >= hashes)
                    {
                        end += 1;
                    }
                    out.push(c[start..end].iter().collect());
                    i = end + 1 + hashes;
                }
                '"' => {
                    i += 1;
                    let mut s = String::new();
                    while i < c.len() && c[i] != '"' {
                        if c[i] != '\\' {
                            s.push(c[i]);
                            i += 1;
                            continue;
                        }
                        let e = at(i + 1);
                        i += 2;
                        match e {
                            '\n' => {
                                while i < c.len() && c[i].is_whitespace() {
                                    i += 1;
                                }
                            }
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            '0' => s.push('\0'),
                            'x' => {
                                let hex: String = c[i..i + 2].iter().collect();
                                s.push(char::from(u8::from_str_radix(&hex, 16).unwrap()));
                                i += 2;
                            }
                            'u' => {
                                let close = i + c[i..].iter().position(|&d| d == '}').unwrap();
                                let hex: String = c[i + 1..close].iter().collect();
                                let code = u32::from_str_radix(&hex, 16).unwrap();
                                s.push(char::from_u32(code).unwrap());
                                i = close + 1;
                            }
                            other => s.push(other),
                        }
                    }
                    out.push(s);
                    i += 1;
                }
                _ => i += 1,
            }
        }
    }

    /// Placements of 1,000 annotations that share one appearance: what they refer to is looked at
    /// where it is, and the length of an array is asked before its numbers.
    #[test]
    fn shared_boxes_are_not_copied() {
        let long = format!("[{}]", "1 ".repeat(10_000));
        let all = crate::steps::refs(100..1_100);
        let mut counts = Vec::new();
        for (name, bbox, flags) in [
            ("/BBox", "9 0 R", "/F 4"),
            ("/BBox items", "[9 0 R 9 0 R 9 0 R 9 0 R]", "/F 4"),
            ("/BM", "[0 0 9 9]", "/F 2 /BM 9 0 R"),
        ] {
            let form = format!(
                "<< /Type /XObject /Subtype /Form /BBox {bbox} /Resources << >> /Length 0 >>\n\
                 stream\n\nendstream"
            );
            let page =
                format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Annots [{all}] >>");
            let mut bodies = vec![
                (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
                (2, String::from("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")),
                (3, page),
                (8, form),
                (9, long.clone()),
            ];
            let note = format!(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /AP << /N 8 0 R >> {flags} >>"
            );
            bodies.extend((100..1_100).map(|number| (number, note.clone())));
            let doc = crate::steps::open(&bodies);
            let list = doc
                .page(1)
                .expect("page 1")
                .expect("it reads")
                .annotations();
            let list = list.expect("the annotations").value;
            assert_eq!(list.len(), 1_000);
            let (refused, _, copied) = crate::steps::of(|| {
                let places = list.iter().map(|note| note.placement(&doc));
                places
                    .filter(|place| matches!(place, Ok(super::Place::Refuse(_))))
                    .count()
            });
            assert_eq!(refused, 1_000, "{name}");
            eprintln!("T6 {name}: copied {copied}");
            counts.push((name, copied));
        }
        assert!(
            counts.iter().all(|(_, copied)| *copied <= 20_000),
            "{counts:?}"
        );
    }
}
