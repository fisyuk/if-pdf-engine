//! Part 1 `CIDSet` built from the program (row 31; 6.3.5-3): a subset CIDFont needs a `CIDSet`
//! that identifies every CID of its program (ISO 19005-1, 6.3.5). The step makes a new stream
//! with one bit per CID (ISO 32000-1, 9.8.3.3, Table 124: the high-order bit of the first byte
//! is CID 0) and points the descriptor `/CIDSet` at it.
//!
//! CIDs of the program, as the check reads them (`checks::fonts`): `CIDFontType2` — the CIDs whose
//! `CIDToGIDMap` glyph is below `maxp` `numGlyphs`; a CID-keyed CFF — `ifpdf_font::probe::cids`.
//! CID 0 (`.notdef`, present in every program) is set too. A program that does not read, gives no
//! CIDs, or another program kind stays class `Cannot`. Part 1 `CharSet` stays class `Cannot`:
//! `ifpdf-font` gives glyph names only through a `ifpdf_content::Font` (rollback 3).
use std::collections::BTreeMap;

use ifpdf_conform::Error;
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Bytes, Dict, Name, ObjId, Object, Put, StreamData};
use ifpdf_model::{Batch, Document};

use crate::chain;
use crate::checks::Got;
use crate::checks::fonts::PROGRAM_BUDGET;
use crate::checks::fonts::sfnt;

/// The rule this step fixes (part 1).
pub(crate) const RULE: &str = "6.3.5-3";

/// Decoding budget of a `CIDToGIDMap` stream: 65 536 CIDs.
const MAP_BUDGET: usize = 1 << 17;

/// Highest CID of a `CIDSet` (CIDs are 16-bit in CFF and `CIDToGIDMap`).
const MAX_CID: u32 = 0xFFFF;

/// Decoded data of the stream `object`, a reference, at the end of its chain.
fn stream_data(
    doc: &Document,
    object: &Object,
    budget: usize,
    work: &mut Work,
) -> Result<Vec<u8>, String> {
    let Object::Ref(id) = object else {
        return Err("the stream is not a reference".into());
    };
    let (id, parsed) = chain::get(doc, *id)
        .map_err(|(_, error)| error.message.clone())?
        .ok_or_else(|| format!("object {} {} is absent", id.num, id.r#gen))?;
    let Body::Stream(stream) = &parsed.body else {
        return Err(format!("object {} {} is not a stream", id.num, id.r#gen));
    };
    let mut data = Vec::new();
    let done = doc
        .decode(stream, budget, work, |block| data.extend_from_slice(block))
        .map_err(|error| error.message.clone())?;
    if done.image.is_some() {
        return Err("the stream has an image filter".into());
    }
    Ok(data)
}

/// CIDs of the TrueType program `data` through the `CIDToGIDMap` of `cidfont`.
fn truetype_cids(
    doc: &Document,
    cidfont: &Dict,
    data: &[u8],
    work: &mut Work,
) -> Result<Vec<u32>, String> {
    let glyphs = sfnt::read(data)
        .and_then(|facts| facts.glyphs)
        .ok_or_else(|| "the TrueType program has no maxp glyph count".to_owned())?;
    let map = cidfont.get(b"CIDToGIDMap");
    let read = map.map(|map| (map, chain::read(doc, map)));
    match read
        .as_ref()
        .map(|(map, got)| (*map, got.as_ref().and_then(Got::object)))
    {
        None => Ok((0..u32::from(glyphs)).collect()),
        Some((_, Some(Object::Name(name)))) if name.as_bytes() == b"Identity" => {
            Ok((0..u32::from(glyphs)).collect())
        }
        // A stream.
        Some((map @ Object::Ref(_), None)) => {
            let map = stream_data(doc, map, MAP_BUDGET, work)?;
            let (pairs, _) = map.as_chunks::<2>();
            Ok(pairs
                .iter()
                .enumerate()
                .filter(|(cid, pair)| {
                    let gid = u16::from_be_bytes(**pair);
                    *cid == 0 || (gid != 0 && gid < glyphs)
                })
                .filter_map(|(cid, _)| u32::try_from(cid).ok())
                .collect())
        }
        Some(_) => Err("/CIDToGIDMap is neither /Identity nor a stream".into()),
    }
}

/// The descriptor of the finding object `id` and the bits of its new `CIDSet`.
pub(crate) fn fix_for(
    doc: &Document,
    id: ObjId,
    work: &mut Work,
) -> Result<(ObjId, Vec<u8>), String> {
    let (cidfont, descriptor) = super::keys::descriptor(doc, id)
        .ok_or_else(|| "the font has no indirect font descriptor".to_owned())?;
    let Some(Body::Object(Object::Dict(found))) = doc
        .get(descriptor)
        .ok()
        .flatten()
        .map(|parsed| parsed.body.clone())
    else {
        return Err("the font descriptor is not a dictionary".into());
    };
    let mut cids = if let Some(program) = found.get(b"FontFile2") {
        let data = stream_data(doc, program, PROGRAM_BUDGET, work)?;
        truetype_cids(doc, &cidfont, &data, work)?
    } else if let Some(program) = found.get(b"FontFile3") {
        let data = stream_data(doc, program, PROGRAM_BUDGET, work)?;
        let cids = ifpdf_font::probe::cids(&data);
        if cids.is_empty() {
            return Err("the CFF program gives no CIDs".into());
        }
        cids
    } else {
        return Err("the descriptor has no FontFile2 or FontFile3 program".into());
    };
    cids.push(0);
    let top = cids.iter().copied().max().unwrap_or(0);
    if top > MAX_CID {
        return Err(format!("CID {top} is over {MAX_CID}"));
    }
    let mut bits = vec![0u8; usize::try_from(top / 8 + 1).unwrap_or(1)];
    for cid in cids {
        if let Some(byte) = usize::try_from(cid / 8)
            .ok()
            .and_then(|at| bits.get_mut(at))
        {
            *byte |= 0x80 >> (cid % 8);
        }
    }
    Ok((descriptor, bits))
}

/// Add the `CIDSet` streams and point the descriptors at them; returns the number of
/// descriptors changed.
pub(crate) fn run(batch: &mut Batch<'_>, sets: &BTreeMap<ObjId, Vec<u8>>) -> Result<usize, Error> {
    for (&descriptor, bits) in sets {
        let data = StreamData::Plain(Bytes::from(bits.clone()));
        let set = batch.add(Put::Stream {
            dict: Dict::default(),
            data,
        })?;
        batch.edit(descriptor, |put| match put {
            Put::Object(Object::Dict(dict)) => {
                dict.insert(Name::new("CIDSet"), Object::Ref(set));
                Ok(())
            }
            _ => Err(ifpdf_cos::Error::new(
                ifpdf_cos::ErrorKind::Malformed,
                "the font descriptor is not a dictionary".to_owned(),
            )),
        })?;
    }
    Ok(sets.len())
}
