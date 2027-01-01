//! Census sink: stack of regions, the visible drawing of a page — spaces, painted inks, fonts,
//! images.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    Color, ColorSpace, Flow, Font, FontKind, GState, Image, Operator, PROCESS_NAMES, Paint,
    PaintKind, Scope, Src, no_ink, process,
};
use ifpdf_host::Cancel;
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, Name, ObjId, Object, Value};
use sha2::{Digest, Sha256};

use crate::data::{Context, InkKind, Role, SpaceData};
use crate::doc::PROFILE_BUDGET;
use crate::pages::ImageAcc;
use crate::place::{Compare, Held, Leaf, Names, Painted, Tracker, icc4};
use crate::read::{Reader, VALUE};
use crate::text;
use crate::texts::{Kind, Texts};
use crate::values::{HELD, NAME_BYTES};

/// Font key: the fields of the record except `contexts` and `pages` (R6), the names as shared
/// copies: they are paid and spelled once, in `Book::finish`.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct FontKey {
    pub name: Option<Name>,
    pub object: Option<(u32, u16)>,
    pub subtype: Option<Name>,
    pub descendant: Option<Name>,
    pub program: Option<Name>,
    pub embedded: bool,
    pub subset: bool,
    pub substitute: Option<String>,
    pub cmap: Option<Name>,
}

/// Fields of an image record (R6), without contexts and pages.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageFields {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bits: Option<u32>,
    pub space: Option<SpaceData>,
    pub image_mask: bool,
}

/// Image of a page: roles, fields, contexts; masks of what is painted.
#[derive(Clone, Debug)]
pub struct ImageFacts {
    pub roles: BTreeSet<Role>,
    pub fields: ImageFields,
    /// Fields by the role `image` (from the interpreter's space) are already set.
    pub as_image: bool,
    pub contexts: BTreeSet<Context>,
    /// Objects `/SMask` and `/Mask` stream: the same contexts go to them.
    pub masks: Vec<ObjId>,
}

/// Page info from census events.
#[derive(Debug, Default)]
pub struct Facts {
    /// Family, components, context.
    pub spaces: BTreeSet<(&'static str, u32, Context)>,
    /// The profile object of an `ICCBased` entry of `spaces`, its components and context.
    ///
    pub profiles: BTreeSet<(ObjId, u32, Context)>,
    /// Kind and name bytes of a painted ink through Separation or DeviceN.
    pub painted: BTreeSet<(InkKind, Vec<u8>)>,
    /// The process inks painted through any other space, by the group the painting stands in or by
    /// its mode, as bits in [`PROCESS_NAMES`] order.
    pub process: u8,
    pub fonts: BTreeMap<FontKey, BTreeSet<Context>>,
    pub images: BTreeMap<ObjId, ImageFacts>,
    /// Installed spaces of a page (the source of an ink definition): addresses of the spaces of
    /// `cs`/`CS`, images and shadings — the Separation of the first registration with such an
    /// address — is the installation itself, not an entry of `/Colorants`.
    pub set: Seen,
    /// Separation bases of installed Indexed and Pattern spaces and the spaces of inline images
    /// (their first registration is a copy, addresses do not match): by name, without repeats by
    /// address, at most [`BASES_PER_NAME`] per name. Comparison by value — by the signatures in
    /// `pages.rs`.
    pub bases: BTreeMap<Name, Vec<ColorSpace>>,
    /// Addresses of bases already taken, each with the `Arc` of the installed space it is in (a space
    /// written in an inline image gives none).
    pub base_addresses: Seen,
    /// Some name has more bases than [`BASES_PER_NAME`]: the extra ones are not taken.
    pub bases_limited: bool,
    /// The DeviceN and NChannel spaces with attributes installed on the page: the sources of the
    /// mixing hints.
    pub devicen: crate::mixing::PageSpaces,
}

/// Bases of one name per page — at most.
pub const BASES_PER_NAME: usize = 256;

/// Spaces known by address, each with the `Arc` that keeps the address occupied: an address nobody
/// holds can become that of another space.
pub type Seen = BTreeMap<usize, Arc<ColorSpace>>;

/// The length and the SHA-256 of the bytes of a profile, by `Document::profile_key`.
type ProfileKey = (usize, [u8; 32]);

/// What the pages of a call read beside the drawing, each read within the page's room, and what
/// they keep of it: the output intent's profile, and the colours of JPEG 2000 images without
/// `/ColorSpace`.
///
/// The output intent's profile: the `/DestOutputProfile` of the first item of `/OutputIntents` with
/// `/S /GTS_PDFX`, without one of the item at place 0, and the memo of the profile objects compared
/// with it, for a call. Each `profile_key` read is charged to the page (D3, step 2): the length
/// read, [`PROFILE_BUDGET`] when no length is reported, 0 for an error before any decompression; a
/// read starts only while the page's charges are below its room and the call's cancel flag is not
/// set.
#[derive(Debug, Default)]
pub struct Intent {
    /// The intent's profile object.
    profile: Option<ObjId>,
    /// The intent's key: `None` not read yet; `Some(None)` read with no key.
    key: Option<Option<ProfileKey>>,
    /// The answer for each profile object compared, or not compared for want of room.
    memo: BTreeMap<ObjId, bool>,
    /// The decompression the page may still spend.
    room: u64,
    /// What the page's reads spent.
    charges: u64,
    /// The profile objects not compared for want of room, by either comparison.
    skipped: BTreeSet<ObjId>,
    /// The key of each profile object read: one read serves both comparisons, in both runs of a
    /// page.
    keys: BTreeMap<ObjId, Option<ProfileKey>>,
    /// The key of `Request::output_profile`.
    output: Option<ProfileKey>,
    /// The answer for each profile object compared with it, or not compared for want of room.
    outputs: BTreeMap<ObjId, bool>,
    /// The colour of each image object read; `None` for one that the renderer refuses.
    own: BTreeMap<ObjId, Option<crate::jpx::Own>>,
    /// The notes of those images, one per object, until the page takes them.
    notes: Vec<(&'static str, String)>,
    /// The call's cancel flag: once it is set, no read starts (the call ends as cancelled).
    cancel: Cancel,
}

impl Intent {
    pub fn new(profile: Option<ObjId>, cancel: Cancel) -> Intent {
        Intent {
            profile,
            cancel,
            ..Intent::default()
        }
    }

    /// The profile the caller draws the plates in, for [`Intent::output_equal`].
    pub fn set_output(&mut self, bytes: &[u8]) {
        self.output = Some((bytes.len(), Sha256::digest(bytes).into()));
    }

    /// Profile `id` has the bytes of the caller's output profile. No such profile, one with no
    /// key, or no room to read it: no. An answer once given stays for the call.
    pub fn output_equal(&mut self, doc: &Document, id: ObjId) -> bool {
        let Some(output) = self.output else {
            return false;
        };
        if let Some(&known) = self.outputs.get(&id) {
            return known;
        }
        let key = self.read(doc, id);
        if key.is_none() {
            self.skipped.insert(id);
        }
        let equal = key.flatten() == Some(output);
        self.outputs.insert(id, equal);
        equal
    }

    /// `read` with the decompression the page may still spend, its work charged; `None`: no room
    /// is left, the call is cancelled, or `read` gave nothing.
    pub fn spend<T>(&mut self, read: impl FnOnce(&mut Work) -> Option<T>) -> Option<T> {
        let room = self.room.saturating_sub(self.charges);
        if room == 0 || self.cancel.is_cancelled() {
            return None;
        }
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        let mut work = Work::new(room);
        let found = read(&mut work);
        let spent = room.saturating_sub(work.left());
        self.charges = self.charges.saturating_add(spent as u64);
        found
    }

    /// A page starts with `room` to spend.
    pub fn start_page(&mut self, room: u64) {
        self.room = room;
        self.charges = 0;
    }

    /// What the page's reads spent, taken.
    pub fn take_charges(&mut self) -> u64 {
        std::mem::take(&mut self.charges)
    }

    /// The notes of the page's images, taken.
    pub fn take_notes(&mut self) -> Vec<(&'static str, String)> {
        std::mem::take(&mut self.notes)
    }

    /// The colour space of `image`, a JPEG 2000 image XObject without `/ColorSpace`, by its
    /// data; `None` for one that is not drawn, noted once.
    fn own(&mut self, doc: &Document, image: &Image) -> Option<(ObjId, Arc<ColorSpace>)> {
        let Src::Value(value) = &image.dict else {
            return None;
        };
        let id = value.id()?;
        if let Some(known) = self.own.get(&id) {
            return Some((id, known.as_ref()?.at(image)));
        }
        if self.cancel.is_cancelled() {
            return None;
        }
        let room = self.room.saturating_sub(self.charges);
        let (found, charge) = if room == 0 {
            let text = "no room left in the decompression bytes of the call".to_string();
            (Err((crate::pages::LIMIT, text)), 0)
        } else {
            crate::jpx::read(doc, image, room)
        };
        self.charges = self.charges.saturating_add(charge);
        let own = found.map_err(|(code, text)| {
            self.notes.push((
                code,
                format!(
                    "JPEG 2000 image {} {} without /ColorSpace: its colour is not read, no ink or \
                     space of it is listed: {text}",
                    id.num, id.r#gen
                ),
            ));
        });
        let own = self.own.entry(id).or_insert(own.ok());
        Some((id, own.as_ref()?.at(image)))
    }

    /// The profile objects not compared for want of room in the call.
    pub fn skipped(&self) -> usize {
        self.skipped.len()
    }

    /// Profile `id` equals the intent's (D1 (g)): the same object, or the same length and SHA-256
    /// of the decompressed bytes by `Document::profile_key`. No intent, a profile with no key, or
    /// no room to read one: not equal.
    pub fn equal(&mut self, doc: &Document, id: ObjId) -> bool {
        let Some(intent) = self.profile else {
            return false;
        };
        let own = match self.key {
            Some(key) => key,
            None => match self.read(doc, intent) {
                Some(key) => {
                    self.key = Some(key);
                    key
                }
                None => return self.skip(id),
            },
        };
        let Some(own) = own else {
            return false;
        };
        if id == intent {
            return true;
        }
        if let Some(&known) = self.memo.get(&id) {
            return known;
        }
        let Some(key) = self.read(doc, id) else {
            return self.skip(id);
        };
        let equal = key == Some(own);
        self.memo.insert(id, equal);
        equal
    }

    /// The key of `id`, charged; `None`: no room left on the page, or the call is cancelled.
    fn read(&mut self, doc: &Document, id: ObjId) -> Option<Option<ProfileKey>> {
        if let Some(&known) = self.keys.get(&id) {
            return Some(known);
        }
        if self.charges >= self.room || self.cancel.is_cancelled() {
            return None;
        }
        let key = match doc.profile_key(id, PROFILE_BUDGET) {
            Ok(Some(key)) => {
                self.charges = self.charges.saturating_add(key.0 as u64);
                Some(key)
            }
            Ok(None) => {
                self.charges = self.charges.saturating_add(PROFILE_BUDGET as u64);
                None
            }
            Err(_) => None,
        };
        self.keys.insert(id, key);
        Some(key)
    }

    /// `id` not compared for want of room: not equal, counted once.
    fn skip(&mut self, id: ObjId) -> bool {
        if let std::collections::btree_map::Entry::Vacant(entry) = self.memo.entry(id) {
            entry.insert(false);
            self.skipped.insert(id);
        }
        false
    }
}

/// Whether a paint uses the fill colour and the stroke colour of its state.
pub(crate) fn sides(paint: &Paint<'_>) -> (bool, bool) {
    match &paint.kind {
        PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
        PaintKind::Text { font, .. } if font.type3.is_none() => {
            let render = paint.state.text.render;
            (
                matches!(render, 0 | 2 | 4 | 6),
                matches!(render, 1 | 2 | 5 | 6),
            )
        }
        PaintKind::Image(image) => (image.masks.stencil, false),
        _ => (false, false),
    }
}

/// The records of a page that mean lost content ([`ifpdf_model::is_loss`]): their reasons and the
/// text of the first.
#[derive(Default)]
pub struct Lost {
    reasons: BTreeSet<&'static str>,
    first: String,
}

impl Lost {
    fn add(&mut self, reason: &'static str, text: &str) {
        if self.reasons.is_empty() {
            self.first = text.to_string();
        }
        self.reasons.insert(reason);
    }

    /// The text of the page's note; `None` where nothing is lost.
    pub fn note(&self) -> Option<String> {
        if self.reasons.is_empty() {
            return None;
        }
        let reasons: Vec<&str> = self.reasons.iter().copied().collect();
        Some(format!(
            "content is lost or cannot be read ({}); the first: {}",
            reasons.join(", "),
            self.first
        ))
    }
}

/// The text of an inline image painted with fewer data than its samples, which only a render's
/// `Rendered::repaired` tells beside it.
const SHORT_DATA: &str = "inline image: its data is shorter than its W·H samples";

/// Census sink of one page.
pub struct Census<'d> {
    pub reader: Reader<'d>,
    masks: usize,
    annotations: usize,
    hidden: usize,
    /// What the page leaves out of its file's content.
    pub lost: Lost,
    pub facts: Facts,
    /// The spaces known by address, for every list of the run.
    held: Held,
    /// The end of the lists ([`Held::ended`]) is told.
    cut: bool,
    /// The end of the comparisons of the bases ([`Held::same`]) is told.
    uncompared: bool,
    /// Those of `held` whose names are in `painted` of the page, by address and by which names: a
    /// space marks others in another place.
    seen: BTreeSet<(usize, Names)>,
    fonts: BTreeMap<usize, (Arc<Font>, FontKey)>,
    /// The screening of the call, lent for the page.
    pub screen: Option<crate::screen::Screen>,
    /// The layer inks of the call, lent for the page.
    pub layered: Option<crate::layered::Layered>,
    /// The forms of the call, lent for the page.
    pub forms: Option<crate::forms::Forms<'d>>,
    /// The ink values of the call, lent for the page; they read by `intent`.
    pub values: Option<crate::values::Values>,
    /// The output intent of the call, lent for the page.
    pub intent: Option<Intent>,
    /// The last image painted with the space of its data.
    own: Option<(ObjId, Arc<Image>)>,
    /// Where a painting stands by the output intent's profile.
    place: Tracker,
    /// The budget of the texts of the call, lent for the page; without it the lists of the run are
    /// not kept, and no text is spelled.
    pub texts: Option<Texts>,
    /// The images of the earlier pages, lent to be read: the texts of one listed already are
    /// neither paid nor spelled (D2).
    pub listed: BTreeMap<ObjId, ImageAcc>,
}

impl<'d> Census<'d> {
    pub fn new(reader: Reader<'d>) -> Census<'d> {
        Census {
            reader,
            masks: 0,
            annotations: 0,
            hidden: 0,
            lost: Lost::default(),
            facts: Facts::default(),
            held: Held::default(),
            cut: false,
            uncompared: false,
            seen: BTreeSet::new(),
            fonts: BTreeMap::new(),
            screen: None,
            layered: None,
            forms: None,
            values: None,
            intent: None,
            own: None,
            place: Tracker::new(Compare::Intent),
            texts: None,
            listed: BTreeMap::new(),
        }
    }

    fn context(&self) -> Context {
        if self.masks > 0 {
            Context::Smask
        } else if self.annotations > 0 {
            Context::Annotation
        } else {
            Context::Page
        }
    }

    /// The family of a fill or stroke colour by R5: a shading — its space, an uncoloured tiling
    /// pattern — the base, a coloured tiling pattern — nothing.
    fn color(&mut self, color: &Color<'_>, context: Context) {
        match &color.pattern {
            Some(pattern) => match &pattern.shading {
                Some((space, _)) => self.family(space, context),
                None if pattern.uncolored => self.family(&color.space, context),
                None => {}
            },
            None => {
                if !matches!(*color.space, ColorSpace::Pattern { .. }) {
                    self.family(&color.space, context);
                }
            }
        }
    }

    /// The entry of `spaces` and, for `ICCBased`, of `profiles`: the one place both are made, so
    /// the two lists agree.
    fn family(&mut self, space: &ColorSpace, context: Context) {
        if let Some((family, components)) = family(space) {
            self.facts.spaces.insert((family, components, context));
            if let Some(id) = profile(space) {
                self.facts.profiles.insert((id, components, context));
            }
        }
    }

    /// The inks of a painting into `painted`, the names once per held space and place.
    fn painted(&mut self, painted: &Painted<'_>) {
        self.facts.process |= painted.mode;
        for painted in painted.spaces.iter().flatten() {
            // The cells of a pattern give the process inks of its colour.
            if !painted.cell {
                self.facts.process |= painted.marks.process;
            }
            let which = painted.marks.names;
            if which == Names::None {
                continue;
            }
            if let Some(hold) = painted.hold {
                let key = (Arc::as_ptr(hold) as usize, which);
                if !self.seen.insert(key) {
                    continue;
                }
            }
            crate::place::names(painted.space, which, &mut self.facts.painted);
        }
    }

    /// Installed space (the source of an ink definition): the address — in `set`; the Separation
    /// base of Indexed and Pattern and Separation of an inline image — in `bases` without repeats
    /// by content. A kept space is taken once; one that is not ([`Held`]) goes the way of an
    /// inline image's, by value: its address tells nothing. Past the bound of [`Held::same`] a
    /// base that would have to be compared is left out, by a note.
    fn track(&mut self, space: &ColorSpace, hold: Option<&Arc<ColorSpace>>, inline: bool) {
        // Nothing below reads another space, and `/DeviceRGB cs` gives a new `Arc` for each operator.
        if !named(space) {
            return;
        }
        let Some((_, hold)) = self.held.know(space, hold) else {
            self.cut();
            return;
        };
        if hold.is_some_and(|hold| !self.held.install(hold, inline)) {
            return;
        }
        self.facts.devicen.track(space);
        let base = match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                Some(&**base)
            }
            ColorSpace::Separation { .. } if inline || hold.is_none() => Some(space),
            _ => None,
        };
        if let Some(base @ ColorSpace::Separation { name, .. }) = base {
            let address = hold.map(|hold| (std::ptr::from_ref(base) as usize, hold));
            let list = self.facts.bases.entry(name.clone()).or_default();
            // Repeat — by address (the space is kept) and consecutively by content (inline images).
            let repeated = match address {
                Some((address, _)) if self.facts.base_addresses.contains_key(&address) => {
                    Some(true)
                }
                _ => (list.last()).map_or(Some(false), |last| self.held.same(last, base)),
            };
            if repeated.is_none() && !std::mem::replace(&mut self.uncompared, true) {
                self.reader.note(
                    crate::pages::LIMIT,
                    format!(
                        "inks: the Separation bases of the page (Indexed, Pattern, inline images) take over {HELD} steps to compare: those not compared are left out, and the definition source is taken from the others"
                    ),
                );
            }
            if repeated == Some(false) {
                if list.len() >= BASES_PER_NAME {
                    self.facts.bases_limited = true;
                } else {
                    list.push(base.clone());
                    if let Some((address, hold)) = address {
                        self.facts.base_addresses.insert(address, hold.clone());
                    }
                }
            }
        }
        // `set` is read only by the first registrations of Separation.
        if !inline
            && matches!(space, ColorSpace::Separation { .. })
            && let Some(hold) = hold
        {
            let address = std::ptr::from_ref(space) as usize;
            self.facts.set.insert(address, hold.clone());
        }
    }

    /// The inks a painting marks, for the lists that take it: `painted` and the screening a visible
    /// one, the layer inks one a region draws; none in a soft mask or in hidden glyph content.
    fn marks<'p>(&mut self, paint: &'p Paint<'_>) -> Option<Painted<'p>> {
        let layered = self.layered.is_some() && paint.layers.is_some_and(|layers| layers.drawn);
        if self.masks > 0 || self.hidden > 0 || !(paint.visible || layered) {
            return None;
        }
        let mut ask = Asked {
            doc: self.reader.doc,
            intent: self.intent.as_mut(),
            held: &mut self.held,
        };
        let marks = crate::place::painted(paint, self.place.around(), &mut ask);
        if self.held.ended {
            self.cut();
        }
        marks
    }

    /// The lists of the run end here: one note of the page, and one of the call for the layer inks,
    /// whose run can be the one that gives no notes.
    fn cut(&mut self) {
        if std::mem::replace(&mut self.cut, true) {
            return;
        }
        self.reader.note(
            crate::pages::LIMIT,
            format!(
                "inks: the colour spaces of the page hold over {HELD} names, and those past them were gone through for as many again, a long name counted once more for each {NAME_BYTES} bytes; `painted`, the screening, the layer inks, the mixing hints and the definitions lack what further spaces of more than one short name give"
            ),
        );
        if let Some(layered) = self.layered.as_mut() {
            layered.cut();
        }
    }

    fn font(&mut self, font: &Arc<Font>, context: Context) {
        // The font of a `Tf` whose name is not found is no font of the document.
        if font.stands_in() {
            return;
        }
        let address = Arc::as_ptr(font) as usize;
        let key = match self.fonts.get(&address) {
            Some((_, key)) => key.clone(),
            None => {
                let key = font_key(&mut self.reader, font);
                self.fonts.insert(address, (font.clone(), key.clone()));
                key
            }
        };
        self.facts.fonts.entry(key).or_default().insert(context);
    }

    fn image(&mut self, image: &Image, context: Context) {
        let Src::Value(value) = &image.dict else {
            return;
        };
        let Some(id) = value.id() else {
            return;
        };
        let known = self.listed.get(&id).is_some_and(|found| found.as_image);
        let texts = self.texts.as_mut().filter(|_| !known);
        if !self.facts.images.contains_key(&id) {
            let (facts, masks) = image_facts(&mut self.reader, value, image, texts);
            self.facts.images.insert(id, facts);
            for (mask, role) in masks {
                self.mask(mask, role);
            }
        } else if let Some(found) = self.facts.images.get_mut(&id)
            && !found.as_image
        {
            // The object was already a mask: fields — by the role `image`.
            found.fields = fields(&mut self.reader, value, Some(image), texts);
            found.as_image = true;
        }
        let Some(found) = self.facts.images.get_mut(&id) else {
            return;
        };
        found.roles.insert(Role::Image);
        found.contexts.insert(context);
        let masks = found.masks.clone();
        for mask in masks {
            if let Some(entry) = self.facts.images.get_mut(&mask) {
                entry.contexts.insert(context);
            }
        }
    }

    /// Mask object of a painted image.
    fn mask(&mut self, id: ObjId, role: Role) {
        if !self.facts.images.contains_key(&id) {
            let fields = match self.reader.doc.value(id) {
                Ok(Some(value)) if value.stream().is_some() => {
                    let known = self.listed.contains_key(&id);
                    let texts = self.texts.as_mut().filter(|_| !known);
                    fields(&mut self.reader, &value, None, texts)
                }
                Ok(_) => {
                    self.reader.note(
                        VALUE,
                        format!("image mask {} {}: not a stream", id.num, id.r#gen),
                    );
                    empty_fields()
                }
                Err(error) => {
                    self.reader.note(
                        error.code(),
                        format!("image mask {} {}: {error}", id.num, id.r#gen),
                    );
                    empty_fields()
                }
            };
            self.facts.images.insert(
                id,
                ImageFacts {
                    roles: BTreeSet::new(),
                    fields,
                    as_image: false,
                    contexts: BTreeSet::new(),
                    masks: Vec::new(),
                },
            );
        }
        if let Some(entry) = self.facts.images.get_mut(&id) {
            entry.roles.insert(role);
        }
    }
}

impl ifpdf_content::Sink for Census<'_> {
    fn omitted(&mut self, record: ifpdf_content::Omitted) {
        if ifpdf_model::is_loss(record.reason) {
            self.lost.add(record.reason, &record.text);
        }
    }

    /// A form region: its entries are read at the event, its `raw` values do not outlive it.
    ///
    fn form_region(&mut self, region: &ifpdf_content::FormRegion<'_>) {
        let Some(forms) = self.forms.as_mut() else {
            return;
        };
        let Scope::Form {
            form, matrix, bbox, ..
        } = region.scope
        else {
            return;
        };
        let doc = self.reader.doc;
        let oc = region.oc.iter().map(|oc| forms.entry(doc, oc)).collect();
        forms.region(crate::forms::Record {
            id: form.id(),
            matrix: matrix.exact,
            bbox: [bbox.left, bbox.bottom, bbox.right, bbox.top],
            piece_info: form
                .dict()
                .is_some_and(|dict| dict.get(b"PieceInfo").is_some()),
            number: region.number,
            skipped: region.skipped,
            visible: region.visible,
            oc,
        });
    }

    fn oc_mark(&mut self, oc: Option<ifpdf_content::OcValue<'_>>) {
        let doc = self.reader.doc;
        if let Some(forms) = self.forms.as_mut() {
            let entry = oc.map(|oc| forms.entry(doc, &oc));
            forms.mark(entry);
        }
    }

    fn oc_unmark(&mut self) {
        if let Some(forms) = self.forms.as_mut() {
            forms.unmark();
        }
    }
    /// `cs`/`CS`: an installed space — in hidden content too.
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        match op.name {
            b"cs" => self.track(&op.state.fill.space, Some(&op.state.fill.space), false),
            b"CS" => self.track(&op.state.stroke.space, Some(&op.state.stroke.space), false),
            _ => {}
        }
        if self.masks == 0
            && let Some(values) = self.values.as_mut()
        {
            values.operator(op);
        }
        Flow::Continue
    }

    /// The word of an inherited state for the ink lists and for the ink values; a soft mask gives
    /// no fact.
    fn inherited(&mut self, scope: &Scope<'_>, state: &GState<'_>) -> u128 {
        if self.masks > 0 || matches!(scope, Scope::SoftMask { .. }) {
            return 0;
        }
        let doc = self.reader.doc;
        let around = self.place.inside(doc, self.intent.as_mut(), scope);
        let word = crate::place::inherited(around, state);
        match (self.values.as_mut(), self.intent.as_mut()) {
            (Some(values), Some(intent)) => word | values.word(doc, intent, scope, state),
            _ => word,
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.place
            .enter(self.reader.doc, self.intent.as_mut(), scope);
        if let (Some(values), Some(intent)) = (self.values.as_mut(), self.intent.as_mut()) {
            values.enter(self.reader.doc, intent, scope);
        }
        if let Some(forms) = self.forms.as_mut() {
            forms.enter(match scope {
                Scope::Page { .. } => crate::forms::Kind::Page,
                Scope::Form { .. } => crate::forms::Kind::Form,
                Scope::Pattern { .. } => crate::forms::Kind::Pattern,
                Scope::Glyph { .. } => crate::forms::Kind::Glyph,
                Scope::SoftMask { .. } => crate::forms::Kind::SoftMask,
                Scope::Annotation { .. } => crate::forms::Kind::Annotation,
            });
        }
        match scope {
            Scope::SoftMask { .. } => self.masks += 1,
            Scope::Annotation { .. } => self.annotations += 1,
            Scope::Glyph { render: 3 | 7, .. } => self.hidden += 1,
            Scope::Pattern { .. } => {
                if let Some(screen) = self.screen.as_mut() {
                    screen.enter_cell();
                }
            }
            _ => {}
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.place.leave();
        if let Some(values) = self.values.as_mut() {
            values.leave();
        }
        if let Some(forms) = self.forms.as_mut() {
            forms.leave();
        }
        match scope {
            Scope::SoftMask { .. } => self.masks = self.masks.saturating_sub(1),
            Scope::Annotation { .. } => self.annotations = self.annotations.saturating_sub(1),
            Scope::Glyph { render: 3 | 7, .. } => self.hidden = self.hidden.saturating_sub(1),
            Scope::Pattern { .. } => {
                if let Some(screen) = self.screen.as_mut() {
                    screen.leave_cell();
                }
            }
            _ => {}
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        // The one place that gives a JPEG 2000 image the space of its data: every reader of the
        // paint below takes it as the space of the dictionary. The list of images tells what
        // the dictionary says.
        let listed = paint;
        if let PaintKind::Image(image) = &paint.kind
            && image.short_data
            && paint.visible
        {
            self.lost.add("image_data", SHORT_DATA);
        }
        let own = match &paint.kind {
            PaintKind::Image(image) if image.space.is_none() && !image.masks.stencil => {
                self.own(image)
            }
            _ => None,
        };
        let drawn = own.as_deref().map(|image| Paint {
            kind: PaintKind::Image(image),
            state: paint.state,
            visible: paint.visible,
            spans: paint.spans,
            resources: paint.resources,
            layers: paint.layers,
            default_in_mask: paint.default_in_mask,
        });
        self.painted_as(drawn.as_ref().unwrap_or(listed), listed)
    }
}

impl Census<'_> {
    /// The image of a paint with the space of its data, for a JPEG 2000 image XObject without
    /// `/ColorSpace`; the one of the last such paint while object and space stay.
    fn own(&mut self, image: &Image) -> Option<Arc<Image>> {
        let (id, space) = self.intent.as_mut()?.own(self.reader.doc, image)?;
        if let Some((last, image)) = &self.own
            && *last == id
            && (image.space.as_ref()).is_some_and(|held| Arc::ptr_eq(held, &space))
        {
            return Some(image.clone());
        }
        let mut image = image.clone();
        image.space = Some(space);
        let image = Arc::new(image);
        self.own = Some((id, image.clone()));
        Some(image)
    }

    /// The readers of `paint`; `listed` is the paint as the dictionary tells it.
    fn painted_as(&mut self, paint: &Paint<'_>, listed: &Paint<'_>) -> Flow {
        match &paint.kind {
            PaintKind::Image(image) => {
                if let Some(space) = &image.space {
                    self.track(space, image.held_space(), image.inline());
                }
            }
            PaintKind::Shading { space, .. } => self.track(space, Some(space), false),
            _ => {}
        }
        for color in [&paint.state.fill, &paint.state.stroke] {
            if let Some(pattern) = &color.pattern
                && let Some((space, _)) = &pattern.shading
            {
                self.track(space, Some(space), false);
            }
        }
        // The inks the paint marks, once for the three lists.
        let marks = self.marks(paint);
        // The layer inks count a paint whatever its print state, by the screening's rule: not
        // in a soft mask, not hidden glyph content, not in a region whose paints are off.
        //
        if let Some(marks) = &marks
            && let Some(layers) = paint.layers.filter(|layers| layers.drawn)
            && let Some(layered) = self.layered.as_mut()
        {
            layered.paint(marks, layers.groups);
        }
        // The ink values: hidden paints too, for the inks the content sets.
        if self.masks == 0
            && let (Some(values), Some(intent)) = (self.values.as_mut(), self.intent.as_mut())
        {
            values.paint(self.reader.doc, intent, paint, self.hidden > 0);
        }
        if !paint.visible {
            return Flow::Continue;
        }
        // A counted event of the screening: not in a soft mask, not hidden glyph content.
        //
        if let (Some(marks), Some(screen), Some(texts)) =
            (&marks, self.screen.as_mut(), self.texts.as_mut())
        {
            screen.paint(&mut self.reader, paint, marks, texts);
        }
        if let Some(marks) = &marks {
            self.painted(marks);
        }
        let context = self.context();
        let hidden = self.hidden > 0;
        let state = paint.state;
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                if hidden {
                    return Flow::Continue;
                }
                if fill.is_some() {
                    self.color(&state.fill, context);
                }
                if *stroke {
                    self.color(&state.stroke, context);
                }
            }
            PaintKind::Text { font, .. } => {
                self.font(font, context);
                if hidden || font.type3.is_some() {
                    return Flow::Continue;
                }
                let render = state.text.render;
                if matches!(render, 0 | 2 | 4 | 6) {
                    self.color(&state.fill, context);
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    self.color(&state.stroke, context);
                }
            }
            PaintKind::Image(image) => {
                if hidden {
                    return Flow::Continue;
                }
                if image.masks.stencil {
                    self.color(&state.fill, context);
                } else if let Some(space) = &image.space {
                    self.family(space, context);
                }
                if let PaintKind::Image(image) = &listed.kind {
                    self.image(image, context);
                }
            }
            PaintKind::Shading { space, .. } => {
                if hidden {
                    return Flow::Continue;
                }
                self.family(space, context);
            }
        }
        Flow::Continue
    }
}

/// What the marks of a painting ask of the census.
struct Asked<'x> {
    doc: &'x Document,
    intent: Option<&'x mut Intent>,
    held: &'x mut Held,
}

impl crate::place::Ask for Asked<'_> {
    fn know<'p>(
        &mut self,
        space: &ColorSpace,
        hold: Option<&'p Arc<ColorSpace>>,
    ) -> (Leaf, Option<&'p Arc<ColorSpace>>) {
        if !named(space) {
            return (crate::place::leaf(space), None);
        }
        // A space whose names are not gone through gives no ink: the lists have ended.
        (self.held.know(space, hold)).unwrap_or((Leaf::Nothing, None))
    }

    fn equal(&mut self, space: &ColorSpace) -> bool {
        match (icc4(space), self.intent.as_deref_mut()) {
            (Some(Some(profile)), Some(intent)) => intent.equal(self.doc, profile),
            _ => false,
        }
    }
}

/// Family and component count by R5: Indexed and Pattern — the base; Separation and DeviceN —
/// nothing (their names are inks).
pub fn family(space: &ColorSpace) -> Option<(&'static str, u32)> {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => family(base),
        ColorSpace::Pattern { base: None }
        | ColorSpace::Separation { .. }
        | ColorSpace::DeviceN { .. } => None,
        other => Some((other.family(), other.components() as u32)),
    }
}

/// The profile object of an `ICCBased` space, Indexed and Pattern expanded to the base as by
/// [`family`]; the alternates are not walked. A profile with no object number is skipped: a
/// stream is always an indirect object (ISO 32000-2, 7.3.8.1).
fn profile(space: &ColorSpace) -> Option<ObjId> {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
            profile(base)
        }
        ColorSpace::IccBased {
            profile: Src::Value(value),
            ..
        } => value.id(),
        _ => None,
    }
}

/// The space has ink names: Separation, DeviceN — themselves or as a base.
pub(crate) fn named(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => true,
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => named(base),
        _ => false,
    }
}

/// Painted inks of a space by the plate rule of the interpreter (R3): process — `process` (a
/// `/Components` name of a CMYK `/Process` of an NChannel is the ink of its place); Separation
/// `All` or DeviceN of a single `All` — `all`; prefixes `None` — not inks; the rest, `All`
/// among several names included, — `spot`.
pub fn inks(space: &ColorSpace, out: &mut BTreeSet<(InkKind, Vec<u8>)>) {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
            inks(base, out);
        }
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } if space.is_all() => {
            out.insert((InkKind::All, b"All".to_vec()));
        }
        ColorSpace::Separation { name, .. } => ink(name.as_bytes(), out),
        ColorSpace::DeviceN { names, .. } => {
            for (index, name) in names.iter().enumerate() {
                // A `/Components` name of a CMYK `/Process` is the process ink of its
                // place (ISO 32000-2 §8.6.6.5): one rule with render.
                match space.process_plane(index) {
                    Some(plane) => ink(PROCESS_NAMES.get(plane).copied().unwrap_or(b""), out),
                    None => ink(name.as_bytes(), out),
                }
            }
        }
        _ => {}
    }
}

fn ink(name: &[u8], out: &mut BTreeSet<(InkKind, Vec<u8>)>) {
    let kind = if process(name) {
        InkKind::Process
    } else if no_ink(name) {
        return;
    } else {
        InkKind::Spot
    };
    out.insert((kind, name.to_vec()));
}

/// Font fields (R6).
fn font_key(reader: &mut Reader<'_>, font: &Font) -> FontKey {
    let value = &font.value;
    let what = "font";
    let subtype = reader.name(value, b"Subtype", what);
    let name_key: &[u8] = if font.kind == FontKind::Type3 {
        b"Name"
    } else {
        b"BaseFont"
    };
    let name = reader.name(value, name_key, what);
    let (descendant, holder) = if font.kind == FontKind::Type0 {
        match reader.get(value, b"DescendantFonts", what) {
            Some(array) => match array.item(0).and_then(|first| reader.deref(first, what)) {
                Some(first) => (
                    reader.name(&first, b"Subtype", "Type0 descendant"),
                    Some(first),
                ),
                None => (None, None),
            },
            None => (None, None),
        }
    } else {
        (None, Some(value.clone()))
    };
    let program = holder.and_then(|holder| program(reader, &holder));
    let subset = (name.as_ref()).is_some_and(|name| text::subset(name.as_bytes()));
    FontKey {
        object: value.id().map(|id| (id.num, id.r#gen)),
        name,
        subtype,
        descendant,
        program,
        embedded: font.embedded,
        subset,
        substitute: font
            .substitute
            .and_then(ifpdf_content::Substitute::file)
            .map(str::to_string),
        cmap: font.cmap.as_ref().map(|cmap| match cmap {
            ifpdf_content::CMapKind::IdentityH => Name::new(*b"Identity-H"),
            ifpdf_content::CMapKind::IdentityV => Name::new(*b"Identity-V"),
            ifpdf_content::CMapKind::Predefined(name) => name.clone(),
            ifpdf_content::CMapKind::Stream => Name::new(*b"stream"),
        }),
    }
}

/// Kind of the program in the descriptor: `FontFile` — `Type1`, `FontFile2` — `TrueType`,
/// `FontFile3` — its `/Subtype`.
fn program(reader: &mut Reader<'_>, font: &Value) -> Option<Name> {
    let what = "font descriptor";
    let descriptor = reader.get(font, b"FontDescriptor", what)?;
    if descriptor.dict().is_none() {
        reader.note(VALUE, format!("{what}: not a dictionary"));
        return None;
    }
    if reader.get(&descriptor, b"FontFile", what).is_some() {
        return Some(Name::new(*b"Type1"));
    }
    if reader.get(&descriptor, b"FontFile2", what).is_some() {
        return Some(Name::new(*b"TrueType"));
    }
    let file = reader.get(&descriptor, b"FontFile3", what)?;
    reader.name(&file, b"Subtype", "FontFile3")
}

fn empty_fields() -> ImageFields {
    ImageFields {
        width: None,
        height: None,
        bits: None,
        space: None,
        image_mask: false,
    }
}

/// Painted image XObject: fields and masks (`/SMask`, `/Mask` stream) with roles.
fn image_facts(
    reader: &mut Reader<'_>,
    value: &Value,
    image: &Image,
    texts: Option<&mut Texts>,
) -> (ImageFacts, Vec<(ObjId, Role)>) {
    let fields = fields(reader, value, Some(image), texts);
    let mut masks = Vec::new();
    {
        for (key, role) in [(b"SMask".as_slice(), Role::Smask), (b"Mask", Role::Mask)] {
            let Some(found) = value.key(key) else {
                continue;
            };
            match found.object() {
                Some(Object::Ref(id)) => masks.push((*id, role)),
                // `/Mask` as an array — a colour-key mask, it has no object of its own.
                Some(Object::Array(_)) if role == Role::Mask => {}
                _ => reader.note(
                    VALUE,
                    format!(
                        "image /{} {}: not a reference to a stream",
                        String::from_utf8_lossy(key),
                        crate::read::object(value.holder())
                    ),
                ),
            }
        }
    }
    let facts = ImageFacts {
        roles: BTreeSet::new(),
        fields,
        as_image: true,
        contexts: BTreeSet::new(),
        masks: masks.iter().map(|(id, _)| *id).collect(),
    };
    (facts, masks)
}

/// Image fields: sizes and bits — integers of the dictionary; the space — from the interpreter for
/// the role `image`, for a mask — by the dictionary. Without `texts` the names of the space are
/// neither paid nor spelled.
fn fields(
    reader: &mut Reader<'_>,
    value: &Value,
    image: Option<&Image>,
    texts: Option<&mut Texts>,
) -> ImageFields {
    let what = "image";
    let whole = |reader: &mut Reader<'_>, key: &[u8]| {
        let found = reader.integer(value, key, what)?;
        match u32::try_from(found) {
            Ok(found) => Some(found),
            Err(_) => {
                reader.note(
                    VALUE,
                    format!(
                        "image /{} {}: outside u32",
                        String::from_utf8_lossy(key),
                        crate::read::object(value.holder())
                    ),
                );
                None
            }
        }
    };
    let width = whole(reader, b"Width");
    let height = whole(reader, b"Height");
    let bits = whole(reader, b"BitsPerComponent");
    let image_mask = matches!(
        reader
            .get(value, b"ImageMask", what)
            .as_ref()
            .and_then(Value::object),
        Some(Object::Bool(true))
    );
    let space = match image {
        Some(image) => (image.space.as_deref()).map(|space| space_data(space, texts)),
        None => mask_space(reader, value, texts),
    };
    ImageFields {
        width,
        height,
        bits,
        space,
        image_mask,
    }
}

/// Space of an image of the role `image` (R6).
fn space_data(space: &ColorSpace, texts: Option<&mut Texts>) -> SpaceData {
    let colorants = texts.map_or_else(Vec::new, |texts| texts.colorants(space));
    SpaceData {
        family: space.family().to_string(),
        components: Some(space.components() as u32),
        colorants,
    }
}

/// Space of a mask by the dictionary: the name or the first element of the `/ColorSpace` array,
/// `/N` for ICCBased.
fn mask_space(
    reader: &mut Reader<'_>,
    value: &Value,
    texts: Option<&mut Texts>,
) -> Option<SpaceData> {
    let what = "mask colour space";
    let found = reader.get(value, b"ColorSpace", what)?;
    let (family, rest) = match found.object() {
        Some(Object::Name(name)) => (name.clone(), None),
        Some(Object::Array(items)) => match items.first() {
            Some(Object::Name(name)) => (name.clone(), found.item(1)),
            _ => {
                reader.note(VALUE, format!("{what}: the first element is not a name"));
                return None;
            }
        },
        _ => {
            reader.note(VALUE, format!("{what}: neither a name nor an array"));
            return None;
        }
    };
    let components = match (family.as_bytes(), rest) {
        (b"ICCBased", Some(profile)) => reader.deref(profile, what).and_then(|profile| {
            let n = reader.integer(&profile, b"N", what)?;
            u32::try_from(n).ok()
        }),
        _ => None,
    };
    let family = match texts {
        Some(texts) => texts.name(Kind::Mask, family.as_bytes())?,
        None => String::new(),
    };
    Some(SpaceData {
        family,
        components,
        colorants: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use crate::Request;
    use crate::pages::tests::{paged, report, stream};
    use crate::texts::count::{Kind, take};

    const IMAGE: &str = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8";

    fn same(count: usize, keys: &str) -> Vec<String> {
        vec![keys.to_string(); count]
    }

    /// An image that 20 pages paint is spelled once.
    #[test]
    fn an_image_of_many_pages_is_spelled_once() {
        let names: String = (0..100).map(|at| format!("/Colorant{at:03} ")).collect();
        let doc = paged(
            &same(20, "/Contents 4 0 R /Resources <</XObject <</I 5 0 R>>>>"),
            &[
                (4, stream("", "/I Do")),
                (
                    5,
                    stream(&format!("{IMAGE} /ColorSpace 6 0 R"), &"0".repeat(100)),
                ),
                (
                    6,
                    format!("[/DeviceN [{names}] /DeviceGray 7 0 R]").into_bytes(),
                ),
                (7, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec()),
            ],
        );
        take(Kind::Spelled);
        let report = report(&doc, &Request::default());
        let spelled = take(Kind::Spelled);
        let space = report.data.images[0].space.as_ref().expect("the space");
        assert_eq!(space.colorants.len(), 100);
        assert!(spelled <= 3 * 1_100, "{spelled}");
    }

    /// T2: a font that 20 pages set 20 times each is spelled once.
    #[test]
    fn a_font_of_many_pages_is_spelled_once() {
        let name = "F".repeat(1_000);
        let content = format!("BT {}ET", "/F 9 Tf (a) Tj ".repeat(20));
        let doc = paged(
            &same(20, "/Contents 4 0 R /Resources <</Font <</F 5 0 R>>>>"),
            &[
                (4, stream("", &content)),
                (
                    5,
                    format!("<</Type /Font /Subtype /Type1 /BaseFont /{name}>>").into_bytes(),
                ),
            ],
        );
        take(Kind::Spelled);
        let report = report(&doc, &Request::default());
        let spelled = take(Kind::Spelled);
        assert_eq!(report.data.fonts[0].name.as_deref(), Some(name.as_str()));
        assert!(spelled <= 3 * 1_000, "{spelled}");
    }

    /// T2: the family of the soft mask of an image that 20 pages paint is spelled once.
    #[test]
    fn a_mask_of_many_pages_is_spelled_once() {
        let name = "M".repeat(1_000);
        let doc = paged(
            &same(20, "/Contents 4 0 R /Resources <</XObject <</I 5 0 R>>>>"),
            &[
                (4, stream("", "/I Do")),
                (
                    5,
                    stream(
                        &format!("{IMAGE} /ColorSpace /DeviceGray /SMask 6 0 R"),
                        "0",
                    ),
                ),
                (6, stream(&format!("{IMAGE} /ColorSpace /{name}"), "0")),
            ],
        );
        take(Kind::Spelled);
        let report = report(&doc, &Request::default());
        let spelled = take(Kind::Spelled);
        let mask = report
            .data
            .images
            .iter()
            .find(|image| image.object == "6 0");
        let space = mask
            .and_then(|mask| mask.space.as_ref())
            .expect("the space");
        assert_eq!(space.family, name);
        assert!(spelled <= 3 * 1_000, "{spelled}");
    }

    /// T2, guard: an image that is a mask on page 1 and painted on page 2 has the names of its
    /// space.
    #[test]
    fn a_mask_painted_later_has_its_names() {
        let doc = paged(
            &[
                "/Contents 4 0 R /Resources <</XObject <</I 5 0 R>>>>".to_string(),
                "/Contents 4 0 R /Resources <</XObject <</I 6 0 R>>>>".to_string(),
            ],
            &[
                (4, stream("", "/I Do")),
                (
                    5,
                    stream(&format!("{IMAGE} /ColorSpace /DeviceGray /Mask 6 0 R"), "0"),
                ),
                (6, stream(&format!("{IMAGE} /ColorSpace 7 0 R"), "0")),
                (7, b"[/Separation /Spot /DeviceGray 8 0 R]".to_vec()),
                (8, b"<</FunctionType 2 /Domain [0 1] /N 1>>".to_vec()),
            ],
        );
        let report = report(&doc, &Request::default());
        let image = report
            .data
            .images
            .iter()
            .find(|image| image.object == "6 0");
        let image = image.expect("the image");
        assert_eq!(image.pages, [[1, 2]]);
        let space = image.space.as_ref().expect("the space");
        assert_eq!(space.colorants, ["Spot"]);
    }

    /// T2, guard: the fonts stand by the spelled name: `#80` before a letter, whose byte is less.
    #[test]
    fn fonts_sort_by_the_spelled_name() {
        let font = |name: &str| format!("<</Type /Font /Subtype /Type1 /BaseFont /{name}>>");
        let doc = paged(
            &same(
                1,
                "/Contents 4 0 R /Resources <</Font <</A 5 0 R /B 6 0 R>>>>",
            ),
            &[
                (4, stream("", "BT /A 9 Tf (a) Tj /B 9 Tf (a) Tj ET")),
                (5, font("Letter").into_bytes()),
                (6, font("#80").into_bytes()),
            ],
        );
        let report = report(&doc, &Request::default());
        let names: Vec<_> = report
            .data
            .fonts
            .iter()
            .map(|font| font.name.as_deref())
            .collect();
        assert_eq!(names, [Some("#80"), Some("Letter")]);
    }

    /// T2, guard: a note on a field of an image comes for each page that paints it.
    #[test]
    fn the_notes_of_an_image_come_for_each_page() {
        let image = IMAGE.replace("/Width 1", "/Width 1.0");
        let doc = paged(
            &same(3, "/Contents 4 0 R /Resources <</XObject <</I 5 0 R>>>>"),
            &[
                (4, stream("", "/I Do")),
                (5, stream(&format!("{image} /ColorSpace /DeviceGray"), "0")),
            ],
        );
        let report = report(&doc, &Request::default());
        let pages: Vec<_> = (report.notes.iter())
            .filter(|note| note.text.contains("image: not an integer"))
            .map(|note| note.page)
            .collect();
        assert_eq!(pages, [Some(1), Some(2), Some(3)], "{:?}", report.notes);
    }
}
