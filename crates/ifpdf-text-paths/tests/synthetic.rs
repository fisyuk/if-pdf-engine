//! Synthetics of P1 (brief S1-55, 'Checks'): (a) plates of the source and the translation, (b) the
//! gs output, (v) structure, context, refusals, limits, determinism. Thresholds are from the first
//! run of step 6 (`review.md`, the coordinator's decisions at the two stops of P1 at step 6): (a)
//! is E(2) at 72 ppi and E(4) at 300 ppi (gs against itself gives 4: a glyph raster against an
//! outline fill), and for the cases (b) the relation E(source, ours) ≤ max(threshold, E(source, gs
//! output)): the floor is set by the glyph raster of the source, gs against its own curves gives
//! the same; (b) is E(1).
mod support;

use ifpdf_model::{Document, Name, ObjId, Object, Put, SaveOptions, StreamData};
use ifpdf_text_paths::{Invisible, Limits, Report, TextPaths, Unembedded, codes, run};
use support::{
    case, content_streams, data, dict, edge, font_objects, layer_on, live, only, only_many, open,
    ops, reachable,
};

/// Threshold (a) at 72 ppi (S1-27 A7).
const E72: u32 = 2;
/// Threshold (a) at 300 ppi (decision 1 of the coordinator at the first stop).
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

/// S1-296 P2: text in a font with a broken CMap, set inside the text object, is translated as the
/// render draws it: an unknown `/Encoding` name in the stand-in, a CMap stream with a `bfchar`
/// entry by its codes. Catches the pass leaving the show as it is, and the note of the CMap taken
/// for a repair of the text object (`transform.text_repair`).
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
    let (mut src, mut out, report) = translate("hidden-bdc");
    assert_eq!(report.hidden_glyphs, 2);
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
        // New indirect `/Resources` of a Type 3 form (the direct dictionary of the font, brief P3,
        // item 5).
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

/// Refusals of P1: stroke, a hidden form with text, invisible and unembedded without a choice, text
/// knockout (R12).
#[test]
fn refusals_keep_document() {
    let e = refused("hidden-form", &plan());
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("hidden"), "{e}");
    let e = refused("invisible", &TextPaths::default());
    assert_eq!(e.code, codes::INVISIBLE);
    let e = refused("alpha-tk", &plan());
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("knockout"), "{e}");
    // `/AF gs` (`TK false`) inside BT is ignored (ISO 32000-2 §9.3.8; brief S1-73-P3, D3):
    // `TK` at BT is true, the glyphs overlap: the knockout refusal (R12).
    let e = refused("alpha-notk", &plan());
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("knockout"), "{e}");
    let bytes = std::fs::read(support::fixture("unembedded.pdf")).unwrap();
    let mut doc = open(&bytes);
    let e = run(&mut doc, &TextPaths::default(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::UNEMBEDDED);
    assert_eq!(saved(&doc), saved(&open(&bytes)));
}

/// Brief S1-73-P3, D3: `TK` set by `gs` inside a text object is ignored, so the inner `gs`
/// may leave the text object; `TK` still counts at `BT` of the next one.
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
    // group with overlapping glyphs, refused.
    let b = [a, second].concat();
    let e = refused_content("alpha-notk", &b, |_| {});
    assert_eq!(e.code, codes::NOT_READY, "(b) {e}");
    assert!(e.text.contains("knockout"), "(b) {e}");
    // (c) `/AF gs` before the first BT: `TK` false at both BT, translated.
    let c = [b"/AF gs ".as_slice(), &b].concat();
    let mut doc = only("cases.pdf", "alpha-notk");
    set_content(&mut doc, &c);
    run(&mut doc, &plan(), &Limits::default()).expect("(c) translated");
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

/// Refusal: `/Font` in the ExtGState of the stream being translated (§8.4.5).
#[test]
fn extgstate_font_is_refused() {
    let mut doc = only("cases.pdf", "fill");
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    let f1 = {
        let p = dict(&doc, page);
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        let Some(Object::Dict(f)) = res.get(b"Font") else {
            panic!()
        };
        f.get(b"F1").cloned().unwrap()
    };
    let gs = doc
        .batch(|b| {
            let mut d = ifpdf_model::Dict::default();
            d.insert(Name::new("Font"), Object::Array(vec![f1, Object::Int(24)]));
            b.add(Put::Object(Object::Dict(d)))
        })
        .unwrap();
    edit(&mut doc, page, |p| {
        let Some(Object::Dict(res)) = p.get(b"Resources") else {
            panic!()
        };
        let mut res = res.clone();
        let mut g = ifpdf_model::Dict::default();
        g.insert(Name::new("G"), Object::Ref(gs));
        res.insert(Name::new("ExtGState"), Object::Dict(g));
        p.insert(Name::new("Resources"), Object::Dict(res));
    });
    set_content(&mut doc, b"/G gs BT /F1 24 Tf 10 100 Td (AB) Tj ET");
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("ExtGState"), "{e}");
    assert_eq!(saved(&doc), before);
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

/// T8 (brief S1-102, D3, the coordinator's ruling on Q1): a page calls a form `/X1` with its own
/// `/Resources` (`resources`) and `content`; `/F1` is in the page resources.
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

/// T8 (brief S1-102, D3): (a) `/F1` missing from a form's own resources inside `BT…ET` is taken
/// from the calling stream, as gs does (K15): the page converts. (b) With `/F1` in the form's
/// resources and a drawn kind inside `BT…ET` (`/Nope gs` with the form's `/ExtGState` present,
/// K4): refused with `codes::REPAIR`. (a) catches the K15 notes refused after their move into
/// `Outcome::repairs`; (b) an exception keyed on `Outcome::drawn` or on the code, which would let
/// the drawn kinds inside a text object convert.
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
/// nor `cm`). A show at `0 Tf` and `0 Tz` does not reach the pass: the interpreter skips it with a
/// repair.
#[test]
fn degenerate_glyph_matrix_writes_nothing() {
    for content in [
        &b"BT /F1 24 Tf 0 0 0 0 10 100 Tm (AB) Tj ET"[..],
        b"BT /F1 24 Tf 1 1 1 1 10 100 Tm (AB) Tj ET",
    ] {
        let mut doc = only("cases.pdf", "fill");
        set_content(&mut doc, content);
        let (out, report) = translated(doc);
        let what = String::from_utf8_lossy(content);
        assert_eq!(report.degenerate, 2, "{what}: glyphs AB");
        assert_eq!((report.forms, report.in_place), (0, 0), "{what}");
        assert_eq!(count(&page_data(&out, 1), b" cm"), 0, "{what}");
    }
}

/// An unembedded `Symbol` is substituted (brief S1-74, R5: PDFE Symbol, Type 1): text in outlines;
/// the translation passes, no text shows are left on the page.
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

/// Outline points are within the segment limit (security review P2): the 'A' of `dots.ttf` has 4
/// 000 point outlines and not a single segment; a limit of 4 000 is a translation, 3 999 gives
/// `transform.limit`, the document stays as it was (a fill of points writes nothing, but the
/// outline in the cache holds them).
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

/// (b) P2: cases where gs and the standard agree (`measurements.md`, 'Step 0. P2 synthetics'): for
/// `stroke-tz`, `dash` gs scales the line by the font size, for `fillstroke`, `pattern-tr6` one `B`
/// per show, for `clip-spaces` it clips everything, `hidden-clip7` is outside (b) (R10); `clip4` is
/// outside (b): in P1 both the proxy and gs against itself give 99 (`measurements.md`).
const GS_PAIRS_P2: [&str; 6] = [
    "clip7",
    "clip5",
    "note2",
    "clip-mixed",
    "clip-cm",
    "clip-ctx",
];

/// (a) P2, the render floor: the text raster and the path raster of the same outline differ in
/// `ifpdf-render`, the translation has nothing to do with it (decision 1 of the second stop of P2,
/// `measurements.md`, 'Steps 1–5'). No threshold; correctness is by structure (v) and
/// `p2_by_standard`.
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

/// Page resources: `/ExtGState /CA5 << /CA 0.5 >>`.
fn add_ca(doc: &mut Document) {
    let page = doc.page(1).unwrap().unwrap().id().unwrap();
    edit(doc, page, |d| {
        let Some(Object::Dict(res)) = d.get(b"Resources") else {
            panic!()
        };
        let mut res = res.clone();
        let mut ca = ifpdf_model::Dict::default();
        ca.insert(
            Name::new("CA"),
            Object::Real(ifpdf_model::Real::new(0.5).unwrap()),
        );
        let mut gs = ifpdf_model::Dict::default();
        gs.insert(Name::new("CA5"), Object::Dict(ca));
        res.insert(Name::new("ExtGState"), Object::Dict(gs));
        d.insert(Name::new("Resources"), Object::Dict(res));
    });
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

/// Refusals of P2 (brief, 'Refusals'): the code, the reason and the place; the document stays as it
/// was.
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
    // T17: a change 7 → 0 without a shown glyph; with a hidden glyph.
    let t17 = "inside a text object without a shown glyph";
    not_ready(
        "fill",
        b"BT /F1 24 Tf 10 100 Td 7 Tr 0 Tr (A) Tj ET",
        &none,
        t17,
    );
    not_ready(
        "hidden-clip7",
        b"BT /F1 24 Tf 10 100 Td /OC /L1 BDC 7 Tr (A) Tj EMC 0 Tr (B) Tj ET",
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
    // Stroke with a tiling pattern.
    not_ready(
        "pattern",
        b"BT /F1 60 Tf 1 Tr /Pattern CS /P SCN 10 100 Td (AB) Tj ET",
        &none,
        "tiling pattern",
    );
    // Points in mode 2 with transparency.
    not_ready(
        "fill",
        b"/CA5 gs BT /F1 24 Tf 2 Tr 10 100 Td (A) Tj ET",
        &|d| {
            dots_font(d);
            add_ca(d);
        },
        "glyph points under transparency",
    );
    // `Q` inside `BT`: CTM(ET) ≠ the CTM of the clip glyph.
    not_ready(
        "fill",
        b"q 2 0 0 2 0 0 cm BT /F1 24 Tf 7 Tr 5 50 Td (A) Tj Q ET",
        &none,
        "Q inside BT",
    );
    // R12: TK, `ca` 1, `CA` 0.5, mode 1; the boxes of the outlines do not intersect, those of the
    // strokes do.
    let knockout = "text knockout";
    not_ready(
        "fill",
        b"/CA5 gs BT /F1 24 Tf 1 Tr 20 w 8 Tc 10 100 Td (AB) Tj ET",
        &add_ca,
        knockout,
    );
    // R12 and a degenerate stroke (det(M) = 0, a path in place): its stroke overlaps the stroke of
    // the first glyph: the same refusal.
    not_ready(
        "fill",
        b"/CA5 gs BT /F1 24 Tf 1 Tr 20 w 10 100 Td (A) Tj 1 0 0 0 10 100 Tm (A) Tj ET",
        &add_ca,
        knockout,
    );
    // T17 after a shown glyph is an interpreter repair.
    let e = refused_content("fill", b"BT /F1 24 Tf 10 100 Td 7 Tr (A) Tj 0 Tr ET", none);
    assert_eq!(e.code, codes::REPAIR, "{e}");
}

/// R12 only when the strokes overlap: at `CA` 0.5 and `1 j` (r = w/2) a string spread by 40 pt is
/// translated, and the same at `8 Tc` is a refusal 'text knockout'.
#[test]
fn p2_knockout_needs_overlap() {
    let row = |tc: &str| {
        format!("/CA5 gs BT /F1 24 Tf 1 Tr 20 w 1 j {tc} Tc 10 100 Td (AB) Tj ET").into_bytes()
    };
    let mut doc = only("cases.pdf", "fill");
    add_ca(&mut doc);
    set_content(&mut doc, &row("40"));
    let (_, report) = translated(doc);
    assert_eq!(report.forms, 2);
    let e = refused_content("fill", &row("8"), add_ca);
    assert_eq!(e.code, codes::NOT_READY, "{e}");
    assert!(e.text.contains("text knockout"), "{e}");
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

/// det(M) = 0 in a stroke: a path in place and `S`, there is colourant, no degenerate ones.
#[test]
fn p2_degenerate_stroke_is_written() {
    let (out, report) =
        translated_content("fill", b"BT /F1 24 Tf 1 0 0 0 10 100 Tm 2 w 1 Tr (A) Tj ET");
    let page = page_data(&out, 1);
    assert_eq!(count(&page, b"S\n"), 1);
    assert_eq!(count(&page, b" cm"), 0);
    assert!(support::ink(&out, 1, 300) > 0);
    assert_eq!(report.degenerate, 0);
}

/// det(M) = 0 for glyphs without outlines (spaces): no clip, no refusal T18, the same in modes 5
/// and 7 (§9.3.6, 'if any'; brief P2, item 3).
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

// ---- P3: Type 3 (brief P3, 'Checks') ----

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

/// Refusals of P3 (brief, 'Refusals'): the code, a substring of the reason, a non-empty place; the
/// document stays as it was.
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
    // d1 with a stroke, with /G0 gs, with a Do of a form.
    let d1 = "d1: operator gs or a stroke";
    let e = t3_refused(
        glyph(b"1000 0 0 0 1000 1000 d1 0 0 m 500 500 l S", empty()),
        show,
    );
    check(e, nr, d1, "d1 S");
    let mut g0 = ifpdf_model::Dict::default();
    g0.insert(Name::new("LW"), Object::Int(3));
    let e = t3_refused(
        glyph(
            b"1000 0 0 0 1000 1000 d1 /G0 gs 0 0 500 500 re f",
            Some(res_with("ExtGState", "G0", Object::Dict(g0))),
        ),
        show,
    );
    check(e, nr, d1, "d1 gs");
    let e = t3_refused(
        |d: &mut Document| {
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
                            Object::Int(1000),
                            Object::Int(1000),
                        ]),
                    );
                    b.add(Put::Stream {
                        dict: f,
                        data: StreamData::Plain(ifpdf_model::Bytes::from(
                            b"0 0 500 500 re f".to_vec(),
                        )),
                    })
                })
                .unwrap();
            t3_font(
                d,
                &[("g", b"1000 0 0 0 1000 1000 d1 /Fm0 Do")],
                &["g"],
                FM,
                Some(res_with("XObject", "Fm0", Object::Ref(form))),
            )
        },
        show,
    );
    check(e, nr, "d1: Do of a form", "d1 Do of a form");
    // Hidden show (t3-hidden).
    let mut doc = only("cases.pdf", "t3-hidden");
    let before = saved(&doc);
    let e = run(&mut doc, &plan(), &Limits::default()).unwrap_err();
    assert_eq!(saved(&doc), before, "t3-hidden: the document is as it was");
    check(e, nr, "visible = false", "t3-hidden");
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
    // `Tf` in a glyph without `BT` is the same refusal of item 8 (diff review P3, 4).
    let e = t3_refused(glyph(b"1000 0 d0 /T9 1 Tf 0 0 500 500 re f", empty()), show);
    check(e, nr, text, "Tf в d0");
    // `d1` not first is a refusal with a place (diff review P3, 6).
    let e = t3_refused(
        glyph(
            b"0 0 0 0 1000 1000 d1 0 0 500 500 re f 0 0 0 0 1000 1000 d1",
            empty(),
        ),
        show,
    );
    check(e, nr, "not the first", "repeated d1");
    // TK true (the default) and /ca 0.5; with a glyph `BT` it is also R12: the refusal of the place
    // of the show comes before the refusal of the glyph (item 9, diff review P3, 2).
    for proc in [&b"1000 0 d0 0 0 500 500 re f"[..], b"1000 0 d0 BT ET"] {
        let e = t3_refused(
            |d: &mut Document| {
                glyph(proc, empty())(d);
                let page = d.page(1).unwrap().unwrap().id().unwrap();
                edit(d, page, |p| {
                    let Some(Object::Dict(res)) = p.get(b"Resources") else {
                        panic!()
                    };
                    let mut res = res.clone();
                    let mut ca = ifpdf_model::Dict::default();
                    ca.insert(
                        Name::new("ca"),
                        Object::Real(ifpdf_model::Real::new(0.5).unwrap()),
                    );
                    let mut gs = match res.get(b"ExtGState") {
                        Some(Object::Dict(g)) => g.clone(),
                        _ => ifpdf_model::Dict::default(),
                    };
                    gs.insert(Name::new("ca5"), Object::Dict(ca));
                    res.insert(Name::new("ExtGState"), Object::Dict(gs));
                    p.insert(Name::new("Resources"), Object::Dict(res));
                });
            },
            b"/ca5 gs BT /T9 40 Tf 10 100 Td (a) Tj ET",
        );
        check(e, nr, "text knockout (TK)", &String::from_utf8_lossy(proc));
    }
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
/// with `memory` along the lexical pass (diff review P3, 1); the document stays as it was.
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

/// Mode 7: the glyph is not written, its stream is not checked (diff review P3, 2): a glyph without
/// `d0`/`d1` gives no refusal.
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

/// Two direct Type 3 fonts in the `/Font` of the page (diff review P3, 3): after `q /F1 Tf Q` the
/// forms of `/F0` take a copy of their own `/Resources` (`/Z0`), not of `/F1` (`/Z1`).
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
