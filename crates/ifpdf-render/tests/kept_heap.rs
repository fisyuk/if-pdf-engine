//! The store's `held` is its real heap. A synthetic page with every entry kind (an image decoded
//! and kept, composed runs with per-row inks, an indexed image composed by its palette entries, a
//! shading's mark rows and a prepared page of many operators) is rendered by windows through a
//! store until `held` passes 20 MiB; dropping the store lowers malloc's in-use bytes of all zones
//! by 0.97 to 1.03 × `held`. One test, so that the binary's process holds nothing else. It catches
//! a counter that skips `block` or a heap block, or a shrink that skips `fit`.
//!
#![cfg(target_os = "macos")]
#![allow(unsafe_code)]

mod common;

use std::sync::Arc;

use common::{Pdf, stream};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{KeptDocument, Options, Window, render};

/// The in-use bytes of all malloc zones.
fn in_use() -> u64 {
    // SAFETY: `malloc_statistics_t` is plain data, filled for all zones by a null zone.
    unsafe {
        let mut stats: libc::malloc_statistics_t = std::mem::zeroed();
        libc::malloc_zone_statistics(std::ptr::null_mut(), &mut stats);
        stats.size_in_use as u64
    }
}

/// `data` as a zlib stream of stored blocks.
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

/// `n` bytes of a fixed pseudo-random sequence.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64 ^ seed;
    (0..n)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

/// The page, pt.
const PAGE: (u32, u32) = (720, 480);

/// The page: a Flate DeviceCMYK image opaque and under `/ca 0.5`, an indexed image of 16 entries
/// under `/ca 0.5`, a clipped axial shading under `/ca 0.5` and 1,600 small fills of their own
/// colours.
fn page() -> Arc<Document> {
    let (w, h) = (240usize, 160usize);
    let cmyk = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8 /Filter /FlateDecode"
        ),
        &zlib(&noise(w * h * 4, 1)),
    );
    let palette: String = noise(16 * 4, 2)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let indexed = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace [/Indexed \
             /DeviceCMYK 15 <{palette}>] /BitsPerComponent 8"
        ),
        &noise(w * h, 3).iter().map(|b| b % 16).collect::<Vec<u8>>(),
    );
    let mut content = String::from(
        "q 240 0 0 160 0 320 cm /Im1 Do Q \
         q /G1 gs 240 0 0 160 240 320 cm /Im1 Do Q \
         q /G1 gs 240 0 0 160 480 320 cm /Im2 Do Q \
         q /G1 gs 0 160 360 160 re W n /Sh1 sh Q ",
    );
    for k in 0..1600u32 {
        let (x, y) = (360 + (k % 40) * 9, 160 + (k / 40) * 4 % 160);
        let c = |m: u32| f64::from((k * m) % 100) / 100.0;
        content.push_str(&format!(
            "{} {} {} {} k {x} {y} 7 3 re f ",
            c(7),
            c(13),
            c(29),
            c(3)
        ));
    }
    content.push_str("0 0 1 0 k 0 0 360 160 re f");
    let mut pdf = Pdf::new(&format!("0 0 {} {}", PAGE.0, PAGE.1), &content);
    pdf.resources = "/XObject << /Im1 5 0 R /Im2 6 0 R >> /ExtGState << /G1 << /ca 0.5 >> >> \
                     /Shading << /Sh1 << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords \
                     [0 0 360 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0.9 0.1 0 0.2] \
                     /C1 [0 0.7 0.8 0] /N 1 >> >> >>"
        .into();
    pdf.objects = vec![cmyk, indexed];
    Arc::new(Document::open(Bytes::from(pdf.bytes()), &Limits::default()).expect("the file opens"))
}

/// A DeviceCMYK image of 16 × 16 samples drawn 12 times under `/ca 0.5`, one strip each, under
/// one clip of 60 slanted bars: the compositor's row commands of every draw hold the one clip
/// area.
fn shared_clip_page() -> Arc<Document> {
    let mut content = String::from("q ");
    for k in 0..60u32 {
        let x = 5 * k;
        content.push_str(&format!(
            "{x} 0 m {} 0 l {} 300 l {} 300 l h ",
            x + 2,
            x + 5,
            x + 3
        ));
    }
    content.push_str("W n ");
    for k in 0..12u32 {
        content.push_str(&format!("q /G1 gs 300 0 0 25 0 {} cm /Im1 Do Q ", 25 * k));
    }
    content.push('Q');
    let mut pdf = Pdf::new("0 0 300 300", &content);
    pdf.resources = "/XObject << /Im1 5 0 R >> /ExtGState << /G1 << /ca 0.5 >> >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8",
        &noise(16 * 16 * 4, 4),
    )];
    Arc::new(Document::open(Bytes::from(pdf.bytes()), &Limits::default()).expect("the file opens"))
}

/// A DeviceGray image of 1,024 x 4 samples with all 256 values in each row, drawn 40 times, 1,024
/// x 8 pt each: the 4 rows of a draw share one table of its values. Upright or turned by 90,
/// under `/ca 0.5` (the compositor's row commands and blocks of them).
fn shared_table_page(turned: bool) -> Arc<Document> {
    let mut content = String::new();
    for k in 0..40u32 {
        content.push_str(&match turned {
            false => format!("q /G1 gs 1024 0 0 8 0 {} cm /Im1 Do Q ", 8 * k),
            true => format!("q /G1 gs 0 1024 -8 0 {} 0 cm /Im1 Do Q ", 8 * (k + 1)),
        });
    }
    let mut pdf = Pdf::new(
        if turned {
            "0 0 320 1024"
        } else {
            "0 0 1024 320"
        },
        &content,
    );
    pdf.resources = "/XObject << /Im1 5 0 R >> /ExtGState << /G1 << /ca 0.5 >> >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 1024 /Height 4 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &(0..1024u32 * 4)
            .map(|i| (i * 5 % 256) as u8)
            .collect::<Vec<u8>>(),
    )];
    Arc::new(Document::open(Bytes::from(pdf.bytes()), &Limits::default()).expect("the file opens"))
}

/// The bytes malloc gets back when the store leaves are 0.97 to 1.03 of what it said it held.
fn freed_is_held(kept: KeptDocument) -> ifpdf_render::KeptStats {
    let stats = kept.stats();
    eprintln!("{stats:?}");
    let before = in_use();
    drop(kept);
    let freed = before.saturating_sub(in_use());
    let ratio = freed as f64 / stats.held as f64;
    eprintln!("held {}, freed {freed}, ratio {ratio:.4}", stats.held);
    assert!(
        (0.97..=1.03).contains(&ratio),
        "freed {freed}, held {}, ratio {ratio:.4}",
        stats.held
    );
    stats
}

#[test]
fn held_is_the_store_heap() {
    let doc = page();
    let page = doc.page(1).expect("a page").expect("the page");
    let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
    // The windows of 1400 ppi (not 1200) reach 20 MiB.
    let mut options = Options::new(1400);
    options.threads = 2;
    options.band_rows = 16;
    options.kept = Some(kept.clone());
    let (width, height) = (PAGE.0 * 1400 / 72, PAGE.1 * 1400 / 72);
    let side = 500u32;
    'windows: for y in (0..height).step_by(side as usize) {
        for x in (0..width).step_by(side as usize) {
            options.window = Some(Window {
                x: x as i32,
                y: y as i32,
                width: side,
                height: side,
            });
            render(&doc, &page, &options).expect("the window renders");
            if kept.stats().held >= 20 << 20 {
                break 'windows;
            }
        }
    }
    options.kept = None;
    let stats = freed_is_held(kept);
    assert!(stats.held >= 20 << 20, "{stats:?}");
    // The windows of one level put one prepared page (each put replaces it).
    assert!(stats.pages >= 1 && stats.prepared == 1, "{stats:?}");
    let images = stats.items - stats.pages - stats.prepared - stats.census;
    assert!(images >= 1, "an image record: {stats:?}");

    // Areas held by many draws, by six page records and a prepared page.
    let doc = shared_clip_page();
    let page = doc.page(1).expect("a page").expect("the page");
    let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
    let mut options = Options::new(288);
    options.threads = 2;
    options.band_rows = 16;
    options.kept = Some(kept.clone());
    for k in 0..6 {
        options.window = Some(Window {
            x: 200 * k,
            y: 0,
            width: 200,
            height: 1200,
        });
        render(&doc, &page, &options).expect("the window renders");
    }
    options.kept = None;
    let stats = freed_is_held(kept);
    assert!(stats.pages >= 1, "{stats:?}");

    // The tables the rows of a draw share, counted once each.
    for turned in [false, true] {
        let doc = shared_table_page(turned);
        let page = doc.page(1).expect("a page").expect("the page");
        let kept = KeptDocument::new(Arc::clone(&doc), u64::MAX);
        let mut options = Options::new(72);
        options.threads = 2;
        options.band_rows = 16;
        options.kept = Some(kept.clone());
        let (width, height) = if turned { (320, 1024) } else { (1024, 320) };
        options.window = Some(Window {
            x: 0,
            y: 0,
            width,
            height,
        });
        render(&doc, &page, &options).expect("the window renders");
        options.kept = None;
        let stats = freed_is_held(kept);
        assert!(stats.pages >= 1, "{stats:?}");
    }
}
