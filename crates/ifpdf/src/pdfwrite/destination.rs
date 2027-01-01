//! The profiles of a colour conversion and of the black step, and whether the output intent
//! stays.
//!
//! At `=CMYK` the first of these gives the destination P: `-sOutputICCProfile`;
//! `-dUsePDFX3Profile=false` — the built-in profile; `-dUsePDFX3Profile[=N]` — the intent the key
//! names in the first input; the intent a definition brings; the printing condition of a PDF/X file
//! (`gs::condition`); the built-in profile. At `=RGB` and `=Gray` the printing condition gives
//! sources only: a definition says what the output is, the file what its colours are. The black step
//! goes by the set of the conversion, without one by the set `=CMYK` would take: the numbers stay
//! there too. One output document has one set, that of its first page. The profiles of the first
//! input are decoded once, those of a later one live no longer than its comparison with the first.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_model::{Dict, Document, Name, ObjId, Object, OutputIntent, Put};
use ifpdf_transform::{ColorTarget, Model, Sources, same_profile};

use super::join::names;
use super::{Piece, model, plan as steps};
use crate::CliError;
use crate::gs::cond::{self, Budget, Embedded, embedded, icc_space};
use crate::gs::condition::{self, Answers, Choice, Conditions, List, Listed};
use crate::gs::exec::{Opened, Report};
use crate::gs::parse::Switch;
use crate::gs::pdfmark;
use crate::gs::plan::Plan;
use crate::gs::raster;

/// The conversions of the output documents of a run.
pub(super) struct Destinations<'a> {
    plan: &'a Plan,
    /// The target by the switches and, where they say so, by an intent or a definition; `None`
    /// without a conversion.
    base: Option<ColorTarget>,
    /// The profiles of the black step; `None` without a black key.
    black: Option<Black>,
    /// The printing condition of the file is asked.
    of_file: bool,
    /// A definition replaces the output intents.
    defined: bool,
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
    pub target: Option<ColorTarget>,
    /// The output intents with the profile P stay: the decoded profiles of the first input.
    pub kept: Option<Profiles>,
    /// The set of the black step.
    pub black: Option<Arc<ifpdf_color::Profiles>>,
    /// The joined pages are made for different print conditions: the output intents of the catalog
    /// go ([`take_intents`]), and the claims of the first input with them.
    pub apart: bool,
}

/// The profiles DeviceGray, DeviceRGB and DeviceCMYK are read through, and the output one.
#[derive(Clone)]
struct Set {
    sources: Sources,
    output: Arc<[u8]>,
}

impl Set {
    fn slots(&self) -> [&Arc<[u8]>; 4] {
        let Sources { gray, rgb, cmyk } = &self.sources;
        [gray, rgb, cmyk, &self.output]
    }
}

/// The profiles of the black step.
struct Black {
    /// By the switches and, without a conversion, by a definition.
    base: Set,
    /// The set given last: the files of `%d` share it with the links in it.
    last: (Set, Arc<ifpdf_color::Profiles>),
}

impl Black {
    fn new(switches: &[Switch]) -> Result<Black, CliError> {
        let (sources, output) = steps::slots(switches)?;
        let base = Set { sources, output };
        Ok(Black {
            last: (base.clone(), steps::profiles(switches)?),
            base,
        })
    }

    /// The set beside the conversion `target`, or, without one, with the profiles `given` by the
    /// printing condition.
    fn of(&mut self, target: Option<&ColorTarget>, given: Given<'_>) -> Arc<ifpdf_color::Profiles> {
        let mut set = self.base.clone();
        match target {
            Some(target) => {
                set.sources = target.sources.clone();
                // At `=RGB` and `=Gray` the step writes in the model of the target, and the output
                // slot is that of the switches.
                if target.model == Model::Cmyk {
                    set.output = Arc::clone(&target.destination);
                }
            }
            None => fill(&mut set.sources, &mut set.output, given),
        }
        if set.slots() != self.last.0.slots() {
            let [gray, rgb, cmyk, output] = set.slots().map(Arc::clone);
            let profiles = ifpdf_color::Profiles::new(gray, rgb, cmyk, output);
            self.last = (set, Arc::new(profiles));
        }
        Arc::clone(&self.last.1)
    }
}

/// The RGB, CMYK and output profiles a printing condition gives ([`raster::fills`]).
type Given<'c> = [Option<&'c Arc<[u8]>>; 3];

fn fill(sources: &mut Sources, output: &mut Arc<[u8]>, given: Given<'_>) {
    for (slot, given) in [&mut sources.rgb, &mut sources.cmyk, output]
        .into_iter()
        .zip(given)
    {
        if let Some(bytes) = given {
            *slot = Arc::clone(bytes);
        }
    }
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
    /// `given` is the condition the definitions bring, `per_page` a document per page. The lines
    /// about the condition go to `report`, once per run. Without a conversion and a black key
    /// neither claim nor intent is read.
    pub(super) fn new(
        plan: &'a Plan,
        inputs: impl Iterator<Item = (usize, &'a Opened)>,
        given: &pdfmark::Condition,
        per_page: bool,
        report: &mut Report,
    ) -> Result<Self, CliError> {
        let mut base = steps::colors(&plan.switches)?;
        let mut black = match steps::blackens(&plan.switches) {
            true => Some(Black::new(&plan.switches)?),
            false => None,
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
        let model = base.as_ref().map(|base| base.model);
        let cmyk = model == Some(Model::Cmyk);
        let key = raster::last(&plan.switches, "UsePDFX3Profile");
        let defined = *given != pdfmark::Condition::Document;
        let additive = matches!(model, Some(Model::Rgb | Model::Gray));
        let of_file =
            (model.is_some() || black.is_some()) && key.is_none() && (additive || !defined);
        let first = inputs.values().next();
        let mut usable = true;
        if let (Some(base), Some((o, first))) = (base.as_mut().filter(|_| cmyk), first) {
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
            } else if let (None, pdfmark::Condition::Cmyk { profile, .. }) = (key, given) {
                let ColorTarget {
                    sources,
                    destination,
                    ..
                } = base;
                let use_of_it = "the colours go through";
                usable = define(
                    plan,
                    sources,
                    destination,
                    profile,
                    (&o.label, use_of_it),
                    report,
                );
            }
        } else if let (None, Some(black), Some((o, _))) = (model, &mut black, first)
            && let (None, pdfmark::Condition::Cmyk { profile, .. }) = (key, given)
        {
            let Set { sources, output } = &mut black.base;
            let use_of_it = "the black keys judge by";
            define(
                plan,
                sources,
                output,
                profile,
                (&o.label, use_of_it),
                report,
            );
        }
        if let (Some(base), Some((o, _)), true) = (&base, first, usable)
            && misfit(plan, base, given)
        {
            report.warnings.push(format!(
                "Warning: pdf.output_intent: {}: the output intent of the definition names another \
                 profile than the one the colours went to",
                o.label
            ));
        }
        if of_file {
            let asked = if per_page { usize::MAX } else { 1 };
            for (o, input) in inputs.values_mut().take(asked) {
                // The first page of a document gives the condition: with `%d` every page is one.
                let pages = &o.pages[..o.pages.len().min(asked)];
                input.conditions = condition::conditions(input.doc, pages);
                let lines = condition::lines(plan, input.label, &input.conditions, pages);
                super::once(report, lines);
                for &page in pages {
                    if let Choice::Condition(c) = input.conditions.page(page).choice {
                        let known = Some(Arc::clone(&c.bytes));
                        input.profiles.known.insert(c.profile, known);
                    }
                }
            }
        }
        Ok(Destinations {
            plan,
            base,
            black,
            of_file,
            defined,
            keeps: cmyk && !defined,
            inputs: inputs.into_iter().map(|(at, (_, i))| (at, i)).collect(),
            told: false,
        })
    }

    /// The conversion of the output document of `pieces`.
    pub(super) fn of(&mut self, pieces: &[Piece<'_>], report: &mut Report) -> Conversion {
        let mut target = self.base.clone();
        let first = &pieces[0];
        let choice = match (self.inputs.get(&first.index), first.pages.first()) {
            (Some(input), Some(&page)) if self.of_file => input.conditions.page(page).choice,
            _ => Choice::Nothing,
        };
        // At `=RGB` and `=Gray` the destination is not the condition's, and at `=RGB` DeviceRGB
        // keeps its numbers.
        let model = target.as_ref().map(|target| target.model);
        let [rgb, cmyk, output] = raster::fills(self.plan, &choice);
        let given = match model {
            None | Some(Model::Cmyk) => [rgb, cmyk, output],
            Some(Model::Gray) => [rgb, cmyk, None],
            Some(Model::Rgb) => [None, cmyk, None],
        };
        if let Some(target) = &mut target {
            fill(&mut target.sources, &mut target.destination, given);
        }
        let black = self.black.as_mut();
        let black = black.map(|black| black.of(target.as_ref(), given));
        let mut kept = None;
        if let Some(target) = &mut target
            && self.keeps
            && self.kept(pieces, &target.destination, report)
        {
            // `run` then finds no intent of another profile (`keep_only`).
            target.output_intent = None;
            let input = self.inputs.get(&first.index);
            kept = Some(input.map_or_else(Profiles::default, |i| i.profiles.clone()));
        }
        let apart = match model {
            None if !self.defined => self.apart(pieces),
            _ => None,
        };
        if let Some((label, page)) = apart {
            report.warnings.push(format!(
                "Warning: pdf.output_intent: {label}: page {page}: its output intent names another \
                 print condition than that of {}; the output has no output intent",
                first.label
            ));
        } else if self.of_file
            && model != Some(Model::Cmyk)
            && let Some((label, page)) = self.unserved(pieces, &choice, model)
        {
            report.warnings.push(format!(
                "Warning: pdf.output_intent: {label}: page {page}: its output intent is not used: \
                 the profiles of the first page serve every page of the output; run the inputs \
                 apart to use it"
            ));
        }
        Conversion {
            target,
            kept,
            black,
            apart: apart.is_some(),
        }
    }

    /// The first page of a later input made for another print condition than the one the catalog of
    /// the first input states by its PDF/X intent, which the output would say of every page (ISO
    /// 15930-7, 6.4.2.1: one document has one condition). A page that states nothing forbids
    /// nothing.
    fn apart<'p>(&self, pieces: &[Piece<'p>]) -> Option<(&'p str, u32)> {
        let index = pieces[0].index;
        if pieces.iter().all(|piece| piece.index == index) {
            return None;
        }
        let doc = self.inputs.get(&index)?.doc;
        let list = doc.output_intents().ok()?.value;
        let intent = list.iter().find(|intent| steps::is_pdfx(intent))?;
        let name = Named::of(doc, intent);
        let mut own = Profiles::default();
        let mut bytes = || own.stream(doc, intent.profile?);
        let of_pages = |doc: &Document| condition::claim(doc).is_some_and(|claim| claim.of_pages);
        let mut first_of_pages = None;
        self.later(pieces, |other, pages| {
            let mut profiles = Profiles::default();
            let mut another = |list: List| {
                let Ok(list) = list else { return true };
                stated(other, &list, &mut profiles).is_some_and(|intent| {
                    !same_condition(&name, &Named::of(other, intent), || {
                        let its = intent.profile.and_then(|id| profiles.stream(other, id));
                        [bytes(), its]
                    })
                })
            };
            let (mut catalog, mut its_pages) = (None, None);
            // Whether a page with a list of its own states another condition.
            let mut answers: Answers<Option<bool>> = Answers::default();
            pages.iter().copied().find(|&number| {
                let own = answers.page(other, number, |read, _| {
                    // The claims are read only for a page with a list of its own.
                    let list = condition::own(read, number, &mut Vec::new())?;
                    if *first_of_pages.get_or_insert_with(|| of_pages(doc)) {
                        // The page speaks for itself in the output (ISO 32000-2, 14.11.5).
                        return Some(false);
                    }
                    let counts = *its_pages.get_or_insert_with(|| of_pages(other));
                    counts.then(|| another(list))
                });
                own.flatten().unwrap_or_else(|| {
                    *catalog.get_or_insert_with(|| {
                        another(other.output_intents().map(|read| read.value))
                    })
                })
            })
        })
    }

    /// The first page of a later input whose printing condition can be used and would give another
    /// set than `first`, the choice of the first page, and is not the same condition: the set of the
    /// first page takes something away from it. At `=RGB` an RGB condition does nothing in a run of
    /// its own either, so nothing is taken from it.
    fn unserved<'p>(
        &self,
        pieces: &[Piece<'p>],
        first: &Choice,
        model: Option<Model>,
    ) -> Option<(&'p str, u32)> {
        let own = match first {
            Choice::Condition(condition) => {
                let doc = self.inputs.get(&pieces[0].index)?.doc;
                let number = *pieces[0].pages.first()?;
                let own = self.inputs[&pieces[0].index].conditions.page(number).own;
                Some((named(doc, own.then_some(number)), &condition.bytes))
            }
            _ => None,
        };
        self.later(pieces, |doc, pages| {
            let found = condition::conditions(doc, pages);
            let another = |page: &condition::OfPage, list: List| {
                let Choice::Condition(condition) = &page.choice else {
                    return false;
                };
                if model == Some(Model::Rgb) && condition.model != ifpdf_icc::Model::Cmyk {
                    return false;
                }
                let same = || {
                    own.as_ref().is_some_and(|(name, bytes)| {
                        same_condition(name, &Named::pdfx(doc, list), || {
                            [bytes, &condition.bytes].map(|bytes| Some(Arc::clone(bytes)))
                        })
                    })
                };
                !raster::same(self.plan, first, &page.choice) && !same()
            };
            let mut catalog = None;
            let mut answers: Answers<bool> = Answers::default();
            pages.iter().copied().find(|&number| {
                let page = found.page(number);
                if page.own {
                    let judge = |read: Listed, _: &Dict| another(&page, read.map(|r| r.value));
                    // A page with a list of its own has been read.
                    return answers.page(doc, number, judge).unwrap_or(false);
                }
                *catalog.get_or_insert_with(|| {
                    another(&page, doc.output_intents().map(|read| read.value))
                })
            })
        })
    }

    /// The first page of a later input that `judge` names of its document and selected pages. What
    /// `judge` decodes of an input goes with it: a join of many files does not hold their profiles.
    fn later<'p>(
        &self,
        pieces: &[Piece<'p>],
        mut judge: impl FnMut(&Document, &[u32]) -> Option<u32>,
    ) -> Option<(&'p str, u32)> {
        let first = pieces[0].index;
        pieces
            .chunk_by(|a, b| a.index == b.index)
            .filter(|run| run[0].index != first)
            .find_map(|run| {
                let doc = self.inputs.get(&run[0].index)?.doc;
                let pages: Vec<u32> = run.iter().flat_map(|p| p.pages.iter().copied()).collect();
                judge(doc, &pages).map(|page| (run[0].label, page))
            })
    }

    /// The output intent of the first input has the profile `p`, and no page of `pieces` is made
    /// for another CMYK condition, by its own list or by that of its catalog: DeviceCMYK keeps its
    /// numbers, which beside `p` would be stated wrongly. Where only a page forbids it, a line tells
    /// the first one.
    fn kept(&mut self, pieces: &[Piece<'_>], p: &[u8], report: &mut Report) -> bool {
        let mut catalogs: BTreeMap<usize, Made> = BTreeMap::new();
        let mut answers: BTreeMap<usize, Answers<Made>> = BTreeMap::new();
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
                let answers = answers.entry(piece.index).or_default();
                let made = answers.page(doc, number, |read, _| match read.map(|r| r.value) {
                    Ok(list) if list.is_empty() => catalog,
                    list => input.profiles.made(doc, list, p, &mut seen),
                });
                let made = made.unwrap_or(catalog);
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
/// it: `false`, with a line, where it cannot. `line` is the label of the line and what it says of the
/// use of the profile.
fn define(
    plan: &Plan,
    sources: &mut Sources,
    destination: &mut Arc<[u8]>,
    profile: &Arc<[u8]>,
    line: (&str, &str),
    report: &mut Report,
) -> bool {
    let (label, use_of_it) = line;
    let given = |key: &str| raster::last(&plan.switches, key).is_some();
    if given("OutputICCProfile") {
        return true;
    }
    if let Err(reason) = condition::usable(profile) {
        report.warnings.push(format!(
            "Warning: pdf.output_intent: {label}: the output intent of a definition is not used: \
             {reason}; the built-in profile serves"
        ));
        return false;
    }
    if *destination != *profile {
        report.warnings.push(format!(
            "Warning: pdf.by_standard: {label}: ISO 32000-2, 14.11.5: {use_of_it} the profile of \
             the output intent a definition brings; -dUsePDFX3Profile=false: the built-in profile"
        ));
    }
    *destination = Arc::clone(profile);
    if !given("DefaultCMYKProfile") {
        sources.cmyk = Arc::clone(profile);
    }
    true
}

/// The output intent of a definition states another output than the one the colours of the conversion
/// `target` go to; it is written all the same, as asked. At `=RGB` an RGB profile beside the
/// built-in one is not judged: files of sRGB differ. At `=Gray` nothing is: DeviceGray is the black
/// of a CMYK condition (ISO 15930-7, 6.4.2.4) and gray in an RGB one.
fn misfit(plan: &Plan, target: &ColorTarget, given: &pdfmark::Condition) -> bool {
    let profile = match given {
        pdfmark::Condition::Cmyk { profile, .. } | pdfmark::Condition::NotCmyk(Some(profile)) => {
            profile
        }
        pdfmark::Condition::Document | pdfmark::Condition::NotCmyk(None) => return false,
    };
    let another = || !same_profile(profile, &target.destination);
    match target.model {
        Model::Cmyk => another(),
        Model::Rgb if icc_space(profile) == Some(b"RGB ".as_slice()) => {
            raster::last(&plan.switches, "OutputICCProfile").is_some() && another()
        }
        Model::Rgb => true,
        Model::Gray => false,
    }
}

/// `/OutputConditionIdentifier` and `/RegistryName` of an output intent as text; empty without the
/// key.
#[derive(Clone, Debug, Default, PartialEq)]
struct Named {
    identifier: String,
    registry: String,
}

impl Named {
    fn of(doc: &Document, intent: &OutputIntent) -> Named {
        let text = |bytes: &[u8]| ifpdf_model::text(bytes);
        let registry = match intent.value.dict().and_then(|d| d.get(b"RegistryName")) {
            Some(Object::Str(bytes)) => text(bytes),
            Some(Object::Ref(id)) => match doc.value(*id) {
                Ok(Some(value)) => match value.object() {
                    Some(Object::Str(bytes)) => text(bytes),
                    _ => String::new(),
                },
                _ => String::new(),
            },
            _ => String::new(),
        };
        Named {
            identifier: (intent.condition_identifier.as_deref()).map_or_else(String::new, text),
            registry,
        }
    }

    /// The name of the PDF/X intent of `list`.
    fn pdfx(doc: &Document, list: List) -> Named {
        let list = list.unwrap_or_default();
        let intent = list.iter().find(|intent| steps::is_pdfx(intent));
        intent.map_or_else(Named::default, |intent| Named::of(doc, intent))
    }

    /// The name stands for one printing condition: it is registered, and is not `Custom` (ISO
    /// 15930-7, 6.4.2.1).
    fn tells(&self) -> bool {
        !self.registry.is_empty() && !self.identifier.is_empty() && self.identifier != "Custom"
    }
}

/// The name of the PDF/X intent of the catalog, or of page `own`.
fn named(doc: &Document, own: Option<u32>) -> Named {
    match own {
        Some(number) => Answers::default()
            .page(doc, number, |read, _| {
                Named::pdfx(doc, read.map(|r| r.value))
            })
            .unwrap_or_default(),
        None => Named::pdfx(doc, doc.output_intents().map(|read| read.value)),
    }
}

/// The intent of `list` that names the printing condition: the PDF/X one, else the first with a CMYK
/// profile.
fn stated<'l>(
    doc: &Document,
    list: &'l [OutputIntent],
    profiles: &mut Profiles,
) -> Option<&'l OutputIntent> {
    let mut cmyk = |intent: &&OutputIntent| {
        let bytes = intent.profile.and_then(|id| profiles.stream(doc, id));
        bytes.is_some_and(|bytes| icc_space(&bytes) == Some(b"CMYK".as_slice()))
    };
    (list.iter().find(|intent| steps::is_pdfx(intent)))
        .or_else(|| list.iter().find(|intent| cmyk(intent)))
}

/// Two output intents state one printing condition: the same registered name, or else the same
/// profile. The files of one registered condition hold profiles of different bytes, so the name
/// comes first; `profiles` are asked only where the names do not decide.
fn same_condition(a: &Named, b: &Named, profiles: impl FnOnce() -> [Option<Arc<[u8]>>; 2]) -> bool {
    if a.tells() && a == b {
        return true;
    }
    match profiles() {
        [Some(a), Some(b)] => same_profile(&a, &b),
        _ => false,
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

    /// The profile, if there is one that decodes.
    fn stream(&mut self, doc: &Document, id: ObjId) -> Option<Arc<[u8]>> {
        self.get(doc, id).filter(|bytes| !bytes.is_empty()).cloned()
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

/// Take `/OutputIntents` out of the catalog of the assembled document, whole: a PDF/A intent beside
/// the PDF/X one has the same profile (ISO 19005-2, 6.2.3). The lists of single pages stay. The
/// result is what the catalog held, for the flattening.
pub(super) fn take_intents(doc: &mut Document, label: &str) -> Result<Vec<OutputIntent>, CliError> {
    let list = doc.output_intents().map_err(|e| model(label, e))?.value;
    doc.batch(|batch| names::set_catalog(batch, "OutputIntents", None))
        .map_err(|e| model(label, e))?;
    Ok(list)
}

/// Take every output intent without the profile `p` out of the catalog and the pages of the
/// assembled document, in one edit; an emptied array goes with its key. What stays of an array by
/// reference is one new object for all that share it; the old one is as it was. `profiles` are
/// those of the first input, whose objects keep their numbers. The result: something was removed.
///
pub(super) fn keep_only(
    doc: &mut Document,
    p: &[u8],
    mut profiles: Profiles,
    label: &str,
) -> Result<bool, CliError> {
    let mut seen = BTreeMap::new();
    // What stays of each array that changes, and whether it is given by reference.
    let mut left: Vec<(Vec<Object>, bool)> = Vec::new();
    let mut judge = |doc: &Document, list: List, owner: &Dict| {
        let value = owner.get(b"OutputIntents")?;
        let list = list.unwrap_or_default();
        let stays = |intent: &&OutputIntent| {
            intent.profile.is_some_and(|id| {
                *seen.entry(id).or_insert_with(|| profiles.one(doc, id, p)) == Made::Destination
            })
        };
        let kept = names::look(doc, Some(value), |array| {
            let Object::Array(items) = array else {
                return None;
            };
            let kept = list.iter().filter(stays);
            let kept: Vec<Object> = kept
                .filter_map(|intent| items.get(intent.place).cloned())
                .collect();
            (kept.len() < items.len()).then_some(kept)
        });
        left.push((kept.ok().flatten().flatten()?, value.as_ref_id().is_some()));
        Some(left.len() - 1)
    };
    let mut answers: Answers<Option<usize>> = Answers::default();
    let catalog = answers.catalog(doc, |read, owner| judge(doc, read.map(|r| r.value), owner));
    let mut pages: Vec<(usize, usize)> = Vec::new();
    for number in 1..=doc.page_count() {
        let page = u32::try_from(number).unwrap_or(u32::MAX);
        let kept = answers.page(doc, page, |read, owner| {
            judge(doc, read.map(|r| r.value), owner)
        });
        pages.extend(kept.flatten().map(|kept| (number, kept)));
    }
    if catalog.is_none() && pages.is_empty() {
        return Ok(false);
    }
    doc.edit_pages(|edit| {
        let root = edit.batch().store().root();
        let mut owners: Vec<(ObjId, usize)> = root.zip(catalog).into_iter().collect();
        for (number, kept) in pages {
            owners.push((edit.page_id(number)?, kept));
        }
        let mut written: BTreeMap<usize, Object> = BTreeMap::new();
        for (id, at) in owners {
            let value = match (written.get(&at), left.get(at)) {
                (Some(known), _) => Some(known.clone()),
                (None, Some((kept, by_reference))) if !kept.is_empty() => {
                    let mut value = Object::Array(kept.clone());
                    if *by_reference {
                        value = Object::Ref(edit.batch().add(Put::Object(value))?);
                        written.insert(at, value.clone());
                    }
                    Some(value)
                }
                _ => None,
            };
            edit.batch().edit(id, |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    match value {
                        None => dict.remove(b"OutputIntents"),
                        Some(value) => dict.insert(Name::new("OutputIntents"), value),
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

#[cfg(test)]
mod tests {
    use super::super::join::names::steps;
    use super::super::plan;
    use super::*;
    use crate::gs::condition::tests::{paged, plan_of, stream};

    /// Which of two stated conditions are one: a registered name with other profile bytes, a
    /// name that tells nothing, no name in common.
    #[test]
    fn one_condition_by_name_or_profile() {
        const ICC: &str = "http://www.color.org";
        let named = |identifier: &str, registry: &str| Named {
            identifier: identifier.to_owned(),
            registry: registry.to_owned(),
        };
        let rows = [
            (("FOGRA39", ICC), ("FOGRA39", ICC), ["a", "b"], true),
            (("FOGRA39", ""), ("FOGRA39", ""), ["a", "b"], false),
            (("Custom", ICC), ("Custom", ICC), ["a", "b"], false),
            (("FOGRA39", ICC), ("FOGRA51", ICC), ["a", "a"], true),
            (("X", ICC), ("X", "http://example.org"), ["a", "b"], false),
            (("X", ""), ("X", ""), ["", ""], false),
        ];
        for (a, b, profiles, same) in rows {
            let profiles = || profiles.map(|p| (!p.is_empty()).then(|| Arc::from(p.as_bytes())));
            let got = same_condition(&named(a.0, a.1), &named(b.0, b.1), profiles);
            assert_eq!(got, same, "{a:?} {b:?}");
        }
    }

    const MANY: usize = 100;
    const PSO: &[u8] =
        include_bytes!("../../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    const ISO: &[u8] = include_bytes!("../../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

    /// The objects from 4 on: the list `[7 0 R … 8 0 R]` of `len` items and `more`, the profiles `a`
    /// and `b`, an intent without a profile, a registered PDF/X intent with `a` and one with `b`.
    fn intents(len: usize, more: &str, a: &[u8], b: &[u8]) -> Vec<Vec<u8>> {
        let named = |profile: u32| {
            format!(
                "<< /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) /RegistryName \
                 (http://www.color.org) /DestOutputProfile {profile} 0 R >>"
            )
        };
        vec![
            format!("[{} 8 0 R {more}]", "7 0 R ".repeat(len - 1)).into_bytes(),
            stream(a),
            stream(b),
            b"<< /S /X /OutputConditionIdentifier (x) >>".to_vec(),
            named(5).into_bytes(),
            named(6).into_bytes(),
        ]
    }

    /// The conversion of the first page of `docs[0]` and all pages of the others, with the lines of
    /// the report and the items listed.
    fn of(
        plan: &Plan,
        base: Option<ColorTarget>,
        of_file: bool,
        docs: &[&Document],
    ) -> (Conversion, Vec<String>, usize) {
        let inputs = docs.iter().enumerate().map(|(at, doc)| {
            let input = Input {
                label: "x",
                doc,
                conditions: condition::conditions(doc, &[1]),
                profiles: Profiles::default(),
            };
            (at, input)
        });
        let mut destinations = Destinations {
            plan,
            keeps: base.is_some(),
            base,
            black: None,
            of_file,
            defined: false,
            inputs: inputs.collect(),
            told: false,
        };
        let (bytes, keys) = (ifpdf_model::Bytes::from(Vec::new()), Default::default());
        let external_files = Default::default();
        let pieces: Vec<Piece<'_>> = (docs.iter().enumerate())
            .map(|(index, doc)| Piece {
                index,
                label: "x",
                bytes: &bytes,
                keys: &keys,
                pages: (1..).take(doc.page_count()).collect(),
                run: &[],
                external_files: &external_files,
            })
            .collect();
        let mut report = Report::default();
        steps::take();
        let conversion = destinations.of(&pieces, &mut report);
        (conversion, report.warnings, steps::take())
    }

    /// A hundred pages share a list of a hundred intents, the last of which lets each search go
    /// on to the last page: it is listed once a question.
    #[test]
    fn a_shared_list_is_judged_once() {
        let shared = |_| "/OutputIntents 4 0 R".to_owned();
        let catalog = "/OutputIntents [8 0 R]";
        // The intents of the pages have the profile the colours go to.
        let plan = plan_of(&["-sDEVICE=pdfwrite", "-sColorConversionStrategy=CMYK"]);
        let base = plan::colors(&plan.switches).expect("the target");
        let p = Arc::clone(&base.as_ref().expect("a conversion").destination);
        let doc = paged(
            "PDF/X-6",
            catalog,
            &intents(MANY, "", &p, PSO),
            MANY,
            shared,
        );
        let (found, lines, steps) = of(&plan, base, false, &[&doc]);
        assert!(found.kept.is_some() && lines.is_empty(), "{lines:?}");
        assert!(steps < 10 * MANY, "kept: {steps}");

        // The registered name of the first input with another profile.
        let plan = plan_of(&["-sDEVICE=pdfwrite"]);
        let first = paged("PDF/X-4", catalog, &intents(1, "", PSO, ISO), 1, |_| {
            String::new()
        });
        let later = paged("PDF/X-6", "", &intents(MANY, "", ISO, PSO), MANY, shared);
        for (name, of_file) in [("apart", false), ("apart and unserved", true)] {
            let (found, lines, steps) = of(&plan, None, of_file, &[&first, &later]);
            assert!(!found.apart && lines.is_empty(), "{lines:?}");
            assert!(steps < 10 * MANY, "{name}: {steps}");
        }
    }

    /// The list that a hundred pages share is listed once, and what stays of it is one new object
    /// for all of them. A direct one stays direct.
    #[test]
    fn a_shared_list_stays_one_object() {
        let keys = |n: usize| match n <= MANY {
            true => "/OutputIntents 4 0 R".to_owned(),
            false => "/OutputIntents [8 0 R 9 0 R]".to_owned(),
        };
        let objects = intents(MANY - 1, "9 0 R", ISO, PSO);
        let mut doc = paged("PDF/X-6", "", &objects, MANY + 1, keys);
        steps::take();
        assert!(keep_only(&mut doc, ISO, Profiles::default(), "x").expect("writes"));
        let steps = steps::take();
        let list = |n: usize| {
            let page = doc.page(n).expect("a page").expect("reads");
            page.dict().get(b"OutputIntents").cloned().expect("a list")
        };
        let stays = Object::Array(vec![Object::Ref(ObjId::new(8, 0))]);
        assert_eq!(list(MANY + 1), stays);
        assert!(steps < 10 * MANY, "{steps}");
        let first = list(1);
        assert!((1..=MANY).all(|n| list(n) == first), "one object");
        assert!(first.as_ref_id().is_some_and(|id| id.num != 4), "{first:?}");
        let new = super::super::join::names::deref(&doc, Some(&first)).expect("reads");
        assert_eq!(new, Some(stays));
    }
}
