//! The search of the page a linearized file opens at: a shared key and a shared `/Names` array are
//! compared once, and charged to `Limits::open_items` as often as they are met.
use super::pages;
use crate::steps::{bytes, of};
use crate::{Document, Limits};

/// Two pages 4 and 5 that open at `(name)`, the name tree 10 with these nodes and further objects.
fn file(name: &str, nodes: &[String], extra: &[(u32, String)], open_items: usize) -> Document {
    let kids = crate::steps::refs(20..20 + nodes.len() as u32);
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> >>";
    let mut bodies = vec![
        (
            1,
            format!(
                "<< /Type /Catalog /Pages 2 0 R /Names << /Dests 10 0 R >> /OpenAction ({name}) >>"
            ),
        ),
        (
            2,
            String::from("<< /Type /Pages /Count 2 /Kids [4 0 R 5 0 R] >>"),
        ),
        (4, page.into()),
        (5, page.into()),
        (10, format!("<< /Kids [{kids}] >>")),
    ];
    bodies.extend(nodes.iter().cloned().zip(20..).map(|(node, at)| (at, node)));
    bodies.extend(extra.iter().cloned());
    let limits = Limits {
        open_items,
        ..Limits::default()
    };
    Document::open(bytes(&bodies), &limits).expect("the file opens")
}

fn first(doc: &Document) -> (usize, usize) {
    let (linear, _, copied) = of(|| pages(doc));
    (linear.expect("the pages").first, copied)
}

const OPEN_ITEMS: usize = 16_000_000;

#[test]
fn a_shared_key_is_compared_once() {
    let long = |last: char| format!("{}{last}", "n".repeat(100_000));
    let name = long('x');
    let target = "[5 0 R /Fit]";
    // One string behind a hundred references, one of them through another object.
    let keys = format!("{}8 0 R null ", "9 0 R null ".repeat(99));
    let extra = [(8, String::from("9 0 R")), (9, format!("({})", long('y')))];
    let node = format!("<< /Names [{keys} ({name}) {target}] >>");
    let (page, key) = first(&file(&name, &[node], &extra, OPEN_ITEMS));
    assert_eq!(page, 1);
    // One array behind a hundred nodes, with that key written in it.
    let mut nodes = vec![String::from("<< /Names 7 0 R >>"); 99];
    nodes.push("<< /Names 8 0 R >>".into());
    nodes.push(format!("<< /Names [({name}) {target}] >>"));
    let extra = [
        (8, String::from("7 0 R")),
        (7, format!("[({}) null]", long('y'))),
    ];
    let (page, array) = first(&file(&name, &nodes, &extra, OPEN_ITEMS));
    assert_eq!(page, 1);
    eprintln!("T7 key: copied {key}; array: copied {array}");
    assert!(key <= 400_000, "{key}");
    assert!(array <= 400_000, "{array}");
}

/// The name is found at the second key and in the second node.
#[test]
fn the_name_is_found_past_the_first_key_and_node() {
    let found = "(one) [4 0 R /Fit] (two) [5 0 R /Fit]";
    let both = format!("<< /Names [{found}] >>");
    assert_eq!(first(&file("two", &[both], &[], OPEN_ITEMS)).0, 1);
    let nodes = [
        "<< /Names [(one) [4 0 R /Fit]] >>",
        "<< /Names [(two) [5 0 R /Fit]] >>",
    ];
    let nodes = nodes.map(String::from);
    assert_eq!(first(&file("two", &nodes, &[], OPEN_ITEMS)).0, 1);
}

/// A repeated array is charged what its keys were: the page is found past one node on it and not
/// past two.
#[test]
fn a_repeated_array_is_charged_again() {
    let extra = [
        (7, format!("[{}]", "9 0 R null ".repeat(10))),
        (9, format!("[{}]", "0 ".repeat(1_000))),
    ];
    for (shared, page) in [(1, 1), (2, 0)] {
        let mut nodes = vec![String::from("<< /Names 7 0 R >>"); shared];
        nodes.push("<< /Names [(two) [5 0 R /Fit]] >>".into());
        let doc = file("two", &nodes, &extra, 20_000);
        assert_eq!(first(&doc).0, page, "{shared} nodes");
    }
}
