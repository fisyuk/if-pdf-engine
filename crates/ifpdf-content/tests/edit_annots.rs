//! The operation 'annotations of the document': the selection against the gs 10.08.0 `pdfwrite`
//! measurement, popups (T9), a model error, structure, the unreachable, determinism (two
//! processes).
//!
#[path = "edit_annots_inputs/mod.rs"]
mod inputs;

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::edit::annots::{self, Annotations, GsKeys, Purpose, Report, Types};
use ifpdf_content::{Flow, Font, Glyph, Interpreter, NoSink, Omitted, Options, Paint, Sink};
use ifpdf_cos::File;
use ifpdf_cos::testing::compare;
use ifpdf_model::{
    Body, Bytes, Document, EditOptions, ErrorKind, Layout, Limits, Name, ObjId, Object,
    SaveOptions, Warning,
};
use inputs::{Doc, Input, TYPES};

//
//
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

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("the input opens")
}

fn names(list: &[&str]) -> BTreeSet<Name> {
    list.iter().map(|name| Name::new(*name)).collect()
}

fn only(list: &[&str]) -> Types {
    Types::Only(names(list))
}

fn plan(keep: Types, stamp: Types) -> Annotations {
    Annotations {
        keep,
        stamp,
        purpose: Purpose::Print,
    }
}

/// The elements of the `/Annots` of the page `number` (after the edits).
fn annots(doc: &Document, number: usize) -> Vec<Object> {
    let page = doc.page(number).unwrap().unwrap();
    match page.dict().get(b"Annots") {
        None => Vec::new(),
        Some(Object::Array(items)) => items.clone(),
        Some(Object::Ref(id)) => match &doc.get(*id).unwrap().unwrap().body {
            Body::Object(Object::Array(items)) => items.clone(),
            other => panic!("/Annots: {other:?}"),
        },
        Some(other) => panic!("/Annots: {other:?}"),
    }
}

/// The reference numbers of the `/Annots` of page 1.
fn listed(doc: &Document) -> Vec<u32> {
    annots(doc, 1)
        .iter()
        .filter_map(Object::as_ref_id)
        .map(|id| id.num)
        .collect()
}

fn acroform(doc: &Document) -> bool {
    doc.catalog().contains_key(b"AcroForm")
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

fn body(doc: &Document, id: u32) -> Body {
    doc.get(ObjId::new(id, 0)).unwrap().unwrap().body.clone()
}

fn dict(doc: &Document, id: u32) -> ifpdf_model::Dict {
    match body(doc, id) {
        Body::Object(Object::Dict(dict)) => dict,
        other => panic!("{id}: {other:?}"),
    }
}

fn classic() -> SaveOptions {
    SaveOptions {
        layout: Layout::Classic,
        compress: false,
        ..SaveOptions::default()
    }
}

/// The outcome of a gs case: kept (numbers in `/Annots` order) and whether `/AcroForm` was removed;
/// the triple (kept, flattened: the numbers of the annotations whose appearance the page content
/// calls; the others removed); or a refusal with the code and the numbers in the list.
#[derive(Debug)]
enum Expect {
    Done { kept: Vec<u32>, acroform: bool },
    Stamped(Vec<u32>, Vec<u32>),
    Refused(&'static str, Vec<u32>),
}

/// The numbers of the streams of the appearance of the annotation `id`: `/AP /N` is a reference or
/// a dictionary of states.
fn views_of(doc: &Document, id: u32) -> BTreeSet<u32> {
    match dict(doc, id).get(b"AP") {
        Some(Object::Dict(ap)) => match ap.get(b"N") {
            Some(Object::Ref(view)) => BTreeSet::from([view.num]),
            Some(Object::Dict(states)) => states
                .iter()
                .filter_map(|(_, value)| value.as_ref_id().map(|v| v.num))
                .collect(),
            _ => BTreeSet::new(),
        },
        _ => BTreeSet::new(),
    }
}

/// The streams in the `/Resources /XObject` of page 1 (for the synthetic inputs it is empty).
fn page_xobjects(doc: &Document) -> BTreeSet<u32> {
    let page = doc.page(1).unwrap().unwrap();
    let resources = match page.dict().get(b"Resources") {
        Some(Object::Dict(dict)) => dict.clone(),
        Some(Object::Ref(id)) => dict(doc, id.num),
        _ => return BTreeSet::new(),
    };
    match resources.get(b"XObject") {
        Some(Object::Dict(xobjects)) => xobjects
            .iter()
            .filter_map(|(_, value)| value.as_ref_id().map(|v| v.num))
            .collect(),
        _ => BTreeSet::new(),
    }
}

/// The numbers of the input annotations whose subtype is in `kept`, in `/Annots` order.
fn kept_of(input: &Input, kept: &[&str]) -> Vec<u32> {
    input
        .annots
        .iter()
        .filter(|a| a.listed && kept.contains(&a.subtype.as_str()))
        .map(|a| a.id)
        .collect()
}

fn run_case(label: &str, input: &Input, keys: &GsKeys, expect: &Expect) {
    let mut doc = open(&input.bytes);
    let had_acroform = acroform(&doc);
    let before_listed = listed(&doc);
    let result = annots::apply(&mut doc, &Annotations::gs(keys), &EditOptions::default());
    match expect {
        Expect::Done {
            kept,
            acroform: removed,
        } => {
            let report = result.unwrap_or_else(|e| panic!("{label}: {e:?}"));
            assert_eq!(&listed(&doc), kept, "{label}: kept");
            assert_eq!(
                acroform(&doc),
                had_acroform && !removed,
                "{label}: /AcroForm"
            );
            assert_eq!(report.acroform_removed, had_acroform && *removed, "{label}");
            let dropped = before_listed.len() - kept.len();
            assert_eq!(
                report.dropped.values().sum::<usize>(),
                dropped,
                "{label}: removed"
            );
            assert_eq!(report.kept.values().sum::<usize>(), kept.len(), "{label}");
            assert!(report.stamped.is_empty() && report.stamped_empty.is_empty());
            assert_eq!(
                report.content_removed,
                dropped > 0 || report.acroform_removed,
                "{label}: content_removed"
            );
        }
        // The triple (b): kept, flattened (the appearance is called by the content), the others
        // removed.
        Expect::Stamped(kept, stamped) => {
            let source = open(&input.bytes);
            let report = result.unwrap_or_else(|e| panic!("{label}: {e:?}"));
            assert_eq!(&listed(&doc), kept, "{label}: kept");
            let drawn = page_xobjects(&doc);
            // An annotation without an appearance flattened inline (the border of a `Link`) calls
            // no form, so it is left out of both sets here; `kept` above (it left `/Annots`) and
            // `report.stamped` below are its checks.
            let got: BTreeSet<u32> = before_listed
                .iter()
                .copied()
                .filter(|id| !views_of(&source, *id).is_disjoint(&drawn))
                .collect();
            let want: BTreeSet<u32> = stamped
                .iter()
                .copied()
                .filter(|id| !views_of(&source, *id).is_empty())
                .collect();
            assert_eq!(got, want, "{label}: flattened");
            assert_eq!(
                report.stamped.values().sum::<usize>(),
                stamped.len(),
                "{label}: {report:?}"
            );
            assert_eq!(
                report.dropped.values().sum::<usize>()
                    + report.stamped_empty.values().sum::<usize>(),
                before_listed.len() - kept.len() - stamped.len(),
                "{label}: removed"
            );
            assert!(report.content_removed, "{label}");
        }
        Expect::Refused(code, ids) => {
            let error = result.expect_err(label);
            assert_eq!(error.kind, ErrorKind::Unsupported, "{label}");
            assert!(
                error.message.starts_with(&format!("{code}: ")),
                "{label}: {}",
                error.message
            );
            for id in ids {
                assert!(
                    error.message.contains(&format!("object {id} 0,")),
                    "{label}: {id}: {}",
                    error.message
                );
            }
            assert!(
                changed(&doc).is_empty(),
                "{label}: the document is as it was"
            );
            assert_eq!(listed(&doc), before_listed);
        }
    }
}

fn keys() -> GsKeys {
    GsKeys::default()
}

fn noshow() -> GsKeys {
    GsKeys {
        show: false,
        ..GsKeys::default()
    }
}

fn flat() -> GsKeys {
    GsKeys {
        preserve: false,
        ..GsKeys::default()
    }
}

fn types_list(list: &[&str]) -> Option<Vec<Name>> {
    Some(list.iter().map(|name| Name::new(*name)).collect())
}

/// The selection against gs (b): the cases without flattening as the measurement; with flattening
/// the triples (kept, flattened, removed) by appearance numbers, except the classes of the 'Rules'
/// (`/OC`, `Popup`, links); on the originals `flags`, `widgets`, `zero` a refusal.
#[test]
fn selection_matches_gs() {
    let all_inputs: Vec<(&str, Input)> = vec![
        ("types", inputs::types()),
        ("flags", inputs::flags()),
        ("widgets", inputs::widgets()),
        ("order", inputs::order()),
        ("popup", inputs::popup()),
        ("pairs", inputs::pairs()),
        ("acro", inputs::acro()),
        ("hidden", inputs::hidden()),
        ("preshid", inputs::preshid()),
    ];
    // §1 item 5, §3 item 6, 'Part 1' step 0 item 3: `-dShowAnnots=false`: neither annotations nor
    // `/AcroForm`.
    for (name, input) in &all_inputs {
        run_case(
            &format!("{name} -dShowAnnots=false"),
            input,
            &noshow(),
            &Expect::Done {
                kept: Vec::new(),
                acroform: true,
            },
        );
    }
    let get = |name: &str| {
        all_inputs
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, input)| input.clone())
            .unwrap()
    };
    let pres = GsKeys {
        preserve_types: types_list(&["Square", "Widget", "Link", "Text"]),
        ..GsKeys::default()
    };
    let show = GsKeys {
        show_types: types_list(&["Square", "Text", "Widget"]),
        ..GsKeys::default()
    };
    let screen = GsKeys {
        printed: false,
        ..GsKeys::default()
    };
    let flat_screen = GsKeys {
        preserve: false,
        printed: false,
        ..GsKeys::default()
    };
    let popup = get("popup");
    let pairs = get("pairs");
    let hidden = get("hidden");
    let preshid = get("preshid");
    let cases: Vec<(&str, Input, GsKeys, Expect)> = vec![
        // §1 item 1: D stay; `order`: `Square` and `Stamp` ∈ D.
        (
            "order without keys",
            get("order"),
            keys(),
            Expect::Done {
                kept: get("order").listed(),
                acroform: true,
            },
        ),
        // §3 item 1: all popups ∈ D stay.
        (
            "popup without keys",
            popup.clone(),
            keys(),
            Expect::Done {
                kept: popup.listed(),
                acroform: true,
            },
        ),
        // §3 item 6: an `/AcroForm` without widgets is removed even without keys.
        (
            "acro without keys",
            get("acro"),
            keys(),
            Expect::Done {
                kept: Vec::new(),
                acroform: true,
            },
        ),
        (
            "acro -dPreserveAnnots=false",
            get("acro"),
            flat(),
            Expect::Done {
                kept: Vec::new(),
                acroform: true,
            },
        ),
        // 'Part 1', step 0, item 1: D stay, those outside D (invisible) are removed; gs flattens a
        // `3D` with `/F 0`: the class 'by the standard: `3D`' (in ours it is not printed, by ISO
        // 32000-2 Table 167).
        (
            "hidden without keys",
            hidden.clone(),
            keys(),
            Expect::Done {
                kept: kept_of(&hidden, &D),
                acroform: true,
            },
        ),
        // Step 0, item 2: `Text`, `Link`, `Square` stay; the widget from the list does not.
        (
            "preshid /PreserveAnnotTypes",
            preshid.clone(),
            pres.clone(),
            Expect::Done {
                kept: kept_of(&preshid, &["Text", "Link", "Square"]),
                acroform: true,
            },
        ),
        // Step 0, item 2: without keys all 18 D stay (the invisible ones too).
        (
            "preshid without keys",
            preshid.clone(),
            keys(),
            Expect::Done {
                kept: kept_of(&preshid, &D),
                acroform: true,
            },
        ),
        // `-show` of the step 0 run: D stay, the others outside the list are removed, none
        // flattened.
        (
            "hidden /ShowAnnotTypes",
            hidden.clone(),
            show.clone(),
            Expect::Done {
                kept: kept_of(&hidden, &D),
                acroform: true,
            },
        ),
        (
            "preshid /ShowAnnotTypes",
            preshid.clone(),
            show.clone(),
            Expect::Done {
                kept: kept_of(&preshid, &D),
                acroform: true,
            },
        ),
        // Visible candidates (gs flattens them): a refusal of part 1.
        (
            "types without keys",
            get("types"),
            keys(),
            Expect::Stamped(
                kept_of(&get("types"), &D),
                get("types")
                    .annots
                    .iter()
                    .filter(|a| !D.contains(&a.subtype.as_str()))
                    .map(|a| a.id)
                    .collect(),
            ),
        ),
        // §1 item 3: a `Widget` with `/F 4`, `36`, `5`, `260` (appearances 8, 11, 13, 14) is
        // flattened; `Square` and `Link` ∈ D stay.
        (
            "flags without keys",
            get("flags"),
            keys(),
            Expect::Stamped(
                kept_of(&get("flags"), &D),
                [8, 11, 13, 14]
                    .iter()
                    .map(|place| get("flags").by_view(*place))
                    .collect(),
            ),
        ),
        // §3 item 1: at `-dPreserveAnnots=false` only 3 is flattened.
        (
            "popup -dPreserveAnnots=false",
            popup.clone(),
            flat(),
            Expect::Stamped(Vec::new(), vec![popup.by_view(3)]),
        ),
        // §3 item 1: and on screen, 3 and 4.
        (
            "popup -dPreserveAnnots=false -dPrinted=false",
            popup.clone(),
            flat_screen,
            Expect::Stamped(Vec::new(), vec![popup.by_view(3), popup.by_view(4)]),
        ),
        // §3 items 2, 5: without keys `Polygon` 5 and `Unknown1` 9 (`/F 5`) are flattened; in ours
        // the popup 6 of the departed `Polygon` is a candidate too (T9; gs keeps it alone: the
        // class 'by the standard: `Popup`').
        (
            "pairs without keys",
            pairs.clone(),
            keys(),
            Expect::Stamped(
                kept_of(&pairs, &D)
                    .into_iter()
                    .filter(|id| *id != pairs.by_view(6))
                    .collect(),
                // 9, a type the standard does not define with `Invisible`, leaves the file unstamped
                // (Table 167).
                vec![pairs.by_view(5), pairs.by_view(6)],
            ),
        ),
        // Step 0, item 4: `-dPrinted=false`: `/F 0` is visible on screen, everything outside D is
        // flattened.
        (
            "hidden -dPrinted=false",
            hidden.clone(),
            screen.clone(),
            Expect::Stamped(
                kept_of(&hidden, &D),
                hidden
                    .annots
                    .iter()
                    .filter(|a| !D.contains(&a.subtype.as_str()))
                    .map(|a| a.id)
                    .collect(),
            ),
        ),
        // §1 items 1, 9: without keys all widgets of `/Annots` are flattened (a checkbox `/AS
        // /Off`, a `Tx` without an appearance gets gs's own appearance, two children of a field, a
        // font from `/DR`); an orphan outside `/Annots` is not drawn (item 6).
        (
            "widgets without keys",
            get("widgets"),
            keys(),
            Expect::Refused(
                "annots.own_view",
                get("widgets")
                    .annots
                    .iter()
                    .filter(|a| a.listed && a.view.is_none())
                    .map(|a| a.id)
                    .collect(),
            ),
        ),
        // A variant without a `Tx` without an appearance: gs flattens appearances 2, 5, 6, 7 (step
        // 0 of part 2).
        (
            "widgets without Tx without an appearance, without keys",
            inputs::widgets_with(false),
            keys(),
            Expect::Stamped(
                Vec::new(),
                [2, 5, 6, 7]
                    .iter()
                    .map(|place| inputs::widgets_with(false).by_view(*place))
                    .collect(),
            ),
        ),
        // §3 item 7: appearance 12 (`/Rect` of zero width) gs draws without scaling: stamped
        // so; appearance 13 (`/BBox` of zero width) is not flattened.
        (
            "zero -dPreserveAnnots=false",
            inputs::zero(),
            flat(),
            Expect::Stamped(Vec::new(), vec![inputs::zero().by_view(12)]),
        ),
        (
            "zero without 12 -dPreserveAnnots=false",
            inputs::zero_without(&[12]),
            flat(),
            Expect::Stamped(Vec::new(), Vec::new()),
        ),
        // Step 0 of 'Part 2': `flags` at `-dPreserveAnnots=false`: a `Link` without an appearance
        // gets its own appearance drawn by gs; ours flattens it as the border the render draws
        // (before it a refusal, `annots.own_view`); without it 1, 4, 6, 7 and 8, 11, 13, 14 are
        // flattened.
        (
            "flags -dPreserveAnnots=false",
            get("flags"),
            flat(),
            Expect::Stamped(
                Vec::new(),
                [1, 4, 6, 7, 8, 11, 13, 14]
                    .iter()
                    .map(|place| get("flags").by_view(*place))
                    .chain([get("flags").by_subtype("Link")])
                    .collect(),
            ),
        ),
        (
            "flags without Link -dPreserveAnnots=false",
            inputs::flags_with(false),
            flat(),
            Expect::Stamped(
                Vec::new(),
                [1, 4, 6, 7, 8, 11, 13, 14]
                    .iter()
                    .map(|place| inputs::flags_with(false).by_view(*place))
                    .collect(),
            ),
        ),
        // `oc`, `-dPreserveAnnots=false`: 1, 2, 3 are flattened (in ours 1 is under `BDC /OC`).
        (
            "oc -dPreserveAnnots=false",
            inputs::oc(),
            flat(),
            Expect::Stamped(
                Vec::new(),
                [1, 2, 3]
                    .iter()
                    .map(|place| inputs::oc().by_view(*place))
                    .collect(),
            ),
        ),
        // §1 item 4: `-dPrinted=false`: a `Widget` with `/F 4`, `0`, without `/F`, `5`, `260`
        // (appearances 8, 9, 12, 13, 14) is flattened; `Square` and `Link` ∈ D stay.
        (
            "flags -dPrinted=false",
            get("flags"),
            screen,
            Expect::Stamped(
                kept_of(&get("flags"), &D),
                [8, 9, 12, 13, 14]
                    .iter()
                    .map(|place| get("flags").by_view(*place))
                    .collect(),
            ),
        ),
        // §3 item 3: `[/Square]`: `Square` 7 stayed, the others (and its popup 8) are flattened.
        (
            "pairs /PreserveAnnotTypes [/Square]",
            pairs.clone(),
            GsKeys {
                preserve_types: types_list(&["Square"]),
                ..GsKeys::default()
            },
            Expect::Stamped(
                vec![pairs.by_view(7)],
                [5, 6, 8, 10, 11]
                    .iter()
                    .map(|place| pairs.by_view(*place))
                    .collect(),
            ),
        ),
        // §3 item 3: `[/Text]`: `Text` 10 stayed, the others (and its popup 11) are flattened.
        (
            "pairs /PreserveAnnotTypes [/Text]",
            pairs.clone(),
            GsKeys {
                preserve_types: types_list(&["Text"]),
                ..GsKeys::default()
            },
            Expect::Stamped(
                vec![pairs.by_view(10)],
                [5, 6, 7, 8, 11]
                    .iter()
                    .map(|place| pairs.by_view(*place))
                    .collect(),
            ),
        ),
        // §3 item 2: `[/Popup]`: the parents 5, 7, 10 are flattened (gs `Unknown1` 9 too); the popups 6,
        // 8, 11 stay alone in gs, in ours by T9 they lose `keep` and are candidates too: the class
        // 'by the standard: `Popup`'.
        (
            "pairs /PreserveAnnotTypes [/Popup]",
            pairs.clone(),
            GsKeys {
                preserve_types: types_list(&["Popup"]),
                ..GsKeys::default()
            },
            Expect::Stamped(
                Vec::new(),
                [5, 6, 7, 8, 10, 11]
                    .iter()
                    .map(|place| pairs.by_view(*place))
                    .collect(),
            ),
        ),
        // gs draws nothing for a `FileAttachment` without `/AP`, so its own appearance is empty:
        // removed as empty, not refused.
        //
        (
            "FileAttachment without /AP -dPreserveAnnots=false",
            {
                let mut d = Doc::new();
                d.annot(
                    String::from(
                        "<< /Type /Annot /Subtype /FileAttachment /Rect [40 50 60 70] /F 4 >>",
                    ),
                    "FileAttachment",
                    None,
                    true,
                );
                d.build("")
            },
            flat(),
            Expect::Stamped(Vec::new(), Vec::new()),
        ),
    ];
    for (label, input, keys, expect) in &cases {
        run_case(label, input, keys, expect);
    }
}

/// T9 (§3, input `pairs`): `stamp: None`, `keep: {Square, Popup}`: `Polygon` and `Text` are
/// removed, their popups are removed, although `Popup` ∈ keep; `Square` and its popup stayed byte
/// for byte (the links are in place; gs removes them, §3 item 4: the class 'by the standard:
/// links').
#[test]
fn popups_of_gone_parents_go() {
    let input = inputs::pairs();
    let mut doc = open(&input.bytes);
    let (square, square_popup) = (input.by_view(7), input.by_view(8));
    let before = (body(&doc, square), body(&doc, square_popup));
    let report = annots::apply(
        &mut doc,
        &plan(only(&["Square", "Popup"]), Types::None),
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(listed(&doc), [square, square_popup]);
    assert_eq!((body(&doc, square), body(&doc, square_popup)), before);
    assert!(!changed(&doc).contains(&square) && !changed(&doc).contains(&square_popup));
    let count = |map: &BTreeMap<Name, usize>, name: &str| map.get(&Name::new(name)).copied();
    assert_eq!(count(&report.dropped, "Popup"), Some(2));
    assert_eq!(count(&report.kept, "Popup"), Some(1));
}

/// T9: `keep: {Square}`: the popup of `Square` is removed, of `Square` only `/Popup` is removed.
#[test]
fn kept_parent_loses_popup_key_only() {
    let input = inputs::pairs();
    let mut doc = open(&input.bytes);
    let square = input.by_view(7);
    let mut expected = dict(&doc, square);
    expected.remove(b"Popup");
    annots::apply(
        &mut doc,
        &plan(only(&["Square"]), Types::None),
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(listed(&doc), [square]);
    assert_eq!(dict(&doc, square), expected);
    // Changed: the page and the parent (T9).
    assert_eq!(changed(&doc), BTreeSet::from([3, square]));
}

/// `popup` at `keep: None, stamp: All, Print`: in the refusal list only the open printed one
/// (appearance 3); without it the three others are removed (invisible at print, §3 item 1).
#[test]
fn closed_popups_are_dropped() {
    let input = inputs::popup();
    let mut doc = open(&input.bytes);
    // Part 2: the open printed one (appearance 3) is flattened, the three others are removed.
    let report = annots::apply(
        &mut doc,
        &plan(Types::None, Types::All),
        &EditOptions::default(),
    )
    .unwrap();
    assert!(listed(&doc).is_empty());
    assert_eq!(report.stamped.get(&Name::new("Popup")), Some(&1));
    assert_eq!(report.dropped.get(&Name::new("Popup")), Some(&3));
    assert_eq!(report.pages, vec![1]);
    let input = inputs::popup_without(&[3]);
    let mut doc = open(&input.bytes);
    let report = annots::apply(
        &mut doc,
        &plan(Types::None, Types::All),
        &EditOptions::default(),
    )
    .unwrap();
    assert!(listed(&doc).is_empty());
    assert_eq!(report.dropped.get(&Name::new("Popup")), Some(&3));
}

/// A model error: a page with a candidate and a `null` in `/Annots` is an operation error with the
/// page number, the document unchanged; the same `null` on a page without candidates stays,
/// `annots.not_annotation`.
#[test]
fn model_error_only_on_candidate_pages() {
    let mut d = Doc::new();
    let ap = d.ap(1, "");
    let square = d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Square",
        Some(1),
        true,
    );
    d.page_extra = String::new();
    let mut input = d.build("");
    // `/Annots [N 0 R 7]`: the model refuses an item that is not a dictionary.
    let text = String::from_utf8_lossy(&input.bytes).into_owned();
    let patched = text.replace(
        &format!("/Annots [{square} 0 R]"),
        &format!("/Annots [{square} 0 R 7]"),
    );
    assert_ne!(text, patched);
    input.bytes = inputs::pdf(&split_objects(&patched), "1.7");
    let mut doc = open(&input.bytes);
    let error = annots::apply(
        &mut doc,
        &plan(Types::None, Types::All),
        &EditOptions::default(),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(error.message.contains("page 1"), "{}", error.message);
    assert!(changed(&doc).is_empty());
    let report = annots::apply(
        &mut doc,
        &plan(Types::None, Types::None),
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(annots(&doc, 1), [Object::Int(7)]);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == "annots.not_annotation")
    );
}

/// Under flattening a `null` `/Annots` item is skipped as the gs reading skips it: it stays in
/// `/Annots` with `annots.not_annotation`, the annotation after it is stamped.
#[test]
fn null_item_stays_under_flattening() {
    let mut d = Doc::new();
    let ap = d.ap(1, "");
    let square = d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Square",
        Some(1),
        true,
    );
    let mut doc = patched(
        d,
        &format!("/Annots [{square} 0 R]"),
        &format!("/Annots [null {square} 0 R]"),
    );
    let report = annots::apply(
        &mut doc,
        &plan(Types::None, Types::All),
        &EditOptions::default(),
    )
    .expect("the null item is skipped");
    assert_eq!(annots(&doc, 1), [Object::Null]);
    assert_eq!(report.stamped.values().sum::<usize>(), 1, "{report:?}");
    assert!(page_xobjects(&doc).contains(&ap), "{report:?}");
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == "annots.not_annotation")
    );
}

/// The operation reads a page with no `/MediaBox` only where it flattens there: with no annotation
/// it applies under both plans and leaves the page as written; a `/Square` to flatten keeps the
/// refusal of the page model.
#[test]
fn page_without_media_box() {
    let bare = || patched(Doc::new(), "/MediaBox [0 0 200 200] ", "");
    for (label, keep, stamp) in [
        ("hide", Types::None, Types::None),
        ("flatten", Types::None, Types::All),
    ] {
        let mut doc = bare();
        annots::apply(&mut doc, &plan(keep, stamp), &EditOptions::default())
            .unwrap_or_else(|e| panic!("{label}: {e:?}"));
        assert!(changed(&doc).is_empty(), "{label}");
    }
    let mut d = Doc::new();
    let ap = d.ap(1, "");
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 /AP << /N {ap} 0 R >> >>"
        ),
        "Square",
        Some(1),
        true,
    );
    let mut doc = patched(d, "/MediaBox [0 0 200 200] ", "");
    let error = annots::apply(
        &mut doc,
        &plan(Types::None, Types::All),
        &EditOptions::default(),
    )
    .expect_err("the page model refuses the page");
    assert_eq!(error.kind, ErrorKind::Malformed, "{}", error.message);
    assert!(error.message.starts_with("page 1: "), "{}", error.message);
    assert!(changed(&doc).is_empty());
}

/// Appearances without `/Resources` take the page resources (ISO 32000-2 §7.8.3) and are stamped;
/// an annotation with no `/Rect` leaves `/Annots` with nothing stamped.
#[test]
fn page_entry_of_the_placement() {
    let mut d = Doc::new();
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 20 20]";
    let x0 = d.ap(9, "");
    let fill = d.add(inputs::stream(form, b"0 0 1 rg 0 0 10 10 re f"));
    let call = d.add(inputs::stream(form, b"/X0 Do"));
    for (view, at) in [(fill, 10), (call, 40)] {
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [{at} 10 {} 30] /F 4 /AP << /N {view} 0 R >> >>",
                at + 20
            ),
            "Square",
            Some(view),
            true,
        );
    }
    let mut doc = patched(
        d,
        "/Resources << >> /Contents",
        &format!("/Resources << /XObject << /X0 {x0} 0 R >> >> /Contents"),
    );
    let report = annots::apply(
        &mut doc,
        &plan(Types::None, Types::All),
        &EditOptions::default(),
    )
    .expect("stamped");
    assert_eq!(report.stamped.values().sum::<usize>(), 2, "{report:?}");
    let drawn = page_xobjects(&doc);
    assert!(drawn.contains(&fill) && drawn.contains(&call), "{drawn:?}");
    assert!(annots(&doc, 1).is_empty());

    let mut d = Doc::new();
    let ap = d.ap(1, "");
    d.annot(
        format!("<< /Type /Annot /Subtype /Square /F 4 /AP << /N {ap} 0 R >> >>"),
        "Square",
        Some(1),
        true,
    );
    let mut doc = open(&d.build("").bytes);
    let report = annots::apply(
        &mut doc,
        &plan(Types::None, Types::All),
        &EditOptions::default(),
    )
    .expect("nothing to flatten");
    assert!(annots(&doc, 1).is_empty());
    assert_eq!(report.stamped.values().sum::<usize>(), 0, "{report:?}");
    assert_eq!(
        report.stamped_empty.values().sum::<usize>(),
        1,
        "{report:?}"
    );
}

/// The input `d` with the text `from` replaced by `to` (`from` must be present).
fn patched(d: Doc, from: &str, to: &str) -> Document {
    let built = d.build("");
    let text = String::from_utf8_lossy(&built.bytes).into_owned();
    let changed = text.replace(from, to);
    assert_ne!(text, changed, "no '{from}'");
    open(&inputs::pdf(&split_objects(&changed), "1.7"))
}

/// T9: for a popup without `/Parent` the parent is the page annotation whose `/Popup` points to it.
/// `keep: {Square, Popup}`: the popup of the removed `Polygon` is removed, the popup of the kept
/// `Square` stayed.
#[test]
fn popup_parent_by_neighbour() {
    let mut d = Doc::new();
    let mut pairs = Vec::new();
    for (place, parent) in [(1, "Polygon"), (3, "Square")] {
        let popup = d.reserve();
        let id = d.annot(
            format!(
                "<< /Type /Annot /Subtype /{parent} /Rect {} /F 4 /Popup {popup} 0 R >>",
                inputs::rect(place)
            ),
            parent,
            None,
            true,
        );
        d.set(
            popup,
            format!(
                "<< /Type /Annot /Subtype /Popup /Rect {} /F 4 /Open true >>",
                inputs::rect(place + 1)
            )
            .into_bytes(),
        );
        d.annots.push(popup);
        pairs.push((id, popup));
    }
    let mut doc = open(&d.build("").bytes);
    let report = annots::apply(
        &mut doc,
        &plan(only(&["Square", "Popup"]), Types::None),
        &EditOptions::default(),
    )
    .unwrap();
    let (square, square_popup) = pairs[1];
    assert_eq!(listed(&doc), [square, square_popup]);
    assert_eq!(changed(&doc), BTreeSet::from([3]));
    assert_eq!(report.dropped.get(&Name::new("Popup")), Some(&1));
    assert_eq!(report.kept.get(&Name::new("Popup")), Some(&1));
}

/// T9: a direct parent dictionary in `/Annots` whose popup left stays in place without `/Popup`;
/// only the page is edited.
#[test]
fn direct_parent_loses_popup_key() {
    let mut d = Doc::new();
    let popup = d.annot(
        String::from("<< /Type /Annot /Subtype /Popup /Rect [40 40 80 80] /F 4 /Open true >>"),
        "Popup",
        None,
        true,
    );
    let direct =
        format!("<< /Type /Annot /Subtype /Square /Rect [0 0 20 20] /F 4 /Popup {popup} 0 R >>");
    let mut doc = patched(
        d,
        &format!("/Annots [{popup} 0 R]"),
        &format!("/Annots [{direct} {popup} 0 R]"),
    );
    let Object::Dict(mut expected) = annots(&doc, 1)[0].clone() else {
        panic!("direct dictionary");
    };
    assert!(expected.remove(b"Popup").is_some());
    annots::apply(
        &mut doc,
        &plan(only(&["Square"]), Types::None),
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(annots(&doc, 1), [Object::Dict(expected)]);
    assert_eq!(changed(&doc), BTreeSet::from([3]));
}

/// `/Annots`, an element of it and its `/Subtype` behind reference chains (ISO 32000-2,
/// 7.3.10): the operation gives the result of the direct twin.
#[test]
fn chains_read_as_their_ends() {
    let applied = |array: &str, item: &str, subtype: &str| {
        let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Annots {array} >>");
        let square = format!("<< /Type /Annot /Subtype {subtype} /Rect [0 0 9 9] >>");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
            &page,
            &format!("[{item} 6 0 R]"),
            &square,
            "<< /Type /Annot /Subtype /Circle /Rect [0 0 9 9] >>",
            "4 0 R",
            "5 0 R",
            "10 0 R",
            "/Square",
        ]
        .map(|text| text.as_bytes().to_vec());
        let mut doc = open(&inputs::pdf(&objects, "1.7"));
        let plan = plan(only(&["Circle"]), Types::None);
        let report = annots::apply(&mut doc, &plan, &EditOptions::default()).unwrap();
        (annots(&doc, 1), report)
    };
    let direct = applied("4 0 R", "5 0 R", "/Square");
    assert_eq!(direct.0, [Object::Ref(ObjId::new(6, 0))]);
    assert_eq!(applied("7 0 R", "8 0 R", "9 0 R"), direct);
}

/// Two pages of one call share their content, but `/CS0` has one component on the one and three on
/// the other, so the inline image ends before the `cm` or after it. The plan and the flattening of
/// each page are those of the page alone, in both orders. Defect: the pass of the first page taken
/// for the second, whose stamp the open `cm` then doubles.
#[test]
fn a_shared_content_is_read_for_each_page() {
    let content = b"BI /W 10 /H 1 /CS /CS0 /BPC 8 ID 0123456789 EI /N1 Do 2 0 0 2 0 0 cm % EI";
    let input = |spaces: &[&str]| {
        let kids: String = (0..spaces.len())
            .map(|k| format!("{} 0 R ", 6 + k))
            .collect();
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", spaces.len()).into_bytes(),
            inputs::stream("", content),
            b"<< /Type /Annot /Subtype /Stamp /F 4 /Rect [20 20 60 60] /AP << /N 5 0 R >> >>"
                .to_vec(),
            inputs::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << >>",
                b"2 2 16 16 re f",
            ),
        ];
        objects.extend(spaces.iter().map(|space| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 3 0 R \
                 /Resources << /ColorSpace << /CS0 /{space} >> >> /Annots [4 0 R] >>"
            )
            .into_bytes()
        }));
        open(&inputs::pdf(&objects, "1.7"))
    };
    // Of each page: the prefix, the tail and the taken names of its plan, then its content after
    // the flattening.
    let read = |spaces: &[&str]| {
        let mut doc = input(spaces);
        let pages: Vec<usize> = (1..=spaces.len()).collect();
        let plans = ifpdf_content::edit::plan_pages(&doc, &pages, true, true).unwrap();
        annots::apply(&mut doc, &Annotations::gs(&flat()), &EditOptions::default()).unwrap();
        plans
            .into_iter()
            .map(|plan| {
                let page = doc.page(plan.page).unwrap().unwrap();
                let mut text = Vec::new();
                for part in page.contents().unwrap().value {
                    let mut work = ifpdf_model::filter::Work::new(1 << 20);
                    doc.decode(part.stream().unwrap(), 1 << 20, &mut work, |chunk| {
                        text.extend_from_slice(chunk)
                    })
                    .unwrap();
                }
                let text = String::from_utf8(text).unwrap();
                (plan.prefix, plan.tail, plan.taken, text)
            })
            .collect::<Vec<_>>()
    };
    let (gray, rgb) = (read(&["DeviceGray"]), read(&["DeviceRGB"]));
    assert_ne!(gray, rgb);
    let both = |first: &[_], second: &[_]| [first, second].concat();
    assert_eq!(read(&["DeviceRGB", "DeviceGray"]), both(&rgb, &gray));
    assert_eq!(read(&["DeviceGray", "DeviceRGB"]), both(&gray, &rgb));
}

/// A page that stands in `/Kids` twice: its `/Annots` is not edited: refusal `annots.page`, the
/// document unchanged.
#[test]
fn repeated_page_is_refused() {
    let mut d = Doc::new();
    let square = d.annot(
        String::from("<< /Type /Annot /Subtype /Square /Rect [0 0 20 20] /F 4 >>"),
        "Square",
        None,
        true,
    );
    let mut doc = patched(d, "/Kids [3 0 R] /Count 1", "/Kids [3 0 R 3 0 R] /Count 2");
    assert_eq!(doc.page_count(), 2);
    let error = annots::apply(
        &mut doc,
        &plan(Types::None, Types::None),
        &EditOptions::default(),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported, "{}", error.message);
    assert!(
        error.message.starts_with("annots.page"),
        "{}",
        error.message
    );
    assert!(changed(&doc).is_empty());
    assert_eq!(listed(&doc), [square]);
}

/// The refusal list `annots.unsupported`: 52 visible candidates whose appearance has no
/// `/BBox`: a heading with the number, 50 lines and '… and 2 more'.
#[test]
fn refusal_list_is_cut() {
    let mut d = Doc::new();
    let ap = d.add(inputs::stream("/Type /XObject /Subtype /Form", b"0 g"));
    for place in 0..52 {
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Polygon /Rect [{x} 10 {right} 30] /F 4 /AP << /N {ap} 0 R >> >>",
                x = 10 + place,
                right = 15 + place
            ),
            "Polygon",
            Some(1),
            true,
        );
    }
    let mut doc = open(&d.build("").bytes);
    let error = annots::apply(
        &mut doc,
        &plan(Types::None, Types::All),
        &EditOptions::default(),
    )
    .unwrap_err();
    let lines: Vec<&str> = error.message.lines().collect();
    assert_eq!(lines.len(), 52, "{}", error.message);
    assert!(lines[0].starts_with("annots.unsupported") && lines[0].ends_with(": 52"));
    assert_eq!(lines[51], "… and 2 more");
    assert!(changed(&doc).is_empty());
}

/// A broken `/Annots` and subtype under the hide plan: `/Annots` null or undefined is no
/// annotations (§7.3.7, §7.3.10), the page untouched; a dictionary with no `/Subtype` or one that
/// is not a name leaves `/Annots`, where the type decides nothing; `/Annots` of another type is a
/// `Malformed` error with a code, the document unchanged. Under flattening a missing `/Subtype`
/// keeps `annots.subtype`.
#[test]
fn broken_annots_are_errors() {
    let annot = |body: &str| {
        let mut d = Doc::new();
        d.annot(String::from(body), "", None, true);
        d
    };
    let page = |extra: &str, object: Option<&str>| {
        let mut d = Doc::new();
        if let Some(object) = object {
            d.add(object.as_bytes().to_vec());
        }
        d.page_extra = String::from(extra);
        d
    };
    let hide = || plan(Types::None, Types::None);
    let applied = [
        (
            "no /Subtype",
            annot("<< /Type /Annot /Rect [0 0 20 20] /F 4 >>"),
            true,
        ),
        (
            "/Subtype a string",
            annot("<< /Type /Annot /Subtype (Square) /Rect [0 0 20 20] /F 4 >>"),
            true,
        ),
        ("/Annots null", page("/Annots null", None), false),
        (
            "/Annots to a missing object",
            page("/Annots 9 0 R", None),
            false,
        ),
    ];
    for (label, d, edited) in applied {
        let mut doc = open(&d.build("").bytes);
        annots::apply(&mut doc, &hide(), &EditOptions::default())
            .unwrap_or_else(|e| panic!("{label}: {e:?}"));
        assert_eq!(!changed(&doc).is_empty(), edited, "{label}");
        if edited {
            assert!(annots(&doc, 1).is_empty(), "{label}");
        }
    }
    let refused = [
        (
            "/Annots a number",
            page("/Annots 7", None),
            hide(),
            "annots.malformed",
        ),
        (
            "/Annots to a dictionary",
            page("/Annots 5 0 R", Some("<< /A 1 >>")),
            hide(),
            "annots.malformed",
        ),
        (
            "no /Subtype, flattening",
            annot("<< /Type /Annot /Rect [0 0 20 20] /F 4 >>"),
            plan(Types::None, Types::All),
            "annots.subtype",
        ),
    ];
    for (label, d, plan, code) in refused {
        let mut doc = open(&d.build("").bytes);
        let error = annots::apply(&mut doc, &plan, &EditOptions::default()).expect_err(label);
        assert_eq!(
            error.kind,
            ErrorKind::Malformed,
            "{label}: {}",
            error.message
        );
        assert!(
            error.message.starts_with(code),
            "{label}: {}",
            error.message
        );
        assert!(changed(&doc).is_empty(), "{label}");
    }
}

/// The object bodies of the file in number order (for editing the input by text).
fn split_objects(text: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut number = 1;
    while let Some(start) = rest.find(&format!("{number} 0 obj\n")) {
        let from = start + format!("{number} 0 obj\n").len();
        let end = rest[from..].find("\nendobj\n").unwrap() + from;
        out.push(rest.as_bytes()[from..end].to_vec());
        rest = &rest[end..];
        number += 1;
    }
    out
}

/// Structure: `/Annots` is exactly the kept ones in the former order, direct dictionaries in place;
/// `/AcroForm` stays ⇔ `Widget` ∈ keep; `Store::changed` ⊆ {pages, catalog, T9 parents}; the kept
/// ones are byte for byte.
#[test]
fn structure_of_output() {
    // `types`, `keep: {Widget}`: the others are removed, the widget and `/AcroForm` stayed.
    let input = inputs::types();
    let mut doc = open(&input.bytes);
    let widget = input.by_subtype("Widget");
    let before = body(&doc, widget);
    let report = annots::apply(
        &mut doc,
        &plan(only(&["Widget"]), Types::None),
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(listed(&doc), [widget]);
    assert!(acroform(&doc) && !report.acroform_removed);
    assert_eq!(body(&doc, widget), before);
    assert_eq!(changed(&doc), BTreeSet::from([3]));
    // The same input, `keep: {Square, Text}`: `/AcroForm` is removed, the catalog is changed.
    let mut doc = open(&input.bytes);
    annots::apply(
        &mut doc,
        &plan(only(&["Square", "Text"]), Types::None),
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(
        listed(&doc),
        [input.by_subtype("Text"), input.by_subtype("Square")]
    );
    assert!(!acroform(&doc));
    assert_eq!(changed(&doc), BTreeSet::from([1, 3]));
    // A direct dictionary in `/Annots` stays in its place.
    let mut d = Doc::new();
    let text = d.annot(
        String::from("<< /Type /Annot /Subtype /Text /Rect [0 0 10 10] /F 4 >>"),
        "Text",
        None,
        true,
    );
    let square = d.annot(
        String::from("<< /Type /Annot /Subtype /Square /Rect [20 0 30 10] /F 4 >>"),
        "Square",
        None,
        true,
    );
    let direct = "<< /Type /Annot /Subtype /Square /Rect [40 0 50 10] /F 4 /NM (direct) >>";
    d.page_extra = String::new();
    let built = d.build("");
    let text_bytes = String::from_utf8_lossy(&built.bytes).into_owned();
    let patched = text_bytes.replace(
        &format!("/Annots [{text} 0 R {square} 0 R]"),
        &format!("/Annots [{text} 0 R {direct} {square} 0 R]"),
    );
    assert_ne!(text_bytes, patched);
    let mut doc = open(&inputs::pdf(&split_objects(&patched), "1.7"));
    let direct_dict = annots(&doc, 1)[1].clone();
    annots::apply(
        &mut doc,
        &plan(only(&["Square"]), Types::None),
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(
        annots(&doc, 1),
        [direct_dict, Object::Ref(ObjId::new(square, 0))]
    );
}

/// The number of the `/AP /N` appearance of the annotation `id` (a reference).
fn view_of(doc: &Document, id: u32) -> Option<u32> {
    match dict(doc, id).get(b"AP") {
        Some(Object::Dict(ap)) => ap.get(b"N").and_then(Object::as_ref_id).map(|v| v.num),
        _ => None,
    }
}

/// Non-interference after writing: `Store::changed` is exactly the page, the catalog and the T9
/// parents; the output of the full write and of the write without the unreachable (T11) is compared
/// with the edited document by `ifpdf_cos::testing::compare`: the untouched objects with the former
/// numbers, byte for byte; without the unreachable exactly the removed annotations and their
/// appearances leave (by the case expectation, not by the output).
///
#[test]
fn untouched_objects_survive_write() {
    let pairs = inputs::pairs();
    let types = inputs::types();
    let cases = [
        (
            "pairs, keep {Square, Text}",
            &pairs,
            plan(only(&["Square", "Text"]), Types::None),
            vec![pairs.by_view(7), pairs.by_view(10)],
            BTreeSet::from([3, pairs.by_view(7), pairs.by_view(10)]),
        ),
        (
            "types -dShowAnnots=false",
            &types,
            Annotations::gs(&noshow()),
            Vec::new(),
            BTreeSet::from([1, 3]),
        ),
    ];
    for (label, input, plan, kept, touched) in cases {
        let mut doc = open(&input.bytes);
        let report = annots::apply(&mut doc, &plan, &EditOptions::default()).unwrap();
        assert!(report.content_removed, "{label}");
        assert_eq!(changed(&doc), touched, "{label}: edited");
        let gone: BTreeSet<u32> = input
            .listed()
            .into_iter()
            .filter(|id| !kept.contains(id))
            .flat_map(|id| [Some(id), view_of(&doc, id)])
            .flatten()
            .collect();
        assert!(!gone.is_empty(), "{label}");
        for strip in [false, true] {
            let saved = doc
                .save(&SaveOptions {
                    strip_unreachable: strip,
                    ..SaveOptions::default()
                })
                .unwrap();
            let output = File::open(saved.bytes.clone(), &Limits::default()).unwrap();
            let missing = if strip { gone.clone() } else { BTreeSet::new() };
            compare::compare(doc.store(), &output, &missing)
                .unwrap_or_else(|e| panic!("{label}, strip_unreachable {strip}: {e}"));
            assert_eq!(
                saved.summary.dropped.unreachable,
                if strip { gone.len() } else { 0 },
                "{label}, strip_unreachable {strip}: unreachable"
            );
        }
    }
}

/// An empty operation: `Store::changed` is empty, the bytes of the write are as without the
/// operation.
#[test]
fn empty_operation_changes_nothing() {
    for (input, plan) in [
        (inputs::order(), Annotations::gs(&keys())),
        (inputs::popup(), Annotations::gs(&keys())),
        (inputs::types(), plan(Types::All, Types::None)),
    ] {
        let untouched = open(&input.bytes).save(&classic()).unwrap().bytes;
        let mut doc = open(&input.bytes);
        let prepared = annots::prepare(&doc, &plan, &EditOptions::default()).unwrap();
        assert!(prepared.is_empty());
        let report = annots::apply(&mut doc, &plan, &EditOptions::default()).unwrap();
        assert!(!report.content_removed);
        assert!(changed(&doc).is_empty());
        assert_eq!(doc.save(&classic()).unwrap().bytes, untouched);
    }
}

/// The unreachable (T11): a removed annotation with `/Contents (S157-GONE)` leaves the write with
/// `strip_unreachable`, a kept one (`S157-KEPT`) stays in place.
#[test]
fn removed_annotations_are_not_written() {
    let mut d = Doc::new();
    d.annot(
        String::from(
            "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /Contents (S157-KEPT) >>",
        ),
        "Square",
        None,
        true,
    );
    d.annot(
        String::from(
            "<< /Type /Annot /Subtype /Polygon /Rect [20 0 30 10] /F 0 /Contents (S157-GONE) >>",
        ),
        "Polygon",
        None,
        true,
    );
    let input = d.build("");
    let mut doc = open(&input.bytes);
    let report =
        annots::apply(&mut doc, &Annotations::gs(&keys()), &EditOptions::default()).unwrap();
    assert!(report.content_removed);
    let strip = SaveOptions {
        strip_unreachable: true,
        ..classic()
    };
    let bytes = doc.save(&strip).unwrap().bytes.to_vec();
    let has = |mark: &[u8]| bytes.windows(mark.len()).any(|w| w == mark);
    assert!(has(b"S157-KEPT"));
    assert!(!has(b"S157-GONE"));
}

/// Determinism: the same operation in two processes gives the same write bytes. The child process
/// is this same test binary with the filter `child_bytes` and the variable `S157_CHILD_OUT`.
#[test]
fn two_processes_same_bytes() {
    let exe = std::env::current_exe().unwrap();
    let dir = std::env::temp_dir().join(format!("s157_det_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut outs = Vec::new();
    for run in 0..2 {
        let out = dir.join(format!("out{run}.pdf"));
        let status = std::process::Command::new(&exe)
            .args(["--exact", "child_bytes", "--nocapture", "--test-threads=1"])
            .env("S157_CHILD_OUT", &out)
            .status()
            .unwrap();
        assert!(status.success());
        outs.push(std::fs::read(&out).unwrap());
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!outs[0].is_empty());
    assert_eq!(outs[0], outs[1], "two processes — the same bytes");
}

/// The child process of [`two_processes_same_bytes`]: without `S157_CHILD_OUT` it does nothing.
#[test]
fn child_bytes() {
    let Some(out) = std::env::var_os("S157_CHILD_OUT") else {
        return;
    };
    let input = inputs::pairs();
    let mut doc = open(&input.bytes);
    annots::apply(
        &mut doc,
        &plan(only(&["Square", "Text"]), Types::None),
        &EditOptions::default(),
    )
    .unwrap();
    let mut second = open(&inputs::types().bytes);
    annots::apply(
        &mut second,
        &Annotations::gs(&noshow()),
        &EditOptions::default(),
    )
    .unwrap();
    // Part 2: flattening (`-dPreserveAnnots=false`) with a shared appearance and `/OC`.
    let mut third = open(&inputs::flags_with(false).bytes);
    annots::apply(
        &mut third,
        &Annotations::gs(&flat()),
        &EditOptions::default(),
    )
    .unwrap();
    let mut fourth = open(&inputs::oc().bytes);
    annots::apply(
        &mut fourth,
        &Annotations::gs(&flat()),
        &EditOptions::default(),
    )
    .unwrap();
    let mut bytes = doc.save(&SaveOptions::default()).unwrap().bytes.to_vec();
    for other in [&second, &third, &fourth] {
        bytes.extend_from_slice(&other.save(&SaveOptions::default()).unwrap().bytes);
    }
    std::fs::write(out, bytes).unwrap();
}

/// The gs mode (T12): the fields by keys.
#[test]
fn gs_mode_fields() {
    let d: BTreeSet<Name> = names(&D);
    assert_eq!(
        Annotations::gs(&keys()),
        Annotations {
            keep: Types::Only(d.clone()),
            stamp: Types::All,
            purpose: Purpose::Print
        }
    );
    assert_eq!(
        Annotations::gs(&GsKeys {
            preserve_types: types_list(&["Square", "Widget"]),
            show_types: types_list(&["Text"]),
            printed: false,
            ..keys()
        }),
        Annotations {
            keep: only(&["Square"]),
            stamp: only(&["Text"]),
            purpose: Purpose::View
        }
    );
    assert_eq!(Annotations::gs(&flat()).keep, Types::None);
    let none = Annotations::gs(&noshow());
    assert_eq!((none.keep, none.stamp), (Types::None, Types::None));
    // All subtypes of `types` outside D are candidates at `-dPreserveAnnots=true`.
    let outside: Vec<&str> = TYPES.iter().copied().filter(|t| !D.contains(t)).collect();
    assert_eq!(outside.len(), 11);
}

/// The report of an empty operation on a document without annotations.
#[test]
fn report_of_plain_document() {
    let input = Doc::new().build("");
    let mut doc = open(&input.bytes);
    let report = annots::apply(
        &mut doc,
        &Annotations::gs(&noshow()),
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(report, Report::default());
}

/// Under the gs plan with `-dPreserveAnnots=false` the widget leaves `/Annots`, nothing of its
/// appearance is written, the `Stamp` is stamped and the raster's note is in `report.warnings`;
/// `w_bare` under a plan keeping widgets and stamping the rest stays as copied, the `Stamp`
/// stamped. Catches the widget's appearance stamped (gs writes nothing), the refusal kept, and a
/// kept widget dropped.
///
///
///
#[test]
fn widget_without_field_is_written_as_nothing() {
    let build = |parent: &str| {
        let mut d = Doc::new();
        let widget_ap = d.add(inputs::stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 60 60] /Resources << >>",
            b"% S162-WIDGET\n1 1 0 0 k 0 0 60 60 re f",
        ));
        let stamp_ap = d.add(inputs::stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << >>",
            b"% S162-STAMP\n0 1 0 0 k 0 0 40 40 re f",
        ));
        let widget = d.annot(
            format!(
                "<< /Type /Annot /Subtype /Widget /Rect [20 120 80 180] /F 4{parent} \
                 /AP << /N {widget_ap} 0 R >> >>"
            ),
            "Widget",
            None,
            true,
        );
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Stamp /Rect [160 0 200 40] /F 4 \
                 /AP << /N {stamp_ap} 0 R >> >>"
            ),
            "Stamp",
            None,
            true,
        );
        (d.build("").bytes, widget)
    };
    let strip = SaveOptions {
        strip_unreachable: true,
        ..classic()
    };
    let mut wrong = Vec::new();
    for (name, parent) in [("w_bare", ""), ("w_pm", " /Parent 99 0 R")] {
        let (bytes, widget) = build(parent);
        let mut doc = open(&bytes);
        let report =
            match annots::apply(&mut doc, &Annotations::gs(&flat()), &EditOptions::default()) {
                Ok(report) => report,
                Err(e) => {
                    wrong.push(format!("{name}: {}", e.message));
                    continue;
                }
            };
        let saved = doc.save(&strip).unwrap().bytes.to_vec();
        let has = |mark: &[u8]| saved.windows(mark.len()).any(|w| w == mark);
        let noted = report.warnings.iter().any(|w| {
            w.code == "pdf.gs_repair"
                && w.text == ifpdf_model::WIDGET_NO_FIELD
                && w.object == Some(ObjId::new(widget, 0))
        });
        let stamped = report.stamped.get(&Name::new("Stamp")) == Some(&1);
        if !annots(&doc, 1).is_empty()
            || has(b"S162-WIDGET")
            || !has(b"S162-STAMP")
            || !stamped
            || !noted
        {
            wrong.push(format!("{name}: {:?} {:?}", annots(&doc, 1), report));
        }
    }
    // A plan that keeps widgets and stamps the rest.
    let (bytes, widget) = build("");
    let mut doc = open(&bytes);
    let keep = plan(only(&["Widget"]), Types::All);
    match annots::apply(&mut doc, &keep, &EditOptions::default()) {
        Ok(report) => {
            let left = annots(&doc, 1);
            let stamped = report.stamped.get(&Name::new("Stamp")) == Some(&1);
            if left != [Object::Ref(ObjId::new(widget, 0))] || !stamped {
                wrong.push(format!("keep w_bare: {left:?} {report:?}"));
            }
        }
        Err(e) => wrong.push(format!("keep w_bare: {}", e.message)),
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Such a `Link` with `/Border [0 0]` beside a `Stamp`, under the gs plan with
/// `-dPreserveAnnots=false`, leaves `/Annots` with nothing written and its
/// `ANNOT_LINK_BORDER_SHORT` note in `report.warnings`; the `Stamp` is stamped. Catches that note
/// taken as a repair of its own appearance (a refusal).
///
#[test]
fn short_border_link_is_written_as_nothing() {
    let mut d = Doc::new();
    let stamp_ap = d.add(inputs::stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << >>",
        b"% S162-STAMP\n0 1 0 0 k 0 0 40 40 re f",
    ));
    let link = d.annot(
        String::from("<< /Type /Annot /Subtype /Link /Rect [20 120 80 180] /F 4 /Border [0 0] >>"),
        "Link",
        None,
        true,
    );
    d.annot(
        format!(
            "<< /Type /Annot /Subtype /Stamp /Rect [160 0 200 40] /F 4 \
             /AP << /N {stamp_ap} 0 R >> >>"
        ),
        "Stamp",
        None,
        true,
    );
    let mut doc = open(&d.build("").bytes);
    let report = annots::apply(&mut doc, &Annotations::gs(&flat()), &EditOptions::default())
        .unwrap_or_else(|e| panic!("{}", e.message));
    let noted = report.warnings.iter().any(|w| {
        w.code == "pdf.gs_repair"
            && w.text == ifpdf_model::ANNOT_LINK_BORDER_SHORT
            && w.object == Some(ObjId::new(link, 0))
    });
    let stamped = report.stamped.get(&Name::new("Stamp")) == Some(&1);
    assert!(
        annots(&doc, 1).is_empty() && stamped && noted,
        "{:?} {report:?}",
        annots(&doc, 1)
    );
}

/// A glyph gauge of one answer: every text marks a box 10 points high.
struct Gauge;

impl Sink for Gauge {
    fn omitted(&mut self, _: Omitted) {}

    fn paint(&mut self, _: &Paint<'_>) -> Flow {
        Flow::Continue
    }

    fn marked(&mut self, _: &std::sync::Arc<Font>, _: &[Glyph]) -> Option<[f64; 4]> {
        Some([0.0, 0.0, 10.0, 100.0])
    }
}

/// The flattening of the one annotation with `keys` on a page of `version`, laid out by [`Gauge`];
/// `others`: the objects after it, from number 6. The document after it and the report.
fn flattened(
    version: &str,
    keys: &str,
    others: &[Vec<u8>],
) -> (Document, Result<Report, ifpdf_model::Error>) {
    let mut d = Doc::new();
    d.version = version.into();
    d.annot(
        format!("<< /Type /Annot /F 4 /Rect [40 40 160 160] {keys} >>"),
        "",
        None,
        true,
    );
    for body in others {
        d.add(body.clone());
    }
    let mut doc = open(&d.build("").bytes);
    let options = EditOptions::default();
    let mut gauge = Gauge;
    let plan = Annotations::gs(&flat());
    let report = annots::prepare_gauged(&doc, &plan, &options, Some(&mut gauge))
        .and_then(|prepared| doc.edit_pages(|edit| prepared.commit(edit, &options)));
    (doc, report)
}

/// The forms the content of page 1 calls: each dictionary and its decoded content.
fn forms(doc: &Document) -> Vec<(ifpdf_model::Dict, String)> {
    page_xobjects(doc)
        .into_iter()
        .map(|id| {
            let Body::Stream(stream) = body(doc, id) else {
                panic!("object {id} is no form");
            };
            let mut text = Vec::new();
            let mut work = ifpdf_model::filter::Work::new(1 << 24);
            doc.decode(&stream, 1 << 20, &mut work, |chunk| {
                text.extend_from_slice(chunk)
            })
            .expect("decoded");
            (stream.dict.clone(), String::from_utf8(text).expect("ASCII"))
        })
        .collect()
}

/// The flattening writes what the render draws. A `FreeText` whose `/DA` font is a Type 0 one
/// refers to that same font object and shows byte by byte; the same with an embedded font named as
/// one of the engine's font map at 60 pt. A `Widget` whose field value is on its parent alone is
/// written with that text; one whose value there is no string, or has a character the font has no
/// code for (D9), is refused: the page has a record for it. A password field is written as one
/// without a value, with a note that does not hold it. A filled `Square` whose `/CA` refers to
/// itself is written opaque, with the note the page has. Catches the font dropped or replaced, a
/// text the page does not show, a value lost, a drawing of the page refused.
///
/// The notes at the annotations written are those of the page, each once: of the run for an
/// underlined `Link`, for a looping `/CA` in a PDF 2.0 file and for two direct dictionaries, of
/// the read for a `Square` of PDF 2.0 without `/AP`. A kept `Link` with a border over its
/// appearance and a `3D` without Print, both noted without an object, give no line. Catches a
/// note lost, doubled or given for an annotation that stays or is dropped.
#[test]
fn own_drawings_are_written_as_the_page_shows_them() {
    let type0 = |base: &str, file: &str| {
        [
            format!(
                "<< /Type /Font /Subtype /Type0 /BaseFont {base} /Encoding /Identity-H \
                 /ToUnicode 10 0 R /DescendantFonts [7 0 R] >>"
            )
            .into_bytes(),
            format!(
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont {base} /CIDSystemInfo << /Registry \
                 (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 500 /CIDToGIDMap /Identity \
                 /FontDescriptor 8 0 R >>"
            )
            .into_bytes(),
            format!(
                "<< /Type /FontDescriptor /FontName {base} /Flags 4 /FontBBox [0 -200 1000 900] \
                 /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 {file} >>"
            )
            .into_bytes(),
            inputs::stream("", b"\x00\x01\x00\x00"),
            // The font has whole codes for the characters of an unmarked string.
            inputs::stream(
                "",
                b"1 begincodespacerange <0000> <FFFF> endcodespacerange \
                  2 beginbfchar <0041> <0041> <0042> <0042> endbfchar",
            ),
        ]
    };
    let text = |size: u32| {
        format!(
            "/Subtype /FreeText /Border [0 0 0] /Contents (AB) /DR << /Font << /F1 6 0 R >> >> \
             /DA (/F1 {size} Tf 0 g)"
        )
    };
    let (doc, report) = flattened("1.7", &text(12), &type0("/Foo", ""));
    let report = report.expect("flattened");
    assert_eq!(report.stamped.values().sum::<usize>(), 1, "{report:?}");
    let written = forms(&doc);
    let [(dict, content)] = written.as_slice() else {
        panic!("{written:?}");
    };
    assert!(content.contains("<0041> Tj <0042> Tj"), "{content}");
    let font = match dict.get(b"Resources") {
        Some(Object::Dict(resources)) => match resources.get(b"Font") {
            Some(Object::Dict(fonts)) => fonts.iter().next().map(|(_, font)| font.clone()),
            _ => None,
        },
        _ => None,
    };
    assert_eq!(font, Some(Object::Ref(ObjId::new(6, 0))), "{dict:?}");

    let (_, report) = flattened("1.7", &text(60), &type0("/ArialMT", "/FontFile2 9 0 R"));
    let report = report.expect("an embedded font at 60");
    assert_eq!(report.stamped.values().sum::<usize>(), 1, "{report:?}");

    let of_field = |field: &str| {
        flattened(
            "1.7",
            "/Subtype /Widget /FT /Tx /Parent 6 0 R /MK << /BG [0 1 0] >>",
            &[format!("<< /FT /Tx /T (f) {field} /Kids [5 0 R] >>").into_bytes()],
        )
    };
    let of_parent = |value: &str| of_field(&format!("/V {value}"));
    let (doc, report) = of_field("/V (Abc) /Ff 8192");
    let report = report.expect("a password");
    let (blank, _) = of_field("");
    assert_eq!(forms(&doc), forms(&blank), "the field without its value");
    let by_standard = |note: &&Warning| note.code == "pdf.by_standard";
    assert_eq!(report.warnings.iter().filter(by_standard).count(), 1);
    assert!(!format!("{report:?}").contains("Abc"), "{report:?}");
    let (doc, report) = of_parent("(Abc)");
    report.expect("the value of the parent");
    let written = forms(&doc);
    assert!(
        written.iter().any(|(_, text)| text.contains("<416263> Tj")),
        "{written:?}"
    );
    for value in ["[(Abc)]", "<FEFF0041BDC1>"] {
        let (_, report) = of_parent(value);
        let refusal = report.expect_err(value).message;
        assert!(refusal.starts_with("annots.own_view: "), "{refusal}");
    }

    // The named space of a `/DA` stands in the resources of the form, for the border and the
    // text once.
    let spot = b"[/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                 /C1 [0 1 0 0] /N 1 >>]";
    let (doc, report) = flattened(
        "1.7",
        "/Subtype /FreeText /Border [0 0 2] /Contents (H) /DA (/S cs 0.5 scn) \
         /DR << /ColorSpace << /S 6 0 R >> >>",
        &[spot.to_vec()],
    );
    report.expect("a named space");
    let written = forms(&doc);
    let [(dict, content)] = written.as_slice() else {
        panic!("{written:?}");
    };
    assert!(content.contains("/C0 CS 0.5 SCN "), "{content}");
    assert!(content.contains("/C0 cs 0.5 scn "), "{content}");
    let Some(Object::Dict(resources)) = dict.get(b"Resources") else {
        panic!("{dict:?}");
    };
    let Some(Object::Dict(spaces)) = resources.get(b"ColorSpace") else {
        panic!("{resources:?}");
    };
    let spaces: Vec<_> = spaces.iter().map(|(_, space)| space.clone()).collect();
    assert_eq!(spaces, [Object::Ref(ObjId::new(6, 0))]);

    // A text in a pattern of the page stays the page's.
    let (_, report) = flattened(
        "1.7",
        "/Subtype /FreeText /Border [0 0 0] /Contents (H) /DA (/Pattern cs /P1 scn) \
         /DR << /Pattern << /P1 6 0 R >> >>",
        &[
            b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceGray \
              /Coords [0 0 200 0] /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >> >>"
                .to_vec(),
        ],
    );
    let refusal = report.expect_err("a pattern").message;
    assert!(refusal.starts_with("annots.own_view: "), "{refusal}");

    // A character the font has no code for would be lost, U+00A0 is a blank (D9); one the page
    // shows in another face too.
    let free = |text: &str| {
        let keys = format!("/Subtype /FreeText /Border [0 0 0] /Contents {text} /DA (0 g)");
        flattened("1.7", &keys, &[]).1
    };
    for text in [
        "<FEFF0041BDC1>",
        "<FEFF0048002004160020007900202713 0020 6F22>",
    ] {
        let refusal = free(text).expect_err(text).message;
        assert!(refusal.starts_with("annots.own_view: "), "{refusal}");
    }
    free("<FEFF004100A0>").expect("U+00A0");

    let square = "/Subtype /Square /IC [1 1 0] /C [1 0 0]";
    let (opaque, report) = flattened("1.7", square, &[]);
    report.expect("flattened");
    let (doc, report) = flattened("1.7", &format!("{square} /CA 6 0 R"), &[b"6 0 R".to_vec()]);
    let report = report.expect("a looping /CA is flattened");
    assert_eq!(report.stamped.values().sum::<usize>(), 1, "{report:?}");
    assert_eq!(forms(&doc), forms(&opaque), "a looping /CA");
    assert!(
        report.warnings.iter().any(|note| {
            note.text
                .contains("/CA refers to a reference chain that loops; drawn opaque")
        }),
        "{:?}",
        report.warnings
    );

    let noted = |version: &str, annots: &[&str], keep: Types| {
        let mut d = Doc::new();
        d.version = version.into();
        let looping = d.add(b"5 0 R".to_vec());
        assert_eq!(looping, 5);
        let view = d.ap(1, "");
        assert_eq!(view, 6);
        d.page_extra = format!("/Annots [{}]", annots.join(" "));
        for item in annots.iter().filter(|item| item.ends_with(" 0 R")) {
            let keys = match *item {
                "7 0 R" => "/Subtype /Link /BS << /S /U >>",
                "8 0 R" => "/Subtype /Link /CA 5 0 R",
                _ => "/Subtype /Square /C [1 0 0]",
            };
            let id =
                d.add(format!("<< /Type /Annot /F 4 /Rect [40 40 160 160] {keys} >>").into_bytes());
            assert_eq!(format!("{id} 0 R"), *item);
        }
        let bytes = d.build("").bytes;
        let source = open(&bytes);
        let mut interpreter = Interpreter::new(&source, Options::default())
            .expect("interpreter")
            .value;
        interpreter.set_viewer_appearances(true);
        let page = source.page(1).expect("page").expect("readable");
        let run = interpreter.census(&page, &mut NoSink).expect("the run");
        let mut doc = open(&bytes);
        let plan = plan(keep, Types::All);
        let report = annots::apply(&mut doc, &plan, &EditOptions::default()).expect("flattened");
        let lines = |notes: Vec<Warning>| {
            let mut lines: Vec<_> = notes
                .into_iter()
                .filter(|note| !note.code.starts_with("annots."))
                .map(|note| (note.object, note.code, note.text))
                .collect();
            lines.sort();
            lines
        };
        (
            lines(run.warnings.into_iter().chain(run.repairs).collect()),
            lines(report.warnings),
        )
    };
    let square = "<< /Type /Annot /F 4 /Rect [40 40 160 160] /Subtype /Square /C [1 0 0]";
    let direct = [
        format!("{square} /CA 5 0 R >>"),
        "<< /Type /Annot /F 4 /Rect [20 20 60 60] /Subtype /Link /BS << /S /U >> >>".into(),
    ];
    let hidden = [
        "<< /Type /Annot /F 4 /Rect [20 20 60 60] /Subtype /Link /C [] /AP << /N 6 0 R >> >>",
        "<< /Type /Annot /F 5 /Rect [20 80 60 120] /Subtype /Foo /AP << /N 6 0 R >> >>",
    ];
    for (name, version, annots, least) in [
        ("an underline and its neighbour", "1.7", vec!["7 0 R"], 1),
        ("a looping /CA", "2.0", vec!["7 0 R", "8 0 R"], 2),
        (
            "two direct dictionaries",
            "1.7",
            direct.iter().map(String::as_str).collect(),
            2,
        ),
        // The appearance stamped without its border, the one taken out.
        (
            "a Link with /C [] and a type hidden by Invisible",
            "1.7",
            hidden.to_vec(),
            2,
        ),
        (
            "a Square of PDF 2.0",
            "2.0",
            vec!["7 0 R", "8 0 R", "9 0 R"],
            3,
        ),
    ] {
        let (page, report) = noted(version, &annots, Types::None);
        assert!(page.len() >= least, "{name}: {page:?}");
        assert_eq!(report, page, "{name}");
    }
    let mut doc = open(&inputs::pairs().bytes);
    let report = annots::apply(&mut doc, &Annotations::gs(&flat()), &EditOptions::default())
        .expect("flattened");
    let gone = (report.warnings.iter())
        .filter(|note| note.text == ifpdf_content::ANNOT_INVISIBLE_HIDES)
        .count();
    assert_eq!(gone, 1, "{:?}", report.warnings);
    // On a page only drawn the hidden one stays in `/Annots`, and the render of the page gives the note.
    let mut d = Doc::new();
    d.page_extra = format!("/Annots [{} {}]", direct[1], hidden[1]);
    d.ap(1, "");
    d.ap(2, "");
    let mut doc = open(&d.build("").bytes);
    doc.edits_for_drawing();
    let mut drawing = annots::flatten_for_drawing(&mut doc, &BTreeSet::from([1]), &(), |_, _| None);
    let mut notes = drawing.pages.remove(&1).expect("the page is written");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_viewer_appearances(true);
    let page = doc.page(1).expect("page").expect("readable");
    let run = interpreter.census(&page, &mut NoSink).expect("the run");
    notes.extend(run.warnings.into_iter().chain(run.repairs));
    let gone = (notes.iter())
        .filter(|note| note.text == ifpdf_content::ANNOT_INVISIBLE_HIDES)
        .count();
    assert_eq!(gone, 1, "only drawn: {notes:?}");
    let link = "<< /Type /Annot /F 4 /Rect [20 20 60 60] /Subtype /Link /BS << /W 2 >> \
                /AP << /N 6 0 R >> >>";
    let kept = [
        link,
        "<< /Type /Annot /Rect [20 80 60 120] /Subtype /3D /AP << /N 6 0 R >> >>",
        &format!("{square} >>"),
    ];
    let (page, report) = noted("1.7", &kept, only(&["Link"]));
    let bare = |lines: &[(Option<ObjId>, &'static str, String)]| {
        lines.iter().filter(|line| line.0.is_none()).count()
    };
    // The render notes the flat `Link` and the `3D` without Print; the flattening leaves the first
    // to the page and passes on the second, whose annotation leaves the file.
    assert_eq!(bare(&page), 2, "{page:?}");
    let passed: Vec<_> = report.iter().filter(|line| line.0.is_none()).collect();
    assert_eq!(passed.len(), 1, "{report:?}");
    assert_eq!(passed[0].2, ifpdf_model::ANNOT_NOT_PRINTED_3D);
}

/// Two annotations of one appearance stream without `/BBox` call one new form, its bytes and
/// dictionary with the `/BBox [0 0 1 1]` the run clips by, each at its own `/Rect` corner; the
/// original stays as it was and the note of the render is passed on. A `/BBox` of another form and
/// a stream without `/Resources` stay refused. A `3D` without Print leaves the file with one note
/// for the page. Catches the shared stream changed or copied per call, and an annotation removed in
/// silence.
#[test]
fn an_appearance_without_a_box_is_copied_once_with_one() {
    const REPAIR: &str = "annotation appearance has no /BBox: the appearance drawn without scaling, clipped to [0 0 1 1]";
    let build = |keys: &str| {
        let mut d = Doc::new();
        let ap = d.add(inputs::stream(
            &format!("/Type /XObject /Subtype /Form {keys}"),
            b"1 0 0 rg 0 0 1 1 re f",
        ));
        for corner in [40, 90] {
            d.annot(
                format!(
                    "<< /Type /Annot /Subtype /Stamp /F 4 /Rect [{corner} 40 160 160] \
                     /AP << /N {ap} 0 R >> >>"
                ),
                "Stamp",
                None,
                true,
            );
        }
        for _ in 0..2 {
            let keys = "<< /Type /Annot /Subtype /3D /F 0 /Rect [0 0 9 9] >>";
            d.annot(keys.into(), "3D", None, true);
        }
        let doc = open(&d.build("").bytes);
        (doc, ap)
    };
    for absent in ["", "/BBox null"] {
        let keys = format!("/Matrix [30 0 0 30 0 0] /Resources << >> {absent}");
        let (mut doc, ap) = build(&keys);
        let before = format!("{:?}", body(&doc, ap));
        let plan = Annotations::gs(&flat());
        let report = annots::apply(&mut doc, &plan, &EditOptions::default()).expect(absent);
        assert_eq!(report.stamped.values().sum::<usize>(), 2, "{report:?}");
        assert_eq!(format!("{:?}", body(&doc, ap)), before, "the original");

        let called = page_xobjects(&doc);
        assert_eq!(called.len(), 1, "{called:?}");
        assert!(!called.contains(&ap), "{called:?}");
        let written = forms(&doc);
        let [(dict, content)] = written.as_slice() else {
            panic!("{written:?}");
        };
        assert_eq!(content, "1 0 0 rg 0 0 1 1 re f");
        let ints = |key: &[u8]| match dict.get(key) {
            Some(Object::Array(items)) => items
                .iter()
                .map(|item| match item {
                    Object::Int(value) => *value,
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        assert_eq!(ints(b"BBox"), [0, 0, 1, 1]);
        assert_eq!(ints(b"Matrix"), [30, 0, 0, 30, 0, 0]);

        let page = doc.page(1).expect("page 1").expect("page");
        let mut content = String::new();
        for part in page.contents().expect("content").value {
            let stream = part.stream().expect("a content part").clone();
            let mut work = ifpdf_model::filter::Work::new(1 << 20);
            doc.decode(&stream, 1 << 20, &mut work, |chunk| {
                content.push_str(&String::from_utf8_lossy(chunk));
            })
            .expect("decoded");
        }
        for corner in ["1 0 0 1 40 40 cm", "1 0 0 1 90 40 cm"] {
            assert_eq!(content.matches(corner).count(), 1, "{content}");
        }
        let notes = |text: &str| {
            let same = report.warnings.iter().filter(|note| note.text == text);
            same.map(|note| note.code).collect::<Vec<_>>()
        };
        assert_eq!(notes(REPAIR), ["pdf.gs_repair"; 2]);
        assert_eq!(
            notes(ifpdf_model::ANNOT_NOT_PRINTED_3D),
            ["pdf.by_standard"]
        );
    }
    // The warnings are those of the appearance with the box.
    for (code, typed, keys) in [
        ("annots.opacity_1x", "/Subtype /Form", "/CA 0.5"),
        ("annots.dr", "/Subtype /Form", ""),
        ("annots.appearance_subtype", "", ""),
    ] {
        let warned = |bbox: &str| {
            let mut d = Doc::new();
            d.version = "1.7".into();
            let ap = d.add(inputs::stream(
                &format!("/Type /XObject {typed} /Resources << >> {bbox}"),
                if code == "annots.dr" {
                    b"BT /Helv 1 Tf (H) Tj ET".as_slice()
                } else {
                    b"0 0 1 1 re f"
                },
            ));
            let body = format!(
                "<< /Type /Annot /Subtype /Stamp /F 4 /Rect [40 40 41 41] {keys} \
                 /AP << /N {ap} 0 R >> >>"
            );
            d.annot(body, "Stamp", None, true);
            let form = "/DR << /Font << /Helv << /Type /Font /Subtype /Type1 \
                        /BaseFont /Helvetica >> >> >>";
            let mut doc = open(&d.build(form).bytes);
            let plan = Annotations::gs(&flat());
            let report = annots::apply(&mut doc, &plan, &EditOptions::default()).expect(code);
            let codes = report
                .warnings
                .iter()
                .map(|note| (note.code, note.text.clone()));
            codes
                .filter(|(code, _)| code.starts_with("annots."))
                .collect::<Vec<_>>()
        };
        let boxed = warned("/BBox [0 0 1 1]");
        assert!(boxed.iter().any(|(found, _)| *found == code), "{boxed:?}");
        assert_eq!(warned(""), boxed, "{code}");
    }
    for keys in ["/BBox [0 0 1] /Resources << >>", ""] {
        let (mut doc, _) = build(keys);
        let plan = Annotations::gs(&flat());
        let refusal = annots::apply(&mut doc, &plan, &EditOptions::default()).expect_err(keys);
        assert!(
            refusal.message.starts_with("annots.unsupported"),
            "{refusal:?}"
        );
    }
}

/// The form of a drawing holds the colour space and the font of a direct `/DR`, the space once for
/// the border and the text, and what the copies take counts in the limit of memory (256 MiB) before
/// they are made. Catches 300 copies of a megabyte that no limit knows, and a resource lost on the
/// way to the form.
#[test]
fn the_copies_of_a_direct_dr_count_before_they_are_made() {
    let run = |count: usize, space: usize, font: usize| {
        let mut d = Doc::new();
        let keys = "/Subtype /FreeText /Border [0 0 2] /Contents (H) /DA (/F 12 Tf /S cs 1 scn)";
        for _ in 0..count {
            let body = format!("<< /Type /Annot /F 4 /Rect [40 40 160 160] {keys} >>");
            d.annot(body, "", None, true);
        }
        let [space, font] = [space, font].map(|length| "a".repeat(length));
        let form = format!(
            "/DR << /ColorSpace << /S [/Indexed /DeviceRGB 255 ({space})] >> /Font << /F << /Type \
             /Font /Subtype /Type1 /BaseFont /Helvetica /Long ({font}) >> >> >>"
        );
        let mut doc = open(&d.build(&form).bytes);
        let options = EditOptions::default();
        let mut gauge = Gauge;
        let plan = Annotations::gs(&flat());
        let report = annots::prepare_gauged(&doc, &plan, &options, Some(&mut gauge))
            .and_then(|prepared| doc.edit_pages(|edit| prepared.commit(edit, &options)));
        (doc, report)
    };
    let (doc, report) = run(2, 1_000, 1_000);
    report.expect("two copies");
    let written = forms(&doc);
    assert_eq!(written.len(), 2);
    for (dict, content) in &written {
        assert!(content.contains("/C0 CS 1 SCN "), "{content}");
        assert!(content.contains("/C0 cs 1 scn "), "{content}");
        let Some(Object::Dict(resources)) = dict.get(b"Resources") else {
            panic!("{dict:?}");
        };
        for key in [b"ColorSpace".as_slice(), b"Font"] {
            let Some(Object::Dict(entries)) = resources.get(key) else {
                panic!("{resources:?}");
            };
            let copies: Vec<_> = (entries.iter())
                .map(|(_, entry)| match entry {
                    Object::Array(items) => items.last(),
                    Object::Dict(font) => font.get(b"Long"),
                    _ => None,
                })
                .map(|long| matches!(long, Some(Object::Str(bytes)) if bytes.len() == 1_000))
                .collect();
            assert_eq!(copies, [true], "{entries:?}");
        }
    }
    for (space, font) in [(1 << 20, 0), (1_000, 1 << 20)] {
        let refusal = run(300, space, font).1.expect_err("300 MB").message;
        assert!(refusal.contains("retained-memory limit"), "{refusal}");
    }
}

/// The three states of a question for presence. `/Resources` behind a chain that loops is
/// there, so an appearance without `/BBox` goes to the page run, which names the loop; `null`
/// and a missing object are not there, and it has no run.
#[test]
fn a_looping_resources_is_there_and_null_is_not() {
    let run = |resources: &str| {
        let mut d = Doc::new();
        let looping = d.add(b"5 0 R".to_vec());
        assert_eq!(looping, 5);
        let keys = format!("/Type /XObject /Subtype /Form /Resources {resources}");
        let ap = d.add(inputs::stream(&keys, b"0 0 1 1 re f"));
        let body = format!(
            "<< /Type /Annot /Subtype /Stamp /F 4 /Rect [40 40 41 41] /AP << /N {ap} 0 R >> >>"
        );
        d.annot(body, "Stamp", None, true);
        let mut doc = open(&d.build("").bytes);
        let plan = Annotations::gs(&flat());
        let report = annots::apply(&mut doc, &plan, &EditOptions::default());
        report.map(|report| report.stamped.values().sum::<usize>())
    };
    assert_eq!(run("<< >>"), Ok(1));
    let refusal = run("5 0 R").expect_err("a loop").message;
    assert!(
        refusal.contains("the page run: /Resources refers"),
        "{refusal}"
    );
    for absent in ["null", "999 0 R"] {
        let refusal = run(absent).expect_err(absent);
        assert!(!refusal.message.contains("the page run"), "{refusal:?}");
    }
}
