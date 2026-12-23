//! Text and fonts that gs 10.08 draws and the engine refused.
//!
mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::*;
use ifpdf_content::{Clip, Feature, Interpreter, NoSink, Options, Outcome, PaintKind};
use ifpdf_model::Object;

/// The text of the D4 `pdf.by_standard` clause, its start.
const ZERO_CLAUSE: &str = "showing at font size 0 or Tz 0 moves the position by Tc and Tw";

/// A non-embedded Helvetica with WinAnsiEncoding (object 5); the dictionary of D1.
const HELV: &[u8] =
    b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";

/// A non-embedded Courier: a font the page or a caller holds besides the name not found.
const COUR: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>";

/// The drawn D1 note of `/Nope`.
const D1_NOTE: &str = "Tf: resource /Font /Nope not found: Helvetica with WinAnsiEncoding";

/// The glyph events of a run and the font dictionary of each text paint.
fn shown(bytes: &[u8]) -> (Outcome, Vec<GlyphShot>, Vec<Option<Object>>) {
    let fonts = Rc::new(RefCell::new(Vec::new()));
    let seen = fonts.clone();
    let mut sink = Recorder {
        check: Some(Box::new(move |paint| {
            if let PaintKind::Text { font, .. } = &paint.kind {
                seen.borrow_mut().push(font.value.object().cloned());
            }
        })),
        ..Recorder::default()
    };
    let outcome = run_with(bytes, Options::default(), &mut sink).expect("a run without a refusal");
    let fonts = fonts.borrow().clone();
    (outcome, sink.glyphs, fonts)
}

//
//
fn show(before: &str, font: &str) -> Vec<u8> {
    format!("BT 0 0 0 1 k {before}/{font} 24 Tf 10 60 Td (Ham'`\\351\\200) Tj ET").into_bytes()
}

/// T1 (D1). Catches a Helvetica without `/Encoding` (the engine's default encoding), the operand's
/// size lost, a lookup branch ending elsewhere than D1.
///
///
///
///
#[test]
fn name_not_found_draws_helvetica() {
    let page_of = |content: Vec<u8>, resources: &[u8]| {
        Page::new(&content, resources)
            .obj(5, COUR)
            .obj(6, HELV)
            .bytes()
    };
    let in_form = |content: Vec<u8>, resources: &[u8]| {
        Page::new(b"/Fm Do", b"<< /XObject << /Fm 10 0 R >> >>")
            .obj(5, COUR)
            .obj(6, HELV)
            .obj(10, &form(&content, Some(resources), b""))
            .bytes()
    };
    // A form with `resources` called by a form whose `/Font` holds `/Nope` (Courier).
    let in_called = |content: Vec<u8>, resources: &[u8]| {
        Page::new(b"/A Do", b"<< /XObject << /A 11 0 R >> >>")
            .obj(5, COUR)
            .obj(6, HELV)
            .obj(
                11,
                &form(
                    b"/B Do",
                    Some(b"<< /Font << /Nope 5 0 R >> /XObject << /B 12 0 R >> >>"),
                    b"",
                ),
            )
            .obj(12, &form(&content, Some(resources), b""))
            .bytes()
    };
    let x: &[u8] = b"<< /Font << /X 6 0 R >> >>";
    let rows = [
        (
            "page",
            page_of(show("", "Nope"), b"<< /Font << /F 5 0 R >> >>"),
            page_of(show("", "X"), x),
        ),
        (
            "form",
            in_form(show("", "Nope"), b"<< /Font << /F 5 0 R >> >>"),
            in_form(show("", "X"), x),
        ),
        (
            "after",
            page_of(show("/F 36 Tf ", "Nope"), b"<< /Font << /F 5 0 R >> >>"),
            page_of(
                show("/F 36 Tf ", "X"),
                b"<< /Font << /F 5 0 R /X 6 0 R >> >>",
            ),
        ),
        (
            "nodict",
            page_of(show("", "Nope"), b"<< >>"),
            page_of(show("", "X"), x),
        ),
        (
            "null",
            page_of(show("", "Nope"), b"<< /Font << /Nope null >> >>"),
            page_of(show("", "X"), x),
        ),
        (
            "formres",
            in_called(show("", "Nope"), b"null"),
            in_called(show("", "X"), x),
        ),
    ];
    for (name, case, twin) in rows {
        let (outcome, glyphs, fonts) = shown(&case);
        let (twin_outcome, twin_glyphs, twin_fonts) = shown(&twin);
        assert_eq!(twin_glyphs.len(), 7, "{name}: twin {twin_glyphs:?}");
        assert_eq!(glyphs, twin_glyphs, "{name}: the glyph events");
        assert_eq!(fonts, twin_fonts, "{name}: the font dictionary");
        assert!(
            outcome
                .repairs
                .iter()
                .any(|note| note.code == "pdf.gs_repair" && note.text == D1_NOTE),
            "{name}: {:?}",
            outcome.repairs
        );
        assert!(
            outcome.drawn.iter().any(|text| text == D1_NOTE)
                && outcome
                    .repairs
                    .iter()
                    .all(|note| outcome.drawn.contains(&note.text))
                && !outcome.features.contains(&Feature::GsRepair),
            "{name}: refuses {:?}",
            outcome.repairs
        );
        assert!(twin_outcome.repairs.is_empty(), "{name}: twin");
    }
}

/// The substitute is no object of the document. One page holds the document font `4 0` (`/F`,
/// Courier) and runs `/Nope 24 Tf`: each show draws with its own font (the glyph events and
/// dictionaries of the twin with `/X` the D1 dictionary `6 0`), the Courier paints carry `4 0` of
/// the input, the substitute no object number and the mark of a stand-in, and the notes beyond the
/// twin's are the one of D1. Catches the substitute taken as an object of an in-memory PDF (`4 0`
/// there too).
#[test]
fn substitute_is_no_object_of_the_document() {
    let page = |name: &str| {
        let content = show("/F 36 Tf (Ham) Tj ", name);
        Page::parts(&[&content, b""], b"<< /Font << /F 4 0 R /X 6 0 R >> >>")
            .obj(4, COUR)
            .obj(6, HELV)
            .bytes()
    };
    let run = |bytes: &[u8]| {
        let fonts = Rc::new(RefCell::new(Vec::new()));
        let seen = fonts.clone();
        let mut sink = Recorder {
            check: Some(Box::new(move |paint| {
                if let PaintKind::Text { font, .. } = &paint.kind {
                    seen.borrow_mut().push((
                        font.value.id(),
                        font.stands_in(),
                        font.value.object().cloned(),
                    ));
                }
            })),
            ..Recorder::default()
        };
        let outcome = run_with(bytes, Options::default(), &mut sink).expect("a run");
        let fonts = fonts.borrow().clone();
        (outcome, sink.glyphs, fonts)
    };
    let (outcome, glyphs, fonts) = run(&page("Nope"));
    let (twin_outcome, twin_glyphs, twin_fonts) = run(&page("X"));
    assert_eq!(twin_glyphs.len(), 3 + 7, "twin {twin_glyphs:?}");
    assert_eq!(glyphs, twin_glyphs, "the glyph events");
    let dicts = |fonts: &[(_, bool, Option<Object>)]| -> Vec<Option<Object>> {
        fonts.iter().map(|(_, _, dict)| dict.clone()).collect()
    };
    assert_eq!(dicts(&fonts), dicts(&twin_fonts), "the font dictionaries");
    let identity = |fonts: &[(Option<ifpdf_model::ObjId>, bool, Option<Object>)]| {
        fonts
            .iter()
            .map(|(id, stands_in, _)| (*id, *stands_in))
            .collect::<Vec<_>>()
    };
    let courier = (Some(ifpdf_model::ObjId::new(4, 0)), false);
    assert_eq!(
        identity(&twin_fonts),
        [courier, (Some(ifpdf_model::ObjId::new(6, 0)), false)]
    );
    assert_eq!(identity(&fonts), [courier, (None, true)]);
    assert!(
        twin_outcome.repairs.is_empty(),
        "twin {:?}",
        twin_outcome.repairs
    );
    let repairs: Vec<(&str, &str)> = outcome
        .repairs
        .iter()
        .map(|note| (note.code, note.text.as_str()))
        .collect();
    assert_eq!(repairs, [("pdf.gs_repair", D1_NOTE)]);
    assert_eq!(outcome.warnings, twin_outcome.warnings);
    assert_eq!(outcome.drawn, [D1_NOTE]);
}

/// A Type 0 font with a non-embedded CIDFontType2 descendant, `/DW 1000`; `cmap` is
/// `Identity-H` or `Identity-V`, the vertical metrics `/DW2 [880 -1000]` by the input.
fn type0(cmap: &str) -> Vec<u8> {
    format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont /Arial /Encoding /{cmap} /DescendantFonts [<< \
         /Type /Font /Subtype /CIDFontType2 /BaseFont /Arial /CIDSystemInfo << /Registry (Adobe) \
         /Ordering (Identity) /Supplement 0 >> /DW 1000 /DW2 [880 -1000] >>] >>"
    )
    .into_bytes()
}

/// A page with the fonts `/H` (Helvetica), `/A` (Identity-H) and `/V` (Identity-V) and the text
/// object `BT 0 0 0 1 k {text} ET`.
fn fonts_page(text: &str) -> Vec<u8> {
    Page::new(
        format!("BT 0 0 0 1 k {text} ET").as_bytes(),
        b"<< /Font << /H 5 0 R /A 6 0 R /V 7 0 R >> >>",
    )
    .obj(5, HELV)
    .obj(6, &type0("Identity-H"))
    .obj(7, &type0("Identity-V"))
    .bytes()
}

/// How many `pdf.by_standard` notes of the D4 clause an outcome has.
fn zero_notes(outcome: &Outcome) -> usize {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter(|w| w.code == "pdf.by_standard" && w.text.starts_with(ZERO_CLAUSE))
        .count()
}

/// T4 (D4, a test by the standard). A show at font size 0 or `Tz 0` paints no glyph, and the
/// position moves by ISO 32000-2 9.4.4: horizontally ((w0 − Tj/1000)·Tfs + Tc + Tw)·Th, vertically
/// (w1 − Tj/1000)·Tfs + Tc + Tw, `Tw` only for the one-byte code 32 (9.3.3). Each case against its
/// twin, which places the later glyph by `Td` at the position the formula gives: the glyph events
/// are equal (no event for the zero-size codes), and the D4 note is there once exactly when the
/// later glyph is moved. Catches gs's no-advance copied, `Tw` on two-byte codes, `Th` in the
/// vertical displacement, a note without a moved glyph, a glyph event at size 0.
#[test]
fn zero_size_moves_by_the_standard() {
    // (name, case, twin, the D4 note expected)
    let rows: [(&str, &str, &str, bool); 7] = [
        // Type 1: two codes at 20 Tc move by 40: x = 10 + 40.
        (
            "type1",
            "/H 0 Tf 20 Tc 10 60 Td (oo) Tj /H 36 Tf 0 Tc (o) Tj",
            "/H 36 Tf 50 60 Td (o) Tj",
            true,
        ),
        // Type 0 Identity-H: two two-byte codes, the first of value 32: Tc each, no Tw.
        (
            "identity_h",
            "/A 0 Tf 20 Tc 7 Tw 10 60 Td <00200025> Tj /A 36 Tf 0 Tc 0 Tw <0024> Tj",
            "/A 36 Tf 50 60 Td <0024> Tj",
            true,
        ),
        // Identity-V: ty = Tc per code, upward: y = 60 + 40.
        (
            "identity_v",
            "/V 0 Tf 20 Tc 7 Tw 10 60 Td <00200025> Tj /V 36 Tf 0 Tc 0 Tw <0024> Tj",
            "/V 36 Tf 10 100 Td <0024> Tj",
            true,
        ),
        // A simple font: `Tw` on the code 32 of `(a b)`: 3·Tc + Tw = 67.
        (
            "space",
            "/H 0 Tf 20 Tc 7 Tw 10 60 Td (a b) Tj /H 36 Tf 0 Tc 0 Tw (o) Tj",
            "/H 36 Tf 77 60 Td (o) Tj",
            true,
        ),
        // A `TJ` number at size 0 shifts by −Tj/1000·Tfs·Th = 0: the two codes alone move.
        (
            "tj_number",
            "/H 0 Tf 20 Tc 10 60 Td [(o) -5000 (o)] TJ /H 36 Tf 0 Tc (o) Tj",
            "/H 36 Tf 50 60 Td (o) Tj",
            true,
        ),
        // `Tz 0` horizontally: (… + Tc)·0 = 0, no move and no note.
        (
            "tz0_h",
            "/H 36 Tf 0 Tz 20 Tc 10 60 Td (oo) Tj 100 Tz 0 Tc (o) Tj",
            "/H 36 Tf 10 60 Td (o) Tj",
            false,
        ),
        // `Tz 0` vertically: ty = w1·Tfs + Tc = −1000/1000·36 + 20 = −16 (w1 of `/DW2`).
        (
            "tz0_v",
            "/V 36 Tf 0 Tz 20 Tc 10 60 Td <0024> Tj 100 Tz 0 Tc <0025> Tj",
            "/V 36 Tf 10 44 Td <0025> Tj",
            true,
        ),
    ];
    for (name, case, twin, note) in rows {
        let (outcome, sink) = run(&fonts_page(case));
        let (twin_outcome, twin_sink) = run(&fonts_page(twin));
        assert_eq!(sink.glyphs.len(), 1, "{name}: {:?}", sink.glyphs);
        assert_eq!(sink.glyphs, twin_sink.glyphs, "{name}: the glyph events");
        assert_eq!(
            zero_notes(&outcome),
            usize::from(note),
            "{name}: {outcome:?}"
        );
        assert_eq!(zero_notes(&twin_outcome), 0, "{name}: twin");
        assert!(outcome.repairs.is_empty(), "{name}: {:?}", outcome.repairs);
        assert!(
            !has(&outcome, "pdf.content", ""),
            "{name}: {:?}",
            outcome.warnings
        );
    }
}

/// T5 (D5, the census). A form or a pattern cell repeated where only the inherited `Tc` differs:
/// the census outcome equals the full run, and both have the D4 note of the second call. Catches
/// the flag missing in `ScopeKey::of` (the form row) or in `StartKey::of` (the pattern start row):
/// the census skips the second call as a repeat and loses the note.
#[test]
fn census_keeps_the_zero_size_note_of_a_repeat() {
    let show = b"BT 10 10 Td (A) Tj /H 20 Tf (A) Tj ET";
    let fonts: &[u8] = b"<< /Font << /H 5 0 R >> >>";
    // The form `/F` called at size 0 with `Tc` 0, then 20.
    let form_row = Page::new(
        b"BT /H 0 Tf ET /F Do 20 Tc /F Do",
        b"<< /Font << /H 5 0 R >> /XObject << /F 10 0 R >> >>",
    )
    .obj(5, HELV)
    .obj(10, &form(show, Some(fonts), b""))
    .bytes();
    // The form `/Fx` sets the pattern colour and calls `/Fy` with `0 Tc`: the calls of `/Fy`
    // differ only by the `Tc` of the pattern start (the start of `/Fx`); the cell does the show.
    let cell = stream(
        b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 \
          /YStep 100 /Resources << /Font << /H 5 0 R >> >>",
        show,
    );
    let start_row = Page::new(
        b"BT /H 0 Tf ET /Fx Do 20 Tc /Fx Do",
        b"<< /Font << /H 5 0 R >> /XObject << /Fx 12 0 R >> >>",
    )
    .obj(5, HELV)
    .obj(11, &cell)
    .obj(
        12,
        &form(
            b"/Pattern cs /P scn 0 Tc /Fy Do",
            Some(b"<< /Pattern << /P 11 0 R >> /XObject << /Fy 13 0 R >> >>"),
            b"",
        ),
    )
    .obj(13, &form(b"0 0 100 100 re f", Some(b"<< >>"), b""))
    .bytes();
    for (name, bytes) in [("form", form_row), ("start", start_row)] {
        let (full, _) = run(&bytes);
        let doc = open(&bytes);
        let interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        let page = doc.page(1).expect("page 1").expect("the page is readable");
        let census = interpreter.census(&page, &mut NoSink).expect("census");
        assert_eq!(zero_notes(&full), 1, "{name}: run {full:?}");
        assert_eq!(zero_notes(&census), 1, "{name}: census {census:?}");
    }
}

/// The text clip glyphs and the clip paths of a clip chain, innermost first.
fn clip_nodes(clip: &Clip, out: &mut Vec<String>) {
    match clip {
        Clip::Page => {}
        Clip::Path { parent, ctm, .. } => {
            out.push(format!("path {:?}", ctm.exact));
            clip_nodes(parent, out);
        }
        Clip::Text { parent, glyphs, .. } => {
            for (_, glyph) in glyphs.iter() {
                out.push(format!(
                    "glyph {} {:?}",
                    glyph.code,
                    glyph.matrix.map(|m| m.exact)
                ));
            }
            clip_nodes(parent, out);
        }
    }
}

/// What a page draws, for T3: the glyphs of fonts other than Type 3 (code, width, both chains)
/// and each path paint (CTM, fill, clip); the outcome of the run.
fn drawn_of(bytes: &[u8]) -> (Outcome, Vec<String>) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let into = seen.clone();
    let mut sink = Recorder {
        check: Some(Box::new(move |paint| {
            let mut out = into.borrow_mut();
            match &paint.kind {
                PaintKind::Text { font, glyphs } if font.type3.is_none() => {
                    for glyph in glyphs.iter() {
                        out.push(format!(
                            "glyph {} {:?} {:?} {:?} {}",
                            glyph.code,
                            glyph.width,
                            glyph.matrix.map(|m| m.exact),
                            glyph.gs,
                            paint.visible
                        ));
                    }
                }
                PaintKind::Path { fill, clip, .. } => {
                    let mut nodes = Vec::new();
                    clip_nodes(&paint.state.clip, &mut nodes);
                    out.push(format!(
                        "path {:?} {fill:?} {clip:?} {} clip {nodes:?}",
                        paint.state.ctm.exact, paint.visible
                    ));
                }
                _ => {}
            }
        })),
        ..Recorder::default()
    };
    let outcome = run_with(bytes, Options::default(), &mut sink).expect("a run without a refusal");
    let drawn = seen.borrow().clone();
    (outcome, drawn)
}

/// A page with `/F` (Helvetica) and `/B` (a Type 3 font of boxes, codes 65–122, `s1118_gen.py`
/// `boxes`) and the content `0 0 0 1 k {content}`.
fn text_page(content: &[u8]) -> Vec<u8> {
    let mut body = b"0 0 0 1 k ".to_vec();
    body.extend_from_slice(content);
    Page::new(&body, b"<< /Font << /F 5 0 R /B 6 0 R >> >>")
        .obj(5, HELV)
        .obj(6, &boxes())
        .obj(7, &stream(b"", b"600 0 d0 50 0 500 700 re f"))
        .bytes()
}

/// The Type 3 font of boxes of `s1118_gen.py` (`boxes`), its procedure object 7.
fn boxes() -> Vec<u8> {
    let codes = 65..123;
    let names: Vec<&str> = codes.clone().map(|_| "/o").collect();
    let widths: Vec<&str> = codes.map(|_| "600").collect();
    format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 \
         0] /CharProcs << /o 7 0 R >> /Encoding << /Type /Encoding /Differences [65 {}] >> \
         /FirstChar 65 /LastChar 122 /Widths [{}] >>",
        names.join(" "),
        widths.join(" ")
    )
    .into_bytes()
}

/// A page whose text matrix a calling stream left at (30, 20) and whose stream of kind `kind`
/// (`glyph`, `pattern`, `annot`, `mask`) runs `content` with `/F` (Helvetica): `inherit` of
/// `s1118_more_gen.py`; `glyph2` is the two-glyph show of `s1118_review_gen.py` (width 50).
fn inherit(kind: &str, content: &[u8]) -> Vec<u8> {
    let font = b"/Resources << /Font << /F 5 0 R >> >>";
    let inner = |extra: &[u8]| {
        let mut dict = extra.to_vec();
        dict.extend_from_slice(b" /BBox [0 0 200 200] ");
        dict.extend_from_slice(font);
        stream(&dict, content)
    };
    let type3 = |proc_head: &[u8], width: &str| {
        let mut proc_body = proc_head.to_vec();
        proc_body.extend_from_slice(content);
        let dict = format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 200 200] /FontMatrix [1 0 0 1 0 0] \
             /CharProcs << /a 11 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
             /FirstChar 97 /LastChar 97 /Widths [{width}] {} >>",
            String::from_utf8_lossy(font)
        );
        (stream(b"", &proc_body), dict.into_bytes())
    };
    let page = match kind {
        "glyph" | "glyph2" => {
            let (proc_stream, dict) = if kind == "glyph" {
                type3(b"200 0 d0 ", "200")
            } else {
                type3(b"50 0 d0 ", "50")
            };
            let show: &[u8] = if kind == "glyph" {
                b"BT /T 1 Tf 30 20 Td (a) Tj ET"
            } else {
                b"BT /T 1 Tf 30 20 Td (aa) Tj ET"
            };
            Page::new(show, b"<< /Font << /T 10 0 R >> >>")
                .obj(10, &dict)
                .obj(11, &proc_stream)
        }
        "pattern" => Page::new(
            b"BT 30 20 Td ET /Pattern cs /P scn 0 0 200 200 re f",
            b"<< /Pattern << /P 10 0 R >> >>",
        )
        .obj(
            10,
            &inner(
                b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /XStep 200 /YStep 200",
            ),
        ),
        "annot" => Page::new(b"BT 30 20 Td ET", b"<< >>")
            .page_extra(b" /Annots [11 0 R]")
            .obj(10, &inner(b"/Type /XObject /Subtype /Form"))
            .obj(
                11,
                b"<< /Type /Annot /Subtype /Stamp /Rect [0 0 200 200] /F 4 /AP << /N 10 0 R >> >>",
            ),
        _ => Page::new(
            b"BT 30 20 Td ET /G gs BT 60 100 Td ET 0 0 0 1 k 0 0 200 200 re f",
            b"<< /ExtGState << /G 11 0 R >> >>",
        )
        .obj(
            10,
            &inner(b"/Type /XObject /Subtype /Form /Group << /S /Transparency /CS /DeviceGray >>"),
        )
        .obj(
            11,
            b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 10 0 R >> >>",
        ),
    };
    page.size(200).obj(5, HELV).bytes()
}

/// T3 (D3). Text operators outside a text object read as gs reads them: page 1 of each measured
/// case (`gs_p1:gs_p2` `over=0`) against its page 2 in valid PDF, by the glyphs and the path
/// paints with their clip; page 1 draws without refusing. The guard row `q_in_bt` (not measured)
/// keeps `Q` inside a text object as it is. The row `no_font` (D2, the shape of `u_notf_none`
/// and `f_page`): a show with no font set, inside and outside a text object, is skipped and
/// drawn. Catches an operator left refusing, the show moving the matrix, `TJ` showing every
/// string, a stream kind starting with another matrix, a glyph procedure with the advanced
/// matrix, a mask with the matrix at the paint, `Q` restoring the matrices inside a text object,
/// a show with no font refused.
///
#[test]
fn text_outside_a_text_object_reads_as_gs() {
    let form_page = |inner: &[u8], page: &[u8]| {
        let mut body = b"0 0 0 1 k /F 24 Tf ".to_vec();
        body.extend_from_slice(page);
        Page::new(
            &body,
            b"<< /Font << /F 5 0 R >> /XObject << /X 10 0 R >> >>",
        )
        .obj(5, HELV)
        .obj(10, &form(inner, Some(b"<< /Font << /F 5 0 R >> >>"), b""))
        .bytes()
    };
    let rows: Vec<(&str, Vec<u8>, Vec<u8>)> = vec![
        (
            "n_tj_page",
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm (Hamburg) Tj"),
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm BT (Hamburg) Tj ET"),
        ),
        (
            "n_after_keep",
            text_page(b"/F 24 Tf BT 10 40 Td (Ham) Tj ET (burg) Tj"),
            text_page(b"/F 24 Tf BT 10 40 Td (Ham) Tj (burg) Tj ET"),
        ),
        (
            "n_td_apply",
            text_page(b"/F 24 Tf 10 40 Td (Hamburg) Tj"),
            text_page(b"/F 24 Tf BT 10 40 Td (Hamburg) Tj ET"),
        ),
        (
            "n_TD",
            text_page(b"/F 24 Tf 10 40 TD (Ham) Tj T* (burg) Tj"),
            text_page(b"/F 24 Tf BT 10 40 TD (Ham) Tj T* (burg) Tj ET"),
        ),
        (
            "n_tm_apply",
            text_page(b"/F 24 Tf 1 0 0 1 10 40 Tm (Hamburg) Tj"),
            text_page(b"/F 24 Tf BT 1 0 0 1 10 40 Tm (Hamburg) Tj ET"),
        ),
        (
            "n_tstar_apply",
            text_page(b"/F 24 Tf 30 TL 1 0 0 1 10 70 cm T* (Hamburg) Tj"),
            text_page(b"/F 24 Tf 30 TL 1 0 0 1 10 70 cm BT T* (Hamburg) Tj ET"),
        ),
        (
            "n_q",
            text_page(b"/F 24 Tf 30 TL 1 0 0 1 10 70 cm (Hamburg) '"),
            text_page(b"/F 24 Tf 30 TL 1 0 0 1 10 70 cm BT (Hamburg) ' ET"),
        ),
        (
            "n_dq",
            text_page(b"/F 24 Tf 30 TL 1 0 0 1 10 70 cm 3 5 (Hamburg) \""),
            text_page(b"/F 24 Tf 30 TL 1 0 0 1 10 70 cm BT 3 5 (Hamburg) \" ET"),
        ),
        (
            "t_kern_first",
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm [(Ham) -500 (burg)] TJ"),
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm BT (Ham) Tj ET"),
        ),
        (
            "t_lead_kfirst",
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm [-500 (Ham) (burg)] TJ"),
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm BT [-500 (Ham)] TJ ET"),
        ),
        (
            "t_tjtj_same",
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm (Ham) Tj (burg) Tj"),
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm BT (Ham) Tj ET BT (burg) Tj ET"),
        ),
        (
            "t_lead_after_start",
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm [-500 (Ham)] TJ (burg) Tj"),
            text_page(b"/F 24 Tf 1 0 0 1 10 40 cm BT [-500 (Ham)] TJ ET BT (burg) Tj ET"),
        ),
        (
            "n_t3",
            text_page(b"/B 24 Tf 1 0 0 1 10 40 cm [(AB) -500 (C)] TJ"),
            text_page(b"/B 24 Tf 1 0 0 1 10 40 cm BT (AB) Tj ET"),
        ),
        (
            "n_clip7_clip",
            text_page(b"/F 48 Tf 1 0 0 1 10 40 cm 7 Tr (Hamburg) Tj 0 0 200 200 re f"),
            text_page(b"/F 48 Tf 1 0 0 1 10 40 cm BT 7 Tr (Hamburg) Tj ET 0 0 200 200 re f"),
        ),
        (
            "n_et",
            text_page(b"/F 24 Tf ET 10 10 50 50 re f"),
            text_page(b"/F 24 Tf 10 10 50 50 re f"),
        ),
        (
            "n_qQ_restored",
            text_page(b"/F 24 Tf BT 10 40 Td ET q BT 60 100 Td ET Q (Ham) Tj"),
            text_page(b"/F 24 Tf BT 10 40 Td (Ham) Tj ET"),
        ),
        (
            "n_form_cont",
            form_page(b"(burg) Tj", b"BT 10 40 Td (Ham) Tj ET /X Do"),
            text_page(b"/F 24 Tf BT 10 40 Td (Ham) Tj (burg) Tj ET"),
        ),
        (
            "i_glyph2_start",
            inherit("glyph2", b"0 0 0 1 k /F 12 Tf (Ham) Tj"),
            text_page(b"BT /F 12 Tf 60 40 Td (Ham) Tj ET BT /F 12 Tf 110 40 Td (Ham) Tj ET"),
        ),
        (
            "i_maskgs_gs",
            inherit("mask", b"1 g /F 24 Tf (Ham) Tj"),
            inherit("mask", b"1 g BT /F 24 Tf 30 20 Td (Ham) Tj ET"),
        ),
        (
            "i_pattern_ident",
            inherit("pattern", b"0 0 0 1 k /F 24 Tf (Ham) Tj"),
            inherit("pattern", b"0 0 0 1 k /F 24 Tf BT (Ham) Tj ET"),
        ),
        (
            "i_annot_ident",
            inherit("annot", b"0 0 0 1 k /F 24 Tf (Ham) Tj"),
            inherit("annot", b"0 0 0 1 k /F 24 Tf BT (Ham) Tj ET"),
        ),
        (
            "q_in_bt",
            text_page(b"/F 24 Tf BT 10 40 Td q 50 0 Td Q (Ham) Tj ET"),
            text_page(b"/F 24 Tf BT 60 40 Td (Ham) Tj ET"),
        ),
        (
            "no_font",
            text_page(b"BT 10 60 Td (Ham) Tj ET (Ham) Tj 10 10 50 50 re f"),
            text_page(b"10 10 50 50 re f"),
        ),
    ];
    for (name, case, twin) in rows {
        let (outcome, drawn) = drawn_of(&case);
        let (_, twin_drawn) = drawn_of(&twin);
        assert!(!twin_drawn.is_empty(), "{name}: the twin draws nothing");
        assert_eq!(drawn, twin_drawn, "{name}");
        assert!(
            outcome
                .repairs
                .iter()
                .all(|note| outcome.drawn.contains(&note.text))
                && !outcome.features.contains(&Feature::GsRepair),
            "{name}: refuses {:?}",
            outcome.repairs
        );
    }
}

/// B1 (D1, a bomb): 100,000 `/Nope 9 Tf` in one stream draw, and the run retains the bytes of one
/// such `Tf`: the substitute font is loaded once per run. Catches a load per `Tf`.
#[test]
fn many_names_not_found_load_one_font() {
    let page = |count: usize| {
        let mut content = b"BT ".to_vec();
        content.extend_from_slice(&b"/Nope 9 Tf ".repeat(count));
        content.extend_from_slice(b"ET");
        Page::new(&content, b"<< >>").bytes()
    };
    let started = std::time::Instant::now();
    let (many, _) = run(&page(100_000));
    let spent = started.elapsed();
    let (one, _) = run(&page(1));
    assert_eq!(many.spent.held, one.spent.held, "{spent:?}");
    assert!(
        many.drawn.iter().any(|text| text == D1_NOTE)
            && !many.features.contains(&Feature::GsRepair),
        "{:?}",
        many.repairs
    );
}

/// B3 (D4, a bomb): a 1 MB string at font size 0 with `1 Tc` paints no glyph and moves the text
/// position by 1,048,576 (ISO 32000-2 9.4.4: Tc per code, Th 1): the glyph after it equals its twin
/// placed there by `Td`. Catches an unbounded or repeated cost on the path that refused before.
#[test]
fn a_long_zero_size_string_moves_once_per_code() {
    let mut content = b"BT 0 0 0 1 k /H 0 Tf 1 Tc 10 60 Td (".to_vec();
    content.extend_from_slice(&b"a".repeat(1 << 20));
    content.extend_from_slice(b") Tj /H 10 Tf 0 Tc (o) Tj ET");
    let resources: &[u8] = b"<< /Font << /H 5 0 R >> >>";
    let case = Page::new(&content, resources).obj(5, HELV).bytes();
    let twin = Page::new(b"BT 0 0 0 1 k /H 10 Tf 1048586 60 Td (o) Tj ET", resources)
        .obj(5, HELV)
        .bytes();
    let started = std::time::Instant::now();
    let (_, sink) = run(&case);
    let spent = started.elapsed();
    let (_, twin_sink) = run(&twin);
    assert_eq!(sink.glyphs.len(), 1, "{spent:?}");
    assert_eq!(sink.glyphs, twin_sink.glyphs, "{spent:?}");
}
