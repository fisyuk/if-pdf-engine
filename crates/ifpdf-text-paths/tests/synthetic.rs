//! Synthetics of P1: (a) plates of the source and the translation, (b) the gs output, (v)
//! structure, context, refusals, limits, determinism. Thresholds are from the first run of step 6:
//! (a) is E(2) at 72 ppi and E(4) at 300 ppi (gs against itself gives 4: a glyph raster against an
//! outline fill), and for the cases (b) the relation E(source, ours) ≤ max(threshold, E(source, gs
//! output)): the floor is set by the glyph raster of the source, gs against its own curves gives
//! the same; (b) is E(1).
//!
mod support;

use ifpdf_model::{Document, Name, ObjId, Object, Put, SaveOptions, StreamData};
use ifpdf_text_paths::{Invisible, Limits, Report, TextPaths, Unembedded, codes, run};
use support::{
    case, content_streams, data, dict, edge, font_objects, layer_on, live, only, only_many, open,
    ops, reachable,
};

/// Threshold (a) at 72 ppi.
const E72: u32 = 2;
/// Threshold (a) at 300 ppi.
const E300: u32 = 4;
/// Threshold (b) is our output against the gs output, 300 ppi (R10).
const EGS: u32 = 1;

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

/// Translation of a document: the output (saved and read back) and the report.
fn translated(mut doc: Document) -> (Document, Report) {
    let report = run(&mut doc, &plan(), &Limits::default()).unwrap();
    (open(&saved(&doc)), report)
}

/// Translation of the pages of a case: the source, the output (saved and read back) and the report.
fn translate(name: &str) -> (Document, Document, Report) {
    let (out, report) = translated(only("cases.pdf", name));
    (only("cases.pdf", name), out, report)
}

/// The largest E (72, 300 ppi) of two documents over all pages.
fn worst(a: &Document, b: &Document) -> (u32, u32) {
    let mut w = (0, 0);
    for p in 1..=a.page_count() {
        w.0 = w.0.max(edge(a, p, b, p, 72).0);
        w.1 = w.1.max(edge(a, p, b, p, 300).0);
    }
    w
}

/// Cases (a) of P1 with a drawing render (patterns only by structure, decision 3).
const PLATES: [&str; 23] = [
    "fill",
    "fill-twice",
    "quote",
    "tj-kern",
    "rise-scale",
    "tm-rot",
    "ctm",
    "cid-h",
    "cid-v",
    "marked",
    "gs-in-bt",
    "form",
    "annot",
    "invisible",
    "t1",
    "t1-skew",
    "cff-2048",
    "cid-fdarray",
    "tricky",
    "smask-text",
    "shared-res",
    "inherited-res",
    "annot-shared",
];

/// Floor (a) of a case: the largest E (72, 300 ppi) of the source against the gs output, only for
/// the cases (b) where gs and the standard agree; for the rest (0, 0), and the threshold applies.
fn floor(name: &str, src: &Document, gs: &Document) -> (u32, u32) {
    floor_in(&GS_PAIRS, name, src, gs)
}

/// Floor (a) by the list of cases (b) `pairs`.
fn floor_in(pairs: &[&str], name: &str, src: &Document, gs: &Document) -> (u32, u32) {
    if !pairs.contains(&name) {
        return (0, 0);
    }
    let c = case(name);
    let mut w = (0, 0);
    for p in 1..=c.pages {
        let q = c.first + p - 1;
        w.0 = w.0.max(edge(src, p, gs, q, 72).0);
        w.1 = w.1.max(edge(src, p, gs, q, 300).0);
    }
    w
}

/// (a): the plates of the source and the translation differ only by an edge shift: no farther than
/// the threshold or, for the cases (b), no farther than the gs output from the same source.
#[test]
fn plates_source_against_translation() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut far = (0, 0);
    let mut bad = Vec::new();
    for name in PLATES {
        let (src, out, _) = translate(name);
        let w = worst(&src, &out);
        let f = floor(name, &src, &gs);
        let allowed = (E72.max(f.0), E300.max(f.1));
        println!(
            "{name}\tE72={}\tE300={}\tgs: E72={}\tE300={}",
            w.0, w.1, f.0, f.1
        );
        if w.0 > allowed.0 || w.1 > allowed.1 {
            bad.push((name, w, allowed));
        }
        far = (far.0.max(w.0), far.1.max(w.1));
    }
    println!("largest: E72={} E300={}", far.0, far.1);
    assert!(bad.is_empty(), "wider than the threshold: {bad:?}");
}

/// (a) `unembedded`: the outlines of the render substitution (`Substitute`), a warning.
#[test]
fn unembedded_is_substituted_like_render() {
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    let (out, report) = translated(open(&bytes));
    let w = worst(&open(&bytes), &out);
    println!("unembedded\tE72={}\tE300={}", w.0, w.1);
    assert!(w.0 <= E72 && w.1 <= E300, "{w:?}");
    let subs: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == codes::SUBSTITUTED)
        .collect();
    assert_eq!(subs.len(), 1, "once per font");
    assert!(subs[0].text.contains("Helvetica"), "{}", subs[0].text);
    assert_eq!(font_objects(&out), 0);
}

/// An embedded program that is not read counts as none: a Type 1 program with `/WeightVector`, and
/// data that do not decode. Without the choice the text is refused, with it each such font is told
/// once, with the reason.
#[test]
fn an_embedded_program_that_is_not_read_is_substituted_aloud() {
    for why in ["/WeightVector", "does not decode"] {
        let mut doc = only("cases.pdf", "t1");
        let font = page_font(&doc, "T1");
        let font = dict(&doc, font.as_ref_id().unwrap());
        let descriptor = font.get(b"FontDescriptor").unwrap().as_ref_id().unwrap();
        let file = dict(&doc, descriptor).get(b"FontFile").unwrap().as_ref_id();
        let file = file.unwrap();
        if why == "/WeightVector" {
            let program = data(&doc, file);
            let end = b"currentdict end";
            let at = program.windows(end.len()).position(|w| w == end).unwrap();
            let (head, tail) = program.split_at(at);
            let program = [head, b"/WeightVector [0.5 0.5] def\n", tail].concat();
            put_stream(&mut doc, file, &program);
        } else {
            let raw = ifpdf_model::Bytes::from(b"no zlib data".to_vec());
            let put = Put::Stream {
                dict: dict_of(&[("Filter", name("FlateDecode"))]),
                data: StreamData::Encoded(raw.slice(0..raw.len())),
            };
            doc.batch(|b| b.put(file, put)).unwrap();
        }
        // Two shows, one warning.
        let page = dict(&doc, doc.page(1).unwrap().unwrap().id().unwrap());
        let content = page.get(b"Contents").unwrap().as_ref_id().unwrap();
        let twice = [page_data(&doc, 1), page_data(&doc, 1)].join(&b'\n');
        put_stream(&mut doc, content, &twice);
        let mut refused = open(&saved(&doc));
        let no_choice = TextPaths {
            unembedded: None,
            ..plan()
        };
        let error = run(&mut refused, &no_choice, &Limits::default()).unwrap_err();
        assert_eq!(error.code, codes::UNEMBEDDED, "{error}");
        assert!(error.text.contains(why), "{error}");
        let (_, report) = translated(doc);
        let told = report
            .warnings
            .iter()
            .filter(|w| w.code == codes::SUBSTITUTED);
        let told: Vec<_> = told.map(|w| &w.text).collect();
        assert!(told.len() == 1 && told[0].contains(why), "{told:?}");
    }
}

/// Text in a font with a broken CMap, set inside the text object, is translated as the render
/// draws it: an unknown `/Encoding` name in the stand-in, a CMap stream with a `bfchar` entry by
/// its codes. Catches the pass leaving the show as it is, and the note of the CMap taken for a
/// repair of the text object (`transform.text_repair`).
#[test]
fn broken_cmap_is_translated_like_render() {
    let stream = |text: &str| format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len());
    let page = stream("BT /U 24 Tf 10 20 Td (HI) Tj ET");
    let cmap = stream(
        "begincmap 1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <48> <0024> \
         endbfchar endcmap",
    );
    for (encoding, note) in [("/Foo-H", "is unknown"), ("6 0 R", "bfchar")] {
        let font = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding {encoding} \
             /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeTest \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>] >>"
        );
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 60] /Contents 4 0 R /Resources << \
             /Font << /U 5 0 R >> >> >>",
            &page,
            &font,
            &cmap,
        ];
        let mut bytes = b"%PDF-1.7\n".to_vec();
        let mut xref = String::from("xref\n0 7\n0000000000 65535 f \n");
        for (k, body) in objects.iter().enumerate() {
            xref += &format!("{:010} 00000 n \n", bytes.len());
            bytes.extend(format!("{} 0 obj\n{body}\nendobj\n", k + 1).into_bytes());
        }
        let at = bytes.len();
        xref += &format!("trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n");
        bytes.extend(xref.into_bytes());
        let (out, report) = translated(open(&bytes));
        let w = worst(&open(&bytes), &out);
        assert!(
            w.0 <= E72 && w.1 <= E300,
            "{note}: {w:?}, {:?}",
            report.warnings
        );
        assert_eq!(font_objects(&out), 0, "{note}");
    }
}

/// (a) `hidden-bdc`: translation with the layer switched off (the path `visible` = false), then the
/// layer is switched on by one edit in the source and in the output; (v) a `Do` inside `BDC /OC …
/// EMC`.
#[test]
fn hidden_marked_text_is_translated_in_place() {
    let (mut src, mut out, _) = translate("hidden-bdc");
    let page = dict(&out, out.page(1).unwrap().unwrap().id().unwrap());
    let contents = page.get(b"Contents").unwrap().as_ref_id().unwrap();
    let names = ops(&out, contents);
    let at = |n: &[u8]| names.iter().position(|o| o == n).unwrap();
    assert!(
        at(b"BDC") < at(b"Do") && at(b"Do") < at(b"EMC"),
        "{names:?}"
    );
    assert!(!names.iter().any(|o| o == b"BT"));
    layer_on(&mut src);
    layer_on(&mut out);
    let w = worst(&src, &out);
    println!("hidden-bdc\tE72={}\tE300={}", w.0, w.1);
    assert!(w.0 <= E72 && w.1 <= E300, "{w:?}");
    // The layer is on and the text is visible: the check is not empty.
    assert!(support::ink(&out, 1, 72) > 0);
}

/// Cases (b): our output against the gs output; without `tm-rot` (gs against the standard, decision
/// 2), patterns (decision 3), Type 3 and clip (P2, P3).
const GS_PAIRS: [&str; 16] = [
    "fill",
    "fill-twice",
    "quote",
    "tj-kern",
    "rise-scale",
    "ctm",
    "cid-h",
    "cid-v",
    "marked",
    "gs-in-bt",
    "form",
    "annot",
    "t1",
    "t1-skew",
    "cff-2048",
    "cid-fdarray",
];

/// (b): outlines and positions from an independent source, the gs output `-dNoOutputFonts`.
#[test]
fn plates_against_gs() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut far = 0;
    let mut bad = Vec::new();
    for name in GS_PAIRS {
        let (_, out, _) = translate(name);
        let c = case(name);
        for p in 1..=c.pages {
            let (e, count) = edge(&out, p, &gs, c.first + p - 1, 300);
            println!("{name}\tE={e}\tdiffering={count}");
            far = far.max(e);
            if e > EGS {
                bad.push((name, e));
            }
        }
    }
    println!("largest: E={far}");
    assert!(bad.is_empty(), "wider than the threshold: {bad:?}");
}

/// (v): the translated streams have no text operators; no fonts; nothing unreachable.
#[test]
fn structure_has_no_text_fonts_or_unreachable() {
    let text: [&[u8]; 9] = [b"BT", b"ET", b"Tj", b"TJ", b"'", b"\"", b"Tf", b"TD", b"T*"];
    for name in PLATES
        .iter()
        .chain(["pattern", "pattern-cell", "pattern-ctx", "td-tl"].iter())
    {
        let (src, out, report) = translate(name);
        let with_text = content_streams(&out)
            .into_iter()
            .filter(|id| ops(&out, *id).iter().any(|o| text.contains(&o.as_slice())))
            .count();
        // `annot-shared`: the `/D` appearance, outside print, stays text (R1).
        let kept = usize::from(*name == "annot-shared");
        assert_eq!(with_text, kept, "{name}: streams with text");
        if *name == "annot-shared" {
            assert!(font_objects(&out) > 0);
        } else {
            assert_eq!(font_objects(&out), 0, "{name}: fonts");
            assert!(report.fonts_remain.is_empty(), "{name}");
        }
        // The output has nothing unreachable from the input (the pages of the other cases).
        assert!(live(&src).len() > reachable(&src).len(), "{name}: input");
        assert_eq!(live(&out).len(), reachable(&out).len(), "{name}: output");
        assert_eq!(report.reachable as usize, reachable(&out).len(), "{name}");
    }
}

/// Content of the first page of the output.
fn page_data(doc: &Document, n: usize) -> Vec<u8> {
    let page = dict(doc, doc.page(n).unwrap().unwrap().id().unwrap());
    data(doc, page.get(b"Contents").unwrap().as_ref_id().unwrap())
}

fn count(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

/// (v): a form per glyph, by the number of keys; a repeated glyph is a `Do` of the same form.
#[test]
fn one_form_per_glyph() {
    let (_, out, report) = translate("fill");
    // 'AAB AAB': A, B; a space gives nothing.
    assert_eq!(report.forms, 2);
    let content = page_data(&out, 1);
    assert_eq!(count(&content, b"/TP1 Do"), 4);
    assert_eq!(count(&content, b"/TP2 Do"), 2);
    let (_, _, report) = translate("fill-twice");
    assert_eq!(report.forms, 1);
}

/// (v) `shared-res`: the shared indirect dictionary stayed one object, the pages have no
/// `/Resources` of their own, it has no `/Font`, one form name.
#[test]
fn shared_resources_stay_shared() {
    let (src, out, _) = translate("shared-res");
    let res = |doc: &Document, n: usize| {
        let page = dict(doc, doc.page(n).unwrap().unwrap().id().unwrap());
        page.get(b"Resources").unwrap().as_ref_id().unwrap()
    };
    assert_eq!(res(&out, 1), res(&out, 2));
    assert_eq!(res(&out, 1), res(&src, 1));
    let shared = dict(&out, res(&out, 1));
    assert!(!shared.contains_key(b"Font"));
    let Some(Object::Dict(x)) = shared.get(b"XObject") else {
        panic!("no /XObject");
    };
    assert_eq!(x.len(), 2, "A and B");
    assert_eq!(page_data(&out, 1), page_data(&out, 2));
}

/// (v) `inherited-res`: the edit is in the `/Pages` node, the page has no `/Resources`.
#[test]
fn inherited_resources_edited_in_node() {
    let (_, out, _) = translate("inherited-res");
    let page = dict(&out, out.page(1).unwrap().unwrap().id().unwrap());
    assert!(!page.contains_key(b"Resources"));
    let node = dict(&out, page.get(b"Parent").unwrap().as_ref_id().unwrap());
    let Some(Object::Dict(res)) = node.get(b"Resources") else {
        panic!("no /Resources in the node");
    };
    assert!(!res.contains_key(b"Font"));
    assert!(res.contains_key(b"XObject"));
}

/// (v) `annot-shared`: the `/D` appearance, outside print, stayed text, its font is named in
/// `Report` with a reason, the dictionary of the shared resources of the widget kept `/Font`.
#[test]
fn appearance_outside_print_keeps_its_font() {
    let (_, out, report) = translate("annot-shared");
    assert_eq!(report.kept_appearances, 1);
    assert!(report.warnings.iter().any(|w| w.code == codes::KEPT));
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == codes::FONTS_REMAIN)
    );
    assert_eq!(
        report.fonts_remain,
        vec![(
            "AAAAAA+LiberationSans".to_string(),
            "annotation appearance outside printing"
        )]
    );
    let widget = out
        .page(1)
        .unwrap()
        .unwrap()
        .id()
        .map(|id| dict(&out, id))
        .and_then(|p| p.get(b"Annots").cloned())
        .and_then(|a| match a {
            Object::Array(a) => a.first().and_then(Object::as_ref_id),
            _ => None,
        })
        .unwrap();
    let Some(Object::Dict(ap)) = dict(&out, widget).get(b"AP").cloned() else {
        panic!("no /AP");
    };
    let n = ap.get(b"N").unwrap().as_ref_id().unwrap();
    let d = ap.get(b"D").unwrap().as_ref_id().unwrap();
    assert!(!ops(&out, n).iter().any(|o| o == b"BT"), "/N is translated");
    assert!(ops(&out, d).iter().any(|o| o == b"BT"), "/D is untouched");
    let shared = dict(
        &out,
        dict(&out, d)
            .get(b"Resources")
            .unwrap()
            .as_ref_id()
            .unwrap(),
    );
    assert!(
        shared.contains_key(b"Font"),
        "/Font of an unexecuted holder"
    );
}

/// (v) pattern fill and a stream without `/Resources` of its own: a path in place, no forms.
#[test]
fn pattern_fill_is_path_in_place() {
    let (_, out, report) = translate("pattern");
    assert_eq!(report.forms, 0);
    assert!(report.in_place > 0);
    let content = page_data(&out, 1);
    assert_eq!(count(&content, b" Do"), 0);
    assert_eq!(
        count(&content, b"h\nf\n"),
        2,
        "a path in place per glyph (A, B)"
    );
    // Text in a pattern cell with its own resources gives glyph forms.
    let (_, _, report) = translate("pattern-cell");
    assert!(report.forms > 0);
}

/// Text state (Tw, Tc, TL) at the last operator of each stream of the page.
fn last_text_state(doc: &Document) -> Vec<(f64, f64, f64)> {
    struct Last(Vec<(f64, f64, f64)>);
    impl ifpdf_content::Sink for Last {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn operator(&mut self, op: &ifpdf_content::Operator<'_>) -> ifpdf_content::Flow {
            let t = &op.state.text;
            if let Some(last) = self.0.last_mut() {
                *last = (t.word_spacing, t.char_spacing, t.leading);
            }
            ifpdf_content::Flow::Continue
        }
    }
    let interpreter = ifpdf_content::Interpreter::new(doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let mut out = Vec::new();
    for n in 1..=doc.page_count() {
        let mut last = Last(vec![(0.0, 0.0, 0.0)]);
        interpreter
            .run(&doc.page(n).unwrap().unwrap(), &mut last)
            .unwrap();
        out.extend(last.0);
    }
    out
}

/// (v): after `"` and `TD` the state of `Tw`, `Tc`, `TL` in the output is as in the input.
#[test]
fn text_state_after_objects_is_kept() {
    for name in ["quote", "td-tl"] {
        let (src, out, _) = translate(name);
        let (a, b) = (last_text_state(&src), last_text_state(&out));
        assert_eq!(a, b, "{name}");
        assert_ne!(a, vec![(0.0, 0.0, 0.0)], "{name}: the check is not empty");
    }
}

/// (v): objects that the edit did not touch are the same values; the changed ones are only the
/// rewritten streams, the resource holders, the new and the freed ones.
#[test]
fn untouched_objects_are_the_same() {
    for name in [
        "fill",
        "form",
        "shared-res",
        "inherited-res",
        "annot",
        "stroke-tz",
        "clip-ctx",
        "pattern-tr6",
        "t3",
        "t3-stencil",
        "mixed",
    ] {
        let src = only("cases.pdf", name);
        let mut doc = only("cases.pdf", name);
        run(&mut doc, &plan(), &Limits::default()).unwrap();
        let out = open(&saved(&doc));
        let before = live(&src);
        let streams: Vec<ObjId> = content_streams(&src);
        // New indirect `/Resources` of a Type 3 form (the direct dictionary of the font).
        //
        let form_res: Vec<ObjId> = live(&out)
            .into_iter()
            .filter(|id| !before.contains(id))
            .filter_map(|id| dict(&out, id).get(b"Resources")?.as_ref_id())
            .collect();
        for id in live(&out) {
            if !before.contains(&id) {
                if form_res.contains(&id) {
                    continue;
                }
                // New is a glyph form.
                let d = dict(&out, id);
                assert_eq!(
                    d.get(b"Subtype").and_then(Object::as_name),
                    Some(&b"Form"[..])
                );
                continue;
            }
            let (a, b) = (src.get(id).unwrap().unwrap(), out.get(id).unwrap().unwrap());
            if a.body == b.body {
                continue;
            }
            let d = dict(&src, id);
            // A holder of a resource dictionary or the resource dictionary itself.
            let holder = [
                &b"Resources"[..],
                b"XObject",
                b"Font",
                b"ExtGState",
                b"Pattern",
            ]
            .iter()
            .any(|k| d.contains_key(k));
            assert!(
                streams.contains(&id) || holder,
                "{name}: changed {id:?}: {:?}",
                dict(&src, id)
            );
        }
    }
}

/// Context: a form at different `Tz` is a refusal, the document stays as it was; at an equal state,
/// one edit; `pattern-ctx` (CTM 1× and 2×) is one edit, not a refusal.
#[test]
fn context_mismatch_is_refused() {
    let mut doc = only("cases.pdf", "tz-ctx");
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::CONTEXT, "{e}");
    assert_eq!(saved(&doc), before);
    for name in ["form", "pattern-ctx"] {
        let (_, out, _) = translate(name);
        let page = dict(&out, out.page(1).unwrap().unwrap().id().unwrap());
        let Some(Object::Dict(res)) = page.get(b"Resources") else {
            panic!("{name}: no /Resources");
        };
        let Some(Object::Dict(x)) = res.get(b"XObject") else {
            panic!("{name}: no /XObject");
        };
        let form = x.iter().next().unwrap().1.as_ref_id().unwrap();
        let names = ops(&out, form);
        assert!(!names.iter().any(|o| o == b"BT"), "{name}");
    }
}

fn refused(name: &str, plan: &TextPaths) -> ifpdf_text_paths::Error {
    let mut doc = only("cases.pdf", name);
    let before = saved(&doc);
    let e = run(&mut doc, plan, &Limits::default()).unwrap_err();
    assert_eq!(saved(&doc), before, "{name}: the document is as it was");
    e
}

/// Refusals of P1: one stream in two contexts, invisible and unembedded without a choice.
#[test]
fn refusals_keep_document() {
    let e = refused("tr-ctx", &plan());
    assert_eq!(e.code, codes::CONTEXT, "{e}");
    let e = refused("invisible", &TextPaths::default());
    assert_eq!(e.code, codes::INVISIBLE);
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    let mut doc = open(&bytes);
    let e = run(&mut doc, &TextPaths::default(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::UNEMBEDDED);
    assert_eq!(saved(&doc), saved(&open(&bytes)));
}

/// `TK` set by `gs` inside a text object is ignored, so the inner `gs` may leave the text
/// object; `TK` still counts at `BT` of the next one.
#[test]
fn tk_inside_text_object_is_ignored() {
    let a: &[u8] = b"BT /F1 60 Tf /AF gs 1 0 0 rg 10 100 Td (AB) Tj ET";
    let second: &[u8] = b" BT /F1 60 Tf -20 Tc 10 40 Td (AB) Tj ET";
    // (a) No overlap: translated; the output keeps `/AF gs`, plates as the source.
    let mut src = only("cases.pdf", "alpha-notk");
    set_content(&mut src, a);
    let src = open(&saved(&src));
    let (out, _) = translated_content("alpha-notk", a);
    assert_eq!(count(&page_data(&out, 1), b"/AF gs"), 1, "(a) keeps /AF gs");
    let w = worst(&src, &out);
    assert!(w.0 <= E72 && w.1 <= E300, "(a) {w:?}");
    // (b) The inner `TK false` does not act after ET: the second object is a knockout
    // group with overlapping glyphs.
    let b = [a, second].concat();
    let (_, report) = translated_content("alpha-notk", &b);
    assert_eq!(report.knockout_groups, 1, "(b)");
    // (c) `/AF gs` before the first BT: `TK` false at both BT, translated.
    let c = [b"/AF gs ".as_slice(), &b].concat();
    let mut doc = only("cases.pdf", "alpha-notk");
    set_content(&mut doc, &c);
    let report = run(&mut doc, &plan(), &Limits::default()).expect("(c) translated");
    assert_eq!(report.knockout_groups, 0, "(c)");
}

/// Edit of the object `id` in one transaction.
fn edit(doc: &mut Document, id: ObjId, f: impl FnOnce(&mut ifpdf_model::Dict)) {
    doc.batch(|b| {
        b.edit(id, |put| {
            match put {
                Put::Object(Object::Dict(d)) => f(d),
                Put::Stream { dict, .. } => f(dict),
                Put::Object(_) => {}
            }
            Ok(())
        })
    })
    .unwrap();
}

/// New content of the first page (a stream in place of the previous one).
pub fn set_content(doc: &mut Document, content: &[u8]) {
    let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let id = page.get(b"Contents").unwrap().as_ref_id().unwrap();
    let content = content.to_vec();
    doc.batch(|b| {
        b.put(
            id,
            Put::Stream {
                dict: ifpdf_model::Dict::default(),
                data: StreamData::Plain(ifpdf_model::Bytes::from(content)),
            },
        )
    })
    .unwrap();
}

/// `/F1` of the resources of page 1.
fn f1(doc: &Document) -> Object {
    page_font(doc, "F1")
}

/// The font `key` of the resources of page 1.
fn page_font(doc: &Document, key: &str) -> Object {
    let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        panic!()
    };
    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
        panic!()
    };
    fonts.get(key.as_bytes()).cloned().unwrap()
}

fn put(doc: &mut Document, value: ifpdf_model::Dict) -> Object {
    let id = doc.batch(|b| b.add(Put::Object(Object::Dict(value))));
    Object::Ref(id.unwrap())
}

/// `/Font` of an ExtGState (Table 57): its text converts, and the key goes from the file with the
/// font, unless it does not load or a holder that stays needs it.
#[test]
fn extgstate_font_is_translated() {
    let warned = |r: &Report| r.warnings.iter().any(|w| w.code == codes::FONTS_REMAIN);
    // The ExtGState `/G` of page 1 of the output.
    let left = |doc: &Document| {
        let of = |o: &Object| match o {
            Object::Ref(id) => dict(doc, *id),
            Object::Dict(d) => d.clone(),
            o => panic!("{o:?}"),
        };
        let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
        let states = of(of(page.get(b"Resources").unwrap())
            .get(b"ExtGState")
            .unwrap());
        of(states.get(b"G").unwrap())
    };
    // The renderer strokes text unlike its outline, so two outputs are compared.
    let mut twin = only("cases.pdf", "fill");
    set_content(&mut twin, b"/F1 24 Tf 3 w BT 1 Tr 10 100 Td (AB) Tj ET");
    let (twin, _) = translated(twin);
    assert!(support::ink(&twin, 1, 72) > 0);
    for (entry, category) in [(false, false), (true, false), (false, true), (true, true)] {
        let what = format!("entry referenced {entry}, category referenced {category}");
        let mut doc = only("cases.pdf", "fill");
        let font = Object::Array(vec![f1(&doc), Object::Int(24)]);
        let mut value = Object::Dict(dict_of(&[("Font", font), ("LW", Object::Int(3))]));
        if let (true, Object::Dict(d)) = (entry, value.clone()) {
            value = put(&mut doc, d);
        }
        if category {
            let states = put(&mut doc, dict_of(&[("G", value)]));
            let page = doc.page(1).unwrap().unwrap().id().unwrap();
            edit(&mut doc, page, |p| {
                let Some(Object::Dict(mut res)) = p.get(b"Resources").cloned() else {
                    panic!()
                };
                res.insert(Name::new("ExtGState"), states);
                p.insert(Name::new("Resources"), Object::Dict(res));
            });
        } else {
            page_res(&mut doc, "ExtGState", "G", value);
        }
        set_content(&mut doc, b"/G gs BT 1 Tr 10 100 Td (AB) Tj ET");
        let (out, report) = translated(doc);
        assert_eq!(edge(&twin, 1, &out, 1, 72), (0, 0), "{what}");
        assert_eq!(font_objects(&out), 0, "{what}");
        assert!(!warned(&report), "{what}: {:?}", report.warnings);
        assert_eq!(
            left(&out),
            dict_of(&[("LW", Object::Int(3))]),
            "{what}: /LW stays"
        );
    }
    // A font written in the array itself: the interpreter takes it, so its file goes as well.
    let mut doc = only("cases.pdf", "fill");
    let written = dict(&doc, f1(&doc).as_ref_id().unwrap());
    let font = Object::Array(vec![Object::Dict(written), Object::Int(24)]);
    state(&mut doc, "G", &[("Font", font), ("LW", Object::Int(3))]);
    set_content(&mut doc, b"/G gs BT 1 Tr 10 100 Td (AB) Tj ET");
    let (out, _) = translated(doc);
    assert_eq!(edge(&twin, 1, &out, 1, 72), (0, 0), "a direct font");
    assert_eq!(font_objects(&out), 0, "a direct font");
    assert_eq!(
        left(&out),
        dict_of(&[("LW", Object::Int(3))]),
        "a direct font"
    );
    // The direct `/Resources` of a Type 3 font are copied into an object of their own.
    let show: &[u8] = b"/G gs BT /T9 40 Tf 10 100 Td (a) Tj ET";
    let glyph: &[u8] = b"1000 0 d0 /O gs 0 0 600 600 re f";
    let mut doc = only("cases.pdf", "fill");
    let font = Object::Array(vec![f1(&doc), Object::Int(24)]);
    let own = dict_of(&[("Font", font.clone())]);
    let res = res_with("ExtGState", "O", Object::Dict(own));
    t3_font(&mut doc, &[("a", glyph)], &["a"], FM, Some(res));
    set_content(&mut doc, b"BT /T9 40 Tf 10 100 Td (a) Tj ET");
    let (_, report) = equal(doc, "the resources of a Type 3 font");
    assert!(!warned(&report), "{:?}", report.warnings);
    // At a `/Font` that does not load the keys behind it have no effect: it stays, beside an
    // ExtGState whose font does load.
    let square: &[u8] = b"1000 0 d0 0 0 600 600 re f";
    let missing = Object::Array(vec![Object::Ref(ObjId::new(99_999, 0)), Object::Int(40)]);
    let bad = [("Font", missing), ("ca", real(0.5))];
    let content = [b"q /H gs Q 0.5 g ", show].concat();
    let mut doc = t3_page(&[square], Default::default(), &content);
    let state_g = put(&mut doc, dict_of(&bad));
    page_res(&mut doc, "ExtGState", "G", state_g);
    let loads = Object::Array(vec![page_font(&doc, "T9"), Object::Int(24)]);
    state(&mut doc, "H", &[("Font", loads)]);
    let (out, _) = equal(doc, "a missing font");
    assert_eq!(left(&out), dict_of(&bad), "a missing font");
    // An ExtGState that a holder of remaining text uses as well stays, with the reason of the holder.
    for (place, why) in [
        ("AP", "annotation appearance outside printing"),
        ("DR", "/AcroForm /DR"),
    ] {
        let mut doc = only("cases.pdf", "fill");
        let shared = dict_of(&[("Font", Object::Array(vec![f1(&doc), Object::Int(24)]))]);
        let value = put(&mut doc, shared.clone());
        page_res(&mut doc, "ExtGState", "G", value.clone());
        set_content(&mut doc, b"/G gs BT 10 100 Td (AB) Tj ET");
        let res = res_with("ExtGState", "G", value);
        if place == "AP" {
            let down = put_form(&mut doc, 20, res, b"/G gs BT (A) Tj ET");
            let square = [0, 0, 20, 20].map(Object::Int).to_vec();
            let annotation = put(
                &mut doc,
                dict_of(&[
                    ("Type", name("Annot")),
                    ("Subtype", name("Square")),
                    ("Rect", Object::Array(square)),
                    ("AP", Object::Dict(dict_of(&[("D", Object::Ref(down))]))),
                ]),
            );
            let page = doc.page(1).unwrap().unwrap().id().unwrap();
            edit(&mut doc, page, |p| {
                p.insert(Name::new("Annots"), Object::Array(vec![annotation]));
            });
        } else {
            let form = [
                ("Fields", Object::Array(Vec::new())),
                ("DR", Object::Dict(res)),
            ];
            support::edit_catalog(&mut doc, |c| {
                c.insert(Name::new("AcroForm"), Object::Dict(dict_of(&form)));
            });
        }
        let (out, report) = translated(doc);
        assert_eq!(left(&out), shared, "{place}");
        let reasons: Vec<&str> = report.fonts_remain.iter().map(|f| f.1).collect();
        assert_eq!(reasons, [why], "{place}");
    }
    // Table 57 asks for a reference; the form of a Type 3 glyph is named by the object of its font.
    let mut doc = t3_page(
        &[square],
        Default::default(),
        b"/G gs BT 10 100 Td (a) Tj ET",
    );
    let t9 = dict(&doc, page_font(&doc, "T9").as_ref_id().unwrap());
    let direct = Object::Array(vec![Object::Dict(t9), Object::Int(40)]);
    state(&mut doc, "G", &[("Font", direct)]);
    refuses(doc, codes::NOT_READY, "ExtGState", "a direct Type 3 font");
}

fn name(s: &str) -> Object {
    Object::Name(Name::new(s))
}

/// Repair in an outer text object after a mask with text: `gs` with `/SMask` inside `BT` executes
/// the mask group with its own `BT … ET` (a nested region), `0 0 m` after it is inside the outer
/// object: the refusal `transform.text_repair` (`enter`/`leave` keep the open object of the
/// caller).
#[test]
fn repair_after_mask_with_text_is_refused() {
    let mut doc = only("cases.pdf", "fill");
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    let res = {
        let p = dict(&doc, page);
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        res.clone()
    };
    let group = doc
        .batch(|b| {
            let mut g = ifpdf_model::Dict::default();
            g.insert(Name::new("S"), name("Transparency"));
            g.insert(Name::new("CS"), name("DeviceGray"));
            let mut d = ifpdf_model::Dict::default();
            d.insert(Name::new("Type"), name("XObject"));
            d.insert(Name::new("Subtype"), name("Form"));
            d.insert(
                Name::new("BBox"),
                Object::Array([0, 0, 200, 200].map(Object::Int).to_vec()),
            );
            d.insert(Name::new("Group"), Object::Dict(g));
            d.insert(Name::new("Resources"), Object::Dict(res.clone()));
            b.add(Put::Stream {
                dict: d,
                data: StreamData::Plain(ifpdf_model::Bytes::from(
                    b"1 g BT /F1 24 Tf 10 100 Td (A) Tj ET".to_vec(),
                )),
            })
        })
        .unwrap();
    let gs = doc
        .batch(|b| {
            let mut m = ifpdf_model::Dict::default();
            m.insert(Name::new("S"), name("Luminosity"));
            m.insert(Name::new("G"), Object::Ref(group));
            let mut d = ifpdf_model::Dict::default();
            d.insert(Name::new("SMask"), Object::Dict(m));
            b.add(Put::Object(Object::Dict(d)))
        })
        .unwrap();
    edit(&mut doc, page, |p| {
        let mut res = res.clone();
        let mut g = ifpdf_model::Dict::default();
        g.insert(Name::new("GSm"), Object::Ref(gs));
        res.insert(Name::new("ExtGState"), Object::Dict(g));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
    set_content(&mut doc, b"BT /F1 24 Tf 10 100 Td /GSm gs 0 0 m (A) Tj ET");
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::REPAIR, "{e}");
    assert_eq!(saved(&doc), before);
}

/// A page calls a form `/X1` with its own `/Resources` (`resources`) and `content`; `/F1` is in
/// the page resources.
fn form_page(resources: ifpdf_model::Dict, content: &[u8]) -> Document {
    let mut doc = only("cases.pdf", "fill");
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    let res = {
        let p = dict(&doc, page);
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        res.clone()
    };
    let form = doc
        .batch(|b| {
            let mut d = ifpdf_model::Dict::default();
            d.insert(Name::new("Type"), name("XObject"));
            d.insert(Name::new("Subtype"), name("Form"));
            d.insert(
                Name::new("BBox"),
                Object::Array([0, 0, 200, 200].map(Object::Int).to_vec()),
            );
            d.insert(Name::new("Resources"), Object::Dict(resources));
            b.add(Put::Stream {
                dict: d,
                data: StreamData::Plain(ifpdf_model::Bytes::from(content.to_vec())),
            })
        })
        .unwrap();
    edit(&mut doc, page, |p| {
        let mut res = res.clone();
        let mut x = ifpdf_model::Dict::default();
        x.insert(Name::new("X1"), Object::Ref(form));
        res.insert(Name::new("XObject"), Object::Dict(x));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
    set_content(&mut doc, b"/X1 Do");
    doc
}

/// (a) `/F1` missing from a form's own resources inside `BT…ET` is taken from the calling stream,
/// as gs does (K15): the page converts. (b) With `/F1` in the form's resources and a drawn kind
/// inside `BT…ET` (`/Nope gs` with the form's `/ExtGState` present, K4): refused with
/// `codes::REPAIR`. (a) catches the K15 notes refused after their move into `Outcome::repairs`;
/// (b) an exception keyed on `Outcome::drawn` or on the code, which would let the drawn kinds
/// inside a text object convert.
#[test]
fn caller_resources_inside_text_object_converts() {
    let mut empty = ifpdf_model::Dict::default();
    empty.insert(
        Name::new("ExtGState"),
        Object::Dict(ifpdf_model::Dict::default()),
    );
    let mut doc = form_page(empty.clone(), b"BT /F1 24 Tf 10 100 Td (A) Tj ET");
    run(&mut doc, &plan(), &Limits::default()).expect("K15 inside BT…ET converts");
    let mut own = empty;
    let font = {
        let probe = form_page(ifpdf_model::Dict::default(), b"");
        let page = probe.page(1).unwrap().unwrap().id().unwrap();
        let p = dict(&probe, page);
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        res.get(b"Font").cloned().expect("/Font of the page")
    };
    own.insert(Name::new("Font"), font);
    let mut doc = form_page(own, b"BT /F1 24 Tf 10 100 Td /Nope gs (A) Tj ET");
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::REPAIR, "{e}");
    assert!(e.text.contains("/Nope"), "{e}");
    assert_eq!(saved(&doc), before);
}

/// Invisible text of an unembedded font is removed both without the `unembedded` choice and without
/// a substitution warning: mode 3 is decided before the embedding check.
#[test]
fn invisible_unembedded_is_dropped_without_choice() {
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    for unembedded in [None, Some(Unembedded::Substitute)] {
        let mut doc = open(&bytes);
        set_content(&mut doc, b"BT /H 24 Tf 3 Tr 10 100 Td (AB) Tj ET");
        let plan = TextPaths {
            invisible: Some(Invisible::Drop),
            unembedded,
            modified: None,
        };
        let report = run(&mut doc, &plan, &Limits::default()).unwrap();
        assert_eq!(report.dropped, 2, "{unembedded:?}: glyphs AB");
        assert!(
            report.warnings.iter().all(|w| w.code != codes::SUBSTITUTED),
            "{unembedded:?}: {:?}",
            report.warnings
        );
    }
}

/// A degenerate glyph matrix with an invertible CTM (a degenerate `Tm`: zero and rank 1) is as a
/// degenerate CTM: the glyphs are in `degenerate`, nothing is written in their place (neither forms
/// nor paths), filled or stroked, and they open or refuse no group. A nearly flat one is written. A show at `0 Tf` and `0 Tz` does
/// not reach the pass: the interpreter skips it with a repair.
#[test]
fn degenerate_glyph_matrix_writes_nothing() {
    let written = |out: &Document, what: &str| {
        assert!(page_forms(out).is_empty(), "{what}: forms");
        let page = ops(out, page_stream(out));
        let drawn = |o: &&Vec<u8>| matches!(o.as_slice(), b"f" | b"S" | b"B" | b"Do");
        assert_eq!(page.iter().find(drawn), None, "{what}");
    };
    for (content, blank) in [
        (&b"BT /F1 24 Tf 0 0 0 0 10 100 Tm (AB) Tj ET"[..], false),
        (b"BT /F1 24 Tf 1 1 1 1 10 100 Tm (AB) Tj ET", false),
        (b"BT /F1 24 Tf 1 Tr 1 0 0 0 10 100 Tm 2 w (AB) Tj ET", true),
        (b"BT /F1 24 Tf 1 Tr 0 0 0 0 10 100 Tm 2 w (AB) Tj ET", false),
        (b"BT /F1 24 Tf 2 Tr 1 1 1 1 10 100 Tm 2 w (AB) Tj ET", false),
        // The page matrix there and back leaves a determinant that is not 0.
        (
            b"0.24 0 0 0.24 0 0 cm BT /F1 24 Tf 1 3 3 9 60 60 Tm (AB) Tj ET",
            false,
        ),
        (
            b"0.24 0 0 0.24 0 0 cm BT /F1 24 Tf 1 Tr 1 3 3 9 60 60 Tm (AB) Tj ET",
            false,
        ),
    ] {
        let mut doc = only("cases.pdf", "fill");
        set_content(&mut doc, content);
        let src = open(&saved(&doc));
        let (out, report) = translated(doc);
        let what = String::from_utf8_lossy(content);
        assert_eq!(report.degenerate, 2, "{what}: glyphs AB");
        written(&out, &what);
        if blank {
            assert_eq!(support::ink(&src, 1, 72), 0, "{what}: source");
            assert_eq!(support::ink(&out, 1, 72), 0, "{what}: output");
        }
    }
    // Nearly flat: it has an inverse, and a pixel its path meets is painted however small the part
    // (ISO 32000-2, 10.7.4).
    let thin = b"BT /F1 24 Tf 1 0 0 0.00001 10 100 Tm (AB) Tj ET";
    let (out, report) = translated_content("fill", thin);
    assert_eq!(report.degenerate, 0, "nearly flat");
    assert!(!page_forms(&out).is_empty(), "nearly flat: forms");
    let (out, report) = translated(t3_page(
        &[b"1000 0 d0 0 0 600 600 re f"],
        Default::default(),
        b"0.24 0 0 0.24 0 0 cm BT /T9 24 Tf 1 3 3 9 60 60 Tm (a) Tj ET",
    ));
    assert_eq!(report.degenerate, 1, "Type 3");
    written(&out, "Type 3");
    // In a clipping mode it is counted once, and the clip is that of the other glyph.
    let first = "BT /F1 24 Tf 6 Tr 10 100 Td (A) Tj";
    let (one, _) = translated_content("fill", format!("{first} ET").as_bytes());
    let two = format!("{first} 1 0 0 0 30 100 Tm (A) Tj ET");
    let (out, report) = translated_content("fill", two.as_bytes());
    assert_eq!(report.degenerate, 1, "{two}");
    // A removed show leaves blanks.
    let clip = |doc: &Document| clip_path(&page_data(doc, 1)).trim_ascii().to_vec();
    assert_eq!(clip(&out), clip(&one), "{two}");
    assert_eq!(count(&page_data(&out, 1), b"S\n"), 0, "{two}");
    // `ca` unlike `CA`, and its stroke would overlap that of the first glyph.
    let mut doc = only("cases.pdf", "fill");
    add_ca(&mut doc, 1.0);
    set_content(
        &mut doc,
        b"/CA5 gs BT /F1 24 Tf 1 Tr 20 w 1 M 1 j 10 100 Td (A) Tj 1 0 0 0 30 100 Tm (A) Tj ET",
    );
    let (_, report) = translated(doc);
    assert_eq!(report.knockout_groups, 0, "a group for one glyph");
}

/// An unembedded `Symbol` is substituted (PDFE Symbol, Type 1): text in outlines; the translation
/// passes, no text shows are left on the page.
#[test]
fn symbol_without_program_is_substituted() {
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    let mut doc = open(&bytes);
    edit(&mut doc, ObjId::new(5, 0), |d| {
        d.insert(Name::new("BaseFont"), Object::Name(Name::new("Symbol")));
        d.remove(b"Encoding");
    });
    let (out, report) = translated(doc);
    assert!(report.shows > 0, "text shows");
    assert_eq!(count(&page_data(&out, 1), b"Tj"), 0);
}

/// Limit of the 'after' walk: without a limit N = `Report::reachable`; on a fresh document
/// `reachable` = N − 1 gives `transform.limit`, the document stays as it was (one transaction). A
/// limit of 1 holder gives `transform.limit`, the document stays as it was.
#[test]
fn reachable_and_holders_limits() {
    let (_, _, report) = translate("fill");
    let n = report.reachable as usize;
    assert!(n > 1);
    let mut doc = only("cases.pdf", "fill");
    let before = saved(&doc);
    let limits = Limits {
        reachable: n - 1,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert_eq!(saved(&doc), before);
    let limits = Limits {
        holders: 1,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert_eq!(saved(&doc), before);
}

/// No interference: a document without text, with an unreachable object, gives a `Report` of zeros,
/// the writing is byte for byte equal to the writing without `run`.
#[test]
fn no_text_leaves_document_untouched() {
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    let mut doc = open(&bytes);
    set_content(&mut doc, b"0 0 1 rg 10 10 50 50 re f");
    doc.batch(|b| b.add(Put::Object(Object::Int(7)))).unwrap();
    let before = saved(&doc);
    let report = run(&mut doc, &TextPaths::default(), &Limits::default()).unwrap();
    assert_eq!(report, Report::default());
    assert_eq!(saved(&doc), before);
    assert!(live(&open(&before)).len() > reachable(&open(&before)).len());
}

/// Cases of P1 that are translated: (a) and structure (patterns, `TD`).
fn translatable() -> Vec<&'static str> {
    PLATES
        .iter()
        .copied()
        .chain(["pattern", "pattern-cell", "pattern-ctx", "td-tl"])
        .chain(
            PLATES_P2
                .iter()
                .copied()
                .filter(|n| !matches!(*n, "pattern" | "pattern-cell" | "pattern-ctx")),
        )
        .chain(["dots"])
        .chain(PLATES_P3)
        .chain(["t3-d1image", "t3-d1out", "t3-clip-mixed"])
        .collect()
}

/// Variable of the child process: the path where to write the output.
const CHILD: &str = "PDFE_TEXT_PATHS_DETERMINISM_OUT";

/// Determinism (principle 5): all translated cases of P1 as one document in two processes give
/// equal bytes of the writing. The child process is this same test with [`CHILD`].
#[test]
fn two_processes_write_same_bytes() {
    if let Some(path) = std::env::var_os(CHILD) {
        let mut doc = only_many("cases.pdf", &translatable());
        run(&mut doc, &plan(), &Limits::default()).unwrap();
        std::fs::write(path, saved(&doc)).unwrap();
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let dir = std::env::temp_dir();
    let outs: Vec<std::path::PathBuf> = (0..2)
        .map(|i| dir.join(format!("pdfe-text-paths-{}-{i}.pdf", std::process::id())))
        .collect();
    for path in &outs {
        let status = std::process::Command::new(&exe)
            .args([
                "two_processes_write_same_bytes",
                "--exact",
                "--test-threads",
                "1",
            ])
            .env(CHILD, path)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "child process: {status}");
    }
    let (a, b) = (
        std::fs::read(&outs[0]).unwrap(),
        std::fs::read(&outs[1]).unwrap(),
    );
    for path in &outs {
        let _ = std::fs::remove_file(path);
    }
    // The check is not empty: the translation changed something.
    assert!(a != saved(&only_many("cases.pdf", &translatable())));
    assert!(a == b, "the bytes of the two processes differ");
}

/// Bomb: 10⁶ glyphs in one show at a collection memory limit of 16 MiB (replacement pieces: 64 MB)
/// gives `transform.limit`, the document stays as it was. The collection memory is counted along
/// the show: the collection limit (≈ 2.6 · 10⁵ pieces) fires before the interpreter glyph limit (5
/// · 10⁵), and not after the whole show.
#[test]
fn million_glyphs_in_one_show_hit_memory_limit() {
    let mut doc = only("cases.pdf", "fill");
    let mut content = b"BT /F1 1 Tf 0 0 Td (".to_vec();
    content.extend(std::iter::repeat_n(b'A', 1_000_000));
    content.extend_from_slice(b") Tj ET");
    set_content(&mut doc, &content);
    let before = saved(&doc);
    let limits = Limits {
        memory: 1 << 24,
        content: ifpdf_content::Limits {
            glyphs: 500_000,
            ..ifpdf_content::Limits::default()
        },
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("memory"), "{e}");
    assert_eq!(saved(&doc), before);
}

/// Bomb: 10⁵ calls of a form with text. Without a limit, one edit of the form, the glyph forms by
/// keys (the replacement does not depend on the call, R8); an interpreter glyph limit below the
/// shown ones (3 · 10⁵) gives `transform.limit`, the document stays as it was.
#[test]
fn form_called_100k_times() {
    let bomb = || {
        let mut doc = only("cases.pdf", "form");
        set_content(&mut doc, &b"/X Do\n".repeat(100_000));
        doc
    };
    let mut doc = bomb();
    let report = run(&mut doc, &plan(), &Limits::default()).unwrap();
    assert_eq!(report.shows, 100_000);
    assert_eq!(report.forms, 2, "A and B");
    let mut doc = bomb();
    let before = saved(&doc);
    let limits = Limits {
        content: ifpdf_content::Limits {
            glyphs: 100_000,
            ..ifpdf_content::Limits::default()
        },
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert_eq!(saved(&doc), before);
}

/// An outline at the segment limit: the segments of the `fill` S are by the path operators of the
/// glyph forms (`m`, `l`, `c`, `h`, one per segment); a limit of S is a translation, S − 1 gives
/// `transform.limit`, the document stays as it was.
#[test]
fn segments_limit_is_exact() {
    let (_, out, _) = translate("fill");
    let segments: usize = live(&out)
        .into_iter()
        .filter(|id| match &out.get(*id).unwrap().unwrap().body {
            ifpdf_model::Body::Stream(s) => {
                s.dict.get(b"Subtype").and_then(Object::as_name) == Some(&b"Form"[..])
            }
            _ => false,
        })
        .map(|id| {
            ops(&out, id)
                .iter()
                .filter(|o| matches!(o.as_slice(), b"m" | b"l" | b"c" | b"h"))
                .count()
        })
        .sum();
    assert!(segments > 2, "{segments}");
    let at = |limit: usize| {
        let mut doc = only("cases.pdf", "fill");
        let before = saved(&doc);
        let limits = Limits {
            segments: limit,
            ..Limits::default()
        };
        let r = run(&mut doc, &plan(), &limits);
        (r, saved(&doc) == before)
    };
    assert!(at(segments).0.is_ok());
    let (r, same) = at(segments - 1);
    let e = r.unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("segments"), "{e}");
    assert!(same, "the document is as it was");
}

/// Program `/F1` of the first page is `dots.ttf` (`ifpdf-font/tests/fixtures`): the glyph 'A' is 4
/// 000 point outlines, no segments.
fn dots_font(doc: &mut Document) {
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    let p = dict(doc, page);
    let Some(Object::Dict(res)) = p.get(b"Resources") else {
        panic!()
    };
    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
        panic!()
    };
    let f1 = fonts.get(b"F1").and_then(Object::as_ref_id).unwrap();
    let fd = dict(doc, f1)
        .get(b"FontDescriptor")
        .and_then(Object::as_ref_id)
        .unwrap();
    let ff2 = dict(doc, fd)
        .get(b"FontFile2")
        .and_then(Object::as_ref_id)
        .unwrap();
    let path = format!(
        "{}/../ifpdf-font/tests/fixtures/dots.ttf",
        env!("CARGO_MANIFEST_DIR")
    );
    let bytes = std::fs::read(path).unwrap();
    doc.batch(|b| {
        b.put(
            ff2,
            Put::Stream {
                dict: ifpdf_model::Dict::default(),
                data: StreamData::Plain(ifpdf_model::Bytes::from(bytes)),
            },
        )
    })
    .unwrap();
}

/// Outline points are within the segment limit: the 'A' of `dots.ttf` has 4 000 point outlines
/// and not a single segment; a limit of 4 000 is a translation, 3 999 gives `transform.limit`,
/// the document stays as it was (a fill of points writes nothing, but the outline in the cache
/// holds them).
#[test]
fn segments_limit_counts_points() {
    let at = |limit: usize| {
        let mut doc = only("cases.pdf", "fill");
        dots_font(&mut doc);
        set_content(&mut doc, b"BT /F1 24 Tf 10 100 Td (A) Tj ET");
        let before = saved(&doc);
        let limits = Limits {
            segments: limit,
            ..Limits::default()
        };
        let r = run(&mut doc, &plan(), &limits);
        (r, saved(&doc) == before)
    };
    assert!(at(4_000).0.is_ok());
    let (r, same) = at(3_999);
    let e = r.unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("segments"), "{e}");
    assert!(same, "the document is as it was");
}

// ------------------------------------------------------------------------- Part 2

/// Cases (a) of P2 (R10); `hidden-clip7`: the layer is switched off.
const PLATES_P2: [&str; 16] = [
    "stroke-tz",
    "fillstroke",
    "clip7",
    "clip4",
    "clip5",
    "note2",
    "dash",
    "clip-spaces",
    "clip-mixed",
    "clip-cm",
    "clip-ctx",
    "pattern-tr6",
    "pattern",
    "pattern-cell",
    "pattern-ctx",
    "hidden-clip7",
];

/// (b) P2: cases where gs and the standard agree: for `stroke-tz`, `dash` gs scales the line by the
/// font size, for `fillstroke`, `pattern-tr6` one `B` per show, for `clip-spaces` it clips
/// everything, `hidden-clip7` is outside (b) (R10); `clip4` is outside (b): in P1 both the proxy
/// and gs against itself give 99.
const GS_PAIRS_P2: [&str; 6] = [
    "clip7",
    "clip5",
    "note2",
    "clip-mixed",
    "clip-cm",
    "clip-ctx",
];

/// (a) P2, the render floor: the text raster and the path raster of the same outline differ in
/// `ifpdf-render`, the translation has nothing to do with it. No threshold; correctness is by
/// structure (v) and `p2_by_standard`.
///
const RENDER_FLOOR_P2: [(&str, &str); 3] = [
    (
        "clip4",
        "the edge of a glyph fill at 4 Tr goes beyond the text clip",
    ),
    (
        "pattern",
        "the glyph mask under a tiling pattern is narrower than the outline fill",
    ),
    (
        "pattern-ctx",
        "the glyph mask under a tiling pattern is narrower than the outline fill",
    ),
];

/// (a) P2, stroke at 72 ppi: the floor is the 'source — gs output' proxy + 1, as (g) (decision 2 of
/// the second stop of P2); at 300 ppi the threshold E300.
const STROKE_72_P2: [&str; 3] = ["stroke-tz", "dash", "pattern-tr6"];

/// The 'source — gs output' proxy of the case `name` at `ppi`: the largest over the pages.
fn proxy(name: &str, src: &Document, gs: &Document, ppi: u32) -> u32 {
    let c = case(name);
    (1..=c.pages)
        .map(|p| edge(src, p, gs, c.first + p - 1, ppi).0)
        .max()
        .unwrap_or(0)
}

/// (a) P2: the plates of the source and the translation: an edge shift within the threshold or the
/// gs output.
#[test]
fn p2_plates_source_against_translation() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut far = (0, 0);
    let mut bad = Vec::new();
    for name in PLATES_P2 {
        let (src, out, _) = translate(name);
        let w = worst(&src, &out);
        if let Some((_, why)) = RENDER_FLOOR_P2.iter().find(|(n, _)| *n == name) {
            println!("{name}\tE72={}\tE300={}\trender floor: {why}", w.0, w.1);
            continue;
        }
        let f = floor_in(&GS_PAIRS_P2, name, &src, &gs);
        let mut allowed = (E72.max(f.0), E300.max(f.1));
        if STROKE_72_P2.contains(&name) {
            let p72 = proxy(name, &src, &gs, 72);
            println!("{name}\tproxy E72={p72}");
            allowed.0 = allowed.0.max(p72 + 1);
        }
        println!(
            "{name}\tE72={}\tE300={}\tgs: E72={}\tE300={}",
            w.0, w.1, f.0, f.1
        );
        if w.0 > allowed.0 || w.1 > allowed.1 {
            bad.push((name, w, allowed));
        }
        far = (far.0.max(w.0), far.1.max(w.1));
    }
    println!("largest: E72={} E300={}", far.0, far.1);
    assert!(bad.is_empty(), "wider than the threshold: {bad:?}");
}

/// (b) P2: our output against the gs output, 300 ppi.
#[test]
fn p2_plates_against_gs() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut bad = Vec::new();
    for name in GS_PAIRS_P2 {
        let (_, out, _) = translate(name);
        let c = case(name);
        for p in 1..=c.pages {
            let (e, n) = edge(&out, p, &gs, c.first + p - 1, 300);
            println!("{name}\tE={e}\tdiffering={n}");
            if e > EGS {
                bad.push((name, e));
            }
        }
    }
    assert!(bad.is_empty(), "wider than the threshold: {bad:?}");
}

/// Forms of page 1 of the output: name → stream.
fn page_forms(doc: &Document) -> Vec<(Vec<u8>, ObjId)> {
    let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        return Vec::new();
    };
    let Some(Object::Dict(x)) = res.get(b"XObject") else {
        return Vec::new();
    };
    x.iter()
        .filter_map(|(n, v)| Some((n.as_bytes().to_vec(), v.as_ref_id()?)))
        .collect()
}

/// Translation of the content `content` on a page of the case `name`.
fn translated_content(name: &str, content: &[u8]) -> (Document, Report) {
    let mut doc = only("cases.pdf", name);
    set_content(&mut doc, content);
    translated(doc)
}

/// Bytes of the clip path: from the end of the last `Q`, `f`, `S`, `B` or the start to `W n`.
fn clip_path(data: &[u8]) -> Vec<u8> {
    let w = data.windows(3).position(|x| x == b"W n").expect("W n");
    let head = &data[..w];
    let from = head
        .windows(2)
        .rposition(|x| matches!(x, b"Q\n" | b"f\n" | b"S\n" | b"B\n"))
        .map_or(0, |q| q + 2);
    head[from..].to_vec()
}

/// (v) P2: the structure of the output by cases.
#[test]
fn p2_structure() {
    // Stroke: a stroke form with `S`, the call only shifts; it has no `w`, `d` of its own.
    for name in ["stroke-tz", "dash"] {
        let (_, out, report) = translate(name);
        let page = page_data(&out, 1);
        assert_eq!(count(&page, b"q 1 0 0 1 "), 2, "{name}");
        assert_eq!(count(&page, b" Do Q"), 2, "{name}");
        let forms = page_forms(&out);
        assert_eq!(forms.len(), 2, "{name}: forms by the number of keys");
        assert_eq!(report.forms, 2, "{name}");
        for (_, id) in &forms {
            let o = ops(&out, *id);
            assert!(o.iter().any(|x| x == b"S"), "{name}");
            assert!(
                !o.iter()
                    .any(|x| matches!(x.as_slice(), b"w" | b"d" | b"B" | b"f"))
            );
            let d = dict(&out, *id);
            let Some(Object::Array(m)) = d.get(b"Matrix") else {
                panic!("{name}: /Matrix")
            };
            let m: Vec<f64> = m
                .iter()
                .map(|v| match v {
                    Object::Int(i) => *i as f64,
                    Object::Real(r) => r.value(),
                    _ => f64::NAN,
                })
                .collect();
            assert_eq!(
                m,
                [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                "{name}: /Matrix is the identity"
            );
        }
    }
    // A repeated glyph is a `Do` of the same stroke form.
    let (out, report) =
        translated_content("stroke-tz", b"BT /F1 48 Tf 2 w 1 Tr 10 100 Td (AA) Tj ET");
    assert_eq!(report.forms, 1);
    assert_eq!(count(&page_data(&out, 1), b" Do Q"), 2);
    // Fill and stroke: a `Do` of a stroke form with `B` per glyph.
    let (_, out, _) = translate("fillstroke");
    assert_eq!(count(&page_data(&out, 1), b" Do Q"), 2);
    for (_, id) in page_forms(&out) {
        assert!(ops(&out, id).iter().any(|x| x == b"B"), "fillstroke");
    }
    // Clip: nothing in the place of the show, in the place of ET the path of both glyphs and `W n`.
    let (_, out, report) = translate("clip7");
    let page7 = page_data(&out, 1);
    assert_eq!(count(&page7, b"W n"), 1);
    assert_eq!(count(&page7, b" Do"), 0);
    assert_eq!(report.clips, 1);
    let both = count(&clip_path(&page7), b"h\n");
    for (name, op) in [("clip4", &b"f"[..]), ("clip5", b"S")] {
        let (_, out, _) = translate(name);
        let page = page_data(&out, 1);
        assert_eq!(count(&page, b" Do Q"), 2, "{name}");
        assert_eq!(count(&page, b"W n"), 1, "{name}");
        assert_eq!(count(&clip_path(&page), b"h\n"), both, "{name}");
        for (_, id) in page_forms(&out) {
            assert!(ops(&out, id).iter().any(|x| x == op), "{name}");
        }
    }
    let (_, out, _) = translate("clip-spaces");
    assert_eq!(count(&page_data(&out, 1), b"W"), 0);
    // Only the glyph of mode 7 goes into the clip: the outlines are those of both glyphs less the
    // outlines of 'A'.
    let (_, out, _) = translate("clip-mixed");
    let page = page_data(&out, 1);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    let a = count(&data(&out, forms[0].1), b"h\n");
    assert_eq!(count(&clip_path(&page), b"h\n"), both - a);
    // Tiling pattern in mode 6: a path in place with `B` per glyph, the glyph outlines in the clip
    // once each, in the report only mode 6.
    let (_, out, report) = translate("pattern-tr6");
    let page = page_data(&out, 1);
    assert_eq!(count(&page, b"B\n"), 2);
    assert_eq!(count(&page, b" Do"), 0);
    assert_eq!(count(&clip_path(&page), b"h\n"), both);
    assert!(
        report.glyphs.keys().all(|(_, mode)| *mode == 6),
        "{report:?}"
    );
    // Hidden: `W n` inside `BDC … EMC`, the clips are by the number of `W n`.
    let (_, out, report) = translate("hidden-clip7");
    let page = page_data(&out, 1);
    let at = |n: &[u8]| page.windows(n.len()).position(|x| x == n).unwrap();
    assert!(at(b"BDC") < at(b"W n") && at(b"W n") < at(b"EMC"));
    assert_eq!(report.clips as usize, count(&page, b"W n"));
}

/// By the standard, differently in gs: the stroke width is in user space (`stroke-tz`: the vertical
/// width on a horizontal part of 'A' is 2 pt ± 1 pixel at 300 ppi), and fill and stroke go per
/// glyph (`fillstroke`: in the overlap the fill of the second glyph, as in a show by single glyphs,
/// not the stroke of the first, as in 'fill everything, then stroke').
#[test]
fn p2_by_standard() {
    // Thickness is by 600 ppi in pixels of 300 ppi: by the 'any part of a pixel' rule (§10.7.4) a
    // run of colourant is longer than the line by up to two raster pixels, at 600 ppi by up to one
    // pixel of 300 ppi.
    let thickness = |doc: &Document| {
        let ppi = 600;
        let plates = support::plates(doc, 1, ppi);
        let (w, h) = (plates[0].2, plates[0].3);
        let inked = |x: usize, y: usize| plates.iter().any(|p| p.1[y * w + x] != 0);
        // 'A' is up to 26 pt (the start of 'B' at 50 Tz); the middle of 'A' by colourant.
        let split = 26 * ppi as usize / 72;
        let cols: Vec<usize> = (0..split)
            .filter(|&x| (0..h).any(|y| inked(x, y)))
            .collect();
        let x = (cols[0] + cols[cols.len() - 1]) / 2;
        // The lower run of colourant in a column is the lower edge of the crossbar.
        let mut y = h - 1;
        while !inked(x, y) {
            y -= 1;
        }
        let mut run = 0;
        while y > 0 && inked(x, y) {
            run += 1;
            y -= 1;
        }
        run as f64 * 300.0 / ppi as f64
    };
    let (src, out, _) = translate("stroke-tz");
    let (ours, theirs) = (thickness(&out), thickness(&src));
    println!(
        "stroke-tz: the thickness of the output {ours:.2}, of the source {theirs:.2} (pixels of 300 ppi)"
    );
    let want = 2.0 * 300.0 / 72.0;
    assert!(
        (ours - want).abs() <= 1.0,
        "thickness {ours:.2} px, expected {want:.2}"
    );

    let (_, out, _) = translate("fillstroke");
    let style = b"BT /F1 48 Tf -15 Tc 4 w 1 0 0 rg 0 0 1 RG 10 100 Td ";
    let one_by_one = [&style[..], b"2 Tr (A) Tj (B) Tj ET"].concat();
    let all_fill_first = [&style[..], b"0 Tr (AB) Tj ET ", style, b"1 Tr (AB) Tj ET"].concat();
    let mut a = only("cases.pdf", "fillstroke");
    set_content(&mut a, &one_by_one);
    let mut b = only("cases.pdf", "fillstroke");
    set_content(&mut b, &all_fill_first);
    // Where the order changes a sample (the 'per glyph' and 'all at once' renders differ), the
    // output agrees with 'per glyph'.
    let (p, q, r) = (
        support::plates(&out, 1, 300),
        support::plates(&a, 1, 300),
        support::plates(&b, 1, 300),
    );
    let (mut like_one, mut like_all) = (0usize, 0usize);
    for ((o, x), y) in p.iter().zip(&q).zip(&r) {
        for ((v, u), w) in o.1.iter().zip(&x.1).zip(&y.1) {
            if u.abs_diff(*w) > 64 {
                if v.abs_diff(*u) < v.abs_diff(*w) {
                    like_one += 1;
                } else {
                    like_all += 1;
                }
            }
        }
    }
    assert!(
        like_one > 100 && like_all * 10 < like_one,
        "per glyph {like_one}, all at once {like_all}"
    );
}

/// Context of P2: one edit of a form at different CTMs of the calls (tolerance R8); `tr-ctx`: the
/// mode depends on the call, `transform.text_context`.
#[test]
fn p2_context() {
    for name in ["clip-ctx", "pattern-ctx"] {
        let (_, out, _) = translate(name);
        let forms = page_forms(&out);
        assert!(!forms.is_empty(), "{name}");
        for (_, id) in forms {
            assert!(!ops(&out, id).iter().any(|o| o == b"BT"), "{name}");
        }
    }
    let e = refused("tr-ctx", &plan());
    assert_eq!(e.code, codes::CONTEXT, "{e}");
    // A shift in `/XC` on a rounding tie (x.xxx5): for calls with a different CTM the numbers of
    // the clip outlines round in different directions: the variants are equal only with a tolerance
    // (R8).
    let mut doc = only("cases.pdf", "clip-ctx");
    let (_, xc) = page_forms(&doc)
        .into_iter()
        .find(|(n, _)| n == b"XC")
        .unwrap();
    let dict = match doc.get(xc).unwrap().unwrap().body.clone() {
        ifpdf_model::Body::Stream(s) => s.dict.clone(),
        _ => panic!("XC is not a stream"),
    };
    let data = b"BT /F1 48 Tf 7 Tr 10.0005 10.0005 Td (AB) Tj ET 0 1 0 rg 0 0 200 60 re f";
    doc.batch(|b| {
        b.put(
            xc,
            Put::Stream {
                dict,
                data: StreamData::Plain(ifpdf_model::Bytes::from(data.to_vec())),
            },
        )
    })
    .unwrap();
    let (out, _) = translated(doc);
    for (_, id) in page_forms(&out) {
        assert!(!ops(&out, id).iter().any(|o| o == b"BT"), "a rounding tie");
    }
}

/// Page resources: `/ExtGState /CA5 << /CA 0.5 /ca `ca` >>`.
fn add_ca(doc: &mut Document, ca: f64) {
    state(doc, "CA5", &[("CA", real(0.5)), ("ca", real(ca))]);
}

/// Refusal of the content `content` on a page of the case `name`: the document stays as it was.
fn refused_content(
    name: &str,
    content: &[u8],
    prepare: impl FnOnce(&mut Document),
) -> ifpdf_text_paths::Error {
    let mut doc = only("cases.pdf", name);
    prepare(&mut doc);
    set_content(&mut doc, content);
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(saved(&doc), before, "{}: the document is as it was", e);
    e
}

/// Refusals of P2: the code, the reason and the place; the document stays as it was.
///
#[test]
fn p2_refusals() {
    let not_ready = |name: &str, content: &[u8], prepare: &dyn Fn(&mut Document), why: &str| {
        let e = refused_content(name, content, prepare);
        let text = String::from_utf8_lossy(content);
        assert_eq!(e.code, codes::NOT_READY, "{text}: {e}");
        assert!(e.text.contains(why), "{text}: expected '{why}': {e}");
        assert!(!e.places.is_empty(), "{text}: no place: {e}");
    };
    let none = |_: &mut Document| {};
    // T17: a change 7 → 0 without a shown glyph.
    let t17 = "inside a text object without a shown glyph";
    not_ready(
        "fill",
        b"BT /F1 24 Tf 10 100 Td 7 Tr 0 Tr (A) Tj ET",
        &none,
        t17,
    );
    // T18: all clip glyphs are degenerate.
    not_ready(
        "fill",
        b"BT /F1 24 Tf 7 Tr 0 0 0 0 10 100 Tm (AB) Tj ET",
        &none,
        "all clipping glyphs have a degenerate matrix",
    );
    // R12 and T19 with `CA` 0.5 alone: a group has one alpha for its fills and strokes. With `ca` the
    // same they are one group each, and the opaque show has none.
    let grouped = |content: &[u8], prepare: &dyn Fn(&mut Document, f64)| {
        let e = refused_content("fill", content, |d| prepare(d, 1.0));
        let text = String::from_utf8_lossy(content);
        assert_eq!(e.code, codes::NOT_READY, "{text}: {e}");
        assert!(e.text.contains("a stroke with ca unlike CA"), "{text}: {e}");
        assert!(!e.places.is_empty(), "{text}: no place: {e}");
        let convert = |alpha: f64, groups: u64| {
            let mut doc = only("cases.pdf", "fill");
            prepare(&mut doc, 0.5);
            state(&mut doc, "CA5", &[("CA", real(alpha)), ("ca", real(alpha))]);
            set_content(&mut doc, content);
            let src = open(&saved(&doc));
            let (out, report) = translated(doc);
            assert_eq!(report.knockout_groups, groups, "{text}, ca {alpha}");
            (src, out)
        };
        convert(1.0, 0);
        convert(0.5, 1)
    };
    // Drawn as the source. Round joins: at a miter the renderer draws stroked text unlike the path of
    // its outline, in an opaque show too.
    let as_source = |(src, out): (Document, Document)| {
        let w = worst(&src, &out);
        assert!(w.0 <= E72 && w.1 <= E300, "{w:?}");
    };
    // Points in mode 2 with transparency; round caps make them marks.
    as_source(grouped(
        b"/CA5 gs 2 w 1 J BT /F1 24 Tf 2 Tr 10 100 Td (A) Tj ET",
        &|d, ca| {
            dots_font(d);
            add_ca(d, ca);
        },
    ));
    // `Q` inside `BT`: CTM(ET) ≠ the CTM of the clip glyph.
    not_ready(
        "fill",
        b"q 2 0 0 2 0 0 cm BT /F1 24 Tf 7 Tr 5 50 Td (A) Tj Q ET",
        &none,
        "Q inside BT",
    );
    // R12: TK, `CA` 0.5, mode 1; the boxes of the outlines do not intersect, those of the strokes do.
    as_source(grouped(
        b"/CA5 gs BT /F1 24 Tf 1 Tr 20 w 1 j 8 Tc 10 100 Td (AB) Tj ET",
        &add_ca,
    ));
    // T17 after a shown glyph is an interpreter repair.
    let e = refused_content("fill", b"BT /F1 24 Tf 10 100 Td 7 Tr (A) Tj 0 Tr ET", none);
    assert_eq!(e.code, codes::REPAIR, "{e}");
    // A glyph of a hidden layer counts as shown.
    let e = refused_content(
        "hidden-clip7",
        b"BT /F1 24 Tf 10 100 Td /OC /L1 BDC 7 Tr (A) Tj EMC 0 Tr (B) Tj ET",
        none,
    );
    assert_eq!(e.code, codes::REPAIR, "{e}");
}

/// R12 only when the strokes overlap: at `CA` 0.5 and `1 j` (r = w/2) a string spread by 40 pt is
/// translated glyph by glyph, and the same at `8 Tc` is one group.
#[test]
fn p2_knockout_needs_overlap() {
    let row = |tc: &str| {
        format!("/CA5 gs BT /F1 24 Tf 1 Tr 20 w 1 j {tc} Tc 10 100 Td (AB) Tj ET").into_bytes()
    };
    for (tc, groups) in [("40", 0), ("8", 1)] {
        let mut doc = only("cases.pdf", "fill");
        add_ca(&mut doc, 0.5);
        set_content(&mut doc, &row(tc));
        let src = open(&saved(&doc));
        let (out, report) = translated(doc);
        let w = worst(&src, &out);
        assert!(w.0 <= E72 && w.1 <= E300, "{tc} Tc: {w:?}");
        assert_eq!(report.knockout_groups, groups, "{tc} Tc");
        assert_eq!(report.forms, 2 + groups, "{tc} Tc");
    }
}

/// Glyph points (T19): colourant only on the object `1 Tr 1 J`: the output `dots` draws the same as
/// the output of this one object alone; at `0 Tr` nothing is written.
#[test]
fn p2_dots() {
    let (_, out, _) = translate("dots");
    let (one, _) = translated_content("dots", b"2 w 1 J BT /D 24 Tf 1 Tr 10 160 Td (A) Tj ET");
    assert!(support::ink(&out, 1, 300) > 0);
    let (e, n) = edge(&out, 1, &one, 1, 300);
    assert_eq!((e, n), (0, 0), "colourant only at 1 Tr 1 J");
    // A glyph of points alone in mode 2 is only the stroke `S`: there is nothing to fill (item 2,
    // T19).
    let (two, _) = translated_content("dots", b"2 w 1 J BT /D 24 Tf 2 Tr 10 80 Td (A) Tj ET");
    let forms = page_forms(&two);
    assert!(!forms.is_empty());
    for (_, id) in forms {
        let o = ops(&two, id);
        assert!(
            o.iter().any(|x| x == b"S") && !o.iter().any(|x| x == b"B"),
            "{o:?}"
        );
    }
    let (zero, _) = translated_content("dots", b"BT /D 24 Tf 0 Tr 10 40 Td (A) Tj ET");
    let page = page_data(&zero, 1);
    assert_eq!(count(&page, b" m"), 0, "{}", String::from_utf8_lossy(&page));
}

/// det(M) = 0 for glyphs without outlines (spaces): no clip, no refusal T18, the same in modes 5
/// and 7 (§9.3.6, 'if any').
#[test]
fn p2_degenerate_spaces_clip_nothing() {
    for mode in ["5", "7"] {
        let content = format!("BT /F1 24 Tf {mode} Tr 0 0 0 0 10 100 Tm (   ) Tj ET");
        let (out, report) = translated_content("fill", content.as_bytes());
        assert_eq!(count(&page_data(&out, 1), b"W"), 0, "{mode} Tr");
        assert_eq!(report.degenerate, 0, "{mode} Tr");
    }
}

/// Bomb: 10⁴ short shows of mode 7 in one `BT` (glyphs fewer than the interpreter limits), a small
/// `Limits::memory`: the clip outlines are within the collection memory limit.
#[test]
fn p2_clip_glyphs_hit_memory_limit() {
    let mut content = b"BT /F1 1 Tf 7 Tr 0 0 Td ".to_vec();
    // Without `ET`: the clip outlines must hit the limit on the way (`hold`), and not in the place
    // of `ET` (there `site` counts their weight).
    for _ in 0..10_000 {
        content.extend_from_slice(b"(AAAA) Tj ");
    }
    let mut doc = only("cases.pdf", "fill");
    set_content(&mut doc, &content);
    let before = saved(&doc);
    let limits = Limits {
        memory: 1 << 20,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("memory"), "{e}");
    assert_eq!(saved(&doc), before);
}

/// Many clip text objects: the outlines of each `ET` leave `hold` for the place: their weight in
/// the memory limit is by the number of outlines, not one piece (decision 3 of the second stop of
/// P2).
#[test]
fn p2_clip_objects_hit_memory_limit() {
    let mut content = Vec::new();
    for _ in 0..1_000 {
        content.extend_from_slice(b"BT /F1 1 Tf 7 Tr 0 0 Td (");
        content.extend_from_slice(&[b'A'; 100]);
        content.extend_from_slice(b") Tj ET ");
    }
    let mut doc = only("cases.pdf", "fill");
    set_content(&mut doc, &content);
    let before = saved(&doc);
    let limits = Limits {
        memory: 1 << 20,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("memory"), "{e}");
    assert_eq!(saved(&doc), before);
}

// ---- P3: Type 3 ----

/// Cases (a) of P3 against the source (`t3-clip-mixed`, `t3-d1image`: against the expectation).
const PLATES_P3: [&str; 9] = [
    "t3",
    "t3-stroke",
    "t3-d1color",
    "t3-d0big",
    "mixed",
    "t3-clip7",
    "t3-stencil",
    "t3-d0w",
    "t3-space",
];

/// Cases (b) of P3: gs and the standard agree (the proxy of step 0.5, `tests/proxy.rs`).
const GS_PAIRS_P3: [&str; 6] = [
    "t3",
    "t3-stroke",
    "t3-d1color",
    "t3-d0big",
    "mixed",
    "t3-space",
];

/// The `CharProcs` stream of the glyph `glyph` of the font `font` of page 1.
fn char_proc(doc: &Document, font: &str, glyph: &str) -> ObjId {
    let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        panic!()
    };
    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
        panic!()
    };
    let f = fonts
        .get(font.as_bytes())
        .and_then(Object::as_ref_id)
        .unwrap();
    let Some(Object::Dict(procs)) = dict(doc, f).get(b"CharProcs").cloned() else {
        panic!()
    };
    procs
        .get(glyph.as_bytes())
        .and_then(Object::as_ref_id)
        .unwrap()
}

fn put_stream(doc: &mut Document, id: ObjId, bytes: &[u8]) {
    let bytes = bytes.to_vec();
    doc.batch(|b| {
        b.put(
            id,
            Put::Stream {
                dict: ifpdf_model::Dict::default(),
                data: StreamData::Plain(ifpdf_model::Bytes::from(bytes)),
            },
        )
    })
    .unwrap();
}

/// (a) P3: the plates of the source and the translation: an edge shift within the threshold or the
/// gs output; `t3-d1image` is against the source where the glyph has no image (§8.6.8, Table 111:
/// the render of the source draws it, the measurement of step 0.5).
#[test]
fn p3_plates_source_against_translation() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut far = (0, 0);
    let mut bad = Vec::new();
    for name in PLATES_P3 {
        let (src, out, _) = translate(name);
        let w = worst(&src, &out);
        let f = floor_in(&GS_PAIRS_P3, name, &src, &gs);
        let allowed = (E72.max(f.0), E300.max(f.1));
        println!(
            "{name}\tE72={}\tE300={}\tgs: E72={}\tE300={}",
            w.0, w.1, f.0, f.1
        );
        if w.0 > allowed.0 || w.1 > allowed.1 {
            bad.push((name, w, allowed));
        }
        far = (far.0.max(w.0), far.1.max(w.1));
    }
    // Expectations by the standard where the render of the source differs: `t3-d1image` is a glyph
    // without an image (§8.6.8, Table 111; the measurement of step 0.5); `t3-clip-mixed` is a clip
    // only by the outline of 'A', a page without a Type 3 show (§9.3.6).
    let mut expect = only("cases.pdf", "t3-d1image");
    let img = char_proc(&expect, "T6", "img");
    put_stream(
        &mut expect,
        img,
        b"1000 0 0 0 1000 1000 d1 100 100 200 200 re f",
    );
    let mut alone = only("cases.pdf", "t3-clip-mixed");
    set_content(
        &mut alone,
        b"BT 7 Tr /F1 48 Tf 10 50 Td (A) Tj ET 0 1 0 rg 0 0 200 200 re f",
    );
    for (name, expect) in [("t3-d1image", expect), ("t3-clip-mixed", alone)] {
        let (src, out, _) = translate(name);
        let w = worst(&expect, &out);
        let r = worst(&src, &expect);
        println!(
            "{name} (expectation)\tE72={}\tE300={}\tthe render of the source against the expectation: E72={}\tE300={}",
            w.0, w.1, r.0, r.1
        );
        if w.0 > E72 || w.1 > E300 {
            bad.push((name, w, (E72, E300)));
        }
        far = (far.0.max(w.0), far.1.max(w.1));
    }
    println!("largest: E72={} E300={}", far.0, far.1);
    assert!(bad.is_empty(), "wider than the threshold: {bad:?}");
}

/// (b) P3: our output against the gs output, 300 ppi.
#[test]
fn p3_plates_against_gs() {
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut bad = Vec::new();
    for name in GS_PAIRS_P3 {
        let (_, out, _) = translate(name);
        let c = case(name);
        for p in 1..=c.pages {
            let (e, n) = edge(&out, p, &gs, c.first + p - 1, 300);
            println!("{name}\tE={e}\tdiffering={n}");
            if e > EGS {
                bad.push((name, e));
            }
        }
    }
    assert!(bad.is_empty(), "wider than the threshold: {bad:?}");
}

/// Type 3 font `/T9` of page 1: the glyphs `procs` (name, stream) in `/CharProcs`, the codes from
/// 97 by the names `codes`; `/FontMatrix` `matrix`; `/Resources` `res` (`None` means none).
fn t3_font(
    doc: &mut Document,
    procs: &[(&str, &[u8])],
    codes: &[&str],
    matrix: [f64; 6],
    res: Option<ifpdf_model::Dict>,
) {
    let mut char_procs = ifpdf_model::Dict::default();
    for (n, data) in procs {
        let data = data.to_vec();
        let id = doc
            .batch(|b| {
                b.add(Put::Stream {
                    dict: ifpdf_model::Dict::default(),
                    data: StreamData::Plain(ifpdf_model::Bytes::from(data)),
                })
            })
            .unwrap();
        char_procs.insert(Name::new(*n), Object::Ref(id));
    }
    let real = |v: f64| {
        if v.fract() == 0.0 {
            Object::Int(v as i64)
        } else {
            Object::Real(ifpdf_model::Real::new(v).unwrap())
        }
    };
    let mut enc = ifpdf_model::Dict::default();
    let mut diff = vec![Object::Int(97)];
    diff.extend(codes.iter().map(|c| name(c)));
    enc.insert(Name::new("Differences"), Object::Array(diff));
    let mut f = ifpdf_model::Dict::default();
    f.insert(Name::new("Type"), name("Font"));
    f.insert(Name::new("Subtype"), name("Type3"));
    f.insert(
        Name::new("FontBBox"),
        Object::Array(vec![real(0.0), real(0.0), real(1000.0), real(1000.0)]),
    );
    f.insert(
        Name::new("FontMatrix"),
        Object::Array(matrix.iter().map(|v| real(*v)).collect()),
    );
    f.insert(Name::new("CharProcs"), Object::Dict(char_procs));
    f.insert(Name::new("Encoding"), Object::Dict(enc));
    f.insert(Name::new("FirstChar"), Object::Int(97));
    f.insert(Name::new("LastChar"), Object::Int(96 + codes.len() as i64));
    f.insert(
        Name::new("Widths"),
        Object::Array(codes.iter().map(|_| Object::Int(1000)).collect()),
    );
    if let Some(r) = res {
        f.insert(Name::new("Resources"), Object::Dict(r));
    }
    let font = doc.batch(|b| b.add(Put::Object(Object::Dict(f)))).unwrap();
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    edit(doc, page, |p| {
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        let mut res = res.clone();
        let mut fonts = match res.get(b"Font") {
            Some(Object::Dict(d)) => d.clone(),
            _ => ifpdf_model::Dict::default(),
        };
        fonts.insert(Name::new("T9"), Object::Ref(font));
        res.insert(Name::new("Font"), Object::Dict(fonts));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
}

const FM: [f64; 6] = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];

/// Resource dictionary with one entry `cat` → `key` → `value`.
fn res_with(cat: &str, key: &str, value: Object) -> ifpdf_model::Dict {
    let mut inner = ifpdf_model::Dict::default();
    inner.insert(Name::new(key), value);
    let mut r = ifpdf_model::Dict::default();
    r.insert(Name::new(cat), Object::Dict(inner));
    r
}

/// Stream of page 1 of the output.
fn page_stream(doc: &Document) -> ObjId {
    dict(doc, doc.page(1).unwrap().unwrap().id().unwrap())
        .get(b"Contents")
        .and_then(Object::as_ref_id)
        .unwrap()
}

/// (v) P3: the structure of the output by cases.
#[test]
fn p3_structure() {
    let text_ops: [&[u8]; 7] = [b"BT", b"ET", b"Tj", b"TJ", b"'", b"\"", b"Tf"];
    let check = |name: &str, out: &Document| {
        for id in content_streams(out)
            .into_iter()
            .chain(std::iter::once(page_stream(out)))
        {
            let o = ops(out, id);
            assert!(
                !o.iter().any(|x| text_ops.contains(&x.as_slice())),
                "{name}: text in the stream {id:?}: {o:?}"
            );
        }
    };
    let do_count = |out: &Document| {
        ops(out, page_stream(out))
            .iter()
            .filter(|o| o.as_slice() == b"Do")
            .count()
    };
    // t3: 2 forms, 4 Do, no d0/d1 in the forms; no Type 3 dictionaries and no CharProcs streams.
    let (src, out, _) = translate("t3");
    check("t3", &out);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 2, "t3: forms {forms:?}");
    assert_eq!(do_count(&out), 4);
    for (_, id) in &forms {
        let o = ops(&out, *id);
        assert!(!o.iter().any(|x| x == b"d0" || x == b"d1"), "t3: {o:?}");
    }
    let alive = reachable(&out);
    for id in &alive {
        let d = dict(&out, *id);
        assert_ne!(
            d.get(b"Subtype").and_then(Object::as_name),
            Some(&b"Type3"[..]),
            "t3: the Type 3 dictionary is reachable"
        );
    }
    for glyph in ["sq", "tri"] {
        let p = char_proc(&src, "T3", glyph);
        assert!(
            !alive.iter().any(|id| matches!(
                out.get(*id)
                    .unwrap()
                    .map(|o| matches!(o.body, ifpdf_model::Body::Stream(_))),
                Some(true)
            ) && data(&out, *id) == data(&src, p)
                && ops(&out, *id)
                    .first()
                    .is_some_and(|o| o == b"d0" || o == b"d1")),
            "t3: the CharProcs stream {glyph} is reachable"
        );
    }
    // t3-stencil: /Matrix is the bytes of FontMatrix /T5; both BI masks are in the forms.
    let (_, out, _) = translate("t3-stencil");
    check("t3-stencil", &out);
    let bytes = saved(&out);
    let matrix = b"/Matrix [0.00048828125 0 0 0.00048828125 0 0]";
    assert!(
        bytes.windows(matrix.len()).any(|w| w == matrix),
        "t3-stencil: /Matrix is not byte for byte"
    );
    let forms = page_forms(&out);
    let bi: usize = forms
        .iter()
        .map(|(_, id)| {
            ops(&out, *id)
                .iter()
                .filter(|o| o.as_slice() == b"BI")
                .count()
        })
        .sum();
    assert_eq!(bi, 2, "t3-stencil: the mask BI are in the forms");
    // t3-d1color: no rg in the form; t3-d1image: no BI, there is re f; t3-d1out: /BBox.
    let (_, out, _) = translate("t3-d1color");
    check("t3-d1color", &out);
    for (_, id) in page_forms(&out) {
        let o = ops(&out, id);
        assert!(!o.iter().any(|x| x == b"rg"), "t3-d1color: {o:?}");
    }
    let (_, out, _) = translate("t3-d1image");
    check("t3-d1image", &out);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    let o = ops(&out, forms[0].1);
    assert!(!o.iter().any(|x| x == b"BI"), "t3-d1image: {o:?}");
    assert!(
        o.iter().any(|x| x == b"re") && o.iter().any(|x| x == b"f"),
        "t3-d1image: {o:?}"
    );
    let (_, out, _) = translate("t3-d1out");
    check("t3-d1out", &out);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    assert_eq!(
        dict(&out, forms[0].1).get(b"BBox"),
        Some(&Object::Array(vec![
            Object::Int(0),
            Object::Int(0),
            Object::Int(500),
            Object::Int(500)
        ]))
    );
    // Two /Differences codes for one name: one form, 2 Do.
    let glyph: &[u8] = b"1000 0 d0 100 100 800 800 re f";
    let mut doc = only("cases.pdf", "t3");
    t3_font(
        &mut doc,
        &[("g", glyph)],
        &["g", "g"],
        FM,
        Some(Default::default()),
    );
    set_content(&mut doc, b"BT /T9 40 Tf 10 100 Td (ab) Tj ET");
    let (out, _) = translated(doc);
    assert_eq!(page_forms(&out).len(), 1, "two codes: one form");
    assert_eq!(do_count(&out), 2);
    // A font without /Resources, a glyph without names: /Resources << >>.
    let mut doc = only("cases.pdf", "t3");
    t3_font(&mut doc, &[("g", glyph)], &["g"], FM, None);
    set_content(&mut doc, b"BT /T9 40 Tf 10 100 Td (a) Tj ET");
    let (out, _) = translated(doc);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    assert_eq!(
        dict(&out, forms[0].1).get(b"Resources"),
        Some(&Object::Dict(Default::default()))
    );
    // t3-clip7: nothing in the place of the show and ET, no W, no Do.
    let (_, out, _) = translate("t3-clip7");
    check("t3-clip7", &out);
    let o = ops(&out, page_stream(&out));
    assert!(
        !o.iter().any(|x| x == b"W" || x == b"Do"),
        "t3-clip7: {o:?}"
    );
    // The same glyph, shown also in mode 0, writes nothing in mode 7 either.
    let (out, _) = translated_content(
        "t3-clip7",
        b"BT /T3 40 Tf 10 150 Td (a) Tj ET BT /T3 40 Tf 7 Tr 10 100 Td (ab) Tj ET",
    );
    let o = ops(&out, page_stream(&out));
    assert!(!o.iter().any(|x| x == b"W"), "t3-clip7 and mode 0: {o:?}");
    assert_eq!(do_count(&out), 1, "t3-clip7 and mode 0: Do only for mode 0");
    // t3-d0w: the d0 box is over all calls: it holds the stroke of the second call (40 w, a line
    // 100…900 at y = 500 in glyph space: half-width 20).
    let (_, out, _) = translate("t3-d0w");
    check("t3-d0w", &out);
    let forms = page_forms(&out);
    assert_eq!(forms.len(), 1);
    let Some(Object::Array(b)) = dict(&out, forms[0].1).get(b"BBox").cloned() else {
        panic!("t3-d0w: /BBox")
    };
    let b: Vec<f64> = b
        .iter()
        .map(|o| match o {
            Object::Int(i) => *i as f64,
            Object::Real(r) => r.value(),
            _ => f64::NAN,
        })
        .collect();
    assert!(
        b[0] <= 100.0 && b[1] <= 480.0 && b[2] >= 900.0 && b[3] >= 520.0,
        "t3-d0w: /BBox {b:?}"
    );
    // t3-clip-mixed: the path W n is only from the outline of 'A': as for the same page without
    // Type 3.
    let (_, out, _) = translate("t3-clip-mixed");
    check("t3-clip-mixed", &out);
    let (alone, _) = translated_content(
        "t3-clip-mixed",
        b"BT 7 Tr /F1 48 Tf 10 50 Td (A) Tj ET 0 1 0 rg 0 0 200 200 re f",
    );
    let path = |d: &Document| {
        let c = clip_path(&data(d, page_stream(d)));
        let t: Vec<Vec<u8>> = c
            .split(u8::is_ascii_whitespace)
            .filter(|t| !t.is_empty())
            .map(<[u8]>::to_vec)
            .collect();
        let m = t.iter().position(|x| x == b"m").expect("m");
        t[m - 2..].to_vec()
    };
    assert_eq!(path(&out), path(&alone), "t3-clip-mixed: the path W n");
    // t3-space: forms and Do are by the drawing glyphs (`sq` twice, `sp` nothing).
    let (_, out, _) = translate("t3-space");
    check("t3-space", &out);
    assert_eq!(page_forms(&out).len(), 1, "t3-space: forms");
    assert_eq!(do_count(&out), 2, "t3-space: Do");
}

/// Refusal of the translation of a page of the case `t3` with the font `/T9` (`font`) and the
/// content `content`: the document stays as it was.
fn t3_refused(font: impl FnOnce(&mut Document), content: &[u8]) -> ifpdf_text_paths::Error {
    t3_refused_in("t3", font, content)
}

/// The same on a page of the case `base`.
fn t3_refused_in(
    base: &str,
    font: impl FnOnce(&mut Document),
    content: &[u8],
) -> ifpdf_text_paths::Error {
    let mut doc = only("cases.pdf", base);
    font(&mut doc);
    set_content(&mut doc, content);
    let before = saved(&doc);
    match run(&mut doc, &plan(), &Limits::default()) {
        Err(e) => {
            assert_eq!(saved(&doc), before, "{e}: the document is as it was");
            e
        }
        Ok(r) => panic!(
            "{}: the translation without a refusal: {r:?}",
            String::from_utf8_lossy(content)
        ),
    }
}

/// Refusals of P3: the code, a substring of the reason, a non-empty place; the document stays as
/// it was.
#[test]
fn p3_refusals() {
    let show: &[u8] = b"BT /T9 40 Tf 10 100 Td (a) Tj ET";
    let check = |e: ifpdf_text_paths::Error, code: &str, why: &str, what: &str| {
        assert_eq!(e.code, code, "{what}: {e}");
        assert!(e.text.contains(why), "{what}: expected '{why}': {e}");
        assert!(!e.places.is_empty(), "{what}: no place: {e}");
    };
    let glyph = |proc: &'static [u8], res: Option<ifpdf_model::Dict>| {
        move |d: &mut Document| t3_font(d, &[("g", proc)], &["g"], FM, res)
    };
    let empty = || Some(ifpdf_model::Dict::default());
    let nr = codes::NOT_READY;
    // d1 with a Do of a form: right as it is where its operators name nothing that paints otherwise.
    // One form without `/Resources` in two glyphs.
    let with_form = |inner: &[u8], group: bool| {
        let mut doc = only("cases.pdf", "t3");
        let form = put_form(&mut doc, 1000, Default::default(), inner);
        edit(&mut doc, form, |f| {
            f.remove(b"Resources");
            if group {
                let g = dict_of(&[("S", name("Transparency"))]);
                f.insert(Name::new("Group"), Object::Dict(g));
            }
        });
        t3_font(
            &mut doc,
            &[
                ("a", b"1000 0 0 0 1000 1000 d1 60 w /Fm0 Do"),
                ("b", b"1000 0 0 0 1000 1000 d1 120 w /Fm0 Do"),
            ],
            &["a", "b"],
            FM,
            Some(res_with("XObject", "Fm0", Object::Ref(form))),
        );
        set_content(
            &mut doc,
            b"1 0 0 rg 0 0 1 RG BT /T9 40 Tf 10 100 Td (ab) Tj ET",
        );
        doc
    };
    let (out, _) = equal(with_form(b"200 200 500 500 re S", false), "d1 Do of a form");
    assert_eq!(
        count(&page_data(&out, 1), b"1 0 0 RG"),
        2,
        "the fill colour"
    );
    for (inner, why) in [
        (&b"0 1 0 RG 200 200 500 500 re S"[..], "a form with RG"),
        (b"/G0 gs 200 200 500 500 re S", "a form with gs"),
        (b"/Fm1 Do", "a form with Do"),
        (b"BT ET", "a form with BT"),
    ] {
        refuses(with_form(inner, false), nr, why, why);
    }
    let group = with_form(b"200 200 500 500 re S", true);
    refuses(group, nr, "a form with /Group", "d1 Do of a group");
    // The first operator is not d0/d1.
    let e = t3_refused(glyph(b"1 0 0 rg 500 0 d0", empty()), show);
    check(e, nr, "first operator", "1 0 0 rg 500 0 d0");
    // sh without /BBox in d0.
    let mut sh = ifpdf_model::Dict::default();
    sh.insert(Name::new("ShadingType"), Object::Int(2));
    sh.insert(Name::new("ColorSpace"), name("DeviceGray"));
    sh.insert(
        Name::new("Coords"),
        Object::Array(vec![
            Object::Int(0),
            Object::Int(0),
            Object::Int(1000),
            Object::Int(0),
        ]),
    );
    let mut func = ifpdf_model::Dict::default();
    func.insert(Name::new("FunctionType"), Object::Int(2));
    func.insert(
        Name::new("Domain"),
        Object::Array(vec![Object::Int(0), Object::Int(1)]),
    );
    func.insert(Name::new("N"), Object::Int(1));
    sh.insert(Name::new("Function"), Object::Dict(func));
    let e = t3_refused(
        glyph(
            b"1000 0 d0 0 0 500 500 re W n /Sh0 sh",
            Some(res_with("Shading", "Sh0", Object::Dict(sh))),
        ),
        show,
    );
    check(e, nr, "sh without the shading /BBox", "sh d0");
    // Text inside a glyph; Type 3 in a Type 3 glyph.
    let text = "text inside a glyph";
    let e = t3_refused_in(
        "mixed",
        |d: &mut Document| {
            let page = dict(d, d.page(1).unwrap().unwrap().id().unwrap());
            let Some(Object::Dict(res)) = page.get(b"Resources") else {
                panic!()
            };
            let Some(Object::Dict(fonts)) = res.get(b"Font") else {
                panic!()
            };
            let f1 = fonts.get(b"F1").cloned().unwrap();
            t3_font(
                d,
                &[("g", b"1000 0 d0 BT /F1 1 Tf (x) Tj ET")],
                &["g"],
                FM,
                Some(res_with("Font", "F1", f1)),
            )
        },
        show,
    );
    check(e, nr, text, "BT в d0");
    let e = t3_refused_in(
        "mixed",
        |d: &mut Document| {
            let page = dict(d, d.page(1).unwrap().unwrap().id().unwrap());
            let Some(Object::Dict(res)) = page.get(b"Resources") else {
                panic!()
            };
            let Some(Object::Dict(fonts)) = res.get(b"Font") else {
                panic!()
            };
            let t3 = fonts.get(b"T3").cloned().unwrap();
            t3_font(
                d,
                &[("g", b"1000 0 d0 BT /T3 1 Tf (a) Tj ET")],
                &["g"],
                FM,
                Some(res_with("Font", "T3", t3)),
            )
        },
        show,
    );
    check(e, nr, text, "Type 3 in a Type 3 glyph");
    // `Tf` in a glyph without `BT` is the same refusal of item 8.
    let e = t3_refused(glyph(b"1000 0 d0 /T9 1 Tf 0 0 500 500 re f", empty()), show);
    check(e, nr, text, "Tf в d0");
    // `d1` not first is a refusal with a place.
    let e = t3_refused(
        glyph(
            b"0 0 0 0 1000 1000 d1 0 0 500 500 re f 0 0 0 0 1000 1000 d1",
            empty(),
        ),
        show,
    );
    check(e, nr, "not the first", "repeated d1");
    // TK true (the default) and /ca 0.5: a glyph of one paint keeps its plain form; an empty `BT ET`
    // in it is the refusal of the glyph.
    let faded = b"/CA5 gs BT /T9 40 Tf 10 100 Td (a) Tj ET";
    let e = t3_refused(
        |d: &mut Document| {
            glyph(b"1000 0 d0 BT ET", empty())(d);
            add_ca(d, 0.5);
        },
        faded,
    );
    check(e, nr, text, "BT ET under ca");
    let mut doc = only("cases.pdf", "t3");
    glyph(b"1000 0 d0 0 0 500 500 re f", empty())(&mut doc);
    add_ca(&mut doc, 0.5);
    set_content(&mut doc, faded);
    let (out, _) = translated(doc);
    assert_eq!(form_groups(&out), [None], "one fill under ca");
    // Fill pattern: mode 0 and mode 1.
    for content in [
        &b"/Pattern cs /P scn BT /T9 40 Tf 10 100 Td (a) Tj ET"[..],
        b"BT /T9 40 Tf 1 Tr /Pattern cs /P scn 0 G 10 100 Td (a) Tj ET",
    ] {
        let e = t3_refused_in(
            "pattern",
            glyph(b"1000 0 d0 0 0 500 500 re f", empty()),
            content,
        );
        check(e, nr, "pattern", &String::from_utf8_lossy(content));
    }
    // Type 3 in a form without /Resources.
    let e = t3_refused(
        |d: &mut Document| {
            glyph(b"1000 0 d0 0 0 500 500 re f", empty())(d);
            let form = d
                .batch(|b| {
                    let mut f = ifpdf_model::Dict::default();
                    f.insert(Name::new("Type"), name("XObject"));
                    f.insert(Name::new("Subtype"), name("Form"));
                    f.insert(
                        Name::new("BBox"),
                        Object::Array(vec![
                            Object::Int(0),
                            Object::Int(0),
                            Object::Int(200),
                            Object::Int(200),
                        ]),
                    );
                    b.add(Put::Stream {
                        dict: f,
                        data: StreamData::Plain(ifpdf_model::Bytes::from(show.to_vec())),
                    })
                })
                .unwrap();
            let page = d.page(1).unwrap().unwrap().id().unwrap();
            edit(d, page, |p| {
                let Some(Object::Dict(res)) = p.get(b"Resources") else {
                    panic!()
                };
                let mut res = res.clone();
                let mut x = match res.get(b"XObject") {
                    Some(Object::Dict(g)) => g.clone(),
                    _ => ifpdf_model::Dict::default(),
                };
                x.insert(Name::new("XN"), Object::Ref(form));
                res.insert(Name::new("XObject"), Object::Dict(x));
                p.insert(Name::new("Resources"), Object::Dict(res));
            });
        },
        b"/XN Do",
    );
    check(e, nr, "no /Resources of its own", "форма без /Resources");
    // A font without /Resources, a glyph calls /Im0 Do.
    let e = t3_refused(glyph(b"1000 0 d0 /Im0 Do", None), show);
    check(e, nr, "font has no /Resources", "/Im0 Do без /Resources");
    // BI with /CS /CS0 and with /ColorSpace /CS0.
    for proc in [
        &b"1000 0 d0 q 500 0 0 500 0 0 cm BI /W 1 /H 1 /CS /CS0 /BPC 8 ID \x80 EI Q"[..],
        b"1000 0 d0 q 500 0 0 500 0 0 cm BI /W 1 /H 1 /ColorSpace /CS0 /BPC 8 ID \x80 EI Q",
    ] {
        let e = t3_refused(
            |d: &mut Document| {
                t3_font(
                    d,
                    &[("g", proc)],
                    &["g"],
                    FM,
                    Some(res_with("ColorSpace", "CS0", name("DeviceGray"))),
                )
            },
            show,
        );
        check(
            e,
            nr,
            "BI with a colour space resource name",
            &String::from_utf8_lossy(proc),
        );
    }
    // A degenerate FontMatrix is transform.text_repair.
    let e = t3_refused(
        |d: &mut Document| {
            t3_font(
                d,
                &[("g", b"1000 0 d0 0 0 500 500 re f")],
                &["g"],
                [0.0; 6],
                Some(Default::default()),
            )
        },
        show,
    );
    assert_eq!(e.code, codes::REPAIR, "degenerate FontMatrix: {e}");
    assert!(!e.places.is_empty(), "degenerate FontMatrix: no place: {e}");
}

/// Bomb: a `d1` glyph with 100 000 cut-out `0 g`, `Limits::memory` = 1 MiB gives `transform.limit`
/// with `memory` along the lexical pass; the document stays as it was.
#[test]
fn p3_lex_memory() {
    let mut doc = only("cases.pdf", "t3");
    let mut proc = b"0 0 0 0 1000 1000 d1".to_vec();
    for _ in 0..100_000 {
        proc.extend_from_slice(b" 0 g");
    }
    t3_font(
        &mut doc,
        &[("g", &proc)],
        &["g"],
        FM,
        Some(Default::default()),
    );
    set_content(&mut doc, b"BT /T9 40 Tf 10 100 Td (a) Tj ET");
    let before = saved(&doc);
    let limits = Limits {
        memory: 1 << 20,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("memory"), "{e}");
    assert_eq!(saved(&doc), before);
}

/// The bytes of the operands kept as they are count in `Limits::memory` of 1 MiB: those of `TD`,
/// and those of `"` in the shows that wait for `ET`, where a refusal comes before `ET`.
#[test]
fn long_operands_are_in_the_memory_limit() {
    let long = format!("1.{}", "0".repeat(1_000));
    let moves = format!("BT {} ET", format!("0 {long} TD ").repeat(2_000));
    let shows = format!("{long} {long} () \" ").repeat(2_000);
    let shows = format!("/G gs BT /F1 24 Tf 10 100 Td {shows} 3 Tr (A) Tj ET");
    for (what, content) in [("TD", moves), ("\"", shows)] {
        let mut doc = only("cases.pdf", "fill");
        state(&mut doc, "G", &[("ca", real(0.5))]);
        set_content(&mut doc, content.as_bytes());
        let plan = TextPaths {
            invisible: None,
            ..plan()
        };
        let limits = Limits {
            memory: 1 << 20,
            ..Limits::default()
        };
        let e = run(&mut doc, &plan, &limits).unwrap_err();
        assert_eq!(e.code, codes::LIMIT, "{what}: {e}");
        assert!(e.text.contains("memory"), "{what}: {e}");
    }
}

/// Mode 7: the glyph is not written, its stream is not checked: a glyph without `d0`/`d1` gives no
/// refusal.
#[test]
fn p3_clip_mode_skips_glyph() {
    let mut doc = only("cases.pdf", "t3");
    t3_font(
        &mut doc,
        &[("g", b"0 0 500 500 re f")],
        &["g"],
        FM,
        Some(Default::default()),
    );
    set_content(&mut doc, b"BT /T9 40 Tf 7 Tr 10 100 Td (a) Tj ET");
    run(&mut doc, &plan(), &Limits::default()).unwrap();
}

/// Two direct Type 3 fonts in the `/Font` of the page: after `q /F1 Tf Q` the forms of `/F0` take
/// a copy of their own `/Resources` (`/Z0`), not of `/F1` (`/Z1`).
#[test]
fn p3_direct_fonts() {
    let mut doc = only("cases.pdf", "t3");
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    let mut direct = Vec::new();
    for (z, proc) in [
        ("Z0", &b"1000 0 d0 0 0 500 500 re f"[..]),
        ("Z1", b"1000 0 d0 0 0 400 400 re f"),
    ] {
        let res = res_with("ColorSpace", z, name("DeviceGray"));
        t3_font(&mut doc, &[("g", proc)], &["g"], FM, Some(res));
        let Some(Object::Dict(r)) = dict(&doc, page).get(b"Resources").cloned() else {
            panic!()
        };
        let Some(Object::Dict(f)) = r.get(b"Font") else {
            panic!()
        };
        direct.push(dict(
            &doc,
            f.get(b"T9").and_then(Object::as_ref_id).unwrap(),
        ));
    }
    edit(&mut doc, page, |p| {
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        let mut res = res.clone();
        let Some(Object::Dict(fonts)) = res.get(b"Font") else {
            panic!()
        };
        let mut fonts = fonts.clone();
        fonts.remove(b"T9");
        fonts.insert(Name::new("F0"), Object::Dict(direct[0].clone()));
        fonts.insert(Name::new("F1"), Object::Dict(direct[1].clone()));
        res.insert(Name::new("Font"), Object::Dict(fonts));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
    set_content(
        &mut doc,
        b"BT /F1 40 Tf 10 100 Td (a) Tj ET BT /F0 40 Tf ET q /F1 40 Tf Q BT 10 200 Td (a) Tj ET",
    );
    run(&mut doc, &plan(), &Limits::default()).unwrap();
    let Some(Object::Dict(res)) = dict(&doc, page).get(b"Resources").cloned() else {
        panic!()
    };
    let Some(Object::Dict(xs)) = res.get(b"XObject") else {
        panic!()
    };
    let mut seen = 0;
    for (_, x) in xs.iter() {
        let form = dict(&doc, x.as_ref_id().unwrap());
        let (Some(Object::Array(bbox)), Some(r)) = (form.get(b"BBox"), form.get(b"Resources"))
        else {
            continue;
        };
        let wide = match bbox.get(2) {
            Some(Object::Int(v)) => *v > 450,
            Some(Object::Real(v)) => v.value() > 450.0,
            o => panic!("/BBox: {o:?}"),
        };
        let r = dict(&doc, r.as_ref_id().unwrap());
        let Some(Object::Dict(cs)) = r.get(b"ColorSpace") else {
            panic!("no /ColorSpace: {r:?}")
        };
        let own = if wide { "Z0" } else { "Z1" };
        assert!(cs.contains_key(own.as_bytes()), "form {wide}: {cs:?}");
        seen += 1;
    }
    assert_eq!(seen, 2, "{xs:?}");
}

/// Bomb: a Type 3 with 200 drawing codes (each with its own stream), `Limits::forms` = 100 gives
/// `transform.limit` with `forms`, the document stays as it was.
#[test]
fn p3_forms_limit() {
    let mut doc = only("cases.pdf", "t3");
    let names: Vec<String> = (0..200).map(|i| format!("g{i}")).collect();
    let procs: Vec<(&str, &[u8])> = names
        .iter()
        .map(|n| (n.as_str(), &b"1000 0 d0 100 100 800 800 re f"[..]))
        .collect();
    let codes: Vec<&str> = names.iter().map(String::as_str).collect();
    t3_font(&mut doc, &procs, &codes, FM, Some(Default::default()));
    // Codes 50…249: `/Differences` and `/FirstChar` from 50.
    let page = dict(&doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        panic!()
    };
    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
        panic!()
    };
    let font = fonts.get(b"T9").and_then(Object::as_ref_id).unwrap();
    edit(&mut doc, font, |f| {
        let Some(Object::Dict(enc)) = f.get(b"Encoding") else {
            panic!()
        };
        let mut enc = enc.clone();
        let Some(Object::Array(diff)) = enc.get(b"Differences") else {
            panic!()
        };
        let mut diff = diff.clone();
        diff[0] = Object::Int(50);
        enc.insert(Name::new("Differences"), Object::Array(diff));
        f.insert(Name::new("Encoding"), Object::Dict(enc));
        f.insert(Name::new("FirstChar"), Object::Int(50));
        f.insert(Name::new("LastChar"), Object::Int(249));
    });
    let mut content = b"BT /T9 4 Tf 10 100 Td <".to_vec();
    for c in 50u32..250 {
        content.extend_from_slice(format!("{c:02x}").as_bytes());
    }
    content.extend_from_slice(b"> Tj ET");
    set_content(&mut doc, &content);
    let before = saved(&doc);
    let limits = Limits {
        forms: 100,
        ..Limits::default()
    };
    let e = run(&mut doc, &plan(), &limits).unwrap_err();
    assert_eq!(e.code, codes::LIMIT, "{e}");
    assert!(e.text.contains("forms"), "{e}");
    assert_eq!(saved(&doc), before);
}

/// A dictionary with the entries `pairs`.
fn dict_of(pairs: &[(&str, Object)]) -> ifpdf_model::Dict {
    let mut d = ifpdf_model::Dict::default();
    for (k, v) in pairs {
        d.insert(Name::new(*k), v.clone());
    }
    d
}

fn real(v: f64) -> Object {
    Object::Real(ifpdf_model::Real::new(v).unwrap())
}

/// Entry `cat` → `key` → `value` of the direct resources of page 1.
fn page_res(doc: &mut Document, cat: &str, key: &str, value: Object) {
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    edit(doc, page, |p| {
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        let mut res = res.clone();
        let mut inner = match res.get(cat.as_bytes()) {
            Some(Object::Dict(d)) => d.clone(),
            _ => ifpdf_model::Dict::default(),
        };
        inner.insert(Name::new(key), value);
        res.insert(Name::new(cat), Object::Dict(inner));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
}

/// ExtGState `key` of page 1.
fn state(doc: &mut Document, key: &str, pairs: &[(&str, Object)]) {
    page_res(doc, "ExtGState", key, Object::Dict(dict_of(pairs)));
}

/// A form of the box 0 0 `side` `side`.
fn put_form(doc: &mut Document, side: i64, res: ifpdf_model::Dict, content: &[u8]) -> ObjId {
    let mut d = dict_of(&[
        ("Type", name("XObject")),
        ("Subtype", name("Form")),
        (
            "BBox",
            Object::Array([0, 0, side, side].map(Object::Int).to_vec()),
        ),
    ]);
    d.insert(Name::new("Resources"), Object::Dict(res));
    let data = StreamData::Plain(ifpdf_model::Bytes::from(content.to_vec()));
    doc.batch(|b| b.add(Put::Stream { dict: d, data })).unwrap()
}

/// The form `/X1` of page 1 with the content `content` and the resources the page has now; the
/// page shows `calls`.
fn in_form(doc: &mut Document, content: &[u8], calls: &[u8]) {
    let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        panic!()
    };
    let form = put_form(doc, 200, res.clone(), content);
    page_res(doc, "XObject", "X1", Object::Ref(form));
    set_content(doc, calls);
}

/// Translation of `doc` with every sample of every plate at 72 ppi as in the source.
fn equal(doc: Document, what: &str) -> (Document, Report) {
    let src = open(&saved(&doc));
    let (out, report) = translated(doc);
    assert!(support::ink(&src, 1, 72) > 0, "{what}: an empty page");
    assert_eq!(edge(&src, 1, &out, 1, 72), (0, 0), "{what}: plates");
    assert_eq!(font_objects(&out), 0, "{what}: fonts");
    (out, report)
}

/// A refusal of `doc`: the code, a part of the reason; the document stays as it was.
fn refuses(mut doc: Document, code: &str, why: &str, what: &str) {
    let before = saved(&doc);
    match run(&mut doc, &plan(), &Limits::default()) {
        Ok(r) => panic!("{what}: translated: {r:?}"),
        Err(e) => {
            assert_eq!(e.code, code, "{what}: {e}");
            assert!(e.text.contains(why), "{what}: expected '{why}': {e}");
            assert_eq!(saved(&doc), before, "{what}: the document is as it was");
        }
    }
}

/// Page `t3` with the glyphs `procs` (codes from `a`) and the content `content`.
fn t3_page(procs: &[&[u8]], res: ifpdf_model::Dict, content: &[u8]) -> Document {
    let mut doc = only("cases.pdf", "t3");
    let names = ["a", "b", "c"];
    let named: Vec<(&str, &[u8])> = names.into_iter().zip(procs.iter().copied()).collect();
    t3_font(&mut doc, &named, &names[..procs.len()], FM, Some(res));
    set_content(&mut doc, content);
    doc
}

/// The group dictionaries of the forms of page 1.
fn form_groups(doc: &Document) -> Vec<Option<Object>> {
    page_forms(doc)
        .iter()
        .map(|(_, id)| dict(doc, *id).get(b"Group").cloned())
        .collect()
}

/// A tiling pattern on the stroke of text. The path stands in the same stream, so the pattern keeps
/// the space of its parent content stream (8.7.3.1), under a `cm` too. The plates are those of the
/// outlines of the same text with a solid stroke, put by hand under the pattern: the renderer draws
/// stroked text unlike the path of its outline.
#[test]
fn tiled_stroke_is_a_path_in_place() {
    for (cm, show) in [
        ("", "BT /F1 60 Tf 1 Tr 10 100 Td (AB) Tj ET"),
        (
            "1.5 0 0 1.5 7 3 cm ",
            "BT /F1 50 Tf 1 Tr 10 60 Td (AB) Tj ET",
        ),
    ] {
        let tiled = format!("{cm}3 w /Pattern CS /P SCN {show}");
        let (out, _) = translated_content("pattern", tiled.as_bytes());
        assert!(page_forms(&out).is_empty(), "{tiled}");
        assert_eq!(font_objects(&out), 0, "{tiled}");
        let (solid, _) = translated_content("pattern", format!("{cm}3 w {show}").as_bytes());
        let mut paths = page_data(&solid, 1);
        for (n, id) in page_forms(&solid) {
            let call = [b"/", &n[..], b" Do"].concat();
            while let Some(at) = paths.windows(call.len()).position(|w| w == call) {
                paths.splice(at..at + call.len(), data(&solid, id));
            }
        }
        let mut hand = only("cases.pdf", "pattern");
        set_content(&mut hand, &[b"/Pattern CS /P SCN ", &paths[..]].concat());
        let hand = open(&saved(&hand));
        assert!(support::ink(&hand, 1, 72) > 0, "{tiled}: an empty page");
        for ppi in [72, 300] {
            assert_eq!(edge(&hand, 1, &out, 1, ppi), (0, 0), "{tiled}: {ppi} ppi");
        }
    }
    for fill in ["1 0 0 rg", "/Pattern cs /P scn"] {
        let content =
            format!("3 w BT /F1 60 Tf 2 Tr {fill} /Pattern CS /P SCN 10 100 Td (A) Tj ET");
        let (out, _) = translated_content("pattern", content.as_bytes());
        assert!(page_forms(&out).is_empty(), "{fill}");
        let drawn = ops(&out, page_stream(&out));
        assert_eq!(drawn.iter().filter(|o| *o == b"B").count(), 1, "{fill}");
    }
}

/// After `d1` a glyph gives a shape only (Table 111), so its stroke takes the
/// nonstroking colour of the show: in the call, not in the form.
#[test]
fn d1_stroke_takes_the_fill_colour() {
    let both: &[u8] = b"1000 0 0 0 1000 1000 d1 80 w 200 200 500 500 re B";
    let line: &[u8] = b"1000 0 0 0 1000 1000 d1 80 w 200 200 500 500 re S";
    let page = |content: &[u8]| t3_page(&[both, line], Default::default(), content);
    equal(
        page(b"1 0 0 rg 0 0 1 RG BT /T9 40 Tf 10 100 Td (ab) Tj ET"),
        "B and S",
    );
    let (out, _) = equal(
        page(
            b"0 0 1 RG BT /T9 40 Tf 1 0 0 rg 10 100 Td (b) Tj 0 1 0 rg (b) Tj 0.1 0.2 0.3 0.4 k (b) \
              Tj ET",
        ),
        "three colours",
    );
    assert_eq!(page_forms(&out).len(), 1, "one form for every colour");
    let (out, _) = equal(
        page(b"1 0 0 rg 1 0 0 RG BT /T9 40 Tf 10 100 Td (b) Tj ET"),
        "equal colours",
    );
    let text = page_data(&out, 1);
    assert_eq!(count(&text, b"RG"), 1, "{}", String::from_utf8_lossy(&text));
    // A stroke along the declared box keeps its outer half.
    let edge: &[u8] = b"1000 0 0 0 1000 1000 d1 60 w 0 0 1000 1000 re S";
    let show = b"BT /T9 40 Tf 10 100 Td (a) Tj ET";
    let (out, _) = translated(t3_page(&[edge], Default::default(), show));
    let Some(Object::Array(b)) = dict(&out, page_forms(&out)[0].1).get(b"BBox").cloned() else {
        panic!("/BBox")
    };
    let b: Vec<f64> = b
        .iter()
        .map(|o| match o {
            Object::Int(i) => *i as f64,
            Object::Real(r) => r.value(),
            _ => f64::NAN,
        })
        .collect();
    assert!(
        b[0] <= -30.0 && b[1] <= -30.0 && b[2] >= 1030.0 && b[3] >= 1030.0,
        "{b:?}"
    );
    // One stream under two fill colours: the call would be right for one of them only.
    let mut doc = page(b"");
    in_form(
        &mut doc,
        b"BT /T9 40 Tf 10 100 Td (b) Tj ET",
        b"1 0 0 rg /X1 Do 0 1 0 rg /X1 Do",
    );
    refuses(doc, codes::CONTEXT, "different contexts", "two colours");
}

/// `gs` after `d1`. The keys of colour and transparency have no effect there (8.6.8, Table 111) and
/// are cut, those of the line stay, of a mixed dictionary as operators; `/SA` has none, and it and
/// the keys 8.6.8 does not name refuse.
#[test]
fn gs_in_a_d1_glyph() {
    let page = |pairs: &[(&str, Object)]| {
        t3_page(
            &[b"1000 0 0 0 1000 1000 d1 /G0 gs 200 200 500 500 re S"],
            res_with("ExtGState", "G0", Object::Dict(dict_of(pairs))),
            b"BT /T9 40 Tf 10 100 Td (a) Tj ET",
        )
    };
    let glyph = |doc: &Document| data(doc, page_forms(doc)[0].1);
    let (out, _) = equal(page(&[("LW", Object::Int(90))]), "/LW");
    assert_eq!(count(&glyph(&out), b"/G0 gs"), 1, "/LW stays");
    let (out, _) = translated(page(&[("ca", real(0.5))]));
    assert_eq!(count(&glyph(&out), b"gs"), 0, "/ca is cut");
    let dash = Object::Array(vec![Object::Int(150), Object::Int(120)]);
    let mut mixed = page(&[]);
    let width = mixed
        .batch(|b| b.add(Put::Object(Object::Int(90))))
        .unwrap();
    let state = dict_of(&[
        ("LW", Object::Ref(width)),
        ("LC", Object::Int(1)),
        ("LJ", Object::Int(2)),
        ("ML", real(1.5)),
        ("D", Object::Array(vec![dash, Object::Int(60)])),
        ("ca", real(0.5)),
    ]);
    t3_font(
        &mut mixed,
        &[("a", b"1000 0 0 0 1000 1000 d1 /G0 gs 200 200 500 500 re S")],
        &["a"],
        FM,
        Some(res_with("ExtGState", "G0", Object::Dict(state))),
    );
    let (out, _) = equal(mixed, "mixed");
    let text = glyph(&out);
    assert_eq!(count(&text, b"gs"), 0, "mixed");
    for operator in [&b"90 w"[..], b"1 J", b"2 j", b"1.5 M", b"[150 120] 60 d"] {
        let shown = String::from_utf8_lossy(&text);
        assert_eq!(count(&text, operator), 1, "{shown}");
    }
    let adjust = page(&[("SA", Object::Bool(true)), ("ca", real(0.5))]);
    refuses(adjust, codes::NOT_READY, "/SA beside /ca", "/SA");
    let op = page(&[("op", Object::Bool(true))]);
    refuses(op, codes::NOT_READY, "/op", "/op");
}

/// A Type 3 glyph of several paints is one object (11.7.4.4, 9.3.8): in a transparent show, and at
/// `TK` false where a `d0` glyph is transparent itself, its form is a knockout group; elsewhere
/// the form is the plain one.
#[test]
fn type3_glyph_of_two_paints_is_one_object() {
    let d1: &[u8] = b"1000 0 0 0 1000 1000 d1 0 0 600 600 re f 300 300 600 600 re f";
    let d0: &[u8] = b"1000 0 d0 1 0 0 rg 0 0 600 600 re f 0 1 0 rg 300 300 600 600 re f";
    let inks: &[u8] = b"1000 0 d0 0 1 0 0 k 0 0 600 600 re f 1 0 0 0 k 300 300 600 600 re f";
    let half = || [("ca", real(0.5)), ("CA", real(0.5))];
    let yes = || Object::Bool(true);
    let show: &[u8] = b"/G gs BT /T9 40 Tf 10 100 Td (a) Tj ET";
    let page = |proc: &[u8], pairs: &[(&str, Object)], content: &[u8]| {
        let mut doc = t3_page(&[proc], Default::default(), content);
        state(&mut doc, "G", pairs);
        doc
    };
    let grouped = |doc: Document, what: &str| {
        let (out, _) = equal(doc, what);
        let group = Object::Dict(dict_of(&[("S", name("Transparency")), ("K", yes())]));
        assert_eq!(form_groups(&out), [Some(group)], "{what}");
    };
    grouped(page(d1, &half(), show), "d1, TK true");
    let [ca, stroke] = half();
    let off = [ca, stroke, ("TK", Object::Bool(false))];
    grouped(page(d0, &off, show), "d0, TK false");
    // `Tr` does not choose the alpha of a Type 3 glyph.
    grouped(
        page(
            d1,
            &[("ca", real(0.5)), ("CA", real(1.0))],
            b"/G gs BT /T9 40 Tf 1 Tr 10 100 Td (a) Tj ET",
        ),
        "d1 at 1 Tr",
    );
    grouped(
        page(
            b"1000 0 0 0 1000 1000 d1 80 w 200 200 500 500 re S",
            &[("ca", real(1.0)), ("CA", real(0.5))],
            show,
        ),
        "d1 S at CA 0.5",
    );
    let over = [
        ("ca", real(0.5)),
        ("CA", real(0.5)),
        ("op", yes()),
        ("OPM", Object::Int(1)),
    ];
    grouped(page(inks, &over, show), "two inks under op");
    // One `Do` of a form with two paints is two paints.
    let mut doc = only("cases.pdf", "t3");
    let two = b"0 0 600 600 re f 300 300 600 600 re f";
    let form = put_form(&mut doc, 1000, Default::default(), two);
    let res = res_with("XObject", "Fm", Object::Ref(form));
    t3_font(
        &mut doc,
        &[("a", b"1000 0 d0 /Fm Do")],
        &["a"],
        FM,
        Some(res),
    );
    set_content(&mut doc, show);
    state(&mut doc, "G", &half());
    grouped(doc, "Do of two fills");

    // One stream called opaque and transparent: the form with the group serves both.
    let shown: &[u8] = b"BT /T9 40 Tf 10 100 Td (a) Tj ET";
    let moved = b"/X1 Do 1 0 0 1 60 0 cm /G gs /X1 Do";
    let mut doc = page(d0, &half(), b"");
    in_form(&mut doc, shown, moved);
    equal(doc, "opaque, then ca 0.5");
    // Two opaque calls, one under `op`: the plain form, no difference between them.
    let only_op = [("op", yes()), ("OPM", Object::Int(1))];
    let mut doc = page(inks, &only_op, b"");
    in_form(&mut doc, shown, moved);
    equal(doc, "opaque, then under op");
    // All three: the group would knock out inks of the last call.
    let mut doc = page(inks, &half(), b"");
    state(&mut doc, "O", &only_op);
    in_form(
        &mut doc,
        shown,
        b"/X1 Do q 1 0 0 1 60 0 cm /G gs /X1 Do Q 1 0 0 1 120 0 cm /O gs /X1 Do",
    );
    refuses(doc, codes::CONTEXT, "different contexts", "three states");

    // One paint: the plain form with the own `ca` of the glyph, and one `B` too.
    let own = |proc: &[u8], ca: f64| {
        let res = res_with("ExtGState", "O", Object::Dict(dict_of(&[("ca", real(ca))])));
        let mut doc = t3_page(&[proc], res, show);
        state(&mut doc, "G", &half());
        doc
    };
    let plain = |doc: Document, what: &str| {
        let (out, _) = equal(doc, what);
        assert_eq!(form_groups(&out), [None], "{what}");
    };
    let one = own(b"1000 0 d0 /O gs 0 0 600 600 re f", 0.25);
    plain(one, "one fill with its own ca");
    let one = b"1000 0 0 0 1000 1000 d1 80 w 200 200 500 500 re B";
    plain(page(one, &half(), show), "one B");
    // An opaque show beside a transparent one keeps the plain form.
    let (out, _) = equal(
        page(
            d1,
            &half(),
            b"BT /T9 40 Tf 10 20 Td (a) Tj ET /G gs BT /T9 40 Tf 10 100 Td (a) Tj ET",
        ),
        "opaque beside transparent",
    );
    let mut groups: Vec<bool> = form_groups(&out).iter().map(Option::is_some).collect();
    groups.sort_unstable();
    assert_eq!(groups, [false, true], "two forms");

    // The own `ca` is applied inside and at the call, equal to that of the show or not.
    let twice = b"1000 0 d0 /O gs 0 0 600 600 re f 300 300 600 600 re f";
    let sets = "sets a transparency parameter";
    refuses(own(twice, 0.5), codes::NOT_READY, sets, "the own ca");
    // A fill and a `B` under `op` and `OP`, of the show and of the glyph.
    let fill_b = b"1000 0 d0 80 w 0 0 600 600 re f 300 300 600 600 re B";
    let both = [
        ("ca", real(0.5)),
        ("CA", real(0.5)),
        ("op", yes()),
        ("OP", yes()),
    ];
    let why = "op and OP true";
    refuses(page(fill_b, &both, show), codes::NOT_READY, why, "f B");
    let res = Object::Dict(dict_of(&[("op", yes()), ("OP", yes())]));
    let mut doc = t3_page(
        &[b"1000 0 d0 /O gs 80 w 0 0 600 600 re f 300 300 600 600 re B"],
        res_with("ExtGState", "O", res),
        show,
    );
    state(&mut doc, "G", &half());
    refuses(doc, codes::NOT_READY, why, "f B, own op");

    // An opaque show at `/TK false` (9.3.8): a group where the glyph itself is transparent.
    let off = [("TK", Object::Bool(false))];
    let first = "1000 0 d0 0 1 0 rg 0 0 600 600 re f";
    let second = "0 0 1 rg 300 300 600 600 re f";
    let fade = || Object::Dict(dict_of(&[("ca", real(0.5))]));
    let over_ink = || dict_of(&[("op", yes()), ("OP", yes()), ("OPM", Object::Int(1))]);
    let glyph = |proc: &str, res: &dyn Fn(&mut Document) -> ifpdf_model::Dict| {
        let mut doc = only("cases.pdf", "t3");
        let res = res(&mut doc);
        t3_font(&mut doc, &[("a", proc.as_bytes())], &["a"], FM, Some(res));
        set_content(&mut doc, show);
        state(&mut doc, "G", &off);
        doc
    };
    let own_fade = |_: &mut Document| res_with("ExtGState", "O", fade());
    let faded = format!("1000 0 d0 /O gs 0 1 0 rg 0 0 600 600 re f {second}");
    grouped(glyph(&faded, &own_fade), "two fills with their own ca");
    let image = |doc: &mut Document| {
        let mut add = |space: &str, bytes: &[u8], mask: Option<ObjId>| {
            let mut d = dict_of(&[
                ("Type", name("XObject")),
                ("Subtype", name("Image")),
                ("Width", Object::Int(1)),
                ("Height", Object::Int(1)),
                ("BitsPerComponent", Object::Int(8)),
                ("ColorSpace", name(space)),
            ]);
            if let Some(id) = mask {
                d.insert(Name::new("SMask"), Object::Ref(id));
            }
            let data = StreamData::Plain(ifpdf_model::Bytes::from(bytes.to_vec()));
            doc.batch(|b| b.add(Put::Stream { dict: d, data })).unwrap()
        };
        let mask = add("DeviceGray", b"\x80", None);
        res_with(
            "XObject",
            "Im",
            Object::Ref(add("DeviceRGB", b"\x00\x00\xff", Some(mask))),
        )
    };
    let proc = format!("{first} q 600 0 0 600 300 300 cm /Im Do Q");
    grouped(glyph(&proc, &image), "an image with /SMask");
    // A form with a `/Group`, with `ca` and with overprint inside.
    let form_group = |state: Object, inner: &'static [u8]| {
        move |doc: &mut Document| {
            let res = res_with("ExtGState", "O", state.clone());
            let form = put_form(doc, 1000, res, inner);
            edit(doc, form, |f| {
                let g = dict_of(&[("S", name("Transparency"))]);
                f.insert(Name::new("Group"), Object::Dict(g));
            });
            res_with("XObject", "Fm", Object::Ref(form))
        }
    };
    let inner = form_group(fade(), b"/O gs 0 0 1 rg 300 300 600 600 re f");
    grouped(glyph(&format!("{first} /Fm Do"), &inner), "a /Group");
    let inner = form_group(
        Object::Dict(over_ink()),
        b"/O gs 1 0 0 0 k 300 300 600 600 re f",
    );
    let proc = "1000 0 d0 0 1 0 0 k 0 0 600 600 re f /Fm Do";
    grouped(glyph(proc, &inner), "a /Group with op inside");
    let cell = |doc: &mut Document| {
        let numbers = |v: [i64; 4]| Object::Array(v.map(Object::Int).to_vec());
        let d = dict_of(&[
            ("PatternType", Object::Int(1)),
            ("PaintType", Object::Int(1)),
            ("TilingType", Object::Int(1)),
            ("BBox", numbers([0, 0, 20, 20])),
            ("XStep", Object::Int(20)),
            ("YStep", Object::Int(20)),
            (
                "Resources",
                Object::Dict(res_with("ExtGState", "O", fade())),
            ),
        ]);
        let data = StreamData::Plain(ifpdf_model::Bytes::from(
            b"/O gs 0 0 1 rg 0 0 20 20 re f".to_vec(),
        ));
        let id = doc.batch(|b| b.add(Put::Stream { dict: d, data })).unwrap();
        res_with("Pattern", "P", Object::Ref(id))
    };
    let proc = format!("{first} /Pattern cs /P scn 300 300 600 600 re f");
    grouped(glyph(&proc, &cell), "a cell with its own ca");
    let nested = |doc: &mut Document| {
        let inner: &[u8] = b"1000 0 d0 /O gs 0 0 1 rg 200 200 300 300 re f";
        let res = res_with("ExtGState", "O", fade());
        t3_font(doc, &[("a", inner)], &["a"], FM, Some(res));
        let page = dict(doc, doc.page(1).unwrap().unwrap().id().unwrap());
        let Some(Object::Dict(res)) = page.get(b"Resources") else {
            panic!()
        };
        let Some(Object::Dict(fonts)) = res.get(b"Font") else {
            panic!()
        };
        let font = res_with("Font", "N", fonts.get(b"T9").cloned().unwrap());
        let form = put_form(doc, 1000, font, b"BT /N 1000 Tf (a) Tj ET");
        res_with("XObject", "Fm", Object::Ref(form))
    };
    grouped(glyph(&format!("{first} /Fm Do"), &nested), "a glyph inside");

    // Overprint alone: the plain form, with one warning for the font.
    let told = |doc: Document, warnings: usize, what: &str| {
        let (out, report) = translated(doc);
        assert_eq!(form_groups(&out), [None], "{what}");
        let told = report.warnings.iter();
        let told = told.filter(|w| w.code == codes::KNOCKOUT).count();
        assert_eq!(told, warnings, "{what}");
    };
    let under = |tk: bool| {
        let mut d = over_ink();
        d.insert(Name::new("TK"), Object::Bool(tk));
        Object::Dict(d)
    };
    let mut doc = page(inks, &[], b"/O gs BT /T9 40 Tf 10 100 Td (aa) Tj ET");
    page_res(&mut doc, "ExtGState", "O", under(false));
    told(doc, 1, "two inks under op");
    let own_inks = "1000 0 d0 /O gs 0 1 0 0 k 0 0 600 600 re f 1 0 0 0 k 300 300 600 600 re f";
    let own_op = |_: &mut Document| res_with("ExtGState", "O", Object::Dict(over_ink()));
    told(glyph(own_inks, &own_op), 1, "their own op");
    let nothing = |_: &mut Document| {
        let d = dict_of(&[
            ("ca", Object::Int(1)),
            ("CA", Object::Int(1)),
            ("BM", name("Normal")),
            ("SMask", name("None")),
            ("op", Object::Bool(false)),
        ]);
        res_with("ExtGState", "O", Object::Dict(d))
    };
    told(glyph(own_inks, &nothing), 0, "keys that change nothing");
    let mut doc = page(
        inks,
        &[],
        b"q /O gs BT /T9 40 Tf 10 100 Td (a) Tj ET Q /G gs BT /T9 40 Tf 60 100 Td (a) Tj ET",
    );
    page_res(&mut doc, "ExtGState", "O", under(true));
    state(&mut doc, "G", &off);
    told(doc, 0, "the op of another show");
    // One place, run at both values of `TK`, needs both forms.
    let mut doc = glyph(&faded, &own_fade);
    in_form(&mut doc, shown, b"q /G gs /X1 Do Q 1 0 0 1 60 0 cm /X1 Do");
    refuses(doc, codes::CONTEXT, "different contexts", "both TK");
}

/// A paint in a layer that is off for printing gives a `d0` glyph no group at `/TK false`: what is
/// seen of it is opaque (ISO 32000-2, 11.4.6). A glyph shown only where nothing is seen keeps its
/// group.
#[test]
fn a_layer_that_is_off_brings_no_group() {
    let fade = "/O gs 0 0 1 rg 300 300 600 600 re f";
    let marked = format!("/OC /L BDC {fade} EMC");
    let show = "/G gs BT /T9 40 Tf 10 100 Td (a) Tj ET";
    let hidden = format!("/OC /L BDC {show} EMC /G gs BT 3 Tr /T9 40 Tf 60 100 Td (a) Tj ET");
    let half = || Object::Dict(dict_of(&[("ca", real(0.5))]));
    // The layer is on; what the glyph paints over its square; the form `/Fm`: its content, whether it
    // is in the layer, has a `/Group` or shows the glyph `fade` of the font `/N`; the page; whether the
    // glyph has a group.
    let opaque = "0 0 1 rg 300 300 600 600 re f";
    let in_layer = "/OC /L BDC /Fm Do EMC";
    for (what, on, second, form, content, group) in [
        ("marks, off", false, marked.as_str(), None, show, false),
        ("marks, on", true, &marked, None, show, true),
        (
            "a form, off",
            false,
            "/Fm Do",
            Some((fade, "layer")),
            show,
            false,
        ),
        ("the show, off", false, fade, None, &hidden, true),
        (
            "a /Group, off",
            false,
            in_layer,
            Some((opaque, "group")),
            show,
            false,
        ),
        (
            "a glyph inside, seen",
            false,
            "/Fm Do",
            Some(("BT /N 1000 Tf (a) Tj ET", "font")),
            show,
            true,
        ),
    ] {
        let mut doc = only("cases.pdf", "t3");
        let layer = put(&mut doc, dict_of(&[("Type", name("OCG"))]));
        let list = || Object::Array(vec![layer.clone()]);
        let off = if on { vec![] } else { vec![("OFF", list())] };
        let layers = dict_of(&[("OCGs", list()), ("D", Object::Dict(dict_of(&off)))]);
        support::edit_catalog(&mut doc, |c| {
            c.insert(Name::new("OCProperties"), Object::Dict(layers));
        });
        let mut res = res_with("ExtGState", "O", half());
        let marks = Object::Dict(dict_of(&[("L", layer.clone())]));
        res.insert(Name::new("Properties"), marks);
        if let Some((inner, kind)) = form {
            let own = res_with("ExtGState", "O", half());
            let id = match kind {
                "layer" => {
                    let id = put_form(&mut doc, 1000, own, inner.as_bytes());
                    edit(&mut doc, id, |f| {
                        f.insert(Name::new("OC"), layer.clone());
                    });
                    id
                }
                "group" => put_group(&mut doc, 1000, own, inner.as_bytes()),
                _ => {
                    let proc = format!("1000 0 d0 {fade}");
                    t3_font(&mut doc, &[("a", proc.as_bytes())], &["a"], FM, Some(own));
                    let page = dict(&doc, doc.page(1).unwrap().unwrap().id().unwrap());
                    let Some(Object::Dict(res)) = page.get(b"Resources") else {
                        panic!()
                    };
                    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
                        panic!()
                    };
                    let font = res_with("Font", "N", fonts.get(b"T9").cloned().unwrap());
                    put_form(&mut doc, 1000, font, inner.as_bytes())
                }
            };
            let forms = Object::Dict(dict_of(&[("Fm", Object::Ref(id))]));
            res.insert(Name::new("XObject"), forms);
        }
        let proc = format!("1000 0 d0 0 1 0 rg 0 0 600 600 re f {second}");
        t3_font(&mut doc, &[("a", proc.as_bytes())], &["a"], FM, Some(res));
        state(&mut doc, "G", &[("TK", Object::Bool(false))]);
        page_res(&mut doc, "Properties", "L", layer.clone());
        set_content(&mut doc, content.as_bytes());
        let out = if content == show {
            equal(doc, what).0
        } else {
            translated(doc).0
        };
        let groups: Vec<bool> = form_groups(&out).iter().map(Option::is_some).collect();
        assert_eq!(groups, [group], "{what}");
    }
}

/// Glyphs of a text object that overlap under `TK` and transparency are one knockout group
/// (9.3.8), when they share their state.
#[test]
fn overlapping_glyphs_are_one_group() {
    let square: &[u8] = b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f";
    let magenta: &[u8] = b"1000 0 d0 0 1 0 0 k 0 0 1000 1000 re f";
    let cyan: &[u8] = b"1000 0 d0 1 0 0 0 k 0 0 1000 1000 re f";
    let half = || vec![("ca", real(0.5)), ("CA", real(0.5))];
    let yes = || Object::Bool(true);
    let page = |procs: &[&[u8]], pairs: &[(&str, Object)], content: &[u8]| {
        let mut doc = t3_page(procs, Default::default(), content);
        state(&mut doc, "G", pairs);
        doc
    };
    let squares: &[u8] = b"/G gs 0.6 g BT /T9 40 Tf -20 Tc 10 100 Td (aa) Tj ET";
    let (_, report) = equal(page(&[square], &half(), squares), "squares");
    assert_eq!(report.knockout_groups, 1, "squares");
    let mut over = half();
    over.extend([("op", yes()), ("OPM", Object::Int(1))]);
    let inks: &[u8] = b"/G gs BT /T9 40 Tf -20 Tc 10 100 Td (ab) Tj ET";
    let (_, report) = equal(page(&[magenta, cyan], &over, inks), "two inks");
    assert_eq!(report.knockout_groups, 1, "two inks");
    // The first known name of an array of blend modes counts (Table 51).
    let blend = |mode: &str| [("BM", Object::Array(vec![name("Foo"), name(mode)]))];
    let (_, report) = equal(page(&[square], &blend("Multiply"), squares), "Multiply");
    assert_eq!(report.knockout_groups, 1, "Multiply");
    let (_, report) = equal(page(&[square], &blend("Normal"), squares), "Normal");
    assert_eq!(report.knockout_groups, 0, "Normal");
    // The drawn marks count, not the declared box.
    let wide: &[u8] = b"1000 0 0 0 300 300 d1 0 0 900 300 re f";
    let (_, report) = translated(page(&[wide], &half(), squares));
    assert_eq!(report.knockout_groups, 1, "marks beyond the d1 box");
    // The state of `"` stays in the place of its show.
    let quote = b"/G gs 0.6 g BT /T9 40 Tf 20 TL 10 100 Td (a) Tj 3 -20 (aa) \" ET";
    let doc = page(&[square], &half(), quote);
    let before = last_text_state(&doc);
    let (out, report) = equal(doc, "quote");
    assert_eq!(report.knockout_groups, 1, "quote");
    assert_eq!(last_text_state(&out)[0], before[0], "Tw, Tc, TL");
    // Outline points in mode 2: the two operators of one glyph, at `TK` false too.
    let mut doc = only("cases.pdf", "fill");
    dots_font(&mut doc);
    let mut off = half();
    off.push(("TK", Object::Bool(false)));
    state(&mut doc, "G", &off);
    set_content(&mut doc, b"/G gs BT /F1 24 Tf 2 Tr 10 100 Td (A) Tj ET");
    let (_, report) = translated(doc);
    assert_eq!(report.knockout_groups, 1, "points");

    let refuse = |doc: Document, why: &str, what: &str| {
        refuses(doc, codes::NOT_READY, why, what);
    };
    let two = b"/G gs 1 0 0 rg BT /T9 40 Tf -20 Tc 10 100 Td (a) Tj 0 1 0 rg (a) Tj ET";
    refuse(
        page(&[square], &half(), two),
        "differ in state",
        "rg between",
    );
    let own = |ca: f64| {
        let res = res_with("ExtGState", "O", Object::Dict(dict_of(&[("ca", real(ca))])));
        let mut doc = t3_page(&[b"1000 0 d0 /O gs 0 0 1000 1000 re f"], res, squares);
        state(&mut doc, "G", &half());
        doc
    };
    refuse(own(0.5), "sets a transparency parameter", "the own ca");
    let outline = |case: &str, pairs: &[(&str, Object)], content: &[u8]| {
        let mut doc = only("cases.pdf", case);
        state(&mut doc, "G", pairs);
        set_content(&mut doc, content);
        doc
    };
    let tiled = b"/G gs BT /F1 60 Tf -20 Tc /Pattern cs /P scn 10 100 Td (AB) Tj ET";
    refuse(outline("pattern", &half(), tiled), "pattern", "a pattern");
    let mut both = half();
    both.extend([("op", yes()), ("OP", yes())]);
    let stroked = b"/G gs BT /F1 60 Tf -20 Tc 2 Tr 10 100 Td (AB) Tj ET";
    refuse(outline("fill", &both, stroked), "op and OP true", "2 Tr");
}

/// A form of the box 0 0 `side` `side` with a transparency `/Group`.
fn put_group(doc: &mut Document, side: i64, res: ifpdf_model::Dict, content: &[u8]) -> ObjId {
    let form = put_form(doc, side, res, content);
    let group = dict_of(&[("S", name("Transparency"))]);
    edit(doc, form, |f| {
        f.insert(Name::new("Group"), Object::Dict(group));
    });
    form
}

/// `/BBox` of the form of a `d0` glyph cuts what lies outside it (ISO 32000-2, 8.10.2), so it holds
/// what the glyph draws in any way: the plates are those of the page that draws the content of the
/// glyph itself under `cm`. What a pattern cell and the group of a mask paint is not in it.
#[test]
fn a_glyph_keeps_what_its_form_draws() {
    type Resources<'a> = &'a dyn Fn(&mut Document) -> ifpdf_model::Dict;
    let page = |body: &str, res: Resources<'_>, twin: bool| {
        let mut doc = only("cases.pdf", "fill");
        let res = res(&mut doc);
        if twin {
            for (category, entries) in res.iter() {
                let Object::Dict(entries) = entries else {
                    panic!()
                };
                let category = String::from_utf8_lossy(category.as_bytes());
                for (key, value) in entries.iter() {
                    let key = String::from_utf8_lossy(key.as_bytes());
                    page_res(&mut doc, &category, &key, value.clone());
                }
            }
            let content = format!("q 0.04 0 0 0.04 10.3 60.7 cm {body} Q");
            set_content(&mut doc, content.as_bytes());
        } else {
            let proc = format!("1000 0 d0 {body}");
            t3_font(&mut doc, &[("a", proc.as_bytes())], &["a"], FM, Some(res));
            set_content(&mut doc, b"BT /T9 40 Tf 10.3 60.7 Td (a) Tj ET");
        }
        doc
    };
    let f1 = |doc: &Document| res_with("Font", "F1", page_font(doc, "F1"));
    let called = |form: ObjId| res_with("XObject", "Fm", Object::Ref(form));
    let filled: &[u8] = b"BT 0 g /F1 900 Tf 300 100 Td (A) Tj ET";
    let text = |doc: &mut Document| called(put_form(doc, 2020, f1(doc), filled));
    let stroked = |doc: &mut Document| {
        let wide = b"BT 0 G 150 w 1 Tr /F1 900 Tf 300 100 Td (A) Tj ET";
        called(put_form(doc, 2020, f1(doc), wide))
    };
    let grouped = |doc: &mut Document| called(put_group(doc, 2020, f1(doc), filled));
    let glyph = |doc: &mut Document| {
        let inner: &[u8] = b"1000 0 d0 1 0 0 rg 0 0 900 900 re f";
        t3_font(doc, &[("a", inner)], &["a"], FM, Some(Default::default()));
        let font = res_with("Font", "N", page_font(doc, "T9"));
        let show = b"BT /N 900 Tf 300 100 Td (a) Tj ET";
        called(put_form(doc, 2020, font, show))
    };
    // One colour: a gradient differs by a level.
    let shading = |bbox: Option<Object>| {
        let numbers = |v: &[i64]| Object::Array(v.iter().copied().map(Object::Int).collect());
        let function = dict_of(&[
            ("FunctionType", Object::Int(2)),
            ("Domain", numbers(&[0, 1])),
            ("C0", numbers(&[1, 0, 0])),
            ("C1", numbers(&[1, 0, 0])),
            ("N", Object::Int(1)),
        ]);
        let yes = Object::Bool(true);
        let mut shading = dict_of(&[
            ("ShadingType", Object::Int(2)),
            ("ColorSpace", name("DeviceRGB")),
            ("Coords", numbers(&[300, 0, 1500, 0])),
            ("Extend", Object::Array(vec![yes.clone(), yes])),
            ("Function", Object::Dict(function)),
        ]);
        if let Some(bbox) = bbox {
            shading.insert(Name::new("BBox"), bbox);
        }
        res_with("Shading", "S", Object::Dict(shading))
    };
    let clipped = |doc: &mut Document| {
        let content = b"300 130 1190 710 re W n /S sh";
        called(put_form(doc, 2020, shading(None), content))
    };
    let boxed = |doc: &mut Document| {
        let numbers = Object::Array([310, 110, 1190, 790].map(Object::Int).to_vec());
        let bbox = doc.batch(|b| b.add(Put::Object(numbers))).unwrap();
        shading(Some(Object::Ref(bbox)))
    };
    let square = "0 0.5 1 rg 0 0 200 200 re f";
    let cases: [(&str, &str, Resources<'_>); 6] = [
        ("text", "/Fm Do", &text),
        ("a Type 3 font", "/Fm Do", &glyph),
        ("a stroke", "/Fm Do", &stroked),
        ("sh under a clip", "/Fm Do", &clipped),
        ("/BBox by reference", "/S sh", &boxed),
        ("a /Group", "/Fm Do", &grouped),
    ];
    for (what, call, res) in cases {
        let body = format!("{square} {call}");
        let (out, _) = translated(page(&body, res, false));
        let (twin, _) = translated(page(&body, res, true));
        let alone = translated(page(square, res, true)).0;
        let ink = |doc: &Document| support::ink(doc, 1, 72);
        assert!(
            ink(&twin) > ink(&alone),
            "{what}: nothing beside the square"
        );
        assert_eq!(edge(&twin, 1, &out, 1, 72), (0, 0), "{what}: plates");
    }

    // Two glyphs side by side do not overlap by what stands behind a pattern or a mask, or outside
    // the `/BBox` of a shading.
    let cell = |doc: &mut Document| {
        let mut d = dict_of(&[
            ("PatternType", Object::Int(1)),
            ("PaintType", Object::Int(1)),
            ("TilingType", Object::Int(1)),
            ("XStep", Object::Int(1400)),
            ("YStep", Object::Int(1400)),
            ("Resources", Object::Dict(Default::default())),
        ]);
        let side = [0, 0, 1400, 1400].map(Object::Int).to_vec();
        d.insert(Name::new("BBox"), Object::Array(side));
        let paints = b"1 0 0 rg 0 0 1400 1400 re f".to_vec();
        let data = StreamData::Plain(ifpdf_model::Bytes::from(paints));
        let id = doc.batch(|b| b.add(Put::Stream { dict: d, data })).unwrap();
        res_with("Pattern", "P", Object::Ref(id))
    };
    let mask = |doc: &mut Document| {
        let form = put_group(doc, 4000, Default::default(), b"1 g 0 0 4000 1000 re f");
        let mask = dict_of(&[("S", name("Luminosity")), ("G", Object::Ref(form))]);
        let state = dict_of(&[("SMask", Object::Dict(mask))]);
        res_with("ExtGState", "M", Object::Dict(state))
    };
    let cases: [(&str, &str, Resources<'_>); 3] = [
        ("sh in its /BBox", "/S sh", &boxed),
        (
            "a pattern cell",
            "/Pattern cs /P scn 0 0 700 700 re f",
            &cell,
        ),
        ("a mask", "/M gs 0 0 700 700 re f", &mask),
    ];
    for (what, body, res) in cases {
        let mut doc = page(body, res, false);
        state(&mut doc, "G", &[("ca", real(0.5))]);
        set_content(&mut doc, b"/G gs BT /T9 40 Tf 10.3 60.7 Td (aa) Tj ET");
        let report = run(&mut doc, &plan(), &Limits::default());
        let groups = report.map(|r| r.knockout_groups);
        assert_eq!(groups, Ok(0), "{what}");
    }
}

/// A text object that ends without `ET`, at the end of the page or of a form or at a second `BT`,
/// is written as with it: its shows wait for `ET` under transparency.
#[test]
fn text_object_without_et_is_written() {
    let first = "BT /F1 60 Tf -20 Tc 10 100 Td (AB) Tj";
    let second = "BT /F1 60 Tf -20 Tc 10 20 Td (AB) Tj";
    let two = (
        format!("{first} {second}"),
        format!("{first} ET {second} ET"),
    );
    for (open_end, closed) in [(first.to_owned(), format!("{first} ET")), two] {
        for form in [false, true] {
            let convert = |text: &str| {
                let mut doc = only("cases.pdf", "fill");
                state(&mut doc, "G", &[("ca", real(0.5)), ("CA", real(0.5))]);
                if form {
                    in_form(&mut doc, text.as_bytes(), b"/G gs /X1 Do");
                } else {
                    set_content(&mut doc, format!("/G gs {text}").as_bytes());
                }
                translated(doc)
            };
            let what = format!("form {form}: {open_end}");
            let ((out, report), (whole, expected)) = (convert(&open_end), convert(&closed));
            assert!(support::ink(&whole, 1, 72) > 0, "{what}: an empty page");
            assert_eq!(edge(&whole, 1, &out, 1, 72), (0, 0), "{what}");
            assert_eq!(report.knockout_groups, expected.knockout_groups, "{what}");
            for id in content_streams(&out) {
                let names = ops(&out, id);
                assert!(!names.iter().any(|n| n == b"Tj"), "{what}: {names:?}");
            }
        }
    }
}

/// Text of a hidden form and a hidden Type 3 show are converted in place, the layer goes on
/// hiding them.
#[test]
fn hidden_text_is_translated() {
    for (name, limits) in [("hidden-form", (E72, E300)), ("t3-hidden", (0, E300))] {
        let (mut src, mut out, _) = translate(name);
        assert_eq!(font_objects(&out), 0, "{name}: fonts");
        assert_eq!(edge(&src, 1, &out, 1, 72), (0, 0), "{name}: the layer off");
        layer_on(&mut src);
        layer_on(&mut out);
        assert!(support::ink(&out, 1, 72) > 0, "{name}: the layer on");
        let w = worst(&src, &out);
        assert!(w.0 <= limits.0 && w.1 <= limits.1, "{name}: {w:?}");
    }
}

/// A `Tf` whose name the resources do not hold is shown in Helvetica, and so converted: as the
/// page whose resources hold Helvetica without a program.
#[test]
fn unknown_font_name_becomes_helvetica() {
    let show = b"2 w BT /Nope 60 Tf 1 Tr 10 100 Td (AB) Tj ET";
    let (out, report) = translated_content("fill", show);
    let mut doc = only("cases.pdf", "fill");
    let font = dict_of(&[
        ("Type", name("Font")),
        ("Subtype", name("Type1")),
        ("BaseFont", name("Helvetica")),
        ("Encoding", name("WinAnsiEncoding")),
    ]);
    page_res(&mut doc, "Font", "Nope", Object::Dict(font));
    set_content(&mut doc, show);
    let (named, _) = translated(doc);
    assert!(support::ink(&named, 1, 72) > 0, "an empty page");
    assert_eq!(edge(&named, 1, &out, 1, 72), (0, 0), "plates");
    assert_eq!(font_objects(&out), 0, "fonts");
    let mut subs = report
        .warnings
        .iter()
        .filter(|w| w.code == codes::SUBSTITUTED);
    let first = subs.next().expect("a warning");
    assert!(first.text.contains("Helvetica"), "{}", first.text);
    assert_eq!(first.object, None, "{}", first.text);
    assert!(subs.next().is_none(), "one warning");
    assert!(!ops(&out, page_stream(&out)).iter().any(|o| o == b"Tf"));
}

/// A repair note that changes no text operator lets the page convert: an annotation `/Rect` of
/// zero width, a font program with an unknown filter.
#[test]
fn notes_beside_the_text_do_not_refuse() {
    let mut flat = only("cases.pdf", "annot");
    let page = dict(&flat, flat.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Array(annots)) = page.get(b"Annots") else {
        panic!("/Annots")
    };
    let annot = annots[0].as_ref_id().unwrap();
    edit(&mut flat, annot, |d| {
        let rect = [10, 10, 10, 100].map(Object::Int).to_vec();
        d.insert(Name::new("Rect"), Object::Array(rect));
    });
    let mut filter = only("cases.pdf", "fill");
    let page = dict(&filter, filter.page(1).unwrap().unwrap().id().unwrap());
    let Some(Object::Dict(res)) = page.get(b"Resources") else {
        panic!()
    };
    let Some(Object::Dict(fonts)) = res.get(b"Font") else {
        panic!()
    };
    let font = dict(
        &filter,
        fonts.get(b"F1").and_then(Object::as_ref_id).unwrap(),
    );
    let descriptor = font.get(b"FontDescriptor").and_then(Object::as_ref_id);
    let program = dict(&filter, descriptor.unwrap())
        .get(b"FontFile2")
        .and_then(Object::as_ref_id)
        .unwrap();
    let raw = ifpdf_model::Bytes::from(data(&filter, program));
    let mut encoded = dict(&filter, program);
    encoded.remove(b"DecodeParms");
    encoded.insert(Name::new("Filter"), name("XXXDecode"));
    let put = Put::Stream {
        dict: encoded,
        data: StreamData::Encoded(raw.slice(0..raw.len())),
    };
    filter.batch(|b| b.put(program, put)).unwrap();
    for (what, doc) in [("/Rect", flat), ("/Filter", filter)] {
        let src = open(&saved(&doc));
        let (out, _) = translated(doc);
        let w = worst(&src, &out);
        assert!(support::ink(&src, 1, 72) > 0, "{what}: an empty page");
        assert!(w.0 <= E72 && w.1 <= E300, "{what}: {w:?}");
        assert_eq!(font_objects(&out), 0, "{what}");
    }
}

/// A document of `objects`, numbered from 1; the catalogue is the first.
fn written(objects: &[String]) -> Document {
    let size = objects.len() + 1;
    let mut file = "%PDF-1.7\n".to_owned();
    let mut table = format!("xref\n0 {size}\n0000000000 65535 f \n");
    for (i, object) in objects.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", file.len());
        file += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let xref = file.len();
    file += &format!("{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n");
    open(file.as_bytes())
}

fn written_stream(keys: &str, data: &str) -> String {
    format!(
        "<< {keys} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

/// The name of a form is the first that neither an `/XObject` it goes into nor a page that shows it
/// has; the new entries stand by holder, then by form, and `/XObject` stays in its place. Page 2 has the lower object number.
#[test]
fn a_form_name_avoids_what_its_pages_have() {
    // The names of page 1 and of page 2 that begin with `TP`, in their order, their contents and the
    // keys of their `/Resources`.
    let names = |xobjects: [&str; 2], contents: [&str; 2]| {
        let page = |n: usize| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents {} 0 R \
                 /Resources << /Font << /T 7 0 R >> {} /ProcSet [/PDF] >> >>",
                n + 4,
                xobjects[n - 1]
            )
        };
        let show = |n: usize| written_stream("", contents[n - 1]);
        let glyph = |side: u32| {
            let proc = format!("1000 0 0 0 1000 1000 d1 0 0 {side} {side} re f");
            written_stream("", &proc)
        };
        let form = "/Type /XObject /Subtype /Form /BBox [0 0 9 9]";
        let mut doc = written(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [4 0 R 3 0 R] /Count 2 >>".to_owned(),
            page(2),
            page(1),
            show(1),
            show(2),
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FirstChar 65 /LastChar 66 \
             /FontMatrix [0.001 0 0 0.001 0 0] /Widths [1000 1000] /CharProcs << /A 8 0 R /B 9 0 R >> \
             /Encoding << /Differences [65 /A /B] >> >>"
                .to_owned(),
            glyph(300),
            glyph(400),
            "<< /Old 11 0 R >>".to_owned(),
            written_stream(form, "q Q"),
        ]);
        run(&mut doc, &plan(), &Limits::default()).unwrap();
        [1, 2].map(|n| {
            let page = dict(&doc, doc.page(n).unwrap().unwrap().id().unwrap());
            let Some(Object::Dict(res)) = page.get(b"Resources") else {
                panic!("no /Resources");
            };
            let all = match res.get(b"XObject") {
                Some(Object::Ref(id)) => dict(&doc, *id),
                Some(Object::Dict(all)) => all.clone(),
                other => panic!("/XObject is {other:?}"),
            };
            let all: Vec<String> = all
                .iter()
                .map(|(name, _)| String::from_utf8_lossy(name.as_bytes()).into_owned())
                .filter(|name| name.starts_with("TP"))
                .collect();
            (
                all,
                String::from_utf8_lossy(&page_data(&doc, n)).into_owned(),
                res.iter()
                    .map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
                    .collect::<Vec<_>>(),
            )
        })
    };
    let show = |text: &str| format!("BT /T 20 Tf 10 100 Td ({text}) Tj ET");
    let (a, b, ab) = (show("A"), show("B"), show("AB"));
    let [one, two] = names(["", "/XObject << /TP1 11 0 R >>"], [&a, &ab]);
    assert_eq!(one.0, ["TP1_1"], "(a) page 1");
    assert_eq!(two.0, ["TP1", "TP1_1", "TP2"], "(a) page 2");
    assert_eq!(two.2, ["XObject", "ProcSet"], "(a) page 2");
    assert!(
        one.1.contains("/TP1_1 Do") && two.1.contains("/TP1_1 Do"),
        "(a)"
    );
    let [one, two] = names(["/XObject << /TP2 11 0 R >>", ""], [&a, &ab]);
    assert_eq!(one.0, ["TP2", "TP1"], "(b) page 1");
    assert_eq!(two.0, ["TP1", "TP2"], "(b) page 2");
    let [one, two] = names(["", ""], [&a, &format!("/TP1 Do {ab}")]);
    assert_eq!(one.0, ["TP1_1"], "(c) page 1");
    assert_eq!(two.0, ["TP1_1", "TP2"], "(c) page 2");
    let [one, two] = names(["/XObject 10 0 R"; 2], [&b, &a]);
    assert_eq!(one.0, ["TP2", "TP1"], "(d)");
    assert_eq!(one.0, two.0, "(d)");
    assert!(
        one.1.contains("/TP1 Do") && two.1.contains("/TP2 Do"),
        "(d)"
    );
}

/// Each pair of a stream and a page that runs it is in `Limits::memory`, also where nothing else of
/// the page is.
#[test]
fn the_pages_of_a_stream_are_counted() {
    let (pages, forms) = (50, 400);
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 9 9]";
    let list = |from: usize, count: usize| -> String {
        (from..from + count).map(|i| format!("{i} 0 R ")).collect()
    };
    let (first_form, first_page) = (5, 5 + forms);
    let inner: String = (0..forms)
        .map(|i| format!("/X{i} {} 0 R ", first_form + i))
        .collect();
    let calls: String = (0..forms).map(|i| format!("/X{i} Do ")).collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {pages} >>",
            list(first_page, pages)
        ),
        written_stream("", "/X Do"),
        written_stream(
            &format!("{form} /Resources << /XObject << {inner} >> >>"),
            &calls,
        ),
    ];
    objects.extend((0..forms).map(|_| written_stream(form, "q Q")));
    objects.extend((0..pages).map(|_| {
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 3 0 R \
         /Resources << /XObject << /X 4 0 R >> >> >>"
            .to_owned()
    }));
    run(&mut written(&objects), &plan(), &Limits::default()).unwrap();
    let limits = Limits {
        memory: 256 << 10,
        ..Limits::default()
    };
    let error = run(&mut written(&objects), &plan(), &limits).unwrap_err();
    assert_eq!(error.code, codes::LIMIT, "{error}");
    assert!(error.text.contains("memory"), "{error}");
}

/// The `/FontMatrix` of a Type 3 font is copied into the form of each glyph, and each copy is in
/// `Limits::bytes`: under one bound two forms with a long one pass and eight do not.
#[test]
fn the_matrix_of_each_type3_form_is_counted() {
    let matrix = format!("[0.001{} 0 0 0.001 0 0]", "0".repeat(10_000));
    let turned = |text: &str| {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << /Font << /T 5 0 R >> >> >>"
                .to_owned(),
            written_stream("", &format!("BT /T 20 Tf 10 100 Td ({text}) Tj ET")),
            format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FirstChar 65 \
                 /LastChar 72 /FontMatrix {matrix} /Widths [{}] /CharProcs << {} >> \
                 /Encoding << /Differences [65 /A /B /C /D /E /F /G /H] >> >>",
                "1000 ".repeat(8),
                "ABCDEFGH"
                    .chars()
                    .zip(6..)
                    .map(|(c, n)| format!("/{c} {n} 0 R "))
                    .collect::<String>(),
            ),
        ];
        objects.extend((1..=8).map(|side| {
            let proc = format!("1000 0 0 0 1000 1000 d1 0 0 {side}00 {side}00 re f");
            written_stream("", &proc)
        }));
        let limits = Limits {
            bytes: 50_000,
            ..Limits::default()
        };
        run(&mut written(&objects), &plan(), &limits)
    };
    assert_eq!(turned("AB").unwrap().forms, 2);
    let error = turned("ABCDEFGH").unwrap_err();
    assert_eq!(error.code, codes::LIMIT, "{error}");
    assert!(error.text.contains("bytes"), "{error}");
}

/// The forms are entered where the interpreter looks for them: past a reference to a reference, in
/// place of an `/XObject` that is none, and in the resources that a page inherits past a
/// `/Resources` that is `null`. A form with such a `/Resources` is written as one without the key.
#[test]
fn forms_are_entered_where_their_names_are_read() {
    let own = "<< /Font << /T 5 0 R >> >>";
    let with = |xobject: &str| format!("<< /Font << /T 5 0 R >> /XObject {xobject} >>");
    // `/Resources` of the page and of its parent, and the objects 7 to 9.
    let cases = [
        (
            "7 0 R",
            "null",
            ["8 0 R", "9 0 R", own],
            "a chain to /Resources",
        ),
        (
            &with("7 0 R"),
            "null",
            ["8 0 R", "<< >>", "null"],
            "a chain to /XObject",
        ),
        (
            "7 0 R",
            "null",
            [&with("8 0 R"), "9 0 R", "null"],
            "/XObject to null",
        ),
        (
            &with("77 0 R"),
            "null",
            ["null"; 3],
            "/XObject to no object",
        ),
        (
            &with("7 0 R"),
            "null",
            ["<< /Length 0 >> stream\n\nendstream", "null", "null"],
            "/XObject to a stream",
        ),
        ("null", own, ["null"; 3], "/Resources null"),
        ("7 0 R", own, ["null"; 3], "/Resources to null"),
    ];
    for (page, parent, rest, what) in cases {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!("<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources {parent} >>"),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                 /Resources {page} >>"
            ),
            written_stream("", "BT /T 20 Tf 10 100 Td (A) Tj ET"),
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FirstChar 65 /LastChar 65 \
             /FontMatrix [0.001 0 0 0.001 0 0] /Widths [1000] /CharProcs << /A 6 0 R >> \
             /Encoding << /Differences [65 /A] >> >>"
                .to_owned(),
            written_stream("", "1000 0 0 0 1000 1000 d1 0 0 300 300 re f"),
        ];
        objects.extend(rest.map(str::to_owned));
        let mut doc = written(&objects);
        let report = run(&mut doc, &plan(), &Limits::default()).unwrap();
        assert_eq!(report.forms, 1, "{what}");
        let doc = open(&saved(&doc));
        assert!(count(&page_data(&doc, 1), b"/TP1 Do") == 1, "{what}");
        let page = doc.page(1).unwrap().unwrap();
        let found = page
            .resources()
            .lookup(ifpdf_model::Category::XObject, b"TP1");
        assert!(found.unwrap().value.is_some(), "{what}: the form is lost");
    }
    let form = |resources: &str| {
        let keys = format!("/Type /XObject /Subtype /Form /BBox [0 0 200 200] {resources}");
        let (doc, _) = translated(written(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << /Font << /T 6 0 R >> /XObject << /X 5 0 R >> >> >>"
                .to_owned(),
            written_stream("", "/X Do"),
            written_stream(&keys, "BT /T 20 Tf 10 100 Td (A) Tj ET"),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
            "null".to_owned(),
        ]));
        data(&doc, ObjId { num: 5, r#gen: 0 })
    };
    let without = form("");
    assert_eq!(count(&without, b"Tj"), 0);
    for resources in ["/Resources null", "/Resources 7 0 R"] {
        assert_eq!(form(resources), without, "{resources}");
    }
}
