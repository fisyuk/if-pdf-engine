//! Reading an image dictionary: an XObject (with references) or an inline one (with
//! abbreviations).

use ifpdf_content::Src;
use ifpdf_cos::filter::Work;
use ifpdf_model::{Chain, Dict, Document, ErrorKind, Object, Value};

use crate::Error;
use crate::data::charge;

/// The items of a long value that are looked at where the standard bounds their number and the value
/// has more, or nothing bounds it.
pub(crate) const LOOKED: usize = 1024;

/// A key's value: a direct object, borrowed from its dictionary, or an indirect one (a stream is
/// visible only for the latter). Neither holds a copy of the object.
#[derive(Clone, Debug)]
pub(crate) enum Item<'d> {
    Object(&'d Object),
    Value(Value),
}

impl<'d> Item<'d> {
    /// The element `index` of an array, dereferenced one level ([`resolve`]).
    pub fn item(&self, doc: &Document, index: usize) -> Result<Option<Item<'d>>, Error> {
        match self {
            Item::Object(object) => {
                // By the lifetime of the dictionary, not of `self`.
                let object: &'d Object = object;
                match object {
                    Object::Array(items) => match items.get(index) {
                        Some(object) => resolve(doc, object),
                        None => Ok(None),
                    },
                    _ => Ok(None),
                }
            }
            Item::Value(value) => match value.item(index) {
                Some(item) => match item.object() {
                    Some(Object::Ref(id)) => Ok(doc.value(*id)?.map(Item::Value)),
                    _ => Ok(Some(Item::Value(item))),
                },
                None => Ok(None),
            },
        }
    }

    pub fn object(&self) -> Option<&Object> {
        match self {
            Item::Object(object) => Some(object),
            Item::Value(value) => value.object(),
        }
    }

    pub fn stream(&self) -> Option<&ifpdf_model::Stream> {
        match self {
            Item::Object(_) => None,
            Item::Value(value) => value.stream(),
        }
    }

    pub fn dict(&self) -> Option<&Dict> {
        match self {
            Item::Object(object) => object.as_dict(),
            Item::Value(value) => value.dict(),
        }
    }
}

/// Dereference an object: a reference — an indirect object of the document.
pub(crate) fn resolve<'d>(doc: &Document, object: &'d Object) -> Result<Option<Item<'d>>, Error> {
    match object {
        Object::Ref(id) => Ok(doc.value(*id)?.map(Item::Value)),
        other => Ok(Some(Item::Object(other))),
    }
}

/// [`resolve`] past a reference chain (ISO 32000-2 §7.3.10): the object at the chain's end; a
/// loop refuses. Only for `/Decode` and the colour-key `/Mask`, whose gs reading is measured
/// (`s1180_p2`, `im_decode`, `im_mask`); the other keys stay one level ([`resolve`]).
pub(crate) fn resolve_end<'d>(
    doc: &Document,
    object: &'d Object,
) -> Result<Option<Item<'d>>, Error> {
    let Object::Ref(id) = object else {
        return resolve(doc, object);
    };
    match doc.follow(*id)? {
        Chain::End(end) => Ok(doc.value(end)?.map(Item::Value)),
        Chain::Loop(at) => Err(ifpdf_model::Error {
            kind: ErrorKind::Malformed,
            message: format!(
                "object {} {} refers to a reference chain that loops at object {} {}",
                id.num, id.r#gen, at.num, at.r#gen
            ),
            object: Some(*id),
            offset: None,
        }
        .into()),
    }
}

/// The object of a key with its abbreviation. An inline image takes the abbreviation where both
/// stand, as gs does (the standard gives no order); any other dictionary the full name, since
/// the abbreviations "shall not be used in image XObjects" (ISO 32000-2 8.9.7). A null value is
/// an absent key ([`held`]), so it lets the other name speak.
pub(crate) fn entry<'d>(
    doc: &Document,
    dict: &'d Dict,
    inline: bool,
    long: &[u8],
    short: &[u8],
) -> Result<Option<&'d Object>, Error> {
    let (first, second) = if inline { (short, long) } else { (long, short) };
    match held(doc, dict, first)? {
        None => held(doc, dict, second),
        found => Ok(found),
    }
}

/// The value of `key` as written, unless it is null, also through a reference: such an entry is an
/// absent one (ISO 32000-2 7.3.7, 7.3.10). A reference chain that loops is no null.
pub(crate) fn held<'d>(
    doc: &Document,
    dict: &'d Dict,
    key: &[u8],
) -> Result<Option<&'d Object>, Error> {
    let null = match dict.get(key) {
        None | Some(Object::Null) => true,
        Some(Object::Ref(id)) => match doc.follow(*id)? {
            Chain::End(end) => {
                (doc.value(end)?).is_none_or(|value| matches!(value.object(), Some(Object::Null)))
            }
            Chain::Loop(_) => false,
        },
        Some(_) => false,
    };
    Ok(dict.get(key).filter(|_| !null))
}

/// [`get`] past a reference chain ([`resolve_end`]).
pub(crate) fn get_end<'d>(
    doc: &Document,
    dict: &'d Dict,
    inline: bool,
    long: &[u8],
    short: &[u8],
) -> Result<Option<Item<'d>>, Error> {
    match entry(doc, dict, inline, long, short)? {
        Some(object) => resolve_end(doc, object),
        None => Ok(None),
    }
}

/// A key of the dictionary `dict` of an `inline` image or a stream, or its abbreviation (E13), in
/// the order of [`entry`].
pub(crate) fn get<'d>(
    doc: &Document,
    dict: &'d Dict,
    inline: bool,
    long: &[u8],
    short: &[u8],
) -> Result<Option<Item<'d>>, Error> {
    match entry(doc, dict, inline, long, short)? {
        Some(object) => resolve(doc, object),
        None => Ok(None),
    }
}

/// The notes of a `/Mask` or `/SMask` stream (`what`) for the abbreviations of `keys` (full name,
/// abbreviation) read for an absent full name: they are for inline images only (ISO 32000-2
/// 8.9.7).
pub(crate) fn abbreviations(
    doc: &Document,
    dict: &Dict,
    what: &str,
    keys: &[(&str, &str)],
) -> Result<Vec<String>, Error> {
    let mut notes = Vec::new();
    for (long, short) in keys {
        if held(doc, dict, long.as_bytes())?.is_none()
            && held(doc, dict, short.as_bytes())?.is_some()
        {
            notes.push(format!(
                "{what}: the abbreviation /{short} is for inline images only (ISO 32000-2 8.9.7): \
                 read as /{long}"
            ));
        }
    }
    Ok(notes)
}

/// The `pdf.by_standard` note of a `/Mask` or `/SMask` stream (`what`) where a full name of `keys`
/// stands beside its abbreviation with another value: the abbreviations "shall not be used in image
/// XObjects" (ISO 32000-2 8.9.7), so the full name wins, where gs takes the abbreviation. A null
/// value is an absent key ([`held`]). Two values too long to compare ([`same`]) count as different.
///
pub(crate) fn beside(
    doc: &Document,
    dict: &Dict,
    what: &str,
    keys: &[(&str, &str)],
) -> Result<Option<String>, Error> {
    let mut pairs = Vec::new();
    for (long, short) in keys {
        let (Some(full), Some(other)) = (
            held(doc, dict, long.as_bytes())?,
            held(doc, dict, short.as_bytes())?,
        ) else {
            continue;
        };
        if matches!((full, other), (Object::Ref(full), Object::Ref(other)) if full == other) {
            continue;
        }
        let (full, other) = (resolve_end(doc, full)?, resolve_end(doc, other)?);
        let equal = (full.as_ref().and_then(Item::object))
            .zip(other.as_ref().and_then(Item::object))
            .is_some_and(|(full, other)| same(full, other));
        if !equal {
            pairs.push(format!("/{long} beside /{short}"));
        }
    }
    Ok((!pairs.is_empty()).then(|| {
        format!(
            "{what}: {}: by the standard (ISO 32000-2 8.9.7) the full name is taken",
            pairs.join(", ")
        )
    }))
}

/// Whether two objects are equal, by at most [`LOOKED`] objects of each: longer ones are not.
fn same(one: &Object, other: &Object) -> bool {
    let mut left = LOOKED;
    let mut pairs = vec![(one, other)];
    while let Some(pair) = pairs.pop() {
        let Some(rest) = left.checked_sub(1) else {
            return false;
        };
        left = rest;
        match pair {
            (Object::Array(one), Object::Array(other)) => {
                if one.len() != other.len() || one.len() > left {
                    return false;
                }
                pairs.extend(one.iter().zip(other));
            }
            (Object::Dict(one), Object::Dict(other)) => {
                if one.len() != other.len() || one.len() > left {
                    return false;
                }
                for ((key, value), (name, object)) in one.iter().zip(other.iter()) {
                    if key != name {
                        return false;
                    }
                    pairs.push((value, object));
                }
            }
            (one, other) if one == other => {}
            _ => return false,
        }
    }
    true
}

/// Whether the dictionary is that of an inline image.
pub(crate) fn is_inline(src: &Src) -> bool {
    matches!(src, Src::Inline(_))
}

/// The event's image dictionary.
pub(crate) fn of(src: &Src) -> Option<&Dict> {
    match src {
        Src::Value(value) => value.dict(),
        Src::Inline(object) => object.as_dict(),
    }
}

/// Array numbers by elements (`None` — not a number); not an array — `None`. The items beyond the
/// `allowed` number, which only a wrong file has, are image work of the page, charged to `work`
/// before they are read.
pub(crate) fn numbers(
    doc: &Document,
    item: &Item<'_>,
    allowed: usize,
    work: &mut Work,
) -> Result<Option<Vec<Option<f64>>>, Error> {
    let Some(Object::Array(items)) = item.object() else {
        return Ok(None);
    };
    charge_items(work, items.len().saturating_sub(allowed))?;
    let mut out = Vec::with_capacity(items.len().min(1024));
    for object in items {
        let resolved = resolve(doc, object)?;
        out.push(resolved.as_ref().and_then(Item::object).and_then(number));
    }
    Ok(Some(out))
}

/// Charges `extra` items of an array beyond the number the standard allows to the page's image work.
pub(crate) fn charge_items(work: &mut Work, extra: usize) -> Result<(), Error> {
    match extra {
        0 => Ok(()),
        _ => charge(work, extra.saturating_mul(std::mem::size_of::<Object>())),
    }
}

pub(crate) fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// An integer value of a parameter dictionary key (a fractional notation of an integer too).
pub(crate) fn int(doc: &Document, dict: &Dict, key: &[u8]) -> Result<Option<i64>, Error> {
    let Some(object) = dict.get(key) else {
        return Ok(None);
    };
    let item = resolve(doc, object)?;
    Ok(item
        .as_ref()
        .and_then(Item::object)
        .and_then(number)
        .filter(|v| v.fract() == 0.0 && v.abs() < 9.0e15)
        .map(|v| v as i64))
}

/// A boolean value of a parameter dictionary key.
pub(crate) fn boolean(doc: &Document, dict: &Dict, key: &[u8]) -> Result<Option<bool>, Error> {
    let Some(object) = dict.get(key) else {
        return Ok(None);
    };
    Ok(
        match resolve(doc, object)?.as_ref().and_then(Item::object) {
            Some(Object::Bool(value)) => Some(*value),
            _ => None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A null value, also through references and through one to no object, reads as no key: with
    /// the other name beside it that one speaks, in a stream and in an inline image.
    #[test]
    fn a_null_key_is_an_absent_one() {
        let mut bytes = String::from("%PDF-1.7\n");
        let mut table = String::from("xref\n0 6\n0000000000 65535 f \n");
        for (index, body) in [
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Kids[]/Count 0>>",
            "null",
            "3 0 R",
            "7",
        ]
        .iter()
        .enumerate()
        {
            table += &format!("{:010} 00000 n \n", bytes.len());
            bytes += &format!("{} 0 obj {body} endobj\n", index + 1);
        }
        let start = bytes.len();
        bytes += &format!("{table}trailer<</Root 1 0 R/Size 6>>\nstartxref\n{start}\n%%EOF");
        let doc =
            Document::open(bytes.into_bytes().into(), &ifpdf_model::Limits::default()).unwrap();
        let reference = |num| Object::Ref(ifpdf_model::ObjId { num, r#gen: 0 });
        let of = |keys: &[(&str, &Object)]| {
            let mut dict = Dict::default();
            for (key, value) in keys {
                dict.insert(ifpdf_model::Name::new(*key), (*value).clone());
            }
            dict
        };
        let read = |dict: &Dict, inline| {
            let get = get(&doc, dict, inline, b"Decode", b"D").unwrap();
            let end = get_end(&doc, dict, inline, b"Decode", b"D").unwrap();
            let notes = abbreviations(&doc, dict, "/Mask", &[("Decode", "D")]).unwrap();
            format!("{get:?} {end:?} {notes:?}")
        };
        for null in [Object::Null, reference(3), reference(4), reference(9)] {
            for inline in [false, true] {
                assert_eq!(
                    read(&of(&[("Decode", &null)]), inline),
                    read(&of(&[]), inline),
                    "{null:?}, inline {inline}"
                );
                for (first, second) in [("Decode", "D"), ("D", "Decode")] {
                    for value in [Object::Int(7), reference(5)] {
                        assert_eq!(
                            read(&of(&[(first, &null), (second, &value)]), inline),
                            read(&of(&[(second, &value)]), inline),
                            "/{first} {null:?} /{second} {value:?}, inline {inline}"
                        );
                    }
                }
            }
        }
    }
}
