//! Writing: bytes of replacements, glyph forms, editing of resource dictionaries in the holders,
//! freeing of the unreachable, in one transaction.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ifpdf_content::edit::{Rewrite, Scope};
use ifpdf_cos::Entry;
use ifpdf_font::{Outline, OutlineSegment};
use ifpdf_model::{Body, Bytes, Dict, Document, EditOptions, Name, ObjId, Object, Put, StreamData};

use crate::collect::{Collected, Form, Op, Piece, Site, Stroke, Type3Form};
use crate::{Error, Report, codes};

/// Number: rounding to `d` digits, then `number` (no exponent, −0 → 0).
fn num(out: &mut Vec<u8>, v: f64, d: i32) -> Result<(), Error> {
    let k = 10f64.powi(d);
    let r = (v * k).round() / k;
    ifpdf_cos::write::content::number(out, if r == 0.0 { 0.0 } else { r })
        .map_err(|e| Error::new(codes::NOT_READY, e.to_string()))
}

fn digits(base: i32, m: f64, cap: i32) -> i32 {
    let extra = if m > 1.0 { m.log10().ceil() as i32 } else { 0 };
    (base + extra.max(0)).min(cap)
}

fn apply(m: &[f64; 6], p: [f64; 2]) -> [f64; 2] {
    [
        m[0] * p[0] + m[2] * p[1] + m[4],
        m[1] * p[0] + m[3] * p[1] + m[5],
    ]
}

/// Outline path with matrix `m` and `d` digits.
fn path(out: &mut Vec<u8>, o: &Outline, m: &[f64; 6], d: i32) -> Result<(), Error> {
    let pt = |out: &mut Vec<u8>, p: [f64; 2]| -> Result<(), Error> {
        let q = apply(m, p);
        num(out, q[0], d)?;
        out.push(b' ');
        num(out, q[1], d)?;
        out.push(b' ');
        Ok(())
    };
    for s in &o.segments {
        match *s {
            OutlineSegment::Move(p) => {
                pt(out, p)?;
                out.extend_from_slice(b"m\n");
            }
            OutlineSegment::Line(p) => {
                pt(out, p)?;
                out.extend_from_slice(b"l\n");
            }
            OutlineSegment::Cubic(a, b, c) => {
                pt(out, a)?;
                pt(out, b)?;
                pt(out, c)?;
                out.extend_from_slice(b"c\n");
            }
            OutlineSegment::Close => out.extend_from_slice(b"h\n"),
        }
    }
    Ok(())
}

/// Outline points (T19): each is a degenerate subpath `x y m h`.
fn points(out: &mut Vec<u8>, o: &Outline, m: &[f64; 6], d: i32) -> Result<(), Error> {
    for p in &o.points {
        let q = apply(m, *p);
        num(out, q[0], d)?;
        out.push(b' ');
        num(out, q[1], d)?;
        out.extend_from_slice(b" m h\n");
    }
    Ok(())
}

/// Outline path and operator (R5): `f`; stroke is the points in the same path and `S`; fill and
/// stroke is `B`, the points after as a separate path and `S` (T19).
fn draw(out: &mut Vec<u8>, o: &Outline, m: &[f64; 6], d: i32, op: Op) -> Result<(), Error> {
    path(out, o, m, d)?;
    match op {
        Op::Fill => out.extend_from_slice(b"f\n"),
        Op::Stroke => {
            points(out, o, m, d)?;
            out.extend_from_slice(b"S\n");
        }
        Op::FillStroke => {
            out.extend_from_slice(b"B\n");
            if !o.points.is_empty() {
                points(out, o, m, d)?;
                out.extend_from_slice(b"S\n");
            }
        }
    }
    Ok(())
}

/// Digits of writing the stream with the largest CTM modulus `m` (T10): `cm` and a path in place.
pub(crate) fn stream_digits(m: f64) -> (i32, i32) {
    (digits(6, m, 10), digits(3, m, 9))
}

/// Numbers written with `d` digits differ by at most one unit of the last digit.
fn near(a: f64, b: f64, d: i32) -> bool {
    let k = 10f64.powi(d);
    ((a * k).round() - (b * k).round()).abs() <= 1.0
}

/// One outline with two matrices gives close numbers (R8).
fn near_path(a: &Outline, am: &[f64; 6], b: &Outline, bm: &[f64; 6], d: i32) -> bool {
    if a.key != b.key {
        return false;
    }
    let close = |p: [f64; 2]| {
        let (x, y) = (apply(am, p), apply(bm, p));
        near(x[0], y[0], d) && near(x[1], y[1], d)
    };
    a.segments.iter().all(|s| match *s {
        OutlineSegment::Move(p) | OutlineSegment::Line(p) => close(p),
        OutlineSegment::Cubic(p, q, r) => close(p) && close(q) && close(r),
        OutlineSegment::Close => true,
    }) && a.points.iter().all(|p| close(*p))
}

/// Variants of a place agree in numbers (R8): other tokens are equal, numbers within a tolerance of
/// one unit of the last written digit; the stroke form is by the key without L and by L.
pub(crate) fn near_sites(a: &Site, b: &Site, m: f64, forms: &[Form]) -> bool {
    let (dc, dp) = stream_digits(m);
    let near6 = |x: &[f64], y: &[f64], d: i32| x.iter().zip(y).all(|(p, q)| near(*p, *q, d));
    a.pieces.len() == b.pieces.len()
        && a.pieces.iter().zip(&b.pieces).all(|pq| match pq {
            (Piece::Bytes(x), Piece::Bytes(y)) => x == y,
            (Piece::Form(i, x), Piece::Form(j, y)) => i == j && near6(x, y, dc),
            (Piece::Stroke(i, x), Piece::Stroke(j, y)) => {
                let same = i == j
                    || matches!(
                        (forms.get(*i), forms.get(*j)),
                        (Some(Form::Stroke(p)), Some(Form::Stroke(q)))
                            if p.outline.key == q.outline.key
                                && p.op == q.op
                                && near6(&p.linear, &q.linear, dc)
                    );
                same && near6(x, y, dc)
            }
            (Piece::Path(o, x, p), Piece::Path(q, y, r)) => p == r && near_path(o, x, q, y, dp),
            (Piece::Clip(x), Piece::Clip(y)) => {
                x.len() == y.len()
                    && x.iter()
                        .zip(y)
                        .all(|((o, p), (q, r))| near_path(o, p, q, r, dp))
            }
            _ => false,
        })
}

pub(crate) fn form_name(n: usize, k: usize) -> Vec<u8> {
    if k == 0 {
        format!("TP{}", n + 1).into_bytes()
    } else {
        format!("TP{}_{k}", n + 1).into_bytes()
    }
}

/// Bytes of the replacement of a place.
pub(crate) fn render(pieces: &[Piece], m: f64, names: &[Vec<u8>]) -> Result<Vec<u8>, Error> {
    let (dc, dp) = stream_digits(m);
    let mut out = Vec::new();
    for p in pieces {
        match p {
            Piece::Bytes(b) => out.extend_from_slice(b),
            Piece::Form(i, mm) => {
                out.extend_from_slice(b"q ");
                for v in mm {
                    num(&mut out, *v, dc)?;
                    out.push(b' ');
                }
                out.extend_from_slice(b"cm /");
                out.extend_from_slice(names.get(*i).map_or(&b"TP"[..], Vec::as_slice));
                out.extend_from_slice(b" Do Q\n");
            }
            Piece::Stroke(i, t) => {
                out.extend_from_slice(b"q 1 0 0 1 ");
                for v in t {
                    num(&mut out, *v, dc)?;
                    out.push(b' ');
                }
                out.extend_from_slice(b"cm /");
                out.extend_from_slice(names.get(*i).map_or(&b"TP"[..], Vec::as_slice));
                out.extend_from_slice(b" Do Q\n");
            }
            Piece::Path(o, mm, op) => draw(&mut out, o, mm, dp, *op)?,
            Piece::Clip(paths) => {
                for (o, mm) in paths {
                    path(&mut out, o, mm, dp)?;
                }
                out.extend_from_slice(b"W n\n");
            }
        }
    }
    Ok(out)
}

/// Number of a dictionary entry: an integer is `Int`, otherwise `Real`.
fn real(v: f64) -> Result<Object, Error> {
    if v.fract() == 0.0 && v.abs() < 1e9 {
        return Ok(Object::Int(v as i64));
    }
    ifpdf_model::Real::new(v)
        .map(Object::Real)
        .map_err(|e| Error::new(codes::NOT_READY, e.to_string()))
}

/// Form dictionary: `/BBox`, `/Matrix`, empty `/Resources`.
fn form_dict(bbox: [f64; 4], matrix: &[f64; 6]) -> Result<Dict, Error> {
    let mut dict = Dict::default();
    dict.insert(Name::new("Type"), Object::Name(Name::new("XObject")));
    dict.insert(Name::new("Subtype"), Object::Name(Name::new("Form")));
    dict.insert(
        Name::new("BBox"),
        Object::Array(bbox.iter().map(|v| real(*v)).collect::<Result<_, _>>()?),
    );
    dict.insert(
        Name::new("Matrix"),
        Object::Array(matrix.iter().map(|v| real(*v)).collect::<Result<_, _>>()?),
    );
    dict.insert(Name::new("Resources"), Object::Dict(Dict::default()));
    Ok(dict)
}

/// Stream of a stroke form (R6): outline × Outline::matrix × L with the digits of the path in place
/// (m is the largest over the calls), points, operator; `/Matrix` is the identity; `/BBox` is the
/// box of the content with the margin r + 1.
fn stroke_stream(s: &Stroke) -> Result<Put, Error> {
    let l = s.linear;
    let lm = crate::collect::mul(&s.outline.matrix, &[l[0], l[1], l[2], l[3], 0.0, 0.0]);
    let (_, dp) = stream_digits(s.ctm);
    let mut data = Vec::new();
    draw(&mut data, &s.outline, &lm, dp, s.op)?;
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut add = |p: [f64; 2]| {
        let q = apply(&lm, p);
        b = [
            b[0].min(q[0]),
            b[1].min(q[1]),
            b[2].max(q[0]),
            b[3].max(q[1]),
        ];
    };
    for seg in &s.outline.segments {
        match *seg {
            OutlineSegment::Move(p) | OutlineSegment::Line(p) => add(p),
            OutlineSegment::Cubic(p, q, r) => {
                add(p);
                add(q);
                add(r);
            }
            OutlineSegment::Close => {}
        }
    }
    for p in &s.outline.points {
        add(*p);
    }
    let pad = s.reach + 1.0;
    let bbox = [
        ((b[0] - pad) * 1000.0).floor() / 1000.0,
        ((b[1] - pad) * 1000.0).floor() / 1000.0,
        ((b[2] + pad) * 1000.0).ceil() / 1000.0,
        ((b[3] + pad) * 1000.0).ceil() / 1000.0,
    ];
    Ok(Put::Stream {
        dict: form_dict(bbox, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0])?,
        data: StreamData::Plain(Bytes::from(data)),
    })
}

/// Form stream: of a glyph, of a stroke or of a Type 3 glyph; `budget` is the bytes of
/// decompression.
fn form_stream(doc: &Document, c: &Collected, f: &Form, budget: usize) -> Result<Put, Error> {
    match f {
        Form::Glyph(o) => glyph_stream(o),
        Form::Stroke(s) => stroke_stream(s),
        Form::Type3(t) => type3_stream(doc, c.t3_ext.get(&t.proc).copied(), t, budget),
    }
}

/// Stream of a Type 3 glyph form: the decompressed `CharProcs` stream without the cut pieces (the
/// first operator, item 7), `/Matrix` is `FontMatrix` as is, `/BBox` is the `d1` box or the drawing
/// box of `d0` with margin 1, `/Resources` is the reference of the font (the transaction sets a
/// direct dictionary), without them an empty dictionary.
fn type3_stream(
    doc: &Document,
    ext: Option<[f64; 4]>,
    t: &Type3Form,
    budget: usize,
) -> Result<Put, Error> {
    let stream = match doc.get(t.proc).map_err(|e| Error::model(&e))? {
        Some(p) => match &p.body {
            Body::Stream(s) => s.clone(),
            Body::Object(_) => return Err(Error::new(codes::NOT_READY, "CharProcs: not a stream")),
        },
        None => return Err(Error::new(codes::NOT_READY, "CharProcs: no stream")),
    };
    let mut bytes = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(budget);
    doc.decode(&stream, budget, &mut work, |b| bytes.extend_from_slice(b))
        .map_err(|e| Error::model(&e))?;
    let mut cut = t.lex.cut.clone();
    cut.sort_unstable();
    let mut data = Vec::with_capacity(bytes.len());
    let mut at = 0usize;
    for (a, b) in cut {
        let (a, b) = (a as usize, b as usize);
        if a < at || b > bytes.len() || a > b {
            continue;
        }
        data.extend_from_slice(bytes.get(at..a).unwrap_or_default());
        data.push(b'\n');
        at = b;
    }
    data.extend_from_slice(bytes.get(at..).unwrap_or_default());
    let bbox = match t.lex.d1 {
        Some(b) => b,
        None => {
            let b = ext.unwrap_or([0.0; 4]);
            [
                ((b[0] - 1.0) * 1000.0).floor() / 1000.0,
                ((b[1] - 1.0) * 1000.0).floor() / 1000.0,
                ((b[2] + 1.0) * 1000.0).ceil() / 1000.0,
                ((b[3] + 1.0) * 1000.0).ceil() / 1000.0,
            ]
        }
    };
    let mut dict = form_dict(bbox, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0])?;
    dict.insert(Name::new("Matrix"), t.matrix.clone());
    if let Some(Object::Ref(r)) = &t.resources {
        dict.insert(Name::new("Resources"), Object::Ref(*r));
    }
    Ok(Put::Stream {
        dict,
        data: StreamData::Plain(Bytes::from(data)),
    })
}

/// Stream of a glyph form (R6).
fn glyph_stream(o: &Outline) -> Result<Put, Error> {
    let mut data = Vec::new();
    path(&mut data, o, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 3)?;
    data.extend_from_slice(b"f\n");
    let m = o.matrix;
    let det = (m[0] * m[3] - m[1] * m[2]).abs();
    let em = if det > 0.0 { 1.0 / det.sqrt() } else { 1000.0 };
    let pad = em / 50.0;
    let b = o.bbox;
    let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
    let bbox = [
        r3(b[0] - pad),
        r3(b[1] - pad),
        r3(b[2] + pad),
        r3(b[3] + pad),
    ];
    let dict = form_dict(bbox, &m)?;
    Ok(Put::Stream {
        dict,
        data: StreamData::Plain(Bytes::from(data)),
    })
}

/// Where the resource dictionary lies: an object and the path 'direct `/Resources` in it', or the
/// object itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Holder {
    /// Indirect resource dictionary.
    Dict(ObjId),
    /// Direct `/Resources` in a dictionary (page, node) or in a stream dictionary.
    In(ObjId),
}

pub(crate) fn get_dict(doc: &Document, o: &Object) -> Option<Dict> {
    match o {
        Object::Dict(d) => Some(d.clone()),
        Object::Ref(r) => match &doc.get(*r).ok()??.body {
            Body::Object(Object::Dict(d)) => Some(d.clone()),
            Body::Stream(s) => Some(s.dict.clone()),
            _ => None,
        },
        _ => None,
    }
}

fn holder_dict(doc: &Document, id: ObjId) -> Option<Dict> {
    match &doc.get(id).ok()??.body {
        Body::Object(Object::Dict(d)) => Some(d.clone()),
        Body::Stream(s) => Some(s.dict.clone()),
        _ => None,
    }
}

/// Holder of the resources of the stream `stream` (of the page `page` for `/Contents` parts).
pub(crate) fn stream_holder(doc: &Document, stream: ObjId, page: Option<usize>) -> Option<Holder> {
    if let Some(n) = page {
        let p = doc.page(n)?.ok()?;
        let mut id = p.id()?;
        for _ in 0..64 {
            let d = holder_dict(doc, id)?;
            match d.get(b"Resources") {
                Some(Object::Ref(r)) => return Some(Holder::Dict(*r)),
                Some(_) => return Some(Holder::In(id)),
                None => id = d.get(b"Parent")?.as_ref_id()?,
            }
        }
        return None;
    }
    let d = holder_dict(doc, stream)?;
    match d.get(b"Resources")? {
        Object::Ref(r) => Some(Holder::Dict(*r)),
        _ => Some(Holder::In(stream)),
    }
}

/// Resource dictionary of a holder.
fn resources_of(doc: &Document, h: Holder) -> Option<Dict> {
    match h {
        Holder::Dict(id) => holder_dict(doc, id),
        Holder::In(id) => get_dict(doc, holder_dict(doc, id)?.get(b"Resources")?),
    }
}

/// Editing a holder's resource dictionary in the transaction.
fn edit_resources(
    batch: &mut ifpdf_model::Batch<'_>,
    h: Holder,
    f: impl FnOnce(&mut Dict),
) -> Result<(), ifpdf_model::Error> {
    let (id, nested) = match h {
        Holder::Dict(id) => (id, false),
        Holder::In(id) => (id, true),
    };
    batch.edit(id, move |put| {
        let dict = match put {
            Put::Object(Object::Dict(d)) => d,
            Put::Stream { dict, .. } => dict,
            Put::Object(_) => return Ok(()),
        };
        if nested {
            if let Some(Object::Dict(r)) = dict.get(b"Resources") {
                let mut r = r.clone();
                f(&mut r);
                dict.insert(Name::new("Resources"), Object::Dict(r));
            }
        } else {
            f(dict);
        }
        Ok(())
    })
}

const WRITER_KEYS: [&[u8]; 18] = [
    b"Size",
    b"Prev",
    b"XRefStm",
    b"Encrypt",
    b"ID",
    b"Type",
    b"W",
    b"Index",
    b"Length",
    b"Filter",
    b"DecodeParms",
    b"F",
    b"FFilter",
    b"FDecodeParms",
    b"DL",
    b"N",
    b"First",
    b"Extends",
];

fn refs(o: &Object, push: &mut impl FnMut(ObjId)) {
    let mut stack = vec![o];
    while let Some(o) = stack.pop() {
        match o {
            Object::Ref(r) => push(*r),
            Object::Array(a) => stack.extend(a.iter()),
            Object::Dict(d) => stack.extend(d.iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

/// Reachable from the trailer by the state `store` (without recursion, limit `limit`).
pub(crate) fn reachable(
    store: &ifpdf_model::Store,
    limit: usize,
) -> Result<BTreeSet<ObjId>, Error> {
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::new();
    for (k, v) in store.trailer().iter() {
        if !WRITER_KEYS.contains(&k.as_bytes()) {
            refs(v, &mut |id| queue.push_back(id));
        }
    }
    while let Some(id) = queue.pop_front() {
        if seen.contains(&id) {
            continue;
        }
        let Ok(Some(p)) = store.get(id) else {
            continue;
        };
        seen.insert(id);
        if seen.len() > limit {
            return Err(Error::limit("reachable", limit as u64));
        }
        match &p.body {
            Body::Object(o) => refs(o, &mut |r| queue.push_back(r)),
            Body::Stream(s) => {
                for (_, v) in s.dict.iter() {
                    refs(v, &mut |r| queue.push_back(r));
                }
            }
        }
    }
    Ok(seen)
}

/// Reasons why a font stayed (`Report::fonts_remain`, R7).
pub(crate) const KEPT_APPEARANCE: &str = "annotation appearance outside printing";
pub(crate) const KEPT_STREAM: &str = "stream that page printing does not execute";
pub(crate) const KEPT_DR: &str = "/AcroForm /DR";
pub(crate) const KEPT_TYPE3: &str = "Type 3 font resources";
pub(crate) const KEPT_OTHER: &str = "reachable not through a resource dictionary";

/// Holders of resource dictionaries (R7), a walk by entry.
pub(crate) struct Holders {
    /// All `/Resources` dictionaries by holders.
    pub all: BTreeSet<Holder>,
    /// Dictionaries with an unexecuted holder → reason: their `/Font` is not touched.
    pub kept: BTreeMap<Holder, &'static str>,
    /// Fonts of `/Font` dictionaries with an unexecuted holder and of `/AcroForm /DR` → reason.
    pub fonts: BTreeMap<ObjId, &'static str>,
    /// Annotation appearances with text that the pass did not execute.
    pub appearances: u64,
}

/// Streams of annotation appearances `/AP` (`/N`, `/D`, `/R`; a stream or a state dictionary).
fn appearance_streams(doc: &Document, ap: &Dict, out: &mut BTreeSet<ObjId>) {
    for key in [&b"N"[..], b"D", b"R"] {
        let mut push = |o: &Object| {
            if let Some(r) = o.as_ref_id()
                && let Ok(Some(p)) = doc.get(r)
            {
                match &p.body {
                    Body::Stream(_) => {
                        out.insert(r);
                    }
                    Body::Object(Object::Dict(states)) => {
                        for (_, v) in states.iter() {
                            if let Some(r) = v.as_ref_id() {
                                out.insert(r);
                            }
                        }
                    }
                    Body::Object(_) => {}
                }
            }
        };
        match ap.get(key) {
            Some(Object::Dict(states)) => states.iter().for_each(|(_, v)| push(v)),
            Some(o) => push(o),
            None => {}
        }
    }
}

/// Fonts of the resource dictionary `res` (entries of `/Font`, direct or indirect).
fn fonts_of(doc: &Document, res: &Dict) -> Vec<ObjId> {
    res.get(b"Font")
        .and_then(|f| get_dict(doc, f))
        .map(|f| f.iter().filter_map(|(_, v)| v.as_ref_id()).collect())
        .unwrap_or_default()
}

/// Holders of resource dictionaries (R7): a walk by entry; an unexecuted holder is a stream with
/// text that the pass did not execute, a Type 3 dictionary, `/AcroForm /DR`.
pub(crate) fn holders(
    doc: &Document,
    executed: &BTreeSet<ObjId>,
    translated: &BTreeSet<ObjId>,
    limit: usize,
) -> Result<Holders, Error> {
    let store = doc.store();
    let seen = reachable(store, limit)?;
    let mut appearance = BTreeSet::new();
    let mut out = Holders {
        all: BTreeSet::new(),
        kept: BTreeMap::new(),
        fonts: BTreeMap::new(),
        appearances: 0,
    };
    for id in &seen {
        if let Ok(Some(p)) = store.get(*id)
            && let Body::Object(Object::Dict(d)) = &p.body
            && let Some(ap) = d.get(b"AP").and_then(|a| get_dict(doc, a))
        {
            appearance_streams(doc, &ap, &mut appearance);
        }
    }
    for id in &seen {
        let Ok(Some(p)) = store.get(*id) else {
            continue;
        };
        let (dict, stream) = match &p.body {
            Body::Object(Object::Dict(d)) => (d, false),
            Body::Stream(s) => (&s.dict, true),
            _ => continue,
        };
        if let Some(dr) = dict
            .get(b"AcroForm")
            .and_then(|a| get_dict(doc, a))
            .and_then(|a| a.get(b"DR").and_then(|r| get_dict(doc, r)))
        {
            for f in fonts_of(doc, &dr) {
                out.fonts.entry(f).or_insert(KEPT_DR);
            }
            if let Some(Object::Ref(r)) = dict
                .get(b"AcroForm")
                .and_then(|a| get_dict(doc, a))
                .and_then(|a| a.get(b"DR").cloned())
            {
                out.kept.entry(Holder::Dict(r)).or_insert(KEPT_DR);
            }
        }
        // A Type 3 dictionary holds its `/Resources` unexecuted only if the font stayed; for a
        // translated one its `/Font` follows R7.
        let type3 = dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Type3")
            && !translated.contains(id);
        let unexecuted = stream && !executed.contains(id) && crate::shows_text(doc, *id);
        if unexecuted && appearance.contains(id) {
            out.appearances += 1;
        }
        let Some(res) = dict.get(b"Resources") else {
            continue;
        };
        let h = match res {
            Object::Ref(r) => Holder::Dict(*r),
            _ => Holder::In(*id),
        };
        out.all.insert(h);
        let why = if type3 {
            KEPT_TYPE3
        } else if unexecuted && appearance.contains(id) {
            KEPT_APPEARANCE
        } else if unexecuted {
            KEPT_STREAM
        } else {
            continue;
        };
        out.kept.entry(h).or_insert(why);
        if let Some(res) = get_dict(doc, res) {
            for f in fonts_of(doc, &res) {
                out.fonts.entry(f).or_insert(why);
            }
        }
    }
    Ok(out)
}

/// Transaction: replacements, forms, resources, freeing.
pub(crate) fn commit(
    doc: &mut Document,
    c: &Collected,
    modified: Option<Vec<u8>>,
    limits: &crate::Limits,
    report: &mut Report,
) -> Result<(), Error> {
    // Holders and form names are by entry.
    let Holders {
        all,
        kept,
        fonts: kept_fonts,
        appearances,
    } = holders(doc, &c.executed, &c.type3_fonts, limits.holders)?;
    let mut targets: BTreeMap<Holder, BTreeSet<usize>> = BTreeMap::new();
    for (stream, forms) in &c.uses {
        let pages = c.contents.get(stream);
        let hs: Vec<Holder> = match pages {
            Some(pages) => pages
                .iter()
                .filter_map(|p| stream_holder(doc, *stream, Some(*p)))
                .collect(),
            None => stream_holder(doc, *stream, None).into_iter().collect(),
        };
        if hs.is_empty() {
            return Err(Error::at(
                codes::NOT_READY,
                "stream with glyph forms has no resource dictionary",
                crate::Place {
                    page: first_page(c, *stream),
                    stream: Some(*stream),
                    offset: None,
                    operator: None,
                },
            ));
        }
        for h in hs {
            targets.entry(h).or_default().extend(forms.iter().copied());
        }
    }
    // Form name: /TPn, taken in at least one dictionary where the form is written (the /XObject
    // entries), or among the taken names of the pages where the form is called (`taken_names`), is
    // /TPn_k (R6).
    let mut form_pages: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (stream, forms) in &c.uses {
        for i in forms {
            form_pages
                .entry(*i)
                .or_default()
                .extend(c.pages.get(stream).into_iter().flatten().copied());
        }
    }
    let mut taken: BTreeMap<usize, BTreeSet<Vec<u8>>> = BTreeMap::new();
    let mut names = Vec::with_capacity(c.forms.len());
    for i in 0..c.forms.len() {
        let dicts: Vec<Dict> = targets
            .iter()
            .filter(|(_, f)| f.contains(&i))
            .filter_map(|(h, _)| resources_of(doc, *h))
            .filter_map(|r| r.get(b"XObject").and_then(|x| get_dict(doc, x)))
            .collect();
        let pages = form_pages.get(&i).cloned().unwrap_or_default();
        for p in &pages {
            if let std::collections::btree_map::Entry::Vacant(e) = taken.entry(*p) {
                let names = ifpdf_content::edit::taken_names(doc, &[*p])
                    .map_err(|e| Error::model(&e))?
                    .into_iter()
                    .filter(|(cat, _)| *cat == ifpdf_model::Category::XObject)
                    .map(|(_, n)| n.as_bytes().to_vec())
                    .collect();
                e.insert(names);
            }
        }
        let mut k = 0;
        loop {
            let name = form_name(i, k);
            let busy = dicts.iter().any(|d| d.contains_key(&name))
                || pages
                    .iter()
                    .any(|p| taken.get(p).is_some_and(|t| t.contains(&name)));
            if !busy {
                names.push(name);
                break;
            }
            k += 1;
        }
    }
    // Replacements by streams: one d per stream, the variants must agree (R8).
    let mut rewrite = Rewrite::new();
    let mut bytes = 0usize;
    for (stream, sites) in &c.sites {
        let m = sites.values().flatten().fold(0.0f64, |m, s| m.max(s.ctm));
        for (span, variants) in sites {
            // Variants are by numbers with a tolerance (R8); the bytes of the first call are
            // written.
            let first = variants.first();
            for v in variants.iter().skip(1) {
                match first {
                    Some(first) if !near_sites(first, v, m, &c.forms) => {
                        return Err(Error::at(
                            codes::CONTEXT,
                            "stream is executed in different contexts: different replacements",
                            crate::Place {
                                page: first_page(c, *stream),
                                stream: Some(*stream),
                                offset: Some(span.from.offset),
                                operator: None,
                            },
                        ));
                    }
                    _ => {}
                }
            }
            let b = match first {
                Some(v) => render(&v.pieces, m, &names)?,
                None => Vec::new(),
            };
            bytes += b.len();
            if bytes > limits.bytes {
                return Err(Error::limit("bytes", limits.bytes as u64));
            }
            rewrite.replace(Scope::Object, *span, b);
        }
    }
    // Streams of forms are by entry, before the transaction (Type 3 decompresses `CharProcs`).
    let mut puts = Vec::with_capacity(c.forms.len());
    for f in &c.forms {
        let put = form_stream(doc, c, f, limits.bytes.saturating_sub(bytes))?;
        if let Put::Stream { data, .. } = &put {
            bytes += data.len();
        }
        if bytes > limits.bytes {
            return Err(Error::limit("bytes", limits.bytes as u64));
        }
        puts.push(put);
    }
    let prepared = rewrite.prepare(doc).map_err(|e| Error::model(&e))?;
    let options = EditOptions { modified };
    let forms: Vec<Form> = c.forms.clone();
    let limit = limits.reachable;
    let mut freed = (0u64, 0u64, 0u64);
    let mut remain: Vec<(String, &'static str)> = Vec::new();
    let mut warnings = Vec::new();
    let file_entries: Vec<(u32, Option<usize>, Option<u32>)> = doc
        .store()
        .file()
        .map(|f| {
            f.index()
                .entries
                .iter()
                .filter_map(|(n, e)| match e {
                    Entry::Direct { span, .. } => Some((*n, Some(span.len()), None)),
                    Entry::Packed { stream, .. } => Some((*n, None, Some(*stream))),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    doc.edit_pages(|edit| {
        let rewritten = prepared.commit(edit, &options, &[], &[])?;
        warnings.extend(rewritten.warnings);
        let mut ids = Vec::with_capacity(forms.len());
        // The direct `/Resources` of a Type 3 font is one new object per font, without `/Font` (R7:
        // a glyph without text, item 8).
        let mut direct: BTreeMap<crate::collect::T3Key, ObjId> = BTreeMap::new();
        for (o, mut put) in forms.iter().zip(puts) {
            if let Form::Type3(t) = o
                && let Some(Object::Dict(d)) = &t.resources
            {
                let id = match direct.get(&t.font) {
                    Some(id) => *id,
                    None => {
                        let mut d = d.clone();
                        d.remove(b"Font");
                        let id = edit.batch().add(Put::Object(Object::Dict(d)))?;
                        direct.insert(t.font.clone(), id);
                        id
                    }
                };
                if let Put::Stream { dict, .. } = &mut put {
                    dict.insert(Name::new("Resources"), Object::Ref(id));
                }
            }
            ids.push(edit.batch().add(put)?);
        }
        for h in &all {
            let add: Vec<(Vec<u8>, ObjId)> = targets
                .get(h)
                .map(|f| {
                    f.iter()
                        .filter_map(|i| Some((names.get(*i)?.clone(), *ids.get(*i)?)))
                        .collect()
                })
                .unwrap_or_default();
            let drop_font = !kept.contains_key(h);
            if add.is_empty() && !drop_font {
                continue;
            }
            // An indirect /XObject is an edit of its object.
            let xobj = resources_of_store(edit.batch().store(), *h)
                .and_then(|r| r.get(b"XObject").and_then(Object::as_ref_id));
            if let Some(x) = xobj
                && !add.is_empty()
            {
                let add = add.clone();
                edit.batch().edit(x, move |put| {
                    if let Put::Object(Object::Dict(d)) = put {
                        for (n, id) in add {
                            d.insert(Name::new(n), Object::Ref(id));
                        }
                    }
                    Ok(())
                })?;
            }
            let direct = xobj.is_none();
            edit_resources(edit.batch(), *h, move |r| {
                if drop_font {
                    r.remove(b"Font");
                }
                if direct && !add.is_empty() {
                    let mut x = match r.get(b"XObject") {
                        Some(Object::Dict(d)) => d.clone(),
                        _ => Dict::default(),
                    };
                    for (n, id) in add {
                        x.insert(Name::new(n), Object::Ref(id));
                    }
                    r.insert(Name::new("XObject"), Object::Dict(x));
                }
            })?;
        }
        // Freeing (R7): everything alive outside the reachable.
        let store = edit.batch().store();
        let reached = reachable(store, limit)
            .map_err(|e| ifpdf_model::Error::new(ifpdf_model::ErrorKind::Limit, e.to_string()))?;
        freed.2 = reached.len() as u64;
        let containers: BTreeSet<u32> = file_entries.iter().filter_map(|e| e.2).collect();
        let mut candidates: BTreeMap<u32, usize> = BTreeMap::new();
        for (n, len, _) in &file_entries {
            if !containers.contains(n) {
                candidates.insert(*n, len.unwrap_or(0));
            }
        }
        for id in store.changed() {
            candidates.entry(id.num).or_insert(0);
        }
        let reached_nums: BTreeSet<u32> = reached.iter().map(|id| id.num).collect();
        let changed: BTreeMap<u32, ObjId> = store.changed().map(|id| (id.num, id)).collect();
        let mut free = Vec::new();
        for (n, len) in candidates {
            if reached_nums.contains(&n) {
                continue;
            }
            let Some(id) = changed.get(&n).copied().or_else(|| live_id(store, n)) else {
                continue;
            };
            let Ok(Some(p)) = store.get(id) else { continue };
            if let Body::Stream(s) = &p.body
                && matches!(
                    s.dict.get(b"Type").and_then(Object::as_name),
                    Some(b"XRef" | b"ObjStm")
                )
            {
                continue;
            }
            free.push((id, len));
        }
        // Remaining fonts (R7): from dictionaries with an unexecuted holder, with its reason; other
        // reachable font dictionaries (except Type0 descendants), 'otherwise'.
        for id in &reached {
            let Ok(Some(p)) = store.get(*id) else {
                continue;
            };
            let Body::Object(Object::Dict(d)) = &p.body else {
                continue;
            };
            if d.get(b"Type").and_then(Object::as_name) != Some(b"Font")
                || matches!(
                    d.get(b"Subtype").and_then(Object::as_name),
                    Some(b"CIDFontType0" | b"CIDFontType2")
                )
            {
                continue;
            }
            let name = d
                .get(b"BaseFont")
                .and_then(Object::as_name)
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .unwrap_or_default();
            remain.push((name, kept_fonts.get(id).copied().unwrap_or(KEPT_OTHER)));
        }
        for (id, len) in free {
            edit.batch().free(id)?;
            freed.0 += 1;
            freed.1 += len as u64;
        }
        Ok(())
    })
    .map_err(|e| {
        if e.kind == ifpdf_model::ErrorKind::Limit {
            Error::new(codes::LIMIT, e.to_string())
        } else {
            Error::model(&e)
        }
    })?;
    report.forms = forms.len() as u64;
    report.freed = freed.0;
    report.freed_bytes = freed.1;
    report.reachable = freed.2;
    report.warnings.extend(warnings);
    report.kept_appearances = appearances;
    if appearances > 0 {
        report.warnings.push(ifpdf_model::Warning {
            code: codes::KEPT,
            text: format!(
                "annotation appearances with text outside printing left as text: {appearances}"
            ),
            object: None,
            offset: None,
        });
    }
    if !remain.is_empty() {
        report.warnings.push(ifpdf_model::Warning {
            code: codes::FONTS_REMAIN,
            text: format!("fonts left: {}", remain.len()),
            object: None,
            offset: None,
        });
    }
    report.fonts_remain = remain;
    Ok(())
}

/// Number of a live object of the input with its generation.
fn live_id(store: &ifpdf_model::Store, n: u32) -> Option<ObjId> {
    match store.file()?.index().entries.get(&n)? {
        Entry::Direct { r#gen, .. } => Some(ObjId::new(n, *r#gen)),
        Entry::Packed { .. } => Some(ObjId::new(n, 0)),
        _ => None,
    }
}

/// First page where the pass executed the stream (0 means it did not execute it).
fn first_page(c: &Collected, stream: ObjId) -> usize {
    c.pages
        .get(&stream)
        .and_then(|p| p.first().copied())
        .unwrap_or(0)
}

fn resources_of_store(store: &ifpdf_model::Store, h: Holder) -> Option<Dict> {
    let dict_of = |id: ObjId| match &store.get(id).ok()??.body {
        Body::Object(Object::Dict(d)) => Some(d.clone()),
        Body::Stream(s) => Some(s.dict.clone()),
        _ => None,
    };
    match h {
        Holder::Dict(id) => dict_of(id),
        Holder::In(id) => match dict_of(id)?.get(b"Resources")? {
            Object::Dict(d) => Some(d.clone()),
            Object::Ref(r) => dict_of(*r),
            _ => None,
        },
    }
}
