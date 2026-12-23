//! The PDF/A claim: reading and removal.
mod common;

use ifpdf_conform::{Date, Edit, Options, RuleSet, Verdict};
use ifpdf_cos::filter::Work;
use ifpdf_model::{Body, Bytes, Document, Limits, Object};
use ifpdf_pdfa::{A1B, A2B, PDFAID, SET, check};

fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &Limits::default()).expect("the synthetic opens")
}

/// The decompressed `/Metadata` packet of the catalog.
fn packet_of(doc: &Document) -> Vec<u8> {
    let Some(Object::Ref(id)) = doc.catalog().get(b"Metadata") else {
        panic!("no /Metadata");
    };
    let parsed = doc.get(*id).expect("is readable").expect("exists");
    let Body::Stream(stream) = &parsed.body else {
        panic!("/Metadata is not a stream");
    };
    let mut bytes = Vec::new();
    doc.decode(stream, 1 << 20, &mut Work::new(1 << 20), |block| {
        bytes.extend_from_slice(block)
    })
    .expect("decompresses");
    bytes
}

/// A packet without the bytes `whole` of the `pdfaid` properties — by the input model.
fn without_pdfaid(packet: &[u8]) -> Vec<u8> {
    let model = ifpdf_xmp::parse(packet).expect("the packet parses");
    let mut wholes: Vec<_> = model
        .properties()
        .iter()
        .filter(|property| property.uri == PDFAID)
        .map(|property| property.whole.clone())
        .collect();
    assert!(!wholes.is_empty(), "the input has pdfaid");
    wholes.sort_by_key(|whole| whole.start);
    let mut out = Vec::new();
    let mut at = 0;
    for whole in wholes {
        out.extend_from_slice(&packet[at..whole.start]);
        at = whole.end;
    }
    out.extend_from_slice(&packet[at..]);
    out
}

#[test]
fn drop_claim_removes_only_pdfaid_bytes_and_check_sees_no_claim() {
    for (description, part) in [
        (common::claim_elements("2", "B"), &A2B),
        (common::claim_attributes("1", "B"), &A1B),
    ] {
        let input = common::packet(&description);
        let mut doc = open(common::minimal(Some(&input)));
        let report = check(&doc, &Options::default()).expect("check");
        assert_eq!(report.part, Some(part), "the claim is readable");
        let claim = report.claims.first().expect("claim").clone();

        doc.batch(|batch| SET.drop_claim(batch, &claim).map_err(|e| panic!("{e}")))
            .expect("removal");
        assert_eq!(packet_of(&doc), without_pdfaid(&input));
        let after = check(&doc, &Options::default()).expect("check");
        assert_eq!(after.verdict, Verdict::NotClaimed);
        assert!(after.claims.is_empty());
    }
}

#[test]
fn maintain_does_not_touch_document() {
    let input = common::packet(&common::claim_elements("2", "B"));
    let mut doc = open(common::minimal(Some(&input)));
    let claim = check(&doc, &Options::default()).expect("check").claims[0].clone();
    let date = Date::parse_pdf(b"D:20260101000000Z").expect("date");
    for edit in [Edit::Content, Edit::MetadataOnly] {
        doc.batch(|batch| {
            SET.maintain(batch, &claim, edit, &date)
                .map_err(|e| panic!("{e}"))
        })
        .expect("maintenance");
    }
    assert_eq!(
        doc.store().changed().count(),
        0,
        "maintenance of PDF/A does not change the document"
    );
}
