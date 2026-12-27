//! The rule traversals by kind. A rule submits a finding through [`Collector`]: the findings of
//! the rules that do not run in this check are dropped by the mechanism.
//!
//!
//! - [`file`] — the file structure and the bodies from all xref sections (the byte rules and the
//!   object limits, rows 1–5, 8, 10 of `requirements.md`);
//! - [`objects`] — the dictionary rules over what is reachable from the catalog and the trailer
//!   (rows 6, 7, 9, 12, 15, 36–43, 49–51); its traversal `reachable()` also gathers the metadata
//!   streams, the dictionaries with `/EF` and the `/AF` arrays for [`xmp`] and [`embedded`] (there
//!   is no second traversal);
//! - [`xmp`] — the metadata streams, the catalog packet, `/Info` ↔ XMP, `pdfaid` (rows 44, 46,
//!   47);
//! - [`embedded`] — the embedded files (row 48);
//! - [`schemas`] — the XMP extension descriptions and their indexes (row 45);
//! - [`encoding`] — the packet encoding by bytes (T38; the rule — P2b-2);
//! - [`content`] — the content pass: the set of used, the list of streams and their lexis (T3, T27,
//!   T43, T45–T47);
//! - [`graphics`] — the graphics dictionaries by the result of the pass (T44, T50–T53).
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_conform::{Cause, Collector, Error, Level, Limits, Part, Place, Scope};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Dict, ErrorKind, ObjId, Object, Parsed, RepairKind, Stream, Warning};
use ifpdf_host::Cancel;
use ifpdf_model::Document;

use crate::chain::{self, Ends, Held};
use crate::parts::Conformance;

mod color;
mod content;
mod embedded;
mod encoding;
mod file;
pub(crate) mod fonts;
mod graphics;
mod lex;
mod marked;
mod nested;
pub(crate) mod objects;
mod properties;
mod schemas;
mod structure;
mod unicode;
mod xmp;

pub use content::{ContentTimes, PageTime, times};
pub(crate) use nested::Nest;

/// The traversals of part `part` by kinds `scopes`.
pub(crate) fn run(
    doc: &Document,
    part: &'static Part,
    scopes: &[Scope],
    limits: &Limits,
    out: &mut Collector,
) -> Result<(), Error> {
    run_at(doc, part, scopes, limits, out, Nest::outer(limits))
}

/// [`run`] for a document at the place `nest` among nested checks (`checks/nested.rs`).
fn run_at(
    doc: &Document,
    part: &'static Part,
    scopes: &[Scope],
    limits: &Limits,
    out: &mut Collector,
    nest: Nest,
) -> Result<(), Error> {
    let Some(number) = crate::parts::number(part) else {
        return Ok(());
    };
    // The outer document spends the limits of the call; a nested one takes the budget of
    // the nested checks and returns the rest (`checks/nested.rs`, T137).
    let (budget, decoded) = if nest.depth == 0 {
        (
            limits.ceiling.items,
            usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX),
        )
    } else {
        nest.take()
    };
    let mut cx = Ctx {
        doc,
        number,
        level: crate::parts::conformance(part),
        cancel: out.cancel().clone(),
        out,
        budget,
        work: Work::new(decoded),
        catalog: None,
        found: Found::default(),
        shape: Shape::default(),
        intent: None,
        nest,
        ends: Ends::default(),
    };
    if scopes.contains(&Scope::Bytes) || scopes.contains(&Scope::Objects) {
        file::run(&mut cx, limits);
    }
    if !cx.stopped() && scopes.contains(&Scope::Objects) {
        objects::run(&mut cx);
        xmp::objects(&mut cx);
        embedded::run(&mut cx);
        if cx.level == Conformance::A {
            structure::run(&mut cx);
        }
    }
    if !cx.stopped() && (scopes.contains(&Scope::Bytes) || scopes.contains(&Scope::Objects)) {
        file::repairs(&mut cx);
    }
    if !cx.stopped() && scopes.contains(&Scope::Document) {
        xmp::document(&mut cx);
    }
    if !cx.stopped() && scopes.contains(&Scope::Content) {
        content::run(&mut cx, limits);
    }
    xmp::shape_note(&mut cx);
    if cx.nest.depth > 0 {
        cx.nest.put(cx.budget, cx.work.left());
    }
    Ok(())
}

/// What the traversal of the reachable (`objects::reachable`) gathered for the P2a rules.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// The traversal is cut off or an object in it is not parsed: the reason and the kind for
    /// `unchecked`.
    pub cut: Option<(String, Cause)>,
    /// The `/Metadata` stream values of the reachable dictionaries (the object number).
    pub metadata: BTreeSet<ObjId>,
    /// The dictionaries with `/EF`: the owner (the indirect object where the dictionary lies), the
    /// number of the dictionary itself (if it is indirect), a copy of the dictionary and the flag
    /// 'an element of an `/AF` array'.
    pub specs: Vec<Spec>,
    /// The object numbers that are elements of `/AF` arrays.
    pub associated: BTreeSet<ObjId>,
    /// The `/AF` arrays by reference: parsed after the traversal.
    pub af_arrays: BTreeSet<ObjId>,
    /// The object numbers at the place of a file specification (T33): the values of the
    /// `/EmbeddedFiles` tree, the `/FS` of `FileAttachment` annotations.
    pub placed: BTreeSet<ObjId>,
    /// An `/FS` by reference of dictionaries with a `/Subtype` by reference: the number of the
    /// `/Subtype` and the number of the `/FS` — the type is dereferenced after the traversal (T33).
    /// A direct `/FS` dictionary — `Spec::placed_if`.
    pub fs_by_ref: Vec<(ObjId, ObjId)>,
    /// The repairs of the bodies the traversal read, in its order.
    pub repairs: Vec<Warning>,
}

/// A file specification dictionary with `/EF`.
#[derive(Debug)]
pub(crate) struct Spec {
    pub owner: ObjId,
    pub id: Option<ObjId>,
    pub dict: Dict,
    /// A direct dictionary is an element of a direct `/AF` array.
    pub direct_af: bool,
    /// A direct dictionary at the place of a specification (T33): a value of the `/EmbeddedFiles`
    /// tree or the `/FS` of a `FileAttachment` annotation.
    pub placed: bool,
    /// A direct dictionary is the `/FS` of a dictionary with a `/Subtype` by reference (the number
    /// of the `/Subtype`): at the place if the reference leads to the name `FileAttachment`; parsed
    /// after the traversal.
    pub placed_if: Option<ObjId>,
}

/// The correctness of the packet (6.6.2.1-4; part 1 — 6.7.9-1) — for the note `pdfa.rdf_shape`.
#[derive(Debug, Default)]
pub(crate) struct Shape {
    pub checked: bool,
    pub violated: bool,
}

/// Decompression failed: the reason and the kind for `unchecked`.
#[derive(Debug)]
pub(crate) struct Stop {
    pub reason: String,
    pub cause: Cause,
}

/// The sink of the traversal findings: the check collector [`Collector`] or the timing [`Silent`]
/// — a collector cannot be built outside `ifpdf-conform`.
pub(crate) trait Out {
    /// Whether rule `rule` runs in this check.
    fn wants(&self, rule: &str) -> bool;
    fn finding(&mut self, rule: &'static str, level: Level, place: Place, text: String);
    fn unchecked(&mut self, rule: &'static str, reason: String, cause: Cause);
    fn note(&mut self, code: &'static str, text: String);
}

impl Out for Collector {
    fn wants(&self, rule: &str) -> bool {
        Collector::wants(self, rule)
    }

    fn finding(&mut self, rule: &'static str, level: Level, place: Place, text: String) {
        Collector::finding(self, rule, level, place, text);
    }

    fn unchecked(&mut self, rule: &'static str, reason: String, cause: Cause) {
        Collector::unchecked(self, rule, reason, cause);
    }

    fn note(&mut self, code: &'static str, text: String) {
        Collector::note(self, code, text);
    }
}

/// The timing silencer: all rules run, the findings and 'unchecked' are dropped.
pub(crate) struct Silent;

impl Out for Silent {
    fn wants(&self, _rule: &str) -> bool {
        true
    }

    fn finding(&mut self, _rule: &'static str, _level: Level, _place: Place, _text: String) {}

    fn unchecked(&mut self, _rule: &'static str, _reason: String, _cause: Cause) {}

    fn note(&mut self, _code: &'static str, _text: String) {}
}

/// The state of a check: the document, the part number and the finding sink.
pub(crate) struct Ctx<'a> {
    pub doc: &'a Document,
    /// The part number 1–3 (the id prefix `pdfa<n>:`).
    pub number: u8,
    /// Conformance level of the part.
    pub level: Conformance,
    pub out: &'a mut dyn Out,
    /// The cancel flag of the check: read by [`Ctx::spend`] and by the loops outside the step budget.
    /// What a cut walk leaves is thrown away with the report.
    pub cancel: Cancel,
    /// The rest of the common step budget of the dictionary pass (`Limits::ceiling.items`).
    pub budget: u64,
    /// The common decompression budget of the check (`Limits::ceiling.decoded`): ICC profiles,
    /// metadata streams, embedded files.
    pub work: Work,
    /// The catalog packet: parsed once per check (rows 44, 46, 47).
    pub catalog: Option<Arc<xmp::Catalog>>,
    pub found: Found,
    pub shape: Shape,
    /// The PDF/A OutputIntent for the colour rules (T62): the parse of `intents()` of the objects
    /// stage or, without it, the same parse without P1 findings (`color`).
    pub intent: Option<Intent>,
    /// Place among nested checks (6.8-5): depth, opened nested files, the outer limits.
    pub nest: Nest,
    /// The ends of the references whose number alone is asked ([`Ctx::end_of`]).
    pub ends: Ends,
}

/// The PDF/A OutputIntent (T62): an `/OutputIntents` entry with `/S /GTS_PDFA1` and
/// `DestOutputProfile`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Intent {
    /// None.
    Absent,
    /// The model is the colour space field of the profile header.
    Model([u8; 4]),
    /// Present, the profile is not readable: the reason and the kind.
    Unreadable(String, Cause),
}

/// A value after dereferencing: a direct one — by borrowing, an indirect one — the parsed object of
/// the store. There is no copy: an object shared by N owners is not cloned N times.
#[derive(Clone, Debug)]
pub(crate) enum Got<'a> {
    Direct(&'a Object),
    Held(Arc<Parsed>),
}

impl Got<'_> {
    /// Not `null` (ISO 32000-1, 7.3.9: such a key is absent).
    fn is_set(&self) -> bool {
        !matches!(self.object(), Some(Object::Null))
    }

    /// The value; for a stream — `None`.
    pub fn object(&self) -> Option<&Object> {
        match self {
            Got::Direct(object) => Some(object),
            Got::Held(parsed) => match &parsed.body {
                Body::Object(object) => Some(object),
                Body::Stream(_) => None,
            },
        }
    }

    pub fn stream(&self) -> Option<&Stream> {
        match self {
            Got::Held(parsed) => match &parsed.body {
                Body::Stream(stream) => Some(stream),
                Body::Object(_) => None,
            },
            Got::Direct(_) => None,
        }
    }

    /// A dictionary value (not a stream dictionary).
    pub fn dict(&self) -> Option<&Dict> {
        self.object().and_then(Object::as_dict)
    }

    /// A dictionary value or a stream dictionary.
    pub fn any_dict(&self) -> Option<&Dict> {
        self.dict()
            .or_else(|| self.stream().map(|stream| &stream.dict))
    }

    pub fn array(&self) -> Option<&[Object]> {
        match self.object() {
            Some(Object::Array(items)) => Some(items),
            _ => None,
        }
    }

    pub fn name(&self) -> Option<&[u8]> {
        self.object().and_then(Object::as_name)
    }

    pub fn string(&self) -> Option<&[u8]> {
        match self.object() {
            Some(Object::Str(bytes)) => Some(bytes),
            _ => None,
        }
    }

    pub fn int(&self) -> Option<i64> {
        self.object().and_then(Object::as_int)
    }

    pub fn number(&self) -> Option<f64> {
        match self.object() {
            Some(Object::Int(value)) => Some(*value as f64),
            Some(Object::Real(real)) => Some(real.value()),
            _ => None,
        }
    }

    /// The weight of a value behind a reference — the cost of its full traversal or copy: the bytes
    /// of a string and a name, the elements of an array and a dictionary. For a direct value — 0:
    /// its traversal is already paid for by the traversal of the owner.
    pub fn weight(&self) -> u64 {
        match self {
            Got::Direct(_) => 0,
            Got::Held(parsed) => match &parsed.body {
                Body::Object(Object::Str(bytes)) => bytes.len().max(1) as u64,
                Body::Object(Object::Name(name)) => name.as_bytes().len().max(1) as u64,
                _ => parsed.items.max(1) as u64,
            },
        }
    }
}

/// The length limit of a 'short array' ([`Ctx::numbers`]): a box, `/Rect`, `/ByteRange`.
const SHORT: usize = 8;

impl Ctx<'_> {
    /// The rule id `pdfa<n>:<tail>` of this part; no rule in the table — `None`.
    pub fn id(&self, tail: &str) -> Option<&'static str> {
        crate::entry(&format!("pdfa{}:{tail}", self.number)).map(|entry| entry.rule.id)
    }

    /// The check is cancelled.
    pub fn stopped(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Charge `steps` steps to the common budget; not enough — `false` (the budget is zeroed). Once
    /// the check is cancelled both budgets are empty, so every walk ends as at its step cap.
    pub fn spend(&mut self, steps: u64) -> bool {
        if self.stopped() {
            self.budget = 0;
            self.work = Work::new(0);
            return false;
        }
        match self.budget.checked_sub(steps) {
            Some(left) => {
                self.budget = left;
                true
            }
            None => {
                self.budget = 0;
                false
            }
        }
    }

    /// The budget ran out: the rules `rules` are 'unchecked' (`Engine`).
    pub fn exhausted(&mut self, rules: &[&str], what: &str) {
        for rule in rules {
            self.unchecked(rule, format!("{what}: over the step cap"), Cause::Engine);
        }
    }

    /// A violation of rule `tail`.
    pub fn fail(&mut self, tail: &str, place: Place, text: impl Into<String>) {
        if let Some(id) = self.id(tail) {
            self.out.finding(id, Level::Error, place, text.into());
        }
    }

    /// Rule `tail` was not decided on this file.
    pub fn unchecked(&mut self, tail: &str, reason: impl Into<String>, cause: Cause) {
        if let Some(id) = self.id(tail) {
            self.out.unchecked(id, reason.into(), cause);
        }
    }

    /// The number of the object `object` stands for, at the end of its references; a direct value and
    /// a chain that loops have none. Each object is read for it once in a check.
    pub fn end_of(&self, object: &Object) -> Option<ObjId> {
        self.ends.id(self.doc.store(), object)
    }

    /// The object at the end of the references `object` starts (not a reference — as is; ISO
    /// 32000-1, 7.3.10). No object or a chain that loops — `None`; a broken object — `unchecked`
    /// (`File`) for rules `rules` with the read code, the result `None`.
    pub fn read<'o>(&mut self, object: &'o Object, rules: &[&str]) -> Option<Got<'o>> {
        self.open(object, rules).map(|(_, got)| got)
    }

    /// The name `object` stands for ([`Ctx::read`]); anything else — `None`.
    pub fn name_of(&mut self, object: Option<&Object>, rules: &[&str]) -> Option<Vec<u8>> {
        self.read(object?, rules)?.name().map(<[u8]>::to_vec)
    }

    /// [`Ctx::read`] with the number of the object at the end; a direct value has none.
    pub fn open<'o>(
        &mut self,
        object: &'o Object,
        rules: &[&str],
    ) -> Option<(Option<ObjId>, Got<'o>)> {
        match object {
            Object::Ref(id) => self
                .reach(*id, rules)
                .map(|(end, parsed)| (Some(end), Got::Held(parsed))),
            object => Some((None, Got::Direct(object))),
        }
    }

    /// [`Ctx::open`] once per object, whatever references name it: `None` for one in `seen`.
    pub fn fresh<'o>(
        &mut self,
        object: &'o Object,
        seen: &mut BTreeSet<ObjId>,
        rules: &[&str],
    ) -> Option<(Option<ObjId>, Got<'o>)> {
        let named = object.as_ref_id();
        if named.is_some_and(|id| !seen.insert(id)) {
            return None;
        }
        let (end, got) = self.open(object, rules)?;
        // At the end of a chain: another name of the object may have come first.
        if end != named && end.is_some_and(|id| !seen.insert(id)) {
            return None;
        }
        Some((end, got))
    }

    /// The object the reference `id` leads to; none — `None`, broken — `unchecked` for `rules`.
    pub fn load<'o>(&mut self, id: ObjId, rules: &[&str]) -> Option<Got<'o>> {
        self.reach(id, rules).map(|(_, parsed)| Got::Held(parsed))
    }

    /// [`Ctx::load`] with the number of the object at the end of the chain.
    pub fn reach(&mut self, id: ObjId, rules: &[&str]) -> Option<Held> {
        match chain::get(self.doc, id) {
            Ok(held) => held,
            Err((id, error)) => {
                let reason = format!(
                    "object {} {}: {} ({error})",
                    id.num,
                    id.r#gen,
                    error.kind.code()
                );
                for rule in rules {
                    self.unchecked(rule, reason.clone(), Cause::File);
                }
                None
            }
        }
    }

    /// The value of key `key` dereferenced ([`Ctx::read`]) — the single path for reading scalars and
    /// short arrays: `/F 5 0 R` is read as `/F 2`. No key, a reference to a missing object or `null` — `None`
    /// (ISO 32000-1, 7.3.9: `null` equals the absence of the key; 7.3.10: a reference to a missing
    /// object is `null`). A broken object — `unchecked` for `rules`.
    pub fn value<'d>(&mut self, dict: &'d Dict, key: &[u8], rules: &[&str]) -> Option<Got<'d>> {
        self.read(dict.get(key)?, rules).filter(Got::is_set)
    }

    /// The numbers of the short array of key `key` (a box, `/Rect`, `/ByteRange`): the array and
    /// its elements are dereferenced, non-numeric elements are skipped. No key or the value is not
    /// an array — `None`; an array longer than [`SHORT`] — an empty list (not a quadruple of
    /// numbers).
    pub fn numbers(&mut self, dict: &Dict, key: &[u8], rules: &[&str]) -> Option<Vec<Object>> {
        let got = self.value(dict, key, rules)?;
        let items = got.array()?;
        if items.len() > SHORT {
            return Some(Vec::new());
        }
        let mut numbers = Vec::with_capacity(items.len());
        for item in items {
            if let Some(item) = self.read(item, rules)
                && let Some(number @ (Object::Int(_) | Object::Real(_))) = item.object()
            {
                numbers.push(number.clone());
            }
        }
        Some(numbers)
    }

    /// Decompress stream `stream` (object `id`) against the common budget, at most `cap` bytes. The
    /// budget or the limit — `Engine`; a filter error and an image filter — `File`. Once per object
    /// in each role: the metadata streams and the embedded files are collected by the `Found` sets;
    /// a stream in two roles (`/Metadata` and `/EF`) is decompressed in each — against the same
    /// budget `work`.
    pub fn unpack(&mut self, id: ObjId, stream: &Stream, cap: usize) -> Result<Vec<u8>, Stop> {
        if self.stopped() {
            return Err(Stop {
                reason: "the check is cancelled".to_owned(),
                cause: Cause::Engine,
            });
        }
        unpack(self.doc, &mut self.work, id, stream, cap)
    }

    /// Charge the weight of a value behind a reference before its full traversal or copy; the
    /// budget ran out — the rules `rules` 'unchecked', the result `false`.
    pub fn charge(&mut self, got: &Got<'_>, rules: &[&str], what: &str) -> bool {
        if self.spend(got.weight()) {
            return true;
        }
        self.exhausted(rules, what);
        false
    }
}

/// [`Ctx::unpack`] without a context: against the `work` budget (the content pass keeps its own
/// accounting and in unit tests lives without a finding collector).
pub(crate) fn unpack(
    doc: &Document,
    work: &mut Work,
    id: ObjId,
    stream: &Stream,
    cap: usize,
) -> Result<Vec<u8>, Stop> {
    let budget = cap.min(work.left());
    let mut bytes = Vec::new();
    let decoded = doc.decode(stream, budget, work, |block| {
        bytes.extend_from_slice(block);
    });
    let place = format!("stream {} {}", id.num, id.r#gen);
    match decoded {
        Ok(decoded) if decoded.image.is_some() => Err(Stop {
            reason: format!("{place}: image filter"),
            cause: Cause::File,
        }),
        Ok(_) => Ok(bytes),
        Err(error) if error.kind == ErrorKind::Limit => Err(Stop {
            reason: format!(
                "{place}: over the decompression budget ({})",
                error.kind.code()
            ),
            cause: Cause::Engine,
        }),
        Err(error) => Err(Stop {
            reason: format!("{place}: cannot be decompressed ({})", error.kind.code()),
            cause: Cause::File,
        }),
    }
}

/// The place of a finding: an object.
pub(crate) fn at(object: Option<ObjId>) -> Place {
    Place {
        object,
        ..Place::default()
    }
}

/// Whether the warning is a repair of the file syntax.
pub(crate) fn repair(warning: &Warning) -> bool {
    RepairKind::ALL
        .iter()
        .any(|kind| kind.code() == warning.code)
}

/// The place of a finding: an object and a key.
pub(crate) fn at_key(object: Option<ObjId>, key: &str) -> Place {
    Place {
        object,
        key: Some(key.to_owned()),
        ..Place::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_cos::Bytes;

    /// Counts the findings. An `unchecked` is no reading: an empty budget gives it too, and the
    /// collector of a cancelled check takes neither.
    #[derive(Default)]
    struct Count(usize);

    impl Out for Count {
        fn wants(&self, _rule: &str) -> bool {
            true
        }

        fn finding(&mut self, _: &'static str, _: Level, _: Place, _: String) {
            self.0 += 1;
        }

        fn unchecked(&mut self, _: &'static str, _: String, _: Cause) {}

        fn note(&mut self, _: &'static str, _: String) {}
    }

    /// One page with a content stream; its `/Metadata` holds an odd hexadecimal string and an
    /// `/LZWDecode` filter: a finding of the bodies and one of the reachable objects. No object has
    /// a line end after `obj`: a finding of the bodies that does not need [`lex::scan`].
    fn small() -> Document {
        let mut bytes = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for body in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Metadata 5 0 R >>",
            "<< /Length 4 >>\nstream\nq Q \nendstream",
            "<< /Odd <0> /Filter /LZWDecode /Length 1 >>\nstream\nx\nendstream",
        ] {
            offsets.push(bytes.len());
            let number = offsets.len();
            bytes.extend_from_slice(format!("{number} 0 obj {body}\nendobj\n").as_bytes());
        }
        let xref = bytes.len();
        bytes.extend_from_slice(b"xref\n0 6\n0000000000 65535 f\r\n");
        for offset in offsets {
            bytes.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
        }
        bytes.extend_from_slice(
            format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap()
    }

    /// `phase` on [`small`] under `cancel`: its findings and what it read.
    fn phase(
        cancel: &Cancel,
        phase: impl Fn(&mut Ctx<'_>, &ifpdf_cos::File) -> usize,
    ) -> (usize, usize) {
        let doc = small();
        let limits = Limits::default();
        let mut out = Count::default();
        let mut cx = Ctx {
            doc: &doc,
            number: 2,
            level: Conformance::B,
            cancel: cancel.clone(),
            out: &mut out,
            budget: limits.ceiling.items,
            work: Work::new(usize::MAX),
            catalog: None,
            found: Found::default(),
            shape: Shape::default(),
            intent: None,
            nest: Nest::outer(&limits),
            ends: Ends::default(),
        };
        let read = phase(&mut cx, doc.store().file().unwrap());
        (out.0, read)
    }

    /// A phase with a loop of its own, entered with a set flag, reads nothing.
    ///
    #[test]
    fn a_set_flag_reads_nothing() {
        let unset = Cancel::new();
        let set = Cancel::new();
        set.cancel();
        let bodies = |cancel: &Cancel| {
            phase(cancel, |cx, file| {
                file::bodies(cx, file);
                0
            })
        };
        assert!(bodies(&unset).0 > 0);
        assert_eq!(bodies(&set), (0, 0), "file::bodies");
        let objects = |cancel: &Cancel| {
            phase(cancel, |cx, _| {
                objects::run(cx);
                cx.found.metadata.len()
            })
        };
        let read = objects(&unset);
        assert!(read.0 > 0 && read.1 == 1, "{read:?}");
        assert_eq!(objects(&set), (0, 0), "objects");
        let repairs = |cancel: &Cancel| {
            phase(cancel, |cx, _| {
                cx.found.repairs = RepairKind::ALL
                    .iter()
                    .map(|kind| Warning {
                        code: kind.code(),
                        text: String::new(),
                        object: None,
                        offset: None,
                    })
                    .collect();
                file::repairs(cx);
                0
            })
        };
        assert_eq!(repairs(&unset).0, RepairKind::ALL.len());
        assert_eq!(repairs(&set), (0, 0), "file::repairs");
        let content = |cancel: &Cancel| {
            phase(cancel, |cx, _| {
                let mut meter = content::Meter {
                    budget: &mut cx.budget,
                    work: &mut cx.work,
                    cancel: &cx.cancel,
                };
                let pass = content::pass(cx.doc, 2, &Limits::default(), &mut meter);
                pass.lexis.len() + pass.streams.len() + pass.cut.len()
            })
        };
        assert_eq!(content(&unset).1, 2, "one stream, listed and lexed");
        assert_eq!(content(&set), (0, 0), "the content pass");
        assert!(lex::scan(b"<< /A 1 >>", 0, &unset).bytes > 0);
        assert_eq!(lex::scan(b"<< /A 1 >>", 0, &set).bytes, 0, "Lexer");
    }
}
