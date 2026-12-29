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
use crate::read::{Reader, VALUE};
use crate::screen::{Opm, unmarked};
use crate::text;

/// Font key: the fields of the record except `contexts` and `pages` (R6). The field order is the
/// order of the list: name, object number, the rest.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct FontKey {
    pub name: Option<String>,
    pub object: Option<(u32, u16)>,
    pub subtype: Option<String>,
    pub descendant: Option<String>,
    pub program: Option<String>,
    pub embedded: bool,
    pub subset: bool,
    pub substitute: Option<String>,
    pub cmap: Option<String>,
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
    /// The process inks painted through any other space, as bits in [`PROCESS_NAMES`]
    /// order.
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
    /// Addresses of bases already taken and the `Arc` of an installed space that keeps the address
    /// occupied (inline images give no addresses).
    pub base_addresses: Seen,
    /// Some name has more bases than [`BASES_PER_NAME`]: the extra ones are not taken.
    pub bases_limited: bool,
    /// The DeviceN and NChannel spaces with attributes installed on the page: the sources of the
    /// mixing hints.
    pub devicen: crate::mixing::PageSpaces,
}

/// Bases of one name per page — at most.
pub const BASES_PER_NAME: usize = 256;

/// A space whose names are already in `painted` of the page: the address and the `Arc` that keeps
/// the address occupied (for `sh` — `None`: the space keeps the memory of the shadings of the run).
pub type Seen = BTreeMap<usize, Option<Arc<ColorSpace>>>;

/// The length and the SHA-256 of the bytes of a profile, by `Document::profile_key`.
type ProfileKey = (usize, [u8; 32]);

/// What the pages of a call read beside the drawing, each read within the page's room, and what
/// they keep of it: the output intent's profile, and the colours of JPEG 2000 images without
/// `/ColorSpace`.
///
/// The output intent's profile: the `/DestOutputProfile` of the item at place 0 of
/// `/OutputIntents`, and the memo of the profile objects compared with it, for a call. Each
/// `profile_key` read is charged to the page (D3, step 2): the length read, [`PROFILE_BUDGET`] when
/// no length is reported, 0 for an error before any decompression; a read starts only while the
/// page's charges are below its room and the call's cancel flag is not set.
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

/// An enclosing transparency group whose `/CS` is ICCBased with 4 components: its profile
/// object, and once asked whether it is not the output intent's.
struct Cie {
    profile: Option<ObjId>,
    unequal: bool,
}

/// The blending space of a transparency group of a page or a form: `None` for no such group or
/// no `/CS`; `Some(None)` for a `/CS` that gives no space, which D2 counts as foreign ("a
/// malformed one too"). A `/CS` of `null`, or a reference to a missing object, is no `/CS` (ISO
/// 32000-2 §7.3.9, §7.3.10).
fn group_space<'s>(scope: &'s Scope<'_>, doc: &Document) -> Option<Option<&'s ColorSpace>> {
    let (Scope::Page { group } | Scope::Form { group, .. }) = scope else {
        return None;
    };
    let group = group.filter(|group| group.transparency)?;
    if let Some(space) = group.space.as_deref() {
        return Some(Some(space));
    }
    let found = group.value.key(b"CS")?;
    match ifpdf_model::Resolve::resolve(&mut &*doc, found) {
        Ok(None) => None,
        Ok(Some(value)) if matches!(value.object(), Some(Object::Null)) => None,
        _ => Some(None),
    }
}

/// A CMYK space for D2: DeviceCMYK, CalCMYK, ICCBased with 4 components.
fn cmyk(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => true,
        ColorSpace::IccBased { .. } => space.components() == 4,
        _ => false,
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

/// The profile object of an ICCBased space with 4 components; `None` for another space.
fn icc4(space: &ColorSpace) -> Option<Option<ObjId>> {
    match space {
        ColorSpace::IccBased { profile, .. } if space.components() == 4 => Some(match profile {
            Src::Value(value) => value.id(),
            Src::Inline(_) => None,
        }),
        _ => None,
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
    seen: Seen,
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
    /// The enclosing transparency groups whose `/CS` is not a CMYK space.
    foreign: usize,
    /// The enclosing transparency groups whose `/CS` is ICCBased with 4 components (D2), inner
    /// last; the bottom `asked` ones are asked, `unequal` of them are not the intent's.
    cie: Vec<Cie>,
    asked: usize,
    unequal: usize,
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
            seen: Seen::new(),
            fonts: BTreeMap::new(),
            screen: None,
            layered: None,
            forms: None,
            values: None,
            intent: None,
            own: None,
            foreign: 0,
            cie: Vec::new(),
            asked: 0,
            unequal: 0,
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

    /// Colour of a fill or stroke by R5: a shading — its space, an uncoloured tiling pattern — the
    /// base, a coloured tiling pattern — nothing. `unmarked`: the process components the colour
    /// leaves unmarked. An uncoloured pattern gives the names of a named base only: its cells'
    /// paints give the process inks (step 3).
    fn color(&mut self, color: &Color<'_>, context: Context, unmarked: u8) {
        match &color.pattern {
            Some(pattern) => match &pattern.shading {
                Some((space, _)) => self.space(space, Some(space), context, 0),
                None if pattern.uncolored => {
                    if let ColorSpace::Pattern { base: Some(base) } = &*color.space {
                        self.family(base, context);
                        if named(&color.space) {
                            self.painted(&color.space, Some(&color.space), context, 0);
                        }
                    }
                }
                None => {}
            },
            None => {
                if !matches!(*color.space, ColorSpace::Pattern { .. }) {
                    self.space(&color.space, Some(&color.space), context, unmarked);
                }
            }
        }
    }

    /// Drawing space: the family (R5) and the painted inks (R3).
    fn space(
        &mut self,
        space: &ColorSpace,
        hold: Option<&Arc<ColorSpace>>,
        context: Context,
        unmarked: u8,
    ) {
        self.family(space, context);
        self.painted(space, hold, context, unmarked);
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

    /// Ink names of a space into `painted`, once per space per page; in a soft mask group inks are
    /// not painted. Any other space gives its process inks without `unmarked`.
    fn painted(
        &mut self,
        space: &ColorSpace,
        hold: Option<&Arc<ColorSpace>>,
        context: Context,
        unmarked: u8,
    ) {
        if context == Context::Smask {
            return;
        }
        if !named(space) {
            self.facts.process |= crate::screen::process(space, unmarked);
            return;
        }
        let address = std::ptr::from_ref(space) as usize;
        if self.seen.contains_key(&address) {
            return;
        }
        self.seen.insert(address, hold.cloned());
        inks(space, &mut self.facts.painted);
    }

    /// Installed space (the source of an ink definition): the address — in `set`; the
    /// Separation base of Indexed and Pattern and Separation of an inline image — in `bases`
    /// without repeats by content.
    fn track(&mut self, space: &ColorSpace, hold: Option<&Arc<ColorSpace>>, inline: bool) {
        self.facts.devicen.track(space);
        let base = match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                Some(&**base)
            }
            ColorSpace::Separation { .. } if inline => Some(space),
            _ => None,
        };
        if let Some(base @ ColorSpace::Separation { name, .. }) = base {
            let address = hold.map(|_| std::ptr::from_ref(base) as usize);
            let list = self.facts.bases.entry(name.clone()).or_default();
            // Repeat — by address (the space is kept) and consecutively by content (inline images).
            let repeated = address
                .is_some_and(|address| self.facts.base_addresses.contains_key(&address))
                || list.last().is_some_and(|last| last.same(base));
            if !repeated {
                if list.len() >= BASES_PER_NAME {
                    self.facts.bases_limited = true;
                } else {
                    list.push(base.clone());
                    if let Some(address) = address {
                        self.facts.base_addresses.insert(address, hold.cloned());
                    }
                }
            }
        }
        // The address is kept only for Separation: `set` is read only by the first registrations of
        // Separation, while `/DeviceRGB cs` gives a new `Arc` for each operator.
        //
        if !inline && matches!(space, ColorSpace::Separation { .. }) {
            let address = std::ptr::from_ref(space) as usize;
            self.facts
                .set
                .entry(address)
                .or_insert_with(|| hold.cloned());
        }
    }

    /// The process components the fill and the stroke of `paint` leave unmarked: computed for
    /// a paint some list takes, and for the sides it uses.
    fn opm(&mut self, paint: &Paint<'_>) -> Opm {
        let layered = self.layered.is_some() && paint.layers.is_some_and(|layers| layers.drawn);
        if self.masks > 0 || self.hidden > 0 || !(paint.visible || layered) {
            return Opm::default();
        }
        let state = paint.state;
        let (fill, stroke) = sides(paint);
        let overprint = state.overprint;
        let mut opm = Opm::default();
        if fill {
            opm.fill = self.side(&state.fill, overprint.fill, overprint.mode);
        }
        if stroke {
            opm.stroke = self.side(&state.stroke, overprint.stroke, overprint.mode);
        }
        opm
    }

    /// The `unmarked` bits of one side's colour under its overprint flag and the mode.
    fn side(&mut self, color: &Color<'_>, flag: bool, mode: u8) -> u8 {
        let equal = self.equal(color, flag, mode);
        unmarked(color, flag, mode, self.foreign == 0, equal)
    }

    /// An ICCBased colour with 4 components takes D1 (d) (D1 (g), D2): overprint on, `/OPM 1`, no
    /// enclosing group with a `/CS` that is not CMYK, its profile the output intent's, and no
    /// enclosing ICCBased CMYK group with another profile. The groups not asked yet are asked from
    /// the bottom, until one is unequal.
    fn equal(&mut self, color: &Color<'_>, flag: bool, mode: u8) -> bool {
        if color.pattern.is_some() || !flag || mode != 1 || self.foreign != 0 {
            return false;
        }
        let Some(Some(id)) = icc4(&color.space) else {
            return false;
        };
        let doc = self.reader.doc;
        let Some(intent) = self.intent.as_mut() else {
            return false;
        };
        if !intent.equal(doc, id) {
            return false;
        }
        while self.unequal == 0
            && let Some(entry) = self.cie.get_mut(self.asked)
        {
            entry.unequal = match entry.profile {
                Some(profile) => !intent.equal(doc, profile),
                None => true,
            };
            self.asked += 1;
            if entry.unequal {
                self.unequal += 1;
            }
        }
        self.unequal == 0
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
        if !self.facts.images.contains_key(&id) {
            let (facts, masks) = image_facts(&mut self.reader, value, Some(image));
            self.facts.images.insert(id, facts);
            for (mask, role) in masks {
                self.mask(mask, role);
            }
        } else if let Some(found) = self.facts.images.get_mut(&id)
            && !found.as_image
        {
            // The object was already a mask: fields — by the role `image`.
            found.fields = fields(&mut self.reader, value, Some(image));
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
                    fields(&mut self.reader, &value, None)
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

    /// The word of an inherited state for the ink values; a soft mask gives no fact.
    ///
    fn inherited(&mut self, scope: &Scope<'_>, state: &GState<'_>) -> u128 {
        match (self.values.as_mut(), self.intent.as_mut()) {
            (Some(values), Some(intent)) if self.masks == 0 => {
                values.word(self.reader.doc, intent, scope, state)
            }
            _ => 0,
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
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
        if let Some(space) = group_space(scope, self.reader.doc) {
            if !space.is_some_and(cmyk) {
                self.foreign += 1;
            }
            if let Some(profile) = space.and_then(icc4) {
                self.cie.push(Cie {
                    profile,
                    unequal: false,
                });
            }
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
        if let Some(values) = self.values.as_mut() {
            values.leave();
        }
        if let Some(forms) = self.forms.as_mut() {
            forms.leave();
        }
        if let Some(space) = group_space(scope, self.reader.doc) {
            if !space.is_some_and(cmyk) {
                self.foreign = self.foreign.saturating_sub(1);
            }
            if space.and_then(icc4).is_some()
                && let Some(entry) = self.cie.pop()
                && self.cie.len() < self.asked
            {
                self.asked = self.cie.len();
                if entry.unequal {
                    self.unequal = self.unequal.saturating_sub(1);
                }
            }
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
                    self.track(space, Some(space), image.inline());
                }
            }
            PaintKind::Shading { space, .. } => self.track(space, None, false),
            _ => {}
        }
        for color in [&paint.state.fill, &paint.state.stroke] {
            if let Some(pattern) = &color.pattern
                && let Some((space, _)) = &pattern.shading
            {
                self.track(space, Some(space), false);
            }
        }
        // The process components the paint leaves unmarked, once for the three lists.
        //
        let opm = self.opm(paint);
        // The layer inks count a paint whatever its print state, by the screening's rule: not
        // in a soft mask, not hidden glyph content, not in a region whose paints are off.
        //
        if self.masks == 0
            && self.hidden == 0
            && let Some(layers) = paint.layers.filter(|layers| layers.drawn)
            && let Some(layered) = self.layered.as_mut()
        {
            layered.paint(paint, layers.groups, opm);
        }
        // The ink values: hidden paints too, for the inks the content sets.
        if self.masks == 0
            && let (Some(values), Some(intent)) = (self.values.as_mut(), self.intent.as_mut())
        {
            let (hidden, cmyk) = (self.hidden > 0, self.foreign == 0);
            values.paint(self.reader.doc, intent, paint, hidden, cmyk);
        }
        if !paint.visible {
            return Flow::Continue;
        }
        // A counted event of the screening: not in a soft mask, not hidden glyph content.
        //
        if self.masks == 0
            && self.hidden == 0
            && let Some(screen) = self.screen.as_mut()
        {
            screen.paint(&mut self.reader, paint, opm);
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
                    self.color(&state.fill, context, opm.fill);
                }
                if *stroke {
                    self.color(&state.stroke, context, opm.stroke);
                }
            }
            PaintKind::Text { font, .. } => {
                self.font(font, context);
                if hidden || font.type3.is_some() {
                    return Flow::Continue;
                }
                let render = state.text.render;
                if matches!(render, 0 | 2 | 4 | 6) {
                    self.color(&state.fill, context, opm.fill);
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    self.color(&state.stroke, context, opm.stroke);
                }
            }
            PaintKind::Image(image) => {
                if hidden {
                    return Flow::Continue;
                }
                if image.masks.stencil {
                    self.color(&state.fill, context, opm.fill);
                } else if let Some(space) = &image.space {
                    // The space of an inline image is parsed on every `BI`: its address is not kept
                    // (`Seen`), the names — anew.
                    if image.inline() {
                        self.family(space, context);
                        if context != Context::Smask {
                            inks(space, &mut self.facts.painted);
                            self.facts.process |= crate::screen::process(space, 0);
                        }
                    } else {
                        self.space(space, Some(space), context, 0);
                    }
                }
                if let PaintKind::Image(image) = &listed.kind {
                    self.image(image, context);
                }
            }
            PaintKind::Shading { space, .. } => {
                if hidden {
                    return Flow::Continue;
                }
                self.space(space, None, context, 0);
            }
        }
        Flow::Continue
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
    let name = reader.name(value, name_key, what).map(|n| text::name(&n));
    let (descendant, holder) = if font.kind == FontKind::Type0 {
        match reader.get(value, b"DescendantFonts", what) {
            Some(array) => match array.item(0).and_then(|first| reader.deref(first, what)) {
                Some(first) => (
                    reader
                        .name(&first, b"Subtype", "Type0 descendant")
                        .map(|n| text::name(&n)),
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
    let subset = name.as_deref().is_some_and(text::subset);
    FontKey {
        object: value.id().map(|id| (id.num, id.r#gen)),
        name,
        subtype: subtype.map(|n| text::name(&n)),
        descendant,
        program,
        embedded: font.embedded,
        subset,
        substitute: font
            .substitute
            .and_then(ifpdf_content::Substitute::file)
            .map(str::to_string),
        cmap: font.cmap.as_ref().map(|cmap| match cmap {
            ifpdf_content::CMapKind::IdentityH => "Identity-H".to_string(),
            ifpdf_content::CMapKind::IdentityV => "Identity-V".to_string(),
            ifpdf_content::CMapKind::Predefined(name) => text::name(name.as_bytes()),
            ifpdf_content::CMapKind::Stream => "stream".to_string(),
        }),
    }
}

/// Kind of the program in the descriptor: `FontFile` — `Type1`, `FontFile2` — `TrueType`,
/// `FontFile3` — its `/Subtype`.
fn program(reader: &mut Reader<'_>, font: &Value) -> Option<String> {
    let what = "font descriptor";
    let descriptor = reader.get(font, b"FontDescriptor", what)?;
    if descriptor.dict().is_none() {
        reader.note(VALUE, format!("{what}: not a dictionary"));
        return None;
    }
    if reader.get(&descriptor, b"FontFile", what).is_some() {
        return Some("Type1".into());
    }
    if reader.get(&descriptor, b"FontFile2", what).is_some() {
        return Some("TrueType".into());
    }
    let file = reader.get(&descriptor, b"FontFile3", what)?;
    reader
        .name(&file, b"Subtype", "FontFile3")
        .map(|n| text::name(&n))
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
    image: Option<&Image>,
) -> (ImageFacts, Vec<(ObjId, Role)>) {
    let fields = fields(reader, value, image);
    let mut masks = Vec::new();
    if image.is_some() {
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
        as_image: image.is_some(),
        contexts: BTreeSet::new(),
        masks: masks.iter().map(|(id, _)| *id).collect(),
    };
    (facts, masks)
}

/// Image fields: sizes and bits — integers of the dictionary; the space — from the interpreter for
/// the role `image`, for a mask — by the dictionary.
fn fields(reader: &mut Reader<'_>, value: &Value, image: Option<&Image>) -> ImageFields {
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
        Some(image) => image.space.as_deref().map(space_data),
        None => mask_space(reader, value),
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
fn space_data(space: &ColorSpace) -> SpaceData {
    let mut colorants = Vec::new();
    names(space, &mut colorants);
    SpaceData {
        family: space.family().to_string(),
        components: Some(space.components() as u32),
        colorants,
    }
}

fn names(space: &ColorSpace, out: &mut Vec<String>) {
    match space {
        ColorSpace::Indexed { base, .. } => names(base, out),
        ColorSpace::Separation { name, .. } => out.push(text::name(name.as_bytes())),
        ColorSpace::DeviceN { names, .. } => {
            out.extend(names.iter().map(|name| text::name(name.as_bytes())));
        }
        _ => {}
    }
}

/// Space of a mask by the dictionary: the name or the first element of the `/ColorSpace` array,
/// `/N` for ICCBased.
fn mask_space(reader: &mut Reader<'_>, value: &Value) -> Option<SpaceData> {
    let what = "mask colour space";
    let found = reader.get(value, b"ColorSpace", what)?;
    let (family, rest) = match found.object() {
        Some(Object::Name(name)) => (name.as_bytes().to_vec(), None),
        Some(Object::Array(items)) => match items.first() {
            Some(Object::Name(name)) => (name.as_bytes().to_vec(), found.item(1)),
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
    let components = match (family.as_slice(), rest) {
        (b"ICCBased", Some(profile)) => reader.deref(profile, what).and_then(|profile| {
            let n = reader.integer(&profile, b"N", what)?;
            u32::try_from(n).ok()
        }),
        _ => None,
    };
    Some(SpaceData {
        family: text::name(&family),
        components,
        colorants: Vec::new(),
    })
}
