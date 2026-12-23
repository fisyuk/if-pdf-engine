//! Transfer layers (brief S1-33, A5): the selection of OCGs and `/D` lists, the states of copies,
//! OCGs with the same name, OC structures that became effective, `/Configs`, a direct OCG,
//! `objects`, the determinism of merging the layers of two inputs (A10). Merging the inputs' output
//! intents is a product step (S1-63). A source page enters by `Transfer::pages` (its insertion as a
//! form moved to Edit, S1-211).
use ifpdf_cos::testing::flat;
use ifpdf_model::{
    Body, Bytes, Dict, Document, Layout, Limits, ObjId, Object, SaveOptions, Transfer, Version,
    Warning,
};

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Catalog 1 (`catalog`), tree 2, page 3 (`page`), bodies `extra`.
fn doc(version: &str, catalog: &str, page: &str, extra: &[(u32, Vec<u8>)]) -> Document {
    let cat = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let pg = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] {page} >>");
    let mut objects: Vec<(u32, u16, &[u8])> = vec![
        (1, 0, cat.as_bytes()),
        (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, 0, pg.as_bytes()),
    ];
    objects.extend(extra.iter().map(|(n, b)| (*n, 0, b.as_slice())));
    open(&flat(version, &objects))
}

fn ocg(name: &str) -> Vec<u8> {
    format!("<< /Type /OCG /Name ({name}) >>").into_bytes()
}

/// A page whose content calls the OCG `used` through `/Properties`.
fn layered(catalog: &str, used: &[u32], extra: &[(u32, Vec<u8>)]) -> Document {
    let properties: String = used.iter().map(|n| format!("/p{n} {n} 0 R ")).collect();
    let content: String = used
        .iter()
        .map(|n| format!("/OC /p{n} BDC 0 g 0 0 5 5 re f EMC "))
        .collect();
    let mut bodies = vec![(4, stream("", content.as_bytes()))];
    bodies.extend(extra.iter().cloned());
    doc(
        "1.7",
        catalog,
        &format!("/Contents 4 0 R /Resources << /Properties << {properties}>> >>"),
        &bodies,
    )
}

fn fresh() -> Document {
    Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap()
}

fn insert(transfer: &mut Transfer<'_>, target: &mut Document) -> Vec<Warning> {
    transfer.pages(target, &[1], 1).unwrap().warnings
}

fn value(doc: &Document, object: &Object) -> Object {
    match object {
        Object::Ref(at) => match doc.get(*at).unwrap().unwrap().body.clone() {
            Body::Object(object) => object,
            Body::Stream(stream) => Object::Dict(stream.dict),
        },
        other => other.clone(),
    }
}

fn props(doc: &Document) -> Dict {
    match value(doc, doc.catalog().get(b"OCProperties").unwrap()) {
        Object::Dict(dict) => dict,
        other => panic!("{other:?}"),
    }
}

fn d(doc: &Document) -> Dict {
    match value(doc, props(doc).get(b"D").unwrap()) {
        Object::Dict(dict) => dict,
        other => panic!("{other:?}"),
    }
}

fn refs(object: Option<&Object>) -> Vec<ObjId> {
    match object {
        Some(Object::Array(items)) => items.iter().filter_map(Object::as_ref_id).collect(),
        _ => Vec::new(),
    }
}

fn codes(warnings: &[Warning]) -> Vec<&'static str> {
    warnings.iter().map(|w| w.code).collect()
}

/// A target without `/OCProperties` ← a source with them: the dictionary is created at the last
/// index; only the reached OCGs are transferred; the lists are selected; the states of the copies
/// are as the originals'.
#[test]
fn new_oc_properties_from_source() {
    let src = layered(
        "/OCProperties << /OCGs [10 0 R 11 0 R 12 0 R 13 0 R] /D << /Name (Cfg) /OFF [11 0 R 13 0 R] \
         /Order [(Label) 10 0 R [11 0 R] 13 0 R [12 0 R]] /RBGroups [[10 0 R 13 0 R] [13 0 R]] \
         /Locked [11 0 R 13 0 R] /AS [<< /Event /Print /OCGs [11 0 R 12 0 R 13 0 R] /Category [/Print] >>] >> >>",
        &[10, 11, 12],
        &[
            (10, ocg("A")),
            (11, ocg("B")),
            (
                12,
                b"<< /Type /OCG /Name (C) /Usage << /Print << /PrintState /OFF >> >> >>".to_vec(),
            ),
            (13, ocg("D")),
        ],
    );
    // 12: on by `/D`, off in print (`/AS`) — the copy goes by `/D`.
    let source_layers = src.layers().unwrap();
    assert!(source_layers.is_on_default(id(12)) && !source_layers.is_on(id(12)));
    let mut target = fresh();
    let mut transfer = Transfer::new(&src);
    let moved = transfer.pages(&mut target, &[1], 1).unwrap();
    assert_eq!(moved.report.layers, 3);
    // Every copy of the call, `/OCProperties` last.
    let at = target
        .catalog()
        .get(b"OCProperties")
        .and_then(Object::as_ref_id)
        .unwrap();
    assert_eq!(
        at.num,
        3 + moved.report.copied as u32 - 1,
        "last index of the call"
    );
    let copies = transfer
        .objects(&mut target, &[id(10), id(11), id(12)])
        .unwrap()
        .value;
    assert_eq!(refs(props(&target).get(b"OCGs")), copies);
    let d = d(&target);
    assert_eq!(d.get(b"Name"), Some(&Object::Str(b"Cfg".to_vec())));
    assert_eq!(refs(d.get(b"OFF")), vec![copies[1]]);
    let r = |k: usize| Object::Ref(copies[k]);
    // `[(Label) 10 [11] 13 [12]]`: 13 left, its sublayers `[12]` are expanded one level up.
    assert_eq!(
        d.get(b"Order"),
        Some(&Object::Array(vec![
            Object::Str(b"Label".to_vec()),
            r(0),
            Object::Array(vec![r(1)]),
            r(2),
        ]))
    );
    assert_eq!(
        d.get(b"RBGroups"),
        Some(&Object::Array(vec![Object::Array(vec![r(0)])]))
    );
    assert_eq!(refs(d.get(b"Locked")), vec![copies[1]]);
    let Some(Object::Array(usage)) = d.get(b"AS") else {
        panic!()
    };
    let Object::Dict(usage) = &usage[0] else {
        panic!()
    };
    assert_eq!(refs(usage.get(b"OCGs")), vec![copies[1], copies[2]]);
    let target_layers = target.layers().unwrap();
    for (original, copy) in [10, 11, 12].into_iter().zip(&copies) {
        assert_eq!(
            source_layers.is_on(id(original)),
            target_layers.is_on(*copy)
        );
        assert_eq!(
            source_layers.is_on_default(id(original)),
            target_layers.is_on_default(*copy)
        );
    }
}

/// The source `/Order` is a top-level list; a label without content leaves, the sublayers of an OCG
/// that left are expanded one level up.
#[test]
fn sublayers_of_a_missing_parent_are_flattened() {
    let src = layered(
        "/OCProperties << /OCGs [10 0 R 11 0 R 12 0 R] /D << /Order [10 0 R [11 0 R 12 0 R] [(Empty) 10 0 R]] >> >>",
        &[11, 12],
        &[
            (10, ocg("Parent")),
            (11, ocg("Child1")),
            (12, ocg("Child2")),
        ],
    );
    let mut target = fresh();
    let mut transfer = Transfer::new(&src);
    insert(&mut transfer, &mut target);
    let copies = transfer
        .objects(&mut target, &[id(11), id(12)])
        .unwrap()
        .value;
    assert_eq!(
        d(&target).get(b"Order"),
        Some(&Object::Array(vec![
            Object::Ref(copies[0]),
            Object::Ref(copies[1])
        ]))
    );
}

/// An OCG at once in `/ON` and `/OFF` with the source's `/BaseState /OFF`: the copy is by `base`;
/// the copy's `is_on` = the original's. A target with `/OCProperties` (`/BaseState` ON and OFF):
/// the states are kept, the target's `/Order` is appended to.
#[test]
fn states_survive_both_base_states() {
    let src = layered(
        "/OCProperties << /OCGs [10 0 R 11 0 R 12 0 R] /D << /BaseState /OFF /ON [10 0 R 12 0 R] /OFF [12 0 R] /Order [10 0 R 11 0 R 12 0 R] >> >>",
        &[10, 11, 12],
        &[(10, ocg("On")), (11, ocg("Off")), (12, ocg("Both"))],
    );
    for base in ["ON", "OFF"] {
        let target_bytes = flat(
            "1.7",
            &[
                (
                    1,
                    0,
                    b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] /D 6 0 R >> >>",
                ),
                (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                (3, 0, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
                (5, 0, b"<< /Type /OCG /Name (Own) >>"),
                (
                    6,
                    0,
                    format!("<< /BaseState /{base} /ON [5 0 R] /Order [5 0 R] >>").as_bytes(),
                ),
            ],
        );
        let mut target = open(&target_bytes);
        let mut transfer = Transfer::new(&src);
        insert(&mut transfer, &mut target);
        let copies = transfer
            .objects(&mut target, &[id(10), id(11), id(12)])
            .unwrap()
            .value;
        let (sl, tl) = (src.layers().unwrap(), target.layers().unwrap());
        for (original, copy) in [10, 11, 12].into_iter().zip(&copies) {
            assert_eq!(sl.is_on(id(original)), tl.is_on(*copy), "{base} {original}");
        }
        assert!(tl.is_on(id(5)), "the own OCG of the target is as before");
        let order = refs(d(&target).get(b"Order"));
        assert_eq!(order[0], id(5));
        assert_eq!(&order[1..], &copies[..]);
        // 2: the page tree root, changed by the insertion of the page.
        assert_eq!(
            target
                .store()
                .changed()
                .filter(|c| c.num < 7)
                .collect::<Vec<_>>(),
            vec![id(1), id(2), id(6)]
        );
    }
}

/// OCGs with the same name: two objects; the same states — no warning, different ones —
/// `transfer.layer_name`; a target OCG is turned off only through `/AS` with `Print` (by `base` it
/// is on), the copy is on — no warning.
#[test]
fn same_named_layers() {
    let src = layered(
        "/OCProperties << /OCGs [10 0 R] /D << >> >>",
        &[10],
        &[(10, ocg("Shared"))],
    );
    let target_with = |state: &str| {
        open(&flat(
            "1.7",
            &[
                (1, 0, format!("<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] /D << {state} >> >> >>").as_bytes()),
                (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                (3, 0, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
                (5, 0, b"<< /Type /OCG /Name (Shared) /Usage << /Print << /PrintState /OFF >> >> >>"),
            ],
        ))
    };
    for (state, warned) in [
        ("", false),
        ("/OFF [5 0 R]", true),
        (
            "/AS [<< /Event /Print /OCGs [5 0 R] /Category [/Print] >>]",
            false,
        ),
    ] {
        let mut target = target_with(state);
        let mut transfer = Transfer::new(&src);
        let warnings = insert(&mut transfer, &mut target);
        assert_eq!(
            codes(&warnings).contains(&"transfer.layer_name"),
            warned,
            "{state}"
        );
        assert_eq!(refs(props(&target).get(b"OCGs")).len(), 2, "two objects");
    }
}

/// The target layer lists by OCG names: `OCGs` and the `/D` lists.
fn named_lists(doc: &Document) -> Vec<(String, String)> {
    fn show(doc: &Document, object: &Object) -> String {
        match object {
            Object::Ref(at) => match value(doc, object) {
                Object::Dict(dict) => match (dict.get(b"Name"), dict.get(b"K")) {
                    (Some(Object::Str(name)), Some(Object::Int(k))) => {
                        format!("{}{k}", String::from_utf8_lossy(name))
                    }
                    (Some(Object::Str(name)), _) => String::from_utf8_lossy(name).into_owned(),
                    _ => format!("{at:?}"),
                },
                other => show(doc, &other),
            },
            Object::Array(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(|item| show(doc, item))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            other => format!("{other:?}"),
        }
    }
    let (props, d) = (props(doc), d(doc));
    let mut out = vec![(
        "OCGs".to_string(),
        show(doc, props.get(b"OCGs").unwrap_or(&Object::Null)),
    )];
    for key in ["OFF", "ON", "Order", "RBGroups", "Locked"] {
        let list = d.get(key.as_bytes()).map(|v| value(doc, v));
        out.push((key.into(), list.map_or(String::new(), |v| show(doc, &v))));
    }
    out
}

/// Zh4 of the diff review: the layer lists do not depend on how the pages are split into calls.
/// Pages 1–3 call P, C1, C2 (`/Order [P [C1 C2]]`, `/RBGroups [[C1 C2]]`; C1 and C2 have the same
/// name, C1 is on, C2 is not); one call and three — the same lists, without warnings, and another
/// source's contribution between the calls stays in place.
#[test]
fn layer_lists_do_not_depend_on_calls() {
    let page = |n: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents {} 0 R /Resources \
             << /Properties << /p {n} 0 R >> >> >>",
            n + 10
        )
        .into_bytes()
    };
    let content = stream("", b"/OC /p BDC 0 g 0 0 5 5 re f EMC");
    let catalog = b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [10 0 R 11 0 R 12 0 R] \
        /D << /OFF [10 0 R 12 0 R] /Order [10 0 R [11 0 R 12 0 R]] /RBGroups [[11 0 R 12 0 R]] \
        /Locked [11 0 R] >> >> >>";
    let (p3, p4, p5) = (page(10), page(11), page(12));
    let src = open(&flat(
        "1.7",
        &[
            (1, 0, catalog),
            (
                2,
                0,
                b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>",
            ),
            (3, 0, &p3),
            (4, 0, &p4),
            (5, 0, &p5),
            (10, 0, &ocg("P")),
            (11, 0, b"<< /Type /OCG /Name (C) /K 1 >>"),
            (12, 0, b"<< /Type /OCG /Name (C) /K 2 >>"),
            (20, 0, &content),
            (21, 0, &content),
            (22, 0, &content),
        ],
    ));
    let other = layered(
        "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] /Order [10 0 R] >> >>",
        &[10],
        &[(10, ocg("Q"))],
    );
    let options = 1usize;
    let run = |calls: &[&[usize]]| {
        let mut target = fresh();
        let mut transfer = Transfer::new(&src);
        let mut second = Transfer::new(&other);
        for (k, pages) in calls.iter().enumerate() {
            let moved = transfer.pages(&mut target, pages, options).unwrap();
            assert!(codes(&moved.warnings).is_empty(), "{:?}", moved.warnings);
            if k == 0 {
                insert(&mut second, &mut target);
            }
        }
        named_lists(&target)
    };
    let one = run(&[&[1, 2, 3]]);
    assert_eq!(
        one,
        [
            ("OCGs", "[P C1 C2 Q]"),
            ("OFF", "[P C2 Q]"),
            ("ON", ""),
            ("Order", "[P [C1 C2] Q]"),
            ("RBGroups", "[[C1 C2]]"),
            ("Locked", "[C1]"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
    );
    assert_eq!(run(&[&[1], &[2], &[3]]), one);
    assert_eq!(run(&[&[1], &[3], &[2], &[3]]), one);
}

/// Zh4, an accepted deviation: a source's contribution to a list it had not entered anything into
/// before is appended to the end. Page 1 calls A (on), page 2 — B (off); between the calls another
/// source enters Q (off). One call gives `/OFF [B Q]`, two — `/OFF [Q B]`; the lists where the
/// source's contribution was there from the first call — in place.
#[test]
fn first_contribution_to_a_list_goes_last() {
    let page = |n: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents {} 0 R /Resources \
             << /Properties << /p {n} 0 R >> >> >>",
            n + 10
        )
        .into_bytes()
    };
    let content = stream("", b"/OC /p BDC 0 g 0 0 5 5 re f EMC");
    let catalog = b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [10 0 R 11 0 R] \
        /D << /OFF [11 0 R] /Order [10 0 R 11 0 R] >> >> >>";
    let (p3, p4) = (page(10), page(11));
    let src = open(&flat(
        "1.7",
        &[
            (1, 0, catalog),
            (2, 0, b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
            (3, 0, &p3),
            (4, 0, &p4),
            (10, 0, &ocg("A")),
            (11, 0, &ocg("B")),
            (20, 0, &content),
            (21, 0, &content),
        ],
    ));
    let other = layered(
        "/OCProperties << /OCGs [10 0 R] /D << /OFF [10 0 R] /Order [10 0 R] >> >>",
        &[10],
        &[(10, ocg("Q"))],
    );
    let options = 1usize;
    let run = |calls: &[&[usize]]| {
        let mut target = fresh();
        let mut transfer = Transfer::new(&src);
        let mut second = Transfer::new(&other);
        for (k, pages) in calls.iter().enumerate() {
            transfer.pages(&mut target, pages, options).unwrap();
            if k == 0 {
                insert(&mut second, &mut target);
            }
        }
        named_lists(&target)
    };
    let expected = |off: &str| {
        [
            ("OCGs", "[A B Q]"),
            ("OFF", off),
            ("ON", ""),
            ("Order", "[A B Q]"),
            ("RBGroups", ""),
            ("Locked", ""),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
    };
    assert_eq!(run(&[&[1, 2]]), expected("[B Q]"));
    assert_eq!(run(&[&[1], &[2]]), expected("[Q B]"));
}

/// Ones that became effective: an OCG outside `/OCGs` — by `base`, `transfer.ocg_unlisted`; a
/// source without `/OCProperties` → a target with them and without them — on, `transfer.oc_revived`
/// (the hiding OCMD is counted, not those whose `/VE` shows with every OCG on); the order of the inputs does not change visibility.
#[test]
fn revived_layers() {
    let unlisted = layered(
        "/OCProperties << /OCGs [] /D << /OFF [10 0 R] >> >>",
        &[10],
        &[(10, ocg("U"))],
    );
    let mut target = fresh();
    let mut transfer = Transfer::new(&unlisted);
    let warnings = insert(&mut transfer, &mut target);
    assert!(codes(&warnings).contains(&"transfer.ocg_unlisted"));
    let copy = transfer.objects(&mut target, &[id(10)]).unwrap().value[0];
    assert!(!target.layers().unwrap().is_on(copy), "by base: off");

    let bare = layered(
        "",
        &[10, 11, 12, 13],
        &[
            (10, ocg("Bare")),
            (11, b"<< /Type /OCMD /OCGs [10 0 R] /P /AllOff >>".to_vec()),
            (
                12,
                b"<< /Type /OCMD /OCGs [10 0 R] /P /AllOff /VE [/And 10 0 R] >>".to_vec(),
            ),
            (13, b"<< /Type /OCMD /VE [/Not [/Not 10 0 R]] >>".to_vec()),
        ],
    );
    let declared = layered(
        "/OCProperties << /OCGs [10 0 R] /D << >> >>",
        &[10],
        &[(10, ocg("Decl"))],
    );
    let mut target = fresh();
    let mut first = Transfer::new(&bare);
    let warnings = insert(&mut first, &mut target);
    let revived: Vec<&Warning> = warnings
        .iter()
        .filter(|w| w.code == "transfer.oc_revived")
        .collect();
    assert_eq!(revived.len(), 1);
    assert!(
        revived[0]
            .text
            .contains("hiding OCMDs (/P /AllOff, /AnyOff, /VE with Not): 1"),
        "{}",
        revived[0].text
    );
    let mut second = Transfer::new(&declared);
    insert(&mut second, &mut target);
    let a = first.objects(&mut target, &[id(10)]).unwrap().value[0];
    let b = second.objects(&mut target, &[id(10)]).unwrap().value[0];
    let layers = target.layers().unwrap();
    let forward = (layers.is_on(a), layers.is_on(b));
    assert_eq!(forward, (true, true));

    let mut target = fresh();
    let mut second = Transfer::new(&declared);
    insert(&mut second, &mut target);
    let mut first = Transfer::new(&bare);
    let warnings = insert(&mut first, &mut target);
    assert!(codes(&warnings).contains(&"transfer.oc_revived"));
    let a = first.objects(&mut target, &[id(10)]).unwrap().value[0];
    let b = second.objects(&mut target, &[id(10)]).unwrap().value[0];
    let layers = target.layers().unwrap();
    assert_eq!(
        (layers.is_on(a), layers.is_on(b)),
        forward,
        "order of the inputs"
    );
}

/// The OCMDs of a source without `/OCProperties` that hide share one `/VE` array: they are counted
/// under one budget of elements, `Limits::value_items` of the source. Past it the count names itself
/// a lower bound, and an OCMD that hides by `/P` alone still counts.
#[test]
fn hiding_ocmds_are_counted_under_one_budget() {
    const SHARED: usize = 40;
    const OCMDS: u32 = 5;
    let mut extra = vec![
        (10, ocg("G")),
        (11, b"[/Not 10 0 R]".to_vec()),
        (
            12,
            format!("[/And 11 0 R{}]", " 10 0 R".repeat(SHARED - 2)).into_bytes(),
        ),
        (13, b"<< /Type /OCMD /OCGs [10 0 R] /P /AllOff >>".to_vec()),
    ];
    let shared = 20..20 + OCMDS;
    extra.extend(
        shared
            .clone()
            .map(|n| (n, b"<< /Type /OCMD /VE 12 0 R >>".to_vec())),
    );
    let used: Vec<u32> = shared.chain([13]).collect();
    let source = layered("", &used, &extra);
    let bytes = source.save(&SaveOptions::default()).unwrap().bytes.to_vec();
    let count = |value_items: usize| {
        let limits = Limits {
            value_items,
            ..Limits::default()
        };
        let source = Document::open(Bytes::from(bytes.clone()), &limits).unwrap();
        let warnings = insert(&mut Transfer::new(&source), &mut fresh());
        let revived = warnings
            .iter()
            .find(|w| w.code == "transfer.oc_revived")
            .unwrap();
        let (_, tail) = revived.text.split_once("/VE with Not): ").unwrap();
        tail.split_once(" —").unwrap().0.to_string()
    };
    // One reading: the shared array and the `/Not` in it.
    let one = SHARED + 2;
    let all = OCMDS as usize;
    assert_eq!(count(all * one), format!("{}", all + 1));
    assert_eq!(count(all * one - 1), format!("at least {all}"));
    assert_eq!(count(2 * one), "at least 3");
}

/// `/Configs` — `transfer.layer_configs`; a direct OCG — direct; `objects` with an OC object enters
/// the OCG the same way.
#[test]
fn configs_direct_ocg_and_objects() {
    let src = layered(
        "/OCProperties << /OCGs [10 0 R] /D << >> /Configs [<< /Name (Alt) >>] >>",
        &[10],
        &[(10, ocg("L")), (11, b"<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /OC 10 0 R /Length 0 >>\nstream\n\nendstream".to_vec())],
    );
    let mut target = fresh();
    let mut transfer = Transfer::new(&src);
    assert!(codes(&insert(&mut transfer, &mut target)).contains(&"transfer.layer_configs"));

    let mut target = fresh();
    let mut transfer = Transfer::new(&src);
    let moved = transfer.objects(&mut target, &[id(11)]).unwrap();
    assert_eq!(moved.report.layers, 1);
    assert_eq!(refs(props(&target).get(b"OCGs")).len(), 1);

    let direct = layered(
        "/OCProperties << /OCGs [] /D << >> >>",
        &[],
        &[(10, b"<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /OC << /Type /OCG /Name (Direct) >> /Length 0 >>\nstream\n\nendstream".to_vec())],
    );
    let mut target = fresh();
    let copy = Transfer::new(&direct)
        .objects(&mut target, &[id(10)])
        .unwrap();
    assert_eq!(copy.report.layers, 0);
    let Object::Dict(xobject) = value(&target, &Object::Ref(copy.value[0])) else {
        panic!()
    };
    assert!(
        matches!(xobject.get(b"OC"), Some(Object::Dict(_))),
        "a direct OCG is direct"
    );
}

/// A10 (S1-33; diff review of S1-63, S1): the layers of two inputs twice on fresh targets — the
/// same `Classic` bytes; `save(open(save(x))) == save(x)`. With output intents — `pdfe-assembly`,
/// `same_layers_same_bytes`.
#[test]
fn same_layers_same_bytes() {
    let one = layered(
        "/OCProperties << /OCGs [10 0 R 11 0 R] /D << /OFF [11 0 R] /Order [10 0 R 11 0 R] >> >>",
        &[10, 11],
        &[(10, ocg("A")), (11, ocg("B"))],
    );
    let two = layered(
        "/OCProperties << /OCGs [10 0 R 11 0 R] /D << /Order [11 0 R [10 0 R]] /Locked [10 0 R] >> >>",
        &[10, 11],
        &[(10, ocg("B")), (11, ocg("C"))],
    );
    let options = SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    };
    let run = || {
        // A target with a page: a document without pages is not written.
        let mut target = doc("1.7", "", "", &[]);
        let mut first = Transfer::new(&one);
        let mut second = Transfer::new(&two);
        insert(&mut first, &mut target);
        insert(&mut second, &mut target);
        let saved = target.save(&options).unwrap().bytes.to_vec();
        let again = open(&saved).save(&options).unwrap().bytes.to_vec();
        (saved, again)
    };
    let (first, reread) = run();
    assert_eq!(run().0, first);
    assert_eq!(reread, first);
    // The layers of both inputs are merged: `B` with the same name — two objects (as
    // `same_named_layers`).
    assert_eq!(refs(props(&open(&first)).get(b"OCGs")).len(), 2 + 2);
}

/// S1-180 P2 T4 F3 (D3): the source's `/OCProperties` by the chain 20 -> 21 transfers as with
/// `/OCProperties 21 0 R`: the OCG and its off state reach the target (ISO 32000-2 §7.3.10). F4: a
/// chain that loops refuses with the loop text.
#[test]
fn chained_oc_properties_transfer_as_the_end() {
    let props = b"<< /OCGs [10 0 R] /D << /OFF [10 0 R] >> >>".to_vec();
    let moved = |catalog: &str, more: Vec<(u32, Vec<u8>)>| {
        let mut extra = vec![(10, ocg("A"))];
        extra.extend(more);
        let src = layered(catalog, &[10], &extra);
        let mut target = fresh();
        let result = Transfer::new(&src)
            .pages(&mut target, &[1], 1)
            .map(|moved| moved.report.layers)
            .map_err(|error| error.message);
        let off = result.is_ok().then(|| refs(d(&target).get(b"OFF")).len());
        (result, off)
    };
    let chained = moved(
        "/OCProperties 20 0 R",
        vec![(20, b"21 0 R".to_vec()), (21, props.clone())],
    );
    let twin = moved("/OCProperties 21 0 R", vec![(21, props.clone())]);
    assert_eq!(twin, (Ok(1), Some(1)));
    assert_eq!(chained, twin);
    // The target's `/OCProperties` by a chain: the change is written at its end, the chain stays.
    let src = layered(
        "/OCProperties 21 0 R",
        &[10],
        &[(10, ocg("A")), (21, props)],
    );
    let chain = [
        (20, b"21 0 R".to_vec()),
        (21, b"<< /OCGs [30 0 R] /D << >> >>".to_vec()),
        (30, ocg("T")),
    ];
    let mut target = doc("1.7", "/OCProperties 20 0 R", "", &chain);
    Transfer::new(&src).pages(&mut target, &[1], 1).unwrap();
    assert_eq!(value(&target, &Object::Ref(id(20))), Object::Ref(id(21)));
    let Object::Dict(end) = value(&target, &Object::Ref(id(21))) else {
        panic!("not a dictionary");
    };
    assert_eq!(refs(end.get(b"OCGs")).len(), 2);
    // A chain that loops there (the source's loop refuses at the model's read).
    let loops = [(20, b"21 0 R".to_vec()), (21, b"20 0 R".to_vec())];
    let mut target = doc("1.7", "/OCProperties 20 0 R", "", &loops);
    let error = Transfer::new(&src)
        .pages(&mut target, &[1], 1)
        .err()
        .map(|error| error.message);
    assert_eq!(
        error.as_deref(),
        Some("/OCProperties: a value refers to a reference chain that loops at object 20 0")
    );
}
