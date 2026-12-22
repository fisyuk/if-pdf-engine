//! Page transfer (brief S1-35, A2 'render'): the own render of a page copied by `Transfer::pages`
//! against the render of the source. The page-as-form plate tests moved to Edit with the transfer
//! of pages as forms (S1-211).
mod common;

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::testing::flat;
use ifpdf_model::{Document, Limits, SaveOptions, Transfer, Version};
use ifpdf_render::Error;

fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// File: catalog 1 (`catalog`), tree 2, page 3 (`page`), bodies `extra`.
fn pdf(catalog: &str, page: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let cat = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let pg = format!("<< /Type /Page /Parent 2 0 R {page} >>");
    let mut objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, cat.as_bytes()),
        (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, 0, pg.as_bytes()),
    ];
    objects.extend(extra.iter().map(|(n, b)| (*n, 0, b.as_slice())));
    flat("1.7", &objects)
}

fn values(samples: &gsref::Samples) -> Vec<u32> {
    match samples {
        gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
        gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
    }
}

/// A plate difference: the number of samples and the largest difference; the window `width` ×
/// height on the left.
fn differ(a: &gsref::Rendered, b: &gsref::Rendered) -> (usize, u32) {
    assert_eq!(a.height, b.height, "raster height");
    let by_name = |r: &gsref::Rendered| -> BTreeMap<Vec<u8>, Vec<u32>> {
        r.plates
            .iter()
            .map(|p| (p.name.clone(), values(&p.ink)))
            .collect()
    };
    let (pa, pb) = (by_name(a), by_name(b));
    let names: BTreeSet<&Vec<u8>> = pa.keys().chain(pb.keys()).collect();
    let (mut count, mut most) = (0, 0);
    let width = a.width.min(b.width) as usize;
    for name in names {
        let empty = Vec::new();
        let (va, vb) = (
            pa.get(name).unwrap_or(&empty),
            pb.get(name).unwrap_or(&empty),
        );
        for row in 0..a.height as usize {
            for col in 0..width {
                let x = va.get(row * a.width as usize + col).copied().unwrap_or(0);
                let y = vb.get(row * b.width as usize + col).copied().unwrap_or(0);
                if x != y {
                    count += 1;
                    most = most.max(x.abs_diff(y));
                }
            }
        }
    }
    (count, most)
}

const VIEW: &str = "/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Resources << >>";

/// Page 1 of the source copied by `Transfer::pages` (brief S1-35) into a new document.
fn page_copy(src: &[u8]) -> Vec<u8> {
    let source = common::open(src);
    let mut target = Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap();
    Transfer::new(&source)
        .pages(&mut target, &[1], 1)
        .expect("transfer of the page");
    target.save(&SaveOptions::default()).unwrap().bytes.to_vec()
}

/// The own render of page 1 at 36 ppi, printable annotations (as the S1-35 stand, A6).
fn own36(bytes: &[u8]) -> Result<gsref::Rendered, Error> {
    let doc = common::open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let mut options = common::gs_options(36);
    options.annotations = true;
    ifpdf_render::render(&doc, &page, &options).map(|r| common::to_gsref(&r.plates))
}

/// Brief S1-35, A2 'render' (decision 15): the plates of the own render of the copied page `pages`
/// are equal to the plates of the source: a printable `Link` without an appearance with `/Border [0
/// 0 0]`, an appearance with states and `NoView`. A widget without `/AP` (its own `/FT /Tx`,
/// without `/V` and `/Parent`, `/DA` in `/AcroForm`) is not transferred by the engine (S1-63): its
/// part of the comparison is empty.
#[test]
fn page_copy_plates_equal_source() {
    let bytes = pdf(
        "/AcroForm << /Fields [5 0 R] /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv 11 0 R >> >> >>",
        "/MediaBox [0 0 100 80] /Contents 4 0 R /Annots [5 0 R 6 0 R 7 0 R 8 0 R]",
        &[
            (4, stream("", b"0 1 0 0 k 0 0 60 60 re f")),
            (
                5,
                b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [10 50 50 70] /F 4 >>"
                    .to_vec(),
            ),
            (
                6,
                b"<< /Type /Annot /Subtype /Link /Rect [60 10 90 30] /F 4 /Border [0 0 0] >>"
                    .to_vec(),
            ),
            (
                7,
                b"<< /Type /Annot /Subtype /Square /Rect [20 20 60 40] /F 4 /AS /On /AP << /N << /On 9 0 R /Off 10 0 R >> >> >>"
                    .to_vec(),
            ),
            (
                8,
                b"<< /Type /Annot /Subtype /Square /Rect [50 40 90 60] /F 36 /AP << /N 12 0 R >> >>"
                    .to_vec(),
            ),
            (9, stream(VIEW, b"0 0 1 0 k 0 0 40 20 re f")),
            (10, stream(VIEW, b"1 0 0 0 k 0 0 40 20 re f")),
            (
                11,
                b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
            ),
            (12, stream(VIEW, b"0 0 0 1 k 0 0 40 20 re f")),
        ],
    );
    let copy = page_copy(&bytes);
    let (source, out) = (own36(&bytes).unwrap(), own36(&copy).unwrap());
    assert_eq!((source.width, source.height), (out.width, out.height));
    let names = |r: &gsref::Rendered| r.plates.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&source), names(&out));
    assert_eq!(differ(&source, &out), (0, 0));
    // The appearance of the state `/On` is drawn (yellow), not `/Off` (cyan is empty); `NoView`
    // with `Print` is printed (ISO 32000-1, table 165): the black one.
    let ink = |r: &gsref::Rendered, name: &[u8]| {
        r.plates
            .iter()
            .find(|p| p.name == name)
            .map(|p| values(&p.ink).into_iter().filter(|&v| v != 0).count())
            .unwrap_or(0)
    };
    assert!(ink(&source, b"Yellow") > 0 && ink(&source, b"Cyan") == 0);
    assert!(ink(&source, b"Black") > 0);
}

/// Brief S1-35, A2 'render' (decision 15, class 'same failure'): a printable `Link` without an
/// appearance with a `/Border` of six items (`annotation_synth`; a solid border is drawn since
/// S1-109 P2, the underline border of this vehicle before S1-280 P3 M5 since). Since S1-263 P5-7
/// the kind is left out with a `render.unmodelled` record, no longer refused: the copy draws as the
/// source, both with that record.
#[test]
fn page_copy_left_out_as_source() {
    let bytes = pdf(
        "",
        "/MediaBox [0 0 100 80] /Contents 4 0 R /Annots [5 0 R]",
        &[
            (4, stream("", b"0 1 0 0 k 0 0 60 60 re f")),
            (
                5,
                b"<< /Type /Annot /Subtype /Link /Rect [60 10 90 30] /F 4 /Border [0 0 1 [3] 0 0] >>"
                    .to_vec(),
            ),
        ],
    );
    let copy = page_copy(&bytes);
    let own = |bytes: &[u8]| {
        let doc = common::open(bytes);
        let page = doc.page(1).unwrap().unwrap();
        let mut options = common::gs_options(36);
        options.annotations = true;
        let rendered = ifpdf_render::render(&doc, &page, &options).expect("the page draws");
        let records: Vec<_> = (rendered.omitted.list.iter())
            .map(|o| (o.reason, o.whole, o.code, o.text.clone()))
            .collect();
        (common::to_gsref(&rendered.plates), records)
    };
    let (source, source_records) = own(&bytes);
    let (out, out_records) = own(&copy);
    assert!(
        (source_records.iter())
            .any(|r| (r.0, r.1, r.2) == ("annotation_appearance", true, "render.unmodelled")),
        "{source_records:?}"
    );
    assert_eq!(source_records, out_records);
    assert_eq!((source.width, source.height), (out.width, out.height));
    assert_eq!(differ(&source, &out), (0, 0));
}
