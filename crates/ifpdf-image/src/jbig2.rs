//! JBIG2 (`research/24` §6.3; brief S1-17, R12): an own scan of the segment headers (T.88 §7.2)
//! before decompression, then `hayro-jbig2` with `strict: false` (as gs: a truncation — a
//! default-colour page, garbage in `/JBIG2Globals` skipped) and a second parse with `strict: true`
//! for a class 2 warning.

use hayro_jbig2::{DecodeSettings, Decoder, Globals, Page};

use crate::{Error, Notes, not_ready, repair};

/// The largest side that `hayro-jbig2` takes without a memory budget (R12).
const MAX_SIDE: u32 = 65_535;

/// The memory of `hayro-jbig2` per segment header, bytes: the parse's `Vec<Segment>` — 64 bytes per
/// segment, the capacity grows by doubling, at a move the old and new buffers live together (3 ×
/// 64); the stable-sort buffer by number is smaller. Measurement: 192.0 bytes per segment at 2^21 +
/// 1 segments (`measurements.md`, M5; re-review of the part 1 fixes, finding 3).
const SEGMENT_BYTES: u64 = 192;

/// The sum of generic region areas — no more than so many page areas (re-review of the part 1
/// fixes, finding 1; coordinator decision — k = 4): `hayro-jbig2` decompresses each region whole
/// and is not interrupted, the time grows with the number of regions. The M5 fixtures reach 2.000
/// (overlapping regions), the JBIG2 corpus has none — a margin of two times (`measurements.md`,
/// M5).
const REGION_AREA_PAGES: u64 = 4;

/// A `hayro-jbig2` raster w × h, bytes: a row is u32 words, 4·⌈w/32⌉ (`bitmap.rs`, `Word`;
/// re-review of the part 1 fixes, finding 2).
fn raster(w: u32, h: u32) -> u64 {
    4 * u64::from(w).div_ceil(32) * u64::from(h)
}

/// The memory of a `hayro-jbig2` table segment (53) per byte of its data, bytes (brief S1-280-P3i,
/// I4; `hayro-jbig2` 0.4 `huffman_table.rs`, `read_custom` and `build`): a table line takes at
/// least 2 bits of the data (HTPS and HTRS are at least 1 bit each), so at most 4 lines a byte; a
/// line's code inserts at most its prefix length, at most 255, tree nodes of 16 bytes, and the
/// node and line vectors grow by doubling (3 × at a move).
const TABLE_BYTES: u64 = 4 * (255 * 3 * 16 + 3 * 16);

/// The decode work of a table segment per byte of its data, in steps: the code assignment walks
/// every line for each prefix length up to 255 (`build`).
const TABLE_WORK: u64 = 4 * 255;

/// The gray-scale planes of a halftone region at most (HBPP = ⌈log₂(GRAYMAX + 1)⌉ and the pattern
/// dictionary's collective bitmap is at most 65 535 wide).
const HALFTONE_PLANES: u64 = 16;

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
    /// (GRAYMAX + 1)·HDPW·HDPH a pattern dictionary, [`TABLE_WORK`] a byte of a table.
    pub dictionary_work: u64,
    /// The memory of the pattern dictionaries and tables (a part of `kept_regions`), bytes.
    pub dictionaries: u64,
    /// The largest pattern HDPW·HDPH of the pattern dictionaries, in pixels.
    pub pattern_cell: u64,
    /// The sum of the halftone grid cells HGW·HGH.
    pub grid_cells: u64,
    /// Table segments (53).
    pub tables: u32,
    /// Refinement region segments (40, 42, 43).
    pub refinements: u32,
    /// The stream is cut off at a segment header or data.
    pub truncated: bool,
    /// Segments.
    pub segments: u32,
    /// References to other segments (T.88 §7.2.5): `hayro-jbig2` holds them as u32 words.
    pub refs: u64,
}

impl Scan {
    /// The decompression output: the page row bytes ⌈W/8⌉·H.
    pub fn page_bytes(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| u64::from(w).div_ceil(8) * u64::from(h))
    }

    /// The decompression work, in pixels: the page, the regions, the dictionaries and the halftone
    /// grids (each cell: its gray-scale planes and one pattern), two parses (soft and strict): the
    /// `image_work` unit (diff review of S1-17 part 3, item 3; calibration: `measurements.md`).
    pub fn work(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| u64::from(w) * u64::from(h))
            .saturating_add(self.regions_area)
            .saturating_add(self.dictionary_work)
            .saturating_add(
                self.grid_cells
                    .saturating_mul(HALFTONE_PLANES.saturating_add(self.pattern_cell)),
            )
            .saturating_mul(2)
    }

    /// The memory of the `hayro-jbig2` segment headers, bytes: 192 per segment and 4 per reference.
    pub fn headers(&self) -> u64 {
        u64::from(self.segments)
            .saturating_mul(SEGMENT_BYTES)
            .saturating_add(self.refs.saturating_mul(4))
    }

    /// The decompression memory, bytes: the `hayro-jbig2` page raster and the page row bytes of the
    /// soft and strict parses (3 page rasters 4·⌈W/32⌉·H), the region rasters, the segment headers.
    pub fn memory(&self) -> u64 {
        self.page
            .map_or(0, |(w, h, _)| raster(w, h))
            .saturating_mul(3)
            .saturating_add(self.region)
            .saturating_add(self.kept_regions)
            .saturating_add(self.headers())
    }

    /// The page scan with the dictionaries of `/JBIG2Globals` (`globals`, its scan): `hayro-jbig2`
    /// decodes them once a parse, plus the check of the globals (3 times), keeps them through the
    /// page, and a halftone grid of the page may take its patterns from them.
    pub fn with_globals(mut self, globals: &Scan) -> Scan {
        self.kept_regions = self.kept_regions.saturating_add(globals.dictionaries);
        self.dictionaries = self.dictionaries.saturating_add(globals.dictionaries);
        self.pattern_cell = self.pattern_cell.max(globals.pattern_cell);
        self.tables = self.tables.saturating_add(globals.tables);
        // `work` doubles the page's terms; the globals are decoded three times.
        self.dictionary_work = self
            .dictionary_work
            .saturating_add(globals.dictionary_work.saturating_mul(3).div_ceil(2));
        self
    }
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_be_bytes)
}

/// A pattern dictionary (16, T.88 §7.4.4): HDPW, HDPH, GRAYMAX; its memory in `hayro-jbig2` 0.4
/// (`decode/pattern.rs`, `decode`): the collective bitmap (GRAYMAX + 1)·HDPW × HDPH, a raster
/// per pattern with its bitmap header (48 bytes), and for patterns of at most 32 × 32 the 32
/// shifted copies of each pattern row in two words. A collective bitmap wider than 65 535 is the
/// largest side `hayro-jbig2` takes (R12).
fn pattern_dictionary(scan: &mut Scan, body: &[u8]) -> Result<bool, Error> {
    let (Some(&w), Some(&h), Some(graymax)) = (body.get(1), body.get(2), be32(body, 3)) else {
        return Ok(false);
    };
    let (w, h) = (u32::from(w), u32::from(h));
    // A pattern without a side: `hayro-jbig2` refuses the segment and allocates nothing.
    if w == 0 || h == 0 {
        return Ok(true);
    }
    // The first adaptive pixel of the arithmetic coder lies at −HDPW; `hayro-jbig2` 0.4
    // (`decode/pattern.rs`) computes it as `-(HDPW as i8)`: a pattern wider than 128 decodes to
    // noise, one of 128 overflows (a panic in a build with overflow checks). Bit 0 of the flags:
    // MMR coding, which has no adaptive pixel.
    if w > 127 && body.first().is_some_and(|flags| flags & 1 == 0) {
        return Err(not_ready(
            "JBIG2: arithmetic pattern dictionary of patterns wider than 127",
        ));
    }
    let patterns = u64::from(graymax) + 1;
    let wide = patterns.saturating_mul(u64::from(w));
    if wide > u64::from(MAX_SIDE) {
        return Err(not_ready(
            "JBIG2: pattern dictionary wider than 65 535 (GRAYMAX + 1)·HDPW",
        ));
    }
    let shifted = if w <= 32 && h <= 32 {
        patterns * 32 * u64::from(h) * 2 * 4
    } else {
        0
    };
    let memory = raster(wide as u32, h)
        .saturating_add(patterns.saturating_mul(raster(w, h).saturating_add(48)))
        .saturating_add(shifted);
    scan.dictionaries = scan.dictionaries.saturating_add(memory);
    scan.kept_regions = scan.kept_regions.saturating_add(memory);
    scan.dictionary_work = scan
        .dictionary_work
        .saturating_add(wide.saturating_mul(u64::from(h)));
    scan.pattern_cell = scan.pattern_cell.max(u64::from(w * h));
    Ok(true)
}

/// A scan of the segments of the embedded organization (T.88 §7.2, ISO 32000-1 §7.4.7): generic
/// (36, 38, 39), halftone (20, 22, 23) and refinement (40, 42, 43) regions, pattern dictionaries
/// (16), tables (53), page information (48), end of page, stripe and file (49–51), profiles (52)
/// and extensions (62) are read, with the memory and work `hayro-jbig2` takes for them, as it has
/// no memory budget (brief S1-280-P3i, I4); symbol dictionaries (0) and text regions (4, 6, 7) are
/// R7+: their memory is in the coded data, not in a header (`measurements.md` of S1-280-P3i). A
/// page or region side or a halftone grid side above 65 535 is R7+; an immediate generic region
/// of length 0xFFFFFFFF is R7+. More than one page information is R7+: `hayro-jbig2` takes the
/// page with the lowest segment number (diff review part 1, item 3). A region larger than the page
/// by area is drawn clipped to the page, as gs draws it silently (measure `i4_jbig2` of
/// S1-280-P3i); its raster is in the memory estimate. A sum of region areas above 4 page areas is
/// R7+: the decompression time (re-review of the fixes, finding 1).
pub fn scan(data: &[u8]) -> Result<Scan, Error> {
    let mut scan = Scan::default();
    let mut pos = 0usize;
    while pos < data.len() {
        let Some(number) = be32(data, pos) else {
            scan.truncated = true;
            break;
        };
        let (Some(&flags), Some(&refer)) = (data.get(pos + 4), data.get(pos + 5)) else {
            scan.truncated = true;
            break;
        };
        let kind = flags & 0x3f;
        let mut at = pos + 5;
        let count = match refer >> 5 {
            7 => {
                let Some(long) = be32(data, at) else {
                    scan.truncated = true;
                    break;
                };
                let count = (long & 0x1fff_ffff) as usize;
                at += 4 + (count + 1).div_ceil(8);
                count
            }
            5 | 6 => {
                // A wrong number of references: not a segment — garbage, like a truncation (K26).
                scan.truncated = true;
                break;
            }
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
        at = at.saturating_add(count.saturating_mul(size));
        at = at.saturating_add(if flags & 0x40 != 0 { 4 } else { 1 });
        let Some(length) = be32(data, at) else {
            scan.truncated = true;
            break;
        };
        at += 4;
        match kind {
            16 | 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 | 48..=53 | 62 => {}
            other => return Err(not_ready(format!("JBIG2: segment of kind {other}"))),
        }
        if length == u32::MAX {
            return Err(not_ready(
                "JBIG2: immediate generic region of unknown length (0xFFFFFFFF)",
            ));
        }
        let body = data.get(at..).unwrap_or_default();
        if kind == 16 && !pattern_dictionary(&mut scan, body)? {
            scan.truncated = true;
            break;
        }
        if matches!(kind, 40 | 42 | 43) {
            scan.refinements = scan.refinements.saturating_add(1);
        }
        if kind == 53 {
            scan.tables = scan.tables.saturating_add(1);
            let bytes = u64::from(length).min(body.len() as u64);
            scan.dictionaries = scan
                .dictionaries
                .saturating_add(bytes.saturating_mul(TABLE_BYTES));
            scan.kept_regions = scan
                .kept_regions
                .saturating_add(bytes.saturating_mul(TABLE_BYTES));
            scan.dictionary_work = scan
                .dictionary_work
                .saturating_add(bytes.saturating_mul(TABLE_WORK));
        }
        if matches!(kind, 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 | 48) {
            let (Some(w), Some(h)) = (be32(body, 0), be32(body, 4)) else {
                scan.truncated = true;
                break;
            };
            if w > MAX_SIDE || h > MAX_SIDE {
                return Err(not_ready(format!(
                    "JBIG2: side of {} is greater than 65 535",
                    if kind == 48 { "the page" } else { "the region" }
                )));
            }
            // Generic region flags (T.88 §7.4.6.2) after the 17 bytes of region information:
            // EXTTEMPLATE (bit 4) — hayro-jbig2 diverges from gs on all three streams of
            // `hayro-jbig2/tests` (M5, test codecs.rs).
            if matches!(kind, 36 | 38 | 39) && body.get(17).is_some_and(|f| f & 0x10 != 0) {
                return Err(not_ready(
                    "JBIG2: generic region with an extended template (EXTTEMPLATE)",
                ));
            }
            if kind == 48 {
                scan.pages += 1;
                if scan.page.is_none() {
                    let default_one = body.get(16).is_some_and(|f| f & 0x04 != 0);
                    scan.page = Some((w, h, default_one));
                }
            } else {
                let bytes = raster(w, h);
                let area = u64::from(w) * u64::from(h);
                scan.regions_area = scan.regions_area.saturating_add(area);
                // While decoded: the region's raster (an intermediate one is then kept), the
                // reference copy of a refinement region (`page_bitmap_area`), the gray-scale image
                // of a halftone grid: GSVALS in u32, a plane and the previous plane, the skip mask
                // (`gray_scale.rs`, `decode_bitplanes`; `halftone.rs`, `compute_skip_bitmap`).
                let mut transient = if matches!(kind, 36 | 20 | 40) {
                    0
                } else {
                    bytes
                };
                if matches!(kind, 40 | 42 | 43) {
                    transient = transient.saturating_add(bytes);
                }
                if matches!(kind, 20 | 22 | 23) {
                    // The grid lies in bytes 18..26 of the segment. A segment too short for it is
                    // skipped by `hayro-jbig2`, which reads on, so the scan does too: a stop here
                    // would leave the segments after it uncounted.
                    let grid = |at| {
                        if length < 26 {
                            return 0;
                        }
                        be32(body, at).unwrap_or(0)
                    };
                    let (gw, gh) = (grid(18), grid(22));
                    if gw > MAX_SIDE || gh > MAX_SIDE {
                        return Err(not_ready(
                            "JBIG2: side of the halftone grid is greater than 65 535",
                        ));
                    }
                    let cells = u64::from(gw) * u64::from(gh);
                    scan.grid_cells = scan.grid_cells.saturating_add(cells);
                    transient = transient
                        .saturating_add(cells.saturating_mul(4))
                        .saturating_add(raster(gw, gh).saturating_mul(3));
                }
                scan.region = scan.region.max(transient);
                if matches!(kind, 36 | 20 | 40) {
                    scan.kept_regions = scan.kept_regions.saturating_add(bytes);
                }
            }
        }
        scan.segments = scan.segments.saturating_add(1);
        scan.refs = scan.refs.saturating_add(count as u64);
        let end = at as u64 + u64::from(length);
        if end > data.len() as u64 {
            scan.truncated = true;
            break;
        }
        pos = end as usize;
    }
    if scan.pages > 1 {
        return Err(not_ready(format!(
            "JBIG2: {} page information segments, more than one",
            scan.pages
        )));
    }
    if let Some((w, h, _)) = scan.page {
        let page = u64::from(w) * u64::from(h);
        if scan.regions_area > REGION_AREA_PAGES * page {
            return Err(not_ready(format!(
                "JBIG2: sum of region areas is greater than {REGION_AREA_PAGES} page areas"
            )));
        }
    }
    Ok(scan)
}

/// The page's row bytes: bit 1 is white (the raster is inverted, K22).
struct Sink {
    out: Vec<u8>,
    stride: usize,
    row: usize,
    x: usize,
    cap: usize,
}

impl Sink {
    fn put(&mut self, black: bool, count: usize) {
        if !black {
            for i in self.x..self.x + count {
                let at = self.row * self.stride + i / 8;
                if at < self.cap
                    && let Some(byte) = self.out.get_mut(at)
                {
                    *byte |= 0x80 >> (i % 8);
                }
            }
        }
        self.x += count;
    }
}

impl Decoder for Sink {
    fn push_pixel(&mut self, black: bool) {
        self.put(black, 1);
    }
    fn push_pixel_chunk(&mut self, black: bool, chunk_count: u32) {
        self.put(black, 8 * chunk_count as usize);
    }
    fn next_line(&mut self) {
        self.row += 1;
        self.x = 0;
    }
}

/// A page of the parsed stream in row bytes ⌈W/8⌉ and its width.
fn run(data: &[u8], globals: Option<&[u8]>, strict: bool) -> Option<(Vec<u8>, u32)> {
    let settings = DecodeSettings { strict };
    let globals = match globals {
        Some(bytes) => Some(Globals::new(bytes, &settings).ok()?),
        None => None,
    };
    let page = Page::new_embedded(data, globals.as_ref(), &settings).ok()?;
    let (w, h) = (page.width(), page.height());
    let stride = (w as usize).div_ceil(8);
    let cap = stride * h as usize;
    let mut sink = Sink {
        out: vec![0; cap],
        stride,
        row: 0,
        x: 0,
        cap,
    };
    page.decode(&mut sink).ok()?;
    Some((sink.out, w))
}

/// Page decompression: row bytes ⌈W/8⌉ (bit 1 is white). `page` — the data scan, `globals_scan` —
/// the `/JBIG2Globals` scan.
pub(crate) fn decode(
    data: &[u8],
    globals: Option<&[u8]>,
    page: &Scan,
    notes: &mut Notes,
) -> Result<Vec<u8>, Error> {
    // Broken data: gs draws no image without page information, with a warning (measure
    // `i4_jbig2` of S1-280-P3i, `no_page`).
    let Some((w, h, default_one)) = page.page else {
        return Err(repair("JBIG2 without page information: not drawn"));
    };
    // ISO 32000-2 7.4.7 admits every segment type but the colour palette (54); gs 10.08.0 drew none
    // of the measured fixtures with a table segment or a refinement region (measure `i4_jbig2` of
    // S1-280-P3i, `table`, `refinement`): drawn by the standard.
    if page.tables > 0 {
        notes.by_standard("JBIG2: a table segment read (ISO/IEC 14492 7.4.13; ISO 32000-2 7.4.7)");
    }
    if page.refinements > 0 {
        notes.by_standard(
            "JBIG2: a refinement region drawn (ISO/IEC 14492 6.3, 7.4.7; ISO 32000-2 7.4.7)",
        );
    }
    // Garbage in `/JBIG2Globals` that the parse rejects is skipped in gs (K26).
    let mut globals = globals;
    if let Some(bytes) = globals
        && Globals::new(bytes, &DecodeSettings { strict: false }).is_err()
    {
        notes.warn("JBIG2: /JBIG2Globals not parsed: skipped");
        globals = None;
    }
    let lax = run(data, globals, false);
    let strict = run(data, globals, true);
    match (lax, strict) {
        (Some((bytes, width)), strict) => {
            if width != w {
                return Err(not_ready(
                    "JBIG2: decompressed page width is not equal to the declared one",
                ));
            }
            if strict.as_ref().map(|(s, _)| s) != Some(&bytes) {
                notes.warn("JBIG2: stream with violations, drawn");
            }
            Ok(bytes)
        }
        (None, _) => {
            // K25: a truncated stream — a default-colour page, without a gs message.
            notes.warn("JBIG2: stream truncated: a page of the default colour");
            let stride = (w as usize).div_ceil(8);
            Ok(vec![
                if default_one { 0x00 } else { 0xFF };
                stride * h as usize
            ])
        }
    }
}
