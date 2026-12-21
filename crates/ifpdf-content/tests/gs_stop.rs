//! T3 of S1-121 (D5): the content kinds gs 10.08 stops on under `-dPDFSTOPONERROR` refuse in a
//! document opened with the stop variant of the gs reading, by the rows of measures `s1121_stop`
//! and `s1121_stop2` (`docs/tasks/S1-121/measurements.md`); the same document opened with the gs
//! reading draws them. No render: the refusal is decided in the interpreter's outcome. T1 of
//! S1-139 (D1): where gs ends the page content instead.
mod common;

use common::*;
use ifpdf_content::{
    Clip, ColorSpace, Feature, Interpreter, Options, Outcome, PageWork, PaintKind,
};
use ifpdf_model::{Bytes, Document, GS_CUT, GS_STOP, Limits, Purpose, Repair};

/// The page `/XObject` entries that hold `/N0`, a form painting a square (object 9).
const HOLDS: &[u8] = b"/N0 9 0 R";

/// A page 100 x 100 that runs `content` in the stream kind `kind` (as `place` of
/// `docs/tasks/S1-112/method/s1112_doc.py`), the nested stream with the `/Resources` entry `own`
/// (absent if empty); the page resources hold `xobjects` in `/XObject` and the keys `extra`.
fn place_page(kind: &str, content: &[u8], own: &[u8], xobjects: &[u8], extra: &[u8]) -> Page {
    let cat = |parts: &[&[u8]]| parts.concat();
    let own = if own.is_empty() {
        Vec::new()
    } else {
        cat(&[b" /Resources ", own])
    };
    let (call, kind_x, kind_other): (&[u8], &[u8], &[u8]) = match kind {
        "page" => (content, b"", b""),
        "form" => (b"/X Do", b" /X 5 0 R", b""),
        "pattern" => (
            b"/Pattern cs /P scn 0 0 100 100 re f",
            b"",
            b" /Pattern << /P 5 0 R >>",
        ),
        "glyph" => (
            b"BT /T 1 Tf 0 0 Td (a) Tj ET",
            b"",
            b" /Font << /T 6 0 R >>",
        ),
        "mask" => (
            b"/G gs 0 0 0 1 k 0 0 100 100 re f",
            b"",
            b" /ExtGState << /G 6 0 R >>",
        ),
        _ => unreachable!("{kind}"),
    };
    let resources = cat(&[
        b"<< /XObject << ",
        xobjects,
        kind_x,
        b" >> ",
        extra,
        kind_other,
        b" >>",
    ]);
    let page = Page::new(call, &resources).obj(9, &form(b"0 0 0 1 k 10 10 20 20 re f", None, b""));
    let nested = |dict: &[u8]| stream(&cat(&[dict, &own]), content);
    match kind {
        "page" => page,
        "form" => page.obj(5, &nested(b"/Type /XObject /Subtype /Form /BBox [0 0 100 100]")),
        "pattern" => page.obj(
            5,
            &nested(
                b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 \
                  /YStep 100",
            ),
        ),
        "glyph" => page.obj(5, &stream(b"", &cat(&[b"100 0 d0 ", content]))).obj(
            6,
            &cat(&[
                b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [1 0 0 1 0 0] \
                  /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
                  /FirstChar 97 /LastChar 97 /Widths [100]",
                &own,
                b" >>",
            ]),
        ),
        _ => page
            .obj(
                5,
                &nested(
                    b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
                      /CS /DeviceGray >>",
                ),
            )
            .obj(6, b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >>"),
    }
}

/// [`place_page`] as bytes.
fn place(kind: &str, content: &[u8], own: &[u8], xobjects: &[u8], extra: &[u8]) -> Vec<u8> {
    place_page(kind, content, own, xobjects, extra).bytes()
}

/// The outcome of page 1 with the gs reading, under its stop variant if `stop`.
fn outcome(pdf: &[u8], stop: bool) -> Outcome {
    fills(pdf, stop, true).0
}

/// The outcome of page 1 of a document opened with the gs reading (under its stop variant if
/// `stop`), the interpreter's gs reading `gs`, and the fill colour of each paint.
fn fills(pdf: &[u8], stop: bool, gs: bool) -> (Outcome, Vec<Vec<f64>>) {
    fills_with(pdf, stop, gs, Repair::off())
}

/// [`fills`] with the repair kinds `repair`.
fn fills_with(pdf: &[u8], stop: bool, gs: bool, repair: Repair) -> (Outcome, Vec<Vec<f64>>) {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = if stop {
        Document::open_gs_reading_stop(bytes, &Limits::default(), repair)
    } else {
        Document::open_gs_reading(bytes, &Limits::default(), repair)
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(gs);
    let page = doc.page(1).expect("page 1").expect("page");
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut recorder = Recorder::default();
    let into = seen.clone();
    recorder.check = Some(Box::new(move |paint| {
        into.borrow_mut().push(paint.state.fill.components.to_vec());
    }));
    let outcome = interpreter.run(&page, &mut recorder).expect("a run");
    drop(recorder);
    let fills = seen.borrow().clone();
    (outcome, fills)
}

/// The run of page 1 with the gs reading, under its stop variant if `stop`, with `options`.
fn run_page(pdf: &[u8], stop: bool, options: Options) -> (Outcome, Recorder) {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = if stop {
        Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
    } else {
        Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut sink = Recorder::default();
    let outcome = interpreter.run(&page, &mut sink).expect("a run");
    (outcome, sink)
}

/// The run of page 1 as [`run_page`] without the stop variant, with the target media `media` set
/// right after `Interpreter::new` (brief S1-172 P2, T3): the outcome and the exact CTM of each path
/// paint.
fn run_media(pdf: &[u8], media: Option<ifpdf_content::TargetMedia>) -> (Outcome, Vec<[f64; 6]>) {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
        .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_target_media(media);
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut recorder = Recorder::default();
    let into = seen.clone();
    recorder.check = Some(Box::new(move |paint| {
        if let PaintKind::Path { .. } = paint.kind {
            into.borrow_mut().push(paint.state.ctm.exact);
        }
    }));
    let outcome = interpreter.run(&page, &mut recorder).expect("a run");
    drop(recorder);
    let ctms = seen.borrow().clone();
    (outcome, ctms)
}

/// The media of T3: the 200 × 200 page itself, its matrix the identity, as the page device matrix
/// of `Options::default`.
const MEDIA_200: ifpdf_content::TargetMedia = ifpdf_content::TargetMedia {
    size: [200.0, 200.0],
    device: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
};

/// A 200 × 200 page with one printed `Watermark` at `/Rect` `rect` whose appearance fills its
/// `/BBox` [0 0 40 40]; `fixed` is its `/FixedPrint` entry, none if empty.
fn watermark(rect: &[u8], fixed: &[u8]) -> Vec<u8> {
    let mut annot = b"<< /Type /Annot /Subtype /Watermark /F 4 /AP << /N 5 0 R >> /Rect ".to_vec();
    annot.extend_from_slice(rect);
    if !fixed.is_empty() {
        annot.extend_from_slice(b" /FixedPrint ");
        annot.extend_from_slice(fixed);
    }
    annot.extend_from_slice(b" >>");
    Page::new(b"", b"<< >>")
        .size(200)
        .page_extra(b" /Annots [8 0 R]")
        .obj(8, &annot)
        .obj(
            5,
            &stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
                b"0 0 40 40 re f",
            ),
        )
        .bytes()
}

/// The notes of `outcome` with the code `code` whose text names `/FixedPrint`.
fn fixed_notes(outcome: &Outcome, code: &str) -> Vec<String> {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter(|warning| warning.code == code && warning.text.contains("/FixedPrint"))
        .map(|warning| warning.text.clone())
        .collect()
}

/// T3 of S1-172 P2 (D10c): a broken fixed print dictionary is ignored as gs ignores it (measure
/// `s1172_p2`), with a target media set: one `pdf.content` note naming the defect, no placement and
/// no refusal, the appearance where the page without the key has it.
#[test]
fn broken_fixed_print_is_ignored_as_gs_does() {
    let (_, plain) = run_media(&watermark(b"[40 40 80 80]", b""), Some(MEDIA_200));
    assert_eq!(plain.len(), 1, "the plain watermark fills once");
    for (fixed, defect) in [
        (&b"5"[..], "is not a dictionary"),
        (b"<< /Matrix [1 0 0 1 0 0] >>", "has no /Type /FixedPrint"),
        (b"<< /Type /Foo >>", "has no /Type /FixedPrint"),
        (b"<< /Type /FixedPrint /H (0.5) >>", "/H is not a number"),
        (
            b"<< /Type /FixedPrint /Matrix [1 0 0 1 0] >>",
            "/Matrix is not 6 numbers",
        ),
    ] {
        let shape = String::from_utf8_lossy(fixed);
        let (outcome, ctms) = run_media(&watermark(b"[40 40 80 80]", fixed), Some(MEDIA_200));
        let notes = fixed_notes(&outcome, "pdf.content");
        assert!(
            notes.len() == 1 && notes[0].contains(defect),
            "{shape}: {notes:?}"
        );
        assert_eq!(
            fixed_notes(&outcome, "pdf.by_standard"),
            Vec::<String>::new(),
            "{shape}"
        );
        assert!(
            !outcome.features.contains(&Feature::AnnotationFixedPrint),
            "{shape}"
        );
        assert_eq!(ctms, plain, "{shape}");
    }
}

/// T3 of S1-172 P2 (D10a, D10e): a valid fixed print dictionary is placed by the standard on the
/// target media, with one `pdf.by_standard` note, also with a null `/H`, which is the absent entry
/// (§7.3.7). Without a target media it is placed on the page's `MediaBox` (ISO 32000-2 Table 193;
/// brief S1-280 P1, S2): on this page at the origin, `/UserUnit` 1, the identity device matrix, the
/// same placement as on [`MEDIA_200`].
#[test]
fn valid_fixed_print_is_placed_on_the_media_only() {
    let valid = b"<< /Type /FixedPrint /Matrix [1 0 0 1 0 0] /H 0.25 /V 0.25 >>";
    let (outcome, ctms) = run_media(&watermark(b"[40 40 80 80]", valid), None);
    assert!(!outcome.features.contains(&Feature::AnnotationFixedPrint));
    assert_eq!(fixed_notes(&outcome, "pdf.by_standard").len(), 1);
    assert_eq!(fixed_notes(&outcome, "pdf.content"), Vec::<String>::new());
    let (_, on_media) = run_media(&watermark(b"[40 40 80 80]", valid), Some(MEDIA_200));
    assert_eq!(ctms, on_media, "the MediaBox media ≠ the same media given");
    for fixed in [&valid[..], b"<< /Type /FixedPrint /H null /V 0.25 >>"] {
        let shape = String::from_utf8_lossy(fixed);
        let (outcome, _) = run_media(&watermark(b"[40 40 80 80]", fixed), Some(MEDIA_200));
        assert_eq!(fixed_notes(&outcome, "pdf.by_standard").len(), 1, "{shape}");
        assert!(
            !outcome.features.contains(&Feature::AnnotationFixedPrint),
            "{shape}"
        );
    }
}

/// T3 of S1-172 P2 (D10b): a transformed rectangle without area, by a singular `/Matrix` or a
/// zero `/Rect` under the identity, is not drawn: one `pdf.by_standard` note, no gs repair note
/// of a zero `/Rect`, no refusal.
#[test]
fn fixed_print_without_area_draws_nothing() {
    for (rect, fixed) in [
        (
            &b"[40 40 80 80]"[..],
            &b"<< /Type /FixedPrint /Matrix [0 0 0 0 0 0] >>"[..],
        ),
        (
            b"[40 40 40 80]",
            b"<< /Type /FixedPrint /Matrix [1 0 0 1 0 0] >>",
        ),
    ] {
        let shape = String::from_utf8_lossy(fixed);
        let (outcome, ctms) = run_media(&watermark(rect, fixed), Some(MEDIA_200));
        assert!(ctms.is_empty(), "{shape}: {ctms:?}");
        assert_eq!(fixed_notes(&outcome, "pdf.by_standard").len(), 1, "{shape}");
        assert!(
            !codes(&outcome).contains(&"pdf.gs_repair"),
            "{shape}: {:?}",
            outcome.repairs
        );
        assert!(
            !outcome.features.contains(&Feature::AnnotationFixedPrint),
            "{shape}"
        );
    }
}

/// What the page does with a kind gs stops on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gs {
    /// A drawn note, no refusing one, no cut.
    Draws,
    /// The page refuses for a note that ends with the stop tail.
    Stops,
    /// A drawn note that ends with the cut tail, [`Outcome::cut`] set, no refusing note.
    Cuts,
}

/// The class of the `pdf.gs_repair` note that contains `text` on the page (`None`: none fits).
fn stops(pdf: &[u8], stop: bool, text: &str) -> Option<Gs> {
    stops_on(&outcome(pdf, stop), text)
}

/// [`stops`] on an outcome.
fn stops_on(outcome: &Outcome, text: &str) -> Option<Gs> {
    let refused = outcome.features.contains(&Feature::GsRepair);
    let noted = |tail: Option<&str>, drawn: bool| {
        outcome.repairs.iter().any(|note| {
            note.code == "pdf.gs_repair"
                && note.text.contains(text)
                && match tail {
                    Some(tail) => note.text.ends_with(tail),
                    None => !note.text.ends_with(GS_STOP) && !note.text.ends_with(GS_CUT),
                }
                && outcome.drawn.contains(&note.text) == drawn
        })
    };
    match (refused, outcome.cut.is_some()) {
        (true, _) if noted(Some(GS_STOP), false) => Some(Gs::Stops),
        (false, true) if noted(Some(GS_CUT), true) => Some(Gs::Cuts),
        (false, _) if noted(None, true) => Some(Gs::Draws),
        _ => None,
    }
}

/// A stroked line after a `d` (measure `s1127_levels`).
const STROKE: &[u8] = b" 0 0 0 1 K 6 w 20 50 m 80 50 l S";
/// The note of a hexadecimal string with an invalid character inside an array or a dictionary
/// (brief S1-127, D1).
const HEX_ITEM: &str = "inside an array or a dictionary: no item";

/// T3. Each row: the input, the text of its note, what gs does with it (`s1121_stop`,
/// `s1121_stop2`; S1-139 `s1139_cut`: inside a text object of the page or in a Type 3 glyph gs
/// ends the page content there); without the switch every row is drawn. Catches the flag not read
/// from the document, the mask exception lost or checked on the top frame only, a class wrong at
/// a site (the closer inside and outside a text object), the stop applied without the switch,
/// and the shape of the missing name lost at its three levels: the item (a form's `Do`, null
/// against undefined), the stream's `/Resources` (a pattern cell) and the category (`scn`).
#[test]
fn content_kinds_stop_where_gs_stops() {
    const MISSING: &str = "resource /XObject /N0";
    const PATTERN: &str = "resource /Pattern /Q";
    let do_n0 = b"/N0 Do".as_slice();
    let scn = b"/Pattern cs /Q scn 0 0 50 50 re f".as_slice();
    let rows: Vec<(&str, Vec<u8>, &str, Gs)> = vec![
        (
            "page: Do missing",
            place("page", do_n0, b"", b"", b""),
            MISSING,
            Gs::Stops,
        ),
        (
            "glyph: Do missing",
            place("glyph", do_n0, b"<< >>", b"", b""),
            MISSING,
            Gs::Cuts,
        ),
        (
            "mask: Do missing",
            place("mask", do_n0, b"<< >>", b"", b""),
            MISSING,
            Gs::Draws,
        ),
        (
            "form: Do missing",
            place("form", do_n0, b"<< >>", b"", b""),
            MISSING,
            Gs::Stops,
        ),
        // `mask_call_miss`: a form called from a mask group; the mask is below the top frame.
        (
            "mask: form: Do missing",
            place_page("mask", b"/F Do", b"<< /XObject << /F 7 0 R >> >>", b"", b"")
                .obj(7, &form(b"/N0 Do", Some(b"<< >>"), b""))
                .bytes(),
            MISSING,
            Gs::Draws,
        ),
        (
            "page: unknown operator",
            place("page", b"0 g Foo 10 10 20 20 re f", b"", b"", b""),
            "unknown operator Foo",
            Gs::Draws,
        ),
        // `s109-rp_hex_only`: `G` from the read-on of a bad hexadecimal string.
        (
            "page: G read on from <GG>",
            place("page", b"BT <GG> Tj ET", b"", b"", b""),
            "too few operands for G",
            Gs::Draws,
        ),
        (
            "page: ] in a text object",
            place("page", b"BT ] ET", b"", b"", b""),
            "closing delimiter ]",
            Gs::Cuts,
        ),
        (
            "page: ] outside",
            place("page", b"] 0 g 10 10 20 20 re f", b"", b"", b""),
            "closing delimiter ]",
            Gs::Stops,
        ),
        // `form_item_m`, `form_item_n`, `form_item_m_x`.
        (
            "form: item undefined",
            place(
                "form",
                do_n0,
                b"<< /XObject << /N0 99 0 R >> >>",
                HOLDS,
                b"",
            ),
            MISSING,
            Gs::Draws,
        ),
        (
            "form: item null",
            place("form", do_n0, b"<< /XObject << /N0 null >> >>", HOLDS, b""),
            MISSING,
            Gs::Stops,
        ),
        (
            "form: item undefined, page without",
            place("form", do_n0, b"<< /XObject << /N0 99 0 R >> >>", b"", b""),
            MISSING,
            Gs::Stops,
        ),
        // `patc_res_m`, `patc_res_n_x`.
        (
            "pattern: /Resources undefined",
            place("pattern", do_n0, b"99 0 R", b"", b""),
            MISSING,
            Gs::Stops,
        ),
        (
            "pattern: /Resources null",
            place("pattern", do_n0, b"null", b"", b""),
            MISSING,
            Gs::Draws,
        ),
        // `pat_cat_n`, `pat_cat_m`: the page's own `/Pattern` category (the pattern `/P` of the
        // pattern kind is not used here).
        (
            "page: scn, /Pattern null",
            place("page", scn, b"", b"", b"/Pattern null"),
            PATTERN,
            Gs::Stops,
        ),
        (
            "page: scn, /Pattern undefined",
            place("page", scn, b"", b"", b"/Pattern 99 0 R"),
            PATTERN,
            Gs::Draws,
        ),
        // S1-127, D2 (measures `s1127_stop`, `s1127_levels`, `s1127_gt`): a hexadecimal string
        // with an invalid character inside an array or a dictionary operand, in every stream
        // kind; inside a text object and a glyph gs ends the page content there (S1-139 D1), in
        // a mask gs paints as with no soft mask, which the engine draws with the soft mask
        // dropped (S1-149 D4). `d_drop`, `i_d_rest` in a mask, `t_two_closed`, `l_glyph`,
        // `g_dash` in a mask.
        (
            "page: [<4Z> 12] 0 d",
            place("page", &[b"[<4Z> 12] 0 d", STROKE].concat(), b"", b"", b""),
            HEX_ITEM,
            Gs::Stops,
        ),
        (
            "mask: inline image /D [<Z1> 0]",
            place(
                "mask",
                b"BI /W 2 /H 2 /BPC 8 /CS /G /D [<Z1> 0] ID abcd EI",
                b"",
                b"",
                b"",
            ),
            HEX_ITEM,
            Gs::Draws,
        ),
        (
            "page: TJ in a text object",
            place_page(
                "page",
                b"BT /H 12 Tf 10 50 Td [(A) <4Z> <48G5> (B)] TJ ET",
                b"",
                b"",
                b"/Font << /H 7 0 R >>",
            )
            .obj(7, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
            .bytes(),
            HEX_ITEM,
            Gs::Cuts,
        ),
        (
            "glyph: [12 <Z6>] 0 d",
            place("glyph", &[b"[12 <Z6>] 0 d", STROKE].concat(), b"", b"", b""),
            HEX_ITEM,
            Gs::Cuts,
        ),
        (
            "mask: [<G6>> 3] 0 d",
            place("mask", &[b"[<G6>> 3] 0 d", STROKE].concat(), b"", b"", b""),
            "closed by >> inside an array",
            Gs::Draws,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, text, gs) in &rows {
        let without = stops(pdf, false, text);
        let with = stops(pdf, true, text);
        if without != Some(Gs::Draws) || with != Some(*gs) {
            wrong.push(format!("{name}: without {without:?}, with {with:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T3 of S1-137 (D5, D6; measures `s1137_twin`, `s1137_skip`): a dictionary whose items do not
/// pair refuses under the switch in every stream kind; inside a text object and a Type 3 glyph
/// procedure gs ends the page content there (S1-139 D1, a cut); in a soft mask group gs keeps exit
/// code 0 on every device and paints as with no soft mask (S1-149 D4: drawn, the soft mask
/// dropped); on the page, in a form and for the inline image the note is not lenient. The `>>` note of S1-127 cuts inside a text object
/// (`t_gt_dbl`). Without the switch every row is drawn. Catches `Run::stop_repair` as the class
/// (its mask exception draws there), `Run::drawn_repair` (never refuses), the mark at page level,
/// the mark lost in a mask, the stop without the switch. The appearance of a kept annotation is drawn under the switch (`l_p_annot`,
/// `l_i_annot`: gs `pdfwrite` exits 0), flattened it refuses (diff review P1, item 1): catches
/// the kept check lost.
#[test]
fn unpaired_dictionary_stop_class() {
    const DROPPED: &str = "dictionary whose items do not pair: dropped";
    const IMAGE: &str = "inline image dictionary whose items do not pair";
    const CLOSED: &str = "closed by >> inside an array";
    let bdc = b"/P << /A >> BDC 0 0 0 1 k 10 10 20 20 re f EMC".as_slice();
    let font = |content: &[u8]| {
        place_page("page", content, b"", b"", b"/Font << /H 7 0 R >>")
            .obj(7, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
            .bytes()
    };
    // The input, the text of its note, its class under the switch, whether the note is lenient.
    let rows: Vec<(&str, Vec<u8>, &str, Gs, bool)> = vec![
        (
            "page: BDC in a text object",
            place("page", b"BT /P << /A >> BDC EMC ET", b"", b"", b""),
            DROPPED,
            Gs::Cuts,
            false,
        ),
        (
            "glyph: BDC",
            place("glyph", bdc, b"", b"", b""),
            DROPPED,
            Gs::Cuts,
            false,
        ),
        (
            "mask: BDC",
            place("mask", bdc, b"", b"", b""),
            DROPPED,
            Gs::Draws,
            false,
        ),
        (
            "page: TJ with >> at the > in a text object",
            font(b"BT /H 12 Tf 10 50 Td [(A) <G(B)>> (C)] TJ ET"),
            CLOSED,
            Gs::Cuts,
            false,
        ),
        (
            "page: BDC",
            place("page", bdc, b"", b"", b""),
            DROPPED,
            Gs::Stops,
            false,
        ),
        (
            "form: BDC",
            place("form", bdc, b"", b"", b""),
            DROPPED,
            Gs::Stops,
            false,
        ),
        (
            "page: inline image with /X",
            place(
                "page",
                b"BI /W 2 /H 2 /BPC 8 /CS /G /X ID abcd EI",
                b"",
                b"",
                b"",
            ),
            IMAGE,
            Gs::Stops,
            false,
        ),
        (
            "page: [<G6>> 3] 0 d",
            place("page", &[b"[<G6>> 3] 0 d", STROKE].concat(), b"", b"", b""),
            CLOSED,
            Gs::Stops,
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, text, gs, lenient) in &rows {
        let without = stops(pdf, false, text);
        let with = stops(pdf, true, text);
        let marked = outcome(pdf, true)
            .lenient
            .iter()
            .any(|note| note.contains(text) && note.ends_with(GS_STOP));
        let unmarked = !outcome(pdf, false)
            .lenient
            .iter()
            .any(|note| note.contains(text));
        if without != Some(Gs::Draws) || with != Some(*gs) || marked != *lenient || !unmarked {
            wrong.push(format!(
                "{name}: without {without:?}, with {with:?}, lenient {marked}, without the \
                 switch {}",
                !unmarked
            ));
        }
    }
    // The annotation alone, as the `pdfwrite` check runs it: kept, then flattened.
    let annotated = Page::new(b"", b"<< >>")
        .page_extra(b"/Annots [8 0 R]")
        .obj(
            8,
            b"<< /Type /Annot /Subtype /Stamp /Rect [10 10 90 90] /F 4 /AP << /N 5 0 R >> >>",
        )
        .obj(5, &form(bdc, None, b""))
        .bytes();
    let doc =
        Document::open_gs_reading_stop(Bytes::from(annotated), &Limits::default(), Repair::off())
            .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    for (kept, expected) in [(true, Some(Gs::Draws)), (false, Some(Gs::Stops))] {
        let list = page
            .annotations_kept(Purpose::Print, &|_| kept)
            .expect("the annotations")
            .value;
        let got = interpreter
            .annotation_inks(
                &page,
                &std::sync::Arc::new(list),
                0,
                kept,
                &mut PageWork::default(),
            )
            .map(|outcome| stops_on(&outcome, DROPPED));
        if !matches!(got, Ok(found) if found == expected) {
            wrong.push(format!("annotation kept {kept}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The class of the `pdf.gs_repair` note that contains `text` on page 1 with the gs reading, under
/// its stop variant if `stop`: `stop` (refused with the stop tail), `refused` (refused without
/// it), `drawn` (a drawn note, the page not refused), `none` (no such note) or `mixed`.
fn class(pdf: &[u8], stop: bool, text: &str) -> &'static str {
    class_on(&outcome(pdf, stop), text)
}

/// [`class`] on an outcome.
fn class_on(outcome: &Outcome, text: &str) -> &'static str {
    let refused = outcome.features.contains(&Feature::GsRepair);
    let note = outcome
        .repairs
        .iter()
        .find(|note| note.code == "pdf.gs_repair" && note.text.contains(text));
    let Some(note) = note else {
        return "none";
    };
    let drawn = outcome.drawn.contains(&note.text);
    match (refused, drawn, note.text.ends_with(GS_STOP)) {
        (true, false, true) => "stop",
        (true, false, false) => "refused",
        (false, true, false) => "drawn",
        _ => "mixed",
    }
}

/// A type 2 function 1 -> CMYK cyan (as F1 of `docs/tasks/S1-138/method/s1138_gen.py`).
const F1: &[u8] = b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>";

/// A page whose `/ColorSpace` resource `/CS0` is `space`, running `content`, with the page
/// resources `more` and the objects `objs`.
fn spaced(content: &[u8], space: &[u8], more: &[u8], objs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let resources = [
        b"<< /ColorSpace << /CS0 ".as_slice(),
        space,
        b" >> ",
        more,
        b" >>",
    ]
    .concat();
    Page::new(content, &resources).objs(objs).bytes()
}

/// `/CS0 cs` and a fill with the space's initial colour.
const CS_FILL: &[u8] = b"0 1 1 0 k /CS0 cs 10 10 50 50 re f";

/// A page drawing the image XObject 5 1 x 1, 8 bits, whose dictionary ends with `keys`.
fn image_page(keys: &[u8], data: &[u8]) -> Vec<u8> {
    let dict = [
        b"/Type /XObject /Subtype /Image /Width 1 /BitsPerComponent 8 ".as_slice(),
        keys,
    ]
    .concat();
    Page::new(
        b"q 50 0 0 50 10 10 cm /Im Do Q",
        b"<< /XObject << /Im 5 0 R >> >>",
    )
    .obj(5, &stream(&dict, data))
    .bytes()
}

/// T1 of S1-138 (rows 1 to 5): a colour space that does not parse at `cs` is skipped (stopping
/// under the switch), an image in it is not drawn (never stopping), the kept kinds and the
/// refusals outside the colour space keep refusing. Each row: the input, the text of its note, its
/// class without and with the switch (measures `s1138_spaces`, `s1138_more`, `s1138_gap`).
#[test]
fn space_parse_refusals_are_skipped_where_gs_skips() {
    let sep_s = [b"[/Separation (S) /DeviceCMYK ".as_slice(), F1, b"]"].concat();
    let sep_in_sep = [
        b"[/Separation /S [/Separation /T /DeviceCMYK ".as_slice(),
        F1,
        b"] ",
        F1,
        b"]",
    ]
    .concat();
    let inline = |cs: &[u8]| {
        [
            b"q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS ".as_slice(),
            cs,
            b" ID \xff EI Q",
        ]
        .concat()
    };
    let rows: Vec<(&str, Vec<u8>, &str, &str, &str)> = vec![
        // 1. `cs-ix_hi256`: one text of the D1 list; the class is decided at the site.
        (
            "cs: hival 256",
            spaced(CS_FILL, b"[/Indexed /DeviceCMYK 256 <FF000000>]", b"", &[]),
            "Indexed hival is not an integer",
            "drawn",
            "stop",
        ),
        // 2. `o_sepaltsep`: the inner Separation is set (S1-148 D1), a stop under the switch.
        (
            "cs: Separation alternate",
            spaced(CS_FILL, &sep_in_sep, b"", &[]),
            "Separation alternate of a Separation or DeviceN",
            "drawn",
            "stop",
        ),
        // 3. `img-ix_lkint`: an `/Indexed` table refusal in an image.
        (
            "image: lookup 5",
            image_page(b"/Height 1 /ColorSpace [/Indexed /DeviceCMYK 0 5]", b"\x00"),
            "Indexed table is neither a string nor a stream",
            "drawn",
            "drawn",
        ),
        // 4. `inl-sep_str`: the inline site; a resource it does not find is not drawn (brief
        // S1-153, D5 (e); measure `s1153_more`, `n_inline_q`).
        (
            "inline: Separation (S)",
            spaced(&inline(b"/CS0"), &sep_s, b"", &[]),
            "Separation colourant name is not a name",
            "drawn",
            "drawn",
        ),
        (
            "inline: /CS /Nope",
            spaced(&inline(b"/Nope"), &sep_s, b"", &[]),
            "resource /ColorSpace /Nope not found",
            "drawn",
            "drawn",
        ),
        // 5. An image refusal outside its colour space.
        (
            "image: no /Height",
            image_page(b"/ColorSpace /DeviceGray", b"\x00"),
            // Without the switch drawn with the note (brief S1-263, P5-3).
            "image has no /Width or /Height",
            "drawn",
            "refused",
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, text, without, with) in &rows {
        let got = (class(pdf, false, text), class(pdf, true, text));
        if got != (*without, *with) {
            wrong.push(format!("{name}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T6 of S1-172 (D6; measure `s1172_more` `lab_*`): a Lab space whose `/Range` is not 4 numbers
/// does not parse at any depth. As in gs, `cs` is skipped and the colour stays DeviceCMYK
/// magenta, the image is not drawn, and `sh` draws nothing; `cs` and `sh` stop under the switch.
/// Each row: the page, the class without and with the switch, the fills that stay (the twin with a
/// valid Lab draws one paint). Catches the `/Range` read as the default and a nested
/// refusal missed (the `/Indexed` row).
#[test]
fn lab_broken_range_does_not_parse() {
    const TEXT: &str = "Lab /Range is not an array of 4 numbers";
    const MAGENTA: [f64; 4] = [0.0, 1.0, 0.0, 0.0];
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9505 1 1.089]{range} >>]");
    let fill = b"0 1 0 0 k /CS0 cs 10 10 50 50 re f".as_slice();
    let lab_f = b"<< /FunctionType 2 /Domain [0 1] /C0 [40 -60 40] /C1 [80 60 -40] /N 1 >>";
    type Build = Box<dyn Fn(&str) -> Vec<u8>>;
    // The last member: whether the fill stays (DeviceCMYK magenta) or nothing is painted.
    let rows: Vec<(&str, Build, &str, &str, bool)> = vec![
        (
            "cs",
            Box::new(move |space| spaced(fill, space.as_bytes(), b"", &[])),
            "drawn",
            "stop",
            true,
        ),
        (
            "cs, /Indexed base",
            Box::new(move |space| {
                let indexed = format!("[/Indexed {space} 0 <808080>]");
                spaced(fill, indexed.as_bytes(), b"", &[])
            }),
            "drawn",
            "stop",
            true,
        ),
        (
            "image",
            Box::new(|space| {
                let keys = format!("/Height 1 /ColorSpace {space}");
                image_page(keys.as_bytes(), b"\x80\x80\x80")
            }),
            "drawn",
            "drawn",
            false,
        ),
        (
            "sh",
            Box::new(move |space| shaded(space.as_bytes(), lab_f, &[])),
            "drawn",
            "stop",
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, page, without, with, kept) in &rows {
        for range in [" /Range [-50 50]", " /Range [-50 50 -50 50 0]", " /Range 5"] {
            let pdf = page(&lab(range));
            let got = (class(&pdf, false, TEXT), class(&pdf, true, TEXT));
            let painted = fills(&pdf, false, true).1;
            let stays = if *kept {
                vec![MAGENTA.to_vec()]
            } else {
                Vec::new()
            };
            if got != (*without, *with) || painted != stays {
                wrong.push(format!("{name}{range}: {got:?}, {painted:?}"));
            }
        }
        let twin = fills(&page(&lab("")), false, true).1;
        if twin.len() != 1 {
            wrong.push(format!("{name} without /Range: {twin:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T1 of S1-184 (D1; measures `s1184` `sh_foo`, `sh_fooname`, `sh_ixfoo`, `sh_mask`, `s1184_mb`
/// `sh_maskb`): a shading of an unknown family at the top of its space or as the base of an
/// `/Indexed` is drawn (nothing painted) and stops under the switch; inside a soft mask group the
/// mask is dropped. An unknown family as a Separation alternate keeps its refusal under the switch (drawn with
/// the note without it, brief S1-263 P5-3); a name the
/// `/ColorSpace` resources hold reads as that resource (S1-194 D1), with no refusal. Each row: the
/// space, its `/ColorSpace` resources, the class without and with the switch on the page, then in
/// a soft mask group. Catches the arm missing (the refusal stays) and a match too wide (the
/// unmeasured alternate drawn).
#[test]
fn unknown_family_shading_stops_where_gs_stops() {
    const TEXT: &str = "sh: unknown colour space";
    let shading = |space: &str, spaces: &str| {
        format!(
            "/Shading << /Sh << /ShadingType 2 /Coords [0 0 100 0] /ColorSpace {space} \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> {spaces}"
        )
    };
    let rows = [
        ("[/Foo]", "", ("drawn", "stop"), ("drawn", "drawn")),
        ("/Foo", "", ("drawn", "stop"), ("drawn", "drawn")),
        (
            "[/Indexed [/Foo] 1 <0000>]",
            "",
            ("drawn", "stop"),
            ("drawn", "drawn"),
        ),
        (
            "[/Separation /S [/Foo] << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>]",
            "",
            ("drawn", "refused"),
            ("drawn", "refused"),
        ),
        (
            "/CS0",
            "/ColorSpace << /CS0 /DeviceGray >>",
            ("none", "none"),
            ("none", "none"),
        ),
    ];
    let mut wrong = Vec::new();
    for (space, spaces, page, mask) in rows {
        let resources = shading(space, spaces);
        let on_page = place("page", b"/Sh sh", b"", b"", resources.as_bytes());
        let own = format!("<< {resources} >>");
        let in_mask = place("mask", b"/Sh sh", own.as_bytes(), b"", b"");
        let got = |pdf: &[u8]| (class(pdf, false, TEXT), class(pdf, true, TEXT));
        if got(&on_page) != page || got(&in_mask) != mask {
            wrong.push(format!("{space}: {:?} {:?}", got(&on_page), got(&in_mask)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A paint colour as a recorder sees it: the space family, the components and the object number
/// of the pattern.
type Seen = (&'static str, Vec<f64>, Option<u32>);

/// The outcome of page 1 of a document opened with the gs reading and the repair kinds `repair`
/// (under its stop variant if `stop`), and the fill colour (the stroke colour if `stroke`) of each
/// paint.
fn colours(pdf: &[u8], stop: bool, repair: Repair, stroke: bool) -> (Outcome, Vec<Seen>) {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = if stop {
        Document::open_gs_reading_stop(bytes, &Limits::default(), repair)
    } else {
        Document::open_gs_reading(bytes, &Limits::default(), repair)
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut recorder = Recorder::default();
    let into = seen.clone();
    recorder.check = Some(Box::new(move |paint| {
        let color = if stroke {
            &paint.state.stroke
        } else {
            &paint.state.fill
        };
        let pattern = color
            .pattern
            .as_ref()
            .and_then(|pattern| pattern.id)
            .map(|id| id.num);
        into.borrow_mut()
            .push((color.space.family(), color.components.to_vec(), pattern));
    }));
    let outcome = interpreter.run(&page, &mut recorder).expect("a run");
    drop(recorder);
    let got = seen.borrow().clone();
    (outcome, got)
}

/// T1 of S1-189 (D1; measure `s1189` `pt_*`): `scn` of a shading pattern whose shading has a
/// colour space of an unknown family is skipped with a drawn note, never a stop; an unknown family
/// as a Separation alternate is skipped by the arm of every other pattern refusal (S1-263 P1-2:
/// one `pdf.content` note, no refusal, in both readings). Each row: the shading space, the class
/// without and with the switch (`None`: the `pdf.content` note). Then the relation (`pt_keep`): a
/// valid shading pattern `/Pg` set before the broken one is the colour of the fill, as with `/Pg`
/// alone. Catches the kind not passed (the refusal stays), the stop variant, the alternate row
/// noted as the unknown family row, and the broken pattern set as the colour (the relation).
#[test]
fn unknown_family_shading_pattern_is_skipped() {
    const TEXT: &str = "unknown colour space";
    let pattern = |space: &str| {
        format!(
            "/Pattern << /Pg 7 0 R /P << /PatternType 2 /Shading << /ShadingType 2 /Coords \
             [0 0 100 0] /ColorSpace {space} /Function << /FunctionType 2 /Domain [0 1] /C0 [0] \
             /C1 [1] /N 1 >> >> >> >>"
        )
    };
    let valid = format!(
        "<< /PatternType 2 /Shading << /ShadingType 2 /Coords [0 0 100 0] /ColorSpace \
         /DeviceCMYK /Function {} >> >>",
        String::from_utf8_lossy(F1)
    );
    let rows = [
        ("[/Foo]", Some(("drawn", "drawn"))),
        (
            "[/Separation /S [/Foo] << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>]",
            None,
        ),
    ];
    let mut wrong = Vec::new();
    for (space, want) in rows {
        let resources = format!("<< {} >>", pattern(space));
        let pdf = Page::new(b"/Pattern cs /P scn 0 0 100 100 re f", resources.as_bytes())
            .obj(7, valid.as_bytes())
            .bytes();
        if let Some(want) = want {
            let got = (class(&pdf, false, TEXT), class(&pdf, true, TEXT));
            if got != want {
                wrong.push(format!("{space}: {got:?}"));
            }
            continue;
        }
        for stop in [false, true] {
            let out = outcome(&pdf, stop);
            let codes: Vec<_> = out
                .warnings
                .iter()
                .chain(&out.repairs)
                .filter(|note| note.text.contains(TEXT))
                .map(|note| note.code)
                .collect();
            if codes != ["pdf.content"] || out.features.contains(&Feature::GsRepair) {
                wrong.push(format!("{space} (switch {stop}): {codes:?}"));
            }
        }
    }
    let resources = format!("<< {} >>", pattern("[/Foo]"));
    let page = |content: &[u8]| {
        Page::new(content, resources.as_bytes())
            .obj(7, valid.as_bytes())
            .bytes()
    };
    let both = page(b"/Pattern cs /Pg scn /P scn 0 0 100 100 re f");
    let alone = page(b"/Pattern cs /Pg scn 0 0 100 100 re f");
    for stop in [false, true] {
        let (_, got) = colours(&both, stop, Repair::off(), false);
        let (_, want) = colours(&alone, stop, Repair::off(), false);
        if got != want || want != [("Pattern", Vec::new(), Some(7))] {
            wrong.push(format!(
                "/Pg then /P (switch {stop}): {got:?}, /Pg: {want:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T4 of S1-172 under the switch (D4, D5; measure `s1172_main` `ca_*`, `tr_*`): `/ca` outside
/// [0, 1] is drawn and never stops, an invalid `/TR` name is drawn without the switch and stops
/// with it. Each row: the ExtGState, its note, the class without and with the switch. Catches the
/// stop and drawn notes of the ExtGState block swapped (without the switch both read as drawn).
#[test]
fn extgstate_notes_stop_where_gs_stops() {
    let content = b"/G gs 0 1 1 0 k 10 10 50 50 re f".as_slice();
    let rows = [
        (
            b"<< /ca 1.5 >>".as_slice(),
            "/ca 1.5 outside [0, 1]",
            "drawn",
            "drawn",
        ),
        (
            b"<< /TR /Foo >>".as_slice(),
            "/TR or /TR2 with an invalid name",
            "drawn",
            "stop",
        ),
    ];
    let mut wrong = Vec::new();
    for (ext, text, without, with) in rows {
        let more = [b"/ExtGState << /G ".as_slice(), ext, b" >>"].concat();
        let pdf = spaced(content, b"/DeviceCMYK", &more, &[]);
        let got = (class(&pdf, false, text), class(&pdf, true, text));
        if got != (without, with) {
            wrong.push(format!("{}: {got:?}", String::from_utf8_lossy(ext)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The sRGB profile of the repository.
const SRGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");

/// Whether the page has a note `code` containing `text` and no refused gs repair, with and without
/// the switch.
fn read_both_ways(pdf: &[u8], code: &str, text: &str) -> bool {
    [false, true].iter().all(|&stop| {
        let outcome = outcome(pdf, stop);
        has(&outcome, code, text) && !outcome.features.contains(&Feature::GsRepair)
    })
}

/// A page painting the shading 6 (a type 2 shading in `space` with the function `function`).
fn shaded(space: &[u8], function: &[u8], objs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let shading = [
        b"<< /ShadingType 2 /Coords [0 0 100 0] /ColorSpace ".as_slice(),
        space,
        b" /Function ",
        function,
        b" >>",
    ]
    .concat();
    Page::new(b"/Sh0 sh", b"<< /Shading << /Sh0 6 0 R >> >>")
        .obj(6, &shading)
        .objs(objs)
        .bytes()
}

/// T1 of S1-138 (rows 6 to 8): the readings of D3, D4, D5 hold at `cs` and nowhere else, and only
/// for the measured shapes (measures `s1138_spaces`, `s1138_more`, `s1138_third`). Catches D4
/// leaking to `sh` or to a member that is not a number, `readings` left on `repair` or drawn at
/// every registration, D5 missing.
#[test]
fn space_readings_hold_where_gs_reads() {
    const D4: &str = "DeviceRGB array with more members: read as /DeviceRGB";
    const FAMILY: &str = "unknown colour space family /DeviceRGB";
    const ALL: &str = "DeviceN with the name All";
    let rgb_fn = b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >>".as_slice();
    let one_fn = b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".as_slice();
    let dn_all = [b"[/DeviceN [/All] /DeviceCMYK ".as_slice(), F1, b"]"].concat();
    let mut wrong = Vec::new();
    // 6. `o_devarg`: read at `cs`; not for a name member; `sh` keeps the refusal under the switch
    // (without it drawn with the note, brief S1-263 P5-3).
    let pdf = spaced(CS_FILL, b"[/DeviceRGB 1]", b"", &[]);
    if !read_both_ways(&pdf, "pdf.gs_reading", D4) {
        wrong.push("cs [/DeviceRGB 1]: not read".to_string());
    }
    let pdf = spaced(CS_FILL, b"[/DeviceRGB /Foo]", b"", &[]);
    let got = (class(&pdf, false, FAMILY), class(&pdf, true, FAMILY));
    if got != ("drawn", "stop") || has(&outcome(&pdf, false), "pdf.gs_reading", D4) {
        wrong.push(format!("cs [/DeviceRGB /Foo]: {got:?}"));
    }
    let pdf = shaded(b"[/DeviceRGB 1]", rgb_fn, &[]);
    let got = (class(&pdf, false, FAMILY), class(&pdf, true, FAMILY));
    if got != ("drawn", "refused") {
        wrong.push(format!("sh [/DeviceRGB 1]: {got:?}"));
    }
    // 7. `dn_all1`: drawn at `cs`, refused at `sh` under the switch.
    let pdf = spaced(CS_FILL, &dn_all, b"", &[]);
    let got = (class(&pdf, false, ALL), class(&pdf, true, ALL));
    if got != ("drawn", "drawn") {
        wrong.push(format!("cs DeviceN [/All]: {got:?}"));
    }
    let pdf = shaded(&dn_all, one_fn, &[]);
    let got = (class(&pdf, false, ALL), class(&pdf, true, ALL));
    if got != ("drawn", "refused") {
        wrong.push(format!("sh DeviceN [/All]: {got:?}"));
    }
    // 8. `n_iccaltbad`: the `/Alternate` is not used.
    let pdf = spaced(
        CS_FILL,
        b"[/ICCBased 7 0 R]",
        b"",
        &[(7, stream(b"/N 3 /Alternate /Foo", SRGB))],
    );
    if !read_both_ways(&pdf, "pdf.content", "ICCBased /Alternate does not parse") {
        wrong.push("cs ICCBased /Alternate /Foo: not read".to_string());
    }
    // 6. `sh` in ICCBased sRGB `/N 4` (D6): refused with the `/N` text, with and without the
    // switch.
    let pdf = shaded(b"[/ICCBased 7 0 R]", F1, &[(7, stream(b"/N 4", SRGB))]);
    let got = (class(&pdf, false, N_TEXT), class(&pdf, true, N_TEXT));
    if got != ("drawn", "refused") {
        wrong.push(format!("sh ICCBased sRGB /N 4: {got:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The refusal of an ICCBased space whose `/N` disagrees with its profile.
const N_TEXT: &str = "ICCBased: /N is not equal to the number of profile channels";
/// The start of the D6 note of sRGB with `/N 4`, with and without the switch.
const D6: &str = "ICCBased /N 4 does not match the 3-component profile";
/// The too-few note of `sc`.
const FEW: &str = "too few operands for sc";

/// `/CS0 cs`, `fill sc` and a fill.
fn icc_fill(fill: &[u8], dict: &[u8], profile: &[u8]) -> Vec<u8> {
    let content = [
        b"0 1 1 0 k /CS0 cs ".as_slice(),
        fill,
        b" sc 10 10 50 50 re f",
    ]
    .concat();
    spaced(
        &content,
        b"[/ICCBased 7 0 R]",
        b"",
        &[(7, stream(dict, profile))],
    )
}

/// T1 of S1-138 (rows 9 to 11; D6 and the coordinator's ruling on it): ICCBased sRGB `/N 4` is read
/// with the profile's 3 components without the switch and as DeviceCMYK under it (measures
/// `s1138_more`, `s1138_third`, `s1138_gap` and its rerun); P is read only by an interpreter with
/// the gs reading, also from a compressed profile. Catches the fewer-than-N stop missing or applied
/// at P, P read for every interpreter user or keyed on `Document::gs_reading`, and a header read
/// that never delivers the bytes of a compressed profile.
#[test]
fn icc_count_reads_where_gs_reads() {
    let mut wrong = Vec::new();
    // 9. `icc_n4rgb_sc3`: drawn by P without the switch, too few for `/N` under it.
    let pdf = icc_fill(b"0 1 0", b"/N 4", SRGB);
    let got = (class(&pdf, false, FEW), class(&pdf, true, FEW));
    if got != ("none", "stop") {
        wrong.push(format!("0 1 0 sc: {got:?}"));
    }
    // `icc_n4rgb_sc4`: drawn both ways, the last P operands without the switch, all four as
    // DeviceCMYK under it.
    let pdf = icc_fill(b"0 0 1 0", b"/N 4", SRGB);
    let got = (class(&pdf, false, D6), class(&pdf, true, D6));
    if got != ("drawn", "drawn") {
        wrong.push(format!("0 0 1 0 sc: {got:?}"));
    }
    let (without, with) = (fills(&pdf, false, true).1, fills(&pdf, true, true).1);
    if without != [vec![0.0, 1.0, 0.0]] || with != [vec![0.0, 0.0, 1.0, 0.0]] {
        wrong.push(format!("0 0 1 0 sc: colours {without:?}, {with:?}"));
    }
    // `icc_n4rgb_sc2` (step 1): fewer than P and than N: skipped without the switch, stops under
    // it.
    let pdf = icc_fill(b"0 1", b"/N 4", SRGB);
    let got = (class(&pdf, false, FEW), class(&pdf, true, FEW));
    if got != ("drawn", "stop") {
        wrong.push(format!("0 1 sc: {got:?}"));
    }
    // 10. An interpreter without the gs reading reads by `/N`, though the document has it.
    let pdf = icc_fill(b"0 0 1 0", b"/N 4", SRGB);
    let (outcome, colours) = fills(&pdf, false, false);
    if has(&outcome, "pdf.gs_repair", D6) || colours != [vec![0.0, 0.0, 1.0, 0.0]] {
        wrong.push(format!("no gs reading: {colours:?}"));
    }
    // 11. Row 9's `0 0 1 0 sc` with the profile compressed.
    let pdf = icc_fill(
        b"0 0 1 0",
        b"/N 4 /Filter /FlateDecode",
        &ifpdf_cos::testing::zlib(SRGB),
    );
    let (outcome, colours) = fills(&pdf, false, true);
    if !has(&outcome, "pdf.gs_repair", D6) || colours != [vec![0.0, 1.0, 0.0]] {
        wrong.push(format!("compressed profile: {colours:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The name of the Separation fill space of each paint on page 1 with the gs reading, under its
/// stop variant if `stop` (`-` for another space).
fn fill_names(pdf: &[u8], stop: bool) -> Vec<String> {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = if stop {
        Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
    } else {
        Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut recorder = Recorder::default();
    let into = seen.clone();
    recorder.check = Some(Box::new(move |paint| {
        let name = match &*paint.state.fill.space {
            ColorSpace::Separation { name, .. } => String::from_utf8_lossy(name.as_bytes()).into(),
            _ => "-".to_string(),
        };
        into.borrow_mut().push(name);
    }));
    interpreter.run(&page, &mut recorder).expect("a run");
    drop(recorder);
    seen.borrow().clone()
}

/// `pdf` with the trailer `/Size` 6 for its objects 1 to 7: object 7 is above `/Size` (an in-use
/// entry, missing by ISO 32000-2 Table 15; the number equal to `/Size` is the repair kind `size`).
fn below_size(mut pdf: Vec<u8>) -> Vec<u8> {
    let at = pdf
        .windows(15)
        .position(|window| window == b"<</Size 8 /Root")
        .expect("objects 1 to 7");
    pdf[at + 8] = b'6';
    pdf
}

/// T1 of S1-148 (D1 to D4; measures `s1148`, `s1148b`): a Separation alternate at the top sets the
/// inner Separation at `cs` (a stop under the switch), an inner `/All` over a CIE-based space too,
/// and does not draw an image; a DeviceN alternate with one `/Colorants` Separation sets it
/// (S1-252 P3e); an `/Indexed` or DeviceN alternate is skipped; an integral real hival is read with a note at `cs` and
/// silently at `sh`; the D4 and D5 shapes of S1-138 read at depth 1 and refuse deeper; a member
/// above `/Size` is skipped by the standard, never a stop. The shapes the brief leaves unmeasured
/// keep the refusal under the switch (drawn with the note without it, brief S1-263 P5-3): a chain
/// of special alternates, an outer `All` or `None` over a Separation alternate (diff review P1). Catches a parse that still refuses or sets the outer space, the
/// split left kept, an image or inline image drawn through the inner space, a reading that
/// `strict` turns into a refusal, readings at depth 0 only or below depth 1, an unmeasured shape
/// read, the member miss taken for a gs stop at `cs` or in an image.
#[test]
fn alternates_and_nested_readings() {
    const INNER: &str = "Separation alternate of a Separation or DeviceN";
    const COLORANT: &str = "DeviceN alternate of a Separation or DeviceN";
    const SPLIT: &str = "alternate colour space is Indexed or DeviceN";
    const IMAGE: &str = "the image is not drawn";
    const HIVAL: &str = "Indexed hival is the real 1.0";
    const D4: &str = "DeviceRGB array with more members: read as /DeviceRGB";
    const D5: &str = "ICCBased /Alternate does not parse";
    const FAMILY: &str = "unknown colour space family /DeviceRGB";
    const ABOVE: &str = "object 7 is above /Size: missing (ISO 32000-2 Table 15)";
    const NOT_DEVICE: &str = "alternate colour space is neither device nor CIE";
    let rgb_fn = b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [0 1 0] /N 1 >>".as_slice();
    let sep_sep = [
        b"[/Separation /S [/Separation /T /DeviceCMYK ".as_slice(),
        F1,
        b"] ",
        F1,
        b"]",
    ]
    .concat();
    let mut wrong = Vec::new();
    // `alt_sepsep`: the fill is in the inner Separation /T, drawn; a stop under the switch.
    let pdf = spaced(CS_FILL, &sep_sep, b"", &[]);
    let got = (class(&pdf, false, INNER), class(&pdf, true, INNER));
    if got != ("drawn", "stop") || fill_names(&pdf, false) != ["T"] {
        wrong.push(format!(
            "cs alt_sepsep: {got:?} {:?}",
            fill_names(&pdf, false)
        ));
    }
    // S1-252 P3e `p3e_cie` `all_lab_*` (diff review M1): an inner `/All` over a Lab space is read
    // as the inner Separation, as over a device space.
    let all_lab = [
        b"[/Separation /S [/Separation /All [/Lab << /WhitePoint [0.9505 1 1.089] >>] ".as_slice(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [0 0 0] /N 1 >>] ",
        F1,
        b"]",
    ]
    .concat();
    let pdf = spaced(CS_FILL, &all_lab, b"", &[]);
    let got = (class(&pdf, false, INNER), class(&pdf, true, INNER));
    if got != ("drawn", "stop") || fill_names(&pdf, false) != ["All"] {
        wrong.push(format!(
            "cs inner /All over Lab: {got:?} {:?}",
            fill_names(&pdf, false)
        ));
    }
    // S1-252 P3e `p3e_cie` `dnsub_*` (diff review S1): a DeviceN alternate without `/Subtype`
    // whose `/Colorants` holds one Separation: that Separation is set.
    let dn_colorant = [
        b"[/Separation /S [/DeviceN [/SpotA] /DeviceCMYK ".as_slice(),
        F1,
        b" << /Colorants << /SpotA [/Separation /SpotA /DeviceCMYK ",
        F1,
        b"] >> >>] ",
        F1,
        b"]",
    ]
    .concat();
    let pdf = spaced(CS_FILL, &dn_colorant, b"", &[]);
    let got = (class(&pdf, false, COLORANT), class(&pdf, true, COLORANT));
    if got != ("drawn", "stop") || fill_names(&pdf, false) != ["SpotA"] {
        wrong.push(format!(
            "cs DeviceN alternate with one colorant: {got:?} {:?}",
            fill_names(&pdf, false)
        ));
    }
    // `alt_dnix`: skipped, a stop under the switch.
    let dn_ix = [
        b"[/DeviceN [/A] [/Indexed /DeviceCMYK 0 <FF000000>] ".as_slice(),
        F1,
        b"]",
    ]
    .concat();
    let pdf = spaced(CS_FILL, &dn_ix, b"", &[]);
    let got = (class(&pdf, false, SPLIT), class(&pdf, true, SPLIT));
    if got != ("drawn", "stop") {
        wrong.push(format!("cs alt_dnix: {got:?}"));
    }
    // `alt_sepsep_img`: not drawn, never a stop.
    let pdf = image_page(
        &[b"/Height 1 /ColorSpace ".as_slice(), &sep_sep].concat(),
        b"\x80",
    );
    let got = (class(&pdf, false, IMAGE), class(&pdf, true, IMAGE));
    if got != ("drawn", "drawn") {
        wrong.push(format!("image alt_sepsep: {got:?}"));
    }
    // The same at an inline image, by its resource name and inline.
    let inline = |cs: &[u8]| {
        [
            b"q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS ".as_slice(),
            cs,
            b" ID \x80 EI Q",
        ]
        .concat()
    };
    for (name, cs) in [
        ("named", b"/CS0".as_slice()),
        ("inline", sep_sep.as_slice()),
    ] {
        let pdf = spaced(&inline(cs), &sep_sep, b"", &[]);
        let got = (class(&pdf, false, IMAGE), class(&pdf, true, IMAGE));
        if got != ("drawn", "drawn") {
            wrong.push(format!("inline image alt_sepsep {name}: {got:?}"));
        }
    }
    // Unmeasured shapes keep `ALTERNATE_NOT_DEVICE_OR_CIE` (brief S1-148, D1): a chain of special
    // alternates; an outer Separation `/All`, a DeviceN name `/None` over a Separation alternate.
    let over = |outer: &[u8], alternate: &[u8]| {
        [
            outer,
            b" [/Separation /T ".as_slice(),
            alternate,
            b" ",
            F1,
            b"] ",
            F1,
            b"]",
        ]
        .concat()
    };
    let rows = [
        (
            "chain",
            over(b"[/Separation /S", b"[/Indexed /DeviceCMYK 0 <FF000000>]"),
        ),
        ("outer /All", over(b"[/Separation /All", b"/DeviceCMYK")),
        (
            "outer [/A /None]",
            over(b"[/DeviceN [/A /None]", b"/DeviceCMYK"),
        ),
    ];
    for (name, space) in &rows {
        let pdf = spaced(CS_FILL, space, b"", &[]);
        let got = (
            class(&pdf, false, NOT_DEVICE),
            class(&pdf, true, NOT_DEVICE),
        );
        if got != ("drawn", "refused") {
            wrong.push(format!("cs {name}: {got:?}"));
        }
    }
    // `hr_1`: read with the note at `cs`; at `sh` (a strict site) silently.
    let hr_1 = b"[/Indexed /DeviceCMYK 1.0 <0000000000FF0000>]".as_slice();
    let pdf = spaced(b"/CS0 cs 1 sc 10 10 50 50 re f", hr_1, b"", &[]);
    if !read_both_ways(&pdf, "pdf.gs_reading", HIVAL) {
        wrong.push("cs hr_1: not read".to_string());
    }
    let mesh = stream(
        &[
            b"/ShadingType 4 /ColorSpace ".as_slice(),
            hr_1,
            b" /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 100 0 100 0 1]",
        ]
        .concat(),
        b"\x00\x00\x00\x00\x00\x64\x00\x01\x00\x00\x64\x01",
    );
    let pdf = Page::new(b"/Sh0 sh", b"<< /Shading << /Sh0 6 0 R >> >>")
        .obj(6, &mesh)
        .bytes();
    let mesh_out = outcome(&pdf, false);
    if mesh_out.features.contains(&Feature::GsRepair) || has(&mesh_out, "pdf.gs_reading", HIVAL) {
        wrong.push("sh hr_1: refused or noted".to_string());
    }
    // `n_ixdev`, `n_patdev`, `n_sepiccalt` at `cs` and `n_ixdev` in an image: read at depth 1.
    let ix_dev = b"[/Indexed [/DeviceRGB 1] 0 <00FF00>]".as_slice();
    let sep_icc = [
        b"[/Separation /S [/ICCBased 7 0 R] ".as_slice(),
        rgb_fn,
        b"]",
    ]
    .concat();
    let icc = [(7, stream(b"/N 3 /Alternate /Foo", SRGB))];
    let rows: Vec<(&str, Vec<u8>, &str, &str)> = vec![
        (
            "cs n_ixdev",
            spaced(CS_FILL, ix_dev, b"", &[]),
            "pdf.gs_reading",
            D4,
        ),
        (
            "cs n_patdev",
            spaced(b"/CS0 cs", b"[/Pattern [/DeviceRGB 1]]", b"", &[]),
            "pdf.gs_reading",
            D4,
        ),
        (
            "cs n_sepiccalt",
            spaced(CS_FILL, &sep_icc, b"", &icc),
            "pdf.content",
            D5,
        ),
        (
            "image n_ixdev",
            image_page(
                &[b"/Height 1 /ColorSpace ".as_slice(), ix_dev].concat(),
                b"\x00",
            ),
            "pdf.gs_reading",
            D4,
        ),
    ];
    for (name, pdf, code, text) in &rows {
        if !read_both_ways(pdf, code, text) {
            wrong.push(format!("{name}: not read"));
        }
    }
    // Below depth 1: skipped through the S1-138 D1 list.
    let deep = b"[/Pattern [/Indexed [/DeviceRGB 1] 0 <00FF00>]]".as_slice();
    let pdf = spaced(b"/CS0 cs", deep, b"", &[]);
    let got = (class(&pdf, false, FAMILY), class(&pdf, true, FAMILY));
    if got != ("drawn", "stop") || has(&outcome(&pdf, false), "pdf.gs_reading", D4) {
        wrong.push(format!("cs Pattern Indexed [/DeviceRGB 1]: {got:?}"));
    }
    // `sz_ixbase`, `sz_ixlook`: skipped by the standard, no stop under the switch.
    let base = [(7, b"/DeviceCMYK".to_vec())];
    let look = [(7, b"<FF000000>".to_vec())];
    let rows: Vec<(&str, Vec<u8>)> = vec![
        (
            "sz_ixbase",
            below_size(
                Page::new(
                    CS_FILL,
                    b"<< /ColorSpace << /CS0 [/Indexed 7 0 R 0 <FF000000>] >> >>",
                )
                .objs(&base)
                .bytes(),
            ),
        ),
        (
            "sz_ixlook",
            below_size(
                Page::new(
                    CS_FILL,
                    b"<< /ColorSpace << /CS0 [/Indexed /DeviceCMYK 0 7 0 R] >> >>",
                )
                .objs(&look)
                .bytes(),
            ),
        ),
    ];
    for (name, pdf) in &rows {
        // The gs repair kinds read the file with an entry above `/Size` (S1-133).
        let skipped = [false, true].iter().all(|&stop| {
            let (outcome, colours) = fills_with(pdf, stop, true, Repair::gs());
            has(&outcome, "pdf.by_standard", ABOVE)
                && !outcome.features.contains(&Feature::GsRepair)
                && colours == [vec![0.0, 1.0, 1.0, 0.0]]
        });
        if !skipped {
            let (outcome, colours) = fills_with(pdf, true, true, Repair::gs());
            let notes: Vec<_> = outcome.repairs.iter().map(|note| &note.text).collect();
            wrong.push(format!("{name}: {notes:?} {colours:?}"));
        }
    }
    // `sz_ixbase` in an image: not drawn by the standard, never a stop.
    let dict = b"/Type /XObject /Subtype /Image /Width 1 /BitsPerComponent 8 /Height 1 \
                 /ColorSpace [/Indexed 7 0 R 0 <FF000000>]";
    let pdf = below_size(
        Page::new(
            b"q 50 0 0 50 10 10 cm /Im Do Q",
            b"<< /XObject << /Im 5 0 R >> >>",
        )
        .obj(5, &stream(dict, b"\x00"))
        .objs(&base)
        .bytes(),
    );
    let skipped = [false, true].iter().all(|&stop| {
        let outcome = fills_with(&pdf, stop, true, Repair::gs()).0;
        has(&outcome, "pdf.by_standard", "Do: image: colour space: ")
            && has(&outcome, "pdf.by_standard", ABOVE)
            && !outcome.features.contains(&Feature::GsRepair)
    });
    if !skipped {
        wrong.push("image sz_ixbase: not skipped by the standard".to_string());
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T5 of S1-184 (D5; measure `s1184` `sz_icc`, `sz_sep1`, `sz_icc2`): after a `cs` skipped by the
/// standard (its member above `/Size`), an `sc` or `scn` with too few operands for the kept
/// DeviceCMYK is skipped by the standard and never stops, unless gs's count is known (a
/// Separation: 1) and the operands are too few for it too; a space change clears the mark, `scn`
/// does not, `Q` restores the colour without it. Each row: the content after `0 1 1 0 k`, the
/// space with object 7, whether it stops under the switch. Catches the mark not set, cleared by a
/// colour operator, not cleared by a space change, or the known count ignored.
#[test]
fn operands_after_a_cs_skipped_by_the_standard() {
    const KEPT: &str = "too few operands for the space kept after the cs skipped by the standard";
    const FEW: &str = "too few operands for";
    let icc = (b"[/ICCBased 7 0 R]".as_slice(), stream(b"/N 3", b""));
    let sep = (
        [b"[/Separation /S 7 0 R ".as_slice(), F1, b"]"].concat(),
        b"/DeviceCMYK".to_vec(),
    );
    // The name, the content, the space, object 7, whether it stops.
    type Row<'a> = (&'a str, &'a [u8], &'a [u8], &'a [u8], bool);
    let rows: Vec<Row> = vec![
        ("icc 0 1 0 sc", b"/CS0 cs 0 1 0 sc", icc.0, &icc.1, false),
        ("icc 0 1 sc", b"/CS0 cs 0 1 sc", icc.0, &icc.1, false),
        ("sep 1 scn", b"/CS0 cs 1 scn", &sep.0, &sep.1, false),
        ("sep scn", b"/CS0 cs scn", &sep.0, &sep.1, true),
        (
            "sep 1 scn 0.5 scn",
            b"/CS0 cs 1 scn 0.5 scn",
            &sep.0,
            &sep.1,
            false,
        ),
        (
            "icc, /DeviceCMYK cs, 0 1 sc",
            b"/CS0 cs /DeviceCMYK cs 0 1 sc",
            icc.0,
            &icc.1,
            true,
        ),
        (
            "icc in q, Q, 0 1 sc",
            b"q /CS0 cs Q 0 1 sc",
            icc.0,
            &icc.1,
            true,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, ops, space, member, stops) in rows {
        let content = [b"0 1 1 0 k ".as_slice(), ops, b" 10 10 50 50 re f"].concat();
        let resources = [b"<< /ColorSpace << /CS0 ".as_slice(), space, b" >> >>"].concat();
        let pdf = below_size(
            Page::new(&content, &resources)
                .objs(&[(7, member.to_vec())])
                .bytes(),
        );
        for stop in [false, true] {
            let outcome = fills_with(&pdf, stop, true, Repair::gs()).0;
            let refused = outcome.features.contains(&Feature::GsRepair);
            let kept = has(&outcome, "pdf.by_standard", KEPT);
            let few = outcome
                .repairs
                .iter()
                .find(|note| note.code == "pdf.gs_repair" && note.text.contains(FEW));
            let ok = if stops {
                !kept
                    && few
                        .is_some_and(|note| note.text.ends_with(GS_STOP) == stop && refused == stop)
            } else {
                kept && few.is_none() && !refused
            };
            if !ok {
                wrong.push(format!("{name} (switch {stop}): {:?}", outcome.repairs));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T4 of S1-184 (D4; measure `s1184_ab`): the operand of `cs` is a family without parameters or a
/// `/ColorSpace` resource name (ISO 32000-2, 8.6.8, Table 73); the abbreviations `/RGB`, `/G`,
/// `/CMYK` are for inline images only (8.9.7, Table 92). A resource named `/RGB` or `/CMYK` is the
/// space it holds, with and without the switch, with no note, where gs reads the device space of
/// the abbreviation. Each row: the resources, the content, the fill space and colour.
#[test]
fn cs_resource_named_as_an_abbreviation_is_the_resource() {
    type Row = (&'static [u8], &'static [u8], &'static str, Vec<f64>);
    let rows: [Row; 2] = [
        (
            b"<< /ColorSpace << /RGB /DeviceCMYK >> >>",
            b"/RGB cs 0 1 0 0 sc 10 10 50 50 re f",
            "DeviceCMYK",
            vec![0.0, 1.0, 0.0, 0.0],
        ),
        (
            b"<< /ColorSpace << /CMYK /DeviceRGB >> >>",
            b"/CMYK cs 1 0 0 sc 10 10 50 50 re f",
            "DeviceRGB",
            vec![1.0, 0.0, 0.0],
        ),
    ];
    let mut wrong = Vec::new();
    for (resources, content, family, components) in rows {
        let pdf = Page::new(content, resources).bytes();
        for stop in [false, true] {
            let bytes = Bytes::from(pdf.clone());
            let doc = if stop {
                Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
            } else {
                Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
            }
            .expect("the file opens");
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("interpreter")
                .value;
            interpreter.set_gs_reading(true);
            let page = doc.page(1).expect("page 1").expect("page");
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let mut recorder = Recorder::default();
            let into = seen.clone();
            recorder.check = Some(Box::new(move |paint| {
                let fill = &paint.state.fill;
                into.borrow_mut()
                    .push((fill.space.family(), fill.components.to_vec()));
            }));
            let outcome = interpreter.run(&page, &mut recorder).expect("a run");
            drop(recorder);
            let got = seen.borrow().clone();
            let quiet = outcome.warnings.is_empty() && outcome.repairs.is_empty();
            if got != [(family, components.clone())] || !quiet {
                wrong.push(format!(
                    "{} (switch {stop}): {got:?} {:?} {:?}",
                    String::from_utf8_lossy(content),
                    outcome.warnings,
                    outcome.repairs
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T2 of S1-189 (D2; measures `s1189` `ab_*`, `s1189_ab`): a `cs` or `CS` operand `/G`, `/RGB`,
/// `/CMYK` that no `/ColorSpace` resource holds (absent, null or a reference to an undefined
/// object) is read as the device space with one drawn note, never a stop; `/I` is read as any
/// undefined name; a null page or form `/Resources` keeps the miss under the switch, and a
/// reference above `/Size` keeps the S1-133 D1 note. Catches no reading or a stop (a), a wrong
/// mapping or a dictionary that hides it (b), the stroke side not read (c), `/I` read (d), the
/// reading only for a plain miss or a direct null (e), the null `/Resources` exception lost or
/// taken without the switch (f), the reading taken over the S1-133 D1 path (g).
#[test]
fn abbreviation_without_a_resource_reads_the_device_space() {
    const TEXT: &str = "is an inline image abbreviation";
    type Row = (&'static [u8], &'static [u8], bool, Seen);
    let rgb = || ("DeviceRGB", vec![1.0, 0.0, 0.0], None);
    let rows: [Row; 5] = [
        (b"<< >>", b"/RGB cs 1 0 0 sc 10 10 50 50 re f", false, rgb()),
        (
            b"<< /ColorSpace << /CS0 /DeviceGray >> >>",
            b"/G cs 0.5 sc 10 10 50 50 re f",
            false,
            ("DeviceGray", vec![0.5], None),
        ),
        (
            b"<< >>",
            b"/CMYK CS 0 1 0 0 SC 10 10 50 50 re S",
            true,
            ("DeviceCMYK", vec![0.0, 1.0, 0.0, 0.0], None),
        ),
        (
            b"<< /ColorSpace << /RGB null >> >>",
            b"/RGB cs 1 0 0 sc 10 10 50 50 re f",
            false,
            rgb(),
        ),
        (
            b"<< /ColorSpace << /RGB 99 0 R >> >>",
            b"/RGB cs 1 0 0 sc 10 10 50 50 re f",
            false,
            rgb(),
        ),
    ];
    let mut wrong = Vec::new();
    for (resources, content, stroke, want) in rows {
        let pdf = Page::new(content, resources).bytes();
        for stop in [false, true] {
            let (outcome, got) = colours(&pdf, stop, Repair::off(), stroke);
            let notes = outcome
                .repairs
                .iter()
                .filter(|note| note.code == "pdf.gs_repair")
                .count();
            if got != [want.clone()] || notes != 1 || class_on(&outcome, TEXT) != "drawn" {
                wrong.push(format!(
                    "{} {} (switch {stop}): {got:?} {:?}",
                    String::from_utf8_lossy(resources),
                    String::from_utf8_lossy(content),
                    outcome.repairs
                ));
            }
        }
    }
    // (d), (f): the classes and fills of `/I`, and under the switch of `/RGB` on a page whose
    // `/Resources` is null, are those of `/Foo`.
    let named = |resources: &[u8], name: &str, stop: bool| {
        let content = format!("/{name} cs 0 sc 10 10 50 50 re f");
        let pdf = Page::new(content.as_bytes(), resources).bytes();
        let (outcome, got) = colours(&pdf, stop, Repair::off(), false);
        let text = format!("/ColorSpace /{name} not found");
        (class_on(&outcome, &text), got)
    };
    for stop in [false, true] {
        let (i, foo) = (named(b"<< >>", "I", stop), named(b"<< >>", "Foo", stop));
        if i != foo {
            wrong.push(format!("/I (switch {stop}): {i:?}, /Foo: {foo:?}"));
        }
    }
    let (rgb_null, foo_null) = (named(b"null", "RGB", true), named(b"null", "Foo", true));
    if rgb_null.0 != foo_null.0 {
        wrong.push(format!(
            "/Resources null: /RGB {rgb_null:?}, /Foo {foo_null:?}"
        ));
    }
    // (f) in a form whose own `/Resources` is null, under the switch.
    let in_form = |name: &str| {
        let content = format!("/{name} cs 0 sc 10 10 50 50 re f");
        let pdf = place("form", content.as_bytes(), b"null", HOLDS, b"");
        let outcome = colours(&pdf, true, Repair::off(), false).0;
        class_on(&outcome, &format!("/ColorSpace /{name} not found"))
    };
    let (rgb_form, foo_form) = (in_form("RGB"), in_form("Foo"));
    if rgb_form != foo_form {
        wrong.push(format!(
            "form /Resources null: /RGB {rgb_form}, /Foo {foo_form}"
        ));
    }
    let pdf = Page::new(b"/RGB cs 1 0 0 sc 10 10 50 50 re f", b"null").bytes();
    let got = colours(&pdf, false, Repair::off(), false).1;
    if got != [rgb()] {
        wrong.push(format!("/Resources null without the switch: {got:?}"));
    }
    // (g): an entry above `/Size` keeps the S1-133 D1 note, the fill in the initial colour.
    let pdf = below_size(
        Page::new(
            b"/RGB cs 10 10 50 50 re f",
            b"<< /ColorSpace << /RGB 7 0 R >> >>",
        )
        .obj(7, b"/DeviceCMYK")
        .bytes(),
    );
    for stop in [false, true] {
        let (outcome, got) = colours(&pdf, stop, Repair::gs(), false);
        let above = has(&outcome, "pdf.by_standard", "object 7 is above /Size");
        let refused = outcome.features.contains(&Feature::GsRepair);
        if !above || refused || got != [("DeviceGray", vec![0.0], None)] {
            wrong.push(format!(
                "above /Size (switch {stop}): {got:?} {:?}",
                outcome.repairs
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A page drawing the form 5 by `/X Do`, the form's group `/S /Transparency /I true /CS {cs}`,
/// the form's own resources `own` (none if empty), the page resources `held` and the page dict
/// keys `extra`.
fn group_page(cs: &str, own: &str, held: &str, extra: &str) -> Vec<u8> {
    let group = format!(" /Group << /S /Transparency /I true /CS {cs} >>");
    let own = (!own.is_empty()).then_some(own.as_bytes());
    let mut page = Page::new(
        b"/X Do",
        format!("<< /XObject << /X 5 0 R >> {held} >>").as_bytes(),
    )
    .obj(
        5,
        &form(b"0 0 0 1 k 10 10 20 20 re f", own, group.as_bytes()),
    );
    page.page_extra = extra.as_bytes().to_vec();
    page.bytes()
}

/// A fill under the soft mask of `/G` ([`mask_page`]).
const MASKED: &[u8] = b"q /G gs 0 0 0 1 k 0 0 50 50 re f Q";

/// A page running `content` whose `/G gs` sets a luminosity soft mask of the form 5 (group `/CS
/// {cs}`, own resources `own`), `/X` the same form; the page resources `held`. `mask` false: the
/// ExtGState has no `/SMask`.
fn mask_page(cs: &str, own: &str, held: &str, mask: bool, content: &[u8]) -> Vec<u8> {
    let smask: &[u8] = if mask {
        b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >>"
    } else {
        b"<< /Type /ExtGState >>"
    };
    let group = format!(" /Group << /S /Transparency /CS {cs} >>");
    let own = (!own.is_empty()).then_some(own.as_bytes());
    Page::new(
        content,
        format!("<< /ExtGState << /G 6 0 R >> /XObject << /X 5 0 R >> {held} >>").as_bytes(),
    )
    .obj(5, &form(b"1 g 0 0 100 100 re f", own, group.as_bytes()))
    .obj(6, smask)
    .bytes()
}

/// T3 of S1-194 (D2, D3; measures `s1194` `rs_fgrp`, `nb_fgrp_rgb`, `rs_pgrp`, `s1194_more`
/// `rs_fgrpp`, `rs_pgrpt`, `rs_mgrp`, `nb_mgrp_rgb`): under the gs reading a group `/CS` name.
/// (a) a form group `/CS0` the page holds reads as the page's resource; (b) one only the form's
/// own resources hold leaves the form undrawn, a drawn note without the switch and a stop under
/// it; (c) `/RGB` at a form group, (d) `/CS0` the page holds at the page group and (f) `/RGB` at a
/// luminosity mask group read as `/DeviceRGB` written there; (e) `/CS0` at a luminosity mask group
/// drops the mask, as with no `/SMask`, never a stop. With and without the switch. Catches the
/// lookup in the form's own resources, the undrawn form drawn or not stopping, the page group not
/// read, the abbreviation at groups, the mask kept and a lookup at the mask.
#[test]
fn group_names_read_where_gs_reads_them() {
    const RGB: &str = "/ColorSpace << /CS0 /DeviceRGB >>";
    const PAGE_GROUP: &str = " /Group << /S /Transparency /CS /CS0 >>";
    let rows: Vec<(&str, Vec<u8>, Vec<u8>)> = vec![
        (
            "(a)",
            group_page("/CS0", "", RGB, ""),
            group_page("/DeviceRGB", "", RGB, ""),
        ),
        (
            "(b)",
            group_page("/CS0", &format!("<< {RGB} >>"), "", ""),
            Page::new(b"", b"<< >>").bytes(),
        ),
        (
            "(c)",
            group_page("/RGB", "", "", ""),
            group_page("/DeviceRGB", "", "", ""),
        ),
        (
            "(d)",
            group_page("/DeviceGray", "", RGB, PAGE_GROUP),
            group_page(
                "/DeviceGray",
                "",
                RGB,
                &PAGE_GROUP.replace("/CS0", "/DeviceRGB"),
            ),
        ),
        (
            "(e)",
            mask_page("/CS0", &format!("<< {RGB} >>"), RGB, true, MASKED),
            mask_page("/CS0", &format!("<< {RGB} >>"), RGB, false, MASKED),
        ),
        (
            "(f)",
            mask_page("/RGB", "", "", true, MASKED),
            mask_page("/DeviceRGB", "", "", true, MASKED),
        ),
    ];
    const UNDRAWN: &str = "form group /CS /CS0 is neither";
    let mut wrong = Vec::new();
    for (row, pdf, twin) in &rows {
        for stop in [false, true] {
            let (outcome, got) = spaces(pdf, stop, true);
            let (_, want) = spaces(twin, stop, true);
            let stopped = outcome
                .repairs
                .iter()
                .any(|note| note.text.ends_with(GS_STOP));
            let class = class_on(&outcome, UNDRAWN);
            let expected = match (*row, stop) {
                ("(b)", false) => (false, "drawn"),
                ("(b)", true) => (true, "stop"),
                _ => (false, "none"),
            };
            if got != want || (stopped, class) != expected {
                wrong.push(format!(
                    "{row} (switch {stop}): {got:?} against {want:?}, {:?}",
                    outcome.repairs
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A Separation over DeviceCMYK (brief S1-194, T1).
const SEP: &str = "[/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                   /C1 [1 0 0 0] /N 1 >>]";

/// The family chain of a space (brief S1-198, T1): the families of the space, its `/Indexed` or
/// Pattern base and its Separation or DeviceN alternate, as `Indexed(Separation(DeviceCMYK))`.
fn chain(space: &ColorSpace) -> String {
    match space {
        ColorSpace::Indexed { base, .. } => format!("Indexed({})", chain(base)),
        ColorSpace::Pattern { base: Some(base) } => format!("Pattern({})", chain(base)),
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            format!("{}({})", space.family(), chain(alternate))
        }
        _ => space.family().to_string(),
    }
}

/// The nested spaces a run reads (brief S1-194, T1–T4; S1-198, T1): for every paint, the family
/// chain ([`chain`]) of a shading or image space, of its fill and stroke spaces, of the shading
/// space of a fill or stroke shading pattern, and whether a soft mask is set; for every form or
/// soft mask group entered, the family of its group `/CS`; for the page scope, whether it has a
/// group and its `/K`.
#[derive(Default)]
struct Spaces(Vec<String>);

impl ifpdf_content::Sink for Spaces {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &ifpdf_content::Paint<'_>) -> ifpdf_content::Flow {
        let mut seen = Vec::new();
        match &paint.kind {
            PaintKind::Shading { space, .. } => seen.push(format!("shading {}", chain(space))),
            PaintKind::Image(image) => seen.push(format!(
                "image {}",
                image
                    .space
                    .as_ref()
                    .map_or(String::from("none"), |space| chain(space))
            )),
            _ => seen.push(String::from("path")),
        }
        for (side, color) in [("fill", &paint.state.fill), ("stroke", &paint.state.stroke)] {
            seen.push(format!("{side} {}", chain(&color.space)));
            if let Some((space, _)) = color.pattern.as_ref().and_then(|p| p.shading.as_ref()) {
                seen.push(format!("{side} pattern {}", chain(space)));
            }
        }
        if paint.state.soft_mask.is_some() {
            seen.push(String::from("soft mask"));
        }
        self.0.push(seen.join(", "));
        ifpdf_content::Flow::Continue
    }

    fn enter(&mut self, scope: &ifpdf_content::Scope<'_>) -> ifpdf_content::Flow {
        let (kind, group) = match scope {
            ifpdf_content::Scope::Form { group, .. } => ("form", group),
            ifpdf_content::Scope::SoftMask { group, .. } => ("mask", group),
            ifpdf_content::Scope::Page { group } => {
                self.0.push(match group {
                    Some(group) => format!("page scope group K {}", group.knockout),
                    None => String::from("page scope no group"),
                });
                return ifpdf_content::Flow::Continue;
            }
            _ => return ifpdf_content::Flow::Continue,
        };
        let space = group.and_then(|group| group.space.as_ref());
        self.0.push(format!(
            "{kind} group {}",
            space.map_or("none", |space| space.family())
        ));
        ifpdf_content::Flow::Continue
    }
}

/// The outcome of page 1 of a document opened as [`colours`] opens it (under the stop variant if
/// `stop`), the interpreter's gs reading `gs`, and the [`Spaces`] record with the page group space
/// (`Outcome::page_cs`) last.
fn spaces(pdf: &[u8], stop: bool, gs: bool) -> (Outcome, Vec<String>) {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = if stop {
        Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
    } else {
        Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(gs);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut sink = Spaces::default();
    let outcome = interpreter.run(&page, &mut sink).expect("a run");
    let mut record = sink.0;
    record.push(format!(
        "page group {}",
        outcome
            .page_cs
            .as_ref()
            .map_or("none", |space| space.family())
    ));
    (outcome, record)
}

/// A type 2 function of one input with `n` outputs, 0 to 1.
fn ramp(n: usize) -> String {
    let (zeros, ones) = (vec!["0"; n].join(" "), vec!["1"; n].join(" "));
    format!("<< /FunctionType 2 /Domain [0 1] /C0 [{zeros}] /C1 [{ones}] /N 1 >>")
}

/// An axial shading in `space` with a function of `n` outputs.
fn axial(space: &str, n: usize) -> String {
    format!(
        "<< /ShadingType 2 /Coords [0 0 100 0] /ColorSpace {space} /Function {} >>",
        ramp(n)
    )
}

/// The pages of one nested site (brief S1-194, T1, T2) with the space `space` written at the
/// site, of `n` components, the page `/ColorSpace` resources `held`: `sh` on the page, a shading
/// pattern filled after `scn`, `sh` in a form whose own resources hold no `/ColorSpace`, and an
/// image XObject 1 x 1.
fn nested_sites(space: &str, n: usize, held: &str) -> Vec<(&'static str, Vec<u8>)> {
    let shading = axial(space, n);
    let resources = |more: &str| format!("<< {held} {more} >>");
    let image = stream(
        format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
             {space}"
        )
        .as_bytes(),
        &vec![128; n],
    );
    let own = format!("<< /Shading << /Sh {shading} >> >>");
    vec![
        (
            "sh",
            Page::new(
                b"/Sh sh",
                resources(&format!("/Shading << /Sh {shading} >>")).as_bytes(),
            )
            .bytes(),
        ),
        (
            "pattern",
            Page::new(
                b"/Pattern cs /P scn 0 0 100 100 re f",
                resources(&format!(
                    "/Pattern << /P << /PatternType 2 /Shading {shading} >> >>"
                ))
                .as_bytes(),
            )
            .bytes(),
        ),
        (
            "form",
            Page::new(b"/X Do", resources("/XObject << /X 5 0 R >>").as_bytes())
                .obj(5, &form(b"/Sh sh", Some(own.as_bytes()), b""))
                .bytes(),
        ),
        (
            "image",
            Page::new(
                b"q 50 0 0 50 10 10 cm /Im Do Q",
                resources("/XObject << /Im 5 0 R >>").as_bytes(),
            )
            .obj(5, &image)
            .bytes(),
        ),
    ]
}

/// T1 of S1-194 (D1; measures `s1194` `rs_sh`, `rs_pat`, `rs_shform`, `rs_im`): under the gs
/// reading, a name the `/ColorSpace` resources of the frame of the paint hold, given as the
/// `/ColorSpace` of a shading at `sh`, of a shading pattern's shading, of a shading in a form that
/// finds it only in the page resources, or of an image XObject, reads as that resource: the spaces
/// and the class of the refusal text equal those of the page with the space written there, with
/// and without the switch. Without the interpreter's gs reading the `sh` row keeps its note (drawn, brief S1-263 P5-3).
/// Catches no lookup, a stop, the lookup confined to the form's own resources, and the reading
/// outside the gs reading.
#[test]
fn held_name_at_a_nested_site_is_the_resource() {
    const TEXT: &str = "unknown colour space";
    let held = format!("/ColorSpace << /CS0 {SEP} >>");
    let named = nested_sites("/CS0", 1, &held);
    let direct = nested_sites(SEP, 1, &held);
    let mut wrong = Vec::new();
    for ((site, pdf), (_, twin)) in named.iter().zip(&direct) {
        for stop in [false, true] {
            let (outcome, got) = spaces(pdf, stop, true);
            let (outcome_twin, want) = spaces(twin, stop, true);
            let got = (got, class_on(&outcome, TEXT));
            let want = (want, class_on(&outcome_twin, TEXT));
            let stopped = outcome
                .repairs
                .iter()
                .any(|note| note.text.ends_with(GS_STOP));
            if got != want || stopped || !want.0.iter().any(|seen| seen.contains("Separation")) {
                wrong.push(format!("{site} (switch {stop}): {got:?} against {want:?}"));
            }
        }
    }
    let (outcome, _) = spaces(&named[0].1, false, false);
    if class_on(&outcome, TEXT) != "drawn" {
        wrong.push(format!("sh off: {:?}", outcome.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T2 of S1-194 (D2; measures `s1194` `nb_sh_rgb`, `nb_pat_rgb`, `nb_im_rgb`, `nb_sh_res`): under
/// the gs reading `/RGB` as the `/ColorSpace` of a shading at `sh`, of a shading pattern's shading
/// or of an image XObject reads as DeviceRGB, also at `sh` where the resources hold `/RGB` as a
/// DeviceN of three names: the spaces equal those of the page with `/DeviceRGB`, with one drawn
/// note, with and without the switch. Catches no mapping, a wrong family, the resource taken over
/// the abbreviation, and a stop.
#[test]
fn abbreviation_at_a_nested_site_is_the_device_family() {
    const TEXT: &str = "inline-image abbreviation";
    let devicen = "/ColorSpace << /RGB [/DeviceN [/A /B /C] /DeviceCMYK 7 0 R] >>";
    let tint = stream(
        b"/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop 0 0 0 1 }",
    );
    let mut rows: Vec<(&str, Vec<u8>, Vec<u8>)> = nested_sites("/RGB", 3, "")
        .into_iter()
        .zip(nested_sites("/DeviceRGB", 3, ""))
        .filter(|((site, _), _)| *site != "form")
        .map(|((site, pdf), (_, twin))| (site, pdf, twin))
        .collect();
    let held = |space: &str| {
        Page::new(
            b"/Sh sh",
            format!("<< {devicen} /Shading << /Sh {} >> >>", axial(space, 3)).as_bytes(),
        )
        .obj(7, &tint)
        .bytes()
    };
    rows.push(("sh held", held("/RGB"), held("/DeviceRGB")));
    let mut wrong = Vec::new();
    for (site, pdf, twin) in &rows {
        for stop in [false, true] {
            let (outcome, got) = spaces(pdf, stop, true);
            let (_, want) = spaces(twin, stop, true);
            let notes = outcome
                .repairs
                .iter()
                .filter(|note| note.text.contains(TEXT))
                .count();
            if got != want
                || !want.iter().any(|seen| seen.contains("DeviceRGB"))
                || notes != 1
                || class_on(&outcome, TEXT) != "drawn"
            {
                wrong.push(format!(
                    "{site} (switch {stop}): {got:?} against {want:?}, {:?}",
                    outcome.repairs
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A T4 site: its name, the content of each form, the form resource entry of the shared object
/// `{N}`, and the object in a space.
type Shared = (
    &'static str,
    &'static [u8],
    &'static str,
    fn(&str) -> Vec<u8>,
);

/// T4 of S1-194 (the cache keys): one shading, shading pattern or image XObject `/ColorSpace
/// /CS0` painted from two forms whose resources hold `/CS0` as DeviceGray and as a Separation
/// takes the space of its own caller's `/CS0`: the spaces equal those of the page where each form
/// paints its own object with the space written there. One form serves as a luminosity mask group
/// and is drawn by `Do`, and one form `/CS /RGB` as an alpha mask group and drawn by `Do`, in
/// either order. Catches a cache keyed by the object alone (the first space twice) and a group
/// cache keyed without the site.
#[test]
fn held_name_reads_the_resource_of_each_caller() {
    // Forms 10 and 11 hold `/CS0` as DeviceGray and as SEP, and `more` with `{N}` the number of
    // the shared object; the page calls both.
    let twice = |content: &[u8], more: &str, objs: &[(u32, Vec<u8>)], numbers: [u32; 2]| {
        let form_of = |space: &str, number: u32| {
            let resources = format!(
                "<< /ColorSpace << /CS0 {space} >> {} >>",
                more.replace("{N}", &number.to_string())
            );
            form(content, Some(resources.as_bytes()), b"")
        };
        Page::new(b"/A Do /B Do", b"<< /XObject << /A 10 0 R /B 11 0 R >> >>")
            .obj(10, &form_of("/DeviceGray", numbers[0]))
            .obj(11, &form_of(SEP, numbers[1]))
            .objs(objs)
            .bytes()
    };
    let image = |space: &str| {
        stream(
            format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace {space}"
            )
            .as_bytes(),
            &[128],
        )
    };
    let kinds: [Shared; 4] = [
        ("sh", b"/Sh sh", "/Shading << /Sh {N} 0 R >>", |space| {
            axial(space, 1).into_bytes()
        }),
        (
            "pattern",
            b"/Pattern cs /P scn 0 0 10 10 re f",
            "/Pattern << /P {N} 0 R >>",
            |space| format!("<< /PatternType 2 /Shading {} >>", axial(space, 1)).into_bytes(),
        ),
        (
            "image",
            b"q 10 0 0 10 0 0 cm /Im Do Q",
            "/XObject << /Im {N} 0 R >>",
            |_| Vec::new(),
        ),
        (
            "form group",
            b"/F Do",
            "/XObject << /F {N} 0 R >>",
            |space| {
                let group = format!(" /Group << /S /Transparency /I true /CS {space} >>");
                form(b"0 0 0 1 k 10 10 20 20 re f", None, group.as_bytes())
            },
        ),
    ];
    let mut wrong = Vec::new();
    for (site, content, more, object) in kinds {
        let of = |space: &str| match site {
            "image" => image(space),
            _ => object(space),
        };
        let shared = twice(content, more, &[(20, of("/CS0"))], [20, 20]);
        let own = twice(
            content,
            more,
            &[(20, of("/DeviceGray")), (21, of(SEP))],
            [20, 21],
        );
        let (_, got) = spaces(&shared, false, true);
        let (_, want) = spaces(&own, false, true);
        if got != want || !want.iter().any(|seen| seen.contains("Separation")) {
            wrong.push(format!("{site}: {got:?} against {want:?}"));
        }
    }
    // One form as a luminosity mask group and drawn by `Do`, `/CS /CS0` the page holds as
    // DeviceRGB: the mask dropped and the `Do` group DeviceRGB, in either order.
    const RGB: &str = "/ColorSpace << /CS0 /DeviceRGB >>";
    let orders = [
        ("mask first", [MASKED, b" /X Do"].concat()),
        ("Do first", [b"/X Do ".as_slice(), MASKED].concat()),
    ];
    for (order, content) in &orders {
        let (_, got) = spaces(&mask_page("/CS0", "", RGB, true, content), false, true);
        let (_, want) = spaces(
            &mask_page("/DeviceRGB", "", RGB, false, content),
            false,
            true,
        );
        if got != want || !want.iter().any(|seen| seen == "form group DeviceRGB") {
            wrong.push(format!("mask and Do, {order}: {got:?} against {want:?}"));
        }
    }
    // One form `/CS /RGB` as an alpha mask group (today's reading) and drawn by `Do` (DeviceRGB,
    // D2), in either order: each use reads as where the mask has its own copy of the form, object
    // 7 (coordinator ruling of 2026-12-13 on the S1-194 K2 stop, item 3). Catches a group cache
    // keyed without the site.
    let alpha = |content: &[u8], group: u32| {
        let cs = b" /Group << /S /Transparency /CS /RGB >>";
        let smask =
            format!("<< /Type /ExtGState /SMask << /Type /Mask /S /Alpha /G {group} 0 R >> >>");
        Page::new(
            content,
            b"<< /ExtGState << /G 6 0 R >> /XObject << /X 5 0 R >> >>",
        )
        .obj(5, &form(b"1 g 0 0 100 100 re f", None, cs))
        .obj(6, smask.as_bytes())
        .obj(7, &form(b"1 g 0 0 100 100 re f", None, cs))
        .bytes()
    };
    for (order, content) in &orders {
        let (_, got) = spaces(&alpha(content, 5), false, true);
        let (_, want) = spaces(&alpha(content, 7), false, true);
        let sites_differ = want.iter().any(|seen| seen == "form group DeviceRGB")
            && want
                .iter()
                .any(|seen| seen.starts_with("mask group") && seen != "mask group DeviceRGB");
        if got != want || !sites_differ {
            wrong.push(format!(
                "alpha mask and Do, {order}: {got:?} against {want:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A tint transform 1 -> CMYK cyan ([`F1`]) as text.
const F1_TEXT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>";

/// A page whose `/ColorSpace` resources are `held`, running `content`, with the further resources
/// `more` and the objects `objs` (brief S1-198, T1–T5).
fn member_page(content: &[u8], held: &str, more: &str, objs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let resources = format!("<< /ColorSpace << {held} >> {more} >>");
    Page::new(content, resources.as_bytes()).objs(objs).bytes()
}

/// `/CS1 cs`, the operator `op` and a fill (measure `s1198`, `fill_cs`).
fn member_fill(op: &str) -> Vec<u8> {
    format!("0 1 1 0 k /CS1 cs {op} 10 10 50 50 re f").into_bytes()
}

/// An image XObject 1 x 1, 8 bits, in `space`.
fn member_image(space: &str) -> Vec<u8> {
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {space}"
    );
    stream(dict.as_bytes(), &[0])
}

/// An inline image 1 x 1, 8 bits, whose `/CS` is `space`.
fn member_inline(space: &str) -> Vec<u8> {
    [
        b"q 40 0 0 40 40 40 cm BI /W 1 /H 1 /BPC 8 /CS ".as_slice(),
        space.as_bytes(),
        b" ID \xff EI Q",
    ]
    .concat()
}

/// The pairs of T1 of S1-198 (measure `s1198`): the case with a member name of a `/ColorSpace`
/// resource and its twin with the member written directly.
fn member_rows() -> Vec<(&'static str, Vec<u8>, Vec<u8>)> {
    let sep = |alternate: &str| format!("[/Separation /Spot {alternate} {F1_TEXT}]");
    let pattern = stream(
        b"/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10",
        b"0 0 10 10 re f",
    );
    let cs = |op: &str, case: &str, twin: &str| {
        (
            member_page(&member_fill(op), case, "", &[]),
            member_page(&member_fill(op), twin, "", &[]),
        )
    };
    let image = |space: &str| {
        member_page(
            b"q 50 0 0 50 10 10 cm /Im Do Q",
            "/CS0 /DeviceCMYK",
            "/XObject << /Im 5 0 R >>",
            &[(5, member_image(space))],
        )
    };
    let shading = |space: &str| {
        let more = format!("/Shading << /Sh {} >>", axial(space, 1));
        member_page(b"/Sh sh", "/CS0 /DeviceCMYK", &more, &[])
    };
    let rows = [
        (
            "ix_cs",
            cs(
                "0 sc",
                &format!("/CS1 [/Indexed /CS0 0 <ff>] /CS0 {SEP}"),
                &format!("/CS1 [/Indexed {SEP} 0 <ff>] /CS0 {SEP}"),
            ),
        ),
        (
            "pat_cs",
            (
                member_page(
                    b"0 1 1 0 k /CS1 cs 0 1 0 0 /P scn 10 10 50 50 re f",
                    "/CS1 [/Pattern /CS0] /CS0 /DeviceCMYK",
                    "/Pattern << /P 6 0 R >>",
                    &[(6, pattern.clone())],
                ),
                member_page(
                    b"0 1 1 0 k /CS1 cs 0 1 0 0 /P scn 10 10 50 50 re f",
                    "/CS1 [/Pattern /DeviceCMYK] /CS0 /DeviceCMYK",
                    "/Pattern << /P 6 0 R >>",
                    &[(6, pattern)],
                ),
            ),
        ),
        (
            "sep_cs",
            cs(
                "1 sc",
                &format!("/CS1 {} /CS0 /DeviceCMYK", sep("/CS0")),
                &format!("/CS1 {} /CS0 /DeviceCMYK", sep("/DeviceCMYK")),
            ),
        ),
        (
            "ix2_cs",
            cs(
                "0 sc",
                &format!("/CS1 [/Indexed {} 0 <ff>] /CS0 /DeviceCMYK", sep("/CS0")),
                &format!(
                    "/CS1 [/Indexed {} 0 <ff>] /CS0 /DeviceCMYK",
                    sep("/DeviceCMYK")
                ),
            ),
        ),
        (
            "ix_chain",
            cs(
                "0 sc",
                &format!("/CS1 [/Indexed /CS0 0 <ff>] /CS0 /CS2 /CS2 {SEP}"),
                &format!("/CS1 [/Indexed {SEP} 0 <ff>] /CS0 /CS2 /CS2 {SEP}"),
            ),
        ),
        (
            "top_chain",
            cs(
                "1 sc",
                &format!("/CS1 /CS2 /CS2 {SEP}"),
                &format!("/CS1 {SEP} /CS2 {SEP}"),
            ),
        ),
        (
            "ix_inl",
            (
                member_page(
                    &member_inline("[/I /CS0 0 <ff>]"),
                    &format!("/CS0 {SEP}"),
                    "",
                    &[],
                ),
                member_page(
                    &member_inline(&format!("[/I {SEP} 0 <ff>]")),
                    &format!("/CS0 {SEP}"),
                    "",
                    &[],
                ),
            ),
        ),
        ("sep_im", (image(&sep("/CS0")), image(&sep("/DeviceCMYK")))),
        (
            "sep_sh",
            (shading(&sep("/CS0")), shading(&sep("/DeviceCMYK"))),
        ),
    ];
    rows.into_iter()
        .map(|(name, (case, twin))| (name, case, twin))
        .collect()
}

/// T1 of S1-198 (D1; measure `s1198` `ix_cs`, `pat_cs`, `sep_cs`, `ix2_cs`, `ix_chain`,
/// `top_chain`, `ix_inl`, `sep_im`, `sep_sh`): under the gs reading a name of a `/ColorSpace`
/// resource inside a colour-space array, at `cs`, in an inline image, an image XObject and a
/// shading at `sh`, as an `/Indexed` base, a Separation alternate (also inside a direct `/Indexed`
/// base), a Pattern base, and a resource value that names another resource, reads as that
/// resource: the spaces and the class equal the twin's with the member written there, with no stop
/// under the switch; `ix_cs` has one `pdf.gs_reading` note naming `/CS0`. Without the
/// interpreter's gs reading `ix_cs` refuses as a name no resource holds. Catches no lookup at a
/// site or branch, the lookup not carried into a direct member or not applied to a found name, a
/// stop, the note missing and the reading outside the gs reading.
#[test]
fn held_name_inside_a_space_array_is_the_resource() {
    const TEXT: &str = "unknown colour space";
    const NOTE: &str = "/CS0 inside the colour space names a /ColorSpace resource";
    let mut wrong = Vec::new();
    let rows = member_rows();
    for (name, case, twin) in &rows {
        for stop in [false, true] {
            let (outcome, got) = spaces(case, stop, true);
            let (outcome_twin, want) = spaces(twin, stop, true);
            let got = (got, class_on(&outcome, TEXT));
            let want = (want, class_on(&outcome_twin, TEXT));
            let stopped = outcome
                .repairs
                .iter()
                .any(|note| note.text.ends_with(GS_STOP));
            if got != want || stopped || want.1 != "none" {
                wrong.push(format!("{name} (switch {stop}): {got:?} against {want:?}"));
            }
        }
    }
    let (outcome, _) = spaces(&rows[0].1, false, true);
    let notes = outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter(|note| note.code == "pdf.gs_reading" && note.text.contains(NOTE))
        .count();
    if notes != 1 {
        wrong.push(format!("ix_cs: {notes} notes: {:?}", outcome.repairs));
    }
    let unheld = member_page(
        &member_fill("0 sc"),
        &format!("/CS1 [/Indexed /Foo 0 <ff>] /CS0 {SEP}"),
        "",
        &[],
    );
    for stop in [false, true] {
        let off = class_on(&spaces(&rows[0].1, stop, false).0, TEXT);
        let want = class_on(&spaces(&unheld, stop, false).0, TEXT);
        if off != want || off == "none" {
            wrong.push(format!("ix_cs off (switch {stop}): {off} against {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T2 of S1-198 (D2; measure `s1198` `ab_ix_res`, `ab_sep_cs`): under the gs reading `/RGB` as
/// the `/Indexed` base of an image XObject whose resources hold `/RGB` as a DeviceN, and `/CMYK` as
/// the alternate of a Separation at `cs`, read as their device family: the spaces equal the twin's
/// with `/DeviceRGB`, `/DeviceCMYK`, with one drawn `pdf.gs_repair` and no stop, with and without
/// the switch. Catches no mapping, the resource taken before the abbreviation, and a stop.
#[test]
fn abbreviation_inside_a_space_array_is_the_device_family() {
    const TEXT: &str = "inside the colour space is an inline-image abbreviation";
    let dn3 = stream(
        b"/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop 0 1 0 0 }",
    );
    let held = "/RGB [/DeviceN [/Ra /Rb /Rc] /DeviceCMYK 7 0 R]";
    let image = |space: &str| {
        member_page(
            b"q 50 0 0 50 10 10 cm /Im Do Q",
            held,
            "/XObject << /Im 5 0 R >>",
            &[(5, member_image(space)), (7, dn3.clone())],
        )
    };
    let fill = |alternate: &str| {
        let held = format!("/CS1 [/Separation /Spot {alternate} {F1_TEXT}]");
        member_page(&member_fill("1 sc"), &held, "", &[])
    };
    let rows = [
        (
            "ab_ix_res",
            image("[/Indexed /RGB 0 <ff0000>]"),
            image("[/Indexed /DeviceRGB 0 <ff0000>]"),
        ),
        ("ab_sep_cs", fill("/CMYK"), fill("/DeviceCMYK")),
    ];
    let mut wrong = Vec::new();
    for (name, case, twin) in &rows {
        for stop in [false, true] {
            let (outcome, got) = spaces(case, stop, true);
            let (_, want) = spaces(twin, stop, true);
            let notes = outcome
                .repairs
                .iter()
                .filter(|note| note.code == "pdf.gs_repair" && note.text.contains(TEXT))
                .count();
            let stopped = outcome
                .repairs
                .iter()
                .any(|note| note.text.ends_with(GS_STOP));
            if got != want || notes != 1 || class_on(&outcome, TEXT) != "drawn" || stopped {
                wrong.push(format!(
                    "{name} (switch {stop}): {got:?} against {want:?}, {notes} notes"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An NChannel DeviceN of one spot `/Spot` over DeviceCMYK whose `/Colorants` entry is `entry`
/// (measure `s1198` `nch_col`).
fn nch_col(entry: &str) -> String {
    format!(
        "[/DeviceN [/Spot] /DeviceCMYK {F1_TEXT} << /Subtype /NChannel /Colorants << /Spot {entry} \
         >> >>]"
    )
}

/// An NChannel DeviceN `[/C /Spot]` whose `/Process /ColorSpace` is `space`, the tint transform
/// object 7 (measure `s1198` `nch_proc`).
fn nch_proc(space: &str) -> String {
    format!(
        "[/DeviceN [/C /Spot] /DeviceCMYK 7 0 R << /Subtype /NChannel /Process << /ColorSpace \
         {space} /Components [/C /M /Y /K] >> >>]"
    )
}

/// The tint transform of [`nch_proc`]: two inputs to CMYK magenta.
fn nch_proc_tint() -> Vec<u8> {
    stream(
        b"/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop 0 1 0 0 }",
    )
}

/// T3 of S1-198 (D3; measure `s1198` `nch_colfoo`, `nch_procfoo`, `nf_ix_cs`, `ix_loop`): under the
/// gs reading an NChannel `/Colorants` entry or `/Process /ColorSpace` that is a name no resource
/// holds refuses at `cs` as an `/Indexed` base no resource holds: the spaces and the class equal,
/// a stop under the switch; without the interpreter's gs reading both draw as their twins with the
/// member written directly, with no note. A `/Colorants` entry held as `[/Foo]` reads as the entry
/// `[/Foo]` written directly, with no stop. A resource whose `/Indexed` base names itself ends the
/// run with the `cs` skipped, a stop under the switch. Catches the names ignored, "no lookup" read
/// as "not found", a `/Colorants` value parsed by the space parse, and an endless recursion.
#[test]
fn unheld_attribute_name_refuses_the_space() {
    const TEXT: &str = "unknown colour space";
    let page = |space: &str, held: &str, op: &str| {
        let held = format!("/CS1 {space} {held}");
        member_page(&member_fill(op), &held, "", &[(7, nch_proc_tint())])
    };
    let unheld = page("[/Indexed /Foo 0 <ff>]", "", "0 sc");
    let rows = [
        (
            "nch_colfoo",
            page(&nch_col("/Foo"), "", "1 sc"),
            page(&nch_col(SEP), "", "1 sc"),
        ),
        (
            "nch_procfoo",
            page(&nch_proc("/Foo"), "", "1 1 sc"),
            page(&nch_proc("/DeviceCMYK"), "", "1 1 sc"),
        ),
    ];
    let mut wrong = Vec::new();
    for (name, case, twin) in &rows {
        for stop in [false, true] {
            let (outcome, got) = spaces(case, stop, true);
            let (outcome_unheld, want) = spaces(&unheld, stop, true);
            let got = (got, class_on(&outcome, TEXT));
            let want = (want, class_on(&outcome_unheld, TEXT));
            if got != want || got.1 != if stop { "stop" } else { "drawn" } {
                wrong.push(format!("{name} (switch {stop}): {got:?} against {want:?}"));
            }
            let (outcome, got) = spaces(case, stop, false);
            let (_, want) = spaces(twin, stop, false);
            if got != want || !outcome.repairs.is_empty() {
                wrong.push(format!(
                    "{name} off (switch {stop}): {got:?} against {want:?}, {:?}",
                    outcome.repairs
                ));
            }
        }
    }
    let bad = page(&nch_col("/CS0"), "/CS0 [/Foo]", "1 sc");
    let bad_twin = page(&nch_col("[/Foo]"), "/CS0 [/Foo]", "1 sc");
    for stop in [false, true] {
        let (outcome, got) = spaces(&bad, stop, true);
        let (outcome_twin, want) = spaces(&bad_twin, stop, true);
        let got = (got, class_on(&outcome, "colour space"));
        let want = (want, class_on(&outcome_twin, "colour space"));
        let stopped = outcome
            .repairs
            .iter()
            .any(|note| note.text.ends_with(GS_STOP));
        if got != want || stopped {
            wrong.push(format!(
                "nch_colbad (switch {stop}): {got:?} against {want:?}"
            ));
        }
    }
    let looped = page("[/Indexed /CS1 0 <ff>]", "", "0 sc");
    for stop in [false, true] {
        let got = class_on(&spaces(&looped, stop, true).0, "nested too deeply");
        if got != if stop { "stop" } else { "drawn" } {
            wrong.push(format!("ix_loop (switch {stop}): {got}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The inks of page 1 under the interpreter's gs reading: the spot colourants, the family chain
/// and component of each first registration ("no equivalent" where the `/Colorants` entry does
/// not parse as a Separation), the dropped ones, `/All` and the capacity.
fn member_inks(pdf: &[u8]) -> Vec<String> {
    let doc =
        Document::open_gs_reading(Bytes::from(pdf.to_vec()), &Limits::default(), Repair::off())
            .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let inks = interpreter.inks(&page).expect("inks").inks;
    let mut out: Vec<String> = inks
        .spots
        .iter()
        .map(|name| format!("spot {}", String::from_utf8_lossy(name.as_bytes())))
        .collect();
    out.extend(inks.first.iter().map(|first| match first {
        Some(first) => format!("equivalent {} {}", chain(&first.space), first.component),
        None => String::from("no equivalent"),
    }));
    out.push(format!(
        "dropped {:?}, all {}, capacity {:?}",
        inks.dropped, inks.all, inks.capacity
    ));
    out
}

/// T4 of S1-198 (D1 at the NChannel attributes; measure `s1198` `nch_col`, `nch_proc`): under the
/// gs reading the inks of a `/Colorants` entry and of a `/Process /ColorSpace` that name a
/// `/ColorSpace` resource equal the inks of the twins with the member written directly, and `cs`
/// gives one `pdf.gs_reading` note naming `/CS0` (diff review P1, item 1). Catches the entry not
/// resolved at the inks' first setting (no equivalent), `/Process /ColorSpace` not resolved (`C` a
/// spot colourant) and the note missing at the attributes.
#[test]
fn held_attribute_name_gives_the_twin_inks() {
    const NOTE: &str = "/CS0 inside the colour space names a /ColorSpace resource";
    let page = |space: &str, held: &str, op: &str| {
        let held = format!("/CS1 {space} {held}");
        member_page(&member_fill(op), &held, "", &[(7, nch_proc_tint())])
    };
    let rows = [
        (
            "nch_col",
            page(&nch_col("/CS0"), &format!("/CS0 {SEP}"), "1 sc"),
            page(&nch_col(SEP), &format!("/CS0 {SEP}"), "1 sc"),
        ),
        (
            "nch_proc",
            page(&nch_proc("/CS0"), "/CS0 /DeviceCMYK", "1 1 sc"),
            page(&nch_proc("/DeviceCMYK"), "/CS0 /DeviceCMYK", "1 1 sc"),
        ),
    ];
    let mut wrong = Vec::new();
    for (name, case, twin) in &rows {
        let (got, want) = (member_inks(case), member_inks(twin));
        if got != want || !want.iter().any(|ink| ink == "spot Spot") {
            wrong.push(format!("{name}: {got:?} against {want:?}"));
        }
        let (outcome, _) = spaces(case, false, true);
        let notes = outcome
            .warnings
            .iter()
            .chain(&outcome.repairs)
            .filter(|note| note.code == "pdf.gs_reading" && note.text.contains(NOTE))
            .count();
        if notes != 1 {
            wrong.push(format!("{name}: {notes} notes: {:?}", outcome.warnings));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The outcome of [`Interpreter::inks`] of page 1 read as [`member_inks`] reads it, the
/// interpreter's gs reading `gs`, and its record: the spot colourants, the dropped ones,
/// `Feature::InkDrop`, then as `code colourant clause` the `pdf.gs_limit` notes, the notes naming
/// §8.9.7 and the repairs, and the number of S1-198 notes of a held `/CS0` (brief S1-201, T1).
fn inline_inks(pdf: &[u8], gs: bool) -> (Outcome, Vec<String>) {
    const HELD: &str = "/CS0 inside the colour space names a /ColorSpace resource";
    let doc =
        Document::open_gs_reading(Bytes::from(pdf.to_vec()), &Limits::default(), Repair::off())
            .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(gs);
    let page = doc.page(1).expect("page 1").expect("page");
    let outcome = interpreter.inks(&page).expect("inks");
    let names = |list: &[ifpdf_model::Name]| {
        list.iter()
            .map(|name| String::from_utf8_lossy(name.as_bytes()).into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut record = vec![
        format!("spots [{}]", names(&outcome.inks.spots)),
        format!("dropped [{}]", names(&outcome.inks.dropped)),
        format!("ink drop {}", outcome.features.contains(&Feature::InkDrop)),
    ];
    for note in outcome.warnings.iter().chain(&outcome.repairs) {
        let clause = note.text.contains("8.9.7");
        if note.code == "pdf.gs_limit" || note.code == "pdf.gs_repair" || clause {
            let colourant = note
                .text
                .split("spot colourant ")
                .nth(1)
                .and_then(|rest| rest.split(' ').next())
                .unwrap_or("-");
            let clause = if clause { "8.9.7" } else { "-" };
            record.push(format!("{} {colourant} {clause}", note.code));
        }
    }
    let held = outcome
        .warnings
        .iter()
        .filter(|note| note.code == "pdf.gs_reading" && note.text.contains(HELD))
        .count();
    record.push(format!("held notes {held}"));
    (outcome, record)
}

/// T1 of S1-201 (D1; measures `s1201` `inl_ix`, `inl_res_beyond`, `s1201_d` `inl_ixres_beyond`):
/// under the gs reading a spot colourant registered beyond the page capacity by a colour space
/// written in an inline image is dropped, as gs 10.08 leaves it off `tiffsep` and `psdcmyk`, with
/// one `pdf.content` note naming §8.9.7 (brief S1-252, P3h H8) where the `pdf.gs_limit` note of
/// the reading off is;
/// without the gs reading, and for a `/CS` that names a resource, the colourant keeps its plate
/// (S1-172 D8). Catches no drop, the feature or the note missing or of another code ((a) on),
/// the drop outside the gs reading ((a) off), the drop keyed on any inline image ((b)), the drop
/// before the capacity test ((b), whose `/Other` is written inline within it) and "written" keyed
/// on no resource name inside the space ((d)).
#[test]
fn inline_written_spot_beyond_the_capacity_is_dropped_under_the_gs_reading() {
    let other = SEP.replace("/Spot", "/Other");
    let held = format!("/CS0 {SEP}");
    let after = |second: &str| [member_inline(&other), member_inline(second)].join(&b' ');
    let inl_ix = Page::new(&member_inline(&format!("[/I {SEP} 0 <ff>]")), b"<< >>").bytes();
    let rows: [(&str, Vec<u8>, bool, [&str; 5]); 4] = [
        (
            "inl_ix on",
            inl_ix.clone(),
            true,
            [
                "spots []",
                "dropped [Spot]",
                "ink drop true",
                "pdf.content Spot 8.9.7",
                "held notes 0",
            ],
        ),
        (
            "inl_ix off",
            inl_ix.clone(),
            false,
            [
                "spots [Spot]",
                "dropped []",
                "ink drop false",
                "pdf.gs_limit Spot -",
                "held notes 0",
            ],
        ),
        (
            "inl_res_beyond on",
            member_page(&after("/CS0"), &held, "", &[]),
            true,
            [
                "spots [Other Spot]",
                "dropped []",
                "ink drop false",
                "pdf.gs_limit Spot -",
                "held notes 0",
            ],
        ),
        (
            "inl_ixres_beyond on",
            member_page(&after("[/I /CS0 0 <ff>]"), &held, "", &[]),
            true,
            [
                "spots [Other]",
                "dropped [Spot]",
                "ink drop true",
                "pdf.content Spot 8.9.7",
                "held notes 1",
            ],
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, gs, want) in &rows {
        let (_, got) = inline_inks(pdf, *gs);
        if got != want {
            wrong.push(format!("{name}: {got:?} against {want:?}"));
        }
    }
    // The note of the drop is where the registration is placed: the place of the `pdf.gs_limit`
    // note of the reading off.
    let place = |gs: bool, code: &str, text: &str| {
        let (outcome, _) = inline_inks(&inl_ix, gs);
        outcome
            .warnings
            .iter()
            .find(|note| note.code == code && note.text.contains(text))
            .map(|note| (note.object, note.offset))
    };
    let on = place(true, "pdf.content", "8.9.7");
    let off = place(false, "pdf.gs_limit", "Spot");
    if on.is_none() || on != off {
        wrong.push(format!("inl_ix place: {on:?} against {off:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `text` with each `@k` (k 0…9) replaced by the object number `base + k`.
fn at_base(text: &str, base: u32) -> String {
    (0..10u32).rev().fold(text.to_string(), |text, k| {
        text.replace(&format!("@{k}"), &(base + k).to_string())
    })
}

/// A page calling the forms 5, 6, … in turn (T5 of S1-198): form `i` runs `body` with the
/// resources `<< /ColorSpace << held[i] >> more >>`. The shared objects `objs(base)` are numbered
/// from `base`, and `@k` in `held` and `more` is `base + k`: one copy at 10 for every form, or with
/// `copies` a copy at 110, 210, … for each form (the twin: no object shared).
fn shared_page(
    body: &str,
    held: &[&str],
    more: &str,
    objs: &dyn Fn(u32) -> Vec<(u32, Vec<u8>)>,
    copies: bool,
) -> Vec<u8> {
    let calls: String = (0..held.len()).map(|i| format!("/F{i} Do ")).collect();
    let xobjects: String = (0..held.len())
        .map(|i| format!("/F{i} {} 0 R ", 5 + i))
        .collect();
    let resources = format!("<< /XObject << {xobjects}>> >>");
    let mut page = Page::new(calls.as_bytes(), resources.as_bytes());
    for (i, held) in held.iter().enumerate() {
        let base = if copies { 110 + 100 * i as u32 } else { 10 };
        let own = at_base(&format!("<< /ColorSpace << {held} >> {more} >>"), base);
        page = page
            .obj(
                5 + i as u32,
                &form(body.as_bytes(), Some(own.as_bytes()), b""),
            )
            .objs(&objs(base));
    }
    page.bytes()
}

/// T5 of S1-198 (D4): one indirect space object painted from forms whose resources hold `/CS0` as
/// spaces of different families reads each caller's `/CS0`: the `cs` of a shared `[/Indexed /CS0
/// 0 <ff>]` from a caller that holds no `/CS0` and two that hold `/DeviceGray` and a Separation;
/// that `cs` on a page whose group `/CS` is that object; an image XObject in it; a shading with a
/// `/CS0` alternate at `sh` and a shading pattern of it, from callers holding `/DeviceRGB` and a
/// CalRGB: the spaces and the class equal those of the twin with a copy of the shared objects per
/// caller. A form G painting the shared space, called from H1 in two fill spaces and from H2,
/// whose `/CS0` are Separations of two names, gives both inks. Catches a cache by object or place
/// alone, a refusal cached without its unfound name, an entry shared between sites with and
/// without the lookup, and the check that does not mark the frame.
#[test]
fn shared_space_reads_each_callers_name() {
    const TEXT: &str = "unknown colour space";
    let indexed = |base: u32| vec![(base, b"[/Indexed /CS0 0 <ff>]".to_vec())];
    let image = |base: u32| {
        let mut objs = indexed(base);
        objs.push((base + 1, member_image(&format!("{base} 0 R"))));
        objs
    };
    let rgb_tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >>";
    let shading = move |base: u32| {
        let space = format!("[/Separation /Spot /CS0 {rgb_tint}]");
        vec![(base, axial(&space, 1).into_bytes())]
    };
    let pattern = move |base: u32| {
        let mut objs = shading(base);
        let body = format!("<< /PatternType 2 /Shading {base} 0 R >>");
        objs.push((base + 1, body.into_bytes()));
        objs
    };
    let sep = format!("/CS0 {SEP}");
    let gray = [
        "/X @0 0 R",
        "/X @0 0 R /CS0 /DeviceGray",
        &format!("/X @0 0 R {sep}"),
    ];
    let alternates = [
        "/CS0 /DeviceRGB",
        "/CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>]",
    ];
    let indexed_both = ["Indexed(DeviceGray)", "Indexed(Separation(DeviceCMYK))"];
    let alternate_both = ["Separation(DeviceRGB)", "Separation(CalRGB)"];
    type Objs<'a> = &'a dyn Fn(u32) -> Vec<(u32, Vec<u8>)>;
    type Row<'a> = (
        &'a str,
        &'a str,
        &'a [&'a str],
        &'a str,
        Objs<'a>,
        [&'a str; 2],
    );
    let rows: [Row; 4] = [
        (
            "cs",
            "/X cs 0 sc 0 0 10 10 re f",
            &gray,
            "",
            &indexed,
            indexed_both,
        ),
        (
            "image",
            "q 10 0 0 10 0 0 cm /Im Do Q",
            &["/CS0 /DeviceGray", &sep],
            "/XObject << /Im @1 0 R >>",
            &image,
            indexed_both,
        ),
        (
            "sh",
            "/Sh sh",
            &alternates,
            "/Shading << /Sh @0 0 R >>",
            &shading,
            alternate_both,
        ),
        (
            "pattern",
            "/Pattern cs /P scn 0 0 10 10 re f",
            &alternates,
            "/Pattern << /P @1 0 R >>",
            &pattern,
            alternate_both,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, body, held, more, objs, families) in rows {
        let (outcome, got) = spaces(&shared_page(body, held, more, objs, false), false, true);
        let (outcome_twin, want) = spaces(&shared_page(body, held, more, objs, true), false, true);
        let got = (got, class_on(&outcome, TEXT));
        let want = (want, class_on(&outcome_twin, TEXT));
        let seen = |family: &str| want.0.iter().any(|seen| seen.contains(family));
        if got != want || !families.iter().all(|family| seen(family)) {
            wrong.push(format!("{name}: {got:?} against {want:?}"));
        }
    }
    let grouped = |x: u32| {
        Page::new(
            b"/X cs 0 sc 0 0 10 10 re f",
            format!("<< /ColorSpace << /X {x} 0 R /CS0 /DeviceGray >> >>").as_bytes(),
        )
        .objs(&indexed(10))
        .objs(&indexed(11))
        .page_extra(b"/Group << /S /Transparency /CS 10 0 R >>")
        .bytes()
    };
    let (outcome, got) = spaces(&grouped(10), false, true);
    let (outcome_twin, want) = spaces(&grouped(11), false, true);
    let got = (got, class_on(&outcome, TEXT));
    let want = (want, class_on(&outcome_twin, TEXT));
    if got != want
        || !want
            .0
            .iter()
            .any(|seen| seen.contains("Indexed(DeviceGray)"))
    {
        wrong.push(format!("page group: {got:?} against {want:?}"));
    }
    let spot = |name: &str| {
        format!(
            "<< /ColorSpace << /CS0 [/Separation /{name} /DeviceCMYK {F1_TEXT}] >> /XObject << /G 20 0 R >> >>"
        )
    };
    let inks = Page::new(
        b"/H1 Do /H2 Do",
        b"<< /XObject << /H1 5 0 R /H2 6 0 R >> >>",
    )
    .objs(&indexed(10))
    .obj(
        20,
        &form(
            b"/X cs 0 sc 0 0 10 10 re f",
            Some(b"<< /ColorSpace << /X 10 0 R >> >>"),
            b"",
        ),
    )
    .obj(
        5,
        &form(
            b"0 g /G Do 0 0 0 1 k /G Do",
            Some(spot("SpotA").as_bytes()),
            b"",
        ),
    )
    .obj(
        6,
        &form(b"0 0 0 1 k /G Do", Some(spot("SpotB").as_bytes()), b""),
    )
    .bytes();
    let got = member_inks(&inks);
    if !["spot SpotA", "spot SpotB"]
        .iter()
        .all(|ink| got.iter().any(|seen| seen == ink))
    {
        wrong.push(format!("inks: {got:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T6 of S1-198 (D5; measures `s1198` `pg_unused`, `pg_bad`, `pg_knock`, `s1198_dev`): under the
/// gs reading a page group `/K true /CS /Foo` on a page whose resources hold an unused `/ca 0.5`
/// ExtGState, and `/CS /CS0` held as `[/Foo]` with that ExtGState used, drop the whole page group
/// (no group in the page scope, no page group space) with one drawn `pdf.gs_repair`, a stop under
/// the switch, and no `pdf.gs_reading` note for the held value; without a sign the group is kept
/// with its `/K`, no note; `/CS0` held as a Separation whose alternate is a name keeps the group.
/// Catches only `/CS` dropped, a used sign required, a held value that does not parse kept as a
/// found name, the gate on the sign missing, every held value that refuses dropped, and the note
/// drawn under the switch.
#[test]
fn page_group_without_a_space_is_ignored_on_a_page_with_transparency() {
    const TEXT: &str = "gives no colour space on a page with transparency";
    const READ: &str = "read as that resource";
    let page = |cs: &str, held: &str, sign: bool, content: &str| {
        let resources = format!(
            "<< /ColorSpace << {held} >> {} >>",
            if sign {
                "/ExtGState << /A << /ca 0.5 >> >>"
            } else {
                ""
            }
        );
        let group = format!("/Group << /S /Transparency /K true /CS {cs} >>");
        Page::new(content.as_bytes(), resources.as_bytes())
            .page_extra(group.as_bytes())
            .bytes()
    };
    const FILL: &str = "0 0 0 1 k 10 10 50 50 re f";
    const USED: &str = "/A gs 0 0 0 1 k 10 10 50 50 re f";
    let separation = format!("/CS0 [/Separation /S /CS1 {F1_TEXT}] /CS1 /DeviceCMYK");
    let rows = [
        ("a", page("/Foo", "", true, FILL), false),
        ("b", page("/CS0", "/CS0 [/Foo]", true, USED), false),
        ("c", page("/CS0", "/CS0 [/Foo]", false, FILL), true),
        ("d", page("/CS0", &separation, true, FILL), true),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, kept) in &rows {
        for stop in [false, true] {
            let (outcome, record) = spaces(pdf, stop, true);
            let scope = if *kept {
                "page scope group K true"
            } else {
                "page scope no group"
            };
            let class = class_on(&outcome, TEXT);
            let notes = outcome
                .repairs
                .iter()
                .filter(|note| note.text.contains(TEXT))
                .count();
            let want_class = match (kept, stop) {
                (true, _) => "none",
                (false, false) => "drawn",
                (false, true) => "stop",
            };
            let stopped = outcome
                .repairs
                .iter()
                .any(|note| note.text.ends_with(GS_STOP));
            let fine = record.first().map(String::as_str) == Some(scope)
                && (*kept || record.last().map(String::as_str) == Some("page group none"))
                && class == want_class
                && notes == usize::from(!kept)
                && stopped == (stop && !kept)
                && (*name == "d" || !has(&outcome, "pdf.gs_reading", READ));
            if !fine {
                wrong.push(format!(
                    "({name}) switch {stop}: {record:?}, {class}, {notes} notes, {:?}",
                    outcome.repairs
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The `run` and `inks` outcomes of page 1 of one interpreter with the gs reading (under its stop
/// variant if `stop`) and a stub tint check that holds for a Separation `Spot` only; the number of
/// calls of the check (brief S1-184, T2a).
fn tint_runs(pdf: &[u8], stop: bool) -> (Outcome, Outcome, usize) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let bytes = Bytes::from(pdf.to_vec());
    let doc = if stop {
        Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
    } else {
        Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    interpreter.set_tint_check(ifpdf_content::TintCheck::new(move |_, space, _, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        matches!(space, ColorSpace::Separation { name, .. } if name.as_bytes() == b"Spot")
    }));
    let page = doc.page(1).expect("page 1").expect("page");
    let run = interpreter
        .run(&page, &mut Recorder::default())
        .expect("a run");
    let inks = interpreter.inks(&page).expect("inks");
    (run, inks, calls.load(Ordering::SeqCst))
}

/// T2a of S1-184 (D2; measures `s1184` `tf_*`, `s1184_dev` `tf2_imask`, `s1184_mb` `tf_maskb`):
/// with a stub check that holds for the Separation `Spot`, under the switch a fill, a stroke and a
/// show inside a text object stop (the show ends the page content in `run` and in `inks` alike:
/// the Separation `Other` after it is not read); `scn` without a paint, `sh`, an image and an
/// inline stencil mask in the space ask nothing; in a soft mask group the mask is dropped. Without
/// the switch the check is never called. Catches asking at `scn`, at images or stencil masks,
/// outside the switch, or a run that does not consult the check.
#[test]
fn tint_check_asked_at_paints_under_the_switch() {
    const TINT: &str = "leaves fewer results than outputs";
    let spot = [b"[/Separation /Spot /DeviceCMYK ".as_slice(), F1, b"]"].concat();
    let other = [b"[/Separation /Other /DeviceCMYK ".as_slice(), F1, b"]"].concat();
    let spaces = [
        b"/ColorSpace << /CS0 ".as_slice(),
        &spot,
        b" /CS1 ",
        &other,
        b" >>",
    ]
    .concat();
    let shading = [
        b" /Shading << /Sh << /ShadingType 2 /Coords [0 0 100 0] /ColorSpace ".as_slice(),
        &spot,
        b" /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>",
    ]
    .concat();
    let image = stream(
        &[
            b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace "
                .as_slice(),
            &spot,
        ]
        .concat(),
        b"\x80",
    );
    let page = |content: &[u8]| {
        let resources = [
            b"<< ".as_slice(),
            &spaces,
            &shading,
            b" /Font << /H 7 0 R >> /XObject << /Im 5 0 R >> >>",
        ]
        .concat();
        Page::new(content, &resources)
            .obj(7, HELV)
            .obj(5, &image)
            .bytes()
    };
    let after = b" /CS1 cs 1 scn 50 50 10 10 re f".as_slice();
    // The content, the class of the note under the switch, whether `run` and `inks` cut.
    let rows: [(&[u8], &str, bool); 8] = [
        (b"/CS0 cs 0.7 scn 10 10 50 50 re f", "stop", false),
        (b"/CS0 CS 0.7 SCN 10 10 50 50 re S", "stop", false),
        (
            b"/CS0 cs 0.7 scn BT /H 20 Tf 10 10 Td (H) Tj ET",
            "drawn",
            true,
        ),
        (b"/CS0 cs 0.7 scn", "none", false),
        (b"/Sh sh", "none", false),
        (
            b"/CS0 cs 0.7 scn q 50 0 0 50 0 0 cm /Im Do Q",
            "none",
            false,
        ),
        (
            b"/CS0 cs 0.7 scn q 50 0 0 50 0 0 cm BI /W 1 /H 1 /IM true /BPC 1 ID \x00 EI Q",
            "none",
            false,
        ),
        (b"/CS1 cs 1 scn 10 10 50 50 re f", "none", false),
    ];
    let mut wrong = Vec::new();
    for (content, with, cuts) in rows {
        let name = String::from_utf8_lossy(content).into_owned();
        let pdf = page(&[content, after].concat());
        let (run, inks, _) = tint_runs(&pdf, true);
        let got = class_on(&run, TINT);
        let other = |outcome: &Outcome| {
            outcome
                .inks
                .spots
                .iter()
                .any(|ink| ink.as_bytes() == b"Other")
        };
        let cut = run.cut.is_some() && inks.cut.is_some() && !other(&run) && !other(&inks);
        let read = run.cut.is_none() && inks.cut.is_none() && other(&run) && other(&inks);
        if got != with || (cuts && !cut) || (!cuts && got != "stop" && !read) {
            wrong.push(format!("{name}: {got} cut {:?} {:?}", run.cut, inks.cut));
        }
        let (run, _, calls) = tint_runs(&pdf, false);
        if calls != 0 || class_on(&run, TINT) != "none" {
            wrong.push(format!("{name} without the switch: {calls} calls"));
        }
    }
    let own = [b"<< ".as_slice(), &spaces, b" >>"].concat();
    let pdf = place("mask", b"/CS0 cs 0.7 scn 0 0 100 100 re f", &own, b"", b"");
    let (run, _, _) = tint_runs(&pdf, true);
    let dropped = run
        .repairs
        .iter()
        .any(|note| note.text.contains(TINT) && note.text.ends_with(MASK_DROPPED));
    if class_on(&run, TINT) != "drawn" || !dropped {
        wrong.push(format!("mask: {:?}", run.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T1 of S1-148 (D6; measures `s1148` `k_n4_k`, `k_n4_rgb`): under the switch `cs` of ICCBased
/// sRGB `/N 4`, read as DeviceCMYK, keeps the current colour after `k` and sets every component to
/// 0 after `rg`; without the switch both give the initial colour of the space read with the
/// profile's 3 components. With an `/Alternate /DeviceCMYK` that parses, under the switch it is
/// the alternate's initial colour (S1-138 K2 `cs-icc_n4rgbalt` `0,0,0,255`). Catches the initial
/// colour kept under the switch, the current colour kept across families or through a parsed
/// `/Alternate`.
#[test]
fn icc_count_colour_under_the_switch() {
    let mut wrong = Vec::new();
    for (name, before, dict, with) in [
        (
            "k_n4_k",
            b"0 1 1 0 k".as_slice(),
            b"/N 4".as_slice(),
            vec![0.0, 1.0, 1.0, 0.0],
        ),
        ("k_n4_rgb", b"1 0 0 rg", b"/N 4", vec![0.0, 0.0, 0.0, 0.0]),
        (
            "icc_n4rgbalt",
            b"0 1 1 0 k",
            b"/N 4 /Alternate /DeviceCMYK",
            vec![0.0, 0.0, 0.0, 1.0],
        ),
    ] {
        let content = [before, b" /CS0 cs 10 10 50 50 re f".as_slice()].concat();
        let pdf = spaced(
            &content,
            b"[/ICCBased 7 0 R]",
            b"",
            &[(7, stream(dict, SRGB))],
        );
        let (without, under) = (fills(&pdf, false, true).1, fills(&pdf, true, true).1);
        if without != [vec![0.0, 0.0, 0.0]] || under != [with.clone()] {
            wrong.push(format!("{name}: {without:?}, {under:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The D7 mark of each paint on page 1 with the gs reading, under its stop variant if `stop`: an
/// image's own mark, else the fill colour's.
fn short_marks(pdf: &[u8], stop: bool) -> (Outcome, Vec<bool>) {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = if stop {
        Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
    } else {
        Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut recorder = Recorder::default();
    let into = seen.clone();
    recorder.check = Some(Box::new(move |paint| {
        let mark = match &paint.kind {
            PaintKind::Image(image) => image.short_table(),
            _ => paint.state.fill.short_table(),
        };
        into.borrow_mut().push(mark);
    }));
    let outcome = interpreter.run(&page, &mut recorder).expect("a run");
    drop(recorder);
    let marks = seen.borrow().clone();
    (outcome, marks)
}

/// T1 of S1-148 (D7; measure `s1148` `sh_cs`, `sh_img0`): an `/Indexed` table shorter than
/// (hival + 1)·m bytes at `cs` writes the drawn note and marks the colour, kept by `sc`, and
/// stops under the switch; an image in it is marked, and under the switch not drawn and no stop; a
/// stream table whose decode fails leaves the use unmarked, where the same table decoded is
/// marked; in a soft mask's content nothing is read. Catches a missing registration or mark, a
/// stop at the image, or the reading taken in a soft mask.
#[test]
fn short_indexed_table() {
    const SHORT: &str = "Indexed table is shorter than (hival + 1)·m bytes";
    let short = b"[/Indexed /DeviceCMYK 1 <FF000000>]".as_slice();
    let mut wrong = Vec::new();
    // `sh_cs`: drawn note and a marked colour, kept by `sc`; a stop under the switch.
    let pdf = spaced(b"/CS0 cs 1 sc 10 10 50 50 re f", short, b"", &[]);
    let got = (class(&pdf, false, SHORT), class(&pdf, true, SHORT));
    let marks = short_marks(&pdf, false).1;
    if got != ("drawn", "stop") || marks != [true] {
        wrong.push(format!("cs sh_cs: {got:?} {marks:?}"));
    }
    // `sh_img0`: a marked image; under the switch not drawn, no stop.
    let pdf = image_page(
        &[b"/Height 1 /ColorSpace ".as_slice(), short].concat(),
        b"\x00",
    );
    let got = (class(&pdf, false, SHORT), class(&pdf, true, SHORT));
    let (without, with) = (short_marks(&pdf, false).1, short_marks(&pdf, true).1);
    if got != ("drawn", "drawn") || without != [true] || !with.is_empty() {
        wrong.push(format!("image sh_img0: {got:?} {without:?} {with:?}"));
    }
    // A stream table: decoded, marked; its decode failing, unmarked and no note.
    let space = b"[/Indexed /DeviceCMYK 1 7 0 R]".as_slice();
    let content = b"/CS0 cs 10 10 50 50 re f".as_slice();
    let good = [(7, stream(b"", b"\xFF\x00\x00\x00"))];
    let bad = [(7, stream(b"/Filter /FlateDecode", b"\xFF\x00\x00\x00"))];
    let decoded = spaced(content, space, b"", &good);
    let failed = spaced(content, space, b"", &bad);
    let got = (
        short_marks(&decoded, false).1,
        short_marks(&failed, false).1,
        class(&failed, false, SHORT),
    );
    if got != (vec![true], vec![false], "none") {
        wrong.push(format!("stream table: {got:?}"));
    }
    // In a soft mask's content the refusal stays: no note, no mark (diff review P1).
    let own = [b"<< /ColorSpace << /CS0 ".as_slice(), short, b" >> >>"].concat();
    let pdf = place("mask", b"/CS0 cs 1 sc 10 10 50 50 re f", &own, b"", b"");
    let got = (class(&pdf, false, SHORT), class(&pdf, true, SHORT));
    let marks = short_marks(&pdf, false).1;
    if got != ("none", "none") || marks.iter().any(|&mark| mark) {
        wrong.push(format!("mask sh_cs: {got:?} {marks:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The operations the sink records, without their places in the content (the twin of T1).
fn operations(sink: &Recorder) -> Vec<String> {
    sink.events
        .iter()
        .map(|event| match event {
            Event::Operator { name, visible, .. } => {
                format!("operator {} {visible}", String::from_utf8_lossy(name))
            }
            Event::Paint {
                kind,
                visible,
                glyphs,
                ..
            } => format!("paint {kind} {visible} {glyphs}"),
            Event::Enter(scope) => format!("enter {scope}"),
            Event::Leave(scope) => format!("leave {scope}"),
        })
        .collect()
}

const HELV: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
const RED: &[u8] = b"0 1 1 0 k 10 10 20 20 re f ";
const BLUE: &[u8] = b" 1 1 0 0 k 60 60 20 20 re f";
const SHOW: &[u8] = b"0 0 0 1 k BT /H 12 Tf 10 50 Td (A) Tj ";
const CALL3: &[u8] = b"BT /T 1 Tf 0 0 Td (a) Tj";

/// A page that runs `content` with the font `/H` (object 7) and the form `/X` (object 5, the
/// content `form` with the font) if `form` is not empty, with a print `Stamp` if `annotated`.
fn text_page(content: &[u8], form_body: &[u8], annotated: bool) -> Vec<u8> {
    let page = Page::new(
        content,
        b"<< /Font << /H 7 0 R >> /XObject << /X 5 0 R >> >>",
    )
    .obj(7, HELV)
    .obj(
        5,
        &form(form_body, Some(b"<< /Font << /H 7 0 R >> >>"), b""),
    );
    let page = if annotated {
        page.page_extra(b"/Annots [8 0 R]")
            .obj(
                8,
                b"<< /Type /Annot /Subtype /Stamp /Rect [80 0 100 20] /F 4 /AP << /N 9 0 R >> >>",
            )
            .obj(9, &form(b"0 1 0 0 k 0 0 20 20 re f", None, b""))
    } else {
        page
    };
    page.bytes()
}

/// A page that runs `content` with the Type 3 font `/T` (object 6), whose glyph `a` is `glyph`
/// (object 5) and whose resources hold the form `/F` (object 8, `called`).
fn glyph_page(content: &[u8], glyph: &[u8], called: &[u8]) -> Vec<u8> {
    Page::new(content, b"<< /Font << /T 6 0 R >> >>")
        .obj(5, &stream(b"", &[b"100 0 d0 ", glyph].concat()))
        .obj(
            6,
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [1 0 0 1 0 0] \
              /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
              /FirstChar 97 /LastChar 97 /Widths [100] /Resources << /XObject << /F 8 0 R >> >> >>",
        )
        .obj(8, &form(called, None, b""))
        .bytes()
}

/// T1 of S1-139 (D1; measures `s1139_cut`, `s1139_cut2`, `s1139_cut3`, `s1139_cut4`). Under the
/// switch a kind gs stops on inside a text object of the page or of a form, or in a Type 3 glyph
/// procedure or a form it calls, ends the page content there: the page draws as its twin cut at
/// the fault, every calling stream ended (page 4 of `s1139_cut`), with no refusing note; without
/// the switch it draws whole. With an annotation in `/Annots` the page refuses with the stop tail
/// (page 1), but not when the run reads no annotation (`-dShowAnnots=false`). In a text object of
/// a soft mask group the page draws with the soft mask dropped (S1-149 D4), as a hexadecimal kind
/// there; in a text object of a pattern cell it refuses without the never-stops mark; in a text
/// object of a print annotation's appearance it cuts (S1-145 D2, measure `s1145_sites`, `x_`; the
/// engine's `c_rg_atext` of K2). Catches the cut site too wide
/// (pattern, mask) or narrow (form, glyph, the form a glyph calls, appearance), a calling frame going on after
/// the cut, the glyph exception kept, the annotation stop lost or raised with no annotation read,
/// the cut without the switch. The show a cut in a glyph interrupts records no operator event: of
/// the twin, whose show ends, its `Tj` after the glyph is left out. T2 of S1-150 (D3; measure
/// `s1150_annots`): the cut page whose only annotation gs runs no appearance stream of cuts, with
/// no refusal: a print `Link` without `/AP` with a border (`linkb`), a hidden `Stamp` (`hidden`), a
/// print `Stamp` whose `/OC` is off (`oc`, by §8.11.3.3 where gs stops), a print `Stamp` whose
/// `/AS` names no state (`asmiss`). T2 of S1-162 (D1; measure `s1162_cut`, `c_`: gs exits 0 on
/// 25 kinds): a print `FreeText` without `/AP`, an own appearance the engine refuses as R11+,
/// cuts as the `Link` does. Catches the stop on the first annotation read, the cut raise placed
/// before the reading-mode or the `/OC` check, on an own or an empty appearance, and the subtype
/// list of own appearances kept.
#[test]
fn cut_page() {
    const RG: &str = "too few operands for rg";
    let fault = b"0.5 0.5 rg (B) Tj ET 0 1 0 0 k 20 80 10 10 re f".as_slice();
    let cat = |parts: &[&[u8]]| parts.concat();
    let glyph_body = b"0 0 1 0 k 20 40 30 30 re f ".as_slice();
    // The input, its twin, the text of the note.
    let rows: Vec<(&str, Vec<u8>, Vec<u8>, &str)> = vec![
        (
            "page: text object",
            text_page(&cat(&[RED, SHOW, fault, BLUE]), b"", false),
            text_page(&cat(&[RED, SHOW]), b"", false),
            RG,
        ),
        (
            "form: text object",
            text_page(&cat(&[RED, b"/X Do", BLUE]), &cat(&[SHOW, fault]), false),
            text_page(&cat(&[RED, b"/X Do"]), SHOW, false),
            RG,
        ),
        (
            "glyph",
            glyph_page(
                &cat(&[RED, CALL3, b" ET", BLUE]),
                &cat(&[glyph_body, b"0.5 0.5 rg 1 0 1 0 k 60 40 30 30 re f"]),
                b"",
            ),
            glyph_page(&cat(&[RED, CALL3]), glyph_body, b""),
            RG,
        ),
        (
            "glyph: form",
            glyph_page(
                &cat(&[RED, CALL3, b" ET", BLUE]),
                b"/F Do 1 0 1 0 k 60 40 30 30 re f",
                &cat(&[glyph_body, b"0.5 0.5 rg 0 1 0 0 k 20 10 10 10 re f"]),
            ),
            glyph_page(&cat(&[RED, CALL3]), b"/F Do", glyph_body),
            RG,
        ),
        (
            "page: ] in a text object",
            text_page(&cat(&[RED, SHOW, b"] (B) Tj ET", BLUE]), b"", false),
            text_page(&cat(&[RED, SHOW]), b"", false),
            "closing delimiter ]",
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, twin, text) in &rows {
        let (cut, cut_ops) = run_page(pdf, true, Options::default());
        let (_, twin_ops) = run_page(twin, true, Options::default());
        let (whole, whole_ops) = run_page(pdf, false, Options::default());
        let ops = operations(&cut_ops);
        let mut twin_ops = operations(&twin_ops);
        if let Some(at) = twin_ops.iter().position(|op| op == "leave glyph")
            && twin_ops
                .get(at + 1)
                .is_some_and(|op| op == "operator Tj true")
        {
            twin_ops.remove(at + 1);
        }
        if stops_on(&cut, text) != Some(Gs::Cuts) || ops != twin_ops {
            wrong.push(format!(
                "{name}: {:?} {ops:#?} against {twin_ops:#?}",
                cut.repairs
            ));
        }
        if stops_on(&whole, text) != Some(Gs::Draws) || operations(&whole_ops) == ops {
            wrong.push(format!("{name}: without the switch {:?}", whole.repairs));
        }
    }
    // Page 1: the same with a print `Stamp`; the run that reads no annotation cuts only.
    let annotated = text_page(&cat(&[RED, SHOW, fault, BLUE]), b"", true);
    let got = stops_on(&outcome(&annotated, true), RG);
    if got != Some(Gs::Stops) {
        wrong.push(format!("annotated: {got:?}"));
    }
    let hidden = Options {
        annotations: false,
        ..Options::default()
    };
    let got = stops_on(&run_page(&annotated, true, hidden).0, RG);
    if got != Some(Gs::Cuts) {
        wrong.push(format!("annotated, no annotation read: {got:?}"));
    }
    // S1-150 D3: the same page with one annotation (object 8, its appearance 9, the group 10).
    let uri = b" /A << /S /URI /URI (https://example.org/) >>".as_slice();
    let shapes: [(&str, Vec<u8>, Gs); 5] = [
        (
            "linkb",
            cat(&[b"/Subtype /Link /F 4 /Border [0 0 2] /C [1 0 0]", uri]),
            Gs::Cuts,
        ),
        (
            "hidden",
            b"/Subtype /Stamp /F 2 /AP << /N 9 0 R >>".to_vec(),
            Gs::Cuts,
        ),
        (
            "oc",
            b"/Subtype /Stamp /F 4 /AP << /N 9 0 R >> /OC 10 0 R".to_vec(),
            Gs::Cuts,
        ),
        (
            "asmiss",
            b"/Subtype /Stamp /F 4 /AS /Off /AP << /N << /On 9 0 R >> >>".to_vec(),
            Gs::Cuts,
        ),
        (
            "freetext",
            b"/Subtype /FreeText /F 4 /DA (0 g /H 12 Tf)".to_vec(),
            Gs::Cuts,
        ),
    ];
    for (name, keys, expected) in shapes {
        let pdf = Page::new(
            &cat(&[RED, SHOW, fault, BLUE]),
            b"<< /Font << /H 7 0 R >> >>",
        )
        .obj(7, HELV)
        .page_extra(b"/Annots [8 0 R]")
        .catalog_extra(b" /OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] >> >>")
        .obj(
            8,
            &cat(&[b"<< /Type /Annot /Rect [80 0 100 20] ", &keys, b" >>"]),
        )
        .obj(9, &form(b"0 1 0 0 k 0 0 20 20 re f", None, b""))
        .obj(10, b"<< /Type /OCG /Name (off) >>")
        .bytes();
        let got = outcome(&pdf, true);
        if stops_on(&got, RG) != Some(expected) {
            wrong.push(format!(
                "{name}: {:?} refused {:?}",
                got.repairs, got.refused
            ));
        }
    }
    // A text object of a mask draws with the soft mask dropped (S1-149 D4); of a pattern cell
    // stops; of an appearance cuts (S1-145 D2); a hexadecimal kind in a mask drops as well.
    let in_text = b"BT /H 12 Tf 10 50 Td (A) Tj 0.5 0.5 rg (B) Tj ET".as_slice();
    let with_font = b"<< /Font << /H 7 0 R >> >>".as_slice();
    let mask = place_page("mask", in_text, with_font, b"", b"")
        .obj(7, HELV)
        .bytes();
    let hex = place("mask", &[b"[12 <Z6>] 0 d", STROKE].concat(), b"", b"", b"");
    for (name, pdf, text) in [("mask", &mask, RG), ("mask: hex", &hex, HEX_ITEM)] {
        let got = outcome(pdf, true);
        let noted = got
            .repairs
            .iter()
            .any(|note| note.text.contains(text) && note.text.ends_with(MASK_DROPPED));
        if stops_on(&got, text) != Some(Gs::Draws) || !noted || !got.lenient.is_empty() {
            wrong.push(format!("{name}: {:?}", got.repairs));
        }
    }
    let pattern = place_page("pattern", in_text, with_font, b"", b"")
        .obj(7, HELV)
        .bytes();
    let appearance = Page::new(RED, b"<< >>")
        .page_extra(b"/Annots [8 0 R]")
        .obj(
            8,
            b"<< /Type /Annot /Subtype /Stamp /Rect [80 0 100 20] /F 4 /AP << /N 9 0 R >> >>",
        )
        .obj(9, &form(in_text, Some(with_font), b""))
        .obj(7, HELV)
        .bytes();
    let got = stops_on(&outcome(&appearance, true), RG);
    if got != Some(Gs::Cuts) {
        wrong.push(format!("appearance: {got:?}"));
    }
    let got = outcome(&pattern, true);
    let marked = got.lenient.iter().any(|note| note.contains(RG));
    if stops_on(&got, RG) != Some(Gs::Stops) || marked {
        wrong.push(format!(
            "pattern: {:?} lenient {:?}",
            got.repairs, got.lenient
        ));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A page that runs `RED` and `BLUE`, with a print `Stamp` over the page (object 8) whose
/// appearance (object 9) is `body` with the fonts `/H` (object 7) and `/T` (object 6, a Type 3 font
/// whose glyph `a` is `glyph`, object 12) and the form `/X` (object 5, `called`, with `/H`); a second
/// print `Stamp` in the corner (object 10) after it if `second`. As `method/s1145_sites_gen.py`.
fn stamp_page(body: &[u8], glyph: &[u8], called: &[u8], second: bool) -> Vec<u8> {
    let fonts: &[u8] = b"<< /Font << /H 7 0 R /T 6 0 R >> /XObject << /X 5 0 R >> >>";
    let annots: &[u8] = if second {
        b"/Annots [8 0 R 10 0 R]"
    } else {
        b"/Annots [8 0 R]"
    };
    Page::new(&[RED, BLUE].concat(), b"<< >>")
        .page_extra(annots)
        .obj(
            8,
            b"<< /Type /Annot /Subtype /Stamp /Rect [0 0 100 100] /F 4 /AP << /N 9 0 R >> >>",
        )
        .obj(9, &form(body, Some(fonts), b""))
        .obj(7, HELV)
        .obj(
            6,
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [1 0 0 1 0 0] \
              /CharProcs << /a 12 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
              /FirstChar 97 /LastChar 97 /Widths [100] >>",
        )
        .obj(12, &stream(b"", &[b"100 0 d0 ", glyph].concat()))
        .obj(5, &form(called, Some(b"<< /Font << /H 7 0 R >> >>"), b""))
        .obj(
            10,
            b"<< /Type /Annot /Subtype /Stamp /Rect [80 0 100 20] /F 4 /AP << /N 11 0 R >> >>",
        )
        .obj(11, &form(b"0 1 0 0 k 0 0 20 20 re f", None, b""))
        .bytes()
}

/// T1 of S1-145 (D2, D3; measure `s1145_sites`). Under the switch a kind gs stops on inside a text
/// object of a print `Stamp` appearance (`x_rg`, `x_cl`), of a form it calls (`f_rg`), or in a
/// Type 3 glyph shown from it (`a_rg`) cuts, with no refusing note: the appearance ends at the
/// fault and no later annotation is drawn (page 5 as the twin page 7: the appearance cut, no
/// second `Stamp`). At the appearance's top level (`k_rg`) and in a glyph shown from a text object
/// of a pattern cell (`p_rg`) it refuses with the stop tail. In the appearance of a kept annotation,
/// run as the `pdfwrite` check runs it, a hexadecimal kind in a text object is drawn (D3). Catches
/// the cut site not extended to an appearance, or extended to its top level or a pattern cell; a
/// later annotation drawn after an appearance cut, or S1-139's annotation stop raised for it (the
/// re-arm of the annotation phase); the kept appearance stopping on the hexadecimal kind.
#[test]
fn appearance_cut() {
    const RG: &str = "too few operands for rg";
    let cat = |parts: &[&[u8]]| parts.concat();
    let glyph_body = b"0 0 1 0 k 20 40 30 30 re f ".as_slice();
    let green = b" 0 1 0 0 k 50 10 20 20 re f".as_slice();
    // The input (page 5), its twin (page 7), the text of the note.
    let rows: Vec<(&str, Vec<u8>, Vec<u8>, &str)> = vec![
        (
            "x_rg",
            stamp_page(
                &cat(&[SHOW, b"0.5 0.5 rg (B) Tj ET", green]),
                b"",
                b"",
                true,
            ),
            stamp_page(SHOW, b"", b"", false),
            RG,
        ),
        (
            "f_rg",
            stamp_page(
                &cat(&[b"/X Do", green]),
                b"",
                &cat(&[SHOW, b"0.5 0.5 rg (B) Tj ET"]),
                true,
            ),
            stamp_page(b"/X Do", b"", SHOW, false),
            RG,
        ),
        (
            "a_rg",
            stamp_page(
                &cat(&[CALL3, b" ET", green]),
                &cat(&[glyph_body, b"0.5 0.5 rg 1 0 1 0 k 60 40 30 30 re f"]),
                b"",
                true,
            ),
            stamp_page(CALL3, glyph_body, b"", false),
            RG,
        ),
        (
            "x_cl",
            stamp_page(&cat(&[SHOW, b"] (B) Tj ET", green]), b"", b"", true),
            stamp_page(SHOW, b"", b"", false),
            "closing delimiter ]",
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, twin, text) in &rows {
        let (cut, cut_ops) = run_page(pdf, true, Options::default());
        let (_, twin_ops) = run_page(twin, true, Options::default());
        let ops = operations(&cut_ops);
        let mut twin_ops = operations(&twin_ops);
        if let Some(at) = twin_ops.iter().position(|op| op == "leave glyph")
            && twin_ops
                .get(at + 1)
                .is_some_and(|op| op == "operator Tj true")
        {
            twin_ops.remove(at + 1);
        }
        if stops_on(&cut, text) != Some(Gs::Cuts) || ops != twin_ops {
            wrong.push(format!(
                "{name}: {:?} {ops:#?} against {twin_ops:#?}",
                cut.repairs
            ));
        }
    }
    // Refused: the appearance's top level, a glyph shown from a pattern cell.
    let top = stamp_page(
        &cat(&[b"0 0 1 0 k 20 40 30 30 re f 0.5 0.5 rg", green]),
        b"",
        b"",
        true,
    );
    let pattern = place_page(
        "pattern",
        &cat(&[CALL3, b" ET", green]),
        b"<< /Font << /T 6 0 R >> >>",
        b"",
        b"",
    )
    .obj(
        6,
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [1 0 0 1 0 0] \
          /CharProcs << /a 12 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
          /FirstChar 97 /LastChar 97 /Widths [100] >>",
    )
    .obj(
        12,
        &stream(
            b"",
            &cat(&[
                b"100 0 d0 ",
                glyph_body,
                b"0.5 0.5 rg 1 0 1 0 k 60 40 30 30 re f",
            ]),
        ),
    )
    .bytes();
    for (name, pdf) in [("k_rg", &top), ("p_rg", &pattern)] {
        let got = outcome(pdf, true);
        if stops_on(&got, RG) != Some(Gs::Stops) {
            wrong.push(format!("{name}: {:?}", got.repairs));
        }
    }
    // Kept: the hexadecimal kind in a text object of the appearance, as the `pdfwrite` check runs
    // a kept annotation.
    let hex = stamp_page(
        &cat(&[SHOW, b"[12 <Z6>] 0 d (B) Tj ET", green]),
        b"",
        b"",
        false,
    );
    let doc = Document::open_gs_reading_stop(Bytes::from(hex), &Limits::default(), Repair::off())
        .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let list = page
        .annotations_kept(Purpose::Print, &|_| true)
        .expect("the annotations")
        .value;
    let got = interpreter
        .annotation_inks(
            &page,
            &std::sync::Arc::new(list),
            0,
            true,
            &mut PageWork::default(),
        )
        .map(|outcome| stops_on(&outcome, HEX_ITEM));
    if !matches!(got, Ok(Some(Gs::Draws))) {
        wrong.push(format!("kept: hex {got:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T4 of S1-162 (D2 (b); measures `s1162_cut`, `k_rectn`, `k_wm`, `kc_rectn`, `kc_wm`): under the
/// switch an entry the stop variant marks stops the page run where the run reaches its
/// annotation, with the text of the list refusal: not after a cut in an earlier annotation's
/// appearance, where gs reaches none ((a) `/Rect null`, (b) a widget whose `/Parent` refers to an
/// undefined object); without the cut it stops (c); a hidden annotation with `/Rect null` on a
/// clean page stops (d); the run of that annotation alone, as the `pdfwrite` check runs it,
/// raises none (e). Catches a raise after the flags filter (d), a raise at the list (a, b) and in
/// the run of one annotation (e). One device: `nullpage`, `txtwrite` and the raster share the
/// run.
#[test]
fn entry_marks_stop_where_the_run_reaches_them() {
    let rect_null: &[u8] =
        b"<< /Type /Annot /Subtype /Stamp /Rect null /F 4 /AP << /N 11 0 R >> >>";
    let widget: &[u8] =
        b"<< /Type /Annot /Subtype /Widget /Parent 99 0 R /Rect [80 0 100 20] /F 4 \
          /AP << /N 11 0 R >> >>";
    let hidden: &[u8] = b"<< /Type /Annot /Subtype /Stamp /Rect null /F 2 /AP << /N 11 0 R >> >>";
    let fonts: &[u8] = b"<< /Font << /H 7 0 R >> >>";
    // A print `Stamp` over the page (object 8) whose appearance is cut in a text object if `cut`,
    // then `second` (object 10).
    let page =
        |cut: bool, second: &[u8]| {
            let fault: &[u8] = if cut { b"0.5 0.5 rg " } else { b"" };
            Page::new(&[RED, BLUE].concat(), b"<< >>")
            .page_extra(b"/Annots [8 0 R 10 0 R]")
            .obj(
                8,
                b"<< /Type /Annot /Subtype /Stamp /Rect [0 0 100 100] /F 4 /AP << /N 9 0 R >> >>",
            )
            .obj(9, &form(&[SHOW, fault, b"(B) Tj ET"].concat(), Some(fonts), b""))
            .obj(7, HELV)
            .obj(10, second)
            .obj(11, &form(b"0 1 0 0 k 0 0 20 20 re f", None, b""))
            .bytes()
        };
    let clean = Page::new(&[RED, BLUE].concat(), b"<< >>")
        .page_extra(b"/Annots [10 0 R]")
        .obj(10, hidden)
        .obj(11, &form(b"0 1 0 0 k 0 0 20 20 re f", None, b""))
        .bytes();
    let rect = format!("/Rect of the annotation is null{GS_STOP}");
    let parent = format!("{}{GS_STOP}", ifpdf_model::WIDGET_NO_FIELD);
    let rows: [(&str, Vec<u8>, Option<&str>); 5] = [
        ("a_rect_after_cut", page(true, rect_null), None),
        ("b_parent_after_cut", page(true, widget), None),
        ("c_rect", page(false, rect_null), Some(&rect)),
        ("c_parent", page(false, widget), Some(&parent)),
        ("d_hidden_rect", clean, Some(&rect)),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, expected) in rows {
        let doc =
            Document::open_gs_reading_stop(Bytes::from(pdf), &Limits::default(), Repair::off())
                .expect("the file opens");
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        interpreter.set_gs_reading(true);
        let page = doc.page(1).expect("page 1").expect("page");
        let got = interpreter
            .run(&page, &mut Recorder::default())
            .map(|_| ())
            .map_err(|e| e.message);
        if got.as_ref().err().map(String::as_str) != expected {
            wrong.push(format!("{name}: {got:?}"));
        }
    }
    // (e) The run of the marked annotation alone (`Interpreter::annotation_inks`).
    let doc = Document::open_gs_reading_stop(
        Bytes::from(page(false, rect_null)),
        &Limits::default(),
        Repair::off(),
    )
    .expect("the file opens");
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let one = doc.page(1).expect("page 1").expect("page");
    let list = std::sync::Arc::new(one.annotations().expect("the list reads").value);
    let picked = interpreter.annotation_inks(&one, &list, 1, false, &mut PageWork::default());
    if let Err(e) = picked {
        wrong.push(format!("e_pick: {}", e.message));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The clip chain of a paint, from the top node: each text clip node with the code and the gs
/// origin of its glyphs.
fn clip_chain(clip: &Clip) -> String {
    let mut parts = Vec::new();
    let mut at = Some(clip);
    while let Some(node) = at {
        match node {
            Clip::Page => {}
            Clip::Path { .. } => parts.push("path".to_string()),
            Clip::Text { glyphs, .. } => parts.push(format!(
                "text {:?}",
                glyphs
                    .iter()
                    .map(|(_, glyph)| (glyph.code, glyph.gs.map(|gs| gs.origin)))
                    .collect::<Vec<_>>()
            )),
        }
        at = node.parent().map(|parent| parent.as_ref());
    }
    parts.join(" < ")
}

/// The run of page 1 under the stop variant of the gs reading: the path paints and the text paints
/// apart, each in its order, with its clip chain.
fn clipped_paints(pdf: &[u8]) -> (Outcome, Vec<String>, Vec<String>) {
    let bytes = Bytes::from(pdf.to_vec());
    let doc = Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
        .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let seen = std::rc::Rc::new(std::cell::RefCell::new((Vec::new(), Vec::new())));
    let mut recorder = Recorder::default();
    let into = seen.clone();
    recorder.check = Some(Box::new(move |paint| {
        let clip = clip_chain(&paint.state.clip);
        let mut seen = into.borrow_mut();
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                seen.0.push(format!("{fill:?} {stroke} clip [{clip}]"));
            }
            PaintKind::Text { glyphs, .. } => {
                let codes: Vec<u32> = glyphs.iter().map(|glyph| glyph.code).collect();
                seen.1.push(format!("{codes:?} clip [{clip}]"));
            }
            _ => seen.1.push(format!("other clip [{clip}]")),
        }
    }));
    let outcome = interpreter.run(&page, &mut recorder).expect("a run");
    drop(recorder);
    let (paths, texts) = seen.borrow().clone();
    (outcome, paths, texts)
}

/// T2 of S1-145 (D1; measures `s1145_textops`, `s1145_textclip`). Under the switch path painting
/// inside a text object of the page is drawn in place with D1's note, no cut and no refusal (the
/// page as its twin with the fill after `ET`), and the inner `ET` of a nested `BT` writes no note; after a show in a clipping mode it paints with no
/// text clip, and a nested `BT … ET` ends nothing: the fill after the inner `ET` is unclipped, the
/// one after the outer `ET` clipped by the glyphs of both shows in one node (`c7_bte`: the twin
/// with the second show in the same text object). A second nested `BT` before the inner `ET`
/// (depth 2, not measured) refuses as at the base. Catches D1 given a stop or a cut class (the
/// page's text object is a cut site), the inner `ET` clipping or the mark never cleared, and depth
/// 2 drawn.
#[test]
fn text_object_operators_drawn() {
    const D1: &str = "inside a text object: drawn";
    let cat = |parts: &[&[u8]]| parts.concat();
    let fill = b" 0 0 200 200 re f".as_slice();
    let rows: Vec<(&str, Vec<u8>, Vec<u8>)> = vec![
        (
            "re f inside",
            text_page(&cat(&[SHOW, b"20 20 60 60 re f (B) Tj ET"]), b"", false),
            text_page(&cat(&[SHOW, b"(B) Tj ET 20 20 60 60 re f"]), b"", false),
        ),
        (
            "nested BT",
            text_page(
                &cat(&[
                    b"BT /H 120 Tf 7 Tr 20 40 Td (A) Tj BT 60 40 Td (B) Tj ET",
                    fill,
                    b" ET",
                    fill,
                ]),
                b"",
                false,
            ),
            text_page(
                &cat(&[
                    &fill[1..],
                    b" BT /H 120 Tf 7 Tr 20 40 Td (A) Tj 40 0 Td (B) Tj ET",
                    fill,
                ]),
                b"",
                false,
            ),
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, twin) in &rows {
        let (got, paths, texts) = clipped_paints(pdf);
        let (_, twin_paths, twin_texts) = clipped_paints(twin);
        // Nested: one note each for `BT`, `re` and `f` inside, none at the inner `ET`.
        let notes = got
            .repairs
            .iter()
            .filter(|note| note.text.contains(D1))
            .count();
        if stops_on(&got, D1) != Some(Gs::Draws)
            || notes != got.repairs.len()
            || (*name == "nested BT" && notes != 3)
            || paths != twin_paths
            || texts != twin_texts
        {
            wrong.push(format!(
                "{name}: {:?} {paths:#?} {texts:#?} against {twin_paths:#?} {twin_texts:#?}",
                got.repairs
            ));
        }
    }
    let deeper = text_page(
        &cat(&[
            b"BT /H 120 Tf 7 Tr 20 40 Td (A) Tj BT BT 60 40 Td (B) Tj ET",
            fill,
            b" ET",
            fill,
        ]),
        b"",
        false,
    );
    let got = outcome(&deeper, true);
    const BASE: &str = "BT inside a text object: executed";
    if !got.features.contains(&Feature::GsRepair)
        || !got.refused.iter().any(|text| text == BASE)
        || !got.lenient.iter().any(|text| text == BASE)
    {
        wrong.push(format!(
            "depth 2: {:?} lenient {:?}",
            got.repairs, got.lenient
        ));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The tail of the note of the S1-149 D4 drop.
const MASK_DROPPED: &str = ": the soft mask dropped under -dPDFSTOPONERROR";

/// T5 of S1-149 (D4; measures `s1149_mask`, `s1149_more` `n_two`: under `-dPDFSTOPONERROR` gs
/// paints as with no soft mask, exit 0): a kind gs stops on in a luminosity soft mask group (one
/// row each: `Run::stop_repair`, `Run::stop_repair_everywhere`, `Run::unpaired_repair`,
/// `Run::missing` with the measured `m_gsn` shape `/Nx gs`) under the switch draws with the D4
/// note, the group ended at the fault and both fills under the state recorded without a soft
/// mask, as the twin without `/G gs`; without the switch both fills carry it. Catches the drop
/// for one stop class only, the second paint masked, the drop without the switch, the refusal
/// kept.
#[test]
fn soft_mask_dropped_under_the_switch() {
    let fills = "0 0 0 1 k 0 0 100 200 re f 100 0 100 200 re f";
    let shaped = |fault: &[u8], call: &str| {
        Page::new(
            format!("q {call}{fills} Q").as_bytes(),
            b"<< /ExtGState << /G 6 0 R >> >>",
        )
        .size(200)
        .obj(
            6,
            b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >>",
        )
        .obj(
            5,
            &form(
                &[fault, b" 0.5 g 0 0 100 100 re f"].concat(),
                None,
                b"/Group << /S /Transparency /CS /DeviceGray >>",
            ),
        )
        .bytes()
    };
    // Whether each paint of page 1 carries a soft mask, and the outcome.
    let masks = |pdf: &[u8], stop: bool| {
        let bytes = Bytes::from(pdf.to_vec());
        let doc = if stop {
            Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
        } else {
            Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
        }
        .expect("the file opens");
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        interpreter.set_gs_reading(true);
        let page = doc.page(1).expect("page 1").expect("page");
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut recorder = Recorder::default();
        let into = seen.clone();
        recorder.check = Some(Box::new(move |paint| {
            into.borrow_mut().push(paint.state.soft_mask.is_some());
        }));
        let outcome = interpreter.run(&page, &mut recorder).expect("a run");
        drop(recorder);
        let masked = seen.borrow().clone();
        (outcome, masked)
    };
    let mut wrong = Vec::new();
    for fault in [
        &b"0.5 0.5 rg"[..],
        b"[12 <Z6>] 0 d",
        b"/P << /A >> BDC EMC",
        b"/Nx gs",
    ] {
        let name = String::from_utf8_lossy(fault);
        let (with, masked) = masks(&shaped(fault, "/G gs "), true);
        let (_, twin) = masks(&shaped(fault, ""), true);
        let noted = with
            .repairs
            .iter()
            .any(|note| note.text.ends_with(MASK_DROPPED) && with.drawn.contains(&note.text));
        let refused = with.features.contains(&Feature::GsRepair);
        if !noted || refused || masked != twin || masked != [false, false] {
            wrong.push(format!("{name}: {masked:?} {:?}", with.repairs));
        }
        let (without, masked) = masks(&shaped(fault, "/G gs "), false);
        let dropped = without
            .repairs
            .iter()
            .any(|note| note.text.ends_with(MASK_DROPPED));
        if dropped || !masked.ends_with(&[true, true]) {
            wrong.push(format!("{name} without the switch: {masked:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A page 100 x 100 that paints `RED`, with `/Annots`: a print `Widget` with a blue appearance
/// (objects 5, 6) and the keys `widget` if `widget` is `Some`, then a print `Stamp` in the corner
/// (objects 8, 9). As `w_` of `docs/tasks/S1-150/method/s1150_gen.py`.
fn widget_page(widget: Option<&[u8]>) -> Vec<u8> {
    let page = Page::new(RED, b"<< >>")
        .obj(
            8,
            b"<< /Type /Annot /Subtype /Stamp /Rect [80 0 100 20] /F 4 /AP << /N 9 0 R >> >>",
        )
        .obj(9, &form(b"0 1 0 0 k 0 0 20 20 re f", None, b""));
    match widget {
        Some(keys) => page
            .page_extra(b"/Annots [5 0 R 8 0 R]")
            .obj(
                5,
                &[
                    b"<< /Type /Annot /Subtype /Widget /Rect [20 50 50 80] /F 4 /AP << /N 6 0 R >>"
                        .as_slice(),
                    keys,
                    b" >>",
                ]
                .concat(),
            )
            .obj(6, &form(b"1 1 0 0 k 0 0 30 30 re f", None, b"")),
        None => page.page_extra(b"/Annots [8 0 R]"),
    }
    .bytes()
}

/// T1 of S1-150 (D1; measure `s1150_widget`, `w_bare`: gs draws neither the widget nor anything
/// else of it, draws the `Stamp` after it and exits 0 with and without `-dPDFSTOPONERROR`). Under
/// the gs reading and its stop variant a print widget with no `/FT`, `/T` or `/Parent` draws as
/// the page without it, with one drawn note [`ifpdf_model::WIDGET_NO_FIELD`] and none refused.
/// Catches the list refused under the gs reading, the `Stamp` after the widget lost, the widget
/// drawn, and the note refusing or stopping.
#[test]
fn widget_without_field() {
    let bare = widget_page(Some(b""));
    let twin = widget_page(None);
    let mut wrong = Vec::new();
    for stop in [false, true] {
        let (got, got_ops) = run_page(&bare, stop, Options::default());
        let (_, twin_ops) = run_page(&twin, stop, Options::default());
        let notes: Vec<&str> = got
            .repairs
            .iter()
            .filter(|note| note.text == ifpdf_model::WIDGET_NO_FIELD)
            .map(|note| note.text.as_str())
            .collect();
        let drawn = got
            .drawn
            .iter()
            .any(|text| text == ifpdf_model::WIDGET_NO_FIELD);
        if operations(&got_ops) != operations(&twin_ops)
            || notes.len() != 1
            || !drawn
            || !got.refused.is_empty()
            || got.features.contains(&Feature::GsRepair)
        {
            wrong.push(format!(
                "stop {stop}: {:?} refused {:?}",
                got.repairs, got.refused
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// S1-159 T6 (D6, D8): under the gs reading an `/XObject` entry that is a direct integer makes
/// `Do` in a page content stream a drawn repair, the rest of the page drawn; a form whose external
/// file is missing is not drawn, with `pdf.external_file`. The stop variant refuses both.
#[test]
fn integer_xobject_and_missing_external_form() {
    const NOT_STREAM: &str = "Do: XObject is not a stream";
    let integer = Page::new(
        b"0 0 0 1 k 10 10 20 20 re f /X0 Do",
        b"<< /XObject << /X0 5 >> >>",
    )
    .bytes();
    let (drawn, painted) = fills(&integer, false, true);
    assert_eq!(painted.len(), 1);
    assert_eq!(stops_on(&drawn, NOT_STREAM), Some(Gs::Draws));
    assert_eq!(stops(&integer, true, NOT_STREAM), Some(Gs::Stops));

    let folder = std::env::temp_dir().join(format!(
        "integer_xobject_and_missing_external_form-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    let external = Page::new(b"/X1 Do", b"<< /XObject << /X1 9 0 R >> >>")
        .obj(
            9,
            &form(b"0 0 0 1 k 10 10 20 20 re f", None, b" /F (missing.bin)"),
        )
        .bytes();
    let run = |stop: bool| {
        let bytes = Bytes::from(external.clone());
        let mut doc = if stop {
            Document::open_gs_reading_stop(bytes, &Limits::default(), Repair::off())
        } else {
            Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
        }
        .expect("the file opens");
        doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        interpreter.set_gs_reading(true);
        let page = doc.page(1).expect("page 1").expect("page");
        let mut recorder = Recorder::default();
        let outcome = interpreter.run(&page, &mut recorder).expect("a run");
        (outcome, recorder.paints)
    };
    let (outcome, paints) = run(false);
    assert_eq!(paints, 0);
    assert!(
        has(&outcome, "pdf.external_file", "missing.bin"),
        "{outcome:?}"
    );
    assert!(!outcome.features.contains(&Feature::GsRepair));
    assert_eq!(stops_on(&run(true).0, "missing.bin"), Some(Gs::Stops));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// S1-159 T5, its half without the gs reading (D8; coordinator ruling 4 (1)): a `/Contents` part
/// whose external file is missing is skipped by the interpreter with `pdf.external_file` and the
/// other part is drawn; under the gs reading the page model skips it, with the same outcome.
#[test]
fn missing_external_contents_part_skipped_in_every_reading() {
    let folder = std::env::temp_dir().join(format!(
        "missing_external_contents_part_skipped_in_every_reading-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    let bytes = Page::parts(&[b"", b"0 0 0 1 k 10 10 20 20 re f"], b"<< >>")
        .obj(
            40,
            &stream(b"/F (missing.bin)", b"0 0 0 1 k 50 50 20 20 re f"),
        )
        .bytes();
    for gs in [false, true] {
        let bytes = Bytes::from(bytes.clone());
        let mut doc = if gs {
            Document::open_gs_reading(bytes, &Limits::default(), Repair::off())
        } else {
            Document::open_with(bytes, &Limits::default(), Repair::off())
        }
        .expect("the file opens");
        doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        interpreter.set_gs_reading(gs);
        let page = doc.page(1).expect("page 1").expect("page");
        let mut recorder = Recorder::default();
        let outcome = interpreter.run(&page, &mut recorder).expect("a run");
        assert_eq!(recorder.paints, 1, "gs reading {gs}");
        let notes: Vec<_> = outcome
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.external_file")
            .collect();
        assert!(
            notes.len() == 1 && notes[0].text.contains("missing.bin"),
            "gs reading {gs}: {outcome:?}"
        );
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Coordinator ruling 6 (b) and 7 of S1-159: the bytes read from an external file count against
/// the content run's decode budget beside its decoded bytes. Of two external `/Contents` parts
/// whose sum exceeds `Limits::decoded`, the second gives no data, with `pdf.external_file`; the
/// page drawn twice, and after another page that reads the same files, gives the same result.
#[test]
fn external_parts_share_the_run_budget() {
    // Each file is 1200 bytes, read raw: read and decoded it takes 2400 of the 3000, and the
    // 600 left are below the second file.
    const BUDGET: usize = 3000;
    const PART: usize = 1200;
    let folder = std::env::temp_dir().join(format!(
        "external_parts_share_the_run_budget-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    for (name, square) in [
        ("a.bin", &b"0 0 0 1 k 10 10 20 20 re f"[..]),
        ("b.bin", b"0 0 0 1 k 50 50 20 20 re f"),
    ] {
        let mut data = square.to_vec();
        data.resize(PART, b' ');
        std::fs::write(folder.join(name), data).unwrap();
    }
    // Page 1 reads b.bin, then a.bin; page 2 reads a.bin, then b.bin.
    let bytes = Page::parts(&[b"", b""], b"<< >>")
        .obj(40, &stream(b"/F (a.bin)", b"junk"))
        .obj(41, &stream(b"/F (b.bin)", b"junk"))
        .obj(2, b"<</Type /Pages /Kids [5 0 R 3 0 R] /Count 2>>")
        .obj(
            5,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
              /Contents [41 0 R 40 0 R]>>",
        )
        .bytes();
    let mut doc = Document::open_with(Bytes::from(bytes), &Limits::default(), Repair::off())
        .expect("the file opens");
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
    let options = Options {
        limits: ifpdf_content::Limits {
            decoded: BUDGET,
            ..ifpdf_content::Limits::default()
        },
        ..Options::default()
    };
    let interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    let draw = |number: usize| {
        let page = doc.page(number).expect("the page").expect("a page");
        let mut recorder = Recorder::default();
        let outcome = interpreter.run(&page, &mut recorder).expect("a run");
        let notes: Vec<String> = outcome
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.external_file")
            .map(|w| w.text.clone())
            .collect();
        (recorder.paints, notes)
    };
    let first = draw(2);
    assert!(
        first.0 == 1 && first.1.len() == 1 && first.1[0].contains("b.bin"),
        "{first:?}"
    );
    let other = draw(1);
    assert!(
        other.0 == 1 && other.1.len() == 1 && other.1[0].contains("a.bin"),
        "{other:?}"
    );
    assert_eq!(draw(2), first);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn external_stream_read_once_per_run() {
    // Third diff review of S1-159, item 1. Each file is 1200 bytes, read raw: the first read takes
    // 2400 of the 3000 (ruling 7), a repeat is answered from the run's cache and takes nothing,
    // and the remainder is below a second file.
    const BUDGET: usize = 3000;
    const PART: usize = 1200;
    let folder = std::env::temp_dir().join(format!(
        "external_stream_read_once_per_run-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    for (name, square) in [
        ("a.bin", &b"0 0 0 1 k 10 10 20 20 re f"[..]),
        ("b.bin", b"0 0 0 1 k 50 50 20 20 re f"),
    ] {
        let mut data = square.to_vec();
        data.resize(PART, b' ');
        std::fs::write(folder.join(name), data).unwrap();
    }
    let form = |file: &[u8]| {
        stream(
            &[
                b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /F (".as_slice(),
                file,
                b")",
            ]
            .concat(),
            b"junk",
        )
    };
    // Page 1 draws the form of a.bin twice, then the form of b.bin; page 2 lists the part of
    // a.bin twice in `/Contents`.
    let bytes = Page::new(
        b"q /Fa Do Q q 1 0 0 1 40 40 cm /Fa Do Q /Fb Do",
        b"<< /XObject << /Fa 40 0 R /Fb 41 0 R >> >>",
    )
    .obj(40, &form(b"a.bin"))
    .obj(41, &form(b"b.bin"))
    .obj(42, &stream(b"/F (a.bin)", b"junk"))
    .obj(2, b"<</Type /Pages /Kids [3 0 R 5 0 R] /Count 2>>")
    .obj(
        5,
        b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> \
          /Contents [42 0 R 42 0 R]>>",
    )
    .bytes();
    let mut doc = Document::open_with(Bytes::from(bytes), &Limits::default(), Repair::off())
        .expect("the file opens");
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
    let options = Options {
        limits: ifpdf_content::Limits {
            decoded: BUDGET,
            ..ifpdf_content::Limits::default()
        },
        ..Options::default()
    };
    let interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    let draw = |number: usize| {
        let page = doc.page(number).expect("the page").expect("a page");
        let mut recorder = Recorder::default();
        let outcome = interpreter.run(&page, &mut recorder).expect("a run");
        let notes: Vec<String> = outcome
            .warnings
            .iter()
            .filter(|w| w.code == "pdf.external_file")
            .map(|w| w.text.clone())
            .collect();
        (recorder.paints, notes)
    };
    let forms = draw(1);
    assert!(
        forms.0 == 2 && forms.1.len() == 1 && forms.1[0].contains("b.bin"),
        "{forms:?}"
    );
    assert_eq!(draw(2), (2, Vec::new()));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Coordinator ruling 8 of S1-159 (third diff review, item 2): an external stream whose bytes
/// read plus decoded overflow what the run has left gives no data, with `pdf.external_file`, and
/// the page is drawn, as one over the remainder; one within it is drawn. The reviewer's raw 100,
/// 150 and 260 MiB under the default 256 MiB fall in three bands: read and decoded within the
/// remainder, read within it and decoded past it, read past it. At 40/3 bytes per MiB, so that
/// 150 MiB is the 2000 bytes of the ruling, under a budget of 3000 they fall in the same bands
/// and give drawn, skipped, skipped. The same for a `/Contents` part and a form.
#[test]
fn external_stream_over_the_run_budget_skipped() {
    const BUDGET: usize = 3000;
    const SQUARE: &[u8] = b"0 0 0 1 k 10 10 20 20 re f";
    const OWN: &[u8] = b"/Fc Do 0 0 0 1 k 50 50 20 20 re f";
    let folder = std::env::temp_dir().join(format!(
        "external_stream_over_the_run_budget_skipped-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    // Page 1: the external part first, then an internal one; page 2: the external form, then a
    // square of its own.
    let bytes = Page::parts(&[b"", b"0 0 0 1 k 50 50 20 20 re f"], b"<< >>")
        .obj(40, &stream(b"/F (c.bin)", b"junk"))
        .obj(
            42,
            &stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /F (c.bin)",
                b"junk",
            ),
        )
        .obj(43, &stream(b"", OWN))
        .obj(2, b"<</Type /Pages /Kids [3 0 R 5 0 R] /Count 2>>")
        .obj(
            5,
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] \
              /Resources << /XObject << /Fc 42 0 R >> >> /Contents 43 0 R>>",
        )
        .bytes();
    let mut doc = Document::open_with(Bytes::from(bytes), &Limits::default(), Repair::off())
        .expect("the file opens");
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
    let options = Options {
        limits: ifpdf_content::Limits {
            decoded: BUDGET,
            ..ifpdf_content::Limits::default()
        },
        ..Options::default()
    };
    let interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    let mut drawn = Vec::new();
    for size in [1333, 2000, 3467] {
        let mut data = SQUARE.to_vec();
        data.resize(size, b' ');
        std::fs::write(folder.join("c.bin"), data).unwrap();
        // What the run has left when it reaches the external stream: all of it on page 1, the
        // budget less the page's own content on page 2. Read raw, the file takes its size twice.
        for (number, left) in [(1, BUDGET), (2, BUDGET - OWN.len())] {
            let page = doc.page(number).expect("the page").expect("a page");
            let mut recorder = Recorder::default();
            let outcome = interpreter.run(&page, &mut recorder).expect("a run");
            let notes: Vec<_> = outcome
                .warnings
                .iter()
                .filter(|w| w.code == "pdf.external_file")
                .collect();
            let within = 2 * size <= left;
            assert_eq!(recorder.paints, 1 + u64::from(within), "{size} {number}");
            assert!(
                notes.len() == usize::from(!within)
                    && notes.iter().all(|w| w.text.contains("c.bin")),
                "{size} {number}: {outcome:?}"
            );
            drawn.push(within);
        }
    }
    assert_eq!(drawn, [true, true, false, false, false, false]);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Fourth diff review of S1-159, item 1: an external form is checked after a failed decode
/// against what the run has left at the decode, after its `/Group /CS` profile was charged under
/// the gs reading. A raw file within the budget but over what the profile left of it is skipped
/// with `pdf.external_file` (ruling 8), and the page is drawn.
#[test]
fn external_form_over_what_its_group_left_skipped() {
    const BUDGET: usize = 3000;
    const PROFILE: usize = 1000;
    const SIZE: usize = 2500;
    const { assert!(BUDGET - PROFILE < SIZE && SIZE <= BUDGET) };
    let folder = std::env::temp_dir().join(format!(
        "external_form_over_what_its_group_left_skipped-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    let mut data = b"0 0 0 1 k 10 10 20 20 re f".to_vec();
    data.resize(SIZE, b' ');
    std::fs::write(folder.join("c.bin"), data).unwrap();
    let bytes = Page::new(
        b"/Fc Do 0 0 0 1 k 50 50 20 20 re f",
        b"<< /XObject << /Fc 42 0 R >> >>",
    )
    .obj(
        42,
        &stream(
            b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
              /Group << /S /Transparency /CS [/ICCBased 44 0 R] >> /F (c.bin)",
            b"junk",
        ),
    )
    .obj(44, &stream(b"/N 4", &[0; PROFILE]))
    .bytes();
    let mut doc = Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
        .expect("the file opens");
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
    let options = Options {
        limits: ifpdf_content::Limits {
            decoded: BUDGET,
            ..ifpdf_content::Limits::default()
        },
        ..Options::default()
    };
    let mut interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("page");
    let mut recorder = Recorder::default();
    let outcome = interpreter.run(&page, &mut recorder).expect("a run");
    let notes: Vec<_> = outcome
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.external_file")
        .collect();
    assert!(
        recorder.paints == 1 && notes.len() == 1 && notes[0].text.contains("c.bin"),
        "{outcome:?}"
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Removes a test's temporary folder when the test ends, also when an assertion fails first
/// (a rollback run of the S1-159 tests fails them on purpose).
struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// T3 of brief S1-171 P1 (D1, D2 (d), D4 (b); measure `s1171_twins`: `gs_stop` 0 for both): the
/// drawn `pdf.gs_repair` notes of an own appearance, `ft_da_bad_c` (the `FreeText` arm of the
/// builder) and `lk_dash_num` (its `Link` arm), both through the drawing branch of the run, with
/// the viewer appearances on, draw in the document opened with the gs reading and with its stop
/// variant. Catches such a note left unmarked or refusing, which stops the page under the switch.
#[test]
fn own_appearance_notes_never_stop() {
    for (case, body, text) in [
        (
            "ft_da_bad_c",
            "/Subtype /FreeText /DA (Some Text) /Border [0 0 0] /C [1 0 0 0]",
            ifpdf_model::ANNOT_OWN_FREETEXT_DA,
        ),
        (
            "lk_dash_num",
            "/Subtype /Link /Border [0 0 2 5]",
            ifpdf_model::ANNOT_LINK_DASH_SCALAR,
        ),
    ] {
        let pdf = Page::new(b"0.2 0 0 0 k 0 0 200 200 re f", b"<< >>")
            .size(200)
            .page_extra(b" /Annots [5 0 R]")
            .obj(
                5,
                format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>").as_bytes(),
            )
            .bytes();
        for stop in [false, true] {
            let doc = if stop {
                Document::open_gs_reading_stop(
                    Bytes::from(pdf.clone()),
                    &Limits::default(),
                    Repair::off(),
                )
            } else {
                Document::open_gs_reading(
                    Bytes::from(pdf.clone()),
                    &Limits::default(),
                    Repair::off(),
                )
            }
            .expect("the file opens");
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("interpreter")
                .value;
            interpreter.set_gs_reading(true);
            interpreter.set_viewer_appearances(true);
            let page = doc.page(1).expect("page 1").expect("page");
            let outcome = interpreter
                .run(&page, &mut Recorder::default())
                .expect("a run");
            assert_eq!(
                stops_on(&outcome, text),
                Some(Gs::Draws),
                "{case}, stop {stop}"
            );
        }
    }
}

/// T3 of brief S1-179 P1 (D1 (d), (e); measure `s1179_p1`, `k_b_num`, `k_b_short`): a `Link`
/// with an appearance stream and `/Border 4` refuses with the [`GS_STOP`] tail under
/// `Document::open_gs_reading_stop` and is drawn without it, with its note and no paint of its
/// appearance; with `/Border [0 0]` it never stops and its appearance is painted; with
/// `/Border 4` hidden by its `/OC` it is neither drawn nor noted (diff review P1, DR2). Catches the
/// `/Border` marks lost between the model and the run, and the hidden stop noted.
#[test]
fn link_appearance_border_marks_reach_the_run() {
    for (case, border, text, painted) in [
        ("k_b_num", "4", ifpdf_model::ANNOT_LINK_AP_BORDER_BAD, false),
        (
            "k_b_short",
            "[0 0]",
            ifpdf_model::ANNOT_LINK_AP_BORDER_SHORT,
            true,
        ),
    ] {
        let pdf = Page::new(b"0.2 0 0 0 k 0 0 200 200 re f", b"<< >>")
            .size(200)
            .page_extra(b" /Annots [5 0 R]")
            .obj(
                5,
                format!(
                    "<< /Type /Annot /Subtype /Link /Rect [40 40 160 160] /AP << /N 6 0 R >> \
                     /Border {border} /F 4 >>"
                )
                .as_bytes(),
            )
            .obj(
                6,
                &stream(
                    b"/Type /XObject /Subtype /Form /BBox [0 0 120 120] /Resources << >>",
                    b"0 1 0 rg 20 20 80 80 re f",
                ),
            )
            .bytes();
        for stop in [false, true] {
            let doc = if stop {
                Document::open_gs_reading_stop(
                    Bytes::from(pdf.clone()),
                    &Limits::default(),
                    Repair::off(),
                )
            } else {
                Document::open_gs_reading(
                    Bytes::from(pdf.clone()),
                    &Limits::default(),
                    Repair::off(),
                )
            }
            .expect("the file opens");
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("interpreter")
                .value;
            interpreter.set_gs_reading(true);
            let page = doc.page(1).expect("page 1").expect("page");
            let mut recorder = Recorder::default();
            let outcome = interpreter.run(&page, &mut recorder).expect("a run");
            let want = if stop && !painted {
                Gs::Stops
            } else {
                Gs::Draws
            };
            assert_eq!(stops_on(&outcome, text), Some(want), "{case}, stop {stop}");
            if want == Gs::Draws {
                // The page background, and the appearance's square where it is drawn.
                let paints = if painted { 2 } else { 1 };
                assert_eq!(recorder.paints, paints, "{case}, stop {stop}");
            }
        }
    }
    // Diff review P1, DR2 (D1, review decision A3): `k_b_num` hidden by its `/OC` is not drawn
    // and not noted, as a hidden `OwnView::Stop`: no `/OC` note, no stop, under the switch too.
    let hidden = Page::new(b"0.2 0 0 0 k 0 0 200 200 re f", b"<< >>")
        .size(200)
        .page_extra(b" /Annots [5 0 R]")
        .catalog_extra(b" /OCProperties << /OCGs [7 0 R] /D << /OFF [7 0 R] >> >>")
        .obj(
            5,
            b"<< /Type /Annot /Subtype /Link /Rect [40 40 160 160] /AP << /N 6 0 R >> \
              /Border 4 /F 4 /OC 7 0 R >>",
        )
        .obj(
            6,
            &stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 120 120] /Resources << >>",
                b"0 1 0 rg 20 20 80 80 re f",
            ),
        )
        .obj(7, b"<< /Type /OCG /Name (Hidden) >>")
        .bytes();
    for stop in [false, true] {
        let doc = if stop {
            Document::open_gs_reading_stop(
                Bytes::from(hidden.clone()),
                &Limits::default(),
                Repair::off(),
            )
        } else {
            Document::open_gs_reading(
                Bytes::from(hidden.clone()),
                &Limits::default(),
                Repair::off(),
            )
        }
        .expect("the file opens");
        let mut interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        interpreter.set_gs_reading(true);
        let page = doc.page(1).expect("page 1").expect("page");
        let mut recorder = Recorder::default();
        let outcome = interpreter.run(&page, &mut recorder).expect("a run");
        assert!(
            outcome.repairs.is_empty(),
            "hidden, stop {stop}: {:?}",
            outcome.repairs
        );
        assert!(
            outcome
                .features
                .is_disjoint(&[Feature::GsRepair, Feature::AnnotationSynth].into()),
            "hidden, stop {stop}: {:?}",
            outcome.features
        );
        assert!(
            !outcome
                .warnings
                .iter()
                .any(|note| note.code == "pdf.by_standard"),
            "hidden, stop {stop}: {:?}",
            outcome.warnings
        );
        // The page background only.
        assert_eq!(recorder.paints, 1, "hidden, stop {stop}");
    }
}

/// T3 of brief S1-179 P2 (D4; measures `s1179_p2`, `cut_k_*`, `s1179_p2b`, `cut_k_cnull`): on a
/// page whose content gs ends at a fault in a text object (`0.5 0.5 rg`, measure `s1150_annots`),
/// a print `Link` with an appearance stream and `/Border 4` (D1 (e)), `/Border null` (D1 (c)) or
/// `/C null` cuts with no refusal under `Document::open_gs_reading_stop`: gs runs no appearance
/// stream for it; with `/Border [0 0 4]` (D1 (a)) the page refuses with the [`GS_STOP`] tail.
/// Catches the cut rule left unchanged, the (c) mark or the `/C` null one missing, the rule
/// widened to (a), and the (e) note's own stop kept after the cut.
#[test]
fn link_appearance_after_a_cut_stops_where_gs_does() {
    const RG: &str = "too few operands for rg";
    let content = [RED, SHOW, b"0.5 0.5 rg (B) Tj ET", BLUE].concat();
    let mut wrong = Vec::new();
    for (case, keys, expected) in [
        ("cut_k_num", "/Border 4", Gs::Cuts),
        ("cut_k_null", "/Border null", Gs::Cuts),
        ("cut_k_cnull", "/C null", Gs::Cuts),
        ("cut_k_b4", "/Border [0 0 4]", Gs::Stops),
    ] {
        let pdf = Page::new(&content, b"<< /Font << /H 7 0 R >> >>")
            .obj(7, HELV)
            .page_extra(b"/Annots [8 0 R]")
            .obj(
                8,
                format!(
                    "<< /Type /Annot /Subtype /Link /Rect [80 0 100 20] /F 4 /AP << /N 9 0 R >> {keys} >>"
                )
                .as_bytes(),
            )
            .obj(9, &form(b"0 1 0 0 k 0 0 20 20 re f", None, b""))
            .bytes();
        let got = outcome(&pdf, true);
        if stops_on(&got, RG) != Some(expected) {
            wrong.push(format!(
                "{case}: {:?} refused {:?}",
                got.repairs, got.refused
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T5 of brief S1-171 P2 (E1, E3, E8, E11; measure `s1171_p2_twins`, `gs_stop`): a drawing that
/// ends in a stop (`sq_ic_c2`; `pp_page`, the open `Popup` whose source dictionary is the page,
/// A65) refuses under `Document::open_gs_reading_stop` and is drawn without it; a wrong line
/// ending `/IC` (`li_ic_c2`, A64) and the `Stamp` `/Draft` note (A66) never stop. Catches the stop
/// after a drawing dropped, or the silent ending or the `Stamp` note marked strict.
#[test]
fn own_appearance_stops_after_the_drawing() {
    // `Some(true)`: stops under the switch; `Some(false)`: a drawn `pdf.gs_repair` note that never
    // stops; `None`: a note of another code.
    for (case, body, text, refuses) in [
        (
            "sq_ic_c2",
            "/Subtype /Square /IC [1 1 0 0] /C [1 0] /BS << /W 4 >>",
            ifpdf_model::ANNOT_OWN_WRONG_COLOR[0],
            Some(true),
        ),
        (
            "pp_page",
            "/Subtype /Popup /Open true /P 3 0 R /Contents (Own) /T (Me) /C [1 0 0]",
            ifpdf_model::ANNOT_OWN_POPUP_PAGE,
            Some(true),
        ),
        (
            "st_draft",
            "/Subtype /Stamp /Name /Draft",
            ifpdf_model::ANNOT_OWN_STAMP,
            Some(false),
        ),
        (
            "li_ic_c2",
            "/Subtype /Line /L [50 100 150 100] /LE [/Circle /Square] /C [0 1 1 0] /IC [1 0] /BS << /W 2 >>",
            ifpdf_model::ANNOT_OWN_LINE_IC,
            None,
        ),
    ] {
        let pdf = Page::new(b"0.2 0 0 0 k 0 0 200 200 re f", b"<< >>")
            .size(200)
            .page_extra(b" /Annots [5 0 R]")
            .obj(
                5,
                format!("<< /Type /Annot {body} /Rect [40 40 160 160] /F 4 >>").as_bytes(),
            )
            .bytes();
        for stop in [false, true] {
            let doc = if stop {
                Document::open_gs_reading_stop(
                    Bytes::from(pdf.clone()),
                    &Limits::default(),
                    Repair::off(),
                )
            } else {
                Document::open_gs_reading(
                    Bytes::from(pdf.clone()),
                    &Limits::default(),
                    Repair::off(),
                )
            }
            .expect("the file opens");
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("interpreter")
                .value;
            interpreter.set_gs_reading(true);
            interpreter.set_viewer_appearances(true);
            let page = doc.page(1).expect("page 1").expect("page");
            let outcome = interpreter
                .run(&page, &mut Recorder::default())
                .expect("a run");
            assert!(
                !outcome.features.contains(&Feature::AnnotationSynth),
                "{case}, stop {stop}: drawn"
            );
            if let Some(refuses) = refuses {
                let expected = if stop && refuses {
                    Gs::Stops
                } else {
                    Gs::Draws
                };
                assert_eq!(
                    stops_on(&outcome, text),
                    Some(expected),
                    "{case}, stop {stop}"
                );
            } else {
                assert!(
                    !outcome.features.contains(&Feature::GsRepair)
                        && outcome.warnings.iter().any(|note| note.text == text),
                    "{case}, stop {stop}: {:?} {:?}",
                    outcome.repairs,
                    outcome.warnings
                );
            }
        }
    }
}

/// Whether `outcome` has a `pdf.content` warning containing `text`.
fn content_note(outcome: &Outcome, text: &str) -> bool {
    outcome
        .warnings
        .iter()
        .any(|note| note.code == "pdf.content" && note.text.contains(text))
}

/// P3h H2 of S1-252 (measure `p3h_review` `nchproc_cal`): an NChannel DeviceN whose `/Process
/// /ColorSpace` is a CalRGB with a `/Gamma` of two numbers (Table 63) skips `cs` with the fault's
/// note naming Table 71: the colour before stays, a stop under the switch. No table row has the
/// broken CalRGB as the process space itself (the row reaches only the `/All` over it). Catches the
/// check reached only through an inner `/All`, or the entry ignored as one that only informs.
#[test]
fn process_space_with_a_broken_calrgb_skips_cs() {
    const FAULT: &str = "CalRGB: /Gamma is not made of three numbers";
    let space = [
        b"[/DeviceN [/SpotA] /DeviceCMYK ".as_slice(),
        F1,
        b" << /Subtype /NChannel /Process << /ColorSpace [/CalRGB << /WhitePoint \
          [0.9505 1 1.089] /Gamma [1.8 1.8] >>] /Components [/Red /Green /Blue] >> >>]",
    ]
    .concat();
    let pdf = spaced(CS_FILL, &space, b"", &[]);
    let got = (class(&pdf, false, FAULT), class(&pdf, true, FAULT));
    let note = outcome(&pdf, false)
        .repairs
        .iter()
        .any(|note| note.text.contains(FAULT) && note.text.contains("Table 71"));
    let colours = fills(&pdf, false, true).1;
    assert_eq!(
        (got, note, colours),
        (("drawn", "stop"), true, vec![vec![0.0, 1.0, 1.0, 0.0]])
    );
}

/// The diff review of P3h, ruling 2: the R2 note of an NChannel `/Process /ColorSpace` that is an
/// ICCBased Lab profile (H6) follows the converter's reading of `/Range`: none for a stream
/// without `/Range` (read with the profile's Lab range; the allowed twin `col.nchproc.icclab`) or
/// with the Lab range, the note for a narrower one. Catches an absent `/Range` taken as Table 65's
/// default 0…1.
#[test]
fn process_icc_lab_range_note_follows_the_converter() {
    // An ICC profile header (ICC.1:2010 §7.2): class at bytes 12–15, data colour space at 16–19,
    // PCS at 20–23, the signature `acsp` at 36–39.
    let mut header = vec![0u8; 128];
    header[0..4].copy_from_slice(&128u32.to_be_bytes());
    header[12..16].copy_from_slice(b"abst");
    header[16..20].copy_from_slice(b"Lab ");
    header[20..24].copy_from_slice(b"Lab ");
    header[36..40].copy_from_slice(b"acsp");
    let space = [
        b"[/DeviceN [/SpotA] /DeviceCMYK ".as_slice(),
        F1,
        b" << /Subtype /NChannel /Process << /ColorSpace [/ICCBased 6 0 R] /Components [/L /a \
          /b] >> >>]",
    ]
    .concat();
    let got: Vec<bool> = [
        "",
        "/Range [0 100 -128 127 -128 127]",
        "/Range [0 100 -64 64 -64 64]",
    ]
    .iter()
    .map(|range| {
        let icc = stream(format!("/N 3 {range}").as_bytes(), &header);
        let pdf = spaced(CS_FILL, &space, b"", &[(6, icc)]);
        content_note(&outcome(&pdf, false), ifpdf_content::ICC_LAB_RANGE_NOTE)
    })
    .collect();
    assert_eq!(
        got,
        [false, false, true],
        "no /Range, the Lab range, a narrower one"
    );
}

/// P3h H5 of S1-252 (measure `p3h_review` `icc_image`, `icc_idx`; `research/23` §4.5): an
/// ICCBased stream without an ICC header and with `/Alternate /Pattern` is read as that Pattern
/// space by the shared parse: an image in it is not drawn (Table 87; read by `/N` it would be a
/// DeviceGray image), and as an Indexed base `cs` is skipped (the colour before stays, a stop
/// under the switch). No table row has these sites. Catches a reading made only at `cs`.
#[test]
fn icc_without_header_and_pattern_alternate_is_the_pattern_space() {
    const NOTE: &str = "ICCBased stream without an ICC profile header";
    let icc = stream(b"/N 1 /Alternate /Pattern", b"not an ICC profile");
    let image = Page::new(
        b"q 50 0 0 50 10 10 cm /Im Do Q",
        b"<< /XObject << /Im 5 0 R >> >>",
    )
    .obj(5, &member_image("[/ICCBased 6 0 R]"))
    .obj(6, &icc)
    .bytes();
    let (out, record) = spaces(&image, false, true);
    let image_space = !record.iter().any(|seen| seen.starts_with("image"));
    let image_note = content_note(&out, NOTE);
    let indexed = spaced(
        CS_FILL,
        b"[/Indexed [/ICCBased 6 0 R] 0 <00>]",
        b"",
        &[(6, icc.clone())],
    );
    const BASE: &str = "Indexed base is Pattern or Indexed";
    let got = (class(&indexed, false, BASE), class(&indexed, true, BASE));
    let colours = fills(&indexed, false, true).1;
    assert_eq!(
        (image_space, image_note, got, colours),
        (
            true,
            true,
            ("drawn", "stop"),
            vec![vec![0.0, 1.0, 1.0, 0.0]]
        ),
        "{record:?}"
    );
}

/// P3h H7 of S1-252 (ISO 32000-2 §8.6.8: "Unless painting an image mask, all image painting
/// operators shall be ignored" in a `d1` glyph and in an uncoloured tiling pattern): an image in
/// a cell of a PaintType 2 pattern, and in a form invoked from a `d1` glyph, is not drawn, with a
/// `pdf.content` note naming §8.6.8; an image mask there is drawn. No table row has these: the
/// row `img.where.glyph_d1_image` draws its image in the glyph itself. Catches the mode not
/// carried into the invoked form, the cell taken apart from the glyph, a mask dropped too.
#[test]
fn image_in_a_d1_glyph_or_an_uncoloured_cell_is_ignored() {
    const NOTE: &str = "(ISO 32000-2 §8.6.8";
    let images = |pdf: &[u8]| {
        let (out, record) = spaces(pdf, false, true);
        let count = record
            .iter()
            .filter(|seen| seen.starts_with("image"))
            .count();
        (content_note(&out, NOTE), count)
    };
    let gray = member_image("/DeviceGray");
    let mask = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 /ImageMask true",
        &[0],
    );
    // A PaintType 2 cell drawing the image, the pattern painted with a fill.
    let cell = |image: &[u8]| {
        Page::new(
            b"/Pattern cs 0.5 /P0 scn 0 0 100 100 re f",
            b"<< /Pattern << /P0 5 0 R >> >>",
        )
        .obj(
            5,
            &stream(
                b"/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
                  /YStep 10 /Resources << /XObject << /Im 6 0 R >> >>",
                b"q 10 0 0 10 0 0 cm /Im Do Q",
            ),
        )
        .obj(6, image)
        .bytes()
    };
    // A `d1` glyph invoking the form `/F`, which draws the image.
    let glyph = |image: &[u8]| {
        Page::new(
            b"BT /T 10 Tf 10 10 Td (a) Tj ET",
            b"<< /Font << /T 6 0 R >> >>",
        )
        .obj(5, &stream(b"", b"100 0 0 0 100 100 d1 /F Do"))
        .obj(
            6,
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [0.01 0 0 0.01 0 0] \
              /CharProcs << /a 5 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
              /FirstChar 97 /LastChar 97 /Widths [100] /Resources << /XObject << /F 8 0 R >> >> >>",
        )
        .obj(
            8,
            &form(
                b"q 100 0 0 100 0 0 cm /Im Do Q",
                Some(b"<< /XObject << /Im 9 0 R >> >>"),
                b"",
            ),
        )
        .obj(9, image)
        .bytes()
    };
    let got = [
        images(&cell(&gray)),
        images(&glyph(&gray)),
        images(&cell(&mask)),
        images(&glyph(&mask)),
    ];
    let want = [(true, 0), (true, 0), (false, 1), (false, 1)];
    assert_eq!(got, want, "cell, glyph; image, then mask");
}

/// P3h H9 of S1-252 (D2, second branch; gs not measured): `sh` on a shading whose space is a
/// Separation whose alternate is Indexed (ISO 32000-2 §8.6.6.4) takes only its object, with a
/// `pdf.content` note naming the clause; the page is drawn, the fill after it too. No table row
/// has it. The diff review of P3h, ruling 1: so does an H2 shape, an inner `/All` over a CalRGB
/// with a two-number `/Gamma` (drawn before H2). Catches the page refused, the shading painted,
/// the note without the clause.
#[test]
fn sh_on_a_separation_over_indexed_takes_only_its_object() {
    let indexed = format!("[/Separation /Spot [/Indexed /DeviceCMYK 0 <00000000>] {F1_TEXT}]");
    let inner_all = format!(
        "[/Separation /Spot [/Separation /All [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma \
         [1 1] >>] {}] {}]",
        ramp(3),
        ramp(1)
    );
    let got: Vec<_> = [indexed, inner_all]
        .iter()
        .map(|space| {
            let pdf = Page::new(
                b"/Sh sh 0 0 0 1 k 10 10 50 50 re f",
                format!("<< /Shading << /Sh {} >> >>", axial(space, 1)).as_bytes(),
            )
            .bytes();
            let (out, record) = spaces(&pdf, false, true);
            (
                content_note(&out, "§8.6.6.4"),
                out.features.contains(&Feature::GsRepair),
                record
                    .iter()
                    .filter(|seen| seen.starts_with("shading"))
                    .count(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![(true, false, 0); 2],
        "Indexed, then the inner /All"
    );
}

/// The diff review of P3h, ruling 1 (gs not measured): a shading pattern whose shading's space is
/// an NChannel DeviceN with a `/Process /ColorSpace` that is a CalRGB with a two-number `/Gamma`
/// (an H2 shape, drawn before H2) takes only its object: `scn` is skipped with a `pdf.content`
/// note naming Table 71, the colour before stays (no fill with that pattern), the page is drawn,
/// under the switch too. Catches the page refused (`ShadingRefusal::Other`), the pattern set.
#[test]
fn shading_pattern_over_a_broken_cal_process_space_takes_only_its_object() {
    let space = format!(
        "[/DeviceN [/SpotA] /DeviceCMYK {} << /Subtype /NChannel /Process << /ColorSpace \
         [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [1 1] >>] /Components [/Red /Green \
         /Blue] >> >>]",
        ramp(4)
    );
    let pdf = Page::new(
        b"/Pattern cs /P scn 10 10 50 50 re f",
        format!(
            "<< /Pattern << /P << /PatternType 2 /Shading {} >> >> >>",
            axial(&space, 1)
        )
        .as_bytes(),
    )
    .bytes();
    let got: Vec<_> = [false, true]
        .into_iter()
        .map(|stop| {
            let (out, record) = spaces(&pdf, stop, true);
            (
                content_note(&out, "Table 71"),
                out.features.contains(&Feature::GsRepair),
                record
                    .iter()
                    .filter(|seen| seen.contains("fill pattern"))
                    .count(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![(true, false, 0); 2],
        "without, then with the switch"
    );
}

/// S1-263 P1-2 (measures `p1` `scn_sep_idx_prior`, `p1f` `scn_lab_range_prior`): a good shading
/// pattern, then `scn` of one whose shading space is a Separation over an Indexed alternate
/// (8.6.6.4) or a Lab space with a two-number `/Range` (8.6.5.4), then a fill: gs skips the second
/// `scn` with a warnings list and fills with the good pattern, never a stop. Read with and without
/// the switch: the page is drawn, the fill takes the DeviceGray pattern, one `pdf.content` note
/// naming the clause. Catches the colour before reset, a stop under the switch and a note kind
/// against R7, which the table (no switch, no prior colour) does not see.
#[test]
fn pattern_refused_at_scn_keeps_the_colour_before() {
    let pattern =
        |space: &str, n: usize| format!("<< /PatternType 2 /Shading {} >>", axial(space, n));
    let shapes = [
        (
            "8.6.6.4",
            pattern(
                &format!(
                    "[/Separation /S [/Indexed /DeviceRGB 1 <ff000000ff00>] {}]",
                    ramp(1)
                ),
                1,
            ),
        ),
        (
            "8.6.5.4",
            pattern(
                "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100] >>]",
                3,
            ),
        ),
    ];
    let got: Vec<_> = shapes
        .iter()
        .flat_map(|(clause, bad)| {
            let pdf = Page::new(
                b"/Pattern cs /G scn /P scn 10 10 50 50 re f",
                format!(
                    "<< /Pattern << /G {} /P {bad} >> >>",
                    pattern("/DeviceGray", 1)
                )
                .as_bytes(),
            )
            .bytes();
            [false, true].map(|stop| {
                let (out, record) = spaces(&pdf, stop, true);
                let notes = out
                    .warnings
                    .iter()
                    .chain(&out.repairs)
                    .filter(|note| note.text.contains(clause))
                    .map(|note| note.code)
                    .collect::<Vec<_>>();
                (
                    *clause,
                    stop,
                    notes,
                    out.features.contains(&Feature::GsRepair),
                    record
                        .iter()
                        .filter(|seen| seen.contains("fill pattern DeviceGray"))
                        .count(),
                )
            })
        })
        .collect();
    let want: Vec<_> = ["8.6.6.4", "8.6.5.4"]
        .into_iter()
        .flat_map(|clause| [false, true].map(|stop| (clause, stop, vec!["pdf.content"], false, 1)))
        .collect();
    assert_eq!(got, want, "each shape without, then with the switch");
}

/// Brief S1-263 P5-3 (measure `p5`, `jfrac`, `dash`, `gsint`, `d0out`, `tr9`): `j` fractional, a
/// dash array with a negative element, `gs` of an ExtGState that is not a dictionary and `d0`
/// outside a glyph procedure are skipped with a drawn note, and stop under the switch (`GS_STOP`);
/// `Tr` 9 inside a text object is drawn under the switch too, the content cut there (`GS_CUT`:
/// the show after it not painted). Catches the stop variant lost (an arm left on `repair`: no stop
/// mark) and the cut missing.
#[test]
fn p5_kinds_stop_where_gs_stops() {
    let stroke = |extra: &[u8]| {
        let content = [
            b"0 0 1 RG 8 w 2 j ".as_slice(),
            extra,
            b" 8 8 m 32 32 l 32 8 l S",
        ];
        Page::new(&content.concat(), b"<<>>").bytes()
    };
    let rows = [
        ("jfrac", stroke(b"1.5 j"), "j outside 0"),
        ("dash", stroke(b"[3 -1] 0 d"), "dash has a negative element"),
        (
            "gsint",
            Page::new(
                b"/G gs 0 0 1 rg 8 8 20 20 re f",
                b"<< /ExtGState << /G 9 0 R >> >>",
            )
            .obj(9, b"7")
            .bytes(),
            "gs: ",
        ),
        (
            "d0out",
            Page::new(b"10 0 d0 0 0 1 rg 8 8 20 20 re f", b"<<>>").bytes(),
            "d0 outside a glyph procedure",
        ),
    ];
    let mut wrong = Vec::new();
    for (name, pdf, text) in &rows {
        let got = (class(pdf, false, text), class(pdf, true, text));
        if got != ("drawn", "stop") {
            wrong.push(format!("{name}: {got:?}"));
        }
    }
    let tr9 = Page::new(
        b"BT /H 30 Tf 2 Tr 0 0 1 RG 1 0 0 rg 2 w 9 Tr 8 8 Td (I) Tj ET",
        b"<< /Font << /H 9 0 R >> >>",
    )
    .obj(9, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    .bytes();
    const TR: &str = "Tr outside 0…7: skipped (ISO 32000-2 9.3.6)";
    let (free, shows) = fills(&tr9, false, true);
    let (cut, none) = fills(&tr9, true, true);
    let cut_note = cut
        .repairs
        .iter()
        .any(|note| note.text == format!("{TR}{GS_CUT}"));
    if class_on(&free, TR) != "drawn" || shows.is_empty() || !cut_note || !none.is_empty() {
        wrong.push(format!(
            "tr9: {:?} {shows:?} / {:?} {:?} {none:?}",
            free.repairs, cut.repairs, cut.cut
        ));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
