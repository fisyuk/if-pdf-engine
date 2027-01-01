//! The inks of the runs, on PDF bytes built here. The values are written from the content
//! streams and ISO 32000-2, 8.6.6 and 8.7.3.
use ifpdf_geometry::PageGeometry;
use ifpdf_model::{Bytes, Document};
use ifpdf_text::{Options, PageText, Paint, PatternKind, Run, page_text};

mod support;

const FONT: &str =
    "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T 13 0 R >>";
const TINT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";

fn separation(name: &str) -> String {
    format!("[/Separation /{name} /DeviceCMYK {TINT}]")
}

/// The colour spaces of every page and cell here.
fn spaces() -> String {
    format!(
        "/ColorSpace << /A {} /B {} /All {} /None {} /N [/DeviceN [/Cyan /Third /None] \
         /DeviceCMYK 11 0 R] /I [/Indexed {} 2 <0080FF>] /ICC [/ICCBased 12 0 R] \
         /UA [/Pattern {}] /UB [/Pattern {}] /UI [/Pattern [/ICCBased 12 0 R]] >>",
        separation("SpotA"),
        separation("SpotB"),
        separation("All"),
        separation("None"),
        separation("SpotA"),
        separation("SpotA"),
        separation("SpotB"),
    )
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A document of one page: 1 the catalog, 2 the pages, 3 the page, 4 its content, 10 the
/// resources, 11 the tint transform of `/N`, 12 the profile of `/ICC`, 13 the Type 3 font `/T`,
/// then `rest` from 20.
fn page(resources: &str, content: &str, rest: &[Vec<u8>]) -> Document {
    let profile = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-icc/tests/fixtures/icc/sRGB.icc"
    );
    let layers = "/OCProperties << /OCGs [14 0 R] /D << /OFF [14 0 R] >> >>";
    let glyph = "/Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 \
                 0.001 0 0] /CharProcs << /a 15 0 R >> /Encoding << /Type /Encoding /Differences \
                 [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << >>";
    let mut objects = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {layers} >>").into_bytes()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /MediaBox [0 0 300 300] /Resources 10 0 R >>"
                .to_vec(),
        ),
        (4, stream("", content.as_bytes())),
        (10, format!("<< {FONT} {resources} >>").into_bytes()),
        (
            11,
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ 0 }",
            ),
        ),
        (12, stream("/N 3", &std::fs::read(profile).expect("a profile"))),
        (13, format!("<< {glyph} >>").into_bytes()),
        (14, b"<< /Type /OCG /Name (Off) >>".to_vec()),
        (15, stream("", b"1000 0 d0 /Nope gs 0 0 500 500 re f")),
    ];
    objects.extend((20..).zip(rest.iter().cloned()));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut table = String::from("xref\n0 1\n0000000000 65535 f \n");
    for (number, body) in &objects {
        table.push_str(&format!("{number} 1\n{:010} 00000 n \n", out.len()));
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let at = out.len();
    let size = 20 + rest.len();
    let trailer = format!("<< /Size {size} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n");
    out.extend_from_slice(format!("{table}trailer\n{trailer}").as_bytes());
    Document::open(Bytes::from(out), &ifpdf_model::Limits::default()).expect("a document")
}

/// A page with the colour spaces of [`spaces`].
fn file(more: &str, content: &str, rest: &[Vec<u8>]) -> Document {
    page(&format!("{} {more}", spaces()), content, rest)
}

/// A tiling pattern of `/PaintType` `kind`.
fn bare(kind: u8, resources: &str, content: &str) -> Vec<u8> {
    let dict = format!(
        "/Type /Pattern /PatternType 1 /PaintType {kind} /TilingType 1 /BBox [0 0 50 50] \
         /XStep 50 /YStep 50 /Resources << {resources} >>"
    );
    stream(&dict, content.as_bytes())
}

/// The same with the font and the colour spaces of the page.
fn cell(kind: u8, more: &str, content: &str) -> Vec<u8> {
    bare(kind, &format!("{FONT} {} {more}", spaces()), content)
}

/// A show of `letter` in Helvetica after `before`.
fn show(before: &str, letter: &str) -> String {
    format!("{before} BT /F 10 Tf 10 10 Td ({letter}) Tj ET\n")
}

fn list(doc: &Document, points: Option<u64>) -> PageText {
    let page = doc.page(1).expect("page 1").expect("a page");
    let mut options = Options::default();
    if let Some(points) = points {
        options.limits.geometry.points = points;
    }
    page_text(doc, &page, &options).expect("a list")
}

/// The list, once it is that of the geometry (T1).
fn text(doc: &Document) -> PageText {
    let found = list(doc, None);
    let page = doc.page(1).expect("page 1").expect("a page");
    let options = ifpdf_geometry::Options::default();
    let geometry = PageGeometry::new(doc, &page, &options).expect("a geometry");
    support::compare(&found, geometry.objects()).unwrap_or_else(|why| panic!("{why}"));
    found
}

/// A part in a form to write down: the inks, converted, the pattern.
type Want<'a> = Option<(&'a [(&'a str, Option<f32>)], bool, Option<PatternKind>)>;

fn is(paint: &Option<Paint>, want: Want<'_>) -> bool {
    match (paint, want) {
        (Some(paint), Some((inks, converted, pattern))) => {
            let found = paint.inks.iter().map(|ink| (ink.name.as_slice(), ink.tint));
            found.eq(inks.iter().map(|(name, tint)| (name.as_bytes(), *tint)))
                && paint.converted == converted
                && paint.pattern == pattern
        }
        (None, None) => true,
        _ => false,
    }
}

fn plain<'a>(inks: &'a [(&'a str, Option<f32>)]) -> Want<'a> {
    Some((inks, false, None))
}

/// The run of `letter`: known, with these parts.
fn known(run: &Run, fill: Want<'_>, stroke: Want<'_>) {
    let found = (&run.fill, &run.stroke, run.paints_known);
    assert!(
        is(&run.fill, fill) && is(&run.stroke, stroke) && run.paints_known,
        "{}: {found:?}, not {fill:?}, {stroke:?}",
        run.text
    );
}

fn unknown(run: &Run) {
    let found = (&run.fill, &run.stroke, run.paints_known);
    assert_eq!(found, (&None, &None, false), "{}", run.text);
}

/// The runs that show `letter`.
fn runs<'a>(text: &'a PageText, letter: &str) -> Vec<&'a Run> {
    let mut found = text.runs.iter().filter(|run| run.text == letter).peekable();
    assert!(found.peek().is_some(), "{letter}: no run");
    found.collect()
}

fn run<'a>(text: &'a PageText, letter: &str) -> &'a Run {
    let found = runs(text, letter);
    assert_eq!(found.len(), 1, "{letter}");
    found[0]
}

/// T2: the colour spaces in mode 0, and the colours set again.
#[test]
fn spaces_of_a_fill() {
    let content = [
        show("0.1 0.2 0.3 0.4 k", "a"),
        show("0.25 g", "b"),
        show("/A cs 0.5 scn", "c"),
        show("/All cs 0.25 scn", "d"),
        show("/None cs 0.5 scn", "e"),
        show("/N cs 0.25 0.5 1 scn", "f"),
        show("/I cs 1 scn", "g"),
        show("/ICC cs 0 0 0 scn", "h"),
        show("/A cs 0.5 scn", "i"),
        show("/B cs 0.5 scn", "j"),
        show("/A cs 0.5 scn", "k"),
        show("0 0 0 0.5 k", "l"),
        show("0 0 0 0.5 k", "m"),
    ];
    let text = text(&file("", &content.concat(), &[]));
    let process = ["Cyan", "Magenta", "Yellow", "Black"];
    let cmyk = |tints: [Option<f32>; 4]| -> Vec<(&str, Option<f32>)> {
        process.into_iter().zip(tints).collect()
    };
    let half = cmyk([Some(0.0), Some(0.0), Some(0.0), Some(0.5)]);
    let four = cmyk([Some(0.1), Some(0.2), Some(0.3), Some(0.4)]);
    let varying = cmyk([None; 4]);
    let a = [("SpotA", Some(0.5))];
    let expected: [(&str, Want<'_>); 13] = [
        ("a", plain(&four)),
        ("b", plain(&[("Black", Some(0.75))])),
        ("c", plain(&a)),
        ("d", plain(&[("All", Some(0.25))])),
        ("e", None),
        ("f", plain(&[("Cyan", Some(0.25)), ("Third", Some(0.5))])),
        // Entry 1 of the table is 0x80.
        ("g", plain(&[("SpotA", Some(128.0 / 255.0))])),
        ("h", Some((&varying, true, None))),
        ("i", plain(&a)),
        ("j", plain(&[("SpotB", Some(0.5))])),
        ("k", plain(&a)),
        ("l", plain(&half)),
        ("m", plain(&half)),
    ];
    for (letter, fill) in expected {
        known(run(&text, letter), fill, None);
    }
}

/// T2: the parts by the rendering mode (ISO 32000-2, Table 104).
#[test]
fn parts_by_the_mode() {
    let mut content = String::from("/A cs 0.5 scn /B CS 0.25 SCN\n");
    for mode in 0..8 {
        let letter = char::from(b'0' + mode);
        content += &show(&format!("q {mode} Tr"), &letter.to_string());
        content += "Q\n";
    }
    content += &show("/Pattern cs /P scn 2 Tr", "p");
    let cell = cell(1, "", "/A cs 1 scn 0 0 9 9 re f");
    let text = text(&file("/Pattern << /P 20 0 R >>", &content, &[cell]));
    let (a, b) = ([("SpotA", Some(0.5))], [("SpotB", Some(0.25))]);
    let (a, b) = (plain(&a), plain(&b));
    let expected = [
        ("0", a, None),
        ("1", None, b),
        ("2", a, b),
        ("3", None, None),
        ("4", a, None),
        ("5", None, b),
        ("6", a, b),
        ("7", None, None),
        (
            "p",
            Some((&[("SpotA", None)][..], false, Some(PatternKind::Coloured))),
            b,
        ),
    ];
    for (letter, fill, stroke) in expected {
        known(run(&text, letter), fill, stroke);
    }
}

/// T3 a, b, f: the kinds of pattern, the records of the cells.
#[test]
fn patterns() {
    let patterns = "/Pattern << /Shade 20 0 R /U 21 0 R /P 22 0 R /Nest 23 0 R /Bare 24 0 R \
                    /Three 25 0 R /OverThree 26 0 R /Layer 27 0 R /V 28 0 R >>";
    let shading = format!(
        "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace {} /Coords [0 0 100 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>",
        separation("SpotB")
    );
    let rest = [
        shading.into_bytes(),
        cell(2, "", "0 0 9 9 re f"),
        cell(1, "", "/A cs 1 scn 0 0 9 9 re f"),
        cell(
            1,
            "/Pattern << /P 22 0 R >>",
            "/B cs 1 scn 0 0 9 9 re f /Pattern cs /P scn 0 0 9 9 re f",
        ),
        cell(
            1,
            "/Pattern << /V 28 0 R >>",
            "/Pattern cs /V scn 0 0 9 9 re f",
        ),
        cell(1, "", "/A cs 1 scn BT /T 10 Tf (a) Tj ET"),
        cell(
            1,
            "/Pattern << /Three 25 0 R >>",
            "/Pattern cs /Three scn 0 0 9 9 re f",
        ),
        cell(
            1,
            "/Properties << /Off 14 0 R >>",
            "/A cs 1 scn 0 0 9 9 re f /OC /Off BDC /B cs 1 scn 0 0 9 9 re f EMC",
        ),
        cell(2, "", "0 0 9 9 re f"),
    ];
    let content = [
        show("/Pattern cs /Shade scn", "i"),
        show("/UA cs 0.5 /U scn", "b"),
        show("/Pattern cs /V scn", "c"),
        show("/P scn", "d"),
        show("/Nest scn", "e"),
        show("/Bare scn", "f"),
        // The cell of `/Three` does not run again in that of `/OverThree`: a link tells it.
        show("/Three scn", "j"),
        show("/OverThree scn", "g"),
        show("/Layer scn", "h"),
        show("/Pattern CS /P SCN 1 Tr", "k"),
    ];
    let text = text(&file(patterns, &content.concat(), &rest));
    let coloured = Some(PatternKind::Coloured);
    let a = [("SpotA", None)];
    let expected: [(&str, Want<'_>); 5] = [
        (
            "i",
            Some((&[("SpotB", None)], false, Some(PatternKind::Shading))),
        ),
        (
            "b",
            Some((
                &[("SpotA", Some(0.5))],
                false,
                Some(PatternKind::Uncoloured),
            )),
        ),
        ("d", Some((&a, false, coloured))),
        (
            "e",
            Some((&[("SpotA", None), ("SpotB", None)], false, coloured)),
        ),
        ("h", Some((&a, false, coloured))),
    ];
    for (letter, fill) in expected {
        known(run(&text, letter), fill, None);
    }
    known(run(&text, "k"), None, Some((&a, false, coloured)));
    for letter in ["c", "f", "g", "j"] {
        unknown(run(&text, letter));
    }
    // The glyph procedure and its missing `/Nope` stay unread.
    assert_eq!(text.warnings, []);
}

/// T3 c, d: text in the cells.
#[test]
fn runs_of_the_cells() {
    let patterns = "/Pattern << /P 20 0 R /U 21 0 R /V 22 0 R /W 23 0 R /Z 24 0 R >>";
    let rest = [
        cell(1, "", &show("/A cs 0.5 scn", "c")),
        cell(2, "", &show("", "u")),
        cell(2, "", &show("", "v")),
        cell(2, "", &show("", "w")),
        cell(2, "", &show("", "z")),
    ];
    let content = [
        show("/Pattern cs /P scn", "a"),
        show("/UB cs 0.25 /U scn", "b"),
        String::from("/UA cs 0.5 /V scn 0 0 90 90 re f /UB cs 0.5 /V scn 0 0 90 90 re f\n"),
        String::from("/UA cs 0.5 /W scn /UB CS 0.5 /W SCN 0 0 90 90 re B\n"),
        String::from("/UI cs 0 0 0 /Z scn 0 0 90 90 re f /UA cs 0.5 /Z scn 0 0 90 90 re f"),
    ];
    let text = text(&file(patterns, &content.concat(), &rest));
    let b = [("SpotB", Some(0.25))];
    let both = [("SpotA", None), ("SpotB", None)];
    let converted = ["Cyan", "Magenta", "Yellow", "Black", "SpotA"].map(|name| (name, None));
    let expected: [(&str, Want<'_>); 7] = [
        (
            "a",
            Some((&[("SpotA", None)], false, Some(PatternKind::Coloured))),
        ),
        ("c", plain(&[("SpotA", Some(0.5))])),
        ("b", Some((&b, false, Some(PatternKind::Uncoloured)))),
        ("u", plain(&b)),
        ("v", plain(&both)),
        ("w", plain(&both)),
        ("z", Some((&converted, true, None))),
    ];
    for (letter, fill) in expected {
        known(run(&text, letter), fill, None);
    }
}

/// T3 e: a cell that inherits its colours, met again (ISO 32000-2, 8.7.3.1 b).
#[test]
fn a_cell_met_again() {
    let form = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << {FONT} {} \
             /Pattern << /P 21 0 R >> >>",
            spaces()
        ),
        show("/Pattern cs /P scn 0 Tr", "s").as_bytes(),
    );
    let twice = |before: [&str; 2]| {
        let content = [
            show("/A cs 0.5 scn", "p"),
            format!("{} /X Do {} /X Do", before[0], before[1]),
        ];
        let inherits = cell(1, "", &format!("0 0 9 9 re f {}", show("", "t")));
        let rest = [form.clone(), inherits];
        text(&file("/XObject << /X 20 0 R >>", &content.concat(), &rest))
    };
    let ink = [("SpotA", Some(0.5))];
    for before in [
        ["/A cs 1 scn", "/B cs 1 scn"],
        ["0 0 0 1 k 0 Tr", "0 0 0 1 k 1 Tr"],
        ["0 0 0 1 k /T 10 Tf", "0 0 0 1 k /F 10 Tf"],
    ] {
        let text = twice(before);
        known(run(&text, "p"), plain(&ink), None);
        unknown(run(&text, "t"));
        let shows = runs(&text, "s");
        assert_eq!(shows.len(), 2);
        shows.into_iter().for_each(unknown);
    }
    let text = twice(["0 0 0 1 k", "0 0 0 1 k"]);
    let zero = Some(0.0);
    let black = [
        ("Cyan", zero),
        ("Magenta", zero),
        ("Yellow", zero),
        ("Black", Some(1.0)),
    ];
    known(run(&text, "t"), plain(&black), None);
    // A record keeps the names in byte order.
    let names = [
        ("Black", None),
        ("Cyan", None),
        ("Magenta", None),
        ("Yellow", None),
    ];
    for show in runs(&text, "s") {
        known(
            show,
            Some((&names, false, Some(PatternKind::Coloured))),
            None,
        );
    }
}

/// Cells whose first run does not tell what a later painting prints, each on a page without a
/// difference in the starts.
#[test]
fn a_first_run_that_does_not_tell() {
    let form = |resources: &str, content: &str| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 300 300] {resources}");
        stream(&dict, content.as_bytes())
    };
    let (a, b) = (separation("SpotA"), separation("SpotB"));

    // The cell takes `/C` from the form that paints it: an ink of its own in each, or none in one.
    let borrowed = |own: &str, first: &str, page: &str| {
        let borrows = |letter: &str, space: &str| {
            let own = format!("{FONT} /Pattern << /P 22 0 R >> /ColorSpace << {space} >>");
            let content = show("/Pattern cs /P scn", letter);
            form(&format!("/Resources << {own} >>"), &content)
        };
        let dict = format!(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 50 50] /XStep 50 \
             /YStep 50 {own}"
        );
        let rest = [
            borrows("x", first),
            borrows("y", &format!("/C {b}")),
            stream(&dict, b"0.5 g /C cs 1 scn 0 0 9 9 re f"),
        ];
        let resources = format!("/XObject << /X 20 0 R /Y 21 0 R >> /ColorSpace << {page} >>");
        text(&self::page(&resources, "/X Do /Y Do", &rest))
    };
    let in_a = format!("/C {a}");
    for (own, first) in [
        ("", in_a.as_str()),
        ("/Resources << >>", in_a.as_str()),
        ("", ""),
    ] {
        let text = borrowed(own, first, "");
        unknown(run(&text, "x"));
        unknown(run(&text, "y"));
    }
    // The page's own name comes first, for every painting.
    let same = borrowed("/Resources << >>", &in_a, &in_a);
    let ink = Some((&[("SpotA", None)][..], false, Some(PatternKind::Coloured)));
    known(run(&same, "x"), ink, None);
    known(run(&same, "y"), ink, None);

    // The cell of `/P` runs first inside that of `/U`, which has no underlying space.
    let page = "/Pattern << /P 20 0 R >> /XObject << /X 21 0 R >>";
    let rest = [
        cell(1, "", "/A cs 1 scn 0 0 9 9 re f"),
        form(
            "/Resources << /Pattern << /U 22 0 R >> >>",
            "/Pattern cs /U scn 0 0 9 9 re f",
        ),
        cell(2, "", "0 0 9 9 re f"),
    ];
    let content = format!("/Pattern cs /P scn /X Do {}", show("", "p"));
    unknown(run(&text(&file(page, &content, &rest)), "p"));

    // The cell of `/P` paints with `/X`, but not where `/X` itself paints in `/P`.
    let rest = [
        cell(1, "/XObject << /X 21 0 R >>", "/A cs 1 scn /X Do"),
        form("/Resources << >>", "0 0 9 9 re f"),
    ];
    unknown(run(&text(&file(page, &content, &rest)), "p"));
}

/// A cell whose font name comes from the form that paints it shows the text of each: it runs
/// once for each chain of forms, an outer cell around such a one too. The inks of a coloured
/// cell that ran under two chains, or was met again, are not known.
#[test]
fn a_cell_runs_for_each_stream_it_takes_a_name_from() {
    let form = |base: &str| {
        let font = format!("/Font << /G << /Type /Font /Subtype /Type1 /BaseFont /{base} >> >>");
        let spaces = format!("/ColorSpace << /UA [/Pattern {}] >>", separation("SpotA"));
        let own = "/Pattern << /P 22 0 R /O 23 0 R /U 24 0 R >>";
        let dict = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << {font} {spaces} {own} >>"
        );
        move |paint: &str| stream(&dict, format!("{paint} 0 0 90 90 re f").as_bytes())
    };
    let shows = "BT /G 9 Tf (k) Tj ET";
    for (paint, page, bases, inks) in [
        (
            "/Pattern cs /P scn",
            "/X Do /Y Do",
            &["Helvetica", "Courier"][..],
            false,
        ),
        ("/Pattern cs /P scn", "/X Do /X Do", &["Helvetica"], false),
        ("/Pattern cs /P scn", "/X Do", &["Helvetica"], true),
        (
            "/UA cs 1 /U scn",
            "/X Do /Y Do /X Do",
            &["Helvetica", "Courier"],
            true,
        ),
        (
            "/Pattern cs /O scn",
            "/X Do /Y Do",
            &["Helvetica", "Courier"],
            false,
        ),
    ] {
        let rest = [
            form("Helvetica")(paint),
            form("Courier")(paint),
            bare(1, "", shows),
            bare(
                1,
                "/Pattern << /P 22 0 R >>",
                "/Pattern cs /P scn 0 0 9 9 re f",
            ),
            bare(2, "", shows),
        ];
        let text = text(&self::page(
            "/XObject << /X 20 0 R /Y 21 0 R >>",
            page,
            &rest,
        ));
        let found: Vec<_> = (runs(&text, "k").iter())
            .map(|run| (text.fonts[run.font].name.as_str(), run.paints_known))
            .collect();
        let expected: Vec<_> = bases.iter().map(|base| (*base, inks)).collect();
        assert_eq!(found, expected, "{paint} {page}");
    }
}

/// Forms that call the next two make a chain for each way down, and the cell at the end runs for
/// each: what these runs keep is bounded by `content.held`.
#[test]
fn runs_of_a_cell_under_many_chains_are_bounded() {
    let list = |levels: usize| {
        let form = |level: usize| {
            let (names, content) = match level + 1 == levels {
                true => (
                    format!("{FONT} /Pattern << /P 20 0 R >>"),
                    "/Pattern cs /P scn 0 0 9 9 re f",
                ),
                false => {
                    let next = 23 + 2 * level;
                    let forms = format!("/XObject << /X {next} 0 R /Y {} 0 R >>", next + 1);
                    (forms, "/X Do /Y Do")
                }
            };
            let dict = "/Type /XObject /Subtype /Form /BBox [0 0 300 300]";
            stream(
                &format!("{dict} /Resources << {names} >>"),
                content.as_bytes(),
            )
        };
        // The font of the cell is that of the form, the page has none of this name.
        let mut rest = vec![bare(1, "", "BT /G 9 Tf (k) Tj ET")];
        rest.extend((0..levels).flat_map(|level| [form(level), form(level)]));
        for form in &mut rest {
            let named = String::from_utf8_lossy(form).replace("<< /F <<", "<< /G <<");
            *form = named.into_bytes();
        }
        let doc = page("/XObject << /X 21 0 R /Y 22 0 R >>", "/X Do /Y Do", &rest);
        let mut options = Options::default();
        options.limits.content.held = 1 << 17;
        let page = doc.page(1).expect("page 1").expect("a page");
        page_text(&doc, &page, &options)
    };
    let few = list(5).expect("32 chains");
    assert_eq!(runs(&few, "k").len(), 32);
    let many = list(9).expect_err("512 chains");
    assert_eq!(many.code(), "text.limit");
    let text = many.to_string();
    assert!(
        text.starts_with("bytes held for repeated runs of pattern cells: "),
        "{text}"
    );
}

/// The list of a page under `points`: `shows` runs and one `text.paints`.
fn bounded(doc: &Document, points: u64, shows: usize) -> PageText {
    let free = list(doc, None);
    assert!(free.runs.iter().all(|run| run.paints_known));
    let text = list(doc, Some(points));
    assert_eq!((free.runs.len(), text.runs.len()), (shows, shows));
    let warnings: Vec<&str> = text.warnings.iter().map(|warning| warning.code).collect();
    assert_eq!(warnings, ["text.paints"]);
    text
}

/// T5: the units are 4 for an ink and 1 for each 16 bytes of its name (D6).
#[test]
fn paints_are_bounded() {
    // 32 names, 128 units a list: ten fit.
    let names: String = (0..32).map(|at| format!("/N{at} ")).collect();
    let domain = "0 1 ".repeat(32);
    let function = stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
        format!("{{ {} }}", "pop ".repeat(28)).as_bytes(),
    );
    let wide = |shows: usize| -> String {
        let of = |at: usize| format!("{} {}", at as f64 / 100.0, "0 ".repeat(31));
        let shows = (0..shows).map(|at| show(&format!("/Wide cs {} scn", of(at)), "a"));
        shows.collect()
    };
    let space = format!("[/DeviceN [{names}] /DeviceCMYK 20 0 R]");
    let resources = |spaces: &str, more: &str| format!("/ColorSpace << {spaces} >> {more}");
    let doc = page(
        &resources(&format!("/Wide {space}"), ""),
        &wide(20),
        std::slice::from_ref(&function),
    );
    let text = bounded(&doc, 1280, 20);
    for (at, run) in text.runs.iter().enumerate() {
        assert_eq!(run.paints_known, at < 10, "show {at}");
    }

    // 60,000 bytes, 3,754 units a list; the entries alone would be 80.
    let long = format!("/Long {}", separation(&"n".repeat(60_000)));
    let shows: String = (0..20)
        .map(|at| show(&format!("/Long cs {} scn", f64::from(at) / 100.0), "a"))
        .collect();
    let text = bounded(&page(&resources(&long, ""), &shows, &[]), 5 * 3754, 20);
    for (at, run) in text.runs.iter().enumerate() {
        assert_eq!(run.paints_known, at < 5, "show {at}");
    }

    // The records of the cells that paint in that name.
    let named = |cells: usize| -> String {
        let names = (0..cells).map(|at| format!("/P{at} {} 0 R ", 20 + at));
        format!("/Pattern << {} >>", names.collect::<String>())
    };
    let painted: String = (0..20)
        .map(|at| show(&format!("/Pattern cs /P{at} scn"), "a"))
        .collect();
    let cells: Vec<Vec<u8>> = (0..20)
        .map(|_| bare(1, &resources(&long, ""), "/Long cs 1 scn 0 0 9 9 re f"))
        .collect();
    let text = bounded(
        &page(&resources("", &named(20)), &painted, &cells),
        5 * 3754,
        20,
    );
    text.runs.iter().for_each(unknown);

    // Each pattern paints with the one before: 20 records, but 210 visits.
    let chain: Vec<Vec<u8>> = (0..20)
        .map(|at| match at {
            0 => bare(1, "", "0 0 9 9 re f"),
            _ => bare(
                1,
                &format!("/Pattern << /Q {} 0 R >>", 19 + at),
                "/Pattern cs /Q scn 0 0 9 9 re f",
            ),
        })
        .collect();
    let text = bounded(&page(&resources("", &named(20)), &painted, &chain), 400, 20);
    text.runs.iter().for_each(unknown);

    // A cell painted before the hit and after it.
    let spaces = format!(
        "/Wide {space} /A {a} /UA [/Pattern {a}] /UB [/Pattern {}]",
        separation("SpotB"),
        a = separation("SpotA")
    );
    let content = [
        show("/A cs 0.5 scn", "p"),
        String::from("/UA cs 0.5 /U scn 0 0 90 90 re f\n"),
        wide(20),
        String::from("/UB cs 0.5 /U scn 0 0 90 90 re f\n"),
    ];
    let rest = [function, bare(2, FONT, &show("", "u"))];
    let doc = page(
        &resources(&spaces, "/Pattern << /U 21 0 R >>"),
        &content.concat(),
        &rest,
    );
    let text = bounded(&doc, 1280, 22);
    known(run(&text, "p"), plain(&[("SpotA", Some(0.5))]), None);
    unknown(run(&text, "u"));
}

/// Coloured cells one in another, under a form too: each gives its inks to those around it, by
/// links alone, and no more.
#[test]
fn cells_in_cells() {
    let patterns = "/Pattern << /P 20 0 R /Q 21 0 R /R 22 0 R >> /XObject << /X 23 0 R >>";
    let rest = [
        // The form begins as the page does, so the shows below meet the same cells.
        cell(1, patterns, "/X Do /A cs 1 scn 0 0 9 9 re f"),
        cell(
            1,
            patterns,
            "/B cs 1 scn 0 0 9 9 re f /Pattern cs /R scn 0 0 9 9 re f",
        ),
        cell(1, "", &show("/ICC cs 0 0 0 scn", "r")),
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << {patterns} >>"
            ),
            b"/Pattern cs /Q scn 0 0 9 9 re f",
        ),
    ];
    // The first show runs the three cells, the others none.
    let content = [
        show("/Pattern cs /P scn", "a"),
        show("/Q scn", "b"),
        show("/R scn", "c"),
    ];
    let text = text(&file(patterns, &content.concat(), &rest));
    let names = [
        ("Black", None),
        ("Cyan", None),
        ("Magenta", None),
        ("SpotA", None),
        ("SpotB", None),
        ("Yellow", None),
    ];
    let coloured = Some(PatternKind::Coloured);
    let without = |spots: &[&str]| -> Vec<(&str, Option<f32>)> {
        let kept = names.iter().filter(|(name, _)| !spots.contains(name));
        kept.copied().collect()
    };
    let (b, c) = (without(&["SpotA"]), without(&["SpotA", "SpotB"]));
    known(run(&text, "a"), Some((&names, true, coloured)), None);
    known(run(&text, "b"), Some((&b, true, coloured)), None);
    known(run(&text, "c"), Some((&c, true, coloured)), None);
}

/// The work is counted apart from what is kept, against 16 times the limit: to read a colour or
/// to look a list up is 1 unit, 4 for an ink and 1 for each 16 bytes of its name.
#[test]
fn work_is_bounded() {
    let turn = |at: usize| if at.is_multiple_of(2) { "/A" } else { "/B" };
    let in_turn = |count: usize| -> String {
        let of = |at: usize| format!("{} cs 1 scn 0 0 9 9 re f\n", turn(at));
        (0..count).map(of).collect()
    };
    let says_work = |text: &PageText| {
        let said = &text.warnings[0].text;
        assert!(said.contains("work"), "{said}");
    };

    // Two lists, met again by each show: 10 units, 1,600 allowed.
    let shows: String = (0..500)
        .map(|at| show(&format!("{} cs 1 scn", turn(at)), "a"))
        .collect();
    let text = bounded(&file("", &shows, &[]), 100, 500);
    says_work(&text);
    for (at, run) in text.runs.iter().enumerate() {
        assert_eq!(run.paints_known, at < 160, "show {at}");
    }

    // The paints of a coloured cell: 5 units each in two colours in turn, none in one colour.
    let painted = |content: &str| {
        let show = show("/Pattern cs /P scn", "a");
        file("/Pattern << /P 20 0 R >>", &show, &[cell(1, "", content)])
    };
    let text = bounded(&painted(&in_turn(500)), 100, 1);
    says_work(&text);
    unknown(run(&text, "a"));
    let one = format!("/A cs 1 scn {}", "0 0 9 9 re f ".repeat(500));
    let text = list(&painted(&one), Some(100));
    assert_eq!(text.warnings, []);
    let coloured = Some(PatternKind::Coloured);
    let a = Some((&[("SpotA", None)][..], false, coloured));
    known(run(&text, "a"), a, None);

    // An uncoloured cell painted in two colours in turn.
    let paintings: String = (0..200)
        .map(|at| match at % 2 {
            0 => "/UA cs 1 /U scn 0 0 9 9 re f\n",
            _ => "/UB cs 1 /U scn 0 0 9 9 re f\n",
        })
        .collect();
    let cells = [cell(2, "", &show("", "u"))];
    let text = bounded(
        &file("/Pattern << /U 20 0 R >>", &paintings, &cells),
        100,
        1,
    );
    says_work(&text);
    unknown(run(&text, "u"));

    // 40 cells one in another, 500 paints in the innermost: 2,500 units and not 40 times that,
    // 16,000 allowed.
    let cells: Vec<Vec<u8>> = (0..40)
        .map(|at| match at {
            39 => cell(1, "", &in_turn(500)),
            _ => cell(
                1,
                &format!("/Pattern << /P {} 0 R >>", 21 + at),
                "/Pattern cs /P scn 0 0 9 9 re f",
            ),
        })
        .collect();
    let show = show("/Pattern cs /P scn", "a");
    let doc = file("/Pattern << /P 20 0 R >>", &show, &cells);
    let text = list(&doc, Some(1000));
    assert_eq!(text.warnings, []);
    let both = [("SpotA", None), ("SpotB", None)];
    known(run(&text, "a"), Some((&both, false, coloured)), None);

    // Names of 60,000 bytes, 3,750 units each, are read once and not at each colour. The limit
    // holds what is kept: two lists, or two inks, their visit and their list (each about two
    // lists).
    let long = ["a", "b"].map(|letter| separation(&letter.repeat(60_000)));
    let spaces = format!("/ColorSpace << /A {} /B {} >>", long[0], long[1]);
    let shows: String = (0..200)
        .map(|at| self::show(&format!("{} cs 1 scn", turn(at)), "a"))
        .collect();
    let text = list(&page(&spaces, &shows, &[]), Some(2 * 3754));
    assert_eq!(text.warnings, []);
    assert!(text.runs.len() == 200 && text.runs.iter().all(|run| run.paints_known));
    let cells = [bare(1, &spaces, &in_turn(200))];
    let doc = page("/Pattern << /P 20 0 R >>", &show, &cells);
    let text = list(&doc, Some(4 * 2 * 3754));
    assert_eq!(text.warnings, []);
    assert!(run(&text, "a").paints_known);
}
