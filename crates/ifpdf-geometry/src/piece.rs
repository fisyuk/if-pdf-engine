//! Item 2 (design "Item 2"): the raw tree of a page's own `/PieceInfo` (ISO 32000-2, 14.5) as
//! stored, a stream with its decoded data and a Form XObject also as its paths. No key of the tree
//! is interpreted: the names pass through as bytes.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::decode_charge;
use ifpdf_content::edit::{OpTarget, each_operator};
use ifpdf_model::filter::Work;
use ifpdf_model::{Dict, Document, ErrorKind, Name, ObjId, Object, Page, Value, Warning};

use crate::flat::{Flat, Meter};
use crate::store::{self, Seg};
use crate::{Error, FormPath, FormPaths, Node, PathOp, PieceInfo, Ring, TreeOptions};

/// The `q` depth a form walk keeps; deeper `q`/`Q` pairs are counted, not saved.
const Q_DEPTH: usize = 1 << 16;

/// The most levels the tree walk takes, whatever `TreeLimits::depth` says: the walk recurses per
/// level, so a larger value would overflow the stack.
const MAX_DEPTH: usize = 256;

/// The items of an object ([`Value::items`]) from which on a `/XObject` dictionary kept of it counts in
/// `TreeLimits::data`, and the bytes of its names and strings from which on it does.
const HEAVY: usize = 1024;
const LONG: usize = HEAVY * size_of::<(Name, Object)>();

/// The painting operators (ISO 32000-2, 8.5.3.1, Table 59) and those that close the subpath first.
const PAINTS: [&[u8]; 10] = [
    b"n", b"f", b"F", b"f*", b"S", b"s", b"B", b"B*", b"b", b"b*",
];
const CLOSING: [&[u8]; 3] = [b"s", b"b", b"b*"];
const CLIPS: [&[u8]; 2] = [b"W", b"W*"];

/// An operator of a form that the walk follows.
#[derive(Clone, Debug)]
enum Op {
    Save,
    Restore,
    Cm([f64; 6]),
    Move([f64; 2]),
    Line([f64; 2]),
    Cubic([f64; 2], [f64; 2], [f64; 2]),
    /// `v`: the first control point is the current point.
    V([f64; 2], [f64; 2]),
    /// `y`: the second control point is the end.
    Y([f64; 2], [f64; 2]),
    Close,
    Rect([f64; 4]),
    Clip(&'static [u8]),
    Paint(&'static [u8]),
    Do(Vec<u8>),
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(v) => Some(*v as f64),
        Object::Real(v) => Some(v.value()),
        _ => None,
    }
    .filter(|v| v.is_finite())
}

fn numbers<const N: usize>(operands: &[Object]) -> Option<[f64; N]> {
    if operands.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (slot, operand) in out.iter_mut().zip(operands) {
        *slot = number(operand)?;
    }
    Some(out)
}

/// The operator as the walk follows it; `None`: skipped.
fn op(name: &[u8], operands: &[Object]) -> Option<Op> {
    if let Some(paint) = PAINTS.iter().find(|p| **p == name) {
        return Some(Op::Paint(paint));
    }
    if let Some(clip) = CLIPS.iter().find(|p| **p == name) {
        return Some(Op::Clip(clip));
    }
    Some(match name {
        b"q" => Op::Save,
        b"Q" => Op::Restore,
        b"cm" => Op::Cm(numbers(operands)?),
        b"m" => Op::Move(numbers(operands)?),
        b"l" => Op::Line(numbers(operands)?),
        b"c" => {
            let [a, b, c, d, e, f] = numbers(operands)?;
            Op::Cubic([a, b], [c, d], [e, f])
        }
        b"v" => {
            let [a, b, c, d] = numbers(operands)?;
            Op::V([a, b], [c, d])
        }
        b"y" => {
            let [a, b, c, d] = numbers(operands)?;
            Op::Y([a, b], [c, d])
        }
        b"h" => Op::Close,
        b"re" => Op::Rect(numbers(operands)?),
        b"Do" => match operands {
            [Object::Name(name)] => Op::Do(name.as_bytes().to_vec()),
            _ => return None,
        },
        _ => return None,
    })
}

/// A matrix array, or `None`.
fn matrix(object: Option<&Object>) -> Option<[f64; 6]> {
    match object? {
        Object::Array(items) => numbers(items),
        _ => None,
    }
}

/// A rectangle array, normalised.
fn rect(object: Option<&Object>) -> Option<[f64; 4]> {
    let [a, b, c, d] = match object? {
        Object::Array(items) => numbers::<4>(items)?,
        _ => return None,
    };
    Some([a.min(c), b.min(d), a.max(c), b.max(d)])
}

/// A form being walked.
struct Frame {
    id: ObjId,
    ops: Arc<[Op]>,
    at: usize,
    ctm: [f64; 6],
    saved: Vec<[f64; 6]>,
    over: usize,
    path: Vec<Seg>,
    current: [f64; 2],
    start: [f64; 2],
    clip: Option<&'static [u8]>,
}

struct Tree<'d, 'o> {
    doc: &'d Document,
    options: &'o TreeOptions,
    nodes: usize,
    bytes: usize,
    data: usize,
    seen: BTreeSet<ObjId>,
    /// Forms whose data decoded within the bounds (`true`) or not.
    decoded: BTreeMap<ObjId, bool>,
    parsed: BTreeMap<ObjId, Arc<[Op]>>,
    /// The `/Resources /XObject` of each form walked, resolved once. The values here and in the two
    /// maps below share the parsed objects they lie in; `None`: no such dictionary, or it does not
    /// fit in `TreeLimits::data`.
    xobjects: BTreeMap<ObjId, Option<Value>>,
    /// The `/XObject` dictionary of a `/Resources` that is an object of its own.
    resources: BTreeMap<ObjId, Option<Value>>,
    /// The `/XObject` dictionaries that are objects of their own.
    dictionaries: BTreeMap<ObjId, Option<Value>>,
    /// The objects the kept dictionaries lie in: each is weighed once.
    weighed: BTreeSet<ObjId>,
    /// The `/Matrix` of each target of a `Do` that is a form; `None`: it is no form.
    targets: BTreeMap<ObjId, Option<[f64; 6]>>,
    walks: usize,
    /// Operators walked by the call, repeats counted (`TreeLimits::operators`).
    walked: u64,
    flat: Flat,
    meter: Meter,
    /// The bounds hit: the tree is cut where they are, one warning each.
    hit: BTreeSet<&'static str>,
    /// Whether a path was dropped as not finite after the CTM (one warning per call).
    unbounded: bool,
    warnings: Vec<Warning>,
}

/// The bytes of the names and the strings of a dictionary, at every depth.
fn text(dict: &Dict) -> usize {
    let mut bytes = 0usize;
    let mut dicts = vec![dict];
    let mut rest: Vec<&Object> = Vec::new();
    loop {
        if let Some(object) = rest.pop() {
            match object {
                Object::Str(text) => bytes = bytes.saturating_add(text.len()),
                Object::Name(name) => bytes = bytes.saturating_add(name.as_bytes().len()),
                Object::Array(items) => rest.extend(items),
                Object::Dict(dict) => dicts.push(dict),
                _ => {}
            }
        } else if let Some(dict) = dicts.pop() {
            for (key, value) in dict.iter() {
                bytes = bytes.saturating_add(key.as_bytes().len());
                rest.push(value);
            }
        } else {
            return bytes;
        }
    }
}

/// Whether every coordinate of `seg` is finite.
fn finite(seg: &Seg) -> bool {
    match seg {
        Seg::Move(p) | Seg::Line(p) => p.iter().all(|v| v.is_finite()),
        Seg::Cubic(a, b, c) => [a, b, c].iter().all(|p| p.iter().all(|v| v.is_finite())),
        Seg::Close => true,
    }
}

fn warning(code: &'static str, text: String) -> Warning {
    Warning {
        code,
        text,
        object: None,
        offset: None,
    }
}

impl Tree<'_, '_> {
    /// A bound is hit: one `geometry.tree_cut` per bound.
    fn bound(&mut self, bound: &'static str) {
        if self.hit.insert(bound) {
            self.warnings.push(warning(
                "geometry.tree_cut",
                format!("the raw tree of /PieceInfo is cut at the {bound} bound"),
            ));
        }
    }

    fn cut(&mut self, bound: &'static str) -> Node {
        self.bound(bound);
        Node::Cut
    }

    /// Charges a node and `bytes` of names and strings: `Some(bound)` when one is hit.
    fn charge(&mut self, bytes: usize) -> Option<&'static str> {
        let limits = &self.options.limits;
        if self.nodes >= limits.nodes {
            return Some("nodes");
        }
        if self.bytes.saturating_add(bytes) > limits.bytes {
            return Some("bytes");
        }
        self.nodes += 1;
        self.bytes += bytes;
        None
    }

    fn object(&mut self, object: &Object, depth: usize) -> Result<Node, Error> {
        if self.options.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if depth > self.options.limits.depth.min(MAX_DEPTH) {
            return Ok(self.cut("depth"));
        }
        let bytes = match object {
            Object::Str(bytes) => bytes.len(),
            Object::Name(name) => name.as_bytes().len(),
            _ => 0,
        };
        if let Some(bound) = self.charge(bytes) {
            return Ok(self.cut(bound));
        }
        Ok(match object {
            Object::Null => Node::Null,
            Object::Bool(v) => Node::Bool(*v),
            Object::Int(v) => Node::Int(*v),
            Object::Real(v) => Node::Real(v.value()),
            Object::Str(v) => Node::String(v.clone()),
            Object::Name(v) => Node::Name(v.as_bytes().to_vec()),
            Object::Array(items) => {
                let mut out = Vec::with_capacity(items.len().min(64));
                for item in items {
                    out.push(self.object(item, depth + 1)?);
                }
                Node::Array(out)
            }
            Object::Dict(dict) => Node::Dict(self.entries(dict, depth)?),
            Object::Ref(id) => self.reference(*id, depth)?,
        })
    }

    /// The entries of a dictionary, keys in byte order.
    fn entries(&mut self, dict: &Dict, depth: usize) -> Result<Vec<(Vec<u8>, Node)>, Error> {
        let mut keys: Vec<_> = dict.iter().collect();
        keys.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        let mut out = Vec::with_capacity(keys.len().min(64));
        for (key, value) in keys {
            let node = self.object(value, depth + 1)?;
            out.push((key.as_bytes().to_vec(), node));
        }
        Ok(out)
    }

    /// A reference: followed at its first occurrence, `Seen` at every later one.
    fn reference(&mut self, id: ObjId, depth: usize) -> Result<Node, Error> {
        let pair = [id.num, u32::from(id.r#gen)];
        if !self.seen.insert(id) {
            return Ok(Node::Seen(pair));
        }
        let value = match self.doc.value(id) {
            Ok(Some(value)) => value,
            // A missing object is null (ISO 32000-2, 7.3.10).
            Ok(None) => return Ok(Node::Null),
            Err(error) => {
                self.warnings.push(warning(
                    error.kind.code(),
                    format!("/PieceInfo: object {} {}: {error}", id.num, id.r#gen),
                ));
                return Ok(Node::Cut);
            }
        };
        let node = match (value.stream(), value.object()) {
            (Some(stream), _) => {
                let dict = self.entries(&stream.dict, depth + 1)?;
                let data = self.decode(id, stream);
                let form = match (&data, stream.dict.get(b"Subtype")) {
                    (Some(_), Some(Object::Name(name))) if name.as_bytes() == b"Form" => {
                        self.form(id, &stream.dict)?
                    }
                    _ => None,
                };
                Node::Stream { dict, data, form }
            }
            (None, Some(object)) => self.object(object, depth + 1)?,
            (None, None) => Node::Cut,
        };
        Ok(Node::Object {
            id: pair,
            node: Box::new(node),
        })
    }

    /// The decoded data of a stream within `TreeLimits::stream`. The work of the decode is charged
    /// to `TreeLimits::data`, also where it gave less than it took or failed ([`decode_charge`]).
    fn decode(&mut self, id: ObjId, stream: &ifpdf_model::Stream) -> Option<Vec<u8>> {
        let limits = &self.options.limits;
        let left = limits.data.saturating_sub(self.data);
        let budget = limits.stream.min(left);
        let mut bytes = Vec::new();
        let mut work = Work::new(budget);
        let found = self.doc.decode(stream, budget, &mut work, |block| {
            bytes.extend_from_slice(block)
        });
        let whole = found.as_ref().ok().filter(|found| found.image.is_none());
        let external = whole.map_or(0, |found| found.external);
        let used = budget - work.left();
        let charge = decode_charge(used, bytes.len(), external, whole.is_some());
        self.data = self.data.saturating_add(charge);
        let text = match found {
            Ok(decoded) if decoded.image.is_none() && charge > left => {
                self.decoded.insert(id, false);
                self.bound("data");
                return None;
            }
            Ok(decoded) if decoded.image.is_none() && bytes.len() <= budget => {
                self.decoded.insert(id, true);
                return Some(bytes);
            }
            Ok(_) => String::from("an image filter: the data is not decoded"),
            Err(error) if error.kind == ErrorKind::Limit && left < limits.stream => {
                self.decoded.insert(id, false);
                self.bound("data");
                return None;
            }
            Err(error) if error.kind == ErrorKind::Limit => {
                format!("its data is over {} bytes decoded", limits.stream)
            }
            Err(error) => error.to_string(),
        };
        self.decoded.insert(id, false);
        self.warnings.push(warning(
            "geometry.stream",
            format!("/PieceInfo: stream {} {}: {text}", id.num, id.r#gen),
        ));
        None
    }

    /// The operators of a form whose data decoded within the bounds, parsed once.
    fn parse(&mut self, id: ObjId) -> Result<Option<Arc<[Op]>>, Error> {
        if let Some(ops) = self.parsed.get(&id) {
            return Ok(Some(Arc::clone(ops)));
        }
        let gated = match self.decoded.get(&id) {
            Some(done) => *done,
            None => match self.doc.value(id) {
                Ok(Some(value)) => match value.stream() {
                    Some(stream) => self.decode(id, stream).is_some(),
                    None => false,
                },
                _ => false,
            },
        };
        if !gated {
            return Ok(None);
        }
        let cancel = self.options.cancel.clone();
        let mut ops = Vec::new();
        // The parsed operators are held: each is charged to `TreeLimits::data` by its size and
        // that of the segments it adds to a path (a closing paint adds one).
        let mut left = self.options.limits.data.saturating_sub(self.data);
        let mut spent = false;
        let read = each_operator(self.doc, OpTarget::Stream(id), &mut |record| {
            if cancel.is_cancelled() {
                return false;
            }
            if let Some(found) = op(&record.name, &record.operands) {
                // With the segments a path operator adds to the path being built.
                let seg = std::mem::size_of::<Seg>();
                let size = std::mem::size_of::<Op>()
                    + match &found {
                        Op::Do(name) => name.len(),
                        Op::Rect(_) => 5 * seg,
                        Op::Move(_)
                        | Op::Line(_)
                        | Op::Cubic(..)
                        | Op::V(..)
                        | Op::Y(..)
                        | Op::Close
                        | Op::Paint(_) => seg,
                        _ => 0,
                    };
                if size > left {
                    spent = true;
                    return false;
                }
                left -= size;
                ops.push(found);
            }
            true
        });
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        self.data = self.options.limits.data.saturating_sub(left);
        if spent {
            self.bound("data");
        }
        if let Err(error) = read {
            self.warnings.push(warning(
                "geometry.stream",
                format!(
                    "/PieceInfo: form {} {}: {error}: its paths up to there",
                    id.num, id.r#gen
                ),
            ));
        }
        let ops: Arc<[Op]> = Arc::from(ops);
        self.parsed.insert(id, Arc::clone(&ops));
        Ok(Some(ops))
    }

    /// A new walk of a form, counted against `TreeLimits::forms`; `None`: not walked.
    fn frame(&mut self, id: ObjId, ctm: [f64; 6]) -> Result<Option<Frame>, Error> {
        if self.walks >= self.options.limits.forms {
            self.bound("forms");
            return Ok(None);
        }
        let Some(ops) = self.parse(id)? else {
            return Ok(None);
        };
        self.walks += 1;
        Ok(Some(Frame {
            id,
            ops,
            at: 0,
            ctm,
            saved: Vec::new(),
            over: 0,
            path: Vec::new(),
            current: [0.0, 0.0],
            start: [0.0, 0.0],
            clip: None,
        }))
    }

    /// A form's paths: its space through its `/Matrix`, nested forms included.
    fn form(&mut self, id: ObjId, dict: &Dict) -> Result<Option<FormPaths>, Error> {
        let own = matrix(dict.get(b"Matrix")).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let Some(first) = self.frame(id, own)? else {
            return Ok(None);
        };
        let mut paths = Vec::new();
        // The forms on the walk, for the cycle cut.
        let mut walking: BTreeMap<ObjId, usize> = BTreeMap::from([(id, 1)]);
        let mut stack = vec![first];
        while let Some(frame) = stack.last_mut() {
            let Some(op) = frame.ops.get(frame.at).cloned() else {
                if let Some(count) = walking.get_mut(&frame.id) {
                    *count -= 1;
                }
                stack.pop();
                continue;
            };
            frame.at += 1;
            if self.walked >= self.options.limits.operators {
                self.bound("operators");
                break;
            }
            self.walked += 1;
            if self.walked.is_multiple_of(4096) && self.options.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            match op {
                Op::Save if frame.saved.len() < Q_DEPTH => frame.saved.push(frame.ctm),
                Op::Save => frame.over += 1,
                Op::Restore if frame.over > 0 => frame.over -= 1,
                Op::Restore => {
                    if let Some(ctm) = frame.saved.pop() {
                        frame.ctm = ctm;
                    }
                }
                Op::Cm(m) => frame.ctm = store::mul(&m, &frame.ctm),
                Op::Move(p) => {
                    frame.path.push(Seg::Move(p));
                    frame.current = p;
                    frame.start = p;
                }
                Op::Line(p) => {
                    frame.path.push(Seg::Line(p));
                    frame.current = p;
                }
                Op::Cubic(a, b, c) => {
                    frame.path.push(Seg::Cubic(a, b, c));
                    frame.current = c;
                }
                Op::V(b, c) => {
                    frame.path.push(Seg::Cubic(frame.current, b, c));
                    frame.current = c;
                }
                Op::Y(a, c) => {
                    frame.path.push(Seg::Cubic(a, c, c));
                    frame.current = c;
                }
                Op::Close => {
                    frame.path.push(Seg::Close);
                    frame.current = frame.start;
                }
                Op::Rect([x, y, w, h]) => {
                    frame.path.extend([
                        Seg::Move([x, y]),
                        Seg::Line([x + w, y]),
                        Seg::Line([x + w, y + h]),
                        Seg::Line([x, y + h]),
                        Seg::Close,
                    ]);
                    frame.current = [x, y];
                    frame.start = [x, y];
                }
                Op::Clip(rule) => frame.clip = Some(rule),
                Op::Paint(operator) => {
                    let mut path = std::mem::take(&mut frame.path);
                    let clip = frame.clip.take();
                    if path.is_empty() {
                        continue;
                    }
                    if CLOSING.contains(&operator) {
                        path.push(Seg::Close);
                    }
                    let segs = store::transform(&path, &frame.ctm);
                    if !segs.iter().all(finite) {
                        // Finite operands whose products overflow.
                        if !self.unbounded {
                            self.unbounded = true;
                            self.warnings.push(warning(
                                "geometry.stream",
                                format!(
                                    "/PieceInfo: form {} {}: a path is not finite after the CTM: dropped",
                                    frame.id.num, frame.id.r#gen
                                ),
                            ));
                        }
                        continue;
                    }
                    let subs = match self.flat.path(&segs, None, &mut self.meter) {
                        Ok(subs) => subs,
                        Err(Error::Limit { .. }) => {
                            self.bound("points");
                            break;
                        }
                        Err(error) => return Err(error),
                    };
                    let subpaths: Vec<Ring> = subs
                        .into_iter()
                        .filter_map(|sub| {
                            let mut points = sub.points;
                            points.dedup();
                            if sub.closed && points.len() > 1 && points.first() == points.last() {
                                points.pop();
                            }
                            (points.len() >= 2).then_some(Ring {
                                points,
                                closed: sub.closed,
                            })
                        })
                        .collect();
                    if subpaths.is_empty() {
                        continue;
                    }
                    // The path and its rings are held: charged to `TreeLimits::points`.
                    match self.meter.add(1 + subpaths.len() as u64) {
                        Ok(()) => {}
                        Err(Error::Limit { .. }) => {
                            self.bound("points");
                            break;
                        }
                        Err(error) => return Err(error),
                    }
                    paths.push(FormPath {
                        op: PathOp { operator, clip },
                        subpaths,
                    });
                }
                Op::Do(name) => {
                    let (id, ctm) = (frame.id, frame.ctm);
                    if !self.xobjects.contains_key(&id) {
                        let found = self.xobjects(id);
                        self.xobjects.insert(id, found);
                    }
                    let xobjects = self.xobjects.get(&id).and_then(Option::as_ref);
                    let Some(Object::Ref(nested)) = xobjects
                        .and_then(Value::dict)
                        .and_then(|dict| dict.get(&name))
                    else {
                        continue;
                    };
                    let nested = *nested;
                    // A cycle is cut.
                    if walking.get(&nested).is_some_and(|count| *count > 0) {
                        continue;
                    }
                    let Some(own) = self.target(nested) else {
                        continue;
                    };
                    if let Some(next) = self.frame(nested, store::mul(&own, &ctm))? {
                        *walking.entry(nested).or_insert(0) += 1;
                        stack.push(next);
                    }
                }
            }
        }
        Ok(Some(FormPaths {
            matrix: own,
            bbox: rect(dict.get(b"BBox")),
            paths,
        }))
    }

    /// The `/Matrix` of the target `id` of a `Do`, read once; `None`: it is no form.
    fn target(&mut self, id: ObjId) -> Option<[f64; 6]> {
        if let Some(known) = self.targets.get(&id) {
            return *known;
        }
        let value = self.doc.value(id).ok().flatten();
        let own = value.as_ref().and_then(Value::stream).and_then(|stream| {
            let form = matches!(stream.dict.get(b"Subtype"),
                Some(Object::Name(n)) if n.as_bytes() == b"Form");
            form.then(|| {
                matrix(stream.dict.get(b"Matrix")).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
            })
        });
        self.targets.insert(id, own);
        own
    }

    /// A form's `/Resources /XObject` dictionary, each of the two through one reference.
    fn xobjects(&mut self, id: ObjId) -> Option<Value> {
        let form = self.doc.value(id).ok()??;
        let resources = form.key(b"Resources")?;
        let Some(Object::Ref(at)) = resources.object() else {
            return self.within(&form, &resources);
        };
        if let Some(known) = self.resources.get(at) {
            return known.clone();
        }
        let found = self.doc.value(*at).ok().flatten();
        let found = found.and_then(|resources| self.within(&resources, &resources));
        self.resources.insert(*at, found.clone());
        found
    }

    /// The `/XObject` dictionary of `resources`, which lies in the object `root`.
    fn within(&mut self, root: &Value, resources: &Value) -> Option<Value> {
        let found = resources.key(b"XObject")?;
        let Some(Object::Ref(at)) = found.object() else {
            return self.kept(root, found);
        };
        if let Some(known) = self.dictionaries.get(at) {
            return known.clone();
        }
        let whole = self.doc.value(*at).ok().flatten();
        let whole = whole.and_then(|whole| self.kept(&whole, whole.clone()));
        self.dictionaries.insert(*at, whole.clone());
        whole
    }

    /// The dictionary `value` to be kept, and with it the object `root` it lies in: one of more than
    /// [`HEAVY`] items or [`LONG`] bytes of names and strings is charged to `TreeLimits::data`, once.
    fn kept(&mut self, root: &Value, value: Value) -> Option<Value> {
        let dict = root.dict()?;
        value.dict()?;
        if self.weighed.contains(&root.holder()) {
            return Some(value);
        }
        let (items, bytes) = (root.items(), text(dict));
        if items > HEAVY || bytes > LONG {
            let size = items
                .saturating_mul(size_of::<(Name, Object)>())
                .saturating_add(bytes);
            if size > self.options.limits.data.saturating_sub(self.data) {
                self.bound("data");
                return None;
            }
            self.data += size;
        }
        self.weighed.insert(root.holder());
        Some(value)
    }
}

/// Item 2: the raw tree of `page`'s own `/PieceInfo` (ISO 32000-2, 14.5); see [`PieceInfo`].
pub(crate) fn piece_info(
    doc: &Document,
    page: &Page<'_>,
    options: &TreeOptions,
) -> Result<PieceInfo, Error> {
    walk(doc, page.dict(), options)
}

/// The tree of the `/PieceInfo` of the Form XObject `form`: its stream dictionary walked
/// as a page's. `/Subtype` is not checked.
pub(crate) fn form_piece_info(
    doc: &Document,
    form: [u32; 2],
    options: &TreeOptions,
) -> Result<PieceInfo, Error> {
    let [num, generation] = form;
    let Ok(r#gen) = u16::try_from(generation) else {
        return Err(Error::Options(format!(
            "the object {num} {generation}: the generation is above {}",
            u16::MAX
        )));
    };
    let value = doc.value(ObjId::new(num, r#gen))?;
    let Some(dict) = value
        .as_ref()
        .filter(|value| value.stream().is_some())
        .and_then(|value| value.dict())
    else {
        return Err(Error::Options(format!(
            "the object {num} {generation} is missing or is not a stream"
        )));
    };
    walk(doc, dict, options)
}

/// The raw tree of the `/PieceInfo` of `dict`, with the bounds, cancel and warnings of
/// [`piece_info`].
fn walk(doc: &Document, dict: &Dict, options: &TreeOptions) -> Result<PieceInfo, Error> {
    let t = options.tolerance;
    if !t.is_finite() || t <= 0.0 {
        return Err(Error::Options(format!(
            "the tolerance is {t}: a finite number of points above 0 is needed"
        )));
    }
    let Some(root) = dict.get(b"PieceInfo") else {
        return Ok(PieceInfo {
            tree: None,
            warnings: Vec::new(),
        });
    };
    let mut tree = Tree {
        doc,
        options,
        nodes: 0,
        bytes: 0,
        data: 0,
        seen: BTreeSet::new(),
        decoded: BTreeMap::new(),
        parsed: BTreeMap::new(),
        xobjects: BTreeMap::new(),
        resources: BTreeMap::new(),
        dictionaries: BTreeMap::new(),
        weighed: BTreeSet::new(),
        targets: BTreeMap::new(),
        walks: 0,
        walked: 0,
        flat: Flat::new(t),
        meter: Meter::new(
            options.limits.points,
            "flattened points of /PieceInfo",
            options.cancel.clone(),
        ),
        hit: BTreeSet::new(),
        unbounded: false,
        warnings: Vec::new(),
    };
    let node = tree.object(root, 0)?;
    if options.cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    if tree.flat.capped {
        tree.warnings.push(crate::ink::warning(format!(
            "a curve of a form needs more than 2^20 steps at {t} pt: flattened in 2^20, coarser than the tolerance"
        )));
    }
    Ok(PieceInfo {
        tree: Some(node),
        warnings: tree.warnings,
    })
}
