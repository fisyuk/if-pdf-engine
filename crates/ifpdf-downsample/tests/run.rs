//! Synthetics of `run`: the drawings pass (T1), write in place, freeing the unreachable (T18).
//!
//!
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use ifpdf_downsample::{
    ClassEncode, ClassReport, ClassRule, Downsample, ImagePlan, Kind, Limits, MonoDownsample,
    MonoEncode, MonoRule, Outcome, Place, Reason, Recompress, Reencode, RunOptions, RunReport,
    Selection, Target, run, run_with,
};
use ifpdf_model::{Body, Bytes, Dict, Document, Limits as DocLimits, ObjId, SaveOptions};

/// A PDF from the objects `objs` (number, body without `obj`/`endobj`); the root — 1.
fn pdf(objs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let size = objs.iter().map(|o| o.0).max().unwrap_or(0) + 1;
    let mut offsets = vec![None; size as usize];
    for (n, body) in objs {
        offsets[*n as usize] = Some(out.len());
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
    for o in &offsets {
        match o {
            Some(at) => out.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut v = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    v.extend_from_slice(data);
    v.extend_from_slice(b"\nendstream");
    v
}

/// Grey 8 bit `w × h`: the sample (x + 3y) mod 256.
fn gray(w: u32, h: u32) -> Vec<u8> {
    (0..h)
        .flat_map(|y| (0..w).map(move |x| ((x + 3 * y) % 256) as u8))
        .collect()
}

/// A 612×792 page with content `content` and resources `res`; objects 1–4.
fn page(content: &str, res: &str, extra: &[(u32, Vec<u8>)]) -> Document {
    let mut objs = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources {res} >>"
            )
            .into_bytes(),
        ),
        (4, stream("", content.as_bytes())),
    ];
    objs.extend_from_slice(extra);
    Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap()
}

fn rule(target: f64, kind: Kind) -> ClassRule {
    ClassRule {
        downsample: Some(Downsample {
            target,
            threshold: 1.5,
            kind,
        }),
        encode: ClassEncode::Flate,
        depth: None,
        recompress: Recompress::Off,
    }
}

fn plan(target: f64) -> ImagePlan {
    ImagePlan {
        color: rule(target, Kind::Subsample),
        gray: rule(target, Kind::Subsample),
        mono: MonoRule {
            downsample: None,
            encode: MonoEncode::Flate,
        },
        reencode_dct: Reencode::Off,
        reencode_jpx: false,
        skip: BTreeSet::new(),
        keep_unconverted: false,
    }
}

fn dict(doc: &Document, n: u32) -> Option<Dict> {
    match &doc.get(ObjId::new(n, 0)).ok()??.body {
        Body::Stream(s) => Some(s.dict.clone()),
        Body::Object(_) => None,
    }
}

fn int(d: &Dict, k: &[u8]) -> Option<i64> {
    d.get(k).and_then(|o| o.as_int())
}

fn image5() -> (u32, Vec<u8>) {
    (
        5,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &gray(300, 300),
        ),
    )
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default()).unwrap().bytes.to_vec()
}

/// T1: an image drawn twice — 100 pt (216 ppi) and 300 pt (72 ppi); one object, the size by the
/// smallest ppi: f = 72 / 36 = 2 → ⌊300 / 2⌋ = 150 (by the largest it would be f = 6 → 50). The
/// number is the same, the page stream — byte for byte.
#[test]
fn twice_painted_by_smallest_ppi() {
    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q q 300 0 0 300 200 0 cm /Im0 Do Q";
    let mut doc = page(content, "<< /XObject << /Im0 5 0 R >> >>", &[image5()]);
    let before = doc.get(ObjId::new(4, 0)).unwrap().unwrap();
    let report = run(&mut doc, &plan(36.0), &Limits::default()).unwrap();
    let d = dict(&doc, 5).unwrap();
    assert_eq!(
        (int(&d, b"Width"), int(&d, b"Height")),
        (Some(150), Some(150))
    );
    assert_eq!(report.gray.downsampled, 1);
    let after = doc.get(ObjId::new(4, 0)).unwrap().unwrap();
    match (&before.body, &after.body) {
        (Body::Stream(a), Body::Stream(b)) => {
            assert_eq!(a.data.range(), b.data.range());
            assert_eq!(a.dict, b.dict);
        }
        _ => panic!("content stream"),
    }
}

/// T1: a drawing under a switched-off `BDC /OC` larger than the visible one — the size is by it:
/// visible 100 pt (216 ppi), hidden 300 pt (72 ppi): f = 72 / 36 = 2 → 150; without the hidden one
/// f = 216 / 36 = 6 → 50.
#[test]
fn hidden_bdc_painting_counts() {
    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q /OC /L0 BDC q 300 0 0 300 0 400 cm /Im0 Do Q EMC";
    let catalog = b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >> >>".to_vec();
    let mut doc = {
        let objs = vec![
            (1, catalog),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> /Properties << /L0 6 0 R >> >> >>".to_vec(),
            ),
            (4, stream("", content.as_bytes())),
            image5(),
            (6, b"<< /Type /OCG /Name (L0) >>".to_vec()),
        ];
        Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap()
    };
    run(&mut doc, &plan(36.0), &Limits::default()).unwrap();
    let d = dict(&doc, 5).unwrap();
    assert_eq!(int(&d, b"Width"), Some(150));
}

/// The elements of the optional content arrays read for the annotations have a count of their own
/// against `reachable`: one group named more often than the limit allows.
#[test]
fn a_membership_dictionary_longer_than_the_limit_is_refused() {
    let limits = Limits {
        reachable: 1000,
        ..Limits::default()
    };
    let annot = format!(
        "[<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /F 4 /AP << /N 6 0 R >> /OC << /Type /OCMD /OCGs [{}] >> >>]",
        "7 0 R ".repeat(limits.reachable + 1)
    );
    let objs = [
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> /Annots 8 0 R >>".to_vec(),
        ),
        (4, stream("", b"q 100 0 0 100 0 0 cm /Im0 Do Q")),
        image5(),
        (6, stream("/Type /XObject /Subtype /Form /BBox [0 0 9 9]", b"0 0 9 9 re f")),
        (7, b"<< /Type /OCG /Name (a) >>".to_vec()),
        (8, annot.into_bytes()),
    ];
    let mut doc = Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap();
    let error = run(&mut doc, &plan(36.0), &limits).unwrap_err();
    assert_eq!(error.code, ifpdf_downsample::codes::LIMIT);
    assert!(
        error.to_string().contains("of membership dictionaries"),
        "{error}"
    );
}

/// T1: a page with an incomplete run (operator limit after a drawing) — the image of its resources
/// is not touched, the reason is in `Report`.
#[test]
fn incomplete_run_keeps_images() {
    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q q Q q Q q Q q Q";
    let mut doc = page(content, "<< /XObject << /Im0 5 0 R >> >>", &[image5()]);
    let mut limits = Limits::default();
    limits.content.operators = 6;
    let report = run(&mut doc, &keeping(plan(36.0)), &limits).unwrap();
    assert_eq!(int(&dict(&doc, 5).unwrap(), b"Width"), Some(300));
    assert!(
        report
            .kept
            .contains(&(Target::Object(ObjId::new(5, 0)), Reason::IncompleteRun)),
        "{report:?}"
    );
}

/// Image 5 with an indirect `/DecodeParms` 6, and an object 7 that nothing refers to.
fn parms_and_orphan() -> [(u32, Vec<u8>); 3] {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::new(6));
    z.write_all(&gray(300, 300)).unwrap();
    let img = (
        5,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms 6 0 R",
            &z.finish().unwrap(),
        ),
    );
    [
        img,
        (6, b"<< /Predictor 1 >>".to_vec()),
        (7, b"(orphan)".to_vec()),
    ]
}

/// T18: the indirect `/DecodeParms` of the rewritten image is freed (became unreachable), an object
/// unreachable in the input too; without changes — nothing.
#[test]
fn frees_unreachable_after_change() {
    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q";
    let extra = parms_and_orphan();
    // Without changes (target above ppi): the document is not touched, the write is the same.
    let mut same = page(content, "<< /XObject << /Im0 5 0 R >> >>", &extra);
    let plain = saved(&same);
    let report = run(&mut same, &plan(1000.0), &Limits::default()).unwrap();
    assert_eq!(saved(&same), plain);
    assert_eq!((report.freed_became, report.freed_input), (0, 0));
    let mut doc = page(content, "<< /XObject << /Im0 5 0 R >> >>", &extra);
    let report = run(&mut doc, &plan(72.0), &Limits::default()).unwrap();
    assert_eq!(report.gray.downsampled, 1);
    assert!(doc.get(ObjId::new(6, 0)).unwrap().is_none());
    assert!(doc.get(ObjId::new(7, 0)).unwrap().is_none());
    assert_eq!((report.freed_became, report.freed_input), (1, 1));
}

/// With `keep_unreachable` only what the run made unreachable is freed.
#[test]
fn keeps_what_the_input_did_not_reach() {
    let mut doc = page(
        "q 100 0 0 100 0 0 cm /Im0 Do Q",
        "<< /XObject << /Im0 5 0 R >> >>",
        &parms_and_orphan(),
    );
    let mut options = RunOptions::default();
    options.keep_unreachable = true;
    let report = run_with(&mut doc, &plan(72.0), &options, &Limits::default())
        .unwrap()
        .report;
    assert!(doc.get(ObjId::new(6, 0)).unwrap().is_none());
    assert!(doc.get(ObjId::new(7, 0)).unwrap().is_some());
    assert_eq!((report.freed_became, report.freed_input), (1, 0));
}

/// Principle 5: the same input and plan — the same bytes.
#[test]
fn deterministic() {
    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q";
    let make = || {
        let mut doc = page(content, "<< /XObject << /Im0 5 0 R >> >>", &[image5()]);
        run(&mut doc, &plan(72.0), &Limits::default()).unwrap();
        saved(&doc)
    };
    assert_eq!(make(), make());
}

/// RGB 8 bit `w × h`.
fn rgb(w: u32, h: u32) -> Vec<u8> {
    (0..h)
        .flat_map(|y| {
            (0..w).flat_map(move |x| [(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        })
        .collect()
}

fn image_page(img: &str, data: &[u8], more: &[(u32, Vec<u8>)]) -> Document {
    let mut extra = vec![(5, stream(img, data))];
    extra.extend_from_slice(more);
    page(
        "q 100 0 0 100 0 0 cm /Im0 Do Q",
        "<< /XObject << /Im0 5 0 R >> >>",
        &extra,
    )
}

fn dct_rule(target: f64, depth: Option<u8>) -> ClassRule {
    ClassRule {
        depth,
        encode: ClassEncode::Dct(ifpdf_downsample::Dct {
            scale: 90,
            sampling: ifpdf_downsample::Subsampling::S444,
            transform: None,
        }),
        recompress: Recompress::Lossy,
        ..rule(target, Kind::Subsample)
    }
}

fn name(d: &Dict, k: &[u8]) -> Option<Vec<u8>> {
    d.get(k).and_then(|o| o.as_name()).map(<[u8]>::to_vec)
}

/// T2: the drawing ppi is the smaller axis: 100×300 samples on a 100 pt square — axes 72 and 216
/// ppi; f = 72 / 36 = 2 → 50×150 (by the larger axis f = 6 → 16×50).
#[test]
fn ppi_by_smaller_axis() {
    let img = "/Type /XObject /Subtype /Image /Width 100 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let mut doc = image_page(img, &gray(100, 300), &[]);
    run(&mut doc, &plan(36.0), &Limits::default()).unwrap();
    let d = dict(&doc, 5).unwrap();
    assert_eq!(
        (int(&d, b"Width"), int(&d, b"Height")),
        (Some(50), Some(150))
    );
}

/// T7, T4: Indexed with `Dct` and `recompress: Lossy` — downsampled by sample choice, filter Flate,
/// bit depth as before.
#[test]
fn indexed_goes_flate() {
    let lookup: String = (0..256).map(|i| format!("{i:02x}{i:02x}{i:02x}")).collect();
    let img = format!(
        "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace [/Indexed /DeviceRGB 255 <{lookup}>] /BitsPerComponent 8"
    );
    let mut doc = image_page(&img, &gray(300, 300), &[]);
    let mut p = plan(72.0);
    p.color = dct_rule(72.0, None);
    let report = run(&mut doc, &p, &Limits::default()).unwrap();
    let d = dict(&doc, 5).unwrap();
    assert_eq!(int(&d, b"Width"), Some(100));
    assert_eq!(name(&d, b"Filter").as_deref(), Some(&b"FlateDecode"[..]));
    assert_eq!(int(&d, b"BitsPerComponent"), Some(8));
    assert_eq!(report.color.flate_instead, 1);
}

/// T4, T6, T7: a colour key with `Dct` and `depth: Some(4)` — Flate, 8 bit, `/Mask` as before.
#[test]
fn color_key_flate_and_depth() {
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [0 10 0 10 0 10]";
    let mut doc = image_page(img, &rgb(300, 300), &[]);
    let mask_before = dict(&doc, 5).unwrap().get(b"Mask").cloned();
    let mut p = plan(72.0);
    p.color = dct_rule(72.0, Some(4));
    let report = run(&mut doc, &p, &Limits::default()).unwrap();
    let d = dict(&doc, 5).unwrap();
    assert_eq!(int(&d, b"Width"), Some(100));
    assert_eq!(name(&d, b"Filter").as_deref(), Some(&b"FlateDecode"[..]));
    assert_eq!(int(&d, b"BitsPerComponent"), Some(8));
    assert_eq!(d.get(b"Mask").cloned(), mask_before);
    assert_eq!(report.color.depth_skipped, 1);
}

/// T5: `/SMask` without `/Matte` — class G and its own ppi: a 150×150 mask on a 100 pt square — 108
/// ppi, target G 54 → f = 2 → 75 (with the parent's f, 216 / 72 = 3, it would be 50).
#[test]
fn smask_own_class_and_ppi() {
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";
    let mask = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /Width 150 /Height 150 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &gray(150, 150),
        ),
    );
    let mut doc = image_page(img, &rgb(300, 300), &[mask]);
    let mut p = plan(72.0);
    p.gray = rule(54.0, Kind::Subsample);
    run(&mut doc, &p, &Limits::default()).unwrap();
    assert_eq!(int(&dict(&doc, 5).unwrap(), b"Width"), Some(100));
    assert_eq!(int(&dict(&doc, 6).unwrap(), b"Width"), Some(75));
}

/// An `/SMask` read by the abbreviations of an inline image is written with the full names
/// alone: gs takes an abbreviation left beside them, with the size before downsampling.
#[test]
fn smask_abbreviations_leave_the_new_dictionary() {
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";
    let mut z = ZlibEncoder::new(Vec::new(), Compression::new(6));
    z.write_all(&gray(150, 150)).unwrap();
    let mask = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /W 150 /H 150 /ColorSpace /DeviceGray /BPC 8 /Filter /FlateDecode /DP << /Predictor 1 >>",
            &z.finish().unwrap(),
        ),
    );
    let mut doc = image_page(img, &rgb(300, 300), &[mask]);
    let mut p = plan(72.0);
    p.gray = rule(54.0, Kind::Subsample);
    run(&mut doc, &p, &Limits::default()).unwrap();
    let d = dict(&doc, 6).unwrap();
    // The size of `smask_own_class_and_ppi`, whose mask has the full names.
    assert_eq!(
        [&b"Width"[..], b"Height", b"BitsPerComponent"].map(|k| int(&d, k)),
        [Some(75), Some(75), Some(8)]
    );
    for short in [&b"W"[..], b"H", b"BPC", b"DP"] {
        assert!(d.get(short).is_none(), "{}", String::from_utf8_lossy(short));
    }
}

/// T5, Table 143: `/SMask` with `/Matte` — the mask size = the parent size after writing.
#[test]
fn matte_follows_parent() {
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";
    let mask = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /Matte [0 0 0]",
            &gray(300, 300),
        ),
    );
    let mut doc = image_page(img, &rgb(300, 300), &[mask]);
    let mut p = plan(72.0);
    p.gray = rule(54.0, Kind::Subsample);
    let report = run(&mut doc, &p, &Limits::default()).unwrap();
    let parent = dict(&doc, 5).unwrap();
    let mask = dict(&doc, 6).unwrap();
    assert_eq!(int(&parent, b"Width"), Some(100));
    assert_eq!(
        (int(&mask, b"Width"), int(&mask, b"Height")),
        (int(&parent, b"Width"), int(&parent, b"Height"))
    );
    assert_eq!(report.matte_pairs, 1);
}

// ---- Inline images (T10) ----

/// Decompressed data of stream `n`.
fn decoded(doc: &Document, n: u32) -> Vec<u8> {
    let p = doc.get(ObjId::new(n, 0)).unwrap().unwrap();
    let Body::Stream(s) = &p.body else {
        panic!("not a stream")
    };
    let mut out = Vec::new();
    doc.decode(
        s,
        usize::MAX,
        &mut ifpdf_model::filter::Work::new(usize::MAX),
        |b| out.extend_from_slice(b),
    )
    .unwrap();
    out
}

fn ops(doc: &Document, n: u32) -> Vec<ifpdf_content::edit::OpRecord> {
    ifpdf_content::edit::operators(doc, ifpdf_content::edit::OpTarget::Stream(ObjId::new(n, 0)))
        .unwrap()
}

/// Stream bytes outside the spans of all `BI … EI`.
fn outside_inline(bytes: &[u8], records: &[ifpdf_content::edit::OpRecord]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    for r in records.iter().filter(|r| r.inline.is_some()) {
        out.push(bytes[at..r.span.from.offset as usize].to_vec());
        at = r.span.to.offset as usize;
    }
    out.push(bytes[at..].to_vec());
    out
}

fn inline_content(prefix: &str, dict: &str, data: &[u8], suffix: &str) -> Vec<u8> {
    let mut c = format!("{prefix}BI {dict} ID ").into_bytes();
    c.extend_from_slice(data);
    c.extend_from_slice(b"\nEI");
    c.extend_from_slice(suffix.as_bytes());
    c
}

fn page_bytes(content: &[u8], res: &str, extra: &[(u32, Vec<u8>)]) -> Document {
    let mut objs = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources {res} >>"
            )
            .into_bytes(),
        ),
        (4, stream("", content)),
    ];
    objs.extend_from_slice(extra);
    Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap()
}

/// T10: two 300×300 inline images on 100 pt (216 ppi), target 72 → f = 3 → 100×100. Each `BI … EI`
/// is replaced by one span, the stream bytes outside them are as before, the operators are the
/// same; keys — abbreviations, `/F /Fl`; `/L` — only for the one that had it in the input (version
/// 1.7).
#[test]
fn inline_replaced_by_one_span() {
    let data = gray(300, 300);
    let mut content = inline_content(
        "q 100 0 0 100 0 0 cm\n",
        "/W 300 /H 300 /CS /G /BPC 8",
        &data,
        "\nQ\n",
    );
    content.extend(inline_content(
        "q 100 0 0 100 0 300 cm\n",
        "/W 300 /H 300 /CS /G /BPC 8 /L 90000",
        &data,
        "\nQ\n",
    ));
    let mut doc = page_bytes(&content, "<< >>", &[]);
    let before = ops(&doc, 4);
    let report = run(&mut doc, &plan(72.0), &Limits::default()).unwrap();
    assert_eq!(
        (report.inline, report.gray.downsampled),
        (2, 2),
        "{report:?}"
    );
    let after = ops(&doc, 4);
    let names =
        |r: &[ifpdf_content::edit::OpRecord]| r.iter().map(|o| o.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&before), names(&after));
    assert_eq!(
        outside_inline(&content, &before),
        outside_inline(&decoded(&doc, 4), &after)
    );
    let inl: Vec<_> = after.iter().filter_map(|r| r.inline.as_ref()).collect();
    assert_eq!(inl.len(), 2);
    for (i, x) in inl.iter().enumerate() {
        let d = x.dict.as_ref().unwrap();
        assert_eq!(
            (int(d, b"W"), int(d, b"H"), int(d, b"BPC")),
            (Some(100), Some(100), Some(8))
        );
        assert_eq!(name(d, b"F").as_deref(), Some(&b"Fl"[..]));
        let len = (x.tail.len() - b"ID ".len() - b"\nEI".len()) as i64;
        assert_eq!(int(d, b"L"), if i == 1 { Some(len) } else { None });
    }
}

/// Three images, the first ended by `EIQ`, the second by `EI/G0 gs`, the third by a whole `EI`.
/// The write puts a space after the first alone; the check of the places of `BI` reckons with it.
///
#[test]
fn inline_ended_by_a_glued_operator_is_replaced() {
    let data = gray(300, 300);
    let content: Vec<u8> = ["Q\n", "/G0 gs Q\n", "\nQ\n"]
        .iter()
        .flat_map(|end| {
            inline_content(
                "q 100 0 0 100 0 0 cm\n",
                "/W 300 /H 300 /CS /G /BPC 8",
                &data,
                end,
            )
        })
        .collect();
    let mut doc = page_bytes(&content, "<< /ExtGState << /G0 << /LW 1 >> >> >>", &[]);
    let names = |doc: &Document| ops(doc, 4).into_iter().map(|o| o.name).collect::<Vec<_>>();
    let before = names(&doc);
    let report = run(&mut doc, &plan(72.0), &Limits::default()).unwrap();
    assert_eq!(report.inline, 3, "{report:?}");
    assert_eq!(names(&doc), before);
    let written = decoded(&doc, 4);
    let has = |text: &[u8]| written.windows(text.len()).any(|bytes| bytes == text);
    assert!(has(b"\nEI Q") && has(b"\nEI/G0 gs") && !has(b"EIQ"));
}

/// T1, T10: an inline image in a form drawn twice (100 pt and 300 pt: 216 and 72 ppi) — one
/// decision by the smaller ppi: target 36 → f = 2 → 150.
#[test]
fn inline_in_form_twice_by_smallest_ppi() {
    let form = inline_content("", "/W 300 /H 300 /CS /G /BPC 8", &gray(300, 300), "");
    let extra = [(
        6,
        stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", &form),
    )];
    let mut doc = page(
        "q 100 0 0 100 0 0 cm /F0 Do Q q 300 0 0 300 0 400 cm /F0 Do Q",
        "<< /XObject << /F0 6 0 R >> >>",
        &extra,
    );
    let report = run(&mut doc, &plan(36.0), &Limits::default()).unwrap();
    assert_eq!(report.inline, 1);
    let rec = ops(&doc, 6);
    let d = rec[0].inline.as_ref().unwrap().dict.clone().unwrap();
    assert_eq!(int(&d, b"W"), Some(150));
}

/// The data of an inline image end one part of `/Contents` and its `EI` starts the next (Table 31):
/// the image is kept, since its new text would have to replace a span of two streams; the one after
/// it in the second part is reduced. Such an image that needs no downsampling passes without
/// `keep_unconverted`, also under `Recompress::Auto`, which reads it to choose. Catches the offsets
/// of the two streams taken as places of one, the kept image counted as reduced, and a valid page
/// refused though the image does not change.
#[test]
fn inline_in_two_parts_kept() {
    let two = |side: u32| {
        let data = gray(side, side);
        let head = format!("q 100 0 0 100 0 0 cm\nBI /W {side} /H {side} /CS /G /BPC 8 ID ");
        let first = [head.as_bytes(), &data].concat();
        let second = inline_content(
            "\nEI\nQ\nq 100 0 0 100 0 300 cm\n",
            &format!("/W {side} /H {side} /CS /G /BPC 8"),
            &data,
            "\nQ\n",
        );
        let doc = two_parts(&first, &second);
        (first, doc)
    };
    let (first, mut doc) = two(300);
    let report = run(&mut doc, &keeping(plan(72.0)), &Limits::default()).unwrap();
    assert_eq!(
        (report.inline, report.gray.downsampled),
        (1, 1),
        "{report:?}"
    );
    assert_eq!(decoded(&doc, 4), first);
    assert!(decoded(&doc, 5).starts_with(b"\nEI\nQ\nq 100 "));
    let kept: Vec<String> = report.kept.iter().map(|(_, r)| r.to_string()).collect();
    assert_eq!(kept, ["inline image lies in two parts of /Contents"]);

    let mut auto = plan(72.0);
    auto.gray = ClassRule {
        recompress: Recompress::Auto,
        ..dct_rule(72.0, None)
    };
    for plan in [plan(72.0), auto] {
        let (first, mut doc) = two(2);
        let report = run(&mut doc, &plan, &Limits::default()).expect("left as it is");
        assert!(report.kept.is_empty(), "{report:?}");
        assert_eq!(decoded(&doc, 4), first);
    }
}

/// A page whose `/Contents` is the streams 4 and 5.
fn two_parts(first: &[u8], second: &[u8]) -> Document {
    let objs = [
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents [4 0 R 5 0 R] >>"
                .to_vec(),
        ),
        (4, stream("", first)),
        (5, stream("", second)),
    ];
    Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap()
}

/// 16×16 samples for which the Flate output (`ifpdf_image::encode`) contains 'white space, `EI`,
/// delimiter' (search: xorshift from number 29670).
fn false_ei_samples() -> Vec<u8> {
    let mut x = 29670u64.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..256)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// New data with an `EI` end inside — the inline image is not touched (stream byte for byte), the
/// reason 'false `EI`'. Input 32×32 of 2×2 blocks at 16 pt (144 ppi), target 72 → f = 2 → 16×16
/// with the samples `false_ei_samples`.
#[test]
fn inline_false_ei_kept() {
    let small = false_ei_samples();
    let shape = ifpdf_image::encode::Shape {
        width: 16,
        height: 16,
        components: 1,
        bits: 8,
        rgb: false,
    };
    let enc = ifpdf_image::encode::encode(
        &ifpdf_image::encode::Encode::Flate,
        &shape,
        &small,
        &ifpdf_image::Limits::default(),
    )
    .unwrap()
    .data;
    let ws = |b: u8| matches!(b, 0 | 9 | 10 | 12 | 13 | 32);
    assert!(
        enc.windows(2).enumerate().any(|(at, p)| p == b"EI"
            && (at == 0 || ws(enc[at - 1]))
            && enc
                .get(at + 2)
                .is_none_or(|b| ws(*b) || b"()<>[]{}/%".contains(b))),
        "the data fit is stale: the Flate of the output has no false EI"
    );
    let big: Vec<u8> = (0..32)
        .flat_map(|y| {
            let small = &small;
            (0..32).map(move |x| small[(y / 2) * 16 + x / 2])
        })
        .collect();
    let content = inline_content(
        "q 16 0 0 16 0 0 cm\n",
        "/W 32 /H 32 /CS /G /BPC 8",
        &big,
        "\nQ",
    );
    let mut doc = page_bytes(&content, "<< >>", &[]);
    let report = run(&mut doc, &keeping(plan(72.0)), &Limits::default()).unwrap();
    assert_eq!(decoded(&doc, 4), content);
    assert_eq!(report.inline, 0);
    assert_eq!(report.gray.downsampled, 0, "{report:?}");
    assert!(
        report
            .kept
            .iter()
            .any(|(t, r)| matches!(t, Target::Inline { .. }) && *r == Reason::FalseEi)
    );
}

// ---- T13, T17 ----

/// T13: an image only in an unused resource and a page thumbnail — are not drawn, byte for byte,
/// the count is in `Report`.
#[test]
fn unpainted_counted_and_kept() {
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let objs = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Thumb 6 0 R /Resources << /XObject << /Im0 5 0 R >> >> >>".to_vec(),
        ),
        (4, stream("", b"q Q")),
        (5, stream(img, &gray(300, 300))),
        (
            6,
            stream(
                "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8",
                &rgb(300, 300),
            ),
        ),
    ];
    let mut doc = Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap();
    let plain = saved(&doc);
    let report = run(&mut doc, &plan(36.0), &Limits::default()).unwrap();
    assert_eq!(saved(&doc), plain);
    assert_eq!(
        (report.gray.unpainted, report.color.unpainted),
        (1, 1),
        "{report:?}"
    );
}

/// T17: damaged — byte for byte, the reason 'damaged': Flate with a wrong checksum (all rows,
/// decompression with repair) and truncated Flate. Without `keep_unconverted` the run refuses,
/// naming the image.
#[test]
fn damaged_kept() {
    for cut in [false, true] {
        damaged_case(cut);
    }
}

fn damaged_case(cut: bool) {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::new(6));
    z.write_all(&gray(300, 300)).unwrap();
    let mut packed = z.finish().unwrap();
    if cut {
        packed.truncate(packed.len() / 2);
    } else {
        let last = packed.len() - 1;
        packed[last] ^= 0xFF;
    }
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode";
    let mut doc = image_page(img, &packed, &[]);
    let plain = saved(&doc);
    let error = run(&mut doc, &plan(72.0), &Limits::default()).unwrap_err();
    assert_eq!(error.code, "transform.image_kept", "{cut}: {error:?}");
    let places: Vec<String> = error.places.iter().map(ToString::to_string).collect();
    assert_eq!(places, ["object 5 0"], "{cut}: {error:?}");
    assert_eq!(saved(&doc), plain);
    let report = run(&mut doc, &keeping(plan(72.0)), &Limits::default()).unwrap();
    assert_eq!(saved(&doc), plain);
    assert!(
        report
            .kept
            .iter()
            .any(|(t, r)| *t == Target::Object(ObjId::new(5, 0)) && matches!(r, Reason::Damaged(_))),
        "{cut}: {report:?}"
    );
}

/// The plan with `keep_unconverted`.
fn keeping(mut plan: ImagePlan) -> ImagePlan {
    plan.keep_unconverted = true;
    plan
}

/// An `/SMask` with `/ColorSpace /DeviceRGB` (Table 143) leaves the parent not drawn, as the
/// render does, without a refusal: no target for the mask, both byte for byte.
///
#[test]
fn forbidden_smask_not_drawn() {
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";
    let mask = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8",
            &rgb(300, 300),
        ),
    );
    let mut doc = image_page(img, &rgb(300, 300), &[mask]);
    let plain = saved(&doc);
    let report = run(&mut doc, &plan(72.0), &Limits::default()).unwrap();
    assert_eq!(saved(&doc), plain);
    assert_eq!(
        report.kept,
        [(Target::Object(ObjId::new(5, 0)), Reason::NotDrawn)],
        "{report:?}"
    );
}

/// A `/Matte` that is not an array reads as absent (Table 144): the mask takes its own decision,
/// no pair, and the reading's note is in `notes`.
#[test]
fn matte_not_array_reads_as_absent() {
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";
    let mask = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /Matte 0",
            &gray(300, 300),
        ),
    );
    let mut doc = image_page(img, &rgb(300, 300), &[mask]);
    let report = run(&mut doc, &plan(72.0), &Limits::default()).unwrap();
    assert_eq!(report.matte_pairs, 0, "{report:?}");
    let parent = dict(&doc, 5).unwrap();
    let mask = dict(&doc, 6).unwrap();
    assert!(int(&mask, b"Width").unwrap() < 300, "{report:?}");
    assert_eq!(int(&mask, b"Width"), int(&parent, b"Width"), "{report:?}");
    assert_eq!(
        report.notes,
        [(
            Target::Object(ObjId::new(6, 0)),
            ifpdf_image::smask::MATTE_TYPE.to_string()
        )]
    );
}

/// A `/Mask` stream of 8 bits (Table 87: an image mask) leaves the parent not drawn, without a
/// refusal, both byte for byte.
#[test]
fn mask_stream_of_8_bits_not_drawn() {
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /Mask 6 0 R";
    let mask = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /BitsPerComponent 8",
            &gray(300, 300),
        ),
    );
    let mut doc = image_page(img, &gray(300, 300), &[mask]);
    let plain = saved(&doc);
    let report = run(&mut doc, &plan(72.0), &Limits::default()).unwrap();
    assert_eq!(saved(&doc), plain);
    assert_eq!(
        report.kept,
        [(Target::Object(ObjId::new(5, 0)), Reason::NotDrawn)],
        "{report:?}"
    );
}

// ---- Geometry of drawings ----
//

fn avg_plan(target: f64) -> ImagePlan {
    let mut p = plan(target);
    p.color = rule(target, Kind::Average);
    p.gray = rule(target, Kind::Average);
    p
}

fn size_after(content: &str, res: &str, extra: &[(u32, Vec<u8>)]) -> (i64, i64) {
    let mut all = vec![image5()];
    all.extend_from_slice(extra);
    let mut doc = page(content, res, &all);
    run(&mut doc, &avg_plan(72.0), &Limits::default()).unwrap();
    let d = dict(&doc, 5).unwrap();
    (int(&d, b"Width").unwrap(), int(&d, b"Height").unwrap())
}

const IM: &str = "<< /XObject << /Im0 5 0 R >> >>";

/// A rotation of 90° and 30° — as without rotation (216 ppi, f = 3 → 100×100); the skew `[100 0 50
/// 100]` — the smaller axis 111.8 pt (193.2 ppi), f = 2.683 → 111×111, as gs.
#[test]
fn rotation_and_shear_as_gs() {
    assert_eq!(
        size_after("q 0 100 -100 0 100 0 cm /Im0 Do Q", IM, &[]),
        (100, 100)
    );
    assert_eq!(
        size_after("q 86.6025 50 -50 86.6025 200 200 cm /Im0 Do Q", IM, &[]),
        (100, 100)
    );
    assert_eq!(
        size_after("q 100 0 50 100 0 0 cm /Im0 Do Q", IM, &[]),
        (111, 111)
    );
}

/// A form with `/Matrix [0.5 0 0 0.5 0 0]` (an image of 200 pt of the form), a pattern cell over
/// the whole 100×100 tile, a printed annotation 100×100 — ppi by the full CTM: 100×100, as gs.
#[test]
fn form_pattern_annotation_full_ctm() {
    let form = (
        6,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Matrix [0.5 0 0 0.5 0 0] /Resources << /XObject << /Im0 5 0 R >> >>",
            b"q 200 0 0 200 0 0 cm /Im0 Do Q",
        ),
    );
    assert_eq!(
        size_after("/F0 Do", "<< /XObject << /F0 6 0 R >> >>", &[form]),
        (100, 100)
    );
    let pattern = (
        6,
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 /YStep 100 /Resources << /XObject << /Im0 5 0 R >> >>",
            b"q 100 0 0 100 0 0 cm /Im0 Do Q",
        ),
    );
    assert_eq!(
        size_after(
            "/Pattern cs /P0 scn 0 0 100 100 re f",
            "<< /Pattern << /P0 6 0 R >> >>",
            &[pattern]
        ),
        (100, 100)
    );
    // Annotation: a 1×1 appearance on a 100×100 `/Rect`.
    let objs = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Annots [6 0 R] >>".to_vec(),
        ),
        (4, stream("", b"q Q")),
        image5(),
        (
            6,
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP << /N 7 0 R >> >>".to_vec(),
        ),
        (
            7,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /Im0 5 0 R >> >>",
                b"/Im0 Do",
            ),
        ),
    ];
    let mut doc = Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap();
    run(&mut doc, &avg_plan(72.0), &Limits::default()).unwrap();
    assert_eq!(int(&dict(&doc, 5).unwrap(), b"Width"), Some(100));
}

/// T1: a form with `/OC` off where the image is drawn large, and an annotation with `/OC` off — the
/// image is not touched, the reason 'hidden layer'.
#[test]
fn hidden_form_and_annotation_kept() {
    for annot in [false, true] {
        let catalog = b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >> >>".to_vec();
        let (page_extra, content) = if annot {
            (" /Annots [8 0 R]", "q Q")
        } else {
            (
                " /Resources << /XObject << /F0 7 0 R >> >>",
                "q 300 0 0 300 0 0 cm /F0 Do Q",
            )
        };
        let objs = vec![
            (1, catalog),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R{page_extra} >>")
                    .into_bytes(),
            ),
            (4, stream("", content.as_bytes())),
            image5(),
            (6, b"<< /Type /OCG /Name (L0) >>".to_vec()),
            (
                7,
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 1 1]{} /Resources << /XObject << /Im0 5 0 R >> >>",
                        if annot { "" } else { " /OC 6 0 R" }
                    ),
                    b"/Im0 Do",
                ),
            ),
            (
                8,
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 300 300] /F 4 /OC 6 0 R /AP << /N 7 0 R >> >>".to_vec(),
            ),
        ];
        let mut doc = Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap();
        let plain = saved(&doc);
        let report = run(&mut doc, &plan(36.0), &Limits::default()).unwrap();
        assert_eq!(saved(&doc), plain, "annotation: {annot}");
        assert!(
            report
                .kept
                .contains(&(Target::Object(ObjId::new(5, 0)), Reason::HiddenLayer)),
            "annotation: {annot}: {report:?}"
        );
    }
}

/// T1: a `pdf.content` note (a font with `/FirstChar` greater than `/LastChar`) does not break the
/// run — the image is downsampled (216 ppi, target 72 → 100).
#[test]
fn content_note_still_downsamples() {
    let font = (
        6,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 100 /LastChar 10 /Widths [] >>".to_vec(),
    );
    let mut doc = page(
        "BT /F0 12 Tf 10 10 Td (A) Tj ET q 100 0 0 100 0 200 cm /Im0 Do Q",
        "<< /XObject << /Im0 5 0 R >> /Font << /F0 6 0 R >> >>",
        &[image5(), font],
    );
    let report = run(&mut doc, &plan(72.0), &Limits::default()).unwrap();
    assert_eq!(report.gray.downsampled, 1, "{report:?}");
    assert_eq!(int(&dict(&doc, 5).unwrap(), b"Width"), Some(100));
}

/// T4: `/ImageMask` and a `/Mask` stream — class M (the `mono` rule), not C and not G.
#[test]
fn stencil_and_mask_stream_are_mono() {
    let bits = vec![0b1010_1010u8; 38 * 300];
    let mut p = plan(72.0);
    p.color.downsample = None;
    p.gray.downsample = None;
    p.mono.downsample = Some(ifpdf_downsample::MonoDownsample {
        target: 72.0,
        threshold: 1.5,
    });
    let mut doc = image_page(
        "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ImageMask true /BitsPerComponent 1",
        &bits,
        &[],
    );
    let report = run(&mut doc, &p, &Limits::default()).unwrap();
    assert_eq!((report.mono.downsampled, report.gray.downsampled), (1, 0));
    assert_eq!(int(&dict(&doc, 5).unwrap(), b"Width"), Some(100));
    let mask = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ImageMask true /BitsPerComponent 1",
            &bits,
        ),
    );
    let mut doc = image_page(
        "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /Mask 6 0 R",
        &gray(300, 300),
        &[mask],
    );
    let report = run(&mut doc, &p, &Limits::default()).unwrap();
    assert_eq!(
        (report.mono.downsampled, report.gray.below),
        (1, 1),
        "{report:?}"
    );
    assert_eq!(int(&dict(&doc, 6).unwrap(), b"Width"), Some(100));
    assert_eq!(int(&dict(&doc, 5).unwrap(), b"Width"), Some(300));
}

/// T6: DCT 16 → 8 — `/BitsPerComponent 8`, `/Decode` as before.
#[test]
fn dct_from_16_bits() {
    let data: Vec<u8> = gray(300, 300).iter().flat_map(|v| [*v, *v]).collect();
    let mut p = plan(72.0);
    p.gray = dct_rule(72.0, None);
    let mut doc = image_page(
        "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 16 /Decode [1 0]",
        &data,
        &[],
    );
    run(&mut doc, &p, &Limits::default()).unwrap();
    let d = dict(&doc, 5).unwrap();
    assert_eq!(int(&d, b"BitsPerComponent"), Some(8));
    assert_eq!(name(&d, b"Filter").as_deref(), Some(&b"DCTDecode"[..]));
    assert_eq!(
        d.get(b"Decode"),
        Some(&ifpdf_model::Object::Array(vec![
            ifpdf_model::Object::Int(1),
            ifpdf_model::Object::Int(0)
        ]))
    );
    assert_eq!(int(&d, b"Width"), Some(100));
}

/// T9: JPX CMYK without `/ColorSpace` with `reencode_jpx` — `/DeviceCMYK`, `/BitsPerComponent`
/// present, the input's `/Decode` removed; a null `/ColorSpace` is an absent one (7.3.7).
#[test]
fn jpx_gets_space_bits_and_loses_decode() {
    let jp2 = include_bytes!("../../ifpdf-image/tests/fixtures/prec3_cmyk.jp2");
    let mut p = plan(1.0);
    p.color.downsample = None;
    p.reencode_jpx = true;
    for null in ["", "/ColorSpace null"] {
        let mut doc = image_page(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /Filter /JPXDecode /Decode [1 0 1 0 1 0 1 0] {null}"
            ),
            jp2,
            &[],
        );
        let report = run(&mut doc, &p, &Limits::default()).unwrap();
        let d = dict(&doc, 5).unwrap();
        assert_eq!(report.jpx_new_space, 1, "{report:?}");
        assert_eq!(name(&d, b"ColorSpace").as_deref(), Some(&b"DeviceCMYK"[..]));
        assert!(int(&d, b"BitsPerComponent").is_some());
        assert!(d.get(b"Decode").is_none());
    }
}

/// A re-encoded JPX with its space under `/CS` alone has it under `/ColorSpace`, the abbreviation
/// in full, and keeps `/Decode`, which counts beside a space. The scan of an image does not read
/// an abbreviation there; a soft mask, whose space is DeviceGray, gets one through.
#[test]
fn jpx_space_of_cs_goes_to_color_space() {
    let color = include_bytes!("../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2");
    let gray = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
    let mut p = plan(1.0);
    p.color.downsample = None;
    p.reencode_jpx = true;
    let image = "/Type /XObject /Subtype /Image /Filter /JPXDecode";
    // The entries written of the image 5 or of its soft mask 6, whose dictionary has `keys`.
    let written = |mask: bool, keys: &str| {
        let (num, mut doc) = if mask {
            let mask = stream(&format!("{image} /Width 37 /Height 23 {keys}"), gray);
            let dict = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                        /BitsPerComponent 8 /SMask 6 0 R";
            (6, image_page(dict, &[0], &[(6, mask)]))
        } else {
            let dict = format!("{image} /Width 96 /Height 64 {keys}");
            (5, image_page(&dict, color, &[]))
        };
        let report = run(&mut doc, &p, &Limits::default()).unwrap();
        let d = dict(&doc, num).unwrap();
        let filter = name(&d, b"Filter");
        assert!(
            filter.as_deref() != Some(b"JPXDecode"),
            "{keys}: {report:?}"
        );
        let entries = d.iter().map(|(key, value)| (key.clone(), value.clone()));
        entries.collect::<BTreeMap<_, _>>()
    };
    let lab = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-100 100 -100 100] >>]";
    let turned = "/DeviceRGB /Decode [1 0 1 0 1 0]";
    for (mask, short, full) in [
        (false, lab, lab),
        (false, turned, turned),
        (true, "/G /Decode [1 0]", "/DeviceGray /Decode [1 0]"),
    ] {
        let of_cs = written(mask, &format!("/CS {short}"));
        assert_eq!(
            of_cs,
            written(mask, &format!("/ColorSpace {full}")),
            "{short}"
        );
    }
}

/// An Indexed space whose base is that space again, or is Indexed at all, is broken (ISO 32000-2,
/// 8.6.6.3): the run ends and the base is not followed further.
#[test]
fn jpx_space_of_cs_over_itself_ends() {
    let gray = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
    let mut p = plan(1.0);
    p.color.downsample = None;
    p.reencode_jpx = true;
    let keys = "/Type /XObject /Subtype /Image /Filter /JPXDecode /Width 37 /Height 23 /CS 7 0 R";
    let dict = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                /BitsPerComponent 8 /SMask 6 0 R";
    for space in ["[/I 7 0 R 0 <00>]", "[/Indexed [/I 7 0 R 0 <00>] 0 <00>]"] {
        let extra = [(6, stream(keys, gray)), (7, space.as_bytes().to_vec())];
        let mut doc = image_page(dict, &[0], &extra);
        run(&mut doc, &p, &Limits::default()).unwrap();
    }
}

/// Bomb: 2³¹ samples with short data — a limit error or 'kept', not a panic; the document is not
/// touched.
#[test]
fn bomb_is_error_not_panic() {
    let mut doc = image_page(
        "/Type /XObject /Subtype /Image /Width 65536 /Height 32768 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[0u8; 64],
        &[],
    );
    let plain = saved(&doc);
    match run(&mut doc, &plan(1.0), &Limits::default()) {
        Ok(report) => assert!(!report.kept.is_empty(), "{report:?}"),
        Err(e) => assert_eq!(e.code, ifpdf_downsample::codes::LIMIT),
    }
    assert_eq!(saved(&doc), plain);
}

/// Non-interference: when image 5 is downsampled all other objects keep their numbers and values
/// (streams — the same data range of the input), an image below the threshold (object 6, 300 pt —
/// 72 ppi at target 72) — also.
#[test]
fn non_images_untouched() {
    let font = (
        7,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    );
    let low = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &gray(300, 300),
        ),
    );
    let mut doc = page(
        "BT /F0 12 Tf 10 10 Td (A) Tj ET q 100 0 0 100 0 200 cm /Im0 Do Q q 300 0 0 300 200 400 cm /Im1 Do Q",
        "<< /XObject << /Im0 5 0 R /Im1 6 0 R >> /Font << /F0 7 0 R >> >>",
        &[image5(), low, font],
    );
    let before: Vec<_> = (1..=7)
        .map(|n| doc.get(ObjId::new(n, 0)).unwrap().unwrap())
        .collect();
    let report = run(&mut doc, &plan(72.0), &Limits::default()).unwrap();
    assert_eq!((report.gray.downsampled, report.gray.below), (1, 1));
    for n in [1u32, 2, 3, 4, 6, 7] {
        let after = doc.get(ObjId::new(n, 0)).unwrap().unwrap();
        let was = &before[n as usize - 1];
        match (&was.body, &after.body) {
            (Body::Stream(a), Body::Stream(b)) => {
                assert_eq!((&a.dict, a.data.range()), (&b.dict, b.data.range()), "{n}")
            }
            (a, b) => assert_eq!(a, b, "{n}"),
        }
    }
}

/// A Type 3 glyph and a soft mask group — ppi by the full CTM (T1, T2): a 100 pt image on the page
/// (glyph: 100 units × `FontMatrix` 0.01 × size 100; group — in the CTM of `gs`), 216 ppi, target
/// 72 → 100×100.
#[test]
fn type3_glyph_and_soft_mask_group_full_ctm() {
    let font = (
        6,
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [0.01 0 0 0.01 0 0] /CharProcs << /a 7 0 R >> /Encoding << /Type /Encoding /Differences [65 /a] >> /FirstChar 65 /LastChar 65 /Widths [100] /Resources << /XObject << /Im0 5 0 R >> >> >>".to_vec(),
    );
    let glyph = (7, stream("", b"100 0 d0 q 100 0 0 100 0 0 cm /Im0 Do Q"));
    assert_eq!(
        size_after(
            "BT /F0 100 Tf 0 0 Td (A) Tj ET",
            "<< /Font << /F0 6 0 R >> >>",
            &[font, glyph]
        ),
        (100, 100)
    );
    let group = (
        6,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 612 792] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /XObject << /Im0 5 0 R >> >>",
            b"q 100 0 0 100 0 0 cm /Im0 Do Q",
        ),
    );
    assert_eq!(
        size_after(
            "/GS0 gs 0 0 10 10 re f",
            "<< /ExtGState << /GS0 << /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >> >> >>",
            &[group]
        ),
        (100, 100)
    );
}

/// 8-bit noise of length `n` (a linear congruential sequence): Flate does not compress it.
fn noise(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

/// Document limit (a safety check): four images, each under the image limit (90,000 input bytes at
/// a limit of 100,000), the edit of each — 100×100 noise (at least 10,000 bytes: Flate does not
/// compress noise); the sum above the document limit 25,000 → `transform.limit`, the document byte
/// for byte; with a limit above the sum — all four are downsampled.
#[test]
fn document_limit_counts_all_changes() {
    let content: String = (0..4)
        .map(|i| format!("q 100 0 0 100 {} 0 cm /Im{i} Do Q ", i * 110))
        .collect();
    let res = "<< /XObject << /Im0 5 0 R /Im1 6 0 R /Im2 7 0 R /Im3 8 0 R >> >>";
    let extra: Vec<(u32, Vec<u8>)> = (0..4)
        .map(|i| {
            (
                5 + i,
                stream(
                    "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8",
                    &noise(300 * 300, i),
                ),
            )
        })
        .collect();
    let mut doc = page(&content, res, &extra);
    let plain = saved(&doc);
    let mut small = Limits::default();
    small.image.image_bytes = 100_000;
    small.document = 25_000;
    let e = run(&mut doc, &plan(72.0), &small).unwrap_err();
    assert_eq!(e.code, ifpdf_downsample::codes::LIMIT, "{e:?}");
    assert_eq!(saved(&doc), plain);
    small.document = 100_000;
    let report = run(&mut doc, &plan(72.0), &small).unwrap();
    assert_eq!(report.gray.downsampled, 4, "{report:?}");
}

/// An image XObject with `/OC` off on itself (all `Do` hidden, no image event) — byte for byte,
/// the reason 'hidden layer'; a visible image of the same run is downsampled.
///
#[test]
fn hidden_image_xobject_kept() {
    let objs = vec![
        (
            1,
            b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >> >>".to_vec(),
        ),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R /Im1 7 0 R >> >> >>".to_vec(),
        ),
        (
            4,
            stream("", b"q 300 0 0 300 0 0 cm /Im0 Do Q q 100 0 0 100 0 0 cm /Im1 Do Q"),
        ),
        (
            5,
            stream(
                "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /OC 6 0 R",
                &gray(300, 300),
            ),
        ),
        (6, b"<< /Type /OCG /Name (L0) >>".to_vec()),
        (
            7,
            stream(
                "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8",
                &gray(300, 300),
            ),
        ),
    ];
    let mut doc = Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap();
    let (d5, s5) = (dict(&doc, 5), decoded(&doc, 5));
    let report = run(&mut doc, &plan(36.0), &Limits::default()).unwrap();
    assert_eq!((dict(&doc, 5), decoded(&doc, 5)), (d5, s5));
    assert!(
        report
            .kept
            .contains(&(Target::Object(ObjId::new(5, 0)), Reason::HiddenLayer)),
        "{report:?}"
    );
    assert_eq!(int(&dict(&doc, 7).unwrap(), b"Width"), Some(50));
}

fn auto_rule(target: f64) -> ClassRule {
    let mut r = dct_rule(target, None);
    if let ClassEncode::Dct(d) = r.encode {
        r.encode = ClassEncode::Auto(d);
    }
    r
}

/// Indexed and a colour key with `Auto` — `Flate`; DCT with a key with `reencode_dct: Masked` —
/// recompressed to `Flate` of the same dimensions, `/Mask` as before.
#[test]
fn indexed_and_key_flate_under_auto_and_masked() {
    let lookup: String = (0..256).map(|i| format!("{i:02x}{i:02x}{i:02x}")).collect();
    let indexed = format!(
        "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace [/Indexed /DeviceRGB 255 <{lookup}>] /BitsPerComponent 8"
    );
    let key = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [0 10 0 10 0 10]";
    for (img, data) in [(indexed.as_str(), gray(300, 300)), (key, rgb(300, 300))] {
        let mut doc = image_page(img, &data, &[]);
        let mut p = plan(72.0);
        p.color = auto_rule(72.0);
        let report = run(&mut doc, &p, &Limits::default()).unwrap();
        let d = dict(&doc, 5).unwrap();
        assert_eq!(int(&d, b"Width"), Some(100), "{img}");
        assert_eq!(name(&d, b"Filter").as_deref(), Some(&b"FlateDecode"[..]));
        assert_eq!(report.color.flate_instead, 1, "{report:?}");
    }
    let shape = ifpdf_image::encode::Shape {
        width: 300,
        height: 300,
        components: 3,
        bits: 8,
        rgb: true,
    };
    let ClassEncode::Dct(dct) = dct_rule(72.0, None).encode else {
        unreachable!()
    };
    let jpeg = ifpdf_image::encode::encode(
        &ifpdf_image::encode::Encode::Dct(dct),
        &shape,
        &rgb(300, 300),
        &ifpdf_image::Limits::default(),
    )
    .unwrap()
    .data;
    let mut doc = image_page(&format!("{key} /Filter /DCTDecode"), &jpeg, &[]);
    let mask_before = dict(&doc, 5).unwrap().get(b"Mask").cloned();
    let mut p = plan(72.0);
    p.color = dct_rule(72.0, None);
    p.color.downsample = None;
    p.reencode_dct = Reencode::Masked;
    let report = run(&mut doc, &p, &Limits::default()).unwrap();
    let d = dict(&doc, 5).unwrap();
    assert_eq!(int(&d, b"Width"), Some(300));
    assert_eq!(name(&d, b"Filter").as_deref(), Some(&b"FlateDecode"[..]));
    assert_eq!(d.get(b"Mask").cloned(), mask_before);
    assert_eq!(report.color.reencoded, 1, "{report:?}");
}

/// T5 and T17: a mask with `/Matte` is damaged (a wrong Adler-32 sum) — the mask and the parent
/// byte for byte, the reasons 'damaged' and `/Matte`.
#[test]
fn damaged_matte_mask_keeps_parent() {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(&gray(300, 300)).unwrap();
    let mut bad = z.finish().unwrap();
    let last = bad.len() - 1;
    bad[last] ^= 0xff;
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";
    let mask = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /Matte [0 0 0] /Filter /FlateDecode",
            &bad,
        ),
    );
    let mut doc = image_page(img, &rgb(300, 300), &[mask]);
    let plain = saved(&doc);
    let report = run(&mut doc, &keeping(plan(72.0)), &Limits::default()).unwrap();
    assert_eq!(saved(&doc), plain);
    assert!(
        report
            .kept
            .contains(&(Target::Object(ObjId::new(5, 0)), Reason::Matte)),
        "{report:?}"
    );
    assert!(
        report.kept.iter().any(|(t, r)| *t == Target::Object(ObjId::new(6, 0))
            && matches!(r, Reason::Damaged(_))),
        "{report:?}"
    );
}

/// T5, Table 143: a mask with `/Matte` (6), shared by A (5) and B (7) — RGB 300×300 at 100 pt. `b`
/// — the dictionary and data of B, `content` — the page stream, `res` — the page resources.
fn shared_matte(b: (&str, &[u8]), content: &str, res: &str) -> Document {
    let a = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";
    let m = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /Matte [0 0 0]";
    page(
        content,
        res,
        &[
            (5, stream(a, &rgb(300, 300))),
            (6, stream(m, &gray(300, 300))),
            (7, stream(b.0, b.1)),
        ],
    )
}

/// The parent of a mask with `/Matte` is kept — A, B and the mask byte for byte, no downsampling in
/// the count.
fn assert_matte_kept(doc: &Document, plain: &[u8], report: &ifpdf_downsample::Report) {
    assert_eq!(saved(doc), plain, "{report:?}");
    for n in [5, 6] {
        assert!(
            report
                .kept
                .contains(&(Target::Object(ObjId::new(n, 0)), Reason::Matte)),
            "{n}: {report:?}"
        );
    }
    assert_eq!(
        (
            report.color.downsampled,
            report.gray.downsampled,
            report.bytes_before,
            report.bytes_after,
            report.matte_pairs
        ),
        (0, 0, 0, 0, 0),
        "{report:?}"
    );
}

const AB: &str = "q 100 0 0 100 0 0 cm /A Do Q q 100 0 0 100 200 0 cm /B Do Q";
const AB_RES: &str = "<< /XObject << /A 5 0 R /B 7 0 R >> >>";
const B_DICT: &str = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";

/// T5: B has a spoiled Adler-32 (kept, 'damaged') — A and the mask are not downsampled.
#[test]
fn shared_matte_damaged_parent_keeps_all() {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(&rgb(300, 300)).unwrap();
    let mut bad = z.finish().unwrap();
    let last = bad.len() - 1;
    bad[last] ^= 0xff;
    let b = format!("{B_DICT} /Filter /FlateDecode");
    let mut doc = shared_matte((&b, &bad), AB, AB_RES);
    let plain = saved(&doc);
    let report = run(&mut doc, &keeping(plan(72.0)), &Limits::default()).unwrap();
    assert_matte_kept(&doc, &plain, &report);
    assert!(
        report.kept.iter().any(|(t, r)| *t == Target::Object(ObjId::new(7, 0))
            && matches!(r, Reason::Damaged(_))),
        "{report:?}"
    );
}

/// T5: B is in the resources but not drawn (T13) — its size is as before, A and the mask are not
/// downsampled.
#[test]
fn shared_matte_unpainted_holder_keeps_all() {
    let rgb300 = rgb(300, 300);
    let mut doc = shared_matte((B_DICT, &rgb300), "q 100 0 0 100 0 0 cm /A Do Q", AB_RES);
    let plain = saved(&doc);
    let report = run(&mut doc, &keeping(plan(72.0)), &Limits::default()).unwrap();
    assert_matte_kept(&doc, &plain, &report);
}

/// T5: A at 100 pt (f = 3), B at 300 pt (f = 1, not downsampled) — different f: all kept, no
/// downsampling of A in the count.
#[test]
fn shared_matte_different_f_keeps_all() {
    let rgb300 = rgb(300, 300);
    let mut doc = shared_matte(
        (B_DICT, &rgb300),
        "q 100 0 0 100 0 0 cm /A Do Q q 300 0 0 300 200 0 cm /B Do Q",
        AB_RES,
    );
    let plain = saved(&doc);
    let report = run(&mut doc, &keeping(plan(72.0)), &Limits::default()).unwrap();
    assert_matte_kept(&doc, &plain, &report);
}

/// The reasons that do not come from the image itself refuse only where the plan may change it. A
/// `/Matte` mask shared with an image not drawn: A at 216 ppi under a target of 300 stays without a
/// refusal. An incomplete run hides drawings, so the resolution is not known: the gray image
/// refuses under any gray downsampling and passes where the plan has a rule for color only.
#[test]
fn no_refusal_of_an_image_the_plan_leaves() {
    let rgb300 = rgb(300, 300);
    let mut doc = shared_matte((B_DICT, &rgb300), "q 100 0 0 100 0 0 cm /A Do Q", AB_RES);
    let plain = saved(&doc);
    let report = run(&mut doc, &plan(300.0), &Limits::default()).unwrap();
    assert_eq!(report.kept, [], "{report:?}");
    assert_eq!(saved(&doc), plain);

    let content = "q 100 0 0 100 0 0 cm /Im0 Do Q q Q q Q q Q q Q";
    let mut limits = Limits::default();
    limits.content.operators = 6;
    let mut doc = page(content, "<< /XObject << /Im0 5 0 R >> >>", &[image5()]);
    let plain = saved(&doc);
    let error = run(&mut doc, &plan(300.0), &limits).unwrap_err();
    assert_eq!(error.code, ifpdf_downsample::codes::IMAGE_KEPT, "{error:?}");
    let mut color_only = plan(36.0);
    color_only.gray.downsample = None;
    let report = run(&mut doc, &color_only, &limits).unwrap();
    assert_eq!(report.kept, [], "{report:?}");
    assert_eq!(saved(&doc), plain);
}

/// An image over `Limits::image` is not opened: at 216 ppi under a target of 300 it needs no change
/// and stays without an error, under a target of 72 it is `transform.limit`.
#[test]
fn image_limit_stops_only_a_change() {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::new(6));
    z.write_all(&gray(300, 300)).unwrap();
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode";
    let mut doc = image_page(img, &z.finish().unwrap(), &[]);
    let plain = saved(&doc);
    let mut limits = Limits::default();
    limits.image.image_bytes = 300 * 300 - 1;
    let report = run(&mut doc, &plan(300.0), &limits).unwrap();
    assert_eq!(report.kept, [], "{report:?}");
    assert_eq!(saved(&doc), plain);
    let error = run(&mut doc, &plan(72.0), &limits).unwrap_err();
    assert_eq!(error.code, ifpdf_downsample::codes::LIMIT, "{error:?}");
    assert_eq!(saved(&doc), plain);
}

/// `/SMask` — class G at 1 bit too. The parent RGB 300×300 at 100 pt (216 ppi), the mask DeviceGray
/// 1 bit 300×300; target G 54, M has no downsampling: the mask — by the G rule, f = 216 / 54 = 4 →
/// 75×75 (by the M rule it would stay 300×300).
#[test]
fn one_bit_smask_is_gray_class() {
    let img = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";
    let bits: Vec<u8> = (0..300u32)
        .flat_map(|y| (0..38u32).map(move |x| if (x + y) % 2 == 0 { 0xAA } else { 0x55 }))
        .collect();
    let mask = (
        6,
        stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 1",
            &bits,
        ),
    );
    let mut doc = image_page(img, &rgb(300, 300), &[mask]);
    let mut p = plan(72.0);
    p.gray = rule(54.0, Kind::Subsample);
    let report = run(&mut doc, &p, &Limits::default()).unwrap();
    let d = dict(&doc, 6).unwrap();
    assert_eq!(
        (int(&d, b"Width"), int(&d, b"Height")),
        (Some(75), Some(75)),
        "{report:?}"
    );
    assert_eq!(int(&d, b"BitsPerComponent"), Some(1));
    assert_eq!((report.gray.downsampled, report.mono.below), (1, 0));
}

/// T18: a rewritten JBIG2 (K26, 32×8, 1 bit; 1152 ppi, target M 300) — its `/JBIG2Globals` without
/// other references is freed.
#[test]
fn jbig2_globals_freed() {
    let fx = |n: &str| std::fs::read(format!("../ifpdf-image/tests/fixtures/{n}")).unwrap();
    let image = (
        5,
        stream(
            "/Type /XObject /Subtype /Image /Width 32 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode /DecodeParms << /JBIG2Globals 6 0 R >>",
            &fx("K26.jb2"),
        ),
    );
    let mut doc = page(
        "q 2 0 0 0.5 0 0 cm /Im0 Do Q",
        IM,
        &[image, (6, stream("", &fx("K26.globals")))],
    );
    let mut p = plan(72.0);
    p.mono.downsample = Some(ifpdf_downsample::MonoDownsample {
        target: 300.0,
        threshold: 1.5,
    });
    let report = run(&mut doc, &p, &Limits::default()).unwrap();
    let d = dict(&doc, 5).unwrap();
    assert!(int(&d, b"Width").unwrap() < 32, "{report:?}");
    assert!(d.get(b"DecodeParms").is_none());
    assert!(doc.get(ObjId::new(6, 0)).ok().flatten().is_none());
    assert_eq!(report.freed_became, 1, "{report:?}");
}

/// The sampling factors H·V of the components (SOF, ITU-T T.81 B.2.2) and the transform byte of the
/// Adobe marker (APP14: `Adobe`, version, two flag words, a byte) of the first JPEG in `out`: a
/// walk over the markers from SOI to SOS.
fn jpeg_marks(out: &[u8]) -> (Vec<u8>, Option<u8>) {
    let soi = out
        .windows(3)
        .position(|w| w == [0xff, 0xd8, 0xff])
        .expect("DCT");
    let j = &out[soi + 2..];
    let (mut at, mut hv, mut adobe) = (0, Vec::new(), None);
    while at + 4 <= j.len() && j[at] == 0xff && j[at + 1] != 0xda {
        let len = usize::from(u16::from_be_bytes([j[at + 2], j[at + 3]]));
        let seg = &j[at + 4..at + 2 + len];
        match j[at + 1] {
            0xc0..=0xc2 => hv = (0..usize::from(seg[5])).map(|i| seg[7 + 3 * i]).collect(),
            0xee if seg.starts_with(b"Adobe") => adobe = Some(seg[11]),
            _ => {}
        }
        at += 2 + len;
    }
    (hv, adobe)
}

/// An ICC v2 profile 'matrix + gamma 2.2' (ICC.1: `wtpt`, `rXYZ`, `gXYZ`, `bXYZ`, `rTRC`, `gTRC`,
/// `bTRC`) with the colourants `rgb` (XYZ, D50).
fn matrix_icc(rgb: [[f64; 3]; 3]) -> Vec<u8> {
    let xyz = |c: [f64; 3]| {
        let mut t = b"XYZ \0\0\0\0".to_vec();
        for v in c {
            t.extend_from_slice(&((v * 65536.0).round() as i32).to_be_bytes());
        }
        t
    };
    let curv = [
        b"curv\0\0\0\0".as_slice(),
        &1u32.to_be_bytes(),
        &[2, 0x33, 0, 0],
    ]
    .concat();
    let tags = [
        (*b"wtpt", xyz([0.9642, 1.0, 0.8249])),
        (*b"rXYZ", xyz(rgb[0])),
        (*b"gXYZ", xyz(rgb[1])),
        (*b"bXYZ", xyz(rgb[2])),
        (*b"rTRC", curv.clone()),
        (*b"gTRC", curv.clone()),
        (*b"bTRC", curv),
    ];
    let start = 128 + 4 + 12 * tags.len();
    let (mut table, mut body) = ((tags.len() as u32).to_be_bytes().to_vec(), Vec::new());
    for (sig, data) in &tags {
        table.extend_from_slice(sig);
        table.extend_from_slice(&((start + body.len()) as u32).to_be_bytes());
        table.extend_from_slice(&(data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    let mut p = vec![0u8; 128];
    p[..4].copy_from_slice(&((128 + table.len() + body.len()) as u32).to_be_bytes());
    p[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    p[12..16].copy_from_slice(b"mntr");
    p[16..20].copy_from_slice(b"RGB ");
    p[20..24].copy_from_slice(b"XYZ ");
    p[36..40].copy_from_slice(b"acsp");
    for (i, v) in [0.9642f64, 1.0, 0.8249].into_iter().enumerate() {
        let at = 68 + 4 * i;
        p[at..at + 4].copy_from_slice(&((v * 65536.0).round() as i32).to_be_bytes());
    }
    [p, table, body].concat()
}

/// The sRGB colourants adapted to D50 (the sRGB ICC profile): red, green, blue.
const SRGB_D50: [[f64; 3]; 3] = [
    [0.4361, 0.2225, 0.0139],
    [0.3851, 0.7169, 0.0971],
    [0.1431, 0.0606, 0.7141],
];

/// Sampling and the Adobe byte of the output DCT: for 3 components — by the output space class
/// ('RGB' — by the plan, byte 1 at any `transform`; 'Lab' — by the plan, byte 0; 'other' — 1×1 for
/// all, the byte by `transform`, without it 1); for 4 — by the plan, YCCK (byte 2) only at
/// `transform` `Some(true)`; for 1 — `transform` does not apply. The plan — `[2 1 1 2]` (`S420`).
///
#[test]
fn dct_sampling_by_space_class() {
    let calrgb = "/WhitePoint [0.9505 1 1.089]";
    let srgb_matrix = "/Gamma [2.2 2.2 2.2] /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505]";
    let fn4 = |body: &[u8], outs: usize| {
        let range = vec!["0 1"; outs].join(" ");
        (
            7,
            stream(
                &format!("/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [{range}]"),
                body,
            ),
        )
    };
    let (s420, s444) = ([0x22, 0x11, 0x11], [0x11, 0x11, 0x11]);
    // (what, space, objects, `transform`, sampling, Adobe byte)
    type Case = (
        &'static str,
        String,
        Vec<(u32, Vec<u8>)>,
        Option<bool>,
        Vec<u8>,
        u8,
    );
    let cases: Vec<Case> = vec![
        (
            "DeviceRGB, 0",
            "/DeviceRGB".into(),
            vec![],
            Some(false),
            s420.into(),
            1,
        ),
        (
            "Lab, 1",
            "[/Lab << /WhitePoint [0.9642 1 0.8249] >>]".into(),
            vec![],
            Some(true),
            s420.into(),
            0,
        ),
        (
            "CalRGB без /Matrix",
            format!("[/CalRGB << {calrgb} >>]"),
            vec![],
            None,
            s444.into(),
            1,
        ),
        (
            "CalRGB без /Matrix, 0",
            format!("[/CalRGB << {calrgb} >>]"),
            vec![],
            Some(false),
            s444.into(),
            0,
        ),
        (
            "CalRGB без /Matrix, 1",
            format!("[/CalRGB << {calrgb} >>]"),
            vec![],
            Some(true),
            s444.into(),
            1,
        ),
        (
            "CalRGB sRGB",
            format!("[/CalRGB << {calrgb} {srgb_matrix} >>]"),
            vec![],
            None,
            s420.into(),
            1,
        ),
        (
            "DeviceN CMY",
            "[/DeviceN [/Cyan /Magenta /Yellow] /DeviceCMYK 7 0 R]".into(),
            vec![fn4(b"{ 0 }", 4)],
            None,
            s444.into(),
            1,
        ),
        (
            "DeviceN → DeviceRGB",
            "[/DeviceN [/A /B /C] /DeviceRGB 7 0 R]".into(),
            vec![fn4(b"{ }", 3)],
            None,
            s420.into(),
            1,
        ),
        (
            "DeviceN → DeviceRGB, R and G swapped",
            "[/DeviceN [/A /B /C] /DeviceRGB 7 0 R]".into(),
            vec![fn4(b"{ 3 1 roll exch 3 -1 roll }", 3)],
            None,
            s444.into(),
            1,
        ),
        (
            "DeviceCMYK",
            "/DeviceCMYK".into(),
            vec![],
            None,
            vec![0x22, 0x11, 0x11, 0x22],
            0,
        ),
        (
            "DeviceCMYK, 0",
            "/DeviceCMYK".into(),
            vec![],
            Some(false),
            vec![0x22, 0x11, 0x11, 0x22],
            0,
        ),
        (
            "DeviceCMYK, 1",
            "/DeviceCMYK".into(),
            vec![],
            Some(true),
            vec![0x22, 0x11, 0x11, 0x22],
            2,
        ),
        (
            "DeviceGray, 1",
            "/DeviceGray".into(),
            vec![],
            Some(true),
            vec![0x22],
            0,
        ),
    ];
    for (what, space, more, transform, hv, adobe) in cases {
        let n = hv.len();
        let rule = ClassRule {
            encode: ClassEncode::Dct(ifpdf_downsample::Dct {
                scale: 90,
                sampling: ifpdf_downsample::Subsampling::S420,
                transform,
            }),
            ..dct_rule(72.0, None)
        };
        let mut p = plan(72.0);
        p.color = rule.clone();
        p.gray = rule;
        let data: Vec<u8> = (0..300 * 300 * n).map(|i| (i * 7 % 251) as u8).collect();
        let mut doc = image_page(
            &format!(
                "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace {space} /BitsPerComponent 8"
            ),
            &data,
            &more,
        );
        run(&mut doc, &p, &Limits::default()).unwrap();
        assert_eq!(jpeg_marks(&saved(&doc)), (hv, Some(adobe)), "{what}");
    }
}

/// The same rule for JPX on input: ICCBased with a profile whose red and green colourants are
/// swapped — 'other', 1×1; the same stream with sRGB colourants — 2×2.
///
#[test]
fn dct_sampling_jpx_icc() {
    let jp2 = include_bytes!("../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2");
    let mut p = plan(72.0);
    p.color = ClassRule {
        encode: ClassEncode::Dct(ifpdf_downsample::Dct {
            scale: 90,
            sampling: ifpdf_downsample::Subsampling::S420,
            transform: None,
        }),
        downsample: None,
        ..dct_rule(72.0, None)
    };
    p.reencode_jpx = true;
    let [r, g, b] = SRGB_D50;
    for (what, colorants, hv) in [
        ("sRGB", [r, g, b], vec![0x22, 0x11, 0x11]),
        ("R and G swapped", [g, r, b], vec![0x11, 0x11, 0x11]),
    ] {
        let mut doc = image_page(
            "/Type /XObject /Subtype /Image /Width 96 /Height 64 /Filter /JPXDecode /BitsPerComponent 8 /ColorSpace [/ICCBased 6 0 R]",
            jp2,
            &[(6, stream("/N 3", &matrix_icc(colorants)))],
        );
        let report = run(&mut doc, &p, &Limits::default()).unwrap();
        assert_eq!(
            jpeg_marks(&saved(&doc)),
            (hv, Some(1)),
            "{what}: {report:?}"
        );
    }
}

/// A JP2 `jp2` with a `colr` field (method onward, ISO/IEC 15444-1, I.5.3.3) `payload`: the lengths
/// of `colr` and of the super box `jp2h` are recomputed.
fn with_colr(jp2: &[u8], payload: &[u8]) -> Vec<u8> {
    let at = |tag: &[u8]| jp2.windows(4).position(|w| w == tag).unwrap() - 4;
    let len = |i: usize| u32::from_be_bytes(jp2[i..i + 4].try_into().unwrap()) as usize;
    let (colr, jp2h) = (at(b"colr"), at(b"jp2h"));
    let mut boxed = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
    boxed.extend_from_slice(b"colr");
    boxed.extend_from_slice(payload);
    let mut out = jp2[..colr].to_vec();
    out.extend_from_slice(&boxed);
    out.extend_from_slice(&jp2[colr + len(colr)..]);
    let grown = (len(jp2h) + boxed.len() - len(colr)) as u32;
    out[jp2h..jp2h + 4].copy_from_slice(&grown.to_be_bytes());
    out
}

/// T9 (stand P2, remainder): a JPX without `/ColorSpace` with `colr` 16 (`SRgb`), 17 (`SGray`) and
/// the file's ICC (method 2; profiles 'GRAY' and 'RGB ') — byte for byte, reason `Jpx`; the same
/// stream with `colr` 12 (`Cmyk`) is rewritten (control). Synthetic: the fixtures have no such
/// `colr`.
#[test]
fn jpx_srgb_sgray_icc_kept() {
    let jp2 = include_bytes!("../../ifpdf-image/tests/fixtures/prec3_cmyk.jp2");
    let mut p = plan(1.0);
    p.color.downsample = None;
    p.reencode_jpx = true;
    let base = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /Filter /JPXDecode";
    let icc = |space: &[u8; 4]| {
        let mut profile = vec![0u8; 128];
        profile[..4].copy_from_slice(&128u32.to_be_bytes());
        profile[12..16].copy_from_slice(b"mntr");
        profile[16..20].copy_from_slice(space);
        profile[20..24].copy_from_slice(b"XYZ ");
        profile[36..40].copy_from_slice(b"acsp");
        let mut payload = vec![2, 0, 0];
        payload.extend_from_slice(&profile);
        payload
    };
    let cases = [
        ("cmyk", vec![1, 0, 0, 0, 0, 0, 12], false),
        ("srgb", vec![1, 0, 0, 0, 0, 0, 16], true),
        ("sgray", vec![1, 0, 0, 0, 0, 0, 17], true),
        ("icc gray", icc(b"GRAY"), true),
        ("icc rgb", icc(b"RGB "), true),
    ];
    for (what, payload, kept) in cases {
        let data = with_colr(jp2, &payload);
        let mut doc = image_page(base, &data, &[]);
        let plain = saved(&doc);
        let report = run(&mut doc, &keeping(p.clone()), &Limits::default()).unwrap();
        let reason = report
            .kept
            .contains(&(Target::Object(ObjId::new(5, 0)), Reason::Jpx));
        assert_eq!(reason, kept, "{what}: {report:?}");
        assert_eq!(saved(&doc) == plain, kept, "{what}");
    }
}

/// T9: JPX with `SMaskInData` ≠ 0 — byte for byte with a reason; a JPX with `/ColorSpace` in the
/// dictionary — the space and `/Decode` as before; a JPX bomb (SIZ and `ihdr` dimensions
/// 60000×60000) — an error or 'kept', not a crash, the document byte for byte.
#[test]
fn jpx_kept_space_kept_and_bomb() {
    let jp2 = include_bytes!("../../ifpdf-image/tests/fixtures/prec3_cmyk.jp2");
    let mut p = plan(1.0);
    p.color.downsample = None;
    p.reencode_jpx = true;
    let base = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /Filter /JPXDecode";
    // By a reference and as `1.0` too, as the renderer reads it.
    for value in ["1", "6 0 R", "1.0"] {
        let one = (6, b"1".to_vec());
        let mut doc = image_page(&format!("{base} /SMaskInData {value}"), jp2, &[one]);
        let plain = saved(&doc);
        let report = run(&mut doc, &keeping(p.clone()), &Limits::default()).unwrap();
        assert_eq!(saved(&doc), plain, "{value}");
        assert!(
            report
                .kept
                .contains(&(Target::Object(ObjId::new(5, 0)), Reason::SMaskInData)),
            "{value}: {report:?}"
        );
    }
    let mut doc = image_page(
        &format!("{base} /ColorSpace /DeviceCMYK /Decode [1 0 1 0 1 0 1 0]"),
        jp2,
        &[],
    );
    let before = dict(&doc, 5).unwrap();
    run(&mut doc, &p, &Limits::default()).unwrap();
    let after = dict(&doc, 5).unwrap();
    assert_eq!(after.get(b"ColorSpace"), before.get(b"ColorSpace"));
    assert_eq!(after.get(b"Decode"), before.get(b"Decode"));
    let mut bomb = jp2.to_vec();
    let huge = 60_000u32.to_be_bytes();
    let ihdr = bomb.windows(4).position(|w| w == b"ihdr").unwrap() + 4;
    bomb[ihdr..ihdr + 4].copy_from_slice(&huge);
    bomb[ihdr + 4..ihdr + 8].copy_from_slice(&huge);
    let siz = bomb.windows(2).position(|w| w == [0xff, 0x51]).unwrap() + 6;
    bomb[siz..siz + 4].copy_from_slice(&huge);
    bomb[siz + 4..siz + 8].copy_from_slice(&huge);
    let mut doc = image_page(base, &bomb, &[]);
    let plain = saved(&doc);
    match run(&mut doc, &keeping(p.clone()), &Limits::default()) {
        Ok(report) => assert!(!report.kept.is_empty(), "{report:?}"),
        Err(e) => assert_eq!(e.code, ifpdf_downsample::codes::LIMIT),
    }
    assert_eq!(saved(&doc), plain);
}

/// A gray image of 300 × 300: 216 ppi at 100 pt.
const G300: &str = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8";
/// The names of the images 5 to 8.
const NAMES: &str = "<< /XObject << /A 5 0 R /M 6 0 R /B 7 0 R /D 8 0 R >> >>";
const A100: &str = "q 100 0 0 100 0 0 cm /A Do Q";

/// The image `n` with the entries `more`.
fn image(n: u32, more: &str) -> (u32, Vec<u8>) {
    (n, stream(&format!("{G300} {more}"), &gray(300, 300)))
}

/// The image `n` with a wrong Flate checksum.
fn damaged(n: u32, more: &str) -> (u32, Vec<u8>) {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(&gray(300, 300)).unwrap();
    let mut bad = z.finish().unwrap();
    *bad.last_mut().unwrap() ^= 0xff;
    let dict = format!("{G300} {more} /Filter /FlateDecode");
    (n, stream(&dict, &bad))
}

fn object(n: u32) -> Target {
    Target::Object(ObjId::new(n, 0))
}

fn inline(n: u32, offset: usize) -> Target {
    Target::Inline {
        stream: ObjId::new(n, 0),
        offset: offset as u64,
    }
}

/// The options with a list of these.
fn only(targets: &[Target]) -> RunOptions {
    let mut list = Selection::default();
    for target in targets {
        match *target {
            Target::Object(id) => list.add_object(id),
            Target::Inline { stream, offset } => {
                let at = ifpdf_content::Pos {
                    stream: ifpdf_content::StreamRef::Object(stream),
                    offset,
                };
                list.add_operator(ifpdf_content::Span { from: at, to: at });
            }
        }
    }
    let mut options = RunOptions::default();
    options.only = Some(list);
    options
}

/// The dictionary and the stored bytes of the streams among the first objects.
fn streams(doc: &Document) -> BTreeMap<u32, (Dict, Vec<u8>)> {
    (1..40)
        .filter_map(|n| match &doc.get(ObjId::new(n, 0)).ok()??.body {
            Body::Stream(s) => {
                let bytes = s.data.bytes().as_ref()[s.data.range()].to_vec();
                Some((n, (s.dict.clone(), bytes)))
            }
            Body::Object(_) => None,
        })
        .collect()
}

/// A run over a list. `Changed` stands at exactly the items whose bytes changed; what is freed is
/// no item.
fn choose(doc: &mut Document, plan: &ImagePlan, targets: &[Target]) -> RunReport {
    let before = streams(doc);
    let run = run_with(doc, plan, &only(targets), &Limits::default()).unwrap();
    let after = streams(doc);
    let changed: BTreeSet<u32> = before
        .keys()
        .copied()
        .filter(|n| after.get(n).is_some_and(|now| Some(now) != before.get(n)))
        .collect();
    let said: BTreeSet<u32> = run
        .items
        .iter()
        .filter(|item| item.outcome == Outcome::Changed)
        .map(|item| match item.target {
            Target::Object(id) | Target::Inline { stream: id, .. } => id.num,
        })
        .collect();
    assert_eq!(changed, said, "{run:?}");
    run
}

/// The items of a run by the number of their object or stream.
fn outcomes(run: &RunReport) -> Vec<(u32, Outcome)> {
    run.items
        .iter()
        .map(|item| match item.target {
            Target::Object(id) | Target::Inline { stream: id, .. } => {
                (id.num, item.outcome.clone())
            }
        })
        .collect()
}

fn shared(n: u32) -> Outcome {
    Outcome::Shared(ObjId::new(n, 0))
}

/// Image 5 and the second of two inline images change. Of the rest nothing is read: neither the
/// damaged 7, nor the mask 8 of 6, whose `/Matte` would give a note.
#[test]
fn changes_the_named_alone() {
    let data = gray(300, 300);
    let keys = "/W 300 /H 300 /CS /G /BPC 8";
    let head = format!(
        "{A100} q 100 0 0 100 200 0 cm /M Do Q q 100 0 0 100 400 0 cm /B Do Q q 100 0 0 100 0 200 cm\n"
    );
    let mut content = inline_content(&head, keys, &data, "\nQ q 100 0 0 100 0 400 cm\n");
    let second = content.len();
    content.extend(inline_content("", keys, &data, "\nQ\n"));
    let extra = [
        image(5, ""),
        image(6, "/SMask 8 0 R"),
        damaged(7, ""),
        image(8, "/Matte 1"),
    ];
    let mut doc = page_bytes(&content, NAMES, &extra);
    let run = choose(&mut doc, &plan(72.0), &[object(5), inline(4, second)]);
    assert_eq!(outcomes(&run), [5, 4].map(|n| (n, Outcome::Changed)));
    let after = decoded(&doc, 4);
    assert_eq!(after[..second], content[..second]);
    assert!(after.ends_with(b"\nQ\n"));
    let report = &run.report;
    let gray = ClassReport {
        downsampled: 2,
        ..ClassReport::default()
    };
    assert_eq!(
        (&report.gray, &report.color, &report.mono, report.inline),
        (&gray, &ClassReport::default(), &ClassReport::default(), 1)
    );
    assert_eq!(
        (report.kept.len(), report.notes.len()),
        (0, 0),
        "{report:?}"
    );
}

/// Mono images too, the class of a `/Mask` stream.
fn all_classes() -> ImagePlan {
    let mut p = plan(72.0);
    p.mono.downsample = Some(MonoDownsample {
        target: 72.0,
        threshold: 1.5,
    });
    p
}

/// A mask is decided with its images, and left when something that is not named uses it too; the
/// rest changes, without an error.
#[test]
fn a_mask_goes_with_all_its_images() {
    let soft = |more: &str| {
        vec![
            image(5, "/SMask 6 0 R"),
            image(6, ""),
            image(7, more),
            (9, b"/Image".to_vec()),
        ]
    };
    let by_reference = {
        let dict = G300.replace("/Subtype /Image", "/Subtype 9 0 R /SMask 6 0 R");
        let mut objects = soft("");
        objects[2] = (7, stream(&dict, &gray(300, 300)));
        objects
    };
    let stencil = {
        let mask = "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ImageMask true /BitsPerComponent 1";
        vec![
            image(5, "/Mask 6 0 R"),
            (6, stream(mask, &[0x55; 38 * 300])),
            image(7, "/Mask 6 0 R"),
        ]
    };
    let own = format!("{A100} q 100 0 0 100 200 0 cm /M Do Q");
    let pair = soft("/SMask 6 0 R");
    let changed = Outcome::Changed;
    for (content, objects, named, expected) in [
        // (a)
        (
            AB,
            &pair,
            &[5][..],
            vec![(5, changed.clone()), (6, shared(7))],
        ),
        (
            A100,
            &pair,
            &[5],
            vec![(5, changed.clone()), (6, shared(7))],
        ),
        (
            A100,
            &by_reference,
            &[5],
            vec![(5, changed.clone()), (6, shared(7))],
        ),
        (
            AB,
            &stencil,
            &[5],
            vec![(5, changed.clone()), (6, shared(7))],
        ),
        // (b)
        (
            AB,
            &pair,
            &[5, 7],
            [5, 6, 7].map(|n| (n, changed.clone())).to_vec(),
        ),
        // (c)
        (
            AB,
            &pair,
            &[5, 6],
            vec![(5, changed.clone()), (6, shared(7))],
        ),
        // (d)
        (AB, &pair, &[6], vec![(6, shared(5))]),
        // (e)
        (
            &own,
            &soft(""),
            &[5],
            vec![(5, changed.clone()), (6, shared(6))],
        ),
    ] {
        let mut doc = page(content, NAMES, objects);
        let targets: Vec<Target> = named.iter().map(|n| object(*n)).collect();
        let run = choose(&mut doc, &all_classes(), &targets);
        assert_eq!(outcomes(&run), expected, "{content} {named:?}");
        // What is shared is counted nowhere.
        let count = expected.iter().filter(|(_, o)| *o == changed).count() as u64;
        let gray = ClassReport {
            downsampled: count,
            ..ClassReport::default()
        };
        let report = &run.report;
        assert_eq!(
            (&report.gray, &report.color, &report.mono),
            (&gray, &ClassReport::default(), &ClassReport::default()),
            "{content} {named:?}"
        );
        assert_eq!(report.kept, []);
    }
}

/// The image and its mask have one size (Table 143), so both change or both stay, also where a `Do`
/// draws the mask.
#[test]
fn a_matte_mask_keeps_the_size_of_its_images() {
    let objects = |seven: &str| {
        vec![
            image(5, "/SMask 6 0 R"),
            image(6, "/Matte [0]"),
            image(7, seven),
            image(8, "/Mask 5 0 R"),
        ]
    };
    let run = |content: &str, objects: &[(u32, Vec<u8>)], named: &[u32], plan: &ImagePlan| {
        // The image 8 is there in (g) alone.
        let mut doc = page(content, NAMES, objects);
        let targets: Vec<Target> = named.iter().map(|n| object(*n)).collect();
        let run = choose(&mut doc, plan, &targets);
        (doc, run)
    };
    let pair = objects("/SMask 6 0 R");
    // (f)
    let (_, found) = run(AB, &pair[..3], &[5], &all_classes());
    assert_eq!(outcomes(&found), [(5, shared(7)), (6, shared(7))]);
    assert_eq!(found.report, ifpdf_downsample::Report::default());
    // (g)
    let (_, found) = run(AB, &pair, &[5, 7], &all_classes());
    assert_eq!(outcomes(&found), [5, 6, 7].map(|n| (n, shared(8))));
    assert_eq!(found.report, ifpdf_downsample::Report::default());
    // (h)
    let content = format!("{A100} q 50 0 0 50 200 0 cm /M Do Q");
    let (doc, found) = run(&content, &objects("")[..3], &[5, 6], &all_classes());
    assert_eq!(outcomes(&found), [5, 6].map(|n| (n, Outcome::Changed)));
    for n in [5, 6] {
        assert_eq!(int(&dict(&doc, n).unwrap(), b"Width"), Some(100), "{n}");
    }
    // (i)
    let content = format!("{A100} q 50 0 0 50 200 0 cm /B Do Q q 100 0 0 100 400 0 cm /M Do Q");
    let (_, found) = run(&content, &pair[..3], &[5, 6, 7], &keeping(all_classes()));
    let left = Outcome::Left(Reason::Matte);
    assert_eq!(outcomes(&found), [5, 6, 7].map(|n| (n, left.clone())));
}

/// What stays says why.
#[test]
fn each_item_has_its_outcome() {
    let left = Outcome::Left;
    let same = Outcome::Unchanged;
    // Below the threshold: 216 ppi under a target of 300; the mask 6 has an unnamed user too.
    for matte in ["", "/Matte [0]"] {
        let objects = [
            image(5, "/SMask 6 0 R"),
            image(6, matte),
            image(7, "/SMask 6 0 R"),
        ];
        let mut doc = page(AB, NAMES, &objects);
        let run = choose(&mut doc, &plan(300.0), &[object(5)]);
        assert_eq!(outcomes(&run), [(5, same.clone()), (6, same.clone())]);
    }
    let mut doc = page(A100, NAMES, &[image(5, ""), image(7, "")]);
    let run = choose(&mut doc, &plan(300.0), &[object(5), object(7)]);
    assert_eq!(
        outcomes(&run),
        [(5, same.clone()), (7, Outcome::NotPainted)]
    );
    assert_eq!(run.items[1].pages, [0; 0]);

    // In the plan's `skip`: 5 is drawn, 7 is not, 6 is the mask of 8, which is not named.
    let objects = [
        image(5, ""),
        image(6, ""),
        image(7, ""),
        image(8, "/SMask 6 0 R"),
    ];
    let content = format!("{A100} q 100 0 0 100 200 0 cm /D Do Q");
    let mut doc = page(&content, NAMES, &objects);
    let mut p = plan(72.0);
    p.skip = [5, 6, 7].map(|n| ObjId::new(n, 0)).into();
    let run = choose(&mut doc, &p, &[5, 6, 7].map(object));
    let skip = left(Reason::Skip);
    assert_eq!(outcomes(&run), [5, 6, 7].map(|n| (n, skip.clone())));
    // The report says the same of what is drawn, and counts only 7.
    let kept = [5, 6].map(|n| (object(n), Reason::Skip));
    assert_eq!(run.report.kept, kept);
    let gray = ClassReport {
        unpainted: 1,
        ..ClassReport::default()
    };
    assert_eq!(run.report.gray, gray);

    // A `/Matte` mask follows its image: a damaged one, and one that no page draws.
    let mask = image(6, "/Matte [0]");
    let mut doc = page(A100, NAMES, &[damaged(5, "/SMask 6 0 R"), mask.clone()]);
    let run = choose(&mut doc, &keeping(plan(72.0)), &[object(5)]);
    let found = outcomes(&run);
    assert!(
        matches!(&found[..], [(5, Outcome::Left(Reason::Damaged(_))), (6, o)] if *o == left(Reason::Matte)),
        "{found:?}"
    );
    let content = "q 100 0 0 100 0 0 cm /M Do Q";
    let mut doc = page(content, NAMES, &[image(5, "/SMask 6 0 R"), mask]);
    let run = choose(&mut doc, &plan(72.0), &[object(5), object(6)]);
    let expected = [(5, Outcome::NotPainted), (6, left(Reason::Matte))];
    assert_eq!(outcomes(&run), expected);

    // A mask without `/Matte` that a `Do` draws too is decided twice; the outcome is what was
    // written, which `choose` asserts.
    let objects = [image(5, "/SMask 6 0 R"), image(6, "")];
    let wide = format!("{A100} q 300 0 0 300 200 0 cm /M Do Q");
    let mut doc = page(&wide, NAMES, &objects);
    choose(&mut doc, &plan(72.0), &[object(5), object(6)]);
    let own = format!("{A100} q 100 0 0 100 200 0 cm /M Do Q");
    let mut doc = page(&own, NAMES, &objects);
    let mut p = plan(72.0);
    p.skip = [ObjId::new(5, 0)].into();
    choose(&mut doc, &p, &[object(5), object(6)]);
}

/// A layer that is off, on the image itself and on the form that has an image and an inline image.
///
#[test]
fn hidden_items_say_so() {
    let form = inline_content(
        "q 100 0 0 100 0 0 cm /A Do Q q 100 0 0 100 0 200 cm\n",
        "/W 300 /H 300 /CS /G /BPC 8",
        &gray(300, 300),
        "\nQ",
    );
    let at = form.windows(2).position(|w| w == b"BI").unwrap();
    let dict =
        format!("/Type /XObject /Subtype /Form /BBox [0 0 612 792] /OC 9 0 R /Resources {NAMES}");
    let objs = [
        (
            1,
            b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [9 0 R] /D << /OFF [9 0 R] >> >> >>".to_vec(),
        ),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /XObject << /B 7 0 R /F 10 0 R >> >> >>".to_vec(),
        ),
        (4, stream("", b"q 100 0 0 100 0 0 cm /B Do Q /F Do")),
        image(5, ""),
        image(7, "/OC 9 0 R"),
        (9, b"<< /Type /OCG /Name (L) >>".to_vec()),
        (10, stream(&dict, &form)),
    ];
    let mut doc = Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap();
    let run = choose(
        &mut doc,
        &plan(72.0),
        &[object(5), object(7), inline(10, at)],
    );
    let hidden = Outcome::Left(Reason::HiddenLayer);
    assert_eq!(outcomes(&run), [5, 7, 10].map(|n| (n, hidden.clone())));
}

/// The run draws an inline image without `EI` at the end of the stream, though the scanner of
/// operators finds no image there: it is an item like another. One whose `EI` is glued to the
/// next operator the scanner gives, and it is changed.
#[test]
fn an_inline_image_the_scanner_does_not_give() {
    let head = "q 100 0 0 100 0 0 cm\n";
    let glued = inline_content(head, "/W 300 /H 300 /CS /G /BPC 8", &gray(300, 300), "Q");
    let target = inline(4, head.len());
    let content = glued.strip_suffix(b"\nEIQ").expect("the end of the image");
    let mut doc = page_bytes(content, "<< >>", &[]);
    let run = choose(&mut doc, &plan(300.0), &[target]);
    assert_eq!(outcomes(&run), [(4, Outcome::Unchanged)]);
    let run = choose(&mut doc, &keeping(plan(72.0)), &[target]);
    let found = &run.items[0].outcome;
    assert!(
        matches!(found, Outcome::Left(Reason::Damaged(_))),
        "{found:?}"
    );
    let mut doc = page_bytes(&glued, "<< >>", &[]);
    let run = choose(&mut doc, &keeping(plan(72.0)), &[target]);
    assert_eq!(outcomes(&run), [(4, Outcome::Changed)]);
}

/// A bad item is an error with the item as its place, before anything is changed; an empty list
/// changes nothing and frees nothing.
#[test]
fn a_bad_item_and_an_empty_list_change_nothing() {
    let mut extra = parms_and_orphan().to_vec();
    extra.push((
        8,
        stream("/Type /XObject /Subtype /Form /BBox [0 0 9 9]", b"q Q"),
    ));
    extra.push((
        9,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ));
    let mut doc = page(A100, NAMES, &extra);
    let plain = saved(&doc);
    let at = A100.find("/A Do").unwrap();
    for bad in [object(99), object(8), object(9), inline(4, at)] {
        let options = only(&[object(5), bad]);
        let error = run_with(&mut doc, &plan(72.0), &options, &Limits::default()).unwrap_err();
        assert_eq!(
            (error.code, &error.places[..]),
            (
                ifpdf_downsample::codes::IMAGE_PLAN,
                &[Place::Image(bad)][..]
            ),
            "{error}"
        );
        assert_eq!(saved(&doc), plain, "{bad}");
    }
    let run = choose(&mut doc, &plan(72.0), &[]);
    assert_eq!(run.items, []);
    assert_eq!(saved(&doc), plain);
}

/// The pages that draw an item, each once: 5 is drawn twice on page 1, in a form on page 2, once
/// on page 3. Its mask has the same; with an unnamed 7 on page 4 also that one.
#[test]
fn items_have_their_pages() {
    let twice = format!("{A100} q 100 0 0 100 200 0 cm /A Do Q");
    let form = format!("/Type /XObject /Subtype /Form /BBox [0 0 612 792] /Resources {NAMES}");
    let mut objs = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        image(5, "/SMask 6 0 R"),
        image(6, ""),
        image(7, "/SMask 6 0 R"),
        (9, stream(&form, A100.as_bytes())),
    ];
    let contents = [&twice, "/F Do", A100, "q 100 0 0 100 0 0 cm /B Do Q"];
    let mut kids = String::new();
    for (n, content) in (20..).zip(contents) {
        kids += &format!("{} 0 R ", n + 10);
        objs.push((n, stream("", content.as_bytes())));
        // Image 7 is in the resources of page 4 alone.
        let names = if n == 23 {
            "/B 7 0 R"
        } else {
            "/A 5 0 R /F 9 0 R"
        };
        objs.push((
            n + 10,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {n} 0 R /Resources << /XObject << {names} >> >> >>").into_bytes(),
        ));
    }
    for (count, five, six) in [
        (3, vec![1, 2, 3], vec![1, 2, 3]),
        (4, vec![1, 2, 3], vec![1, 2, 3, 4]),
    ] {
        let kids: String = kids.split_inclusive("R ").take(count).collect();
        let tree = format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>");
        let mut objs = objs.clone();
        objs.push((2, tree.into_bytes()));
        if count == 3 {
            // The form names 7 too.
            objs[4] = (9, stream(&form.replace("/B 7 0 R", ""), A100.as_bytes()));
        }
        let mut doc = Document::open(Bytes::from(pdf(&objs)), &DocLimits::default()).unwrap();
        let run = choose(&mut doc, &plan(72.0), &[object(5)]);
        let pages: Vec<_> = run.items.iter().map(|item| item.pages.clone()).collect();
        assert_eq!(pages, [five, six], "{run:?}");
        let mask = if count == 3 {
            Outcome::Changed
        } else {
            shared(7)
        };
        assert_eq!(run.items[1].outcome, mask);
    }
}
