//! Image bombs through the render with `image_bytes` = `codec_memory` = 256 MiB and a calibration
//! of the work weight of the slope row. `#[ignore]`, release, one at a time:
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --features probes --test image_bombs -- --ignored --test-threads=1
//! ```
//!
//! The heap peak — by a counting allocator per thread (as `ifpdf-image/tests/bombs.rs`): at most K
//! × (`Spent::memory` + `content.memory` + `content.decoded`) + C; for a refusal, `Spent::memory`
//! is what was occupied before it. The C codecs (OpenJPEG, libjpeg) allocate through this allocator
//! within a budget of at most `codec_memory`; where a codec's bytes are outside the render's
//! estimate (the JPX header bombs), the bound adds that budget.

#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{Error, Options, Rendered, Spent, render_measured};

const K: u64 = 3;
const C: u64 = 16 << 20;
const MIB: u64 = 1 << 20;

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
        // SAFETY: the contract of `GlobalAlloc::alloc` is passed to `System` as is.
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

struct Run {
    result: Result<Rendered, Error>,
    spent: Spent,
    content: ifpdf_content::Spent,
    peak: u64,
    elapsed: Duration,
}

fn run(bytes: &[u8], options: &Options) -> Run {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    CURRENT.with(|c| c.set(0));
    PEAK.with(|p| p.set(0));
    TRACK.with(|t| t.set(true));
    let start = Instant::now();
    let (result, spent, content) = render_measured(&doc, &page, options);
    let elapsed = start.elapsed();
    TRACK.with(|t| t.set(false));
    Run {
        result,
        spent,
        content,
        peak: PEAK.with(Cell::get) as u64,
        elapsed,
    }
}

/// The render defaults with `image_bytes` = `codec_memory` = 256 MiB.
fn options(ppi: u32) -> Options {
    let mut o = Options::new(ppi);
    o.limits.image_bytes = 256 * MIB;
    o.limits.codec_memory = 256 * MIB;
    o
}

fn check_peak(name: &str, run: &Run) {
    check_peak_codec(name, run, 0);
}

/// [`check_peak`] with `codec` bytes more: the budget of a C codec that runs outside the render's
/// estimate.
fn check_peak_codec(name: &str, run: &Run, codec: u64) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    // `Spent::memory` is what was occupied on a refusal too (planes, filter, the codec output
    // before the refusal).
    let bound = K * (run.spent.memory + content) + C + codec;
    eprintln!(
        "{name}: {:?}, peak {} KiB, render estimate {} KiB, interpreter {} KiB, bound {} KiB, work {}, decoded {}",
        run.elapsed,
        run.peak >> 10,
        run.spent.memory >> 10,
        content >> 10,
        bound >> 10,
        run.spent.work,
        run.spent.image_work,
    );
    assert!(run.peak <= bound, "{name}: peak {} > {bound}", run.peak);
}

fn limit(name: &str, run: &Run) -> (&'static str, u64, u64) {
    match &run.result {
        Err(Error::Limit { what, need, limit }) => (what, *need, *limit),
        Err(e) => panic!("{name}: expected render.limit, got {e}"),
        Ok(_) => panic!("{name}: expected render.limit, got Ok"),
    }
}

/// A 'not ready' refusal: the task label and the kind text.
fn not_ready(name: &str, run: &Run) -> Vec<(String, String)> {
    match &run.result {
        Err(Error::NotReady(missing)) => missing
            .iter()
            .flat_map(|m| m.kinds.iter().map(|k| (m.task.to_string(), k.clone())))
            .collect(),
        Err(e) => panic!("{name}: expected render.not_ready, got {e}"),
        Ok(_) => panic!("{name}: expected render.not_ready, got Ok"),
    }
}

/// A page `media` with an image 5 0 R: `content` draws `/Im0`.
fn image_page(media: &str, content: &str, dict: &str, data: &[u8]) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = "/XObject << /Im0 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!("/Type /XObject /Subtype /Image {dict}"),
        data,
    ));
    pdf.bytes()
}

/// A zlib stream of `n` zeros: fixed Huffman, literal 0 and copies of 258 bytes at distance 1 (RFC
/// 1951, §3.2.6); adler32 of zeros — (n mod 65521) << 16 | 1.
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
        if len == 258 {
            bits.code(0xC5, 8);
            bits.code(0, 5);
        } else {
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

const PAGE: &str = "0 0 10 10";
const FULL: &str = "q 10 0 0 10 0 0 cm /Im0 Do Q";

/// An XObject 2^31 × 1 without a filter, 10 bytes: E1 'less data', drawn as gs draws it (E1
/// without a codec goes to `drawn`, a `pdf.gs_repair` of the default run), W·H is not
/// allocated; the 'draft' — `Ok`, as gs.
#[test]
#[ignore]
fn short_data_of_huge_width_is_repair() {
    let bytes = image_page(
        PAGE,
        FULL,
        "/Width 2147483648 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[0; 10],
    );
    let r = run(&bytes, &options(72));
    let Ok(rendered) = &r.result else {
        panic!("2^31 × 1: {:?}", r.result.err())
    };
    assert!(
        rendered
            .repairs
            .iter()
            .any(|w| w.code == "pdf.gs_repair" && w.text.contains("data is less than W·H")),
        "{:?}",
        rendered.repairs
    );
    check_peak("2^31 × 1", &r);
    let mut draft = options(72);
    draft.draft = true;
    let r = run(&bytes, &draft);
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    check_peak("2^31 × 1, 'draft'", &r);
}

/// A Flate gray 32,769 × 32,768 at 256 MiB — `Limit image_bytes` before unpacking; at 2 GiB — `Ok`
/// by streaming.
#[test]
#[ignore]
fn flate_gray_over_image_bytes() {
    let (w, h) = (32_769u64, 32_768u64);
    let data = zeros_zlib(w * h);
    let bytes = image_page(
        PAGE,
        FULL,
        &format!(
            "/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode"
        ),
        &data,
    );
    let r = run(&bytes, &options(72));
    assert_eq!(
        limit("32 769 × 32 768", &r),
        ("image_bytes", w * h, 256 * MIB)
    );
    assert!(r.elapsed < Duration::from_millis(100), "{:?}", r.elapsed);
    check_peak("32 769 × 32 768 at 256 MiB", &r);
    let mut o = options(72);
    o.limits.image_bytes = 2 << 30;
    let r = run(&bytes, &o);
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    assert!(r.peak < 100 * MIB, "peak {}", r.peak);
    check_peak("32 769 × 32 768 at 2 GiB", &r);
}

/// A Flate with a PNG predictor 16,000 × 16,000 (tags 0 and zeros) — `Ok` by streaming.
#[test]
#[ignore]
fn png_predictor_streams() {
    let n = 16_000u64;
    let bytes = image_page(
        PAGE,
        FULL,
        &format!(
            "/Width {n} /Height {n} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter \
             /FlateDecode /DecodeParms << /Predictor 15 /Columns {n} >>"
        ),
        &zeros_zlib(n * (n + 1)),
    );
    let r = run(&bytes, &options(72));
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    assert!(r.peak < 100 * MIB, "peak {}", r.peak);
    check_peak("PNG 16 000²", &r);
}

/// The code stream `gray8_raw.j2k` with substituted SIZ fields (T.800, A.5.1).
fn with_siz(width: u32, height: u32, tile: (u32, u32), components: u16) -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-jpx/tests/fixtures/gray8_raw.j2k"
    );
    let base = std::fs::read(path).unwrap();
    assert_eq!(&base[..4], &[0xFF, 0x4F, 0xFF, 0x51]);
    let lsiz = u16::from_be_bytes([base[4], base[5]]) as usize;
    let rest = &base[4 + lsiz..];
    let mut siz = vec![0, 0];
    for v in [width, height, 0, 0, tile.0, tile.1, 0, 0] {
        siz.extend_from_slice(&v.to_be_bytes());
    }
    siz.extend_from_slice(&components.to_be_bytes());
    for _ in 0..components {
        siz.extend_from_slice(&[7, 1, 1]);
    }
    let mut out = vec![0xFF, 0x4F, 0xFF, 0x51];
    out.extend_from_slice(&((siz.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&siz);
    out.extend_from_slice(rest);
    out
}

/// A code stream in JP2 boxes (T.800, Annex I): the signature, `ftyp`, `jp2h` with `ihdr` and
/// `colr` 17, `jp2c` — a raw J2K with `/ColorSpace` is not reproduced by gs (R7+, M4).
fn jp2(codestream: &[u8], width: u32, height: u32, components: u16) -> Vec<u8> {
    let boxed = |kind: &[u8; 4], payload: &[u8]| {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    };
    let mut ihdr = height.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&components.to_be_bytes());
    ihdr.extend_from_slice(&[7, 7, 0, 0]);
    let colr = [1, 0, 0, 0, 0, 0, 17];
    let jp2h = [boxed(b"ihdr", &ihdr), boxed(b"colr", &colr)].concat();
    let mut out = boxed(b"jP  ", &[0x0D, 0x0A, 0x87, 0x0A]);
    out.extend(boxed(b"ftyp", b"jp2 \0\0\0\0jp2 "));
    out.extend(boxed(b"jp2h", &jp2h));
    out.extend(boxed(b"jp2c", codestream));
    out
}

/// JPX: SIZ 2^30 × 2^30; 1 × 1 with 16,384 components; 65,535 tiles — `Limit` before unpacking or G
/// of a broken stream; the image is not drawn.
#[test]
#[ignore]
fn jpx_header_bombs() {
    for (name, data) in [
        (
            "SIZ 2^30²",
            jp2(
                &with_siz(1 << 30, 1 << 30, (1 << 30, 1 << 30), 1),
                1 << 30,
                1 << 30,
                1,
            ),
        ),
        (
            "16 384 components",
            jp2(&with_siz(1, 1, (1, 1), 16_384), 1, 1, 16_384),
        ),
        (
            "65 535 tiles",
            jp2(&with_siz(65_535, 1, (1, 1), 1), 65_535, 1, 1),
        ),
    ] {
        let bytes = image_page(
            PAGE,
            FULL,
            "/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode",
            &data,
        );
        let r = run(&bytes, &options(72));
        eprintln!(
            "{name}: {}",
            r.result
                .as_ref()
                .err()
                .map_or("Ok".into(), |e| e.to_string())
        );
        match &r.result {
            Err(Error::Limit { what, .. }) => {
                assert!(
                    ["image_bytes", "codec_memory"].contains(what),
                    "{name}: {what}"
                );
            }
            Err(Error::NotReady(_)) => {
                let kinds = not_ready(name, &r);
                assert!(
                    kinds.iter().any(|(task, _)| task == "gs-repair"),
                    "{name}: {kinds:?}"
                );
            }
            other => panic!("{name}: {other:?}"),
        }
        assert!(
            r.elapsed < Duration::from_secs(1),
            "{name}: {:?}",
            r.elapsed
        );
        // OpenJPEG's counted bytes are outside the estimate on these refusals, bounded by its
        // budget, at most `codec_memory`.
        check_peak_codec(name, &r, 256 * MIB);
    }
}

/// A JPEG of headers only: DQT of ones, SOF `sof` with a gray component, DHT, SOS of the first DC
/// scan of a progressive one, EOI (as `ifpdf-image/tests/bombs.rs`).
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

/// A 65,500 × 65,500 progressive JPEG — `Limit image_bytes` of the facade (a 16 × 16 dictionary).
#[test]
#[ignore]
fn dct_progressive_is_facade_limit() {
    let bytes = image_page(
        PAGE,
        FULL,
        "/Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode",
        &bare_jpeg(0xC2, 65_500, 65_500),
    );
    let r = run(&bytes, &options(72));
    assert_eq!(
        limit("JPEG 65 500²", &r),
        ("image_bytes", 65_500 * 65_500, 256 * MIB)
    );
    assert!(r.elapsed < Duration::from_millis(100), "{:?}", r.elapsed);
    check_peak("JPEG 65 500²", &r);
}

/// JBIG2: a page of 2^32 − 1 on both sides — R7+ by inspecting the segments, nothing decoded; an
/// R7+ kind of an allowed shape: the image left out with its `render.unmodelled` note, the page
/// drawn.
#[test]
#[ignore]
fn jbig2_huge_page_is_r7_plus() {
    let mut info = u32::MAX.to_be_bytes().to_vec();
    info.extend_from_slice(&u32::MAX.to_be_bytes());
    info.extend_from_slice(&[0; 11]);
    let mut data = 0u32.to_be_bytes().to_vec();
    data.extend_from_slice(&[48, 0, 1]);
    data.extend_from_slice(&(info.len() as u32).to_be_bytes());
    data.extend_from_slice(&info);
    let bytes = image_page(
        PAGE,
        "0 0 0 1 k q 10 0 0 10 0 0 cm /Im0 Do Q",
        "/Width 8 /Height 1 /ImageMask true /Filter /JBIG2Decode",
        &data,
    );
    let r = run(&bytes, &options(72));
    match &r.result {
        Ok(rendered) => assert!(
            rendered
                .warnings
                .iter()
                .any(|w| w.code == "render.unmodelled" && w.text.contains("65 535")),
            "{:?}",
            rendered.warnings
        ),
        Err(e) => panic!("JBIG2 2^32 − 1: expected the image left out, got {e}"),
    }
    check_peak("JBIG2 2^32 − 1", &r);
}

fn jbig2_segment(number: u32, kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = number.to_be_bytes().to_vec();
    out.extend_from_slice(&[kind, 0, 1]);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// A JBIG2 stream: an n × n page and a generic n × n region — the region body of the `ifpdf-image`
/// fixture with TPGDON and a substituted size: the decoder reads the stream to the end by ones and
/// returns the whole page.
fn jbig2_generic(n: u32) -> Vec<u8> {
    let mut info = n.to_be_bytes().to_vec();
    info.extend_from_slice(&n.to_be_bytes());
    info.extend_from_slice(&[0; 11]);
    let mut data = jbig2_segment(0, 48, &info);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-image/tests/fixtures/generic_template0_custom_at_tpgdon.jb2"
    );
    let fixture = std::fs::read(path).unwrap();
    let field = |at: usize| u32::from_be_bytes(fixture[at..at + 4].try_into().unwrap()) as usize;
    let at = 11 + field(7);
    let mut body = fixture[at + 11..at + 11 + field(at + 7)].to_vec();
    body[..4].copy_from_slice(&n.to_be_bytes());
    body[4..8].copy_from_slice(&n.to_be_bytes());
    data.extend_from_slice(&jbig2_segment(1, 38, &body));
    data
}

/// The codec output is in `Spent::memory` and under `memory` before the rows: JBIG2 4096² (2 MiB)
/// and a JPX 8192 × 4096 gray (32 MiB) — `Limit memory` at `memory` 1 MiB and 16 MiB, at the
/// defaults — `Ok` with a peak under the estimate.
///
#[test]
#[ignore]
fn codec_output_counts_in_memory() {
    let jbig2 = image_page(
        PAGE,
        "0 0 0 1 k q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 4096 /Height 4096 /ImageMask true /Filter /JBIG2Decode",
        &jbig2_generic(4096),
    );
    let jpx = image_page(
        PAGE,
        "q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 8192 /Height 4096 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode",
        include_bytes!("fixtures/jpx_gray8_8192x4096.jp2"),
    );
    for (name, bytes, output, small) in [
        ("JBIG2 4096²", &jbig2, 4096 * 512, MIB),
        ("JPX 8192 × 4096", &jpx, 8192 * 4096, 16 * MIB),
    ] {
        let mut o = options(72);
        o.limits.memory = small;
        let r = run(bytes, &o);
        let (what, need, _) = limit(name, &r);
        assert_eq!(what, "memory", "{name}");
        assert!(need >= output, "{name}: {need}");
        assert!(
            r.peak < output,
            "{name}: the output is allocated, peak {}",
            r.peak
        );
        check_peak(name, &r);
        let r = run(bytes, &options(72));
        assert!(r.result.is_ok(), "{name}: {:?}", r.result.err());
        assert!(r.spent.memory >= output, "{name}: {}", r.spent.memory);
        check_peak(name, &r);
    }
}

/// The input row of the `/Interpolate` filter. Indexed with a DeviceN base of 32 colourants, W =
/// 2^20 in 1,000 pixels in full: an input of 64 MiB on top of the weights of 32 MiB at `memory` 64
/// MiB — `Limit memory` before the row allocation. Gray 1 bit, W = 2^24 in 1,000 pixels, 10
/// visible: the row is only the samples of the weights of the visible columns, `Ok` with a peak
/// below `memory` 16 MiB (the whole row would be 32 MiB).
#[test]
#[ignore]
fn interpolate_input_row_counts_in_memory() {
    let names: String = (0..32).map(|i| format!("/S{i} ")).collect();
    let pops = "pop ".repeat(28);
    let domain = "0 1 ".repeat(32);
    let w = 1u32 << 20;
    let mut pdf = Pdf::new("0 0 1000 10", "q 1000 0 0 10 0 0 cm /Im0 Do Q");
    pdf.resources = "/XObject << /Im0 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height 1 /BitsPerComponent 8 \
             /Interpolate true /ColorSpace [/Indexed [/DeviceN [{names}] /DeviceCMYK 6 0 R] 0 \
             <{}>]",
            "40".repeat(32)
        ),
        &vec![0u8; w as usize],
    ));
    pdf.objects.push(stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
        format!("{{ {pops}}}").as_bytes(),
    ));
    let mut o = options(72);
    o.limits.memory = 64 * MIB;
    let r = run(&pdf.bytes(), &o);
    let (what, need, _) = limit("Indexed DeviceN-32", &r);
    assert_eq!(what, "memory");
    let row = u64::from(w) * 32 * 2;
    assert!(need > row, "{need}");
    assert!(r.peak < row, "the row is allocated: peak {}", r.peak);
    check_peak("Indexed DeviceN-32", &r);

    let w = 1u32 << 24;
    let bytes = image_page(
        PAGE,
        "q 1000 0 0 10 0 0 cm /Im0 Do Q",
        &format!(
            "/Width {w} /Height 1 /BitsPerComponent 1 /ColorSpace /DeviceGray /Interpolate true"
        ),
        &vec![0x55u8; (w / 8) as usize],
    );
    let mut o = options(72);
    o.limits.memory = 16 * MIB;
    let r = run(&bytes, &o);
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    assert!(r.spent.memory <= 16 * MIB, "{}", r.spent.memory);
    assert!(r.peak < 16 * MIB, "peak {}", r.peak);
    check_peak("1 bit W = 2^24", &r);
}

/// The work of the codecs and of the mask enlargement. JBIG2 4096² (page and region) and CCITT G4
/// 4096² white rows charge `image_work` with pixels, not output bytes, before unpacking: a limit
/// one unit below the total — `Limit image_work` without unpacking. JBIG2: the refusal takes under
/// 1/10 of the full run's time. CCITT, whose whole decode costs a few page set-ups, by memory
/// instead of time: the full run holds the codec output, w·h/8 bytes (1 bit per pixel), the
/// refused run's heap peak stays below it. A mask enlargement 64² at s = 5 — 16·w·h in `work`
/// before the rows. Printed — ns per unit for JBIG2, CCITT and Flate (calibration).
///
#[test]
#[ignore]
fn codec_work_is_pixels() {
    let n = 4096u64;
    let jbig2 = image_page(
        PAGE,
        "0 0 0 1 k q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 4096 /Height 4096 /ImageMask true /Filter /JBIG2Decode",
        &jbig2_generic(4096),
    );
    let ccitt = image_page(
        PAGE,
        "0 0 0 1 k q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 4096 /Height 4096 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 \
         /Columns 4096 /Rows 4096 >>",
        &[0xFF; 512],
    );
    let flate = image_page(
        PAGE,
        "q 1 0 0 1 4 4 cm /Im0 Do Q",
        "/Width 8192 /Height 4096 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
        &zeros_zlib(8192 * 4096),
    );
    // The guard of 'no unpacking' on refusal: `true` — the time, `false` — the codec output
    // (`n*n/8`, the CCITT size). Flate: printed only, no refused run (`pixels == 0`).
    for (name, bytes, pixels, timed) in [
        ("JBIG2 4096²", &jbig2, 2 * n * n, true),
        ("CCITT 4096²", &ccitt, n * n, false),
        ("Flate 8192 × 4096", &flate, 0, false),
    ] {
        let ok = run(bytes, &options(72));
        assert!(ok.result.is_ok(), "{name}: {:?}", ok.result.err());
        assert!(
            ok.spent.image_work >= pixels,
            "{name}: {}",
            ok.spent.image_work
        );
        eprintln!(
            "{name}: {:?}, {:.2} ns per image_work unit",
            ok.elapsed,
            ok.elapsed.as_nanos() as f64 / ok.spent.image_work as f64
        );
        if pixels == 0 {
            continue;
        }
        let mut o = options(72);
        o.limits.image_work = ok.spent.image_work - 1;
        let r = run(bytes, &o);
        assert_eq!(limit(name, &r).0, "image_work");
        if timed {
            assert!(r.elapsed * 10 < ok.elapsed, "{name}: {:?}", r.elapsed);
        } else {
            let output = n * n / 8;
            assert!(
                r.peak < output && output <= ok.peak,
                "{name}: refused peak {}, output {output}, full peak {}",
                r.peak,
                ok.peak
            );
        }
        check_peak(name, &r);
    }
    let bytes = image_page(
        "0 0 330 330",
        "0 0 0 1 k q 320 0 0 320 0 0 cm /Im0 Do Q",
        "/Width 64 /Height 64 /ImageMask true /Interpolate true",
        &[0x5A; 8 * 64],
    );
    let ok = run(&bytes, &options(72));
    assert!(ok.result.is_ok(), "{:?}", ok.result.err());
    assert!(ok.spent.work >= 16 * 64 * 64, "{}", ok.spent.work);
    let mut o = options(72);
    o.limits.work = 16 * 64 * 64 - 1;
    let r = run(&bytes, &o);
    assert_eq!(limit("увеличение маски 64²", &r).0, "work");
    assert_eq!(
        r.spent.image_work, 0,
        "the rows are read before the refusal"
    );
}

/// Descent of the bands (case A8): N repeats of one JPX on a sheet are decompressed N times — there
/// is no cache of the decompressed ones, `image_work` grows N times. Printed — the time at N = 1
/// and 4.
#[test]
#[ignore]
fn jpx_repeats_decode_each_time() {
    let mut works = Vec::new();
    for reps in [1u64, 4] {
        let content = "q 1 0 0 1 4 4 cm /Im0 Do Q ".repeat(reps as usize);
        let bytes = image_page(
            PAGE,
            &content,
            "/Width 8192 /Height 4096 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter \
             /JPXDecode",
            include_bytes!("fixtures/jpx_gray8_8192x4096.jp2"),
        );
        let r = run(&bytes, &options(72));
        assert!(r.result.is_ok(), "{reps}: {:?}", r.result.err());
        eprintln!("JPX 8192 × 4096 × {reps}: {:?}", r.elapsed);
        works.push((reps, r.spent.image_work));
    }
    assert_eq!(works[1].1, works[0].1 * works[1].0, "{works:?}");
}

/// Clip by a comb: an image 1,600 × 1,000 at 1:1 under combs of 4, 100, 400 and 800 bands of the
/// same area — a row segment is found by search. The image time is net of the same sheet with a 1
/// pt image (parsing and clip): for 800 bands at most 2 × that of 100 (by scanning the bands of
/// the row it grows with their number). Gray by nearest neighbour (`span`) and an `ImageMask` with
/// `/Interpolate` at s = 1.6 (`inside`). Printed — the time.
#[test]
#[ignore]
fn comb_clip_is_searched() {
    let comb = |bands: u32| -> String {
        let step = 1600 / bands;
        (0..bands)
            .map(|i| format!("{} 0 {} 1000 re ", i * step, step / 2))
            .collect::<String>()
            + "W n "
    };
    let mut rng = Lcg(0x5117_0035);
    let gray: Vec<u8> = (0..1600 * 1000).map(|_| rng.below(256) as u8).collect();
    let mask: Vec<u8> = (0..125 * 625).map(|_| rng.below(256) as u8).collect();
    for (name, dict, data, pre) in [
        (
            "gray 1 600 × 1 000",
            "/Width 1600 /Height 1000 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &gray,
            "",
        ),
        (
            "ImageMask 1 000 × 625, /Interpolate",
            "/Width 1000 /Height 625 /ImageMask true /Interpolate true",
            &mask,
            "0 0 0 1 k ",
        ),
    ] {
        let mut times = Vec::new();
        for bands in [4, 100, 400, 800] {
            let time = |cm: &str| {
                let content = format!("{pre}{}q {cm} cm /Im0 Do Q", comb(bands));
                let r = run(
                    &image_page("0 0 1600 1000", &content, dict, data),
                    &options(72),
                );
                assert!(r.result.is_ok(), "{name}: {:?}", r.result.err());
                r.elapsed
            };
            let (full, base) = (time("1600 0 0 1000 0 0"), time("1 0 0 1 0 0"));
            eprintln!("{name}, {bands} bands: {full:?}, without the image {base:?}");
            times.push(full.saturating_sub(base));
        }
        assert!(times[3] < times[1] * 2, "{name}: {times:?}");
    }
}

/// CCITT `/Columns` 2^31 — `Limit codec_memory`; predictor `/Columns` 2^31 — `Limit` before
/// allocation.
#[test]
#[ignore]
fn ccitt_and_predictor_columns_are_limits() {
    let bytes = image_page(
        PAGE,
        "0 0 0 1 k q 10 0 0 10 0 0 cm /Im0 Do Q",
        "/Width 8 /Height 1 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 \
         /Columns 2147483648 >>",
        &[0; 4],
    );
    let r = run(&bytes, &options(72));
    assert_eq!(limit("CCITT 2^31", &r).0, "codec_memory");
    check_peak("CCITT 2^31", &r);
    let bytes = image_page(
        PAGE,
        FULL,
        "/Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode \
         /DecodeParms << /Predictor 15 /Columns 2147483648 >>",
        &zeros_zlib(16),
    );
    let r = run(&bytes, &options(72));
    limit("predictor 2^31", &r);
    check_peak("predictor 2^31", &r);
}

/// An `ImageMask` 2^14 × 2^14, `/Interpolate`, s = 2.5 — `Limit` before the ×16 enlargement (4w ×
/// 4h = 2^32 mask samples).
#[test]
#[ignore]
fn huge_interpolated_stencil_is_limit_before_upscale() {
    let n = 1u64 << 14;
    let bytes = image_page(
        "0 0 100 100",
        "0 0 0 1 k q 40960 0 0 40960 0 0 cm /Im0 Do Q",
        &format!("/Width {n} /Height {n} /ImageMask true /Interpolate true /Filter /FlateDecode"),
        &zeros_zlib(n * n / 8),
    );
    let r = run(&bytes, &options(72));
    let (what, need, _) = limit("ImageMask 2^14²", &r);
    eprintln!("ImageMask 2^14², /Interpolate: {what}, need {need}");
    assert!(r.elapsed < Duration::from_millis(100), "{:?}", r.elapsed);
    check_peak("ImageMask 2^14²", &r);
}

/// A 1 × 1 image, `Do` × 10^6 — the render memory is the same as for one `Do`; `Ok` or the
/// operators' `Limit`.
#[test]
#[ignore]
fn million_draws_keep_memory() {
    let draw = |n: usize| {
        let content = "q 10 0 0 10 0 0 cm /Im0 Do Q ".repeat(n);
        let bytes = image_page(
            PAGE,
            &content,
            "/Width 1 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8",
            &[10, 20, 30, 40],
        );
        run(&bytes, &options(72))
    };
    let one = draw(1);
    assert!(one.result.is_ok(), "{:?}", one.result.err());
    let r = draw(1_000_000);
    match &r.result {
        Ok(_) => {}
        Err(Error::Limit { what, .. }) => eprintln!("10^6 Do: Limit {what}"),
        Err(e) => panic!("{e}"),
    }
    assert_eq!(r.spent.memory, one.spent.memory);
    check_peak("1 × 1, Do × 10^6", &r);
}

/// A 16,000 × 16,000 Flate gray at 1 pt — `Ok` or `Limit image_work`; the time — in the report.
#[test]
#[ignore]
fn big_image_on_one_point() {
    let n = 16_000u64;
    let bytes = image_page(
        PAGE,
        "q 1 0 0 1 4 4 cm /Im0 Do Q",
        &format!(
            "/Width {n} /Height {n} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode"
        ),
        &zeros_zlib(n * n),
    );
    let r = run(&bytes, &options(72));
    match &r.result {
        Ok(_) => {}
        Err(Error::Limit { what, .. }) => assert_eq!(*what, "image_work"),
        Err(e) => panic!("{e}"),
    }
    check_peak("16 000² on 1 pt", &r);
}

/// 1 × 1 over the whole A0 page at 600 ppi, `Do` × 10^4 — `Limit pixels`.
#[test]
#[ignore]
fn full_page_draws_hit_pixel_limit() {
    let content = "q 2383.94 0 0 3370.39 0 0 cm /Im0 Do Q ".repeat(10_000);
    let bytes = image_page(
        "0 0 2383.94 3370.39",
        &content,
        "/Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[128],
    );
    let r = run(&bytes, &options(600));
    assert_eq!(limit("A0 × 10^4", &r).0, "pixels");
    check_peak("A0 × 10^4", &r);
}

/// The `cm` matrix: a rotation by `deg` and a scale `s` about (tx, ty).
fn rot(deg: f64, sx: f64, sy: f64, tx: f64, ty: f64) -> String {
    let (s, c) = deg.to_radians().sin_cos();
    format!(
        "{:.6} {:.6} {:.6} {:.6} {tx} {ty}",
        c * sx,
        s * sx,
        -s * sy,
        c * sy
    )
}

/// Time per unit of page work, ns: a slanted `ImageMask` row against fills with curves (heavy
/// synthetic — fills). The weight of a unit at the slope is chosen so that the `work` limit = 2^34
/// means the same time for both.
fn ns_per_unit(r: &Run) -> f64 {
    r.elapsed.as_nanos() as f64 / r.spent.work.max(1) as f64
}

fn skew_run(width: u64) -> Run {
    let bytes = image_page(
        "0 0 10 10",
        &format!("0 0 0 1 k q {} cm /Im0 Do Q", rot(30.0, 1.0, 1.0, 4.0, 4.0)),
        &format!("/Width {width} /Height 1 /ImageMask true /Filter /FlateDecode"),
        &zeros_zlib(width.div_ceil(8)),
    );
    run(&bytes, &options(72))
}

fn fills_run() -> Run {
    // 2,000 circles of 4 curves of radius 150 pt on A4 at 600 ppi.
    let mut content = String::from("0 0 0 1 k ");
    for i in 0..2_000 {
        let (x, y, r) = (
            100.0 + f64::from((i * 37) % 400),
            100.0 + f64::from((i * 53) % 640),
            150.0,
        );
        let k = 0.5523 * r;
        content.push_str(&format!(
            "{} {y} m {} {} {} {} {x} {} c {} {} {} {} {} {y} c {} {} {} {} {x} {} c {} {} {} {} {} {y} c f ",
            x + r,
            x + r, y + k, x + k, y + r, y + r,
            x - k, y + r, x - r, y + k, x - r,
            x - r, y - k, x - k, y - r, y - r,
            x + k, y - r, x + r, y - k, x + r,
        ));
    }
    run(&page_of("0 0 595 842", &content), &options(600))
}

fn page_of(media: &str, content: &str) -> Vec<u8> {
    Pdf::new(media, content).bytes()
}

/// Fills with almost no pixels: 200 zigzags of 4,000 vertices on 10 × 10 pt at 72 ppi — work (edges
/// and row records) without painting, as for a slope outside the page.
fn zigzag_run() -> Run {
    let mut content = String::from("0 0 0 1 k ");
    for i in 0..200 {
        let y0 = 1.0 + f64::from(i % 8);
        content.push_str(&format!("0.5 {y0} m "));
        for v in 0..4_000 {
            let x = 0.5 + 9.0 * f64::from(v) / 4_000.0;
            let y = y0 + if v % 2 == 0 { 0.6 } else { 0.0 };
            content.push_str(&format!("{x:.4} {y} l "));
        }
        content.push_str("h f ");
    }
    run(&page_of("0 0 10 10", &content), &options(72))
}

/// Calibration of the work weight at the slope: ns per unit of the slanted `ImageMask` row
/// (samples smaller than a pixel — work with almost no pixels) against fills with almost no pixels
/// (zigzags) and heavy fills with curves. A weight of 1 is right if the slope costs no more than
/// four times the fills without pixels. The numbers go in the report.
///
#[test]
#[ignore]
fn skew_work_weight_matches_fills() {
    let skew = skew_run(20_000_000);
    assert!(skew.result.is_ok(), "{:?}", skew.result.err());
    let light = zigzag_run();
    assert!(light.result.is_ok(), "{:?}", light.result.err());
    let heavy = fills_run();
    assert!(heavy.result.is_ok(), "{:?}", heavy.result.err());
    let (s, l, h) = (ns_per_unit(&skew), ns_per_unit(&light), ns_per_unit(&heavy));
    let full = |ns: f64| ns * (1u64 << 34) as f64 / 1e9;
    eprintln!(
        "slope: {:?}, work {}, {s:.2} ns/unit (2^34 — {:.0} s); zigzags: {:?}, work {}, {l:.2} ns/unit ({:.0} s); curves A4 600 ppi: {:?}, work {}, {h:.2} ns/unit ({:.0} s)",
        skew.elapsed,
        skew.spent.work,
        full(s),
        light.elapsed,
        light.spent.work,
        full(l),
        heavy.elapsed,
        heavy.spent.work,
        full(h),
    );
    assert!(
        s <= 4.0 * l,
        "slope {s:.2} ns/unit > 4 × fills without pixels {l:.2}"
    );
}

/// A JBIG2 page 1 × 1.
fn jbig2_page_1x1() -> Vec<u8> {
    let mut info = 1u32.to_be_bytes().to_vec();
    info.extend_from_slice(&1u32.to_be_bytes());
    info.extend_from_slice(&[0; 11]);
    jbig2_segment(0, 48, &info)
}

/// A pattern dictionary (16, T.88 7.4.4) of `patterns` patterns `w` × `h`, arithmetic, its data a
/// few bytes (the decoder reads past them by ones).
fn jbig2_patterns(number: u32, patterns: u32, w: u8, h: u8) -> Vec<u8> {
    let mut body = vec![0, w, h];
    body.extend_from_slice(&(patterns - 1).to_be_bytes());
    body.extend_from_slice(&[0; 4]);
    jbig2_segment(number, 16, &body)
}

/// An immediate halftone region (22, T.88 7.4.5) 1 × 1 of a grid `side` × `side` with the vector
/// (1, 0), referring to the pattern dictionary 1, its data a few bytes.
fn jbig2_halftone(side: u32) -> Vec<u8> {
    let mut body = 1u32.to_be_bytes().to_vec();
    body.extend_from_slice(&1u32.to_be_bytes());
    body.extend_from_slice(&[0; 9]);
    body.push(0);
    for v in [side, side, 0, 0] {
        body.extend_from_slice(&v.to_be_bytes());
    }
    body.extend_from_slice(&256u16.to_be_bytes());
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(&[0; 4]);
    let mut out = 2u32.to_be_bytes().to_vec();
    out.extend_from_slice(&[22, 1 << 5, 1, 1]);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

fn jbig2_1x1(data: &[u8]) -> Vec<u8> {
    image_page(
        PAGE,
        "0 0 0 1 k q 10 0 0 10 0 0 cm /Im0 Do Q",
        "/Width 1 /Height 1 /ImageMask true /Filter /JBIG2Decode",
        data,
    )
}

/// A kind refused again fails both: `render.not_ready` is neither.
///
///
///
///
#[test]
#[ignore]
fn jbig2_pattern_and_halftone_bombs() {
    let tall = |first: u32| -> Vec<u8> {
        (first..first + 4)
            .flat_map(|number| jbig2_segment(number, 16, &[0, 1, 255, 0, 0, 0xff, 0xfe]))
            .collect()
    };
    let over = [
        (
            "4 × 65 535 patterns 1 × 255",
            [jbig2_page_1x1(), tall(1)].concat(),
        ),
        (
            "halftone grid 65 535²",
            [
                jbig2_page_1x1(),
                jbig2_patterns(1, 1, 1, 1),
                jbig2_halftone(65_535),
            ]
            .concat(),
        ),
        // A halftone region of 7 bytes, which `hayro-jbig2` skips, before dictionaries without
        // data: 120 bytes in all.
        (
            "4 × 65 535 patterns 1 × 255 after a short halftone",
            [jbig2_page_1x1(), jbig2_segment(1, 22, &[0; 7]), tall(2)].concat(),
        ),
    ];
    for (name, data) in over {
        let r = run(&jbig2_1x1(&data), &options(72));
        let (what, need, allowed) = limit(name, &r);
        eprintln!("{name}: limit {what}, need {need}, allowed {allowed}");
        assert_eq!(what, "codec_memory", "{name}");
        check_peak(name, &r);
    }
    let under = [
        (
            "patterns 16 384 × 1 × 32",
            [jbig2_page_1x1(), jbig2_patterns(1, 16_384, 1, 32)].concat(),
        ),
        (
            "halftone grid 2048²",
            [
                jbig2_page_1x1(),
                jbig2_patterns(1, 1, 1, 1),
                jbig2_halftone(2048),
            ]
            .concat(),
        ),
    ];
    for (name, data) in under {
        let r = run(&jbig2_1x1(&data), &options(72));
        assert!(r.result.is_ok(), "{name}: {:?}", r.result.as_ref().err());
        check_peak(name, &r);
    }
}

/// T6. The rows a codec decodes in full are memory of the page also where the image is read whole
/// to take its `/Matte` back: with room for the planes of the de-matte (4 bytes of opacity and 2 of
/// a sample a pixel) and half of those rows, the refusal is that of the rows, by its need, not a
/// later one of the painting. The two codecs are the one that reads no room of its own (CCITT) and
/// the one left out by name (DCT).
#[test]
fn the_rows_of_a_matted_image_count_in_memory() {
    let side = 1024usize;
    let page = |filter: &str, bits: usize, data: &[u8]| {
        let mut pdf = Pdf::new(PAGE, "q 10 0 0 10 4 4 cm /Im0 Do Q");
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {side} /Height {side} /BitsPerComponent \
                 {bits} /SMask 6 0 R /ColorSpace [/Separation /SpotA /DeviceCMYK << /FunctionType \
                 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] {filter}"
            ),
            data,
        ));
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {side} /Height {side} /BitsPerComponent 1 \
                 /ColorSpace /DeviceGray /Matte [0]"
            ),
            &vec![0xAA; side * side / 8],
        ));
        pdf.bytes()
    };
    let empty = run(&Pdf::new(PAGE, "").bytes(), &options(72)).spent.memory;
    let ccitt = "/Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 1024 /Rows 1024 >>";
    let jpeg = bare_jpeg(0xC0, 1024, 1024);
    for (name, bits, filter, data) in [
        ("DCT", 8, "/Filter /DCTDecode", jpeg.as_slice()),
        ("CCITT", 1, ccitt, &[0xFF; 128]),
    ] {
        let rows = (side * side * bits / 8) as u64;
        let planes = empty + (6 * side * side) as u64;
        let mut o = options(72);
        o.limits.memory = planes + rows / 2;
        let (what, need, _) = limit(name, &run(&page(filter, bits, data), &o));
        assert_eq!(what, "memory", "{name}");
        // The codec's own tables beside its rows are under 64 KiB.
        let over = need.saturating_sub(planes);
        assert!(
            (rows..rows + (64 << 10)).contains(&over),
            "{name}: {over}, rows {rows}"
        );
    }
}
