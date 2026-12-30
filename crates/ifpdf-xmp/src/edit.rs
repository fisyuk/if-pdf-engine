//! In-place edit of a packet: only the bytes of `span` (a value) or `whole` (a whole property)
//! change; the packet is not serialized again, the padding before `<?xpacket end` is not touched.
//! [`insert`] adds properties without touching a byte of the packet.
use ifpdf_cos::{Error, ErrorKind};

use crate::{Encoding, Packet, Property, Value, write};

/// Where the value stands: in the content of an element or in an attribute value.
#[derive(Clone, Copy)]
enum Place {
    Content,
    Attribute,
}

fn argument(message: &str) -> Error {
    Error::new(ErrorKind::Argument, message)
}

fn unsupported(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported, message)
}

/// The input character that starts at byte `at`, in the encoding of the packet.
fn char_at(bytes: &[u8], at: usize, encoding: Encoding) -> Option<char> {
    let unit = match encoding {
        Encoding::Utf8 => return bytes.get(at).map(|&byte| char::from(byte)),
        Encoding::Utf16Be => u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]),
        Encoding::Utf16Le => u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]),
    };
    char::from_u32(u32::from(unit))
}

/// The place of a value by the character right after `span`: `<` is an end tag (content), a quote
/// is the end of an attribute value; `/` is an empty tag `<p/>`, no text can be written into it.
fn place(bytes: &[u8], packet: &Packet, property: &Property) -> Result<Place, Error> {
    let span = &property.span;
    if span.start > span.end || span.end > bytes.len() || property.whole.end > bytes.len() {
        return Err(argument("property span is outside the packet"));
    }
    match char_at(bytes, span.end, packet.encoding()) {
        Some('<') => Ok(Place::Content),
        Some('"' | '\'') => Ok(Place::Attribute),
        Some('/') => Err(unsupported(format!(
            "property {}:{} is an empty tag, the value cannot be written in place",
            property.prefix, property.name
        ))),
        _ => Err(argument("property span is not from this packet")),
    }
}

/// A character of XML 1.0 (`Char`, §2.2).
fn allowed(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r')
        || ('\u{20}'..='\u{D7FF}').contains(&c)
        || ('\u{E000}'..='\u{FFFD}').contains(&c)
        || c >= '\u{10000}'
}

/// Whether a packet can hold `text`: every character is a `Char` of XML 1.0 (§2.2).
pub fn holds(text: &str) -> bool {
    text.chars().all(allowed)
}

/// Text with XML 1.0 escaping for the place `place`. Characters outside `Char` of XML 1.0 (§2.2)
/// are `Unsupported`.
fn escape(text: &str, place: Place) -> Result<String, Error> {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !allowed(c) {
            return Err(unsupported(format!(
                "character U+{:04X} is not written in XML 1.0",
                u32::from(c)
            )));
        }
        match (c, place) {
            ('&', _) => out.push_str("&amp;"),
            ('<', _) => out.push_str("&lt;"),
            ('>', _) => out.push_str("&gt;"),
            ('\r', _) => out.push_str("&#xD;"),
            ('"', Place::Attribute) => out.push_str("&quot;"),
            ('\'', Place::Attribute) => out.push_str("&apos;"),
            ('\t', Place::Attribute) => out.push_str("&#x9;"),
            ('\n', Place::Attribute) => out.push_str("&#xA;"),
            _ => out.push(c),
        }
    }
    Ok(out)
}

fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf16Be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        Encoding::Utf16Le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
    }
}

/// A place of the packet and the bytes that take it.
type Change = (std::ops::Range<usize>, Vec<u8>);

/// The bytes `bytes` with every place of `changes` replaced, in one pass. Places that overlap are
/// `Unsupported`: one edit would write into the text of another.
fn splice(bytes: &[u8], mut changes: Vec<Change>) -> Result<Vec<u8>, Error> {
    changes.sort_by_key(|(range, _)| (range.start, range.end));
    let more: usize = changes.iter().map(|(_, with)| with.len()).sum();
    let mut out = Vec::with_capacity(bytes.len().saturating_add(more));
    let mut done = 0;
    for (range, with) in changes {
        if range.start < done {
            return Err(unsupported("properties of the packet lie in each other"));
        }
        let gap = (bytes.get(done..range.start))
            .filter(|_| range.start <= range.end && range.end <= bytes.len())
            .ok_or_else(|| argument("property place is outside the packet"))?;
        out.extend_from_slice(gap);
        out.extend_from_slice(&with);
        done = range.end;
    }
    out.extend_from_slice(bytes.get(done..).unwrap_or_default());
    Ok(out)
}

/// Write the simple text value `text` of the property `property` of the packet `packet` (parsed
/// from `bytes`) in place: only the bytes `span` are replaced, the text is in the packet encoding
/// with XML escaping (T33). A value that is not `Text` and an empty tag `<p/>` — `Unsupported`; a
/// property not from these bytes — `Argument`.
pub fn set_text(
    bytes: &[u8],
    packet: &Packet,
    property: &Property,
    text: &str,
) -> Result<Vec<u8>, Error> {
    splice(bytes, vec![new_text(bytes, packet, property, text)?])
}

fn new_text(
    bytes: &[u8],
    packet: &Packet,
    property: &Property,
    text: &str,
) -> Result<Change, Error> {
    if !matches!(property.value, Value::Text(_)) {
        return Err(unsupported(format!(
            "property {}:{} is not a simple value",
            property.prefix, property.name
        )));
    }
    let place = place(bytes, packet, property)?;
    let escaped = escape(text, place)?;
    Ok((property.span.clone(), encode(&escaped, packet.encoding())))
}

/// Remove the property `property` of the packet `packet` (parsed from `bytes`) in place: only the
/// bytes `whole` are removed (T35). A property not from these bytes — `Argument`.
pub fn remove(bytes: &[u8], packet: &Packet, property: &Property) -> Result<Vec<u8>, Error> {
    splice(bytes, vec![removal(bytes, packet, property)?])
}

fn removal(bytes: &[u8], packet: &Packet, property: &Property) -> Result<Change, Error> {
    let whole = &property.whole;
    let opens = match property.form {
        crate::Form::Element => char_at(bytes, whole.start, packet.encoding()) == Some('<'),
        crate::Form::Attribute => whole.start < whole.end,
    };
    if whole.start > whole.end || whole.end > bytes.len() || !opens {
        return Err(argument("property is not from this packet"));
    }
    Ok((whole.clone(), Vec::new()))
}

/// Insert `properties` into the packet `packet` (parsed from `bytes`) as one new `rdf:Description`
/// with the `rdf:about` of the packet and its own namespace declarations, before the last end tag of
/// `rdf:RDF`, in the packet encoding; every byte of `bytes` stays. The insertion lies behind every
/// property, so the places of `packet` still hold in the result. A packet without that end tag and
/// text XML 1.0 cannot hold — `Unsupported`; a packet not from these bytes — `Argument`. A property
/// the packet has already is then there twice: [`edit`] removes the old one in the same pass.
pub fn insert(bytes: &[u8], packet: &Packet, properties: &[Property]) -> Result<Vec<u8>, Error> {
    splice(bytes, vec![insertion(bytes, packet, properties)?])
}

/// [`set_text`] (a text) and [`remove`] (`None`) of each property of `changes` and the [`insert`] of
/// `new`, in one pass over the packet, however many the changes are. Properties that lie in each
/// other (an `rdf:RDF` inside a property) — `Unsupported`.
pub fn edit(
    bytes: &[u8],
    packet: &Packet,
    changes: &[(&Property, Option<&str>)],
    new: &[Property],
) -> Result<Vec<u8>, Error> {
    let mut all = Vec::with_capacity(changes.len() + 1);
    for (property, text) in changes {
        all.push(match text {
            Some(text) => new_text(bytes, packet, property, text)?,
            None => removal(bytes, packet, property)?,
        });
    }
    if !new.is_empty() {
        all.push(insertion(bytes, packet, new)?);
    }
    splice(bytes, all)
}

fn insertion(bytes: &[u8], packet: &Packet, properties: &[Property]) -> Result<Change, Error> {
    let at = packet
        .rdf
        .end
        .ok_or_else(|| unsupported("the packet has no end tag of rdf:RDF"))?;
    if char_at(bytes, at, packet.encoding()) != Some('<') {
        return Err(argument("the packet is not from these bytes"));
    }
    let text = write::description_of(&packet.rdf.about, properties)?;
    if !holds(&text) {
        return Err(unsupported(
            "a character of a value is not written in XML 1.0",
        ));
    }
    Ok((at..at, encode(&text, packet.encoding())))
}
