//! PDF/X guard: maintenance of dates (`maintain`, T31) and removal of the claim (`drop_claim`,
//! T35) through `Guard::save`; relations (1)–(5) are in `common/relations.rs`. The base is B_X4 of
//! the mutation pairs of P1b (`common`). Records: `doc.save_options()`; the record without the
//! guard has the same parameters, before `Guard::save`.
mod common;
#[path = "common/relations.rs"]
mod relations;

use ifpdf_conform::testing::toy::{DONE, TOY};
use ifpdf_conform::{
    Claim, Date, Edit, Error, Guard, Limits, OnBreak, Options, Preserve, Preserved, RuleSet,
    Verdict,
};
use ifpdf_model::{
    Body, Bytes, Dict, Document, EditOptions, Name, ObjId, Object, Put, Saved, StreamData,
};
use ifpdf_pdfx::output_intents::{self, IntentEdit, IntentLimits};
use ifpdf_pdfx::{SET, X1a2001, X1a2003, X4, X5g};
use ifpdf_xmp::Value;

use common::{Base, swap};
use relations::{Run, packet, relations};

const OLD: &str = "2026-01-02T10:00:00+00:00";

/// The maintenance date d has the zone +03:00.
fn d() -> Date {
    Date::new(2027, 3, 4, 15, 30, 0, Some(180)).unwrap()
}

fn d_pdf() -> Object {
    Object::Str(d().pdf().unwrap())
}

fn d_xmp() -> Value {
    Value::Text(d().xmp().unwrap())
}

fn old() -> Value {
    Value::Text(OLD.to_string())
}

fn open(bytes: &[u8]) -> Document {
    relations::open(bytes).unwrap()
}

fn pdfx() -> Vec<&'static dyn RuleSet> {
    vec![&SET]
}

// --- Edits of the caller ---

type Mutation = fn(&mut Document);

/// A content edit: a new content stream of page 1 (`PageEdit::set_contents`).
fn edit_content(doc: &mut Document) {
    doc.edit_pages(|edit| {
        let id = edit.batch().add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(b"q Q".to_vec())),
        })?;
        edit.set_contents(1, &[id])
    })
    .unwrap();
}

/// The same `/Info` again: a metadata edit.
fn same_info(doc: &mut Document) {
    let id = doc
        .store()
        .trailer()
        .get(b"Info")
        .and_then(Object::as_ref_id)
        .unwrap();
    let info = doc.info().unwrap().clone();
    doc.put(id, Put::Object(Object::Dict(info))).unwrap();
}

/// A new `/Info` `/Title` through `Document::batch` (XMP keeps the old title) breaks
/// `pdfx.meta.info_xmp` in X-4.
fn new_title(doc: &mut Document) {
    let id = doc
        .store()
        .trailer()
        .get(b"Info")
        .and_then(Object::as_ref_id)
        .unwrap();
    let mut info = doc.info().unwrap().clone();
    info.insert(Name::new("Title"), Object::Str(b"Other".to_vec()));
    doc.batch(|batch| batch.put(id, Put::Object(Object::Dict(info))))
        .unwrap();
}

/// The `GTS_PDFX` intents removed (`output_intents::edit`) break `pdfx.oi.count`.
fn remove_intents(doc: &mut Document) {
    output_intents::edit(
        doc,
        &IntentEdit::Remove(Some(b"GTS_PDFX".to_vec())),
        &IntentLimits::default(),
    )
    .unwrap();
}

/// A catalog key through `doc.batch`.
fn catalog_key(doc: &mut Document, key: &str, value: Object) {
    let root = doc.store().root().unwrap();
    doc.batch(|batch| {
        batch.edit(root, |put| {
            if let Put::Object(Object::Dict(catalog)) = put {
                catalog.insert(Name::new(key), value);
            }
            Ok(())
        })
    })
    .unwrap();
}

// --- Run ---

struct Outcome {
    input: Vec<u8>,
    doc: Document,
    guard: Guard,
    reference: Vec<u8>,
    changed: Vec<ObjId>,
    trailer: Dict,
    result: Result<Preserved, Error>,
}

fn run(
    input: Vec<u8>,
    sets: &[&'static dyn RuleSet],
    on_break: OnBreak,
    edit: impl FnOnce(&mut Document),
) -> Outcome {
    let mut doc = open(&input);
    let guard = Guard::begin(&doc, sets, &Limits::default()).unwrap();
    edit(&mut doc);
    let options = *doc.save_options();
    let reference = doc.save(&options).unwrap().bytes.to_vec();
    let changed = doc.store().changed().collect();
    let trailer = doc.store().trailer().clone();
    let result = guard.save(&mut doc, &preserve(on_break), &options);
    Outcome {
        input,
        doc,
        guard,
        reference,
        changed,
        trailer,
        result,
    }
}

fn preserve(on_break: OnBreak) -> Preserve {
    Preserve {
        date: d(),
        on_break,
    }
}

/// Relations (1)/(1′)–(5) of the record `saved`.
fn assert_relations(outcome: &Outcome, preserved: &Preserved, edit: Option<Edit>) {
    assert_saved(outcome, &preserved.saved, preserved, edit);
}

fn assert_saved(outcome: &Outcome, saved: &Saved, preserved: &Preserved, edit: Option<Edit>) {
    let violated = relations(&Run {
        input: &outcome.input,
        reference: &outcome.reference,
        output: &saved.bytes,
        date: &d(),
        edit,
        dropped: &preserved.dropped,
        warnings: &preserved.warnings,
    });
    assert!(violated.is_empty(), "{violated:#?}");
}

/// `Ok` and the relations; the output opens.
fn kept(
    base: &Base,
    edit: Option<Edit>,
    on_break: OnBreak,
    f: impl FnOnce(&mut Document),
) -> (Outcome, Document) {
    let outcome = run(base.bytes(), &pdfx(), on_break, f);
    let preserved = outcome.result.as_ref().unwrap();
    assert_relations(&outcome, preserved, edit);
    let out = open(&preserved.saved.bytes);
    (outcome, out)
}

fn refused(outcome: &Outcome) -> &Error {
    outcome.result.as_ref().expect_err("expected Err")
}

// --- Reading the dates ---

fn mod_date(doc: &Document) -> Option<Object> {
    doc.info().unwrap().get(b"ModDate").cloned()
}

fn xmp_dates(doc: &Document, name: &str) -> Vec<Value> {
    let (_, packet) = packet(doc).unwrap().unwrap();
    packet
        .properties()
        .iter()
        .filter(|p| p.uri == "http://ns.adobe.com/xap/1.0/" && p.name == name)
        .map(|p| p.value.clone())
        .collect()
}

/// Output dates: `ModDate`, `ModifyDate` are d or as in the input; `MetadataDate` is d.
fn assert_dates(input: &Document, out: &Document, content: bool) {
    let expect = |was: Vec<Value>| if content { vec![d_xmp()] } else { was };
    assert_eq!(
        mod_date(out),
        if content {
            Some(d_pdf())
        } else {
            mod_date(input)
        }
    );
    assert_eq!(
        xmp_dates(out, "ModifyDate"),
        expect(xmp_dates(input, "ModifyDate"))
    );
    assert_eq!(xmp_dates(out, "MetadataDate"), vec![d_xmp()]);
}

fn mirrored() -> Base {
    let mut base = Base::x4();
    base.description = " xmlns:pdfx=\"http://ns.adobe.com/pdfx/1.3/\"".to_string();
    base.props
        .push("<pdfx:GTS_PDFXVersion>PDF/X-4</pdfx:GTS_PDFXVersion>".to_string());
    base.props
        .push("<pdfx:GTS_PDFXConformance>PDF/X-4</pdfx:GTS_PDFXConformance>".to_string());
    base.info.push_str(" /GTS_PDFXConformance (PDF/X-4)");
    base
}

/// The `/Info` claim of the old part (`version`, `conformance`); the packet has no `pdfxid`.
fn old_part(version: &str, conformance: Option<&str>, xmp: bool) -> Base {
    let mut base = Base::x4();
    base.set("<pdfxid:", None);
    let mut info = format!("/GTS_PDFXVersion ({version})");
    if let Some(conformance) = conformance {
        info.push_str(&format!(" /GTS_PDFXConformance ({conformance})"));
    }
    base.info = base.info.replace("/GTS_PDFXVersion (PDF/X-4)", &info);
    if !xmp {
        base.catalog = base.catalog.replace(" /Metadata 4 0 R", "");
    }
    base
}

fn report(bytes: &[u8], part: &'static ifpdf_conform::Part) -> ifpdf_conform::Report {
    let options = Options {
        part: Some(part),
        limits: Limits::default(),
    };
    ifpdf_conform::check(&open(bytes), &SET, &options).unwrap()
}

fn has(report: &ifpdf_conform::Report, rule: &str) -> bool {
    report.findings.iter().any(|f| f.rule == rule)
}

// --- Cases ---

/// Case 1: a content edit: all three dates = d.
#[test]
fn content_edit_keeps_three_dates() {
    let base = Base::x4();
    let (outcome, out) = kept(&base, Some(Edit::Content), OnBreak::Refuse, edit_content);
    assert_dates(&open(&outcome.input), &out, true);
}

/// Case 2: the same `/Info` again: only `MetadataDate`.
#[test]
fn info_rewrite_keeps_metadata_date() {
    let base = Base::x4();
    let (outcome, out) = kept(&base, Some(Edit::MetadataOnly), OnBreak::Refuse, same_info);
    assert_dates(&open(&outcome.input), &out, false);
    assert_eq!(
        mod_date(&out),
        Some(Object::Str(b"D:20260102100000Z".to_vec()))
    );
    assert_eq!(xmp_dates(&out, "ModifyDate"), vec![old()]);
}

/// Case 3: no edits: no maintenance.
#[test]
fn no_edit_no_maintenance() {
    let base = Base::x4();
    let (outcome, out) = kept(&base, None, OnBreak::Refuse, |_| {});
    let input = open(&outcome.input);
    assert_eq!(out.info(), input.info());
    assert_eq!(
        packet(&out).unwrap().unwrap().0,
        packet(&input).unwrap().unwrap().0
    );
}

/// Case 4: `/PieceInfo` and `touch_contents` (writes its own `ModDate`): maintenance before the
/// check.
#[test]
fn maintenance_before_check() {
    let mut base = Base::x4();
    base.catalog.push_str(" /PieceInfo << >>");
    let (outcome, out) = kept(&base, Some(Edit::Content), OnBreak::Refuse, |doc| {
        doc.edit_pages(|edit| {
            let id = edit.batch().add(Put::Stream {
                dict: Dict::default(),
                data: StreamData::Plain(Bytes::from(b"q Q".to_vec())),
            })?;
            edit.set_contents(1, &[id])?;
            edit.touch_contents(&[1], &[], &EditOptions { modified: None })
        })
        .unwrap();
        assert_ne!(mod_date(doc), mod_date(&open(&base.bytes())));
    });
    assert_dates(&open(&outcome.input), &out, true);
}

/// Case 5: empty `xmp:ModifyDate` are not written; `pdfx.meta.required` both before and after.
#[test]
fn empty_modify_date_is_skipped() {
    for empty in ["<xmp:ModifyDate/>", "<xmp:ModifyDate></xmp:ModifyDate>"] {
        let mut base = Base::x4();
        base.set("<xmp:ModifyDate>", Some(empty));
        let (outcome, out) = kept(&base, Some(Edit::Content), OnBreak::Refuse, edit_content);
        assert_eq!(
            xmp_dates(&out, "ModifyDate"),
            vec![Value::Text(String::new())]
        );
        assert_eq!(xmp_dates(&out, "MetadataDate"), vec![d_xmp()]);
        assert!(has(&report(&outcome.input, &X4), "pdfx.meta.required"));
        let saved = outcome.result.as_ref().unwrap().saved.bytes.to_vec();
        assert!(has(&report(&saved, &X4), "pdfx.meta.required"));
    }
}

/// Case 6: `/ModDate ()`, `p=""`, `/ModDate 5` are not written; `/ModDate 10 0 R` gets a direct
/// string d, object 10 as in the input.
#[test]
fn empty_and_odd_dates() {
    let mut base = Base::x4();
    base.info = base.info.replace("(D:20260102100000Z)", "()");
    base.set("<xmp:MetadataDate>", None);
    base.description = " xmp:MetadataDate=\"\"".to_string();
    let (_, out) = kept(&base, Some(Edit::Content), OnBreak::Refuse, edit_content);
    assert_eq!(mod_date(&out), Some(Object::Str(Vec::new())));
    assert_eq!(
        xmp_dates(&out, "MetadataDate"),
        vec![Value::Text(String::new())]
    );
    assert_eq!(xmp_dates(&out, "ModifyDate"), vec![d_xmp()]);

    let mut base = Base::x4();
    base.info = base.info.replace("(D:20260102100000Z)", "5");
    let (_, out) = kept(&base, Some(Edit::Content), OnBreak::Refuse, edit_content);
    assert_eq!(mod_date(&out), Some(Object::Int(5)));

    let mut base = Base::x4();
    base.info = base.info.replace("(D:20260102100000Z)", "10 0 R");
    base.extra.push("(D:20260102100000Z)".to_string());
    let (_, out) = kept(&base, Some(Edit::Content), OnBreak::Refuse, edit_content);
    assert_eq!(mod_date(&out), Some(d_pdf()));
    let ten = out.get(ObjId::new(10, 0)).unwrap().unwrap();
    assert_eq!(
        ten.body,
        Body::Object(Object::Str(b"D:20260102100000Z".to_vec()))
    );
}

/// Case 7: dates as attributes of `rdf:Description`, as with elements (cases 1 and 2).
#[test]
fn attribute_dates() {
    let mut base = Base::x4();
    base.set("<xmp:ModifyDate>", None);
    base.set("<xmp:MetadataDate>", None);
    base.description = format!(" xmp:ModifyDate=\"{OLD}\" xmp:MetadataDate=\"{OLD}\"");
    let (outcome, out) = kept(&base, Some(Edit::Content), OnBreak::Refuse, edit_content);
    assert_dates(&open(&outcome.input), &out, true);
    let (outcome, out) = kept(&base, Some(Edit::MetadataOnly), OnBreak::Refuse, same_info);
    assert_dates(&open(&outcome.input), &out, false);
}

/// Case 8: the prefix `xap:`: dates are maintained (lookup by URI).
#[test]
fn xap_prefix() {
    let mut base = Base::x4();
    base.description = " xmlns:xap=\"http://ns.adobe.com/xap/1.0/\"".to_string();
    base.set(
        "<xmp:ModifyDate>",
        Some(&format!("<xap:ModifyDate>{OLD}</xap:ModifyDate>")),
    );
    base.set(
        "<xmp:MetadataDate>",
        Some(&format!("<xap:MetadataDate>{OLD}</xap:MetadataDate>")),
    );
    let (outcome, out) = kept(&base, Some(Edit::Content), OnBreak::Refuse, edit_content);
    assert_dates(&open(&outcome.input), &out, true);
}

/// Case 9: `xmp:ModifyDate` with `rdf:parseType="Resource"`: a content edit gives
/// `Err(pdfx.maintain)` without traces; a metadata edit gives `Ok`, `ModifyDate` untouched.
#[test]
fn non_text_modify_date() {
    let mut base = Base::x4();
    base.description = " xmlns:q=\"http://example.org/q/\"".to_string();
    base.set(
        "<xmp:ModifyDate>",
        Some(&format!(
            "<xmp:ModifyDate rdf:parseType=\"Resource\"><rdf:value>{OLD}</rdf:value>\
             <q:x>y</q:x></xmp:ModifyDate>"
        )),
    );
    let outcome = run(base.bytes(), &pdfx(), OnBreak::Refuse, edit_content);
    let error = refused(&outcome);
    assert_eq!(error.code, "pdfx.maintain");
    assert!(error.message.contains("ModifyDate"), "{error}");
    assert_eq!(
        outcome.doc.store().changed().collect::<Vec<_>>(),
        outcome.changed
    );
    assert_eq!(*outcome.doc.store().trailer(), outcome.trailer);

    let (outcome, out) = kept(&base, Some(Edit::MetadataOnly), OnBreak::Refuse, same_info);
    assert_eq!(
        xmp_dates(&out, "ModifyDate"),
        xmp_dates(&open(&outcome.input), "ModifyDate")
    );
    assert_eq!(xmp_dates(&out, "MetadataDate"), vec![d_xmp()]);
}

/// Case 10: the packet is unreadable (`/Filter /DCTDecode`) with an `/Info` claim of X-1a:2003.
#[test]
fn unreadable_packet() {
    let mut base = old_part("PDF/X-1a:2003", None, true);
    base.meta_dict.push_str(" /Filter /DCTDecode");
    let outcome = run(base.bytes(), &pdfx(), OnBreak::Refuse, edit_content);
    assert_eq!(refused(&outcome).code, "pdfx.maintain");
}

/// Case 11: `/Info` claims of X-1a:2003 and X-1a:2001, with and without a packet: all three dates =
/// d under any edit.
#[test]
fn old_parts_keep_all_dates() {
    type Old = (
        &'static str,
        Option<&'static str>,
        &'static ifpdf_conform::Part,
    );
    let parts: [Old; 2] = [
        ("PDF/X-1a:2003", None, &X1a2003),
        ("PDF/X-1:2001", Some("PDF/X-1a:2001"), &X1a2001),
    ];
    for (version, conformance, part) in parts {
        for xmp in [true, false] {
            let base = old_part(version, conformance, xmp);
            let claims = SET
                .identify(&open(&base.bytes()), &Limits::default())
                .unwrap()
                .claims;
            assert_eq!(claims.iter().map(|c| c.part).collect::<Vec<_>>(), [part]);
            let edits: [(Edit, Mutation); 2] = [
                (Edit::Content, edit_content),
                (Edit::MetadataOnly, same_info),
            ];
            for (kind, edit) in edits {
                let (_, out) = kept(&base, Some(kind), OnBreak::Refuse, edit);
                assert_eq!(mod_date(&out), Some(d_pdf()), "{version} {xmp} {kind:?}");
                if xmp {
                    assert_eq!(xmp_dates(&out, "ModifyDate"), vec![d_xmp()]);
                    assert_eq!(xmp_dates(&out, "MetadataDate"), vec![d_xmp()]);
                }
            }
        }
    }
}

/// Case 12: two claims (XMP X-4, `/Info` X-1a:2003), the same `/Info`: the union of the columns.
#[test]
fn two_claims_union_of_columns() {
    let mut base = Base::x4();
    base.info = base.info.replace("(PDF/X-4)", "(PDF/X-1a:2003)");
    assert_eq!(
        SET.identify(&open(&base.bytes()), &Limits::default())
            .unwrap()
            .claims
            .len(),
        2
    );
    let (outcome, out) = kept(&base, Some(Edit::MetadataOnly), OnBreak::Refuse, same_info);
    assert_dates(&open(&outcome.input), &out, true);
}

/// Case 13 (and 13b without `/Type` in `/Metadata`): breakage of `pdfx.meta.info_xmp`; `Refuse`,
/// then `Drop` by the same guard: the X-4 claim is removed from all carriers.
#[test]
fn broken_info_xmp_refuse_then_drop() {
    for typed in [true, false] {
        let mut base = mirrored();
        if !typed {
            base.meta_dict = "/Subtype /XML".to_string();
        }
        let mut outcome = run(base.bytes(), &pdfx(), OnBreak::Refuse, new_title);
        let error = refused(&outcome);
        assert_eq!(error.code, "conform.broken");
        assert_eq!(error.broken, [("PDF/X-4", "pdfx.meta.info_xmp")]);
        assert_eq!(xmp_dates(&outcome.doc, "MetadataDate"), vec![d_xmp()]);
        let refused_dates = (
            mod_date(&outcome.doc),
            xmp_dates(&outcome.doc, "ModifyDate"),
            xmp_dates(&outcome.doc, "MetadataDate"),
        );
        let options = *outcome.doc.save_options();
        let preserved = outcome
            .guard
            .save(&mut outcome.doc, &preserve(OnBreak::Drop), &options)
            .unwrap();
        assert_eq!(preserved.dropped.len(), 1);
        assert_eq!(preserved.dropped[0].part, &X4);
        assert!(
            preserved
                .warnings
                .iter()
                .any(|n| n.code == "conform.dropped" && n.text.contains("pdfx.meta.info_xmp"))
        );
        assert_saved(
            &outcome,
            &preserved.saved,
            &preserved,
            Some(Edit::MetadataOnly),
        );
        let saved = preserved.saved.bytes.to_vec();
        let out = open(&saved);
        let options = Options {
            part: None,
            limits: Limits::default(),
        };
        assert_eq!(
            ifpdf_conform::check(&out, &SET, &options).unwrap().verdict,
            Verdict::NotClaimed
        );
        assert_eq!(
            (
                mod_date(&out),
                xmp_dates(&out, "ModifyDate"),
                xmp_dates(&out, "MetadataDate"),
            ),
            refused_dates
        );
        let input = open(&outcome.input);
        assert_eq!(mod_date(&out), mod_date(&input), "13b: ModDate");
        assert_eq!(
            xmp_dates(&out, "ModifyDate"),
            vec![old()],
            "13b: ModifyDate"
        );
        assert!(out.info().unwrap().get(b"GTS_PDFXVersion").is_none());
        assert!(out.info().unwrap().get(b"GTS_PDFXConformance").is_none());
        let (_, packet) = packet(&out).unwrap().unwrap();
        assert!(
            !packet
                .properties()
                .iter()
                .any(|p| p.name.starts_with("GTS_PDFX"))
        );
    }
}

/// Case 14: breakage of `pdfx.oi.count`, `Drop`: the claim is removed, the intents do not come
/// back.
#[test]
fn broken_intents_drop() {
    let base = Base::x4();
    let (outcome, out) = kept(&base, Some(Edit::Content), OnBreak::Drop, remove_intents);
    let preserved = outcome.result.as_ref().unwrap();
    assert_eq!(preserved.dropped.len(), 1);
    assert!(out.catalog().get(b"OutputIntents").is_none());
    assert!(
        open(&outcome.reference)
            .catalog()
            .get(b"OutputIntents")
            .is_none()
    );
}

/// Case 15: two claims (XMP X-4; `/Info` X-1a:2003 with a mirror), `info_xmp` of X-4 is already
/// violated in the input; the breakage of `pdfx.perms` removes only X-4.
#[test]
fn drop_by_value_keeps_other_claim() {
    let mut base = Base::x4();
    base.info = base.info.replace("(PDF/X-4)", "(PDF/X-1a:2003)");
    base.description = " xmlns:pdfx=\"http://ns.adobe.com/pdfx/1.3/\"".to_string();
    base.props
        .push("<pdfx:GTS_PDFXVersion>PDF/X-1a:2003</pdfx:GTS_PDFXVersion>".to_string());
    base.props
        .push("<pdfx:GTS_PDFXConformance>PDF/X-1a:2003</pdfx:GTS_PDFXConformance>".to_string());
    let input = base.bytes();
    let before = report(&input, &X4);
    assert!(has(&before, "pdfx.meta.info_xmp"));
    assert!(!has(&before, "pdfx.perms"));
    let perms = || {
        let mut docmdp = Dict::default();
        docmdp.insert(Name::new("DocMDP"), Object::Dict(Dict::default()));
        Object::Dict(docmdp)
    };
    let (outcome, out) = kept(&base, Some(Edit::Content), OnBreak::Drop, |doc| {
        catalog_key(doc, "Perms", perms())
    });
    let preserved = outcome.result.as_ref().unwrap();
    assert_eq!(
        preserved.dropped.iter().map(|c| c.part).collect::<Vec<_>>(),
        [&X4]
    );
    assert_eq!(
        out.info().unwrap().get(b"GTS_PDFXVersion"),
        Some(&Object::Str(b"PDF/X-1a:2003".to_vec()))
    );
    let (_, packet) = packet(&out).unwrap().unwrap();
    let mirror = packet
        .get("http://ns.adobe.com/pdfx/1.3/", "GTS_PDFXVersion")
        .unwrap();
    assert_eq!(mirror.value, Value::Text("PDF/X-1a:2003".to_string()));
    assert!(
        packet
            .get("http://www.npes.org/pdfx/ns/id/", "GTS_PDFXVersion")
            .is_none()
    );
    assert!(
        preserved
            .reports
            .iter()
            .any(|report| report.part == Some(&X1a2003))
    );
}

/// Case 16: two claims: XMP X-5g (first), `/Info` X-4 (second); the second is broken; the same
/// `/Info`: columns by part (`MetadataOnly`).
#[test]
fn second_claim_broken() {
    let mut base = Base::x4();
    base.set(
        "<pdfxid:",
        Some("<pdfxid:GTS_PDFXVersion>PDF/X-5g</pdfxid:GTS_PDFXVersion>"),
    );
    let claims: Vec<Claim> = SET
        .identify(&open(&base.bytes()), &Limits::default())
        .unwrap()
        .claims;
    assert_eq!(
        claims.iter().map(|c| c.part).collect::<Vec<_>>(),
        [&X5g, &X4]
    );
    let outcome = run(base.bytes(), &pdfx(), OnBreak::Refuse, remove_intents);
    let error = refused(&outcome);
    assert_eq!(error.code, "conform.broken");
    assert_eq!(error.broken, [("PDF/X-4", "pdfx.oi.count")]);
    // Columns are by part, not by carrier: both parts of class X-4, `/Info ModDate` is not
    // maintained.
    let (_, out) = kept(&base, Some(Edit::MetadataOnly), OnBreak::Refuse, same_info);
    assert_eq!(mod_date(&out), mod_date(&open(&base.bytes())));
}

/// Case 17: X-4 and `toy`: both sets maintain; the breakage of `toy` removes only its claim.
#[test]
fn pdfx_and_toy() {
    let mut base = Base::x4();
    base.info.push_str(" /ToyPart (Toy-1)");
    let sets: Vec<&'static dyn RuleSet> = vec![&SET, &DONE];
    let outcome = run(base.bytes(), &sets, OnBreak::Refuse, edit_content);
    let preserved = outcome.result.as_ref().unwrap();
    let out = open(&preserved.saved.bytes);
    assert_eq!(mod_date(&out), Some(d_pdf()));
    assert_eq!(xmp_dates(&out, "ModifyDate"), vec![d_xmp()]);
    assert!(out.info().unwrap().get(b"ToyEdit").is_some());

    let outcome = run(base.bytes(), &sets, OnBreak::Drop, |doc| {
        edit_content(doc);
        let id = doc
            .store()
            .trailer()
            .get(b"Info")
            .and_then(Object::as_ref_id)
            .unwrap();
        doc.batch(|batch| {
            batch.edit(id, |put| {
                if let Put::Object(Object::Dict(info)) = put {
                    info.insert(Name::new("ToyError"), Object::Array(vec![Object::Int(1)]));
                }
                Ok(())
            })
        })
        .unwrap();
    });
    let preserved = outcome.result.as_ref().unwrap();
    assert_eq!(
        preserved.dropped.iter().map(|c| c.part).collect::<Vec<_>>(),
        [&TOY]
    );
    assert!(preserved.reports.iter().any(|r| r.part == Some(&X4)));
}

/// Case 18: `Drop` and a content edit: `/Metadata` of the output without `/Filter`, for a stream
/// without `/Type /Metadata` too.
#[test]
fn dropped_metadata_unfiltered() {
    for typed in [true, false] {
        let mut base = mirrored();
        if !typed {
            base.meta_dict = "/Subtype /XML".to_string();
        }
        let (_, out) = kept(&base, Some(Edit::Content), OnBreak::Drop, |doc| {
            edit_content(doc);
            new_title(doc);
        });
        assert!(out.save_options().compress);
        let id = out
            .catalog()
            .get(b"Metadata")
            .and_then(Object::as_ref_id)
            .unwrap();
        let parsed = out.get(id).unwrap().unwrap();
        let Body::Stream(stream) = &parsed.body else {
            panic!("/Metadata is not a stream");
        };
        assert!(stream.dict.get(b"Filter").is_none(), "typed={typed}");
    }
}

/// P2v, step 1: removal of an `/Info` claim of X-1a:2003 with an unreadable `/Metadata`: the stream
/// is not XML (input 8b) and a reference to a dictionary (input 8v): `Ok`, no `/Info GTS_*` keys,
/// no claims, the `/Metadata` object as in the input.
#[test]
fn drop_claim_skips_unreadable_packet() {
    let bodies = [
        "<< /Type /Metadata /Subtype /XML /Length 8 >>\nstream\nnot xml!\nendstream",
        "<< /Type /Metadata /Subtype /XML >>",
    ];
    let metadata = ObjId::new(10, 0);
    for body in bodies {
        let mut base = old_part("PDF/X-1a:2003", None, true);
        common::swap(&mut base.catalog, "/Metadata 4 0 R", "/Metadata 10 0 R");
        base.extra.push(body.to_string());
        let input = base.bytes();
        let mut doc = open(&input);
        let claims = SET.identify(&doc, &Limits::default()).unwrap().claims;
        assert_eq!(
            claims.iter().map(|c| c.part).collect::<Vec<_>>(),
            [&X1a2003],
            "{body}"
        );
        let mut failure = None;
        let result = doc.batch(|batch| {
            SET.drop_claim(batch, &claims[0]).map_err(|error| {
                failure = Some(error);
                ifpdf_model::Error::new(ifpdf_model::ErrorKind::Argument, "drop_claim")
            })
        });
        assert!(result.is_ok(), "{body}: {failure:?}");
        let options = doc.save_options();
        let saved = doc.save(options).unwrap().bytes.to_vec();
        let out = open(&saved);
        let info = out.info().unwrap();
        assert!(info.get(b"GTS_PDFXVersion").is_none(), "{body}");
        assert!(info.get(b"GTS_PDFXConformance").is_none(), "{body}");
        assert!(
            SET.identify(&out, &Limits::default())
                .unwrap()
                .claims
                .is_empty()
        );
        assert_eq!(raw(&saved, metadata), raw(&input, metadata), "{body}");
    }
}

/// The body of object `id` in a file without object streams: from `N G obj` to `endobj`.
fn raw(pdf: &[u8], id: ObjId) -> Vec<u8> {
    let head = format!("\n{} {} obj", id.num, id.r#gen).into_bytes();
    let start = pdf
        .windows(head.len())
        .position(|w| w == head.as_slice())
        .unwrap();
    let end = start
        + pdf[start..]
            .windows(6)
            .position(|w| w == b"endobj")
            .unwrap();
    pdf[start..end].to_vec()
}

/// The `xmp:` properties `name` of the XMP packet in stream `id`.
fn xmp_dates_at(doc: &Document, id: ObjId, name: &str) -> Vec<Value> {
    let parsed = doc.get(id).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!("object {id:?} is not a stream");
    };
    let mut bytes = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(ifpdf_xmp::XMP_BUDGET);
    doc.decode(stream, ifpdf_xmp::XMP_BUDGET, &mut work, |block| {
        bytes.extend_from_slice(block)
    })
    .unwrap();
    let packet = ifpdf_xmp::parse(&bytes).unwrap();
    packet
        .properties()
        .iter()
        .filter(|p| p.uri == "http://ns.adobe.com/xap/1.0/" && p.name == name)
        .map(|p| p.value.clone())
        .collect()
}

/// Claim maintenance past reference chains: the catalog `/Metadata` and the `/Info` values lead
/// to the object at the chain's end (ISO 32000-2 §7.3.10); the links stay as they are, and a
/// chain that loops refuses as an unread packet.
#[test]
fn claim_keys_past_reference_chains() {
    let (metadata, link) = (ObjId::new(4, 0), ObjId::new(10, 0));
    // 1. `/Metadata` through link 10 to the packet stream 4.
    let mut base = Base::x4();
    swap(&mut base.catalog, "/Metadata 4 0 R", "/Metadata 10 0 R");
    base.extra.push("4 0 R".to_string());
    let outcome = run(base.bytes(), &pdfx(), OnBreak::Refuse, edit_content);
    let saved = outcome.result.as_ref().unwrap().saved.bytes.to_vec();
    let out = open(&saved);
    assert_eq!(xmp_dates_at(&out, metadata, "ModifyDate"), vec![d_xmp()]);
    assert_eq!(xmp_dates_at(&out, metadata, "MetadataDate"), vec![d_xmp()]);
    assert_eq!(raw(&saved, link), raw(&outcome.input, link));
    assert_eq!(
        out.get(link).unwrap().unwrap().body,
        Body::Object(Object::Ref(metadata))
    );
    // 2. `/Info /ModDate` through link 10 to the date string 11.
    let mut base = Base::x4();
    swap(
        &mut base.info,
        "/ModDate (D:20260102100000Z)",
        "/ModDate 10 0 R",
    );
    base.extra
        .extend(["11 0 R".to_string(), "(D:20260102100000Z)".to_string()]);
    let outcome = run(base.bytes(), &pdfx(), OnBreak::Refuse, edit_content);
    let out = open(&outcome.result.as_ref().unwrap().saved.bytes);
    assert_eq!(mod_date(&out), Some(d_pdf()));
    // 3. `/Metadata` in a chain that loops: maintenance refuses.
    let mut base = Base::x4();
    swap(&mut base.catalog, "/Metadata 4 0 R", "/Metadata 10 0 R");
    base.extra
        .extend(["11 0 R".to_string(), "10 0 R".to_string()]);
    let outcome = run(base.bytes(), &pdfx(), OnBreak::Refuse, edit_content);
    let error = outcome.result.as_ref().expect_err("expected Err");
    assert_eq!(error.code, "pdfx.maintain");
    assert!(
        error
            .message
            .contains("a reference chain that loops at object"),
        "{error:?}"
    );
    // 4. `/Info /ModDate` in a chain that loops: read as no text, as the check reads it, so
    // maintenance goes on and leaves the value as it is.
    let mut base = Base::x4();
    swap(
        &mut base.info,
        "/ModDate (D:20260102100000Z)",
        "/ModDate 10 0 R",
    );
    base.extra
        .extend(["11 0 R".to_string(), "10 0 R".to_string()]);
    let outcome = run(base.bytes(), &pdfx(), OnBreak::Refuse, edit_content);
    let out = open(&outcome.result.as_ref().unwrap().saved.bytes);
    assert_eq!(mod_date(&out), Some(Object::Ref(link)));
}
