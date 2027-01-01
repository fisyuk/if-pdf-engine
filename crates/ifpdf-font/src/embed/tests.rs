//! T11: the substitution licence — by a test, without a code branch.

use super::budget::Budget;
use super::sfnt;
use crate::steps::{self, Step};
use crate::tests::{book, document, stream};

/// `fsType` (OS/2) allows embedding a subset: none of the bits 0x0002 (Restricted), 0x0100 (no
/// subsetting), 0x0200 (bitmap only) is set; 'preview and print' and 'edit' allow it (decision
/// 2026-11-30).
fn embeddable(fs_type: u16) -> bool {
    fs_type & (0x0002 | 0x0100 | 0x0200) == 0
}

fn fs_type(data: &[u8]) -> u16 {
    let t = sfnt::tables(data).expect("tables");
    let os2 = t.get(b"OS/2").expect("OS/2");
    u16::from_be_bytes([os2[8], os2[9]])
}

#[test]
fn fs_type_rule() {
    for v in [0x0002, 0x0100, 0x0200, 0x0102] {
        assert!(!embeddable(v), "{v:#06x}");
    }
    for v in [0, 0x0004, 0x0008] {
        assert!(embeddable(v), "{v:#06x}");
    }
}

#[test]
fn substitutes_are_embeddable() {
    for (file, bytes) in crate::fontmap::FILES {
        assert!(embeddable(fs_type(bytes)), "{file}");
    }
    let cjk = crate::cjk::bytes().expect("PDFE CJK Sans");
    assert!(embeddable(fs_type(&cjk)), "{}", crate::cjk::FILE);
}

/// Code spaces of a predefined CMap by its text in `ifpdf-content` (with the `usecmap` base).
fn codespace(name: &str) -> Vec<(String, String)> {
    let blob = ifpdf_content::cmap::blob().expect("CMap blob");
    let (_, at, len, _) = ifpdf_content::cmap::index()
        .find(|e| e.0 == name)
        .expect("CMap in the index");
    let text = String::from_utf8_lossy(&blob[at..at + len]).into_owned();
    let mut out = Vec::new();
    if let Some(i) = text.find("usecmap")
        && let Some(slash) = text[..i].rfind('/')
    {
        out.extend(codespace(text[slash + 1..i].trim()));
    }
    let mut rest = text.as_str();
    while let Some(b) = rest.find("begincodespacerange") {
        let after = &rest[b + "begincodespacerange".len()..];
        let e = after.find("endcodespacerange").expect("end of the spaces");
        let tokens: Vec<String> = after[..e]
            .split_whitespace()
            .map(str::to_uppercase)
            .collect();
        for pair in tokens.chunks(2) {
            out.push((pair[0].clone(), pair.get(1).cloned().unwrap_or_default()));
        }
        rest = &after[e..];
    }
    out
}

/// The code spaces of predefined CMaps — two parsings of the text give one; `ToUnicode` is
/// written only for a CMap where all code spaces are two bytes (ISO 32000-2 §9.10.3).
///
#[test]
fn predefined_two_byte_spaces() {
    let mut two = 0;
    for (name, ..) in ifpdf_content::cmap::index() {
        let spaces = codespace(name);
        let expect = spaces
            .iter()
            .all(|(lo, hi)| lo.len() == 6 && hi.len() == 6)
            .then(|| {
                spaces
                    .iter()
                    .map(|(lo, hi)| {
                        let v = |t: &str| u64::from_str_radix(&t[1..5], 16).expect("hex");
                        (v(lo), v(hi))
                    })
                    .collect::<Vec<_>>()
            });
        assert_eq!(super::cid::predefined_two_byte(name), expect, "{name}");
        two += usize::from(expect.is_some());
    }
    assert!(two >= 10, "two-byte CMaps: {two}");
    for name in [
        "GBK-EUC-H",
        "KSCms-UHC-H",
        "UniJIS-UTF16-H",
        "UniGB-UTF16-V",
    ] {
        assert_eq!(super::cid::predefined_two_byte(name), None, "{name}");
    }
}

/// Two pages; page 1 shows `hidden` in a form of a layer that is off, page 2 shows `shown`. `/F1` is a
/// Type0 font whose codes 0041 and 0042 are CID 100 with different characters in `/ToUnicode`, 0043 a
/// CID above [`super::dict::CID_MAX`]; `/F2` is Helvetica.
fn layered(hidden: &str, shown: &str) -> ifpdf_model::Document {
    let stream = |dict: &str, data: &str| {
        let length = data.len();
        format!("<< {dict} /Length {length} >>\nstream\n{data}\nendstream")
    };
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
                /CMapName /Test-H def /CMapType 1 def\n\
                1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
                3 begincidchar <0041> 100 <0042> 100 <0043> 70000 endcidchar\n\
                endcmap CMapName currentdict /CMap defineresource pop end end";
    let unicode = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
                   /CMapName /T def /CMapType 2 def\n\
                   1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
                   2 beginbfchar <0041> <4E00> <0042> <4E8C> endbfchar\n\
                   endcmap CMapName currentdict /CMap defineresource pop end end";
    let resources = "/Resources << /Font << /F1 4 0 R /F2 9 0 R >> /XObject << /X 10 0 R >> >>";
    let page = |contents: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents {contents} 0 R {resources} >>"
        )
    };
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [3 0 R] /D << /OFF [3 0 R] >> >> >>"
            .to_owned(),
        "<< /Type /Pages /Kids [11 0 R 13 0 R] /Count 2 >>".to_owned(),
        "<< /Type /OCG /Name (l) >>".to_owned(),
        "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding 5 0 R /ToUnicode 6 0 R \
         /DescendantFonts [7 0 R] >>"
            .to_owned(),
        stream("", cmap),
        stream("", unicode),
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /TestMincho /CIDSystemInfo << \
         /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor 8 0 R /DW 1000 >>"
            .to_owned(),
        "<< /Type /FontDescriptor /FontName /TestMincho /Flags 4 /FontBBox [0 -120 1000 880] \
         /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>"
            .to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_owned(),
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 99 99] /OC 3 0 R {resources}"),
            &format!("BT {hidden} Tj ET"),
        ),
        page(12),
        stream("", "/X Do"),
        page(14),
        stream("", &format!("BT {shown} Tj ET")),
    ];
    document(&objects)
}

/// Hidden text changes neither the glyph nor the embedding of the font shown text uses: another
/// code of the same CID, a CID no font can hold; a font of hidden text alone is embedded only with
/// [`super::Embed::with_unshown`].
#[test]
fn hidden_text_takes_nothing_from_shown_text() {
    let prepared = |hidden: &str, shown: &str, unshown: bool| {
        let order = super::Embed::new(Vec::new(), super::Unavailable::Keep).with_unshown(unshown);
        super::prepare(&layered(hidden, shown), &order, &super::Limits::default()).expect("a plan")
    };
    let programs = |prepared: &super::Prepared| -> Vec<Vec<u8>> {
        let programs = prepared.programs.iter();
        programs.map(|program| program.data.clone()).collect()
    };
    let shown = "/F1 9 Tf <0042>";
    for hidden in ["/F1 9 Tf <0041>", "/F1 9 Tf <0043>"] {
        let (off, on) = (
            prepared(hidden, shown, false),
            prepared(hidden, shown, true),
        );
        assert!(on.report.kept.is_empty(), "{hidden}: {:?}", on.report);
        assert_eq!(on.report.embedded.len(), 1, "{hidden}");
        assert!(programs(&off) == programs(&on), "{hidden}: the glyph");
    }
    let other = prepared("/F1 9 Tf <0042>", "/F1 9 Tf <0041>", true);
    let mine = prepared("/F1 9 Tf <0041>", shown, true);
    assert!(
        programs(&other) != programs(&mine),
        "the codes differ in the glyph"
    );

    let hidden = "/F2 9 Tf (a)";
    let (off, on) = (
        prepared(hidden, shown, false),
        prepared(hidden, shown, true),
    );
    let count = |prepared: &super::Prepared| prepared.report.embedded.len();
    assert_eq!((count(&off), count(&on)), (1, 2));
}

/// Pages of one content and `resources`, page `n` with `annots(n)` in `/Annots`, after the objects
/// `rest` from number 3 on; `catalog` are keys of the catalog.
fn paged(
    pages: usize,
    (catalog, resources, contents): (&str, &str, &str),
    annots: &dyn Fn(usize) -> String,
    rest: Vec<String>,
) -> ifpdf_model::Document {
    let first = 4 + rest.len();
    let kids: String = (0..pages)
        .map(|at| format!("{} 0 R ", first + at))
        .collect();
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>"),
    ];
    objects.extend(rest);
    objects.push(format!(
        "<< /Length {} >>\nstream\n{contents}\nendstream",
        contents.len()
    ));
    let contents = objects.len();
    objects.extend((0..pages).map(|at| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents {contents} 0 R \
             /Resources << {resources} >> /Annots [{}] >>",
            annots(at)
        )
    }));
    document(&objects)
}

const HELVETICA: &str =
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";

fn form(resources: &str, content: &str) -> String {
    format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources {resources} /Length {} >>\n\
         stream\n{content}\nendstream",
        content.len()
    )
}

fn square(normal: &str) -> String {
    format!("<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /AP << /N {normal} >> >> ")
}

/// The steps the search for the states of the annotations of page 1 asks for, and the states found.
fn searched(doc: &ifpdf_model::Document) -> (u64, usize) {
    let page = doc.page(1).expect("a page").expect("reads");
    let list = page.annotations_omitted().expect("the list reads").0.value;
    let mut states = super::UnshownStates::default();
    let (mut steps, mut found) = (0, 0);
    for annotation in &list {
        let mut spend = |asked| {
            steps += asked;
            true
        };
        let new = states.next(doc, page.resources(), annotation, &mut spend);
        found += new.expect("reads").expect("the steps are paid").len();
    }
    (steps, found)
}

/// A dictionary of states that many annotations name, a stream in it or not, is read once and each
/// entry paid for; one more time where another annotation shows another state.
#[test]
fn a_dictionary_of_states_that_many_annotations_share_is_read_once() {
    const ANNOTATIONS: usize = 60;
    const ENTRIES: usize = 1_000;
    let states: String = (0..ENTRIES - 2).map(|at| format!("/s{at} true ")).collect();
    let states = format!("<< {states} /On 4 0 R /Off 5 0 R >>");
    let empty = || form("<< >>", "n");
    for normal in ["3 0 R", "<< /N 3 0 R >>"] {
        let shared = normal.starts_with('3');
        let square = |state: &str| {
            let ap = if shared { "<< /N 3 0 R >>" } else { "3 0 R" };
            format!("<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 {state} /AP {ap} >> ")
        };
        let object = if shared {
            states.clone()
        } else {
            format!("<< /N {states} >>")
        };
        let read = |annots: String| {
            let rest = vec![object.clone(), empty(), empty()];
            searched(&paged(1, ("", "", "n"), &|_| annots.clone(), rest))
        };
        let one = square("/AS /On").repeat(ANNOTATIONS);
        assert_eq!(read(one.clone()), (ENTRIES as u64, 1));
        let both = one + &square("/AS /Off").repeat(ANNOTATIONS);
        assert_eq!(read(both), (2 * ENTRIES as u64, 2));
        assert_eq!(read(square("").repeat(ANNOTATIONS)), (ENTRIES as u64, 2));
    }
}

/// The search of the embedding stops where its limit is spent: a state after that place adds no
/// font.
#[test]
fn the_search_of_the_embedding_stops_at_its_limit() {
    const ENTRIES: usize = 1_000;
    let states: String = (0..ENTRIES).map(|at| format!("/s{at} true ")).collect();
    let limits = ifpdf_content::Limits {
        items: 10 * ENTRIES,
        ..ifpdf_content::Limits::default()
    };
    let fonts = |pages: usize| {
        let annots = |at: usize| match at + 1 == pages {
            true => square("<< /On 5 0 R >>"),
            false => square("3 0 R"),
        };
        let rest = vec![
            format!("<< {states} >>"),
            HELVETICA.to_owned(),
            form("<< /Font << /H 4 0 R >> >>", "BT /H 9 Tf (a) Tj ET"),
        ];
        let doc = paged(pages, ("", "", "n"), &annots, rest);
        let mut budget = Budget::new(usize::MAX);
        let pass = super::scan::pass(&doc, &limits, true, &mut budget);
        let (_, all, _) = pass.expect("a pass");
        all.fonts.len()
    };
    assert_eq!((fonts(5), fonts(20)), (1, 0));
}

/// A large `/Font` that many forms share, itself or by their resources, is walked and paid for
/// once.
#[test]
fn a_font_dictionary_that_many_forms_share_is_walked_once() {
    const FORMS: usize = 50;
    const FONTS: usize = 300;
    let fonts: String = (0..FONTS).map(|at| format!("/f{at} 4 0 R ")).collect();
    for (shared, own) in [
        (format!("<< {fonts} >>"), "<< /Font 3 0 R >>"),
        (format!("<< /Font << {fonts} >> >>"), "3 0 R"),
    ] {
        let mut rest = vec![shared, HELVETICA.to_owned()];
        rest.extend((0..FORMS).map(|_| form(own, "n")));
        let annots: String = (0..FORMS)
            .map(|at| square(&format!("<< /On {} 0 R >>", at + 5)))
            .collect();
        let doc = paged(1, ("", "", "n"), &|_| annots.clone(), rest);
        assert_eq!(searched(&doc), ((FORMS + FONTS) as u64, FORMS), "{own}");
    }
}

/// What a page hides is merged before the next page is run: beside the shown content and the sum
/// the fonts of one page are held.
#[test]
fn the_fonts_of_one_hidden_page_are_held_at_a_time() {
    let layer = "/OCProperties << /OCGs [3 0 R] /D << /OFF [3 0 R] >> >>";
    let rest = vec![
        "<< /Type /OCG /Name (l) >>".to_owned(),
        HELVETICA.to_owned(),
    ];
    let resources = "/Font << /H 4 0 R >> /Properties << /L 3 0 R >>";
    let contents = "/OC /L BDC BT /H 9 Tf (a) Tj ET EMC";
    let doc = paged(20, (layer, resources, contents), &|_| String::new(), rest);
    super::scan::held::most();
    let limits = ifpdf_content::Limits::default();
    let mut budget = Budget::new(usize::MAX);
    let pass = super::scan::pass(&doc, &limits, true, &mut budget);
    let (shown, all, _) = pass.expect("a pass");
    assert!(shown.is_some() && all.fonts.len() == 1);
    assert_eq!(super::scan::held::most(), 3);
}

/// Each of `fonts` shown with `text` on `pages` pages, 1-based objects from 3 on: the fonts, then
/// `rest`.
fn showing(
    pages: usize,
    fonts: &[String],
    text: &dyn Fn(usize) -> String,
    rest: &[String],
) -> ifpdf_model::Document {
    let names: String = (0..fonts.len())
        .map(|n| format!("/F{n} {} 0 R ", 3 + n))
        .collect();
    let content = |page: usize| -> String {
        let shown = (0..fonts.len()).map(|n| format!("BT /F{n} 9 Tf {} Tj ET ", text(page)));
        shown.collect()
    };
    let pages: Vec<(String, String)> = (0..pages)
        .map(|page| (format!("/Font << {names} >>"), content(page)))
        .collect();
    book("", &pages, &[fonts, rest].concat())
}

fn letter(_: usize) -> String {
    "(a)".to_owned()
}

/// A simple font without a program, with the descriptor `descriptor`.
fn simple(descriptor: usize) -> String {
    format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding \
         /FontDescriptor {descriptor} 0 R >>"
    )
}

/// A descriptor with the entries `more`.
fn descriptor(more: &str) -> String {
    format!(
        "<< /Type /FontDescriptor /FontName /Arial /Flags 32 /FontBBox [0 -200 1000 900] \
         /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 {more} >>"
    )
}

/// A foreign array of `n` numbers.
fn numbers(n: usize) -> String {
    let items: String = (0..n).map(|v| format!("{} ", v % 1000)).collect();
    format!("[{items}]")
}

/// A Type0 font without a program: the CMap and the CIDFont, with the entries `more`.
fn type0(cmap: &str, child: usize, more: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding {cmap} \
         /DescendantFonts [{child} 0 R] {more} >>"
    )
}

/// Its CIDFont, with the descriptor `descriptor`.
fn cid_font(descriptor: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /TestMincho /CIDSystemInfo << \
         /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor {descriptor} /DW 1000 >>"
    )
}

/// A CMap of two-byte codes with the sections `body`.
fn cmap(body: &str) -> String {
    stream(
        "",
        &format!(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
             1 begincodespacerange <0000> <FFFF> endcodespacerange\n{body}\n\
             endcmap CMapName currentdict /CMap defineresource pop end end"
        ),
    )
}

fn keep() -> super::Embed {
    super::Embed::new(Vec::new(), super::Unavailable::Keep)
}

fn embedded(doc: &mut ifpdf_model::Document) -> super::Report {
    let report = super::run(doc, &keep(), &super::Limits::default()).expect("embeds");
    assert!(report.kept.is_empty(), "{:?}", report.kept);
    report
}

/// The owners of a shared object are looked at once, not once for each font.
#[test]
fn the_owners_of_a_shared_descriptor_are_counted_once() {
    const FONTS: usize = 300;
    let fonts = vec![simple(3 + FONTS); FONTS];
    let mut doc = showing(1, &fonts, &letter, &[descriptor("")]);
    steps::take(Step::Owners);
    assert_eq!(embedded(&mut doc).embedded.len(), FONTS);
    let owners = steps::take(Step::Owners);
    assert!(owners <= 4 * FONTS, "{owners}");
}

/// The unreachable of a font whose `/FontFile`, no stream, is object 5: `lost` are the objects from
/// there on, `living` an entry of the catalog.
fn unreachable(living: &str, lost: &[String]) -> usize {
    let rest = [&[simple(4), descriptor("/FontFile 5 0 R")][..], lost].concat();
    let page = (
        "/Font << /F 3 0 R >>".to_owned(),
        "BT /F 9 Tf (a) Tj ET".to_owned(),
    );
    embedded(&mut book(living, &[page], &rest)).unreachable
}

/// A chain behind a removed object is counted to its end, each owner looked at once.
#[test]
fn a_chain_of_lost_objects_is_walked_once() {
    const LOST: usize = 300;
    let mut chain: Vec<String> = (1..LOST)
        .map(|n| format!("<< /Next {} 0 R >>", 5 + n))
        .collect();
    chain.push("<< >>".to_owned());
    steps::take(Step::Owners);
    assert_eq!(unreachable("", &chain), LOST);
    let owners = steps::take(Step::Owners);
    assert!(owners <= 4 * LOST, "{owners}");
}

/// An object that a lost one names twice and a living one once is not lost, nor is a ring of two
/// behind a lost object.
#[test]
fn a_living_owner_and_a_ring_keep_an_object() {
    let twice = ["<< /A [6 0 R 6 0 R] >>".to_owned(), "<< >>".to_owned()];
    assert_eq!(unreachable("", &twice), 2, "without the living owner");
    assert_eq!(unreachable("/Keep 6 0 R", &twice), 1);
    let ring = [6, 7, 6].map(|next| format!("<< /Next {next} 0 R >>"));
    assert_eq!(unreachable("", &ring), 1);
}

/// A round after the first goes only through the CIDs with one more first code.
#[test]
fn the_rounds_of_a_cid_font_take_only_the_cids_that_have_one() {
    const CIDS: usize = 300;
    const PAGES: usize = 40;
    let codes: String = (0..PAGES)
        .map(|n| format!("<{:04X}> 100 ", 0x1000 + n))
        .collect();
    let map = cmap(&format!(
        "1 begincidrange <0000> <01FF> 0 endcidrange {PAGES} begincidchar {codes} endcidchar"
    ));
    let text = |page: usize| -> String {
        let all = (1..=CIDS).filter(|_| page == 0);
        let all: String = all.map(|code| format!("{code:04X}")).collect();
        format!("<{:04X}{all}>", 0x1000 + page)
    };
    let rest = [map, cid_font("6 0 R"), descriptor("")];
    let mut doc = showing(PAGES, &[type0("4 0 R", 5, "")], &text, &rest);
    steps::take(Step::Owners);
    assert_eq!(embedded(&mut doc).embedded.len(), 1);
    let owners = steps::take(Step::Owners);
    assert!(owners <= 400, "{owners}");
}

/// A page for each of `pages`, which shows a text with the font object of that number; the pages from
/// `shown` on in a form of a layer that is off. `rest` are the objects from number 4 on.
fn leaves(pages: &[(usize, String)], shown: usize, rest: &[String]) -> ifpdf_model::Document {
    let mut objects = vec!["<< /Type /OCG /Name (l) >>".to_owned()];
    objects.extend_from_slice(rest);
    let mut leaves = Vec::new();
    for (at, (font, text)) in pages.iter().enumerate() {
        let fonts = format!("/Font << /F {font} 0 R >>");
        let text = format!("BT /F 9 Tf {text} Tj ET");
        leaves.push(if at < shown {
            (fonts, text)
        } else {
            let form = "/Type /XObject /Subtype /Form /BBox [0 0 99 99] /OC 3 0 R";
            objects.push(stream(&format!("{form} /Resources << {fonts} >>"), &text));
            let form = format!("/XObject << /X {} 0 R >>", 2 + objects.len());
            (form, "/X Do".to_owned())
        });
    }
    let catalog = "/OCProperties << /OCGs [3 0 R] /D << /OFF [3 0 R] >> >>";
    book(catalog, &leaves, &objects)
}

/// A budget that a few of the fonts of the tests below fit in and 40 of them do not.
const SMALL: usize = 256 << 10;
const PAGES: usize = 40;

/// What the pass over `doc` answers with the budget `SMALL`: whether the hidden content is beside the
/// shown one, and the fonts.
fn small(doc: &ifpdf_model::Document) -> Result<(bool, usize), super::Error> {
    let limits = ifpdf_content::Limits::default();
    let (shown, all, _) = super::scan::pass(doc, &limits, true, &mut Budget::new(SMALL))?;
    Ok((shown.is_some(), all.fonts.len()))
}

/// 40 pages with a font each, the objects from 4 on, which `font` makes of its page; then `rest`.
fn a_font_each(
    font: &dyn Fn(usize) -> String,
    text: &str,
    rest: &[String],
) -> ifpdf_model::Document {
    let fonts: Vec<String> = (0..PAGES).map(font).collect();
    let pages: Vec<(usize, String)> = (0..PAGES).map(|n| (4 + n, text.to_owned())).collect();
    leaves(&pages, PAGES, &[fonts.as_slice(), rest].concat())
}

/// A simple font with the foreign array of 1,000 numbers and the entries `more`.
fn heavy(more: &str) -> String {
    simple(4 + PAGES).replace(">>", &format!("/Foreign {} {more} >>", numbers(1_000)))
}

/// `count` CIDs from `from` on, as two-byte codes.
fn cids(from: usize, count: usize) -> String {
    let codes: String = (from..from + count)
        .map(|cid| format!("{cid:04X}"))
        .collect();
    format!("<{codes}>")
}

/// Each part of what the pass keeps is paid for: the weight of a font, the object it lies in, its
/// CMap, the pairs of CIDs and codes.
#[test]
fn what_the_pass_keeps_is_held_to_the_budget() {
    let widths = "/FirstChar 0 /LastChar 999 /Widths 45 0 R >>";
    let weights = a_font_each(
        &|_| simple(4 + PAGES).replace(">>", widths),
        "(a)",
        &[descriptor(""), numbers(1_000)],
    );
    let objects = a_font_each(&|_| heavy(""), "(a)", &[descriptor("")]);
    let ranges: String = (0..500)
        .map(|n| format!("<{:04X}> <{:04X}> {} ", 4 * n, 4 * n + 1, 7 * n))
        .collect();
    let maps = vec![cmap(&format!("500 begincidrange {ranges} endcidrange")); PAGES];
    let child = [cid_font("45 0 R"), descriptor("")];
    let maps = a_font_each(
        &|n| type0(&format!("{} 0 R", 46 + n), 4 + PAGES, ""),
        "<0001>",
        &[child.as_slice(), &maps].concat(),
    );
    let pages: Vec<(usize, String)> = (0..PAGES).map(|n| (4, cids(1 + 250 * n, 250))).collect();
    let font = [
        type0("/Identity-H", 5, ""),
        cid_font("6 0 R"),
        descriptor(""),
    ];
    let pairs = leaves(&pages, PAGES, &font);
    for (what, doc) in [
        ("weights", weights),
        ("objects", objects),
        ("maps", maps),
        ("pairs", pairs),
    ] {
        let error = small(&doc).expect_err(what);
        assert_eq!(error.code, super::LIMIT, "{what}: {error}");
        assert!(error.text.ends_with(": 262144"), "{what}: {error}");
        assert_eq!(error.fonts.len(), 1, "{what}");
    }
}

/// What the pass has already, what fonts share, what a page or a hidden page gave back and a font
/// with its program are not paid for.
#[test]
fn what_the_pass_does_not_keep_is_free() {
    let font = [
        type0("/Identity-H", 5, ""),
        cid_font("6 0 R"),
        descriptor(""),
    ];
    let pages = vec![(4, cids(1, 250)); PAGES];
    let again = leaves(&pages, PAGES, &font);
    assert_eq!(small(&again).expect("the same CIDs"), (false, 1));
    let hidden = leaves(&pages, 1, &font);
    assert_eq!(small(&hidden).expect("the same hidden CIDs"), (true, 1));
    let map = a_font_each(
        &|_| type0("/90ms-RKSJ-H", 4 + PAGES, ""),
        "<41>",
        &[cid_font("45 0 R"), descriptor("")],
    );
    assert_eq!(small(&map).expect("one CMap"), (false, PAGES));
    let program = descriptor("/FontFile2 45 0 R");
    let programs = a_font_each(&|_| heavy(""), "(a)", &[program, stream("", "x")]);
    assert_eq!(small(&programs).expect("programs"), (false, 0));
}

/// Hidden content over the budget is left out, all of it, and the shown font is embedded.
#[test]
fn hidden_content_over_the_budget_gives_way() {
    let fonts: Vec<String> = (0..PAGES)
        .map(|n| if n == 0 { simple(4 + PAGES) } else { heavy("") })
        .collect();
    let pages: Vec<(usize, String)> = (0..PAGES).map(|n| (4 + n, "(a)".to_owned())).collect();
    let doc = leaves(&pages, 1, &[fonts.as_slice(), &[descriptor("")]].concat());
    let embed = keep().with_unshown(true);
    let limits = super::Limits::default();
    let prepared = super::prepare_within(&doc, &embed, &limits, Budget::new(SMALL));
    let report = prepared.expect("the shown font").report;
    let fonts: Vec<_> = report.embedded.iter().map(|font| font.font).collect();
    assert_eq!(fonts, [Some(ifpdf_model::ObjId::new(4, 0))]);
}

/// The budget grows with the bytes of the files that the document comes from, not with what their
/// object streams decode to.
#[test]
fn the_budget_grows_with_the_sources() {
    let grown = |bytes: usize| Budget::grown(1_000, bytes).total();
    assert_eq!(grown(0), 1_000);
    assert_eq!(grown(1 << 20), 1_000 + (1 << 29));
    assert_eq!(grown(8 << 20), 1_000 + (1 << 31));

    let font = [
        simple(4),
        descriptor(&format!("/Foreign {}", numbers(5_000))),
    ];
    let packed = ifpdf_model::SaveOptions {
        layout: ifpdf_model::Layout::Compact,
        ..ifpdf_model::SaveOptions::default()
    };
    let source = showing(1, &font[..1], &letter, &font[1..]).save(&packed);
    let source = source.expect("saves").bytes;
    let length = source.len();
    let source = ifpdf_model::Document::open(source, &ifpdf_model::Limits::default()).unwrap();
    assert!(source.store().text_room() > 2 * length, "packed");
    let mut doc = showing(1, &font[..1], &letter, &font[1..]);
    let own = doc.store().file().expect("a file").bytes().len();
    let mut transfer = ifpdf_model::Transfer::new(&source);
    transfer.pages(&mut doc, &[1], 2).expect("a page");
    let limits = super::Limits::default();
    assert_eq!(
        Budget::of(&doc, &limits).total(),
        limits.content.held + 512 * (own + length)
    );
}

/// A document of 40 fonts that share a descriptor with a foreign array of 5,000 numbers: simple ones,
/// or Type0 ones on one CIDFont with the descriptor written in it. The number and the path of the array
/// come with it.
fn shared_arrays() -> [(ifpdf_model::Document, u32, &'static [&'static [u8]]); 2] {
    let long = descriptor(&format!("/Foreign {}", numbers(5_000)));
    let simple = showing(
        1,
        &vec![simple(43); 40],
        &letter,
        std::slice::from_ref(&long),
    );
    let fonts = vec![type0("/Identity-H", 43, ""); 40];
    let cid = showing(1, &fonts, &|_| "<0400>".to_owned(), &[cid_font(&long)]);
    [
        (simple, 43, &[b"Foreign"]),
        (cid, 43, &[b"FontDescriptor", b"Foreign"]),
    ]
}

/// What is written once is copied once, however many fonts share it, and a key the engine does not
/// know stays.
#[test]
fn a_shared_descriptor_is_copied_once() {
    let mut copied = Vec::new();
    for (mut doc, number, path) in shared_arrays() {
        steps::take(Step::Copied);
        assert_eq!(embedded(&mut doc).embedded.len(), 40);
        copied.push(steps::take(Step::Copied));
        let object = doc.value(ifpdf_model::ObjId::new(number, 0));
        let mut value = object.expect("reads").expect("is there");
        for key in path {
            value = value.key(key).expect("the key stays");
        }
        assert!(value.item(4_999).is_some(), "{number}: the array");
    }
    assert!(copied.iter().all(|&bytes| bytes < 500_000), "{copied:?}");
}

/// A budget of 1 MiB: a few copies of a descriptor of [`shared_arrays`].
const MIDDLE: usize = 1 << 20;

/// The fonts embedded with [`MIDDLE`], hidden ones too.
fn middle(doc: &ifpdf_model::Document) -> Result<Vec<Option<u32>>, super::Error> {
    let embed = keep().with_unshown(true);
    let limits = super::Limits::default();
    let prepared = super::prepare_within(doc, &embed, &limits, Budget::new(MIDDLE))?;
    let fonts = prepared.report.embedded.iter();
    Ok(fonts.map(|font| font.font.map(|id| id.num)).collect())
}

/// A page each for 41 fonts of different encodings on one descriptor with a foreign array of 5,000
/// numbers, so that each has a program and a descriptor of its own.
fn encodings(shown: usize) -> ifpdf_model::Document {
    let font = |n: usize| {
        let name = format!("/Encoding << /Differences [97 /uni{:04X}] >>", 0x41 + n);
        simple(45).replace("/Encoding /WinAnsiEncoding", &name)
    };
    let fonts: Vec<String> = (0..=PAGES).map(font).collect();
    let pages: Vec<(usize, String)> = (0..=PAGES).map(|n| (4 + n, "(a)".to_owned())).collect();
    let long = descriptor(&format!("/Foreign {}", numbers(5_000)));
    leaves(&pages, shown, &[fonts.as_slice(), &[long]].concat())
}

/// A copy is paid for before it is made, one for what is written once.
#[test]
fn the_copies_of_a_plan_are_held_to_the_budget() {
    for (doc, number, _) in shared_arrays() {
        assert_eq!(middle(&doc).expect("one copy").len(), 40, "{number}");
    }
    let error = middle(&encodings(PAGES + 1)).expect_err("41 copies");
    assert_eq!(error.code, super::LIMIT, "{error}");
    assert!(error.text.ends_with(": 1048576"), "{error}");
}

/// The made `/ToUnicode` of simple fonts is kept and paid for once for each content, with its place
/// in the table.
#[test]
fn an_equal_tounicode_is_kept_once() {
    let mut budget = Budget::new(MIDDLE);
    let mut maps = super::Maps::default();
    let map = |last: u8| -> super::Characters { (0..=last).map(|c| (c, u32::from(c))).collect() };
    let mut keep = |last: u8| {
        let kept = maps.keep(map(last), &mut budget, None).expect("fits");
        (kept, budget.used())
    };
    let (first, one) = keep(199);
    assert!(one > 200 * 24, "{one}");
    let (second, same) = keep(199);
    assert!(std::sync::Arc::ptr_eq(&first, &second));
    assert_eq!(same, one);
    let (other, two) = keep(99);
    assert_eq!((other.len(), two - one), (100, one - 100 * 24));

    // The maps of 200 fonts, some 220 entries each, would take the whole budget.
    let doc = showing(1, &vec![simple(203); 200], &letter, &[descriptor("")]);
    assert_eq!(middle(&doc).expect("one map").len(), 200);
}

/// Where the plan over the hidden content is over the budget, the shown content is planned alone,
/// with what the hidden one was charged given back.
#[test]
fn a_plan_over_the_budget_falls_back_to_the_shown_fonts() {
    assert_eq!(middle(&encodings(1)).expect("the shown font"), [Some(4)]);
    const HIDDEN: usize = 14;
    let mut objects = vec![
        simple(5),
        descriptor(&format!("/Foreign {}", numbers(8_500))),
    ];
    let mut pages = vec![(4, "(a)".to_owned())];
    for n in 0..HIDDEN {
        let font = simple(6).replace(">>", &format!("/Foreign {} >>", numbers(1_000)));
        pages.push((7 + n, "(a)".to_owned()));
        objects.extend((n == 0).then(|| descriptor("")));
        objects.push(font);
    }
    let doc = leaves(&pages, 1, &objects);
    let mut budget = Budget::new(MIDDLE);
    let content = ifpdf_content::Limits::default();
    let (shown, _, hidden) = super::scan::pass(&doc, &content, true, &mut budget).expect("a pass");
    assert!(
        shown.is_some() && hidden > MIDDLE / 2,
        "{hidden}: the pass takes most"
    );
    assert_eq!(middle(&doc).expect("the shown font"), [Some(4)]);
}

/// The fonts of one plan parse a shared `/Encoding` once.
#[test]
fn the_fonts_of_a_plan_parse_a_shared_object_once() {
    let names: String = (0..256)
        .map(|n| format!("/uni{:04X} ", 0x100 + n))
        .collect();
    let encoding = format!("<< /Differences [0 {names}] >>");
    let font = simple(24).replace("/WinAnsiEncoding", "23 0 R");
    let mut doc = showing(1, &vec![font; 20], &letter, &[encoding, descriptor("")]);
    steps::take(Step::Walked);
    assert_eq!(embedded(&mut doc).embedded.len(), 20);
    assert_eq!(steps::take(Step::Walked), 257);
}

/// So does a `/ToUnicode`, and the rounds of a CID font are no new plan.
#[test]
fn the_fonts_and_rounds_of_a_plan_parse_a_tounicode_once() {
    let map = cmap("2 begincidchar <0041> 100 <0042> 100 endcidchar");
    let unicode = cmap("2 beginbfchar <0041> <4E00> <0042> <4E00> endbfchar");
    let fonts = vec![type0("5 0 R", 7, "/ToUnicode 6 0 R"); 2];
    let rest = [map, unicode, cid_font("8 0 R"), descriptor("")];
    let text = |page: usize| format!("<{:04X}>", 0x41 + page);
    let mut doc = showing(2, &fonts, &text, &rest);
    steps::take(Step::Decoded);
    assert_eq!(embedded(&mut doc).embedded.len(), 2);
    assert_eq!(steps::take(Step::Decoded), 1);
}

/// The shared memory of a plan is no reason to refuse: past the limit of one font it is emptied.
///
#[test]
fn the_memory_of_a_plan_refuses_no_font() {
    const NAME: usize = 1_000;
    let long = |n: usize| {
        let names: String = (0..256)
            .map(|code| format!("/n{n}{code:0>NAME$} "))
            .collect();
        format!("<< /Differences [0 {names}] >>")
    };
    let limits = super::Limits {
        font: crate::Limits {
            // One font has its names in it more than once, the lists of all are over it.
            held: 4 * 256 * NAME,
            ..crate::Limits::default()
        },
        ..super::Limits::default()
    };
    // Each `/Encoding` is an object: a direct one is not in the memory.
    let font = |n: usize| simple(11).replace("/WinAnsiEncoding", &format!("{} 0 R", 11 + n));
    let fonts: Vec<String> = (1..=8).map(font).collect();
    let mut rest = vec![descriptor("")];
    rest.extend((1..=8).map(long));
    let doc = showing(1, &fonts, &letter, &rest);
    let prepared = super::prepare(&doc, &keep(), &limits).expect("a plan");
    assert_eq!(prepared.report.embedded.len(), 8, "{:?}", prepared.report);
}

/// The CIDs picked on a page are paid for until its end, and hidden content for the copy of the
/// shown pass that it goes beside.
#[test]
fn the_pass_pays_for_its_picks_and_its_copy() {
    // 32 bytes for a CID picked on the page, 64 for a kept pair of a CID and a code.
    const CIDS: usize = 300;
    let font = [
        type0("/Identity-H", 5, ""),
        cid_font("6 0 R"),
        descriptor(""),
    ];
    let limits = ifpdf_content::Limits::default();
    let page = |from: usize, count: usize| (4, cids(from, count));
    // The first page is shown, a second one hidden.
    let pass = |pages: &[(usize, String)], total: usize| {
        let mut budget = Budget::new(total);
        let doc = leaves(pages, 1, &font);
        let (_, _, hidden) = super::scan::pass(&doc, &limits, true, &mut budget)?;
        Ok::<_, super::Error>((budget.used(), hidden))
    };
    let (one, _) = pass(&[page(1, 1)], usize::MAX).expect("a CID");
    let shown = [page(1, CIDS)];
    let (used, hidden) = pass(&shown, usize::MAX).expect("a page");
    assert_eq!((used - one, hidden), (64 * (CIDS - 1), 0));
    assert!(pass(&shown, used + 32 * CIDS).is_ok());
    let error = pass(&shown, used + 32 * CIDS - 1).expect_err("the picks");
    assert_eq!(error.code, super::LIMIT, "{error}");
    let both = [page(1, CIDS), page(1 + CIDS, 1)];
    let (_, hidden) = pass(&both, usize::MAX).expect("a hidden page");
    assert_eq!(hidden, 64 * CIDS + 64, "the copy and the new CID");
}

/// A plan is charged for all that it keeps of its fonts, to the byte: what is in
/// [`super::Prepared`], and the records it is made from.
#[test]
fn a_plan_pays_for_all_that_it_keeps() {
    const CIDS: usize = 100;
    const PAGES: usize = 4;
    // The map of a CID font has CID 0 beside those shown.
    // Each has a `/ToUnicode`, so that none is made: `an_equal_tounicode_is_kept_once` has that one.
    let unicode = || cmap("1 beginbfchar <0001> <4E00> endbfchar");
    let bare = simple(0).replace("/FontDescriptor 0 0 R", "/ToUnicode 4 0 R");
    let bare = showing(1, &[bare], &letter, &[unicode()]);
    let rest = [cid_font("5 0 R"), descriptor(""), unicode()];
    let text = |page: usize| cids(1 + CIDS * page, CIDS);
    let cid = type0("/Identity-H", 4, "/ToUnicode 6 0 R");
    let cid = showing(PAGES, &[cid], &text, &rest);
    for (what, doc, made, mapped) in [("bare", bare, 1, 0), ("cid", cid, 0, 1 + CIDS * PAGES)] {
        let limits = super::Limits::default();
        let plan = |total| super::prepare_within(&doc, &keep(), &limits, Budget::new(total));
        let mut pass = Budget::new(usize::MAX);
        super::scan::pass(&doc, &limits.content, false, &mut pass).expect("a pass");
        steps::take(Step::Copied);
        let prepared = plan(usize::MAX).expect("a plan");
        let copied = steps::take(Step::Copied);

        let [font] = prepared.report.embedded.as_slice() else {
            panic!("{what}: {:?}", prepared.report);
        };
        let streams: usize = prepared.streams.iter().map(Vec::len).sum();
        let array = 256 * (size_of::<ifpdf_model::Object>() + 16);
        let new = prepared.plans.iter().filter_map(|plan| match &plan.desc {
            super::Desc::Own(new) => Some(ifpdf_content::dict_bytes(new)),
            _ => None,
        });
        let new: Vec<usize> = new.collect();
        assert_eq!((prepared.widths.len(), new.len()), (made, made), "{what}");
        assert_eq!(streams > 0, mapped > 0, "{what}");
        // The name and the lists are in the record of the font and in the report.
        let lists = font.notdef.len() + font.empty.len() + 4 * font.empty_cids.len();
        let records = size_of::<super::Ready<'_>>()
            + size_of::<super::Plan>()
            + size_of::<super::Embedded>()
            + 2 * (font.name.len() + lists);
        let kept = copied + streams + made * array + new.iter().sum::<usize>();
        let total = pass.used() + kept + records + super::ENTRY * mapped;
        assert!(plan(total).is_ok(), "{what}: {total}");
        let error = plan(total - 1).expect_err(what);
        assert_eq!(error.code, super::LIMIT, "{what}: {error}");
    }
}
