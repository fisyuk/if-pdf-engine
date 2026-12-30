//! `pdfwrite`, base: a copy without keys, the unreachable — path (A), base keys, default values,
//! 'not ready', refusals, conditions on the file, without pages, a broken input, stdout, `%d`,
//! version and write layout. Without gs: the check against gs is `pdfwrite_gs.rs`.
//!

mod common;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

use common::{
    bin, boxes_pdf, call, dir, nav_objs, nav_pdf, open, page_pdf, pdf, plates, raw_pdf, raws,
    sizes_pdf, stream, untouched,
};
use ifpdf::pdfwrite::keys::{KEYS, State, TRANSFORM_NOT_READY};
use ifpdf::{GsEnv, run};
use ifpdf_model::{BoxKind, Layout, SaveOptions};

/// The outcome of an in-process run.
struct Ran {
    code: i32,
    out: Vec<u8>,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite …` in process; `{d}` in the arguments is the test folder.
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    let dir = d.to_str().expect("UTF-8 path");
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into()];
    all.extend(args.iter().map(|a| OsString::from(a.replace("{d}", dir))));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        out,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn write(d: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(d.join(name), bytes).expect("synthetics");
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn has(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// Without keys — a copy of the selected pages (S-3): all objects byte for byte, the input version,
/// a non-embedded font stays non-embedded, an image stays as before; two runs — the same bytes.
#[test]
fn copy_without_switches() {
    let d = dir("pw-copy");
    let input = {
        let mut b = page_pdf(
            "BT /F1 12 Tf 2 2 Td (Hi) Tj ET q 10 0 0 10 40 10 cm /Im1 Do Q",
            "/Font << /F1 5 0 R >> /XObject << /Im1 6 0 R >>",
            "",
            "",
            &[
                "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding >>"
                    .to_owned(),
                stream(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8",
                    "\u{0}\u{0}\u{0}\u{7f}\u{7f}\u{0}\u{0}\u{0}",
                ),
            ],
        );
        // Input version 1.4: without keys the output stays 1.4 (gs writes 1.7).
        b[5..8].copy_from_slice(b"1.4");
        b
    };
    write(&d, "in.pdf", &input);
    let r = pdfwrite(&d, &["-o", "{d}/a.pdf", "{d}/in.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let a = read(&d, "a.pdf");
    assert_eq!(
        untouched(&input, &a, &[]),
        raws(&input).len(),
        "all objects are as before"
    );
    let doc = open(&a);
    assert_eq!(doc.version(), ifpdf_model::Version { major: 1, minor: 4 });
    let facts = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())
        .expect("info")
        .data;
    assert!(
        facts.fonts.iter().all(|f| !f.embedded),
        "the font is not embedded"
    );
    assert_eq!(facts.images.len(), 1);
    // Principle 5: the same input and keys — the same bytes.
    let r = pdfwrite(&d, &["-o", "{d}/b.pdf", "{d}/in.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(a, read(&d, "b.pdf"));
    // With every page kept nothing of a navigation is touched, its dead links and labels
    // without index 0 included.
    let nav = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R /Names << /Dests 6 0 R >> \
         /PageLabels << /Nums [1 << /S /r >>] >> >>"
            .into(),
        "<< /Type /Pages /Kids [3 0 R 8 0 R] /Count 2 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> /Annots [7 0 R] >>"
            .into(),
        "<< /First 5 0 R /Last 5 0 R /Count 1 >>".into(),
        "<< /Title (t) /Parent 4 0 R /A << /S /GoTo >> >>".into(),
        "<< /Names [(a) [null /Fit] (b) [3 0 R /Fit]] >>".into(),
        "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /Dest (a) >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> >>".into(),
    ]);
    write(&d, "nav.pdf", &nav);
    let r = pdfwrite(&d, &["-o", "{d}/n.pdf", "{d}/nav.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(untouched(&nav, &read(&d, "n.pdf"), &[]), raws(&nav).len());
    // Progress lines without `-q` — as gs (R8).
    let o = call(&bin(), &["-sDEVICE=pdfwrite", "-o", "c.pdf", "in.pdf"], &d);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!(
            "{}\nProcessing pages 1 through 1.\nPage 1\n",
            ifpdf::banner()
        )
    );
}

/// Path (A) R8: page selection and merge — the objects of removed pages are not in the output
/// (`%page-N` marks in the uncompressed content; the positive control is the mark of a remaining
/// page), destinations on removed pages go by the transfer rule, references to the remaining ones are
/// in place. Rollbacks: `strip_unreachable: false` and without replacing references —
/// marks 1 and 3 are in the output, the test is red.
#[test]
fn unreachable_not_written() {
    let d = dir("pw-path-a");
    // Page 2 shows `A-7`.
    let mut nav = nav_objs("");
    nav[0] = nav[0].replace(
        "/Dests 14 0 R",
        "/Dests 14 0 R /PageLabels << /Nums [0 << /S /r >> 1 << /S /D /P (A-) /St 7 >>] >>",
    );
    let nav = raw_pdf(&nav);
    write(&d, "nav.pdf", &nav);
    write(&d, "a.pdf", &nav_pdf("a-"));
    write(&d, "b.pdf", &nav_pdf("b-"));
    let r = pdfwrite(
        &d,
        &[
            "-dFirstPage=2",
            "-dLastPage=2",
            "-o",
            "{d}/o.pdf",
            "{d}/nav.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let o = read(&d, "o.pdf");
    assert!(has(&o, "%page-2"), "positive control");
    assert!(
        !has(&o, "%page-1") && !has(&o, "%page-3"),
        "removed pages in the output"
    );
    assert!(
        r.err.contains("Warning: pdfwrite.page_ref: ") && r.err.contains(": 10\n"),
        "{}",
        r.err
    );
    let objects = raws(&o);
    for gone in [3, 5, 6, 8] {
        assert!(!objects.contains_key(&gone), "object {gone} is written");
    }
    let text = |n: u32| String::from_utf8_lossy(&objects[&n]).into_owned();
    // o1, o3: the destination to a removed page is removed as a whole; o2 is in place.
    assert!(!text(10).contains("/Dest"), "{}", text(10));
    assert!(text(11).contains("/D [4 0 R /Fit]"), "{}", text(11));
    assert!(!text(12).contains("/Dest"), "{}", text(12));
    // The names of pages 1 and 3 are in neither place, `(n2)` is found.
    let doc = open(&o);
    let names = doc
        .catalog()
        .get(b"Names")
        .and_then(|v| v.as_dict().cloned());
    let tree = names.and_then(|v| v.get(b"Dests").and_then(|v| v.as_dict().cloned()));
    let tree = format!("{:?}", tree.expect("the name tree"));
    let key = |n: &str| format!("{:?}", ifpdf_model::Object::Str(n.as_bytes().to_vec()));
    assert!(tree.contains(&key("n2")), "{tree}");
    assert!(
        !tree.contains(&key("n1")) && !tree.contains(&key("n3")),
        "{tree}"
    );
    assert!(doc.catalog().get(b"Dests").is_none(), "{:?}", doc.catalog());
    let labels = doc
        .catalog()
        .get(b"PageLabels")
        .and_then(|v| v.as_dict().cloned());
    let labels = format!("{:?}", labels.expect("labels"));
    let own = open(&nav)
        .catalog()
        .get(b"PageLabels")
        .and_then(|v| v.as_dict().cloned());
    let Some(ifpdf_model::Object::Array(own)) = own.as_ref().and_then(|v| v.get(b"Nums")) else {
        panic!("labels of the input");
    };
    for (_, value) in own[3].as_dict().expect("a range").iter() {
        assert!(labels.contains(&format!("{value:?}")), "{labels}");
    }
    assert!(!labels.contains(&format!("{:?}", own[1])), "{labels}");
    assert!(!r.err.contains("edit.page_labels"), "{}", r.err);
    // References of page 2: to removed ones, explicit or by a name, without a destination or an
    // action, to the remaining one in place.
    for n in [15, 17, 18] {
        assert!(!text(n).contains("/Dest"), "{}", text(n));
    }
    assert!(!text(16).contains("/A "), "{}", text(16));
    assert!(text(19).contains("/Dest [4 0 R /Fit]"), "{}", text(19));
    // Other objects — byte for byte with the old numbers.
    let same = untouched(&nav, &o, &[1, 10, 12, 15, 16, 17, 18]);
    // Pages 4 and 7, the outline 9, its item 11 and the link 19.
    assert_eq!(same, 5);
    // A merge of two inputs with a page selection — the same.
    let r = pdfwrite(
        &d,
        &[
            "-sPageList=1",
            "-o",
            "{d}/m.pdf",
            "{d}/a.pdf",
            "-sPageList=3",
            "{d}/b.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let m = read(&d, "m.pdf");
    assert!(
        has(&m, "%a-page-1") && has(&m, "%b-page-3"),
        "positive control"
    );
    for gone in ["%a-page-2", "%a-page-3", "%b-page-1", "%b-page-2"] {
        assert!(!has(&m, gone), "{gone} in the merge output");
    }
    assert_eq!(open(&m).page_count(), 2);
    // A merge of all pages of two inputs: the pages of all inputs are in place.
    let r = pdfwrite(&d, &["-o", "{d}/all.pdf", "{d}/a.pdf", "{d}/b.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let all = read(&d, "all.pdf");
    for p in 1..=3 {
        assert!(has(&all, &format!("%a-page-{p}")) && has(&all, &format!("%b-page-{p}")));
    }
    assert_eq!(open(&all).page_count(), 6);
}

/// References of the output page `n`: the left edge of `/Rect` → the annotation dictionary.
fn links(
    doc: &ifpdf_model::Document,
    n: usize,
) -> std::collections::BTreeMap<i64, ifpdf_model::Dict> {
    use ifpdf_model::Object;
    let page = doc.page(n).expect("page").expect("readable");
    let Some(Object::Array(annots)) = page.dict().get(b"Annots") else {
        panic!("page {n}: no /Annots");
    };
    annots
        .iter()
        .map(|a| {
            let Object::Ref(id) = a else {
                panic!("a direct annotation")
            };
            let value = doc.value(*id).expect("readable").expect("exists");
            let dict = value.dict().expect("dictionary").clone();
            let Some(Object::Array(rect)) = dict.get(b"Rect") else {
                panic!("no /Rect")
            };
            (rect[0].as_int().expect("integer"), dict)
        })
        .collect()
}

/// The page to which the explicit destination `/Dest` (or `/D` of the `/A` action) of a link leads.
fn goes_to(doc: &ifpdf_model::Document, link: &ifpdf_model::Dict) -> Option<ifpdf_model::ObjId> {
    use ifpdf_model::Object;
    let action;
    let dest = match link.get(b"A") {
        Some(Object::Dict(a)) => a.get(b"D"),
        Some(Object::Ref(id)) => {
            action = doc.value(*id).ok()??.dict()?.clone();
            action.get(b"D")
        }
        _ => link.get(b"Dest"),
    };
    match dest? {
        Object::Array(items) => items.first()?.as_ref_id(),
        _ => None,
    }
}

/// The page to which `/D` of the action `key` of the `/AA` dictionary of `dict` leads (references
/// along the path are dereferenced).
fn aa_goes_to(
    doc: &ifpdf_model::Document,
    dict: &ifpdf_model::Dict,
    key: &[u8],
) -> Option<ifpdf_model::ObjId> {
    use ifpdf_model::Object;
    let deref = |o: &Object| -> Option<ifpdf_model::Dict> {
        match o {
            Object::Dict(d) => Some(d.clone()),
            Object::Ref(id) => doc.value(*id).ok()??.dict().cloned(),
            _ => None,
        }
    };
    let action = deref(deref(dict.get(b"AA")?)?.get(key)?)?;
    match action.get(b"D")? {
        Object::Array(items) => items.first()?.as_ref_id(),
        _ => None,
    }
}

/// A merge: the named destinations of the links of the second input — `/Dest`, `/A`, `/AA` of a
/// link and `/AA` of a page — made explicit onto its own pages (in `nav.pdf` the names coincide, as
/// in LaTeX documents); the links of the first input — by names through its tree; the equal names
/// of the second input are not added — `Warning: pdfwrite.join_names` with a count;
/// `transfer.named_dest` is not printed. No name in the input — the destination is removed,
/// `Warning: pdfwrite.named_dest` with a count; a GoTo under a private link key is expanded too.
/// Rollbacks: without expansion — a link of the second input leads through the name of the first,
/// the test is red; without `/AA` in the expansion — the `/AA` of the page and of links lead
/// through the names of the first input, red.
#[test]
fn merge_named_destinations() {
    let d = dir("pw-named");
    write(&d, "a.pdf", &nav_pdf("a-"));
    // The second input: page 2 has a direct `/AA` (`/O` → `(n3)`) and a link x = 50 with an
    // indirect `/AA` (`/E` → an indirect action `(n1)`).
    let mut b = nav_objs("b-");
    b[3] = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 7 0 R \
            /Resources << >> /Annots [15 0 R 16 0 R 17 0 R 18 0 R 19 0 R 20 0 R] \
            /AA << /O << /S /GoTo /D (n3) >> >> >>"
        .to_owned();
    b.push(
        "<< /Type /Annot /Subtype /Link /Rect [50 0 60 10] /Border [0 0 0] /AA 21 0 R >>"
            .to_owned(),
    );
    b.push("<< /E 22 0 R >>".to_owned());
    b.push("<< /S /GoTo /D (n1) >>".to_owned());
    write(&d, "b.pdf", &raw_pdf(&b));
    let r = pdfwrite(&d, &["-o", "{d}/m.pdf", "{d}/a.pdf", "{d}/b.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err.contains("Warning: pdfwrite.join_names: ")
            && r.err.contains("b.pdf")
            && r.err.contains("without them): 5\n"),
        "{}",
        r.err
    );
    assert!(
        !r.err.contains("transfer.named_dest") && !r.err.contains("pdfwrite.named_dest"),
        "{}",
        r.err
    );
    let m = open(&read(&d, "m.pdf"));
    assert_eq!(m.page_count(), 6);
    let page = |n: usize| m.page(n).expect("page").expect("readable").id();
    // The second input: output page 5 is its page 2; `(n3)` → its page 3 (6 of the output), `/d1` →
    // its page 1 (4 of the output), the explicit ones — as they were.
    let b = links(&m, 5);
    assert_eq!(goes_to(&m, &b[&20]), page(6), "{:?}", b[&20]);
    assert_eq!(goes_to(&m, &b[&30]), page(4), "{:?}", b[&30]);
    assert_eq!(goes_to(&m, &b[&0]), page(4));
    assert_eq!(goes_to(&m, &b[&10]), page(6));
    assert_eq!(goes_to(&m, &b[&40]), page(5));
    let five = m.page(5).expect("page").expect("readable");
    assert_eq!(
        aa_goes_to(&m, five.dict(), b"O"),
        page(6),
        "{:?}",
        five.dict()
    );
    assert_eq!(aa_goes_to(&m, &b[&50], b"E"), page(4), "{:?}", b[&50]);
    // The first input: the names in place, the name tree is its own.
    let a = links(&m, 2);
    assert!(
        matches!(a[&20].get(b"Dest"), Some(ifpdf_model::Object::Str(s)) if s == b"n3"),
        "{:?}",
        a[&20]
    );
    // No such name; a string by the tree; a name by `/Dests` with a dictionary value through an
    // indirect action; a name under a private link key — stays.
    let named = page_pdf(
        "",
        "",
        "/Annots [5 0 R 6 0 R 7 0 R 9 0 R]",
        "/Names << /Dests << /Names [(x) [3 0 R /Fit]] >> >> \
         /Dests << /y << /D [3 0 R /XYZ 0 36 0] >> >>",
        &[
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest (zz) >>".to_owned(),
            "<< /Type /Annot /Subtype /Link /Rect [10 0 20 10] /A << /S /GoTo /D (x) >> >>"
                .to_owned(),
            "<< /Type /Annot /Subtype /Link /Rect [20 0 30 10] /A 8 0 R >>".to_owned(),
            "<< /S /GoTo /D /y >>".to_owned(),
            "<< /Type /Annot /Subtype /Link /Rect [30 0 40 10] /Xa << /S /GoTo /D (x) >> >>"
                .to_owned(),
        ],
    );
    write(&d, "one.pdf", &pdf(&["0 0 0 1 k 0 0 9 9 re f"]));
    write(&d, "named.pdf", &named);
    let r = pdfwrite(&d, &["-o", "{d}/n.pdf", "{d}/one.pdf", "{d}/named.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err.contains("Warning: pdfwrite.named_dest: ")
            && r.err.contains("named.pdf")
            && r.err.contains("removed from links: 1\n")
            && r.err.matches("pdfwrite.named_dest").count() == 1,
        "{}",
        r.err
    );
    let n = open(&read(&d, "n.pdf"));
    let second = n.page(2).expect("page").expect("readable").id();
    let l = links(&n, 2);
    assert!(l[&0].get(b"Dest").is_none(), "{:?}", l[&0]);
    assert_eq!(goes_to(&n, &l[&10]), second, "{:?}", l[&10]);
    assert_eq!(goes_to(&n, &l[&20]), second, "{:?}", l[&20]);
    // Under a private key too.
    let Some(ifpdf_model::Object::Dict(private)) = l[&30].get(b"Xa") else {
        panic!("{:?}", l[&30]);
    };
    let Some(ifpdf_model::Object::Array(dest)) = private.get(b"D") else {
        panic!("{private:?}");
    };
    assert_eq!(dest[0].as_ref_id(), second);
}

/// Page selection, a permutation by repeating an input, `%d`, stdout: the number and order of pages
/// (by size), the render of the output pages equals the render of the same pages of the input. A
/// `-sPageList` past the page count (`s1126_down`): the numbers past it are skipped; an open item
/// walking down repeats or precedes a page, written as a second piece of the input, which brings no
/// `pdfwrite.outline_dropped` of the first input's own outline.
#[test]
fn pages_order_and_render() {
    let d = dir("pw-pages");
    let sizes = [(72, 36), (80, 40), (90, 45)];
    let input = sizes_pdf(&sizes);
    write(&d, "s.pdf", &input);
    let dims = |bytes: &[u8]| -> Vec<(f64, f64)> {
        let doc = open(bytes);
        (1..=doc.page_count())
            .map(|n| {
                let m = doc.page(n).expect("page").expect("readable").media_box();
                (m.right - m.left, m.top - m.bottom)
            })
            .collect()
    };
    let size = |p: usize| (f64::from(sizes[p - 1].0), f64::from(sizes[p - 1].1));
    let options = ifpdf_render::Options::default();
    let cases: [(&[&str], &[usize]); 8] = [
        (&["{d}/s.pdf"], &[1, 2, 3]),
        (&["-dFirstPage=2", "-dLastPage=3", "{d}/s.pdf"], &[2, 3]),
        (&["-sPageList=1,3", "{d}/s.pdf"], &[1, 3]),
        (&["{d}/s.pdf", "{d}/s.pdf"], &[1, 2, 3, 1, 2, 3]),
        (
            &["-sPageList=3", "{d}/s.pdf", "-sPageList=1,2", "{d}/s.pdf"],
            &[3, 1, 2],
        ),
        (&["-sPageList=1,5", "{d}/s.pdf"], &[1]),
        (&["-sPageList=3,5-", "{d}/s.pdf"], &[3, 3]),
        (&["-sPageList=3,even:4-", "{d}/s.pdf"], &[3, 2]),
    ];
    for (args, pages) in cases {
        let mut a = vec!["-o", "{d}/o.pdf"];
        a.extend_from_slice(args);
        let r = pdfwrite(&d, &a);
        assert_eq!(r.code, 0, "{a:?}: {}", r.err);
        let o = read(&d, "o.pdf");
        let want: Vec<_> = pages.iter().map(|&p| size(p)).collect();
        assert_eq!(dims(&o), want, "{a:?}");
        for (k, &p) in pages.iter().enumerate() {
            assert!(
                plates(&o, k + 1, &options) == plates(&input, p, &options),
                "{a:?}: render of output page {} ≠ input page {p}",
                k + 1
            );
        }
    }
    write(&d, "nav.pdf", &nav_pdf(""));
    let r = pdfwrite(&d, &["-o", "{d}/n.pdf", "-sPageList=3,5-", "{d}/nav.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(open(&read(&d, "n.pdf")).page_count(), 2);
    assert!(!r.err.contains("pdfwrite.outline_dropped"), "{}", r.err);
    // `%d`: a file per page, numbers run through the inputs.
    let r = pdfwrite(
        &d,
        &[
            "-o",
            "{d}/p%02d.pdf",
            "{d}/s.pdf",
            "-sPageList=2",
            "{d}/s.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    for (k, p) in [(1, 1), (2, 2), (3, 3), (4, 2)] {
        let one = read(&d, &format!("p{k:02}.pdf"));
        assert_eq!(dims(&one), vec![size(p)], "p{k:02}");
        for q in 1..=3 {
            assert_eq!(
                has(&one, &format!("%size-{q}")),
                q == p,
                "p{k:02}: mark {q}"
            );
        }
    }
    assert!(!d.join("p05.pdf").exists());
    // `-` — stdout: the same bytes as the file.
    let r = pdfwrite(&d, &["-o", "-", "{d}/s.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let r2 = pdfwrite(&d, &["-o", "{d}/f.pdf", "{d}/s.pdf"]);
    assert_eq!(r2.code, 0, "{}", r2.err);
    assert_eq!(r.out, read(&d, "f.pdf"));
}

/// `-dUse<Box>Box` (R8): MediaBox is the box clamped to MediaBox, other boxes are removed;
/// without a box — MediaBox and CropBox in place, Bleed, Trim, Art removed. The render of the
/// output equals the render of the input with the same box.
#[test]
fn use_box() {
    let d = dir("pw-box");
    let all = "/CropBox [5 5 195 195] /BleedBox [10 10 190 190] /TrimBox [20 20 180 180] \
               /ArtBox [30 30 170 170]";
    let files = [
        ("boxes.pdf", boxes_pdf("0 0 200 200", all)),
        (
            "off.pdf",
            boxes_pdf("100 50 300 250", "/TrimBox [120 70 280 230]"),
        ),
        (
            "trimout.pdf",
            boxes_pdf("0 0 200 200", "/TrimBox [-10 20 150 250]"),
        ),
        (
            "croponly.pdf",
            boxes_pdf(
                "0 0 200 200",
                "/CropBox [5 5 195 195] /BleedBox [10 10 190 190]",
            ),
        ),
        (
            "rot.pdf",
            boxes_pdf("0 0 200 200", "/TrimBox [20 20 180 100] /Rotate 90"),
        ),
        // A TrimBox of zero area — as if there were no box.
        (
            "zerotrim.pdf",
            boxes_pdf(
                "0 0 200 200",
                "/CropBox [5 5 195 195] /TrimBox [20 20 20 180]",
            ),
        ),
        // The corners the other way round (ISO 32000-2 7.9.5): as `-50 10 90 90`.
        (
            "inverted.pdf",
            boxes_pdf("0 0 100 100", "/CropBox [90 10 -50 90]"),
        ),
    ];
    for (name, bytes) in &files {
        write(&d, name, bytes);
    }
    // Input, key, render box, MediaBox of the output, boxes left in the output.
    type Case<'a> = (&'a str, &'a str, BoxKind, [f64; 4], &'a [BoxKind]);
    let cases: [Case; 8] = [
        (
            "boxes.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [20.0, 20.0, 180.0, 180.0],
            &[],
        ),
        (
            "boxes.pdf",
            "-dUseArtBox",
            BoxKind::Art,
            [30.0, 30.0, 170.0, 170.0],
            &[],
        ),
        (
            "off.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [120.0, 70.0, 280.0, 230.0],
            &[],
        ),
        (
            "trimout.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [0.0, 20.0, 150.0, 200.0],
            &[],
        ),
        (
            "croponly.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [0.0, 0.0, 200.0, 200.0],
            &[BoxKind::Crop],
        ),
        (
            "rot.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [20.0, 20.0, 180.0, 100.0],
            &[],
        ),
        (
            "zerotrim.pdf",
            "-dUseTrimBox",
            BoxKind::Trim,
            [0.0, 0.0, 200.0, 200.0],
            &[BoxKind::Crop],
        ),
        (
            "inverted.pdf",
            "-dUseCropBox",
            BoxKind::Crop,
            [0.0, 10.0, 90.0, 90.0],
            &[],
        ),
    ];
    for (name, switch, kind, media, kept) in cases {
        let r = pdfwrite(&d, &[switch, "-o", "{d}/o.pdf", &format!("{{d}}/{name}")]);
        assert_eq!(r.code, 0, "{name} {switch}: {}", r.err);
        // gs takes only the inverted box otherwise: one note.
        let notes = usize::from(name == "inverted.pdf");
        let told = r.err.matches("pdf.by_standard").count();
        assert_eq!(told, notes, "{name} {switch}: {}", r.err);
        let o = read(&d, "o.pdf");
        let doc = open(&o);
        let page = doc.page(1).expect("page").expect("readable");
        let m = page.media_box();
        assert_eq!([m.left, m.bottom, m.right, m.top], media, "{name} {switch}");
        for k in [BoxKind::Crop, BoxKind::Bleed, BoxKind::Trim, BoxKind::Art] {
            let declared = page.declared(k).expect("box").value;
            // A CropBox equal to MediaBox is the same as none (§14.11.2).
            let present = declared.is_some_and(|c| c.normalized() != m);
            assert_eq!(present, kept.contains(&k), "{name} {switch}: {k:?}");
        }
        let mut options = ifpdf_render::Options::default();
        options.page_box = kind;
        let input = files
            .iter()
            .find(|(n, _)| *n == name)
            .expect("input")
            .1
            .clone();
        assert!(
            plates(&o, 1, &options) == plates(&input, 1, &options),
            "{name} {switch}: render"
        );
        // Other objects — as before.
        untouched(&input, &o, &[]);
    }
}

/// `-dNoUserUnit` (R8): `/UserUnit` is removed, the boxes as before; the render of the output at
/// 144 ppi equals the render of the input with `/UserUnit 2` at 72 ppi.
#[test]
fn no_user_unit() {
    let d = dir("pw-uu");
    let input = boxes_pdf("0 0 200 200", "/UserUnit 2");
    write(&d, "uu.pdf", &input);
    let r = pdfwrite(&d, &["-dNoUserUnit", "-o", "{d}/o.pdf", "{d}/uu.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let o = read(&d, "o.pdf");
    let doc = open(&o);
    let page = doc.page(1).expect("page").expect("readable");
    assert_eq!(page.user_unit(), 1.0);
    assert!(!has(&o, "/UserUnit"));
    let at = |ppi| {
        let mut options = ifpdf_render::Options::default();
        options.ppi = ppi;
        options
    };
    assert!(plates(&o, 1, &at(144)) == plates(&input, 1, &at(72)));
    // Without the key `/UserUnit` is in place.
    let r = pdfwrite(&d, &["-o", "{d}/k.pdf", "{d}/uu.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        open(&read(&d, "k.pdf"))
            .page(1)
            .expect("page")
            .expect("read")
            .user_unit(),
        2.0
    );
}

/// A key argument with the value `v` by the table row.
fn arg(name: &str, v: &str) -> Option<String> {
    let numeric = v.parse::<f64>().is_ok();
    if matches!(v, "true" | "false") || numeric || v.starts_with('/') {
        Some(format!("-d{name}={v}"))
    } else if v.chars().all(|c| c.is_ascii_alphanumeric()) {
        Some(format!("-s{name}={v}"))
    } else {
        None
    }
}

/// The gs default value by the table row (S-4) — code 0, the output as without the key.
#[test]
fn defaults_are_no_switch() {
    let d = dir("pw-defaults");
    write(
        &d,
        "two.pdf",
        &pdf(&["0 0 0 1 k 0 0 9 9 re f", "1 0 0 0 k 0 0 9 9 re f"]),
    );
    let r = pdfwrite(&d, &["-o", "{d}/base.pdf", "{d}/two.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let base = read(&d, "base.pdf");
    let mut tried = 0;
    for key in KEYS {
        let Some((value, _)) = key.default else {
            continue;
        };
        for name in key.names {
            let Some(switch) = arg(name, value) else {
                continue;
            };
            let r = pdfwrite(&d, &[&switch, "-o", "{d}/k.pdf", "{d}/two.pdf"]);
            assert_eq!(r.code, 0, "{switch}: {}", r.err);
            assert!(r.err.is_empty(), "{switch}: {}", r.err);
            assert!(
                read(&d, "k.pdf") == base,
                "{switch}: the output ≠ the output without the key"
            );
            tried += 1;
        }
    }
    assert!(tried >= 25, "{tried}");
    // No action by the measurement of edits P2 (P2-E): the gs output with the key and without it is
    // one.
    for switches in [
        &["-dDOPDFMARKS"][..],
        &["-dDOPDFMARKS=false"],
        &["-dDownScaleFactor=2"],
        &["-dDEVICEWIDTH=3000", "-dDEVICEHEIGHT=3000"],
    ] {
        let mut args = switches.to_vec();
        args.extend(["-o", "{d}/k.pdf", "{d}/two.pdf"]);
        let r = pdfwrite(&d, &args);
        assert_eq!(r.code, 0, "{switches:?}: {}", r.err);
        assert!(r.err.is_empty(), "{switches:?}: {}", r.err);
        assert!(
            read(&d, "k.pdf") == base,
            "{switches:?}: the output ≠ the output without the key"
        );
    }
}

/// Every 'not ready' key — code 1, no file, the text by owner. Rollback: `plan::check`
/// that skips the key silently — code 0, the test is red.
#[test]
fn not_ready() {
    let d = dir("pw-not-ready");
    write(&d, "one.pdf", &pdf(&["0 0 0 1 k 0 0 9 9 re f"]));
    let mut tried = 0;
    for key in KEYS.iter().filter(|k| k.state == State::NotReady) {
        for name in key.names {
            let switch = match key.when {
                ifpdf::gs::switches::When::Name(v) => format!("-s{name}={v}"),
                ifpdf::gs::switches::When::Bool(b) => format!("-d{name}={b}"),
                other => panic!("{name}: {other:?}"),
            };
            let r = pdfwrite(&d, &[&switch, "-o", "{d}/o.pdf", "{d}/one.pdf"]);
            assert_eq!(r.code, 1, "{switch}");
            assert_eq!(
                r.err,
                format!("Error: switch.not_ready: {switch}: {}\n", key.hint),
                "{switch}"
            );
            if key.owner == "cmyk" {
                assert_eq!(key.hint, TRANSFORM_NOT_READY, "{switch}");
            }
            assert!(!d.join("o.pdf").exists(), "{switch}: the file is written");
            tried += 1;
        }
    }
    // The set is empty.
    //
    assert_eq!(tried, 0);
}

/// Refusals by the table and by the step 0 measurement — code 1, no file.
#[test]
fn refused() {
    let d = dir("pw-refused");
    write(&d, "one.pdf", &pdf(&["0 0 0 1 k 0 0 9 9 re f"]));
    //
    //
    //
    let cases: [(&str, &str); 17] = [
        ("-dFIXEDMEDIA", "clipping the content"),
        ("-dFIXEDMEDIA=false", "clipping the content"),
        ("-g300x300", "clipping the content"),
        ("-dNOINTERPOLATE", "/Interpolate"),
        ("-dDOINTERPOLATE", "setting /Interpolate"),
        ("-dTextAlphaBits=4", "rangecheck"),
        ("-dCompatibilityLevel=1.2", "the lowest level is 1.3"),
        ("-dCompatibilityLevel=1.8", "PDF 2.0"),
        ("-dPDFX=5", "-dPDFX takes 0 to 4"),
        ("-dPDFXTrimBoxToMediaBoxOffset=1", "setdistillerparams"),
        ("-dPDFXBleedBoxToTrimBoxOffset=1", "setdistillerparams"),
        ("-dCompatibilityLevel=1.45", "this value is not supported"),
        ("-dPDFA=4", "-dPDFA takes 1, 2, 3, true, false or no value"),
        (
            "-dTransferFunctionInfo=/Apply",
            "not supported yet: applying transfer functions",
        ),
        (
            "-sColorConversionStrategy=/CMYK",
            "this value is not supported",
        ),
        (
            "-sColorConversionStrategy=sRGB",
            "device-independent colour",
        ),
        ("-dDOPDFMARKS=1", "this value is not supported"),
    ];
    for (switch, text) in cases {
        let r = pdfwrite(&d, &[switch, "-o", "{d}/o.pdf", "{d}/one.pdf"]);
        assert_eq!(r.code, 1, "{switch}");
        assert!(
            r.err
                .starts_with(&format!("Error: switch.unsupported: {switch}: "))
                && r.err.contains(text),
            "{switch}: {}",
            r.err
        );
        assert!(!d.join("o.pdf").exists(), "{switch}");
    }
    // Together with `/FlateEncode` — no action.
    let r = pdfwrite(
        &d,
        &[
            "-dAutoFilterColorImages=false",
            "-dColorImageFilter=/FlateEncode",
            "-o",
            "{d}/o.pdf",
            "{d}/one.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    //
    //
    std::fs::remove_file(d.join("o.pdf")).expect("remove");
    // A level below the document lowers it: PDF 1.4 written.
    let r = pdfwrite(
        &d,
        &["-dCompatibilityLevel=1.4", "-o", "{d}/o.pdf", "{d}/one.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let out = std::fs::read(d.join("o.pdf")).expect("output");
    assert!(out.starts_with(b"%PDF-1.4"));
    std::fs::remove_file(d.join("o.pdf")).expect("remove");
    // The same under -dPDFA: PDF 1.5 written.
    let r = pdfwrite(
        &d,
        &[
            "-dPDFA=2",
            "-dCompatibilityLevel=1.5",
            "-o",
            "{d}/o.pdf",
            "{d}/one.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let out = std::fs::read(d.join("o.pdf")).expect("output");
    assert!(out.starts_with(b"%PDF-1.5"), "{:?}", &out[..8]);
    std::fs::remove_file(d.join("o.pdf")).expect("remove");
    // -dPDFA with -dPDFX: refused before output (T312).
    let r = pdfwrite(
        &d,
        &["-dPDFA=2", "-dPDFX=4", "-o", "{d}/o.pdf", "{d}/one.pdf"],
    );
    assert_eq!(r.code, 1);
    assert!(r.err.contains("one of -dPDFA, -dPDFX"), "{}", r.err);
    assert!(!d.join("o.pdf").exists());
}

/// Keys that depend on the file: `/HT` leaves the graphics states. Annotation keys — code 0: a
/// printable widget with an appearance is stamped (`/Widget` is not in the output), `/AcroForm` is
/// removed (§3 item 6). A non-embedded font with embedding keys — code 0: the font is embedded
/// (checks — `pdfwrite_embed.rs`).
///
#[test]
fn file_conditions() {
    let d = dir("pw-cond");
    let plain = pdf(&["0 0 0 1 k 0 0 9 9 re f"]);
    let ht = page_pdf(
        "/G1 gs 0 0 0 1 k 0 0 9 9 re f",
        "/ExtGState << /G1 << /HT /Default >> >>",
        "",
        "",
        &[],
    );
    let font = |base: &str| {
        page_pdf(
            "BT /F1 12 Tf (A) Tj ET",
            "/Font << /F1 5 0 R >>",
            "",
            "",
            &[format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{base} >>"
            )],
        )
    };
    let square = common::annot_pdf(Some(4), "Square", true);
    // A printable widget — with `/FT` and `/T` (a field), otherwise the input is broken for reading
    // annotations; with an appearance `/AP /N` — it is stamped.
    let widget = page_pdf(
        "",
        "",
        "/Annots [5 0 R]",
        "",
        &[
            "<< /Type /Annot /Subtype /Widget /FT /Btn /T (a) /Rect [10 10 30 30] /F 4 \
             /AP << /N 6 0 R >> >>"
                .to_owned(),
            common::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
                "0 0 1 rg 0 0 20 20 re f",
            ),
        ],
    );
    let form = page_pdf("", "", "", "/AcroForm << /Fields [] >>", &[]);
    for (name, bytes) in [
        ("plain.pdf", plain),
        ("ht.pdf", ht),
        ("arial.pdf", font("Arial")),
        ("helv.pdf", font("Helvetica")),
        ("square.pdf", square),
        ("widget.pdf", widget),
        ("form.pdf", form),
    ] {
        write(&d, name, &bytes);
    }
    let cases: [(&str, &str); 9] = [
        ("-dPreserveHalftoneInfo=false", "plain.pdf"),
        ("-dPreserveHalftoneInfo=false", "ht.pdf"),
        ("-dEmbedAllFonts=true", "helv.pdf"),
        ("-dEmbedAllFonts=false", "arial.pdf"),
        ("-dEmbedSubstituteFonts=true", "arial.pdf"),
        ("-dShowAnnots=true", "square.pdf"),
        ("-dShowAnnots=true", "widget.pdf"),
        ("-dPreserveAnnots=true", "form.pdf"),
        ("-dShowAcroForm=false", "widget.pdf"),
    ];
    for (switch, file) in cases {
        let _ = std::fs::remove_file(d.join("o.pdf"));
        let input = format!("{{d}}/{file}");
        let r = pdfwrite(&d, &[switch, "-o", "{d}/o.pdf", &input]);
        assert_eq!(r.code, 0, "{switch} {file}: {}", r.err);
        let out = read(&d, "o.pdf");
        match file {
            "ht.pdf" => assert!(!has(&out, "/HT"), "{switch}: the halftone stays"),
            "widget.pdf" => {
                assert!(!has(&out, "/Widget"), "{switch}: the widget is not stamped");
                assert!(
                    has(&out, "0 0 1 rg"),
                    "{switch}: the appearance is not in the output"
                );
            }
            "form.pdf" => assert!(
                !has(&out, "/AcroForm"),
                "{switch}: /AcroForm is not removed"
            ),
            _ => {}
        }
    }
    // Without a key — a copy (S-3): the condition is not checked.
    let r = pdfwrite(&d, &["-o", "{d}/o.pdf", "{d}/widget.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
}

/// Without pages (`FirstPage > LastPage`, `FirstPage` past the end, without inputs, every
/// `PageList` number past the end; with `%d` and without) — code 1 `pages.none`, no file; the
/// skipped `PageList` numbers print their `pages.not_found` warning before the error; a
/// broken or missing input among several — code 1, no file.
#[test]
fn nothing_written() {
    let d = dir("pw-none");
    write(
        &d,
        "two.pdf",
        &pdf(&["0 0 0 1 k 0 0 9 9 re f", "1 0 0 0 k 0 0 9 9 re f"]),
    );
    write(&d, "bad.pdf", b"%PDF-1.4\nmusor\n");
    let cases: [(&[&str], &str); 10] = [
        (
            &[
                "-dFirstPage=2",
                "-dLastPage=1",
                "-o",
                "{d}/o.pdf",
                "{d}/two.pdf",
            ],
            "pages.none",
        ),
        (
            &[
                "-dFirstPage=2",
                "-dLastPage=1",
                "-o",
                "{d}/o%d.pdf",
                "{d}/two.pdf",
            ],
            "pages.none",
        ),
        (
            &["-dFirstPage=5", "-o", "{d}/o.pdf", "{d}/two.pdf"],
            "pages.none",
        ),
        (
            &["-dFirstPage=5", "-o", "{d}/o%d.pdf", "{d}/two.pdf"],
            "pages.none",
        ),
        (&["-o", "{d}/o.pdf"], "pages.none"),
        (&["-o", "{d}/o%d.pdf"], "pages.none"),
        (
            &["-sPageList=3", "-o", "{d}/o.pdf", "{d}/two.pdf"],
            "pages.none",
        ),
        (
            &["-o", "{d}/o.pdf", "{d}/two.pdf", "{d}/bad.pdf"],
            "pdf.malformed",
        ),
        (
            &["-o", "{d}/o.pdf", "{d}/two.pdf", "{d}/nosuch.pdf"],
            "input.not_found",
        ),
        (
            &["-o", "{d}/o%d.pdf", "{d}/nosuch.pdf", "{d}/two.pdf"],
            "input.not_found",
        ),
    ];
    let mut past = Vec::new();
    for (args, code) in cases {
        let r = pdfwrite(&d, args);
        assert_eq!(r.code, 1, "{args:?}");
        let error = match r.err.split_once('\n') {
            Some((line, rest)) if line.starts_with("Warning: pages.not_found:") => {
                past.push(line.to_owned());
                rest
            }
            _ => r.err.as_str(),
        };
        assert!(
            error.starts_with(&format!("Error: {code}: ")),
            "{args:?}: {}",
            r.err
        );
        let left: Vec<_> = std::fs::read_dir(&d)
            .expect("folder")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('o'))
            .collect();
        assert!(left.is_empty(), "{args:?}: {left:?}");
    }
    // The one `-sPageList=3` row: one warning, naming page 3 of the two.
    assert_eq!(past.len(), 1, "{past:?}");
    assert!(
        past[0].contains("two.pdf: -sPageList=3: 1 listed page number is not in the document: 3;"),
        "{past:?}"
    );
    // One of the inputs without pages — a warning, the others are written.
    let r = pdfwrite(
        &d,
        &[
            "-o",
            "{d}/w.pdf",
            "{d}/two.pdf",
            "-dFirstPage=9",
            "{d}/two.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err.contains("Warning: pages.none: no pages selected"),
        "{}",
        r.err
    );
    assert_eq!(open(&read(&d, "w.pdf")).page_count(), 2);
}

/// `-dCompatibilityLevel` raises the version (`require_version`); `-dWriteObjStms=false`,
/// `-dWriteXRefStm=false` — an xref table without object streams; without them — as in the input.
#[test]
fn version_and_layout() {
    let d = dir("pw-write");
    let mut v14 = pdf(&["0 0 0 1 k 0 0 9 9 re f"]);
    v14[5..8].copy_from_slice(b"1.4");
    write(&d, "v14.pdf", &v14);
    let r = pdfwrite(
        &d,
        &["-dCompatibilityLevel=1.7", "-o", "{d}/o.pdf", "{d}/v14.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        open(&read(&d, "o.pdf")).version(),
        ifpdf_model::Version { major: 1, minor: 7 }
    );
    let r = pdfwrite(
        &d,
        &["-dCompatibilityLevel=1.4", "-o", "{d}/o.pdf", "{d}/v14.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(read(&d, "o.pdf")[..8], *b"%PDF-1.4");
    // An input with an xref stream and object streams: the engine write `Layout::Compact`.
    let compact = {
        let doc = open(&raw_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Resources << /ExtGState << /G 5 0 R >> >> >>".to_owned(),
            stream("", "/G gs 0 0 9 9 re f"),
            "<< /CA 1 >>".to_owned(),
        ]));
        let options = SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        };
        doc.save(&options).expect("record").bytes.to_vec()
    };
    assert!(has(&compact, "/ObjStm"));
    write(&d, "c.pdf", &compact);
    let r = pdfwrite(&d, &["-o", "{d}/auto.pdf", "{d}/c.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(has(&read(&d, "auto.pdf"), "/ObjStm"));
    for switch in ["-dWriteObjStms=false", "-dWriteXRefStm=false"] {
        let r = pdfwrite(&d, &[switch, "-o", "{d}/cl.pdf", "{d}/c.pdf"]);
        assert_eq!(r.code, 0, "{switch}: {}", r.err);
        let cl = read(&d, "cl.pdf");
        assert!(!has(&cl, "/ObjStm") && has(&cl, "\nxref\n"), "{switch}");
    }
    // The last value of the key applies.
    let r = pdfwrite(
        &d,
        &[
            "-dWriteObjStms=false",
            "-dWriteObjStms=true",
            "-o",
            "{d}/l.pdf",
            "{d}/c.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(has(&read(&d, "l.pdf"), "/ObjStm"));
}

/// `-dFastWebView`: the key alone linearizes, through each of the writes of the pipeline (the
/// guard, PDF/A, PDF/X) and in each file of `%d`; `=false` does not.
#[test]
fn fast_web_view() {
    let d = dir("pw-linear");
    write(
        &d,
        "two.pdf",
        &pdf(&["0 0 0 1 k 0 0 9 9 re f", "1 0 0 0 k 0 0 9 9 re f"]),
    );
    let linearized = |name: &str| {
        let bytes = read(&d, name);
        has(&bytes[..bytes.len().min(1024)], "/Linearized")
    };
    let cases: [(&[&str], bool); 5] = [
        (&["-dFastWebView"], true),
        (&["-dFastWebView=false"], false),
        (&["-dFastWebView=true", "-dFastWebView=false"], false),
        (&["-dFastWebView", "-dPDFA=2"], true),
        (&["-dFastWebView", "-dPDFX=4"], true),
    ];
    for (switches, expected) in cases {
        let args = [switches, &["-o", "{d}/o.pdf", "{d}/two.pdf"]].concat();
        let r = pdfwrite(&d, &args);
        assert_eq!(r.code, 0, "{switches:?}: {}", r.err);
        assert_eq!(linearized("o.pdf"), expected, "{switches:?}: {}", r.err);
        assert_eq!(open(&read(&d, "o.pdf")).page_count(), 2, "{switches:?}");
    }
    // No colour and no font: nothing keeps PDF/A-2b from being claimed.
    write(&d, "plain.pdf", &pdf(&["0 0 9 9 re n"]));
    let args = [
        "-dFastWebView",
        "-dPDFA=2",
        "-o",
        "{d}/o.pdf",
        "{d}/plain.pdf",
    ];
    let r = pdfwrite(&d, &args);
    assert_eq!(r.code, 0, "{}", r.err);
    let bytes = read(&d, "o.pdf");
    assert!(
        linearized("o.pdf") && has(&bytes, "pdfaid:part>2<"),
        "{}",
        r.err
    );
    let report = ifpdf_pdfa::check(&open(&bytes), &ifpdf_conform::Options::default());
    let verdict = report.expect("check").verdict;
    assert_eq!(verdict, ifpdf_conform::Verdict::Conforms);
    let r = pdfwrite(&d, &["-dFastWebView", "-o", "{d}/p%d.pdf", "{d}/two.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(linearized("p1.pdf") && linearized("p2.pdf"));
    // Object streams are asked for and not written: a warning, not silence (D12).
    let r = pdfwrite(
        &d,
        &[
            "-dFastWebView",
            "-dWriteObjStms=true",
            "-o",
            "{d}/o.pdf",
            "{d}/two.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err
            .contains("Warning: switch.ignored: -dWriteObjStms=true: "),
        "{}",
        r.err
    );
}

/// The linearized save after the steps of `pdfwrite` before it: the mend of the page tree, the turn
/// and the flattening, the marks of `-c`, the lowering, PDF/A, PDF/X. The file keeps the rules of
/// Annex F and is the document of the same run without the key.
#[test]
fn linearized_after_the_steps() {
    let d = dir("pw-linear-steps");
    // A wrong `/Count`, an item of `/Kids` that is no page, a page that is a stream object.
    let page = "/Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /ExtGState << /A 6 0 R >> \
                /Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>";
    let content = "BT /H 4 Tf 0 1 -1 0 10 2 Tm (abc) Tj ET /A gs 0 g 10 0 5 5 re f";
    let input = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /OpenAction [4 0 R /Fit] >>".into(),
        "<< /Type /Pages /Count 7 /Kids [3 0 R 12 4 0 R] /MediaBox [0 0 20 20] >>".into(),
        format!("<< {page} >>"),
        stream(page, "x"),
        stream("", content),
        "<< /ca 0.5 >>".into(),
    ]);
    write(&d, "in.pdf", &input);
    let marks = "[/Title (one) /Page 2 /View [/Fit] /OUT pdfmark [/Title (two) /DOCINFO pdfmark \
                 [/CropBox [0 0 18 18] /PAGE pdfmark";
    let cases: [&[&str]; 6] = [
        &["-dAutoRotatePages=/PageByPage"],
        &["-dHaveTransparency=false", "-r72"],
        &["-dCompatibilityLevel=1.3", "-r72"],
        &["-dPDFA=2"],
        &["-dPDFA=1", "-r72"],
        &["-dPDFX=4"],
    ];
    for switches in cases {
        let ran = |key: &str, name: &str| {
            let target = format!("{{d}}/{name}");
            let files = [key, "-o", &target, "-c", marks, "-f", "{d}/in.pdf"];
            let r = pdfwrite(&d, &[switches, &files].concat());
            assert_eq!(r.code, 0, "{switches:?} {key}: {}", r.err);
            (read(&d, name), r.err)
        };
        let (ordinary, said) = ran("-dFastWebView=false", "o.pdf");
        let (linear, also) = ran("-dFastWebView", "l.pdf");
        assert_eq!(said, also, "{switches:?}");
        assert!(has(&ordinary, "/Outlines"), "{switches:?}: no mark");
        let checked = ifpdf_cos::testing::linear::check(&linear);
        let checked = checked.unwrap_or_else(|e| panic!("{switches:?}: {e}"));
        assert_eq!(checked.pages.len(), 2, "{switches:?}");
        ifpdf_cos::testing::compare::renumbered(
            open(&ordinary).store(),
            open(&linear).store().file().expect("file"),
        )
        .unwrap_or_else(|e| panic!("{switches:?}: {e}"));
    }
}

/// A write failure after the output started: no file of this run appears (R10), and an old file at
/// the target of the first page keeps its bytes. The second file `%d` — into a folder that does
/// not exist.
#[test]
fn written_files_removed_on_failure() {
    let d = dir("pw-fail");
    write(
        &d,
        "two.pdf",
        &pdf(&["0 0 0 1 k 0 0 9 9 re f", "1 0 0 0 k 0 0 9 9 re f"]),
    );
    // A template with the number in the folder name: `o1/x.pdf` can be created if the folder
    // exists.
    std::fs::create_dir_all(d.join("o1")).expect("folder");
    for old in [None, Some(&b"old"[..])] {
        if let Some(old) = old {
            write(&d, "o1/x.pdf", old);
        }
        let r = pdfwrite(&d, &["-o", "{d}/o%d/x.pdf", "{d}/two.pdf"]);
        assert_eq!(r.code, 1);
        assert!(r.err.starts_with("Error: output.write: "), "{}", r.err);
        let left: Vec<_> = std::fs::read_dir(d.join("o1"))
            .expect("the folder")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        match old {
            None => assert!(left.is_empty(), "files remained: {left:?}"),
            Some(old) => {
                assert_eq!(left, ["x.pdf"]);
                assert_eq!(read(&d, "o1/x.pdf"), old);
            }
        }
    }
}

/// A target that is no file of a folder is written directly: by its kind, a FIFO that stays one
/// and gives its reader the bytes of an ordinary output, and by its path, a descriptor that leads
/// to a regular file.
#[cfg(unix)]
#[test]
fn pipes_and_descriptors_are_written_directly() {
    use std::os::unix::fs::FileTypeExt as _;

    let d = dir("pw-direct");
    write(&d, "one.pdf", &pdf(&["0 0 0 1 k 0 0 9 9 re f"]));
    let r = pdfwrite(&d, &["-o", "{d}/plain.pdf", "{d}/one.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let plain = read(&d, "plain.pdf");

    let fifo = d.join("fifo");
    let _ = std::fs::remove_file(&fifo);
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    assert!(made.expect("mkfifo").success());
    let reader = std::thread::spawn({
        let fifo = fifo.clone();
        move || std::fs::read(fifo)
    });
    let r = pdfwrite(&d, &["-o", "{d}/fifo", "{d}/one.pdf"]);
    let kind = std::fs::symlink_metadata(&fifo)
        .expect("the FIFO")
        .file_type();
    // A run that never opened the FIFO leaves its reader waiting: only then is it not joined.
    assert!(kind.is_fifo(), "the FIFO was replaced");
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(reader.join().expect("the reader").expect("a read"), plain);

    let target = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(d.join("stdin.pdf"))
        .expect("the file behind the descriptor");
    let status = std::process::Command::new(bin())
        .args(["-q", "-sDEVICE=pdfwrite", "-o", "/dev/fd/0"])
        .arg(d.join("one.pdf"))
        .stdin(target)
        .status()
        .expect("the run");
    assert!(status.success(), "{status}");
    assert_eq!(read(&d, "stdin.pdf"), plain);
}

/// Every key of the `pdfwrite` table is in the `-h` help (R12); every name of the common table
/// and of the `pdfwrite` keys of the raster is in the `pdfwrite` table.
#[test]
fn table_complete() {
    use ifpdf::gs::switches::{PDFWRITE_KEYS, ROWS};
    let help = ifpdf::gs::help();
    for key in KEYS {
        for name in key.names {
            assert!(
                help.contains(&format!("d{name}"))
                    || help.contains(&format!("s{name}"))
                    || help.contains(&format!("-{name}")),
                "{name} is not in the help"
            );
        }
    }
    let named: BTreeSet<&str> = KEYS.iter().flat_map(|k| k.names.iter().copied()).collect();
    for row in ROWS {
        for name in row.names {
            assert!(named.contains(name), "{name}: no pdfwrite line");
        }
    }
    for name in PDFWRITE_KEYS {
        assert!(named.contains(name), "{name}: no pdfwrite line");
    }
    // Row values in words, without Rust debug printing; `-sstdout`.
    //
    for debug in [
        "Bool(", "Name(", "Names(", "Int(", "Ints(", "Levels(", "Range(", "Whole]",
    ] {
        assert!(!help.contains(debug), "{debug} in the help");
    }
    assert!(
        help.contains("-sstdout (value: %stderr): base;") && !help.contains("-dstdout"),
        "{help}"
    );
    assert!(
        help.contains("-dAutoRotatePages (value: /None): no action;"),
        "{help}"
    );
}

/// A classic file of the bodies `objects` (numbers from 1, a gap free) with the trailer keys
/// `trailer`.
fn classic(objects: &[(u32, String)], trailer: &str) -> Vec<u8> {
    let size = objects.iter().map(|(number, _)| *number).max().unwrap_or(0) + 1;
    let mut offsets = vec![None; size as usize];
    let mut out = b"%PDF-1.7\n".to_vec();
    for (number, body) in objects {
        offsets[*number as usize] = Some(out.len());
        out.extend(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let at = out.len();
    out.extend(format!("xref\n0 {size}\n").as_bytes());
    for (number, offset) in offsets.iter().enumerate() {
        out.extend(
            match offset {
                Some(offset) => format!("{offset:010} 00000 n \n"),
                None if number == 0 => "0000000000 65535 f \n".to_owned(),
                None => "0000000000 00000 f \n".to_owned(),
            }
            .as_bytes(),
        );
    }
    out.extend(
        format!("trailer\n<< /Size {size} /Root 1 0 R {trailer} >>\nstartxref\n{at}\n%%EOF\n")
            .as_bytes(),
    );
    out
}

/// Page 3 stands in the `/Kids` of the nodes 11 and 12 under the root 2: the root keys `root`, the
/// node keys `n11` and `n12`, the page keys `page`, the content `content`; 5 and 6 are forms named
/// `/LL` and `/UR`; the catalog keys `catalog`, the document information 7 with the keys `info`,
/// the output intent 8.
fn repeated(root: &str, n11: &str, n12: &str, page: &str, content: &str, claim: bool) -> Vec<u8> {
    let node =
        |keys: &str| format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {keys} >>");
    let form = |name: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Name /{name}"),
            MARK,
        )
    };
    let catalog = if claim { "/OutputIntents [8 0 R]" } else { "" };
    let mut objects = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (
            2,
            format!("<< /Type /Pages /Kids [11 0 R 12 0 R] /Count 2 {root} >>"),
        ),
        (3, format!("<< /Type /Page {page} /Contents 4 0 R >>")),
        (4, stream("", content)),
        (5, form("LL")),
        (6, form("UR")),
        (11, node(n11)),
        (12, node(n12)),
    ];
    if !claim {
        return classic(&objects, "");
    }
    objects.push((
        7,
        "<< /GTS_PDFXVersion (PDF/X-4) /CreationDate (D:20200101100000Z) >>".to_owned(),
    ));
    objects.push((
        8,
        "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) >>".to_owned(),
    ));
    classic(&objects, "/Info 7 0 R")
}

const MARK: &str = "0 g 0 0 10 10 re f";
const MEDIA_P12: [&str; 4] = [
    "",
    "/MediaBox [0 0 100 60]",
    "/MediaBox [0 0 60 100]",
    "/Parent 12 0 R /Resources << >>",
];
const NOTE: &str = "stands more than once and /";

/// Per page of `bytes`: the width and height and the `/Name` of the form `/X0` names.
fn written(bytes: &[u8]) -> Vec<((f64, f64), Option<String>)> {
    let doc = open(bytes);
    (1..=doc.page_count())
        .map(|number| {
            let page = doc.page(number).expect("a page").expect("reads");
            let media = page.media_box();
            let form = match page.resources().dict().get(b"XObject") {
                Some(ifpdf_model::Object::Dict(xobjects)) => xobjects
                    .get(b"X0")
                    .and_then(ifpdf_model::Object::as_ref_id)
                    .and_then(|id| doc.get(id).ok().flatten())
                    .and_then(|parsed| match &parsed.body {
                        ifpdf_model::Body::Stream(form) => form
                            .dict
                            .get(b"Name")
                            .and_then(ifpdf_model::Object::as_name)
                            .map(|name| String::from_utf8_lossy(name).into_owned()),
                        _ => None,
                    }),
                _ => None,
            };
            ((media.right - media.left, media.top - media.bottom), form)
        })
        .collect()
}

/// A page object standing more than once with differing values is written as one page per
/// occurrence with the values of the run of the input's selection: all pages, a page range, `%d`;
/// the edits come after the claims guard starts.
#[test]
fn repeated_pages_written_by_the_run() {
    const WIDE: (f64, f64) = (100.0, 60.0);
    const TALL: (f64, f64) = (60.0, 100.0);
    let d = dir("pw-repeated");
    let [root, n11, n12, page] = MEDIA_P12;
    write(
        &d,
        "media.pdf",
        &repeated(root, n11, n12, page, MARK, false),
    );
    let res = |form: u32| format!("/Resources << /XObject << /X0 {form} 0 R >> >>");
    write(
        &d,
        "res.pdf",
        &repeated(
            "/MediaBox [0 0 100 100]",
            &res(5),
            &res(6),
            "/Parent 11 0 R",
            "/X0 Do",
            false,
        ),
    );
    let ll = Some("LL".to_owned());
    let ur = Some("UR".to_owned());
    for (name, all, alone) in [
        ("media", [(WIDE, None), (WIDE, None)], (TALL, None)),
        (
            "res",
            [((100.0, 100.0), ll.clone()), ((100.0, 100.0), ll.clone())],
            ((100.0, 100.0), ur.clone()),
        ),
    ] {
        let r = pdfwrite(&d, &["-o", "{d}/all.pdf", &format!("{{d}}/{name}.pdf")]);
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        assert_eq!(r.err.matches(NOTE).count(), 1, "{name}: {}", r.err);
        assert_eq!(written(&read(&d, "all.pdf")), all, "{name}");
        let r = pdfwrite(
            &d,
            &[
                "-dFirstPage=2",
                "-dLastPage=2",
                "-o",
                "{d}/two.pdf",
                &format!("{{d}}/{name}.pdf"),
            ],
        );
        assert_eq!(r.code, 0, "{name} page 2: {}", r.err);
        assert_eq!(written(&read(&d, "two.pdf")), [alone], "{name} page 2");
    }
    // `%d`: each file takes the run of the input's whole selection.
    let r = pdfwrite(&d, &["-o", "{d}/out%d.pdf", "{d}/media.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(written(&read(&d, "out2.pdf")), [(WIDE, None)]);
    // A claim the guard identifies: the edits of the split come after it starts.
    write(&d, "claim.pdf", &repeated(root, n11, n12, page, MARK, true));
    let r = pdfwrite(&d, &["-o", "{d}/claim_out.pdf", "{d}/claim.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(!r.err.contains("conform.guard"), "{}", r.err);
}

/// An object stream 7 with the member 10 `member` (unfiltered) and a cross-reference stream, with
/// the bodies `objects`.
fn with_member(objects: &[(u32, String)], member: &str) -> Vec<u8> {
    let header = "10 0 ";
    let mut bodies = objects.to_vec();
    bodies.push((
        7,
        format!(
            "<< /Type /ObjStm /N 1 /First {} /Length {} >>\nstream\n{header}{member}\nendstream",
            header.len(),
            header.len() + member.len()
        ),
    ));
    let xref = bodies.iter().map(|(number, _)| *number).max().unwrap_or(12) as usize + 1;
    // Rows of `/W [1 4 2]`: the type, the offset or the object stream, the generation or index.
    let row = |kind: u8, field: usize, last: u16| {
        let mut row = vec![kind];
        row.extend(u32::try_from(field).expect("small").to_be_bytes());
        row.extend(last.to_be_bytes());
        row
    };
    let mut rows = vec![row(0, 0, 0); xref + 1];
    rows[0] = row(0, 0, 65535);
    rows[10] = row(2, 7, 0);
    let mut out = b"%PDF-1.7\n".to_vec();
    for (number, body) in &bodies {
        rows[*number as usize] = row(1, out.len(), 0);
        out.extend(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let at = out.len();
    rows[xref] = row(1, at, 0);
    let data = rows.concat();
    out.extend(
        format!(
            "{xref} 0 obj\n<< /Type /XRef /Size {} /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            xref + 1,
            data.len()
        )
        .as_bytes(),
    );
    out.extend(&data);
    out.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    out
}

/// Two pages under the root 2 (catalog keys `catalog`): page 3 `/MediaBox [0 0 100 60]`, page 12
/// with the keys `own`; the bodies `more`.
fn member_pages(catalog: &str, own: &str, more: &[(u32, &str)]) -> Vec<(u32, String)> {
    let page = |keys: &str| {
        format!("<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 4 0 R {keys} >>")
    };
    let mut objects = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 /MediaBox [0 0 80 80] >>".to_owned(),
        ),
        (3, page("/MediaBox [0 0 100 60]")),
        (4, stream("", MARK)),
        (12, page(own)),
    ];
    objects.extend(
        more.iter()
            .map(|(number, body)| (*number, (*body).to_owned())),
    );
    objects
}

/// A member whose value is a single reference, referred to only from page boxes, `/Rotate`,
/// `/UserUnit` or a box item of a page tree object, is written as the integer it refers to, with
/// one note; a reference from elsewhere keeps the refusal.
#[test]
fn single_reference_members_written_as_integers() {
    let d = dir("pw-members");
    let nr_os = |catalog: &str| {
        with_member(
            &member_pages(catalog, "/MediaBox 10 0 R", &[(11, "[0 0 50 100]")]),
            "11 0 R",
        )
    };
    write(&d, "nr_os.pdf", &nr_os(""));
    write(
        &d,
        "os_item.pdf",
        &with_member(
            &member_pages("", "/MediaBox [0 0 10 0 R 100]", &[(21, "50")]),
            "21 0 R",
        ),
    );
    write(
        &d,
        "os_crop.pdf",
        &with_member(
            &member_pages("", "/CropBox 10 0 R", &[(21, "[0 0 50 50]")]),
            "21 0 R",
        ),
    );
    write(&d, "nr_os_x.pdf", &nr_os("/X 10 0 R"));
    // nr_os_root: the member under the root node's `/MediaBox`, inherited by page 12.
    let mut root = member_pages("", "", &[(11, "[0 0 50 100]")]);
    root[1].1 = "<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 /MediaBox 10 0 R >>".to_owned();
    write(&d, "nr_os_root.pdf", &with_member(&root, "11 0 R"));
    // The member at the end of a chain 20 -> 10 from page 12's `/MediaBox` (`cos_mb`) and from
    // node 11's, which the page 3 under the nodes 11 and 12 takes (`rp_os1`). Catches the chain
    // end refused, or the link 20 counted as a reference from elsewhere.
    let chain = [(20, "10 0 R"), (21, "[0 0 50 100]")];
    let cos_mb = member_pages("", "/MediaBox 20 0 R", &chain);
    write(&d, "cos_mb.pdf", &with_member(&cos_mb, "21 0 R"));
    let node =
        |keys: &str| format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {keys} >>");
    let rp_os1 = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            "<< /Type /Pages /Kids [11 0 R 12 0 R] /Count 2 >>".to_owned(),
        ),
        (
            3,
            "<< /Type /Page /Parent 11 0 R /Resources << >> /Contents 4 0 R >>".to_owned(),
        ),
        (4, stream("", MARK)),
        (11, node("/MediaBox 20 0 R")),
        (12, node("/MediaBox [0 0 60 100]")),
        (20, "10 0 R".to_owned()),
        (21, "[0 0 100 60]".to_owned()),
    ];
    write(&d, "rp_os1.pdf", &with_member(&rp_os1, "21 0 R"));
    let written = [
        ("nr_os", 11),
        ("os_item", 21),
        ("nr_os_root", 11),
        ("cos_mb", 21),
        ("rp_os1", 21),
    ];
    for (name, value) in written {
        let r = pdfwrite(&d, &["-o", "{d}/out.pdf", &format!("{{d}}/{name}.pdf")]);
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        assert_eq!(
            r.err.matches("written as the integer").count(),
            1,
            "{name}: {}",
            r.err
        );
        let doc = open(&read(&d, "out.pdf"));
        let member = doc
            .get(ifpdf_model::ObjId::new(10, 0))
            .expect("reads")
            .map(|parsed| parsed.body.clone());
        assert_eq!(
            member,
            Some(ifpdf_model::Body::Object(ifpdf_model::Object::Int(value))),
            "{name}"
        );
    }
    // The member under a page that is not written is still a candidate.
    let r = pdfwrite(
        &d,
        &[
            "-dFirstPage=1",
            "-dLastPage=1",
            "-o",
            "{d}/one.pdf",
            "{d}/os_crop.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    // A reference from the catalog: the refusal of the read, no file.
    let r = pdfwrite(&d, &["-o", "{d}/x.pdf", "{d}/nr_os_x.pdf"]);
    assert_eq!(r.code, 1);
    assert!(
        r.err
            .contains("compressed object of /ObjStm is a single reference"),
        "{}",
        r.err
    );
    assert!(!d.join("x.pdf").exists());
    // `os_kid`, the root item 10 a single-reference member (to page 12), skipped at open. The
    // item is dropped and the write leaves out the unreachable, so object 10 is not read (copied,
    // it refuses as `nr_os_x` does): one page, no skipped item written.
    let mut os_kid = member_pages("", "", &[]);
    os_kid[1].1 =
        "<< /Type /Pages /Kids [3 0 R 10 0 R] /Count 2 /MediaBox [0 0 80 80] >>".to_owned();
    write(&d, "os_kid.pdf", &with_member(&os_kid, "12 0 R"));
    let r = pdfwrite(&d, &["-o", "{d}/kid.pdf", "{d}/os_kid.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let doc = open(&read(&d, "kid.pdf"));
    assert_eq!(doc.page_count(), 1);
    assert!(doc.null_kids().is_empty());
}

/// A member at the end of a chain from page 12's `/BleedBox`, from the root's `/Rotate` or from an
/// item of the root's `/CropBox` is written as the integer N, the written page read with the
/// rotation and crop the gs reading gives the input; a chain from the page's own `/Rotate` or own
/// `/BleedBox` item keeps the refusal. Catches `CHAINED` not widened, the node chains not walked,
/// and the page's own chains written.
///
#[test]
fn chained_box_and_node_members_written_as_integers() {
    let d = dir("pw-chained-members");
    let case = |own: &str, root: &str, member: &str, end: &str| {
        let mut objects = member_pages("", own, &[(20, "10 0 R"), (21, end)]);
        objects[1].1 = format!(
            "<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 /MediaBox [0 0 80 80] {root} >>"
        );
        with_member(&objects, member)
    };
    let own = "/MediaBox [0 0 100 60]";
    let cases = [
        (
            "cos_bleed",
            case(
                &format!("{own} /BleedBox 20 0 R"),
                "",
                "21 0 R",
                "[10 10 60 50]",
            ),
            Some(21),
        ),
        (
            "cos_anc_rot90",
            case(own, "/Rotate 20 0 R", "90 0 R", "90"),
            Some(90),
        ),
        (
            "box_cos_ci_anc",
            case(own, "/CropBox [0 0 20 0 R 50]", "21 0 R", "40"),
            Some(21),
        ),
        (
            "cos_rot90",
            case(&format!("{own} /Rotate 20 0 R"), "", "90 0 R", "90"),
            None,
        ),
        (
            "box_cos_bi",
            case(
                &format!("{own} /BleedBox [0 0 20 0 R 50]"),
                "",
                "21 0 R",
                "40",
            ),
            None,
        ),
    ];
    let page = |doc: &ifpdf_model::Document| {
        let page = doc.page(2).unwrap().unwrap();
        (page.rotate(), page.crop_box())
    };
    for (name, bytes, written) in cases {
        write(&d, &format!("{name}.pdf"), &bytes);
        let r = pdfwrite(&d, &["-o", "{d}/out.pdf", &format!("{{d}}/{name}.pdf")]);
        let Some(value) = written else {
            assert_eq!(r.code, 1, "{name}: {}", r.err);
            assert!(
                r.err
                    .contains("compressed object of /ObjStm is a single reference"),
                "{name}: {}",
                r.err
            );
            continue;
        };
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        let out = open(&read(&d, "out.pdf"));
        let member = out
            .get(ifpdf_model::ObjId::new(10, 0))
            .expect("reads")
            .map(|parsed| parsed.body.clone());
        assert_eq!(
            member,
            Some(ifpdf_model::Body::Object(ifpdf_model::Object::Int(value))),
            "{name}"
        );
        let input = ifpdf_model::Document::open_gs_reading(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
            ifpdf_model::Repair::off(),
        )
        .unwrap();
        assert_eq!(page(&out), page(&input), "{name}");
    }
}

/// `rp_rot_same`, page object 3 under the nodes 11 and 12 with equal values, page 2 selected:
/// the occurrence under node 11 leaves, object 3 stays and its kept occurrence is written (gs
/// writes the page, `s1143_pw` `pw2`).
#[test]
fn an_equal_repeat_under_a_selection_is_written() {
    let d = dir("pw-equal-repeat");
    let same = repeated(
        "/MediaBox [0 0 100 60]",
        "/Rotate 90",
        "/Rotate 90",
        "/Parent 11 0 R /Resources << >>",
        MARK,
        false,
    );
    write(&d, "same.pdf", &same);
    let r = pdfwrite(&d, &["-dFirstPage=2", "-o", "{d}/two.pdf", "{d}/same.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let doc = open(&read(&d, "two.pdf"));
    assert_eq!(doc.page_count(), 1);
    assert_eq!(doc.page(1).expect("a page").expect("reads").rotate(), 90);
}

/// Written, it stops the run, naming page 2, and no file is written (gs exits 1 after writing
/// page 1). A page outside the selection is not read: page 1 alone is written (gs exits 0,
/// `s1143_pw`).
///
///
#[test]
fn box_of_other_count_stops_pdfwrite() {
    let d = dir("pw-box-count");
    let page = |own: &str| {
        format!("<< /Type /Page /Parent 2 0 R {own} /Resources << >> /Contents 4 0 R >>")
    };
    let objects = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            "<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 >>".to_owned(),
        ),
        (4, stream("", MARK)),
        (10, page("/MediaBox [0 0 100 60]")),
        (11, page("/MediaBox [0 0 50]")),
    ];
    write(&d, "arr3.pdf", &classic(&objects, ""));
    let r = pdfwrite(&d, &["-o", "{d}/all.pdf", "{d}/arr3.pdf"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("page 2"), "{}", r.err);
    assert!(!d.join("all.pdf").exists());
    let r = pdfwrite(
        &d,
        &[
            "-dFirstPage=1",
            "-dLastPage=1",
            "-o",
            "{d}/one.pdf",
            "{d}/arr3.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(open(&read(&d, "one.pdf")).page_count(), 1);
}

/// A page selection of a tree with a skipped `/Kids` item (the `kids_nest_last` shape: a
/// `null` last in a node under the root, two pages): the items are dropped before
/// `remove_pages`, which refuses a tree that holds them (D1 (b)).
#[test]
fn pdfwrite_selects_pages_of_a_tree_with_null_kids() {
    let d = dir("pw-null-kids");
    let objs: Vec<String> = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [4 0 R 3 0 R] /Count 3 >>",
        "<< /Type /Pages /Parent 2 0 R /Kids [5 0 R null] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
        "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 60] >>",
    ]
    .map(String::from)
    .to_vec();
    write(&d, "in.pdf", &raw_pdf(&objs));
    let r = pdfwrite(&d, &["-dFirstPage=2", "-o", "{d}/o.pdf", "{d}/in.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let input = open(&read(&d, "in.pdf"));
    let out = open(&read(&d, "o.pdf"));
    assert_eq!(input.page_count(), 2);
    assert_eq!(out.page_count(), 1);
    assert_eq!(
        out.page(1).unwrap().unwrap().media_box(),
        input.page(2).unwrap().unwrap().media_box()
    );
}
