//! Writing: bytes of replacements, glyph forms, editing of resource dictionaries in the holders,
//! freeing of the unreachable, in one transaction.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, OnceLock};

use ifpdf_content::edit::{Rewrite, Scope};
use ifpdf_cos::{Entry, Parsed};
use ifpdf_font::{Outline, OutlineSegment};
use ifpdf_model::{
    Body, Bytes, Chain, Dict, Document, EditOptions, Name, ObjId, Object, Put, Resources, Step,
    StreamData,
};

use crate::collect::chosen::Chosen;
use crate::collect::{
    COMPARED, Collected, Form, Op, Piece, Shape, Site, Stroke, Type3Form, compare,
};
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

/// One outline with two matrices gives close numbers (R8); `spent` counts its points.
fn near_path(
    (a, am): (&Outline, &[f64; 6]),
    (b, bm): (&Outline, &[f64; 6]),
    d: i32,
    spent: &mut usize,
) -> bool {
    if a.key != b.key {
        return false;
    }
    *spent = spent.saturating_add(a.segments.len() + a.points.len());
    if *spent > COMPARED {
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

/// Two calls of a place agree in the form: the same one, or the two forms of one Type 3 glyph, with
/// a `/Group` and without (`choose` takes one of them).
fn one_shape(a: &Shape, b: &Shape, forms: &[Form]) -> bool {
    a.stroke == b.stroke
        && (a.form == b.form
            || matches!(
                (forms.get(a.form as usize), forms.get(b.form as usize)),
                (Some(Form::Type3(p)), Some(Form::Type3(q)))
                    if p.proc == q.proc && p.font == q.font
            ))
}

/// Pieces of two variants of a place agree in numbers (R8): other tokens are equal, numbers within a
/// tolerance of one unit of the last written digit; the stroke form is by the key without L and by
/// L. The pieces of a group are compared in turn, a group holds none.
fn near_pieces(a: &[Piece], b: &[Piece], m: f64, forms: &[Form], spent: &mut usize) -> bool {
    let (dc, dp) = stream_digits(m);
    let near6 = |x: &[f64], y: &[f64], d: i32| x.iter().zip(y).all(|(p, q)| near(*p, *q, d));
    a.len() == b.len()
        && a.iter().zip(b).all(|pq| match pq {
            (Piece::Bytes(x), Piece::Bytes(y)) => x == y,
            (Piece::Form(x), Piece::Form(y)) => one_shape(x, y, forms) && near6(&x.m, &y.m, dc),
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
            (Piece::Path(o, x, p), Piece::Path(q, y, r)) => {
                p == r && near_path((o, x), (q, y), dp, spent)
            }
            (Piece::Clip(x), Piece::Clip(y)) => {
                x.len() == y.len()
                    && x.iter()
                        .zip(y)
                        .all(|((o, p), (q, r))| near_path((o, p), (q, r), dp, spent))
            }
            (Piece::Group(i, x), Piece::Group(j, y)) => {
                i == j && near_pieces(x, y, m, forms, spent)
            }
            _ => false,
        })
}

/// Variants of a place agree (R8).
pub(crate) fn near_sites(a: &Site, b: &Site, m: f64, forms: &[Form], spent: &mut usize) -> bool {
    near_pieces(&a.pieces, &b.pieces, m, forms, spent)
}

/// What is written for a place with variants that agree: the pieces of the first one, but the form
/// with a `/Group` wherever a variant calls it: opaque paints look the same in both. `None` if a
/// variant calls the plain form there under overprint, where the group knocks out inks that the
/// source keeps, or of a glyph that is transparent itself.
fn choose(variants: &[Site], forms: &[Form]) -> Option<Vec<Piece>> {
    let mut out = variants.first()?.pieces.clone();
    if variants.len() == 1 {
        return Some(out);
    }
    let group = |s: &Shape| matches!(forms.get(s.form as usize), Some(Form::Type3(t)) if t.group);
    for (k, piece) in out.iter_mut().enumerate() {
        let Piece::Form(first) = piece else { continue };
        let calls = || {
            variants.iter().filter_map(|v| match v.pieces.get(k) {
                Some(Piece::Form(s)) => Some(s),
                _ => None,
            })
        };
        if let Some(form) = calls().find(|s| group(s)).map(|s| s.form) {
            if calls().any(|s| s.differs && !group(s)) {
                return None;
            }
            first.form = form;
        }
    }
    Some(out)
}

/// What is written for the place with the variants `variants` in a stream of the modulus `m`; `None`
/// where they do not agree. `spent` counts the comparisons.
pub(crate) fn agreed(
    variants: &[Site],
    m: f64,
    forms: &[Form],
    spent: &mut usize,
) -> Result<Option<Vec<Piece>>, Error> {
    // The bytes of the first call are written.
    let agree = variants
        .split_first()
        .is_none_or(|(first, rest)| rest.iter().all(|v| near_sites(first, v, m, forms, spent)));
    if *spent > COMPARED {
        return Err(Error::limit("comparisons", COMPARED as u64));
    }
    let chosen = if variants.is_empty() {
        Some(Vec::new())
    } else {
        choose(variants, forms)
    };
    Ok(chosen.filter(|_| agree))
}

pub(crate) fn form_name(n: usize, k: usize) -> Vec<u8> {
    if k == 0 {
        format!("TP{}", n + 1).into_bytes()
    } else {
        format!("TP{}_{k}", n + 1).into_bytes()
    }
}

/// Bytes of the replacement of a place or of the stream of a group, at most `budget`.
pub(crate) fn render(
    pieces: &[Piece],
    m: f64,
    names: &[Vec<u8>],
    budget: usize,
) -> Result<Vec<u8>, Error> {
    let (dc, dp) = stream_digits(m);
    let mut out = Vec::new();
    let call = |out: &mut Vec<u8>, i: usize| {
        out.extend_from_slice(b"cm /");
        out.extend_from_slice(names.get(i).map_or(&b"TP"[..], Vec::as_slice));
        out.extend_from_slice(b" Do Q\n");
    };
    for p in pieces {
        match p {
            Piece::Bytes(b) => out.extend_from_slice(b),
            Piece::Form(s) => {
                out.extend_from_slice(b"q ");
                if let Some(colour) = &s.stroke {
                    out.extend_from_slice(colour);
                }
                for v in &s.m {
                    num(&mut out, *v, dc)?;
                    out.push(b' ');
                }
                call(&mut out, s.form as usize);
            }
            Piece::Stroke(i, t) => {
                out.extend_from_slice(b"q 1 0 0 1 ");
                for v in t {
                    num(&mut out, *v, dc)?;
                    out.push(b' ');
                }
                call(&mut out, *i);
            }
            Piece::Path(o, mm, op) => draw(&mut out, o, mm, dp, *op)?,
            Piece::Clip(paths) => {
                for (o, mm) in paths {
                    path(&mut out, o, mm, dp)?;
                    if out.len() > budget {
                        break;
                    }
                }
                out.extend_from_slice(b"W n\n");
            }
            Piece::Group(i, _) => {
                out.extend_from_slice(b"/");
                out.extend_from_slice(names.get(*i).map_or(&b"TP"[..], Vec::as_slice));
                out.extend_from_slice(b" Do\n");
            }
        }
        if out.len() > budget {
            return Err(Error::limit("bytes", budget as u64));
        }
    }
    Ok(out)
}

/// The box of the points of an outline under `m`.
pub(crate) fn extent(o: &Outline, m: &[f64; 6]) -> [f64; 4] {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut add = |p: [f64; 2]| {
        let q = apply(m, p);
        b = [
            b[0].min(q[0]),
            b[1].min(q[1]),
            b[2].max(q[0]),
            b[3].max(q[1]),
        ];
    };
    for seg in &o.segments {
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
    for p in &o.points {
        add(*p);
    }
    b
}

/// A box rounded outward to `d` digits.
fn outward(b: [f64; 4], d: i32) -> [f64; 4] {
    let k = 10f64.powi(d);
    [
        (b[0] * k).floor() / k,
        (b[1] * k).floor() / k,
        (b[2] * k).ceil() / k,
        (b[3] * k).ceil() / k,
    ]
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
    let b = extent(&s.outline, &lm);
    let pad = s.reach + 1.0;
    let bbox = outward([b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad], 3);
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
        Form::Group => Err(Error::new(codes::NOT_READY, "a group without content")),
    }
}

/// `/Group` of a form whose paints are one object (11.7.4.4, 9.3.8).
fn knockout() -> Object {
    let mut group = Dict::default();
    group.insert(Name::new("S"), Object::Name(Name::new("Transparency")));
    group.insert(Name::new("K"), Object::Bool(true));
    Object::Dict(group)
}

/// Stream of a group: the pieces with the digits of the stream they come from, the forms inside in
/// `/Resources` (`shape_ids` in the transaction), `/Matrix` is the identity, `/BBox` is the union
/// of the boxes of the pieces: of a form its `/BBox` × `/Matrix` in `boxes`. A path in place does
/// not come here: `settle` refuses the text object by its reason.
fn group_stream(
    pieces: &[Piece],
    m: f64,
    names: &[Vec<u8>],
    boxes: &[Option<[f64; 4]>],
    budget: usize,
) -> Result<Put, Error> {
    let mut all: Option<[f64; 4]> = None;
    let of = |i: usize| {
        let known = boxes.get(i).copied().flatten();
        known.ok_or_else(|| Error::new(codes::NOT_READY, "a form in a group: its box is unknown"))
    };
    for p in pieces {
        let b = match p {
            Piece::Form(s) => Some(crate::collect::boxed(of(s.form as usize)?, &s.m)),
            Piece::Stroke(i, t) => {
                let b = of(*i)?;
                Some([b[0] + t[0], b[1] + t[1], b[2] + t[0], b[3] + t[1]])
            }
            Piece::Path(..) => {
                return Err(Error::new(codes::NOT_READY, "a path in place in a group"));
            }
            Piece::Bytes(_) | Piece::Clip(_) | Piece::Group(..) => None,
        };
        if let Some(b) = b {
            all = Some(all.map_or(b, |a| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            }));
        }
    }
    let bbox = outward(all.unwrap_or([0.0; 4]), stream_digits(m).1);
    let mut dict = form_dict(bbox, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0])?;
    dict.insert(Name::new("Group"), knockout());
    Ok(Put::Stream {
        dict,
        data: StreamData::Plain(Bytes::from(render(pieces, m, names, budget)?)),
    })
}

/// What `f` reads in `value`, by reference or direct, without a copy of it.
fn value<R>(doc: &Document, value: &Object, f: impl FnOnce(&Object) -> Option<R>) -> Option<R> {
    let Object::Ref(id) = value else {
        return f(value);
    };
    let Ok(Chain::End(end)) = doc.follow(*id) else {
        return None;
    };
    match &doc.get(end).ok()??.body {
        Body::Object(object) => f(object),
        Body::Stream(_) => None,
    }
}

/// The array `key` of `dict` of `N` numbers, by reference or direct; of another length it is not read.
pub(crate) fn numbers<const N: usize>(doc: &Document, dict: &Dict, key: &[u8]) -> Option<[f64; N]> {
    value(doc, dict.get(key)?, |array| {
        let Object::Array(array) = array else {
            return None;
        };
        let array: &[Object; N] = array.as_slice().try_into().ok()?;
        let mut out = [0.0; N];
        for (to, v) in out.iter_mut().zip(array) {
            *to = value(doc, v, crate::collect::number)?;
        }
        Some(out)
    })
}

/// The `/BBox` × `/Matrix` of a written form.
fn form_box(doc: &Document, put: &Put) -> Option<[f64; 4]> {
    let Put::Stream { dict, .. } = put else {
        return None;
    };
    let b = numbers(doc, dict, b"BBox")?;
    Some(crate::collect::boxed(b, &numbers(doc, dict, b"Matrix")?))
}

/// Stream of a Type 3 glyph form: the decompressed `CharProcs` stream without the cut pieces (the
/// first operator, item 7; for a `gs` of a `d1` glyph what its line keys set), `/Matrix` is
/// `FontMatrix` as is, `/BBox` is the `d1` box, with the drawing box if the glyph strokes, or the
/// drawing box of `d0` with margin 1: all that the glyph paints, the text and the shadings in it
/// and in its forms too (`Pass::widen`). `/Resources` is the reference of the font (the transaction
/// sets a direct dictionary), without them an empty dictionary.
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
    let mut cut: Vec<_> = t.lex.cut.iter().collect();
    cut.sort_unstable();
    let mut data = Vec::with_capacity(bytes.len());
    let mut at = 0usize;
    for &(a, b, ref instead) in cut {
        let (a, b) = (a as usize, b as usize);
        if a < at || b > bytes.len() || a > b {
            continue;
        }
        data.extend_from_slice(bytes.get(at..a).unwrap_or_default());
        data.push(b'\n');
        if instead.len() > budget.saturating_sub(data.len()) {
            return Err(Error::limit("bytes", budget as u64));
        }
        data.extend_from_slice(instead);
        at = b;
    }
    data.extend_from_slice(bytes.get(at..).unwrap_or_default());
    let bbox = match (t.lex.d1, ext) {
        // A stroke along the box keeps its outer half.
        (Some(b), Some(e)) if t.strokes => {
            let e = outward(e, 3);
            [
                b[0].min(e[0]),
                b[1].min(e[1]),
                b[2].max(e[2]),
                b[3].max(e[3]),
            ]
        }
        (Some(b), _) => b,
        (None, ext) => {
            let b = ext.unwrap_or([0.0; 4]);
            outward([b[0] - 1.0, b[1] - 1.0, b[2] + 1.0, b[3] + 1.0], 3)
        }
    };
    let mut dict = form_dict(bbox, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0])?;
    dict.insert(Name::new("Matrix"), t.source.matrix.clone());
    if let Some(Object::Ref(r)) = &t.source.resources {
        dict.insert(Name::new("Resources"), Object::Ref(*r));
    }
    if t.group {
        dict.insert(Name::new("Group"), knockout());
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

/// A dictionary of the document without a copy of it: one written directly, or that of an object, which
/// for a stream is its own.
pub(crate) enum DictRef<'a> {
    Direct(&'a Dict),
    /// Made by [`dict_in`] alone: the object has a dictionary.
    Parsed(Arc<Parsed>),
}

impl std::ops::Deref for DictRef<'_> {
    type Target = Dict;

    fn deref(&self) -> &Dict {
        static EMPTY: OnceLock<Dict> = OnceLock::new();
        match self {
            DictRef::Direct(dict) => dict,
            DictRef::Parsed(parsed) => {
                body_dict(parsed).unwrap_or_else(|| EMPTY.get_or_init(Dict::default))
            }
        }
    }
}

fn body_dict(parsed: &Parsed) -> Option<&Dict> {
    match &parsed.body {
        Body::Object(Object::Dict(dict)) => Some(dict),
        Body::Stream(stream) => Some(&stream.dict),
        Body::Object(_) => None,
    }
}

/// The object at the end of the reference `id` (ISO 32000-2, 7.3.10).
pub(crate) fn end(doc: &Document, id: ObjId) -> Option<ObjId> {
    match doc.follow(id) {
        Ok(Chain::End(end)) => Some(end),
        _ => None,
    }
}

/// The dictionary of the object `id`.
pub(crate) fn dict_in(doc: &Document, id: ObjId) -> Option<DictRef<'static>> {
    let parsed = doc.get(id).ok()??;
    body_dict(&parsed)?;
    Some(DictRef::Parsed(parsed))
}

/// The dictionary that `o` is, direct or by reference.
pub(crate) fn dict_at<'a>(doc: &Document, o: &'a Object) -> Option<DictRef<'a>> {
    match o {
        Object::Dict(dict) => Some(DictRef::Direct(dict)),
        Object::Ref(id) => dict_in(doc, end(doc, *id)?),
        _ => None,
    }
}

/// What a copy of `of` takes: 64 bytes an array item or a pair of a dictionary, as the store counts a
/// parsed object, and the bytes of names, strings and reals.
pub(crate) fn copy_weight<'a>(of: impl IntoIterator<Item = &'a Object>) -> usize {
    const ITEM: usize = 64;
    let mut sum = 0usize;
    let mut stack: Vec<&Object> = of.into_iter().collect();
    while let Some(o) = stack.pop() {
        sum = sum.saturating_add(match o {
            Object::Array(items) => {
                stack.extend(items);
                items.len().saturating_mul(ITEM)
            }
            Object::Dict(dict) => {
                let mut names = 0usize;
                for (name, value) in dict.iter() {
                    names = names.saturating_add(name.as_bytes().len());
                    stack.push(value);
                }
                dict.len().saturating_mul(ITEM).saturating_add(names)
            }
            Object::Name(name) => name.as_bytes().len(),
            Object::Str(bytes) => bytes.len(),
            Object::Real(real) => real.lexeme().len(),
            _ => 0,
        });
    }
    sum
}

/// Where the resources `of` lie; `None` for empty ones and for those of an object in another.
fn holder_of(of: &Resources<'_>) -> Option<Holder> {
    let holder = of.holder()?;
    match of.path() {
        [] => Some(Holder::Dict(holder)),
        [Step::Key(key)] if key.name().as_bytes() == b"Resources" => Some(Holder::In(holder)),
        _ => None,
    }
}

/// Holder of the resources of the stream `stream` (of the page `page` for `/Contents` parts), where the
/// interpreter reads them: past references, and of a page past an entry that is none.
pub(crate) fn stream_holder(doc: &Document, stream: ObjId, page: Option<usize>) -> Option<Holder> {
    if let Some(n) = page {
        return holder_of(doc.page(n)?.ok()?.resources());
    }
    let stream = doc.value(stream).ok()??;
    holder_of(&Resources::of(doc, &stream).ok()?.value?)
}

/// Resource dictionary of a holder.
fn resources_of(doc: &Document, h: Holder) -> Option<Arc<Parsed>> {
    let (Holder::Dict(id) | Holder::In(id)) = h;
    doc.get(id).ok()?
}

/// The resource dictionary of `h` in its object `parsed`.
fn resources_in(h: Holder, parsed: &Parsed) -> Option<&Dict> {
    let dict = body_dict(parsed)?;
    match h {
        Holder::Dict(_) => Some(dict),
        Holder::In(_) => dict.get(b"Resources")?.as_dict(),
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

/// What a dictionary that [`holders`] walks is to the object that names it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    Appearance,
    States,
    Form,
    Font,
    /// `/DR` or a kept `/Resources`: both go through [`Holders::keep`].
    Kept,
}

/// What [`holders`] has walked: an object once in each role it has. In a damaged file one object is an
/// `/AP` and its own states, and only the second walk finds what stands there.
#[derive(Default)]
struct Walks {
    seen: BTreeSet<(Role, ObjId)>,
    walked: Walked,
}

impl Walks {
    /// The dictionary `o` to walk as `role`; `None` for an object that was walked so.
    fn first<'a>(&mut self, doc: &Document, role: Role, o: &'a Object) -> Option<DictRef<'a>> {
        let dict = match o {
            Object::Ref(id) => {
                let end = end(doc, *id)?;
                if !self.seen.insert((role, end)) {
                    return None;
                }
                dict_in(doc, end)?
            }
            o => dict_at(doc, o)?,
        };
        self.walked.add(role, dict.len());
        Some(dict)
    }
}

/// Entries that [`holders`] has walked, by [`Role`]: counted in the unit tests.
#[derive(Default)]
struct Walked(#[cfg(test)] [usize; 5]);

impl Walked {
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    fn add(&mut self, _role: Role, _entries: usize) {
        #[cfg(test)]
        {
            self.0[_role as usize] += _entries;
        }
    }
}

/// Holders of resource dictionaries (R7), a walk by entry.
pub(crate) struct Holders {
    /// All `/Resources` dictionaries by holders.
    pub all: BTreeSet<Holder>,
    /// Dictionaries with an unexecuted holder → reason: their `/Font` is not touched.
    pub kept: BTreeMap<Holder, &'static str>,
    /// Fonts of `/Font` dictionaries with an unexecuted holder and of `/AcroForm /DR` → reason.
    pub fonts: BTreeMap<ObjId, &'static str>,
    /// ExtGStates and dictionaries of them that such a holder uses: their `/Font` stays.
    pub whole: BTreeSet<ObjId>,
    /// Annotation appearances with text that the pass did not execute.
    pub appearances: u64,
    walks: Walks,
}

impl Holders {
    /// The fonts and the ExtGStates of `res`, a dictionary that stays for the reason `why`. Of an object
    /// that several holders name the first reason holds.
    fn keep(&mut self, doc: &Document, res: &Object, why: &'static str) {
        let Some(res) = self.walks.first(doc, Role::Kept, res) else {
            return;
        };
        let fonts = &mut self.fonts;
        let names = res
            .get(b"Font")
            .and_then(|o| self.walks.first(doc, Role::Font, o));
        for (_, font) in names.iter().flat_map(|names| names.iter()) {
            if let Some(font) = font.as_ref_id().and_then(|id| end(doc, id)) {
                fonts.entry(font).or_insert(why);
            }
        }
        each_state(doc, &res, &mut self.whole, &mut |_, state| {
            let object = |font: SetFont<'_>| match font {
                SetFont::Object(font) => Some(font),
                SetFont::Direct(..) => None,
            };
            if let Some(font) = set_font(doc, state, object) {
                fonts.entry(font).or_insert(why);
            }
        });
    }
}

/// Streams of annotation appearances `/AP` (`/N`, `/D`, `/R`; a stream or a state dictionary).
fn appearance_streams(doc: &Document, ap: &Dict, out: &mut BTreeSet<ObjId>, walks: &mut Walks) {
    let mut push = |o: &Object| {
        let Some(id) = o.as_ref_id().and_then(|id| end(doc, id)) else {
            return;
        };
        if walks.seen.contains(&(Role::States, id)) {
            return;
        }
        if let Ok(Some(p)) = doc.get(id)
            && matches!(p.body, Body::Stream(_))
        {
            out.insert(id);
        } else if let Some(states) = walks.first(doc, Role::States, &Object::Ref(id)) {
            let streams = states.iter().filter_map(|(_, v)| v.as_ref_id());
            out.extend(streams.filter_map(|id| end(doc, id)));
        }
    };
    for key in [&b"N"[..], b"D", b"R"] {
        match ap.get(key) {
            Some(Object::Dict(states)) => states.iter().for_each(|(_, v)| push(v)),
            Some(o) => push(o),
            None => {}
        }
    }
}

/// The font of the `/Font` of an ExtGState.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum StateFont {
    /// The object at the end of its reference.
    Object(ObjId),
    /// The bytes of a dictionary written in the array, against ISO 32000-2, Table 57: the interpreter
    /// and gs take it.
    Direct(Vec<u8>),
}

impl StateFont {
    pub(crate) fn direct(font: &Dict) -> Option<Self> {
        let mut bytes = Vec::new();
        ifpdf_cos::write::dict(&mut bytes, font).ok()?;
        Some(StateFont::Direct(bytes))
    }
}

/// The font that an ExtGState sets.
pub(crate) enum SetFont<'a> {
    /// The object at the end of its reference.
    Object(ObjId),
    /// A dictionary written in the array; with the object that the array is, if it is one.
    Direct(Option<ObjId>, &'a Dict),
}

/// What `f` makes of the font in `state`; `None` for a value that is no array of a font and a number.
pub(crate) fn set_font<R>(
    doc: &Document,
    state: &Dict,
    f: impl FnOnce(SetFont<'_>) -> Option<R>,
) -> Option<R> {
    let font = state.get(b"Font")?;
    let at = match font {
        Object::Ref(id) => Some(end(doc, *id)?),
        _ => None,
    };
    value(doc, font, |array| {
        let Object::Array(a) = array else {
            return None;
        };
        value(doc, a.get(1)?, |size| {
            matches!(size, Object::Int(_) | Object::Real(_)).then_some(())
        })?;
        f(match a.first()? {
            Object::Dict(font) => SetFont::Direct(at, font),
            font => SetFont::Object(end(doc, font.as_ref_id()?)?),
        })
    })
}

/// Where an ExtGState of a resource dictionary is written.
enum StateAt<'a> {
    /// In the resource dictionary itself.
    Inside(&'a Name),
    /// In an `/ExtGState` dictionary that is an object.
    Category(ObjId, &'a Name),
    Object(ObjId),
}

/// The ExtGStates of the resource dictionary `res`. An object, a state or a dictionary of them, that
/// is in `seen` is passed over, the others go there.
fn each_state(
    doc: &Document,
    res: &Dict,
    seen: &mut BTreeSet<ObjId>,
    f: &mut dyn FnMut(StateAt<'_>, &Dict),
) {
    let end = |id: ObjId| end(doc, id);
    let mut walk = |states: &Dict, at: Option<ObjId>, seen: &mut BTreeSet<ObjId>| {
        for (name, state) in states.iter() {
            match state {
                Object::Dict(d) => f(
                    at.map_or(StateAt::Inside(name), |id| StateAt::Category(id, name)),
                    d,
                ),
                Object::Ref(r) => {
                    if let Some(id) = end(*r)
                        && seen.insert(id)
                        && let Ok(Some(p)) = doc.get(id)
                        && let Body::Object(Object::Dict(d)) = &p.body
                    {
                        f(StateAt::Object(id), d);
                    }
                }
                _ => {}
            }
        }
    };
    match res.get(b"ExtGState") {
        Some(Object::Dict(states)) => walk(states, None, seen),
        Some(Object::Ref(r)) => {
            if let Some(id) = end(*r)
                && seen.insert(id)
                && let Ok(Some(p)) = doc.get(id)
                && let Body::Object(Object::Dict(states)) = &p.body
            {
                walk(states, Some(id), seen);
            }
        }
        _ => {}
    }
}

/// Takes `/Font` out of the ExtGStates `names` of the dictionary `states`.
fn drop_state_fonts(states: &mut Dict, names: &[Name]) {
    for name in names {
        if let Some(Object::Dict(state)) = states.get(name.as_bytes()) {
            let mut state = state.clone();
            state.remove(b"Font");
            states.insert(name.clone(), Object::Dict(state));
        }
    }
}

/// The same in the direct `/ExtGState` of a resource dictionary.
fn drop_inside(res: &mut Dict, names: &[Name]) {
    if !names.is_empty()
        && let Some(Object::Dict(states)) = res.get(b"ExtGState")
    {
        let mut states = states.clone();
        drop_state_fonts(&mut states, names);
        res.insert(Name::new("ExtGState"), Object::Dict(states));
    }
}

/// The `/Font` of ExtGStates that go with the fonts: those that load. At another the interpreter
/// and gs stop, and without it the keys behind it would come alive.
#[derive(Default)]
struct StateFonts {
    /// The direct entries of direct `/ExtGState` dictionaries.
    inside: BTreeMap<Holder, Vec<Name>>,
    /// The direct entries of `/ExtGState` objects.
    categories: BTreeMap<ObjId, Vec<Name>>,
    objects: BTreeSet<ObjId>,
    /// The copies of the direct `/Resources` of Type 3 fonts, without `/Font` in either place.
    copies: BTreeMap<crate::collect::T3Key, Dict>,
}

impl StateFonts {
    fn find(
        doc: &Document,
        c: &Collected,
        all: &BTreeSet<Holder>,
        kept: &BTreeMap<Holder, &'static str>,
        mut whole: BTreeSet<ObjId>,
        limits: &crate::Limits,
    ) -> Result<Self, Error> {
        let mut out = StateFonts::default();
        // Whether the font written directly in an array that is an object goes: asked once for it.
        let mut arrays: BTreeMap<ObjId, bool> = BTreeMap::new();
        let mut goes = |state: &Dict| {
            let direct =
                |font: &Dict| StateFont::direct(font).is_some_and(|f| c.gs_fonts.contains(&f));
            let goes = |font: SetFont<'_>| {
                Some(match font {
                    SetFont::Object(id) => c.gs_fonts.contains(&StateFont::Object(id)),
                    SetFont::Direct(None, font) => direct(font),
                    SetFont::Direct(Some(at), font) => {
                        *arrays.entry(at).or_insert_with(|| direct(font))
                    }
                })
            };
            set_font(doc, state, goes) == Some(true)
        };
        // The names inside `res`; the objects go to `out`.
        let mut states = |out: &mut StateFonts, res: &Dict| {
            let mut inside = Vec::new();
            each_state(doc, res, &mut whole, &mut |at, state| {
                if !goes(state) {
                    return;
                }
                match at {
                    StateAt::Inside(name) => inside.push(name.clone()),
                    StateAt::Category(id, name) => {
                        out.categories.entry(id).or_default().push(name.clone());
                    }
                    StateAt::Object(id) => {
                        out.objects.insert(id);
                    }
                }
            });
            inside
        };
        if !c.gs_fonts.is_empty() {
            for h in all.iter().filter(|h| !kept.contains_key(h)) {
                if let Some(parsed) = resources_of(doc, *h)
                    && let Some(res) = resources_in(*h, &parsed)
                {
                    let names = states(&mut out, res);
                    if !names.is_empty() {
                        out.inside.insert(*h, names);
                    }
                }
            }
        }
        let mut memory = c.memory;
        for f in &c.forms {
            if let Form::Type3(t) = f
                && let Some(Object::Dict(d)) = &t.source.resources
                && !out.copies.contains_key(&t.font)
            {
                memory = memory.saturating_add(copy_weight(&t.source.resources));
                if memory > limits.memory {
                    return Err(Error::limit("memory", limits.memory as u64));
                }
                let names = states(&mut out, d);
                let mut copy = d.clone();
                copy.remove(b"Font");
                drop_inside(&mut copy, &names);
                out.copies.insert(t.font.clone(), copy);
            }
        }
        Ok(out)
    }
}

/// Holders of resource dictionaries (R7): a walk by entry; an unexecuted holder is a stream with
/// text that the pass did not execute, a Type 3 dictionary, `/AcroForm /DR`. The streams asked for
/// text decode at most `bytes` together.
pub(crate) fn holders(
    doc: &Document,
    executed: &BTreeSet<ObjId>,
    translated: &BTreeSet<ObjId>,
    limit: usize,
    bytes: usize,
) -> Result<Holders, Error> {
    let mut reading = ifpdf_content::edit::Reading::new(doc, bytes);
    let store = doc.store();
    let seen = reachable(store, limit)?;
    let mut appearance = BTreeSet::new();
    let mut out = Holders {
        all: BTreeSet::new(),
        kept: BTreeMap::new(),
        fonts: BTreeMap::new(),
        whole: BTreeSet::new(),
        appearances: 0,
        walks: Walks::default(),
    };
    for id in &seen {
        if let Ok(Some(p)) = store.get(*id)
            && let Body::Object(Object::Dict(d)) = &p.body
            && let Some(ap) = d.get(b"AP")
            && let Some(ap) = out.walks.first(doc, Role::Appearance, ap)
        {
            appearance_streams(doc, &ap, &mut appearance, &mut out.walks);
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
        if let Some(form) = dict.get(b"AcroForm")
            && let Some(form) = out.walks.first(doc, Role::Form, form)
            && let Some(dr) = form.get(b"DR")
        {
            if let Some(dr) = dr.as_ref_id().and_then(|id| end(doc, id)) {
                out.kept.entry(Holder::Dict(dr)).or_insert(KEPT_DR);
            }
            out.keep(doc, dr, KEPT_DR);
        }
        // A Type 3 dictionary holds its `/Resources` unexecuted only if the font stayed; for a
        // translated one its `/Font` follows R7.
        let type3 = dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Type3")
            && !translated.contains(id);
        // Only a stream with resources, and an appearance, can be such a holder: an image, a font or a
        // profile is not read.
        let unexecuted = stream
            && !executed.contains(id)
            && (dict.contains_key(b"Resources") || appearance.contains(id))
            && crate::shows_text(&mut reading, *id);
        if unexecuted && appearance.contains(id) {
            out.appearances += 1;
        }
        let Some(res) = dict.get(b"Resources") else {
            continue;
        };
        let h = match res {
            Object::Ref(r) => match end(doc, *r) {
                Some(end) => Holder::Dict(end),
                None => continue,
            },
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
        out.keep(doc, res, why);
    }
    Ok(out)
}

/// The forms that pieces call, not those inside a group.
fn shapes(pieces: &[Piece]) -> BTreeSet<usize> {
    pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Form(s) => Some(s.form as usize),
            Piece::Stroke(i, _) => Some(*i),
            Piece::Bytes(_) | Piece::Path(..) | Piece::Clip(_) | Piece::Group(..) => None,
        })
        .collect()
}

/// A replacement or an insertion: the place, the modulus of its stream and the pieces.
pub(crate) struct Write {
    pub stream: ObjId,
    pub span: ifpdf_content::Span,
    pub m: f64,
    pub pieces: Vec<Piece>,
}

/// Transaction: replacements, forms, resources, freeing (`keep_unreachable`: only of what the input
/// reached).
pub(crate) fn commit(
    doc: &mut Document,
    c: &Collected,
    modified: Option<Vec<u8>>,
    keep_unreachable: bool,
    limits: &crate::Limits,
    report: &mut Report,
) -> Result<(), Error> {
    // Holders and form names are by entry.
    let holders = holders(
        doc,
        &c.executed,
        &c.type3_fonts,
        limits.holders,
        limits.bytes,
    )?;
    // One replacement per place: its variants must agree (R8), one d per stream.
    let mut spent = 0usize;
    let mut writes = Vec::new();
    for (stream, sites) in &c.sites {
        let m = sites.values().flatten().fold(0.0f64, |m, s| m.max(s.ctm));
        for (span, variants) in sites {
            let Some(pieces) = agreed(variants, m, &c.forms, &mut spent)? else {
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
            };
            writes.push(Write {
                stream: *stream,
                span: *span,
                m,
                pieces,
            });
        }
    }
    let ready = ready(doc, c, writes, Some(holders), limits, &mut spent, None)?;
    write(doc, c, ready, modified, keep_unreachable, limits, report)
}

/// [`commit`] with a list: what cannot be written leaves its items, and the rest is made anew. Where no
/// item changes, the document is not touched.
pub(crate) fn commit_chosen(
    doc: &mut Document,
    c: &mut Collected,
    chosen: &mut Chosen,
    modified: Option<Vec<u8>>,
    keep_unreachable: bool,
    limits: &crate::Limits,
    report: &mut Report,
) -> Result<(), Error> {
    let mut spent = 0usize;
    loop {
        let (writes, places) = chosen.writes();
        if writes.is_empty() {
            return Ok(());
        }
        let mut failed = Vec::new();
        let ready = ready(doc, c, writes, None, limits, &mut spent, Some(&mut failed))?;
        if failed.is_empty() {
            return write(doc, c, ready, modified, keep_unreachable, limits, report);
        }
        let left = chosen.left();
        let mut first = None;
        let mut bytes = 0;
        for (what, error) in failed {
            for what in what {
                bytes += match what {
                    Failed::Place(k) => places
                        .get(k)
                        .map_or(0, |at| chosen.refused(at, false, &error)),
                    Failed::Edit(k) => places
                        .get(k)
                        .map_or(0, |at| chosen.refused(at, true, &error)),
                    Failed::Page(page) => {
                        let ran = c.pages.iter().filter(|(_, pages)| pages.contains(&page));
                        chosen.leave_on(&ran.map(|(stream, _)| *stream).collect(), &error)
                    }
                    Failed::All => chosen.leave_every(&error),
                };
            }
            first.get_or_insert(error);
        }
        bytes += chosen.spread();
        c.charge(bytes, limits)?;
        if let Some(error) = first.filter(|_| chosen.left() == left) {
            return Err(error);
        }
    }
}

/// What cannot be made in a run with a list.
enum Failed {
    /// The write of this number, for its pieces; for its edit, which was given back.
    Place(usize),
    Edit(usize),
    /// The names of the page are not known.
    Page(usize),
    All,
}

/// Without a list the error ends the run, as a limit does in any.
fn refuse(
    failed: &mut Option<&mut Vec<(Vec<Failed>, Error)>>,
    what: impl IntoIterator<Item = Failed>,
    error: Error,
) -> Result<(), Error> {
    match failed {
        Some(failed) if error.code != codes::LIMIT => {
            let what: Vec<Failed> = what.into_iter().collect();
            if !what.is_empty() {
                failed.push((what, error));
            }
            Ok(())
        }
        _ => Err(error),
    }
}

/// All that a transaction writes.
struct Ready {
    prepared: ifpdf_content::edit::Prepared,
    names: Vec<Vec<u8>>,
    groups: BTreeMap<usize, (Vec<Piece>, f64)>,
    /// The holders that get forms, in their `/XObject` or in the object that it refers to.
    gets: BTreeSet<Holder>,
    /// The forms of a dictionary, in the order of the new entries.
    entries: BTreeMap<Target, Vec<usize>>,
    puts: BTreeMap<usize, Put>,
    state_fonts: StateFonts,
    /// `None` with a list: no font leaves.
    holders: Option<Holders>,
}

/// A dictionary that gets the names of forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    /// The `/XObject` object of one or more holders.
    Object(ObjId),
    /// The direct `/XObject` of a holder; one that has none, or a reference to no dictionary, gets it.
    In(Holder),
}

/// Where the names of the forms that the holder `h` gets are written.
fn target(doc: &Document, h: Holder) -> Target {
    let of = |parsed: &Parsed| {
        let id = resources_in(h, parsed)?.get(b"XObject")?.as_ref_id()?;
        let end = end(doc, id)?;
        let dict = matches!(&doc.get(end).ok()??.body, Body::Object(Object::Dict(_)));
        dict.then_some(Target::Object(end))
    };
    let found = resources_of(doc, h).and_then(|parsed| of(&parsed));
    found.unwrap_or(Target::In(h))
}

/// The forms of each dictionary, in the order of its new entries: by holder, then by form. Each pair is
/// an entry of the output, and more of them than `bound` are [`codes::LIMIT`].
fn entries(
    targets: &BTreeMap<Holder, (Target, BTreeSet<ObjId>)>,
    uses: &BTreeMap<ObjId, BTreeSet<usize>>,
    bound: usize,
) -> Result<BTreeMap<Target, Vec<usize>>, Error> {
    #[derive(Default)]
    struct Of<'a> {
        streams: BTreeSet<&'a ObjId>,
        has: BTreeSet<usize>,
        order: Vec<usize>,
    }
    let mut all: BTreeMap<Target, Of<'_>> = BTreeMap::new();
    let mut pairs = 0usize;
    for (target, streams) in targets.values() {
        let of = all.entry(*target).or_default();
        let from = of.order.len();
        for stream in streams {
            // The holders of one dictionary mostly run the same streams.
            if !of.streams.insert(stream) {
                continue;
            }
            for form in uses.get(stream).into_iter().flatten() {
                if of.has.insert(*form) {
                    pairs += 1;
                    if pairs > bound {
                        return Err(Error::limit("resource entries", bound as u64));
                    }
                    of.order.push(*form);
                }
            }
        }
        if let Some(new) = of.order.get_mut(from..) {
            new.sort_unstable();
        }
    }
    Ok(all.into_iter().map(|(at, of)| (at, of.order)).collect())
}

/// The names of all forms: `/TPn`, or where that is taken the first free `/TPn_k` (R6). Taken are the
/// names of the `/XObject` dictionaries that the form is written into, and the taken names of the pages
/// that show it (`taken_by_page`). `spent` counts the lookups.
fn form_names(
    doc: &Document,
    c: &Collected,
    uses: &BTreeMap<ObjId, BTreeSet<usize>>,
    targets: &BTreeMap<Holder, (Target, BTreeSet<ObjId>)>,
    limits: &crate::Limits,
    spent: &mut usize,
    failed: &mut Option<&mut Vec<(Vec<Failed>, Error)>>,
) -> Result<Vec<Vec<u8>>, Error> {
    type Taken = Arc<BTreeSet<Name>>;
    const PREFIX: &[u8] = b"TP";
    // What is kept of each dictionary, and the dictionaries of each stream.
    let mut memory = c.memory;
    let mut dicts: BTreeMap<Target, Taken> = BTreeMap::new();
    let mut of_stream: BTreeMap<ObjId, BTreeSet<Target>> = BTreeMap::new();
    for (h, (target, streams)) in targets {
        for stream in streams {
            of_stream.entry(*stream).or_default().insert(*target);
        }
        if dicts.contains_key(target) {
            continue;
        }
        let parsed = resources_of(doc, *h);
        let x = parsed
            .as_ref()
            .and_then(|parsed| dict_at(doc, resources_in(*h, parsed)?.get(b"XObject")?));
        let mut names = BTreeSet::new();
        for (name, _) in x.iter().flat_map(|x| x.iter()) {
            if name.as_bytes().starts_with(PREFIX) {
                memory = memory.saturating_add(64 + name.as_bytes().len());
                if memory > limits.memory {
                    return Err(Error::limit("memory", limits.memory as u64));
                }
                names.insert(name.clone());
            }
        }
        dicts.insert(*target, Arc::new(names));
    }
    let pages: BTreeSet<usize> = uses
        .keys()
        .flat_map(|stream| c.pages.get(stream).into_iter().flatten().copied())
        .collect();
    let pages: Vec<usize> = pages.into_iter().collect();
    let of = &[ifpdf_model::Category::XObject];
    let left = limits.memory.saturating_sub(memory);
    let ask = |pages: &[usize]| {
        let names = ifpdf_content::edit::taken_by_page(doc, pages, of, PREFIX, left);
        names.map_err(|e| Error::model(&e))
    };
    let taken = match ask(&pages) {
        Ok(taken) => taken,
        // With a list the pages that fail are told one by one, and the names are not for use.
        Err(error) if failed.is_some() && error.code != codes::LIMIT => {
            let mut known = false;
            for page in pages {
                if let Err(error) = ask(&[page]) {
                    refuse(failed, [Failed::Page(page)], error)?;
                    known = true;
                }
            }
            if !known {
                return Err(error);
            }
            return Ok((0..c.forms.len()).map(|i| form_name(i, 0)).collect());
        }
        Err(error) => return Err(error),
    };
    // The forms whose first name is among those taken; a set is told by its address here.
    let mut met = vec![false; c.forms.len()];
    let mut seen = BTreeSet::new();
    for names in taken.iter().chain(dicts.values()) {
        if !seen.insert(Arc::as_ptr(names)) {
            continue;
        }
        for name in names.iter() {
            let digits = name.as_bytes().strip_prefix(PREFIX).unwrap_or_default();
            let number = std::str::from_utf8(digits)
                .ok()
                .and_then(|d| d.parse().ok());
            if let Some(i) = number.and_then(|n: usize| n.checked_sub(1))
                && let Some(met) = met.get_mut(i)
            {
                *met = true;
            }
        }
    }
    let mut callers: BTreeMap<usize, Vec<ObjId>> = BTreeMap::new();
    for (stream, forms) in uses {
        for i in forms.iter().filter(|i| met.get(**i) == Some(&true)) {
            callers.entry(*i).or_default().push(*stream);
        }
    }
    // The distinct sets of each stream, by address.
    let sets = |stream: &ObjId| {
        let ran = c.pages.get(stream).into_iter().flatten();
        let pages = ran.filter_map(|p| taken.get(pages.binary_search(p).ok()?));
        let into = of_stream.get(stream).into_iter().flatten();
        let into = into.filter_map(|target| dicts.get(target));
        let sets = pages.chain(into).filter(|names| !names.is_empty());
        sets.map(|names| (Arc::as_ptr(names), names))
            .collect::<BTreeMap<_, _>>()
    };
    let mut known: BTreeMap<ObjId, BTreeMap<*const BTreeSet<Name>, &Taken>> = BTreeMap::new();
    let mut names = Vec::with_capacity(c.forms.len());
    for i in 0..c.forms.len() {
        let mut all = BTreeMap::new();
        for stream in callers.get(&i).into_iter().flatten() {
            let of = known.entry(*stream).or_insert_with(|| sets(stream));
            compare(spent, of.len())?;
            all.extend(of.iter().map(|(at, names)| (*at, *names)));
        }
        let mut k = 0;
        loop {
            let name = form_name(i, k);
            let asked = Name::new(name.clone());
            compare(spent, all.len())?;
            if !all.values().any(|names| names.contains(&asked)) {
                names.push(name);
                break;
            }
            k += 1;
        }
    }
    Ok(names)
}

/// The work before the transaction for `writes`, in the order of their streams: names, forms,
/// dictionaries, edits. What cannot be made goes to `failed`; then the result is not for use.
fn ready(
    doc: &Document,
    c: &Collected,
    mut writes: Vec<Write>,
    mut holders: Option<Holders>,
    limits: &crate::Limits,
    spent: &mut usize,
    mut failed: Option<&mut Vec<(Vec<Failed>, Error)>>,
) -> Result<Ready, Error> {
    let mut uses: BTreeMap<ObjId, BTreeSet<usize>> = BTreeMap::new();
    let mut groups: BTreeMap<usize, (Vec<Piece>, f64)> = BTreeMap::new();
    for write in &mut writes {
        let mut called = shapes(&write.pieces);
        for p in &mut write.pieces {
            if let Piece::Group(i, inner) = p {
                called.insert(*i);
                groups.insert(*i, (std::mem::take(inner), write.m));
            }
        }
        if !called.is_empty() {
            uses.entry(write.stream).or_default().append(&mut called);
        }
    }
    // The writes whose pieces hold one of the forms `of`.
    let holding = |writes: &[Write],
                   groups: &BTreeMap<usize, (Vec<Piece>, f64)>,
                   of: &dyn Fn(ObjId, usize) -> bool| {
        let holds = |write: &Write| {
            let inner = write.pieces.iter().filter_map(|p| match p {
                Piece::Group(i, _) => Some(*i),
                _ => None,
            });
            let own = shapes(&write.pieces);
            inner
                .flat_map(|i| {
                    let pieces = groups.get(&i).map(|(pieces, _)| shapes(pieces));
                    pieces.into_iter().flatten().chain([i])
                })
                .chain(own)
                .any(|i| of(write.stream, i))
        };
        let found = writes.iter().enumerate().filter(|(_, write)| holds(write));
        found.map(|(k, _)| Failed::Place(k)).collect::<Vec<_>>()
    };
    // A form that no place calls is not written.
    let mut live: BTreeSet<usize> = uses.values().flatten().copied().collect();
    for (pieces, _) in groups.values() {
        live.extend(shapes(pieces));
    }
    // The streams with forms of each holder.
    let mut targets: BTreeMap<Holder, BTreeSet<ObjId>> = BTreeMap::new();
    let mut of_page: BTreeMap<usize, Option<Holder>> = BTreeMap::new();
    for stream in uses.keys() {
        let mut found = false;
        let mut add = |h: Option<Holder>| {
            if let Some(h) = h {
                targets.entry(h).or_default().insert(*stream);
                found = true;
            }
        };
        match c.contents.get(stream) {
            Some(pages) => {
                for p in pages {
                    let h = of_page.entry(*p);
                    add(*h.or_insert_with(|| stream_holder(doc, *stream, Some(*p))));
                }
            }
            None => add(stream_holder(doc, *stream, None)),
        }
        if !found {
            let error = Error::at(
                codes::NOT_READY,
                "stream with glyph forms has no resource dictionary",
                crate::Place {
                    page: first_page(c, *stream),
                    stream: Some(*stream),
                    offset: None,
                    operator: None,
                },
            );
            refuse(
                &mut failed,
                holding(&writes, &groups, &|s, _| s == *stream),
                error,
            )?;
        }
    }
    let targets: BTreeMap<Holder, (Target, BTreeSet<ObjId>)> = targets
        .into_iter()
        .map(|(h, streams)| (h, (target(doc, h), streams)))
        .collect();
    let entries = entries(&targets, &uses, doc.store().limits().edit_items())?;
    let names = form_names(doc, c, &uses, &targets, limits, spent, &mut failed)?;
    let gets = targets.into_keys().collect();
    let mut rewrite = Rewrite::new();
    let mut bytes = 0usize;
    for (k, write) in writes.iter().enumerate() {
        match render(
            &write.pieces,
            write.m,
            &names,
            limits.bytes.saturating_sub(bytes),
        ) {
            Ok(b) => {
                bytes += b.len();
                rewrite.replace(Scope::Object, write.span, b);
            }
            Err(error) => refuse(&mut failed, [Failed::Place(k)], error)?,
        }
    }
    if failed.is_none() {
        writes = Vec::new();
    }
    // Streams of forms are by entry, before the transaction (Type 3 decompresses `CharProcs`): those
    // of glyphs first, a group asks their boxes.
    let mut puts: BTreeMap<usize, Put> = BTreeMap::new();
    let mut boxes: Vec<Option<[f64; 4]>> = vec![None; c.forms.len()];
    for group in [false, true] {
        for (i, f) in c.forms.iter().enumerate() {
            if !live.contains(&i) || matches!(f, Form::Group) != group {
                continue;
            }
            let budget = limits.bytes.saturating_sub(bytes);
            let put = match (f, groups.get(&i)) {
                (Form::Group, Some((pieces, m))) => {
                    group_stream(pieces, *m, &names, &boxes, budget)
                }
                _ => form_stream(doc, c, f, budget),
            };
            let put = match put {
                Ok(put) => put,
                Err(error) => {
                    refuse(
                        &mut failed,
                        holding(&writes, &groups, &|_, form| form == i),
                        error,
                    )?;
                    continue;
                }
            };
            if let Put::Stream { data, .. } = &put {
                bytes += data.len();
            }
            if let Form::Type3(t) = f {
                bytes = bytes.saturating_add(copy_weight([&t.source.matrix]));
            }
            if bytes > limits.bytes {
                return Err(Error::limit("bytes", limits.bytes as u64));
            }
            if !group
                && !groups.is_empty()
                && let Some(b) = boxes.get_mut(i)
            {
                *b = form_box(doc, &put);
            }
            puts.insert(i, put);
        }
    }
    let state_fonts = match &mut holders {
        Some(h) => {
            let whole = std::mem::take(&mut h.whole);
            StateFonts::find(doc, c, &h.all, &h.kept, whole, limits)?
        }
        None => {
            let (all, kept) = (BTreeSet::new(), BTreeMap::new());
            StateFonts::find(doc, c, &all, &kept, BTreeSet::new(), limits)?
        }
    };
    let prepared = if failed.is_none() {
        rewrite.prepare(doc).map_err(|e| Error::model(&e))?
    } else {
        match rewrite.prepare_each(doc) {
            Ok((prepared, back)) => {
                let mut at: BTreeMap<ifpdf_content::Span, Vec<usize>> = BTreeMap::new();
                for (k, write) in writes.iter().enumerate().filter(|_| !back.is_empty()) {
                    at.entry(write.span).or_default().push(k);
                }
                for (span, error) in back {
                    let places = at.remove(&span).unwrap_or_default();
                    let places = places.into_iter().map(Failed::Edit);
                    refuse(&mut failed, places, Error::model(&error))?;
                }
                prepared
            }
            Err(error) => {
                refuse(&mut failed, [Failed::All], Error::model(&error))?;
                Rewrite::new().prepare(doc).map_err(|e| Error::model(&e))?
            }
        }
    };
    Ok(Ready {
        prepared,
        names,
        groups,
        gets,
        entries,
        puts,
        state_fonts,
        holders,
    })
}

/// The transaction.
fn write(
    doc: &mut Document,
    c: &Collected,
    ready: Ready,
    modified: Option<Vec<u8>>,
    keep_unreachable: bool,
    limits: &crate::Limits,
    report: &mut Report,
) -> Result<(), Error> {
    let Ready {
        prepared,
        names,
        groups,
        gets,
        entries,
        puts,
        mut state_fonts,
        holders,
    } = ready;
    let fonts_leave = holders.is_some();
    let (mut all, kept, kept_fonts, appearances) = match holders {
        Some(h) => (h.all, h.kept, h.fonts, h.appearances),
        None => (BTreeSet::new(), BTreeMap::new(), BTreeMap::new(), 0),
    };
    all.extend(&gets);
    let count = puts.len() as u64;
    let options = EditOptions { modified };
    let forms = &c.forms;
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
    let input: Option<BTreeSet<u32>> = if keep_unreachable {
        let reached = reachable(doc.store(), limit)?;
        Some(reached.iter().map(|id| id.num).collect())
    } else {
        None
    };
    doc.edit_pages(|edit| {
        let rewritten = prepared.commit(edit, &options, &[], &[])?;
        warnings.extend(rewritten.warnings);
        let mut ids: BTreeMap<usize, ObjId> = BTreeMap::new();
        // The direct `/Resources` of a Type 3 font is one new object per font, without `/Font` (R7:
        // a glyph without text, item 8).
        let mut direct: BTreeMap<crate::collect::T3Key, ObjId> = BTreeMap::new();
        let (outer, single): (Vec<_>, Vec<_>) =
            puts.into_iter().partition(|(i, _)| groups.contains_key(i));
        for (i, mut put) in single.into_iter().chain(outer) {
            if let Some((pieces, _)) = groups.get(&i)
                && let Put::Stream { dict, .. } = &mut put
            {
                let mut x = Dict::default();
                for f in shapes(pieces) {
                    if let (Some(name), Some(id)) = (names.get(f), ids.get(&f)) {
                        x.insert(Name::new(name.clone()), Object::Ref(*id));
                    }
                }
                let mut r = Dict::default();
                r.insert(Name::new("XObject"), Object::Dict(x));
                dict.insert(Name::new("Resources"), Object::Dict(r));
            }
            if let Some(Form::Type3(t)) = forms.get(i)
                && matches!(t.source.resources, Some(Object::Dict(_)))
            {
                let id = match direct.get(&t.font) {
                    Some(id) => *id,
                    None => {
                        let d = state_fonts.copies.remove(&t.font).unwrap_or_default();
                        let id = edit.batch().add(Put::Object(Object::Dict(d)))?;
                        direct.insert(t.font.clone(), id);
                        id
                    }
                };
                if let Put::Stream { dict, .. } = &mut put {
                    dict.insert(Name::new("Resources"), Object::Ref(id));
                }
            }
            ids.insert(i, edit.batch().add(put)?);
        }
        for id in std::mem::take(&mut state_fonts.objects) {
            edit.batch().edit(id, |put| {
                if let Put::Object(Object::Dict(state)) = put {
                    state.remove(b"Font");
                }
                Ok(())
            })?;
        }
        for (id, names) in std::mem::take(&mut state_fonts.categories) {
            edit.batch().edit(id, move |put| {
                if let Put::Object(Object::Dict(states)) = put {
                    drop_state_fonts(states, &names);
                }
                Ok(())
            })?;
        }
        for (target, of) in entries {
            let named = of
                .into_iter()
                .filter_map(|i| Some((Name::new(names.get(i)?.clone()), *ids.get(&i)?)));
            let insert = |x: &mut Dict| {
                for (name, id) in named {
                    x.insert(name, Object::Ref(id));
                }
            };
            match target {
                Target::Object(x) => edit.batch().edit(x, |put| {
                    if let Put::Object(Object::Dict(x)) = put {
                        insert(x);
                    }
                    Ok(())
                })?,
                Target::In(h) => edit_resources(edit.batch(), h, |r| {
                    // In its place: the order of the keys stays.
                    let mut x = match r.insert(Name::new("XObject"), Object::Null) {
                        Some(Object::Dict(x)) => x,
                        _ => Dict::default(),
                    };
                    insert(&mut x);
                    r.insert(Name::new("XObject"), Object::Dict(x));
                })?,
            }
        }
        for h in &all {
            let drop_font = fonts_leave && !kept.contains_key(h);
            if !drop_font && !gets.contains(h) {
                continue;
            }
            let inside = state_fonts.inside.remove(h).unwrap_or_default();
            edit_resources(edit.batch(), *h, move |r| {
                if drop_font {
                    r.remove(b"Font");
                    drop_inside(r, &inside);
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
            let kept = input.as_ref().is_some_and(|input| !input.contains(&n));
            if kept || reached_nums.contains(&n) {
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
        for id in reached.iter().filter(|_| fonts_leave) {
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
    report.forms = count;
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

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use ifpdf_model::{Document, ObjId};

    use super::{Holder, Holders, KEPT_DR, KEPT_TYPE3, Target};
    use crate::collect::tests::{document, stream};

    fn walk(doc: &Document) -> Holders {
        let none = BTreeSet::new();
        super::holders(doc, &none, &none, 1 << 20, 1 << 20).unwrap()
    }

    /// What many objects name is walked once for each role it has, and the reasons stay. A
    /// dictionary that is an `/AP` and its own states is walked in both roles.
    #[test]
    fn what_objects_share_is_walked_once() {
        let (objects, entries) = (1_000, 1_000);
        let of = |objects: usize| {
            let named: String = (0..objects).map(|i| format!("{} 0 R ", 13 + i)).collect();
            let states: String = (0..entries).map(|i| format!("/S{i} 8 0 R ")).collect();
            let fonts: String = (0..entries).map(|i| format!("/F{i} 9 0 R ")).collect();
            let mut all = vec![
                format!("<< /Type /Catalog /Pages 2 0 R /Other [{named} 10 0 R] >>"),
                "<< /Type /Pages /Kids [] /Count 0 >>".to_owned(),
                "<< /N 4 0 R >>".to_owned(),
                format!("<< {states} >>"),
                "<< /Fields [] /DR 6 0 R >>".to_owned(),
                "<< /Font 7 0 R /ExtGState << /G << /Font [12 0 R 1] >> >> >>".to_owned(),
                format!("<< {fonts} >>"),
                stream("", "q Q"),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
                "<< /AP 11 0 R >>".to_owned(),
                format!("<< /N 11 0 R /Off {} 0 R >>", 13 + objects),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_owned(),
            ];
            all.extend((0..objects).map(|_| {
                "<< /Subtype /Type3 /AP 3 0 R /AcroForm 5 0 R /Resources 6 0 R >>".to_owned()
            }));
            all.push(stream("", "BT /F 1 Tf (a) Tj ET"));
            walk(&document(&all))
        };
        let (one, many) = (of(1), of(objects));
        println!(
            "entries walked: {:?} and {:?}",
            one.walks.walked.0, many.walks.walked.0
        );
        assert!(one.fonts == many.fonts && one.kept == many.kept);
        let id = |num| ObjId { num, r#gen: 0 };
        for (font, why) in [(9, KEPT_DR), (12, KEPT_DR)] {
            assert_eq!(many.fonts.get(&id(font)), Some(&why));
        }
        assert_eq!(many.kept.len(), 1);
        assert_ne!(many.kept.values().next(), Some(&KEPT_TYPE3));
        assert_eq!((one.appearances, many.appearances), (1, 1));
        for (one, many) in one.walks.walked.0.iter().zip(many.walks.walked.0) {
            assert!(many <= one + objects, "{many} entries against {one}");
        }
    }

    /// The entries stop at the bound while they are made, 10,000 of them here; a dictionary of many
    /// holders has each form once, in the order in which the holders give them.
    #[test]
    fn the_entries_of_the_output_are_bounded() {
        let id = |num| ObjId { num, r#gen: 0 };
        let uses = BTreeMap::from([
            (id(1), (0..100).collect()),
            (id(2), BTreeSet::from([100, 7])),
        ]);
        let holder =
            |at: fn(u32) -> Target| move |n| (Holder::In(id(n)), (at(n), BTreeSet::from([id(1)])));
        let own = |n| Target::In(Holder::In(ObjId { num: n, r#gen: 0 }));
        let each: BTreeMap<_, _> = (10..110).map(holder(own)).collect();
        assert_eq!(
            super::entries(&each, &uses, 1_000).unwrap_err().code,
            crate::codes::LIMIT
        );
        assert_eq!(super::entries(&each, &uses, 10_000).unwrap().len(), 100);
        let one = |_| Target::Object(ObjId { num: 5, r#gen: 0 });
        let mut shared: BTreeMap<_, _> = (10..110).map(holder(one)).collect();
        shared.insert(Holder::In(id(9)), (one(9), BTreeSet::from([id(2)])));
        let found = super::entries(&shared, &uses, 101).unwrap();
        let mut order = vec![7, 100];
        order.extend((0..100).filter(|form| *form != 7));
        assert_eq!(found, BTreeMap::from([(one(9), order)]));
    }
}
