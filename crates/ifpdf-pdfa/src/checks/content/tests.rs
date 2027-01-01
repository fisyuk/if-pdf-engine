use super::*;
use ifpdf_cos::Bytes;

use crate::tally::testing as tally;

/// A classic PDF from object bodies starting at number 1 (the catalog is 1).
fn pdf(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f\r\n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &str) -> Vec<u8> {
    format!(
        "<< {dict} /Length {} >>\nstream\n{data}\nendstream",
        data.len()
    )
    .into_bytes()
}

fn obj(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

fn run_pass(bytes: Vec<u8>, number: u8) -> Pass {
    let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap();
    let limits = Limits::default();
    let mut budget = limits.ceiling.items;
    let mut work = Work::new(usize::try_from(limits.ceiling.decoded).unwrap());
    let mut meter = Meter {
        cancel: &Cancel::new(),
        budget: &mut budget,
        work: &mut work,
    };
    pass(&doc, number, &limits, &mut meter)
}

const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 10 10]";

/// All kinds of T46 streams: `/Contents` of two parts and of one; a form by `Do` on two pages; an
/// unused form; a pattern cell; Type 3 `/CharProcs` (a shown and a not shown glyph); the `/G` of
/// the soft mask of a direct `ExtGState`; an annotation appearance; a button with two states.
fn every_kind() -> Vec<u8> {
    pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /Resources 5 0 R >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources 5 0 R \
             /Contents [6 0 R 7 0 R] /Annots [14 0 R 15 0 R] >>",
        ),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 8 0 R >>"),
        obj(
            "<< /XObject << /Fm1 9 0 R /Unused 10 0 R >> /Pattern << /P0 11 0 R >> \
             /Font << /T3 12 0 R >> \
             /ExtGState << /GS1 << /SMask << /S /Luminosity /G 13 0 R >> >> >> >>",
        ),
        stream("", "q /Fm1 Do Q"),
        stream(
            "",
            "/Pattern cs /P0 scn 0 0 10 10 re f /GS1 gs 0 0 5 5 re f BT /T3 12 Tf (a) Tj ET",
        ),
        stream("", "/Fm1 Do"),
        stream(FORM, "0 0 1 1 re f"),
        stream(FORM, "PS"),
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 \
             /Resources << >>",
            "0 0 1 1 re f",
        ),
        obj("<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 16 0 R /b 17 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a /b] >> /FirstChar 97 \
             /LastChar 98 /Widths [1000 1000] >>"),
        stream(
            &format!("{FORM} /Group << /S /Transparency /CS /DeviceGray >>"),
            "1 g 0 0 10 10 re f",
        ),
        obj("<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 18 0 R >> >>"),
        obj(
            "<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /Rect [0 0 10 10] /F 4 /AS /On \
             /AP << /N << /On 19 0 R /Off 20 0 R >> >> >>",
        ),
        stream("", "1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
        stream("", "1000 0 d0 PS"),
        stream(FORM, "0 0 1 1 re f"),
        stream(FORM, "0 0 1 1 re f"),
        stream(FORM, "/X1 Do"),
    ])
}

fn id(num: u32) -> ObjId {
    ObjId::new(num, 0)
}

/// The key of the direct value at the keys `way` of object `num`, named by the last of them.
fn direct(num: u32, way: &[&str]) -> Key {
    let name = way.last().expect("a way").as_bytes().into();
    let way = way
        .iter()
        .map(|key| Step::Key(ifpdf_model::Name::new(key.as_bytes()).into()));
    Key::Direct(id(num), name, way.collect())
}

#[test]
fn used_set_and_stream_list_with_owners() {
    let pass = run_pass(every_kind(), 2);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    let used: Vec<_> = pass.used.keys().cloned().collect();
    assert_eq!(
        used,
        vec![
            (Category::ExtGState, direct(5, &["ExtGState", "GS1"])),
            (Category::Pattern, Key::Object(id(11))),
            (Category::XObject, Key::Object(id(9))),
            (Category::Font, Key::Object(id(12))),
        ]
    );
    let owners = |pairs: &[(Owner, bool)]| pairs.iter().cloned().collect::<BTreeMap<_, _>>();
    let stream = |num: u32, own: bool, kinds: Kinds| {
        (
            Target::Object(id(num)),
            Listed {
                page: 1,
                owners: owners(&[(Owner::Stream(id(num)), own)]),
                kinds,
            },
        )
    };
    let glyph = |num: u32| {
        (
            Target::Object(id(num)),
            Listed {
                page: 1,
                owners: owners(&[(Owner::Font(Key::Object(id(12))), false)]),
                kinds: Kinds::GLYPH,
            },
        )
    };
    let expected: BTreeMap<Target, Listed> = [
        (
            Target::Contents(1),
            Listed {
                page: 1,
                owners: owners(&[(Owner::Page(1), true)]),
                kinds: Kinds::CONTENTS,
            },
        ),
        (
            Target::Contents(2),
            Listed {
                page: 2,
                owners: owners(&[(Owner::Page(2), false)]),
                kinds: Kinds::CONTENTS,
            },
        ),
        stream(9, false, Kinds::FORM),
        stream(11, true, Kinds::CELL),
        stream(13, false, Kinds::MASK),
        glyph(16),
        glyph(17),
        stream(18, false, Kinds::APPEARANCE),
        stream(19, false, Kinds::APPEARANCE),
        stream(20, false, Kinds::APPEARANCE),
    ]
    .into_iter()
    .collect();
    assert_eq!(pass.streams, expected);
    assert_eq!(pass.lexed, expected.len());
    // The lexis without rules: the stream facts.
    let lexis = |target: Target| pass.lexis.get(&target).unwrap();
    assert_eq!(lexis(Target::Object(id(17))).unknown.count, 1);
    assert_eq!(lexis(Target::Object(id(20))).refs.count, 1);
    assert_eq!(lexis(Target::Contents(1)).refs.count, 4);
    assert_eq!(lexis(Target::Contents(1)).bases.len(), 2);
    assert!(pass.lexis.values().all(|lexis| lexis.halt.is_none()));
}

/// 10⁴ pages with one form: the lexis of the form — once (check 6).
///
/// Size: 10² pages. The assertion is a count (`lexed` = pages + 1), so a form lexed per page fails
/// at any page count above 1.
#[test]
fn shared_form_is_lexed_once() {
    const PAGES: usize = 100;
    let kids: Vec<String> = (0..PAGES)
        .map(|index| format!("{} 0 R", index + 5))
        .collect();
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj(&format!(
            "<< /Type /Pages /Kids [{}] /Count {PAGES} /Resources << /XObject << /F 4 0 R >> >> >>",
            kids.join(" ")
        )),
        stream("", "/F Do"),
        stream(FORM, "0 0 1 1 re f"),
    ];
    for _ in 0..PAGES {
        objects.push(obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 3 0 R >>",
        ));
    }
    let pass = run_pass(pdf(&objects), 2);
    assert!(pass.cut.is_empty());
    assert_eq!(pass.lexed, PAGES + 1);
    let form = pass.streams.get(&Target::Object(id(4))).unwrap();
    assert_eq!(form.page, 1);
    assert_eq!(form.owners.len(), 1);
}

/// The T27 lexer of a content stream: `R`, `stream`, `endobj` are words; the `ID…EI` tail is not
/// tokens; after the end of the last record the pass ends at `BI`.
#[test]
fn content_lexer_has_no_object_stop_words() {
    let bytes = b"1 0 R 3000000000 stream 3000000001 endobj <0> BI /W 1 ID <1> EI <2> BI <3>";
    let tail = bytes.windows(2).position(|pair| pair == b"ID").unwrap();
    let end = tail + b"ID <1> EI".len();
    let skips = [Range { start: tail, end }];
    let scan = lex::content(bytes, &skips, None, usize::MAX, &Cancel::new());
    assert_eq!(scan.int_bad.len(), 2);
    assert_eq!(scan.hex_odd.len(), 3);
    let cut = lex::content(bytes, &skips, Some(end), usize::MAX, &Cancel::new());
    assert_eq!(cut.hex_odd.len(), 2);
    assert!(scan.top.is_empty());
}

/// The T27 lexer of a content stream: the stack of open arrays and dictionaries is bounded — a
/// stream of only `[` ends the pass at the limit, `deep` is the offset of the excess one.
///
#[test]
fn content_lexer_depth_is_bounded() {
    let bytes = vec![b'['; 1 << 20];
    let scan = lex::content(&bytes, &[], None, 65, &Cancel::new());
    assert_eq!(scan.deep, Some(65));
    assert_eq!(scan.bytes, 65);
    let shallow = lex::content(b"[[[0]]] [<<>>]", &[], None, 3, &Cancel::new());
    assert_eq!(shallow.deep, None);
    assert_eq!(content_depth(&Limits::default(), 64), 65);
}

/// 'Unchecked' of the pass without repeats: 10⁴ refusals of one rule with one reason — one entry
/// with the first reason and the number, another reason — an entry of its own.
///
#[test]
fn skipped_keeps_one_record_per_rule_and_cause() {
    let mut skipped = Skipped::default();
    for index in 0..10_000 {
        skipped.add("6.2.2-1", || format!("поток {index}"), Cause::Engine);
    }
    skipped.add("6.2.2-1", || "файл".to_owned(), Cause::File);
    assert_eq!(skipped.0.len(), 2);
    assert_eq!(
        skipped.0.get(&("6.2.2-1", Cause::Engine)),
        Some(&("поток 0".to_owned(), 10_000))
    );
}

fn one_page(contents: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
             /Resources << /XObject << /F 5 0 R >> >> >>",
        ),
        stream("", contents),
    ];
    objects.extend_from_slice(extra);
    pdf(&objects)
}

/// 10⁵ + 1 nested `q` (check 6): the census refuses (`Limit` — `Engine`), the lexis of `/Contents`
/// goes on and counts the depth without a stack.
#[test]
fn nested_saves_bomb() {
    let pass = run_pass(one_page(&"q ".repeat(100_001), &[]), 2);
    assert!(
        matches!(pass.cut.as_slice(), [(1, _, Cause::Engine)]),
        "{:?}",
        pass.cut
    );
    let lexis = pass.lexis.get(&Target::Contents(1)).unwrap();
    assert_eq!(lexis.deep.count, 100_001 - SAVES);
    assert_eq!(lexis.records, 100_001);
    assert!(lexis.halt.is_none());
}

/// A form that calls itself (check 6): no panic, the form is in the list and its lexis — once.
#[test]
fn self_calling_form() {
    let form = stream(
        &format!("{FORM} /Resources << /XObject << /F 5 0 R >> >>"),
        "/F Do",
    );
    let pass = run_pass(one_page("/F Do", &[form]), 2);
    assert_eq!(pass.lexed, 2);
    assert!(pass.streams.contains_key(&Target::Object(id(5))));
}

/// The step budget ran out (check 6): the lexis of the stream — `Budget`, no more records than the
/// steps charged.
#[test]
fn step_budget_runs_out() {
    let doc = Document::open(
        Bytes::from(one_page(&"0 0 m ".repeat(1_000), &[])),
        &ifpdf_model::Limits::default(),
    )
    .unwrap();
    let limits = Limits::default();
    let mut budget = 2_000;
    let mut work = Work::new(1 << 20);
    let mut meter = Meter {
        cancel: &Cancel::new(),
        budget: &mut budget,
        work: &mut work,
    };
    let pass = pass(&doc, 2, &limits, &mut meter);
    let lexis = pass.lexis.get(&Target::Contents(1)).unwrap();
    assert!(matches!(lexis.halt, Some(Halt::Budget)), "{:?}", lexis.halt);
    assert!(lexis.records < 1_000);
    assert_eq!(budget, 0);
}

/// The repeated decompression of `each_operator` is charged to the call budget: the census and
/// the decompression of the pass fit (100,000 bytes each under Flate), nothing is left for a
/// third copy — no records, the lexis of the stream — `Unpack` (`Engine`).
///
#[test]
fn second_unpack_is_charged_before_each_operator() {
    let data = ifpdf_cos::testing::zlib("0 g ".repeat(25_000).as_bytes());
    let mut contents = format!(
        "<< /Filter /FlateDecode /Length {} >>\nstream\n",
        data.len()
    )
    .into_bytes();
    contents.extend_from_slice(&data);
    contents.extend_from_slice(b"\nendstream");
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R >>"),
        contents,
    ];
    let doc = Document::open(Bytes::from(pdf(&objects)), &ifpdf_model::Limits::default()).unwrap();
    let limits = Limits::default();
    let mut budget = u64::MAX;
    let mut work = Work::new(250_000);
    let mut meter = Meter {
        cancel: &Cancel::new(),
        budget: &mut budget,
        work: &mut work,
    };
    let pass = pass(&doc, 2, &limits, &mut meter);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    let lexis = pass.lexis.get(&Target::Contents(1)).unwrap();
    assert!(
        matches!(&lexis.halt, Some(Halt::Unpack(stop)) if stop.cause == Cause::Engine),
        "{:?}",
        lexis.halt
    );
    assert_eq!(lexis.records, 0);
    assert_eq!(work.left(), 50_000);
}

/// The annotation bomb `pdfa_p1::annotation_bomb_is_bounded` of size `pages` × `refs`: pages with
/// one `/Annots` array of `refs` references to one annotation with a form appearance.
fn annotation_bomb(pages: usize, refs: usize) -> Vec<u8> {
    let annots = pages + 3;
    let kids: Vec<String> = (0..pages)
        .map(|index| format!("{} 0 R", index + 3))
        .collect();
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj(&format!(
            "<< /Type /Pages /Kids [{}] /Count {pages} >>",
            kids.join(" ")
        )),
    ];
    for _ in 0..pages {
        objects.push(obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Annots {annots} 0 R >>"
        )));
    }
    objects.push(obj(&format!(
        "[{}]",
        format!("{} 0 R ", annots + 1).repeat(refs)
    )));
    objects.push(obj(&format!(
        "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N {} 0 R >> >>",
        annots + 2
    )));
    objects.push(stream(FORM, "0 0 1 1 re f"));
    pdf(&objects)
}

/// A pass with step budget `budget`: the steps charged and the pass itself.
fn spent(bytes: Vec<u8>, budget: u64) -> (u64, Pass) {
    let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap();
    let limits = Limits::default();
    let mut left = budget;
    let mut work = Work::new(usize::try_from(limits.ceiling.decoded).unwrap());
    let mut meter = Meter {
        cancel: &Cancel::new(),
        budget: &mut left,
        work: &mut work,
    };
    let pass = pass(&doc, 2, &limits, &mut meter);
    (budget - left, pass)
}

/// The annotation bomb by the work count: the work of the pass is linear in the number of `/Annots`
/// entries — 300 × 2,000 has 100 times more entries than 30 × 200, and no more than 100 times more
/// steps; a form appearance is lexed once. The budget ran out — a refusal of the page census
/// (`Engine`), not a panic.
#[test]
fn annotation_bomb_work_is_linear() {
    // No step cap: the work count is not cut by the budget.
    let full = u64::MAX;
    let (small, pass) = spent(annotation_bomb(30, 200), full);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    assert_eq!(pass.lexed, 30 + 1);
    let (big, pass) = spent(annotation_bomb(300, 2_000), full);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    assert_eq!(pass.lexed, 300 + 1);
    println!("pass steps: 30 × 200 — {small}, 300 × 2,000 — {big}");
    assert!(big > small && big <= 100 * small, "{small} → {big}");
    let (short, pass) = spent(annotation_bomb(300, 2_000), small);
    assert_eq!(short, small);
    assert!(!pass.cut.is_empty());
    assert!(
        pass.cut.iter().all(|(_, _, cause)| *cause == Cause::Engine),
        "{:?}",
        pass.cut
    );
}

/// The set, the appearances and the list. An `ExtGState` in a form's `/G` and in an annotation
/// appearance; a shading pattern with an `/ExtGState` whose soft mask has a `/G`; a form with `/OC`
/// OFF with `gs`, `Do` of an image and of a nested form; names in a hidden `BDC /OC`; a form of two
/// kinds (`Do` and an annotation appearance).
#[test]
fn graphics_set_kinds_and_list() {
    let bytes = pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R \
             /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >> >>"),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources 4 0 R \
             /Contents 5 0 R /Annots [7 0 R] >>",
        ),
        obj(
            "<< /ExtGState << /M 8 0 R /A 9 0 R /H 10 0 R /B 11 0 R /W 18 0 R >> \
             /Pattern << /S 12 0 R >> /XObject << /Hid 13 0 R /Im 14 0 R /In 15 0 R \
             /Two 16 0 R /Im2 17 0 R >> /Properties << /L 6 0 R >> >>",
        ),
        stream(
            "",
            "/M gs /Pattern cs /S scn 0 0 5 5 re f /Hid Do /Two Do \
             /OC /L BDC /B gs /Im2 Do EMC",
        ),
        obj("<< /Type /OCG /Name (L) >>"),
        obj("<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 16 0 R >> >>"),
        obj("<< /Type /ExtGState /SMask << /S /Luminosity /G 19 0 R >> >>"),
        obj("<< /Type /ExtGState /TR /Identity >>"),
        obj("<< /Type /ExtGState /TR /Identity >>"),
        obj("<< /Type /ExtGState /LW 1 >>"),
        obj(
            "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceGray \
             /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] \
             /N 1 >> >> /ExtGState 20 0 R >>",
        ),
        stream(&format!("{FORM} /OC 6 0 R"), "/H gs /Im Do /In Do"),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            "0",
        ),
        stream(FORM, "0 0 1 1 re f"),
        stream(&format!("{FORM} /Resources 4 0 R"), "/A gs 0 0 1 1 re f"),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            "0",
        ),
        obj("<< /Type /ExtGState /LW 2 >>"),
        stream(&format!("{FORM} /Resources 4 0 R"), "/W gs 0 0 1 1 re f"),
        obj("<< /Type /ExtGState /SMask << /S /Luminosity /G 21 0 R >> >>"),
        stream(FORM, "0 0 1 1 re f"),
    ]);
    let pass = run_pass(bytes, 2);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    let used: BTreeSet<_> = pass.used.keys().cloned().collect();
    for (category, num) in [
        (Category::ExtGState, 8),
        (Category::ExtGState, 9),
        (Category::ExtGState, 10),
        (Category::ExtGState, 11),
        (Category::ExtGState, 18),
        (Category::ExtGState, 20),
        (Category::Pattern, 12),
        (Category::XObject, 13),
        (Category::XObject, 14),
        (Category::XObject, 15),
        (Category::XObject, 16),
        (Category::XObject, 17),
    ] {
        assert!(
            used.contains(&(category, Key::Object(id(num)))),
            "{category:?} {num}: {used:?}"
        );
    }
    assert!(pass.used.values().all(|used| used.page == 1));
    let kinds = |num: u32| {
        pass.streams
            .get(&Target::Object(id(num)))
            .map(|listed| listed.kinds)
    };
    assert_eq!(kinds(13), Some(Kinds::FORM));
    assert_eq!(kinds(15), Some(Kinds::FORM));
    assert_eq!(kinds(16), Some(Kinds::FORM | Kinds::APPEARANCE));
    assert_eq!(kinds(19), Some(Kinds::MASK));
    assert_eq!(kinds(21), Some(Kinds::MASK));
    assert!(kinds(16).unwrap().any(Kinds::APPEARANCE));
    // Each stream of the list is lexed once.
    assert_eq!(pass.lexed, pass.streams.len());
    assert_eq!(pass.lexis.len(), pass.streams.len());
    assert!(pass.lexis.values().all(|lexis| lexis.names.is_empty()));
}

/// The gate: the pass runs also with the P3a-1b rules alone; T27 does not start it.
#[test]
fn gate_opens_for_graphics_rules() {
    assert!(gated(2, |tail| tail == "6.2.5-1"));
    assert!(gated(1, |tail| tail == "5.1-1"));
    assert!(gated(2, |tail| tail == "6.2.2-1"));
    assert!(!gated(2, |tail| tail == "6.1.13-1"));
    assert!(!gated(1, |_| false));
}

/// A sink that counts the findings by rule and the 'unchecked' ones (check 6).
#[derive(Default)]
struct Count {
    found: BTreeMap<&'static str, usize>,
    unchecked: usize,
    /// The 'unchecked' reasons, in order.
    causes: Vec<Cause>,
    /// Rules and reasons of 'unchecked', in order.
    reasons: Vec<(&'static str, String)>,
}

impl super::super::Out for Count {
    fn wants(&self, _rule: &str) -> bool {
        true
    }

    fn finding(
        &mut self,
        rule: &'static str,
        _level: ifpdf_conform::Level,
        _place: ifpdf_conform::Place,
        _text: String,
    ) {
        *self.found.entry(rule).or_default() += 1;
    }

    fn unchecked(&mut self, rule: &'static str, reason: String, cause: ifpdf_conform::Cause) {
        self.unchecked += 1;
        self.causes.push(cause);
        self.reasons.push((rule, reason));
    }

    fn note(&mut self, _code: &'static str, _text: String) {}
}

/// Check 6: 10⁴ pages with one `ExtGState` with `/TR` — one entry in the set (`graphics` judges a
/// set entry once: the sink counts one finding).
#[test]
fn one_state_on_many_pages() {
    // Size: 10² pages; the assertions are counts (one record, one finding), a state
    // judged per page fails at any page count above 1.
    let pages = 100usize;
    let kids: String = (0..pages)
        .map(|index| format!("{} 0 R ", index + 6))
        .collect();
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj(&format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>")),
        obj("<< /ExtGState << /G0 5 0 R >> >>"),
        stream("", "/G0 gs 0 0 1 1 re f"),
        obj("<< /Type /ExtGState /TR /Identity >>"),
    ];
    for _ in 0..pages {
        objects.push(obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Resources 3 0 R \
             /Contents 4 0 R >>",
        ));
    }
    let doc = Document::open(Bytes::from(pdf(&objects)), &ifpdf_model::Limits::default()).unwrap();
    let limits = Limits::default();
    let mut count = Count::default();
    let mut cx = Ctx {
        cancel: Cancel::new(),
        doc: &doc,
        number: 2,
        level: crate::parts::Conformance::B,
        out: &mut count,
        budget: limits.ceiling.items,
        work: Work::new(usize::try_from(limits.ceiling.decoded).unwrap()),
        catalog: None,
        found: Found::default(),
        shape: Shape::default(),
        intent: None,
        nest: crate::checks::Nest::outer(&limits),
        ends: crate::chain::Ends::default(),
    };
    let mut meter = Meter {
        cancel: &Cancel::new(),
        budget: &mut cx.budget,
        work: &mut cx.work,
    };
    let pass = pass(&doc, 2, &limits, &mut meter);
    super::super::graphics::run(&mut cx, &pass);
    // The `graphics` judgement: a `/TR` dictionary on 10⁴ pages — one finding of 6.2.5-1.
    let found: Vec<_> = count.found.iter().collect();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].0.ends_with("6.2.5-1") && *found[0].1 == 1,
        "{found:?}"
    );
    assert_eq!(count.unchecked, 0);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    let states: Vec<_> = pass
        .used
        .iter()
        .filter(|((category, _), _)| *category == Category::ExtGState)
        .collect();
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].1.page, 1);
    // `/Contents` is the stream of each page.
    assert_eq!(pass.lexed, pages);
}

/// Check 6, T53: a hidden form calls itself by name; a chain of 10⁴ hidden forms. Each stream is
/// lexed once, no panic.
#[test]
fn hidden_forms_are_lexed_once() {
    let hidden = |forms: usize| {
        let mut objects = vec![
            obj("<< /Type /Catalog /Pages 2 0 R \
                 /OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >> >>"),
            obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] \
                 /Resources << /XObject << /H 6 0 R >> >> /Contents 4 0 R >>"),
            stream("", "/H Do"),
            obj("<< /Type /OCG /Name (L) >>"),
        ];
        for index in 0..forms {
            // The last form calls the first (with one form — itself).
            let next = if index + 1 == forms { 6 } else { index + 7 };
            objects.push(stream(
                &format!("{FORM} /OC 5 0 R /Resources << /XObject << /H {next} 0 R >> >>"),
                "/H Do",
            ));
        }
        run_pass(pdf(&objects), 2)
    };
    let one = hidden(1);
    assert_eq!(one.lexed, 2);
    let many = hidden(10_000);
    assert_eq!(many.lexed, 10_001);
    assert_eq!(many.lexis.len(), many.streams.len());
    assert!(many.lexis.values().all(|lexis| lexis.halt.is_none()));
}

/// A page with resources `resources` and content `contents` (objects 1–4); `extra` — from number 5.
fn color_page(resources: &str, contents: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
             /Resources << {resources} >> >>"
        )),
        stream("", contents),
    ];
    objects.extend_from_slice(extra);
    pdf(&objects)
}

/// The number of places of the Device colour of stream `target` by family (Gray, RGB, CMYK).
fn device(pass: &Pass, target: Target) -> [u64; 3] {
    pass.colors.device.get(&target).map_or([0; 3], |hits| {
        [hits.gray.count, hits.rgb.count, hits.cmyk.count]
    })
}

const PAGE: Target = Target::Contents(1);

/// T60 (a), (b): Device operators — by the lexis, the initial DeviceGray — by painting; `BI /CS
/// /RGB`; a selection without painting is a use too.
#[test]
fn device_color_by_lexis_and_initial_gray() {
    let pass = run_pass(color_page("", "1 0 0 rg 0 0 1 1 re f", &[]), 2);
    assert_eq!(device(&pass, PAGE), [0, 1, 0]);
    let pass = run_pass(color_page("", "0 0 0 1 k", &[]), 2);
    assert_eq!(device(&pass, PAGE), [0, 0, 1]);
    let pass = run_pass(color_page("", "0 0 1 1 re f 0 0 1 1 re S", &[]), 2);
    assert_eq!(device(&pass, PAGE), [2, 0, 0]);
    let pass = run_pass(
        color_page(
            "",
            "q 1 0 0 1 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 ID abc EI Q",
            &[],
        ),
        2,
    );
    assert_eq!(device(&pass, PAGE), [0, 1, 0]);
}

/// T60 (b), T85: `SC` and `sc` select no space, so the places of a Device space they set are those
/// without them — the initial DeviceGray, a selection in the stream (counted once, by the lexis)
/// and a colour inherited by a form.
#[test]
fn color_setter_without_selection_keeps_places() {
    let places = |contents: &str| device(&run_pass(color_page("", contents, &[]), 2), PAGE);
    for (with, without) in [
        ("1 SC 0.5 0.5 m 31.5 31.5 l S", "0.5 0.5 m 31.5 31.5 l S"),
        (
            "/DeviceGray CS 1 SC 0 0 m 1 1 l S",
            "/DeviceGray CS 0 0 m 1 1 l S",
        ),
        ("1 0 0 rg 0 1 0 sc 0 0 1 1 re f", "1 0 0 rg 0 0 1 1 re f"),
    ] {
        assert_eq!(places(with), places(without), "{with}");
    }
    assert_eq!(places("1 SC 0.5 0.5 m 31.5 31.5 l S"), [1, 0, 0]);
    let in_form = |form: &str| {
        let form = stream(&format!("{FORM} /Resources << >>"), form);
        let file = color_page("/XObject << /F 5 0 R >>", "0 0 0 1 K /F Do", &[form]);
        device(&run_pass(file, 2), Target::Object(id(5)))
    };
    assert_eq!(
        in_form("0 0 0 1 SC 0 0 m 1 1 l S"),
        in_form("0 0 m 1 1 l S")
    );
}

/// T61: an independent `/DefaultRGB` — the entry is used, there is no Device colour; a Device value
/// and an ICC with another number of components — there is no `/Default*`.
#[test]
fn default_spaces_replace_device_color() {
    let icc = |n: u8| stream(&format!("/N {n}"), "profile");
    let pass = run_pass(
        color_page(
            "/ColorSpace << /DefaultRGB [/ICCBased 5 0 R] >>",
            "1 0 0 rg 0 0 1 1 re f",
            &[icc(3)],
        ),
        2,
    );
    assert_eq!(device(&pass, PAGE), [0, 0, 0]);
    let key = (
        Category::ColorSpace,
        direct(3, &["Resources", "ColorSpace", "DefaultRGB"]),
    );
    assert!(pass.used.contains_key(&key));
    assert_eq!(pass.colors.spread[&key].mask, 1 | 4);
    for value in ["/DeviceRGB", "[/ICCBased 5 0 R]"] {
        let pass = run_pass(
            color_page(
                &format!("/ColorSpace << /DefaultRGB {value} >>"),
                "1 0 0 rg 0 0 1 1 re f",
                &[icc(4)],
            ),
            2,
        );
        assert_eq!(device(&pass, PAGE), [0, 1, 0], "{value}");
    }
    // Part 2: a `/DefaultCMYK` DeviceN with 4 colourants is independent; part 1 — not.
    let devicen = "/ColorSpace << /DefaultCMYK [/DeviceN [/C /M /Y /K] /DeviceCMYK 5 0 R] >>";
    let tint = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        "{}",
    );
    let file = color_page(devicen, "0 0 0 1 k 0 0 1 1 re f", &[tint]);
    assert_eq!(device(&run_pass(file.clone(), 2), PAGE), [0, 0, 0]);
    assert_eq!(device(&run_pass(file, 1), PAGE), [0, 0, 1]);
}

/// T61 (b): a colour selected on the page and inherited by a form is the Device colour of the form
/// if the form has no `/Default*` of its own; an explicit selection of a space equal to the page's
/// `/DefaultCMYK` is not a Device colour; with `k` on the page — it is restored (the remainder is
/// 'stricter').
#[test]
fn inherited_color_is_restored_by_the_form_context() {
    let form = stream(&format!("{FORM} /Resources << >>"), "0 0 1 1 re f");
    let icc = stream("/N 4", "profile");
    let resources = "/ColorSpace << /DefaultCMYK 7 0 R /CS0 7 0 R >> /XObject << /F 5 0 R >>";
    let objects = [form, icc, obj("[/ICCBased 6 0 R]")];
    let file = color_page(resources, "0 0 0 1 k /F Do", &objects);
    let pass = run_pass(file, 2);
    assert_eq!(device(&pass, PAGE), [0, 0, 0]);
    assert_eq!(device(&pass, Target::Object(id(5))), [0, 0, 1]);
    let file = color_page(resources, "/CS0 cs 0 0 0 1 sc /F Do", &objects);
    let pass = run_pass(file, 2);
    assert_eq!(device(&pass, Target::Object(id(5))), [0, 0, 0]);
    let file = color_page(resources, "0 0 0 1 k /CS0 cs 0 0 0 1 sc /F Do", &objects);
    let pass = run_pass(file, 2);
    assert_eq!(device(&pass, Target::Object(id(5))), [0, 0, 1]);
}

/// T60 (v): the `/CS` of the page transparency group is a Device colour of the page; a `/Group`
/// without `/S /Transparency` is not a use.
#[test]
fn transparency_group_space_is_used() {
    let file = |group: &str| {
        pdf(&[
            obj("<< /Type /Catalog /Pages 2 0 R >>"),
            obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj(&format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
                 /Group {group} /Resources << >> >>"
            )),
            stream("", "1 g"),
        ])
    };
    let pass = run_pass(file("<< /S /Transparency /CS /DeviceRGB >>"), 2);
    assert_eq!(device(&pass, PAGE), [1, 1, 0]);
    let pass = run_pass(file("<< /S /Other /CS /DeviceRGB >>"), 2);
    assert_eq!(device(&pass, PAGE), [1, 0, 0]);
}

/// T66: page transparency — `ca` < 1, `/BM /Compatible`, a form group, an image with an `/SMask`;
/// without them — none.
#[test]
fn page_transparency() {
    let transparent = |resources: &str, contents: &str, extra: &[Vec<u8>]| {
        run_pass(color_page(resources, contents, extra), 2)
            .colors
            .transparent
            .contains(&1)
    };
    let state = |entry: &str| format!("/ExtGState << /G0 << {entry} >> >>");
    assert!(transparent(&state("/ca 0.5"), "/G0 gs 0 0 1 1 re f", &[]));
    assert!(transparent(
        &state("/BM /Compatible"),
        "/G0 gs 0 0 1 1 re f",
        &[]
    ));
    assert!(!transparent(
        &state("/BM /Normal /ca 1"),
        "/G0 gs 0 0 1 1 re f",
        &[]
    ));
    assert!(!transparent(&state("/ca 0.5"), "/G0 gs", &[]));
    let group = stream(
        &format!("{FORM} /Group << /S /Transparency >>"),
        "0 0 1 1 re f",
    );
    assert!(transparent("/XObject << /F 5 0 R >>", "/F Do", &[group]));
    let image = |extra: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 {extra}"
            ),
            "a",
        )
    };
    let mask = image("");
    assert!(transparent(
        "/XObject << /I 5 0 R >>",
        "/I Do",
        &[image("/SMask 6 0 R"), mask]
    ));
    assert!(!transparent(
        "/XObject << /I 5 0 R >>",
        "/I Do",
        &[image("")]
    ));
}

/// 6.2.4.2-2: OPM 1 with overprint and a fill of ICC CMYK; overprint of the fill only and a stroke
/// of ICC CMYK — also; without overprint — none.
#[test]
fn overprint_mode_with_icc_cmyk() {
    let resources =
        |state: &str| format!("/ColorSpace << /C 5 0 R >> /ExtGState << /G0 << {state} >> >>");
    let extra = [obj("[/ICCBased 6 0 R]"), stream("/N 4", "profile")];
    let opm = |state: &str, contents: &str| {
        run_pass(color_page(&resources(state), contents, &extra), 2)
            .colors
            .opm
            .contains_key(&PAGE)
    };
    assert!(opm(
        "/OP true /OPM 1",
        "/G0 gs /C cs 0 0 0 1 sc 0 0 1 1 re f"
    ));
    assert!(opm(
        "/op true /OPM 1",
        "/G0 gs /C CS 0 0 0 1 SC 0 0 1 1 re S"
    ));
    assert!(!opm("/OPM 1", "/G0 gs /C cs 0 0 0 1 sc 0 0 1 1 re f"));
    assert!(!opm("/OP true /OPM 1", "/G0 gs /C cs 0 0 0 1 sc"));
}

/// Check 6: a resource dictionary shared by pages is parsed for `/Default*` once; for pages with
/// direct resources — once per page.
#[test]
fn defaults_are_read_once_per_resources() {
    let pages = 50;
    let pages_file = |shared: bool| {
        let mut objects = vec![
            obj("<< /Type /Catalog /Pages 2 0 R >>"),
            obj(&format!(
                "<< /Type /Pages /Kids [{}] /Count {pages} >>",
                (0..pages)
                    .map(|n| format!("{} 0 R", 6 + n))
                    .collect::<Vec<_>>()
                    .join(" ")
            )),
            obj("<< /ColorSpace << /DefaultRGB [/ICCBased 5 0 R] >> >>"),
            stream("", "1 0 0 rg 0 0 1 1 re f"),
            stream("/N 3", "profile"),
        ];
        for _ in 0..pages {
            let resources = if shared {
                "3 0 R"
            } else {
                "<< /ColorSpace << /DefaultRGB [/ICCBased 5 0 R] >> >>"
            };
            objects.push(obj(&format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
                 /Resources {resources} >>"
            )));
        }
        run_pass(pdf(&objects), 2)
    };
    let shared = pages_file(true);
    assert_eq!(shared.colors.default_reads, 1);
    assert!(shared.colors.device.is_empty());
    let direct = pages_file(false);
    assert_eq!(direct.colors.default_reads, pages as u64);
    assert!(direct.colors.device.is_empty());
}

#[test]
fn gate_opens_for_color_rules() {
    assert!(gated(2, |tail| tail == "6.2.4.3-2"));
    assert!(gated(1, |tail| tail == "6.2.3.3-1"));
    assert!(gated(3, |tail| tail == "6.2.10-2"));
}

/// The outcome of the judgement of the P3a-2 rules: the sink, the judgement counters, the
/// steps and the decompression bytes spent by the judgement.
struct Judged {
    count: Count,
    counts: super::super::color::Counts,
    steps: u64,
    unpacked: usize,
}

impl Judged {
    /// The findings of the rule with tail `tail`.
    fn found(&self, tail: &str) -> usize {
        self.count
            .found
            .iter()
            .filter(|(rule, _)| rule.ends_with(tail))
            .map(|(_, count)| *count)
            .sum()
    }

    /// The budget ran out: all P3a-2 rules of the part are 'unchecked' (`Engine`) — once each.
    fn exhausted(&self, number: u8) -> bool {
        self.count.unchecked == color_rules(number).len()
            && self
                .count
                .causes
                .iter()
                .all(|cause| matches!(cause, Cause::Engine))
    }
}

/// A pass over file `bytes` with the full budget, then the judgement of the P3a-2 rules of part
/// `number` with step budget `budget` (`None` — the remainder after the pass).
fn judge_color(bytes: Vec<u8>, number: u8, budget: Option<u64>) -> Judged {
    let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap();
    let limits = Limits::default();
    let mut count = Count::default();
    let mut cx = Ctx {
        cancel: Cancel::new(),
        doc: &doc,
        number,
        level: crate::parts::Conformance::B,
        out: &mut count,
        budget: limits.ceiling.items,
        work: Work::new(usize::try_from(limits.ceiling.decoded).unwrap()),
        catalog: None,
        found: Found::default(),
        shape: Shape::default(),
        intent: None,
        nest: crate::checks::Nest::outer(&limits),
        ends: crate::chain::Ends::default(),
    };
    let mut meter = Meter {
        cancel: &Cancel::new(),
        budget: &mut cx.budget,
        work: &mut cx.work,
    };
    let pass = pass(&doc, number, &limits, &mut meter);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    if let Some(budget) = budget {
        cx.budget = budget;
    }
    let (budget, left) = (cx.budget, cx.work.left());
    let counts = super::super::color::run(&mut cx, &pass);
    let (steps, unpacked) = (budget - cx.budget, left - cx.work.left());
    Judged {
        count,
        counts,
        steps,
        unpacked,
    }
}

/// A stream with binary data `data`.
fn binary(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// An ICC version 2 profile header: class `class`, space `space`.
fn icc_header(class: &[u8; 4], space: &[u8; 4]) -> Vec<u8> {
    let mut header = vec![0u8; 128];
    header[0..4].copy_from_slice(&128u32.to_be_bytes());
    header[8] = 2;
    header[12..16].copy_from_slice(class);
    header[16..20].copy_from_slice(space);
    header[36..40].copy_from_slice(b"acsp");
    header
}

/// Check 6: an Indexed with itself as its base and a Separation with itself as its alternate: the
/// traversal is finite, each mask is counted once, there are no findings and no 'unchecked'.
/// Selection only (T60 (a)): the content interpreter refuses these spaces, so a paint after them is
/// in the initial DeviceGray (T60 (b)), a finding outside the walk.
#[test]
fn color_space_cycles_end() {
    for number in [1, 2] {
        let judged = judge_color(
            color_page(
                "/ColorSpace << /I0 5 0 R /S0 6 0 R >>",
                "/I0 cs /S0 cs",
                &[
                    obj("[/Indexed 5 0 R 0 <00>]"),
                    obj("[/Separation /Spot 6 0 R 7 0 R]"),
                    obj("<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>"),
                ],
            ),
            number,
            None,
        );
        assert_eq!(judged.counts.masks, 2, "part {number}");
        assert!(judged.count.found.is_empty(), "{:?}", judged.count.found);
        assert_eq!(judged.count.unchecked, 0);
    }
}

/// Check 6: a DeviceN of 10⁶ names — the finding of 6.1.13-9 (part 1 — 6.1.12-9) before the names
/// are traversed; with a budget of 1,000 the names after the budget are not traversed: the steps
/// are exactly the budget, the rules are 'unchecked' (`Engine`), the finding of the colourant count
/// stays.
///
/// Size: 10⁴ names, not 10⁶ — still ten times the budget of 1 000 and far above the colorant
/// limit, so both the full walk and the cut one are reached.
#[test]
fn device_n_with_a_million_names() {
    const NAMES: u64 = 10_000;
    let names: String = (0..NAMES).map(|index| format!("/n{index} ")).collect();
    let file = || {
        color_page(
            "/ColorSpace << /D0 5 0 R >>",
            "/D0 cs 0 sc 0 0 1 1 re f",
            &[
                obj("[/DeviceN 6 0 R /DeviceGray 7 0 R]"),
                obj(&format!("[{names}]")),
                obj("<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>"),
            ],
        )
    };
    let full = judge_color(file(), 2, None);
    assert_eq!(full.found("6.1.13-9"), 1);
    assert_eq!(full.count.unchecked, 0);
    assert!(full.steps > NAMES, "{}", full.steps);
    let cut = judge_color(file(), 2, Some(1_000));
    assert_eq!(cut.found("6.1.13-9"), 1);
    assert_eq!(cut.steps, 1_000);
    assert!(cut.exhausted(2), "{:?}", cut.count.causes);
    let first = judge_color(file(), 1, Some(1_000));
    assert_eq!(first.found("6.1.12-9"), 1);
    assert_eq!(first.count.unchecked, 0);
}

/// Check 6: `/Colorants` of 10⁵ entries, all one indirect Separation: the steps are linear in the
/// entries (an entry is a loop step and a space step), the Separation mask — once; with a budget of
/// 1,000 — 'unchecked' (`Engine`), no panic.
///
/// Size: 10⁴ entries, not 10⁵ — the step count is asserted per entry, and 10⁴ is still ten times
/// the budget of 1 000.
#[test]
fn colorants_with_a_hundred_thousand_entries() {
    let entries = 10_000u64;
    let colorants: String = (0..entries)
        .map(|index| format!("/c{index} 9 0 R "))
        .collect();
    let file = || {
        color_page(
            "/ColorSpace << /D0 5 0 R >>",
            "/D0 cs 0 sc 0 0 1 1 re f",
            &[
                obj("[/DeviceN [/Spot] /DeviceGray 6 0 R 7 0 R]"),
                obj("<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>"),
                obj("<< /Colorants 8 0 R >>"),
                obj(&format!("<< /Spot 9 0 R {colorants}>>")),
                obj("[/Separation /Spot /DeviceGray 6 0 R]"),
            ],
        )
    };
    let full = judge_color(file(), 2, None);
    assert_eq!(full.found("6.2.4.4-1"), 0);
    assert_eq!(full.count.unchecked, 0);
    assert_eq!(full.counts.masks, 2);
    assert!(
        full.steps >= 2 * entries && full.steps < 2 * entries + 100,
        "{}",
        full.steps
    );
    let cut = judge_color(file(), 2, Some(1_000));
    assert_eq!(cut.steps, 1_000);
    assert!(cut.exhausted(2), "{:?}", cut.count.causes);
}

/// Check 6: 10⁴ Separations of one name with different `tintTransform` streams — each is compared
/// once with the first (10⁴ − 1 comparisons, not pairwise), 6.2.4.4-2 is violated.
#[test]
fn separations_of_one_name_are_compared_with_the_first() {
    let spaces = 10_000usize;
    let resources: String = (0..spaces)
        .map(|index| format!("/S{index} {} 0 R ", 5 + 2 * index))
        .collect();
    let contents: String = (0..spaces)
        .map(|index| format!("/S{index} cs 1 sc "))
        .chain(["0 0 1 1 re f".to_owned()])
        .collect();
    let mut extra = Vec::new();
    for index in 0..spaces {
        extra.push(obj(&format!(
            "[/Separation /Spot /DeviceGray {} 0 R]",
            6 + 2 * index
        )));
        extra.push(stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1]",
            &format!("{{ pop {} }}", index % 2),
        ));
    }
    let judged = judge_color(
        color_page(&format!("/ColorSpace << {resources}>>"), &contents, &extra),
        2,
        None,
    );
    assert_eq!(judged.counts.compares, spaces as u64 - 1);
    assert!(judged.found("6.2.4.4-2") >= 1);
    assert_eq!(judged.count.unchecked, 0);
}

/// Two Separations of one name whose tint functions differ only past the comparison depth give
/// 6.2.4.4-2 "unchecked" (`File`), not a pass; the same pair nested 4 levels is compared and is a
/// finding.
#[test]
fn deep_tint_functions_are_unchecked() {
    let pair = |levels: usize, number: u8| {
        // Objects 5 and 6: the Separations; then each chain: `levels` stitching functions
        // and a leaf, the leaves differ in `/C1`.
        let (first, second) = (7, 8 + levels);
        let mut extra = vec![
            obj(&format!("[/Separation /Spot /DeviceGray {first} 0 R]")),
            obj(&format!("[/Separation /Spot /DeviceGray {second} 0 R]")),
        ];
        for (start, c1) in [(first, 0), (second, 1)] {
            for level in 0..levels {
                extra.push(obj(&format!(
                    "<< /FunctionType 3 /Domain [0 1] /Bounds [] /Encode [0 1] \
                     /Functions [{} 0 R] >>",
                    start + level + 1
                )));
            }
            extra.push(obj(&format!(
                "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [{c1}] /N 1 >>"
            )));
        }
        judge_color(
            color_page(
                "/ColorSpace << /S0 5 0 R /S1 6 0 R >>",
                "/S0 cs 1 sc /S1 cs 1 sc 0 0 1 1 re f",
                &extra,
            ),
            number,
            None,
        )
    };
    for number in [2, 3] {
        let shallow = pair(4, number);
        assert_eq!(shallow.found("6.2.4.4-2"), 1, "part {number}");
        assert_eq!(shallow.count.unchecked, 0, "part {number}");
        let deep = pair(40, number);
        assert_eq!(deep.found("6.2.4.4-2"), 0, "part {number}");
        assert_eq!(deep.count.unchecked, 1, "part {number}");
        assert!(
            matches!(deep.count.causes[..], [Cause::File]),
            "{:?}",
            deep.count.causes
        );
    }
}

/// Check 6: a Flate bomb in an ICC profile (16 MiB from a 128-byte header and zeros) — the
/// decompression is within the call budget [`ICC_BUDGET`](super::super::color::ICC_BUDGET), the
/// header is read and judged (class `abst` — 6.2.4.2-1), the other rules are not 'unchecked'.
#[test]
fn icc_flate_bomb_reads_the_header() {
    let mut profile = icc_header(b"abst", b"RGB ");
    profile.resize(16 << 20, 0);
    let data = ifpdf_cos::testing::zlib(&profile);
    assert!(data.len() < profile.len() / 100);
    let judged = judge_color(
        color_page(
            "/ColorSpace << /C0 [/ICCBased 5 0 R] >>",
            "/C0 cs 1 0 0 sc 0 0 1 1 re f",
            &[binary("/N 3 /Filter /FlateDecode", &data)],
        ),
        2,
        None,
    );
    assert_eq!(judged.found("6.2.4.2-1"), 1);
    assert_eq!(judged.count.unchecked, 0);
    assert_eq!(judged.counts.profiles, 1);
    assert!(
        judged.unpacked <= super::super::color::ICC_BUDGET,
        "{}",
        judged.unpacked
    );
}

/// A JPX image with data `data` on a page.
fn jpx_page(data: &[u8]) -> Vec<u8> {
    color_page(
        "/XObject << /Im0 5 0 R >>",
        "q 1 0 0 1 0 0 cm /Im0 Do Q",
        &[binary(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /Filter /JPXDecode",
            data,
        )],
    )
}

/// A JP2 box: length `length`, type `kind`, body `body`.
fn jp2_box(length: u32, kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = length.to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// Check 6: a JPX with 10⁵ `colr` boxes — a step per box, all specifications read (none has APPROX
/// 1 — 6.2.8.3-2); with a budget of 1,000 — 'unchecked' (`Engine`).
///
/// Size: 10⁴ boxes, not 10⁵ — the step count is asserted per box, and 10⁴ is still ten times the
/// budget of 1 000.
#[test]
fn jpx_with_a_hundred_thousand_colr_boxes() {
    let boxes = 10_000u64;
    let colr = jp2_box(15, b"colr", &[1, 0, 0, 0, 0, 0, 16]);
    let data: Vec<u8> = (0..boxes).flat_map(|_| colr.clone()).collect();
    let full = judge_color(jpx_page(&data), 2, None);
    assert_eq!(full.found("6.2.8.3-2"), 1);
    assert_eq!(full.count.unchecked, 0);
    assert!(
        full.steps >= boxes && full.steps < boxes + 100,
        "{}",
        full.steps
    );
    let cut = judge_color(jpx_page(&data), 2, Some(1_000));
    assert_eq!(cut.found("6.2.8.3-2"), 0);
    assert!(cut.exhausted(2), "{:?}", cut.count.causes);
}

/// Check 6: a `jp2h` box longer than the stream — the body goes to the end of the stream, the
/// nested boxes are read (`ihdr` with 5 channels — 6.2.8.3-1), no panic.
#[test]
fn jpx_box_longer_than_the_stream() {
    let ihdr = jp2_box(22, b"ihdr", &[0, 0, 0, 1, 0, 0, 0, 1, 0, 5, 7, 7, 0, 0]);
    let data = jp2_box(0x7FFF_FFF0, b"jp2h", &ihdr);
    let judged = judge_color(jpx_page(&data), 2, None);
    assert_eq!(judged.found("6.2.8.3-1"), 1);
    assert_eq!(judged.count.unchecked, 0);
}

/// 10⁴ pages with resources `resources(n)` and content `contents`; the objects from number 5 are
/// `extra`, the pages come after them.
fn many_pages(
    pages: usize,
    resources: impl Fn(usize) -> String,
    contents: &str,
    extra: &[Vec<u8>],
) -> Vec<u8> {
    let first = 5 + extra.len();
    let kids: String = (0..pages)
        .map(|index| format!("{} 0 R ", first + index))
        .collect();
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj(&format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>")),
        obj("null"),
        stream("", contents),
    ];
    objects.extend_from_slice(extra);
    for index in 0..pages {
        objects.push(obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
             /Resources {} >>",
            resources(index)
        )));
    }
    pdf(&objects)
}

/// Check 6: 10⁴ pages with one shared `/DefaultRGB` and one profile — the profile is read once,
/// there is no Device colour.
///
/// Size: 10² pages; the assertion is a count (one profile read).
#[test]
fn one_default_profile_on_many_pages_is_read_once() {
    let profile = icc_header(b"prtr", b"RGB ");
    let judged = judge_color(
        many_pages(
            100,
            |_| "6 0 R".to_owned(),
            "1 0 0 rg 0 0 1 1 re f",
            &[
                binary("/N 3", &profile),
                obj("<< /ColorSpace << /DefaultRGB [/ICCBased 5 0 R] >> >>"),
            ],
        ),
        2,
        None,
    );
    assert_eq!(judged.counts.profiles, 1);
    assert!(judged.count.found.is_empty(), "{:?}", judged.count.found);
    assert_eq!(judged.count.unchecked, 0);
}

/// Check 6: 10⁴ pages, each with a direct `/DefaultRGB [/ICCBased 5 0 R]`, a shared Indexed
/// DeviceRGB — the Indexed mask is counted once, the profile is read once, there are no Device
/// colour findings.
///
/// Size: 10² pages; the assertions are counts (one mask, one profile).
#[test]
fn shared_indexed_under_direct_defaults_is_masked_once() {
    let profile = icc_header(b"prtr", b"RGB ");
    let judged = judge_color(
        many_pages(
            100,
            |_| "<< /ColorSpace << /DefaultRGB [/ICCBased 5 0 R] /I0 6 0 R >> >>".to_owned(),
            "/I0 cs 0 sc 0 0 1 1 re f",
            &[
                binary("/N 3", &profile),
                obj("[/Indexed /DeviceRGB 0 <000000>]"),
            ],
        ),
        2,
        None,
    );
    assert_eq!(judged.counts.masks, 1);
    assert_eq!(judged.counts.profiles, 1);
    assert!(judged.count.found.is_empty(), "{:?}", judged.count.found);
    assert_eq!(judged.count.unchecked, 0);
}

/// A chain of Indexed spaces, each the base of the one before, ending in DeviceRGB. 8
/// levels are judged as one Indexed over DeviceRGB; 50 000 levels end without a stack
/// overflow, the colour rules of the part are "unchecked" (`File`). Selection only, as in
/// `color_space_cycles_end`.
///
#[test]
fn deep_color_space_chain_is_cut() {
    let page = |extra: &[Vec<u8>]| color_page("/ColorSpace << /I0 5 0 R >>", "/I0 cs", extra);
    let chain = |levels: usize| {
        let mut extra: Vec<Vec<u8>> = (0..levels)
            .map(|level| obj(&format!("[/Indexed {} 0 R 0 <000000>]", level + 6)))
            .collect();
        extra.push(obj("/DeviceRGB"));
        page(&extra)
    };
    for number in [1, 2] {
        let one = judge_color(
            page(&[obj("[/Indexed /DeviceRGB 0 <000000>]")]),
            number,
            None,
        );
        assert!(!one.count.found.is_empty(), "part {number}");
        let shallow = judge_color(chain(8), number, None);
        assert_eq!(shallow.count.found, one.count.found, "part {number}");
        assert_eq!(shallow.count.unchecked, 0, "part {number}");
        let deep = judge_color(chain(50_000), number, None);
        assert_eq!(
            deep.count.unchecked,
            color_rules(number).len(),
            "part {number}"
        );
        assert!(
            deep.count
                .causes
                .iter()
                .all(|cause| matches!(cause, Cause::File)),
            "{:?}",
            deep.count.causes
        );
    }
}

/// Font facts of P3b: shows by font object with the codes of the strings shown, split by render
/// mode 3; a direct font by the name of its lookup; a font only referenced by `Tf` is in the used
/// set and not shown.
#[test]
fn font_facts_follow_the_shows() {
    let helvetica = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let bytes = pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R /F2 6 0 R /F4 7 0 R /F3 {helvetica} >> >> >>"
        )),
        stream(
            "",
            "BT /F1 10 Tf (ab) Tj 3 Tr (c) Tj /F2 10 Tf (x) Tj 0 Tr /F3 10 Tf (zz) Tj \
             /F4 10 Tf ET",
        ),
        obj(helvetica),
        obj(helvetica),
        obj(helvetica),
    ]);
    let pass = run_pass(bytes, 2);
    let facts = &pass.fonts;
    let codes = |key: &Key| {
        let shown = &facts.shown[key];
        (shown.drawn.sorted(), shown.hidden.sorted(), shown.count)
    };
    assert_eq!(
        codes(&Key::Object(id(5))),
        (b"ab".map(u32::from).to_vec(), vec![u32::from(b'c')], 3)
    );
    assert_eq!(
        codes(&Key::Object(id(6))),
        (Vec::new(), vec![u32::from(b'x')], 1)
    );
    let direct = direct(3, &["Resources", "Font", "F3"]);
    assert_eq!(codes(&direct), (vec![u32::from(b'z')], Vec::new(), 2));
    assert!(facts.shown[&Key::Object(id(6))].first_drawn.is_none());
    let first = facts.shown[&Key::Object(id(5))].first;
    assert_eq!((first.page, first.target), (1, Target::Contents(1)));
    assert_eq!(facts.shown.len(), 3);
    assert!(
        pass.used
            .contains_key(&(Category::Font, Key::Object(id(7))))
    );
    let bytes: usize = facts
        .shown
        .values()
        .map(|shown| shown.drawn.bytes() + shown.hidden.bytes())
        .sum();
    assert_eq!(facts.code_bytes, bytes);
}

/// A set with only P3b rules runs the pass.
#[test]
fn font_rules_open_the_gate() {
    assert!(gated(2, |tail| tail == "6.2.11.4.1-1"));
    assert!(gated(3, |tail| tail == "6.2.11.8-1"));
    assert!(gated(1, |tail| tail == "6.3.4-1"));
    assert!(gated(1, |tail| tail == "6.1.12-10"));
}

mod fonts;

/// A Type 3 font `/T` with its own `/Resources` of `forms` forms (each with its own) and `glyphs`
/// glyph streams of its own, each drawing every form, or all but one of them when the lists are to
/// `differ`; `pages` pages, each with its own `/Resources`, only select `/T`; page 1 draws a form
/// without `/Resources`, so pages lend theirs.
fn walk_bomb(glyphs: usize, forms: usize, pages: usize, differ: bool) -> Vec<u8> {
    let first_form = 5;
    let first_glyph = first_form + forms;
    let first_page = first_glyph + glyphs;
    let kids: Vec<String> = (0..pages)
        .map(|index| format!("{} 0 R", first_page + 2 * index))
        .collect();
    let named: Vec<String> = (0..forms)
        .map(|index| format!("/F{index} {} 0 R", first_form + index))
        .collect();
    let procs: Vec<String> = (0..glyphs)
        .map(|index| format!("/c{index} {} 0 R", first_glyph + index))
        .collect();
    let draw = |glyph: usize| -> String {
        (0..forms)
            .filter(|index| !differ || *index != glyph)
            .map(|index| format!("/F{index} Do "))
            .collect()
    };
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj(&format!(
            "<< /Type /Pages /Kids [{}] /Count {pages} >>",
            kids.join(" ")
        )),
        stream(FORM, "0 g"),
        obj(&format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [0.001 0 0 0.001 0 0] \
             /CharProcs << {} >> /Encoding << /Type /Encoding /Differences [0 /c0] >> \
             /FirstChar 0 /LastChar 0 /Widths [1000] /Resources << /XObject << {} >> >> >>",
            procs.join(" "),
            named.join(" ")
        )),
    ];
    for _ in 0..forms {
        objects.push(stream(&format!("{FORM} /Resources << >>"), "0 0 1 1 re f"));
    }
    for glyph in 0..glyphs {
        objects.push(stream("", &format!("1000 0 d0 {}", draw(glyph))));
    }
    for index in 0..pages {
        objects.push(obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents {} 0 R \
             /Resources << /Font << /T 4 0 R >> /XObject << /B 3 0 R >> >> >>",
            first_page + 2 * index + 1
        )));
        let content = if index == 0 {
            "BT /T 9 Tf ET /B Do"
        } else {
            "BT /T 9 Tf ET"
        };
        objects.push(stream("", content));
    }
    pdf(&objects)
}

/// A page that meets the font again with a dictionary of its own walks the glyph pairs judged
/// before, `glyphs × (forms - 1)` resources in lists that all differ, and pays a step for each, so
/// the step budget bounds the walk; a budget short of it cuts the page (`Engine`).
///
#[test]
fn walk_of_judged_pairs_is_paid() {
    const GLYPHS: usize = 20;
    const FORMS: usize = 20;
    let full = u64::MAX;
    let (two, pass) = spent(walk_bomb(GLYPHS, FORMS, 2, true), full);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    let (three, pass) = spent(walk_bomb(GLYPHS, FORMS, 3, true), full);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    let page = u64::try_from(GLYPHS * (FORMS - 1)).unwrap();
    assert!(three >= two + page, "two pages {two}, three {three}");
    let (_, pass) = spent(walk_bomb(GLYPHS, FORMS, 3, true), two + page / 2);
    assert!(
        pass.cut.iter().any(|(_, _, cause)| *cause == Cause::Engine),
        "{:?}",
        pass.cut
    );
}

/// Streams with one list of resources walk it once a page: a page that meets 40 glyphs of the
/// same 40 forms again pays `k + 2m` and a few steps of its own, not `k * m`.
#[test]
fn equal_lists_are_walked_once_a_page() {
    let steps = |pages| {
        let (steps, pass) = spent(walk_bomb(40, 40, pages, false), u64::MAX);
        assert!(pass.cut.is_empty(), "{:?}", pass.cut);
        steps
    };
    let second = steps(2) - steps(1);
    assert!((80..400).contains(&second), "{second}");
}

/// An annotation listed again is walked and paid, a step and one per appearance state. The census
/// of the page pays for itself: it is taken off by the same file whose pages lend no stream their
/// resources, where the annotation is not walked.
#[test]
fn a_shared_annotation_is_paid_on_every_page() {
    const STATES: usize = 40;
    let file = |pages: usize, lend: bool| {
        let states: String = (0..STATES)
            .map(|index| format!("/s{index} {} 0 R ", index + 6))
            .collect();
        let kids: String = (0..pages)
            .map(|index| format!("{} 0 R ", index + 6 + STATES))
            .collect();
        let mut objects = vec![
            obj("<< /Type /Catalog /Pages 2 0 R >>"),
            obj(&format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>")),
            stream(FORM, "0 g"),
            obj(&format!(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /AS /s0 \
                 /AP << /N << {states} >> >> >>"
            )),
            // A form without `/Resources`: the pages lend theirs.
            stream("", if lend { "/B Do" } else { "" }),
        ];
        for _ in 0..STATES {
            objects.push(stream(&format!("{FORM} /Resources << >>"), ""));
        }
        for index in 0..pages {
            let contents = if index == 0 { "/Contents 5 0 R" } else { "" };
            objects.push(obj(&format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {contents} /Annots [4 0 R] \
                 /Resources << /XObject << /B 3 0 R >> >> >>"
            )));
        }
        pdf(&objects)
    };
    let steps = |pages, lend| {
        let (steps, pass) = spent(file(pages, lend), u64::MAX);
        assert!(pass.cut.is_empty(), "{:?}", pass.cut);
        steps
    };
    let page = |lend| steps(2, lend) - steps(1, lend);
    let second = page(true) - page(false);
    assert!((41..=50).contains(&second), "{second}");
}

/// Annotations that share one `/AP /N` dictionary pay for each of its states, whether it leads
/// to a stream or to nothing, so the work stays under the step cap.
#[test]
fn states_that_lead_nowhere_are_paid() {
    const ANNOTATIONS: usize = 100;
    const STATES: usize = 300;
    let file = |state: &str| {
        let annots: String = (0..ANNOTATIONS)
            .map(|index| format!("{} 0 R ", index + 6))
            .collect();
        let states: String = (0..STATES)
            .map(|index| format!("/s{index} {state} "))
            .collect();
        let mut objects = vec![
            obj("<< /Type /Catalog /Pages 2 0 R >>"),
            obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj(&format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Annots [{annots}] >>"
            )),
            obj(&format!("<< {states} >>")),
            stream(FORM, "0 g"),
        ];
        for _ in 0..ANNOTATIONS {
            objects.push(obj(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /AS /s0 /AP << /N 4 0 R >> >>",
            ));
        }
        pdf(&objects)
    };
    let walk = u64::try_from(ANNOTATIONS * STATES).unwrap();
    // A reference to no object, and to a stream: each state is paid once.
    for state in ["9999 0 R", "5 0 R"] {
        let (steps, pass) = spent(file(state), u64::MAX);
        assert!(pass.cut.is_empty(), "{state}: {:?}", pass.cut);
        assert!((walk..2 * walk).contains(&steps), "{state}: {steps}");
    }
    let (_, pass) = spent(file("9999 0 R"), walk / 2);
    let reasons: Vec<&str> = pass.cut.iter().map(|(_, reason, _)| &**reason).collect();
    assert!(
        reasons.contains(&"annotations: over the step cap"),
        "{reasons:?}"
    );
}

/// What a dictionary of states leads to is held once for the annotations that name it, by `/N` or by
/// `/AP`, and each of them still pays a step a state. Catches a list of all the states held for every
/// annotation.
#[test]
fn the_states_of_one_dictionary_are_held_once() {
    // The last leads to no object and is paid as the others.
    let states = "<< /a 7 0 R /b 7 0 R /c 99 0 R >>";
    let square = "/Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4";
    for (appearance, shared) in [
        ("/AP << /N 6 0 R >>", states.to_owned()),
        ("/AP 6 0 R", format!("<< /N {states} >>")),
    ] {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Annots [4 0 R 5 0 R] >>";
        let bytes = pdf(&[
            obj("<< /Type /Catalog /Pages 2 0 R >>"),
            obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj(page),
            obj(&format!("<< {square} {appearance} >>")),
            obj(&format!("<< {square} {appearance} /OC 8 0 R >>")),
            obj(&shared),
            stream(FORM, "0 g"),
            obj("<< /Type /OCG /Name (x) >>"),
        ]);
        let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let read = |mut budget: u64| {
            let mut meter = Meter {
                budget: &mut budget,
                work: &mut Work::new(1 << 20),
                cancel: &Cancel::new(),
            };
            annotations(&doc, &page, &mut Known::default(), &mut meter)
        };
        // Two items of three states.
        let found = read(8);
        assert!(found.cut.is_none() && read(7).cut.is_some(), "{appearance}");
        let [first, second] = found.listed.as_slice() else {
            panic!("{appearance}: two annotations");
        };
        assert!(!first.layered && second.layered, "{appearance}");
        let leads = |listing: &Listing| listing.leads.clone().unwrap();
        assert_eq!(leads(first).len(), 2, "{appearance}");
        assert!(Arc::ptr_eq(&leads(first), &leads(second)), "{appearance}");
    }
}

/// Once it is set the reading of `/Annots`, the walk of what an annotation leads to and the
/// second census end. In a check the poll of the page stands before them, so each is called
/// alone.
#[test]
fn a_set_flag_stops_the_walks_of_annotations_and_hidden_text() {
    let page =
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Annots [8 0 R 5 0 R] >>";
    let bytes = pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(page),
        // The interpreter reads the flag at each 4,096th unit of its work: four for an operator.
        stream("", &"q Q ".repeat(600)),
        obj(
            "<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /AS /a \
             /AP << /N << /a 6 0 R /b 7 0 R >> >> >>",
        ),
        stream(FORM, "0 g"),
        stream(FORM, "1 g"),
        // No state: only the poll of the item stops before it.
        obj("<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 >>"),
    ]);
    let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let read = |cancel: &Cancel| {
        let mut meter = Meter {
            budget: &mut 1_000,
            work: &mut Work::new(1 << 20),
            cancel,
        };
        annotations(&doc, &page, &mut Known::default(), &mut meter).listed
    };
    let walked = |cancel: &Cancel| {
        let mut pass = Pass::default();
        pass.colors.kept = Kept::up_to(9);
        let mut list = List {
            doc: &doc,
            number: 2,
            page: 1,
            page_resources: page.resources().clone(),
            streams: &mut pass.streams,
            used: &mut pass.used,
            colors: &mut pass.colors,
            pairs: &mut pass.pairs,
            lists: &mut pass.lists,
            leads: &mut pass.leads,
            glyphs: &mut pass.glyphs,
            shared: &mut pass.shared,
            annotations: &pass.known.annotations,
            borrowed: &mut pass.borrowed,
            walked: &mut pass.walked,
            inert: &mut pass.inert,
            walk: Vec::new(),
            over: false,
            fresh: Vec::new(),
        };
        for item in read(&Cancel::new()) {
            let mut meter = Meter {
                budget: &mut 1_000,
                work: &mut Work::new(1 << 20),
                cancel,
            };
            list.annotation(item, &mut meter);
        }
        pass.streams.len()
    };
    let shown = |cancel: &Cancel| {
        let shown = unlayered(&doc, Options::default(), cancel);
        shown.census_measured(&page, &mut NoSink).0.is_ok()
    };
    let unset = Cancel::new();
    let set = Cancel::new();
    set.cancel();
    assert_eq!((read(&unset).len(), read(&set).len()), (2, 0), "/Annots");
    assert_eq!((walked(&unset), walked(&set)), (2, 0), "the states");
    assert_eq!((shown(&unset), shown(&set)), (true, false), "the census");
}

/// A check box that shows `/Off` (object 21, empty), its other state is object 20.
const BUTTON: &str = "<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /Rect [0 0 9 9] /F 4 /AS /Off \
     /AP << /N << /On 20 0 R /Off 21 0 R >> >> >>";

/// Pages of `resources` and the content 4, each with the check box 10 or, on page 2, 11; `on` is the
/// state it does not show; `rest` are the objects from 22 on.
fn buttons(resources: &[&str], contents: &str, on: Vec<u8>, rest: &[Vec<u8>]) -> Vec<u8> {
    let pages: Vec<Vec<u8>> = resources
        .iter()
        .zip([10, 11])
        .map(|(resources, button)| {
            obj(&format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R \
                 /Resources << {resources} >> /Annots [{button} 0 R] >>"
            ))
        })
        .collect();
    let mut objects = vec![obj("null"); 21];
    objects[0] = obj("<< /Type /Catalog /Pages 2 0 R >>");
    objects[1] = obj(if pages.len() == 1 {
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"
    } else {
        "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>"
    });
    objects[3] = stream("", contents);
    for (page, at) in pages.into_iter().zip([2, 4]) {
        objects[at] = page;
    }
    objects[9] = obj(BUTTON);
    objects[10] = obj(BUTTON);
    objects[19] = on;
    objects[20] = stream(&format!("{FORM} /Resources << >>"), "n");
    objects.extend_from_slice(rest);
    pdf(&objects)
}

/// The initial gray counts in a state that is not shown and under a layer that is off; a gray that
/// is shown stays one place.
#[test]
fn the_initial_gray_of_content_not_shown_counts() {
    let gray = stream(&format!("{FORM} /Resources << >>"), "0 0 1 1 re f");
    for number in [1, 2] {
        let pass = run_pass(buttons(&[""], "0 0 1 1 re f", gray.clone(), &[]), number);
        assert_eq!(device(&pass, PAGE), [1, 0, 0], "part {number}");
        assert_eq!(
            device(&pass, Target::Object(id(20))),
            [1, 0, 0],
            "part {number}"
        );
    }
    let layers = "/OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >>";
    let file = |contents: &str| {
        pdf(&[
            obj(&format!("<< /Type /Catalog /Pages 2 0 R {layers} >>")),
            obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R \
                 /Resources << /Properties << /L 5 0 R >> >> >>",
            ),
            stream("", contents),
            obj("<< /Type /OCG /Name (l) >>"),
        ])
    };
    let hidden = "/OC /L BDC 0 0 1 1 re f EMC";
    assert_eq!(device(&run_pass(file(hidden), 2), PAGE), [1, 0, 0]);
    let both = format!("0 0 1 1 re f {hidden}");
    assert_eq!(device(&run_pass(file(&both), 2), PAGE), [1, 0, 0]);
}

/// A state that can call no further stream takes one second census in the document; a state whose
/// form takes the resources of the page is judged with those of each page.
#[test]
fn a_state_is_judged_once_unless_the_page_lends_it_resources() {
    let contents = "q Q ".repeat(500);
    let full = Limits::default().ceiling.items;
    let steps = |pages: &[&str], on: Vec<u8>| spent(buttons(pages, &contents, on, &[]), full).0;
    let mark = || {
        stream(
            &format!("{FORM} /Resources << /Font << /H << /Subtype /Type1 >> >> >>"),
            "n",
        )
    };
    let runs = |pages: &[&str]| (steps(pages, mark()) - steps(pages, obj("null"))) / 1_000;
    assert_eq!((runs(&[""]), runs(&["", ""])), (1, 1));

    let gray = "/ColorSpace << /DefaultGray [/CalGray << /WhitePoint [0.95 1 1.09] >>] >>";
    let on = stream(
        &format!("{FORM} /Resources << /XObject << /F 22 0 R >> >>"),
        "/F Do",
    );
    let form = stream(FORM, "0 0 1 1 re f");
    let pass = run_pass(buttons(&[gray, ""], "n", on, &[form]), 2);
    let hit = pass.colors.device[&Target::Object(id(22))].gray;
    assert_eq!((hit.count, hit.page), (1, Some(2)));
}

/// A second census over the budget leaves its page unchecked.
#[test]
fn a_cut_second_census_is_no_pass() {
    let on = stream(&format!("{FORM} /Resources << >>"), &"q Q ".repeat(500));
    let full = Limits::default().ceiling.items;
    let budget = spent(buttons(&[""], "n", obj("null"), &[]), full).0 + 500;
    let (_, alone) = spent(buttons(&[""], "n", obj("null"), &[]), budget);
    assert!(alone.cut.is_empty(), "{:?}", alone.cut);
    let (_, both) = spent(buttons(&[""], "n", on, &[]), budget);
    let engine = |(page, _, cause): &(usize, String, Cause)| (*page, *cause) == (1, Cause::Engine);
    assert!(both.cut.iter().any(engine), "{:?}", both.cut);
}

/// The budget of the check pays for the search for states that are not shown, one stream many times
/// over too; an annotation that is not printed has no search.
#[test]
fn the_search_for_states_is_paid() {
    const ENTRIES: u64 = 2_000;
    let states: String = (0..ENTRIES).map(|at| format!("/s{at} 6 0 R ")).collect();
    let file = |flags: u8| {
        pdf(&[
            obj("<< /Type /Catalog /Pages 2 0 R >>"),
            obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj(&format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Annots \
                 [<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F {flags} /AP << /N 5 0 R >> >>] >>"
            )),
            stream("", "n"),
            obj(&format!("<< {states} >>")),
            stream(&format!("{FORM} /Resources << >>"), "n"),
        ])
    };
    let steps = |flags| spent(file(flags), u64::MAX).0;
    let (printed, not) = (steps(4), steps(0));
    assert!(printed >= not + ENTRIES, "{printed} and {not} steps");
    let (_, short) = spent(file(4), not + ENTRIES / 2);
    let reasons: Vec<&str> = short.cut.iter().map(|(_, reason, _)| &**reason).collect();
    assert_eq!(reasons, ["annotations: over the step cap"]);
}

/// T87: each appearance of a printed annotation counts for the transparency of its page (ISO 19005-2,
/// A.2), one that is not shown too. Page 1 has two transparent states and page 2 the second alone,
/// which went through its only run on page 1. Catches a state not remembered because its page was
/// marked already, and a later page that is not asked. What a layer hides counts in an annotation and
/// not in the content of the page (T83).
#[test]
fn transparency_of_appearances_not_shown_marks_their_pages() {
    let alpha = "/Resources << /ExtGState << /G << /ca 0.5 >> >>";
    let faint = || stream(&format!("{FORM} {alpha} >>"), "/G gs 0 0 1 1 re f");
    let button = |states: &str| {
        obj(&format!(
            "<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /Rect [0 0 9 9] /F 4 /AS /Off \
             /AP << /N << {states} /Off 10 0 R >> >> >>"
        ))
    };
    let page = |button: u8| {
        obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Resources << >> \
             /Annots [{button} 0 R] >>"
        ))
    };
    let states = pdf(&[
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>"),
        page(6),
        stream("", "n"),
        page(7),
        button("/A 8 0 R /B 9 0 R"),
        button("/B 9 0 R"),
        faint(),
        faint(),
        stream(&format!("{FORM} /Resources << >>"), "n"),
    ]);
    assert_eq!(run_pass(states, 2).colors.transparent, [1, 2].into());

    let hidden = |contents: &str, annotation: &str| {
        pdf(&[
            obj("<< /Type /Catalog /Pages 2 0 R \
                 /OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >> >>"),
            obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj(&format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R \
                 {alpha} /Properties << /L 5 0 R >> >> /Annots [{annotation}] >>"
            )),
            stream("", contents),
            obj("<< /Type /OCG /Name (l) >>"),
            faint(),
        ])
    };
    let square = "<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /OC 5 0 R \
                  /AP << /N 6 0 R >> >>";
    let marked = |bytes: Vec<u8>| run_pass(bytes, 2).colors.transparent.contains(&1);
    assert!(marked(hidden("n", square)), "a hidden annotation");
    let content = "/OC /L BDC /G gs 0 0 1 1 re f EMC";
    assert!(!marked(hidden(content, "")), "hidden content of the page");
}

/// A page that sets a colour and calls the forms `/F` and `/G` (objects 7 and 8), which paint in it;
/// 5 and 6 are profiles of three components, `/DefaultRGB` of the page names the first.
fn inherited(contents: &str, forms: [(&str, usize); 2], shared: &str) -> Vec<u8> {
    let form = |(resources, paints): (&str, usize)| {
        stream(
            &format!("{FORM} /Resources {resources}"),
            &"0 0 1 1 re f ".repeat(paints),
        )
    };
    color_page(
        "/ColorSpace << /DefaultRGB [/ICCBased 5 0 R] /CS0 [/ICCBased 6 0 R] >> \
         /XObject << /F 7 0 R /G 8 0 R >>",
        contents,
        &[
            stream("/N 3", "profile"),
            stream("/N 3", "another"),
            form(forms[0]),
            form(forms[1]),
            obj(shared),
        ],
    )
}

/// The paints of one place of the file in one colour of another stream are one record, with the
/// count and the first place of all. Apart stay two streams that share a resource dictionary, and
/// two spaces of one stream, of which one stands for a Device colour.
#[test]
fn equal_paints_are_one_record() {
    let (f, g) = (Target::Object(id(7)), Target::Object(id(8)));
    let place = |pass: &Pass| pass.colors.device[&f].rgb.first;
    let one = run_pass(inherited("1 0 0 rg /F Do", [("<< >>", 1); 2], "null"), 2);
    assert!(place(&one).is_some());

    let bytes = inherited("1 0 0 rg /F Do /G Do", [("9 0 R", 5); 2], "<< >>");
    let pass = run_pass(bytes, 2);
    assert_eq!((device(&pass, f), device(&pass, g)), ([0, 5, 0], [0, 5, 0]));

    for contents in [
        "1 0 0 rg /F Do /CS0 cs 1 0 0 sc /F Do",
        "/CS0 cs 1 0 0 sc /F Do 1 0 0 rg /F Do",
    ] {
        let pass = run_pass(inherited(contents, [("<< >>", 5); 2], "null"), 2);
        assert_eq!(device(&pass, f), [0, 5, 0], "{contents}");
    }

    let default =
        |profile| format!("<< /ColorSpace << /DefaultRGB [/ICCBased {profile} 0 R] >> >>");
    let forms = [default(5), default(6)];
    let forms = [(forms[0].as_str(), 5), (forms[1].as_str(), 5)];
    let pass = run_pass(inherited("1 0 0 rg /F Do /G Do", forms, "null"), 2);
    assert_eq!((device(&pass, f), device(&pass, g)), ([0; 3], [0; 3]));
    for (form, target) in [(7, f), (8, g)] {
        let entry = direct(form, &["Resources", "ColorSpace", "DefaultRGB"]);
        let used = &pass.colors.spread[&(Category::ColorSpace, entry)];
        assert_eq!(used.first.gray, Some((target, 1)));
    }

    tally::reset();
    let bytes = inherited("1 0 0 rg /F Do", [("<< >>", 1_000); 2], "null");
    let pass = run_pass(bytes, 2);
    assert_eq!(device(&pass, f), [0, 1_000, 0]);
    assert_eq!(place(&pass), place(&one));
    assert_eq!(tally::of("pending"), 1);
}

/// The pass of part 2 with the bounds `change` makes of the defaults.
fn run_capped(bytes: Vec<u8>, change: impl Fn(&mut Caps)) -> Pass {
    let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap();
    let limits = Limits::default();
    let mut budget = limits.ceiling.items;
    let mut work = Work::new(usize::try_from(limits.ceiling.decoded).unwrap());
    let mut meter = Meter {
        cancel: &Cancel::new(),
        budget: &mut budget,
        work: &mut work,
    };
    let mut caps = Caps::of(&limits);
    change(&mut caps);
    capped(&doc, &limits, &mut meter, caps)
}

/// The pages cut, each by the step cap as the engine's own bound.
fn over_the_cap(pass: &Pass) -> Vec<usize> {
    let pages = pass.cut.iter().map(|(page, reason, cause)| {
        assert_eq!(*reason, format!("page {page}: over the step cap"));
        assert_eq!(*cause, Cause::Engine);
        *page
    });
    pages.collect()
}

/// The different records of a census are bounded, and past the bound the page is not judged to
/// the end: none is left out in silence.
#[test]
fn records_are_bounded() {
    let forms = 40;
    let names: String = (0..forms)
        .map(|n| format!("/F{n} {} 0 R ", 6 + n))
        .collect();
    let calls: String = (0..forms).map(|n| format!("/F{n} Do ")).collect();
    let mut extra = vec![stream("/N 3", "profile")];
    let form = stream(&format!("{FORM} /Resources << >>"), "0 0 1 1 re f");
    extra.extend(vec![form; forms]);
    let bytes = color_page(
        &format!("/ColorSpace << /DefaultRGB [/ICCBased 5 0 R] >> /XObject << {names} >>"),
        &format!("1 0 0 rg {calls}"),
        &extra,
    );
    let cut = |most| over_the_cap(&run_capped(bytes.clone(), |caps| caps.paints = most));
    assert_eq!((cut(20), cut(forms)), (vec![1], vec![]));
}

/// A page that selects the Type 3 fonts `fonts`, each with the rest of its dictionary, over the
/// `/CharProcs` 5 of `glyphs` streams `contents` (from 6).
fn glyph_fonts(fonts: &[&str], glyphs: usize, contents: &str) -> Vec<u8> {
    let (names, text) = type3(fonts);
    let mut extra = vec![char_procs(6, glyphs)];
    extra.extend((0..glyphs).map(|_| stream("", contents)));
    color_page(&format!("/Font << {names} >>"), &text, &extra)
}

/// The entries of `/Font` and the content that selects each.
fn type3(fonts: &[&str]) -> (String, String) {
    let mut names = String::new();
    let mut text = String::from("BT ");
    for (index, rest) in fonts.iter().enumerate() {
        names.push_str(&format!("/T{index} {} ", type3_dict(rest)));
        text.push_str(&format!("/T{index} 1 Tf "));
    }
    (names, text + "ET")
}

/// A Type 3 font over the `/CharProcs` 5.
fn type3_dict(rest: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] \
         /CharProcs 5 0 R /Encoding << >> /FirstChar 0 /LastChar 0 /Widths [0] {rest} >>"
    )
}

fn char_procs(first: usize, glyphs: usize) -> Vec<u8> {
    let glyph = |index| format!("/g{index} {} 0 R ", first + index);
    obj(&format!(
        "<< {} >>",
        (0..glyphs).map(glyph).collect::<String>()
    ))
}

/// The glyph streams of a `/CharProcs` are found once, whatever fonts name it, and are one lead of
/// each font. Every font stays an owner, and a glyph is read with the resources of each.
#[test]
fn glyphs_are_listed_once() {
    let fonts = ["/Resources << /ExtGState << /G << >> >> >>", ""];
    let pass = run_pass(glyph_fonts(&fonts, 2, "1 0 d0 /G gs 0 g"), 2);
    let font = |index: usize| direct(3, &["Resources", "Font", ["T0", "T1"][index]]);
    for glyph in [6, 7] {
        let listed = &pass.streams[&Target::Object(id(glyph))];
        let owners = [(Owner::Font(font(0)), true), (Owner::Font(font(1)), false)];
        assert_eq!(listed.owners, BTreeMap::from(owners));
        assert!(listed.kinds.any(Kinds::GLYPH));
    }
    let state = direct(
        3,
        &["Resources", "Font", "T0", "Resources", "ExtGState", "G"],
    );
    assert!(pass.used.contains_key(&(Category::ExtGState, state)));

    tally::reset();
    let pass = run_pass(glyph_fonts(&[""; 100], 100, "1 0 d0"), 2);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    assert_eq!(pass.streams[&Target::Object(id(6))].owners.len(), 100);
    assert_eq!((tally::of("leads"), tally::of("glyphs")), (100, 100));
}

/// The products the streams of the list and the used objects make with the fonts and the resource
/// dictionaries are bounded, and past a bound the page is not judged to the end. An owner met again
/// on a later page is no new one, and objects used in Device spaces alone make no entry, so a long
/// sound file reaches neither.
#[test]
fn owners_are_bounded() {
    // The first font of each of 100 glyphs is free, the other 99 are counted.
    let bytes = glyph_fonts(&[""; 100], 100, "1 0 d0");
    let cut = |most| over_the_cap(&run_capped(bytes.clone(), |caps| caps.owners = most));
    assert_eq!((cut(1_000), cut(9_900)), (vec![1], vec![]));

    // A page: its content and 50 glyphs that paint, so each is judged with the page's resources.
    let names = format!("/T0 {} 0 R", 6 + 50);
    let mut extra = vec![char_procs(6, 50)];
    extra.extend((0..50).map(|_| stream("", "1 0 d0 0 g")));
    extra.push(obj(&type3_dict("")));
    let bytes = many_pages(
        3,
        |_| format!("<< /Font << {names} >> >>"),
        "BT /T0 1 Tf ET",
        &extra,
    );
    let owners = run_capped(bytes.clone(), |caps| caps.owners = 1);
    assert!(over_the_cap(&owners).is_empty());
    let pairs = run_capped(bytes, |caps| caps.pairs = 110);
    assert_eq!(over_the_cap(&pairs), [3]);

    // 20 pages that name the 20 images of one `/XObject`.
    let images: String = (0..20).map(|n| format!("/I{n} {} 0 R ", 7 + n)).collect();
    let calls: String = (0..20).map(|n| format!("/I{n} Do ")).collect();
    let mut extra = vec![obj(&format!("<< {images} >>")), stream("/N 3", "profile")];
    let image = "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    extra.extend(vec![stream(image, "0"); 20]);
    for (default, expected) in [("", false), ("/DefaultRGB [/ICCBased 6 0 R]", true)] {
        let resources = format!("<< /XObject 5 0 R /ColorSpace << {default} >> >>");
        let bytes = many_pages(20, |_| resources.clone(), &calls, &extra);
        let pass = run_capped(bytes, |caps| caps.pairs = 110);
        assert_eq!(!over_the_cap(&pass).is_empty(), expected, "{default}");
    }
}
