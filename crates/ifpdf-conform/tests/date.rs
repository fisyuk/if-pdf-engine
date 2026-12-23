//! Dates.
use ifpdf_conform::date::{CODE, Date, after_data};
use ifpdf_cos::testing::{document, page, paint, stream_object};
use ifpdf_model::{Bytes, Dict, Document, Limits, Name, Object, Put};

fn pdf(text: &str) -> Date {
    Date::parse_pdf(text.as_bytes()).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn xmp(text: &str) -> Date {
    Date::parse_xmp(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

#[test]
fn example_2_of_15930_7_6_10_2() {
    // ISO 15930-7:2010 §6.10.2, example 2: the `/Info` dates equal the XMP properties.
    assert!(pdf("D:20040402").same(&xmp("2004-04-02")));
    assert!(pdf("D:20040408091132-05'00'").same(&xmp("2004-04-08T14:11:32Z")));
    assert!(!pdf("D:20040408091132-05'00'").same(&xmp("2004-04-08T09:11:32Z")));
}

#[test]
fn one_moment_in_two_zones() {
    assert!(xmp("2020-01-01T23:30:00-01:00").same(&xmp("2020-01-02T01:30:00+01:00")));
    assert!(pdf("D:20200102003000+01'00'").same(&pdf("D:20200101233000Z")));
    assert!(!xmp("2020-01-01T23:30:00-01:00").same(&xmp("2020-01-01T23:30:00+01:00")));
}

#[test]
fn zone_at_one_side_only_compares_components() {
    // Time zone unknown (ISO 16684-1 §8.2.1.2; PDF Reference 1.6 §3.8.3): no offset.
    assert!(pdf("D:20200101120000").same(&xmp("2020-01-01T12:00:00+05:00")));
    assert!(xmp("2020-01-01T12:00:00").same(&pdf("D:20200101120000-03'00'")));
    assert!(!pdf("D:20200101120000").same(&xmp("2020-01-01T07:00:00Z")));
}

#[test]
fn fractions_at_one_side_only_are_ignored() {
    assert!(xmp("2020-01-01T12:00:00.25Z").same(&pdf("D:20200101120000Z")));
    assert!(xmp("2020-01-01T12:00:00.25Z").same(&xmp("2020-01-01T12:00:00.250Z")));
    assert!(!xmp("2020-01-01T12:00:00.25Z").same(&xmp("2020-01-01T12:00:00.5Z")));
}

#[test]
fn pdf_forms() {
    let full = Date::new(2020, 3, 4, 5, 6, 7, Some(60)).unwrap();
    for text in [
        "D:20200304050607+01'00'",
        "D:20200304050607+01'00",
        "D:20200304050607+01'",
        "D:20200304050607+01",
        "20200304050607+01'00'",
    ] {
        assert_eq!(pdf(text), full, "{text}");
    }
    let utc = Date::new(2020, 3, 4, 5, 6, 7, Some(0)).unwrap();
    for text in ["D:20200304050607Z", "D:20200304050607Z00'00'"] {
        assert_eq!(pdf(text), utc, "{text}");
    }
    assert_eq!(pdf("D:2020"), Date::new(2020, 1, 1, 0, 0, 0, None).unwrap());
    for text in [
        "D:202",
        "D:20201",
        "D:20201301",
        "D:20200230",
        "D:20200101250000",
        "D:20200101120000+24'00'",
        "D:20200101120000 ",
        "D:20200101120000Z01'00'",
        "D:20200101120000+01'00'x",
        "",
    ] {
        let error = Date::parse_pdf(text.as_bytes()).unwrap_err();
        assert_eq!(error.code, CODE, "{text}");
    }
}

#[test]
fn xmp_forms() {
    assert_eq!(xmp("2020"), Date::new(2020, 1, 1, 0, 0, 0, None).unwrap());
    assert_eq!(
        xmp("2020-03"),
        Date::new(2020, 3, 1, 0, 0, 0, None).unwrap()
    );
    assert_eq!(
        xmp("2020-03-04T05:06-07:30"),
        Date::new(2020, 3, 4, 5, 6, 0, Some(-450)).unwrap()
    );
    let mut fraction = Date::new(2020, 3, 4, 5, 6, 7, Some(0)).unwrap();
    fraction.nanos = Some(123_456_789);
    assert_eq!(xmp("2020-03-04T05:06:07.1234567891Z"), fraction);
    for text in [
        "2020-3",
        "2020-03-04T05",
        "2020-03-04T05:06:07.",
        "2020-03-04T05:06:07+0100",
        "2020-03-04Z",
        "2020-02-30",
        "2020-03-04T05:06:07Z ",
    ] {
        assert_eq!(Date::parse_xmp(text).unwrap_err().code, CODE, "{text}");
    }
}

#[test]
fn writing_round_trips() {
    for zone in [Some(0), Some(330), Some(-480)] {
        let date = Date::new(1999, 12, 31, 23, 59, 58, zone).unwrap();
        let written = date.pdf().unwrap();
        assert_eq!(
            *written.last().unwrap(),
            b'\'',
            "apostrophe at the end (T31)"
        );
        assert_eq!(Date::parse_pdf(&written).unwrap(), date);
        assert_eq!(Date::parse_xmp(&date.xmp().unwrap()).unwrap(), date);
    }
    let utc = Date::new(2004, 4, 8, 14, 11, 32, Some(0)).unwrap();
    assert_eq!(utc.xmp().unwrap(), "2004-04-08T14:11:32Z");
    assert_eq!(utc.pdf().unwrap(), b"D:20040408141132Z00'00'");
    assert_eq!(
        Date::new(2004, 4, 8, 9, 11, 32, Some(-300))
            .unwrap()
            .xmp()
            .unwrap(),
        "2004-04-08T09:11:32-05:00"
    );
    let unknown = Date::new(2004, 4, 8, 9, 11, 32, None).unwrap();
    assert_eq!(unknown.pdf().unwrap_err().code, CODE);
    assert_eq!(unknown.xmp().unwrap_err().code, CODE);
}

#[test]
fn extreme_zone_is_refused_not_panic() {
    // `i16::MIN` by absolute value does not fit in `i16`: the range check — without overflow.
    for zone in [i16::MIN, i16::MAX, 24 * 60, -24 * 60] {
        let error = Date::new(2026, 12, 4, 0, 0, 0, Some(zone)).unwrap_err();
        assert_eq!(error.code, CODE, "{zone}");
        // `pub` fields: a date bypassing `Date::new` — the same refusal at write.
        let raw = Date {
            zone: Some(zone),
            ..Date::new(2026, 12, 4, 0, 0, 0, Some(0)).unwrap()
        };
        assert_eq!(raw.pdf().unwrap_err().code, CODE, "{zone}");
        assert_eq!(raw.xmp().unwrap_err().code, CODE, "{zone}");
    }
    for zone in [24 * 60 - 1, 1 - 24 * 60] {
        assert!(
            Date::new(2026, 12, 4, 0, 0, 0, Some(zone)).is_ok(),
            "{zone}"
        );
    }
}

/// A document with `/Info` from the strings `info` (a new object, a reference in the trailer) and
/// the XMP packet `packet`.
fn doc(info: &[(&str, &str)], packet: Option<&str>) -> Document {
    let info: Vec<(&str, Object)> = info
        .iter()
        .map(|(key, value)| (*key, Object::Str(value.as_bytes().to_vec())))
        .collect();
    doc_with(&info, packet)
}

/// [`doc`] with `/Info` values of any kind.
fn doc_with(info: &[(&str, Object)], packet: Option<&str>) -> Document {
    let catalog = if packet.is_some() {
        "<< /Type /Catalog /Pages 2 0 R /Metadata 5 0 R >>"
    } else {
        "<< /Type /Catalog /Pages 2 0 R >>"
    };
    let mut objects = vec![
        catalog.as_bytes().to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page("4 0 R", ""),
        paint("0 g"),
    ];
    if let Some(packet) = packet {
        objects.push(stream_object(
            packet.as_bytes(),
            "/Type /Metadata /Subtype /XML",
        ));
    }
    let mut doc = Document::open(Bytes::from(document(&objects)), &Limits::default()).unwrap();
    if !info.is_empty() {
        let mut dict = Dict::default();
        for (key, value) in info {
            dict.insert(Name::new(*key), value.clone());
        }
        let id = doc.add(Put::Object(Object::Dict(dict))).unwrap();
        doc.set_trailer(Name::new("Info"), Some(Object::Ref(id)))
            .unwrap();
    }
    doc
}

fn packet(body: &str) -> String {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">{body}</rdf:Description></rdf:RDF></x:xmpmeta>"
    )
}

#[test]
fn after_data_is_one_second_after_latest() {
    let info = doc(
        &[
            ("CreationDate", "D:20200101000000Z"),
            ("ModDate", "D:20200101120000+02'00'"),
        ],
        None,
    );
    assert_eq!(
        after_data(&info).unwrap(),
        Date::new(2020, 1, 1, 10, 0, 1, Some(0)).unwrap()
    );
    let both = doc(
        &[("ModDate", "D:20200101120000+02'00'")],
        Some(&packet(
            "<xmp:ModifyDate>2020-01-01T10:30:00.5Z</xmp:ModifyDate><xmp:MetadataDate>2020-01-01</xmp:MetadataDate>",
        )),
    );
    assert_eq!(
        after_data(&both).unwrap(),
        Date::new(2020, 1, 1, 10, 30, 1, Some(0)).unwrap()
    );
    let attribute = doc(
        &[],
        Some(&packet(
            "</rdf:Description><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:CreateDate=\"2021-06-30T23:59:59\">",
        )),
    );
    assert_eq!(
        after_data(&attribute).unwrap(),
        Date::new(2021, 7, 1, 0, 0, 0, Some(0)).unwrap()
    );
    assert_eq!(after_data(&doc(&[], None)).unwrap_err().code, CODE);
    assert_eq!(
        after_data(&doc(&[("ModDate", "вчера")], None))
            .unwrap_err()
            .code,
        CODE
    );
    assert_eq!(
        after_data(&doc(&[], Some("<not xml"))).unwrap_err().code,
        CODE
    );
}

#[test]
fn present_unreadable_date_is_refused() {
    // Next to a readable date an unreadable one is not skipped: it could be later.
    let good = ("CreationDate", "D:20200101000000Z");
    let base = after_data(&doc(&[good], None)).unwrap();
    for info in [
        [good, ("ModDate", "D:20261204100000+0100")],
        [good, ("ModDate", "вчера")],
    ] {
        let error = after_data(&doc(&info, None)).unwrap_err();
        assert_eq!(error.code, CODE, "{info:?}");
        assert!(error.message.contains("ModDate"), "{}", error.message);
    }
    for body in [
        "<xmp:MetadataDate>bad</xmp:MetadataDate>",
        "<xmp:ModifyDate><rdf:Seq><rdf:li>2026-12-04</rdf:li></rdf:Seq></xmp:ModifyDate>",
    ] {
        let error = after_data(&doc(&[good], Some(&packet(body)))).unwrap_err();
        assert_eq!(error.code, CODE, "{body}");
    }
    // A `xmp:` property that is not among the data dates is not a date, even an unreadable one.
    let other = packet("<xmp:Label>bad</xmp:Label>");
    assert_eq!(after_data(&doc(&[good], Some(&other))).unwrap(), base);
    // `/Info`: not a string — a refusal; `null` — no value (ISO 32000-2 §7.3.9).
    let creation = ("CreationDate", Object::Str(good.1.as_bytes().to_vec()));
    let name = doc_with(
        &[creation.clone(), ("ModDate", Object::Name(Name::new("D")))],
        None,
    );
    assert_eq!(after_data(&name).unwrap_err().code, CODE);
    let null = doc_with(&[creation, ("ModDate", Object::Null)], None);
    assert_eq!(after_data(&null).unwrap(), base);
}
