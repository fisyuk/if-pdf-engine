//! The preview through the store of kept page parts: `preview_max_k` takes the store from
//! `PreviewOptions::render` and gives the fresh preview.

#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use common::{PSO, Pdf, stream};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_preview::{PreviewOptions, preview_max_k, preview_plates_max_k};
use ifpdf_render::{KeptDocument, Options, render};

#[test]
fn preview_through_kept() {
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "/P cs 0.2 0.4 0.6 0.1 scn 0 0 36 36 re f q 36 0 0 36 36 36 cm /Im Do Q",
    );
    pdf.resources = "/ColorSpace << /P [/ICCBased 5 0 R] >> /XObject << /Im 6 0 R >>".into();
    let samples: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(37)).collect();
    pdf.objects = vec![
        stream("/N 4", PSO),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace [/ICCBased 5 0 R] \
             /BitsPerComponent 8",
            &samples,
        ),
    ];
    let doc = Arc::new(Document::open(Bytes::from(pdf.bytes()), &Limits::default()).unwrap());
    let page = doc.page(1).unwrap().unwrap();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    for (k, ppi) in [72, 150].into_iter().enumerate() {
        let mut options = PreviewOptions {
            render: Options::new(ppi),
            ..PreviewOptions::default()
        };
        let fresh = preview_max_k(&doc, &page, &options, 4);
        options.render.kept = Some(kept.clone());
        let served = preview_max_k(&doc, &page, &options, 4);
        assert_eq!(format!("{served:?}"), format!("{fresh:?}"), "{ppi} ppi");
        assert!(fresh.is_ok());
        // The answer of the plates is the render's.
        let plates = preview_plates_max_k(&doc, &page, &options, 4).unwrap();
        let rendered = render(&doc, &page, &Options::new(ppi)).unwrap();
        assert!(rendered.output_dependence.plates);
        assert_eq!(plates.output_dependence, rendered.output_dependence);
        if k > 0 {
            assert!(kept.stats().hits > 0, "{:?}", kept.stats());
        }
    }
}

/// The preview's output link is a store entry. The page has DeviceCMYK fills only, so the
/// render keeps no link and no image record: the one entry is the preview's link, built at 72
/// ppi and served at 150.
#[test]
fn preview_link_kept() {
    let pdf = Pdf::new(
        "0 0 72 72",
        "0.2 0.4 0.6 0.1 k 0 0 36 36 re f 0 0.7 0.1 0.3 k 30 30 40 40 re f",
    );
    let doc = Arc::new(Document::open(Bytes::from(pdf.bytes()), &Limits::default()).unwrap());
    let page = doc.page(1).unwrap().unwrap();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    for (k, ppi) in [72, 150].into_iter().enumerate() {
        let mut options = PreviewOptions {
            render: Options::new(ppi),
            ..PreviewOptions::default()
        };
        let fresh = preview_max_k(&doc, &page, &options, 4);
        options.render.kept = Some(kept.clone());
        let served = preview_max_k(&doc, &page, &options, 4);
        assert_eq!(format!("{served:?}"), format!("{fresh:?}"), "{ppi} ppi");
        assert!(fresh.is_ok());
        let stats = kept.stats();
        let links = stats.items - stats.pages - stats.census;
        assert_eq!(links, 1, "{ppi} ppi: {stats:?}");
        if k > 0 {
            assert!(stats.hits >= 1, "{stats:?}");
        }
    }
}
