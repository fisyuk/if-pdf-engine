//! The plan of `convert`: refusals at any policy, the class of every violation and `unchecked` rule
//! of R0 under the policy, and claimability of R1 (Principle (e)).
//!
use std::collections::{BTreeMap, BTreeSet, HashMap};

use ifpdf_conform::{
    Error, Finding, Level, Limits, Note, PAGE_TREE_RULE, Place, Report, Scope, Strength, Unchecked,
};
use ifpdf_cos::{Entry, ObjId, Object};
use ifpdf_model::Document;

use super::direct::{self, Directs};
use super::fields::{self, Fields, Spot};
use super::xmp::{self, State};
use super::{CANNOT_CONFORM, KEPT, PdfaTarget, Policy, SIGNED, VERSION};
use crate::chain::Ends;
use crate::rules::{Class, Entry as Row, Field};

/// Byte rules a rewrite by value fixes (rows 4, 5, 8).
const BYTES: [&str; 5] = ["6.1.6-1", "6.1.6-2", "6.1.7.1-1", "6.1.7.1-2", "6.1.9-1"];
const BYTES_ONE: [&str; 5] = ["6.1.6-1", "6.1.6-2", "6.1.7-1", "6.1.7-2", "6.1.8-1"];
/// Packet rules a packet written anew fixes (row 44).
const PACKET: [&str; 5] = [
    "6.6.2.1-1",
    "6.6.2.1-2",
    "6.6.2.1-3",
    "6.6.2.1-4",
    "6.6.2.1-5",
];
const PACKET_ONE: [&str; 5] = ["6.7.2-1", "6.7.2-2", "6.7.5-1", "6.7.5-2", "6.7.9-1"];
/// The rule "property predefined or described" (row 45, T106).
fn described(one: bool) -> &'static str {
    if one { "6.7.9-2" } else { "6.6.2.3.1-1" }
}

/// [`described`] by the full id of a rule of part `number`.
pub(crate) fn is_described(number: u8, id: &str) -> bool {
    local(id) == described(number == 1)
}

/// The rule of a top property whose value does not fit its type (row 45).
fn typed(one: bool) -> &'static str {
    if one { "6.7.9-3" } else { "6.6.2.3.1-2" }
}

/// Banned action rules (row 42).
fn actions(one: bool) -> [&'static str; 2] {
    if one {
        ["6.6.1-1", "6.6.1-2"]
    } else {
        ["6.5.1-1", "6.5.1-2"]
    }
}
/// Part 1 `/Info` ↔ XMP.
const INFO_ONE: &str = "6.7.3-";

/// A violation or an `unchecked` rule the plan cannot fix.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
    pub rule: &'static str,
    pub object: Option<ObjId>,
    pub reason: String,
}

/// What `convert` does after the plan.
#[derive(Debug)]
pub(crate) struct Plan {
    /// Class `Cannot` (and steps, fields, removals of later landings): kept under `Keep`.
    pub cannot: Vec<Item>,
    /// Class `Remove` the landing removes: a catalog packet that does not parse.
    pub remove: Vec<Item>,
    /// The catalog packet is written anew.
    pub catalog: bool,
    /// Part 1: `/Info` and XMP brought together.
    pub reconcile: bool,
    /// Other metadata streams written anew.
    pub other: BTreeSet<ObjId>,
    /// Live objects with byte violations, rewritten by value.
    pub bytes: BTreeSet<ObjId>,
    /// Optional content configurations to fix (row 49).
    pub layers: bool,
    /// `/AS` of direct optional content configurations (6.9-4), removed under `Remove`.
    pub layer_states: bool,
    /// Embedded file specifications and streams to fix (row 48).
    pub files: BTreeMap<ObjId, Vec<super::files::Fix>>,
    /// Key edits of one object (rows 22, 31, 38), each with the way of its dictionary.
    pub keys: BTreeMap<ObjId, BTreeSet<(super::removals::Path, super::keys::Fix)>>,
    /// LZW streams decoded and laid plain (row 6).
    pub lzw: BTreeSet<ObjId>,
    /// Part 1 `CIDSet` streams built from the program, by font descriptor (T14).
    pub cid_sets: BTreeMap<ObjId, Vec<u8>>,
    /// The profile stream every output intent gets (row 15, equal bytes).
    pub profile: Option<ObjId>,
    /// The field `output_intent` replaces the PDF/A intents (rows 15, 18).
    pub intent: bool,
    /// The field `device_defaults`: models (bits) by resource dictionary (row 18).
    pub defaults: BTreeMap<Spot, u8>,
    /// Keys of class `Remove` taken out under `Remove`, by object.
    pub cuts: BTreeMap<ObjId, BTreeSet<super::removals::Cut>>,
    /// Keys that refer to null, which a rule counts as present: taken out at any policy.
    pub nulls: BTreeMap<ObjId, BTreeSet<super::removals::Cut>>,
    /// Halftone keys taken out where the halftone is complete without them (row 21).
    pub halftones: BTreeSet<super::halftones::Change>,
    /// Banned actions are removed under `Remove` (row 42).
    pub banned: bool,
    /// Annotations removed under `Remove` (rows 36–39, 48; T107).
    pub annots: BTreeSet<ObjId>,
    /// The direct annotations the plan names, and those of them it edits or removes under the
    /// policy: [`Plan::lift`] makes them objects.
    pub directs: Directs,
    pub lifted: BTreeSet<ObjId>,
    /// Catalog packet properties without description (T106) or with a value outside
    /// their type (row 45) removed under `Remove`.
    pub drop: Vec<(String, String)>,
    /// Wrong extension schema descriptions of the catalog packet removed under `Remove`
    /// (row 45), with their `pdfa.removed` texts.
    pub schemas: Vec<(super::schemas::Description, String)>,
    /// The `flatten` field runs (rules of class `P:flatten`).
    pub flatten: bool,
    /// The `fonts` field runs (rules of class `P:fonts`).
    pub fonts: bool,
    /// The catalog packet before the steps.
    pub state: State,
    /// `pdfa.kept` notes under `Keep`.
    pub kept: Vec<Note>,
}

impl Plan {
    /// Make the direct annotations of the plan objects and name them by their numbers in it; returns
    /// how many.
    pub(crate) fn lift(&mut self, doc: &mut Document) -> Result<usize, Error> {
        fn renamed<T>(
            held: &mut BTreeMap<ObjId, T>,
            lifted: &BTreeMap<ObjId, ObjId>,
        ) -> BTreeMap<ObjId, T> {
            let named = std::mem::take(held).into_iter();
            named
                .map(|(id, value)| (lifted.get(&id).copied().unwrap_or(id), value))
                .collect()
        }
        if self.lifted.is_empty() {
            return Ok(0);
        }
        let lifted = super::batch(doc, |batch| {
            direct::lift(batch, &self.directs, &self.lifted)
        })?;
        self.keys = renamed(&mut self.keys, &lifted);
        self.cuts = renamed(&mut self.cuts, &lifted);
        self.nulls = renamed(&mut self.nulls, &lifted);
        self.annots = std::mem::take(&mut self.annots)
            .into_iter()
            .map(|id| lifted.get(&id).copied().unwrap_or(id))
            .collect();
        Ok(lifted.len())
    }

    /// The direct annotations to lift under `policy`: a fix, a cut or a removal names them, they
    /// refer to an annotation of `leaving`, or an action of theirs is banned.
    fn mark_lifted(
        &mut self,
        doc: &Document,
        number: u8,
        policy: Policy,
        leaving: &BTreeSet<ObjId>,
    ) {
        let mut wanted: BTreeSet<ObjId> =
            self.keys.keys().chain(self.nulls.keys()).copied().collect();
        if policy == Policy::Remove {
            wanted.extend(self.cuts.keys());
            wanted.extend(leaving);
            if !leaving.is_empty() {
                wanted.extend(super::annotations::referrers(
                    doc,
                    &mut self.directs,
                    leaving,
                ));
            }
            if self.banned {
                let mut found = Vec::new();
                direct::each(doc, &mut |entry, annotation| {
                    if super::actions::bans(doc, annotation, number) {
                        found.push(entry);
                    }
                });
                wanted.extend(
                    found
                        .into_iter()
                        .filter_map(|entry| self.directs.add(doc, entry)),
                );
            }
        }
        wanted.retain(|id| self.directs.holds(*id));
        self.lifted = wanted;
    }
}

/// Rows of the table by rule id.
pub(crate) fn rows() -> HashMap<&'static str, &'static Row> {
    crate::RULES.iter().map(|row| (row.rule.id, row)).collect()
}

/// Clause and check number of an id: `pdfa2:6.1.6-1` → `6.1.6-1`.
fn local(id: &str) -> &str {
    id.split_once(':').map_or(id, |(_, rest)| rest)
}

/// Refusals at any policy, before any edit: PDF 2.0, a signed file (T16).
pub(crate) fn refusals(doc: &Document) -> Result<(), Error> {
    let header = doc.store().header();
    let version = doc.catalog().get(b"Version");
    let catalog = match version.and_then(|version| crate::chain::object(doc, version)) {
        Some(Object::Name(name)) => std::str::from_utf8(name.as_bytes())
            .ok()
            .and_then(|text| text.split_once('.'))
            .and_then(|(major, _)| major.parse::<u16>().ok()),
        _ => None,
    };
    if header.major >= 2 || catalog.is_some_and(|major| major >= 2) {
        return Err(Error::new(
            VERSION,
            "the file is PDF 2.0: ISO 19005-1, -2, -3 build on earlier versions; \
             ifpdf_version::lower writes it as one",
        ));
    }
    signed(doc)
}

/// The refusal of a signed file, at any policy and before any edit: also for an input that
/// already conforms and claims the part, which `convert` would leave unchanged and `write` would
/// then write in full.
pub(crate) fn signed(doc: &Document) -> Result<(), Error> {
    match ifpdf_model::sign::signed(ifpdf_model::sign::Source::of(doc)) {
        Ok(false) => Ok(()),
        Ok(true) => Err(Error::new(
            SIGNED,
            "the file is signed: a full write would break the signature",
        )),
        Err(reason) => Err(Error::new(
            SIGNED,
            format!("the signatures of the file cannot be read: {reason}"),
        )),
    }
}

/// Live body of `id` in the newest revision whose span holds `span`; a member of `/ObjStm` is
/// written anew by the writer anyway.
///
/// An object stream or a cross-reference stream of the source is none: the full save never copies
/// it.
fn live(doc: &Document, id: ObjId, span: Option<&std::ops::Range<usize>>) -> bool {
    if doc.store().is_service(id.num) {
        return false;
    }
    let Some(file) = doc.store().file() else {
        return false;
    };
    match file.index().entries.get(&id.num) {
        Some(Entry::Direct { r#gen, span: body }) => {
            *r#gen == id.r#gen
                && span.is_none_or(|span| body.start <= span.start && span.end <= body.end)
        }
        _ => false,
    }
}

/// `cannot_conform` with the first 20 items, then their number.
pub(crate) fn cannot_conform(items: &[Item]) -> Error {
    let mut text = String::from("the file cannot conform under this policy:");
    for item in items.iter().take(20) {
        text.push_str("\n- ");
        text.push_str(item.rule);
        if let Some(id) = item.object {
            text.push_str(&format!(" (object {} {})", id.num, id.r#gen));
        }
        text.push_str(": ");
        text.push_str(&item.reason);
    }
    if items.len() > 20 {
        text.push_str(&format!("\n… and {} more", items.len() - 20));
    }
    Error::new(CANNOT_CONFORM, text)
}

/// `pdfa.kept` notes: one per rule with its number of places.
fn kept(items: &[Item]) -> Vec<Note> {
    let mut by_rule: BTreeMap<&'static str, (usize, &str)> = BTreeMap::new();
    for item in items {
        let entry = by_rule.entry(item.rule).or_insert((0, &item.reason));
        entry.0 += 1;
    }
    by_rule
        .into_iter()
        .map(|(rule, (count, reason))| Note {
            code: KEPT,
            text: format!("{rule}: {count} kept; first: {reason}"),
        })
        .collect()
}

/// The findings of R0 that leave the file with the `/AP` of a pop-up the plan removes (own rule 5.1-3).
struct Leaving {
    popups: BTreeSet<ObjId>,
    /// The objects with findings that only such an `/AP` uses.
    objects: BTreeSet<ObjId>,
}

impl Leaving {
    fn of(doc: &Document, directs: &mut Directs, before: &Report, number: u8) -> Self {
        let rule = super::annotations::POPUP;
        let findings = || {
            let errors = before.findings.iter();
            errors
                .filter(|finding| finding.level == Level::Error)
                .filter_map(|finding| {
                    Some((local(finding.rule), finding.place.object?, &finding.place))
                })
        };
        let popups: BTreeSet<ObjId> = findings()
            .filter(|(found, ..)| *found == rule)
            .filter_map(|(_, _, place)| {
                let place = directs.place(doc, place);
                super::keys::fix_for(doc, directs, number, rule, &place)
            })
            .map(|(id, _)| id)
            .collect();
        let objects = if popups.is_empty() {
            BTreeSet::new()
        } else {
            let named = findings().map(|(_, id, _)| id).collect();
            super::annotations::appearances(doc, directs, &popups, &named)
        };
        Self { popups, objects }
    }

    /// Whether `finding` at `place` is about such an `/AP`. A byte finding is not: R1 reads the bytes of the
    /// input again ([`blockers`]).
    fn holds(&self, finding: &Finding, place: &Place, scope: Scope) -> bool {
        let Some(id) = place.object else {
            return false;
        };
        let key = place.key.as_deref() == Some("AP");
        scope != Scope::Bytes
            && (self.objects.contains(&id)
                || key
                    && self.popups.contains(&id)
                    && local(finding.rule) != super::annotations::POPUP)
    }
}

/// The plan of `convert` for R0 `before`; under `Remove` or `Fail` an item that cannot be
/// fixed is the refusal `pdfa.cannot_conform`, before any edit.
pub(crate) fn plan(
    doc: &Document,
    before: &Report,
    number: u8,
    target: &PdfaTarget,
    given: &Fields,
    limits: &Limits,
) -> Result<Plan, Error> {
    let policy = target.policy;
    let one = number == 1;
    let (bytes_rules, packet_rules) = if one {
        (BYTES_ONE, PACKET_ONE)
    } else {
        (BYTES, PACKET)
    };
    let rows = rows();
    let state = xmp::state(doc);
    let metadata = match &state {
        State::Within { id, .. } => Some(*id),
        State::Broken { id, .. } => *id,
        _ => None,
    };
    let root = doc.store().root();
    let mut work = super::lzw::work(limits);
    let mut plan = Plan {
        cannot: Vec::new(),
        remove: Vec::new(),
        catalog: false,
        reconcile: false,
        other: BTreeSet::new(),
        bytes: BTreeSet::new(),
        files: BTreeMap::new(),
        keys: BTreeMap::new(),
        lzw: BTreeSet::new(),
        cid_sets: BTreeMap::new(),
        profile: None,
        intent: false,
        defaults: BTreeMap::new(),
        cuts: BTreeMap::new(),
        nulls: BTreeMap::new(),
        halftones: BTreeSet::new(),
        banned: false,
        annots: BTreeSet::new(),
        directs: Directs::default(),
        lifted: BTreeSet::new(),
        drop: Vec::new(),
        schemas: Vec::new(),
        flatten: false,
        fonts: false,
        layers: false,
        layer_states: false,
        state: state.clone(),
        kept: Vec::new(),
    };
    // Rules of class `P:output_intent`, decided after the loops: the one-profile rule, the other
    // findings, the `unchecked` ones.
    let mut same = None;
    let mut wanted = Vec::new();
    // `ExtGState` `/HT` holders of the document, scanned once for the halftone rules.
    let mut halftones = None;
    // The uses of the halftones, scanned once for the fixes of their keys.
    let mut screens = None;
    let mut unread = Vec::new();
    // Wrong extension schema descriptions named by the findings (row 45).
    let mut descriptions = BTreeSet::new();
    // Annotations of the pages, scanned once for the annotation findings, and those
    // findings: class `Remove` unless the removal is refused.
    let mut listed = None;
    let mut annotated = Vec::new();
    let popups = Leaving::of(doc, &mut plan.directs, before, number);
    for finding in before
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error)
    {
        let Some(row) = rows.get(finding.rule) else {
            continue;
        };
        // A key of a direct annotation, by the number it stands in for.
        let place = plan.directs.place(doc, &finding.place);
        if popups.holds(finding, &place, row.rule.scope) {
            continue;
        }
        let rule = local(finding.rule);
        let object = finding.place.object;
        // Class `Cannot`, in part 1 the flatten field, for what the edit of the array cannot do.
        if let Some((id, fix)) = super::keys::blend_for(doc, number, rule, &finding.place) {
            plan.keys.entry(id).or_default().insert(fix);
            continue;
        }
        match row.class {
            Class::Writer | Class::Claim => {}
            Class::Fix if bytes_rules.contains(&rule) => {
                if let Some(id) = object
                    && live(doc, id, finding.place.span.as_ref())
                {
                    plan.bytes.insert(id);
                }
            }
            Class::Fix if packet_rules.contains(&rule) => match object {
                Some(id) if Some(id) != metadata && Some(id) != root => {
                    match xmp::other_state(doc, id) {
                        State::Within { packet, .. } => match xmp::single(&packet, &[], &[]) {
                            Ok(_) => {
                                plan.other.insert(id);
                            }
                            Err(error) => plan.cannot.push(Item {
                                rule: finding.rule,
                                object,
                                reason: error.message,
                            }),
                        },
                        State::Outside { reason } | State::Broken { reason, .. } => {
                            plan.cannot.push(Item {
                                rule: finding.rule,
                                object,
                                reason,
                            });
                        }
                        State::Missing => {}
                    }
                }
                _ => plan.catalog = true,
            },
            Class::Fix if !one && rule.starts_with("6.8-") => {
                match object
                    .and_then(|id| super::files::fix_for(doc, rule, id).map(|fix| (id, fix)))
                {
                    Some((id, fix)) => plan.files.entry(id).or_default().push(fix),
                    None => plan.cannot.push(Item {
                        rule: finding.rule,
                        object,
                        reason: finding.text.clone(),
                    }),
                }
            }
            Class::Fix if !one && super::layers::RULES.contains(&rule) => plan.layers = true,
            Class::Fix if rule == super::lzw::rule(number) => match object {
                Some(id) if plan.lzw.contains(&id) || doc.store().is_service(id.num) => {}
                Some(id) => match super::lzw::fix_for(doc, id, limits, &mut work) {
                    Ok(()) => {
                        plan.lzw.insert(id);
                    }
                    Err(reason) => plan.cannot.push(Item {
                        rule: finding.rule,
                        object,
                        reason,
                    }),
                },
                None => plan.cannot.push(Item {
                    rule: finding.rule,
                    object,
                    reason: finding.text.clone(),
                }),
            },
            Class::Fix if one && rule == super::cidset::RULE => match object
                .ok_or_else(|| finding.text.clone())
                .and_then(|id| super::cidset::fix_for(doc, id, &mut work))
            {
                Ok((descriptor, bits)) => {
                    plan.cid_sets.insert(descriptor, bits);
                }
                Err(reason) => plan.cannot.push(Item {
                    rule: finding.rule,
                    object,
                    reason,
                }),
            },
            Class::Field(Field::OutputIntent) if rule == super::intents::rule(number) => {
                same = Some((finding.rule, object));
            }
            Class::Field(Field::OutputIntent) => wanted.push(finding),
            Class::Field(Field::Flatten) if target.flatten.is_some() => plan.flatten = true,
            Class::Field(Field::Fonts) if target.fonts.is_some() => plan.fonts = true,
            Class::Field(Field::Flatten) if one && rule == super::annotations::OPACITY => {
                annotation(
                    doc,
                    &mut plan,
                    &mut listed,
                    &mut annotated,
                    finding,
                    place.object,
                );
            }
            Class::Remove if super::annotations::rules(number).contains(&rule) => {
                annotation(
                    doc,
                    &mut plan,
                    &mut listed,
                    &mut annotated,
                    finding,
                    place.object,
                );
            }
            Class::Remove if !one && rule == "6.9-4" && object.is_none() => {
                plan.layer_states = true;
                plan.remove.push(Item {
                    rule: finding.rule,
                    object,
                    reason: finding.text.clone(),
                });
            }
            Class::Remove
                if super::removals::rules(number).contains(&rule)
                    || super::removals::is_graphics(number, rule)
                    || super::removals::is_halftone(number, rule) =>
            {
                if super::removals::is_halftone(number, rule)
                    && let Some(fixes) =
                        super::halftones::fix_for(doc, rule, &finding.place, &mut screens)
                {
                    plan.halftones.extend(fixes);
                    continue;
                }
                match super::removals::cuts_for(
                    doc,
                    &plan.directs,
                    number,
                    rule,
                    &place,
                    &mut halftones,
                ) {
                    Ok(found) => {
                        let (nulls, cuts): (Vec<_>, Vec<_>) =
                            found.into_iter().partition(|(id, cut)| {
                                super::removals::is_null(doc, &plan.directs, *id, cut)
                            });
                        for (id, cut) in nulls {
                            plan.nulls.entry(id).or_default().insert(cut);
                        }
                        if cuts.is_empty() {
                            continue;
                        }
                        for (id, cut) in cuts {
                            plan.cuts.entry(id).or_default().insert(cut);
                        }
                        plan.remove.push(Item {
                            rule: finding.rule,
                            object,
                            reason: finding.text.clone(),
                        });
                    }
                    // A direct specification inside a `FileAttachment` annotation leaves
                    // with the annotation.
                    Err(_)
                        if one
                            && rule == super::annotations::FILE
                            && object
                                .is_some_and(|id| super::annotations::is_attachment(doc, id)) =>
                    {
                        annotation(
                            doc,
                            &mut plan,
                            &mut listed,
                            &mut annotated,
                            finding,
                            place.object,
                        );
                    }
                    Err(reason) => {
                        let direct = object
                            .filter(|_| one && rule == super::annotations::FILE)
                            .and_then(|id| direct::attachments(doc, id));
                        match direct {
                            Some(entries) => {
                                for entry in entries {
                                    let id = plan.directs.add(doc, entry);
                                    annotation(
                                        doc,
                                        &mut plan,
                                        &mut listed,
                                        &mut annotated,
                                        finding,
                                        id,
                                    );
                                }
                            }
                            None => plan.cannot.push(Item {
                                rule: finding.rule,
                                object,
                                reason,
                            }),
                        }
                    }
                }
            }
            // A PDF/X claim: judged after the steps, no loss the policy decides on.
            Class::Remove
                if rule == described(one) && super::claims::carrier(&state, finding).is_some() => {}
            Class::Remove if rule == described(one) || rule == typed(one) => {
                let property = match (&state, finding.place.span.as_ref()) {
                    (State::Within { id, packet }, Some(span)) if Some(*id) == object => packet
                        .properties()
                        .iter()
                        .find(|property| property.whole == *span)
                        .map(|property| (property.uri.clone(), property.name.clone())),
                    _ => None,
                };
                match property {
                    Some(found) => {
                        if policy == Policy::Remove {
                            plan.catalog = true;
                            if !plan.drop.contains(&found) {
                                plan.drop.push(found);
                            }
                        }
                        plan.remove.push(Item {
                            rule: finding.rule,
                            object,
                            reason: finding.text.clone(),
                        });
                    }
                    None => plan.cannot.push(Item {
                        rule: finding.rule,
                        object,
                        reason: format!("{}; not a property of the catalog packet", finding.text),
                    }),
                }
            }
            Class::Remove if super::schemas::is_rule(number, rule) => {
                let named = match (&state, finding.place.span.as_ref()) {
                    (State::Within { id, packet }, Some(span)) if Some(*id) == object => {
                        super::schemas::named(packet, number, rule, span)
                    }
                    _ => Vec::new(),
                };
                if named.is_empty() {
                    plan.cannot.push(Item {
                        rule: finding.rule,
                        object,
                        reason: format!(
                            "{}; not a description of the catalog packet the step can name",
                            finding.text
                        ),
                    });
                } else {
                    if policy == Policy::Remove {
                        plan.catalog = true;
                        descriptions.extend(named);
                    }
                    plan.remove.push(Item {
                        rule: finding.rule,
                        object,
                        reason: finding.text.clone(),
                    });
                }
            }
            Class::Remove if actions(one).contains(&rule) => {
                plan.banned = true;
                plan.remove.push(Item {
                    rule: finding.rule,
                    object,
                    reason: finding.text.clone(),
                });
            }
            Class::Fix if super::keys::rules(number).contains(&rule) => {
                match super::keys::fix_for(doc, &plan.directs, number, rule, &place) {
                    Some((id, fix)) => {
                        plan.keys.entry(id).or_default().insert(fix);
                    }
                    None => plan.cannot.push(Item {
                        rule: finding.rule,
                        object,
                        reason: finding.text.clone(),
                    }),
                }
            }
            Class::Cannot if one && rule == super::intents::CHANNELS => {
                match object.ok_or_else(|| "no object".to_owned()).and_then(|id| {
                    super::intents::channels_for(doc, id, limits, &mut work).map(|n| (id, n))
                }) {
                    Ok((id, n)) => {
                        plan.keys
                            .entry(id)
                            .or_default()
                            .insert((Vec::new(), super::keys::Fix::Channels(n)));
                    }
                    Err(reason) => plan.cannot.push(Item {
                        rule: finding.rule,
                        object,
                        reason: format!("{}; {reason}", finding.text),
                    }),
                }
            }
            Class::Fix if one && rule.starts_with(INFO_ONE) => {
                plan.catalog = true;
                plan.reconcile = true;
            }
            // No step edits it: class `Cannot`.
            _ => plan.cannot.push(Item {
                rule: finding.rule,
                object,
                reason: finding.text.clone(),
            }),
        }
    }
    if let State::Within { packet, .. } = &state
        && !descriptions.is_empty()
    {
        for found in super::schemas::drops(packet, number, &descriptions) {
            if !plan.drop.contains(&found) {
                plan.drop.push(found);
            }
        }
        let labels = super::schemas::labels(packet, &descriptions);
        plan.schemas = descriptions.into_iter().zip(labels).collect();
    }
    let mut leaving = BTreeSet::new();
    if !plan.annots.is_empty() {
        let listed = listed.unwrap_or_default();
        match super::annotations::removal(doc, &plan.directs, &listed, &plan.annots) {
            Ok(found) => {
                leaving = found;
                plan.remove.extend(annotated);
                // An annotation that leaves every page is on no second one, and a shared array whose
                // annotations all leave lists none (own rule 5.1-2).
                let shared = format!("pdfa{number}:{}", super::annotations::SHARED);
                let ends = Ends::default();
                plan.cannot.retain(|item| {
                    let directs = &plan.directs;
                    let gone = |id| super::annotations::gone(doc, &ends, directs, id, &leaving);
                    item.rule != shared || !item.object.is_some_and(gone)
                });
            }
            Err(refused) => {
                plan.annots.clear();
                plan.cannot.extend(annotated.into_iter().map(|item| Item {
                    reason: format!("{}; {refused}", item.reason),
                    ..item
                }));
            }
        }
    }
    for unchecked in &before.unchecked {
        let Some(row) = rows.get(unchecked.rule) else {
            plan.cannot.extend(page_tree(unchecked));
            continue;
        };
        if row.rule.strength == Strength::Shall
            && !matches!(row.class, Class::Writer | Class::Claim)
        {
            let item = Item {
                rule: unchecked.rule,
                object: None,
                reason: format!("not checked: {}", unchecked.reason),
            };
            if row.class == Class::Field(Field::OutputIntent) {
                unread.push(item);
            } else {
                plan.cannot.push(item);
            }
        }
    }
    output_intent(
        doc, &mut plan, number, target, given, limits, same, &wanted, unread,
    );
    // The claim of `write` writes the catalog packet anew (T105) even without a fix.
    let packet_rule = if one {
        "pdfa1:6.7.9-1"
    } else {
        packet_id(number)
    };
    if let State::Within { packet, .. } = &plan.state {
        let gone: Vec<_> = plan.schemas.iter().map(|(gone, _)| *gone).collect();
        if let Err(error) = xmp::single(packet, &gone, &plan.drop) {
            plan.state = State::Outside {
                reason: format!("the XMP packet cannot be written: {}", error.message),
            };
        }
    }
    match &plan.state {
        State::Outside { reason } => {
            plan.catalog = false;
            plan.cannot.push(Item {
                rule: packet_rule,
                object: metadata,
                reason: reason.clone(),
            });
        }
        State::Broken { id, reason } => {
            plan.catalog = policy == Policy::Remove;
            plan.remove.push(Item {
                rule: packet_rule,
                object: *id,
                reason: format!("{reason}; a new packet from /Info loses its properties"),
            });
        }
        State::Missing => plan.catalog = true,
        State::Within { .. } => {}
    }
    match policy {
        Policy::Keep => {
            let mut all = plan.cannot.clone();
            all.extend(plan.remove.iter().cloned());
            plan.kept = kept(&all);
        }
        Policy::Remove if !plan.cannot.is_empty() => return Err(cannot_conform(&plan.cannot)),
        Policy::Fail if !plan.cannot.is_empty() || !plan.remove.is_empty() => {
            let mut all = plan.cannot.clone();
            all.extend(plan.remove.iter().cloned());
            return Err(cannot_conform(&all));
        }
        Policy::Remove | Policy::Fail => {}
    }
    plan.mark_lifted(doc, number, policy, &leaving);
    Ok(plan)
}

/// An annotation finding of class `Remove` (rows 36–39, 48): the annotation `id` some page
/// lists, or a direct one, is removed with its links (T107); an object no page lists is class
/// `Cannot`.
fn annotation(
    doc: &Document,
    plan: &mut Plan,
    listed: &mut Option<super::annotations::Listed>,
    found: &mut Vec<Item>,
    finding: &Finding,
    id: Option<ObjId>,
) {
    let object = finding.place.object;
    let listed = listed.get_or_insert_with(|| super::annotations::listed(doc));
    match id {
        Some(id) if plan.directs.holds(id) || listed.contains_key(&id) => {
            plan.annots.insert(id);
            found.push(Item {
                rule: finding.rule,
                object,
                reason: finding.text.clone(),
            });
        }
        _ => plan.cannot.push(Item {
            rule: finding.rule,
            object,
            reason: format!("{}; not an annotation of a page", finding.text),
        }),
    }
}

/// Rules of class `P:output_intent` (rows 15, 18): fixed by the field `output_intent`, device
/// colour also by `device_defaults`, the one-profile rule by equal bytes; else class `Cannot`. The
/// field replaces the PDF/A intent only when the file has none, or it is in violation, or a rule of
/// the class is `unchecked` (module `fields`).
#[allow(clippy::too_many_arguments)]
fn output_intent(
    doc: &Document,
    plan: &mut Plan,
    number: u8,
    target: &PdfaTarget,
    given: &Fields,
    limits: &Limits,
    same: Option<(&'static str, Option<ObjId>)>,
    wanted: &[&ifpdf_conform::Finding],
    unread: Vec<Item>,
) {
    let header = fields::header_rule(number);
    let suspect = !unread.is_empty() || wanted.iter().any(|f| local(f.rule) == header);
    let replace = given.intent.is_some() && (suspect || !fields::has_pdfa_intent(doc));
    for item in unread {
        if replace {
            plan.intent = true;
        } else {
            plan.cannot.push(item);
        }
    }
    for finding in wanted {
        let rule = local(finding.rule);
        let model = fields::device_rules(number)
            .into_iter()
            .find(|(device, _)| *device == rule)
            .map(|(_, model)| model);
        let done = match model {
            None => rule == header && replace,
            Some(model) if replace && given.intent.is_some_and(|intent| intent.allows(model)) => {
                true
            }
            Some(model) if given.defaults & model.bit() != 0 => {
                match fields::spot(doc, &finding.place) {
                    Some(spot) => {
                        *plan.defaults.entry(spot).or_default() |= model.bit();
                        continue;
                    }
                    None => false,
                }
            }
            Some(_) => false,
        };
        if done {
            plan.intent = true;
        } else {
            plan.cannot.push(Item {
                rule: finding.rule,
                object: finding.place.object,
                reason: finding.text.clone(),
            });
        }
    }
    let (rule, object) = same.unwrap_or((fields::same_id(number), None));
    let fit = match &target.output_intent {
        Some(intent) if plan.intent => fields::foreign_fit(doc, &intent.profile, limits),
        _ if same.is_some() => super::intents::shared(doc, limits).map(|profile| {
            plan.profile = Some(profile);
        }),
        _ => Ok(()),
    };
    if let Err(reason) = fit {
        plan.cannot.push(Item {
            rule,
            object,
            reason,
        });
    }
}

/// The packet rule of parts 2 and 3 (well-formed XMP).
fn packet_id(number: u8) -> &'static str {
    if number == 3 {
        "pdfa3:6.6.2.1-4"
    } else {
        "pdfa2:6.6.2.1-4"
    }
}

/// The item of a page tree [`Document::drop_null_kids`] would mend, which the table has no row for:
/// no conversion mends it.
fn page_tree(unchecked: &Unchecked) -> Option<Item> {
    (unchecked.rule == PAGE_TREE_RULE).then(|| Item {
        rule: PAGE_TREE_RULE,
        object: None,
        reason: format!(
            "not checked: {}; mend the page tree first (Document::drop_null_kids)",
            unchecked.reason
        ),
    })
}

/// What keeps R1 from the claim: an error finding or an `unchecked` `Shall` rule, except rules the
/// write closes (class `Writer`), the identification rules the claim closes (class `Claim`), and
/// byte findings on bodies the write does not copy: not live, or rewritten by value.
///
pub(crate) fn blockers(doc: &Document, after: &Report, number: u8) -> Vec<Item> {
    let rows = rows();
    let bytes_rules = if number == 1 { BYTES_ONE } else { BYTES };
    let changed: BTreeSet<ObjId> = doc.store().changed().collect();
    let mut items = Vec::new();
    for finding in after
        .findings
        .iter()
        .filter(|finding| finding.level == Level::Error)
    {
        let Some(row) = rows.get(finding.rule) else {
            continue;
        };
        if matches!(row.class, Class::Writer | Class::Claim) {
            continue;
        }
        // The write copies no structural stream of the source.
        let object = finding.place.object;
        if object.is_some_and(|id| doc.store().is_service(id.num)) {
            continue;
        }
        if row.rule.scope == Scope::Bytes {
            let fixable = bytes_rules.contains(&local(finding.rule));
            let rewritten = finding.place.object.is_none_or(|id| {
                !live(doc, id, finding.place.span.as_ref()) || (fixable && changed.contains(&id))
            });
            if rewritten {
                continue;
            }
        }
        items.push(Item {
            rule: finding.rule,
            object: finding.place.object,
            reason: finding.text.clone(),
        });
    }
    for unchecked in &after.unchecked {
        let Some(row) = rows.get(unchecked.rule) else {
            items.extend(page_tree(unchecked));
            continue;
        };
        if row.rule.strength == Strength::Shall
            && !matches!(row.class, Class::Writer | Class::Claim)
        {
            items.push(Item {
                rule: unchecked.rule,
                object: None,
                reason: format!("not checked: {}", unchecked.reason),
            });
        }
    }
    items
}
