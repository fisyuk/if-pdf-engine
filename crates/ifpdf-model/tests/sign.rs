//! Signatures at write: when a document is signed and which `pdf.signature` warnings
//! `Document::save` (the full write) gives. Appending and its signature rules belong to the
//! product: `pdfe-incremental/tests/sign.rs`.
mod common;

use common::{MARK, build, objects, stream};
use ifpdf_model::{Bytes, Dict, Document, Limits, Name, ObjId, Object, Put, SaveOptions};

const FULL: &str = "full save makes digital signatures invalid";
const UNCHECKED: &str = "signature fields are not checked: ";
const FINAL: &str = "certifying signature forbids any edit (DocMDP P = 1, ISO 32000-1 Table 254)";

/// Page 3 and a catalog with the keys `catalog`; `extra` — the other bodies.
fn file(catalog: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let catalog = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let mut list = objects(&[
        (1, catalog.as_str()),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >>",
        ),
    ]);
    list.push((4, stream("", MARK)));
    list.extend(objects(extra));
    build("1.7", &list, "", &[])
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

/// The `pdf.signature` texts of the write.
fn signature(doc: &Document, options: &SaveOptions) -> Vec<String> {
    doc.save(options)
        .unwrap()
        .warnings
        .into_iter()
        .filter(|warning| warning.code == "pdf.signature")
        .map(|warning| warning.text)
        .collect()
}

fn full(catalog: &str, extra: &[(u32, &str)]) -> Vec<String> {
    signature(&open(&file(catalog, extra)), &SaveOptions::default())
}

/// An edit: a key in the page dictionary.
fn touch(doc: &mut Document) {
    doc.edit(ObjId::new(3, 0), |put| {
        if let ifpdf_model::Put::Object(Object::Dict(dict)) = put {
            dict.insert(Name::new("Rotate"), Object::Int(90));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn unsigned_document_has_no_warning() {
    assert!(full("", &[]).is_empty());
    assert!(full("/AcroForm << /Fields [] >>", &[]).is_empty());
}

#[test]
fn perms_means_signed() {
    assert_eq!(full("/Perms << /DocMDP 5 0 R >>", &[(5, "<< >>")]), [FULL]);
}

#[test]
fn append_only_flag_means_signed() {
    assert_eq!(full("/AcroForm << /Fields [] /SigFlags 3 >>", &[]), [FULL]);
    assert_eq!(
        full(
            "/AcroForm 5 0 R",
            &[(5, "<< /Fields [] /SigFlags 6 0 R >>"), (6, "2")]
        ),
        [FULL]
    );
    // Bit 1 SignaturesExist — an empty signature field, not a signature.
    assert!(full("/AcroForm << /Fields [] /SigFlags 1 >>", &[]).is_empty());
}

#[test]
fn signature_field_with_value_means_signed() {
    let form = "/AcroForm << /Fields [5 0 R] >>";
    assert_eq!(
        full(
            form,
            &[
                (5, "<< /FT /Sig /T (s) /V 6 0 R >>"),
                (6, "<< /Type /Sig >>")
            ]
        ),
        [FULL]
    );
    // A signature field without /V — empty.
    assert!(full(form, &[(5, "<< /FT /Sig /T (s) >>")]).is_empty());
    // /V not a dictionary (a reference to a missing one, a string, an array by reference) — not a
    // signature.
    assert!(full(form, &[(5, "<< /FT /Sig /T (s) /V 9 0 R >>")]).is_empty());
    assert!(full(form, &[(5, "<< /FT /Sig /T (s) /V (v) >>")]).is_empty());
    assert!(full(form, &[(5, "<< /FT /Sig /T (s) /V 6 0 R >>"), (6, "[1 2]")]).is_empty());
    // Another field with a dictionary /V — not a signature.
    assert!(full(form, &[(5, "<< /FT /Tx /T (s) /V << >> >>")]).is_empty());
}

#[test]
fn field_type_and_value_are_inherited() {
    let form = "/AcroForm << /Fields [5 0 R] >>";
    // /FT at the parent, /V at the child.
    assert_eq!(
        full(
            form,
            &[
                (5, "<< /FT /Sig /T (p) /Kids [6 0 R] >>"),
                (6, "<< /Parent 5 0 R /T (k) /V << /Type /Sig >> >>"),
            ]
        ),
        [FULL]
    );
    // /V at the parent, /FT at the child (Table 220: /V is inherited too).
    assert_eq!(
        full(
            form,
            &[
                (5, "<< /T (p) /V << /Type /Sig >> /Kids [6 0 R] >>"),
                (6, "<< /Parent 5 0 R /T (k) /FT /Sig >>"),
            ]
        ),
        [FULL]
    );
}

#[test]
fn repeated_field_is_walked_once() {
    // A cycle in /Kids: the walk ends, no signature.
    assert!(
        full(
            "/AcroForm << /Fields [5 0 R] >>",
            &[
                (5, "<< /T (a) /Kids [6 0 R] >>"),
                (6, "<< /T (b) /Kids [5 0 R] >>"),
            ]
        )
        .is_empty()
    );
}

#[test]
fn unreadable_fields_are_a_warning() {
    let unchecked = |warnings: Vec<String>| {
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with(UNCHECKED), "{warnings:?}");
    };
    unchecked(full("/AcroForm 5 0 R", &[(5, "7")]));
    unchecked(full("/AcroForm << /Fields 5 0 R >>", &[(5, "<< >>")]));
    // A field read error (a dictionary with an odd number of items).
    unchecked(full("/AcroForm << /Fields [5 0 R] >>", &[(5, "<< /FT >>")]));
    // /Kids nesting beyond the limit.
    let mut extra = Vec::new();
    let depth = Limits::default().depth as u32 + 2;
    for number in 0..depth {
        extra.push((
            10 + number,
            format!("<< /T (f) /Kids [{} 0 R] >>", 11 + number),
        ));
    }
    extra.push((10 + depth, "<< /T (f) >>".to_string()));
    let extra: Vec<(u32, &str)> = extra
        .iter()
        .map(|(number, body)| (*number, body.as_str()))
        .collect();
    unchecked(full("/AcroForm << /Fields [10 0 R] >>", &extra));
}

/// A full write with edits of a signed document — the same warning as without edits: with `/Perms`
/// and with a single approval signature (only the product's appending keeps it).
#[test]
fn full_write_warns_about_signatures_with_edits() {
    let signed = file(
        "/Perms << /DocMDP 5 0 R /UR3 5 0 R >> /AcroForm << /Fields [6 0 R] /SigFlags 3 >>",
        &[(5, "<< >>"), (6, "<< /FT /Sig /T (s) /V << >> >>")],
    );
    let mut doc = open(&signed);
    touch(&mut doc);
    assert_eq!(signature(&doc, &SaveOptions::default()), [FULL]);
    let approval = file(
        "/AcroForm << /Fields [6 0 R] /SigFlags 3 >>",
        &[(6, "<< /FT /Sig /T (s) /V << >> >>")],
    );
    let mut doc = open(&approval);
    touch(&mut doc);
    assert_eq!(signature(&doc, &SaveOptions::default()), [FULL]);
}

/// A certifying signature: `/Perms /DocMDP 5 0 R`, the signature dictionary 5 with `/Reference`
/// `references`; `extra` — the other bodies.
fn certified(references: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let signature = format!("<< /Type /Sig /Reference {references} >>");
    let mut bodies = vec![(5, signature.as_str())];
    bodies.extend_from_slice(extra);
    file("/Perms << /DocMDP 5 0 R >>", &bodies)
}

/// A DocMDP reference with the parameters `params`.
fn docmdp(params: &str) -> String {
    format!("[<< /Type /SigRef /TransformMethod /DocMDP {params} >>]")
}

/// DocMDP P = 1 (ISO 32000-1 Table 254: 'No changes to the document shall be permitted'): the full
/// write — the former warning and the text about P = 1. The appending refusal belongs to the
/// product.
#[test]
fn docmdp_p1_is_named_in_the_full_write_warning() {
    let bytes = certified(
        &docmdp("/TransformParams << /Type /TransformParams /P 1 /V /1.2 >>"),
        &[],
    );
    assert_eq!(
        signature(&open(&bytes), &SaveOptions::default()),
        [format!("{FULL}; {FINAL}")]
    );
}

/// `null` is the same as no key (ISO 32000-1 §7.3.7), and a reference to a `null` object or to a
/// missing one is too (§7.3.10): `/Perms null` is not a signature.
#[test]
fn null_is_an_absent_key() {
    assert!(full("/Perms null", &[]).is_empty());
    assert!(full("/Perms 5 0 R", &[(5, "null")]).is_empty());
    assert!(full("/Perms 9 0 R", &[]).is_empty());
    assert!(full("/AcroForm null", &[]).is_empty());
    assert!(full("/AcroForm << /Fields null /SigFlags null >>", &[]).is_empty());
    assert!(
        full(
            "/AcroForm << /Fields [5 0 R] >>",
            &[(5, "<< /T (a) /Kids null >>")]
        )
        .is_empty()
    );
    assert!(
        full(
            "/AcroForm << /Fields [5 0 R] >>",
            &[(5, "<< /T (a) /Kids 6 0 R >>"), (6, "null")]
        )
        .is_empty()
    );
    // /FT null at the child — the parent's /FT /Sig is inherited.
    assert_eq!(
        full(
            "/AcroForm << /Fields [5 0 R] >>",
            &[
                (5, "<< /FT /Sig /T (p) /Kids [6 0 R] >>"),
                (6, "<< /Parent 5 0 R /FT null /T (k) /V << >> >>"),
            ]
        ),
        [FULL]
    );
}

fn name(text: &str) -> Object {
    Object::Name(Name::new(text))
}

fn dict(pairs: Vec<(&str, Object)>) -> Object {
    Object::Dict(
        Dict::from_pairs(
            pairs
                .into_iter()
                .map(|(key, value)| (Name::new(key), value))
                .collect(),
        )
        .unwrap(),
    )
}

/// The signature rule reads the original revision: an edit that removed `/Perms`, changed P or
/// replaced the catalog does not lift the P = 1 text of the full write; the 'signed' sign is also
/// by the original, and an edit that added `/Perms` does not create a signature. The appending ban
/// under the same edits belongs to the product.
#[test]
fn signatures_are_read_from_the_source() {
    let bytes = certified(&docmdp("/TransformParams << /P 1 >>"), &[]);
    let refused = |doc: &Document| {
        assert_eq!(
            signature(doc, &SaveOptions::default()),
            [format!("{FULL}; {FINAL}")]
        );
    };
    // /Perms removed from the catalog.
    let mut doc = open(&bytes);
    doc.edit(ObjId::new(1, 0), |put| {
        if let Put::Object(Object::Dict(catalog)) = put {
            catalog.remove(b"Perms");
        }
        Ok(())
    })
    .unwrap();
    assert!(doc.catalog().get(b"Perms").is_none());
    refused(&doc);
    // P = 2 instead of 1.
    let mut doc = open(&bytes);
    let reference = dict(vec![
        ("TransformMethod", name("DocMDP")),
        ("TransformParams", dict(vec![("P", Object::Int(2))])),
    ]);
    doc.put(
        ObjId::new(5, 0),
        Put::Object(dict(vec![("Reference", Object::Array(vec![reference]))])),
    )
    .unwrap();
    refused(&doc);
    // A new catalog without /Perms.
    let mut doc = open(&bytes);
    let catalog = doc
        .add(Put::Object(dict(vec![
            ("Type", name("Catalog")),
            ("Pages", Object::Ref(ObjId::new(2, 0))),
        ])))
        .unwrap();
    doc.set_trailer(Name::new("Root"), Some(Object::Ref(catalog)))
        .unwrap();
    assert!(doc.catalog().get(b"Perms").is_none());
    refused(&doc);
    // An unsigned original: /Perms from an edit — not a signature.
    let mut doc = open(&file("", &[]));
    doc.edit(ObjId::new(1, 0), |put| {
        if let Put::Object(Object::Dict(catalog)) = put {
            catalog.insert(Name::new("Perms"), dict(vec![("DocMDP", dict(vec![]))]));
        }
        Ok(())
    })
    .unwrap();
    assert!(signature(&doc, &SaveOptions::default()).is_empty());
}

/// Rights that cannot be read (broken `/TransformParams`, `/Reference`, `/Perms`, the signature
/// dictionary): the full write — the former warning. The appending refusal with edits belongs to
/// the product.
#[test]
fn unreadable_docmdp_keeps_the_full_write_warning() {
    let cases = [
        certified(&docmdp("/TransformParams 7"), &[]),
        certified(&docmdp("/TransformParams << /P (1) >>"), &[]),
        certified(&docmdp("/TransformParams << /P 0 >>"), &[]),
        certified(&docmdp("/TransformParams << /P 7 >>"), &[]),
        certified("5", &[]),
        certified("[7]", &[]),
        file("/Perms 5 0 R", &[(5, "7")]),
        file("/Perms << /DocMDP 5 0 R >>", &[(5, "(sig)")]),
        file("/Perms << /DocMDP 5 0 R >>", &[(5, "<< /Type >>")]),
    ];
    for bytes in cases {
        assert_eq!(signature(&open(&bytes), &SaveOptions::default()), [FULL]);
    }
}

/// `/Perms` and its `/DocMDP` by the chain 20 -> 21 read at the end (ISO 32000-2 §7.3.10): the
/// warning of the value written in place, P = 1 named. F4: a field by a chain that loops: the
/// fields are not checked, with the loop text.
#[test]
fn chains_in_signature_keys_are_read_at_the_end() {
    let params = docmdp("/TransformParams << /P 1 >>");
    let signature = format!("<< /Type /Sig /Reference {params} >>");
    let twin = full("/Perms << /DocMDP 5 0 R >>", &[(5, &signature)]);
    assert_eq!(twin, [format!("{FULL}; {FINAL}")]);
    let perms = full(
        "/Perms 20 0 R",
        &[(20, "21 0 R"), (21, "<< /DocMDP 5 0 R >>"), (5, &signature)],
    );
    assert_eq!(perms, twin);
    let value = full(
        "/Perms << /DocMDP 20 0 R >>",
        &[(20, "21 0 R"), (21, &signature)],
    );
    assert_eq!(value, twin);
    let looped = full(
        "/AcroForm << /Fields [20 0 R] >>",
        &[(20, "21 0 R"), (21, "20 0 R")],
    );
    assert_eq!(
        looped,
        [format!(
            "{UNCHECKED}object 20 0 refers to a reference chain that loops at object 20 0"
        )]
    );
}
