//! Operators, `ri`, inline images and limits of P4 (design "P4", step 3): `edit::each_operator`
//! over the streams the census ran in printing scopes (pages, forms, cells, Type 3 glyphs,
//! soft-mask groups, printing appearances).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_content::ColorSpace;
use ifpdf_content::edit::{OpTarget, each_operator};
use ifpdf_model::{ObjId, Object};

use crate::content::Use;
use crate::facts::Facts;
use crate::walk;

pub(crate) const UNKNOWN_OPERATOR: &str = "pdfx.content.unknown_operator";
pub(crate) const BX: &str = "pdfx.content.bx";
pub(crate) const INTEGER: &str = "pdfx.limits.integer";
pub(crate) const REAL: &str = "pdfx.limits.real";
pub(crate) const STRING: &str = "pdfx.limits.string";
pub(crate) const NAME: &str = "pdfx.limits.name";
pub(crate) const OBJECTS: &str = "pdfx.limits.objects";
pub(crate) const Q_DEPTH: &str = "pdfx.limits.q_depth";
pub(crate) const DEVICEN: &str = "pdfx.limits.devicen";
pub(crate) const CID: &str = "pdfx.limits.cid";

/// PDF Reference 1.6 tab. A.1 (equal to ISO 32000-1 tab. A.1; B0).
const OPERATORS: [&[u8]; 73] = [
    b"b", b"B", b"b*", b"B*", b"BDC", b"BI", b"BMC", b"BT", b"BX", b"c", b"cm", b"CS", b"cs", b"d",
    b"d0", b"d1", b"Do", b"DP", b"EI", b"EMC", b"ET", b"EX", b"f", b"F", b"f*", b"G", b"g", b"gs",
    b"h", b"i", b"ID", b"j", b"J", b"K", b"k", b"l", b"m", b"M", b"MP", b"n", b"q", b"Q", b"re",
    b"RG", b"rg", b"ri", b"s", b"S", b"SC", b"sc", b"SCN", b"scn", b"sh", b"T*", b"Tc", b"Td",
    b"TD", b"Tf", b"Tj", b"TJ", b"TL", b"Tm", b"Tr", b"Ts", b"Tw", b"Tz", b"v", b"w", b"W", b"W*",
    b"y", b"'", b"\"",
];
/// Abbreviated filter names of inline images, PDF Reference 1.6 tab. 4.44.
const ABBREVIATIONS: [(&[u8], &[u8]); 7] = [
    (b"AHx", b"ASCIIHexDecode"),
    (b"A85", b"ASCII85Decode"),
    (b"LZW", b"LZWDecode"),
    (b"Fl", b"FlateDecode"),
    (b"RL", b"RunLengthDecode"),
    (b"CCF", b"CCITTFaxDecode"),
    (b"DCT", b"DCTDecode"),
];
/// Tab. C.1 values (T16).
const MAX_STRING: usize = 32_767;
const MAX_NAME: usize = 127;
const MAX_REAL: f64 = 3.403e38;
const MAX_OBJECTS: usize = 8_388_607;
const MAX_Q: usize = 28;
const MAX_DEVICEN: usize = 32;
const MAX_CID: u32 = 65_535;

/// The most different words one rule lists for one stream, and the most findings of all operator
/// rules for the document: bounds of the engine, the standard has none. One content stream may
/// serve every page, and the conversion holds the list several times for each part.
const WORDS: usize = 1024;
const LISTED: usize = 16_384;

/// One finding of the operator pass.
pub(crate) struct Found {
    pub(crate) rule: &'static str,
    pub(crate) level: Level,
    pub(crate) page: u32,
    pub(crate) object: Option<ObjId>,
    pub(crate) text: String,
}

/// Findings of every operator rule, and streams that could not be read.
pub(crate) struct Ops {
    pub(crate) found: Vec<Found>,
    pub(crate) failed: Vec<String>,
}

/// The findings of the operator rules within the two bounds.
struct List {
    found: Vec<Found>,
    /// [`WORDS`] and [`LISTED`].
    words: usize,
    listed: usize,
    /// The rules that have a finding, and whether one of theirs was left out.
    rules: BTreeMap<&'static str, bool>,
}

impl List {
    fn new(words: usize, listed: usize) -> List {
        List {
            found: Vec::new(),
            words,
            listed,
            rules: BTreeMap::new(),
        }
    }

    /// Lists the finding. Past the bound a rule still lists its first one, so no verdict changes,
    /// and says once that it leaves others out.
    fn push(&mut self, mut found: Found) {
        let full = self.found.len() >= self.listed;
        match self.rules.get_mut(found.rule) {
            Some(true) => return,
            Some(over) if full => {
                *over = true;
                found.text = "the list of findings in content streams is full, the rest is not \
                              listed"
                    .to_string();
            }
            Some(_) => {}
            None => _ = self.rules.insert(found.rule, false),
        }
        self.found.push(found);
    }
}

/// The words of one stream that broke a rule.
struct Words<'l> {
    list: &'l mut List,
    page: u32,
    object: Option<ObjId>,
    /// By rule: the words listed, and whether there were more.
    seen: BTreeMap<&'static str, (BTreeSet<Vec<u8>>, bool)>,
}

impl Words<'_> {
    /// A word `key` that breaks `rule`: listed once in a stream.
    fn add(&mut self, rule: &'static str, level: Level, key: &[u8], text: &dyn Fn() -> String) {
        crate::tally::add("words", 1);
        if self.list.rules.get(rule) == Some(&true) {
            return;
        }
        let (seen, over) = self.seen.entry(rule).or_default();
        if *over || seen.contains(key) {
            return;
        }
        *over = seen.len() >= self.list.words;
        let text = if *over {
            "more than 1,024 different values in this stream, the rest is not listed".to_string()
        } else {
            seen.insert(key.to_vec());
            text()
        };
        self.list.push(Found {
            rule,
            level,
            page: self.page,
            object: self.object,
            text,
        });
    }
}

fn shown(bytes: &[u8]) -> String {
    let cut = bytes.get(..MAX_NAME).unwrap_or(bytes);
    let mut text = String::from_utf8_lossy(cut).into_owned();
    if cut.len() < bytes.len() {
        text.push('…');
    }
    text
}

/// Walk the streams of the census once.
pub(crate) fn read(facts: &Facts<'_>) -> Ops {
    let content = facts.content();
    let mut list = List::new(WORDS, LISTED);
    let mut failed = Vec::new();
    let doc = facts.doc;
    let mut targets: Vec<(u32, Option<ObjId>, bool)> = Vec::new();
    for (page, id) in &content.pages {
        targets.push((*page, *id, true));
    }
    for (id, page) in &content.streams {
        targets.push((*page, Some(*id), false));
    }
    // `ri` is prohibited in X-1:2001 and X-1a:2001 only (15930-1 annex A, T36).
    let x1 = [&crate::X1_2001, &crate::X1a2001]
        .iter()
        .any(|part| **part == *facts.part);
    for (page, id, is_page) in targets {
        if facts.cancel.is_cancelled() {
            break;
        }
        let mut words = Words {
            list: &mut list,
            page,
            object: id,
            seen: BTreeMap::new(),
        };
        let mut add = |rule: &'static str, level: Level, key: &[u8], text: &dyn Fn() -> String| {
            words.add(rule, level, key, text);
        };
        // The end of the record before, where it is an inline image.
        let mut image_end = None;
        let mut visit = |record: ifpdf_content::edit::OpRecord| {
            if facts.cancel.is_cancelled() {
                return false;
            }
            let name = record.name.as_slice();
            // An operator read apart from the `EI` it is glued to (`EIQ`) is one token of the file.
            // An operand there starts a token of its own (`EI/G0 gs`).
            let glued = image_end == Some(record.span.from) && record.operands.is_empty();
            image_end = record.inline.is_some().then_some(record.span.to);
            if glued || !OPERATORS.contains(&name) {
                let token = [if glued { &b"EI"[..] } else { b"" }, name].concat();
                add(UNKNOWN_OPERATOR, Level::Error, &token, &|| {
                    format!(
                        "operator {} outside PDF Reference 1.6 tab. A.1",
                        shown(&token)
                    )
                });
            }
            if name == b"BX" {
                add(BX, Level::Warning, b"", &|| {
                    "BX in a content stream".to_string()
                });
            }
            if x1 && name == b"ri" {
                add(walk::INTENT_FORBIDDEN, Level::Warning, b"ri", &|| {
                    "ri operator in a content stream".to_string()
                });
            }
            if name == b"ri"
                && let Some(Object::Name(intent)) = record.operands.first()
                && !walk::INTENTS.contains(&intent.as_bytes())
            {
                add(walk::INTENT, Level::Error, intent.as_bytes(), &|| {
                    format!("ri /{}", shown(intent.as_bytes()))
                });
            }
            for operand in &record.operands {
                limits(operand, 0, &mut add);
            }
            if let Some(inline) = &record.inline
                && let Some(dict) = &inline.dict
            {
                let filter = dict.get(b"F").or_else(|| dict.get(b"Filter"));
                let names: Vec<&[u8]> = match filter {
                    Some(Object::Name(n)) => vec![n.as_bytes()],
                    Some(Object::Array(items)) => items
                        .iter()
                        .filter_map(|i| match i {
                            Object::Name(n) => Some(n.as_bytes()),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                for n in names {
                    let full = ABBREVIATIONS
                        .iter()
                        .find(|(short, _)| *short == n)
                        .map_or(n, |(_, full)| *full);
                    if !walk::filter_allowed(full, crate::old(facts.part)) {
                        add(walk::FILTER, Level::Error, full, &|| {
                            format!("inline image filter /{}", shown(n))
                        });
                    }
                }
                if let Some(Object::Name(intent)) = dict.get(b"Intent")
                    && !walk::INTENTS.contains(&intent.as_bytes())
                {
                    add(walk::INTENT, Level::Error, intent.as_bytes(), &|| {
                        format!("inline image /Intent /{}", shown(intent.as_bytes()))
                    });
                }
                for (key, value) in dict.iter() {
                    limits(&Object::Name(key.clone()), 0, &mut add);
                    limits(value, 0, &mut add);
                }
            }
            true
        };
        let result = if is_page {
            match doc.page(page as usize) {
                Some(Ok(p)) => each_operator(doc, OpTarget::Page(&p), &mut visit),
                _ => continue,
            }
        } else {
            match id {
                Some(id) => each_operator(doc, OpTarget::Stream(id), &mut visit),
                None => continue,
            }
        };
        if let Err(error) = result {
            failed.push(format!("page {page}: {error}"));
        }
    }
    for (page, depth) in content.q_depth.iter().map(|(p, d, _)| (*p, *d)) {
        if depth > MAX_Q {
            list.push(Found {
                rule: Q_DEPTH,
                level: Level::Error,
                page,
                object: None,
                text: format!("q nesting {depth} > {MAX_Q}"),
            });
        }
    }
    for (page, code) in &content.cid {
        if *code > MAX_CID {
            list.push(Found {
                rule: CID,
                level: Level::Error,
                page: *page,
                object: None,
                text: format!("code {code} > {MAX_CID}"),
            });
        }
    }
    let mut devicen = BTreeSet::new();
    for Use { page, space, .. } in facts.polled(&content.uses) {
        let mut stack: Vec<&ColorSpace> = vec![space];
        while let Some(space) = stack.pop() {
            match space {
                ColorSpace::DeviceN {
                    names, alternate, ..
                } => {
                    if names.len() > MAX_DEVICEN && devicen.insert((*page, names.len())) {
                        list.push(Found {
                            rule: DEVICEN,
                            level: Level::Error,
                            page: *page,
                            object: None,
                            text: format!(
                                "DeviceN with {} components > {MAX_DEVICEN}",
                                names.len()
                            ),
                        });
                    }
                    stack.push(alternate);
                }
                ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                    stack.push(base)
                }
                ColorSpace::Separation { alternate, .. } => stack.push(alternate),
                _ => {}
            }
        }
    }
    Ops {
        found: list.found,
        failed,
    }
}

/// `pdfx.limits.objects`: counts `walk::live` only, without the content census, so a page whose
/// census fails leaves it checked.
pub(crate) fn objects(facts: &Facts<'_>, out: &mut Collector) {
    if let Some(found) = objects_over(walk::live(facts.doc.store()).len()) {
        out.finding(OBJECTS, found.level, Place::default(), found.text);
    }
}

/// `pdfx.limits.objects`: indirect objects of the file past tab. C.1.
fn objects_over(count: usize) -> Option<Found> {
    (count > MAX_OBJECTS).then(|| Found {
        rule: OBJECTS,
        level: Level::Error,
        page: 0,
        object: None,
        text: format!("{count} objects > {MAX_OBJECTS}"),
    })
}

/// Receiver of one operator finding: rule, level, key of its once-per-stream entry, text.
type Add<'a> = dyn FnMut(&'static str, Level, &[u8], &dyn Fn() -> String) + 'a;

/// Limits of one operand (T16): lengths after escapes and `#xx`.
fn limits(object: &Object, depth: usize, add: &mut Add<'_>) {
    if depth > 64 {
        return;
    }
    match object {
        Object::Int(int) if i32::try_from(*int).is_err() => {
            add(INTEGER, Level::Error, b"", &|| format!("integer {int}"))
        }
        Object::Real(real) if real.value().abs() > MAX_REAL => {
            add(REAL, Level::Error, b"", &|| {
                format!("real {}", real.value())
            })
        }
        Object::Str(bytes) if bytes.len() > MAX_STRING => add(STRING, Level::Error, b"", &|| {
            format!("string of {} bytes > {MAX_STRING}", bytes.len())
        }),
        Object::Name(name) if name.as_bytes().len() > MAX_NAME => {
            add(NAME, Level::Error, b"", &|| {
                format!(
                    "name /{} of {} bytes > {MAX_NAME}",
                    shown(name.as_bytes()),
                    name.as_bytes().len()
                )
            })
        }
        Object::Array(items) => {
            for item in items {
                limits(item, depth + 1, add);
            }
        }
        Object::Dict(dict) => {
            for (key, value) in dict.iter() {
                limits(&Object::Name(key.clone()), depth + 1, add);
                limits(value, depth + 1, add);
            }
        }
        _ => {}
    }
}

/// Findings of `rule` from the operator pass (read once per check).
pub(crate) fn report(facts: &Facts<'_>, out: &mut Collector, rule: &'static str) {
    let ops = facts.ops();
    crate::content::unrun(facts.content(), rule, out);
    for reason in &facts.content().failed {
        out.unchecked(
            rule,
            format!("page {}: {}", reason.0, reason.1),
            Cause::File,
        );
    }
    for reason in &ops.failed {
        out.unchecked(rule, reason.clone(), Cause::File);
    }
    for found in ops.found.iter().filter(|f| f.rule == rule) {
        out.finding(
            rule,
            found.level,
            Place {
                page: (found.page > 0).then_some(found.page),
                object: found.object,
                ..Place::default()
            },
            found.text.clone(),
        );
    }
}

macro_rules! rules {
    ($($name:ident => $rule:ident),* $(,)?) => {
        $(
            pub(crate) fn $name(facts: &Facts<'_>, out: &mut Collector) {
                report(facts, out, $rule);
            }
        )*
    };
}

rules!(
    unknown_operator => UNKNOWN_OPERATOR,
    bx => BX,
    integer => INTEGER,
    real => REAL,
    string => STRING,
    name => NAME,
    q_depth => Q_DEPTH,
    devicen => DEVICEN,
    cid => CID,
);

#[cfg(test)]
mod tests {
    use super::*;

    /// A rule that comes once the list is full has its first finding, and each its one last line.
    #[test]
    fn a_full_list_keeps_the_verdict() {
        let mut list = List::new(3, 5);
        for page in 1..=3 {
            let mut words = Words {
                list: &mut list,
                page,
                object: None,
                seen: BTreeMap::new(),
            };
            for index in 0..5u8 {
                let text = || index.to_string();
                words.add(UNKNOWN_OPERATOR, Level::Error, &[index], &text);
            }
            if page > 1 {
                for index in 0..3u8 {
                    words.add(NAME, Level::Error, &[index], &|| format!("name {index}"));
                }
            }
        }
        let of = |rule| -> Vec<(u32, &str)> {
            let found = list.found.iter().filter(|found| found.rule == rule);
            found
                .map(|found| (found.page, found.text.as_str()))
                .collect()
        };
        let more = "more than 1,024 different values in this stream, the rest is not listed";
        let full = "the list of findings in content streams is full, the rest is not listed";
        let own = [(1, "0"), (1, "1"), (1, "2"), (1, more), (2, "0"), (2, full)];
        assert_eq!(of(UNKNOWN_OPERATOR), own);
        assert_eq!(of(NAME), [(2, "name 0"), (2, full)]);
    }

    /// Tab. C.1: 8 388 607 indirect objects is the limit; a file past it is not built in a
    /// test (hundreds of MB), so the count is given directly.
    #[test]
    fn objects_limit() {
        assert!(objects_over(8_388_607).is_none());
        assert!(objects_over(8_388_608).is_some_and(|found| found.rule == OBJECTS));
    }
}
