//! The pass and the collection (brief S1-55, R4): one interpreter run per page; the places of the
//! text operators, the glyph matrices M = Trm × CTM⁻¹, the executed streams, the P1 refusals.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ifpdf_content::edit::{OpRecord, OpTarget, each_operator};
use ifpdf_content::{
    Flow, Font, FontKind, GState, Lookup, Operator, Paint, PaintKind, Scope, Segment, Sink, Span,
    StreamRef,
};
use ifpdf_font::{Fonts, Format, Outline, Refusal};
use ifpdf_model::{Body, Category, Document, ObjId, Object};

use crate::{Error, Invisible, Place, Report, TextPaths, Unembedded, codes};

/// A path drawing operator: a fill (modes 0, 4), a stroke (1, 5; 2, 6 at det(M) = 0 or a glyph of
/// points alone), a fill and a stroke (2, 6; T4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Op {
    Fill,
    Stroke,
    FillStroke,
}

/// What a glyph draws at the place of the show.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Piece {
    /// The bytes as they are (the operands of `"` and `TD`).
    Bytes(Vec<u8>),
    /// A glyph shape: the shape index and M.
    Form(usize, [f64; 6]),
    /// A stroke shape: the shape index and the shift of M (R6, T3).
    Stroke(usize, [f64; 2]),
    /// A path in place: the outline, Outline::matrix × M, the operator; for a stroke also the
    /// outline points (T19).
    Path(Arc<Outline>, [f64; 6], Op),
    /// The clip at the place of `ET`: the outlines with Outline::matrix × M, then `W n`.
    Clip(Vec<(Arc<Outline>, [f64; 6])>),
}

/// A place replacement: the pieces and the largest CTM modulus of the place (T10).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Site {
    pub pieces: Vec<Piece>,
    pub ctm: f64,
}

/// A stroke shape (R6): the outline × Outline::matrix × L, the points, the operator.
#[derive(Clone, Debug)]
pub(crate) struct Stroke {
    pub outline: Arc<Outline>,
    /// L is the linear part of M of the first call.
    pub linear: [f64; 4],
    pub op: Op,
    /// The largest CTM modulus over the calls (T10).
    pub ctm: f64,
    /// The largest over the calls of w/2 · max(miter limit, √2): the `/BBox` margin.
    pub reach: f64,
}

/// A new shape: of a glyph (P1), of a stroke (P2) or of a Type 3 glyph (P3).
#[derive(Clone, Debug)]
pub(crate) enum Form {
    Glyph(Arc<Outline>),
    Stroke(Stroke),
    Type3(Type3Form),
}

/// The shape key: of a glyph `Outline::key`; of a stroke also L in 10 digits (the digit limit of
/// `cm`, T10) and the operator; of Type 3 the font and the `CharProcs` stream (brief P3, item 4).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FormKey {
    Glyph(ifpdf_font::OutlineKey),
    Stroke(ifpdf_font::OutlineKey, [i64; 4], Op),
    Type3(T3Key, ObjId),
}

/// A Type 3 font (brief P3, item 4): the dictionary number; for a direct dictionary the holder and
/// the name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum T3Key {
    Object(ObjId),
    Direct(ObjId, Vec<u8>),
}

/// A lexical pass over a `CharProcs` stream (brief P3, items 4–9): the `d1` box (normalized; `None`
/// is `d0`) and the stream ranges that are not written into the shape (the first operator, item 7).
#[derive(Clone, Debug)]
pub(crate) struct Lex {
    pub d1: Option<[f64; 4]>,
    pub cut: Vec<(u64, u64)>,
}

/// A Type 3 glyph shape (brief P3, items 4–6).
#[derive(Clone, Debug)]
pub(crate) struct Type3Form {
    pub font: T3Key,
    pub proc: ObjId,
    /// The `FontMatrix` of the font as is.
    pub matrix: Object,
    /// The `/Resources` of the font: a reference, a direct dictionary (one new object per font) or
    /// none.
    pub resources: Option<Object>,
    pub lex: Lex,
}

/// What was collected over the document.
#[derive(Default)]
pub(crate) struct Collected {
    /// A stream → a place → the replacement variants (by calls, without repeats).
    pub sites: BTreeMap<ObjId, BTreeMap<Span, Vec<Site>>>,
    /// The shapes by first occurrence.
    pub forms: Vec<Form>,
    pub form_index: BTreeMap<FormKey, usize>,
    /// The streams where `Do` is written → the shapes (for the resource dictionaries, R6).
    pub uses: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Streams executed by the pass.
    pub executed: BTreeSet<ObjId>,
    /// Streams of `/Contents` parts → pages (from 1).
    pub contents: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Executed streams → pages (from 1) on which the pass executed them.
    pub pages: BTreeMap<ObjId, BTreeSet<usize>>,
    pub memory: usize,
    pub segments: usize,
    /// `CharProcs` streams that drew in at least one call of modes 0, 1, 2, 4, 5, 6.
    pub t3_drew: BTreeSet<ObjId>,
    /// Drawing box of a `CharProcs` stream in glyph space over all calls of these modes (the `d0`
    /// box, item 6).
    pub t3_ext: BTreeMap<ObjId, [f64; 4]>,
    /// Lexical pass over (font, `CharProcs` stream).
    pub t3_lex: BTreeMap<(T3Key, ObjId), Lex>,
    /// Type 3 font dictionaries whose shows were translated: their `/Resources` follow R7.
    pub type3_fonts: BTreeSet<ObjId>,
}

pub(crate) struct Pass<'d, 'l, 'c> {
    pub doc: &'d Document,
    pub fonts: Fonts<'d, 'l>,
    pub plan: &'c TextPaths,
    pub limits: &'c crate::Limits,
    pub page: usize,
    pub out: &'c mut Collected,
    pub report: &'c mut Report,
    pub error: Option<Error>,
    /// Draws of an unfinished show: pieces are built at the event of its operator, by the true mode
    /// (brief P2, item 1).
    draws: Vec<Draw>,
    /// Glyphs in `draws`.
    drawn: usize,
    outlines: HashMap<(usize, u32), Option<Arc<Outline>>>,
    /// Whether the stream has its own `/Resources`; if not (form, cell, appearance without them), a
    /// path in place instead of `Do` (T3).
    own: BTreeMap<ObjId, bool>,
    /// Open text object: the condition R12, T17, clip.
    text: Option<TextObject>,
    xobject: Option<ObjId>,
    extgstate: Option<ObjId>,
    substituted: BTreeSet<usize>,
    pub objects: Vec<(ObjId, u64, u64)>,
    open: Option<(ObjId, u64)>,
    /// State of the calling streams (`enter` saves, `leave` restores): the draws of an unfinished
    /// show and the open text object belong to their own stream. The interpreter runs a
    /// tiling-pattern cell in the middle of a show, after a batch of glyphs (S1-49, part 3), and
    /// its operators must not take the draws of the show.
    callers: Vec<Caller>,
    /// Glyphs and clip outlines in `callers` are also within the collection memory limit (`hold`).
    held_below: usize,
    /// Name of the last found font (`Tf`): the key of a direct Type 3 dictionary.
    font_name: Vec<u8>,
    /// Entry into a Type 3 glyph after the draw of a show: the glyph CTM⁻¹ and the `CharProcs`
    /// stream.
    pending: Option<(Option<[f64; 6]>, Option<ObjId>)>,
    /// Open Type 3 glyph calls.
    glyph_calls: Vec<Call>,
}

/// Type 3 glyph call: CTM⁻¹ at entry, `CharProcs` stream, show mode.
struct Call {
    inverse: Option<[f64; 6]>,
    proc: Option<ObjId>,
    render: u8,
}

/// Stream state for the time of a nested region (`Sink::enter`).
struct Caller {
    draws: Vec<Draw>,
    drawn: usize,
    text: Option<TextObject>,
    open: Option<(ObjId, u64)>,
}

/// Draw of a show (the `paint` event) before the event of its operator: the draw mode and all the
/// state a piece needs.
struct Draw {
    mode: u8,
    font: Arc<Font>,
    glyphs: Vec<ifpdf_content::Glyph>,
    span: Option<Span>,
    visible: bool,
    ctm: [f64; 6],
    inverse: Option<[f64; 6]>,
    /// Pattern of the fill colour.
    fill_pattern: bool,
    /// Pattern of the stroke colour: `Some(tiling)`.
    stroke_pattern: Option<bool>,
    /// The stream has its own `/Resources`.
    own: bool,
    /// Transparency of fill and stroke is non-trivial (the render rule, R12).
    see_fill: bool,
    see_stroke: bool,
    tk: bool,
    width: f64,
    miter: f64,
    join: u8,
    /// Type 3 font key.
    t3: Option<T3Key>,
}

/// Clip glyph: outline, M and the glyph CTM.
struct ClipGlyph {
    outline: Arc<Outline>,
    m: [f64; 6],
    ctm: [f64; 6],
}

/// Text object: `TK` true at `BT` or at a drawing show (the latter only through an invalid
/// `Q` inside `BT`…`ET`: `TK` set by `gs` inside a text object is ignored, ISO 32000-2
/// §9.3.8, brief S1-73-P3 D3), non-trivial transparency of a drawing glyph, glyph drawing
/// boxes in device space: the R12 condition. Mode and "shown glyph": T17; clip outlines: p. 3.
struct TextObject {
    place: Place,
    tk: bool,
    transparent: bool,
    boxes: Vec<[f64; 4]>,
    mode: u8,
    shown: bool,
    clip: Vec<ClipGlyph>,
    clip_degenerate: u64,
}

/// Box comparisons in the search for an intersection are at most this many; beyond that, count as
/// an intersection (a refusal, not half).
const BOX_PAIRS: usize = 1 << 24;

/// Bytes of collection memory per replacement piece (an estimate, `Limits::memory`).
const PIECE: usize = 64;

/// Glyphs and clip outlines are in the estimate of collection memory per item.
const RECORD: usize = std::mem::size_of::<ifpdf_content::Glyph>();

/// Non-trivial fill and stroke transparency by the same rule by which the render opens a `TK` group
/// (`compose_text_show`): `ca` (`CA` for the stroke) ≠ 1, a soft mask, `BM` not
/// `Normal`/`Compatible` (R12).
fn see(st: &GState<'_>) -> (bool, bool) {
    let blend = match st.blend.as_ref() {
        Object::Name(n) => Some(n.as_bytes()),
        Object::Array(a) => a.first().and_then(Object::as_name),
        _ => None,
    };
    let common = st.soft_mask.is_some() || !matches!(blend, None | Some(b"Normal" | b"Compatible"));
    (
        common || st.alpha.fill.clamp(0.0, 1.0) != 1.0,
        common || st.alpha.stroke.clamp(0.0, 1.0) != 1.0,
    )
}

/// Pair check (brief P2, item 1): the true mode is 2 or 6 and the draws are in modes 0 and 1
/// (tiling-pattern fill): each draw of mode 1 repeats the previous draw of mode 0 (`same`: codes
/// and M in order) and is dropped. Otherwise only the draws in the true mode. A violation is the
/// text of a refusal.
fn pairs<T>(
    draws: Vec<T>,
    mode: u8,
    mode_of: impl Fn(&T) -> u8,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Vec<T>, String> {
    let mut out: Vec<T> = Vec::with_capacity(draws.len());
    let mut open = false;
    for d in draws {
        match mode_of(&d) {
            m if m == mode && !open => out.push(d),
            0 if matches!(mode, 2 | 6) && !open => {
                out.push(d);
                open = true;
            }
            1 if open => {
                if !out.last().is_some_and(|z| same(z, &d)) {
                    return Err(format!(
                        "mode {mode}: stroke painting does not repeat fill painting"
                    ));
                }
                open = false;
            }
            m => {
                return Err(format!(
                    "mode {mode}: painting in mode {m} is out of the 'fill, stroke' order"
                ));
            }
        }
    }
    if open {
        return Err(format!("mode {mode}: fill painting without stroke"));
    }
    Ok(out)
}

/// Whether two boxes of `boxes` intersect (sort by x0 and a sweep; at most [`BOX_PAIRS`]
/// comparisons, beyond that yes).
fn overlap(boxes: &mut [[f64; 4]]) -> bool {
    boxes.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut pairs = 0usize;
    for (i, a) in boxes.iter().enumerate() {
        for b in boxes.iter().skip(i + 1) {
            if b[0] > a[2] {
                break;
            }
            pairs += 1;
            if pairs > BOX_PAIRS || (b[1] <= a[3] && a[1] <= b[3]) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn mul(a: &[f64; 6], b: &[f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn font_kind(fonts: &mut Fonts<'_, '_>, font: &Arc<Font>) -> String {
    match (font.kind, fonts.program(font).map(|p| p.format)) {
        (FontKind::Type3, _) => "Type3".into(),
        (FontKind::Type0, Ok(Format::TrueType)) => "CIDTrueType".into(),
        (FontKind::Type0, _) => "CIDCFF".into(),
        (_, Ok(Format::TrueType)) => "TrueType".into(),
        (_, Ok(Format::Type1)) => "Type1".into(),
        _ => "CFF".into(),
    }
}

/// Bytes of a number operand as in the source.
pub(crate) fn lexeme(o: &Object) -> Option<Vec<u8>> {
    match o {
        Object::Int(i) => Some(i.to_string().into_bytes()),
        Object::Real(r) => Some(r.lexeme().to_vec()),
        _ => None,
    }
}

/// The same operand with the sign changed, the digits as bytes of the source.
fn negated(o: &Object) -> Option<Vec<u8>> {
    let l = lexeme(o)?;
    if l.iter().all(|b| matches!(b, b'0' | b'.' | b'-' | b'+')) {
        return Some(b"0".to_vec());
    }
    Some(match l.split_first() {
        Some((b'-', rest)) => rest.to_vec(),
        Some((b'+', rest)) => [b"-".as_slice(), rest].concat(),
        _ => [b"-".as_slice(), &l].concat(),
    })
}

/// Number of an operand.
fn number(o: &Object) -> Option<f64> {
    match o {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// Colour space `cs`/`CS`, `/CS` or `/ColorSpace` in `BI` is a resource name (brief P3, item 5;
/// §8.9.7, table 91): not `Device*`, `G`, `RGB`, `CMYK`, `Pattern`.
fn res_space(o: &Object) -> bool {
    o.as_name().is_some_and(|n| {
        !n.starts_with(b"Device") && !matches!(n, b"G" | b"RGB" | b"CMYK" | b"Pattern")
    })
}

/// Inverse matrix; a degenerate one is `None`.
fn invert(m: &[f64; 6]) -> Option<[f64; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    Some([
        m[3] / det,
        -m[1] / det,
        -m[2] / det,
        m[0] / det,
        (m[2] * m[5] - m[3] * m[4]) / det,
        (m[1] * m[4] - m[0] * m[5]) / det,
    ])
}

/// Box `b` after matrix `m`.
fn boxed(b: [f64; 4], m: &[f64; 6]) -> [f64; 4] {
    let pts = [[b[0], b[1]], [b[0], b[3]], [b[2], b[1]], [b[2], b[3]]]
        .map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
    let mut r = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for [x, y] in pts {
        r = [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)];
    }
    r
}

fn union(a: Option<[f64; 4]>, b: [f64; 4]) -> [f64; 4] {
    a.map_or(b, |a| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// Refusal of the place of a Type 3 show (brief P3, item 9, in order): R12, a pattern in the
/// colour, a stream without its own `/Resources`. Called by both `record` (before the lexical pass
/// of the glyph) and `build_type3`.
fn t3_refusal(knockout: bool, pattern: bool, own: bool) -> Option<&'static str> {
    if knockout {
        Some("text knockout (TK) with non-trivial transparency")
    } else if pattern {
        Some(
            "pattern in the fill or stroke colour: the colour is chosen by the glyph, the pattern in the form is not checked",
        )
    } else if !own {
        Some("showing stream has no /Resources of its own: the form cannot be named")
    } else {
        None
    }
}

/// Flag `true` in the dictionary of an inline image.
fn inline_flag(o: &OpRecord, key: &[u8]) -> bool {
    o.inline
        .as_ref()
        .and_then(|i| i.dict.as_ref())
        .and_then(|d| d.get(key))
        .is_some_and(|v| matches!(v, Object::Bool(true)))
}

impl<'d, 'l, 'c> Pass<'d, 'l, 'c> {
    pub fn new(
        doc: &'d Document,
        fonts: Fonts<'d, 'l>,
        plan: &'c TextPaths,
        limits: &'c crate::Limits,
        page: usize,
        out: &'c mut Collected,
        report: &'c mut Report,
    ) -> Self {
        Pass {
            doc,
            fonts,
            plan,
            limits,
            page,
            out,
            report,
            error: None,
            draws: Vec::new(),
            drawn: 0,
            outlines: HashMap::new(),
            own: BTreeMap::new(),
            text: None,
            xobject: None,
            extgstate: None,
            substituted: BTreeSet::new(),
            objects: Vec::new(),
            open: None,
            callers: Vec::new(),
            held_below: 0,
            font_name: Vec::new(),
            pending: None,
            glyph_calls: Vec::new(),
        }
    }

    fn place(&self, span: &Span, op: &[u8]) -> Place {
        Place {
            page: self.page,
            stream: Some(span.from.stream.id()),
            offset: Some(span.from.offset),
            operator: Some(String::from_utf8_lossy(op).into_owned()),
        }
    }

    fn fail(&mut self, e: Error) -> Flow {
        if self.error.is_none() {
            self.error = Some(e);
        }
        Flow::Stop
    }

    fn site(&mut self, span: Span, pieces: Vec<Piece>, ctm: f64) -> Result<(), Error> {
        let stream = span.from.stream.id();
        let site = Site { pieces, ctm };
        let variants = self
            .out
            .sites
            .entry(stream)
            .or_default()
            .entry(span)
            .or_default();
        if !variants.contains(&site) {
            // Weight of a piece: a clip holds one per glyph outline, the rest one each (decision 3
            // of the second stop of P2); the check is before the place is saved.
            let weight = site.pieces.iter().fold(1usize, |n, p| {
                n.saturating_add(match p {
                    Piece::Clip(v) => v.len().max(1),
                    _ => 1,
                })
            });
            self.out.memory = self.out.memory.saturating_add(PIECE.saturating_mul(weight));
            if self.out.memory > self.limits.memory {
                return Err(Error::limit("memory", self.limits.memory as u64));
            }
            variants.push(site);
        }
        Ok(())
    }

    /// Whether the stream of a show has its own `/Resources` (the `/Contents` parts take the
    /// resources of the page).
    fn own_resources(&mut self, stream: Option<StreamRef>) -> bool {
        let Some(stream) = stream else {
            return true;
        };
        if matches!(stream, StreamRef::Contents { .. }) {
            return true;
        }
        let doc = self.doc;
        *self
            .own
            .entry(stream.id())
            .or_insert_with(|| match doc.get(stream.id()) {
                Ok(Some(p)) => match &p.body {
                    Body::Stream(s) => s.dict.contains_key(b"Resources"),
                    Body::Object(_) => true,
                },
                _ => true,
            })
    }

    /// The draws of a show accumulate until its operator, the clip outlines until `ET`: their
    /// memory is in the collection limit already on the way, otherwise a show of 2^28 glyphs or
    /// 10^6 short shows of mode 7 would eat the memory before the first check.
    fn hold(&self) -> Result<(), Error> {
        let clip = self.text.as_ref().map_or(0, |t| t.clip.len());
        let held = RECORD.saturating_mul(self.drawn + clip + self.held_below + 1);
        if self.out.memory.saturating_add(held) > self.limits.memory {
            return Err(Error::limit("memory", self.limits.memory as u64));
        }
        Ok(())
    }

    fn outline(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<Arc<Outline>>, Error> {
        let key = (Arc::as_ptr(font) as *const () as usize, code);
        if let Some(o) = self.outlines.get(&key) {
            return Ok(o.clone());
        }
        let o = match self.fonts.outline(font, code) {
            Ok(o) => o.map(Arc::new),
            Err(Refusal::Limit { what, limit }) => return Err(Error::limit(what, limit)),
            Err(r) => {
                let text = r.to_string();
                return Err(Error::new(codes::FONT, text));
            }
        };
        // Outline points (`Outline::points`) are in the same limit: an outline in the cache holds
        // them even if the show does not write them.
        if let Some(o) = &o {
            self.out.segments += o.segments.len() + o.points.len();
            if self.out.segments > self.limits.segments {
                return Err(Error::limit("segments", self.limits.segments as u64));
            }
        }
        self.outlines.insert(key, o.clone());
        Ok(o)
    }

    /// Count of the glyphs of a show by font kind and mode, hidden ones separately.
    fn tally(&mut self, font: &Arc<Font>, mode: u8, n: u64, visible: bool) {
        let kind = font_kind(&mut self.fonts, font);
        *self.report.glyphs.entry((kind, mode)).or_default() += n;
        if !visible {
            self.report.hidden_glyphs += n;
        }
    }

    /// Name of the direct dictionary of font `font` in `/Font` of its holder, by equality of the
    /// dictionary (diff review P3, 3): the last `Tf` is not restored by `Q`. Equal dictionaries
    /// give equal `/Resources`, merging their keys is harmless. `None` means not found.
    fn direct_name(&self, font: &Font) -> Option<Vec<u8>> {
        let doc = self.doc;
        let want = font.value.dict()?;
        let holder = crate::write::get_dict(doc, &Object::Ref(font.value.holder()))?;
        let fonts_of =
            |d: &ifpdf_model::Dict| d.get(b"Font").and_then(|f| crate::write::get_dict(doc, f));
        let res = holder
            .get(b"Resources")
            .and_then(|r| crate::write::get_dict(doc, r));
        [
            res.as_ref().and_then(fonts_of),
            fonts_of(&holder),
            Some(holder.clone()),
        ]
        .iter()
        .flatten()
        .find_map(|m| {
            m.iter().find_map(|(k, v)| {
                matches!(v, Object::Dict(d) if d == want).then(|| k.as_bytes().to_vec())
            })
        })
    }

    /// Lexical pass over the `CharProcs` stream `proc` of font `font` (brief P3, items 4–9): the
    /// first operator, names without `/Resources`, `sh` without `/BBox` in `d0`, what is cut out
    /// and the refusals of `d1`, text, `BI` with a resource name. Records one by one
    /// (`each_operator`): memory does not grow with the number of operators, and `PIECE` per pass
    /// and per each cut piece goes into `Limits::memory` on the way (diff review P3, 1). `d0` or
    /// `d1` not first is a refusal (table 110; diff review P3, 6); `Tf` is a refusal of item 8,
    /// like `BT` (diff review P3, 4).
    fn lex(&mut self, font: &Font, proc: ObjId) -> Result<Lex, Error> {
        let doc = self.doc;
        let page = self.page;
        let limit = self.limits.memory;
        let res_obj = font.value.dict().and_then(|d| d.get(b"Resources"));
        let res = res_obj.and_then(|r| crate::write::get_dict(doc, r));
        let lookup = |cat: &[u8], o: &OpRecord| {
            let name = o.operands.first().and_then(Object::as_name)?;
            res.as_ref()
                .and_then(|r| r.get(cat))
                .and_then(|c| crate::write::get_dict(doc, c))
                .and_then(|c| c.get(name).and_then(|x| crate::write::get_dict(doc, x)))
        };
        let at = |o: Option<&OpRecord>, why: &str| {
            Error::at(
                codes::NOT_READY,
                format!("Type 3 glyph: {why}"),
                Place {
                    page,
                    stream: Some(proc),
                    offset: Some(o.map_or(0, |o| o.span.from.offset)),
                    operator: o.map(|o| String::from_utf8_lossy(&o.name).into_owned()),
                },
            )
        };
        // `None` means the first operator has not come yet; `Some(None)` is `d0`.
        let mut d1: Option<Option<[f64; 4]>> = None;
        let mut cut: Vec<(u64, u64)> = Vec::new();
        let mut memory = self.out.memory.saturating_add(PIECE);
        let mut piece = |cut: &mut Vec<(u64, u64)>, span: (u64, u64)| {
            cut.push(span);
            memory = memory.saturating_add(PIECE);
            if memory > limit {
                return Err(Error::limit("memory", limit as u64));
            }
            Ok(())
        };
        let mut step = |o: &OpRecord| -> Result<(), Error> {
            let n = o.name.as_slice();
            let span = (o.span.from.offset, o.span.to.offset);
            let Some(frame) = d1 else {
                d1 = Some(match n {
                    b"d0" => None,
                    b"d1" => {
                        let v: Vec<f64> = o.operands.iter().filter_map(number).collect();
                        let &[_, _, x0, y0, x1, y1] = v.as_slice() else {
                            return Err(at(Some(o), "d1 operands"));
                        };
                        Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
                    }
                    _ => {
                        return Err(at(
                            Some(o),
                            "first operator is not d0 and not d1 (Table 110: 'as its first operator')",
                        ));
                    }
                });
                return piece(&mut cut, span);
            };
            if matches!(n, b"d0" | b"d1") {
                return Err(at(
                    Some(o),
                    "d0 or d1 is not the first operator (Table 110: only the first)",
                ));
            }
            let bi_space = n == b"BI"
                && o.inline
                    .as_ref()
                    .and_then(|i| i.dict.as_ref())
                    .and_then(|d| d.get(b"CS").or_else(|| d.get(b"ColorSpace")))
                    .is_some_and(res_space);
            let calls = match n {
                b"Do" | b"gs" | b"sh" | b"Tf" => o.operands.iter().any(|x| x.as_name().is_some()),
                b"scn" | b"SCN" => o.operands.last().is_some_and(|x| x.as_name().is_some()),
                b"BDC" | b"DP" => o.operands.get(1).is_some_and(|x| x.as_name().is_some()),
                b"cs" | b"CS" => o.operands.first().is_some_and(res_space),
                _ => bi_space,
            };
            if matches!(n, b"BT" | b"Tf") {
                return Err(at(
                    Some(o),
                    &format!(
                        "text inside a glyph ({}): it inherits the showing state, and the form is one",
                        String::from_utf8_lossy(n)
                    ),
                ));
            }
            if bi_space {
                return Err(at(Some(o), "BI with a colour space resource name"));
            }
            if calls && res_obj.is_none() {
                return Err(at(
                    Some(o),
                    "font has no /Resources, and the glyph calls a resource name (Table 110)",
                ));
            }
            if frame.is_some() {
                match n {
                    b"gs" | b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*" => {
                        return Err(at(Some(o), "d1: operator gs or a stroke (§8.6.8)"));
                    }
                    b"CS" | b"cs" | b"SC" | b"SCN" | b"sc" | b"scn" | b"G" | b"g" | b"RG"
                    | b"rg" | b"K" | b"k" | b"ri" | b"sh" => {
                        piece(&mut cut, span)?;
                    }
                    b"BI" if !inline_flag(o, b"IM") && !inline_flag(o, b"ImageMask") => {
                        piece(&mut cut, span)?;
                    }
                    b"Do" => match lookup(b"XObject", o) {
                        Some(x) if x.get(b"Subtype").and_then(Object::as_name) == Some(b"Form") => {
                            return Err(at(Some(o), "d1: Do of a form"));
                        }
                        Some(x) if matches!(x.get(b"ImageMask"), Some(Object::Bool(true))) => {}
                        _ => {
                            piece(&mut cut, span)?;
                        }
                    },
                    _ => {}
                }
            } else if n == b"sh" && lookup(b"Shading", o).is_none_or(|d| !d.contains_key(b"BBox")) {
                return Err(at(
                    Some(o),
                    "d0: sh without the shading /BBox: the form bounding box cannot be found",
                ));
            }
            Ok(())
        };
        let mut failed: Option<Error> = None;
        let pass = each_operator(doc, OpTarget::Stream(proc), &mut |o| match step(&o) {
            Ok(()) => true,
            Err(e) => {
                failed = Some(e);
                false
            }
        });
        if let Some(e) = failed {
            return Err(e);
        }
        pass.map_err(|e| Error::model(&e))?;
        let Some(d1) = d1 else {
            return Err(at(
                None,
                "first operator is not d0 and not d1 (Table 110: 'as its first operator')",
            ));
        };
        self.out.memory = memory;
        Ok(Lex { d1, cut })
    }

    /// Drawing inside a Type 3 glyph (brief P3, item 6): the 'draws' flag and the box in glyph
    /// space: a path by its anchor points with the stroke margin w/2·max(miter limit, √2), an image
    /// is the unit square, `sh` is the `/BBox` of the shading.
    fn glyph_paint(&mut self, paint: &Paint<'_>) {
        let Some(call) = self.glyph_calls.last() else {
            return;
        };
        if matches!(call.render, 3 | 7) {
            return;
        }
        let st = paint.state;
        let user = match &paint.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => {
                if fill.is_none() && !*stroke {
                    return;
                }
                let mut b: Option<[f64; 4]> = None;
                for seg in &path.segments {
                    let pts: &[(f64, f64)] = &match *seg {
                        Segment::Move(x, y) | Segment::Line(x, y) => [(x, y); 3],
                        Segment::Curve(a, b, c, d, e, f) => [(a, b), (c, d), (e, f)],
                        Segment::Rect(x, y, w, h) => [(x, y), (x + w, y + h), (x, y)],
                        Segment::Close => continue,
                    };
                    for &(x, y) in pts {
                        b = Some(union(b, [x, y, x, y]));
                    }
                }
                let pad = if *stroke {
                    st.line.width / 2.0 * st.line.miter.max(std::f64::consts::SQRT_2)
                } else {
                    0.0
                };
                b.map(|b| [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad])
            }
            PaintKind::Image(_) => Some([0.0, 0.0, 1.0, 1.0]),
            PaintKind::Shading { shading, .. } => {
                shading.dict().and_then(|d| match d.get(b"BBox") {
                    Some(Object::Array(a)) => {
                        let v: Vec<f64> = a.iter().filter_map(number).collect();
                        match *v.as_slice() {
                            [x0, y0, x1, y1] => {
                                Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                })
            }
            PaintKind::Text { .. } => None,
        };
        let Some(proc) = call.proc else {
            return;
        };
        self.out.t3_drew.insert(proc);
        if let (Some(u), Some(inv)) = (user, call.inverse) {
            let e = boxed(u, &mul(&st.ctm.exact, &inv));
            if e.iter().all(|v| v.is_finite()) {
                let old = self.out.t3_ext.get(&proc).copied();
                self.out.t3_ext.insert(proc, union(old, e));
            }
        }
    }

    /// Draw of a show (the `paint` event): a record before the operator event.
    fn record(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[ifpdf_content::Glyph],
    ) -> Result<(), Error> {
        let st = paint.state;
        let span = paint.spans.first().copied();
        let (see_fill, see_stroke) = see(st);
        let own = self.own_resources(span.map(|s| s.from.stream));
        self.drawn += glyphs.len();
        self.hold()?;
        // Type 3: refusals of the place of a show (brief P3, item 9, in order, before the glyph),
        // the lexical pass of the glyphs of a show in the drawing modes (before entering the glyph)
        // and the entry into the glyph.
        let t3 = match (font.kind, font.type3.as_ref()) {
            (FontKind::Type3, Some(t)) => {
                let key = match font.value.id() {
                    Some(id) => T3Key::Object(id),
                    None => T3Key::Direct(
                        font.value.holder(),
                        self.direct_name(font)
                            .unwrap_or_else(|| self.font_name.clone()),
                    ),
                };
                if paint.visible {
                    if !matches!(st.text.render, 3 | 7)
                        && let Some(why) = t3_refusal(
                            st.text_knockout && (see_fill || see_stroke),
                            st.fill.pattern.is_some() || st.stroke.pattern.is_some(),
                            own,
                        )
                    {
                        return Err(Error::at(
                            codes::NOT_READY,
                            format!("Type 3: {why}"),
                            Place {
                                page: self.page,
                                stream: span.map(|s| s.from.stream.id()),
                                offset: span.map(|s| s.from.offset),
                                operator: None,
                            },
                        ));
                    }
                    for g in glyphs.iter().filter(|_| !matches!(st.text.render, 3 | 7)) {
                        let Some(proc) = t.procs.get(&g.code).and_then(|v| v.id()) else {
                            continue;
                        };
                        if t.broken.contains(&g.code)
                            || self.out.t3_lex.contains_key(&(key.clone(), proc))
                        {
                            continue;
                        }
                        let lex = self.lex(font, proc)?;
                        self.out.t3_lex.insert((key.clone(), proc), lex);
                    }
                    self.pending = glyphs.last().map(|g| {
                        let inverse = g.matrix.and_then(|trm| invert(&mul(&t.matrix, &trm.exact)));
                        (inverse, t.procs.get(&g.code).and_then(|v| v.id()))
                    });
                }
                Some(key)
            }
            _ => None,
        };
        self.draws.push(Draw {
            mode: st.text.render,
            font: font.clone(),
            glyphs: glyphs.to_vec(),
            span,
            visible: paint.visible,
            ctm: st.ctm.exact,
            inverse: st.ctm.inverse(),
            fill_pattern: st.fill.pattern.is_some(),
            stroke_pattern: st.stroke.pattern.as_ref().map(|p| p.tiling),
            own,
            see_fill,
            see_stroke,
            tk: st.text_knockout,
            width: st.line.width,
            miter: st.line.miter.max(1.0),
            join: st.line.join,
            t3,
        });
        Ok(())
    }

    /// Form by key: found or new (`make`), within the `Limits::forms` limit.
    fn form(&mut self, key: FormKey, make: impl FnOnce() -> Form) -> Result<usize, Error> {
        if let Some(&i) = self.out.form_index.get(&key) {
            return Ok(i);
        }
        let i = self.out.forms.len();
        if i >= self.limits.forms {
            return Err(Error::limit("forms", self.limits.forms as u64));
        }
        self.out.form_index.insert(key, i);
        self.out.forms.push(make());
        Ok(i)
    }

    /// Pieces of draw `d` in the true mode `mode` (brief P2, items 1–4); the largest CTM modulus is
    /// in `ctm_max`.
    fn build(
        &mut self,
        d: Draw,
        mode: u8,
        pieces: &mut Vec<Piece>,
        ctm_max: &mut f64,
    ) -> Result<(), Error> {
        let span = d.span;
        let page = self.page;
        let place = move || Place {
            page,
            stream: span.map(|s| s.from.stream.id()),
            offset: span.map(|s| s.from.offset),
            operator: None,
        };
        let font = &d.font;
        let n = d.glyphs.len() as u64;
        // The shown glyph is as for the interpreter: visible, not Type 3 (T17).
        if let Some(t) = self.text.as_mut() {
            t.shown |= n > 0 && d.visible && font.kind != FontKind::Type3;
        }
        if font.kind == FontKind::Type3 {
            return self.build_type3(d, mode, pieces, ctm_max);
        }
        if mode == 3 && self.plan.invisible.is_none() {
            return Err(Error::at(
                codes::INVISIBLE,
                "invisible text (mode 3), the invisible field is not set",
                place(),
            ));
        }
        // Invisible text is removed before the embedding check: its outlines are not needed, there
        // is no `unembedded` refusal and no substitution warning for it.
        if mode == 3 {
            debug_assert_eq!(self.plan.invisible, Some(Invisible::Drop));
            self.tally(font, mode, n, d.visible);
            self.report.dropped += n;
            return Ok(());
        }
        let fkey = Arc::as_ptr(font) as *const () as usize;
        if !font.embedded {
            match self.plan.unembedded {
                None => {
                    return Err(Error::at(
                        codes::UNEMBEDDED,
                        "non-embedded font, the unembedded field is not set",
                        place(),
                    ));
                }
                Some(Unembedded::Substitute) => {
                    if self.substituted.insert(fkey) {
                        let name = self.fonts.base_font(font).unwrap_or_default();
                        self.report.warnings.push(ifpdf_model::Warning {
                            code: codes::SUBSTITUTED,
                            text: format!("non-embedded /{name}: substitution outlines"),
                            object: font.value.id(),
                            offset: None,
                        });
                    }
                }
            }
        }
        self.tally(font, mode, n, d.visible);
        let fill = matches!(mode, 0 | 2 | 4 | 6);
        let stroke = matches!(mode, 1 | 2 | 5 | 6);
        let clip = mode >= 4;
        // For text the interpreter executes only the fill cell (brief P2, item 4).
        if stroke && d.stroke_pattern == Some(true) {
            return Err(Error::at(
                codes::NOT_READY,
                format!("mode {mode}: stroke colour is a tiling pattern"),
                place(),
            ));
        }
        let Some(inv) = d.inverse else {
            self.report.degenerate += n;
            return Ok(());
        };
        let ctm = d.ctm;
        *ctm_max = ctm[..4].iter().fold(*ctm_max, |m, v| m.max(v.abs()));
        let see = (fill && d.see_fill) || (stroke && d.see_stroke);
        if mode != 7
            && let Some(t) = self.text.as_mut()
        {
            t.tk |= d.tk;
        }
        // The box of a stroking glyph is wider by r = w/2, at `j` 0 by w/2 × the miter limit
        // (§8.4.3.5), in device space by r·√(a² + c²) along x, by r·√(b² + d²) along y (R12).
        let r = if stroke {
            d.width / 2.0 * if d.join == 0 { d.miter } else { 1.0 }
        } else {
            0.0
        };
        let grow = [
            r * (ctm[0] * ctm[0] + ctm[2] * ctm[2]).sqrt(),
            r * (ctm[1] * ctm[1] + ctm[3] * ctm[3]).sqrt(),
        ];
        // Margin of the `/BBox` of a stroke form: w/2 · max(miter limit, √2) (R6).
        let reach = d.width / 2.0 * d.miter.max(std::f64::consts::SQRT_2);
        let fill_in_place = d.fill_pattern || !d.own;
        let stroke_in_place = d.stroke_pattern.is_some() || !d.own;
        let stream = span.map(|s| s.from.stream.id());
        for g in &d.glyphs {
            let Some(trm) = g.matrix else {
                return Err(Error::at(
                    codes::POSITION,
                    "glyph position is unknown",
                    place(),
                ));
            };
            let m = mul(&trm.exact, &inv);
            // A degenerate glyph matrix with an invertible CTM (a degenerate `Tm`; a show at `0 Tf`
            // and `0 Tz` is skipped by the interpreter with a repair): fill and clip are dropped, a
            // `cm` with a degenerate matrix is not written; stroke is a path in place: the squeezed
            // outline has length, `S` draws it (brief P2, item 2).
            let degenerate = m[0] * m[3] - m[1] * m[2] == 0.0;
            if degenerate && !stroke && !clip {
                self.report.degenerate += 1;
                continue;
            }
            let Some(outline) = self.outline(font, g.code)? else {
                continue;
            };
            let segments = !outline.segments.is_empty();
            let points = !outline.points.is_empty();
            // Fill and stroke of a glyph are one group with knockout (§11.7.4.4): a separate `S` of
            // the points would lie as a second object.
            if !degenerate && matches!(mode, 2 | 6) && points && (d.see_fill || d.see_stroke) {
                return Err(Error::at(
                    codes::NOT_READY,
                    format!("mode {mode}: glyph points under transparency"),
                    place(),
                ));
            }
            // A degenerate stroke is drawn: it is in R12 on a par with the rest; the fill of a
            // degenerate glyph is dropped, its colourant does not lay down.
            let draws = if degenerate {
                stroke && (segments || points)
            } else {
                (fill && segments) || (stroke && (segments || points))
            };
            if draws && let Some(t) = self.text.as_mut() {
                t.transparent |= if degenerate { d.see_stroke } else { see };
                if t.tk || d.tk {
                    let dm = mul(&outline.matrix, &trm.exact);
                    let b = outline.bbox;
                    let corners =
                        [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]].map(|p| {
                            [
                                dm[0] * p[0] + dm[2] * p[1] + dm[4],
                                dm[1] * p[0] + dm[3] * p[1] + dm[5],
                            ]
                        });
                    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                    for [x, y] in corners {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                    }
                    t.boxes
                        .push([x0 - grow[0], y0 - grow[1], x1 + grow[0], y1 + grow[1]]);
                    self.out.memory += 32;
                    if self.out.memory > self.limits.memory {
                        return Err(Error::limit("memory", self.limits.memory as u64));
                    }
                }
            }
            if degenerate {
                // For a clip the glyph would give only outlines (§9.3.6, 'if any'): a glyph without
                // them is not counted among the degenerate clip glyphs, in any mode 4–7.
                if clip && segments {
                    self.report.degenerate += 1;
                    if let Some(t) = self.text.as_mut() {
                        t.clip_degenerate += 1;
                    }
                }
                if draws {
                    self.report.in_place += 1;
                    let om = mul(&outline.matrix, &m);
                    pieces.push(Piece::Path(outline, om, Op::Stroke));
                }
                continue;
            }
            if clip
                && segments
                && let Some(t) = self.text.as_mut()
            {
                t.clip.push(ClipGlyph {
                    outline: outline.clone(),
                    m,
                    ctm,
                });
                self.hold()?;
            }
            let op = match mode {
                0 | 4 if segments => Op::Fill,
                1 | 5 if segments || points => Op::Stroke,
                2 | 6 if segments => Op::FillStroke,
                2 | 6 if points => Op::Stroke,
                _ => continue,
            };
            let in_place = match op {
                Op::Fill => fill_in_place,
                Op::Stroke => stroke_in_place,
                Op::FillStroke => fill_in_place || stroke_in_place,
            };
            if in_place {
                self.report.in_place += 1;
                let om = mul(&outline.matrix, &m);
                pieces.push(Piece::Path(outline, om, op));
                continue;
            }
            let index = if op == Op::Fill {
                let o = outline.clone();
                self.form(FormKey::Glyph(outline.key.clone()), move || Form::Glyph(o))?
            } else {
                let linear = [m[0], m[1], m[2], m[3]];
                let key = FormKey::Stroke(
                    outline.key.clone(),
                    linear.map(|v| (v * 1e10).round() as i64),
                    op,
                );
                let o = outline.clone();
                let i = self.form(key, move || {
                    Form::Stroke(Stroke {
                        outline: o,
                        linear,
                        op,
                        ctm: 0.0,
                        reach: 0.0,
                    })
                })?;
                if let Some(Form::Stroke(s)) = self.out.forms.get_mut(i) {
                    s.ctm = ctm[..4].iter().fold(s.ctm, |a, v| a.max(v.abs()));
                    s.reach = s.reach.max(reach);
                }
                i
            };
            if let Some(stream) = stream {
                self.out.uses.entry(stream).or_default().insert(index);
            }
            pieces.push(if op == Op::Fill {
                Piece::Form(index, m)
            } else {
                Piece::Stroke(index, [m[4], m[5]])
            });
        }
        Ok(())
    }

    /// Pieces of a Type 3 show in the true mode `mode` (brief P3, items 3, 9): for a glyph that
    /// draws, `q M cm /Name Do Q`; mode 3 is dropped; mode 7 gives nothing, and nothing goes into
    /// the clip (§9.3.6).
    fn build_type3(
        &mut self,
        d: Draw,
        mode: u8,
        pieces: &mut Vec<Piece>,
        ctm_max: &mut f64,
    ) -> Result<(), Error> {
        let span = d.span;
        let page = self.page;
        let place = move || Place {
            page,
            stream: span.map(|s| s.from.stream.id()),
            offset: span.map(|s| s.from.offset),
            operator: None,
        };
        let refuse = |why: &str| Error::at(codes::NOT_READY, format!("Type 3: {why}"), place());
        let font = &d.font;
        let n = d.glyphs.len() as u64;
        if !d.visible {
            return Err(refuse(
                "showing is hidden (visible = false): the interpreter does not enter the glyph",
            ));
        }
        if mode == 3 {
            if self.plan.invisible.is_none() {
                return Err(Error::at(
                    codes::INVISIBLE,
                    "invisible text (mode 3), the invisible field is not set",
                    place(),
                ));
            }
            self.tally(font, mode, n, d.visible);
            self.report.dropped += n;
            return Ok(());
        }
        self.tally(font, mode, n, d.visible);
        if mode == 7 {
            return Ok(());
        }
        if let Some(why) = t3_refusal(
            d.tk && (d.see_fill || d.see_stroke),
            d.fill_pattern || d.stroke_pattern.is_some(),
            d.own,
        ) {
            return Err(refuse(why));
        }
        let (Some(t), Some(key)) = (font.type3.as_ref(), d.t3.clone()) else {
            return Ok(());
        };
        let Some(inv) = d.inverse else {
            self.report.degenerate += n;
            return Ok(());
        };
        let ctm = d.ctm;
        *ctm_max = ctm[..4].iter().fold(*ctm_max, |m, v| m.max(v.abs()));
        if let Some(tx) = self.text.as_mut() {
            tx.transparent |= d.see_fill || d.see_stroke;
            tx.tk |= d.tk;
        }
        if let Some(id) = font.value.id() {
            self.out.type3_fonts.insert(id);
        }
        let dict = font.value.dict();
        let matrix = match dict.and_then(|d| d.get(b"FontMatrix")) {
            Some(Object::Ref(r)) => ifpdf_content::edit::resolve(self.doc, &Object::Ref(*r))
                .map_err(|e| Error::model(&e))?,
            o => o.cloned(),
        };
        let resources = dict.and_then(|d| d.get(b"Resources")).cloned();
        let stream = span.map(|s| s.from.stream.id());
        for g in &d.glyphs {
            let Some(trm) = g.matrix else {
                return Err(Error::at(
                    codes::POSITION,
                    "glyph position is unknown",
                    place(),
                ));
            };
            let Some(proc) = t.procs.get(&g.code).and_then(|v| v.id()) else {
                continue;
            };
            if t.broken.contains(&g.code) || !self.out.t3_drew.contains(&proc) {
                continue;
            }
            let m = mul(&trm.exact, &inv);
            if m[0] * m[3] - m[1] * m[2] == 0.0 {
                self.report.degenerate += 1;
                continue;
            }
            let Some(lex) = self.out.t3_lex.get(&(key.clone(), proc)).cloned() else {
                continue;
            };
            let Some(matrix) = matrix.clone() else {
                return Err(refuse("no /FontMatrix"));
            };
            let (font_key, res) = (key.clone(), resources.clone());
            let index = self.form(FormKey::Type3(key.clone(), proc), move || {
                Form::Type3(Type3Form {
                    font: font_key,
                    proc,
                    matrix,
                    resources: res,
                    lex,
                })
            })?;
            if let Some(stream) = stream {
                self.out.uses.entry(stream).or_default().insert(index);
            }
            pieces.push(Piece::Form(index, m));
        }
        Ok(())
    }

    /// T17: a change of `Tr` 4–7 → 0–3 inside `BT` without a shown glyph is, for the interpreter
    /// without a repair (implicit `ET`, `BT`), a refusal; with a shown glyph it is a repair,
    /// `text_repair`.
    fn operator_text(&mut self, op: &Operator<'_>) -> Result<(), Error> {
        if op.name == b"Tr"
            && let Some(t) = &self.text
            && t.mode >= 4
            && op.state.text.render < 4
            && !t.shown
        {
            return Err(Error::at(
                codes::NOT_READY,
                format!(
                    "Tr {} → {} inside a text object without a shown glyph",
                    t.mode, op.state.text.render
                ),
                self.place(&op.span, op.name),
            ));
        }
        Ok(())
    }

    /// Clip in the place of `ET` (brief P2, item 3): the outlines of the glyphs of modes 4–7 as one
    /// path, `W n`. No outlines or a degenerate CTM(ET) gives nothing; all clip glyphs degenerate
    /// is a refusal (T18); CTM(ET) ≠ the glyph CTM is a refusal.
    fn clip(&mut self, op: &Operator<'_>, t: TextObject) -> Result<(Vec<Piece>, f64), Error> {
        if t.clip.is_empty() {
            if t.clip_degenerate > 0 {
                return Err(Error::at(
                    codes::NOT_READY,
                    "all clipping glyphs have a degenerate matrix",
                    self.place(&op.span, op.name),
                ));
            }
            return Ok((Vec::new(), 0.0));
        }
        if op.state.ctm.inverse().is_none() {
            return Ok((Vec::new(), 0.0));
        }
        let ctm = op.state.ctm.exact;
        if t.clip.iter().any(|c| c.ctm != ctm) {
            return Err(Error::at(
                codes::NOT_READY,
                "CTM at ET is not equal to the CTM of the clipping glyph (Q inside BT)",
                self.place(&op.span, op.name),
            ));
        }
        self.report.clips += 1;
        let m = ctm[..4].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let paths = t
            .clip
            .into_iter()
            .map(|c| {
                let om = mul(&c.outline.matrix, &c.m);
                (c.outline, om)
            })
            .collect();
        Ok((vec![Piece::Clip(paths)], m))
    }

    fn operator_inner(&mut self, op: &Operator<'_>) -> Result<(), Error> {
        let stream = op.span.from.stream.id();
        self.out.executed.insert(stream);
        self.out.pages.entry(stream).or_default().insert(self.page);
        if let ifpdf_content::StreamRef::Contents { id, .. } = op.span.from.stream {
            self.out.contents.entry(id).or_default().insert(self.page);
        }
        let result = self.operator_text(op);
        // Object mode after each operator (`Tr`, `Q` inside `BT`), for T17.
        if let Some(t) = self.text.as_mut() {
            t.mode = op.state.text.render;
        }
        result?;
        match op.name {
            b"BT" => {
                self.report.text_objects += 1;
                self.open = Some((stream, op.span.from.offset));
                self.text = Some(TextObject {
                    place: self.place(&op.span, op.name),
                    tk: op.state.text_knockout,
                    transparent: false,
                    boxes: Vec::new(),
                    mode: op.state.text.render,
                    shown: false,
                    clip: Vec::new(),
                    clip_degenerate: 0,
                });
                self.site(op.span, Vec::new(), 0.0)?;
            }
            b"ET" => {
                if let Some((s, from)) = self.open.take() {
                    self.objects.push((s, from, op.span.to.offset));
                }
                let mut t = self.text.take();
                if let Some(t) = t.as_mut()
                    && t.transparent
                    && t.tk
                    && overlap(&mut t.boxes)
                {
                    let why = "text knockout (TK, transparency, glyphs overlap)";
                    return Err(Error::at(codes::NOT_READY, why, t.place.clone()));
                }
                let (pieces, ctm) = match t {
                    Some(t) => self.clip(op, t)?,
                    None => (Vec::new(), 0.0),
                };
                self.site(op.span, pieces, ctm)?;
            }
            b"Td" | b"Tm" | b"T*" | b"Tf" => self.site(op.span, Vec::new(), 0.0)?,
            b"TD" => {
                let ty = op.operands.get(1).and_then(negated).ok_or_else(|| {
                    Error::at(
                        codes::NOT_READY,
                        "TD operand",
                        self.place(&op.span, op.name),
                    )
                })?;
                self.site(
                    op.span,
                    vec![Piece::Bytes([ty, b" TL\n".to_vec()].concat())],
                    0.0,
                )?;
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                self.report.shows += 1;
                let mut pieces = Vec::new();
                if op.name == b"\"" {
                    let (Some(aw), Some(ac)) = (
                        op.operands.first().and_then(lexeme),
                        op.operands.get(1).and_then(lexeme),
                    ) else {
                        return Err(Error::at(
                            codes::NOT_READY,
                            "\" operands",
                            self.place(&op.span, op.name),
                        ));
                    };
                    pieces.push(Piece::Bytes(
                        [aw, b" Tw ".to_vec(), ac, b" Tc\n".to_vec()].concat(),
                    ));
                }
                let draws = std::mem::take(&mut self.draws);
                self.drawn = 0;
                let mode = op.state.text.render;
                let draws = pairs(
                    draws,
                    mode,
                    |d| d.mode,
                    |a, b| {
                        a.ctm == b.ctm
                            && a.glyphs.len() == b.glyphs.len()
                            && a.glyphs.iter().zip(&b.glyphs).all(|(x, y)| {
                                x.code == y.code
                                    && x.matrix.map(|m| m.exact) == y.matrix.map(|m| m.exact)
                            })
                    },
                )
                .map_err(|why| Error::at(codes::NOT_READY, why, self.place(&op.span, op.name)))?;
                let mut ctm = 0.0;
                for d in draws {
                    self.build(d, mode, &mut pieces, &mut ctm)?;
                }
                self.site(op.span, pieces, ctm)?;
            }
            b"Do" if !op.visible => {
                if let Some(id) = self.xobject
                    && crate::shows_text_deep(self.doc, id, self.limits.holders)?
                {
                    return Err(Error::at(
                        codes::NOT_READY,
                        "hidden form with text",
                        self.place(&op.span, op.name),
                    ));
                }
            }
            b"gs" => {
                if let Some(id) = self.extgstate
                    && let Ok(Some(p)) = self.doc.get(id)
                    && let Body::Object(Object::Dict(d)) = &p.body
                    && d.contains_key(b"Font")
                {
                    return Err(Error::at(
                        codes::NOT_READY,
                        "/Font in ExtGState",
                        self.place(&op.span, op.name),
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl Sink for Pass<'_, '_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}

    /// The paths are those the renderer draws.
    fn draws_broken_cmaps(&self) -> bool {
        true
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        match self.operator_inner(op) {
            Ok(()) => Flow::Continue,
            Err(e) => self.fail(e),
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if !self.glyph_calls.is_empty() {
            self.glyph_paint(paint);
        }
        let PaintKind::Text { font, glyphs } = &paint.kind else {
            return Flow::Continue;
        };
        match self.record(paint, font, glyphs) {
            Ok(()) => Flow::Continue,
            Err(e) => self.fail(e),
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Glyph { render, .. } = scope {
            let (inverse, proc) = self.pending.take().unwrap_or((None, None));
            self.glyph_calls.push(Call {
                inverse,
                proc,
                render: *render,
            });
        }
        let clip = self.text.as_ref().map_or(0, |t| t.clip.len());
        self.held_below += self.drawn + clip;
        self.callers.push(Caller {
            draws: std::mem::take(&mut self.draws),
            drawn: std::mem::replace(&mut self.drawn, 0),
            text: self.text.take(),
            open: self.open.take(),
        });
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::Glyph { .. }) {
            self.glyph_calls.pop();
        }
        if let Some(c) = self.callers.pop() {
            let clip = c.text.as_ref().map_or(0, |t| t.clip.len());
            self.held_below -= c.drawn + clip;
            self.draws = c.draws;
            self.drawn = c.drawn;
            self.text = c.text;
            self.open = c.open;
        }
    }

    fn lookup(&mut self, l: &Lookup<'_>) {
        let found = l.found.and_then(|(v, _)| match v.object() {
            Some(Object::Ref(r)) => Some(*r),
            _ => v.id(),
        });
        match l.category {
            Category::XObject => self.xobject = found,
            Category::ExtGState => self.extgstate = found,
            Category::Font => self.font_name = l.name.to_vec(),
            _ => {}
        }
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        match self.fonts.metrics(font, code) {
            Ok(m) => Some(m.advance),
            Err(Refusal::Limit { what, limit }) => {
                self.error.get_or_insert(Error::limit(what, limit));
                None
            }
            Err(Refusal::Pdf(e)) if !hidden => {
                self.error.get_or_insert(Error::model(&e));
                None
            }
            Err(_) => None,
        }
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let p = self.fonts.program(font).ok()?;
        match p.format {
            Format::Type1 | Format::Cff if !p.cid => Some([p.matrix[0] as f32, p.matrix[1] as f32]),
            _ => None,
        }
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.fonts.cid_matrix(font, code).ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::pairs;

    /// Pair check: a stroke repeating the fill is one record; not repeating it, a fill without a
    /// stroke, another mode is a refusal.
    #[test]
    fn pairs_check_strokes_repeat_fills() {
        let run = |d: Vec<(u8, u32)>, mode| pairs(d, mode, |d| d.0, |a, b| a.1 == b.1);
        assert_eq!(
            run(vec![(0, 1), (1, 1), (0, 2), (1, 2)], 6),
            Ok(vec![(0, 1), (0, 2)])
        );
        assert_eq!(run(vec![(2, 1), (2, 2)], 2), Ok(vec![(2, 1), (2, 2)]));
        assert!(run(vec![(0, 1), (1, 2)], 2).is_err());
        assert!(run(vec![(0, 1)], 2).is_err());
        assert!(run(vec![(1, 1)], 2).is_err());
        assert!(run(vec![(0, 1), (1, 1)], 1).is_err());
    }
}
