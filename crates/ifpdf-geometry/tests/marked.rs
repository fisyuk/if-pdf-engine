//! The marked content in effect at each painted object, under `Options::marked`.
//! Synthetic pages with generic tags and keys only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;
mod support;

use std::sync::Arc;

use ifpdf_geometry::{Marked, Node, OcEntry, Options, PageGeometry, Properties};
use ifpdf_model::Document;
use support::{open, stream};

/// A path in the default colour (DeviceGray black).
const PATH: &str = "0 0 10 10 re f";

/// A form XObject of `content`; `resources` is its `/Resources` entry, if any.
fn form(resources: &str, content: &str) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 50 50] {resources}"),
        content.as_bytes(),
    )
}

/// A document of one page: 1 the catalog (with `catalog` added), 2 the pages, 3 the page with
/// `resources`, 4 its `content`, then `rest` from object 5 on.
fn page(catalog: &str, resources: &str, content: &str, rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /Contents 4 0 R \
             /Resources << {resources} >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend(rest);
    open(&objects)
}

fn geometry(doc: &Document, options: &Options) -> PageGeometry {
    let page = doc.page(1).expect("page 1").expect("page");
    PageGeometry::new(doc, &page, options).expect("a walk")
}

fn marked(doc: &Document) -> PageGeometry {
    let mut options = Options::default();
    options.marked = true;
    geometry(doc, &options)
}

fn dict(entries: &[(&str, Node)]) -> Node {
    Node::Dict(
        entries
            .iter()
            .map(|(key, node)| (key.as_bytes().to_vec(), node.clone()))
            .collect(),
    )
}

fn object(num: u32, node: Node) -> Node {
    Node::Object {
        id: [num, 0],
        node: Box::new(node),
    }
}

/// The tags of an object's stack, innermost first.
fn tags(geometry: &PageGeometry, level: Option<u32>) -> Vec<Option<Vec<u8>>> {
    geometry
        .marked_stack(level)
        .map(|level| level.tag.as_deref().map(<[u8]>::to_vec))
        .collect()
}

fn tag(text: &str) -> Option<Vec<u8>> {
    Some(text.as_bytes().to_vec())
}

/// The entry of a named level.
fn entry(level: &Marked) -> (&[u8], Option<&Arc<Node>>) {
    match &level.properties {
        Properties::Named { name, entry } => (name, entry.as_ref()),
        other => panic!("not named: {other:?}"),
    }
}

/// T1: stacks inside forms. The stack at a `Do` is the `Form` object's, and the form's objects
/// add the form's own levels; a form placed twice under one stack shares its levels; a named
/// property list is found in the form's own `/Properties`; tags, names and trees are shared.
#[test]
fn stacks_in_forms() {
    let content =
        format!("/T1 BMC /T2 <</K 1 /S (a)>> BDC {PATH} /Fm Do /Fm Do EMC EMC {PATH} /Fm Do");
    let doc = page(
        "",
        "/XObject << /Fm 5 0 R >>",
        &content,
        vec![
            form(
                "/Resources << /Properties << /P0 7 0 R >> >>",
                &format!("/T3 /P0 BDC {PATH} EMC"),
            ),
            b"null".to_vec(),
            b"<< /K 2 /R 8 0 R >>".to_vec(),
            b"<< /Back 7 0 R >>".to_vec(),
        ],
    );
    let on = marked(&doc);
    let objects = on.objects();
    assert_eq!(objects.len(), 8, "{objects:?}");
    let at = |index: usize| objects[index].marked;
    // The first path: `[T2 Inline {K 1, S (a)}, T1 Absent]`.
    let first: Vec<&Marked> = on.marked_stack(at(0)).collect();
    assert_eq!(tags(&on, at(0)), [tag("T2"), tag("T1")]);
    let inline = dict(&[("K", Node::Int(1)), ("S", Node::String(b"a".to_vec()))]);
    assert_eq!(first[0].properties, Properties::Inline(Arc::new(inline)));
    assert_eq!(first[1].properties, Properties::Absent);
    // The first two `Form` objects: the stack at the `Do`.
    assert_eq!((at(1), at(3)), (at(0), at(0)));
    // The form's path: `T3 Named {P0, Object 7 {K 2, R Object 8 {Back Seen 7}}}` above them.
    assert_eq!(tags(&on, at(2)), [tag("T3"), tag("T2"), tag("T1")]);
    let level = &on.marked()[at(2).unwrap() as usize];
    assert_eq!(level.below, at(0));
    let tree = object(
        7,
        dict(&[
            ("K", Node::Int(2)),
            ("R", object(8, dict(&[("Back", Node::Seen([7, 0]))]))),
        ]),
    );
    let (name, found) = entry(level);
    assert_eq!((name, found.map(|tree| &**tree)), (&b"P0"[..], Some(&tree)));
    // Both placements give equal indices; after `EMC EMC` nothing is open.
    assert_eq!(at(4), at(2));
    assert_eq!((at(5), at(6)), (None, None));
    // The third placement: `[T3 Named {P0, …}]` alone, a new level of the same allocations.
    assert_eq!(tags(&on, at(7)), [tag("T3")]);
    assert_eq!(on.marked().len(), 4);
    let alone = &on.marked()[at(7).unwrap() as usize];
    assert_eq!(alone.below, None);
    let (tag_a, tag_b) = (level.tag.as_ref().unwrap(), alone.tag.as_ref().unwrap());
    assert!(Arc::ptr_eq(tag_a, tag_b));
    match (&level.properties, &alone.properties) {
        (
            Properties::Named {
                name: a,
                entry: Some(x),
            },
            Properties::Named {
                name: b,
                entry: Some(y),
            },
        ) => assert!(Arc::ptr_eq(a, b) && Arc::ptr_eq(x, y)),
        other => panic!("not two named levels: {other:?}"),
    }
    // A second walk gives equal tables and indices.
    let again = marked(&doc);
    assert_eq!(again.marked(), on.marked());
    assert_eq!(again.objects(), on.objects());
    // Off: nothing kept, and every object and warning as with the switch on, `marked` aside.
    let off = geometry(&doc, &Options::default());
    assert!(off.marked().is_empty());
    let expected: Vec<_> = objects
        .iter()
        .cloned()
        .map(|mut object| {
            object.marked = None;
            object
        })
        .collect();
    assert_eq!(off.objects(), expected.as_slice());
    assert_eq!(off.warnings(), on.warnings());
}

/// T2: broken marked content, read as the interpreter reads it (D2), and the property lists the
/// quiet search finds, misses or cannot read (D5), on the page and in forms with and without
/// their own `/Properties`.
#[test]
fn broken_marked_content() {
    let content = format!(
        "EMC /OC /L0 BDC /T1 BMC /Fa Do {PATH} /Fb Do {PATH} EMC \
         /X /T5 /P0 BDC {PATH} EMC /T6 /Missing BDC {PATH} EMC /T7 /Loop BDC {PATH} EMC \
         /T8 5 BDC {PATH} EMC /Fc Do /Fd Do"
    );
    let doc = page(
        "/OCProperties << /OCGs [11 0 R] /D << >> >>",
        "/XObject << /Fa 5 0 R /Fb 6 0 R /Fc 7 0 R /Fd 8 0 R /Fe 12 0 R >> \
         /Properties << /L0 11 0 R /P0 << /K 0 >> /Loop 9 0 R >>",
        &content,
        vec![
            form("", &format!("/T4 BMC {PATH}")),
            form("", &format!("EMC EMC {PATH}")),
            form(
                "/Resources << /ProcSet [/PDF] >>",
                &format!("/T9 /P0 BDC {PATH} EMC"),
            ),
            form(
                "/Resources null",
                &format!("/T10 /P0 BDC /Fe Do EMC /T11 /P0 BDC {PATH} EMC"),
            ),
            b"10 0 R".to_vec(),
            b"9 0 R".to_vec(),
            b"<< /Type /OCG /Name (L0) >>".to_vec(),
            form("/Resources << >>", PATH),
        ],
    );
    let on = marked(&doc);
    let objects = on.objects();
    let stacks: Vec<_> = objects.iter().map(|o| tags(&on, o.marked)).collect();
    let oc = tag("OC");
    let t = |name: &str| tag(name);
    // Fa (a form), its path, the path after it, Fb, its path, the path after it.
    assert_eq!(stacks[0], [t("T1"), oc.clone()]);
    assert_eq!(stacks[1], [t("T4"), t("T1"), oc.clone()]);
    assert_eq!(stacks[2], [t("T4"), t("T1"), oc.clone()]);
    assert_eq!(stacks[3], [t("T4"), t("T1"), oc.clone()]);
    assert_eq!(stacks[4], std::slice::from_ref(&oc));
    assert_eq!(stacks[5], std::slice::from_ref(&oc));
    // T5 with P0's entry, the extra operand left out.
    let p0 = dict(&[("K", Node::Int(0))]);
    let level = |index: usize| &on.marked()[objects[index].marked.unwrap() as usize];
    assert_eq!(stacks[6], [t("T5")]);
    assert_eq!(entry(level(6)), (&b"P0"[..], Some(&Arc::new(p0.clone()))));
    // `Missing` and `Loop`: no entry; the page answers.
    assert_eq!(stacks[7], [t("T6")]);
    assert_eq!(entry(level(7)), (&b"Missing"[..], None));
    assert_eq!(stacks[8], [t("T7")]);
    assert_eq!(entry(level(8)), (&b"Loop"[..], None));
    // T8: an inline number.
    assert_eq!(stacks[9], [t("T8")]);
    assert_eq!(
        level(9).properties,
        Properties::Inline(Arc::new(Node::Int(5)))
    );
    // Fc (a form), its T9 path; Fd (a form), T10 over Fe (a form) and its path, the T11 path.
    assert_eq!(stacks[10], Vec::<Option<Vec<u8>>>::new());
    assert_eq!(stacks[11], [t("T9")]);
    assert_eq!(stacks[12], Vec::<Option<Vec<u8>>>::new());
    assert_eq!(stacks[13], [t("T10")]);
    assert_eq!(stacks[14], [t("T10")]);
    assert_eq!(stacks[15], [t("T11")]);
    assert_eq!(objects.len(), 16);
    for index in [11, 13, 15] {
        assert_eq!(entry(level(index)).1, Some(&Arc::new(p0.clone())));
    }
    // The warnings: the switch-off ones plus the five D5 notes, the void note kept.
    let off = geometry(&doc, &Options::default());
    let d5 = |text: &str| {
        [
            "/T6: property /Missing not found",
            "/T7: property /Loop not read",
            "/T9: property /P0 is not in the stream's own /Properties",
            "/T10: property /P0 is not in the stream's own /Properties",
            "/T11: property /P0 is not in the stream's own /Properties",
        ]
        .iter()
        .any(|note| text.contains(note))
    };
    let (notes, rest): (Vec<_>, Vec<_>) = on
        .warnings()
        .iter()
        .cloned()
        .partition(|warning| warning.code == "pdf.content" && d5(&warning.text));
    assert_eq!(notes.len(), 5, "{notes:?}");
    assert_eq!(rest, off.warnings());
    assert!(
        rest.iter().any(|warning| warning.code == "pdf.by_standard"),
        "{rest:?}"
    );
    // Two mirrors, one answer: the `OC` levels of each stack hold the groups of `oc`.
    for object in objects {
        let mut levels: Vec<[u32; 2]> = on
            .marked_stack(object.marked)
            .filter(|level| level.tag.as_deref() == Some(&b"OC"[..]))
            .filter_map(|level| match entry(level).1.map(|tree| &**tree) {
                Some(Node::Object { id, .. }) => Some(*id),
                _ => None,
            })
            .collect();
        levels.reverse();
        let groups: Vec<[u32; 2]> = object
            .oc
            .iter()
            .filter_map(|entry| match entry {
                OcEntry::Group { object, .. } => Some(*object),
                _ => None,
            })
            .collect();
        assert_eq!(levels, groups, "object {}", object.index);
    }
}

/// The deep stack of T3 (a), its bound in seconds of the walking thread's CPU time, as
/// `paints_under_a_deep_neutral_stack`'s: the clean debug time is 0.24 s; a walk of the whole
/// stack per paint takes 5.8 s. The wall clock passed 2 s on a loaded Mac.
///
const DEEP_BOUND: f64 = 2.0;

/// T3 (a): the shape of `paints_under_a_deep_neutral_stack` with the switch on, on a 256 KiB
/// thread: 99 999 nested `/T BMC`, 10 000 sibling `/T BMC` + a path + `EMC`, one empty pair, a
/// path. Nothing overflows, empty levels cost nothing, siblings share one level, and a paint
/// interns only its new levels.
#[test]
fn marked_bounds_deep() {
    let mut content = "/T BMC\n".repeat(99_999);
    content.push_str("/CX cs 1 scn\n");
    content.push_str(&"/T BMC 0 0 1 1 re f EMC\n".repeat(10_000));
    content.push_str("/E BMC EMC\n0 0 1 1 re f\n");
    let doc = support::with_content(&content);
    let walk = std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(move || {
            let page = doc.page(1).expect("page 1").expect("page");
            let mut options = Options::default();
            options.marked = true;
            let start = cpu_time::now();
            let geometry = PageGeometry::new(&doc, &page, &options).expect("a walk");
            let took = cpu_time::now() - start;
            let objects = geometry.objects();
            let first = objects.first().and_then(|object| object.marked);
            let last = objects.last().and_then(|object| object.marked);
            let top = first.and_then(|first| geometry.marked()[first as usize].below);
            (
                objects.len(),
                geometry.marked_stack(first).count(),
                geometry.marked().len(),
                last == top && top.is_some(),
                took,
            )
        })
        .expect("a thread");
    let (objects, depth, levels, last, took) = walk.join().expect("no overflow");
    assert_eq!(
        (objects, depth, levels, last),
        (10_001, 100_000, 100_000, true)
    );
    eprintln!("T3 (a): the walk took {took:?}");
    assert!(took.as_secs_f64() < DEEP_BOUND, "the walk took {took:?}");
}

/// A page of `content` under `limits`, with `properties` in its `/Properties`.
fn bounded(
    properties: &str,
    content: &str,
    limits: impl FnOnce(&mut ifpdf_geometry::MarkedLimits),
) -> Result<PageGeometry, ifpdf_geometry::Error> {
    let doc = page(
        "",
        &format!("/Properties << {properties} >>"),
        content,
        vec![],
    );
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::default();
    options.marked = true;
    limits(&mut options.limits.marked);
    PageGeometry::new(&doc, &page, &options)
}

/// The property list of the first object's level and the `geometry.tree_cut` warnings.
fn cut(geometry: &PageGeometry, index: usize) -> (Properties, Vec<String>) {
    let level = geometry.objects()[index].marked.expect("a level");
    let cuts = geometry
        .warnings()
        .iter()
        .filter(|warning| warning.code == "geometry.tree_cut")
        .map(|warning| warning.text.clone())
        .collect();
    (geometry.marked()[level as usize].properties.clone(), cuts)
}

/// T3 (b): each bound of `MarkedLimits` at its own charge site.
#[test]
fn marked_bounds() {
    // `levels`: four distinct painted levels over a bound of three.
    let content =
        format!("/A BMC {PATH} /B BMC {PATH} /C BMC {PATH} /D BMC {PATH} EMC EMC EMC EMC");
    let error = bounded("", &content, |limits| limits.levels = 3).expect_err("over the bound");
    assert_eq!(error.code(), "geometry.limit");
    assert!(
        error.to_string().contains("marked-content levels"),
        "{error}"
    );
    // `tree_nodes`: an inline dictionary of 8 entries over a tree of 4 nodes is cut whole.
    let content = format!("/T <</A 1 /B 2 /C 3 /D 4 /E 5 /F 6 /G 7 /H 8>> BDC {PATH} EMC");
    let geometry = bounded("", &content, |limits| limits.tree_nodes = 4).expect("a walk");
    let (properties, cuts) = cut(&geometry, 0);
    assert_eq!(properties, Properties::Inline(Arc::new(Node::Cut)));
    assert!(
        cuts.len() == 1 && cuts[0].contains("MarkedLimits::tree_nodes bound"),
        "{cuts:?}"
    );
    // `nodes`: two named dictionaries of 4 entries over 6 nodes of the page: the second is cut
    // at its root.
    let content = format!("/T /P1 BDC {PATH} EMC /T /P2 BDC {PATH} EMC");
    let four = "<< /A 1 /B 2 /C 3 /D 4 >>";
    let geometry = bounded(&format!("/P1 {four} /P2 {four}"), &content, |limits| {
        limits.nodes = 6
    })
    .expect("a walk");
    let whole = dict(&[
        ("A", Node::Int(1)),
        ("B", Node::Int(2)),
        ("C", Node::Int(3)),
        ("D", Node::Int(4)),
    ]);
    let named = |name: &str, node: Node| Properties::Named {
        name: Arc::from(name.as_bytes()),
        entry: Some(Arc::new(node)),
    };
    assert_eq!(cut(&geometry, 0).0, named("P1", whole));
    let (properties, cuts) = cut(&geometry, 1);
    assert_eq!(properties, named("P2", Node::Cut));
    assert!(
        cuts.len() == 1 && cuts[0].contains("MarkedLimits::nodes bound"),
        "{cuts:?}"
    );
    // `bytes`: two strings, the second over the bound (keys 2 bytes, 5 + 7 bytes of strings).
    let content = format!("/T <</A (12345) /B (1234567)>> BDC {PATH} EMC");
    let geometry = bounded("", &content, |limits| limits.bytes = 10).expect("a walk");
    let (properties, cuts) = cut(&geometry, 0);
    let expected = dict(&[("A", Node::String(b"12345".to_vec())), ("B", Node::Cut)]);
    assert_eq!(properties, Properties::Inline(Arc::new(expected)));
    assert!(
        cuts.len() == 1 && cuts[0].contains("MarkedLimits::bytes bound"),
        "{cuts:?}"
    );
    // `depth`: a nested dictionary under a bound of one level.
    let content = format!("/T <</In <</K 1>> /V 2>> BDC {PATH} EMC");
    let geometry = bounded("", &content, |limits| limits.depth = 1).expect("a walk");
    let (properties, cuts) = cut(&geometry, 0);
    let expected = dict(&[("In", Node::Cut), ("V", Node::Int(2))]);
    assert_eq!(properties, Properties::Inline(Arc::new(expected)));
    assert!(
        cuts.len() == 1 && cuts[0].contains("MarkedLimits::depth bound"),
        "{cuts:?}"
    );
}

/// A level that a pattern cell or a `d1` glyph leaves open ends with its stream (ISO 32000-2,
/// 14.6.1); that of a `d0` glyph stays open, and a level of the page that the cell closed stays
/// closed.
#[test]
fn levels_left_open_by_cells_and_glyphs() {
    let layer = "/Resources << /Properties << /L 5 0 R >> >>";
    let cell = |content: &str| {
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] \
                 /XStep 10 /YStep 10 {layer}"
            ),
            content.as_bytes(),
        )
    };
    let resources = "/Properties << /L 5 0 R >> /Pattern << /P 6 0 R >> \
         /Font << /F << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
         /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /b 6 0 R >> /Encoding << /Type /Encoding \
         /Differences [98 /b] >> /FirstChar 98 /LastChar 98 /Widths [1000] \
         /Resources << /Properties << /L 5 0 R >> >> >> >>";
    let open = format!("/OC /L BDC {PATH}");
    let glyph = |metrics: &str| stream("", format!("{metrics} {open}").as_bytes());
    let fill = format!("/Pattern cs /P scn {PATH}");
    let show = "BT /F 40 Tf 20 30 Td (b) Tj ET";
    // The content, the cell or the glyph, the objects before the last one, whether it is hidden.
    let cases = [
        (
            "a cell leaves it open",
            fill.clone(),
            cell(&open),
            vec![true],
            false,
        ),
        (
            "a d1 glyph leaves it open",
            show.to_owned(),
            glyph("1000 0 0 0 1000 1000 d1"),
            vec![false],
            false,
        ),
        (
            "a d0 glyph leaves it open",
            show.to_owned(),
            glyph("1000 0 d0"),
            vec![false],
            true,
        ),
        (
            "a cell closes the page's",
            format!("/OC /L BDC {fill}"),
            cell(&format!("EMC {PATH}")),
            vec![false],
            false,
        ),
    ];
    for (name, content, other, before, hidden) in cases {
        let doc = page(
            "/OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >>",
            resources,
            &format!("{content} 0 g {PATH}"),
            vec![b"<< /Type /OCG /Name (L) >>".to_vec(), other],
        );
        let on = marked(&doc);
        let visible: Vec<bool> = on.objects().iter().map(|object| object.visible).collect();
        let last = on.objects().last().expect("the later object");
        let wanted: Vec<bool> = before.into_iter().chain([!hidden]).collect();
        assert_eq!(visible, wanted, "{name}");
        assert_eq!(last.oc.len(), usize::from(hidden), "{name}: {:?}", last.oc);
        let levels = if hidden { vec![tag("OC")] } else { Vec::new() };
        assert_eq!(tags(&on, last.marked), levels, "{name}");
    }
}
