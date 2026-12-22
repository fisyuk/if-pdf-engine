//! A5 of the S1-17 brief (the `ifpdf-image` part): bombs at `image_bytes` = `codec_memory` = 256
//! MiB. `#[ignore]`, release: `cargo test --release -p ifpdf-image --test bombs -- --ignored`. The
//! heap peak — by a counting allocator per thread: the tests run in parallel, `ifpdf-image` starts
//! no threads of its own.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use ifpdf_image::{Error, Limits};

/// Counts the allocations of only the thread where counting is on (`peak_of`): allocations of other
/// threads — of other tests and of libtest itself — do not enter the peak (as in
/// `ifpdf-plates/tests/rules.rs`; queue line S1-16 2026-11-29).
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

// SAFETY: all calls are passed to `System` unchanged; the counters are the thread's own, without
// allocations (`const` thread_local).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: AllocLayout) -> *mut u8 {
        // SAFETY: the `GlobalAlloc::alloc` contract is passed to `System` as is.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: AllocLayout) {
        // SAFETY: the block was allocated by this same allocator with the same `layout`.
        unsafe { System.dealloc(pointer, layout) };
        shrink(layout.size());
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// This thread's allocation peak during `f`, bytes.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    CURRENT.with(|c| c.set(0));
    PEAK.with(|p| p.set(0));
    TRACK.with(|t| t.set(true));
    let value = f();
    TRACK.with(|t| t.set(false));
    (value, PEAK.with(Cell::get))
}

/// A thread's peak — only its allocations: its own 1 MiB enters the peak, while 1 MiB of another
/// thread inside the measurement window does not.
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

const MIB: u64 = 1 << 20;

fn limits(image_bytes: u64) -> Limits {
    Limits {
        image_bytes,
        codec_memory: 256 * MIB,
    }
}

/// A zlib stream of `n` zeros: fixed Huffman, the literal 0 and copies of 258 bytes at distance 1
/// (RFC 1951, §3.2.6); the adler32 sum of zeros — (n mod 65521) << 16 | 1.
fn zeros_zlib(n: u64) -> Vec<u8> {
    struct Bits(Vec<u8>, u64, u32);
    impl Bits {
        fn put(&mut self, value: u64, len: u32) {
            self.1 |= value << self.2;
            self.2 += len;
            while self.2 >= 8 {
                self.0.push(self.1 as u8);
                self.1 >>= 8;
                self.2 -= 8;
            }
        }
        fn code(&mut self, code: u32, len: u32) {
            let reversed = code.reverse_bits() >> (32 - len);
            self.put(u64::from(reversed), len);
        }
    }
    let mut bits = Bits(vec![0x78, 0x01], 0, 0);
    bits.put(1, 1);
    bits.put(1, 2);
    bits.code(0x30, 8);
    let mut left = n - 1;
    while left > 0 {
        let len = left.min(258);
        if len < 3 {
            for _ in 0..len {
                bits.code(0x30, 8);
            }
        } else if len == 258 {
            bits.code(0xC5, 8);
            bits.code(0, 5);
        } else {
            // Lengths 3…257 by one zero literal per byte: simpler and still small.
            for _ in 0..len {
                bits.code(0x30, 8);
            }
        }
        left -= len;
    }
    bits.code(0, 7);
    if bits.2 > 0 {
        bits.put(0, 8 - bits.2);
    }
    let mut out = bits.0;
    out.extend_from_slice(&((((n % 65521) as u32) << 16) | 1).to_be_bytes());
    out
}

#[test]
#[ignore]
fn flate_gray_over_image_bytes_is_limit_before_decode() {
    let (error, used) = peak_of(|| {
        xobject_with(
            b"/Width 32769 /Height 32768 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
            &zeros_zlib(32_769 * 32_768),
            &[],
            &limits(256 * MIB),
        )
        .err()
        .unwrap()
    });
    assert!(
        matches!(
            error,
            Error::Limit {
                what: "image_bytes",
                ..
            }
        ),
        "{error}"
    );
    assert!(used < 64 << 20, "peak {used}");
}

/// XObject rows without storing: the number of rows and the heap peak of opening and rows.
fn count_rows(dict: &[u8], data: &[u8], limits: &Limits) -> (u32, usize) {
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(
            11,
            stream(
                &[b"/Type /XObject /Subtype /Image ".as_slice(), dict].concat(),
                data,
            ),
        )],
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    peak_of(|| {
        let mut work = ifpdf_model::filter::Work::new(usize::MAX);
        let mut opened = ifpdf_image::open(&doc, &image, None, limits, &mut work).unwrap();
        let mut count = 0u32;
        let notes = opened
            .rows(&mut work, |_, _| {
                count += 1;
                ifpdf_content::Flow::Continue
            })
            .unwrap();
        assert!(notes.repairs.is_empty(), "{notes:?}");
        count
    })
}

#[test]
#[ignore]
fn flate_gray_streams_at_two_gib() {
    let data = zeros_zlib(32_769 * 32_768);
    let (count, used) = count_rows(
        b"/Width 32769 /Height 32768 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
        &data,
        &limits(2048 * MIB),
    );
    assert_eq!(count, 32_768);
    assert!(used < 100 << 20, "peak {used}");
}

#[test]
#[ignore]
fn png_predictor_streams() {
    // Rows of 16 000 bytes with tag 0: the stream is all zeros.
    let data = zeros_zlib(16_001 * 16_000);
    let (count, used) = count_rows(
        b"/Width 16000 /Height 16000 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms <</Predictor 15 /Columns 16000>>",
        &data,
        &limits(1024 * MIB),
    );
    assert_eq!(count, 16_000);
    assert!(used < 100 << 20, "peak {used}");
}

/// Data of 10 bytes for an unfiltered row of 2^31 bytes: no row, the E1 note, the row is not
/// allocated. E1 without a codec is drawn as gs draws it, in `drawn` (brief S1-96 P2, decision R).
#[test]
#[ignore]
fn short_data_of_huge_width_is_repair() {
    let (got, used) = peak_of(|| {
        xobject_with(
            b"/Width 2147483648 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &[0; 10],
            &[],
            &limits(256 * MIB),
        )
    });
    let got = got.unwrap();
    assert!(
        got.rows.is_empty()
            && got
                .notes
                .drawn
                .iter()
                .any(|note| note.text.contains("data is less than W·H")),
        "{:?}",
        got.notes
    );
    assert!(used < 16 << 20, "peak {used}");
}

#[test]
#[ignore]
fn ccitt_and_predictor_columns_are_limits() {
    let error = xobject_with(
        b"/Width 8 /Height 1 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms <</K -1 /Columns 2147483648>>",
        &[0; 4],
        &[],
        &limits(256 * MIB),
    )
    .err()
    .unwrap();
    assert!(
        matches!(
            error,
            Error::Limit {
                what: "codec_memory",
                ..
            }
        ),
        "{error}"
    );
    let (error, used) = peak_of(|| {
        xobject_with(
            b"/Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms <</Predictor 15 /Columns 2147483648>>",
            &zlib(&[0; 16]),
            &[],
            &limits(256 * MIB),
        )
    });
    let error = error.err().unwrap();
    assert!(matches!(error, Error::Limit { .. }), "{error}");
    assert!(used < 16 << 20, "peak {used}");
}

/// JBIG2: a page of 2^32 − 1 on the sides, a region of 2^31 — R7+ by the segment scan.
#[test]
#[ignore]
fn jbig2_huge_sides_are_r7_plus() {
    let segment = |number: u32, kind: u8, data: &[u8]| {
        let mut out = number.to_be_bytes().to_vec();
        out.extend_from_slice(&[kind, 0, 1]);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
        out
    };
    let page = |w: u32, h: u32| {
        let mut info = w.to_be_bytes().to_vec();
        info.extend_from_slice(&h.to_be_bytes());
        info.extend_from_slice(&[0; 8]);
        info.extend_from_slice(&[0, 0, 0]);
        segment(0, 48, &info)
    };
    let mut region = 0x8000_0000u32.to_be_bytes().to_vec();
    region.extend_from_slice(&1u32.to_be_bytes());
    region.extend_from_slice(&[0; 9]);
    region.push(0x01);
    for data in [
        page(u32::MAX, u32::MAX),
        [page(32, 8), segment(1, 39, &region)].concat(),
    ] {
        let error = xobject(
            b"/Width 8 /Height 1 /ImageMask true /Filter /JBIG2Decode",
            &data,
        )
        .err()
        .unwrap();
        assert!(
            matches!(&error, Error::NotReady(t) if t.contains("65 535")),
            "{error}"
        );
    }
}

/// An embedded JBIG2 segment with short fields: number, kind, page 1, data.
fn jbig2_segment(number: u32, kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = number.to_be_bytes().to_vec();
    out.extend_from_slice(&[kind, 0, 1]);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// Page information w × h (T.88 §7.4.8): resolutions 0, flags 0, no stripes.
fn jbig2_page(number: u32, w: u32, h: u32) -> Vec<u8> {
    let mut info = w.to_be_bytes().to_vec();
    info.extend_from_slice(&h.to_be_bytes());
    info.extend_from_slice(&[0; 11]);
    jbig2_segment(number, 48, &info)
}

/// A generic region with TPGDON from the `hayro-jbig2/tests` fixture (segment 1) with sides 65 535
/// × 65 535: ~170 bytes of input, a 512 MiB raster in `hayro-jbig2`.
fn jbig2_huge_tpgdon_region() -> Vec<u8> {
    jbig2_tpgdon_region(65_535, 65_535)
}

/// A generic region with TPGDON from the `hayro-jbig2/tests` fixture (segment 1) with sides w × h.
fn jbig2_tpgdon_region(w: u32, h: u32) -> Vec<u8> {
    let data = std::fs::read(fixtures().join("generic_template0_custom_at_tpgdon.jb2")).unwrap();
    let page_len = u32::from_be_bytes(data[7..11].try_into().unwrap()) as usize;
    let at = 11 + page_len;
    assert_eq!(
        data[at + 4] & 0x3f,
        39,
        "the second segment is an immediate lossless generic region"
    );
    let len = u32::from_be_bytes(data[at + 7..at + 11].try_into().unwrap()) as usize;
    let mut body = data[at + 11..at + 11 + len].to_vec();
    body[..4].copy_from_slice(&w.to_be_bytes());
    body[4..8].copy_from_slice(&h.to_be_bytes());
    body
}

/// A refusal of opening and rows of an XObject with the dictionary `dict`, the data `data` and the
/// objects `objects` at limits `limits` and the page's `image_work` remainder `work`: the error,
/// the heap peak and the time. The file is built outside the measurement.
fn refusal(
    dict: &[u8],
    data: &[u8],
    mut objects: Vec<(u32, Vec<u8>)>,
    limits: &Limits,
    work: usize,
) -> (Option<Error>, usize, std::time::Duration) {
    objects.push((
        11,
        stream(
            &[b"/Type /XObject /Subtype /Image ".as_slice(), dict].concat(),
            data,
        ),
    ));
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &objects,
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    // The time is thread CPU time (brief S1-152): the open and the rows run on the calling
    // thread, and the wall clock also measures the load of the machine.
    let (time, (error, used)) = cpu_time::spent(|| {
        peak_of(|| {
            let mut work = ifpdf_model::filter::Work::new(work);
            let mut opened = match ifpdf_image::open(&doc, &image, None, limits, &mut work) {
                Ok(opened) => opened,
                Err(error) => return Some(error),
            };
            opened
                .rows(&mut work, |_, _| ifpdf_content::Flow::Continue)
                .err()
        })
    });
    (error, used, time)
}

/// A refusal of a JBIG2 `/ImageMask` XObject 1 × 1 with the data `data` and `/JBIG2Globals`
/// `globals` at `image_bytes` 256 MiB.
fn jbig2_refusal(
    data: &[u8],
    globals: Option<&[u8]>,
    codec_memory: u64,
) -> (Option<Error>, usize, std::time::Duration) {
    let mut dict = b"/Width 1 /Height 1 /ImageMask true /Filter /JBIG2Decode".to_vec();
    let mut objects = Vec::new();
    if let Some(globals) = globals {
        dict.extend_from_slice(b" /DecodeParms <</JBIG2Globals 12 0 R>>");
        objects.push((12, stream(b"", globals)));
    }
    let limits = Limits {
        image_bytes: 256 * MIB,
        codec_memory,
    };
    refusal(&dict, data, objects, &limits, usize::MAX)
}

/// JBIG2 bypassing `codec_memory` (diff review of part 1, item 3): `hayro-jbig2` allocates the
/// region raster by its sides and takes the page with the smallest segment number. Both bombs are
/// R7+ by the segment scan, before `hayro-jbig2`. The peak and the time go to stderr. The texts
/// are English since S1-79 (part P3–P9: user-visible messages in English).
#[test]
#[ignore]
fn jbig2_region_and_page_bombs_are_r7_plus() {
    let region = jbig2_huge_tpgdon_region();
    let cases = [
        // Page 1 × 1 and region 65 535²: refused by the sum of region areas since a region larger
        // than the page is drawn clipped, as gs draws it (brief S1-280-P3i, I4).
        (
            "sum of region areas",
            [jbig2_page(0, 1, 1), jbig2_segment(1, 39, &region)].concat(),
        ),
        // Two pages: no. 5 1 × 1 first, no. 2 65 535² second; region 65 535².
        (
            "more than one",
            [
                jbig2_page(5, 1, 1),
                jbig2_page(2, 65_535, 65_535),
                jbig2_segment(6, 39, &region),
            ]
            .concat(),
        ),
    ];
    for (expected, data) in cases {
        let start = std::time::Instant::now();
        let (result, used) = peak_of(|| {
            xobject_with(
                b"/Width 1 /Height 1 /ImageMask true /Filter /JBIG2Decode",
                &data,
                &[],
                &limits(256 * MIB),
            )
            .err()
        });
        let elapsed = start.elapsed();
        eprintln!(
            "JBIG2 '{expected}': input {} B, peak {used} B, {elapsed:?}",
            data.len()
        );
        assert!(
            matches!(&result, Some(Error::NotReady(t)) if t.contains(expected)),
            "{result:?}"
        );
        assert!(used < 16 << 20, "peak {used}");
    }
}

/// A `hayro-jbig2` raster is u32 words, 4·⌈w/32⌉ bytes per row (re-review of the part 1 fixes,
/// finding 2): 256 intermediate regions 1 × 65 535 on a page of 4096² (the sum of areas 16 776 960
/// is less than the page area, the area rule does not act) at `codec_memory` 64 MiB — by ⌈w/8⌉ the
/// estimate is 23 117 760 B within the limit, by words — 73 448 640 B, a refusal before
/// decompression.
#[test]
#[ignore]
fn jbig2_word_rasters_are_codec_memory() {
    let region = jbig2_tpgdon_region(1, 65_535);
    let mut data = jbig2_page(0, 4096, 4096);
    for number in 1..=256 {
        data.extend_from_slice(&jbig2_segment(number, 36, &region));
    }
    let (error, used, elapsed) = jbig2_refusal(&data, None, 64 * MIB);
    eprintln!(
        "JBIG2 256 × 1 × 65,535 on 4096²: input {} B, peak {used} B, {elapsed:?}",
        data.len()
    );
    assert!(
        matches!(
            error,
            Some(Error::Limit {
                what: "codec_memory",
                ..
            })
        ),
        "{error:?}"
    );
    assert!(used < 16 << 20, "peak {used}");
}

/// JBIG2 time by the number of regions (re-review of the part 1 fixes, finding 1; k = 4 — the
/// coordinator's decision): a page of 4096² and 40 immediate regions of 4096² with TPGDON (~180
/// bytes each; without the rule — `Ok` in seconds) — R7+ by the segment scan, before `hayro-jbig2`.
#[test]
#[ignore]
fn jbig2_many_regions_are_r7_plus() {
    let region = jbig2_tpgdon_region(4096, 4096);
    let mut data = jbig2_page(0, 4096, 4096);
    for number in 1..=40 {
        data.extend_from_slice(&jbig2_segment(number, 38, &region));
    }
    let (error, used, elapsed) = jbig2_refusal(&data, None, 256 * MIB);
    eprintln!(
        "JBIG2 40 regions 4096²: input {} B, peak {used} B, {elapsed:?}",
        data.len()
    );
    assert!(
        matches!(&error, Some(Error::NotReady(t)) if t.contains("sum of region areas")),
        "{error:?}"
    );
    assert!(used < 16 << 20, "peak {used}");
}

/// The memory of `hayro-jbig2` segment headers — 192 bytes per segment and 4 per reference
/// (re-review of the part 1 fixes, finding 3; measurement — `measurements.md`, M5): a page 1 × 1
/// and 4·10⁶ empty segments of kind 52 in the data or in `/JBIG2Globals`, a segment with 2^26
/// references — at `codec_memory` 256 MiB a refusal before decompression, the peak is a copy of the
/// input.
#[test]
#[ignore]
fn jbig2_segment_headers_are_codec_memory() {
    let page = jbig2_page(0, 1, 1);
    let mut profiles = Vec::with_capacity(44_000_000);
    for number in 1..=4_000_000 {
        profiles.extend_from_slice(&jbig2_segment(number, 52, &[]));
    }
    // Segment 256 of kind 52 with a long reference-count field (T.88 §7.2.4): 2^26 references to
    // segment 0 of a byte each, retain bits — ⌈(2^26 + 1)/8⌉ bytes.
    let count = 1usize << 26;
    let mut refs = page.clone();
    refs.extend_from_slice(&256u32.to_be_bytes());
    refs.push(52);
    refs.extend_from_slice(&(0xE000_0000u32 | count as u32).to_be_bytes());
    refs.resize(refs.len() + (count + 1).div_ceil(8) + count, 0);
    refs.push(1);
    refs.extend_from_slice(&0u32.to_be_bytes());
    let cases = [
        (
            "segments in the data",
            [page.clone(), profiles.clone()].concat(),
            None,
        ),
        (
            "сегменты в /JBIG2Globals",
            page.clone(),
            Some(profiles.as_slice()),
        ),
        ("ссылки", refs, None),
    ];
    for (name, data, globals) in cases {
        let input = data.len() + globals.map_or(0, <[u8]>::len);
        let (error, used, elapsed) = jbig2_refusal(&data, globals, 256 * MIB);
        eprintln!("JBIG2 '{name}': input {input} B, peak {used} B, {elapsed:?}");
        assert!(
            matches!(
                error,
                Some(Error::Limit {
                    what: "codec_memory",
                    ..
                })
            ),
            "{name}: {error:?}"
        );
        assert!(used < input + (16 << 20), "{name}: peak {used}");
    }
}

/// The codec input is decompressed within the page's `image_work` remainder (re-review of the part
/// 1 fixes, finding 4): Flate of 256 MiB of zeros before DCT (the input is read in rows), JBIG2 and
/// JPX (the input and `/JBIG2Globals` are read at opening) with a page remainder of 1 MiB — `Limit
/// image_work` without decompression up to `image_bytes`.
#[test]
#[ignore]
fn codec_input_stops_at_page_work() {
    let zeros = zeros_zlib(256 * MIB);
    let limits = limits(256 * MIB);
    let globals = || vec![(12, stream(b"/Filter /FlateDecode", &zeros))];
    /// A case: the name, the dictionary, other objects, the data.
    type Case<'a> = (&'a str, &'a [u8], Vec<(u32, Vec<u8>)>, &'a [u8]);
    let cases: [Case; 4] = [
        (
            "DCT",
            b"/Width 16 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/FlateDecode /DCTDecode]",
            Vec::new(),
            &zeros,
        ),
        (
            "JBIG2",
            b"/Width 1 /Height 1 /ImageMask true /Filter [/FlateDecode /JBIG2Decode]",
            Vec::new(),
            &zeros,
        ),
        (
            "/JBIG2Globals",
            b"/Width 1 /Height 1 /ImageMask true /Filter /JBIG2Decode /DecodeParms <</JBIG2Globals 12 0 R>>",
            globals(),
            &jbig2_page(0, 1, 1),
        ),
        (
            "JPX",
            b"/Width 1 /Height 1 /Filter [/FlateDecode /JPXDecode]",
            Vec::new(),
            &zeros,
        ),
    ];
    for (name, dict, objects, data) in cases {
        let (error, used, elapsed) = refusal(dict, data, objects, &limits, 1 << 20);
        eprintln!("{name}: peak {used} B, {elapsed:?}");
        assert!(
            matches!(
                error,
                Some(Error::Limit {
                    what: "image_work",
                    ..
                })
            ),
            "{name}: {error:?}"
        );
        assert!(used < 16 << 20, "{name}: peak {used}");
    }
}

/// A JPEG of headers only (as `bare` in the `ifpdf-jpeg` tests): DQT of ones, SOF `sof` with a gray
/// 1×1 component, DHT, the SOS of the first DC scan for a progressive one, EOI.
fn bare_jpeg(sof: u8, width: u16, height: u16) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00];
    j.extend_from_slice(&[1u8; 64]);
    j.extend_from_slice(&[0xFF, sof, 0x00, 11, 8]);
    j.extend_from_slice(&height.to_be_bytes());
    j.extend_from_slice(&width.to_be_bytes());
    j.extend_from_slice(&[1, 1, 0x11, 0x00]);
    for class in [0x00u8, 0x10] {
        j.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, class, 1]);
        j.extend_from_slice(&[0u8; 15]);
        j.push(0);
    }
    j.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00]);
    j.extend_from_slice(if sof == 0xC2 { &[0, 0, 0] } else { &[0, 63, 0] });
    j.extend_from_slice(&[0xFF, 0xD9]);
    j
}

/// A5: a progressive JPEG 65 500 × 65 500 — `Limit` `image_bytes` before decompression: with a
/// dictionary of the same size — by the dictionary (W·H of compressed data), with a 16 × 16
/// dictionary — at the facade (the output 65 500² B by the JPEG header, `need` is by it). At
/// `image_bytes` of 2 GiB a progressive 20 000² runs into libjpeg's coefficient buffer (800 MB) —
/// `codec_memory`. libjpeg's memory bypasses the counting allocator: RSS — by `/usr/bin/time -l`.
#[test]
#[ignore]
fn dct_progressive_bombs_are_facade_limits() {
    let dict = |w: u16, h: u16| {
        format!(
            "/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode"
        )
    };
    let jpeg = bare_jpeg(0xC2, 65_500, 65_500);
    for (side, dict) in [(65_500, dict(65_500, 65_500)), (16, dict(16, 16))] {
        let (error, used, elapsed) = refusal(
            dict.as_bytes(),
            &jpeg,
            Vec::new(),
            &limits(256 * MIB),
            usize::MAX,
        );
        eprintln!("65,500², dictionary {side}²: {error:?}, peak {used} B, {elapsed:?}");
        assert_eq!(
            error,
            Some(Error::Limit {
                what: "image_bytes",
                need: 65_500 * 65_500,
                limit: 256 * MIB,
            }),
            "dictionary {side}²"
        );
        assert!(used < 1 << 20, "peak {used}");
    }

    let jpeg = bare_jpeg(0xC2, 20_000, 20_000);
    let (error, used, elapsed) = refusal(
        dict(16, 16).as_bytes(),
        &jpeg,
        Vec::new(),
        &limits(2 << 30),
        usize::MAX,
    );
    eprintln!("20,000²: {error:?}, peak {used} B, {elapsed:?}");
    // `need` is libjpeg's coefficient buffer (diff review of steps 4–5, item 8): 2 500 × 2 500
    // blocks of 64 coefficients of 2 bytes (`jdcoefct.c`, `jinit_d_coef_controller`).
    assert_eq!(
        error,
        Some(Error::Limit {
            what: "codec_memory",
            need: (20_000 / 8) * (20_000 / 8) * 64 * 2,
            limit: 256 * MIB,
        })
    );
    assert!(used < 1 << 20, "peak {used}");
}

/// A5 (diff review of steps 4–5, item 2): a progressive gray 23 000², 499 empty DC scans, 5 KB of
/// input, default limits and `image_work` 2^35 (R13). Each libjpeg scan passes through the whole
/// coefficient buffer: without the charge before decompression — `Ok` in 12.8 s and RSS 1.59 GB
/// (the reviewer's measurement). The charge of output × scans — `Limit image_work` before
/// decompression.
#[test]
#[ignore]
fn dct_many_scans_are_image_work() {
    let side = 23_000u16;
    let mut jpeg = bare_jpeg(0xC2, side, side);
    jpeg.truncate(jpeg.len() - 2 - 10);
    for _ in 0..499 {
        jpeg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 0, 0]);
    }
    jpeg.extend_from_slice(&[0xFF, 0xD9]);
    let dict = format!(
        "/Width {side} /Height {side} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode"
    );
    let page = 1usize << 35;
    // The least of `cpu_time::ROUNDS` samples (brief S1-152).
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (error, used, time) =
            refusal(dict.as_bytes(), &jpeg, Vec::new(), &Limits::default(), page);
        last = Some((error, used));
        time
    });
    let (error, used) = last.expect("cpu_time::least takes at least one sample");
    eprintln!("23,000², 499 scans: {error:?}, peak {used} B, {elapsed:?}");
    let output = u64::from(side) * u64::from(side);
    assert_eq!(
        error,
        Some(Error::Limit {
            what: "image_work",
            need: output * 499,
            limit: (page - jpeg.len()) as u64,
        })
    );
    assert!(elapsed.as_secs_f64() < 0.1, "{elapsed:?}");
    assert!(used < 1 << 20, "peak {used}");
}
