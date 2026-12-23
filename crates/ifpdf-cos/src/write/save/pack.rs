//! Compression and the xref stream: Flate by a new compressor for each stream; the xref
//! stream entries (§7.5.8, Table 18) with PNG Up (§7.4.4.4).
use std::io::Write as _;

use flate2::{Compression, write::ZlibEncoder};

use crate::error::{Error, malformed};
use crate::object::{Dict, Name, Object, Version};

/// FlateDecode — since PDF 1.2.
pub const FLATE: Version = Version { major: 1, minor: 2 };
/// Xref streams and object streams are from PDF 1.5 (§7.5.8.1).
pub const STREAMS: Version = Version { major: 1, minor: 5 };

/// Flate (a zlib wrapper, the default level) by a new compressor: without shared state between
/// streams (R16).
pub fn flate(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .map_err(|error| malformed(format!("Flate compression: {error}")))?;
    encoder
        .finish()
        .map_err(|error| malformed(format!("Flate compression: {error}")))
}

/// The smallest number of bytes for `value`, at least 1.
pub fn width(value: u64) -> usize {
    (8 - (value.leading_zeros() as usize) / 8).max(1)
}

/// An xref stream entry: type, field 2, field 3.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub kind: u8,
    pub field: u64,
    pub third: u64,
}

/// An xref stream: data as in the file, the decompressed size and the keys `/W`, `/Filter`,
/// `/DecodeParms`.
pub struct XrefStream {
    pub data: Vec<u8>,
    pub decoded: usize,
    pub keys: Vec<(Name, Object)>,
}

/// The data and dictionary keys of an xref stream from the entries `rows`: `/W [1 w2 w3]` of the
/// smallest widths; with `compress` — Flate with PNG Up (`/Predictor 12 /Columns w`). The result is
/// the data as in the file, the decompressed size and the keys `/W`, `/Filter`, `/DecodeParms`.
pub fn xref_stream(rows: &[Row], compress: bool) -> Result<XrefStream, Error> {
    let w2 = width(rows.iter().map(|row| row.field).max().unwrap_or(0));
    let w3 = width(rows.iter().map(|row| row.third).max().unwrap_or(0));
    let columns = 1 + w2 + w3;
    let mut plain = Vec::with_capacity(rows.len() * (columns + usize::from(compress)));
    let mut previous = vec![0u8; columns];
    let mut current = Vec::with_capacity(columns);
    for row in rows {
        current.clear();
        current.push(row.kind);
        current.extend_from_slice(row.field.to_be_bytes().get(8 - w2..).unwrap_or_default());
        current.extend_from_slice(row.third.to_be_bytes().get(8 - w3..).unwrap_or_default());
        if compress {
            plain.push(2);
            plain.extend(
                current
                    .iter()
                    .zip(&previous)
                    .map(|(byte, above)| byte.wrapping_sub(*above)),
            );
            previous.clone_from(&current);
        } else {
            plain.extend_from_slice(&current);
        }
    }
    let int = |value: usize| Object::Int(i64::try_from(value).unwrap_or(i64::MAX));
    let mut keys = vec![(
        Name::new("W"),
        Object::Array(vec![int(1), int(w2), int(w3)]),
    )];
    let decoded = plain.len();
    let data = if compress {
        keys.push((Name::new("Filter"), Object::Name(Name::new("FlateDecode"))));
        keys.push((
            Name::new("DecodeParms"),
            Object::Dict(Dict::from_pairs(vec![
                (Name::new("Predictor"), int(12)),
                (Name::new("Columns"), int(columns)),
            ])?),
        ));
        flate(&plain)?
    } else {
        plain
    };
    Ok(XrefStream {
        data,
        decoded,
        keys,
    })
}
