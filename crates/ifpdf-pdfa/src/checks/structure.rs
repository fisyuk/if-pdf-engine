//! Logical structure of level A: catalog `/MarkInfo` (6.7.2.2-1; part 1: 6.8.2.2-1),
//! `/StructTreeRoot` (6.7.3.3-1; 6.8.3.3-1) and the role mapping of structure types
//! (6.7.3.4-1, -2, -3; 6.8.3.4-1, -2), `/Lang` of the catalog and of structure elements
//! (6.7.4-1; 6.8.4-1; property lists: `marked.rs`).
//!
//! The walk follows `/K` from the structure tree root through dictionaries, arrays and
//! references (integers, `/MCR` and `/OBJR` end a branch), with a visited set on object
//! numbers. Each visited item and each role map step spends one step of the check budget;
//! when the budget runs out the walk rules are `unchecked`, as the other passes.
use std::collections::{BTreeMap, BTreeSet, HashSet};

use ifpdf_cos::{Dict, ObjId, Object};

use super::marked::bad_language;
use super::{Ctx, at, at_key};

/// Standard structure types of ISO 32000-1, 14.8.4, Tables 333-340 (parts 2 and 3; ISO
/// 19005-2, 6.7.3.4 names that clause).
const STANDARD: [&[u8]; 49] = [
    b"Document",
    b"Part",
    b"Art",
    b"Sect",
    b"Div",
    b"BlockQuote",
    b"Caption",
    b"TOC",
    b"TOCI",
    b"Index",
    b"NonStruct",
    b"Private",
    b"P",
    b"H",
    b"H1",
    b"H2",
    b"H3",
    b"H4",
    b"H5",
    b"H6",
    b"L",
    b"LI",
    b"Lbl",
    b"LBody",
    b"Table",
    b"TR",
    b"TH",
    b"TD",
    b"THead",
    b"TBody",
    b"TFoot",
    b"Span",
    b"Quote",
    b"Note",
    b"Reference",
    b"BibEntry",
    b"Code",
    b"Link",
    b"Annot",
    b"Ruby",
    b"RB",
    b"RT",
    b"RP",
    b"Warichu",
    b"WT",
    b"WP",
    b"Figure",
    b"Formula",
    b"Form",
];

/// Types of [`STANDARD`] that PDF Reference 1.6, 10.7.3 marks as PDF 1.5 or later
/// (Tables 10.24, 10.25, 10.26): not standard in part 1 (ISO 19005-1 refers to PDF Reference
/// 1.4).
const LATER: [&[u8]; 11] = [
    b"THead", b"TBody", b"TFoot", b"Annot", b"Ruby", b"RB", b"RT", b"RP", b"Warichu", b"WT", b"WP",
];

/// Whether `name` is a standard structure type of part `number`.
fn standard(name: &[u8], number: u8) -> bool {
    STANDARD.contains(&name) && !(number == 1 && LATER.contains(&name))
}

/// Rule tails of part `number`: `/Marked`, the tree root, mapped, no cycle, no remapped
/// standard type (parts 2 and 3 only).
struct Tails {
    marked: &'static str,
    root: &'static str,
    mapped: &'static str,
    cycle: &'static str,
    remap: Option<&'static str>,
    lang: &'static str,
}

fn tails(number: u8) -> Tails {
    if number == 1 {
        Tails {
            marked: "6.8.2.2-1",
            root: "6.8.3.3-1",
            mapped: "6.8.3.4-1",
            cycle: "6.8.3.4-2",
            remap: None,
            lang: "6.8.4-1",
        }
    } else {
        Tails {
            marked: "6.7.2.2-1",
            root: "6.7.3.3-1",
            mapped: "6.7.3.4-1",
            cycle: "6.7.3.4-2",
            remap: Some("6.7.3.4-3"),
            lang: "6.7.4-1",
        }
    }
}

pub(super) fn run(cx: &mut Ctx<'_>) {
    let tails = tails(cx.number);
    let catalog = cx.doc.catalog().clone();
    let root = cx
        .doc
        .store()
        .file()
        .and_then(|file| file.trailer().get(b"Root"))
        .and_then(|root| cx.end_of(root));
    let marked = cx
        .value(&catalog, b"MarkInfo", &[tails.marked])
        .and_then(|info| info.dict().cloned())
        .and_then(|info| {
            cx.value(&info, b"Marked", &[tails.marked])
                .map(|marked| matches!(marked.object(), Some(Object::Bool(true))))
        });
    if marked != Some(true) {
        cx.fail(
            tails.marked,
            at_key(root, "MarkInfo"),
            "the catalog has no /MarkInfo dictionary with /Marked true",
        );
    }
    if let Some(lang) = cx.value(&catalog, b"Lang", &[tails.lang])
        && let Some(bad) = bad_language(lang.object(), cx.number)
    {
        cx.fail(
            tails.lang,
            at_key(root, "Lang"),
            format!("the catalog /Lang {bad} is not a language identifier"),
        );
    }
    let tree_id = catalog
        .get(b"StructTreeRoot")
        .and_then(|tree| cx.end_of(tree));
    let tree = cx
        .value(&catalog, b"StructTreeRoot", &[tails.root])
        .and_then(|tree| tree.dict().cloned());
    let Some(tree) = tree else {
        cx.fail(
            tails.root,
            at_key(root, "StructTreeRoot"),
            "the catalog has no /StructTreeRoot dictionary",
        );
        return;
    };
    let mut rules = vec![tails.mapped, tails.cycle, tails.lang];
    rules.extend(tails.remap);
    let Some(Walked { types, lang }) = walk(cx, &tree, tree_id, &rules) else {
        cx.exhausted(&rules, "structure tree");
        return;
    };
    if let Some((place, bad, count)) = lang {
        cx.fail(
            tails.lang,
            at_key(place, "Lang"),
            format!(
                "structure element /Lang {bad} is not a language identifier; such elements: \
                 {count}"
            ),
        );
    }
    let role_map = cx
        .value(&tree, b"RoleMap", &rules)
        .and_then(|map| map.dict().cloned())
        .unwrap_or_default();
    for (name, place) in types {
        if standard(&name, cx.number) {
            // -3: a standard type that the role map sends to a non-standard type.
            if let Some(tail) = tails.remap
                && let Some(next) = cx.name_of(role_map.get(&name), &[tail])
                && !standard(&next, cx.number)
            {
                cx.fail(
                    tail,
                    at(place),
                    format!(
                        "the role map remaps the standard type /{} to /{}",
                        text(&name),
                        text(&next)
                    ),
                );
            }
            continue;
        }
        match resolve(cx, &name, &role_map, &rules) {
            None => {
                cx.exhausted(&rules, "role map");
                return;
            }
            Some(Mapping::Standard { remapped }) => {
                if let (Some(tail), Some(standard)) = (tails.remap, remapped) {
                    cx.fail(
                        tail,
                        at(place),
                        format!(
                            "structure type /{} maps to the standard type /{}, which the role \
                             map remaps",
                            text(&name),
                            text(&standard)
                        ),
                    );
                }
            }
            Some(Mapping::Unmapped) => cx.fail(
                tails.mapped,
                at(place),
                format!(
                    "structure type /{} does not map to a standard type through /RoleMap",
                    text(&name)
                ),
            ),
            // A cycle is judged by -2 only, as veraPDF does (T142).
            Some(Mapping::Cycle) => {
                cx.fail(
                    tails.cycle,
                    at(place),
                    format!("the role map chain of /{} is circular", text(&name)),
                );
            }
        }
    }
}

/// What the walk of the structure tree finds.
struct Walked {
    /// Structure types `/S`, each with the first element that has it.
    types: BTreeMap<Vec<u8>, Option<ObjId>>,
    /// First element whose `/Lang` is not a language identifier, the value, the count.
    lang: Option<(Option<ObjId>, String, u64)>,
}

/// Walk the elements under `tree`; `None` when the budget runs out.
fn walk(cx: &mut Ctx<'_>, tree: &Dict, tree_id: Option<ObjId>, rules: &[&str]) -> Option<Walked> {
    let mut types: BTreeMap<Vec<u8>, Option<ObjId>> = BTreeMap::new();
    let mut lang: Option<(Option<ObjId>, String, u64)> = None;
    let mut seen: BTreeSet<ObjId> = tree_id.into_iter().collect();
    let mut stack: Vec<(Object, Option<ObjId>)> = tree
        .get(b"K")
        .map(|kids| (kids.clone(), tree_id))
        .into_iter()
        .collect();
    while let Some((item, owner)) = stack.pop() {
        if !cx.spend(1) {
            return None;
        }
        let (dict, place) = match item {
            item @ Object::Ref(_) => {
                let Some((id, got)) = cx.fresh(&item, &mut seen, rules) else {
                    continue;
                };
                // The kids in an array of its own belong to the element that names the array.
                if let Some(items) = got.array() {
                    stack.extend(items.iter().rev().map(|item| (item.clone(), owner)));
                    continue;
                }
                match got.dict() {
                    Some(dict) => (dict.clone(), id),
                    None => continue,
                }
            }
            Object::Array(items) => {
                stack.extend(items.into_iter().rev().map(|item| (item, owner)));
                continue;
            }
            Object::Dict(dict) => (dict, owner),
            _ => continue,
        };
        let kind = cx.name_of(dict.get(b"Type"), rules);
        if matches!(kind.as_deref(), Some(b"MCR" | b"OBJR")) {
            continue;
        }
        if let Some(name) = cx
            .value(&dict, b"S", rules)
            .and_then(|name| name.name().map(<[u8]>::to_vec))
        {
            types.entry(name).or_insert(place);
        }
        if let Some(value) = cx.value(&dict, b"Lang", rules)
            && let Some(bad) = bad_language(value.object(), cx.number)
        {
            lang.get_or_insert((place, bad, 0)).2 += 1;
        }
        if let Some(kids) = dict.get(b"K") {
            stack.push((kids.clone(), place));
        }
    }
    Some(Walked { types, lang })
}

/// Where the role map leads a non-standard type.
enum Mapping {
    /// To a standard type; `remapped` — that type, when the role map sends it on to a
    /// non-standard type.
    Standard { remapped: Option<Vec<u8>> },
    /// To a name the role map does not map and that is not standard.
    Unmapped,
    /// Back to a name of the chain.
    Cycle,
}

/// Follow `/RoleMap` from `name` to the first standard type (ISO 19005-2, 6.7.3.4: the
/// mapping shall terminate at a standard type); `None` when the budget runs out.
fn resolve(cx: &mut Ctx<'_>, name: &[u8], role_map: &Dict, rules: &[&str]) -> Option<Mapping> {
    let mut chain: HashSet<Vec<u8>> = HashSet::from([name.to_vec()]);
    let mut current = name.to_vec();
    loop {
        if !cx.spend(1) {
            return None;
        }
        if standard(&current, cx.number) {
            // Remapped to a non-standard type (the profile text of 6.7.3.4-3).
            let remapped = cx
                .name_of(role_map.get(&current), rules)
                .is_some_and(|next| !standard(&next, cx.number))
                .then(|| current.clone());
            return Some(Mapping::Standard { remapped });
        }
        let Some(next) = cx
            .value(role_map, &current, rules)
            .and_then(|next| next.name().map(<[u8]>::to_vec))
        else {
            return Some(Mapping::Unmapped);
        };
        if !chain.insert(next.clone()) {
            return Some(Mapping::Cycle);
        }
        current = next;
    }
}

/// A name for a message.
fn text(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}
