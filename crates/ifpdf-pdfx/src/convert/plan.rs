//! The plan of [`convert`](super::convert): the class of every rule of [`RULES`](crate::RULES)
//! by mode, the items of R0 the conversion cannot fix, and the blockers of R1.
//!
use std::collections::BTreeSet;

use ifpdf_conform::{Level, Limits, PAGE_TREE_RULE, Part, Report, Strength};
use ifpdf_cos::ObjId;
use ifpdf_model::Document;

use super::{CANNOT_CONFORM, Mode, PdfxTarget, Policy};
use ifpdf_conform::Error;

/// A field of [`PdfxTarget`] that a neighbour step fills.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Field {
    /// `output_intent`: the `GTS_PDFX` output intent.
    OutputIntent,
    /// `fonts`: font embedding.
    Fonts,
    /// `flatten`: transparency flattening of the lowering below PDF 1.4.
    Flatten,
}

/// What the conversion does with a violation of a rule (T309).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Class {
    /// A step of the conversion fixes it under every policy.
    Fix,
    /// A field of the target fixes it when the caller gives the field.
    Field(Field),
    /// The object is removed under `Remove`.
    Remove,
    /// The conversion does not fix it.
    Cannot,
}

/// The rules a step fixes under every mode: boxes (D4), transfer functions (D7), the keys of a
/// halftone 6.13 forbids, the trailer `/ID` the writer gives, `LZWDecode` streams (D7). What a
/// step leaves, R1 finds.
const FIX: [&str; 5] = [
    "pdfx.boxes.trim_xor_art",
    "pdfx.gs.transfer",
    "pdfx.gs.halftone",
    "pdfx.trailer.id",
    "pdfx.filter.allowed",
];

/// The rules a step fixes under `X4` only; `Cannot` under `X1`, `X3`: metadata and identification,
/// by the packet (D6), the name and `/Order` of the default optional content configuration
/// and the `/Colorants` of a DeviceN.
const FIX_X4: [&str; 18] = [
    "pdfx.meta.present",
    "pdfx.meta.prefixes",
    "pdfx.meta.unfiltered",
    "pdfx.meta.info_xmp",
    "pdfx.meta.creator_single",
    "pdfx.meta.packet_header",
    "pdfx.meta.file_ids",
    "pdfx.meta.document_uuid",
    "pdfx.meta.required",
    "pdfx.meta.recommended",
    "pdfx.meta.wellformed",
    "pdfx.id.version",
    "pdfx.id.other_pdfxid",
    "pdfx.id.conformance_key",
    "pdfx.trapped.value",
    "pdfx.oc.name",
    "pdfx.oc.order",
    "pdfx.color.devicen_colorants",
];

/// The output intent rules (field `output_intent`, D9).
const INTENT: [&str; 14] = [
    "pdfx.oi.channels",
    "pdfx.oi.count",
    "pdfx.oi.identifier",
    "pdfx.oi.custom",
    "pdfx.oi.registry_name",
    "pdfx.oi.registry_entry",
    "pdfx.oi.registry_url",
    "pdfx.oi.profile_embedded",
    "pdfx.oi.profile_class",
    "pdfx.oi.profile_version",
    "pdfx.oi.condition",
    "pdfx.oi.info",
    "pdfx.oi.registry_required",
    "pdfx.oi.profile_atob1",
];

/// The transparency rules of the old parts (field `flatten` under `X1`, `X3`).
const TRANSPARENCY: [&str; 4] = [
    "pdfx.transparency.smask",
    "pdfx.transparency.group",
    "pdfx.transparency.blend",
    "pdfx.transparency.alpha",
];

/// Every other rule of [`RULES`](crate::RULES): class `Cannot` (D7). Listed so that a rule
/// added later without a class fails the coverage test.
const CANNOT: [&str; 66] = [
    "pdfx.preseparated",
    "pdfx.single_condition",
    "pdfx.color.device_space",
    "pdfx.color.icc_version",
    "pdfx.color.icc_cmyk_opm",
    "pdfx.color.icc_same_as_oi",
    "pdfx.color.separation_consistent",
    "pdfx.color.spot_name_confusing",
    "pdfx.color.process_space",
    "pdfx.color.mixing_dotgain",
    "pdfx.color.mixing_consistent",
    "pdfx.font.notdef",
    "pdfx.font.widths",
    "pdfx.font.truetype_encoding",
    "pdfx.name.utf8",
    "pdfx.name.escaped",
    "pdfx.external.opi",
    "pdfx.external.ref",
    "pdfx.external.filespec_ef",
    "pdfx.external.stream_f",
    "pdfx.filter.codec_conformance",
    "pdfx.trapped.trapnet",
    "pdfx.trapped.trapnet_keys",
    "pdfx.meta.version_encoding",
    "pdfx.boxes.nesting",
    "pdfx.boxes.prefer_trim",
    "pdfx.ps.xobject",
    "pdfx.encrypt",
    "pdfx.perms",
    "pdfx.image.alternates_default",
    "pdfx.image.alternates_same_area",
    "pdfx.actions",
    "pdfx.content.unknown_operator",
    "pdfx.content.bx",
    "pdfx.gs.blend_mode",
    "pdfx.viewer_prefs",
    "pdfx.presentations",
    "pdfx.intent",
    "pdfx.oc.as",
    "pdfx.limits.integer",
    "pdfx.limits.real",
    "pdfx.limits.string",
    "pdfx.limits.name",
    "pdfx.limits.objects",
    "pdfx.limits.q_depth",
    "pdfx.limits.devicen",
    "pdfx.limits.cid",
    "pdfx.xfa",
    "pdfx.jpx.channels",
    "pdfx.jpx.colr_count",
    "pdfx.jpx.ciejab",
    "pdfx.jpx.depth",
    "pdfx.jpx.baseline",
    "pdfx.x4p.set",
    "pdfx.x4p.profile_ref",
    "pdfx.info.required",
    "pdfx.info.recommended",
    "pdfx.color.colorimetric_forbidden",
    "pdfx.color.alt_space",
    "pdfx.color.default_forbidden",
    "pdfx.font.embeddable",
    "pdfx.filter.image_only",
    "pdfx.intent.forbidden",
    "pdfx.base.beyond",
    "pdfx.external.filespec_none",
    "pdfx.color.default_colorimetric",
];

/// The class of the rule `id` under `mode`; `None` — the rule has no class (the coverage test
/// catches it; [`convert`](super::convert) takes it as `Cannot`).
pub fn class(id: &str, mode: Mode) -> Option<Class> {
    let old = mode != Mode::X4;
    if FIX.contains(&id) {
        Some(Class::Fix)
    } else if FIX_X4.contains(&id) {
        Some(if old { Class::Cannot } else { Class::Fix })
    } else if INTENT.contains(&id) {
        Some(Class::Field(Field::OutputIntent))
    } else if id == "pdfx.font.embedded" {
        Some(Class::Field(Field::Fonts))
    } else if TRANSPARENCY.contains(&id) {
        Some(if old {
            Class::Field(Field::Flatten)
        } else {
            Class::Cannot
        })
    } else if id == "pdfx.annot.outside" {
        Some(Class::Remove)
    } else if CANNOT.contains(&id) {
        Some(Class::Cannot)
    } else {
        None
    }
}

/// A violation or an `unchecked` rule the conversion does not fix, by part.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
    pub part: &'static str,
    pub rule: &'static str,
    pub object: Option<ObjId>,
    pub reason: String,
}

/// What [`convert`](super::convert) does after the plan.
#[derive(Default)]
pub(crate) struct Plan {
    /// Class `Cannot` (and fields not given).
    pub cannot: Vec<Item>,
    /// Class `Remove`.
    pub remove: Vec<Item>,
    /// Annotations to remove under `Remove`.
    pub annots: BTreeSet<ObjId>,
    /// `LZWDecode` streams to re-encode.
    pub lzw: BTreeSet<ObjId>,
    /// The output intent field runs.
    pub intent: bool,
    /// The fonts field runs.
    pub fonts: bool,
}

/// Strength of the rule `id`.
fn strength(id: &str) -> Option<Strength> {
    // The rule of the page tree is the mechanism's, not one of the table.
    if id == PAGE_TREE_RULE {
        return Some(Strength::Shall);
    }
    crate::RULES
        .iter()
        .find(|(rule, _)| rule.id == id)
        .map(|(rule, _)| rule.strength)
}

/// The page-box rules: those `boxes.rs` lists as unchecked for a page whose boxes cannot be read
/// (its `each`: `trim_xor_art`, `nesting`, `prefer_trim`, `annot.outside`; and `viewer_prefs`,
/// where it reads the pages' `/BleedBox`).
const PAGE_BOX_RULES: [&str; 5] = [
    "pdfx.boxes.trim_xor_art",
    "pdfx.boxes.nesting",
    "pdfx.boxes.prefer_trim",
    "pdfx.annot.outside",
    "pdfx.viewer_prefs",
];

/// The places that keep a report from `Conforms`: `error` findings and `unchecked` rules of
/// strength `shall` (the verdict of `ifpdf-conform`), as (rule, object, text); the rules in
/// `skip` are left out.
pub(crate) fn blocking<'r>(
    report: &'r Report,
    skip: &'r [&str],
) -> impl Iterator<Item = (&'static str, Option<ObjId>, String)> + 'r {
    blocking_split(report, &[]).filter(move |(rule, _, _)| !skip.contains(rule))
}

/// [`blocking`] with no rule left out but the `unchecked` items of the rules in `unchecked_skip`.
fn blocking_split<'r>(
    report: &'r Report,
    unchecked_skip: &'r [&str],
) -> impl Iterator<Item = (&'static str, Option<ObjId>, String)> + 'r {
    let findings = report
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error)
        .map(|finding| (finding.rule, finding.place.object, finding.text.clone()));
    let unchecked = report
        .unchecked
        .iter()
        .filter(|item| strength(item.rule) == Some(Strength::Shall))
        .filter(move |item| !unchecked_skip.contains(&item.rule))
        .map(|item| {
            let mut reason = format!("not checked: {}", item.reason);
            if item.rule == PAGE_TREE_RULE {
                reason.push_str("; mend the page tree first (Document::drop_null_kids)");
            }
            (item.rule, None, reason)
        });
    findings.chain(unchecked)
}

/// The plan by the reports of R0 (one per judged part): every blocking place by the class of
/// its rule under `target.mode`.
///
/// When the box step drops a TrimBox, ArtBox or BleedBox of another type than an array on some
/// page, or an array with an item that refers to a looping chain or a chain that ends at a
/// single-reference member ([`drops_a_box`](super::steps::drops_a_box)), R0's `unchecked` items
/// of the page-box rules ([`PAGE_BOX_RULES`]) say nothing about the output and are left out of
/// the plan, neither `cannot` nor `remove`: R1 judges these rules on the written file. The items
/// carry no object, so every such item goes, also those of other pages and causes.
///
pub(crate) fn plan(
    doc: &Document,
    reports: &[(&'static Part, Report)],
    target: &PdfxTarget,
    limits: &Limits,
) -> Plan {
    let mut plan = Plan::default();
    let mut work = super::lzw::work(limits);
    let left_to_r1: &[&str] = if super::steps::drops_a_box(doc) {
        &PAGE_BOX_RULES
    } else {
        &[]
    };
    for (part, report) in reports {
        for (rule, object, reason) in blocking_split(report, left_to_r1) {
            let item = Item {
                part: part.name,
                rule,
                object,
                reason,
            };
            let class = class(rule, target.mode).unwrap_or(Class::Cannot);
            let given = match class {
                Class::Fix if rule == crate::walk::FILTER => match object {
                    Some(id) if plan.lzw.contains(&id) => true,
                    Some(id) => match super::lzw::fix_for(doc, id, limits, &mut work) {
                        Ok(()) => {
                            plan.lzw.insert(id);
                            true
                        }
                        Err(reason) => {
                            plan.cannot.push(Item { reason, ..item });
                            continue;
                        }
                    },
                    None => false,
                },
                Class::Fix => true,
                Class::Field(Field::OutputIntent) => {
                    plan.intent |= target.output_intent.is_some();
                    target.output_intent.is_some()
                }
                Class::Field(Field::Fonts) => {
                    plan.fonts |= target.fonts.is_some();
                    target.fonts.is_some()
                }
                Class::Field(Field::Flatten) => target.flatten.is_some(),
                Class::Remove => {
                    remove(doc, &mut plan, item, object);
                    continue;
                }
                Class::Cannot => false,
            };
            if !given && !plan.cannot.contains(&item) {
                plan.cannot.push(item);
            }
        }
    }
    plan
}

/// An item of class `Remove`: an indirect annotation is removed from its page; a direct one
/// (its place is the page or the `/Annots` array) stays `Cannot`.
fn remove(doc: &Document, plan: &mut Plan, item: Item, object: Option<ObjId>) {
    match object {
        Some(id) if annotation(doc, id) => {
            if plan.annots.insert(id) {
                plan.remove.push(item);
            }
        }
        _ => plan.cannot.push(item),
    }
}

/// The items of class `Remove` of `reports` taken after the boxes step: an annotation inside
/// a BleedBox the conversion wrote has no item in R0, which had no box to judge it by. They
/// join `plan` as in [`plan`]; the items already there are skipped.
pub fn boxed(doc: &Document, reports: &[(&'static Part, Report)], mode: Mode, plan: &mut Plan) {
    for (part, report) in reports {
        for (rule, object, reason) in blocking(report, &[]) {
            if class(rule, mode) != Some(Class::Remove) {
                continue;
            }
            let item = Item {
                part: part.name,
                rule,
                object,
                reason,
            };
            if !plan.remove.contains(&item) && !plan.cannot.contains(&item) {
                remove(doc, plan, item, object);
            }
        }
    }
}

/// The object `id` is an annotation dictionary (`/Subtype` and `/Rect`, ISO 32000-2, 12.5.2).
fn annotation(doc: &Document, id: ObjId) -> bool {
    match doc.get(id) {
        Ok(Some(parsed)) => match &parsed.body {
            ifpdf_cos::Body::Object(ifpdf_cos::Object::Dict(dict)) => {
                dict.get(b"Rect").is_some() && dict.get(b"Subtype").is_some()
            }
            _ => false,
        },
        _ => false,
    }
}

/// The refusal of the policy on the plan (D8): `Remove` — class `Cannot`; `Fail` — classes
/// `Remove` and `Cannot`.
pub(crate) fn refusal(plan: &Plan, policy: Policy) -> Option<Error> {
    let mut items: Vec<Item> = match policy {
        Policy::Keep => return None,
        Policy::Remove => plan.cannot.clone(),
        Policy::Fail => plan.cannot.iter().chain(&plan.remove).cloned().collect(),
    };
    if items.is_empty() {
        return None;
    }
    items.dedup();
    Some(cannot_conform(&items))
}

/// `pdfx.cannot_conform` with the first 20 items, then their number.
pub(crate) fn cannot_conform(items: &[Item]) -> Error {
    let mut text: Vec<String> = items
        .iter()
        .take(20)
        .map(|item| {
            let at = item
                .object
                .map(|id| format!(" (object {} {})", id.num, id.r#gen))
                .unwrap_or_default();
            format!("{} {}{}: {}", item.part, item.rule, at, item.reason)
        })
        .collect();
    if items.len() > 20 {
        text.push(format!("{} more", items.len() - 20));
    }
    let error = Error::new(CANNOT_CONFORM, text.join("; "));
    match items.first().and_then(|item| item.object) {
        Some(id) => error.at(id),
        None => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (E3 f) Every rule of `RULES` has exactly one class list, so it has a class under every
    /// mode; a rule added later without a class fails here.
    #[test]
    fn every_rule_has_a_class() {
        let lists: [&[&str]; 5] = [&FIX, &FIX_X4, &INTENT, &TRANSPARENCY, &CANNOT];
        for (rule, _) in crate::RULES {
            let mut found = lists.iter().filter(|list| list.contains(&rule.id)).count();
            found +=
                usize::from(rule.id == "pdfx.font.embedded" || rule.id == "pdfx.annot.outside");
            assert_eq!(found, 1, "{}: {found} classes", rule.id);
            for mode in [Mode::X1, Mode::X3, Mode::X4] {
                assert!(class(rule.id, mode).is_some(), "{} under {mode:?}", rule.id);
            }
        }
        let all: usize = lists.iter().map(|list| list.len()).sum::<usize>() + 2;
        assert_eq!(
            all,
            crate::RULES.len(),
            "a class list names a rule not in RULES"
        );
    }
}
