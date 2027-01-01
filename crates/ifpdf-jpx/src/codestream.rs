//! Own reading of the marker segments of a codestream (T.800, Annex A), beside OpenJPEG: what its
//! tables for the declared tiles take, known from SIZ before it makes them, what those for the code
//! blocks and precincts of a tile take, by the coding styles, and the tiles without a tile-part. The
//! errors stay OpenJPEG's: a segment that does not parse ends the reading at once, and what was read
//! counts. No `unsafe`, no allocations by file numbers beyond one bit a tile and a few counts a
//! component, and no more work than the length of the data and [`EXACT`] allow.

use crate::jp2h;

/// T.800, Table A.2.
const COD: u16 = 0xFF52;
const COC: u16 = 0xFF53;
const QCD: u16 = 0xFF5C;
const QCC: u16 = 0xFF5D;
const SOT: u16 = 0xFF90;
const SOD: u16 = 0xFF93;
const EOC: u16 = 0xFFD9;

/// The most tiles of a codestream: Isot is 0 to 65,534 (T.800, A.4.2).
const MAX_TILES: u64 = 65_535;

/// The steps, segments read and resolutions counted, up to which a COD is counted for each component.
/// One COD of 14 bytes stands for up to 16,384 components, a header may hold many, and OpenJPEG takes
/// them all: the last one holds. Behind this number a COD is counted once, for the finest sampling of
/// all components: at least the number of each, and the same where they are sampled alike.
const EXACT: u64 = 1 << 20;

/// The codestream: `data` themselves, or the body of the first `jp2c` box (T.800, I.5.4).
fn stream(data: &[u8]) -> Option<&[u8]> {
    if !data.starts_with(&jp2h::SIGNATURE) {
        return Some(data);
    }
    let mut rest = data;
    loop {
        let (header, length) = match u64::from(be32(rest, 0)?) {
            // To the end of the data.
            0 => (8, rest.len()),
            // XLBox.
            1 => {
                let high = u64::from(be32(rest, 8)?);
                let length = high << 32 | u64::from(be32(rest, 12)?);
                (16, usize::try_from(length).ok()?)
            }
            length => (8, usize::try_from(length).ok()?),
        };
        let body = rest.get(header..length)?;
        if rest.get(4..8)? == b"jp2c" {
            return Some(body);
        }
        rest = rest.get(length..)?;
    }
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..)?.first_chunk::<2>()?;
    Some(u16::from_be_bytes(*bytes))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..)?.first_chunk::<4>()?;
    Some(u32::from_be_bytes(*bytes))
}

/// The SIZ segment (T.800, A.5.1) of a codestream whose tiles are 1 to 65,535.
pub(crate) struct Siz<'a> {
    /// Csiz and the components: Ssiz, XRsiz and YRsiz of each.
    parts: &'a [u8],
    /// The marker segments behind it.
    rest: &'a [u8],
    pub components: u16,
    pub tiles: u32,
    across: Side,
    down: Side,
    /// The smallest XRsiz and YRsiz of all components.
    finest: [u8; 2],
}

/// One tile in a direction: its nominal size, cut by the image.
#[derive(Clone, Copy)]
struct Side {
    size: u32,
    /// The grids of precincts and code blocks may start before a tile: not all begin at 0.
    shifted: bool,
}

impl Side {
    /// The precincts of a resolution in this direction and the code blocks of one of its bands (B.5
    /// to B.7), `below` levels under the full size of a component of every `step`-th sample. From
    /// the second resolution on (`half` 1, else 0) a band has half of its size, and of a precinct.
    fn cells(self, step: u8, below: u32, half: u32, precinct: u32, block: u32) -> (u64, u64) {
        let size = u64::from(self.size.div_ceil(u32::from(step).max(1))).div_ceil(1 << below);
        let cells =
            |size: u64, exponent: u32| size.div_ceil(1 << exponent) + u64::from(self.shifted);
        (
            cells(size, precinct),
            cells(size.div_ceil(1 << half), block.min(precinct - half)),
        )
    }
}

/// `None`: no SIZ, or one that OpenJPEG refuses before its tables.
pub(crate) fn siz(data: &[u8]) -> Option<Siz<'_>> {
    let after = stream(data)?.strip_prefix(&jp2h::SOC_SIZ)?;
    let (body, rest) = after.split_at_checked(usize::from(be16(after, 0)?))?;
    // Lsiz and Rsiz, then the image area and the tiles.
    let field = |index: usize| be32(body, 4 + 4 * index);
    // The tiles of a direction (B.3): the image ends at `end`, its first tile starts at `offset`,
    // not behind the image's start, and reaches into the image.
    let direction = |index: usize| -> Option<(u64, Side)> {
        let (end, start) = (field(index)?, field(index + 2)?);
        let (tile, offset) = (field(index + 4)?, field(index + 6)?);
        let reach = u64::from(offset) + u64::from(tile);
        if start >= end || offset > start || reach <= u64::from(start) {
            return None;
        }
        let tiles = u64::from(end - offset).div_ceil(tile.into());
        let side = Side {
            size: tile.min(end - start),
            shifted: tiles > 1 || start > 0,
        };
        Some((tiles, side))
    };
    let ((columns, across), (rows, down)) = (direction(0)?, direction(1)?);
    let tiles = columns.checked_mul(rows)?;
    let parts = body.get(36..)?;
    let (steps, _) = parts.get(2..)?.as_chunks::<3>();
    let finest = steps
        .iter()
        .fold([u8::MAX; 2], |[x, y], [_, dx, dy]| [x.min(*dx), y.min(*dy)]);
    Some(Siz {
        parts,
        rest,
        components: be16(parts, 0)?,
        tiles: u32::try_from(tiles).ok().filter(|_| tiles <= MAX_TILES)?,
        across,
        down,
        finest,
    })
}

impl Siz<'_> {
    /// What OpenJPEG takes to read the header, at most: a base with 2 KiB a component and its
    /// structures for every declared tile (79,080 and 83,076 bytes for 1 and 4 components, the
    /// slopes exact at 4,096 tiles).
    pub fn header_memory(&self) -> u64 {
        let components = u64::from(self.components);
        (96 << 10) + (2 << 10) * components + u64::from(self.tiles) * (8792 + 1080 * components)
    }

    /// Reads the segments of the main header, then those of every tile-part up to its SOD.
    pub fn read(&self) -> Codestream {
        let mut read = Codestream {
            components: vec![Tables::default(); usize::from(self.components)],
            ..Codestream::default()
        };
        let mut seen = Seen(vec![0; self.tiles.div_ceil(8) as usize]);
        if self.walk(&mut read, &mut seen).is_some() {
            read.empty_tiles = self.tiles - seen.count();
        }
        for kept in &mut read.components {
            kept.keep(&read.every);
        }
        read
    }

    /// `None`: a segment does not parse.
    fn walk(&self, read: &mut Codestream, seen: &mut Seen) -> Option<()> {
        let mut at = self.segments(read, 0, 0, SOT)?;
        while be16(self.rest, at)? != EOC {
            // SOT (A.4.2): Lsot, Isot, Psot, TPsot, TNsot.
            let tile = u32::from(be16(self.rest, at + 4)?);
            let length = usize::try_from(be32(self.rest, at + 6)?).ok()?;
            if be16(self.rest, at)? != SOT || tile >= self.tiles {
                return None;
            }
            seen.set(tile);
            let end = match length {
                // The last tile-part, up to the end of the codestream.
                0 => 0,
                // 12, the SOT alone, is no legal length, but OpenJPEG takes it.
                1..=11 | 13 => return None,
                _ => at.checked_add(length)?,
            };
            let data = self.segments(read, at + 12, end, SOD)? + 2;
            if length == 0 {
                break;
            }
            // Never back into what was read: tile-parts that overlap are not read again.
            at = if data <= end { end } else { data.max(end + 2) };
        }
        Some(())
    }

    /// Reads the marker segments from `at` on up to the marker `last`: its place. None reaches over
    /// `end`, the end of the tile-part; 0: there is none. Behind segments that fill the tile-part
    /// OpenJPEG looks for the SOD without a bound, and so does this: what stands there counts.
    fn segments(
        &self,
        read: &mut Codestream,
        mut at: usize,
        end: usize,
        last: u16,
    ) -> Option<usize> {
        loop {
            let marker = be16(self.rest, at)?;
            if marker == last {
                return Some(at);
            }
            let length = usize::from(be16(self.rest, at + 2)?);
            let next = at.checked_add(2 + length)?;
            if at < end && next > end {
                return None;
            }
            let body = self.rest.get(at + 4..next)?;
            read.steps += 1;
            match marker {
                COD => {
                    // Scod, then SGcod: the progression, the layers, the component transform.
                    let layers = be16(body, 2)?;
                    let style = Style::parse(*body.first()?, body.get(5..)?)?;
                    read.layers = read.layers.max(layers.into());
                    if read.steps < EXACT {
                        for component in 0..usize::from(self.components) {
                            self.style(read, component, &style)?;
                        }
                    } else {
                        let found = self.count(read, self.finest, &style);
                        read.every.keep(&found);
                    }
                }
                COC => {
                    let (component, body) = self.component(body)?;
                    let (scoc, body) = body.split_first()?;
                    self.style(read, component, &Style::parse(*scoc, body)?)?;
                }
                QCD => read.quantisation(body)?,
                QCC => read.quantisation(self.component(body)?.1)?,
                0xFF00.. => {}
                _ => return None,
            }
            at = next;
        }
    }

    /// The component a COC or QCC begins with: one byte below 257 components (A.6.2, A.6.5).
    fn component<'b>(&self, body: &'b [u8]) -> Option<(usize, &'b [u8])> {
        let (index, body) = if self.components < 257 {
            (usize::from(*body.first()?), body.get(1..)?)
        } else {
            (usize::from(be16(body, 0)?), body.get(2..)?)
        };
        (index < self.components.into()).then_some((index, body))
    }

    /// Counts `style` for `component`: of several the larger numbers count.
    fn style(&self, read: &mut Codestream, component: usize, style: &Style<'_>) -> Option<()> {
        let [_, dx, dy] = *self.parts.get(2 + 3 * component..)?.first_chunk()?;
        let found = self.count(read, [dx, dy], style);
        read.components.get_mut(component)?.keep(&found);
        Some(())
    }

    /// The code blocks and precincts in `style` of one tile of a component with the steps `dx`, `dy`.
    fn count(&self, read: &mut Codestream, [dx, dy]: [u8; 2], style: &Style<'_>) -> Tables {
        let mut found = Tables::default();
        let mut blocks = 0u64;
        for resolution in 0..=style.levels {
            read.steps += 1;
            let below = style.levels - resolution;
            let (half, bands) = if resolution == 0 { (0, 1) } else { (1, 3) };
            let (width, height) = style.precinct(resolution);
            let columns = self.across.cells(dx, below, half, width, style.width);
            let rows = self.down.cells(dy, below, half, height, style.height);
            let all = columns.0.saturating_mul(rows.0);
            read.precincts = read.precincts.max(all);
            found.precincts = found.precincts.saturating_add(all.saturating_mul(bands));
            let of_band = columns.1.saturating_mul(rows.1);
            blocks = blocks.saturating_add(of_band.saturating_mul(bands));
        }
        read.resolutions = read.resolutions.max(style.levels + 1);
        match style.kind {
            Kind::Plain => found.plain = blocks,
            Kind::Bypass => found.bypass = blocks,
            Kind::Terminated => found.terminated = blocks,
        }
        found
    }
}

/// How the passes of a code block divide into codeword segments (Table A.19, D.4.2, D.6).
#[derive(Clone, Copy)]
enum Kind {
    /// One segment.
    Plain,
    /// Selective arithmetic coding bypass alone.
    Bypass,
    /// Termination on each coding pass.
    Terminated,
}

/// A coding style of COD or COC (Tables A.13 to A.21).
struct Style<'a> {
    /// Decomposition levels, 0 to 32.
    levels: u32,
    /// The exponents of the code block.
    width: u32,
    height: u32,
    kind: Kind,
    /// The precinct of each resolution; `None`: the largest.
    precincts: Option<&'a [u8]>,
}

impl<'a> Style<'a> {
    /// `flags` is Scod or Scoc, `body` SPcod or SPcoc.
    fn parse(flags: u8, body: &'a [u8]) -> Option<Self> {
        let (&[levels, width, height, kind, _], precincts) = body.split_first_chunk()?;
        let (width, height) = (u32::from(width) + 2, u32::from(height) + 2);
        if levels > 32 || width > 10 || height > 10 || width + height > 12 {
            return None;
        }
        let precincts = match flags & 1 {
            0 => None,
            _ => Some(precincts.get(..usize::from(levels) + 1)?),
        };
        // An exponent of 0 only at the lowest resolution (Table A.21).
        let mut above = precincts.iter().flat_map(|sizes| sizes.iter().skip(1));
        if above.any(|size| size & 0xF == 0 || size >> 4 == 0) {
            return None;
        }
        Some(Self {
            levels: levels.into(),
            width,
            height,
            kind: match kind {
                _ if kind & 4 != 0 => Kind::Terminated,
                _ if kind & 1 != 0 => Kind::Bypass,
                _ => Kind::Plain,
            },
            precincts,
        })
    }

    /// The exponents of a precinct: across and down.
    fn precinct(&self, resolution: u32) -> (u32, u32) {
        let size = self
            .precincts
            .and_then(|sizes| sizes.get(resolution as usize));
        size.map_or((15, 15), |size| ((size & 0xF).into(), (size >> 4).into()))
    }
}

/// What OpenJPEG makes tables for, in one tile of a component.
#[derive(Clone, Default)]
struct Tables {
    /// Code blocks by [`Kind`].
    plain: u64,
    bypass: u64,
    terminated: u64,
    /// Precincts, each once a band.
    precincts: u64,
}

impl Tables {
    /// The larger of each number.
    fn keep(&mut self, other: &Self) {
        self.plain = self.plain.max(other.plain);
        self.bypass = self.bypass.max(other.bypass);
        self.terminated = self.terminated.max(other.terminated);
        self.precincts = self.precincts.max(other.precincts);
    }
}

/// What the segments behind SIZ say, the largest numbers of all headers.
#[derive(Default)]
pub(crate) struct Codestream {
    /// The declared tiles without a tile-part; 0 where a segment does not parse.
    pub empty_tiles: u32,
    layers: u64,
    resolutions: u32,
    /// The precincts of a resolution.
    precincts: u64,
    /// The magnitude bit planes of a band, M of T.800, E.1.
    planes: u32,
    components: Vec<Tables>,
    /// What each component has at least: the CODs behind [`EXACT`].
    every: Tables,
    /// The segments read and the resolutions counted.
    steps: u64,
}

impl Codestream {
    /// The body of a QCD, or that of a QCC behind its component (A.6.4, A.6.5).
    fn quantisation(&mut self, body: &[u8]) -> Option<()> {
        let (style, steps) = body.split_first()?;
        // The exponent stands in the high 5 bits of a byte without quantisation, else of two.
        let width = if style & 0x1F == 0 { 1 } else { 2 };
        let largest = steps.iter().step_by(width).map(|step| step >> 3).max()?;
        let planes = (u32::from(largest) + u32::from(style >> 5)).saturating_sub(1);
        self.planes = self.planes.max(planes.min(37));
        Some(())
    }

    /// What OpenJPEG holds at most for the code blocks and precincts of one tile, its data of
    /// `coded` bytes among them.
    pub fn tables(&self, coded: u64) -> u64 {
        // The coding passes of a block (D.3): the first bit plane has one.
        let passes = (3 * u64::from(self.planes)).saturating_sub(2).max(1);
        // A segment for each pass, or, with the bypass, two for three passes behind the first ten.
        let bypass = 1 + 2 * passes.saturating_sub(10).div_ceil(3);
        // The list of data chunks of a block grows to 1, 3, 7, ... of 16 bytes, a chunk for each
        // layer and segment; the segments, of 24 bytes, grow by ten.
        let data = |blocks: u64, segments: u64| {
            let chunks = 2 * (self.layers.max(1) + segments - 1) - 1;
            blocks.saturating_mul(16 * chunks + 240 * (segments.div_ceil(10) - 1))
        };
        let (mut fixed, mut grown) = (0u64, 0u64);
        // A contribution to a block takes 6 bits of a packet header at least and 32 bytes of
        // chunks; with segments of their own 3 bits each, and 24 bytes of the segment too.
        let mut cap = 43;
        for tables in &self.components {
            let largest = tables.plain.max(tables.bypass).max(tables.terminated);
            fixed = fixed
                // The block, its ten segments and its nodes of two tag trees: 88, 240 and 96 bytes.
                .saturating_add(largest.saturating_mul(424))
                // The precinct and its two tag trees: 56 and 2 x 32 bytes.
                .saturating_add(tables.precincts.saturating_mul(120));
            let most = data(tables.plain, 1)
                .max(data(tables.bypass, bypass))
                .max(data(tables.terminated, passes));
            grown = grown.saturating_add(most);
            if tables.bypass.max(tables.terminated) > 0 {
                cap = 150;
            }
        }
        // The packet iterator: two bytes for each packet of the tile.
        let packets = (self.layers + 1)
            .saturating_mul(u64::from(self.resolutions))
            .saturating_mul(self.components.len() as u64)
            .saturating_mul(self.precincts);
        fixed
            .saturating_add(grown.min(coded.saturating_mul(cap)))
            .saturating_add(packets.saturating_mul(2))
    }
}

/// One bit a tile.
struct Seen(Vec<u8>);

impl Seen {
    fn set(&mut self, tile: u32) {
        if let Some(byte) = self.0.get_mut(tile as usize / 8) {
            *byte |= 1 << (tile % 8);
        }
    }

    fn count(&self) -> u32 {
        self.0.iter().map(|byte| byte.count_ones()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::{EXACT, siz};

    /// SOC and SIZ: 64 x 64 samples in one tile, a component of 8 bits for each of `steps`.
    fn image(steps: &[u8]) -> Vec<u8> {
        let mut out = vec![0xFF, 0x4F, 0xFF, 0x51];
        out.extend_from_slice(&(38 + 3 * steps.len() as u16).to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        for value in [64u32, 64, 0, 0, 64, 64, 0, 0] {
            out.extend_from_slice(&value.to_be_bytes());
        }
        out.extend_from_slice(&(steps.len() as u16).to_be_bytes());
        out.extend(steps.iter().flat_map(|&step| [7, step, step]));
        out
    }

    /// A COD of `layers` and `levels`, blocks of 2^`block` and the block style `style`.
    fn cod(layers: u16, levels: u8, block: u8, style: u8) -> [u8; 14] {
        let [high, low] = layers.to_be_bytes();
        let exponent = block - 2;
        [
            0xFF, 0x52, 0, 12, 0, 0, high, low, 0, levels, exponent, exponent, style, 1,
        ]
    }

    /// The SOT of tile 0.
    fn sot(length: u8) -> [u8; 12] {
        [0xFF, 0x90, 0, 10, 0, 0, 0, 0, 0, length, 0, 1]
    }

    /// One component of 64 x 64 samples in one tile without decomposition: SIZ, a COD of `layers`,
    /// blocks of 2^`block` and the block style `style`, a QCD without quantisation of the exponent
    /// 8 and 2 guard bits (M 9, 25 passes), then a tile-part of Psot 0 with `own` before its SOD.
    fn codestream(layers: u16, block: u8, style: u8, own: &[u8]) -> Vec<u8> {
        let mut out = image(&[1]);
        out.extend_from_slice(&cod(layers, 0, block, style));
        out.extend_from_slice(&[0xFF, 0x5C, 0, 4, 2 << 5, 8 << 3]);
        out.extend_from_slice(&sot(0));
        out.extend_from_slice(own);
        out.extend_from_slice(&[0xFF, 0x93]);
        out
    }

    /// The numbers are its terms by hand. Images whose peak shows the chunks, the segments and
    /// the cap are larger than a fixture may be, and no encoder at hand writes a COC into a
    /// tile-part of Psot 0.
    #[test]
    fn tables_by_hand() {
        const ALL: u64 = 1 << 30;
        // Component 0, blocks of 4 x 4: 256 of them.
        let coc = [0xFF, 0x53, 0, 9, 0, 0, 0, 0, 0, 0, 1];
        // A block and a precinct.
        let one = 424 + 120;
        for (name, data, coded, tables) in [
            // Two bytes of the iterator for each layer and one more.
            ("1 layer", codestream(1, 6, 0, &[]), ALL, one + 16 + 2 * 2),
            // 11 chunks.
            (
                "6 layers",
                codestream(6, 6, 0, &[]),
                ALL,
                one + 16 * 11 + 2 * 7,
            ),
            // 1 + 2 * 5 segments: 21 chunks, ten more segments.
            (
                "bypass",
                codestream(1, 6, 1, &[]),
                ALL,
                one + 16 * 21 + 240 + 2 * 2,
            ),
            // 25 segments: 49 chunks, twenty more segments.
            (
                "termination",
                codestream(1, 6, 4, &[]),
                ALL,
                one + 16 * 49 + 240 * 2 + 2 * 2,
            ),
            (
                "COC of a tile-part",
                codestream(1, 6, 0, &coc),
                ALL,
                256 * (424 + 16) + 120 + 2 * 2,
            ),
            (
                "100 bytes, 6 layers",
                codestream(6, 2, 0, &[]),
                100,
                256 * 424 + 120 + 43 * 100 + 2 * 7,
            ),
            (
                "100 bytes, termination",
                codestream(1, 2, 4, &[]),
                100,
                256 * 424 + 120 + 150 * 100 + 2 * 2,
            ),
            // The iterator of a file of a few hundred bytes.
            (
                "65,535 layers",
                codestream(u16::MAX, 6, 0, &[]),
                300,
                one + 43 * 300 + 2 * 65_536,
            ),
        ] {
            let read = siz(&data).unwrap().read();
            assert_eq!(read.tables(coded), tables, "{name}");
        }
    }

    /// Tile-parts of 16 bytes, an SOT and the head of a COM. Its body is the next SOT: it reaches over
    /// the tile-part, so the reading ends before it. Or it is empty and fills the tile-part: each byte
    /// is read once, not once for every tile-part before it.
    #[test]
    fn overlapping_tile_parts_are_read_once() {
        for (name, comment, over) in [("over the next SOT", 14, true), ("up to the end", 2, false)]
        {
            let mut data = image(&[1]);
            for _ in 0..1000 {
                data.extend_from_slice(&sot(16));
                data.extend_from_slice(&[0xFF, 0x64, 0, comment]);
            }
            data.extend_from_slice(&sot(0));
            data.extend_from_slice(&[0xFF, 0x93]);
            let steps = siz(&data).unwrap().read().steps;
            let most = if over { 0 } else { data.len() as u64 };
            assert!(steps <= most, "COM {name}: {steps} steps");
        }
    }

    /// OpenJPEG takes many CODs in a header, and the last holds: the work is bounded, and the last
    /// still counts, for every component as for the finest.
    #[test]
    fn many_cods_over_many_components_are_bounded() {
        let last = cod(1, 32, 2, 0);
        let fine = [&image(&[1; 16_384])[..], &last].concat();
        let tables = siz(&fine).unwrap().read().tables(1 << 30);
        for coarse in [1, 2] {
            let mut data = image(&[coarse, 1].repeat(8_192));
            data.extend(cod(1, 32, 6, 0).repeat(60));
            data.extend_from_slice(&last);
            let read = siz(&data).unwrap().read();
            assert!(read.steps < 2 * EXACT, "{} steps", read.steps);
            assert_eq!(read.tables(1 << 30), tables, "steps {coarse} and 1");
        }
    }
}
