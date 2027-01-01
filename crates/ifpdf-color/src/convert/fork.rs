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
    links: Vec<(Key, Arc<Held>)>,
    intent: Intent,
    flag: bool,
    mode: u8,
    tints: Tints,
    /// The plates of a shading's colours straight from the components, where the conversion is no
    /// more ([`ImageFork::steps`]); else empty.
    pub(super) steps: Vec<Step>,
    /// The one link of a shading's colours, where they go by it alone ([`ImageFork::run`]).
    pub(super) run: Option<Run>,
}

/// The pixels a link converts in one call.
const RUN: usize = 256;

/// The pixels of a shading that wait for one call of the link their colours go by: one by one, the
/// call and the record of each colour cost more than the conversion.
#[derive(Clone)]
pub(super) struct Run {
    link: Arc<Transform>,
    /// The channels at its ends.
    inputs: usize,
    outputs: usize,
    /// How the components go into the leaf, and its results to the plates.
    mode: Mode,
    path: Path,
    /// The inputs of the pixels that wait, and room for what the link makes of them.
    waits: Vec<u16>,
    made: Vec<u16>,
    /// The inputs of the last pixel, and what the link made of the last one converted.
    last: [u16; 4],
    tail: [u16; 4],
    /// The notes of the converter before the first pixel that waits.
    notes: u64,
}

impl Run {
    fn new(link: &Held, inputs: usize, outputs: usize, mode: Mode, path: Path) -> Run {
        Run {
            link: Arc::clone(&link.0),
            inputs,
            outputs,
            mode,
            path,
            waits: Vec::new(),
            made: Vec::new(),
            last: [0; 4],
            tail: [0; 4],
            notes: 0,
        }
    }
}

/// The value of a plate that takes one component of a colour, or none: that of the conversion
/// itself.
#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    Same(u16),
    /// A device buffer: ⌊c·65535⌋.
    Unit(usize),
    /// Path K and path T of the component.
    K(usize),
    T(usize),
}

impl Step {
    fn of(self, components: &[f32]) -> u16 {
        let take = |k: usize| components.get(k).copied().unwrap_or(0.0);
        match self {
            Step::Same(value) => value,
            Step::Unit(k) => unit(take(k)),
            Step::K(k) => path_k(unit(take(k))),
            Step::T(k) => path_t(tone(take(k))),
        }
    }
}

/// What the tint functions of the colours of a fork left since the last [`ImageFork::take_tints`],
/// for [`Converter::add_tints`]. A colour equal to the one before it calls nothing, in a fork as in
/// the converter; the first colour of a fork's run is compared by the converter.
#[derive(Debug, Default)]
pub struct Tints {
    /// The `function_ops` of the calls, and those of the first colour.
    ops: u64,
    first_ops: u64,
    /// The bits of the first colour, and the quirks of its calls.
    first: Vec<u32>,
    quirks: Vec<Quirks>,
    /// The record of the last colour.
    last: Option<Last>,
}

impl Tints {
    /// The calls of the tint functions at one colour: their `function_ops` and quirks.
    fn call(&mut self, ops: u64, components: &[f32], quirks: &[Quirks]) {
        if self.ops == 0 {
            self.first_ops = ops;
            self.first.clear();
            self.first.extend(components.iter().map(|c| c.to_bits()));
            self.quirks = quirks.to_vec();
        }
        self.ops = self.ops.saturating_add(ops);
    }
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
        let mut converter = self.converter.detached(&self.links);
        converter.ops_left = self.converter.ops_left;
        converter.told = self.converter.told.as_ref().map(|_| Vec::new());
        // A conversion clones the wrapper of its link: shared, its count would go from core to core
        // at every colour of every worker.
        let mut prepared = self.slot.prepared.clone();
        for leaf in leaves_of(&mut prepared) {
            own_links(leaf);
            if let Some(twin) = &mut leaf.gs {
                own_links(&mut twin.leaf);
            }
        }
        ImageFork {
            converter,
            slot: Slot {
                space: self.slot.space.clone(),
                prepared,
                last: None,
                tint_safe: Cell::new(None),
            },
            links: self.links.clone(),
            intent: self.intent,
            flag: self.flag,
            mode: self.mode,
            tints: Tints::default(),
            steps: self.steps.clone(),
            run: self.run.clone(),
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

    /// The colour of a pixel of a shading as [`Converter::convert_shade`] gives it into `out`, in a
    /// fork of [`Converter::shade_fork`]; else [`Event`]. The marks go to
    /// [`ImageFork::take_shade_marks`].
    pub fn shade(&mut self, components: &[f32], out: &mut Ink) -> Result<(), Event> {
        self.converter.shade_raw = true;
        if let Some(told) = &mut self.converter.told {
            told.clear();
        }
        let before = self.converter.spent.function_ops;
        self.image(components, out)?;
        let ops = self.converter.spent.function_ops - before;
        // Every call has a cost.
        if ops > 0 {
            let quirks = self.converter.told.as_deref().unwrap_or_default();
            self.tints.call(ops, components, quirks);
        }
        Ok(())
    }

    /// [`ImageFork::shade`] of a pixel, its first `planes` plate values put after `values`; `ink`
    /// is room for it. The values may wait for those of more pixels, and an event of a pixel come
    /// with a later one: [`ImageFork::shade_end`] after the last pixel, before
    /// [`ImageFork::take_tints`]. After an event the values are not to be read, up to the next
    /// [`ImageFork::take_tints`].
    pub fn shade_to(
        &mut self,
        components: &[f32],
        ink: &mut Ink,
        planes: usize,
        values: &mut Vec<u16>,
    ) -> Result<(), Event> {
        if self.run.is_some() {
            return self.wait(components, planes, values);
        }
        let end = values.len() + planes;
        if self.steps.is_empty() {
            self.shade(components, ink)?;
            values.extend(ink.values.iter().take(planes));
        } else if components.iter().any(|c| c.is_nan()) {
            // A leaf has a note for it.
            return Err(Event);
        } else {
            values.extend(self.steps.iter().take(planes).map(|s| s.of(components)));
        }
        values.resize(end, 0);
        Ok(())
    }

    /// No tint function is called for the colours: they leave no quirks, so pixels may go together
    /// by [`ImageFork::shade_run`].
    pub fn plain(&self) -> bool {
        self.converter.told.is_none()
    }

    /// [`ImageFork::shade_to`] of the pixels whose colours, `n` components each, lie one after
    /// another in `components`, in a fork that is [`ImageFork::plain`].
    pub fn shade_run(
        &mut self,
        (components, n): (&[f32], usize),
        ink: &mut Ink,
        planes: usize,
        values: &mut Vec<u16>,
    ) -> Result<(), Event> {
        if self.run.is_some() || self.steps.is_empty() {
            return (components.chunks_exact(n.max(1)))
                .try_for_each(|colour| self.shade_to(colour, ink, planes, values));
        }
        if components.iter().fold(false, |any, c| any | c.is_nan()) {
            // A leaf has a note for it.
            return Err(Event);
        }
        let steps = self.steps.get(..planes).unwrap_or(&self.steps);
        // Each plate takes its own component, all in one way.
        let own = |of: fn(&Step) -> Option<usize>| {
            steps.len() == planes
                && planes == n
                && steps
                    .iter()
                    .enumerate()
                    .all(|(k, step)| of(step) == Some(k))
        };
        if own(|step| match step {
            Step::K(k) => Some(*k),
            _ => None,
        }) {
            values.extend(components.iter().map(|&c| path_k(unit(c))));
            return Ok(());
        }
        if own(|step| match step {
            Step::Unit(k) => Some(*k),
            _ => None,
        }) {
            values.extend(components.iter().map(|&c| unit(c)));
            return Ok(());
        }
        let start = values.len();
        values.resize(start + components.len() / n.max(1) * planes, 0);
        let pixels = values.get_mut(start..).unwrap_or_default();
        for (out, colour) in
            (pixels.chunks_exact_mut(planes.max(1))).zip(components.chunks_exact(n.max(1)))
        {
            for (slot, step) in out.iter_mut().zip(steps) {
                *slot = step.of(colour);
            }
        }
        Ok(())
    }

    /// The end of the pixels of [`ImageFork::shade_to`]: the values of those that wait.
    pub fn shade_end(&mut self, planes: usize, values: &mut Vec<u16>) -> Result<(), Event> {
        self.convert_run(planes, values)?;
        // The record of the last colour, as [`Converter::compute_in`] leaves it.
        if let (Some(run), Some(last)) = (&self.run, &mut self.slot.last) {
            last.ink.reset(self.converter.planes.count());
            for (plane, &value) in run.tail.iter().enumerate() {
                last.ink.set(plane, run.path.apply(value));
            }
            last.ink.draw_all();
        }
        Ok(())
    }

    /// A pixel that waits for the link: its inputs, after the tint function where there is one.
    fn wait(
        &mut self,
        components: &[f32],
        planes: usize,
        values: &mut Vec<u16>,
    ) -> Result<(), Event> {
        let ImageFork {
            converter,
            slot,
            run: Some(run),
            tints,
            ..
        } = self
        else {
            return Err(Event);
        };
        converter.shade_raw = true;
        if run.waits.is_empty() {
            run.notes = converter.traces().1;
        }
        match &slot.prepared {
            Prepared::Leaf(leaf) => {
                slot.last = None;
                run.last = converter.unit_inputs(leaf, components, run.mode);
            }
            Prepared::Alternate(alternate) => {
                let told = converter.told.get_or_insert_default();
                told.clear();
                let bits = || components.iter().map(|c| c.to_bits());
                let repeat = (slot.last.as_ref())
                    .is_some_and(|last| last.components.iter().copied().eq(bits()));
                if !repeat {
                    let function = &alternate.function;
                    let ops = function.cost();
                    let Scratch { tones, outputs, .. } = &mut converter.scratch;
                    let mut held = Vec::new();
                    let clamped = clamped_first(components, &alternate.first, &mut held);
                    tones.clear();
                    tones.extend(clamped.iter().map(|&c| tone(c)));
                    outputs.clear();
                    outputs.resize(function.outputs(), 0.0);
                    let quirks = function.eval(tones, outputs, converter.reading);
                    told.push(quirks.map_err(|_| Event)?);
                    tints.call(ops, components, told);
                    let outputs = std::mem::take(outputs);
                    run.last = converter.unit_inputs(&alternate.leaf, &outputs, run.mode);
                    converter.scratch.outputs = outputs;
                    let last = slot.last.get_or_insert_with(|| Last {
                        components: Vec::new(),
                        intent: self.intent,
                        mode: self.mode,
                        flag: self.flag,
                        paint: false,
                        black_point: converter.black_point,
                        painted: Painted::Ink,
                        ink: Ink::default(),
                        opm1: false,
                        gray_mark: 0,
                        padded: converter.padded,
                        exact: converter.exact,
                        shade_raw: true,
                        sample: converter.sample,
                        entry: false,
                    });
                    last.components.clear();
                    last.components.extend(bits());
                }
            }
            _ => return Err(Event),
        }
        run.waits.extend(run.last.iter().take(run.inputs));
        if run.waits.len() < RUN * run.inputs {
            return Ok(());
        }
        self.convert_run(planes, values)
    }

    /// The values of the pixels that wait, in one call of the link.
    fn convert_run(&mut self, planes: usize, values: &mut Vec<u16>) -> Result<(), Event> {
        let Some(run) = &mut self.run else {
            return Ok(());
        };
        if run.waits.is_empty() {
            return Ok(());
        }
        let pixels = run.waits.len() / run.inputs;
        run.made.resize(pixels * run.outputs, 0);
        let result = run.link.apply(&run.waits, &mut run.made);
        run.waits.clear();
        if result.is_err() || self.converter.traces().1 != run.notes {
            return Err(Event);
        }
        // A leaf writes four values, as [`Converter::evaluate`] puts them.
        let count = self.converter.planes.count().min(planes).min(4);
        let start = values.len();
        values.resize(start + pixels * planes, 0);
        let pixels = values.get_mut(start..).unwrap_or_default();
        for (pixel, made) in
            (pixels.chunks_exact_mut(planes.max(1))).zip(run.made.chunks_exact(run.outputs))
        {
            run.tail = [0; 4];
            for (to, &value) in run.tail.iter_mut().zip(made) {
                *to = value;
            }
            for (slot, &value) in pixel.iter_mut().take(count).zip(&run.tail) {
                *slot = run.path.apply(value);
            }
        }
        Ok(())
    }

    /// The one link of the colours of a shading, where nothing else makes their plates: the space
    /// is a leaf that goes by it to the plates or into a group, or a tint function into one. The
    /// probe is converted: the link is built, and no colour of it moves a count.
    fn run(&mut self) -> Option<Run> {
        let (leaf, mode, path) = match &self.slot.prepared {
            Prepared::Leaf(leaf) => (leaf, Mode::Normal, Path::K),
            Prepared::Alternate(alternate) => (&alternate.leaf, Mode::Alternate, Path::C),
            _ => return None,
        };
        let Way::Link { model, links, .. } = &leaf.way else {
            return None;
        };
        // One channel may be the own gray, whose colours leave marks.
        if leaf.gs.is_some() || leaf.channels() == 1 {
            return None;
        }
        let converter = &mut self.converter;
        match converter.leaf_target(leaf) {
            Target::Planes => {
                let at = leaf_slot(self.intent, converter.link_mode(self.intent));
                let link = links.get(at)?.as_ref()?;
                Some(Run::new(link, model.channels(), 4, mode, path))
            }
            Target::Process(group) if !group.is_mask() => {
                let near = near_from(leaf, &group);
                // DeviceCMYK goes into DeviceGray by a formula.
                let formula = matches!(group.kind, SpaceKind::Gray)
                    && matches!(leaf.family, Family::Cmyk { .. });
                if formula || near.is_none() && device_direct(leaf, &group, &converter.profiles) {
                    return None;
                }
                let from = near.unwrap_or_else(|| leaf_from(leaf));
                if same_space(&from, &group) {
                    return None;
                }
                let link = converter.target_link(&from, &group, self.intent, converter.keep);
                let link = link.ok()?.ok()?;
                Some(Run::new(
                    &link,
                    leaf.channels(),
                    group.channels(),
                    mode,
                    path,
                ))
            }
            _ => None,
        }
    }

    /// The plates straight from the components, for a space whose conversion to the target is the
    /// identity ([`Linearity::Always`]) or whose colourants all have plates of their own; else
    /// none. `probe`: a colour of the space, for the plates no component goes to.
    fn steps(&self, probe: &Ink) -> Vec<Step> {
        let converter = &self.converter;
        let mut steps: Vec<Step> = probe.values.iter().map(|&v| Step::Same(v)).collect();
        match &self.slot.prepared {
            Prepared::Leaf(leaf) if leaf.gs.is_none() => {
                let step: fn(usize) -> Step = match &converter.leaf_target(leaf) {
                    Target::Planes if matches!(leaf.way, Way::Identity { .. }) => Step::K,
                    // DeviceGray goes to a CMYK group and to a mask by a rule of its own.
                    Target::Process(group)
                        if !group.is_mask()
                            && near_from(leaf, group).is_none()
                            && matches!(leaf.way, Way::Identity { .. } | Way::Link { .. }) =>
                    {
                        if device_direct(leaf, group, &converter.profiles) {
                            Step::Unit
                        } else if same_space(&leaf_from(leaf), group) {
                            Step::K
                        } else {
                            return Vec::new();
                        }
                    }
                    _ => return Vec::new(),
                };
                for (k, slot) in steps.iter_mut().take(leaf.channels()).enumerate() {
                    *slot = step(k);
                }
            }
            Prepared::Direct(direct) if direct.mix.is_none() && direct.first.is_empty() => {
                let group = matches!(&converter.target, Target::Process(g) if !g.is_plates());
                // Of two components of one name the first writes.
                for (k, target) in direct.targets.iter().enumerate().rev() {
                    let Dest::Plane(plane) = *target else {
                        continue;
                    };
                    if plane < 4 && (group || direct.process.is_some()) {
                        return Vec::new();
                    }
                    if let Some(slot) = steps.get_mut(plane) {
                        *slot = Step::T(k);
                    }
                }
            }
            _ => return Vec::new(),
        }
        steps
    }

    /// The quirks of the tint function calls of the last [`ImageFork::shade`], one a call.
    pub fn tint_quirks(&self) -> &[Quirks] {
        self.converter.told.as_deref().unwrap_or_default()
    }

    /// What the tint functions left since the last call; the next colour is a first one.
    pub fn take_tints(&mut self) -> Tints {
        let mut tints = std::mem::take(&mut self.tints);
        if tints.ops > 0 {
            tints.last = self.slot.last.take();
        }
        self.slot.last = None;
        // Those before an event.
        if let Some(run) = &mut self.run {
            run.waits.clear();
        }
        tints
    }

    /// The marks of the kinds of the colours since the last call, by 16 bits at both depths as
    /// [`Converter::convert_shade`] leaves them, for [`Converter::add_image_marks`].
    pub fn take_shade_marks(&mut self) -> u16 {
        let mut marks = self.take_marks();
        for [eight, sixteen] in MARKS {
            marks &= !eight;
            if marks & sixteen != 0 {
                marks |= eight;
            }
        }
        marks
    }
}

impl ImageFork {
    /// `Some` where the link the colours of `leaf` go by to the plates is built, or none is.
    fn linked(&self, leaf: &Leaf) -> Option<()> {
        if let Way::Link { links, .. } = &leaf.way
            && matches!(self.converter.leaf_target(leaf), Target::Planes)
        {
            let at = leaf_slot(self.intent, self.converter.link_mode(self.intent));
            links.get(at)?.as_ref()?;
        }
        Some(())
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
        fork.linked(plain_leaf(&fork.slot.prepared, sample)?)?;
        fork.image(probe, &mut Ink::default()).ok()?;
        Some(fork.clone())
    }

    /// A fork for the pixels of a shading in `space` ([`ImageFork::shade`]), or `None`: this
    /// converter converts them all. The conditions are those of [`Converter::image_fork`], a
    /// colour of [`Converter::convert_shade_row`] and its [`Converter::shade_row_end`] before it;
    /// two more forms are taken, a Separation or DeviceN space whose colourants all have plates of
    /// their own, and one whose colours go through tint functions into a leaf of components in [0,
    /// 1] or in Lab. Their calls are not charged in the fork ([`Converter::add_tints`]), so there
    /// is one only where a call for each of the `pixels` it is for fits `function_ops`.
    ///
    pub fn shade_fork(
        &mut self,
        space: &Arc<ColorSpace>,
        probe: &[f32],
        intent: Intent,
        pixels: u64,
    ) -> Option<ImageFork> {
        let mut fork = self.fork_of(space, intent, false, 0, false, false, false)?;
        let (leaf, cost) = match &fork.slot.prepared {
            Prepared::Direct(direct) => match &direct.mix {
                None => (direct.process.as_ref(), 0),
                Some(mix) => {
                    let own = mix.own.iter().map(|(_, function, _)| function);
                    let functions = mix.functions.iter().map(|(_, function)| function);
                    let costs = functions.chain(own).map(|function| function.cost());
                    let cost = costs.fold(0, u64::saturating_add);
                    for (_, _, leaf) in &mix.own {
                        fork.linked(tint_leaf(leaf)?)?;
                    }
                    // Beside alternates of their own only colours with a process part go by the
                    // CMYK leaf, and the first of them may be still to come: a link the fork
                    // then builds and counts is an event, and the converter builds it.
                    let leaf = tint_leaf(&mix.leaf)?;
                    (mix.own.is_empty().then_some(leaf), cost)
                }
            },
            // Its note is one a colour.
            Prepared::Alternate(alternate) if alternate.standard => return None,
            Prepared::Alternate(alternate) => {
                (Some(tint_leaf(&alternate.leaf)?), alternate.function.cost())
            }
            prepared => (Some(plain_leaf(prepared, false)?), 0),
        };
        if let Some(leaf) = leaf {
            fork.linked(leaf)?;
        }
        if cost > 0 {
            if cost.saturating_mul(pixels) > self.ops_left {
                return None;
            }
            fork.converter.ops_left = u64::MAX;
            fork.converter.told = Some(Vec::new());
        }
        let mut ink = Ink::default();
        fork.shade(probe, &mut ink).ok()?;
        fork.steps = fork.steps(&ink);
        if fork.steps.is_empty() {
            fork.run = fork.run();
        }
        Some(fork.clone())
    }

    /// Takes over what the tint functions of a run of colours of `space` left in a fork, as if this
    /// converter had converted the run: the `function_ops` of the calls, without those of the first
    /// colour where it repeats this converter's last one, and the record of the last colour. The
    /// quirks of the calls are the caller's to tell ([`Converter::shading_quirks`]), but for the
    /// ones returned: those of a first colour that was a repeat.
    pub fn add_tints(
        &mut self,
        space: &Arc<ColorSpace>,
        tints: Tints,
    ) -> Result<Vec<Quirks>, Error> {
        let Some(last) = tints.last else {
            return Ok(Vec::new());
        };
        self.shade_row_end();
        let set = self.enter();
        let key = self.space_key_of(space);
        let mut repeat = false;
        let mut put = Ok(());
        if let Some(Cached::Space(mut slot)) = self.cache.take(&key) {
            repeat = (slot.last.as_ref()).is_some_and(|held| {
                held.components == tints.first
                    && held.intent == last.intent
                    && held.mode == last.mode
                    && held.flag == last.flag
                    && held.paint == last.paint
                    && held.black_point == last.black_point
                    && held.padded == last.padded
                    && held.exact == last.exact
                    && held.shade_raw == last.shade_raw
                    && held.sample == last.sample
            });
            // As [`Converter::compute_in`] counts it.
            let memory = slot.memory() + 8 * last.ink.values.len() + 4 * last.components.len();
            slot.last = Some(last);
            put = self.cache.put(key, Cached::Space(slot), memory);
        }
        self.leave(set);
        put?;
        let known = if repeat { tints.first_ops } else { 0 };
        self.shading_sum(tints.ops - known)?;
        Ok(if repeat { tints.quirks } else { Vec::new() })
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
                tints: Tints::default(),
                steps: Vec::new(),
                run: None,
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
    ) -> Option<(Prepared, Vec<(Key, Arc<Held>)>)> {
        let key = self.space_key_of(space);
        let Some(Cached::Space(slot)) = self.cache.get(&key) else {
            return None;
        };
        let mut prepared = slot.prepared.clone();
        let mut keys = Vec::new();
        for leaf in leaves_of(&mut prepared) {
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
    /// profile is at one of its ends; the other links are constants of the set. Of a default space in
    /// a mask, the link of [`Converter::replaced_link`].
    fn leaf_link_key(&self, leaf: &Leaf, intent: Intent) -> Option<Key> {
        let group = match self.leaf_target(leaf) {
            Target::Process(group) => group,
            Target::MaskGray if leaf.replaced.is_some() => {
                GroupSpace::mask(crate::link::Model::Gray)
            }
            _ => return None,
        };
        if leaf.replaced.is_some() && group.is_mask() {
            let from = leaf_from(leaf);
            let model = match &from {
                From::Own(own) => self.profiles.own_model(*own),
                From::File(loaded) => icc_model(loaded.model()),
            };
            return Some(self.target_key(&from, model, &group, intent, KeepCmyk::Off));
        }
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

    /// What a conversion may leave besides its values and marks: the counts but for the steps of the
    /// tint functions, which a fork reports ([`Tints`]) or cannot call; the notes, the gray ways of
    /// the page.
    fn traces(&self) -> (Spent, u64, [Option<GrayWay>; 4]) {
        let notes = self.notes.last().map_or(0, |(count, ..)| count);
        let spent = Spent {
            function_ops: 0,
            ..self.spent
        };
        (spent, notes, self.gray)
    }

    /// A converter of the active set, the target and the state of this one, without its document,
    /// its counts, notes and shared table; its cache holds `links` alone.
    fn detached(&self, links: &[(Key, Arc<Held>)]) -> Converter<'static> {
        // The links are the records of the converter the fork is of, counted there; each fork has
        // wrappers of its own for them, as [`own_links`] says of a leaf.
        let mut cache = Cache::new(usize::MAX);
        for (key, link) in links {
            let _ = cache.put(
                key.clone(),
                Cached::Strong(Arc::new(Held(link.0.clone()))),
                0,
            );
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
            told: None,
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
            default_mark: self.default_mark,
            shade_raw: false,
            exact: self.exact,
            sample: self.sample,
            entry: false,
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
            shared: None,
        }
    }
}

/// The leaves the samples of a prepared space go by: its own, that of the base of an Indexed, of the
/// process colourants, or those after the tint functions.
fn leaves_of(prepared: &mut Prepared) -> Vec<&mut Leaf> {
    match prepared {
        Prepared::Leaf(leaf) => vec![leaf],
        Prepared::Indexed(indexed) => match &mut indexed.base {
            Prepared::Leaf(leaf) => vec![leaf],
            _ => Vec::new(),
        },
        Prepared::Alternate(alternate) => vec![&mut alternate.leaf],
        Prepared::Direct(direct) => match &mut direct.mix {
            Some(mix) => std::iter::once(&mut mix.leaf)
                .chain(mix.own.iter_mut().map(|(_, _, leaf)| leaf))
                .collect(),
            None => direct.process.iter_mut().collect(),
        },
        _ => Vec::new(),
    }
}

/// `leaf`, where the results of a tint function leave no note in it but at single colours.
fn tint_leaf(leaf: &Leaf) -> Option<&Leaf> {
    let unit = |ranges: &[(f32, f32)]| ranges.iter().all(|range| *range == (0.0, 1.0));
    match &leaf.input {
        Input::Unit(ranges) if !unit(ranges) => None,
        _ => Some(leaf),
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
