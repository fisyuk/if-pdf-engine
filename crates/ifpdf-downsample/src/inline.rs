//! Inline images: the whole `BI … EI` as one span replacement in place of the stream (`Rewrite`
//! with `Scope::Object`), keys — the abbreviations of Tables 91–92, a check of a false `EI` before
//! writing, re-reading the operators of the stream after the transaction.
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use ifpdf_content::Span;
use ifpdf_content::edit::{OpRecord, OpTarget, Prepared, Rewrite, Scope, each_operator};
use ifpdf_cos::lexer::{boundary, delimiter, whitespace};
use ifpdf_image::encode::{Encoded, Shape};
use ifpdf_model::{Dict, Document, Name, ObjId, Object};

use crate::shared::Again;
use crate::{Error, Place, READ_AGAIN, Reason, Target, codes};

/// The dictionary and the data length of an inline image in the input; document version 2.0 (`/L`,
/// §8.9.7); why new data cannot be written back, if they cannot.
pub(crate) struct InlineSrc {
    pub dict: Dict,
    pub before: u64,
    pub v20: bool,
    pub unwritable: Option<&'static str>,
}

/// Replacement of one inline image: the span `BI … EI`, the new bytes and the expected tail (`ID …
/// EI`).
pub(crate) struct InlineChange {
    pub target: Target,
    pub span: Span,
    /// The page (from 1) if the stream is part of `/Contents`: re-reading is by page.
    pub page: Option<usize>,
    pub bytes: Vec<u8>,
    pub tail: Vec<u8>,
}

/// The inline image end rule of `ifpdf-content`: in data with a filter the end is the first `EI`
/// preceded by white space (or the start of the data) and followed by white space, a delimiter or
/// the end of the data (the writer puts an LF after the data). Without a filter the end is by
/// length `H · ⌈W · components · BPC / 8⌉`, and an `EI` in the data does not move it.
///
pub(crate) fn false_ei(data: &[u8], filtered: bool) -> bool {
    filtered
        && data.windows(2).enumerate().any(|(at, pair)| {
            pair == b"EI"
                && (at == 0 || whitespace(data[at - 1]))
                && data.get(at + 2).is_none_or(|b| boundary(*b))
        })
}

/// Abbreviation of a filter name (Table 92).
fn short_filter(name: &Name) -> Name {
    match name.as_bytes() {
        b"FlateDecode" => Name::new("Fl"),
        b"DCTDecode" => Name::new("DCT"),
        b"CCITTFaxDecode" => Name::new("CCF"),
        _ => name.clone(),
    }
}

/// Set the key as the abbreviation `short`, removing the full name `long`; `None` — remove both.
fn set(d: &mut Dict, short: &str, long: &[u8], value: Option<Object>) {
    d.remove(long);
    match value {
        Some(v) => {
            d.insert(Name::new(short), v);
        }
        None => {
            d.remove(short.as_bytes());
        }
    }
}

/// The new dictionary of an inline image (T10): `/W`, `/H`, `/BPC` — of the output, `/F`, `/DP` —
/// by T7, `/L` — if the input had `/L` or `/Length` or the version is 2.0; other keys — as they
/// were.
pub(crate) fn inline_dict(dict: &Dict, shape: &Shape, enc: &Encoded, v20: bool) -> Dict {
    let mut d = dict.clone();
    set(
        &mut d,
        "W",
        b"Width",
        Some(Object::Int(i64::from(shape.width))),
    );
    set(
        &mut d,
        "H",
        b"Height",
        Some(Object::Int(i64::from(shape.height))),
    );
    set(
        &mut d,
        "BPC",
        b"BitsPerComponent",
        Some(Object::Int(i64::from(enc.bits))),
    );
    set(
        &mut d,
        "F",
        b"Filter",
        enc.filter.as_ref().map(|n| Object::Name(short_filter(n))),
    );
    set(
        &mut d,
        "DP",
        b"DecodeParms",
        enc.parms.clone().map(Object::Dict),
    );
    if v20 || dict.get(b"L").is_some() || dict.get(b"Length").is_some() {
        set(
            &mut d,
            "L",
            b"Length",
            Some(Object::Int(enc.data.len() as i64)),
        );
    }
    d
}

fn name(out: &mut Vec<u8>, n: &[u8]) {
    out.push(b'/');
    for &b in n {
        if (0x21..=0x7e).contains(&b) && !delimiter(b) && b != b'#' {
            out.push(b);
        } else {
            out.extend_from_slice(format!("#{b:02X}").as_bytes());
        }
    }
}

/// A value of the inline image dictionary (strings — hexadecimal, reals — the lexeme of the input).
fn value(out: &mut Vec<u8>, o: &Object) {
    match o {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Object::Int(i) => out.extend_from_slice(i.to_string().as_bytes()),
        Object::Real(r) => out.extend_from_slice(r.lexeme()),
        Object::Str(s) => {
            out.push(b'<');
            for b in s {
                out.extend_from_slice(format!("{b:02X}").as_bytes());
            }
            out.push(b'>');
        }
        Object::Name(n) => name(out, n.as_bytes()),
        Object::Array(a) => {
            out.push(b'[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                value(out, x);
            }
            out.push(b']');
        }
        Object::Dict(d) => {
            out.extend_from_slice(b"<<");
            for (k, v) in d.iter() {
                name(out, k.as_bytes());
                out.push(b' ');
                value(out, v);
            }
            out.extend_from_slice(b">>");
        }
        Object::Ref(r) => out.extend_from_slice(format!("{} {} R", r.num, r.r#gen).as_bytes()),
    }
}

/// The bytes `BI <dictionary> ID <data> LF EI` and the tail from `ID` to the end of `EI`.
pub(crate) fn inline_bytes(dict: &Dict, data: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut out = b"BI".to_vec();
    for (k, v) in dict.iter() {
        out.push(b' ');
        name(&mut out, k.as_bytes());
        out.push(b' ');
        value(&mut out, v);
    }
    out.push(b'\n');
    let mut tail = b"ID ".to_vec();
    tail.extend_from_slice(data);
    tail.extend_from_slice(b"\nEI");
    out.extend_from_slice(&tail);
    (out, tail)
}

/// The replacement of one image in the map of all: the lengths that all edits of the stream up to it
/// add, itself included, without the spaces after them ([`glued`]), and its new tail.
struct Edit {
    shift: i64,
    tail: Vec<u8>,
}

/// All edits of the document by the stream and the start of the span: a page reads parts that are
/// recorded under another page too.
type Edits = BTreeMap<(ObjId, u64), Edit>;

/// What an edited stream is read under: the page (from 1) it is a part of, else itself.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Carrier {
    Page(usize),
    Stream(ObjId),
}

/// The operators of a carrier: how many, and a hash over every name and, for each `BI`, its stream,
/// its place and its tail.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Sum {
    count: u64,
    hash: u64,
}

/// What re-reading one carrier after the transaction must find; a difference names `first`.
pub(crate) struct Check {
    carrier: Carrier,
    first: Target,
    expected: Sum,
}

/// The prepared write of inline images: edits, checks and the images that are written.
pub(crate) struct Batch {
    pub prepared: Prepared,
    pub checks: Vec<Check>,
    targets: Vec<Target>,
}

impl Batch {
    /// The images that are written.
    pub fn targets(&self) -> impl Iterator<Item = Target> + '_ {
        self.targets.iter().copied()
    }
}

/// Reads the operators of `carrier` one by one, as they are to be once `edits` are written.
fn read(doc: &Document, carrier: Carrier, edits: &Edits) -> Result<Sum, String> {
    let page;
    let target = match carrier {
        Carrier::Page(n) => match doc.page(n) {
            Some(Ok(p)) => {
                page = p;
                OpTarget::Page(&page)
            }
            _ => return Err(format!("page {n} did not open")),
        },
        Carrier::Stream(id) => OpTarget::Stream(id),
    };
    let (mut count, mut hash) = (0u64, DefaultHasher::new());
    // The part that is read, the spaces that the write puts into it, the end of the last edited image.
    let (mut part, mut spaces, mut end) = (None, 0i128, None);
    each_operator(doc, target, &mut |record| {
        count += 1;
        record.name.hash(&mut hash);
        if part != Some(record.span.from.stream) {
            (part, spaces) = (Some(record.span.from.stream), 0);
        }
        if end.take() == Some(record.span.from) && glued(&record) {
            spaces += 1;
        }
        if record.name.as_slice() == b"BI" {
            let (stream, at) = (record.span.from.stream.id(), record.span.from.offset);
            let before = edits.range((stream, 0)..(stream, at)).next_back();
            let shift = before.map_or(0, |(_, edit)| edit.shift);
            let old = record.inline.as_ref().map(|inline| &inline.tail);
            let edit = edits.get(&(stream, at));
            end = edit.map(|_| record.span.to);
            let tail = edit.map(|edit| &edit.tail).or(old);
            (stream, i128::from(at) + i128::from(shift) + spaces, tail).hash(&mut hash);
        }
        true
    })
    .map_err(|e| e.to_string())?;
    let hash = hash.finish();
    Ok(Sum { count, hash })
}

/// Whether `next`, which starts at the end of an edited image, is an operator glued to its `EI`
/// (`EIQ`): the write puts a space between that name and the new bytes. A delimiter there
/// (`EI/G0 gs`, `EI]`) gets none.
fn glued(next: &OpRecord) -> bool {
    let first = next.name.first();
    next.operands.is_empty() && first.is_some_and(|b| !b"()<>[]{}/%".contains(b))
}

fn rewrite<'c>(changes: impl IntoIterator<Item = &'c InlineChange>) -> Rewrite {
    let mut rw = Rewrite::new();
    for c in changes {
        rw.replace(Scope::Object, c.span, c.bytes.clone());
    }
    rw
}

fn edits(streams: &BTreeMap<ObjId, Vec<InlineChange>>) -> Edits {
    let mut out = Edits::new();
    for (&stream, list) in streams {
        let mut list: Vec<&InlineChange> = list.iter().collect();
        list.sort_by_key(|c| c.span.from.offset);
        let mut shift = 0;
        for c in list {
            shift += c.bytes.len() as i64 - (c.span.to.offset - c.span.from.offset) as i64;
            let tail = c.tail.clone();
            out.insert((stream, c.span.from.offset), Edit { shift, tail });
        }
    }
    out
}

/// Before writing: the prepared edits and what re-reading must find. A stream that an edit does not
/// accept, or one under a page or stream that is not readable: its inline images go to 'kept'
/// (damaged). So do those under a page that takes more than is left of `again`, the bytes of
/// content that may be read again.
pub(crate) fn prepare(
    doc: &Document,
    changes: Vec<InlineChange>,
    again: u64,
    kept: &mut Vec<(Target, Reason)>,
) -> Option<Batch> {
    let mut streams: BTreeMap<ObjId, Vec<InlineChange>> = BTreeMap::new();
    for c in changes {
        streams.entry(c.span.from.stream.id()).or_default().push(c);
    }
    let stream_edit = |text: &str| format!("stream edit: {text}");
    let mut keep = |list: &[InlineChange], text: &str| {
        let reason = Reason::Damaged(text.to_owned());
        kept.extend(list.iter().map(|c| (c.target, reason.clone())));
    };
    // Each preparation looks through all pages, so only where all together do not go they are tried
    // by the stream.
    let mut prepared = rewrite(streams.values().flatten()).prepare(doc).ok();
    if prepared.is_none() {
        streams.retain(|_, list| match rewrite(&*list).prepare(doc) {
            Ok(_) => true,
            Err(e) => {
                keep(list, &stream_edit(&e.to_string()));
                false
            }
        });
    }
    let carrier = |stream: ObjId, list: &[InlineChange]| {
        let page = list.iter().find_map(|c| c.page);
        page.map_or(Carrier::Stream(stream), Carrier::Page)
    };
    // Pages of different content can have one stream among their parts; each page is read whole.
    let mut again = Again::new(again);
    let carriers: BTreeSet<Carrier> = streams
        .iter()
        .map(|(id, list)| carrier(*id, list))
        .collect();
    let over = |one: &Carrier| matches!(one, Carrier::Page(n) if !again.take(doc, *n));
    let over: BTreeSet<Carrier> = carriers.into_iter().filter(over).collect();
    if !over.is_empty() {
        streams.retain(|&stream, list| {
            let goes = !over.contains(&carrier(stream, list));
            if !goes {
                keep(list, READ_AGAIN);
            }
            goes
        });
        prepared = None;
    }
    // The expectations of a carrier hold the edits of others too, so where one cannot be read all
    // are read once more without its edits. What was read is read again: the second time is the last.
    let checks = loop {
        let edits = edits(&streams);
        let mut carriers: BTreeMap<Carrier, Target> = BTreeMap::new();
        for (&stream, list) in &streams {
            carriers
                .entry(carrier(stream, list))
                .or_insert(list[0].target);
        }
        let mut checks = Vec::new();
        let mut failed: BTreeMap<Carrier, String> = BTreeMap::new();
        for (carrier, first) in carriers {
            match read(doc, carrier, &edits) {
                Ok(expected) => checks.push(Check {
                    carrier,
                    first,
                    expected,
                }),
                Err(text) => {
                    failed.insert(carrier, text);
                }
            }
        }
        if failed.is_empty() {
            break checks;
        }
        streams.retain(|&stream, list| match failed.get(&carrier(stream, list)) {
            None => true,
            Some(text) => {
                keep(list, &stream_edit(text));
                false
            }
        });
        prepared = None;
    };
    let targets: Vec<Target> = streams.values().flatten().map(|c| c.target).collect();
    if targets.is_empty() {
        return None;
    }
    let prepared = match prepared {
        Some(prepared) => prepared,
        None => match rewrite(streams.values().flatten()).prepare(doc) {
            Ok(prepared) => prepared,
            // Each stream goes alone; the new data of all together is over the limit.
            Err(e) => {
                for list in streams.values() {
                    keep(list, &stream_edit(&e.to_string()));
                }
                return None;
            }
        },
    };
    Some(Batch {
        prepared,
        checks,
        targets,
    })
}

/// After the transaction: the operators, the places of `BI` and the data are those expected; a
/// divergence — an error with code `transform.image_inline` (T10).
pub(crate) fn verify(doc: &Document, checks: &[Check]) -> Result<(), Error> {
    let mismatch = |target, text| Error::at(codes::IMAGE_INLINE, text, Place::Image(target));
    for c in checks {
        let after = read(doc, c.carrier, &Edits::new()).map_err(|e| mismatch(c.first, e))?;
        if after != c.expected {
            return Err(mismatch(
                c.first,
                format!(
                    "the operators after the writing are not those expected: {} read, {} expected",
                    after.count, c.expected.count
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ifpdf_content::edit::operators;

    use super::*;
    use crate::reads::tests::{document, document_of};

    /// The change of the first inline image of page `number` to the text `new`.
    fn first_image(doc: &Document, number: usize, new: &str) -> InlineChange {
        let page = doc.page(number).expect("a page").expect("reads");
        let list = operators(doc, OpTarget::Page(&page)).expect("operators");
        let first = list.iter().find(|record| record.inline.is_some());
        let span = first.expect("an image").span;
        InlineChange {
            target: Target::Inline {
                stream: span.from.stream.id(),
                offset: span.from.offset,
            },
            span,
            page: Some(number),
            bytes: new.as_bytes().to_vec(),
            tail: new.as_bytes()[new.find("ID").expect("ID")..].to_vec(),
        }
    }

    /// The check after the writing tells apart every way in which the operators can differ from the
    /// expected ones; what is expected comes from the document before the writing. Catches: a hash
    /// or a count that leaves one of them out; the shift of an edit lost for the image after it.
    #[test]
    fn a_wrong_writing_is_found() {
        let image = |keys: &str, data: &str| format!("BI {keys} ID {data} EI");
        let (one, two) = (image("/W 2 /H 1", "ab"), image("/W 3 /H 1", "abc"));
        let new = image("/W 1 /H 1", "z");
        let keys = "/BPC 8 /CS /G";
        let [one, two, new] = [one, two, new].map(|text| text.replace("BI", &format!("BI {keys}")));
        let page = |content: &str| document(&[("", content.as_bytes(), 0)], "/Contents 4 0 R");
        let doc = page(&format!("q {one} Q q {two} Q n"));
        let change = first_image(&doc, 1, &new);
        let target = change.target;
        let mut kept = Vec::new();
        let batch = prepare(&doc, vec![change], 0, &mut kept).expect("a batch");
        assert!(kept.is_empty(), "{kept:?}");
        let check = |content: String| verify(&page(&content), &batch.checks);
        check(format!("q {new} Q q {two} Q n")).expect("as expected");
        for wrong in [
            format!("q {new} Q q {two} Q f"),
            format!("q {new} Q q  {two} Q n"),
            format!("q {new} Q q {} Q n", two.replace("abc", "abd")),
            format!("q {} Q q {two} Q n", new.replace(" z ", " y ")),
            format!("q {new} Q q {two} Q"),
        ] {
            let error = check(wrong.clone()).expect_err(&wrong);
            assert_eq!(error.code, codes::IMAGE_INLINE, "{wrong}");
            assert_eq!(error.places, [Place::Image(target)]);
        }
    }

    /// Three pages, each with its image in a part of its own beside one part for all. The first
    /// reading of a stream is free, each further one takes its bytes; where they are spent, the
    /// image of that page stays and says so, and the page is not read. Catches: the shared part read
    /// for every page without a count; the parts of one page counted.
    #[test]
    fn a_part_that_pages_share_is_counted() {
        let image = b"BI /BPC 8 /CS /G /W 2 /H 1 ID ab EI ";
        let shared = "q Q ".repeat(50);
        let own = ("", &image[..], 0);
        let streams = [("", shared.as_bytes(), 1), own, own, own];
        let pages = [5, 6, 7].map(|own| format!("/Contents [{own} 0 R 4 0 R]"));
        let doc = document_of(&streams, &pages.each_ref().map(String::as_str));
        let run = |again: u64| {
            let new = "BI /BPC 8 /CS /G /W 1 /H 1 ID z EI";
            let changes = (1..=3).map(|number| first_image(&doc, number, new));
            let mut kept = Vec::new();
            let batch = prepare(&doc, changes.collect(), again, &mut kept).expect("a batch");
            let read: Vec<Carrier> = batch.checks.iter().map(|check| check.carrier).collect();
            let pages = read.len();
            assert!(read.into_iter().eq((1..=pages).map(Carrier::Page)));
            assert_eq!(batch.targets().count(), pages);
            (pages, kept)
        };
        let size = shared.len() as u64;
        assert_eq!(run(2 * size), (3, Vec::new()));
        let last = first_image(&doc, 3, "ID").target;
        let told = Reason::Damaged(READ_AGAIN.to_owned());
        assert_eq!(run(2 * size - 1), (2, vec![(last, told)]));
    }
}
