//! Groups — which group is in effect (the page at any `/I`, a form — with `/I true`, outside
//! masks; the space — `/CS`, without it `/ColorSpace`), `blend: None` — `transform.group_space`
//! with a place, `Keep` — the group dictionary is the old one, T6 (a) — conversion under the
//! nearest CIE group of the model ≠ P.
use std::sync::Arc;

use ifpdf_model::{Bytes, Document, Limits as OpenLimits, SaveOptions};
use ifpdf_transform::{Blend, ColorTarget, Limits, Model, Plan, Report, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const GRAY_G18: &str = "ifpdf-transform/tests/data/s172_gray_g18.icc";
const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";

fn plan(model: Model, blend: Option<Blend>) -> Plan {
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(P));
    let destination = match model {
        Model::Cmyk => profile(P),
        Model::Gray => profile(SGREY),
        Model::Rgb => profile(SRGB),
    };
    let mut target = ColorTarget::new(destination, sources);
    target.model = model;
    target.blend = blend;
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// One page: 1 — catalog, 2 — pages, 3 — page (`page` — extra keys), 4 —
/// content, `rest` — from object 5.
fn one(page: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R {page} >>")
            .into_bytes(),
        stream("", content),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

/// Form 5 with the group `group` and the content `content`.
fn form(group: &str, content: &[u8]) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency {group} >>"
        ),
        content,
    )
}

/// A profile `rel` as an object with `/N n`.
fn icc(rel: &str, n: u8) -> Vec<u8> {
    stream(&format!("/N {n}"), &profile(rel))
}

/// `run` refuses with the code `code` with the word `kind` and a place with the word `place`; the
/// document is the old one.
fn refused(name: &str, mut doc: Document, plan: &Plan, code: &str, kind: &str, place: &str) {
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err(name);
    assert_eq!(error.code, code, "{name}: {error}");
    assert!(error.message.contains(kind), "{name}: {error}");
    assert!(
        error.places.iter().any(|p| p.contains(place)),
        "{name}: {error}"
    );
    assert_eq!(saved(&doc), before, "{name}: the document is changed");
}

/// The run ends, the stream `num`, which no print shows, stays as written and is named.
fn held(name: &str, mut doc: Document, plan: &Plan, num: u32) -> Document {
    let object = |doc: &Document| {
        let found = doc.get(ifpdf_model::ObjId { num, r#gen: 0 }).expect("get");
        format!("{:?}", found.expect("object").body)
    };
    let before = object(&doc);
    let report = run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(object(&doc), before, "{name}");
    let place = format!("obj {num} 0");
    let named = |w: &ifpdf_transform::Warning| {
        w.message.starts_with("not converted in full") && w.places == [place.as_str()]
    };
    assert!(report.warnings.iter().any(named), "{name}: {report}");
    doc
}

/// `run` passes; the page's `/Group` dictionary and the object of form 5 (if any) are the old ones.
fn passed(name: &str, mut doc: Document, plan: &Plan) -> Document {
    let group = |doc: &Document| {
        let page = doc.page(1).expect("page").expect("page");
        page.dict().get(b"Group").cloned()
    };
    let form = |doc: &Document| {
        doc.get(ifpdf_model::ObjId { num: 5, r#gen: 0 })
            .ok()
            .flatten()
            .map(|p| format!("{:?}", p.body))
    };
    let (g, f) = (group(&doc), form(&doc));
    run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(group(&doc), g, "{name}: /Group of the page");
    if !name.contains("translated form") {
        assert_eq!(form(&doc), f, "{name}: object 5");
    }
    doc
}

const RGB_FILL: &[u8] = b"0.1 0.2 0.3 rg 0 0 1 1 re f";

#[test]
fn none_refuses_acting_groups_only() {
    let none = plan(Model::Cmyk, None);
    let page_rgb = "/Group << /S /Transparency /CS /DeviceRGB >>";
    refused(
        "page /CS /DeviceRGB",
        one(page_rgb, b"0 0 1 1 re f", vec![]),
        &none,
        code::GROUP_SPACE,
        "group /CS",
        "page 1",
    );
    refused(
        "page /ColorSpace only",
        one(
            "/Group << /S /Transparency /ColorSpace /DeviceRGB >>",
            b"",
            vec![],
        ),
        &none,
        code::GROUP_SPACE,
        "group /CS",
        "page 1",
    );
    // The page group acts without `/I` too (Table 145).
    refused(
        "page /I false",
        one(
            "/Group << /S /Transparency /I false /CS /DeviceRGB >>",
            b"",
            vec![],
        ),
        &none,
        code::GROUP_SPACE,
        "group /CS",
        "page 1",
    );
    let calls = "/Resources << /XObject << /F 5 0 R >> >>";
    refused(
        "isolated form ICC sRGB",
        one(
            calls,
            b"/F Do",
            vec![form("/I true /CS [/ICCBased 6 0 R]", b""), icc(SRGB, 3)],
        ),
        &none,
        code::GROUP_SPACE,
        "group /CS",
        "obj 5 0",
    );
    // The group of a form without `/I true` inherits the space (§11.7.2).
    passed(
        "form without /I",
        one(
            calls,
            b"/F Do",
            vec![form("/CS /DeviceRGB", b"0 0 1 1 re f")],
        ),
        &none,
    );
    passed(
        "page /CS /DeviceCMYK",
        one("/Group << /S /Transparency /CS /DeviceCMYK >>", b"", vec![]),
        &none,
    );
    passed(
        "page ICC = P",
        one(
            "/Group << /S /Transparency /CS [/ICCBased 5 0 R] >>",
            b"",
            vec![icc(P, 4)],
        ),
        &none,
    );
    // A soft mask group is outside the group rules (T6).
    passed(
        "soft mask group",
        one(
            "/Resources << /ExtGState << /G0 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
            b"/G0 gs 0 0 1 1 re f",
            vec![form("/CS /DeviceRGB", b"1 g 0 0 1 1 re f")],
        ),
        &none,
    );
    // An isolated group of a form called from a mask form is inside the mask too (T6).
    let doc = passed("group inside soft mask", mask_calls_group_form(), &none);
    assert_eq!(body(&doc, 6), ("DeviceRGB".to_string(), false));
}

/// A soft mask with form 5 (group `/CS /DeviceRGB`) that calls form 6 with an
/// isolated group `/CS /DeviceRGB`.
fn mask_calls_group_form() -> Document {
    one(
        "/Resources << /ExtGState << /G0 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
        b"/G0 gs 0 0 1 1 re f",
        vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] \
                 /Group << /S /Transparency /CS /DeviceRGB >> \
                 /Resources << /XObject << /F6 6 0 R >> >>",
                b"/F6 Do",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] \
                 /Group << /S /Transparency /I true /CS /DeviceRGB >>",
                b"1 g 0 0 1 1 re f",
            ),
        ],
    )
}

#[test]
fn none_refuses_per_model() {
    for (model, space) in [
        (Model::Gray, "/DeviceRGB"),
        (Model::Gray, "/DeviceCMYK"),
        (Model::Rgb, "/DeviceGray"),
        (Model::Rgb, "/DeviceCMYK"),
        (Model::Cmyk, "/DeviceGray"),
    ] {
        refused(
            &format!("{model:?} {space}"),
            one(
                &format!("/Group << /S /Transparency /CS {space} >>"),
                b"",
                vec![],
            ),
            &plan(model, None),
            code::GROUP_SPACE,
            "group /CS",
            "page 1",
        );
    }
    for (model, space) in [(Model::Gray, "/DeviceGray"), (Model::Rgb, "/DeviceRGB")] {
        passed(
            &format!("{model:?} {space}"),
            one(
                &format!("/Group << /S /Transparency /CS {space} >>"),
                b"",
                vec![],
            ),
            &plan(model, None),
        );
    }
}

#[test]
fn keep_leaves_group_and_translates_content() {
    let keep = plan(Model::Cmyk, Some(Blend::Keep));
    let doc = passed(
        "keep page /CS /DeviceRGB",
        one(
            "/Group << /S /Transparency /CS /DeviceRGB >>",
            RGB_FILL,
            vec![],
        ),
        &keep,
    );
    let ops = ifpdf_content::edit::operators(
        &doc,
        ifpdf_content::edit::OpTarget::Stream(ifpdf_model::ObjId { num: 4, r#gen: 0 }),
    )
    .expect("ops");
    assert!(
        ops.iter().any(|op| op.name == b"k") && !ops.iter().any(|op| op.name == b"rg"),
        "the content is not converted"
    );
    passed(
        "keep isolated translated form ICC sRGB",
        one(
            "/Resources << /XObject << /F 5 0 R >> >>",
            b"/F Do",
            vec![
                form("/I true /CS [/ICCBased 6 0 R]", RGB_FILL),
                icc(SRGB, 3),
            ],
        ),
        &keep,
    );
}

#[test]
fn keep_refuses_translation_under_cie_group_other_than_destination() {
    let keep = plan(Model::Cmyk, Some(Blend::Keep));
    let pso_page = "/Group << /S /Transparency /CS [/ICCBased 5 0 R] >>";
    refused(
        "page ICC PSO",
        one(pso_page, RGB_FILL, vec![icc(PSO, 4)]),
        &keep,
        code::GROUP_SPACE,
        "Keep: CIE group",
        "obj 4 0",
    );
    // A Device group of a form does not interrupt the chain (§11.7.2, 'nearest such ancestor').
    refused(
        "DeviceCMYK form under ICC PSO page",
        one(
            "/Group << /S /Transparency /CS [/ICCBased 6 0 R] >> /Resources << /XObject << /F 5 0 R >> >>",
            b"/F Do",
            vec![form("/I true /CS /DeviceCMYK", RGB_FILL), icc(PSO, 4)],
        ),
        &keep,
        code::GROUP_SPACE,
        "Keep: CIE group",
        "obj 5 0",
    );
    // A non-isolated form with a PSO `/CS` — without a space: no refusal.
    passed(
        "translated form without /I under PSO /CS",
        one(
            "/Resources << /XObject << /F 5 0 R >> >>",
            b"/F Do",
            vec![form("/CS [/ICCBased 6 0 R]", RGB_FILL), icc(PSO, 4)],
        ),
        &keep,
    );
    // Group = P — conversion is allowed.
    passed(
        "translated form page ICC = P",
        one(
            "/Group << /S /Transparency /CS [/ICCBased 5 0 R] >>",
            RGB_FILL,
            vec![icc(P, 4)],
        ),
        &keep,
    );
    // Gray: CalGray and ICC gray ≠ P.
    let gray = plan(Model::Gray, Some(Blend::Keep));
    refused(
        "gray CalGray page",
        one(
            "/Group << /S /Transparency /CS [/CalGray << /WhitePoint [0.9505 1 1.089] >>] >>",
            RGB_FILL,
            vec![],
        ),
        &gray,
        code::GROUP_SPACE,
        "Keep: CIE group",
        "obj 4 0",
    );
}

/// The space of a group dictionary: the `/CS` name (`ref` — the `/Group` value is a reference) and
/// the presence of `/ColorSpace`.
fn cs(group: Option<&ifpdf_model::Object>) -> (String, bool) {
    match group {
        Some(ifpdf_model::Object::Dict(d)) => (
            d.get(b"CS")
                .and_then(ifpdf_model::Object::as_name)
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .unwrap_or_else(|| format!("{:?}", d.get(b"CS"))),
            d.get(b"ColorSpace").is_some(),
        ),
        Some(ifpdf_model::Object::Ref(_)) => ("ref".to_string(), false),
        other => (format!("{other:?}"), false),
    }
}

/// The page's `/Group`.
fn page_group(doc: &Document) -> (String, bool) {
    let page = doc.page(1).expect("page").expect("page");
    cs(page.dict().get(b"Group"))
}

/// The group dictionary of the object `num`: the object itself or the stream's `/Group`.
fn body(doc: &Document, num: u32) -> (String, bool) {
    let parsed = doc
        .get(ifpdf_model::ObjId { num, r#gen: 0 })
        .ok()
        .flatten()
        .expect("object");
    match &parsed.body {
        ifpdf_model::Body::Stream(s) => cs(s.dict.get(b"Group")),
        ifpdf_model::Body::Object(o) => cs(Some(o)),
    }
}

/// The operator names of the stream `num`.
fn names(doc: &Document, num: u32) -> Vec<Vec<u8>> {
    ifpdf_content::edit::operators(
        doc,
        ifpdf_content::edit::OpTarget::Stream(ifpdf_model::ObjId { num, r#gen: 0 }),
    )
    .expect("ops")
    .iter()
    .map(|op| op.name.to_vec())
    .collect()
}

/// `Replace` writes `/CS` with the model's Device name for groups ≠ that name (also for a form
/// without `/I`, and for ICC = P), removes `/ColorSpace` without `/CS`; a direct `/Group` — in
/// the holder's dictionary, an indirect one — in place; a group with the model's Device name is
/// not touched.
#[test]
fn replace_writes_device_name() {
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    for (name, group, rest) in [
        ("DeviceRGB", "/CS /DeviceRGB", vec![]),
        ("/ColorSpace only", "/ColorSpace /DeviceRGB", vec![]),
        ("ICC = P", "/CS [/ICCBased 5 0 R]", vec![icc(P, 4)]),
        ("ICC PSO", "/CS [/ICCBased 5 0 R]", vec![icc(PSO, 4)]),
    ] {
        let mut doc = one(
            &format!("/Group << /S /Transparency {group} >>"),
            RGB_FILL,
            rest,
        );
        let report =
            run(&mut doc, &replace, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            page_group(&doc),
            ("DeviceCMYK".to_string(), false),
            "{name}"
        );
        assert_eq!(report.groups.replaced, 1, "{name}");
        assert!(
            names(&doc, 4).contains(&b"k".to_vec()),
            "{name}: conversion"
        );
    }
    // The model's Device name — the dictionary is the old one.
    let doc = passed(
        "replace DeviceCMYK page",
        one(
            "/Group << /S /Transparency /CS /DeviceCMYK >>",
            RGB_FILL,
            vec![],
        ),
        &replace,
    );
    assert!(names(&doc, 4).contains(&b"k".to_vec()));
    // An indirect `/Group` — in place; the page's reference is the old one.
    let mut doc = one(
        "/Group 5 0 R",
        RGB_FILL,
        vec![b"<< /S /Transparency /CS /DeviceRGB >>".to_vec()],
    );
    run(&mut doc, &replace, &Limits::default()).expect("indirect");
    assert_eq!(page_group(&doc).0, "ref");
    assert_eq!(body(&doc, 5), ("DeviceCMYK".to_string(), false));
    // A form without `/I` — `/CS` is edited (the visible one is the old one); gray —
    // `/DeviceGray`.
    for (model, device) in [(Model::Cmyk, "DeviceCMYK"), (Model::Gray, "DeviceGray")] {
        let mut doc = one(
            "/Resources << /XObject << /F 5 0 R >> >>",
            b"/F Do",
            vec![form("/CS /DeviceRGB", RGB_FILL)],
        );
        run(
            &mut doc,
            &plan(model, Some(Blend::Replace)),
            &Limits::default(),
        )
        .expect("form");
        assert_eq!(body(&doc, 5), (device.to_string(), false));
    }
    // Groups of a mask and of a form called from a mask — byte for byte (T6).
    let mut doc = mask_calls_group_form();
    let object = |doc: &Document, num: u32| {
        doc.get(ifpdf_model::ObjId { num, r#gen: 0 })
            .ok()
            .flatten()
            .map(|p| format!("{:?}", p.body))
    };
    let (f5, f6) = (object(&doc, 5), object(&doc, 6));
    run(&mut doc, &replace, &Limits::default()).expect("group inside soft mask");
    assert_eq!((object(&doc, 5), object(&doc, 6)), (f5, f6));
}

/// Copy on write: `run` passes, and the objects `kept` (masks, the originals) stay
/// untouched in the change layer, so they are written byte for byte.
fn copied(name: &str, mut doc: Document, plan: &Plan, kept: &[u32]) -> (Document, Report) {
    let report = run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let changed: Vec<u32> = doc.store().changed().map(|id| id.num).collect();
    for num in kept {
        assert!(
            !changed.contains(num),
            "{name}: obj {num} changed ({changed:?})"
        );
    }
    (doc, report)
}

/// The value at `path` of direct dictionaries inside object `num` (a stream: its dictionary).
fn at(doc: &Document, num: u32, path: &[&[u8]]) -> Option<ifpdf_model::Object> {
    let parsed = doc.get(ifpdf_model::ObjId { num, r#gen: 0 }).ok()??;
    let mut value = match &parsed.body {
        ifpdf_model::Body::Stream(s) => ifpdf_model::Object::Dict(s.dict.clone()),
        ifpdf_model::Body::Object(o) => o.clone(),
    };
    for key in path {
        value = value.as_dict()?.get(key)?.clone();
    }
    Some(value)
}

fn reference(num: u32) -> Option<ifpdf_model::Object> {
    Some(ifpdf_model::Object::Ref(ifpdf_model::ObjId {
        num,
        r#gen: 0,
    }))
}

/// A group dictionary or a form with a direct `/Group` that `Replace` edits and a soft mask reaches
/// is copied for the page (three cases); the mask keeps the original.
///
#[test]
fn replace_copies_group_shared_with_soft_mask() {
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    let gs = "/ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
    let mask = |content: &[u8], group: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group {group} /Resources << /XObject << /F 5 0 R >> >>"
            ),
            content,
        )
    };
    let form_kind = std::collections::BTreeMap::from([("form".to_string(), 1)]);
    // The form is both under `Do` and `/G` of the mask.
    let (doc, report) = copied(
        "form both Do and /G",
        one(
            "/Resources << /XObject << /F 6 0 R >> /ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >> >>",
            b"/M gs /F Do 0 0 1 1 re f",
            vec![
                b"<< >>".to_vec(),
                mask(b"0 0 1 1 re f", "<< /S /Transparency /CS /DeviceRGB >>"),
            ],
        ),
        &replace,
        &[5, 6],
    );
    assert_eq!(at(&doc, 3, &[b"Resources", b"XObject", b"F"]), reference(7));
    assert_eq!(
        at(&doc, 3, &[b"Resources", b"ExtGState", b"M", b"SMask", b"G"]),
        reference(6)
    );
    assert_eq!(body(&doc, 7), ("DeviceCMYK".to_string(), false));
    assert_eq!((report.copies, &report.copy_kinds), (1, &form_kind));
    // A form in the mask, drawn outside it too.
    let (doc, report) = copied(
        "form inside mask and outside",
        one(
            &format!("/Resources << /XObject << /F 5 0 R >> {gs} >>"),
            b"/M gs 0 0 1 1 re f /F Do",
            vec![
                form("/I true /CS /DeviceRGB", b"0 0 1 1 re f"),
                mask(b"/F Do", "<< /S /Transparency /CS /DeviceGray >>"),
            ],
        ),
        &replace,
        &[5, 6],
    );
    assert_eq!(at(&doc, 3, &[b"Resources", b"XObject", b"F"]), reference(7));
    assert_eq!(at(&doc, 6, &[b"Resources", b"XObject", b"F"]), reference(5));
    assert_eq!(body(&doc, 7), ("DeviceCMYK".to_string(), false));
    assert_eq!((report.copies, &report.copy_kinds), (1, &form_kind));
    // The page `/Group` is the dictionary of the mask form's group.
    let (doc, report) = copied(
        "page /Group shared with mask form",
        one(
            &format!("/Group 7 0 R /Resources << {gs} >>"),
            b"/M gs 0 0 1 1 re f",
            vec![
                b"<< >>".to_vec(),
                mask(b"0 0 1 1 re f", "7 0 R"),
                b"<< /S /Transparency /CS /DeviceRGB >>".to_vec(),
            ],
        ),
        &replace,
        &[5, 6, 7],
    );
    assert_eq!(at(&doc, 3, &[b"Group"]), reference(8));
    assert_eq!(body(&doc, 8), ("DeviceCMYK".to_string(), false));
    assert_eq!(body(&doc, 7), ("DeviceRGB".to_string(), false));
    assert_eq!(report.copies, 1);
}

/// A `cs /CS0` resource dictionary shared by a mask and the page is copied for the page; a
/// chain under a shared form is copied up to the unshared holder (the page); a `/Contents`
/// part a mask also draws is a shared region root: `transform.context`.
#[test]
fn copies_along_references() {
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    let gs = "/ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
    let mask_form = |resources: &str, content: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency /CS /DeviceGray >> /Resources {resources}"
            ),
            content,
        )
    };
    // The page and the mask form use the resource dictionary 7: its `/CS0` (ICC sRGB) is
    // written `/DeviceCMYK` in the page's copy 9, the mask keeps 7 and its operators.
    let (doc, report) = copied(
        "shared resource dictionary",
        one(
            "/Resources 7 0 R",
            b"/M gs /CS0 cs 0.1 0.2 0.3 sc 0 0 1 1 re f",
            vec![
                b"<< >>".to_vec(),
                mask_form("7 0 R", b"/CS0 cs 0.5 0.5 0.5 sc 0 0 1 1 re f"),
                format!("<< /ColorSpace << /CS0 [/ICCBased 8 0 R] >> {gs} >>").into_bytes(),
                icc(SRGB, 3),
            ],
        ),
        &replace,
        &[5, 6, 7, 8],
    );
    assert_eq!(at(&doc, 3, &[b"Resources"]), reference(9));
    assert_eq!(
        at(&doc, 9, &[b"ColorSpace", b"CS0"]),
        Some(ifpdf_model::Object::Name(ifpdf_model::Name::new(
            &b"DeviceCMYK"[..]
        )))
    );
    assert_eq!(
        at(&doc, 9, &[b"ExtGState", b"M", b"SMask", b"G"]),
        reference(6)
    );
    assert_eq!(report.copy_kinds.get("resources"), Some(&1));
    // Form 5 is drawn by the mask and the page and draws form 7, which paints RGB: copies 8
    // (of 5) and 9 (of 7); the page points at 8, 8 at 9; the mask keeps 5 and 7.
    let calls_h =
        "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /H 7 0 R >> >>";
    let (doc, report) = copied(
        "chain under a shared form",
        one(
            &format!("/Resources << /XObject << /F 5 0 R >> {gs} >>"),
            b"/M gs 0 0 1 1 re f /F Do",
            vec![
                stream(calls_h, b"/H Do"),
                mask_form("<< /XObject << /F 5 0 R >> >>", b"/F Do"),
                stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", RGB_FILL),
            ],
        ),
        &replace,
        &[5, 6, 7],
    );
    assert_eq!(at(&doc, 3, &[b"Resources", b"XObject", b"F"]), reference(8));
    assert_eq!(at(&doc, 8, &[b"Resources", b"XObject", b"H"]), reference(9));
    assert!(
        names(&doc, 9).contains(&b"k".to_vec()),
        "copy of 7 converted"
    );
    assert!(names(&doc, 7).contains(&b"rg".to_vec()), "7 kept");
    assert_eq!(
        (report.copies, report.copy_kinds.get("form")),
        (2, Some(&2))
    );
    // `/Contents` part 5 is also the mask's `/G`.
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents [4 0 R 5 0 R] /Resources << {} >> >>", gs.replace("6 0 R", "5 0 R")).into_bytes(),
        stream("", b"/M gs "),
        mask_form("<< >>", RGB_FILL),
    ];
    let bytes = ifpdf_cos::testing::document(&objects);
    let doc = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    refused(
        "shared /Contents part",
        doc,
        &replace,
        code::CONTEXT,
        "shared region root",
        "obj 5 0",
    );
}

/// The Device space of a group under a convertible `/Default*` of its family is a refusal under
/// `Keep`; the same group under the model's entry = P (T2: the entry stays) — not. The group's
/// `/CS` is itself a use of the entry: `ifpdf-content` reads it through `/Default*`, and T2
/// converts the entry. Under `Replace` the group converts, and the entry ≠ P goes with it; one
/// that a soft mask sees too cannot, a refusal.
#[test]
fn group_space_under_default() {
    let keep = plan(Model::Cmyk, Some(Blend::Keep));
    let under = |family: &str, profile_rel: &str, n: u8| {
        one(
            &format!(
                "/Group << /S /Transparency /CS /Device{family} >> /Resources << /ColorSpace << /Default{family} [/ICCBased 5 0 R] >> >>"
            ),
            b"0 0 0 1 k 0 0 1 1 re f",
            vec![icc(profile_rel, n)],
        )
    };
    refused(
        "DefaultRGB translated",
        under("RGB", SRGB, 3),
        &keep,
        code::NOT_READY,
        "group /CS under /Default*",
        "page 1",
    );
    refused(
        "DefaultCMYK PSO translated",
        under("CMYK", PSO, 4),
        &keep,
        code::NOT_READY,
        "group /CS under /Default*",
        "page 1",
    );
    passed("DefaultCMYK = P kept", under("CMYK", P, 4), &keep);
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    let under_entry = |family: &str, profile_rel: &str, n: u8| {
        one(
            &format!(
                "/Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ColorSpace << /Default{family} [/ICCBased 5 0 R] >> >>"
            ),
            b"0 0 1 1 re f",
            vec![icc(profile_rel, n)],
        )
    };
    let under = |profile_rel: &str| under_entry("CMYK", profile_rel, 4);
    let defaults = |doc: &Document| {
        let page = doc.page(1).expect("page").expect("page");
        let spaces = page
            .dict()
            .get(b"Resources")
            .and_then(ifpdf_model::Object::as_dict);
        let spaces = spaces.and_then(|d| d.get(b"ColorSpace")?.as_dict().cloned());
        spaces.map_or(0, |spaces| spaces.len())
    };
    let mut doc = under(PSO);
    run(&mut doc, &replace, &Limits::default()).expect("Replace under DefaultCMYK PSO");
    assert_eq!(page_group(&doc), ("DeviceCMYK".to_string(), false));
    assert_eq!(defaults(&doc), 0, "the entry is gone");
    let mut doc = under_entry("RGB", SRGB, 3);
    run(&mut doc, &replace, &Limits::default()).expect("Replace under DefaultRGB");
    assert_eq!(page_group(&doc), ("DeviceCMYK".to_string(), false));
    let masked = one(
        "/Group << /S /Transparency /CS /DeviceRGB >> /Resources 6 0 R",
        b"/G0 gs 0 0 1 1 re f",
        vec![
            icc(PSO, 4),
            b"<< /ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >> /ExtGState << /G0 << /SMask << \
              /S /Luminosity /G 7 0 R >> >> >> >>"
                .to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources 6 0 R \
                 /Group << /S /Transparency /CS /DeviceGray >>",
                b"0 0 0 0.5 k 0 0 1 1 re f",
            ),
        ],
    );
    refused(
        "the entry seen by a soft mask",
        masked,
        &replace,
        code::CONTEXT,
        "in a partly converted area",
        "obj 6 0",
    );
    let mut doc = under(P);
    run(&mut doc, &replace, &Limits::default()).expect("DefaultCMYK = P");
    assert_eq!(page_group(&doc), ("DeviceCMYK".to_string(), false));
    assert_eq!(defaults(&doc), 1, "the entry stays");
    // Gray: the same with `/DefaultGray`.
    let gray = plan(Model::Gray, Some(Blend::Replace));
    let under = |profile_rel: &str| {
        one(
            "/Group << /S /Transparency /CS /DeviceRGB >> /Resources << /ColorSpace << /DefaultGray [/ICCBased 5 0 R] >> >>",
            b"0.5 g 0 0 1 1 re f",
            vec![icc(profile_rel, 1)],
        )
    };
    let mut doc = under(GRAY_G18);
    run(&mut doc, &gray, &Limits::default()).expect("Replace under DefaultGray ≠ P");
    assert_eq!(page_group(&doc), ("DeviceGray".to_string(), false));
    assert_eq!(defaults(&doc), 0, "the entry is gone");
    let mut doc = under(SGREY);
    run(&mut doc, &gray, &Limits::default()).expect("DefaultGray = P");
    assert_eq!(page_group(&doc), ("DeviceGray".to_string(), false));
    // A non-isolated form: its `/CS` does not act (Table 145) — there is no `/Default*` rule.
    for blend in [Blend::Keep, Blend::Replace] {
        let mut doc = one(
            "/Resources << /XObject << /F 5 0 R >> /ColorSpace << /DefaultRGB [/ICCBased 6 0 R] >> >>",
            b"/F Do",
            vec![form("/CS /DeviceRGB", RGB_FILL), icc(SRGB, 3)],
        );
        run(
            &mut doc,
            &plan(Model::Cmyk, Some(blend)),
            &Limits::default(),
        )
        .unwrap_or_else(|e| panic!("non-isolated {blend:?}: {e}"));
    }
}

/// An untouched DeviceCMYK under `OP true` and `OPM 1` in a group that `Replace` makes
/// DeviceCMYK — `grpopm`; under a CIE group of CMYK ≠ P — `grpdev`; a DeviceCMYK group —
/// neither.
#[test]
fn replace_reports_grpopm_and_grpdev() {
    let replace = plan(Model::Cmyk, Some(Blend::Replace));
    let content = b"/G0 gs 0 0 0 1 k 0 0 1 1 re f";
    let res = "/Resources << /ExtGState << /G0 << /OP true /OPM 1 >> >> >>";
    let mut doc = one(
        &format!("/Group << /S /Transparency /CS [/ICCBased 5 0 R] >> {res}"),
        content,
        vec![icc(PSO, 4)],
    );
    let report = run(&mut doc, &replace, &Limits::default()).expect("PSO group");
    assert_eq!(report.groups.opm_places.len(), 1, "{report}");
    assert_eq!(report.groups.dev_places.len(), 1, "{report}");
    let mut doc = one(
        &format!("/Group << /S /Transparency /CS /DeviceCMYK >> {res}"),
        content,
        vec![],
    );
    let report = run(&mut doc, &replace, &Limits::default()).expect("DeviceCMYK group");
    assert!(report.groups.opm_places.is_empty() && report.groups.dev_places.is_empty());
}

/// The page entry of an annotation whose `/D` is the form 5: a stream that the pass does not reach.
const DOWN: &str = "/Annots [<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /D << /On 5 0 R >> >> >>]";

/// A form without a call (`lexical.rs`) with `/Group` — by the value of `blend`, as in the pass:
/// `None` — left as written, `Replace` — `/CS`, `Keep` — T6 (a) along the chain of walk groups.
///
#[test]
fn uncalled_form_group_by_blend() {
    let unused = |group: &str| one(DOWN, b"", vec![form(group, RGB_FILL), icc(PSO, 4)]);
    let rgb = "/I true /CS /DeviceRGB";
    held("uncalled None", unused(rgb), &plan(Model::Cmyk, None), 5);
    let mut doc = unused(rgb);
    run(
        &mut doc,
        &plan(Model::Cmyk, Some(Blend::Replace)),
        &Limits::default(),
    )
    .expect("uncalled Replace");
    assert_eq!(body(&doc, 5), ("DeviceCMYK".to_string(), false));
    assert!(names(&doc, 5).contains(&b"k".to_vec()), "form conversion");
    held(
        "uncalled Keep under PSO",
        unused("/I true /CS [/ICCBased 6 0 R]"),
        &plan(Model::Cmyk, Some(Blend::Keep)),
        5,
    );
    // Without `/I` — without a space: `Keep` converts.
    let mut doc = unused("/CS [/ICCBased 6 0 R]");
    run(
        &mut doc,
        &plan(Model::Cmyk, Some(Blend::Keep)),
        &Limits::default(),
    )
    .expect("uncalled Keep without /I");
    assert!(names(&doc, 5).contains(&b"k".to_vec()));
}

/// The `/Group` of a form without a call, behind two references, is judged and written as behind
/// one. Catches its `/CS` left in RGB.
#[test]
fn uncalled_form_group_behind_a_chain() {
    let unused = |group: &str| {
        let head = format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group {group}");
        one(
            DOWN,
            b"",
            vec![
                stream(&head, RGB_FILL),
                b"<< /S /Transparency /I true /CS /DeviceRGB >>".to_vec(),
                b"6 0 R".to_vec(),
            ],
        )
    };
    for group in ["6 0 R", "7 0 R"] {
        let doc = held(group, unused(group), &plan(Model::Cmyk, None), 5);
        assert_eq!(body(&doc, 6), ("DeviceRGB".to_string(), false), "{group}");
        let mut doc = unused(group);
        let replace = plan(Model::Cmyk, Some(Blend::Replace));
        run(&mut doc, &replace, &Limits::default()).expect(group);
        assert_eq!(body(&doc, 6), ("DeviceCMYK".to_string(), false), "{group}");
    }
}

/// A DeviceRGB annotation appearance under an ICC CMYK page group ≠ P — `Keep` refuses
/// (conversion under a CIE group ≠ the target), `Replace` converts.
#[test]
fn annotation_appearance_under_cie_page_group() {
    let annotated = || {
        one(
            "/Group << /S /Transparency /CS [/ICCBased 7 0 R] >> /Annots [5 0 R]",
            b"",
            vec![
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /N 6 0 R >> >>"
                    .to_vec(),
                stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", RGB_FILL),
                icc(PSO, 4),
            ],
        )
    };
    refused(
        "Keep",
        annotated(),
        &plan(Model::Cmyk, Some(Blend::Keep)),
        code::GROUP_SPACE,
        "Keep: CIE group /CS ≠ destination",
        "obj 6 0 ",
    );
    let mut doc = annotated();
    run(
        &mut doc,
        &plan(Model::Cmyk, Some(Blend::Replace)),
        &Limits::default(),
    )
    .expect("Replace");
    assert!(
        names(&doc, 6).contains(&b"k".to_vec()),
        "Replace: the appearance is converted"
    );
}

/// `n` forms with the group `/CS /DeviceRGB`, one inside another (5, 6, …), the last holds
/// `RGB_FILL`; `called` — the page calls the first one, otherwise it is an appearance `/D` (streams without
/// calls); each calls the next.
fn nested(n: usize, called: bool) -> Document {
    let call = b"/F Do";
    let rest = (0..n)
        .map(|i| {
            let (resources, content) = if i + 1 < n {
                (
                    format!("/Resources << /XObject << /F {} 0 R >> >>", 6 + i),
                    &call[..],
                )
            } else {
                (String::new(), RGB_FILL)
            };
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 1 1] \
                     /Group << /S /Transparency /I true /CS /DeviceRGB >> {resources}"
                ),
                content,
            )
        })
        .collect();
    if called {
        one("/Resources << /XObject << /F 5 0 R >> >>", call, rest)
    } else {
        one(DOWN, b"", rest)
    }
}

/// A nesting bomb: at `depth` 8 seven forms with a group one inside another — no refusal, ten —
/// `pdf.limit`, the bytes are the old ones; the same for streams without calls.
#[test]
fn nested_groups_bounded_by_depth() {
    let mut limits = Limits::default();
    limits.depth = 8;
    let plan = plan(Model::Cmyk, Some(Blend::Keep));
    for called in [true, false] {
        let mut doc = nested(7, called);
        let report =
            run(&mut doc, &plan, &limits).unwrap_or_else(|e| panic!("7 forms, call {called}: {e}"));
        assert_eq!(report.groups.kept, 7, "call {called}");
        let mut doc = nested(10, called);
        let before = saved(&doc);
        let error = run(&mut doc, &plan, &limits).expect_err("10 forms");
        assert_eq!(error.code, code::LIMIT, "call {called}: {error}");
        assert_eq!(
            saved(&doc),
            before,
            "call {called}: the document is changed"
        );
    }
}
