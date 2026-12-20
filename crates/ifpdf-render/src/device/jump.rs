//! S1-233 P2: the device's side of a closed page's served replay (brief S1-233 P2 (C), (R),
//! `design.md`, 'P2 audit' (b), (c)): the colour outcomes of a put's path paints, the converter's
//! final values, and the effect of a run of jumped units on the totals, maxima and folds, with
//! the gates it passes.

use std::sync::Arc;

use ifpdf_color::Notes;
use ifpdf_raster::{Gradient, StrokeWork};

use super::{ColorSnap, Device, Outside, Site};
use crate::Features;

/// One colour call of a path paint (the fill's [`Device::color`], the stroke's colour) as a put
/// made it: its answer and the ink and mask it left (audit (b)). A served call of a closed page
/// takes it in place of the converter.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ColorOut {
    /// The fill's `Ok(false)`, `Ok(true)` as 0, 1; the stroke's draw as 2 (skip), 3 (paint), 4
    /// (trace).
    pub(super) answer: u8,
    /// One block: the ink's drawn words, its values four to a word, the mask's bits.
    ink: Box<[u64]>,
}

impl ColorOut {
    /// The outcome `answer` with the device's ink and mask now.
    pub(super) fn of(answer: u8, device: &Device<'_>) -> ColorOut {
        let ink = &device.ink;
        let (values, mask) = (ink.values.chunks(4), device.mask.chunks(64));
        let mut words = Vec::with_capacity(ink.drawn.len() + values.len() + mask.len());
        words.extend_from_slice(&ink.drawn);
        words.extend(values.map(|four| {
            four.iter()
                .enumerate()
                .fold(0u64, |word, (i, &v)| word | (u64::from(v) << (16 * i)))
        }));
        words.extend(mask.map(|bits| {
            bits.iter()
                .enumerate()
                .fold(0u64, |word, (i, &b)| word | (u64::from(b) << i))
        }));
        ColorOut {
            answer,
            ink: words.into_boxed_slice(),
        }
    }

    /// The ink and mask of the outcome into the device.
    pub(super) fn put(&self, device: &mut Device<'_>) {
        let drawn = device.ink.drawn.len();
        let values = device.ink.values.len();
        let (head, tail) = self.ink.split_at(drawn.min(self.ink.len()));
        device.ink.drawn.copy_from_slice(head);
        let packed = values.div_ceil(4);
        for (i, v) in device.ink.values.iter_mut().enumerate() {
            let word = tail.get(i / 4).copied().unwrap_or(0);
            *v = (word >> (16 * (i % 4))) as u16;
        }
        let bits = tail.get(packed..).unwrap_or(&[]);
        for (i, m) in device.mask.iter_mut().enumerate() {
            *m = bits
                .get(i / 64)
                .is_some_and(|word| word >> (i % 64) & 1 == 1);
        }
    }

    /// The bytes of a paint's outcomes `outs`, an `Arc<[ColorOut]>` of its own.
    pub(crate) fn bytes(outs: &[ColorOut]) -> u64 {
        let list = crate::kept::block((std::mem::size_of_val(outs) + 16) as u64);
        outs.iter().fold(list, |sum, out| {
            sum.saturating_add(crate::kept::block(8 * out.ink.len() as u64))
        })
    }
}

/// The converter's final values of a closed page's put (audit (b), 'Once'): the colour counters
/// after the walk and after the end steps, the plates' equivalents, the not-ready kinds and the
/// notes.
pub(crate) struct ColorEnd {
    pub(crate) early: ColorSnap,
    pub(crate) late: ColorSnap,
    pub(crate) equivalents: Vec<Option<[u16; 4]>>,
    pub(crate) unready: Features,
    pub(crate) notes: Notes,
}

impl ColorEnd {
    /// The bytes of its lists and of the notes, each in its own block; its fields lie in the
    /// record's `Closed`, which counts them.
    pub(crate) fn bytes(&self) -> u64 {
        use crate::kept::{block, vec_block};
        // A tree's node holds up to 11 entries, its leaves at least 5 each but a lone one.
        let tree = |entries: usize, entry: usize| {
            (entries.div_ceil(5) as u64).saturating_mul(block(11 * entry as u64 + 16))
        };
        let text = |text: &String| block(text.capacity() as u64);
        let notes = [
            &self.notes.warnings,
            &self.notes.repairs,
            &self.notes.drawn,
            &self.notes.skipped,
        ];
        let lists = notes.iter().map(|list| vec_block(list));
        let texts = notes.iter().flat_map(|list| list.iter());
        [
            vec_block(&self.equivalents),
            tree(self.unready.len(), size_of::<crate::Feature>()),
            tree(self.notes.dropped.len(), size_of::<(&str, u64)>()),
        ]
        .into_iter()
        .chain(lists)
        .chain(texts.map(|note| text(&note.text)))
        .fold(0, u64::saturating_add)
    }
}

/// The effect of a run of jumped units, in order (brief S1-233 P2 (R), audit (c)): its totals
/// (A), the maxima and folds, and the gates of its sites. Runs join by [`Agg::then`].
#[derive(Clone, Copy, Default)]
pub(crate) struct Agg {
    /// The work the run adds to `Spent::work`.
    pub(super) work: u64,
    /// The largest of (the run's work before a site + the site's work need).
    pub(super) gate: u64,
    /// The largest memory need of a site.
    pub(super) need_memory: u64,
    /// The fills' peaks.
    pub(super) edges: usize,
    pub(super) records: u64,
    pub(super) fill_memory: u64,
    /// A fill walk among the sites: the peaks above are read (a text paint of bitmaps, S1-233
    /// P3 (T2), walks none).
    pub(super) walked: bool,
    /// The sites and the strokes among them.
    pub(super) shortcuts: u64,
    pub(super) strokes: u64,
    /// The strokes' shares joined ([`super::stroke`]'s `add_own`): sums, peaks, kinds, the last
    /// thin frame.
    pub(super) own: StrokeWork,
    /// The `image_cut` facts ([`super::ImageCut::path`]): a cut site, the uncut sites' rows.
    pub(super) cut: bool,
    pub(super) rows: Option<(i32, i32)>,
    /// The last unit with a fill (its paint is a recognizer event) and the last with a stroke.
    pub(super) event: Option<u32>,
    pub(super) stroke: Option<u32>,
}

impl Agg {
    /// The effect of unit `k` whose paint has a fill (`fill`) and reached `sites`: `None` where a
    /// site has no outside record.
    pub(crate) fn unit(sites: &[Site], fill: bool, k: u32) -> Option<Agg> {
        let mut agg = Agg {
            event: fill.then_some(k),
            ..Agg::default()
        };
        for site in sites {
            let one = match site.outside.as_ref()? {
                Outside::Fill(f) => Agg {
                    work: f.work.total(),
                    gate: f.limits.0,
                    need_memory: f.limits.1,
                    edges: f.work.edges,
                    records: f.work.records,
                    fill_memory: f.work.memory,
                    walked: true,
                    shortcuts: 1,
                    cut: f.cut.cut,
                    rows: f.cut.rows.filter(|_| !f.cut.cut),
                    ..Agg::default()
                },
                Outside::Stroke(o) => Agg {
                    work: o.own.fill.total(),
                    gate: o.limits.0,
                    need_memory: o.limits.1,
                    shortcuts: 1,
                    strokes: 1,
                    own: o.own,
                    cut: o.cut.cut,
                    rows: o.cut.rows.filter(|_| !o.cut.cut),
                    stroke: Some(k),
                    ..Agg::default()
                },
                // A page with a shading draw or an image is open: its units are not jumped.
                Outside::Shade(_) | Outside::Image(_) => return None,
                // S1-233 P3 (J): a text paint's loop joins as a fill's walk.
                Outside::Show(s) => Agg {
                    work: s.work,
                    gate: s.limits.0,
                    need_memory: s.limits.1,
                    edges: s.edges,
                    records: s.records,
                    fill_memory: s.memory,
                    walked: s.walked,
                    shortcuts: 1,
                    cut: s.cut.cut,
                    rows: s.cut.rows,
                    ..Agg::default()
                },
            };
            agg.add(&one);
        }
        Some(agg)
    }

    /// The run's last unit with a stroke.
    pub(crate) fn last_stroke(&self) -> Option<u32> {
        self.stroke
    }

    /// This run, then `b`.
    pub(crate) fn then(mut self, b: &Agg) -> Agg {
        self.add(b);
        self
    }

    /// `b` after this run.
    pub(crate) fn add(&mut self, b: &Agg) {
        self.gate = self.gate.max(self.work.saturating_add(b.gate));
        self.work = self.work.saturating_add(b.work);
        self.need_memory = self.need_memory.max(b.need_memory);
        self.edges = self.edges.max(b.edges);
        self.records = self.records.max(b.records);
        self.fill_memory = self.fill_memory.max(b.fill_memory);
        self.walked |= b.walked;
        self.shortcuts = self.shortcuts.saturating_add(b.shortcuts);
        if b.strokes > 0 {
            super::stroke::add_own(&mut self.own, &b.own);
        }
        self.strokes = self.strokes.saturating_add(b.strokes);
        self.cut |= b.cut;
        self.rows = match (self.rows, b.rows) {
            (Some((a, z)), Some((c, e))) => Some((a.min(c), z.max(e))),
            (a, c) => a.or(c),
        };
        self.event = self.event.max(b.event);
        self.stroke = b.stroke.or(self.stroke);
    }
}

/// The recognizer memory a stroke site of `sites` left in its put's outside record: the last.
pub(crate) fn stroke_gradient(sites: &[Site]) -> Option<&Gradient> {
    sites.iter().rev().find_map(|site| match &site.outside {
        Some(Outside::Stroke(o)) => Some(&o.gradient),
        _ => None,
    })
}

impl Device<'_> {
    /// A put: log the colour outcomes of the next drawing (with its sites).
    pub(super) fn color_logged(&mut self, answer: u8) {
        if self.sites.colors.is_some() {
            let out = ColorOut::of(answer, self);
            if let Some(log) = self.sites.colors.as_mut() {
                log.push(out);
            }
        }
    }

    /// A served call of a closed page: the next colour outcome of the drawing's plan, put into the
    /// device; `None` without a plan.
    pub(super) fn color_planned(&mut self) -> Option<u8> {
        let (plan, next) = self.sites.color_plan.take()?;
        let out = plan.get(next).cloned();
        self.sites.color_plan = Some((plan, next + 1));
        debug_assert!(out.is_some(), "a colour call beyond the put's");
        let out = out?;
        out.put(self);
        Some(out.answer)
    }

    /// A put: the colour outcomes of the drawing that ended.
    pub(crate) fn take_colors(&mut self) -> Option<Vec<ColorOut>> {
        self.sites.colors.take().filter(|log| !log.is_empty())
    }

    /// A served call of a closed page: the colour outcomes of the next drawing (`None` after it).
    pub(crate) fn plan_colors(&mut self, plan: Option<&Arc<[ColorOut]>>) {
        self.sites.color_plan = plan.map(|plan| (Arc::clone(plan), 0));
    }

    /// A served call of a closed page: the converter off, the colour counters of the put's walk
    /// (brief S1-233 P2 (C)).
    pub(crate) fn color_start(&mut self, end: &ColorEnd) {
        self.set_snap(end.early);
    }

    /// A served call of a closed page, after the walk's end steps would have run the converter:
    /// the put's final values.
    pub(crate) fn color_finish(&mut self, end: &ColorEnd) {
        self.equivalents.clone_from(&end.equivalents);
        self.unready.clone_from(&end.unready);
        self.set_snap(end.late);
    }

    /// The plates' equivalents now ([`Device::equivalents`]).
    pub(crate) fn equivalents_now(&self) -> &[Option<[u16; 4]>] {
        &self.equivalents
    }

    /// Whether the run holds a refusal.
    pub(crate) fn has_error(&self) -> bool {
        self.error.is_some()
    }
}
