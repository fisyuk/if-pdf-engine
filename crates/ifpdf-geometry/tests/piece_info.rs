//! T6 `piece_info_tree`: the raw tree of a page's `/PieceInfo`, its streams and forms, and its
//! bounds.
mod support;

use ifpdf_geometry::{
    Error, FormPaths, Node, TreeLimits, TreeOptions, form_piece_info, piece_info,
};
use ifpdf_model::Document;
use support::{open, stream};

/// The data of the stream behind `/Data`.
const DATA: &[u8] = b"private bytes of an application, as stored";

fn page_with(piece: &str, rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] {piece} >>").into_bytes(),
    ];
    objects.extend(rest);
    open(&objects)
}

/// Objects 4 on: the data dictionary, a shared object, a cycle, a Flate stream, a form and the
/// form it invokes; then a form whose `/PieceInfo` is the page's own (11) and a form without one
/// (12), for `form_piece_info`.
fn document() -> Document {
    let mut flate = format!(
        "<< /Filter /FlateDecode /Length {} >>\nstream\n",
        ifpdf_cos::testing::zlib(DATA).len()
    )
    .into_bytes();
    flate.extend(ifpdf_cos::testing::zlib(DATA));
    flate.extend_from_slice(b"\nendstream");
    page_with(
        "/PieceInfo << /App 4 0 R >>",
        vec![
            b"<< /LastModified (D:20261218120000Z) /Private << /Dict << /A 1 /B -2.5 >> \
               /Arr [1 2.5 (str) /N#20ame] /Again 5 0 R /Twice 5 0 R /Cycle 6 0 R \
               /Missing 99 0 R /Data 8 0 R /Form 9 0 R >> >>"
                .to_vec(),
            b"<< /Shared true >>".to_vec(),
            b"<< /Next 7 0 R >>".to_vec(),
            b"<< /Back 6 0 R >>".to_vec(),
            flate,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 300 200] /Matrix [1 0 0 1 5 5] \
                 /Resources << /XObject << /N 10 0 R >> >>",
                b"q 2 0 0 2 10 10 cm 0 0 m 100 0 l 100 50 l h n Q /N Do",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                b"0 0 m 0 100 100 100 100 0 c S",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /PieceInfo << /App 4 0 R >>",
                b"0 0 1 1 re f",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
                b"0 0 1 1 re f",
            ),
        ],
    )
}

/// The node under `key` of a dictionary, through a followed reference.
fn get<'a>(node: &'a Node, key: &[u8]) -> &'a Node {
    let node = match node {
        Node::Object { node, .. } => node,
        other => other,
    };
    let entries = match node {
        Node::Dict(entries) => entries,
        Node::Stream { dict, .. } => dict,
        other => panic!("not a dictionary: {other:?}"),
    };
    &entries
        .iter()
        .find(|(name, _)| name == key)
        .unwrap_or_else(|| panic!("no key {}", String::from_utf8_lossy(key)))
        .1
}

fn form(node: &Node) -> Option<&FormPaths> {
    match node {
        Node::Object { node, .. } => form(node),
        Node::Stream { form, .. } => form.as_ref(),
        _ => None,
    }
}

fn read(doc: &Document, limits: TreeLimits) -> ifpdf_geometry::PieceInfo {
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = TreeOptions::default();
    options.limits = limits;
    piece_info(doc, &page, &options).expect("a tree")
}

fn cuts(warnings: &[ifpdf_geometry::Warning], code: &str) -> Vec<String> {
    warnings
        .iter()
        .filter(|w| w.code == code)
        .map(|w| w.text.clone())
        .collect()
}

#[test]
fn piece_info_tree() {
    let doc = document();
    let found = read(&doc, TreeLimits::default());
    assert!(found.warnings.is_empty(), "{:?}", found.warnings);
    let tree = found.tree.as_ref().expect("a /PieceInfo");
    let data = get(tree, b"App");
    assert!(matches!(data, Node::Object { id: [4, 0], .. }));
    assert_eq!(
        get(data, b"LastModified"),
        &Node::String(b"D:20261218120000Z".to_vec())
    );
    let private = get(data, b"Private");
    // Keys in byte order.
    let Node::Dict(entries) = private else {
        panic!("a dictionary")
    };
    let keys: Vec<&[u8]> = entries.iter().map(|(k, _)| k.as_slice()).collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    assert_eq!(
        get(private, b"Dict"),
        &Node::Dict(vec![
            (b"A".to_vec(), Node::Int(1)),
            (b"B".to_vec(), Node::Real(-2.5))
        ])
    );
    assert_eq!(
        get(private, b"Arr"),
        &Node::Array(vec![
            Node::Int(1),
            Node::Real(2.5),
            Node::String(b"str".to_vec()),
            Node::Name(b"N ame".to_vec()),
        ])
    );
    // Referenced twice: the object, then seen.
    assert_eq!(
        get(private, b"Again"),
        &Node::Object {
            id: [5, 0],
            node: Box::new(Node::Dict(vec![(b"Shared".to_vec(), Node::Bool(true))]))
        }
    );
    assert_eq!(get(private, b"Twice"), &Node::Seen([5, 0]));
    // A cycle ends.
    let cycle = get(private, b"Cycle");
    assert_eq!(get(get(cycle, b"Next"), b"Back"), &Node::Seen([6, 0]));
    assert_eq!(get(private, b"Missing"), &Node::Null);
    // The Flate stream's data is the source bytes.
    let Node::Object { node, .. } = get(private, b"Data") else {
        panic!("an object")
    };
    let Node::Stream {
        data, form: paths, ..
    } = &**node
    else {
        panic!("a stream")
    };
    assert_eq!(data.as_deref(), Some(DATA));
    assert!(paths.is_none());
    // The form: its ring through `cm` and `/Matrix`, then the nested form's curve.
    let paths = form_of(get(private, b"Form"));
    assert_eq!(paths.matrix, [1.0, 0.0, 0.0, 1.0, 5.0, 5.0]);
    assert_eq!(paths.bbox, Some([0.0, 0.0, 300.0, 200.0]));
    assert_eq!(paths.paths.len(), 2);
    let ring = &paths.paths[0];
    assert_eq!(ring.op.operator, b"n");
    assert_eq!(ring.op.clip, None);
    assert_eq!(ring.subpaths.len(), 1);
    assert!(ring.subpaths[0].closed);
    assert_eq!(
        ring.subpaths[0].points,
        vec![[15.0, 15.0], [215.0, 15.0], [215.0, 115.0]]
    );
    let curve = &paths.paths[1];
    assert_eq!(curve.op.operator, b"S");
    assert_eq!(curve.subpaths.len(), 1);
    let line = &curve.subpaths[0].points;
    assert!(!curve.subpaths[0].closed);
    let t = TreeOptions::default().tolerance;
    let control = [[5.0, 5.0], [5.0, 105.0], [105.0, 105.0], [105.0, 5.0]];
    assert_eq!(line.first(), Some(&control[0]));
    assert_eq!(line.last(), Some(&control[3]));
    for at in 0..=1000 {
        let s = f64::from(at) / 1000.0;
        let r = 1.0 - s;
        let w = [r * r * r, 3.0 * r * r * s, 3.0 * r * s * s, s * s * s];
        let p = [0, 1].map(|axis| (0..4).map(|i| w[i] * control[i][axis]).sum::<f64>());
        let near = line
            .windows(2)
            .map(|pair| to_segment(p, pair[0], pair[1]))
            .fold(f64::INFINITY, f64::min);
        assert!(near <= t, "a sample {near} pt from the curve's polyline");
    }

    // Bounds.
    let limits = |change: &dyn Fn(&mut TreeLimits)| {
        let mut limits = TreeLimits::default();
        change(&mut limits);
        limits
    };
    let few = read(&doc, limits(&|l| l.nodes = 10));
    assert!(contains_cut(few.tree.as_ref().expect("a tree")));
    assert_eq!(cuts(&few.warnings, "geometry.tree_cut").len(), 1);
    let no_forms = read(&doc, limits(&|l| l.forms = 0));
    let private = get(
        get(no_forms.tree.as_ref().expect("a tree"), b"App"),
        b"Private",
    );
    assert!(form(get(private, b"Form")).is_none(), "no paths");
    assert_eq!(
        cuts(&no_forms.warnings, "geometry.tree_cut"),
        ["the raw tree of /PieceInfo is cut at the forms bound"]
    );
    let small = read(&doc, limits(&|l| l.stream = 20));
    let private = get(
        get(small.tree.as_ref().expect("a tree"), b"App"),
        b"Private",
    );
    assert!(form(get(private, b"Form")).is_none(), "no paths");
    assert!(!cuts(&small.warnings, "geometry.stream").is_empty());
    let points = read(&doc, limits(&|l| l.points = 10));
    assert_eq!(
        cuts(&points.warnings, "geometry.tree_cut"),
        ["the raw tree of /PieceInfo is cut at the points bound"]
    );
    let operators = read(&doc, limits(&|l| l.operators = 3));
    assert_eq!(
        cuts(&operators.warnings, "geometry.tree_cut"),
        ["the raw tree of /PieceInfo is cut at the operators bound"]
    );
    // A chain of 12 forms each invoking the next twice: 4 095 walks, stopped at `forms`.
    let mut chain = vec![b"<< /Private 5 0 R >>".to_vec()];
    for at in 0..12u32 {
        let (content, resources) = if at < 11 {
            (
                &b"/N Do /N Do"[..],
                format!("/Resources << /XObject << /N {} 0 R >> >>", at + 6),
            )
        } else {
            (&b"0 0 m 1 1 l S"[..], String::new())
        };
        chain.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] {resources}"),
            content,
        ));
    }
    let fan = page_with("/PieceInfo << /App 4 0 R >>", chain);
    let found = read(&fan, TreeLimits::default());
    assert_eq!(
        cuts(&found.warnings, "geometry.tree_cut"),
        ["the raw tree of /PieceInfo is cut at the forms bound"]
    );
    // A page without /PieceInfo.
    let bare = page_with("", Vec::new());
    assert_eq!(read(&bare, TreeLimits::default()).tree, None);
}

fn form_of(node: &Node) -> &FormPaths {
    form(node).expect("form paths")
}

fn contains_cut(node: &Node) -> bool {
    match node {
        Node::Cut => true,
        Node::Array(items) => items.iter().any(contains_cut),
        Node::Dict(entries) | Node::Stream { dict: entries, .. } => {
            entries.iter().any(|(_, node)| contains_cut(node))
        }
        Node::Object { node, .. } => contains_cut(node),
        _ => false,
    }
}

fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx * dx + dy * dy;
    let s = if len == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0.0, 1.0)
    };
    (p[0] - a[0] - s * dx).hypot(p[1] - a[1] - s * dy)
}

/// The paths of the form under `/App /Private` of a page whose `/PieceInfo` is
/// `<< /App << /Private 4 0 R >> >>`.
fn private_form(found: &ifpdf_geometry::PieceInfo) -> Option<&FormPaths> {
    let tree = found.tree.as_ref().expect("a tree");
    form(get(get(tree, b"App"), b"Private"))
}

/// A form of 100 painted paths (300 operators) is cut where the operators it keeps reach
/// `TreeLimits::data` (4 KiB), not held whole.
#[test]
fn a_long_form_is_cut() {
    let content = b"0 0 m 1 1 l S\n".repeat(100);
    let doc = page_with(
        "/PieceInfo << /App << /Private 4 0 R >> >>",
        vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
            &content,
        )],
    );
    let mut limits = TreeLimits::default();
    limits.data = 4 << 10;
    let found = read(&doc, limits);
    assert_eq!(
        cuts(&found.warnings, "geometry.tree_cut"),
        ["the raw tree of /PieceInfo is cut at the data bound"]
    );
    let paths = private_form(&found).expect("form paths");
    assert!(!paths.paths.is_empty());
    assert!(paths.paths.len() < 100, "{}", paths.paths.len());
}

/// With `TreeLimits::depth` raised to 10^4, a chain of 10^4 references is walked to 256 levels
/// at most, on a stack of 2 MiB.
#[test]
fn a_deep_chain_is_cut_at_256_levels() {
    let chain = (0..10_000u32)
        .map(|at| format!("<< /N {} 0 R >>", at + 5).into_bytes())
        .collect();
    let doc = page_with("/PieceInfo << /App 4 0 R >>", chain);
    let walk = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let mut limits = TreeLimits::default();
            limits.depth = 10_000;
            let found = read(&doc, limits);
            // The levels: the dictionary of /PieceInfo, then each object and its dictionary.
            let mut levels = 0;
            let mut node = found.tree.as_ref();
            while let Some(at) = node {
                node = match at {
                    Node::Object { node, .. } => Some(&**node),
                    Node::Dict(entries) => entries.first().map(|(_, next)| next),
                    _ => break,
                };
                levels += 1;
            }
            (levels, cuts(&found.warnings, "geometry.tree_cut"))
        })
        .expect("a thread");
    let (levels, cut) = walk.join().expect("no overflow");
    assert_eq!(
        cut,
        ["the raw tree of /PieceInfo is cut at the depth bound"]
    );
    assert_eq!(levels, 257, "levels 0 to 256");
}

/// A path whose finite operands overflow through the CTM (scales of 10^18 eighteen times) is
/// dropped with one `geometry.stream` warning; the form's other paths stay.
#[test]
fn a_path_beyond_the_numbers_is_dropped() {
    let big = format!("1{}", "0".repeat(18));
    let content = format!(
        "0 0 m 5 5 l S\nq {}0 0 m 1 1 l S 0 0 m 1 0 1 1 0 1 c S Q\n",
        format!("{big} 0 0 {big} 0 0 cm ").repeat(18)
    );
    let doc = page_with(
        "/PieceInfo << /App << /Private 4 0 R >> >>",
        vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
            content.as_bytes(),
        )],
    );
    let found = read(&doc, TreeLimits::default());
    assert_eq!(cuts(&found.warnings, "geometry.stream").len(), 1);
    let paths = private_form(&found).expect("form paths");
    assert_eq!(paths.paths.len(), 1);
    assert!(
        paths
            .paths
            .iter()
            .flat_map(|path| &path.subpaths)
            .flat_map(|ring| &ring.points)
            .all(|p| p.iter().all(|v| v.is_finite()))
    );
}

/// A form's `/PieceInfo` is walked as a page's, by the same walk and defaults; a form without
/// one has no tree; an object that is not a stream, or is missing, is refused.
///
#[test]
fn form_piece_info_tree() {
    let doc = document();
    let options = TreeOptions::default();
    let page = doc.page(1).expect("page 1").expect("page");
    let of_page = piece_info(&doc, &page, &options).expect("the page tree");
    let of_form = form_piece_info(&doc, [11, 0], &options).expect("the form tree");
    assert!(of_page.tree.is_some());
    assert_eq!(of_form.tree, of_page.tree);
    assert_eq!(of_form.warnings, of_page.warnings);
    let bare = form_piece_info(&doc, [12, 0], &options).expect("a form without one");
    assert!(bare.tree.is_none());
    for object in [[1, 0], [99, 0], [11, 70000]] {
        let refused = form_piece_info(&doc, object, &options);
        assert!(matches!(refused, Err(Error::Options(_))), "{object:?}");
    }
}

/// A stream with 1 MiB in the middle of its chain and nothing at the end spends the middle from
/// `TreeLimits::data`: with room for two, the third is cut.
#[test]
fn a_large_middle_of_a_chain_is_charged() {
    const MIB: usize = 1 << 20;
    // 1 MiB of spaces by runs of 128, then the end of the hexadecimal data.
    let data = format!("{}003E80>", "8120".repeat(MIB / 128));
    let chain = stream(
        "/Filter [/ASCIIHexDecode /RunLengthDecode /ASCIIHexDecode]",
        data.as_bytes(),
    );
    let doc = page_with(
        "/PieceInfo << /App << /Private [4 0 R 5 0 R 6 0 R] >> >>",
        vec![chain.clone(), chain.clone(), chain],
    );
    let mut limits = TreeLimits::default();
    limits.data = 5 * MIB / 2;
    let found = read(&doc, limits);
    let texts: Vec<_> = found.warnings.iter().map(|w| w.text.as_str()).collect();
    assert_eq!(
        texts,
        ["the raw tree of /PieceInfo is cut at the data bound"]
    );
}

/// A `/XObject` dictionary of more than 1 024 items is held and counts in `TreeLimits::data`: 20
/// forms with one of 1 100 pairs each pass a small `data` with one warning, the paths before it
/// there; with 1 000 pairs nothing is counted. So does one of more than 64 KiB of strings.
///
#[test]
fn heavy_dictionaries_of_forms_are_charged() {
    let paths = |pairs: usize, text: usize| {
        let mut rest = Vec::new();
        let forms: String = (0..20)
            .map(|at| format!("/F{at:02} {} 0 R ", 7 + 2 * at))
            .collect();
        rest.push(format!("<< /App << {forms} >> >>").into_bytes());
        rest.push(b"<< /None true >>".to_vec());
        rest.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 9 9]",
            b"0 0 m 5 5 l S",
        ));
        for at in 0..20 {
            rest.push(stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 9 9] \
                     /Resources << /XObject {} 0 R >>",
                    8 + 2 * at
                ),
                b"0 0 m 9 9 l S /X1 Do",
            ));
            let named: String = (0..pairs).map(|at| format!("/X{at} 6 0 R ")).collect();
            rest.push(format!("<< {named} /T ({}) >>", "t".repeat(text)).into_bytes());
        }
        let doc = page_with("/PieceInfo 4 0 R", rest);
        let mut limits = TreeLimits::default();
        limits.data = 1 << 20;
        let found = read(&doc, limits);
        let app = get(found.tree.as_ref().expect("a tree"), b"App");
        let paths: Vec<usize> = (0..20)
            .map(|at| {
                let node = get(app, format!("F{at:02}").as_bytes());
                form(node).expect("a form").paths.len()
            })
            .collect();
        (paths, cuts(&found.warnings, "geometry.tree_cut"))
    };
    assert_eq!(paths(1_000, 1_000), (vec![2; 20], Vec::new()));
    for (pairs, text) in [(1_100, 0), (10, 70_000)] {
        let (found, cut) = paths(pairs, text);
        assert_eq!(cut.len(), 1, "{cut:?}");
        assert!(cut[0].contains("data bound"), "{cut:?}");
        assert_eq!((found[0], found[19]), (2, 1), "{found:?}");
    }
}
