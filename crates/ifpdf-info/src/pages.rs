//! Pages and lists of the document: page record, census, page groups, call limit.
//!
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Feature, First, Interpreter, Outcome, Src};
use ifpdf_host::Cancel;
use ifpdf_model::{
    BoxKind, Chain, Document, Error, ErrorKind, Name, ObjId, Object, Page, Step, Value,
};
use sha2::{Digest, Sha256};

use crate::data::{
    AnnotationCount, BoxName, Boxes, ColorSpaceData, Context, DeclaredBoxes, DefSource, FontData,
    HiddenSpot, ImageData, InkData, InkDefData, InkKind, InkValueData, IntentData, PageData,
    PageError, PageIntents, Pages, ProfileData, ProfileUseData, Role, ShownFeatures,
};
use crate::notes::Notes;
use crate::read::{Found, Raw, Reader, VALUE};
use crate::sink::{Census, Facts, FontKey, ImageFields};
use crate::texts::{Budgets, Kind, Texts};
use crate::{Equivalent, Limits, Work, text};

/// Code of the call limit.
pub const LIMIT: &str = "info.limit";

/// The bounds of the further ink definitions: those of the spaces a page sets after the first
/// registration of an ink ([`ifpdf_content::Inks::further`]). A first registration is listed
/// whatever bound is met.
///
/// The records of a page, in bytes: 131,072 spaces of one ink at 128 bytes, the space remembered
/// and its record.
pub const FURTHER_BYTES: usize = 16 << 20;
/// The distinct definitions of one ink on one page, the first registration among them: a page of
/// proper production has one or two, and a list longer than this helps no reader.
const PAGE_DEFINITIONS: usize = 256;
/// The records read per call: 10,000 pages, 27 inks, 7 spaces of each. One content and one resource
/// dictionary may serve every page, so the records are not bounded by the file.
const FURTHER_RECORDS: usize = 2_097_152;
/// The bytes of the signatures of further definitions per call: the records made and the
/// signatures given to each definition.
const FURTHER_SIGNATURES: usize = 256 << 20;
/// The entries that further definitions add to the lists per call: about 64 MiB.
const FURTHER_ENTRIES: usize = 262_144;
/// The notes per call that name a page, or an ink of a page, past its bound. [`LIMIT`] stands
/// outside [`crate::notes::MAX`], and one content may serve every page: without a bound of their
/// own the notes grow with the pages times the inks. One note more gives the number of the rest.
const FURTHER_NOTES: usize = 100;
/// The bytes of an ink name in such a note: the length ISO 32000-1, Annex C, Table C.1 gives as
/// the limit of a name; a file may hold a longer one.
pub(crate) const NOTE_NAME: usize = 127;
/// The bounds of a call on its further ink definitions; the default is the constants above.
#[derive(Clone, Copy, Debug)]
pub struct FurtherBounds {
    records: usize,
    signatures: usize,
    entries: usize,
}

impl Default for FurtherBounds {
    fn default() -> Self {
        Self {
            records: FURTHER_RECORDS,
            signatures: FURTHER_SIGNATURES,
            entries: FURTHER_ENTRIES,
        }
    }
}

/// The bytes of the records of the pages' own output intents per call, a record read again for
/// another page included: one intent with a long string may be named by every page.
pub const PAGE_INTENT_BYTES: usize = 64 << 20;
/// A set the model refuses leaves no record, but may have copied strings up to its own limits: it
/// is charged this part of the bytes, so as many refusals end the reading.
const REFUSED_PART: usize = 16;

/// The records between two polls of the cancel flag.
const FURTHER_POLL: usize = 1024;

/// Transparency flags of a page (R7); the page group itself does not count.
const TRANSPARENCY: [Feature; 8] = [
    Feature::FormGroup,
    Feature::SoftMaskLuminosity,
    Feature::SoftMaskAlpha,
    Feature::ImageSoftMask,
    Feature::ImageSmaskInMask,
    Feature::ConstantAlpha,
    Feature::BlendMode,
    Feature::AnnotationOpacity,
];

/// Add a page to a group: pages go in ascending order.
pub fn push(pages: &mut Pages, number: u32) {
    match pages.last_mut() {
        Some([_, last]) if *last == number => {}
        Some([_, last]) if last.checked_add(1) == Some(number) => *last = number,
        _ => pages.push([number, number]),
    }
}

#[derive(Default)]
struct InkAcc {
    plates: Option<Pages>,
    painted: Option<Pages>,
    dropped: Option<Pages>,
    /// Definitions in the order of first registration: the key of the value and the record.
    definitions: Vec<(Key, InkDefData)>,
    /// Key of the value → number in `definitions` (no pass over the list for every page).
    ///
    positions: BTreeMap<Key, usize>,
}

impl InkAcc {
    /// The definition `data` on the page `number`; `false`: it is a new entry of the list and
    /// `room` is 0, so it is not listed. A new entry takes one from `room`.
    fn define(&mut self, key: Key, mut data: InkDefData, number: u32, room: &mut usize) -> bool {
        let known = self.positions.get(&key);
        match known.and_then(|&index| self.definitions.get_mut(index)) {
            Some((_, known)) => push(&mut known.pages, number),
            None => {
                let Some(left) = room.checked_sub(1) else {
                    return false;
                };
                *room = left;
                data.pages = vec![[number, number]];
                self.positions.insert(key, self.definitions.len());
                self.definitions.push((key, data));
            }
        }
        true
    }
}

/// Definition key by value: SHA-256 of the canonical record.
type Key = [u8; 32];

/// Ink definition on a page: the key by value and the record without pages.
pub type Def = (Key, InkDefData);

fn mark(pages: &mut Option<Pages>, number: u32) {
    push(pages.get_or_insert_with(Vec::new), number);
}

/// A profile of drawing.
struct ProfileAcc {
    /// Its stream: the first of the first page, whose facts are in object order.
    id: ObjId,
    profile: ProfileData,
    contexts: BTreeSet<Context>,
    pages: Pages,
}

/// An image of the document.
pub struct ImageAcc {
    roles: BTreeSet<Role>,
    fields: ImageFields,
    /// The fields are those of an image, not of a mask.
    pub as_image: bool,
    contexts: BTreeSet<Context>,
    pages: Pages,
}

/// Document lists and page records.
#[derive(Default)]
pub struct Book {
    pages: Vec<PageData>,
    /// `Debug` of a page record without numbers → its place in `pages`: `Debug` of numbers is the
    /// same shortest round-trip form that `serde_json` writes.
    index: BTreeMap<String, usize>,
    inks: BTreeMap<(InkKind, Vec<u8>), InkAcc>,
    /// Spot inks by the first registration in the document: page by page.
    registered: Vec<Vec<u8>>,
    registered_set: BTreeSet<Vec<u8>>,
    spaces: BTreeMap<(&'static str, u32), (BTreeSet<Context>, Pages)>,
    /// The profiles of drawing by `(sha256, components)`.
    profiles: BTreeMap<(String, u32), ProfileAcc>,
    fonts: BTreeMap<FontKey, (BTreeSet<Context>, Pages)>,
    images: BTreeMap<ObjId, ImageAcc>,
}

/// Document lists in the order of R13.
pub struct Lists {
    pub pages: Vec<PageData>,
    /// Numbers of pages with `error`: their info is not in the lists.
    pub unread: Pages,
    pub inks: Vec<InkData>,
    pub color_spaces: Vec<ColorSpaceData>,
    pub profiles: Vec<ProfileUseData>,
    pub fonts: Vec<FontData>,
    pub images: Vec<ImageData>,
    /// The pages' own output intents, with `page_intents`.
    pub page_output_intents: Vec<PageIntents>,
    /// The pages' `/PieceInfo` trees, with `trees`.
    pub piece_info: Option<Vec<crate::data::PieceInfoData>>,
    /// The halftones in effect, with screening.
    pub screening: Option<Vec<crate::data::ScreenData>>,
    /// The inks painted under each set of layers, with `layer_inks`.
    pub layer_inks: Option<Vec<crate::data::LayerInks>>,
    /// The forms the pages paint, with `forms`.
    pub forms: Option<Vec<crate::data::FormData>>,
    /// The features with every optional content shown, with `features_shown`.
    pub features_shown: Option<Vec<ShownFeatures>>,
    /// The ink values, with `ink_values`.
    pub ink_values: Option<InkValueData>,
}

/// What a collection asks beyond the lists.
pub struct Ask<'a> {
    /// The evaluator of the equivalents of ink definitions.
    pub hook: Option<Equivalent>,
    /// The sampler of the `/DotGain` functions.
    pub sample: Option<crate::Sample>,
    /// The profiles of drawing are read (`info`; `inks_with` reads none). Every route, `inks_with`
    /// included, reads the output intents and the profiles of ICCBased CMYK colours and groups
    /// compared with the profile of the one intent that counts, into `decoded`.
    ///
    pub profiles: bool,
    /// The output intents whose `/MixingHints` are read (`inks_with`: none).
    pub intents: &'a [ifpdf_model::OutputIntent],
    /// The pages' own output intents are read (`inks_with`: none).
    pub page_intents: Option<PageIntentsAsk<'a>>,
    /// The pages' `/PieceInfo` trees are built.
    pub trees: bool,
    /// The screening level.
    pub screening: crate::Screening,
    /// The layer inks, with `Request::layer_inks`.
    pub layer_inks: Option<LayerAsk<'a>>,
    /// The forms, with `Request::forms`.
    pub forms: Option<FormsAsk<'a>>,
    /// The interpreter of the run with every optional content shown, with
    /// `Request::features_shown`.
    pub features_shown: Option<&'a Interpreter<'a>>,
    /// The ink values, with `Request::ink_values`.
    pub values: Option<ValuesAsk<'a>>,
    /// The bounds of the further ink definitions.
    pub further: FurtherBounds,
}

/// What the ink values need of the call.
pub struct ValuesAsk<'a> {
    /// The interpreter of the run with every optional content shown.
    pub second: &'a Interpreter<'a>,
    /// The evaluator of the functions of shadings.
    pub extent: Option<crate::Extent>,
    /// The converter of a white; it needs `output`.
    pub white: Option<crate::White>,
    /// The bytes of the profile the caller draws the plates in.
    pub output: Option<&'a [u8]>,
}

/// What the pages' own output intents need of the call.
pub struct PageIntentsAsk<'a> {
    /// The profiles the document's intents read: the pages go on with them.
    pub profiles: &'a crate::doc::Profiles,
    /// The bytes of all records: [`PAGE_INTENT_BYTES`].
    pub bytes: usize,
}

/// What the forms need of the call.
pub struct FormsAsk<'a> {
    /// The interpreter of the run with every optional content shown, with `forms_hidden`.
    pub second: Option<&'a Interpreter<'a>>,
    /// The groups of `layers`, in order.
    pub groups: &'a [ObjId],
    /// The layers as the first run reads them, in a reading of their own.
    pub verdicts: &'a ifpdf_model::Layers<'a>,
}

/// The runs with every optional content shown a page read may make: one interpreter, and who
/// asks for its run.
#[derive(Clone, Copy)]
struct Seconds<'a> {
    all: Option<&'a Interpreter<'a>>,
    layers: bool,
    forms: bool,
    features: bool,
    values: bool,
    ceiling: &'a Work,
}

/// What the runs with every optional content shown spent without `layer_inks`, apart from the
/// call's work.
struct Hidden {
    spent: Work,
    /// The ceiling notes were given: no further run.
    said: bool,
}

/// What the layer inks need of the call.
pub struct LayerAsk<'a> {
    /// The interpreter of the run with every optional content shown.
    pub second: &'a Interpreter<'a>,
    /// The groups of `layers`, in order.
    pub groups: &'a [ObjId],
}

/// The state a page read borrows from the call: the tree budget, the screening, the `/PieceInfo`
/// groups, the output intent's profile with the colours of JPEG 2000 images.
///
pub struct Carry<'a> {
    pub budget: crate::tree::Budget,
    screen: Option<crate::screen::Screen>,
    intent: Option<crate::sink::Intent>,
    pieces: Option<Pieces>,
    own_intents: Option<OwnIntents>,
    layered: Option<crate::layered::Layered>,
    forms: Option<crate::forms::Forms<'a>>,
    shown: Option<Shown>,
    values: Option<crate::values::Values>,
    /// The run with every optional content shown of the page read last, for `hidden_spots`.
    second: Option<(Outcome, Facts)>,
    /// The note of the content the page read last loses: it stands after the page's other notes.
    lost: Option<String>,
    hidden: Hidden,
    /// The budget of the texts of the call.
    texts: Texts,
    /// `Book::images`, while a page is read (D2).
    images: BTreeMap<ObjId, ImageAcc>,
}

/// The spot inks that the runs with every optional content shown register and the printed runs of
/// their pages do not, with budgets of their own: no record of `Data::inks` loses an equivalent
/// to them.
struct HiddenSpots {
    inks: BTreeMap<Vec<u8>, InkAcc>,
    sigs: Sigs,
    further: Further,
    bounded: bool,
}

impl HiddenSpots {
    /// The page `number`: `shown` and `facts` of the run with every optional content shown,
    /// `printed` of the printed one, whose inks are in `book` already.
    fn page(
        &mut self,
        doc: &Document,
        number: u32,
        printed: &Outcome,
        book: &Book,
        (mut shown, facts): (Outcome, Facts),
        hook: Option<Equivalent>,
    ) {
        let printed: BTreeSet<&Name> = printed.inks.spots.iter().collect();
        let keep: Vec<bool> = (shown.inks.spots.iter())
            .map(|name| {
                let key = (InkKind::Spot, name.as_bytes().to_vec());
                !printed.contains(name) && !book.inks.contains_key(&key)
            })
            .collect();
        if !keep.contains(&true) {
            return;
        }
        for (first, keep) in shown.inks.first.iter_mut().zip(&keep) {
            if !keep {
                *first = None;
            }
        }
        (shown.inks.further).retain(|record| keep.get(record.spot).is_some_and(|keep| *keep));
        let defs = definitions(doc, number, &shown, &facts, hook, &mut self.sigs);
        let mut raw = Vec::new();
        let more = (self.further).page(doc, number, &shown, &defs, hook, &mut raw);
        self.bounded |= !raw.is_empty() || facts.bases_limited;
        let mut defs = defs.into_iter();
        for (name, keep) in shown.inks.spots.iter().zip(&keep) {
            let def = defs.next().flatten();
            if *keep {
                let acc = self.inks.entry(name.as_bytes().to_vec()).or_default();
                if let Some((key, data)) = def {
                    acc.define(key, data, number, &mut { usize::MAX });
                }
            }
        }
        for (spot, (key, data)) in more {
            let acc =
                (shown.inks.spots.get(spot)).and_then(|name| self.inks.get_mut(name.as_bytes()));
            if let Some(acc) = acc
                && !acc.define(key, data, number, &mut self.further.left.entries)
            {
                self.further.end(number);
                return;
            }
        }
    }

    /// A bound was met: some definition or equivalent may be missing.
    fn bounded(&self) -> bool {
        let limited = |sigs: &Sigs| sigs.limited || sigs.hook_limited;
        self.bounded
            || self.further.ended.is_some()
            || limited(&self.sigs)
            || limited(&self.further.sigs)
    }
}

/// The features with every optional content shown, grouped by the list.
#[derive(Default)]
struct Shown {
    list: Vec<ShownFeatures>,
    by: BTreeMap<Option<Vec<String>>, usize>,
}

impl Shown {
    fn page(&mut self, number: u32, features: Option<Vec<String>>) {
        let list = &mut self.list;
        let at = *self.by.entry(features).or_insert_with_key(|features| {
            list.push(ShownFeatures {
                pages: Pages::new(),
                features: features.clone(),
            });
            list.len() - 1
        });
        if let Some(entry) = list.get_mut(at) {
            push(&mut entry.pages, number);
        }
    }
}

/// The census features of a run as the data names them.
fn features(outcome: &Outcome) -> Vec<String> {
    let names = outcome.features.iter().map(|f| f.name().to_string());
    names.collect()
}

/// The `/PieceInfo` trees grouped by their record digest.
#[derive(Default)]
struct Pieces {
    list: Vec<crate::data::PieceInfoData>,
    by: BTreeMap<[u8; 32], usize>,
}

/// The pages' own output intents, equal sets grouped by the digest of their records.
struct OwnIntents {
    list: Vec<PageIntents>,
    by: BTreeMap<[u8; 32], usize>,
    /// The arrays read, by object: the entry each gave, `None` for no intent. A later page with
    /// the array joins it, and what the reading noted stays with the first page.
    arrays: BTreeMap<ObjId, Option<usize>>,
    profiles: crate::doc::Profiles,
    /// The bytes left for records, and what a refused set takes of them.
    left: usize,
    refused: usize,
    /// The first and the last page whose set the bytes did not hold.
    out: Option<[u32; 2]>,
    /// The first page with an intent whose profile is past the count of the call.
    over: Option<u32>,
    cancel: Cancel,
}

/// The digest of a set: SHA-256 of its `Debug` text, written as it is made.
fn set_digest(set: &[IntentData]) -> [u8; 32] {
    struct Sink(Sha256);
    impl std::fmt::Write for Sink {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            self.0.update(text);
            Ok(())
        }
    }
    let mut sink = Sink(Sha256::new());
    // The sink takes every write.
    let _ = std::fmt::Write::write_fmt(&mut sink, format_args!("{set:?}"));
    sink.0.finalize().into()
}

impl OwnIntents {
    fn new(ask: &PageIntentsAsk<'_>, cancel: &Cancel) -> OwnIntents {
        OwnIntents {
            list: Vec::new(),
            by: BTreeMap::new(),
            arrays: BTreeMap::new(),
            profiles: ask.profiles.clone(),
            left: ask.bytes,
            refused: ask.bytes.div_ceil(REFUSED_PART),
            out: None,
            over: None,
            cancel: cancel.clone(),
        }
    }

    /// The page's own `/OutputIntents` (not inheritable, ISO 32000-2 Table 31).
    fn page(&mut self, doc: &Document, page: &Page<'_>, number: u32, notes: &mut Vec<Raw>) {
        let array = match page.dict().get(b"OutputIntents") {
            None | Some(Object::Null) => return,
            // The object a chain of references ends in, so a page cannot name one array anew. What
            // cannot be followed is the model's to say.
            Some(Object::Ref(id)) => match Reader::new(doc).found(&Object::Ref(*id), "") {
                Some(Found::Value(value)) => value.id().or(Some(*id)),
                _ => Some(*id),
            },
            Some(_) => None,
        };
        if self.left == 0 {
            self.out = Some([self.out.map_or(number, |[first, _]| first), number]);
            return;
        }
        if let Some(entry) = array.and_then(|id| self.arrays.get(&id)) {
            if let Some(entry) = entry.and_then(|at| self.list.get_mut(at)) {
                push(&mut entry.pages, number);
            }
            return;
        }
        let entry = self.read(doc, page, number, notes);
        if let Some(id) = array {
            self.arrays.insert(id, entry);
        }
    }

    /// The entry of the page's set, read here.
    fn read(
        &mut self,
        doc: &Document,
        page: &Page<'_>,
        number: u32,
        notes: &mut Vec<Raw>,
    ) -> Option<usize> {
        let set = match doc.page_output_intents(page) {
            Ok(set) => set,
            Err(error) => {
                self.left = self.left.saturating_sub(self.refused);
                notes.push((
                    error.kind.code(),
                    format!(
                        "/OutputIntents of the page is refused ({}): read as absent, no output intents of its own",
                        error.message
                    ),
                ));
                return None;
            }
        };
        notes.extend(set.warnings.iter().map(|w| (w.code, w.text.clone())));
        let mut reader = Reader::new(doc);
        let read = crate::doc::intents(
            &mut reader,
            &set.value,
            &mut self.profiles,
            Some(&mut self.left),
            &self.cancel,
        );
        notes.append(&mut reader.notes);
        if read.cut {
            self.out = Some([number, number]);
            return None;
        }
        if read.list.is_empty() {
            return None;
        }
        if read.over > 0 {
            self.over.get_or_insert(number);
        }
        let list = &mut self.list;
        let at = *self.by.entry(set_digest(&read.list)).or_insert_with(|| {
            list.push(PageIntents {
                pages: Pages::new(),
                output_intents: read.list,
            });
            list.len() - 1
        });
        if let Some(entry) = self.list.get_mut(at) {
            push(&mut entry.pages, number);
        }
        Some(at)
    }

    /// The notes of the limits met.
    fn notes(&self) -> Vec<String> {
        let out = self.out.map(|[first, last]| {
            let pages = if first == last {
                format!("page {first}")
            } else {
                format!("pages {first}–{last}")
            };
            format!(
                "output intents of pages: the limit of their records in the call ({} MB) is reached; those of {pages} are not listed",
                PAGE_INTENT_BYTES >> 20
            )
        });
        let over = self.over.map(|first| {
            format!(
                "output intents of pages: more than {} profiles in the call with the document's; a further one is `profile: null`, first on page {first}",
                crate::doc::PROFILES
            )
        });
        out.into_iter().chain(over).collect()
    }
}

/// The profile objects of drawing read in a call: a failed read is `None`.
type Read = BTreeMap<ObjId, Option<ProfileData>>;

impl Book {
    fn page(&mut self, number: u32, data: PageData) {
        let key = format!("{data:?}");
        match self.index.get(&key) {
            Some(&at) => {
                if let Some(found) = self.pages.get_mut(at) {
                    push(&mut found.numbers, number);
                }
            }
            None => {
                self.index.insert(key, self.pages.len());
                let mut data = data;
                data.numbers = vec![[number, number]];
                self.pages.push(data);
            }
        }
    }

    /// Info of a page that was read — into the document lists; `defs` — definitions of first
    /// registrations in the order of `outcome.inks.spots`; `read` — the profiles of drawing read
    /// so far in the call.
    fn facts(
        &mut self,
        number: u32,
        outcome: &Outcome,
        facts: Facts,
        defs: Vec<Option<Def>>,
        read: &Read,
    ) {
        let mut defs = defs.into_iter();
        for name in &outcome.inks.spots {
            let bytes = name.as_bytes().to_vec();
            if self.registered_set.insert(bytes.clone()) {
                self.registered.push(bytes.clone());
            }
            let acc = self.inks.entry((InkKind::Spot, bytes)).or_default();
            mark(&mut acc.plates, number);
            if let Some(Some((key, data))) = defs.next() {
                acc.define(key, data, number, &mut { usize::MAX });
            }
        }
        if outcome.inks.all {
            let acc = self
                .inks
                .entry((InkKind::All, b"All".to_vec()))
                .or_default();
            mark(&mut acc.plates, number);
        }
        for name in &outcome.inks.dropped {
            let acc = self
                .inks
                .entry((InkKind::Spot, name.as_bytes().to_vec()))
                .or_default();
            mark(&mut acc.dropped, number);
        }
        for key in facts.painted {
            mark(&mut self.inks.entry(key).or_default().painted, number);
        }
        // The process inks of any other space.
        for (plane, name) in ifpdf_content::PROCESS_NAMES.iter().enumerate() {
            if facts.process & (1 << plane) != 0 {
                let key = (InkKind::Process, name.to_vec());
                mark(&mut self.inks.entry(key).or_default().painted, number);
            }
        }
        for (family, components, context) in facts.spaces {
            let entry = self.spaces.entry((family, components)).or_default();
            entry.0.insert(context);
            push(&mut entry.1, number);
        }
        for (id, components, context) in facts.profiles {
            let Some(Some(profile)) = read.get(&id) else {
                continue;
            };
            let entry = self
                .profiles
                .entry((profile.sha256.clone(), components))
                .or_insert_with(|| ProfileAcc {
                    id,
                    profile: profile.clone(),
                    contexts: BTreeSet::new(),
                    pages: Pages::new(),
                });
            entry.contexts.insert(context);
            push(&mut entry.pages, number);
        }
        for (key, contexts) in facts.fonts {
            let entry = self.fonts.entry(key).or_default();
            entry.0.extend(contexts);
            push(&mut entry.1, number);
        }
        for (id, image) in facts.images {
            let entry = match self.images.entry(id) {
                Entry::Vacant(new) => new.insert(ImageAcc {
                    roles: BTreeSet::new(),
                    fields: image.fields,
                    as_image: image.as_image,
                    contexts: BTreeSet::new(),
                    pages: Vec::new(),
                }),
                Entry::Occupied(known) => {
                    let known = known.into_mut();
                    if image.as_image && !known.as_image {
                        known.fields = image.fields;
                        known.as_image = true;
                    }
                    known
                }
            };
            entry.roles.extend(image.roles);
            entry.contexts.extend(image.contexts);
            push(&mut entry.pages, number);
        }
    }

    /// The further definitions of a page after its first registrations ([`Book::facts`]): the
    /// index in `spots` and the definition, in the order the page sets them.
    fn further(
        &mut self,
        number: u32,
        spots: &[Name],
        defs: Vec<(usize, Def)>,
        further: &mut Further,
    ) {
        for (spot, (key, data)) in defs {
            let Some(name) = spots.get(spot) else {
                continue;
            };
            let acc = self
                .inks
                .entry((InkKind::Spot, name.as_bytes().to_vec()))
                .or_default();
            if !acc.define(key, data, number, &mut further.left.entries) {
                further.end(number);
                return;
            }
        }
    }

    fn finish(self, unread: Pages, texts: &mut Texts) -> Lists {
        let order = order(&self.registered, self.inks.keys());
        let inks = self
            .inks
            .into_iter()
            .map(|((kind, name), acc)| InkData {
                order: order
                    .get(&(kind, name.clone()))
                    .copied()
                    .unwrap_or(u32::MAX),
                name: text::name(&name),
                kind,
                plates: acc.plates,
                painted: acc.painted,
                dropped: acc.dropped,
                definitions: acc.definitions.into_iter().map(|(_, data)| data).collect(),
                mixing: Vec::new(),
            })
            .collect();
        let color_spaces = self
            .spaces
            .into_iter()
            .map(|((family, components), (contexts, pages))| ColorSpaceData {
                family: family.to_string(),
                components,
                contexts: contexts.into_iter().collect(),
                pages,
            })
            .collect();
        let mut profiles: Vec<ProfileUseData> = self
            .profiles
            .into_iter()
            .map(|((_, components), acc)| ProfileUseData {
                object: Some(crate::read::object(acc.id)),
                profile: acc.profile,
                components,
                contexts: acc.contexts.into_iter().collect(),
                pages: acc.pages,
            })
            .collect();
        // Name first, as `fonts`: `null` first, then the bytes, then the count.
        profiles.sort_by(|a, b| {
            (&a.profile.description, &a.profile.sha256, a.components).cmp(&(
                &b.profile.description,
                &b.profile.sha256,
                b.components,
            ))
        });
        let mut fonts: Vec<(Option<(u32, u16)>, FontData)> = self
            .fonts
            .into_iter()
            .map(|(key, (contexts, pages))| {
                let mut name = |name: Option<Name>| texts.name(Kind::Font, name?.as_bytes());
                let (own, cmap, program) = (name(key.name), name(key.cmap), name(key.program));
                // Callers decide by these two, so a name of the standard's length is free.
                let mut kind = |name: Option<Name>| {
                    let name = name?;
                    match name.as_bytes().len() <= NOTE_NAME {
                        true => Some(text::name(name.as_bytes())),
                        false => texts.name(Kind::Font, name.as_bytes()),
                    }
                };
                let (subtype, descendant) = (kind(key.subtype), kind(key.descendant));
                let data = FontData {
                    object: key
                        .object
                        .map(|(num, generation)| format!("{num} {generation}")),
                    name: own,
                    subtype,
                    descendant,
                    cmap,
                    program,
                    embedded: key.embedded,
                    subset: key.subset,
                    substitute: key.substitute,
                    contexts: contexts.into_iter().collect(),
                    pages,
                };
                (key.object, data)
            })
            .collect();
        // By the spelled name, then the object number, then the rest (R6).
        fonts.sort_by(|(a_object, a), (b_object, b)| {
            let rest = |font: &FontData| (font.embedded, font.subset);
            (&a.name, a_object, &a.subtype, &a.descendant, &a.program)
                .cmp(&(&b.name, b_object, &b.subtype, &b.descendant, &b.program))
                .then_with(|| rest(a).cmp(&rest(b)))
                .then_with(|| (&a.substitute, &a.cmap).cmp(&(&b.substitute, &b.cmap)))
        });
        let fonts = fonts.into_iter().map(|(_, font)| font).collect();
        let images = self
            .images
            .into_iter()
            .map(|(id, acc)| ImageData {
                object: crate::read::object(id),
                roles: acc.roles.into_iter().collect(),
                width: acc.fields.width,
                height: acc.fields.height,
                bits: acc.fields.bits,
                space: acc.fields.space,
                image_mask: acc.fields.image_mask,
                contexts: acc.contexts.into_iter().collect(),
                pages: acc.pages,
            })
            .collect();
        Lists {
            pages: self.pages,
            unread,
            inks,
            color_spaces,
            profiles,
            fonts,
            images,
            page_output_intents: Vec::new(),
            piece_info: None,
            screening: None,
            layer_inks: None,
            forms: None,
            features_shown: None,
            ink_values: None,
        }
    }
}

/// Plate order of the document: `Cyan` 1, `Magenta` 2, `Yellow` 3, `Black` 4; spot inks by first
/// registration from 5; spot inks without a registration — by the bytes of the name; `All` — last.
///
fn order<'k>(
    registered: &[Vec<u8>],
    keys: impl Iterator<Item = &'k (InkKind, Vec<u8>)>,
) -> BTreeMap<(InkKind, Vec<u8>), u32> {
    let mut order = BTreeMap::new();
    for (name, number) in [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black"]
        .into_iter()
        .zip(1u32..)
    {
        order.insert((InkKind::Process, name.to_vec()), number);
    }
    let mut next = 5u32;
    for name in registered {
        order.insert((InkKind::Spot, name.clone()), next);
        next = next.saturating_add(1);
    }
    let mut all = false;
    for key in keys {
        match key.0 {
            InkKind::Spot if !order.contains_key(key) => {
                order.insert(key.clone(), next);
                next = next.saturating_add(1);
            }
            InkKind::All => all = true,
            _ => {}
        }
    }
    if all {
        order.insert((InkKind::All, b"All".to_vec()), next);
    }
    order
}

/// Definitions of first registrations of a page in the order of `outcome.inks.spots`.
fn definitions(
    doc: &Document,
    page: u32,
    outcome: &Outcome,
    facts: &Facts,
    hook: Option<Equivalent>,
    sigs: &mut Sigs,
) -> Vec<Option<Def>> {
    // Signatures of bases by name — once per page (a set by signature instead of pairwise
    // comparison).
    let mut bases: BTreeMap<&Name, BTreeSet<Vec<u8>>> = BTreeMap::new();
    for (name, list) in &facts.bases {
        let set = list
            .iter()
            .filter_map(|base| separation_sig(doc, base, false, sigs))
            .collect();
        bases.insert(name, set);
    }
    sigs.leave();
    let found = outcome
        .inks
        .first
        .iter()
        .enumerate()
        .map(|(index, first)| {
            first
                .as_ref()
                .and_then(|first| definition(doc, first, (page, index), facts, &bases, hook, sigs))
        })
        .collect();
    sigs.leave();
    found
}

/// Separation signature by value: the alternate and the function. `held` — see [`Sigs::pair`].
fn separation_sig(
    doc: &Document,
    space: &ColorSpace,
    held: bool,
    sigs: &mut Sigs,
) -> Option<Vec<u8>> {
    if !matches!(space, ColorSpace::Separation { .. }) {
        return None;
    }
    let (mut out, tint) = sigs.pair(doc, space, held)?;
    out.push(b' ');
    out.extend(tint);
    Some(out)
}

/// Definition of one first registration: source, alternate, function, equivalent, key.
fn definition(
    doc: &Document,
    first: &First,
    at: (u32, usize),
    facts: &Facts,
    bases: &BTreeMap<&Name, BTreeSet<Vec<u8>>>,
    hook: Option<Equivalent>,
    sigs: &mut Sigs,
) -> Option<Def> {
    let source = match &*first.space {
        ColorSpace::Separation { name, .. } => {
            let address = Arc::as_ptr(&first.space) as usize;
            let set = facts.set.contains_key(&address)
                || bases.get(name).is_some_and(|set| {
                    separation_sig(doc, &first.space, true, sigs)
                        .is_some_and(|sig| set.contains(&sig))
                });
            match set {
                true => DefSource::Separation,
                false => DefSource::Colorants,
            }
        }
        _ => DefSource::Devicen,
    };
    let own = format!("{} {}", at.0, at.1);
    let valued = valued(
        doc,
        (&*first.space, true),
        first.component,
        source,
        &own,
        sigs,
    )?;
    let data = describe(
        doc,
        &first.space,
        first.component,
        source,
        &valued,
        hook,
        sigs,
    )?;
    Some((valued.key, data))
}

/// The alternate, the tint transform and the count of names of a Separation or DeviceN.
fn parts(space: &ColorSpace) -> Option<(&ColorSpace, &Src, usize)> {
    match space {
        ColorSpace::Separation {
            alternate, tint, ..
        } => Some((alternate, tint, 1)),
        ColorSpace::DeviceN {
            names,
            alternate,
            tint,
            ..
        } => Some((alternate, tint, names.len())),
        _ => None,
    }
}

/// The value of a definition by its signatures.
struct Valued {
    /// The record key.
    key: Key,
    /// Number of components, component, alternate, function.
    value: Key,
    /// No unknown part of the signature is without an object or a place.
    certain: bool,
}

/// The value of the definition of the component `component` of `space`; `own`: the mark of the
/// registration or the record, unlike any other's; `held` — see [`Sigs::pair`].
fn valued(
    doc: &Document,
    (space, held): (&ColorSpace, bool),
    component: usize,
    source: DefSource,
    own: &str,
    sigs: &mut Sigs,
) -> Option<Valued> {
    let (_, _, names) = parts(space)?;
    // Value of a definition: number of components, component, alternate, function; the record key —
    // also the kind of the source. An unknown part of a signature (depth limit, budget, read error)
    // carries the object or the place, so equal values have one equivalent; only one with neither
    // is not remembered.
    sigs.unknown = false;
    sigs.direct = false;
    let mut hasher = Sha256::new();
    hasher.update(format!("{names} {component} "));
    let (alternate, tint) = sigs.pair(doc, space, held)?;
    sigs.given = sigs.given.saturating_add(alternate.len() + tint.len());
    hasher.update(alternate);
    hasher.update(b" ");
    hasher.update(tint);
    let value: Key = hasher.finalize().into();
    let certain = !sigs.direct;
    let mut hasher = Sha256::new();
    hasher.update(match source {
        DefSource::Devicen => &b"devicen "[..],
        _ => b"separation ",
    });
    hasher.update(value);
    // Unknown part of the signature of a value in a content stream (deeper than the limit, a value
    // without an object): the key is the registration's own (page, number), such definitions are not
    // merged.
    if sigs.direct {
        hasher.update(format!(" ?{own}"));
    }
    Some(Valued {
        key: hasher.finalize().into(),
        value,
        certain,
    })
}

/// The record of the definition `valued` of the component `component` of `space`, without pages.
fn describe(
    doc: &Document,
    space: &ColorSpace,
    component: usize,
    source: DefSource,
    valued: &Valued,
    hook: Option<Equivalent>,
    sigs: &mut Sigs,
) -> Option<InkDefData> {
    let (alternate, tint, _) = parts(space)?;
    let equivalent = hook
        .and_then(|hook| sigs.equivalent(doc, hook, space, component, valued.value, valued.certain))
        .map(|values| values.map(|value| (value * 10_000.0).round() / 10_000.0));
    Some(InkDefData {
        source,
        alternate: alternate.family().to_string(),
        components: u32::try_from(alternate.components()).unwrap_or(u32::MAX),
        function: function_type(doc, tint),
        equivalent,
        pages: Vec::new(),
    })
}

/// The state of the further ink definitions of a call.
struct Further {
    /// The signatures, with budgets of their own: no first registration loses its signature or its
    /// equivalent to a further one. The decompression budget is also that of the `/Colorants`
    /// entries read here.
    sigs: Sigs,
    /// What is left of the records and the entries, and the signature bytes past which no record
    /// is read.
    left: FurtherBounds,
    /// The page where a bound of the call was met: nothing is read after it.
    ended: Option<u32>,
    /// The notes of pages and their inks so far, those past [`FURTHER_NOTES`] included.
    noted: usize,
    /// The cancel flag of the call.
    cancel: Cancel,
}

/// The definitions of one ink on a page: the keys, the first registration's among them, and
/// whether one more than [`PAGE_DEFINITIONS`] was met.
type Met = (BTreeSet<Key>, bool);

impl Further {
    fn new(bounds: FurtherBounds, signatures: usize, cancel: &Cancel) -> Further {
        Further {
            sigs: Sigs::new(signatures),
            left: bounds,
            ended: None,
            noted: 0,
            cancel: cancel.clone(),
        }
    }

    fn end(&mut self, number: u32) {
        self.ended.get_or_insert(number);
    }

    /// The note of the bounds of the call.
    fn note(&self, count: usize) -> Option<String> {
        self.ended.map(|number| {
            format!(
                "ink definitions: the limit per call of spaces read beyond the first registrations ({FURTHER_RECORDS}), of their signatures ({} MB) or of the entries they add ({FURTHER_ENTRIES}) was met on page {number}; from there to page {count} further definitions are not listed, first registrations are",
                FURTHER_SIGNATURES >> 20
            )
        })
    }

    /// A note of a page or of one of its inks; past [`FURTHER_NOTES`] it is only counted.
    fn say(&mut self, notes: &mut Vec<(&'static str, String)>, text: impl FnOnce() -> String) {
        if self.noted < FURTHER_NOTES {
            notes.push((LIMIT, text()));
        }
        self.noted = self.noted.saturating_add(1);
    }

    /// The note of the notes that [`Further::say`] only counted.
    fn unsaid(&self) -> Option<String> {
        let more = self.noted.saturating_sub(FURTHER_NOTES);
        (more > 0).then(|| {
            format!(
                "ink definitions: {more} more notes of pages and inks past their bounds are not shown; their further definitions are not listed either"
            )
        })
    }

    /// The further definitions of the page `number` in the order the page sets them, with the
    /// index of the ink in `outcome.inks.spots`: each once, none equal to one of `defs`, the
    /// definitions of the first registrations.
    fn page(
        &mut self,
        doc: &Document,
        number: u32,
        outcome: &Outcome,
        defs: &[Option<Def>],
        hook: Option<Equivalent>,
        notes: &mut Vec<(&'static str, String)>,
    ) -> Vec<(usize, Def)> {
        let mut found = Vec::new();
        if self.ended.is_some() {
            return found;
        }
        let inks = &outcome.inks;
        if inks.further_cut {
            self.say(notes, || {
                format!(
                    "ink definitions: the page sets more spaces than the ink definitions are read from ({} MB of records, 256 spaces written in inline images, or {} steps to compare them); the further ones are not listed",
                    FURTHER_BYTES >> 20,
                    ifpdf_content::INLINE_STEPS
                )
            });
        }
        self.sigs.leave();
        let mut met: BTreeMap<usize, Met> = BTreeMap::new();
        // The `/Colorants` entries of one DeviceN are read together, at its first record.
        let mut entries: BTreeMap<usize, Arc<ColorSpace>> = BTreeMap::new();
        let mut group = 0;
        for (index, record) in inks.further.iter().enumerate() {
            if index % FURTHER_POLL == 0 && self.cancel.is_cancelled() {
                break;
            }
            let spot = record.spot;
            let (keys, full) = met.entry(spot).or_insert_with(|| {
                let first = defs.get(spot).and_then(Option::as_ref);
                (first.map(|(key, _)| *key).into_iter().collect(), false)
            });
            if *full {
                continue;
            }
            let sum = self.sigs.written.saturating_add(self.sigs.given);
            let Some(left) = self
                .left
                .records
                .checked_sub(1)
                .filter(|_| sum <= self.left.signatures)
            else {
                self.end(number);
                break;
            };
            self.left.records = left;
            let entry;
            // An entry of `/Colorants` is dropped here: its address is no space's for long.
            let held = record.component.is_some();
            let (space, component, source) = match record.component {
                Some(component) => (
                    &*record.space,
                    component,
                    match &*record.space {
                        ColorSpace::Separation { .. } => DefSource::Separation,
                        _ => DefSource::Devicen,
                    },
                ),
                None => {
                    if index >= group {
                        let list = inks.further.get(index..).unwrap_or_default();
                        let list: Vec<&Name> = list
                            .iter()
                            .take_while(|next| {
                                next.component.is_none() && Arc::ptr_eq(&next.space, &record.space)
                            })
                            .filter_map(|next| inks.spots.get(next.spot))
                            .collect();
                        group = index + list.len();
                        let read = ifpdf_content::colorant_entries(
                            doc,
                            &record.space,
                            &list,
                            &mut self.sigs.work,
                        );
                        self.sigs.limited |= self.sigs.work.left() == 0;
                        entries = (index..)
                            .zip(read)
                            .filter_map(|(at, entry)| Some((at, entry?)))
                            .collect();
                    }
                    let Some(read) = entries.remove(&index) else {
                        continue;
                    };
                    entry = read;
                    (&*entry, 0, DefSource::Colorants)
                }
            };
            let own = format!("{number} further {index}");
            let Some(valued) = valued(doc, (space, held), component, source, &own, &mut self.sigs)
            else {
                continue;
            };
            if keys.contains(&valued.key) {
                continue;
            }
            if keys.len() >= PAGE_DEFINITIONS {
                *full = true;
                let name = inks.spots.get(spot).map(Name::as_bytes).unwrap_or_default();
                self.say(notes, || {
                    format!(
                        "ink definitions: {} has more than {PAGE_DEFINITIONS} distinct definitions on the page; the further ones are not listed",
                        note_name(name)
                    )
                });
                continue;
            }
            keys.insert(valued.key);
            let sigs = &mut self.sigs;
            if let Some(data) = describe(doc, space, component, source, &valued, hook, sigs) {
                found.push((spot, (valued.key, data)));
            }
        }
        self.sigs.leave();
        found
    }
}

/// A name for a note: past [`NOTE_NAME`] bytes it is cut between two characters and ends with an
/// ellipsis. What is past the cut is not spelled.
pub(crate) fn note_name(name: &[u8]) -> String {
    let long = name.len() > NOTE_NAME;
    let mut name = name.get(..=NOTE_NAME).unwrap_or(name);
    if long
        && let Err(error) = std::str::from_utf8(name)
        && error.error_len().is_none()
    {
        // The cut is inside a character.
        name = name.get(..error.valid_up_to()).unwrap_or(name);
    }
    let mut text = text::name(name);
    if long || text.len() > NOTE_NAME {
        let end = (0..=NOTE_NAME)
            .rev()
            .find(|&end| text.is_char_boundary(end))
            .unwrap_or(0);
        text.truncate(end);
        text.push('…');
    }
    text
}

/// `/FunctionType` of a tint transform: 0, 2, 3, 4; otherwise `None`.
fn function_type(doc: &Document, tint: &Src) -> Option<u32> {
    let kind = match tint {
        Src::Inline(object) => object.as_dict()?.get(b"FunctionType")?.as_int()?,
        Src::Value(value) => {
            let value = match value.object() {
                Some(Object::Ref(id)) => doc.value(*id).ok()??,
                _ => value.clone(),
            };
            value.dict()?.get(b"FunctionType")?.as_int()?
        }
    };
    matches!(kind, 0 | 2 | 3 | 4).then_some(kind as u32)
}

/// Depth of the canonical record inside a value and depth of nested references (as `sig` in
/// `census.py`).
const SIG_DEPTH: usize = 12;

/// Common decompression budget of streams for all signatures of a call (the 'many streams' bomb).
const SIG_DECODED: usize = 256 << 20;

/// Common budget of bytes of the canonical record for all signatures of a call.
pub(crate) const SIG_BYTES: usize = 64 << 20;

/// Common decompression budget of the equivalent hook for the whole collection.
const EQUIVALENT_DECODED: usize = 256 << 20;

/// Signature of a reference closed in a cycle.
const SIG_CYCLE: &[u8] = b"@";

/// Signature of an unknown part (beyond the depth or the budget, a read error) of the object `id`:
/// own for each object, so that different objects do not coincide.
fn unknown_sig(id: ObjId) -> Vec<u8> {
    format!("?{} {}", id.num, id.r#gen).into_bytes()
}

/// Canonical record of values by value: dictionaries — by keys, streams — the dictionary without
/// the encoding keys and the SHA-256 of the decompressed data; a reference — the SHA-256 of the
/// object's record (fixed size: a DAG of references does not inflate the record), records of
/// objects — in the call cache. Decompression and the record — in the common budgets of the call,
/// beyond them — `?`.
pub struct Sigs {
    /// Signature of an object and the flag of an unknown part in it.
    objects: BTreeMap<ObjId, (Vec<u8>, bool)>,
    /// The signature since the last reset has an unknown part.
    pub(crate) unknown: bool,
    /// The unknown part is in a value of a content stream, outside references: a reference has its
    /// object and a value written directly its place to tell it apart, this one has nothing, so the
    /// definition key is the registration's own.
    pub(crate) direct: bool,
    /// Signature limit: the record or decompression budget ran out, the depth exceeds `SIG_DEPTH`
    /// (note `info.limit`).
    pub(crate) limited: bool,
    /// References in progress (the nesting depth of references).
    active: usize,
    /// Bytes of the records of objects and places in total, and the bound past which none is made.
    written: usize,
    bound: usize,
    /// Bytes of the signatures given to definition values.
    given: usize,
    /// Signatures of values written directly by the place, as `objects`. The document is
    /// borrowed for the call, so a place has one value.
    places: BTreeMap<(ObjId, Vec<Step>), (Vec<u8>, bool)>,
    /// The two signatures of a space and their flags `unknown` and `direct`, by its address: only
    /// spaces the records of the page's `Outcome` hold, for as long as it holds them.
    spaces: BTreeMap<usize, SpaceSigs>,
    work: ifpdf_model::filter::Work,
    /// Answers of the equivalent hook by definition value (components, alternate, function).
    equivalents: BTreeMap<Key, Option<[f64; 4]>>,
    /// Decompression budget of the hook for the whole collection.
    hook_work: ifpdf_model::filter::Work,
    /// The hook budget ran out: further equivalents and `/DotGain` samples — `None`.
    pub(crate) hook_limited: bool,
}

impl Default for Sigs {
    fn default() -> Self {
        Self {
            objects: BTreeMap::new(),
            unknown: false,
            direct: false,
            limited: false,
            active: 0,
            written: 0,
            bound: SIG_BYTES,
            given: 0,
            places: BTreeMap::new(),
            spaces: BTreeMap::new(),
            work: ifpdf_model::filter::Work::new(SIG_DECODED),
            equivalents: BTreeMap::new(),
            hook_work: ifpdf_model::filter::Work::new(EQUIVALENT_DECODED),
            hook_limited: false,
        }
    }
}

/// The signatures of the alternate and the function of a space, and the flags `unknown` and
/// `direct` they raise.
type SpaceSigs = (Vec<u8>, Vec<u8>, bool, bool);

/// Signature of a value written directly by its record: both forms, in an object and in a content
/// stream, give one, and none is equal to that of an object.
fn direct_sig(out: Vec<u8>) -> Vec<u8> {
    let mut sig = b"=".to_vec();
    sig.extend(digest(out));
    sig
}

/// The mark of a place, as [`unknown_sig`] of an object: the holder and the digest of the path.
fn place_sig(value: &Value) -> Vec<u8> {
    let mut hasher = Sha256::new();
    for step in value.path() {
        match step {
            Step::Key(key) => {
                let name = key.name().as_bytes();
                hasher.update(b"/");
                hasher.update(name.len().to_le_bytes());
                hasher.update(name);
            }
            Step::Index(index) => {
                hasher.update(b"[");
                hasher.update(index.to_le_bytes());
            }
        }
    }
    let mut sig = unknown_sig(value.holder());
    sig.push(b' ');
    sig.extend(hasher.finalize());
    sig
}

/// Signature of an object by its record: SHA-256, 32 bytes.
fn digest(out: Vec<u8>) -> Vec<u8> {
    Sha256::digest(&out).to_vec()
}

impl Sigs {
    fn new(bound: usize) -> Sigs {
        Sigs {
            bound,
            ..Sigs::default()
        }
    }

    /// The decompression budget of the hooks for the whole collection (the `/DotGain`
    /// samples share it with the equivalents).
    pub(crate) fn hook_work(&mut self) -> &mut ifpdf_model::filter::Work {
        &mut self.hook_work
    }

    /// Equivalent through the hook: one call per definition value, a common budget; when the budget
    /// runs out — `None` without a cache entry and a limit mark. A value that nothing tells apart
    /// (`certain` false) — bypasses the cache.
    fn equivalent(
        &mut self,
        doc: &Document,
        hook: Equivalent,
        space: &ColorSpace,
        component: usize,
        key: Key,
        certain: bool,
    ) -> Option<[f64; 4]> {
        if certain && let Some(known) = self.equivalents.get(&key) {
            return *known;
        }
        if self.hook_work.left() == 0 {
            self.hook_limited = true;
            return None;
        }
        let found = hook(doc, space, component, &mut self.hook_work);
        if found.is_none() && self.hook_work.left() == 0 {
            self.hook_limited = true;
            return None;
        }
        if certain {
            self.equivalents.insert(key, found);
        }
        found
    }

    /// Alternate colour space: the family, the components and the value of the file.
    fn space(&mut self, doc: &Document, space: &ColorSpace) -> Vec<u8> {
        let mut out = format!("{} {} ", space.family(), space.components()).into_bytes();
        match space {
            ColorSpace::CalGray(src)
            | ColorSpace::CalRGB(src)
            | ColorSpace::CalCMYK(src)
            | ColorSpace::Lab(src) => out.extend(self.src(doc, src)),
            ColorSpace::IccBased { profile, .. } => out.extend(self.src(doc, profile)),
            _ => {}
        }
        out
    }

    fn src(&mut self, doc: &Document, src: &Src) -> Vec<u8> {
        match src {
            Src::Inline(object) => {
                let mut out = Vec::new();
                self.object(doc, object, 0, &mut out);
                #[cfg(test)]
                crate::texts::count::add(crate::texts::count::Kind::Signed, out.len());
                direct_sig(out)
            }
            Src::Value(value) => match value.id() {
                Some(id) => self.reference(doc, id),
                None => self.place(doc, value),
            },
        }
    }

    /// The signature of a value written directly in an object: once for its place. An unknown part
    /// of its own ends the record with the place, and past the budget the place is all there is.
    fn place(&mut self, doc: &Document, value: &Value) -> Vec<u8> {
        let place = (value.holder(), value.path().to_vec());
        if let Some((known, uncertain)) = self.places.get(&place) {
            self.unknown |= *uncertain;
            return known.clone();
        }
        let (sig, uncertain) = if self.written > self.bound {
            self.limited = true;
            (place_sig(value), true)
        } else {
            let outer = (self.unknown, self.direct);
            (self.unknown, self.direct) = (false, false);
            let mut out = Vec::new();
            self.value(doc, value, 0, &mut out);
            if self.direct {
                out.extend(place_sig(value));
            }
            let uncertain = self.unknown;
            (self.unknown, self.direct) = outer;
            self.written = self.written.saturating_add(out.len());
            #[cfg(test)]
            crate::texts::count::add(crate::texts::count::Kind::Signed, out.len());
            (direct_sig(out), uncertain)
        };
        self.unknown |= uncertain;
        self.places.insert(place, (sig.clone(), uncertain));
        sig
    }

    /// The signatures of the alternate and the function of `space`; `held`: a record of the page's
    /// `Outcome` holds it, so its address is its own until [`Sigs::leave`].
    fn pair(
        &mut self,
        doc: &Document,
        space: &ColorSpace,
        held: bool,
    ) -> Option<(Vec<u8>, Vec<u8>)> {
        let (alternate, tint, _) = parts(space)?;
        let address = std::ptr::from_ref(space) as usize;
        if held && let Some((alternate, tint, unknown, direct)) = self.spaces.get(&address) {
            self.unknown |= *unknown;
            self.direct |= *direct;
            return Some((alternate.clone(), tint.clone()));
        }
        let outer = (self.unknown, self.direct);
        (self.unknown, self.direct) = (false, false);
        let (alternate, tint) = (self.space(doc, alternate), self.src(doc, tint));
        let (unknown, direct) = (self.unknown, self.direct);
        (self.unknown, self.direct) = (outer.0 || unknown, outer.1 || direct);
        if held {
            let known = (alternate.clone(), tint.clone(), unknown, direct);
            self.spaces.insert(address, known);
        }
        Some((alternate, tint))
    }

    /// The `Outcome` of a page is left: an address is no longer a space.
    fn leave(&mut self) {
        self.spaces.clear();
    }

    fn reference(&mut self, doc: &Document, id: ObjId) -> Vec<u8> {
        if let Some((known, uncertain)) = self.objects.get(&id) {
            self.unknown |= *uncertain;
            return known.clone();
        }
        if self.active >= SIG_DEPTH || self.written > self.bound {
            self.limited = true;
            self.unknown = true;
            return unknown_sig(id);
        }
        // A mark for the time of the record: a reference cycle gives it, not endless recursion.
        self.objects.insert(id, (SIG_CYCLE.to_vec(), false));
        self.active += 1;
        let outer = std::mem::replace(&mut self.unknown, false);
        let mut out = Vec::new();
        match doc.value(id) {
            Ok(Some(value)) => self.value(doc, &value, 0, &mut out),
            Ok(None) => out.extend(b"null"),
            Err(_) => self.unknown = true,
        }
        self.active -= 1;
        // Unknown part — the signature is the object's own.
        let uncertain = self.unknown;
        if uncertain {
            out.extend(unknown_sig(id));
        }
        self.unknown = outer || uncertain;
        self.written = self.written.saturating_add(out.len());
        #[cfg(test)]
        crate::texts::count::add(crate::texts::count::Kind::Signed, out.len());
        let sig = digest(out);
        self.objects.insert(id, (sig.clone(), uncertain));
        sig
    }

    fn value(&mut self, doc: &Document, value: &Value, depth: usize, out: &mut Vec<u8>) {
        if let Some(stream) = value.stream() {
            out.extend(b"stream");
            self.dict(doc, &stream.dict, depth, out);
            let mut hasher = Sha256::new();
            let budget = self.work.left();
            match doc.decode(stream, budget, &mut self.work, |chunk| hasher.update(chunk)) {
                Ok(decoded) => {
                    let hash: Key = hasher.finalize().into();
                    out.push(b'#');
                    out.extend(hash);
                    // Decompression with a warning — the data may be incomplete.
                    self.unknown |= !decoded.warnings.is_empty();
                }
                Err(error) => {
                    out.extend(b"#?");
                    self.unknown = true;
                    self.limited |= error.kind == ErrorKind::Limit || self.work.left() == 0;
                }
            }
            return;
        }
        match value.object() {
            Some(object) => self.object(doc, object, depth, out),
            None => {
                out.extend(b"?");
                self.unknown = true;
                self.direct |= self.active == 0;
            }
        }
    }

    fn dict(&mut self, doc: &Document, dict: &ifpdf_model::Dict, depth: usize, out: &mut Vec<u8>) {
        let mut pairs: Vec<_> = dict
            .iter()
            .filter(|(key, _)| {
                !matches!(
                    key.as_bytes(),
                    b"Length" | b"Filter" | b"DecodeParms" | b"DL"
                )
            })
            .collect();
        pairs.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        out.extend(b"<<");
        for (key, value) in pairs {
            out.push(b'/');
            out.extend(key.as_bytes());
            out.push(b' ');
            self.object(doc, value, depth + 1, out);
            out.push(b' ');
        }
        out.extend(b">>");
    }

    fn object(&mut self, doc: &Document, object: &Object, depth: usize, out: &mut Vec<u8>) {
        if depth > SIG_DEPTH {
            out.extend(b"?");
            self.unknown = true;
            self.direct |= self.active == 0;
            self.limited = true;
            return;
        }
        match object {
            Object::Null => out.extend(b"null"),
            Object::Bool(value) => out.extend(if *value { &b"true"[..] } else { b"false" }),
            Object::Int(value) => out.extend(value.to_string().into_bytes()),
            Object::Real(value) => {
                let rounded = (value.value() * 10_000.0).round() / 10_000.0;
                match rounded.fract() == 0.0 && rounded.abs() < 1e15 {
                    true => out.extend((rounded as i64).to_string().into_bytes()),
                    false => out.extend(rounded.to_string().into_bytes()),
                }
            }
            Object::Str(bytes) => {
                out.push(b'(');
                out.extend(bytes.len().to_string().into_bytes());
                out.push(b':');
                out.extend(bytes);
                out.push(b')');
            }
            Object::Name(name) => name_sig(name, out),
            Object::Array(items) => {
                out.push(b'[');
                for item in items {
                    self.object(doc, item, depth + 1, out);
                    out.push(b' ');
                }
                out.push(b']');
            }
            Object::Dict(dict) => self.dict(doc, dict, depth, out),
            Object::Ref(id) => {
                out.push(b'&');
                let sig = self.reference(doc, *id);
                out.extend(sig);
            }
        }
    }
}

fn name_sig(name: &Name, out: &mut Vec<u8>) {
    out.push(b'/');
    out.extend(name.as_bytes().len().to_string().into_bytes());
    out.push(b':');
    out.extend(name.as_bytes());
}

fn empty() -> PageData {
    PageData {
        numbers: Vec::new(),
        size: None,
        rotate: None,
        user_unit: None,
        boxes: None,
        declared: None,
        declared_boxes: None,
        annotations: None,
        transparency: None,
        overprint: None,
        features: None,
        error: None,
    }
}

/// Page error: a record and a note with the same code.
fn fail(data: &mut PageData, error: &Error, notes: &mut Vec<(&'static str, String)>) {
    data.error = Some(PageError {
        code: error.code().to_string(),
        text: error.to_string(),
    });
    notes.push((error.code(), error.to_string()));
}

const KINDS: [(BoxKind, BoxName); 5] = [
    (BoxKind::Media, BoxName::MediaBox),
    (BoxKind::Crop, BoxName::CropBox),
    (BoxKind::Bleed, BoxName::BleedBox),
    (BoxKind::Trim, BoxName::TrimBox),
    (BoxKind::Art, BoxName::ArtBox),
];

/// Boxes, given and given as in the file (R8); model warnings — in `warnings`.
///
fn boxes(
    page: &Page<'_>,
    notes: &mut Vec<(&'static str, String)>,
) -> Result<(Boxes, Vec<BoxName>, DeclaredBoxes), Error> {
    let mut rects = [[0.0; 4]; 5];
    let mut own_rects = [None; 5];
    let mut declared = Vec::new();
    for ((slot, own_slot), (kind, name)) in rects.iter_mut().zip(&mut own_rects).zip(KINDS) {
        let read = page.effective(kind)?;
        notes.extend(read.warnings.iter().map(|w| (w.code, w.text.clone())));
        let rect = read.value;
        *slot = [rect.left, rect.bottom, rect.right, rect.top];
        let own = page.declared(kind)?;
        notes.extend(own.warnings.iter().map(|w| (w.code, w.text.clone())));
        if let Some(corners) = own.value {
            declared.push(name);
            let rect = corners.normalized();
            *own_slot = Some([rect.left, rect.bottom, rect.right, rect.top]);
        }
    }
    let [media, crop, bleed, trim, art] = rects;
    let [_, own_crop, own_bleed, own_trim, own_art] = own_rects;
    Ok((
        Boxes {
            media,
            crop,
            bleed,
            trim,
            art,
        },
        declared,
        DeclaredBoxes {
            crop: own_crop,
            bleed: own_bleed,
            trim: own_trim,
            art: own_art,
        },
    ))
}

/// The lengths of the page's `/Annots` and `/Contents` arrays that are objects of their own: pages
/// may share one, and the count of a run has only what the page object holds. Not an array or not
/// readable: 0, the read that follows tells it.
fn shared_items(doc: &Document, page: &Page<'_>) -> u64 {
    [&b"Annots"[..], b"Contents"]
        .into_iter()
        .filter_map(|key| match page.dict().get(key)? {
            Object::Ref(id) => doc.follow(*id).ok(),
            _ => None,
        })
        .filter_map(|chain| match chain {
            Chain::End(end) => doc.value(end).ok()?,
            Chain::Loop(_) => None,
        })
        .map(|value| match value.object() {
            Some(Object::Array(items)) => items.len() as u64,
            _ => 0,
        })
        .fold(0, u64::saturating_add)
}

/// Reading a page: the record, the census info; an error — in `error`, what was read stays.
fn read<'a>(
    doc: &'a Document,
    interpreter: &Interpreter<'_>,
    second: Seconds<'_>,
    number: usize,
    notes: &mut Vec<(&'static str, String)>,
    spent: &mut Work,
    carry: &mut Carry<'a>,
) -> (PageData, Option<(Outcome, Facts)>) {
    let mut data = empty();
    let page = match doc.page(number) {
        Some(Ok(page)) => page,
        Some(Err(error)) => {
            fail(&mut data, &error, notes);
            return (data, None);
        }
        // A number from `1..=page_count()`: the page always exists, but an empty record without
        // `error` must not happen.
        None => {
            let error = Error::new(
                ErrorKind::Malformed,
                format!("page {number} is not in the page tree"),
            );
            fail(&mut data, &error, notes);
            return (data, None);
        }
    };
    let page_number = u32::try_from(number).unwrap_or(u32::MAX);
    // The page's own `/PieceInfo` (not inheritable, ISO 32000-2 Table 31): read before anything
    // that may fail the page, as only a page in `unread` is not read.
    //
    if let Some(pieces) = carry.pieces.as_mut()
        && let Some(found) = page.dict().get(b"PieceInfo")
    {
        let built = crate::tree::object(doc, &mut carry.budget, found, "page /PieceInfo", notes);
        if built.tree != crate::tree::Tree::Null {
            let at = *pieces.by.entry(built.digest).or_insert_with(|| {
                pieces.list.push(crate::data::PieceInfoData {
                    pages: Pages::new(),
                    tree: built.tree,
                });
                pieces.list.len() - 1
            });
            if let Some(entry) = pieces.list.get_mut(at) {
                push(&mut entry.pages, page_number);
            }
        }
    }
    // The page's own output intents: read here for the same reason.
    if let Some(own) = carry.own_intents.as_mut() {
        own.page(doc, &page, page_number, notes);
    }
    data.rotate = Some(page.rotate());
    data.user_unit = Some(page.user_unit());
    let (boxes, declared, declared_boxes) = match boxes(&page, notes) {
        Ok(found) => found,
        Err(error) => {
            fail(&mut data, &error, notes);
            return (data, None);
        }
    };
    let crop = boxes.crop;
    let unit = page.user_unit();
    let (mut width, mut height) = ((crop[2] - crop[0]) * unit, (crop[3] - crop[1]) * unit);
    if matches!(page.rotate(), 90 | 270) {
        std::mem::swap(&mut width, &mut height);
    }
    if width.is_finite() && height.is_finite() {
        data.size = Some([width, height]);
    } else {
        notes.push((
            VALUE,
            "page size (CropBox × /UserUnit) is not finite".to_string(),
        ));
    }
    data.boxes = Some(boxes);
    data.declared = Some(declared);
    data.declared_boxes = Some(declared_boxes);
    // Read below and by each run of the page, whichever pages they serve.
    spent.items = spent.items.saturating_add(shared_items(doc, &page));
    // The page run's own read: an entry without a usable `/Subtype` stays in the list, marked, and
    // does not fail the page in the default reading. The counts are of the file: a choice that
    // passes broken comments passes them here too, any other reads as a print.
    //
    let read = match interpreter.options().annotations {
        choice if choice.passes_broken() => page.annotations_chosen(choice),
        _ => page.annotations_omitted(),
    };
    let annotations = match read {
        Ok((read, _)) => {
            notes.extend(read.warnings.iter().map(|w| (w.code, w.text.clone())));
            read.value
        }
        Err(error) => {
            fail(&mut data, &error, notes);
            return (data, None);
        }
    };
    let mut counts: BTreeMap<&Name, AnnotationCount> = BTreeMap::new();
    for annotation in &annotations {
        // No annotation of any subtype: noted, printed or not, where the run notes a printed
        // one. The empty name `/` is a legal subtype (ISO 32000-2 §7.3.5).
        if let Some(note) = annotation.subtype_note() {
            notes.push((note.code, note.text.to_string()));
            continue;
        }
        let entry = counts
            .entry(&annotation.subtype)
            .or_insert(AnnotationCount {
                count: 0,
                printed: 0,
            });
        entry.count = entry.count.saturating_add(1);
        // A widget with no field, marked under the gs reading, gs draws nothing of: counted, not
        // printed. The run notes it.
        if annotation.printed() && !annotation.no_field() {
            entry.printed = entry.printed.saturating_add(1);
        }
    }
    // Paid before the page starts: a failed page keeps them.
    let counts = counts.into_iter().filter_map(|(subtype, count)| {
        Some((carry.texts.name(Kind::Subtype, subtype.as_bytes())?, count))
    });
    data.annotations = Some(counts.collect());
    carry.texts.start_page();
    let mut census = Census::new(Reader::new(doc));
    census.texts = Some(std::mem::replace(&mut carry.texts, Texts::new(0)));
    census.listed = std::mem::take(&mut carry.images);
    if let Some(mut screen) = carry.screen.take() {
        screen.start_page(page_number, crop);
        screen.budget = std::mem::take(&mut carry.budget);
        census.screen = Some(screen);
    }
    if let Some(mut layered) = carry.layered.take() {
        layered.start_page(page_number);
        census.layered = Some(layered);
    }
    if let Some(mut forms) = carry.forms.take() {
        forms.start_page(page_number);
        census.forms = Some(forms);
    }
    if let Some(mut values) = carry.values.take() {
        values.start_page(page_number);
        census.values = Some(values);
    }
    census.intent = carry.intent.take();
    let (result, work) = interpreter.census_measured(&page, &mut census);
    *spent = spent.plus(Work::of(&work));
    carry.intent = census.intent.take();
    if let Some(mut screen) = census.screen.take() {
        match &result {
            Ok(_) => screen.end_page(&mut census.reader),
            Err(_) => screen.drop_page(),
        }
        carry.budget = std::mem::take(&mut screen.budget);
        carry.screen = Some(screen);
    }
    if let Some(texts) = census.texts.take() {
        carry.texts = texts;
    }
    carry.images = std::mem::take(&mut census.listed);
    let mut layer_note = None;
    let mut forms_notes = Vec::new();
    let mut features_note = None;
    let hidden = matches!(&result, Ok(outcome) if outcome.hidden_oc);
    let mut layered = census.layered.take();
    let mut forms = census.forms.take();
    let mut values = census.values.take();
    let mut values_note = None;
    // Optional content hid something: the layer inks of the page, with `forms_hidden` its forms,
    // and with `features_shown` the features beside the printed ones come from the run with every
    // optional content shown, and nothing else of that run is kept.
    //
    let layers_shown = hidden && layered.is_some() && second.layers;
    let mut forms_shown = hidden && forms.is_some() && second.forms;
    let features_asked = hidden && carry.shown.is_some() && second.features;
    let mut features_shown = features_asked;
    let values_asked = hidden && values.is_some() && second.values;
    let mut values_shown = values_asked;
    // Without `layer_inks` these runs are summed apart and checked against the ceiling.
    if (forms_shown || features_shown || values_shown)
        && !second.layers
        && let Some((what, sum, limit)) = carry.hidden.spent.over(second.ceiling)
    {
        if !carry.hidden.said {
            carry.hidden.said = true;
            let count = doc.page_count();
            if forms_shown {
                forms_notes.push((
                    LIMIT,
                    format!(
                        "forms: the runs with every optional content shown passed the call work limit: {what} is {sum}, more than {limit}; forms that optional content hides on pages {page_number}–{count} are not listed"
                    ),
                ));
            }
            if features_shown {
                features_note = Some((
                    LIMIT,
                    format!(
                        "features: the runs with every optional content shown passed the call work limit: {what} is {sum}, more than {limit}; the features with every optional content shown on pages {page_number}–{count} are not given"
                    ),
                ));
            }
            if values_shown {
                values_note = Some((
                    LIMIT,
                    format!(
                        "ink values: the runs with every optional content shown passed the call work limit: {what} is {sum}, more than {limit}; what optional content hides on pages {page_number}–{count} is not read"
                    ),
                ));
            }
        }
        forms_shown = false;
        features_shown = false;
        values_shown = false;
    }
    let mut full = None;
    match second.all {
        Some(all_shown) if layers_shown || forms_shown || features_shown || values_shown => {
            let mut all = Census::new(Reader::new(doc));
            if layers_shown && let Some(mut lent) = layered.take() {
                lent.drop_page();
                all.layered = Some(lent);
            }
            if values_shown && let Some(mut lent) = values.take() {
                lent.start_shown();
                all.values = Some(lent);
            }
            if all.layered.is_some() || all.values.is_some() {
                // The layer inks take the rule of the other lists.
                all.intent = carry.intent.take();
            }
            if forms_shown && let Some(mut lent) = forms.take() {
                lent.set_aside();
                all.forms = Some(lent);
            }
            let (shown, work) = all_shown.census_measured(&page, &mut all);
            if let Some(intent) = all.intent.take() {
                carry.intent = Some(intent);
            }
            if second.layers {
                *spent = spent.plus(Work::of(&work));
            } else {
                carry.hidden.spent = carry.hidden.spent.plus(Work::of(&work));
            }
            if let Some(mut back) = all.layered.take() {
                match &shown {
                    Ok(_) => back.end_page(),
                    Err(error) => {
                        back.drop_page();
                        layer_note = Some((
                            error.code(),
                            format!(
                                "layer inks of the page not recorded: the run with every optional content shown failed: {error}"
                            ),
                        ));
                    }
                }
                layered = Some(back);
            }
            if let Some(mut back) = all.forms.take() {
                if let Err(error) = &shown {
                    back.restore();
                    forms_notes.push((
                        error.code(),
                        format!(
                            "forms: forms that optional content hides are not listed: the run with every optional content shown failed: {error}"
                        ),
                    ));
                }
                back.end_page();
                forms = Some(back);
            }
            if let Some(mut back) = all.values.take() {
                if let Err(error) = &shown {
                    back.hidden_missing();
                    values_note = Some((
                        error.code(),
                        format!(
                            "ink values: what optional content hides is not read: the run with every optional content shown failed: {error}"
                        ),
                    ));
                }
                values = Some(back);
            }
            if features_shown {
                match &shown {
                    Ok(outcome) => full = Some(features(outcome)),
                    Err(error) => {
                        features_note = Some((
                            error.code(),
                            format!(
                                "features: the features with every optional content shown are not given: that run failed: {error}"
                            ),
                        ));
                    }
                }
            }
            if values_shown && let Ok(outcome) = shown {
                carry.second = Some((outcome, std::mem::take(&mut all.facts)));
            }
        }
        _ => {}
    }
    if let Some(mut values) = values {
        if values_asked && !values_shown {
            values.hidden_missing();
        }
        // The page of a failed run is in `missing`.
        if let Ok(outcome) = &result {
            let second = carry
                .second
                .iter()
                .flat_map(|(shown, _)| &shown.inks.dropped);
            let dropped = outcome.inks.dropped.iter();
            let dropped: Vec<&[u8]> = dropped.chain(second).map(Name::as_bytes).collect();
            values.end_page(&dropped);
        }
        carry.values = Some(values);
    }
    if features_asked && let Some(shown) = carry.shown.as_mut() {
        shown.page(page_number, full);
    }
    if let Some(mut layered) = layered {
        if !layers_shown {
            match &result {
                Ok(_) => layered.end_page(),
                Err(_) => layered.drop_page(),
            }
        }
        carry.layered = Some(layered);
    }
    if let Some(mut forms) = forms {
        if !forms_shown {
            match &result {
                Ok(_) => forms.end_page(),
                Err(_) => forms.drop_page(),
            }
        }
        forms_notes.append(&mut forms.notes);
        carry.forms = Some(forms);
    }
    notes.append(&mut census.reader.notes);
    notes.append(&mut forms_notes);
    notes.extend(features_note);
    notes.extend(values_note);
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            fail(&mut data, &error, notes);
            return (data, None);
        }
    };
    for warning in outcome.warnings.iter().chain(&outcome.repairs) {
        notes.push((warning.code, warning.text.clone()));
    }
    notes.extend(layer_note);
    carry.lost = census.lost.note();
    let found = &outcome.features;
    data.transparency = Some(TRANSPARENCY.iter().any(|f| found.contains(f)));
    data.overprint = Some(found.contains(&Feature::Overprint));
    data.features = Some(features(&outcome));
    let facts = std::mem::take(&mut census.facts);
    (data, Some((outcome, facts)))
}

/// All pages: the call limit is checked before each one (R12). `hook` — the evaluator of the
/// equivalent of ink definitions. `cancel` is polled at the top of each page, before the call
/// limit, and before each profile read: a set flag stops the loop, and the caller turns the call
/// into `info.cancelled`. `profiles` — the profiles of drawing are read (`info`; `inks_with` reads
/// none). Every route reads the output intents, and the profiles compared with that of the intent
/// that counts, each page within the room the call's `decoded` ceiling leaves; those reads count
/// into `decoded`.
pub fn collect<'a>(
    doc: &'a Document,
    interpreter: &Interpreter<'_>,
    limits: &Limits,
    notes: &mut Notes,
    ask: &Ask<'a>,
    cancel: &Cancel,
    budgets: Budgets,
) -> Lists {
    let Budgets {
        trees: budget,
        texts,
        signatures,
        hints,
        steps,
    } = budgets;
    let hook = ask.hook;
    let profiles = ask.profiles;
    // The profile of the first PDF/X intent (ISO 15930-7, 6.4.2.1: the others are ignored), else
    // of the item at place 0. A refused set or a missing profile gives none, with no note: `info`
    // notes the intents.
    let intent = doc.output_intents().ok().and_then(|intents| {
        let intents = &intents.value;
        let pdfx = |intent: &&ifpdf_model::OutputIntent| {
            (intent.subtype.as_ref()).is_some_and(|name| name.as_bytes() == b"GTS_PDFX")
        };
        (intents.iter().find(pdfx))
            .or_else(|| intents.iter().find(|intent| intent.place == 0))
            .and_then(|intent| intent.profile)
    });
    let mut carry = Carry {
        budget,
        intent: Some(crate::sink::Intent::new(intent, cancel.clone())),
        screen: (ask.screening != crate::Screening::Off)
            .then(|| crate::screen::Screen::new(ask.screening == crate::Screening::Boxes, steps)),
        pieces: ask.trees.then(Pieces::default),
        own_intents: ask
            .page_intents
            .as_ref()
            .map(|ask| OwnIntents::new(ask, cancel)),
        layered: ask
            .layer_inks
            .as_ref()
            .map(|layer| crate::layered::Layered::new(layer.groups, steps)),
        forms: ask.forms.as_ref().map(|forms| {
            crate::forms::Forms::new(forms.groups, forms.verdicts, crate::forms::FORM_ITEMS)
        }),
        shown: ask.features_shown.map(|_| Shown::default()),
        values: ask.values.as_ref().map(|values| {
            let groups = ask.layer_inks.as_ref().map(|layer| layer.groups);
            crate::values::Values::new(values.extent, values.white.zip(values.output), groups)
        }),
        second: None,
        lost: None,
        hidden: Hidden {
            spent: Work::ZERO,
            said: false,
        },
        texts,
        images: BTreeMap::new(),
    };
    if let (Some(intent), Some(output)) = (
        carry.intent.as_mut(),
        ask.values.as_ref().and_then(|values| values.output),
    ) {
        intent.set_output(output);
    }
    let mut hidden_spots = ask.values.as_ref().map(|_| HiddenSpots {
        inks: BTreeMap::new(),
        sigs: Sigs::new(signatures),
        further: Further::new(ask.further, signatures, cancel),
        bounded: false,
    });
    let values = ask.values.as_ref().map(|values| values.second);
    let layers = ask.layer_inks.as_ref().map(|layer| layer.second);
    let forms = ask.forms.as_ref().and_then(|forms| forms.second);
    let second = Seconds {
        all: layers.or(forms).or(ask.features_shown).or(values),
        layers: layers.is_some(),
        forms: forms.is_some(),
        features: ask.features_shown.is_some(),
        values: values.is_some(),
        ceiling: &limits.ceiling,
    };
    let mut mixing = crate::mixing::Mixing::new(hints);
    let mut book = Book::default();
    let mut read_profiles = Read::new();
    let mut not_read = BTreeSet::new();
    let mut sigs = Sigs::new(signatures);
    let mut further = Further::new(ask.further, signatures, cancel);
    let mut spent = Work::ZERO;
    let count = doc.page_count();
    let mut limited = false;
    let mut unread = Pages::new();
    let mut raw = Vec::new();
    mixing.intents(doc, ask.intents, ask.sample, &mut sigs, &mut raw);
    for (code, text) in raw {
        notes.add(None, code, &text);
    }
    for index in 1..=count {
        if cancel.is_cancelled() {
            break;
        }
        let number = u32::try_from(index).unwrap_or(u32::MAX);
        if !limited && let Some((what, sum, limit)) = spent.over(&limits.ceiling) {
            limited = true;
            notes.add(
                Some(number),
                LIMIT,
                &format!(
                    "call work limit: {what} is {sum}, more than {limit}; pages {number}–{count} were not read"
                ),
            );
        }
        if limited {
            let mut data = empty();
            data.error = Some(PageError {
                code: LIMIT.to_string(),
                text: "call work limit: the page was not read".to_string(),
            });
            push(&mut unread, number);
            book.page(number, data);
            continue;
        }
        let mut raw = Vec::new();
        if let Some(intent) = carry.intent.as_mut() {
            intent.start_page(limits.ceiling.decoded.saturating_sub(spent.decoded));
        }
        carry.images = std::mem::take(&mut book.images);
        let (data, read) = read(
            doc,
            interpreter,
            second,
            index,
            &mut raw,
            &mut spent,
            &mut carry,
        );
        book.images = std::mem::take(&mut carry.images);
        carry.texts.end_page(data.error.is_some());
        if let Some(intent) = carry.intent.as_mut() {
            spent.decoded = spent.decoded.saturating_add(intent.take_charges());
            raw.extend(intent.take_notes());
        }
        for (code, text) in raw {
            notes.add(Some(number), code, &text);
        }
        notes.next_page();
        let second = carry.second.take();
        if let Some((outcome, mut facts)) = read
            && data.error.is_none()
        {
            let mut raw = Vec::new();
            let spaces = std::mem::take(&mut facts.devicen);
            mixing.page(doc, number, spaces, ask.sample, &mut sigs, &mut raw);
            for (code, text) in raw {
                notes.add(Some(number), code, &text);
            }
            let defs = definitions(doc, number, &outcome, &facts, hook, &mut sigs);
            if facts.bases_limited {
                notes.add(
                    Some(number),
                    LIMIT,
                    &format!(
                        "Separation bases of one name (Indexed, Pattern, inline images) exceed {}: the definition source is taken from the first ones",
                        crate::sink::BASES_PER_NAME
                    ),
                );
            }
            if profiles {
                let ids: BTreeSet<ObjId> = facts.profiles.iter().map(|(id, ..)| *id).collect();
                for id in ids {
                    if read_profiles.contains_key(&id) || not_read.contains(&id) {
                        continue;
                    }
                    if cancel.is_cancelled() {
                        break;
                    }
                    if spent.over(&limits.ceiling).is_some() {
                        not_read.insert(id);
                        continue;
                    }
                    let (profile, decoded) = profile(doc, id, notes, number);
                    spent.decoded = spent.decoded.saturating_add(decoded);
                    read_profiles.insert(id, profile);
                }
            }
            let mut raw = Vec::new();
            let more = further.page(doc, number, &outcome, &defs, hook, &mut raw);
            for (code, text) in raw {
                notes.add(Some(number), code, &text);
            }
            book.facts(number, &outcome, facts, defs, &read_profiles);
            book.further(number, &outcome.inks.spots, more, &mut further);
            if let (Some(spots), Some(second)) = (hidden_spots.as_mut(), second) {
                spots.page(doc, number, &outcome, &book, second, hook);
            }
        }
        if data.error.is_some() {
            push(&mut unread, number);
        }
        if let Some(text) = carry.lost.take() {
            notes.add(Some(number), crate::notes::LOST, &text);
        }
        book.page(number, data);
    }
    if let Some(skipped) = carry
        .intent
        .as_ref()
        .map(crate::sink::Intent::skipped)
        .filter(|skipped| *skipped > 0)
    {
        notes.add(
            None,
            LIMIT,
            &format!(
                "call work limit: {skipped} ICCBased profile objects were not compared with the output intent's profile; their colours mark all four process inks"
            ),
        );
    }
    if !not_read.is_empty() {
        notes.add(
            None,
            LIMIT,
            &format!(
                "call work limit: {} ICCBased profile objects of drawing were not read; their profiles are not in `profiles`",
                not_read.len()
            ),
        );
    }
    for text in [further.unsaid(), further.note(count)]
        .into_iter()
        .flatten()
    {
        notes.add(None, LIMIT, &text);
    }
    if sigs.limited || further.sigs.limited {
        notes.add(
            None,
            LIMIT,
            &format!(
                "ink definition signatures: the limit of depth ({SIG_DEPTH}), writing ({} MB) or decompression ({} MB) per call; beyond it the definitions with an unknown part of the signature are told apart by objects and places",
                SIG_BYTES >> 20,
                SIG_DECODED >> 20
            ),
        );
    }
    if sigs.hook_limited || further.sigs.hook_limited {
        notes.add(
            None,
            LIMIT,
            &format!(
                "ink equivalents: the limit of function decompression per call ({} MB); beyond it null",
                EQUIVALENT_DECODED >> 20
            ),
        );
    }
    if let Some(text) = carry.layered.as_ref().and_then(|layered| layered.note()) {
        notes.add(None, LIMIT, &text);
    }
    let values = carry.values.take().map(|values| {
        let told = values.finish(u32::try_from(count).unwrap_or(u32::MAX), &unread);
        for text in &told.notes {
            notes.add(None, LIMIT, text);
        }
        let mut spots = Vec::new();
        if let Some(hidden) = hidden_spots {
            if hidden.bounded() {
                notes.add(
                    None,
                    LIMIT,
                    "ink values: a bound of the ink definitions was met in what optional content hides: `ink_values.hidden_spots` may lack definitions and equivalents",
                );
            }
            for (name, acc) in hidden.inks {
                let key = (InkKind::Spot, name);
                if !book.inks.contains_key(&key) {
                    spots.push(HiddenSpot {
                        name: text::name(&key.1),
                        definitions: acc.definitions.into_iter().map(|(_, data)| data).collect(),
                    });
                }
            }
        }
        InkValueData {
            inks: told.inks,
            layers: told.layers,
            hidden_spots: spots,
            missing: told.missing,
            missing_hidden: told.missing_hidden,
        }
    });
    let mut lists = book.finish(unread, &mut carry.texts);
    lists.ink_values = values;
    mixing.apply(&mut lists.inks, &mut carry.texts, cancel);
    if let Some(own) = carry.own_intents {
        for text in own.notes() {
            notes.add(None, LIMIT, &text);
        }
        lists.page_output_intents = own.list;
    }
    lists.piece_info = carry.pieces.map(|pieces| pieces.list);
    if let Some(text) = carry.screen.as_ref().and_then(|screen| screen.note()) {
        notes.add(None, LIMIT, &text);
    }
    lists.screening = carry.screen.map(|screen| screen.finish());
    lists.layer_inks = carry.layered.map(|layered| layered.finish());
    if let Some(text) = carry.forms.as_ref().and_then(|forms| forms.note()) {
        notes.add(None, LIMIT, &text);
    }
    lists.forms = carry.forms.map(|forms| forms.finish());
    lists.features_shown = carry.shown.map(|shown| shown.list);
    if let Some(text) = carry.texts.note() {
        notes.add(None, LIMIT, &text);
    }
    lists
}

/// A profile object of drawing read as the output intents read theirs: the profile or `None` on a
/// failure, and the decoded bytes. The notes go to page `number`, the page of its first use.
///
fn profile(
    doc: &Document,
    id: ObjId,
    notes: &mut Notes,
    number: u32,
) -> (Option<ProfileData>, u64) {
    let place = format!("ICCBased profile {} {}", id.num, id.r#gen);
    let mut reader = Reader::new(doc);
    let read = match doc.value(id) {
        Ok(Some(value)) => crate::doc::profile(&mut reader, &value, &place),
        Ok(None) => (None, 0),
        Err(error) => {
            reader.note(error.code(), format!("{place}: {error}"));
            (None, 0)
        }
    };
    for (code, text) in reader.notes {
        notes.add(Some(number), code, &text);
    }
    read
}

/// Thread CPU time for the time bound of the tests below.
#[cfg(test)]
#[allow(unsafe_code)]
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A file of object bodies: catalog 1, tree 2 with an empty page 3, classic table.
    pub(crate) fn file(objects: &[(u32, Vec<u8>)]) -> Document {
        file_with_page(
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10]>>",
            objects,
        )
    }

    /// The same with the dictionary of page 3 `page`.
    fn file_with_page(page: &[u8], objects: &[(u32, Vec<u8>)]) -> Document {
        let bytes = ifpdf_model::Bytes::from(file_bytes(page, objects));
        Document::open(bytes, &ifpdf_model::Limits::default()).expect("file")
    }

    /// The bytes of [`file_with_page`].
    fn file_bytes(page: &[u8], objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut all = vec![
            (1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec()),
            (2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec()),
            (3, page.to_vec()),
        ];
        all.extend(objects.iter().cloned());
        let size = all.iter().map(|(number, _)| number + 1).max().unwrap_or(1);
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = BTreeMap::new();
        for (number, body) in &all {
            offsets.insert(*number, out.len());
            out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for number in 1..size {
            match offsets.get(&number) {
                Some(at) => out.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes()),
                None => out.extend_from_slice(b"0000000000 65535 f \n"),
            }
        }
        out.extend_from_slice(
            format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        out
    }

    /// A file with a page for each of `pages`, the keys of its dictionary beside the usual ones.
    pub(crate) fn paged(pages: &[String], objects: &[(u32, Vec<u8>)]) -> Document {
        let bytes = ifpdf_model::Bytes::from(paged_bytes(pages, objects));
        Document::open(bytes, &ifpdf_model::Limits::default()).expect("open")
    }

    /// The bytes of [`paged`].
    pub(crate) fn paged_bytes(pages: &[String], objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let kids: String = (0..pages.len())
            .map(|at| format!("{} 0 R ", 10_000 + at))
            .collect();
        let tree = format!("<</Type /Pages /Count {} /Kids [{kids}]>>", pages.len());
        let mut all = vec![(2, tree.into_bytes())];
        for (at, keys) in (10_000..).zip(pages) {
            let page = format!("<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] {keys}>>");
            all.push((at, page.into_bytes()));
        }
        all.extend(objects.iter().cloned());
        file_bytes(b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10]>>", &all)
    }

    /// A stream object.
    pub(crate) fn stream(keys: &str, data: &str) -> Vec<u8> {
        format!(
            "<<{keys} /Length {}>>\nstream\n{data}\nendstream",
            data.len()
        )
        .into_bytes()
    }

    /// The report of `doc` with `texts` bytes for its texts.
    pub(crate) fn within(
        doc: &Document,
        request: &crate::Request<'_>,
        texts: usize,
    ) -> crate::Report {
        let bounds = crate::texts::Bounds {
            texts,
            ..Default::default()
        };
        crate::gather_within(doc, request, &Cancel::new(), &bounds).expect("info")
    }

    /// The report of `doc` with everything `request` asks.
    pub(crate) fn report(doc: &Document, request: &crate::Request<'_>) -> crate::Report {
        let report = crate::info_request(doc, request, &Cancel::new()).expect("info");
        assert!(report.data.unread.is_empty(), "{:?}", report.notes);
        report
    }

    /// `count` times `/DeviceRGB cs` (a new colour space for each operator) and one `/S cs` —
    /// among the installed spaces of the page there is one Separation: addresses of device spaces
    /// are not kept.
    #[test]
    fn device_cs_does_not_grow_set() {
        let count = 1_000_000;
        let mut content = "/DeviceRGB cs\n".repeat(count);
        content.push_str("/S cs 1 scn 0 0 1 1 re f\n");
        let mut contents = format!("<</Length {}>>\nstream\n", content.len()).into_bytes();
        contents.extend_from_slice(content.as_bytes());
        contents.extend_from_slice(b"\nendstream");
        let doc = file_with_page(
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
              /Resources <</ColorSpace <</S [/Separation /S /DeviceGray \
              <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>]>>>>>>",
            &[(4, contents)],
        );
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .expect("interpreter")
            .value;
        let (mut notes, mut spent) = (Vec::new(), Work::ZERO);
        let mut carry = Carry {
            budget: crate::tree::Budget::default(),
            screen: None,
            intent: None,
            pieces: None,
            own_intents: None,
            layered: None,
            forms: None,
            shown: None,
            values: None,
            second: None,
            lost: None,
            hidden: Hidden {
                spent: Work::ZERO,
                said: false,
            },
            texts: Texts::new(0),
            images: BTreeMap::new(),
        };
        let (data, read) = read(
            &doc,
            &interpreter,
            Seconds {
                all: None,
                layers: false,
                forms: false,
                features: false,
                values: false,
                ceiling: &Work::ZERO,
            },
            1,
            &mut notes,
            &mut spent,
            &mut carry,
        );
        assert!(data.error.is_none(), "{:?}", data.error);
        let (_, facts) = read.expect("census");
        assert_eq!(facts.set.len(), 1);
    }

    /// The budget of the signature record ran out — the signatures of two different functions
    /// differ (the unknown part is the object's own), the limit mark is present.
    ///
    #[test]
    fn unknown_signature_is_per_object() {
        let doc = file(&[
            (
                10,
                b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>".to_vec(),
            ),
            (
                11,
                b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>".to_vec(),
            ),
        ]);
        let mut sigs = Sigs {
            written: SIG_BYTES + 1,
            ..Sigs::default()
        };
        let first = sigs.reference(&doc, ObjId::new(10, 0));
        let second = sigs.reference(&doc, ObjId::new(11, 0));
        assert_ne!(first, second);
        assert!(sigs.limited && sigs.unknown);
    }

    /// Zh3: decompression of a stream beyond the common budget of signatures — a limit mark (not
    /// only at a zero budget remainder) and the signature is the object's own.
    #[test]
    fn decode_limit_is_noted() {
        let zeros = ifpdf_cos::testing::zlib(&[0u8; 4096]);
        let mut stream =
            format!("<</Filter /FlateDecode /Length {}>>\nstream\n", zeros.len()).into_bytes();
        stream.extend_from_slice(&zeros);
        stream.extend_from_slice(b"\nendstream");
        let doc = file(&[(10, stream)]);
        let mut sigs = Sigs {
            work: ifpdf_model::filter::Work::new(1000),
            ..Sigs::default()
        };
        let sig = sigs.reference(&doc, ObjId::new(10, 0));
        assert!(sigs.limited && sigs.unknown, "the limit is not marked");
        assert_ne!(sig, Sigs::default().reference(&doc, ObjId::new(10, 0)));
    }

    fn cyan(
        _: &Document,
        _: &ColorSpace,
        _: usize,
        _: &mut ifpdf_model::filter::Work,
    ) -> Option<[f64; 4]> {
        Some([1.0, 0.0, 0.0, 0.0])
    }

    /// Zh3: the equivalent of a value with an unknown part of the signature is not put into the
    /// cache (and not taken from it); a known one is put.
    #[test]
    fn uncertain_equivalent_is_not_cached() {
        let doc = file(&[]);
        let mut sigs = Sigs::default();
        let space = ColorSpace::DeviceGray;
        assert!(
            sigs.equivalent(&doc, cyan, &space, 0, [1; 32], false)
                .is_some()
        );
        assert!(sigs.equivalents.is_empty());
        assert!(
            sigs.equivalent(&doc, cyan, &space, 0, [2; 32], true)
                .is_some()
        );
        assert_eq!(sigs.equivalents.len(), 1);
    }

    /// 4·10⁴ pages, each with its own ink definition X — the page definition is found by the key
    /// map, not by a pass over the list (by a pass — 8·10⁸ key comparisons). The time threshold —
    /// with a margin ×20.
    #[test]
    fn book_definitions_by_map() {
        let count = 40_000u32;
        let outcome = Outcome {
            inks: ifpdf_content::Inks {
                spots: vec![Name::new("X")],
                ..ifpdf_content::Inks::default()
            },
            ..Outcome::default()
        };
        // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
        // also measures the load of the machine. The work runs on the calling thread.
        //
        let mut last = None;
        let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
            let mut book = Book::default();
            let (spent, ()) = cpu_time::spent(|| {
                for number in 1..=count {
                    let mut key = [0u8; 32];
                    key[..4].copy_from_slice(&number.to_be_bytes());
                    let data = InkDefData {
                        source: DefSource::Separation,
                        alternate: "DeviceGray".to_string(),
                        components: 1,
                        function: Some(2),
                        equivalent: None,
                        pages: Vec::new(),
                    };
                    book.facts(
                        number,
                        &outcome,
                        Facts::default(),
                        vec![Some((key, data))],
                        &Read::new(),
                    );
                }
            });
            last = Some(book);
            spent
        });
        let book = last.expect("cpu_time::least takes at least one sample");
        let seconds = elapsed.as_secs_f64();
        let acc = book.inks.get(&(InkKind::Spot, b"X".to_vec())).expect("X");
        assert_eq!(acc.definitions.len(), count as usize);
        assert!(seconds < 2.0, "{seconds:.2} s");
    }

    /// DAG 'each object refers twice to the next one', the leaf is a 1 KB string.
    fn dag(leaf: u8) -> Document {
        let mut objects: Vec<(u32, Vec<u8>)> = (10..20)
            .map(|k| (k, format!("[{} 0 R {} 0 R]", k + 1, k + 1).into_bytes()))
            .collect();
        let mut string = b"(".to_vec();
        string.extend(std::iter::repeat_n(leaf, 1024));
        string.push(b')');
        objects.push((20, string));
        file(&objects)
    }

    /// DAG bomb: the signature of a reference has a fixed size, the whole record is linear in
    /// the number of objects, not 2^depth copies of the leaf; the signature still distinguishes
    /// values and repeats on the same input.
    #[test]
    fn bomb_signature_dag_is_linear() {
        let doc = dag(b'a');
        let mut sigs = Sigs::default();
        let sig = sigs.reference(&doc, ObjId::new(10, 0));
        assert_eq!(sig.len(), 32);
        assert!(sigs.written <= 4096, "{} bytes written", sigs.written);
        assert_eq!(Sigs::default().reference(&doc, ObjId::new(10, 0)), sig);
        assert_ne!(
            Sigs::default().reference(&dag(b'b'), ObjId::new(10, 0)),
            sig
        );
    }

    /// Each bound of the call on the further definitions, met on page 1: page 2 keeps its first
    /// registration, and one note says that the rest is not listed.
    #[test]
    fn further_bounds_keep_first_registrations() {
        let space = |c1: &str| {
            format!(
                "[/Separation /X /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [{c1}] /N 1>>]"
            )
        };
        let page = |spaces: [&str; 3]| {
            let [a, b, c] = spaces.map(space);
            format!(
                "<</Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Resources <</ColorSpace <</A {a} /B {b} /C {c}>>>>>>"
            )
        };
        let doc = file(&[
            (2, b"<</Type /Pages /Kids [3 0 R 5 0 R] /Count 2>>".to_vec()),
            (3, page(["0.1", "0.2", "0.3"]).into_bytes()),
            (
                4,
                b"<</Length 18>>\nstream\n/A cs /B cs /C cs \nendstream".to_vec(),
            ),
            (5, page(["0.4", "0.5", "0.6"]).into_bytes()),
        ]);
        let mut interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .expect("interpreter")
            .value;
        interpreter.set_ink_definitions(Some(FURTHER_BYTES));
        let read = |further: FurtherBounds| {
            let mut notes = Notes::default();
            let lists = collect(
                &doc,
                &interpreter,
                &Limits::default(),
                &mut notes,
                &Ask {
                    hook: None,
                    sample: None,
                    profiles: false,
                    intents: &[],
                    page_intents: None,
                    trees: false,
                    screening: crate::Screening::Off,
                    layer_inks: None,
                    forms: None,
                    features_shown: None,
                    values: None,
                    further,
                },
                &Cancel::new(),
                crate::texts::Budgets::new(&crate::texts::Bounds::default()),
            );
            let pages: Vec<Pages> = lists
                .inks
                .iter()
                .flat_map(|ink| &ink.definitions)
                .map(|definition| definition.pages.clone())
                .collect();
            let notes = notes.finish();
            let limited = notes.iter().filter(|note| note.code == LIMIT).count();
            (pages, limited)
        };
        let full = FurtherBounds::default();
        let (one, two) = (vec![[1, 1]], vec![[2, 2]]);
        assert_eq!(
            read(full),
            ([vec![one.clone(); 3], vec![two.clone(); 3]].concat(), 0)
        );
        // One further definition of page 1, then the bound.
        for bounds in [
            FurtherBounds { records: 1, ..full },
            FurtherBounds {
                signatures: 1,
                ..full
            },
            FurtherBounds { entries: 1, ..full },
        ] {
            assert_eq!(
                read(bounds),
                (vec![one.clone(), one.clone(), two.clone()], 1),
                "{bounds:?}"
            );
        }
    }

    /// The bytes of the pages' own output intents. Every record is charged, a set met before too:
    /// a long string named by three pages fits twice. A refused set is charged as well: 16 of
    /// them end the reading.
    #[test]
    fn own_intents_are_bounded() {
        const INFO: usize = 20_000;
        let read = |intents: &[&str], bytes: usize| {
            let kids: Vec<String> = (0..intents.len())
                .map(|index| format!("{} 0 R", 10 + index))
                .collect();
            let tree = format!(
                "<</Type /Pages /Kids [{}] /Count {}>>",
                kids.join(" "),
                kids.len()
            );
            let intent = format!(
                "<</Type /OutputIntent /S /GTS_PDFX /Info ({})>>",
                "a".repeat(INFO)
            );
            let mut objects = vec![(2, tree.into_bytes()), (4, intent.into_bytes())];
            for (number, array) in (10..).zip(intents) {
                let page = format!(
                    "<</Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /OutputIntents {array}>>"
                );
                objects.push((number, page.into_bytes()));
            }
            let doc = file(&objects);
            let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
                .expect("interpreter")
                .value;
            let mut notes = Notes::default();
            let lists = collect(
                &doc,
                &interpreter,
                &Limits::default(),
                &mut notes,
                &Ask {
                    hook: None,
                    sample: None,
                    profiles: false,
                    intents: &[],
                    page_intents: Some(PageIntentsAsk {
                        profiles: &crate::doc::Profiles::new(),
                        bytes,
                    }),
                    trees: false,
                    screening: crate::Screening::Off,
                    layer_inks: None,
                    forms: None,
                    features_shown: None,
                    values: None,
                    further: FurtherBounds::default(),
                },
                &Cancel::new(),
                crate::texts::Budgets::new(&crate::texts::Bounds::default()),
            );
            let pages: Vec<Pages> = lists
                .page_output_intents
                .into_iter()
                .map(|entry| entry.pages)
                .collect();
            let limits: Vec<String> = notes
                .finish()
                .into_iter()
                .filter(|note| note.code == LIMIT)
                .map(|note| note.text)
                .collect();
            (pages, limits)
        };
        let (pages, limits) = read(&["[4 0 R]"; 3], 2 * INFO + INFO / 2);
        assert_eq!(pages, [[[1, 2]]]);
        assert_eq!(limits.len(), 1, "{limits:?}");
        assert!(limits[0].contains("those of page 3 are"), "{limits:?}");
        let mut arrays = ["[7]"; 17];
        arrays[16] = "[4 0 R]";
        let (pages, limits) = read(&arrays, PAGE_INTENT_BYTES);
        assert_eq!(pages, Vec::<Pages>::new());
        assert_eq!(limits.len(), 1, "{limits:?}");
        assert!(limits[0].contains("those of page 17 are"), "{limits:?}");
    }

    thread_local! {
        /// The flag the hook `cancelling` sets.
        static FLAG: std::cell::RefCell<Option<Cancel>> = const { std::cell::RefCell::new(None) };
    }

    /// The test `Equivalent`: sets the thread's flag.
    fn cancelling(
        _: &Document,
        _: &ColorSpace,
        _: usize,
        _: &mut ifpdf_model::filter::Work,
    ) -> Option<[f64; 4]> {
        FLAG.with(|flag| {
            if let Some(cancel) = &*flag.borrow() {
                cancel.cancel();
            }
        });
        None
    }

    /// The hook sets the flag in `definitions`, after the census and before the profile reads of
    /// the page, so the poll before each read leaves the 1-byte profile unread and no note names
    /// it; with no flag the same page reads it and notes that it is shorter than the ICC header.
    ///
    #[test]
    fn profile_reads_poll_the_flag() {
        let content = b"/S cs 1 scn 0 0 1 1 re f /P cs 0.5 sc 0 0 1 1 re f";
        let mut contents = format!("<</Length {}>>\nstream\n", content.len()).into_bytes();
        contents.extend_from_slice(content);
        contents.extend_from_slice(b"\nendstream");
        let doc = file_with_page(
            b"<</Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
              /Resources <</ColorSpace <</S [/Separation /S /DeviceCMYK \
              <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>] \
              /P [/ICCBased 5 0 R]>>>>>>",
            &[
                (4, contents),
                (5, b"<</N 1 /Length 1>>\nstream\nX\nendstream".to_vec()),
            ],
        );
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .expect("interpreter")
            .value;
        let read = |hook: Option<Equivalent>, cancel: &Cancel| {
            let mut notes = Notes::default();
            collect(
                &doc,
                &interpreter,
                &Limits::default(),
                &mut notes,
                &Ask {
                    hook,
                    sample: None,
                    profiles: true,
                    intents: &[],
                    page_intents: None,
                    trees: false,
                    screening: crate::Screening::Off,
                    layer_inks: None,
                    forms: None,
                    features_shown: None,
                    values: None,
                    further: FurtherBounds::default(),
                },
                cancel,
                crate::texts::Budgets::new(&crate::texts::Bounds::default()),
            );
            notes
                .finish()
                .iter()
                .any(|note| note.text.contains("ICCBased profile"))
        };
        assert!(
            read(None, &Cancel::new()),
            "with no flag the profile is read"
        );
        let cancel = Cancel::new();
        FLAG.with(|flag| *flag.borrow_mut() = Some(cancel.clone()));
        assert!(
            !read(Some(cancelling), &cancel),
            "a profile read after the flag"
        );
        assert!(cancel.is_cancelled(), "the hook sets the flag");
    }

    thread_local! {
        static ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A hook that counts how often it is asked.
    fn asked(
        _: &Document,
        _: &ColorSpace,
        _: usize,
        _: &mut ifpdf_model::filter::Work,
    ) -> Option<[f64; 4]> {
        ASKED.with(|asked| asked.set(asked.get() + 1));
        Some([0.0; 4])
    }

    /// 20 pages with one `/Resources` whose DeviceN of 8 names has the function `function`
    /// written in it.
    fn shared_function(alternate: &str, function: &str) -> Document {
        let names: String = (0..8).map(|at| format!("/Ink{at} ")).collect();
        let space = format!("[/DeviceN [{names}] {alternate} {function}]");
        paged(
            &vec!["/Contents 4 0 R /Resources 5 0 R".to_string(); 20],
            &[
                (4, stream("", "/S cs 0 0 1 1 re f")),
                (5, format!("<</ColorSpace <</S {space}>>>>").into_bytes()),
            ],
        )
    }

    /// A function of 1,000 numbers of 7 digits and what `more` gives.
    fn long_function(more: &str) -> String {
        let numbers = "1000001 ".repeat(1_000);
        format!("<</FunctionType 2 /Domain [0 1] /N 1 /Z [{numbers}] {more}>>")
    }

    /// The definitions of all the inks and how often the hook was asked.
    fn definitions_of(doc: &Document) -> (usize, usize) {
        let (count, asked, _) = definitions_within(doc, &Default::default());
        (count, asked)
    }

    /// The same with `bounds`, and the notes.
    fn definitions_within(
        doc: &Document,
        bounds: &crate::texts::Bounds,
    ) -> (usize, usize, Vec<crate::Note>) {
        let request = crate::Request {
            equivalent: Some(asked),
            ..crate::Request::default()
        };
        ASKED.with(|asked| asked.set(0));
        let report = crate::gather_within(doc, &request, &Cancel::new(), bounds).expect("info");
        let count = report
            .data
            .inks
            .iter()
            .map(|ink| ink.definitions.len())
            .sum();
        (count, ASKED.with(std::cell::Cell::get), report.notes)
    }

    /// A function written in a space that 20 pages share is signed once.
    #[test]
    fn a_direct_function_is_signed_once() {
        use crate::texts::count::{Kind, take};
        let doc = shared_function("/DeviceGray", &long_function(""));
        take(Kind::Signed);
        assert_eq!(definitions_of(&doc), (8, 8));
        let signed = take(Kind::Signed);
        assert!(signed <= 2 * 9_000, "{signed}");
    }

    /// T3: a part deeper than the signature goes keeps the definitions of a place together.
    #[test]
    fn a_deep_direct_function_is_one_definition() {
        let deep = format!("/X {}1{}", "[".repeat(13), "]".repeat(13));
        let doc = shared_function("/DeviceGray", &long_function(&deep));
        assert_eq!(definitions_of(&doc), (8, 8));
    }

    /// T3: past the bytes of the signatures a function is told apart by its place.
    #[test]
    fn a_direct_function_past_the_bytes_is_told_by_its_place() {
        use crate::texts::count::{Kind, take};
        let alternate = "[/CalRGB <</WhitePoint [0.9505 1 1.089]>>]";
        let function = long_function("");
        let doc = shared_function(alternate, &function);
        let bounds = crate::texts::Bounds {
            signatures: 10,
            ..Default::default()
        };
        take(Kind::Signed);
        let (count, asked, notes) = definitions_within(&doc, &bounds);
        assert_eq!((count, asked), (8, 8));
        assert!(take(Kind::Signed) < function.len());
        let told = notes.iter().filter(|note| {
            note.code == LIMIT && note.text.starts_with("ink definition signatures")
        });
        assert_eq!(told.count(), 1);
    }

    const TINTS: [&str; 2] = [
        "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.5] /N 1>>",
        "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.25] /N 1>>",
    ];

    /// The definitions of each spot ink of a page with the spaces `spaces` and `content`: how
    /// many, and how many of the source `colorants`.
    fn sources(spaces: &str, content: &str) -> Vec<(usize, usize)> {
        let doc = paged(
            &["/Contents 4 0 R /Resources 5 0 R".to_string()],
            &[
                (4, stream("", content)),
                (5, format!("<</ColorSpace <<{spaces}>>>>").into_bytes()),
                (6, TINTS[0].as_bytes().to_vec()),
            ],
        );
        let report = report(&doc, &crate::Request::default());
        let spots = report
            .data
            .inks
            .iter()
            .filter(|ink| ink.kind == InkKind::Spot);
        spots
            .map(|ink| {
                let list = &ink.definitions;
                let entries = list.iter().filter(|def| def.source == DefSource::Colorants);
                (list.len(), entries.count())
            })
            .collect()
    }

    /// T3, guard: what tells the definitions of direct functions apart, and what does not.
    #[test]
    fn direct_functions_are_told_apart_by_value() {
        let [one, two] = TINTS;
        let space = |tint: &str| format!("[/Separation /X /DeviceGray {tint}]");
        let both = |a: &str, b: &str| format!("/A {} /B {}", space(a), space(b));
        assert_eq!(sources(&both(one, two), "/A cs /B cs"), [(2, 0)]);
        assert_eq!(sources(&both(one, "6 0 R"), "/A cs /B cs"), [(2, 0)]);
        let image = format!("/A cs BI /W 1 /H 1 /BPC 8 /CS {} ID 0 EI", space(one));
        assert_eq!(sources(&format!("/A {}", space(one)), &image), [(1, 0)]);
    }

    /// T3, guard: the entries of the `/Colorants` of 12 DeviceN, read one after the other. The
    /// entries of one space are dropped when those of the next are read, so with more than two of
    /// them an address is used again, and a signature kept by it would be another entry's.
    #[test]
    fn the_colorants_of_many_spaces_are_told_apart() {
        let space = |tint: &str| {
            let entries: String = ["P", "Q", "R"]
                .iter()
                .map(|name| format!("/{name} [/Separation /{name} /DeviceGray {tint}] "))
                .collect();
            format!("[/DeviceN [/P /Q /R] /DeviceGray 6 0 R <</Colorants <<{entries}>>>>]")
        };
        let (mut spaces, mut content) = (String::new(), String::new());
        for at in 0..12 {
            let tint = format!("<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.{at:02}] /N 1>>");
            spaces.push_str(&format!("/S{at} {} ", space(&tint)));
            content.push_str(&format!("/S{at} cs "));
        }
        let found = sources(&spaces, &content);
        let entries: Vec<_> = found.iter().map(|(_, entries)| *entries).collect();
        assert_eq!(entries, [12, 12, 12]);
    }
}
