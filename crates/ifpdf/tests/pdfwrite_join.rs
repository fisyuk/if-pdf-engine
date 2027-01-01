//! `pdfwrite` with several inputs: the names, bookmarks, labels, form fields and attachments of
//! every input are in the output. The expected values come from the inputs by the small reader
//! below, not from numbers of the output.
mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{dir, open, raw_pdf, stream};
use ifpdf::GsEnv;
use ifpdf::gs::run;
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object};

/// `gs -q -sDEVICE=pdfwrite -o {d}/o.pdf …`: the output and stderr; the exit code is 0.
fn join(d: &Path, args: &[&str]) -> (Document, String) {
    let (code, err) = attempt(d, args);
    assert_eq!(code, 0, "{err}");
    (open(&std::fs::read(d.join("o.pdf")).expect("output")), err)
}

fn attempt(d: &Path, args: &[&str]) -> (i32, String) {
    let dir = d.to_str().expect("UTF-8 path");
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into(), "-o".into()];
    all.push(format!("{dir}/o.pdf").into());
    all.extend(args.iter().map(|a| match a.strip_suffix(".pdf") {
        Some(_) => OsString::from(format!("{dir}/{a}")),
        None => OsString::from(a),
    }));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    (code, String::from_utf8_lossy(&err).into_owned())
}

/// A file: object 1 is the catalog with `catalog`, 2 the page tree, from 3 the pages with their
/// keys, 9 the content; `more` by their numbers from 10.
fn file(catalog: &str, pages: &[&str], more: &[(usize, String)]) -> Vec<u8> {
    let last = more.iter().map(|(n, _)| *n).max().unwrap_or(9);
    let mut objs = vec!["null".to_owned(); last.max(9)];
    objs[0] = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let kids: String = (3..3 + pages.len()).map(|n| format!("{n} 0 R ")).collect();
    objs[1] = format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len());
    for (at, keys) in pages.iter().enumerate() {
        objs[2 + at] = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 9 0 R \
             /Resources << >> {keys} >>"
        );
    }
    objs[8] = stream("", "0 0 0 1 k 10 10 20 20 re f");
    for (n, body) in more {
        objs[n - 1].clone_from(body);
    }
    raw_pdf(&objs)
}

fn write(d: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(d.join(name), bytes).expect("synthetics");
}

fn link(x: u32, keys: &str) -> String {
    format!(
        "<< /Type /Annot /Subtype /Link /Border [0 0 0] /Rect [{x} 0 {} 9] {keys} >>",
        x + 9
    )
}

/// The value `object` is or refers to; nothing is `null`.
fn at(doc: &Document, object: Option<&Object>) -> Object {
    match object {
        Some(Object::Ref(id)) => match doc.get(*id).expect("reads").map(|p| p.body.clone()) {
            Some(Body::Object(value)) => value,
            Some(Body::Stream(s)) => Object::Dict(s.dict),
            None => Object::Null,
        },
        Some(value) => value.clone(),
        None => Object::Null,
    }
}

fn dict(doc: &Document, object: Option<&Object>) -> Dict {
    match at(doc, object) {
        Object::Dict(d) => d,
        other => panic!("no dictionary: {other:?}"),
    }
}

fn items(doc: &Document, object: Option<&Object>) -> Vec<Object> {
    match at(doc, object) {
        Object::Array(items) => items,
        Object::Null => Vec::new(),
        other => panic!("no array: {other:?}"),
    }
}

/// The page number of the explicit destination `dest`.
fn page_of(doc: &Document, dest: &Object) -> Option<usize> {
    let first = items(doc, Some(dest)).first()?.as_ref_id()?;
    (1..=doc.page_count()).find(|n| page(doc, *n).1 == first)
}

fn page(doc: &Document, n: usize) -> (Dict, ObjId) {
    let (dict, id, _) = doc.page_dict(n).expect("page").expect("reads");
    (dict, id.expect("a page object"))
}

fn annots(doc: &Document, n: usize) -> Vec<Dict> {
    let list = items(doc, page(doc, n).0.get(b"Annots"));
    list.iter().map(|a| dict(doc, Some(a))).collect()
}

/// A string by a search along `/Limits` in the tree `kind` of `/Names`, as a reader does.
fn lookup(doc: &Document, kind: &[u8], key: &[u8]) -> Option<Object> {
    let names = at(doc, doc.catalog().get(b"Names"));
    let mut node = dict(doc, Some(names.as_dict()?.get(kind)?));
    assert!(!node.contains_key(b"Limits"), "/Limits in the root");
    loop {
        let pairs = items(doc, node.get(b"Names"));
        if !pairs.is_empty() {
            let keys: Vec<&Object> = pairs.iter().step_by(2).collect();
            let text = |o: &Object| match o {
                Object::Str(s) => s.clone(),
                other => panic!("key {other:?}"),
            };
            let place = keys
                .binary_search_by(|k| text(k).as_slice().cmp(key))
                .ok()?;
            return pairs.get(2 * place + 1).cloned();
        }
        node = items(doc, node.get(b"Kids"))
            .iter()
            .map(|kid| dict(doc, Some(kid)))
            .find(|kid| match items(doc, kid.get(b"Limits")).as_slice() {
                [Object::Str(low), Object::Str(high)] => {
                    low.as_slice() <= key && key <= high.as_slice()
                }
                other => panic!("/Limits {other:?}"),
            })?;
    }
}

fn dest_name(doc: &Document, name: &[u8]) -> Option<Object> {
    match at(doc, doc.catalog().get(b"Dests")) {
        Object::Dict(d) => d.get(name).cloned(),
        _ => None,
    }
}

/// D3: equal names in two inputs, a dead name of the first, other forms of destinations.
#[test]
fn names_lead_into_their_own_file() {
    let d = dir("pw-join-names");
    let many: String = (0..150)
        .map(|n| format!("(m{n:03}) [4 0 R /Fit] "))
        .collect();
    let tree = |more: &str| format!("<< /Names [{more} (same) [3 0 R /Fit]] >>");
    let first = file(
        "/Names << /Dests 20 0 R >> /Dests << /both [3 0 R /Fit] >>",
        &["/Annots [10 0 R 11 0 R]", ""],
        &[
            (10, link(0, "/Dest (zz)")),
            (11, link(10, "/Dest (same)")),
            (20, tree("")),
        ],
    );
    let second = file(
        "/Names << /Dests 20 0 R >> /Dests << /both << /D [4 0 R /XYZ 1 2 3] >> /own 21 0 R >>",
        &[
            "/Annots [10 0 R 11 0 R 12 0 R 13 0 R 14 0 R 15 0 R 16 0 R] /PieceInfo << /Dest (x) >>",
            "",
        ],
        &[
            (10, link(0, "/Dest (same)")),
            (11, link(10, "/Dest /both")),
            (12, link(20, "/Xa << /S /GoTo /D (zz) >>")),
            (13, link(30, "/Dest 22 0 R")),
            (14, link(40, "/Dest [1 /Fit]")),
            (15, link(50, "/A << /S /GoToR /F (r.pdf) /D [1 /Fit] >>")),
            (16, link(60, "/A 23 0 R")),
            (
                20,
                tree(&format!("{many} (n1) [3 0 R /Fit] (zz) [4 0 R /Fit]")),
            ),
            (21, "[4 0 R /Fit]".into()),
            (22, "(n1)".into()),
            (23, "<< /S /GoTo /D (nowhere) >>".into()),
        ],
    );
    write(&d, "a.pdf", &first);
    write(&d, "b.pdf", &second);
    let (o, err) = join(&d, &["a.pdf", "b.pdf"]);
    let links = annots(&o, 3);
    let to = |value: Option<&Object>| page_of(&o, value.expect("a destination"));
    assert_eq!(to(links[0].get(b"Dest")), Some(3));
    assert_eq!(to(links[1].get(b"Dest")), Some(4));
    assert_eq!(to(dict(&o, links[2].get(b"Xa")).get(b"D")), Some(4));
    assert_eq!(to(links[3].get(b"Dest")), Some(3));
    assert_eq!(
        to(links[4].get(b"Dest")),
        Some(4),
        "page 1 from 0 of file 2"
    );
    let remote = dict(&o, links[5].get(b"A"));
    assert_eq!(
        items(&o, remote.get(b"D"))[0],
        Object::Int(1),
        "a remote page"
    );
    assert!(!links[6].contains_key(b"A"), "{:?}", links[6]);
    let own = dict(&o, page(&o, 3).0.get(b"PieceInfo"));
    assert_eq!(own.get(b"Dest"), Some(&Object::Str(b"x".to_vec())));
    // The first owner keeps the name; a name used in vain by file 1 is not defined by file 2.
    assert_eq!(
        page_of(&o, &lookup(&o, b"Dests", b"same").expect("same")),
        Some(1)
    );
    assert_eq!(page_of(&o, &dest_name(&o, b"both").expect("both")), Some(1));
    assert_eq!(
        annots(&o, 1)[0].get(b"Dest"),
        Some(&Object::Str(b"zz".to_vec()))
    );
    assert_eq!(lookup(&o, b"Dests", b"zz"), None);
    assert_eq!(page_of(&o, &dest_name(&o, b"own").expect("own")), Some(4));
    for n in 0..150 {
        let key = format!("m{n:03}");
        let found = lookup(&o, b"Dests", key.as_bytes()).expect("found by /Limits");
        assert_eq!(page_of(&o, &found), Some(4), "{key}");
    }
    assert!(
        err.contains("Warning: pdfwrite.join_names: ") && err.contains(": 3\n"),
        "{err}"
    );
    assert!(err.contains("Warning: pdf.gs_repair: "), "{err}");
    assert!(
        err.contains("pdfwrite.named_dest") && err.contains("links: 1\n"),
        "{err}"
    );
    // A page written directly in `/Kids`: its links and its direct widget are of its file too.
    let direct = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> \
         /Names << /Dests << /Names [(same) [3 0 R /Fit]] >> >> >>"
            .into(),
        format!(
            "<< /Type /Pages /Count 2 /Kids [<< /Type /Page /Parent 2 0 R \
             /MediaBox [0 0 100 100] /Resources << >> /Annots [{} {} {}] >> 3 0 R] >>",
            link(0, "/A << /S /GoTo /D (same) >>"),
            link(10, "/Dest (same)"),
            widget(20, "/Parent 4 0 R"),
        ),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> >>".into(),
        "<< /FT /Tx /T (f) /Kids [] >>".into(),
    ]);
    write(&d, "c.pdf", &direct);
    let (o, err) = join(&d, &["a.pdf", "c.pdf"]);
    let links = annots(&o, 3);
    let action = dict(&o, links[0].get(b"A"));
    for dest in [action.get(b"D"), links[1].get(b"Dest")] {
        assert_eq!(page_of(&o, dest.expect("a destination")), Some(4));
    }
    let shown = widgets(&o, 3);
    let (name, id) = &fields(&o)[0];
    let kids = items(&o, dict(&o, Some(&Object::Ref(*id))).get(b"Kids"));
    assert_eq!((shown.len(), name.as_str()), (1, "f"));
    assert_eq!(kids, [Object::Ref(shown[0])]);
    assert!(err.contains("direct dictionary in /Kids"), "{err}");
    assert!(!err.contains("transfer.widget_dropped"), "{err}");
}

/// The outline as (depth, title, page or none, shown): every link of the chain in both directions
/// and `/Count` by Table 151 are checked on the way.
fn outline(doc: &Document) -> Vec<(usize, String, Option<usize>, bool)> {
    fn level(
        doc: &Document,
        parent: ObjId,
        depth: usize,
        shown: bool,
        out: &mut Vec<(usize, String, Option<usize>, bool)>,
    ) -> usize {
        let holder = dict(doc, Some(&Object::Ref(parent)));
        let (mut prev, mut next) = (None, holder.get(b"First").and_then(Object::as_ref_id));
        let mut visible = 0;
        while let Some(id) = next {
            let item = dict(doc, Some(&Object::Ref(id)));
            let to = |key: &[u8]| item.get(key).and_then(Object::as_ref_id);
            assert_eq!(to(b"Parent"), Some(parent));
            assert_eq!(to(b"Prev"), prev);
            let Some(Object::Str(title)) = item.get(b"Title") else {
                panic!("{item:?}");
            };
            let page = item.get(b"Dest").and_then(|dest| page_of(doc, dest));
            let title = String::from_utf8_lossy(title).into_owned();
            out.push((depth, title, page, shown));
            let count = item.get(b"Count").and_then(Object::as_int);
            let below = level(doc, id, depth + 1, shown && count > Some(0), out);
            assert_eq!(count.map_or(0, i64::unsigned_abs), below as u64, "{item:?}");
            visible += 1 + if count > Some(0) { below } else { 0 };
            (prev, next) = (Some(id), to(b"Next"));
        }
        assert_eq!(holder.get(b"Last").and_then(Object::as_ref_id), prev);
        visible
    }
    let Some(root) = doc.catalog().get(b"Outlines").and_then(Object::as_ref_id) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let visible = level(doc, root, 0, true, &mut out);
    let count = dict(doc, Some(&Object::Ref(root)))
        .get(b"Count")
        .and_then(Object::as_int);
    assert_eq!(count.unwrap_or(0), visible as i64);
    out
}

/// D4: the items of both files in order, an item to a page left out keeps title and children.
#[test]
fn outlines_follow_one_another() {
    let d = dir("pw-join-outline");
    let first = file(
        "/Outlines 10 0 R",
        &[""],
        &[
            (10, "<< /First 11 0 R /Last 13 0 R /Count 3 >>".into()),
            (
                11,
                "<< /Title (a) /Parent 10 0 R /Next 13 0 R /First 12 0 R /Last 12 0 R /Count 1 >>"
                    .into(),
            ),
            (
                12,
                "<< /Title (a.a) /Parent 11 0 R /Dest [3 0 R /Fit] >>".into(),
            ),
            (
                13,
                "<< /Title (b) /Parent 10 0 R /Prev 11 0 R /First 14 0 R /Last 14 0 R /Count -1 >>"
                    .into(),
            ),
            (14, "<< /Title (b.a) /Parent 13 0 R >>".into()),
        ],
    );
    let second = file(
        "/Outlines << /First 11 0 R /Last 15 0 R >>",
        &["", "", ""],
        &[
            (11, "<< /Title (c) /Next 15 0 R /First 12 0 R /Last 14 0 R /Count 3 /Dest [5 0 R /Fit] >>".into()),
            (12, "<< /Title (c.a) /Parent 11 0 R /Next 14 0 R /First 13 0 R /Last 13 0 R /Count 9 >>".into()),
            (13, "<< /Title (c.a.a) /Parent 12 0 R /Dest [4 0 R /Fit] >>".into()),
            (14, "<< /Title (c.b) /Parent 11 0 R /SE 2 0 R >>".into()),
            (15, "<< /Title (d) /First 16 0 R /Last 16 0 R /Dest [3 0 R /Fit] >>".into()),
            (16, "<< /Title (d.a) /Parent 15 0 R >>".into()),
        ],
    );
    write(&d, "a.pdf", &first);
    write(&d, "b.pdf", &second);
    let one = [
        (0, "a", None, true),
        (1, "a.a", Some(1), true),
        (0, "b", None, true),
        (1, "b.a", None, false),
    ];
    let two = |base: usize| {
        [
            (0, "c", None, true),
            (1, "c.a", None, true),
            (2, "c.a.a", Some(base + 2), true),
            (1, "c.b", None, true),
            (0, "d", Some(base + 1), true),
            (1, "d.a", None, false),
        ]
    };
    let own = |items: &[(usize, &str, Option<usize>, bool)]| -> Vec<_> {
        items
            .iter()
            .map(|(n, t, p, s)| (*n, (*t).to_owned(), *p, *s))
            .collect()
    };
    let (o, _) = join(&d, &["a.pdf", "-sPageList=1,2", "b.pdf"]);
    assert_eq!(outline(&o), own(&[&one[..], &two(1)[..]].concat()));
    // No outline in the first input; twice the same file after it.
    write(&d, "plain.pdf", &file("", &[""], &[]));
    let (o, _) = join(&d, &["plain.pdf", "-sPageList=1,2", "b.pdf", "b.pdf"]);
    assert_eq!(outline(&o), own(&[&two(1)[..], &two(3)[..]].concat()));
}

/// The label of each page as a reader shows it: style, prefix, number.
fn labels(doc: &Document) -> Option<Vec<(String, String, i64)>> {
    let root = doc
        .catalog()
        .get(b"PageLabels")
        .map(|v| dict(doc, Some(v)))?;
    let nums = items(doc, root.get(b"Nums"));
    assert_eq!(nums.first(), Some(&Object::Int(0)), "index 0 is required");
    let mut out = Vec::new();
    for page in 0..doc.page_count() as i64 {
        let range = nums
            .chunks(2)
            .rfind(|r| r[0].as_int().expect("index") <= page)
            .expect("range");
        let range = (
            range[0].as_int().expect("index"),
            dict(doc, Some(&range[1])),
        );
        let style = range
            .1
            .get(b"S")
            .and_then(Object::as_name)
            .unwrap_or_default();
        let prefix = match range.1.get(b"P") {
            Some(Object::Str(p)) => String::from_utf8_lossy(p).into_owned(),
            _ => String::new(),
        };
        let start = range.1.get(b"St").and_then(Object::as_int).unwrap_or(1);
        let number = if style.is_empty() {
            0
        } else {
            start + page - range.0
        };
        out.push((String::from_utf8_lossy(style).into_owned(), prefix, number));
    }
    Some(out)
}

/// D5: each output page shows the label of its source page.
#[test]
fn labels_stay_with_their_pages() {
    let d = dir("pw-join-labels");
    let a = file(
        "/PageLabels << /Nums [0 << /S /r >> 2 << /S /D /St 5 /P (A-) >>] >>",
        &["", "", "", ""],
        &[],
    );
    let b = file(
        "/PageLabels << /Kids [10 0 R] >>",
        &["", "", ""],
        &[(
            10,
            "<< /Limits [0 1] /Nums [0 << /P (cover) >> 1 << /S /A >>] >>".into(),
        )],
    );
    write(&d, "a.pdf", &a);
    write(&d, "b.pdf", &b);
    write(&d, "plain.pdf", &file("", &["", ""], &[]));
    let of_a = labels(&open(&a)).expect("labels");
    let of_b = [("", "cover", 0), ("A", "", 1), ("A", "", 2)]
        .map(|(s, p, n)| (s.to_owned(), p.to_owned(), n))
        .to_vec();
    let count = |n: i64| ("D".to_owned(), String::new(), n);
    let (o, err) = join(&d, &["-sPageList=2-4", "a.pdf", "-sPageList=1,3", "b.pdf"]);
    let picked = [&of_a[1..], &of_b[..1], &of_b[2..]].concat();
    assert_eq!(labels(&o), Some(picked));
    assert!(!err.contains("edit.page_labels"), "{err}");
    let (o, _) = join(&d, &["a.pdf", "plain.pdf"]);
    assert_eq!(
        labels(&o),
        Some([&of_a[..], &[count(1), count(2)]].concat())
    );
    let (o, _) = join(&d, &["plain.pdf", "b.pdf"]);
    assert_eq!(
        labels(&o),
        Some([&[count(1), count(2)], &of_b[..]].concat())
    );
    let (o, _) = join(&d, &["plain.pdf", "plain.pdf"]);
    assert_eq!(labels(&o), None);
    // D13: a tree of the first input that does not read (nested too deep) counts as none.
    let deep = format!("<< /Nums {}{} >>", "[".repeat(5_000), "]".repeat(5_000));
    let deep = file("/PageLabels 10 0 R", &["", "", ""], &[(10, deep)]);
    write(&d, "deep.pdf", &deep);
    for args in [
        &["-sPageList=1,2", "deep.pdf"][..],
        &["deep.pdf", "plain.pdf"],
    ] {
        let (o, err) = join(&d, args);
        assert_eq!(labels(&o), None, "{args:?}");
        assert_eq!(err.matches("Warning: pdfwrite.tree: ").count(), 1, "{err}");
    }
    // A file a page.
    let dir = d.to_str().expect("UTF-8 path");
    let args = ["-q", "-sDEVICE=pdfwrite", "-o"]
        .map(OsString::from)
        .into_iter();
    let args: Vec<OsString> = args
        .chain([
            format!("{dir}/p%d.pdf").into(),
            format!("{dir}/a.pdf").into(),
        ])
        .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let env = GsEnv::default();
    let code = run(&args, &env, &mut std::io::empty(), &mut out, &mut err);
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
    for (at, label) in of_a.iter().enumerate() {
        let one = std::fs::read(d.join(format!("p{}.pdf", at + 1))).expect("a page");
        assert_eq!(labels(&open(&one)), Some(vec![label.clone()]));
    }
}

/// The fields of the form by their full names; `/Kids` and `/Parent` agree on the way.
fn fields(doc: &Document) -> Vec<(String, ObjId)> {
    let mut out = Vec::new();
    let form = dict(doc, doc.catalog().get(b"AcroForm"));
    let mut stack: Vec<(String, Option<ObjId>, Object)> = items(doc, form.get(b"Fields"))
        .into_iter()
        .rev()
        .map(|f| (String::new(), None, f))
        .collect();
    while let Some((above, parent, node)) = stack.pop() {
        let id = node.as_ref_id().expect("a field object");
        let node = dict(doc, Some(&node));
        assert_eq!(node.get(b"Parent").and_then(Object::as_ref_id), parent);
        let name = match node.get(b"T") {
            Some(Object::Str(t)) if above.is_empty() => ifpdf_model::text(t),
            Some(Object::Str(t)) => format!("{above}.{}", ifpdf_model::text(t)),
            _ => above.clone(),
        };
        if node.contains_key(b"T") {
            out.push((name.clone(), id));
        }
        let kids = items(doc, node.get(b"Kids")).into_iter().rev();
        stack.extend(kids.map(|kid| (name.clone(), Some(id), kid)));
    }
    out
}

/// The numbers of the widgets of page `n`.
fn widgets(doc: &Document, n: usize) -> Vec<ObjId> {
    items(doc, page(doc, n).0.get(b"Annots"))
        .iter()
        .filter(|a| dict(doc, Some(a)).get(b"Subtype").and_then(Object::as_name) == Some(b"Widget"))
        .filter_map(Object::as_ref_id)
        .collect()
}

fn widget(x: u32, keys: &str) -> String {
    format!(
        "<< /Type /Annot /Subtype /Widget /F 4 /Rect [{x} 0 {} 9] {keys} >>",
        x + 9
    )
}

/// D6: one file three times; strings and references of a file lead to its own fields.
#[test]
fn fields_of_each_file_stay_apart() {
    let d = dir("pw-join-fields");
    let one = file(
        "/AcroForm << /Fields [10 0 R 11 0 R 13 0 R 16 0 R] /DA (/Helv 9 Tf 0 g) \
         /DR << /Font << /Helv 17 0 R >> >> >>",
        &["/Annots [10 0 R 14 0 R 12 0 R 13 0 R 15 0 R 16 0 R]"],
        &[
            (10, widget(0, "/FT /Tx /T (x) /V (one) /P 3 0 R")),
            (11, "<< /FT /Tx /T <FEFF0061> /Kids [12 0 R] >>".into()),
            (12, widget(10, "/Parent 11 0 R")),
            (13, widget(20, "/FT /Tx /T (x_2)")),
            (14, link(30, "/A << /S /Hide /T (x) >>")),
            (15, link(40, "/A << /S /ResetForm /Fields [10 0 R] >>")),
            (
                16,
                widget(
                    50,
                    "/FT /Sig /T (s) /Lock << /Type /SigFieldLock /Action /Include \
                     /Fields [(x) <FEFF0061>] >>",
                ),
            ),
            (
                17,
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            ),
        ],
    );
    write(&d, "a.pdf", &one);
    let (o, err) = join(&d, &["a.pdf", "a.pdf", "a.pdf"]);
    let all = fields(&o);
    let by_name: std::collections::BTreeMap<_, _> = all.iter().cloned().collect();
    assert_eq!((all.len(), by_name.len()), (12, 12), "{all:?}");
    for name in ["x", "a", "x_2", "s", "a_2", "a_3", "x_2_2"] {
        assert!(by_name.contains_key(name), "{name}: {all:?}");
    }
    let form = dict(&o, o.catalog().get(b"AcroForm"));
    let fonts = dict(&o, dict(&o, form.get(b"DR")).get(b"Font"));
    assert_eq!(fonts.len(), 1, "{fonts:?}");
    for n in 1..=3 {
        let shown = widgets(&o, n);
        assert_eq!(shown.len(), 4);
        for id in &shown[..1] {
            let own = dict(&o, Some(&Object::Ref(*id)));
            let page_of_widget = own.get(b"P").and_then(Object::as_ref_id);
            assert_eq!(page_of_widget, Some(page(&o, n).1));
        }
        // The field of a string: the node itself or its first widget is on this page.
        let here = |name: &Object| {
            let Object::Str(name) = name else {
                panic!("{name:?}");
            };
            let id = by_name[&ifpdf_model::text(name)];
            let node = dict(&o, Some(&Object::Ref(id)));
            let kid = items(&o, node.get(b"Kids"))
                .first()
                .and_then(Object::as_ref_id);
            shown.iter().position(|w| *w == kid.unwrap_or(id))
        };
        let on_page = annots(&o, n);
        let hide = dict(&o, on_page[1].get(b"A"));
        assert_eq!(here(hide.get(b"T").expect("/T")), Some(0));
        let reset = items(&o, dict(&o, on_page[4].get(b"A")).get(b"Fields"));
        assert_eq!(reset[0].as_ref_id(), Some(shown[0]));
        let lock = items(&o, dict(&o, on_page[5].get(b"Lock")).get(b"Fields"));
        assert_eq!((here(&lock[0]), here(&lock[1])), (Some(0), Some(1)));
    }
    assert_eq!(err.matches("Warning: pdfwrite.join_fields: ").count(), 2);
    assert!(err.contains(": 4, the first "), "{err}");
}

/// D6: a widget is one with its `/Subtype` by reference too: each field is the widget of the page.
#[test]
fn widgets_by_a_subtype_reference_stay_fields() {
    let d = dir("pw-join-subtype");
    let named = |x, keys| widget(x, keys).replace("/Subtype /Widget", "/Subtype 11 0 R");
    let direct = named(20, "/Parent 12 0 R");
    let one = file(
        "/AcroForm << /Fields [10 0 R 12 0 R] >>",
        &[&format!("/Annots [10 0 R {direct}]")],
        &[
            (10, named(0, "/FT /Tx /T (x)")),
            (11, "/Widget".into()),
            (12, "<< /FT /Tx /T (y) /Kids [] >>".into()),
        ],
    );
    write(&d, "one.pdf", &one);
    write(&d, "plain.pdf", &file("", &[""], &[]));
    let (o, _) = join(&d, &["plain.pdf", "one.pdf"]);
    let all = fields(&o);
    let names: Vec<_> = all.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["x", "y"]);
    let kids = items(&o, dict(&o, Some(&Object::Ref(all[1].1))).get(b"Kids"));
    let of_fields = [vec![Object::Ref(all[0].1)], kids].concat();
    let shown = widgets(&o, 2).into_iter().map(Object::Ref);
    assert_eq!(shown.collect::<Vec<_>>(), of_fields);
}

/// D6: a name that an action or a lock of a file uses without having it (two of the
/// first, one of the second with a form, one of the third without) must not find a field of a later file.
#[test]
fn dead_field_names_stay_dead() {
    let d = dir("pw-join-dead-fields");
    let lock = "/FT /Sig /T (s) /Lock << /Type /SigFieldLock /Action /Include /Fields 12 0 R >>";
    let first = file(
        "/AcroForm << /Fields [10 0 R] >>",
        &["/Annots [10 0 R 11 0 R]"],
        &[
            (10, widget(0, lock)),
            (11, link(20, "/A << /S /Hide /T (hidden.n) >>")),
            (12, "[(locked)]".into()),
        ],
    );
    write(&d, "first.pdf", &first);
    let reset = |name: &str| link(0, &format!("/A << /S /ResetForm /Fields [({name})] >>"));
    let second = file(
        "/AcroForm << /Fields [10 0 R] >>",
        &["/Annots [10 0 R 11 0 R]"],
        &[(10, widget(0, "/FT /Tx /T (k)")), (11, reset("m"))],
    );
    write(&d, "second.pdf", &second);
    let third = file("", &["/Annots [10 0 R]"], &[(10, reset("q"))]);
    write(&d, "third.pdf", &third);
    let names = ["hidden", "locked", "m", "q", "free"];
    let list: String = (10..15).map(|n| format!("{n} 0 R ")).collect();
    let nodes: Vec<(usize, String)> = (names.iter().enumerate())
        .map(|(at, name)| (10 + at, widget(20, &format!("/FT /Tx /T ({name})"))))
        .collect();
    let last = file(
        &format!("/AcroForm << /Fields [{list}] >>"),
        &[&format!("/Annots [{list}]")],
        &nodes,
    );
    write(&d, "last.pdf", &last);
    let (o, _) = join(&d, &["first.pdf", "second.pdf", "third.pdf", "last.pdf"]);
    let all: Vec<String> = fields(&o).into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        all,
        ["s", "k", "hidden_2", "locked_2", "m_2", "q_2", "free"]
    );
}

/// A value of a field: its own, inherited, of the form (Table 224, §12.7.4.1).
fn inherited(doc: &Document, id: ObjId, key: &[u8]) -> Object {
    let mut node = dict(doc, Some(&Object::Ref(id)));
    loop {
        if let Some(value) = node.get(key) {
            return value.clone();
        }
        if !node.contains_key(b"Parent") {
            break;
        }
        node = dict(doc, node.get(b"Parent"));
    }
    at(doc, dict(doc, doc.catalog().get(b"AcroForm")).get(key))
}

/// `/BaseFont` of the font that a `/DA` names.
fn font_of(doc: &Document, da: &Object) -> String {
    let Object::Str(da) = da else {
        panic!("/DA {da:?}");
    };
    let da = String::from_utf8_lossy(da).into_owned();
    let name = da.split_whitespace().next().expect("font").to_owned();
    let form = dict(doc, doc.catalog().get(b"AcroForm"));
    let fonts = dict(doc, dict(doc, form.get(b"DR")).get(b"Font"));
    let font = dict(doc, fonts.get(name.trim_start_matches('/').as_bytes()));
    String::from_utf8_lossy(
        font.get(b"BaseFont")
            .and_then(Object::as_name)
            .expect("name"),
    )
    .into_owned()
}

/// D7: defaults, fonts, calculation order and flags of two forms.
#[test]
fn form_dictionaries_become_one() {
    let d = dir("pw-join-form");
    let input = |form: &str, font: &str| {
        file(
            &format!("/AcroForm << /Fields [10 0 R] /DR << /Font << /Helv 12 0 R >> >> {form} >>"),
            &["/Annots [10 0 R 11 0 R]"],
            &[
                (10, widget(0, "/FT /Tx /T (x)")),
                (
                    11,
                    "<< /Type /Annot /Subtype /FreeText /Rect [0 0 9 9] /Contents (t) \
                     /DA (/Helv 8 Tf 0 g) >>"
                        .into(),
                ),
                (
                    12,
                    format!("<< /Type /Font /Subtype /Type1 /BaseFont /{font} >>"),
                ),
            ],
        )
    };
    let a = input(
        "/DA (/Helv 9 Tf 0 g) /CO [10 0 R] /SigFlags 1 /XFA (x)",
        "Helvetica",
    );
    let b = input(
        "/DA (/Helv 12 Tf 1 g) /Q 2 /CO [10 0 R] /SigFlags 2 /NeedAppearances true",
        "Courier",
    );
    write(&d, "a.pdf", &a);
    write(&d, "b.pdf", &b);
    let (o, err) = join(&d, &["a.pdf", "b.pdf"]);
    for (n, font, q) in [(1, "Helvetica", 0), (2, "Courier", 2)] {
        let field = widgets(&o, n)[0];
        assert_eq!(font_of(&o, &inherited(&o, field, b"DA")), font);
        assert_eq!(inherited(&o, field, b"Q").as_int().unwrap_or(0), q);
        assert_eq!(font_of(&o, annots(&o, n)[1].get(b"DA").expect("/DA")), font);
    }
    let form = dict(&o, o.catalog().get(b"AcroForm"));
    let order = items(&o, form.get(b"CO"));
    let order: Vec<_> = order.iter().filter_map(Object::as_ref_id).collect();
    assert_eq!(order, [widgets(&o, 1)[0], widgets(&o, 2)[0]]);
    assert_eq!(form.get(b"SigFlags"), Some(&Object::Int(3)));
    assert_eq!(form.get(b"NeedAppearances"), Some(&Object::Bool(true)));
    assert!(!form.contains_key(b"XFA"));
    assert!(err.contains("Warning: pdfwrite.join_form: "), "{err}");
}

/// D6: copies of a page, a widget of a page left out, one widget at three places.
#[test]
fn widgets_follow_the_copies_of_their_pages() {
    let d = dir("pw-join-copies");
    write(&d, "plain.pdf", &file("", &["", "", ""], &[]));
    let spread = file(
        "/AcroForm << /Fields [10 0 R] >>",
        &["", "/Annots [11 0 R]", "/Annots [12 0 R]"],
        &[
            (10, "<< /FT /Tx /T (f) /Kids [11 0 R 12 0 R] >>".into()),
            (11, widget(0, "/Parent 10 0 R")),
            (12, widget(0, "/Parent 10 0 R")),
        ],
    );
    write(&d, "b.pdf", &spread);
    let (o, _) = join(
        &d,
        &["-sPageList=1", "plain.pdf", "-sPageList=3,5-", "b.pdf"],
    );
    assert_eq!(o.page_count(), 3);
    let all = fields(&o);
    let names: Vec<&str> = all.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["f", "f_2"]);
    for (at, (_, id)) in all.iter().enumerate() {
        let kids = items(&o, dict(&o, Some(&Object::Ref(*id))).get(b"Kids"));
        let kids: Vec<_> = kids.iter().filter_map(Object::as_ref_id).collect();
        assert_eq!(kids, widgets(&o, at + 2));
    }
    let one = file(
        "/AcroForm << /Fields [10 0 R] >>",
        &["/Annots [10 0 R 11 0 R 10 0 R]", "/Annots [10 0 R]"],
        &[(10, widget(0, "/FT /Tx /T (f)")), (11, link(20, ""))],
    );
    write(&d, "c.pdf", &one);
    let (o, _) = join(&d, &["plain.pdf", "c.pdf"]);
    let id = fields(&o)[0].1;
    assert_eq!(fields(&o).len(), 1);
    let raw = items(&o, page(&o, 4).0.get(b"Annots"));
    let raw: Vec<_> = raw.iter().filter_map(Object::as_ref_id).collect();
    assert_eq!((raw.len(), raw[0], raw[2]), (3, id, id));
    assert_eq!(widgets(&o, 5), [id]);
    let shown = dict(&o, Some(&Object::Ref(id)));
    assert!(
        shown
            .get(b"P")
            .is_none_or(|p| p.as_ref_id() == Some(page(&o, 4).1))
    );
    // A widget written directly in `/Annots` is an object that its field names.
    let direct = file(
        "/AcroForm << /Fields [10 0 R] >>",
        &[&format!("/Annots [{}]", widget(0, "/Parent 10 0 R"))],
        &[
            (10, "<< /FT /Tx /T (f) /Kids 11 0 R >>".into()),
            (11, "[]".into()),
        ],
    );
    write(&d, "d.pdf", &direct);
    let (o, _) = join(&d, &["plain.pdf", "d.pdf"]);
    let field = dict(&o, Some(&Object::Ref(fields(&o)[0].1)));
    let kids = items(&o, field.get(b"Kids"));
    assert_eq!(
        (kids.len(), kids[0].as_ref_id()),
        (1, Some(widgets(&o, 4)[0]))
    );
}

/// D9: what a later input was refused for.
#[test]
fn external_streams_xfa_and_null_annotations_join() {
    let d = dir("pw-join-refused");
    write(&d, "plain.pdf", &file("", &[""], &[]));
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /F (absent.bin) /Length 0";
    let external = file(
        "",
        &["/X 10 0 R"],
        &[(10, format!("<< {form} >>\nstream\n\nendstream"))],
    );
    write(&d, "ext.pdf", &external);
    let (o, _) = join(&d, &["plain.pdf", "ext.pdf"]);
    let source = open(&external);
    assert_eq!(
        dict(&o, page(&o, 2).0.get(b"X")),
        dict(&source, page(&source, 1).0.get(b"X"))
    );
    let needs = file(
        "/NeedsRendering true /AcroForm << /Fields [10 0 R] /XFA (x) >>",
        &["/Annots [null 10 0 R 99 0 R 11 0 R]"],
        &[
            (10, widget(0, "/FT /Tx /T (f)")),
            (11, link(20, "/Dest [3 0 R /Fit]")),
        ],
    );
    write(&d, "needs.pdf", &needs);
    let (o, err) = join(&d, &["plain.pdf", "needs.pdf"]);
    let shown = annots(&o, 2);
    assert_eq!(shown.len(), 2);
    assert_eq!(page_of(&o, shown[1].get(b"Dest").expect("/Dest")), Some(2));
    assert!(
        err.contains("Warning: pdf.gs_repair: ") && err.contains("Warning: pdfwrite.join_form: "),
        "{err}"
    );
    let (o, err) = join(&d, &["needs.pdf", "plain.pdf"]);
    assert!(!o.catalog().contains_key(b"NeedsRendering"));
    let form = dict(&o, o.catalog().get(b"AcroForm"));
    assert!(!form.contains_key(b"XFA") && form.contains_key(b"Fields"));
    assert!(err.contains("Warning: pdfwrite.join_form: "), "{err}");
}

/// A stream of a later input that names an external file is not read by the first input's folder,
/// however it names it; its own folder has no such file. Inputs of one folder are read, but none
/// with `-dSAFER`, also as the last word of the line.
#[test]
fn external_files_stay_with_their_input() {
    let d = dir("pw-join-folders");
    let image = |spec: &str| {
        let keys = "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
                    /ColorSpace /DeviceRGB /Length 0";
        format!("<< {keys} /F {spec} >>\nstream\n\nendstream")
    };
    let input = |specs: &[&str]| {
        let named: String = (0..specs.len())
            .map(|n| format!("/I{n} {} 0 R ", n + 11))
            .collect();
        let mut more = vec![(9, {
            let draw: String = (0..specs.len()).map(|n| format!("/I{n} Do ")).collect();
            stream("", &format!("50 0 0 50 0 0 cm {draw}"))
        })];
        more.push((
            10,
            "<< /Type /Filespec /F (secret.raw) /UF 20 0 R >>".into(),
        ));
        more.push((20, "(secret.raw)".into()));
        more.extend(specs.iter().enumerate().map(|(n, s)| (n + 11, image(s))));
        // The second `/Resources` of the page would be a repeated key.
        let bytes = file("", &[""], &more);
        let page = format!("/Resources << /XObject << {named}>> >>");
        let (text, empty) = (bytes, b"/Resources << >>");
        let at = (text.windows(empty.len()).position(|w| w == empty)).expect("the page");
        [&text[..at], page.as_bytes(), &text[at + empty.len()..]].concat()
    };
    for folder in ["a", "b"] {
        std::fs::create_dir(d.join(folder)).expect("a folder");
    }
    // The first file names a filter of its data too.
    write(
        &d,
        "a/first.pdf",
        &input(&["(own.raw) /FFilter /ASCIIHexDecode"]),
    );
    let later = input(&["(secret.raw)", "10 0 R"]);
    write(&d, "a/later.pdf", &later);
    write(&d, "b/later.pdf", &later);
    write(&d, "a/own.raw", b"0a0a0a0a0a0a0a0a0a0a0a0a>");
    write(&d, "a/secret.raw", &[200; 12]);
    // Whether each image of page `n` is left as it was: one whose file is read is converted.
    let left = |doc: &Document, n: usize| -> Vec<bool> {
        let images = dict(doc, page(doc, n).0.get(b"Resources"));
        let images = dict(doc, images.get(b"XObject"));
        let rgb = Object::Name(Name::new("DeviceRGB"));
        let left = |(_, image)| dict(doc, Some(image)).get(b"ColorSpace") == Some(&rgb);
        images.iter().map(left).collect()
    };
    let cmyk = "-sColorConversionStrategy=CMYK";
    // An image whose file is not read cannot be converted: the run names it.
    let refused = |args: &[&str], objects: &str| {
        let (code, err) = attempt(&d, args);
        assert_eq!(code, 1, "{err}");
        let named = format!("image data unreadable [{objects}]");
        assert!(
            err.contains("Error: transform.not_ready: ") && err.contains(&named),
            "{err}"
        );
    };
    refused(&[cmyk, "a/first.pdf", "b/later.pdf"], "obj 23 0, obj 24 0");
    let (o, err) = join(&d, &[cmyk, "a/first.pdf", "a/later.pdf"]);
    assert_eq!(left(&o, 1), [false], "{err}");
    assert_eq!(left(&o, 2), [false, false], "{err}");
    // New data stand in the stream: with `/F` a reader would ignore them.
    let external = |doc: &Document| -> Vec<bool> {
        let images = dict(doc, page(doc, 1).0.get(b"Resources"));
        let images = dict(doc, images.get(b"XObject"));
        let named = |(_, image): (&Name, &Object)| {
            let image = dict(doc, Some(image));
            [&b"F"[..], b"FFilter", b"FDecodeParms"]
                .iter()
                .any(|key| image.contains_key(key))
        };
        images.iter().map(named).collect()
    };
    assert_eq!(external(&o), [false], "converted: {err}");
    let smaller = [
        "-dDownsampleColorImages=true",
        "-dColorImageResolution=2",
        "-dColorImageDownsampleType=/Bicubic",
        "-dColorImageDownsampleThreshold=1",
        "a/first.pdf",
    ];
    let (o, err) = join(&d, &smaller);
    let image = dict(&o, page(&o, 1).0.get(b"Resources"));
    let image = dict(&o, dict(&o, image.get(b"XObject")).get(b"I0"));
    assert_eq!(image.get(b"Width"), Some(&Object::Int(1)), "{err}");
    assert_eq!(external(&o), [false], "downsampled: {err}");
    refused(
        &[cmyk, "a/first.pdf", "a/later.pdf", "-dSAFER"],
        "obj 11 0, obj 23 0, obj 24 0",
    );
}

/// The content of the attachment `key`.
fn attached(doc: &Document, key: &[u8]) -> Option<Vec<u8>> {
    let spec = dict(doc, Some(&lookup(doc, b"EmbeddedFiles", key)?));
    let file = dict(doc, spec.get(b"EF")).get(b"F")?.as_ref_id()?;
    match &doc.get(file).expect("reads")?.body {
        Body::Stream(s) => Some(s.data[..].to_vec()),
        Body::Object(other) => panic!("{other:?}"),
    }
}

/// D14: attachments with equal keys, other files and equal ones; `/AF`; links into them.
#[test]
fn attachments_of_each_file_stay() {
    let d = dir("pw-join-files");
    let spec = |name: &str, at: usize, more: &str| {
        format!("<< /Type /Filespec /F ({name}) /UF ({name}) /EF << /F {at} 0 R >> {more} >>")
    };
    let open_file = |x, name: &str| {
        link(
            x,
            &format!("/A << /S /GoToE /D [0 /Fit] /T << /R /C /N ({name}) >> >>"),
        )
    };
    let embedded = |length: &str, text: &str| {
        format!("<< /Type /EmbeddedFile /Length {length} >>\nstream\n{text}\nendstream")
    };
    let input = |g: bool, length: &str, text: &str, more: &str| {
        let (names, af) = match g {
            true => ("(f.txt) 10 0 R (g.txt) 12 0 R", "10 0 R 12 0 R"),
            false => ("(f.txt) 10 0 R", "10 0 R"),
        };
        file(
            &format!("/Names << /EmbeddedFiles << /Names [{names}] >> >> /AF [{af}]"),
            &["/Annots [14 0 R 15 0 R]"],
            &[
                (10, spec("f.txt", 11, more)),
                (11, embedded(length, text)),
                (12, spec("g.txt", 13, "")),
                (13, embedded("2", "gg")),
                (14, open_file(0, "f.txt")),
                (15, open_file(10, if g { "g.txt" } else { "f.txt" })),
                (16, text.len().to_string()),
            ],
        )
    };
    let key = |doc: &Document, n: usize, at: usize| {
        let action = dict(doc, annots(doc, n)[at].get(b"A"));
        match dict(doc, action.get(b"T")).get(b"N") {
            Some(Object::Str(key)) => key.clone(),
            other => panic!("/N {other:?}"),
        }
    };
    write(&d, "a.pdf", &input(false, "3", "one", ""));
    write(&d, "b.pdf", &input(true, "3", "two", ""));
    let (o, err) = join(&d, &["a.pdf", "b.pdf"]);
    let opened = |n, i| attached(&o, &key(&o, n, i)).expect("found by /Limits");
    assert_eq!(opened(1, 0), b"one");
    assert_eq!((opened(2, 0), opened(2, 1)), (b"two".into(), b"gg".into()));
    let mut listed: Vec<Object> = items(&o, o.catalog().get(b"AF"));
    let keys = [key(&o, 1, 0), key(&o, 2, 0), key(&o, 2, 1)];
    for key in &keys {
        let spec = lookup(&o, b"EmbeddedFiles", key).expect("spec");
        let place = listed.iter().position(|v| *v == spec).expect("in /AF");
        listed.remove(place);
    }
    assert!(listed.is_empty(), "{listed:?}");
    assert!(err.contains("Warning: pdfwrite.join_files: "), "{err}");
    // The same bytes, `/Length` by reference.
    write(&d, "c.pdf", &input(true, "16 0 R", "one", ""));
    let (o, err) = join(&d, &["a.pdf", "c.pdf"]);
    assert_eq!(key(&o, 2, 0), key(&o, 1, 0));
    assert_eq!(items(&o, o.catalog().get(b"AF")).len(), 2);
    assert!(!err.contains("join_files"), "{err}");
    // An unencrypted wrapper has one entry.
    write(
        &d,
        "w.pdf",
        &input(false, "3", "one", "/AFRelationship /EncryptedPayload"),
    );
    let (o, err) = join(&d, &["w.pdf", "b.pdf"]);
    assert_eq!(attached(&o, b"f.txt").as_deref(), Some(&b"one"[..]));
    assert_eq!(attached(&o, b"g.txt"), None);
    assert!(annots(&o, 2).iter().all(|a| !a.contains_key(b"A")));
    assert!(
        err.contains("not carried") && err.contains(": 2\n"),
        "{err}"
    );
}

/// D13: loops of every tree, and an outline 5,000 levels deep.
#[test]
fn loops_and_depth_end() {
    let d = dir("pw-join-loops");
    write(&d, "plain.pdf", &file("", &[""], &[]));
    let loops = file(
        "/Outlines 30 0 R /Names << /Dests 40 0 R >> /PageLabels 50 0 R \
         /AcroForm << /Fields [60 0 R] >>",
        &["/Annots [10 0 R 61 0 R]", ""],
        &[
            (10, link(0, "/Dest (n1)")),
            (30, "<< /First 31 0 R /Last 32 0 R /Count 2 >>".into()),
            (
                31,
                "<< /Title (a) /Parent 30 0 R /Next 32 0 R /First 31 0 R /Dest [3 0 R /Fit] >>"
                    .into(),
            ),
            (
                32,
                "<< /Title (b) /Parent 30 0 R /Next 31 0 R /Dest [4 0 R /Fit] >>".into(),
            ),
            (40, "<< /Kids [41 0 R 40 0 R] >>".into()),
            (41, "<< /Names [(n1) [4 0 R /Fit]] /Kids [40 0 R] >>".into()),
            (50, "<< /Kids [50 0 R 51 0 R] >>".into()),
            (51, "<< /Nums [0 << /S /r >>] >>".into()),
            (60, "<< /FT /Tx /T (f) /Kids [60 0 R 61 0 R] >>".into()),
            (61, widget(20, "/Parent 60 0 R /P 3 0 R")),
        ],
    );
    write(&d, "loops.pdf", &loops);
    let (o, err) = join(&d, &["plain.pdf", "loops.pdf"]);
    let titles: Vec<_> = outline(&o).into_iter().map(|(_, t, p, _)| (t, p)).collect();
    assert_eq!(titles, [("a".into(), Some(2)), ("b".into(), Some(3))]);
    assert_eq!(
        page_of(&o, annots(&o, 2)[0].get(b"Dest").expect("/Dest")),
        Some(3)
    );
    assert_eq!((fields(&o).len(), widgets(&o, 2).len()), (1, 1));
    assert!(err.contains("Warning: pdfwrite.tree: "), "{err}");
    let deep: Vec<(usize, String)> = (0..5_000)
        .map(|n| {
            let below = match n {
                4_999 => String::new(),
                _ => format!("/First {} 0 R /Last {} 0 R /Count 1", n + 21, n + 21),
            };
            (n + 20, format!("<< /Title (t) {below} >>"))
        })
        .collect();
    write(
        &d,
        "deep.pdf",
        &file("/Outlines << /First 20 0 R /Last 20 0 R >>", &[""], &deep),
    );
    let (o, _) = join(&d, &["plain.pdf", "deep.pdf"]);
    let mut at = dict(&o, o.catalog().get(b"Outlines"));
    let mut levels = 0;
    while at.contains_key(b"First") {
        at = dict(&o, at.get(b"First"));
        levels += 1;
    }
    assert_eq!(levels, 5_000);
}

/// D12: one line for scripts that stay behind.
#[test]
fn scripts_of_later_inputs_are_named() {
    let d = dir("pw-join-scripts");
    let script = "/S /JavaScript /JS (1)";
    let input = |catalog: &str, action: &str| {
        file(
            &format!("/AcroForm << /Fields [10 0 R] >> {catalog}"),
            &["/Annots [10 0 R]"],
            &[(10, widget(0, &format!("/FT /Tx /T (x) {action}")))],
        )
    };
    let own = format!("/AA << /K << {script} >> >>");
    write(&d, "plain.pdf", &file("", &[""], &[]));
    write(&d, "field.pdf", &input("", &own));
    let names = format!("/Names << /JavaScript << /Names [(a) << {script} >>] >> >>");
    write(&d, "document.pdf", &input(&names, ""));
    for (inputs, count) in [
        (["plain.pdf", "field.pdf"], 0),
        (["field.pdf", "field.pdf"], 1),
        (["plain.pdf", "document.pdf"], 1),
    ] {
        let (_, err) = join(&d, &inputs);
        let lines = err.matches("Warning: pdfwrite.join_scripts: ").count();
        assert_eq!(lines, count, "{inputs:?}: {err}");
    }
}

/// D11 (L581): a repair that only the assembly meets reaches stderr though the run ends with an
/// error, from a later input and from the first.
#[test]
fn repairs_are_named_before_an_error() {
    let d = dir("pw-join-repairs");
    // Not a name: one without `/Subtype` is left out of a later input.
    let bad = "/Annots [<< /Type /Annot /Subtype 5 /Rect [0 0 9 9] >>]";
    let hurt = file("", &["/X 10 0 R", bad, ""], &[(10, "<< /V 1e2 >>".into())]);
    write(&d, "hurt.pdf", &hurt);
    write(&d, "plain.pdf", &file("", &[""], &[]));
    let number = file("", &["/X 10 0 R", "", ""], &[(10, "<< /V 1e2 >>".into())]);
    write(&d, "number.pdf", &number);
    write(&d, "bad.pdf", &file("", &["", bad, ""], &[]));
    let list = "-sPageList=1,3,even:4-";
    let rises = "-sPageList=1-2";
    for inputs in [
        &["plain.pdf", list, "hurt.pdf"][..],
        &[rises, "number.pdf", rises, "bad.pdf"],
    ] {
        let (code, err) = attempt(&d, inputs);
        assert_eq!(code, 1, "{err}");
        assert!(err.contains("Error: pdf.malformed: "), "{err}");
        let lines = err.matches("Warning: pdf.repair_number: ").count();
        assert_eq!(lines, 1, "{inputs:?}: {err}");
    }
}

/// Under a selection a page number in place of the page of a destination is a page of the input
/// (ISO 32000-2, 12.3.2.2 gives a local destination a reference). It becomes the reference; on a
/// page left out, or past the last page, the destination goes.
#[test]
fn page_numbers_of_a_selection_are_pages_of_the_input() {
    let d = dir("join-integers");
    let gone = [
        link(0, "/Dest [0 /Fit]"),
        link(10, "/A << /S /GoTo /D [7 /Fit] >>"),
        link(20, "/Dest (first)"),
    ];
    let stay = [
        (2, link(30, "/Dest [1 /Fit]")),
        (3, link(40, "/A << /S /GoTo /D 10 0 R >>")),
        (3, link(50, "/Dest 10 0 R")),
        (3, link(60, "/Dest (third)")),
        // A dash array, not a destination.
        (0, link(70, "/BS << /S /D /D [2 1] >>")),
    ];
    let keys = format!(
        "/Annots [{} {}]",
        gone.concat(),
        stay.iter()
            .map(|(_, link)| link.as_str())
            .collect::<String>()
    );
    let input = file(
        "/OpenAction [2 /Fit] /Names << /Dests << /Names [(first) [0 /Fit] (third) 11 0 R] >> >>",
        &["", &keys, ""],
        &[
            (10, "[2 /XYZ null null null]".into()),
            (11, "<< /D [2 /Fit] >>".into()),
        ],
    );
    write(&d, "a.pdf", &input);
    let (out, err) = join(&d, &["-sPageList=2-3", "a.pdf"]);
    let open = at(&out, out.catalog().get(b"OpenAction"));
    assert_eq!(page_of(&out, &open), Some(2));
    assert_eq!(dest_name(&out, b"first"), None);
    let links = annots_dest(&out, 1);
    let expected = [None; 3]
        .into_iter()
        .chain(stay.iter().map(|(n, _)| (*n as usize).checked_sub(1)));
    assert_eq!(links, expected.collect::<Vec<_>>());
    let dash = annots(&out, 1).pop().expect("a link");
    let dash = dict(&out, dash.get(b"BS"));
    assert_eq!(
        items(&out, dash.get(b"D")),
        [Object::Int(2), Object::Int(1)]
    );
    let lines = err.matches("Warning: pdf.gs_repair: ").count();
    assert_eq!(lines, 1, "{err}");
    // The page before comes after: page 3 is the first of the output.
    let (out, err) = join(&d, &["-sPageList=3,even:4-", "a.pdf"]);
    let own = |n: u32| (n > 0).then_some(if n == 3 { 1 } else { 2 });
    let expected = [None; 3]
        .into_iter()
        .chain(stay.iter().map(|(n, _)| own(*n)));
    assert_eq!(annots_dest(&out, 2), expected.collect::<Vec<_>>());
    let lines = err.matches("Warning: pdf.gs_repair: ").count();
    assert_eq!(lines, 1, "{err}");
    // Nothing is left out: the numbers stay.
    let (out, _) = join(&d, &["a.pdf"]);
    let open = at(&out, out.catalog().get(b"OpenAction"));
    assert_eq!(items(&out, Some(&open))[0], Object::Int(2));
}

/// The output page each link of page `n` leads to.
fn annots_dest(doc: &Document, n: usize) -> Vec<Option<usize>> {
    let lead = |link: &Dict| {
        let action = at(doc, link.get(b"A"));
        let dest = link
            .get(b"Dest")
            .or_else(|| action.as_dict().and_then(|action| action.get(b"D")))?;
        let dest = match at(doc, Some(dest)) {
            Object::Str(name) => lookup(doc, b"Dests", &name)?,
            dest => dest,
        };
        let dest = match at(doc, Some(&dest)) {
            Object::Dict(holder) => at(doc, holder.get(b"D")),
            dest => dest,
        };
        page_of(doc, &dest)
    };
    annots(doc, n).iter().map(lead).collect()
}

/// `/P` of an embedded go-to into this file (ISO 32000-2, Table 205) is the page of the attachment
/// in the output; where that page is left out, by its number or by the name of a destination, the
/// action goes. The `/T` below it is of another file.
#[test]
fn attachments_of_a_selection_are_found_by_their_page() {
    let d = dir("join-gotoe");
    let action = |target: &str| format!("/A << /S /GoToE /D [2 /Fit] /T {target} >>");
    let links = [
        (
            Some(1),
            link(0, &action("<< /R /C /P 2 /A 0 /T << /R /C /P 2 /A 0 >> >>")),
        ),
        (Some(1), link(10, &action("10 0 R"))),
        (Some(1), link(20, &action("10 0 R"))),
        (None, link(30, &action("<< /R /C /P 0 /A 0 >>"))),
        (None, link(40, &action("<< /R /C /P (first) /A 0 >>"))),
    ];
    let annots_of: String = links.iter().map(|(_, link)| link.as_str()).collect();
    let input = file(
        "/Names << /Dests << /Names [(first) [3 0 R /Fit]] >> >>",
        &["", &format!("/Annots [{annots_of}]"), ""],
        &[(10, "<< /R /C /P 2 /A 0 >>".into())],
    );
    write(&d, "a.pdf", &input);
    let (out, _) = join(&d, &["-sPageList=2-3", "a.pdf"]);
    for (link, (page, _)) in annots(&out, 1).iter().zip(&links) {
        let action = at(&out, link.get(b"A"));
        let target = action.as_dict().map(|action| {
            // The page in the embedded file is its own.
            assert_eq!(items(&out, action.get(b"D"))[0], Object::Int(2));
            dict(&out, action.get(b"T"))
        });
        let found = target.as_ref().and_then(|target| target.get(b"P").cloned());
        assert_eq!(found, page.map(Object::Int));
        if let Some(Object::Dict(deeper)) = target.as_ref().and_then(|target| target.get(b"T")) {
            assert_eq!(deeper.get(b"P"), Some(&Object::Int(2)));
        }
    }
}

/// With `%d` an input is opened and prepared once. File n is the output of `-sPageList=n`, byte
/// for byte, so no edit of one file is left in the next one. The lines of the steps done once an
/// input come once.
#[test]
fn a_file_per_page_equals_the_selection_of_the_page() {
    let d = dir("join-each");
    let widget = widget(40, "/T (f) /FT /Tx");
    let pages: Vec<String> = (0..4)
        .map(|n| {
            format!(
                "/TrimBox [{n} 1 50 50] /Annots [{} {} {} {}]",
                link(0, "/Dest (n2)"),
                link(10, "/Dest [5 0 R /Fit]"),
                link(20, "/A << /S /GoTo /D [1 /Fit] >>"),
                if n == 1 { "10 0 R" } else { "" }
            )
        })
        .collect();
    let pages: Vec<&str> = pages.iter().map(String::as_str).collect();
    let input = file(
        "/Names << /Dests << /Names [(n1) [3 0 R /Fit] (n2) [4 0 R /Fit] (n3) [2 /Fit]] >> >> \
         /PageLabels << /Nums [0 << /S /r >> 2 << /S /D /St 7 >>] >> \
         /AcroForm << /Fields [10 0 R] >>",
        &pages,
        &[(10, widget)],
    );
    write(&d, "a.pdf", &input);
    let keys = [
        "-dUseTrimBox",
        "-c",
        "[ /Title (mark) /DOCINFO pdfmark",
        "-f",
    ];
    let err = each_page(&d, &keys, 4);
    for (code, times) in [
        ("edit.page_widgets", 1),
        ("pdf.gs_repair", 1),
        ("pdfwrite.page_ref", 4),
    ] {
        assert_eq!(err.matches(code).count(), times, "{code}: {err}");
    }
    // One line for four files, whose counts differ: it gives none.
    assert!(err.contains(" pages of the input\n"), "{err}");
}

/// The files of `%d` of `a.pdf`, a page each, are the outputs of `-sPageList` of the page; stderr
/// of `%d`.
fn each_page(d: &Path, keys: &[&str], pages: usize) -> String {
    let run = |out: String, list: Option<String>| {
        let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into(), "-o".into()];
        all.push(d.join(out).into());
        all.extend(list.map(OsString::from));
        all.extend(keys.iter().map(OsString::from));
        all.push(d.join("a.pdf").into());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(
            &all,
            &GsEnv::default(),
            &mut std::io::empty(),
            &mut out,
            &mut err,
        );
        let err = String::from_utf8_lossy(&err).into_owned();
        assert_eq!(code, 0, "{err}");
        err
    };
    let err = run("p%d.pdf".into(), None);
    for n in 1..=pages {
        run("one.pdf".into(), Some(format!("-sPageList={n}")));
        let read = |name: &str| std::fs::read(d.join(name)).expect("output");
        assert!(read(&format!("p{n}.pdf")) == read("one.pdf"), "page {n}");
        assert_eq!(open(&read("one.pdf")).page_count(), 1);
    }
    err
}

/// A colour conversion and a switch that removes an entry edit the document inside the edits of a
/// file. An image and a graphics state that both pages share are changed in each file, once.
///
#[test]
fn shared_objects_are_converted_in_each_file() {
    let d = dir("join-each-colour");
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 7 0 R /Resources \
                << /XObject << /I 5 0 R >> /ExtGState << /G 6 0 R >> >> >>";
    let input = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        page.to_owned(),
        page.to_owned(),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
             /ColorSpace /DeviceRGB",
            "abc",
        ),
        "<< /HT /Default /CA 0.5 >>".to_owned(),
        stream("", "/G gs 1 0 0 rg 0 0 9 9 re f /I Do"),
    ]);
    write(&d, "a.pdf", &input);
    let keys = [
        "-sColorConversionStrategy=Gray",
        "-dPreserveHalftoneInfo=false",
    ];
    each_page(&d, &keys, 2);
    for n in 1..=2 {
        let out = open(&std::fs::read(d.join(format!("p{n}.pdf"))).expect("output"));
        let resources = dict(&out, self::page(&out, 1).0.get(b"Resources"));
        let image = dict(&out, dict(&out, resources.get(b"XObject")).get(b"I"));
        let gray = Object::Name(Name::new("DeviceGray"));
        assert_eq!(at(&out, image.get(b"ColorSpace")), gray, "file {n}");
        let state = dict(&out, dict(&out, resources.get(b"ExtGState")).get(b"G"));
        assert!(!state.contains_key(b"HT"), "file {n}");
    }
}

/// The files of single pages have no bookmarks, as in Ghostscript, with one line an input; a
/// file of one page, from which nothing is left out, keeps them.
#[test]
fn files_of_single_pages_have_no_bookmarks() {
    let d = dir("join-each-outline");
    let catalog = "/Outlines 10 0 R /PageMode /UseOutlines";
    let more = [
        (
            10,
            "<< /Type /Outlines /First 11 0 R /Last 11 0 R /Count 1 >>".to_owned(),
        ),
        (
            11,
            "<< /Title (b) /Parent 10 0 R /Dest [3 0 R /Fit] >>".to_owned(),
        ),
    ];
    write(&d, "three.pdf", &file(catalog, &["", "", ""], &more));
    write(&d, "one.pdf", &file(catalog, &[""], &more));
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into(), "-o".into()];
    all.extend(["p%d.pdf", "three.pdf", "one.pdf"].map(|name| d.join(name).into()));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    let err = String::from_utf8_lossy(&err);
    assert_eq!(code, 0, "{err}");
    for n in 1..=4 {
        let doc = open(&std::fs::read(d.join(format!("p{n}.pdf"))).expect("output"));
        let kept = n == 4;
        assert_eq!(outline(&doc).len(), usize::from(kept), "file {n}");
        assert_eq!(doc.catalog().contains_key(b"Outlines"), kept, "file {n}");
        assert_eq!(doc.catalog().contains_key(b"PageMode"), kept, "file {n}");
    }
    assert_eq!(err.matches("pdfwrite.outline_dropped").count(), 1, "{err}");
    let (out, _) = join(&d, &["-sPageList=2", "three.pdf"]);
    assert_eq!(outline(&out).len(), 1, "one output file keeps every item");
}

/// The strings of all objects of the output.
fn texts(doc: &Document) -> Vec<String> {
    let mut stack: Vec<Object> = (1..400)
        .map(|n| at(doc, Some(&Object::Ref(ObjId::new(n, 0)))))
        .collect();
    let mut out = Vec::new();
    while let Some(object) = stack.pop() {
        match object {
            Object::Str(text) => out.push(String::from_utf8_lossy(&text).into_owned()),
            Object::Array(items) => stack.extend(items),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value.clone())),
            _ => {}
        }
    }
    out
}

/// Whatever key names a page left out, and however deep, the page is not in the output: of a
/// selection, and of a later input.
#[test]
fn no_key_keeps_a_page_left_out() {
    let d = dir("join-no-key");
    write(&d, "plain.pdf", &file("", &[""], &[]));
    // The catalog, the page kept (object 4), objects 10 and 11; `@` is the value.
    let on_link = |keys: &str| ["", "/Annots [10 0 R]", keys, ""].map(str::to_owned);
    let on_element = |keys: &str| {
        let root = "<< /Type /StructTreeRoot /K 11 0 R >>";
        let element = format!("<< /Type /StructElem /S /P /P 10 0 R /Pg 4 0 R {keys} >>");
        ["/StructTreeRoot 10 0 R", "", root, &element].map(str::to_owned)
    };
    let mut holders: Vec<[String; 4]> = Vec::new();
    for keys in [
        "/OpenAction @",
        "/OpenAction [1 /Fit @]",
        "/AA << /WC @ >>",
        "/Dests << /n @ >>",
        "/Dests << /n [1 /Fit @] >>",
        "/Names << /Dests << /Names [(n) @] >> >>",
        "/Names << /Dests << /Names [(n) << /D [1 /Fit @] /SD @ >>] >> >>",
        "/Names << /JavaScript << /Names [(n) @] >> >>",
        "/Threads [@]",
        "/PieceInfo @",
        "/Extra @",
    ] {
        holders.push([keys, "", "", ""].map(str::to_owned));
    }
    for keys in ["/Dest @", "/Dest [1 /Fit @]", "/SE @", "/A @"] {
        let outline = "<< /First 11 0 R /Last 11 0 R /Count 1 >>";
        let item = format!("<< /Title (a) /Parent 10 0 R {keys} >>");
        holders.push(["/Outlines 10 0 R", "", outline, &item].map(str::to_owned));
    }
    for keys in ["/B [@]", "/AA << /O @ >>", "/PieceInfo @", "/Extra @"] {
        holders.push(["", keys, "", ""].map(str::to_owned));
    }
    for keys in [
        "/Dest @",
        "/Dest [4 0 R /Fit @]",
        "/Dest [1 /Fit @]",
        "/A << /S /GoTo /D [1 /Fit @] >>",
        "/A << /S /GoTo /D [4 0 R /Fit] /SD @ >>",
        "/A << /S /GoToE /D [0 /Fit] /T << /R /C /P 1 /T @ >> >>",
        "/A << /S /GoToE /D [0 /Fit] /T << /R /C /P 1 /A 0 /Extra @ >> >>",
        "/A << /S /Named /N /NextPage /Next @ >>",
        "/A << /S /Thread /D @ /B @ >>",
        "/A @",
        "/P @",
        "/Extra @",
    ] {
        holders.push(on_link(&link(0, keys)));
    }
    // The same by reference.
    for (keys, by) in [
        ("/Dest 11 0 R", "[1 /Fit @]"),
        ("/A << /S /GoTo /D 11 0 R >>", "[1 /Fit @]"),
        (
            "/A << /S /GoToE /D [0 /Fit] /T 11 0 R >>",
            "<< /R /C /P 1 /T @ >>",
        ),
    ] {
        holders.push(["", "/Annots [10 0 R]", &link(0, keys), by].map(str::to_owned));
    }
    for keys in [
        "/K 0 /Ref @",
        "/K 0 /Ref [@]",
        "/K 0 /A @",
        "/K 0 /Pg @",
        "/K [0 @]",
        "/K [0 << /Type /OBJR /Pg 4 0 R /Obj @ >>]",
        "/K [0 << /Type /MCR /MCID 1 /Pg @ >>]",
        "/K [0 << /Type /StructElem /S /Span /K 1 /Ref @ >>]",
    ] {
        holders.push(on_element(keys));
    }
    for keys in [
        "/ParentTree << /Nums [0 @] >>",
        "/ParentTree << /Nums [0 [11 0 R @]] >>",
        "/IDTree << /Names [(a) @] >>",
        "/RoleMap @",
    ] {
        let root = format!("<< /Type /StructTreeRoot /K 11 0 R {keys} >>");
        let element = "<< /Type /StructElem /S /P /P 10 0 R /Pg 4 0 R /K 0 >>";
        holders.push(["/StructTreeRoot 10 0 R", "", &root, element].map(str::to_owned));
    }
    let values = [
        "3 0 R",
        "[3 0 R << /Pg 3 0 R >>]",
        "[<< /Pg 3 0 R >>]",
        "<< /Extra [3 0 R] >>",
        "12 0 R",
        "13 0 R",
        "14 0 R",
    ];
    let more = |n, body: &str| (n, if body.is_empty() { "null" } else { body }.to_owned());
    let mut kept = Vec::new();
    for value in values {
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        for holder in &holders {
            let [catalog, page, ten, eleven] =
                holder.each_ref().map(|keys| keys.replace('@', value));
            let objects = [
                more(10, &ten),
                more(11, &eleven),
                more(12, "3 0 R"),
                more(13, "[3 0 R << /Pg 3 0 R >>]"),
                more(14, "<< /Extra [3 0 R] >>"),
            ];
            let input = file(&catalog, &["/Extra (secret)", &page], &objects);
            files.push((format!("{holder:?}"), input));
        }
        let plain = file(
            "",
            &["/Extra (secret)", ""],
            &[
                more(12, "3 0 R"),
                more(13, "[3 0 R << /Pg 3 0 R >>]"),
                more(14, "<< /Extra [3 0 R] >>"),
            ],
        );
        let plain = String::from_utf8(plain).expect("text");
        let trailer = plain.replace("/Root 1 0 R", &format!("/Root 1 0 R /Extra {value}"));
        assert_ne!(plain, trailer);
        files.push(("trailer".to_owned(), trailer.into_bytes()));
        for (holder, input) in files {
            write(&d, "a.pdf", &input);
            for args in [
                ["-sPageList=2", "a.pdf"].as_slice(),
                &["plain.pdf", "-sPageList=2", "a.pdf"],
            ] {
                let (code, err) = attempt(&d, args);
                if code != 0 {
                    kept.push(format!("{value} in {holder}, {}: {err}", args.len()));
                    continue;
                }
                let out = open(&std::fs::read(d.join("o.pdf")).expect("output"));
                if texts(&out).iter().any(|text| text == "secret") {
                    kept.push(format!("{value} in {holder}, {}", args.len()));
                }
            }
        }
    }
    assert!(kept.is_empty(), "{}", kept.join("\n"));
}

/// An element goes with the page of its content, its `/ActualText` with it, whatever refers to
/// it; what stays has no content of a page left out.
#[test]
fn structure_goes_with_its_page() {
    let d = dir("join-structure");
    let marked = |page: u32| format!("<< /Type /MCR /Pg {page} 0 R /MCID 0 >>");
    let action = "/A << /S /GoTo /D [4 0 R /Fit] /SD [14 0 R /Fit] >>";
    let input = file(
        "/StructTreeRoot 10 0 R /MarkInfo << /Marked true >> /Names << /Dests << /Names \
         [(gone) [14 0 R /Fit] (stays) [17 0 R /Fit] (two) << /D [4 0 R /Fit] /SD [14 0 R /Fit] >>] \
         >> >>",
        &[
            "/StructParents 0 /Annots [42 0 R]",
            "/StructParents 1 /Annots [40 0 R 41 0 R 43 0 R]",
            "",
        ],
        &[
            (
                10,
                "<< /Type /StructTreeRoot /K [11 0 R 14 0 R 15 0 R 23 0 R] /ParentTree 20 0 R \
                 /IDTree 21 0 R /ParentTreeNextKey 4 >>"
                    .into(),
            ),
            (
                11,
                format!(
                    "<< /Type /StructElem /S /P /P 10 0 R /Pg 3 0 R /K [0 {} {}] /ActualText (both) >>",
                    marked(3),
                    marked(4)
                ),
            ),
            (
                14,
                "<< /Type /StructElem /S /P /P 10 0 R /Pg 3 0 R /K 1 /ID (one) \
                 /ActualText (secret of page 1) >>"
                    .into(),
            ),
            (
                15,
                "<< /Type /StructElem /S /Sect /P 10 0 R /K [16 0 R 17 0 R 18 0 R 22 0 R] >>"
                    .into(),
            ),
            (
                16,
                "<< /Type /StructElem /S /Link /P 15 0 R /Ref [14 0 R 17 0 R] /K \
                 [<< /Type /OBJR /Obj 40 0 R /Pg 4 0 R >> << /Type /OBJR /Obj 41 0 R >> \
                 << /Type /OBJR /Obj 42 0 R >>] >>"
                    .into(),
            ),
            (
                17,
                "<< /Type /StructElem /S /P /P 15 0 R /Pg 4 0 R /K 1 /ID (two) >>".into(),
            ),
            (18, "<< /Type /StructElem /S /TD /P 15 0 R >>".into()),
            (
                20,
                "<< /Nums [0 [11 0 R 14 0 R] 1 [11 0 R 14 0 R 17 0 R] 2 14 0 R 3 16 0 R] >>".into(),
            ),
            (21, "<< /Names [(one) 14 0 R (two) 17 0 R] >>".into()),
            (
                22,
                "<< /Type /StructElem /S /P /P 15 0 R /Pg 3 0 R /ActualText (secret too) >>".into(),
            ),
            // Itself its kid, with no content.
            (
                23,
                "<< /Type /StructElem /S /P /P 10 0 R /K 23 0 R /ActualText (secret loop) >>"
                    .into(),
            ),
            (40, link(0, "/Dest [14 0 R /Fit]")),
            (41, link(10, "/Dest (gone)")),
            (42, link(0, "")),
            (43, link(20, action)),
        ],
    );
    write(&d, "a.pdf", &input);
    let (out, err) = join(&d, &["-sPageList=2", "a.pdf"]);
    let texts = texts(&out);
    assert!(texts.iter().any(|text| text == "both"));
    assert!(
        !texts.iter().any(|text| text.contains("secret")),
        "{texts:?}"
    );
    let lines = err.matches("Warning: pdfwrite.tree: ").count();
    assert_eq!(lines, 1, "{err}");

    let root = dict(&out, out.catalog().get(b"StructTreeRoot"));
    let page_id = page(&out, 1).1;
    let kids = |dict: &Dict| items(&out, dict.get(b"K"));
    let top = kids(&root);
    let [both, section] = top.as_slice() else {
        panic!("{top:?}");
    };
    let part = dict(&out, Some(both));
    assert!(!part.contains_key(b"Pg"), "{part:?}");
    let [item] = kids(&part).try_into().expect("one item");
    assert_eq!(
        dict(&out, Some(&item)).get(b"Pg"),
        Some(&Object::Ref(page_id))
    );
    let below = kids(&dict(&out, Some(section)));
    let [link_to, text, _empty] = below.as_slice() else {
        panic!("{below:?}");
    };
    let holder = dict(&out, Some(link_to));
    assert_eq!(kids(&holder).len(), 2, "{holder:?}");
    assert_eq!(holder.get(b"Ref"), Some(&Object::Array(vec![text.clone()])));

    let numbers = items(&out, dict(&out, root.get(b"ParentTree")).get(b"Nums"));
    let entries: Vec<(Object, Object)> = numbers
        .chunks(2)
        .map(|pair| (pair[0].clone(), at(&out, Some(&pair[1]))))
        .collect();
    let null = Object::Null;
    let array = |items: &[&Object]| Object::Array(items.iter().map(|&item| item.clone()).collect());
    // An element over both pages keeps its place on either.
    assert_eq!(
        entries,
        [
            (Object::Int(0), array(&[both, &null])),
            (Object::Int(1), array(&[both, &null, text])),
            (Object::Int(3), Object::Dict(holder)),
        ]
    );
    let ids = items(&out, dict(&out, root.get(b"IDTree")).get(b"Names"));
    assert_eq!(ids, [Object::Str(b"two".to_vec()), text.clone()]);

    assert_eq!(annots_dest(&out, 1), [None, None, Some(1)]);
    let action = dict(&out, annots(&out, 1)[2].get(b"A"));
    assert!(!action.contains_key(b"SD"), "{action:?}");
    assert_eq!(lookup(&out, b"Dests", b"gone"), None);
    assert!(lookup(&out, b"Dests", b"stays").is_some());
    let two = dict(&out, lookup(&out, b"Dests", b"two").as_ref());
    assert!(
        two.contains_key(b"D") && !two.contains_key(b"SD"),
        "{two:?}"
    );

    // On page 3 there is no structure.
    let (out, _) = join(&d, &["-sPageList=3", "a.pdf"]);
    assert!(!out.catalog().contains_key(b"StructTreeRoot"));
    assert!(out.catalog().contains_key(b"MarkInfo"));
}

/// A later input brings no structure, and a destination on an element is one on the page of its
/// first content (ISO 32000-2, 12.3.2.3). A page list of the first input that goes back keeps the
/// structure of all its pages.
#[test]
fn destinations_on_elements_lead_to_their_page() {
    let d = dir("join-elements");
    let element = |above: u32, page: u32| {
        format!(
            "<< /Type /StructElem /S /P /P {above} 0 R /Pg {page} 0 R /K 0 /ActualText (page {}) >>",
            page - 2
        )
    };
    let links = [
        link(0, "/Dest [41 0 R /Fit]"),
        link(10, "/Dest [45 0 R /Fit]"),
        link(20, "/A << /S /GoTo /D [41 0 R /Fit] >>"),
        link(30, "/A << /S /GoTo /D [4 0 R /Fit] /SD [41 0 R /Fit] >>"),
        link(40, "/Dest (s1)"),
        // An element that is its own kid.
        link(50, "/Dest [46 0 R /Fit]"),
        // The page of the second link.
        link(60, "/Dest [5 0 R /Fit]"),
    ];
    let input = file(
        "/StructTreeRoot 40 0 R /Names << /Dests << /Names [(s1) [41 0 R /Fit]] >> >>",
        &[
            "/StructParents 0",
            &format!("/StructParents 1 /Annots [{}]", links.concat()),
            "/StructParents 2",
        ],
        &[
            (
                40,
                "<< /Type /StructTreeRoot /K [41 0 R 42 0 R 45 0 R 46 0 R] /ParentTree 44 0 R >>"
                    .into(),
            ),
            (41, element(40, 3)),
            (42, element(40, 4)),
            (43, element(45, 5)),
            (44, "<< /Nums [0 [41 0 R] 1 [42 0 R] 2 [43 0 R]] >>".into()),
            (
                45,
                "<< /Type /StructElem /S /Sect /P 40 0 R /K [43 0 R] >>".into(),
            ),
            (
                46,
                "<< /Type /StructElem /S /Sect /P 40 0 R /K [46 0 R] >>".into(),
            ),
        ],
    );
    write(&d, "a.pdf", &file("", &[""], &[]));
    write(&d, "b.pdf", &input);
    let spoken = |out: &Document| {
        let mut all = texts(out);
        all.retain(|text| text.starts_with("page "));
        all
    };

    let (out, _) = join(&d, &["a.pdf", "b.pdf"]);
    let to = [
        Some(2),
        Some(4),
        Some(2),
        Some(3),
        Some(2),
        Some(2),
        Some(4),
    ];
    assert_eq!(annots_dest(&out, 3), to);
    assert_eq!(spoken(&out), [""; 0]);

    let (out, _) = join(&d, &["a.pdf", "-sPageList=2", "b.pdf"]);
    let last = out.page_count();
    let to = [None, None, None, Some(last), None, None, None];
    assert_eq!(annots_dest(&out, last), to);
    assert_eq!(spoken(&out), [""; 0]);

    let (out, _) = join(&d, &["-sPageList=3,even:4-", "b.pdf"]);
    let to = [None, None, None, Some(2), None, None, Some(1)];
    assert_eq!(annots_dest(&out, 2), to);
    let element = items(&out, annots(&out, 2)[1].get(b"Dest"));
    let element = dict(&out, element.first());
    assert_eq!(
        element.get(b"S").and_then(Object::as_name),
        Some(&b"Sect"[..])
    );
    let mut both = spoken(&out);
    both.sort();
    assert_eq!(both, ["page 2", "page 3"]);
}

/// In a later input `/P` of the target of an embedded go-to action becomes the number of its page
/// in the output, given by an integer or by a name, and an integer `/A` the place in `/Annots` as
/// written: the null item and the annotation without `/Subtype` before it are gone. Where the page,
/// the name or the annotation did not come, the action goes.
#[test]
fn attachments_of_a_later_input_are_found_by_their_page() {
    let d = dir("join-gotoe-later");
    let action = |target: &str| format!("/A << /S /GoToE /D [2 /Fit] /T {target} >>");
    let place = Object::Int(0);
    let note = Object::Str(b"note".to_vec());
    let links = [
        (
            Some(&place),
            action("<< /R /C /P 2 /A 2 /T << /R /C /P 2 /A 2 >> >>"),
        ),
        (Some(&place), action("30 0 R")),
        (Some(&place), action("30 0 R")),
        (Some(&place), action("<< /R /C /P (third) /A 2 >>")),
        (Some(&note), action("<< /R /C /P 2 /A (note) >>")),
        (None, action("<< /R /C /P 0 /A 0 >>")),
        (None, action("<< /R /C /P (first) /A 0 >>")),
        (None, action("<< /R /C /P (none) /A 0 >>")),
        (None, action("<< /R /C /P 2 /A 1 >>")),
    ];
    let annots_of: String = links.iter().map(|(_, keys)| link(0, keys)).collect();
    let attachment = "<< /Type /Annot /Subtype /FileAttachment /Rect [0 20 10 30] /NM (note) \
                      /FS << /Type /Filespec /F (a.pdf) >> >>";
    let input = file(
        "/Names << /Dests << /Names [(first) [3 0 R /Fit] (third) [5 0 R /Fit]] >> >>",
        &[
            "",
            &format!("/Annots [{annots_of}]"),
            &format!("/Annots [null << /Type /Annot /Rect [0 0 8 10] >> {attachment}]"),
        ],
        &[(30, "<< /R /C /P 2 /A 2 >>".into())],
    );
    write(&d, "a.pdf", &file("", &["", "", ""], &[]));
    write(&d, "b.pdf", &input);
    let (out, err) = join(&d, &["-sPageList=2-3", "a.pdf", "b.pdf"]);
    assert_eq!(out.page_count(), 4);
    assert!(err.contains("removed from links: 4"), "{err}");
    let kept = annots(&out, 4);
    assert_eq!(kept.len(), 1, "the attachment alone");
    for (link, (found, _)) in annots(&out, 3).iter().zip(&links) {
        let action = at(&out, link.get(b"A"));
        let target = action.as_dict().map(|action| dict(&out, action.get(b"T")));
        assert_eq!(target.as_ref().and_then(|target| target.get(b"A")), *found);
        let Some(target) = target else { continue };
        // Page 4 from 0.
        assert_eq!(target.get(b"P"), Some(&Object::Int(3)));
        if let Some(Object::Dict(deeper)) = target.get(b"T") {
            assert_eq!(deeper.get(b"P"), Some(&Object::Int(2)));
        }
    }
}

/// Annotations that refuse the read of a page do not refuse the join: as gs, they are left out
/// with a line, and the link beside them comes along. A widget that is not shown comes as before.
///
#[test]
fn broken_annotations_of_a_later_input_are_left_out() {
    let d = dir("join-broken-annots");
    write(&d, "a.pdf", &file("", &[""], &[]));
    let field = "shown widgets without /FT or /T in their field left out: 1";
    for (name, subtype, keys, line) in [
        (
            "nosubtype",
            "",
            "/Contents (c)",
            "annotations without /Subtype left out: 1",
        ),
        ("noft", "/Subtype /Widget", "/F 4 /T (a)", field),
        ("not", "/Subtype /Widget", "/F 4 /FT /Tx", field),
        ("hidden", "/Subtype /Widget", "/F 2 /T (a)", ""),
    ] {
        let input = file(
            "/AcroForm << /Fields [20 0 R] >>",
            &[&format!(
                "/Annots [20 0 R {}]",
                link(9, "/Dest [3 0 R /Fit]")
            )],
            &[(
                20,
                format!("<< /Type /Annot {subtype} /Rect [0 0 8 10] {keys} >>"),
            )],
        );
        write(&d, "b.pdf", &input);
        let (out, err) = join(&d, &["a.pdf", "b.pdf"]);
        let found = annots(&out, 2);
        let last = found.last().and_then(|link| link.get(b"Dest").cloned());
        assert_eq!(
            last.and_then(|dest| page_of(&out, &dest)),
            Some(2),
            "{name}"
        );
        let left = !line.is_empty();
        assert_eq!(found.len(), 2 - usize::from(left), "{name}");
        assert_eq!(err.contains("left out"), left, "{name}: {err}");
        assert!(err.contains(line), "{name}: {err}");
        if subtype.is_empty() {
            continue;
        }
        assert_eq!(!out.catalog().contains_key(b"AcroForm"), left, "{name}");
    }
}

/// The trees of `/Names` that a later input does not bring are named, once an input.
#[test]
fn other_name_trees_of_a_later_input_are_named() {
    let d = dir("join-othernames");
    let tree = "<< /Names [(x) << /Type /Rendition /S /MR >>] >>";
    write(
        &d,
        "a.pdf",
        &file(
            &format!("/Names << /Renditions {tree} /IDS null /Dests << /Names [] >> >>"),
            &["", ""],
            &[],
        ),
    );
    let (out, err) = join(&d, &["a.pdf", "a.pdf"]);
    assert_eq!(out.page_count(), 4);
    let names = "trees of /Names that are not carried: /Renditions\n";
    assert_eq!(err.matches(names).count(), 1, "{err}");
}

/// The pages of the output by the `/Mark` of [`marked`].
fn marks(doc: &Document) -> Vec<i64> {
    let mark = |n| page(doc, n).0.get(b"Mark").and_then(Object::as_int);
    (1..=doc.page_count())
        .map(|n| mark(n).expect("a mark"))
        .collect()
}

/// [`file`], each page with its number as `/Mark`.
fn marked(catalog: &str, pages: &[&str], more: &[(usize, String)]) -> Vec<u8> {
    let keys = pages.iter().enumerate();
    let keys: Vec<String> = keys
        .map(|(at, keys)| format!("/Mark {} {keys}", at + 1))
        .collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    file(catalog, &keys, more)
}

/// Three pages with fields: page 1 has `name`, `grp.a` and a widget of `two`, page 2 `grp.b`, page 3
/// the other widget of `two`.
fn form(catalog: &str, page: &str) -> Vec<u8> {
    let shown = |x, keys: &str| widget(x, &format!("/AP << /N 20 0 R >> {keys}"));
    let more = [
        (10, shown(0, "/FT /Tx /T (name) /V (x) /P 3 0 R")),
        (11, shown(20, "/Parent 13 0 R /T (a) /P 3 0 R")),
        (12, shown(0, "/Parent 13 0 R /T (b) /P 4 0 R")),
        (13, "<< /FT /Tx /T (grp) /Kids [11 0 R 12 0 R] >>".into()),
        (
            14,
            "<< /FT /Tx /T (two) /V (y) /Kids [15 0 R 16 0 R] >>".into(),
        ),
        (15, shown(40, "/Parent 14 0 R /P 3 0 R")),
        (16, shown(0, "/Parent 14 0 R /P 5 0 R")),
        (
            20,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << >>",
                "1 0 0 rg 0 0 9 9 re f",
            ),
        ),
        (
            22,
            "<< /Fields [10 0 R 13 0 R 14 0 R] /CO [14 0 R] >>".into(),
        ),
    ];
    let pages = [
        &format!("/Annots [10 0 R 11 0 R 15 0 R] {page}"),
        "/Annots [12 0 R]",
        "/Annots [16 0 R]",
    ];
    marked(&format!("/AcroForm 22 0 R {catalog}"), &pages, &more)
}

/// Three pages: links between them, a name and a bookmark of pages 2 and 3, labels from 7, and on
/// page 3 a note with its popup and a reply.
fn runs() -> Vec<u8> {
    let note = |x: u32, keys: &str| {
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [{x} 20 {} 28] /P 5 0 R {keys} >>",
            x + 8
        )
    };
    let more = [
        (10, link(0, "/Dest [5 0 R /Fit]")),
        (11, link(10, "/Dest (n3)")),
        (
            12,
            link(
                20,
                "/A << /S /GoToE /D [2 /Fit] /T << /R /C /P 2 /A 0 >> >>",
            ),
        ),
        (13, link(0, "/Dest [4 0 R /Fit]")),
        (14, link(10, "/Dest (n2)")),
        (15, link(20, "/Dest [5 0 R /Fit]")),
        (16, note(20, "/Popup 17 0 R")),
        (
            17,
            "<< /Type /Annot /Subtype /Popup /Rect [60 60 90 90] /Parent 16 0 R >>".into(),
        ),
        (18, note(40, "/IRT 16 0 R")),
        (30, "<< /First 31 0 R /Last 32 0 R /Count 2 >>".into()),
        (
            31,
            "<< /Title (two) /Parent 30 0 R /Next 32 0 R /Dest [4 0 R /Fit] >>".into(),
        ),
        (
            32,
            "<< /Title (three) /Parent 30 0 R /Prev 31 0 R /Dest [5 0 R /Fit] >>".into(),
        ),
        (
            40,
            "<< /Names [(n2) [4 0 R /Fit] (n3) [5 0 R /Fit]] >>".into(),
        ),
    ];
    marked(
        "/Outlines 30 0 R /Names << /Dests 40 0 R >> /PageLabels << /Nums [0 << /S /D /St 7 >>] >>",
        &[
            "",
            "/Annots [10 0 R 11 0 R 12 0 R]",
            "/Annots [13 0 R 14 0 R 15 0 R 16 0 R 17 0 R 18 0 R]",
        ],
        &more,
    )
}

/// A page that a list of the first input takes after a later one is the page itself, with its
/// fields, links, names and bookmarks.
#[test]
fn a_page_taken_after_a_later_one_is_moved() {
    let d = dir("pw-moved");
    write(&d, "form.pdf", &form("", ""));
    let list = "-sPageList=3,even:4-";
    let (out, err) = join(&d, &[list, "form.pdf"]);
    assert_eq!(marks(&out), [3, 2]);
    let field = fields(&out).into_iter().find(|(name, _)| name == "grp.b");
    assert_eq!(widgets(&out, 2), [field.expect("grp.b").1]);
    let told: Vec<&str> = err.lines().filter(|l| l.contains("page_widgets")).collect();
    assert_eq!(told.len(), 1, "{err}");
    assert!(told[0].contains("removed page 1 "), "{err}");

    write(&d, "runs.pdf", &runs());
    let (out, _) = join(&d, &[list, "runs.pdf"]);
    assert_eq!(marks(&out), [3, 2]);
    assert_eq!(annots_dest(&out, 1)[..3], [Some(2), Some(2), Some(1)]);
    assert_eq!(annots_dest(&out, 2)[..2], [Some(1), Some(1)]);
    let action = dict(&out, annots(&out, 2)[2].get(b"A"));
    let target = dict(&out, action.get(b"T"));
    assert_eq!(target.get(b"P"), Some(&Object::Int(0)));
    let marks = outline(&out)
        .into_iter()
        .map(|(_, title, page, _)| (title, page));
    let expected = [("two".to_owned(), Some(2)), ("three".to_owned(), Some(1))];
    assert_eq!(marks.collect::<Vec<_>>(), expected);
    for (name, to) in [(b"n2", 2), (b"n3", 1)] {
        let dest = lookup(&out, b"Dests", name).expect("a name");
        assert_eq!(page_of(&out, &dest), Some(to));
    }
    let shown: Vec<i64> = labels(&out).expect("labels").iter().map(|l| l.2).collect();
    assert_eq!(shown, [9, 8]);
}

/// No page leaves, only the order changes, and a page number in place of the page is one of the
/// input.
#[test]
fn a_list_can_change_the_order_alone() {
    let d = dir("pw-order");
    let keys = |page: u32| format!("/Annots [{}]", link(0, &format!("/Dest [{page} /Fit]")));
    write(&d, "a.pdf", &marked("", &[&keys(1), &keys(0)], &[]));
    let (out, _) = join(&d, &["-sPageList=2,odd:3-", "a.pdf"]);
    assert_eq!(marks(&out), [2, 1]);
    assert_eq!(annots_dest(&out, 1), [Some(2)]);
    assert_eq!(annots_dest(&out, 2), [Some(1)]);
}

/// The boxes and the rotation come with the page from the nodes above it, and none from the node
/// it goes into (ISO 32000-2, 7.7.3.4).
#[test]
fn a_page_keeps_what_its_nodes_give() {
    let d = dir("pw-nodes");
    // Each of the pages 2 and 3 in a node of its own.
    let tree = |second: &str, third: &str| {
        let node = |page: u32, keys: &str| {
            format!("<< /Type /Pages /Parent 2 0 R /Kids [{page} 0 R] /Count 1 {keys} >>")
        };
        let page = |node: u32| format!("<< /Type /Page /Parent {node} 0 R >>");
        raw_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R 6 0 R 7 0 R] /Count 3 /MediaBox [0 0 100 100] >>".into(),
            page(2),
            page(6),
            page(7),
            node(4, second),
            node(5, third),
        ])
    };
    let own = "/MediaBox [0 0 140 60] /CropBox [5 5 90 50] /Rotate 90 /Resources << >>";
    let frames = |doc: &Document, n: usize| {
        let page = doc.page(n).expect("page").expect("reads");
        (page.media_box(), page.crop_box(), page.rotate())
    };
    for (name, bytes) in [("second.pdf", tree(own, "")), ("third.pdf", tree("", own))] {
        write(&d, name, &bytes);
        let input = open(&bytes);
        for (list, pages) in [
            ("-sPageList=3,even:4-", &[3, 2][..]),
            ("-sPageList=1-3,5-", &[1, 2, 3, 3]),
        ] {
            let (out, _) = join(&d, &[list, name]);
            assert_eq!(out.page_count(), pages.len());
            for (at, page) in pages.iter().enumerate() {
                assert_eq!(frames(&out, at + 1), frames(&input, *page), "{name} {list}");
            }
        }
    }
}

/// A page taken again has fields of its own under a free name, as in a later input; the other
/// lists of the form keep the originals.
#[test]
fn a_page_taken_again_has_its_own_fields() {
    let d = dir("pw-again-fields");
    write(&d, "form.pdf", &form("", ""));
    let list = "-sPageList=1-3,5-";
    let (out, err) = join(&d, &[list, "form.pdf"]);
    assert_eq!(marks(&out), [1, 2, 3, 3]);
    let named = |out: &Document, name: &str| {
        let found = fields(out).into_iter().find(|(own, _)| own == name);
        found.unwrap_or_else(|| panic!("no field {name}")).1
    };
    let (first, second) = (named(&out, "two"), named(&out, "two_2"));
    let own = widgets(&out, 4);
    let copy = dict(&out, Some(&Object::Ref(second)));
    assert_eq!(items(&out, copy.get(b"Kids")), [Object::Ref(own[0])]);
    assert_eq!(copy.get(b"V"), Some(&Object::Str(b"y".to_vec())));
    let shown = dict(&out, Some(&Object::Ref(own[0])));
    assert_eq!(shown.get(b"P"), Some(&Object::Ref(page(&out, 4).1)));
    let all = fields(&out);
    let kids = items(&out, dict(&out, Some(&Object::Ref(first))).get(b"Kids"));
    let on_first = [widgets(&out, 1)[2], widgets(&out, 3)[0]].map(Object::Ref);
    assert_eq!((kids, all.len()), (on_first.to_vec(), 6));
    let acro = dict(&out, out.catalog().get(b"AcroForm"));
    assert_eq!(items(&out, acro.get(b"CO")), [Object::Ref(first)]);
    let told = "Warning: pdfwrite.join_fields: ";
    let line = err.lines().find(|line| line.starts_with(told));
    let line = line.expect("a line");
    assert!(
        line.ends_with(": 1, the first \"two\" to \"two_2\""),
        "{line}"
    );

    // The appearances are painted on both.
    let (out, err) = join(&d, &["-dPreserveAnnots=false", list, "form.pdf"]);
    assert!(!err.contains(told), "{err}");
    for n in [3, 4] {
        assert_eq!(widgets(&out, n), []);
        let resources = dict(&out, page(&out, n).0.get(b"Resources"));
        let forms = dict(&out, resources.get(b"XObject"));
        let boxes = forms
            .iter()
            .map(|(_, form)| dict(&out, Some(form)).get(b"BBox").cloned());
        let own = Object::Array([0, 0, 9, 9].map(Object::Int).to_vec());
        assert_eq!(boxes.collect::<Vec<_>>(), [Some(own)], "page {n}");
    }
}

/// A name that an action uses in vain is given to no copy, and a later input finds the names of
/// the copies taken.
#[test]
fn names_of_copies_are_taken_for_a_later_input() {
    let d = dir("pw-again-names");
    let reset = "/AA << /O << /S /ResetForm /Fields [(two_2)] >> >>";
    write(&d, "form.pdf", &form("", reset));
    let (out, _) = join(
        &d,
        &[
            "-sPageList=1-3,5-",
            "form.pdf",
            "-sPageList=1-3",
            "form.pdf",
        ],
    );
    assert_eq!(marks(&out), [1, 2, 3, 3, 1, 2, 3]);
    let all = fields(&out);
    let names = all.iter().map(|(name, _)| name.as_str());
    let two: Vec<&str> = names.filter(|name| name.starts_with("two")).collect();
    assert_eq!(two, ["two", "two_3", "two_4"]);
    for (name, pages) in [("two", &[1, 3][..]), ("two_3", &[4]), ("two_4", &[5, 7])] {
        let field = all.iter().find(|(own, _)| own == name).expect("a field").1;
        let kids = items(&out, dict(&out, Some(&Object::Ref(field))).get(b"Kids"));
        let on = |kid: &Object| {
            let on = |n: &usize| widgets(&out, *n).iter().any(|id| Object::Ref(*id) == *kid);
            (1..=out.page_count()).find(on).expect("on a page")
        };
        assert_eq!(kids.iter().map(on).collect::<Vec<_>>(), pages, "{name}");
    }
}

/// The annotations of a page taken again are its own and name each other (ISO 32000-2, 12.5.2);
/// links to it lead to the first.
#[test]
fn a_page_taken_again_has_its_own_annotations() {
    let d = dir("pw-again-notes");
    write(&d, "runs.pdf", &runs());
    let (out, _) = join(&d, &["-sPageList=1-3,5-", "runs.pdf"]);
    assert_eq!(marks(&out), [1, 2, 3, 3]);
    let mut all = Vec::new();
    for n in 1..=4 {
        let list = items(&out, page(&out, n).0.get(b"Annots"));
        all.extend(list.iter().map(|item| item.as_ref_id().expect("an object")));
        if n < 3 {
            continue;
        }
        let own = Some(&Object::Ref(page(&out, n).1));
        let notes = annots(&out, n);
        let (note, popup, reply) = (&notes[3], &notes[4], &notes[5]);
        assert_eq!((note.get(b"P"), reply.get(b"P")), (own, own));
        assert_eq!(note.get(b"Popup"), Some(&list[4]));
        assert_eq!(popup.get(b"Parent"), Some(&list[3]));
        assert_eq!(reply.get(b"IRT"), Some(&list[3]));
        // The third link is one of the page to itself.
        assert_eq!(annots_dest(&out, n)[..3], [Some(2), Some(2), Some(n)]);
    }
    let count = all.len();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), count, "an annotation in two /Annots");
    assert_eq!(annots_dest(&out, 2)[..2], [Some(3), Some(3)]);
    let shown: Vec<i64> = labels(&out).expect("labels").iter().map(|l| l.2).collect();
    assert_eq!(shown, [7, 8, 9, 9]);
}

/// A list as long as the file can leave a page out.
#[test]
fn a_list_as_long_as_the_file_can_leave_a_page_out() {
    let d = dir("pw-again-left");
    write(&d, "runs.pdf", &runs());
    let (out, _) = join(&d, &["-sPageList=1,3,5-", "runs.pdf"]);
    assert_eq!(marks(&out), [1, 3, 3]);
    assert_eq!(lookup(&out, b"Dests", b"n2"), None);
    let dest = lookup(&out, b"Dests", b"n3").expect("n3");
    assert_eq!(page_of(&out, &dest), Some(2));
    let left: Vec<_> = outline(&out).into_iter().map(|item| item.2).collect();
    assert_eq!(left, [None, Some(2)]);
    for n in [2, 3] {
        assert_eq!(annots_dest(&out, n)[..3], [None, None, Some(n)]);
    }
}

/// The pages of a list are of the input's own document, so nothing is refused or lost that a
/// whole copy keeps; the form of a page taken again is no more that of the XFA.
#[test]
fn a_list_keeps_what_the_whole_copy_keeps() {
    let d = dir("pw-again-whole");
    let widget = widget(20, "");
    let bare = "<< /Type /Annot /Rect [0 0 8 10] /Contents (c) >>";
    let hurt = marked(
        "",
        &["", "/Annots [10 0 R 11 0 R]", "/Annots [10 0 R 11 0 R]"],
        &[(10, bare.into()), (11, widget)],
    );
    write(&d, "hurt.pdf", &hurt);
    write(&d, "needs.pdf", &form("/NeedsRendering true", ""));
    let outside = "<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /F (absent.bin) /Length 0 >>\n\
                   stream\n\nendstream";
    let one = "/PieceInfo << /X 10 0 R >>";
    let extfile = marked("", &["", one, one], &[(10, outside.into())]);
    write(&d, "extfile.pdf", &extfile);
    let form = "Warning: pdfwrite.join_form: ";
    for (list, pages) in [
        ("-sPageList=3,even:4-", &[3, 2][..]),
        ("-sPageList=1-3,5-", &[1, 2, 3, 3]),
    ] {
        let again = pages.len() == 4;
        let last = pages.len();
        let (out, _) = join(&d, &[list, "hurt.pdf"]);
        assert_eq!(marks(&out), pages);
        let whole = open(&hurt);
        let mut own = annots(&whole, 2);
        own.iter_mut()
            .for_each(|note| assert!(note.remove(b"P").is_none()));
        assert_eq!(annots(&out, last), own);
        assert_eq!(annots(&out, last - 1), own);

        let (out, _) = join(&d, &[list, "extfile.pdf"]);
        assert_eq!(marks(&out), pages);
        let info = dict(&out, page(&out, last).0.get(b"PieceInfo"));
        let file = dict(&out, info.get(b"X")).get(b"F").cloned();
        assert_eq!(file, Some(Object::Str(b"absent.bin".to_vec())));

        let (out, err) = join(&d, &[list, "needs.pdf"]);
        assert_eq!(marks(&out), pages);
        assert_eq!(out.catalog().contains_key(b"NeedsRendering"), !again);
        assert_eq!(err.contains(form), again, "{err}");
    }
}

/// A form painted again is not of the structure there (ISO 32000-2, 14.7.5.2).
#[test]
fn a_form_of_a_page_taken_again_leaves_the_structure() {
    let d = dir("pw-again-forms");
    let shape = |keys: &str, data: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 9 9] {keys}"),
            data,
        )
    };
    let page = |mark: u32, forms: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Mark {mark} \
             /Resources << /XObject << {forms} >> >> >>"
        )
    };
    let input = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 9 0 R /MarkInfo << /Marked true >> >>"
            .into(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
        page(1, ""),
        page(2, "/A 5 0 R /C 7 0 R"),
        shape("/Resources 8 0 R", "/B Do"),
        shape(
            "/StructParents 0 /Resources << >>",
            "/P << /MCID 0 >> BDC 0 0 5 5 re f EMC",
        ),
        shape("/Resources << >>", "0 0 1 1 re f"),
        "<< /XObject << /B 6 0 R >> >>".into(),
        "<< /Type /StructTreeRoot /K 10 0 R /ParentTree << /Nums [0 [10 0 R]] >> >>".into(),
        "<< /Type /StructElem /S /P /P 9 0 R /Pg 4 0 R \
         /K << /Type /MCR /Pg 4 0 R /Stm 6 0 R /MCID 0 >> >>"
            .into(),
    ]);
    write(&d, "a.pdf", &input);
    let (out, _) = join(&d, &["-sPageList=1-2,4-", "a.pdf"]);
    assert_eq!(marks(&out), [1, 2, 2]);
    let below = |holder: &Dict, name: &[u8]| {
        let resources = dict(&out, holder.get(b"Resources"));
        let forms = dict(&out, resources.get(b"XObject"));
        forms.get(name).and_then(Object::as_ref_id).expect("a form")
    };
    let nested = |n: usize| {
        let outer = below(&self::page(&out, n).0, b"A");
        below(&dict(&out, Some(&Object::Ref(outer))), b"B")
    };
    let (first, second) = (nested(2), nested(3));
    let form = |id| dict(&out, Some(&Object::Ref(id)));
    assert!(form(first).contains_key(b"StructParents"));
    assert!(!form(second).contains_key(b"StructParents"));
    let data = |id| {
        let form = out.get(id).expect("reads").expect("a form");
        let Body::Stream(form) = &form.body else {
            panic!("no stream");
        };
        let (mut data, mut work) = (Vec::new(), ifpdf_model::filter::Work::new(1000));
        out.decode(form, 1000, &mut work, |part| data.extend_from_slice(part))
            .expect("decodes");
        data
    };
    assert_eq!(data(first), data(second));
    let root = dict(&out, out.catalog().get(b"StructTreeRoot"));
    let element = dict(&out, root.get(b"K"));
    let content = dict(&out, element.get(b"K"));
    assert_eq!(content.get(b"Stm"), Some(&Object::Ref(first)));
    assert_eq!(
        content.get(b"Pg").or(element.get(b"Pg")),
        Some(&Object::Ref(self::page(&out, 2).1))
    );
    // One that leads to none stays shared.
    let other = |n| below(&self::page(&out, n).0, b"C");
    assert_eq!(other(2), other(3));
}
