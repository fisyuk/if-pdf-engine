//! The tests of `page_text`, on PDF bytes built here.
use std::collections::BTreeMap;

use ifpdf_model::{Bytes, Document, Warning};
use ifpdf_text::{
    Error, HeightFrom, LayerChoice, Options, PageText, Place, Run, Tiling, page_text,
};

const HELVETICA: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";

fn fixture(name: &str) -> Vec<u8> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../ifpdf-font/tests/fixtures/");
    std::fs::read(format!("{folder}{name}")).expect("fixture")
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A document of one page: 1 the catalog, 2 the pages, 3 the page, 4 its content, then `rest`
/// from 10.
fn file(catalog: &str, page: &str, content: &str, rest: &[Vec<u8>]) -> Document {
    let mut objects = vec![
        (
            1,
            format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        ),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes(),
        ),
        (4, stream("", content.as_bytes())),
    ];
    objects.extend((10..).zip(rest.iter().cloned()));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut table = String::from("xref\n0 1\n0000000000 65535 f \n");
    for (number, body) in &objects {
        table.push_str(&format!("{number} 1\n{:010} 00000 n \n", out.len()));
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let at = out.len();
    let size = 10 + rest.len();
    out.extend_from_slice(
        format!("{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n")
            .as_bytes(),
    );
    Document::open(Bytes::from(out), &ifpdf_model::Limits::default()).expect("a document")
}

fn text_with(doc: &Document, options: &Options) -> Result<PageText, Error> {
    let page = doc.page(1).expect("page 1").expect("page");
    page_text(doc, &page, options)
}

fn text(doc: &Document) -> PageText {
    text_with(doc, &Options::default()).expect("a list")
}

/// A page with Helvetica as `/F`.
fn simple(attributes: &str, content: &str, rest: &[Vec<u8>]) -> Document {
    let page = format!(
        "/MediaBox [0 0 300 300] /Resources << /Font << /F {HELVETICA} >> \
         /XObject << /X 10 0 R >> >> {attributes}"
    );
    file("", &page, content, rest)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// T1: size, direction and mirroring by the matrices, the numbers by hand (ISO 32000-2, 9.4.4).
/// `txtwrite` takes its size by the gs rule, so its tests hold other numbers.
#[test]
fn sizes_and_angles_by_the_matrices() {
    let slanted = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Matrix [1 0 0.2 1 0 0] \
             /Resources << /Font << /F {HELVETICA} >> >>"
        ),
        b"BT /F 10 Tf 80 Tz 3 Ts 10 10 Td (H) Tj ET",
    );
    let doc = simple(
        "",
        "q 2 0 0 1 0 0 cm /X Do Q \
         q 0 1 -1 0 100 100 cm BT /F 10 Tf (H) Tj ET Q \
         BT /F 10 Tf -1 0 0 1 100 150 Tm (H) Tj ET \
         BT /F -10 Tf 100 200 Td (H) Tj ET \
         BT /F 10 Tf 1 0 0 0 100 250 Tm (H) Tj ET",
        &[slanted],
    );
    let turned = simple(
        "/UserUnit 2 /Rotate 90",
        "BT /F 10 Tf 9 9 Td (H) Tj ET",
        &[],
    );
    let runs: Vec<Run> = [text(&doc).runs, text(&turned).runs].concat();
    // Height, width, angle, mirrored, a box.
    let expected = [
        (10.0, 16.0, 0.0, false, true),
        (10.0, 10.0, 90.0, false, true),
        (10.0, 10.0, 180.0, true, true),
        (10.0, 10.0, 180.0, false, true),
        (0.0, 10.0, 0.0, false, false),
        (20.0, 20.0, -90.0, false, true),
    ];
    assert_eq!(runs.len(), expected.len());
    for (row, (run, (height, width, angle, mirrored, boxed))) in
        runs.iter().zip(expected).enumerate()
    {
        assert!(close(run.size.height, height), "row {row}: {:?}", run.size);
        assert!(close(run.size.width, width), "row {row}: {:?}", run.size);
        assert!(close(run.angle, angle), "row {row}: {}", run.angle);
        assert_eq!(run.mirrored, mirrored, "row {row}");
        assert_eq!(run.glyphs[0].quad.is_some(), boxed, "row {row}");
    }
}

/// The sides left, bottom, right, top of the box of the only glyph of `doc` and of its ink, in
/// pixels of a render at 576 ppi, the y axis down.
fn box_and_ink(doc: &Document) -> [[f64; 4]; 2] {
    let page = doc.page(1).expect("page 1").expect("page");
    let options = ifpdf_render::Options::new(576);
    let [a, b, c, d, e, f] = ifpdf_render::geometry(&page, &options)
        .expect("geometry")
        .value
        .device;
    let runs = text(doc).runs;
    assert_eq!((runs.len(), runs[0].glyphs.len()), (1, 1));
    let sides = |points: &mut dyn Iterator<Item = [f64; 2]>| {
        points.fold(
            [f64::MAX, f64::MIN, f64::MIN, f64::MAX],
            |[left, bottom, right, top], [x, y]| {
                [left.min(x), bottom.max(y), right.max(x), top.min(y)]
            },
        )
    };
    let quad = runs[0].glyphs[0].quad.expect("a box");
    let boxed = sides(
        &mut quad
            .iter()
            .map(|[x, y]| [a * x + c * y + e, b * x + d * y + f]),
    );
    let plates = ifpdf_render::render(doc, &page, &options)
        .expect("render")
        .plates;
    let width = plates.width as usize;
    let mut pixels = Vec::new();
    for plane in &plates.planes {
        let ifpdf_render::Samples::U8(samples) = &plane.samples else {
            panic!("8 bit plates");
        };
        for at in (0..samples.len()).filter(|at| samples[*at] != 0) {
            let (x, y) = ((at % width) as f64, (at / width) as f64);
            pixels.extend([[x, y], [x + 1.0, y + 1.0]]);
        }
    }
    [boxed, sides(&mut pixels.into_iter())]
}

/// T2: the box of a glyph is the extent of its ink. One letter a page: a neighbour's ink would
/// enter the window.
#[test]
fn a_box_is_the_drawn_outline() {
    // The extrema of the curves of a slanted S are not at control points.
    let slanted = stream(
        "/Type /XObject /Subtype /Form /BBox [-60 -60 120 120] /Matrix [1 0 0.5 1 0 0] \
         /Resources << /Font << /F 11 0 R >> >>",
        b"BT /F 40 Tf 8 14 Td (S) Tj ET",
    );
    let font = b"<< /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 83 \
        /LastChar 83 /Widths [667] /Encoding /WinAnsiEncoding /FontDescriptor << \
        /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 /FontFile2 12 0 R >> >>";
    let small = "/MediaBox [0 0 60 60]";
    let slanted = file(
        "",
        &format!("{small} /Resources << /XObject << /X 10 0 R >> >>"),
        "/X Do",
        &[
            slanted,
            font.to_vec(),
            stream("", &fixture("pdfetest-sans.ttf")),
        ],
    );
    // The position vector moves the glyph from the pen; `/ToUnicode` names another letter than
    // the CID, and the substitute follows it.
    let vertical = file(
        "",
        &format!("{small} /Resources << /Font << /F 10 0 R >> >>"),
        "BT /F 40 Tf 30 50 Td <0022> Tj ET",
        &[
            b"<< /Type /Font /Subtype /Type0 /BaseFont /Gothic /Encoding /Identity-V \
              /ToUnicode 11 0 R /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 \
              /BaseFont /Gothic /DW 1000 /CIDSystemInfo << /Registry (Adobe) \
              /Ordering (Identity) /Supplement 0 >> >>] >>"
                .to_vec(),
            stream(
                "",
                to_unicode("1 beginbfchar <0022> <0057> endbfchar", 2).as_bytes(),
            ),
        ],
    );
    for (what, doc) in [("slanted", slanted), ("vertical", vertical)] {
        let [boxed, ink] = box_and_ink(&doc);
        for (side, (a, b)) in boxed.iter().zip(ink).enumerate() {
            assert!(
                (a - b).abs() <= 2.0,
                "{what}, side {side}: {boxed:?}, ink {ink:?}"
            );
        }
    }
}

/// "Hy" of a `FreeText` without `/AP` at 97 pt under `Tz` 400, wider than the render fills a glyph,
/// stands where the same text of the page content does, the height of "Hy" below the top line
/// (398).
#[test]
fn a_wide_own_text_stands_by_its_height() {
    let quads = |annot: &str, content: &str| {
        let page =
            format!("/MediaBox [0 0 900 400] /Resources << /Font << /F {HELVETICA} >> >> {annot}");
        let runs = text(&file("", &page, content, &[])).runs;
        assert_eq!(runs.len(), 1, "{annot}");
        let quads = runs[0]
            .glyphs
            .iter()
            .map(|glyph| glyph.quad.expect("a box"));
        quads.flatten().collect::<Vec<_>>()
    };
    let da = "/F 97 Tf 400 Tz";
    let page = |y: f64| quads("", &format!("BT {da} 2 {y} Td (Hy) Tj ET"));
    let ys = page(0.0).into_iter().map(|[_, y]| y);
    let (low, high) = ys.fold((f64::MAX, f64::MIN), |(a, b), y| (a.min(y), b.max(y)));
    let own = quads(
        &format!(
            "/Annots [<< /Type /Annot /Subtype /FreeText /Rect [0 0 900 400] /F 4 /DA ({da}) \
             /Contents (Hy) /Border [0 0 0] >>]"
        ),
        "",
    );
    // `marks` rounds each edge to a pixel of 720 ppi.
    for (own, twin) in own.iter().zip(page(398.0 - (high - low))) {
        let near = (own[0] - twin[0]).abs() < 0.11 && (own[1] - twin[1]).abs() < 0.11;
        assert!(near, "{own:?}, {twin:?}");
    }
}

/// A `/ToUnicode` CMap with the entries `body` for codes of `len` bytes.
fn to_unicode(body: &str, len: usize) -> String {
    let (low, high) = ("00".repeat(len), "FF".repeat(len));
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /T def \
         /CMapType 2 def 1 begincodespacerange <{low}> <{high}> endcodespacerange {body} \
         endcmap CMapName currentdict /CMap defineresource pop end end"
    )
}

/// The heights of the first run of a page that shows `string` at 20 pt in the font object 10.
fn heights(string: &str, rest: &[Vec<u8>]) -> (Run, [Option<(HeightFrom, f64)>; 2]) {
    let doc = file(
        "",
        "/MediaBox [0 0 200 200] /Resources << /Font << /F 10 0 R >> >>",
        &format!("BT /F 20 Tf 50 50 Td {string} Tj ET"),
        rest,
    );
    let run = text(&doc).runs.remove(0);
    let of = |height: Option<ifpdf_text::Height>| height.map(|h| (h.from, h.points));
    let found = [of(run.x_height), of(run.cap_height)];
    (run, found)
}

/// T3: a height names the letter it was measured on, or the descriptor.
#[test]
fn heights_name_their_letter() {
    // Glyphs 213 to 276 of the fixture are U+0410 to U+044F, glyph 1 is the blank of the space.
    // The tops are yMax of the `glyf` table, in units of 1/2048.
    let (_, found) = heights(
        "<00E0>",
        &[
            b"<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTestSans /Encoding /Identity-H \
              /ToUnicode 12 0 R /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 \
              /BaseFont /PdfeTestSans /CIDToGIDMap /Identity /CIDSystemInfo << \
              /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor << \
              /Type /FontDescriptor /FontName /PdfeTestSans /Flags 4 /XHeight 900 \
              /FontFile2 11 0 R >> >>] >>"
                .to_vec(),
            stream("", &fixture("pdfetest-sans.ttf")),
            stream(
                "",
                to_unicode(
                    "1 beginbfrange <00D5> <0114> <0410> endbfrange \
                     1 beginbfchar <0001> <0078> endbfchar",
                    2,
                )
                .as_bytes(),
            ),
        ],
    );
    let expected = [('\u{445}', 1082.0), ('\u{41D}', 1409.0)];
    for (found, (letter, top)) in found.into_iter().zip(expected) {
        let (from, points) = found.expect("a height");
        assert_eq!(from, HeightFrom::Outline(letter));
        assert!(close(points, top / 2048.0 * 20.0), "{letter}: {points}");
    }
    // WinAnsiEncoding names every letter; the program has `A` and `dagger` only.
    let (_, found) = heights(
        "(A)",
        &[
            b"<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+Sub /Encoding /WinAnsiEncoding \
              /FontDescriptor << /Type /FontDescriptor /FontName /ABCDEF+Sub /Flags 32 \
              /XHeight 480 /CapHeight 0 /FontFile 11 0 R >> >>"
                .to_vec(),
            stream("", &fixture("t1-dagger.pfb")),
        ],
    );
    let (from, points) = found[0].expect("the descriptor's");
    assert_eq!(from, HeightFrom::Descriptor);
    assert!(close(points, 9.6), "{points}");
    assert_eq!(found[1], None);
    // The descriptor lies; the boxes are the substitute's, and so is the height.
    let (run, found) = heights(
        "(x)",
        &[
            b"<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding \
            /FontDescriptor << /Type /FontDescriptor /FontName /Arial /Flags 32 \
            /XHeight 900 >> >>"
                .to_vec(),
        ],
    );
    let (from, points) = found[0].expect("a height");
    assert_eq!(from, HeightFrom::Outline('x'));
    let top = run.glyphs[0].quad.expect("a box")[3][1];
    assert!(close(points, top - 50.0), "{points}, the box up to {top}");
}

/// T4: the file's word about a character or nothing, never a guess. The fixtures of `txtwrite`
/// expect the guesses: gs makes them.
#[test]
fn unicode_is_stated_or_absent() {
    let truetype = |name: &str, more: &str| {
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /{name} /FirstChar 65 /LastChar 67 \
             /Widths [600 600 600] {more} >>"
        )
        .into_bytes()
    };
    let descriptor = |flags: u32, program: &str| {
        format!("/FontDescriptor << /Type /FontDescriptor /FontName /T /Flags {flags} {program} >>")
    };
    let doc = file(
        "",
        "/MediaBox [0 0 200 200] /Resources << /Font << /A 10 0 R /B 11 0 R /C 12 0 R \
         /D 13 0 R /E 14 0 R /G 15 0 R /H 21 0 R /I 22 0 R >> >>",
        "BT 20 TL /A 10 Tf 20 180 Td (A) Tj /B 10 Tf T* (ABC) Tj /C 10 Tf T* <0022> Tj \
         /D 10 Tf T* (A) Tj /E 10 Tf T* (A) Tj /G 10 Tf T* (A) Tj \
         /H 10 Tf T* <B2> Tj /I 10 Tf T* <B2> Tj ET",
        &[
            truetype("Sym", &descriptor(4, "/FontFile2 16 0 R")),
            truetype(
                "Sym",
                &format!("/ToUnicode 19 0 R {}", descriptor(4, "/FontFile2 16 0 R")),
            ),
            b"<< /Type /Font /Subtype /Type0 /BaseFont /Cid /Encoding /Identity-H \
              /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Cid \
              /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
              /FontDescriptor << /Type /FontDescriptor /FontName /Cid /Flags 4 \
              /FontFile2 18 0 R >> >>] >>"
                .to_vec(),
            truetype(
                "Alpha",
                &format!(
                    "/Encoding << /Differences [65 /alpha] >> {}",
                    descriptor(4, "/FontFile2 17 0 R")
                ),
            ),
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Secret {} >>",
                descriptor(4, "")
            )
            .into_bytes(),
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Coded {} >>",
                descriptor(32, "/FontFile 20 0 R")
            )
            .into_bytes(),
            stream("", &fixture("lib30.ttf")),
            stream("", &fixture("lib31.ttf")),
            stream("", &fixture("pdfetest-sans.ttf")),
            stream(
                "",
                to_unicode(
                    "3 beginbfchar <41> <00E9> <42> <00660069> <43> <044F> endbfchar",
                    1,
                )
                .as_bytes(),
            ),
            stream("/Filter /NullEncode", b"%!PS-AdobeFont-1.0"),
            // MacRomanEncoding has no 0xB2, StandardEncoding has the dagger there. It fills the
            // dictionary of a TrueType font (ISO 32000-2, 9.6.5.4), never a named encoding.
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /MacRomanEncoding >>"
                .to_vec(),
            truetype(
                "Filled",
                &format!(
                    "/Encoding << /BaseEncoding /MacRomanEncoding >> {}",
                    descriptor(32, "/FontFile2 18 0 R")
                ),
            ),
        ],
    );
    let list = text(&doc);
    let parts: Vec<Vec<Option<&str>>> = list
        .runs
        .iter()
        .map(|run| (0..run.glyphs.len()).map(|at| run.unicode(at)).collect())
        .collect();
    assert_eq!(
        parts,
        [
            vec![None],
            vec![Some("é"), Some("fi"), Some("я")],
            vec![None],
            vec![Some("α")],
            vec![None],
            vec![None],
            vec![None],
            vec![Some("†")],
        ]
    );
    let codes: Vec<u32> = list.runs.iter().map(|run| run.glyphs[0].code).collect();
    assert_eq!(codes, [0x41, 0x41, 0x22, 0x41, 0x41, 0x41, 0xB2, 0xB2]);
    let coded = &list.fonts[list.runs[5].font];
    assert!(coded.embedded && coded.substitute.is_some(), "{coded:?}");
}

/// The places of the runs by their text; `Form` is there twice.
fn places(list: &PageText) -> BTreeMap<(String, usize), Place> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    list.runs
        .iter()
        .map(|run| {
            let count = seen.entry(run.text.clone()).or_default();
            *count += 1;
            ((run.text.clone(), *count), run.place.clone())
        })
        .collect()
}

fn codes(warnings: &[Warning], code: &str) -> Vec<Warning> {
    let of = warnings.iter().filter(|warning| warning.code == code);
    of.cloned().collect()
}

/// T5: what is listed, how many times, and where; a place holds whatever the options.
#[test]
fn what_the_list_holds() {
    let resources = format!("/Resources << /Font << /F {HELVETICA} >> >>");
    let show = |text: &str| format!("BT /F 10 Tf 5 5 Td ({text}) Tj ET").into_bytes();
    let form = |text: &str, more: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 99 99] {more} {resources}"),
            &show(text),
        )
    };
    let cell = |text: &str| {
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 30] \
                 /XStep 40 /YStep 30 /Matrix [0 2 -2 0 0 0] {resources}"
            ),
            &show(text),
        )
    };
    let annotation = |more: &str| format!("<< /Type /Annot {more} >>").into_bytes();
    let doc = file(
        &format!(
            "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] >> >> \
             /AcroForm << /Fields [17 0 R] /DR << /Font << /Helv {HELVETICA} >> >> >>"
        ),
        &format!(
            "/MediaBox [0 0 200 200] /Rotate 90 /Annots [17 0 R 18 0 R 19 0 R] /Resources << \
             /Font << /F {HELVETICA} >> /Properties << /L 10 0 R >> /XObject << /X 11 0 R >> \
             /Pattern << /P 12 0 R /Q 13 0 R >> /ExtGState << /M << /SMask << /Type /Mask \
             /S /Luminosity /G 14 0 R >> >> /N << /SMask /None >> >> >>"
        ),
        "/OC /L BDC BT /F 10 Tf 10 10 Td (Hidden) Tj ET EMC \
         /Pattern cs /P scn /OC /L BDC 0 0 50 50 re f EMC 60 0 50 50 re f \
         q /X Do 1 0 0 1 0 50 cm /X Do Q \
         q /M gs 0 0 9 9 re f /N gs Q \
         BT /F 10 Tf 3 Tr 10 120 Td (Ghost) Tj ET \
         /Pattern CS /Q SCN BT /F 10 Tf 2 Tr 10 140 Td (Two) Tj ET",
        &[
            b"<< /Type /OCG /Name (Layer) >>".to_vec(),
            form("Form", ""),
            cell("Cell"),
            cell("Line"),
            form("Mask", "/Group << /S /Transparency /CS /DeviceGray >>"),
            form("Sheet", ""),
            form("Upright", ""),
            annotation(
                "/Subtype /Widget /FT /Tx /T (f) /V (Hello Hy) /DA (/Helv 12 Tf 0 g) /F 4 \
                 /Rect [40 40 160 160]",
            ),
            annotation(
                "/Subtype /Watermark /F 4 /Rect [0 0 99 99] /AP << /N 15 0 R >> \
                 /FixedPrint << /Type /FixedPrint /H 0.5 >>",
            ),
            annotation("/Subtype /Stamp /F 20 /Rect [0 0 99 99] /AP << /N 16 0 R >>"),
        ],
    );
    let list = text(&doc);
    let names =
        |list: &PageText| -> Vec<String> { list.runs.iter().map(|run| run.text.clone()).collect() };
    // The NoRotate `Stamp` on the rotated page is listed (ISO 32000-2 12.5.3), and so is the
    // `Watermark` with `/FixedPrint`: the run has no target media, so it is placed on the page's
    // `MediaBox` (ISO 32000-2 Table 193).
    let all = [
        "Cell", "Form", "Form", "Ghost", "Two", "Line", "Hello Hy", "Sheet", "Upright",
    ];
    assert_eq!(names(&list), all);
    assert_ne!(list.runs[1].place.nesting(), list.runs[2].place.nesting());
    assert!(list.runs.is_sorted_by(|a, b| a.place < b.place));
    // (40, 0) and (0, 30) by the matrix of the pattern (ISO 32000-2, 8.7.3.1).
    let steps = Tiling {
        x: [0.0, 80.0],
        y: [-60.0, 0.0],
    };
    for run in &list.runs {
        let cell = ["Cell", "Line"].contains(&run.text.as_str());
        assert_eq!(run.pattern, cell.then_some(steps), "{}", run.text);
        assert_eq!(run.invisible(), run.text == "Ghost", "{}", run.text);
        assert_eq!(run.glyphs.len(), run.text.len(), "{}", run.text);
    }
    let baseline = list.runs[6].glyphs[0].origin.expect("a place")[1];
    assert!((baseline - 96.28).abs() <= 0.05, "{baseline}");
    // No annotation's text is left out: the `Watermark` is placed.
    let left_out = codes(&list.warnings, "text.annotation");
    assert_eq!(left_out.len(), 0, "{left_out:?}");

    let mut options = Options::default();
    options.layers = LayerChoice::States([([10, 0], true)].into());
    let shown = text_with(&doc, &options).expect("a list");
    assert_eq!(names(&shown), [&["Hidden"][..], &all].concat());
    let (before, mut after) = (places(&list), places(&shown));
    after.remove(&(String::from("Hidden"), 1));
    for (run, place) in &before {
        // Under the first path that is shown, and that is another one now.
        assert_eq!(after[run] == *place, run.0 != "Cell", "{run:?}");
    }
    let mut options = Options::default();
    options.annotations = ifpdf_model::AnnotationChoice::None;
    let bare = text_with(&doc, &options).expect("a list");
    assert_eq!(names(&bare), all[..6]);
    assert!(
        places(&bare)
            .iter()
            .all(|(run, place)| before[run] == *place)
    );
}

//
//
//
#[test]
fn a_broken_font_spoils_its_run() {
    let square = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 99 99] /Matrix [1 0 0] \
             /Resources << /Font << /F {HELVETICA} >> >>"
        ),
        b"BT /F 10 Tf 5 5 Td (Square) Tj ET",
    );
    let doc = file(
        "",
        &format!(
            "/MediaBox [0 0 200 200] /Annots [12 0 R] /Resources << /Font << /F {HELVETICA} \
             /N << /Type /Font /BaseFont /Nameless >> /Bad 10 0 R >> >>"
        ),
        "BT /N 10 Tf 10 10 Td (Lost) Tj ET \
         BT /Bad 10 Tf 10 100 Td (AB) Tj /F 10 Tf (H) Tj ET",
        &[
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Broken /Encoding /WinAnsiEncoding \
              /FirstChar 65 /LastChar 66 /Widths [500 700] /FontDescriptor << \
              /Type /FontDescriptor /FontName /Broken /Flags 32 /XHeight 500 /CapHeight 700 \
              /FontFile3 11 0 R >> >>"
                .to_vec(),
            stream("/Subtype /Type1C", b"not a font program at all"),
            b"<< /Type /Annot /Subtype /Square /F 4 /Rect [0 0 99 99] /AP << /N 13 0 R >> >>"
                .to_vec(),
            square,
        ],
    );
    let list = text(&doc);
    let shown: Vec<&str> = list.runs.iter().map(|run| run.text.as_str()).collect();
    assert_eq!(shown, ["AB", "H"]);
    let [broken, whole] = &list.runs[..] else {
        panic!("two runs");
    };
    assert_eq!(list.fonts[broken.font].name, "Broken");
    assert!(close(broken.size.height, 10.0));
    let origins = |run: &Run| -> Vec<Option<[f64; 2]>> {
        run.glyphs.iter().map(|glyph| glyph.origin).collect()
    };
    assert_eq!(origins(broken), [Some([10.0, 100.0]), Some([15.0, 100.0])]);
    assert!(broken.glyphs.iter().all(|glyph| glyph.quad.is_none()));
    let declared = [broken.x_height, broken.cap_height].map(|height| {
        let height = height.expect("the descriptor's");
        assert_eq!(height.from, HeightFrom::Descriptor);
        height.points
    });
    assert_eq!(declared, [5.0, 7.0]);
    assert_eq!(origins(whole), [Some([22.0, 100.0])]);
    assert!(whole.glyphs[0].quad.is_some());
    let objects = |code: &str| -> Vec<(String, Option<u32>)> {
        let of = codes(&list.warnings, code).into_iter();
        of.map(|w| (w.text, w.object.map(|id| id.num))).collect()
    };
    let font = objects("text.font");
    assert_eq!(font.len(), 1, "{font:?}");
    assert!(
        font[0].0.contains("Broken") && font[0].1 == Some(10),
        "{font:?}"
    );
    //
    //
    let content = objects("text.content");
    assert!(content.is_empty(), "{content:?}");
    let drawn = objects("pdf.gs_repair");
    assert!(drawn.iter().any(|(_, at)| *at == Some(12)), "{drawn:?}");
    assert!(
        drawn.contains(&(String::from("Tf: font has no /Subtype"), Some(4))),
        "{drawn:?}"
    );
    assert!(
        drawn
            .iter()
            .any(|(text, _)| text.starts_with("Tj without a font: skipped")),
        "{drawn:?}"
    );
}

/// T7: the limit counts characters and is inclusive; a set flag wins over it.
#[test]
fn cancel_and_limit() {
    let doc = file(
        "",
        "/MediaBox [0 0 200 200] /Resources << /Font << /F 10 0 R >> >>",
        "BT /F 10 Tf 10 10 Td (abcde) Tj (fghiZ) Tj ET",
        &[
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 11 0 R >>".to_vec(),
            stream(
                "",
                to_unicode("1 beginbfchar <5A> <00660069> endbfchar", 1).as_bytes(),
            ),
        ],
    );
    let mut options = Options::default();
    options.limits.glyphs = 11;
    let list = text_with(&doc, &options).expect("11 of 11");
    assert_eq!(list.runs[1].text, "fghifi");
    options.limits.glyphs = 10;
    let code = |options: &Options| text_with(&doc, options).expect_err("no list").code();
    assert_eq!(code(&options), "text.limit");
    options.cancel.cancel();
    assert_eq!(code(&options), "text.cancelled");
}
