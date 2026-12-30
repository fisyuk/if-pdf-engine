//! An image reduced by its greatest tint ([`crate::ImageFilter::Greatest`]). A pixel of the raster
//! takes for each plate the greatest value of all samples that meet it ([`Placement::met`]), after
//! the conversion to the plates: a tint function, a palette or a `/Decode` need not rise with the
//! sample. The reduction ends in rows of one entry a pixel, and these go to the draws that exist,
//! as an image of one sample a pixel over the held area ([`Placement::of_pixels`]), upright or
//! turned as the image is.

use std::collections::VecDeque;
use std::sync::Arc;

use ifpdf_content::Flow;
use ifpdf_image::Decode;
use ifpdf_model::filter::Work as Data;
use ifpdf_raster::image::{Met, Orientation, Placement};
use ifpdf_raster::{Area, PixelRect};

use super::raw::Gather;
use super::{
    Colors, Composed, Edges, Kept, MaskRaster, NO_ENTRY, Outcome, Palette, Reader, RowColors, Rows,
    Sampler, charge, clip_pieces, columns, hold, pixels as count_pixels, release, skew_wanted,
    span,
};
use crate::Error;
use crate::band::Band;
use crate::device::Device;
use crate::list::{Cmd, CodeInks, PixelRow};

/// A value of a plate as the fold takes it: 0 is no paint, else the value over it by 1, so the
/// greatest of them is that of the samples that paint. Where the least value counts (`least`) it is
/// taken from the greatest 16-bit value first, so the fold is one.
type Tint = u32;

fn tint(value: u16, drawn: bool, least: bool) -> Tint {
    match (drawn, least) {
        (false, _) => 0,
        (true, false) => u32::from(value) + 1,
        (true, true) => u32::from(u16::MAX - value) + 1,
    }
}

/// The value of a [`Tint`] over 0.
fn value(tint: Tint, least: bool) -> u16 {
    let value = tint.saturating_sub(1).min(u32::from(u16::MAX)) as u16;
    if least { u16::MAX - value } else { value }
}

/// What a reduced draw is of.
pub(super) struct Place<'a> {
    /// The image as it lies.
    pub(super) placement: &'a Placement,
    pub(super) held: PixelRect,
    pub(super) area: &'a Arc<Area>,
    /// The planes, each with whether its least value counts.
    pub(super) least: &'a [bool],
    /// Under the compositor a pixel painted in part goes towards the light; `None`: it is not
    /// painted.
    pub(super) light: Option<bool>,
    pub(super) bits: u8,
    /// Each sample is read by its place or has several components: no table by its raw value.
    pub(super) by_row: bool,
    /// The `/Mask` stream.
    pub(super) open: Option<&'a MaskRaster>,
}

/// The colours of an image; `None`: a stencil or a mask, whose values stand ([`Values::fixed`]).
type With<'a, 'b, 'c> = Option<(&'a mut Colors, &'b mut Sampler<'c>)>;

/// The samples of an image of one component and at most 8 bits by their raw values: each value
/// converted once, at its first sample under the held area.
struct Values {
    planes: usize,
    /// 256 [`Tint`]s a plane.
    tints: Vec<Tint>,
    met: [bool; 256],
    /// The raw values not met yet.
    unmet: usize,
    /// The met values that paint nothing.
    hides: [bool; 256],
    hiding: bool,
}

impl Values {
    fn new(bits: u8, planes: usize) -> Values {
        Values {
            planes,
            tints: vec![0; planes.saturating_mul(256)],
            met: [false; 256],
            unmet: 1 << bits.min(8),
            hides: [false; 256],
            hiding: false,
        }
    }

    /// Those of a stencil or a mask: `values` where the number by `decode` is 0, else no paint.
    fn fixed(
        bits: u8,
        decode: &Decode,
        (values, mask): (&[u16], &[bool]),
        least: &[bool],
    ) -> Values {
        let mut fixed = Values::new(bits, least.len());
        let bits = bits.min(8);
        for v in 0..=u8::MAX >> (8 - bits) {
            let mut number = [0f32; 1];
            decode.numbers(&[v << (8 - bits)], 0, &mut number);
            let paints = number[0] == 0.0;
            let tints = (values.iter().zip(mask).zip(least))
                .map(|((&value, &drawn), &least)| tint(value, drawn && paints, least));
            fixed.set(v, tints);
        }
        fixed
    }

    fn lacks(&self, v: u8) -> bool {
        self.unmet > 0 && self.met.get(usize::from(v)) == Some(&false)
    }

    fn hides(&self, v: u8) -> bool {
        self.hiding && self.hides.get(usize::from(v)) == Some(&true)
    }

    fn set(&mut self, v: u8, tints: impl Iterator<Item = Tint>) {
        let v = usize::from(v);
        let mut any = false;
        for (table, tint) in self.tints.chunks_mut(256).zip(tints) {
            any |= tint > 0;
            if let Some(slot) = table.get_mut(v) {
                *slot = tint;
            }
        }
        if let Some(met) = self.met.get_mut(v) {
            *met = true;
        }
        if let Some(hides) = self.hides.get_mut(v) {
            *hides = !any;
        }
        self.hiding |= !any;
        self.unmet = self.unmet.saturating_sub(1);
    }

    fn of(&self, v: u8, p: usize) -> Tint {
        (self.tints.get(p * 256 + usize::from(v)).copied()).unwrap_or(0)
    }

    /// The raw value `v` at sample `i` of `row`, the image row `j`.
    fn meet(
        &mut self,
        dev: &mut Device<'_>,
        (colors, sampler): (&mut Colors, &mut Sampler<'_>),
        (row, j): (&[u8], u32),
        (v, i): (u8, u32),
        least: &[bool],
    ) -> Result<(), Error> {
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_begin();
        }
        let outcome = sampler.outcome(dev, colors, row, i, j);
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_end();
        }
        match outcome? {
            (Outcome::Slot(k), _) => {
                let (values, mask) = colors.slot(k);
                let tints = (values.iter().zip(mask).zip(least))
                    .map(|((&value, &drawn), &least)| tint(value, drawn, least));
                self.set(v, tints);
            }
            _ => self.set(v, (0..self.planes).map(|_| 0)),
        }
        Ok(())
    }
}

/// How the rows of a draw are read and folded.
enum Read {
    /// One bit a sample: whole rows by OR, of the samples and of their complements, so that a pixel
    /// has a 1 or a 0 where a bit of its samples stands in one or the other.
    Bits(Values),
    /// One component of at most 8 bits.
    Table(Values, Gather),
    /// Any other samples: the palette of each row, on workers after the first one where the store
    /// or the data hold the rows.
    Rows {
        record: Option<Arc<Kept>>,
        ahead: Option<crate::ahead::colors::Ahead<RowColors>>,
    },
}

/// The samples of a draw under the held area, a row at a time.
struct Samples<'a> {
    read: Read,
    least: &'a [bool],
    /// The samples `[from, to)` of a row, and each of them.
    range: (u32, u32),
    order: Vec<u32>,
    /// The end of the image rows wanted.
    end: u32,
    /// The samples of the row, `range` of them a plane; not with [`Read::Bits`].
    tints: Vec<Tint>,
    /// The samples of the row that paint nothing, where there is one.
    hides: Vec<bool>,
}

impl<'a> Samples<'a> {
    fn new(
        dev: &Device<'_>,
        (opened, work): (&mut Reader<'_>, &Data),
        place: &Place<'a>,
        fixed: Option<Values>,
        (range, end): ((u32, u32), u32),
    ) -> Samples<'a> {
        let order: Vec<u32> = (range.0..range.1).collect();
        let planes = place.least.len();
        let read = if place.by_row {
            let ahead = dev.ahead_workers() > 0 && !dev.ahead_band();
            Read::Rows {
                record: ahead.then(|| opened.replay(work)).flatten(),
                ahead: None,
            }
        } else {
            let values = fixed.unwrap_or_else(|| Values::new(place.bits, planes));
            match place.placement.orientation {
                Orientation::Portrait | Orientation::Landscape if place.bits == 1 => {
                    Read::Bits(values)
                }
                _ => Read::Table(values, Gather::new(place.bits, &order)),
            }
        };
        Samples {
            read,
            least: place.least,
            range,
            order,
            end,
            tints: Vec::new(),
            hides: Vec::new(),
        }
    }

    /// The row `j`: its raw values not met before converted in the order of their first samples, or
    /// all its samples, and the tints of each for the fold.
    fn meet(
        &mut self,
        dev: &mut Device<'_>,
        with: &mut With<'_, '_, '_>,
        (row, j): (&[u8], u32),
    ) -> Result<(), Error> {
        let n = self.order.len();
        self.hides.clear();
        match &mut self.read {
            Read::Bits(values) => {
                if values.unmet > 0
                    && let Some((colors, sampler)) = with.as_mut()
                {
                    let mut new: Vec<(u32, u8)> = [0u8, 1]
                        .into_iter()
                        .filter(|&v| values.lacks(v))
                        .filter_map(|v| Some((first_bit(row, self.range, v == 0)?, v)))
                        .collect();
                    new.sort_unstable();
                    for (i, v) in new {
                        values.meet(dev, (colors, sampler), (row, j), (v, i), self.least)?;
                    }
                }
            }
            Read::Table(values, gather) => {
                let bytes = gather.row(row, &self.order);
                if values.unmet > 0
                    && let Some((colors, sampler)) = with.as_mut()
                {
                    for (&v, i) in bytes.iter().zip(self.range.0..) {
                        if values.lacks(v) {
                            let with = (&mut **colors, &mut **sampler);
                            values.meet(dev, with, (row, j), (v, i), self.least)?;
                        }
                    }
                }
                self.tints.resize(self.least.len().saturating_mul(n), 0);
                let tables = values.tints.chunks(256);
                for (tints, table) in self.tints.chunks_mut(n.max(1)).zip(tables) {
                    for (tint, &v) in tints.iter_mut().zip(&bytes) {
                        *tint = table.get(usize::from(v)).copied().unwrap_or(0);
                    }
                }
                if values.hiding {
                    self.hides.extend(bytes.iter().map(|&v| values.hides(v)));
                }
            }
            Read::Rows { record, ahead } => {
                let Some((colors, sampler)) = with.as_mut() else {
                    return Ok(());
                };
                // After the first row that converted a colour, the later ones go ahead.
                let len = self.range.1 as usize;
                if colors.plain.is_some()
                    && let Some(kept) = record.take()
                {
                    let order = (self.order.clone(), len);
                    let rows = (None, (j, self.end));
                    *ahead = RowColors::start(dev, colors, sampler, kept, order, None, rows);
                }
                let mut palette = match RowColors::take(dev, sampler, ahead.as_mut(), j) {
                    Some(palette) => palette,
                    None => {
                        let order = self.order.iter().copied();
                        let planes = self.least.len();
                        Palette::build(dev, colors, sampler, (row, j), order, len, planes)
                    }
                };
                RowColors::met(colors, ahead.as_mut());
                if let Some((_, error)) = palette.failed.take() {
                    return Err(error);
                }
                self.tints.clear();
                self.tints.resize(self.least.len().saturating_mul(n), 0);
                let mut hiding = false;
                for (at, &i) in self.order.iter().enumerate() {
                    let Some((values, mask)) = palette.entry(i) else {
                        hiding = true;
                        continue;
                    };
                    for (p, ((&v, &drawn), &least)) in
                        (values.iter().zip(mask).zip(self.least)).enumerate()
                    {
                        if let Some(slot) = self.tints.get_mut(p * n + at) {
                            *slot = tint(v, drawn, least);
                        }
                    }
                }
                if hiding {
                    let hidden = |&i: &u32| palette.entry(i).is_none();
                    self.hides.extend(self.order.iter().map(hidden));
                }
            }
        }
        Ok(())
    }

    fn end(self, dev: &mut Device<'_>) {
        if let Read::Rows { ahead, .. } = self.read {
            crate::ahead::colors::end(dev, ahead);
        }
    }
}

/// A line of pixels across the rows, open while image rows still meet it.
struct Line {
    /// Its pixel across the rows.
    at: i32,
    /// [`Read::Bits`]: the bytes of the row under the held area, has a 1 and has a 0.
    ones: Vec<u8>,
    zeros: Vec<u8>,
    /// Else a row of a [`Tint`] a pixel for each plane, and the pixels with a sample that paints
    /// nothing, where a row has one.
    tints: Vec<Tint>,
    part: Vec<bool>,
}

/// The first bit of a row set in the samples `[from, to)`, of its bytes or, `inverted`, of their
/// complements.
fn first_bit(row: &[u8], (from, to): (u32, u32), inverted: bool) -> Option<u32> {
    let mut i = from;
    while i < to {
        let byte = row.get(i as usize / 8).copied().unwrap_or(0);
        let byte = (if inverted { !byte } else { byte }) << (i % 8);
        if byte != 0 {
            let at = i + byte.leading_zeros();
            return (at < to).then_some(at);
        }
        i = (i / 8 + 1) * 8;
    }
    None
}

/// Whether a bit of `bits` stands in the samples `[from, to)`, one or more; the bits begin with
/// sample 0 and have 8 bytes to spare.
fn any_bit(bits: &[u8], from: u32, to: u32) -> bool {
    let n = to - from;
    let at = from as usize / 8;
    if n <= 56
        && let Some(word) = bits.get(at..).and_then(|b| b.first_chunk::<8>())
    {
        return (u64::from_be_bytes(*word) << (from % 8)) >> (64 - n) != 0;
    }
    first_bit(bits, (from, to), false).is_some()
}

/// A bit row that `row` is folded into, from its byte `from`.
fn fold_bits(into: &mut [u8], row: &[u8], from: usize, inverted: bool) {
    let row = row.get(from..).unwrap_or_default();
    // A sample past the data is 0 ([`ifpdf_image::Decode::sample`]).
    if inverted {
        let have = row.len().min(into.len());
        let (with, past) = into.split_at_mut(have);
        for (into, byte) in with.iter_mut().zip(row) {
            *into |= !byte;
        }
        past.fill(0xff);
    } else {
        for (into, byte) in into.iter_mut().zip(row) {
            *into |= byte;
        }
    }
}

/// The finished lines of a draw: the draws of an image of one sample a pixel.
struct Out<'a> {
    grid: Placement,
    held: PixelRect,
    area: Arc<Area>,
    least: &'a [bool],
    light: Option<bool>,
    order: Vec<u32>,
    edges: Option<Edges>,
    /// The turned rows painted in phase B, without the compositor.
    rows: Option<Rows>,
    /// The rows as commands under the compositor's fill list.
    composed: Option<Composed>,
    /// The upright rows go to the bands by [`Out::pixels`].
    list: bool,
    /// The table of the last of them.
    table: Option<Arc<CodeInks>>,
    /// A command of the draw is in the list (the clip runs are counted with the first one).
    sent: bool,
    open: Option<&'a MaskRaster>,
    /// The spans make a region ([`Device::tiling_collecting`]): a pixel is in it or not.
    region: bool,
    /// The lines are of a `/Mask` and go here.
    raster: Option<&'a mut MaskRaster>,
}

/// The entries of a line: `planes` values and drawn flags each.
type Entries<'a> = (&'a [u16], &'a [bool]);

impl<'a> Out<'a> {
    fn new(dev: &Device<'_>, place: &Place<'a>, turned: bool) -> Out<'a> {
        let region = dev.tiling_collecting();
        let composing = dev.composing();
        let grid = Placement::of_pixels(&place.held, turned);
        let list = matches!(dev.target, crate::list::Target::List(_)) && !region && !composing;
        let order: Vec<u32> = (0..grid.width).collect();
        let composed = (composing && !region && !place.held.is_empty())
            .then(|| dev.compose_row_frame())
            .flatten()
            .and_then(|frame| Composed::new(&grid, place.held, place.area, frame, &order));
        let rows = (list && turned)
            .then(|| Rows::new(&grid, place.held, place.area, place.least.len()))
            .flatten();
        Out {
            order,
            composed,
            list: list && !turned,
            table: None,
            sent: false,
            edges: (!turned).then(|| Edges::new(&grid, &place.held)).flatten(),
            rows,
            grid,
            held: place.held,
            area: Arc::clone(place.area),
            least: place.least,
            light: place.light,
            open: place.open,
            region,
            raster: None,
        }
    }

    /// The finished line at the pixel `at` across the rows: the entry of each pixel in `index`,
    /// [`NO_ENTRY`] where nothing paints it, and which are painted in part: `part`, or `edge`, or
    /// outside the pixels `whole` that the image covers along the line.
    fn line<T: Copy + PartialEq + Into<u32>>(
        &mut self,
        dev: &mut Device<'_>,
        at: i32,
        index: &[T],
        (values, mask): Entries<'_>,
        (part, edge, whole): (&dyn Fn(usize) -> bool, bool, (i32, i32)),
    ) -> Result<(), Error> {
        let planes = self.least.len().max(1);
        let entries = values.len() / planes;
        let turned = self.edges.is_none();
        let first = if turned { self.held.y0 } else { self.held.x0 };
        let empty = |k: usize| {
            !(mask.get(k * planes..).unwrap_or_default().iter())
                .take(planes)
                .any(|&drawn| drawn)
        };
        let empties: Vec<bool> = (0..entries).map(empty).collect();
        let mut line = Vec::with_capacity(index.len());
        let mut parts = false;
        for (n, &k) in index.iter().enumerate() {
            let k: u32 = k.into();
            let x = first.saturating_add_unsigned(n as u32);
            let (px, py) = if turned { (at, x) } else { (x, at) };
            if empties.get(k as usize) != Some(&false)
                || self.open.is_some_and(|open| !open.at(py, px))
            {
                line.push(NO_ENTRY);
                continue;
            }
            let part = !self.region
                && (edge
                    || !(whole.0..whole.1).contains(&x)
                    || part(n)
                    || self.open.is_some_and(|open| !open.whole(py, px)));
            parts |= part;
            line.push(if part { k + entries as u32 } else { k });
        }
        if let Some(raster) = self.raster.as_mut() {
            for (&k, x) in line.iter().zip(first..) {
                let (px, py) = if turned { (at, x) } else { (x, at) };
                if k != NO_ENTRY {
                    raster.set(py, px, px + 1);
                    if (k as usize) < entries {
                        raster.set_whole(py, px);
                    }
                }
            }
            return charge(dev, index.len() as u64);
        }
        if !parts {
            return self.send(dev, at, &line, (values, mask), entries);
        }
        let (values, mask) = (values.repeat(2), mask.repeat(2));
        self.send(dev, at, &line, (&values, &mask), entries)
    }

    /// The line with the entries from `parts` on for the pixels painted in part.
    fn send(
        &mut self,
        dev: &mut Device<'_>,
        at: i32,
        index: &[u32],
        (values, mask): Entries<'_>,
        parts: usize,
    ) -> Result<(), Error> {
        if self.list && self.pixels(dev, at, index, (values, mask), parts)? {
            return charge(dev, index.len() as u64);
        }
        let in_part = |k: u32| k != NO_ENTRY && k as usize >= parts;
        if !index.iter().any(|&k| in_part(k)) {
            return self.plain(dev, at, index.to_vec(), (values, mask));
        }
        let plain: Vec<u32> = (index.iter())
            .map(|&k| if in_part(k) { NO_ENTRY } else { k })
            .collect();
        if plain.iter().any(|&k| k != NO_ENTRY) {
            self.plain(dev, at, plain, (values, mask))?;
        }
        charge(dev, index.len() as u64)?;
        let (planes, turned) = (self.least.len(), self.edges.is_none());
        let first = if turned { self.held.y0 } else { self.held.x0 };
        let mut n = 0;
        while let Some(&k) = index.get(n) {
            let from = n;
            n += 1;
            while !turned && index.get(n) == Some(&k) {
                n += 1;
            }
            let k = k as usize;
            if k < parts || k == NO_ENTRY as usize {
                continue;
            }
            let (Some(values), Some(mask)) = (
                values.get(k * planes..(k + 1) * planes),
                mask.get(k * planes..(k + 1) * planes),
            ) else {
                continue;
            };
            let (a, b) = (first + from as i32, first + n as i32);
            let (y, a, b) = if turned { (a, at, at + 1) } else { (at, a, b) };
            clip_pieces(&self.area, y, a, b, |a, b| {
                further(dev, y, (a, b), (values, mask), self.light)
            })?;
        }
        Ok(())
    }

    /// The line painted over what is below.
    fn plain(
        &mut self,
        dev: &mut Device<'_>,
        at: i32,
        index: Vec<u32>,
        (values, mask): Entries<'_>,
    ) -> Result<(), Error> {
        let left = dev.limits.work.saturating_sub(dev.spent.work);
        let planes = self.least.len();
        let j = match self.edges {
            Some(_) => at.abs_diff(self.held.y0),
            None => at.abs_diff(self.held.x0),
        };
        if self.composed.is_none()
            && let Some(edges) = &self.edges
        {
            charge(dev, index.len() as u64)?;
            return edges.runs(edges.extent(), &index, |a, b, k| {
                let k = (k as usize).saturating_mul(planes);
                match (values.get(k..k + planes), mask.get(k..k + planes)) {
                    (Some(values), Some(mask)) => {
                        span(dev, &self.area, at, a, b, values, mask, None, None)
                    }
                    _ => Ok(()),
                }
            });
        }
        let mut palette = Palette {
            index,
            values: values.to_vec(),
            mask: mask.to_vec(),
            planes,
            failed: None,
            made: None,
        };
        if let Some(composed) = self.composed.as_mut()
            && let Some(result) = palette.compose(dev, composed, j, left)
        {
            return result;
        }
        if let Some(rows) = self.rows.as_mut()
            && let Some(extent) = self.grid.row_extent(j, &self.held)
            && rows.fits(dev, extent, left)
        {
            return rows.paint(dev, palette, &self.grid, &self.order, j, extent, left);
        }
        let done = palette.paint(dev, &self.grid, j, &self.held, left, &self.area, None, None)?;
        charge(dev, done)
    }

    /// The finished upright line `y` as one command, its pixels counted; `false`: it has too many
    /// entries for it, or they do not all paint the same planes, and it goes by runs. The entries
    /// from `parts` on are those of pixels painted in part.
    fn pixels(
        &mut self,
        dev: &mut Device<'_>,
        y: i32,
        index: &[u32],
        (values, mask): Entries<'_>,
        parts: usize,
    ) -> Result<bool, Error> {
        let planes = self.least.len().max(1);
        let entries = values.len() / planes;
        // The last code is of the pixels nothing paints.
        if entries >= 256 || self.held.x0 < 0 || y < 0 {
            return Ok(false);
        }
        let mut used = [false; 256];
        let mut codes = Vec::with_capacity(index.len());
        for &k in index {
            let k = (k as usize).min(entries);
            if let Some(used) = used.get_mut(k) {
                *used = true;
            }
            codes.push(k as u8);
        }
        let mut sets =
            (mask.chunks(planes).zip(used)).filter_map(|(set, used)| used.then_some(set));
        let Some(drawn) = sets.next() else {
            return Ok(true);
        };
        if sets.any(|set| set != drawn) {
            return Ok(false);
        }
        let gaps = used.get(entries) == Some(&true);
        let mut count = 0u64;
        clip_pieces(&self.area, y, self.held.x0, self.held.x1, |a, b| {
            let codes = codes.get(self.held.x0.abs_diff(a) as usize..);
            let codes = codes
                .unwrap_or_default()
                .iter()
                .take(b.abs_diff(a) as usize);
            count += match gaps {
                true => codes.filter(|&&k| usize::from(k) < entries).count() as u64,
                false => codes.len() as u64,
            };
            Ok(())
        })?;
        if count == 0 {
            return Ok(true);
        }
        count_pixels(dev, count)?;
        let crate::list::Target::List(sink) = &mut dev.target else {
            return Ok(true);
        };
        let mut own = 0;
        let same = |table: &Arc<CodeInks>| {
            *table.values == *values && *table.drawn == *drawn && table.parts == parts
        };
        let table = match self.table.take().filter(same) {
            Some(table) => table,
            None => {
                let table = Arc::new(CodeInks {
                    values: values.into(),
                    drawn: drawn.into(),
                    parts,
                });
                let (bytes, blocks) = table.size();
                sink.charge(0, blocks);
                own += bytes;
                table
            }
        };
        if !self.sent {
            own += match &*self.area {
                Area::Rect(_) => 0,
                Area::Runs(runs) | Area::Cut { runs, .. } => runs.memory() as usize,
            };
            sink.charge_area(&self.area);
            self.sent = true;
        }
        let bytes = std::mem::size_of::<PixelRow>() + codes.len() + own;
        let row = PixelRow {
            y,
            x0: self.held.x0,
            codes: crate::kept::boxed(codes),
            table: Arc::clone(&table),
            area: Arc::clone(&self.area),
        };
        sink.push(Cmd::PixelRow(Box::new(row)), bytes);
        self.table = Some(table);
        Ok(true)
    }
}

/// Phase B of a finished upright line: its pixels through the clip.
pub(crate) fn paint_codes(band: &mut Band, row: &PixelRow) -> Result<(), Error> {
    let end = row.x0.saturating_add_unsigned(row.codes.len() as u32);
    clip_pieces(&row.area, row.y, row.x0, end, |a, b| {
        let codes = a.abs_diff(row.x0) as usize..b.abs_diff(row.x0) as usize;
        match (columns(row.y, a, b), row.codes.get(codes)) {
            (Some((a, _)), Some(codes)) => band.codes(row.y, a, codes, &row.table),
            _ => Ok(()),
        }
    })
}

/// A piece of a line whose pixels are painted in part: each keeps for each plate the further of
/// what is there and what the paint gives.
fn further(
    dev: &mut Device<'_>,
    y: i32,
    (x0, x1): (i32, i32),
    (values, mask): Entries<'_>,
    light: Option<bool>,
) -> Result<(), Error> {
    let Some(light) = light else {
        return Ok(());
    };
    if dev.composing() {
        return dev.compose_part_span(y, (x0, x1), values, mask, light);
    }
    let Some((x0, x1)) = columns(y, x0, x1) else {
        return Ok(());
    };
    count_pixels(dev, (x1 - x0) as u64)?;
    dev.target.part(y, (x0, x1), values, mask)
}

/// The state of a filtered draw of an upright or turned image.
struct Upright<'a> {
    samples: Samples<'a>,
    along: &'a Met,
    across: &'a Met,
    open: VecDeque<Line>,
    /// Lines given back.
    spare: Vec<Line>,
    /// The entry of each pixel of a finished line, and the entries.
    codes: Vec<u8>,
    index: Vec<u32>,
    values: Vec<u16>,
    mask: Vec<bool>,
}

impl Upright<'_> {
    /// Image row `j` into the lines it meets; those no later row meets go to `out`.
    fn row(
        &mut self,
        dev: &mut Device<'_>,
        with: &mut With<'_, '_, '_>,
        (row, j): (&[u8], u32),
        lines: (i64, i64),
        out: &mut Out<'_>,
    ) -> Result<(), Error> {
        self.samples.meet(dev, with, (row, j))?;
        // Nothing of the image paints from the sample on whose tint function failed.
        if with.as_ref().is_some_and(|(colors, _)| colors.left) {
            self.open.clear();
            return Ok(());
        }
        let from = i64::from(self.across.from);
        let end = from + self.across.steps.len() as i64;
        for at in lines.0.max(from)..lines.1.min(end) {
            let at = at as i32;
            if self.open.iter().all(|line| line.at != at) {
                let line = self.fresh(at);
                self.open.push_back(line);
            }
            if let Some(line) = self.open.iter_mut().find(|line| line.at == at) {
                fold(&self.samples, self.along, line, row);
            }
        }
        while let Some(line) = self.open.front() {
            let steps = (self.across.steps).get(line.at.abs_diff(self.across.from) as usize);
            if steps.is_some_and(|&(_, end)| end > j + 1) {
                break;
            }
            self.close(dev, out, false)?;
        }
        Ok(())
    }

    fn fresh(&mut self, at: i32) -> Line {
        let mut line = self.spare.pop().unwrap_or(Line {
            at,
            ones: Vec::new(),
            zeros: Vec::new(),
            tints: Vec::new(),
            part: Vec::new(),
        });
        line.at = at;
        line.part.clear();
        let (from, to) = self.samples.range;
        if matches!(self.samples.read, Read::Bits(_)) {
            // 8 bytes to spare for [`any_bit`].
            let bytes = (to.div_ceil(8) - from / 8) as usize + 8;
            for bits in [&mut line.ones, &mut line.zeros] {
                bits.clear();
                bits.resize(bytes, 0);
            }
        } else {
            let planes = self.samples.least.len();
            line.tints.clear();
            line.tints
                .resize(planes.saturating_mul(self.along.steps.len()), 0);
        }
        line
    }

    /// The first open line is finished; `short`: the data end before its rows do.
    fn close(&mut self, dev: &mut Device<'_>, out: &mut Out<'_>, short: bool) -> Result<(), Error> {
        let Some(line) = self.open.pop_front() else {
            return Ok(());
        };
        let least = self.samples.least;
        let edge = short || !(self.across.whole.0..self.across.whole.1).contains(&line.at);
        self.values.clear();
        self.mask.clear();
        let result = if let Read::Bits(values) = &self.samples.read {
            // Entry 1: a 0 alone, 2: a 1 alone, 3: both; 0 does not come up.
            for code in 0..4u8 {
                for (p, &least) in least.iter().enumerate() {
                    let of = |v: u8| {
                        if code >> v & 1 == 1 {
                            values.of(v, p)
                        } else {
                            0
                        }
                    };
                    let tint = of(0).max(of(1));
                    self.values.push(value(tint, least));
                    self.mask.push(tint > 0);
                }
            }
            let first = self.samples.range.0 / 8 * 8;
            self.codes.clear();
            self.codes
                .extend(self.along.steps.iter().map(|&(from, to)| {
                    let (from, to) = (from - first, to - first);
                    u8::from(any_bit(&line.zeros, from, to))
                        | u8::from(any_bit(&line.ones, from, to)) << 1
                }));
            let hides = values.hides(0) || values.hides(1);
            let codes = &self.codes;
            let part = |n: usize| hides && codes.get(n) == Some(&3);
            let entries = (&*self.values, &*self.mask);
            out.line(
                dev,
                line.at,
                codes,
                entries,
                (&part, edge, self.along.whole),
            )
        } else {
            let n = self.along.steps.len();
            let at = |x: usize, p: usize| line.tints.get(p * n + x).copied().unwrap_or(0);
            let entries = (&mut self.index, &mut self.values, &mut self.mask);
            entries_of(n, &at, least, entries);
            let part = |n: usize| line.part.get(n) == Some(&true);
            let entries = (&*self.values, &*self.mask);
            out.line(
                dev,
                line.at,
                &self.index,
                entries,
                (&part, edge, self.along.whole),
            )
        };
        self.spare.push(line);
        result
    }
}

/// The entries of a line of `n` pixels whose tints `at` gives by pixel and plane, a run of equal
/// ones sharing one.
fn entries_of(
    n: usize,
    at: &dyn Fn(usize, usize) -> Tint,
    least: &[bool],
    (index, values, mask): (&mut Vec<u32>, &mut Vec<u16>, &mut Vec<bool>),
) {
    let planes = 0..least.len();
    index.clear();
    values.clear();
    mask.clear();
    let mut entries = 0u32;
    for x in 0..n {
        let same = x > 0 && planes.clone().all(|p| at(x, p) == at(x - 1, p));
        let k = match index.last() {
            Some(&k) if same => k,
            _ if planes.clone().all(|p| at(x, p) == 0) => NO_ENTRY,
            _ => {
                for (p, &least) in least.iter().enumerate() {
                    values.push(value(at(x, p), least));
                    mask.push(at(x, p) > 0);
                }
                entries += 1;
                entries - 1
            }
        };
        index.push(k);
    }
}

/// The samples of the row met last into `line`; `row` is its bytes.
fn fold(samples: &Samples<'_>, along: &Met, line: &mut Line, row: &[u8]) {
    let first = samples.range.0;
    if matches!(samples.read, Read::Bits(_)) {
        let from = first as usize / 8;
        // The spare bytes hold no sample.
        let bytes = line.ones.len().saturating_sub(8);
        let ones = line.ones.get_mut(..bytes).unwrap_or_default();
        fold_bits(ones, row, from, false);
        let zeros = line.zeros.get_mut(..bytes).unwrap_or_default();
        fold_bits(zeros, row, from, true);
        return;
    }
    let of = |&(from, to): &(u32, u32)| (from - first) as usize..(to - first) as usize;
    let n = along.steps.len().max(1);
    let planes = samples.tints.chunks(samples.order.len().max(1));
    for (tints, plane) in line.tints.chunks_mut(n).zip(planes) {
        for (tint, steps) in tints.iter_mut().zip(&along.steps) {
            let met = plane.get(of(steps)).unwrap_or_default();
            *tint = met.iter().copied().fold(*tint, Tint::max);
        }
    }
    if !samples.hides.is_empty() {
        line.part.resize(along.steps.len(), false);
        for (part, steps) in line.part.iter_mut().zip(&along.steps) {
            *part |= (samples.hides.get(of(steps)).unwrap_or_default()).contains(&true);
        }
    }
}

/// The pixels of a skewed image: finished only with its last row, so all are held at once.
struct Skewed<'a> {
    held: PixelRect,
    least: &'a [bool],
    /// A 16-bit value a plane for each pixel, as [`tint`] has it before the 1.
    values: Vec<u16>,
    /// [`PAINTED`] and [`IN_PART`] of each pixel.
    marks: Vec<u8>,
    /// The planes every sample paints up to now; `drawn`: those of each pixel, once two samples
    /// differ in them.
    set: Option<Vec<bool>>,
    drawn: Vec<bool>,
}

const PAINTED: u8 = 1;
const IN_PART: u8 = 2;

impl Skewed<'_> {
    /// The sample `at` of the row `samples` met last at the pixels `[x0, x1)` of the row `y`.
    fn sample(&mut self, samples: &Samples<'_>, at: usize, (y, x0, x1): (i32, i32, i32)) {
        let planes = self.least.len();
        let width = self.held.x1.abs_diff(self.held.x0) as usize;
        let n = samples.order.len();
        let tint = |p: usize| samples.tints.get(p * n + at).copied().unwrap_or(0);
        let from = y.abs_diff(self.held.y0) as usize * width;
        let hides = samples.hides.get(at) == Some(&true);
        let pixels = from + x0.abs_diff(self.held.x0) as usize..;
        for pixel in pixels.take(x1.abs_diff(x0) as usize) {
            let Some(mark) = self.marks.get_mut(pixel) else {
                return;
            };
            if hides {
                *mark |= IN_PART;
                continue;
            }
            let fresh = *mark & PAINTED == 0;
            *mark |= PAINTED;
            for p in 0..planes {
                let tint = tint(p);
                let Some(slot) = self.values.get_mut(pixel * planes + p) else {
                    return;
                };
                let value = tint.saturating_sub(1) as u16;
                *slot = if fresh { value } else { value.max(*slot) };
                if let Some(drawn) = self.drawn.get_mut(pixel * planes + p) {
                    *drawn = tint > 0 || !fresh && *drawn;
                }
            }
        }
    }

    /// The planes the samples of the row paint: where they are not those of all before, each pixel
    /// gets its own, their memory reserved; the bytes of it.
    fn planes(&mut self, dev: &mut Device<'_>, samples: &Samples<'_>) -> Result<u64, Error> {
        let (planes, n) = (self.least.len(), samples.order.len());
        if !self.drawn.is_empty() {
            return Ok(0);
        }
        for at in 0..n {
            if samples.hides.get(at) == Some(&true) {
                continue;
            }
            let of = |p: usize| samples.tints.get(p * n + at).is_some_and(|&tint| tint > 0);
            let Some(set) = &self.set else {
                self.set = Some((0..planes).map(of).collect());
                continue;
            };
            if set.iter().enumerate().any(|(p, &drawn)| of(p) != drawn) {
                let need = self.values.len() as u64;
                hold(dev, 0, need)?;
                self.drawn = set.repeat(self.marks.len());
                return Ok(need);
            }
        }
        Ok(0)
    }

    /// The finished rows to `out`.
    fn paint(
        &self,
        dev: &mut Device<'_>,
        placement: &Placement,
        out: &mut Out<'_>,
    ) -> Result<(), Error> {
        let planes = self.least.len();
        let width = self.held.x1.abs_diff(self.held.x0) as usize;
        let (mut index, mut values, mut mask) = (Vec::new(), Vec::new(), Vec::new());
        for (n, y) in (self.held.y0..self.held.y1).enumerate() {
            if dev.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let from = n * width;
            let marks = self.marks.get(from..from + width).unwrap_or_default();
            let painted = |mark: &u8| mark & PAINTED > 0;
            if !marks.iter().any(painted) {
                continue;
            }
            let at = |x: usize, p: usize| -> Tint {
                let slot = (from + x) * planes + p;
                let drawn = match self.drawn.get(slot) {
                    Some(&drawn) => drawn,
                    None => (self.set.as_ref()).is_some_and(|set| set.get(p) == Some(&true)),
                };
                match marks.get(x).is_some_and(painted) && drawn {
                    true => u32::from(self.values.get(slot).copied().unwrap_or(0)) + 1,
                    false => 0,
                }
            };
            entries_of(width, &at, self.least, (&mut index, &mut values, &mut mask));
            // The pixels of a row that the image covers whole follow one another.
            let covers = |x: &i32| placement.covers(*x, y);
            let whole = match (self.held.x0..self.held.x1).find(covers) {
                Some(a) => {
                    let b = (a..self.held.x1).rev().find(covers);
                    (a, b.map_or(a, |b| b + 1))
                }
                None => (0, 0),
            };
            let part = |x: usize| marks.get(x).is_some_and(|mark| mark & IN_PART > 0);
            out.line(dev, y, &index, (&values, &mask), (&part, false, whole))?;
        }
        Ok(())
    }
}

/// The answer of the reading and the error of the draw, as [`super::draw_opened`] has them.
type Drawn = (
    Result<ifpdf_image::Notes, ifpdf_image::Error>,
    Option<Error>,
);

/// An image reduced by its greatest tint and painted.
pub(super) fn draw(
    dev: &mut Device<'_>,
    opened: &mut Reader<'_>,
    work: &mut Data,
    place: &Place<'_>,
    (colors, sampler): (&mut Colors, &mut Sampler<'_>),
) -> Drawn {
    reduce(
        dev,
        (opened, work),
        place,
        Some((colors, sampler)),
        None,
        None,
    )
}

/// A stencil mask whose samples of the number 0 by `decode` paint `ink`.
pub(super) fn stencil(
    dev: &mut Device<'_>,
    opened: &mut Reader<'_>,
    work: &mut Data,
    place: &Place<'_>,
    (decode, ink): (&Decode, Entries<'_>),
) -> Drawn {
    let values = Values::fixed(place.bits, decode, ink, place.least);
    reduce(dev, (opened, work), place, None, Some(values), None)
}

/// A `/Mask` stream into `raster`: the pixels a sample of the number 0 opens, and those that all
/// samples open.
pub(super) fn mask(
    dev: &mut Device<'_>,
    opened: &mut Reader<'_>,
    work: &mut Data,
    place: &Place<'_>,
    (decode, raster): (&Decode, &mut MaskRaster),
) -> Drawn {
    let values = Values::fixed(place.bits, decode, (&[0], &[true]), place.least);
    reduce(dev, (opened, work), place, None, Some(values), Some(raster))
}

fn reduce(
    dev: &mut Device<'_>,
    (opened, work): (&mut Reader<'_>, &mut Data),
    place: &Place<'_>,
    mut with: With<'_, '_, '_>,
    fixed: Option<Values>,
    raster: Option<&mut MaskRaster>,
) -> Drawn {
    let placement = place.placement;
    let (j0, j1) = placement.met_rows(&place.held);
    let met = placement.met(&place.held);
    let range = match &met {
        Some((along, _)) => (along.steps.iter()).fold((u32::MAX, 0), |(a, b), &(from, to)| {
            (a.min(from), b.max(to))
        }),
        None => placement.met_samples(&place.held),
    };
    let range = if range.0 < range.1 { range } else { (0, 0) };
    dev.images.folded |= match &met {
        Some((along, across)) => {
            (along.steps.iter().chain(&across.steps)).any(|&(from, to)| to - from > 1)
        }
        None => !placement.skew_by_centres(),
    };
    let samples = Samples::new(dev, (opened, work), place, fixed, (range, j1));
    let turned = placement.orientation == Orientation::Landscape;
    let mut out = Out::new(dev, place, turned);
    out.raster = raster;
    let wanted = |rows: u64| {
        let rows = u32::try_from(rows).unwrap_or(u32::MAX);
        skew_wanted((j0, j1), rows.min(placement.height))
    };
    let mut failure = None;
    let Some((along, across)) = met else {
        let pixels = (place.held.x1.abs_diff(place.held.x0) as usize)
            .saturating_mul(place.held.y1.abs_diff(place.held.y0) as usize);
        let planes = place.least.len();
        let mut reserved = (pixels as u64).saturating_mul(2 * planes as u64 + 1);
        if let Err(error) = hold(dev, 0, reserved) {
            samples.end(dev);
            return (Ok(ifpdf_image::Notes::default()), Some(error));
        }
        let mut skewed = Skewed {
            held: place.held,
            least: place.least,
            values: vec![0; pixels.saturating_mul(planes)],
            marks: vec![0; pixels],
            set: None,
            drawn: Vec::new(),
        };
        let mut samples = samples;
        let mut stopped = false;
        let notes = opened.rows_wanted(work, wanted, |j, row| {
            stopped |= with.as_ref().is_some_and(|(colors, _)| colors.left);
            if failure.is_some() || stopped || j < j0 || j >= j1 {
                return Flow::Continue;
            }
            if dev.cancel.is_cancelled() {
                failure = Some(Error::Cancelled);
                return Flow::Stop;
            }
            let left = dev.limits.work.saturating_sub(dev.spent.work);
            let result = (samples.meet(dev, &mut with, (row, j)))
                .and_then(|()| skewed.planes(dev, &samples))
                .and_then(|more| {
                    reserved += more;
                    let done = placement.met_row(j, &place.held, left, |y, x0, x1, i| {
                        let at = i.wrapping_sub(samples.range.0) as usize;
                        skewed.sample(&samples, at, (y, x0, x1));
                    });
                    match done {
                        Ok(done) => charge(dev, done),
                        Err(error) => Err(dev.raster_error(error)),
                    }
                });
            if let Err(error) = result {
                failure = Some(error);
                return Flow::Stop;
            }
            Flow::Continue
        });
        samples.end(dev);
        if failure.is_none() && notes.is_ok() {
            failure = skewed.paint(dev, placement, &mut out).err();
        }
        release(dev, reserved);
        return (notes, failure);
    };
    let mut draw = Upright {
        samples,
        along: &along,
        across: &across,
        open: VecDeque::new(),
        spare: Vec::new(),
        codes: Vec::new(),
        index: Vec::new(),
        values: Vec::new(),
        mask: Vec::new(),
    };
    let notes = opened.rows_wanted(work, wanted, |j, row| {
        let left = with.as_ref().is_some_and(|(colors, _)| colors.left);
        if failure.is_some() || j < j0 || j >= j1 || left {
            return Flow::Continue;
        }
        // Once an image row, as the draws by the centre rule.
        if dev.cancel.is_cancelled() {
            failure = Some(Error::Cancelled);
            return Flow::Stop;
        }
        let lines = placement.met_lines(j);
        if let Err(error) = draw.row(dev, &mut with, (row, j), lines, &mut out) {
            failure = Some(error);
            return Flow::Stop;
        }
        Flow::Continue
    });
    // The lines that wait for rows the data do not hold.
    while failure.is_none() && notes.is_ok() && !draw.open.is_empty() {
        failure = draw.close(dev, &mut out, true).err();
    }
    draw.samples.end(dev);
    (notes, failure)
}
