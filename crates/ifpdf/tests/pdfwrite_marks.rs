//! Marks in the text of `-c`: from the command line to the written file, read back through
//! `Document`.
mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{dir, open, raw_pdf, raws};
use ifpdf::GsEnv;
use ifpdf::gs::run;
use ifpdf_model::{Body, BoxKind, Dict, Document, ObjId, Object};

/// `gs -q -sDEVICE=<device> -o <d>/<output> …` with the inputs of `d`: the exit code and stderr.
fn attempt(d: &Path, device: &str, output: &str, args: &[&str]) -> (i32, String) {
    let at = |name: &str| d.join(name).into_os_string();
    let mut all: Vec<OsString> = vec!["-q".into(), format!("-sDEVICE={device}").into()];
    all.extend(["-o".into(), at(output)]);
    all.extend(args.iter().map(|arg| match arg.ends_with(".pdf") {
        true => at(arg),
        false => OsString::from(arg),
    }));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    (code, String::from_utf8_lossy(&err).into_owned())
}

fn written(d: &Path, output: &str, args: &[&str]) -> (Document, String) {
    let (code, err) = attempt(d, "pdfwrite", output, args);
    assert_eq!(code, 0, "{args:?}: {err}");
    (open(&std::fs::read(d.join(output)).expect("output")), err)
}

/// Two pages of 200 x 300 pt and a bookmark `title` to the first one.
fn input(title: &str) -> Vec<u8> {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents 5 0 R \
                /Resources << >> >>";
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R >>".into(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".into(),
        page.into(),
        page.into(),
        common::stream("", "0 0 1 rg 10 10 150 200 re f"),
        "<< /Type /Outlines /First 7 0 R /Last 7 0 R /Count 1 >>".into(),
        format!("<< /Title ({title}) /Parent 6 0 R /Dest [3 0 R /Fit] >>"),
    ])
}

fn crops(doc: &Document) -> Vec<Option<[f64; 4]>> {
    (1..=doc.page_count())
        .map(|n| {
            let page = doc.page(n).expect("page").expect("reads");
            let crop = page.declared(BoxKind::Crop).expect("crop").value;
            crop.map(|corners| corners.0)
        })
        .collect()
}

fn dict(doc: &Document, object: Option<&Object>) -> Dict {
    let Some(Object::Ref(id)) = object else {
        panic!("no reference: {object:?}")
    };
    match doc.get(*id).expect("get").as_deref().map(|p| &p.body) {
        Some(Body::Object(Object::Dict(dict))) => dict.clone(),
        other => panic!("{other:?}"),
    }
}

/// The top-level bookmarks: the title and the page object of the destination.
fn bookmarks(doc: &Document) -> Vec<(String, Option<ObjId>)> {
    let mut out = Vec::new();
    let mut at = dict(doc, doc.catalog().get(b"Outlines"))
        .get(b"First")
        .cloned();
    while at.is_some() {
        let item = dict(doc, at.as_ref());
        let Some(Object::Str(title)) = item.get(b"Title") else {
            panic!("no title")
        };
        let page = match item.get(b"Dest") {
            Some(Object::Array(dest)) => match dest.first() {
                Some(Object::Ref(id)) => Some(*id),
                _ => None,
            },
            _ => None,
        };
        out.push((String::from_utf8_lossy(title).into_owned(), page));
        at = item.get(b"Next").cloned();
    }
    out
}

/// T5: the lines of the guides and the places the units do not reach. Catches a program that is
/// parsed but not carried to the writer, one that runs after the output is written, `/PAGE` and its
/// warnings once per file, wrong numbers of joined bookmarks, a `-c` text that reads any file.
#[test]
fn command_lines_of_the_guides() {
    let d = dir("s1396-marks");
    std::fs::write(d.join("a.pdf"), input("A")).expect("input");
    std::fs::write(d.join("b.pdf"), input("B")).expect("input");
    let crop = Some([20.0, 20.0, 120.0, 120.0]);
    let mark = "[/CropBox [20 20 120 120]";

    // (1) The crop in one `-c` and in two.
    let whole = format!("{mark} /PAGES pdfmark");
    for args in [
        &["-c", &whole, "-f", "a.pdf"][..],
        &["-c", mark, "-c", " /PAGES pdfmark", "-f", "a.pdf"],
    ] {
        let (doc, err) = written(&d, "crop.pdf", args);
        assert_eq!((crops(&doc), err), (vec![crop, crop], String::new()));
    }

    // (2) The page mode alone.
    let mode = "[/PageMode /UseThumbs /DOCVIEW pdfmark";
    let (doc, err) = written(&d, "mode.pdf", &["a.pdf", "-c", mode]);
    let got = doc.catalog().get(b"PageMode").cloned();
    assert_eq!(got, Some(Object::Name(ifpdf_model::Name::new("UseThumbs"))));
    assert!(!doc.catalog().contains_key(b"OpenAction"));
    assert_eq!(err, "");

    // (3) A raster device runs the marks and draws the same page.
    for (output, args) in [
        ("plain.png", &["-r72", "a.pdf"][..]),
        ("crop.png", &["-r72", "-c", &whole, "-f", "a.pdf"]),
    ] {
        let (code, err) = attempt(&d, "png16m", output, args);
        assert_eq!((code, err), (0, String::new()));
    }
    let read = |name: &str| std::fs::read(d.join(name)).expect("output");
    assert!(read("plain.png") == read("crop.png"), "another raster");

    // (4), (6), (8) Refusals leave no file.
    let secret = d.join("b.pdf");
    let secret = format!(
        "({}) (r) file pop [/Title (T) /DOCINFO pdfmark",
        secret.to_str().expect("UTF-8 path").replace('\\', "/")
    );
    let refused: [(&str, &[&str], &str); 3] = [
        (
            "no.pdf",
            &["a.pdf", "-c", "[/Title NewT /DOCINFO pdfmark"],
            "-c:1: undefined in NewT; ",
        ),
        (
            "no%d.pdf",
            &["a.pdf", "-c", "[/Title (T) /Page 1 /OUT pdfmark"],
            "-c:1: /OUT pdfmark names a page of the whole output",
        ),
        (
            "no.pdf",
            &["-c", &secret, "-f", "a.pdf"],
            "-c:1: invalidfileaccess in file",
        ),
    ];
    for (output, args, want) in refused {
        let (code, err) = attempt(&d, "pdfwrite", output, args);
        assert_eq!(code, 1, "{args:?}: {err}");
        assert!(
            err.contains(&format!("Error: postscript.pdfmark: {want}")),
            "{err}"
        );
        assert!(!d.join(output.replace("%d", "1")).exists(), "{args:?}");
    }

    // (5) A file per page: `/PAGE` in the first alone, the warning of `/PAGES` once.
    let marks = format!("{mark} /PAGE pdfmark [/CropBox [400 400 500 500] /PAGES pdfmark");
    let (code, err) = attempt(&d, "pdfwrite", "p%d.pdf", &["-c", &marks, "-f", "a.pdf"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(crops(&open(&read("p1.pdf"))), [crop]);
    assert_eq!(crops(&open(&read("p2.pdf"))), [None]);
    assert_eq!(
        err.matches("Warning: postscript.pdfmark: -c:1: ").count(),
        1,
        "{err}"
    );

    // (7) Between two inputs: the second bookmark of three, the first page of the second input.
    let marks = format!("[/Title (M) /OUT pdfmark {mark} /PAGE pdfmark");
    let (doc, err) = written(&d, "two.pdf", &["a.pdf", "-c", &marks, "-f", "b.pdf"]);
    let id = |n: usize| doc.page_value(n).expect("page").expect("reads").id();
    let want = [("A", 1), ("M", 3), ("B", 3)].map(|(title, n)| (title.to_owned(), id(n)));
    assert_eq!(bookmarks(&doc), want);
    assert_eq!(
        (crops(&doc), err),
        (vec![None, None, crop, None], String::new())
    );
}

/// The text of the XMP packet of the catalog.
fn packet(doc: &Document) -> String {
    let Some(Object::Ref(id)) = doc.catalog().get(b"Metadata") else {
        panic!("no packet")
    };
    let parsed = doc.get(*id).expect("get").expect("present");
    let Body::Stream(stream) = &parsed.body else {
        panic!("a stream")
    };
    let mut data = Vec::new();
    let mut work = ifpdf_cos::filter::Work::new(1 << 16);
    let push = |block: &[u8]| data.extend_from_slice(block);
    let decoded = doc.store().decode(stream, 1 << 16, &mut work, push);
    decoded.expect("decoded");
    String::from_utf8(data).expect("UTF-8")
}

/// A `/DOCINFO` mark over a trailer `/Info` that is no reference to a dictionary. What is read of
/// it is the input's own, on either side of the input; the mark's keys go into an object the
/// trailer refers to and into the packet. Catches the information of a direct dictionary or behind
/// a chain of references lost to the mark, a refusal, the two that disagree.
#[test]
fn docinfo_over_a_damaged_info() {
    let d = dir("s1392-marks-info");
    let xmp = "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
        <rdf:Description rdf:about='' xmlns:pdf='http://ns.adobe.com/pdf/1.3/'>\
        <pdf:Keywords>InK</pdf:Keywords></rdf:Description></rdf:RDF>";
    let bodies = [
        "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] >>".into(),
        common::stream("/Type /Metadata /Subtype /XML", xmp),
        "6 0 R".into(),
        "<< /Title (InT) /Author (InA) >>".into(),
        "[ 1 ]".into(),
    ];
    let mark = "[ /Title (NewT) /Subject (NewS) /DOCINFO pdfmark";
    for (info, read) in [
        ("<< /Title (InT) /Author (InA) >>", true),
        ("5 0 R", true),
        ("7 0 R", false),
        ("99 0 R", false),
        ("(text)", false),
    ] {
        let mut pdf = raw_pdf(&bodies);
        let root = b"/Root 1 0 R";
        let at = pdf.windows(root.len()).rposition(|w| w == root);
        let at = at.expect("a trailer") + root.len();
        pdf.splice(at..at, format!(" /Info {info}").into_bytes());
        std::fs::write(d.join("in.pdf"), pdf).expect("input");
        for (behind, args) in [
            (false, ["-c", mark, "-f", "in.pdf"]),
            (true, ["-f", "in.pdf", "-c", mark]),
        ] {
            let (doc, err) = written(&d, "out.pdf", &args);
            let name = format!("{info}, behind the input: {behind}: {err}");
            let trailer = doc.store().trailer().get(b"Info");
            assert!(matches!(trailer, Some(Object::Ref(_))), "{name}");
            let held = doc.info().expect("information");
            let text = |key: &str| match held.get(key.as_bytes()) {
                Some(Object::Str(text)) => String::from_utf8_lossy(text).into_owned(),
                _ => String::new(),
            };
            let new = behind || !read;
            assert_eq!(text("Title"), if new { "NewT" } else { "InT" }, "{name}");
            assert_eq!(text("Author"), if read { "InA" } else { "" }, "{name}");
            assert_eq!(text("Subject"), "NewS", "{name}");
            let xmp = packet(&doc);
            assert!(xmp.contains("InK") && xmp.contains("NewS"), "{name}: {xmp}");
            assert_eq!(xmp.contains("NewT"), new, "{name}: {xmp}");
        }
    }
}

/// Marks go by the pages of the mended tree, whatever `/Count` says: a bookmark names the object a
/// page that was a stream got. Catches numbers by `/Count` and a destination or a box in the old
/// object.
#[test]
fn marks_on_a_mended_page_tree() {
    let d = dir("s1392-marks-tree");
    let page = "/Type /Page /Parent 2 0 R /MediaBox [0 0 200 300]";
    let pdf = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 7 /Kids [3 0 R 12 4 0 R] >>".into(),
        format!("<< {page} >>"),
        common::stream(page, "x"),
    ]);
    std::fs::write(d.join("in.pdf"), pdf).expect("input");
    let marks = "[ /CropBox [5 5 50 50] /PAGES pdfmark [ /Title (T) /Page 2 /OUT pdfmark";
    let (doc, err) = written(&d, "out.pdf", &["in.pdf", "-c", marks]);
    let crop = Some([5.0, 5.0, 50.0, 50.0]);
    assert_eq!(crops(&doc), [crop, crop], "{err}");
    let second = doc.page(2).expect("page").expect("reads").id();
    assert!(second.is_some());
    assert_eq!(bookmarks(&doc), [("T".to_owned(), second)]);
}

/// The colour space of each image of a file.
fn image_spaces(bytes: &[u8]) -> Vec<Option<Object>> {
    let doc = open(bytes);
    let mut found = Vec::new();
    for number in raws(bytes).into_keys() {
        let parsed = doc.get(ObjId::new(number, 0)).expect("object");
        if let Some(Body::Stream(s)) = parsed.map(|p| p.body.clone())
            && s.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image")
        {
            found.push(s.dict.get(b"ColorSpace").cloned());
        }
    }
    found
}

/// The place of the marks among the steps of the write: behind the page turn and
/// `-dHaveTransparency=false`, before the lowering of the version. The text outside the crop of a
/// mark counts for the turn, as in gs 10.08.0; an output intent of a mark gives the lowering its
/// colour, but comes too late for the flattening on request. Catches marks applied before the first
/// two or after the third: a page left lying, a DeviceRGB image beside the CMYK condition of the
/// mark.
#[test]
fn marks_among_the_steps() {
    let d = dir("s394-marks");
    let text = "BT /H 6 Tf 0 1 -1 0 100 100 Tm (aaaaaaaaaaaaaaaaaaaa) Tj ET \
                BT /H 6 Tf 20 20 Td (aaa) Tj ET /G gs 1 0 0 rg 0 0 200 300 re f";
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents 4 0 R /Resources << \
                /Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
                /ExtGState << /G << /ca 0.5 >> >> >> >>";
    let input = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        page.into(),
        common::stream("", text),
    ]);
    std::fs::write(d.join("a.pdf"), input).expect("input");

    // 20 characters at 90 degrees outside the crop of the mark, 3 upright ones inside.
    let crop = "[/CropBox [0 0 200 90] /PAGE pdfmark";
    let turn = "-dAutoRotatePages=/PageByPage";
    let (doc, err) = written(&d, "turn.pdf", &[turn, "-c", crop, "-f", "a.pdf"]);
    let rotate = doc.page(1).expect("page").expect("reads").rotate();
    assert_eq!((rotate, err), (90, String::new()));
    assert_eq!(crops(&doc), [Some([0.0, 0.0, 200.0, 90.0])]);

    let profile = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    let profile = profile.to_str().expect("UTF-8 path").replace('\\', "/");
    let permit = format!("--permit-file-read={profile}");
    let intent = |profile: &str, n: u8| {
        format!(
            "[/_objdef {{p}} /type /stream /OBJ pdfmark [{{p}} << /N {n} >> /PUT pdfmark \
             [{{p}} ({profile}) (r) file /PUT pdfmark \
             [{{Catalog}} << /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX \
             /OutputConditionIdentifier (PSO) /DestOutputProfile {{p}} >>] >> /PUT pdfmark"
        )
    };
    let cmyk = intent(&profile, 4);
    // The condition of the file is what stands after the marks: `cmyk.pdf` declares a CMYK one, and
    // the definition replaces it by an RGB one.
    let (_, err) = written(&d, "cmyk.pdf", &[&permit, "-c", &cmyk, "-f", "a.pdf"]);
    assert_eq!(err, "");
    let rgb = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color/profiles/sRGB.icc");
    let rgb = rgb.to_str().expect("UTF-8 path").replace('\\', "/");
    let read_rgb = format!("--permit-file-read={rgb}");
    let rgb = intent(&rgb, 3);
    let flat = "-dHaveTransparency=false";
    for (permit, key, intent, input, space) in [
        (
            &permit,
            "-dCompatibilityLevel=1.3",
            &cmyk,
            "a.pdf",
            "DeviceCMYK",
        ),
        (&permit, flat, &cmyk, "a.pdf", "DeviceCMYK"),
        (&read_rgb, flat, &rgb, "cmyk.pdf", "DeviceRGB"),
    ] {
        let args = [permit, "-r72", key, "-c", intent, "-f", input];
        let (_, err) = written(&d, "flat.pdf", &args);
        assert_eq!(err, "", "{key} {input}");
        let spaces = image_spaces(&std::fs::read(d.join("flat.pdf")).expect("output"));
        let want = Object::Name(ifpdf_model::Name::new(space));
        assert_eq!(spaces, [Some(want)], "{key} {input}");
    }
}
