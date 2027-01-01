//! Limits and bombs of the font facts and judges: no panic, steps within the budget, out
//! of budget `unchecked` (`Engine`).
use super::*;
use crate::checks::fonts::{self as judges, CMAP_BUDGET, PROGRAM_BUDGET};
use crate::tally::testing as tally;

const SANS: &[u8] = include_bytes!("../../../../../ifpdf-font/tests/fixtures/pdfetest-sans.ttf");
const CIDCFF: &[u8] = include_bytes!("../../../../../ifpdf-font/tests/fixtures/cid-fdarray.cff");

const IDENTITY: &str = "/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";

/// Outcome of the font judges on a file: the sink, the program streams decoded, the steps
/// and decoded bytes the judges spent, and the pass.
struct Fonted {
    count: Count,
    reads: u64,
    steps: u64,
    unpacked: usize,
    pass: Pass,
}

impl Fonted {
    /// Findings of the rule with tail `tail`.
    fn found(&self, tail: &str) -> usize {
        self.count
            .found
            .iter()
            .filter(|(rule, _)| rule.ends_with(tail))
            .map(|(_, count)| *count)
            .sum()
    }

    /// Rules `unchecked`, each with its reasons, all of cause `Engine`.
    fn engine_unchecked(&self) -> Vec<(&'static str, String)> {
        assert!(
            self.count
                .causes
                .iter()
                .all(|cause| matches!(cause, Cause::Engine)),
            "{:?}",
            self.count.reasons
        );
        self.count.reasons.clone()
    }
}

/// The pass of part `number` with the full budget, then the font judges with the step
/// budget `budget` (`None`: what the pass left).
fn judge_fonts(bytes: Vec<u8>, number: u8, budget: Option<u64>) -> Fonted {
    judge_fonts_within(bytes, number, budget, None)
}

/// [`judge_fonts`] with the decompression budget `work` for the judges (`None`: what the pass left).
fn judge_fonts_within(
    bytes: Vec<u8>,
    number: u8,
    budget: Option<u64>,
    work: Option<usize>,
) -> Fonted {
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
    if let Some(work) = work {
        cx.work = Work::new(work);
    }
    let (budget, left) = (cx.budget, cx.work.left());
    let reads = judges::run(&mut cx, &pass);
    let (steps, unpacked) = (budget - cx.budget, left - cx.work.left());
    Fonted {
        count,
        reads,
        steps,
        unpacked,
        pass,
    }
}

/// One page with `/Font << resources >>` showing `contents`; `objects` from 5 on.
fn font_file(resources: &str, contents: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut all = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /Font << {resources} >> >> >>"
        )),
        stream("", contents),
    ];
    all.extend(objects);
    pdf(&all)
}

fn descriptor(name: &str, program: &str) -> Vec<u8> {
    obj(&format!(
        "<< /Type /FontDescriptor /FontName /{name} /Flags 32 /FontBBox [0 0 1000 1000] \
         /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 {program} >>"
    ))
}

/// Simple TrueType `PdfeTestSans` with its descriptor `descriptor`.
fn sans_font(descriptor: usize) -> Vec<u8> {
    obj(&format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
         /LastChar 65 /Widths [500] /Encoding /WinAnsiEncoding /FontDescriptor {descriptor} 0 R >>"
    ))
}

const HELVETICA: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";

/// 10⁴ fonts sharing one `FontFile2`, each with its own descriptor and shown once: the
/// program is decoded once.
#[test]
fn one_program_of_many_fonts_is_read_once() {
    let fonts = 10_000usize;
    let mut objects = vec![binary(&format!("/Length1 {}", SANS.len()), SANS)];
    let mut resources = String::new();
    let mut contents = String::from("BT ");
    for index in 0..fonts {
        let font = 6 + 2 * index;
        resources.push_str(&format!("/F{index} {font} 0 R "));
        contents.push_str(&format!("/F{index} 12 Tf (A) Tj "));
        objects.push(sans_font(font + 1));
        objects.push(descriptor("PdfeTestSans", "/FontFile2 5 0 R"));
    }
    contents.push_str("ET");
    let judged = judge_fonts(font_file(&resources, &contents, objects), 2, None);
    assert_eq!(judged.pass.fonts.shown.len(), fonts);
    assert_eq!(judged.reads, 1);
    assert!(judged.count.found.values().all(|count| *count <= fonts));
}

/// 10⁵ font objects, each shown once: the code sets hold at most 8 MiB. The file is
/// opened with a limit of twice as many xref entries (`ifpdf_cos::Limits::entries`).
#[test]
fn code_sets_of_many_fonts_stay_small() {
    let fonts = 100_000usize;
    let mut objects = Vec::with_capacity(fonts);
    let mut resources = String::new();
    let mut contents = String::from("BT ");
    for index in 0..fonts {
        resources.push_str(&format!("/F{index} {} 0 R ", 5 + index));
        contents.push_str(&format!("/F{index} 12 Tf (A) Tj "));
        objects.push(obj(HELVETICA));
    }
    contents.push_str("ET");
    let model = ifpdf_model::Limits {
        entries: 2 * fonts,
        open_items: 4 * ifpdf_model::Limits::default().open_items,
        ..ifpdf_model::Limits::default()
    };
    let doc = Document::open(
        Bytes::from(font_file(&resources, &contents, objects)),
        &model,
    )
    .unwrap();
    let limits = Limits::default();
    let mut budget = limits.ceiling.items;
    let mut work = Work::new(usize::try_from(limits.ceiling.decoded).unwrap());
    let mut meter = Meter {
        cancel: &Cancel::new(),
        budget: &mut budget,
        work: &mut work,
    };
    let pass = pass(&doc, 2, &limits, &mut meter);
    assert!(pass.cut.is_empty(), "{:?}", pass.cut);
    assert_eq!(pass.fonts.shown.len(), fonts);
    assert!(
        pass.fonts.code_bytes <= 8 << 20,
        "{}",
        pass.fonts.code_bytes
    );
}

/// A Flate bomb in `FontFile2` (40 MiB of zeros): the judges and `ifpdf_font` each decode it within
/// [`PROGRAM_BUDGET`], and the check pays for both; the rules of that font are `unchecked`
/// (`Engine`); the other font of the file is judged.
#[test]
fn program_bomb_leaves_its_font_unchecked() {
    let data = ifpdf_cos::testing::zlib(&vec![0u8; 40 << 20]);
    let bytes = font_file(
        "/F1 5 0 R /F2 8 0 R",
        "BT /F1 12 Tf (A) Tj /F2 12 Tf (A) Tj ET",
        vec![
            sans_font(6),
            descriptor("PdfeTestSans", "/FontFile2 7 0 R"),
            binary("/Length1 41943040 /Filter /FlateDecode", &data),
            obj(HELVETICA),
        ],
    );
    let judged = judge_fonts(bytes, 2, None);
    assert!(judged.unpacked <= 2 * PROGRAM_BUDGET, "{}", judged.unpacked);
    let unchecked = judged.engine_unchecked();
    assert!(!unchecked.is_empty());
    for (rule, reason) in &unchecked {
        assert!(
            reason.contains("7 0") || reason.contains("font 5 0 R"),
            "{rule}: {reason}"
        );
    }
    // Helvetica is not embedded (ISO 19005-2, 6.2.11.4.1).
    assert_eq!(judged.found("6.2.11.4.1-1"), 1);
}

/// The programs of a file share what is left of the decompression budget: two that fit are judged
/// and paid for, and of two that do not the second is `unchecked`, not decoded for nothing.
#[test]
fn programs_share_the_budget_of_the_check() {
    let program = |id: u8| {
        // Two programs, not one read once.
        let mut data = SANS.to_vec();
        data.push(id);
        binary(
            &format!("/Length1 {} /Filter /FlateDecode", data.len()),
            &ifpdf_cos::testing::zlib(&data),
        )
    };
    let bytes = font_file(
        "/F1 5 0 R /F2 8 0 R",
        "BT /F1 12 Tf (A) Tj /F2 12 Tf (A) Tj ET",
        vec![
            sans_font(6),
            descriptor("PdfeTestSans", "/FontFile2 7 0 R"),
            program(1),
            sans_font(9),
            descriptor("PdfeTestSans", "/FontFile2 10 0 R"),
            program(2),
        ],
    );
    let whole = judge_fonts(bytes.clone(), 2, None);
    assert!(whole.engine_unchecked().is_empty());
    // The judges read each program and `ifpdf_font` reads it again.
    assert!(whole.unpacked >= 4 * SANS.len(), "{}", whole.unpacked);
    let small = whole.unpacked * 5 / 8;
    let judged = judge_fonts_within(bytes, 2, None, Some(small));
    assert!(judged.unpacked <= small);
    assert!(!judged.engine_unchecked().is_empty());
}

/// An sfnt with 65 535 table records (the most `numTables` holds), none of them read:
/// the records are charged once, the judges end within the budget.
#[test]
fn sfnt_table_bomb_ends() {
    let records = usize::from(u16::MAX);
    let mut program = vec![0, 1, 0, 0, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0];
    for _ in 0..records {
        program.extend_from_slice(b"zzzz");
        program.extend_from_slice(&[0; 12]);
    }
    let bytes = font_file(
        "/F1 5 0 R",
        "BT /F1 12 Tf (A) Tj ET",
        vec![
            sans_font(6),
            descriptor("PdfeTestSans", "/FontFile2 7 0 R"),
            binary(&format!("/Length1 {}", program.len()), &program),
        ],
    );
    let judged = judge_fonts(bytes, 2, None);
    assert_eq!(judged.reads, 1);
    assert!(judged.steps < 2 * records as u64, "{}", judged.steps);
    judged.engine_unchecked();
}

/// A Type 1 program whose eexec section is noise: `CharSet` is `unchecked` (`Engine`),
/// glyph names are not read from it.
#[test]
fn broken_eexec_leaves_char_set_unchecked() {
    let clear =
        b"%!PS-AdobeFont-1.0: PdfeBroken 001\n/FontName /PdfeBroken def\ncurrentfile eexec\n";
    let noise: Vec<u8> = (0..512u32).map(|n| (n * 97 % 251) as u8).collect();
    let mut program = clear.to_vec();
    program.extend_from_slice(&noise);
    let bytes = font_file(
        "/F1 5 0 R",
        "BT /F1 12 Tf (A) Tj ET",
        vec![
            obj(
                "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+PdfeBroken /FirstChar 65 \
                 /LastChar 65 /Widths [500] /FontDescriptor 6 0 R >>",
            ),
            descriptor("ABCDEF+PdfeBroken", "/FontFile 7 0 R /CharSet (/A)"),
            binary(
                &format!(
                    "/Length1 {} /Length2 {} /Length3 0",
                    clear.len(),
                    noise.len()
                ),
                &program,
            ),
        ],
    );
    let judged = judge_fonts(bytes, 2, None);
    let unchecked = judged.engine_unchecked();
    assert!(
        unchecked
            .iter()
            .any(|(rule, _)| rule.ends_with("6.2.11.4.2-1")),
        "{unchecked:?}"
    );
    assert_eq!(judged.found("6.2.11.4.2-1"), 0);
}

/// Type0 of a CID-keyed CFF (font 5, CIDFont 6, descriptor 7, `FontFile3` 8, `CIDSet` 9)
/// of `program`, CIDs 1 and 2 shown.
fn cid_cff(program: &[u8]) -> Vec<u8> {
    cid_cff_showing(program, "00010002", "/DW 1000")
}

/// [`cid_cff`] showing the hex codes `text`, with `widths` in the CIDFont.
fn cid_cff_showing(program: &[u8], text: &str, widths: &str) -> Vec<u8> {
    let name = "ABCDEF+PdfeCidCff";
    font_file(
        "/F1 5 0 R",
        &format!("BT /F1 12 Tf <{text}> Tj ET"),
        vec![
            obj(&format!(
                "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H \
                 /DescendantFonts [6 0 R] >>"
            )),
            obj(&format!(
                "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /{name} {IDENTITY} \
                 /FontDescriptor 7 0 R {widths} >>"
            )),
            descriptor(name, "/FontFile3 8 0 R /CIDSet 9 0 R"),
            binary("/Subtype /CIDFontType0C", program),
            binary("", &[0xFF; 8192]),
        ],
    )
}

/// A CID-keyed CFF whose Top DICT `charset` offset points past the data: no CID is read,
/// `CIDSet` is `unchecked` (`Engine`), not judged against an empty set.
#[test]
fn cff_charset_past_the_data_leaves_cid_set_unchecked() {
    // The fixture's Top DICT holds `charset` (operator 15) as a five-byte integer at
    // bytes 53–57 (measured with a CFF dump).
    let mut program = CIDCFF.to_vec();
    assert_eq!(program[53], 29);
    assert_eq!(u32::from_be_bytes(program[54..58].try_into().unwrap()), 146);
    assert_eq!(program[58], 15);
    let past = u32::try_from(program.len()).unwrap() + 1000;
    program[54..58].copy_from_slice(&past.to_be_bytes());
    let judged = judge_fonts(cid_cff(&program), 2, None);
    let unchecked = judged.engine_unchecked();
    assert!(
        unchecked
            .iter()
            .any(|(rule, reason)| rule.ends_with("6.2.11.4.2-2") && reason.contains("no CID")),
        "{unchecked:?}"
    );
    // The intact program: its CIDs are read and judged.
    let intact = judge_fonts(cid_cff(CIDCFF), 2, None);
    assert!(
        intact
            .count
            .reasons
            .iter()
            .all(|(rule, _)| !rule.ends_with("6.2.11.4.2-2")),
        "{:?}",
        intact.count.reasons
    );
}

/// An embedded CMap stream named `name` using the CMap `uses`, with `body` entries.
fn cmap_stream(name: &str, uses: &str, body: &[u8]) -> Vec<u8> {
    let mut program = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n{uses}\
         /CMapName /{name} def\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n"
    )
    .into_bytes();
    program.extend_from_slice(body);
    program.extend_from_slice(b"endcmap CMapName currentdict /CMap defineresource pop end end\n");
    let data = ifpdf_cos::testing::zlib(&program);
    binary(
        &format!(
            "/Type /CMap /CMapName /{name} {IDENTITY} /WMode 0 /Filter /FlateDecode {}",
            if uses.is_empty() {
                String::new()
            } else {
                "/UseCMap 10 0 R".to_owned()
            }
        ),
        &data,
    )
}

/// Type0 of a non-embedded CIDFont with the embedded CMap 9 (and 10, its `/UseCMap`).
fn cmap_file(objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut all = vec![
        obj(
            "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeCid /Encoding 9 0 R /DescendantFonts [6 0 R] >>",
        ),
        obj(&format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeCid {IDENTITY} \
             /FontDescriptor 7 0 R /CIDToGIDMap /Identity >>"
        )),
        descriptor("PdfeCid", ""),
        obj("null"),
    ];
    all.extend(objects);
    font_file("/F1 5 0 R", "BT /F1 12 Tf <0001> Tj ET", all)
}

/// `usecmap` cycle a → b → a: the judges end; each CMap is read at most once.
#[test]
fn usecmap_cycle_ends() {
    let entry = b"1 begincidrange <0000> <FFFF> 0 endcidrange\n";
    let bytes = cmap_file(vec![
        cmap_stream("PdfeA", "/PdfeB usecmap\n", entry),
        // The `/UseCMap` of b names a.
        {
            let mut b = cmap_stream("PdfeB", "/PdfeA usecmap\n", entry);
            let at = b
                .windows(10)
                .position(|window| window == b"/UseCMap 1")
                .unwrap();
            b[at..at + 15].copy_from_slice(b"/UseCMap 9 0 R ");
            b
        },
    ]);
    let judged = judge_fonts(bytes, 2, None);
    assert_eq!(judged.count.unchecked, 0, "{:?}", judged.count.reasons);
}

/// 10⁶ `cidrange` entries: past [`CMAP_BUDGET`] when decoded — the CMap rules
/// `unchecked` (`Engine`) within the budget; 10⁵ entries over a step budget of 5 × 10⁴ —
/// `unchecked` (`Engine`) too.
#[test]
fn cidrange_bomb_is_unchecked() {
    let file = |entries: usize| {
        let mut body = format!("{entries} begincidrange\n").into_bytes();
        for _ in 0..entries {
            body.extend_from_slice(b"<0000> <0000> 0\n");
        }
        body.extend_from_slice(b"endcidrange\n");
        cmap_file(vec![cmap_stream("PdfeA", "", &body)])
    };
    let judged = judge_fonts(file(1_000_000), 2, None);
    assert!(judged.unpacked <= CMAP_BUDGET, "{}", judged.unpacked);
    let unchecked = judged.engine_unchecked();
    assert!(
        unchecked
            .iter()
            .any(|(rule, _)| rule.ends_with("6.2.11.3.3-2")),
        "{unchecked:?}"
    );
    let judged = judge_fonts(file(100_000), 2, Some(50_000));
    let unchecked = judged.engine_unchecked();
    assert!(
        unchecked
            .iter()
            .any(|(rule, _)| rule.ends_with("6.2.11.3.3-2")),
        "{unchecked:?}"
    );
}

/// `shows` glyph shows of one font in Tj strings of 1 000 glyphs.
fn many_shows(shows: usize) -> Vec<u8> {
    let show = format!("({}) Tj ", "A".repeat(1000));
    let contents = format!("BT /F1 12 Tf {}ET", show.repeat(shows / 1000));
    font_file("/F1 5 0 R", &contents, vec![obj(HELVETICA)])
}

/// 10⁶ glyph shows of one font: the pass works linearly (ten times the shows — at most
/// ten times the steps), the judges the same as for 10⁵ (they judge codes, not shows).
#[test]
fn many_shows_of_one_font_are_linear() {
    let (few, few_pass) = spent(many_shows(100_000), u64::MAX);
    let (many, many_pass) = spent(many_shows(1_000_000), u64::MAX);
    assert!(many <= 10 * few, "{few} {many}");
    let count = |pass: &Pass| pass.fonts.shown[&Key::Object(id(5))].count;
    assert_eq!(count(&few_pass), 100_000);
    assert_eq!(count(&many_pass), 1_000_000);
    let few = judge_fonts(many_shows(100_000), 2, None);
    let many = judge_fonts(many_shows(1_000_000), 2, None);
    assert_eq!(few.steps, many.steps);
    assert_eq!(few.count.found, many.count.found);
}

/// Two visible glyphs and one of a hidden form, in one font: the codes of both are met, the count
/// is that of the visible text. Catches the second census counting it again.
#[test]
fn visible_text_is_counted_once() {
    let form = format!("{FORM} /OC 6 0 R /Resources << /Font << /F1 5 0 R >> >>");
    let file = pdf(&[
        obj(
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [6 0 R] \
             /D << /Name (d) /Order [6 0 R] /OFF [6 0 R] >> >> >>",
        ),
        obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> /XObject << /X 7 0 R >> >> >>",
        ),
        stream("", "BT /F1 9 Tf (ab) Tj ET /X Do"),
        obj(HELVETICA),
        obj("<< /Type /OCG /Name (l) >>"),
        stream(&form, "BT /F1 9 Tf (c) Tj ET"),
    ]);
    let pass = run_pass(file, 2);
    let shown = &pass.fonts.shown[&Key::Object(id(5))];
    let codes = b"abc".map(u32::from).to_vec();
    assert_eq!((shown.drawn.sorted(), shown.count), (codes, 2));
}

/// A Type0 font showing all 65 536 two-byte codes: the code set is the 2¹⁶-bit set
/// (8 KiB), every rule has at most one finding for the font.
#[test]
fn every_two_byte_code_of_a_type0_font() {
    let mut contents = String::from("BT /F1 12 Tf ");
    for chunk in (0..=u16::MAX).collect::<Vec<_>>().chunks(1024) {
        let hex: String = chunk.iter().map(|code| format!("{code:04X}")).collect();
        contents.push_str(&format!("<{hex}> Tj "));
    }
    contents.push_str("ET");
    let name = "PdfeTestSans";
    let bytes = font_file(
        "/F1 5 0 R",
        &contents,
        vec![
            obj(&format!(
                "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H \
                 /DescendantFonts [6 0 R] >>"
            )),
            obj(&format!(
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} {IDENTITY} \
                 /FontDescriptor 7 0 R /CIDToGIDMap /Identity /DW 1000 >>"
            )),
            descriptor(name, "/FontFile2 8 0 R"),
            binary(&format!("/Length1 {}", SANS.len()), SANS),
        ],
    );
    let judged = judge_fonts(bytes, 2, None);
    let shown = &judged.pass.fonts.shown[&Key::Object(id(5))];
    assert_eq!(
        shown.drawn.sorted(),
        (0..=u32::from(u16::MAX)).collect::<Vec<_>>()
    );
    assert_eq!(shown.drawn.bytes(), (1 << 16) / 8);
    assert_eq!(judged.pass.fonts.code_bytes, (1 << 16) / 8);
    assert!(
        judged.count.found.values().all(|count| *count <= 1),
        "{:?}",
        judged.count.found
    );
}

/// The fixture with a `FontMatrix` (`matrix`: six DICT operands) in front of each of its
/// two Font DICTs. Its `FDArray` INDEX at 8945 (two DICTs of 15 bytes) is followed only by
/// the Private DICTs, whose offsets move by the bytes added (CFF dump).
///
fn with_fd_matrix(matrix: &[u8]) -> Vec<u8> {
    const FDARRAY: usize = 8945;
    let old = &CIDCFF[FDARRAY..];
    assert_eq!(&old[..6], &[0, 2, 1, 1, 16, 31]);
    let grow = i32::try_from(2 * (matrix.len() + 2)).unwrap();
    let mut program = CIDCFF[..FDARRAY].to_vec();
    let mut fds = Vec::new();
    for fd in [&old[6..21], &old[21..36]] {
        // `29 <size> 29 <offset> 18`: the Private offset is the second int32.
        assert_eq!((fd[0], fd[5], fd[10]), (29, 29, 18));
        let offset = i32::from_be_bytes(fd[6..10].try_into().unwrap()) + grow;
        let mut with = matrix.to_vec();
        with.extend([12, 7]);
        with.extend_from_slice(&fd[..6]);
        with.extend(offset.to_be_bytes());
        with.extend_from_slice(&fd[10..]);
        fds.push(with);
    }
    let len = u8::try_from(fds[0].len()).unwrap();
    program.extend([0, 2, 1, 1, 1 + len, 1 + 2 * len]);
    for fd in &fds {
        program.extend_from_slice(fd);
    }
    program.extend_from_slice(&old[36..]);
    program
}

/// `[r 0 0 r 0 0]` as DICT operands, `r` a real of the nibbles `real` (CFF specification,
/// Table 5).
fn matrix_of(real: &[u8]) -> Vec<u8> {
    let mut matrix = Vec::new();
    for _ in 0..2 {
        matrix.push(30);
        matrix.extend_from_slice(real);
        matrix.extend([139, 139]);
    }
    matrix
}

/// A CID-keyed CFF without a Top DICT `FontMatrix` and with a Font DICT `FontMatrix` of
/// 0.00099999993 is judged by its advances × that matrix: with the true `/W` nothing is found or
/// left `unchecked`, with another one the width rule fails. The widths are those of `space` and `A`
/// (CID = GID of Liberation Sans, metric-compatible with Helvetica: 278 and 667 in its AFM).
///
#[test]
fn fd_matrix_alone_widths_are_judged() {
    let corpus = with_fd_matrix(&matrix_of(&[0x0a, 0x00, 0x09, 0x99, 0x99, 0x99, 0x3f]));
    for (number, rule) in [(1, "6.3.6-1"), (2, "6.2.11.5-1")] {
        for (widths, found) in [("[278] 36 [667]", 0), ("[278] 36 [670]", 1)] {
            let file = cid_cff_showing(&corpus, "00030024", &format!("/W [3 {widths}]"));
            let judged = judge_fonts(file, number, None);
            assert_eq!(judged.found(rule), found, "{rule} {widths}");
            assert!(
                judged
                    .count
                    .reasons
                    .iter()
                    .all(|(id, _)| !id.ends_with(rule)),
                "{:?}",
                judged.count.reasons
            );
        }
    }
}

/// `fonts` Type 3 fonts (from 8) sharing the encoding 5 with `entries` `/Differences`
/// names after code 65, `/CharProcs` 6 with the glyph `A` (7), each shown once.
fn type3_shared(fonts: usize, entries: usize) -> Vec<u8> {
    let mut differences = String::from("65 /A");
    for entry in 0..entries {
        differences.push_str(&format!(" /g{entry}"));
    }
    let mut objects = vec![
        obj(&format!(
            "<< /Type /Encoding /Differences [{differences}] >>"
        )),
        obj("<< /A 7 0 R >>"),
        stream("", "500 0 d0"),
    ];
    let mut resources = String::new();
    let mut contents = String::from("BT ");
    for index in 0..fonts {
        resources.push_str(&format!("/F{index} {} 0 R ", 8 + index));
        contents.push_str(&format!("/F{index} 12 Tf (A) Tj "));
        objects.push(obj(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs 6 0 R /Encoding 5 0 R \
             /FirstChar 65 /LastChar 65 /Widths [500] >>",
        ));
    }
    contents.push_str("ET");
    font_file(&resources, &contents, objects)
}

/// A `/Differences` shared by 1 000 fonts is parsed once: 10⁴ more entries cost the judges
/// at most twice 10⁴ more steps, not 10⁴ per font. Every font is judged (no finding: `A`
/// has its glyph procedure).
#[test]
fn shared_differences_are_parsed_once() {
    let few = judge_fonts(type3_shared(1000, 0), 2, None);
    let many = judge_fonts(type3_shared(1000, 10_000), 2, None);
    assert_eq!(many.pass.fonts.shown.len(), 1000);
    assert!(many.count.reasons.is_empty(), "{:?}", many.count.reasons);
    assert_eq!(many.found("6.2.11.4.1-2"), 0);
    assert!(
        many.steps - few.steps <= 2 * 10_000,
        "{} {}",
        few.steps,
        many.steps
    );
}

/// A `/Differences` of 5·10⁵ entries over the step budget: the glyph rule is `unchecked`
/// (`Engine`), no finding and no panic; within the budget the same file is judged.
#[test]
fn differences_bomb_is_exhausted() {
    let bytes = type3_shared(1, 500_000);
    let judged = judge_fonts(bytes.clone(), 2, Some(100_000));
    let unchecked = judged.engine_unchecked();
    assert!(
        unchecked
            .iter()
            .any(|(rule, _)| rule.ends_with("6.2.11.4.1-2")),
        "{unchecked:?}"
    );
    assert_eq!(judged.found("6.2.11.4.1-2"), 0);
    assert!(judged.steps <= 100_000);
    let whole = judge_fonts(bytes, 2, None);
    assert!(whole.count.reasons.is_empty(), "{:?}", whole.count.reasons);
}

/// The font of a state the check box does not show is judged as the font of shown text, in every
/// part.
#[test]
fn the_font_of_a_state_not_shown_is_judged() {
    let font = "/Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
                /Encoding /WinAnsiEncoding >> >>";
    let on = |text: &str| stream(&format!("{FORM} /Resources << {font} >>"), text);
    for (number, rule) in [(1, "6.3.4-1"), (2, "6.2.11.4.1-1")] {
        for (text, count) in [("BT /H 9 Tf (a) Tj ET", 1), ("BT /H 9 Tf ET", 0)] {
            let judged = judge_fonts(super::buttons(&[""], "n", on(text), &[]), number, None);
            assert_eq!(judged.found(rule), count, "part {number}: {text}");
        }
    }
}

/// Type0 fonts, `users` of them, with the same `/Encoding`, each shown once.
fn composites(users: usize, encoding: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let each = |text: &dyn Fn(usize) -> String| (0..users).map(text).collect::<String>();
    let fonts = each(&|at| {
        format!(
            "/F{at} << /Type /Font /Subtype /Type0 /BaseFont /PdfeCid /Encoding {encoding} \
             /DescendantFonts [5 0 R] >> "
        )
    });
    let shows = each(&|at| format!("/F{at} 12 Tf <0001> Tj "));
    let mut all = vec![
        obj(&format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeCid {IDENTITY} \
             /FontDescriptor 6 0 R /CIDToGIDMap /Identity >>"
        )),
        descriptor("PdfeCid", ""),
    ];
    all.extend(objects);
    font_file(&fonts, &format!("BT {shows} ET"), all)
}

/// The names a CMap uses are looked up, not searched for, and once for all its fonts; the finding
/// names the same one: that of the dictionary, else the first foreign one of the program.
#[test]
fn usecmap_names_are_looked_up() {
    let program = |names: &[&str], dict: &str| {
        let used: String = names
            .iter()
            .map(|name| format!("/{name} usecmap\n"))
            .collect();
        stream(&format!("/Type /CMap /CMapName /Own {dict}"), &used)
    };
    let named = |names: &[&str], dict: &str| {
        let base = stream("/Type /CMap /CMapName /Base", "");
        let bytes = composites(1, "7 0 R", vec![program(names, dict), base]);
        let report = tally::check(bytes, &crate::parts::A2B, 1_000_000);
        let texts = report.findings.iter().map(|finding| &*finding.text);
        let texts = texts.filter_map(|text| text.split_once("the CMap uses /"));
        let names = texts.filter_map(|(_, name)| name.split_once(','));
        names.map(|(name, _)| name.to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(named(&["One", "GBK-EUC-H", "Two"], ""), ["One"]);
    assert_eq!(named(&["GBK-EUC-H", "Two", "Three"], ""), ["Two"]);
    assert_eq!(named(&["Two"], "/UseCMap /Dict"), ["Dict"]);
    assert!(named(&["Base"], "/UseCMap 8 0 R").is_empty());
    assert_eq!(named(&["Base", "Two"], "/UseCMap 8 0 R"), ["Two"]);
    let many: Vec<String> = (0..2_000).map(|at| format!("N{at}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let bytes = composites(20, "7 0 R", vec![program(&many, "")]);
    tally::check(bytes, &crate::parts::A2B, 1_000_000);
    let steps = tally::of("usecmap");
    assert!((1..=4_000).contains(&steps), "{steps} steps");
}

/// One predefined CMap under many fonts is parsed once.
#[test]
fn a_predefined_cmap_is_parsed_once() {
    let bytes = composites(20, "/GBK-EUC-H", Vec::new());
    tally::check(bytes, &crate::parts::A2B, 1_000_000);
    assert_eq!(tally::of("cmaps"), 1);
}

/// A name of the file does not stand whole in a text of the report.
#[test]
fn long_names_are_cut() {
    let long = "n".repeat(10_000);
    let used = stream("/Type /CMap /CMapName /Own", &format!("/{long} usecmap\n"));
    let space = format!("[/DeviceN [/{long}] /DeviceGray 5 0 R]");
    let tint = obj("<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>");
    let attached = vec![
        obj("<< /Type /Filespec /F (a) /UF (a) /EF << /F 6 0 R >> >>"),
        stream(&format!("/Type /EmbeddedFile /Subtype /{long}"), "a"),
    ];
    // A namespace URI has at most `XMP_NS_LEN` bytes.
    let short = "n".repeat(1_000);
    let property = tally::with_packet(&format!(
        "<rdf:Description rdf:about=\"\" xmlns:ex=\"http://{short}\"><ex:{short}>x</ex:{short}>\
         </rdf:Description>"
    ));
    let part = &crate::parts::A2B;
    let cases = [
        ("usecmap", composites(1, "7 0 R", vec![used]), part),
        ("encoding", composites(1, &format!("/{long}"), vec![]), part),
        (
            "colourant",
            color_page(
                &format!("/ColorSpace << /D {space} >>"),
                "/D cs 0 sc 0 0 1 1 re f",
                &[tint],
            ),
            part,
        ),
        (
            "/Subtype of a file",
            one_page("n", &attached),
            &crate::parts::A3B,
        ),
        ("property", ifpdf_cos::testing::document(&property), part),
    ];
    let mut whole = Vec::new();
    for (name, bytes, part) in cases {
        let report = tally::check(bytes, part, 1_000_000);
        let findings = report.findings.iter().map(|finding| &finding.text);
        let texts = findings.chain(report.unchecked.iter().map(|one| &one.reason));
        let texts: Vec<_> = texts.filter(|text| text.contains("nnnnnnnn")).collect();
        assert!(!texts.is_empty(), "{name}: no text has the name");
        if texts.iter().any(|text| text.len() >= 1_000) {
            whole.push(name);
        }
    }
    let (_, converted) = tally::convert(&property, part, crate::Policy::Remove);
    let notes = tally::notes(&converted, crate::convert::REMOVED);
    let notes: Vec<_> = notes
        .iter()
        .filter(|text| text.contains("nnnnnnnn"))
        .collect();
    assert!(!notes.is_empty(), "removed property: no note has the name");
    if notes.iter().any(|text| text.len() >= 1_000) {
        whole.push("removed property");
    }
    // The report shows the first refusal of a page, which is another one: the pass itself is asked.
    let looped = color_page(
        &format!("/XObject << /{long} 5 0 R >>"),
        &format!("/{long} Do"),
        &[obj("5 0 R")],
    );
    let pass = run_pass(looped, 2);
    let stops = pass
        .lexis
        .values()
        .filter_map(|one| one.unresolved.as_ref());
    let reasons: Vec<_> = stops.map(|stop| &stop.reason).collect();
    assert!(!reasons.is_empty(), "resource: no refusal");
    assert!(reasons.iter().all(|reason| reason.contains("nnnnnnnn")));
    if reasons.iter().any(|reason| reason.len() >= 1_000) {
        whole.push("resource");
    }
    assert!(whole.is_empty(), "{whole:?}");
}

/// The process colours many NChannel spaces share are read once, and paid for; each space is judged
/// by its own.
#[test]
fn components_are_read_once() {
    let tint = || obj("<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>");
    let space = |name: &str, components: &str, more: &str| {
        format!(
            "[/DeviceN [/{name}] /DeviceGray 5 0 R << /Subtype /NChannel \
             /Process << /ColorSpace /DeviceGray /Components {components} >> {more} >>]"
        )
    };
    let missing = |spaces: &str, objects: &[Vec<u8>]| {
        let uses = ["A", "B"].map(|name| format!("/{name} cs 0 sc 0 0 1 1 re f "));
        let bytes = color_page(
            &format!("/ColorSpace << {spaces} >>"),
            &uses.concat(),
            objects,
        );
        let report = tally::check(bytes, &crate::parts::A2B, 1_000_000);
        let texts = report.findings.iter().map(|finding| &*finding.text);
        let texts = texts.filter(|text| text.contains("is not in /Colorants"));
        texts.map(str::to_owned).collect::<Vec<_>>()
    };
    // Two direct spaces with process colours of their own in one object.
    let (own, other) = (space("X", "[/X]", ""), space("X", "[/Y]", ""));
    for (a, b, found) in [
        (&own, &own, 0),
        (&own, &other, 1),
        (&other, &own, 1),
        (&other, &other, 1),
    ] {
        let found_here = missing(&format!("/A {a} /B {b}"), &[tint()]);
        assert_eq!(found_here.is_empty(), found == 0, "{a} {b}: {found_here:?}");
    }
    // A direct one inside the attributes of an indirect one.
    let inner = space("Y", "[/Y]", "");
    let outer = space("X", "[/X]", &format!("/Colorants << /S {inner} >>"));
    assert!(missing("/A 6 0 R /B 6 0 R", &[tint(), obj(&outer)]).is_empty());
    let users = 300;
    let names: String = (0..1_000).map(|at| format!("/P{at} ")).collect();
    let mut objects = vec![tint(), obj(&format!("[{names}]"))];
    objects.extend((0..users).map(|_| obj(&space("P999", "6 0 R", ""))));
    let list: String = (0..users)
        .map(|at| format!("/S{at} {} 0 R ", 7 + at))
        .collect();
    let uses: String = (0..users)
        .map(|at| format!("/S{at} cs 0 sc 0 0 1 1 re f "))
        .collect();
    let bytes = color_page(&format!("/ColorSpace << {list} >>"), &uses, &objects);
    tally::reset();
    let judged = judge_color(bytes, 2, None);
    assert_eq!(judged.found("6.2.4.4-1"), 0);
    assert_eq!(tally::of("components"), 1_000);
    assert!(judged.steps >= 1_000, "{} steps paid", judged.steps);
}

/// A long name in the process colours of many NChannel spaces is held once, and names of different
/// text are paid for by their length.
#[test]
fn long_components_are_held_once() {
    let tint = obj("<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>");
    let (users, length) = (50, 100_000);
    let mut over = Vec::new();
    for (case, distinct, items, most) in [
        ("one name", 1, 1_000_000, length + 1),
        ("a name each", users, 50_000, 64 * 50_000),
    ] {
        let mut objects = vec![tint.clone()];
        objects.extend((0..users).map(|at| {
            let name = 6 + users + at % distinct;
            obj(&format!(
                "[/DeviceN [/X] /DeviceGray 5 0 R << /Subtype /NChannel /Process \
                 << /ColorSpace /DeviceGray /Components [/X {name} 0 R {name} 0 R] >> >>]"
            ))
        }));
        objects.extend((0..distinct).map(|at| obj(&format!("/{}{at:02}", "n".repeat(length - 2)))));
        let list: String = (0..users)
            .map(|at| format!("/S{at} {} 0 R ", 6 + at))
            .collect();
        let uses: String = (0..users)
            .map(|at| format!("/S{at} cs 0 sc 0 0 1 1 re f "))
            .collect();
        let bytes = color_page(&format!("/ColorSpace << {list} >>"), &uses, &objects);
        let report = tally::check(bytes, &crate::parts::A2B, items);
        let held = tally::of("component bytes");
        if !(length..=most).contains(&held) {
            over.push(format!("{case}: {held} bytes"));
        }
        let texts = report.findings.iter().map(|finding| &*finding.text);
        let texts = texts.filter(|text| text.contains("is not in /Colorants"));
        assert_eq!(texts.count(), 0, "{case}");
    }
    assert!(over.is_empty(), "{over:?}");
}
