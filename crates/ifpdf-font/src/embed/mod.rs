//! Font embedding: the substitution the engine draws with is written into the document: a subset of
//! the same file (`Program::substitute`), the glyphs are the render's choice (`Fonts::pick_glyph`),
//! the widths are those with which the render places the next character. The form is a symbolic
//! TrueType with one `cmap` subtable (3,0) (T1). Part 1 is simple fonts; part 2 is CID fonts: Type0
//! with a non-embedded descendant becomes CIDFontType2 with a `CIDToGIDMap` and a PDFE CJK Sans
//! subset (T13).
//!
//! The preparation works on `&Document` ([`prepare`]), the write is one transaction
//! ([`Prepared::apply`] in `Document::batch`); on an error the document stays as it was.

mod budget;
mod cid;
mod dict;
mod scan;
mod sfnt;
mod type1;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write as _;
use std::sync::Arc;

use ifpdf_content::{FontKind, Substitute};
use ifpdf_freetype::Library;
use ifpdf_model::{Batch, Bytes, Dict, Document, Name, ObjId, Object, Put, Step, StreamData};
use sha2::{Digest, Sha256};

use crate::info::Memo;
use crate::select::{SYMBOLIC_NAMES, Selector};
use crate::{Fonts, Refusal, cjk, fontmap, key_of};

use budget::Budget;
use dict::Form;
use scan::At;
pub use scan::UnshownStates;
use sfnt::Slot;

/// The substitution font is not available for embedding (a warning with `Keep`, an error with
/// `Fail`).
pub const UNAVAILABLE: &str = "transform.embed_unavailable";
/// An embedding limit.
pub const LIMIT: &str = "transform.embed_limit";
/// The part cannot do it yet (until part 2, CID fonts; it is not issued after it).
pub const NOT_READY: &str = "transform.embed_not_ready";
/// A refusal of the document model on read or write (not an embedding rule).
pub const PDF: &str = "transform.embed_pdf";

/// The 14 standard fonts (ISO 32000-2 §9.6.2.2): `never` of the gs mode (`V`, note 11).
pub const STANDARD_14: [&[u8]; 14] = [
    b"Times-Roman",
    b"Times-Bold",
    b"Times-Italic",
    b"Times-BoldItalic",
    b"Helvetica",
    b"Helvetica-Bold",
    b"Helvetica-Oblique",
    b"Helvetica-BoldOblique",
    b"Courier",
    b"Courier-Bold",
    b"Courier-Oblique",
    b"Courier-BoldOblique",
    b"Symbol",
    b"ZapfDingbats",
];

/// What to do with what cannot be embedded (T10): leave it non-embedded with a warning, or refuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    Keep,
    Fail,
}

/// An embedding order. There are no defaults (decision 2026-12-02).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Embed {
    /// The `BaseFont` values without a tag that are not embedded (T15).
    pub never: Vec<Vec<u8>>,
    pub unavailable: Unavailable,
    /// Whole programs of simple fonts instead of subsets (`-dSubsetFonts=false`): all glyphs
    /// under their numbers, no tag. A CID font stays a subset, as in gs. Over [`Limits::bytes`]
    /// all are subsets ([`Report::whole`]).
    pub whole: bool,
    /// [`Embed::with_unshown`].
    unshown: bool,
}

impl Embed {
    /// Subsets: [`Embed::whole`] is false.
    pub fn new(never: Vec<Vec<u8>>, unavailable: Unavailable) -> Self {
        Self {
            never,
            unavailable,
            whole: false,
            unshown: false,
        }
    }

    pub fn with_whole(self, whole: bool) -> Self {
        Self { whole, ..self }
    }

    /// Also the fonts of what the pages do not show: the content of the layers that are off and the
    /// states of the printed annotations that are not in effect. Shown text gets what it gets without
    /// this: its glyphs stay, and a font that the hidden codes alone keep out is embedded for the
    /// shown ones. Hidden content that cannot be read adds nothing and is no error.
    pub fn with_unshown(self, unshown: bool) -> Self {
        Self { unshown, ..self }
    }

    /// The text of the warning [`LIMIT`] of a run with this order: whole programs were asked for,
    /// subsets are written.
    pub fn whole_refused(&self, report: &Report, limits: &Limits) -> Option<String> {
        (self.whole && !report.whole).then(|| {
            format!(
                "whole font programs over {} bytes: subsets written",
                limits.bytes
            )
        })
    }
}

/// The embedding limits (`Default` is a safety limit, not behaviour).
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// The limits of `Fonts::new` for one target.
    pub font: crate::Limits,
    /// The limits of an interpreter pass. `held` also bounds what one embedding keeps of the fonts of
    /// the document: the fonts found, their codes, the copies of their dictionaries. For that it is
    /// 512 bytes more for each byte of the sources of the document, at most 2^31 more.
    pub content: ifpdf_content::Limits,
    /// The sum of bytes of new programs and of the `CIDToGIDMap` and `CIDSet` streams (for `CIDSet`
    /// with a margin: it is counted at every CID target).
    pub bytes: u64,
    /// The lever of test (a) '`hmtx` of the source': none.
    #[doc(hidden)]
    pub keep_hmtx: bool,
    /// The lever of test (a) for CID: a control of the cause of the temporary class 'subset
    /// autohinter without byte code': the whole substitution file is written to the output, the
    /// `CIDToGIDMap` holds the source glyphs. It goes away together with the class, when
    /// `ifpdf-font` loads a CID TrueType the same way as a simple TrueType.
    ///
    #[doc(hidden)]
    pub whole_cid: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            font: crate::Limits::default(),
            content: ifpdf_content::Limits::default(),
            bytes: 64 << 20,
            keep_hmtx: false,
            whole_cid: false,
        }
    }
}

/// The substitution class of a target (`ifpdf_content::Substitute`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Named,
    Alias,
    Flags,
    Cjk,
    /// Symbol or ZapfDingbats: a Type 1 program.
    Symbolic,
}

/// Why the font was left non-embedded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// In `never` (not a warning).
    Never,
    /// `Substitute::Refused`.
    Symbol,
    /// A non-embedded MMType1: there is no substitution.
    MmType1,
    /// A Type0 CMap refusal.
    Cmap,
    /// CJK `Identity-V` without a substitution.
    Vertical,
    /// A `subsetter` or FreeType failure on the subset.
    Subset(String),
    /// Width fitting.
    Fit,
    /// Another refusal of `Fonts::program`.
    Refusal(String),
}

impl Reason {
    /// The name of the reason in the text of the warning and the error.
    pub fn code(&self) -> &'static str {
        match self {
            Reason::Never => "never",
            Reason::Symbol => "symbol",
            Reason::MmType1 => "mmtype1",
            Reason::Cmap => "cmap",
            Reason::Vertical => "vertical",
            Reason::Subset(_) => "subset",
            Reason::Fit => "fit",
            Reason::Refusal(_) => "refusal",
        }
    }
}

/// An embedded font.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Embedded {
    /// The font dictionary number: `None` for a direct dictionary in [`Prepared::report`], the number
    /// of its new object in the report of [`run`].
    pub font: Option<ObjId>,
    /// The `BaseFont` of the input for the text.
    pub name: String,
    pub class: Class,
    /// A symbolic font under a Latin substitution by flags (T10).
    pub symbolic: bool,
    /// The program stream: `None` in [`Prepared::report`], a number in the report of [`run`].
    pub program: Option<ObjId>,
    pub glyphs: usize,
    pub bytes: usize,
    /// The used codes that the render draws as a visible `.notdef` (T2): a violation from the
    /// input.
    pub notdef: Vec<u8>,
    /// The used codes without a substitution glyph: an empty glyph (T2).
    pub empty: Vec<u8>,
    /// A CID font: the used CIDs without a substitution glyph: an empty glyph (T2).
    pub empty_cids: Vec<u32>,
    /// `/AcroForm /DR` refers to the font too, or holds it.
    pub acroform: bool,
}

/// Left non-embedded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The dictionary number; a direct dictionary is `None`.
    pub font: Option<ObjId>,
    /// The `BaseFont` for the text.
    pub name: String,
    pub reason: Reason,
}

/// The embedding report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub embedded: Vec<Embedded>,
    pub kept: Vec<Kept>,
    /// The programs of simple fonts are whole ([`Embed::whole`]): false with this order when they
    /// are over [`Limits::bytes`].
    pub whole: bool,
    /// Programs after merging identical ones (T16).
    pub programs: usize,
    /// Indirect objects that became unreachable (T14); the parts of a direct font dictionary that
    /// nothing else refers to are not counted.
    pub unreachable: usize,
}

/// An embedding refusal: the code, the text, the font numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub text: String,
    pub fonts: Vec<ObjId>,
}

impl Error {
    fn new(code: &'static str, text: impl Into<String>, fonts: Vec<ObjId>) -> Self {
        Self {
            code,
            text: text.into(),
            fonts,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.text)
    }
}

impl std::error::Error for Error {}

fn model_error(e: &ifpdf_model::Error) -> Error {
    let code = if e.kind == ifpdf_model::ErrorKind::Limit {
        LIMIT
    } else {
        PDF
    };
    Error::new(code, e.to_string(), Vec::new())
}

fn refusal_error(r: &Refusal, font: Option<ObjId>) -> Option<Error> {
    match r {
        Refusal::Limit { .. } => Some(Error::new(LIMIT, r.to_string(), font.into_iter().collect())),
        Refusal::Pdf(e) => Some(model_error(e)),
        _ => None,
    }
}

/// [`Fonts`] for one target or round, with the memo of the plan: the memo goes back when they are
/// dropped, on every way out.
struct Lent<'m, 'd, 'l> {
    fonts: Fonts<'d, 'l>,
    memo: &'m mut Memo,
}

impl<'m, 'd, 'l> Lent<'m, 'd, 'l> {
    fn new(
        doc: &'d Document,
        library: &'l Library,
        limits: &crate::Limits,
        memo: &'m mut Memo,
        font: Option<ObjId>,
    ) -> Result<Self, Error> {
        let fonts = Self::fresh(doc, library, limits, memo, font)?;
        Ok(Lent { fonts, memo })
    }

    fn fresh(
        doc: &'d Document,
        library: &'l Library,
        limits: &crate::Limits,
        memo: &mut Memo,
        font: Option<ObjId>,
    ) -> Result<Fonts<'d, 'l>, Error> {
        let mut fonts = Fonts::new(doc, library, limits).map_err(|r| {
            refusal_error(&r, font)
                .unwrap_or_else(|| Error::new(PDF, r.to_string(), font.into_iter().collect()))
        })?;
        fonts.memo = std::mem::take(memo);
        Ok(fonts)
    }

    /// Fresh fonts with the same memo.
    fn renew(&mut self, font: Option<ObjId>) -> Result<(), Error> {
        self.give_back();
        let (doc, library) = (self.fonts.doc, self.fonts.library);
        self.fonts = Self::fresh(doc, library, &self.fonts.limits, self.memo, font)?;
        Ok(())
    }

    fn give_back(&mut self) {
        *self.memo = std::mem::take(&mut self.fonts.memo);
        self.memo.settle(self.fonts.limits.held);
    }
}

impl Drop for Lent<'_, '_, '_> {
    fn drop(&mut self) {
        self.give_back();
    }
}

impl<'d, 'l> std::ops::Deref for Lent<'_, 'd, 'l> {
    type Target = Fonts<'d, 'l>;
    fn deref(&self) -> &Self::Target {
        &self.fonts
    }
}

impl std::ops::DerefMut for Lent<'_, '_, '_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.fonts
    }
}

/// The target's descriptor.
#[derive(Clone, Debug)]
enum Desc {
    /// A direct dictionary in the font dictionary.
    Inline(Dict),
    /// An edit in place (T7): the descriptor number in `Prepared::in_place`.
    Shared(ObjId),
    /// A copy or a new one.
    Own(Dict),
    /// That of a CIDFont in place ([`Place::Same`]) which an earlier plan writes.
    Written,
}

/// Where the target's CIDFont is written (T13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// Under the same number: all references to it are targets with the same program and map.
    Same(ObjId),
    /// A direct dictionary in `DescendantFonts` of the Type0 dictionary.
    Inline,
    /// A new object: the previous one is referenced by others too (T7 for descendants).
    Copy,
}

/// The CID part of the plan: the descendant, `CIDToGIDMap`, `CIDSet` (numbers of `Streams`).
#[derive(Clone, Debug)]
struct CidPlan {
    place: Place,
    dict: Dict,
    gid_map: usize,
    cid_set: Option<usize>,
}

#[derive(Clone, Debug)]
struct Plan {
    at: At,
    dict: Dict,
    desc: Desc,
    tounicode: Option<usize>,
    program: usize,
    cid: Option<CidPlan>,
    /// The content of the `/Widths` that the embedding made: the array is in `Prepared::widths`, the
    /// dictionary has null at its place.
    widths: Option<[u8; 32]>,
}

/// The made `/Widths` that two or more dictionaries of the output hold: each is one object. Equal
/// direct dictionaries become one, so they count once.
fn shared_widths(plans: &[Plan]) -> BTreeSet<[u8; 32]> {
    let mut first: BTreeMap<[u8; 32], (Option<ObjId>, [u8; 32])> = BTreeMap::new();
    let mut shared = BTreeSet::new();
    for plan in plans {
        let Some(widths) = plan.widths else { continue };
        let owner = (
            plan.at.id(),
            match plan.at {
                At::Object(_) => widths,
                At::Direct(..) => {
                    let mut all = Vec::new();
                    encode_dict(&plan.dict, &mut all);
                    match &plan.desc {
                        Desc::Inline(d) => encode_dict(d, &mut all),
                        Desc::Shared(id) => encode(&Object::Ref(*id), &mut all),
                        Desc::Own(d) => {
                            all.push(b'o');
                            encode_dict(d, &mut all);
                        }
                        Desc::Written => {}
                    }
                    all.extend(format!("{} {:?}", plan.program, plan.tounicode).into_bytes());
                    Sha256::digest(all).into()
                }
            },
        );
        if *first.entry(widths).or_insert(owner) != owner {
            shared.insert(widths);
        }
    }
    shared
}

/// A descriptor edited in place: the dictionary, the program, `CIDSet` (a number of `Streams`).
#[derive(Clone, Debug)]
struct Edit {
    dict: Dict,
    program: usize,
    cid_set: Option<usize>,
}

/// The new streams beside the programs, each content once: the compressed bytes by number, the
/// numbers by the SHA-256 of the bytes before the compression.
#[derive(Clone, Debug, Default)]
struct Streams {
    data: Vec<Vec<u8>>,
    by_digest: BTreeMap<[u8; 32], usize>,
}

impl Streams {
    fn put(
        &mut self,
        bytes: &[u8],
        budget: &mut Budget,
        font: Option<ObjId>,
    ) -> Result<usize, Error> {
        let digest = Sha256::digest(bytes).into();
        if let Some(&number) = self.by_digest.get(&digest) {
            return Ok(number);
        }
        let data = flate(bytes)?;
        budget.charge(data.len(), font)?;
        self.data.push(data);
        self.by_digest.insert(digest, self.data.len() - 1);
        Ok(self.data.len() - 1)
    }
}

/// The objects `apply` has added, for the second user of an equal one.
struct Added<'b, 'd> {
    batch: &'b mut Batch<'d>,
    streams: Vec<Vec<u8>>,
    /// The objects of `streams`, added at the first use.
    ids: BTreeMap<usize, ObjId>,
    /// The other objects by the SHA-256 of their content.
    objects: BTreeMap<[u8; 32], ObjId>,
}

impl Added<'_, '_> {
    fn stream(&mut self, number: usize) -> Result<Object, ifpdf_model::Error> {
        if let Some(id) = self.ids.get(&number) {
            return Ok(Object::Ref(*id));
        }
        let data = self.streams.get_mut(number).map(std::mem::take);
        let id = self
            .batch
            .add(stream(data.unwrap_or_default(), Vec::new())?)?;
        self.ids.insert(number, id);
        Ok(Object::Ref(id))
    }

    fn object(&mut self, object: Object) -> Result<ObjId, ifpdf_model::Error> {
        let digest = content(&object);
        if let Some(id) = self.objects.get(&digest) {
            return Ok(*id);
        }
        let id = self.batch.add(Put::Object(object))?;
        self.objects.insert(digest, id);
        Ok(id)
    }

    /// A descriptor with the program and `CIDSet` — to the write.
    fn filled(
        &mut self,
        mut d: Dict,
        (key, file): (&'static [u8], ObjId),
        cid_set: Option<usize>,
    ) -> Result<Dict, ifpdf_model::Error> {
        d.insert(Name::new(key.to_vec()), Object::Ref(file));
        if let Some(set) = cid_set {
            d.insert(Name::new(b"CIDSet".to_vec()), self.stream(set)?);
        }
        Ok(d)
    }
}

/// The SHA-256 of an object's content, every name, string and number as written.
fn content(object: &Object) -> [u8; 32] {
    let mut all = Vec::new();
    encode(object, &mut all);
    Sha256::digest(all).into()
}

/// Bytes that two objects share only when they are equal: a letter of the kind, the length of what
/// has one, the value. The `Debug` text would do, but takes a third of the time of 1,500 fonts.
fn encode(object: &Object, all: &mut Vec<u8>) {
    let mut sized = |kind: u8, bytes: &[u8]| {
        all.push(kind);
        all.extend(bytes.len().to_le_bytes());
        all.extend(bytes);
    };
    match object {
        Object::Null => all.push(b'0'),
        Object::Bool(value) => all.extend([b'b', u8::from(*value)]),
        Object::Int(value) => sized(b'i', &value.to_le_bytes()),
        Object::Real(value) => sized(b'r', value.lexeme()),
        Object::Str(bytes) => sized(b's', bytes),
        Object::Name(name) => sized(b'n', name.as_bytes()),
        Object::Array(items) => {
            all.push(b'a');
            all.extend(items.len().to_le_bytes());
            items.iter().for_each(|item| encode(item, all));
        }
        Object::Dict(dict) => encode_dict(dict, all),
        Object::Ref(id) => {
            all.push(b'R');
            all.extend(id.num.to_le_bytes());
            all.extend(id.r#gen.to_le_bytes());
        }
    }
}

/// [`encode`] of a dictionary.
fn encode_dict(dict: &Dict, all: &mut Vec<u8>) {
    all.push(b'd');
    all.extend(dict.len().to_le_bytes());
    for (key, value) in dict.iter() {
        all.extend(key.as_bytes().len().to_le_bytes());
        all.extend(key.as_bytes());
        encode(value, all);
    }
}

/// Put a reference to `id` in the place `path` inside `object`; `None` — no such place.
fn refer(object: &mut Object, path: &[Step], id: ObjId) -> Option<()> {
    let Some((step, rest)) = path.split_first() else {
        *object = Object::Ref(id);
        return Some(());
    };
    match (step, object) {
        (Step::Key(key), Object::Dict(dict)) => refer_in(dict, key.name(), rest, id),
        (Step::Index(index), Object::Array(items)) => refer(items.get_mut(*index)?, rest, id),
        _ => None,
    }
}

/// [`refer`] under the key `key` of a dictionary. The value is taken out for the edit, so a holder
/// of many direct fonts is not copied for each of them.
fn refer_in(dict: &mut Dict, key: &Name, rest: &[Step], id: ObjId) -> Option<()> {
    dict.get(key.as_bytes())?;
    let mut value = dict.insert(key.clone(), Object::Null)?;
    let done = refer(&mut value, rest, id);
    dict.insert(key.clone(), value);
    done
}

/// The reference to the new font dictionary `id` in its holder: an object or the dictionary of a
/// stream.
fn refer_from(put: &mut Put, path: &[Step], id: ObjId) -> Result<(), ifpdf_model::Error> {
    match (put, path) {
        (Put::Object(object), _) => refer(object, path, id),
        (Put::Stream { dict, .. }, [Step::Key(key), rest @ ..]) => {
            refer_in(dict, key.name(), rest, id)
        }
        _ => None,
    }
    .ok_or_else(|| ifpdf_model::Error::new(ifpdf_model::ErrorKind::Malformed, "no direct font"))
}

/// A program before the write: the compressed bytes, its key in the descriptor, `/Length1` and the
/// other entries of its stream.
#[derive(Clone, Debug)]
struct Written {
    data: Vec<u8>,
    key: &'static [u8],
    lengths: Vec<(Name, Object)>,
}

/// The embedding plan before the write.
#[derive(Clone, Debug)]
pub struct Prepared {
    report: Report,
    programs: Vec<Written>,
    streams: Vec<Vec<u8>>,
    in_place: BTreeMap<ObjId, Edit>,
    /// The made `/Widths` by their content.
    widths: BTreeMap<[u8; 32], Object>,
    /// One for each font of `report.embedded`, in its order.
    plans: Vec<Plan>,
}

fn flate(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(data)
        .and_then(|()| z.finish())
        .map_err(|e| Error::new(PDF, format!("compression: {e}"), Vec::new()))
}

fn stream(data: Vec<u8>, extra: Vec<(Name, Object)>) -> Result<Put, ifpdf_model::Error> {
    let mut pairs = vec![(
        Name::new(b"Filter".to_vec()),
        Object::Name(Name::new(b"FlateDecode".to_vec())),
    )];
    pairs.extend(extra);
    let dict = Dict::from_pairs(pairs)?;
    let bytes = Bytes::from(data);
    let len = bytes.len();
    Ok(Put::Stream {
        dict,
        data: StreamData::Encoded(bytes.slice(0..len)),
    })
}

impl Prepared {
    /// The plan before the write: the program numbers are `None`.
    pub fn report(&self) -> &Report {
        &self.report
    }

    /// Writing the plan in the caller's single transaction (`Document::batch`).
    pub fn apply(self, batch: &mut Batch<'_>) -> Result<Report, ifpdf_model::Error> {
        let Prepared {
            mut report,
            programs,
            streams,
            in_place,
            widths: mut arrays,
            plans,
        } = self;
        let shared = shared_widths(&plans);
        let mut ids = Vec::new();
        for program in programs {
            let id = batch.add(stream(program.data, program.lengths)?)?;
            ids.push((program.key, id));
        }
        let mut added = Added {
            batch,
            streams,
            ids: BTreeMap::new(),
            objects: BTreeMap::new(),
        };
        let file = |p: usize| -> Result<(&'static [u8], ObjId), ifpdf_model::Error> {
            ids.get(p).copied().ok_or_else(|| {
                ifpdf_model::Error::new(ifpdf_model::ErrorKind::Malformed, "no program")
            })
        };
        let key = |k: &[u8]| Name::new(k.to_vec());
        for (id, edit) in in_place {
            let d = added.filled(edit.dict, file(edit.program)?, edit.cid_set)?;
            added.batch.put(id, Put::Object(Object::Dict(d)))?;
        }
        // The places of the direct fonts, by holder: each holder is edited once.
        let mut direct: BTreeMap<ObjId, Vec<(Vec<Step>, ObjId)>> = BTreeMap::new();
        for (plan, embedded) in plans.into_iter().zip(&mut report.embedded) {
            let mut dict = plan.dict;
            let cid_set = plan.cid.as_ref().and_then(|c| c.cid_set);
            let desc = match plan.desc {
                Desc::Inline(d) => Some(Object::Dict(added.filled(
                    d,
                    file(plan.program)?,
                    cid_set,
                )?)),
                Desc::Shared(id) => Some(Object::Ref(id)),
                Desc::Own(d) => {
                    let d = added.filled(d, file(plan.program)?, cid_set)?;
                    Some(Object::Ref(added.object(Object::Dict(d))?))
                }
                // A shared descendant in place (T7) of targets with one key is one: the descendant,
                // its descriptor and `CIDToGIDMap` are written once.
                Desc::Written => None,
            };
            if let Some(desc) = desc {
                match plan.cid {
                    None => {
                        dict.insert(key(b"FontDescriptor"), desc);
                    }
                    Some(c) => {
                        let mut child = c.dict;
                        child.insert(key(b"FontDescriptor"), desc);
                        child.insert(key(b"CIDToGIDMap"), added.stream(c.gid_map)?);
                        let child = Object::Dict(child);
                        match c.place {
                            Place::Same(id) => added.batch.put(id, Put::Object(child))?,
                            Place::Inline => {
                                dict.insert(key(b"DescendantFonts"), Object::Array(vec![child]));
                            }
                            Place::Copy => {
                                let id = added.object(child)?;
                                dict.insert(
                                    key(b"DescendantFonts"),
                                    Object::Array(vec![Object::Ref(id)]),
                                );
                            }
                        }
                    }
                }
            }
            if let Some(cmap) = plan.tounicode {
                dict.insert(key(b"ToUnicode"), added.stream(cmap)?);
            }
            if let Some(digest) = plan.widths
                && let Some(widths) = arrays.get_mut(&digest)
            {
                if shared.contains(&digest) && widths.as_ref_id().is_none() {
                    let array = std::mem::replace(widths, Object::Null);
                    *widths = Object::Ref(added.object(array)?);
                }
                dict.insert(key(b"Widths"), widths.clone());
            }
            let dict = Object::Dict(dict);
            let id = match &plan.at {
                At::Object(id) => {
                    added.batch.put(*id, Put::Object(dict))?;
                    *id
                }
                // Equal finished dictionaries are one object.
                At::Direct(holder, path) => {
                    let id = added.object(dict)?;
                    direct.entry(*holder).or_default().push((path.clone(), id));
                    id
                }
            };
            embedded.font = Some(id);
            embedded.program = ids.get(plan.program).map(|(_, id)| *id);
        }
        for (holder, places) in direct {
            added.batch.edit(holder, |put| {
                places
                    .iter()
                    .try_for_each(|(path, id)| refer_from(put, path, *id))
            })?;
        }
        Ok(report)
    }
}

/// Embed: [`prepare`] and [`Prepared::apply`] in one transaction.
pub fn run(doc: &mut Document, embed: &Embed, limits: &Limits) -> Result<Report, Error> {
    let prepared = prepare(doc, embed, limits)?;
    doc.batch(|b| prepared.apply(b))
        .map_err(|e| model_error(&e))
}

/// The character of a glyph name of Symbol or ZapfDingbats.
fn character(name: &[u8]) -> Option<u32> {
    let one = ifpdf_content::agl::dingbat(name).or_else(|| {
        match ifpdf_content::agl::text(name)?.as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    })?;
    Some(u32::from(one))
}

/// The `BaseFont` of the dictionary.
fn base_font(dict: Option<&Dict>) -> Vec<u8> {
    dict.and_then(|d| d.get(b"BaseFont"))
        .and_then(Object::as_name)
        .map(<[u8]>::to_vec)
        .unwrap_or_default()
}

/// The name without the subset tag.
fn untagged(name: &[u8]) -> &[u8] {
    if ifpdf_content::substitute::subset_prefix(name) {
        name.get(7..).unwrap_or(name)
    } else {
        name
    }
}

fn text(name: &[u8]) -> String {
    crate::escape(&Name::new(name.to_vec()))
}

/// The tag: six letters from SHA-256 (§9.9.2), a collision — a repeat of the hash with the attempt
/// number (T5).
fn tag_of(digest: &[u8], taken: &BTreeSet<[u8; 6]>) -> [u8; 6] {
    let letters = |d: &[u8]| -> [u8; 6] {
        let mut t = [b'A'; 6];
        for (slot, byte) in t.iter_mut().zip(d) {
            *slot = b'A' + byte % 26;
        }
        t
    };
    let mut tag = letters(digest);
    let mut counter = 0u32;
    while taken.contains(&tag) {
        counter += 1;
        let mut again = Sha256::new();
        again.update(digest);
        again.update(counter.to_be_bytes());
        tag = letters(&again.finalize());
    }
    tag
}

/// The assembled program after merging identical ones (T16): the bytes, the glyphs, the PostScript
/// name for `BaseFont` (T5) and SHA-256 (the tag).
struct Merged {
    bytes: Vec<u8>,
    glyphs: usize,
    postscript: Vec<u8>,
    form: Form,
    /// All glyphs of the substitute: no tag (ISO 32000-2 §9.9.2).
    whole: bool,
    digest: [u8; 32],
}

impl Merged {
    fn new(one: sfnt::Built, form: Form, postscript: Vec<u8>, whole: bool) -> Self {
        Self {
            whole,
            digest: Sha256::digest(&one.bytes).into(),
            bytes: one.bytes,
            glyphs: one.glyphs,
            postscript,
            form,
        }
    }
}

/// The count of [`Limits::bytes`].
struct Total {
    bytes: u64,
    limit: u64,
    over: bool,
}

impl Total {
    fn new(limits: &Limits) -> Self {
        Self {
            bytes: 0,
            limit: limits.bytes,
            over: false,
        }
    }

    fn add(&mut self, bytes: Option<u64>, font: Option<ObjId>) -> Result<(), Error> {
        self.bytes = self.bytes.saturating_add(bytes.unwrap_or(u64::MAX));
        self.over = self.bytes > self.limit;
        if self.over {
            return Err(Error::new(
                LIMIT,
                format!("limit of bytes of new programs: {}", self.limit),
                font.into_iter().collect(),
            ));
        }
        Ok(())
    }
}

/// The Type0 descendant of a target.
#[derive(Clone, Debug)]
enum Child {
    /// Indirect: the number.
    Object(ObjId),
    /// Direct in the direct `DescendantFonts`.
    Inline,
    /// Direct in an indirect array, the object of this number, which others may refer to.
    Loose(ObjId),
}

/// The bytes of an entry of a map by code or CID.
const ENTRY: usize = 24;

/// The characters of a made `/ToUnicode` of a simple font, by code.
type Characters = BTreeMap<u8, u32>;

/// The [`Characters`] of a plan, each content once: the key is the content itself.
#[derive(Default)]
struct Maps(BTreeSet<Arc<Characters>>);

impl Maps {
    /// What the table takes for a content beside its entries: the reference, in a node that may be half
    /// empty, the two counts and the root of the map.
    const RECORD: usize = 64;

    /// The kept map that is equal to `map`; a new one is charged for `font`.
    fn keep(
        &mut self,
        map: Characters,
        budget: &mut Budget,
        font: Option<ObjId>,
    ) -> Result<Arc<Characters>, Error> {
        if let Some(known) = self.0.get(&map) {
            return Ok(known.clone());
        }
        budget.charge(Self::RECORD + ENTRY * map.len(), font)?;
        let new = Arc::new(map);
        self.0.insert(new.clone());
        Ok(new)
    }
}

/// What is edited in a target: a simple font or a Type0 with a descendant.
enum Kind {
    /// `/Widths` by T3, the content of the made array (`None` — not touched), and `ToUnicode` by T6.
    Simple {
        widths: Option<[u8; 32]>,
        tounicode: Option<Arc<Characters>>,
    },
    /// The descendant, the CID → program glyph map, `ToUnicode` (uncompressed) by T6.
    Cid {
        child: Child,
        map: BTreeMap<u32, u16>,
        tounicode: Option<Vec<u8>>,
    },
}

/// A target ready for embedding; the program is a number in the list of merged ones.
struct Ready<'a> {
    at: &'a At,
    source: &'a Dict,
    name: Vec<u8>,
    class: Class,
    symbolic: bool,
    file: &'static str,
    facts: sfnt::Facts,
    program: usize,
    kind: Kind,
    notdef: Vec<u8>,
    empty: Vec<u8>,
    empty_cids: Vec<u32>,
}

impl Ready<'_> {
    /// What it is charged: the dictionary is borrowed; the array of the widths and the characters of a
    /// simple font are paid for themselves.
    fn bytes(&self) -> usize {
        let kind = match &self.kind {
            Kind::Simple { .. } => 0,
            Kind::Cid { map, tounicode, .. } => {
                ENTRY * map.len() + tounicode.as_ref().map_or(0, Vec::len)
            }
        };
        let lists = self.notdef.len() + self.empty.len() + 4 * self.empty_cids.len();
        size_of::<Self>() + self.name.len() + kind + lists
    }
}

/// A program into the list of merged ones (T16): identical bytes — one program; a new one — into
/// the count of the `bytes` limit.
fn merge(
    built: &mut Vec<Merged>,
    by_digest: &mut BTreeMap<[u8; 32], usize>,
    total: &mut Total,
    id: Option<ObjId>,
    one: Merged,
) -> Result<usize, Error> {
    if let Some(&index) = by_digest.get(&one.digest) {
        return Ok(index);
    }
    total.add(Some(one.bytes.len() as u64), id)?;
    by_digest.insert(one.digest, built.len());
    built.push(one);
    Ok(built.len() - 1)
}

/// The dictionary of object `id` of the document.
fn dict_of(doc: &Document, id: ObjId) -> Result<scan::Lies<'static>, Error> {
    let parsed = doc
        .get(id)
        .map_err(|e| model_error(&e))?
        .ok_or_else(|| Error::new(PDF, "no font dictionary", vec![id]))?;
    match &parsed.body {
        ifpdf_model::Body::Object(Object::Dict(_)) => Ok(scan::Lies::There(parsed)),
        _ => Err(Error::new(
            PDF,
            "font dictionary is not a dictionary (a stream)",
            vec![id],
        )),
    }
}

/// The dictionary of the target at `at`, `seen` by the pass. A target without a dictionary of its
/// own (a stream that the render reads as a stream dictionary) is an error: its dictionary cannot be
/// edited.
fn source_of<'a>(at: &At, seen: &'a scan::Seen) -> Result<&'a Dict, Error> {
    let value = &seen.font.value;
    let id = || at.id().into_iter().collect();
    if value.stream().is_some() {
        let text = "font dictionary is not a dictionary (a stream)";
        return Err(Error::new(PDF, text, id()));
    }
    value
        .dict()
        .ok_or_else(|| Error::new(PDF, "no font dictionary", id()))
}

/// The Type0 descendant (the first element of `DescendantFonts`), or a refusal.
fn descendant(doc: &Document, type0: &Dict) -> Result<Child, Reason> {
    let bad = |why: &str| Err(Reason::Refusal(why.into()));
    let (array, holder) = match type0.get(b"DescendantFonts") {
        Some(o @ Object::Array(_)) => (Some(scan::Lies::Here(o)), None),
        Some(o @ Object::Ref(id)) => (scan::resolve(doc, o), Some(*id)),
        _ => return bad("no DescendantFonts"),
    };
    let Some(Object::Array(array)) = array.as_ref().and_then(scan::Lies::object) else {
        return bad("DescendantFonts is not an array");
    };
    match (array.first(), holder) {
        (Some(Object::Ref(c)), _) => Ok(Child::Object(*c)),
        (Some(Object::Dict(_)), None) => Ok(Child::Inline),
        (Some(Object::Dict(_)), Some(id)) => Ok(Child::Loose(id)),
        _ => bad("DescendantFonts without a CIDFont"),
    }
}

/// The first element of an array, if it is a dictionary.
fn first_dict(array: Option<&Object>) -> Option<&Dict> {
    match array {
        Some(Object::Array(items)) => items.first()?.as_dict(),
        _ => None,
    }
}

/// The previous `/Flags` of a descriptor: the value by reference, the integer part of a fraction (as
/// `info.rs`).
fn old_flags(doc: &Document, descriptor: Option<&Dict>) -> Option<i64> {
    let flags = scan::resolve(doc, descriptor?.get(b"Flags")?)?;
    match flags.object()? {
        Object::Int(i) => Some(*i),
        Object::Real(r) => Some(r.value() as i64),
        _ => None,
    }
}

/// The one key in `keys` that all owners of `id` have; `None`: they have more, or one has none. It is
/// found once for each `id` and kept in `known`.
fn common<K: Copy + PartialEq>(
    graph: &scan::Graph,
    keys: &BTreeMap<ObjId, K>,
    known: &mut BTreeMap<ObjId, Option<K>>,
    id: ObjId,
) -> Option<K> {
    *known.entry(id).or_insert_with(|| {
        let mut owners = graph.parents.get(&id)?.iter().map(|owner| {
            #[cfg(test)]
            crate::steps::add(crate::steps::Step::Owners, 1);
            keys.get(owner).copied()
        });
        let first = owners.next()??;
        owners.all(|key| key == Some(first)).then_some(first)
    })
}

/// The embedding plan on `&Document` (T8: the targets come from an interpreter pass).
/// Whole programs over [`Limits::bytes`] give way to subsets for all fonts ([`Report::whole`]).
pub fn prepare(doc: &Document, embed: &Embed, limits: &Limits) -> Result<Prepared, Error> {
    prepare_within(doc, embed, limits, Budget::of(doc, limits))
}

/// [`prepare`] with `budget` for what is kept of the fonts of the document.
fn prepare_within(
    doc: &Document,
    embed: &Embed,
    limits: &Limits,
    mut budget: Budget,
) -> Result<Prepared, Error> {
    let (shown, all, hidden) = scan::pass(doc, &limits.content, embed.unshown, &mut budget)?;
    let mut scans = (all, scan::walk(doc)?, scan::acroform(doc));
    let Some(shown) = shown else {
        return fitting(doc, &scans, embed, limits, budget);
    };
    if let Ok(prepared) = fitting(doc, &scans, embed, limits, budget) {
        // The fonts kept out over both runs: those with shown codes go with the shown codes alone.
        let written: BTreeSet<&At> = prepared.plans.iter().map(|plan| &plan.at).collect();
        let back: Vec<At> = scans
            .0
            .fonts
            .iter()
            .filter(|(at, seen)| {
                !written.contains(at)
                    && shown
                        .fonts
                        .get(at)
                        .is_some_and(|first| first.codes != seen.codes)
            })
            .map(|(at, _)| at.clone())
            .collect();
        if back.is_empty() {
            return Ok(prepared);
        }
        drop(prepared);
        for at in back {
            if let Some(first) = shown.fonts.get(&at) {
                scans.0.fonts.insert(at, first.clone());
            }
        }
        if let Ok(prepared) = fitting(doc, &scans, embed, limits, budget) {
            return Ok(prepared);
        }
    }
    scans.0 = shown;
    budget.release(hidden);
    fitting(doc, &scans, embed, limits, budget)
}

/// [`plan`], with subsets where whole programs are over the limit. Each plan begins with the same rest
/// of `budget`: one that fails leaves nothing.
fn fitting(
    doc: &Document,
    scans: &(scan::Pass, scan::Graph, BTreeSet<At>),
    embed: &Embed,
    limits: &Limits,
    budget: Budget,
) -> Result<Prepared, Error> {
    let mut total = Total::new(limits);
    match plan(doc, scans, embed, limits, &mut total, budget) {
        Err(_) if embed.whole && total.over => {
            let subsets = embed.clone().with_whole(false);
            plan(
                doc,
                scans,
                &subsets,
                limits,
                &mut Total::new(limits),
                budget,
            )
        }
        other => other,
    }
}

fn plan(
    doc: &Document,
    (pass, graph, acro): &(scan::Pass, scan::Graph, BTreeSet<At>),
    embed: &Embed,
    limits: &Limits,
    total: &mut Total,
    mut budget: Budget,
) -> Result<Prepared, Error> {
    let budget = &mut budget;
    let whole = embed.whole;
    let library = Library::new(&limits.font.freetype)
        .map_err(|e| Error::new(LIMIT, format!("font rasteriser: {e}"), Vec::new()))?;
    let mut report = Report {
        whole,
        ..Report::default()
    };
    let never = |name: &[u8]| embed.never.iter().any(|n| n.as_slice() == untagged(name));
    let keep = |report: &mut Report, font: Option<ObjId>, name: &[u8], reason: Reason| {
        report.kept.push(Kept {
            font,
            name: text(name),
            reason,
        });
    };
    let mut ready: Vec<Ready<'_>> = Vec::new();
    let mut memo = Memo::default();
    // The made `/Widths`, each content once.
    let mut arrays: BTreeMap<[u8; 32], Object> = BTreeMap::new();
    let mut maps = Maps::default();
    // Merging before counting the limit (T16): the program is a function of the substitution file
    // and `slots` (`keep_hmtx` is one per call), the assembly — once per key; identical bytes of
    // different keys — one program by SHA-256. `bytes` counts only new programs.
    let mut built: Vec<Merged> = Vec::new();
    let mut by_key: BTreeMap<(&'static str, [Slot; 256]), usize> = BTreeMap::new();
    let mut by_digest: BTreeMap<[u8; 32], usize> = BTreeMap::new();
    // The parsed files of `Class::Symbolic`.
    let mut type1s: BTreeMap<&'static str, type1::Source> = BTreeMap::new();
    for (at, seen) in &pass.fonts {
        let id = at.id();
        let font = &seen.font;
        if font.kind == FontKind::Type3 || font.embedded {
            continue;
        }
        let name = base_font(font.value.dict());
        if never(&name) {
            keep(&mut report, id, &name, Reason::Never);
            continue;
        }
        let class = match (font.kind, font.substitute) {
            (_, Some(Substitute::Cjk)) => Class::Cjk,
            (FontKind::Type0, _) => {
                let reason = if font.vertical() {
                    Reason::Vertical
                } else {
                    Reason::Cmap
                };
                keep(&mut report, id, &name, reason);
                continue;
            }
            (_, Some(Substitute::Refused)) => {
                keep(&mut report, id, &name, Reason::Symbol);
                continue;
            }
            (FontKind::MMType1, None) => {
                keep(&mut report, id, &name, Reason::MmType1);
                continue;
            }
            (_, None) => {
                keep(&mut report, id, &name, Reason::Cmap);
                continue;
            }
            (_, Some(Substitute::Symbolic(_))) => Class::Symbolic,
            (_, Some(Substitute::Named(_))) => Class::Named,
            (_, Some(Substitute::Alias(_))) => Class::Alias,
            (_, Some(Substitute::Flags(_))) => Class::Flags,
        };
        // CID (P2): a Type0 with a non-embedded descendant → CIDFontType2 + PDFE CJK Sans (T13).
        if class == Class::Cjk {
            let source_dict = source_of(at, seen)?;
            let child = match descendant(doc, source_dict) {
                Ok(c) => c,
                Err(reason) => {
                    keep(&mut report, id, &name, reason);
                    continue;
                }
            };
            let source = match cjk::bytes() {
                Ok(b) => b,
                Err(why) => {
                    keep(&mut report, id, &name, Reason::Refusal(why));
                    continue;
                }
            };
            let Some(facts) = sfnt::facts(&source) else {
                let why = Reason::Subset("broken substitution file".into());
                keep(&mut report, id, &name, why);
                continue;
            };
            let upem = f64::from(facts.upem);
            let glyphs = cid::glyphs(
                doc,
                &library,
                &limits.font,
                id,
                font,
                seen,
                &source,
                upem,
                &mut memo,
            )?;
            let glyphs = match glyphs {
                Ok(g) => g,
                Err(reason) => {
                    keep(&mut report, id, &name, reason);
                    continue;
                }
            };
            let (mut one, mut map) =
                match sfnt::build_cid(&source, &glyphs.entries, limits.keep_hmtx, &library) {
                    Ok(b) => b,
                    Err(why) => {
                        keep(&mut report, id, &name, Reason::Subset(why));
                        continue;
                    }
                };
            if limits.whole_cid {
                // The check lever (temporary, see `Limits::whole_cid`): the whole file, the
                // original glyphs.
                map = glyphs
                    .entries
                    .iter()
                    .map(|(cid, slot)| {
                        let gid = match slot {
                            sfnt::Slot::Glyph { gid, .. } => *gid,
                            sfnt::Slot::Empty { .. } => 1,
                            sfnt::Slot::Notdef => 0,
                        };
                        (*cid, gid)
                    })
                    .collect();
                one = sfnt::Built {
                    bytes: source.to_vec(),
                    glyphs: map.len(),
                };
            }
            let postscript = facts
                .postscript
                .clone()
                .unwrap_or_else(|| cjk::FILE.trim_end_matches(".ttf").as_bytes().to_vec());
            let program = merge(
                &mut built,
                &mut by_digest,
                total,
                id,
                Merged::new(one, Form::TrueType, postscript, false),
            )?;
            // The target's `CIDToGIDMap` and `CIDSet` — into the count of
            // `Limits::bytes`; the CID of the map is at most `dict::CID_MAX`.
            //
            let last = map.keys().next_back().copied().unwrap_or(0);
            total.add(dict::cid_bytes(last), id)?;
            let one = Ready {
                at,
                source: source_dict,
                name,
                class,
                symbolic: false,
                file: cjk::FILE,
                facts,
                program,
                kind: Kind::Cid {
                    child,
                    map,
                    tounicode: glyphs.tounicode,
                },
                notdef: Vec::new(),
                empty: Vec::new(),
                empty_cids: glyphs.empty,
            };
            budget.charge(one.bytes(), id)?;
            ready.push(one);
            continue;
        }
        // `Fonts` — per target: the target's `Arc<Font>` is alive while `Fonts` is alive.
        let mut fonts = Lent::new(doc, &library, &limits.font, &mut memo, id)?;
        let program = match fonts.program(font) {
            Ok(p) => p,
            Err(r) => {
                if let Some(e) = refusal_error(&r, id) {
                    return Err(e);
                }
                keep(&mut report, id, &name, Reason::Refusal(r.to_string()));
                continue;
            }
        };
        if program.fit.is_some() {
            keep(&mut report, id, &name, Reason::Fit);
            continue;
        }
        let Some((file, source)) = program.substitute.and_then(fontmap::bytes) else {
            keep(
                &mut report,
                id,
                &name,
                Reason::Refusal("no substitution file".into()),
            );
            continue;
        };
        if class == Class::Symbolic && !type1s.contains_key(file) {
            match type1::Source::parse(source) {
                Ok(parsed) => type1s.insert(file, parsed),
                Err(why) => {
                    keep(&mut report, id, &name, Reason::Subset(why));
                    continue;
                }
            };
        }
        let type1 = type1s.get(file);
        let Some(facts) = type1.map_or_else(|| sfnt::facts(source), |t| Some(t.facts.clone()))
        else {
            keep(
                &mut report,
                id,
                &name,
                Reason::Subset("broken substitution file".into()),
            );
            continue;
        };
        let upem = f64::from(facts.upem);
        // The glyphs' own widths, which a whole program keeps.
        let own = match type1 {
            Some(type1) => type1.widths(),
            None => sfnt::advances(source),
        };
        let mut slots = [Slot::Notdef; 256];
        let mut widths = [0.0f64; 256];
        let mut failed = None;
        for code in 0..256u32 {
            let pick = match fonts.pick_glyph(font, code) {
                Ok(p) => p,
                Err(r) => {
                    failed = Some(r);
                    break;
                }
            };
            let mut w = if font.program_widths() {
                match fonts.metrics(font, code) {
                    Ok(m) => m.advance,
                    Err(r) => {
                        failed = Some(r);
                        break;
                    }
                }
            } else {
                font.width(code).unwrap_or(0.0) * 1000.0
            };
            // A whole program has another width only for a code that the pages show or whose entry
            // in `/Widths` is there and not 0; any other code takes the glyph as it is.
            let asked = !whole
                || seen.codes.contains(&code)
                || font.listed_width(code).is_some_and(|w| w != 0.0);
            let aw = if asked {
                (w * upem / 1000.0).round().clamp(0.0, 65535.0) as u16
            } else if pick.draw {
                own.get(pick.gid as usize).copied().unwrap_or(0)
            } else {
                w = 0.0;
                0
            };
            let slot = if !pick.draw {
                Slot::Empty { aw }
            } else if pick.gid == 0 {
                Slot::Notdef
            } else {
                Slot::Glyph {
                    gid: u16::try_from(pick.gid).unwrap_or(0),
                    aw,
                }
            };
            if let (Some(s), Some(wv)) =
                (slots.get_mut(code as usize), widths.get_mut(code as usize))
            {
                *s = slot;
                *wv = w;
            }
        }
        if let Some(r) = failed {
            if let Some(e) = refusal_error(&r, id) {
                return Err(e);
            }
            keep(&mut report, id, &name, Reason::Refusal(r.to_string()));
            continue;
        }
        let used = |want: fn(&Slot) -> bool| -> Vec<u8> {
            seen.codes
                .iter()
                .filter(|c| slots.get(**c as usize).is_some_and(want))
                .map(|c| *c as u8)
                .collect()
        };
        let notdef = used(|s| matches!(s, Slot::Notdef));
        let empty = used(|s| matches!(s, Slot::Empty { .. }));
        // Symbolic (T6, T10): the Symbolic flag or a name from `SYMBOLIC_NAMES`.
        let state = fonts.states.get(&key_of(font));
        let info = state.and_then(|s| s.info.as_ref());
        let flags = info.map_or(0, |i| i.flags);
        let symbolic = flags & 4 != 0 || SYMBOLIC_NAMES.contains(&untagged(&name));
        let has_encoding = info.is_some_and(|i| i.encoding.present());
        let had_tounicode = font
            .value
            .dict()
            .is_some_and(|d| d.contains_key(b"ToUnicode"));
        let tounicode = if had_tounicode {
            None
        } else if let Some(type1) = type1 {
            // By the names of the program: the font keeps no name that a reader could take the
            // characters from.
            let map: BTreeMap<u8, u32> = (0u8..=255)
                .zip(&slots)
                .filter_map(|(code, slot)| Some((code, character(type1.name(slot)?)?)))
                .collect();
            (!map.is_empty()).then_some(map)
        } else if symbolic && !has_encoding {
            None
        } else {
            match state.and_then(|s| s.selector.as_ref()) {
                Some(Selector::TrueType { names, .. }) => {
                    let map: BTreeMap<u8, u32> = names
                        .iter()
                        .enumerate()
                        .filter_map(|(c, n)| {
                            Some((u8::try_from(c).ok()?, {
                                let n = n.as_ref()?;
                                ifpdf_content::agl::unicode(n)?
                            }))
                        })
                        .collect();
                    (!map.is_empty()).then_some(map)
                }
                _ => None,
            }
        };
        let program = match by_key.get(&(file, slots)) {
            Some(&index) => index,
            None => {
                let one = match type1 {
                    None => sfnt::build(source, &slots, limits.keep_hmtx, whole, &library)
                        .map(|b| (b, Form::TrueType)),
                    Some(type1) => type1.build(&slots, whole, &library).map(|b| {
                        let form = Form::Type1 {
                            lengths: b.lengths,
                            charset: (!whole).then_some(b.charset),
                        };
                        let (bytes, glyphs) = (b.bytes, b.glyphs);
                        (sfnt::Built { bytes, glyphs }, form)
                    }),
                };
                let (one, form) = match one {
                    Ok(b) => b,
                    Err(why) => {
                        keep(&mut report, id, &name, Reason::Subset(why));
                        continue;
                    }
                };
                let postscript = facts
                    .postscript
                    .clone()
                    .unwrap_or_else(|| file.trim_end_matches(".ttf").as_bytes().to_vec());
                let index = merge(
                    &mut built,
                    &mut by_digest,
                    total,
                    id,
                    Merged::new(one, form, postscript, whole),
                )?;
                by_key.insert((file, slots), index);
                index
            }
        };
        let made = if font.program_widths() {
            let array = Object::Array(widths.iter().map(|w| dict::number(*w)).collect());
            let digest = content(&array);
            if let std::collections::btree_map::Entry::Vacant(new) = arrays.entry(digest) {
                budget.charge(256 * (size_of::<Object>() + 16), id)?;
                new.insert(array);
            }
            Some(digest)
        } else {
            None
        };
        let tounicode = tounicode
            .map(|map| maps.keep(map, budget, id))
            .transpose()?;
        let one = Ready {
            at,
            source: source_of(at, seen)?,
            name,
            class,
            symbolic: symbolic && class == Class::Flags,
            file,
            facts,
            program,
            kind: Kind::Simple {
                widths: made,
                tounicode,
            },
            notdef,
            empty,
            empty_cids: Vec::new(),
        };
        budget.charge(one.bytes(), id)?;
        ready.push(one);
    }
    if embed.unavailable == Unavailable::Fail {
        let failed: Vec<&Kept> = report
            .kept
            .iter()
            .filter(|k| k.reason != Reason::Never)
            .collect();
        if !failed.is_empty() {
            let text = failed
                .iter()
                .map(|k| format!("/{} ({})", k.name, k.reason.code()))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::new(
                UNAVAILABLE,
                text,
                failed.iter().filter_map(|k| k.font).collect(),
            ));
        }
    }
    // The tags (T5) of the merged programs (T16) — in the order of the first target.
    let mut programs: Vec<Written> = Vec::new();
    let mut bases: Vec<Vec<u8>> = Vec::new();
    let mut taken = graph.tags.clone();
    for program in &built {
        let mut base = Vec::new();
        if !program.whole {
            let tag = tag_of(&program.digest, &taken);
            taken.insert(tag);
            base.extend(tag);
            base.push(b'+');
        }
        base.extend(&program.postscript);
        bases.push(base);
        programs.push(Written {
            data: flate(&program.bytes)?,
            key: program.form.key(),
            lengths: program.form.lengths(program.bytes.len()),
        });
    }
    report.programs = programs.len();
    // The edit key: the program and, for CID, the SHA-256 of `CIDToGIDMap` (for one program the CID
    // maps of different targets may differ). A shared object is edited in place only if all that
    // reference it are targets with the same key (T7).
    type Key = (usize, Option<[u8; 32]>);
    let mut streams = Streams::default();
    let mut keys: Vec<Key> = Vec::new();
    let mut gid_maps: Vec<usize> = Vec::new();
    // The indirect targets by number: a direct one is no owner, so what it shares is copied.
    let mut targets: BTreeMap<ObjId, Key> = BTreeMap::new();
    for r in &ready {
        let (digest, gid_map) = match &r.kind {
            Kind::Simple { .. } => (None, 0),
            Kind::Cid { map, .. } => {
                let bytes = dict::gid_map(map);
                let number = streams.put(&bytes, budget, r.at.id())?;
                (Some(Sha256::digest(&bytes).into()), number)
            }
        };
        let key = (r.program, digest);
        keys.push(key);
        gid_maps.push(gid_map);
        if let Some(id) = r.at.id() {
            targets.insert(id, key);
        }
    }
    // The descendants (T13): in place, direct or copies; the descriptor holders are the
    // dictionaries where `/FontDescriptor` stands: for a simple font — the font itself, for CID —
    // the descendant in place or the Type0 with a direct one.
    let mut places: Vec<Option<Place>> = Vec::new();
    let mut holders: BTreeMap<ObjId, Key> = BTreeMap::new();
    let mut owned: BTreeMap<ObjId, Option<Key>> = BTreeMap::new();
    for (r, key) in ready.iter().zip(&keys) {
        let place = match &r.kind {
            Kind::Simple { .. } => None,
            Kind::Cid { child, .. } => Some(match child {
                Child::Object(c) if common(graph, &targets, &mut owned, *c) == Some(*key) => {
                    Place::Same(*c)
                }
                Child::Object(_) | Child::Loose(_) => Place::Copy,
                Child::Inline => Place::Inline,
            }),
        };
        let holder = match place {
            None | Some(Place::Inline) => r.at.id(),
            Some(Place::Same(c)) => Some(c),
            Some(Place::Copy) => None,
        };
        if let Some(id) = holder {
            holders.insert(id, *key);
        }
        places.push(place);
    }
    // The same for the descriptors, by their holders.
    let mut held: BTreeMap<ObjId, Option<Key>> = BTreeMap::new();
    // The descriptors in place, each with the last target that has it, by its index, and the `CIDSet`
    // of that; the CIDFonts in place that a plan has.
    let mut shared: BTreeMap<ObjId, (usize, Option<usize>)> = BTreeMap::new();
    let mut written: BTreeSet<ObjId> = BTreeSet::new();
    let mut plans = Vec::new();
    let mut removed: BTreeSet<ObjId> = BTreeSet::new();
    let parts = keys.iter().zip(&places).zip(&gid_maps);
    for (index, (r, ((&key, &place), &gid_map))) in ready.iter().zip(parts).enumerate() {
        let id = r.at.id();
        let p = r.program;
        let form = built.get(p).map_or(&Form::TrueType, |b| &b.form);
        let source = r.source;
        let base = bases.get(p).cloned().unwrap_or_default();
        // The dictionary where `/FontDescriptor` stands and its number, if it is edited in place
        // (the holder); a direct font dictionary becomes a new object.
        let outside = match &r.kind {
            Kind::Cid { child, .. } => match child {
                Child::Object(c) => Some(dict_of(doc, *c)?),
                Child::Loose(array) => scan::object_of(doc, *array),
                Child::Inline => None,
            },
            Kind::Simple { .. } => None,
        };
        let holder = match &r.kind {
            Kind::Simple { .. } => Some(source),
            Kind::Cid { child, .. } => match child {
                Child::Object(_) => outside.as_ref().and_then(scan::Lies::dict),
                Child::Loose(_) => first_dict(outside.as_ref().and_then(scan::Lies::object)),
                Child::Inline => first_dict(source.get(b"DescendantFonts")),
            },
        };
        let holder = holder
            .ok_or_else(|| Error::new(PDF, "no font dictionary", id.into_iter().collect()))?;
        let holder_id = match place {
            None | Some(Place::Inline) => id,
            Some(Place::Same(c)) => Some(c),
            Some(Place::Copy) => None,
        };
        let old_desc = holder
            .get(b"FontDescriptor")
            .and_then(|o| scan::resolve(doc, o));
        let old_desc = old_desc.as_ref().and_then(scan::Lies::dict);
        // `CIDSet` — if there was one, rewritten by the subset (19005-2 §6.2.11.4.2), if not — not
        // written.
        let cid_set = match &r.kind {
            Kind::Cid { map, .. } if old_desc.is_some_and(|d| d.contains_key(b"CIDSet")) => {
                Some(streams.put(&dict::cid_set(map), budget, id)?)
            }
            _ => None,
        };
        // `FontFile`, `FontFile3` of the descriptor are removed (§9.8.1: only one of the three
        // keys); `FontFile2`, `Flags`, `FontName`, `CIDSet` are written anew — the previous
        // references are removed too.
        for k in [
            b"FontFile".as_slice(),
            b"FontFile2",
            b"FontFile3",
            b"Flags",
            b"FontName",
            b"CIDSet",
        ] {
            if let Some(Object::Ref(old)) = old_desc.and_then(|d| d.get(k)) {
                removed.insert(*old);
            }
        }
        // The descriptor in place is built once, after the last target that has it; a CIDFont in place
        // with its descriptor once, with the first.
        let same = match holder.get(b"FontDescriptor") {
            Some(Object::Ref(d))
                if holder_id.is_some() && common(graph, &holders, &mut held, *d) == Some(key) =>
            {
                shared.insert(*d, (index, cid_set));
                Some(*d)
            }
            _ => None,
        };
        let repeated = matches!(place, Some(Place::Same(c)) if !written.insert(c));
        let desc = match (same, holder.get(b"FontDescriptor")) {
            _ if repeated => Desc::Written,
            (Some(d), _) => Desc::Shared(d),
            (None, object) => {
                let old = match object {
                    Some(Object::Ref(_) | Object::Dict(_)) => old_desc,
                    _ => None,
                };
                let edited = edited(doc, r, old, &base, form, budget)?;
                match object {
                    Some(Object::Dict(_)) => Desc::Inline(edited),
                    _ => Desc::Own(edited),
                }
            }
        };
        // The removed references of the holder (for a copy of the descendant the previous one is
        // not edited).
        if holder_id.is_some() {
            let mut gone_keys = vec![b"FontDescriptor".as_slice()];
            match &r.kind {
                Kind::Simple { .. } => gone_keys.push(b"Encoding"),
                Kind::Cid { .. } => gone_keys.push(b"CIDToGIDMap"),
            }
            for k in gone_keys {
                if let Some(Object::Ref(old)) = holder.get(k)
                    && same != Some(*old)
                {
                    removed.insert(*old);
                }
            }
        }
        let (glyphs, bytes) = built.get(p).map_or((0, 0), |b| (b.glyphs, b.bytes.len()));
        let name = text(&r.name);
        let lists = r.notdef.len() + r.empty.len() + 4 * r.empty_cids.len();
        let records = size_of::<Plan>() + size_of::<Embedded>();
        budget.charge(records + name.len() + lists, id)?;
        report.embedded.push(Embedded {
            font: id,
            name,
            class: r.class,
            symbolic: r.symbolic,
            program: None,
            glyphs,
            bytes,
            notdef: r.notdef.clone(),
            empty: r.empty.clone(),
            empty_cids: r.empty_cids.clone(),
            acroform: acro.contains(r.at),
        });
        let (dict, tounicode, cid) = match &r.kind {
            Kind::Simple { widths, tounicode } => {
                if widths.is_some()
                    && let Some(Object::Ref(old)) = source.get(b"Widths")
                {
                    removed.insert(*old);
                }
                let tounicode = tounicode
                    .as_ref()
                    .map(|m| streams.put(&dict::to_unicode(m), budget, id))
                    .transpose()?;
                let copy = budget.copy(source, None, id)?;
                (
                    dict::font(copy, &base, form, widths.is_some()),
                    tounicode,
                    None,
                )
            }
            Kind::Cid { tounicode, .. } => {
                let place = place.unwrap_or(Place::Copy);
                // A copy of the descendant: the previous Type0 reference (the descendant or an
                // array) is removed.
                if place == Place::Copy
                    && let Some(old) = match source.get(b"DescendantFonts") {
                        Some(Object::Ref(a)) => Some(*a),
                        Some(Object::Array(a)) => match a.first() {
                            Some(Object::Ref(c)) => Some(*c),
                            _ => None,
                        },
                        _ => None,
                    }
                {
                    removed.insert(old);
                }
                let dict = if repeated {
                    Dict::default()
                } else {
                    let gap = Some(&b"FontDescriptor"[..]);
                    dict::cid_font(budget.copy(holder, gap, id)?, &base)
                };
                let cid = CidPlan {
                    place,
                    dict,
                    gid_map,
                    cid_set,
                };
                let tounicode = tounicode
                    .as_ref()
                    .map(|t| streams.put(t, budget, id))
                    .transpose()?;
                let gap = (!matches!(place, Place::Same(_))).then_some(&b"DescendantFonts"[..]);
                let copy = budget.copy(source, gap, id)?;
                (dict::type0(copy, &base), tounicode, Some(cid))
            }
        };
        let widths = match &r.kind {
            Kind::Simple { widths, .. } => *widths,
            Kind::Cid { .. } => None,
        };
        plans.push(Plan {
            at: r.at.clone(),
            widths,
            dict,
            desc,
            tounicode,
            program: p,
            cid,
        });
    }
    let mut in_place: BTreeMap<ObjId, Edit> = BTreeMap::new();
    for (d, (index, cid_set)) in shared {
        let Some(r) = ready.get(index) else { continue };
        let program = r.program;
        let form = built.get(program).map_or(&Form::TrueType, |b| &b.form);
        let base = bases.get(program).map_or(&[][..], Vec::as_slice);
        let old = scan::object_of(doc, d);
        let old = old.as_ref().and_then(scan::Lies::dict);
        let edit = Edit {
            dict: edited(doc, r, old, base, form, budget)?,
            program,
            cid_set,
        };
        in_place.insert(d, edit);
    }
    // Unreachable (T14): the removed references whose owners are all edited font dictionaries,
    // descendants and descriptors in place.
    let edited: BTreeSet<ObjId> = ready
        .iter()
        .filter_map(|r| r.at.id())
        .chain(places.iter().flatten().filter_map(|p| match p {
            Place::Same(c) => Some(*c),
            _ => None,
        }))
        .chain(in_place.keys().copied())
        .collect();
    let orphan = |id: &ObjId, owners: &BTreeSet<ObjId>| {
        graph.parents.get(id).is_some_and(|set| {
            set.iter().all(|q| {
                #[cfg(test)]
                crate::steps::add(crate::steps::Step::Owners, 1);
                owners.contains(q)
            })
        })
    };
    let gone: BTreeSet<ObjId> = removed
        .iter()
        .filter(|id| !in_place.contains_key(id) && !edited.contains(id) && orphan(id, &edited))
        .copied()
        .collect();
    report.unreachable = scan::with_held(doc, graph, gone)?.len();
    Ok(Prepared {
        report,
        programs,
        streams: streams.data,
        in_place,
        widths: arrays,
        plans,
    })
}

/// The descriptor of the target `r` after [`dict::descriptor`]: from a copy of `old`, or a new one.
fn edited(
    doc: &Document,
    r: &Ready<'_>,
    old: Option<&Dict>,
    base: &[u8],
    form: &Form,
    budget: &mut Budget,
) -> Result<Dict, Error> {
    let id = r.at.id();
    let copy = old.map(|d| budget.copy(d, None, id)).transpose()?;
    let flags = old_flags(doc, old);
    let made = dict::descriptor(copy, flags, base, &r.facts, r.file, form);
    if old.is_none() {
        budget.charge(ifpdf_content::dict_bytes(&made), id)?;
    }
    Ok(made)
}

#[cfg(test)]
mod tests;
