//! In-place edit of a packet: only the bytes of `span` (a value) or `whole` (a whole property)
//! change; the packet is not serialized again, the padding before `<?xpacket end` is not touched.
//!
use ifpdf_cos::{Error, ErrorKind};

use crate::{Encoding, Packet, Property, Value};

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

/// Text with XML 1.0 escaping for the place `place`. Characters outside `Char` of XML 1.0 (§2.2)
/// are `Unsupported`.
fn escape(text: &str, place: Place) -> Result<String, Error> {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let allowed = matches!(c, '\t' | '\n' | '\r')
            || ('\u{20}'..='\u{D7FF}').contains(&c)
            || ('\u{E000}'..='\u{FFFD}').contains(&c)
            || c >= '\u{10000}';
        if !allowed {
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

/// The bytes `bytes` with `range` replaced by `with`.
fn splice(bytes: &[u8], range: std::ops::Range<usize>, with: &[u8]) -> Result<Vec<u8>, Error> {
    let (Some(head), Some(tail)) = (bytes.get(..range.start), bytes.get(range.end..)) else {
        return Err(argument("property place is outside the packet"));
    };
    let mut out = Vec::with_capacity(head.len() + with.len() + tail.len());
    out.extend_from_slice(head);
    out.extend_from_slice(with);
    out.extend_from_slice(tail);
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
    if !matches!(property.value, Value::Text(_)) {
        return Err(unsupported(format!(
            "property {}:{} is not a simple value",
            property.prefix, property.name
        )));
    }
    let place = place(bytes, packet, property)?;
    let escaped = escape(text, place)?;
    splice(
        bytes,
        property.span.clone(),
        &encode(&escaped, packet.encoding()),
    )
}

/// Remove the property `property` of the packet `packet` (parsed from `bytes`) in place: only the
/// bytes `whole` are removed (T35). A property not from these bytes — `Argument`.
pub fn remove(bytes: &[u8], packet: &Packet, property: &Property) -> Result<Vec<u8>, Error> {
    let whole = &property.whole;
    let opens = match property.form {
        crate::Form::Element => char_at(bytes, whole.start, packet.encoding()) == Some('<'),
        crate::Form::Attribute => whole.start < whole.end,
    };
    if whole.start > whole.end || whole.end > bytes.len() || !opens {
        return Err(argument("property is not from this packet"));
    }
    splice(bytes, whole.clone(), &[])
}
