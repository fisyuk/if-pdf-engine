//! Shared parts of a hostile input: the work is bounded by the file, not by the count of
//! references.
use super::super::again;
use super::names::deref;
use super::*;

/// A file of `objs` by their numbers from 1; object 1 is the catalog.
pub(crate) fn pdf(objs: &[String]) -> Document {
    limited(objs, &ifpdf_model::Limits::default())
}

fn limited(objs: &[String], limits: &ifpdf_model::Limits) -> Document {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
    for (at, body) in objs.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", at + 1).as_bytes());
    }
    let start = out.len();
    table += &format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n",
        objs.len() + 1
    );
    out.extend_from_slice(table.as_bytes());
    Document::open(out.into(), limits).expect("synthetics")
}

const PAGE: &str = "/Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >>";

/// The page tree of `kids`; the catalog has `catalog`.
fn tree(catalog: &str, kids: &str, count: usize) -> Vec<String> {
    vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"),
    ]
}

/// 300 leaves share one `/Names` array of 300 keys: it is read once.
#[test]
fn shared_arrays_are_read_once() {
    let kids: String = (0..300).map(|n| format!("{} 0 R ", n + 5)).collect();
    let names: String = (0..300)
        .map(|n| format!("(k{n:03}) [3 0 R /Fit] "))
        .collect();
    let mut objs = tree(
        &format!("/Names << /Dests << /Kids [{kids}] >> >>"),
        "3 0 R",
        1,
    );
    objs.push(format!("<< {PAGE} >>"));
    objs.push(format!("[{names}]"));
    objs.extend((0..300).map(|_| "<< /Names 4 0 R >>".to_owned()));
    let doc = pdf(&objs);
    let read = names::named(&doc, b"Dests");
    assert_eq!((read.pairs.len(), read.broken), (300, true));
    assert!(read.steps <= doc.store().live(), "{}", read.steps);
}

/// 300 fonts over one chain of 300 objects, 1,000 objects for the digests: the fonts past the
/// bound count as different and come under new names.
#[test]
fn digests_stop_at_their_bound() {
    let fonts: String = (0..300)
        .map(|n| format!("/F{n} << /N {n} /Next 5 0 R >> "))
        .collect();
    let mut objs = tree(
        &format!("/AcroForm << /Fields [4 0 R] /DR << /Font << {fonts} >> >> >>"),
        "3 0 R",
        1,
    );
    objs.push(format!("<< {PAGE} /Annots [4 0 R] >>"));
    objs.push("<< /Subtype /Widget /Rect [0 0 9 9] /FT /Tx /T (x) >>".into());
    objs.extend((0..300).map(|n| format!("<< /Next {} 0 R >>", n + 6)));
    objs.push("null".into());
    let doc = pdf(&objs);
    let source =
        fields::Source::read(&doc, &Pages::new(&doc, &[1]), &BTreeSet::new()).expect("reads");
    let new = |bound| {
        let mut output = fields::Output::bounded(&doc, bound).expect("reads");
        let entries = output.names(&doc, &source).expect("reads").entries;
        entries
            .into_iter()
            .map(|(_, name, _)| name)
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(new(None).len(), 0, "all are equal");
    let names = new(Some(1_000));
    // Three chains of 301 objects fit.
    assert_eq!(names.len(), 297);
    assert!(names.iter().all(|name| name.ends_with(b"_2")));
}

/// 300 fonts share one long string, or a stream with a long key, 1,000 units for the digests: the
/// bound counts the bytes hashed again, not only the objects.
#[test]
fn digests_count_what_they_hash() {
    let mut objs = tree("", "3 0 R", 1);
    objs.push(format!("<< {PAGE} >>"));
    let long = "x".repeat(65_536);
    objs.push(format!("({long})"));
    objs.push(format!("<< /Length 0 /{long} 1 >>\nstream\n\nendstream"));
    let doc = pdf(&objs);
    for id in [4, 5] {
        let mut digests = digest::Digests::new(&doc, Some(1_000));
        let next = Object::Ref(ObjId::new(id, 0));
        let read = (0..300).filter(|n| {
            let mut font = Dict::default();
            font.insert(Name::new("N"), Object::Int(*n));
            font.insert(Name::new("Next"), next.clone());
            digests.of(&Object::Dict(font)).is_some()
        });
        // 1,000 units are at most 256,000 bytes past the first read of the shared object.
        let read = read.count();
        assert!((2..=5).contains(&read), "{id}: {read}");
        // One object under many names is read once.
        let mut digests = digest::Digests::new(&doc, Some(1));
        assert!((0..300).all(|_| digests.of(&next).is_some()));
    }
}

/// [`settle`] for an output that has the fields of `doc` already.
fn settled(doc: &mut Document, numbers: &[usize]) -> Settled {
    settled_with(doc, numbers, &BTreeMap::new())
}

/// [`settled`] with the keys of the attachments.
fn settled_with(
    doc: &mut Document,
    numbers: &[usize],
    files: &BTreeMap<Vec<u8>, Option<Vec<u8>>>,
) -> Settled {
    let pages = Pages::new(doc, numbers);
    let source = fields::Source::read(doc, &pages, &BTreeSet::new()).expect("reads");
    let mut form = fields::Output::new(doc).expect("reads");
    let mut given = form.names(doc, &source).expect("reads");
    let given = Given {
        fields: &mut given,
        form: &mut form,
        files,
        gone: &annots::Gone::default(),
        nodes: &source.carried,
    };
    settle(doc, &pages, &[], given).expect("settles")
}

/// A page that stands twice in the tree is one object: what is wrong on it counts once.
#[test]
fn a_repeated_page_is_settled_once() {
    let mut objs = tree("", "3 0 R 3 0 R", 2);
    objs.push(format!(
        "<< {PAGE} /Annots [null << /Subtype /Link /Rect [0 0 9 9] /Dest (no) >>] >>"
    ));
    let settled = settled(&mut pdf(&objs), &[1, 2]);
    assert_eq!((settled.nulls, settled.missing), (1, 1));
}

/// The keys that all go but the first and the last, of a dictionary and of a page, are not taken
/// out one by one.
#[test]
fn many_keys_go_at_once() {
    let moved = |count: usize, in_page: bool| {
        let keys: String = (0..count).map(|n| format!("/K{n:04} 5 0 R ")).collect();
        let keys = format!("/First 1 {keys} /Last 2");
        let mut objs = tree("", "3 0 R 4 0 R", 2);
        let own = if in_page { &keys } else { "/X 6 0 R" };
        objs.push(format!("<< {own} {PAGE} >>"));
        objs.push(format!("<< {PAGE} >>"));
        // The page of the number is not taken.
        objs.push("<< /S /GoTo /D [1 /Fit] >>".into());
        objs.push(format!("<< {keys} >>"));
        let mut doc = pdf(&objs);
        ifpdf_cos::testing::steps::take();
        settled(&mut doc, &[1]);
        let moved = ifpdf_cos::testing::steps::take();
        let at = Object::Ref(ObjId::new(if in_page { 3 } else { 6 }, 0));
        let left = names::dict(&doc, Some(&at)).expect("reads");
        let left = left.expect("a dictionary");
        assert!(!left.iter().any(|(key, _)| key.as_bytes().starts_with(b"K")));
        for (key, value) in [("First", 1), ("Last", 2)] {
            assert_eq!(left.get(key.as_bytes()), Some(&Object::Int(value)));
        }
        moved
    };
    for in_page in [false, true] {
        let (few, many) = (moved(100, in_page), moved(400, in_page));
        assert!(few > 0 && many < 8 * few, "{in_page}: {few} {many}");
    }
}

/// A long string that `/P` of a hundred targets leads to is looked up once, and each target has
/// the page it names.
#[test]
fn a_long_attachment_page_is_looked_up_once() {
    const LONG: usize = 10_000;
    let long = "x".repeat(LONG);
    let mut objs = tree(
        &format!("/Names << /Dests << /Names [({long}) [4 0 R /Fit]] >> >>"),
        "3 0 R 4 0 R",
        2,
    );
    let actions = "<< /S /GoToE /T << /R /C /P 5 0 R >> >> ".repeat(100);
    objs.push(format!("<< {PAGE} /X [{actions}] >>"));
    objs.push(format!("<< {PAGE} >>"));
    objs.push(format!("({long})"));
    let mut doc = pdf(&objs);
    names::steps::take();
    settled(&mut doc, &[1, 2]);
    let steps = names::steps::take();
    let page = names::dict(&doc, Some(&Object::Ref(ObjId::new(3, 0)))).expect("reads");
    let page = page.expect("a page");
    let Some(Object::Array(actions)) = page.get(b"X") else {
        panic!("{page:?}");
    };
    let named = |action: &Object| {
        let target = action.as_dict().and_then(|action| action.get(b"T"));
        let page = target.and_then(Object::as_dict)?.get(b"P")?;
        page.as_int()
    };
    assert_eq!(actions.len(), 100);
    assert!(actions.iter().all(|action| named(action) == Some(1)));
    assert!(steps < 10 * LONG, "{steps}");
}

/// A field with 1,000 kids by reference, one of them on a page that stands many times: ten more
/// repeats of the page cost less than one walk of the kids.
#[test]
fn kids_are_walked_once() {
    let steps = |repeats: usize| {
        let kids: String = (0..1_000).map(|n| format!("{} 0 R ", n + 6)).collect();
        let pages = "3 0 R ".repeat(repeats);
        let mut objs = tree("/AcroForm << /Fields [4 0 R] >>", &pages, repeats);
        objs.push(format!("<< {PAGE} /Annots [6 0 R] >>"));
        objs.push("<< /FT /Tx /T (x) /Kids 5 0 R >>".into());
        objs.push(format!("[{kids}]"));
        objs.extend(
            (0..1_000).map(|_| "<< /Subtype /Widget /Rect [0 0 9 9] /Parent 4 0 R >>".to_owned()),
        );
        let mut plain = tree("", "3 0 R", 1);
        plain.push(format!("<< {PAGE} >>"));
        let (mut target, mut doc) = (pdf(&plain), pdf(&objs));
        let numbers: Vec<usize> = (1..=repeats).collect();
        let mut join = Join::default();
        names::steps::take();
        join.add(&mut target, &mut doc, &numbers).expect("joins");
        let steps = names::steps::take();
        join.finish(&mut target).expect("writes");
        // The field with all its widgets, and one with one widget for each repeat.
        let form = names::dict(&target, target.catalog().get(b"AcroForm")).expect("reads");
        let fields = deref(&target, form.expect("a form").get(b"Fields")).expect("reads");
        let Some(Object::Array(fields)) = fields else {
            panic!("{fields:?}");
        };
        let kids = fields.iter().map(|field| {
            let field = names::dict(&target, Some(field)).expect("reads");
            match deref(&target, field.expect("a field").get(b"Kids")).expect("reads") {
                Some(Object::Array(kids)) => kids.len(),
                other => panic!("{other:?}"),
            }
        });
        let mut expected = vec![1; repeats];
        expected[0] = 1_000;
        assert_eq!(kids.collect::<Vec<_>>(), expected);
        steps
    };
    let (few, many) = (steps(10), steps(20));
    assert!(many - few < 1_000, "{few} {many}");
}

/// A part of a later input's trees over the bound of a value is left out with a line; a page that
/// does not need it is joined (D13).
#[test]
fn trees_that_do_not_read_are_left_out() {
    let long = "0 ".repeat(2_000);
    let form = "/AcroForm << /Fields [5 0 R] >>".to_owned();
    let field = "<< /FT /Tx /T (x) /Kids [4 0 R] >>".to_owned();
    for (name, catalog, field, part) in [
        (
            "the form",
            "/AcroForm 6 0 R".to_owned(),
            field.clone(),
            format!("<< /Fields [5 0 R] /X [{long}] >>"),
        ),
        (
            "/Fields",
            "/AcroForm << /Fields 6 0 R >>".into(),
            field.clone(),
            format!("[5 0 R {long}]"),
        ),
        (
            "/Names",
            format!("{form} /Names 6 0 R"),
            field,
            format!("<< /X [{long}] >>"),
        ),
        (
            "/Kids",
            form,
            "<< /FT /Tx /T (x) /Kids 6 0 R >>".into(),
            format!("[4 0 R {long}]"),
        ),
        (
            "two names of one destination",
            "/Dests << /a 6 0 R /b 6 0 R >>".into(),
            "null".into(),
            format!("[3 0 R /Fit {long}]"),
        ),
    ] {
        let mut objs = tree(&catalog, "3 0 R", 1);
        objs.push(format!("<< {PAGE} /Annots [4 0 R] >>"));
        objs.push("<< /Subtype /Widget /Rect [0 0 9 9] /Parent 5 0 R >>".into());
        objs.push(field);
        objs.push(part);
        let limits = ifpdf_model::Limits {
            value_items: 1_000,
            ..Default::default()
        };
        let mut doc = limited(&objs, &limits);
        let mut plain = tree("", "3 0 R", 1);
        plain.push(format!("<< {PAGE} >>"));
        let mut target = pdf(&plain);
        let mut join = Join::default();
        let added = join.add(&mut target, &mut doc, &[1]).expect(name);
        join.finish(&mut target).expect(name);
        let told = added.lines.iter();
        let told: Vec<_> = told.filter(|(code, _)| *code == "pdfwrite.tree").collect();
        let once: BTreeSet<_> = told.iter().collect();
        assert!(!told.is_empty(), "{name}: {:?}", added.lines);
        assert_eq!(told.len(), once.len(), "{name}: {told:?}");
        assert_eq!(target.page_count(), 2, "{name}");
    }
}

/// Links and actions that share a long value hold six items of a destination, by a name, by a
/// reference and with an integer page, and one renamed list of fields.
#[test]
fn shared_values_are_not_multiplied() {
    let long = |first: &str| {
        format!(
            "[{first} /Fit /{} {}]",
            "N".repeat(1_000),
            "0 ".repeat(1_000)
        )
    };
    let field = "<< /Subtype /Widget /Rect [0 0 9 9] /FT /Tx /T (x) >>";
    let mut objs = tree(
        &format!(
            "/AcroForm << /Fields [4 0 R] >> /Dests << /x {} >>",
            long("3 0 R")
        ),
        "3 0 R",
        1,
    );
    objs.push(format!("<< {PAGE} /Annots [4 0 R {}] >>", {
        (0..40)
            .map(|n| format!("{} 0 R ", n + 8))
            .collect::<String>()
    }));
    objs.push(field.into());
    objs.push(long("3 0 R"));
    objs.push(long("0"));
    objs.push(format!("[{}]", "(x) ".repeat(1_000)));
    let kinds = [
        "/Dest /x",
        "/Dest 5 0 R",
        "/Dest 6 0 R",
        "/A << /S /ResetForm /Fields 7 0 R >>",
    ];
    objs.extend((0..40).map(|n| {
        // Half of the lists by a reference to the reference.
        let keys = kinds[n % 4].replace("7 0 R", if n % 8 == 3 { "48 0 R" } else { "7 0 R" });
        format!("<< /Subtype /Link /Rect [0 0 9 9] {keys} >>")
    }));
    objs.push("7 0 R".into());
    let mut doc = pdf(&objs);
    // Until the edits are written every link holds its array: the rest is not in its memory.
    for id in [5, 6] {
        let id = Object::Ref(ObjId::new(id, 0));
        let items = names::head(&doc, Some(&id)).expect("reads");
        assert!(items.expect("an array").capacity() < 100);
    }
    let settled = settled(&mut doc, &[1]);
    assert_eq!((settled.missing, settled.integers), (0, 10));
    let mut lists = BTreeSet::new();
    for n in 0..40 {
        let link = names::dict(&doc, Some(&Object::Ref(ObjId::new(n + 8, 0)))).expect("reads");
        let link = link.expect("a link");
        if n % 4 == 3 {
            let action = names::dict(&doc, link.get(b"A")).expect("reads");
            lists.extend(
                action
                    .expect("/A")
                    .get(b"Fields")
                    .and_then(Object::as_ref_id),
            );
            continue;
        }
        let Some(Object::Array(dest)) = link.get(b"Dest") else {
            panic!("{link:?}");
        };
        assert_eq!(dest[..1], [Object::Ref(ObjId::new(3, 0))]);
        assert_eq!((dest.len(), &dest[2]), (6, &Object::Null), "{n}");
    }
    let list = Object::Ref(*lists.first().expect("a list"));
    assert_eq!(lists.len(), 1, "one renamed list");
    let Some(Object::Array(names)) = deref(&doc, Some(&list)).expect("reads") else {
        panic!("{list:?}");
    };
    assert_eq!(names, vec![Object::Str(b"x_2".to_vec()); 1_000]);
}

/// 100 places lead to one value of 1,000 items: it is read once, whatever leads to it.
#[test]
fn shared_parts_are_read_once() {
    const MANY: usize = 100;
    const LONG: usize = 1_000;
    type Read = fn(&mut Document);
    let read: Read = |doc| {
        let pages = Pages::new(doc, &(1..=doc.page_count()).collect::<Vec<_>>());
        let source = fields::Source::read(doc, &pages, &BTreeSet::new()).expect("reads");
        assert!(!source.carried.is_empty());
    };
    let objects: Read = |doc| {
        let pages = Pages::new(doc, &[1]);
        fields::objects(doc, &pages).expect("reads");
    };
    let output: Read = |doc| drop(fields::Output::new(doc).expect("reads"));
    let each = |item: &dyn Fn(usize) -> String| (0..MANY).map(item).collect::<String>();
    // The objects from number 5.
    let refs = each(&|n| format!("{} 0 R ", n + 5));
    let zeros = "0 ".repeat(LONG);
    let keys: String = (0..LONG).map(|n| format!("/K{n} 0 ")).collect();
    let widget = "/Subtype /Widget /Rect [0 0 9 9]";
    let page = format!("<< {PAGE} /Annots [{refs}] >>");
    let plain = format!("<< {PAGE} >>");
    let list = format!("[{zeros}]");
    let one = "3 0 R";
    // The catalog, the pages, object 3, the shared object 4, the many, what reads them.
    let cases: Vec<(&str, String, String, String, String, String, Read)> = vec![
        (
            "/Kids of widgets outside the tree",
            "/AcroForm << >>".into(),
            one.into(),
            page.clone(),
            list.clone(),
            format!("<< {widget} /Kids 4 0 R >>"),
            read,
        ),
        (
            "/Parent of widgets outside the tree",
            String::new(),
            one.into(),
            page.clone(),
            format!("<< /T (x) {keys} >>"),
            format!("<< {widget} /Parent 4 0 R >>"),
            read,
        ),
        (
            "a field by many references",
            format!("/AcroForm << /Fields [{refs}] >>"),
            one.into(),
            plain.clone(),
            format!("<< /T (x) {keys} >>"),
            "4 0 R".into(),
            read,
        ),
        (
            "/Annots of many pages",
            "/AcroForm << /Fields [3 0 R] >>".into(),
            refs.clone(),
            format!("<< {widget} /T (x) >>"),
            format!("[3 0 R {zeros}]"),
            format!("<< {PAGE} /Annots 4 0 R >>"),
            read,
        ),
        (
            "/Annots of many pages with a direct widget",
            String::new(),
            refs.clone(),
            "null".into(),
            list.clone(),
            format!("<< {PAGE} /Annots 4 0 R >>"),
            |doc| {
                let pages = Pages::new(doc, &(1..=MANY).collect::<Vec<_>>());
                fields::objects(doc, &pages).expect("reads");
            },
        ),
        (
            "/Kids of the fields of direct widgets",
            String::new(),
            one.into(),
            format!(
                "<< {PAGE} /Annots [{}] >>",
                each(&|n| format!("<< {widget} /Parent {} 0 R >> ", n + 5))
            ),
            list.clone(),
            "<< /T (x) /Kids 4 0 R >>".into(),
            objects,
        ),
        (
            "a field of direct widgets by many references",
            String::new(),
            one.into(),
            format!(
                "<< {PAGE} /Annots [{}] >>",
                each(&|n| format!("<< {widget} /Parent {} 0 R >> ", n + 5))
            ),
            format!("<< /T (x) /Kids [{zeros}] >>"),
            "4 0 R".into(),
            objects,
        ),
        (
            "/Kids of the fields of the first input",
            format!("/AcroForm << /Fields [{refs}] >>"),
            one.into(),
            plain.clone(),
            list.clone(),
            "<< /Kids 4 0 R >>".into(),
            output,
        ),
        (
            "a field of the first input by many references",
            format!("/AcroForm << /Fields [{refs}] >>"),
            one.into(),
            plain.clone(),
            format!("<< /T (x) {keys} >>"),
            "4 0 R".into(),
            output,
        ),
        (
            "an action by many references",
            String::new(),
            one.into(),
            format!(
                "<< {PAGE} /Annots [{}] >>",
                each(&|n| format!("<< /Subtype /Link /A {} 0 R >> ", n + 5))
            ),
            format!("<< /S /GoTo /D [3 0 R /Fit] {keys} >>"),
            "4 0 R".into(),
            |doc| assert_eq!(settled(doc, &[1]).missing, 0),
        ),
        (
            "a bookmark after many",
            "/Outlines << /First 5 0 R >>".into(),
            one.into(),
            plain.clone(),
            format!("<< /Title (x) {keys} >>"),
            "<< /Title (y) /First 4 0 R /Next @ 0 R >>".into(),
            |doc| {
                let tree = outline::Tree::read(doc).expect("reads");
                assert_eq!((tree.items.len(), tree.broken), (MANY + 1, true));
            },
        ),
        (
            "/Count of bookmarks",
            "/Outlines << /First 5 0 R >>".into(),
            one.into(),
            plain.clone(),
            list.clone(),
            "<< /Title (y) /Count 4 0 R /Next @ 0 R >>".into(),
            |doc| {
                let tree = outline::Tree::read(doc).expect("reads");
                assert_eq!((tree.items.len(), tree.broken), (MANY, false));
            },
        ),
        (
            "a file under many keys",
            format!(
                "/Names << /EmbeddedFiles << /Names [{}] >> >>",
                each(&|n| format!("(k{n}) 4 0 R "))
            ),
            one.into(),
            plain.clone(),
            format!("<< /Type /Filespec /F (f) {keys} >>"),
            "null".into(),
            |doc| drop(files::Output::new(doc, &Used::default()).expect("reads")),
        ),
        (
            "/S and /St of label ranges",
            format!(
                "/PageLabels << /Nums [{}] >>",
                each(&|n| format!("{n} << /S 4 0 R /St 4 0 R >> "))
            ),
            "3 0 R ".repeat(MANY),
            plain.clone(),
            list,
            "null".into(),
            |doc| assert!(!labels::Labels::read(doc).broken),
        ),
    ];
    for (name, catalog, kids, third, shared, many, read) in cases {
        let count = if kids == one { 1 } else { MANY };
        let mut objs = tree(&catalog, &kids, count);
        objs.extend([third, shared]);
        objs.extend((0..MANY).map(|n| many.replace('@', &(n + 6).to_string())));
        let mut doc = pdf(&objs);
        names::steps::take();
        read(&mut doc);
        let steps = names::steps::take();
        // The items written in the file, each read a few times, against 100 times all.
        assert!(steps < 6 * LONG, "{name}: {steps}");
    }
}

/// What many places name by one string by reference stays one object under its new name: `/T` of
/// fields and the key of an attached file in go-to actions. A long `/DA` of the form is written
/// once too.
#[test]
fn renamed_strings_stay_one_object() {
    const MANY: u32 = 40;
    let long = "x".repeat(65_536);
    let refs: String = (0..MANY).map(|n| format!("{} 0 R ", n + 5)).collect();
    let form = |da: &str| format!("/AcroForm << /Fields [{refs}] /DA ({da}) >>");
    let texts = |doc: &Document, of: &[u8], within: Option<&[u8]>| {
        let mut out = BTreeSet::new();
        for n in 0..MANY {
            let at = Object::Ref(ObjId::new(n + 5, 0));
            let mut dict = names::dict(doc, Some(&at))
                .expect("reads")
                .expect("a dictionary");
            for key in within.iter().copied().chain(within.map(|_| &b"T"[..])) {
                dict = names::dict(doc, dict.get(key))
                    .expect("reads")
                    .expect("a dictionary");
            }
            out.insert(dict.get(of).and_then(Object::as_ref_id).expect("an object"));
        }
        assert_eq!(out.len(), 1);
        let at = out.first().map(|id| Object::Ref(*id));
        names::atom(doc, at.as_ref()).expect("reads")
    };

    let mut objs = tree(&form(&long), "3 0 R", 1);
    objs.push(format!("<< {PAGE} /Annots [{refs}] >>"));
    objs.push(format!("({long})"));
    objs.extend((0..MANY).map(|_| "<< /Subtype /Widget /FT /Tx /T 4 0 R >>".to_owned()));
    let mut doc = pdf(&objs);
    let mut first = objs.clone();
    first[0] = first[0].replace(&form(&long), &form("0 g"));
    let mut output = fields::Output::new(&pdf(&first)).expect("reads");
    let source =
        fields::Source::read(&doc, &Pages::new(&doc, &[1]), &BTreeSet::new()).expect("reads");
    let given = output.names(&doc, &source).expect("reads");
    let mut added = Added::default();
    output
        .settle(&mut doc, &source, &given, &mut added)
        .expect("writes");
    let new = Some(Object::Str(format!("{long}_2").into_bytes()));
    assert_eq!(texts(&doc, b"T", None), new);
    assert_eq!(
        texts(&doc, b"DA", None),
        Some(Object::Str(long.clone().into_bytes()))
    );

    let mut objs = tree("", "3 0 R", 1);
    objs.push(format!("<< {PAGE} /Annots [{refs}] >>"));
    objs.push(format!("({long})"));
    let link = "<< /Subtype /Link /A << /S /GoToE /T << /R /C /N 4 0 R >> >> >>";
    objs.extend((0..MANY).map(|_| link.to_owned()));
    let mut doc = pdf(&objs);
    let files = [(
        long.clone().into_bytes(),
        Some(format!("{long}_2").into_bytes()),
    )];
    settled_with(&mut doc, &[1], &files.into());
    assert_eq!(texts(&doc, b"N", Some(b"A")), new);
}

/// `/DR` with one dictionary under more categories than there are is refused: each would be
/// written with all its entries.
#[test]
fn categories_do_not_multiply() {
    let form = |many: usize| {
        let all: String = (0..many).map(|n| format!("/C{n} 5 0 R ")).collect();
        let mut objs = tree(
            &format!("/AcroForm << /Fields [4 0 R] /DR << {all} >> >>"),
            "3 0 R",
            1,
        );
        objs.push(format!("<< {PAGE} /Annots [4 0 R] >>"));
        objs.push("<< /Subtype /Widget /FT /Tx /T (x) >>".into());
        objs.push("<< /F 0 >>".into());
        fields::Output::new(&pdf(&objs)).map(drop)
    };
    form(8).expect("as many as there are");
    assert_eq!(
        form(9).expect_err("one more").kind,
        ifpdf_model::ErrorKind::Limit
    );
}

/// The repeats weigh by their items and strings; what stands once weighs nothing.
#[test]
fn copies_are_weighed() {
    let weigh = |objs: Vec<String>| {
        let doc = pdf(&objs);
        let numbers: Vec<usize> = (1..=doc.page_count()).collect();
        let source = fields::Source::read(&doc, &Pages::new(&doc, &numbers), &BTreeSet::new())
            .expect("reads");
        copies::weigh(&doc, &numbers, &source, 1_000_000)
    };
    let many = |n: usize, item: &str| vec![item; n].join(" ");
    let string = format!("/X ({})", "x".repeat(65_536));
    let keys: String = (0..1_000).map(|n| format!("/K{n} {n} ")).collect();
    let annot = |more: &str| format!("<< /Type /Annot /Subtype /Text /Rect [0 0 9 9] {more} >>");
    let repeated = |more: &str| {
        let mut objs = tree("", "3 0 R", 1);
        objs.push(format!("<< {PAGE} /Annots [{}] >>", many(30, "4 0 R")));
        objs.push(annot(more));
        objs
    };
    let mut page = tree("", &many(30, "3 0 R"), 30);
    page.push(format!("<< {PAGE} {keys} >>"));
    // Each page reaches the array of a direct annotation by an object of its own.
    let kids: String = (0..30).map(|n| format!("{} 0 R ", n + 4)).collect();
    let mut chains = tree("", &kids, 30);
    chains.push(format!("[{}]", annot(&string)));
    chains.extend((0..30).map(|n| format!("<< {PAGE} /Annots {} 0 R >>", n + 34)));
    chains.extend((0..30).map(|_| "3 0 R".to_owned()));
    let mut field = tree("/AcroForm << /Fields [5 0 R] >>", &many(30, "3 0 R"), 30);
    field.push(format!("<< {PAGE} /Annots [4 0 R] >>"));
    field.push("<< /Subtype /Widget /Rect [0 0 9 9] /Parent 5 0 R >>".into());
    field.push(format!("<< /FT /Tx /T (x) /Kids [4 0 R] {string} >>"));
    // Each copy of the page gives the field a name of its own.
    let mut title = tree("/AcroForm << /Fields [4 0 R] >>", &many(30, "3 0 R"), 30);
    title.push(format!("<< {PAGE} /Annots [4 0 R] >>"));
    title.push("<< /Subtype /Widget /Rect [0 0 9 9] /FT /Tx /T 5 0 R >>".into());
    title.push(format!("({})", "x".repeat(65_536)));
    for (name, objs) in [
        ("keys", repeated(&keys)),
        ("string", repeated(&string)),
        ("page", page),
        ("chains", chains),
        ("field", field),
        ("title", title),
    ] {
        let kind = weigh(objs).expect_err(name).kind;
        assert_eq!(kind, ifpdf_model::ErrorKind::Limit, "{name}");
    }
    let small: String = (0..1_200)
        .map(|n| annot(&format!("/X [{n} {}]", many(20, "0"))))
        .collect();
    let mut once = tree("", "3 0 R", 1);
    once.push(format!("<< {PAGE} /Annots [{small}] >>"));
    weigh(once).expect("nothing stands twice");
}

/// A page that the first input takes again has the bound of a later input, asked before the first
/// copy: the store has a bound of its own.
#[test]
fn copies_in_the_first_input_are_weighed() {
    let kids: String = (0..40).map(|n| format!("{} 0 R ", n + 5)).collect();
    let mut objs = tree(&format!("/AcroForm << /Fields [{kids}] >>"), "3 0 R", 1);
    objs.push(format!("<< {PAGE} /Annots [{kids}] >>"));
    objs.push(format!("({})", "x".repeat(65_536)));
    objs.extend((0..40).map(|_| "<< /Subtype /Widget /Rect [0 0 9 9] /FT /Tx /T 4 0 R >>".into()));
    let limits = ifpdf_model::Limits {
        file_bytes: 1_000_000,
        ..ifpdf_model::Limits::default()
    };
    let mut doc = limited(&objs, &limits);
    let rest = again::Rest::read(&doc, &[1], &[1]).expect("reads");
    let error = rest.copies(&mut doc, 1).err().expect("a bound");
    assert_eq!(error.kind, ifpdf_model::ErrorKind::Limit);
    let text = "the repeated annotations, pages and fields";
    assert!(error.message.starts_with(text), "{}", error.message);
}

/// The steps for the fields of a page taken again grow with the fields of the page, not with their
/// square.
#[test]
fn fields_taken_again_are_walked_once() {
    let steps = |fields: usize| {
        let refs: String = (0..fields).map(|n| format!("{} 0 R ", n + 4)).collect();
        let mut objs = tree(&format!("/AcroForm << /Fields [{refs}] >>"), "3 0 R", 1);
        objs.push(format!("<< {PAGE} /Annots [{refs}] >>"));
        let field = |n| format!("<< /Subtype /Widget /Rect [0 0 9 9] /FT /Tx /T (f{n}) >>");
        objs.extend((0..fields).map(field));
        let mut doc = pdf(&objs);
        let rest = again::Rest::read(&doc, &[1], &[1]).expect("reads");
        names::steps::take();
        rest.copies(&mut doc, 1).expect("copies");
        names::steps::take()
    };
    let (few, many) = (steps(500), steps(1_000));
    assert!(many < 3 * few, "{few} {many}");
}
