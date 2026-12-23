//! `TK` set by `gs` inside a text object is ignored (ISO 32000-2 §9.3.8), so t5_in, t5_mid
//! and t5_after render as t5_def, plates byte for byte; gs mode applies it at once, so
//! there t5_in and t5_after render as t5_out. The record
//! [`ifpdf_render::TK_IN_TEXT_BY_STANDARD`] carries the count. No gs here: the set rows of
//! `transparency.rs` compare with gs.
mod common;
#[path = "transparency/t5.rs"]
mod t5;

fn render(name: &str, ppi: u32, gs_mode: bool) -> (String, Vec<String>) {
    let pdf = t5::scene(name);
    let doc = common::open(&pdf);
    let page = doc.page(1).expect("page").expect("page reads");
    let mut options = ifpdf_render::Options::new(ppi);
    options.profiles = common::Set::Gsref.render();
    options.gs_mode = gs_mode;
    let r = ifpdf_render::render(&doc, &page, &options).expect("render");
    if gs_mode {
        assert_eq!(r.spent.tk_in_text, 0, "{name}: gs mode count");
    }
    let records = r
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.clone())
        .collect();
    (common::plates_hash(&common::to_gsref(&r.plates)), records)
}

#[test]
fn standard_ignores_tk_inside_text_object() {
    for ppi in [72, 300] {
        let (def, _) = render("t5_def", ppi, false);
        let (out, _) = render("t5_out", ppi, false);
        assert_ne!(def, out, "{ppi} ppi: the scene tells TK true from false");
        for name in ["t5_in", "t5_mid", "t5_after"] {
            assert_eq!(
                render(name, ppi, false).0,
                def,
                "{name} = t5_def at {ppi} ppi"
            );
        }
    }
}

#[test]
fn gs_mode_applies_tk_at_once() {
    for ppi in [72, 300] {
        let (out, _) = render("t5_out", ppi, true);
        for name in ["t5_in", "t5_after"] {
            assert_eq!(
                render(name, ppi, true).0,
                out,
                "{name} = t5_out at {ppi} ppi, gs mode"
            );
        }
    }
}

#[test]
fn record_carries_the_count() {
    let tk = |records: &[String]| {
        records
            .iter()
            .filter(|t| t.starts_with(ifpdf_render::TK_IN_TEXT_BY_STANDARD))
            .cloned()
            .collect::<Vec<_>>()
    };
    let (_, records) = render("t5_in", 72, false);
    assert_eq!(
        tk(&records),
        vec![format!("{}1", ifpdf_render::TK_IN_TEXT_BY_STANDARD)]
    );
    assert!(tk(&render("t5_def", 72, false).1).is_empty(), "t5_def");
    for name in ["t5_in", "t5_mid", "t5_after"] {
        assert!(tk(&render(name, 72, true).1).is_empty(), "{name}, gs mode");
    }
}
