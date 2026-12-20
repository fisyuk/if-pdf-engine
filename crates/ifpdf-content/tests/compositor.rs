//! S1-245: the transparency sign in the resources of a page when its value is given by a reference.
//! The relation of every row: a value by a chain of references is the direct one (ISO 32000-2
//! §7.3.10); what gs does is measured (`docs/tasks/S1-245/measurements.md`, `s245_keys`,
//! `s245_holders`): it follows two references and no more.
mod common;

use std::collections::BTreeMap;

use common::{build, stream};
use ifpdf_content::Limits;
use ifpdf_content::compositor::{Walked, signs_and_gs};
use ifpdf_model::{Bytes, Document};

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
    signs_and_gs(&doc, &page, true, false, &Limits::default()).expect("within the limits")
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

/// S1-263 P2-1: a `/Stamp` with `/ca 0.5` after an entry without `/Subtype` in `/Annots`, default
/// reading: the page draws (the entry is left out, Table 166), so the sign of its sibling is found.
/// Catches the walk left on the list that refuses the page (the sign read as none).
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
