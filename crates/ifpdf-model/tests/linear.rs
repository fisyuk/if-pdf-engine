//! Every output goes through the checker of Annex F (`ifpdf_cos::testing::linear`) and the
//! comparison with its source. `S395_KEEP=<folder>` keeps the outputs there for programs outside
//! the repository (`pdfinfo`, `qpdf --check-linearization`).
//!
//!
use ifpdf_cos::File;
use ifpdf_cos::testing::linear::{Checked, check};
use ifpdf_cos::testing::{Builder, Row, compare, stream_object};
use ifpdf_model::{Bytes, Document, Limits, SaveOptions};

fn options(linearized: bool) -> SaveOptions {
    SaveOptions {
        linearized,
        ..SaveOptions::default()
    }
}

/// What differs from the plain document of three pages.
#[derive(Default)]
struct Three<'a> {
    catalog: &'a str,
    /// Entries of each page.
    pages: [&'a str; 3],
    /// Entries of the root node; with them the pages inherit `/MediaBox` and `/Resources`.
    node: &'a str,
    /// The objects from number 12.
    extra: Vec<Vec<u8>>,
}

fn build(objects: &[Vec<u8>], trailer: &str) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    for (number, body) in (1..).zip(objects) {
        let at = builder.obj(number, 0, body);
        rows.push((number, Row::At(at, 0)));
    }
    let xref = builder.table(
        &rows,
        &format!("/Size {} /Root 1 0 R {trailer}", rows.len()),
    );
    builder.startxref(xref);
    builder.0
}

fn image() -> Vec<u8> {
    let data = ifpdf_cos::testing::noise(256, 255, 7);
    let entries = "/Type /XObject /Subtype /Image /Width 16 /Height 16 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    stream_object(&data, entries)
}

/// Three pages 3, 4, 5 with contents 6, 7, 8: the font 9 of all, the image 10 of pages 2 and 3,
/// `/Info` 11.
fn three(change: Three) -> Vec<u8> {
    let Three {
        catalog,
        pages,
        node,
        extra,
    } = change;
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        format!("<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] {node} >>"),
    ];
    for (index, entries) in pages.iter().enumerate() {
        let image = if index > 0 {
            "/XObject << /I 10 0 R >>"
        } else {
            ""
        };
        let attributes = if node.is_empty() {
            format!("/MediaBox [0 0 200 200] /Resources << /Font << /F 9 0 R >> {image} >>")
        } else {
            String::new()
        };
        let contents = 6 + index;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /Contents {contents} 0 R {attributes} {entries} >>"
        ));
    }
    let mut objects: Vec<Vec<u8>> = objects.into_iter().map(String::into_bytes).collect();
    for index in 0..3 {
        let draw = if index > 0 {
            " q 50 0 0 50 20 20 cm /I Do Q"
        } else {
            ""
        };
        let text = format!("BT /F 24 Tf 20 150 Td (Page {}) Tj ET{draw}", index + 1);
        objects.push(stream_object(text.as_bytes(), ""));
    }
    objects.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    objects.push(image());
    objects.push(b"<< /Title (Three pages) >>".to_vec());
    objects.extend(extra);
    build(&objects, "/Info 11 0 R")
}

fn texts(objects: &[&str]) -> Vec<Vec<u8>> {
    objects
        .iter()
        .map(|object| object.as_bytes().to_vec())
        .collect()
}

fn save(input: &[u8], options: &SaveOptions) -> (Document, ifpdf_model::Saved) {
    let doc = Document::open(Bytes::from(input.to_vec()), &Limits::default()).unwrap();
    let saved = doc.save(options).unwrap();
    (doc, saved)
}

/// Saves twice, checks the file by Annex F and against its source. The function gives the new number
/// of an object of the source.
fn linearized(name: &str, input: &[u8]) -> (Checked, impl Fn(u32) -> u32 + use<>) {
    let (doc, saved) = save(input, &options(true));
    let codes: Vec<&str> = saved.warnings.iter().map(|warning| warning.code).collect();
    assert!(
        !codes.contains(&"pdf.linearization"),
        "{name}: {:?}",
        saved.warnings
    );
    let (_, again) = save(input, &options(true));
    assert!(*saved.bytes == *again.bytes, "{name}: two saves differ");
    if let Some(folder) = std::env::var_os("S395_KEEP") {
        let folder = std::path::Path::new(&folder);
        std::fs::write(folder.join(format!("{name}.pdf")), &*saved.bytes).unwrap();
    }
    let output = File::open(saved.bytes.clone(), &Limits::default()).unwrap();
    let numbers =
        compare::renumbered(doc.store(), &output).unwrap_or_else(|error| panic!("{name}: {error}"));
    let checked = check(&saved.bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
    (checked, move |number| {
        numbers.get(&number).copied().unwrap()
    })
}

/// One page: every object is shared by F.4.3, part 8 is empty.
#[test]
fn one_page() {
    let input = ifpdf_cos::testing::document(&[
        ifpdf_cos::testing::CATALOG.to_vec(),
        ifpdf_cos::testing::PAGES.to_vec(),
        ifpdf_cos::testing::page("4 0 R", "/Resources << >>"),
        ifpdf_cos::testing::paint("0 0 1 rg"),
    ]);
    let (checked, new) = linearized("one", &input);
    assert_eq!(checked.pages, [vec![new(3), new(4)]]);
    assert!(checked.shared.is_empty() && checked.tables.is_empty());
}

/// Parts 6, 7 and 8: the font stands with the first page, the image of pages 2 and 3 is shared.
#[test]
fn shared_objects() {
    let (checked, new) = linearized("three", &three(Three::default()));
    assert_eq!(checked.shared, [new(10)]);
    let sorted = |mut list: Vec<u32>| {
        list.sort_unstable();
        list
    };
    assert_eq!(
        sorted(checked.pages[0].clone()),
        sorted(vec![new(3), new(6), new(9)])
    );
    assert_eq!(checked.pages[1], [new(4), new(7)]);
    for references in &checked.references[1..] {
        assert_eq!(*references, sorted(vec![new(9), new(10)]));
    }
}

/// `/P`: the document opens at its third page, whose image is then no object of part 8.
#[test]
fn opens_at_another_page() {
    let input = three(Three {
        catalog: "/OpenAction [5 0 R /Fit]",
        ..Three::default()
    });
    let (checked, new) = linearized("open3", &input);
    assert_eq!((checked.first, checked.pages[0][0]), (2, new(5)));
    assert!(checked.shared.is_empty() && checked.pages[0].contains(&new(10)));
}

/// F.3.10: displayed 13, 15, 14, then 16 of the closed 15. In 13 `/Next` stands before `/First`;
/// the element 18, which `/SE` and `/SD` name, stays in the group of the structure tree.
#[test]
fn outlines() {
    let extra = texts(&[
        "<< /Type /Outlines /First 13 0 R /Last 14 0 R /Count 3 >>",
        "<< /Title (One) /Parent 12 0 R /Next 14 0 R /First 15 0 R /Last 15 0 R /Count 1 /Dest [3 0 R /Fit] >>",
        "<< /Title (Three) /Parent 12 0 R /Prev 13 0 R /SE 18 0 R /Dest [5 0 R /Fit] >>",
        "<< /Title (Closed) /Parent 13 0 R /First 16 0 R /Last 16 0 R /Count -1 /A 19 0 R >>",
        "<< /Title (Hidden) /Parent 15 0 R /Dest [4 0 R /Fit] >>",
        "<< /Type /StructTreeRoot /K 18 0 R >>",
        "<< /Type /StructElem /S /Document /P 17 0 R >>",
        "<< /S /GoTo /D [3 0 R /Fit] /SD [18 0 R /Fit] >>",
    ]);
    for (name, mode) in [("outline", ""), ("outline_use", "/PageMode /UseOutlines")] {
        let catalog = format!("/Outlines 12 0 R /StructTreeRoot 17 0 R {mode}");
        let input = three(Three {
            catalog: &catalog,
            extra: extra.clone(),
            ..Three::default()
        });
        let (checked, new) = linearized(name, &input);
        let items: Vec<u32> = checked.groups["O"]
            .iter()
            .copied()
            .filter(|number| *number != new(19))
            .collect();
        assert_eq!(items, [12, 13, 15, 14, 16].map(&new), "{name}");
        assert_eq!(checked.groups["C"], [17, 18].map(&new), "{name}");
    }
}

/// Table F.9: named destinations, page labels and `/Info`; the document opens at a named place.
#[test]
fn names() {
    let input = three(Three {
        catalog: "/Names << /Dests 12 0 R >> /PageLabels 13 0 R /OpenAction << /S /GoTo /D (two) >>",
        extra: texts(&[
            "<< /Names [(two) 14 0 R] >>",
            "<< /Nums [0 << /S /r >>] >>",
            "<< /D [4 0 R /Fit] >>",
        ]),
        ..Three::default()
    });
    let (checked, new) = linearized("names", &input);
    assert_eq!((checked.first, checked.pages[0][0]), (1, new(4)));
    assert_eq!(checked.groups["E"], [12, 14].map(&new));
    assert_eq!(checked.groups["L"], [new(13)]);
    assert_eq!(checked.groups["I"], [new(11)]);
}

/// Table F.10: the widget of a field and its appearance belong to page 2.
#[test]
fn form_fields() {
    let mut extra = texts(&[
        "<< /Fields [13 0 R] >>",
        "<< /T (parent) /FT /Tx /Kids [14 0 R] >>",
        "<< /Type /Annot /Subtype /Widget /T (kid) /Parent 13 0 R /P 4 0 R /F 4 /Rect [100 20 140 40] /AP << /N 15 0 R >> >>",
    ]);
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 40 20]";
    extra.push(stream_object(b"1 0 0 rg 0 0 40 20 re f", form));
    let input = three(Three {
        catalog: "/AcroForm 12 0 R",
        pages: ["", "/Annots [14 0 R]", ""],
        extra,
        ..Three::default()
    });
    let (checked, new) = linearized("form", &input);
    assert_eq!(checked.groups["V"], [new(13)]);
    assert!(
        [14, 15]
            .iter()
            .all(|number| checked.pages[1].contains(&new(*number)))
    );
}

/// Table F.10 for the structure tree.
#[test]
fn structure_tree() {
    let input = three(Three {
        catalog: "/MarkInfo << /Marked true >> /StructTreeRoot 12 0 R",
        extra: texts(&[
            "<< /Type /StructTreeRoot /K 13 0 R >>",
            "<< /Type /StructElem /S /Document /P 12 0 R /K 14 0 R >>",
            "<< /Type /StructElem /S /P /P 13 0 R /Pg 4 0 R >>",
        ]),
        ..Three::default()
    });
    let (checked, new) = linearized("structure", &input);
    assert_eq!(checked.groups["C"], [12, 13, 14].map(&new));
}

/// Tables F.7 and F.8: pages 2 and 3 share a thumbnail, page 1 has none.
#[test]
fn thumbnails() {
    let input = three(Three {
        pages: ["", "/Thumb 12 0 R", "/Thumb 12 0 R"],
        extra: vec![image()],
        ..Three::default()
    });
    let (checked, new) = linearized("thumbs", &input);
    assert_eq!(checked.thumbs_shared, [new(12)]);
    assert_eq!(checked.thumbs, [vec![], vec![]] as [Vec<u32>; 2]);
}

/// Tables F.11 and F.12, and F.4.6: a file inside the renditions tree is still an embedded file.
#[test]
fn embedded_files() {
    let file = || stream_object(b"embedded", "/Type /EmbeddedFile");
    let mut extra = texts(&["<< /Type /Filespec /F (a.txt) /UF (a.txt) /EF << /F 13 0 R >> >>"]);
    extra.push(file());
    let input = three(Three {
        catalog: "/Names << /EmbeddedFiles << /Names [(a.txt) 12 0 R] >> >>",
        extra,
        ..Three::default()
    });
    let (checked, new) = linearized("embedded", &input);
    assert_eq!(checked.files, [new(13)]);

    let mut extra = texts(&[
        "<< /Names [(clip) 13 0 R] >>",
        "<< /Type /Rendition /S /MR /N (clip) /C 14 0 R >>",
        "<< /Type /MediaClip /S /MCD /CT (audio/x-wav) /D 15 0 R >>",
        "<< /Type /Filespec /F (a.wav) /UF (a.wav) /EF << /F 16 0 R >> >>",
    ]);
    extra.push(file());
    let input = three(Three {
        catalog: "/Names << /Renditions 12 0 R >>",
        extra,
        ..Three::default()
    });
    let (checked, new) = linearized("renditions", &input);
    assert_eq!(checked.files, [new(16)]);
    assert!(!checked.groups["R"].contains(&new(16)));
}

/// F.3.5 and F.3.7 b: the thread stands in part 4, the second bead gets its `/T`.
#[test]
fn article_thread() {
    let input = three(Three {
        catalog: "/Threads [12 0 R]",
        pages: ["/B [13 0 R]", "/B [14 0 R]", ""],
        extra: texts(&[
            "<< /Type /Thread /F 13 0 R /I << /Title (T) >> >>",
            "<< /T 12 0 R /N 14 0 R /V 14 0 R /P 3 0 R /R [0 0 90 90] >>",
            "<< /N 13 0 R /V 13 0 R /P 4 0 R /R [0 0 90 90] >>",
        ]),
        ..Three::default()
    });
    let (checked, new) = linearized("thread", &input);
    assert!(checked.pages[0].contains(&new(13)) && checked.pages[1].contains(&new(14)));
}

/// Values that change: attributes from the node, a reference to no object, a packed source.
#[test]
fn changed_values() {
    let input = three(Three {
        node: "/MediaBox [0 0 200 200] /Rotate 90 /Resources << /Font << /F 9 0 R >> /XObject << /I 10 0 R >> >>",
        pages: ["", "/Unknown 99 0 R", ""],
        ..Three::default()
    });
    let _ = linearized("inherited", &input);

    let mut builder = Builder::new("1.7");
    let contents = builder.obj(5, 0, &ifpdf_cos::testing::paint("0 0 1 rg"));
    let page = ifpdf_cos::testing::page("5 0 R", "/Resources << /Font << /F 4 0 R >> >>");
    let members = ifpdf_cos::testing::object_stream(&[
        (1, ifpdf_cos::testing::CATALOG),
        (2, ifpdf_cos::testing::PAGES),
        (3, &page),
        (4, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ]);
    let members = builder.obj(6, 0, &members);
    let mut rows = vec![(0, Row::Free(65535))];
    rows.extend((0..4).map(|index| (u32::from(index) + 1, Row::Packed(6, index))));
    rows.extend([(5, Row::At(contents, 0)), (6, Row::At(members, 0))]);
    let xref = builder.stream(7, &rows, "/Size 8 /Root 1 0 R", true);
    builder.startxref(xref);
    let _ = linearized("packed", &builder.0);
}

/// `count` references to the object `number`.
fn references(number: u32, count: usize) -> String {
    format!("[{}]", format!("{number} 0 R ").repeat(count))
}

/// `count` pages with the entries `page`, the objects from number 10.
fn many(count: usize, catalog: &str, node: &str, page: &str, extra: &[&str]) -> Vec<u8> {
    let first = 10 + extra.len();
    let kids: String = (first..first + count)
        .map(|number| format!("{number} 0 R "))
        .collect();
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        format!("<< /Type /Pages /Count {count} /Kids [{kids}] {node} >>"),
    ];
    objects.resize(9, String::from("null"));
    objects.extend(extra.iter().map(|object| (*object).to_owned()));
    let page =
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> {page} >>");
    objects.resize(objects.len() + count, page);
    let objects: Vec<Vec<u8>> = objects.into_iter().map(String::into_bytes).collect();
    build(&objects, "")
}

/// A long inherited value stands in the output once: the output does not grow as pages times items.
#[test]
fn a_long_inherited_value_is_written_once() {
    for (pages, items) in [(10, 1_000), (20, 2_000)] {
        let value = format!("[{}]", "0 ".repeat(items));
        let input = many(pages, "", &format!("/Rotate {value}"), "", &[]);
        let _ = linearized("rotate", &input);
        let (_, saved) = save(&input, &options(true));
        let written = saved.bytes.windows(20).step_by(2);
        let zeros = written.filter(|run| run.iter().all(|byte| matches!(byte, b'0' | b' ')));
        let zeros = 2 * zeros.count();
        assert!(zeros < 2 * value.len(), "{pages} x {items}: {zeros}");
    }
}

/// Work that grows as pages times references is counted against `Limits::chain_entries`: twice the
/// pages and twice the references are over a limit between the two products. The rows are the
/// places that count: the walk of a page, the roles of its annotations (the walk does not enter
/// the array, which is `/Threads` too), the walk of a thumbnail.
#[test]
fn shared_references_are_counted_for_every_page() {
    let limits = Limits {
        chain_entries: 20_000,
        ..Limits::default()
    };
    for (row, catalog, page) in [
        ("shared", "", "/Shared 10 0 R"),
        ("roles", "/Threads 10 0 R", "/Annots 10 0 R"),
        ("thumb", "", "/Thumb 10 0 R"),
    ] {
        for (pages, count, linearized) in [(10, 1_000, true), (20, 2_000, false)] {
            let input = many(pages, catalog, "", page, &[&references(11, count), "0"]);
            let doc = Document::open(Bytes::from(input), &limits).unwrap();
            let saved = doc.save(&options(true)).unwrap();
            let mut codes = saved.warnings.iter().map(|warning| warning.code);
            let ordinary = codes.any(|code| code == "pdf.linearization");
            assert_eq!(!ordinary, linearized, "{row}: {pages} x {count}");
        }
    }
}

/// The names of the tree all lead to one long array: past the limit of the items read the page the
/// document opens at is not looked for further, and the file begins with the first page.
#[test]
fn the_opening_page_is_looked_for_within_a_limit() {
    let limits = Limits {
        open_items: 20_000,
        ..Limits::default()
    };
    for (names, first) in [(10, 1), (40, 0)] {
        let pairs = "11 0 R null ".repeat(names);
        let tree = format!("<< /Names [{pairs} (two) [13 0 R /Fit]] >>");
        let long = format!("[{}]", "0 ".repeat(1_000));
        let catalog = "/Names << /Dests 10 0 R >> /OpenAction (two)";
        let input = many(2, catalog, "", "", &[&tree, &long]);
        let doc = Document::open(Bytes::from(input), &limits).unwrap();
        let saved = doc.save(&options(true)).unwrap();
        assert_eq!(check(&saved.bytes).unwrap().first, first, "{names} names");
    }
}

/// T9: a page object twice in the tree has no place in the page offset table, so the file is the
/// ordinary one, with a warning.
#[test]
fn a_page_twice_in_the_tree_is_not_linearized() {
    let input = ifpdf_cos::testing::document(&[
        ifpdf_cos::testing::CATALOG.to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 3 0 R] >>".to_vec(),
        ifpdf_cos::testing::page("4 0 R", "/Resources << >>"),
        ifpdf_cos::testing::paint("0 0 1 rg"),
    ]);
    let (_, saved) = save(&input, &options(true));
    let codes: Vec<&str> = saved.warnings.iter().map(|warning| warning.code).collect();
    assert_eq!(
        codes
            .iter()
            .filter(|code| **code == "pdf.linearization")
            .count(),
        1
    );
    let plain = save(&input, &options(false)).1;
    assert!(*saved.bytes == *plain.bytes);
}

/// The outputs of another program: `S395_FILES=<folder>` goes through the checker (acceptance of
/// L231, not a check of the engine).
#[test]
#[ignore = "needs the folder S395_FILES"]
fn foreign_files() {
    let folder = std::env::var_os("S395_FILES").unwrap();
    let mut paths: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "pdf"))
        .collect();
    paths.sort();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        match check(&std::fs::read(&path).unwrap()) {
            Ok(_) => println!("{name}: ok"),
            Err(error) => println!("{name}: {error}"),
        }
    }
}
