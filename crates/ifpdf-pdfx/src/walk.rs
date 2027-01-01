//! The object walk with the T41 classes.
//!
//! One pass over the live numbers (the keys of the source and edit index in ascending order,
//! filtered by `live_gen`): an object is read once, from it are taken the edges (references of the
//! value), the `/AP` edges of annotations — separately, the finding candidates and a short snapshot
//! ([`Lite`]) of the keys needed to resolve references after the pass. Values are not held. Then —
//! the page tree, the closures T, R, O, P, N and the filtering of candidates by class (T41,
//! interpretation of 15930-7 §6.2).
//!
//! The places of ExtGState, halftones, actions, pages and the colourants of the file are recorded
//! in the pass ([`Spot`]); holders by place, indirect values by the snapshot and the filtering —
//! after the pass ([`Gs`]).
//!
//! The page tree, the placed annotations and the place values are read past reference chains, as
//! the document model reads them (ISO 32000-2 §7.3.10): the catalog `/Pages`, a `/Kids` key and
//! its items, a page's `/Annots` and its items, and every reference a rule follows after the pass
//! (filters, soft masks, groups, alternates, file specifications, the `/EmbeddedFiles` tree,
//! graphics state entries, §6.6 names, appearances) lead to the object at the chain's end
//! ([`Document::follow`]); a finding there has that object as its holder. A chain that ends at an
//! undefined object or cannot be walked leads to no object; a chain that loops makes its link an
//! object that cannot be read.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ifpdf_conform::Part;
pub(crate) use ifpdf_content::edit::states::live;
use ifpdf_host::Cancel;
use ifpdf_model::{Body, Chain, Dict, Document, Name, ObjId, Object};

use crate::X4p;
use crate::facts::{Beat, NAME_SHOWN, named, polled};

pub(crate) const OPI: &str = "pdfx.external.opi";
pub(crate) const REF: &str = "pdfx.external.ref";
pub(crate) const FILESPEC_EF: &str = "pdfx.external.filespec_ef";
/// No file specification at all (15930-4 §6.4, 15930-3 §6.15, 15930-6 §6.4; T25).
pub(crate) const FILESPEC_NONE: &str = "pdfx.external.filespec_none";
pub(crate) const STREAM_F: &str = "pdfx.external.stream_f";
pub(crate) const FILTER: &str = "pdfx.filter.allowed";
/// DCT and CCITT only on Image XObjects, CCITT only for 1 bit (15930-1 §6.8).
pub(crate) const IMAGE_ONLY: &str = "pdfx.filter.image_only";
pub(crate) const PS: &str = "pdfx.ps.xobject";
pub(crate) const ALTERNATES: &str = "pdfx.image.alternates_default";
pub(crate) const TRANSFER: &str = "pdfx.gs.transfer";
pub(crate) const HALFTONE: &str = "pdfx.gs.halftone";
pub(crate) const BLEND: &str = "pdfx.gs.blend_mode";
pub(crate) const INTENT: &str = "pdfx.intent";
/// `ri` and `/RI` of X-1:2001 and X-1a:2001 (15930-1 annex A, T36).
pub(crate) const INTENT_FORBIDDEN: &str = "pdfx.intent.forbidden";
pub(crate) const ACTION: &str = "pdfx.actions";
pub(crate) const PRESENTATIONS: &str = "pdfx.presentations";
/// Transparency of the old parts (T39): `/SMask` of an ExtGState other than `/None`, any
/// `/SMask` of an image.
pub(crate) const T_SMASK: &str = "pdfx.transparency.smask";
/// A transparency group of a form; of a page too on base PDF 1.3 (T39).
pub(crate) const T_GROUP: &str = "pdfx.transparency.group";
/// `/BM` of an ExtGState other than `Normal` and `Compatible` (every element of an array).
pub(crate) const T_BLEND: &str = "pdfx.transparency.blend";
/// `/CA` or `/ca` of an ExtGState other than 1.0.
pub(crate) const T_ALPHA: &str = "pdfx.transparency.alpha";

/// Action types — Table 8.44 of PDF Reference 1.6.
const ACTION_TYPES: [&[u8]; 18] = [
    b"GoTo",
    b"GoToR",
    b"GoToE",
    b"Launch",
    b"Thread",
    b"URI",
    b"Sound",
    b"Movie",
    b"Hide",
    b"Named",
    b"SubmitForm",
    b"ResetForm",
    b"ImportData",
    b"JavaScript",
    b"SetOCGState",
    b"Rendition",
    b"Trans",
    b"GoTo3DView",
];

/// Blend modes — Tables 7.2, 7.3 of PDF Reference 1.6 and `Compatible` (§7.6.3: 'still recognized
/// as a valid blend mode').
const BLEND_MODES: [&[u8]; 17] = [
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
];

/// Intents of 15930-7 §6.23.
pub(crate) const INTENTS: [&[u8]; 4] = [
    b"RelativeColorimetric",
    b"AbsoluteColorimetric",
    b"Perceptual",
    b"Saturation",
];

/// The primary colourants of the condition space (T12).
const PRIMARY: [(&[u8; 4], &[&[u8]]); 3] = [
    (b"GRAY", &[b"Gray"]),
    (b"RGB ", &[b"Red", b"Green", b"Blue"]),
    (b"CMYK", &[b"Cyan", b"Magenta", b"Yellow", b"Black"]),
];

/// The keys of a type 5 halftone that are not components (Table 6.7 of PDF Reference 1.6).
const TONE_OWN: [&[u8]; 3] = [b"Type", b"HalftoneType", b"HalftoneName"];

/// Annotation subtypes — Table 8.16 of PDF Reference 1.6.
const ANNOTS: [&[u8]; 25] = [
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
];

/// The filters of Table 3.5 of PDF Reference 1.6 without `LZWDecode` and `Crypt` (15930-7 §6.8).
/// The abbreviations of Table 4.44 — only in inline images (§4.8.6).
pub(crate) const FILTERS: [&[u8]; 8] = [
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"FlateDecode",
    b"RunLengthDecode",
    b"CCITTFaxDecode",
    b"JBIG2Decode",
    b"DCTDecode",
    b"JPXDecode",
];

//
//
//
pub(crate) fn filter_allowed(name: &[u8], old: bool) -> bool {
    FILTERS.contains(&name) && !(old && matches!(name, b"JBIG2Decode" | b"JPXDecode"))
}

/// Actions with a file specification in `/F` (T25).
const ACTIONS: [&[u8]; 6] = [
    b"GoToR",
    b"GoToE",
    b"Launch",
    b"Thread",
    b"SubmitForm",
    b"ImportData",
];

/// How many numbers the `unchecked` text names.
const FIRST: usize = 8;

/// The class of an object (T41).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Class {
    Printed,
    NonPrint,
    Other,
}

/// A P3a rule finding after filtering by class.
pub(crate) struct Found {
    pub rule: &'static str,
    pub object: ObjId,
    pub key: Option<String>,
    pub text: String,
}

/// A leaf of the page tree: its object and the node above it, by its place in [`Objects::tree`]
/// (for inherited `MediaBox` and `CropBox`).
pub(crate) struct Leaf {
    pub id: ObjId,
    pub up: Option<usize>,
}

/// An inner node of the page tree and the one above it.
pub(crate) struct Node {
    pub id: ObjId,
    pub up: Option<usize>,
}

/// A name of 15930-7 §6.6 (`BaseFont`, `FontName`, a Separation colorant, a DeviceN
/// component, a `/Colorants` key): the object whose body spells it, the key path, the name
/// after `#xx`.
pub(crate) struct HeldName {
    pub object: ObjId,
    pub key: Option<String>,
    pub name: Vec<u8>,
}

/// A halftone the rule `pdfx.gs.halftone` reports, for the step of the conversion.
#[derive(Clone)]
pub(crate) struct Screen {
    pub object: ObjId,
    /// The key path of a direct halftone from `object`; empty for the object itself.
    pub key: String,
    /// `/HalftoneName` is there.
    pub name: bool,
    /// `/TransferFunction` is there and some place forbids it.
    pub transfer: Option<Forbidden>,
}

/// The places of a forbidden `/TransferFunction`.
#[derive(Clone)]
pub(crate) struct Forbidden {
    /// Another place needs the key, or it is not known whether it does (no condition space).
    pub needed: bool,
    /// The halftone is the `/HT` of a graphics state.
    pub top: bool,
    /// The type 5 halftones (object, key path) whose primary ink leads here.
    pub inks: Vec<(ObjId, String, Name)>,
}

/// The walk result: findings by rule and the `unchecked` causes.
#[derive(Default)]
pub(crate) struct Objects {
    pub found: Vec<Found>,
    /// The halftones behind the findings of `pdfx.gs.halftone`, by object and key path.
    pub screens: Vec<Screen>,
    /// Further halftones are not in `screens`: their key paths passed [`HELD_BYTES`].
    pub screens_over: bool,
    /// Leaves of the tree from `/Root /Pages` by `/Kids`, in tree order.
    pub pages: Vec<Leaf>,
    /// The nodes above the leaves.
    pub tree: Vec<Node>,
    /// Broken and unread objects: the `unchecked` text for all seven rules.
    pub unread: Option<String>,
    /// `/Filter` is not a name even after resolving references: the `unchecked` text of the filter
    /// rule.
    pub not_name: Option<String>,
    /// The `/TransferFunction` of a halftone without a condition space (T43): the `unchecked` text.
    pub halftone_unknown: Option<String>,
    /// Font and colorant names of 15930-7 §6.6 with a byte outside 33–126, in printing
    /// objects.
    pub names: Vec<HeldName>,
    /// Names past [`HELD_BYTES`]: text of `unchecked` for both name rules.
    pub names_over: Option<String>,
    /// Objects that are §6.6 holders as a whole: an indirect name, array of names or `/Colorants`
    /// dictionary.
    pub held_whole: BTreeSet<ObjId>,
    /// Image XObjects whose `/Filter` names `JPXDecode`, printing (§6.27).
    pub jpx: Vec<ObjId>,
    classes: Vec<Class>,
    nums: Vec<u32>,
}

impl Objects {
    /// The class of a number; a number not among the live ones — other.
    #[allow(dead_code)] // P4
    pub(crate) fn class(&self, num: u32) -> Class {
        self.nums
            .binary_search(&num)
            .ok()
            .and_then(|index| self.classes.get(index).copied())
            .unwrap_or(Class::Other)
    }
}

/// A value snapshot: references, names, booleans, integers, `null`, a label string and dictionaries
/// with only the keys that are resolved after the pass. Numbers and `null` in arrays drop out (the
/// index stays), the array length is for 'not a name'.
#[derive(Clone, Debug)]
enum Lite {
    Ref(u32),
    Name(Name),
    Bool(bool),
    Int(i64),
    /// A real (`/CA`, `/ca`, T39); elsewhere it counts as a value without a snapshot.
    Real(f64),
    Null,
    Str,
    Other,
    Array {
        len: usize,
        items: Vec<(usize, Lite)>,
    },
    Dict {
        stream: bool,
        entries: Vec<(Name, Lite)>,
    },
    /// All references of a value, deep (`/Resources`, `/Contents`, `/Group`).
    Refs(Vec<u32>),
}

/// The dictionary keys the snapshot holds. An object dictionary, the value of `/ExtGState` and a
/// halftone also hold all keys with a reference or a dictionary: the ExtGState names, the `/AA`
/// triggers and the component colourants cannot be listed.
const KEPT: [&[u8]; 31] = [
    b"F",
    b"EF",
    b"1.3",
    b"2.0",
    b"URLs",
    b"Names",
    b"Kids",
    b"EmbeddedFiles",
    b"DefaultForPrinting",
    b"Annots",
    b"Pages",
    b"Resources",
    b"Contents",
    b"Group",
    // P3b
    b"ExtGState",
    b"S",
    b"Next",
    b"JavaScript",
    b"PresSteps",
    b"TR",
    b"TR2",
    b"HTP",
    b"BM",
    b"RI",
    b"HT",
    b"HalftoneType",
    b"HalftoneName",
    b"TransferFunction",
    // P6, T39: transparency of an ExtGState.
    b"SMask",
    b"CA",
    b"ca",
];

/// The elements the snapshots may still copy.
struct Room {
    left: u64,
    over: bool,
}

impl Room {
    fn new(left: u64) -> Room {
        Room { left, over: false }
    }

    /// Takes `count` elements before they are copied.
    fn take(&mut self, count: usize) -> bool {
        match self.left.checked_sub(count as u64) {
            Some(left) => self.left = left,
            None => {
                *self = Room {
                    left: 0,
                    over: true,
                }
            }
        }
        !self.over
    }
}

impl Default for Room {
    fn default() -> Room {
        Room::new(u64::MAX)
    }
}

fn refs(object: &Object, out: &mut Vec<u32>, room: &mut Room) {
    match object {
        Object::Ref(id) if room.take(1) => out.push(id.num),
        Object::Array(items) => items.iter().for_each(|item| refs(item, out, room)),
        Object::Dict(dict) => dict.iter().for_each(|(_, value)| refs(value, out, room)),
        _ => {}
    }
}

/// A halftone: a dictionary or stream with `/HalftoneType` or `/Type /Halftone`.
///
fn halftone(dict: &Dict) -> bool {
    dict.get(b"HalftoneType").is_some() || name(dict, b"Type") == Some(b"Halftone")
}

/// A dictionary snapshot: the [`KEPT`] keys; `wide` (an object dictionary, the value of
/// `/ExtGState`) and a halftone — also all keys with a reference or a dictionary.
fn lite_dict(dict: &Dict, stream: bool, wide: bool, room: &mut Room) -> Lite {
    let wide = wide || halftone(dict);
    let mut entries = Vec::new();
    for (name, value) in dict.iter() {
        let key = name.as_bytes();
        let deep = [b"Resources".as_slice(), b"Contents", b"Group"].contains(&key);
        let kept = deep
            || KEPT.contains(&key)
            || (wide && matches!(value, Object::Ref(_) | Object::Dict(_)));
        if !kept {
            continue;
        }
        if !room.take(1) {
            break;
        }
        let value = if deep {
            let mut found = Vec::new();
            refs(value, &mut found, room);
            Lite::Refs(found)
        } else if key == b"ExtGState" {
            lite_map(value, room)
        } else {
            lite(value, room)
        };
        entries.push((name.clone(), value));
    }
    Lite::Dict { stream, entries }
}

/// A snapshot of a list dictionary (`/ExtGState` of resources, `/AA`): all keys with a reference or
/// a dictionary.
fn lite_map(value: &Object, room: &mut Room) -> Lite {
    match value {
        Object::Dict(dict) => lite_dict(dict, false, true, room),
        other => lite(other, room),
    }
}

fn lite(object: &Object, room: &mut Room) -> Lite {
    match object {
        Object::Ref(id) => Lite::Ref(id.num),
        Object::Name(name) => Lite::Name(name.clone()),
        Object::Bool(value) => Lite::Bool(*value),
        Object::Int(value) => Lite::Int(*value),
        Object::Real(real) => Lite::Real(real.value()),
        Object::Null => Lite::Null,
        Object::Str(_) => Lite::Str,
        Object::Array(items) if !room.take(items.len()) => Lite::Array {
            len: items.len(),
            items: Vec::new(),
        },
        Object::Array(items) => Lite::Array {
            len: items.len(),
            items: items
                .iter()
                .enumerate()
                .map(|(index, item)| (index, lite(item, room)))
                .filter(|(_, item)| {
                    !matches!(
                        item,
                        Lite::Other | Lite::Int(_) | Lite::Real(_) | Lite::Null
                    )
                })
                .collect(),
        },
        Object::Dict(dict) => lite_dict(dict, false, false, room),
    }
}

impl Lite {
    fn get(&self, key: &[u8]) -> Option<&Lite> {
        match self {
            Lite::Dict { entries, .. } => entries
                .iter()
                .find(|(name, _)| name.as_bytes() == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    fn dict(&self) -> bool {
        matches!(self, Lite::Dict { stream: false, .. })
    }

    fn refs(&self) -> &[u32] {
        match self {
            Lite::Refs(found) => found,
            _ => &[],
        }
    }
}

fn name<'d>(dict: &'d Dict, key: &[u8]) -> Option<&'d [u8]> {
    dict.get(key).and_then(Object::as_name)
}

/// A key asked of the dictionary at a place: holder, path, key.
type Entry = (usize, Path, &'static [u8]);

/// A path step from a holder: a dictionary key or an array index. A key compares by its bytes,
/// from the file and from the code alike.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
enum Seg {
    Key(Name),
    Index(usize),
}

impl Seg {
    /// The length of the step in a text: a byte that is no UTF-8 becomes U+FFFD, three bytes.
    fn bytes(&self) -> usize {
        match self {
            Seg::Key(key) => {
                crate::tally::add("measured", key.as_bytes().len());
                key.as_bytes()
                    .utf8_chunks()
                    .map(|part| part.valid().len() + if part.invalid().is_empty() { 0 } else { 3 })
                    .sum()
            }
            Seg::Index(index) => index.checked_ilog10().unwrap_or(0) as usize + 1,
        }
    }
}

/// The path of a place in its holder, by its number in [`Paths`].
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct Path(usize);

/// The path of the object itself.
const ROOT: Path = Path(0);

/// The paths of the places, each a step below another one: a key above many places is held once.
#[derive(Default)]
struct Paths {
    /// The path of number `n + 1`: the one above, the step from it and the length of its text.
    list: Vec<(Path, Seg, usize)>,
    numbers: BTreeMap<(Path, Seg), Path>,
}

impl Paths {
    fn enter(&mut self, up: Path, step: Seg) -> Path {
        let step = (up, step);
        if let Some(known) = self.numbers.get(&step) {
            return *known;
        }
        crate::tally::add("steps", 1);
        let above = match up {
            ROOT => 0,
            up => self.bytes(up).saturating_add(1),
        };
        let bytes = above.saturating_add(step.1.bytes());
        self.list.push((up, step.1.clone(), bytes));
        let path = Path(self.list.len());
        self.numbers.insert(step, path);
        path
    }

    /// The path above `path`, the step from it and the length of the text; `None` for [`ROOT`].
    fn node(&self, path: Path) -> Option<&(Path, Seg, usize)> {
        self.list.get(path.0.checked_sub(1)?)
    }

    /// The length of the text of `path`, measured when the path was entered.
    fn bytes(&self, path: Path) -> usize {
        self.node(path).map_or(0, |(.., bytes)| *bytes)
    }

    /// The steps of `path` from the holder down. A step leads into an array or a dictionary of
    /// the holder's own value, a reference starts at [`ROOT`] again, so they are no more than
    /// [`ifpdf_cos::Limits::depth`].
    fn steps(&self, path: Path) -> Vec<&Seg> {
        let mut steps = Vec::new();
        let mut at = path;
        while let Some((up, step, _)) = self.node(at) {
            steps.push(step);
            at = *up;
        }
        steps.reverse();
        steps
    }

    /// The text of `path` within `room` bytes; `None`: it does not fit, and no step was read.
    fn whole(&self, path: Path, room: &mut usize) -> Option<String> {
        let bytes = self.bytes(path);
        *room = room.checked_sub(bytes)?;
        let steps = self.steps(path);
        crate::tally::add("path", bytes);
        let mut text = String::with_capacity(bytes);
        for (index, step) in steps.into_iter().enumerate() {
            if index > 0 {
                text.push('/');
            }
            match step {
                Seg::Key(key) => text.push_str(&String::from_utf8_lossy(key.as_bytes())),
                Seg::Index(index) => text.push_str(&index.to_string()),
            }
        }
        Some(text)
    }

    /// The text of `path` for a report: past `room` its first 127 bytes and `…`, and no more than
    /// one byte past them is read.
    fn text(&self, path: Path, room: &mut usize) -> String {
        if let Some(text) = self.whole(path, room) {
            return text;
        }
        let mut text = Vec::new();
        for step in self.steps(path) {
            if !text.is_empty() {
                text.push(b'/');
            }
            let left = (NAME_SHOWN + 1).saturating_sub(text.len());
            match step {
                Seg::Key(key) => text.extend(key.as_bytes().iter().take(left)),
                Seg::Index(index) => text.extend_from_slice(index.to_string().as_bytes()),
            }
            if text.len() > NAME_SHOWN {
                break;
            }
        }
        crate::tally::add("measured", text.len());
        named(&text)
    }

    /// The first step of `path` is the key `key`.
    fn starts(&self, path: Path, key: &[u8]) -> bool {
        let mut first = None;
        let mut at = path;
        while let Some((up, step, _)) = self.node(at) {
            first = Some(step);
            at = *up;
        }
        matches!(first, Some(Seg::Key(name)) if name.as_bytes() == key)
    }
}

/// The way of the walk from the holder to where it is. A level has a number once a place below it
/// is recorded, so a value without places enters nothing in [`Paths`].
#[derive(Default)]
struct Way {
    levels: Vec<(Seg, Option<Path>)>,
}

impl Way {
    fn push(&mut self, step: Seg) {
        self.levels.push((step, None));
    }

    fn pop(&mut self) {
        self.levels.pop();
    }

    fn is_empty(&self) -> bool {
        self.levels.is_empty()
    }

    fn number(&mut self, paths: &mut Paths) -> Path {
        let known = self.levels.iter().rposition(|(_, path)| path.is_some());
        let mut up = known.and_then(|at| self.levels.get(at)?.1).unwrap_or(ROOT);
        for (step, path) in self.levels.iter_mut().skip(known.map_or(0, |at| at + 1)) {
            up = paths.enter(up, step.clone());
            *path = Some(up);
        }
        up
    }
}

/// An annotation: holder, path from it, printing subtype, `/AP` edges.
struct Annot {
    holder: usize,
    path: Path,
    printing: bool,
    ap: Vec<u32>,
    ap_index: Vec<usize>,
}

/// What to resolve for a place value after the pass.
enum How {
    /// A file specification (T25).
    Spec,
    /// A dictionary with `/F`: the `/Ref` of a form, the `/Movie` of an annotation.
    WithF,
    /// The `/OPI` of an image or form: `/1.3`, `/2.0` are dictionaries with `/F`.
    Opi,
    /// `DestOutputProfileRef`: the elements of `/URLs`.
    ProfileRef,
    /// The `/D` of MediaClipData: a specification, if not a stream.
    Mcd,
    /// `/Filter` of a stream; `Some`: of an Image XObject (§6.27), with its `/BitsPerComponent`.
    Filter(Option<Lite>),
    Alternates,
    /// `/SMask` of an image (T39).
    ImageSMask,
    /// `/Group` of a form, or of a page (`true`) (T39).
    Group(bool),
}

struct Pending {
    how: How,
    holder: usize,
    key: Path,
    value: Lite,
}

/// A P3b place recorded in the pass.
#[derive(Clone, Copy)]
enum Role {
    /// The value of `/Resources` or `/DR`.
    Resources,
    /// ExtGState itself: `/Type /ExtGState`, the `/ExtGState` of a `/PatternType 2` pattern.
    ExtGState,
    /// A halftone by its own keys.
    Halftone,
    /// The `/Intent` of an image.
    Intent,
    /// An action by `/S` or by place.
    Action,
    /// The value of `/AA`: the elements are actions.
    ActionMap,
    /// `/Type /Page`.
    Page,
    /// A colourant `[/Separation /N …]`.
    Separation,
    /// The colourants `[/DeviceN [/N …] …]`.
    DeviceN,
}

struct Spot {
    role: Role,
    holder: usize,
    key: Path,
    value: Lite,
}

/// A finding candidate before filtering: rule, holder, key, text.
struct Candidate {
    rule: &'static str,
    holder: usize,
    key: Path,
    text: String,
}

#[derive(Default)]
struct Pass {
    /// The cancel flag of the check: polled by the read, the passes and their stacks. What a cut
    /// walk leaves is thrown away with the report.
    cancel: Cancel,
    nums: Vec<u32>,
    gens: Vec<u16>,
    service: Vec<bool>,
    edges: Vec<Vec<usize>>,
    lites: Vec<Lite>,
    annots: Vec<Annot>,
    annots_of: Vec<Vec<usize>>,
    pending: Vec<Pending>,
    spots: Vec<Spot>,
    candidates: Vec<Candidate>,
    unread: Vec<usize>,
    first_error: Option<&'static str>,
    ceiling: bool,
    /// The target numbers of the edges before conversion to indices.
    raw_edges: Vec<Vec<u32>>,
    /// Objects that are an indirect value of `/Sort`.
    sorts: BTreeSet<u32>,
    /// Names of §6.6 with a byte outside 33–126: holder, key path, name.
    held: Vec<(usize, String, Vec<u8>)>,
    /// Bytes of `held` (names and key paths), at most [`HELD_BYTES`] and one entry.
    held_bytes: usize,
    /// Names with a byte outside 33–126 not held: `held_bytes` had reached [`HELD_BYTES`].
    held_over: usize,
    /// Objects a §6.6 name holder refers to: the name, its array or `/Colorants` dictionary.
    held_refs: Vec<u32>,
    /// The objects of `held_refs` read as holders.
    held_whole: BTreeSet<ObjId>,
    /// The ends of the links, objects whose value is a reference, by the link's index: the index
    /// of the object at the chain's end (ISO 32000-2 §7.3.10). A link whose chain loops, ends at
    /// an undefined object or one of another generation, or cannot be walked has no entry.
    ///
    ends: BTreeMap<usize, usize>,
    paths: RefCell<Paths>,
    /// What the snapshots made for places may still copy, apart from those of the objects: a
    /// nested place is copied once for each level above it.
    places: Room,
    /// Where a key of a dictionary stands, by holder and path: many places may share one.
    keys: RefCell<BTreeMap<Entry, Option<usize>>>,
    /// A link's chain loops: the link is in `unread`.
    looped: bool,
}

/// Parsing the value of one object.
struct Scan<'p> {
    pass: &'p mut Pass,
    index: usize,
    edges: Vec<u32>,
    annots: Vec<usize>,
}

impl<'p> Scan<'p> {
    /// The number of the place `tail` below `way`, of `way` itself where it is empty.
    fn at(&self, way: &mut Way, tail: &[u8]) -> Path {
        let path = way.number(&mut self.pass.paths.borrow_mut());
        match tail {
            b"" => path,
            tail => self.pass.child(path, tail),
        }
    }

    fn pending(&mut self, how: How, key: Path, value: &Object) {
        let value = lite(value, &mut self.pass.places);
        self.pend(how, key, value);
    }

    /// A place to resolve; one whose value was not copied whole is none.
    fn pend(&mut self, how: How, key: Path, value: Lite) {
        if self.pass.places.over {
            return;
        }
        self.pass.pending.push(Pending {
            how,
            holder: self.index,
            key,
            value,
        });
    }

    fn candidate(&mut self, rule: &'static str, key: &str, text: impl Into<String>) {
        let key = self.pass.child(ROOT, key.as_bytes());
        self.pass.candidates.push(Candidate {
            rule,
            holder: self.index,
            key,
            text: text.into(),
        });
    }

    fn spot(&mut self, role: Role, key: Path, value: Lite) {
        if self.pass.places.over {
            return;
        }
        self.pass.spots.push(Spot {
            role,
            holder: self.index,
            key,
            value,
        });
    }

    fn lite(&mut self, value: &Object) -> Lite {
        lite(value, &mut self.pass.places)
    }

    /// The dictionary itself as a place value: an object dictionary — by a reference to the object
    /// (its snapshot), a nested one — by its own snapshot.
    fn own(&mut self, dict: &Dict, path: &Way, stream: bool) -> Lite {
        if path.is_empty() {
            Lite::Ref(self.pass.num(self.index))
        } else {
            lite_dict(dict, stream, false, &mut self.pass.places)
        }
    }

    /// P3b places recognized by the dictionary itself and its keys.
    fn spots(&mut self, dict: &Dict, path: &mut Way, stream: bool) {
        for key in [b"Resources".as_slice(), b"DR"] {
            if let Some(value) = dict.get(key) {
                let (key, value) = (self.at(path, key), self.lite(value));
                self.spot(Role::Resources, key, value);
            }
        }
        let kind = name(dict, b"Type");
        if kind == Some(b"ExtGState") {
            let own = self.own(dict, path, stream);
            let (key, value) = (self.at(path, b""), own);
            self.spot(Role::ExtGState, key, value);
        }
        if matches!(dict.get(b"PatternType"), Some(Object::Int(2)))
            && let Some(value) = dict.get(b"ExtGState")
        {
            let (key, value) = (self.at(path, b"ExtGState"), self.lite(value));
            self.spot(Role::ExtGState, key, value);
        }
        if halftone(dict) {
            let own = self.own(dict, path, stream);
            let (key, value) = (self.at(path, b""), own);
            self.spot(Role::Halftone, key, value);
        }
        let subtype = name(dict, b"Subtype");
        if stream {
            if subtype == Some(b"Image")
                && let Some(value) = dict.get(b"Intent")
            {
                let (key, value) = (self.at(path, b""), self.lite(value));
                self.spot(Role::Intent, key, value);
            }
            return;
        }
        // The value of `/Sort` (`/Type /CollectionSort`, PDF 1.7) is not an action; an indirect
        // one is dropped after the pass.
        if let Some(Object::Ref(id)) = dict.get(b"Sort") {
            self.pass.sorts.insert(id.num);
        }
        let sorted =
            matches!(path.levels.last(), Some((Seg::Key(key), _)) if key.as_bytes() == b"Sort");
        let action = name(dict, b"S").is_some_and(|s| ACTION_TYPES.contains(&s));
        if action && !sorted && matches!(kind, None | Some(b"Action")) {
            let own = self.own(dict, path, stream);
            let (key, value) = (self.at(path, b""), own);
            self.spot(Role::Action, key, value);
        }
        // `/A` of a `/Movie` is an activation (Table 8.33), a bookmark's `/Next` is the adjacent
        // bookmark.
        let annot = subtype.is_some_and(|s| ANNOTS.contains(&s) && s != b"Movie");
        let outline = dict.get(b"Title").is_some() && dict.get(b"Parent").is_some();
        if (annot || outline)
            && let Some(value) = dict.get(b"A")
        {
            let (key, value) = (self.at(path, b"A"), self.lite(value));
            self.spot(Role::Action, key, value);
        }
        if let Some(value) = dict.get(b"OpenAction") {
            let (key, value) = (self.at(path, b"OpenAction"), self.lite(value));
            self.spot(Role::Action, key, value);
        }
        if let Some(value) = dict.get(b"AA") {
            let (key, value) = (self.at(path, b"AA"), lite_map(value, &mut self.pass.places));
            self.spot(Role::ActionMap, key, value);
        }
        if kind == Some(b"Page") {
            let own = self.own(dict, path, stream);
            let (key, value) = (self.at(path, b""), own);
            self.spot(Role::Page, key, value);
            if let Some(group) = dict.get(b"Group") {
                let key = self.at(path, b"Group");
                self.pending(How::Group(true), key, group);
            }
        }
    }

    fn value(&mut self, value: &Object, path: &mut Way, ap: Option<usize>) {
        match value {
            Object::Ref(id) => match ap.and_then(|a| self.pass.annots.get_mut(a)) {
                Some(annot) => annot.ap.push(id.num),
                None => self.edges.push(id.num),
            },
            Object::Array(items) => {
                if let (Some(head), Some(second)) =
                    (items.first().and_then(Object::as_name), items.get(1))
                {
                    match head {
                        b"Separation" => {
                            let (key, value) = (self.at(path, b""), self.lite(second));
                            self.spot(Role::Separation, key, value);
                        }
                        b"DeviceN" => {
                            let (key, value) = (self.at(path, b""), self.lite(second));
                            self.spot(Role::DeviceN, key, value);
                        }
                        _ => {}
                    }
                    self.held_array(head, second, path);
                }
                for (index, item) in items.iter().enumerate() {
                    path.push(Seg::Index(index));
                    self.value(item, path, ap);
                    path.pop();
                }
            }
            Object::Dict(dict) => self.dict(dict, path, ap, false),
            _ => {}
        }
    }

    fn dict(&mut self, dict: &Dict, path: &mut Way, ap: Option<usize>, stream: bool) {
        self.spots(dict, path, stream);
        self.held_dict(dict, path);
        let mut annot = None;
        if !stream {
            let subtype = name(dict, b"Subtype");
            if ap.is_none() && subtype.is_some_and(|subtype| ANNOTS.contains(&subtype)) {
                let index = self.pass.annots.len();
                let place = self.at(path, b"");
                self.pass.annots.push(Annot {
                    holder: self.index,
                    path: place,
                    printing: matches!(subtype, Some(b"TrapNet" | b"PrinterMark")),
                    ap: Vec::new(),
                    ap_index: Vec::new(),
                });
                self.annots.push(index);
                annot = Some(index);
                if subtype == Some(b"FileAttachment")
                    && let Some(fs) = dict.get(b"FS")
                {
                    let key = self.at(path, b"FS");
                    self.pending(How::Spec, key, fs);
                }
                if subtype == Some(b"Movie")
                    && let Some(movie) = dict.get(b"Movie")
                {
                    let key = self.at(path, b"Movie");
                    self.pending(How::WithF, key, movie);
                }
            }
            self.places(dict, path);
        }
        for (key, value) in dict.iter() {
            let child = match annot {
                Some(index) if key.as_bytes() == b"AP" => Some(index),
                Some(_) => None,
                None => ap,
            };
            path.push(Seg::Key(key.clone()));
            self.value(value, path, child);
            path.pop();
        }
    }

    /// The places of file specifications recognized by the dictionary itself (T25).
    fn places(&mut self, dict: &Dict, path: &mut Way) {
        if name(dict, b"Type") == Some(b"Filespec") {
            let value = self.own(dict, path, false);
            let key = self.at(path, b"");
            self.pend(How::Spec, key, value);
        }
        let action = name(dict, b"S");
        if action.is_some_and(|action| ACTIONS.contains(&action))
            && let Some(file) = dict.get(b"F")
        {
            let key = self.at(path, b"F");
            self.pending(How::Spec, key, file);
        }
        if action == Some(b"MCD")
            && let Some(data) = dict.get(b"D")
        {
            let key = self.at(path, b"D");
            self.pending(How::Mcd, key, data);
        }
        if name(dict, b"Type") == Some(b"OPI")
            && let Some(file) = dict.get(b"F")
        {
            let key = self.at(path, b"F");
            self.pending(How::Spec, key, file);
        }
        if let Some(reference) = dict.get(b"DestOutputProfileRef") {
            let key = self.at(path, b"DestOutputProfileRef");
            self.pending(How::ProfileRef, key, reference);
        }
    }

    /// The stream dictionary rules.
    fn stream(&mut self, dict: &Dict) {
        let subtype = name(dict, b"Subtype");
        if let Some(file) = dict.get(b"F") {
            self.candidate(STREAM_F, "F", "key /F in a stream dictionary");
            let key = self.pass.child(ROOT, b"F");
            self.pending(How::Spec, key, file);
        }
        if matches!(subtype, Some(b"Image" | b"Form"))
            && let Some(opi) = dict.get(b"OPI")
        {
            self.candidate(OPI, "OPI", "key /OPI in an XObject");
            let key = self.pass.child(ROOT, b"OPI");
            self.pending(How::Opi, key, opi);
        }
        if subtype == Some(b"Form")
            && let Some(reference) = dict.get(b"Ref")
        {
            self.candidate(REF, "Ref", "key /Ref in a Form XObject");
            let key = self.pass.child(ROOT, b"Ref");
            self.pending(How::WithF, key, reference);
        }
        if subtype == Some(b"PS") {
            self.candidate(PS, "Subtype", "PostScript XObject (/Subtype /PS)");
        }
        if subtype == Some(b"Form") && name(dict, b"Subtype2") == Some(b"PS") {
            self.candidate(PS, "Subtype2", "Form XObject with /Subtype2 /PS");
        }
        if subtype == Some(b"Image")
            && let Some(alternates) = dict.get(b"Alternates")
        {
            let key = self.pass.child(ROOT, b"Alternates");
            self.pending(How::Alternates, key, alternates);
        }
        if subtype == Some(b"Image")
            && let Some(mask) = dict.get(b"SMask")
        {
            let key = self.pass.child(ROOT, b"SMask");
            self.pending(How::ImageSMask, key, mask);
        }
        if subtype == Some(b"Form")
            && let Some(group) = dict.get(b"Group")
        {
            let key = self.pass.child(ROOT, b"Group");
            self.pending(How::Group(false), key, group);
        }
        if let Some(filter) = dict.get(b"Filter") {
            let bits = (subtype == Some(b"Image".as_slice())).then(|| {
                dict.get(b"BitsPerComponent")
                    .map_or(Lite::Null, |bits| self.lite(bits))
            });
            let key = self.pass.child(ROOT, b"Filter");
            self.pending(How::Filter(bits), key, filter);
        }
    }

    /// A name of §6.6 spelled in this object: kept only with a byte outside 33–126, the only
    /// names either rule can find; `key` is built only then.
    fn hold(&mut self, key: impl FnOnce() -> String, name: &[u8]) {
        hold(self.pass, self.index, key, name);
    }

    /// Names of §6.6 in an array: the colorant of `[/Separation name …]`, the components
    /// of `[/DeviceN [names] …]`; an indirect one is read after the pass.
    fn held_array(&mut self, head: &[u8], second: &Object, path: &mut Way) {
        match (head, second) {
            (b"Separation", Object::Name(name)) => {
                self.hold(|| held_key(path, b"1"), name.as_bytes());
            }
            (b"DeviceN", Object::Array(items)) => {
                for (index, item) in items.iter().enumerate() {
                    match item {
                        Object::Name(name) => {
                            let key = || held_key(path, format!("1/{index}").as_bytes());
                            self.hold(key, name.as_bytes());
                        }
                        Object::Ref(id) => self.pass.held_refs.push(id.num),
                        _ => {}
                    }
                }
            }
            (b"Separation" | b"DeviceN", Object::Ref(id)) => self.pass.held_refs.push(id.num),
            _ => {}
        }
    }

    /// Names of §6.6 in a dictionary: `/BaseFont`, `/FontName`, the keys of `/Colorants`.
    fn held_dict(&mut self, dict: &Dict, path: &mut Way) {
        for key in [b"BaseFont".as_slice(), b"FontName"] {
            match dict.get(key) {
                Some(Object::Name(name)) => self.hold(|| held_key(path, key), name.as_bytes()),
                Some(Object::Ref(id)) => self.pass.held_refs.push(id.num),
                _ => {}
            }
        }
        match dict.get(b"Colorants") {
            Some(Object::Dict(colorants)) => {
                for (key, _) in colorants.iter() {
                    self.hold(|| held_key(path, b"Colorants"), key.as_bytes());
                }
            }
            Some(Object::Ref(id)) => self.pass.held_refs.push(id.num),
            _ => {}
        }
    }
}

/// Most bytes of held §6.6 names, names and key paths together: the walk copies a key path per
/// name, and a file can hold many names under long paths. Past it a name is counted, not held.
///
const HELD_BYTES: usize = 16 << 20;

/// The most bytes of the key paths of [`Objects::screens`].
fn screen_bytes() -> usize {
    #[cfg(test)]
    if SCREENS_OFF.get() {
        return 0;
    }
    HELD_BYTES
}

#[cfg(test)]
thread_local! {
    /// No room for the key paths of halftones.
    pub(crate) static SCREENS_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Keep a §6.6 name with a byte outside 33–126 (an ASCII-printable name is UTF-8 and has
/// nothing to escape). The bytes are tested before `key` is built.
fn hold(pass: &mut Pass, holder: usize, key: impl FnOnce() -> String, name: &[u8]) {
    if name.iter().all(|byte| (33..=126).contains(byte)) {
        return;
    }
    if pass.held_bytes >= HELD_BYTES {
        pass.held_over = pass.held_over.saturating_add(1);
        return;
    }
    let key = key();
    pass.held_bytes = pass
        .held_bytes
        .saturating_add(key.len().saturating_add(name.len()));
    pass.held.push((holder, key, name.to_vec()));
}

/// Key path of a held name: its text with each segment cut to 127 bytes plus `…`, as a
/// name in a finding text ([`named`]).
fn held_key(path: &Way, tail: &[u8]) -> String {
    let mut parts: Vec<String> = path
        .levels
        .iter()
        .map(|(seg, _)| match seg {
            Seg::Key(key) => named(key.as_bytes()),
            Seg::Index(index) => index.to_string(),
        })
        .collect();
    if !tail.is_empty() {
        parts.push(named(tail));
    }
    parts.join("/")
}

impl Pass {
    /// The path of the key `key` below `up`.
    fn child(&self, up: Path, key: &[u8]) -> Path {
        self.name(up, &Name::new(key))
    }

    fn name(&self, up: Path, key: &Name) -> Path {
        self.paths.borrow_mut().enter(up, Seg::Key(key.clone()))
    }

    fn item(&self, up: Path, index: usize) -> Path {
        self.paths.borrow_mut().enter(up, Seg::Index(index))
    }

    /// The value of `key` in the dictionary at `path` of `holder`, looked for once.
    fn entry<'a>(
        &self,
        holder: usize,
        path: Path,
        dict: &'a Lite,
        key: &'static [u8],
    ) -> Option<&'a Lite> {
        let Lite::Dict { entries, .. } = dict else {
            return None;
        };
        let mut keys = self.keys.borrow_mut();
        let at = keys.entry((holder, path, key)).or_insert_with(|| {
            crate::tally::add("keys", entries.len());
            entries.iter().position(|(name, _)| name.as_bytes() == key)
        });
        match entries.get((*at)?) {
            Some((name, value)) if name.as_bytes() == key => Some(value),
            // Another snapshot of the place, with other keys beside the ones all snapshots hold.
            _ => dict.get(key),
        }
    }

    fn index(&self, num: u32) -> Option<usize> {
        self.nums.binary_search(&num).ok()
    }

    fn lite(&self, index: usize) -> &Lite {
        self.lites.get(index).unwrap_or(&Lite::Other)
    }

    /// The number of the object at `index`.
    fn num(&self, index: usize) -> u32 {
        self.nums.get(index).copied().unwrap_or(0)
    }

    /// The index of the object a reference to `num` leads to, past a reference chain as the
    /// document model reads it (ISO 32000-2 §7.3.10): the object itself when its value is no
    /// reference, else the object at the end of the chain ([`Pass::ends`]). None for an undefined
    /// number, and for a chain that loops, ends at an undefined object or one of another
    /// generation, or cannot be walked.
    fn target(&self, num: u32) -> Option<usize> {
        let index = self.index(num)?;
        if matches!(self.lite(index), Lite::Ref(_)) {
            return self.ends.get(&index).copied();
        }
        Some(index)
    }

    /// The ends of the links after the pass ([`Pass::ends`]), each walked by [`Document::follow`].
    /// A chain that loops makes its link an object that cannot be read: the link joins `unread`.
    /// A walk that fails does not: its read fails at the chain's end, an object already in
    /// `unread`, which the closure reaches through the link's edge. A file with no link makes no
    /// walk.
    fn take_ends(&mut self, doc: &Document) {
        for index in polled(&self.cancel, 0..self.lites.len()) {
            if !matches!(self.lite(index), Lite::Ref(_)) {
                continue;
            }
            let Some(r#gen) = self.gens.get(index).copied() else {
                continue;
            };
            match doc.follow(ObjId::new(self.num(index), r#gen)) {
                Ok(Chain::End(end)) => {
                    if let Some(at) = self
                        .index(end.num)
                        .filter(|&at| self.gens.get(at).copied() == Some(end.r#gen))
                    {
                        self.ends.insert(index, at);
                    }
                }
                Ok(Chain::Loop(_)) => {
                    self.unread.push(index);
                    self.looped = true;
                }
                Err(_) => {}
            }
        }
        if self.looped {
            self.unread.sort_unstable();
        }
    }

    /// A place value: a reference — an object (a new holder, the path is empty), otherwise as is.
    fn deref<'a>(
        &'a self,
        holder: usize,
        key: Path,
        value: &'a Lite,
    ) -> Option<(usize, Path, &'a Lite)> {
        match value {
            Lite::Ref(num) => {
                let index = self.target(*num)?;
                Some((index, ROOT, self.lite(index)))
            }
            other => Some((holder, key, other)),
        }
    }
}

/// Resolving the places after the pass.
struct Resolve<'a> {
    pass: &'a Pass,
    x4p: bool,
    /// An old part (T23: its filter set).
    old: bool,
    /// A part on base PDF 1.3 (T39: a page group counts).
    base13: bool,
    exempt_objects: BTreeSet<usize>,
    exempt_places: BTreeSet<(usize, Path)>,
    seen_objects: BTreeSet<usize>,
    seen_places: BTreeSet<(usize, Path)>,
    /// [`filter_read`] of the indirect values.
    filters_seen: BTreeMap<usize, FilterRead>,
    alternates_seen: BTreeMap<usize, Option<usize>>,
    candidates: Vec<Candidate>,
    not_name: Vec<usize>,
    /// Image XObjects whose `/Filter` names `JPXDecode`, in pass order.
    jpx: Vec<usize>,
}

impl<'a> Resolve<'a> {
    /// The `/URLs` elements of `DestOutputProfileRef` specifications: (holder, key, value). An
    /// indirect dictionary and `/URLs` array give their elements once per pass `done`: they have
    /// their own places, a repeat would add nothing, and a common array at M holders would give
    /// M×L.
    fn urls(
        &self,
        done: &mut [BTreeSet<usize>; 2],
        holder: usize,
        key: Path,
        value: &'a Lite,
    ) -> Vec<(usize, Path, &'a Lite)> {
        let mut out = Vec::new();
        let Some((holder, key, reference)) = self.pass.deref(holder, key, value) else {
            return out;
        };
        if matches!(value, Lite::Ref(_)) && !done[0].insert(holder) {
            return out;
        }
        let Some(urls) = reference.get(b"URLs") else {
            return out;
        };
        let Some((holder, key, list)) =
            self.pass.deref(holder, self.pass.child(key, b"URLs"), urls)
        else {
            return out;
        };
        if matches!(urls, Lite::Ref(_)) && !done[1].insert(holder) {
            return out;
        }
        let urls = list;
        if let Lite::Array { items, .. } = urls {
            for (index, item) in items {
                out.push((holder, self.pass.item(key, *index), item));
            }
        }
        out
    }

    fn spec(&mut self, holder: usize, key: Path, value: &Lite) {
        match value {
            Lite::Ref(num) => {
                let Some(index) = self.pass.target(*num) else {
                    return;
                };
                if self.exempt_objects.contains(&index) || !self.seen_objects.insert(index) {
                    return;
                }
                let found = self.pass.lite(index);
                if matches!(found, Lite::Str) || found.dict() {
                    self.none(index, ROOT, found);
                }
                let text = match found {
                    Lite::Str => "file specification is a string, without /EF",
                    found if found.dict() && found.get(b"EF").is_none() => {
                        "file specification without /EF"
                    }
                    _ => return,
                };
                self.candidates.push(Candidate {
                    rule: FILESPEC_EF,
                    holder: index,
                    key: ROOT,
                    text: text.to_string(),
                });
            }
            Lite::Str | Lite::Dict { stream: false, .. } => {
                let place = (holder, key);
                if self.exempt_places.contains(&place) || !self.seen_places.insert(place) {
                    return;
                }
                self.none(holder, key, value);
                let text = match value {
                    Lite::Str => "file specification is a string, without /EF",
                    found if found.get(b"EF").is_none() => "file specification without /EF",
                    _ => return,
                };
                self.candidates.push(Candidate {
                    rule: FILESPEC_EF,
                    holder,
                    key,
                    text: text.to_string(),
                });
            }
            _ => {}
        }
    }

    fn with_f(&mut self, holder: usize, key: Path, value: &Lite) {
        if let Some((holder, key, dict)) = self.pass.deref(holder, key, value)
            && let Some(file) = self.pass.entry(holder, key, dict, b"F")
        {
            self.spec(holder, self.pass.child(key, b"F"), file);
        }
    }

    /// The holder's `/Filter`, with the `/BitsPerComponent` of an Image XObject; an indirect object
    /// is parsed once for all holders.
    fn filter(&mut self, holder: usize, value: &Lite, bits: Option<&Lite>) {
        let (read, direct) = match value {
            Lite::Ref(num) => {
                let Some(index) = self.pass.target(*num) else {
                    return;
                };
                let read = match self.filters_seen.get(&index) {
                    Some(read) => read.clone(),
                    None => {
                        let read = filter_read(self.pass, self.pass.lite(index), self.old);
                        self.filters_seen.insert(index, read.clone());
                        read
                    }
                };
                (read, false)
            }
            other => (filter_read(self.pass, other, self.old), true),
        };
        if bits.is_some() && read.jpx {
            self.jpx.push(holder);
        }
        if let Some(text) = self.image_only(&read, bits) {
            self.candidates.push(Candidate {
                rule: IMAGE_ONLY,
                holder,
                key: self.pass.child(ROOT, b"Filter"),
                text,
            });
        }
        match read.seen {
            FilterSeen::Bad(index, text) => {
                let key = match (index, direct) {
                    (Some(index), true) => self.pass.item(self.pass.child(ROOT, b"Filter"), index),
                    _ => self.pass.child(ROOT, b"Filter"),
                };
                self.candidates.push(Candidate {
                    rule: FILTER,
                    holder,
                    key,
                    text,
                });
            }
            FilterSeen::NotName => self.not_name.push(holder),
            FilterSeen::Fine => {}
        }
    }

    /// `pdfx.filter.image_only` (15930-1 §6.8): `DCTDecode` and `CCITTFaxDecode` name only
    /// filters of Image XObjects, and `CCITTFaxDecode` only of a 1-bit image; one text for a
    /// stream. The compression of the object is judged, so the values are read past references
    /// (ISO 32000-2 §7.3.10); the rule applies to X-1:2001 and X-1a:2001 only.
    fn image_only(&self, read: &FilterRead, bits: Option<&Lite>) -> Option<String> {
        let Some(bits) = bits else {
            let filter = read.compression?;
            return Some(format!(
                "filter /{filter} on a stream that is not an Image XObject"
            ));
        };
        match self.pass.deref(0, ROOT, bits) {
            Some((_, _, Lite::Int(bits))) if read.ccitt && *bits != 1 => Some(format!(
                "filter /CCITTFaxDecode on an image of {bits} bits per component"
            )),
            _ => None,
        }
    }

    /// `/SMask` of an image (T39): any value but `null` or a missing object, old parts only.
    fn image_smask(&mut self, holder: usize, key: Path, value: &Lite) {
        if !self.old {
            return;
        }
        let Some((_, _, found)) = self.pass.deref(holder, key, value) else {
            return;
        };
        if !matches!(found, Lite::Null) {
            self.candidates.push(Candidate {
                rule: T_SMASK,
                holder,
                key,
                text: "/SMask on an image XObject".to_string(),
            });
        }
    }

    /// `/Group` with `/S /Transparency` (T39), old parts only: of a form, and of a page on
    /// base PDF 1.3 (on base 1.4 a page group is allowed).
    fn group(&mut self, holder: usize, key: Path, value: &Lite, page: bool) {
        if !self.old || (page && !self.base13) {
            return;
        }
        let Some((at, path, found)) = self.pass.deref(holder, key, value) else {
            return;
        };
        let kind = self
            .pass
            .entry(at, path, found, b"S")
            .and_then(|s| self.pass.deref(holder, key, s))
            .map(|(_, _, s)| s);
        if matches!(kind, Some(Lite::Name(name)) if name.as_bytes() == b"Transparency") {
            let what = if page { "page" } else { "form XObject" };
            self.candidates.push(Candidate {
                rule: T_GROUP,
                holder,
                key,
                text: format!("transparency group (/S /Transparency) of a {what}"),
            });
        }
    }

    /// The `/Alternates` of an image; an indirect array is parsed once for all images.
    fn alternates(&mut self, holder: usize, value: &Lite) {
        let found = match value {
            Lite::Ref(num) => {
                let Some(index) = self.pass.target(*num) else {
                    return;
                };
                match self.alternates_seen.get(&index) {
                    Some(found) => *found,
                    None => {
                        let found = default_alternate(self.pass, self.pass.lite(index));
                        self.alternates_seen.insert(index, found);
                        found
                    }
                }
            }
            other => default_alternate(self.pass, other),
        };
        if let Some(index) = found {
            self.candidates.push(Candidate {
                rule: ALTERNATES,
                holder,
                key: self.pass.item(self.pass.child(ROOT, b"Alternates"), index),
                text: "alternate with /DefaultForPrinting true".to_string(),
            });
        }
    }

    fn opi(&mut self, holder: usize, key: Path, value: &Lite) {
        let Some((holder, key, opi)) = self.pass.deref(holder, key, value) else {
            return;
        };
        for version in [b"1.3".as_slice(), b"2.0"] {
            if let Some(dict) = self.pass.entry(holder, key, opi, version) {
                self.with_f(holder, self.pass.child(key, version), dict);
            }
        }
    }

    fn mcd(&mut self, holder: usize, key: Path, value: &Lite) {
        if let Lite::Ref(num) = value
            && let Some(index) = self.pass.target(*num)
            && matches!(self.pass.lite(index), Lite::Dict { stream: true, .. })
        {
            return;
        }
        self.spec(holder, key, value);
    }

    /// `pdfx.external.filespec_none`: every file specification at a T25 place, with `/EF`
    /// or without, a string included.
    fn none(&mut self, holder: usize, key: Path, found: &Lite) {
        let text = match found {
            Lite::Str => "file specification (a string)",
            _ => "file specification (a dictionary)",
        };
        self.candidates.push(Candidate {
            rule: FILESPEC_NONE,
            holder,
            key,
            text: text.to_string(),
        });
    }

    /// The values of the `/EmbeddedFiles` tree (T25).
    fn embedded(&mut self, catalog: usize) {
        let pass = self.pass;
        let Some(names) = pass.lite(catalog).get(b"Names") else {
            return;
        };
        let Some((holder, key, names)) = pass.deref(catalog, pass.child(ROOT, b"Names"), names)
        else {
            return;
        };
        let Some(root) = names.get(b"EmbeddedFiles") else {
            return;
        };
        let mut stack = vec![(holder, pass.child(key, b"EmbeddedFiles"), root)];
        let mut visited = BTreeSet::new();
        // Indirect `/Names` and `/Kids` — once for all nodes: a common array does not give K×L.
        let (mut names_seen, mut kids_seen) = (BTreeSet::new(), BTreeSet::new());
        let mut beat = Beat::new(&pass.cancel);
        while let Some((holder, key, node)) = stack.pop() {
            if beat.stop() {
                return;
            }
            let Some((holder, key, node)) = pass.deref(holder, key, node) else {
                continue;
            };
            if key == ROOT && !visited.insert(holder) {
                continue;
            }
            if let Some(list) = node.get(b"Names")
                && let Some((list_holder, list_key, Lite::Array { items, .. })) =
                    pass.deref(holder, pass.child(key, b"Names"), list)
                && (!matches!(list, Lite::Ref(_)) || names_seen.insert(list_holder))
            {
                for (index, item) in items {
                    if index % 2 == 1 {
                        self.spec(list_holder, pass.item(list_key, *index), item);
                    }
                }
            }
            if let Some(kids) = node.get(b"Kids")
                && let Some((kids_holder, kids_key, Lite::Array { items, .. })) =
                    pass.deref(holder, pass.child(key, b"Kids"), kids)
                && (!matches!(kids, Lite::Ref(_)) || kids_seen.insert(kids_holder))
            {
                for (index, item) in items.iter().rev() {
                    stack.push((kids_holder, pass.item(kids_key, *index), item));
                }
            }
        }
    }
}

/// The result of parsing a `/Filter` value: a bad name (the element number, the finding text), not
/// a name, all names are allowed.
#[derive(Clone)]
enum FilterSeen {
    Bad(Option<usize>, String),
    NotName,
    Fine,
}

/// What the rules take from a `/Filter` value, references resolved.
#[derive(Clone)]
struct FilterRead {
    seen: FilterSeen,
    /// One of the names is `JPXDecode`.
    jpx: bool,
    /// The first name of an image compression by 15930-1 §6.8.
    compression: Option<&'static str>,
    /// One of the names is `CCITTFaxDecode`.
    ccitt: bool,
}

fn filter_read(pass: &Pass, top: &Lite, old: bool) -> FilterRead {
    let names: Vec<(Option<usize>, Option<&[u8]>)> = match top {
        Lite::Name(name) => vec![(None, Some(name.as_bytes()))],
        Lite::Array { len, items } => {
            let mut list: Vec<(Option<usize>, Option<&[u8]>)> =
                (0..*len).map(|index| (Some(index), None)).collect();
            for (index, item) in items {
                let resolved = match item {
                    Lite::Ref(num) => pass.target(*num).map(|index| pass.lite(index)),
                    other => Some(other),
                };
                if let (Some(slot), Some(Lite::Name(name))) = (list.get_mut(*index), resolved) {
                    slot.1 = Some(name.as_bytes());
                }
            }
            list
        }
        _ => {
            return FilterRead {
                seen: FilterSeen::NotName,
                jpx: false,
                compression: None,
                ccitt: false,
            };
        }
    };
    let has = |filter: &[u8]| names.iter().any(|(_, name)| *name == Some(filter));
    let compression = names.iter().find_map(|(_, name)| match name {
        Some(b"DCTDecode") => Some("DCTDecode"),
        Some(b"CCITTFaxDecode") => Some("CCITTFaxDecode"),
        _ => None,
    });
    let bad = names.iter().find_map(|(index, name)| match name {
        Some(name) if !filter_allowed(name, old) => Some((*index, *name)),
        _ => None,
    });
    let seen = match bad {
        Some((index, name)) if old => FilterSeen::Bad(
            index,
            format!(
                "filter /{} outside the filters of the part's base or forbidden by the part",
                named(name)
            ),
        ),
        Some((index, name)) => FilterSeen::Bad(
            index,
            format!(
                "filter /{} is outside Table 3.5 of PDF Reference 1.6 or forbidden",
                named(name)
            ),
        ),
        None if names.iter().any(|(_, name)| name.is_none()) => FilterSeen::NotName,
        None => FilterSeen::Fine,
    };
    FilterRead {
        seen,
        jpx: has(b"JPXDecode"),
        compression,
        ccitt: has(b"CCITTFaxDecode"),
    }
}

/// The number of the first alternate with `/DefaultForPrinting true`.
fn default_alternate(pass: &Pass, list: &Lite) -> Option<usize> {
    let Lite::Array { items, .. } = list else {
        return None;
    };
    items.iter().find_map(|(index, item)| {
        let (holder, _, alternate) = pass.deref(0, ROOT, item)?;
        let key = b"DefaultForPrinting";
        let default = match item {
            Lite::Ref(_) => pass.entry(holder, ROOT, alternate, key),
            _ => alternate.get(key),
        };
        (alternate.dict() && matches!(default, Some(Lite::Bool(true)))).then_some(*index)
    })
}

/// The closure over edges and the `/AP` edges of printing annotations; `avoid` is not included.
fn closure(pass: &Pass, roots: &[usize], avoid: &[bool], printed: &[bool]) -> Vec<bool> {
    let size = pass.nums.len();
    let mut seen = vec![false; size];
    let mut stack: Vec<usize> = roots.to_vec();
    let blocked = |index: usize| avoid.get(index).copied().unwrap_or(false);
    let mut beat = Beat::new(&pass.cancel);
    while let Some(index) = stack.pop() {
        if beat.stop() {
            break;
        }
        if blocked(index) || seen.get(index).copied().unwrap_or(true) {
            continue;
        }
        if let Some(slot) = seen.get_mut(index) {
            *slot = true;
        }
        if let Some(edges) = pass.edges.get(index) {
            stack.extend(edges.iter().copied().filter(|next| !blocked(*next)));
        }
        for annot in pass.annots_of.get(index).into_iter().flatten() {
            if printed.get(*annot).copied().unwrap_or(false)
                && let Some(annot) = pass.annots.get(*annot)
            {
                stack.extend(annot.ap_index.iter().copied());
            }
        }
    }
    seen
}

fn mask(size: usize, indices: impl IntoIterator<Item = usize>) -> Vec<bool> {
    let mut out = vec![false; size];
    for index in indices {
        if let Some(slot) = out.get_mut(index) {
            *slot = true;
        }
    }
    out
}

fn at(set: &[bool], index: usize) -> bool {
    set.get(index).copied().unwrap_or(false)
}

impl Objects {
    /// The document walk: `items` is the ceiling of elements of the read objects
    /// (`Limits::ceiling.items`).
    ///
    /// `space` is the condition space for the `/TransferFunction` of halftones (T12) or the reason
    /// why there is none (T43).
    pub(crate) fn read(
        doc: &Document,
        part: &'static Part,
        items: u64,
        space: Result<[u8; 4], String>,
        cancel: &Cancel,
    ) -> Objects {
        let store = doc.store();
        let mut pass = Pass {
            cancel: cancel.clone(),
            places: Room::new(items / 4),
            ..Pass::default()
        };
        for (num, r#gen) in live(store) {
            pass.nums.push(num);
            pass.gens.push(r#gen);
            pass.service.push(store.is_service(num));
        }
        let size = pass.nums.len();
        pass.lites = vec![Lite::Null; size];
        pass.raw_edges = vec![Vec::new(); size];
        pass.annots_of = vec![Vec::new(); size];
        let mut left = items;
        for index in 0..size {
            if pass.cancel.is_cancelled() {
                return Objects::default();
            }
            let (Some(&num), Some(&r#gen)) = (pass.nums.get(index), pass.gens.get(index)) else {
                continue;
            };
            if left == 0 {
                pass.ceiling = true;
                pass.unread.push(index);
                continue;
            }
            let parsed = match doc.get(ObjId::new(num, r#gen)) {
                Ok(Some(parsed)) => parsed,
                Ok(None) => continue,
                Err(error) => {
                    pass.first_error.get_or_insert(error.code());
                    pass.unread.push(index);
                    continue;
                }
            };
            left = left.saturating_sub(parsed.items.max(1) as u64);
            let service = pass.service.get(index).copied().unwrap_or(false);
            let mut scan = Scan {
                pass: &mut pass,
                index,
                edges: Vec::new(),
                annots: Vec::new(),
            };
            let lite = match &parsed.body {
                Body::Stream(stream) => {
                    scan.stream(&stream.dict);
                    if !service {
                        scan.dict(&stream.dict, &mut Way::default(), None, true);
                    }
                    lite_dict(&stream.dict, true, false, &mut Room::default())
                }
                Body::Object(object) => {
                    if !service {
                        scan.value(object, &mut Way::default(), None);
                    }
                    match object {
                        Object::Dict(dict) => lite_dict(dict, false, true, &mut Room::default()),
                        other => lite(other, &mut Room::default()),
                    }
                }
            };
            let (edges, annots) = (scan.edges, scan.annots);
            if std::mem::take(&mut pass.places.over) {
                pass.ceiling = true;
                pass.unread.push(index);
            }
            if let Some(slot) = pass.raw_edges.get_mut(index) {
                *slot = edges;
            }
            if let Some(slot) = pass.annots_of.get_mut(index) {
                *slot = annots;
            }
            if let Some(slot) = pass.lites.get_mut(index) {
                *slot = lite;
            }
        }
        let raw = std::mem::take(&mut pass.raw_edges);
        pass.edges = raw
            .iter()
            .map(|targets| targets.iter().filter_map(|num| pass.index(*num)).collect())
            .collect();
        pass.take_ends(doc);
        // R holds the ends: a link is no level of an appearance. A link that leads to no object
        // stays as it is, a dead end.
        let ap_index: Vec<Vec<usize>> = pass
            .annots
            .iter()
            .map(|annot| {
                annot
                    .ap
                    .iter()
                    .filter_map(|num| pass.target(*num).or_else(|| pass.index(*num)))
                    .collect()
            })
            .collect();
        for (annot, targets) in pass.annots.iter_mut().zip(ap_index) {
            annot.ap_index = targets;
        }
        // An indirect §6.6 name, array of names or `/Colorants` dictionary spells its names in its
        // own body. A reference is taken to the object at its chain's end: the end is the holder.
        //
        let mut refs: Vec<usize> = std::mem::take(&mut pass.held_refs)
            .into_iter()
            .filter_map(|num| pass.target(num))
            .collect();
        refs.sort_unstable();
        refs.dedup();
        for index in refs {
            if pass.cancel.is_cancelled() {
                return Objects::default();
            }
            let num = pass.num(index);
            let Some(r#gen) = pass.gens.get(index).copied() else {
                continue;
            };
            let Ok(Some(parsed)) = doc.get(ObjId::new(num, r#gen)) else {
                continue;
            };
            let Body::Object(object) = &parsed.body else {
                continue;
            };
            pass.held_whole.insert(ObjId::new(num, r#gen));
            match object {
                Object::Name(name) => hold(&mut pass, index, String::new, name.as_bytes()),
                Object::Array(items) => {
                    for (at, item) in items.iter().enumerate() {
                        if let Object::Name(name) = item {
                            hold(&mut pass, index, || at.to_string(), name.as_bytes());
                        }
                    }
                }
                Object::Dict(dict) => {
                    for (key, _) in dict.iter() {
                        hold(&mut pass, index, String::new, key.as_bytes());
                    }
                }
                _ => {}
            }
        }
        finish(
            pass,
            *part == X4p,
            crate::old(part),
            crate::base13(part),
            store.root().map(|root| root.num),
            store.trailer(),
            space,
        )
    }
}

/// The page tree, closures, resolving the places and filtering (items 2–5).
#[allow(clippy::too_many_arguments)]
fn finish(
    mut pass: Pass,
    x4p: bool,
    all: bool,
    base13: bool,
    root: Option<u32>,
    trailer: &Dict,
    space: Result<[u8; 4], String>,
) -> Objects {
    let size = pass.nums.len();
    let cancel = pass.cancel.clone();
    let catalog = root.and_then(|root| pass.index(root));
    // Pages are the leaves of the tree from /Root /Pages by /Kids; resources are their own or those
    // of a node above.
    let mut nodes = mask(size, catalog);
    let mut leaves: Vec<(usize, Option<usize>)> = Vec::new();
    let mut stack: Vec<(usize, Option<usize>, Option<usize>)> = Vec::new();
    if let Some(catalog) = catalog
        && let Some(Lite::Ref(pages)) = pass.lite(catalog).get(b"Pages")
        && let Some(pages) = pass.target(*pages)
    {
        stack.push((pages, None, None));
    }
    let mut visited = vec![false; size];
    // The node that reached each node first: a tree, whatever cycles the file has.
    let mut parent: Vec<Option<usize>> = vec![None; size];
    let mut beat = Beat::new(&cancel);
    while let Some((index, inherited, from)) = stack.pop() {
        if beat.stop() {
            return Objects::default();
        }
        if at(&visited, index) {
            continue;
        }
        if let Some(slot) = visited.get_mut(index) {
            *slot = true;
        }
        if let Some(slot) = parent.get_mut(index) {
            *slot = from;
        }
        let node = pass.lite(index);
        if !node.dict() {
            continue;
        }
        if let Some(slot) = nodes.get_mut(index) {
            *slot = true;
        }
        let resources = if node.get(b"Resources").is_some() {
            Some(index)
        } else {
            inherited
        };
        match node.get(b"Kids") {
            Some(kids) => {
                let list = match kids {
                    Lite::Ref(num) => pass.target(*num).map(|index| pass.lite(index)),
                    other => Some(other),
                };
                if let Some(Lite::Array { items, .. }) = list {
                    for (_, kid) in items.iter().rev() {
                        if let Lite::Ref(num) = kid
                            && let Some(kid) = pass.target(*num)
                        {
                            stack.push((kid, resources, Some(index)));
                        }
                    }
                }
            }
            None => leaves.push((index, resources)),
        }
    }
    // Placed annotations: the /Annots of the leaves.
    let mut placed: BTreeSet<(usize, Path)> = BTreeSet::new();
    // An indirect list once: its places are its own, whatever page names it.
    let mut listed = vec![false; size];
    for &(page, _) in polled(&cancel, &leaves) {
        let (holder, prefix, list) = match pass.lite(page).get(b"Annots") {
            Some(Lite::Ref(num)) => match pass.target(*num) {
                Some(index) if !at(&listed, index) => {
                    if let Some(slot) = listed.get_mut(index) {
                        *slot = true;
                    }
                    (index, ROOT, pass.lite(index))
                }
                _ => continue,
            },
            Some(other) => (page, pass.child(ROOT, b"Annots"), other),
            None => continue,
        };
        if let Lite::Array { items, .. } = list {
            crate::tally::add("placed", items.len());
            for (index, item) in items {
                match item {
                    Lite::Ref(num) => {
                        if let Some(annot) = pass.target(*num) {
                            placed.insert((annot, ROOT));
                        }
                    }
                    Lite::Dict { .. } => {
                        placed.insert((holder, pass.item(prefix, *index)));
                    }
                    _ => {}
                }
            }
        }
    }
    if cancel.is_cancelled() {
        return Objects::default();
    }
    let leaf_id = |index: usize| {
        ObjId::new(
            pass.nums.get(index).copied().unwrap_or(0),
            pass.gens.get(index).copied().unwrap_or(0),
        )
    };
    let leaf_mask = mask(size, leaves.iter().map(|&(leaf, _)| leaf));
    // The nodes above the leaves, each once with the one above it.
    let inner: Vec<usize> = (0..size)
        .filter(|index| at(&nodes, *index) && !at(&leaf_mask, *index))
        .collect();
    let number = |index: Option<usize>| inner.binary_search(&index?).ok();
    let above = |index: usize| {
        crate::tally::add("nodes", 1);
        number(parent.get(index).copied().flatten())
    };
    let tree: Vec<Node> = polled(&cancel, &inner)
        .map(|&index| Node {
            id: leaf_id(index),
            up: above(index),
        })
        .collect();
    let pages: Vec<Leaf> = polled(&cancel, &leaves)
        .map(|&(leaf, _)| Leaf {
            id: leaf_id(leaf),
            up: above(leaf),
        })
        .collect();
    // The predicate 'printing' is one — for the roots P, the cut O and R.
    let printed: Vec<bool> = polled(&cancel, &pass.annots)
        .map(|annot| annot.printing && placed.contains(&(annot.holder, annot.path)))
        .collect();
    let mut trailer_refs = Vec::new();
    for (_, value) in trailer.iter() {
        refs(value, &mut trailer_refs, &mut Room::default());
    }
    let trailer_roots: Vec<usize> = trailer_refs
        .iter()
        .filter_map(|num| pass.index(*num))
        .collect();
    let none = vec![false; size];
    if cancel.is_cancelled() {
        return Objects::default();
    }
    let reach = closure(&pass, &trailer_roots, &none, &printed);
    // R: the appearances of non-printing annotations reached from the trailer; the appearance and
    // state dictionaries — deep down to streams. `best` is the best depth for all annotations at
    // once: a node is expanded only when the depth improved (at most three times) — a common `/AP`
    // of A annotations does not give A×K entries.
    let mut best = vec![u8::MAX; size];
    let mut work: Vec<(usize, u8)> = Vec::new();
    for (annot, is_printed) in pass.annots.iter().zip(&printed) {
        if *is_printed || !at(&reach, annot.holder) {
            continue;
        }
        work.extend(annot.ap_index.iter().map(|index| (*index, 0)));
        while let Some((index, depth)) = work.pop() {
            if beat.stop() {
                return Objects::default();
            }
            match best.get_mut(index) {
                Some(slot) if depth < *slot => *slot = depth,
                _ => continue,
            }
            if depth < 2 && pass.lite(index).dict() {
                for &next in pass.edges.get(index).into_iter().flatten() {
                    // An edge to a link goes to its end at the same depth.
                    let next = pass.ends.get(&next).copied().unwrap_or(next);
                    if best.get(next).is_some_and(|slot| depth + 1 < *slot) {
                        work.push((next, depth + 1));
                    }
                }
            }
        }
    }
    let r: Vec<bool> = best.iter().map(|depth| *depth != u8::MAX).collect();
    let r_roots: Vec<usize> = (0..size).filter(|index| at(&r, *index)).collect();
    let o = closure(&pass, &trailer_roots, &r, &printed);
    let mut p_roots = Vec::new();
    let mut provided = vec![false; size];
    for &(page, resources) in polled(&cancel, &leaves) {
        let lite = pass.lite(page);
        for key in [b"Contents".as_slice(), b"Group"] {
            if let Some(found) = lite.get(key) {
                p_roots.extend(found.refs().iter().filter_map(|num| pass.index(*num)));
            }
        }
        if let Some(provider) = resources
            && let Some(slot @ false) = provided.get_mut(provider)
            && let Some(found) = pass.lite(provider).get(b"Resources")
        {
            *slot = true;
            crate::tally::add("resources", found.refs().len());
            p_roots.extend(found.refs().iter().filter_map(|num| pass.index(*num)));
        }
    }
    for (annot, is_printed) in pass.annots.iter().zip(&printed) {
        if *is_printed {
            p_roots.extend(annot.ap_index.iter().copied());
        }
    }
    let p = closure(&pass, &p_roots, &nodes, &printed);
    let n = closure(&pass, &r_roots, &nodes, &printed);
    if cancel.is_cancelled() {
        return Objects::default();
    }
    let classes: Vec<Class> = (0..size)
        .map(|index| {
            if pass.service.get(index).copied().unwrap_or(false) {
                Class::Other
            } else if at(&p, index) {
                Class::Printed
            } else if at(&n, index) && !at(&o, index) {
                Class::NonPrint
            } else {
                Class::Other
            }
        })
        .collect();
    let reached = pass
        .unread
        .iter()
        .any(|index| at(&o, *index) || at(&n, *index) || at(&p, *index));
    // Places: the X-4p exceptions first, then in pass order.
    let mut resolve = Resolve {
        pass: &pass,
        x4p,
        old: all,
        base13,
        exempt_objects: BTreeSet::new(),
        exempt_places: BTreeSet::new(),
        seen_objects: BTreeSet::new(),
        seen_places: BTreeSet::new(),
        filters_seen: BTreeMap::new(),
        alternates_seen: BTreeMap::new(),
        candidates: Vec::new(),
        not_name: Vec::new(),
        jpx: Vec::new(),
    };
    if resolve.x4p {
        let mut done = [BTreeSet::new(), BTreeSet::new()];
        for pending in polled(&cancel, &pass.pending) {
            if matches!(pending.how, How::ProfileRef) {
                for (holder, key, value) in
                    resolve.urls(&mut done, pending.holder, pending.key, &pending.value)
                {
                    match value {
                        Lite::Ref(num) => {
                            if let Some(index) = pass.target(*num) {
                                resolve.exempt_objects.insert(index);
                            }
                        }
                        _ => {
                            resolve.exempt_places.insert((holder, key));
                        }
                    }
                }
            }
        }
    }
    let mut done = [BTreeSet::new(), BTreeSet::new()];
    for pending in polled(&cancel, &pass.pending) {
        let (holder, key, value) = (pending.holder, pending.key, &pending.value);
        match &pending.how {
            How::Spec => resolve.spec(holder, key, value),
            How::WithF => resolve.with_f(holder, key, value),
            How::Opi => resolve.opi(holder, key, value),
            How::ProfileRef => {
                for (holder, key, value) in resolve.urls(&mut done, holder, key, value) {
                    resolve.spec(holder, key, value);
                }
            }
            How::Mcd => resolve.mcd(holder, key, value),
            How::Filter(bits) => resolve.filter(holder, value, bits.as_ref()),
            How::Alternates => resolve.alternates(holder, value),
            How::ImageSMask => resolve.image_smask(holder, key, value),
            How::Group(page) => resolve.group(holder, key, value, *page),
        }
    }
    if let Some(catalog) = catalog {
        resolve.embedded(catalog);
    }
    let (mut candidates, not_name) = (resolve.candidates, resolve.not_name);
    let jpx = resolve.jpx;
    candidates.extend(std::mem::take(&mut pass.candidates));
    // Holders by place.
    let mut gs = Gs::new(&pass, all);
    for spot in polled(&cancel, &pass.spots) {
        // An indirect value of `/Sort` is not an action.
        let sort = matches!(spot.role, Role::Action)
            && spot.key == ROOT
            && pass
                .nums
                .get(spot.holder)
                .is_some_and(|num| pass.sorts.contains(num));
        if !sort {
            gs.spot(spot);
        }
    }
    for &(page, _) in polled(&cancel, &leaves) {
        gs.page(page, ROOT, pass.lite(page));
    }
    if let Some(catalog) = catalog {
        gs.javascript(catalog);
    }
    let unknown = gs.tones(!pass.unread.is_empty(), &space);
    candidates.extend(gs.candidates);
    let screens = gs.screens;
    if cancel.is_cancelled() {
        return Objects::default();
    }
    let held = std::mem::take(&mut pass.held);
    let keep = |holder: usize| {
        if pass.service.get(holder).copied().unwrap_or(false) {
            true
        } else if reached {
            at(&p, holder)
        } else {
            classes.get(holder).copied() != Some(Class::NonPrint)
        }
    };
    // 6.2, paragraph 1: actions and JavaScript are not exempt; the catalog and pages are not
    // appearances.
    let unsifted = |rule: &str| [ACTION, PRESENTATIONS].contains(&rule);
    let halftone_unknown = match (&space, unknown.iter().any(|holder| keep(*holder))) {
        (Err(reason), true) => Some(format!("no GTS_PDFX intent: {reason}")),
        _ => None,
    };
    // A direct value under a leaf's own `/Resources` is printing (T2), the leaf counts as P for
    // that path.
    let paths = pass.paths.take();
    let own_resources =
        |holder: usize, key: Path| at(&leaf_mask, holder) && paths.starts(key, b"Resources");
    let id = |index: usize| {
        ObjId::new(
            pass.nums.get(index).copied().unwrap_or(0),
            pass.gens.get(index).copied().unwrap_or(0),
        )
    };
    // T2: the old parts (`all`) exempt only colour; the rules of the walk apply to all
    // objects, non-printing appearances too.
    let mut room = HELD_BYTES;
    let mut found: Vec<Found> = polled(&cancel, candidates)
        .filter(|candidate| {
            all || unsifted(candidate.rule)
                || keep(candidate.holder)
                || own_resources(candidate.holder, candidate.key)
        })
        .map(|candidate| Found {
            rule: candidate.rule,
            object: id(candidate.holder),
            key: (candidate.key != ROOT).then(|| paths.text(candidate.key, &mut room)),
            text: candidate.text,
        })
        .collect();
    found.sort_by(|a, b| (a.object.num, a.rule, &a.key).cmp(&(b.object.num, b.rule, &b.key)));
    // The conversion goes by these texts, so none is cut: past the room no further halftone is
    // listed.
    let mut room = screen_bytes();
    let mut listed: Vec<Screen> = Vec::new();
    let mut screens_over = false;
    for ((holder, key), name, transfer) in polled(&cancel, screens) {
        if !(all || keep(holder) || own_resources(holder, key)) {
            continue;
        }
        let mut text = |key: Path| paths.whole(key, &mut room);
        let screen = text(key).and_then(|key| {
            let transfer = match transfer {
                None => None,
                Some((needed, top, inks)) => Some(Forbidden {
                    needed,
                    top,
                    inks: polled(&cancel, inks)
                        .map(|(five, ink)| Some((id(five.0), text(five.1)?, ink)))
                        .collect::<Option<_>>()?,
                }),
            };
            Some(Screen {
                object: id(holder),
                key,
                name,
                transfer,
            })
        });
        let Some(screen) = screen else {
            screens_over = true;
            break;
        };
        listed.push(screen);
    }
    let screens = listed;
    if cancel.is_cancelled() {
        return Objects::default();
    }
    let mut names: Vec<HeldName> = polled(&cancel, held)
        .filter(|(holder, ..)| keep(*holder))
        .map(|(holder, key, name)| HeldName {
            object: id(holder),
            key: (!key.is_empty()).then_some(key),
            name,
        })
        .collect();
    names.sort_by(|a, b| (a.object.num, &a.key, &a.name).cmp(&(b.object.num, &b.key, &b.name)));
    names.dedup_by(|a, b| (a.object, &a.key, &a.name) == (b.object, &b.key, &b.name));
    let jpx: Vec<ObjId> = jpx
        .into_iter()
        .filter(|holder| keep(*holder))
        .map(id)
        .collect();
    let numbers = |list: &[usize]| {
        list.iter()
            .take(FIRST)
            .map(|index| {
                let id = id(*index);
                format!("{} {}", id.num, id.r#gen)
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let unread = (!pass.unread.is_empty()).then(|| {
        let mut reason = Vec::new();
        if let Some(code) = pass.first_error {
            reason.push(format!("first error {code}"));
        }
        if pass.ceiling {
            reason.push("over the walk cap".to_string());
        }
        if pass.looped {
            reason.push("a reference chain loops".to_string());
        }
        format!(
            "objects not read: {} (first: {}); {}",
            pass.unread.len(),
            numbers(&pass.unread),
            reason.join("; ")
        )
    });
    let names_over = (pass.held_over > 0).then(|| {
        format!(
            "names with a byte outside 33–126 past {} MiB of held names: {} not checked",
            HELD_BYTES >> 20,
            pass.held_over
        )
    });
    let not_name = (!not_name.is_empty()).then(|| {
        format!(
            "/Filter is not a name: {} streams (first: {})",
            not_name.len(),
            numbers(&not_name)
        )
    });
    Objects {
        found,
        screens,
        screens_over,
        pages,
        tree,
        unread,
        not_name,
        halftone_unknown,
        names,
        names_over,
        held_whole: std::mem::take(&mut pass.held_whole),
        jpx,
        classes,
        nums: pass.nums,
    }
}

#[cfg(test)]
thread_local! {
    //
    static PARSED: std::cell::RefCell<BTreeMap<u32, usize>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// Parsing the object snapshot for P3b: in tests — a count by number (check 5).
fn counted(num: u32) {
    #[cfg(test)]
    PARSED.with(|parsed| *parsed.borrow_mut().entry(num).or_default() += 1);
    #[cfg(not(test))]
    let _ = num;
}

/// A value in the text of a T39 finding.
fn english(lite: &Lite) -> String {
    match lite {
        Lite::Name(name) => format!("/{}", named(name.as_bytes())),
        Lite::Int(value) => value.to_string(),
        Lite::Real(value) => value.to_string(),
        Lite::Bool(value) => value.to_string(),
        Lite::Str => "string".to_string(),
        Lite::Array { .. } => "array".to_string(),
        Lite::Dict { stream: true, .. } => "stream".to_string(),
        Lite::Dict { .. } => "dictionary".to_string(),
        _ => "value".to_string(),
    }
}

/// A value in the finding text.
fn shown(lite: &Lite) -> String {
    match lite {
        Lite::Name(name) => format!("/{}", named(name.as_bytes())),
        Lite::Int(value) => value.to_string(),
        Lite::Bool(value) => value.to_string(),
        Lite::Str => "string".to_string(),
        Lite::Array { .. } => "array".to_string(),
        Lite::Dict { stream: true, .. } => "stream".to_string(),
        Lite::Dict { .. } => "dictionary".to_string(),
        _ => "not a name".to_string(),
    }
}

/// What to check on a value.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Want {
    Blend,
    Intent,
    Tr2,
    ToneType,
}

/// A key value: absent (§3.2.8: `null` and a reference to a missing object), allowed, bad.
#[derive(Clone)]
enum Seen {
    Absent,
    Fine,
    Bad(String),
}

/// A halftone place (T12): the `/HT` of an ExtGState or a type 5 component under a colourant.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Pos {
    Top,
    Component(Name),
}

struct Tone<'a> {
    lite: &'a Lite,
    /// A set, not a list: a common component under S colourants is S places.
    ///
    places: BTreeSet<Pos>,
    /// The type 5 halftones that lead here under a primary colourant of any space.
    inks: Vec<Ink>,
}

/// A place of a halftone: holder and key path.
type At = (usize, Path);

/// A primary colourant of the type 5 halftone at the place.
type Ink = (Rc<At>, Name);

/// A reported halftone: its place, `/HalftoneName` there, the forbidden `/TransferFunction`
/// (needed elsewhere, the `/HT` of a graphics state, the primary inks that lead here).
type Reported = (At, bool, Option<(bool, bool, Vec<Ink>)>);

/// The verdict on `/TransferFunction` by place.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tf {
    Fine,
    Unknown,
    Bad,
}

/// P3b after the pass: holders by place, indirect values by the snapshot — a common object is
/// parsed once.
struct Gs<'a> {
    pass: &'a Pass,
    /// An old part: `/TR2` is forbidden with any value, `/Default` too (T20).
    old: bool,
    /// The parsed place objects: (kind, number) — resources, `/ExtGState`, `/AA`, a list of `/Next`,
    /// the names of a DeviceN.
    maps: BTreeSet<(u8, usize)>,
    ext: BTreeSet<(usize, Path)>,
    tones: BTreeMap<(usize, Path), Tone<'a>>,
    actions: BTreeSet<(usize, Path)>,
    pages: BTreeSet<(usize, Path)>,
    colorants: BTreeSet<Name>,
    values: BTreeMap<(Want, usize), Seen>,
    /// Whether an indirect `/BM` array holds only the modes without transparency.
    normal: BTreeMap<usize, bool>,
    candidates: Vec<Candidate>,
    screens: Vec<Reported>,
}

impl<'a> Gs<'a> {
    fn new(pass: &'a Pass, old: bool) -> Gs<'a> {
        Gs {
            pass,
            old,
            maps: BTreeSet::new(),
            ext: BTreeSet::new(),
            tones: BTreeMap::new(),
            actions: BTreeSet::new(),
            pages: BTreeSet::new(),
            colorants: BTreeSet::new(),
            values: BTreeMap::new(),
            normal: BTreeMap::new(),
            candidates: Vec::new(),
            screens: Vec::new(),
        }
    }

    fn candidate(&mut self, rule: &'static str, holder: usize, key: Path, text: String) {
        self.candidates.push(Candidate {
            rule,
            holder,
            key,
            text,
        });
    }

    /// A value without a reference: a reference is the object snapshot; `null` and no number —
    /// `None`.
    fn resolve(&self, value: &'a Lite) -> Option<&'a Lite> {
        let found = match value {
            Lite::Ref(num) => self.pass.lite(self.pass.target(*num)?),
            other => other,
        };
        (!matches!(found, Lite::Null)).then_some(found)
    }

    /// A place: a reference — an object (holder, the path is empty), otherwise as is; `null` —
    /// `None`.
    fn at(&self, holder: usize, key: Path, value: &'a Lite) -> Option<(usize, Path, &'a Lite)> {
        let found = self.pass.deref(holder, key, value)?;
        (!matches!(found.2, Lite::Null)).then_some(found)
    }

    /// A place dictionary `kind`; an indirect one — once per number.
    fn open(
        &mut self,
        kind: u8,
        holder: usize,
        key: Path,
        value: &'a Lite,
    ) -> Option<(usize, Path, &'a Lite)> {
        if let Lite::Ref(num) = value {
            let index = self.pass.target(*num)?;
            if !self.maps.insert((kind, index)) {
                return None;
            }
            counted(self.pass.num(index));
        }
        self.at(holder, key, value)
    }

    /// A presence key: present and not `null` (an indirect one — by the snapshot).
    fn present(&self, value: Option<&'a Lite>) -> bool {
        value.and_then(|value| self.resolve(value)).is_some()
    }

    /// A key value against `want`; an indirect one — once per number.
    fn seen(&mut self, value: Option<&'a Lite>, want: Want) -> Seen {
        let Some(value) = value else {
            return Seen::Absent;
        };
        if let Lite::Ref(num) = value
            && let Some(index) = self.pass.target(*num)
        {
            if let Some(seen) = self.values.get(&(want, index)) {
                return seen.clone();
            }
            counted(self.pass.num(index));
            let seen = self.judge(value, want);
            self.values.insert((want, index), seen.clone());
            return seen;
        }
        self.judge(value, want)
    }

    fn judge(&self, value: &'a Lite, want: Want) -> Seen {
        let Some(found) = self.resolve(value) else {
            return Seen::Absent;
        };
        let names: &[&[u8]] = match want {
            Want::Blend => &BLEND_MODES,
            Want::Intent => &INTENTS,
            Want::Tr2 => &[b"Default"],
            Want::ToneType => {
                return match found {
                    Lite::Int(1 | 5) => Seen::Fine,
                    // A real and anything else without a snapshot — not 'not a name'.
                    //
                    Lite::Other | Lite::Real(_) => Seen::Bad("not the integer 1 or 5".to_string()),
                    other => Seen::Bad(shown(other)),
                };
            }
        };
        let fine =
            |lite: &Lite| matches!(lite, Lite::Name(name) if names.contains(&name.as_bytes()));
        match found {
            // One pass: `items` — by ascending index, a skipped index is an element without a
            // snapshot (not a name).
            Lite::Array { len, items } if want == Want::Blend => {
                let mut next = 0;
                for (at, item) in items {
                    if *at != next {
                        return Seen::Bad(format!("item {next} is not a name"));
                    }
                    match self.resolve(item) {
                        Some(item) if fine(item) => {}
                        Some(item) => return Seen::Bad(shown(item)),
                        None => return Seen::Bad(format!("item {at} is not a name")),
                    }
                    next = at + 1;
                }
                if next < *len {
                    return Seen::Bad(format!("item {next} is not a name"));
                }
                Seen::Fine
            }
            other if fine(other) => Seen::Fine,
            other => Seen::Bad(shown(other)),
        }
    }

    fn spot(&mut self, spot: &'a Spot) {
        let (holder, key, value) = (spot.holder, spot.key, &spot.value);
        match spot.role {
            Role::Resources => self.resources(holder, key, value),
            Role::ExtGState => self.ext(holder, key, value),
            Role::Halftone => self.tone(holder, key, value, None),
            Role::Intent => {
                if let Seen::Bad(text) = self.seen(Some(value), Want::Intent) {
                    self.candidate(INTENT, holder, key, format!("/Intent {text}"));
                }
            }
            Role::Action => self.action(holder, key, value),
            Role::ActionMap => {
                if let Some((holder, key, Lite::Dict { entries, .. })) =
                    self.open(2, holder, key, value)
                {
                    for (name, value) in entries {
                        self.action(holder, self.pass.name(key, name), value);
                    }
                }
            }
            Role::Page => {
                if let Some((holder, key, page)) = self.at(holder, key, value) {
                    self.page(holder, key, page);
                }
            }
            Role::Separation => {
                if let Some(Lite::Name(name)) = self.resolve(value) {
                    self.colorant(name);
                }
            }
            Role::DeviceN => {
                if let Lite::Ref(num) = value
                    && let Some(index) = self.pass.target(*num)
                    && !self.maps.insert((4, index))
                {
                    return;
                }
                if let Some(Lite::Array { items, .. }) = self.resolve(value) {
                    crate::tally::add("inks", items.len());
                    for (_, item) in items {
                        if let Some(Lite::Name(name)) = self.resolve(item) {
                            self.colorant(name);
                        }
                    }
                }
            }
        }
    }

    fn colorant(&mut self, name: &Name) {
        if !matches!(name.as_bytes(), b"All" | b"None") {
            self.colorants.insert(name.clone());
        }
    }

    /// A resources dictionary: the values of its `/ExtGState` are ExtGStates (all three levels —
    /// direct or by reference).
    fn resources(&mut self, holder: usize, key: Path, value: &'a Lite) {
        let Some((holder, key, dict)) = self.open(0, holder, key, value) else {
            return;
        };
        let Some(map) = dict.get(b"ExtGState") else {
            return;
        };
        if let Some((
            holder,
            key,
            Lite::Dict {
                stream: false,
                entries,
            },
        )) = self.open(1, holder, self.pass.child(key, b"ExtGState"), map)
        {
            for (name, value) in polled(&self.pass.cancel, entries) {
                self.ext(holder, self.pass.name(key, name), value);
            }
        }
    }

    /// ExtGState: `/TR`, `/HTP`, `/TR2` (6.13), `/BM` (6.20), `/RI` (6.23), `/HT` — a halftone.
    fn ext(&mut self, holder: usize, key: Path, value: &'a Lite) {
        let (holder, key, dict) = match value {
            Lite::Ref(num) => {
                let Some(index) = self.pass.target(*num) else {
                    return;
                };
                if !self.ext.insert((index, ROOT)) {
                    return;
                }
                counted(self.pass.num(index));
                (index, ROOT, self.pass.lite(index))
            }
            Lite::Dict { stream: false, .. } => {
                if !self.ext.insert((holder, key)) {
                    return;
                }
                (holder, key, value)
            }
            _ => return,
        };
        if !dict.dict() {
            return;
        }
        let mut transfer = Vec::new();
        for name in ["TR", "HTP"] {
            if self.present(dict.get(name.as_bytes())) {
                transfer.push(format!("/{name}"));
            }
        }
        if self.old {
            if self.present(dict.get(b"TR2")) {
                transfer.push("/TR2".to_string());
            }
        } else if let Seen::Bad(text) = self.seen(dict.get(b"TR2"), Want::Tr2) {
            transfer.push(format!("/TR2 {text}"));
        }
        if !transfer.is_empty() {
            self.candidate(TRANSFER, holder, key, transfer.join(", "));
        }
        if let Seen::Bad(text) = self.seen(dict.get(b"BM"), Want::Blend) {
            self.candidate(BLEND, holder, key, format!("/BM {text}"));
        }
        if self.old {
            self.transparency(holder, key, dict);
        }
        if let Seen::Bad(text) = self.seen(dict.get(b"RI"), Want::Intent) {
            self.candidate(INTENT, holder, key, format!("/RI {text}"));
        }
        if self.old && self.present(dict.get(b"RI")) {
            self.candidate(
                INTENT_FORBIDDEN,
                holder,
                key,
                "/RI in ExtGState".to_string(),
            );
        }
        if let Some(ht) = dict.get(b"HT")
            && !matches!(self.resolve(ht), None | Some(Lite::Name(_)))
        {
            self.tone(holder, self.pass.child(key, b"HT"), ht, Some(Pos::Top));
        }
    }

    /// Transparency of an ExtGState in the old parts (T39): `/SMask` other than `/None`, `/BM`
    /// other than `Normal` and `Compatible`, `/CA` and `/ca` other than 1.0.
    fn transparency(&mut self, holder: usize, key: Path, dict: &'a Lite) {
        let name = |lite: &Lite, names: &[&[u8]]| matches!(lite, Lite::Name(name) if names.contains(&name.as_bytes()));
        if let Some(mask) = dict.get(b"SMask").and_then(|value| self.resolve(value))
            && !name(mask, &[b"None"])
        {
            self.candidate(
                T_SMASK,
                holder,
                key,
                format!("/SMask {} in an ExtGState", english(mask)),
            );
        }
        if let Some(value) = dict.get(b"BM")
            && let Some(mode) = self.resolve(value)
        {
            const NORMAL: [&[u8]; 2] = [b"Normal", b"Compatible"];
            let judge = || match mode {
                // Numbers drop out of an array snapshot: a gap is an element that is no name.
                Lite::Array { len, items } => {
                    crate::tally::add("modes", items.len());
                    items.len() == *len
                        && items.iter().all(|(_, item)| {
                            self.resolve(item).is_some_and(|item| name(item, &NORMAL))
                        })
                }
                other => name(other, &NORMAL),
            };
            let index = match value {
                Lite::Ref(num) => self.pass.target(*num),
                _ => None,
            };
            let fine = match index {
                Some(index) => match self.normal.get(&index) {
                    Some(fine) => *fine,
                    None => {
                        let fine = judge();
                        self.normal.insert(index, fine);
                        fine
                    }
                },
                None => judge(),
            };
            if !fine {
                self.candidate(
                    T_BLEND,
                    holder,
                    key,
                    format!("/BM {} (only Normal or Compatible)", english(mode)),
                );
            }
        }
        for alpha in ["CA", "ca"] {
            let Some(value) = dict
                .get(alpha.as_bytes())
                .and_then(|value| self.resolve(value))
            else {
                continue;
            };
            let text = match value {
                Lite::Int(1) => continue,
                Lite::Real(real) if *real == 1.0 => continue,
                Lite::Int(int) => int.to_string(),
                Lite::Real(real) => real.to_string(),
                other => english(other),
            };
            self.candidate(T_ALPHA, holder, key, format!("/{alpha} {text} (only 1.0)"));
        }
    }

    /// A halftone and its places; for type 5 — the components under colourants (without recursion:
    /// a queue).
    fn tone(&mut self, holder: usize, key: Path, value: &'a Lite, pos: Option<Pos>) {
        let mut work = vec![(holder, key, value, pos, None::<Rc<At>>)];
        let mut beat = Beat::new(&self.pass.cancel);
        while let Some((holder, key, value, pos, five)) = work.pop() {
            if beat.stop() {
                return;
            }
            let (holder, key, lite) = match value {
                Lite::Ref(num) => match self.pass.target(*num) {
                    Some(index) => (index, ROOT, self.pass.lite(index)),
                    None => continue,
                },
                other => (holder, key, other),
            };
            if !matches!(lite, Lite::Dict { .. }) {
                continue;
            }
            let id = (holder, key);
            let fresh = !self.tones.contains_key(&id);
            let tone = self.tones.entry(id).or_insert(Tone {
                lite,
                places: BTreeSet::new(),
                inks: Vec::new(),
            });
            if let (Some(five), Some(Pos::Component(name))) = (five, &pos)
                && PRIMARY
                    .iter()
                    .any(|(_, names)| names.contains(&name.as_bytes()))
            {
                tone.inks.push((five, name.clone()));
            }
            if let Some(pos) = pos {
                tone.places.insert(pos);
            }
            if !fresh {
                continue;
            }
            if matches!(value, Lite::Ref(_)) {
                counted(self.pass.num(holder));
            }
            let five = lite
                .get(b"HalftoneType")
                .and_then(|kind| self.resolve(kind))
                .is_some_and(|kind| matches!(kind, Lite::Int(5)));
            let Lite::Dict { entries, .. } = lite else {
                continue;
            };
            if !five {
                continue;
            }
            let place = Rc::new((holder, key));
            for (name, component) in entries.iter().rev() {
                if TONE_OWN.contains(&name.as_bytes())
                    || !matches!(self.resolve(component), Some(Lite::Dict { .. }))
                {
                    continue;
                }
                if name.as_bytes() != b"Default" {
                    self.colorant(name);
                }
                work.push((
                    holder,
                    self.pass.name(key, name),
                    component,
                    Some(Pos::Component(name.clone())),
                    Some(place.clone()),
                ));
            }
        }
    }

    /// The halftone findings (6.13, T12) — after all the places and colourants of the file.
    /// `broken` — there is a broken or over-the-ceiling number: the colourant set is incomplete, a
    /// `/Default` without a found non-primary colourant — no finding. The result — holders with a
    /// key without a space.
    fn tones(&mut self, broken: bool, space: &Result<[u8; 4], String>) -> Vec<usize> {
        let primary: Option<&[&[u8]]> = space.as_ref().ok().and_then(|space| {
            PRIMARY
                .iter()
                .find(|(code, _)| *code == space)
                .map(|(_, names)| *names)
        });
        let eight: Vec<&[u8]> = PRIMARY
            .iter()
            .flat_map(|(_, names)| names.iter().copied())
            .collect();
        let nonprimary = self
            .colorants
            .iter()
            .any(|colorant| !primary.unwrap_or(&eight).contains(&colorant.as_bytes()));
        let mut unknown = Vec::new();
        let ids: Vec<At> = self.tones.keys().copied().collect();
        for id in polled(&self.pass.cancel, ids) {
            let Some(tone) = self.tones.get(&id) else {
                continue;
            };
            let (lite, places) = (tone.lite, tone.places.clone());
            let mut keys = Vec::new();
            let mut transfer = None;
            match self.seen(lite.get(b"HalftoneType"), Want::ToneType) {
                Seen::Absent => keys.push("no /HalftoneType".to_string()),
                Seen::Bad(text) => keys.push(format!("/HalftoneType {text}")),
                Seen::Fine => {}
            }
            let named = self.present(lite.get(b"HalftoneName"));
            if named {
                keys.push("/HalftoneName".to_string());
            }
            if self.present(lite.get(b"TransferFunction")) {
                let verdicts: BTreeSet<Tf> = places
                    .iter()
                    .map(|pos| match pos {
                        Pos::Top => Tf::Bad,
                        Pos::Component(name) if name.as_bytes() == b"Default" => {
                            if nonprimary || broken {
                                Tf::Fine
                            } else if primary.is_some() {
                                Tf::Bad
                            } else {
                                Tf::Unknown
                            }
                        }
                        Pos::Component(name) => match primary {
                            Some(list) if list.contains(&name.as_bytes()) => Tf::Bad,
                            Some(_) => Tf::Fine,
                            None if eight.contains(&name.as_bytes()) => Tf::Unknown,
                            None => Tf::Fine,
                        },
                    })
                    .collect();
                match verdicts.last().copied().unwrap_or(Tf::Bad) {
                    Tf::Bad => {
                        keys.push("/TransferFunction".to_string());
                        let inks = self.tones.get(&id).map(|tone| {
                            let ours = |name: &Name| {
                                primary.is_some_and(|list| list.contains(&name.as_bytes()))
                            };
                            let own = polled(&self.pass.cancel, &tone.inks)
                                .filter(|(_, name)| ours(name));
                            own.cloned().collect()
                        });
                        transfer = Some((
                            verdicts.len() > 1,
                            places.contains(&Pos::Top),
                            inks.unwrap_or_default(),
                        ));
                    }
                    Tf::Unknown => unknown.push(id.0),
                    Tf::Fine => {}
                }
            }
            if !keys.is_empty() {
                self.candidate(HALFTONE, id.0, id.1, keys.join(", "));
                self.screens.push((id, named, transfer));
            }
        }
        unknown
    }

    /// An action and the `/Next` chain (a dictionary or an array; without recursion: a queue).
    fn action(&mut self, holder: usize, key: Path, value: &'a Lite) {
        let mut work = vec![(holder, key, value)];
        let mut beat = Beat::new(&self.pass.cancel);
        while let Some((holder, key, value)) = work.pop() {
            if beat.stop() {
                return;
            }
            let Some((holder, key, lite)) = self.at(holder, key, value) else {
                continue;
            };
            if !lite.dict() || !self.actions.insert((holder, key)) {
                continue;
            }
            if matches!(value, Lite::Ref(_)) {
                counted(self.pass.num(holder));
            }
            let text = match lite.get(b"S") {
                Some(Lite::Name(kind)) => format!("action /S /{}", named(kind.as_bytes())),
                _ => "action dictionary".to_string(),
            };
            self.candidate(ACTION, holder, key, text);
            let Some(next) = lite.get(b"Next") else {
                continue;
            };
            let next_key = self.pass.child(key, b"Next");
            match self.at(holder, next_key, next) {
                Some((list_holder, list_key, Lite::Array { items, .. })) => {
                    // An indirect list once: its items are places of their own.
                    if matches!(next, Lite::Ref(_)) && !self.maps.insert((3, list_holder)) {
                        continue;
                    }
                    crate::tally::add("next", items.len());
                    for (index, item) in items.iter().rev() {
                        work.push((list_holder, self.pass.item(list_key, *index), item));
                    }
                }
                Some(_) => work.push((holder, next_key, next)),
                None => {}
            }
        }
    }

    /// A page: `/PresSteps` (6.22).
    fn page(&mut self, holder: usize, key: Path, page: &'a Lite) {
        if !page.dict() || !self.pages.insert((holder, key)) {
            return;
        }
        if self.present(page.get(b"PresSteps")) {
            self.candidate(
                PRESENTATIONS,
                holder,
                key,
                "/PresSteps of a page".to_string(),
            );
        }
    }

    /// The `/JavaScript` tree in the catalog `/Names` with a non-empty `/Names` or `/Kids` (6.18,
    /// T15).
    fn javascript(&mut self, catalog: usize) {
        let Some(names) = self.pass.lite(catalog).get(b"Names") else {
            return;
        };
        let Some((holder, key, names)) = self.at(catalog, self.pass.child(ROOT, b"Names"), names)
        else {
            return;
        };
        let Some(tree) = names.get(b"JavaScript") else {
            return;
        };
        let Some((holder, key, root)) = self.at(holder, self.pass.child(key, b"JavaScript"), tree)
        else {
            return;
        };
        let full = [b"Names".as_slice(), b"Kids"].iter().any(|list| {
            matches!(
                root.get(list).and_then(|list| self.resolve(list)),
                Some(Lite::Array { len, .. }) if *len > 0
            )
        });
        if full {
            self.candidate(
                ACTION,
                holder,
                key,
                "non-empty /JavaScript tree in /Names".to_string(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    /// Past the room a path is cut, a short one is not; the length is added up first.
    #[test]
    fn paths_are_cut_past_the_budget() {
        use super::{Paths, ROOT, Seg};
        let mut paths = Paths::default();
        let mut enter = |up, key: &str| paths.enter(up, Seg::Key(ifpdf_model::Name::new(key)));
        let up = enter(ROOT, "K");
        let long = enter(up, &"n".repeat(90));
        let longer = enter(up, &"m".repeat(300));
        let short = enter(up, "s");
        let item = paths.enter(short, Seg::Index(10));
        let mut room = 100;
        assert_eq!(paths.text(long, &mut room), format!("K/{}", "n".repeat(90)));
        assert_eq!(room, 8);
        assert_eq!(
            paths.text(longer, &mut room),
            format!("K/{}…", "m".repeat(125))
        );
        assert_eq!(room, 8);
        assert_eq!(paths.text(item, &mut room), "K/s/10");
        assert_eq!((room, paths.text(short, &mut room)), (2, "K/s".to_string()));
    }

    /// The findings under one key of 1 MB: past the room of the texts each reads what it shows,
    /// and the key is measured once for the walk.
    #[test]
    fn a_refused_text_reads_what_it_shows() {
        use crate::tally::{counting, open, pages};
        const KEY: usize = 1 << 20;
        const STATES: usize = 300;
        let state = "<< /Type /ExtGState /TR /Identity >>";
        let mut bodies = pages("", 5, 1, "");
        bodies[2] = format!("<< /{} [{}] >>", "K".repeat(KEY), state.repeat(STATES));
        let doc = open(&bodies);
        let (keys, measured) = counting("measured", || {
            let facts = crate::facts::Facts::read(&doc, &crate::X4, &Default::default());
            let found = &facts.objects().found;
            found
                .iter()
                .filter_map(|found| found.key.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(keys.len(), STATES);
        let cut = format!("{}…", "K".repeat(super::NAME_SHOWN));
        let refused = keys.iter().filter(|key| **key == cut).count();
        // `K…/<index>`: 15 texts of over 1 MB go into 16 MB.
        assert_eq!(refused, STATES - (super::HELD_BYTES / KEY - 1));
        assert!((KEY..KEY + (STATES << 8)).contains(&measured), "{measured}");
    }

    use ifpdf_conform::{Options, Report};
    use ifpdf_model::Bytes;

    use super::PARSED;

    /// A PDF from the object bodies 1… in order of numbers.
    fn pdf(bodies: &[String]) -> Vec<u8> {
        let mut out = b"%PDF-1.6\n".to_vec();
        let mut offsets = Vec::new();
        for (index, body) in bodies.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes(),
        );
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                bodies.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    fn check(bytes: Vec<u8>) -> Report {
        crate::check_bytes(
            Bytes::from(bytes),
            &Options {
                part: Some(&crate::X4),
                limits: Default::default(),
            },
        )
        .unwrap()
    }

    #[test]
    fn shared_objects_parse_once() {
        // A common `/ExtGState` 7 of three forms, a `/BM` 11 of three ExtGStates, a component 15 of
        // three type 5 halftones under different colourants — the snapshot of each is parsed once,
        // one finding per object.
        let tone = "/HalftoneType 1 /Frequency 60 /Angle 0 /SpotFunction /Round";
        let form = |_| {
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /ExtGState 7 0 R >> \
             /Length 0 >>\nstream\n\nendstream"
                .to_string()
        };
        let mut bodies = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] \
             /Resources << /XObject << /F0 4 0 R /F1 5 0 R /F2 6 0 R >> >> >>"
                .to_string(),
        ];
        bodies.extend((0..3).map(form));
        bodies.push("<< /G0 8 0 R /G1 9 0 R /G2 10 0 R >>".to_string());
        for index in 0..3 {
            bodies.push(format!(
                "<< /Type /ExtGState /BM 11 0 R /HT {} 0 R >>",
                12 + index
            ));
        }
        bodies.push("/Foo".to_string());
        for colorant in ["Cyan", "Spot1", "Spot2"] {
            bodies.push(format!(
                "<< /HalftoneType 5 /Default << {tone} >> /{colorant} 15 0 R >>"
            ));
        }
        bodies.push(format!("<< {tone} /HalftoneName (x) >>"));
        PARSED.with(|parsed| parsed.borrow_mut().clear());
        let report = check(pdf(&bodies));
        let parsed = PARSED.with(|parsed| parsed.borrow().clone());
        for num in [7, 11, 15] {
            assert_eq!(parsed.get(&num), Some(&1), "{num}: {parsed:?}");
        }
        let on = |rule: &str| -> Vec<u32> {
            report
                .findings
                .iter()
                .filter(|f| f.rule == rule)
                .filter_map(|f| f.place.object.map(|id| id.num))
                .collect()
        };
        assert_eq!(on(super::BLEND), vec![8, 9, 10], "{:#?}", report.findings);
        assert_eq!(on(super::HALFTONE), vec![15], "{:#?}", report.findings);
    }
}
