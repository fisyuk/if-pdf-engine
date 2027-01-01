//! `run_with`: a list of text-showing operators, and the freeing kept to what the run itself made
//! unreachable. What a page paints is compared by the runs of the interpreter.
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::edit::{OpRecord, OpTarget, operators};
use ifpdf_content::{
    Flow, Font, Interpreter, Operator, Paint, PaintKind, Pos, Scope, Segment, Sink, Span, StreamRef,
};
use ifpdf_font::{Fonts, Format, Library};
use ifpdf_model::{
    AnnotationChoice, Body, Bytes, Document, ObjId, Object, Put, Rect, SaveOptions, StreamData,
};
use ifpdf_text_paths::{
    Invisible, Limits, Outcome, RunOptions, RunReport, Selection, TextPaths, Unembedded, codes,
    run, run_with,
};
use support::{data, dict, live, only, open, reachable};

fn plan() -> TextPaths {
    TextPaths {
        invisible: Some(Invisible::Drop),
        unembedded: Some(Unembedded::Substitute),
        modified: None,
    }
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default()).unwrap().bytes.to_vec()
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// A stream object with the keys `keys`.
fn stream(keys: &str, data: &str) -> String {
    let length = data.len();
    format!("<< {keys} /Length {length} >>\nstream\n{data}\nendstream")
}

/// The fonts of `/Resources`: `/F1` embedded with the codes of `A` and `B`, `/V` of Identity-V, `/T` of
/// Type 3, `/U` not embedded.
const FONT: u32 = 5;
const VERTICAL: u32 = 6;
const TYPE3: u32 = 7;
const HELVETICA: u32 = 8;

/// `/Resources` with the fonts and the keys `more`: `/A` and `/N` are transparent, at `TK` true and
/// false, `/B` is transparent alone, `/K` sets `TK` alone.
fn resources(more: &str) -> String {
    format!(
        "<< /Font << /F1 5 0 R /V 6 0 R /T 7 0 R /U 8 0 R >> /ExtGState << /A << /ca 0.5 /TK true >> \
         /N << /ca 0.5 /TK false >> /B << /ca 0.5 >> /K << /TK true >> >> {more} >>"
    )
}

/// A Type 3 font with the glyphs `procs` at the codes from `A` on, their streams written in the font
/// by [`file`] as objects from 40 on.
fn type3(keys: &str, procs: &[(&str, &str)]) -> String {
    let names: String = procs.iter().map(|(name, _)| format!("/{name} ")).collect();
    let streams: String = procs
        .iter()
        .map(|(name, data)| format!("/{name} ({data}) "))
        .collect();
    format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
         /FirstChar 65 /LastChar {} /Widths [{}] /Encoding << /Type /Encoding /Differences [65 {names}] \
         >> /CharProcs << {streams} >> /Resources << {keys} >> >>",
        64 + procs.len(),
        "1000 ".repeat(procs.len()),
    )
}

/// A document of the pages `pages` (the keys of each, objects 10, 11, …) and the objects `objects`;
/// object 3 is the `/Resources` of all pages and 5 the font, `/F1` in it.
fn file(pages: &[&str], objects: &[(u32, String)]) -> Document {
    let mut all: BTreeMap<u32, String> = BTreeMap::from([
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (3, resources("")),
        (FONT, "<< >>".to_owned()),
        (VERTICAL, "<< >>".to_owned()),
        (
            TYPE3,
            type3(
                "",
                &[
                    ("a", "1000 0 d0 0 0 500 700 re f"),
                    ("b", "1000 0 d0 0 0 600 400 re f"),
                ],
            ),
        ),
        (
            HELVETICA,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ),
    ]);
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", 10 + i))
        .collect();
    all.insert(
        2,
        format!(
            "<< /Type /Pages /Kids [{kids}] /Count {} /MediaBox [0 0 200 200] /Resources 3 0 R >>",
            pages.len()
        ),
    );
    for (i, page) in pages.iter().enumerate() {
        all.insert(
            10 + i as u32,
            format!("<< /Type /Page /Parent 2 0 R {page} >>"),
        );
    }
    all.extend(objects.iter().cloned());
    // The glyph procedures, written as strings, become streams.
    let mut next = 40;
    for font in all
        .clone()
        .into_iter()
        .filter(|(_, o)| o.contains("/CharProcs"))
    {
        let (head, rest) = font.1.split_once("/CharProcs << ").unwrap();
        let (procs, tail) = rest.split_once(" >> /Resources").unwrap();
        let mut made = String::new();
        for (name, data) in glyphs(procs) {
            made += &format!("/{name} {next} 0 R ");
            all.insert(next, stream("", &data));
            next += 1;
        }
        all.insert(
            font.0,
            format!("{head}/CharProcs << {made} >> /Resources{tail}"),
        );
    }
    let size = all.keys().last().unwrap() + 1;
    let mut file = "%PDF-1.7\n".to_owned();
    let mut table = format!("xref\n0 {size}\n");
    for n in 0..size {
        let Some(object) = all.get(&n) else {
            table += "0000000000 65535 f \n";
            continue;
        };
        table += &format!("{:010} 00000 n \n", file.len());
        file += &format!("{n} 0 obj\n{object}\nendobj\n");
    }
    let xref = file.len();
    file += &format!("{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n");
    let mut doc = open(file.as_bytes());
    embed(&mut doc);
    open(&saved(&doc))
}

/// The glyphs of [`type3`]: `/name (data)`, the data with its own parentheses.
fn glyphs(procs: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = procs.trim();
    while let Some((name, tail)) = rest.strip_prefix('/').and_then(|r| r.split_once(" (")) {
        let mut depth = 1;
        let end = tail.find(|c| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            depth == 0
        });
        let end = end.unwrap();
        out.push((name.to_owned(), tail[..end].to_owned()));
        rest = tail[end + 1..].trim_start();
    }
    out
}

/// `/F1` of the case `fill` and `/V` of `cid-v` become the objects [`FONT`] and [`VERTICAL`].
fn embed(doc: &mut Document) {
    for (case, name, number) in [("fill", "F1", FONT), ("cid-v", "V", VERTICAL)] {
        embed_font(doc, case, name, number);
    }
}

fn embed_font(doc: &mut Document, case: &str, name: &str, number: u32) {
    let source = only("cases.pdf", case);
    let page = dict(&source, source.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        panic!("no /Resources")
    };
    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
        panic!("no /Font")
    };
    fn copy(source: &Document, doc: &mut Document, value: &Object) -> Object {
        match value {
            Object::Ref(r) => {
                let put = match &source.get(*r).unwrap().unwrap().body {
                    Body::Object(o) => {
                        let object = copy(source, doc, o);
                        Put::Object(object)
                    }
                    Body::Stream(s) => {
                        let mut dict = s.dict.clone();
                        dict.remove(b"Filter");
                        dict.remove(b"DecodeParms");
                        Put::Stream {
                            dict,
                            data: StreamData::Plain(Bytes::from(data(source, *r))),
                        }
                    }
                };
                Object::Ref(doc.batch(|b| b.add(put)).unwrap())
            }
            Object::Dict(d) => {
                let mut out = ifpdf_model::Dict::default();
                for (k, v) in d.iter() {
                    out.insert(k.clone(), copy(source, doc, v));
                }
                Object::Dict(out)
            }
            Object::Array(a) => Object::Array(a.iter().map(|v| copy(source, doc, v)).collect()),
            other => other.clone(),
        }
    }
    let font = dict(
        &source,
        fonts.get(name.as_bytes()).unwrap().as_ref_id().unwrap(),
    );
    let font = copy(&source, doc, &Object::Dict(font));
    doc.batch(|b| b.put(id(number), Put::Object(font))).unwrap();
}

/// One thing that a page paints: a glyph, or a path, an image or a shading.
#[derive(Clone, Debug)]
struct Painted {
    /// The kind, the colour, the alpha, the clip; of a glyph also its code and mode.
    what: String,
    /// The matrix of a glyph, the box of a path.
    at: Vec<f64>,
    /// The font size on the page for a glyph, 0 for the rest.
    size: f64,
    /// The `/MCID` of the open marked-content sequences.
    marks: Vec<String>,
    /// The show of a glyph.
    show: Option<(ObjId, u64)>,
    /// A glyph that draws something: no space, not in mode 3.
    draws: bool,
}

impl Painted {
    fn is_glyph(&self) -> bool {
        self.show.is_some()
    }

    /// The same within 10⁻⁶ of the font size, a path within 0.01 pt.
    fn near(&self, other: &Painted) -> bool {
        if self.what == "path" {
            let far = |k: usize| (self.at[4 + k] - other.at[k]).abs() > self.size;
            let path = other.what.starts_with("path") && self.marks == other.marks;
            return path && !far(0) && !far(1);
        }
        let limit = if self.is_glyph() {
            1e-6 * self.size
        } else {
            0.01
        };
        self.what == other.what
            && self.marks == other.marks
            && self.at.len() == other.at.len()
            && self
                .at
                .iter()
                .zip(&other.at)
                .all(|(a, b)| (a - b).abs() <= limit)
    }
}

struct Painter<'d, 'l> {
    fonts: Fonts<'d, 'l>,
    out: Vec<Painted>,
    marks: Vec<String>,
    glyphs: usize,
}

impl Sink for Painter<'_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.glyphs += usize::from(matches!(scope, Scope::Glyph { .. }));
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.glyphs -= usize::from(matches!(scope, Scope::Glyph { .. }));
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        match op.name {
            b"BDC" | b"BMC" => self.marks.push(format!("{:?}", op.operands)),
            b"EMC" => {
                self.marks.pop();
            }
            _ => {}
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.glyphs > 0 {
            return Flow::Continue;
        }
        let st = paint.state;
        let far = Rect {
            left: -1e5,
            bottom: -1e5,
            right: 1e5,
            top: 1e5,
        };
        let clip = st
            .clip_box(far)
            .map(|c| [c.left, c.bottom, c.right, c.top].map(|v| (v * 100.0).round()));
        let look = format!("{:?} {} {clip:?}", st.fill.components, st.alpha.fill);
        match &paint.kind {
            PaintKind::Text { glyphs, .. } => {
                let mode = st.text.render;
                let show = paint
                    .spans
                    .first()
                    .map(|s| (s.from.stream.id(), s.from.offset));
                for glyph in *glyphs {
                    let m = glyph.matrix.unwrap().exact;
                    self.out.push(Painted {
                        what: format!("glyph {} mode {mode} {look}", glyph.code),
                        at: m.to_vec(),
                        size: m[2].hypot(m[3]),
                        marks: self.marks.clone(),
                        show,
                        draws: glyph.code != 32 && !matches!(mode, 3 | 7),
                    });
                }
            }
            PaintKind::Path { path, .. } => {
                let m = st.ctm.exact;
                let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                for segment in &path.segments {
                    let points: Vec<(f64, f64)> = match *segment {
                        Segment::Move(x, y) | Segment::Line(x, y) => vec![(x, y)],
                        Segment::Curve(a, b, c, d, e, f) => vec![(a, b), (c, d), (e, f)],
                        Segment::Rect(x, y, w, h) => {
                            vec![(x, y), (x + w, y), (x, y + h), (x + w, y + h)]
                        }
                        Segment::Close => Vec::new(),
                    };
                    for (x, y) in points {
                        let p = [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
                        b = [
                            b[0].min(p[0]),
                            b[1].min(p[1]),
                            b[2].max(p[0]),
                            b[3].max(p[1]),
                        ];
                    }
                }
                self.other(format!("path {look}"), b.to_vec());
            }
            PaintKind::Image(_) => self.other(format!("image {look}"), st.ctm.exact.to_vec()),
            PaintKind::Shading { .. } => self.other(format!("shading {look}"), Vec::new()),
        }
        Flow::Continue
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, _: bool) -> Option<f64> {
        self.fonts.metrics(font, code).ok().map(|m| m.advance)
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

impl Painter<'_, '_> {
    fn other(&mut self, what: String, at: Vec<f64>) {
        self.out.push(Painted {
            what,
            at,
            size: 0.0,
            marks: self.marks.clone(),
            show: None,
            draws: true,
        });
    }
}

/// What the page paints, in order; what a Type 3 glyph paints inside is not listed.
fn paints(doc: &Document, page: usize) -> Vec<Painted> {
    let limits = Limits::default();
    let library = Library::new(&limits.fonts.freetype).unwrap();
    let mut painter = Painter {
        fonts: Fonts::new(doc, &library, &limits.fonts).unwrap(),
        out: Vec::new(),
        marks: Vec::new(),
        glyphs: 0,
    };
    let options = ifpdf_content::Options {
        annotations: AnnotationChoice::Print,
        ..ifpdf_content::Options::default()
    };
    Interpreter::with_layers(doc, doc.layers_ignored(), options)
        .run(&doc.page(page).unwrap().unwrap(), &mut painter)
        .unwrap();
    painter.out
}

fn records(doc: &Document, stream: u32) -> Vec<OpRecord> {
    operators(doc, OpTarget::Stream(id(stream))).unwrap()
}

/// The places of the text-showing operators of a stream.
fn shows(doc: &Document, stream: u32) -> Vec<(u64, u64)> {
    records(doc, stream)
        .iter()
        .filter(|o| matches!(o.name.as_slice(), b"Tj" | b"TJ" | b"'" | b"\""))
        .map(|o| (o.span.from.offset, o.span.to.offset))
        .collect()
}

/// The shows `items`, by stream and number in it.
fn list(doc: &Document, items: &[(u32, usize)]) -> Selection {
    let mut out = Selection::default();
    let mut streams = BTreeMap::new();
    for (stream, n) in items {
        let shows = streams
            .entry(*stream)
            .or_insert_with(|| shows(doc, *stream));
        name(&mut out, *stream, shows[*n].0);
    }
    out
}

fn name(list: &mut Selection, stream: u32, offset: u64) {
    let at = Pos {
        stream: StreamRef::Object(id(stream)),
        offset,
    };
    list.add_operator(Span { from: at, to: at });
}

/// The document after a run with the list, and the report.
fn turn(source: &Document, plan: &TextPaths, list: Selection) -> (Document, RunReport) {
    let mut doc = open(&saved(source));
    let mut options = RunOptions::default();
    options.only = Some(list);
    let run = run_with(&mut doc, plan, &options, &Limits::default()).unwrap();
    (open(&saved(&doc)), run)
}

fn outcomes(run: &RunReport) -> Vec<&Outcome> {
    run.items.iter().map(|item| &item.outcome).collect()
}

fn code(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Left { code, .. } => code,
        _ => "",
    }
}

/// `BT` and `ET`, `BDC` and `EMC`, `q` and `Q` nest.
fn nests(doc: &Document, stream: u32) -> bool {
    let mut open = Vec::new();
    for o in records(doc, stream) {
        let end: &[u8] = match o.name.as_slice() {
            b"BT" => b"ET",
            b"BDC" | b"BMC" => b"EMC",
            b"q" => b"Q",
            b"ET" | b"EMC" | b"Q" => {
                if open.pop() != Some(o.name) {
                    return false;
                }
                continue;
            }
            _ => continue,
        };
        open.push(end.to_vec());
    }
    open.is_empty()
}

/// The pages of `after` paint what those of `before` do, in the same order and in the same marked
/// content, but that the glyphs of the shows `turned` are paths: the paths of [`run`], where it does not
/// refuse the document, else paths within the font size of their glyph.
fn same_but(label: &str, before: &Document, after: &Document, turned: &Selection) {
    let mut whole = open(&saved(before));
    let all = run(&mut whole, &plan(), &Limits::default())
        .ok()
        .map(|_| whole);
    for page in 1..=before.page_count() {
        let source = paints(before, page);
        let mut paths = all.as_ref().map(|doc| paints(doc, page).into_iter());
        let mut want = Vec::new();
        for painted in source {
            let path = match paths.as_mut() {
                Some(paths) if painted.draws => paths.next(),
                _ => None,
            };
            match painted.show {
                Some((stream, offset)) if turned.has_operator(stream, offset) => {
                    let origin = Painted {
                        what: "path".to_owned(),
                        show: None,
                        ..painted.clone()
                    };
                    want.extend(painted.draws.then(|| path.unwrap_or(origin)));
                }
                _ => want.push(painted),
            }
        }
        let got = paints(after, page);
        assert_eq!(
            got.len(),
            want.len(),
            "{label}, page {page}: {got:#?}\n{want:#?}"
        );
        for (k, (got, want)) in got.iter().zip(&want).enumerate() {
            assert!(
                want.near(got),
                "{label}, page {page}, {k}: {got:#?}\n{want:#?}"
            );
        }
    }
}

/// The bytes of a stream outside the shows `turned` of it are those of the source.
fn keeps_bytes(label: &str, before: &Document, after: &Document, stream: u32, turned: &[usize]) {
    let (source, out) = (data(before, id(stream)), data(after, id(stream)));
    let shows = shows(before, stream);
    let (mut from, mut at) = (0, 0);
    for n in turned {
        let (start, end) = (shows[*n].0 as usize, shows[*n].1 as usize);
        let kept = &source[from..start];
        let rest = &out[at..];
        let found = rest.windows(kept.len().max(1)).position(|w| w == kept);
        let found = if kept.is_empty() { Some(0) } else { found };
        assert!(
            found.is_some() && (from > 0 || found == Some(0)),
            "{label}: {n}"
        );
        at += found.unwrap() + kept.len();
        from = end;
    }
    assert!(out[at..].ends_with(&source[from..]), "{label}: the end");
}

/// The streams in `/XObject` of the dictionary `res` by their names.
fn forms(doc: &Document, res: u32) -> BTreeSet<Vec<u8>> {
    match dict(doc, id(res)).get(b"XObject") {
        Some(Object::Dict(x)) => x.iter().map(|(name, _)| name.as_bytes().to_vec()).collect(),
        _ => BTreeSet::new(),
    }
}

/// A page with one content stream, object 20.
fn page(content: &str) -> Document {
    file(&["/Contents 20 0 R"], &[(20, stream("", content))])
}

const LINE: &str = "BT /F1 12 Tf 10 150 Td";

/// T2 (D4): in each row the show `n` turns in an object with text that stays.
#[test]
fn a_show_is_taken_out_of_its_object() {
    let behind = "0 -14 Td (BA) Tj T* (A) Tj ET";
    let rows: &[(&str, String, &[usize], usize)] = &[
        ("TJ", format!("{LINE} (AB) Tj [(A) -200 (B)] TJ (AB) Tj {behind}"), &[1], 2),
        ("'", format!("14 TL {LINE} (AB) Tj (BA) ' (AB) Tj {behind}"), &[1], 2),
        ("\"", format!("14 TL {LINE} (A B) Tj 3 1 (B A) \" (A B) Tj {behind}"), &[1], 2),
        ("Tz", format!("{LINE} 50 Tz 1 Tc 2 Tw 3 Ts (AB) Tj (B A) Tj (A B) Tj {behind}"), &[1], 2),
        (
            "turned",
            "BT /F1 1 Tf 0.0433012701892 0.025 -0.025 0.0433012701892 60.1234567891 60.9876543211 Tm \
             (AB) Tj (BA) Tj (AB) Tj 0 -14 Td (BA) Tj ET"
                .to_owned(),
            &[1],
            2,
        ),
        (
            "vertical",
            "BT /V 12 Tf 50 Tz 100 180 Td <00240025> Tj <00250024> Tj <0024> Tj -14 0 Td <0025> Tj ET"
                .to_owned(),
            &[1],
            2,
        ),
        ("Type 3", format!("BT /T 12 Tf 10 150 Td (AB) Tj (BA) Tj (AB) Tj {behind}"), &[1], 2),
        ("mode 3", format!("{LINE} (AB) Tj 3 Tr (BA) Tj 0 Tr (AB) Tj {behind}"), &[1], 1),
        ("spaces", format!("{LINE} (AB) Tj (  ) Tj (AB) Tj {behind}"), &[1], 1),
        ("two", format!("{LINE} (AB) Tj (BA) Tj (A) Tj (AB) Tj {behind}"), &[1, 2], 3),
        (
            "outside",
            format!("{LINE} (AB) Tj ET (BA) Tj BT 10 100 Td (A) Tj ET"),
            &[1],
            2,
        ),
    ];
    for (label, content, turned, ends) in rows {
        let before = page(content);
        let items: Vec<(u32, usize)> = turned.iter().map(|n| (20, *n)).collect();
        let list = list(&before, &items);
        let (after, run) = turn(&before, &plan(), list.clone());
        assert!(
            outcomes(&run).iter().all(|o| **o == Outcome::Changed),
            "{label}: {run:#?}"
        );
        assert_eq!(run.report.shows, turned.len() as u64, "{label}");
        same_but(label, &before, &after, &list);
        keeps_bytes(label, &before, &after, 20, turned);
        assert!(nests(&after, 20), "{label}");
        let found = records(&after, 20)
            .iter()
            .filter(|o| o.name == b"ET")
            .count();
        assert_eq!(found, *ends, "{label}: the text objects");
    }

    // The operand in one part of /Contents, its operator in the next.
    let before = file(
        &["/Contents [20 0 R 21 0 R]"],
        &[
            (20, stream("", &format!("{LINE} (AB) Tj (BA)"))),
            (21, stream("", &format!("Tj (AB) Tj {behind}"))),
        ],
    );
    let mut list = Selection::default();
    let content = data(&before, id(20));
    let at = content.windows(4).position(|w| w == b"(BA)").unwrap();
    name(&mut list, 20, at as u64);
    let (after, run) = turn(&before, &plan(), list.clone());
    assert_eq!(outcomes(&run), [&Outcome::Changed]);
    same_but("parts", &before, &after, &list);

    // A line on which a horizontal and a vertical font have moved has no number.
    let before = page("BT /F1 12 Tf 10 150 Td (AB) Tj /V 12 Tf <0024> Tj <0025> Tj ET");
    let (_, run) = turn(&before, &plan(), self::list(&before, &[(20, 1)]));
    assert_eq!(code(&run.items[0].outcome), codes::POSITION);
}

/// T3 (D3): an object whose shows are all named is written as a run without a list writes it, but
/// that its `Tf` stay.
#[test]
fn a_whole_object_is_written_as_run_writes_it() {
    let rows = [
        (
            "clip",
            "q BT /F1 60 Tf 7 Tr 10 100 Td (A) Tj (B) Tj ET /S sh Q BT 0 Tr 10 20 Td (A) Tj ET",
            2,
        ),
        (
            "group",
            "q /A gs BT /F1 60 Tf -20 Tc 10 100 Td (A) Tj (B) Tj ET Q BT 10 20 Td (A) Tj ET",
            2,
        ),
        (
            "marks",
            "BT /F1 12 Tf 10 100 Td /P <</MCID 1>> BDC (A) Tj EMC 0 -14 TD (B) Tj ET BT 10 20 Td (A) Tj ET",
            2,
        ),
    ];
    let shading = "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 200 0] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>";
    for (label, content, unnamed) in rows {
        // The font behind the object lasts only where a `Tf` stands in front of a `q`.
        let content = format!("/F1 12 Tf {content}");
        let before = file(
            &["/Contents 20 0 R"],
            &[(3, resources(shading)), (20, stream("", &content))],
        );
        let list = list(&before, &[(20, 0), (20, 1)]);
        let (after, run) = turn(&before, &plan(), list.clone());
        assert_eq!(
            outcomes(&run),
            [&Outcome::Changed, &Outcome::Changed],
            "{label}"
        );
        assert_eq!(run.report.text_objects, 1, "{label}");
        let mut whole = open(&saved(&before));
        ifpdf_text_paths::run(&mut whole, &plan(), &Limits::default()).unwrap();
        // The operators up to the object that stays.
        let of = |doc: &Document, tf: bool| -> Vec<(Vec<u8>, Vec<Object>)> {
            let all = records(doc, 20).into_iter();
            all.filter(|o| tf || o.name != b"Tf")
                .map(|o| (o.name, o.operands))
                .collect()
        };
        let (got, want) = (of(&after, false), of(&whole, false));
        let end = got.iter().position(|(name, _)| name == b"BT").unwrap();
        assert_eq!(got[..end], want[..end], "{label}");
        let fonts = |doc: &Document| of(doc, true).iter().filter(|o| o.0 == b"Tf").count();
        assert_eq!(fonts(&after), fonts(&before), "{label}");
        let texts = |doc: &Document| -> Vec<Painted> {
            paints(doc, 1)
                .into_iter()
                .filter(Painted::is_glyph)
                .collect()
        };
        let (got, want) = (texts(&after), texts(&before).split_off(unnamed));
        assert_eq!(got.len(), want.len(), "{label}");
        assert!(
            got.iter().zip(&want).all(|(a, b)| b.near(a)),
            "{label}: {got:#?}\n{want:#?}"
        );
    }
}

/// T3 (d), (e) (D3, D6): a show that stays outside a text object begins where the last one ended.
#[test]
fn a_show_outside_keeps_the_objects_before_it() {
    let object = format!("{LINE} (AB) Tj ET");
    let form = |data: &str| {
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources 3 0 R",
            data,
        )
    };
    let called = (3, resources("/XObject << /X 30 0 R >>"));
    let rows = [
        (
            "its stream",
            file(
                &["/Contents 20 0 R"],
                &[(20, stream("", &format!("{object} (A) Tj")))],
            ),
        ),
        (
            "a form",
            file(
                &["/Contents 20 0 R"],
                &[
                    called.clone(),
                    (20, stream("", &format!("{object} /X Do"))),
                    (30, form("(A) Tj")),
                ],
            ),
        ),
        (
            "the next part",
            file(
                &["/Contents [20 0 R 21 0 R]"],
                &[(20, stream("", &object)), (21, stream("", "(A) Tj"))],
            ),
        ),
    ];
    for (label, before) in rows {
        let (after, run) = turn(&before, &plan(), list(&before, &[(20, 0)]));
        assert_eq!(
            code(&run.items[0].outcome),
            codes::REPAIR,
            "{label}: {run:#?}"
        );
        assert_eq!(saved(&after), saved(&open(&saved(&before))), "{label}");
    }
    // Named, the show begins at two places.
    let before = file(
        &["/Contents 20 0 R", "/Contents 21 0 R"],
        &[
            called,
            (20, stream("", &format!("{object} /X Do"))),
            (21, stream("", "BT /F1 12 Tf 30 90 Td (ABA) Tj ET /X Do")),
            (30, form("(A) Tj")),
        ],
    );
    let (_, run) = turn(
        &before,
        &plan(),
        list(&before, &[(20, 0), (21, 0), (30, 0)]),
    );
    let codes: Vec<&str> = outcomes(&run).into_iter().map(code).collect();
    assert_eq!(codes, [codes::REPAIR, codes::REPAIR, codes::CONTEXT]);
}

/// T4 (D5): the paths lie in the same pairs as the show did, and all pairs nest.
#[test]
fn a_pair_that_holds_the_show_stays_one() {
    let rows: &[(&str, String, &[usize], usize)] = &[
        (
            "BDC",
            format!("{LINE} (A) Tj /P <</MCID 3>> BDC (A) Tj (BA) Tj (B) Tj EMC (A) Tj ET"),
            &[2],
            4,
        ),
        (
            "nested",
            format!(
                "{LINE} (A) Tj /P <</MCID 3>> BDC (A) Tj /Span <</MCID 4>> BDC (A) Tj (BA) Tj (B) Tj EMC \
                 (A) Tj EMC (A) Tj ET"
            ),
            &[3],
            6,
        ),
        (
            "q",
            format!("{LINE} (A) Tj q /T 12 Tf (A) Tj (BA) Tj (B) Tj Q (A) Tj ET"),
            &[2],
            4,
        ),
        (
            "one offset",
            format!(
                "{LINE} (A) Tj/P<</MCID 3>>BDC (BA) Tj EMC/P<</MCID 4>>BDC (B) Tj EMC (A) Tj 0 -14 Td (B) \
                 Tj ET"
            ),
            &[1, 2],
            7,
        ),
        (
            "beside",
            format!("{LINE} /P <</MCID 3>> BDC (BA) Tj EMC /P <</MCID 4>> BDC (B) Tj EMC ET"),
            &[0],
            4,
        ),
        (
            "behind ET",
            format!("{LINE} (A) Tj /P <</MCID 3>> BDC (BA) Tj (B) Tj ET EMC"),
            &[1],
            2,
        ),
        (
            "no font",
            "BT /P <</MCID 3>> BDC /F1 12 Tf 10 150 Td (BA) Tj (B) Tj EMC ET".to_owned(),
            &[0],
            4,
        ),
    ];
    for (label, content, turned, ends) in rows {
        let before = page(content);
        let items: Vec<(u32, usize)> = turned.iter().map(|n| (20, *n)).collect();
        let list = list(&before, &items);
        let (after, run) = turn(&before, &plan(), list.clone());
        assert!(
            outcomes(&run).iter().all(|o| **o == Outcome::Changed),
            "{label}: {run:#?}"
        );
        same_but(label, &before, &after, &list);
        assert!(nests(&after, 20) || !nests(&before, 20), "{label}");
        let text = String::from_utf8(data(&after, id(20))).unwrap();
        let found = records(&after, 20)
            .iter()
            .filter(|o| o.name == b"ET")
            .count();
        assert_eq!(found, *ends, "{label}: {text}");
        if *label == "beside" {
            assert!(text.ends_with("/P <</MCID 4>> BDC (B) Tj EMC ET"), "{text}");
        }
    }
}

/// A font with the program `program` and the keys `keys`.
fn with_program(number: u32, keys: &str, filter: &str) -> [(u32, String); 3] {
    [
        (
            number,
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /Bad {keys} /FontDescriptor {} 0 R >>",
                number + 1
            ),
        ),
        (
            number + 1,
            format!(
                "<< /Type /FontDescriptor /FontName /Bad /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle \
                 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 {} 0 R >>",
                number + 2
            ),
        ),
        (number + 2, stream(filter, "no font")),
    ]
}

/// T5: what leaves an item keeps to it, or to its object; the second item of the page changes.
#[test]
fn what_cannot_turn_is_left_alone() {
    let second = "q BT /F1 12 Tf 10 20 Td (A) Tj (A) Tj ET Q";
    let form = |data: &str| {
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources 3 0 R",
            data,
        )
    };
    let text = "1000 0 d0 BT /F1 900 Tf (A) Tj ET";
    let none = TextPaths::default();
    let widths = "/FirstChar 65 /LastChar 66 /Widths [600 600]";
    let wrap = |content: &str| vec![(20, stream("", &format!("{second} q {content} Q")))];
    let with = |content: &str, more: Vec<(u32, String)>| [wrap(content), more].concat();
    let fonts = |font: u32| {
        format!(
            "<< /Font << /F1 5 0 R /V 6 0 R /T 7 0 R /U 8 0 R /W {font} 0 R >> /XObject << /X 31 0 R >> \
                 /ExtGState << /G << /Font [ << /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix \
                 [0.001 0 0 0.001 0 0] /FirstChar 65 /LastChar 65 /Widths [1000] /Encoding << /Differences [65 /a] >> \
                 /CharProcs << /a 60 0 R >> /Resources << >> >> 12 ] >> >> >>"
        )
    };
    type Row<'a> = (
        &'a str,
        Vec<(u32, String)>,
        (u32, usize),
        &'a TextPaths,
        &'a str,
    );
    let usual = plan();
    let rows: Vec<Row<'_>> = vec![
        (
            "mode 7",
            wrap("BT /F1 12 Tf 7 Tr 10 150 Td (AB) Tj (BA) Tj ET"),
            (20, 2),
            &usual,
            codes::NOT_READY,
        ),
        (
            "mode 7 behind",
            wrap(&format!("{LINE} (AB) Tj 7 Tr (BA) Tj ET")),
            (20, 2),
            &usual,
            codes::NOT_READY,
        ),
        (
            "TK",
            wrap(&format!("/A gs {LINE} (AB) Tj (BA) Tj ET")),
            (20, 2),
            &usual,
            codes::NOT_READY,
        ),
        (
            "TK, the other",
            wrap(&format!("/K gs {LINE} (AB) Tj /B gs (BA) Tj ET")),
            (20, 2),
            &usual,
            codes::NOT_READY,
        ),
        (
            "TK false",
            wrap(&format!("/N gs {LINE} (AB) Tj (BA) Tj ET")),
            (20, 2),
            &usual,
            "",
        ),
        (
            "mode 3",
            wrap(&format!("{LINE} 3 Tr (AB) Tj (BA) Tj ET")),
            (20, 2),
            &none,
            codes::INVISIBLE,
        ),
        (
            "unembedded",
            wrap("BT /U 12 Tf 10 150 Td (AB) Tj (BA) Tj ET"),
            (20, 2),
            &none,
            codes::UNEMBEDDED,
        ),
        (
            "program",
            with(
                "BT /W 12 Tf 10 150 Td (AB) Tj (BA) Tj ET",
                [
                    vec![(3, fonts(50))],
                    with_program(50, widths, "/Filter /Nope").to_vec(),
                ]
                .concat(),
            ),
            (20, 2),
            &usual,
            codes::FONT,
        ),
        (
            "cm",
            wrap(&format!("{LINE} (AB) Tj 1 0 0 1 0 0 cm ET")),
            (20, 2),
            &usual,
            codes::REPAIR,
        ),
        (
            "in a glyph",
            with(
                "BT /W 12 Tf 10 150 Td (A) Tj ET",
                vec![
                    (3, fonts(50)),
                    (50, type3("/Font << /F1 5 0 R >>", &[("a", text)])),
                ],
            ),
            (42, 0),
            &usual,
            codes::NOT_READY,
        ),
        (
            "a glyph with a form with text",
            with(
                "BT /W 12 Tf 10 150 Td (A) Tj (A) Tj ET",
                vec![
                    (3, fonts(50)),
                    (31, form("BT 0 g /F1 900 Tf 300 100 Td (A) Tj ET")),
                    (
                        50,
                        type3("/XObject << /X 31 0 R >>", &[("a", "1000 0 d0 /X Do")]),
                    ),
                ],
            ),
            (20, 2),
            &usual,
            codes::NOT_READY,
        ),
        (
            "a font of gs",
            with(
                &format!("{LINE} /G gs (A) Tj (A) Tj ET"),
                vec![
                    (3, fonts(50)),
                    (50, "null".to_owned()),
                    (60, stream("", "1000 0 d0 0 0 500 700 re f")),
                ],
            ),
            (20, 2),
            &usual,
            codes::NOT_READY,
        ),
        (
            "' outside",
            wrap(&format!("12 TL {LINE} (A) Tj ET (B) '")),
            (20, 3),
            &usual,
            codes::NOT_READY,
        ),
    ];
    for (label, objects, item, plan, want) in rows {
        let before = file(&["/Contents 20 0 R"], &objects);
        let named = list(&before, &[(20, 0), item]);
        let (after, run) = turn(&before, plan, named);
        assert_eq!(run.items[0].outcome, Outcome::Changed, "{label}: {run:#?}");
        assert_eq!(code(&run.items[1].outcome), want, "{label}: {run:#?}");
        let mut turned = list(&before, &[(20, 0)]);
        if want.is_empty() {
            turned = list(&before, &[(20, 0), item]);
        }
        if label != "program" && label != "cm" {
            same_but(label, &before, &after, &turned);
        }
    }

    // A repair in the second part of an object that goes over two.
    let before = file(
        &["/Contents [20 0 R 21 0 R]"],
        &[
            (20, stream("", &format!("{second} {LINE} (AB) Tj (A) Tj"))),
            (21, stream("", "1 0 0 1 0 0 cm (B) Tj ET")),
        ],
    );
    let (_, run) = turn(&before, &plan(), list(&before, &[(20, 0), (20, 2)]));
    assert_eq!(run.items[0].outcome, Outcome::Changed);
    assert_eq!(code(&run.items[1].outcome), codes::REPAIR, "{run:#?}");

    // A stream with a torn end: a glyph that only it shows is not written.
    let called = (3, resources("/XObject << /X 31 0 R >>"));
    let before = file(
        &["/Contents 20 0 R"],
        &[
            called.clone(),
            (20, stream("", &format!("{second} /X Do"))),
            (31, form(&format!("{LINE} (B) Tj ET (torn"))),
        ],
    );
    let mut named = list(&before, &[(20, 0)]);
    let content = data(&before, id(31));
    name(
        &mut named,
        31,
        content.windows(3).position(|w| w == b"(B)").unwrap() as u64,
    );
    let (after, run) = turn(&before, &plan(), named);
    assert_eq!(run.items[0].outcome, Outcome::Changed, "{run:#?}");
    assert_eq!(code(&run.items[1].outcome), codes::NOT_READY, "{run:#?}");
    assert_eq!(run.report.forms, 1);
    assert_eq!(forms(&after, 3).len(), 2, "/X and one glyph");

    // A form that cannot be decoded in the /XObject of a page: the names it takes are not known.
    let before = file(
        &["/Contents 20 0 R", "/Contents 21 0 R /Resources 4 0 R"],
        &[
            called.clone(),
            (4, resources("")),
            (20, stream("", &format!("{LINE} (AB) Tj (BA) Tj ET"))),
            (21, stream("", second)),
            (
                31,
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Filter /Nope",
                    "q Q",
                ),
            ),
        ],
    );
    let (after, run) = turn(&before, &plan(), list(&before, &[(20, 0), (21, 0)]));
    assert_eq!(code(&run.items[0].outcome), codes::NOT_READY, "{run:#?}");
    assert_eq!(run.items[1].outcome, Outcome::Changed);
    assert_eq!(data(&after, id(20)), data(&before, id(20)));

    // Overlapping glyphs under TK: a group where the form is transparent, none where it is opaque.
    let before = file(
        &["/Contents 20 0 R"],
        &[
            called,
            (20, stream("", &format!("{second} /X Do /A gs /X Do"))),
            (31, form("BT /F1 60 Tf -20 Tc 10 100 Td (A) Tj (B) Tj ET")),
        ],
    );
    let (_, run) = turn(
        &before,
        &plan(),
        list(&before, &[(20, 0), (31, 0), (31, 1)]),
    );
    let codes: Vec<&str> = outcomes(&run).into_iter().map(code).collect();
    assert_eq!(codes, ["", codes::CONTEXT, codes::CONTEXT], "{run:#?}");
}

/// T6 (D2): text that is not named is not opened, not counted and refuses nothing.
#[test]
fn unnamed_text_refuses_nothing() {
    let glyph = "1000 0 d0 BT /F1 900 Tf (A) Tj ET";
    let mut objects = vec![
        (
            3,
                            "<< /Font << /F1 5 0 R /U 8 0 R /W 50 0 R /T 56 0 R >> /ExtGState << /G << /Font [ << /Type /Font \
             /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [0.001 0 0 0.001 0 0] /FirstChar 65 /LastChar 65 \
             /Widths [1000] /Encoding << /Differences [65 /a] >> /CharProcs << /a 60 0 R >> /Resources << >> \
             >> 12 ] >> >> >>".to_owned(),
        ),
        (56, type3("/Font << /F1 5 0 R >>", &[("a", glyph)])),
        (60, stream("", "1000 0 d0 0 0 500 700 re f")),
    ];
    objects.extend(with_program(50, "", "/Filter /Nope"));
    let contents = [
        format!("{LINE} 3 Tr (AB) Tj ET"),
        "BT /U 12 Tf 10 150 Td (AB) Tj ET".to_owned(),
        "BT /T 12 Tf 10 150 Td (A) Tj ET".to_owned(),
        format!("{LINE} /G gs (A) Tj ET"),
        format!("{LINE} (A) Tj 1 0 0 1 0 0 cm (B) Tj ET"),
        "BT /W 12 Tf 10 150 Td (AB) Tj ET".to_owned(),
        format!("{LINE} (A) Tj ET"),
    ];
    let pages: Vec<String> = (0..contents.len())
        .map(|i| format!("/Contents {} 0 R", 20 + i))
        .collect();
    for (i, content) in contents.iter().enumerate() {
        objects.push((20 + i as u32, stream("", content)));
    }
    let pages: Vec<&str> = pages.iter().map(String::as_str).collect();
    let before = file(&pages, &objects);
    for page in 1..contents.len() {
        let one = file(&[pages[page - 1]], &objects);
        let mut one = open(&saved(&one));
        assert!(
            run(&mut one, &TextPaths::default(), &Limits::default()).is_err(),
            "page {page}"
        );
    }
    let (after, run) = turn(&before, &TextPaths::default(), list(&before, &[(26, 0)]));
    assert_eq!(outcomes(&run), [&Outcome::Changed]);
    assert_eq!((run.report.shows, run.report.text_objects), (1, 1));
    assert_eq!(run.report.glyphs.values().sum::<u64>(), 1);
    assert!(run.report.warnings.is_empty() && run.report.fonts_remain.is_empty());
    assert_eq!(
        dict(&after, id(3)).get(b"Font"),
        dict(&before, id(3)).get(b"Font")
    );

    // Behind a font without widths the position is not known, until an operator sets it.
    let before = file(
        &["/Contents 20 0 R"],
        &[
            &objects[..],
            &[(
                20,
                stream(
                    "",
                    "BT /W 12 Tf 10 150 Td (A) Tj /F1 12 Tf (A) Tj 0 -14 Td (B) Tj ET",
                ),
            )],
        ]
        .concat(),
    );
    let (_, run) = turn(&before, &plan(), list(&before, &[(20, 1), (20, 2)]));
    assert_eq!(code(&run.items[0].outcome), codes::POSITION, "{run:#?}");
    assert_eq!(run.items[1].outcome, Outcome::Changed, "{run:#?}");

    // A page beyond the limit of the operators leaves what it reaches.
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources 3 0 R",
        &format!("{LINE} (A) Tj ET"),
    );
    let before = file(
        &["/Contents 20 0 R", "/Contents 21 0 R", "/Contents 22 0 R"],
        &[
            (3, resources("/XObject << /X 30 0 R >>")),
            (20, stream("", "/X Do")),
            (21, stream("", &format!("{} /X Do", "q Q ".repeat(200)))),
            (22, stream("", &format!("{LINE} (A) Tj ET"))),
            (30, form),
        ],
    );
    let mut limits = Limits::default();
    limits.content.operators = 100;
    let mut options = RunOptions::default();
    options.only = Some(list(&before, &[(22, 0), (30, 0)]));
    let mut doc = open(&saved(&before));
    let run = run_with(&mut doc, &plan(), &options, &limits).unwrap();
    assert_eq!(run.items[0].outcome, Outcome::Changed);
    assert_eq!(code(&run.items[1].outcome), codes::LIMIT, "{run:#?}");
}

/// T7 (D1): a bad item is an error before any change; an empty list is no list of all, and a list of
/// which nothing changes leaves the document.
#[test]
fn a_bad_or_an_empty_list_changes_nothing() {
    let before = file(
        &["/Contents 20 0 R"],
        &[
            (3, resources("/XObject << /X 30 0 R >>")),
            (
                20,
                stream(
                    "",
                    &format!("{LINE} 7 Tr (AB) Tj (BA) Tj ET 0 Tr BT 10 100 Td (A) Tj ET /X Do"),
                ),
            ),
            (
                30,
                stream("/Type /XObject /Subtype /Form /BBox [0 0 9 9]", "q Q"),
            ),
            (31, "<< /Orphan true >>".to_owned()),
        ],
    );
    let bytes = saved(&before);
    let call = records(&before, 20).last().unwrap().span.from.offset;
    let inside = shows(&before, 20)[0].0 + 1;
    // Beside an item that turns.
    let beside = |offset: Option<u64>| {
        let mut list = list(&before, &[(20, 2)]);
        match offset {
            Some(offset) => name(&mut list, 20, offset),
            None => list.add_object(id(30)),
        }
        list
    };
    let mut doc = open(&bytes);
    let same = saved(&open(&bytes));
    let mut options = RunOptions::default();
    let (_, alone) = turn(&before, &plan(), list(&before, &[(20, 2)]));
    assert!(
        matches!(alone.items[0].outcome, Outcome::Changed),
        "{:?}",
        alone.items
    );
    for (label, offset, stream) in [
        ("an object", None, 30),
        ("Do", Some(call), 20),
        ("inside a string", Some(inside), 20),
    ] {
        options.only = Some(beside(offset));
        let error = run_with(&mut doc, &plan(), &options, &Limits::default()).unwrap_err();
        assert_eq!(error.code, codes::PLAN, "{label}: {error}");
        let place = &error.places[0];
        assert_eq!(
            (place.page, place.stream, place.offset),
            (0, Some(id(stream)), offset),
            "{label}"
        );
        assert_eq!(saved(&doc), same, "{label}");
    }
    options.only = Some(Selection::default());
    let run = run_with(&mut doc, &plan(), &options, &Limits::default()).unwrap();
    assert!(run.items.is_empty() && run.report == Default::default());
    assert_eq!(saved(&doc), same, "an empty list");
    options.only = Some(list(&before, &[(20, 0)]));
    let run = run_with(&mut doc, &plan(), &options, &Limits::default()).unwrap();
    assert_eq!(code(&run.items[0].outcome), codes::NOT_READY);
    assert_eq!(saved(&doc), same, "all left");
}

/// T8 (D1, D6, D8): one outcome and one replacement for an operator, whatever runs it.
#[test]
fn an_operator_is_one_on_all_its_pages() {
    let form = |data: &str| {
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources 3 0 R",
            data,
        )
    };
    let shown = format!("{LINE} (AB) Tj (BA) Tj ET");
    let before = file(
        &[
            "/Contents 20 0 R",
            "/Contents 21 0 R",
            "/Contents 22 0 R /Annots [<< /Type /Annot /Subtype /Stamp /F 0 /Rect [0 0 200 200] /AP << /N 32 0 R \
             >> >>]",
        ],
        &[
            (3, resources("/XObject << /X 30 0 R >>")),
            (20, stream("", "/X Do")),
            (21, stream("", "q Q")),
            (22, stream("", "/X Do 1 0 0 1 0 -50 cm /X Do")),
            (30, form(&shown)),
            (31, form(&shown)),
            (32, form(&shown)),
        ],
    );
    let named = list(&before, &[(30, 1), (31, 0), (32, 0)]);
    let (after, run) = turn(&before, &plan(), named.clone());
    assert_eq!(
        outcomes(&run),
        [
            &Outcome::Changed,
            &Outcome::NotPainted,
            &Outcome::NotPainted
        ],
        "{run:#?}"
    );
    assert_eq!(run.items[0].pages, [1, 3]);
    assert!(run.items[1].pages.is_empty() && run.items[2].pages.is_empty());
    assert_eq!(run.report.shows, 3, "the runs of the item");
    same_but("a form", &before, &after, &named);

    // A stream that is another part on each page.
    let before = file(
        &["/Contents [20 0 R 21 0 R]", "/Contents [21 0 R 20 0 R]"],
        &[(20, stream("", &shown)), (21, stream("", "q Q"))],
    );
    let named = list(&before, &[(20, 1)]);
    let (after, run) = turn(&before, &plan(), named.clone());
    assert_eq!(outcomes(&run), [&Outcome::Changed], "{run:#?}");
    assert_eq!(run.items[0].pages, [1, 2]);
    same_but("a part", &before, &after, &named);
    let found = records(&after, 20)
        .iter()
        .filter(|o| o.name == b"ET")
        .count();
    assert_eq!(found, 2, "written once");

    // What draws nothing keeps its bytes.
    let before = page(&format!("{LINE} (A) Tj () Tj /F1 0 Tf (B) Tj ET"));
    let (after, run) = turn(&before, &plan(), list(&before, &[(20, 1), (20, 2)]));
    assert_eq!(
        outcomes(&run),
        [&Outcome::Unchanged, &Outcome::Unchanged],
        "{run:#?}"
    );
    assert_eq!(data(&after, id(20)), data(&before, id(20)));

    // The leading of the caller moves the line of the item.
    let before = file(
        &["/Contents 20 0 R"],
        &[
            (3, resources("/XObject << /X 30 0 R >>")),
            (20, stream("", "14 TL /X Do 20 TL /X Do")),
            (30, form(&format!("{LINE} (A) Tj T* (B) Tj (A) Tj ET"))),
        ],
    );
    let (_, run) = turn(&before, &plan(), list(&before, &[(30, 1)]));
    assert_eq!(code(&run.items[0].outcome), codes::CONTEXT);
}

/// T10 (D9): what waits for `ET` and what stays to the end is in `Limits::memory`, each alone.
#[test]
fn a_list_keeps_to_the_memory_limit() {
    let shows = |n: usize| format!("{LINE} {} 7 Tr (A) Tj ET", "( ) Tj ".repeat(n));
    let pairs = |n: usize| {
        format!(
            "{LINE} {} (A) Tj {} 7 Tr (A) Tj ET",
            "/P BMC ".repeat(n),
            "EMC ".repeat(n)
        )
    };
    let objects = |n: usize| "BT /F1 12 Tf 10 150 Td (A) Tj /P BMC (A) Tj EMC ET ".repeat(n);
    type Row<'a> = (
        &'a str,
        &'a dyn Fn(usize) -> String,
        usize,
        &'a dyn Fn(usize) -> bool,
    );
    let rows: [Row<'_>; 3] = [
        ("shows", &shows, 4000, &|_| true),
        ("pairs", &pairs, 4000, &|n| n == 0),
        ("objects", &objects, 2000, &|n| n % 2 == 1),
    ];
    for (label, content, count, named) in rows {
        for n in [count, count / 10] {
            let before = page(&content(n));
            let all = self::shows(&before, 20).len();
            let last = if label == "objects" { all } else { all - 1 };
            let items: Vec<(u32, usize)> =
                (0..last).filter(|k| named(*k)).map(|k| (20, k)).collect();
            let mut options = RunOptions::default();
            options.only = Some(list(&before, &items));
            let limits = Limits {
                memory: 1 << 20,
                ..Limits::default()
            };
            let mut doc = open(&saved(&before));
            match run_with(&mut doc, &plan(), &options, &limits) {
                Err(error) => {
                    assert_eq!(error.code, codes::LIMIT, "{label} {n}");
                    assert!(
                        n == count && error.text.contains("memory"),
                        "{label} {n}: {error}"
                    );
                }
                Ok(_) => assert_ne!(n, count, "{label}"),
            }
        }
    }
}

/// The reason of an item that is left: one text for all items that have it, a long name of the file cut
/// in it, and its bytes in `Limits::memory`.
#[test]
fn a_reason_is_held_once_and_counted() {
    // A glyph for each of `keys`: its `gs` has that key, which no operator repeats.
    let source = |keys: &[String], text: &str| {
        let names: Vec<String> = (0..keys.len())
            .map(|i| char::from(b'A' + i as u8).to_string())
            .collect();
        let procs: Vec<String> = names
            .iter()
            .map(|name| format!("1000 0 0 0 1000 1000 d1 /{name} gs 0 0 500 500 re f"))
            .collect();
        let states: String = names
            .iter()
            .zip(keys)
            .map(|(name, key)| format!("/{name} << /{key} 1 >> "))
            .collect();
        let glyphs: Vec<(&str, &str)> = names
            .iter()
            .zip(&procs)
            .map(|(name, data)| (name.as_str(), data.as_str()))
            .collect();
        file(
            &["/Contents 20 0 R"],
            &[
                (TYPE3, type3(&format!("/ExtGState << {states} >>"), &glyphs)),
                (20, stream("", &format!("BT /T 12 Tf 10 150 Td {text} ET"))),
            ],
        )
    };
    let all = |doc: &Document| -> Selection {
        let items: Vec<(u32, usize)> = (0..shows(doc, 20).len()).map(|k| (20, k)).collect();
        list(doc, &items)
    };
    let texts = |run: &RunReport| -> Vec<Arc<str>> {
        let text = |item: &ifpdf_text_paths::Item| match &item.outcome {
            Outcome::Left { code, text } if *code == codes::NOT_READY => text.clone(),
            other => panic!("{other:?}"),
        };
        run.items.iter().map(text).collect()
    };

    let before = source(&["K".repeat(5000)], &"(A) Tj ".repeat(1000));
    let held = texts(&turn(&before, &plan(), all(&before)).1);
    assert_eq!(held.len(), 1000);
    assert!(held.iter().all(|text| Arc::ptr_eq(text, &held[0])));
    assert!(held[0].len() < 200, "{}", held[0]);

    // The same page with keys of 8 and of 60 bytes: the bytes the reasons are longer by are the bytes
    // the limit has to be larger by.
    let row = |width: usize| {
        let keys: Vec<String> = (0..20).map(|i| format!("K{i:0>0$}", width - 1)).collect();
        let text: String = (0..20)
            .map(|i| format!("({}) Tj ", char::from(b'A' + i)))
            .collect();
        let before = source(&keys, &text);
        let bytes: usize = texts(&turn(&before, &plan(), all(&before)).1)
            .iter()
            .map(|text| text.len())
            .sum();
        let passes = |memory: usize| {
            let mut options = RunOptions::default();
            options.only = Some(all(&before));
            let limits = Limits {
                memory,
                ..Limits::default()
            };
            run_with(&mut open(&saved(&before)), &plan(), &options, &limits).is_ok()
        };
        let (mut fails, mut holds) = (0, 1 << 20);
        assert!(!passes(fails) && passes(holds));
        while holds - fails > 1 {
            let middle = (fails + holds) / 2;
            if passes(middle) {
                holds = middle;
            } else {
                fails = middle;
            }
        }
        (bytes, holds)
    };
    let (short, long) = (row(8), row(60));
    assert_eq!(long.0 - short.0, 20 * 52);
    assert_eq!(long.1 - short.1, long.0 - short.0);
}

/// T9 (D10): an object that no reference of the input reached stays with the flag and is freed
/// without it; what the run itself makes unreachable, the font, goes in both.
#[test]
fn keep_unreachable_frees_what_the_run_released() {
    let source = || {
        file(
            &["/Contents 20 0 R"],
            &[
                (20, stream("", "BT /F1 20 Tf 10 100 Td (AB) Tj ET")),
                (30, "<< /Orphan true >>".to_owned()),
            ],
        )
    };
    let before = source();
    assert!(!reachable(&before).contains(&id(30)) && live(&before).contains(&id(30)));
    for keep in [false, true] {
        let mut doc = source();
        let mut options = RunOptions::default();
        options.keep_unreachable = keep;
        let run = run_with(&mut doc, &plan(), &options, &Limits::default()).unwrap();
        assert_eq!(run.report.shows, 1);
        let out = open(&saved(&doc));
        let live = live(&out);
        assert_eq!(live.contains(&id(30)), keep, "the orphan, {keep}");
        assert!(!live.contains(&id(FONT)), "the font, {keep}");
        // With a list no font leaves.
        let mut doc = source();
        options.only = Some(list(&doc, &[(20, 0)]));
        let run = run_with(&mut doc, &plan(), &options, &Limits::default()).unwrap();
        assert_eq!(outcomes(&run), [&Outcome::Changed]);
        let live = self::live(&open(&saved(&doc)));
        assert_eq!(live.contains(&id(30)), keep, "the orphan, {keep}, a list");
        assert!(live.contains(&id(FONT)), "the font, {keep}, a list");
    }
}
