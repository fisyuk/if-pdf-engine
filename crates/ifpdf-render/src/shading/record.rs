//! The record of a shading draw in the prepared page. The evaluation of a shading of types 2 to 7
//! does not depend on the window, so a draw whose drawing rectangle misses the window leaves in
//! every such window the same beside its pixels, and the put keeps it: the work of its fill and of
//! its `/BBox` clip, the emptiness of its area, the uncut drawing rectangle, the sums of pieces
//! and function calls, the notes, and what it asked the converter, in order. A served call takes
//! it in place of the fill, the clip and the evaluation; all else of the draw runs as in a fresh
//! render.

use std::sync::Arc;

use ifpdf_color::function::Quirks;
use ifpdf_color::{Converter, Intent, Painted};
use ifpdf_content::{ColorSpace, GState};
use ifpdf_raster::{PixelRect, Work};

use super::color::Funcs;
use crate::Error;
use crate::device::Device;
use crate::device::areas::Tally;

/// The most words of [`Run::asked`], 64 KiB: a draw that asks more keeps no record. A colour takes
/// two words or more, so a recorded draw met fewer colours than its own cache holds (`CACHE` of
/// `color.rs`), which then was never cleared: the probe of a cut draw, which a fresh render runs
/// and the put may not have, asked the converter nothing the draw had not.
const WORDS: usize = 16 << 10;

/// The kinds of an entry of [`Run::asked`], the low bits of its first word; the other bits are the
/// number of components, the function's place in the shading's list, or the place in
/// [`Run::quirks`].
const COLOR: u32 = 0;
const QUESTION: u32 = 1;
const QUIRKS: u32 = 2;
const KIND_BITS: u32 = 2;

/// The record of a draw.
pub(crate) struct Kept {
    /// The fill of the pattern's path and whether the path left the fixed range; `None` for `sh`.
    pub(super) fill: Option<(Tally, bool)>,
    /// The frame of the gs shading group of a pattern fill ([`super::gs_frame`]).
    pub(super) frame: Option<PixelRect>,
    /// The `/BBox` clip.
    pub(super) clip: Option<Tally>,
    pub(super) left: Left,
}

/// What was left to draw.
pub(super) enum Left {
    /// The fill's area is empty.
    Nothing,
    /// The `/BBox` clip or the page leaves nothing of the area.
    Clipped,
    Drawn(Run),
}

/// The evaluation of a draw.
pub(super) struct Run {
    pub(super) facts: Facts,
    /// The sum of the costs of the shading function calls.
    ops: u64,
    /// The colours it converted, every monotonicity question at which a table's marks were decided,
    /// and the first call of each kind of quirks, in order ([`COLOR`], [`QUESTION`], [`QUIRKS`]).
    asked: Box<[u32]>,
    /// The quirks of its calls and how many calls met them.
    quirks: Box<[(Quirks, u32)]>,
}

/// What the evaluation of a draw left in the page's counts and notes, beside the converter's.
pub(super) struct Facts {
    /// The uncut drawing rectangle: the box the draw can write.
    pub(super) page: PixelRect,
    pub(super) far: bool,
    /// Whether a span left the frame of the gs shading group ([`Leaves`]).
    pub(super) leaves: Leaves,
    pub(super) pieces: u64,
    pub(super) gs_reading: Option<&'static str>,
    pub(super) by_standard: Option<&'static str>,
    pub(super) limited: Option<&'static str>,
}

/// Whether a span of a draw leaves the frame of its group (the draw's own or the probe's
/// answer), which is told by the rows of the fill that the put built.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaves {
    /// Nobody asks: no frame, no group that notes it, or the whole draw lies in the frame.
    Unasked,
    /// A span of the rows built leaves it, so one of the whole fill does.
    Some,
    /// No span of the whole fill.
    None,
    /// No span of the rows built: the other rows are not known.
    Unknown,
}

impl Kept {
    /// Whether a span leaves the frame in a window that holds none of the draw's pixels, as a fresh
    /// render of the window tells it: from the fill's rows that the window builds. `None`: the
    /// record does not tell, the draw runs.
    fn leaves(&self, run: &Run, dev: &mut Device<'_>) -> Option<bool> {
        if run.facts.leaves == Leaves::Unasked {
            return Some(false);
        }
        let rows = match self.fill {
            Some((_, false)) => dev.region_rows(None),
            _ => None,
        };
        match (rows, run.facts.leaves) {
            (Some((y0, y1)), _) if run.facts.page.y1 <= y0 || run.facts.page.y0 >= y1 => {
                Some(false)
            }
            (_, Leaves::None) => Some(false),
            (None, Leaves::Some) => Some(true),
            _ => None,
        }
    }

    /// The allocator's blocks of the record in an `Arc`.
    pub(crate) fn blocks(&self) -> u64 {
        let lists = match &self.left {
            Left::Drawn(run) => {
                crate::kept::block_of::<u32>(run.asked.len())
                    + crate::kept::block_of::<(Quirks, u32)>(run.quirks.len())
            }
            Left::Nothing | Left::Clipped => 0,
        };
        crate::kept::arc_block::<Kept>() + lists
    }
}

/// A put's draw in hand.
pub(crate) struct Put {
    at: usize,
    pub(super) fill: Option<(Tally, bool)>,
    pub(super) frame: Option<PixelRect>,
    pub(super) clip: Option<Tally>,
}

/// The start of a draw, its site: in a put its record is begun; in a served call the record to
/// take in place of the draw, where its box misses the window and the rooms left cover its need.
/// The function calls are charged here, so that a room too small leaves the draw to run live.
pub(super) fn begin(dev: &mut Device<'_>, state: &GState<'_>) -> Option<Arc<Kept>> {
    let (at, kept) = dev.shade_site(state);
    dev.shading.put = at.map(|at| Put {
        at,
        fill: None,
        frame: None,
        clip: None,
    });
    let kept = kept?;
    let room = dev.raster_limits();
    let fits = |work: &Work| work.need.work <= room.work && work.need.memory <= room.memory;
    let mut tallies = (kept.fill.iter().map(|(tally, _)| tally)).chain(&kept.clip);
    if !tallies.all(|tally| fits(&tally.peak)) {
        return None;
    }
    if let Left::Drawn(run) = &kept.left {
        let pieces = dev.limits.shade_pieces.saturating_sub(dev.shading.pieces);
        if !dev.image_cut.misses(&run.facts.page) || run.facts.pieces > pieces {
            return None;
        }
        dev.shading.leaves = kept.leaves(run, dev)?;
        dev.converter.as_mut()?.shading_sum(run.ops).ok()?;
    }
    dev.shade_served();
    Some(kept)
}

/// A put's draw ended with `left`: its record goes to the prepared page.
pub(super) fn end(dev: &mut Device<'_>, left: Left) {
    if let Some(put) = dev.shading.put.take() {
        let kept = Kept {
            fill: put.fill,
            frame: put.frame,
            clip: put.clip,
            left,
        };
        dev.keep_shade(put.at, kept);
    }
}

/// The error of a served draw whose record cannot stand for the draw after all: the caller renders
/// the call again without the records, so nobody sees it.
fn gives_way() -> Error {
    Error::Limit {
        what: "shading record",
        need: 0,
        limit: 0,
    }
}

/// The recorded blocks of the fill's area, or of the clip by the box, in place of their run.
pub(super) fn charge_blocks(dev: &mut Device<'_>, tally: &Tally) -> Result<(), Error> {
    let (need, room) = (tally.peak.need, dev.raster_limits());
    if need.work > room.work || need.memory > room.memory {
        return Err(gives_way());
    }
    dev.account_tally(tally)
}

impl Run {
    /// Asks the converter what the draw asked, in its order, and throws the answers away: its
    /// caches, links, marks, counts and notes go the course of the draw.
    pub(super) fn ask(
        &self,
        conv: &mut Converter<'_>,
        funcs: &Funcs,
        space: &Arc<ColorSpace>,
        intent: Intent,
        planes: usize,
    ) -> Result<(), Error> {
        let list = funcs.list();
        let mut out = vec![0u16; planes];
        let mut color = Vec::new();
        let mut words = self.asked.iter().copied();
        while let Some(head) = words.next() {
            let of = (head >> KIND_BITS) as usize;
            match head & ((1 << KIND_BITS) - 1) {
                COLOR => {
                    color.clear();
                    color.extend(words.by_ref().take(of).map(f32::from_bits));
                    out.fill(0);
                    match conv.convert_shade(space, &color, intent, &mut out)? {
                        Painted::Ink => {}
                        _ => return Err(gives_way()),
                    }
                }
                QUESTION => {
                    let (Some(f), Some(lo), Some(hi)) = (list.get(of), words.next(), words.next())
                    else {
                        return Err(gives_way());
                    };
                    let _ = conv.monotonic(f, &[f32::from_bits(lo)], &[f32::from_bits(hi)]);
                }
                _ => {
                    if let Some(&(quirks, times)) = self.quirks.get(of) {
                        conv.shading_quirks(quirks, times);
                    }
                }
            }
        }
        Ok(())
    }
}

/// What a put's draw asks of the converter, as it goes.
#[derive(Default)]
pub(super) struct Log {
    asked: Vec<u32>,
    quirks: Vec<(Quirks, u32)>,
    ops: u64,
    lost: bool,
}

impl Log {
    /// The draw keeps no record.
    pub(super) fn lose(&mut self) {
        self.lost = true;
        self.asked = Vec::new();
    }

    fn push(&mut self, kind: u32, of: usize, words: impl ExactSizeIterator<Item = u32>) {
        if self.lost {
            return;
        }
        if self.asked.len() + 1 + words.len() > WORDS {
            self.lose();
            return;
        }
        self.asked.push(((of as u32) << KIND_BITS) | kind);
        self.asked.extend(words);
    }

    /// A conversion of the components `c`.
    pub(super) fn color(&mut self, c: &[f32]) {
        self.push(COLOR, c.len(), c.iter().map(|v| v.to_bits()));
    }

    /// A question between `lo` and `hi` to the function `k` of the list that decided a table.
    pub(super) fn question(&mut self, k: usize, lo: f32, hi: f32) {
        self.push(QUESTION, k, [lo.to_bits(), hi.to_bits()].into_iter());
    }

    /// A call of a function of `cost` that met `quirks`.
    pub(super) fn call(&mut self, cost: u64, quirks: Quirks) {
        self.ops = self.ops.saturating_add(cost);
        if quirks == Quirks::NONE {
            return;
        }
        match self.quirks.iter_mut().find(|(met, _)| *met == quirks) {
            Some((_, times)) => *times = times.saturating_add(1),
            None => {
                self.push(QUIRKS, self.quirks.len(), std::iter::empty());
                self.quirks.push((quirks, 1));
            }
        }
    }

    /// The evaluation of the draw that ended with `facts`; `None`: no record.
    pub(super) fn run(self, facts: Facts) -> Option<Run> {
        (!self.lost).then(|| Run {
            facts,
            ops: self.ops,
            asked: self.asked.into_boxed_slice(),
            quirks: self.quirks.into_boxed_slice(),
        })
    }
}
