//! Copies of the `pdfe-doc` cases (`xref_stream/tests.rs`, `xref_stream/chain/tests.rs`) at the
//! `File` level: the same inputs, the expectation is the live entries and their bodies.
//!
//!
use super::*;
use Row::{At, Free, Packed};

const INCREMENTAL: &[u8] = include_bytes!("../../../tests/fixtures/qpdf/incremental-1.pdf");
const HYBRID: &[u8] = include_bytes!("../../../tests/fixtures/qpdf/hybrid-xref.pdf");

fn live(file: &File) -> BTreeSet<ObjId> {
    snapshot(file).into_keys().collect()
}

fn ids(objects: &[(u32, u16)]) -> BTreeSet<ObjId> {
    objects
        .iter()
        .map(|(number, generation)| ObjId::new(*number, *generation))
        .collect()
}

fn four(page3: &[u8], paint: &[u8]) -> Vec<(u32, u16, Vec<u8>)> {
    vec![
        (1, 0, CATALOG.to_vec()),
        (2, 0, PAGES.to_vec()),
        (3, 0, page3.to_vec()),
        (4, 0, paint.to_vec()),
    ]
}

fn flat_of(version: &str, objects: &[(u32, u16, Vec<u8>)]) -> Vec<u8> {
    let borrowed = objects
        .iter()
        .map(|(number, generation, body)| (*number, *generation, body.as_slice()))
        .collect::<Vec<_>>();
    flat(version, &borrowed)
}

#[test]
fn classic_revisions_take_latest_contents_and_added_object() {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    let blue = file.obj(4, 0, &paint(BLUE));
    let second = file.table(
        &[(4, At(blue, 0))],
        &format!("/Size 5 /Root 1 0 R /Prev {first}"),
    );
    file.startxref(second);
    let state = file.obj(5, 0, STATE);
    let page3 = page("4 0 R", "/Resources << /ExtGState << /G 5 0 R >> >>");
    let page_at = file.obj(3, 0, &page3);
    let third = file.table(
        &[(3, At(page_at, 0)), (5, At(state, 0))],
        &format!("/Size 6 /Root 1 0 R /Prev {second}"),
    );
    file.startxref(third);
    let mut objects = four(&page3, &paint(BLUE));
    objects.push((5, 0, STATE.to_vec()));
    let opened = assert_latest(&file.0, &flat_of("1.4", &objects));
    assert_eq!(opened.index().revisions.len(), 3);
    assert!(opened.warnings().is_empty(), "{:?}", opened.warnings());
}

/// Revisions in the spirit of `incremental-1.pdf`: 4 is deleted by the entry `4 1 f`, then, if
/// `revived` is given, number 4 is taken by generation 1, and the page refers to `revived`.
fn deletion(revived: Option<&str>) -> (Vec<u8>, Vec<u8>) {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    let second = file.table(
        &[(0, Free(65535)), (4, Free(1))],
        &format!("/Size 5 /Root 1 0 R /Prev {first}"),
    );
    file.startxref(second);
    let Some(contents) = revived else {
        return (file.0, Vec::new());
    };
    let array = file.obj(4, 1, b"[6 0 R]");
    let blue = file.obj(6, 0, &paint(BLUE));
    let page3 = page(contents, "");
    let page_at = file.obj(3, 0, &page3);
    let third = file.table(
        &[(3, At(page_at, 0)), (4, At(array, 1)), (6, At(blue, 0))],
        &format!("/Size 7 /Root 1 0 R /Prev {second}"),
    );
    file.startxref(third);
    let expected = flat_of(
        "1.4",
        &[
            (1, 0, CATALOG.to_vec()),
            (2, 0, PAGES.to_vec()),
            (3, 0, page3),
            (4, 1, b"[6 0 R]".to_vec()),
            (6, 0, paint(BLUE)),
        ],
    );
    (file.0, expected)
}

#[test]
fn free_entry_deletes_and_new_generation_reuses_number() {
    let (pdf, expected) = deletion(Some("4 1 R"));
    let file = assert_latest(&pdf, &expected);
    assert_eq!(live(&file), ids(&[(1, 0), (2, 0), (3, 0), (4, 1), (6, 0)]));
}

#[test]
fn stream_sections_each_indexing_itself() {
    let mut file = Builder::new("1.7");
    let rows = file.base(RED);
    let first = file.stream(5, &rows, "/Size 6 /Root 1 0 R", true);
    file.startxref(first);
    let blue = file.obj(4, 0, &paint(BLUE));
    let second = file.stream(
        6,
        &[(4, At(blue, 0))],
        &format!("/Size 7 /Root 1 0 R /Prev {first}"),
        true,
    );
    file.startxref(second);
    let expected = flat_of("1.7", &four(&page("4 0 R", ""), &paint(BLUE)));
    let opened = assert_latest(&file.0, &expected);
    assert_eq!(live(&opened), ids(&[(1, 0), (2, 0), (3, 0), (4, 0)]));
    assert_eq!(
        opened.index().entries.get(&5),
        Some(&Entry::Service { r#gen: 0 })
    );
}

#[test]
fn mixed_chain_of_tables_and_stream() {
    let mut file = Builder::new("1.5");
    let rows = file.base(RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    let blue = file.obj(4, 0, &paint(BLUE));
    let second = file.stream(
        5,
        &[(4, At(blue, 0))],
        &format!("/Size 6 /Root 1 0 R /Prev {first}"),
        true,
    );
    file.startxref(second);
    let green = file.obj(4, 0, &paint(GREEN));
    let third = file.table(
        &[(4, At(green, 0))],
        &format!("/Size 6 /Root 1 0 R /Prev {second}"),
    );
    file.startxref(third);
    let expected = flat_of("1.5", &four(&page("4 0 R", ""), &paint(GREEN)));
    assert_latest(&file.0, &expected);
}

#[test]
fn update_moves_object_into_object_stream_and_later_deletes_member() {
    let mut file = Builder::new("1.7");
    let rows = file.base(RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    let packed_page = page("4 0 R", "/Resources << /ExtGState << /G 7 0 R >> >>");
    let container = file.obj(6, 0, &object_stream(&[(3, &packed_page), (7, STATE)]));
    let second = file.stream(
        8,
        &[(3, Packed(6, 0)), (6, At(container, 0)), (7, Packed(6, 1))],
        &format!("/Size 9 /Root 1 0 R /Prev {first}"),
        true,
    );
    file.startxref(second);
    let mut objects = four(&packed_page, &paint(RED));
    objects.push((7, 0, STATE.to_vec()));
    assert_latest(&file.0, &flat_of("1.7", &objects));

    let page3 = page("4 0 R", "");
    let page_at = file.obj(3, 0, &page3);
    let blue = file.obj(4, 0, &paint(BLUE));
    let third = file.stream(
        9,
        &[(3, At(page_at, 0)), (4, At(blue, 0)), (7, Free(1))],
        &format!("/Size 10 /Root 1 0 R /Prev {second}"),
        true,
    );
    file.startxref(third);
    let opened = assert_latest(&file.0, &flat_of("1.7", &four(&page3, &paint(BLUE))));
    assert_eq!(live(&opened), ids(&[(1, 0), (2, 0), (3, 0), (4, 0)]));
}

#[test]
fn newer_section_earlier_in_file_wins() {
    let mut file = Builder::new("1.4");
    let blue = file.obj(4, 0, &paint(BLUE));
    let newer = file.table(&[(4, At(blue, 0))], "/Size 5 /Root 1 0 R /Prev 9999999999");
    let rows = file.base(RED);
    let older = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.patch(older);
    file.startxref(newer);
    assert_latest(
        &file.0,
        &flat_of("1.4", &four(&page("4 0 R", ""), &paint(BLUE))),
    );
}

/// Two sections: the old table and an update `xref 0 0` with `/XRefStm`, where number 4 is moved to
/// a new offset.
pub(super) fn hybrid_update(version: &str, stream_root: &str) -> Vec<u8> {
    let mut file = Builder::new(version);
    let rows = file.base(RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    let blue = file.obj(4, 0, &paint(BLUE));
    let stream = file.stream(
        5,
        &[(4, At(blue, 0))],
        &format!("/Size 6 {stream_root}"),
        true,
    );
    let second = file.table(
        &[],
        &format!("/Size 6 /Root 1 0 R /Prev {first} /XRefStm {stream}"),
    );
    file.startxref(second);
    file.0
}

#[test]
fn hybrid_stream_entry_beats_older_table_at_any_1x_header() {
    for version in ["1.4", "1.5"] {
        let expected = flat_of(version, &four(&page("4 0 R", ""), &paint(BLUE)));
        let opened = assert_latest(&hybrid_update(version, "/Root 1 0 R"), &expected);
        // The `/XRefStm` of a hybrid is allowed at any 1.x: without `pdf.version`.
        assert!(opened.warnings().is_empty(), "{:?}", opened.warnings());
        assert!(matches!(
            opened.index().revisions[0].kind,
            SectionKind::Hybrid { .. }
        ));
    }
}

#[test]
fn office_hybrid_hides_packed_objects_behind_free_entries_of_same_table() {
    let mut file = Builder::new("1.5");
    let catalog = file.obj(1, 0, CATALOG);
    let pages = file.obj(2, 0, PAGES);
    let page3 = page("4 0 R", "");
    let container = file.obj(5, 0, &object_stream(&[(3, &page3)]));
    let red = file.obj(4, 0, &paint(RED));
    let stream = file.stream(6, &[(3, Packed(5, 0))], "/Size 7", true);
    let table = file.table(
        &[
            (0, Free(65535)),
            (1, At(catalog, 0)),
            (2, At(pages, 0)),
            (3, Free(0)),
            (4, At(red, 0)),
            (5, At(container, 0)),
        ],
        &format!("/Size 7 /Root 1 0 R /XRefStm {stream}"),
    );
    file.startxref(table);
    assert_latest(&file.0, &flat_of("1.5", &four(&page3, &paint(RED))));
}

//
//
#[test]
fn old_stream_section_without_endobj() {
    let mut file = Builder::new("1.7");
    let rows = file.base(RED);
    let first = file.stream(5, &rows, "/Size 6 /Root 1 0 R", false);
    file.startxref(first);
    let blue = file.obj(4, 0, &paint(BLUE));
    let second = file.stream(
        6,
        &[(4, At(blue, 0))],
        &format!("/Size 7 /Root 1 0 R /Prev {first}"),
        true,
    );
    file.startxref(second);
    let opened = assert_latest(
        &file.0,
        &flat_of("1.7", &four(&page("4 0 R", ""), &paint(BLUE))),
    );
    assert_eq!(codes(opened.warnings()), ["pdf.endobj"]);
}

/// A file linearized in form (ISO 32000-1, Annex F): the first-page section at the start, its
/// `/Prev` forward, `startxref 0 %%EOF` after its trailer, the main section without `/Root`. The
/// two sections define number 4 differently.
fn linearized(known: [usize; 7]) -> (Vec<u8>, [usize; 7]) {
    let [lin, page_at, blue, catalog, pages, red, main] = known;
    let mut file = Builder::new("1.4");
    let mut actual = [0; 7];
    actual[0] = file.obj(8, 0, b"<< /Linearized 1 >>");
    let first_page = file.table(
        &[(3, At(page_at, 0)), (4, At(blue, 0)), (8, At(lin, 0))],
        &format!("/Size 9 /Root 1 0 R /Prev {main:010}"),
    );
    file.0.extend_from_slice(b"startxref\n0\n%%EOF\n");
    actual[1] = file.obj(3, 0, &page("4 0 R", ""));
    actual[2] = file.obj(4, 0, &paint(BLUE));
    actual[3] = file.obj(1, 0, CATALOG);
    actual[4] = file.obj(2, 0, PAGES);
    actual[5] = file.obj(4, 0, &paint(RED));
    actual[6] = file.table(
        &[
            (0, Free(65535)),
            (1, At(catalog, 0)),
            (2, At(pages, 0)),
            (4, At(red, 0)),
        ],
        "/Size 9",
    );
    file.startxref(first_page);
    (file.0, actual)
}

#[test]
fn linearized_shape_reads_first_page_section_first() {
    let (_, offsets) = linearized([0; 7]);
    let (pdf, again) = linearized(offsets);
    assert_eq!(again, offsets);
    let mut objects = four(&page("4 0 R", ""), &paint(BLUE));
    objects.push((8, 0, b"<< /Linearized 1 >>".to_vec()));
    assert_latest(&pdf, &flat_of("1.4", &objects));
}

/// A hybrid where the old trailer repeats the `/XRefStm` of the new section (as in PDFBox in
/// PDFBOX-2015), and the `/Prev` of the stream dictionary points to the stream itself.
#[test]
fn repeated_xref_stream_is_skipped_and_its_prev_unused() {
    let mut file = Builder::new("1.5");
    let catalog = file.obj(1, 0, CATALOG);
    let pages = file.obj(2, 0, PAGES);
    let old_page = file.obj(3, 0, &page("4 0 R", ""));
    let red = file.obj(4, 0, &paint(RED));
    let stream_at = file.0.len();
    let stream = file.stream(
        5,
        &[(4, At(red, 0))],
        &format!("/Size 6 /Prev {stream_at}"),
        true,
    );
    let first = file.table(
        &[
            (0, Free(65535)),
            (1, At(catalog, 0)),
            (2, At(pages, 0)),
            (3, At(old_page, 0)),
            (4, Free(0)),
        ],
        &format!("/Size 6 /Root 1 0 R /XRefStm {stream}"),
    );
    file.startxref(first);
    let state = file.obj(6, 0, STATE);
    let page3 = page("4 0 R", "/Resources << /ExtGState << /G 6 0 R >> >>");
    let page_at = file.obj(3, 0, &page3);
    let second = file.table(
        &[(3, At(page_at, 0)), (6, At(state, 0))],
        &format!("/Size 7 /Root 1 0 R /Prev {first} /XRefStm {stream}"),
    );
    file.startxref(second);
    let mut objects = four(&page3, &paint(RED));
    objects.push((6, 0, STATE.to_vec()));
    assert_latest(&file.0, &flat_of("1.5", &objects));
}

#[test]
fn same_live_entry_in_table_and_stream_of_one_section() {
    let mut file = Builder::new("1.5");
    let rows = file.base(RED);
    let Some((_, At(red, _))) = rows.get(4).copied() else {
        panic!("no entry 4")
    };
    let stream = file.stream(5, &[(4, At(red, 0))], "/Size 6", true);
    let table = file.table(&rows, &format!("/Size 6 /Root 1 0 R /XRefStm {stream}"));
    file.startxref(table);
    assert_latest(
        &file.0,
        &flat_of("1.5", &four(&page("4 0 R", ""), &paint(RED))),
    );
}

#[test]
fn empty_update_keeps_layout_byte_for_byte() {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    let original = file.0.clone();
    let update = file.table(&[], &format!("/Size 5 /Root 1 0 R /Prev {first}"));
    file.startxref(update);
    assert!(position(&file.0, b"xref\n0 0\ntrailer").is_some());
    let opened = assert_latest(&file.0, &original);
    assert_eq!(opened.index().revisions.len(), 2);
}

#[test]
fn qpdf_incremental_takes_latest_revision() {
    let file = open(INCREMENTAL).unwrap();
    assert_eq!(
        live(&file),
        ids(&[(1, 0), (2, 0), (3, 0), (4, 1), (5, 0), (6, 0), (7, 0)])
    );
    // The live page 3 0 is the body at 1069: it refers to 4 1, the old one at 135 — to 4 0.
    let page3 = get(&file, 3, 0);
    let Body::Object(Object::Dict(page3)) = &page3.body else {
        panic!()
    };
    assert_eq!(page3.get(b"Contents"), Some(&Object::Ref(ObjId::new(4, 1))));
    assert!(matches!(
        file.index().entries.get(&3),
        Some(Entry::Direct { span, .. }) if span.start == 1069
    ));
}

#[test]
fn qpdf_hybrid_takes_catalog_from_xref_stream() {
    let file = open(HYBRID).unwrap();
    let objects = live(&file);
    assert!(!objects.contains(&ObjId::new(108, 0)));
    assert!(!objects.contains(&ObjId::new(109, 0)));
    assert_eq!(objects.len(), 107);
    // The catalog at 25 carries /PageLabels only in a comment, the catalog at 16113 — as a key.
    let catalog = get(&file, file.root().num, file.root().r#gen);
    let Body::Object(Object::Dict(catalog)) = &catalog.body else {
        panic!()
    };
    assert!(catalog.contains_key(b"PageLabels"));
}

/// The base and the update 4 → a blue colourant; `trailer` and `between` set the second trailer
/// and the bytes between the revisions.
fn update(
    version: &str,
    between: &[u8],
    rows: impl Fn(usize) -> Vec<(u32, Row)>,
    trailer: &str,
) -> Vec<u8> {
    let mut file = Builder::new(version);
    let base = file.base(RED);
    let first = file.table(&base, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    file.0.extend_from_slice(between);
    let blue = file.obj(4, 0, &paint(BLUE));
    let second = file.table(&rows(blue), &trailer.replace("{first}", &first.to_string()));
    file.startxref(second);
    file.0
}

fn blue_row(blue: usize) -> Vec<(u32, Row)> {
    vec![(4, At(blue, 0))]
}

#[test]
fn broken_chains_fail_on_open() {
    use ErrorKind::{Encrypted, Malformed};
    let prev = "/Size 5 /Root 1 0 R /Prev {first}";

    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R /Prev 9999999999");
    file.startxref(first);
    let second = file.table(&[], &format!("/Size 5 /Root 1 0 R /Prev {first}"));
    file.startxref(second);
    file.patch(second);
    refused(&file.0, Malformed, "/Prev loop");

    let beyond = update("1.4", b"", blue_row, "/Size 5 /Root 1 0 R /Prev 999999");
    refused(&beyond, Malformed, "/Prev is outside the file");
    let at_body = update("1.4", b"", blue_row, "/Size 5 /Root 1 0 R /Prev 15");
    assert!(at_body.get(15..).unwrap().starts_with(b"1 0 obj"));
    refused(
        &at_body,
        Malformed,
        "/Prev does not point to an xref section",
    );
    let stm_at_table = update(
        "1.5",
        b"",
        blue_row,
        "/Size 5 /Root 1 0 R /Prev {first} /XRefStm {first}",
    );
    refused(
        &stm_at_table,
        Malformed,
        "/XRefStm does not point to an xref stream",
    );

    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.table(
        &rows,
        "/Size 5 /Root 1 0 R /Encrypt << /Filter /Standard >>",
    );
    file.startxref(first);
    let second = file.table(&[], &format!("/Size 5 /Root 1 0 R /Prev {first}"));
    file.startxref(second);
    let error = refused(&file.0, Encrypted, "encrypted PDF");
    assert_eq!(error.code(), "pdf.encrypted");

    // Divergence from pdfe-doc: a body without an entry and garbage between the revisions —
    // `pdf.gap` (case 2), not a refusal; the number of a body without an entry is in `orphans`.
    let orphan = update("1.4", b"9 0 obj\n(orphan)\nendobj\n", blue_row, prev);
    let opened = assert_latest(
        &orphan,
        &flat_of("1.4", &four(&page("4 0 R", ""), &paint(BLUE))),
    );
    // One warning per gap, the bodies in it as a number in the text; the body above /Size with
    // no entry is counted by `pdf.by_standard`.
    assert_eq!(codes(opened.warnings()), ["pdf.gap", "pdf.by_standard"]);
    assert!(
        opened.warnings()[0]
            .text
            .contains("N G obj headers in them: 1"),
        "{:?}",
        opened.warnings()
    );
    assert_eq!(opened.index().orphans, ids(&[(9, 0)]));
    let junk = update("1.4", b"junk\n", blue_row, prev);
    let opened = open(&junk).unwrap();
    assert_eq!(codes(opened.warnings()), ["pdf.gap"]);
    assert!(opened.index().orphans.is_empty());

    // Number 5 points to the body `4 0 obj` of the old revision.
    let shared = update(
        "1.4",
        b"",
        |blue| vec![(4, At(blue, 0)), (5, At(blue, 0))],
        "/Size 6 /Root 1 0 R /Prev {first}",
    );
    refused(
        &shared,
        Malformed,
        "one offset under different object numbers",
    );
    let generation = update("1.4", b"", |blue| vec![(4, At(blue, 1))], prev);
    refused(&generation, Malformed, "different number or generation");
    let small = update("1.4", b"", blue_row, "/Size 4 /Root 1 0 R /Prev {first}");
    refused(&small, Malformed, "object number 4 is not less than /Size");
}

#[test]
fn inconsistent_sections_fail_on_open() {
    // The table and the /XRefStm of one section give number 4 different live entries.
    let mut file = Builder::new("1.5");
    let rows = file.base(RED);
    let blue = file.obj(4, 0, &paint(BLUE));
    let stream = file.stream(5, &[(4, At(blue, 0))], "/Size 6", true);
    let table = file.table(&rows, &format!("/Size 6 /Root 1 0 R /XRefStm {stream}"));
    file.startxref(table);
    refused(
        &file.0,
        ErrorKind::Malformed,
        "conflict between the table and /XRefStm for object 4",
    );

    refused(
        &hybrid_update("1.5", "/Root 3 0 R"),
        ErrorKind::Malformed,
        "/Root of the /XRefStm stream does not match the /Root of the trailer",
    );

    // Divergence from pdfe-doc: a stream section with header 1.4 — `pdf.version` (case 2), not a
    // refusal 'xref stream requires PDF 1.5–1.7'.
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.stream(5, &rows, "/Size 6 /Root 1 0 R", true);
    file.startxref(first);
    let second = file.table(&[], &format!("/Size 6 /Root 1 0 R /Prev {first}"));
    file.startxref(second);
    let opened = assert_latest(
        &file.0,
        &flat_of("1.4", &four(&page("4 0 R", ""), &paint(RED))),
    );
    assert_eq!(codes(opened.warnings()), ["pdf.version"]);

    // A body that is not an xref section must have endobj after endstream.
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    let blue = file.0.len();
    file.0.extend_from_slice(b"4 0 obj\n");
    file.0.extend_from_slice(&paint(BLUE));
    file.0.push(b'\n');
    let second = file.table(
        &[(4, At(blue, 0))],
        &format!("/Size 5 /Root 1 0 R /Prev {first}"),
    );
    file.startxref(second);
    let error = refused(&file.0, ErrorKind::Malformed, "endobj");
    assert_eq!(error.object, Some(ObjId::new(4, 0)));
}

#[test]
fn references_to_deleted_old_and_service_objects_are_missing() {
    let (deleted, _) = deletion(None);
    let file = open(&deleted).unwrap();
    assert_eq!(file.get(ObjId::new(4, 0)).unwrap(), None);

    let (old_generation, _) = deletion(Some("4 0 R"));
    let file = open(&old_generation).unwrap();
    assert_eq!(file.get(ObjId::new(4, 0)).unwrap(), None);
    assert!(file.get(ObjId::new(4, 1)).unwrap().is_some());

    // The page of the last revision refers to the xref stream of the first.
    let mut file = Builder::new("1.7");
    let rows = file.base(RED);
    let first = file.stream(5, &rows, "/Size 6 /Root 1 0 R", true);
    file.startxref(first);
    let page_at = file.obj(3, 0, &page("5 0 R", ""));
    let second = file.stream(
        6,
        &[(3, At(page_at, 0))],
        &format!("/Size 7 /Root 1 0 R /Prev {first}"),
        true,
    );
    file.startxref(second);
    let file = open(&file.0).unwrap();
    assert_eq!(file.get(ObjId::new(5, 0)).unwrap(), None);
    assert_eq!(file.raw(ObjId::new(5, 0)).unwrap(), None);
}

/// The base and `updates` empty updates along `/Prev`.
fn empty_updates(updates: usize) -> Vec<u8> {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let mut previous = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(previous);
    for _ in 0..updates {
        previous = file.table(&[], &format!("/Size 5 /Root 1 0 R /Prev {previous}"));
        file.startxref(previous);
    }
    file.0
}

const MAX_ENTRIES: usize = 100_000;

/// The xref stream of the number `number`: `MAX_ENTRIES` free entries, `/Prev` to `previous`.
fn free_section(file: &mut Builder, number: u32, previous: Option<usize>) -> usize {
    let data = zlib(&vec![0; 3 * MAX_ENTRIES]);
    let prev = previous.map(|at| format!("/Prev {at}")).unwrap_or_default();
    let entries = format!("/Type /XRef /Size {MAX_ENTRIES} /W [1 1 1] /Filter /FlateDecode {prev}");
    file.obj(number, 0, &stream_object(&data, &entries))
}

/// A document in the newest stream section and `fillers` old sections of `MAX_ENTRIES` entries
/// each.
fn many_entries(fillers: u32) -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let mut previous = None;
    for number in 0..fillers {
        previous = Some(free_section(&mut file, 100 + number, previous));
    }
    let rows = file.base(RED);
    let prev = previous.map(|at| format!("/Prev {at}")).unwrap_or_default();
    let newest = file.stream(5, &rows, &format!("/Size 6 /Root 1 0 R {prev}"), true);
    file.startxref(newest);
    file.0
}

#[test]
fn section_and_entry_limits() {
    open(&empty_updates(255)).unwrap();
    refused(
        &empty_updates(256),
        ErrorKind::Limit,
        "xref section limit exceeded",
    );
    let limits = Limits {
        entries: MAX_ENTRIES,
        chain_entries: 4 * MAX_ENTRIES,
        ..Limits::default()
    };
    let open = |fillers| File::open(Bytes::from(many_entries(fillers)), &limits);
    open(3).unwrap();
    let error = open(4).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error.message.contains("too many xref stream entries"),
        "{error}"
    );
}

/// `value_items` bounds values, not the count of streams: more streams than it allows, each with
/// an indirect `/Length` of its own, open. A target that is not an integer keeps its charge: it
/// may be an array of a million items.
#[test]
fn integer_lengths_do_not_count_against_value_items() {
    const STREAMS: u32 = 300;
    let limits = Limits {
        value_items: 200,
        ..Limits::default()
    };
    let with_lengths = |target: &dyn Fn(usize) -> String| {
        let mut file = Builder::new("1.7");
        let mut rows = file.base(RED);
        for number in 5..5 + STREAMS {
            let data = indirect_paint(BLUE_DATA, number + STREAMS);
            rows.push((number, Row::At(file.obj(number, 0, &data), 0)));
        }
        for number in 5 + STREAMS..5 + 2 * STREAMS {
            let body = target(BLUE_DATA.len());
            rows.push((number, Row::At(file.obj(number, 0, body.as_bytes()), 0)));
        }
        let size = 5 + 2 * STREAMS;
        let xref = file.table(&rows, &format!("/Size {size} /Root 1 0 R"));
        file.startxref(xref);
        // The kind `length` finds the end of a stream whose `/Length` does not resolve.
        File::open_with(Bytes::from(file.0), &limits, Repair::gs())
    };
    let file = with_lengths(&|length| length.to_string()).unwrap();
    let last = file.get(ObjId::new(4 + STREAMS, 0)).unwrap().unwrap();
    assert!(matches!(&last.body, Body::Stream(stream) if &stream.data[..] == BLUE_DATA));
    let error = with_lengths(&|length| format!("[{length}]")).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
}

const RED_DATA: &[u8] = b"1 0 0 rg 0 0 40 40 re f";
const BLUE_DATA: &[u8] = b"0 0 1 rg 0 0 10 10 re f 20 20 10 10 re f";

fn indirect_paint(data: &[u8], length: u32) -> Vec<u8> {
    let mut bytes = format!("<< /Length {length} 0 R >>\nstream\n").into_bytes();
    bytes.extend_from_slice(data);
    bytes.extend_from_slice(b"\nendstream");
    bytes
}

#[test]
fn indirect_length_of_replaced_body_resolves_in_its_revision() {
    let mut file = Builder::new("1.4");
    let catalog = file.obj(1, 0, CATALOG);
    let pages = file.obj(2, 0, PAGES);
    let page_at = file.obj(3, 0, &page("4 0 R", ""));
    let red = file.obj(4, 0, &indirect_paint(RED_DATA, 5));
    let red_length = file.obj(5, 0, RED_DATA.len().to_string().as_bytes());
    let first = file.table(
        &[
            (0, Free(65535)),
            (1, At(catalog, 0)),
            (2, At(pages, 0)),
            (3, At(page_at, 0)),
            (4, At(red, 0)),
            (5, At(red_length, 0)),
        ],
        "/Size 6 /Root 1 0 R",
    );
    file.startxref(first);
    let blue = file.obj(4, 0, &indirect_paint(BLUE_DATA, 5));
    let blue_length = BLUE_DATA.len().to_string();
    let length_at = file.obj(5, 0, blue_length.as_bytes());
    let second = file.table(
        &[(4, At(blue, 0)), (5, At(length_at, 0))],
        &format!("/Size 6 /Root 1 0 R /Prev {first}"),
    );
    file.startxref(second);
    let mut objects = four(&page("4 0 R", ""), &indirect_paint(BLUE_DATA, 5));
    objects.push((5, 0, blue_length.into_bytes()));
    let opened = assert_latest(&file.0, &flat_of("1.4", &objects));
    let Body::Stream(stream) = &get(&opened, 4, 0).body else {
        panic!()
    };
    assert_eq!(&*stream.data, BLUE_DATA);
}

#[test]
fn length_of_replaced_body_in_dead_object_stream_is_refused() {
    let mut file = Builder::new("1.7");
    let catalog = file.obj(1, 0, CATALOG);
    let pages = file.obj(2, 0, PAGES);
    let page_at = file.obj(3, 0, &page("4 0 R", ""));
    let red_length = RED_DATA.len().to_string();
    let container = file.obj(6, 0, &object_stream(&[(5, red_length.as_bytes())]));
    let red = file.obj(4, 0, &indirect_paint(RED_DATA, 5));
    let first = file.stream(
        7,
        &[
            (0, Free(65535)),
            (1, At(catalog, 0)),
            (2, At(pages, 0)),
            (3, At(page_at, 0)),
            (4, At(red, 0)),
            (5, Packed(6, 0)),
            (6, At(container, 0)),
        ],
        "/Size 8 /Root 1 0 R",
        true,
    );
    file.startxref(first);
    let blue = file.obj(4, 0, &paint(BLUE));
    let second = file.stream(
        8,
        &[(4, At(blue, 0)), (5, Free(1))],
        &format!("/Size 9 /Root 1 0 R /Prev {first}"),
        true,
    );
    file.startxref(second);
    refused(
        &file.0,
        ErrorKind::Malformed,
        "indirect /Length did not resolve",
    );
}

/// An update along `/Prev` with an entry `n` at offset 0 for object 5.
fn update_with_absent_entry(contents: &str) -> Vec<u8> {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    let first = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(first);
    let page_at = file.obj(3, 0, &page(contents, ""));
    let second = file.table(
        &[(3, At(page_at, 0)), (5, At(0, 0))],
        &format!("/Size 6 /Root 1 0 R /Prev {first}"),
    );
    file.startxref(second);
    file.0
}

/// Divergence from pdfe-doc: an entry `n` at offset 0 — `pdf.xref_zero` on open, and `get` of this
/// number is `Malformed` (Ghostscript repairs the xref on reading), not 'no object'.
#[test]
fn n_entry_at_offset_zero_in_chain() {
    let mut base = Builder::new("1.4");
    let rows = base.base(RED);
    let table = base.table(&rows, "/Size 5 /Root 1 0 R");
    base.startxref(table);
    let pdf = update_with_absent_entry("4 0 R");
    assert!(position(&pdf, b"0000000000 00000 n \ntrailer").is_some());
    let opened = assert_latest(&pdf, &base.0);
    assert_eq!(codes(opened.warnings()), ["pdf.xref_zero"]);
    assert_eq!(
        opened.index().entries.get(&5),
        Some(&Entry::ZeroOffset { r#gen: 0 })
    );
    let error = opened.get(ObjId::new(5, 0)).unwrap_err();
    assert!(error.message.contains("offset 0"), "{error}");
}

/// `xref_stream/tests.rs`: an xref stream with a PNG predictor and `/Index`, the catalog and the
/// page in an `/ObjStm` under Flate.
pub(super) fn make_pdf(slot: u16, invalid_member: bool, range: &str) -> (Vec<u8>, Vec<u8>) {
    let root: &[u8] = b"<< /Type /Catalog /Pages 2 0 R >>";
    let pages: &[u8] = b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>";
    let page3: &[u8] = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 4 0 R >>";
    let paint = stream_object(b"0 0 40 40 re f", "");
    let equivalent = flat(
        "1.7",
        &[(1, 0, root), (2, 0, pages), (3, 0, page3), (4, 0, &paint)],
    );
    let catalog = if invalid_member {
        [root, b" true"].concat()
    } else {
        root.to_vec()
    };
    let directory = format!("1 0 3 {} ", catalog.len() + 1);
    let first = directory.len();
    let members = [directory.as_bytes(), &catalog, b"\n", page3].concat();

    let mut file = Builder(b"%PDF-1.7\n".to_vec());
    let page_tree = file.obj(2, 0, pages);
    let obj_stream = file.obj(
        5,
        0,
        &stream_object(
            &zlib(&members),
            &format!("/Type /ObjStm /N 2 /First {first} /Filter /FlateDecode"),
        ),
    );
    let content_offset = file.obj(4, 0, &paint);
    let xref = file.0.len();
    let records = [
        (0u16, 0usize, u16::MAX),
        (2, 5, slot),
        (1, page_tree, 0),
        (2, 5, 1),
        (1, content_offset, 0),
        (1, obj_stream, 0),
        (1, xref, 0),
    ];
    let mut rows = Vec::new();
    let mut previous = [0u8; 8];
    for (kind, data, generation) in records {
        let row: Vec<u8> = [
            kind.to_be_bytes().as_slice(),
            (data as u32).to_be_bytes().as_slice(),
            generation.to_be_bytes().as_slice(),
        ]
        .concat();
        rows.push(2);
        rows.extend(
            row.iter()
                .zip(previous)
                .map(|(value, before)| value.wrapping_sub(before)),
        );
        previous.copy_from_slice(&row);
    }
    let options = format!(
        "/Type /XRef /Size 7 /Root 1 0 R /W [2 4 2] {range} /Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 8 >>"
    );
    file.obj(6, 0, &stream_object(&zlib(&rows), &options));
    file.startxref(xref);
    (file.0, equivalent)
}

#[test]
fn xref_png_and_compressed_catalog_read_as_flat() {
    let (packed, classic) = make_pdf(0, false, "");
    assert_latest(&packed, &classic);
}

/// Divergence from pdfe-doc: a compressed object of an `/ObjStm` with an extra token — a value
/// error, it comes from `get`, not from `open`.
#[test]
fn invalid_xref_indices_fail_on_open_and_member_values_on_get() {
    for (slot, index) in [(1, ""), (0, "/Index [0 4 3 4]")] {
        let (packed, _) = make_pdf(slot, false, index);
        refused(&packed, ErrorKind::Malformed, "");
    }
    let (packed, _) = make_pdf(0, true, "");
    let file = open(&packed).unwrap();
    let error = file.get(ObjId::new(1, 0)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(error.message.contains("extra tokens"), "{error}");
    assert_eq!(error.object, Some(ObjId::new(1, 0)));
    get(&file, 3, 0);
}

/// Divergence from pdfe-doc: the budget of structural decompression is its own for each `File`
/// (`Limits::structural`), there is no shared budget of several inputs.
#[test]
fn structural_budget_limits_one_file() {
    let (packed, _) = make_pdf(0, false, "");
    let used = open(&packed).unwrap().structural_used();
    assert!(used > 0);
    let limits = |structural| Limits {
        structural,
        ..Limits::default()
    };
    File::open(Bytes::from(packed.clone()), &limits(used)).unwrap();
    let error = File::open(Bytes::from(packed), &limits(used - 1)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
}
