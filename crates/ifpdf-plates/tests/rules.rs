//
//
//

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ifpdf_cos::filter::{Filter, Params, Work, decode};
use ifpdf_plates::{
    Bits, Equivalent, Error, FULL, FileContent, FileFormat, FileSpec, Format, Ink, JPEG_MAX_SIDE,
    OneBitCompression, PageWriter, PlateSpec, Screen, ScreenInk, TiffCompression, TiffPages,
    TiffSamples, composite_row8, jpeg_gray, png_gray, tiff_composite, tiff_gray, tiff_image,
    worst_size,
};

// ---------------------------------------------------------------- counting allocator

/// Counts the allocations of only the thread where counting is on (`peak_of`): the tests of the
/// binary run in parallel, and the allocations of other threads — other tests and libtest itself —
/// are not in the peak.
struct Counting;

thread_local! {
    static TRACK: Cell<bool> = const { Cell::new(false) };
    static CURRENT: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(size: usize) {
    let _ = TRACK.try_with(|track| {
        if track.get() {
            let now = CURRENT.with(|c| {
                let v = c.get() + size;
                c.set(v);
                v
            });
            PEAK.with(|p| p.set(p.get().max(now)));
        }
    });
}

fn shrink(size: usize) {
    let _ = TRACK.try_with(|track| {
        if track.get() {
            CURRENT.with(|c| c.set(c.get().saturating_sub(size)));
        }
    });
}

// SAFETY: all calls are passed to `System` unchanged; the counters are per thread, without
// allocations (`const` thread_local).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the contract of `GlobalAlloc::alloc` is passed to `System` as is.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the block was allocated by this same allocator with the same `layout`.
        unsafe { System.dealloc(pointer, layout) };
        shrink(layout.size());
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The peak of allocations of this thread during `f`, bytes.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    CURRENT.with(|c| c.set(0));
    PEAK.with(|p| p.set(0));
    TRACK.with(|t| t.set(true));
    let value = f();
    TRACK.with(|t| t.set(false));
    (value, PEAK.with(Cell::get))
}

/// The thread's peak is only its allocations: its own 1 MiB is in the peak, and 1 MiB of another
/// thread inside the measuring window is not (with a shared counter the allocations of parallel
/// tests got into the peak) — a closure without allocations gives a peak of 0.
#[test]
fn peak_is_of_the_measuring_thread_only() {
    let (len, own) = peak_of(|| std::hint::black_box(vec![1u8; 1 << 20]).len());
    assert!(own >= len, "own block {len} bytes, peak {own}");
    let go = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let other = s.spawn(|| {
            while !go.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            let block = std::hint::black_box(vec![1u8; 1 << 20]);
            done.store(true, Ordering::Release);
            block.len()
        });
        let ((), peak) = peak_of(|| {
            go.store(true, Ordering::Release);
            while !done.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
        });
        assert_eq!(other.join().unwrap(), 1 << 20);
        assert_eq!(peak, 0, "allocated {peak} bytes");
    });
}

// ---------------------------------------------------------------- helpers

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }

    fn words(&mut self, n: usize) -> Vec<u16> {
        (0..n).map(|_| self.next() as u16).collect()
    }
}

/// An IFD entry: tag, type, count, value bytes (from the entry or by the offset) and the offset, if
/// the value is outside the entry.
#[derive(Debug)]
struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    data: Vec<u8>,
    outside: Option<u32>,
}

#[derive(Debug)]
struct Tiff {
    ifd: u32,
    entries: Vec<Entry>,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn parse(b: &[u8]) -> Tiff {
    assert_eq!(&b[..4], b"II\x2a\x00", "header");
    let ifd = u32_at(b, 4);
    let at = ifd as usize;
    let n = u16_at(b, at) as usize;
    let mut entries = Vec::new();
    for i in 0..n {
        let e = at + 2 + 12 * i;
        let tag = u16_at(b, e);
        let kind = u16_at(b, e + 2);
        let count = u32_at(b, e + 4);
        let size = match kind {
            3 => 2,
            4 => 4,
            5 => 8,
            7 => 1,
            other => panic!("type {other}"),
        } * count as usize;
        let (data, outside) = if size <= 4 {
            (b[e + 8..e + 8 + size].to_vec(), None)
        } else {
            let o = u32_at(b, e + 8);
            (b[o as usize..o as usize + size].to_vec(), Some(o))
        };
        entries.push(Entry {
            tag,
            kind,
            count,
            data,
            outside,
        });
    }
    assert_eq!(u32_at(b, at + 2 + 12 * n), 0, "there is no next IFD");
    Tiff { ifd, entries }
}

impl Tiff {
    fn get(&self, tag: u16) -> &Entry {
        self.entries
            .iter()
            .find(|e| e.tag == tag)
            .unwrap_or_else(|| panic!("no tag {tag}"))
    }

    fn values(&self, tag: u16) -> Vec<u32> {
        let e = self.get(tag);
        match e.kind {
            3 => e
                .data
                .chunks(2)
                .map(|c| u32::from(u16::from_le_bytes([c[0], c[1]])))
                .collect(),
            4 => e
                .data
                .chunks(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect(),
            5 => vec![u32::from_le_bytes([
                e.data[0], e.data[1], e.data[2], e.data[3],
            ])],
            _ => unreachable!(),
        }
    }

    fn strips<'a>(&self, b: &'a [u8]) -> Vec<&'a [u8]> {
        let offsets = self.values(273);
        let counts = self.values(279);
        assert_eq!(offsets.len(), counts.len());
        offsets
            .iter()
            .zip(&counts)
            .map(|(&o, &c)| &b[o as usize..(o + c) as usize])
            .collect()
    }
}

/// Parsing the LZW code stream of one strip (TIFF 6.0, p. 58–61; early-change width). The first
/// code is Clear, there are no entries ≥ 4094, Clear inside a strip comes right after entry 4093,
/// the last is EOI, after it zeros to a byte boundary and the end of the strip. Returns the
/// unpacked bytes and the count of Clear.
fn parse_codes(strip: &[u8]) -> (Vec<u8>, usize) {
    let total_bits = strip.len() * 8;
    let mut pos = 0usize;
    let read = |pos: &mut usize, width: usize| -> u16 {
        assert!(*pos + width <= total_bits, "the stream ended without EOI");
        let mut code = 0u16;
        for _ in 0..width {
            let bit = (strip[*pos / 8] >> (7 - *pos % 8)) & 1;
            code = code << 1 | u16::from(bit);
            *pos += 1;
        }
        code
    };
    let mut table: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
    table.push(Vec::new());
    table.push(Vec::new());
    let width_of = |entries: usize| match entries + 1 {
        ..512 => 9,
        512..1024 => 10,
        1024..2048 => 11,
        _ => 12,
    };
    let mut out = Vec::new();
    let mut previous: Option<Vec<u8>> = None;
    let mut clears = 0;
    let mut first = true;
    loop {
        let code = read(&mut pos, width_of(table.len()));
        if first {
            assert_eq!(code, 256, "the first code is Clear");
            first = false;
        }
        match code {
            256 => {
                if clears > 0 || !out.is_empty() {
                    // the encoder writes Clear right after entry 4093; the decoder, which lags by
                    // an entry, knows 4093 entries (0…4092) by this code
                    assert_eq!(
                        table.len(),
                        4093,
                        "Clear inside a strip not after entry 4093"
                    );
                }
                clears += 1;
                table.truncate(258);
                previous = None;
            }
            257 => break,
            _ => {
                let code = code as usize;
                let entry = if code < table.len() {
                    assert!(!(256..258).contains(&code), "code {code}");
                    table[code].clone()
                } else {
                    let p = previous
                        .clone()
                        .expect("a code outside the table without a previous one");
                    assert_eq!(code, table.len(), "a code outside the table");
                    let mut e = p.clone();
                    e.push(p[0]);
                    e
                };
                if let Some(p) = previous.take() {
                    let mut added = p;
                    added.push(entry[0]);
                    assert!(table.len() < 4094, "entry {} ≥ 4094", table.len());
                    table.push(added);
                }
                out.extend_from_slice(&entry);
                previous = Some(entry);
            }
        }
    }
    let rest = total_bits - pos;
    assert!(rest < 8, "{rest} more bits after EOI");
    for bit in pos..total_bits {
        assert_eq!(
            (strip[bit / 8] >> (7 - bit % 8)) & 1,
            0,
            "the padding is not zero"
        );
    }
    (out, clears)
}

fn lzw_decode(strip: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut work = Work::new(usize::MAX);
    decode(
        strip,
        &[Filter::Lzw],
        &[Params { early_change: true }],
        usize::MAX,
        &mut work,
        |chunk| out.extend_from_slice(chunk),
    )
    .expect("ifpdf_cos LZW");
    out
}

/// Checks of the TIFF device (R7): tags in ascending order, even offsets, filler.
fn check_layout(b: &[u8], composite: bool) -> Tiff {
    let t = parse(b);
    assert_eq!(t.ifd % 2, 0, "the IFD is at an even offset");
    let tags: Vec<u16> = t.entries.iter().map(|e| e.tag).collect();
    let mut want = vec![
        256, 257, 258, 259, 262, 273, 277, 278, 279, 282, 283, 284, 296,
    ];
    if composite {
        want.push(332);
    }
    assert_eq!(tags, want, "tags and order");
    for e in &t.entries {
        if let Some(o) = e.outside {
            assert_eq!(o % 2, 0, "the value of tag {} is at an even offset", e.tag);
        }
        assert!(e.count >= 1);
    }
    let offsets = t.values(273);
    let counts = t.values(279);
    for (i, (&o, &c)) in offsets.iter().zip(&counts).enumerate() {
        let end = (o + c) as usize;
        let next = offsets.get(i + 1).copied().unwrap_or(t.ifd) as usize;
        if c % 2 == 1 {
            assert_eq!(next, end + 1, "a filler after odd strip {i}");
            assert_eq!(b[end], 0, "the filler is 0");
        } else {
            assert_eq!(next, end, "strip {i} without a gap");
        }
    }
    assert_eq!(t.values(284), [1]);
    assert_eq!(t.values(296), [2]);
    t
}

fn file_values8(ink: &[u8]) -> Vec<u8> {
    ink.iter().map(|v| 255 - v).collect()
}

fn file_values16_le(ink: &[u16]) -> Vec<u8> {
    ink.iter().flat_map(|v| (65535 - v).to_le_bytes()).collect()
}

// ---------------------------------------------------------------- TIFF

#[test]
fn tiff_tags_alignment_and_two_decoders() {
    let mut rng = Rng(16);
    for (w, h) in [(1, 1), (3, 5), (7, 3), (4096, 40), (333, 777)] {
        let ink = rng.bytes((w * h) as usize);
        for c in [TiffCompression::Lzw, TiffCompression::None] {
            let file = tiff_gray(w, h, Ink::U8(&ink), 300, c, u64::MAX).unwrap();
            let t = check_layout(&file, false);
            assert_eq!(t.values(256), [w]);
            assert_eq!(t.values(257), [h]);
            assert_eq!(t.values(258), [8]);
            assert_eq!(t.values(262), [1]);
            assert_eq!(t.values(277), [1]);
            assert_eq!(t.values(282), [300]);
            assert_eq!(t.values(278), [(65_536 / w).clamp(1, h)]);
            let mut lzw = Vec::new();
            let mut parsed = Vec::new();
            for strip in t.strips(&file) {
                match c {
                    TiffCompression::Lzw => {
                        assert_eq!(t.values(259), [5]);
                        lzw.extend(lzw_decode(strip));
                        parsed.extend(parse_codes(strip).0);
                    }
                    TiffCompression::None => {
                        assert_eq!(t.values(259), [1]);
                        lzw.extend_from_slice(strip);
                        parsed.extend_from_slice(strip);
                    }
                }
            }
            assert_eq!(lzw, file_values8(&ink), "{w}×{h} {c:?}: ifpdf_cos");
            assert_eq!(
                parsed,
                file_values8(&ink),
                "{w}×{h} {c:?}: parsing the codes"
            );
        }
    }
}

#[test]
fn lzw_noise_crosses_the_4096_table_limit() {
    let mut rng = Rng(4096);
    let (w, h) = (4096u32, 48u32);
    let ink = rng.bytes((w * h) as usize);
    let file = tiff_gray(w, h, Ink::U8(&ink), 72, TiffCompression::Lzw, u64::MAX).unwrap();
    let t = check_layout(&file, false);
    let mut clears = 0;
    let mut out = Vec::new();
    for strip in t.strips(&file) {
        let (bytes, n) = parse_codes(strip);
        clears += n;
        out.extend(bytes);
    }
    assert_eq!(out, file_values8(&ink));
    assert!(
        clears > t.strips(&file).len() * 2,
        "Clear inside strips: {clears}"
    );
    assert!(
        file.len() as u64 <= worst_size(Format::Tiff(TiffCompression::Lzw), w, h, Bits::Eight, 1)
    );
}

#[test]
fn lzw_every_table_boundary_round_trips() {
    // the data length passes through the width boundaries and Clear in the last code and EOI
    let mut rng = Rng(77);
    let noise = rng.bytes(9000);
    for n in (1..=600).chain(3830..3850).chain(7660..7700) {
        let ink = &noise[..n];
        let file = tiff_gray(
            n as u32,
            1,
            Ink::U8(ink),
            72,
            TiffCompression::Lzw,
            u64::MAX,
        )
        .unwrap();
        let t = parse(&file);
        let strip = t.strips(&file)[0];
        assert_eq!(parse_codes(strip).0, file_values8(ink), "n = {n}");
        assert_eq!(lzw_decode(strip), file_values8(ink), "n = {n}");
    }
}

/// Plates of synthetic pages (almost empty, a spot ink, a gradient with noise, noise, 16 bit) and
/// the composite: the `gsref` reader returns the source samples (the LZW run path).
#[test]
fn lzw_synthetic_pages_round_trip_through_gsref() {
    let mut rng = Rng(137);
    let (w, h) = (1700u32, 900u32);
    let n = (w * h) as usize;
    let mut sparse = vec![0u8; n];
    for (x0, y0, x1, y1, v) in [
        (10, 10, 400, 30, 255),
        (900, 100, 1650, 800, 128),
        (5, 850, 6, 899, 7),
    ] {
        for y in y0..y1 {
            sparse[y * w as usize + x0..y * w as usize + x1].fill(v);
        }
    }
    let flat = vec![77u8; n];
    let gradient: Vec<u8> = (0..n)
        .map(|i| ((i % w as usize) * 255 / w as usize) as u8 ^ (rng.next() as u8 & 3))
        .collect();
    let noise = rng.bytes(n);
    for (name, ink) in [
        ("sparse", &sparse),
        ("flat", &flat),
        ("gradient", &gradient),
        ("noise", &noise),
    ] {
        let file = tiff_gray(w, h, Ink::U8(ink), 300, TiffCompression::Lzw, u64::MAX).unwrap();
        let gray = gsref::read::tiff(&file, u64::MAX).unwrap();
        assert_eq!((gray.width, gray.height), (w, h), "{name}");
        assert!(
            matches!(&gray.ink, gsref::Samples::U8(v) if v == ink),
            "{name}"
        );
    }
    let words: Vec<u16> = sparse.iter().map(|&v| u16::from(v) * 257).collect();
    let file = tiff_gray(w, h, Ink::U16(&words), 300, TiffCompression::Lzw, u64::MAX).unwrap();
    let gray = gsref::read::tiff(&file, u64::MAX).unwrap();
    assert!(
        matches!(&gray.ink, gsref::Samples::U16(v) if *v == words),
        "16 bit"
    );
    let plates = [
        (Ink::U8(&sparse), Equivalent::PROCESS[0]),
        (Ink::U8(&flat), Equivalent::PROCESS[1]),
        (Ink::U8(&gradient), Equivalent([0, 32704, 32760, 0])),
    ];
    let file = tiff_composite(w, h, &plates, 300, TiffCompression::Lzw, u64::MAX).unwrap();
    let (cw, ch, cmyk) = gsref::read::tiff_composite(&file, u64::MAX).unwrap();
    assert_eq!((cw, ch), (w, h));
    let mut want = Vec::with_capacity(4 * n);
    let mut out = vec![0u8; 4 * w as usize];
    for y in 0..h as usize {
        let span = y * w as usize..(y + 1) * w as usize;
        let rows = [
            (&sparse[span.clone()], Equivalent::PROCESS[0]),
            (&flat[span.clone()], Equivalent::PROCESS[1]),
            (&gradient[span], Equivalent([0, 32704, 32760, 0])),
        ];
        composite_row8(&rows, &mut out);
        want.extend_from_slice(&out);
    }
    assert!(cmyk == want, "composite");
}

#[test]
fn tiff_extreme_sizes_and_16_bit_little_endian() {
    let mut rng = Rng(5);
    for (w, h) in [(1u32, 1u32), (1, 100_000), (100_000, 1)] {
        let ink8 = rng.bytes((w * h) as usize);
        let ink16 = rng.words((w * h) as usize);
        for c in [TiffCompression::Lzw, TiffCompression::None] {
            let f8 = tiff_gray(w, h, Ink::U8(&ink8), 72, c, u64::MAX).unwrap();
            let f16 = tiff_gray(w, h, Ink::U16(&ink16), 72, c, u64::MAX).unwrap();
            for (file, want, bits) in [
                (&f8, file_values8(&ink8), 8),
                (&f16, file_values16_le(&ink16), 16),
            ] {
                let t = check_layout(file, false);
                assert_eq!(t.values(258), [bits]);
                let got: Vec<u8> = t
                    .strips(file)
                    .iter()
                    .flat_map(|s| match c {
                        TiffCompression::Lzw => lzw_decode(s),
                        TiffCompression::None => s.to_vec(),
                    })
                    .collect();
                assert_eq!(got, want, "{w}×{h} {bits} bit {c:?}");
                let bound = worst_size(
                    Format::Tiff(c),
                    w,
                    h,
                    if bits == 8 {
                        Bits::Eight
                    } else {
                        Bits::Sixteen
                    },
                    1,
                );
                assert!(
                    file.len() as u64 <= bound,
                    "{w}×{h}: {} > {bound}",
                    file.len()
                );
            }
        }
    }
}

#[test]
fn empty_plate_is_white_and_noise_fits_the_estimate() {
    let mut rng = Rng(9);
    for bits in [Bits::Eight, Bits::Sixteen] {
        let file = tiff_gray(50, 20, Ink::Empty(bits), 72, TiffCompression::Lzw, u64::MAX).unwrap();
        let t = check_layout(&file, false);
        let got: Vec<u8> = t.strips(&file).iter().flat_map(|s| lzw_decode(s)).collect();
        assert_eq!(got, vec![0xFF; 50 * 20 * usize::from(bits.bytes())]);
    }
    for (w, h) in [(1u32, 1u32), (2, 1), (640, 480), (65_537, 3)] {
        let ink = rng.words((w * h) as usize);
        let bytes: Vec<u8> = ink.iter().map(|v| *v as u8).collect();
        for c in [TiffCompression::Lzw, TiffCompression::None] {
            let f8 = tiff_gray(w, h, Ink::U8(&bytes), 72, c, u64::MAX).unwrap();
            let f16 = tiff_gray(w, h, Ink::U16(&ink), 72, c, u64::MAX).unwrap();
            assert!(f8.len() as u64 <= worst_size(Format::Tiff(c), w, h, Bits::Eight, 1));
            assert!(f16.len() as u64 <= worst_size(Format::Tiff(c), w, h, Bits::Sixteen, 1));
            let plates = [
                (Ink::U8(&bytes), Equivalent::PROCESS[0]),
                (Ink::U8(&bytes), Equivalent([1, 2, 3, 4])),
            ];
            let comp = tiff_composite(w, h, &plates, 72, c, u64::MAX).unwrap();
            assert!(comp.len() as u64 <= worst_size(Format::Tiff(c), w, h, Bits::Eight, 4));
        }
    }
}

/// A sink with a shared buffer: what is written before the refusal is seen also after the writer
/// dropped the sink (as `DiskFile` in `ifpdf-separate/tests/files.rs`).
///
#[derive(Clone, Default)]
struct SharedFile(std::sync::Arc<std::sync::Mutex<std::io::Cursor<Vec<u8>>>>);

impl std::io::Write for SharedFile {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut *self.0.lock().unwrap(), data)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for SharedFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        std::io::Seek::seek(&mut *self.0.lock().unwrap(), pos)
    }
}

/// More than 2³² − 1 bytes by the worst-case estimate — the file starts as BigTIFF (before —
/// `Error::Size`; how it ends is by its real size): the BigTIFF header is chosen by itself
/// (without `force_big`), the ceiling is a refusal by the fact of the write, without a buffer for
/// the whole plate.
#[test]
fn huge_tiff_is_bigtiff_and_cap_stops_it_without_allocation() {
    let page = |cap: u64| {
        let file = SharedFile::default();
        let spec = FileSpec::new(
            FileContent::Plate(0),
            FileFormat::Tiff(TiffCompression::Lzw),
            file.clone(),
        );
        let plate = PlateSpec {
            bits: Bits::Eight,
            equivalent: None,
        };
        let (err, peak) = peak_of(|| {
            PageWriter::new(50_000, 60_000, 300, vec![plate], vec![spec], 1, cap)
                .and_then(|mut writer| writer.rows(0, 60_000, &[Ink::Empty(Bits::Eight)]))
                .unwrap_err()
        });
        let written = file.0.lock().unwrap().get_ref().clone();
        (err, peak, written)
    };
    // The BigTIFF header is 16 bytes: it fitted the ceiling, the refusal is on the first strip.
    let (err, peak, written) = page(16);
    assert_eq!(err, Error::Cap { cap: 16 });
    assert!(peak < 8 << 20, "allocated {peak} bytes");
    assert_eq!(
        written,
        b"II\x2b\x00\x08\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00"
    );
    // The BigTIFF header does not fit in 15 bytes; the classic one (8 bytes) would fit.
    let (err, _, written) = page(15);
    assert_eq!(err, Error::Cap { cap: 15 });
    assert!(written.is_empty(), "{written:?}");
    // A single-file function — the same refusal.
    let err = tiff_gray(
        50_000,
        60_000,
        Ink::Empty(Bits::Eight),
        300,
        TiffCompression::Lzw,
        16,
    )
    .unwrap_err();
    assert_eq!(err, Error::Cap { cap: 16 });
}

#[test]
fn small_cap_is_cap_error() {
    let mut rng = Rng(3);
    let ink = rng.bytes(200 * 200);
    for c in [TiffCompression::Lzw, TiffCompression::None] {
        let full = tiff_gray(200, 200, Ink::U8(&ink), 72, c, u64::MAX).unwrap();
        let cap = full.len() as u64 - 1;
        assert_eq!(
            tiff_gray(200, 200, Ink::U8(&ink), 72, c, cap).unwrap_err(),
            Error::Cap { cap }
        );
        let exact = tiff_gray(200, 200, Ink::U8(&ink), 72, c, full.len() as u64).unwrap();
        assert_eq!(exact, full, "the ceiling does not change the bytes");
    }
    let full = png_gray(200, 200, Ink::U8(&ink), 72, u64::MAX).unwrap();
    let cap = full.len() as u64 - 1;
    assert_eq!(
        png_gray(200, 200, Ink::U8(&ink), 72, cap).unwrap_err(),
        Error::Cap { cap }
    );
    assert_eq!(
        png_gray(200, 200, Ink::U8(&ink), 72, cap + 1).unwrap(),
        full
    );
}

#[test]
fn usage_errors() {
    let ink = [0u8; 4];
    assert!(matches!(
        tiff_gray(3, 1, Ink::U8(&ink), 72, TiffCompression::Lzw, u64::MAX),
        Err(Error::Usage(_))
    ));
    assert!(matches!(
        tiff_gray(
            0,
            1,
            Ink::Empty(Bits::Eight),
            72,
            TiffCompression::Lzw,
            u64::MAX
        ),
        Err(Error::Usage(_))
    ));
    assert!(matches!(
        tiff_gray(
            1,
            1,
            Ink::Empty(Bits::Eight),
            0,
            TiffCompression::Lzw,
            u64::MAX
        ),
        Err(Error::Usage(_))
    ));
    let words = [0u16; 4];
    assert!(matches!(
        tiff_composite(
            2,
            2,
            &[(Ink::U16(&words), Equivalent::PROCESS[0])],
            72,
            TiffCompression::Lzw,
            u64::MAX
        ),
        Err(Error::Usage(_))
    ));
    assert!(matches!(
        png_gray(2, 3, Ink::U8(&ink), 72, u64::MAX),
        Err(Error::Usage(_))
    ));
}

#[test]
fn libtiff_reads_the_files() {
    use std::path::Path;
    use std::process::Command;
    // The platform — through `cfg!` in the body: the crate has no cfg attributes by platform (A1).
    if !cfg!(target_os = "macos") {
        eprintln!("libtiff Homebrew — macOS only: skipped");
        return;
    }
    let tools = [
        "/opt/homebrew/bin/tiffcp",
        "/opt/homebrew/bin/tiffcmp",
        "/opt/homebrew/bin/tiffinfo",
    ];
    if std::env::var_os("PDFE_GSREF_SKIP").is_some() || tools.iter().any(|t| !Path::new(t).exists())
    {
        eprintln!("no libtiff — skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdfe-plates-libtiff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut rng = Rng(11);
    let cases: Vec<(String, u32, u32, bool)> = vec![
        ("noise8".into(), 4096, 40, false),
        ("small".into(), 7, 3, false),
        ("wide16".into(), 1000, 70, true),
        ("composite".into(), 300, 200, false),
    ];
    for (name, w, h, sixteen) in cases {
        let n = (w * h) as usize;
        let ink8 = rng.bytes(n);
        let ink16 = rng.words(n);
        let make = |c| {
            if name == "composite" {
                let plates = [
                    (Ink::U8(&ink8), Equivalent::PROCESS[1]),
                    (Ink::U8(&ink8[..]), Equivalent([9828, 0, 29484, 100])),
                ];
                tiff_composite(w, h, &plates, 300, c, u64::MAX).unwrap()
            } else if sixteen {
                tiff_gray(w, h, Ink::U16(&ink16), 300, c, u64::MAX).unwrap()
            } else {
                tiff_gray(w, h, Ink::U8(&ink8), 300, c, u64::MAX).unwrap()
            }
        };
        let lzw = dir.join(format!("{name}-lzw.tif"));
        let raw = dir.join(format!("{name}-raw.tif"));
        std::fs::write(&lzw, make(TiffCompression::Lzw)).unwrap();
        std::fs::write(&raw, make(TiffCompression::None)).unwrap();
        let info = Command::new(tools[2]).arg("-D").arg(&lzw).output().unwrap();
        let stderr = String::from_utf8_lossy(&info.stderr);
        assert!(
            info.status.success() && stderr.trim().is_empty(),
            "{name}: tiffinfo: {stderr}"
        );
        let a = dir.join(format!("{name}-a.tif"));
        let b = dir.join(format!("{name}-b.tif"));
        for (src, dst) in [(&lzw, &a), (&raw, &b)] {
            let cp = Command::new(tools[0])
                .args(["-c", "none", "-r", "1"])
                .arg(src)
                .arg(dst)
                .output()
                .unwrap();
            assert!(
                cp.status.success(),
                "{name}: tiffcp: {}",
                String::from_utf8_lossy(&cp.stderr)
            );
        }
        let cmp = Command::new(tools[1]).arg(&a).arg(&b).output().unwrap();
        assert!(
            cmp.status.success() && cmp.stdout.is_empty(),
            "{name}: tiffcmp: {}{}",
            String::from_utf8_lossy(&cmp.stdout),
            String::from_utf8_lossy(&cmp.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- PNG

fn chunks(b: &[u8]) -> Vec<(String, Vec<u8>)> {
    assert_eq!(&b[..8], b"\x89PNG\r\n\x1a\n");
    let mut at = 8;
    let mut out = Vec::new();
    while at < b.len() {
        let n = u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize;
        let kind = String::from_utf8_lossy(&b[at + 4..at + 8]).into_owned();
        out.push((kind, b[at + 8..at + 8 + n].to_vec()));
        at += 12 + n;
    }
    out
}

#[test]
fn png_decodes_to_the_same_samples_and_has_only_plain_chunks() {
    let mut rng = Rng(21);
    for (w, h) in [(1u32, 1u32), (17, 9), (640, 33)] {
        let ink8 = rng.bytes((w * h) as usize);
        let ink16 = rng.words((w * h) as usize);
        for (file, bits) in [
            (png_gray(w, h, Ink::U8(&ink8), 300, u64::MAX).unwrap(), 8u8),
            (png_gray(w, h, Ink::U16(&ink16), 300, u64::MAX).unwrap(), 16),
        ] {
            let decoder = png::Decoder::new(std::io::Cursor::new(&file));
            let mut reader = decoder.read_info().unwrap();
            let mut buf = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut buf).unwrap();
            assert_eq!(info.color_type, png::ColorType::Grayscale);
            assert_eq!(info.bit_depth as u8, bits);
            let want: Vec<u8> = if bits == 8 {
                file_values8(&ink8)
            } else {
                ink16
                    .iter()
                    .flat_map(|v| (65535 - v).to_be_bytes())
                    .collect()
            };
            assert_eq!(&buf[..info.buffer_size()], &want[..], "{w}×{h} {bits}");
            let kinds: Vec<String> = chunks(&file).into_iter().map(|(k, _)| k).collect();
            assert_eq!(kinds.first().map(String::as_str), Some("IHDR"));
            assert_eq!(kinds.last().map(String::as_str), Some("IEND"));
            for kind in &kinds {
                assert!(
                    ["IHDR", "pHYs", "IDAT", "IEND"].contains(&kind.as_str()),
                    "{kind}"
                );
            }
        }
    }
}

#[test]
fn png_phys_follows_ppi() {
    for ppi in [72u32, 300, 2400] {
        let file = png_gray(2, 2, Ink::Empty(Bits::Eight), ppi, u64::MAX).unwrap();
        let phys = chunks(&file)
            .into_iter()
            .find(|(k, _)| k == "pHYs")
            .unwrap()
            .1;
        let x = u32::from_be_bytes([phys[0], phys[1], phys[2], phys[3]]);
        let y = u32::from_be_bytes([phys[4], phys[5], phys[6], phys[7]]);
        assert_eq!(phys[8], 1, "the unit is a metre");
        assert_eq!(x, y);
        assert_eq!(u64::from(x), (u64::from(ppi) * 10_000 + 127) / 254);
        // back to ppi — to within half a pixel per metre
        assert!(
            (f64::from(x) * 0.0254 - f64::from(ppi)).abs() < 0.0254,
            "{ppi}: {x}"
        );
    }
}

#[test]
fn png_noise_and_tiny_fit_the_estimate_and_repeat() {
    let mut rng = Rng(31);
    for (w, h) in [(1u32, 1u32), (3, 1), (2480, 50), (9000, 3)] {
        let ink8 = rng.bytes((w * h) as usize);
        let ink16 = rng.words((w * h) as usize);
        let a = png_gray(w, h, Ink::U8(&ink8), 300, u64::MAX).unwrap();
        let b = png_gray(w, h, Ink::U16(&ink16), 300, u64::MAX).unwrap();
        assert!(
            a.len() as u64 <= worst_size(Format::Png, w, h, Bits::Eight, 1),
            "{w}×{h}"
        );
        assert!(
            b.len() as u64 <= worst_size(Format::Png, w, h, Bits::Sixteen, 1),
            "{w}×{h}"
        );
        assert_eq!(
            a,
            png_gray(w, h, Ink::U8(&ink8), 300, u64::MAX).unwrap(),
            "repeat"
        );
        let white = png_gray(w, h, Ink::Empty(Bits::Eight), 300, u64::MAX).unwrap();
        let zeros = vec![0u8; (w * h) as usize];
        assert_eq!(
            white,
            png_gray(w, h, Ink::U8(&zeros), 300, u64::MAX).unwrap(),
            "empty = zeros"
        );
    }
}

// ---------------------------------------------------------------- composite

#[test]
fn process_plate_lands_on_its_channel_and_full_spot_on_all() {
    let mut rng = Rng(41);
    let w = 300usize;
    let v = rng.bytes(w);
    for (channel, eq) in Equivalent::PROCESS.iter().enumerate() {
        let mut out = vec![0u8; 4 * w];
        composite_row8(&[(&v, *eq)], &mut out);
        for (x, px) in out.chunks(4).enumerate() {
            for (c, &k) in px.iter().enumerate() {
                assert_eq!(k, if c == channel { v[x] } else { 0 });
            }
        }
    }
    let base = rng.bytes(4 * w);
    let process: Vec<Vec<u8>> = (0..4)
        .map(|c| base.iter().skip(c).step_by(4).copied().collect())
        .collect();
    let spot = rng.bytes(w);
    let mut with = vec![0u8; 4 * w];
    let mut without = vec![0u8; 4 * w];
    let mut rows: Vec<(&[u8], Equivalent)> = process
        .iter()
        .zip(Equivalent::PROCESS)
        .map(|(p, e)| (p.as_slice(), e))
        .collect();
    composite_row8(&rows, &mut without);
    rows.push((&spot, Equivalent([FULL; 4])));
    composite_row8(&rows, &mut with);
    for (x, (a, b)) in with.chunks(4).zip(without.chunks(4)).enumerate() {
        for c in 0..4 {
            assert_eq!(
                u16::from(a[c]),
                (u16::from(b[c]) + u16::from(spot[x])).min(255)
            );
        }
    }
}

#[test]
fn tiff_composite_is_composite_row8_by_rows() {
    let mut rng = Rng(51);
    let (w, h) = (123u32, 45u32);
    let n = (w * h) as usize;
    let inks: Vec<Vec<u8>> = (0..6).map(|_| rng.bytes(n)).collect();
    let eqs = [
        Equivalent::PROCESS[0],
        Equivalent::PROCESS[1],
        Equivalent::PROCESS[2],
        Equivalent::PROCESS[3],
        Equivalent([4029, 14938, 25848, 10909]),
        Equivalent([0, 32704, 32760, 0]),
    ];
    let mut plates: Vec<(Ink, Equivalent)> =
        inks.iter().zip(eqs).map(|(i, e)| (Ink::U8(i), e)).collect();
    plates.push((Ink::Empty(Bits::Eight), Equivalent([FULL; 4])));
    for c in [TiffCompression::Lzw, TiffCompression::None] {
        let file = tiff_composite(w, h, &plates, 72, c, u64::MAX).unwrap();
        let t = check_layout(&file, true);
        assert_eq!(t.values(262), [5]);
        assert_eq!(t.values(277), [4]);
        assert_eq!(t.values(258), [8, 8, 8, 8]);
        assert_eq!(t.values(332), [1]);
        let got: Vec<u8> = t
            .strips(&file)
            .iter()
            .flat_map(|s| match c {
                TiffCompression::Lzw => lzw_decode(s),
                TiffCompression::None => s.to_vec(),
            })
            .collect();
        let mut want = Vec::new();
        for y in 0..h as usize {
            let rows: Vec<(&[u8], Equivalent)> = inks
                .iter()
                .zip(eqs)
                .map(|(i, e)| (&i[y * w as usize..(y + 1) * w as usize], e))
                .collect();
            let mut out = vec![0u8; 4 * w as usize];
            composite_row8(&rows, &mut out);
            want.extend(out);
        }
        assert_eq!(got, want, "{c:?}");
    }
}

// ---------------------------------------------------------------- JPEG

fn facade(w: u32, h: u32, ink: &[u8], ppi: u16, quality: u8) -> Vec<u8> {
    let inverted: Vec<u8> = ink.iter().map(|v| 255 - v).collect();
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: w,
            height: h,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &inverted,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality,
            subsampling: ifpdf_jpeg::Subsampling::S420,
            ycc: None,
            ppi: Some(ppi),
        },
    )
    .unwrap()
}

#[test]
fn jpeg_is_the_facade_call_on_the_inverted_plate() {
    let mut rng = Rng(77);
    for (w, h) in [(1u32, 1u32), (7, 9), (300, 41)] {
        let ink = rng.bytes((w * h) as usize);
        for quality in [1u8, 75, 90, 100] {
            for ppi in [72u16, 300, 2400] {
                let ours = jpeg_gray(w, h, Ink::U8(&ink), ppi, quality).unwrap();
                assert_eq!(
                    ours,
                    facade(w, h, &ink, ppi, quality),
                    "{w}×{h} q{quality} {ppi}"
                );
                assert_eq!(ours, jpeg_gray(w, h, Ink::U8(&ink), ppi, quality).unwrap());
            }
        }
    }
}

/// JFIF density (APP0): units and X, Y.
fn jfif_density(b: &[u8]) -> Option<(u8, u16, u16)> {
    let mut at = 2;
    while at + 4 <= b.len() && b[at] == 0xFF {
        let marker = b[at + 1];
        let len = usize::from(u16::from_be_bytes([b[at + 2], b[at + 3]]));
        if marker == 0xE0 && b.get(at + 4..at + 9) == Some(b"JFIF\0".as_slice()) {
            let x = u16::from_be_bytes([b[at + 12], b[at + 13]]);
            let y = u16::from_be_bytes([b[at + 14], b[at + 15]]);
            return Some((b[at + 11], x, y));
        }
        at += 2 + len;
    }
    None
}

/// Markers before the start of the scan.
fn markers(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 2;
    while at + 4 <= b.len() && b[at] == 0xFF {
        let marker = b[at + 1];
        out.push(marker);
        if marker == 0xDA {
            break;
        }
        at += 2 + usize::from(u16::from_be_bytes([b[at + 2], b[at + 3]]));
    }
    out
}

#[test]
fn jpeg_is_gray_baseline_with_density_equal_to_ppi() {
    let mut rng = Rng(5);
    let ink = rng.bytes(33 * 17);
    for ppi in [72u16, 300, 2400] {
        let file = jpeg_gray(33, 17, Ink::U8(&ink), ppi, 90).unwrap();
        assert_eq!(&file[..2], [0xFF, 0xD8]);
        assert_eq!(jfif_density(&file), Some((1, ppi, ppi)), "{ppi}");
        let found = markers(&file);
        assert!(found.contains(&0xC0), "baseline SOF0: {found:x?}");
        assert!(
            !found
                .iter()
                .any(|m| (0xC1..=0xCF).contains(m) && ![0xC4, 0xC8, 0xCC].contains(m))
        );
        let header = ifpdf_jpeg::read_header(&file, &ifpdf_jpeg::Limits::default()).unwrap();
        assert_eq!((header.width, header.height), (33, 17));
        assert_eq!((header.components, header.precision), (1, 8));
        assert!(!header.progressive && !header.arithmetic && !header.lossless);
        assert_eq!(header.color, ifpdf_jpeg::JpegColor::Gray);
    }
}

#[test]
fn jpeg_white_plate_decodes_to_255_and_repeats() {
    for (w, h) in [(1u32, 1u32), (17, 5), (640, 3)] {
        let white = jpeg_gray(w, h, Ink::Empty(Bits::Eight), 300, 90).unwrap();
        let zeros = vec![0u8; (w * h) as usize];
        assert_eq!(white, jpeg_gray(w, h, Ink::U8(&zeros), 300, 90).unwrap());
        assert_eq!(
            white,
            jpeg_gray(w, h, Ink::Empty(Bits::Eight), 300, 90).unwrap()
        );
        let decoded = ifpdf_jpeg::decode(&white, &ifpdf_jpeg::Limits::default(), None).unwrap();
        assert_eq!((decoded.width, decoded.height), (w, h));
        assert!(decoded.data.iter().all(|&v| v == 255), "{w}×{h}");
    }
}

#[test]
fn jpeg_noise_fits_the_estimate() {
    let mut rng = Rng(19);
    for (w, h) in [(1u32, 1u32), (7, 9), (8, 8), (64, 64), (2480, 24), (3, 700)] {
        let n = (w * h) as usize;
        let uniform = rng.bytes(n);
        let binary: Vec<u8> = rng
            .bytes(n)
            .iter()
            .map(|v| if v & 1 == 0 { 0 } else { 255 })
            .collect();
        let worst = worst_size(Format::Jpeg, w, h, Bits::Eight, 1);
        for ink in [&uniform, &binary] {
            let file = jpeg_gray(w, h, Ink::U8(ink), 2400, 100).unwrap();
            assert!(
                file.len() as u64 <= worst,
                "{w}×{h}: {} > {worst}",
                file.len()
            );
        }
    }
}

#[test]
fn jpeg_side_over_limit_is_size_error_without_allocation() {
    for (w, h) in [
        (JPEG_MAX_SIDE + 1, 1),
        (1, JPEG_MAX_SIDE + 1),
        (70_000, 70_000),
    ] {
        let (err, peak) =
            peak_of(|| jpeg_gray(w, h, Ink::Empty(Bits::Eight), 300, 90).unwrap_err());
        assert_eq!(
            err,
            Error::Size {
                what: "JPEG side",
                need: u64::from(w.max(h)),
                limit: u64::from(JPEG_MAX_SIDE),
            }
        );
        assert!(peak < 4096, "allocated {peak} bytes");
    }
    // Exactly the limit — a file.
    let edge = jpeg_gray(JPEG_MAX_SIDE, 1, Ink::Empty(Bits::Eight), 300, 90).unwrap();
    let header = ifpdf_jpeg::read_header(&edge, &ifpdf_jpeg::Limits::default()).unwrap();
    assert_eq!(header.width, JPEG_MAX_SIDE);
}

#[test]
fn jpeg_usage_errors() {
    let usage = |r: Result<Vec<u8>, Error>| matches!(r, Err(Error::Usage(_)));
    let words = [0u16; 4];
    let bytes = [0u8; 4];
    assert!(usage(jpeg_gray(2, 2, Ink::U16(&words), 300, 90)), "16 bit");
    assert!(
        usage(jpeg_gray(2, 2, Ink::Empty(Bits::Sixteen), 300, 90)),
        "empty 16 bit"
    );
    assert!(usage(jpeg_gray(2, 2, Ink::U8(&bytes), 300, 0)), "q 0");
    assert!(usage(jpeg_gray(2, 2, Ink::U8(&bytes), 300, 101)), "q 101");
    assert!(usage(jpeg_gray(2, 2, Ink::U8(&bytes), 0, 90)), "ppi 0");
    assert!(usage(jpeg_gray(2, 3, Ink::U8(&bytes), 300, 90)), "length");
    assert!(usage(jpeg_gray(0, 2, Ink::U8(&[]), 300, 90)), "width 0");
}

// ---------------------------------------------------------------- output memory

/// The output buffer keeps no growth reserve: `output_bytes` counts the length, and memory is the
/// capacity.
#[test]
fn outputs_have_no_spare_capacity() {
    let mut rng = Rng(23);
    let (w, h) = (1000u32, 300u32);
    let noise = rng.bytes((w * h) as usize);
    let other = rng.bytes((w * h) as usize);
    let files = [
        (
            "TIFF LZW noise",
            tiff_gray(w, h, Ink::U8(&noise), 300, TiffCompression::Lzw, u64::MAX).unwrap(),
        ),
        (
            "TIFF without compression",
            tiff_gray(w, h, Ink::U8(&noise), 300, TiffCompression::None, u64::MAX).unwrap(),
        ),
        (
            "TIFF empty",
            tiff_gray(
                w,
                h,
                Ink::Empty(Bits::Eight),
                300,
                TiffCompression::Lzw,
                u64::MAX,
            )
            .unwrap(),
        ),
        (
            "LZW composite",
            tiff_composite(
                w,
                h,
                &[
                    (Ink::U8(&noise), Equivalent::PROCESS[0]),
                    (Ink::U8(&other), Equivalent([FULL, 9000, 0, 100])),
                ],
                300,
                TiffCompression::Lzw,
                u64::MAX,
            )
            .unwrap(),
        ),
        (
            "PNG noise",
            png_gray(w, h, Ink::U8(&noise), 300, u64::MAX).unwrap(),
        ),
        (
            "PNG empty",
            png_gray(w, h, Ink::Empty(Bits::Eight), 300, u64::MAX).unwrap(),
        ),
    ];
    for (what, file) in &files {
        assert_eq!(file.capacity(), file.len(), "{what}");
    }
}

/// A flat TIFF image: tags in ascending order with 34675, samples by kind, the profile is the
/// tag bytes, the strips are pixels as is (LZW — after decompression), `RowsPerStrip` is the
/// crate's rule ⌊65,536 / row bytes⌋ at 3000 × 32 px.
#[test]
fn flat_tiff_image_rgb_and_gray() {
    let (w, h) = (3000u32, 32u32);
    // A profile of odd length — a filler after the value.
    let icc: Vec<u8> = (0..101u32).map(|i| (i * 7 + 3) as u8).collect();
    for (samples, n, photometric, rps) in [
        (TiffSamples::Rgb, 3u32, 2u32, 7u32),
        (TiffSamples::Gray, 1, 1, 21),
    ] {
        let data: Vec<u8> = (0..w * h * n)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        for (compression, code) in [(TiffCompression::None, 1u32), (TiffCompression::Lzw, 5)] {
            let b =
                tiff_image(w, h, samples, &data, 150, compression, Some(&icc), u64::MAX).unwrap();
            let t = parse(&b);
            assert_eq!(t.ifd % 2, 0);
            let tags: Vec<u16> = t.entries.iter().map(|e| e.tag).collect();
            assert_eq!(
                tags,
                [
                    256, 257, 258, 259, 262, 273, 277, 278, 279, 282, 283, 284, 296, 34675
                ],
                "{samples:?}"
            );
            assert_eq!(t.values(256), [w]);
            assert_eq!(t.values(257), [h]);
            assert_eq!(t.values(258), vec![8; n as usize]);
            assert_eq!(t.values(259), [code]);
            assert_eq!(t.values(262), [photometric]);
            assert_eq!(t.values(277), [n]);
            assert_eq!(t.values(278), [rps], "{samples:?}");
            assert_eq!(t.values(282), [150]);
            let profile = t.get(34675);
            assert_eq!((profile.kind, profile.count), (7, icc.len() as u32));
            assert_eq!(profile.data, icc);
            assert_eq!(profile.outside.map(|o| o % 2), Some(0));
            let pixels: Vec<u8> = t
                .strips(&b)
                .into_iter()
                .flat_map(|strip| match compression {
                    TiffCompression::None => strip.to_vec(),
                    TiffCompression::Lzw => lzw_decode(strip),
                })
                .collect();
            assert!(pixels == data, "{samples:?} {compression:?}: pixels");
        }
        // Without a profile — no tag 34675; the sample length is wrong — a refusal.
        let b = tiff_image(
            w,
            h,
            samples,
            &data,
            72,
            TiffCompression::None,
            None,
            u64::MAX,
        )
        .unwrap();
        assert!(parse(&b).entries.iter().all(|e| e.tag != 34675));
        assert!(matches!(
            tiff_image(
                w,
                h,
                samples,
                &data[1..],
                72,
                TiffCompression::None,
                None,
                u64::MAX
            ),
            Err(Error::Usage(_))
        ));
        assert!(matches!(
            tiff_image(w, h, samples, &data, 72, TiffCompression::None, None, 1000),
            Err(Error::Cap { .. })
        ));
    }
}

/// A sink that keeps only the length of the file.
#[derive(Default)]
struct Length {
    at: u64,
    len: u64,
}

impl std::io::Write for Length {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.at += data.len() as u64;
        self.len = self.len.max(self.at);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for Length {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        match pos {
            std::io::SeekFrom::Start(at) => self.at = at,
            _ => return Err(std::io::Error::other("from the start only")),
        }
        Ok(self.at)
    }
}

/// A 1-bit plate is screened and encoded strip by strip into the sink. Neither the encoded file
/// nor the plane is held: 2 MB of noise, which G4 makes longer, takes under 1 MiB, its samples
/// aside.
#[test]
fn onebit_file_is_not_held_in_memory() {
    let (w, h, part) = (4096u32, 4096u32, 64u32);
    // No ink or solid ink: the screen gives the noise itself.
    let samples: Vec<u8> = Rng(0x5346_0002)
        .bytes((w * part) as usize)
        .iter()
        .map(|v| if v & 0x10 == 0 { 0 } else { 255 })
        .collect();
    let screen = Arc::new(Screen::new(300.0, 300.0, ScreenInk::Black).unwrap());
    let plate = PlateSpec {
        bits: Bits::Eight,
        equivalent: None,
    };
    let ((sink, len), peak) = peak_of(|| {
        let format = FileFormat::Bilevel(OneBitCompression::G4);
        let file = FileSpec::new(FileContent::Plate(0), format, Length::default());
        let files = vec![file.with_screen(screen)];
        let mut page = PageWriter::new(w, h, 300, vec![plate], files, 1, u64::MAX).unwrap();
        for y in (0..h).step_by(part as usize) {
            page.rows(y, part, &[Ink::U8(&samples)]).unwrap();
        }
        page.finish().unwrap().pop().unwrap()
    });
    assert_eq!(len, sink.len);
    assert!(len > u64::from(w / 8 * h), "{len}");
    assert!(peak < 1 << 20, "peak {peak} bytes, the file is {len}");
}

/// Of the pages before only two offsets are kept, so 200 pages take no more memory than two, each
/// with a profile of 100 KB.
#[test]
fn joined_pages_are_not_held_in_memory() {
    let icc = vec![5u8; 100_000];
    let ink = vec![200u8; 16 * 16 * 3];
    let page = tiff_image(
        16,
        16,
        TiffSamples::Rgb,
        &ink,
        72,
        TiffCompression::None,
        Some(&icc),
        u64::MAX,
    )
    .unwrap();
    let peak = |pages: u32| {
        let name = format!("ifpdf-plates-pages-{}-{pages}.tif", std::process::id());
        let path = std::env::temp_dir().join(name);
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let (len, peak) = peak_of(|| {
            let mut joined = TiffPages::new(file, pages).unwrap();
            for _ in 0..pages {
                joined.add(&page).unwrap();
            }
            joined.finish().unwrap().metadata().unwrap().len()
        });
        std::fs::remove_file(&path).unwrap();
        assert!(len > u64::from(pages) * 100_000, "{len}");
        peak
    };
    let (two, many) = (peak(2), peak(200));
    assert!(many <= two + (64 << 10), "2 pages {two}, 200 pages {many}");
}
