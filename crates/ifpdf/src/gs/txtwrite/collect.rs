//! The `txtwrite` sink: one piece per shown string, with the Unicode scalars of its glyphs,
//! device positions and the vertical extent.
use std::sync::Arc;

use ifpdf_content::{Flow, Font, FontKind, Glyph, Matrix, Operator, Paint, PaintKind, Scope, Sink};
use ifpdf_content::{Span, TextState};
use ifpdf_font::{Fonts, Format, Refusal};
use ifpdf_model::{Document, Object, Value, Warning};

use crate::CliError;

/// The sink stops when the glyphs and Unicode scalars of a page pass 2²⁴ (decision 13); each
/// layout step of formats 1–3 has the same bound on its work.
pub const LIMIT: u64 = 1 << 24;

/// One Unicode scalar of a piece.
#[derive(Clone, Copy, Debug)]
pub struct Unit {
    pub c: char,
    /// The x component of the device advance (pixels); 0 for the extra scalars of a glyph.
    pub dx: f64,
    /// Format 4 `x` step: the baseline advance of the glyph at its first scalar, else 0.
    pub step: f64,
    /// Format 4 `adv`: the glyph width divided by the size at its first scalar, else 0.
    pub adv: f64,
}

/// A shown string.
#[derive(Clone, Debug)]
pub struct Piece {
    /// The device start in 24.8 (`Glyph::gs.origin`; WMode 1 without the −v shift).
    pub start: [i64; 2],
    /// The device end in pixels.
    pub end: [f64; 2],
    /// The font size in points.
    pub size: f64,
    /// The font name, the bytes as written.
    pub font: Vec<u8>,
    /// The vertical extent relative to the start, device pixels (§1.8).
    pub ymin: f64,
    pub ymax: f64,
    /// Format 4 `ctm`: the linear map text space → device divided by the size.
    pub ctm: [f64; 4],
    /// The end format 4 takes for a Type 3 piece shown in a render mode other than 3, device
    /// pixels: the start plus the displacement of each glyph, cut to 1/256 px towards zero in x and
    /// in y apart. It is the `ctm` translation, and `x`, `y` count back from it. `None`: the start
    /// is, in render mode 3 too (R39). `end` stays exact, for formats 0 and 1 write that one.
    ///
    pub type3_end: Option<[f64; 2]>,
    pub units: Vec<Unit>,
}

impl Piece {
    pub fn x0(&self) -> f64 {
        self.start[0] as f64 / 256.0
    }

    pub fn y0(&self) -> f64 {
        self.start[1] as f64 / 256.0
    }
}

/// The glyphs of one show, painted in batches; nested shows form a stack (decision 9).
struct Shown {
    span: Span,
    font: Arc<Font>,
    glyphs: Vec<Glyph>,
    /// The render mode of the last batch and its length: the late stroke (`Tr` 2, 6 with a
    /// tiling pattern) repaints the glyphs of a mode 0 batch in mode 1.
    last: (u8, usize),
}

pub struct Collect<'d, 'l> {
    doc: &'d Document,
    fonts: Fonts<'d, 'l>,
    /// Pixels per point, x and y.
    scale: [f64; 2],
    /// The device matrix of the page (`Geometry::device`): the exact chain (`Glyph::matrix`, the
    /// state's CTM) is in default user space.
    device: Matrix,
    pub pieces: Vec<Piece>,
    stack: Vec<Shown>,
    count: u64,
    pub error: Option<CliError>,
    label: String,
}

impl<'d, 'l> Collect<'d, 'l> {
    pub fn new(
        doc: &'d Document,
        fonts: Fonts<'d, 'l>,
        resolution: [f64; 2],
        device: [f64; 6],
        label: &str,
    ) -> Self {
        Collect {
            doc,
            fonts,
            scale: resolution.map(|r| r / 72.0),
            device: Matrix::new(device),
            pieces: Vec::new(),
            stack: Vec::new(),
            count: 0,
            error: None,
            label: label.to_owned(),
        }
    }

    /// The warnings of the Unicode chain of the page (decision 14).
    pub fn warnings(&mut self) -> Vec<Warning> {
        self.fonts.text_warnings()
    }

    fn fail(&mut self, e: CliError) -> Flow {
        self.error.get_or_insert(e);
        Flow::Stop
    }

    fn tally(&mut self, n: usize) -> Result<(), CliError> {
        self.count = self.count.saturating_add(n as u64);
        if self.count > LIMIT {
            return Err(CliError::new(
                "pdf.limit",
                format!(
                    "{}: more than {LIMIT} glyphs and Unicode scalars on a page (txtwrite)",
                    self.label
                ),
            ));
        }
        Ok(())
    }

    fn refusal(&self, e: Refusal) -> CliError {
        match e {
            Refusal::Limit { what, limit } => CliError::new(
                "pdf.limit",
                format!("{}: {what}: limit {limit}", self.label),
            ),
            Refusal::Pdf(e) => {
                CliError::new(e.kind.code(), format!("{}: {}", self.label, e.message))
            }
            other => CliError::new("pdf.unsupported", format!("{}: {other}", self.label)),
        }
    }

    /// The pieces of a show at its operator event.
    fn pieces_of(&mut self, shown: Shown, op: &Operator<'_>) -> Result<(), CliError> {
        let strings = strings(op);
        let text = &op.state.text;
        let tm = text.matrix.then(&op.state.ctm).then(&self.device).exact;
        let mut l = [tm[0], tm[1], tm[2], tm[3]];
        // gs gives an axis-aligned product +0 off the diagonal (format 4 `ctm` of `rotated`:
        // `-1 0 0 1` at 180°, but `0 -1 -1 -0` at 90°).
        if l[1] == 0.0 && l[2] == 0.0 {
            l[1] = 0.0;
            l[2] = 0.0;
        }
        let (tfs, th) = (text.size, text.scale / 100.0);
        // The linear map text space → device (Tfs, Th, Tm, CTM).
        let a = [tfs * th * l[0], tfs * th * l[1], tfs * l[2], tfs * l[3]];
        let mut size = a[2].hypot(a[3]) / self.scale[1];
        if size < 0.01 {
            size = a[0].hypot(a[1]) / self.scale[0];
        }
        if size < 0.01 {
            size = 1.0;
        }
        let ctm = a.map(|v| v / size);
        let after = Matrix::new([1.0, 0.0, 0.0, 1.0, 0.0, text.rise])
            .then(&text.matrix)
            .then(&op.state.ctm)
            .then(&self.device)
            .exact;
        let font = shown.font.clone();
        let vertical = font.kind == FontKind::Type0 && is_vertical(&font, &shown.glyphs);
        let (ymin, ymax) = self.extent(&font, &a);
        let name = font_name(self.doc, &mut self.fonts, &font);
        // D3: w₀ of each glyph of a CIDFontType0 drawn with a CFF program, in WMode 0.
        let cid: Vec<Option<f64>> = shown
            .glyphs
            .iter()
            .map(|g| {
                if vertical || font.kind != FontKind::Type0 {
                    return None;
                }
                let m = self.fonts.cid_matrix(&font, g.code).ok().flatten()?;
                let gx = ifpdf_content::cid_gx(&font, g.code, m)?;
                Some(cid_w0(font.width(g.code)?, gx, m))
            })
            .collect();
        // The device displacement of glyph `i` by its w₀.
        let dv = |i: usize| -> [f64; 2] {
            let g = &shown.glyphs[i];
            let w0 = cid[i].or(g.width).unwrap_or(0.0);
            let tw = if g.len == 1 && g.raw == 32 {
                text.word_spacing
            } else {
                0.0
            };
            let tx = (w0 * tfs + text.char_spacing + tw) * th;
            [tx * l[0], tx * l[1]]
        };
        // Split the glyphs by the strings' byte lengths.
        let mut ranges: Vec<(usize, usize, f64)> = Vec::new();
        let mut at = 0usize;
        let mut adjust = 0.0;
        for s in strings {
            match s {
                Elem::Str(len) if len > 0 => {
                    if let Some(last) = ranges.last_mut() {
                        last.2 = adjust;
                    }
                    adjust = 0.0;
                    let from = at;
                    let mut bytes = 0usize;
                    while bytes < len && at < shown.glyphs.len() {
                        bytes += usize::from(shown.glyphs[at].len.max(1));
                        at += 1;
                    }
                    ranges.push((from, at, 0.0));
                }
                Elem::Str(_) => {}
                Elem::Num(n) => adjust += n,
            }
        }
        let count = ranges.len();
        for (k, &(from, to, adj)) in ranges.iter().enumerate() {
            let glyphs = &shown.glyphs[from..to];
            let pens: Vec<Option<[f64; 2]>> = glyphs
                .iter()
                .map(|g| self.pen(&font, g, vertical))
                .collect();
            // The start in 24.8: gs rounds the exact pen point, not the render chain's origin with
            // its truncated terms (format 4 `ctm` of `lines` and `gaps`); in WMode 1 the gs start
            // (decision 8).
            let start = match (vertical, pens.first().copied().flatten()) {
                (false, Some(p)) => p.map(|v| (v * 256.0 + 0.5).floor() as i64),
                _ => match glyphs.first().and_then(|g| self.pen_gs(&font, g)) {
                    Some(s) => s,
                    None => continue,
                },
            };
            // A piece of D3 glyphs ends at its start + Σ of their displacements.
            let sum = cid[from..to].iter().any(Option::is_some);
            let end = if sum {
                (from..to).map(dv).fold(
                    [start[0] as f64 / 256.0, start[1] as f64 / 256.0],
                    |e, d| [e[0] + d[0], e[1] + d[1]],
                )
            } else if k + 1 == count {
                [after[4], after[5]]
            } else {
                let next = ranges[k + 1];
                match shown.glyphs[next.0..next.1]
                    .first()
                    .and_then(|g| self.pen(&font, g, vertical))
                {
                    Some(p) => {
                        // A `TJ` number n moves by −n/1000·Tfs (·Th horizontally).
                        let d = -adj / 1000.0 * tfs;
                        let v = if vertical {
                            [d * l[2], d * l[3]]
                        } else {
                            [d * th * l[0], d * th * l[1]]
                        };
                        [p[0] - v[0], p[1] - v[1]]
                    }
                    None => pens.last().copied().flatten().unwrap_or([0.0; 2]),
                }
            };
            let type3_end = (font.type3.is_some() && text.render != 3).then(|| {
                let cut = |v: f64| (v * 256.0).trunc() / 256.0;
                (from..to).fold(
                    [start[0] as f64 / 256.0, start[1] as f64 / 256.0],
                    |e, i| {
                        let d = type3_move(&font, &shown.glyphs[i], text).unwrap_or_else(|| dv(i));
                        [e[0] + cut(d[0]), e[1] + cut(d[1])]
                    },
                )
            });
            let mut units = Vec::new();
            for (i, g) in glyphs.iter().enumerate() {
                let next = if i + 1 < glyphs.len() {
                    pens[i + 1]
                } else {
                    Some(end)
                };
                let dx = if sum {
                    dv(from + i)[0]
                } else {
                    match (pens[i], next) {
                        (Some(p), Some(q)) => q[0] - p[0],
                        _ => 0.0,
                    }
                };
                let mut chars = Vec::new();
                if let Err(e) = self.fonts.unicode(&font, g, &mut chars) {
                    if matches!(e, Refusal::Limit { .. }) {
                        return Err(self.refusal(e));
                    }
                    chars.clear();
                    chars.push(char::from_u32((g.raw & 0xFFFF) as u32).unwrap_or('\u{FFFD}'));
                }
                self.tally(chars.len())?;
                let (step, adv) = if vertical {
                    (0.0, 0.0)
                } else {
                    self.format4(&font, g, text, &l, size, cid[from + i])
                };
                for (j, &c) in chars.iter().enumerate() {
                    let first = j == 0;
                    units.push(Unit {
                        c,
                        dx: if first { dx } else { 0.0 },
                        step: if first { step } else { 0.0 },
                        adv: if first { adv } else { 0.0 },
                    });
                }
            }
            self.pieces.push(Piece {
                start,
                end,
                size,
                font: name.clone(),
                ymin,
                ymax,
                ctm,
                type3_end,
                units,
            });
        }
        Ok(())
    }

    /// The gs start of a glyph: its origin, without the −v shift in WMode 1 (decision 8).
    fn pen_gs(&self, font: &Font, g: &Glyph) -> Option<[i64; 2]> {
        let gs = g.gs?;
        Some(match font.vertical_shift(g.code, gs.matrix) {
            Some(s) => [
                gs.origin[0].saturating_sub(s[0]),
                gs.origin[1].saturating_sub(s[1]),
            ],
            None => gs.origin,
        })
    }

    /// The pen point of a glyph in device pixels: the `Trm` origin, or in WMode 1 the gs start.
    fn pen(&self, font: &Font, g: &Glyph, vertical: bool) -> Option<[f64; 2]> {
        if vertical {
            return self
                .pen_gs(font, g)
                .map(|p| [p[0] as f64 / 256.0, p[1] as f64 / 256.0]);
        }
        let m = g.matrix?.then(&self.device).exact;
        Some([m[4], m[5]])
    }

    /// The FontBBox through FontMatrix and `a`, three corners. A piece of a Type 0 font has the
    /// extent 0 … 0, the degenerate box of §1.8, whatever program draws it: gs 10.08 merges no line
    /// pair 0.5 pt apart at 10 pt over CIDFontType0 and CIDFontType2, embedded or not, with or
    /// without ToUnicode, with an embedded CMap and next to Helvetica.
    ///
    fn extent(&mut self, font: &Arc<Font>, a: &[f64; 4]) -> (f64, f64) {
        if font.kind == FontKind::Type0 {
            return (0.0, 0.0);
        }
        let Some(fb) = self.fonts.font_box(font) else {
            return (0.0, 0.0);
        };
        let [x0, y0, x1, y1] = fb.bbox;
        if x0 == x1 && y0 == y1 {
            return (0.0, 0.0);
        }
        let m = &fb.matrix;
        let y = |x: f64, y: f64| {
            let (u, v) = (x * m[0] + y * m[2], x * m[1] + y * m[3]);
            u * a[1] + v * a[3]
        };
        let ys = [y(x0, y0), y(x0, y1), y(x1, y0)];
        let lo = ys.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        (lo, hi)
    }

    /// Format 4 baseline advance and `adv` of a glyph in WMode 0; `cid` is the D3 w₀ of a
    /// CIDFontType0 glyph with a CFF program, which only the step takes. `Tw` goes, as `Tc`, into
    /// the `adv` of a Type 0 glyph, not into its step; into the step of any other.
    ///
    fn format4(
        &mut self,
        font: &Arc<Font>,
        g: &Glyph,
        text: &TextState,
        l: &[f64; 4],
        size: f64,
        cid: Option<f64>,
    ) -> (f64, f64) {
        let th = text.scale / 100.0;
        let w0 = g.width.unwrap_or(0.0);
        let space = g.len == 1 && g.raw == 32;
        let tw = if space {
            text.word_spacing * th * l[0]
        } else {
            0.0
        };
        let tfs = text.size;
        if font.kind == FontKind::Type0 {
            let tc = text.char_spacing * th * l[0];
            return (cid.unwrap_or(w0) * size, w0 + (tc + tw) / size);
        }
        let single = text.char_spacing == 0.0 && tw == 0.0;
        let step = match font.width(g.code) {
            _ if tfs == 0.0 => tw,
            Some(w) if single => f64::from((single_width(font, w) * size) as f32),
            // A glyph that takes `Tc` or `Tw`, or a width of the program (the `f4` outputs of `lines`, `multi`).
            _ => (w0 * tfs + text.char_spacing) * size / tfs + tw,
        };
        let adv = match (&font.type3, self.fonts.metrics(font, g.code)) {
            (None, Ok(m)) => m.advance / 1000.0,
            _ => w0,
        };
        (step, adv)
    }
}

/// The width w₀ `txtwrite` takes for a glyph of a CIDFontType0 drawn with a CFF program, in text
/// units, from W/1000 (`w`, `Font::width`), the gx of the gs chain (`ifpdf_content::cid_gx`) and
/// the glyph's matrix M (`Fonts::cid_matrix`). At M = [0.001 0 0 0.001] gs 10.08 takes gx/1000,
/// one rounding of single precision off W/1000 (`c0h` span end 92, `c0e` 61, every format 4 `x` of
/// `c0w`). At any other M gx/1000 would scale the advance with the FontMatrix, while a `/W` width
/// is in glyph space, 1/1000 of text space (ISO 32000-2 §9.2.4): W/1000 stays.
///
fn cid_w0(w: f64, gx: f32, m: [f32; 4]) -> f64 {
    if m == [0.001, 0.0, 0.0, 0.001] {
        f64::from(gx) / 1000.0
    } else {
        w
    }
}

/// The width of a glyph with a `/Widths` width W in text units, f32(f32(W)·f32(a)): `a` is 0.001,
/// for a Type 3 font |a| of its FontMatrix, with b ≠ 0 the length of both products. `w0` is
/// `Font::width`, W times the length of (a, b), from which W is taken back. The step of format 4 is
/// f32 of it times the size.
fn single_width(font: &Font, w0: f64) -> f64 {
    let ([a, b], [a32, b32]) = match &font.type3 {
        Some(t) => ([t.matrix[0], t.matrix[1]], [t.matrix_gs[0], t.matrix_gs[1]]),
        None => ([0.001, 0.0], [0.001, 0.0]),
    };
    let length = a.hypot(b);
    if length == 0.0 {
        return 0.0;
    }
    let w = f64::from((w0 / length) as f32);
    let moved = (w * f64::from(a32)).hypot(w * f64::from(b32));
    f64::from(moved.copysign(w) as f32)
}

/// The device displacement of a Type 3 glyph before its cut to 1/256 px, as the chain of the glyph
/// origins has it: the width with `Tc` and `Tw` over Tfs, through the single-precision matrix of
/// the show. In double precision 610 at 12 pt and 300 ppi falls a 1/256 short of the 30.5 px of gs.
/// `None`: no such matrix or Tfs 0.
fn type3_move(font: &Font, g: &Glyph, text: &TextState) -> Option<[f64; 2]> {
    let m = g.gs?.matrix;
    let tfs = text.size;
    if tfs == 0.0 {
        return None;
    }
    let w = (single_width(font, g.width?) + text.char_spacing / tfs) as f32;
    let tw = if g.len == 1 && g.raw == 32 {
        text.word_spacing / tfs
    } else {
        0.0
    };
    let w = f64::from(w) + tw;
    Some([w * f64::from(m[0]), w * f64::from(m[1])])
}

/// The shown strings of an operator: byte lengths and `TJ` numbers.
enum Elem {
    Str(usize),
    Num(f64),
}

fn strings(op: &Operator<'_>) -> Vec<Elem> {
    let one = |o: Option<&Object>| match o {
        Some(Object::Str(s)) => vec![Elem::Str(s.len())],
        _ => Vec::new(),
    };
    match op.name {
        b"Tj" | b"'" => one(op.operands.first()),
        b"\"" => one(op.operands.get(2)),
        b"TJ" => match op.operands.first() {
            Some(Object::Array(items)) => items
                .iter()
                .filter_map(|o| match o {
                    Object::Str(s) => Some(Elem::Str(s.len())),
                    Object::Int(n) => Some(Elem::Num(*n as f64)),
                    Object::Real(r) => Some(Elem::Num(r.value())),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// WMode 1: the CMap of the font gives its glyphs the vertical shift.
fn is_vertical(font: &Font, glyphs: &[Glyph]) -> bool {
    glyphs
        .iter()
        .find_map(|g| {
            g.gs.map(|gs| font.vertical_shift(g.code, gs.matrix).is_some())
        })
        .unwrap_or(false)
}

/// BaseFont as written; Type0 BaseFont `-` CMap name; Type 3 empty. A simple font drawn with its
/// own embedded Type 1, bare CFF or OpenType-CFF program is named by the program's name, as gs
/// 10.08 does (`cffm`, `ocff`, `t1m`; `s1129_more`: `nm`), empty where the program has none;
/// TrueType programs and substitutes keep BaseFont.
///
fn font_name(doc: &Document, fonts: &mut Fonts<'_, '_>, font: &Arc<Font>) -> Vec<u8> {
    if font.type3.is_some() {
        return Vec::new();
    }
    if let Some(name) = fonts.program_name(font) {
        return name;
    }
    let name = |v: Option<Value>| -> Option<Vec<u8>> {
        match resolve(doc, v?)?.object()? {
            Object::Name(n) => Some(n.as_bytes().to_vec()),
            _ => None,
        }
    };
    let mut out = name(font.value.key(b"BaseFont")).unwrap_or_default();
    if font.kind == FontKind::Type0 {
        let encoding = font.value.key(b"Encoding").and_then(|v| resolve(doc, v));
        let cmap = match &encoding {
            Some(e) if e.stream().is_some() => name(e.key(b"CMapName")),
            Some(e) => match e.object() {
                Some(Object::Name(n)) => Some(n.as_bytes().to_vec()),
                _ => None,
            },
            None => None,
        };
        out.push(b'-');
        out.extend(cmap.unwrap_or_default());
    }
    out
}

fn resolve(doc: &Document, mut value: Value) -> Option<Value> {
    for _ in 0..8 {
        match value.object() {
            Some(Object::Ref(id)) => value = doc.value(*id).ok()??,
            _ => return Some(value),
        }
    }
    None
}

impl Sink for Collect<'_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        if !matches!(op.name, b"Tj" | b"TJ" | b"'" | b"\"") {
            return Flow::Continue;
        }
        if self.stack.last().is_none_or(|top| top.span != op.span) {
            return Flow::Continue;
        }
        let Some(shown) = self.stack.pop() else {
            return Flow::Continue;
        };
        match self.pieces_of(shown, op) {
            Ok(()) => Flow::Continue,
            Err(e) => self.fail(e),
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Text { font, glyphs } = &paint.kind else {
            return Flow::Continue;
        };
        // Hidden optional content is not written.
        if !paint.visible {
            return Flow::Continue;
        }
        let Some(&span) = paint.spans.first() else {
            return Flow::Continue;
        };
        let render = paint.state.text.render;
        match self.stack.last_mut() {
            Some(top) if top.span == span && Arc::ptr_eq(&top.font, font) => {
                let n = glyphs.len();
                let len = top.glyphs.len();
                if render == 1
                    && top.last == (0, n)
                    && len >= n
                    && top.glyphs[len - n..] == **glyphs
                {
                    top.last = (1, n);
                    return Flow::Continue;
                }
                top.glyphs.extend_from_slice(glyphs);
                top.last = (render, n);
            }
            _ => self.stack.push(Shown {
                span,
                font: Arc::clone(font),
                glyphs: glyphs.to_vec(),
                last: (render, glyphs.len()),
            }),
        }
        match self.tally(glyphs.len()) {
            Ok(()) => Flow::Continue,
            Err(e) => self.fail(e),
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        // Text of a pattern cell is not written.
        match scope {
            Scope::Pattern { .. } => Flow::Skip,
            _ => Flow::Continue,
        }
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        match self.fonts.metrics(font, code) {
            Ok(m) => Some(m.advance),
            Err(e @ Refusal::Limit { .. }) => {
                let e = self.refusal(e);
                self.error.get_or_insert(e);
                None
            }
            Err(e @ Refusal::Pdf(_)) if !hidden => {
                let e = self.refusal(e);
                self.error.get_or_insert(e);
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
    use super::cid_w0;

    /// The D3 guard on M; at M = 1/2048 gx/1000 would be 1.2288, the advance scaled by 2.048.
    ///
    #[test]
    fn cid_w0_keeps_widths_off_the_default_matrix() {
        let m = 1.0 / 2048.0;
        assert_eq!(cid_w0(0.6, 1228.8, [m, 0.0, 0.0, m]), 0.6);
    }
}
