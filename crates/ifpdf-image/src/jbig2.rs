//! JBIG2: an own scan of the segment headers (T.88 §7.2) before decompression, then one pass of
//! `hayro-jbig2` with `strict: true`; a stream that breaks the format gets a second one with
//! `strict: false` and a class 2 warning (as gs: a truncation — a default-colour page, garbage in
//! `/JBIG2Globals` skipped). Strict only adds failures, so a bitmap decoded strictly is the lax
//! one.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use hayro_jbig2::{CancelHandle, DecodeError, DecodeSettings, Page};
use ifpdf_model::filter::Work;

use crate::data::{Room, charge_pixels};
use crate::{Error, Limits, Notes, limit as limit_error, not_ready, repair};

/// The largest side the scan admits (R12).
const MAX_SIDE: u32 = 65_535;

/// The memory of `hayro-jbig2` per segment header, bytes: the parse's `Vec<Segment>` — 64 bytes per
/// segment, the capacity grows by doubling, at a move the old and new buffers live together (3 ×
/// 64); the stable-sort buffer by number is smaller. Measurement: 192.0 bytes per segment at 2^21 +
/// 1 segments; the sizes of `hayro-jbig2` 0.5 are the same.
///
const SEGMENT_BYTES: u64 = 192;

/// The sum of generic region areas — no more than so many page areas: `hayro-jbig2` decompresses
/// each region whole and is not interrupted, the time grows with the number of regions. The M5
/// fixtures reach 2.000 (overlapping regions), the JBIG2 corpus has none — a margin of two times.
///
///
const REGION_AREA_PAGES: u64 = 4;

/// A `hayro-jbig2` raster w × h, bytes: a row is u32 words, 4·⌈w/32⌉ (`bitmap.rs`,
/// `Word`).
fn raster(w: u32, h: u32) -> u64 {
    4 * u64::from(w).div_ceil(32) * u64::from(h)
}

/// The memory of a `hayro-jbig2` table segment (53) per byte of its data, bytes (`hayro-jbig2` 0.5
/// `huffman_table.rs`, `read_custom` and `build`): a table line takes at least 2 bits of the data
/// (HTPS and HTRS are at least 1 bit each), so at most 4 lines a byte; a line's code inserts at
/// most its prefix length, at most 255, tree nodes of 16 bytes, and the node and line vectors grow
/// by doubling (3 × at a move).
const TABLE_BYTES: u64 = 4 * (255 * 3 * 16 + 3 * 16);

/// The decode work of a table segment per byte of its data, in steps: the code assignment walks
/// every line for each prefix length up to 255 (`build`).
const TABLE_WORK: u64 = 4 * 255;

/// The gray-scale planes of a halftone region at most (HBPP = ⌈log₂(GRAYMAX + 1)⌉ and the pattern
/// dictionary's collective bitmap is at most 65 535 wide), all held together.
const HALFTONE_PLANES: u64 = 16;

/// The bitmap header of `hayro-jbig2`, bytes (`bitmap.rs`, `Bitmap`): charged beside each raster.
const BITMAP_BYTES: u64 = 48;

/// The most symbols `hayro-jbig2` takes into a dictionary, exports from it or lists for a segment
/// (`decode/symbol.rs`, `MAX_SYMBOLS`): over it the segment is refused before its lists are made.
const MAX_SYMBOLS: u32 = 1 << 20;

/// The memory of an exported symbol in the list of its dictionary, bytes: a pointer.
const EXPORT_BYTES: u64 = 8;

/// The memory `hayro-jbig2` holds for a new symbol beside its bitmap, which its budget charges,
/// bytes: the counts of the shared pointer (16), the pointer in the list of new symbols (8) and the
/// width (4).
const SYMBOL_BYTES: u64 = 28;

/// The memory of a segment per symbol it can refer to, bytes: the input list, which doubles as it
/// grows (8, at a move 24), the IAID contexts (2), and for Huffman coding the symbol ID code table:
/// its lines (16), code lengths (1) and nodes of 16 bytes, two a symbol, which double as well (96).
///
const INPUT_BYTES: u64 = 130;

/// The memory of a segment with symbols whatever their number, bytes: the coding contexts of
/// templates 0 (2^16 + 2^13), of the integers (512 each) and the standard Huffman tables.
///
const CODED_BYTES: u64 = 128 << 10;

/// The memory of a segment with symbols per reference to a table segment, bytes: `hayro-jbig2` lists
/// a pointer of 8 for each, one named again too, and the list doubles as it grows (`lib.rs`,
/// `get_symbols_and_tables`).
const TABLE_REF_BYTES: u64 = 24;

/// The steps of a Huffman symbol ID code table per symbol: every line is walked for each prefix
/// length up to 31 (`huffman_table.rs`, `build`), and it is read and inserted.
const CODE_WORK: u64 = 33;

/// The first symbol budget of [`budgeted`] and its growth.
const FIRST_BUDGET: u64 = 4 << 20;
const BUDGET_STEP: u64 = 8;

/// The work `hayro-jbig2` can do for one symbol aggregated from several instances without asking
/// `cancel`: under 2^16 units of a copy of a word, 8 pixels a unit, 2^19 refined pixels, each
/// the time of 1.5 units.
const AGGREGATE_WORK: u64 = 3 << 18;

/// The units of work between two questions of `hayro-jbig2` to `cancel` (`cancel.rs`,
/// `CHECK_INTERVAL`), a unit about a pixel.
const CHECK_WORK: u64 = 1 << 16;

/// The weight of a unit where instances or symbols are refined: a row counts as one question at
/// most, and a row has up to 2^22 pixels.
const REFINED_WEIGHT: u64 = 64;

/// The result of the segment scan.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Scan {
    /// The width, height and default pixel from the page information.
    pub page: Option<(u32, u32, bool)>,
    /// Page information segments (48).
    pub pages: u32,
    /// The largest memory one region segment takes while it is decoded, bytes: an immediate
    /// region's raster 4·⌈w/32⌉·h (generic 38, 39; halftone 22, 23; refinement 42, 43), the
    /// reference copy of a refinement region, the gray-scale image of a halftone grid.
    pub region: u64,
    /// The memory kept to the end of the page, bytes: the rasters of intermediate regions (36, 20,
    /// 40) and the decoded dictionaries and tables (16, 53).
    pub kept_regions: u64,
    /// The sum of region areas, in pixels.
    pub regions_area: u64,
    /// The decode work of the pattern dictionaries and tables, in pixels and steps:
    /// (GRAYMAX + 1)·HDPW·HDPH a pattern dictionary and the copy of each pattern out of it,
    /// [`TABLE_WORK`] a byte of a table.
    pub dictionary_work: u64,
    /// The memory of the pattern dictionaries and tables (a part of `kept_regions`), bytes.
    pub dictionaries: u64,
    /// The largest pattern HDPW·HDPH of the pattern dictionaries, in pixels.
    pub pattern_cell: u64,
    /// The sum of the halftone grid cells HGW·HGH.
    pub grid_cells: u64,
    /// Table segments (53) no symbol dictionary or text region refers to.
    pub tables: u32,
    /// Refinement region segments (40, 42, 43) but those that refer to a text region and those of
    /// the whole page without a reference.
    pub refinements: u32,
    /// The stream is cut off at a segment header or data.
    pub truncated: bool,
    /// Segments.
    pub segments: u32,
    /// References to other segments (T.88 §7.2.5): `hayro-jbig2` holds them as u32 words.
    pub refs: u64,
    /// Symbol dictionaries (0).
    pub symbol_dictionaries: u32,
    /// Text regions (4, 6, 7).
    pub text_regions: u32,
    /// The new symbols of the dictionaries with refinement and aggregation (SDREFAGG).
    aggregated: u64,
    /// Symbols or their instances are refined (SDREFAGG, SBREFINE).
    refined: bool,
    /// The part of `kept_regions` the budget of `hayro-jbig2` does not charge, bytes: tables, the
    /// lists of symbols, retained contexts; the dictionaries of the globals, which have their own.
    uncharged: u64,
    /// The largest memory of a segment for the symbols and tables it refers to, bytes
    /// ([`INPUT_BYTES`], [`TABLE_REF_BYTES`], [`CODED_BYTES`]).
    inputs: u64,
    /// The data end here for the page: at a second page information segment.
    end: Option<usize>,
    /// The place of a page height unknown to the stream: `/Height` is written there.
    height_at: Option<usize>,
    /// An end of stripe segment whose row is not below the one before it.
    falling_stripes: bool,
    /// A segment of a kind outside T.88 §7.3.
    reserved: bool,
    /// Shapes gs draws otherwise ([`Scan::departures`]).
    retained_contexts: bool,
    huffman_symbol_refinement: bool,
    huffman_text_refinement: bool,
    many_references: bool,
    extended_template: bool,
}

impl Scan {
    /// The decompression output: the page row bytes ⌈W/8⌉·H.
    pub fn page_bytes(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| u64::from(w).div_ceil(8) * u64::from(h))
    }

    /// The decompression work, in pixels: the page, the regions, the dictionaries and the halftone
    /// grids (each cell: its gray-scale planes and one pattern), of one pass: the `image_work`
    /// unit.
    pub fn work(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| u64::from(w) * u64::from(h))
            .saturating_add(self.regions_area)
            .saturating_add(self.dictionary_work)
            .saturating_add(
                self.grid_cells
                    .saturating_mul(HALFTONE_PLANES.saturating_add(self.pattern_cell)),
            )
    }

    /// The memory of the `hayro-jbig2` segment headers, bytes: 192 per segment and 4 per reference.
    pub fn headers(&self) -> u64 {
        u64::from(self.segments)
            .saturating_mul(SEGMENT_BYTES)
            .saturating_add(self.refs.saturating_mul(4))
    }

    /// The decompression memory, bytes: the `hayro-jbig2` page raster and the page row bytes made
    /// from it (2 page rasters 4·⌈W/32⌉·H), the region rasters, the segment headers.
    pub fn memory(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| raster(w, h))
            .saturating_mul(2)
            .saturating_add(self.region)
            .saturating_add(self.kept_regions)
            .saturating_add(self.inputs)
            .saturating_add(self.headers())
    }

    /// Whether symbols or their instances are decoded, whose sizes only the coded data give: the
    /// decode has a budget and a work counter ([`budgeted`]).
    pub(crate) fn coded(&self) -> bool {
        self.symbol_dictionaries > 0 || self.text_regions > 0
    }

    /// What the budget of `hayro-jbig2` charges for the parts known from the headers, bytes: a part
    /// of [`Scan::memory`], whose segment headers cover the bitmap headers.
    fn charged(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| raster(w, h))
            .saturating_add(self.region)
            .saturating_add(self.kept_regions.saturating_sub(self.uncharged))
            .saturating_add(u64::from(self.segments).saturating_mul(3 * BITMAP_BYTES))
    }

    /// The shapes gs 10.08.0 misdraws or leaves out, drawn by the standard: the notes of
    /// `pdf.by_standard`.
    fn departures(&self) -> impl Iterator<Item = &'static str> {
        [
            (
                self.tables > 0,
                "JBIG2: a table segment read (ISO/IEC 14492 7.4.13; ISO 32000-2 7.4.7)",
            ),
            (
                self.refinements > 0,
                "JBIG2: a refinement region drawn (ISO/IEC 14492 6.3, 7.4.7; ISO 32000-2 7.4.7)",
            ),
            (
                self.retained_contexts,
                "JBIG2: symbols with retained coding contexts drawn (ISO/IEC 14492 7.4.2.2; ISO 32000-2 7.4.7)",
            ),
            (
                self.huffman_symbol_refinement,
                "JBIG2: Huffman coded symbols with refinement drawn (ISO/IEC 14492 6.5.8.2; ISO 32000-2 7.4.7)",
            ),
            (
                self.huffman_text_refinement,
                "JBIG2: a Huffman coded text region with refinement drawn (ISO/IEC 14492 6.4.11; ISO 32000-2 7.4.7)",
            ),
            (
                self.many_references,
                "JBIG2: text that refers to more than 4 segments drawn (ISO/IEC 14492 7.2.4; ISO 32000-2 7.4.7)",
            ),
            (
                self.extended_template,
                "JBIG2: a generic region with the extended template drawn (ISO/IEC 14492 6.2.5.3; ISO 32000-2 7.4.7)",
            ),
        ]
        .into_iter()
        .filter_map(|(found, text)| found.then_some(text))
    }

    /// The page scan with the dictionaries of `/JBIG2Globals` (`globals`, its scan): `hayro-jbig2`
    /// decodes them once a pass, keeps them through the page, and a halftone grid of the page may
    /// take its patterns from them.
    pub fn with_globals(mut self, globals: &Scan) -> Scan {
        self.kept_regions = self.kept_regions.saturating_add(globals.dictionaries);
        self.dictionaries = self.dictionaries.saturating_add(globals.dictionaries);
        self.uncharged = self.uncharged.saturating_add(globals.dictionaries);
        self.inputs = self.inputs.max(globals.inputs);
        self.pattern_cell = self.pattern_cell.max(globals.pattern_cell);
        self.reserved |= globals.reserved;
        self.retained_contexts |= globals.retained_contexts;
        self.huffman_symbol_refinement |= globals.huffman_symbol_refinement;
        self.many_references |= globals.many_references;
        self.dictionary_work = self.dictionary_work.saturating_add(globals.dictionary_work);
        self
    }
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_be_bytes)
}

/// A pattern dictionary (16, T.88 §7.4.4): HDPW, HDPH, GRAYMAX; its memory in `hayro-jbig2` 0.5
/// (`decode/pattern.rs`, `decode`): the collective bitmap (GRAYMAX + 1)·HDPW × HDPH and a raster
/// per pattern with its bitmap header. A collective bitmap wider than 65 535 is not admitted (R12).
fn pattern_dictionary(scan: &mut Scan, body: &[u8]) -> Result<(), Error> {
    let (Some(&w), Some(&h), Some(graymax)) = (body.get(1), body.get(2), be32(body, 3)) else {
        return Ok(());
    };
    let (w, h) = (u32::from(w), u32::from(h));
    // A pattern without a side: `hayro-jbig2` refuses the segment and allocates nothing.
    if w == 0 || h == 0 {
        return Ok(());
    }
    let patterns = u64::from(graymax) + 1;
    let wide = patterns.saturating_mul(u64::from(w));
    if wide > u64::from(MAX_SIDE) {
        return Err(not_ready(
            "JBIG2: pattern dictionary wider than 65 535 (GRAYMAX + 1)·HDPW",
        ));
    }
    let memory = raster(wide as u32, h)
        .saturating_add(patterns.saturating_mul(raster(w, h).saturating_add(BITMAP_BYTES)));
    scan.dictionaries = scan.dictionaries.saturating_add(memory);
    scan.kept_regions = scan.kept_regions.saturating_add(memory);
    scan.dictionary_work = scan
        .dictionary_work
        .saturating_add(wide.saturating_mul(u64::from(h)))
        // A word copied is about four pixels decoded.
        .saturating_add(patterns.saturating_mul(raster(w, h)));
    scan.pattern_cell = scan.pattern_cell.max(u64::from(w * h));
    Ok(())
}

/// The header of a symbol dictionary (0, T.88 §7.4.2.1): the flags, SDNUMEXSYMS and SDNUMNEWSYMS.
struct SymbolHeader {
    flags: u16,
    exported: u32,
    new: u32,
}

impl SymbolHeader {
    fn read(body: &[u8]) -> Option<SymbolHeader> {
        let flags = u16::from_be_bytes([*body.first()?, *body.get(1)?]);
        let mut header = SymbolHeader {
            flags,
            exported: 0,
            new: 0,
        };
        // The AT pixels (§7.4.2.1.2) and those of refinement (§7.4.2.1.3).
        let mut at = 2;
        if !header.huffman() {
            at += if header.template() == 0 { 8 } else { 2 };
        }
        if header.aggregates() && header.refinement_template() == 0 {
            at += 4;
        }
        header.exported = be32(body, at)?;
        header.new = be32(body, at + 4)?;
        Some(header)
    }

    fn huffman(&self) -> bool {
        self.flags & 1 != 0
    }

    /// SDREFAGG.
    fn aggregates(&self) -> bool {
        self.flags & 2 != 0
    }

    fn template(&self) -> u16 {
        self.flags >> 10 & 3
    }

    fn refinement_template(&self) -> u16 {
        self.flags >> 12 & 1
    }

    /// The coding contexts kept to the end (bit 9, §7.4.2.2, step 7), bytes: those of the generic
    /// and of the refinement template, the latter without SDREFAGG too.
    fn retained(&self) -> u64 {
        if self.flags & 0x200 == 0 {
            return 0;
        }
        let generic = match self.template() {
            0 => 1 << 16,
            1 => 1 << 13,
            _ => 1 << 10,
        };
        let refinement = if self.refinement_template() == 0 {
            1 << 13
        } else {
            1 << 10
        };
        generic + refinement
    }
}

/// A segment of the embedded organization (T.88 §7.2).
struct Segment {
    kind: u8,
    number: u32,
    start: usize,
    /// The referred-to segment numbers, `size` bytes each.
    refs: Range<usize>,
    size: usize,
    /// The data, to the end of the stream at most.
    body: Range<usize>,
    /// The length 0xFFFFFFFF of a kind that cannot have it.
    unknown_length: bool,
}

impl Segment {
    fn refs<'a>(&self, data: &'a [u8]) -> impl Iterator<Item = u32> + use<'a> {
        data.get(self.refs.clone())
            .unwrap_or_default()
            .chunks_exact(self.size)
            .map(|bytes: &[u8]| bytes.iter().fold(0, |n, &b| n << 8 | u32::from(b)))
    }
}

/// The segments of `data` in file order, as `hayro-jbig2` reads them: up to the end of file segment
/// or to a header or data cut off.
struct Segments<'a> {
    data: &'a [u8],
    pos: usize,
    /// The stream is cut off at a segment header or data.
    truncated: bool,
}

impl<'a> Segments<'a> {
    fn new(data: &'a [u8]) -> Self {
        Segments {
            data,
            pos: 0,
            truncated: false,
        }
    }

    fn read(&self) -> Option<Segment> {
        let (data, start) = (self.data, self.pos);
        let number = be32(data, start)?;
        let flags = *data.get(start + 4)?;
        let refer = *data.get(start + 5)?;
        let mut at = start + 5;
        let count = match refer >> 5 {
            7 => {
                let count = (be32(data, at)? & 0x1fff_ffff) as usize;
                at += 4 + (count + 1).div_ceil(8);
                count
            }
            // A wrong number of references: not a segment — garbage, like a truncation (K26).
            5 | 6 => return None,
            short => {
                at += 1;
                usize::from(short)
            }
        };
        let size = if number <= 256 {
            1
        } else if number <= 65_536 {
            2
        } else {
            4
        };
        let refs = at..at.saturating_add(count.saturating_mul(size));
        at = refs
            .end
            .saturating_add(if flags & 0x40 != 0 { 4 } else { 1 });
        let length = be32(data, at)?;
        at += 4;
        let kind = flags & 0x3f;
        let mut unknown_length = false;
        let end = if length != u32::MAX {
            at.saturating_add(length as usize)
        } else if kind == 38 {
            unknown_end(data, at)?
        } else {
            unknown_length = true;
            data.len()
        };
        Some(Segment {
            kind,
            number,
            start,
            refs,
            size,
            body: at..end,
            unknown_length,
        })
    }
}

impl Iterator for Segments<'_> {
    type Item = Segment;

    fn next(&mut self) -> Option<Segment> {
        if self.pos >= self.data.len() {
            return None;
        }
        let Some(mut segment) = self.read() else {
            self.truncated = true;
            self.pos = self.data.len();
            return None;
        };
        if segment.body.end > self.data.len() {
            self.truncated = true;
            segment.body.end = self.data.len();
        }
        self.pos = if segment.kind == 51 {
            self.data.len()
        } else {
            segment.body.end
        };
        Some(segment)
    }
}

/// The end of an immediate generic region of unknown length whose data begin at `at` (T.88
/// §7.2.7): the first end marker after the AT pixels, 00 00 for MMR and FF AC else, and the row
/// count of 4 bytes.
fn unknown_end(data: &[u8], at: usize) -> Option<usize> {
    let flags = *data.get(at + 17)?;
    let mmr = flags & 1 != 0;
    let pixels = match (mmr, flags >> 1 & 3, flags & 0x10 != 0) {
        (true, _, _) => 0,
        (_, 0, false) => 8,
        (_, 0, true) => 24,
        _ => 2,
    };
    let marker = if mmr { [0, 0] } else { [0xff, 0xac] };
    let from = at + 18 + pixels;
    let found = data
        .get(from..)?
        .windows(6)
        .position(|bytes| bytes.starts_with(&marker))?;
    Some(from + found + 6)
}

/// What the segments of a stream can refer to.
#[derive(Clone, Debug, Default)]
pub(crate) struct Named {
    /// SDNUMEXSYMS of the symbol dictionaries.
    exports: BTreeMap<u32, u32>,
    /// Table segments, and those a symbol dictionary or a text region refers to.
    tables: BTreeSet<u32>,
    used: BTreeSet<u32>,
    /// Intermediate text regions.
    texts: BTreeSet<u32>,
}

/// The scan of the segments of a page without globals ([`scan_page`]).
pub fn scan(data: &[u8]) -> Result<Scan, Error> {
    scan_page(data, None, None)
}

/// The scan of `/JBIG2Globals`: `hayro-jbig2` reads its dictionaries and tables alone.
pub(crate) fn scan_globals(data: &[u8]) -> Result<(Scan, Named), Error> {
    let (mut scan, mut named) = walk(data, true)?;
    refer(&mut scan, &mut named, data, None);
    Ok((scan, named))
}

/// A scan of the segments of the embedded organization (T.88 §7.2, ISO 32000-2 §7.4.7): the memory
/// and the work `hayro-jbig2` takes for what the headers give. `shared` — the scan of
/// `/JBIG2Globals`, joined ([`Scan::with_globals`]); `height` — `/Height`, for a page of unknown
/// height without stripes, as gs takes it. Read up to a second page information segment, as gs
/// draws the page before it. A page or region side or a halftone grid side above 65 535 is R7+; a
/// length of 0xFFFFFFFF of another kind than an immediate generic region (T.88 §7.2.7) too. The
/// colour palette and coloured regions, which §7.4.7 forbids, are refused. A region larger than
/// the page by area is drawn clipped to the page, as gs draws it silently; its raster is in the
/// memory estimate. A sum of region areas above 4 page areas is R7+: the decompression time.
///
///
pub(crate) fn scan_page(
    data: &[u8],
    shared: Option<&(Scan, Named)>,
    height: Option<u32>,
) -> Result<Scan, Error> {
    let (mut scan, mut named) = walk(data, false)?;
    if let (Some((_, h @ u32::MAX, _)), Some(height)) = (&mut scan.page, height) {
        *h = height;
    } else {
        scan.height_at = None;
    }
    if let Some((w, h, _)) = scan.page {
        if w > MAX_SIDE || h > MAX_SIDE {
            return Err(side("the page"));
        }
        let page = u64::from(w) * u64::from(h);
        if scan.regions_area > REGION_AREA_PAGES * page {
            return Err(not_ready(format!(
                "JBIG2: sum of region areas is greater than {REGION_AREA_PAGES} page areas"
            )));
        }
    }
    let own = data.get(..scan.end.unwrap_or(data.len())).unwrap_or(data);
    refer(&mut scan, &mut named, own, shared.map(|(_, named)| named));
    Ok(match shared {
        Some((globals, _)) => scan.with_globals(globals),
        None => scan,
    })
}

fn side(of: &str) -> Error {
    not_ready(format!("JBIG2: side of {of} is greater than 65 535"))
}

/// The first walk of a scan: all but what depends on the segments referred to ([`refer`]).
fn walk(data: &[u8], globals: bool) -> Result<(Scan, Named), Error> {
    let mut scan = Scan::default();
    let mut named = Named::default();
    // The largest end row of the stripes + 1 (T.88 §7.4.10).
    let mut rows: Option<u32> = None;
    let mut segments = Segments::new(data);
    for segment in segments.by_ref() {
        let kind = segment.kind;
        if kind == 48 && !globals && scan.pages > 0 {
            scan.pages += 1;
            scan.end = Some(segment.start);
            break;
        }
        match kind {
            0 | 4 | 6 | 7 | 16 | 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 | 48..=53 | 62 => {}
            54 => return Err(not_ready("JBIG2: colour palette segment (54)")),
            _ => scan.reserved = true,
        }
        if segment.unknown_length {
            return Err(not_ready(format!(
                "JBIG2: segment of kind {kind} of unknown length (0xFFFFFFFF)"
            )));
        }
        scan.segments = scan.segments.saturating_add(1);
        scan.refs = scan
            .refs
            .saturating_add((segment.refs.len() / segment.size) as u64);
        // A segment too short for its fields is broken data: `hayro-jbig2` leaves a region out and
        // fails on a dictionary, and a later pass reads on, so the scan does too: a stop here would
        // leave the segments after it uncounted.
        let body = data.get(segment.body.clone()).unwrap_or_default();
        match kind {
            0 => {
                scan.symbol_dictionaries = scan.symbol_dictionaries.saturating_add(1);
                if let Some(header) = SymbolHeader::read(body) {
                    let exports = named.exports.entry(segment.number).or_default();
                    *exports = (*exports).max(header.exported.min(MAX_SYMBOLS));
                }
            }
            16 => pattern_dictionary(&mut scan, body)?,
            53 => {
                named.tables.insert(segment.number);
                let bytes = (body.len() as u64).saturating_mul(TABLE_BYTES);
                scan.keep_uncharged(bytes);
                scan.dictionary_work = scan
                    .dictionary_work
                    .saturating_add((body.len() as u64).saturating_mul(TABLE_WORK));
            }
            _ if globals => {}
            48 => {
                scan.pages += 1;
                if let (Some(w), Some(h)) = (be32(body, 0), be32(body, 4)) {
                    let default_one = body.get(16).is_some_and(|f| f & 0x04 != 0);
                    scan.page = Some((w, h, default_one));
                    scan.height_at = Some(segment.body.start + 4);
                }
            }
            50 => {
                if let (4, Some(row)) = (body.len(), be32(body, 0))
                    && let Some(end) = row.checked_add(1)
                {
                    scan.falling_stripes |= rows.is_some_and(|before| end <= before);
                    rows = rows.max(Some(end));
                }
            }
            4 | 6 | 7 | 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 => {
                region(&mut scan, kind, body)?;
                if kind == 4 {
                    named.texts.insert(segment.number);
                }
            }
            _ => {}
        }
    }
    scan.truncated = segments.truncated && scan.end.is_none();
    match (&mut scan.page, rows) {
        // The largest end row, as gs takes it too.
        (Some((_, h @ u32::MAX, _)), Some(rows)) => *h = rows,
        _ => scan.falling_stripes = false,
    }
    Ok((scan, named))
}

impl Scan {
    /// Memory kept to the end of the page that the budget of `hayro-jbig2` does not charge.
    fn keep_uncharged(&mut self, bytes: u64) {
        self.dictionaries = self.dictionaries.saturating_add(bytes);
        self.kept_regions = self.kept_regions.saturating_add(bytes);
        self.uncharged = self.uncharged.saturating_add(bytes);
    }
}

/// A region segment of `kind` (T.88 §7.4.1): its rasters and area.
fn region(scan: &mut Scan, kind: u8, body: &[u8]) -> Result<(), Error> {
    if matches!(kind, 4 | 6 | 7) {
        scan.text_regions = scan.text_regions.saturating_add(1);
    }
    let (Some(w), Some(h)) = (be32(body, 0), be32(body, 4)) else {
        return Ok(());
    };
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(side("the region"));
    }
    // COLEXTFLAG of the region flags (§7.4.1.5).
    if body.get(16).is_some_and(|flags| flags & 8 != 0) {
        return Err(not_ready("JBIG2: colour region (COLEXTFLAG)"));
    }
    // The generic region flags (§7.4.6.2) after the 17 bytes of region information: EXTTEMPLATE of
    // the arithmetic coder, template 0.
    if matches!(kind, 36 | 38 | 39) && body.get(17).is_some_and(|flags| flags & 0x17 == 0x10) {
        scan.extended_template = true;
    }
    let bytes = raster(w, h);
    scan.regions_area = scan
        .regions_area
        .saturating_add(u64::from(w) * u64::from(h));
    // While decoded: the region's raster (an intermediate one is then kept), the reference copy of
    // a refinement region (`page_bitmap_area`), the gray-scale image of a halftone grid: its
    // planes, the skip mask and a row of values in u32 (`gray_scale.rs`, `decode_bitplanes`;
    // `halftone.rs`, `compute_skip_bitmap`, `render_patterns`).
    let kept = matches!(kind, 4 | 20 | 36 | 40);
    let mut transient = if kept { 0 } else { bytes };
    if matches!(kind, 40 | 42 | 43) {
        transient = transient.saturating_add(bytes);
    }
    if matches!(kind, 20 | 22 | 23) {
        // The grid lies in bytes 18..26 of the segment.
        let (gw, gh) = (be32(body, 18).unwrap_or(0), be32(body, 22).unwrap_or(0));
        if gw > MAX_SIDE || gh > MAX_SIDE {
            return Err(side("the halftone grid"));
        }
        let cells = u64::from(gw) * u64::from(gh);
        scan.grid_cells = scan.grid_cells.saturating_add(cells);
        transient = transient
            .saturating_add(
                (HALFTONE_PLANES + 1).saturating_mul(raster(gw, gh).saturating_add(BITMAP_BYTES)),
            )
            .saturating_add(u64::from(gw) * 4);
    }
    scan.region = scan.region.max(transient);
    if kept {
        scan.kept_regions = scan.kept_regions.saturating_add(bytes);
    }
    Ok(())
}

/// The second walk of a scan: the symbols each dictionary and text region can refer to, those of
/// the globals (`shared`) included, with their memory and work; the shapes gs draws otherwise.
fn refer(scan: &mut Scan, named: &mut Named, data: &[u8], shared: Option<&Named>) {
    for segment in Segments::new(data) {
        let body = data.get(segment.body.clone()).unwrap_or_default();
        match segment.kind {
            0 | 4 | 6 | 7 => {
                let mut inputs = 0u64;
                let mut tables = 0u64;
                let mut count = 0usize;
                for number in segment.refs(data) {
                    count += 1;
                    // Of two dictionaries with one number the larger; one referred to twice is
                    // listed twice.
                    let own = named.exports.get(&number).copied();
                    let theirs = shared.and_then(|s| s.exports.get(&number)).copied();
                    if let Some(exports) = own.max(theirs) {
                        inputs = inputs.saturating_add(u64::from(exports));
                    }
                    if named.tables.contains(&number)
                        || shared.is_some_and(|s| s.tables.contains(&number))
                    {
                        tables += 1;
                        named.used.insert(number);
                    }
                }
                scan.many_references |= count > 4;
                let inputs = inputs.min(u64::from(MAX_SYMBOLS));
                symbols(scan, segment.kind, body, inputs, tables);
            }
            40 | 42 | 43 if scan.page.is_some() => {
                let drawn = match segment.refs(data).next() {
                    Some(number) => named.texts.contains(&number),
                    None => scan.page.is_some_and(|(w, h, _)| {
                        [w, h, 0, 0]
                            .iter()
                            .enumerate()
                            .all(|(i, &side)| be32(body, 4 * i) == Some(side))
                    }),
                };
                if !drawn {
                    scan.refinements = scan.refinements.saturating_add(1);
                }
            }
            _ => {}
        }
    }
    let empty = BTreeSet::new();
    let (tables, used) = shared.map_or((&empty, &empty), |s| (&s.tables, &s.used));
    let unread = named
        .tables
        .union(tables)
        .filter(|&number| !named.used.contains(number) && !used.contains(number));
    scan.tables = u32::try_from(unread.count()).unwrap_or(u32::MAX);
}

/// The memory and the work of a symbol dictionary or a text region whose segment can refer to
/// `inputs` symbols and refers `tables` times to a table.
fn symbols(scan: &mut Scan, kind: u8, body: &[u8], inputs: u64, tables: u64) {
    let fixed = CODED_BYTES + tables * TABLE_REF_BYTES;
    scan.dictionary_work = scan.dictionary_work.saturating_add(tables);
    let (listed, work) = if kind == 0 {
        let Some(header) = SymbolHeader::read(body)
            .filter(|header| header.exported <= MAX_SYMBOLS && header.new <= MAX_SYMBOLS)
        else {
            // Refused by the crate before it makes a symbol; the input list is made.
            scan.inputs = scan.inputs.max(fixed + inputs * INPUT_BYTES);
            scan.dictionary_work = scan.dictionary_work.saturating_add(inputs);
            return;
        };
        let (exported, new) = (u64::from(header.exported), u64::from(header.new));
        scan.keep_uncharged(exported * EXPORT_BYTES + new * SYMBOL_BYTES + header.retained());
        // Bits 8 and 9: contexts used or retained.
        scan.retained_contexts |= header.flags & 0x300 != 0;
        let mut listed = inputs;
        let mut work = inputs + new + exported;
        if header.aggregates() {
            scan.refined = true;
            scan.aggregated = scan.aggregated.saturating_add(new);
            // The contexts or the code table of the symbol IDs, over the new symbols too.
            listed += new;
            if header.huffman() {
                scan.huffman_symbol_refinement = true;
                work += listed * CODE_WORK;
            }
        }
        (listed, work)
    } else {
        // SBHUFF and SBREFINE of the text region flags (§7.4.3.1.1).
        let flags = body.get(18).copied().unwrap_or(0);
        let (huffman, refine) = (flags & 1 != 0, flags & 2 != 0);
        scan.refined |= refine;
        scan.huffman_text_refinement |= huffman && refine;
        (inputs, if huffman { inputs * CODE_WORK } else { inputs })
    };
    scan.inputs = scan.inputs.max(fixed + listed * INPUT_BYTES);
    scan.dictionary_work = scan.dictionary_work.saturating_add(work);
}

/// A decoded page: its row bytes, width and height.
type Rows = (Vec<u8>, u32, u32);

/// `/JBIG2Globals`: the data and their scan.
#[derive(Clone, Debug)]
pub(crate) struct Globals {
    /// The third pass cuts its text out of them in place: M counts them once ([`strip_text`]).
    pub(crate) data: Vec<u8>,
    pub(crate) scan: Scan,
}

/// The bounds of a decode: M of [`Scan::memory`] with the globals, which the caller holds, the
/// limits and the room ([`crate::Opened::set_room`]).
pub(crate) struct Bounds<'a> {
    pub(crate) memory: u64,
    pub(crate) limits: &'a Limits,
    pub(crate) room: Option<Room>,
}

/// How a pass reads the stream.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Strict,
    Lax,
    /// Lax, without the symbol dictionaries and the text regions.
    WithoutText,
}

/// What a pass that broke the format failed in.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    Globals,
    Page,
}

/// Takes the segments of symbol dictionaries and text regions out of `data`.
fn strip_text(data: &mut Vec<u8>) {
    let (mut kept, mut pos) = (0, 0);
    loop {
        let mut segments = Segments {
            data,
            pos,
            truncated: false,
        };
        let found = segments.next();
        let next = segments.pos;
        // A tail that is no segment goes with the last one.
        let end = found
            .as_ref()
            .map_or(data.len(), |segment| segment.body.end);
        if !matches!(&found, Some(segment) if matches!(segment.kind, 0 | 4 | 6 | 7)) {
            data.copy_within(pos..end, kept);
            kept += end - pos;
        }
        if found.is_none() || next >= data.len() {
            data.truncate(kept);
            return;
        }
        pos = next;
    }
}

/// Runs `run` over the globals or the page of `scan` with the budget and the work of what only the
/// coded data give. The symbol budget B begins at [`FIRST_BUDGET`] and grows [`BUDGET_STEP`] times
/// while `hayro-jbig2` passes it, up to `cap`; W = `held` (the budget of the globals) + B is the
/// memory beside M, checked against the room before a step and never cut by it, so that W and the
/// charge depend on the data and `codec_memory` alone. Before a step the pixels of all symbol
/// bitmaps the budget admits are charged, 8 a byte, for each dictionary, and [`AGGREGATE_WORK`] a
/// symbol with refinement and aggregation; inside it the questions of `hayro-jbig2` to `cancel` are
/// counted against the work left, and charged after it, a failed step too. The result and B; `None`
/// for data that break the format.
fn budgeted<T>(
    scan: &Scan,
    strict: bool,
    (held, cap): (u64, u64),
    bounds: &Bounds<'_>,
    work: &mut Work,
    working: &mut u64,
    mut run: impl FnMut(&DecodeSettings) -> hayro_jbig2::Result<T>,
) -> Result<Option<(T, u64)>, Error> {
    if !scan.coded() {
        let settings = DecodeSettings {
            strict,
            memory_limit: None,
            cancel: None,
        };
        return Ok(run(&settings).ok().map(|value| (value, 0)));
    }
    let page = scan.page.map_or(0, |(w, h, _)| raster(w, h));
    let unit = CHECK_WORK * if scan.refined { REFINED_WEIGHT } else { 1 };
    let mut budget = FIRST_BUDGET.min(cap);
    loop {
        let need = held.saturating_add(budget);
        if let Some(room) = bounds.room
            && need > room.left()
        {
            return Err(limit_error(
                "memory",
                room.used.saturating_add(need),
                room.limit,
            ));
        }
        let limit = scan.charged().saturating_add(budget);
        let pixels = limit.saturating_sub(page).saturating_mul(8);
        charge_pixels(
            work,
            u64::from(scan.symbol_dictionaries)
                .saturating_mul(pixels)
                .saturating_add(scan.aggregated.saturating_mul(AGGREGATE_WORK)),
        )?;
        *working = need.max(*working);
        let left = work.left() as u64;
        let asked = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&asked);
        let settings = DecodeSettings {
            strict,
            memory_limit: Some(usize::try_from(limit).unwrap_or(usize::MAX)),
            cancel: Some(CancelHandle::new(move || {
                counter.fetch_add(1, Ordering::Relaxed) >= left / unit
            })),
        };
        let result = run(&settings);
        let done = asked.load(Ordering::Relaxed).saturating_mul(unit);
        if matches!(result, Err(DecodeError::Cancelled)) {
            return Err(limit_error("image_work", done, left));
        }
        charge_pixels(work, done.min(left))?;
        match result {
            Ok(value) => return Ok(Some((value, budget))),
            Err(DecodeError::MemoryLimitExceeded) if budget < cap => {
                budget = budget.saturating_mul(BUDGET_STEP).min(cap);
            }
            Err(DecodeError::MemoryLimitExceeded) => {
                let limit = bounds.limits.codec_memory;
                return Err(limit_error("codec_memory", limit.saturating_add(1), limit));
            }
            Err(_) => return Ok(None),
        }
    }
}

/// One pass over the parsed stream: the page's row bytes ⌈W/8⌉, bit 1 white (the raster is
/// inverted, K22), the bits past the width 0; its width and height. `scan` — of the data alone and
/// joined with the globals'.
fn pass(
    data: &mut Vec<u8>,
    globals: Option<&mut Globals>,
    mode: Mode,
    scan: &Scan,
    bounds: &Bounds<'_>,
    work: &mut Work,
    working: &mut u64,
) -> Result<Result<Rows, Fault>, Error> {
    charge_pixels(work, scan.work())?;
    let strict = mode == Mode::Strict;
    let of = |scan: &Scan| Scan {
        // Without its text a stream has no symbols.
        symbol_dictionaries: if mode == Mode::WithoutText {
            0
        } else {
            scan.symbol_dictionaries
        },
        text_regions: if mode == Mode::WithoutText {
            0
        } else {
            scan.text_regions
        },
        ..*scan
    };
    let cap = bounds.limits.codec_memory.saturating_sub(bounds.memory);
    let mut held = 0;
    let shared = match globals {
        Some(globals) => {
            // In place: after this pass they are not read again.
            if mode == Mode::WithoutText {
                strip_text(&mut globals.data);
            }
            let found = budgeted(
                &of(&globals.scan),
                strict,
                (0, cap),
                bounds,
                work,
                working,
                |settings| hayro_jbig2::Globals::new(&globals.data, settings),
            )?;
            let Some((shared, budget)) = found else {
                return Ok(Err(Fault::Globals));
            };
            held = budget;
            Some(shared)
        }
        None => None,
    };
    if mode == Mode::WithoutText {
        strip_text(data);
    }
    let found = budgeted(
        &of(scan),
        strict,
        (held, cap - held),
        bounds,
        work,
        working,
        |settings| Page::new_embedded(data, shared.as_ref(), settings)?.decode(),
    )?;
    let Some((bitmap, _)) = found else {
        return Ok(Err(Fault::Page));
    };
    let (w, h) = (bitmap.width(), bitmap.height());
    let stride = (w as usize).div_ceil(8);
    let mut out = Vec::with_capacity(stride * h as usize + 4);
    for row in bitmap.rows() {
        let end = out.len() + stride;
        for word in row {
            out.extend_from_slice(&(!word).to_be_bytes());
        }
        out.truncate(end);
        if w % 8 != 0
            && let Some(last) = out.last_mut()
        {
            *last &= 0xFF << (8 - w % 8);
        }
    }
    Ok(Ok((out, w, h)))
}

/// Page decompression: row bytes ⌈W/8⌉ (bit 1 is white); `working` gets the working memory W beside
/// M, the largest of the passes, of a refused decode too. `page` — the data scan with the
/// globals. Passes: strict; lax, for data that break the format; lax without the symbol
/// dictionaries and the text regions, as `hayro-jbig2` gives the whole page up when a dictionary
/// fails; then the same without globals that do not parse; then a page of the default colour.
pub(crate) fn decode(
    mut data: Vec<u8>,
    globals: Option<&mut Globals>,
    page: &Scan,
    bounds: &Bounds<'_>,
    work: &mut Work,
    working: &mut u64,
    notes: &mut Notes,
) -> Result<Vec<u8>, Error> {
    // Broken data: gs draws no image without page information, with a warning.
    //
    let Some((w, h, default_one)) = page.page else {
        return Err(repair("JBIG2 without page information: not drawn"));
    };
    // ISO 32000-2 7.4.7 admits every segment type but the colour palette (54): drawn by the
    // standard.
    for text in page.departures() {
        notes.by_standard(text);
    }
    if page.end.is_some() {
        notes.repair("JBIG2: a second page information segment: read up to it");
    }
    if page.reserved {
        notes.repair("JBIG2: a segment of an unknown kind skipped");
    }
    if page.falling_stripes {
        notes.repair("JBIG2: end of stripe rows that do not grow: the page height by the largest");
    }
    if let Some(end) = page.end {
        data.truncate(end);
    }
    if let Some(at) = page.height_at
        && let Some(field) = data.get_mut(at..at + 4)
    {
        notes.repair("JBIG2: page of unknown height without stripes: drawn by /Height");
        field.copy_from_slice(&h.to_be_bytes());
    }
    for mut globals in [globals, None] {
        let mut fault = Fault::Page;
        for mode in [Mode::Strict, Mode::Lax, Mode::WithoutText] {
            // What the third pass leaves out must be in the part that failed.
            let coded = match (fault, globals.as_deref()) {
                (Fault::Globals, Some(globals)) => globals.scan.coded(),
                (_, globals) => page.coded() || globals.is_some_and(|globals| globals.scan.coded()),
            };
            if mode == Mode::WithoutText && !coded {
                break;
            }
            let found = pass(
                &mut data,
                globals.as_deref_mut(),
                mode,
                page,
                bounds,
                work,
                working,
            )?;
            let (bytes, width, height) = match found {
                Ok(rows) => rows,
                Err(of) => {
                    fault = of;
                    continue;
                }
            };
            match mode {
                Mode::Strict => {}
                Mode::Lax => notes.warn("JBIG2: stream with violations, drawn"),
                Mode::WithoutText => {
                    notes.repair("JBIG2: broken symbol data: the text left out");
                }
            }
            // The limits were checked on the scan's sides.
            if (width, height) != (w, h) {
                return Err(not_ready(
                    "JBIG2: decompressed page size is not equal to the declared one",
                ));
            }
            return Ok(bytes);
        }
        if fault != Fault::Globals {
            break;
        }
        // Garbage in `/JBIG2Globals` that the parse rejects is skipped in gs (K26).
        notes.warn("JBIG2: /JBIG2Globals not parsed: skipped");
    }
    // K25: a truncated stream — a default-colour page, without a gs message.
    notes.warn("JBIG2: stream truncated: a page of the default colour");
    let stride = (w as usize).div_ceil(8);
    Ok(vec![
        if default_one { 0x00 } else { 0xFF };
        stride * h as usize
    ])
}
