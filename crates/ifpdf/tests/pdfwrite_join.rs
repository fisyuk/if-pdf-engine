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
    let bad = "/Annots [<< /Type /Annot /Rect [0 0 9 9] >>]";
    let hurt = file("", &["/X 10 0 R", bad, ""], &[(10, "<< /V 1e2 >>".into())]);
    write(&d, "hurt.pdf", &hurt);
    write(&d, "plain.pdf", &file("", &[""], &[]));
    let list = "-sPageList=1,3,even:4-";
    for inputs in [&["plain.pdf", list, "hurt.pdf"][..], &[list, "hurt.pdf"]] {
        let (code, err) = attempt(&d, inputs);
        assert_eq!(code, 1, "{err}");
        assert!(err.contains("Error: pdf.malformed: "), "{err}");
        let lines = err.matches("Warning: pdf.repair_number: ").count();
        assert_eq!(lines, 1, "{inputs:?}: {err}");
    }
}
