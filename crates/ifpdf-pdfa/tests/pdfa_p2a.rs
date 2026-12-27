//! The P2a rules on synthetics: for each rule a file that violates it; the files of the other
//! cases satisfy it. Relations:
//! - our set of violated P2a rules = the set the case is built for (parts 1–3; the file is built
//!   for the part: the claim `pdfaid:part` is the part number);
//! - with veraPDF (`PDFE_VERAPDF`): our verdict on each pair 'file, P2a rule' = the veraPDF
//!   verdict, except the pairs of the T rows (`EXCEPTIONS`); 'unchecked' is not compared;
//! - notes: `pdfa.info_mismatch` (parts 2/3) — exactly on an `/Info` ↔ XMP mismatch, in part 1
//!   there is none; `pdfa.rdf_shape` — exactly when the shape of the packet is right, with no
//!   violation.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::collections::BTreeSet;

use common::verapdf::verapdf_utc;
use common::{ID, claim_elements, metadata, packet, pdf};
use ifpdf_conform::testing::verapdf::Flavour;
use ifpdf_conform::{Cause, Level, Options, Part, Report, Status};
use ifpdf_model::Bytes;
use ifpdf_pdfa::{A1B, A2B, A3B, RULES, check_bytes};

const PARTS: [&Part; 3] = [&A1B, &A2B, &A3B];

/// A case: name, a file for each part, the violated P2a rules of parts 1, 2, 3 and the number of
/// `pdfa.info_mismatch` notes in parts 2/3.
struct Case {
    name: &'static str,
    files: [Vec<u8>; 3],
    rules: [&'static [&'static str]; 3],
    notes: usize,
}

fn case(
    name: &'static str,
    build: impl Fn(u8) -> Vec<u8>,
    rules: [&'static [&'static str]; 3],
) -> Case {
    Case {
        name,
        files: [build(1), build(2), build(3)],
        rules,
        notes: 0,
    }
}

/// An `/Info` case: part 1 — rule `one`, parts 2/3 — `notes` notes.
fn info_case(
    name: &'static str,
    build: impl Fn(u8) -> Vec<u8>,
    one: &'static [&'static str],
    notes: usize,
) -> Case {
    Case {
        notes,
        ..case(name, build, [one, &[], &[]])
    }
}

/// A stream with dictionary `dict` and data `data`.
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

/// Catalog (1), `/Pages` (2), page (3), object 4 — `meta` (none — `null`, and the catalog has no
/// `/Metadata`), objects `extra` from number 5, trailer with `/ID` and `trailer`.
fn file(
    meta: Option<Vec<u8>>,
    catalog: &str,
    page: &str,
    extra: &[Vec<u8>],
    trailer: &str,
) -> Vec<u8> {
    let link = if meta.is_some() {
        "/Metadata 4 0 R"
    } else {
        ""
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {link} {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] {page} >>").into_bytes(),
        meta.unwrap_or_else(|| b"null".to_vec()),
    ];
    objects.extend(extra.iter().cloned());
    pdf(&objects, &format!("{ID} {trailer}"))
}

/// A packet with the claim of part `n` and body `more` (additional `rdf:Description`).
fn claim(n: u8, more: &str) -> Vec<u8> {
    packet(&format!("{}\n{more}", claim_elements(&n.to_string(), "B")))
}

/// A satisfying file of part `n`.
fn base(n: u8) -> Vec<u8> {
    file(Some(metadata(&claim(n, ""))), "", "", &[], "")
}

/// A satisfying file with packet `packet` in the `/Metadata` of the catalog.
fn with_packet(packet: &[u8]) -> Vec<u8> {
    file(Some(metadata(packet)), "", "", &[], "")
}

/// A packet with header `header` instead of the usual one.
fn headed(n: u8, header: &str) -> Vec<u8> {
    let text = String::from_utf8(claim(n, "")).unwrap();
    let body = text.split_once("?>").unwrap().1;
    format!("<?xpacket {header}?>{body}").into_bytes()
}

/// A packet without `pdfaid` from `claim_elements`, with body `rdf` inside `rdf:RDF`.
fn raw(rdf: &str) -> Vec<u8> {
    packet(rdf)
}

/// An `rdf:Description` with namespaces `dc`, `xmp`, `pdf` and body `body`.
fn props(body: &str) -> String {
    format!(
        "<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">\
         {body}</rdf:Description>"
    )
}

/// A file of part `n` with `/Info` (object 5) and properties `body` in the catalog packet.
fn info(n: u8, info: &str, body: &str) -> Vec<u8> {
    file(
        Some(metadata(&claim(n, &props(body)))),
        "",
        "",
        &[format!("<< {info} >>").into_bytes()],
        "/Info 5 0 R",
    )
}

/// A `pdfaid` packet of elements `body`.
fn pdfaid(body: &str) -> Vec<u8> {
    raw(&format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\
         {body}</rdf:Description>"
    ))
}

/// An attached file: a catalog with `/Names` (if `names`), `/AF` (if `af`), a specification (5)
/// with dictionary `spec`, a stream (6) with dictionary `dict` and data `data`.
fn embedded(n: u8, names: bool, af: bool, spec: &str, dict: &str, data: &[u8]) -> Vec<u8> {
    let mut catalog = String::new();
    if names {
        catalog.push_str("/Names << /EmbeddedFiles << /Names [(a) 5 0 R] >> >> ");
    }
    if af {
        catalog.push_str("/AF [5 0 R]");
    }
    file(
        Some(metadata(&claim(n, ""))),
        &catalog,
        "",
        &[
            format!("<< /Type /Filespec {spec} /EF << /F 6 0 R >> >>").into_bytes(),
            stream(&format!("/Type /EmbeddedFile {dict}"), data),
        ],
        "",
    )
}

/// A satisfying specification of part 3.
const SPEC: &str = "/F (a.txt) /UF (a.txt) /AFRelationship /Data";
/// The MIME of the stream.
const PLAIN: &str = "/Subtype /text#2Fplain";

/// An attached file of parts 1–3 with a satisfying specification and content `data`.
fn attached(n: u8, data: &[u8]) -> Vec<u8> {
    embedded(n, true, true, SPEC, "/Subtype /application#2Fpdf", data)
}

/// Violations of row 48 for a satisfying non-PDF/A attachment, by part.
const ATTACHED: [&[&str]; 3] = [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &[]];

/// A specification (5) with dictionary `spec` and `/EF << ef >>`, a stream (6) `text/plain`; a
/// `FileAttachment` annotation (7) with `/FS 5 0 R` on the page, if `annotation`.
fn spec_at(n: u8, catalog: &str, spec: &str, ef: &str, annotation: bool) -> Vec<u8> {
    let mut extra = vec![
        format!("<< {spec} /EF << {ef} >> >>").into_bytes(),
        stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
    ];
    let page = if annotation {
        extra.push(
            b"<< /Type /Annot /Subtype /FileAttachment /Rect [0 0 10 10] /F 4 /FS 5 0 R >>"
                .to_vec(),
        );
        "/Annots [7 0 R]"
    } else {
        ""
    };
    file(Some(metadata(&claim(n, ""))), catalog, page, &extra, "")
}

/// An `/EmbeddedFiles` tree with value `value`.
fn names_with(value: &str) -> String {
    format!("/Names << /EmbeddedFiles << /Names [(a) {value}] >> >>")
}

/// T33, arrays by reference (ISO 32000-1, 7.3.10): a specification (5) with `/Type /Foo` at its
/// place — in the `/EmbeddedFiles` tree, where `/Kids` of the root is array 7 (leaf 8), if `kids`,
/// otherwise `/Names` of the root is array 7.
fn spec_in_tree(n: u8, kids: bool) -> Vec<u8> {
    let mut extra = vec![
        format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>").into_bytes(),
        stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
    ];
    let node = if kids {
        extra.push(b"[8 0 R]".to_vec());
        extra.push(b"<< /Limits [(a) (a)] /Names [(a) 5 0 R] >>".to_vec());
        "/Kids 7 0 R"
    } else {
        extra.push(b"[(a) 5 0 R]".to_vec());
        "/Names 7 0 R"
    };
    let catalog = format!("/Names << /EmbeddedFiles << {node} >> >>");
    file(Some(metadata(&claim(n, ""))), &catalog, "", &extra, "")
}

/// T33: an annotation (7) with `/Subtype` by reference to the name `FileAttachment` (8) and `/FS` —
/// `fs`; a specification (5) with `/Type /Foo`.
fn fs_by_ref(n: u8, fs: &str) -> Vec<u8> {
    let extra = vec![
        format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>").into_bytes(),
        stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
        format!("<< /Type /Annot /Subtype 8 0 R /Rect [0 0 10 10] /F 4 /FS {fs} >>").into_bytes(),
        b"/FileAttachment".to_vec(),
    ];
    file(
        Some(metadata(&claim(n, ""))),
        "/X 5 0 R",
        "/Annots [7 0 R]",
        &extra,
        "",
    )
}

/// Specification violations at the place, but not in `/AF`: part 1 — 6.1.11-1, part 2 — the
/// attachment is not PDF/A, part 3 — 6.8-4.
const PLACED: [&[&str]; 3] = [&["6.1.11-1"], &["6.8-5"], &["6.8-4"]];
/// The same in the `/EmbeddedFiles` tree (part 1 — and 6.1.11-2).
const IN_NAMES: [&[&str]; 3] = [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &["6.8-4"]];

fn cases() -> Vec<Case> {
    let none: [&[&str]; 3] = [&[], &[], &[]];
    let no_packet: [&[&str]; 3] = [
        &["6.7.2-1", "6.7.11-1"],
        &["6.6.2.1-1", "6.6.4-1"],
        &["6.6.2.1-1", "6.6.4-1"],
    ];
    let stream_dict: [&[&str]; 3] = [&["6.7.2-1"], &["6.6.2.1-1"], &["6.6.2.1-1"]];
    let shape: [&[&str]; 3] = [&["6.7.9-1"], &["6.6.2.1-4"], &["6.6.2.1-4"]];
    let part_rule: [&[&str]; 3] = [&["6.7.11-2"], &["6.6.4-2"], &["6.6.4-2"]];
    let repeated_part: [&[&str]; 3] = [
        &["6.7.11-2", "6.7.9-1"],
        &["6.6.4-2", "6.6.2.1-4"],
        &["6.6.4-2", "6.6.2.1-4"],
    ];
    let level_rule: [&[&str]; 3] = [&["6.7.11-3"], &["6.6.4-3"], &["6.6.4-3"]];
    let part_prefix: [&[&str]; 3] = [&["6.7.11-4"], &["6.6.4-4"], &["6.6.4-4"]];
    let no_claim: [&[&str]; 3] = [&["6.7.11-1"], &["6.6.4-1"], &["6.6.4-1"]];
    let text = |value: &str| format!("<rdf:li xml:lang=\"x-default\">{value}</rdf:li>");
    let pdf_minimal = common::minimal(None);
    // An encrypted PDF: `/Encrypt` in the trailer — `Document::open` refuses (`pdf.encrypted`).
    let pdf_encrypted = pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
        ],
        &format!("{ID} /Encrypt << /Filter /Standard /V 1 /R 2 /P -4 >>"),
    );
    vec![
        case("base", base, none),
        // Row 44: the catalog stream and the packet.
        case("no_metadata", |_| file(None, "", "", &[], ""), no_packet),
        // Check 2: `full.pdf` (`full_input()`) — without a catalog packet, a text file in
        // `/EmbeddedFiles` without MIME and `/AF`; the set is veraPDF (3b — the measurement
        // 'Landing P2a') and T35.
        case(
            "full",
            |_| common::full(),
            [
                &["6.1.11-1", "6.1.11-2", "6.7.2-1", "6.7.11-1"],
                &["6.6.2.1-1", "6.6.4-1", "6.8-5"],
                &["6.6.2.1-1", "6.6.4-1", "6.8-1", "6.8-3", "6.8-4"],
            ],
        ),
        case(
            "metadata_without_type",
            |n| {
                let packet = claim(n, "");
                file(Some(stream("/Subtype /XML", &packet)), "", "", &[], "")
            },
            stream_dict,
        ),
        case(
            "metadata_other_subtype",
            |n| {
                let packet = claim(n, "");
                file(
                    Some(stream("/Type /Metadata /Subtype /Text", &packet)),
                    "",
                    "",
                    &[],
                    "",
                )
            },
            stream_dict,
        ),
        case(
            "metadata_not_stream",
            |_| {
                file(
                    Some(b"<< /Type /Metadata /Subtype /XML >>".to_vec()),
                    "",
                    "",
                    &[],
                    "",
                )
            },
            no_packet,
        ),
        case(
            "packet_not_xml",
            |_| with_packet(b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><a></x:xmpmeta>"),
            [
                &["6.7.9-1", "6.7.11-1"],
                &["6.6.2.1-4", "6.6.4-1"],
                &["6.6.2.1-4", "6.6.4-1"],
            ],
        ),
        case(
            "header_bytes",
            |n| {
                with_packet(&headed(
                    n,
                    "begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\" bytes=\"4096\"",
                ))
            },
            [&["6.7.5-1"], &["6.6.2.1-2"], &["6.6.2.1-2"]],
        ),
        case(
            "header_encoding",
            |n| {
                with_packet(&headed(
                    n,
                    "begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\" encoding=\"UTF-8\"",
                ))
            },
            [&["6.7.5-2"], &["6.6.2.1-3"], &["6.6.2.1-3"]],
        ),
        case(
            "page_packet_bytes",
            |n| {
                let page = headed(
                    n,
                    "begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\" bytes=\"4096\"",
                );
                file(
                    Some(metadata(&claim(n, ""))),
                    "",
                    "/Metadata 5 0 R",
                    &[metadata(&page)],
                    "",
                )
            },
            [&[], &["6.6.2.1-2"], &["6.6.2.1-2"]],
        ),
        case(
            "catalog_metadata_filter",
            |n| {
                let hex: String = claim(n, "")
                    .iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect();
                let dict = "/Type /Metadata /Subtype /XML /Filter /ASCIIHexDecode";
                file(
                    Some(stream(dict, format!("{hex}>").as_bytes())),
                    "",
                    "",
                    &[],
                    "",
                )
            },
            [&["6.7.2-2"], &[], &[]],
        ),
        case(
            "two_rdf",
            |n| {
                let text = String::from_utf8(claim(n, "")).unwrap();
                let extra = "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"/>";
                with_packet(
                    text.replace("</x:xmpmeta>", &format!("{extra}</x:xmpmeta>"))
                        .as_bytes(),
                )
            },
            shape,
        ),
        case(
            "typed_node",
            |n| with_packet(&claim(n, "<rdf:li>x</rdf:li>")),
            shape,
        ),
        case(
            "typed_node_element",
            |n| {
                with_packet(&claim(
                    n,
                    "<dc:Thing rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"/>",
                ))
            },
            shape,
        ),
        case(
            "about_mismatch",
            |n| {
                let text = String::from_utf8(claim(n, &props("<dc:format>x</dc:format>"))).unwrap();
                with_packet(text.replacen("rdf:about=\"\"", "rdf:about=\"uuid:1\"", 1)
                    .replacen("rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp", "rdf:about=\"uuid:2\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp", 1)
                    .as_bytes())
            },
            shape,
        ),
        case(
            "about_empty_and_set",
            |n| {
                let text = String::from_utf8(claim(n, "")).unwrap();
                with_packet(
                    text.replacen("rdf:about=\"\"", "rdf:about=\"uuid:1\"", 1)
                        .as_bytes(),
                )
            },
            none,
        ),
        // Row 47: `pdfaid`.
        case(
            "part_space",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part> {n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>"
                )))
            },
            part_rule,
        ),
        case(
            "part_zero",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>0{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>"
                )))
            },
            none,
        ),
        case(
            "part_plus",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>+{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>"
                )))
            },
            none,
        ),
        case(
            "part_twice",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>{n}</pdfaid:part><pdfaid:part>{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>"
                )))
            },
            repeated_part,
        ),
        case(
            "part_other",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>{}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>",
                    n % 3 + 1
                )))
            },
            part_rule,
        ),
        case(
            "level_lower",
            |n| {
                with_packet(&pdfaid(&format!(
                    "<pdfaid:part>{n}</pdfaid:part><pdfaid:conformance>b</pdfaid:conformance>"
                )))
            },
            level_rule,
        ),
        case(
            "only_part",
            |n| with_packet(&pdfaid(&format!("<pdfaid:part>{n}</pdfaid:part>"))),
            level_rule,
        ),
        case(
            "only_level",
            |_| with_packet(&pdfaid("<pdfaid:conformance>B</pdfaid:conformance>")),
            part_rule,
        ),
        case(
            "part_prefix",
            |n| {
                with_packet(&raw(&format!(
                    "<rdf:Description rdf:about=\"\" xmlns:id=\"http://www.aiim.org/pdfa/ns/id/\" \
                 xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\"><id:part>{n}</id:part>\
                 <pdfaid:conformance>B</pdfaid:conformance></rdf:Description>"
                )))
            },
            part_prefix,
        ),
        case(
            "prefixes_all",
            |n| {
                with_packet(&raw(&format!(
                    "<rdf:Description rdf:about=\"\" xmlns:id=\"http://www.aiim.org/pdfa/ns/id/\">\
                     <id:part>{n}</id:part><id:conformance>B</id:conformance><id:amd>1</id:amd>\
                     <id:corr>1</id:corr></rdf:Description>"
                )))
            },
            [
                &["6.7.11-4", "6.7.11-5", "6.7.11-6"],
                &["6.6.4-4", "6.6.4-5", "6.6.4-6", "6.6.4-7"],
                &["6.6.4-4", "6.6.4-5", "6.6.4-6", "6.6.4-7"],
            ],
        ),
        info_case(
            "info_others_differ",
            |n| {
                info(
                    n,
                    "/Subject (S) /Keywords (K) /Creator (C) /ModDate (D:20200101120000Z)",
                    "<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">s</rdf:li></rdf:Alt>\
                     </dc:description><pdf:Keywords>k</pdf:Keywords><xmp:CreatorTool>c</xmp:CreatorTool>\
                     <xmp:ModifyDate>2021-01-01T12:00:00Z</xmp:ModifyDate>",
                )
            },
            &["6.7.3-4", "6.7.3-5", "6.7.3-6", "6.7.3-8"],
            4,
        ),
        case(
            "uri_without_slash",
            |n| {
                with_packet(&raw(&format!(
                    "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id\">\
                 <pdfaid:part>{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance></rdf:Description>"
                )))
            },
            no_claim,
        ),
        // Row 46: `/Info` ↔ XMP.
        info_case(
            "info_equal",
            |n| {
                info(
                    n,
                    "/Title (T) /Author (A) /Producer (P)",
                    &format!(
                        "<dc:title><rdf:Alt>{}</rdf:Alt></dc:title><dc:creator><rdf:Seq><rdf:li>A</rdf:li></rdf:Seq></dc:creator><pdf:Producer>P</pdf:Producer>",
                        text("T")
                    ),
                )
            },
            &[],
            0,
        ),
        info_case(
            "title_no_default",
            |n| {
                info(
                    n,
                    "/Title (T)",
                    "<dc:title><rdf:Alt><rdf:li xml:lang=\"en\">T</rdf:li></rdf:Alt></dc:title>",
                )
            },
            &["6.7.3-2"],
            1,
        ),
        info_case(
            "creator_bag",
            |n| {
                info(
                    n,
                    "/Author (A)",
                    "<dc:creator><rdf:Bag><rdf:li>A</rdf:li></rdf:Bag></dc:creator>",
                )
            },
            &["6.7.3-3"],
            1,
        ),
        info_case(
            "creator_two",
            |n| {
                info(
                    n,
                    "/Author (A)",
                    "<dc:creator><rdf:Seq><rdf:li>A</rdf:li><rdf:li>B</rdf:li></rdf:Seq></dc:creator>",
                )
            },
            &["6.7.3-3"],
            0,
        ),
        info_case(
            "dates_both_zones",
            |n| {
                info(
                    n,
                    "/CreationDate (D:20200101120000+01'00')",
                    "<xmp:CreateDate>2020-01-01T11:00:00Z</xmp:CreateDate>",
                )
            },
            &[],
            0,
        ),
        info_case(
            "dates_one_zone",
            |n| {
                info(
                    n,
                    "/CreationDate (D:20200101120000)",
                    "<xmp:CreateDate>2020-01-01T12:00:00+01:00</xmp:CreateDate>",
                )
            },
            &[],
            1,
        ),
        info_case(
            "dates_no_zone",
            |n| {
                info(
                    n,
                    "/ModDate (D:20200101120000)",
                    "<xmp:ModifyDate>2020-01-01T12:00:00</xmp:ModifyDate>",
                )
            },
            &[],
            0,
        ),
        info_case(
            "date_without_xmp",
            |n| info(n, "/CreationDate (D:20200101120000Z)", ""),
            &["6.7.3-1"],
            1,
        ),
        info_case(
            "date_unparsed",
            |n| {
                info(
                    n,
                    "/CreationDate (yesterday)",
                    "<xmp:CreateDate>2020-01-01T12:00:00Z</xmp:CreateDate>",
                )
            },
            &["6.7.3-1"],
            1,
        ),
        info_case(
            "xmp_date_day_only",
            |n| {
                info(
                    n,
                    "/CreationDate (D:20200101)",
                    "<xmp:CreateDate>2020-01-01</xmp:CreateDate>",
                )
            },
            &[],
            0,
        ),
        info_case(
            "title_not_string",
            |n| {
                info(
                    n,
                    "/Title 5",
                    &format!("<dc:title><rdf:Alt>{}</rdf:Alt></dc:title>", text("5")),
                )
            },
            &["6.7.3-2"],
            1,
        ),
        info_case(
            "title_empty",
            |n| {
                info(
                    n,
                    "/Title ()",
                    &format!("<dc:title><rdf:Alt>{}</rdf:Alt></dc:title>", text("")),
                )
            },
            &[],
            0,
        ),
        info_case(
            "title_utf8_mark",
            |n| {
                info(
                    n,
                    "/Title <EFBBBF54>",
                    &format!("<dc:title><rdf:Alt>{}</rdf:Alt></dc:title>", text("T")),
                )
            },
            &["6.7.3-2"],
            1,
        ),
        Case {
            notes: 1,
            ..case(
                "info_without_packet",
                |_| {
                    file(
                        None,
                        "",
                        "",
                        &[b"null".to_vec(), b"<< /Producer (P) >>".to_vec()],
                        "/Info 6 0 R",
                    )
                },
                [
                    &["6.7.2-1", "6.7.11-1", "6.7.3-7"],
                    &["6.6.2.1-1", "6.6.4-1"],
                    &["6.6.2.1-1", "6.6.4-1"],
                ],
            )
        },
        // Row 48: attached files.
        case(
            "attached_text",
            |n| embedded(n, true, true, SPEC, PLAIN, b"text"),
            ATTACHED,
        ),
        case(
            "attached_no_uf",
            |n| {
                embedded(
                    n,
                    true,
                    true,
                    "/F (a.txt) /AFRelationship /Data",
                    PLAIN,
                    b"text",
                )
            },
            [&["6.1.11-1", "6.1.11-2"], &["6.8-2", "6.8-5"], &["6.8-2"]],
        ),
        case(
            "attached_mime_rfc",
            |n| embedded(n, true, true, SPEC, "/Subtype /application#2Fx!y", b"text"),
            ATTACHED,
        ),
        case(
            "attached_mime_on_spec",
            |n| embedded(n, true, true, &format!("{SPEC} {PLAIN}"), "", b"text"),
            ATTACHED,
        ),
        case(
            "attached_no_mime",
            |n| embedded(n, true, true, SPEC, "", b"text"),
            [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &["6.8-1"]],
        ),
        case(
            "attached_no_relationship",
            |n| embedded(n, true, true, "/F (a.txt) /UF (a.txt)", PLAIN, b"text"),
            [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &["6.8-3"]],
        ),
        case(
            "attached_without_af",
            |n| embedded(n, true, false, SPEC, PLAIN, b"text"),
            [&["6.1.11-1", "6.1.11-2"], &["6.8-5"], &["6.8-4"]],
        ),
        case(
            "attached_pdf_without_claim",
            move |n| attached(n, &pdf_minimal),
            ATTACHED,
        ),
        case(
            "attached_pdf_part3",
            |n| attached(n, &with_packet(&claim(3, ""))),
            ATTACHED,
        ),
        // Encryption is forbidden in PDF/A — an encrypted attached PDF is not PDF/A, 6.8-5 is
        // violated, not 'unchecked'.
        case(
            "encrypted_attachment",
            move |n| attached(n, &pdf_encrypted),
            ATTACHED,
        ),
        case(
            "gotor_url_typed",
            |n| {
                file(Some(metadata(&claim(n, ""))), "", "/Annots [5 0 R]", &[b"<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 /A << /S /GoToR /D [0 /Fit] /F << /Type /Filespec /FS /URL /F (http://example.org/a.pdf) >> >> >>".to_vec()], "")
            },
            none,
        ),
        // The place outranks the type; outside the places — by type.
        case(
            "spec_untyped_stream",
            |n| spec_at(n, "/X 5 0 R", SPEC, "/F 6 0 R", false),
            PLACED,
        ),
        case(
            "spec_untyped_no_stream",
            |n| spec_at(n, "/X 5 0 R", SPEC, "/F 2 0 R", false),
            none,
        ),
        case(
            "spec_other_type_outside",
            |n| {
                spec_at(
                    n,
                    "/X 5 0 R",
                    &format!("/Type /Foo {SPEC}"),
                    "/F 6 0 R",
                    false,
                )
            },
            none,
        ),
        case(
            "spec_other_type_in_names",
            |n| {
                spec_at(
                    n,
                    &names_with("5 0 R"),
                    &format!("/Type /Foo {SPEC}"),
                    "/F 6 0 R",
                    false,
                )
            },
            IN_NAMES,
        ),
        case(
            "spec_direct_in_names",
            |n| {
                spec_at(
                    n,
                    &names_with(&format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>")),
                    SPEC,
                    "/F 6 0 R",
                    false,
                )
            },
            IN_NAMES,
        ),
        case(
            "spec_other_type_in_fs",
            |n| spec_at(n, "", &format!("/Type /Foo {SPEC}"), "/F 6 0 R", true),
            PLACED,
        ),
        case(
            "spec_other_type_in_af",
            |n| {
                spec_at(
                    n,
                    "/AF [5 0 R]",
                    &format!("/Type /Foo {SPEC}"),
                    "/F 6 0 R",
                    false,
                )
            },
            none,
        ),
        case(
            "spec_in_names_indirect_kids",
            |n| spec_in_tree(n, true),
            IN_NAMES,
        ),
        case(
            "spec_in_names_indirect_names",
            |n| spec_in_tree(n, false),
            IN_NAMES,
        ),
        case("fs_subtype_indirect", |n| fs_by_ref(n, "5 0 R"), PLACED),
        case(
            "fs_subtype_indirect_direct",
            |n| fs_by_ref(n, &format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>")),
            PLACED,
        ),
        case(
            "gotor_url_untyped",
            |n| {
                file(Some(metadata(&claim(n, ""))), "", "/Annots [5 0 R]", &[b"<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 /A << /S /GoToR /D [0 /Fit] /F << /FS /URL /F (http://example.org/a.pdf) >> >> >>".to_vec()], "")
            },
            none,
        ),
    ]
}

/// P2a rules of part `part` with status `Checked`.
fn p2a_rules(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| entry.landing == "P2a" && entry.rule.status == Status::Checked)
        .filter(|entry| entry.rule.clause(part).is_some())
        .map(|entry| entry.rule.id)
        .collect()
}

fn report(bytes: &[u8], part: &'static Part) -> Report {
    let options = Options {
        part: Some(part),
        ..Options::default()
    };
    check_bytes(Bytes::from(bytes.to_vec()), &options).expect("check")
}

fn tail(rule: &str) -> &str {
    rule.split_once(':').map_or(rule, |(_, tail)| tail)
}

/// Our violated P2a rules (id tails).
fn ours(report: &Report, part: &'static Part) -> BTreeSet<String> {
    let rules = p2a_rules(part);
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&finding.rule))
        .map(|finding| tail(finding.rule).to_owned())
        .collect()
}

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.files[index], part);
            let declared: BTreeSet<String> = case.rules[index]
                .iter()
                .map(|tail| (*tail).to_owned())
                .collect();
            let found = ours(&report, part);
            if found != declared {
                wrong.push(format!(
                    "{} по {}: {found:?} вместо {declared:?}",
                    case.name, part.name
                ));
            }
            let unchecked: Vec<_> = report
                .unchecked
                .iter()
                .filter(|item| p2a_rules(part).contains(&item.rule))
                .map(|item| (item.rule, item.reason.clone()))
                .collect();
            let nested_claim = case.name.starts_with("attached_pdf") && index == 1;
            if !unchecked.is_empty() && !nested_claim {
                wrong.push(format!(
                    "{} for {}: unchecked {unchecked:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_p2a_rule_has_a_violating_case() {
    let cases = cases();
    for (index, part) in PARTS.into_iter().enumerate() {
        for rule in p2a_rules(part) {
            let covered = cases
                .iter()
                .any(|case| case.rules[index].contains(&tail(rule)));
            assert!(covered, "{rule} has no case");
        }
    }
}

#[test]
fn notes_follow_mismatches_and_shape() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.files[index], part);
            let count = |code: &str| report.notes.iter().filter(|note| note.code == code).count();
            let expected = if index == 0 { 0 } else { case.notes };
            if count("pdfa.info_mismatch") != expected {
                wrong.push(format!(
                    "{} по {}: info_mismatch {} вместо {expected}",
                    case.name,
                    part.name,
                    count("pdfa.info_mismatch")
                ));
            }
            let shape_rule = if index == 0 { "6.7.9-1" } else { "6.6.2.1-4" };
            let violated = ours(&report, part).contains(shape_rule);
            let checked = !matches!(
                case.name,
                "no_metadata" | "metadata_not_stream" | "info_without_packet" | "full"
            );
            let shape_note = usize::from(checked && !violated);
            if count("pdfa.rdf_shape") != shape_note {
                wrong.push(format!(
                    "{} по {}: rdf_shape {} вместо {shape_note}",
                    case.name,
                    part.name,
                    count("pdfa.rdf_shape")
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Engine limits — 'unchecked' (`Engine`), not a violation: UTF-32 by the label, UTF-16 without the
/// label, DTD, an attached PDF with a part 2 claim (checking the attachment is P3b).
#[test]
fn engine_limits_are_unchecked() {
    let text = String::from_utf8(claim(2, "")).unwrap();
    let mut utf32 = vec![0, 0, 0xFE, 0xFF];
    for symbol in text.chars() {
        utf32.extend_from_slice(&u32::from(symbol).to_be_bytes());
    }
    let utf16: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    let dtd = format!("<!DOCTYPE x:xmpmeta>{}", text.split_once("?>").unwrap().1);
    // A nested PDF/A is checked down to depth 3 (`pdfa_nested.rs`); a file at depth 4 is
    // the engine limit.
    let nested = (0..4).fold(base(2), |inner, _| attached(2, &inner));
    for (name, bytes, rules) in [
        (
            "utf32",
            with_packet(&utf32),
            &["pdfa2:6.6.2.1-4", "pdfa2:6.6.4-1"][..],
        ),
        (
            "utf16_unmarked",
            with_packet(&utf16),
            &["pdfa2:6.6.2.1-4", "pdfa2:6.6.4-1"][..],
        ),
        (
            "dtd",
            with_packet(dtd.as_bytes()),
            &["pdfa2:6.6.2.1-4", "pdfa2:6.6.4-1"][..],
        ),
        ("nested_depth4", nested, &["pdfa2:6.8-5"][..]),
    ] {
        let report = report(&bytes, &A2B);
        assert_eq!(ours(&report, &A2B), BTreeSet::new(), "{name}");
        for rule in rules {
            assert!(
                report
                    .unchecked
                    .iter()
                    .any(|item| item.rule == *rule && item.cause == Cause::Engine),
                "{name}: {rule} is not 'unchecked': {:?}",
                report.unchecked
            );
        }
    }
}

/// T rows: pairs 'case, part, rule' where the divergence from veraPDF is named.
const EXCEPTIONS: &[(&str, u8, &str, &str)] = &[
    // T33: the `/Subtype` of an annotation by reference to the name `FileAttachment` — the value of
    // the key may be indirect (ISO 32000-1, 7.3.10), `/FS` is the place of the specification;
    // veraPDF 1.30.4 does not count such an annotation as a place (measurement) — 'stricter, by the
    // standard'.
    ("fs_subtype_indirect", 1, "6.1.11-1", "Т33"),
    ("fs_subtype_indirect", 2, "6.8-5", "Т33"),
    ("fs_subtype_indirect", 3, "6.8-4", "Т33"),
    ("fs_subtype_indirect_direct", 1, "6.1.11-1", "Т33"),
    ("fs_subtype_indirect_direct", 2, "6.8-5", "Т33"),
    ("fs_subtype_indirect_direct", 3, "6.8-4", "Т33"),
    // T35: without a catalog packet there is no claim — 6.6.4-1 (part 1 — 6.7.11-1) is violated;
    // veraPDF is silent without a packet — 'stricter, by the standard'.
    ("full", 1, "6.7.11-1", "Т35"),
    ("full", 2, "6.6.4-1", "Т35"),
    ("full", 3, "6.6.4-1", "Т35"),
    ("no_metadata", 1, "6.7.11-1", "Т35"),
    ("no_metadata", 2, "6.6.4-1", "Т35"),
    ("no_metadata", 3, "6.6.4-1", "Т35"),
    ("metadata_not_stream", 1, "6.7.11-1", "Т35"),
    ("metadata_not_stream", 2, "6.6.4-1", "Т35"),
    ("metadata_not_stream", 3, "6.6.4-1", "Т35"),
    ("info_without_packet", 1, "6.7.11-1", "Т35"),
    ("info_without_packet", 2, "6.6.4-1", "Т35"),
    ("info_without_packet", 3, "6.6.4-1", "Т35"),
    // T32: two rdf:RDF — forbidden by XMP (ISO 16684-1, 7.4); veraPDF does not catch it —
    // 'stricter, by the standard'.
    ("two_rdf", 1, "6.7.9-1", "Т32"),
    ("two_rdf", 2, "6.6.2.1-4", "Т32"),
    ("two_rdf", 3, "6.6.2.1-4", "Т32"),
    // T35, table 'Catalog packet': on a violation of the shape row 47 is by the packet; veraPDF
    // does not read an invalid packet and gives 6.6.4-1 — 'more lenient, by the standard'.
    ("typed_node", 1, "6.7.11-1", "Т35"),
    ("typed_node", 2, "6.6.4-1", "Т35"),
    ("typed_node", 3, "6.6.4-1", "Т35"),
    ("typed_node_element", 1, "6.7.11-1", "Т35"),
    ("typed_node_element", 2, "6.6.4-1", "Т35"),
    ("typed_node_element", 3, "6.6.4-1", "Т35"),
    ("about_mismatch", 1, "6.7.11-1", "Т35"),
    ("about_mismatch", 2, "6.6.4-1", "Т35"),
    ("about_mismatch", 3, "6.6.4-1", "Т35"),
    // T35: a repeated pdfaid:part — 6.6.4-2 and 6.6.2.1-4 (ISO 16684-1, 6.1: names are unique);
    // veraPDF counts the repeat as a wrong serialization alone (6.6.2.1-4) and does not see the
    // claim (6.6.4-1).
    ("part_twice", 1, "6.7.11-2", "Т35"),
    ("part_twice", 2, "6.6.4-2", "Т35"),
    ("part_twice", 3, "6.6.4-2", "Т35"),
    ("part_twice", 1, "6.7.11-1", "Т35"),
    ("part_twice", 2, "6.6.4-1", "Т35"),
    ("part_twice", 3, "6.6.4-1", "Т35"),
    // T34 (part 1): x-default is required, the value is a text string, EF BB BF is PDFDocEncoding:
    // 'stricter, by the standard'; dates without a time zone are components (PDF Reference 1.4):
    // 'more lenient, by the standard'.
    ("title_no_default", 1, "6.7.3-2", "Т34"),
    ("title_not_string", 1, "6.7.3-2", "Т34"),
    ("title_utf8_mark", 1, "6.7.3-2", "Т34"),
    // The veraPDF time zone is UTC (`verapdf_utc`): `dates_no_zone` and `xmp_date_day_only` match.
    ("dates_one_zone", 1, "6.7.3-1", "Т34"),
    // T33 (part 3): MIME by RFC 2045, 5.1 and the specification `/Subtype` when the stream has
    // none; 6.8-3, 6.8-4 — only for specifications with /EF: 'more lenient, by the standard'.
    ("attached_mime_rfc", 3, "6.8-1", "Т33"),
    ("attached_mime_on_spec", 3, "6.8-1", "Т33"),
    ("gotor_url_typed", 3, "6.8-3", "Т33"),
    ("gotor_url_typed", 3, "6.8-4", "Т33"),
    // A specification without /Type with a stream in /EF outside the places and a
    // specification with another /Type in the /FS of a FileAttachment annotation are attached
    // files; veraPDF does not see them — 'stricter, by the standard'.
    ("spec_untyped_stream", 1, "6.1.11-1", "Т33"),
    ("spec_untyped_stream", 2, "6.8-5", "Т33"),
    ("spec_untyped_stream", 3, "6.8-4", "Т33"),
    ("spec_other_type_in_fs", 1, "6.1.11-1", "Т33"),
    ("spec_other_type_in_fs", 2, "6.8-5", "Т33"),
    ("spec_other_type_in_fs", 3, "6.8-4", "Т33"),
];

#[test]
fn verapdf_agrees_on_p2a_rules() {
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p2a-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let cases = cases();
    let mut mismatches = Vec::new();
    let mut pairs = 0usize;
    for (index, (flavour, part)) in [
        (Flavour::A1b, &A1B),
        (Flavour::A2b, &A2B),
        (Flavour::A3b, &A3B),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = root.join(format!("part{}", index + 1));
        std::fs::create_dir_all(&dir).expect("folder");
        for (number, case) in cases.iter().enumerate() {
            std::fs::write(dir.join(format!("{number}.pdf")), &case.files[index]).expect("file");
        }
        let run = vera.validate(&dir, flavour);
        for (number, case) in cases.iter().enumerate() {
            let outcome = run
                .files
                .get(&format!("{number}.pdf"))
                .expect("outcome of the file");
            let report = report(&case.files[index], part);
            let mine_all = ours(&report, part);
            for rule in p2a_rules(part) {
                if report.unchecked.iter().any(|item| item.rule == rule) {
                    continue;
                }
                let tail = tail(rule);
                let (clause, test) = tail.rsplit_once('-').expect("clause and number");
                let theirs = outcome.failed(clause, test);
                let mine = mine_all.contains(tail);
                pairs += 1;
                let n = u8::try_from(index + 1).unwrap();
                let excused = EXCEPTIONS
                    .iter()
                    .any(|(name, part, r, _)| *name == case.name && *part == n && *r == tail);
                if mine != theirs && !excused {
                    mismatches.push(format!(
                        "{} {} {tail}: ours {mine}, veraPDF {theirs}",
                        case.name, part.name
                    ));
                }
                if mine == theirs && excused {
                    mismatches.push(format!(
                        "{} {} {tail}: the exception is not needed",
                        case.name, part.name
                    ));
                }
            }
        }
    }
    std::fs::remove_dir_all(&root).ok();
    println!(
        "P2a: 'file, rule' pairs {pairs}, divergences {}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "divergences from veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// Limits (check 7): many metadata streams and attached PDFs — no panics, the time is linear,
/// `unchecked` instead of `Err`.
#[test]
fn many_streams_stay_linear() {
    let build = |count: usize| {
        // Every stream with `bytes` in the header: its packet is actually read.
        let packet = headed(2, "begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\" bytes=\"1\"");
        let mut extra = Vec::new();
        let mut dicts = String::new();
        for index in 0..count {
            dicts.push_str(&format!("<< /Metadata {} 0 R >> ", 5 + index));
            extra.push(metadata(&packet));
        }
        file(
            Some(metadata(&claim(2, ""))),
            &format!("/X [{dicts}]"),
            "",
            &extra,
            "",
        )
    };
    let sizes = [1_000usize, 10_000];
    let files = sizes.map(build);
    let [small, large] = cpu_time::least(cpu_time::ROUNDS, |index| {
        let count = sizes[index];
        let (spent, report) = cpu_time::spent(|| report(&files[index], &A2B));
        let found = report
            .findings
            .iter()
            .filter(|finding| finding.rule == "pdfa2:6.6.2.1-2")
            .count();
        assert_eq!(found, count);
        let rules = p2a_rules(&A2B);
        assert!(
            !report
                .unchecked
                .iter()
                .any(|item| rules.contains(&item.rule)),
            "{:?}",
            report.unchecked
        );
        spent
    });
    assert!(
        large < small * 40 + std::time::Duration::from_secs(1),
        "{small:?} → {large:?}"
    );
}

/// Thousands of direct specifications in one node of the `/EmbeddedFiles` tree and thousands of
/// specifications without `/Type` with a common `/EF` — the time is linear, no panics; every
/// specification is recognized.
#[test]
fn many_specs_stay_linear() {
    let tree = |count: usize| {
        let mut names = String::new();
        for index in 0..count {
            names.push_str(&format!(
                "(a{index}) << /Type /Foo /F (a{index}) /UF (a{index}) /EF << /F 5 0 R >> >> "
            ));
        }
        file(
            Some(metadata(&claim(1, ""))),
            &format!("/Names << /EmbeddedFiles << /Names [{names}] >> >>"),
            "",
            &[stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text")],
            "",
        )
    };
    let shared = |count: usize| {
        let mut specs = String::new();
        for index in 0..count {
            specs.push_str(&format!("<< /F (a{index}) /UF (a{index}) /EF 6 0 R >> "));
        }
        // The common `/EF` grows with the number of specifications: scanning it on each one is
        // quadratic.
        let ef: String = (0..count / 5)
            .map(|index| format!("/K{index} 2 0 R "))
            .collect();
        file(
            Some(metadata(&claim(1, ""))),
            &format!("/X [{specs}]"),
            "",
            &[
                stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
                format!("<< {ef} /F 5 0 R >>").into_bytes(),
            ],
            "",
        )
    };
    for (name, build, small, large) in [
        ("tree", &tree as &dyn Fn(usize) -> Vec<u8>, 2_000, 40_000),
        (
            "shared",
            &shared as &dyn Fn(usize) -> Vec<u8>,
            1_000,
            10_000,
        ),
    ] {
        let sizes: [usize; 2] = [small, large];
        let files = sizes.map(build);
        let [small, large] = cpu_time::least(cpu_time::ROUNDS, |index| {
            let count = sizes[index];
            let (spent, report) = cpu_time::spent(|| report(&files[index], &A1B));
            let found = report
                .findings
                .iter()
                .filter(|finding| finding.rule == "pdfa1:6.1.11-1")
                .count();
            assert_eq!(found, count, "{name}: {:?}", report.unchecked);
            spent
        });
        println!("{name}: {small:?} → {large:?}");
        assert!(
            large < small * 40 + std::time::Duration::from_secs(1),
            "{name}: {small:?} → {large:?}"
        );
    }
}

/// Thousands of direct specifications in the indirect `/AF` array of the catalog (part 3) — the
/// comparison with the found specifications is linear, no panics; each is recognized by place
/// (`/Type /Foo`) and linked with `/AF`.
#[test]
fn many_direct_af_specs_stay_linear() {
    let build = |count: usize| {
        let specs: String = (0..count)
            .map(|index| {
                format!("<< /Type /Foo /F (a{index}) /UF (a{index}) /EF << /F 5 0 R >> >> ")
            })
            .collect();
        file(
            Some(metadata(&claim(3, ""))),
            "/AF 6 0 R",
            "",
            &[
                stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
                format!("[{specs}]").into_bytes(),
            ],
            "",
        )
    };
    let sizes = [1_000usize, 10_000];
    let files = sizes.map(build);
    let [small, large] = cpu_time::least(cpu_time::ROUNDS, |index| {
        let count = sizes[index];
        let (spent, report) = cpu_time::spent(|| report(&files[index], &A3B));
        let count_of = |rule: &str| {
            report
                .findings
                .iter()
                .filter(|finding| finding.rule == rule)
                .count()
        };
        // No `/AFRelationship` — on every one; not an element of `/AF` — on none.
        assert_eq!(count_of("pdfa3:6.8-3"), count, "{:?}", report.unchecked);
        assert_eq!(count_of("pdfa3:6.8-4"), 0);
        spent
    });
    println!("{small:?} → {large:?}");
    assert!(
        large < small * 40 + std::time::Duration::from_secs(1),
        "{small:?} → {large:?}"
    );
}

/// Non-interference and determinism (check 9): two checks of one file — one report.
#[test]
fn reports_are_deterministic() {
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let first = report(&case.files[index], part);
            let second = report(&case.files[index], part);
            assert_eq!(format!("{first:?}"), format!("{second:?}"), "{}", case.name);
        }
    }
}

/// A check with the ceilings of steps `items` and of decompression `decoded`.
fn limited(bytes: &[u8], part: &'static Part, items: u64, decoded: u64) -> Report {
    let mut options = Options {
        part: Some(part),
        ..Options::default()
    };
    options.limits.ceiling.items = items;
    options.limits.ceiling.decoded = decoded;
    check_bytes(Bytes::from(bytes.to_vec()), &options).expect("check")
}

/// P2a rules of part `part` with a tail from `tails` or a start from `prefixes`.
fn group(part: &'static Part, tails: &[&str], prefixes: &[&str]) -> Vec<&'static str> {
    p2a_rules(part)
        .into_iter()
        .filter(|rule| {
            let tail = tail(rule);
            tails.contains(&tail) || prefixes.iter().any(|prefix| tail.starts_with(prefix))
        })
        .collect()
}

/// The packet rules of row 44 and the rules of rows 46, 47 by the catalog packet.
fn packet_and_claim(part: &'static Part) -> (Vec<&'static str>, Vec<&'static str>) {
    if std::ptr::eq(part, &A1B) {
        (
            group(part, &["6.7.5-1", "6.7.5-2", "6.7.9-1"], &[]),
            group(part, &[], &["6.7.3-", "6.7.11-"]),
        )
    } else {
        (
            group(part, &["6.6.2.1-2", "6.6.2.1-3", "6.6.2.1-4"], &[]),
            group(part, &[], &["6.6.4-"]),
        )
    }
}

/// Rules `rules` are all 'unchecked' with cause `cause`; there are no other P2a `unchecked`.
fn assert_unchecked(
    report: &Report,
    part: &'static Part,
    rules: &[&str],
    cause: Cause,
    what: &str,
) {
    for rule in rules {
        let causes: Vec<Cause> = report
            .unchecked
            .iter()
            .filter(|item| item.rule == *rule)
            .map(|item| item.cause)
            .collect();
        assert!(
            !causes.is_empty() && causes.iter().all(|found| *found == cause),
            "{what}: {rule} — {causes:?} instead of {cause:?}"
        );
    }
    let others: Vec<_> = report
        .unchecked
        .iter()
        .filter(|item| p2a_rules(part).contains(&item.rule) && !rules.contains(&item.rule))
        .map(|item| (item.rule, item.reason.clone()))
        .collect();
    assert!(others.is_empty(), "{what}: extra 'unchecked' {others:?}");
}

/// A packet with the claim of part `n` and property `ex:p` of `children` empty fields, each of its
/// own name.
fn wide(n: u8, children: usize) -> Vec<u8> {
    let inner: String = (0..children).map(|at| format!("<ex:a{at}/>")).collect();
    claim(
        n,
        &format!(
            "<rdf:Description rdf:about=\"\" xmlns:ex=\"http://example.org/ns/\">\
             <ex:p>{inner}</ex:p></rdf:Description>"
        ),
    )
}

/// Check 7: a packet at `XMP_NODES`. With 64 fewer `<` signs than the limit the packet is read (the
/// packet rules are checked); with one more — the engine limit: the packet and claim rules are
/// 'unchecked' (`Engine`), no violations.
#[test]
fn packet_at_node_limit() {
    let limit = ifpdf_xmp::XMP_NODES as usize;
    let fixed = wide(2, 0).iter().filter(|&&byte| byte == b'<').count();
    let under = with_packet(&wide(2, limit - 64 - fixed));
    let below = report(&under, &A2B);
    assert_eq!(ours(&below, &A2B), BTreeSet::new());
    assert_unchecked(&below, &A2B, &[], Cause::Engine, "below the limit");
    let over = with_packet(&wide(2, limit + 1 - fixed));
    let above = report(&over, &A2B);
    assert_eq!(ours(&above, &A2B), BTreeSet::new());
    let (packet, claim) = packet_and_claim(&A2B);
    let all: Vec<&str> = packet.into_iter().chain(claim).collect();
    assert_unchecked(&above, &A2B, &all, Cause::Engine, "beyond the limit");
}

/// A packet with the claim of part `n` and property `ex:p` of nesting `depth` (`rdf:parseType`).
fn deep(n: u8, depth: usize) -> Vec<u8> {
    let open = "<ex:p rdf:parseType=\"Resource\">".repeat(depth);
    let close = "</ex:p>".repeat(depth);
    claim(
        n,
        &format!(
            "<rdf:Description rdf:about=\"\" xmlns:ex=\"http://example.org/ns/\">\
             {open}{close}</rdf:Description>"
        ),
    )
}

/// Check 7: deeper than `XMP_DEPTH` the model is cut — the rules of rows 46, 47 are 'unchecked'
/// (`Engine`), the packet rules of row 44 are by the packet (the shape is right: note
/// `pdfa.rdf_shape`); 10 levels shallower than the limit there is no 'unchecked'.
#[test]
fn deep_packet_cuts_claim_rules() {
    for (index, part) in PARTS.into_iter().enumerate() {
        let n = u8::try_from(index + 1).unwrap();
        let shallow = report(&with_packet(&deep(n, ifpdf_xmp::XMP_DEPTH - 10)), part);
        assert_eq!(ours(&shallow, part), BTreeSet::new(), "{}", part.name);
        assert_unchecked(&shallow, part, &[], Cause::Engine, "below the limit");
        let cut = report(&with_packet(&deep(n, ifpdf_xmp::XMP_DEPTH + 10)), part);
        assert_eq!(ours(&cut, part), BTreeSet::new(), "{}", part.name);
        let (_, claim) = packet_and_claim(part);
        assert_unchecked(&cut, part, &claim, Cause::Engine, "deeper than the limit");
        let shape = cut
            .notes
            .iter()
            .filter(|note| note.code == "pdfa.rdf_shape")
            .count();
        assert_eq!(
            shape, 1,
            "{}: the shape of the packet is checked",
            part.name
        );
    }
}

/// A metadata stream with Flate compression and packet `packet`.
fn flate_metadata(packet: &[u8]) -> Vec<u8> {
    stream(
        "/Type /Metadata /Subtype /XML /Filter /FlateDecode",
        &ifpdf_cos::testing::zlib(packet),
    )
}

/// Check 7: a bomb in the catalog metadata stream — beyond `ceiling.decoded` the packet and claim
/// rules are 'unchecked' (`Engine`), the stream rules (by the dictionary) are checked.
#[test]
fn metadata_bomb_is_unchecked() {
    for (index, part) in PARTS.into_iter().enumerate() {
        let n = u8::try_from(index + 1).unwrap();
        let bomb = claim(n, &" ".repeat(1 << 20));
        let bytes = file(Some(flate_metadata(&bomb)), "", "", &[], "");
        let report = limited(&bytes, part, u64::MAX, 64 << 10);
        // Part 1: the catalog metadata stream has `/Filter` — 6.7.2-2 (by the dictionary).
        let filtered: BTreeSet<String> = if n == 1 {
            BTreeSet::from(["6.7.2-2".to_owned()])
        } else {
            BTreeSet::new()
        };
        assert_eq!(ours(&report, part), filtered, "{}", part.name);
        let (packet, claim) = packet_and_claim(part);
        let all: Vec<&str> = packet.into_iter().chain(claim).collect();
        assert_unchecked(&report, part, &all, Cause::Engine, part.name);
        let free = limited(&bytes, part, u64::MAX, u64::MAX);
        assert_unchecked(&free, part, &[], Cause::Engine, "without a ceiling");
    }
}

/// Check 7: a stream is decompressed once. The catalog packet (4) and the packet of stream 5 are
/// `size` bytes each; both streams are mentioned once more. A ceiling of 2.5 × `size` suffices
/// (each stream is decompressed once); at 1.5 × `size` the packet of stream 5 is 'unchecked'.
#[test]
fn each_stream_is_unpacked_once() {
    let packet = claim(2, &" ".repeat(100_000));
    let size = packet.len() as u64;
    let bytes = file(
        Some(flate_metadata(&packet)),
        "/X [<< /Metadata 5 0 R >> << /Metadata 4 0 R >>]",
        "/Metadata 5 0 R",
        &[flate_metadata(&packet)],
        "",
    );
    let enough = limited(&bytes, &A2B, u64::MAX, size * 5 / 2);
    assert_eq!(ours(&enough, &A2B), BTreeSet::new());
    assert_unchecked(&enough, &A2B, &[], Cause::Engine, "2,5 × size");
    let short = limited(&bytes, &A2B, u64::MAX, size * 3 / 2);
    assert_eq!(ours(&short, &A2B), BTreeSet::new());
    let (packet_rules, _) = packet_and_claim(&A2B);
    assert_unchecked(&short, &A2B, &packet_rules, Cause::Engine, "1,5 × size");
}

/// An attached file of part 2 (a stream with `dict` and data `data`) with object number `6 + 2 ×
/// index`.
fn attachments(count: usize, dict: &str, data: &[u8]) -> Vec<u8> {
    let mut names = String::new();
    let mut af = String::new();
    let mut extra = Vec::new();
    for index in 0..count {
        let spec = 5 + 2 * index;
        names.push_str(&format!("(a{index}) {spec} 0 R "));
        af.push_str(&format!("{spec} 0 R "));
        extra.push(
            format!("<< /Type /Filespec {SPEC} /EF << /F {} 0 R >> >>", spec + 1).into_bytes(),
        );
        extra.push(stream(&format!("/Type /EmbeddedFile {dict}"), data));
    }
    file(
        Some(metadata(&claim(2, ""))),
        &format!("/Names << /EmbeddedFiles << /Names [{names}] >> >> /AF [{af}]"),
        "",
        &extra,
        "",
    )
}

/// Check 7: a bomb in an attached file of part 2 — beyond `ceiling.decoded` 6.8-5 is 'unchecked'
/// (`Engine`); without the ceiling the same file is decompressed and is not PDF — a violation.
#[test]
fn attachment_bomb_is_unchecked() {
    let data = ifpdf_cos::testing::zlib(&vec![b' '; 4 << 20]);
    let bytes = attachments(1, "/Subtype /application#2Fpdf /Filter /FlateDecode", &data);
    let report = limited(&bytes, &A2B, u64::MAX, 1 << 20);
    assert_eq!(ours(&report, &A2B), BTreeSet::new());
    assert_unchecked(&report, &A2B, &["pdfa2:6.8-5"], Cause::Engine, "бомба");
    let free = limited(&bytes, &A2B, u64::MAX, u64::MAX);
    assert_eq!(ours(&free, &A2B), BTreeSet::from(["6.8-5".to_owned()]));
}

/// Check 7: N attached PDFs, each with a bomb in the packet larger than `XMP_BUDGET` with a part 3
/// claim (a read packet would give a 6.8-5 violation): the common decompression budget runs out —
/// 6.8-5 is 'unchecked' (`Engine`), no violations; the time is linear in the file size (100
/// attachments — not more than 15 × the time of 10: decompression does not grow with the number of
/// bombs).
#[test]
fn nested_packet_bombs_share_the_budget() {
    let bomb = claim(3, &" ".repeat(ifpdf_xmp::XMP_BUDGET + (1 << 20)));
    let nested = pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
            flate_metadata(&bomb),
        ],
        ID,
    );
    let ceiling = 2 * ifpdf_xmp::XMP_BUDGET as u64 + (8 << 20);
    let sizes = [10usize, 100];
    let files = sizes.map(|count| attachments(count, "/Subtype /application#2Fpdf", &nested));
    let [few, many] = cpu_time::least(cpu_time::ROUNDS, |index| {
        let count = sizes[index];
        let (elapsed, report) = cpu_time::spent(|| limited(&files[index], &A2B, u64::MAX, ceiling));
        assert_eq!(ours(&report, &A2B), BTreeSet::new(), "{count}");
        assert_unchecked(
            &report,
            &A2B,
            &["pdfa2:6.8-5"],
            Cause::Engine,
            "packet bombs",
        );
        elapsed
    });
    println!("packet bombs of embedded PDFs: 10 — {few:?}, 100 — {many:?}");
    assert!(
        many < few * 15 + std::time::Duration::from_secs(1),
        "{few:?} → {many:?}"
    );
}

/// Check 7: a traversal of the reachable cut off by the step ceiling (`Engine`) or by a broken
/// object (`File`) — the P2a traversal rules are 'unchecked' with this cause, not a silent skip.
#[test]
fn cut_walk_is_unchecked() {
    let dicts: String = (0..200)
        .map(|index| format!("{} 0 R ", 7 + index))
        .collect();
    let mut extra = vec![
        format!("<< /Type /Filespec {SPEC} /EF << /F 6 0 R >> >>").into_bytes(),
        stream("/Type /EmbeddedFile /Subtype /text#2Fplain", b"hello"),
    ];
    extra.extend((0..200).map(|_| b"<< /A 1 >>".to_vec()));
    let names = "/Names << /EmbeddedFiles << /Names [(a) 5 0 R] >> >> /AF [5 0 R]";
    let walk = |part: &'static Part| -> Vec<&'static str> {
        let (packet, _) = packet_and_claim(part);
        let lines = group(part, &["6.8-1", "6.8-2", "6.8-3", "6.8-4", "6.8-5"], &[]);
        if std::ptr::eq(part, &A1B) {
            group(part, &["6.1.11-1"], &[])
        } else {
            packet.into_iter().chain(lines).collect()
        }
    };
    for (index, part) in PARTS.into_iter().enumerate() {
        let n = u8::try_from(index + 1).unwrap();
        let wide = file(
            Some(metadata(&claim(n, ""))),
            &format!("{names} /X [{dicts}]"),
            "",
            &extra,
            "",
        );
        let free = limited(&wide, part, u64::MAX, u64::MAX);
        assert_unchecked(&free, part, &[], Cause::Engine, "without a ceiling");
        let cut = limited(&wide, part, 100, u64::MAX);
        assert_unchecked(&cut, part, &walk(part), Cause::Engine, "step ceiling");
        // A key without a value: the file opens, object 7 is not parsed.
        let mut broken_extra = extra.clone();
        broken_extra[2] = b"<< /A >>".to_vec();
        let broken = file(
            Some(metadata(&claim(n, ""))),
            &format!("{names} /X [{dicts}]"),
            "",
            &broken_extra,
            "",
        );
        let report = limited(&broken, part, u64::MAX, u64::MAX);
        assert_unchecked(&report, part, &walk(part), Cause::File, "broken object");
    }
}

/// T33: the `/EmbeddedFiles` tree deeper than the traversal limit — the traversal is cut off: the
/// rules of row 48 and of the packet (as in `cut_walk_is_unchecked`) are 'unchecked' (`Engine`),
/// not a silent skip of the node (a specification with `/Type /Foo` in a leaf is otherwise not
/// seen).
#[test]
fn deep_names_tree_is_unchecked() {
    let depth = 70;
    let mut extra = vec![
        format!("<< /Type /Foo {SPEC} /EF << /F 6 0 R >> >>").into_bytes(),
        stream(&format!("/Type /EmbeddedFile {PLAIN}"), b"text"),
    ];
    extra.extend((0..depth).map(|level| format!("<< /Kids [{} 0 R] >>", 8 + level).into_bytes()));
    extra.push(b"<< /Names [(a) 5 0 R] >>".to_vec());
    for (index, part) in PARTS.into_iter().enumerate() {
        let n = u8::try_from(index + 1).unwrap();
        let bytes = file(
            Some(metadata(&claim(n, ""))),
            "/Names << /EmbeddedFiles 7 0 R >>",
            "",
            &extra,
            "",
        );
        let rules: Vec<&str> = if std::ptr::eq(part, &A1B) {
            group(part, &["6.1.11-1"], &[])
        } else {
            let (packet, _) = packet_and_claim(part);
            let lines = group(part, &["6.8-1", "6.8-2", "6.8-3", "6.8-4", "6.8-5"], &[]);
            packet.into_iter().chain(lines).collect()
        };
        let report = limited(&bytes, part, u64::MAX, u64::MAX);
        assert_unchecked(&report, part, &rules, Cause::Engine, "deep tree");
    }
}
