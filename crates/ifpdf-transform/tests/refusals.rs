//! Refusals of items 2, 5, 9, 10 (own code and place, the document after a failed `run` — the old
//! one), bombs (`pdf.limit`, no panic or hang) and determinism: two processes give the same bytes
//! and the same text of `Report` and `Error` with ≥ 8 places (principle 5).
use std::sync::Arc;

use ifpdf_color::Profiles;
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{
    BlackPaint, ColorTarget, Error, ImageEncode, Limits, OutputIntentRule, Plan, Report, Sources,
    code, run,
};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";

fn plan() -> Plan {
    let sources = Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        profile(P),
    );
    let mut target = ColorTarget::new(profile(P), sources);
    target.output_intent = Some(OutputIntentRule::Drop);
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

/// The document: 1 — catalog (`catalog` — extra keys), 2 — pages, then a 'page,
/// content' pair per element of `pages` (`(extra keys, content)`), then `rest` —
/// from number `3 + 2·pages.len()`.
fn document(catalog: &str, pages: &[(String, Vec<u8>)], rest: Vec<Vec<u8>>) -> Document {
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + 2 * i))
        .collect();
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            pages.len(),
            kids.join(" ")
        )
        .into_bytes(),
    ];
    for (i, (extra, content)) in pages.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents {} 0 R {extra} >>",
                4 + 2 * i
            )
            .into_bytes(),
        );
        objects.push(stream("", content));
    }
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// One page; `rest` — from object 5.
fn one(catalog: &str, page: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    document(catalog, &[(page.to_string(), content.to_vec())], rest)
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

/// `run` refuses with the code `code` with the word `kind` in the text and a place with the word
/// `place`; the document is the old one.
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

const FILL: &[u8] = b"0 0 1 1 re f";
const RGB_FN: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>";

fn with_space(space: &str, set: &str) -> Document {
    one(
        "",
        &format!("/Resources << /ColorSpace << /CS0 {space} >> >>"),
        format!("/CS0 cs {set} sc {}", String::from_utf8_lossy(FILL)).as_bytes(),
        vec![],
    )
}

#[test]
fn based_spaces_refused() {
    let plan = plan();
    // Indexed, `[/Pattern base]`, Separation and DeviceN are converted (`tests/spaces.rs`);
    // a short table, a function not by the alternate and DeviceN with more than 20 components — a
    // refusal.
    let names: Vec<String> = (0..21).map(|i| format!("/S{i}")).collect();
    let ones = vec!["1"; 21].join(" ");
    let cases = [
        (
            "short Indexed table",
            "[/Indexed /DeviceRGB 1 <FF0000>]".to_string(),
            "0".to_string(),
        ),
        (
            "tint function inputs or outputs",
            "[/Separation /Spot /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1] \
             /C1 [1 0] /N 1 >>]"
                .to_string(),
            "1".to_string(),
        ),
        (
            "DeviceN with more than 20 components",
            format!(
                "[/DeviceN [{}] /DeviceRGB << /FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1] \
                 /Length 0 >> ]",
                names.join(" "),
                vec!["0 1"; 21].join(" ")
            ),
            ones,
        ),
    ];
    for (kind, space, set) in &cases {
        refused(
            kind,
            with_space(space, set),
            &plan,
            code::NOT_READY,
            kind,
            "offset",
        );
    }
}

#[test]
fn images_shadings_groups_refused() {
    let plan = plan();
    let image = one(
        "",
        "/Resources << /XObject << /Im0 5 0 R >> >>",
        b"q 1 0 0 1 0 0 cm /Im0 Do Q",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8",
            b"\xff\x00\x00",
        )],
    );
    // P2: an image converts with `image_encode`; without it, `transform.image_encode`.
    refused("image", image, &plan, code::IMAGE_ENCODE, "image", "");
    let inline = one(
        "",
        "",
        b"BI /W 1 /H 1 /CS /RGB /BPC 8 ID \xff\x00\x00 EI",
        vec![],
    );
    // An inline image converts as an XObject does.
    refused("inline", inline, &plan, code::IMAGE_ENCODE, "image", "");
    let shading = one(
        "",
        &format!(
            "/Resources << /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB \
             /Coords [0 0 1 0] /Function {RGB_FN} >> >> >>"
        ),
        b"/Sh0 sh",
        vec![],
    );
    // A shading written in a `/Shading` entry converts through that entry.
    let mut shading = shading;
    let report = run(&mut shading, &plan, &Limits::default()).expect("shading");
    assert_eq!(report.shadings, 1, "{report}");
    let group = one(
        "",
        "/Group << /S /Transparency /CS /DeviceRGB >>",
        b"0.1 0.2 0.3 rg 0 0 1 1 re f",
        vec![],
    );
    // `blend: None`.
    refused(
        "group",
        group,
        &plan,
        code::GROUP_SPACE,
        "group /CS",
        "page 1",
    );
}

#[test]
fn need_appearances_refused() {
    let plan = plan();
    refused(
        "acro",
        need_appearances(),
        &plan,
        code::NOT_READY,
        "/NeedAppearances",
        "AcroForm",
    );
}

/// A form whose fields the reader rebuilds (`/NeedAppearances true`).
fn need_appearances() -> Document {
    one(
        "/AcroForm << /Fields [5 0 R] /NeedAppearances true >>",
        "/Annots [5 0 R]",
        b"1 0 0 rg 0 0 1 1 re f",
        vec![
            b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (t) /Rect [0 0 5 5] /P 3 0 R \
              /DA (/Helv 0 Tf 1 0 0 rg) >>"
                .to_vec(),
        ],
    )
}

/// A bomb: 10⁵ `cs` resources at a work limit below the number of operators — `pdf.limit`.
#[test]
fn many_color_space_resources_hit_limit() {
    let n = 100_000;
    let mut resources = String::from("/Resources << /ColorSpace <<");
    let mut content = String::new();
    for i in 0..n {
        resources.push_str(&format!(" /C{i} /DeviceRGB"));
        content.push_str(&format!("/C{i} cs 1 0 0 sc "));
    }
    resources.push_str(" >> >>");
    let mut doc = one("", &resources, content.as_bytes(), vec![]);
    let before = saved(&doc);
    let mut limits = Limits::default();
    limits.work = 50_000;
    let error = run(&mut doc, &plan(), &limits).expect_err("limit");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert_eq!(saved(&doc), before);
}

/// A soft mask group inherits the caller's colour at the moment of `gs` (`ifpdf-content`: the state
/// of the mask is the state of the caller): painting in a mask with an inherited DeviceRGB — a
/// refusal with a place in the mask, the document is the old one; the mask's own colour setting
/// (`g`) — conversion goes.
#[test]
fn soft_mask_inheriting_translated_color_refused() {
    let masked = |mask: &[u8]| {
        one(
            "",
            "/Resources << /ExtGState << /E1 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
            b"/DeviceRGB cs 0.2 0.5 0.9 sc /E1 gs 0 0 6 6 re f",
            vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
                mask,
            )],
        )
    };
    refused(
        "унаследованный цвет",
        masked(b"0 0 9 9 re f"),
        &plan(),
        code::NOT_READY,
        "soft mask inherits",
        "obj 5 0",
    );
    let mut own = masked(b"q 1 0 0 1 0 0 cm Q 0.5 g 0 0 9 9 re f");
    run(&mut own, &plan(), &Limits::default()).expect("own colour setting");
}

/// The page entry of an annotation whose `/D` is the form `num`.
fn down(num: usize) -> String {
    format!(
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /D << /On {num} 0 R >> >> >>]"
    )
}

/// A bomb document: `roots` appearances `/D` of an annotation (objects 6…), each — `/X Do` of one
/// shared form 5 of `ops` operators with no colour.
fn shared_form_bomb(roots: usize, ops: usize) -> Document {
    let mut page =
        String::from("/Annots [<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /D <<");
    for i in 0..roots {
        page.push_str(&format!(" /U{i} {} 0 R", 6 + i));
    }
    page.push_str(" >> >> >>]");
    let mut rest = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
        "0 0 1 1 re f ".repeat(ops / 2).as_bytes(),
    )];
    for _ in 0..roots {
        rest.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /X 5 0 R >> >>",
            b"/X Do",
        ));
    }
    one("", &page, FILL, rest)
}

/// A bomb: a shared form of 1 000 streams without calls is walked once — the result under a work
/// limit `roots + ops` with a margin (not `roots · ops`) is the same as without a limit; a limit
/// below one form — the walk ends with `pdf.limit` with a place in that form, the document is the
/// old one.
#[test]
fn shared_form_of_uncalled_streams_walked_once() {
    let (roots, ops) = (1_000, 10_000);
    let mut doc = shared_form_bomb(roots, ops);
    let free = run(&mut doc, &plan(), &Limits::default()).expect("without a limit");
    assert_eq!(free.uncalled.down, roots, "{free}");
    let mut limits = Limits::default();
    limits.work = 10 * (roots + ops) as u64;
    assert!(limits.work < (roots * ops) as u64);
    let mut doc = shared_form_bomb(roots, ops);
    let bounded = run(&mut doc, &plan(), &limits).expect("under the limit");
    assert_eq!(bounded, free);

    let mut doc = shared_form_bomb(roots, ops);
    let before = saved(&doc);
    limits.work = (ops / 2) as u64;
    let error = run(&mut doc, &plan(), &limits).expect_err("limit");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert!(error.places.iter().any(|p| p == "obj 5 0"), "{error}");
    assert_eq!(saved(&doc), before);
}

/// A bomb: forms in forms deeper than the limit — `pdf.limit`; a form that calls itself — an end
/// with no panic.
#[test]
fn nested_forms_end_with_error() {
    // Deeper than the nesting limit of the interpreter's regions (1 024,
    // `ifpdf_content::Limits::depth`).
    let depth = 1100;
    let mut rest = Vec::new();
    for i in 0..depth {
        let next = if i + 1 < depth {
            format!("/Resources << /XObject << /F {} 0 R >> >>", 6 + i)
        } else {
            String::new()
        };
        let data = if i + 1 < depth {
            b"1 0 0 rg /F Do".to_vec()
        } else {
            b"1 0 0 rg 0 0 1 1 re f".to_vec()
        };
        rest.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] {next}"),
            &data,
        ));
    }
    let mut doc = one(
        "",
        "/Resources << /XObject << /F 5 0 R >> >>",
        b"/F Do",
        rest,
    );
    let before = saved(&doc);
    let error = run(&mut doc, &plan(), &Limits::default()).expect_err("depth");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert_eq!(saved(&doc), before);

    let looped = one(
        "",
        "/Resources << /XObject << /F 5 0 R >> >>",
        b"/F Do",
        vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /F 5 0 R >> >>",
            b"1 0 0 rg 0 0 1 1 re f /F Do",
        )],
    );
    // A cycle of forms is cut by the interpreter: the conversion ends — with a result or a `pdf.*`
    // error with the old document.
    let mut looped = looped;
    let before = saved(&looped);
    match run(&mut looped, &plan(), &Limits::default()) {
        Ok(report) => assert_eq!(report.operators, 1, "{report}"),
        Err(error) => {
            assert!(error.code.starts_with("pdf."), "{error}");
            assert_eq!(saved(&looped), before);
        }
    }
}

/// A successful conversion that drops 9 output intents and a refusal with 9 places.
fn outcome() -> String {
    let pages: Vec<(String, Vec<u8>)> = (0..9)
        .map(|i| {
            (
                String::new(),
                format!("0.{i} 0.2 0.3 rg 0 0 1 1 re f").into_bytes(),
            )
        })
        .collect();
    let first = 3 + 2 * pages.len();
    let intents: Vec<String> = (0..9)
        .map(|i| {
            format!(
                "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (C{i}) \
                 /DestOutputProfile {} 0 R >>",
                first + i
            )
        })
        .collect();
    let pso = profile(PSO);
    let profiles: Vec<Vec<u8>> = (0..9)
        .map(|_| {
            [
                format!("<< /Length {} /N 4 >>\nstream\n", pso.len()).as_bytes(),
                &pso[..],
                b"\nendstream",
            ]
            .concat()
        })
        .collect();
    let mut doc = document(
        &format!("/OutputIntents [{}]", intents.join(" ")),
        &pages,
        profiles,
    );
    // The intents go by `Drop`: the bytes and the report text are compared (the
    // `transform.output_intent` warning of `Keep` is gone with that rule).
    let report = run(&mut doc, &plan(), &Limits::default()).expect("run");
    let bytes = saved(&doc);

    let refused: Vec<(String, Vec<u8>)> = (0..9)
        .map(|i| {
            (
                format!(
                    "/Resources << /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB \
                     /Coords [0 0 1 0] /Function {RGB_FN} >> >> >>"
                ),
                // One shading under two intents: `transform.context` (P3, T7).
                format!("{} /Sh0 sh /Perceptual ri /Sh0 sh", " ".repeat(i)).into_bytes(),
            )
        })
        .collect();
    let mut bad = document("", &refused, vec![]);
    let error: Error = run(&mut bad, &plan(), &Limits::default()).expect_err("refusal");
    assert!(error.places.len() >= 8, "{error}");
    format!(
        "{report}\n{error}\n{:?}\nbytes {} {:016x}",
        error.places,
        bytes.len(),
        fnv(&bytes)
    )
}

/// FNV-1a 64: a fingerprint of the bytes for comparing processes.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn deterministic_child() {
    if std::env::var_os("S152_TRANSFORM_CHILD").is_some() {
        println!("ИТОГ<<{}>>ИТОГ", outcome());
    }
}

/// The same input and plan — the same bytes and text of `Report`/`Error` in two processes.
#[test]
fn deterministic_in_two_processes() {
    let exe = std::env::current_exe().expect("test");
    let out = std::process::Command::new(exe)
        .args([
            "deterministic_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("S152_TRANSFORM_CHILD", "1")
        .output()
        .expect("the second process");
    let text = String::from_utf8_lossy(&out.stdout);
    let theirs = text
        .split("ИТОГ<<")
        .nth(1)
        .and_then(|t| t.split(">>ИТОГ").next())
        .expect("the result of the second process");
    assert_eq!(theirs, outcome());
}

/// The operators of the stream `num` — as rows 'operands operator'.
fn stream_ops(doc: &Document, num: u32) -> Vec<String> {
    operators(doc, OpTarget::Stream(ObjId { num, r#gen: 0 }))
        .expect("operators")
        .iter()
        .map(|r| format!("{:?} {}", r.operands, String::from_utf8_lossy(&r.name)))
        .collect()
}

fn form(resources: &str, content: &[u8]) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {resources} >>"),
        content,
    )
}

/// A case of a stream without calls: the name, the form's content, its resources, object 6, the
/// kind of the refusal.
type UncalledCase<'a> = (&'a str, &'a [u8], String, Vec<u8>);

/// An appearance `/D` (object 5) with a Type 3 font or `BI` with a named ICC-RGB stays as written
/// and is named, one with an image, `sh` or a pattern is converted; the run ends.
///
#[test]
fn uncalled_streams_refuse_what_they_cannot_translate() {
    let srgb = stream("/N 3", &profile("ifpdf-color/profiles/sRGB.icc"));
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
        b"\xff\x00\x00",
    );
    let pattern = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << >>",
        b"1 0 0 rg 0 0 1 1 re f",
    );
    let type3 = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /CharProcs << >> /FirstChar 97 /LastChar 97 /Widths [1] /Resources << >> >>".to_vec();
    let cases: Vec<UncalledCase> = vec![
        (
            "изображение",
            b"0 0 1 rg /Im0 Do",
            "/XObject << /Im0 6 0 R >>".into(),
            image,
        ),
        (
            "шейдинг",
            b"/Sh0 sh",
            format!(
                "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1 0] /Function {RGB_FN} >> >>"
            ),
            b"null".to_vec(),
        ),
        (
            "узор",
            b"/Pattern cs /P0 scn 0 0 1 1 re f",
            "/Pattern << /P0 6 0 R >>".into(),
            pattern,
        ),
        (
            "Type 3",
            b"BT /F0 1 Tf (a) Tj ET",
            "/Font << /F0 6 0 R >>".into(),
            type3,
        ),
        (
            "BI с именованным ICC",
            b"BI /W 1 /H 1 /CS /CS0 /BPC 8 ID \xff\x00\x00\nEI",
            "/ColorSpace << /CS0 [/ICCBased 6 0 R] >>".into(),
            srgb,
        ),
    ];
    // Spaces that `/DefaultCMYK` maps; an ICC-based CMYK is one by the switch.
    let under_default = |name, space: &str| -> UncalledCase<'_> {
        (
            name,
            b"/CS0 cs 0 0 1 1 re f",
            format!("/ColorSpace << /DefaultCMYK [/ICCBased 6 0 R] /CS0 {space} >>"),
            stream("/N 4", &profile(PSO)),
        )
    };
    let mut over = plan();
    over.colors.as_mut().expect("colors").override_embedded = true;
    let mapped = [
        (
            under_default("CalCMYK", "[/CalCMYK << /WhitePoint [0.9505 1 1.089] >>]"),
            plan(),
        ),
        (
            under_default(
                "Indexed over DeviceCMYK",
                "[/Indexed /DeviceCMYK 0 <00000000>]",
            ),
            plan(),
        ),
        (
            under_default("ICC-based CMYK by the switch", "[/ICCBased 6 0 R]"),
            over,
        ),
    ];
    let mut encoded = plan();
    encoded.colors.as_mut().expect("colors").image_encode =
        Some(ifpdf_transform::ImageEncode::Flate);
    let cases = cases.into_iter().map(|case| (case, encoded.clone()));
    let cases = cases.chain(mapped);
    for ((name, content, resources, extra), plan) in cases {
        let mut doc = one("", &down(5), FILL, vec![form(&resources, content), extra]);
        let state = |doc: &Document| {
            [5, 6].map(|num| match doc.get(ObjId { num, r#gen: 0 }).expect("get") {
                Some(parsed) => format!("{:?}", parsed.body),
                None => String::new(),
            })
        };
        let before = state(&doc);
        let report = run(&mut doc, &plan, &Limits::default()).expect(name);
        if ["изображение", "шейдинг", "узор"].contains(&name) {
            assert_ne!(state(&doc), before, "{name}");
            assert_eq!(report.uncalled_kept, 0, "{name}: {report}");
            continue;
        }
        assert_eq!(state(&doc), before, "{name}");
        let named = |w: &ifpdf_transform::Warning| w.places == ["obj 5 0"];
        assert!(
            report.uncalled_kept == 1 && report.warnings.iter().any(named),
            "{name}: {report}"
        );
    }
}

/// P3: a form whose `/BBox` has no height, which no pass enters, inherits the caller's space (T9, §8.6.8): DeviceRGB — its `sc`
/// is converted into four operands; so is the caller's ICC-RGB.
#[test]
fn hidden_form_inherits_caller_space() {
    let hidden = |set: &str, extra: Vec<Vec<u8>>| {
        let mut rest = vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 0]",
            b"0.1 0.2 0.3 sc 0 0 3 3 re f",
        )];
        rest.extend(extra);
        one(
            "",
            "/Resources << /XObject << /Fm0 5 0 R >> /ColorSpace << /CS0 [/ICCBased 6 0 R] >> >>",
            format!("{set} 0.5 0.5 0.5 sc /Fm0 Do 0 0 1 1 re f").as_bytes(),
            rest,
        )
    };
    let mut rgb = hidden("/DeviceRGB cs", vec![]);
    run(&mut rgb, &plan(), &Limits::default()).expect("P3");
    let four = |doc: &Document| {
        let lines = stream_ops(doc, 5);
        let sc = lines.iter().find(|l| l.ends_with(" sc")).expect("sc");
        assert_eq!(
            sc.matches("Real(Real").count() + sc.matches("Int(").count(),
            4,
            "P3: {lines:?}"
        );
    };
    four(&rgb);
    let srgb = stream("/N 3", &profile("ifpdf-color/profiles/sRGB.icc"));
    let mut icc = hidden("/CS0 cs", vec![srgb]);
    let report = run(&mut icc, &plan(), &Limits::default()).expect("the caller's ICC space");
    four(&icc);
    assert_eq!(report.uncalled_kept, 0, "{report}");
}

/// A mask that inherits the colour: P4 — `sc` in an inherited DeviceRGB with no fill — a refusal
/// with a place in the mask (§8.6.8); P2 — in a mask only `sh` of its own space — conversion goes,
/// the mask byte for byte (T6).
#[test]
fn soft_mask_color_operators_and_shadings() {
    let masked = |page: &[u8], resources: &str, mask: &[u8]| {
        one(
            "",
            "/Resources << /ExtGState << /E1 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
            page,
            vec![stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >> /Resources << {resources} >>"
                ),
                mask,
            )],
        )
    };
    refused(
        "P4",
        masked(
            b"/DeviceRGB cs 1 0 0 sc /E1 gs 0 0 6 6 re f",
            "",
            b"0.5 0.5 0.5 sc 1 G 0 0 5 5 re S",
        ),
        &plan(),
        code::NOT_READY,
        "soft mask inherits",
        "obj 5 0",
    );
    let gray = "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>";
    let mut shaded = masked(b"1 0 0 rg /E1 gs 0 0 6 6 re f", gray, b"/Sh0 sh");
    let before = stream_ops(&shaded, 5);
    run(&mut shaded, &plan(), &Limits::default()).expect("P2");
    assert_eq!(stream_ops(&shaded, 5), before, "P2: the mask is changed");
}

/// P5: DeviceCMYK under `/DefaultCMYK` = P (Identity) with `OPM 1` and a zero — the entry does not
/// change, rule T5 does not fire (`Visible`); a page intent with a profile ≠ P at `output_intent:
/// None` — `transform.intent_mismatch` with a place on the page (item 8).
#[test]
fn identity_default_cmyk_and_page_intents() {
    let mut doc = one(
        "",
        "/Resources << /ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >> /ExtGState << /GS0 << /op true /OP true /OPM 1 >> >> >>",
        b"/GS0 gs 0 1 0 0 k 0 0 1 1 re f",
        vec![stream("/N 4", &profile(P))],
    );
    run(&mut doc, &plan(), &Limits::default()).expect("P5");
    let mut none = plan();
    if let Some(target) = none.colors.as_mut() {
        target.output_intent = None;
    }
    refused(
        "намерение страницы",
        one(
            "",
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (x) /DestOutputProfile 5 0 R >>]",
            FILL,
            vec![stream("/N 4", &profile(PSO))],
        ),
        &none,
        code::INTENT_MISMATCH,
        "output intent profile differs",
        "page 1",
    );
}

// `Plan::keep_unconverted` leaves what colour conversion cannot convert as written,
// each refusal a warning with its own code.

fn keep(mut plan: Plan) -> Plan {
    plan.keep_unconverted = true;
    plan
}

/// The bytes `N 0 obj … endobj` of the last definition of object `num` in `file`.
fn object_bytes(file: &[u8], num: u32) -> Vec<u8> {
    let head = format!("{num} 0 obj");
    let start = (0..file.len())
        .rev()
        .find(|&i| {
            file[i..].starts_with(head.as_bytes())
                && (i == 0 || matches!(file[i - 1], b'\n' | b'\r' | b' '))
        })
        .unwrap_or_else(|| panic!("object {num}"));
    let end = file[start..]
        .windows(6)
        .position(|w| w == b"endobj")
        .unwrap_or_else(|| panic!("object {num}: endobj"));
    file[start..start + end + 6].to_vec()
}

/// `run` with `plan` succeeds; the objects `same` keep the input's bytes after `save`.
fn kept(name: &str, mut doc: Document, plan: &Plan, same: &[u32]) -> (Report, Document, Vec<u8>) {
    let before = saved(&doc);
    let report = run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let after = saved(&doc);
    for num in same {
        assert_eq!(
            String::from_utf8_lossy(&object_bytes(&after, *num)),
            String::from_utf8_lossy(&object_bytes(&before, *num)),
            "{name}: object {num}"
        );
    }
    (report, doc, after)
}

/// The warnings of `code` in `report`.
fn warnings<'r>(report: &'r Report, code: &str) -> Vec<&'r ifpdf_transform::Warning> {
    report.warnings.iter().filter(|w| w.code == code).collect()
}

const K1_PAGE1: &[u8] = b"/CS0 cs 1 0 0 sc 0 0 1 1 re f /DN0 cs 1 sc 0 0 1 1 re f";
const K1_PAGE1_PLAIN: &[u8] = b"/CS0 cs 1 0 0 sc 0 0 1 1 re f";
const K1_PAGE2: &[u8] = b"/CS0 cs 0 1 0 sc 0 0 1 1 re f";

/// Objects 7–10 of K1: the shared resource dictionary 7, its RGB ICCBased space 8 (profile 9)
/// and the DeviceN 10 over it, whose `/Process` has no `/ColorSpace` (T1).
fn k1_rest() -> Vec<Vec<u8>> {
    vec![
        b"<< /ColorSpace << /CS0 8 0 R /DN0 10 0 R >> >>".to_vec(),
        b"[/ICCBased 9 0 R]".to_vec(),
        stream("/N 3", &profile("ifpdf-color/profiles/sRGB.icc")),
        format!(
            "[/DeviceN [/Spot] 8 0 R {RGB_FN} << /Subtype /NChannel /Process << /Components \
             [/Red /Green /Blue] >> >>]"
        )
        .into_bytes(),
    ]
}

/// K1's file: pages 1 (3, content 4) and 2 (5, content 6) hold the dictionary 7 themselves;
/// `devicen`: page 1 also paints with the DeviceN 10.
fn k1(devicen: bool) -> Document {
    let first = if devicen { K1_PAGE1 } else { K1_PAGE1_PLAIN };
    document(
        "",
        &[
            ("/Resources 7 0 R".into(), first.to_vec()),
            ("/Resources 7 0 R".into(), K1_PAGE2.to_vec()),
        ],
        k1_rest(),
    )
}

/// K1: a kept page keeps its content and every object it reaches; the other page converts and
/// reads a copy of the shared dictionary.
#[test]
fn kept_page_shares_resources() {
    refused(
        "K1 without the key",
        k1(true),
        &plan(),
        code::NOT_READY,
        "DeviceN /Process",
        "obj 4 0",
    );
    let (report, doc, after) = kept("K1", k1(true), &keep(plan()), &[3, 4, 7, 8, 9, 10]);
    let found = warnings(&report, code::NOT_READY);
    assert_eq!(found.len(), 1, "{report}");
    assert!(
        found[0].message.contains("DeviceN /Process")
            && found[0].message.ends_with("; left as written: page 1")
            && found[0].places.iter().any(|p| p.contains("obj 4 0")),
        "{report}"
    );
    let page = doc.page(2).expect("page 2").expect("page 2");
    let Some(Object::Ref(copy)) = page.dict().get(b"Resources").cloned() else {
        panic!("page 2 /Resources");
    };
    assert_ne!(copy.num, 7, "page 2 reads the shared dictionary");
    let copied = String::from_utf8_lossy(&object_bytes(&after, copy.num)).into_owned();
    assert!(copied.contains("/CS0 /DeviceCMYK"), "{copied}");
}

/// K1b: what pages share through their `/Pages` node keeps every page under it; the node is
/// never copied.
#[test]
fn kept_page_shares_inherited_resources() {
    let objects = [
        vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] /Resources 7 0 R >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R >>".to_vec(),
            stream("", K1_PAGE1),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 6 0 R >>".to_vec(),
            stream("", K1_PAGE2),
        ],
        k1_rest(),
    ]
    .concat();
    let bytes = ifpdf_cos::testing::document(&objects);
    let doc = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let (report, ..) = kept("K1b", doc, &keep(plan()), &[2, 3, 4, 5, 6, 7, 8, 10]);
    let messages: Vec<&str> = report.warnings.iter().map(|w| w.message.as_str()).collect();
    for page in ["page 1", "page 2"] {
        assert!(
            messages
                .iter()
                .any(|m| m.contains("left as written") && m.contains(page)),
            "{page}: {report}"
        );
    }
}

/// Page 3 (content 4) sets DeviceRGB and calls form 5, kept by K1's DeviceN 6 (ICCBased 7,
/// profile 8); the form's `sc` reads the page's space (§8.6.8), so the page is kept too, not
/// converted under the form's three operands.
#[test]
fn kept_form_keeps_caller_of_inherited_color() {
    let doc = || {
        let rest = vec![
            form(
                "/ColorSpace << /DN0 6 0 R >>",
                b"0.9 0.1 0.1 sc 0 5 5 5 re f /DN0 cs 1 sc 5 0 5 5 re f",
            ),
            format!(
                "[/DeviceN [/Spot] 7 0 R {RGB_FN} << /Subtype /NChannel /Process << /Components \
                 [/Red /Green /Blue] >> >>]"
            )
            .into_bytes(),
            b"[/ICCBased 8 0 R]".to_vec(),
            stream("/N 3", &profile("ifpdf-color/profiles/sRGB.icc")),
        ];
        one(
            "",
            "/Resources << /XObject << /Fm0 5 0 R >> >>",
            b"0.2 0.3 0.4 rg 0 0 5 5 re f /Fm0 Do",
            rest,
        )
    };
    refused(
        "K7 without the key",
        doc(),
        &plan(),
        code::NOT_READY,
        "DeviceN /Process",
        "obj 5 0",
    );
    let (report, ..) = kept("K7", doc(), &keep(plan()), &[3, 4, 5, 6, 7, 8]);
    assert!(
        warnings(&report, code::NOT_READY).iter().any(|w| w
            .message
            .contains("kept stream inherits caller's color")
            && w.message.ends_with("; left as written: page 1")
            && w.places.iter().any(|p| p.contains("obj 5 0"))),
        "{report}"
    );
}

/// K2: an image whose data cannot be read is kept by `images.rs` `decide`; the sound image on
/// the same page converts.
#[test]
fn kept_unreadable_image() {
    let rgb = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
               /ColorSpace /DeviceRGB";
    let doc = one(
        "",
        "/Resources << /XObject << /Im0 5 0 R /Im1 6 0 R >> >>",
        b"/Im0 Do /Im1 Do",
        vec![
            stream(&format!("{rgb} /Filter /XXXDecode"), &[1, 2, 3]),
            stream(rgb, &[255, 0, 0]),
        ],
    );
    let mut plan = keep(plan());
    if let Some(target) = plan.colors.as_mut() {
        target.image_encode = Some(ImageEncode::Flate);
    }
    let (report, _, after) = kept("K2", doc, &plan, &[5]);
    let converted = String::from_utf8_lossy(&object_bytes(&after, 6)).into_owned();
    assert!(converted.contains("/DeviceCMYK"), "{converted}");
    let found = warnings(&report, code::NOT_READY);
    assert_eq!(found.len(), 1, "{report}");
    assert!(
        found[0].message.contains("image data unreadable")
            && found[0].message.ends_with("; left as written: obj 5 0"),
        "{report}"
    );
}

/// K3: one image in two contexts (T14) is kept with a `transform.context` warning: the key
/// lifts each code of the seniority list, not only `transform.not_ready`.
#[test]
fn kept_image_in_two_contexts() {
    let form = |default: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /ColorSpace << \
                 /DefaultRGB {default} >> /XObject << /Im0 7 0 R >> >>"
            ),
            b"/Im0 Do",
        )
    };
    let doc = one(
        "",
        "/Resources << /XObject << /Fm0 5 0 R /Fm1 6 0 R >> >>",
        b"q /Fm0 Do Q q /Fm1 Do Q",
        vec![
            form("[/ICCBased 8 0 R]"),
            form("[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]"),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace /DeviceRGB",
                &[255, 0, 0],
            ),
            stream("/N 3", &profile("ifpdf-color/profiles/sRGB.icc")),
        ],
    );
    let (report, ..) = kept("K3", doc, &keep(plan()), &[7]);
    let found = warnings(&report, code::CONTEXT);
    assert!(
        found
            .iter()
            .any(|w| w.message.contains("image in different contexts")
                && w.message.ends_with("; left as written: obj 7 0")),
        "{report}"
    );
}

/// K4: a refusal of class N stays a refusal with the key, though its code is K1's.
#[test]
fn need_appearances_refused_with_the_key() {
    refused(
        "K4",
        need_appearances(),
        &keep(plan()),
        code::NOT_READY,
        "/NeedAppearances",
        "AcroForm",
    );
}

/// K6: a kept unit with black paint in one run refuses after the last repeat; the same plan
/// with nothing kept writes the document.
#[test]
fn kept_unit_with_black_paint_refused() {
    let mut plan = keep(plan());
    plan.black = Some(BlackPaint {
        text: true,
        vector: true,
        threshold_l: 90.0,
        threshold_c: 3.0,
        sources: Arc::new(Profiles::new(
            profile("ifpdf-color/profiles/sGrey-v4.icc"),
            profile("ifpdf-color/profiles/sRGB.icc"),
            profile(P),
            profile(P),
        )),
    });
    let mut doc = k1(true);
    let before = saved(&doc);
    let error = run(&mut doc, &plan, &Limits::default()).expect_err("K6");
    assert_eq!(error.code, code::NOT_READY, "{error}");
    assert_eq!(
        error.message,
        "objects left as written with inks, black paint or flattening in one run: page 1"
    );
    assert_eq!(saved(&doc), before, "K6: the document is changed");
    let mut plain = k1(false);
    run(&mut plain, &plan, &Limits::default()).expect("K6 without the DeviceN");
}

/// The repeats of the key share `Limits::work`. An appearance `/D` (8) paints K1's DeviceN
/// many times: the first repeat walks it and keeps it, the second skips it, so the second repeat
/// alone fits in any limit the first fits in. At the smallest limit one pass fits in (the run
/// without the key reaches its refusal), the key's two repeats together pass it.
#[test]
fn repeats_share_the_work_limit() {
    let file = || {
        one(
            "",
            &format!("{} /Resources << /ColorSpace << /CS0 5 0 R >> >>", down(8)),
            K1_PAGE1_PLAIN,
            vec![
                b"[/ICCBased 6 0 R]".to_vec(),
                stream("/N 3", &profile("ifpdf-color/profiles/sRGB.icc")),
                format!(
                    "[/DeviceN [/Spot] 5 0 R {RGB_FN} << /Subtype /NChannel /Process << \
                     /Components [/Red /Green /Blue] >> >>]"
                )
                .into_bytes(),
                form(
                    "/ColorSpace << /DN0 7 0 R >>",
                    &b"/DN0 cs 1 sc 0 0 1 1 re f ".repeat(200),
                ),
            ],
        )
    };
    let with = |work: u64, plan: &Plan| {
        let mut limits = Limits::default();
        limits.work = work;
        run(&mut file(), plan, &limits)
    };
    with(Limits::default().work, &keep(plan())).expect("the form left as written");
    let limited = |work: u64| matches!(with(work, &plan()), Err(e) if e.code == code::LIMIT);
    let (mut low, mut high) = (0, 1 << 20);
    assert!(!limited(high), "one pass within {high}");
    while low < high {
        let mid = low + (high - low) / 2;
        if limited(mid) {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    let one = with(low, &plan()).expect_err("one pass");
    assert_eq!(one.code, code::NOT_READY, "{one}");
    let repeats = with(low, &keep(plan())).expect_err("two repeats");
    assert_eq!(repeats.code, code::LIMIT, "{repeats}");
}

/// A run of `doc` under `memory`: `Ok`, or the code of the refusal.
fn within(mut doc: Document, plan: &Plan, memory: usize) -> Result<(), String> {
    let mut limits = Limits::default();
    limits.memory = memory;
    let report = run(&mut doc, plan, &limits);
    report.map(|_| ()).map_err(|e| e.code)
}

/// What the walk keeps of the operators counts, on pages, for the black paint, in streams that
/// no page shows, for each part of `/Contents` and each page that shares a content.
#[test]
fn records_count_against_memory() {
    const MIB: usize = 1 << 20;
    let mut rows = Vec::new();
    let sets = "0 g ".repeat(100_000);
    rows.push((
        "(a)",
        within(one("", "", sets.as_bytes(), vec![]), &plan(), 4 * MIB),
    ));

    let mut black = Plan::default();
    black.black = Some(BlackPaint {
        text: true,
        vector: true,
        threshold_l: 90.0,
        threshold_c: 3.0,
        sources: Profiles::builtin(),
    });
    let paints = "0 g 0 0 1 1 re f ".repeat(100_000);
    rows.push((
        "(b)",
        within(one("", "", paints.as_bytes(), vec![]), &black, 4 * MIB),
    ));

    // Each appearance notes its Separation apart from the walk that reads it.
    let states: String = (0..100).map(|i| format!("/S{i} {} 0 R ", 5 + i)).collect();
    let page = format!(
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /D << {states}>> >> >>]"
    );
    let view = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /ColorSpace << \
             /C [/Separation /Spot /DeviceRGB {RGB_FN}] >> >>"
        ),
        format!("/C cs 1 scn {} {}", "0 0 1 1 re f", "1 0 0 rg ".repeat(500)).as_bytes(),
    );
    let doc = one("", &page, FILL, vec![view; 100]);
    rows.push(("(c)", within(doc, &plan(), 4 * MIB)));

    // One stream is many parts: the operators are 1,000.
    let parts = format!("/Contents [{}]", "5 0 R ".repeat(100));
    let pages = |count: usize, page: &str, content: &str| {
        let kids: String = (0..count).map(|i| format!("{} 0 R ", 6 + i)).collect();
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Count {count} /Kids [{kids}] >>").into_bytes(),
            b"null".to_vec(),
            b"null".to_vec(),
            stream("", content.as_bytes()),
        ];
        let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {page} >>");
        objects.extend((0..count).map(|_| page.clone().into_bytes()));
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    let doc = pages(1, &parts, &"0 g ".repeat(1_000));
    rows.push(("(d)", within(doc, &plan(), 4 * MIB)));
    let own = "/Contents 5 0 R /Resources << /ExtGState << >> >>";
    let doc = || pages(200, own, &"1 0 0 rg ".repeat(1_000));
    rows.push(("(e)", within(doc(), &plan(), MIB)));
    assert_eq!(within(doc(), &plan(), 1 << 30), Ok(()), "(e)");
    for (row, outcome) in &rows {
        println!("{row} {outcome:?}");
    }
    let limit = Err(code::LIMIT.to_string());
    assert!(
        rows.iter().all(|(_, outcome)| *outcome == limit),
        "{rows:?}"
    );
}

/// An ordinary page keeps its room: 10,000 colours with a painting each, 838 bytes for each, under
/// the mode that keeps the most.
#[test]
fn ordinary_records_fit() {
    let content = "1 0 0 rg 0 0 1 1 re f ".repeat(10_000);
    assert_eq!(
        within(one("", "", content.as_bytes(), vec![]), &plan(), 8 << 20),
        Ok(())
    );
}

/// The message of each page for each profile of its intents counts.
#[test]
fn intents_of_pages_count_against_memory() {
    let mut none = plan();
    if let Some(target) = none.colors.as_mut() {
        target.output_intent = None;
    }
    let intents: String = (0..100)
        .map(|i| {
            format!(
                "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (x) \
                 /DestOutputProfile {} 0 R >>",
                204 + i
            )
        })
        .collect();
    let mut rest = vec![format!("[{intents}]").into_bytes()];
    rest.extend((0..100).map(|i| stream("/N 4", format!("profile {i}").as_bytes())));
    let page = ("/OutputIntents 203 0 R".to_string(), FILL.to_vec());
    let doc = || document("", &vec![page.clone(); 100], rest.clone());
    assert_eq!(
        within(doc(), &none, 1 << 30),
        Err(code::INTENT_MISMATCH.to_string())
    );
    assert_eq!(within(doc(), &none, 100_000), Err(code::LIMIT.to_string()));
}

/// `q` nests in a stream that no page shows as deep as on a page, and no deeper.
#[test]
fn saves_of_an_uncalled_stream_are_bounded() {
    let black = || {
        let mut black = Plan::default();
        black.black = Some(BlackPaint {
            text: true,
            vector: true,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources: Profiles::builtin(),
        });
        black
    };
    for (name, plan) in [("conversion", plan()), ("black", black())] {
        let of = |saves: usize| {
            let content = format!("{}1 0 0 rg 0 0 1 1 re f", "q ".repeat(saves));
            let form = stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 9 9]",
                content.as_bytes(),
            );
            let page =
                "/Annots [<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP << /D 5 0 R >> >>]";
            let mut doc = one("", page, b"", vec![form]);
            run(&mut doc, &plan, &Limits::default()).map(|_| ())
        };
        of(100_000).unwrap_or_else(|e| panic!("{name}: {e}"));
        let error = of(100_001).expect_err(name);
        assert_eq!(error.code, code::LIMIT, "{name}: {error}");
        assert!(
            error.message.contains("q nesting at obj 5 0"),
            "{name}: {error}"
        );
    }
}

/// An inline image counts what its first filter gives, by `run` and by a list.
#[test]
fn inline_images_count_what_the_filters_give() {
    // The first filter gives a megabyte of spaces, which the second passes over.
    let mut content = Vec::new();
    for _ in 0..200 {
        content.extend_from_slice(b"BI /W 1 /H 1 /BPC 8 /CS /RGB /F [/Fl /AHx] ID ");
        let first = [&vec![b' '; 1 << 20][..], b"FF0000>"].concat();
        content.extend(ifpdf_cos::testing::zlib(&first));
        content.extend_from_slice(b"\nEI\n");
    }
    let mut limits = Limits::default();
    limits.work = 100_000;
    let mut plan = plan();
    let target = plan.colors.as_mut().expect("colors");
    // A list takes the colours alone.
    target.output_intent = None;
    target.image_encode = Some(ImageEncode::Flate);
    let mut doc = one("", "", &content, vec![]);
    run(&mut doc, &plan, &Limits::default()).expect("within the default");
    for list in [false, true] {
        let mut doc = one("", "", &content, vec![]);
        let mut options = ifpdf_transform::RunOptions::default();
        if list {
            let mut all = ifpdf_transform::Selection::default();
            let page = doc.page(1).expect("page").expect("read");
            let found = operators(&doc, OpTarget::Page(&page)).expect("operators");
            for op in found.iter().filter(|op| op.inline.is_some()) {
                all.add_operator(op.span);
            }
            options.only = Some(all);
        }
        let error =
            ifpdf_transform::run_with(&mut doc, &plan, &options, &limits).expect_err("limit");
        assert_eq!(error.code, code::LIMIT, "{list}: {error}");
    }
}
