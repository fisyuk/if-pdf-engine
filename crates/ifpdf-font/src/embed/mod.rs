//! Font embedding: the substitution the engine draws with is written into the document: a subset of
//! the same file (`Program::substitute`), the glyphs are the render's choice (`Fonts::pick_glyph`),
//! the widths are those with which the render places the next character. The form is a symbolic
//! TrueType with one `cmap` subtable (3,0) (T1). Part 1 is simple fonts; part 2 is CID fonts: Type0
//! with a non-embedded descendant becomes CIDFontType2 with a `CIDToGIDMap` and a PDFE CJK Sans
//! subset (T13).
//!
//! The preparation works on `&Document` ([`prepare`]), the write is one transaction
//! ([`Prepared::apply`] in `Document::batch`); on an error the document stays as it was.

mod cid;
mod dict;
mod scan;
mod sfnt;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write as _;

use ifpdf_content::{FontKind, Substitute};
use ifpdf_freetype::Library;
use ifpdf_model::{Batch, Bytes, Dict, Document, Name, ObjId, Object, Put, StreamData};
use sha2::{Digest, Sha256};

use crate::select::{SYMBOLIC_NAMES, Selector};
use crate::{Fonts, Refusal, cjk, fontmap, key_of};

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
}

impl Embed {
    pub fn new(never: Vec<Vec<u8>>, unavailable: Unavailable) -> Self {
        Self { never, unavailable }
    }
}

/// The embedding limits (`Default` is a safety limit, not behaviour).
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// The limits of `Fonts::new` for one target.
    pub font: crate::Limits,
    /// The limits of an interpreter pass.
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
}

/// Why the font was left non-embedded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// In `never` (not a warning).
    Never,
    /// Symbol, ZapfDingbats (`Substitute::Symbolic`) and `Substitute::Refused`.
    ///
    Symbol,
    /// A non-embedded MMType1: there is no substitution.
    MmType1,
    /// A Type0 CMap refusal.
    Cmap,
    /// CJK `Identity-V` without a substitution.
    Vertical,
    /// The font dictionary is not indirect.
    Direct,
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
            Reason::Direct => "direct",
            Reason::Subset(_) => "subset",
            Reason::Fit => "fit",
            Reason::Refusal(_) => "refusal",
        }
    }
}

/// An embedded font.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Embedded {
    /// The font dictionary number.
    pub font: ObjId,
    pub class: Class,
    /// A symbolic font under a Latin substitution by flags (T10).
    pub symbolic: bool,
    /// The program stream: `None` in [`Prepared::report`], a number in the report of [`run`].
    pub program: Option<ObjId>,
    pub glyphs: usize,
    pub bytes: usize,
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
    /// Programs after merging identical ones (T16).
    pub programs: usize,
    /// The used codes that the render draws as a visible `.notdef` (T2): a violation from the
    /// input.
    pub notdef: Vec<(ObjId, Vec<u8>)>,
    /// The used codes without a substitution glyph: an empty glyph (T2).
    pub empty: Vec<(ObjId, Vec<u8>)>,
    /// CID fonts: the used CIDs without a substitution glyph: an empty glyph (T2).
    pub empty_cids: Vec<(ObjId, Vec<u32>)>,
    /// Embedded fonts referenced by `/AcroForm /DR`.
    pub acroform: Vec<ObjId>,
    /// Indirect objects that became unreachable (T14).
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

fn refusal_error(r: &Refusal, font: ObjId) -> Option<Error> {
    match r {
        Refusal::Limit { .. } => Some(Error::new(LIMIT, r.to_string(), vec![font])),
        Refusal::Pdf(e) => Some(model_error(e)),
        _ => None,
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

/// The CID part of the plan: the descendant, `CIDToGIDMap`, `CIDSet` (compressed).
#[derive(Clone, Debug)]
struct CidPlan {
    place: Place,
    dict: Dict,
    gid_map: Vec<u8>,
    cid_set: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
struct Plan {
    id: ObjId,
    dict: Dict,
    desc: Desc,
    tounicode: Option<Vec<u8>>,
    program: usize,
    cid: Option<CidPlan>,
}

/// A descriptor edited in place: the dictionary, the program, `CIDSet` (compressed).
#[derive(Clone, Debug)]
struct Edit {
    dict: Dict,
    program: usize,
    cid_set: Option<Vec<u8>>,
}

/// The embedding plan before the write.
#[derive(Clone, Debug)]
pub struct Prepared {
    report: Report,
    /// The programs: the compressed bytes and `Length1`.
    programs: Vec<(Vec<u8>, usize)>,
    in_place: BTreeMap<ObjId, Edit>,
    plans: Vec<Plan>,
}

/// A descriptor with the program and `CIDSet` — to the write.
fn filled(
    batch: &mut Batch<'_>,
    mut d: Dict,
    file: Object,
    cid_set: Option<Vec<u8>>,
) -> Result<Dict, ifpdf_model::Error> {
    d.insert(Name::new(b"FontFile2".to_vec()), file);
    if let Some(set) = cid_set {
        let id = batch.add(stream(set, Vec::new())?)?;
        d.insert(Name::new(b"CIDSet".to_vec()), Object::Ref(id));
    }
    Ok(d)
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
            in_place,
            plans,
        } = self;
        let mut ids = Vec::new();
        for (data, length1) in programs {
            let put = stream(
                data,
                vec![(Name::new(b"Length1".to_vec()), Object::Int(length1 as i64))],
            )?;
            ids.push(batch.add(put)?);
        }
        let file = |p: usize| -> Result<Object, ifpdf_model::Error> {
            ids.get(p).map(|id| Object::Ref(*id)).ok_or_else(|| {
                ifpdf_model::Error::new(ifpdf_model::ErrorKind::Malformed, "no program")
            })
        };
        let key = |k: &[u8]| Name::new(k.to_vec());
        for (id, edit) in in_place {
            let d = filled(batch, edit.dict, file(edit.program)?, edit.cid_set)?;
            batch.put(id, Put::Object(Object::Dict(d)))?;
        }
        // A shared descendant in place (T7) of targets with one key is one: the descendant, its
        // descriptor and `CIDToGIDMap` are written once.
        let mut written: BTreeSet<ObjId> = BTreeSet::new();
        for plan in plans {
            let mut dict = plan.dict;
            let repeat = match plan.cid.as_ref().map(|c| c.place) {
                Some(Place::Same(id)) => !written.insert(id),
                _ => false,
            };
            if !repeat {
                let cid_set = plan.cid.as_ref().and_then(|c| c.cid_set.clone());
                let desc = match plan.desc {
                    Desc::Inline(d) => {
                        Object::Dict(filled(batch, d, file(plan.program)?, cid_set)?)
                    }
                    Desc::Shared(id) => Object::Ref(id),
                    Desc::Own(d) => {
                        let d = filled(batch, d, file(plan.program)?, cid_set)?;
                        Object::Ref(batch.add(Put::Object(Object::Dict(d)))?)
                    }
                };
                match plan.cid {
                    None => {
                        dict.insert(key(b"FontDescriptor"), desc);
                    }
                    Some(c) => {
                        let mut child = c.dict;
                        child.insert(key(b"FontDescriptor"), desc);
                        let map = batch.add(stream(c.gid_map, Vec::new())?)?;
                        child.insert(key(b"CIDToGIDMap"), Object::Ref(map));
                        let child = Object::Dict(child);
                        match c.place {
                            Place::Same(id) => batch.put(id, Put::Object(child))?,
                            Place::Inline => {
                                dict.insert(key(b"DescendantFonts"), Object::Array(vec![child]));
                            }
                            Place::Copy => {
                                let id = batch.add(Put::Object(child))?;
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
                let put = stream(cmap, Vec::new())?;
                dict.insert(key(b"ToUnicode"), Object::Ref(batch.add(put)?));
            }
            batch.put(plan.id, Put::Object(Object::Dict(dict)))?;
            if let Some(e) = report.embedded.iter_mut().find(|e| e.font == plan.id) {
                e.program = ids.get(plan.program).copied();
            }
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
    digest: [u8; 32],
}

/// What is edited in a target: a simple font or a Type0 with a descendant.
enum Kind {
    /// `/Widths` by T3 (`None` — not touched) and `ToUnicode` by T6.
    Simple {
        widths: Option<Box<[f64; 256]>>,
        tounicode: Option<BTreeMap<u8, u32>>,
    },
    /// The descendant (`Some` — indirect, the number; `None` — direct in `DescendantFonts`), the
    /// CID → program glyph map, `ToUnicode` (uncompressed) by T6.
    Cid {
        child: Option<ObjId>,
        map: BTreeMap<u32, u16>,
        tounicode: Option<Vec<u8>>,
    },
}

/// A target ready for embedding; the program is a number in the list of merged ones.
struct Ready {
    id: ObjId,
    class: Class,
    symbolic: bool,
    file: &'static str,
    facts: sfnt::Facts,
    program: usize,
    kind: Kind,
}

/// A program into the list of merged ones (T16): identical bytes — one program; a new one — into
/// the count of the `bytes` limit.
fn merge(
    built: &mut Vec<Merged>,
    by_digest: &mut BTreeMap<[u8; 32], usize>,
    total: &mut u64,
    limit: u64,
    id: ObjId,
    one: sfnt::Built,
    postscript: Vec<u8>,
) -> Result<usize, Error> {
    let digest: [u8; 32] = Sha256::digest(&one.bytes).into();
    if let Some(&index) = by_digest.get(&digest) {
        return Ok(index);
    }
    *total = total.saturating_add(one.bytes.len() as u64);
    if *total > limit {
        return Err(Error::new(
            LIMIT,
            format!("limit of bytes of new programs: {limit}"),
            vec![id],
        ));
    }
    built.push(Merged {
        bytes: one.bytes,
        glyphs: one.glyphs,
        postscript,
        digest,
    });
    by_digest.insert(digest, built.len() - 1);
    Ok(built.len() - 1)
}

/// The dictionary of object `id` of the document.
fn dict_of(doc: &Document, id: ObjId) -> Result<Dict, Error> {
    let parsed = doc
        .get(id)
        .map_err(|e| model_error(&e))?
        .ok_or_else(|| Error::new(PDF, "no font dictionary", vec![id]))?;
    match &parsed.body {
        ifpdf_model::Body::Object(Object::Dict(d)) => Ok(d.clone()),
        _ => Err(Error::new(
            PDF,
            "font dictionary is not a dictionary (a stream)",
            vec![id],
        )),
    }
}

/// The Type0 descendant (the first element of `DescendantFonts`): `Ok(Some(number))` — indirect,
/// `Ok(None)` — direct in a direct array; direct in an indirect array — `direct` (an edit of a
/// foreign array object), anything else — a refusal.
fn descendant(doc: &Document, id: ObjId) -> Result<Result<Option<ObjId>, Reason>, Error> {
    let type0 = dict_of(doc, id)?;
    let bad = |why: &str| Ok(Err(Reason::Refusal(why.into())));
    let (array, direct) = match type0.get(b"DescendantFonts") {
        Some(Object::Array(a)) => (a.clone(), true),
        Some(o @ Object::Ref(_)) => match scan::resolve(doc, o) {
            Some(Object::Array(a)) => (a, false),
            _ => return bad("DescendantFonts is not an array"),
        },
        _ => return bad("no DescendantFonts"),
    };
    match array.first() {
        Some(Object::Ref(c)) => Ok(Ok(Some(*c))),
        Some(Object::Dict(_)) if direct => Ok(Ok(None)),
        Some(Object::Dict(_)) => Ok(Err(Reason::Direct)),
        _ => bad("DescendantFonts without a CIDFont"),
    }
}

/// The dictionary of the target's descendant.
fn child_dict(
    doc: &Document,
    type0: &Dict,
    child: Option<ObjId>,
    id: ObjId,
) -> Result<Dict, Error> {
    match child {
        Some(c) => dict_of(doc, c),
        None => match type0.get(b"DescendantFonts") {
            Some(Object::Array(a)) => match a.first() {
                Some(Object::Dict(d)) => Ok(d.clone()),
                _ => Err(Error::new(PDF, "no CIDFont", vec![id])),
            },
            _ => Err(Error::new(PDF, "no CIDFont", vec![id])),
        },
    }
}

/// The embedding plan on `&Document` (T8: the targets come from an interpreter pass).
pub fn prepare(doc: &Document, embed: &Embed, limits: &Limits) -> Result<Prepared, Error> {
    let pass = scan::pass(doc, &limits.content)?;
    let graph = scan::walk(doc)?;
    let acro = scan::acroform(doc);
    let library = Library::new(&limits.font.freetype)
        .map_err(|e| Error::new(LIMIT, format!("font rasteriser: {e}"), Vec::new()))?;
    let mut report = Report::default();
    let never = |name: &[u8]| embed.never.iter().any(|n| n.as_slice() == untagged(name));
    let keep = |report: &mut Report, font: Option<ObjId>, name: &[u8], reason: Reason| {
        report.kept.push(Kept {
            font,
            name: text(name),
            reason,
        });
    };
    for font in &pass.direct {
        if font.kind == FontKind::Type3 || font.embedded {
            continue;
        }
        let name = base_font(font.value.dict());
        let reason = if never(&name) {
            Reason::Never
        } else {
            Reason::Direct
        };
        keep(&mut report, None, &name, reason);
    }
    let mut ready: Vec<Ready> = Vec::new();
    // Merging before counting the limit (T16): the program is a function of the substitution file
    // and `slots` (`keep_hmtx` is one per call), the assembly — once per key; identical bytes of
    // different keys — one program by SHA-256. `bytes` counts only new programs.
    let mut built: Vec<Merged> = Vec::new();
    let mut by_key: BTreeMap<(&'static str, [Slot; 256]), usize> = BTreeMap::new();
    let mut by_digest: BTreeMap<[u8; 32], usize> = BTreeMap::new();
    let mut total: u64 = 0;
    for (&id, seen) in &pass.fonts {
        let font = &seen.font;
        if font.kind == FontKind::Type3 || font.embedded {
            continue;
        }
        let name = base_font(font.value.dict());
        if never(&name) {
            keep(&mut report, Some(id), &name, Reason::Never);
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
                keep(&mut report, Some(id), &name, reason);
                continue;
            }
            (_, Some(Substitute::Refused | Substitute::Symbolic(_))) => {
                keep(&mut report, Some(id), &name, Reason::Symbol);
                continue;
            }
            (FontKind::MMType1, None) => {
                keep(&mut report, Some(id), &name, Reason::MmType1);
                continue;
            }
            (_, None) => {
                keep(&mut report, Some(id), &name, Reason::Cmap);
                continue;
            }
            (_, Some(Substitute::Named(_))) => Class::Named,
            (_, Some(Substitute::Alias(_))) => Class::Alias,
            (_, Some(Substitute::Flags(_))) => Class::Flags,
        };
        // CID (P2): a Type0 with a non-embedded descendant → CIDFontType2 + PDFE CJK Sans (T13).
        if class == Class::Cjk {
            let child = match descendant(doc, id)? {
                Ok(c) => c,
                Err(reason) => {
                    keep(&mut report, Some(id), &name, reason);
                    continue;
                }
            };
            let source = match cjk::bytes() {
                Ok(b) => b,
                Err(why) => {
                    keep(&mut report, Some(id), &name, Reason::Refusal(why));
                    continue;
                }
            };
            let Some(facts) = sfnt::facts(&source) else {
                let why = Reason::Subset("broken substitution file".into());
                keep(&mut report, Some(id), &name, why);
                continue;
            };
            let upem = f64::from(facts.upem);
            let glyphs =
                match cid::glyphs(doc, &library, &limits.font, id, font, seen, &source, upem)? {
                    Ok(g) => g,
                    Err(reason) => {
                        keep(&mut report, Some(id), &name, reason);
                        continue;
                    }
                };
            let (mut one, mut map) =
                match sfnt::build_cid(&source, &glyphs.entries, limits.keep_hmtx, &library) {
                    Ok(b) => b,
                    Err(why) => {
                        keep(&mut report, Some(id), &name, Reason::Subset(why));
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
                &mut total,
                limits.bytes,
                id,
                one,
                postscript,
            )?;
            // The target's `CIDToGIDMap` and `CIDSet` — into the count of
            // `Limits::bytes`; the CID of the map is at most `dict::CID_MAX`.
            //
            let last = map.keys().next_back().copied().unwrap_or(0);
            total = dict::cid_bytes(last)
                .and_then(|n| total.checked_add(n))
                .unwrap_or(u64::MAX);
            if total > limits.bytes {
                return Err(Error::new(
                    LIMIT,
                    format!("limit of bytes of new programs: {}", limits.bytes),
                    vec![id],
                ));
            }
            if !glyphs.empty.is_empty() {
                report.empty_cids.push((id, glyphs.empty));
            }
            ready.push(Ready {
                id,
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
            });
            continue;
        }
        // `Fonts` — per target: the target's `Arc<Font>` is alive while `Fonts` is alive.
        let mut fonts = Fonts::new(doc, &library, &limits.font).map_err(|r| {
            refusal_error(&r, id).unwrap_or_else(|| Error::new(PDF, r.to_string(), vec![id]))
        })?;
        let program = match fonts.program(font) {
            Ok(p) => p,
            Err(r) => {
                if let Some(e) = refusal_error(&r, id) {
                    return Err(e);
                }
                keep(&mut report, Some(id), &name, Reason::Refusal(r.to_string()));
                continue;
            }
        };
        if program.fit.is_some() {
            keep(&mut report, Some(id), &name, Reason::Fit);
            continue;
        }
        let Some((file, source)) = program.substitute.and_then(fontmap::bytes) else {
            keep(
                &mut report,
                Some(id),
                &name,
                Reason::Refusal("no substitution file".into()),
            );
            continue;
        };
        let Some(facts) = sfnt::facts(source) else {
            keep(
                &mut report,
                Some(id),
                &name,
                Reason::Subset("broken substitution file".into()),
            );
            continue;
        };
        let upem = f64::from(facts.upem);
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
            let w = if font.program_widths() {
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
            let aw = (w * upem / 1000.0).round().clamp(0.0, 65535.0) as u16;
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
            keep(&mut report, Some(id), &name, Reason::Refusal(r.to_string()));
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
        let tounicode = if had_tounicode || (symbolic && !has_encoding) {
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
                let one = match sfnt::build(source, &slots, limits.keep_hmtx, &library) {
                    Ok(b) => b,
                    Err(why) => {
                        keep(&mut report, Some(id), &name, Reason::Subset(why));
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
                    &mut total,
                    limits.bytes,
                    id,
                    one,
                    postscript,
                )?;
                by_key.insert((file, slots), index);
                index
            }
        };
        if !notdef.is_empty() {
            report.notdef.push((id, notdef));
        }
        if !empty.is_empty() {
            report.empty.push((id, empty));
        }
        ready.push(Ready {
            id,
            class,
            symbolic: symbolic && class == Class::Flags,
            file,
            facts,
            program,
            kind: Kind::Simple {
                widths: font.program_widths().then(|| Box::new(widths)),
                tounicode,
            },
        });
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
    let mut programs: Vec<(Vec<u8>, usize)> = Vec::new();
    let mut bases: Vec<Vec<u8>> = Vec::new();
    let mut taken = graph.tags.clone();
    for program in &built {
        let tag = tag_of(&program.digest, &taken);
        taken.insert(tag);
        let mut base = tag.to_vec();
        base.push(b'+');
        base.extend(&program.postscript);
        bases.push(base);
        programs.push((flate(&program.bytes)?, program.bytes.len()));
    }
    report.programs = programs.len();
    // The edit key: the program and, for CID, the SHA-256 of `CIDToGIDMap` (for one program the CID
    // maps of different targets may differ). A shared object is edited in place only if all that
    // reference it are targets with the same key (T7).
    type Key = (usize, Option<[u8; 32]>);
    let mut keys: BTreeMap<ObjId, Key> = BTreeMap::new();
    let mut gid_maps: BTreeMap<ObjId, Vec<u8>> = BTreeMap::new();
    for r in &ready {
        let digest = match &r.kind {
            Kind::Simple { .. } => None,
            Kind::Cid { map, .. } => {
                let bytes = dict::gid_map(map);
                let digest: [u8; 32] = Sha256::digest(&bytes).into();
                gid_maps.insert(r.id, bytes);
                Some(digest)
            }
        };
        keys.insert(r.id, (r.program, digest));
    }
    let only = |id: &ObjId, key: &Key, owners: &BTreeMap<ObjId, Key>| {
        graph
            .parents
            .get(id)
            .is_some_and(|set| !set.is_empty() && set.iter().all(|q| owners.get(q) == Some(key)))
    };
    // The descendants (T13): in place, direct or copies; the descriptor holders are the
    // dictionaries where `/FontDescriptor` stands: for a simple font — the font itself, for CID —
    // the descendant in place or the Type0 with a direct one.
    let mut places: BTreeMap<ObjId, Place> = BTreeMap::new();
    let mut holders: BTreeMap<ObjId, Key> = BTreeMap::new();
    for r in &ready {
        let Some(key) = keys.get(&r.id).copied() else {
            continue;
        };
        match &r.kind {
            Kind::Simple { .. } => {
                holders.insert(r.id, key);
            }
            Kind::Cid { child, .. } => {
                let place = match child {
                    Some(c) if only(c, &key, &keys) => {
                        holders.insert(*c, key);
                        Place::Same(*c)
                    }
                    Some(_) => Place::Copy,
                    None => {
                        holders.insert(r.id, key);
                        Place::Inline
                    }
                };
                places.insert(r.id, place);
            }
        }
    }
    let mut in_place: BTreeMap<ObjId, Edit> = BTreeMap::new();
    let mut plans = Vec::new();
    let mut removed: BTreeSet<ObjId> = BTreeSet::new();
    for r in &ready {
        let p = r.program;
        let key = keys.get(&r.id).copied().unwrap_or((p, None));
        // A target without a dictionary (a stream that the render reads as a stream dictionary):
        // editing the dictionary is impossible — a refusal, not a program without a target in
        // `report.programs`.
        let source = dict_of(doc, r.id)?;
        let base = bases.get(p).cloned().unwrap_or_default();
        let place = places.get(&r.id).copied();
        // The dictionary where `/FontDescriptor` stands and its number, if it is edited (the
        // holder).
        let (holder, holder_id) = match (&r.kind, place) {
            (Kind::Simple { .. }, _) => (source.clone(), Some(r.id)),
            (Kind::Cid { child, .. }, place) => {
                let d = child_dict(doc, &source, *child, r.id)?;
                let id = match place {
                    Some(Place::Same(c)) => Some(c),
                    Some(Place::Inline) => Some(r.id),
                    _ => None,
                };
                (d, id)
            }
        };
        let old_desc = holder
            .get(b"FontDescriptor")
            .and_then(|o| scan::resolve(doc, o));
        let old_desc = old_desc.as_ref().and_then(Object::as_dict);
        // `CIDSet` — if there was one, rewritten by the subset (19005-2 §6.2.11.4.2), if not — not
        // written.
        let cid_set = match &r.kind {
            Kind::Cid { map, .. } if old_desc.is_some_and(|d| d.contains_key(b"CIDSet")) => {
                Some(flate(&dict::cid_set(map))?)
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
        // `/Flags` by reference or as a fraction — the value by reference, the integer part (as
        // `info.rs`).
        let old_flags = old_desc
            .and_then(|d| d.get(b"Flags"))
            .and_then(|o| scan::resolve(doc, o))
            .and_then(|o| match o {
                Object::Int(i) => Some(i),
                Object::Real(r) => Some(r.value() as i64),
                _ => None,
            });
        let desc = match holder.get(b"FontDescriptor") {
            Some(Object::Ref(d)) => {
                let edited = dict::descriptor(old_desc, old_flags, &base, &r.facts, r.file);
                if holder_id.is_some() && only(d, &key, &holders) {
                    in_place.insert(
                        *d,
                        Edit {
                            dict: edited,
                            program: p,
                            cid_set: cid_set.clone(),
                        },
                    );
                    Desc::Shared(*d)
                } else {
                    Desc::Own(edited)
                }
            }
            Some(Object::Dict(inline)) => Desc::Inline(dict::descriptor(
                Some(inline),
                old_flags,
                &base,
                &r.facts,
                r.file,
            )),
            _ => Desc::Own(dict::descriptor(None, None, &base, &r.facts, r.file)),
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
                if let Some(Object::Ref(old)) = holder.get(k) {
                    let kept = matches!(&desc, Desc::Shared(d) if d == old);
                    if !kept {
                        removed.insert(*old);
                    }
                }
            }
        }
        if acro.contains(&r.id) {
            report.acroform.push(r.id);
        }
        let (glyphs, bytes) = built.get(p).map_or((0, 0), |b| (b.glyphs, b.bytes.len()));
        report.embedded.push(Embedded {
            font: r.id,
            class: r.class,
            symbolic: r.symbolic,
            program: None,
            glyphs,
            bytes,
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
                    .map(|m| flate(&dict::to_unicode(m)))
                    .transpose()?;
                (
                    dict::font(&source, &base, widths.as_deref()),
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
                let gid_map = gid_maps.get(&r.id).map(|m| flate(m)).transpose()?;
                let cid = CidPlan {
                    place,
                    dict: dict::cid_font(&holder, &base),
                    gid_map: gid_map.unwrap_or_default(),
                    cid_set,
                };
                let tounicode = tounicode.as_ref().map(|t| flate(t)).transpose()?;
                (dict::type0(&source, &base), tounicode, Some(cid))
            }
        };
        plans.push(Plan {
            id: r.id,
            dict,
            desc,
            tounicode,
            program: p,
            cid,
        });
    }
    // Unreachable (T14): the removed references whose owners are all edited font dictionaries,
    // descendants and descriptors in place.
    let edited: BTreeSet<ObjId> = ready
        .iter()
        .map(|r| r.id)
        .chain(places.values().filter_map(|p| match p {
            Place::Same(c) => Some(*c),
            _ => None,
        }))
        .chain(in_place.keys().copied())
        .collect();
    let orphan = |id: &ObjId, owners: &BTreeSet<ObjId>| {
        graph
            .parents
            .get(id)
            .is_some_and(|set| set.iter().all(|q| owners.contains(q)))
    };
    let mut gone: BTreeSet<ObjId> = removed
        .iter()
        .filter(|id| !in_place.contains_key(id) && !edited.contains(id) && orphan(id, &edited))
        .copied()
        .collect();
    // Everything that only the unreachable held — up to a fixed point.
    loop {
        let children: Vec<ObjId> = graph
            .parents
            .iter()
            .filter(|(child, set)| !gone.contains(child) && set.iter().all(|q| gone.contains(q)))
            .map(|(child, _)| *child)
            .collect();
        if children.is_empty() {
            break;
        }
        gone.extend(children);
    }
    report.unreachable = gone.len();
    Ok(Prepared {
        report,
        programs,
        in_place,
        plans,
    })
}

#[cfg(test)]
mod tests;
