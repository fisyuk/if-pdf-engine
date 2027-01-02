//! The transparency sign in the resources of a page when its value is given by a reference. The
//! relation of every row: a value by a chain of references is the direct one (ISO 32000-2 §7.3.10);
//! what gs does is measured: it follows two references and no more.
//!
mod common;

use std::collections::BTreeMap;

use common::{build, stream};
use ifpdf_content::compositor::{Walked, cell_sign, overprint, signs_and_gs};
use ifpdf_content::{AnnotationChoice, Limits};
use ifpdf_model::{Bytes, Document, ObjId};

/// The page: `V` in a row stands for the value; its object, the last of a chain, is 20, 21 or 22.
struct Row {
    name: &'static str,
    resources: &'static str,
    /// Object 10, a stream where it has data.
    object: &'static str,
    value: &'static str,
    page: &'static str,
}

const ROW: Row = Row {
    name: "",
    resources: "",
    object: "",
    value: "",
    page: "",
};

fn rows() -> Vec<Row> {
    let state = |name, resources, value| Row {
        name,
        resources,
        value,
        ..ROW
    };
    let object = |name, resources, object, value| Row {
        name,
        resources,
        object,
        value,
        ..ROW
    };
    let annotation = |name, object, value| Row {
        name,
        object,
        value,
        page: "/Annots [10 0 R]",
        ..ROW
    };
    const X: &str = "/XObject << /X 10 0 R >>";
    vec![
        state("/ca", "/ExtGState << /G << /ca V >> >>", "0.5"),
        state("/CA", "/ExtGState << /G << /CA V >> >>", "0"),
        state("/BM", "/ExtGState << /G << /BM V >> >>", "/Multiply"),
        state(
            "/SMask",
            "/ExtGState << /G << /SMask V >> >>",
            "<< /S /Alpha >>",
        ),
        state("a state", "/ExtGState << /G V >>", "<< /ca 0.5 >>"),
        state("the states", "/ExtGState V", "<< /G << /ca 0.5 >> >>"),
        object(
            "/Group",
            X,
            "/Subtype /Form /Group V",
            "<< /S /Transparency >>",
        ),
        object("/Subtype /Form", X, "/Subtype V /Group << >>", "/Form"),
        object("/Subtype /Image", X, "/Subtype V /SMask 4 0 R", "/Image"),
        object("/SMaskInData", X, "/Subtype /Image /SMaskInData V", "1"),
        object(
            "/Resources of a form",
            X,
            "/Subtype /Form /Resources V",
            "<< /ExtGState << /G << /ca 0.5 >> >> >>",
        ),
        object(
            "/ExtGState of a shading pattern",
            "/Pattern << /X << /PatternType 2 /ExtGState V >> >>",
            "",
            "<< /ca 0.5 >>",
        ),
        object(
            "/Subtype /Type3",
            "/Font << /X << /Subtype V /Resources << /ExtGState << /G << /ca 0.5 >> >> >> >> >>",
            "",
            "/Type3",
        ),
        annotation("/ca of an annotation", "/Subtype /Stamp /ca V", "0.5"),
        annotation("/BM of an annotation", "/Subtype /Stamp /BM V", "/Multiply"),
        annotation("/Highlight", "/Subtype V", "/Highlight"),
    ]
}

/// Whether the page has a sign and whether gs finds one.
fn signs(row: &Row, resources: &str, value: &str, objects: &[(u32, &str)]) -> (bool, bool) {
    let (walked, gs) = walk(row, resources, value, objects);
    (walked.found, gs)
}

fn walk(row: &Row, resources: &str, value: &str, objects: &[(u32, &str)]) -> (Walked, bool) {
    let put = |text: &str| text.replace('V', value);
    let mut all = BTreeMap::from([
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R {} \
                 /Resources << {} {resources} >> >>",
                row.page,
                put(row.resources)
            )
            .into_bytes(),
        ),
        (4, stream(b"", b"")),
        (
            10,
            match row.page {
                "" => stream(put(row.object).as_bytes(), b""),
                _ => format!("<< /Type /Annot /Rect [0 0 1 1] {} >>", put(row.object)).into_bytes(),
            },
        ),
    ]);
    for (number, body) in objects {
        all.insert(*number, body.as_bytes().to_vec());
    }
    let doc = Document::open(
        Bytes::from(build(&all, b"")),
        &ifpdf_model::Limits::default(),
    )
    .expect("open");
    let page = doc.page(1).expect("page 1").expect("page");
    signs_and_gs(
        &doc,
        &page,
        ifpdf_model::AnnotationChoice::Print,
        false,
        &Limits::default(),
    )
    .expect("within the limits")
}

/// Every holder of a value, the value direct and by one, two and three references. Catches a key of
/// the walk read as a direct object only (`/ca`, `/CA`, `/BM`, `/SMaskInData`, `/Subtype`, the
/// annotation: the page painted opaque without a message), one read past a single reference
/// (`/SMask`, `/Group`, the `/ExtGState` of a pattern), and a chain taken for one gs follows.
#[test]
fn a_sign_by_a_reference_is_the_sign() {
    for row in rows() {
        let chains: [(&str, &[(u32, &str)]); 4] = [
            (row.value, &[]),
            ("20 0 R", &[(20, row.value)]),
            ("20 0 R", &[(20, "21 0 R"), (21, row.value)]),
            ("20 0 R", &[(20, "21 0 R"), (21, "22 0 R"), (22, row.value)]),
        ];
        for (references, (value, objects)) in chains.into_iter().enumerate() {
            assert_eq!(
                signs(&row, "", value, objects),
                (true, references < 3),
                "{}, {references} references",
                row.name
            );
        }
    }
}

/// A reference that leads to no value is no sign: an undefined object, at once and behind another
/// reference, null, a ring. A sign gs finds beside one behind three references: gs composes too.
/// Catches a ring that does not end, and a sign by the standard alone where gs has one.
#[test]
fn no_value_is_no_sign() {
    let far = [(20, "21 0 R"), (21, "22 0 R"), (22, "0.5")];
    let row = &rows()[0];
    let empty: [&[(u32, &str)]; 5] = [
        &[],
        &[(20, "99 0 R")],
        &[(20, "null")],
        &[(20, "20 0 R")],
        &[(20, "21 0 R"), (21, "20 0 R")],
    ];
    for objects in empty {
        assert_eq!(
            signs(row, "", "20 0 R", objects),
            (false, false),
            "{objects:?}"
        );
    }
    let group = "/XObject << /X << /Subtype /Form /Group << >> >> >>";
    assert_eq!(signs(row, group, "20 0 R", &far), (true, true));
}

/// A page read twice, past two references and then to the end of every chain, counts each walk from
/// nothing: its work is that of the same page with the value behind two. Catches a count that runs
/// on from the first walk and refuses a page that fits the limit.
#[test]
fn the_second_walk_counts_its_own_work() {
    let row = &rows()[0];
    let near = [(20, "21 0 R"), (21, "1"), (22, "1")];
    let far = [(20, "21 0 R"), (21, "22 0 R"), (22, "1")];
    let of = |objects: &[(u32, &str)]| walk(row, "", "20 0 R", objects).0;
    assert!(of(&near).items > 0);
    assert_eq!(of(&far).items, of(&near).items);
}

/// A `/Stamp` with `/ca 0.5` after an entry without `/Subtype` in `/Annots`, default reading: the
/// page draws (the entry is left out, Table 166), so the sign of its sibling is found. Catches the
/// walk left on the list that refuses the page (the sign read as none).
#[test]
fn a_sign_beside_an_entry_without_subtype_is_found() {
    let stamp = rows()
        .into_iter()
        .find(|row| row.name == "/ca of an annotation")
        .expect("the /ca row");
    let row = Row {
        page: "/Annots [11 0 R 10 0 R]",
        ..stamp
    };
    let entry = [(11, "<< /Type /Annot /Rect [0 0 1 1] >>")];
    assert_eq!(signs(&row, "", "0.5", &entry), (true, true));
}

/// A file of `pages` (the resources and other keys of each) and `objects` from 10; an object with
/// `/Subtype /Form` or `/PatternType 1` is a stream.
fn document(pages: &[&str], objects: &[(u32, &str)]) -> Document {
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", 3 + i)).collect();
    let mut all = BTreeMap::from([
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids.join(" "),
                pages.len()
            )
            .into_bytes(),
        ),
    ]);
    for (number, keys) in (3u32..).zip(pages) {
        let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {keys} >>");
        all.insert(number, page.into_bytes());
    }
    for (number, body) in objects {
        let data = body.contains("/Subtype /Form") || body.contains("/PatternType 1 ");
        let body = match data {
            true => stream(body.as_bytes(), b""),
            false => body.as_bytes().to_vec(),
        };
        all.insert(*number, body);
    }
    Document::open(
        Bytes::from(build(&all, b"")),
        &ifpdf_model::Limits::default(),
    )
    .expect("open")
}

/// The sign of overprint in every place a state can be reached from, read by the standard and not
/// as gs reads: past a missing entry, to the end of a chain, in every state of an appearance.
/// Catches a holder forgotten, a rule of gs taken over, a walk that does not end and an error that
/// hides the sign of another page.
#[test]
fn overprint_is_found_in_every_holder() {
    const OWN: &str = "/Resources << /ExtGState << /G << /op true >> >> >>";
    let form = format!("/Subtype /Form {OWN}");
    let cell = format!("/PatternType 1 {OWN}");
    let font = format!("<< /Type /Font /Subtype /Type3 {OWN} >>");
    let mask = "<< /SMask << /S /Alpha /G 10 0 R >> >>";
    let page = |resources: &str| format!("/Resources << {resources} >>");
    let states = |states: &str| page(&format!("/ExtGState << {states} >>"));
    let shading = "<< /PatternType 2 /ExtGState << /OP true >> >>";
    let deep = "/Subtype /Form /Resources << /XObject << /A 10 0 R /B 11 0 R >> >>";
    let on = Some((1, false));
    type Row<'a> = (
        &'a str,
        Vec<String>,
        Vec<(u32, &'a str)>,
        Option<(usize, bool)>,
    );
    let rows: [Row<'_>; 13] = [
        ("page", vec![states("/G << /OP true >>")], vec![], on),
        (
            "form",
            vec![page("/XObject << /X 10 0 R >>")],
            vec![(10, &form)],
            on,
        ),
        (
            "tiling pattern",
            vec![page("/Pattern << /P 10 0 R >>")],
            vec![(10, &cell)],
            on,
        ),
        (
            "shading pattern",
            vec![page("/Pattern << /P 10 0 R >>")],
            vec![(10, shading)],
            on,
        ),
        (
            "Type 3 font",
            vec![page("/Font << /F 10 0 R >>")],
            vec![(10, &font)],
            on,
        ),
        (
            "appearance",
            vec![
                "/Annots [<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /F 4 /AP << /N 10 0 R >> >>]"
                    .to_owned(),
            ],
            vec![(10, &form)],
            on,
        ),
        (
            "states of an appearance",
            vec![
                "/Annots [<< /Type /Annot /Subtype /Widget /Rect [0 0 9 9] /F 4 /AS /Off /AP << /N << /On 10 0 R >> >> >>]"
                    .to_owned(),
            ],
            vec![(10, &form)],
            on,
        ),
        (
            "soft mask",
            vec![states(&format!("/G {mask}"))],
            vec![(10, &form)],
            on,
        ),
        (
            "after a missing entry",
            vec![states("/A 99 0 R /G << /OP true >>")],
            vec![],
            on,
        ),
        (
            "a chain of three",
            vec![states("/G 10 0 R")],
            vec![(10, "11 0 R"), (11, "12 0 R"), (12, "<< /OP true >>")],
            on,
        ),
        (
            "a ring of forms",
            vec![page("/XObject << /X 10 0 R >>")],
            vec![(10, deep), (11, deep)],
            None,
        ),
        (
            "a broken page before",
            vec!["/Resources 7".to_owned(), states("/G << /OP true >>")],
            vec![],
            Some((2, false)),
        ),
        ("false", vec![states("/G << /OP false /op false >>")], vec![], None),
    ];
    for (name, pages, objects, want) in rows {
        let pages: Vec<&str> = pages.iter().map(String::as_str).collect();
        let found = overprint(&document(&pages, &objects), &Limits::default());
        assert_eq!(found.map(|o| (o.page, o.limit)), want, "{name}");
    }
}

/// The items count anew on each page and those of shared resources once in the document; over the
/// limit the sign is taken as present, with the page. Catches a walk that grows with the pages, and
/// a large file knocked out in silence.
#[test]
fn overprint_over_a_limit_is_taken_as_present() {
    let states = "/ExtGState << /A << /CA 1 >> /B << /CA 1 >> /C << /CA 1 >> /D << /CA 1 >> >>";
    let resources = format!("<< {states} >>");
    let own = format!("/Resources {resources}");
    // An annotation of six keys in its list, no state of its appearance is a stream.
    let list =
        "[<< /Type /Annot /Subtype /Stamp /T (a) /F 4 /Rect [0 0 9 9] /AP << /N << /A 1 >> >> >>]";
    let annotation = format!("/Annots {list}");
    let names = "<< /A 1 /B 1 /C 1 /D 1 /E 1 >>";
    let appearance = "/Annots [<< /Subtype /Stamp /AP << /N 10 0 R >> >>]";
    let state = "/Resources << /ExtGState << /A << /CA 1 >> >> >>";
    // What both pages share, object 10, and what page 2 has of its own. Page 1 counts 8: four
    // entries and four states of one key; the list; an annotation of two keys and five names.
    for (shared, object, more) in [
        ("/Resources 10 0 R", resources.as_str(), annotation.as_str()),
        (
            "/Resources << /ExtGState 10 0 R >>",
            &states["/ExtGState ".len()..],
            &annotation,
        ),
        ("/Annots 10 0 R", list, &own),
        (appearance, names, state),
    ] {
        let doc = document(&[shared, &format!("{shared} {more}")], &[(10, object)]);
        let of = |items: usize| {
            let limits = Limits {
                items,
                ..Limits::default()
            };
            overprint(&doc, &limits).map(|o| (o.page, o.limit))
        };
        assert_eq!(of(8), None, "{shared}");
        assert_eq!(of(7), Some((1, true)), "{shared}");
    }
}

/// A shared sub-dictionary is counted as written at each holder, its entries that lead nowhere
/// too, for a page and for a pattern cell.
#[test]
fn entries_that_lead_nowhere_are_counted() {
    let states: String = (0..1000).map(|at| format!("/G{at} 99 0 R ")).collect();
    let forms: String = (0..5)
        .map(|at| format!("/X{at} {} 0 R ", 10 + at))
        .collect();
    let resources = format!("/Resources << /XObject << {forms} >> >>");
    let mut objects = BTreeMap::from([
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {resources} >>").into_bytes(),
        ),
        (
            4,
            stream(format!("/PatternType 1 {resources}").as_bytes(), b""),
        ),
        (20, format!("<< {states} >>").into_bytes()),
    ]);
    for at in 10..15 {
        let keys =
            b"/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << /ExtGState 20 0 R >>";
        objects.insert(at, stream(keys, b""));
    }
    let doc = Document::open(
        Bytes::from(build(&objects, b"")),
        &ifpdf_model::Limits::default(),
    )
    .expect("file");
    let page = doc.page(1).expect("page").expect("page 1");
    let limits = Limits::default();
    let (walked, _) = signs_and_gs(&doc, &page, AnnotationChoice::None, false, &limits)
        .expect("within the limits");
    assert!(!walked.found && walked.items >= 5000, "{walked:?}");
    let cell = doc.value(ObjId::new(4, 0)).expect("read").expect("cell");
    let (found, items) = cell_sign(&doc, &cell, false, &limits);
    assert!(!found && items >= 5000, "{items}");
}
