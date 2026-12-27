//! The public lists of the records of what a page leaves out: `docs/guide/omitted-schema.json`
//! is the schema of the `-sifPDFOmitted` line, and the reasons table of `docs/guide/omitted.md`
//! is `REASONS`, id and sentence. With `PDFE_DOCS_BLESS=1` the schema file is rewritten first.
//!

/// The schema file equals the schema of the line the command line writes.
#[test]
fn schema_file() {
    let text = ifpdf::gs::omitted::schema();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/guide/omitted-schema.json"
    );
    if std::env::var_os("PDFE_DOCS_BLESS").is_some_and(|v| v == "1") {
        std::fs::write(path, &text).expect("the schema file is written");
    }
    let file = std::fs::read_to_string(path).unwrap_or_default();
    let line = file
        .lines()
        .zip(text.lines())
        .position(|(a, b)| a != b)
        .unwrap_or(file.lines().count().min(text.lines().count()));
    assert!(
        file == text,
        "{path} differs from the generated schema at line {}; rebuild with PDFE_DOCS_BLESS=1",
        line + 1
    );
}

/// The reasons tables of the guide are `REASONS`, for the repairs `REPAIR_REASONS` and for the
/// notes `NOTE_REASONS`: the same ids in the same order, each with its sentence. No id is both a
/// repair's and a note's: the id decides the set.
#[test]
fn reasons_table() {
    check_reasons("omitted.md", ifpdf_render::REASONS);
    check_reasons("repaired.md", ifpdf_render::REPAIR_REASONS);
    check_reasons("noted.md", ifpdf_render::NOTE_REASONS);
    for (id, _) in ifpdf_render::NOTE_REASONS {
        let repair = ifpdf_render::REPAIR_REASONS.iter().any(|(r, _)| r == id);
        assert!(!repair, "{id} is in both lists");
    }
}

fn check_reasons(name: &str, listed: &[(&str, &str)]) {
    let path = format!("{}/../../docs/guide/{name}", env!("CARGO_MANIFEST_DIR"));
    let page = std::fs::read_to_string(&path).expect("the guide page");
    let mut lines = page.lines().skip_while(|l| !l.starts_with("| Reason |"));
    let rows: Vec<(String, String)> = lines
        .by_ref()
        .skip(2)
        .take_while(|l| l.starts_with('|'))
        .filter_map(|l| {
            let cells: Vec<&str> = l.trim_matches('|').split(" | ").map(str::trim).collect();
            match cells.as_slice() {
                [id, text] => Some((id.trim_matches('`').to_string(), text.to_string())),
                _ => None,
            }
        })
        .collect();
    let reasons: Vec<(String, String)> = listed
        .iter()
        .map(|(id, text)| ((*id).to_string(), (*text).to_string()))
        .collect();
    assert_eq!(rows, reasons, "the reasons table of {path}");
}

/// Every kind name a line can hold is listed in the schema's `kind` and in the guide's record
/// table.
#[test]
fn kind_names_listed() {
    let mut set = ifpdf_render::Omissions::default();
    for kind in ifpdf_model::Painted::ALL {
        set.push(ifpdf_render::Omitted {
            kind,
            reason: "operands",
            clause: None,
            code: "pdf.content",
            text: String::new(),
            bounds: None,
            object: None,
            stream: None,
            offset: None,
            whole: true,
        });
    }
    let line = ifpdf::gs::omitted::PageLine::of(1, 1, &set);
    let schema: serde_json::Value =
        serde_json::from_str(&ifpdf::gs::omitted::schema()).expect("the schema");
    let listed = schema
        .pointer("/$defs/Record/properties/kind/description")
        .and_then(serde_json::Value::as_str)
        .expect("the kind's description")
        .replace('\n', " ");
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/guide/omitted.md");
    let page = std::fs::read_to_string(path).expect("the guide page");
    let row = page
        .lines()
        .find(|l| l.starts_with("| `kind` |"))
        .expect("the guide's kind row");
    assert_eq!(line.omitted.len(), ifpdf_model::Painted::ALL.len());
    for record in &line.omitted {
        let name = format!("`{}`", record.kind);
        assert!(listed.contains(&name), "{name} not in the schema: {listed}");
        assert!(row.contains(&name), "{name} not in {path}: {row}");
    }
}
