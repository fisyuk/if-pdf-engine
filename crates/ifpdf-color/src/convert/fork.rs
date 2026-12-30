//! A private fork of the converter for the colours of one image: the rows of an image are
//! converted on other threads while the converter's own thread keeps the order of the page. A
//! fork is a [`Converter`] without a document, so every value has one implementation; what it
//! cannot say with a value and its marks, it answers as an [`Event`], and the converter itself
//! converts that sample.
use super::*;

/// The answer of [`ImageFork::image`] to a sample that is the converter's: its conversion leaves a
/// note, a count or another gray way of the page, reads the document, fails, or gives no ink.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event;

/// A copy of what the conversions of one image's samples read ([`Converter::image_fork`]). Public
/// only for `ifpdf-render`, which converts the rows of an image on its workers, and for
/// `ifpdf-transform`, which converts the colours of a tint function and the rows of an image on
/// its own (a fork made with `flag` false, `mode` 0, `marked` false and `exact` false gives the
/// values of [`Converter::convert`], with `sample` those of [`Converter::convert_sample`]); not an interface for other callers.
pub struct ImageFork {
    converter: Converter<'static>,
    slot: Slot,
    /// The target links with a file profile that the leaf of the space and its twin by the gs rule
    /// ask for: the records of the converter's own cache.
    links: Vec<(Key, Arc<Transform>)>,
    intent: Intent,
    flag: bool,
    mode: u8,
}

const _: fn() = || {
    fn movable<T: Send + 'static>() {}
    movable::<ImageFork>();
};

impl std::fmt::Debug for ImageFork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageFork").finish_non_exhaustive()
    }
}

/// A fork of its own for another thread, with nothing converted yet.
impl Clone for ImageFork {
    fn clone(&self) -> ImageFork {
        ImageFork {
            converter: self.converter.detached(&self.links),
            slot: Slot {
                space: self.slot.space.clone(),
                prepared: self.slot.prepared.clone(),
                last: None,
                tint_safe: Cell::new(None),
            },
            links: self.links.clone(),
            intent: self.intent,
            flag: self.flag,
            mode: self.mode,
        }
    }
}

impl ImageFork {
    /// The colour of a sample as [`Converter::image`] ([`Converter::image_exact`] in a fork made
    /// for it) gives it into `out`, else [`Event`] and nothing to read in `out`. The marks of the
    /// kinds go to [`ImageFork::take_marks`].
    pub fn image(&mut self, components: &[f32], out: &mut Ink) -> Result<(), Event> {
        let before = self.converter.traces();
        let (result, _) = self.converter.compute_in(
            &mut self.slot,
            components,
            self.intent,
            self.flag,
            self.mode,
            false,
            out,
        );
        match result {
            Ok(Painted::Ink) if self.converter.traces() == before => Ok(()),
            _ => Err(Event),
        }
    }

    /// The marks of the kinds (Ts1, Ts2, Ts3) of the conversions since the last call, for
    /// [`Converter::add_image_marks`].
    pub fn take_marks(&mut self) -> u16 {
        std::mem::take(&mut self.converter.gray_pending)
    }
}

impl Converter<'_> {
    /// A fork for the samples of the image being drawn, in `space` with the arguments of
    /// [`Converter::image`] (`exact`: of [`Converter::image_exact`]), or `None`: this converter
    /// converts them all. A fork needs a space this converter has converted a sample of, outside a
    /// row ([`Converter::image_row_begin`]), and of a form whose conversions are values and marks
    /// alone (D4): a device, CIE-based or ICCBased leaf with its links built, or an Indexed space
    /// over one; not a tint function, a Lab input, a `/Range` other than [0, 1] that clamps the
    /// colours or a short Indexed table. `sample`: the colours are image samples, which the `/Range`
    /// of a processed profile does not clamp, not colours of the space. `probe`, a sample of the
    /// image, is converted in the new fork: a page whose counts ([`Converter::spent`]) it moves gets
    /// no fork.
    #[allow(clippy::too_many_arguments)]
    pub fn image_fork(
        &mut self,
        space: &Arc<ColorSpace>,
        probe: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        marked: bool,
        exact: bool,
        sample: bool,
    ) -> Option<ImageFork> {
        let mut fork = self.fork_of(space, intent, flag, mode, marked, exact, sample)?;
        let leaf = plain_leaf(&fork.slot.prepared, sample)?;
        if let Way::Link { links, .. } = &leaf.way
            && matches!(fork.converter.leaf_target(leaf), Target::Planes)
        {
            let at = leaf_slot(fork.intent, fork.converter.link_mode(fork.intent));
            links.get(at)?.as_ref()?;
        }
        fork.image(probe, &mut Ink::default()).ok()?;
        Some(fork.clone())
    }

    /// Adds the marks of the samples a fork converted ([`ImageFork::take_marks`]) to the current
    /// colour event.
    pub fn add_image_marks(&mut self, marks: u16) {
        self.gray_pending |= marks;
    }

    /// [`Converter::image_fork`] without the conditions on the form and without the probe.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn fork_of(
        &mut self,
        space: &Arc<ColorSpace>,
        intent: Intent,
        flag: bool,
        mode: u8,
        marked: bool,
        exact: bool,
        sample: bool,
    ) -> Option<ImageFork> {
        let intent = self.object_intent(intent);
        let set = self.enter();
        let copied = self.fork_set(space, intent);
        let fork = copied.map(|(prepared, links)| {
            let mut converter = self.detached(&links);
            converter.padded = marked;
            converter.exact = exact;
            converter.sample = sample;
            ImageFork {
                converter,
                slot: Slot {
                    space: space.clone(),
                    prepared,
                    last: None,
                    tint_safe: Cell::new(None),
                },
                links,
                intent,
                flag,
                mode,
            }
        });
        self.leave(set);
        fork
    }

    /// The prepared space and the target links of a fork, from the cache of the active set. The
    /// record of the space stays the most recent one of the cache.
    #[allow(clippy::type_complexity)]
    fn fork_set(
        &mut self,
        space: &Arc<ColorSpace>,
        intent: Intent,
    ) -> Option<(Prepared, Vec<(Key, Arc<Transform>)>)> {
        let key = self.space_key_of(space);
        let Some(Cached::Space(slot)) = self.cache.get(&key) else {
            return None;
        };
        let mut prepared = slot.prepared.clone();
        let mut keys = Vec::new();
        if let Some(leaf) = leaf_of(&mut prepared) {
            keys.extend(self.leaf_link_key(leaf, intent));
            own_links(leaf);
            if let Some(twin) = &mut leaf.gs {
                keys.extend(self.leaf_link_key(&twin.leaf, intent));
                own_links(&mut twin.leaf);
            }
        }
        let mut links = Vec::new();
        for key in keys {
            if let Some(Cached::Strong(link)) = self.cache.get(&key) {
                links.push((key, link.clone()));
            }
        }
        self.cache.get(&key);
        Some((prepared, links))
    }

    /// The cache key of the link a colour of `leaf` goes by into a group space, where a file
    /// profile is at one of its ends; the other links are constants of the set.
    fn leaf_link_key(&self, leaf: &Leaf, intent: Intent) -> Option<Key> {
        let Target::Process(group) = self.leaf_target(leaf) else {
            return None;
        };
        let from = near_from(leaf, &group).unwrap_or_else(|| leaf_from(leaf));
        let own = matches!(from, From::Own(_)) && !matches!(group.kind, SpaceKind::File(_));
        if own || matches!(group.kind, SpaceKind::Mask(_)) {
            return None;
        }
        let model = match &from {
            From::Own(own) => self.profiles.own_model(*own),
            From::File(loaded) => icc_model(loaded.model()),
        };
        let dst = match &group.kind {
            SpaceKind::File(loaded) => icc_model(loaded.model()),
            kind => self.profiles.own_model(own_of(kind)),
        };
        let keep = self.object_keep(Some(&group), intent).effective(model, dst);
        Some(self.target_key(&from, model, &group, intent, keep))
    }

    /// What a conversion may leave besides its values and marks: the counts, the notes, the gray
    /// ways of the page.
    fn traces(&self) -> (Spent, u64, [Option<GrayWay>; 4]) {
        let notes = self.notes.last().map_or(0, |(count, ..)| count);
        (self.spent, notes, self.gray)
    }

    /// A converter of the active set, the target and the state of this one, without its document,
    /// its counts, notes and shared table; its cache holds `links` alone.
    fn detached(&self, links: &[(Key, Arc<Transform>)]) -> Converter<'static> {
        // The links are the records of the converter the fork is of, counted there.
        let mut cache = Cache::new(usize::MAX);
        for (key, link) in links {
            let _ = cache.put(key.clone(), Cached::Strong(link.clone()), 0);
        }
        Converter {
            doc: None,
            gs_stop: self.gs_stop,
            profiles: self.profiles.clone(),
            limits: self.limits,
            draft: self.draft,
            reading: self.reading,
            icc_cmyk: self.icc_cmyk.clone(),
            bpc: self.bpc,
            bpc_lcms: self.bpc_lcms,
            black_point: self.black_point,
            keep: self.keep,
            black: self.black,
            paint: false,
            filling: false,
            tint_fault: false,
            planes: self.planes.clone(),
            work: Work::new(0),
            ops_left: 0,
            spent: Spent::default(),
            notes: Collector::new(NOTES),
            cache,
            gray: self.gray,
            registered: Vec::new(),
            spot_gray: BTreeMap::new(),
            scratch: Scratch::default(),
            target: self.target.clone(),
            planes_near: self.planes_near.clone(),
            opm1: false,
            marks: 0,
            gray_curve: self.gray_curve,
            gray_mark: 0,
            gray_pending: 0,
            held_row: None,
            image_row: false,
            undrawn: BTreeMap::new(),
            names_pending: false,
            padded: self.padded,
            shade_raw: false,
            exact: self.exact,
            sample: self.sample,
            exact_out: None,
            icc_depth: 0,
            lab_d50: self.lab_d50,
            cal_gs: self.cal_gs,
            twin: false,
            device: self.device,
            overrides: self.overrides.clone(),
            kind: self.kind,
            sets: Vec::new(),
            active: 0,
            kind_set: [0; 3],
            object_set: 0,
            composed: self.composed.clone(),
            first_set: self.first_set,
            table: None,
            dependence: self.dependence.clone(),
        }
    }
}

/// The leaf the samples of a prepared space go by: its own, or that of the base of an Indexed.
fn leaf_of(prepared: &mut Prepared) -> Option<&mut Leaf> {
    match prepared {
        Prepared::Leaf(leaf) => Some(leaf),
        Prepared::Indexed(indexed) => match &mut indexed.base {
            Prepared::Leaf(leaf) => Some(leaf),
            _ => None,
        },
        _ => None,
    }
}

/// The leaf of a space whose conversions leave no note (D4): components in [0, 1] into the link or
/// the curve. A `/Range` other than that is none for an image `sample` in the space itself, where it
/// does not clamp it ([`Leaf::bound`]).
fn plain_leaf(prepared: &Prepared, sample: bool) -> Option<&Leaf> {
    let (leaf, free) = match prepared {
        Prepared::Leaf(leaf) => (leaf, sample && !leaf.bound),
        Prepared::Indexed(indexed) => match &indexed.base {
            Prepared::Leaf(leaf) => (leaf, false),
            _ => return None,
        },
        _ => return None,
    };
    match &leaf.input {
        Input::Unit(ranges) if free || ranges.iter().all(|range| *range == (0.0, 1.0)) => {
            Some(leaf)
        }
        _ => None,
    }
}

/// Gives a leaf wrappers of its own for its links: the weak file link record of the converter
/// ([`Cached::Link`]) lives as long as the converter's own leaves, whatever the forks hold, so
/// `links` counts as without a fork.
fn own_links(leaf: &mut Leaf) {
    if let Way::Link { links, .. } = &mut leaf.way {
        for link in links.iter_mut().flatten() {
            *link = Arc::new(Held(link.0.clone()));
        }
    }
}
