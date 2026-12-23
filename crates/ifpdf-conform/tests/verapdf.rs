//! veraPDF wrapper (P1a, 'Checks'). Without `PDFE_VERAPDF` the comparison is skipped, with
//! `PDFE_VERAPDF_REQUIRED=1` — a panic.
use std::fs;
use std::path::{Path, PathBuf};

use ifpdf_conform::testing::verapdf::{Answer, Flavour, Outcome, VeraPdf, answered, report};
use ifpdf_cos::testing::{document, page, paint, stream_object};

/// A one-page PDF; `stream` — the content stream dictionary (`/F` or empty).
fn pdf(stream: &str) -> Vec<u8> {
    let content = if stream.is_empty() {
        paint("0 g")
    } else {
        stream_object(b"0 g 0 0 40 40 re f", stream)
    };
    document(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page("4 0 R", ""),
        content,
    ])
}

/// A PDF with the standard security handler whose user password is not empty: `/O` and `/U` do not
/// match the empty password (ISO 32000-2 §7.6.4.4.5, algorithm 6).
fn locked() -> Vec<u8> {
    let o = "11".repeat(32);
    let u = "22".repeat(32);
    let pdf = document(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page("4 0 R", ""),
        paint("0 g"),
        format!("<< /Filter /Standard /V 1 /R 2 /O <{o}> /U <{u}> /P -4 >>").into_bytes(),
    ]);
    let id = "33".repeat(16);
    let text = String::from_utf8(pdf).unwrap();
    text.replacen(
        "/Root 1 0 R >>",
        &format!("/Root 1 0 R /Encrypt 5 0 R /ID [<{id}> <{id}>] >>"),
        1,
    )
    .into_bytes()
}

fn folder(root: &Path, name: &str, files: &[(&str, Vec<u8>)]) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    for (file, bytes) in files {
        fs::write(dir.join(file), bytes).unwrap();
    }
    dir
}

#[test]
fn synthetic_files() {
    let Some(verapdf) = VeraPdf::find() else {
        return;
    };
    let root = std::env::temp_dir().join(format!("pdfe-conform-verapdf-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    // ISO 19005-2 §6.1.7.1: the stream dictionary has no `/F` — pair 2b `6.1.7.1-3`.
    let rules = folder(
        &root,
        "rules",
        &[
            ("with-f.pdf", pdf("/F (outside.bin)")),
            ("without-f.pdf", pdf("")),
        ],
    );
    let run = verapdf.validate(&rules, Flavour::A2b);
    assert!(run.files["with-f.pdf"].failed("6.1.7.1", "3"));
    assert!(!run.files["without-f.pdf"].failed("6.1.7.1", "3"));
    assert!(matches!(
        run.files["without-f.pdf"],
        Outcome::Validated { .. }
    ));

    let garbage = folder(&root, "garbage", &[("garbage.pdf", b"not a pdf".to_vec())]);
    let run = verapdf.validate(&garbage, Flavour::A2b);
    assert_eq!(run.files["garbage.pdf"], Outcome::ParseError);

    let encrypted = folder(&root, "locked", &[("locked.pdf", locked())]);
    let run = verapdf.validate(&encrypted, Flavour::A2b);
    assert_eq!(run.code, 8, "8: there are encrypted ones");
    assert_eq!(run.files["locked.pdf"], Outcome::Encrypted);

    fs::remove_dir_all(&root).unwrap();
}

#[test]
#[should_panic(expected = "PDFE_VERAPDF_REQUIRED=1")]
fn required_without_script_panics() {
    VeraPdf::locate(None, Some("1".into()));
}

#[test]
fn other_exception_is_an_outcome() {
    // An exception other than `PARSE` on one file does not abort the parsing of a folder report.
    let xml = r#"<report><jobs>
        <job><item><name>/x/a.pdf</name></item>
          <validationReport isCompliant="true"><details/></validationReport></job>
        <job><item><name>/x/b.pdf</name></item><taskException type="VALIDATE"/></job>
        <job><item><name>/x/c.pdf</name></item><taskException/></job>
        <job><item><name>/x/d.pdf</name></item><taskException type="PARSE"/></job>
        </jobs><batchSummary encrypted="0"/></report>"#;
    let names: Vec<String> = ["a.pdf", "b.pdf", "c.pdf", "d.pdf"]
        .map(str::to_owned)
        .to_vec();
    let files = report(xml, &names);
    assert_eq!(files["b.pdf"], Outcome::Exception("VALIDATE".to_owned()));
    assert_eq!(files["c.pdf"], Outcome::Exception(String::new()));
    assert_eq!(files["d.pdf"], Outcome::ParseError);
    assert!(matches!(
        files["a.pdf"],
        Outcome::Validated {
            compliant: true,
            ..
        }
    ));
    assert!(!files["b.pdf"].failed("6.1.7.1", "3"));
}

#[test]
#[should_panic(expected = "no <job> of the file b.pdf")]
fn input_without_job_panics() {
    let xml = r#"<report><jobs><job><item><name>/x/a.pdf</name></item>
        <validationReport isCompliant="true"><details/></validationReport></job></jobs>
        <batchSummary encrypted="0"/></report>"#;
    report(xml, &["a.pdf".to_owned(), "b.pdf".to_owned()]);
}

fn answer(code: i32, stdout: &str) -> Answer {
    Answer {
        code: Some(code),
        stdout: stdout.to_owned(),
        stderr: String::new(),
    }
}

/// Text in place of the report, with a code a report has: asked once more.
#[test]
fn no_report_is_asked_again() {
    let mut answers = [answer(1, "# no memory"), answer(0, "<report/>")].into_iter();
    let got = answered(|| answers.next().unwrap());
    assert_eq!((got.code, got.stdout.as_str()), (Some(0), "<report/>"));
}

#[test]
#[should_panic(expected = "exit code Some(1), stdout \"# no memory\"")]
fn no_report_twice_panics_with_the_text() {
    answered(|| answer(1, "# no memory"));
}
