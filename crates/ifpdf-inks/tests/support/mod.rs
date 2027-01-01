//! Common to the tests of `ifpdf-inks`: an edit by ticket, the plates of our own renderer, a
//! search of names in the output objects (as `census.py --find`).
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::Entry;
use ifpdf_inks::{Applied, Error, Ticket, apply, plan};
use ifpdf_model::{Body, Bytes, Dict, Document, EditOptions, ObjId, Object, SaveOptions, Saved};
use ifpdf_render::{Options, Samples, render};

pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default())
        .expect("the file opens")
}

/// Result of the edit: the output bytes (without edits — the input itself), the report, the write.
pub struct Edited {
    pub bytes: Vec<u8>,
    pub applied: Applied,
    pub saved: Option<Saved>,
    pub changed: BTreeSet<ObjId>,
    pub holders: BTreeSet<ObjId>,
}

/// The plan, the edit in one transaction and the write; an empty plan — the input byte for byte.
pub fn edit(bytes: &[u8], ticket: &Ticket) -> Result<Edited, Error> {
    let mut doc = open(bytes);
    let plan = plan(&doc, ticket)?;
    let applied = apply(&mut doc, &plan, &EditOptions::default())?;
    let changed: BTreeSet<ObjId> = doc.store().changed().collect();
    let holders: BTreeSet<ObjId> = applied.objects.iter().copied().collect();
    if plan.is_empty() {
        return Ok(Edited {
            bytes: bytes.to_vec(),
            applied,
            saved: None,
            changed,
            holders,
        });
    }
    let saved = doc.save(&SaveOptions::default()).expect("entry");
    Ok(Edited {
        bytes: saved.bytes.to_vec(),
        applied,
        saved: Some(saved),
        changed,
        holders,
    })
}

/// The error code of an edit and that the document in memory is as before: the write after a
/// refusal equals the write of the untouched.
pub fn refused(bytes: &[u8], ticket: &Ticket) -> String {
    let mut doc = open(bytes);
    let before = doc.save(&SaveOptions::default()).expect("entry").bytes;
    let error = match plan(&doc, ticket) {
        Err(error) => error,
        Ok(plan) => apply(&mut doc, &plan, &EditOptions::default()).expect_err("refusal"),
    };
    assert!(
        doc.store().changed().next().is_none(),
        "the document is as before"
    );
    let after = doc.save(&SaveOptions::default()).expect("entry").bytes;
    assert_eq!(before, after, "the entry after a refusal = the input entry");
    error.code.to_string()
}

pub fn codes(applied: &Applied) -> Vec<&'static str> {
    applied
        .warnings
        .iter()
        .map(|warning| warning.code)
        .collect()
}

/// The plates of all pages: (name, 8 bit samples) in order, 'draft' (the not ready — bypassed, the
/// same on input and output).
pub fn plates(bytes: &[u8]) -> Vec<Vec<(String, Vec<u8>)>> {
    plates_device(bytes, &[])
}

/// Plates with inks that are not on the device (the reference of the replacement).
///
pub fn plates_device(bytes: &[u8], unavailable: &[&str]) -> Vec<Vec<(String, Vec<u8>)>> {
    plates_by(bytes, unavailable, None)
}

/// [`plates_device`] of the printing condition `profile`, DeviceCMYK and the output; the built-in one
/// by default.
pub fn plates_by(
    bytes: &[u8],
    unavailable: &[&str],
    profile: Option<&[u8]>,
) -> Vec<Vec<(String, Vec<u8>)>> {
    let doc = open(bytes);
    let mut options = Options::new(72);
    options.draft = true;
    if let Some(profile) = profile {
        options.profiles = ifpdf_render::Profiles::new(
            ifpdf_color::builtin_gray_profile().into(),
            ifpdf_color::builtin_rgb_profile().into(),
            profile.into(),
            profile.into(),
        );
    }
    options.unavailable = unavailable
        .iter()
        .map(|name| name.as_bytes().to_vec())
        .collect();
    (1..=doc.page_count())
        .map(|number| {
            let page = doc.page(number).expect("page").expect("page");
            let rendered = render(&doc, &page, &options).expect("render");
            rendered
                .plates
                .planes
                .iter()
                .map(|plane| {
                    let samples = match &plane.samples {
                        Samples::U8(data) => data.clone(),
                        Samples::U16(data) => data.iter().map(|v| (v >> 8) as u8).collect(),
                    };
                    (ifpdf_info::name(plane.name.as_bytes()), samples)
                })
                .collect()
        })
        .collect()
}

/// Hits of a name (as `census.py --find`): `hits` — a name-value or a dictionary key outside
/// `/PieceInfo` and the private objects; `piece` — inside them; `strings` — a `/DeviceColorant`
/// string equal to the name as text.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Hits {
    pub hits: usize,
    pub piece: usize,
    pub strings: usize,
    pub objects: BTreeSet<u32>,
}

pub fn find(bytes: &[u8], name: &[u8], private: &[u32]) -> Hits {
    let doc = open(bytes);
    let mut hits = Hits::default();
    let file = doc.store().file().expect("file");
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            Entry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let Some(parsed) = doc.get(id).expect("object") else {
            continue;
        };
        let piece = private.contains(&number);
        match &parsed.body {
            Body::Object(object) => count(object, name, piece, number, &mut hits),
            Body::Stream(stream) => count_dict(&stream.dict, name, piece, number, &mut hits),
        }
    }
    hits
}

fn count(object: &Object, name: &[u8], piece: bool, number: u32, hits: &mut Hits) {
    match object {
        Object::Name(found) if found.as_bytes() == name => {
            if piece {
                hits.piece += 1;
            } else {
                hits.hits += 1;
                hits.objects.insert(number);
            }
        }
        Object::Array(items) => {
            for item in items {
                count(item, name, piece, number, hits);
            }
        }
        Object::Dict(dict) => count_dict(dict, name, piece, number, hits),
        _ => {}
    }
}

fn count_dict(dict: &Dict, name: &[u8], piece: bool, number: u32, hits: &mut Hits) {
    for (key, value) in dict.iter() {
        let inner = piece || key.as_bytes() == b"PieceInfo";
        if key.as_bytes() == name {
            if inner {
                hits.piece += 1;
            } else {
                hits.hits += 1;
                hits.objects.insert(number);
            }
        }
        if key.as_bytes() == b"DeviceColorant"
            && let Object::Str(bytes) = value
            && ifpdf_info::text(bytes) == ifpdf_info::name(name)
        {
            hits.strings += 1;
        }
        count(value, name, inner, number, hits);
    }
}

/// The value of a dictionary key of object `number` of the output (for checks of places).
pub fn object(bytes: &[u8], number: u32) -> Object {
    let doc = open(bytes);
    let parsed = doc
        .get(ObjId::new(number, 0))
        .expect("object")
        .expect("present");
    match &parsed.body {
        Body::Object(object) => object.clone(),
        Body::Stream(stream) => Object::Dict(stream.dict.clone()),
    }
}

/// Raw bytes of values: number → bytes (`File::raw_value`), for streams — the data too.
pub fn raws(bytes: &[u8]) -> BTreeMap<u32, Vec<u8>> {
    let doc = open(bytes);
    let file = doc.store().file().expect("file");
    let mut out = BTreeMap::new();
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            Entry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let mut raw = file
            .raw_value(id)
            .expect("raw")
            .map(|raw| raw.to_vec())
            .unwrap_or_default();
        if let Some(parsed) = doc.get(id).expect("object")
            && let Body::Stream(stream) = &parsed.body
        {
            raw.extend_from_slice(stream.data.as_ref());
        }
        out.insert(number, raw);
    }
    out
}

/// `f` in its own thread with a time limit: a hang — a red test, not an endless run.
pub fn within<T: Send + 'static>(seconds: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(std::time::Duration::from_secs(seconds)) {
        Ok(value) => value,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            panic!("hung: no result in {seconds} s")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            panic!("a panic instead of a result")
        }
    }
}

/// The twins of a body whose numbers `~1~` are marked: with the numbers in place, and with a
/// reference for each to an object of its own, those from 60 on.
pub fn by_reference(body: &str) -> (String, String, Vec<(u32, Vec<u8>)>) {
    let (mut direct, mut referring) = (String::new(), String::new());
    let mut numbers = Vec::new();
    for (index, part) in body.split('~').enumerate() {
        direct.push_str(part);
        if index % 2 == 0 {
            referring.push_str(part);
        } else {
            let number = 60 + numbers.len() as u32;
            referring.push_str(&format!("{number} 0 R"));
            numbers.push((number, part.as_bytes().to_vec()));
        }
    }
    assert!(!numbers.is_empty(), "no marked number: {body}");
    (direct, referring, numbers)
}
