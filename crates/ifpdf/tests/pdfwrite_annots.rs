//! The `pdfwrite` annotation keys. The expectations are triples 'kept / stamped / removed' by the
//! appearance numbers of the gs measurements, except the classes 'by the standard' (`/OC`, popup,
//! links) — those by our rule. The inputs are the `ifpdf-content` synthetics module without edits:
//! appearance N is the fill `N/64 0.5 0.25 rg`.
//!

#[path = "../../ifpdf-content/tests/edit_annots_inputs/mod.rs"]
mod inputs;

mod common;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

use common::{dir, raw_pdf};
use ifpdf::{GsEnv, run};
use ifpdf_model::{Body, Dict, Document, ObjId, Object};
use inputs::{Doc, Input, TYPES};

/// Set D: the subtypes that gs without keys leaves as annotations (§1 item 1).
const D: [&str; 18] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Stamp",
    "Ink",
    "FileAttachment",
    "Sound",
    "Popup",
    "Movie",
    "TrapNet",
];

struct Ran {
    code: i32,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite …` in process; `{d}` in the arguments is the test folder.
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    let dir = d.to_str().expect("UTF-8 path");
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into()];
    all.extend(args.iter().map(|a| OsString::from(a.replace("{d}", dir))));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn write(d: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(d.join(name), bytes).expect("write the input");
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn resolve(doc: &Document, object: Option<&Object>) -> Option<Object> {
    match object? {
        Object::Ref(id) => match &doc.get(*id).ok()??.body {
            Body::Object(o) => Some(o.clone()),
            Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

fn dict(doc: &Document, object: Option<&Object>) -> Option<Dict> {
    match resolve(doc, object)? {
        Object::Dict(d) => Some(d),
        _ => None,
    }
}

/// The appearance number by the fill `N/64 0.5 0.25 rg` of the stream `id`.
fn view(doc: &Document, id: ObjId) -> Option<u32> {
    let parsed = doc.get(id).ok()??;
    let Body::Stream(s) = &parsed.body else {
        return None;
    };
    let text = std::str::from_utf8(s.data.as_ref()).ok()?;
    let (r, rest) = text.split_once(' ')?;
    if !rest.starts_with("0.5 0.25 rg") {
        return None;
    }
    Some((r.parse::<f64>().ok()? * 64.0).round() as u32)
}

/// Outcome of the output: the appearances of kept annotations, the stamped appearances (in the
/// `/XObject` of the pages), the subtypes and `/Rect` of annotations by page, whether there is an
/// `/AcroForm`.
#[derive(Debug, Default, PartialEq)]
struct Fate {
    kept: BTreeSet<u32>,
    stamped: BTreeSet<u32>,
    annots: Vec<(usize, String, String)>,
    acroform: bool,
}

fn fate(bytes: &[u8]) -> Fate {
    let doc = common::open(bytes);
    let mut f = Fate {
        acroform: doc.catalog().contains_key(b"AcroForm"),
        ..Fate::default()
    };
    for n in 1..=doc.page_count() {
        let page = doc.page(n).expect("page").expect("page");
        let items = match resolve(&doc, page.dict().get(b"Annots")) {
            Some(Object::Array(items)) => items,
            _ => Vec::new(),
        };
        for item in &items {
            let Some(a) = dict(&doc, Some(item)) else {
                continue;
            };
            let subtype = a
                .get(b"Subtype")
                .and_then(Object::as_name)
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .unwrap_or_default();
            let rect = format!("{:?}", a.get(b"Rect"));
            f.annots.push((n, subtype, rect));
            let ap = dict(&doc, a.get(b"AP"));
            match ap.as_ref().and_then(|ap| ap.get(b"N")) {
                Some(Object::Ref(id)) => f.kept.extend(view(&doc, *id)),
                Some(Object::Dict(states)) => {
                    for (_, v) in states.iter() {
                        if let Some(id) = v.as_ref_id() {
                            f.kept.extend(view(&doc, id));
                        }
                    }
                }
                _ => {}
            }
        }
        let resources = dict(&doc, page.dict().get(b"Resources"));
        let xobjects = resources.and_then(|r| dict(&doc, r.get(b"XObject")));
        for (_, v) in xobjects.iter().flat_map(|x| x.iter()) {
            if let Some(id) = v.as_ref_id() {
                f.stamped.extend(view(&doc, id));
            }
        }
    }
    f
}

fn set(views: &[u32]) -> BTreeSet<u32> {
    views.iter().copied().collect()
}

/// Appearances `types` (appearance N is the subtype `TYPES[N - 1]`) from D or outside D.
fn types_views(in_d: bool) -> Vec<u32> {
    (1..=TYPES.len() as u32)
        .filter(|&i| D.contains(&TYPES[i as usize - 1]) == in_d)
        .collect()
}

/// Code 0, no `/AcroForm`; kept and stamped — `kept`, `stamped`.
fn expect(d: &Path, args: &[&str], kept: &[u32], stamped: &[u32]) -> Vec<u8> {
    let _ = std::fs::remove_file(d.join("o.pdf"));
    let mut all = args.to_vec();
    all.extend(["-o", "{d}/o.pdf"]);
    let label = args.join(" ");
    let input = all.remove(args.len() - 1);
    all.push(input);
    let r = pdfwrite(d, &all);
    assert_eq!(r.code, 0, "{label}: {}", r.err);
    let out = read(d, "o.pdf");
    let f = fate(&out);
    assert_eq!(f.kept, set(kept), "{label}: kept");
    assert_eq!(f.stamped, set(stamped), "{label}: stamped");
    assert!(!f.acroform, "{label}: /AcroForm in the output");
    out
}

/// A Pr7 case: keys, input, appearances of kept and stamped.
type Case<'a> = (Vec<&'a str>, &'a str, Vec<u32>, Vec<u32>);

/// Pr7: keys → fields (`keep`, `stamp`, `purpose`) by the triples of §1 items 1, 3–5, §3 items
/// 1–3, 6. Rollback 3 (`-dPrinted=false` does not reach `purpose`) — `flags` with the screen is
/// red.
#[test]
fn keys_to_fields() {
    let d = dir("pw-annots-keys");
    for (name, input) in [
        ("types", inputs::types()),
        ("flags", inputs::flags_with(false)),
        ("popup", inputs::popup()),
        ("pairs", inputs::pairs()),
        ("acro", inputs::acro()),
    ] {
        write(&d, &format!("{name}.pdf"), &input.bytes);
    }
    let all: Vec<u32> = (1..=TYPES.len() as u32).collect();
    let (t_d, t_out) = (types_views(true), types_views(false));
    let pre = "-dPreserveAnnots=false";
    let scr = "-dPrinted=false";
    let off = "-dShowAnnots=false";
    // (keys, input, kept, stamped). A key without a value is the default (the operation
    // is turned on by any of the four keys).
    let cases: Vec<Case<'_>> = vec![
        // §1 item 1: D stay, other visible ones are stamped.
        (
            vec!["-dPreserveAnnots=true"],
            "types",
            t_d.clone(),
            t_out.clone(),
        ),
        (
            vec!["-dShowAcroForm=true"],
            "types",
            t_d.clone(),
            t_out.clone(),
        ),
        // §1 item 3: all visible ones are stamped.
        (vec![pre], "types", vec![], all.clone()),
        (vec![scr], "types", t_d.clone(), t_out.clone()),
        (vec![pre, scr], "types", vec![], all.clone()),
        // §1 item 5: neither annotations nor appearances.
        (vec![off], "types", vec![], vec![]),
        // §1 item 3: print — `Print` and not `Hidden` (widgets 8, 11, 13, 14).
        (
            vec!["-dPreserveAnnots=true"],
            "flags",
            (1..=7).collect(),
            vec![8, 11, 13, 14],
        ),
        (vec![pre], "flags", vec![], vec![1, 4, 6, 7, 8, 11, 13, 14]),
        // §1 item 4: screen — not `Hidden` and not `NoView`.
        (
            vec![scr],
            "flags",
            (1..=7).collect(),
            vec![8, 9, 12, 13, 14],
        ),
        (
            vec![pre, scr],
            "flags",
            vec![],
            vec![1, 2, 5, 6, 7, 8, 9, 12, 13, 14],
        ),
        (vec![off], "flags", vec![], vec![]),
        // §3 item 1: closed popups.
        (
            vec!["-dShowAcroForm=true"],
            "popup",
            vec![1, 2, 3, 4],
            vec![],
        ),
        (vec![pre], "popup", vec![], vec![3]),
        (vec![scr], "popup", vec![1, 2, 3, 4], vec![]),
        (vec![pre, scr], "popup", vec![], vec![3, 4]),
        (vec![off], "popup", vec![], vec![]),
        // §3 items 2–3, 5; the popup 6 of the departed `Polygon` — by our rule (T9). 9, hidden by
        // `Invisible`, is not stamped (ISO 32000-2 Table 167).
        (
            vec!["-dPreserveAnnots=true"],
            "pairs",
            vec![7, 8, 10, 11],
            vec![5, 6],
        ),
        (vec![pre], "pairs", vec![], vec![5, 6, 7, 8, 10, 11]),
        (vec![scr], "pairs", vec![7, 8, 10, 11], vec![5, 6]),
        (vec![off], "pairs", vec![], vec![]),
        // §3 item 6: an `/AcroForm` without widgets is removed.
        (vec!["-dPreserveAnnots=true"], "acro", vec![], vec![]),
        (vec![pre], "acro", vec![], vec![]),
        (vec!["-dShowAcroForm=false"], "acro", vec![], vec![]),
    ];
    for (keys, input, kept, stamped) in &cases {
        let mut args = keys.clone();
        let path = format!("{{d}}/{input}.pdf");
        args.push(&path);
        expect(&d, &args, kept, stamped);
    }
    // §1 item 6: `-dShowAcroForm=false` — the same bytes as with `true`.
    for input in ["types", "flags", "popup", "pairs", "acro"] {
        let path = format!("{{d}}/{input}.pdf");
        let on = pdfwrite(&d, &["-dShowAcroForm=true", "-o", "{d}/t.pdf", &path]);
        let off = pdfwrite(&d, &["-dShowAcroForm=false", "-o", "{d}/f.pdf", &path]);
        assert_eq!(
            (on.code, off.code),
            (0, 0),
            "{input}: {} {}",
            on.err,
            off.err
        );
        assert!(read(&d, "t.pdf") == read(&d, "f.pdf"), "{input}: bytes");
    }
}

/// Pr8: without keys — a copy: the same annotations (subtype and `/Rect` by page) and `/AcroForm`;
/// a document without annotations outside D and without `/AcroForm` with `-dPreserveAnnots=true` —
/// bytes as without the key.
#[test]
fn no_keys_copy() {
    let d = dir("pw-annots-copy");
    let types = inputs::types();
    write(&d, "types.pdf", &types.bytes);
    let r = pdfwrite(&d, &["-o", "{d}/o.pdf", "{d}/types.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let (before, after) = (fate(&types.bytes), fate(&read(&d, "o.pdf")));
    assert!(before.acroform && after.acroform, "/AcroForm");
    assert_eq!(after.annots, before.annots, "annotations");
    assert_eq!(after.kept, before.kept);
    write(&d, "order.pdf", &inputs::order().bytes);
    let plain = pdfwrite(&d, &["-o", "{d}/a.pdf", "{d}/order.pdf"]);
    let keyed = pdfwrite(
        &d,
        &["-dPreserveAnnots=true", "-o", "{d}/b.pdf", "{d}/order.pdf"],
    );
    assert_eq!(
        (plain.code, keyed.code),
        (0, 0),
        "{}{}",
        plain.err,
        keyed.err
    );
    assert!(
        read(&d, "a.pdf") == read(&d, "b.pdf"),
        "bytes with the key ≠ without the key"
    );
}

/// Pr9: the removed is unreachable — the output has no widget field and no annotation dictionaries.
/// Rollback 2 (the `strip` flag does not reach `save`) — red.
#[test]
fn removed_not_written() {
    let d = dir("pw-annots-strip");
    write(&d, "types.pdf", &inputs::types().bytes);
    let all: Vec<u32> = (1..=TYPES.len() as u32).collect();
    let out = expect(&d, &["-dPreserveAnnots=false", "{d}/types.pdf"], &[], &all);
    for (number, raw) in common::raws(&out) {
        let text = String::from_utf8_lossy(&raw);
        assert!(
            !text.contains("/T (w"),
            "{number}: the field widget is written"
        );
        assert!(
            !text.contains("/Type /Annot"),
            "{number}: the annotation dictionary is written"
        );
    }
}

/// The §4 input: `Square` (`/F 4`), `Polygon` (`/F 4`), `Polygon` (`/F 0`); appearances `base`,
/// `base + 2`, `base + 4`. With `widget` instead of `Square` — a printable widget of a field with
/// an appearance.
fn ab(base: u32, widget: bool) -> Input {
    let mut d = Doc::new();
    let first = if widget { "Widget" } else { "Square" };
    let field = if widget { "/FT /Tx /T (f) " } else { "" };
    for (k, (subtype, f)) in [(first, 4), ("Polygon", 4), ("Polygon", 0)]
        .into_iter()
        .enumerate()
    {
        if widget && k == 2 {
            break;
        }
        let v = base + 2 * k as u32;
        let ap = d.ap(v, "");
        let n = d.annot(
            format!(
                "<< /Type /Annot /Subtype /{subtype} /Rect {} /F {f} {field}/AP << /N {ap} 0 R >> >>",
                inputs::rect(k as u32 + 1)
            ),
            subtype,
            Some(v),
            true,
        );
        if subtype == "Widget" {
            d.fields.push(n);
        }
    }
    d.build("")
}

/// Pr10: key position (§4 item 1). Rollback 5 (`PreserveAnnots` not in `INPUT_KEYS`) —
/// red.
#[test]
fn key_position() {
    let d = dir("pw-annots-position");
    write(&d, "a.pdf", &ab(5, false).bytes);
    write(&d, "b.pdf", &ab(21, false).bytes);
    // Before both inputs — the triples of both.
    let r = pdfwrite(
        &d,
        &[
            "-dPreserveAnnots=false",
            "-o",
            "{d}/o.pdf",
            "{d}/a.pdf",
            "{d}/b.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let f = fate(&read(&d, "o.pdf"));
    assert_eq!((f.kept, f.stamped), (set(&[]), set(&[5, 7, 21, 23])));
    // Between the inputs — the parts have different values.
    for (key, name) in [
        ("-dPreserveAnnots=false", "PreserveAnnots"),
        ("-dShowAnnots=false", "ShowAnnots"),
        ("-dPrinted=false", "Printed"),
    ] {
        let _ = std::fs::remove_file(d.join("o.pdf"));
        let r = pdfwrite(&d, &["-o", "{d}/o.pdf", "{d}/a.pdf", key, "{d}/b.pdf"]);
        assert_eq!(r.code, 1, "{key}");
        assert_eq!(
            r.err,
            format!("Error: switch.unsupported: -d{name}: annotation keys differ between inputs\n"),
            "{key}"
        );
        assert!(!d.join("o.pdf").exists(), "{key}: the file is written");
    }
    // After the last input — the values do not change.
    let after = pdfwrite(
        &d,
        &["-o", "{d}/x.pdf", "{d}/a.pdf", "-dPreserveAnnots=false"],
    );
    let before = pdfwrite(
        &d,
        &["-dPreserveAnnots=true", "-o", "{d}/y.pdf", "{d}/a.pdf"],
    );
    assert_eq!(
        (after.code, before.code),
        (0, 0),
        "{}{}",
        after.err,
        before.err
    );
    assert!(read(&d, "x.pdf") == read(&d, "y.pdf"), "bytes");
    let f = fate(&read(&d, "x.pdf"));
    assert_eq!((f.kept, f.stamped), (set(&[5]), set(&[7])));
    let r = pdfwrite(
        &d,
        &["-o", "{d}/z.pdf", "{d}/a.pdf", "-dShowAcroForm=false"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
}

/// Pr11: widgets of the second input (§4 item 3). Rollback 6 (no R8 refusal) — red.
#[test]
fn widgets_of_second_input() {
    let d = dir("pw-annots-widgets");
    write(&d, "w1.pdf", &ab(5, true).bytes);
    write(&d, "w2.pdf", &ab(21, true).bytes);
    let r = pdfwrite(
        &d,
        &[
            "-dPreserveAnnots=true",
            "-o",
            "{d}/o.pdf",
            "{d}/w1.pdf",
            "{d}/w2.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    // The operation removes `/AcroForm`: no line about widgets left without a form.
    let silent =
        |err: &str| !err.contains("edit.page_widgets") && !err.contains("transfer.widget_dropped");
    assert!(silent(&r.err), "{}", r.err);
    // The fields are renamed for the join, and the output has none.
    let renamed = "pdfwrite.join_fields";
    assert!(!r.err.contains(renamed), "{}", r.err);
    let o = read(&d, "o.pdf");
    let f = fate(&o);
    assert!(f.annots.is_empty() && !f.acroform, "{f:?}");
    // Each file is stamped as it is alone.
    let alone = pdfwrite(
        &d,
        &["-dPreserveAnnots=true", "-o", "{d}/one.pdf", "{d}/w2.pdf"],
    );
    assert_eq!(alone.code, 0, "{}", alone.err);
    let one = fate(&read(&d, "one.pdf")).stamped.len();
    assert!(one > 0);
    assert_eq!(f.stamped.len(), 2 * one, "{f:?}");
    // `-dShowAnnots=false`: gs removes them too — no refusal.
    let r = pdfwrite(
        &d,
        &[
            "-dShowAnnots=false",
            "-o",
            "{d}/o.pdf",
            "{d}/w1.pdf",
            "{d}/w2.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let f = fate(&read(&d, "o.pdf"));
    assert!(
        f.annots.is_empty() && f.stamped.is_empty() && !f.acroform,
        "{f:?}"
    );
    // Without keys — a copy with the widgets of both files.
    let r = pdfwrite(&d, &["-o", "{d}/c.pdf", "{d}/w1.pdf", "{d}/w2.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(silent(&r.err) && r.err.contains(renamed), "{}", r.err);
    let c = read(&d, "c.pdf");
    let f = fate(&c);
    assert!(f.kept.contains(&5), "{f:?}");
    assert!(f.acroform);
    let count = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .matches("/Subtype /Widget")
            .count()
    };
    let inputs = count(&read(&d, "w1.pdf")) + count(&read(&d, "w2.pdf"));
    assert_eq!(count(&c), inputs);
}

/// Whether a form XObject of the file has `text` in its content.
fn form_shows(bytes: &[u8], text: &str) -> bool {
    let doc = common::open(bytes);
    (1..100).any(|number| {
        let Ok(Some(parsed)) = doc.get(ifpdf_model::ObjId::new(number, 0)) else {
            return false;
        };
        let ifpdf_model::Body::Stream(stream) = &parsed.body else {
            return false;
        };
        let mut content = Vec::new();
        let mut work = ifpdf_model::filter::Work::new(1 << 20);
        let read = doc.decode(stream, 1 << 20, &mut work, |chunk| {
            content.extend_from_slice(chunk)
        });
        read.is_ok()
            && stream.dict.get(b"Subtype").is_some()
            && String::from_utf8_lossy(&content).contains(text)
    })
}

/// Pr12: refusals — a text field without an appearance whose `/DA` names a `/Pattern` space (the
/// render has a record for it) and `/PreserveAnnotTypes`. The same field without that `/DA`, its
/// value on its parent alone, is written with the value.
#[test]
fn refusals() {
    let d = dir("pw-annots-refusals");
    let field = |da: &str| {
        let mut input = inputs::Doc::new();
        let parent = input.add(b"<< /FT /Tx /T (f) /V (Abc) /Kids [6 0 R] >>".to_vec());
        let keys = format!("/FT /Tx /Parent {parent} 0 R /MK << /BG [0 1 0] >> {da}");
        let widget = input.annot(
            format!("<< /Type /Annot /Subtype /Widget /F 4 /Rect [40 40 160 60] {keys} >>"),
            "Widget",
            None,
            true,
        );
        assert_eq!(widget, 6);
        input.build("").bytes
    };
    write(&d, "parent.pdf", &field(""));
    let r = pdfwrite(
        &d,
        &[
            "-dPreserveAnnots=false",
            "-o",
            "{d}/parent-o.pdf",
            "{d}/parent.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        form_shows(&read(&d, "parent-o.pdf"), "<416263> Tj"),
        "the value (Abc) is not in the output"
    );
    write(&d, "lost.pdf", &field("/DA (/Pattern cs /Helv 10 Tf)"));
    let r = pdfwrite(
        &d,
        &["-dPreserveAnnots=false", "-o", "{d}/o.pdf", "{d}/lost.pdf"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.starts_with("Error: annots.own_view: "), "{}", r.err);
    assert!(!d.join("o.pdf").exists());
    let r = pdfwrite(
        &d,
        &[
            "-o",
            "{d}/o.pdf",
            "-c",
            "/PreserveAnnotTypes [/Square] def",
            "-f",
            "{d}/lost.pdf",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    // `-c` with definitions is not parsed.
    assert!(
        r.err
            .starts_with("Error: postscript.unsupported: -c /PreserveAnnotTypes"),
        "{}",
        r.err
    );
    assert!(!d.join("o.pdf").exists());
}

/// Pr13: the operation warning — a `Warning:` line with the input label.
#[test]
fn warnings_of_operation() {
    let d = dir("pw-annots-warn");
    write(&d, "needapp.pdf", &inputs::needapp().bytes);
    let r = pdfwrite(
        &d,
        &[
            "-dPreserveAnnots=false",
            "-o",
            "{d}/o.pdf",
            "{d}/needapp.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let label = format!("{}/needapp.pdf", d.display());
    let line = format!("Warning: annots.need_appearances: {label}: ");
    assert!(r.err.contains(&line), "{}", r.err);
}

/// Pr14: `%d` — a file per page; the keys are those of the input of the page (§4 item 4).
#[test]
fn page_files() {
    let d = dir("pw-annots-pages");
    write(&d, "a.pdf", &ab(5, false).bytes);
    write(&d, "b.pdf", &ab(21, false).bytes);
    // Two pages with annotations outside D: a merge without keys — a copy.
    let r = pdfwrite(&d, &["-o", "{d}/ab.pdf", "{d}/a.pdf", "{d}/b.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let r = pdfwrite(
        &d,
        &["-o", "{d}/p%d.pdf", "-dPreserveAnnots=false", "{d}/ab.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let (one, two) = (fate(&read(&d, "p1.pdf")), fate(&read(&d, "p2.pdf")));
    assert_eq!((one.kept, one.stamped), (set(&[]), set(&[5, 7])));
    assert_eq!((two.kept, two.stamped), (set(&[]), set(&[21, 23])));
    let r = pdfwrite(
        &d,
        &[
            "-o",
            "{d}/q%d.pdf",
            "{d}/a.pdf",
            "-dPreserveAnnots=false",
            "{d}/b.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let (one, two) = (fate(&read(&d, "q1.pdf")), fate(&read(&d, "q2.pdf")));
    assert_eq!((one.kept, one.stamped), (set(&[5]), set(&[7])));
    assert_eq!((two.kept, two.stamped), (set(&[]), set(&[21, 23])));
}

/// Pr15: a printable widget without `/FT` and `/T` with `-dPreserveAnnots=true`. Code 0, the
/// file written with no annotation and nothing stamped.
///
///
#[test]
fn widget_without_field_keys() {
    let d = dir("pw-annots-bare-widget");
    let mut doc = Doc::new();
    let ap = doc.ap(5, "");
    doc.annot(
        format!(
            "<< /Type /Annot /Subtype /Widget /Rect [10 10 30 30] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Widget",
        Some(5),
        true,
    );
    write(&d, "bare.pdf", &doc.build("").bytes);
    let r = pdfwrite(
        &d,
        &["-dPreserveAnnots=true", "-o", "{d}/o.pdf", "{d}/bare.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let out = fate(&read(&d, "o.pdf"));
    assert!(
        out.annots.is_empty() && out.kept.is_empty() && out.stamped.is_empty(),
        "{:?} {:?} {:?}",
        out.annots,
        out.kept,
        out.stamped
    );
}

/// Each annotation key on a page with no `/MediaBox` and no `/Annots`: written, the page
/// dictionary as in the input (the key path reads no page model there).
#[test]
fn page_without_media_box() {
    let d = dir("pwa-nomedia");
    let page = "<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 4 0 R >>";
    let bytes = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        page.to_owned(),
        "<< /Length 18 >>\nstream\n0 g 0 0 10 10 re f\nendstream".to_owned(),
    ]);
    write(&d, "in.pdf", &bytes);
    let body = |bytes: &[u8]| {
        let doc = Document::open(
            ifpdf_model::Bytes::from(bytes.to_vec()),
            &Default::default(),
        )
        .expect("opens");
        doc.get(ObjId::new(3, 0))
            .expect("reads")
            .map(|parsed| parsed.body.clone())
    };
    for key in ["-dPreserveAnnots=false", "-dShowAnnots=false"] {
        let r = pdfwrite(&d, &[key, "-o", "{d}/out.pdf", "{d}/in.pdf"]);
        assert_eq!(r.code, 0, "{key}: {}", r.err);
        assert_eq!(body(&read(&d, "out.pdf")), body(&bytes), "{key}");
    }
}

/// A page 200 × 200 pt with a tinted background and black text under one annotation
/// `annot`.
fn own_page(annot: &str) -> Vec<u8> {
    let content = "0.2 0 0 0 k 0 0 200 200 re f 0 0 0 1 k BT /H 20 Tf 20 100 Td (AB) Tj ET";
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /H << \
         /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R \
         /Annots [5 0 R] >>"
            .to_string(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ),
        format!("<< /Type /Annot {annot} /F 4 >>"),
    ])
}

/// `png16m` at 72 ppi of `{d}/name`.
fn png16m(d: &Path, name: &str) -> Vec<u8> {
    let dir = d.to_str().expect("UTF-8 path");
    let args: Vec<OsString> = [
        "-q".to_string(),
        "-sDEVICE=png16m".to_string(),
        "-r72".to_string(),
        "-o".to_string(),
        format!("{dir}/{name}.png"),
        format!("{dir}/{name}"),
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &args,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    assert_eq!(code, 0, "{name}: {}", String::from_utf8_lossy(&err));
    read(d, &format!("{name}.png"))
}

/// `pdfwrite -dPreserveAnnots=false` writes an own appearance as the render draws it: the flattened
/// file's `png16m` at 72 ppi equals the input's, tolerance 0 (the engine's PNG writer is
/// deterministic, so equal pixels are equal bytes), for a `Highlight` (a group piece composited by
/// Multiply over the page) and a `FreeText` with text (its font found, direct in `/DR`). Under
/// `-dPDFSTOPONERROR` the `FreeText` with text exits 0, a `FreeText` with a `/CL` of 5 numbers
/// (`ft_cl5`) flattens with exit 0 and stops with exit 1 (`pw_stop` = `gs_stop`). Catches a group
/// written without its blend, a text written at another place or in another font, the stop check
/// not following the run or refusing text.
#[test]
fn own_appearances_are_written_as_drawn() {
    let d = dir("pw-annots-own");
    let text = "/Subtype /FreeText /Contents (Hy) /Border [0 0 2] /Rect [40 40 160 160] \
                /DR << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
                /Encoding /WinAnsiEncoding >> >> >> /DA (/Helv 12 Tf 0 0 1 rg)";
    let cases = [
        (
            "highlight",
            "/Subtype /Highlight /Rect [10 90 190 130] /QuadPoints [10 130 190 130 10 90 190 90] \
             /C [1 1 0]"
                .to_string(),
        ),
        ("freetext", text.to_string()),
        (
            "stamp",
            "/Subtype /Stamp /Name /Approved /Rect [10 60 200 110]".to_string(),
        ),
    ];
    for (name, annot) in &cases {
        let input = format!("{name}.pdf");
        write(&d, &input, &own_page(annot));
        let flat = format!("{name}_flat.pdf");
        let r = pdfwrite(
            &d,
            &[
                "-dPreserveAnnots=false",
                "-o",
                &format!("{{d}}/{flat}"),
                &format!("{{d}}/{input}"),
            ],
        );
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        assert!(
            png16m(&d, &input) == png16m(&d, &flat),
            "{name}: the flattened page renders otherwise"
        );
    }
    let cl5 = format!("{text} /C [1 1 0] /CL [50 50 100 100 120]");
    write(&d, "cl5.pdf", &own_page(&cl5));
    for (input, stop, code) in [
        ("freetext.pdf", true, 0),
        ("cl5.pdf", false, 0),
        ("cl5.pdf", true, 1),
    ] {
        let mut args = vec!["-dPreserveAnnots=false", "-o", "{d}/o.pdf"];
        if stop {
            args.push("-dPDFSTOPONERROR");
        }
        let path = format!("{{d}}/{input}");
        args.push(&path);
        let r = pdfwrite(&d, &args);
        assert_eq!(r.code, code, "{input} stop {stop}: {}", r.err);
    }
}

/// The font of the appearance the engine would draw for an annotation without `/AP` is no font of
/// the input for the font conditions: `pdfwrite` keeps the annotation, draws nothing of it, and
/// does not refuse `-sFONTPATH`. Where the engine draws it — a raster device, `pdfwrite` that draws
/// the annotations into the page — it is one (gs takes it from the path, measure `s381_fontpath`),
/// but not with `-dShowAnnots=false`.
#[test]
fn font_of_an_own_appearance_is_no_condition() {
    let d = dir("pw-annots-fontpath");
    let annot = "<< /Type /Annot /Subtype /FreeText /Contents (Hy) /DA (/Helv 12 Tf 0 g) \
                 /Rect [40 40 160 160] /F 4 >>";
    let bytes = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Annots [4 0 R] >>"
            .to_string(),
        annot.to_string(),
    ]);
    write(&d, "in.pdf", &bytes);
    let r = pdfwrite(
        &d,
        &["-sFONTPATH=/nonexistent", "-o", "{d}/o.pdf", "{d}/in.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(fate(&read(&d, "o.pdf")).annots.len(), 1);
    for (keys, code) in [
        (&["-sDEVICE=png16m"][..], 1),
        (&["-dPreserveAnnots=false"], 1),
        (&["-sDEVICE=png16m", "-dShowAnnots=false"], 0),
    ] {
        let tail = ["-sFONTPATH=/nonexistent", "-o", "{d}/o2", "{d}/in.pdf"];
        let r = pdfwrite(&d, &[keys, &tail].concat());
        assert_eq!(r.code, code, "{keys:?}: {}", r.err);
        let refused = r.err.contains("Error: switch.unsupported: -sFONTPATH");
        assert_eq!(refused, code == 1, "{keys:?}: {}", r.err);
    }
}
