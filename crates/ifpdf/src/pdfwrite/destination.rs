//! What `-sColorConversionStrategy=CMYK` converts to, and whether the output intent stays. The
//! first of these gives the destination P: `-sOutputICCProfile`; `-dUsePDFX3Profile=false` — the
//! built-in profile; `-dUsePDFX3Profile[=N]` — the intent the key names in the first input; the
//! intent a definition brings; the printing condition of a PDF/X file (`gs::condition`); the
//! built-in profile. One output document has one destination, that of its first page. The profiles
//! of an input are decoded once.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_model::{Document, Name, ObjId, Object, OutputIntent, Put};
use ifpdf_transform::{ColorTarget, Model, same_profile};

use super::{Piece, model, plan as steps};
use crate::CliError;
use crate::gs::cond::{self, Budget, Embedded, embedded, icc_space};
use crate::gs::condition::{self, Choice, Conditions};
use crate::gs::exec::{Opened, Report};
use crate::gs::pdfmark;
use crate::gs::plan::Plan;
use crate::gs::raster;

/// The conversions of the output documents of a run.
pub(super) struct Destinations<'a> {
    plan: &'a Plan,
    /// The target by the switches and, where they say so, by an intent or a definition.
    base: ColorTarget,
    /// The printing condition of the file is asked.
    of_file: bool,
    /// No definition replaces the output intents, and the target is CMYK.
    keeps: bool,
    inputs: BTreeMap<usize, Input<'a>>,
    /// The line of [`Destinations::kept`] is given once per run.
    told: bool,
}

struct Input<'a> {
    label: &'a str,
    doc: &'a Document,
    conditions: Conditions,
    profiles: Profiles,
}

/// The conversion of one output document.
pub(super) struct Conversion {
    pub target: ColorTarget,
    /// The output intents with the profile P stay: the decoded profiles of the first input.
    pub kept: Option<Profiles>,
}

/// What a list of output intents was made for.
#[derive(Clone, Copy, PartialEq)]
enum Made {
    /// One of its profiles is P.
    Destination,
    /// It has a CMYK profile, or one that does not read, and none is P.
    Another,
    /// It names no CMYK profile.
    Open,
}

impl<'a> Destinations<'a> {
    /// `None` without a conversion. `given` is the condition the definitions bring, `per_page` a
    /// document per page. The lines about the condition go to `report`, once per run.
    pub(super) fn new(
        plan: &'a Plan,
        inputs: impl Iterator<Item = (usize, &'a Opened)>,
        given: &pdfmark::Condition,
        per_page: bool,
        report: &mut Report,
    ) -> Result<Option<Self>, CliError> {
        let Some(mut base) = steps::colors(&plan.switches)? else {
            return Ok(None);
        };
        let mut inputs: BTreeMap<usize, (&Opened, Input<'a>)> = inputs
            .filter_map(|(index, o)| {
                let input = Input {
                    label: &o.label,
                    doc: o.doc.as_ref()?,
                    conditions: Conditions::default(),
                    profiles: Profiles::default(),
                };
                Some((index, (o, input)))
            })
            .collect();
        let cmyk = base.model == Model::Cmyk;
        let key = raster::last(&plan.switches, "UsePDFX3Profile");
        let defined = *given != pdfmark::Condition::Document;
        let of_file = cmyk && key.is_none() && !defined;
        if let (true, Some((o, first))) = (cmyk, inputs.values().next()) {
            let selects = cond::intent_index(&plan.switches).is_some();
            if let Some(key) = key.filter(|_| selects) {
                let refused = |reason: &str| {
                    let text = format!("{}: {reason}", key.raw);
                    Err(CliError::new("switch.unsupported", text))
                };
                if defined {
                    return refused(
                        "with a definition that sets /OutputIntents: each names another destination",
                    );
                }
                match cond::output_profile(first.doc, &plan.switches)?.profile {
                    Some((true, profile)) => {
                        base.sources.cmyk = Arc::clone(&profile);
                        base.destination = profile;
                    }
                    Some((false, _)) => {
                        let label = &o.label;
                        return refused(&format!("{label}: the output intent profile is not CMYK"));
                    }
                    None => {}
                }
            } else if let (None, pdfmark::Condition::Cmyk(profile)) = (key, given) {
                define(plan, &mut base, profile, &o.label, report);
            }
        }
        if of_file {
            let asked = if per_page { usize::MAX } else { 1 };
            for (o, input) in inputs.values_mut().take(asked) {
                // The first page of a document gives the condition: with `%d` every page is one.
                let pages = &o.pages[..o.pages.len().min(asked)];
                input.conditions = condition::conditions(input.doc, pages);
                let lines = condition::lines(plan, input.label, &input.conditions, pages);
                report.warnings.extend(lines);
                for &page in pages {
                    if let Choice::Condition(c) = input.conditions.page(page).choice {
                        let known = Some(Arc::clone(&c.bytes));
                        input.profiles.known.insert(c.profile, known);
                    }
                }
            }
        }
        Ok(Some(Destinations {
            plan,
            base,
            of_file,
            keeps: cmyk && !defined,
            inputs: inputs.into_iter().map(|(at, (_, i))| (at, i)).collect(),
            told: false,
        }))
    }

    /// The conversion of the output document of `pieces`.
    pub(super) fn of(&mut self, pieces: &[Piece<'_>], report: &mut Report) -> Conversion {
        let mut target = self.base.clone();
        let first = &pieces[0];
        if self.of_file
            && let Some(input) = self.inputs.get(&first.index)
            && let Some(&page) = first.pages.first()
        {
            let choice = input.conditions.page(page).choice;
            let [rgb, cmyk, output] = raster::fills(self.plan, &choice);
            for (slot, given) in [
                (&mut target.sources.rgb, rgb),
                (&mut target.sources.cmyk, cmyk),
                (&mut target.destination, output),
            ] {
                if let Some(bytes) = given {
                    *slot = Arc::clone(bytes);
                }
            }
        }
        let kept = match self.keeps && self.kept(pieces, &target.destination, report) {
            true => {
                // `run` then finds no intent of another profile (`keep_only`).
                target.output_intent = None;
                let input = self.inputs.get(&first.index);
                Some(input.map_or_else(Profiles::default, |i| i.profiles.clone()))
            }
            false => None,
        };
        Conversion { target, kept }
    }

    /// The output intent of the first input has the profile `p`, and no page of `pieces` is made
    /// for another CMYK condition, by its own list or by that of its catalog: DeviceCMYK keeps its
    /// numbers, which beside `p` would be stated wrongly. Where only a page forbids it, a line tells
    /// the first one.
    fn kept(&mut self, pieces: &[Piece<'_>], p: &[u8], report: &mut Report) -> bool {
        let mut catalogs: BTreeMap<usize, Made> = BTreeMap::new();
        for piece in pieces {
            let Some(input) = self.inputs.get_mut(&piece.index) else {
                return false;
            };
            // Compared once per profile object of an input.
            let mut seen = BTreeMap::new();
            let doc = input.doc;
            let catalog = *catalogs.entry(piece.index).or_insert_with(|| {
                let list = doc.output_intents().map(|read| read.value);
                input.profiles.made(doc, list, p, &mut seen)
            });
            if piece.index == pieces[0].index && catalog != Made::Destination {
                return false;
            }
            for &number in &piece.pages {
                let own = match doc.page(number as usize) {
                    Some(Ok(page)) => doc.page_output_intents(&page).map(|read| read.value),
                    _ => Ok(Vec::new()),
                };
                let made = match own {
                    Ok(list) if list.is_empty() => catalog,
                    list => input.profiles.made(doc, list, p, &mut seen),
                };
                if made != Made::Another {
                    continue;
                }
                if !std::mem::replace(&mut self.told, true) {
                    report.warnings.push(format!(
                        "Warning: pdf.output_intent: {}: page {number}: its output intent names \
                         another profile than the one the colours went to; the output has no output \
                         intent",
                        piece.label
                    ));
                }
                return false;
            }
        }
        true
    }
}

/// The profile of the output intent a definition brings is the destination, in the slots no switch
/// names (ISO 32000-2, 14.11.5, Table 401; ISO 15930-7, 6.4.2.1), if the engine can convert through
/// it.
fn define(
    plan: &Plan,
    base: &mut ColorTarget,
    profile: &Arc<[u8]>,
    label: &str,
    report: &mut Report,
) {
    let given = |key: &str| raster::last(&plan.switches, key).is_some();
    if given("OutputICCProfile") {
        return;
    }
    if let Err(reason) = condition::usable(profile) {
        report.warnings.push(format!(
            "Warning: pdf.output_intent: {label}: the output intent of a definition is not used: \
             {reason}; the built-in profile serves"
        ));
        return;
    }
    if base.destination != *profile {
        report.warnings.push(format!(
            "Warning: pdf.by_standard: {label}: ISO 32000-2, 14.11.5: the colours go through the \
             profile of the output intent a definition brings; -dUsePDFX3Profile=false: the \
             built-in profile"
        ));
    }
    base.destination = Arc::clone(profile);
    if !given("DefaultCMYKProfile") {
        base.sources.cmyk = Arc::clone(profile);
    }
}

/// The decoded profiles of the output intents of one document.
#[derive(Clone)]
pub(super) struct Profiles {
    /// `None` — the profile does not read.
    known: BTreeMap<ObjId, Option<Arc<[u8]>>>,
    /// One budget for all, as in `gs::condition`.
    budget: Budget,
}

impl Default for Profiles {
    fn default() -> Self {
        Profiles {
            known: BTreeMap::new(),
            budget: Budget::new(),
        }
    }
}

type List = Result<Vec<OutputIntent>, ifpdf_model::Error>;

impl Profiles {
    fn get(&mut self, doc: &Document, id: ObjId) -> Option<&Arc<[u8]>> {
        let budget = &mut self.budget;
        let known = self.known.entry(id).or_insert_with(|| {
            match embedded(doc, id, budget) {
                Ok(Embedded::Bytes(bytes)) => Some(Arc::from(bytes)),
                // No profile: neither P nor another condition.
                Ok(Embedded::Missing | Embedded::NotStream) => Some(Arc::from([].as_slice())),
                Err(_) => None,
            }
        });
        known.as_ref()
    }

    fn one(&mut self, doc: &Document, id: ObjId, p: &[u8]) -> Made {
        match self.get(doc, id) {
            Some(bytes) if same_profile(bytes, p) => Made::Destination,
            Some(bytes) if icc_space(bytes) != Some(b"CMYK".as_slice()) => Made::Open,
            _ => Made::Another,
        }
    }

    fn made(
        &mut self,
        doc: &Document,
        list: List,
        p: &[u8],
        seen: &mut BTreeMap<ObjId, Made>,
    ) -> Made {
        let Ok(list) = list else {
            return Made::Another;
        };
        let mut made = Made::Open;
        for id in list.iter().filter_map(|intent| intent.profile) {
            match *seen.entry(id).or_insert_with(|| self.one(doc, id, p)) {
                Made::Destination => return Made::Destination,
                Made::Another => made = Made::Another,
                Made::Open => {}
            }
        }
        made
    }
}

/// Take every output intent without the profile `p` out of the catalog and the pages of the
/// assembled document, in one edit; an emptied array goes with its key. `profiles` are those of the
/// first input, whose objects keep their numbers. The result: something was removed.
pub(super) fn keep_only(
    doc: &mut Document,
    p: &[u8],
    mut profiles: Profiles,
    label: &str,
) -> Result<bool, CliError> {
    let mut seen = BTreeMap::new();
    let mut left = |doc: &Document, value: Option<&Object>, list: List| {
        let items = match value? {
            Object::Array(items) => items.clone(),
            Object::Ref(id) => match doc.value(*id).ok()??.object()? {
                Object::Array(items) => items.clone(),
                _ => return None,
            },
            _ => return None,
        };
        let list = list.unwrap_or_default();
        let kept: Vec<Object> = list
            .iter()
            .filter(|intent| {
                intent.profile.is_some_and(|id| {
                    *seen.entry(id).or_insert_with(|| profiles.one(doc, id, p)) == Made::Destination
                })
            })
            .filter_map(|intent| items.get(intent.place).cloned())
            .collect();
        (kept.len() < items.len()).then_some(kept)
    };
    let list = doc.output_intents().map(|read| read.value);
    let catalog = left(doc, doc.catalog().get(b"OutputIntents"), list);
    let mut pages: Vec<(usize, Vec<Object>)> = Vec::new();
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let value = page.dict().get(b"OutputIntents");
        if value.is_none() {
            continue;
        }
        let list = doc.page_output_intents(&page).map(|read| read.value);
        pages.extend(left(doc, value, list).map(|kept| (number, kept)));
    }
    if catalog.is_none() && pages.is_empty() {
        return Ok(false);
    }
    doc.edit_pages(|edit| {
        let root = edit.batch().store().root();
        let mut owners: Vec<(ObjId, Vec<Object>)> = root.zip(catalog).into_iter().collect();
        for (number, kept) in pages {
            owners.push((edit.page_id(number)?, kept));
        }
        for (id, kept) in owners {
            edit.batch().edit(id, |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    match kept.is_empty() {
                        true => dict.remove(b"OutputIntents"),
                        false => dict.insert(Name::new("OutputIntents"), Object::Array(kept)),
                    };
                }
                Ok(())
            })?;
        }
        Ok(())
    })
    .map_err(|e| model(label, e))?;
    Ok(true)
}
