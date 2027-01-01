//! `/DefaultRGB` without gs. The own render of a page with `/DefaultRGB` is byte-for-byte
//! equal to the own render of a twin where the default space is written explicitly (`/X cs …
//! scn`, `/ColorSpace /X`); where gs takes another — the count `Spent::default_gs_differs`,
//! `pdf.by_standard`, and the gs mode is equal to the own render of the twin by the gs rule.
//!
//!
//! The default space is a DeviceN of 3 colourants with the alternate DeviceCMYK and a zero
//! function: whose space is taken is seen by the plates (page — PA…PC, form — FA…FC, glyph —
//! GA…GC).

mod common;

use ifpdf_content::Feature;

/// Spaces: 61 — page, 62 — form, 63 — glyph; function 60 — zeros.
const OBJS: &str = "60 0 obj\n<< /FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1] \
                    /Length 21 >>\nstream\n{pop pop pop 0 0 0 0}\nendstream\nendobj\n";

fn dn(names: &str) -> String {
    format!("[/DeviceN [{names}] /DeviceCMYK 60 0 R]")
}

/// A 100×100 page with the resources `res` and the content `content`; `extra` — objects numbered
/// from 10 (bodies).
fn page(res: &str, content: &str, extra: &[(u32, String)]) -> Vec<u8> {
    let extra: Vec<(u32, Vec<u8>)> = extra
        .iter()
        .map(|(n, body)| (*n, body.clone().into_bytes()))
        .collect();
    page_bytes(res, content, &extra)
}

/// The same with byte bodies (ICC profiles, JPX).
fn page_bytes(res: &str, content: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    page_with("", res, content, extra)
}

/// The same with the page dictionary keys `dict` (`/Group`).
fn page_with(dict: &str, res: &str, content: &str, extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let base: Vec<(u32, String)> = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << {res} >> \
                 /Contents 4 0 R {dict} >>"
            ),
        ),
        (4, stream("", content.as_bytes())),
        (61, dn("/PA /PB /PC")),
        (62, dn("/FA /FB /FC")),
        (63, dn("/GA /GB /GC")),
        (
            64,
            stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{pop 0 0 0 0}",
            ),
        ),
        (
            65,
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{pop pop pop pop 0 0 0 0}",
            ),
        ),
    ];
    let mut objects: Vec<(u32, Vec<u8>)> = base
        .into_iter()
        .map(|(n, body)| (n, body.into_bytes()))
        .collect();
    objects.extend(extra.iter().cloned());
    objects.sort_by_key(|(n, _)| *n);
    let size = 66;
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = vec![None; size];
    for (n, body) in &objects {
        offsets[*n as usize] = Some(out.len());
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    offsets[60] = Some(out.len());
    out.extend_from_slice(OBJS.as_bytes());
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
    for offset in &offsets {
        match offset {
            Some(at) => out.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &[u8]) -> String {
    format!(
        "<< {dict} /Length {} >>\nstream\n{}\nendstream",
        data.len(),
        String::from_utf8_lossy(data)
    )
}

/// Page resources: `/DefaultRGB` (if `default`) and `/X` — the page space.
fn res(default: bool, more: &str) -> String {
    let d = if default { "/DefaultRGB 61 0 R" } else { "" };
    format!("/ColorSpace << {d} /X 61 0 R >> {more}")
}

struct Out {
    hash: String,
    plates: Vec<Vec<u8>>,
    differs: u64,
    standard: bool,
    features: std::collections::BTreeSet<Feature>,
}

fn render(bytes: &[u8], gs_mode: bool) -> Out {
    let doc = common::open(bytes);
    let page = doc.page(1).expect("page").expect("the page is readable");
    let mut options = ifpdf_render::Options::new(72);
    options.gs_mode = gs_mode;
    let rendered = ifpdf_render::render(&doc, &page, &options).expect("own render");
    let standard = rendered.warnings.iter().any(|w| {
        w.code == ifpdf_content::BY_STANDARD && w.text == ifpdf_content::DEFAULT_RGB_BY_STANDARD
    });
    let gsref = common::to_gsref(&rendered.plates);
    let features = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value
        .inks(&page)
        .unwrap()
        .features;
    Out {
        hash: common::plates_hash(&gsref),
        plates: gsref.plates.iter().map(|p| p.name.clone()).collect(),
        differs: rendered.spent.default_gs_differs,
        standard,
        features,
    }
}

/// The colour `1 0.5 0.25`: colourant sums 4 : 2 : 1.
const C: &str = "1 0.5 0.25";

/// The place of the R10 table: the page and the twin; gs has the same space.
fn same_as_twin(name: &str, page_bytes: Vec<u8>, twin: Vec<u8>) {
    same_as_twin_on(name, page_bytes, twin, b"PA");
}

fn same_as_twin_on(name: &str, page_bytes: Vec<u8>, twin: Vec<u8>, plate: &[u8]) {
    let own = render(&page_bytes, false);
    let twin = render(&twin, false);
    assert_eq!(
        own.hash, twin.hash,
        "{name}: the own render ≠ the own render of the twin"
    );
    assert!(
        own.plates.iter().any(|p| p == plate),
        "{name}: no plate {} — no replacement",
        String::from_utf8_lossy(plate)
    );
    assert_eq!(own.differs, 0, "{name}: the count of divergences from gs");
    assert!(!own.standard, "{name}: pdf.by_standard");
    assert!(own.features.contains(&Feature::DefaultRgb), "{name}: flag");
    assert!(!own.features.contains(&Feature::DefaultSpace), "{name}");
    assert_eq!(render(&page_bytes, true).hash, own.hash, "{name}: gs mode");
}

#[test]
fn page_places_take_page_default() {
    let r = |d| res(d, "");
    // `rg`, `RG`, `cs /DeviceRGB … sc`.
    for (name, content, twin) in [
        (
            "rg",
            format!("{C} rg 10 10 50 50 re f"),
            format!("/X cs {C} scn 10 10 50 50 re f"),
        ),
        (
            "RG",
            format!("8 w {C} RG 10 10 m 90 90 l S"),
            format!("8 w /X CS {C} SCN 10 10 m 90 90 l S"),
        ),
        (
            "cs",
            format!("/DeviceRGB cs {C} sc 10 10 50 50 re f"),
            format!("/X cs {C} scn 10 10 50 50 re f"),
        ),
        (
            "inline",
            "q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS /RGB /F /AHx ID FF8040> EI Q".into(),
            "q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS /X /F /AHx ID FF8040> EI Q".into(),
        ),
    ] {
        same_as_twin(
            name,
            page(&r(true), &content, &[]),
            page(&r(true), &twin, &[]),
        );
    }
}

#[test]
fn indexed_image_shading_take_page_default() {
    let indexed = |base: &str| format!("/I [/Indexed {base} 1 <000000 FF8040>]");
    same_as_twin(
        "indexed",
        page(
            &res(true, "").replace(">>", &format!("{} >>", indexed("/DeviceRGB"))),
            "/I cs 1 sc 10 10 50 50 re f",
            &[],
        ),
        page(
            &res(true, "").replace(">>", &format!("{} >>", indexed("61 0 R"))),
            "/I cs 1 sc 10 10 50 50 re f",
            &[],
        ),
    );
    let img = |space: &str| -> Vec<(u32, String)> {
        let data = "000000FF8040>";
        vec![(
            10,
            format!(
                "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace {space} /Filter /ASCIIHexDecode /Length {} >>\nstream\n{data}\n\
                 endstream",
                data.len()
            ),
        )]
    };
    same_as_twin(
        "image",
        page(
            &res(true, "/XObject << /Im 10 0 R >>"),
            "q 80 0 0 40 10 10 cm /Im Do Q",
            &img("/DeviceRGB"),
        ),
        page(
            &res(true, "/XObject << /Im 10 0 R >>"),
            "q 80 0 0 40 10 10 cm /Im Do Q",
            &img("61 0 R"),
        ),
    );
    let shading = |space: &str| -> Vec<(u32, String)> {
        vec![
            (
                11,
                format!(
                    "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Function \
                     << /FunctionType 2 /Domain [0 1] /C0 [{C}] /C1 [0 0.5 1] /N 1 >> >>"
                ),
            ),
            (12, "<< /PatternType 2 /Shading 11 0 R >>".into()),
        ]
    };
    for (name, content) in [
        ("sh", "/S sh"),
        ("pattern", "/Pattern cs /P scn 10 10 80 80 re f"),
    ] {
        let more = "/Shading << /S 11 0 R >> /Pattern << /P 12 0 R >>";
        same_as_twin(
            name,
            page(&res(true, more), content, &shading("/DeviceRGB")),
            page(&res(true, more), content, &shading("61 0 R")),
        );
    }
}

/// Form 20 with its own resources `own` (or without `/Resources` at `None`) and content.
fn form(own: Option<&str>, content: &str) -> (u32, String) {
    let res = own.map_or(String::new(), |r| format!("/Resources << {r} >>"));
    (
        20,
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {res}"),
            content.as_bytes(),
        ),
    )
}

#[test]
fn forms_take_own_resources() {
    let more = "/XObject << /F 20 0 R >>";
    let fill = format!("{C} rg 10 10 50 50 re f");
    // The form's own `/DefaultRGB` is its own (and gs's too).
    same_as_twin_on(
        "form-own",
        page(
            &res(true, more),
            "/F Do",
            &[form(Some("/ColorSpace << /DefaultRGB 62 0 R >>"), &fill)],
        ),
        page(
            &res(true, more),
            "/F Do",
            &[form(
                Some("/ColorSpace << /Y 62 0 R >>"),
                &format!("/Y cs {C} scn 10 10 50 50 re f"),
            )],
        ),
        b"FA",
    );
    // Without `/Resources` — the caller's (page's) dictionary.
    same_as_twin(
        "form-nores",
        page(&res(true, more), "/F Do", &[form(None, &fill)]),
        page(
            &res(true, more),
            "/F Do",
            &[form(None, &format!("/X cs {C} scn 10 10 50 50 re f"))],
        ),
    );
}

/// A case where gs takes another space: by the standard — the twin `own`, the gs mode — the twin
/// `gs`; the count and `pdf.by_standard`.
fn by_standard(name: &str, page_bytes: Vec<u8>, own_twin: Vec<u8>, gs_twin: Vec<u8>) {
    let own = render(&page_bytes, false);
    assert_eq!(
        own.hash,
        render(&own_twin, false).hash,
        "{name}: by the standard"
    );
    assert!(own.differs > 0, "{name}: no count of divergences from gs");
    assert!(own.standard, "{name}: no pdf.by_standard");
    let gs = render(&page_bytes, true);
    assert_eq!(gs.hash, render(&gs_twin, false).hash, "{name}: gs mode");
    assert_eq!(gs.differs, 0, "{name}: count in the gs mode");
    assert!(!gs.standard, "{name}: pdf.by_standard in the gs mode");
    assert_ne!(own.hash, gs.hash, "{name}: the case does not distinguish");
}

#[test]
fn gs_takes_callers_default() {
    let more = "/XObject << /F 20 0 R >>";
    let fill = format!("{C} rg 10 10 50 50 re f");
    let x = format!("/X cs {C} scn 10 10 50 50 re f");
    // Own `/Resources` without `/DefaultRGB`: by the standard — DeviceRGB, gs — the page one. The
    // twin by the standard has no `/DefaultRGB`, and the colourants PA…PC are registered by `/X cs`
    // at the start: gs and the own render register them on entering the page (the Sh0.9
    // measurement).
    by_standard(
        "form-own-without",
        page(&res(true, more), "/F Do", &[form(Some(""), &fill)]),
        page(&res(false, more), "/X cs /F Do", &[form(Some(""), &fill)]),
        page(&res(true, more), "/F Do", &[form(None, &x)]),
    );
    // Own `/DefaultRGB /DeviceRGB`: by the standard — DeviceRGB, gs — the page one.
    by_standard(
        "form-own-device",
        page(
            &res(true, more),
            "/F Do",
            &[form(
                Some("/ColorSpace << /DefaultRGB /DeviceRGB >>"),
                &fill,
            )],
        ),
        page(&res(false, more), "/X cs /F Do", &[form(Some(""), &fill)]),
        page(&res(true, more), "/F Do", &[form(None, &x)]),
    );
}

/// A Type 3 glyph `d0` with colour in the glyph; the font resources `font_res`.
fn type3_page(page_res: &str, font_res: &str, glyph: &str) -> Vec<u8> {
    let extra = vec![
        (
            30,
            format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 \
                 0 0 0.001 0 0] /CharProcs << /a 31 0 R >> /Encoding << /Differences [97 /a] \
                 >> /FirstChar 97 /LastChar 97 /Widths [1000] {font_res} >>"
            ),
        ),
        (31, stream("", format!("1000 0 d0 {glyph}").as_bytes())),
    ];
    page(
        &format!("{page_res} /Font << /T 30 0 R >>"),
        "BT /T 50 Tf 10 10 Td (a) Tj ET",
        &extra,
    )
}

#[test]
fn type3_glyph_takes_own_resources() {
    let fill = format!("{C} rg 0 0 1000 1000 re f");
    // Without the font `/Resources` — the page resources (Table 112), as gs.
    same_as_twin(
        "glyph-nores",
        type3_page(&res(true, ""), "", &fill),
        type3_page(
            &res(true, ""),
            "",
            &format!("/X cs {C} scn 0 0 1000 1000 re f"),
        ),
    );
    // Own resources with `/DefaultRGB`: by the standard — its own (GA…), gs does not take the
    // glyph's own resources — the page one.
    by_standard(
        "glyph-own",
        type3_page(
            &res(true, ""),
            "/Resources << /ColorSpace << /DefaultRGB 63 0 R >> >>",
            &fill,
        ),
        type3_page(
            &res(true, ""),
            "/Resources << /ColorSpace << /Y 63 0 R >> >>",
            &format!("/Y cs {C} scn 0 0 1000 1000 re f"),
        ),
        type3_page(
            &res(true, ""),
            "",
            &format!("/X cs {C} scn 0 0 1000 1000 re f"),
        ),
    );
}

/// The plates of a page that must be drawn and its warnings and repairs.
fn drawn(name: &str, bytes: &[u8]) -> (gsref::Rendered, Vec<(&'static str, String)>) {
    let doc = common::open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let rendered = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72))
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    let notes = rendered
        .warnings
        .iter()
        .chain(&rendered.repairs)
        .map(|w| (w.code, w.text.clone()))
        .collect();
    (common::to_gsref(&rendered.plates), notes)
}

/// `a` and `b` agree plate by plate; a plate on one side only is blank there (the colourants of
/// an invalid `/Default*` are registered on entry: [`defaults_registered_on_entry`]).
fn same_plates(name: &str, a: &gsref::Rendered, b: &gsref::Rendered) {
    assert_eq!((a.width, a.height), (b.width, b.height), "{name}: size");
    for (x, y) in [(a, b), (b, a)] {
        for plane in &x.plates {
            let ink = String::from_utf8_lossy(&plane.name);
            match y.plates.iter().find(|other| other.name == plane.name) {
                Some(other) => assert_eq!(
                    gsref::plane_hash(x.width, x.height, x.bits, plane),
                    gsref::plane_hash(y.width, y.height, y.bits, other),
                    "{name}: plate {ink} differs"
                ),
                None => assert!(plane.ink.is_blank(), "{name}: plate {ink} on one side only"),
            }
        }
    }
}

/// The one `pdf.content` note of an invalid `/DefaultRGB` on entry, naming §8.6.5.6, and no
/// `pdf.gs_repair` of it.
fn noted_once(name: &str, notes: &[(&'static str, String)]) {
    let entry: Vec<&String> = notes
        .iter()
        .filter(|(code, text)| {
            *code == "pdf.content" && text.starts_with("default_space (/DefaultRGB")
        })
        .map(|(_, text)| text)
        .collect();
    assert!(
        matches!(entry.as_slice(), [text] if text.contains("8.6.5.6")),
        "{name}: {notes:?}"
    );
    assert!(
        !notes
            .iter()
            .any(|(code, text)| *code == "pdf.gs_repair" && text.contains("default_space")),
        "{name}: {notes:?}"
    );
}

#[test]
fn broken_default_drawn_as_without() {
    // An invalid `/DefaultRGB` is broken input that only informs (ISO 32000-2 §8.6.5.6): drawn as
    // without it, DeviceRGB stays, with one `pdf.content` note on entry into the stream; gs draws
    // as without it and complains. Catches the refusal kept, the default applied, the note
    // missing.
    let paint = format!("0 0 0 1 k 10 10 50 50 re f {C} rg 40 40 50 50 re f");
    let more = "/XObject << /F 20 0 R >>";
    for (name, value) in [
        ("lab", "[/Lab << /WhitePoint [0.95 1 1.09] >>]"),
        ("cmyk", "/DeviceCMYK"),
        ("gray", "/DeviceGray"),
        ("number", "5"),
        ("dict", "<< /A 1 >>"),
        ("indexed", "[/Indexed /DeviceRGB 0 <000000>]"),
        ("pattern", "/Pattern"),
        ("sep", "[/Separation /SX /DeviceCMYK 64 0 R]"),
        ("dn4", "[/DeviceN [/QA /QB /QC /QD] /DeviceCMYK 65 0 R]"),
    ] {
        let own = format!("/ColorSpace << /DefaultRGB {value} >>");
        // The page, the form's own resources, and the page group `/CS /DeviceRGB`: choosing
        // its space before entering the page does not silence the note on entry.
        let group = "/Group << /S /Transparency /CS /DeviceRGB >>";
        for (place, bytes, twin) in [
            ("page", page(&own, &paint, &[]), page("", &paint, &[])),
            (
                "form",
                page(more, "/F Do", &[form(Some(&own), &paint)]),
                page(more, "/F Do", &[form(Some(""), &paint)]),
            ),
            (
                "group",
                page_with(group, &own, &paint, &[]),
                page_with(group, "", &paint, &[]),
            ),
        ] {
            let case = format!("{name} {place}");
            let (got, notes) = drawn(&case, &bytes);
            let (want, _) = drawn(&case, &twin);
            same_plates(&case, &got, &want);
            noted_once(&case, &notes);
        }
    }
    // The own invalid one of a Type 3 glyph: gs does not look at the glyph resources and does not
    // complain — drawn as without it, `pdf.content`.
    let fill = format!("{C} rg 0 0 1000 1000 re f");
    let bytes = type3_page(
        "",
        "/Resources << /ColorSpace << /DefaultRGB /DeviceGray >> >>",
        &fill,
    );
    assert_eq!(
        render(&bytes, false).hash,
        render(&type3_page("", "", &fill), false).hash,
        "glyph: not as without /DefaultRGB"
    );
    let doc = common::open(&bytes);
    let one = doc.page(1).unwrap().unwrap();
    let rendered = ifpdf_render::render(&doc, &one, &ifpdf_render::Options::new(72)).unwrap();
    assert!(
        rendered
            .warnings
            .iter()
            .any(|w| w.code == "pdf.content" && w.text.contains("/DefaultRGB")),
        "glyph: no pdf.content"
    );
    // A Type 3 font and a form with the shared `/Resources` 40 (one context): a glyph with RGB
    // painting is drawn before the form call — the note on entering the form is not silenced.
    //
    let font = |extra: &str| {
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 \
             0.001 0 0] /CharProcs << /a 31 0 R >> /Encoding << /Differences [97 /a] >> \
             /FirstChar 97 /LastChar 97 /Widths [1000] {extra} >>"
        )
    };
    let (_, notes) = drawn(
        "glyph-then-form",
        &page(
            "/Font << /T 30 0 R >> /XObject << /F 20 0 R >>",
            "BT /T 50 Tf 10 10 Td (a) Tj ET /F Do",
            &[
                (
                    20,
                    stream(
                        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources 40 0 R",
                        paint.as_bytes(),
                    ),
                ),
                (30, font("/Resources 40 0 R")),
                (31, stream("", format!("1000 0 d0 {fill}").as_bytes())),
                (40, "<< /ColorSpace << /DefaultRGB /DeviceGray >> >>".into()),
            ],
        ),
    );
    noted_once("glyph-then-form", &notes);
}

#[test]
fn defaults_registered_on_entry() {
    // gs parses `/DefaultRGB` on entering the stream (the Sh0.9 measurement): the DeviceN
    // colourants — empty plates and no RGB painting; for an uncalled form and a Type 3 glyph — no.
    let k = "0 0 0 1 k 10 10 50 50 re f";
    let has = |bytes: &[u8], plate: &[u8]| render(bytes, false).plates.iter().any(|p| p == plate);
    assert!(has(
        &page("/ColorSpace << /DefaultRGB 61 0 R >>", k, &[]),
        b"PA"
    ));
    let more = "/XObject << /F 20 0 R >>";
    let own = form(Some("/ColorSpace << /DefaultRGB 62 0 R >>"), k);
    assert!(has(&page(more, "/F Do", std::slice::from_ref(&own)), b"FA"));
    assert!(!has(&page(more, k, &[own]), b"FA"), "uncalled form");
    assert!(
        !has(
            &type3_page(
                "",
                "/Resources << /ColorSpace << /DefaultRGB 63 0 R >> >>",
                "0 0 0 1 k 0 0 1000 1000 re f"
            ),
            b"GA"
        ),
        "glyph"
    );
    // An invalid Separation in the Type 3 glyph resources and RGB painting in the glyph: gs
    // does not look at the glyph resources — no plate SX.
    assert!(
        !has(
            &type3_page(
                "",
                "/Resources << /ColorSpace << /DefaultRGB [/Separation /SX /DeviceCMYK 64 0 R] \
                 >> >>",
                &format!("{C} rg 0 0 1000 1000 re f"),
            ),
            b"SX"
        ),
        "glyph: invalid Separation"
    );
}

/// Texts of the own render's `pdf.content` warnings.
fn content_notes(bytes: &[u8]) -> Vec<String> {
    let doc = common::open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let rendered = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)).unwrap();
    rendered
        .warnings
        .into_iter()
        .filter(|w| w.code == "pdf.content")
        .map(|w| w.text)
        .collect()
}

/// The `pdf.content` warnings about `/{key} /{device}` of the own render.
fn device_notes(bytes: &[u8], key: &str, device: &str) -> usize {
    let pair = format!("/{key} /{device}");
    content_notes(bytes)
        .iter()
        .filter(|text| text.contains(&pair))
        .count()
}

#[test]
fn device_default_noted_once_per_context() {
    // `/DefaultRGB /DeviceRGB` and `/DefaultCMYK /DeviceCMYK` are allowed (ISO 32000-2 §8.6.5.6),
    // gs complains on entering the stream and draws as without them: we draw the same, with
    // `pdf.content` (the interpretation of 2026-11-27 on 'outside the structure') — one per
    // context, and no painting in this space. On `/DefaultGray /DeviceGray` gs is silent — no
    // entry.
    //
    for (key, device, fill, other, want) in [
        (
            "DefaultRGB",
            "DeviceRGB",
            format!("{C} rg 10 10 50 50 re f"),
            "0 0 0 1 k 10 10 50 50 re f",
            1,
        ),
        (
            "DefaultCMYK",
            "DeviceCMYK",
            "0.2 0.4 0.6 0.1 k 10 10 50 50 re f".to_string(),
            "1 0 0 rg 10 10 50 50 re f",
            1,
        ),
        (
            "DefaultGray",
            "DeviceGray",
            "0.5 g 10 10 50 50 re f".to_string(),
            "1 0 0 rg 10 10 50 50 re f",
            0,
        ),
    ] {
        let notes = |bytes: &[u8]| device_notes(bytes, key, device);
        let dev = format!("/ColorSpace << /{key} /{device} >>");
        let own = page(&dev, &fill, &[]);
        assert_eq!(notes(&own), want, "{key}: page");
        assert_eq!(
            render(&own, false).hash,
            render(&page("", &fill, &[]), false).hash,
            "{key}: page: not as without /{key}"
        );
        assert_eq!(
            notes(&page(&dev, other, &[])),
            want,
            "{key}: page without {device}"
        );
        // Two forms with the shared `/Resources` 22 — one context.
        let forms = |res: &str| {
            let f = stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources 22 0 R",
                fill.as_bytes(),
            );
            vec![(20, f.clone()), (21, f), (22, format!("<< {res} >>"))]
        };
        let more = "/XObject << /F1 20 0 R /F2 21 0 R >>";
        let shared = page(more, "/F1 Do /F2 Do", &forms(&dev));
        assert_eq!(notes(&shared), want, "{key}: two forms, one context");
        assert_eq!(
            render(&shared, false).hash,
            render(&page(more, "/F1 Do /F2 Do", &forms("")), false).hash,
            "{key}: forms: not as without /{key}"
        );
        // A Type 3 glyph: gs does not look at its resources.
        assert_eq!(
            notes(&type3_page(
                "",
                &format!("/Resources << {dev} >>"),
                &fill.replace("10 10 50 50", "0 0 1000 1000")
            )),
            0,
            "{key}: glyph"
        );
    }
}

#[test]
fn indexed_range_note_names_default() {
    // Indexed with a DeviceRGB base at an ICCBased `/DefaultRGB` with a `/Range` other than [0 1]:
    // the base is a replacement (§8.6.5.6); the warning about the base's `/Range` names
    // `/DefaultRGB` too, not only an ICCBased, which the file's Indexed does not have.
    let bytes = page_bytes(
        "/ColorSpace << /DefaultRGB [/ICCBased 14 0 R] /I [/Indexed /DeviceRGB 1 <000000 \
         FF8040>] >>",
        "/I cs 1 sc 10 10 50 50 re f",
        &[icc("/Range [0 0.5 0 0.5 0 0.5]")],
    );
    let notes: Vec<String> = content_notes(&bytes)
        .into_iter()
        .filter(|text| text.starts_with("Indexed") && text.contains("/Range"))
        .collect();
    assert!(
        !notes.is_empty(),
        "no warning about the /Range of the Indexed base"
    );
    assert!(
        notes.iter().all(|text| text.contains("/DefaultRGB")),
        "{notes:?}"
    );
}

#[test]
fn form_group_counts_by_callers_default() {
    // The group `/CS /DeviceRGB` of the form F2 (21, without `/Resources`) called from F1 (20, own
    // `/Resources` without `/DefaultRGB`), on a page with an ICCBased `/DefaultRGB`: by the
    // standard — the caller F1's `/DefaultRGB` (none, DeviceRGB), gs — the page's by the chain.
    // Inside F2 only CMYK: the divergence is from the group. A count and `pdf.by_standard`; in the
    // gs mode — none.
    let k = "0 0 0 1 k 10 10 50 50 re f";
    let bytes = page_bytes(
        "/ColorSpace << /DefaultRGB [/ICCBased 14 0 R] >> /XObject << /F1 20 0 R >>",
        "/F1 Do",
        &[
            icc(""),
            (
                20,
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject \
                     << /F2 21 0 R >> >>",
                    b"/F2 Do",
                )
                .into_bytes(),
            ),
            (
                21,
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                     /Transparency /CS /DeviceRGB /I true >>",
                    k.as_bytes(),
                )
                .into_bytes(),
            ),
        ],
    );
    let own = render(&bytes, false);
    assert!(own.differs >= 1, "no count of divergences from gs");
    assert!(own.standard, "no pdf.by_standard");
    let gs = render(&bytes, true);
    assert_eq!(gs.differs, 0, "count in the gs mode");
    assert!(!gs.standard, "pdf.by_standard in the gs mode");
}

/// The recipe's sRGB profile as an ICCBased stream (object 14) with the keys `extra`.
fn icc(extra: &str) -> (u32, Vec<u8>) {
    let mut body = format!(
        "<< /N 3 {extra} /Length {} >>\nstream\n",
        common::SRGB.len()
    )
    .into_bytes();
    body.extend_from_slice(common::SRGB);
    body.extend_from_slice(b"\nendstream");
    (14, body)
}

/// A 1×1 image `FF 80 40` (object 10).
fn image(space: &str, extra: &str) -> (u32, Vec<u8>) {
    let mut body = format!(
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
         {space} {extra} /Length 3 >>\nstream\n"
    )
    .into_bytes();
    body.extend_from_slice(b"\xff\x80\x40\nendstream");
    (10, body)
}

#[test]
fn range_default_clamps_and_keeps_rgb_decode() {
    // An ICCBased with `/Range [0 0.5 …]` as `/DefaultRGB`: the value is clamped into its range
    // (§8.6.5.6), the image `/DeviceRGB` has the default `/Decode` of DeviceRGB [0 1] (Table 90),
    // not the replacement's `/Range`. An image in the ICCBased space itself takes no `/Range` either,
    // so the pairs of the `/Range` are written out to show that the case tells them from [0 1].
    //
    let range = icc("/Range [0 0.5 0 0.5 0 0.5]");
    let dflt = "/ColorSpace << /DefaultRGB [/ICCBased 14 0 R] >>";
    let x = "/ColorSpace << /X [/ICCBased 14 0 R] >>";
    let own = render(
        &page_bytes(
            dflt,
            &format!("{C} rg 10 10 50 50 re f"),
            std::slice::from_ref(&range),
        ),
        false,
    );
    let twin = render(
        &page_bytes(
            x,
            "/X cs 0.5 0.5 0.25 scn 10 10 50 50 re f",
            std::slice::from_ref(&range),
        ),
        false,
    );
    assert_eq!(own.hash, twin.hash, "clamp");
    let draw = "q 50 0 0 50 10 10 cm /Im Do Q";
    let im = "/XObject << /Im 10 0 R >>";
    let own = render(
        &page_bytes(
            &format!("{dflt} {im}"),
            draw,
            &[range.clone(), image("/DeviceRGB", "")],
        ),
        false,
    );
    let twin = |decode: &str| {
        render(
            &page_bytes(
                im,
                draw,
                &[range.clone(), image("[/ICCBased 14 0 R]", decode)],
            ),
            false,
        )
        .hash
    };
    assert_eq!(
        own.hash,
        twin("/Decode [0 1 0 1 0 1]"),
        "/Decode of the image"
    );
    assert_eq!(own.hash, twin(""), "an image takes no /Range");
    assert_ne!(
        own.hash,
        twin("/Decode [0 0.5 0 0.5 0 0.5]"),
        "the case does not distinguish /Decode"
    );
}

/// The profile `profile` as an ICCBased stream `/N n` with `/Range` [0 0.5] per component (object
/// 14).
fn icc_half(n: usize, profile: &[u8]) -> (u32, Vec<u8>) {
    let range = vec!["0 0.5"; n].join(" ");
    let mut body = format!(
        "<< /N {n} /Range [{range}] /Length {} >>\nstream\n",
        profile.len()
    )
    .into_bytes();
    body.extend_from_slice(profile);
    body.extend_from_slice(b"\nendstream");
    (14, body)
}

/// A 1×1 image with the data `data` (object 10).
fn image_of(space: &str, extra: &str, data: &[u8]) -> (u32, Vec<u8>) {
    let mut body = format!(
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
         {space} {extra} /Length {} >>\nstream\n",
        data.len()
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    (10, body)
}

#[test]
fn range_default_keeps_gray_cmyk_decode() {
    // For an image `/DeviceGray` and `/DeviceCMYK` replaced by an ICCBased `/DefaultGray` and
    // `/DefaultCMYK` with a `/Range` other than [0 1] (ISO 32000-2 §8.6.5.6), the default `/Decode`
    // is that of the Device spaces, [0 1] (Table 90), not the replacement's `/Range`; an XObject and
    // an inline one (`BI`). The data are printable bytes (the page content is text). An image in the
    // ICCBased space itself takes no `/Range` either: the pairs of the `/Range` are written out to
    // show that the case tells them from [0 1].
    //
    for (key, device, short, n, profile, data) in [
        (
            "DefaultGray",
            "/DeviceGray",
            "/G",
            1,
            common::GREY,
            &b"p"[..],
        ),
        (
            "DefaultCMYK",
            "/DeviceCMYK",
            "/CMYK",
            4,
            common::PSO,
            &b"p@0P"[..],
        ),
    ] {
        let half = icc_half(n, profile);
        let decode = vec!["0 1"; n].join(" ");
        let halved = vec!["0 0.5"; n].join(" ");
        let dflt = format!("/ColorSpace << /{key} [/ICCBased 14 0 R] >>");
        let x = "/ColorSpace << /X [/ICCBased 14 0 R] >>";
        let draw = "q 50 0 0 50 10 10 cm /Im Do Q";
        let im = "/XObject << /Im 10 0 R >>";
        let own = render(
            &page_bytes(
                &format!("{dflt} {im}"),
                draw,
                &[half.clone(), image_of(device, "", data)],
            ),
            false,
        );
        let twin = |extra: &str| {
            let image = image_of("[/ICCBased 14 0 R]", extra, data);
            render(&page_bytes(im, draw, &[half.clone(), image]), false).hash
        };
        let declared = format!("/Decode [{decode}]");
        assert_eq!(own.hash, twin(&declared), "{key}, XObject: /Decode");
        assert_eq!(own.hash, twin(""), "{key}, XObject: no /Range");
        assert_ne!(
            own.hash,
            twin(&format!("/Decode [{halved}]")),
            "{key}, XObject: the case does not distinguish /Decode"
        );
        let data = String::from_utf8_lossy(data);
        let inline = |cs: &str, extra: &str| {
            format!("q 50 0 0 50 10 10 cm BI /W 1 /H 1 /BPC 8 /CS {cs} {extra} ID {data} EI Q")
        };
        let own = render(
            &page_bytes(&dflt, &inline(short, ""), std::slice::from_ref(&half)),
            false,
        );
        let twin = |extra: &str| {
            render(
                &page_bytes(x, &inline("/X", extra), std::slice::from_ref(&half)),
                false,
            )
            .hash
        };
        let declared = format!("/D [{decode}]");
        assert_eq!(own.hash, twin(&declared), "{key}, BI: /Decode");
        assert_eq!(own.hash, twin(""), "{key}, BI: no /Range");
        assert_ne!(
            own.hash,
            twin(&format!("/D [{halved}]")),
            "{key}, BI: the case does not distinguish /Decode"
        );
    }
}

/// A DeviceN MA…MC with the alternate DeviceRGB and a permutation (object 15, function — 16): `1 0
/// 0` → `0 0 1`.
fn dn_rgb() -> [(u32, Vec<u8>); 2] {
    [
        (15, b"[/DeviceN [/MA /MB /MC] /DeviceRGB 16 0 R]".to_vec()),
        (
            16,
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
                b"{3 -1 roll}",
            )
            .into_bytes(),
        ),
    ]
}

/// A soft mask with `1 0 0 rg` (or `content`) in the group `/CS /DeviceRGB` with the resources
/// `mres`.
fn smask_page(page_res: &str, mres: Option<&str>, content: &str) -> Vec<u8> {
    let mres = mres.map_or(String::new(), |r| format!("/Resources << {r} >>"));
    page_bytes(
        &format!("{page_res} /ExtGState << /M << /SMask << /S /Luminosity /G 20 0 R >> >> >>"),
        "/M gs 1 0 0 0 k 0 0 100 100 re f",
        &[
            dn_rgb()[0].clone(),
            dn_rgb()[1].clone(),
            (
                20,
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                         /Transparency /CS /DeviceRGB >> {mres}"
                    ),
                    content.as_bytes(),
                )
                .into_bytes(),
            ),
        ],
    )
}

#[test]
fn no_second_substitution_inside_default() {
    // A DeviceN with the alternate DeviceRGB as the `/DefaultRGB` of a soft mask group: the
    // colourants in the mask are not plates, the luminosity is by the alternate, and it is not
    // replaced a second time (R10).
    let fill = "1 0 0 rg 0 0 100 100 re f";
    let own = render(
        &smask_page("", Some("/ColorSpace << /DefaultRGB 15 0 R >>"), fill),
        false,
    );
    let twin = render(
        &smask_page(
            "",
            Some("/ColorSpace << /X 15 0 R >>"),
            "/X cs 1 0 0 scn 0 0 100 100 re f",
        ),
        false,
    );
    assert_eq!(own.hash, twin.hash);
    assert_ne!(
        own.hash,
        render(&smask_page("", None, fill), false).hash,
        "without replacement"
    );
    // On the page the DeviceN colourants are plates, their equivalents — by the alternate
    // DeviceRGB.
    let own = render(
        &page_bytes(
            "/ColorSpace << /DefaultRGB 15 0 R >>",
            &format!("{C} rg 10 10 50 50 re f"),
            &dn_rgb(),
        ),
        false,
    );
    let twin = render(
        &page_bytes(
            "/ColorSpace << /X 15 0 R >>",
            &format!("/X cs {C} scn 10 10 50 50 re f"),
            &dn_rgb(),
        ),
        false,
    );
    assert_eq!(own.hash, twin.hash, "page");
    let equivalents = |bytes: Vec<u8>| {
        let doc = common::open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let r = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)).unwrap();
        r.plates
            .planes
            .iter()
            .map(|p| (p.name.clone(), p.equivalent))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        equivalents(page_bytes(
            "/ColorSpace << /DefaultRGB 15 0 R >>",
            &format!("{C} rg 10 10 50 50 re f"),
            &dn_rgb(),
        )),
        equivalents(page_bytes(
            "/ColorSpace << /X 15 0 R >>",
            &format!("/X cs {C} scn 10 10 50 50 re f"),
            &dn_rgb(),
        )),
        "equivalents of colourants"
    );
}

#[test]
fn outer_device_n_in_soft_mask_and_spot_alternate() {
    // A page DeviceN in a soft mask group (without its own `/Resources`): substituted as a default
    // of the mask's own stream (ISO 32000-2 §8.6.5.6, §11.6.5.1), so the page equals the same
    // DeviceN given in the mask group explicitly, with the note (gs's luminosity differs, Sh0.9).
    //
    let (own, notes) = drawn(
        "mask",
        &smask_page(
            "/ColorSpace << /DefaultRGB 15 0 R >>",
            None,
            "1 0 0 rg 0 0 100 100 re f",
        ),
    );
    let (twin, _) = drawn(
        "mask",
        &smask_page(
            "",
            Some("/ColorSpace << /X 15 0 R >>"),
            "/X cs 1 0 0 scn 0 0 100 100 re f",
        ),
    );
    same_plates("mask", &own, &twin);
    assert!(
        notes
            .iter()
            .any(|(code, text)| *code == "pdf.by_standard" && text.contains("§11.6.5.1")),
        "mask: {notes:?}"
    );
    // The spot colourant's alternate DeviceRGB → DeviceN: by the standard the alternate is used as
    // written (§8.6.5.6, §8.6.6.4), so the page draws as without `/DefaultRGB`.
    let spot = "/S [/Separation /Spot /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] \
                /C1 [1 0.5 0.25] /N 1 >>]";
    let fill = "/S cs 1 sc 10 10 50 50 re f";
    let (own, notes) = drawn(
        "spot",
        &page(
            &format!("/ColorSpace << /DefaultRGB 61 0 R {spot} >>"),
            fill,
            &[],
        ),
    );
    let (twin, _) = drawn(
        "spot",
        &page(&format!("/ColorSpace << {spot} >>"), fill, &[]),
    );
    same_plates("spot", &own, &twin);
    assert!(
        notes
            .iter()
            .any(|(code, text)| *code == "pdf.by_standard" && text.contains("§8.6.6.4")),
        "spot: {notes:?}"
    );
}

/// JPX `colr` 16 (sRGB) without `/ColorSpace`.
const JPX16: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2");

#[test]
fn jpx_colr16_keeps_device_rgb() {
    // gs does not replace `colr` 16 by `/DefaultRGB` (Sh0.6): CMYK — as without it; the page's
    // DeviceN colourants — empty plates (parsing on entry, Sh0.9).
    let mut body = format!(
        "<< /Type /XObject /Subtype /Image /Width 96 /Height 64 /Filter /JPXDecode /Length {} \
         >>\nstream\n",
        JPX16.len()
    )
    .into_bytes();
    body.extend_from_slice(JPX16);
    body.extend_from_slice(b"\nendstream");
    let draw = "q 50 0 0 50 10 10 cm /Im Do Q";
    let cmyk = |res: &str| {
        let bytes = page_bytes(res, draw, &[(10, body.clone())]);
        let doc = common::open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let r = ifpdf_render::render(&doc, &page, &ifpdf_render::Options::new(72)).unwrap();
        let mut g = common::to_gsref(&r.plates);
        let names: Vec<Vec<u8>> = g.plates.iter().map(|p| p.name.clone()).collect();
        g.plates.retain(|p| {
            [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black"].contains(&p.name.as_slice())
        });
        (common::plates_hash(&g), names)
    };
    let (with, names) = cmyk("/XObject << /Im 10 0 R >> /ColorSpace << /DefaultRGB 61 0 R >>");
    let (without, _) = cmyk("/XObject << /Im 10 0 R >>");
    assert_eq!(with, without);
    assert!(names.iter().any(|n| n == b"PA"), "{names:?}");
}

#[test]
fn default_gray_cmyk_drawn() {
    // A Separation `/DefaultGray` and a DeviceN `/DefaultCMYK` are drawn (before — 'R5+:
    // default_space (DefaultGray/DefaultCMYK: K → CMYK)'): the gray value — the tint PA, CMYK —
    // the colourants PA…PD (the alternate is zeros: the equivalent does not interfere).
    //
    for key in ["DefaultGray", "DefaultCMYK"] {
        let content = if key == "DefaultGray" {
            "0.5 g 10 10 50 50 re f"
        } else {
            "0 0 0 1 k 10 10 50 50 re f"
        };
        let space = if key == "DefaultGray" {
            "[/Separation /PA /DeviceCMYK 64 0 R]"
        } else {
            "[/DeviceN [/PA /PB /PC /PD] /DeviceCMYK 65 0 R]"
        };
        let bytes = page(&format!("/ColorSpace << /{key} {space} >>"), content, &[]);
        let twin = page(
            &format!("/ColorSpace << /X {space} >>"),
            &content
                .replace("0.5 g", "/X cs 0.5 scn")
                .replace("0 0 0 1 k", "/X cs 0 0 0 1 scn"),
            &[],
        );
        let own = render(&bytes, false);
        assert_eq!(own.hash, render(&twin, false).hash, "{key}: ≠ the twin");
        assert!(own.plates.iter().any(|p| p == b"PA"), "{key}: no plate PA");
        assert!(own.features.contains(&Feature::DefaultSpace), "{key}: flag");
        assert_eq!(render(&bytes, true).hash, own.hash, "{key}: gs mode");
    }
}

#[test]
fn shared_indexed_takes_each_stream_default() {
    // Indexed by reference (13) in a page and in a form: each stream has its own `/DefaultRGB`.
    let more = "/XObject << /F 20 0 R >>";
    let indexed = (13, "[/Indexed /DeviceRGB 1 <000000 FF8040>]".to_string());
    let page_res = res(true, more).replace(">>", "/I 13 0 R >>");
    let draw = "/I cs 1 sc 10 10 30 30 re f";
    let bytes = page(
        &page_res,
        &format!("{draw} /F Do"),
        &[
            indexed.clone(),
            form(
                Some("/ColorSpace << /DefaultRGB 62 0 R /I 13 0 R >>"),
                "/I cs 1 sc 50 50 30 30 re f",
            ),
        ],
    );
    let twin = page(
        &res(true, more).replace(">>", "/I [/Indexed 61 0 R 1 <000000 FF8040>] >>"),
        &format!("{draw} /F Do"),
        &[form(
            Some("/ColorSpace << /I [/Indexed 62 0 R 1 <000000 FF8040>] >>"),
            "/I cs 1 sc 50 50 30 30 re f",
        )],
    );
    let own = render(&bytes, false);
    assert_eq!(own.hash, render(&twin, false).hash, "shared Indexed");
    for plate in [&b"PA"[..], b"FA"] {
        assert!(own.plates.iter().any(|p| p == plate), "no plate");
    }
}

#[test]
fn soft_mask_image_is_gray_under_a_default() {
    // The soft mask of an image is DeviceGray (ISO 32000-2 Table 143) also where the image's own
    // Device space is replaced by a `/Default*` space (§8.6.5.6): its samples are one component a
    // pixel, not the image's three or four. Four rows, a mask of a value a row.
    let mask: Vec<u8> = [255u8, 192, 128, 64].iter().flat_map(|v| [*v; 4]).collect();
    for (key, device, space, pixel) in [
        ("DefaultRGB", "/DeviceRGB", "61 0 R", &b"\xff\x80\x40"[..]),
        (
            "DefaultCMYK",
            "/DeviceCMYK",
            "[/DeviceN [/PA /PB /PC /PD] /DeviceCMYK 65 0 R]",
            &b"\xff\x80\x40\x20"[..],
        ),
    ] {
        let shape = |cs: &str, extra: &str, data: &[u8]| {
            let mut body = format!(
                "<< /Type /XObject /Subtype /Image /Width 4 /Height 4 /BitsPerComponent 8 \
                 /ColorSpace {cs} {extra} /Length {} >>\nstream\n",
                data.len()
            )
            .into_bytes();
            body.extend_from_slice(data);
            body.extend_from_slice(b"\nendstream");
            body
        };
        let draw = |res: &str, cs: &str| {
            let bytes = page_bytes(
                &format!("{res} /XObject << /Im 10 0 R >>"),
                "q 40 0 0 40 10 10 cm /Im Do Q",
                &[
                    (10, shape(cs, "/SMask 11 0 R", &pixel.repeat(16))),
                    (11, shape("/DeviceGray", "", &mask)),
                ],
            );
            drawn(key, &bytes)
        };
        let (own, notes) = draw(&format!("/ColorSpace << /{key} {space} >>"), device);
        let (twin, _) = draw("", space);
        same_plates(key, &own, &twin);
        let plate = own.plates.iter().find(|p| p.name == b"PA");
        assert!(plate.is_some_and(|p| !p.ink.is_blank()), "{key}: plate PA");
        assert!(
            !notes.iter().any(|(code, _)| *code == "pdf.gs_repair"),
            "{key}: {notes:?}"
        );
    }
}

/// CalGray of gamma 2.2.
const CAL22: &str = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]";

/// A page wholly painted with Black 1 (through a Separation, so that no default space takes part)
/// under a luminosity mask: the plate Black is 255 times the mask. `spaces` are the entries of the
/// page `/ColorSpace`, `before` is content before the mask, `more` other page resources, `smask` more keys of the soft mask; the mask
/// form (object 20, no `/Resources`: the names are the page's) is blended in `/Device{key}`, has the
/// box `bbox` and the content `content`.
fn luminosity_page(
    key: &str,
    spaces: &str,
    (before, more, smask, bbox): (&str, &str, &str, &str),
    content: &str,
    extra: &[(u32, Vec<u8>)],
) -> Vec<u8> {
    let mut objects = vec![
        (
            20,
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [{bbox}] /Group << /S /Transparency /CS \
                     /Device{key} >>"
                ),
                content.as_bytes(),
            )
            .into_bytes(),
        ),
        (
            21,
            b"<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [0 0 0 1] >>".to_vec(),
        ),
    ];
    objects.extend(extra.iter().cloned());
    page_bytes(
        &format!(
            "/ColorSpace << /KK [/Separation /Black /DeviceCMYK 21 0 R] {spaces} >> /ExtGState << \
             /H << /ca 0.5 >> /M << /SMask << /S /Luminosity /G 20 0 R {smask} >> >> >> {more}"
        ),
        &format!("{before} /M gs /KK cs 1 scn 0 0 100 100 re f"),
        &objects,
    )
}

/// The profile `profile` as an ICCBased stream with `/N n`.
fn icc_stream(n: usize, profile: &[u8]) -> Vec<u8> {
    let mut body = format!("<< /N {n} /Length {} >>\nstream\n", profile.len()).into_bytes();
    body.extend_from_slice(profile);
    body.extend_from_slice(b"\nendstream");
    body
}

/// The render with `options` and the plate Black scaled to 255.
fn black_of(bytes: &[u8], options: &ifpdf_render::Options) -> (ifpdf_render::Rendered, Vec<f64>) {
    let doc = common::open(bytes);
    let page = doc.page(1).expect("page").expect("the page is readable");
    let rendered = ifpdf_render::render(&doc, &page, options).expect("own render");
    let gsref = common::to_gsref(&rendered.plates);
    let plate = gsref.plates.iter().find(|p| p.name == b"Black");
    let black = match &plate.expect("plate Black").ink {
        gsref::Samples::U8(v) => v.iter().map(|v| f64::from(*v)).collect(),
        gsref::Samples::U16(v) => v.iter().map(|v| f64::from(*v) / 257.0).collect(),
    };
    (rendered, black)
}

/// The content of a luminosity mask in a Device space replaced by a default space is taken by the
/// profile of that space on each path to the converter: tone 0.4 in a CalGray of gamma 2.2 gives
/// 255 · 0.4^2.2 = 34, by the number of components it would be 102. With the ICC default spaces the
/// values are those of Ghostscript (measure `s458`, `page`); the CMYK ones without black point
/// compensation, which Ghostscript does not have, those of the computation `s458_y`.
#[test]
fn mask_reads_a_default_by_its_profile() {
    let options = ifpdf_render::Options::new(72);
    let g22 = common::g22_icc();
    let want = 255.0 * 0.4f64.powf(2.2);
    let gray = |space: &str, data: &[u8]| image_of(space, "", data);
    // Tone 0.4 in the middle; the line between the ends of the mask, 156 and 0, has 78 there.
    let axial = |space: &str, ends: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Extend [true true] \
             /Function << /FunctionType 2 /Domain [0 1] /N 1 {ends} >> >>"
        )
    };
    let gray_axial = axial("/DeviceGray", "/C0 [0.8] /C1 [0]");
    let ink_axial = axial(
        "[/Separation /SpotQ /DeviceGray << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1] /C1 [0] >>]",
        "/C0 [0.2] /C1 [1]",
    );
    let nested = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /I true /CS \
         /DeviceGray >>",
        b"0.4 g 0 0 100 100 re f",
    );
    let draw = "q 100 0 0 100 0 0 cm /I Do Q";
    let im = "/XObject << /I 10 0 R >>";
    let sixteen = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 16 /ColorSpace \
         /DeviceGray",
        b"ff",
    );
    let mut deep = options.clone();
    deep.bits = ifpdf_render::Bits::Sixteen;
    let rows = [
        ("fill", "0.4 g 0 0 100 100 re f", "", String::new(), None),
        (
            "stroke",
            "100 w 0.4 G 0 50 m 100 50 l S",
            "",
            String::new(),
            None,
        ),
        (
            "image",
            draw,
            "",
            im.into(),
            Some(gray("/DeviceGray", b"\x66")),
        ),
        (
            "Indexed image",
            draw,
            "",
            im.into(),
            Some(gray("[/Indexed /DeviceGray 1 <0066>]", b"\x01")),
        ),
        (
            "sh",
            "/S sh",
            "",
            format!("/Shading << /S {gray_axial} >>"),
            None,
        ),
        (
            "sh over an alternate",
            "/S sh",
            "",
            format!("/Shading << /S {ink_axial} >>"),
            None,
        ),
        (
            "shading pattern",
            "/Pattern cs /P scn 0 0 100 100 re f",
            "",
            format!("/Pattern << /P << /PatternType 2 /Shading {gray_axial} >> >>"),
            None,
        ),
        (
            "alternate",
            "/Q cs 1 scn 0 0 100 100 re f",
            "/Q [/Separation /SpotQ /DeviceGray << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1] /C1 \
             [0.4] >>]",
            String::new(),
            None,
        ),
        (
            "nested group",
            "/I Do",
            "",
            im.into(),
            Some((10, nested.into_bytes())),
        ),
        (
            "16-bit image",
            draw,
            "",
            im.into(),
            // The sample 0x6666.
            Some((10, sixteen.into_bytes())),
        ),
    ];
    for (name, content, spaces, more, object) in rows {
        // At 16 bits a value of its own is made for a gray ICCBased image, not for a CalGray one.
        let (value, options) = match name {
            "16-bit image" => ("[/ICCBased 14 0 R]", &deep),
            _ => (CAL22, &options),
        };
        let mut objects = vec![(14, icc_stream(1, &g22))];
        objects.extend(object);
        let bytes = luminosity_page(
            "Gray",
            &format!("/DefaultGray {value} {spaces}"),
            ("", &more, "", "0 0 100 100"),
            content,
            &objects,
        );
        let (rendered, black) = black_of(&bytes, options);
        let at = black[50 * 100 + 50];
        assert!((at - want).abs() <= 1.0, "{name}: {at} for {want}");
        if name == "fill" {
            // The profile of the standard and that of Ghostscript give the mask one value.
            assert_eq!(rendered.spent.color.cal, 0, "{name}");
        }
    }

    // A colour set on the page is one of the default space there, and the mask inherits it (measure
    // `s458_inherit`); under a broken default space it is drawn as without it, 102.
    let broken = CAL22.replace(" 1.089", "");
    let pattern = format!("/Pattern << /P << /PatternType 2 /Shading {gray_axial} >> >>");
    for (name, value, before, more, want) in [
        ("inherited fill", CAL22, "0.4 g", "", want),
        (
            "inherited pattern",
            CAL22,
            "/Pattern cs /P scn",
            &pattern,
            want,
        ),
        ("inherited, broken", &broken, "0.4 g", "", 102.0),
    ] {
        let bytes = luminosity_page(
            "Gray",
            &format!("/DefaultGray {value}"),
            (before, more, "", "0 0 100 100"),
            "0 0 100 100 re f",
            &[],
        );
        let (rendered, black) = black_of(&bytes, &options);
        let at = black[50 * 100 + 50];
        assert!((at - want).abs() <= 1.0, "{name}: {at} for {want}");
        let left_out = &rendered.omitted.list;
        assert!(left_out.is_empty(), "{name}: {left_out:?}");
    }

    let gray = ["0.5 g", "0.1 g", "0.9 g", "1 g"];
    let rgb = ["0.5 0.5 0.5 rg", "1 0 0 rg", "0 0 1 rg", "0.2 0.6 0.4 rg"];
    let cmyk = ["0 0 0 0.5 k", "0 0 0 1 k", "1 0 0 0 k", "0.2 0.4 0.6 0.1 k"];
    for (key, n, profile, tones, bpc, want) in [
        ("Gray", 1, &g22[..], gray, false, [56, 2, 202, 255]),
        ("RGB", 3, common::SRGB, rgb, false, [55, 57, 15, 62]),
        ("CMYK", 4, common::PSO, cmyk, false, [85, 19, 82, 90]),
        ("CMYK", 4, common::PSO, cmyk, true, [74, 4, 71, 80]),
    ] {
        let content: String = (tones.iter().enumerate())
            .map(|(i, tone)| format!("{tone} {} 0 25 100 re f ", 25 * i))
            .collect();
        // A group in the gray of the output before the mask: its link from the same profile is not
        // that of the mask.
        let group = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 5 5] /Group << /S /Transparency /I \
             true /CS /DeviceGray >>",
            format!("{} 0 0 5 5 re f", tones[0]).as_bytes(),
        );
        let bytes = luminosity_page(
            key,
            &format!("/Default{key} [/ICCBased 14 0 R]"),
            (
                "q /H gs /Pre Do Q",
                "/XObject << /Pre 15 0 R >>",
                "",
                "0 0 100 100",
            ),
            &content,
            &[(14, icc_stream(n, profile)), (15, group.into_bytes())],
        );
        let mut options = options.clone();
        options.bpc = bpc;
        let (_, black) = black_of(&bytes, &options);
        for (i, want) in want.into_iter().enumerate() {
            let at = black[50 * 100 + 12 + 25 * i];
            assert!(
                (at - f64::from(want)).abs() <= 2.0,
                "{key}, bpc {bpc}, {}: {at} for {want}",
                tones[i]
            );
        }
    }
}

/// A space set explicitly in the mask is taken by the number of components (the decision of
/// 2026-12-01), beside a fill in the Device space that the same object replaces, whichever comes
/// first; `/BC` too.
#[test]
fn explicit_space_in_a_mask_stays() {
    let options = ifpdf_render::Options::new(72);
    let device = "0.5 g 0 0 50 100 re f";
    let explicit = "/X cs 0.5 sc 50 0 50 100 re f";
    for (order, content) in [
        ("default first", format!("{device} {explicit}")),
        ("explicit first", format!("{explicit} {device}")),
    ] {
        for nested in [false, true] {
            let group = stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 80] /Group << /S /Transparency /I \
                 true /CS /DeviceGray >>",
                content.as_bytes(),
            );
            let at = |spaces: &str| {
                let bytes = luminosity_page(
                    "Gray",
                    spaces,
                    ("", "/XObject << /N 11 0 R >>", "/BC [0.5]", "0 0 100 80"),
                    if nested { "/N Do" } else { &content },
                    &[(11, group.clone().into_bytes()), (12, CAL22.into())],
                );
                let (_, black) = black_of(&bytes, &options);
                [(60, 25), (60, 75), (10, 50)].map(|(y, x)| black[y * 100 + x])
            };
            let [left, right, outside] = at("/DefaultGray 12 0 R /X 12 0 R");
            let name = format!("{order}, nested {nested}");
            assert!((left - 55.5).abs() <= 0.5, "{name}: the default {left}");
            assert_eq!(right, 127.0, "{name}: explicit");
            // `/BC` rounds to 128 of 255 with and without the default space.
            let plain = at("/X 12 0 R");
            assert_eq!([right, outside], [plain[1], plain[2]], "{name}: /BC");
            assert!((outside - 127.5).abs() <= 0.5, "{name}: /BC {outside}");
        }
    }
}

/// A stroke in a large `d1` glyph has the nonstroking colour of the show in a mask too, where the
/// stroking colour is the same object and number, but written explicitly: 34 of the profile, not
/// 102 of the number of components. On the page the two are one colour, and the stroke has no note.
///
#[test]
fn stroke_in_a_large_d1_glyph_keeps_the_default_of_the_show() {
    let glyph = stream("", b"1000 0 0 0 1000 1000 d1 1000 w 0 500 m 1000 500 l S");
    let font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 \
                0 0] /CharProcs << /S 13 0 R >> /Encoding << /Type /Encoding /Differences [83 /S] >> \
                /FirstChar 83 /LastChar 83 /Widths [1000] /Resources << >> >>";
    let spaces = "/DefaultGray 12 0 R /X 12 0 R";
    let fonts = "/Font << /T 14 0 R >>";
    let content = "0.4 g /X CS 0.4 SC BT /T 100 Tf (S) Tj ET";
    let objects = [
        (12, CAL22.into()),
        (13, glyph.into_bytes()),
        (14, font.into()),
    ];
    let options = ifpdf_render::Options::new(288);
    let around = ("", fonts, "", "0 0 100 100");
    let bytes = luminosity_page("Gray", spaces, around, content, &objects);
    let (_, black) = black_of(&bytes, &options);
    let (at, want) = (black[200 * 400 + 200], 255.0 * 0.4f64.powf(2.2));
    assert!((at - want).abs() <= 1.0, "{at} for {want}");

    let resources = format!("/ColorSpace << {spaces} >> {fonts}");
    let page = page_bytes(&resources, content, &objects);
    let doc = common::open(&page);
    let page = doc.page(1).expect("page").expect("the page is readable");
    let rendered = ifpdf_render::render(&doc, &page, &options).expect("own render");
    let noted = (rendered.warnings.iter()).any(|w| w.text.contains("ISO 32000-2 Table 111"));
    assert!(!noted, "{:?}", rendered.warnings);
}

/// The workers of a large image and of a mesh shading, and the page kept for another window, hold
/// the mark of the default space: equal plates on one thread, on four and from the prepared page,
/// where the same object was painted explicitly in the mask before.
#[test]
fn default_in_a_mask_through_forks_and_prepared_pages() {
    // 400 x 400 pixels: an explicit strip, a strip in the Device space, an image of 400 x 160
    // samples drawn one to one, a mesh of 400 x 160 pixels.
    let (width, height) = (400usize, 160usize);
    let samples: Vec<u8> = (0..width * height)
        .map(|i| ((i % width) * 3 + (i / width) * 5) as u8)
        .collect();
    let mut image = format!(
        "<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent 8 \
         /ColorSpace /DeviceGray /Length {} >>\nstream\n",
        samples.len()
    )
    .into_bytes();
    image.extend_from_slice(&samples);
    image.extend_from_slice(b"\nendstream");
    // The values are ASCII hex: the stream helper takes text.
    let mesh = stream(
        "/ShadingType 5 /ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8 \
         /VerticesPerRow 2 /Decode [0 100 0 40 0 1] /Filter /ASCIIHexDecode",
        b"000000 FF00FF 00FF00 FFFFFF>",
    );
    let bytes = luminosity_page(
        "Gray",
        "/DefaultGray 12 0 R /X 12 0 R",
        (
            "",
            "/XObject << /I 10 0 R >> /Shading << /S 11 0 R >>",
            "",
            "0 0 100 100",
        ),
        "/X cs 0.4 sc 0 90 100 10 re f 0.4 g 0 80 100 10 re f q 100 0 0 40 0 40 cm /I Do Q /S sh",
        &[(10, image), (11, mesh.into_bytes()), (12, CAL22.into())],
    );
    let mut options = ifpdf_render::Options::new(288);
    options.threads = 1;
    let (_, one) = black_of(&bytes, &options);
    let at = |row: usize, x: usize| one[row * width + x];
    assert_eq!(at(20, 50), 102.0, "the explicit strip");
    // The sample at (34, 0) of the image is 102, the mesh is 0.4 at its column 160.
    for (name, row, x, slack) in [
        ("fill", 60, 50, 1.0),
        ("image", 80, 34, 1.0),
        ("mesh", 300, 160, 2.0),
    ] {
        let value = at(row, x);
        let want = 255.0 * 0.4f64.powf(2.2);
        assert!((value - want).abs() <= slack, "{name}: {value} for {want}");
    }
    options.threads = 4;
    assert!(black_of(&bytes, &options).1 == one, "four threads");

    let window = |y: i32, height: u32| ifpdf_render::Window {
        x: 0,
        y,
        width: width as u32,
        height,
    };
    let doc = std::sync::Arc::new(common::open(&bytes));
    let kept = ifpdf_render::KeptDocument::new(doc.clone(), u64::MAX);
    let page = doc.page(1).expect("page").expect("the page is readable");
    for (y, height) in [(0, 200u32), (40, 320)] {
        for threads in [1, 4] {
            options.threads = threads;
            options.window = Some(window(y, height));
            options.kept = Some(kept.clone());
            let served = ifpdf_render::render(&doc, &page, &options).expect("own render");
            options.kept = None;
            let rows = y as usize * width..(y as usize + height as usize) * width;
            let (fresh, black) = black_of(&bytes, &options);
            assert!(black == one[rows], "window {y}, {threads} threads");
            assert!(
                common::plates_hash(&common::to_gsref(&served.plates))
                    == common::plates_hash(&common::to_gsref(&fresh.plates)),
                "kept, window {y}, {threads} threads"
            );
        }
    }
    assert!(kept.stats().prepared_hits > 0, "{:?}", kept.stats());
}
