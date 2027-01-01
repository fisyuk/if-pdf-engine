//! The model calls read a shared object once per call — places 2–12 of the R1 table. M = 3 shared
//! objects, R = 50 repeats in a circle; the containers are direct unless the case says otherwise
//! (an indirect container would add +1 parse). The `File::get` parses per call at `cache_items: 0`
//! and the call result — by calculation in the comments; equality with the default cache —
//! additionally.
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{
    Annotation, Appearance, Bytes, Category, Chain, Document, ErrorKind, Limits, ObjId, Object,
    Put, Read, Warning,
};

const M: u32 = 3;
const R: u32 = 50;
/// Junk in shared objects: the test counts parses, not time.
const J: usize = 10;

/// A file from bodies (number, body).
fn file(bodies: &[(u32, String)]) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = bodies.to_vec();
    sorted.sort_by_key(|(number, _)| *number);
    for (number, body) in &sorted {
        rows.push((
            *number,
            Row::At(builder.obj(*number, 0, body.as_bytes()), 0),
        ));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    builder.startxref(xref);
    builder.0
}

/// Catalog 1 (`catalog` — its own keys), root 2, content 4, page 5 with `/Contents` and
/// `/Resources` from the arguments and the keys `page`; `objects` — the other bodies.
fn pdf(
    catalog: &str,
    contents: &str,
    resources: &str,
    page: &str,
    objects: &[(u32, String)],
) -> Vec<u8> {
    let mut bodies = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (2, "<< /Type /Pages /Kids [5 0 R] /Count 1 >>".to_string()),
        (4, stream("0 g 0 0 1 1 re f", "")),
        (
            5,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {contents} /Resources {resources} {page} >>"
            ),
        ),
    ];
    bodies.extend(objects.iter().cloned());
    file(&bodies)
}

fn stream(data: &str, entries: &str) -> String {
    format!(
        "<< /Length {} {entries} >>\nstream\n{data}\nendstream",
        data.len()
    )
}

fn junk(items: usize) -> String {
    format!("[{}]", "0 ".repeat(items))
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// M × R references in a circle to the objects `first`, `first + 1`, … `first + M − 1`.
fn circle(first: u32) -> String {
    (0..M * R)
        .map(|index| format!("{} 0 R", first + index % M))
        .collect::<Vec<_>>()
        .join(" ")
}

/// M references to the objects `first`…: one each.
fn once(first: u32) -> String {
    (first..first + M)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The number of the item `index` of the circle.
fn nth(first: u32, index: usize) -> ObjId {
    id(first + index as u32 % M)
}

fn open(pdf: &[u8], limits: &Limits) -> Document {
    Document::open(Bytes::from(pdf.to_vec()), limits).unwrap()
}

fn uncached() -> Limits {
    Limits {
        cache_items: 0,
        ..Limits::default()
    }
}

/// The `File::get` parses per `call`.
fn counted<T>(doc: &Document, call: impl FnOnce() -> T) -> (T, usize) {
    let parses = || doc.store().file().map_or(0, |file| file.parse_count());
    let before = parses();
    let value = call();
    (value, parses() - before)
}

/// A warning by (`code`, `text`, `object`).
type Warned = (&'static str, String, Option<ObjId>);

fn warnings(warnings: &[Warning]) -> Vec<Warned> {
    warnings
        .iter()
        .map(|warning| (warning.code, warning.text.clone(), warning.object))
        .collect()
}

/// The call result in one line: for equality with the default cache.
fn view(annotation: &Annotation) -> String {
    match annotation.appearance() {
        Appearance::Stream(stream) => format!("поток {:?}", stream.id()),
        Appearance::Own => "свой".into(),
        Appearance::Empty => "ничего".into(),
    }
}

fn annotations_summary(read: &Read<Vec<Annotation>>) -> String {
    let items: Vec<String> = read
        .value
        .iter()
        .map(|annotation| {
            format!(
                "{:?} {:?} {} {:?} {} {:?} {}",
                annotation.id,
                annotation.subtype,
                annotation.flags,
                annotation.rect,
                view(annotation),
                annotation.repair(),
                annotation.printed()
            )
        })
        .collect();
    format!("{items:?} {:?}", read.warnings)
}

/// `annotations()` of page 1: the result and the parses per call.
fn annotations(doc: &Document) -> (Read<Vec<Annotation>>, usize) {
    let page = doc.page(1).unwrap().unwrap();
    counted(doc, || page.annotations().unwrap())
}

/// The `annotations()` result with the default cache equals the result without a cache.
fn annotations_same_with_cache(pdf: &[u8], uncached: &Read<Vec<Annotation>>) {
    let doc = open(pdf, &Limits::default());
    let (cached, _) = annotations(&doc);
    assert_eq!(annotations_summary(&cached), annotations_summary(uncached));
}

const DIRECT_ANNOTATION: &str =
    "direct annotation dictionary in /Annots instead of an indirect reference (Table 30)";

/// Place 2: `/Annots` of M × R references to M indirect annotations. Parses M = 3, without the
/// check before parsing — M × R = 150. The result: M × R annotations, `id` in a circle 10, 11, 12,
/// 10, …
#[test]
fn place_2_annotations_by_reference() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| {
            (
                number,
                format!(
                    "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /Junk {} >>",
                    junk(J)
                ),
            )
        })
        .collect();
    let pdf = pdf(
        "",
        "4 0 R",
        "<< >>",
        &format!("/Annots [{}]", circle(10)),
        &objects,
    );
    let doc = open(&pdf, &uncached());
    let (read, parses) = annotations(&doc);
    assert_eq!(parses, M as usize);
    assert_eq!(read.value.len(), (M * R) as usize);
    for (index, annotation) in read.value.iter().enumerate() {
        assert_eq!(annotation.id, Some(nth(10, index)), "{index}");
    }
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    annotations_same_with_cache(&pdf, &read);
}

/// Place 3: M × R direct annotations, each with a direct `/AP << /N k 0 R >>` in a circle to M
/// appearance streams. Parses M, without memory — M × R. The result: the appearance of each is
/// stream k in a circle.
#[test]
fn place_3_appearance_streams_by_reference() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| {
            (
                number,
                stream(
                    "",
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Junk {}",
                        junk(J)
                    ),
                ),
            )
        })
        .collect();
    let annots: String = (0..(M * R) as usize)
        .map(|index| {
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /N {} 0 R >> >> ",
                nth(10, index).num
            )
        })
        .collect();
    let pdf = pdf(
        "",
        "4 0 R",
        "<< >>",
        &format!("/Annots [{annots}]"),
        &objects,
    );
    let doc = open(&pdf, &uncached());
    let (read, parses) = annotations(&doc);
    assert_eq!(parses, M as usize);
    assert_eq!(read.value.len(), (M * R) as usize);
    for (index, annotation) in read.value.iter().enumerate() {
        assert_eq!(
            view(annotation),
            format!("поток {:?}", Some(nth(10, index)))
        );
    }
    assert_eq!(
        warnings(&read.warnings),
        [("pdf.annots", DIRECT_ANNOTATION.to_string(), Some(id(5)))]
    );
    annotations_same_with_cache(&pdf, &read);
}

/// Place 4: `/Contents` of M × R references to M streams. Parses M, without memory — M × R. The
/// result: M × R streams, numbers in a circle.
#[test]
fn place_4_contents() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| (number, stream("", &format!("/Junk {}", junk(J)))))
        .collect();
    let pdf = pdf("", &format!("[{}]", circle(10)), "<< >>", "", &objects);
    let run = |doc: &Document| {
        let page = doc.page(1).unwrap().unwrap();
        counted(doc, || page.contents().unwrap())
    };
    let doc = open(&pdf, &uncached());
    let (read, parses) = run(&doc);
    assert_eq!(parses, M as usize);
    let ids: Vec<Option<ObjId>> = read.value.iter().map(|value| value.id()).collect();
    let expected: Vec<Option<ObjId>> = (0..(M * R) as usize)
        .map(|index| Some(nth(10, index)))
        .collect();
    assert_eq!(ids, expected);
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    let (cached, _) = run(&open(&pdf, &Limits::default()));
    assert_eq!(format!("{cached:?}"), format!("{read:?}"));
}

/// Place 5: `/ColorSpace` of M × R names to M arrays in a circle. `Resources::entries` and
/// `ResourceCategory::entries` — M parses per call, without memory — M × R. The result: M × R
/// pairs, the names `/C0`, `/C1`, … in file order, numbers in a circle.
#[test]
fn place_5_resource_entries() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| {
            (
                number,
                format!("[/Separation /S{number} /DeviceGray 9 0 R {}]", junk(J)),
            )
        })
        .chain([(
            9,
            "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>".to_string(),
        )])
        .collect();
    let spaces: String = (0..(M * R) as usize)
        .map(|index| format!("/C{index} {} 0 R ", nth(10, index).num))
        .collect();
    let pdf = pdf(
        "",
        "4 0 R",
        &format!("<< /ColorSpace << {spaces} >> >>"),
        "",
        &objects,
    );
    let expected: Vec<(String, Option<ObjId>)> = (0..(M * R) as usize)
        .map(|index| (format!("C{index}"), Some(nth(10, index))))
        .collect();
    let run = |doc: &Document| {
        let page = doc.page(1).unwrap().unwrap();
        let resources = page.resources().clone();
        let (whole, first) = counted(doc, || resources.entries(Category::ColorSpace).unwrap());
        let category = resources
            .category(Category::ColorSpace)
            .unwrap()
            .value
            .unwrap();
        let (sub, second) = counted(doc, || category.entries().unwrap());
        (whole, first, sub, second)
    };
    let doc = open(&pdf, &uncached());
    let (whole, first, sub, second) = run(&doc);
    assert_eq!((first, second), (M as usize, M as usize));
    for read in [&whole, &sub] {
        let got: Vec<(String, Option<ObjId>)> = read
            .value
            .iter()
            .map(|(name, value)| {
                (
                    String::from_utf8_lossy(name.as_bytes()).into_owned(),
                    value.id(),
                )
            })
            .collect();
        assert_eq!(got, expected);
        assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    }
    let (cached, _, cached_sub, _) = run(&open(&pdf, &Limits::default()));
    assert_eq!(format!("{cached:?}"), format!("{whole:?}"));
    assert_eq!(format!("{cached_sub:?}"), format!("{sub:?}"));
}

/// OCG `number`: `/Usage` from `usage`.
fn ocg(number: u32, usage: &str) -> (u32, String) {
    (
        number,
        format!(
            "<< /Type /OCG /Name (L{number}) {usage} /Junk {} >>",
            junk(J)
        ),
    )
}

/// `doc.layers()`: the result in one line (groups, states, warnings) and the parses.
fn layers(doc: &Document) -> (String, Vec<Warned>, usize) {
    let (layers, parses) = counted(doc, || doc.layers().unwrap());
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| {
            (
                id(number),
                layers.is_on(id(number)),
                layers.is_on_default(id(number)),
            )
        })
        .collect();
    (
        format!("{:?} {states:?}", layers.groups()),
        warnings(layers.warnings()),
        parses,
    )
}

/// `doc.layers()` without a cache and with the default cache: the results are equal; the result
/// without a cache.
fn layers_both(pdf: &[u8]) -> (String, Vec<Warned>, usize) {
    let uncached = layers(&open(pdf, &uncached()));
    let cached = layers(&open(pdf, &Limits::default()));
    assert_eq!((&cached.0, &cached.1), (&uncached.0, &uncached.1));
    uncached
}

/// Place 6: `/OCGs` of M × R references. Parses M, without the check before parsing — M × R. The
/// result: `groups()` — M numbers; all OCGs `ON`.
#[test]
fn place_6_ocgs() {
    let objects: Vec<(u32, String)> = (10..10 + M).map(|number| ocg(number, "")).collect();
    let catalog = format!("/OCProperties << /OCGs [{}] /D << >> >>", circle(10));
    let pdf = pdf(&catalog, "4 0 R", "<< >>", "", &objects);
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, M as usize);
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| (id(number), true, true))
        .collect();
    assert_eq!(
        summary,
        format!("{:?} {states:?}", [id(10), id(11), id(12)])
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// Places 7 and 11: `/OCGs [M]`, `/D << /BaseState /OFF /ON [M × R] /OFF [M × R] >>`. `/ON` and
/// `/OFF` take the numbers read by `read_groups`: parses M. Without place 11 (a set per array) —
/// 3M, without places 7 and 11 — M + 2·M·R. The result: `is_on` and
/// `is_on_default` are true (§8.11.4.5 b: `/OFF` changes nothing) for all M; the warning
/// `/BaseState /OFF` alone.
#[test]
fn places_7_and_11_on_and_off() {
    let objects: Vec<(u32, String)> = (10..10 + M).map(|number| ocg(number, "")).collect();
    let catalog = format!(
        "/OCProperties << /OCGs [{}] /D << /BaseState /OFF /ON [{}] /OFF [{}] >> >>",
        once(10),
        circle(10),
        circle(10)
    );
    let pdf = pdf(&catalog, "4 0 R", "<< >>", "", &objects);
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, M as usize);
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| (id(number), true, true))
        .collect();
    assert_eq!(
        summary,
        format!("{:?} {states:?}", [id(10), id(11), id(12)])
    );
    let expected = vec![(
        "pdf.oc",
        "/BaseState /OFF in /D (Table 99: ON in /D): all OCGs are OFF, then /ON".to_string(),
        Some(id(1)),
    )];
    assert_eq!(warnings, expected);
}

/// Place 8: `/AS` of M × R references to M entries without `/Event /Print`. Parses M, without the
/// check before parsing — M × R. The result: no print states, all OCGs `ON`.
#[test]
fn place_8_usage_entries() {
    let objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| {
            (
                number,
                format!("<< /Event /View /Category [/View] /Junk {} >>", junk(J)),
            )
        })
        .collect();
    let catalog = format!("/OCProperties << /OCGs [] /D << /AS [{}] >> >>", circle(10));
    let pdf = pdf(&catalog, "4 0 R", "<< >>", "", &objects);
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, M as usize);
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| (id(number), true, true))
        .collect();
    assert_eq!(summary, format!("[] {states:?}"));
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// Place 9: an OCMD 8 with `/OCGs` of M × R references; `layers()` taken before the measurement.
/// `visible(8 0 R)` — parses M + 1 (the OCMD and M OCGs), without the check before parsing — M × R
/// + 1. The result: visible (all OCGs `ON`, `/P /AnyOn`).
#[test]
fn place_9_ocmd_members() {
    let mut objects: Vec<(u32, String)> = (10..10 + M).map(|number| ocg(number, "")).collect();
    objects.push((8, format!("<< /Type /OCMD /OCGs [{}] >>", circle(10))));
    let catalog = format!("/OCProperties << /OCGs [{}] /D << >> >>", once(10));
    let pdf = pdf(&catalog, "4 0 R", "<< >>", "", &objects);
    let run = |doc: &Document| {
        let layers = doc.layers().unwrap();
        counted(doc, || layers.visible(&Object::Ref(id(8))).unwrap())
    };
    let (read, parses) = run(&open(&pdf, &uncached()));
    assert_eq!(parses, M as usize + 1);
    assert!(read.value);
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    let (cached, _) = run(&open(&pdf, &Limits::default()));
    assert_eq!(cached, read);
}

/// Place 10: M × R direct annotations `/AP << /N 9 0 R >> /AS k 0 R`, `/AS` in a circle to M names;
/// 9 is a state dictionary 'name → stream' of M streams 20…. Parses 2M + 1: 9, M names, M streams;
/// without the check before reading `/AS` — M × R + M + 1. The result: the appearance of each is
/// the stream of its name in a circle.
#[test]
fn place_10_appearance_state_by_reference() {
    let mut objects: Vec<(u32, String)> = (0..M)
        .map(|index| (10 + index, format!("/S{index}")))
        .collect();
    objects.extend((0..M).map(|index| {
        (
            20 + index,
            stream("", "/Type /XObject /Subtype /Form /BBox [0 0 1 1]"),
        )
    }));
    let states: String = (0..M)
        .map(|index| format!("/S{index} {} 0 R ", 20 + index))
        .collect();
    objects.push((9, format!("<< {states}>>")));
    let annots: String = (0..(M * R) as usize)
        .map(|index| {
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /N 9 0 R >> /AS {} 0 R >> ",
                nth(10, index).num
            )
        })
        .collect();
    let pdf = pdf(
        "",
        "4 0 R",
        "<< >>",
        &format!("/Annots [{annots}]"),
        &objects,
    );
    let doc = open(&pdf, &uncached());
    let (read, parses) = annotations(&doc);
    assert_eq!(parses, 2 * M as usize + 1);
    assert_eq!(read.value.len(), (M * R) as usize);
    for (index, annotation) in read.value.iter().enumerate() {
        assert_eq!(
            view(annotation),
            format!("поток {:?}", Some(nth(20, index)))
        );
    }
    assert_eq!(
        warnings(&read.warnings),
        [("pdf.annots", DIRECT_ANNOTATION.to_string(), Some(id(5)))]
    );
    annotations_same_with_cache(&pdf, &read);
}

/// The catalog: `/OCGs [M]` and `/D << /AS [entries] >>`; OCGs with `/PrintState /OFF`.
fn usage_pdf(entries: &str, more: &[(u32, String)]) -> Vec<u8> {
    let mut objects: Vec<(u32, String)> = (10..10 + M)
        .map(|number| ocg(number, "/Usage << /Print << /PrintState /OFF >> >>"))
        .collect();
    objects.extend(more.iter().cloned());
    let catalog = format!(
        "/OCProperties << /OCGs [{}] /D << /AS [{entries}] >> >>",
        once(10)
    );
    pdf(&catalog, "4 0 R", "<< >>", "", &objects)
}

/// The `usage_pdf` result: M print states `OFF` — `is_on` false, `is_on_default` true; M
/// `pdf.gs_reading` about `/AS`.
fn assert_print_states(summary: &str, warnings: &[Warned]) {
    let states: Vec<(ObjId, bool, bool)> = (10..10 + M)
        .map(|number| (id(number), false, true))
        .collect();
    assert_eq!(
        summary,
        format!("{:?} {states:?}", [id(10), id(11), id(12)])
    );
    let expected: Vec<Warned> = (10..10 + M)
        .map(|number| {
            (
                "pdf.gs_reading",
                "standard: a printing application does not apply /AS (§8.11.4.5), OCG ON; taken: \
                 /AS with /Event /Print is applied, OCG OFF"
                    .to_string(),
                Some(id(number)),
            )
        })
        .collect();
    assert_eq!(warnings, expected.as_slice());
}

/// The limit of 'an `/AS` entry, an OCG' pairs (`Limits::items`): for each `(items, refused)` —
/// `layers()` passes or gives the former refusal.
fn assert_pairs(pdf: &[u8], cases: &[(usize, bool)]) {
    for &(items, refused) in cases {
        let limits = Limits {
            items,
            cache_items: 0,
            ..Limits::default()
        };
        let doc = open(pdf, &limits);
        match doc.layers() {
            Ok(_) => assert!(!refused, "items = {items}: no refusal"),
            Err(error) => {
                assert!(refused, "items = {items}: {error}");
                assert_eq!(error.kind, ErrorKind::Limit, "{error}");
                assert!(
                    error
                        .message
                        .contains("too many pairs 'entry of /AS, OCG' in /D"),
                    "{error}"
                );
            }
        }
    }
}

/// Place 11: E = R direct `/AS` entries with `/Event /Print` and a direct `/OCGs [M]` to the same M
/// OCGs. `references` takes the numbers read by `read_groups`: parses 2M — `read_groups` and
/// `print_state`; without place 11 — M + E·M + M. The result: M print states, E·M pairs.
#[test]
fn place_11_usage_groups_shared_by_entries() {
    let entry = format!(
        "<< /Event /Print /Category [/Print] /OCGs [{}] >> ",
        once(10)
    );
    let pdf = usage_pdf(&entry.repeat(R as usize), &[]);
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, 2 * M as usize);
    assert_print_states(&summary, &warnings);
    let pairs = (R * M) as usize;
    assert_pairs(&pdf, &[(pairs, false), (pairs - 1, true)]);
}

/// Place 12: E = R direct `/AS` entries with `/Event /Print` and `/OCGs 30 0 R`, 30 = `[M]`. A
/// shared array is recognized by number before reading: parses 2M + 1; without the check before
/// reading — 2M + E. The result: M print states, M pairs — the shared array is walked once. The
/// pairs are fewer than E·M: at `items = E·M − 1` there is no refusal (`items` below E — `/AS`
/// cannot be read, so exactly M cannot be checked by this limit).
#[test]
fn place_12_usage_shared_groups_array() {
    let entry = "<< /Event /Print /Category [/Print] /OCGs 30 0 R >> ";
    let pdf = usage_pdf(
        &entry.repeat(R as usize),
        &[(30, format!("[{}]", once(10)))],
    );
    let (summary, warnings, parses) = layers_both(&pdf);
    assert_eq!(parses, 2 * M as usize + 1);
    assert_print_states(&summary, &warnings);
    assert_pairs(&pdf, &[((R * M) as usize - 1, false)]);
}

/// The `/AS` pairs: two entries with `/Event /Print` and different indirect `/OCGs` 30 and 31, each
/// with M × R references in a circle. The repeats in `references` stay: pairs 2·M·R = 300, at
/// `items = 299` — the former refusal, at `items = 300` — none.
///
#[test]
fn usage_pairs_count_repeats() {
    let entries = "<< /Event /Print /OCGs 30 0 R >> << /Event /Print /OCGs 31 0 R >>";
    let pdf = usage_pdf(
        entries,
        &[
            (30, format!("[{}]", circle(10))),
            (31, format!("[{}]", circle(10))),
        ],
    );
    let pairs = (2 * M * R) as usize;
    assert!(J < pairs - 1);
    assert_pairs(&pdf, &[(pairs, false), (pairs - 1, true)]);
}

/// Five dictionaries of 1,100 pairs push each other out of the cache, and 40 links to them read
/// each once; an edit of a dictionary is seen.
#[test]
fn a_heavy_end_of_a_chain_is_read_once() {
    let heavy = format!(
        "<< {} >>",
        (0..1100).map(|at| format!("/K{at} 0 ")).collect::<String>()
    );
    let mut objects: Vec<_> = (10..15).map(|number| (number, heavy.clone())).collect();
    let links = |link: u32| id(10 + link % 5);
    objects.extend((0..40).map(|link| (100 + link, format!("{} 0 R", 10 + link % 5))));
    let limits = Limits {
        cache_items: 3000,
        ..Limits::default()
    };
    let mut doc = open(&pdf("", "4 0 R", "<< >>", "", &objects), &limits);
    let all = |doc: &Document| {
        counted(doc, || {
            for link in 0..40 {
                assert_eq!(doc.follow(id(100 + link)).unwrap(), Chain::End(links(link)));
            }
        })
        .1
    };
    assert_eq!(all(&doc), 40 + 5, "each link and each dictionary");
    // The first links may have left the cache with the dictionaries read after them.
    assert!(all(&doc) <= 5);
    doc.batch(|batch| batch.put(id(10), Put::Object(Object::Ref(id(4)))))
        .unwrap();
    assert_eq!(doc.follow(id(10)).unwrap(), Chain::End(id(4)));
    assert_eq!(doc.follow(id(100)).unwrap(), Chain::End(id(4)));
}
