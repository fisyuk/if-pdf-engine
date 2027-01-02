//! Reading objects by the run: only through `Document::get`, `value` and the model API, with the
//! run memory by `ObjId`.
use ifpdf_model::{Chain, Error, ErrorKind, Name, ObjId, Object, Value};

use crate::IccHeader;
use crate::color::ink_name;
use crate::colorants::Follow;

/// The elements of a list a holder goes through uncharged ([`Reads::again`]): a list this short
/// costs a constant, as the names of a DeviceN.
pub(crate) const FREE: usize = 64;

/// Dereferencing through the run memory.
pub(crate) trait Reads {
    /// An indirect object as a value; `None` means the object is missing (§7.3.10).
    fn fetch(&mut self, id: ObjId) -> Result<Option<Value>, Error>;

    /// Where the reference `id` leads past a reference chain: [`ifpdf_model::Document::follow`],
    /// with the document's end memo. By default the reference's own object: a reader that does
    /// not follow chains (the content edits) reads one level, as before.
    fn follow(&mut self, id: ObjId) -> Result<Chain, Error> {
        Ok(Chain::End(id))
    }

    /// The header of an ICCBased profile stream ([`crate::icc_header`]) where the space is read as
    /// gs reads it; unknown keeps the reading without the header. By default unknown.
    ///
    fn profile_header(&mut self, _profile: &Value) -> IccHeader {
        IccHeader::Unknown
    }

    /// The ink of the written colorant name `written` ([`ink_name`]). A reader that keeps the inks
    /// of the names it met ([`crate::memo::InkNames`]) gives one copy for one name object, however
    /// many spaces name it. By default made here.
    fn ink(&mut self, written: &Name) -> Result<Name, Error> {
        Ok(ink_name(written))
    }

    /// The parse goes through `elements` elements of a list again ([`crate::space`]): the work of a
    /// run takes them. By default nothing counts them.
    fn walked(&mut self, _elements: usize) -> Result<(), Error> {
        Ok(())
    }

    /// The array or dictionary `list` is about to be gone through, `elements` of it. More than
    /// `free` are charged, all of them, at each walk after the first: the first was charged as the
    /// object was read. By default nothing: a reader that counts an object at each read has counted
    /// the walk.
    fn again(&mut self, _list: &Value, _elements: usize, _free: usize) -> Result<(), Error> {
        Ok(())
    }

    /// The number of components of the data colour space of an ICCBased profile stream (ICC.1:2022
    /// §7.2.6, header bytes 16–19: `GRAY` 1, `RGB ` 3, `CMYK` 4) from [`Reads::profile_header`];
    /// `None` is unknown: the space is read by `/N`.
    fn profile_count(&mut self, profile: &Value) -> Option<u8> {
        self.profile_header(profile).count()
    }

    /// The decoded length of an `/Indexed` lookup stream, within the run's budget; `None` is
    /// unknown (a decode error, the budget spent). By default unknown.
    fn table_len(&mut self, _lookup: &Value) -> Option<usize> {
        None
    }

    /// Whether a space whose `/N` disagrees with its profile is read as the device space of `/N`,
    /// as gs reads it under `-dPDFSTOPONERROR`. By default not.
    fn device_by_n(&self) -> bool {
        false
    }

    /// The number above `/Size` that the reference `raw` leads to past a reference chain, missing
    /// by ISO 32000-2 Table 15 where gs reads the object. By default none.
    ///
    fn size_miss(&self, _raw: &Object) -> Option<ObjId> {
        None
    }

    /// Whether a name inside a colour-space array is looked up in the `/ColorSpace` resources, as
    /// gs reads it: only at the sites of the gs reading that make the lookup. By default not.
    ///
    fn members(&self) -> bool {
        false
    }

    /// The value a `/ColorSpace` resource holds for the member name `name`, looked up as `cs`
    /// looks it up; `None`: not held. Asked only where [`Reads::members`]; by default none.
    ///
    fn space_name(&mut self, _name: &Name) -> Result<Option<Value>, Error> {
        Ok(None)
    }
}

/// [`Reads`] as the resolver of the model's `Link` border builder
/// ([`ifpdf_model::Annotation::link_view`]): the render reads through its run memory, so
/// what a run spends and its limits stay as they are.
pub(crate) struct Bridge<'r, 'm>(pub(crate) &'r mut (dyn Reads + 'm));

impl ifpdf_model::Resolve for Bridge<'_, '_> {
    fn resolve(&mut self, value: Value) -> Result<Option<Value>, Error> {
        resolve(self.0, value)
    }

    fn loops(&mut self, value: &Value) -> Result<bool, Error> {
        Ok(loop_at(self.0, value)?.is_some())
    }
}

/// The reading of colorant names of the parse: a chain that loops refuses, as in [`resolve`].
impl Follow for Bridge<'_, '_> {
    type Error = Error;

    fn end(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        end(self.0, id)
    }

    fn ink(&mut self, name: &Name, _reference: Option<ObjId>) -> Result<Name, Error> {
        self.0.ink(name)
    }
}

/// The object at which the reference chain of `value` loops; `None`: `value` is no reference, or
/// its chain ends.
pub(crate) fn loop_at(reads: &mut dyn Reads, value: &Value) -> Result<Option<ObjId>, Error> {
    let Some(Object::Ref(id)) = value.object() else {
        return Ok(None);
    };
    Ok(match reads.follow(*id)? {
        Chain::End(_) => None,
        Chain::Loop(at) => Some(at),
    })
}

/// The value after dereferencing a reference, past a reference chain to the object at its end
/// (ISO 32000-2 §7.3.10); a reference to a missing object gives `None`. A chain that loops
/// refuses (D4).
pub(crate) fn resolve(reads: &mut dyn Reads, value: Value) -> Result<Option<Value>, Error> {
    let Some(Object::Ref(id)) = value.object() else {
        return Ok(Some(value));
    };
    end(reads, *id)
}

/// The object at the end of the reference `id`, as [`resolve`].
fn end(reads: &mut dyn Reads, id: ObjId) -> Result<Option<Value>, Error> {
    let found = reads.fetch(id)?;
    if !matches!(found.as_ref().and_then(Value::object), Some(Object::Ref(_))) {
        return Ok(found);
    }
    match reads.follow(id)? {
        Chain::End(end) => reads.fetch(end),
        Chain::Loop(at) => Err(looped(id, at)),
    }
}

/// The refusal of a reference to the object `id` whose chain loops at the object `at`.
///
pub(crate) fn looped(id: ObjId, at: ObjId) -> Error {
    Error {
        kind: ErrorKind::Malformed,
        message: format!(
            "object {} {} refers to a reference chain that loops at object {} {}",
            id.num, id.r#gen, at.num, at.r#gen
        ),
        object: Some(id),
        offset: None,
    }
}

/// A number: an integer or a real.
pub(crate) fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// A number as Ghostscript reads it: a real is the `float32` value of the gs parse, an integer is
/// exact. The second is the gs read limit (for a real |integer part| ≥ 2³¹, for an integer |n| >
/// 2³² − 1): then the value is exact, by the standard.
///
pub(crate) fn gs_number(object: &Object) -> Option<(f64, bool)> {
    match object {
        Object::Int(value) => Some((*value as f64, value.unsigned_abs() > u64::from(u32::MAX))),
        Object::Real(real) => {
            let (value, beyond) = real.gs();
            Some((
                if beyond {
                    real.value()
                } else {
                    f64::from(value)
                },
                beyond,
            ))
        }
        _ => None,
    }
}

/// The elements of a value: the value itself and everything nested: the weight of an operand on the
/// stack and of a copy of the value in the run memory.
pub(crate) fn items(object: &Object) -> usize {
    measure(object).0
}

/// The elements of a value and an estimate of its memory in bytes: the `Object` nodes, the buffers
/// of arrays and dictionaries, the bytes of names and strings (without the shared parts, the file's
/// stream data).
pub(crate) fn measure(object: &Object) -> (usize, usize) {
    const NODE: usize = std::mem::size_of::<Object>();
    const PAIR: usize = std::mem::size_of::<(ifpdf_model::Name, Object)>() + 4;
    /// A child of a node: an array and a dictionary go to the walk stack, a scalar at once.
    fn child<'a>(
        child: &'a Object,
        stack: &mut Vec<&'a Object>,
        count: &mut usize,
        bytes: &mut usize,
    ) {
        match child {
            Object::Array(_) | Object::Dict(_) => stack.push(child),
            _ => {
                *count += 1;
                *bytes += heap(child);
            }
        }
    }
    // A scalar without the walk stack (no allocation per operand).
    if !matches!(object, Object::Array(_) | Object::Dict(_)) {
        return (1, NODE + heap(object));
    }
    let mut count = 0usize;
    let mut bytes = NODE;
    let mut stack = vec![object];
    while let Some(next) = stack.pop() {
        count += 1;
        bytes += heap(next);
        match next {
            Object::Array(items) => {
                bytes += NODE * items.len();
                for item in items {
                    child(item, &mut stack, &mut count, &mut bytes);
                }
            }
            Object::Dict(dict) => {
                for (name, _) in dict.iter() {
                    bytes += PAIR + round(16 + name.as_bytes().len());
                }
                for (_, value) in dict.iter() {
                    child(value, &mut stack, &mut count, &mut bytes);
                }
            }
            _ => {}
        }
    }
    (count, bytes)
}

/// The measure of the subtree of a direct dictionary `dict`: the elements and a memory estimate in
/// bytes. This is how the run counts a direct value of a page in a foreign holder: the dictionary
/// of a direct page in `/Kids` or an inherited direct `/Resources` (R1 (b)).
///
/// The elements are by the rule `Parsed::items` of the parser: the dictionary pairs and the array
/// elements at all levels, references are not expanded, at least 1. These are the nodes of
/// [`measure`] without the dictionary itself. Without repeated keys the measure equals
/// `Parsed::items` of the same dictionary as an indirect object. With a repeated key it is smaller
/// by the whole dropped pair together with the elements of its value: the parser parses and counts
/// the dropped one, and the dictionary keeps only the first value (for `<</A 5 /A [1 2 3]>>`, by
/// 4).
///
/// The memory is as for [`measure`] of the same dictionary as a value.
pub(crate) fn subtree(dict: &ifpdf_model::Dict) -> (usize, usize) {
    const NODE: usize = std::mem::size_of::<Object>();
    const PAIR: usize = std::mem::size_of::<(ifpdf_model::Name, Object)>() + 4;
    let mut items = 0usize;
    let mut bytes = NODE;
    for (name, value) in dict.iter() {
        // The nodes of a value: the pair itself and everything nested in its value.
        let (nodes, size) = measure(value);
        items = items.saturating_add(nodes);
        bytes = bytes.saturating_add(PAIR + round(16 + name.as_bytes().len()) + size - NODE);
    }
    (items.max(1), bytes)
}

/// An estimate of the temporary memory of parsing a value of at most `items` elements: a node or a
/// dictionary pair per element with headroom for doubling the buffer on growth. It is needed when
/// the parse refused and there is no finished value for [`measure`].
pub(crate) fn bound(items: usize) -> usize {
    const NODE: usize = std::mem::size_of::<Object>();
    const PAIR: usize = std::mem::size_of::<(ifpdf_model::Name, Object)>() + 4;
    items.saturating_mul(2 * NODE.max(PAIR))
}

/// The heap bytes of a scalar value: a name is `Arc<[u8]>`, a string is a buffer.
fn heap(object: &Object) -> usize {
    match object {
        Object::Name(name) => round(16 + name.as_bytes().len()),
        Object::Str(bytes) => round(bytes.len()),
        _ => 0,
    }
}

/// The size of a heap block: a multiple of 16.
fn round(bytes: usize) -> usize {
    bytes.div_ceil(16) * 16
}

/// An estimate of the memory of a parsed object in bytes (as [`measure`]); the stream data is a
/// slice of the file, so it is not counted.
pub(crate) fn parsed_bytes(parsed: &ifpdf_model::Parsed) -> usize {
    let body = match &parsed.body {
        ifpdf_model::Body::Object(object) => measure(object).1,
        ifpdf_model::Body::Stream(stream) => stream
            .dict
            .iter()
            .map(|(name, value)| {
                std::mem::size_of::<ifpdf_model::Name>()
                    + 4
                    + round(16 + name.as_bytes().len())
                    + measure(value).1
            })
            .sum(),
    };
    std::mem::size_of::<ifpdf_model::Parsed>() + body
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_model::{Bytes, Document, Limits};

    /// A file: the catalog 1, the node 2, the page 3, the content 4; the body `body` is object 5
    /// and the direct value `/V` of object 6.
    fn file(body: &str) -> Vec<u8> {
        let objects = [
            "<</Type /Catalog /Pages 2 0 R>>".to_string(),
            "<</Type /Pages /Kids [3 0 R] /Count 1>>".to_string(),
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R>>".to_string(),
            "<</Length 0>>stream\n\nendstream".to_string(),
            body.to_string(),
            format!("<</V {}>>", body.split("stream").next().unwrap_or(body)),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
        }
        let xref = out.len();
        let size = objects.len() + 1;
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f\r\n").as_bytes());
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        out
    }

    /// `Parsed::items` of the body as indirect object 5 and the measure of the same body as a
    /// direct value in object 6; also the memory of the measure against [`measure`] of the
    /// dictionary.
    fn both(body: &str) -> (usize, usize) {
        let doc = Document::open(Bytes::from(file(body)), &Limits::default()).expect("file");
        let parsed = doc.get(ObjId::new(5, 0)).expect("parse").expect("object 5");
        let holder = doc
            .value(ObjId::new(6, 0))
            .expect("parse")
            .expect("object 6");
        let direct = holder.key(b"V").expect("/V");
        let dict = direct.dict().expect("dictionary");
        let (items, bytes) = subtree(dict);
        assert_eq!(
            bytes,
            measure(&Object::Dict(dict.clone())).1,
            "the memory of the measure is as in measure: {body}"
        );
        (parsed.items, items)
    }

    /// The measure of a direct value equals `Parsed::items` of the same body.
    #[test]
    fn subtree_matches_parsed_items() {
        for body in [
            "<<>>",
            "<</A 5>>",
            "<</A []>>",
            "<</A [1 [2 <</B 3 /C [4 5]>>]] /D <</E <<>>>> /F (s) /G /N>>",
            "<</A 7 0 R /B [7 0 R 8 0 R] /C <</D 7 0 R>>>>",
            "<</Length 3 /X [1 2] /Y <</Z 1>>>>stream\nabc\nendstream",
        ] {
            let (parsed, direct) = both(body);
            assert_eq!(direct, parsed, "{body}");
        }
    }

    /// A repeated key: the parser counts the dropped pair with its value too, the measure does not.
    #[test]
    fn subtree_skips_dropped_duplicate() {
        let (parsed, direct) = both("<</A 5 /A [1 2 3]>>");
        assert_eq!(direct + 4, parsed);
        assert_eq!(direct, 1);
    }
}
