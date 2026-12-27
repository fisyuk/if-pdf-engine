//! The P2b-1 rules (descriptions of XMP extensions, row 45) on synthetics. The packets have no
//! properties of XMP schemas: only `pdfaid:*`, `pdfaExtension:schemas` and the descriptions of
//! their own schemas, so that P2b-2 does not change the totals. Relations:
//!
//! - our set of violated P2b-1 rules = the set the case is built for (parts 1–3);
//!   rules outside `DONE` of the table script are not compared (the mechanism discards their
//!   findings);
//! - 'unchecked' by the P2b-1 rules — exactly on the cases with a cause, and on all the rules;
//! - with veraPDF (`PDFE_VERAPDF`): our verdict on each pair 'file, P2b-1 rule' = the veraPDF
//!   verdict, except the pairs of the T rows (`EXCEPTIONS`); 'unchecked' is not compared.
//!
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::collections::BTreeSet;
use std::time::Instant;

use common::verapdf::verapdf_utc;
use common::{ID, metadata, packet, pdf};
use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
use ifpdf_conform::{Cause, Level, Options, Part, Report, Status};
use ifpdf_model::Bytes;
use ifpdf_pdfa::{A1B, A2B, A3B, RULES, check_bytes};

const PARTS: [&Part; 3] = [&A1B, &A2B, &A3B];

/// Violated rules of parts 1, 2, 3 (id tails).
type Rules = [Vec<String>; 3];

/// A case: name, a file for each part, the violated P2b-1 rules and the 'unchecked' cause, by part.
struct Case {
    name: &'static str,
    files: [Vec<u8>; 3],
    rules: Rules,
    cause: [Option<Cause>; 3],
    /// 'Unchecked' only for the description rules (6.6.2.3.2, 6.6.2.3.3; part 1 — 6.7.8): the
    /// container shape is outside the model (rollback 1), the properties are decided.
    descriptions_only: bool,
    /// 'Unchecked' of individual rules (id tail, cause) by part — beyond `cause`.
    unchecked: [Vec<(String, Cause)>; 3],
}

/// A rule of the extension descriptions (not a property rule).
fn is_description(rule: &str) -> bool {
    let tail = tail(rule);
    ["6.6.2.3.2-", "6.6.2.3.3-", "6.7.8-"]
        .iter()
        .any(|clause| tail.starts_with(clause))
}

fn case(name: &'static str, build: impl Fn(u8) -> Vec<u8>, rules: Rules) -> Case {
    Case {
        name,
        files: [build(1), build(2), build(3)],
        rules,
        cause: [None; 3],
        descriptions_only: false,
        unchecked: [Vec::new(), Vec::new(), Vec::new()],
    }
}

/// 'Unchecked' of rules `rules` with cause `Engine`.
fn engine(rules: Rules) -> [Vec<(String, Cause)>; 3] {
    rules.map(|part| part.into_iter().map(|rule| (rule, Cause::Engine)).collect())
}

fn none() -> Rules {
    [Vec::new(), Vec::new(), Vec::new()]
}

/// A field rule with check number `check` (parts 2/3 — 6.6.2.3.3; part 1 — 1 more in 6.7.8).
fn field(check: u8) -> Rules {
    let two = vec![format!("6.6.2.3.3-{check}")];
    [vec![format!("6.7.8-{}", check + 1)], two.clone(), two]
}

/// An extra field.
fn extra() -> Rules {
    let two = vec!["6.6.2.3.2-1".to_owned()];
    [vec!["6.7.8-1".to_owned()], two.clone(), two]
}

/// A container.
fn container() -> Rules {
    let two = vec!["6.6.2.3.3-1".to_owned()];
    [vec!["6.7.8-2".to_owned()], two.clone(), two]
}

/// A union of rule sets.
fn join(sets: &[Rules]) -> Rules {
    let mut out = none();
    for set in sets {
        for (index, rules) in set.iter().enumerate() {
            out[index].extend(rules.iter().cloned());
        }
    }
    out
}

/// 'Property described': 6.6.2.3.1-1 (part 1 — 6.7.9-2).
fn described() -> Rules {
    let two = vec!["6.6.2.3.1-1".to_owned()];
    [vec!["6.7.9-2".to_owned()], two.clone(), two]
}

/// A UTF-8 packet: 6.6.2.1-5 (part 1 has no rule; T38).
fn utf8() -> Rules {
    let two = vec!["6.6.2.1-5".to_owned()];
    [Vec::new(), two.clone(), two]
}

/// Correctness of the packet: 6.6.2.1-4; part 1 — 6.7.9-1.
fn shape_rule() -> Rules {
    let two = vec!["6.6.2.1-4".to_owned()];
    [vec!["6.7.9-1".to_owned()], two.clone(), two]
}

/// Value type: 6.6.2.3.1-2 (part 1 — 6.7.9-3).
fn typed() -> Rules {
    let two = vec!["6.6.2.3.1-2".to_owned()];
    [vec!["6.7.9-3".to_owned()], two.clone(), two]
}

const RIGHTS: (&str, &str) = ("xmpRights", "http://ns.adobe.com/xap/1.0/rights/");
const TIFF: (&str, &str) = ("tiff", "http://ns.adobe.com/tiff/1.0/");
const XMP: (&str, &str) = ("xmp", "http://ns.adobe.com/xap/1.0/");
const MM: (&str, &str) = ("xmpMM", "http://ns.adobe.com/xap/1.0/mm/");
const TPG: (&str, &str) = ("xmpTPg", "http://ns.adobe.com/xap/1.0/t/pg/");
const EVENT: &str = "http://ns.adobe.com/xap/1.0/sType/ResourceEvent#";

/// `xmpTPg:MaxPageSize` (Dimensions) with field namespace `uri`.
fn dimensions(uri: &str) -> String {
    format!(
        "<xmpTPg:MaxPageSize rdf:parseType=\"Resource\" xmlns:stDim=\"{uri}\">\
         <stDim:w>1</stDim:w><stDim:h>2</stDim:h><stDim:unit>inch</stDim:unit>\
         </xmpTPg:MaxPageSize>"
    )
}

/// `xmpTPg:Fonts` (Bag Font) with field namespace `uri`.
fn fonts(uri: &str) -> String {
    format!(
        "<xmpTPg:Fonts xmlns:stFnt=\"{uri}\"><rdf:Bag><rdf:li rdf:parseType=\"Resource\">\
         <stFnt:fontName>F</stFnt:fontName><stFnt:composite>False</stFnt:composite>\
         </rdf:li></rdf:Bag></xmpTPg:Fonts>"
    )
}

/// A case with a predefined property `body` of namespace `ns`: `wrong` — -2 in all parts.
fn value_case(name: &'static str, ns: (&str, &str), body: &str, wrong: bool) -> Case {
    whole(name, props(ns, body), if wrong { typed() } else { none() })
}

/// Part 1 only.
fn only_one(rules: Rules) -> Rules {
    let [one, _, _] = rules;
    [one, Vec::new(), Vec::new()]
}

/// The Dublin Core namespace and the described namespace `ex` of a satisfying description.
const DC: (&str, &str) = ("dc", "http://purl.org/dc/elements/1.1/");
const EX: (&str, &str) = ("ex", "http://example.com/ns/ex/");

/// Property `ex:where` of a satisfying type `Point` (field `x` — `Text`).
const WHERE: &str = "<ex:where rdf:parseType=\"Resource\">\
    <point:x xmlns:point=\"http://example.com/ns/point#\">1</point:x></ex:where>";

/// An `rdf:Description` with properties `body` of a namespace (prefix, URI).
fn props((prefix, uri): (&str, &str), body: &str) -> String {
    format!("<rdf:Description rdf:about=\"\" xmlns:{prefix}=\"{uri}\">{body}</rdf:Description>")
}

/// Parts 2/3 only: a description outside the catalog packet (part 1 — the catalog packet only,
/// T31).
fn pages(rules: Rules) -> Rules {
    let [_, two, three] = rules;
    [Vec::new(), two, three]
}

const NS: &str = "xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
    xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" \
    xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\" \
    xmlns:pdfaType=\"http://www.aiim.org/pdfa/ns/type#\" \
    xmlns:pdfaField=\"http://www.aiim.org/pdfa/ns/field#\"";

const FIELD: &str = "<rdf:li rdf:parseType=\"Resource\"><pdfaField:name>x</pdfaField:name>\
    <pdfaField:valueType>Text</pdfaField:valueType>\
    <pdfaField:description>Field x</pdfaField:description></rdf:li>";

const PROPERTY: &str = "<rdf:li rdf:parseType=\"Resource\">\
    <pdfaProperty:name>where</pdfaProperty:name>\
    <pdfaProperty:valueType>Point</pdfaProperty:valueType>\
    <pdfaProperty:category>external</pdfaProperty:category>\
    <pdfaProperty:description>Property where</pdfaProperty:description></rdf:li>";

/// A `pdfaType:field` block of type `Point`.
fn type_fields() -> String {
    format!("<pdfaType:field><rdf:Seq>{FIELD}</rdf:Seq></pdfaType:field>")
}

/// An edit: property `where` is described by type `Dimensions` (a predefined one).
const DESCRIBED_DIMENSIONS: (&str, &str) = (
    "<pdfaProperty:valueType>Point</pdfaProperty:valueType>",
    "<pdfaProperty:valueType>Dimensions</pdfaProperty:valueType>",
);

/// A satisfying description of an own type `Point`.
fn value_type() -> String {
    format!(
        "<rdf:li rdf:parseType=\"Resource\"><pdfaType:type>Point</pdfaType:type>\
         <pdfaType:namespaceURI>http://example.com/ns/point#</pdfaType:namespaceURI>\
         <pdfaType:prefix>point</pdfaType:prefix>\
         <pdfaType:description>Type Point</pdfaType:description>\
         {}</rdf:li>",
        type_fields()
    )
}

/// A `pdfaSchema:property` block.
fn property_block() -> String {
    format!("<pdfaSchema:property><rdf:Seq>{PROPERTY}</rdf:Seq></pdfaSchema:property>")
}

/// A `pdfaSchema:valueType` block.
fn value_type_block() -> String {
    format!(
        "<pdfaSchema:valueType><rdf:Seq>{}</rdf:Seq></pdfaSchema:valueType>",
        value_type()
    )
}

/// A satisfying description of schema `http://example.com/ns/ex/`.
fn schema() -> String {
    format!(
        "<rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Example</pdfaSchema:schema>\
         <pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>\
         <pdfaSchema:prefix>ex</pdfaSchema:prefix>{}{}</rdf:li>",
        property_block(),
        value_type_block()
    )
}

/// An `rdf:Description` with container `pdfaExtension:schemas`, the value is `value`.
fn holder(value: &str) -> String {
    format!(
        "<rdf:Description rdf:about=\"\" {NS}>\
         <pdfaExtension:schemas>{value}</pdfaExtension:schemas></rdf:Description>"
    )
}

/// A satisfying container with one description.
fn extension() -> String {
    holder(&format!("<rdf:Bag>{}</rdf:Bag>", schema()))
}

/// A case: `pdfaProperty:valueType` of property `where` is `written`.
fn property_type(name: &'static str, written: &str, rules: Rules) -> Case {
    ext(
        name,
        &[(
            "<pdfaProperty:valueType>Point</pdfaProperty:valueType>",
            &format!("<pdfaProperty:valueType>{written}</pdfaProperty:valueType>"),
        )],
        rules,
    )
}

/// A case: `pdfaField:valueType` of field `x` of type `Point` is `written`.
fn field_type(name: &'static str, written: &str, rules: Rules) -> Case {
    ext(
        name,
        &[(
            "<pdfaField:valueType>Text</pdfaField:valueType>",
            &format!("<pdfaField:valueType>{written}</pdfaField:valueType>"),
        )],
        rules,
    )
}

/// A satisfying description of schema `http://example.com/ns/other/` with its own type `Other`.
fn other_schema() -> String {
    format!(
        "<rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Other</pdfaSchema:schema>\
         <pdfaSchema:namespaceURI>http://example.com/ns/other/</pdfaSchema:namespaceURI>\
         <pdfaSchema:prefix>other</pdfaSchema:prefix>\
         <pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType=\"Resource\">\
         <pdfaProperty:name>p</pdfaProperty:name>\
         <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
         <pdfaProperty:category>external</pdfaProperty:category>\
         <pdfaProperty:description>Property p</pdfaProperty:description></rdf:li></rdf:Seq>\
         </pdfaSchema:property><pdfaSchema:valueType><rdf:Seq>{}</rdf:Seq>\
         </pdfaSchema:valueType></rdf:li>",
        value_type().replace("<pdfaType:type>Point<", "<pdfaType:type>Other<")
    )
}

/// A page container: schema `ex` (or `page`, if `other`) with a property of type `Point`, without
/// own types.
fn page_schema(other: bool) -> String {
    let mut schema = schema().replace(&value_type_block(), "");
    if other {
        schema = schema.replace("http://example.com/ns/ex/", "http://example.com/ns/page/");
    }
    format!("<rdf:Bag>{schema}</rdf:Bag>")
}

/// A satisfying container with 'substring → replacement' edits (each substring exactly once).
fn edited(edits: &[(&str, &str)]) -> String {
    let mut text = extension();
    for (from, to) in edits {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text = text.replacen(from, to, 1);
    }
    text
}

/// A claim of part `n` by elements, without `dc:format`.
fn claim(n: u8) -> String {
    format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\
         <pdfaid:part>{n}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>\
         </rdf:Description>"
    )
}

/// The catalog packet of part `n`: the claim and `body`.
fn catalog_packet(n: u8, body: &str) -> Vec<u8> {
    packet(&format!("{}\n{body}", claim(n)))
}

/// Catalog (1) with `/Metadata` 4 (stream `catalog`), `/Pages` (2), page (3) with `/Metadata` 5
/// (stream `page`, if there is one).
fn build(catalog: Vec<u8>, page: Option<Vec<u8>>) -> Vec<u8> {
    let link = if page.is_some() {
        "/Metadata 5 0 R"
    } else {
        ""
    };
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] {link} >>").into_bytes(),
        catalog,
    ];
    objects.extend(page);
    pdf(&objects, ID)
}

/// Catalog (1) with `/Metadata` 4 (stream `catalog`), `/Pages` (2) with two pages (3 and 6), the
/// pages have `/Metadata` 5 (`first`) and 7 (`second`).
fn build_two(catalog: Vec<u8>, first: Vec<u8>, second: Vec<u8>) -> Vec<u8> {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Metadata 5 0 R >>".to_vec(),
        catalog,
        first,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Metadata 7 0 R >>".to_vec(),
        second,
    ];
    pdf(&objects, ID)
}

/// A file of part `n`: the catalog packet is the claim and `catalog`; the page packet is `page`.
fn file(n: u8, catalog: &str, page: Option<&str>) -> Vec<u8> {
    build(
        metadata(&catalog_packet(n, catalog)),
        page.map(|body| metadata(&packet(body))),
    )
}

/// A case with an edited container in the catalog packet.
fn ext(name: &'static str, edits: &[(&str, &str)], rules: Rules) -> Case {
    let body = edited(edits);
    case(name, move |n| file(n, &body, None), rules)
}

/// A case with container `body` in the catalog packet.
fn whole(name: &'static str, body: String, rules: Rules) -> Case {
    case(name, move |n| file(n, &body, None), rules)
}

/// A `/Metadata` stream with data `data` and `/Filter /FlateDecode` that do not decompress.
fn broken_flate() -> Vec<u8> {
    let data = b"not a zlib stream";
    let mut body = format!(
        "<< /Type /Metadata /Subtype /XML /Filter /FlateDecode /Length {} >>\nstream\n",
        data.len()
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

/// A conversion of the bytes of a UTF-8 packet.
type Encode = fn(&[u8]) -> Vec<u8>;

/// T38 encodings (recognition without a rule; the veraPDF verdict on 6.6.2.1-5 is a measurement for
/// P2b-2): the name and the conversion of the bytes of a UTF-8 packet.
fn encodings() -> Vec<(&'static str, Encode)> {
    fn utf16(bytes: &[u8], big: bool, mark: bool) -> Vec<u8> {
        let text = std::str::from_utf8(bytes).expect("UTF-8");
        let mut out = Vec::new();
        if mark {
            out.extend_from_slice(if big { &[0xFE, 0xFF] } else { &[0xFF, 0xFE] });
        }
        for unit in text.encode_utf16() {
            out.extend_from_slice(&if big {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            });
        }
        out
    }
    /// UCS-4 with byte order `order` (byte indices big-endian; XML 1.0, Annex F.1).
    fn ucs4(bytes: &[u8], order: [usize; 4]) -> Vec<u8> {
        let text = std::str::from_utf8(bytes).expect("UTF-8");
        text.chars()
            .flat_map(|symbol| order.map(|at| u32::from(symbol).to_be_bytes()[at]))
            .collect()
    }
    fn declared(bytes: &[u8], name: &str) -> Vec<u8> {
        let mut out = format!("<?xml version=\"1.0\" encoding=\"{name}\"?>").into_bytes();
        out.extend_from_slice(bytes);
        out
    }
    vec![
        ("utf16be_mark", |b| utf16(b, true, true)),
        ("utf16le_mark", |b| utf16(b, false, true)),
        ("utf8_mark", |b| [&[0xEF, 0xBB, 0xBF][..], b].concat()),
        ("latin1_declared", |b| declared(b, "ISO-8859-1")),
        ("utf8_declared", |b| declared(b, "utf-8")),
        ("declared_after_xpacket", |b| {
            let text = std::str::from_utf8(b).expect("UTF-8");
            let (head, tail) = text.split_once("?>").expect("packet header");
            format!("{head}?><?xml version=\"1.0\" encoding=\"UTF-16\"?>{tail}").into_bytes()
        }),
        ("utf16be_bare", |b| utf16(b, true, false)),
        ("utf32be_bare", |b| {
            let text = std::str::from_utf8(b).expect("UTF-8");
            text.chars()
                .flat_map(|symbol| u32::from(symbol).to_be_bytes())
                .collect()
        }),
        ("ucs4_2143", |b| ucs4(b, [1, 0, 3, 2])),
        ("ucs4_3412", |b| ucs4(b, [2, 3, 0, 1])),
        ("latin1_bytes", |b| {
            let text = std::str::from_utf8(b).expect("UTF-8");
            let mut out = Vec::new();
            let marked = text.replacen("Type Point", "Type Point \u{e9}", 1);
            for symbol in marked.chars() {
                // Latin-1: U+00E9 is one byte E9; the rest of the packet is ASCII or the U+FEFF of
                // the header, which stays UTF-8.
                if symbol == '\u{e9}' {
                    out.push(0xE9);
                } else {
                    let mut buffer = [0; 4];
                    out.extend_from_slice(symbol.encode_utf8(&mut buffer).as_bytes());
                }
            }
            out
        }),
    ]
}

fn cases() -> Vec<Case> {
    let mut cases = vec![
        // Row 'descriptions, container': 6.6.2.3.2-1, 6.6.2.3.3-1; part 1 — 6.7.8-1, -2.
        ext("good", &[], none()),
        ext(
            "container_prefix",
            &[
                (
                    "<pdfaExtension:schemas>",
                    "<pdfaext:schemas xmlns:pdfaext=\"http://www.aiim.org/pdfa/ns/extension/\">",
                ),
                ("</pdfaExtension:schemas>", "</pdfaext:schemas>"),
            ],
            container(),
        ),
        ext(
            "container_seq",
            &[
                (
                    "<pdfaExtension:schemas><rdf:Bag>",
                    "<pdfaExtension:schemas><rdf:Seq>",
                ),
                (
                    "</rdf:Bag></pdfaExtension:schemas>",
                    "</rdf:Seq></pdfaExtension:schemas>",
                ),
            ],
            container(),
        ),
        ext(
            "container_text_item",
            &[(
                "<pdfaExtension:schemas><rdf:Bag>",
                "<pdfaExtension:schemas><rdf:Bag><rdf:li>schema</rdf:li>",
            )],
            // An element that is not a structure — the container and all the fields of the schema
            // table.
            join(&[container(), field(2), field(3), field(4), field(5)]),
        ),
        whole("container_simple", holder("schemas"), container()),
        ext(
            "extra_schema_field",
            &[(
                "<pdfaSchema:prefix>ex</pdfaSchema:prefix>",
                "<pdfaSchema:prefix>ex</pdfaSchema:prefix><pdfaSchema:extra>e</pdfaSchema:extra>",
            )],
            extra(),
        ),
        ext(
            "extra_foreign_field",
            &[(
                "<pdfaProperty:description>Property where</pdfaProperty:description>",
                "<pdfaProperty:description>Property where</pdfaProperty:description>\
                 <ex:note xmlns:ex=\"http://example.com/ns/ex/\">n</ex:note>",
            )],
            extra(),
        ),
        ext(
            "extra_type_field",
            &[(
                "<pdfaType:prefix>point</pdfaType:prefix>",
                "<pdfaType:prefix>point</pdfaType:prefix><pdfaType:extra>e</pdfaType:extra>",
            )],
            extra(),
        ),
        ext(
            "extra_field_field",
            &[(
                "<pdfaField:description>Field x</pdfaField:description>",
                "<pdfaField:description>Field x</pdfaField:description>\
                 <pdfaField:extra>e</pdfaField:extra>",
            )],
            extra(),
        ),
        whole(
            "two_containers",
            format!("{}\n{}", extension(), extension()),
            none(),
        ),
        // Part 1: a description by the 2005 edition of ISO 19005-1 — `pdfaSchema` at the top level,
        // a URI without `#`, no container (T39): not a description, there are no P2b-1 rules; its
        // properties are neither predefined nor described — -1 (T40) in all parts.
        whole(
            "edition_2005",
            "<rdf:Description rdf:about=\"\" \
             xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema\" \
             xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property\">\
             <pdfaSchema:schema>Example</pdfaSchema:schema>\
             <pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>\
             <pdfaSchema:prefix>ex</pdfaSchema:prefix>\
             <pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType=\"Resource\">\
             <pdfaProperty:name>where</pdfaProperty:name>\
             <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
             <pdfaProperty:category>external</pdfaProperty:category>\
             <pdfaProperty:description>d</pdfaProperty:description></rdf:li></rdf:Seq>\
             </pdfaSchema:property></rdf:Description>"
                .to_owned(),
            described(),
        ),
        // 'Property described' (6.6.2.3.1-1; part 1 — 6.7.9-2; T40).
        whole(
            "property_dc_foo",
            props(DC, "<dc:foo>x</dc:foo>"),
            described(),
        ),
        whole(
            "property_unknown_namespace",
            props(("q", "http://example.com/ns/q/"), "<q:bar>x</q:bar>"),
            described(),
        ),
        whole(
            "property_described",
            format!("{}\n{}", extension(), props(EX, WHERE)),
            none(),
        ),
        case(
            "page_property_described_in_catalog",
            |n| file(n, &extension(), Some(&props(EX, WHERE))),
            none(),
        ),
        case(
            "page_property_other_namespace",
            |n| {
                file(
                    n,
                    &extension(),
                    Some(&props(
                        ("q", "http://example.com/ns/q/"),
                        "<q:where>x</q:where>",
                    )),
                )
            },
            pages(described()),
        ),
        // Value type (6.6.2.3.1-2; part 1 — 6.7.9-3; T41, A020).
        value_case(
            "value_boolean_lower",
            RIGHTS,
            "<xmpRights:Marked>true</xmpRights:Marked>",
            false,
        ),
        value_case(
            "value_integer_long",
            TIFF,
            &format!("<tiff:ImageWidth>{}</tiff:ImageWidth>", "1".repeat(40)),
            false,
        ),
        value_case(
            "value_date_no_tzd",
            XMP,
            "<xmp:CreateDate>2004-10-23T12:00:00</xmp:CreateDate>",
            false,
        ),
        value_case(
            "value_date_compact",
            XMP,
            "<xmp:CreateDate>20040101</xmp:CreateDate>",
            true,
        ),
        value_case(
            "value_rational_text",
            TIFF,
            "<tiff:XResolution>abc</tiff:XResolution>",
            false,
        ),
        value_case("value_mime_bare", DC, "<dc:format>pdf</dc:format>", true),
        value_case(
            "value_mime_params",
            DC,
            "<dc:format>application/pdf; x=y</dc:format>",
            false,
        ),
        value_case(
            "value_lang_alt_no_lang",
            DC,
            "<dc:title><rdf:Alt><rdf:li>x</rdf:li></rdf:Alt></dc:title>",
            true,
        ),
        value_case(
            "value_lang_alt_lang_on_alt",
            DC,
            "<dc:title><rdf:Alt xml:lang=\"x-default\"><rdf:li>x</rdf:li></rdf:Alt></dc:title>",
            true,
        ),
        // A qualified array: `bag Text` by `rdf:value` (ISO 16684-1, 7.8).
        value_case(
            "value_qualified_bag",
            DC,
            "<dc:subject rdf:parseType=\"Resource\">\
             <rdf:value><rdf:Bag><rdf:li>a</rdf:li></rdf:Bag></rdf:value>\
             <q:note xmlns:q=\"http://example.com/ns/q/\">n</q:note></dc:subject>",
            false,
        ),
        value_case(
            "value_qualified",
            DC,
            "<dc:format rdf:parseType=\"Resource\"><rdf:value>application/pdf</rdf:value>\
             <q:note xmlns:q=\"http://example.com/ns/q/\">n</q:note></dc:format>",
            false,
        ),
        // An own type `Point` is a structure: a simple value and a field of a foreign namespace —
        // -2.
        whole(
            "value_own_type_simple",
            format!("{}\n{}", extension(), props(EX, "<ex:where>1</ex:where>")),
            typed(),
        ),
        whole(
            "value_own_type_foreign_field",
            format!(
                "{}\n{}",
                extension(),
                props(
                    EX,
                    "<ex:where rdf:parseType=\"Resource\">\
                     <q:x xmlns:q=\"http://example.com/ns/q/\">1</q:x></ex:where>"
                )
            ),
            typed(),
        ),
        // T41, rollback 1: `xml:lang` only on the property element — the model does not see it, -2
        // for the property is 'unchecked' (`Engine`).
        Case {
            unchecked: engine(typed()),
            ..value_case(
                "value_lang_alt_lang_on_property",
                DC,
                "<dc:title xml:lang=\"x-default\"><rdf:Alt><rdf:li>x</rdf:li></rdf:Alt>\
                 </dc:title>",
                false,
            )
        },
        // `stEvt:changed` is a field outside ResourceEvent (XMP 2004, p. 65; 2005, p. 79).
        value_case(
            "value_event_changed",
            MM,
            &format!(
                "<xmpMM:History xmlns:stEvt=\"{EVENT}\"><rdf:Seq>\
                 <rdf:li rdf:parseType=\"Resource\"><stEvt:action>saved</stEvt:action>\
                 <stEvt:changed>/</stEvt:changed></rdf:li></rdf:Seq></xmpMM:History>"
            ),
            true,
        ),
        // The Dimensions URI (T17): the printed `http:ns.` — part 1 by the 2004 text and TN 0008;
        // parts 2/3 — only `http://`.
        whole(
            "value_dimensions_printed_uri",
            props(
                TPG,
                &dimensions("http:ns.adobe.com/xap/1.0/sType/Dimensions#"),
            ),
            pages(typed()),
        ),
        whole(
            "value_dimensions_uri",
            props(
                TPG,
                &dimensions("http://ns.adobe.com/xap/1.0/sType/Dimensions#"),
            ),
            none(),
        ),
        // The Font URI (T17, 2005 only): both spellings; part 1 has no property `xmpTPg:Fonts`
        // (-1).
        whole(
            "value_font_printed_uri",
            props(TPG, &fonts("http:ns.adobe.com/xap/1.0/sType/Font#")),
            only_one(described()),
        ),
        whole(
            "value_font_uri",
            props(TPG, &fonts("http://ns.adobe.com/xap/1.0/sType/Font#")),
            only_one(described()),
        ),
        // The Flash fields are not in `exif`: part 1 — the 2004 text does not name the field
        // namespace (T17).
        whole(
            "value_flash_foreign_field",
            props(
                ("exif", "http://ns.adobe.com/exif/1.0/"),
                "<exif:Flash rdf:parseType=\"Resource\" xmlns:q=\"http://example.com/ns/q/\">\
                 <q:Fired>True</q:Fired></exif:Flash>",
            ),
            pages(typed()),
        ),
        // An own type without fields is a simple value (T41).
        whole(
            "value_own_type_no_fields_simple",
            format!(
                "{}\n{}",
                edited(&[(&type_fields(), "")]),
                props(EX, "<ex:where>1</ex:where>")
            ),
            none(),
        ),
        whole(
            "value_own_type_no_fields_struct",
            format!("{}\n{}", edited(&[(&type_fields(), "")]), props(EX, WHERE)),
            typed(),
        ),
        // A described property with a predefined type: the type is from the text (Dimensions).
        whole(
            "value_described_dimensions",
            format!(
                "{}\n{}",
                edited(&[DESCRIBED_DIMENSIONS]),
                props(
                    EX,
                    "<ex:where rdf:parseType=\"Resource\" \
                     xmlns:stDim=\"http://ns.adobe.com/xap/1.0/sType/Dimensions#\">\
                     <stDim:w>1</stDim:w></ex:where>"
                )
            ),
            none(),
        ),
        whole(
            "value_described_dimensions_wrong",
            format!("{}\n{}", edited(&[DESCRIBED_DIMENSIONS]), props(EX, WHERE)),
            typed(),
        ),
        // A cycle of own types: field `x` of type `Point` is of type `Point`; recursion is by
        // value.
        whole(
            "value_own_type_cycle",
            format!(
                "{}\n{}",
                edited(&[(
                    "<pdfaField:valueType>Text</pdfaField:valueType>",
                    "<pdfaField:valueType>Point</pdfaField:valueType>",
                )]),
                props(
                    EX,
                    "<ex:where rdf:parseType=\"Resource\">\
                     <point:x rdf:parseType=\"Resource\" xmlns:point=\"http://example.com/ns/point#\">\
                     <point:x>1</point:x></point:x></ex:where>"
                )
            ),
            typed(),
        ),
        // `rdf:datatype` on one property (rollback 1): -2 for it is 'unchecked', the adjacent wrong
        // one is a violation.
        Case {
            unchecked: engine(typed()),
            ..value_case(
                "value_datatype_and_wrong_neighbour",
                XMP,
                "<xmp:CreatorTool rdf:datatype=\"http://www.w3.org/2001/XMLSchema#string\">x\
                 </xmp:CreatorTool><xmp:CreateDate>abc</xmp:CreateDate>",
                true,
            )
        },
        // TN 0008 'false friends': `pdf:Trapped` is in no text; `xmp:Label` only in 2005;
        // `xmpMM:InstanceID` — ISO 19005 (part 1 — Cor.2, 6.7.2) and 2005.
        whole(
            "property_pdf_trapped",
            props(
                ("pdf", "http://ns.adobe.com/pdf/1.3/"),
                "<pdf:Trapped>False</pdf:Trapped>",
            ),
            described(),
        ),
        whole(
            "property_xmp_label",
            props(
                ("xmp", "http://ns.adobe.com/xap/1.0/"),
                "<xmp:Label>x</xmp:Label>",
            ),
            only_one(described()),
        ),
        whole(
            "property_mm_instance",
            props(
                ("xmpMM", "http://ns.adobe.com/xap/1.0/mm/"),
                "<xmpMM:InstanceID>uuid:1</xmpMM:InstanceID>",
            ),
            none(),
        ),
        whole(
            "property_dm_album",
            props(
                ("xmpDM", "http://ns.adobe.com/xmp/1.0/DynamicMedia/"),
                "<xmpDM:album>x</xmpDM:album>",
            ),
            only_one(described()),
        ),
        // `exif:MakerNote` is in 2004 (p. 51), not in 2005.
        whole(
            "property_exif_maker_note",
            props(
                ("exif", "http://ns.adobe.com/exif/1.0/"),
                "<exif:MakerNote>x</exif:MakerNote>",
            ),
            pages(described()),
        ),
        // Row 'pdfaSchema fields': 6.6.2.3.3-2…-6; part 1 — 6.7.8-3…-7.
        ext(
            "no_schema",
            &[("<pdfaSchema:schema>Example</pdfaSchema:schema>", "")],
            field(2),
        ),
        ext(
            "no_schema_namespace",
            &[(
                "<pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>",
                "",
            )],
            join(&[field(3), field(8)]),
        ),
        ext(
            "no_schema_prefix",
            &[("<pdfaSchema:prefix>ex</pdfaSchema:prefix>", "")],
            field(4),
        ),
        ext("no_schema_property", &[(&property_block(), "")], field(5)),
        // No `pdfaSchema:valueType` is not a violation before P2b-2 (T39). No own types — `Point`
        // of property `where` is not defined (-8).
        ext(
            "no_schema_value_type",
            &[(&value_type_block(), "")],
            field(8),
        ),
        ext(
            "schema_foreign_prefix",
            &[(
                "<pdfaSchema:schema>Example</pdfaSchema:schema>",
                "<s:schema xmlns:s=\"http://www.aiim.org/pdfa/ns/schema#\">Example</s:schema>",
            )],
            field(2),
        ),
        // `rdf:resource` is a simple value (ISO 16684-1, 7.5; T39).
        ext(
            "schema_resource",
            &[(
                "<pdfaSchema:schema>Example</pdfaSchema:schema>",
                "<pdfaSchema:schema rdf:resource=\"http://example.com/schema\"/>",
            )],
            none(),
        ),
        // A qualified simple value is `rdf:value` (ISO 16684-1, 7.8).
        ext(
            "schema_qualified",
            &[(
                "<pdfaSchema:schema>Example</pdfaSchema:schema>",
                "<pdfaSchema:schema rdf:parseType=\"Resource\"><rdf:value>Example</rdf:value>\
                 <q:note xmlns:q=\"http://example.com/ns/q/\">n</q:note></pdfaSchema:schema>",
            )],
            none(),
        ),
        ext(
            "schema_namespace_struct",
            &[(
                "<pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>",
                "<pdfaSchema:namespaceURI rdf:parseType=\"Resource\">\
                 <q:uri xmlns:q=\"http://example.com/ns/q/\">u</q:uri></pdfaSchema:namespaceURI>",
            )],
            join(&[field(3), field(8)]),
        ),
        ext(
            "schema_prefix_repeated",
            &[(
                "<pdfaSchema:prefix>ex</pdfaSchema:prefix>",
                "<pdfaSchema:prefix>ex</pdfaSchema:prefix><pdfaSchema:prefix>ex</pdfaSchema:prefix>",
            )],
            field(4),
        ),
        ext(
            "property_bag",
            &[
                (
                    "<pdfaSchema:property><rdf:Seq>",
                    "<pdfaSchema:property><rdf:Bag>",
                ),
                (
                    "</rdf:Seq></pdfaSchema:property>",
                    "</rdf:Bag></pdfaSchema:property>",
                ),
            ],
            field(5),
        ),
        ext(
            "property_text_item",
            &[(
                "<pdfaSchema:property><rdf:Seq>",
                "<pdfaSchema:property><rdf:Seq><rdf:li>p</rdf:li>",
            )],
            join(&[field(5), field(7), field(8), field(9), field(10)]),
        ),
        ext(
            "value_type_bag",
            &[
                (
                    "<pdfaSchema:valueType><rdf:Seq>",
                    "<pdfaSchema:valueType><rdf:Bag>",
                ),
                (
                    "</rdf:Seq></pdfaSchema:valueType>",
                    "</rdf:Bag></pdfaSchema:valueType>",
                ),
            ],
            field(6),
        ),
        // The descriptions are from all repeats of `pdfaExtension:schemas` (T39).
        whole(
            "second_container_no_schema",
            format!(
                "{}\n{}",
                extension(),
                edited(&[("<pdfaSchema:schema>Example</pdfaSchema:schema>", "")])
            ),
            field(2),
        ),
        // Row 'pdfaProperty fields': 6.6.2.3.3-7, -9, -10; part 1 — 6.7.8-8, -10, -11.
        ext(
            "no_property_name",
            &[("<pdfaProperty:name>where</pdfaProperty:name>", "")],
            field(7),
        ),
        ext(
            "property_name_prefix",
            &[(
                "<pdfaProperty:name>where</pdfaProperty:name>",
                "<pp:name xmlns:pp=\"http://www.aiim.org/pdfa/ns/property#\">where</pp:name>",
            )],
            field(7),
        ),
        ext(
            "no_category",
            &[(
                "<pdfaProperty:category>external</pdfaProperty:category>",
                "",
            )],
            field(9),
        ),
        ext(
            "category_capital",
            &[(
                "<pdfaProperty:category>external</pdfaProperty:category>",
                "<pdfaProperty:category>Internal</pdfaProperty:category>",
            )],
            field(9),
        ),
        ext(
            "category_other",
            &[(
                "<pdfaProperty:category>external</pdfaProperty:category>",
                "<pdfaProperty:category>both</pdfaProperty:category>",
            )],
            field(9),
        ),
        ext(
            "no_property_description",
            &[(
                "<pdfaProperty:description>Property where</pdfaProperty:description>",
                "",
            )],
            field(10),
        ),
        // Row 'pdfaType fields': 6.6.2.3.3-11…-15; part 1 — 6.7.8-12…-16.
        ext(
            "no_type",
            &[("<pdfaType:type>Point</pdfaType:type>", "")],
            join(&[field(11), field(8)]),
        ),
        ext(
            "no_type_namespace",
            &[(
                "<pdfaType:namespaceURI>http://example.com/ns/point#</pdfaType:namespaceURI>",
                "",
            )],
            field(12),
        ),
        ext(
            "no_type_prefix",
            &[("<pdfaType:prefix>point</pdfaType:prefix>", "")],
            field(13),
        ),
        ext(
            "no_type_description",
            &[(
                "<pdfaType:description>Type Point</pdfaType:description>",
                "",
            )],
            field(14),
        ),
        ext(
            "no_type_field",
            &[(
                &format!("<pdfaType:field><rdf:Seq>{FIELD}</rdf:Seq></pdfaType:field>"),
                "",
            )],
            // A029 (TN 0010; T39): no `pdfaType:field` is an empty array, not a violation.
            none(),
        ),
        // '`valueType` defined' (6.6.2.3.3-8, -17; part 1 — 6.7.8-9, -18; T39): the notation is
        // case-insensitive, the words are separated by one space, recursively.
        property_type("property_type_bag_text", "bag Text", none()),
        property_type("property_type_bag_text_upper", "Bag Text", none()),
        property_type("property_type_two_spaces", "bag  Text", field(8)),
        property_type(
            "property_type_closed_choice",
            "closed choice of text",
            none(),
        ),
        property_type("property_type_bare_seq", "Seq", none()),
        // `String` is a name of the kind `undefined` of the 2005 text (T17), absent in 2004.
        property_type("property_type_string", "String", field(8)),
        // `Thumbnail` is a structure in both 2004 and 2005; `Colorant` — in 2005 only.
        property_type("property_type_thumbnail", "Thumbnail", none()),
        property_type(
            "property_type_colorant",
            "Colorant",
            [vec!["6.7.8-9".to_owned()], Vec::new(), Vec::new()],
        ),
        field_type("field_type_two_spaces", "bag  Text", field(17)),
        field_type("field_type_unknown", "Nonesuch", field(17)),
        field_type("field_type_own", "Point", none()),
        field_type("field_type_empty", "", field(17)),
        // A type of another schema (another `pdfaSchema:namespaceURI`) is not defined.
        ext(
            "property_type_other_schema",
            &[
                (
                    "<pdfaProperty:valueType>Point</pdfaProperty:valueType>",
                    "<pdfaProperty:valueType>Other</pdfaProperty:valueType>",
                ),
                (
                    "</rdf:Bag></pdfaExtension:schemas>",
                    &format!("{}</rdf:Bag></pdfaExtension:schemas>", other_schema()),
                ),
            ],
            field(8),
        ),
        // An own type from the catalog description of the same schema — for a page property (parts
        // 2/3).
        case(
            "page_type_from_catalog",
            |n| file(n, &extension(), Some(&holder(&page_schema(false)))),
            none(),
        ),
        case(
            "page_type_other_uri",
            |n| file(n, &extension(), Some(&holder(&page_schema(true)))),
            pages(field(8)),
        ),
        // A029: the fields of ValueType and Field instances are not empty — a violation of the
        // field rule.
        ext(
            "empty_type_namespace",
            &[(
                "<pdfaType:namespaceURI>http://example.com/ns/point#</pdfaType:namespaceURI>",
                "<pdfaType:namespaceURI></pdfaType:namespaceURI>",
            )],
            field(12),
        ),
        ext(
            "empty_type_prefix",
            &[(
                "<pdfaType:prefix>point</pdfaType:prefix>",
                "<pdfaType:prefix></pdfaType:prefix>",
            )],
            field(13),
        ),
        ext(
            "empty_type_description",
            &[(
                "<pdfaType:description>Type Point</pdfaType:description>",
                "<pdfaType:description/>",
            )],
            field(14),
        ),
        ext(
            "empty_field_name",
            &[(
                "<pdfaField:name>x</pdfaField:name>",
                "<pdfaField:name></pdfaField:name>",
            )],
            field(16),
        ),
        ext(
            "empty_field_description",
            &[(
                "<pdfaField:description>Field x</pdfaField:description>",
                "<pdfaField:description></pdfaField:description>",
            )],
            field(18),
        ),
        ext(
            "type_field_bag",
            &[
                ("<pdfaType:field><rdf:Seq>", "<pdfaType:field><rdf:Bag>"),
                ("</rdf:Seq></pdfaType:field>", "</rdf:Bag></pdfaType:field>"),
            ],
            field(15),
        ),
        // Row 'pdfaField fields': 6.6.2.3.3-16, -18; part 1 — 6.7.8-17, -19.
        ext(
            "no_field_name",
            &[("<pdfaField:name>x</pdfaField:name>", "")],
            field(16),
        ),
        ext(
            "field_name_struct",
            &[(
                "<pdfaField:name>x</pdfaField:name>",
                "<pdfaField:name rdf:parseType=\"Resource\">\
                 <q:n xmlns:q=\"http://example.com/ns/q/\">x</q:n></pdfaField:name>",
            )],
            field(16),
        ),
        ext(
            "no_field_description",
            &[("<pdfaField:description>Field x</pdfaField:description>", "")],
            field(18),
        ),
        ext(
            "field_description_prefix",
            &[(
                "<pdfaField:description>Field x</pdfaField:description>",
                "<fd:description xmlns:fd=\"http://www.aiim.org/pdfa/ns/field#\">Field x\
                 </fd:description>",
            )],
            field(18),
        ),
    ];
    // Place (T31): parts 2/3 — every metadata stream, part 1 — only the catalog packet.
    let broken = edited(&[(
        "<pdfaSchema:prefix>ex</pdfaSchema:prefix>",
        "<pdfaSchema:prefix>ex</pdfaSchema:prefix><pdfaSchema:extra>e</pdfaSchema:extra>",
    )]);
    let good = extension();
    {
        let good = good.clone();
        cases.push(case(
            "page_only_good",
            move |n| file(n, "", Some(&good)),
            none(),
        ));
    }
    {
        let broken = broken.clone();
        cases.push(case(
            "page_only_broken",
            move |n| file(n, "", Some(&broken)),
            pages(extra()),
        ));
    }
    {
        let (good, broken) = (good.clone(), broken.clone());
        cases.push(case(
            "both_page_broken",
            move |n| file(n, &good, Some(&broken)),
            pages(extra()),
        ));
    }
    {
        let (good, broken) = (good.clone(), broken.clone());
        cases.push(case(
            "both_catalog_broken",
            move |n| file(n, &broken, Some(&good)),
            extra(),
        ));
    }
    {
        let broken = broken.clone();
        cases.push(Case {
            cause: [Some(Cause::File); 3],
            ..case(
                "catalog_filter_error_page_broken",
                move |_| build(broken_flate(), Some(metadata(&packet(&broken)))),
                pages(extra()),
            )
        });
    }
    // T40: a description from another page stream does not apply — parts 2/3 -1; part 1 — only the
    // catalog packet (T31).
    {
        let good = good.clone();
        cases.push(case(
            "page_property_described_in_other_page",
            move |n| {
                build_two(
                    metadata(&catalog_packet(n, "")),
                    metadata(&packet(&good)),
                    metadata(&packet(&props(EX, WHERE))),
                )
            },
            pages(described()),
        ));
    }
    // T40: the catalog packet is not read (a filter error) — a page property without a description
    // is not decided (`File`, like all the P2b rules with a broken catalog).
    cases.push(Case {
        cause: [Some(Cause::File); 3],
        ..case(
            "catalog_filter_error_page_property",
            |_| build(broken_flate(), Some(metadata(&packet(&props(EX, WHERE))))),
            none(),
        )
    });
    // The catalog is not read, the page's own description names type `Point`, which is not in
    // the page packet — -8 is not violated, 'unchecked' (`File`): the type could have been in
    // the catalog.
    cases.push(Case {
        cause: [Some(Cause::File); 3],
        ..case(
            "catalog_filter_error_page_type",
            |_| {
                build(
                    broken_flate(),
                    Some(metadata(&packet(&holder(&page_schema(false))))),
                )
            },
            none(),
        )
    });
    // A value shape outside the `ifpdf-xmp` model — the description rules are 'unchecked'; the
    // flag is `parseType` not `Resource`, or `datatype`.
    for (name, attribute) in [
        ("unmodelled_literal", "rdf:parseType=\"Literal\""),
        (
            "unmodelled_datatype",
            "rdf:datatype=\"http://www.w3.org/2001/XMLSchema#string\"",
        ),
    ] {
        cases.push(Case {
            cause: [Some(Cause::Engine); 3],
            descriptions_only: true,
            ..ext(
                name,
                &[(
                    "<pdfaSchema:schema>Example</pdfaSchema:schema>",
                    &format!("<pdfaSchema:schema {attribute}>Example</pdfaSchema:schema>"),
                )],
                none(),
            )
        });
    }
    // T38: the encoding of the packet (6.6.2.1-5, parts 2/3 only) in the catalog and page stream. A
    // packet that `shape` does not read (UTF-16 and UTF-32 without a label) — the other P2b rules
    // are 'unchecked' (`Engine`), -5 is decided by bytes.
    for (name, encode) in encodings() {
        let unread = matches!(name, "utf16be_bare" | "utf32be_bare");
        let rules = match name {
            "utf16be_mark" | "utf16le_mark" | "latin1_declared" | "utf16be_bare"
            | "utf32be_bare" => utf8(),
            // `shape` reads them as UTF-8: also -4 (a P2a rule, not compared here).
            "ucs4_2143" | "ucs4_3412" => join(&[utf8(), pages(shape_rule())]),
            _ => none(),
        };
        let engine_but_utf8 = || -> [Vec<(String, Cause)>; 3] {
            PARTS.map(|part| {
                p2b_rules(part)
                    .into_iter()
                    .map(tail)
                    .filter(|rule| *rule != "6.6.2.1-5")
                    .map(|rule| (rule.to_owned(), Cause::Engine))
                    .collect()
            })
        };
        let catalog_name: &'static str = Box::leak(format!("encoding_catalog_{name}").into());
        let page_name: &'static str = Box::leak(format!("encoding_page_{name}").into());
        let body = good.clone();
        let unchecked = if unread {
            engine_but_utf8()
        } else {
            [Vec::new(), Vec::new(), Vec::new()]
        };
        cases.push(Case {
            unchecked: unchecked.clone(),
            ..case(
                catalog_name,
                move |n| build(metadata(&encode(&catalog_packet(n, &body))), None),
                rules.clone(),
            )
        });
        let body = good.clone();
        let [_, two, three] = unchecked;
        cases.push(Case {
            unchecked: [Vec::new(), two, three],
            ..case(
                page_name,
                move |n| {
                    build(
                        metadata(&catalog_packet(n, "")),
                        Some(metadata(&encode(&packet(&body)))),
                    )
                },
                rules,
            )
        });
    }
    cases
}

/// P2b-1 and P2b-2 rules of the part with status `Checked` (id in `DONE` of the table script).
fn p2b_rules(part: &'static Part) -> Vec<&'static str> {
    RULES
        .iter()
        .filter(|entry| {
            matches!(entry.landing, "P2b-1" | "P2b-2") && entry.rule.status == Status::Checked
        })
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

/// Our violated P2b-1 rules (id tails).
fn ours(report: &Report, part: &'static Part) -> BTreeSet<String> {
    let rules = p2b_rules(part);
    report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error && rules.contains(&finding.rule))
        .map(|finding| tail(finding.rule).to_owned())
        .collect()
}

/// A property or a field given more than once is a fault of the packet: 6.6.2.1-4, part 1
/// 6.7.9-1, by name and not by prefix; one field name in two items of an array is good. veraPDF
/// 1.30.4 names the same rule.
#[test]
fn a_repeated_property_is_a_fault_of_the_packet() {
    const FORMAT: &str = "<dc:format>application/pdf</dc:format>";
    const ID: &str = "<stRef:documentID>uuid:1</stRef:documentID>";
    let reference = |fields: &str| {
        let open = "<xmpMM:DerivedFrom rdf:parseType=\"Resource\" \
                    xmlns:stRef=\"http://ns.adobe.com/xap/1.0/sType/ResourceRef#\">";
        props(MM, &format!("{open}{fields}</xmpMM:DerivedFrom>"))
    };
    let cases = [
        whole("b_once", props(DC, FORMAT), none()),
        whole("b_twice", props(DC, &FORMAT.repeat(2)), shape_rule()),
        whole(
            "b_attr",
            props(DC, FORMAT).replacen(
                "rdf:about=\"\"",
                "rdf:about=\"\" dc:format=\"application/pdf\"",
                1,
            ),
            shape_rule(),
        ),
        whole(
            "two prefixes",
            format!(
                "{}{}",
                props(DC, FORMAT),
                props(
                    ("other", DC.1),
                    "<other:format>application/pdf</other:format>"
                )
            ),
            shape_rule(),
        ),
        whole("b_field_once", reference(ID), none()),
        whole("b_field_twice", reference(&ID.repeat(2)), shape_rule()),
        whole(
            "two items",
            props(
                TPG,
                &fonts("http://ns.adobe.com/xap/1.0/sType/Font#").replace(
                    "</rdf:li>",
                    "</rdf:li><rdf:li rdf:parseType=\"Resource\">\
                     <stFnt:fontName>G</stFnt:fontName></rdf:li>",
                ),
            ),
            none(),
        ),
    ];
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-repeats-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let flavours = [Flavour::A1b, Flavour::A2b, Flavour::A3b];
    for (index, (part, flavour)) in PARTS.into_iter().zip(flavours).enumerate() {
        let rule = if index == 0 { "6.7.9-1" } else { "6.6.2.1-4" };
        let dir = root.join(format!("part{}", index + 1));
        std::fs::create_dir_all(&dir).expect("folder");
        for (number, case) in cases.iter().enumerate() {
            let report = report(&case.files[index], part);
            let found = report.findings.iter().any(|item| tail(item.rule) == rule);
            assert_eq!(
                found,
                !case.rules[index].is_empty(),
                "{} {}",
                case.name,
                part.name
            );
            std::fs::write(dir.join(format!("{number}.pdf")), &case.files[index]).expect("file");
        }
        let Some(vera) = &vera else { continue };
        let run = vera.validate(&dir, flavour);
        for (number, case) in cases.iter().enumerate() {
            let outcome = run.files.get(&format!("{number}.pdf")).expect("outcome");
            let (clause, test) = rule.rsplit_once('-').expect("clause and number");
            let theirs = match outcome {
                // A packet its XMP reader refuses has no other rule to fail.
                Outcome::Validated { .. } => outcome.failed(clause, test),
                other => panic!("{other:?}"),
            };
            assert_eq!(
                theirs,
                !case.rules[index].is_empty(),
                "veraPDF {} {}",
                case.name,
                part.name
            );
        }
    }
    std::fs::remove_dir_all(&root).ok();
}

/// The declared rules of the case are among the checked ones (`Checked`).
fn declared(case: &Case, index: usize) -> BTreeSet<String> {
    let rules: Vec<&str> = p2b_rules(PARTS[index]).into_iter().map(tail).collect();
    case.rules[index]
        .iter()
        .filter(|rule| rules.contains(&rule.as_str()))
        .cloned()
        .collect()
}

#[test]
fn each_case_violates_exactly_its_rules() {
    let mut wrong = Vec::new();
    for case in cases() {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.files[index], part);
            let declared = declared(&case, index);
            let found = ours(&report, part);
            if found != declared {
                wrong.push(format!(
                    "{} по {}: {found:?} вместо {declared:?}",
                    case.name, part.name
                ));
            }
            let rules = p2b_rules(part);
            let unchecked: BTreeSet<(&str, Cause)> = report
                .unchecked
                .iter()
                .filter(|item| rules.contains(&item.rule))
                .map(|item| (item.rule, item.cause))
                .collect();
            let mut expected: BTreeSet<(&str, Cause)> = match case.cause[index] {
                Some(cause) => rules
                    .iter()
                    .filter(|rule| !case.descriptions_only || is_description(rule))
                    .map(|rule| (*rule, cause))
                    .collect(),
                None => BTreeSet::new(),
            };
            expected.extend(case.unchecked[index].iter().filter_map(|(item, cause)| {
                rules
                    .iter()
                    .find(|rule| tail(rule) == item)
                    .map(|rule| (*rule, *cause))
            }));
            if unchecked != expected {
                wrong.push(format!(
                    "{} for {}: unchecked {unchecked:?} instead of {expected:?}",
                    case.name, part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// UCS-4 orders 2143 and 3412 (T38): -5 and the correctness of the P2a packet are violated (-4;
/// part 1 — 6.7.9-1 for the catalog packet) — all the rules of the target, not only P2b.
#[test]
fn ucs4_orders_violate_encoding_and_shape() {
    let cases = cases();
    let ucs4: Vec<&Case> = cases
        .iter()
        .filter(|case| case.name.contains("ucs4"))
        .collect();
    assert_eq!(ucs4.len(), 4);
    for case in ucs4 {
        for (index, part) in PARTS.into_iter().enumerate() {
            let report = report(&case.files[index], part);
            let found: BTreeSet<&str> = report
                .findings
                .iter()
                .filter(|finding| finding.level == Level::Error)
                .map(|finding| tail(finding.rule))
                .collect();
            for rule in &case.rules[index] {
                assert!(
                    found.contains(rule.as_str()),
                    "{} {}: no {rule}",
                    case.name,
                    part.name
                );
            }
        }
    }
}

#[test]
fn every_p2b_rule_has_a_violating_case() {
    let cases = cases();
    for (index, part) in PARTS.into_iter().enumerate() {
        // 51 rules of P2b-1, 17 per part; P2b-2 — as `DONE` grows.
        //
        let p2b1 = RULES
            .iter()
            .filter(|entry| entry.landing == "P2b-1" && entry.rule.clause(part).is_some())
            .count();
        assert_eq!(p2b1, 17, "{}", part.name);
        for rule in p2b_rules(part) {
            let covered = cases
                .iter()
                .any(|case| case.rules[index].iter().any(|item| item == tail(rule)));
            assert!(covered, "{rule} has no case");
        }
    }
}

/// Pairs of T rows 'stricter, by the standard': (case, part, rule, ground).
fn exceptions() -> Vec<(&'static str, u8, String, &'static str)> {
    let list: Vec<(&str, Rules, &str)> = vec![
        // All table fields are mandatory: ISO 19005-2, 6.6.2.3.2; part 1 — ISO 19005-1 Cor.2, 6.7.8
        // (contrary to the 'Optional' of Cor.1, Tables 3, 5 — T39), except `pdfaSchema:valueType`
        // and `pdfaType:field` (A029). veraPDF 1.30.4 does not require `pdfaSchema:property`.
        ("no_schema_property", field(5), "T39, mandatory"),
        // The fields of ValueType and Field instances are 'present and not empty' (TN 0010, A029;
        // T39); veraPDF 1.30.4 does not reject an empty value.
        ("empty_type_namespace", field(12), "T39, A029 non-emptiness"),
        ("empty_type_prefix", field(13), "T39, A029 non-emptiness"),
        (
            "empty_type_description",
            field(14),
            "T39, A029 non-emptiness",
        ),
        ("empty_field_name", field(16), "T39, A029 non-emptiness"),
        (
            "empty_field_description",
            field(18),
            "T39, A029 non-emptiness",
        ),
        // An empty `pdfaField:valueType` — A029 and 'type not defined'; veraPDF 1.30.4 does not
        // give -17.
        ("field_type_empty", field(17), "T39, A029 non-emptiness"),
        // 'The same schema' is by `pdfaSchema:namespaceURI` (T39); it is not a simple value — the
        // schema has no own types, -8. veraPDF 1.30.4 does not give -8.
        (
            "schema_namespace_struct",
            field(8),
            "T39, the same schema is by namespaceURI",
        ),
        // A type without `pdfaType:namespaceURI` is defined: a defect of the description — its own
        // rule (-12; T39, T40). veraPDF 1.30.4 also gives -8 — 'more lenient, by the standard'.
        (
            "no_type_namespace",
            field(8),
            "T39, a type with a defect is defined",
        ),
        // T41: a property that is neither predefined nor described has no -2 (only -1); veraPDF
        // 1.30.4 gives -2 along with every -1.
        ("edition_2005", typed(), "T41, -2 without a type"),
        ("property_dc_foo", typed(), "T41, -2 without a type"),
        (
            "property_unknown_namespace",
            typed(),
            "T41, -2 without a type",
        ),
        ("property_pdf_trapped", typed(), "T41, -2 without a type"),
        (
            "property_xmp_label",
            only_one(typed()),
            "T41, -2 without a type",
        ),
        (
            "property_dm_album",
            only_one(typed()),
            "T41, -2 without a type",
        ),
        (
            "page_property_other_namespace",
            pages(typed()),
            "T41, -2 without a type",
        ),
        (
            "property_exif_maker_note",
            pages(typed()),
            "T41, -2 without a type",
        ),
        (
            "page_property_described_in_other_page",
            pages(typed()),
            "T41, -2 without a type",
        ),
        (
            "value_font_printed_uri",
            only_one(typed()),
            "T41, -2 without a type",
        ),
        (
            "value_font_uri",
            only_one(typed()),
            "T41, -2 without a type",
        ),
        // T17: part 1 — the printed Dimensions URI (TN 0008) and the EXIF fields without a
        // namespace; parts 2/3 — both spellings of the Font URI. veraPDF 1.30.4 rejects all three.
        (
            "value_dimensions_printed_uri",
            only_one(typed()),
            "T17, URI Dimensions part 1",
        ),
        (
            "value_flash_foreign_field",
            only_one(typed()),
            "T17, EXIF fields part 1",
        ),
        ("value_font_printed_uri", pages(typed()), "T17, URI Font"),
        // T38: `ISO-8859-1` declared with ASCII bytes — -5 for us, not for veraPDF 1.30.4; `<?xml …
        // encoding="UTF-16"?>` after `<?xpacket` is not a declaration, -5 only for veraPDF.
        (
            "encoding_catalog_latin1_declared",
            utf8(),
            "T38, declared as not UTF-8",
        ),
        (
            "encoding_page_latin1_declared",
            utf8(),
            "T38, declared as not UTF-8",
        ),
        (
            "encoding_catalog_declared_after_xpacket",
            utf8(),
            "T38, the declaration is not at the start",
        ),
        (
            "encoding_page_declared_after_xpacket",
            utf8(),
            "T38, the declaration is not at the start",
        ),
        // T38: a UTF-8 packet that veraPDF 1.30.4 does not parse (a repeated property or field,
        // `rdf:parseType="Literal"`) — it rejects it by -5 too.
        ("two_containers", utf8(), "T38, -5 by bytes"),
        ("schema_prefix_repeated", utf8(), "T38, -5 by bytes"),
        ("second_container_no_schema", utf8(), "T38, -5 by bytes"),
        ("unmodelled_literal", utf8(), "T38, -5 by bytes"),
        // T41: `Boolean` case-insensitive (XMP: 'should be spelled exactly'), the tail of
        // `MIMEType` after `;` is not checked (RFC 2046); veraPDF 1.30.4 rejects both.
        (
            "value_boolean_lower",
            typed(),
            "T41, Boolean is case-insensitive",
        ),
        (
            "value_mime_params",
            typed(),
            "T41, MIMEType with parameters",
        ),
        // T41, 'Date: veraPDF 1.30.4 does not check month and day': `20040101` passes too.
        ("value_date_compact", typed(), "T41, Date notation"),
        (
            "container_text_item",
            join(&[container(), field(5)]),
            "T39, container and mandatory",
        ),
        // `Seq Property` — an `rdf:Seq` of structures; veraPDF checks only the array kind.
        ("property_text_item", field(5), "T39, Seq of structures"),
        // A repeated structure field is a violation of the field rule; veraPDF does not parse a
        // packet with a repeat (6.6.2.1-4, part 1 — 6.7.9-1) and does not check descriptions.
        ("schema_prefix_repeated", field(4), "T39, field repeat"),
        // The descriptions are from all repeats of the container; veraPDF does not parse such a
        // packet (as above).
        (
            "second_container_no_schema",
            field(2),
            "T39, container repeat",
        ),
    ];
    let mut out = Vec::new();
    for (name, rules, basis) in list {
        for (index, part) in rules.into_iter().enumerate() {
            for rule in part {
                out.push((name, u8::try_from(index + 1).unwrap(), rule, basis));
            }
        }
    }
    out
}

//
const MEASURED: [&str; 6] = [
    "6.6.2.1",
    "6.6.2.3.1",
    "6.6.2.3.2",
    "6.6.2.3.3",
    "6.7.8",
    "6.7.9",
];

#[test]
fn verapdf_agrees_on_p2b_rules() {
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-p2b-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let cases = cases();
    let exceptions = exceptions();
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
            let measured: Vec<String> = match outcome {
                Outcome::Validated { rules, .. } => rules
                    .iter()
                    .filter(|rule| rule.status == "failed" && MEASURED.contains(&&*rule.clause))
                    .map(|rule| format!("{}-{}", rule.clause, rule.test))
                    .collect(),
                other => vec![format!("{other:?}")],
            };
            println!(
                "veraPDF {} {}: {}",
                part.name,
                case.name,
                measured.join(" ")
            );
            let report = report(&case.files[index], part);
            let mine_all = ours(&report, part);
            for rule in p2b_rules(part) {
                if report.unchecked.iter().any(|item| item.rule == rule) {
                    continue;
                }
                let tail = tail(rule);
                let (clause, test) = tail.rsplit_once('-').expect("clause and number");
                let theirs = outcome.failed(clause, test);
                let mine = mine_all.contains(tail);
                pairs += 1;
                let n = u8::try_from(index + 1).unwrap();
                let excused = exceptions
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
        "P2b-1: 'file, rule' pairs {pairs}, divergences {}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "divergences from veraPDF:\n{}",
        mismatches.join("\n")
    );
}

/// Catalog (1) with `/Metadata` 3 (packet `catalog`), `/Pages` (2), `count` pages, each with its
/// own `/Metadata` stream with a satisfying description.
fn many_pages(catalog: &[u8], count: usize) -> Vec<u8> {
    let page = packet(&extension());
    let kids: String = (0..count)
        .map(|index| format!("{} 0 R ", 4 + 2 * index))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 3 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes(),
        metadata(catalog),
    ];
    for index in 0..count {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Metadata {} 0 R >>",
                5 + 2 * index
            )
            .into_bytes(),
        );
        objects.push(metadata(&page));
    }
    pdf(&objects, ID)
}

/// Check 5: `PAGES` page streams under a catalog packet of `COUNT` descriptions, against the
/// same file with one description: the time the page streams add to the check is at most ×2
/// of the whole check under one description plus a quarter of the check of the big catalog
/// with one page (the catalog index is built once, not per stream). The time of the streams is
/// the difference with the same catalog and one page: the parse of the big catalog packet is a
/// one-off cost. The small catalog is not reduced so: its one-page check (≈ 0.1 ms in release)
/// cannot fill `cpu_time::FLOOR` in the runs `cpu_time::per_run` allows, and its one-off cost
/// only adds to the bound. Descriptions: one `=` each (`rdf:parseType`); bytes below
/// `XMP_BUDGET`.
///
///
///
///
///
///
///
///
///
/// The time is the CPU time of the test thread (`cpu_time::per_run`), not the wall
/// clock: a run below `cpu_time::FLOOR` (the small catalog) repeats up to it.
#[test]
fn catalog_index_is_built_once() {
    const PAGES: usize = 200;
    const COUNT: usize = (ifpdf_xmp::XMP_EQ - 64) / 8;
    let properties: String = (0..COUNT)
        .map(|index| {
            format!(
                "<rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>p{index}</pdfaProperty:name>\
                 <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
                 <pdfaProperty:category>external</pdfaProperty:category>\
                 <pdfaProperty:description>d</pdfaProperty:description></rdf:li>"
            )
        })
        .collect();
    let big = catalog_packet(2, &edited(&[(PROPERTY, &properties)]));
    assert!(big.len() < ifpdf_xmp::XMP_BUDGET, "{}", big.len());
    let small = catalog_packet(2, &extension());
    let rules = p2b_rules(&A2B);
    let files = [
        many_pages(&small, PAGES),
        many_pages(&big, PAGES),
        many_pages(&big, 1),
    ];
    let [one, many, many_alone] = cpu_time::least(cpu_time::ROUNDS, |index| {
        let (elapsed, report) = cpu_time::per_run(|| (), |()| report(&files[index], &A2B));
        assert_eq!(ours(&report, &A2B), BTreeSet::new());
        assert!(
            !report
                .unchecked
                .iter()
                .any(|item| rules.contains(&item.rule)),
            "{:?}",
            report.unchecked
        );
        elapsed
    });
    println!(
        "check 5: one description {one:?}, {COUNT} descriptions ({} bytes) {many:?} (one page \
         {many_alone:?})",
        big.len()
    );
    let many = many.saturating_sub(many_alone);
    assert!(
        many <= one * 2 + many_alone / 4,
        "{one:?} → {many:?}, a quarter of the big catalog {:?}",
        many_alone / 4
    );
}

/// Non-interference and determinism (check 7): two checks of one file — one report.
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

/// A part 2 catalog packet: `count` different properties `ex:p<i>` (`Text`), the first half is
/// described — one description of schema `ex` with properties `p0`…`p<count/2 - 1>`.
fn half_described(count: usize) -> Vec<u8> {
    let items: String = (0..count / 2)
        .map(|index| {
            format!(
                "<rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>p{index}</pdfaProperty:name>\
                 <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
                 <pdfaProperty:category>external</pdfaProperty:category>\
                 <pdfaProperty:description>d</pdfaProperty:description></rdf:li>"
            )
        })
        .collect();
    let container = holder(&format!(
        "<rdf:Bag><rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Example</pdfaSchema:schema>\
         <pdfaSchema:namespaceURI>http://example.com/ns/ex/</pdfaSchema:namespaceURI>\
         <pdfaSchema:prefix>ex</pdfaSchema:prefix><pdfaSchema:property><rdf:Seq>{items}\
         </rdf:Seq></pdfaSchema:property></rdf:li></rdf:Bag>"
    ));
    let values: String = (0..count)
        .map(|index| format!("<ex:p{index}>x</ex:p{index}>"))
        .collect();
    catalog_packet(2, &format!("{container}\n{}", props(EX, &values)))
}

/// Check 5: packets of different properties, half of them described. A packet at the first of the
/// `ifpdf-xmp` limits (`XMP_BUDGET`: ≈ 275 bytes per property pair, `=` — one per description,
/// nodes ≈ 7 — `XMP_EQ` and `XMP_NODES` are further) is checked once: parsed without `truncated`,
/// -1 and -2 decided, a -1 finding for exactly half of its properties. The time is measured on
/// smaller packets of N and 2N properties, 2N an eighth of the limit's: the `check` time of 2N to
/// N is below ×2.5, while a scan of the descriptions per property gives ×3.5 at these sizes (it grows
/// towards ×4 with the size). The time is the CPU time of the test thread (`cpu_time`), not the
/// wall clock; a sample repeats the check up to `cpu_time::FLOOR`, so a coarse clock cannot read 0.
///
///
/// The ratio is asserted by `cpu_time::assert_ratio_below`: the least of `cpu_time::ROUNDS` samples
/// per size, the sizes alternating, and a ratio at or above the bound measured again, up to
/// `cpu_time::TRIES` times in all, so a stretch of load passes and a scan fails every try. A sample
/// of N is two checks of the N file (the time per check is its half), so under linear growth both
/// samples last about as long: the least of five favours the shorter sample under load that comes
/// and goes, because a short run fits a quiet stretch more often. On View's Linux CI, with N and 2N
/// at the limit and one check per sample, the least samples were 2.366 s and 7.063 s (×2.98) in a
/// run of the test binary of 119 s against 36.5–37.4 s in its nine other runs on that host. The
/// sizes bound the run: at most `TRIES` × `ROUNDS` × 3 checks of at most 2N before the one check at
/// the limit, so a scan ends in a verdict within minutes in a debug build, not in an hour as with N
/// and 2N at the limit.
#[test]
fn properties_scale_linearly() {
    let base = half_described(2).len();
    let unit = (half_described(2_002).len() - base) / 1_000;
    // Property pairs — up to 90 % of `XMP_BUDGET`; properties — a multiple of 4 (half of them, a
    // whole number, is described).
    let limit = (ifpdf_xmp::XMP_BUDGET * 9 / 10 - base) / unit / 2 * 4;
    // 2N: an eighth of `limit`, a multiple of 4 (N and N/2 are whole).
    let double = limit / 32 * 4;
    // The property rules decide every property of a check of `count` properties.
    let decided = |count: usize, report: &Report| {
        let unchecked: Vec<_> = report
            .unchecked
            .iter()
            .filter(|item| item.rule.starts_with("pdfa2:6.6.2"))
            .collect();
        assert!(unchecked.is_empty(), "{count}: {unchecked:?}");
        let described = report
            .findings
            .iter()
            .filter(|finding| finding.rule == "pdfa2:6.6.2.3.1-1")
            .count();
        assert_eq!(described, count / 2, "{count}");
        let typed = report
            .findings
            .iter()
            .filter(|finding| finding.rule == "pdfa2:6.6.2.3.1-2")
            .count();
        assert_eq!(typed, 0, "{count}");
    };
    let sizes = [double / 2, double];
    let packets = sizes.map(half_described);
    println!(
        "XMP properties: {} and {double} timed (bytes {} and {}), {limit} checked",
        sizes[0],
        packets[0].len(),
        packets[1].len()
    );
    let files = packets.map(|packet| build(metadata(&packet), None));
    // N twice per sample, 2N once: both samples last about as long.
    let checks = [2, 1];
    cpu_time::assert_ratio_below(sizes, 2.5, |index| {
        let (time, last) = cpu_time::per_run(
            || (),
            |()| {
                (1..checks[index]).for_each(|_| drop(report(&files[index], &A2B)));
                report(&files[index], &A2B)
            },
        );
        decided(sizes[index], &last);
        time / checks[index]
    });
    // After the time: a scan fails above in minutes, before the check at the limit would take hours.
    decided(
        limit,
        &report(&build(metadata(&half_described(limit)), None), &A2B),
    );
}

/// Check 5: page streams with undescribed properties until the step ceiling runs out: -1 and -2
/// 'unchecked' (`Engine`), the -1 findings are no more than the steps spent.
#[test]
fn page_properties_stop_at_the_step_ceiling() {
    let values: String = (0..50)
        .map(|index| format!("<q:p{index}>x</q:p{index}>"))
        .collect();
    let page = packet(&props(("q", "http://example.com/ns/q/"), &values));
    let count = 200;
    let kids: String = (0..count)
        .map(|index| format!("{} 0 R ", 4 + 2 * index))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 3 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes(),
        metadata(&catalog_packet(2, "")),
    ];
    for index in 0..count {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Metadata {} 0 R >>",
                5 + 2 * index
            )
            .into_bytes(),
        );
        objects.push(metadata(&page));
    }
    let bytes = pdf(&objects, ID);
    let items = 3_000;
    let mut options = Options {
        part: Some(&A2B),
        ..Options::default()
    };
    options.limits.ceiling.items = items;
    let report = check_bytes(Bytes::from(bytes.clone()), &options).expect("check");
    for rule in ["pdfa2:6.6.2.3.1-1", "pdfa2:6.6.2.3.1-2"] {
        assert!(
            report
                .unchecked
                .iter()
                .any(|item| item.rule == rule && item.cause == Cause::Engine),
            "{rule}: {:?}",
            report.unchecked
        );
    }
    let found = report
        .findings
        .iter()
        .filter(|finding| finding.rule == "pdfa2:6.6.2.3.1-1")
        .count();
    assert!(found as u64 <= items, "{found}");
    // Without a ceiling all 10,000 properties are decided.
    let free = report_of(&bytes);
    let all = free
        .findings
        .iter()
        .filter(|finding| finding.rule == "pdfa2:6.6.2.3.1-1")
        .count();
    println!("ceiling {items}: findings -1 {found}; without a ceiling {all}");
    assert_eq!(all, 50 * count);
}

/// Check 5: the step ceiling runs out on the value of a predefined property (`dc:subject` — a Bag
/// of 400), after it comes an undescribed `q:foo`. At every ceiling where -2 is 'unchecked'
/// (`Engine`), -1 is 'unchecked' or violated too: exhaustion does not count -1 as met. There are
/// at least 400 ceilings with -2 'unchecked': a step per value node.
#[test]
fn value_exhaustion_leaves_both_rules_undecided() {
    let items: String = (0..400)
        .map(|index| format!("<rdf:li>s{index}</rdf:li>"))
        .collect();
    let body = format!(
        "{}\n{}",
        props(
            DC,
            &format!("<dc:subject><rdf:Bag>{items}</rdf:Bag></dc:subject>")
        ),
        props(("q", "http://example.com/ns/q/"), "<q:foo>x</q:foo>")
    );
    for (n, part, [described, typed]) in [
        (1, &A1B, ["pdfa1:6.7.9-2", "pdfa1:6.7.9-3"]),
        (2, &A2B, ["pdfa2:6.6.2.3.1-1", "pdfa2:6.6.2.3.1-2"]),
    ] {
        let bytes = file(n, &body, None);
        let free = report(&bytes, part);
        let count = |report: &Report, rule: &str| {
            report
                .findings
                .iter()
                .filter(|finding| finding.rule == rule)
                .count()
        };
        assert_eq!((count(&free, described), count(&free, typed)), (1, 0));
        let mut undecided = 0;
        for ceiling in 1.. {
            let mut options = Options {
                part: Some(part),
                ..Options::default()
            };
            options.limits.ceiling.items = ceiling;
            let report = check_bytes(Bytes::from(bytes.clone()), &options).expect("check");
            let engine = |rule: &str| {
                report
                    .unchecked
                    .iter()
                    .any(|item| item.rule == rule && item.cause == Cause::Engine)
            };
            if engine(typed) {
                undecided += 1;
                assert!(
                    engine(described) || count(&report, described) > 0,
                    "{}: ceiling {ceiling} — -2 unchecked, -1 counted",
                    part.name
                );
            } else if !engine(described) {
                break;
            }
            assert!(ceiling < 100_000, "{}", part.name);
        }
        println!("{}: ceilings with -2 'unchecked' {undecided}", part.name);
        assert!(undecided >= 400, "{}: {undecided}", part.name);
    }
}

fn report_of(bytes: &[u8]) -> Report {
    report(bytes, &A2B)
}

/// Check 5: a value of an own type with a cycle (`Point.x` — `Point`) nested at the depth limit of
/// the model `XMP_DEPTH` and beyond — no panics and no hangs; -2 is decided or 'unchecked'.
#[test]
fn own_type_cycle_at_depth_limit() {
    let cyclic = edited(&[(
        "<pdfaField:valueType>Text</pdfaField:valueType>",
        "<pdfaField:valueType>Point</pdfaField:valueType>",
    )]);
    for depth in [ifpdf_xmp::XMP_DEPTH - 16, ifpdf_xmp::XMP_DEPTH + 16] {
        let open = "<point:x rdf:parseType=\"Resource\">".repeat(depth);
        let close = "</point:x>".repeat(depth);
        let value = format!(
            "<ex:where rdf:parseType=\"Resource\" xmlns:point=\"http://example.com/ns/point#\">\
             {open}<point:x>1</point:x>{close}</ex:where>"
        );
        let bytes = file(2, &format!("{cyclic}\n{}", props(EX, &value)), None);
        let start = Instant::now();
        let report = report(&bytes, &A2B);
        let decided = report
            .findings
            .iter()
            .any(|finding| finding.rule == "pdfa2:6.6.2.3.1-2")
            || report
                .unchecked
                .iter()
                .any(|item| item.rule == "pdfa2:6.6.2.3.1-2");
        println!("type cycle, depth {depth}: {:?}", start.elapsed());
        assert!(decided, "{depth}");
    }
}
