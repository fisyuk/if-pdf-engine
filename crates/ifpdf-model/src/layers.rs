//! Layers (§8.11) — for print only, by the Ghostscript 10.08.0 rule, and where gs on a valid
//! input contradicts the standard — by the standard (decision 2026-11-29 'the standard outranks
//! gs').
//!
//!
//! The OCG state: `/BaseState /OFF` turns off all OCGs, then `/ON`; otherwise all are `ON`, and
//! `/ON` is not read; then `/OFF`, and with `/BaseState /OFF` too; then each `/AS` with `/Event
//! /Print` by `/Usage /Print /PrintState`. `/Category`, `/Configs`, `/RBGroups` do not act; where
//! the result diverges from the standard — `pdf.gs_reading`.
//!
//! By the standard, with `pdf.by_standard` where gs draws differently: an OCG with an intent
//! without `View` does not affect visibility (§8.11.2.3) if the `/Intent` in `/D` is absent or is
//! `/View` (Table 99; otherwise — as gs, `pdf.oc`); without `/OCProperties` everything is visible
//! (§8.11.4.2); an OCMD with one OCG given as a dictionary that is not in `/AS` — by `/P` from the
//! OCG state, `/Usage` without `/AS` does not act (§8.11.4.4). An OCG from `/AS` of such an OCMD —
//! as gs (`/Usage` over `/P`, `pdf.gs_reading`). A direct OCG dictionary is 'object 0', as in gs
//! (measurement Z1). An entry that is null or refers to a null or a missing object is the absent
//! key (§7.3.7, §7.3.10): `/BaseState` of `/D` is ON, OCMD `/P` is AnyOn, and an OCMD without
//! `/OCGs` is visible, where gs draws the groups of `/OFF` or reads the OCMD by `/BaseState`; so is
//! an OCMD whose `/OCGs` names no group (Table 97). An OCMD with a visibility expression is drawn
//! by it (§8.11.2.2, [`read_expression`]), where gs reads `/OCGs` and `/P`; a `/VE` that is no
//! expression is passed over, as in gs.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use ifpdf_cos::{Body, Dict, Error, ObjId, Object, Parsed, Warning};

use crate::Read;
use crate::document::Document;
use crate::read::{
    ABSENT, GS_REPAIR, Got, Nulls, Reach, Reader, SKIPPED, Unusable, kind_of, limit, loop_refusal,
    malformed, number, warning,
};

/// The code 'by the standard, gs differently' (decision 2026-11-29; `ifpdf_content::BY_STANDARD`).
const BY_STANDARD: &str = "pdf.by_standard";

/// `null` for a reference to a missing object read as null without a copy.
static NULL: Object = Object::Null;
use crate::value::Value;

mod alternates;
mod config;

pub use alternates::{AlternateConfiguration, AlternateState};
pub use config::{LayerConfiguration, LayerItem, LayerOrder};

/// Why a reading has no `/OCProperties`: it chooses the text of its absent `pdf.oc` notes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Absence {
    /// The catalog has none, or a reading reads the key as absent ([`Document::layers`]).
    File,
    /// The key is refused ([`Document::layers_absent`]).
    Refused,
    /// The caller chose to draw without optional content ([`Document::layers_ignored`]).
    Ignored,
}

/// Which states of optional content a page is read by: the choice of a render and of the text
/// list. [`Document::chosen_layers`] gives the layers of a choice.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LayerChoice {
    /// The file's reading ([`Document::layers`]) with its warnings.
    #[default]
    Document,
    /// No optional content: the reading of a catalog without `/OCProperties` (ISO 32000-2
    /// §8.11.4.2, [`Document::layers_ignored`]), every OCG on. `/OCProperties` is not read, so a
    /// document whose `/OCProperties` is refused draws. The caller chose it, so there is neither
    /// the `pdf.oc` note about the missing `/OCProperties` nor a `pdf.by_standard` note from it;
    /// every other note and refusal of optional content stays.
    Absent,
    /// The file's reading with the caller's state per OCG, by `[num, gen]`
    /// ([`Layers::with_states`]): each listed OCG takes its state over `/D` and `/AS`, the
    /// unlisted ones keep the file's reading. The drawing equals that of a copy whose `/D` sets
    /// those states and that has no `/AS`. An OCG whose intent makes it not affect visibility
    /// (§8.11.2.3) is drawn as without a state. Each id must be an OCG of the catalog `/OCGs`:
    /// another one, every id of a document without `/OCProperties` included, is an error of the
    /// options before the page is read. The warnings of the file's reading stay.
    States(BTreeMap<[u32; 2], bool>),
}

/// Why [`Document::chosen_layers`] gives no layers.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum LayerChoiceError {
    /// The layer `[num, gen]` of [`LayerChoice::States`] is not in the catalog `/OCGs`.
    Unknown([u32; 2]),
    /// The document is refused at its optional content.
    Pdf(Error),
}

impl std::fmt::Display for LayerChoiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LayerChoiceError::Unknown([num, r#gen]) => {
                write!(f, "layer {num} {gen} is not in the catalog /OCGs")
            }
            LayerChoiceError::Pdf(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for LayerChoiceError {}

impl From<Error> for LayerChoiceError {
    fn from(error: Error) -> LayerChoiceError {
        LayerChoiceError::Pdf(error)
    }
}

/// What an `/OC` value is (ISO 32000-2, 8.11.2).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OcKind {
    /// An optional content group, or a dictionary without a `/Type` the standard names.
    Group,
    /// A membership dictionary, `/Type /OCMD`.
    Membership,
}

/// The reading of an `/OC` value by [`Layers::visible_metered`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Evaluation {
    /// Content under the value prints.
    pub visible: bool,
    /// `None`: the value is no dictionary (null, a missing object, another kind), so it hides
    /// nothing.
    pub kind: Option<OcKind>,
}

/// The caller's budget of one reading: asked before the elements of an array are read. Its refusal
/// is remembered, so that it is told from a refusal of the file.
struct Meter<'s> {
    spend: &'s mut dyn FnMut(usize) -> Result<(), Error>,
    refused: bool,
}

impl<'s> Meter<'s> {
    fn new(spend: &'s mut dyn FnMut(usize) -> Result<(), Error>) -> Meter<'s> {
        Meter {
            spend,
            refused: false,
        }
    }

    fn spend(&mut self, items: usize) -> Result<(), Error> {
        let answer = (self.spend)(items);
        self.refused |= answer.is_err();
        answer
    }
}

/// Which configuration dictionary a reading is of: the place its notes name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Of {
    /// `/D` of `/OCProperties`.
    Default,
    /// The entry of `/Configs` at this index.
    Alternate(usize),
}

impl std::fmt::Display for Of {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Of::Default => f.write_str("/D"),
            Of::Alternate(index) => write!(f, "/Configs entry {index}"),
        }
    }
}

/// `/BaseState` (Table 99).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Base {
    On,
    Off,
    /// The states stay as they were before the configuration; not in `/D`.
    Unchanged,
}

/// What a configuration dictionary (Table 99) sets, read once by [`read_configured`]: the states of
/// the OCGs and the intent rule.
#[derive(Clone, Debug)]
struct Configured {
    base: Base,
    on: BTreeSet<ObjId>,
    off: BTreeSet<ObjId>,
    /// `/AS` states with `/Event /Print` in order: the last one applies.
    print: BTreeMap<ObjId, bool>,
    /// The §8.11.2.3 rule applies: there is no `/Intent` or it is exactly `/View` (Table 99).
    ///
    intents: bool,
    /// `/Intent` is null or refers to a null or an undefined object: the absent key, View (Table
    /// 99, §7.3.7, §7.3.10).
    intent_passed: bool,
}

impl Default for Configured {
    /// An absent dictionary: every OCG is ON, the intent is View.
    fn default() -> Self {
        Configured {
            base: Base::On,
            on: BTreeSet::new(),
            off: BTreeSet::new(),
            print: BTreeMap::new(),
            intents: true,
            intent_passed: false,
        }
    }
}

impl Configured {
    /// The state by the standard (§8.11.4.5 a–b), without `/AS`: [`Layers::is_on_default`].
    /// `before` is the state that [`Base::Unchanged`] keeps.
    fn opened(&self, ocg: ObjId, before: bool) -> bool {
        match self.base {
            Base::Off => self.on.contains(&ocg),
            Base::On | Base::Unchanged => self.base(ocg, before),
        }
    }

    /// The state as Ghostscript reads it, without `/AS`: [`Layers::base`]. `before` is as in
    /// [`Configured::opened`].
    fn base(&self, ocg: ObjId, before: bool) -> bool {
        let on = match self.base {
            Base::On => true,
            Base::Off => self.on.contains(&ocg),
            Base::Unchanged => before || self.on.contains(&ocg),
        };
        on && !self.off.contains(&ocg)
    }

    /// The state in print, `/AS` applied: [`Layers::is_on`]. `before` is as in
    /// [`Configured::opened`].
    fn printed(&self, ocg: ObjId, before: bool) -> bool {
        self.print
            .get(&ocg)
            .copied()
            .unwrap_or_else(|| self.base(ocg, before))
    }
}

/// What the readings of the configurations of one call have read of the OCGs already.
struct Known {
    /// The numbers read as objects, as in [`references`].
    read: BTreeSet<ObjId>,
    /// The print state of an OCG ([`print_state`]).
    states: BTreeMap<ObjId, Option<bool>>,
}

impl Known {
    /// `listed`: the OCGs of `/OCGs`, read.
    fn new(listed: &BTreeSet<ObjId>) -> Known {
        Known {
            read: listed.clone(),
            states: BTreeMap::new(),
        }
    }
}

/// Document layers for printing.
#[derive(Clone, Debug)]
pub struct Layers<'a> {
    doc: &'a Document,
    declared: bool,
    groups: Vec<ObjId>,
    listed: BTreeSet<ObjId>,
    /// What `/D` sets.
    d: Configured,
    /// OCG intents by number and `/Intent` values by reference — once per document: otherwise the
    /// time is the `/Intent` length × the number of OCMD.
    intent_memo: Arc<Mutex<BTreeMap<IntentKey, Intent>>>,
    warnings: Vec<Warning>,
    /// Why an absent reading has no `/OCProperties`: [`Absence::File`] in every reading of
    /// [`Document::layers`].
    absence: Absence,
    /// The caller's states of listed OCGs ([`Layers::with_states`]): over `/D` and `/AS`.
    states: BTreeMap<ObjId, bool>,
    /// `/D` as the reading kept it, where it is a dictionary ([`Layers::config`]).
    config: Option<Value>,
    /// `/OCProperties` as read; none for an absent reading ([`Layers::alternates`]).
    properties: Option<Value>,
}

impl Document {
    /// Parse the catalog `/OCProperties`. No `/OCProperties` — all OCG are `ON`.
    ///
    /// A document opened with [`Document::open_gs_reading`] or its stop variant reads a malformed
    /// part as Ghostscript 10.08 draws it, with a `pdf.gs_repair` warning: an `/OCProperties` that
    /// is not a dictionary, or refers to a reference chain that loops, as absent; an `/OCGs` that
    /// is not an array as no group, `/D` applied; `/AS` of `/D` that is not an array as no entry;
    /// a direct item that is not a reference of `/OCGs`, `/ON`, `/OFF` or an `/AS` entry's
    /// `/OCGs`, an `/AS` item that is not a dictionary and an entry whose `/OCGs` is not an array
    /// as skipped; an OCG `/Usage`, `/Usage /Print` or `/PrintState` of another kind as ON. A
    /// boolean before another item of an `/AS` entry's `/OCGs` refuses there, as Ghostscript
    /// crashes on it. [`Document::open`] and [`Document::open_with`] refuse each of these parts
    /// with `pdf.malformed`.
    pub fn layers(&self) -> Result<Layers<'_>, Error> {
        let mut reader = self.reader();
        let mut layers = self.absent(Absence::File);
        let file = reader.file();
        let catalog = self.catalog_value();
        let place = Some(catalog.holder());
        // A null value is the absent key (§7.3.7); a reference to a missing object is null
        // (§7.3.10), the key absent with a warning. Under the gs reading a chain that loops is
        // the absent key, as gs reads it; a member that is a single reference refuses.
        //
        let got = match reader.key_or_unusable(catalog, b"OCProperties")? {
            Ok(got) => got,
            Err(Unusable::Loop(at)) => {
                let text = Unusable::Loop(at).text("/OCProperties");
                repair(&mut reader, place, format!("{text}: {READ_ABSENT}"));
                layers.warnings = reader.warnings;
                return Ok(layers);
            }
            Err(member) => return Err(malformed(file, place, member.text("/OCProperties"))),
        };
        let raw = catalog.dict().and_then(|dict| dict.get(b"OCProperties"));
        oc_chain_got(&mut reader, raw, &got, place, "/OCProperties");
        let properties = match got {
            Got::Absent => return Ok(layers),
            Got::Found(found) if matches!(found.object(), Some(Object::Null)) => return Ok(layers),
            Got::Missing(target) => {
                layers.note(
                    &mut reader,
                    place,
                    format!(
                        "/OCProperties refers to a missing object {}: null (§7.3.10), the key is absent",
                        number(target)
                    ),
                );
                layers.warnings = reader.warnings;
                return Ok(layers);
            }
            Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
            // Any other kind is the absent key under the gs reading.
            Got::Found(found) if gs_reads(&reader) => {
                let kind = kind_of(found.object());
                let text = format!("/OCProperties is not a dictionary: {kind}: {READ_ABSENT}");
                repair(&mut reader, place, text);
                layers.warnings = reader.warnings;
                return Ok(layers);
            }
            Got::Found(found) => {
                return Err(malformed(
                    file,
                    place,
                    format!(
                        "/OCProperties is not a dictionary: {}",
                        kind_of(found.object())
                    ),
                ));
            }
        };
        layers.declared = true;
        layers.read_groups(&mut reader, &properties)?;
        // The OCGs read by a step are one set for the whole call: `/ON`, `/OFF` and `/OCGs` of each
        // `/AS` entry do not read them again.
        let mut known = Known::new(&layers.listed);
        layers.configuration(&mut reader, &properties, &mut known)?;
        layers.differences(&mut reader);
        layers.warnings = reader.warnings;
        layers.properties = Some(properties);
        Ok(layers)
    }

    /// The layers of this document read as if the catalog had no `/OCProperties`: every OCG is on
    /// and optional content has no effect (ISO 32000-2 §8.11.4.2). For a reader that reports a
    /// refused `/OCProperties` (an `Err` of [`Document::layers`]) and reads on: the page `pdf.oc`
    /// notes of this reading say the key is refused, without a claim about Ghostscript. No
    /// warnings of its own.
    pub fn layers_absent(&self) -> Layers<'_> {
        self.absent(Absence::Refused)
    }

    /// The layers of this document read as if the catalog had no `/OCProperties` (ISO 32000-2
    /// §8.11.4.2), by the caller's choice: every OCG is on and optional content has no effect.
    /// `/OCProperties` is not read, so a document whose `/OCProperties` is refused draws. Its page
    /// readings give neither the `pdf.oc` note about the missing `/OCProperties` nor a
    /// `pdf.by_standard` note from it: the file has the key, so §8.11.4.2 is not the clause that
    /// applies, and Ghostscript has no such reading to compare with. Every other note and refusal
    /// of [`Layers::visible`] stays. No warnings of its own.
    pub fn layers_ignored(&self) -> Layers<'_> {
        self.absent(Absence::Ignored)
    }

    /// The layers of a [`LayerChoice`] with the warnings of their reading: the file's reading, the
    /// reading without `/OCProperties`, or the file's reading with the caller's states.
    pub fn chosen_layers(
        &self,
        choice: &LayerChoice,
    ) -> Result<(Layers<'_>, Vec<Warning>), LayerChoiceError> {
        let states = match choice {
            LayerChoice::Absent => return Ok((self.layers_ignored(), Vec::new())),
            LayerChoice::Document => None,
            LayerChoice::States(states) => Some(states),
        };
        let mut layers = self.layers()?;
        let warnings = layers.warnings().to_vec();
        if let Some(states) = states {
            let mut ids = BTreeMap::new();
            for (&[num, r#gen], &on) in states {
                let Ok(r#gen) = u16::try_from(r#gen) else {
                    return Err(LayerChoiceError::Unknown([num, r#gen]));
                };
                ids.insert(ObjId { num, r#gen }, on);
            }
            layers = layers
                .with_states(&ids)
                .map_err(|id| LayerChoiceError::Unknown([id.num, u32::from(id.r#gen)]))?;
        }
        Ok((layers, warnings))
    }

    /// The reading of a catalog without `/OCProperties`; `absence` chooses the text of its absent
    /// `pdf.oc` notes.
    fn absent(&self, absence: Absence) -> Layers<'_> {
        Layers {
            doc: self,
            declared: false,
            groups: Vec::new(),
            listed: BTreeSet::new(),
            d: Configured::default(),
            intent_memo: Arc::default(),
            warnings: Vec::new(),
            absence,
            states: BTreeMap::new(),
            config: None,
            properties: None,
        }
    }
}

/// The absent `pdf.oc` note of a refused `/OCProperties` ([`Document::layers_absent`]): the
/// reading of gs for a refused key differs by its shape, so no gs clause.
const REFUSED: &str = "/OCProperties is refused: optional content has no effect (§8.11.4.2)";

/// The tail of the L1 note: the catalog `/OCProperties` read as the absent key.
const READ_ABSENT: &str = "read as absent";

/// The items of `/OCGs` in an `/AS` entry.
const AS_OCGS: &str = "/OCGs in /AS";

//
//
fn gs_reads(reader: &Reader<'_>) -> bool {
    reader.gs_reading
}

/// A `pdf.gs_repair` note of a malformed catalog part in `object`.
fn repair(reader: &mut Reader<'_>, object: Option<ObjId>, text: String) {
    reader.warn(warning(reader.file(), GS_REPAIR, object, text));
}

/// The parts of one site of a wrong kind, read as Ghostscript reads them: counted, so that one
/// note per site and array, or per key and call, names their count and the first of them with its
/// kind; a file cannot buy notes by items.
pub(crate) struct Wrong<At> {
    count: usize,
    first: Option<(At, &'static str)>,
}

impl<At> Default for Wrong<At> {
    fn default() -> Self {
        Wrong {
            count: 0,
            first: None,
        }
    }
}

impl<At: Copy> Wrong<At> {
    /// One more part at `at` of the kind `kind`.
    pub(crate) fn add(&mut self, at: At, kind: &'static str) {
        self.count += 1;
        self.first.get_or_insert((at, kind));
    }

    /// The note text, if any part was counted: `text` gives it from the count part ("N items are
    /// not references, the first at index I (<kind>)" or "1 item is not a reference, at index I
    /// (<kind>)") and whether there is one part.
    pub(crate) fn text(
        &self,
        many: &str,
        one: &str,
        place: impl Fn(At) -> String,
        text: impl Fn(&str, bool) -> String,
    ) -> Option<String> {
        let (at, kind) = self.first?;
        let part = match self.count {
            1 => format!("1 {one}, {} ({kind})", place(at)),
            count => format!("{count} {many}, the first {} ({kind})", place(at)),
        };
        Some(text(&part, self.count == 1))
    }
}

/// The place of the first counted item: "at index I".
fn at_index(index: usize) -> String {
    format!("at index {index}")
}

/// The note of the direct items of `array` that are not references, skipped under the gs
/// reading, in `object`.
fn skipped(reader: &mut Reader<'_>, object: Option<ObjId>, array: &str, wrong: &Wrong<usize>) {
    if let Some(text) = wrong.text(
        "items are not references",
        "item is not a reference",
        at_index,
        |part, _| format!("{array}: {part}: skipped"),
    ) {
        repair(reader, object, text);
    }
}

/// A direct OCG dictionary: Ghostscript compares OCGs by object number, for a direct dictionary it
/// is 0 (measurement Z1 `off_direct_*`, `x_direct_ocg_*`).
pub(crate) const DIRECT: ObjId = ObjId { num: 0, r#gen: 0 };

/// The items of the array `value` are references to objects. A missing one — a refusal, `null` is
/// skipped. A direct dictionary with `direct` — [`DIRECT`] with `pdf.oc` (Table 98: an OCG — by an
/// indirect reference; gs is silent, measurement Z1), otherwise a refusal; anything else — a
/// refusal. `read` — the numbers the step has already read as objects: a repeat is not read, the
/// number goes into the result. Under the gs reading a direct item of another kind is skipped and
/// passed to `skip` with its index and kind, except a boolean before another item of `/OCGs` in
/// `/AS`, which refuses (D3: gs crashes on it).
fn references(
    reader: &mut Reader<'_>,
    value: &Value,
    key: &str,
    direct: bool,
    read: &mut BTreeSet<ObjId>,
    skip: &mut dyn FnMut(usize, &'static str),
) -> Result<Vec<ObjId>, Error> {
    let file = reader.file();
    let place = Some(value.holder());
    let items = match value.object() {
        Some(Object::Array(items)) => items.as_slice(),
        _ => &[],
    };
    let mut ids = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        if let Some(id) = item.as_ref_id()
            && read.contains(&id)
        {
            ids.push(id);
            continue;
        }
        let got = reader.item(value, index)?;
        // An `/OFF` item by a chain; gs reads `/OCGs` items and the others as the standard
        // (`oc_ocgs_item`).
        if key == "/OFF" {
            oc_chain_got(reader, Some(item), &got, place, "an /OFF item");
        }
        match got {
            Got::Found(found) => match found.id() {
                Some(id) => {
                    read.insert(id);
                    ids.push(id);
                }
                None if matches!(found.object(), Some(Object::Null)) => {}
                None if direct && matches!(found.object(), Some(Object::Dict(_))) => {
                    reader.warn(warning(
                        file,
                        "pdf.oc",
                        place,
                        format!(
                            "direct dictionary in {key} (Table 98: OCG is by indirect reference): read as any direct OCG"
                        ),
                    ));
                    ids.push(DIRECT);
                }
                None if gs_reads(reader) => {
                    let last = index + 1 == items.len();
                    if key == AS_OCGS && matches!(found.object(), Some(Object::Bool(_))) && !last {
                        return Err(malformed(
                            file,
                            place,
                            format!("{key} item is not a reference: boolean, before another item"),
                        ));
                    }
                    skip(index, kind_of(found.object()));
                }
                None => {
                    return Err(malformed(
                        file,
                        place,
                        format!("{key} item is not a reference: {}", kind_of(found.object())),
                    ));
                }
            },
            // A null item: skipped, as a `null` item (§7.3.10).
            Got::Missing(target) => {
                reader.missing(place, &format!("{key} item"), target, SKIPPED);
            }
            Got::Absent => {}
        }
    }
    Ok(ids)
}

fn is_array(value: &Value) -> bool {
    matches!(value.object(), Some(Object::Array(_)))
}

/// The object at the end of the reference chain of `id` and its number (ISO 32000-2
/// §7.3.10); a loop refuses, naming `what`. Where the chain has a link past `id`, the
/// `pdf.by_standard` note on `what` (D2: gs reads the content as visible).
fn reach_noted(
    reader: &mut Reader<'_>,
    id: ObjId,
    place: Option<ObjId>,
    what: &str,
) -> Result<(ObjId, Option<Arc<Parsed>>), Error> {
    let (end, parsed) = reach_end(reader, id, place, what)?;
    oc_chain_note(reader, place, what, id, end);
    Ok((end, parsed))
}

/// The object at the end of the reference chain of `id` and its number (ISO 32000-2
/// §7.3.10), no note; a loop refuses, naming `what`.
fn reach_end(
    reader: &mut Reader<'_>,
    id: ObjId,
    place: Option<ObjId>,
    what: &str,
) -> Result<(ObjId, Option<Arc<Parsed>>), Error> {
    match reader.reach(id, true)? {
        Reach::At(end, parsed) => Ok((end, parsed)),
        Reach::Loop(at) => Err(loop_refusal(reader.file(), place, what, at)),
    }
}

/// The `pdf.by_standard` note of `what`, which refers to the object `first`, read at the chain's
/// end `end` (gs reads the content as visible); none where `first` is the end.
fn oc_chain_note(
    reader: &mut Reader<'_>,
    place: Option<ObjId>,
    what: &str,
    first: ObjId,
    end: ObjId,
) {
    if end == first {
        return;
    }
    reader.warn(warning(
        reader.file(),
        "pdf.by_standard",
        place,
        format!(
            "standard: {what} refers to object {}, whose value is a reference: the value is \
             object {} at the chain's end (§7.3.10)",
            number(first),
            number(end)
        ),
    ));
}

/// [`oc_chain_note`] of a value `raw` as written that a [`Reader::key`] or [`Reader::item`] read
/// gave as `got`: the note where `raw` is a reference and `got` the object at its chain's end.
fn oc_chain_got(
    reader: &mut Reader<'_>,
    raw: Option<&Object>,
    got: &Got,
    place: Option<ObjId>,
    what: &str,
) {
    if let (Some(first), Got::Found(found)) = (raw.and_then(Object::as_ref_id), got)
        && let Some(end) = found.id()
    {
        oc_chain_note(reader, place, what, first, end);
    }
}

/// A `pdf.oc` note in `object`.
fn note(reader: &mut Reader<'_>, object: Option<ObjId>, text: impl Into<String>) {
    reader.warn(warning(reader.file(), "pdf.oc", object, text));
}

/// The states and the intent rule of the configuration dictionary `config` (Table 99); `of` names it
/// in the notes. `items` is `Limits::items`. The one reading of such a dictionary.
fn read_configured(
    reader: &mut Reader<'_>,
    config: &Value,
    of: Of,
    known: &mut Known,
    items: usize,
) -> Result<Configured, Error> {
    let file = reader.file();
    let mut out = Configured::default();
    let place = Some(config.holder());
    // `/BaseState` that is null or refers to a null or an undefined object is the absent key:
    // ON (ISO 32000-2 Table 99), then `/OFF` (§7.3.7, §7.3.10).
    let mut base_passed = None;
    match reader.key(config, b"BaseState")? {
        Got::Absent => {}
        Got::Missing(target) => {
            reader.missing(place, &format!("/BaseState in {of}"), target, ABSENT);
            base_passed = Some("refers to a missing object, null (§7.3.10)");
        }
        Got::Found(found) if matches!(found.object(), Some(Object::Null)) => {
            base_passed = Some("is null, an absent key (§7.3.7)");
        }
        Got::Found(found) => match found.object().and_then(Object::as_name) {
            Some(b"ON") => {}
            Some(b"OFF") => {
                out.base = Base::Off;
                if of == Of::Default {
                    let text =
                        "/BaseState /OFF in /D (Table 99: ON in /D): all OCGs are OFF, then /ON";
                    note(reader, place, text);
                }
            }
            Some(b"Unchanged") if of != Of::Default => out.base = Base::Unchanged,
            _ => {
                let states = match of {
                    Of::Default => "not /ON",
                    Of::Alternate(_) => "none of /ON, /OFF and /Unchanged",
                };
                let text = format!("/BaseState in {of} is {states} (Table 99): read as ON");
                note(reader, place, text);
            }
        },
    }
    // `/Intent`, `/ON`, `/OFF` that are null or refer to a null or an undefined object are the
    // absent key: View, no group ON, no group OFF (Table 99; §7.3.7, §7.3.10).
    let got = reader.key(config, b"Intent")?;
    let passed = match &got {
        Got::Missing(_) => true,
        Got::Found(found) => matches!(found.object(), Some(Object::Null)),
        Got::Absent => false,
    };
    match reader.absent(got, place, &format!("/Intent in {of}")) {
        Got::Absent => out.intent_passed = passed,
        Got::Found(found) if found.object().and_then(Object::as_name) == Some(b"View") => {}
        Got::Found(found) if of != Of::Default && only_view(reader, &found)? => {}
        Got::Found(_) | Got::Missing(_) => {
            out.intents = false;
            let text = match of {
                Of::Default => String::from(
                    "/Intent in /D is not /View (Table 99: 'its value shall be View'): OCG intents are not taken into account",
                ),
                // A caller draws the states by the rule of `/D`.
                Of::Alternate(_) => format!(
                    "/Intent in {of} is not /View: the states are as given, and a drawing of them follows the /Intent of /D (Table 99, §8.11.2.3)"
                ),
            };
            note(reader, place, text);
        }
    }
    // `/ON` with a `/BaseState` not equal to `/OFF` is not read by Ghostscript at all; it adds
    // nothing to ON.
    if out.base != Base::On {
        let got = reader.key(config, b"ON")?;
        match reader.absent(got, place, &format!("/ON in {of}")) {
            Got::Absent | Got::Missing(_) => {}
            Got::Found(found) if is_array(&found) => {
                let mut wrong = Wrong::default();
                let mut skip = |index, kind| wrong.add(index, kind);
                out.on = references(reader, &found, "/ON", true, &mut known.read, &mut skip)?
                    .into_iter()
                    .collect();
                skipped(reader, place, &format!("/ON in {of}"), &wrong);
            }
            Got::Found(found) => note(
                reader,
                place,
                format!(
                    "/ON in {of} is not an array ({}): the key has no effect",
                    kind_of(found.object())
                ),
            ),
        }
    }
    let got = reader.key(config, b"OFF")?;
    let raw = config.dict().and_then(|dict| dict.get(b"OFF"));
    oc_chain_got(reader, raw, &got, place, &format!("/OFF in {of}"));
    match reader.absent(got, place, &format!("/OFF in {of}")) {
        Got::Absent | Got::Missing(_) => {}
        Got::Found(found) if is_array(&found) => {
            let mut wrong = Wrong::default();
            let mut skip = |index, kind| wrong.add(index, kind);
            out.off = references(reader, &found, "/OFF", true, &mut known.read, &mut skip)?
                .into_iter()
                .collect();
            skipped(reader, place, &format!("/OFF in {of}"), &wrong);
        }
        Got::Found(found) => note(
            reader,
            place,
            format!(
                "/OFF in {of} is not an array ({}): the key has no effect",
                kind_of(found.object())
            ),
        ),
    }
    if let Some(why) = base_passed
        && !out.off.is_empty()
    {
        reader.warn(warning(
            file,
            BY_STANDARD,
            place,
            format!(
                "standard: /BaseState in {of} {why}, so it is ON (ISO 32000-2 Table 99) and the groups of /OFF are hidden"
            ),
        ));
    }
    read_usage(reader, config, of, known, items, &mut out)?;
    Ok(out)
}

/// Whether an `/Intent` is `[/View]`, the same as `/View` (Table 99).
fn only_view(reader: &mut Reader<'_>, intent: &Value) -> Result<bool, Error> {
    match intent.object() {
        Some(Object::Array(items)) if items.len() == 1 => {}
        _ => return Ok(false),
    }
    Ok(match reader.item(intent, 0)? {
        Got::Found(found) => found.object().and_then(Object::as_name) == Some(b"View"),
        Got::Absent | Got::Missing(_) => false,
    })
}

/// Whether the dictionary `entry` of `/Event /Print`, item `index` of the `/AS` of an alternate,
/// applies by its `/Category` (§8.11.4.4, Table 101): `/Print` is in it, or the required key is
/// absent or no array, with a note. No other category is evaluated: a note gives their number and
/// the first.
fn prints(reader: &mut Reader<'_>, entry: &Value, index: usize) -> Result<bool, Error> {
    let place = Some(entry.holder());
    let what = format!("/Category of /AS item {index}");
    let got = reader.key(entry, b"Category")?;
    let array = match reader.absent(got, place, &what) {
        Got::Found(found) if is_array(&found) => found,
        got => {
            let why = match &got {
                Got::Found(found) => format!("not an array ({})", kind_of(found.object())),
                Got::Absent | Got::Missing(_) => String::from("absent"),
            };
            let text = format!("{what} is {why} (Table 101: required): the dictionary applies");
            note(reader, place, text);
            return Ok(true);
        }
    };
    let len = match array.object() {
        Some(Object::Array(items)) => items.len(),
        _ => 0,
    };
    let mut print = false;
    let mut others = 0usize;
    let mut first = None;
    for item in 0..len {
        let got = reader.item(&array, item)?;
        let object = match &got {
            Got::Found(found) => found.object(),
            Got::Absent | Got::Missing(_) => Some(&NULL),
        };
        match object.and_then(Object::as_name) {
            Some(b"Print") => print = true,
            name => {
                others += 1;
                first.get_or_insert_with(|| match name {
                    Some(name) => category(name),
                    None => String::from(kind_of(object)),
                });
            }
        }
    }
    if let Some(first) = first {
        let other = match others {
            1 => format!("1 item other than /Print ({first})"),
            count => format!("{count} items other than /Print, the first {first},"),
        };
        let tail = if print {
            ""
        } else {
            "; the dictionary is passed over"
        };
        let text = format!("{what}: {other} not evaluated (§8.11.4.4){tail}");
        note(reader, place, text);
    }
    Ok(print)
}

/// The name of a category for a text, at most 32 characters of it. One long name can stand behind
/// every entry of `/Configs`, so the bytes are cut before they are decoded. A character split by the
/// cut is never shown: the bytes before it are at least 125, that is 32 characters or more.
fn category(name: &[u8]) -> String {
    let cut = name.get(..4 * 32).unwrap_or(name);
    let text = String::from_utf8_lossy(cut);
    let mut out = String::from("/");
    out.extend(text.chars().take(32).flat_map(char::escape_debug));
    if cut.len() < name.len() || text.chars().nth(32).is_some() {
        out.push('…');
    }
    out
}

/// `/AS` with `/Event /Print`: each OCG from `/OCGs` — by its `/Usage /Print /PrintState`. In `/D`
/// no state is `ON` and `/Category` is not read, as in gs. An alternate follows the standard
/// (§8.11.4.4, Table 101): no state leaves the OCG unchanged, and [`prints`] reads `/Category`.
///
///
/// The state of an OCG depends only on it, so the order of entries does not matter. A shared
/// reference does not multiply the work: an indirect `/AS` entry and an indirect `/OCGs` array
/// are walked once, the state of an OCG is read once; the (entry, OCG) pairs are no more than
/// `Limits::items`.
fn read_usage(
    reader: &mut Reader<'_>,
    config: &Value,
    of: Of,
    known: &mut Known,
    limit_items: usize,
    out: &mut Configured,
) -> Result<(), Error> {
    let file = reader.file();
    let place = Some(config.holder());
    // `/AS` and the `/OCGs` of its entry: null and a reference to a missing object are the
    // absent key (§7.3.7, §7.3.10).
    let got = reader.key(config, b"AS")?;
    let array = match reader.absent(got, place, &format!("/AS in {of}")) {
        Got::Absent | Got::Missing(_) => return Ok(()),
        Got::Found(found) if is_array(&found) => found,
        // Under the gs reading no entry applies.
        Got::Found(found) if gs_reads(reader) => {
            let kind = kind_of(found.object());
            let text = format!("/AS in {of} is not an array: {kind}: no entry applies");
            repair(reader, place, text);
            return Ok(());
        }
        Got::Found(found) => {
            return Err(malformed(
                file,
                place,
                format!("/AS in {of} is not an array: {}", kind_of(found.object())),
            ));
        }
    };
    let len = match array.object() {
        Some(Object::Array(items)) => items.len(),
        _ => 0,
    };
    let mut entries = BTreeSet::new();
    let mut arrays = BTreeSet::new();
    let mut pairs = 0usize;
    // The null items under the gs reading: skipped, the later entries apply.
    let mut nulls = Nulls::of_as();
    // The items that are not dictionaries, the entries whose `/OCGs` is not an array, the items
    // of such an `/OCGs` that are not references (by entry and index), the OCG keys of another
    // kind.
    let mut items = Wrong::default();
    let mut entry_groups = Wrong::default();
    let mut group_items = Wrong::default();
    let mut keys = Keys::default();
    for index in 0..len {
        // A repeat of an entry is recognized by number before reading.
        //
        let raw = match array.object() {
            Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
            _ => None,
        };
        if raw.is_some_and(|id| entries.contains(&id)) {
            nulls.followed();
            continue;
        }
        let got = reader.item(&array, index)?;
        if let Some(item) = reader.null_item(&got, raw.is_none()) {
            nulls.add(index, item);
            continue;
        }
        nulls.followed();
        let entry = match got {
            Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
            Got::Found(found) if gs_reads(reader) => {
                items.add(index, kind_of(found.object()));
                continue;
            }
            Got::Found(found) => {
                return Err(malformed(
                    file,
                    place,
                    format!("/AS item is not a dictionary: {}", kind_of(found.object())),
                ));
            }
            Got::Missing(target) => {
                return Err(malformed(
                    file,
                    place,
                    format!("/AS item refers to a missing object {}", number(target)),
                ));
            }
            Got::Absent => continue,
        };
        if let Some(id) = entry.id()
            && !entries.insert(id)
        {
            continue;
        }
        let at = Some(entry.holder());
        // The `/Event` name is compared without a copy: by reference it may be shared and
        // huge. `/Event` null or by reference to a null or an undefined object is the absent
        // key: the required key is missing, the entry does not apply (Table 101; §7.3.7,
        // §7.3.10).
        //
        let got = reader.key(&entry, b"Event")?;
        let print = match reader.absent(got, at, "/Event in /AS") {
            Got::Found(found) => found.object().and_then(Object::as_name) == Some(b"Print"),
            Got::Absent | Got::Missing(_) => false,
        };
        if !print {
            continue;
        }
        if of != Of::Default && !prints(reader, &entry, index)? {
            continue;
        }
        // A shared `/OCGs` array by reference — by number before reading.
        //
        let shared = entry
            .dict()
            .and_then(|dict| dict.get(b"OCGs"))
            .and_then(Object::as_ref_id);
        if shared.is_some_and(|id| arrays.contains(&id)) {
            continue;
        }
        let got = reader.key(&entry, b"OCGs")?;
        let groups = match reader.absent(got, at, "/OCGs in /AS") {
            Got::Absent | Got::Missing(_) => continue,
            Got::Found(found) if is_array(&found) => found,
            Got::Found(found) if gs_reads(reader) => {
                entry_groups.add(index, kind_of(found.object()));
                continue;
            }
            Got::Found(found) => {
                return Err(malformed(
                    file,
                    at,
                    format!("/OCGs in /AS is not an array: {}", kind_of(found.object())),
                ));
            }
        };
        if let Some(id) = groups.id()
            && !arrays.insert(id)
        {
            continue;
        }
        let mut skip = |item, kind| group_items.add((index, item), kind);
        for id in references(reader, &groups, AS_OCGS, false, &mut known.read, &mut skip)? {
            pairs += 1;
            if pairs > limit_items {
                return Err(limit(
                    file,
                    at,
                    format!("too many pairs 'entry of /AS, OCG' in {of}"),
                ));
            }
            let state = match known.states.get(&id) {
                Some(state) => *state,
                None => {
                    let state = print_state(reader, id, &mut keys)?;
                    known.states.insert(id, state);
                    state
                }
            };
            let unstated = (of == Of::Default).then_some(true);
            if let Some(state) = state.or(unstated) {
                out.print.insert(id, state);
            }
        }
    }
    nulls.finish(reader, place, None);
    let notes = [
        items.text(
            "items are not dictionaries",
            "item is not a dictionary",
            at_index,
            |part, _| format!("/AS: {part}: skipped"),
        ),
        entry_groups.text(
            "entries have /OCGs that is not an array",
            "entry has /OCGs that is not an array",
            at_index,
            |part, _| format!("/AS: {part}: the entry affects no group"),
        ),
        group_items.text(
            "items are not references",
            "item is not a reference",
            |(entry, item)| format!("in entry {entry} at index {item}"),
            |part, _| format!("{AS_OCGS}: {part}: skipped"),
        ),
    ];
    for text in notes.into_iter().flatten() {
        repair(reader, place, text);
    }
    keys.finish(reader);
    Ok(())
}

impl<'a> Layers<'a> {
    fn note(&self, reader: &mut Reader<'_>, object: Option<ObjId>, text: impl Into<String>) {
        note(reader, object, text);
    }

    /// `/OCGs` (Table 98): a reference to a missing object is skipped.
    fn read_groups(&mut self, reader: &mut Reader<'_>, properties: &Value) -> Result<(), Error> {
        let file = reader.file();
        let place = Some(properties.holder());
        let array = match reader.key(properties, b"OCGs")? {
            Got::Absent => {
                self.note(reader, place, "no /OCGs in /OCProperties (Table 98)");
                return Ok(());
            }
            Got::Found(found) if matches!(found.object(), Some(Object::Null)) => {
                self.note(reader, place, "no /OCGs in /OCProperties (Table 98)");
                return Ok(());
            }
            Got::Missing(target) => {
                self.note(
                    reader,
                    place,
                    format!(
                        "/OCGs refers to a missing object {}: null (§7.3.10), the key is absent",
                        number(target)
                    ),
                );
                return Ok(());
            }
            Got::Found(found) if is_array(&found) => found,
            // Under the gs reading no group is listed and `/D` applies.
            Got::Found(found) if gs_reads(reader) => {
                let kind = kind_of(found.object());
                let text = format!("/OCGs is not an array: {kind}: no group listed, /D applies");
                repair(reader, place, text);
                return Ok(());
            }
            Got::Found(found) => {
                return Err(malformed(
                    file,
                    place,
                    format!("/OCGs is not an array: {}", kind_of(found.object())),
                ));
            }
        };
        let len = match array.object() {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        };
        // The direct items of another kind, skipped under the gs reading.
        let mut wrong = Wrong::default();
        for index in 0..len {
            // A repeat in `/OCGs` is recognized by number before reading.
            //
            let raw = match array.object() {
                Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
                _ => None,
            };
            if raw.is_some_and(|id| self.listed.contains(&id)) {
                continue;
            }
            match reader.item(&array, index)? {
                Got::Found(found) => match found.id() {
                    Some(id) => {
                        if self.listed.insert(id) {
                            self.groups.push(id);
                        }
                    }
                    None if matches!(found.object(), Some(Object::Null)) => {}
                    None if gs_reads(reader) => wrong.add(index, kind_of(found.object())),
                    None => {
                        return Err(malformed(
                            file,
                            place,
                            format!("/OCGs item is not a reference: {}", kind_of(found.object())),
                        ));
                    }
                },
                // Ghostscript skips a missing item silently (§7.3.10: null).
                Got::Missing(_) | Got::Absent => {}
            }
        }
        skipped(reader, place, "/OCGs", &wrong);
        Ok(())
    }

    /// The default configuration `/D` (Table 99).
    fn configuration(
        &mut self,
        reader: &mut Reader<'_>,
        properties: &Value,
        known: &mut Known,
    ) -> Result<(), Error> {
        let place = Some(properties.holder());
        let got = reader.key(properties, b"D")?;
        let raw = properties.dict().and_then(|dict| dict.get(b"D"));
        oc_chain_got(reader, raw, &got, place, "/D in /OCProperties");
        let config = match got {
            Got::Absent => {
                self.note(
                    reader,
                    place,
                    "no /D in /OCProperties (Table 98): all OCGs are ON",
                );
                return Ok(());
            }
            Got::Found(found) if matches!(found.object(), Some(Object::Null)) => {
                self.note(
                    reader,
                    place,
                    "no /D in /OCProperties (Table 98): all OCGs are ON",
                );
                return Ok(());
            }
            Got::Missing(target) => {
                self.note(
                    reader,
                    place,
                    format!(
                        "/D refers to a missing object {}: null (§7.3.10), the key is absent; all OCGs are ON",
                        number(target)
                    ),
                );
                return Ok(());
            }
            Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
            Got::Found(found) => {
                self.note(
                    reader,
                    place,
                    format!(
                        "/D in /OCProperties is not a dictionary ({}): the key has no effect",
                        kind_of(found.object())
                    ),
                );
                return Ok(());
            }
        };
        self.d = read_configured(reader, &config, Of::Default, known, self.doc.limits.items)?;
        self.config = Some(config);
        Ok(())
    }

    /// `pdf.gs_reading` for each OCG whose Ghostscript state when printing is not equal to the
    /// state of `/D` by the standard.
    fn differences(&self, reader: &mut Reader<'_>) {
        let file = reader.file();
        let mut all = self.listed.clone();
        all.extend(self.d.on.iter().copied());
        all.extend(self.d.off.iter().copied());
        all.extend(self.d.print.keys().copied());
        all.remove(&DIRECT);
        for id in all {
            let printed = self.is_on(id);
            let standard = self.is_on_default(id);
            if printed == standard {
                continue;
            }
            let state = |on: bool| if on { "ON" } else { "OFF" };
            let text = if self.d.print.contains_key(&id) {
                format!(
                    "standard: a printing application does not apply /AS (§8.11.4.5), OCG {}; taken: /AS with /Event /Print is applied, OCG {}",
                    state(standard),
                    state(printed)
                )
            } else {
                format!(
                    "standard: with /BaseState /OFF only /ON is applied (§8.11.4.5 b), OCG {}; taken: /OFF is applied after /ON, OCG {}",
                    state(standard),
                    state(printed)
                )
            };
            reader.warn(warning(file, "pdf.gs_reading", Some(id), text));
        }
    }

    /// Whether there is `/OCProperties`.
    pub fn declared(&self) -> bool {
        self.declared
    }

    /// `/OCGs` in order, without missing ones.
    pub fn groups(&self) -> &[ObjId] {
        &self.groups
    }

    /// The OCG state when printing by the Ghostscript rule.
    pub fn is_on(&self, ocg: ObjId) -> bool {
        if !self.declared {
            return true;
        }
        if let Some(state) = self.states.get(&ocg) {
            return *state;
        }
        self.d.printed(ocg, true)
    }

    /// The OCG state by `/D` and the standard (§8.11.4.5 a–b), without `/AS`.
    pub fn is_on_default(&self, ocg: ObjId) -> bool {
        !self.declared || self.d.opened(ocg, true)
    }

    /// Warnings of the `layers` step.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// These layers with the caller's states of OCGs: each listed OCG takes its state in
    /// [`Layers::is_on`] and in visibility, over `/D` and `/AS` (an `/AS` entry no longer applies
    /// to it); the other OCGs keep this reading. The intent rule is unchanged, so a state of an
    /// OCG that does not affect visibility ([`Layers::counts`]) changes nothing. `/RBGroups` and
    /// `/Locked` are not applied: a set is drawn as given. The warnings and
    /// [`Layers::is_on_default`] stay as they are, since they describe the file.
    ///
    /// `Err` is the first id, in map order, that is not in [`Layers::groups`]; so every id is
    /// one for a reading without `/OCProperties`.
    pub fn with_states(mut self, states: &BTreeMap<ObjId, bool>) -> Result<Layers<'a>, ObjId> {
        if let Some(id) = states.keys().find(|id| !self.listed.contains(id)) {
            return Err(*id);
        }
        self.states.extend(states.iter().map(|(id, on)| (*id, *on)));
        Ok(self)
    }

    /// Whether the state of the OCG `ocg` affects visibility (§8.11.2.3), as the engine draws:
    /// false exactly when the OCG's `/Intent` is valid and lacks `View`, and the `/Intent` of `/D`
    /// is absent, null, missing or `/View`. An invalid `/Intent` is read as Ghostscript reads it,
    /// so the OCG counts; under any other intent of `/D` every OCG counts, as Ghostscript draws.
    /// An object that is not a dictionary counts. No warnings; `Err` is a refusal of the
    /// `/Intent` chain (a loop) or of reading the object.
    pub fn counts(&self, ocg: ObjId) -> Result<bool, Error> {
        if !self.declared || !self.d.intents {
            return Ok(true);
        }
        let mut reader = self.doc.reader();
        let Some(parsed) = reader.get(ocg)? else {
            return Ok(true);
        };
        let Body::Object(Object::Dict(dict)) = &parsed.body else {
            return Ok(true);
        };
        let intent = self.intent_of(&mut reader, ocg, dict, false)?;
        Ok(!matches!(intent, Intent::Other))
    }

    /// The OCG state by `/D` as Ghostscript reads it: without `/AS`. This is the state of an OCG
    /// inside an OCMD given as an array and before `/Usage` for an OCMD given as a dictionary.
    ///
    pub(crate) fn base(&self, ocg: ObjId) -> bool {
        if !self.declared {
            return true;
        }
        if let Some(state) = self.states.get(&ocg) {
            return *state;
        }
        self.d.base(ocg, true)
    }

    /// Whether the OCG has an `/AS` state with `/Event /Print` that applies: not one the caller's
    /// states replace ([`Layers::with_states`]).
    fn printed(&self, ocg: ObjId) -> bool {
        self.d.print.contains_key(&ocg) && !self.states.contains_key(&ocg)
    }

    /// Visibility when printing: `oc` is the value of `/OC` or an entry of `/Properties` as in the
    /// file. A value that is no dictionary hides nothing, so the answer is visible: null without a
    /// note, a reference to a missing object, which is null (§7.3.10), with `pdf.missing_object`,
    /// any other kind with `pdf.oc`. A reference chain that loops is a refusal.
    ///
    /// The result is by the gs rule, and where gs on an admissible input contradicts the standard —
    /// by the standard with `pdf.by_standard` (R1, R10): once per kind, the text names the clauses
    /// of the standard. A membership dictionary with a visibility expression is read by it
    /// (§8.11.2.2); a `/VE` that is no expression is passed over with `pdf.oc`, and one past
    /// `Limits::depth` levels or `Limits::value_items` elements of the document is a refusal,
    /// `pdf.limit`.
    pub fn visible(&self, oc: &Object) -> Result<Read<bool>, Error> {
        let read = self.visible_metered(oc, &mut |_| Ok(()))?;
        Ok(Read {
            value: read.value.visible,
            warnings: read.warnings,
        })
    }

    /// [`Layers::visible`] under the caller's budget: `spend` is called with the number of
    /// elements before they are read, and its error ends the reading.
    pub fn visible_metered(
        &self,
        oc: &Object,
        spend: &mut dyn FnMut(usize) -> Result<(), Error>,
    ) -> Result<Read<Evaluation>, Error> {
        let mut reader = self.doc.reader();
        let meter = &mut Meter::new(spend);
        let file = reader.file();
        let nothing = Evaluation {
            visible: true,
            kind: None,
        };
        let Some((id, holder)) = oc_dictionary(&mut reader, oc, true)? else {
            return Ok(reader.finish(nothing));
        };
        let Some(dict) = holder.dict() else {
            return Ok(reader.finish(nothing));
        };
        let mut why = Why::default();
        let mut kind = OcKind::Group;
        let seen = match oc_type(&mut reader, dict, id)? {
            Some(b"OCG") => {
                let group = match id {
                    Some(id) => id,
                    None => {
                        reader.warn(warning(
                            file,
                            "pdf.oc",
                            None,
                            "direct dictionary of OCG (Table 98: OCG is by indirect reference): read as object 0",
                        ));
                        DIRECT
                    }
                };
                self.group(&mut reader, group, dict, &mut why)?
            }
            Some(b"OCMD") => {
                kind = OcKind::Membership;
                self.membership(&mut reader, meter, id, dict, &mut why)?
            }
            _ => {
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    id,
                    "/OC dictionary without /Type /OCG or /OCMD (Tables 96, 97): visible",
                ));
                Seen::both(true)
            }
        };
        if seen.gs != Some(seen.ours) {
            let state = |on: bool| if on { "visible" } else { "hidden" };
            let clauses = why.text();
            debug_assert!(
                !clauses.is_empty(),
                "pdf.by_standard without a clause of the standard"
            );
            reader.warn(warning(
                file,
                BY_STANDARD,
                None,
                format!("layer: by the standard {} ({clauses})", state(seen.ours)),
            ));
        }
        Ok(reader.finish(Evaluation {
            visible: seen.ours,
            kind: Some(kind),
        }))
    }

    /// The groups `oc` names (ISO 32000-2 §8.11.3.2, Table 97), read as [`Layers::visible`] reads
    /// the value: an OCG names itself ([`DIRECT`] for a direct one); an OCMD with a visibility
    /// expression names the groups of the expression, in the order of their first appearance, each
    /// once, whatever their states and intents; any other OCMD names the members of its `/OCGs` (a
    /// dictionary, an array, a reference chain to either; null items and references to null or to
    /// missing objects skipped; a repeat once), whatever its `/P`. Any other value or type names
    /// none. The states of the layers play no part, so the reading without `/OCProperties` names
    /// the same groups. No warnings: the caller has read the value with [`Layers::visible`] and has
    /// its notes.
    pub fn members(&self, oc: &Object) -> Result<Vec<ObjId>, Error> {
        self.members_metered(oc, &mut |_| Ok(()))
    }

    /// [`Layers::members`] under the caller's budget, as [`Layers::visible_metered`].
    pub fn members_metered(
        &self,
        oc: &Object,
        spend: &mut dyn FnMut(usize) -> Result<(), Error>,
    ) -> Result<Vec<ObjId>, Error> {
        let mut reader = self.doc.reader();
        let meter = &mut Meter::new(spend);
        let Some((id, holder)) = oc_dictionary(&mut reader, oc, false)? else {
            return Ok(Vec::new());
        };
        let Some(dict) = holder.dict() else {
            return Ok(Vec::new());
        };
        match oc_type(&mut reader, dict, id)? {
            Some(b"OCG") => Ok(vec![id.unwrap_or(DIRECT)]),
            Some(b"OCMD") => {
                // The states play no part in what is named.
                let named = &mut |_: &mut Reader<'_>, _: ObjId, _: &Dict| Ok(None);
                if let Expression::Valid { groups, .. } =
                    read_expression(&mut reader, meter, id, dict, named)?
                {
                    return Ok(groups);
                }
                let mut held = None;
                let (_, members) = ocgs_members(&mut reader, meter, id, dict, &mut held)?;
                Ok(members.iter().map(|member| member.id).collect())
            }
            _ => Ok(Vec::new()),
        }
    }

    /// OCG `id` (§8.11.2.1): the state when printing; outside `/OCGs` — `pdf.oc`. An intent without
    /// `View` — by the standard: the group does not affect visibility (§8.11.2.3), if the rule
    /// applies ([`Layers::intents`]); otherwise — as gs.
    fn group(
        &self,
        reader: &mut Reader<'_>,
        id: ObjId,
        dict: &Dict,
        why: &mut Why,
    ) -> Result<Seen, Error> {
        let file = reader.file();
        if !self.declared {
            let text = match self.absence {
                Absence::Ignored => None,
                Absence::Refused => Some(REFUSED),
                Absence::File => Some(
                    "no /OCProperties: optional content has no effect (§8.11.4.2); the OCG is visible",
                ),
            };
            if let Some(text) = text {
                let object = Some(id).filter(|id| *id != DIRECT);
                reader.warn(warning(file, "pdf.oc", object, text));
            }
            return Ok(Seen::both(true));
        }
        if !self.listed.contains(&id) {
            reader.warn(warning(
                file,
                "pdf.oc",
                Some(id).filter(|id| *id != DIRECT),
                "OCG is not from /OCGs (Table 98: 'Every optional content group shall be included')",
            ));
        }
        let gs = self.is_on(id);
        match self.intent(reader, id, dict)? {
            Intent::View => Ok(Seen::both(gs)),
            Intent::Other if self.d.intents => {
                why.intent = true;
                why.intent_passed = self.d.intent_passed;
                Ok(Seen {
                    ours: true,
                    gs: Some(gs),
                })
            }
            Intent::Other => Ok(Seen::both(gs)),
            Intent::Invalid => {
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    Some(id).filter(|id| *id != DIRECT),
                    "/Intent of OCG is neither View nor Design (§8.11.2.3: 'shall not use a value other than Design or View'): not read",
                ));
                Ok(Seen::both(gs))
            }
        }
    }

    /// The state of an OCG by [`Layers::is_on`] as an operand of a visibility expression;
    /// `None`: the group has no effect.
    fn operand(
        &self,
        reader: &mut Reader<'_>,
        id: ObjId,
        group: &Dict,
        why: &mut Why,
    ) -> Result<Option<bool>, Error> {
        if self.has_effect(reader, id, group)? {
            return Ok(Some(self.is_on(id)));
        }
        why.intent = true;
        why.intent_passed = self.d.intent_passed;
        Ok(None)
    }

    /// Whether the OCG `id`, named by an OCMD, affects visibility (§8.11.2.3), with the notes of an
    /// OCG outside `/OCGs` and of an intent that is not read.
    fn has_effect(&self, reader: &mut Reader<'_>, id: ObjId, group: &Dict) -> Result<bool, Error> {
        let file = reader.file();
        let object = Some(id).filter(|id| *id != DIRECT);
        if !self.listed.contains(&id) && self.declared {
            reader.warn(warning(
                file,
                "pdf.oc",
                object,
                "OCG is not from /OCGs (Table 98: 'Every optional content group shall be included')",
            ));
        }
        Ok(match self.intent(reader, id, group)? {
            Intent::View => true,
            Intent::Other => !self.d.intents,
            Intent::Invalid => {
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    object,
                    "/Intent of OCG is neither View nor Design (§8.11.2.3): not read",
                ));
                true
            }
        })
    }

    /// OCMD (§8.11.2.2, Table 97): `/VE`, and without a visibility expression `/OCGs` as a
    /// dictionary or array and `/P`. Without `/OCProperties` optional content has no effect
    /// (§8.11.4.2), so `/VE` is not read.
    ///
    fn membership(
        &self,
        reader: &mut Reader<'_>,
        meter: &mut Meter<'_>,
        id: Option<ObjId>,
        dict: &Dict,
        why: &mut Why,
    ) -> Result<Seen, Error> {
        let file = reader.file();
        let text = match self.absence {
            _ if self.declared => None,
            Absence::Ignored => None,
            Absence::Refused => Some(REFUSED),
            Absence::File => Some("no /OCProperties: optional content has no effect (§8.11.4.2)"),
        };
        if let Some(text) = text {
            reader.warn(warning(file, "pdf.oc", id, text));
        }
        if self.declared {
            let mut clauses = Why::default();
            let state = &mut |reader: &mut Reader<'_>, id: ObjId, group: &Dict| {
                self.operand(reader, id, group, &mut clauses)
            };
            match read_expression(reader, meter, id, dict, state)? {
                Expression::Absent => {}
                Expression::Broken(kind) => reader.warn(warning(
                    file,
                    "pdf.oc",
                    id,
                    format!(
                        "/VE of the OCMD dictionary is not a visibility expression (§8.11.2.2): {kind}; read by /OCGs and /P"
                    ),
                )),
                Expression::Valid { value, .. } => {
                    *why = clauses;
                    why.expression = true;
                    return Ok(Seen {
                        ours: value.unwrap_or(true),
                        gs: self.gs_membership(meter, id, dict)?,
                    });
                }
            }
        }
        let mut held = None;
        let (shape, members) = ocgs_members(reader, meter, id, dict, &mut held)?;
        let mut groups = Vec::with_capacity(members.len());
        let mut kept = Vec::with_capacity(members.len());
        for member in &members {
            let Some(group) = member.holder.dict() else {
                continue;
            };
            member_type(reader, id, member.id, group)?;
            if self.has_effect(reader, member.id, group)? {
                kept.push(member.id);
            }
            groups.push((member.id, member_usage(reader, shape, member.id, group)?));
        }
        let policy = policy_of(reader, dict.get(b"P"), id)?;
        let gs = self.gs_visible(shape, &groups, &policy);
        let policy = match policy {
            Policy::Known(name) => name,
            // `/P` that is null or refers to a null or an undefined object: the absent key, AnyOn
            // (ISO 32000-2 Table 97); gs draws such an OCMD.
            Policy::Passed => {
                why.policy = true;
                ANY_ON
            }
            Policy::Unknown => {
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    id,
                    "/P of the OCMD dictionary is not from Table 97: read as AnyOn",
                ));
                ANY_ON
            }
            Policy::NotName => {
                reader.warn(warning(
                    file,
                    "pdf.oc",
                    id,
                    "/P of the OCMD dictionary is not a name (Table 97): the OCMD is visible",
                ));
                return Ok(Seen::both(true));
            }
        };
        let ours = if !self.declared {
            // The caller's choice to draw without optional content (`layers_ignored`): §8.11.4.2
            // is not the clause that applies, and gs has no such reading, so no gs side.
            if self.absence == Absence::Ignored {
                return Ok(Seen::both(true));
            }
            why.properties = true;
            true
        } else {
            match (shape, groups.as_slice()) {
                (Shape::Absent, _) => true,
                // `/OCGs` null or a reference to a null or a missing object: the absent key, so
                // `/P` has no effect and the OCMD is visible (ISO 32000-2 Table 97); gs reads it by
                // `/BaseState` (`s1103_oc` `ocgs_n`, `_r`, `_m`).
                (Shape::Null, _) => {
                    why.ocgs = true;
                    true
                }
                // An empty array, or one of null items only, in gs by `/BaseState` too.
                //
                (_, []) => {
                    why.no_group = true;
                    true
                }
                (_, all) => {
                    if kept.len() < all.len() {
                        why.intent = true;
                        why.intent_passed = self.d.intent_passed;
                    }
                    if kept.is_empty() {
                        // The groups without `View` all dropped out — the OCMD is visible.
                        //
                        true
                    } else if let (Shape::Single, [(group, usage)]) = (shape, all) {
                        if self.printed(*group) {
                            // An OCG from `/AS` with `/Event /Print` — as gs: `/Usage /Print
                            // /PrintState` over `/P`. By the standard `/P` is from the state after
                            // `/AS`, and without `PrintState` the state does not change
                            // (§8.11.4.4).
                            //
                            let standard = applies(policy, [usage.unwrap_or(self.base(*group))]);
                            if standard != gs {
                                reader.warn(warning(
                                    file,
                                    "pdf.gs_reading",
                                    id,
                                    "standard: OCMD by /P from the state of the OCG after /AS (§8.11.2.2, §8.11.4.4); taken: /Usage /Print /PrintState of the OCG over /P",
                                ));
                            }
                            gs
                        } else {
                            // Without `/AS`, `/Usage` does not act (§8.11.4.4): `/P` from base(G).
                            if usage.is_some() {
                                why.usage = true;
                            }
                            applies(policy, [self.base(*group)])
                        }
                    } else {
                        // An array — as gs: base(·) without `/AS` (§8.11.4.5 allows this too).
                        if kept
                            .iter()
                            .any(|group| self.is_on(*group) != self.base(*group))
                        {
                            reader.warn(warning(
                                file,
                                "pdf.gs_reading",
                                id,
                                "standard: a viewer applies /AS when printing (§8.11.4.5); taken: for an OCMD with an /OCGs array /AS is not read",
                            ));
                        }
                        applies(policy, kept.iter().map(|group| self.base(*group)))
                    }
                }
            }
        };
        Ok(Seen { ours, gs: Some(gs) })
    }

    /// The gs answer for an OCMD from the shape of its `/OCGs`, the groups with their `/Usage
    /// /Print /PrintState`, and `/P`: no `/OCGs` — visible; no dictionary at all — by `/BaseState`;
    /// a dictionary — `/P` from base(G), then `/Usage` over it; an array — `/P` from base(·)
    /// without `/AS`. A `/P` that is no name — visible (measurement Z1 `p_not_name_*`,
    /// `dict_p_int_*`).
    fn gs_visible(&self, shape: Shape, groups: &[(ObjId, Option<bool>)], policy: &Policy) -> bool {
        let policy = match policy {
            Policy::Known(name) => name,
            Policy::Unknown => ANY_ON,
            Policy::Passed | Policy::NotName => return true,
        };
        match (shape, groups) {
            (Shape::Absent, _) => true,
            (_, []) => self.d.base != Base::Off,
            (Shape::Single, [(group, usage)]) => {
                usage.unwrap_or_else(|| applies(policy, [self.base(*group)]))
            }
            (_, all) => applies(policy, all.iter().map(|(group, _)| self.base(*group))),
        }
    }

    /// The gs answer for an OCMD drawn by its `/VE`, which gs does not read: `/OCGs` and `/P`, in
    /// silence and without the intents, whose first read carries a note. `None`: they are
    /// refused, which does not refuse the page; a refusal of the meter goes out.
    fn gs_membership(
        &self,
        meter: &mut Meter<'_>,
        id: Option<ObjId>,
        dict: &Dict,
    ) -> Result<Option<bool>, Error> {
        let mut reader = self.doc.reader();
        match self.gs_read(&mut reader, meter, id, dict) {
            Ok(visible) => Ok(Some(visible)),
            Err(error) if meter.refused => Err(error),
            Err(_) => Ok(None),
        }
    }

    fn gs_read(
        &self,
        reader: &mut Reader<'_>,
        meter: &mut Meter<'_>,
        id: Option<ObjId>,
        dict: &Dict,
    ) -> Result<bool, Error> {
        let mut held = None;
        let (shape, members) = ocgs_members(reader, meter, id, dict, &mut held)?;
        let mut groups = Vec::with_capacity(members.len());
        for member in &members {
            let Some(group) = member.holder.dict() else {
                continue;
            };
            member_type(reader, id, member.id, group)?;
            groups.push((member.id, member_usage(reader, shape, member.id, group)?));
        }
        let policy = policy_of(reader, dict.get(b"P"), id)?;
        Ok(self.gs_visible(shape, &groups, &policy))
    }
}

/// The default `/P` (Table 97).
const ANY_ON: &[u8] = b"AnyOn";

/// The answer of the policy `policy` over the states of the groups (Table 97).
fn applies(policy: &[u8], states: impl IntoIterator<Item = bool>) -> bool {
    let mut states = states.into_iter();
    match policy {
        b"AllOn" => states.all(|on| on),
        b"AnyOff" => states.any(|on| !on),
        b"AllOff" => states.all(|on| !on),
        _ => states.any(|on| on),
    }
}

/// The most levels of a visibility expression, whatever `Limits::depth` the caller sets: the walk
/// is recursive.
const EXPRESSION_DEPTH: usize = 256;

/// What the `/VE` of an OCMD is (§8.11.2.2).
enum Expression {
    /// No key, null, a reference to null or to a missing object.
    Absent,
    /// No visibility expression: what is wrong and the first place in document order.
    Broken(String),
    Valid {
        /// `None`: no operand has an effect (D4).
        value: Option<bool>,
        /// The groups named, in the order of their first appearance, each once.
        groups: Vec<ObjId>,
    },
}

/// The state of a group named by an expression; `None`: the group has no effect (D4).
type State<'s> = dyn FnMut(&mut Reader<'_>, ObjId, &Dict) -> Result<Option<bool>, Error> + 's;

/// Why the reading of an expression ends: a refusal, or it is no expression.
enum Stop {
    Refused(Error),
    Broken(String),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Stop {
        Stop::Refused(error)
    }
}

/// An operator (§8.11.2.2).
#[derive(Clone, Copy)]
enum Operator {
    And,
    Or,
    Not,
}

/// An object met in the walk of one expression.
#[derive(Clone, Copy)]
enum Met {
    /// An array the walk is inside of: meeting it again is a loop.
    Open,
    /// A value read: null and a missing object, a group with its state, an array; the height is
    /// the number of levels of an array, 0 for the others.
    Read { value: Option<bool>, height: usize },
}

/// The walk of one expression: whole, without a short circuit, so that neither its validity nor
/// the groups it names depend on the states (D2).
struct Walk<'w, 'd, 's> {
    reader: &'w mut Reader<'d>,
    meter: &'w mut Meter<'s>,
    state: &'w mut State<'w>,
    /// The OCMD, for the notes.
    place: Option<ObjId>,
    /// What each object met is, a link of a reference chain by the object at its end. A direct
    /// group (object 0) is not kept: two of them may differ in intent.
    met: BTreeMap<ObjId, Met>,
    groups: Vec<ObjId>,
    /// A direct group is named already.
    direct: bool,
    /// The sum of the lengths of the arrays opened.
    elements: usize,
    /// The indexes from `/VE` to the element read now.
    path: Vec<usize>,
}

/// The `/VE` of the OCMD `dict` (object `id`), read whole; `state` gives the state of a group, once
/// per object. Each array is charged to `meter` by its length before its elements are read. Past
/// the depth or the elements one value may have, a refusal (D7).
fn read_expression(
    reader: &mut Reader<'_>,
    meter: &mut Meter<'_>,
    id: Option<ObjId>,
    dict: &Dict,
    state: &mut State<'_>,
) -> Result<Expression, Error> {
    let mut walk = Walk {
        reader,
        meter,
        state,
        place: id,
        met: BTreeMap::new(),
        groups: Vec::new(),
        direct: false,
        elements: 0,
        path: Vec::new(),
    };
    match walk.top(dict.get(b"VE")) {
        Ok(None) => Ok(Expression::Absent),
        Ok(Some(value)) => Ok(Expression::Valid {
            value,
            groups: walk.groups,
        }),
        Err(Stop::Refused(error)) => Err(error),
        Err(Stop::Broken(kind)) => {
            let path: String = walk.path.iter().map(|at| format!("[{at}]")).collect();
            Ok(Expression::Broken(format!("{kind} at /VE{path}")))
        }
    }
}

/// The answer of the `/VE` of the OCMD `dict` of `doc` with every group on, the intents aside;
/// `None`: no visibility expression. `spend` is asked for the length of each array before its
/// elements are read.
pub(crate) fn with_every_group_on(
    doc: &Document,
    id: ObjId,
    dict: &Dict,
    spend: &mut dyn FnMut(usize) -> Result<(), Error>,
) -> Result<Option<bool>, Error> {
    let on = &mut |_: &mut Reader<'_>, _: ObjId, _: &Dict| Ok(Some(true));
    let mut reader = doc.reader();
    match read_expression(&mut reader, &mut Meter::new(spend), Some(id), dict, on)? {
        Expression::Valid { value, .. } => Ok(Some(value.unwrap_or(true))),
        Expression::Absent | Expression::Broken(_) => Ok(None),
    }
}

impl Walk<'_, '_, '_> {
    /// `/VE` itself: `None` for the absent key, else the value of the expression.
    fn top(&mut self, ve: Option<&Object>) -> Result<Option<Option<bool>>, Stop> {
        let first = match ve {
            None | Some(Object::Null) => return Ok(None),
            Some(Object::Array(items)) => return Ok(Some(self.array(items, 1)?.0)),
            Some(Object::Ref(first)) => *first,
            other => return Err(Stop::Broken(kind_of(other).to_string())),
        };
        let (end, parsed) = self.reach(first)?;
        let Some(parsed) = parsed else {
            let what = "/VE of the OCMD dictionary";
            self.reader.missing(self.place, what, end, ABSENT);
            return Ok(None);
        };
        match &parsed.body {
            Body::Object(Object::Null) => Ok(None),
            Body::Object(Object::Array(items)) => {
                let (value, _) = self.indirect(end, items, 1)?;
                Ok(Some(value))
            }
            body => Err(Stop::Broken(body_kind(body).to_string())),
        }
    }

    /// The object at the end of the reference chain of `first`; a loop is no expression.
    fn reach(&mut self, first: ObjId) -> Result<(ObjId, Option<Arc<Parsed>>), Stop> {
        match self.reader.reach(first, true)? {
            Reach::At(end, parsed) => Ok((end, parsed)),
            Reach::Loop(at) => Err(Stop::Broken(format!(
                "a reference chain that loops at object {}",
                number(at)
            ))),
        }
    }

    /// An operand at the level `level` of the arrays: its value and height.
    fn operand(&mut self, operand: &Object, level: usize) -> Result<(Option<bool>, usize), Stop> {
        let first = match operand {
            Object::Null => return Ok((None, 0)),
            Object::Array(items) => return self.array(items, level),
            Object::Dict(group) => return Ok((self.group(DIRECT, group)?, 0)),
            Object::Ref(first) => *first,
            other => return Err(Stop::Broken(kind_of(Some(other)).to_string())),
        };
        if let Some(met) = self.met.get(&first).copied() {
            return self.again(met, level);
        }
        let (end, parsed) = self.reach(first)?;
        let read = match (self.met.get(&end).copied(), parsed.as_deref()) {
            (Some(met), _) => self.again(met, level)?,
            (None, None) => {
                let what = "an operand of the /VE of the OCMD dictionary";
                self.reader.missing(self.place, what, end, SKIPPED);
                (None, 0)
            }
            (None, Some(parsed)) => match &parsed.body {
                Body::Object(Object::Null) => (None, 0),
                Body::Object(Object::Dict(group)) => (self.group(end, group)?, 0),
                Body::Object(Object::Array(items)) => self.indirect(end, items, level)?,
                body => return Err(Stop::Broken(body_kind(body).to_string())),
            },
        };
        let (value, height) = read;
        self.met.insert(end, Met::Read { value, height });
        self.met.insert(first, Met::Read { value, height });
        Ok(read)
    }

    /// An object met before, now at the level `level`: not read again, its height counted.
    fn again(&self, met: Met, level: usize) -> Result<(Option<bool>, usize), Stop> {
        match met {
            Met::Open => Err(Stop::Broken("an array that contains itself".to_string())),
            Met::Read { value, height } => {
                if height > 0 {
                    self.deep(level + height - 1)?;
                }
                Ok((value, height))
            }
        }
    }

    /// The array `items` of the object `id`, open while it is read.
    fn indirect(
        &mut self,
        id: ObjId,
        items: &[Object],
        level: usize,
    ) -> Result<(Option<bool>, usize), Stop> {
        self.met.insert(id, Met::Open);
        self.array(items, level)
    }

    /// Refuses the level `level` past the bound.
    fn deep(&self, level: usize) -> Result<(), Error> {
        let bound = self.reader.file().limits().depth.min(EXPRESSION_DEPTH);
        if level > bound {
            return Err(limit(
                self.reader.file(),
                self.place,
                format!(
                    "the visibility expression of the OCMD dictionary has more than {bound} levels (Limits::depth)"
                ),
            ));
        }
        Ok(())
    }

    /// The expression `items` at the level `level`: its value and height.
    fn array(&mut self, items: &[Object], level: usize) -> Result<(Option<bool>, usize), Stop> {
        self.deep(level)?;
        self.elements = self.elements.saturating_add(items.len());
        let bound = self.reader.file().limits().value_items;
        if self.elements > bound {
            return Err(Stop::Refused(limit(
                self.reader.file(),
                self.place,
                format!(
                    "the visibility expression of the OCMD dictionary has more than {bound} elements (Limits::value_items)"
                ),
            )));
        }
        self.meter.spend(items.len())?;
        let Some((first, operands)) = items.split_first() else {
            return Err(Stop::Broken("an empty array".to_string()));
        };
        self.path.push(0);
        let operator = self.operator(first)?;
        self.path.pop();
        match (operator, operands.len()) {
            (_, 0) => {
                return Err(Stop::Broken("an operator without operands".to_string()));
            }
            (Operator::Not, count) if count > 1 => {
                return Err(Stop::Broken(format!("/Not with {count} operands")));
            }
            _ => {}
        }
        let mut result = None;
        let mut height = 0;
        for (index, operand) in operands.iter().enumerate() {
            self.path.push(index + 1);
            let (value, under) = self.operand(operand, level + 1)?;
            self.path.pop();
            height = height.max(under);
            let Some(value) = value else {
                continue;
            };
            result = Some(match (operator, result) {
                (Operator::Not, _) => !value,
                (_, None) => value,
                (Operator::And, Some(before)) => before && value,
                (Operator::Or, Some(before)) => before || value,
            });
        }
        Ok((result, height + 1))
    }

    /// The operator of an expression: a name, direct or by reference.
    fn operator(&mut self, first: &Object) -> Result<Operator, Stop> {
        let find = |name: &[u8]| match name {
            b"And" => Ok(Operator::And),
            b"Or" => Ok(Operator::Or),
            b"Not" => Ok(Operator::Not),
            _ => Err(Stop::Broken(
                "an operator other than /And, /Or and /Not".to_string(),
            )),
        };
        let none = || Err(Stop::Broken("no operator".to_string()));
        match first {
            Object::Name(name) => find(name.as_bytes()),
            Object::Ref(id) => match self.reach(*id)?.1.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Object(Object::Name(name))) => find(name.as_bytes()),
                _ => none(),
            },
            _ => none(),
        }
    }

    /// The state of the dictionary `group` of the object `id`, which is an OCG: its `/Type`, followed
    /// through references, is `/OCG` (Table 96).
    fn group(&mut self, id: ObjId, group: &Dict) -> Result<Option<bool>, Stop> {
        let held;
        let kind = match group.get(b"Type") {
            Some(Object::Ref(target)) => match self.reader.reach(*target, true)? {
                Reach::At(_, Some(parsed)) => {
                    held = parsed;
                    match &held.body {
                        Body::Object(object) => object.as_name(),
                        Body::Stream(_) => None,
                    }
                }
                Reach::At(_, None) | Reach::Loop(_) => None,
            },
            other => other.and_then(Object::as_name),
        };
        match kind {
            Some(b"OCG") => {}
            Some(b"OCMD") => {
                return Err(Stop::Broken("a membership dictionary".to_string()));
            }
            _ => {
                return Err(Stop::Broken("a dictionary without /Type /OCG".to_string()));
            }
        }
        if id != DIRECT || !self.direct {
            self.direct |= id == DIRECT;
            self.groups.push(id);
        }
        Ok((self.state)(self.reader, id, group)?)
    }
}

/// The dictionary of the `/OC` value `oc` with its object; `None`: no dictionary, which hides
/// nothing, with its note when `notes`. A loop refuses.
fn oc_dictionary<'o>(
    reader: &mut Reader<'_>,
    oc: &'o Object,
    notes: bool,
) -> Result<Option<(Option<ObjId>, Holder<'o>)>, Error> {
    let kind = match oc {
        Object::Null => return Ok(None),
        Object::Dict(dict) => return Ok(Some((None, Holder::Direct(dict)))),
        Object::Ref(first) => match reach_end(reader, *first, None, "/OC")? {
            (end, None) => {
                if notes {
                    reader.missing(None, "/OC", end, ABSENT);
                }
                return Ok(None);
            }
            (end, Some(parsed)) => match &parsed.body {
                Body::Object(Object::Dict(_)) => {
                    // Past a reference chain.
                    oc_chain_note(reader, None, "/OC", *first, end);
                    return Ok(Some((Some(end), Holder::Parsed(parsed))));
                }
                Body::Object(Object::Null) => return Ok(None),
                body => body_kind(body),
            },
        },
        other => kind_of(Some(other)),
    };
    if notes {
        let text = format!("/OC is not a dictionary (§8.11.3.3): {kind}; visible");
        reader.warn(warning(reader.file(), "pdf.oc", None, text));
    }
    Ok(None)
}

/// `/Type` of the `/OC` dictionary `dict` (object `id`): `OCG`, `OCMD` or `None`. A reference to a
/// missing object is the absent key (§7.3.7, §7.3.10).
fn oc_type(
    reader: &mut Reader<'_>,
    dict: &Dict,
    id: Option<ObjId>,
) -> Result<Option<&'static [u8]>, Error> {
    let what = "/Type of the /OC dictionary";
    let raw = dict.get(b"Type");
    if let Some(Object::Ref(target)) = raw
        && let (end, None) = reach_end(reader, *target, id, what)?
    {
        reader.missing(id, what, end, ABSENT);
        return Ok(None);
    }
    name_of(reader, raw, id, what, &[b"OCG", b"OCMD"])
}

/// Refuses the member `member` of the `/OCGs` of the OCMD `id` whose dictionary `group` is no OCG.
fn member_type(
    reader: &mut Reader<'_>,
    id: Option<ObjId>,
    member: ObjId,
    group: &Dict,
) -> Result<(), Error> {
    let raw = group.get(b"Type");
    match name_of(reader, raw, Some(member), "/Type OCG", &[b"OCG"])? {
        Some(_) => Ok(()),
        None => Err(malformed(
            reader.file(),
            id,
            format!(
                "/OCGs item of the OCMD dictionary {} is not an OCG",
                number(member)
            ),
        )),
    }
}

/// `/Usage /Print /PrintState` of a member: read by gs only for an `/OCGs` that is a dictionary.
fn member_usage(
    reader: &mut Reader<'_>,
    shape: Shape,
    member: ObjId,
    group: &Dict,
) -> Result<Option<bool>, Error> {
    match shape {
        Shape::Single => usage_state(reader, member, group),
        _ => Ok(None),
    }
}

/// The `/OC` result: by the engine rule and by the gs rule (`None`: gs reads what the engine
/// refuses, so the answers are not compared).
#[derive(Clone, Copy, Debug)]
struct Seen {
    ours: bool,
    gs: Option<bool>,
}

impl Seen {
    fn both(visible: bool) -> Seen {
        Seen {
            ours: visible,
            gs: Some(visible),
        }
    }
}

/// Why the engine draws by the standard (R1): the items for `pdf.by_standard`.
#[derive(Default)]
struct Why {
    properties: bool,
    intent: bool,
    usage: bool,
    /// OCMD `/P` is null or refers to a null or a missing object.
    policy: bool,
    /// The OCG intent rule applies past an `/Intent` of `/D` that is null or missing.
    intent_passed: bool,
    /// OCMD `/OCGs` is null or refers to a null or a missing object.
    ocgs: bool,
    /// OCMD `/OCGs` is an array without a group.
    no_group: bool,
    /// The OCMD is read by its visibility expression.
    expression: bool,
}

impl Why {
    fn text(&self) -> String {
        let mut parts = Vec::new();
        if self.expression {
            parts.push("/VE of the OCMD is used in preference to /OCGs and /P, §8.11.2.2");
        }
        if self.properties {
            parts.push("without /OCProperties optional content has no effect, §8.11.4.2");
        }
        if self.intent {
            parts.push("OCG with an intent without View does not affect visibility, §8.11.2.3");
        }
        if self.intent && self.intent_passed {
            parts.push(
                "/Intent of /D is null or refers to a missing object, so the key is absent and the intent is View, §7.3.7, §7.3.10 and ISO 32000-2 Table 99",
            );
        }
        if self.usage {
            parts.push(
                "OCMD by /P from the state of the OCG, /Usage without /AS has no effect, §8.11.2.2 and §8.11.4.4",
            );
        }
        if self.policy {
            parts.push(
                "/P of the OCMD is null or refers to a missing object, so the key is absent and the policy is AnyOn, §7.3.7, §7.3.10 and ISO 32000-2 Table 97",
            );
        }
        if self.ocgs {
            parts.push(
                "/OCGs of the OCMD is null or refers to a missing object, so the key is absent and /P has no effect, §7.3.7, §7.3.10 and ISO 32000-2 Table 97",
            );
        }
        if self.no_group {
            parts.push("/OCGs of the OCMD has no group, so /P has no effect, ISO 32000-2 Table 97");
        }
        parts.join("; ")
    }
}

/// The kind of the `/OCGs` of an OCMD.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Shape {
    /// No key.
    Absent,
    /// A dictionary (by reference or direct).
    Single,
    /// An array.
    Array,
    /// `null`, or a reference to a null or a missing object: the absent key (§7.3.7, §7.3.10,
    /// Table 97); in gs — by `/BaseState`.
    Null,
}

/// An OCG from the `/OCGs` of an OCMD.
struct Member<'o> {
    id: ObjId,
    holder: Holder<'o>,
}

/// The members of the `/OCGs` of the OCMD `dict` (object `id`; ISO 32000-2 Table 97), as both the
/// visibility of an OCMD ([`Layers::visible`]) and the groups it names ([`Layers::members`]) read
/// them: a dictionary, an array, a reference chain to either; null items and references to null or
/// to missing objects skipped (Table 97); a repeat once. The array is charged to `meter` by its
/// length before its items are read. `held` keeps the object `/OCGs` refers to.
fn ocgs_members<'o>(
    reader: &mut Reader<'_>,
    meter: &mut Meter<'_>,
    id: Option<ObjId>,
    dict: &'o Dict,
    held: &'o mut Option<Arc<Parsed>>,
) -> Result<(Shape, Vec<Member<'o>>), Error> {
    let file = reader.file();
    // Without a copy: an OCG by number; a direct dictionary is object 0, as in gs (measurement
    // Z1 `on_direct_base_off`).
    //
    //
    //
    let mut members: Vec<Member<'_>> = Vec::new();
    let mut shape = Shape::Absent;
    // A reference to a missing object at `/OCGs` is its null (§7.3.10), and a null `/OCGs` is
    // the absent key (§7.3.7); an array item that refers to one is a null item: skipped. Past a
    // reference chain.
    //
    let ocgs = match dict.get(b"OCGs") {
        Some(Object::Ref(first)) => match reach_noted(reader, *first, id, "/OCGs of an OCMD")? {
            (target, None) => {
                reader.missing(id, "/OCGs of the OCMD dictionary", target, ABSENT);
                Some(&NULL)
            }
            (target, Some(parsed)) => {
                let ocgs_ref: &'o Arc<Parsed> = held.insert(parsed);
                match &ocgs_ref.body {
                    Body::Object(Object::Dict(_)) => {
                        shape = Shape::Single;
                        members.push(Member {
                            id: target,
                            holder: Holder::Parsed(ocgs_ref.clone()),
                        });
                        None
                    }
                    Body::Object(object) => Some(object),
                    Body::Stream(_) => {
                        return Err(malformed(
                            file,
                            id,
                            "/OCGs of the OCMD dictionary is a stream",
                        ));
                    }
                }
            }
        },
        other => other,
    };
    match ocgs {
        None => {}
        Some(Object::Dict(direct)) => {
            shape = Shape::Single;
            members.push(Member {
                id: DIRECT,
                holder: Holder::Direct(direct),
            });
        }
        Some(Object::Null) => shape = Shape::Null,
        Some(Object::Array(items)) => {
            shape = Shape::Array;
            meter.spend(items.len())?;
            // An array member by reference — once: a repeat would be removed by the `retain`
            // below anyway.
            let mut taken = BTreeSet::new();
            for item in items {
                match item {
                    Object::Null => {}
                    Object::Dict(direct) => members.push(Member {
                        id: DIRECT,
                        holder: Holder::Direct(direct),
                    }),
                    Object::Ref(target) if taken.contains(target) => {}
                    Object::Ref(target) => {
                        taken.insert(*target);
                        // A reference chain to its end, read as the standard reads it, as
                        // gs does (`oc_ocgs_item`, no note).
                        let what = "/OCGs item of the OCMD dictionary";
                        let (end, parsed) = reach_end(reader, *target, id, what)?;
                        let Some(parsed) = parsed else {
                            reader.missing(id, what, end, SKIPPED);
                            continue;
                        };
                        if matches!(parsed.body, Body::Object(Object::Null)) {
                            continue;
                        }
                        if !matches!(parsed.body, Body::Object(Object::Dict(_))) {
                            return Err(malformed(
                                file,
                                id,
                                format!(
                                    "/OCGs item of the OCMD dictionary {} is not an OCG",
                                    number(end)
                                ),
                            ));
                        }
                        members.push(Member {
                            id: end,
                            holder: Holder::Parsed(parsed),
                        });
                    }
                    other => {
                        return Err(malformed(
                            file,
                            id,
                            format!(
                                "/OCGs item of the OCMD dictionary is not a reference: {}",
                                kind_of(Some(other))
                            ),
                        ));
                    }
                }
            }
        }
        Some(other) => {
            return Err(malformed(
                file,
                id,
                format!("/OCGs of the OCMD dictionary: {}", kind_of(Some(other))),
            ));
        }
    }
    // A repeat of an OCG in the `/OCGs` of an OCMD changes nothing: the state is computed once.
    let mut seen_ids = BTreeSet::new();
    members.retain(|member| seen_ids.insert(member.id));
    Ok((shape, members))
}

/// `/P` OCMD.
enum Policy {
    Known(&'static [u8]),
    /// A name not from Table 97.
    Unknown,
    /// Not a name.
    NotName,
    /// `null` or a reference to a null or a missing object: the absent key.
    ///
    Passed,
}

/// `/P` direct or by reference; without the key AnyOn; null and a reference to a null or a missing one — `Policy::Passed`,
/// the missing one with `pdf.missing_object`.
fn policy_of(
    reader: &mut Reader<'_>,
    object: Option<&Object>,
    place: Option<ObjId>,
) -> Result<Policy, Error> {
    const POLICIES: [&[u8]; 4] = [b"AllOn", ANY_ON, b"AnyOff", b"AllOff"];
    let Some(object) = object else {
        return Ok(Policy::Known(ANY_ON));
    };
    let of = |name: &[u8]| match POLICIES.iter().copied().find(|known| *known == name) {
        Some(known) => Policy::Known(known),
        None => Policy::Unknown,
    };
    Ok(match object {
        Object::Name(name) => of(name.as_bytes()),
        Object::Null => Policy::Passed,
        // A reference chain to its end.
        Object::Ref(target) => {
            match reach_end(reader, *target, place, "/P of the OCMD dictionary")? {
                (_, Some(parsed)) => match &parsed.body {
                    Body::Object(Object::Name(name)) => of(name.as_bytes()),
                    Body::Object(Object::Null) => Policy::Passed,
                    _ => Policy::NotName,
                },
                (end, None) => {
                    reader.missing(place, "/P of the OCMD dictionary", end, ABSENT);
                    Policy::Passed
                }
            }
        }
        _ => Policy::NotName,
    })
}

/// The OCG intent (§8.11.2.3) against the intent of the `/D` configuration — `View` (Table 99).
#[derive(Clone, Copy, Debug)]
enum Intent {
    /// There is `View` (or no key).
    View,
    /// Only valid names without `View` (`Design`) or an empty array: the group does not affect
    /// visibility.
    Other,
    /// Not a name and not an array of names, or a name that is not `View`/`Design`: a violation, as
    /// in gs.
    Invalid,
}

/// The key of the intent memory: an OCG by number or an `/Intent` value by reference.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum IntentKey {
    Group(ObjId),
    Target(ObjId),
}

/// The intent memory of a [`Layers`] at one moment. What it holds changes an answer: a missing
/// `/Intent` target gives its note on the first read only.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct IntentMemo(BTreeMap<IntentKey, Intent>);

impl IntentMemo {
    /// An estimate of the bytes of the table.
    pub fn bytes(&self) -> u64 {
        (self.0.len() * std::mem::size_of::<(IntentKey, Intent)>()) as u64
    }
}

/// The live intent memory of a [`Layers`] and its clones ([`Layers::intents_handle`]).
#[doc(hidden)]
#[derive(Debug)]
pub struct IntentHandle(Arc<Mutex<BTreeMap<IntentKey, Intent>>>);

impl IntentHandle {
    /// A copy of the memory now.
    pub fn copy(&self) -> IntentMemo {
        IntentMemo(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        )
    }

    /// Put `memo` in place of the memory.
    pub fn replace(&self, memo: IntentMemo) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = memo.0;
    }
}

/// The intent by the `/Intent` value.
fn intent_names(object: &Object) -> Intent {
    let names: Vec<&[u8]> = match object {
        Object::Name(name) => vec![name.as_bytes()],
        Object::Array(items) => {
            let mut names = Vec::with_capacity(items.len());
            for item in items {
                match item.as_name() {
                    Some(name) => names.push(name),
                    None => return Intent::Invalid,
                }
            }
            names
        }
        _ => return Intent::Invalid,
    };
    if names
        .iter()
        .any(|name| *name != b"View" && *name != b"Design")
    {
        Intent::Invalid
    } else if names.contains(&b"View".as_slice()) {
        Intent::View
    } else {
        Intent::Other
    }
}

impl Layers<'_> {
    /// A handle of the intent memory, which stays good once the layers have moved into an
    /// interpreter.
    #[doc(hidden)]
    pub fn intents_handle(&self) -> IntentHandle {
        IntentHandle(Arc::clone(&self.intent_memo))
    }

    fn remembered(&self, key: IntentKey) -> Option<Intent> {
        let memo = self
            .intent_memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        memo.get(&key).copied()
    }

    fn remember(&self, key: IntentKey, intent: Intent) {
        let mut memo = self
            .intent_memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        memo.insert(key, intent);
    }

    /// The intent of the OCG `id` with the dictionary `dict`; an indirect OCG and an `/Intent` by
    /// reference are counted once (a direct OCG — object 0 — every time: its dictionary is its
    /// own).
    fn intent(&self, reader: &mut Reader<'_>, id: ObjId, dict: &Dict) -> Result<Intent, Error> {
        self.intent_of(reader, id, dict, true)
    }

    /// [`Layers::intent`]; `remember` writes the intent memory.
    fn intent_of(
        &self,
        reader: &mut Reader<'_>,
        id: ObjId,
        dict: &Dict,
        remember: bool,
    ) -> Result<Intent, Error> {
        let group = (id != DIRECT).then_some(IntentKey::Group(id));
        if let Some(found) = group.and_then(|key| self.remembered(key)) {
            return Ok(found);
        }
        // `/Intent` null or by reference to a null or an undefined object is the absent key: View
        // (Table 96; §7.3.7, §7.3.10).
        let intent = match dict.get(b"Intent") {
            None | Some(Object::Null) => Intent::View,
            Some(Object::Ref(target)) => match self.remembered(IntentKey::Target(*target)) {
                Some(found) => found,
                None => {
                    let what = "/Intent of OCG";
                    let place = group.map(|_| id);
                    let found = match reach_end(reader, *target, place, what)? {
                        (_, Some(parsed)) => match &parsed.body {
                            Body::Object(Object::Null) => Intent::View,
                            Body::Object(object) => intent_names(object),
                            Body::Stream(_) => Intent::Invalid,
                        },
                        (end, None) => {
                            reader.missing(group.map(|_| id), "/Intent of OCG", end, ABSENT);
                            Intent::View
                        }
                    };
                    if remember {
                        self.remember(IntentKey::Target(*target), found);
                    }
                    found
                }
            },
            Some(object) => intent_names(object),
        };
        if let Some(key) = group.filter(|_| remember) {
            self.remember(key, intent);
        }
        Ok(intent)
    }
}

/// The `/Usage /Print /PrintState` of the OCG of the dictionary `dict`: `ON`, `OFF` or `None` if
/// there is no key. Another value — a refusal: gs complains (`An object has an unexpected value`,
/// measurement Z1 `dict_usage_foo`).
fn usage_state(reader: &mut Reader<'_>, id: ObjId, dict: &Dict) -> Result<Option<bool>, Error> {
    let place = Some(id).filter(|id| *id != DIRECT);
    let Some(usage) = sub_dict(reader, dict.get(b"Usage"), place, "/Usage OCG")? else {
        return Ok(None);
    };
    let Some(usage) = usage.dict() else {
        return Ok(None);
    };
    let Some(print) = sub_dict(reader, usage.get(b"Print"), place, "/Usage /Print OCG")? else {
        return Ok(None);
    };
    let Some(print) = print.dict() else {
        return Ok(None);
    };
    // Null and a reference to a null or a missing object are the absent key (§7.3.7,
    // §7.3.10).
    match print.get(b"PrintState") {
        None | Some(Object::Null) => return Ok(None),
        Some(Object::Ref(target)) => match reach_end(reader, *target, place, "/PrintState OCG")? {
            (end, None) => {
                reader.missing(place, "/PrintState OCG", end, ABSENT);
                return Ok(None);
            }
            (_, Some(parsed)) if matches!(parsed.body, Body::Object(Object::Null)) => {
                return Ok(None);
            }
            (_, Some(_)) => {}
        },
        Some(_) => {}
    }
    match name_of(
        reader,
        print.get(b"PrintState"),
        place,
        "/PrintState OCG",
        &[b"ON", b"OFF"],
    )? {
        Some(b"ON") => Ok(Some(true)),
        Some(_) => Ok(Some(false)),
        None if print.get(b"PrintState").is_none() => Ok(None),
        None => Err(malformed(
            reader.file(),
            place,
            "/PrintState of OCG is neither ON nor OFF",
        )),
    }
}

/// A dictionary direct or by reference; no key, `null` and a reference to a null or a missing
/// object — `None` (§7.3.7, §7.3.10); anything else — a refusal.
fn sub_dict<'o>(
    reader: &mut Reader<'_>,
    object: Option<&'o Object>,
    place: Option<ObjId>,
    what: &str,
) -> Result<Option<Holder<'o>>, Error> {
    match object {
        None | Some(Object::Null) => Ok(None),
        Some(Object::Dict(dict)) => Ok(Some(Holder::Direct(dict))),
        Some(Object::Ref(target)) => match reach_end(reader, *target, place, what)? {
            (_, Some(parsed)) if matches!(parsed.body, Body::Object(Object::Dict(_))) => {
                Ok(Some(Holder::Parsed(parsed)))
            }
            (_, Some(parsed)) if matches!(parsed.body, Body::Object(Object::Null)) => Ok(None),
            (_, Some(parsed)) => Err(malformed(
                reader.file(),
                place,
                format!("{what} has the wrong type: {}", body_kind(&parsed.body)),
            )),
            (end, None) => {
                reader.missing(place, what, end, ABSENT);
                Ok(None)
            }
        },
        Some(other) => Err(malformed(
            reader.file(),
            place,
            format!("{what} has the wrong type: {}", kind_of(Some(other))),
        )),
    }
}

fn body_kind(body: &Body) -> &'static str {
    match body {
        Body::Object(object) => kind_of(Some(object)),
        Body::Stream(_) => "stream",
    }
}

/// The `/OC` dictionary: a read indirect object or the caller's direct dictionary.
enum Holder<'o> {
    Parsed(Arc<Parsed>),
    Direct(&'o Dict),
}

impl Holder<'_> {
    fn dict(&self) -> Option<&Dict> {
        match self {
            Holder::Parsed(parsed) => match &parsed.body {
                Body::Object(Object::Dict(dict)) => Some(dict),
                _ => None,
            },
            Holder::Direct(dict) => Some(dict),
        }
    }
}

/// A name from the list `known` — direct or by reference, as everywhere in the model; another name
/// or a non-name — `None`. The name is compared without a copy: by reference it may be shared and
/// huge. A reference to a missing one — a refusal.
fn name_of(
    reader: &mut Reader<'_>,
    object: Option<&Object>,
    place: Option<ObjId>,
    what: &str,
    known: &[&'static [u8]],
) -> Result<Option<&'static [u8]>, Error> {
    let find = |name: &[u8]| known.iter().copied().find(|known| *known == name);
    Ok(match object {
        Some(Object::Ref(target)) => match reach_end(reader, *target, place, what)? {
            (_, Some(parsed)) => match &parsed.body {
                Body::Object(Object::Name(name)) => find(name.as_bytes()),
                _ => None,
            },
            (end, None) => {
                return Err(malformed(
                    reader.file(),
                    place,
                    format!("{what} refers to a missing object {}", number(end)),
                ));
            }
        },
        Some(Object::Name(name)) => find(name.as_bytes()),
        _ => None,
    })
}

/// The OCG keys of another kind read as ON under the gs reading: counted per
/// [`Document::layers`] call, the note in the OCG met first.
#[derive(Default)]
struct Keys {
    usage: Wrong<ObjId>,
    print: Wrong<ObjId>,
    state: Wrong<ObjId>,
}

impl Keys {
    /// One note per key.
    fn finish(&self, reader: &mut Reader<'_>) {
        let keys = [
            (&self.usage, "/Usage of OCG is not a dictionary"),
            (&self.print, "/Usage /Print of OCG is not a dictionary"),
            (&self.state, "/PrintState of OCG is neither /ON nor /OFF"),
        ];
        for (wrong, what) in keys {
            let text = wrong.text(
                "OCGs",
                "OCG",
                |id| format!("OCG {}", number(id)),
                |part, _| format!("{what} in {part}: ON"),
            );
            if let (Some(text), Some((id, _))) = (text, wrong.first) {
                repair(reader, Some(id), text);
            }
        }
    }
}

/// The OCG `id` state in print by its `/Usage /Print /PrintState`; `None` where there is none (ON in
/// `/D`, as in gs). Under the gs reading a key of another kind, and a `/PrintState` name other than
/// `/ON` and `/OFF`, is ON, counted in `keys`.
fn print_state(reader: &mut Reader<'_>, id: ObjId, keys: &mut Keys) -> Result<Option<bool>, Error> {
    let file = reader.file();
    let place = Some(id);
    let group = reader
        .value(id)?
        .ok_or_else(|| malformed(file, place, format!("OCG {} is missing", number(id))))?;
    let refuse = |key: &str, got: &Got| {
        let detail = match got {
            Got::Missing(target) => {
                format!("refers to a missing object {}", number(*target))
            }
            Got::Found(found) => format!("has the wrong type: {}", kind_of(found.object())),
            Got::Absent => String::from("is missing"),
        };
        malformed(file, place, format!("{key} OCG {detail}"))
    };
    if group.stream().is_some() || group.dict().is_none() {
        return Err(refuse("dictionary", &Got::Found(group)));
    }
    // `/Usage`, `/Print`, `/PrintState`: null and a reference to a missing object are the absent
    // key (§7.3.7, §7.3.10).
    let got = reader.key(&group, b"Usage")?;
    let usage = match reader.absent(got, place, "/Usage OCG") {
        Got::Absent => return Ok(None),
        Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
        Got::Found(found) if gs_reads(reader) => {
            keys.usage.add(id, kind_of(found.object()));
            return Ok(Some(true));
        }
        other => return Err(refuse("/Usage", &other)),
    };
    let got = reader.key(&usage, b"Print")?;
    let print = match reader.absent(got, place, "/Usage /Print OCG") {
        Got::Absent => return Ok(None),
        Got::Found(found) if found.stream().is_none() && found.dict().is_some() => found,
        Got::Found(found) if gs_reads(reader) => {
            keys.print.add(id, kind_of(found.object()));
            return Ok(Some(true));
        }
        other => return Err(refuse("/Usage /Print", &other)),
    };
    let got = reader.key(&print, b"PrintState")?;
    match reader.absent(got, place, "/PrintState OCG") {
        Got::Absent => Ok(None),
        Got::Found(found) => match found.object().and_then(Object::as_name) {
            Some(b"OFF") => Ok(Some(false)),
            Some(b"ON") => Ok(Some(true)),
            _ if gs_reads(reader) => {
                keys.state.add(id, kind_of(found.object()));
                Ok(Some(true))
            }
            _ => Err(refuse("/PrintState", &Got::Found(found))),
        },
        other => Err(refuse("/PrintState", &other)),
    }
}
