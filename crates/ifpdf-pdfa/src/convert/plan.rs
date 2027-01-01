//! The plan of `convert`: refusals at any policy, the class of every violation and `unchecked` rule
//! of R0 under the policy, and claimability of R1 (Principle (e)).
//!
use std::collections::{BTreeMap, BTreeSet, HashMap};

use ifpdf_conform::{
    Error, Finding, Level, Limits, Note, PAGE_TREE_RULE, Place, Report, Scope, Strength, Unchecked,
};
use ifpdf_cos::{Entry, ObjId};
use ifpdf_model::Document;

use super::direct::{self, Directs};
use super::fields::{self, Fields, Spot};
use super::xmp::{self, State};
use super::{CANNOT_CONFORM, KEPT, PdfaTarget, Policy, SIGNED, VERSION};
use crate::chain::Ends;
use crate::checks::Got;
use crate::rules::{Class, Entry as Row, Field};
use crate::tally;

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
    /// `/TR` and `/TR2` that change nothing: taken out at any policy.
    pub tones: BTreeMap<ObjId, BTreeSet<super::removals::Cut>>,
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
    /// `pdfa.kept` notes under `Keep`: [`kept`] of [`Plan::cannot`] and [`Plan::remove`].
    pub kept: Vec<Note>,
}

impl Plan {
    /// What stays under `Keep`.
    fn stays(&self) -> impl Iterator<Item = &Item> {
        self.cannot.iter().chain(&self.remove)
    }

    /// Take the annotations the flattening drew, `drawn`, out of what stays and out of its notes.
    pub(crate) fn forget(&mut self, drawn: impl Fn(ObjId) -> bool) {
        for items in [&mut self.cannot, &mut self.remove] {
            items.retain(|item| !item.object.is_some_and(&drawn));
        }
        if !self.kept.is_empty() {
            self.kept = kept(self.stays());
        }
    }

    /// The `pdfa.kept` notes of `blockers` whose rule no note of the plan names, under `Keep`.
    pub(crate) fn unnamed(&self, blockers: &[Item]) -> Vec<Note> {
        let named: BTreeSet<&str> = self.stays().map(|item| item.rule).collect();
        kept(blockers.iter().filter(|item| !named.contains(item.rule)))
    }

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
    let version = version.and_then(|version| crate::chain::read(doc, version));
    let catalog = version
        .as_ref()
        .and_then(Got::name)
        .and_then(|name| std::str::from_utf8(name).ok())
        .and_then(|text| text.split_once('.'))
        .and_then(|(major, _)| major.parse::<u16>().ok());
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

/// Whether `place` is in the data of a content stream: the content pass names the page, the checks of
/// the object bodies name none. Its span is an offset in that data, not in the file, and no step
/// rewrites the data by value.
fn in_content(place: &Place) -> bool {
    place.page.is_some()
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
fn kept<'i>(items: impl Iterator<Item = &'i Item>) -> Vec<Note> {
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

/// The encoding findings of TrueType fonts the `fonts` field embeds: the embedding writes a lawful font
/// dictionary. R1 judges it again.
struct Embedding<'r> {
    rules: Vec<&'static str>,
    /// How the findings name the fonts that are shown without a program.
    fonts: BTreeSet<&'r str>,
}

impl<'r> Embedding<'r> {
    fn of(before: &'r Report, number: u8, embeds: bool) -> Self {
        let findings = before.findings.iter().filter(|_| embeds);
        Self {
            rules: crate::checks::fonts::encoding_rules(number),
            fonts: findings
                .filter_map(|finding| {
                    let text = finding
                        .text
                        .strip_suffix(crate::checks::fonts::NO_PROGRAM)?;
                    text.strip_suffix(": ")
                })
                // A font no place names.
                .filter(|font| *font != "font")
                .collect(),
        }
    }

    fn mends(&self, finding: &Finding) -> bool {
        let named = finding.text.split_once(": ").map(|(font, _)| font);
        self.rules.contains(&local(finding.rule))
            && named.is_some_and(|font| self.fonts.contains(font))
    }
}

/// Take `cuts` into the plan: a key that refers to null or changes nothing leaves at any policy. Whether
/// any other, a loss, is among them.
fn take_cuts(
    doc: &Document,
    plan: &mut Plan,
    toned: &mut Option<bool>,
    cuts: Vec<(ObjId, super::removals::Cut)>,
) -> bool {
    let mut loss = false;
    for (id, cut) in cuts {
        tally::add("cuts", 1);
        let list = if super::removals::is_null(doc, &plan.directs, id, &cut) {
            &mut plan.nulls
        } else if super::absent::idle(doc, id, &cut)
            && !*toned.get_or_insert_with(|| super::absent::has_tone(doc))
        {
            &mut plan.tones
        } else {
            loss = true;
            &mut plan.cuts
        };
        list.entry(id).or_default().insert(cut);
    }
    loss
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
    let mut toned = None;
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
        tones: BTreeMap::new(),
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
    // What the cuts of several findings share, and the objects whose direct attachments the first
    // finding took.
    let mut known = super::removals::Known::default();
    let mut attached: BTreeMap<ObjId, bool> = BTreeMap::new();
    // The uses of the halftones, scanned once for the fixes of their keys.
    let mut screens = None;
    let mut unread = Vec::new();
    // Wrong extension schema descriptions named by the findings (row 45).
    let mut descriptions = BTreeSet::new();
    let mut described_at = None;
    // The properties of the packet by their place, the names in [`Plan::drop`], the profiles of the
    // intents.
    let places = xmp::Places::of(&state);
    let mut dropped = BTreeSet::new();
    let mut profiles = None;
    // Annotations of the pages, scanned once for the annotation findings, and those
    // findings: class `Remove` unless the removal is refused.
    let mut listed = None;
    let mut annotated = Vec::new();
    let popups = Leaving::of(doc, &mut plan.directs, before, number);
    let embedding = Embedding::of(before, number, target.fonts.is_some());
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
        if popups.holds(finding, &place, row.rule.scope) || embedding.mends(finding) {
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
            // One in content data is no fix, nor a refusal: it can leave with a pop-up, a removed
            // annotation or a page that becomes an image. `blockers` judges what is left.
            Class::Fix if bytes_rules.contains(&rule) => {
                if let Some(id) = object
                    && !in_content(&finding.place)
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
                    &mut known,
                ) {
                    Ok(found) => {
                        let mut stays = found.stays;
                        for (source, cuts) in found.new {
                            let loss = take_cuts(doc, &mut plan, &mut toned, cuts);
                            stays |= loss;
                            if let Some(source) = source {
                                known.taken(rule, source, loss);
                            }
                        }
                        if !stays {
                            continue;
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
                        let held = object.filter(|_| one && rule == super::annotations::FILE);
                        let before = held.and_then(|id| attached.get(&id).copied());
                        if before == Some(true) {
                            continue;
                        }
                        let direct = held.filter(|_| before.is_none()).and_then(|id| {
                            let found = direct::attachments(doc, id);
                            attached.insert(id, found.is_some());
                            found
                        });
                        match direct {
                            Some(entries) => {
                                tally::add("attachments", entries.len());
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
                if rule == described(one) && super::claims::carrier(&places, finding).is_some() => {
            }
            Class::Remove if rule == described(one) || rule == typed(one) => {
                match places.property(finding) {
                    Some(property) => {
                        if policy == Policy::Remove {
                            plan.catalog = true;
                            let (uri, name) = (property.uri.as_str(), property.name.as_str());
                            tally::add("properties", 1);
                            if dropped.insert((uri, name)) {
                                plan.drop.push((uri.to_owned(), name.to_owned()));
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
                        let named = described_at
                            .get_or_insert_with(|| super::schemas::Named::of(packet, number));
                        named.by(rule, span)
                    }
                    _ => None,
                };
                let Some(named) = named else {
                    plan.cannot.push(Item {
                        rule: finding.rule,
                        object,
                        reason: format!(
                            "{}; not a description of the catalog packet the step can name",
                            finding.text
                        ),
                    });
                    continue;
                };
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
                    super::intents::channels_for(doc, id, limits, &mut work, &mut profiles)
                        .map(|n| (id, n))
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
        for (uri, name) in super::schemas::drops(packet, number, &descriptions) {
            if dropped.insert((uri, name)) {
                plan.drop.push((uri.to_owned(), name.to_owned()));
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
            plan.kept = kept(plan.stays());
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

/// The claim the packet cannot take: `error` of [`xmp::claimable`] on the packet `id`, as an item of the
/// rule on the prefix of the identification.
pub(crate) fn prefix(number: u8, id: ObjId, error: &ifpdf_xmp::Error) -> Item {
    Item {
        rule: match number {
            1 => "pdfa1:6.7.11-4",
            2 => "pdfa2:6.6.4-4",
            _ => "pdfa3:6.6.4-4",
        },
        object: Some(id),
        reason: format!("the claim cannot be written: {}", error.message),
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
/// byte findings on bodies the write does not copy: not live, or rewritten by value. The data of a
/// content stream the write copies.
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
        if row.rule.scope == Scope::Bytes && !in_content(&finding.place) {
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

#[cfg(test)]
mod tests {
    use ifpdf_cos::testing::stream_object;

    use crate::convert::{FIXED, KEPT, REMOVED};
    use crate::tally::testing::{convert, notes, of, with_packet};
    use crate::{A1B, A2B, Converted, Policy};

    /// `count` entries by their number.
    fn each(count: usize, entry: impl Fn(usize) -> String) -> String {
        (0..count).map(entry).collect()
    }

    /// The `pdfa.kept` note of `rule`.
    fn kept<'c>(converted: &'c Converted, rule: &str) -> Option<&'c str> {
        let head = format!("{rule}: ");
        let mut notes = notes(converted, KEPT).into_iter();
        notes.find(|note| note.starts_with(&head))
    }

    /// The plan finds the property of a finding by its place and drops the names in one pass. Catches
    /// one of its four walks over the packet made again for each finding.
    #[test]
    fn properties_are_looked_up() {
        const N: usize = 2_000;
        let properties = each(N, |at| format!("<ex:p{at}>x</ex:p{at}>"));
        let objects = with_packet(&format!(
            "<rdf:Description rdf:about=\"\" xmlns:ex=\"http://example.com/ns/\">{properties}\
             </rdf:Description>"
        ));
        let mut walked = Vec::new();
        for policy in [Policy::Remove, Policy::Keep] {
            let (doc, converted) = convert(&objects, &A2B, policy);
            walked.push(of("properties"));
            let crate::convert::xmp::State::Within { packet, .. } =
                crate::convert::xmp::state(&doc)
            else {
                panic!("no packet");
            };
            let left = packet.properties().iter();
            let left = left.filter(|property| property.uri == "http://example.com/ns/");
            if policy == Policy::Keep {
                assert_eq!(left.count(), N);
                let note = kept(&converted, "pdfa2:6.6.2.3.1-1").expect("a note");
                assert!(note.contains(&format!(": {N} kept; first: ")), "{note}");
                assert!(note.contains("p0"), "{note}");
            } else {
                assert_eq!(left.count(), 0);
                let gone = notes(&converted, REMOVED).into_iter();
                let gone: Vec<&str> = gone
                    .filter(|text| text.starts_with("XMP property"))
                    .collect();
                let named =
                    |at: usize| format!("XMP property p{at} (http://example.com/ns/) removed");
                assert_eq!(gone.len(), N);
                let in_order = gone.iter().enumerate();
                assert!(
                    in_order
                        .into_iter()
                        .all(|(at, text)| text.starts_with(&named(at)))
                );
            }
        }
        assert!(walked.iter().all(|steps| *steps <= 10 * N), "{walked:?}");
    }

    /// A description is found by its place, and the wrong ones of a container once. Catches a walk over
    /// the container for each finding.
    #[test]
    fn schemas_are_looked_up() {
        const N: usize = 500;
        // No prefix: a finding at the container; `foo`: one at the field.
        let items = each(N, |at| {
            format!(
                "<rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>s</pdfaSchema:schema>\
                 <pdfaSchema:namespaceURI>http://example.com/{at}/</pdfaSchema:namespaceURI>\
                 <pdfaSchema:foo>x</pdfaSchema:foo></rdf:li>"
            )
        });
        let objects = with_packet(&format!(
            "<rdf:Description rdf:about=\"\" \
             xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
             xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\">\
             <pdfaExtension:schemas><rdf:Bag>{items}</rdf:Bag></pdfaExtension:schemas>\
             </rdf:Description>"
        ));
        let (_, converted) = convert(&objects, &A2B, Policy::Remove);
        let steps = of("descriptions");
        let descriptions = converted.before.findings.iter();
        let found = descriptions.filter(|finding| finding.rule.contains(":6.6.2.3.3-"));
        assert!(
            found.count() >= 2 * N,
            "a finding at a field and one at the container each"
        );
        let removed = converted.removed.iter();
        let removed: Vec<_> = removed.map(|step| (step.kind, step.objects)).collect();
        assert!(removed.contains(&("xmp_descriptions", N)), "{removed:?}");
        // The items, their fields and the findings.
        assert!(steps <= 10 * (N + 3 * N + 2 * N), "{steps} steps");
    }

    /// The profiles of the intents are listed once for the conversion, not for each wrong `/N`.
    #[test]
    fn intents_are_listed_once() {
        const N: usize = 50;
        const SRGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
        let intents = each(N, |at| {
            format!(
                "<< /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (x) \
                 /DestOutputProfile {} 0 R >> ",
                4 + at
            )
        });
        let mut objects = vec![
            format!("<< /Type /Catalog /Pages 2 0 R /OutputIntents [{intents}] >>").into_bytes(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_vec(),
        ];
        objects.extend((0..N).map(|_| stream_object(SRGB, "/N 4")));
        let (_, converted) = convert(&objects, &A1B, Policy::Keep);
        let steps = of("intents");
        let findings = converted.before.findings.iter();
        let wrong = findings.filter(|finding| finding.rule == "pdfa1:6.2.3.2-2");
        assert_eq!(wrong.count(), N);
        let fixed = notes(&converted, FIXED);
        assert!(
            fixed.contains(&&*format!("keys: {N} object(s)")),
            "{fixed:?}"
        );
        // Once for the numbers, once for the one profile they all get.
        assert!(steps <= 2 * N, "{steps} intents read");
    }

    /// 100 states with one type 5 halftone of 100 wrong components.
    fn halftones(states: usize, components: usize) -> Vec<Vec<u8>> {
        let first = 6 + states;
        let named = each(states, |at| format!("/s{at} {} 0 R ", 6 + at));
        let used = each(states, |at| format!("/s{at} gs "));
        let inks = each(components, |at| match at {
            0 => format!("/Default {first} 0 R "),
            at => format!("/c{at} {} 0 R ", first + at),
        });
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R \
                 /Resources << /ExtGState << {named} >> >> >>"
            )
            .into_bytes(),
            stream_object(used.as_bytes(), ""),
            format!("<< /Type /Halftone /HalftoneType 5 {inks} >>").into_bytes(),
        ];
        objects.extend((0..states).map(|_| b"<< /Type /ExtGState /HT 5 0 R >>".to_vec()));
        objects.extend((0..components).map(|_| b"<< /Type /Halftone /HalftoneType 6 >>".to_vec()));
        objects
    }

    /// `annotations` annotations with the one `/AP` of `keys` beside `/N`.
    fn looks(annotations: usize, keys: &str) -> Vec<Vec<u8>> {
        let annots = each(annotations, |at| format!("{} 0 R ", 6 + at));
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> \
                 /Annots [{annots}] >>"
            )
            .into_bytes(),
            stream_object(b"", "/Type /XObject /Subtype /Form /BBox [0 0 9 9]"),
            format!("<< /N 4 0 R {keys} >>").into_bytes(),
        ];
        objects.extend((0..annotations).map(|_| {
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /AP 5 0 R >>".to_vec()
        }));
        objects
    }

    /// A later finding of one halftone or one `/AP` takes no cut again and is counted in the note as
    /// before. Catches the product, a count that turns to 1, and an item for what is a silent mend.
    #[test]
    fn a_second_finding_adds_no_cut() {
        const N: usize = 100;
        let keys = each(N, |at| format!("/k{at} 1 "));
        let cases = [
            ("halftones", halftones(N, N), "pdfa2:6.2.5-4", N),
            ("looks", looks(N, &keys), "pdfa2:6.3.3-2", N),
            ("a null key", looks(N, "/k0 1 /k1 null"), "pdfa2:6.3.3-2", N),
        ];
        let mut wrong = Vec::new();
        for (name, objects, rule, count) in cases {
            let (_, converted) = convert(&objects, &A2B, Policy::Keep);
            let steps = of("cuts");
            if steps > 2 * 2 * N {
                wrong.push(format!("{name}: {steps} cuts"));
            }
            let found = converted.before.findings.iter();
            assert_eq!(
                found.filter(|found| found.rule == rule).count(),
                N,
                "{name}"
            );
            let note = kept(&converted, rule);
            let as_before = note.is_some_and(|note| note.contains(&format!(": {count} kept;")));
            assert!(as_before, "{name}: {note:?}");
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// The direct attachments of a page are listed for its first finding, not for each.
    #[test]
    fn attachments_are_listed_once() {
        const N: usize = 50;
        let annots = each(N, |_| {
            "<< /Type /Annot /Subtype /FileAttachment /Rect [0 0 9 9] /F 4 \
             /FS << /Type /Filespec /F (a) /EF << /F 4 0 R >> >> >> "
                .to_owned()
        });
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> \
                 /Annots [{annots}] >>"
            )
            .into_bytes(),
            stream_object(b"x", "/Type /EmbeddedFile"),
        ];
        let (_, converted) = convert(&objects, &A1B, Policy::Remove);
        let steps = of("attachments");
        let removed = converted.removed.iter();
        let removed: Vec<_> = removed.map(|step| (step.kind, step.objects)).collect();
        assert!(removed.contains(&("annotations", N)), "{removed:?}");
        let (_, converted) = convert(&objects, &A1B, Policy::Keep);
        let note = kept(&converted, "pdfa1:6.1.11-1").expect("a note");
        assert!(
            note.contains(&format!(": {N} kept;")),
            "{steps} items, {note}"
        );
        assert_eq!(steps, N);
    }
}
