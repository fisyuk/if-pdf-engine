//! Memory of the image step over pages, annotations and images that share what they name: it grows
//! with the file, and what multiplies is counted. A binary of its own: the counting allocator is
//! global.
#[path = "../../ifpdf-flatten/tests/counting/mod.rs"]
mod counting;

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::io::Write;

use counting::{asked, grows_as_a_sum, peak};
use flate2::{Compression, write::ZlibEncoder};
use ifpdf_content::edit::{OpTarget, Rewrite, Scope, each_operator};
use ifpdf_downsample::{
    ClassEncode, ClassRule, Downsample, Error, ImagePlan, Kind, Limits, MonoEncode, MonoRule,
    Reason, Recompress, Reencode, RunOptions, Selection, codes, run, run_with,
};
use ifpdf_model::{Bytes, Document, Limits as DocLimits, ObjId};

/// A PDF of the page dictionaries `pages`; the objects of `rest` have the numbers from 3.
fn file(pages: &[String], rest: &[Vec<u8>]) -> Document {
    file_within(pages, rest, &DocLimits::default())
}

fn file_within(pages: &[String], rest: &[Vec<u8>], limits: &DocLimits) -> Document {
    let first = 3 + rest.len();
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", first + i))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", pages.len()).into_bytes(),
    ];
    objects.extend_from_slice(rest);
    objects.extend(pages.iter().map(|page| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 600] {page} >>").into_bytes()
    }));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut table = String::from("0000000000 65535 f \n");
    for (number, body) in (1..).zip(&objects) {
        table += &format!("{:010} 00000 n \n", out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let (at, size) = (out.len(), objects.len() + 1);
    out.extend_from_slice(
        format!(
            "xref\n0 {size}\n{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n"
        )
        .as_bytes(),
    );
    Document::open(Bytes::from(out), limits).expect("opens")
}

fn stream(keys: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {keys} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

const IMAGE: &str = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /BitsPerComponent 8";

/// A gray image of 8 by 8.
fn image() -> Vec<u8> {
    stream(&format!("{IMAGE} /ColorSpace /DeviceGray"), &[7; 64])
}

/// Every image goes to 36 ppi; those of a page that was not read whole stay.
fn plan() -> ImagePlan {
    let rule = ClassRule {
        downsample: Some(Downsample {
            target: 36.0,
            threshold: 1.5,
            kind: Kind::Subsample,
        }),
        encode: ClassEncode::Flate,
        depth: None,
        recompress: Recompress::Off,
    };
    ImagePlan {
        color: rule.clone(),
        gray: rule,
        mono: MonoRule {
            downsample: None,
            encode: MonoEncode::Flate,
        },
        reencode_dct: Reencode::Off,
        reencode_jpx: false,
        skip: BTreeSet::new(),
        keep_unconverted: true,
    }
}

fn reachable(reachable: usize) -> Limits {
    Limits {
        reachable,
        ..Limits::default()
    }
}

fn refused<T: Debug>(result: Result<T, Error>, text: &str) {
    let error = result.expect_err("over the limit");
    assert_eq!(error.code, codes::LIMIT, "{error}");
    assert!(error.text.contains(text), "{error}");
}

/// Each new matrix of an image takes 8 of `Limits::reachable`. Catches: matrices without a bound; a
/// drawing with a known matrix charged; the hit taken for a page that was not read whole.
#[test]
fn drawings_are_charged() {
    let draw = |shear: &dyn Fn(usize) -> f64, count: usize, limits: &Limits| {
        let content: String = (0..count)
            .map(|i| format!("q 9 {:.7} 0 9 {i} 0 cm /I Do Q ", shear(i)))
            .collect();
        let page = "/Contents 3 0 R /Resources << /XObject << /I 4 0 R >> >>".to_owned();
        let mut doc = file(&[page], &[stream("", content.as_bytes()), image()]);
        run(&mut doc, &plan(), limits)
    };
    let shear = |i: usize| 1e-6 * i as f64;
    draw(&shear, 50, &reachable(400)).expect("at the limit");
    refused(draw(&shear, 51, &reachable(400)), "drawings of the images");
    draw(&|_| 0.0, 500, &reachable(400)).expect("one matrix");
}

/// In a run over a list each range of pages with an image takes 1 of `Limits::reachable`, beside the
/// 8 of its matrix. Catches: ranges without a bound; pages that follow each other not joined.
#[test]
fn ranges_of_pages_are_charged() {
    let names: String = (0..10).map(|i| format!("/I{i} {} 0 R ", 4 + i)).collect();
    let content: String = (0..10).map(|i| format!("/I{i} Do ")).collect();
    let mut rest = vec![stream("", content.as_bytes())];
    rest.extend(vec![image(); 10]);
    let draw = |step: usize, limit: usize| {
        let page = |i: usize| match i % step {
            0 => format!("/Contents 3 0 R /Resources << /XObject << {names} >> >>"),
            _ => String::new(),
        };
        let pages: Vec<String> = (0..10).map(page).collect();
        let mut list = Selection::default();
        for number in 4..14 {
            list.add_object(ObjId::new(number, 0));
        }
        let mut options = RunOptions::default();
        options.only = Some(list);
        run_with(
            &mut file(&pages, &rest),
            &plan(),
            &options,
            &reachable(limit),
        )
    };
    for (step, ranges) in [(1, 1), (2, 5)] {
        let sum = 10 * (8 + ranges);
        draw(step, sum).expect("at the limit");
        refused(draw(step, sum - 1), "drawings of the images");
    }
}

/// A colour space copied to write its names in full takes its size of `Limits::document`. Catches:
/// a copy without a charge.
#[test]
fn copied_spaces_are_charged() {
    let data = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
    let mut plan = plan();
    plan.reencode_jpx = true;
    let convert = |table: usize| {
        let page = "/Contents 3 0 R /Resources << /XObject << /I 4 0 R >> >>".to_owned();
        let keys =
            "/Type /XObject /Subtype /Image /Width 37 /Height 23 /Filter /JPXDecode /CS 6 0 R";
        let rest = [
            stream("", b"q 9 0 0 9 0 0 cm /I Do Q"),
            stream(
                &format!("{IMAGE} /ColorSpace /DeviceGray /SMask 5 0 R"),
                &[7; 64],
            ),
            stream(keys, data),
            format!("[/I /G 255 <{}>]", "00".repeat(table)).into_bytes(),
        ];
        let limits = Limits {
            document: 4_000,
            ..Limits::default()
        };
        run(&mut file(&[page], &rest), &plan, &limits)
    };
    convert(256).expect("a short table");
    refused(convert(5_000), "new document data");
}

/// Inline images of two streams whose new data goes alone but not together stay, and the report
/// says so. Catches: images told as changed though nothing was written.
#[test]
fn inline_images_over_the_limit_together_are_kept() {
    let mut data = "n ".repeat(10_000).into_bytes();
    data.extend_from_slice(b"q 9 0 0 9 0 0 cm BI /W 8 /H 8 /BPC 8 /CS /G ID ");
    data.extend_from_slice(&[7; 64]);
    data.extend_from_slice(b" EI Q ");
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&data).expect("written");
    let part = stream("/Filter /FlateDecode", &encoder.finish().expect("finished"));
    let limits = DocLimits {
        file_bytes: 30_000,
        ..DocLimits::default()
    };
    let inline = |pages: &[&str]| {
        let pages: Vec<String> = pages.iter().map(|page| (*page).to_owned()).collect();
        let mut doc = file_within(&pages, &[part.clone(), part.clone()], &limits);
        let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
        (report.inline, report.gray.downsampled, report.kept.len())
    };
    assert_eq!(inline(&["/Contents 3 0 R"]), (1, 1, 0));
    assert_eq!(inline(&["/Contents 3 0 R", "/Contents 4 0 R"]), (0, 0, 2));
}

/// One annotation named many times: its dictionary is not copied. Catches: the copies of the pass
/// over the annotations.
#[test]
fn annotations_are_not_copied() {
    grows_as_a_sum("one annotation", (300, 1_000), |count, size| {
        let keys: String = (0..size).map(|i| format!("/K{i} {i} ")).collect();
        let page = format!("/Annots [{}]", "3 0 R ".repeat(count));
        let annotation = format!("<< /Type /Annot /Subtype /Link /Rect [0 0 5 5] {keys} >>");
        let mut doc = file(&[page], &[annotation.into_bytes()]);
        asked(|| run(&mut doc, &plan(), &Limits::default()).expect("run")).1
    });
}

/// What pages share is walked once for the document: hidden annotations, and the resources and
/// annotations of pages that were not read whole. Catches: a walk again for each page; a count for
/// each walk.
#[test]
fn shared_objects_are_walked_once() {
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 5 5]", b"");
    let annotation =
        "<< /Type /Annot /Subtype /Square /Rect [0 0 5 5] /AP << /N 5 0 R >> /OC 6 0 R >>";
    let names: String = (0..50).map(|i| format!("/N{i} 10 0 R ")).collect();
    let rest = [
        format!("[{} {}]", "4 0 R ".repeat(1_000), annotation.repeat(10)).into_bytes(),
        annotation.as_bytes().to_vec(),
        form,
        b"<< /Type /OCMD /OCGs 7 0 R /P /AllOff >>".to_vec(),
        b"<< /Type /OCG /Name (on) >>".to_vec(),
        stream("", b"/I Do q Q q Q q Q"),
        format!("<< /XObject << /I 10 0 R {names} >> >>").into_bytes(),
        image(),
    ];
    let pages = vec!["/Annots 3 0 R /Contents 8 0 R /Resources 9 0 R".to_owned(); 40];
    let mut limits = reachable(700);
    let mut doc = file(&pages, &rest);
    run(&mut doc, &plan(), &limits).expect("hidden annotations");
    limits.content.operators = 4;
    let mut doc = file(&pages, &rest);
    let report = run(&mut doc, &plan(), &limits).expect("failed pages");
    let incomplete = |reason: &Reason| *reason == Reason::IncompleteRun;
    assert!(report.kept.iter().any(|(_, reason)| incomplete(reason)));
    let own = format!("/Contents 8 0 R /Resources << /XObject << /I 10 0 R {names} >> >>");
    let mut doc = file(&vec![own; 40], &rest);
    refused(run(&mut doc, &plan(), &limits), "resource walk");
}

/// A content stream with an inline image that shrinks, after `before`.
fn inline(before: &str) -> Vec<u8> {
    let mut content =
        format!("{before} q 9 0 0 9 0 0 cm BI /W 8 /H 8 /BPC 8 /CS /G ID ").into_bytes();
    content.extend_from_slice(&[7; 64]);
    content.extend_from_slice(b" EI Q ");
    stream("", &content)
}

/// Runs the document and tells how many inline images shrank.
fn shrunk(mut doc: Document) -> u64 {
    let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
    assert_eq!(report.gray.downsampled, report.inline, "{report:?}");
    report.inline
}

/// The operators beside an inline image that changes are read one by one, before the writing and
/// after it: beside what the edit of the stream alone takes, a run takes for them no more than
/// their text, 2 bytes for each. A list of them takes at least 16 bytes for each. The difference is
/// compared and not the ratio, which grows when the edit takes less. Catches: a list of them.
#[test]
fn operators_are_not_held() {
    let run = |count: usize| {
        let doc = || {
            let page = "/Contents 3 0 R".to_owned();
            file(&[page], &[inline(&"n ".repeat(count))])
        };
        let (edited, stream) = (doc(), OpTarget::Stream(ObjId::new(3, 0)));
        let mut rewrite = Rewrite::new();
        each_operator(&edited, stream, &mut |record| {
            if record.inline.is_some() {
                rewrite.replace(Scope::Object, record.span, b"n".to_vec());
            }
            true
        })
        .expect("reads");
        let (edit, alone) = peak(|| rewrite.prepare(&edited).expect("an edit"));
        assert!(!edit.is_empty());
        drop(edit);
        let doc = doc();
        let (images, whole) = peak(|| shrunk(doc));
        assert_eq!(images, 1);
        (alone, whole)
    };
    const MORE: usize = 100_000;
    let (one, two) = (run(MORE), run(2 * MORE));
    println!("operators: the edit alone and the run {one:?}, then {two:?}");
    let (alone, whole) = (two.0 - one.0, two.1 - one.1);
    assert!(
        whole.saturating_sub(alone) < 4 * MORE,
        "{alone} bytes of the edit, {whole} of the run"
    );
}

/// Images in many parts of one page change together, and the page is read for all of them at once.
/// Catches: the check of a part that takes the images of the others for changed by nobody; a reading
/// of the page for each part.
#[test]
fn parts_of_a_page_change_together() {
    grows_as_a_sum("parts of a page", (40, 4_000), |count, size| {
        let parts: String = (0..=count).map(|i| format!("{} 0 R ", 3 + i)).collect();
        let page = format!("/Contents [{parts}]");
        let mut content = vec![inline(""); count];
        content.push(stream("", "n ".repeat(size).as_bytes()));
        let doc = file(&[page], &content);
        let (images, bytes) = asked(|| shrunk(doc));
        assert_eq!(images, count as u64);
        bytes
    });
}

/// A part with a changed image that a later page reads too, beside a changed part of its own.
/// Catches: the check of the later page without the edits recorded under the first.
#[test]
fn a_shared_part_changes_with_the_part_of_a_later_page() {
    let pages = ["/Contents 3 0 R", "/Contents [3 0 R 4 0 R]"].map(str::to_owned);
    assert_eq!(shrunk(file(&pages, &[inline(""), inline("n")])), 2);
    // Two images in each part, `EIQ` after the first: the write puts a space there, which moves the
    // second image of its part and nothing in the next part.
    let glued = |before: &str| {
        let data = [7; 64].map(char::from).iter().collect::<String>();
        let image = format!("q 9 0 0 9 0 0 cm BI /W 8 /H 8 /BPC 8 /CS /G ID {data} EIQ ");
        inline(&format!("{before} {image}"))
    };
    assert_eq!(shrunk(file(&pages, &[glued(""), glued("n")])), 4);
}

/// Images that no page draws and that name one long array: it is not copied for each, by its
/// `/ColorSpace` and, in a run over a list, by its `/Subtype`. Catches: the copies of the decisions
/// and of the list.
#[test]
fn undrawn_images_do_not_copy_what_they_name() {
    let run = |count: usize, size: usize, listed: bool| {
        let keys = match listed {
            true => "/Type /XObject /Subtype 3 0 R /Width 8 /Height 8".to_owned(),
            false => format!("{IMAGE} /ColorSpace 3 0 R"),
        };
        let names: String = (0..count)
            .map(|i| format!("/I{i} {} 0 R ", 5 + i))
            .collect();
        let page = format!("/Resources << /XObject << /I 4 0 R {names} >> >>");
        let mut rest = vec![
            format!("[/DeviceN [{}] /DeviceGray]", "/A ".repeat(size)).into_bytes(),
            image(),
        ];
        rest.extend(vec![stream(&keys, &[7; 64]); count]);
        let mut doc = file(&[page], &rest);
        let mut list = Selection::default();
        list.add_object(ObjId::new(4, 0));
        let mut options = RunOptions::default();
        options.only = listed.then_some(list);
        asked(|| run_with(&mut doc, &plan(), &options, &Limits::default()).expect("run")).1
    };
    for listed in [false, true] {
        grows_as_a_sum("undrawn images", (300, 1_000), |count, size| {
            run(count, size, listed)
        });
    }
}
