//! Decoded page parts kept between renders: a render through a [`KeptDocument`] gives the result
//! of a fresh render of the same options, and the store serves what it holds.
//!

mod common;
#[path = "../../ifpdf-image/tests/jbig2_enc/mod.rs"]
mod jbig2_enc;

use std::sync::{Arc, Barrier, mpsc};
use std::time::{Duration, Instant};

use common::{ISOCOATED, PSO, Pdf, stream};
use ifpdf_content::{PaintName, PaintNames, Pos, Span, StreamRef};
use ifpdf_cos::ObjId;
use ifpdf_host::Cancel;
use ifpdf_model::{Bytes, Document, Limits, Repair};
use ifpdf_render::{
    AnnotationChoice, IccCmyk, KeptDocument, Options, Profiles, Samples, Window, render,
    render_measured, render_rows_measured,
};

type Outcome = Result<ifpdf_render::Rendered, ifpdf_render::Error>;

fn open(bytes: Vec<u8>) -> Arc<Document> {
    Arc::new(Document::open(Bytes::from(bytes), &Limits::default()).expect("the file opens"))
}

/// The whole outcome as text: plates, warnings, repairs, counters, or the error with its numbers.
fn view(outcome: &Outcome) -> String {
    format!("{outcome:?}")
}

fn with(options: &Options, kept: &KeptDocument) -> Options {
    let mut options = options.clone();
    options.kept = Some(kept.clone());
    options
}

/// The kept render of `options` equals the fresh one.
fn same(doc: &Arc<Document>, kept: &KeptDocument, options: &Options) -> Outcome {
    let page = doc.page(1).unwrap().unwrap();
    let fresh = render(doc, &page, options);
    let served = render(doc, &page, &with(options, kept));
    assert_eq!(view(&served), view(&fresh), "kept ≠ fresh");
    served
}

/// A page reduced by the greatest tint and then a window of it, on one store, each as without a
/// store and with one record of the image for both. Catches a filtered draw that goes past the
/// record, so that every window unpacks the image again.
#[test]
fn an_image_by_the_greatest_tint_is_read_once() {
    let parms = "/Width 60 /Height 60 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter \
                 /FlateDecode";
    let doc = one_image_page(parms, &zlib(&samples(3600, 3)));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let mut options = Options::new(72);
    options.image_filter = ifpdf_render::ImageFilter::Greatest;
    same(&doc, &kept, &options).expect("renders");
    options.window = Some(Window {
        x: 5,
        y: 6,
        width: 20,
        height: 11,
    });
    same(&doc, &kept, &options).expect("renders");
    assert_eq!(kept.stats().image_misses, 1, "{:?}", kept.stats());
}

/// A zlib stream of stored blocks.
fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = data.chunks(65_535).collect();
    for (k, chunk) in chunks.iter().enumerate() {
        out.push(u8::from(k + 1 == chunks.len()));
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

fn samples(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(37) ^ seed).collect()
}

/// K1's page: an `ICCBased` image and an `ICCBased` fill of one embedded CMYK profile (PSO: the
/// default output profile is ISO coated, and a source equal to it takes no link).
fn icc_page() -> Arc<Document> {
    profile_page(PSO, 4)
}

/// An `ICCBased` image and an `ICCBased` fill of the embedded profile `profile` of `n` components.
fn profile_page(profile: &[u8], n: usize) -> Arc<Document> {
    let fill = ["0.2", "0.4", "0.6", "0.1"][..n].join(" ");
    let mut pdf = Pdf::new(
        "0 0 72 72",
        &format!("/P cs {fill} scn 0 0 36 36 re f q 36 0 0 36 36 36 cm /Im Do Q"),
    );
    pdf.resources = "/ColorSpace << /P [/ICCBased 5 0 R] >> /XObject << /Im 6 0 R >>".into();
    pdf.objects = vec![
        stream(&format!("/N {n}"), profile),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace [/ICCBased 5 0 R] \
             /BitsPerComponent 8",
            &samples(16 * n, 3),
        ),
    ];
    open(pdf.bytes())
}

/// An RGB profile other than the default one (`ifpdf-color`'s group fixture, CC0): K2's source.
const WIDE: &[u8] = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");

#[test]
fn links_reused_across_resolutions() {
    let doc = icc_page();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    for (k, ppi) in [72, 150, 72].into_iter().enumerate() {
        same(&doc, &kept, &Options::new(ppi)).expect("renders");
        if k > 0 {
            assert!(kept.stats().hits > 0, "{ppi} ppi: {:?}", kept.stats());
        }
    }
}

/// A cold store's misses by kind. One render of K1's page looks up its image record, its page
/// record and its colour links; one [`KeptDocument::entry`] lookup of a fresh key follows. Each
/// kind counts its own lookups, and the kinds sum to `misses`.
#[test]
fn misses_by_kind() {
    let doc = icc_page();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, &with(&Options::new(72), &kept)).expect("renders");
    kept.entry(("one entry", 1u8), || Ok::<_, ()>(((), 0)))
        .expect("built");
    let s = kept.stats();
    assert_eq!(
        (s.image_misses, s.page_misses, s.entry_misses, s.link_misses),
        (1, 1, 1, 1),
        "{s:?}"
    );
    assert_eq!(
        s.image_misses + s.page_misses + s.link_misses + s.entry_misses,
        s.misses,
        "{s:?}"
    );
}

/// K2. The source is RGB: with the two full CMYK profiles of the fixtures (ISO coated, PSO; the
/// CGATS one has no output direction) a CMYK source has only one output other than itself.
#[test]
fn link_key_holds_colour_options() {
    let doc = profile_page(WIDE, 3);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let other = Profiles::new(
        Arc::from(common::GREY),
        Arc::from(common::SRGB),
        Arc::from(ISOCOATED),
        Arc::from(PSO),
    );
    let mut keys = ifpdf_color::Overrides::default();
    keys.kinds[ifpdf_color::Kind::Image.index()].output = Some(Arc::from(PSO));
    let base = Options::new(72);
    let mut by_profiles = base.clone();
    by_profiles.profiles = other;
    let mut by_kind = base.clone();
    by_kind.keys.color = Some(Arc::new(keys));
    let configs = [base, by_profiles, by_kind];
    for round in 0..2 {
        for options in &configs {
            same(&doc, &kept, options).expect("renders");
        }
        assert!(round == 0 || kept.stats().hits > 0);
    }
}

/// An opaque page and a composed one of one document under a proof profile build different links
/// under the same options (S → R → output, and S → R): through one store, in either order, each
/// page is as in a fresh render. Both fill in an `ICCBased` space with a profile outside the set,
/// the only links the store holds, and in a Separation over it: the equivalent of its plate goes S
/// → output on both pages, on the composed one by a set of its own.
#[test]
fn a_composed_page_under_a_proof_shares_no_link_with_an_opaque_one() {
    let content = "/P cs 0.2 0.4 0.6 scn 0 0 36 36 re f /S cs 1 scn 0 36 18 18 re f \
                   /G gs 0 0.5 0 0 k 18 18 36 36 re f";
    let spaces = "/ColorSpace << /P [/ICCBased 5 0 R] /S [/Separation /Spot [/ICCBased 5 0 R] \
                  << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.2 0.4 0.6] /N 1 >>] >>";
    let mut pdf = Pdf::new("0 0 72 72", content);
    pdf.resources = format!("{spaces} /ExtGState << /G << /ca 0.5 >> >>");
    // Room for the second page in `/Kids`, so that no offset moves.
    pdf.pages = " ".repeat(6);
    pdf.objects = vec![
        stream("/N 3", ifpdf_color::builtin_romm_rgb_profile()),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << {spaces} \
             /ExtGState << /G << >> >> >> /Contents 4 0 R >>"
        )
        .into_bytes(),
    ];
    let mut bytes = pdf.bytes();
    let (one, two) = (
        b"/Kids [3 0 R] /Count 1      ",
        b"/Kids [3 0 R 6 0 R] /Count 2",
    );
    let at = (bytes.windows(one.len()))
        .position(|w| w == one)
        .expect("the page tree");
    bytes[at..at + two.len()].copy_from_slice(two);
    let doc = open(bytes);

    let mut keys = ifpdf_color::Overrides::default();
    keys.proof = Some(Arc::from(PSO));
    let mut options = Options::new(72);
    options.keys.color = Some(Arc::new(keys));
    for order in [[1, 2], [2, 1]] {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        for number in order {
            let page = doc.page(number).unwrap().unwrap();
            let fresh = render(&doc, &page, &options);
            fresh.as_ref().expect("renders");
            let served = render(&doc, &page, &with(&options, &kept));
            assert_eq!(view(&served), view(&fresh), "{order:?}: page {number}");
        }
        assert!(kept.stats().link_misses > 0, "{:?}", kept.stats());
    }
}

/// The SOF size of a JPEG: (width, height).
fn jpeg_size(data: &[u8]) -> (u32, u32) {
    let at = data
        .windows(2)
        .position(|w| w[0] == 0xFF && matches!(w[1], 0xC0..=0xC2))
        .expect("a SOF marker");
    let h = u32::from(u16::from_be_bytes([data[at + 5], data[at + 6]]));
    let w = u32::from(u16::from_be_bytes([data[at + 7], data[at + 8]]));
    (w, h)
}

/// K3's page: a Flate image XObject `A` over the whole page, a DCT image `B` and a second Flate
/// image XObject `C` over the whole page, drawn after `A`. Each Flate image has 256 KiB of rows,
/// large beside the plates: in a render in passes the peak is `C`'s decode while `A`'s pass record
/// is held, so a pass record that a store hit leaves unfilled lowers `Rendered::spent.memory`
/// (one large image alone holds its record's reservation during its own draw either way).
///
fn image_page() -> Arc<Document> {
    let jpeg = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/dct_rgb_restart_444.jpg"
    ))
    .unwrap();
    let (w, h) = jpeg_size(&jpeg);
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "q 72 0 0 72 0 0 cm /A Do Q q 72 0 0 36 0 36 cm /B Do Q q 72 0 0 72 0 0 cm /C Do Q",
    );
    pdf.resources = "/XObject << /A 5 0 R /B 6 0 R /C 7 0 R >>".into();
    let flate = |seed| {
        stream(
            "/Type /XObject /Subtype /Image /Width 256 /Height 256 /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8 /Filter /FlateDecode",
            &zlib(&samples(256 * 256 * 4, seed)),
        )
    };
    pdf.objects = vec![
        flate(9),
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /Filter /DCTDecode"
            ),
            &jpeg,
        ),
        flate(77),
    ];
    open(pdf.bytes())
}

/// The smallest value of `set` in `0..=high` at which the render succeeds (a refusal below it).
fn least(doc: &Arc<Document>, options: &Options, set: impl Fn(&mut Options, u64)) -> u64 {
    let page = doc.page(1).unwrap().unwrap();
    let (mut low, mut high) = (0u64, 1u64 << 40);
    while low < high {
        let mid = low + (high - low) / 2;
        let mut probe = options.clone();
        set(&mut probe, mid);
        match render(doc, &page, &probe) {
            Ok(_) => high = mid,
            Err(_) => low = mid + 1,
        }
    }
    low
}

#[test]
fn image_records_charged_as_fresh() {
    let doc = image_page();
    let page = doc.page(1).unwrap().unwrap();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    same(&doc, &kept, &Options::new(72)).expect("renders");
    let options = Options::new(150);
    let fresh = same(&doc, &kept, &options).expect("renders");
    assert!(kept.stats().hits >= 2, "{:?}", kept.stats());
    // `image_work` at the fresh charge minus 1: the same refusal.
    let mut short = options.clone();
    short.limits.image_work = fresh.spent.image_work - 1;
    let refused = same(&doc, &kept, &short);
    assert!(refused.is_err());
    // `memory` just below the least that renders: the same refusal (the decode holds its memory).
    let memory = least(&doc, &options, |o, v| o.limits.memory = v);
    let mut tight = options.clone();
    tight.limits.memory = memory - 1;
    let refused = same(&doc, &kept, &tight);
    assert!(
        matches!(
            refused,
            Err(ifpdf_render::Error::Limit { what: "memory", .. })
        ),
        "{refused:?}"
    );
    // Passes: the first and third values equal fresh (`spent.memory` included); the second (the
    // actual work) has less `image_work`, else equal.
    let mut passes = options.clone();
    passes.pass_rows = fresh.plates.height.div_ceil(3);
    let rows = |o: &Options| render_rows_measured(&doc, &page, o, &mut |_, _| Ok(()));
    let a = rows(&passes);
    let mut b = rows(&with(&passes, &kept));
    assert_eq!(view(&b.0), view(&a.0));
    assert_eq!(
        b.0.as_ref().unwrap().spent.memory,
        a.0.as_ref().unwrap().spent.memory
    );
    assert_eq!(format!("{:?}", b.2), format!("{:?}", a.2));
    assert!(b.1.image_work < a.1.image_work, "{b:?}\n{a:?}");
    b.1.image_work = a.1.image_work;
    assert_eq!(b.1, a.1);
}

/// A fixture of `tests/fixtures`.
fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// One image over the whole of an 18 × 18 pt page, so that a decode's working memory is the page's
/// peak, not its planes: `parms` is the image's dictionary past `/Subtype`.
fn one_image_page(parms: &str, data: &[u8]) -> Arc<Document> {
    let mut pdf = Pdf::new("0 0 18 18", "q 18 0 0 18 0 0 cm /A Do Q");
    pdf.resources = "/XObject << /A 5 0 R >>".into();
    pdf.objects = vec![stream(
        &format!("/Type /XObject /Subtype /Image {parms}"),
        data,
    )];
    open(pdf.bytes())
}

/// [`one_image_page`] of a JPEG.
fn jpeg_page(jpeg: &[u8], space: &str) -> Arc<Document> {
    let (w, h) = jpeg_size(jpeg);
    let parms = format!(
        "/Width {w} /Height {h} /ColorSpace /{space} /BitsPerComponent 8 /Filter /DCTDecode"
    );
    one_image_page(&parms, jpeg)
}

fn threaded(mut options: Options, threads: usize) -> Options {
    options.threads = threads;
    options
}

fn within(mut options: Options, memory: u64) -> Options {
    options.limits.memory = memory;
    options
}

fn refused_by_memory(outcome: &Outcome) {
    assert!(
        matches!(
            outcome,
            Err(ifpdf_render::Error::Limit { what: "memory", .. })
        ),
        "{outcome:?}"
    );
}

/// W of the image of [`symbol_image`]: the first budgets of the globals and of the page.
const SYMBOL_BUDGETS: u64 = 8 << 20;

/// The image `sym_symbol-global` of `ifpdf-image` with `parms` in its dictionary, and its
/// `/JBIG2Globals`, which is object `globals`.
fn symbol_image(parms: &str, globals: u32) -> [Vec<u8>; 2] {
    let file = |name: &str| {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../ifpdf-image/tests/fixtures");
        std::fs::read(format!("{dir}/{name}")).unwrap()
    };
    let parms = format!(
        "/Type /XObject /Subtype /Image /Width 399 /Height 400 /BitsPerComponent 1 {parms} \
         /Filter /JBIG2Decode /DecodeParms << /JBIG2Globals {globals} 0 R >>"
    );
    [
        stream(&parms, &file("sym_symbol-global.jb2")),
        stream("", &file("sym_symbol-global.globals")),
    ]
}

/// The working memory of a JBIG2 image with symbols under a mask with `/Matte`, which no reader of
/// the store decodes: in the memory limit and in `spent.memory`.
#[test]
fn symbols_under_matte_hold_their_memory() {
    let mut pdf = Pdf::new("0 0 18 18", "q 18 0 0 18 0 0 cm /A Do Q");
    pdf.resources = "/XObject << /A 5 0 R >>".into();
    let space = "/ColorSpace [/CalGray << /WhitePoint [0.9505 1 1.089] >>] /SMask 7 0 R";
    pdf.objects = symbol_image(space, 6).into();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 399 /Height 400 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Matte [0]",
        &[128; 399 * 400],
    ));
    let doc = open(pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let options = Options::new(72);
    let spent = render(&doc, &page, &options).expect("renders").spent;
    let own = spent.memory - spent.color.memory;
    assert!(own > SYMBOL_BUDGETS, "{own}");
    let options = within(options, SYMBOL_BUDGETS);
    refused_by_memory(&render(&doc, &page, &options));
}

/// A decode's working memory, which a record of its rows stands for, depends on the thread count
/// of the render that is served, not of the one that put the record. The record is put at 72 ppi
/// and serves 150 ppi: at the default limit, at the least that renders fresh and one byte below,
/// by the store and by the hook of a second store. The restart fixture decodes in bands, the
/// progressive one holds its coefficients, the JPX decode takes its budget from the room, the
/// JBIG2 one has two symbol budgets of 4 MiB, of the globals and of the page.
///
#[test]
fn served_decode_memory_as_fresh() {
    let restart = jpeg_page(&fixture("dct_rgb_restart_444.jpg"), "DeviceRGB");
    let progressive = jpeg_page(&fixture("dct_rgb_progressive.jpg"), "DeviceRGB");
    let jpx = one_image_page(
        "/Width 8 /Height 6 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /JPXDecode",
        &fixture("jpx_rgb_alpha.jp2"),
    );
    let mut symbols = Pdf::new("0 0 18 18", "q 18 0 0 18 0 0 cm /A Do Q");
    symbols.resources = "/XObject << /A 5 0 R >>".into();
    symbols.objects = symbol_image("/ColorSpace /DeviceGray", 6).into();
    let symbols = open(symbols.bytes());
    let mut needs = Vec::new();
    for (name, doc) in [
        ("restart", restart),
        ("progressive", progressive),
        ("jpx", jpx),
        ("symbols", symbols),
    ] {
        for (put, serve) in [(1, 8), (8, 1)] {
            let first = threaded(Options::new(72), put);
            let options = threaded(Options::new(150), serve);
            let memory = least(&doc, &options, |o, v| o.limits.memory = v);
            needs.push(memory);
            if name == "symbols" {
                let page = doc.page(1).unwrap().unwrap();
                let spent = render(&doc, &page, &options).expect("renders").spent;
                assert!(memory >= SYMBOL_BUDGETS, "{memory}");
                let own = spent.memory - spent.color.memory;
                assert!(own >= SYMBOL_BUDGETS, "{own}");
            }
            let hook = Arc::new(Records::default());
            same(&doc, &hook.store(&doc, u64::MAX), &first).expect("renders");
            for hooked in [false, true] {
                let served = |options: &Options| {
                    let kept = match hooked {
                        false => {
                            let kept = KeptDocument::new(doc.clone(), u64::MAX);
                            same(&doc, &kept, &first).expect("renders");
                            kept
                        }
                        true => Records::of(hook.map()).store(&doc, u64::MAX),
                    };
                    let before = kept.stats();
                    let outcome = same(&doc, &kept, options);
                    let after = kept.stats();
                    let hit = match hooked {
                        false => after.image_misses == before.image_misses,
                        true => after.records_read == 1,
                    };
                    let hit = hit && after.items - after.census == 1;
                    // A refusal may come before the image is read.
                    assert!(
                        hit || outcome.is_err(),
                        "{name} {put} {serve} {hooked}: {after:?}"
                    );
                    outcome
                };
                served(&options).expect("renders");
                served(&within(options.clone(), memory)).expect("renders");
                refused_by_memory(&served(&within(options.clone(), memory - 1)));
            }
            hook.done();
        }
    }
    // The bands' working memory is the peak: the least limit follows the thread count.
    assert!(needs[0] > needs[1], "{needs:?}");
}

/// [`same`], with the page records served and the image records missed by it.
fn moved(doc: &Arc<Document>, kept: &KeptDocument, options: &Options) -> (Outcome, u64, u64) {
    let before = kept.stats();
    let outcome = same(doc, kept, options);
    let after = kept.stats();
    let pages = after.page_hits - before.page_hits;
    (outcome, pages, after.image_misses - before.image_misses)
}

/// The record of a page whose JPEG decodes in bands serves another thread count with the working
/// memory of that count: at the default limit, and at the least one that both counts render under.
/// One byte below the least of the count served it refuses as a fresh render, and the record still
/// serves its own count.
#[test]
fn page_record_of_bands_serves_any_thread_count() {
    let doc = jpeg_page(&fixture("dct_rgb_restart_444.jpg"), "DeviceRGB");
    for (put, serve) in [(1, 8), (8, 1), (8, 2)] {
        let first = threaded(banded(72), put);
        let options = threaded(banded(72), serve);
        let default = options.limits.memory;
        let own = least(&doc, &first, |o, v| o.limits.memory = v);
        let memory = least(&doc, &options, |o, v| o.limits.memory = v);
        for limit in [default, own.max(memory)] {
            let kept = KeptDocument::new(doc.clone(), u64::MAX);
            same(&doc, &kept, &within(first.clone(), limit)).expect("renders");
            let (outcome, pages, _) = moved(&doc, &kept, &within(options.clone(), limit));
            outcome.expect("renders");
            assert_eq!(pages, 1, "{put} {serve} {limit}");
        }
        let short = memory - 1;
        let first = within(first, if own <= short { short } else { default });
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        same(&doc, &kept, &first).expect("renders");
        let (outcome, pages, _) = moved(&doc, &kept, &within(options, short));
        refused_by_memory(&outcome);
        assert_eq!(pages, 0, "{put} {serve}");
        let (outcome, pages, _) = moved(&doc, &kept, &first);
        outcome.expect("renders");
        assert_eq!(pages, 1, "{put} {serve}: its own count");
    }
}

/// Two JPEGs decoded in bands, the one with the smaller working set beside more live bytes: the
/// peak is the first one's at 1 thread and the second one's at 8.
///
#[test]
fn page_record_of_two_bands_keeps_both_peaks() {
    let image = |width: u16, height: u16| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {width} /Height {height} \
                 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode"
            ),
            &restart_jpeg(width, height, Damage::None),
        )
    };
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "q 72 0 0 36 0 36 cm /A Do Q q 72 0 0 36 0 0 cm /B Do Q",
    );
    pdf.resources = "/XObject << /A 5 0 R /B 6 0 R >>".into();
    pdf.objects = vec![image(4096, 16), image(512, 256)];
    let doc = open(pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let peaks = [(1, 193_532), (8, 615_420)];
    for (threads, peak) in peaks {
        let fresh = render(&doc, &page, &threaded(banded(72), threads)).expect("renders");
        assert_eq!(fresh.spent.memory, peak, "{threads} threads");
    }
    for (put, serve) in [(1, 8), (8, 1)] {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        same(&doc, &kept, &threaded(banded(72), put)).expect("renders");
        let (outcome, pages, _) = moved(&doc, &kept, &threaded(banded(72), serve));
        outcome.expect("renders");
        assert_eq!(pages, 1, "{put} {serve}");
    }
}

/// Where the work limit leaves less than one more decode, a render on several threads falls to
/// one and counts its memory, so the page record serves its own count alone.
///
#[test]
fn page_record_of_bands_under_a_tight_work_limit() {
    let jpeg = fixture("dct_rgb_restart_444.jpg");
    let (w, h) = jpeg_size(&jpeg);
    let doc = jpeg_page(&jpeg, "DeviceRGB");
    let page = doc.page(1).unwrap().unwrap();
    let fresh = render(&doc, &page, &threaded(banded(72), 1)).expect("renders");
    let work = fresh.spent.image_work;
    for (limit, hits) in [(work + u64::from(w * h * 3), 1), (work, 0)] {
        let options = |threads| {
            let mut options = threaded(banded(72), threads);
            options.limits.image_work = limit;
            options
        };
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        same(&doc, &kept, &options(1)).expect("renders");
        let (outcome, pages, _) = moved(&doc, &kept, &options(8));
        outcome.expect("renders");
        assert_eq!(pages, hits, "{limit}");
    }
}

/// What is wrong with a [`restart_jpeg`].
#[derive(Clone, Copy, PartialEq)]
enum Damage {
    None,
    /// One MCU row lacks its last 16 bytes: the band that holds it warns and the image is decoded a
    /// second time, whole, with a warning.
    Cut,
    /// The scan names a Huffman table that is not there: no decode gives a row. Table 2: with
    /// table 1, as little there, the decode gives rows and a warning.
    Table,
}

/// A baseline gray JPEG of flat blocks with a restart interval of one MCU row (as `restart_jpeg` of
/// `ifpdf-image`'s `dct` tests); [`Damage::Cut`] is in MCU row 200.
fn restart_jpeg(width: u16, height: u16, damage: Damage) -> Vec<u8> {
    let ([w1, w0], [h1, h0]) = (width.to_be_bytes(), height.to_be_bytes());
    let per_row = width / 8;
    let [r1, r0] = per_row.to_be_bytes();
    let mut data = vec![0xFF, 0xD8, 0xFF, 0xDB, 0, 67, 0];
    data.extend([1u8; 64]);
    data.extend([0xFF, 0xC0, 0, 11, 8, h1, h0, w1, w0, 1, 1, 0x11, 0]);
    for class in [0x00, 0x10] {
        data.extend([0xFF, 0xC4, 0, 20, class, 1]);
        data.extend([0u8; 15]);
        data.push(0);
    }
    data.extend([0xFF, 0xDD, 0, 4, r1, r0]);
    let tables = if damage == Damage::Table { 0x22 } else { 0 };
    data.extend([0xFF, 0xDA, 0, 8, 1, 1, tables, 0, 63, 0]);
    for row in 0..height / 8 {
        if row > 0 {
            data.extend([0xFF, 0xD0 + ((row - 1) % 8) as u8]);
        }
        let cut = match damage {
            Damage::Cut if row == 200 => 16,
            _ => 0,
        };
        data.extend(vec![0u8; usize::from(per_row) / 4 - cut]);
    }
    data.extend([0xFF, 0xD9]);
    data
}

/// The charge of one decode of a 4096 × 2048 [`restart_jpeg`].
const CHARGE: u64 = 4096 * 2048;

/// A JPEG whose band fails is charged twice on several threads, once on one. A decode on several
/// knows both charges and its record serves every count; one on one thread does not, so the first
/// render on several decodes once more, and what it puts serves every count. Where the decoders'
/// sets do not fit `codec_memory` an intact JPEG falls back too: the image record serves one thread
/// and its own count, the page record its own count. By the image record (another resolution) and
/// by the page record (the same one), which a JPEG that gives no row has too. A record put with the
/// work left short of two decodes ran on one thread, whatever the render asked for.
///
#[test]
fn damaged_bands_are_charged_as_fresh() {
    let doc = |damage| jpeg_page(&restart_jpeg(4096, 2048, damage), "DeviceGray");
    let (cut, table, whole) = (doc(Damage::Cut), doc(Damage::Table), doc(Damage::None));
    let codec_memory = Options::new(72).limits.codec_memory;
    // The thread counts of the renders after the put's, each with whether it hits.
    let after_one = &[(8, false), (1, true), (2, true), (8, true)][..];
    let after_several = &[(1, true), (2, true), (8, true)][..];
    let split = &[(8, false), (8, true), (1, true)][..];
    for (name, doc, by_page, codec_memory, put, serves) in [
        ("cut", &cut, false, codec_memory, 8, after_several),
        ("cut", &cut, false, codec_memory, 1, after_one),
        ("cut", &cut, true, codec_memory, 8, after_several),
        ("cut", &cut, true, codec_memory, 1, after_one),
        ("table", &table, true, codec_memory, 8, after_several),
        ("table", &table, true, codec_memory, 1, after_one),
        ("split", &whole, false, 96 << 10, 1, split),
        ("split", &whole, true, 96 << 10, 1, &split[..2]),
    ] {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        for (k, &(threads, hits)) in std::iter::once(&(put, false)).chain(serves).enumerate() {
            let ppi = if by_page { 72 } else { 72 + 10 * k as u32 };
            let mut options = threaded(banded(ppi), threads);
            options.limits.codec_memory = codec_memory;
            let (outcome, pages, misses) = moved(doc, &kept, &options);
            outcome.expect("renders");
            let at = format!("{name} {by_page} {put}, render {k} at {threads}");
            let expected = (u64::from(hits && by_page), u64::from(!hits));
            assert_eq!((pages, misses), expected, "{at}");
        }
    }
    let page = cut.page(1).unwrap().unwrap();
    let work = |threads| {
        let fresh = render(&cut, &page, &threaded(banded(72), threads)).expect("renders");
        fresh.spent.image_work
    };
    let (once, twice) = (work(1), work(8));
    assert_eq!(twice - once, CHARGE);
    let kept = KeptDocument::new(cut.clone(), u64::MAX);
    let mut short = threaded(banded(72), 8);
    short.limits.image_work = twice - 1;
    let first = same(&cut, &kept, &short).expect("renders");
    assert_eq!(first.spent.image_work, once);
    let second = same(&cut, &kept, &threaded(banded(82), 8)).expect("renders");
    assert_eq!(second.spent.image_work, twice);
}

/// A page put on one thread from the rows of a damaged JPEG that several threads decoded holds
/// the charge it did not pay itself.
#[test]
fn page_of_stored_damaged_bands_serves_several_threads() {
    let doc = jpeg_page(&restart_jpeg(4096, 2048, Damage::Cut), "DeviceGray");
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    same(&doc, &kept, &threaded(banded(72), 8)).expect("renders");
    for (threads, hits) in [(1, 0), (8, 1)] {
        let (outcome, pages, misses) = moved(&doc, &kept, &threaded(banded(82), threads));
        outcome.expect("renders");
        assert_eq!((pages, misses), (hits, 0), "{threads} threads");
    }
}

/// The work done by a render that a page record serves, the second value, is the same at every
/// thread count: the whole charge of that count is the record's.
#[test]
fn page_record_of_bands_leaves_no_work() {
    let doc = jpeg_page(&restart_jpeg(4096, 2048, Damage::Cut), "DeviceGray");
    let page = doc.page(1).unwrap().unwrap();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    same(&doc, &kept, &threaded(banded(72), 8)).expect("renders");
    let work = |threads| {
        let before = kept.stats().page_hits;
        let options = with(&threaded(banded(82), threads), &kept);
        let rows = render_rows_measured(&doc, &page, &options, &mut |_, _| Ok(()));
        rows.0.expect("renders");
        (kept.stats().page_hits - before, rows.1.image_work)
    };
    assert_eq!(work(1).0, 0, "the put");
    let (one, several) = (work(1), work(8));
    assert_eq!((one.0, several.0), (1, 1));
    assert_eq!(one.1, several.1);
}

/// The written record of a damaged JPEG keeps whether a decode on several threads is charged
/// once more, and that a decode on one thread does not tell it.
#[test]
fn damaged_bands_through_the_hook() {
    let doc = jpeg_page(&restart_jpeg(4096, 2048, Damage::Cut), "DeviceGray");
    // The records a new store of the hook reads and puts in a render on `threads`.
    let moved = |hook: &Arc<Records>, threads| {
        let kept = hook.store(&doc, u64::MAX);
        same(&doc, &kept, &threaded(banded(72), threads)).expect("renders");
        let stats = kept.stats();
        (stats.records_read, stats.records_put)
    };
    let hook = Arc::new(Records::default());
    assert_eq!(moved(&hook, 8), (0, 1));
    assert_eq!(moved(&hook, 1), (1, 0));
    hook.done();
    let hook = Arc::new(Records::default());
    assert_eq!(moved(&hook, 1), (0, 1));
    assert_eq!(
        moved(&hook, 8),
        (0, 1),
        "the charge on several is not known"
    );
    assert_eq!(moved(&hook, 8), (1, 0));
    hook.done();
}

/// A window that misses the image, whose reading the prepared page answers: the decode it stands
/// for refuses at the limit below its working memory, of a JPEG and of a JBIG2 image with symbols.
/// The reading of a damaged JPEG is charged as at the render's own thread count.
///
#[test]
fn answered_reading_memory_as_fresh() {
    let restart = masked_page(&fixture("dct_rgb_restart_444.jpg"), "DeviceRGB");
    let [image, globals] = symbol_image("/ColorSpace /DeviceGray", 7);
    let symbols = masked(image, Some(globals));
    // Both windows miss the image: a prepared page keeps a reading its own window did not draw.
    let below = |threads, y| {
        let mut options = threaded(banded(72), threads);
        options.window = Some(Window {
            x: 0,
            y,
            width: 72,
            height: 8,
        });
        options
    };
    for (doc, put, serve) in [(&restart, 1, 8), (&restart, 8, 1), (&symbols, 1, 1)] {
        let options = below(serve, 60);
        let memory = least(doc, &options, |o, v| o.limits.memory = v);
        let kept = || {
            let kept = KeptDocument::new(doc.clone(), u64::MAX);
            same(doc, &kept, &below(put, 44)).expect("renders");
            kept
        };
        for limit in [options.limits.memory, memory] {
            let kept = kept();
            same(doc, &kept, &within(options.clone(), limit)).expect("renders");
            assert_eq!(kept.stats().images, 1, "{:?}", kept.stats());
        }
        refused_by_memory(&same(doc, &kept(), &within(options, memory - 1)));
    }
    let doc = masked_page(&restart_jpeg(4096, 2048, Damage::Cut), "DeviceGray");
    let charges = [1, 8].map(|serve| {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        same(&doc, &kept, &below(8, 44)).expect("renders");
        let served = same(&doc, &kept, &below(serve, 60)).expect("renders");
        assert_eq!(kept.stats().images, 1, "{:?}", kept.stats());
        served.spent.image_work
    });
    assert_eq!(charges[1] - charges[0], CHARGE);
}

/// A JPEG in the top left quarter of a 72 × 72 pt page, under a soft mask.
fn masked_page(jpeg: &[u8], space: &str) -> Arc<Document> {
    let (w, h) = jpeg_size(jpeg);
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /{space} \
             /BitsPerComponent 8 /Filter /DCTDecode"
        ),
        jpeg,
    );
    masked(image, None)
}

/// The image XObject `image` in the top left quarter of a 72 × 72 pt page, under a soft mask; `more`
/// is object 7.
fn masked(image: Vec<u8>, more: Option<Vec<u8>>) -> Arc<Document> {
    let mut pdf = Pdf::new("0 0 72 72", "/G gs q 36 0 0 36 0 36 cm /A Do Q");
    // Under a soft mask a window that misses the image reads it all the same.
    pdf.resources = "/ExtGState << /G << /SMask << /S /Luminosity /G 6 0 R >> >> >> \
                     /XObject << /A 5 0 R >>"
        .into();
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 72 72] \
         /Group << /S /Transparency /CS /DeviceGray >>",
        b"0.5 g 0 0 72 72 re f",
    );
    pdf.objects = vec![image, mask];
    pdf.objects.extend(more);
    open(pdf.bytes())
}

/// The page of `images`, one square each from the left, 36 pt wide: 32 × `height` gray Flate images
/// of one content whose checksum is wrong.
fn wrong_checksum_page(images: u32, height: u32) -> Vec<u8> {
    let names = (0..images).map(|k| format!("q 36 0 0 36 {} 0 cm /I{k} Do Q ", 36 * k));
    let mut pdf = Pdf::new("0 0 72 36", &names.collect::<String>());
    let entries = (0..images).map(|k| format!("/I{k} {} 0 R ", 5 + k));
    pdf.resources = format!("/XObject << {}>>", entries.collect::<String>());
    let mut data = zlib(&samples(32 * height as usize, 11));
    *data.last_mut().unwrap() ^= 1;
    let parms = format!(
        "/Type /XObject /Subtype /Image /Width 32 /Height {height} /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /FlateDecode"
    );
    pdf.objects = (0..images).map(|_| stream(&parms, &data)).collect();
    pdf.bytes()
}

/// A document repairs a wrong checksum once per object it decodes, with a warning. Rows served in
/// place of a decode would lose the warning of another object (a), also when only the restart
/// index is kept (b), and of another document by the hook (c); and rows of a document that
/// repairs, or does not, are not those of the other (d).
#[test]
fn served_image_keeps_its_checksum_repair() {
    let bounds = Limits::default();
    let opened = |bytes: &[u8], repair| {
        Arc::new(Document::open_with(Bytes::from(bytes.to_vec()), &bounds, repair).unwrap())
    };
    let repairs = |doc: &Document| format!("{:?}", doc.repair_warnings());
    // The render of `ppi` on a fresh document and through `kept`: the outcome and the warnings.
    let check = |bytes: &[u8], kept: &KeptDocument, doc: &Arc<Document>, options: &Options| {
        let fresh = opened(bytes, doc.repair());
        let alone = render(&fresh, &fresh.page(1).unwrap().unwrap(), options);
        let page = doc.page(1).unwrap().unwrap();
        let served = render(doc, &page, &with(options, kept));
        assert_eq!(view(&served), view(&alone), "kept ≠ fresh");
        assert_eq!(repairs(doc), repairs(&fresh));
        repairs(doc)
    };
    let small = wrong_checksum_page(2, 32);
    // (a) The record; (b) the index alone, of 2 MiB of rows.
    let doc = opened(&small, Repair::gs());
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let warned = check(&small, &kept, &doc, &Options::new(72));
    assert_eq!(warned.matches("repair_adler32").count(), 2, "{warned}");
    let large = wrong_checksum_page(2, 65_536);
    let doc = opened(&large, Repair::gs());
    // Room for the rows being captured and the index beside them, which is put while they count.
    let kept = KeptDocument::new(doc.clone(), 3 << 20);
    check(&large, &kept, &doc, &Options::new(72));
    // (c) Two documents and one hook; then the first again, at another resolution: not asked.
    let hook = Arc::new(Records::default());
    let first = opened(&small, Repair::gs());
    let kept = hook.store(&first, u64::MAX);
    check(&small, &kept, &first, &Options::new(72));
    let second = opened(&small, Repair::gs());
    let other = hook.store(&second, u64::MAX);
    check(&small, &other, &second, &Options::new(72));
    let asked = kept.stats().records_asked;
    check(&small, &kept, &first, &Options::new(150));
    assert_eq!(kept.stats().records_asked, asked, "{:?}", kept.stats());
    hook.done();
    // (d) One hook, a document with the repair and one without, in both orders.
    for order in [[Repair::gs(), Repair::off()], [Repair::off(), Repair::gs()]] {
        let hook = Arc::new(Records::default());
        for repair in order {
            let doc = opened(&small, repair);
            check(&small, &hook.store(&doc, u64::MAX), &doc, &Options::new(72));
        }
        hook.done();
    }
}

#[test]
fn image_notes_replayed() {
    // An 8 × 8 gray image whose data is longer than W·H: the decode warns (E2 of `ifpdf-image`).
    let mut pdf = Pdf::new("0 0 72 72", "q 72 0 0 72 0 0 cm /A Do Q");
    pdf.resources = "/XObject << /A 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &zlib(&samples(80, 1)),
    )];
    let doc = open(pdf.bytes());
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let first = same(&doc, &kept, &Options::new(72)).unwrap();
    assert!(
        !first.warnings.is_empty() || !first.repairs.is_empty(),
        "the page has no note"
    );
    let hits = kept.stats().hits;
    same(&doc, &kept, &Options::new(150)).expect("renders");
    assert!(kept.stats().hits > hits);
}

/// K5's page: two Flate DeviceGray images of `side` × `side`, so a record holds `side²` bytes.
fn gray_page(side: u32) -> Arc<Document> {
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "q 36 0 0 36 0 0 cm /A Do Q q 36 0 0 36 36 36 cm /B Do Q",
    );
    pdf.resources = "/XObject << /A 5 0 R /B 6 0 R >>".into();
    let n = (side * side) as usize;
    let image = |seed| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace \
                 /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode"
            ),
            &zlib(&samples(n, seed)),
        )
    };
    pdf.objects = vec![image(1), image(2)];
    open(pdf.bytes())
}

#[test]
fn store_is_bounded() {
    let side = 32u32;
    let record = u64::from(side * side);
    let doc = gray_page(side);
    let small = KeptDocument::new(doc.clone(), record - 1);
    same(&doc, &small, &Options::new(72)).expect("renders");
    let stats = small.stats();
    assert_eq!(stats.items - stats.census, 0, "{stats:?}");
    let one = record + record / 2;
    let kept = KeptDocument::new(doc.clone(), one);
    for ppi in [72, 150, 72] {
        same(&doc, &kept, &Options::new(ppi)).expect("renders");
        assert!(kept.stats().held <= one, "{:?}", kept.stats());
    }
    assert!(kept.stats().evicted > 0, "{:?}", kept.stats());
}

#[test]
fn two_threads_and_refused_decode() {
    let doc = icc_page();
    let page = doc.page(1).unwrap().unwrap();
    let fresh: Vec<String> = [72, 150]
        .map(|ppi| view(&render(&doc, &page, &Options::new(ppi))))
        .into();
    let serial = KeptDocument::new(doc.clone(), u64::MAX);
    for ppi in [72, 150] {
        render(&doc, &page, &with(&Options::new(ppi), &serial)).unwrap();
    }
    for _ in 0..4 {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let barrier = Barrier::new(2);
        std::thread::scope(|scope| {
            for (k, ppi) in [72, 150].into_iter().enumerate() {
                let (doc, kept, barrier, fresh) = (&doc, &kept, &barrier, &fresh);
                scope.spawn(move || {
                    let page = doc.page(1).unwrap().unwrap();
                    barrier.wait();
                    let got = render(doc, &page, &with(&Options::new(ppi), kept));
                    assert_eq!(view(&got), fresh[k]);
                });
            }
        });
        let (a, b) = (kept.stats(), serial.stats());
        assert_eq!((a.held, a.items), (b.held, b.items));
    }
    // A refused decode puts nothing.
    let doc = gray_page(32);
    let page = doc.page(1).unwrap().unwrap();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let mut short = Options::new(72);
    short.limits.image_work = 16;
    let refused = same(&doc, &kept, &short);
    assert!(refused.is_err(), "{refused:?}");
    // The census came before the refusal.
    let stats = kept.stats();
    assert_eq!(stats.items - stats.census, 0, "{stats:?}");
    same(&doc, &kept, &Options::new(72)).expect("renders");
    drop(page);
}

#[test]
fn other_document_ignored() {
    let a = gray_page(16);
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "q 36 0 0 36 0 0 cm /A Do Q q 36 0 0 36 36 36 cm /B Do Q",
    );
    pdf.resources = "/XObject << /A 5 0 R /B 6 0 R >>".into();
    let image = |seed| {
        stream(
            "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /FlateDecode",
            &zlib(&samples(256, seed)),
        )
    };
    pdf.objects = vec![image(7), image(8)];
    let b = open(pdf.bytes());
    let kept = KeptDocument::new(a.clone(), u64::MAX);
    same(&a, &kept, &Options::new(72)).expect("renders");
    let before = kept.stats();
    same(&b, &kept, &Options::new(72)).expect("renders");
    assert_eq!(kept.stats(), before);
}

/// A page of 18 × 18 pt filled by a gray image of 4,096 × 4,096 samples without a filter whose
/// stream holds `data`; the stream behind it in the file goes on with bytes of no white.
fn short_raw_page(data: &[u8]) -> Arc<Document> {
    let mut pdf = Pdf::new("0 0 18 18", "q 18 0 0 18 0 0 cm /A Do Q");
    pdf.resources = "/XObject << /A 5 0 R >>".into();
    pdf.objects = vec![
        stream(
            "/Type /XObject /Subtype /Image /Width 4096 /Height 4096 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            data,
        ),
        stream("", &vec![0x55; 64 * 4096]),
    ];
    open(pdf.bytes())
}

/// A raw image that declares 16 MiB of rows over `limits.image_bytes` and carries four at most has
/// a record all the same, for it holds none of them. Drawn again from it, one sample to a pixel
/// too, the image is the fresh one: the rows end with the data, not in the stream behind, and the
/// last row counts where the end of line before `endstream` completes it.
///
#[test]
fn short_stream_of_a_huge_image_ends_with_its_data() {
    let row = 4096usize;
    for (name, len) in [
        ("three rows and a half", 7 * row / 2),
        ("a byte short of four", 4 * row - 1),
    ] {
        let doc = short_raw_page(&samples(len, 4));
        let mut options = Options::new(72);
        options.limits.image_bytes = 1 << 20;
        let mut close = options.clone();
        close.ppi = 16384;
        close.window = Some(Window {
            x: 0,
            y: 0,
            width: 64,
            height: 8,
        });
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        same(&doc, &kept, &options).expect("renders");
        same(&doc, &kept, &close).expect("renders");
        same(&doc, &kept, &options).expect("renders");
        assert_eq!(kept.stats().image_misses, 1, "{name}: {:?}", kept.stats());
    }
}

/// A Flate image of 500 declared rows whose data give three: the record holds the three, not a
/// chunk of rows that never came.
#[test]
fn short_stream_holds_the_rows_it_gives() {
    let row = 4096usize;
    let parms = "/Width 4096 /Height 500 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter \
                 /FlateDecode";
    let doc = one_image_page(parms, &zlib(&samples(3 * row, 4)));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    same(&doc, &kept, &Options::new(72)).expect("renders");
    let stats = kept.stats();
    assert_eq!(stats.items - stats.census, 1, "{stats:?}");
    assert!(stats.held < 2 * 3 * row as u64, "{stats:?}");
}

/// A DeviceCMYK image of 512 × 512 samples (1,048,576 bytes of rows) with the entries `filter`
/// over `data`.
fn cmyk_page(filter: &str, data: &[u8]) -> Pdf {
    let mut pdf = Pdf::new("0 0 72 72", "q 72 0 0 72 0 0 cm /A Do Q");
    pdf.resources = "/XObject << /A 5 0 R >>".into();
    pdf.objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 512 /Height 512 /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8 {filter}"
        ),
        data,
    )];
    pdf
}

/// An image without a filter has a record that serves the next level and holds no rows, in the
/// store and between the passes; so has one whose only filter is a `/Crypt` that changes nothing.
///
#[test]
fn image_without_a_filter_held_without_its_rows() {
    let data = samples(512 * 512 * 4, 5);
    let rows = data.len() as u64;
    let drawn = |filter: &str, data: &[u8]| {
        let doc = open(cmyk_page(filter, data).bytes());
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        for ppi in [72, 150] {
            same(&doc, &kept, &Options::new(ppi)).expect("renders");
        }
        let stats = kept.stats();
        assert_eq!(
            (stats.image_misses, stats.hits),
            (1, 1),
            "{filter}: {stats:?}"
        );
        let mut passes = Options::new(72);
        passes.pass_rows = 10;
        let page = doc.page(1).unwrap().unwrap();
        let (result, _, _) = render_rows_measured(&doc, &page, &passes, &mut |_, _| Ok(()));
        (stats.held, result.expect("renders").spent.memory)
    };
    let (flate, flate_passes) = drawn("/Filter /FlateDecode", &zlib(&data));
    for filter in ["", "/Filter /Crypt"] {
        let (held, passes) = drawn(filter, &data);
        assert!(
            held + 1_000_000 <= flate,
            "{filter}: held {held}, Flate {flate}"
        );
        assert_eq!(
            passes + rows,
            flate_passes,
            "{filter}: the memory of the passes"
        );
    }
}

/// Between the passes, a record of an image without a filter holds no memory. So a refusal by
/// `memory` after it ends the pass, which is not repeated at the same number of rows as it is
/// after a record that could be dropped; and neither `limits.image_bytes` nor `limits.memory`
/// keeps the image from being read once for all passes.
#[test]
fn pass_record_of_an_image_without_a_filter_takes_no_memory() {
    let jpeg = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/dct_rgb_restart_444.jpg"
    ))
    .expect("the DCT fixture");
    let (w, h) = jpeg_size(&jpeg);
    let gray = samples(8 * 8, 4);
    // The image under test, then a JPEG whose samples are the most memory of the page.
    let drawn = |filter: &str, data: &[u8], memory: u64| {
        let mut pdf = Pdf::new("0 0 18 18", "q 18 0 0 18 0 0 cm /A Do /B Do Q");
        pdf.resources = "/XObject << /A 5 0 R /B 6 0 R >>".into();
        pdf.objects = vec![
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray \
                     /BitsPerComponent 8 {filter}"
                ),
                data,
            ),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
                     /BitsPerComponent 8 /Filter /DCTDecode"
                ),
                &jpeg,
            ),
        ];
        let doc = open(pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut options = Options::new(72);
        options.threads = 1;
        options.pass_rows = 1;
        options.limits.memory = memory;
        let (result, _, content) = render_rows_measured(&doc, &page, &options, &mut |_, _| Ok(()));
        (result, content.operators)
    };
    // The most memory the page is refused at, by halving.
    let (mut low, mut least) = (0, Options::new(72).limits.memory);
    while least - low > 1 {
        let mid = low + (least - low) / 2;
        match drawn("", &gray, mid).0 {
            Ok(_) => least = mid,
            Err(_) => low = mid,
        }
    }
    let refused = |filter: &str, data: &[u8]| {
        let (result, operators) = drawn(filter, data, low);
        let error = result.expect_err("less memory than the page takes");
        assert!(
            matches!(error, ifpdf_render::Error::Limit { what: "memory", .. }),
            "{filter}: {error:?}"
        );
        operators
    };
    let once = refused("", &gray);
    let flate = refused("/Filter /FlateDecode", &zlib(&gray));
    assert_eq!(2 * once, flate, "the passes up to the refusal");

    // 16 MiB of rows declared, past both limits.
    let doc = short_raw_page(&samples(4 * 4096, 4));
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.pass_rows = 6;
    let drawn = |options: &Options| {
        let (result, actual, _) = render_rows_measured(&doc, &page, options, &mut |_, _| Ok(()));
        let spent = result.expect("renders").spent;
        assert_eq!(actual.image_work, spent.image_work, "read once");
        spent.memory
    };
    options.limits.memory = drawn(&options);
    options.limits.image_bytes = 1 << 20;
    assert!(options.limits.memory < 4096 * 4096);
    drawn(&options);
}

//
struct FileBytes(Vec<u8>);

impl AsRef<[u8]> for FileBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// A hook that keeps every record it is given, as it is given.
#[derive(Default)]
struct Keeper(std::sync::Mutex<Vec<ifpdf_render::ImageRecord>>);

impl ifpdf_render::ImageRecords for Keeper {
    fn get(&self, _: &ifpdf_render::RecordKey) -> Option<Box<dyn AsRef<[u8]> + Send + Sync>> {
        None
    }

    fn put(&self, _: &ifpdf_render::RecordKey, record: ifpdf_render::ImageRecord) {
        self.0.lock().unwrap().push(record);
    }

    fn reject(&self, _: &ifpdf_render::RecordKey, _: ifpdf_render::Rejected) {}
}

/// The document's bytes, which a record of an image without a filter points into, are free once
/// the store, the document and the renders are gone, though what the renders returned and the
/// store's hook live on.
#[test]
fn document_bytes_free_after_the_store() {
    let owner = Arc::new(FileBytes(cmyk_page("", &samples(512 * 512 * 4, 5)).bytes()));
    let bytes = Arc::downgrade(&owner);
    let doc = Document::open(Bytes::from_owner(owner), &Limits::default()).expect("the file opens");
    let doc = Arc::new(doc);
    let hook = Arc::new(Keeper::default());
    let kept = KeptDocument::with_records(doc.clone(), u64::MAX, hook.clone());
    let mut options = Options::new(72);
    options.kept = Some(kept.clone());
    options.threads = 4;
    let whole = render(&doc, &doc.page(1).unwrap().unwrap(), &options).expect("renders");
    options.pass_rows = 10;
    let passes = render_rows_measured(
        &doc,
        &doc.page(1).unwrap().unwrap(),
        &options,
        &mut |_, _| Ok(()),
    );
    passes.0.as_ref().expect("renders");
    let stats = kept.stats();
    assert_eq!((stats.image_misses, stats.hits), (1, 1), "{stats:?}");
    assert!(bytes.upgrade().is_some());
    drop((kept, options, doc));
    assert!(
        bytes.upgrade().is_none(),
        "the document's bytes are still held"
    );
    assert_eq!(stats.records_put, 0, "{stats:?}");
    drop((whole, passes, hook));
}

/// Removes a test's temporary folder when the test ends, also when an assertion fails first.
struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An image with its data in an external file (`/F`, ISO 32000-2, 7.3.8.2) is not kept: after
/// the file changes, the kept render equals the fresh render of the new data. Nor is the record
/// of its reading: after a window over the image, the file then replaced by a short one, a
/// second window over the image shows the new note. No prepared page is put and the first
/// window's page record serves no window inside it; a window that misses the image culls it (D1)
/// and reads nothing.
#[test]
fn external_image_data_not_kept() {
    let folder = std::env::temp_dir().join(format!("s178_external-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    let file = folder.join("d.raw");
    std::fs::write(&file, samples(64, 1)).unwrap();
    let mut pdf = Pdf::new("0 0 72 72", "q 72 0 0 72 0 0 cm /A Do Q");
    pdf.resources = "/XObject << /A 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /F (d.raw)",
        b"",
    )];
    let mut doc = Document::open(Bytes::from(pdf.bytes()), &Limits::default()).unwrap();
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
    let doc = Arc::new(doc);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let first = same(&doc, &kept, &Options::new(72)).expect("renders");
    std::fs::write(&file, samples(64, 200)).unwrap();
    let second = same(&doc, &kept, &Options::new(72)).expect("renders");
    assert_ne!(first.plates, second.plates, "the file change shows");
    assert_eq!(kept.stats().items, 0, "{:?}", kept.stats());

    pdf.page = "/MediaBox [0 0 144 432]".into();
    pdf.content = b"q 72 0 0 72 20 350 cm /A Do Q 0 1 1 0 k 10 10 100 60 re f".to_vec();
    let mut doc = Document::open(Bytes::from(pdf.bytes()), &Limits::default()).unwrap();
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
    let doc = Arc::new(doc);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let window = |y, height| {
        let mut options = banded(72);
        options.window = Some(Window {
            x: 0,
            y,
            width: 144,
            height,
        });
        options
    };
    let over = window(0, 100);
    let page = doc.page(1).unwrap().unwrap();
    let whole = render(&doc, &page, &over).expect("renders");
    same(&doc, &kept, &window(0, 120)).expect("renders");
    std::fs::write(&file, samples(40, 200)).unwrap();
    // Twice, the file replaced between: neither call is answered by a record of the page.
    let short = same(&doc, &kept, &over).expect("renders");
    assert_ne!(
        format!("{:?}", short.repairs),
        format!("{:?}", whole.repairs),
        "the short data show"
    );
    std::fs::write(&file, samples(64, 90)).unwrap();
    let last = same(&doc, &kept, &over).expect("renders");
    assert_ne!(last.repairs, short.repairs, "the third file shows");
    let stats = kept.stats();
    assert_eq!((stats.prepared_hits, stats.page_hits), (0, 0), "{stats:?}");
}

/// `file` is replaced by `after`, or first written, between two renders of `before` and `after`,
/// and the store never serves what it read before: each kept render equals fresh, and the last
/// differs from the one before the change.
#[test]
fn replaced_external_file_is_never_served() {
    let folder = std::env::temp_dir().join(format!("s1375_external-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    let window = |x, y, width, height| {
        let mut options = banded(72);
        options.window = Some(Window {
            x,
            y,
            width,
            height,
        });
        options
    };
    let gray = "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray \
                /BitsPerComponent 8 /F (d.raw)";
    let over = "q 72 0 0 72 20 120 cm /A Do Q 0 1 1 0 k 10 10 100 60 re f";
    let page = |content: &str, resources: &str, objects: Vec<Vec<u8>>| {
        let mut pdf = Pdf::new("0 0 150 200", content);
        pdf.resources = resources.into();
        pdf.objects = objects;
        pdf
    };
    let xobject = "/XObject << /A 5 0 R >>";
    let (dictionary, other, region) = halftone_parts();
    let lab = {
        let mut lab = WIDE.to_vec();
        lab[16..20].copy_from_slice(b"Lab ");
        lab
    };
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /F (d.raw)";
    let filled = |ink: &str| format!("{ink} k 0 0 1 1 re f").into_bytes();
    // The name, the page, the file before (`None`: missing) and after, the windows before and
    // after.
    type Row = (&'static str, Pdf, Option<Vec<u8>>, Vec<u8>, [Options; 2]);
    let whole = || [window(0, 0, 150, 200), window(0, 0, 150, 200)];
    let rows: Vec<Row> = vec![
        (
            "(a) the page record",
            page(over, xobject, vec![stream(gray, b"")]),
            Some(samples(64, 1)),
            samples(64, 200),
            [window(0, 0, 150, 70), window(0, 0, 150, 70)],
        ),
        (
            "(b) a form",
            page(over, xobject, vec![stream(form, b"")]),
            Some(filled("1 0 0 0")),
            filled("0 0 1 0"),
            [window(0, 0, 150, 100), window(0, 0, 150, 90)],
        ),
        (
            "(c) an image whose file is missing",
            page(over, xobject, vec![stream(gray, b"")]),
            None,
            samples(64, 200),
            [window(0, 0, 150, 100), window(0, 0, 150, 90)],
        ),
        (
            "(d) the profile of an image",
            page(
                over,
                xobject,
                vec![
                    stream(
                        "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace \
                         [/ICCBased 6 0 R] /BitsPerComponent 8",
                        &samples(48, 3),
                    ),
                    stream("/N 3 /Alternate /DeviceRGB /F (d.raw)", b""),
                ],
            ),
            Some(WIDE.to_vec()),
            lab,
            whole(),
        ),
        (
            "(e) the globals of a JBIG2 image",
            page(
                over,
                xobject,
                vec![
                    stream(
                        "/Type /XObject /Subtype /Image /Width 24 /Height 20 /ColorSpace \
                         /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode /DecodeParms \
                         << /JBIG2Globals 6 0 R >>",
                        &region,
                    ),
                    stream("/F (d.raw)", b""),
                ],
            ),
            Some(dictionary),
            other,
            whole(),
        ),
    ];
    for (name, pdf, before, after, [first, last]) in rows {
        let file = folder.join("d.raw");
        let _ = std::fs::remove_file(&file);
        if let Some(before) = &before {
            std::fs::write(&file, before).unwrap();
        }
        let mut doc = Document::open(Bytes::from(pdf.bytes()), &Limits::default()).unwrap();
        doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
        let doc = Arc::new(doc);
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        println!("{name}");
        // The wider window first: a record of it would serve the last one.
        same(&doc, &kept, &window(0, 0, 150, 200)).expect("renders");
        same(&doc, &kept, &first).expect("renders");
        let at = doc.page(1).unwrap().unwrap();
        let old = render(&doc, &at, &last).expect("renders");
        std::fs::write(&file, &after).unwrap();
        let new = same(&doc, &kept, &last).expect("renders");
        assert_ne!(view(&Ok(new)), view(&Ok(old)), "{name}: the change shows");
    }
}

/// The document's setting takes no record from a page that names no external file: its page
/// record and its prepared page serve.
#[test]
fn page_without_external_data_is_kept_in_a_folder() {
    let mut pdf = Pdf::new("0 0 144 432", "0 1 1 0 k 10 10 100 60 re f");
    pdf.content.extend(b" 1 0 0 0 k 10 300 100 60 re f");
    let mut doc = Document::open(Bytes::from(pdf.bytes()), &Limits::default()).unwrap();
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(std::env::temp_dir()));
    let doc = Arc::new(doc);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let mut options = banded(72);
    for (y, hits) in [(0, (0, 0)), (0, (1, 0)), (40, (1, 1))] {
        options.window = Some(Window {
            x: 0,
            y,
            width: 144,
            height: 120,
        });
        same(&doc, &kept, &options).expect("renders");
        let stats = kept.stats();
        assert_eq!((stats.page_hits, stats.prepared_hits), hits, "{stats:?}");
    }
}

/// A JBIG2 pattern dictionary of 4 patterns of 4 x 4 (T.88, 6.7), the same with one byte of its
/// arithmetic-coded data changed (the same length and segments, other patterns), and the page
/// information with the halftone region (6.6) of 6 x 5 cells that draws them.
fn halftone_parts() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    use jbig2_enc::{AT0, Bitmap, Mq, contexts, generic, page_info, region_info, segment};
    let patterns = Bitmap::from_fn(16, 4, |x, y| y < x / 4);
    let mut data = vec![0u8, 4, 4];
    data.extend_from_slice(&3u32.to_be_bytes());
    let coded = data.len();
    let mut mq = Mq::new();
    generic(
        &mut mq,
        &mut contexts(1 << 16),
        &patterns,
        [(-4, 0), AT0[1], AT0[2], AT0[3]],
    );
    data.extend(mq.finish());
    let dictionary = segment(1, 16, &[], &data);
    data[coded] ^= 0x55;
    let other = segment(1, 16, &[], &data);
    let mut region = region_info(24, 20, 0, 0);
    region.push(0);
    for v in [6u32, 5, 0, 0] {
        region.extend_from_slice(&v.to_be_bytes());
    }
    region.extend_from_slice(&1024u16.to_be_bytes());
    region.extend_from_slice(&0u16.to_be_bytes());
    let mut mq = Mq::new();
    let mut cx = contexts(1 << 16);
    for plane in (0..2).rev() {
        let bits = Bitmap::from_fn(6, 5, |x, y| {
            let v = (y + 2 * x) % 4;
            (v ^ (v >> 1)) >> plane & 1 != 0
        });
        generic(&mut mq, &mut cx, &bits, AT0);
    }
    region.extend(mq.finish());
    let image = [page_info(0, 24, 20), segment(2, 22, &[1], &region)].concat();
    (dictionary, other, image)
}

/// A file of the objects 1, 2, … with a cross-reference table; object 1 is the catalog.
fn file_of(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// The two pages of K11: one Flate DeviceGray stream (object 7) that breaks after its first rows
/// (a stored block of 8 rows, then a reserved block type), drawn by page 1 as an image and by page 2 as the `/SMask` of
/// another image (object 8).
fn broken_flate_pages() -> Arc<Document> {
    let side = 32usize;
    // A stored block of the first 8 rows, then a block of the reserved type 3 (RFC 1951, 3.2.3,
    // <https://www.rfc-editor.org/rfc/rfc1951#section-3.2.3>: "11 - reserved (error)").
    let rows = 8 * side;
    let mut broken = vec![0x78, 0x01, 0x00];
    broken.extend_from_slice(&(rows as u16).to_le_bytes());
    broken.extend_from_slice(&(!(rows as u16)).to_le_bytes());
    broken.extend_from_slice(&samples(side * side, 3)[..rows]);
    broken.extend_from_slice(&[0x07, 0, 0, 0, 0]);
    let gray = "/Type /XObject /Subtype /Image /Width 32 /Height 32 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    let page = |contents: u32, name: &str, image: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << /XObject << /{name} \
             {image} 0 R >> >> /Contents {contents} 0 R >>"
        )
        .into_bytes()
    };
    open(file_of(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        page(5, "I", 7),
        page(6, "J", 8),
        stream("", b"q 72 0 0 72 0 0 cm /I Do Q"),
        stream("", b"q 72 0 0 72 0 0 cm /J Do Q"),
        stream(&format!("{gray} /Filter /FlateDecode"), &broken),
        stream(&format!("{gray} /SMask 7 0 R"), &samples(side * side, 5)),
    ]))
}

/// One broken Flate stream used as an image (page 1) and as a soft mask (page 2). In both orders
/// every render through one store equals fresh, and the first render puts an image record (the
/// probe of step 3: the record of a partial decode is put in both orders). A key without the use
/// would serve one use the other's rows and notes.
#[test]
fn broken_flate_as_image_and_smask() {
    for order in [[1, 2], [2, 1]] {
        let doc = broken_flate_pages();
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        for (k, number) in order.into_iter().enumerate() {
            let page = doc.page(number).unwrap().unwrap();
            let options = Options::new(72);
            let fresh = render(&doc, &page, &options);
            let served = render(&doc, &page, &with(&options, &kept));
            assert_eq!(
                view(&served),
                view(&fresh),
                "order {order:?}, page {number}"
            );
            let stats = kept.stats();
            // No link: the stream and the image are DeviceGray, the page has no other colour.
            let images = stats.items - stats.pages - stats.census;
            if k == 0 {
                assert!(images >= 1, "order {order:?}: {stats:?}");
            }
        }
    }
}

/// `threads` 4 and `band_rows` 16 at `ppi`: every level of the P2 tests takes the fill list.
fn banded(ppi: u32) -> Options {
    let mut options = Options::new(ppi);
    options.threads = 4;
    options.band_rows = 16;
    options
}

/// L2. Records of three levels at a limit that holds two of them: the least recently used record
/// leaves, a served record is refreshed, and the dropped stores free the document.
#[test]
fn page_records_by_level() {
    let doc = icc_page();
    let weak = Arc::downgrade(&doc);
    let page = doc.page(1).unwrap().unwrap();
    let probe = KeptDocument::new(doc.clone(), u64::MAX);
    for ppi in [72, 102, 144] {
        render(&doc, &page, &with(&banded(ppi), &probe)).expect("renders");
    }
    // The 144 put evicts exactly the least recently used entry, 72's record: the links and the
    // image record were touched by 144's interpretation.
    let limit = probe.stats().held - 1;
    let kept = KeptDocument::new(doc.clone(), limit);
    let mut served = Vec::new();
    for ppi in [72, 102, 144, 102, 72, 102] {
        let before = kept.stats().page_hits;
        let fresh = render(&doc, &page, &banded(ppi));
        let got = render(&doc, &page, &with(&banded(ppi), &kept));
        assert_eq!(view(&got), view(&fresh), "{ppi} ppi");
        let stats = kept.stats();
        assert!(
            stats.held <= limit && stats.pages <= 2,
            "{ppi} ppi: {stats:?}"
        );
        served.push(stats.page_hits > before);
    }
    assert_eq!(served, [false, false, false, true, false, true]);
    drop((probe, kept, page));
    drop(doc);
    assert!(weak.upgrade().is_none(), "a store holds the document");
}

/// One store through a change of [`Options::icc_cmyk`] and back. No record of one mode answers
/// another, and what does not depend on the mode is not decoded again.
#[test]
fn a_store_through_the_cmyk_modes() {
    let doc = icc_page();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let mut options = banded(72);
    let first = same(&doc, &kept, &options).expect("renders");
    let digest = first.output_dependence.cmyk_sources[0].sha256;
    let mut change = |mode: IccCmyk| {
        let before = kept.stats();
        options.icc_cmyk = mode;
        same(&doc, &kept, &options).expect("renders");
        let after = kept.stats();
        (
            after.image_misses - before.image_misses,
            after.page_hits - before.page_hits,
        )
    };
    assert_eq!(change(IccCmyk::Device), (0, 0), "Device");
    assert_eq!(change(IccCmyk::Convert), (0, 1), "Convert again");
    assert_eq!(change(IccCmyk::listed([digest])), (0, 0), "listed");
}

/// One store for the page with its comments and without them. No record of one choice answers the
/// other, and the image of the page is decoded once. The comment has an ink of its own: a census of
/// the page without it lacks the plate.
#[test]
fn a_store_through_the_annotation_choices() {
    let mut pdf = Pdf::new("0 0 72 72", "q 72 0 0 72 0 0 cm /A Do Q");
    pdf.page += " /Annots [6 0 R]";
    pdf.resources = "/XObject << /A 5 0 R >>".into();
    pdf.objects = vec![
        stream(
            "/Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /FlateDecode",
            &zlib(&samples(64 * 64, 3)),
        ),
        b"<< /Type /Annot /Subtype /Square /Rect [9 9 60 60] /AP << /N 7 0 R >> >>".to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << /ColorSpace \
             << /S [/Separation /Note /DeviceCMYK 8 0 R] >> >>",
            b"/S cs 1 scn 0 0 9 9 re f",
        ),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 1 0] /N 1 >>".to_vec(),
    ];
    let doc = open(pdf.bytes());
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let render = |annotations| {
        let mut options = banded(72);
        options.annotations = annotations;
        let before = kept.stats();
        let plates = same(&doc, &kept, &options).expect("renders").plates;
        let after = kept.stats();
        let decoded = after.image_misses - before.image_misses;
        (plates, decoded, after.page_hits - before.page_hits)
    };
    let without = render(AnnotationChoice::WithoutMarkup);
    let with = render(AnnotationChoice::MarkupOnScreen);
    let again = render(AnnotationChoice::WithoutMarkup);
    assert!(with.0 != without.0, "the comment is drawn");
    assert!(again.0 == without.0);
    assert_eq!([without.1, with.1, again.1], [1, 0, 0], "decodes");
    assert_eq!([without.2, with.2, again.2], [0, 0, 1], "page records");
}

//
//
#[test]
fn a_replaced_page_space_keeps_the_image_records() {
    let images = |space: &str| {
        let mut pdf = Pdf::new(
            "0 0 144 108",
            "/G gs 0.2 0.4 0 0 k 20 20 100 60 re f q 40 0 0 14 10 90 cm /Im Do Q",
        );
        pdf.page
            .push_str(&format!("/Group << /S /Transparency /CS {space} >>"));
        pdf.resources = "/ExtGState << /G << /SMask << /S /Luminosity /G 7 0 R >> >> >> \
                         /XObject << /Im 6 0 R >>"
            .into();
        pdf.objects = vec![
            stream("/N 4", PSO),
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceCMYK \
                 /BitsPerComponent 8",
                &samples(64, 3),
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
                 /Group << /S /Transparency /CS /DeviceGray >>",
                b"0.5 g 0 0 144 108 re f",
            ),
        ];
        let doc = open(pdf.bytes());
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        for y in [60, 90] {
            let mut options = Options::new(100);
            options.icc_cmyk = IccCmyk::Device;
            options.window = Some(Window {
                x: 0,
                y,
                width: 200,
                height: 40,
            });
            same(&doc, &kept, &options).expect("renders");
        }
        let stats = kept.stats();
        assert_eq!(stats.prepared_hits, 1, "{space}: {stats:?}");
        stats.images
    };
    let twin = images("/DeviceCMYK");
    assert!(twin > 0, "proves nothing");
    assert_eq!(images("[/ICCBased 5 0 R]"), twin);
}

/// L3's page: 144 × 144 pt, a 1024 × 1024 CMYK Flate image under a `/ca 0.5` group, so the image's
/// rows outweigh the planes in phase A's memory.
fn heavy_image_page() -> Arc<Document> {
    let mut pdf = Pdf::new("0 0 144 144", "/G gs 144 0 0 144 0 0 cm /Im Do");
    pdf.resources = "/ExtGState << /G << /ca 0.5 >> >> /XObject << /Im 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 1024 /Height 1024 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &zlib(&samples(1024 * 1024 * 4, 5)),
    )];
    open(pdf.bytes())
}

/// L3. A record serves only with I9's memory proof, and never a render in several passes.
#[test]
fn page_record_memory_and_passes() {
    let doc = heavy_image_page();
    let page = doc.page(1).unwrap().unwrap();
    let window = Some(Window {
        x: 0,
        y: 0,
        width: 64,
        height: 64,
    });
    let measured = |options: &Options| {
        let (result, spent, content) = render_measured(&doc, &page, options);
        format!("{result:?} {spent:?} {content:?}")
    };
    // Memory part: the limit is one byte below the least at which the fresh whole page renders
    // (its `Spent::memory` holds peaks no check reads). The image colour cache is held before it
    // is made: at 64 KiB of `image_cache` it is under the page buffers, which set the least
    // memory and which the tile does not need.
    let mut base = banded(150);
    base.limits.image_cache = 64 << 10;
    let mut options = base.clone();
    options.limits.memory = least(&doc, &base, |o, v| o.limits.memory = v) - 1;
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let mut tile = options.clone();
    tile.window = window;
    let fresh = measured(&tile);
    assert!(fresh.starts_with("Ok"), "{}", short(&fresh));
    assert!(measured(&with(&tile, &kept)) == fresh, "the tile kept");
    assert_eq!(kept.stats().pages, 1, "{:?}", kept.stats());
    let fresh = measured(&options);
    assert!(
        fresh.starts_with("Err(Limit { what: \"memory\""),
        "{}",
        short(&fresh)
    );
    // A refusal under several threads: the pixels painted before it vary from run to run
    // (`Spent::pixels` differed on Windows CI), so the refused renders are compared by their
    // result and content counters.
    let refused = |options: &Options| {
        let (result, _, content) = render_measured(&doc, &page, options);
        format!("{result:?} {content:?}")
    };
    let fresh = refused(&options);
    let got = refused(&with(&options, &kept));
    assert!(got == fresh, "{} ≠ {}", short(&got), short(&fresh));
    assert_eq!(kept.stats().page_hits, 0, "{:?}", kept.stats());
    // Passes part: a limit at which the whole page takes several passes and the tile one.
    // The second value's `image_work` is the actual decode: lower where the store serves the
    // image record (P1, D3), else as fresh.
    let rows = |options: &Options| {
        let mut passes = 0;
        let (result, spent, content) = render_rows_measured(&doc, &page, options, &mut |_, _| {
            passes += 1;
            Ok(())
        });
        (format!("{result:?} {content:?}"), passes, spent)
    };
    let same_rows = |got: (String, usize, ifpdf_render::Spent),
                     want: (String, usize, ifpdf_render::Spent)| {
        assert!(got.2.image_work <= want.2.image_work, "{:?}", got.2);
        let mut spent = got.2;
        spent.image_work = want.2.image_work;
        let got = (got.0, got.1, format!("{spent:?}"));
        let want = (want.0, want.1, format!("{:?}", want.2));
        assert!(
            got == want,
            "{} ≠ {}",
            short(&format!("{got:?}")),
            short(&format!("{want:?}"))
        );
    };
    // Passes of 100 rows: the whole page (300 rows) in several, the tile in one. A limit of
    // `memory` that forces passes also fails I9's proof for the tile's record.
    let mut options = banded(150);
    options.pass_rows = 100;
    let mut tile = options.clone();
    tile.window = window;
    let fresh = rows(&options);
    assert!(
        fresh.0.starts_with("Ok") && fresh.1 > 1,
        "{}",
        short(&fresh.0)
    );
    assert_eq!(rows(&tile).1, 1);
    eprintln!(
        "L3: pass_rows 100: the page in {} passes, the tile in 1",
        fresh.1
    );
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    same_rows(rows(&with(&tile, &kept)), rows(&tile));
    assert_eq!(kept.stats().pages, 1, "{:?}", kept.stats());
    same_rows(rows(&with(&options, &kept)), fresh);
    assert_eq!(kept.stats().page_hits, 0, "{:?}", kept.stats());
}

/// A window refused by `plate_samples`, a check before the serving decision, returns all
/// three values as fresh also when the store holds a record of its key.
#[test]
fn refusal_before_serving_as_fresh() {
    let doc = open(
        Pdf::new(
            "0 0 200 200",
            "0.5 0 0 0 k 10 10 100 100 re f\n0 0.5 0 0 k 50 50 100 100 re f\n",
        )
        .bytes(),
    );
    let page = doc.page(1).unwrap().unwrap();
    let measured = |options: &Options| format!("{:?}", render_measured(&doc, &page, options));
    // Four plates: a 32 × 32 window is within the limit, a 190 × 190 one is over it.
    let mut options = banded(72);
    options.limits.plate_samples = 100_000;
    let window = |side: u32| {
        let mut options = options.clone();
        options.window = Some(Window {
            x: 0,
            y: 0,
            width: side,
            height: side,
        });
        options
    };
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let tile = window(32);
    assert_eq!(measured(&with(&tile, &kept)), measured(&tile));
    assert_eq!(kept.stats().pages, 1, "{:?}", kept.stats());
    let refused = window(190);
    let fresh = measured(&refused);
    assert!(fresh.contains("\"plate_samples\""), "{fresh}");
    assert_eq!(measured(&with(&refused, &kept)), fresh);
}

/// K1's page with one spot fill more: an `ICCBased` image and fill, a `Separation` fill.
fn spot_page() -> Arc<Document> {
    open(spot_page_bytes())
}

/// The file of [`spot_page`].
fn spot_page_bytes() -> Vec<u8> {
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "/P cs 0.2 0.4 0.6 0.1 scn 0 0 36 36 re f q 36 0 0 36 36 36 cm /Im Do Q \
         /S cs 0.7 scn 40 4 20 20 re f",
    );
    pdf.resources = "/ColorSpace << /P [/ICCBased 5 0 R] /S [/Separation /Varnish /DeviceCMYK \
                     << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> \
                     /XObject << /Im 6 0 R >>"
        .into();
    pdf.objects = vec![
        stream("/N 4", PSO),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace [/ICCBased 5 0 R] \
             /BitsPerComponent 8",
            &samples(64, 3),
        ),
    ];
    pdf.bytes()
}

/// A render at another spot ceiling is served by the page record, and at another resolution by
/// the links.
#[test]
fn spots_ceiling_shares_records() {
    let doc = spot_page();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let ceiling = |ppi: u32, spots: usize| {
        let mut options = banded(ppi);
        options.color.spots = spots;
        options
    };
    same(&doc, &kept, &ceiling(72, 8)).expect("renders");
    let put = kept.stats();
    assert_eq!((put.pages, put.page_hits), (1, 0), "{put:?}");
    assert!(put.link_misses > 0, "{put:?}");
    same(&doc, &kept, &ceiling(72, 16)).expect("renders");
    assert_eq!(kept.stats().page_hits, 1, "{:?}", kept.stats());
    same(&doc, &kept, &ceiling(150, 16)).expect("renders");
    let other = kept.stats();
    assert_eq!(
        (other.page_hits, other.page_misses, other.link_misses),
        (1, put.page_misses + 1, put.link_misses),
        "{other:?}"
    );
}

/// A page past the spot ceiling is refused with all three values as fresh, also when the head
/// comes from a page record or from a prepared page.
#[test]
fn spots_refusal_as_fresh() {
    let doc = spot_page();
    let page = doc.page(1).unwrap().unwrap();
    let measured = |options: &Options| format!("{:?}", render_measured(&doc, &page, options));
    let window = |x: i32, y: i32| {
        Some(Window {
            x,
            y,
            width: 20,
            height: 20,
        })
    };
    // The first put holds the page and serves its call; the second leaves the image out, so the
    // call of another window finds only its prepared page.
    for (put, call) in [(None, None), (window(4, 44), window(44, 8))] {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let mut options = banded(72);
        options.window = put;
        render(&doc, &page, &with(&options, &kept)).expect("renders");
        let before = kept.stats();
        assert_eq!(
            (before.pages, before.prepared),
            (1, u64::from(put.is_some())),
            "{before:?}"
        );
        options.window = call;
        options.color.spots = 0;
        let fresh = measured(&options);
        assert!(fresh.contains("what: \"spots\""), "{fresh}");
        assert_eq!(measured(&with(&options, &kept)), fresh, "{call:?}");
        assert_eq!(
            kept.stats().page_misses - before.page_misses,
            u64::from(call.is_some()),
            "{:?}",
            kept.stats()
        );
    }
}

/// A long outcome for a failure message: its head, its length and a hash.
fn short(text: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    let head: String = text.chars().take(160).collect();
    format!("{head}… ({} chars, {:x})", text.len(), hasher.finish())
}

/// L4's page: full-page fills of changing colour, several hand-overs of the fill list.
fn fills(count: usize) -> Arc<Document> {
    let content: String = (0..count)
        .map(|i| {
            let c = (i % 100) as f64 / 100.0;
            format!("{c:.2} {:.2} 0.3 0.1 k 0 0 612 792 re f\n", 1.0 - c)
        })
        .collect();
    open(Pdf::new("0 0 612 792", &content).bytes())
}

/// Renders page 1 through `options` on another thread, sets the flag at 50 ms; the error code and
/// the time from the flag to the return, under a 60 s watchdog.
fn cancel_at_50ms(doc: &Arc<Document>, options: &Options) -> (Result<(), &'static str>, Duration) {
    let cancel = Cancel::new();
    let mut options = options.clone();
    options.cancel = cancel.clone();
    let (sender, receiver) = mpsc::channel();
    let doc = doc.clone();
    std::thread::spawn(move || {
        let page = doc.page(1).unwrap().unwrap();
        let result = render(&doc, &page, &options)
            .map(|_| ())
            .map_err(|e| e.code());
        let _ = sender.send((result, Instant::now()));
    });
    std::thread::sleep(Duration::from_millis(50));
    let set = Instant::now();
    cancel.cancel();
    let (result, at) = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("the render returns within 60 s of the flag");
    (result, at.saturating_duration_since(set))
}

/// L4. A cancelled render puts no record; a served render stops at the flag.
#[test]
fn served_render_cancelled() {
    let doc = fills(FILLS);
    let options = banded(72);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let (result, cold) = cancel_at_50ms(&doc, &with(&options, &kept));
    eprintln!("L4 (a): {result:?}, flag to return {cold:?}");
    assert_eq!(result, Err("render.cancelled"));
    assert_eq!(kept.stats().pages, 0, "{:?}", kept.stats());
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, &with(&options, &kept)).expect("renders");
    assert_eq!(kept.stats().pages, 1, "{:?}", kept.stats());
    let start = Instant::now();
    render(&doc, &page, &with(&options, &kept)).expect("renders");
    let served = start.elapsed();
    assert_eq!(kept.stats().page_hits, 1, "{:?}", kept.stats());
    let (result, stop) = cancel_at_50ms(&doc, &with(&options, &kept));
    eprintln!("L4: served render {served:?}; (c) {result:?}, flag to return {stop:?}");
    assert_eq!(result, Err("render.cancelled"));
}

/// L4's fill count.
const FILLS: usize = 30000;

/// L6. A cheap page served: the one-band repeat of the whole page and a window across the band
/// boundary replay a record captured by a window without it. The windows hold every row and cut
/// columns only, so no path is cut; they are wider than 1,048 columns, so their 1,000 rows take
/// two bands of the fill list, as the render without a window does (a window of fewer columns
/// takes the list with one band). A window over rows 0 to 64 (under half of the rows) cuts the
/// page's paths and its record serves no whole page.
///
#[test]
fn cheap_page_served() {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let content: String = (0..40)
            .map(|i| {
                let c = f64::from(i % 10) / 10.0;
                format!(
                    "{c:.1} 0.2 {:.1} 0 k {} {} 300 200 re f\n",
                    1.0 - c,
                    (i * 7) % 300,
                    (i * 11) % 300
                )
            })
            .collect();
        let doc = open(Pdf::new("0 0 576 480", &content).bytes());
        let page = doc.page(1).unwrap().unwrap();
        let mut options = Options::new(150);
        options.threads = 4;
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let measured = |options: &Options| {
            let (result, spent, content) = render_measured(&doc, &page, options);
            format!("{result:?} {spent:?} {content:?}")
        };
        for window in [
            Some(Window {
                x: 0,
                y: 0,
                width: 1100,
                height: 1000,
            }),
            None,
            Some(Window {
                x: 100,
                y: 0,
                width: 1100,
                height: 1000,
            }),
        ] {
            let mut options = options.clone();
            options.window = window;
            assert_eq!(
                measured(&with(&options, &kept)),
                measured(&options),
                "{window:?}"
            );
        }
        let hits = kept.stats().page_hits;
        let rows = KeptDocument::new(doc.clone(), u64::MAX);
        for window in [
            Some(Window {
                x: 0,
                y: 0,
                width: 1200,
                height: 64,
            }),
            None,
        ] {
            let mut options = options.clone();
            options.window = window;
            assert_eq!(
                measured(&with(&options, &rows)),
                measured(&options),
                "{window:?}"
            );
        }
        let _ = sender.send((hits, rows.stats().page_hits));
    });
    let hits = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("L6 returns within 60 s");
    // The first window's put (it culls and cuts nothing) serves the render without a window;
    // the third window's held area does not contain the first's, and a put without a window
    // serves no window.
    assert_eq!(hits, (1, 0));
}

/// The page of `page_records_follow_the_cut`: fills and one small CMYK image (page pixels
/// 83–112 × 66–95 at 100 ppi).
fn cut_page() -> Arc<Document> {
    cut_page_with("")
}

/// The page of `cut_page` with `more` painted last.
fn cut_page_with(more: &str) -> Arc<Document> {
    // A window that cuts a fill's rows cuts the record too, so both fills lie inside B's rows
    // [60, 120) with a margin (rows 70 to 108 and 80 to 101): A holds them whole and its
    // record's row extent lets B be served.
    let mut pdf = Pdf::new(
        "0 0 144 108",
        &format!(
            "0 0.5 0 0 k 0 30 144 27 re f 0.2 0 0.7 0 k 10 35 50 15 re f \
             q 20 0 0 20 60 40 cm /Im Do Q {more}"
        ),
    );
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8",
        &samples(64, 3),
    )];
    open(pdf.bytes())
}

/// A window of the page of `cut_page` at 100 ppi, in bands.
fn cut_window(x: i32, y: i32, width: u32, height: u32) -> Options {
    let mut options = banded(100);
    options.window = Some(Window {
        x,
        y,
        width,
        height,
    });
    options
}

/// The page of `cut_page`. Windows A and B hold the image's visible area, C cuts through it.
///
#[test]
fn page_records_follow_the_cut() {
    let doc = cut_page();
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let window = cut_window;
    let (a, b, c) = (
        window(60, 50, 80, 80),
        window(70, 60, 60, 60),
        window(90, 50, 80, 80),
    );
    let mut served = Vec::new();
    for options in [&a, &b, &c, &c] {
        let before = kept.stats().page_hits;
        same(&doc, &kept, options).expect("renders");
        served.push(kept.stats().page_hits - before);
    }
    // A window's put that neither culled nor cut serves only windows whose held area contains
    // its own: A's does not serve B, which lies inside it; C's serves C.
    assert_eq!(served, [0, 0, 0, 1], "{:?}", kept.stats());
}

/// `Limits::cut_page_bytes` on the page and windows A and C of `page_records_follow_the_cut`.
/// Under 0, C's cut record is not kept but counted, and C renders as with the default and no
/// store; A, which cuts nothing, is kept; a record kept under the default serves C under 0.
///
#[test]
fn cut_page_bytes_bounds_cut_records() {
    let doc = cut_page();
    let page = doc.page(1).unwrap().unwrap();
    let measured = |options: &Options| format!("{:?}", render_measured(&doc, &page, options));
    let bounded = |options: &Options, bytes| {
        let mut options = options.clone();
        options.limits.cut_page_bytes = bytes;
        options
    };
    let (a, c) = (cut_window(60, 50, 80, 80), cut_window(90, 50, 80, 80));
    let fresh = measured(&c);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    for _ in 0..2 {
        let before = kept.stats();
        assert_eq!(measured(&with(&bounded(&c, 0), &kept)), fresh);
        let after = kept.stats();
        assert_eq!(
            (after.pages, after.cut_pages_dropped, after.page_hits),
            (before.pages, before.cut_pages_dropped + 1, before.page_hits),
            "{after:?}"
        );
    }
    let before = kept.stats();
    same(&doc, &kept, &bounded(&a, 0)).expect("renders");
    let after = kept.stats();
    assert_eq!(
        (after.pages, after.cut_pages_dropped),
        (before.pages + 1, before.cut_pages_dropped),
        "{after:?}"
    );
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    same(&doc, &kept, &c).expect("renders");
    assert_eq!(kept.stats().pages, 1, "{:?}", kept.stats());
    same(&doc, &kept, &bounded(&c, 0)).expect("renders");
    assert_eq!(kept.stats().page_hits, 1, "{:?}", kept.stats());
}

/// A cut record is kept under `cut_page_bytes` equal to the bytes the store charges for it and
/// dropped under one byte less, with a step list whose unused capacity is larger than the
/// record's tables. The charge: what the store holds of window C less what it holds without the
/// record.
#[test]
fn cut_page_bytes_exact() {
    // 5,000 fills of 1 × 1 px inside C's columns and rows.
    let more: String = (0..5000)
        .map(|i| {
            let (x, y) = (66.0 + (i % 70) as f64 * 0.72, 20.0 + (i / 70) as f64 * 0.6);
            format!("{x:.2} {y:.2} 0.72 0.72 re f ")
        })
        .collect();
    let doc = cut_page_with(&more);
    let after = |bytes| {
        let mut c = cut_window(90, 50, 80, 80);
        c.limits.cut_page_bytes = bytes;
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        same(&doc, &kept, &c).expect("renders");
        kept.stats()
    };
    let charge = after(u64::MAX).held - after(0).held;
    for (bytes, facts) in [(charge, (1, 0)), (charge - 1, (0, 1))] {
        let stats = after(bytes);
        assert_eq!(
            (stats.pages, stats.cut_pages_dropped),
            facts,
            "{bytes} of {charge}: {stats:?}"
        );
    }
}

/// A window of the whole page in one default band is served by the record of its first render,
/// also at one thread, on a plain and on a composed page; it is the render without a window, but
/// for `Spent::memory` on the composed page, and serves none. The third page, plain, has objects
/// no window of the page holds, off the page and outside their clip: its record, of this window
/// only, is not bounded by `cut_page_bytes` (D2), and the window reports only what it processed.
///
#[test]
fn whole_window_served() {
    let content = "0 0.5 0 0 k 20 30 120 90 re f 0.2 0 0.7 0 k 60 80 110 100 re f \
                   q 40 0 0 40 90 20 cm /Im Do Q";
    let outside = "300 300 10 10 re f q 10 10 20 20 re W n 100 100 20 20 re f Q ";
    for gs in ["", "/G gs ", outside] {
        let mut pdf = Pdf::new("0 0 200 200", &format!("{gs}{content}"));
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        // The resources alone make a page composed.
        let composed = gs.starts_with("/G");
        if composed {
            pdf.resources += " /ExtGState << /G << /ca 0.5 >> >>";
        }
        pdf.objects = vec![stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8",
            &samples(64, 3),
        )];
        let doc = open(pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let measured = |options: &Options| format!("{:?}", render_measured(&doc, &page, options));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let window = whole_window();
        let (mut one, mut none) = (window.clone(), window.clone());
        one.threads = 1;
        none.window = None;
        let mut hits = Vec::new();
        for options in [&window, &window, &one, &none] {
            let before = kept.stats().page_hits;
            assert_eq!(
                measured(&with(options, &kept)),
                measured(options),
                "{gs:?}, threads {}, {:?}",
                options.threads,
                options.window
            );
            hits.push(kept.stats().page_hits - before);
        }
        let stats = kept.stats();
        assert_eq!(hits, [0, 1, 1, 0], "{gs:?}: {stats:?}");
        assert_eq!(stats.cut_pages_dropped, 0, "{gs:?}: {stats:?}");
        if gs == outside {
            continue;
        }
        let facts = |options: &Options| {
            let mut rendered = render(&doc, &page, options).expect("renders");
            if composed {
                rendered.spent.memory = 0;
            }
            format!(
                "{:?} {:?} {:?}",
                rendered.plates, rendered.warnings, rendered.spent
            )
        };
        assert_eq!(facts(&window), facts(&none), "{gs:?}: a window or none");
    }
}

/// The window of a whole 200 × 200 pt page at 72 ppi: 4 threads and the default bands (one), no
/// cut record kept.
fn whole_window() -> Options {
    let mut options = Options::new(72);
    options.threads = 4;
    options.limits.cut_page_bytes = 0;
    options.window = Some(Window {
        x: 0,
        y: 0,
        width: 200,
        height: 200,
    });
    options
}

/// A 400 × 400 px page covered by one image; the page record of a window of 1/16 of the page is
/// at most 1/4 of the record of the window covering it, per cut loop.
#[test]
fn page_records_by_cut_area() {
    // One sample per pixel, scattered values: the record's commands outweigh its fixed part.
    let side = 400u32;
    let n = (side * side) as usize;
    let scattered = |n: usize, seed: u32| -> Vec<u8> {
        (0..n as u32)
            .map(|i| ((i ^ seed).wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect()
    };
    let image = |extra: &str, data: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {side} /Height {side} \
                 /BitsPerComponent 8 {extra}"
            ),
            data,
        )
    };
    let gray = |seed| scattered(n, seed);
    let cmyk = scattered(n * 4, 7);
    let bits: Vec<u8> = (0..(side / 8 * side))
        .map(|k| (k * 37 % 256) as u8)
        .collect();
    let stencil = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {side} /Height {side} /ImageMask true \
             /BitsPerComponent 1"
        ),
        &bits,
    );
    let cases: Vec<(&str, Vec<Vec<u8>>)> = vec![
        ("rows", vec![image("/ColorSpace /DeviceCMYK", &cmyk)]),
        (
            "own smask",
            vec![
                image("/ColorSpace /DeviceCMYK /SMask 6 0 R", &cmyk),
                image("/ColorSpace /DeviceGray", &gray(9)),
            ],
        ),
        ("stencil", vec![stencil.clone()]),
        (
            "mask stream",
            vec![image("/ColorSpace /DeviceCMYK /Mask 6 0 R", &cmyk), stencil],
        ),
    ];
    for (name, objects) in cases {
        let content = match name {
            "stencil" => "0.3 0 0.8 0 k 400 0 0 400 0 0 cm /Im Do",
            _ => "400 0 0 400 0 0 cm /Im Do",
        };
        let mut pdf = Pdf::new("0 0 400 400", content);
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        pdf.objects = objects;
        let doc = open(pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        let record = |x, y, side| {
            let kept = KeptDocument::new(doc.clone(), u64::MAX);
            let mut whole = Options::new(72);
            whole.threads = 1;
            render(&doc, &page, &with(&whole, &kept)).expect("renders");
            let before = kept.stats();
            assert_eq!(before.pages, 0, "{name}: {before:?}");
            let mut options = banded(72);
            // One census record for both renders: `band_rows` is in its key. A window render takes the
            // fill list at any value.
            options.band_rows = whole.band_rows;
            options.window = Some(Window {
                x,
                y,
                width: side,
                height: side,
            });
            render(&doc, &page, &with(&options, &kept)).expect("renders");
            let after = kept.stats();
            assert_eq!(after.pages, 1, "{name}: {after:?}");
            after.held - before.held
        };
        let (small, full) = (record(150, 150, 100), record(0, 0, 400));
        assert!(small * 4 <= full, "{name}: {small} B against {full} B");
    }
}

/// W1 holds only A's first rows; W2 holds A's last quarter of rows (past its fifth point) and C's
/// last rows, not B. The store's limit lies below every Flate image's record (A's `/SMask`'s 2
/// MiB): it keeps the indexes, the page record and the links. Every render equals the same render
/// without a store.
///
///
///
///
///
///
///
#[test]
fn flate_index_serves_windows() {
    let w = 1024usize;
    let tagged = |rows: usize, seed: usize| -> Vec<u8> {
        (0..rows)
            .flat_map(|r| {
                let tag = if r % 2 == 0 { 2 } else { 4 };
                std::iter::once(tag)
                    .chain((0..w).map(move |i| ((r * 11 + i * 5 + seed) % 253) as u8))
            })
            .collect()
    };
    let a: Vec<u8> = (0..2048usize)
        .flat_map(|r| (0..w * 4).map(move |i| ((r * 7 + i * 13) % 251) as u8))
        .collect();
    let b: Vec<u8> = (0..700usize)
        .flat_map(|r| (0..w * 3).map(move |i| ((r * 3 + i * 17) % 249) as u8))
        .collect();
    let c = tagged(2100, 5);
    let png = format!(
        "/Filter /FlateDecode /DecodeParms << /Predictor 15 /Columns {w} /Colors 1 \
         /BitsPerComponent 8 >>"
    );
    let image = |height: u32, rest: &str| {
        format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {height} /BitsPerComponent 8 {rest}"
        )
    };
    let mut pdf = Pdf::new(
        "0 0 300 600",
        "q 200 0 0 600 0 0 cm /A Do Q q 80 0 0 80 210 500 cm /B Do Q \
         q 80 0 0 100 210 20 cm /C Do Q",
    );
    pdf.resources = "/XObject << /A 5 0 R /B 7 0 R /C 9 0 R >>".into();
    pdf.objects = vec![
        stream(
            &image(
                2048,
                "/ColorSpace /DeviceCMYK /SMask 6 0 R /Filter /FlateDecode",
            ),
            &zlib(&a),
        ),
        stream(
            &image(2048, &format!("/ColorSpace /DeviceGray {png}")),
            &zlib(&tagged(2048, 1)),
        ),
        stream(
            &image(700, "/ColorSpace [/ICCBased 8 0 R] /Filter /FlateDecode"),
            &zlib(&b),
        ),
        stream("/N 3 /Alternate /DeviceRGB", b"not a profile"),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
             /ColorSpace /DeviceCMYK /SMask 10 0 R",
            &[30, 160, 90, 10],
        ),
        stream(
            &image(2100, &format!("/ColorSpace /DeviceGray {png}")),
            &zlib(&c[..c.len() - 500]),
        ),
    ];
    let bytes = pdf.bytes();
    let (fresh, doc) = (open(bytes.clone()), open(bytes));
    let kept = KeptDocument::new(doc.clone(), (2 << 20) - 1);
    let window = |y, width, height| {
        let mut options = banded(36);
        options.window = Some(Window {
            x: 0,
            y,
            width,
            height,
        });
        options
    };
    let (w1, w2) = (window(0, 100, 30), window(250, 150, 50));
    // Below A's charge (8 MiB) whichever of A and its `/SMask` is drawn first.
    let mut refused = w2.clone();
    refused.limits.image_work = (8 << 20) - 1;
    let check = |options: &Options| {
        let page = fresh.page(1).unwrap().unwrap();
        let alone = render(&fresh, &page, options);
        let page = doc.page(1).unwrap().unwrap();
        let served = render(&doc, &page, &with(options, &kept));
        assert_eq!(view(&served), view(&alone), "kept ≠ fresh");
        assert_eq!(
            format!("{:?}", doc.repair_warnings()),
            format!("{:?}", fresh.repair_warnings())
        );
    };
    check(&w1);
    let first = kept.stats();
    assert!(
        first.evicted == 0 && first.pages == 1 && first.resumed == 0,
        "{first:?}"
    );
    check(&w2);
    let second = kept.stats();
    // A and its `/SMask`.
    //
    assert_eq!((second.resumed, second.images), (2, 0), "{second:?}");
    // W2's lookups (the page record, five image records, the links) equal those of W2 on a store
    // that holds every record, after W1: there no record misses, so no index is looked up. (W1's
    // own step makes the same index lookups as W2, each after a record miss, so it would not show
    // one counted.)
    let lookups = |stats: &ifpdf_render::KeptStats| stats.hits + stats.misses;
    let whole = KeptDocument::new(doc.clone(), u64::MAX);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, &with(&w1, &whole)).expect("renders");
    let before = whole.stats();
    render(&doc, &page, &with(&w2, &whole)).expect("renders");
    let after = whole.stats();
    assert_eq!(after.resumed, 0, "{after:?}");
    assert_eq!(
        lookups(&second) - lookups(&first),
        lookups(&after) - lookups(&before),
        "{first:?} {second:?} {before:?} {after:?}"
    );
    check(&refused);
}

/// A Flate DeviceGray image of 1024 × 2048 in stored blocks, `/Intent /Perceptual`, white except
/// 128 in the first column of its last 8 rows (under `/Perceptual` every tone but white raises the
/// K = 1 − g mark), drawn onto the plates of the CMYK device: a valued draw, cut with the values
/// pass. The store's limit lies below its record (2 MiB): it keeps the index, not the record. The
/// page at 71 ppi builds the index; at 72 ppi, where no page record serves them, a window missing
/// the image, then one over its top rows (after the second, a page record of its cut could serve
/// the first). Each served window equals the same window without a store, and the page at 72 ppi
/// holds the mark.
///
#[test]
fn flate_index_valued_draw() {
    let w = 1024usize;
    let mut gray = vec![255u8; w * 2048];
    for r in 2040..2048 {
        gray[r * w] = 128;
    }
    let mut pdf = Pdf::new("0 0 700 300", "q 600 0 0 300 0 0 cm /A Do Q");
    pdf.resources = "/XObject << /A 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 1024 /Height 2048 /BitsPerComponent 8 \
         /ColorSpace /DeviceGray /Intent /Perceptual /Filter /FlateDecode",
        &zlib(&gray),
    )];
    let bytes = pdf.bytes();
    let (fresh, doc) = (open(bytes.clone()), open(bytes));
    let kept = KeptDocument::new(doc.clone(), (2 << 20) - 1);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, &with(&Options::new(71), &kept)).expect("renders");
    let alone_page = fresh.page(1).unwrap().unwrap();
    let whole = render(&fresh, &alone_page, &Options::new(72)).expect("renders");
    let notes = format!(
        "{:?}\n{:?}\n{:?}",
        whole.warnings, whole.repairs, whole.skipped
    );
    assert!(notes.contains("1 − g"), "the page holds no 1 − g: {notes}");
    for (x, y, width, height) in [(620, 0, 60, 60), (0, 0, 600, 30)] {
        let mut options = Options::new(72);
        options.window = Some(Window {
            x,
            y,
            width,
            height,
        });
        let alone = render(&fresh, &alone_page, &options);
        let served = render(&doc, &page, &with(&options, &kept));
        assert_eq!(view(&served), view(&alone), "kept ≠ fresh at ({x}, {y})");
    }
}

/// A Gray image whose `/Height` (10^9) far exceeds its data (64 KiB of stored Flate blocks, one
/// byte a row) keeps its index; a later window served from it looks only at the rows the data hold
/// (counted by the store's test hook, not timed: a scan of every `/Height` row looks at 10^9) and
/// equals the fresh W2. The Gray image is the `/SMask` of a 1 × 1 DeviceCMYK image (the mask's
/// gray: a plain draw; onto the plates it is valued and decodes in full).
///
#[test]
fn forged_height_served_by_data_rows() {
    // One byte a row (`/Width 1`, 8 bits, one component): the data hold `data.len()` rows.
    let data = samples(64 << 10, 3);
    let mut pdf = Pdf::new("0 0 300 600", "q 300 0 0 600 0 0 cm /A Do Q");
    pdf.resources = "/XObject << /A 5 0 R >>".into();
    pdf.objects = vec![
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
             /ColorSpace /DeviceCMYK /SMask 6 0 R",
            &[30, 160, 90, 10],
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1000000000 /BitsPerComponent 8 \
             /ColorSpace /DeviceGray /Filter /FlateDecode",
            &zlib(&data),
        ),
    ];
    let bytes = pdf.bytes();
    let (fresh, doc) = (open(bytes.clone()), open(bytes));
    // W2 at another resolution, so that it misses W1's page record.
    let window = |ppi, y, width, height| {
        let mut options = Options::new(ppi);
        options.window = Some(Window {
            x: 0,
            y,
            width,
            height,
        });
        options
    };
    let (w1, w2) = (window(36, 0, 100, 30), window(37, 250, 150, 50));
    let kept = KeptDocument::new(doc.clone(), 64 << 20);
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, &with(&w1, &kept)).expect("renders");
    let alone = render(&fresh, &fresh.page(1).unwrap().unwrap(), &w2);
    let before = kept.scanned_rows();
    let served = render(&doc, &page, &with(&w2, &kept));
    assert_eq!(view(&served), view(&alone), "kept ≠ fresh");
    assert_eq!(kept.stats().resumed, 1, "{:?}", kept.stats());
    assert_eq!(kept.scanned_rows() - before, data.len() as u64);
}

/// An operator whose state the device does not read keeps none, and a run of them is one call of
/// the prepared page: 2,000 `w`, `J`, `gs` and `cm` each between two fills hold what one of each
/// does.
#[test]
fn quiet_operators_kept() {
    let held = |count: usize| {
        let quiet = "2 w 1 J /G gs 1 0 0 1 0 0 cm ".repeat(count);
        let content = format!("0 1 0 0 k 0 0 9 9 re f {quiet}1 0 0 0 k 20 40 9 9 re f");
        let mut pdf = Pdf::new("0 0 72 72", &content);
        pdf.resources = "/ExtGState << /G << /LW 3 >> >>".into();
        let doc = open(pdf.bytes());
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let mut options = Options::new(72);
        options.window = Some(ifpdf_render::Window {
            x: 0,
            y: 0,
            width: 72,
            height: 20,
        });
        same(&doc, &kept, &options).expect("the window renders");
        kept.stats().prepared_held
    };
    // A window render puts a prepared page again.
    let one = held(1);
    assert!(one > 0);
    assert_eq!(held(2000), one);
}

/// T1's pages: page 1 draws two image XObjects (objects 7 and 8) of equal Flate data and equal
/// defined entries, each with its own private key value and its own `/SMask` (objects 9 and 10)
/// of equal content, whose private keys differ too; page 2, the twin, draws object 7 twice at the
/// same places.
fn equal_contents_pages() -> Arc<Document> {
    let side = 64usize;
    let gray = "/Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray \
                /BitsPerComponent 8 /Filter /FlateDecode";
    let image = zlib(&samples(side * side, 11));
    let mask = zlib(&samples(side * side, 29));
    let page = |contents: u32, second: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Resources << /XObject << /A 7 0 \
             R /B {second} 0 R >> >> /Contents {contents} 0 R >>"
        )
        .into_bytes()
    };
    let draws = b"q 36 0 0 36 0 0 cm /A Do Q q 36 0 0 36 36 0 cm /B Do Q";
    open(file_of(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        page(5, 8),
        page(6, 7),
        stream("", draws),
        stream("", draws),
        stream(&format!("{gray} /SMask 9 0 R /XPrivate (first)"), &image),
        stream(&format!("{gray} /SMask 10 0 R /XPrivate (second)"), &image),
        stream(&format!("{gray} /XPrivate (first mask)"), &mask),
        stream(&format!("{gray} /XPrivate (second mask)"), &mask),
    ]))
}

/// Images of one content in two objects share one record. (a) The kept render equals fresh. (b)
/// One thread, a fresh store each: the actual `image_work` and the store's `items` of page 1
/// equal those of its twin, which draws one object twice. (c) A second render of page 1 through
/// the same store hashes nothing.
#[test]
fn equal_contents_share_one_record() {
    let doc = equal_contents_pages();
    let mut options = Options::new(72);
    options.threads = 1;
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    same(&doc, &kept, &options).expect("renders");
    let measured = |number: usize, kept: &KeptDocument| {
        let page = doc.page(number).unwrap().unwrap();
        let (result, actual, _) =
            render_rows_measured(&doc, &page, &with(&options, kept), &mut |_, _| Ok(()));
        result.expect("renders");
        (actual.image_work, kept.stats())
    };
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let (work, stats) = measured(1, &kept);
    let twin = KeptDocument::new(doc.clone(), u64::MAX);
    let (twin_work, twin_stats) = measured(2, &twin);
    assert_eq!(
        (work, stats.items),
        (twin_work, twin_stats.items),
        "{stats:?}\n{twin_stats:?}"
    );
    let (_, again) = measured(1, &kept);
    assert_eq!(again.key_bytes, stats.key_bytes, "{again:?}");
}

/// The hook of T1: the bytes `write_to` gives, by key; the puts and the rejects (no part counts the
/// gets per key any more). Each `get` and `put` reads the stats of the store it serves, so a call
/// made under the store's lock hangs (the watchdog of [`watched`]).
#[derive(Default)]
struct Records {
    map: std::sync::Mutex<std::collections::HashMap<ifpdf_render::RecordKey, Vec<u8>>>,
    puts: std::sync::Mutex<Vec<ifpdf_render::RecordKey>>,
    rejects: std::sync::Mutex<Vec<(ifpdf_render::RecordKey, ifpdf_render::Rejected)>>,
    serving: std::sync::Mutex<Option<KeptDocument>>,
}

type RecordMap = std::collections::HashMap<ifpdf_render::RecordKey, Vec<u8>>;

impl Records {
    fn of(map: RecordMap) -> Arc<Records> {
        Arc::new(Records {
            map: std::sync::Mutex::new(map),
            ..Records::default()
        })
    }

    /// A store of `doc` with this hook, the one its calls read.
    fn store(self: &Arc<Self>, doc: &Arc<Document>, limit: u64) -> KeptDocument {
        let kept = KeptDocument::with_records(doc.clone(), limit, self.clone());
        *self.serving.lock().unwrap() = Some(kept.clone());
        kept
    }

    fn look(&self) {
        if let Some(kept) = self.serving.lock().unwrap().as_ref() {
            let _ = kept.stats();
        }
    }

    fn map(&self) -> RecordMap {
        self.map.lock().unwrap().clone()
    }

    fn puts(&self) -> Vec<ifpdf_render::RecordKey> {
        self.puts.lock().unwrap().clone()
    }

    fn rejects(&self) -> Vec<(ifpdf_render::RecordKey, ifpdf_render::Rejected)> {
        self.rejects.lock().unwrap().clone()
    }

    /// Ends the cycle hook → store → hook.
    fn done(&self) {
        *self.serving.lock().unwrap() = None;
    }
}

impl ifpdf_render::ImageRecords for Records {
    fn get(&self, key: &ifpdf_render::RecordKey) -> Option<Box<dyn AsRef<[u8]> + Send + Sync>> {
        self.look();
        let bytes = self.map.lock().unwrap().get(key)?.clone();
        Some(Box::new(bytes))
    }

    fn put(&self, key: &ifpdf_render::RecordKey, record: ifpdf_render::ImageRecord) {
        self.look();
        let mut bytes = Vec::new();
        record.write_to(&mut bytes).expect("written");
        assert_eq!(bytes.len() as u64, record.size());
        self.puts.lock().unwrap().push(*key);
        self.map.lock().unwrap().insert(*key, bytes);
    }

    fn reject(&self, key: &ifpdf_render::RecordKey, reason: ifpdf_render::Rejected) {
        self.rejects.lock().unwrap().push((*key, reason));
    }
}

/// `run` on another thread, within 10 s.
fn watched<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(run());
    });
    rx.recv_timeout(Duration::from_secs(10))
        .expect("the render ends within 10 s (a hook called under the store's lock hangs)")
}

/// [`same`] under the watchdog.
fn same_watched(doc: &Arc<Document>, kept: &KeptDocument, options: &Options) -> Outcome {
    let (doc, kept, options) = (doc.clone(), kept.clone(), options.clone());
    watched(move || same(&doc, &kept, &options))
}

/// The kept render alone, under the watchdog.
fn kept_watched(doc: &Arc<Document>, kept: &KeptDocument, options: &Options) -> Outcome {
    let (doc, options) = (doc.clone(), with(options, kept));
    watched(move || render(&doc, &doc.page(1).unwrap().unwrap(), &options))
}

/// The rows' bytes of a record (the head's length at bytes 12..16, a 4-byte trailer).
///
fn record_rows(bytes: &[u8]) -> usize {
    let head = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    bytes.len() - head - 4
}

/// T1's page, 144 × 432 pt, in draw order: `W`, an 8 × 16 Flate gray image whose decode warns (top
/// left); `V`, an object of `W`'s content (top right); `D`, a DCT image (below them); `S`, a Flate
/// CMYK image with a Flate `/SMask` (bottom left); `I`, a Flate `ICCBased` `/N 3` image without
/// `/Decode` (bottom right). With the DCT image's size.
fn records_page() -> (Vec<u8>, (u32, u32)) {
    let jpeg = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/dct_rgb_restart_444.jpg"
    ))
    .unwrap();
    let (w, h) = jpeg_size(&jpeg);
    let mut pdf = Pdf::new(
        "0 0 144 432",
        "q 72 0 0 72 0 350 cm /W Do Q q 72 0 0 72 72 350 cm /V Do Q \
         q 72 0 0 36 0 300 cm /D Do Q q 72 0 0 72 0 0 cm /S Do Q q 72 0 0 72 72 0 cm /I Do Q",
    );
    pdf.resources = "/XObject << /W 5 0 R /V 6 0 R /D 7 0 R /S 8 0 R /I 9 0 R >>".into();
    let warns = || {
        stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 16 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /FlateDecode",
            &zlib(&samples(8 * 16 + 16, 1)),
        )
    };
    pdf.objects = vec![
        warns(),
        warns(),
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /Filter /DCTDecode"
            ),
            &jpeg,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8 /SMask 10 0 R /Filter /FlateDecode",
            &zlib(&samples(16 * 16 * 4, 5)),
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace [/ICCBased 11 0 R] \
             /BitsPerComponent 8 /Filter /FlateDecode",
            &zlib(&samples(16 * 16 * 3, 3)),
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /FlateDecode",
            &zlib(&samples(256, 9)),
        ),
        stream("/N 3", WIDE),
    ];
    (pdf.bytes(), (w, h))
}

/// Renders through the hook of image records equal fresh ones; a reopened document reads every
/// record and decodes nothing; a stopped decode offers nothing; a damaged or misplaced record is
/// rejected and decoded again; a draw a prepared page answers reads no record. A window render
/// puts no prepared page, so (f) holds that none is put or serves.
#[test]
fn records_render_as_fresh() {
    let (bytes, (w, h)) = records_page();
    let mut options = Options::new(72);
    options.threads = 1;

    // (a) Store A with hook H: five contents of six draws offered, the two equal objects one key.
    let doc_a = open(bytes.clone());
    let hook = Arc::new(Records::default());
    let a = hook.store(&doc_a, u64::MAX);
    same_watched(&doc_a, &a, &options).expect("renders");
    let puts = hook.puts();
    let records = hook.map();
    assert!(puts.len() >= 5, "{puts:?}");
    assert_eq!(records.len(), 5, "six draws, five contents");
    assert_eq!(a.stats().records_put, puts.len() as u64);
    // `W`'s record by its rows (8 × 16; the others 16 × 16 × n), the DCT image's by its size.
    let by_rows = |rows: usize| {
        let found: Vec<_> = records
            .iter()
            .filter(|(_, bytes)| record_rows(bytes) == rows)
            .map(|(key, _)| *key)
            .collect();
        assert_eq!(found.len(), 1, "one record of {rows} row bytes");
        found[0]
    };
    // Both images have a record ((f) no longer counts their gets).
    by_rows(8 * 16);
    by_rows((w * 3 * h) as usize);

    // (b) A new document of the same bytes, store B with H: every record read, none decoded.
    let doc_b = open(bytes.clone());
    let b = hook.store(&doc_b, u64::MAX);
    same_watched(&doc_b, &b, &options).expect("renders");
    let s = b.stats();
    assert_eq!(
        (s.records_read, s.records_put, s.records_rejected),
        (records.len() as u64, 0, 0),
        "{s:?}"
    );
    let lengths: u64 = records.values().map(|r| r.len() as u64).sum();
    assert!(s.held >= lengths, "held {} < records {lengths}", s.held);
    // A read record is charged its buffer (head, rows, trailer) and its notes; a decoded one its
    // row chunks as allocator blocks (at most twice the rows) and its notes. So B, beside a store
    // without a hook that decoded the page (the same tables and links), passes it less the rows;
    // a read record charged 0 leaves B at most at that store less the rows.
    let doc_p = open(bytes.clone());
    let p = KeptDocument::new(doc_p.clone(), u64::MAX);
    kept_watched(&doc_p, &p, &options).expect("renders");
    let rows: u64 = records.values().map(|r| record_rows(r) as u64).sum();
    assert!(
        s.held + rows > p.stats().held,
        "B {} + rows {rows} ≤ decoded {}",
        s.held,
        p.stats().held
    );
    let actual = |doc: &Arc<Document>, kept: &KeptDocument| {
        let (doc, options) = (doc.clone(), with(&options, kept));
        watched(move || {
            let page = doc.page(1).unwrap().unwrap();
            render_rows_measured(&doc, &page, &options, &mut |_, _| Ok(())).1
        })
    };
    let (from_b, from_a) = (actual(&doc_b, &b), actual(&doc_a, &a));
    assert_eq!(from_b.image_work, from_a.image_work, "B serves as A");

    // (c) A limit that stops `W`'s decode inside its rows: the refusal of a fresh render, nothing
    // offered.
    let mut alone = Pdf::new("0 0 144 432", "q 72 0 0 72 0 350 cm /W Do Q");
    alone.resources = "/XObject << /W 5 0 R >>".into();
    alone.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 16 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /FlateDecode",
        &zlib(&samples(8 * 16 + 16, 1)),
    )];
    let least_work = least(&open(alone.bytes()), &options, |o, v| {
        o.limits.image_work = v
    });
    let mut short = options.clone();
    short.limits.image_work = least_work / 2;
    let doc_c = open(bytes.clone());
    let empty = Arc::new(Records::default());
    let c = empty.store(&doc_c, u64::MAX);
    let refused = same_watched(&doc_c, &c, &short);
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!((empty.puts().len(), c.stats().records_put), (0, 0));
    empty.done();

    // (d) Every record with one row byte flipped: rejected for its checksum, decoded, offered.
    let flipped: RecordMap = records
        .iter()
        .map(|(key, bytes)| {
            let mut bytes = bytes.clone();
            let first_row = bytes.len() - record_rows(&bytes) - 4;
            bytes[first_row] ^= 0x01;
            (*key, bytes)
        })
        .collect();
    let damaged = Records::of(flipped);
    let doc_d = open(bytes.clone());
    let d = damaged.store(&doc_d, u64::MAX);
    same_watched(&doc_d, &d, &options).expect("renders");
    let rejects = damaged.rejects();
    assert_eq!(rejects.len(), records.len(), "{rejects:?}");
    assert!(
        rejects
            .iter()
            .all(|(key, why)| records.contains_key(key) && *why == ifpdf_render::Rejected::Checksum),
        "{rejects:?}"
    );
    assert_eq!(damaged.puts().len(), records.len());
    damaged.done();

    // (e) Each record under another record's key: rejected for its key.
    let keys: Vec<ifpdf_render::RecordKey> = records.keys().copied().collect();
    let swapped: RecordMap = keys
        .iter()
        .enumerate()
        .map(|(i, key)| (*key, records[&keys[(i + 1) % keys.len()]].clone()))
        .collect();
    let misplaced = Records::of(swapped);
    let doc_e = open(bytes.clone());
    let e = misplaced.store(&doc_e, u64::MAX);
    same_watched(&doc_e, &e, &options).expect("renders");
    let rejects = misplaced.rejects();
    assert_eq!(rejects.len(), records.len(), "{rejects:?}");
    assert!(
        rejects
            .iter()
            .all(|(_, why)| *why == ifpdf_render::Rejected::Key),
        "{rejects:?}"
    );
    misplaced.done();

    // (f) A window over `S` and `I` only prepares the page; a second window over part of them,
    // which the first one's page record does not serve, is served by the prepared page with no
    // image record in memory: the DCT image's window miss asks, `W`'s answered draw does not.
    // No prepared page is put under a window, so this part holds that none is.
    let mut window = options.clone();
    window.band_rows = 16;
    window.window = Some(Window {
        x: 0,
        y: 350,
        width: 144,
        height: 82,
    });
    let doc_g = open(bytes.clone());
    let probe = KeptDocument::new(doc_g.clone(), u64::MAX);
    kept_watched(&doc_g, &probe, &window).expect("renders");
    // The window puts a prepared page that keeps no record, so no draw is answered by one;
    // the second window, whose held area does not hold the first's, is served by it and
    // equals its fresh render.
    assert_eq!(probe.stats().prepared, 1, "{:?}", probe.stats());
    let mut part = window.clone();
    part.window = Some(Window {
        x: 0,
        y: 400,
        width: 144,
        height: 32,
    });
    let (doc, kept, options) = (doc_g.clone(), probe.clone(), part.clone());
    watched(move || {
        let page = doc.page(1).unwrap().unwrap();
        let fresh = render(&doc, &page, &options).expect("renders");
        let served = render(&doc, &page, &with(&options, &kept)).expect("renders");
        assert_eq!(format!("{served:?}"), format!("{fresh:?}"), "kept ≠ fresh");
    });
    let after = probe.stats();
    assert_eq!((after.prepared, after.prepared_hits), (1, 1), "{after:?}");
    hook.done();
}

/// A page record of text in a font with an unknown `/Encoding` name holds the stand-in, as a
/// render without a record. Catches the recorder answering for itself, not for its device.
#[test]
fn unknown_cmap_is_recorded_as_drawn() {
    let mut pdf = Pdf::new("0 0 144 144", "BT /U 48 Tf 20 60 Td (HI) Tj ET");
    pdf.resources = "/Font << /U << /Type /Font /Subtype /Type0 /BaseFont /PdfeTest \
                     /Encoding /Foo-H /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 \
                     /BaseFont /PdfeTest /CIDSystemInfo << /Registry (Adobe) \
                     /Ordering (Identity) /Supplement 0 >> >>] >> >>"
        .into();
    let doc = open(pdf.bytes());
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let mut options = banded(72);
    options.window = Some(Window {
        x: 0,
        y: 0,
        width: 100,
        height: 144,
    });
    let served = same(&doc, &kept, &options).expect("renders");
    assert_eq!(kept.stats().pages, 1, "{:?}", kept.stats());
    assert!(served.omitted.is_empty(), "{:?}", served.omitted);
}

/// The tint check's state passes from a kept census to the page run. `N` Separation spaces, each
/// over a type 4 function of its own that does not parse, `l` bytes long. A parse needs
/// `color.cache` to hold a function's own size first, and a broken function counts 64 bytes in it:
/// `cache` holds `N` - 1 of them, so each pass over the page parses all `N` again and spends `N`
/// `l` of `color.decoded`. Half an `l` short of two passes, the page run of a fresh render is over
/// the budget at the last space and does not skip its `cs`; half an `l` above them both runs parse
/// all, and a state shared with the first call, not copied, would be spent at the second.
///
#[test]
fn census_state_reaches_the_page_run() {
    const N: usize = 8;
    let l = 1000usize;
    let program = format!("{{ nosuch{} }}", " ".repeat(l - "{ nosuch }".len()));
    assert_eq!(program.len(), l);
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    );
    let content: String = (0..N)
        .map(|k| format!("0 {} 0 0 k /S{k} cs {} 5 6 20 re f ", k % 2, 2 + 8 * k))
        .collect();
    let mut pdf = Pdf::new("0 0 72 72", &content);
    let spaces: String = (0..N)
        .map(|k| format!("/S{k} [/Separation /Ink{k} /DeviceCMYK {} 0 R] ", 5 + k))
        .collect();
    pdf.resources = format!("/ColorSpace << {spaces}>>");
    pdf.objects = vec![function; N];
    let doc = open(pdf.bytes());
    for (decoded, skipped) in [(l * (4 * N - 1) / 2, N - 1), (l * (4 * N + 1) / 2, N)] {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        for ppi in [72, 144] {
            let mut options = Options::new(ppi);
            options.color.cache = 64 * N - 1;
            options.color.decoded = decoded;
            let told = same(&doc, &kept, &options).expect("renders").repairs;
            let notes = (told.iter())
                .filter(|note| note.text.starts_with("cs: tint function does not parse"))
                .count();
            assert_eq!(notes, skipped, "decoded {decoded}, {ppi} ppi: {told:?}");
        }
        let stats = kept.stats();
        assert_eq!(stats.census_hits, 1, "decoded {decoded}: {stats:?}");
    }
}

/// The census of a page is kept across resolutions. (a) One record serves another level, a rough
/// window at a third one and equal axes of `resolution`, but not unequal ones. (b) An OCG whose
/// `/Intent` refers to a missing object: the note of its first read is the census's, which a
/// render drops. (c) A valid `/FixedPrint`, placed through the device matrix, and (d) the stop
/// variant keep no record.
#[test]
fn census_record_across_levels() {
    let levels = |doc: &Arc<Document>| {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        for ppi in [72, 144] {
            same(doc, &kept, &Options::new(ppi)).expect("renders");
        }
        kept
    };
    let doc = spot_page();
    let kept = levels(&doc);
    let stats = kept.stats();
    assert_eq!((stats.census, stats.census_hits), (1, 1), "(a) {stats:?}");
    let mut rough = Options::new(216);
    rough.rough_window = true;
    rough.window = Some(Window {
        x: 20,
        y: 20,
        width: 60,
        height: 60,
    });
    same(&doc, &kept, &rough).expect("renders");
    assert_eq!(kept.stats().census_hits, 2, "(a) {:?}", kept.stats());
    for (axes, hits) in [([72.0, 72.0], 3), ([144.0, 144.0], 4), ([72.0, 144.0], 4)] {
        let mut options = Options::new(72);
        options.resolution = Some(axes);
        same(&doc, &kept, &options).expect("renders");
        assert_eq!(
            kept.stats().census_hits,
            hits,
            "(a) {axes:?}: {:?}",
            kept.stats()
        );
    }

    let mut pdf = Pdf::new("0 0 72 72", "/OC /M BDC 0 1 0 0 k 5 5 20 20 re f EMC");
    pdf.resources = "/Properties << /M 5 0 R >>".into();
    pdf.objects = vec![b"<< /Type /OCG /Name (M) /Intent 99 0 R >>".to_vec()];
    pdf.catalog = " /OCProperties << /OCGs [5 0 R] /D << >> >>".into();
    let stats = levels(&open(pdf.bytes())).stats();
    assert_eq!(stats.census_hits, 1, "(b) {stats:?}");

    let mut pdf = Pdf::new("0 0 72 72", "0 1 0 0 k 5 5 20 20 re f");
    pdf.page += " /Annots [5 0 R]";
    pdf.objects = vec![
        b"<< /Type /Annot /Subtype /Watermark /F 4 /Rect [10 10 30 30] /AP << /N 6 0 R >> \
          /FixedPrint << /Type /FixedPrint /H 0.5 /V 0.5 >> >>"
            .to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
            b"1 0 0 0 k 0 0 20 20 re f",
        ),
    ];
    let fixed = open(pdf.bytes());
    let page = fixed.page(1).unwrap().unwrap();
    let drawn = render(&fixed, &page, &Options::new(72)).expect("renders");
    assert!(view(&Ok(drawn)).contains("/FixedPrint"), "(c) not placed");
    let stats = levels(&fixed).stats();
    assert_eq!(stats.census, 0, "(c) {stats:?}");

    let bytes = spot_page_bytes();
    let stop =
        Document::open_gs_reading_stop(Bytes::from(bytes), &Limits::default(), Repair::off());
    let stats = levels(&Arc::new(stop.expect("the file opens"))).stats();
    assert_eq!(stats.census, 0, "(d) {stats:?}");
}

/// Paints left out by name, through a store. A knockout group whose topmost element, in a spot
/// colour nothing else uses, is named; an isolated group whose one element, an image, is named by
/// its `Do`; an image that stays. A set makes a page record of its own, equal sets one, and the ink
/// list serves them all. The names count against the store's limit, once for a page record and a
/// prepared page of one set.
#[test]
fn left_out_paints_and_the_store() {
    const PAGE: &str = "0.2 0 0.4 0 k 0 0 72 72 re f /Kn Do /Is Do q 20 0 0 20 48 48 cm /Im Do Q";
    let (spot, image) = (
        "40 0 0 40 10 10 cm 0 0 1 1 re f",
        "30 0 0 30 36 4 cm /Im Do",
    );
    let knockout = |spot: &str| format!("0 0.5 0 0 k 4 4 40 40 re f /S cs 0.7 scn q {spot} Q");
    let isolated = |image: &str| format!("q {image} Q");
    let page_of = |spot: &str, image: &str| {
        let group = |more: &str, content: String| {
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 72 72] /Resources 7 0 R \
                     /Group << /S /Transparency {more} >>"
                ),
                content.as_bytes(),
            )
        };
        let picture = |seed: u8| {
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceCMYK \
                 /BitsPerComponent 8",
                &samples(64, seed),
            )
        };
        let mut pdf = Pdf::new("0 0 72 72", PAGE);
        pdf.resources = "/XObject << /Kn 5 0 R /Is 6 0 R /Im 9 0 R >>".into();
        pdf.objects = vec![
            group("/K true", knockout(spot)),
            group("/I true", isolated(image)),
            b"<< /ColorSpace << /S [/Separation /Varnish /DeviceCMYK << /FunctionType 2 \
              /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> /XObject << /Im 8 0 R >> >>"
                .to_vec(),
            picture(3),
            picture(5),
        ];
        open(pdf.bytes())
    };
    // The span of `operator`, the last such text of `content`.
    let span = |stream: StreamRef, content: &str, operator: &str| {
        let at = content.rfind(operator).expect("the operator") as u64;
        let pos = |offset| Pos { stream, offset };
        Span {
            from: pos(at),
            to: pos(at + operator.len() as u64),
        }
    };
    let contents = StreamRef::Contents {
        part: 0,
        id: ObjId::new(4, 0),
    };
    let named = |form: &str, id: u32, content: String, operator: &str| PaintName {
        annotation: None,
        within: vec![span(contents, PAGE, form)],
        operator: span(StreamRef::Object(ObjId::new(id, 0)), &content, operator),
    };
    let spot_name = named("/Kn Do", 5, knockout(spot), "f");
    let image_name = named("/Is Do", 6, isolated(image), "/Im Do");
    // 10,000 names of an annotation the page lacks.
    let strangers = |annotation: usize| {
        (0..10_000).map(move |k| PaintName {
            annotation: Some(annotation),
            within: Vec::new(),
            operator: Span {
                from: Pos {
                    stream: contents,
                    offset: k,
                },
                to: Pos {
                    stream: contents,
                    offset: k + 1,
                },
            },
        })
    };
    let two = || [spot_name.clone(), image_name.clone()];
    let set = |names: PaintNames| {
        let mut options = banded(72);
        options.left_out = names;
        options
    };

    let doc = page_of(spot, image);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let whole = same(&doc, &kept, &banded(72)).expect("renders");
    let first = kept.stats();
    let without = same(&doc, &kept, &set(two().into_iter().collect())).expect("renders");
    let second = kept.stats();
    assert_eq!(
        (
            second.census_hits - first.census_hits,
            second.image_misses - first.image_misses,
            second.page_hits - first.page_hits,
        ),
        (1, 0, 0),
        "{second:?}"
    );
    let off = |paint: &str| format!("200 200 9 9 re W n {paint}");
    let twin = page_of(&off(spot), &off(image));
    let page = twin.page(1).unwrap().unwrap();
    let twin = render(&twin, &page, &banded(72)).expect("renders");
    assert!(without.plates == twin.plates, "not the twin's plates");
    let ink = |rendered: &ifpdf_render::Rendered| {
        let planes = &rendered.plates.planes;
        let plane = planes
            .iter()
            .find(|plane| plane.name.as_bytes() == b"Varnish");
        match &plane.expect("the spot's plate").samples {
            Samples::U8(samples) => samples.iter().any(|&s| s > 0),
            Samples::U16(samples) => samples.iter().any(|&s| s > 0),
        }
    };
    assert_eq!((ink(&whole), ink(&without)), (true, false));

    let again = same(&doc, &kept, &banded(72)).expect("renders");
    assert!(again.plates == whole.plates, "a set is left behind");
    assert_eq!(kept.stats().page_hits, second.page_hits + 1);
    let [a, b] = two();
    let turned = set([b.clone(), a, b].into_iter().collect());
    same(&doc, &kept, &turned).expect("renders");
    assert_eq!(kept.stats().page_hits, second.page_hits + 2);

    let bytes = 10_000 * size_of::<PaintName>() as u64;
    let many = set(two().into_iter().chain(strangers(7)).collect());
    same(&doc, &kept, &many).expect("renders");
    let fifth = kept.stats();
    assert!(fifth.held >= second.held + bytes, "{second:?} {fifth:?}");
    assert_eq!(fifth.prepared_held, 0, "{fifth:?}");
    let mut window = set(two().into_iter().chain(strangers(8)).collect());
    window.window = Some(Window {
        x: 8,
        y: 8,
        width: 48,
        height: 48,
    });
    same(&doc, &kept, &window).expect("renders");
    let sixth = kept.stats();
    assert!(sixth.prepared_held >= bytes, "{sixth:?}");
    assert!(sixth.held < fifth.held + 2 * bytes, "{fifth:?} {sixth:?}");
}

/// A clip served by the prepared page is paid as a built one. Two pages of 200 × 600: all that has
/// a price there, and a glyph whose clip leaves the cache between two of its paints. Three pairs of
/// windows, put and served: clips built whole, by rows, and by rows where the served one misses the
/// bars, so that it takes the record of a shading. (A clip taller than a block that a put built
/// whole and a window under half of the rows walks counts otherwise on `main` too; no pair here has
/// it.)
#[test]
fn a_complex_clip_served_is_paid_as_built() {
    let bars: String = (0..60)
        .map(|k| 2 * k + 50 * (k / 30))
        .map(|x| format!("{x} 250 1 150 re "))
        .collect();
    let other: String = (0..40)
        .map(|k| format!("{} 260 2 130 re ", 3 * k))
        .collect();
    let points = "0 0 m W n ".repeat(300);
    let fill = "0 0 1 1 re f ";
    let glyph = |body: &str| format!("70 0 0 0 70 60 d1 {body}");
    let two = format!("q {other} W n {fill} Q {fill} ").repeat(3);
    let gone = format!("{fill} q {points} {fill} Q {fill}");
    // A text clip of glyphs without an area: no record holds it, each draw reads and pays it.
    // Under a tiling, whose clip no cull builds whole.
    let empty =
        "q BT /H 9 Tf 7 Tr 1 3 3 9 9 90 Tm (AAA) Tj ET /Pattern cs /P scn 0 0 200 600 re f Q";
    // The axial in parts beyond the fixed range, all of them in the gap of the bars.
    let far = "q 1 80000 0 -80000 0 0 cm /Sh2 sh Q";
    let all = format!(
        "q {bars} W n {empty} {far} /Sh0 sh /Sh1 sh BT /T3 1 Tf 0 300 Td (a) Tj 0 90 Td (a) Tj ET \
         {points} /F Do {} Q",
        "BT /H 9 Tf 7 Tr (   ) Tj ET /F Do ".repeat(2)
    );
    let few = format!("q {bars} W n BT /T3 1 Tf 0 300 Td (a) Tj 0 90 Td (a) Tj ET Q");
    for (name, content, glyph) in [("all", all, glyph(&two)), ("one glyph", few, glyph(&gone))] {
        let mut pdf = Pdf::new("0 0 200 600", &content);
        pdf.resources = "/Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
                         /T3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 200 600] \
                         /FontMatrix [1 0 0 1 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Type \
                         /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1] \
                         >> >> /XObject << /F 6 0 R >> /Shading << /Sh0 7 0 R /Sh1 8 0 R /Sh2 9 0 R >> \
                         /Pattern << /P 10 0 R >>"
            .into();
        let ramp = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 1] /C1 [1 0 0 0] /N 1 >>";
        let form = format!("q {} {fill} Q", "0 0 m W n ".repeat(257));
        pdf.objects = vec![
            stream("", glyph.as_bytes()),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 200 600]",
                form.as_bytes(),
            ),
            // In the gap of the bars, the columns 60 to 110.
            stream(
                &format!(
                    "/ShadingType 4 /ColorSpace /DeviceCMYK /BitsPerCoordinate 8 \
                     /BitsPerComponent 8 /BitsPerFlag 8 /Decode [65 105 100 500 0 1] /Function {ramp}"
                ),
                &[0, 0, 0, 9, 0, 255, 0, 99, 0, 0, 255, 200],
            ),
            format!(
                "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [65 0 105 0] /Function {ramp} >>"
            )
            .into_bytes(),
            // One colour: no steps along 40 million pixels.
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [84 0 86 0] /Function << \
              /FunctionType 2 /Domain [0 1] /C0 [0 0 0 1] /C1 [0 0 0 1] /N 1 >> >>"
                .to_vec(),
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 \
                 /Resources << >>",
                b"0 0 1 1 re f",
            ),
        ];
        let doc = open(pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        for (put, served, grows) in [
            ((0, 600), (75, 450), true),
            ((200, 40), (150, 260), false),
            ((200, 40), (350, 250), false),
        ] {
            let kept = KeptDocument::new(doc.clone(), u64::MAX);
            let window = |(y, height): (i32, u32)| {
                let mut options = Options::new(72);
                options.threads = 1;
                options.window = Some(Window {
                    x: 0,
                    y,
                    width: 200,
                    height,
                });
                options
            };
            render(&doc, &page, &with(&window(put), &kept)).expect("the put");
            let before = kept.stats().clip_areas;
            let options = window(served);
            let own = render(&doc, &page, &options).expect("a fresh render").spent;
            let spent = render(&doc, &page, &with(&options, &kept)).expect("a served one");
            assert_eq!(
                format!("{:?}", spent.spent),
                format!("{own:?}"),
                "{name}: {put:?}, served {served:?}"
            );
            if grows {
                assert!(
                    kept.stats().clip_areas > before,
                    "{name}: {:?}",
                    kept.stats()
                );
            }
        }
    }
}

/// A store that holds no more of the page drops what it kept between two paints; the next paint
/// has its own colour all the same, not that of the one before it. Paths of 1,024 segments fill
/// the store at another paint for each limit.
#[test]
fn a_paint_after_the_store_is_full_has_its_own_colour() {
    let mut content = String::new();
    for k in 0..180 {
        let x = (k % 18) * 4;
        let y = (k / 18) * 7;
        content += if k % 2 == 0 {
            "1 0 0 0 k "
        } else {
            "0 0 0 1 k "
        };
        content += &format!("{x} {y} m ");
        for s in 0..1022 {
            content += &format!("{} {} l ", x + 3 * (s % 2), y + 5 * (s / 2 % 2));
        }
        content += &format!("{x} {y} 3 5 re f ");
    }
    let doc = open(Pdf::new("0 0 72 72", &content).bytes());
    for limit in 2..6 {
        let kept = KeptDocument::new(doc.clone(), limit << 20);
        // Only a render of a window records the calls of the page.
        let mut options = Options::new(72);
        options.window = Some(Window {
            x: 0,
            y: 0,
            width: 72,
            height: 71,
        });
        same(&doc, &kept, &options).expect("renders");
    }
}
