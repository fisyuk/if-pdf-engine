//! A hostile page tree: time and memory do not grow as a product of parts of the file (principle
//! 7).
use std::time::{Duration, Instant};

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{
    Bytes, Category, Document, ErrorKind, LayerItem, LayerOrder, Limits, ObjId, Object, Repair,
    Transfer,
};

/// A root with `/Kids` from `kids` and bodies `bodies` (number, body); catalog 1, root 2.
fn tree(kids: &str, count: usize, bodies: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let mut rows = vec![
        (0, Row::Free(65535)),
        (
            1,
            Row::At(file.obj(1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"), 0),
        ),
        (
            2,
            Row::At(
                file.obj(
                    2,
                    0,
                    format!("<< /Type /Pages /Count {count} /Kids [{kids}] >>").as_bytes(),
                ),
                0,
            ),
        ),
    ];
    for (number, body) in bodies {
        rows.push((*number, Row::At(file.obj(*number, 0, body), 0)));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = file.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    file.startxref(xref);
    file.0
}

/// 300,000 pages without `/Parent` — 300,000 different `pdf.page_tree`: the warning repeat is
/// looked up in a set, open is not quadratic (as with 300).
///
#[test]
fn hundreds_of_thousands_of_warnings_are_collected_in_linear_time() {
    const PAGES: u32 = 300_000;
    let bodies = (3..3 + PAGES)
        .map(|number| (number, b"<< /Type /Page /MediaBox [0 0 1 1] >>".to_vec()))
        .collect::<Vec<_>>();
    let kids = (3..3 + PAGES)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let pdf = tree(&kids, PAGES as usize, &bodies);
    let limits = Limits {
        entries: 1_000_000,
        chain_entries: 1_000_000,
        ..Limits::default()
    };
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &limits).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(document.page_count(), PAGES as usize);
    let warnings = document
        .warnings()
        .iter()
        .filter(|warning| warning.code == "pdf.page_tree")
        .count();
    assert_eq!(warnings, PAGES as usize);
    // A threshold with a margin for a slow CI machine; rollback — 179 s in --release.
    assert!(elapsed < Duration::from_secs(60), "{elapsed:?}");
}

/// What the counts with repeats of a small file allow at the default limits: a count that
/// followed `Limits::entries` would let a few hundred bytes take gigabytes.
const REPEATS: usize = 100_000;

/// Repeated references in `/Kids` count like the first ones: a root of 100,001 references to an
/// empty node and one page — `Limit` at the walk.
#[test]
fn repeated_kids_references_count_against_entries() {
    let limits = Limits::default();
    let mut kids = "5 0 R ".repeat(REPEATS + 1);
    kids.push_str("3 0 R");
    let bodies = vec![
        (
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] >>".to_vec(),
        ),
        (
            5,
            b"<< /Type /Pages /Parent 2 0 R /Count 0 /Kids [] >>".to_vec(),
        ),
    ];
    let pdf = tree(&kids, 1, &bodies);
    let started = Instant::now();
    let error = Document::open(Bytes::from(pdf), &limits).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error
            .message
            .contains("too many /Kids items in the page tree with repeats"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    // Exactly `REPEATS` references pass.
    let mut kids = "5 0 R ".repeat(REPEATS - 1);
    kids.push_str("3 0 R");
    let pdf = tree(&kids, 1, &bodies);
    let document = Document::open(Bytes::from(pdf), &limits).unwrap();
    assert_eq!(document.page_count(), 1);
}

/// A bomb of nodes without leaves: node `k` is `/Kids [k+1 k+1]`, the last is empty, next to it one
/// page. The `/Kids` references and leaves are few, the tree passes the `/Count` check, but the
/// path expansion doubles at each level. The node visits in the expansion are at most
/// `REPEATS`: 17 levels — 131,071 visits at a limit of 100,000.
#[test]
fn a_bomb_of_empty_nodes_is_a_limit() {
    let limits = Limits::default();
    let levels = 17u32;
    let mut bodies = vec![(
        3,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] >>".to_vec(),
    )];
    for level in 0..levels {
        let number = 5 + level;
        let kids = if level + 1 == levels {
            String::new()
        } else {
            format!("{0} 0 R {0} 0 R", number + 1)
        };
        bodies.push((
            number,
            format!("<< /Type /Pages /Parent 2 0 R /Count 0 /Kids [{kids}] >>").into_bytes(),
        ));
    }
    let pdf = tree("5 0 R 3 0 R", 1, &bodies);
    let started = Instant::now();
    let Err(error) = Document::open(Bytes::from(pdf), &limits) else {
        panic!("the bomb of empty nodes opened without Limit");
    };
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error
            .message
            .contains("too many page tree nodes with repeats"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// Six nodes, each listing the next one ten times, the last a page: 1,000,000 pages out of a few
/// hundred bytes — `Limit` at the count of pages.
#[test]
fn a_bomb_of_repeated_pages_is_a_limit() {
    let ten = |number: u32| format!("{number} 0 R ").repeat(10);
    let mut bodies: Vec<(u32, Vec<u8>)> = (3..8)
        .map(|number| {
            let (count, kids) = (10u32.pow(8 - number), ten(number + 1));
            let parent = number - 1;
            let body =
                format!("<< /Type /Pages /Parent {parent} 0 R /Count {count} /Kids [{kids}] >>");
            (number, body.into_bytes())
        })
        .collect();
    bodies.push((
        8,
        b"<< /Type /Page /Parent 7 0 R /MediaBox [0 0 1 1] >>".to_vec(),
    ));
    let pdf = tree(&ten(3), 1_000_000, &bodies);
    let error = Document::open(Bytes::from(pdf), &Limits::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(
        error
            .message
            .contains("too many pages in the tree with repeats"),
        "{error}"
    );
}

/// 400 pages share one `/Annots` array of 1,000 references: it is walked once, and the transfer of
/// one page passes.
#[test]
fn shared_annots_are_walked_once() {
    const PAGES: u32 = 400;
    let mut bodies = vec![
        (3, format!("[{}]", "4 0 R ".repeat(1_000)).into_bytes()),
        (
            4,
            b"<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] /Border [0 0 0] >>".to_vec(),
        ),
    ];
    bodies.extend((5..5 + PAGES).map(|number| {
        let page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Annots 3 0 R >>";
        (number, page.to_vec())
    }));
    let kids: String = (5..5 + PAGES)
        .map(|number| format!("{number} 0 R "))
        .collect();
    let pdf = tree(&kids, PAGES as usize, &bodies);
    let source = Document::open(Bytes::from(pdf.clone()), &Limits::default()).unwrap();
    let mut target = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let moved = Transfer::new(&source).pages(&mut target, &[1], 1).unwrap();
    assert_eq!(moved.report.carried.values().sum::<usize>(), 1_000);
}

/// 2,000 pages under a node whose `/CropBox` is a dictionary of 20,000 keys: every page carries it,
/// so the plan refuses the call before 40 million values are walked. The write would refuse it too,
/// after the walk and with another message.
#[test]
fn a_long_inherited_box_counts_for_every_page() {
    const PAGES: u32 = 2_000;
    let keys: String = (0..20_000).map(|key| format!("/K{key} 0 ")).collect();
    let node = format!("<< /Type /Pages /Parent 2 0 R /Count {PAGES} /CropBox << {keys}>> /Kids [");
    let ids = 10..10 + PAGES;
    let kids: String = ids.clone().map(|id| format!("{id} 0 R ")).collect();
    let mut bodies = vec![(3, format!("{node}{kids}] >>").into_bytes())];
    bodies.extend(ids.map(|id| {
        let page = "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 9 9] /Resources << >> >>";
        (id, page.as_bytes().to_vec())
    }));
    let pdf = tree("3 0 R", PAGES as usize, &bodies);
    let source = Document::open(Bytes::from(pdf.clone()), &Limits::default()).unwrap();
    let mut target = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let numbers: Vec<usize> = (1..=PAGES as usize).collect();
    let error = Transfer::new(&source)
        .pages(&mut target, &numbers, 1)
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(error.message.contains("repeat in the call"), "{error}");
}

/// A file from bodies `bodies` (number, body); the catalog is object 1.
fn flat_file(bodies: &[(u32, String)]) -> Vec<u8> {
    let mut file = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = bodies.to_vec();
    sorted.sort_by_key(|(number, _)| *number);
    for (number, body) in &sorted {
        rows.push((*number, Row::At(file.obj(*number, 0, body.as_bytes()), 0)));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = file.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    file.startxref(xref);
    file.0
}

/// Catalog 1 with the keys `catalog`, root 2, page 3 with the keys `page`.
fn with_page(catalog: &str, page: &str, mut bodies: Vec<(u32, String)>) -> Vec<u8> {
    bodies.extend([
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (2, String::from("<< /Type /Pages /Count 1 /Kids [3 0 R] >>")),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> {page} >>"
            ),
        ),
    ]);
    flat_file(&bodies)
}

/// 1,000 OCGs with `/PrintState /OFF`, numbers 1000…1999, and an array 15 of references to them.
fn print_off_groups() -> Vec<(u32, String)> {
    let mut bodies = (1000..2000)
        .map(|number| {
            (
                number,
                String::from(
                    "<< /Type /OCG /Name (g) /Usage << /Print << /PrintState /OFF >> >> >>",
                ),
            )
        })
        .collect::<Vec<_>>();
    let refs = (1000..2000)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    bodies.push((15, format!("[{refs}]")));
    bodies
}

/// 100,000 `/AS` entries — references to one dictionary with `/OCGs` of 1,000 OCGs: the entry and
/// the OCG state are read once, not 10^8 times.
#[test]
fn as_entries_sharing_one_dictionary_are_read_once() {
    let mut bodies = print_off_groups();
    bodies.push((
        14,
        String::from("<< /Event /Print /OCGs 15 0 R /Category [/Print] >>"),
    ));
    let entries = "14 0 R ".repeat(100_000);
    let pdf = with_page(
        &format!("/OCProperties << /OCGs 15 0 R /D << /AS [{entries}] >> >>"),
        "",
        bodies,
    );
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let layers = document.layers().unwrap();
    let elapsed = started.elapsed();
    assert_eq!(layers.groups().len(), 1_000);
    assert!(layers.groups().iter().all(|id| !layers.is_on(*id)));
    assert!(layers.groups().iter().all(|id| layers.is_on_default(*id)));
    // A threshold with a margin for a slow CI machine; rollback — 179 s in --release.
    assert!(elapsed < Duration::from_secs(60), "{elapsed:?}");
}

/// More 'pairs of an `/AS` entry and an OCG' than `Limits::items` — `Limit`.
#[test]
fn as_pairs_beyond_items_are_a_limit() {
    let mut bodies = print_off_groups();
    bodies.push((
        14,
        String::from("<< /Event /Print /OCGs 15 0 R /Category [/Print] >>"),
    ));
    bodies.push((
        16,
        String::from("<< /Event /Print /OCGs 17 0 R /Category [/Print] >>"),
    ));
    let refs = (1000..2000)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    bodies.push((17, format!("[{refs}]")));
    let pdf = with_page(
        "/OCProperties << /OCGs 15 0 R /D << /AS [14 0 R 16 0 R] >> >>",
        "",
        bodies,
    );
    let document = Document::open(Bytes::from(pdf.clone()), &Limits::default()).unwrap();
    document.layers().unwrap();
    let limits = Limits {
        items: 1_500,
        ..Limits::default()
    };
    let document = Document::open(Bytes::from(pdf), &limits).unwrap();
    let error = document.layers().unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(error.message.contains("too many pairs"), "{error}");
}

/// The `/Order` walk of `Layers::config`: an array that holds itself is a loop skipped with a note;
/// arrays that each hold the next one twice are bounded by `Limits::items`, not walked 2^20 times;
/// a chain of one-element arrays deeper than `Limits::depth` is a limit, not a stack overflow; the
/// bytes of one shared label taken once per entry are bounded by `Limits::file_bytes`.
///
#[test]
fn layer_order_bombs() {
    let ocg = (20, String::from("<< /Type /OCG /Name (A) >>"));
    let catalog = "/OCProperties << /OCGs [20 0 R] /D << /Order 10 0 R >> >>";
    let open = |bodies: Vec<(u32, String)>, limits: &Limits| {
        Document::open(Bytes::from(with_page(catalog, "", bodies)), limits).unwrap()
    };
    // (a) A loop after one OCG.
    let document = open(
        vec![ocg.clone(), (10, String::from("[20 0 R 10 0 R]"))],
        &Limits::default(),
    );
    let config = document.layers().unwrap().config().unwrap();
    assert_eq!(
        config.value.order,
        [LayerOrder {
            level: 0,
            item: LayerItem::Group(0)
        }]
    );
    let loops = config
        .warnings
        .iter()
        .filter(|warning| warning.code == "pdf.oc" && warning.text.contains("contains itself"))
        .count();
    assert_eq!(loops, 1, "{:?}", config.warnings);
    // (b) Arrays A1…A20 (objects 10, 102…120), each holding the next one twice, the last one the
    // OCG.
    let twice = |next: u32| format!("[{next} 0 R {next} 0 R]");
    let mut bodies = vec![
        ocg.clone(),
        (10, twice(102)),
        (120, String::from("[20 0 R]")),
    ];
    bodies.extend((102..120).map(|number| (number, twice(number + 1))));
    let limits = Limits {
        items: 10_000,
        ..Limits::default()
    };
    let error = open(bodies, &limits)
        .layers()
        .unwrap()
        .config()
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(error.message.contains("(Limits::items)"), "{error}");
    // (c) A chain of `Limits::depth` + 1 one-element arrays.
    let depth = Limits::default().depth as u32;
    let mut bodies = vec![ocg.clone()];
    bodies.extend((0..=depth).map(|step| {
        let number = if step == 0 { 10 } else { 100 + step };
        let next = if step == depth {
            String::from("20 0 R")
        } else {
            format!("{} 0 R", 101 + step)
        };
        (number, format!("[{next}]"))
    }));
    let error = open(bodies, &Limits::default())
        .layers()
        .unwrap()
        .config()
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(error.message.contains("nested deeper"), "{error}");
    // (d) One label of `size` bytes (object 9) opening the array 11, which `/Order` holds
    // `copies` times: the labels taken are `copies * size` bytes, while the file is far
    // shorter. An array costs one, its label one and a sixteenth of its bytes, its OCG one. The
    // bound admits exactly that sum and refuses a label one byte longer.
    let (size, copies) = (1_008, 40);
    let bodies = |size: usize| {
        vec![
            ocg.clone(),
            (9, format!("({})", "l".repeat(size))),
            (11, String::from("[9 0 R 20 0 R]")),
            (10, format!("[{}]", vec!["11 0 R"; copies].join(" "))),
        ]
    };
    let exact = Limits {
        items: copies * (3 + size / 16),
        ..Limits::default()
    };
    let config = open(bodies(size), &exact)
        .layers()
        .unwrap()
        .config()
        .unwrap();
    let labels = config
        .value
        .order
        .iter()
        .filter(|entry| entry.item == LayerItem::Label(vec![b'l'; size]))
        .count();
    assert_eq!(labels, copies, "{:?}", config.warnings);
    let error = open(bodies(size + 1), &exact)
        .layers()
        .unwrap()
        .config()
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(error.message.contains("(Limits::items)"), "{error}");
}

/// The number of configurations in `/Configs`, which `layer_order_bombs` does not cover. (a)
/// References to one entry are bounded by `Limits::items`: by the layers of each entry, by the
/// objects read, by the elements taken over from `/D`. (b) The warnings are bounded, and those of
/// the OCGs are not given again. (c) The bytes of names, of intents and of labels taken over from
/// `/D` count too, 16 for one.
#[test]
fn alternate_bombs() {
    let refs = |numbers: std::ops::Range<u32>| {
        numbers
            .map(|number| format!("{number} 0 R"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let alternates = |file: Vec<u8>, limits: &Limits| {
        let document = Document::open(Bytes::from(file), limits).unwrap();
        let layers = document.layers().unwrap();
        let default = layers.config().unwrap().value;
        (layers.warnings().to_vec(), layers.alternates(&default))
    };
    let items = 10_000;
    let limits = Limits {
        items,
        ..Limits::default()
    };
    let long = |count: usize| format!("[{}]", vec!["100 0 R"; count].join(" "));
    // A group lists an OCG once, so the groups are many, not long: each counts 1 + its one OCG.
    let radio = format!("[{}]", "[100 0 R]".repeat(1_000));
    for (default, entry, array, cost) in [
        ("<< >>", "<< >>", long(1), 101),
        ("<< >>", "<< /OFF 12 0 R >>", long(5_000), 5_000),
        ("<< /Order 12 0 R >>", "<< >>", long(1_000), 1_000),
        ("<< /RBGroups 12 0 R >>", "<< >>", radio, 2_000),
    ] {
        let mut bodies: Vec<_> = (100..200)
            .map(|number| (number, String::from("<< /Type /OCG /Name (g) >>")))
            .collect();
        bodies.extend([
            (10, String::from(entry)),
            (11, format!("[{}]", vec!["10 0 R"; 2_000].join(" "))),
            (12, array),
        ]);
        let catalog = format!(
            "/OCProperties << /OCGs [{}] /D {default} /Configs 11 0 R >>",
            refs(100..200)
        );
        let (_, read) = alternates(with_page(&catalog, "", bodies), &limits);
        let listed = read.value.len();
        assert!(listed >= 1 && listed * cost <= items, "{entry}: {listed}");
        let bounds = read.warnings.iter().filter(|w| w.code == "pdf.limit");
        assert_eq!(bounds.count(), 1, "{:?}", read.warnings);
    }

    let mut bodies: Vec<_> = (100..125)
        .map(|number| (number, String::from("<< /Type /OCG /Name (g) /Name (h) >>")))
        .collect();
    bodies.extend([
        (
            12,
            String::from("[<< /Event /Print /Category [/Print] /OCGs 13 0 R >>]"),
        ),
        (13, format!("[{}]", refs(100..125))),
    ]);
    let catalog = format!(
        "/OCProperties << /OCGs [{}] /D << >> /Configs [{}] >>",
        refs(100..125),
        "<< /BaseState 5 /AS 12 0 R >>".repeat(200)
    );
    let (groups, read) = alternates(with_page(&catalog, "", bodies), &Limits::default());
    let repeated = groups.iter().filter(|w| w.code == "pdf.duplicate_key");
    assert_eq!(repeated.count(), 25, "{groups:?}");
    assert_eq!(read.value.len(), 200);
    assert_eq!(read.warnings.len(), 21, "{:?}", read.warnings);
    let named = |w: &ifpdf_model::Warning| w.text.contains("/Configs entry ");
    assert!(
        read.warnings.iter().take(20).all(named),
        "{:?}",
        read.warnings
    );

    // A text of 16,000 bytes costs 1,000 of each entry, the rest of the entry less than 25.
    let limits = Limits {
        items: 39_999,
        ..Limits::default()
    };
    for (default, entry) in [
        ("<< >>", "<< /Name 9 0 R >>"),
        ("<< /Order [[9 0 R 100 0 R]] >>", "<< >>"),
        ("<< >>", "<< /Intent 8 0 R >>"),
        ("<< >>", "<< /Intent [8 0 R] >>"),
    ] {
        let bodies = vec![
            (100, String::from("<< /Type /OCG /Name (g) >>")),
            (8, format!("/{}", "n".repeat(16_000))),
            (9, format!("({})", "l".repeat(16_000))),
        ];
        let catalog = format!(
            "/OCProperties << /OCGs [100 0 R] /D {default} /Configs [{}] >>",
            entry.repeat(40)
        );
        let (_, read) = alternates(with_page(&catalog, "", bodies), &limits);
        assert_eq!(
            read.value.len(),
            39,
            "{default} {entry}: {:?}",
            read.warnings
        );
    }

    // One name of 2,000,000 bytes that are not UTF-8 is the category of every entry. In the text it is
    // cut at 32 characters; the character at the bytes 125 to 129 is not shown as a broken one.
    let shown = format!("a{}", "\u{1d11e}".repeat(31));
    let name = format!("/{shown}\u{1d11e}{}", "#FF".repeat(2_000_000));
    let bodies = vec![
        (9, name),
        (
            12,
            String::from("[<< /Event /Print /Category [9 0 R] /OCGs [] >>]"),
        ),
    ];
    let catalog = format!(
        "/OCProperties << /OCGs [] /D << >> /Configs [{}] >>",
        "<< /AS 12 0 R >>".repeat(2_000)
    );
    let started = Instant::now();
    let (_, read) = alternates(with_page(&catalog, "", bodies), &Limits::default());
    let elapsed = started.elapsed();
    eprintln!("a shared category: {elapsed:?}");
    assert_eq!(read.value.len(), 2_000);
    let text = &read.warnings[0].text;
    assert!(text.contains(&format!("(/{shown}…)")), "{text}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// The OCGs of the tests of `/Intent`, the first of them, and the items of the array they share.
const OWNERS: u32 = 50;
const OWNER: u32 = 100;
const SHARED: usize = 200;

/// `OWNERS` groups with the `/Intent` that `intent` gives by the place, each group beside an object
/// 200 + place that refers to the array 300; `bodies` are the other objects.
fn intent_owners(
    configs: &str,
    intent: impl Fn(u32) -> String,
    mut bodies: Vec<(u32, String)>,
) -> Vec<u8> {
    let mut listed = String::new();
    for at in 0..OWNERS {
        let number = OWNER + at;
        listed += &format!("{number} 0 R ");
        let intent = intent(at);
        bodies.push((number, format!("<< /Type /OCG /Name (g) {intent} >>")));
        bodies.push((200 + at, String::from("300 0 R")));
    }
    let catalog = format!("/OCProperties << /OCGs [{listed}] /D << >> {configs} >>");
    with_page(&catalog, "", bodies)
}

/// A shared `/Intent` array is read once for all the groups that refer to it, each through a chain
/// of its own, and each reading charges its items to the caller, a repeated reference too. `/D`
/// reads names alone, the chosen intents a reference too.
#[test]
fn a_shared_intent_is_walked_once() {
    let chain = |at: u32| format!("/Intent {} 0 R", 200 + at);
    let names = format!("[{}]", "/Design ".repeat(SHARED));
    let repeated = format!("[{}]", "301 0 R ".repeat(SHARED));
    let direct = format!("<< /Type /OCG /Intent {names} >>");
    for (chosen, array) in [(false, &names), (true, &names), (true, &repeated)] {
        let bodies = vec![
            (300, array.clone()),
            (301, String::from("/Design")),
            (302, String::from("<< /Type /OCG /Name (g) >>")),
            // The groups of `/OCGs`, which the side of Ghostscript alone reads.
            (
                303,
                String::from("<< /Type /OCMD /VE [/Not 302 0 R] /OCGs 304 0 R >>"),
            ),
            (
                304,
                format!(
                    "[{}]",
                    (0..OWNERS)
                        .map(|at| format!("{} 0 R ", OWNER + at))
                        .collect::<String>()
                ),
            ),
            // A direct group in an array and in an expression that dictionaries share.
            (305, format!("[{direct}]")),
            (306, String::from("<< /Type /OCMD /OCGs 305 0 R >>")),
            (307, format!("[/Not {direct}]")),
            (308, String::from("<< /Type /OCMD /VE 307 0 R >>")),
        ];
        let file = intent_owners("", chain, bodies);
        let document = Document::open(Bytes::from(file), &Limits::default()).unwrap();
        let asked = |numbers: &[u32]| {
            let mut layers = document.layers().unwrap();
            if chosen {
                layers = layers.with_intents([b"View".to_vec()].into());
            }
            let mut items = 0;
            for number in numbers {
                let oc = Object::Ref(ObjId::new(*number, 0));
                let spend = &mut |count| {
                    items += count;
                    Ok(())
                };
                layers.visible_metered(&oc, spend).unwrap();
            }
            items
        };
        let groups: Vec<u32> = (OWNER..OWNER + OWNERS).collect();
        assert_eq!(asked(&groups), SHARED, "the groups, {chosen} {array:.9}");
        // The intents of the groups of `/OCGs` play a part under chosen ones alone.
        let own = 2 + OWNERS as usize;
        let read = if chosen { SHARED } else { 0 };
        assert_eq!(asked(&[303]), own + read, "the side of gs, {chosen}");
        assert_eq!(asked(&[306, 306]), 2 * (1 + SHARED), "/OCGs, {chosen}");
        assert_eq!(asked(&[308, 308]), 2 * (2 + SHARED), "/VE, {chosen}");
    }
}

/// `Layers::counts`, which has no budget, reads the items of a shared `/Intent` once for all the
/// groups, also where an item cannot be read.
#[test]
fn a_shared_intent_is_counted_once() {
    let limits = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    // The parses of the calls for all the groups, and how many of them refused.
    let calls = |items: u32, last: &str| {
        let array: String = (0..items).map(|at| format!("{} 0 R ", 400 + at)).collect();
        let mut bodies = vec![(300, format!("[{array}]"))];
        bodies.extend((1..items).map(|at| (399 + at, String::from("/Design"))));
        bodies.push((399 + items.max(1), String::from(last)));
        let chain = |at: u32| format!("/Intent {} 0 R", 200 + at);
        let file = intent_owners("", chain, bodies);
        let document = Document::open(Bytes::from(file), &limits).unwrap();
        let layers = document
            .layers()
            .unwrap()
            .with_intents([b"View".to_vec()].into());
        let parses = || document.store().file().map_or(0, |file| file.parse_count());
        let before = parses();
        let refused = (OWNER..OWNER + OWNERS)
            .filter(|number| layers.counts(ObjId::new(*number, 0)).is_err())
            .count();
        (parses() - before, refused)
    };
    let (none, _) = calls(0, "/Design");
    assert_eq!(calls(20, "/Design"), (none + 20, 0));
    let (parses, refused) = calls(20, "<< /A >>");
    assert_eq!(refused, OWNERS as usize);
    assert!(parses <= none + 20, "{parses} after {none}");
}

/// `Layers::alternates` counts the items of an `/Intent` of a group, a repeated reference too,
/// once for all the groups that refer to it through chains of their own.
#[test]
fn a_shared_intent_of_the_groups_is_charged_once() {
    let least = |intent: &dyn Fn(u32) -> String, array: String| {
        // Ten entries, so that the bound sought is above the items one array may have.
        let configs = format!("/Configs [{}]", "<< /Intent /Design >>".repeat(10));
        let bodies = vec![(300, array), (301, String::from("/Design"))];
        let file = Bytes::from(intent_owners(&configs, intent, bodies));
        // The smallest `Limits::items` under which the entries are given.
        let given = |items: usize| {
            let limits = Limits {
                items,
                ..Limits::default()
            };
            let document = Document::open(file.clone(), &limits).unwrap();
            let layers = document.layers().unwrap();
            let default = layers.config().unwrap().value;
            layers.alternates(&default).value.len() == 10
        };
        let (mut low, mut high) = (SHARED, 1_000_000);
        assert!(given(high) && !given(low));
        while high - low > 1 {
            let middle = (low + high) / 2;
            if given(middle) {
                high = middle;
            } else {
                low = middle;
            }
        }
        high
    };
    let without = least(&|_| String::new(), String::from("[]"));
    let chain = |at: u32| format!("/Intent {} 0 R", 200 + at);
    // An item costs one, a name read one for its six bytes, the value compared two: itself and its
    // one name.
    let names = least(&chain, format!("[{}]", "/Design ".repeat(SHARED)));
    assert_eq!(names - without, 2 * SHARED + 2);
    let repeated = least(&chain, format!("[{}]", "301 0 R ".repeat(SHARED)));
    assert_eq!(repeated - without, SHARED + 1 + 2);
}

/// 200,000 references in `/Annots` to one widget with a `/Parent` chain of 60 nodes: the annotation
/// is parsed once.
#[test]
fn a_repeated_annotation_is_read_once() {
    let mut bodies = Vec::new();
    for level in 0..60u32 {
        let number = 100 + level;
        let parent = if level == 59 {
            String::from("/FT /Tx /T (f)")
        } else {
            format!("/Parent {} 0 R", number + 1)
        };
        bodies.push((number, format!("<< {parent} >>")));
    }
    bodies.push((
        21,
        String::from("<< /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /F 4 /Parent 100 0 R >>"),
    ));
    bodies.push((20, format!("[{}]", "21 0 R ".repeat(200_000))));
    let pdf = with_page("", "/Annots 20 0 R", bodies);
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let annotations = page.annotations().unwrap().value;
    let elapsed = started.elapsed();
    eprintln!("200 000 annotations: {elapsed:?}");
    assert_eq!(annotations.len(), 200_000);
    assert!(annotations.iter().all(|annotation| annotation.printed()));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// `count` dummy keys of one length: the dictionary is large, and the needed key is at the end.
fn junk(count: usize) -> String {
    (0..count)
        .map(|index| format!("/J{index:07} 0"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A limit without the `ifpdf-cos` cache: each `get` parses the object anew, a shared object within
/// a call is read once only thanks to the model's memory.
fn no_cache() -> Limits {
    Limits {
        cache_items: 0,
        ..Limits::default()
    }
}

/// A content stream with a label.
const CONTENT: &str = "<< /Length 18 >>\nstream\n0 g 0 0 20 20 re f\nendstream";

/// An empty form XObject for resources and an appearance.
const FORM: &str =
    "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Length 0 >>\nstream\n\nendstream";

/// A `/Contents` of 50,000 references after 50,000 keys in the page dictionary. Each item is a
/// path step in the page dictionary: with the `ifpdf-cos` key index it is O(log n), without it —
/// 1.25·10⁹ name comparisons.
#[test]
fn contents_after_many_keys_are_read_in_linear_time() {
    let page = format!("{} /Contents [{}]", junk(50_000), "4 0 R ".repeat(50_000));
    let pdf = with_page("", &page, vec![(4, String::from(CONTENT))]);
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let contents = page.contents().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(contents.len(), 50_000);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Under the gs reading a `/Contents` of one stream and 200,000 null items is read in one pass
/// with one `pdf.gs_repair`: a test of "no stream follows" that rescans the rest of the array at
/// each null item is 2·10¹⁰ steps.
#[test]
fn contents_null_items_are_read_in_one_pass() {
    let page = format!("/Contents [4 0 R {}]", "null ".repeat(200_000));
    let pdf = with_page("", &page, vec![(4, String::from(CONTENT))]);
    let document =
        Document::open_gs_reading(Bytes::from(pdf), &Limits::default(), Repair::off()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let read = page.contents().unwrap();
    let elapsed = started.elapsed();
    assert_eq!(read.value.len(), 1);
    let repairs = read
        .warnings
        .iter()
        .filter(|warning| warning.code == "pdf.gs_repair")
        .count();
    assert_eq!(repairs, 1, "{:?}", read.warnings);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// The `entries` of a category of 100,000 names — one pass over the pairs of the subdictionary.
///
#[test]
fn entries_of_a_large_category_are_read_in_one_pass() {
    let names = (0..100_000)
        .map(|index| format!("/X{index:07} 5 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![(5, String::from(FORM))];
    bodies.push((
        3,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /XObject << {names} >> >> >>"
        ),
    ));
    bodies.extend([
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (2, String::from("<< /Type /Pages /Count 1 /Kids [3 0 R] >>")),
    ]);
    let pdf = flat_file(&bodies);
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let entries = page.resources().entries(Category::XObject).unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(entries.len(), 100_000);
    assert!(
        entries
            .iter()
            .all(|(_, value)| value.id() == Some(ObjId::new(5, 0)))
    );
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// 5,000 `/OutputIntents` items — references to one intent with 50,000 keys; no cache. The
/// intent is read once per call.
#[test]
fn a_shared_output_intent_is_read_once_per_call() {
    let intent = format!(
        "<< /Type /OutputIntent {} /S /GTS_PDFX /OutputConditionIdentifier (x) >>",
        junk(50_000)
    );
    let catalog = format!("/OutputIntents [{}]", "6 0 R ".repeat(5_000));
    let pdf = with_page(&catalog, "", vec![(6, intent)]);
    let document = Document::open(Bytes::from(pdf), &no_cache()).unwrap();
    let started = Instant::now();
    let intents = document.output_intents().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(intents.len(), 5_000);
    assert!(
        intents
            .iter()
            .all(|intent| intent.condition_identifier.as_deref() == Some(&b"x"[..]))
    );
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// 5,000 direct widgets with a shared `/Parent` of 50,000 keys; no cache. The `/Parent` chain is
/// passed once per call.
#[test]
fn a_shared_widget_parent_is_read_once_per_call() {
    let parent = format!("<< {} /FT /Tx /T (f) >>", junk(50_000));
    let widgets = "<< /Subtype /Widget /F 4 /Rect [0 0 1 1] /Parent 7 0 R >> ".repeat(5_000);
    let pdf = with_page("", &format!("/Annots [{widgets}]"), vec![(7, parent)]);
    let document = Document::open(Bytes::from(pdf), &no_cache()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let annotations = page.annotations().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(annotations.len(), 5_000);
    assert!(annotations.iter().all(|annotation| annotation.printed()));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// 5,000 annotations with a shared `/AP` whose `/N` has 50,000 states; no cache. The `/AP`
/// and the state are read once per call.
#[test]
fn a_shared_appearance_is_read_once_per_call() {
    let states = (0..50_000)
        .map(|index| format!("/S{index:07} 5 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let annots = "<< /Subtype /Square /F 4 /Rect [0 0 1 1] /AP 8 0 R /AS /Z >> ".repeat(5_000);
    let pdf = with_page(
        "",
        &format!("/Annots [{annots}]"),
        vec![
            (5, String::from(FORM)),
            (8, format!("<< /N << {states} /Z 5 0 R >> >>")),
        ],
    );
    let document = Document::open(Bytes::from(pdf), &no_cache()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let annotations = page.annotations().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(annotations.len(), 5_000);
    assert!(annotations.iter().all(|annotation| {
        annotation.appearance.as_ref().and_then(|value| value.id()) == Some(ObjId::new(5, 0))
    }));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// 1,000 pages, the `/Rotate` and `/UserUnit` of each are references to arrays of 200,000 zeros;
/// no cache. The references are dereferenced at open once per object; no refusal — `pdf.rotate`
/// and `pdf.user_unit` at the `page` step.
#[test]
fn attribute_references_are_read_once_at_open() {
    let heavy = format!("[{}]", "0 ".repeat(200_000));
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (8, heavy.clone()),
        (9, heavy),
    ];
    let kids = (0..1_000)
        .map(|index| format!("{} 0 R", 100 + index))
        .collect::<Vec<_>>()
        .join(" ");
    bodies.push((
        2,
        format!("<< /Type /Pages /Count 1000 /Kids [{kids}] /MediaBox [0 0 200 100] >>"),
    ));
    for index in 0..1_000u32 {
        bodies.push((
            100 + index,
            String::from(
                "<< /Type /Page /Parent 2 0 R /Resources << >> /Rotate 8 0 R /UserUnit 9 0 R >>",
            ),
        ));
    }
    let pdf = flat_file(&bodies);
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &no_cache()).unwrap();
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        assert_eq!((page.rotate(), page.user_unit()), (0, 1.0));
        let codes = page
            .warnings()
            .iter()
            .map(|warning| warning.code)
            .collect::<Vec<_>>();
        assert_eq!(codes, ["pdf.rotate", "pdf.user_unit"]);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// A limit with `file_bytes` of 1,000,000 bytes: the copies of repeats in the call result are not
/// more.
fn small_copies() -> Limits {
    Limits {
        file_bytes: 1_000_000,
        ..Limits::default()
    }
}

/// Found on the way: a repeat of a reference to an annotation with a `/Subtype` of 200,000 bytes
/// copies the name into each item of the result. 4 repeats — 800,000 bytes, within the limit; 100
/// repeats — 20 MB at `file_bytes` of 1,000,000 — `Limit`, not memory by the number of items.
///
#[test]
fn copies_of_a_repeated_annotation_are_bounded() {
    let name = "A".repeat(200_000);
    let annotation = format!("<< /Subtype /{name} /F 4 /Rect [0 0 1 1] >>");
    for (repeats, refused) in [(4, false), (100, true)] {
        let annots = format!("/Annots [{}]", "7 0 R ".repeat(repeats));
        let pdf = with_page("", &annots, vec![(7, annotation.clone())]);
        let document = Document::open(Bytes::from(pdf), &small_copies()).unwrap();
        let page = document.page(1).unwrap().unwrap();
        match page.annotations() {
            Ok(read) => {
                assert!(!refused, "{repeats}");
                assert_eq!(read.value.len(), repeats);
            }
            Err(error) => {
                assert!(refused, "{repeats}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
                assert!(
                    error.message.contains("copies of names and strings"),
                    "{error}"
                );
            }
        }
    }
}

/// The same for `/OutputIntents`: `/OutputConditionIdentifier` of 200,000 bytes.
#[test]
fn copies_of_a_repeated_output_intent_are_bounded() {
    let identifier = "x".repeat(200_000);
    let intent =
        format!("<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier ({identifier}) >>");
    for (repeats, refused) in [(4, false), (100, true)] {
        let catalog = format!("/OutputIntents [{}]", "6 0 R ".repeat(repeats));
        let pdf = with_page(&catalog, "", vec![(6, intent.clone())]);
        let document = Document::open(Bytes::from(pdf), &small_copies()).unwrap();
        match document.output_intents() {
            Ok(read) => {
                assert!(!refused, "{repeats}");
                assert_eq!(read.value.len(), repeats);
            }
            Err(error) => {
                assert!(refused, "{repeats}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
                assert!(
                    error.message.contains("copies of names and strings"),
                    "{error}"
                );
            }
        }
    }
}

/// Direct annotations with `/Subtype` as a reference to one name of 200,000 bytes. Each
/// annotation copies the name into its result: 4 — within the limit, 100 — `Limit` at
/// `file_bytes` of 1,000,000, not 20 MB of copies.
#[test]
fn copies_of_a_shared_subtype_are_bounded() {
    let name = format!("/{}", "A".repeat(200_000));
    for (count, refused) in [(4, false), (100, true)] {
        let annots = "<< /Subtype 9 0 R /F 4 /Rect [0 0 1 1] >> ".repeat(count);
        let pdf = with_page("", &format!("/Annots [{annots}]"), vec![(9, name.clone())]);
        let document = Document::open(Bytes::from(pdf), &small_copies()).unwrap();
        let page = document.page(1).unwrap().unwrap();
        match page.annotations() {
            Ok(read) => {
                assert!(!refused, "{count}");
                assert_eq!(read.value.len(), count);
            }
            Err(error) => {
                assert!(refused, "{count}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
            }
        }
    }
}

/// Direct output intents with `/OutputConditionIdentifier` as a reference to one string of 200,000
/// bytes.
#[test]
fn copies_of_a_shared_condition_identifier_are_bounded() {
    let identifier = format!("({})", "x".repeat(200_000));
    for (count, refused) in [(4, false), (100, true)] {
        let intents = "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier 9 0 R >> "
            .repeat(count);
        let pdf = with_page(
            &format!("/OutputIntents [{intents}]"),
            "",
            vec![(9, identifier.clone())],
        );
        let document = Document::open(Bytes::from(pdf), &small_copies()).unwrap();
        match document.output_intents() {
            Ok(read) => {
                assert!(!refused, "{count}");
                assert_eq!(read.value.len(), count);
            }
            Err(error) => {
                assert!(refused, "{count}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
            }
        }
    }
}

/// 20,000 pages and `/Rotate` from `rotate` at the root or at each page.
fn pages_with_rotate(root: &str, page: &str, bodies: Vec<(u32, String)>) -> Vec<u8> {
    let kids = (0..20_000)
        .map(|index| format!("{} 0 R", 100 + index))
        .collect::<Vec<_>>()
        .join(" ");
    let mut all = bodies;
    all.push((1, String::from("<< /Type /Catalog /Pages 2 0 R >>")));
    all.push((
        2,
        format!(
            "<< /Type /Pages /Count 20000 /Kids [{kids}] /MediaBox [0 0 200 100] /Resources << >> {root} >>"
        ),
    ));
    for index in 0..20_000u32 {
        all.push((
            100 + index,
            format!("<< /Type /Page /Parent 2 0 R {page} >>"),
        ));
    }
    flat_file(&all)
}

/// `open` and `page(n)` of all pages; each has `pdf.rotate` and rotation 0.
fn open_all_pages(pdf: Vec<u8>) -> Duration {
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        assert_eq!(page.rotate(), 0);
        assert_eq!(page.warnings().len(), 1);
    }
    started.elapsed()
}

/// The root's `/Rotate` is a name of 10,000,000 bytes, 20,000 pages. The attribute is taken from
/// the entry without a copy: otherwise 200 GB of copies.
#[test]
fn a_huge_inherited_name_is_not_copied_per_page() {
    let name = format!("/Rotate /{}", "A".repeat(10_000_000));
    let elapsed = open_all_pages(pages_with_rotate(&name, "", Vec::new()));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// The `/Rotate` of each of 20,000 pages is a reference to one name of 10,000,000 bytes. The object
/// is read at `open` once and is copied neither to the entry nor to the page.
///
#[test]
fn a_huge_referenced_name_is_not_copied_per_record() {
    let name = format!("/{}", "A".repeat(10_000_000));
    let pdf = pages_with_rotate("", "/Rotate 7 0 R", vec![(7, name)]);
    let elapsed = open_all_pages(pdf);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// A page under two nodes with an equal `/Rotate` — a name of 10,000,000 bytes; 49,990 repeats of
/// the pair. A node pair is compared once, otherwise 500 GB of comparisons.
///
#[test]
fn equal_huge_attributes_are_compared_once() {
    let name = format!("/{}", "A".repeat(10_000_000));
    let pairs = 49_990;
    let bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!(
                "<< /Type /Pages /Count {} /Kids [{}] /MediaBox [0 0 200 100] /Resources << >> >>",
                2 * pairs,
                "5 0 R 6 0 R ".repeat(pairs)
            ),
        ),
        (
            5,
            format!("<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [7 0 R] /Rotate {name} >>"),
        ),
        (
            6,
            format!("<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [7 0 R] /Rotate {name} >>"),
        ),
        (7, String::from("<< /Type /Page /Parent 5 0 R >>")),
    ];
    let pdf = flat_file(&bodies);
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(document.page_count(), 2 * pairs);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// 20,000 nested nodes under the root, each with the entries `entry`; the bottom node holds one page
/// 20,000 times. Object 10 is `null`, object 11 is not in the file.
fn passed_chain(entry: &str) -> Vec<u8> {
    let (depth, repeats) = (20_000u32, 20_000usize);
    let first = 100;
    let page = first + depth;
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!(
                "<< /Type /Pages /Count {repeats} /Kids [{first} 0 R] /MediaBox [0 0 200 100] /Resources << >> >>"
            ),
        ),
        (10, String::from("null")),
    ];
    for level in 0..depth {
        let number = first + level;
        let parent = if level == 0 { 2 } else { number - 1 };
        let kids = if level + 1 == depth {
            format!("{page} 0 R ").repeat(repeats)
        } else {
            format!("{} 0 R", number + 1)
        };
        bodies.push((
            number,
            format!(
                "<< /Type /Pages /Parent {parent} 0 R /Count {repeats} /Kids [{kids}] {entry} >>"
            ),
        ));
    }
    bodies.push((page, format!("<< /Type /Page /Parent {} 0 R >>", page - 1)));
    flat_file(&bodies)
}

/// One page with its own `/Resources 5 0 R`, a dictionary of 1,000 graphics states, standing once
/// in each of 20,000 nodes of the root; each node holds `/Resources null`, so every path of the
/// page has its own link above the page's entry.
fn page_under_nodes() -> Vec<u8> {
    let nodes = 20_000u32;
    let first = 100;
    let page = first + nodes;
    let kids: String = (0..nodes)
        .map(|index| format!("{} 0 R ", first + index))
        .collect();
    let states: String = (0..1_000)
        .map(|index| format!("/G{index} << /LW 1 >> "))
        .collect();
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!("<< /Type /Pages /Count {nodes} /Kids [{kids}] /MediaBox [0 0 200 100] >>"),
        ),
        (5, format!("<< /ExtGState << {states}>> >>")),
    ];
    for index in 0..nodes {
        bodies.push((
            first + index,
            format!("<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [{page} 0 R] /Resources null >>"),
        ));
    }
    bodies.push((
        page,
        format!("<< /Type /Page /Parent {first} 0 R /Resources 5 0 R >>"),
    ));
    flat_file(&bodies)
}

/// A chain of 20,000 passed entries over a page repeated 20,000 times. Each entry is judged once
/// at open and a page read takes its holder by one pointer, not by a walk of the chain per
/// repeat: otherwise 400,000,000 steps per key at open and as many at the page reads.
/// `/Resources` only at open: the walk of its page reads is counted beside `Tree::above`. The
/// last file: a `/Resources` reference judged on 20,000 paths is read once.
///
#[test]
fn a_chain_of_passed_entries_is_judged_once() {
    let started = Instant::now();
    let document = Document::open(
        Bytes::from(passed_chain("/Rotate 10 0 R /Resources 10 0 R")),
        &Limits::default(),
    )
    .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(document.page_count(), 20_000);
    assert!(elapsed < Duration::from_secs(5), "open: {elapsed:?}");

    let pdf = passed_chain("/Rotate 10 0 R /CropBox null");
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        assert_eq!(page.rotate(), 0);
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "open and pages: {elapsed:?}"
    );

    // Each node's entry refers to the undefined object 11: a page read gives one
    // `pdf.missing_object` per key, the nearest entry with the count of the other 19,999, not
    // one note per passed entry (20,000 notes per key and page read, 1,200,000,000 in all).
    // Decided by the notes, not by the time.
    let pdf = passed_chain("/Rotate 11 0 R /CropBox 11 0 R /MediaBox 11 0 R");
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let nearest = Some(ObjId::new(100 + 20_000 - 1, 0));
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        let notes: Vec<_> = page
            .warnings()
            .iter()
            .filter(|warning| warning.code == "pdf.missing_object")
            .collect();
        assert_eq!(notes.len(), 3, "page {number}");
        for key in ["/Rotate", "/CropBox", "/MediaBox"] {
            let found = notes.iter().any(|note| {
                note.object == nearest
                    && note.text.starts_with(&format!("{key} refers to"))
                    && note.text.ends_with("that refer to missing objects: 19999")
            });
            assert!(found, "page {number}, {key}: {notes:?}");
        }
    }

    // The page's `/Resources 5 0 R` is judged on each of its 20,000 paths, yet read once: a read
    // per path is charged 20,000 times against `Limits::open_items` and the open is refused.
    // Decided by the refusal.
    let document = Document::open(Bytes::from(page_under_nodes()), &Limits::default()).unwrap();
    assert_eq!(document.page_count(), 20_000);
}

/// 20,000 nested nodes under the root, each with `/MediaBox 30000 0 R`; the objects 30000 to 49999
/// each refer to the next, object 50000 is `[0 0 50 100]`; the bottom node holds one page 20,000
/// times.
fn chained_box() -> Vec<u8> {
    let (depth, repeats) = (20_000u32, 20_000usize);
    let (first, chain) = (100, 30_000u32);
    let page = first + depth;
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!("<< /Type /Pages /Count {repeats} /Kids [{first} 0 R] /Resources << >> >>"),
        ),
        (chain + depth, String::from("[0 0 50 100]")),
    ];
    for level in 0..depth {
        let number = first + level;
        let parent = if level == 0 { 2 } else { number - 1 };
        let kids = if level + 1 == depth {
            format!("{page} 0 R ").repeat(repeats)
        } else {
            format!("{} 0 R", number + 1)
        };
        bodies.push((
            number,
            format!(
                "<< /Type /Pages /Parent {parent} 0 R /Count {repeats} /Kids [{kids}] /MediaBox {chain} 0 R >>"
            ),
        ));
        bodies.push((chain + level, format!("{} 0 R", chain + level + 1)));
    }
    bodies.push((page, format!("<< /Type /Page /Parent {} 0 R >>", page - 1)));
    flat_file(&bodies)
}

/// A reference chain of 20,000 objects in the `/MediaBox` of 20,000 nested nodes over a page
/// repeated 20,000 times. The chain is walked once at open and its end recorded, so each node's
/// entry and each page read looks the end up: a walk per node visit or page read is 400,000,000
/// steps.
#[test]
fn a_reference_chain_is_walked_once() {
    let started = Instant::now();
    let document = Document::open(Bytes::from(chained_box()), &Limits::default()).unwrap();
    let mut first = None;
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        first.get_or_insert(page.media_box());
    }
    let elapsed = started.elapsed();
    assert_eq!(document.page_count(), 20_000);
    let media = first.expect("a page");
    assert_eq!(
        [media.left, media.bottom, media.right, media.top],
        [0.0, 0.0, 50.0, 100.0]
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "open and pages: {elapsed:?}"
    );
}

/// The root's `/Kids` holds 20,000 references to the objects 30000 to 49999, each referring to the
/// next, 49999 to the page 50000; the page's `/Contents` and the root's `/Resources` are chains of
/// 20,000 links. The chains are walked once per document and their ends remembered: a walk per
/// `/Kids` item is 2 x 10^8 reads at open, a memo per read and not per document 8 x 10^8 over the
/// page reads.
fn chained_keys() -> Vec<u8> {
    const LINKS: u32 = 20_000;
    let kids = (30_000..30_000 + LINKS)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {LINKS} /Resources 80000 0 R >>"),
        ),
        (4, String::from("<< /Length 0 >>\nstream\n\nendstream")),
        (
            5,
            String::from(
                "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Length 0 >>\nstream\n\nendstream",
            ),
        ),
        (
            50_000,
            String::from(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 100] /Contents 60000 0 R >>",
            ),
        ),
        (100_000, String::from("<< /XObject << /X0 5 0 R >> >>")),
    ];
    for (start, end) in [(30_000, 50_000), (60_000, 4), (80_000, 100_000)] {
        for number in start..start + LINKS {
            let next = if number + 1 == start + LINKS {
                end
            } else {
                number + 1
            };
            bodies.push((number, format!("{next} 0 R")));
        }
    }
    flat_file(&bodies)
}

#[test]
fn reference_chains_under_tree_and_page_keys_are_walked_once() {
    let bytes = chained_keys();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let document = Document::open(Bytes::from(bytes), &Limits::default()).unwrap();
        let mut found = Vec::new();
        for number in 1..=document.page_count() {
            let page = document.page(number).unwrap().unwrap();
            let contents = page.contents().unwrap().value;
            let form = page
                .resources()
                .lookup(Category::XObject, b"X0")
                .unwrap()
                .value;
            found.push((
                contents.iter().map(|value| value.id()).collect::<Vec<_>>(),
                form.and_then(|value| value.id()),
            ));
        }
        let _ = sender.send(found);
    });
    let found = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("open and page reads within 5 s");
    assert_eq!(found.len(), 20_000);
    assert!(
        found
            .iter()
            .all(|(contents, form)| contents == &vec![Some(ObjId::new(4, 0))]
                && *form == Some(ObjId::new(5, 0)))
    );
}

//
//
//
#[test]
fn a_huge_oc_type_name_is_not_copied_per_call() {
    let name = format!("/{}", "A".repeat(5_000_000));
    let pdf = with_page(
        "",
        "",
        vec![(9, name), (10, String::from("<< /Type 9 0 R >>"))],
    );
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let layers = document.layers().unwrap();
    let oc = Object::Ref(ObjId::new(10, 0));
    let started = Instant::now();
    for _ in 0..50_000 {
        assert!(layers.visible(&oc).unwrap().value);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// The state is looked up once per pair '`/N` dictionary, `/AS` object', not by comparing the name
/// on each annotation.
///
#[test]
fn a_huge_shared_state_name_is_looked_up_once() {
    let name = format!("/{}", "A".repeat(20_000_000));
    let annots = "<< /Subtype /Square /F 4 /Rect [0 0 1 1] /AP 8 0 R /AS 9 0 R >> ".repeat(20_000);
    let pdf = with_page(
        "",
        &format!("/Annots [{annots}]"),
        vec![
            (5, String::from(FORM)),
            (8, String::from("<< /N << /Off 5 0 R >> >>")),
            (9, name),
        ],
    );
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let page = document.page(1).unwrap().unwrap();
    let started = Instant::now();
    let annotations = page.annotations().unwrap().value;
    let elapsed = started.elapsed();
    assert_eq!(annotations.len(), 20_000);
    assert!(
        annotations
            .iter()
            .all(|annotation| annotation.appearance.is_none())
    );
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// 50,000 `visible` calls answer without copying the array, otherwise 250 GB of copies.
///
///
#[test]
fn ocgs_items_are_not_copied_per_call() {
    let text = format!("({})", "x".repeat(5_000_000));
    let pdf = with_page(
        "",
        "",
        vec![
            (9, format!("[{text}]")),
            (10, String::from("<< /Type /OCMD /OCGs 9 0 R >>")),
        ],
    );
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let layers = document.layers().unwrap();
    let oc = Object::Ref(ObjId::new(10, 0));
    let started = Instant::now();
    for _ in 0..50_000 {
        let read = layers.visible(&oc).unwrap();
        assert!(read.value);
        let odd = |warning: &&ifpdf_model::Warning| warning.text.starts_with("/OCGs of the OCMD");
        assert_eq!(read.warnings.iter().filter(odd).count(), 1);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// The name is compared without a copy, otherwise 250 GB of copies.
///
///
#[test]
fn a_huge_shared_event_name_is_not_copied_per_entry() {
    let name = format!("/{}", "A".repeat(5_000_000));
    let entries = "<< /Event 9 0 R /OCGs [] >> ".repeat(50_000);
    let pdf = with_page(
        &format!("/OCProperties << /OCGs [] /D << /AS [{entries}] >> >>"),
        "",
        vec![(9, name)],
    );
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let started = Instant::now();
    let layers = document.layers().unwrap();
    let elapsed = started.elapsed();
    assert!(layers.groups().is_empty());
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// The `/Resources` of 20,000 pages is a reference to an object with a repeated key of 10,000,000
/// bytes. The lazy object's `pdf.duplicate_key` warning goes into each page; the key quote in it is
/// limited to 64 bytes, otherwise 200 GB of copies of text.
///
#[test]
fn a_huge_duplicate_key_is_not_quoted_per_page() {
    let key = format!("/{}", "K".repeat(10_000_000));
    let resources = format!("<< /Font << {key} 1 {key} 2 >> >>");
    let pdf = pages_with_rotate("", "/Resources 9 0 R", vec![(9, resources)]);
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    let started = Instant::now();
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        let codes: Vec<_> = page.warnings().iter().map(|warning| warning.code).collect();
        assert_eq!(codes, ["pdf.duplicate_key"]);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// The shared `/Resources` of 1,000 pages is a dictionary with the key `/A` 499,000 times.
/// Warnings about a repeat in the value — 16 and one summary one; otherwise each page would
/// repeat 498,999 warnings.
#[test]
fn duplicate_key_warnings_of_shared_resources_are_capped() {
    let pages = 1_000;
    let kids = (0..pages)
        .map(|index| format!("{} 0 R", 100 + index))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!("<< /Type /Pages /Count {pages} /Kids [{kids}] /MediaBox [0 0 200 100] >>"),
        ),
        (7, format!("<< {}>>", "/A 0 ".repeat(499_000))),
    ];
    for index in 0..pages {
        bodies.push((
            100 + index,
            String::from("<< /Type /Page /Parent 2 0 R /Resources 7 0 R >>"),
        ));
    }
    let document = Document::open(Bytes::from(flat_file(&bodies)), &Limits::default()).unwrap();
    let started = Instant::now();
    for number in 1..=document.page_count() {
        let page = document.page(number).unwrap().unwrap();
        assert_eq!(page.warnings().len(), 17);
    }
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}
