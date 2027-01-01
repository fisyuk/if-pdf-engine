//! Codecs against gs 10.08.0 rows (the `tests/fixtures` fixtures): CCITT (`ccitt.tsv`, M6, §9
//! K12–K21; `ccitt_align.tsv`), JBIG2 generic region (`jbig2.tsv`, M5) and K22–K26 (`jbig2k.tsv`),
//! and data without a codec (M1, M2, M9).
//!
mod common;

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;

use common::*;
use ifpdf_image::{Codec, Error, Limits};
use ifpdf_model::filter::Work;
use sha2::{Digest, Sha256};

/// Mask rows 'colourant — 1' by the image's rows (a sample 0 paints, `/Decode [1 0]` — the
/// opposite); missing rows are not painted.
fn painted(rows: &[Vec<u8>], width: usize, height: usize, inverted: bool) -> Vec<String> {
    (0..height)
        .map(|y| {
            let bytes = width.div_ceil(8);
            let mut out = vec![0u8; bytes];
            if let Some(row) = rows.get(y) {
                for x in 0..width {
                    let bit = row.get(x / 8).copied().unwrap_or(0) >> (7 - x % 8) & 1;
                    if (bit == 0) != inverted {
                        out[x / 8] |= 0x80 >> (x % 8);
                    }
                }
            }
            out.iter().map(|b| format!("{b:02x}")).collect()
        })
        .collect()
}

#[test]
fn ccitt_matches_ghostscript_rows() {
    let mut failed = Vec::new();
    for fields in [tsv("ccitt.tsv"), tsv("ccitt_align.tsv")].concat() {
        let [name, parms, extra, w, h, rows] = &fields[..] else {
            panic!("row of ccitt.tsv: {fields:?}");
        };
        let (w, h): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
        let data = std::fs::read(fixtures().join(format!("{name}.ccitt"))).unwrap();
        let dict = format!(
            "/Width {w} /Height {h} /ImageMask true /Filter /CCITTFaxDecode /DecodeParms <<{parms}>> {extra}"
        );
        let got = xobject(dict.as_bytes(), &data).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(got.layout.codec, Codec::Ccitt);
        if name == "M6.damaged3" {
            // Repairing a corrupted row at /DamagedRowsBeforeError — R7+ (M6).
            assert!(!got.notes.not_ready.is_empty(), "{name}: {:?}", got.notes);
            continue;
        }
        let ours = painted(&got.rows, w, h, extra.contains("/Decode[1 0]"));
        let expected: Vec<String> = rows.split(' ').map(str::to_string).collect();
        if ours != expected {
            failed.push(format!(
                "{name}: {ours:?} ≠ gs {expected:?} ({:?})",
                got.notes
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Group 3 data with EOL patterns under `/EncodedByteAlign true` without `/EndOfLine`, all 8 rows
/// right. Where each EOL ends on a byte, legal by ISO 32000-2, 7.4.6, Table 11, gs loses rows and
/// the image has the note by the standard: with an end-of-block code (`rtc`, 10 rows asked), with
/// bytes behind the last row, and with wide rows that the order of gs misreads without a code
/// error. Where gs draws the same rows (`both`), or only its order gives them (`only1w`, one EOL
/// before row 0), there is no note.
///
/// Without `/EndOfLine` a row needs no EOL, with `/EncodedByteAlign` or not, also behind one that
/// has it (`solo`, `two`, `cut`, `bad`). At `/K` 2 gs loses such rows: the note, which rows with
/// every EOL (`k2_rtc`) do not get. A stray bit pattern that reads as a row (`k2_stray`) is damage,
/// not a row without its EOL. Rows beside the 8 are not drawn, wrong ones are seen.
#[test]
fn ccitt_eols_under_byte_align() {
    let read = |name: &str| std::fs::read(fixtures().join(format!("{name}.ccitt"))).unwrap();
    // The pattern of `K12`, and 8 rows of 2,550 pixels black from `from` to `from + 64`.
    let narrow: Vec<String> = (0..8u32)
        .map(|y| {
            let run = 8 + y % 3;
            format!("{:08x}", (u32::MAX << (32 - run)) >> y)
        })
        .collect();
    let wide = |from: usize| {
        let mut row = vec![0u8; 2550usize.div_ceil(8)];
        for x in from..from + 64 {
            row[x / 8] |= 0x80 >> (x % 8);
        }
        vec![row.iter().map(|b| format!("{b:02x}")).collect::<String>(); 8]
    };
    // Behind the last row an EOL that ends inside a byte, and a bit after it, as if a row followed.
    let tail = [read("k0_end"), vec![0x00, 0x00, 0x20, 0x80]].concat();
    //
    let stray = "0019a8aa0004c3800dc208001357001d8830004c3800f854e00261c006003001800c006003";
    let stray: Vec<u8> = (0..stray.len() / 2)
        .map(|at| u8::from_str_radix(&stray[2 * at..2 * at + 2], 16).unwrap())
        .collect();
    let first = |rows: usize| -> Vec<String> {
        let white = std::iter::repeat_n("0".repeat(8), 8 - rows);
        narrow.iter().take(rows).cloned().chain(white).collect()
    };
    let (align, plain) = ("/EncodedByteAlign true", "");
    let mut failed = Vec::new();
    let file = |name: &'static str| (name, read(name));
    for ((name, data), flags, height, rows, by_standard, repair) in [
        (file("k0_rtc"), align, 10, first(8), true, false),
        (file("k2_rtc"), align, 10, first(8), true, false),
        (("k0_end and a tail", tail), align, 8, first(8), true, false),
        (file("k0_wide"), align, 8, wide(77), true, false),
        (file("k0_both"), align, 8, first(8), false, false),
        (file("k0_only1w"), align, 8, wide(2415), false, false),
        (file("k0_solo"), plain, 8, first(8), false, false),
        (file("k0_two"), plain, 8, first(8), false, false),
        (file("k0_cut"), plain, 8, first(5), false, true),
        (file("k2_solo"), plain, 8, first(8), true, false),
        (file("k2_bare"), align, 8, first(8), true, false),
        (file("k2_rtc"), plain, 10, first(8), false, false),
        (file("k2_bad"), plain, 8, first(3), true, true),
        (("k2_stray", stray), plain, 20, first(4), false, true),
    ] {
        let k = if name.starts_with("k2") { 2 } else { 0 };
        let width = if rows[0].len() > 8 { 2550 } else { 32 };
        let name = format!("{name} {flags}");
        let dict = format!(
            "/Width {width} /Height {height} /ImageMask true /Filter /CCITTFaxDecode \
             /DecodeParms <</K {k} /Columns {width} {flags}>>"
        );
        let got = xobject(dict.as_bytes(), &data).unwrap_or_else(|e| panic!("{name}: {e}"));
        let drawn = painted(&got.rows, width, 8, false);
        let notes = &got.notes;
        let short = height > 8 || repair;
        let expected = drawn == rows
            && notes.not_ready.is_empty()
            && notes.warnings.is_empty()
            && (short || notes.drawn.is_empty())
            && notes.repairs.len() == usize::from(repair)
            && notes
                .repairs
                .iter()
                .all(|r| r.contains("CCITT: code error"))
            && notes.standard.len() == usize::from(by_standard)
            && notes.standard.iter().all(|note| note.contains("7.4.6"));
        if !expected {
            let right = (0..8).filter(|&y| drawn[y] == rows[y]).count();
            failed.push(format!("{name}: {right} of 8 rows as expected, {notes:?}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Counts what the thread under [`peak_of`] holds, as in `bombs.rs`: the other tests run beside it.
struct Counting;

thread_local! {
    /// Held now and at most, bytes; `None` outside of [`peak_of`].
    static HELD: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

fn count(change: impl FnOnce(usize) -> usize) {
    let _ = HELD.try_with(|held| {
        if let Some((now, peak)) = held.get() {
            let now = change(now);
            held.set(Some((now, peak.max(now))));
        }
    });
}

// SAFETY: all calls are passed to `System` unchanged; the counter is the thread's own and does not
// allocate (`const` thread_local).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: AllocLayout) -> *mut u8 {
        // SAFETY: the `GlobalAlloc::alloc` contract is passed to `System` as is.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            count(|now| now + layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: AllocLayout) {
        // SAFETY: the block was allocated by this same allocator with the same `layout`.
        unsafe { System.dealloc(pointer, layout) };
        count(|now| now.saturating_sub(layout.size()));
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// The most this thread holds during `f` over what it held before, bytes.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    HELD.with(|held| held.set(Some((0, 0))));
    let value = f();
    let held = HELD.with(|held| held.replace(None));
    (value, held.unwrap().1)
}

/// Legal data whose last row alone lacks its EOL are read three times, as given up to the code
/// error, in the order of gs to count its rows and once more to keep them. Two whole outputs are
/// never held at once, as no limit counts the second, and the pixels of each reading are charged.
///
#[test]
fn ccitt_readings_hold_one_output() {
    const COLUMNS: usize = 25_600;
    const ROWS: usize = 4096;
    // An EOL that ends on a byte and a white row: ten make-up codes of 2,560 and the code of 0
    // (ITU-T T.4, Tables 3b and 2), 128 bits.
    let mut row = vec![0x00, 0x01];
    row.extend_from_slice(&[0x01, 0xF0, 0x1F].repeat(5));
    row.push(0b0011_0101);
    let mut data = row.repeat(ROWS);
    data.drain((ROWS - 1) * row.len()..(ROWS - 1) * row.len() + 2);
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {COLUMNS} /Height {ROWS} /ImageMask true \
         /Filter /CCITTFaxDecode /DecodeParms <</K 0 /Columns {COLUMNS} /EncodedByteAlign true>>"
    );
    let doc = open(&pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(11, stream(dict.as_bytes(), &data))],
    ));
    let image = images(&doc).remove(0);
    let start = 1usize << 40;
    let mut work = Work::new(start);
    let mut white = 0;
    let (result, peak) = peak_of(|| {
        ifpdf_image::open(&doc, &image, None, &Limits::default(), &mut work)?.rows(
            &mut work,
            |_, row| {
                white += usize::from(row.iter().all(|byte| *byte == 0xFF));
                ifpdf_content::Flow::Continue
            },
        )
    });
    result.unwrap();
    assert_eq!(white, ROWS);
    let output = COLUMNS / 8 * ROWS;
    assert!(
        (output..output * 3 / 2).contains(&peak),
        "held {peak} bytes, output {output}"
    );
    let spent = start - work.left();
    assert!(spent >= 3 * COLUMNS * ROWS, "charged {spent}");
}

/// CCITT kinds by M6 and §7: a code error — G, the rows before it; extra width — class 2.
#[test]
fn ccitt_kinds() {
    let read = |name: &str| std::fs::read(fixtures().join(format!("{name}.ccitt"))).unwrap();
    let mask = |parms: &str, w: u32| {
        format!(
            "/Width {w} /Height 8 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms <<{parms}>>"
        )
    };
    let got = xobject(mask("/K -1/Columns 32", 32).as_bytes(), &read("K20")).unwrap();
    assert!(
        got.notes
            .repairs
            .iter()
            .any(|r| r.contains("CCITT: code error")),
        "{:?}",
        got.notes
    );
    let got = xobject(
        mask("/K -1/Columns 32", 24).as_bytes(),
        &read("M6.columns_gt_width"),
    )
    .unwrap();
    assert!(got.notes.repairs.is_empty(), "{:?}", got.notes);
    assert!(!got.notes.warnings.is_empty(), "{:?}", got.notes);
    let got = xobject(
        mask("/K -1/Columns 32", 40).as_bytes(),
        &read("M6.columns_lt_width"),
    )
    .unwrap();
    assert!(
        got.notes
            .drawn
            .iter()
            .any(|r| r.text.contains("data is less than W·H")),
        "{:?}",
        got.notes
    );
}

/// The hash of rows 'colourant — 1' as in `jbig2.tsv`.
fn digest(rows: &[Vec<u8>], w: usize, h: usize) -> String {
    let mut hasher = Sha256::new();
    for line in painted(rows, w, h, false) {
        let bytes: Vec<u8> = (0..line.len() / 2)
            .map(|i| u8::from_str_radix(&line[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        hasher.update(&bytes);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn jbig2_generic_matches_ghostscript() {
    let mut failed = Vec::new();
    let table = tsv("jbig2.tsv");
    let generic: Vec<_> = table
        .iter()
        .filter(|f| f[0].starts_with("generic_"))
        .collect();
    assert_eq!(generic.len(), 23, "generic region streams in jbig2.tsv");
    for fields in generic {
        let [name, w, h, expected] = &fields[..] else {
            panic!("row of jbig2.tsv: {fields:?}");
        };
        let (w, h): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
        let data = std::fs::read(fixtures().join(format!("{name}.jb2"))).unwrap();
        let dict = format!("/Width {w} /Height {h} /ImageMask true /Filter /JBIG2Decode");
        let got = xobject(dict.as_bytes(), &data).unwrap_or_else(|e| panic!("{name}: {e}"));
        // The extended template (T.88 6.2.5.3) is drawn by the standard, gs draws another picture:
        // the raster is that of the stream with the same picture and the normal template.
        let extended = name.starts_with("generic_template0_ext");
        assert_eq!(got.notes.standard.len(), usize::from(extended), "{name}");
        let normal = name.replace("_ext", "");
        let expected = match table.iter().find(|f| f[0] == normal) {
            Some(fields) if extended => &fields[3],
            _ => expected,
        };
        let ours = digest(&got.rows, w, h);
        if &ours != expected {
            failed.push(format!("{name}: {:?}", got.notes));
        }
    }
    assert!(failed.is_empty(), "differ from gs:\n{}", failed.join("\n"));
}

#[test]
fn jbig2_page_rules_match_ghostscript() {
    let mut failed = Vec::new();
    for fields in tsv("jbig2k.tsv") {
        let [name, rows, _background] = &fields[..] else {
            panic!("row of jbig2k.tsv: {fields:?}");
        };
        let data = std::fs::read(fixtures().join(format!("{name}.jb2"))).unwrap();
        let globals = std::fs::read(fixtures().join(format!("{name}.globals"))).ok();
        let mut dict =
            b"/Width 32 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode"
                .to_vec();
        let mut objects = Vec::new();
        if let Some(globals) = &globals {
            dict.extend_from_slice(b" /DecodeParms <</JBIG2Globals 6 0 R>>");
            objects.push((6, stream(b"", globals)));
        }
        let got = xobject_with(&dict, &data, &objects, &Limits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let ours = painted(&got.rows, 32, 8, false);
        let expected: Vec<String> = rows.split(' ').map(str::to_string).collect();
        if ours != expected {
            failed.push(format!(
                "{name}: {ours:?} ≠ gs {expected:?} ({:?})",
                got.notes
            ));
        }
        // A truncation and garbage — class 2 (M5), not G.
        assert!(got.notes.repairs.is_empty(), "{name}: {:?}", got.notes);
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Embedded JBIG2 segments with short fields (T.88 §7.2: a number up to 256, no references, the
/// page in one byte): (kind, width, height) from the first 8 bytes of data.
fn jbig2_sides(data: &[u8]) -> Vec<(u8, u64, u64)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 11 <= data.len() {
        assert_eq!(data[pos + 5], 0, "a segment with references");
        let len = u32::from_be_bytes(data[pos + 7..pos + 11].try_into().unwrap()) as usize;
        let body = &data[pos + 11..];
        let side = |at: usize| u64::from(u32::from_be_bytes(body[at..at + 4].try_into().unwrap()));
        out.push((data[pos + 4] & 0x3f, side(0), side(4)));
        pos += 11 + len;
    }
    out
}

/// The JBIG2 `codec_memory` — two page rasters, the largest immediate region, 192 bytes per
/// segment and `/JBIG2Globals`; the raster — 4·⌈w/32⌉·h by the headers (a row is `hayro-jbig2`'s
/// u32 words).
#[test]
fn jbig2_codec_memory_counts_page_regions_and_globals() {
    let bytes = |w: u64, h: u64| 4 * w.div_ceil(32) * h;
    for name in ["generic_template0_tpgdon", "generic_template0", "K26"] {
        let data = std::fs::read(fixtures().join(format!("{name}.jb2"))).unwrap();
        let globals = std::fs::read(fixtures().join(format!("{name}.globals"))).ok();
        let sides = jbig2_sides(&data);
        let (_, pw, ph) = *sides.iter().find(|s| s.0 == 48).unwrap();
        let region = sides
            .iter()
            .filter(|s| s.0 == 38 || s.0 == 39)
            .map(|&(_, w, h)| bytes(w, h))
            .max()
            .unwrap();
        // Segments without references (`jbig2_sides`); `K26.globals` has no segments: the
        // reference-count field of the first one is 6, invalid (T.88 §7.2.4).
        let need = 2 * bytes(pw, ph)
            + region
            + 192 * sides.len() as u64
            + globals.as_ref().map_or(0, |g| g.len() as u64);
        let mut dict = format!("/Width {pw} /Height {ph} /ImageMask true /Filter /JBIG2Decode");
        let mut objects = Vec::new();
        if let Some(globals) = &globals {
            dict.push_str(" /DecodeParms <</JBIG2Globals 6 0 R>>");
            objects.push((6, stream(b"", globals)));
        }
        let at = |codec_memory| {
            xobject_with(
                dict.as_bytes(),
                &data,
                &objects,
                &Limits {
                    image_bytes: 1 << 30,
                    codec_memory,
                },
            )
        };
        assert!(at(need).is_ok(), "{name}: {:?}", at(need).err());
        match at(need - 1).err() {
            Some(Error::Limit {
                what: "codec_memory",
                need: got,
                ..
            }) => assert_eq!(got, need, "{name}"),
            other => panic!("{name}: {other:?}"),
        }
    }
}

/// The sum of the generic region areas is at most 4 page areas: exactly 4 passes the scan, one
/// pixel more is R7+ before decompression. The regions are headers without data (`scan` does not
/// decompress them).
#[test]
fn jbig2_regions_over_four_pages_are_r7_plus() {
    let segment = |number: u32, kind: u8, body: &[u8]| {
        let mut out = number.to_be_bytes().to_vec();
        out.extend_from_slice(&[kind, 0, 1]);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(body);
        out
    };
    // Region information (T.88 §7.4.1): w, h, x, y, flags; then the generic region flags.
    let sides = |w: u32, h: u32, tail: usize| {
        let mut body = w.to_be_bytes().to_vec();
        body.extend_from_slice(&h.to_be_bytes());
        body.resize(8 + tail, 0);
        body
    };
    let page = segment(0, 48, &sides(8, 8, 11));
    let mut data = page.clone();
    for (number, kind) in (1..).zip([38, 39, 36, 38]) {
        data.extend_from_slice(&segment(number, kind, &sides(8, 8, 10)));
    }
    let scan = ifpdf_image::scan(&data).unwrap();
    assert_eq!(scan.regions_area, 4 * 64);
    data.extend_from_slice(&segment(5, 38, &sides(1, 1, 10)));
    match ifpdf_image::scan(&data) {
        Err(Error::NotReady(text)) => assert!(text.contains("sum of region areas"), "{text}"),
        other => panic!("{other:?}"),
    }
}

/// A length of 0xFFFFFFFF belongs to an immediate generic region alone (T.88 7.2.7): the refusal
/// names the kind.
#[test]
fn jbig2_segments_beyond_generic_are_r7_plus() {
    // The symbol dictionary (kind 0) before the page.
    let mut data = vec![0, 0, 0, 0, 0x00, 0x00, 1, 0xff, 0xff, 0xff, 0xff, 0, 0];
    data.extend_from_slice(&std::fs::read(fixtures().join("K22.jb2")).unwrap());
    let error = xobject(
        b"/Width 32 /Height 8 /ImageMask true /Filter /JBIG2Decode",
        &data,
    )
    .err()
    .unwrap();
    assert!(
        matches!(&error, Error::NotReady(t) if t.contains("segment of kind 0 of unknown length")),
        "{error}"
    );
}

/// Data without a codec: too little is G, rows up to the end (E1); more is class 2 (E2).
#[test]
fn short_and_long_data() {
    let dict = b"/Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let data: Vec<u8> = (0..16u8).map(|i| 16 * i).collect();
    let got = xobject(dict, &data[..10]).unwrap();
    assert_eq!(got.rows, vec![data[..4].to_vec(), data[4..8].to_vec()]);
    assert!(
        got.notes
            .drawn
            .iter()
            .any(|r| r.text.contains("data is less than W·H"))
    );
    let mut long = data.clone();
    long.extend_from_slice(&[0; 30]);
    let got = xobject(dict, &long).unwrap();
    assert_eq!(got.rows.len(), 4);
    assert!(got.notes.repairs.is_empty() && !got.notes.warnings.is_empty());
    // An inline image goes the same way (E14).
    let got = inline(b"/W 4 /H 4 /CS /G /BPC 8", &data).unwrap();
    assert_eq!(got.rows.concat(), data);
}

/// Flate (M1): truncated is G and whole rows; a tail is class 2; a wrong adler32 is G.
#[test]
fn flate_defects() {
    let dict =
        b"/Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode";
    let data: Vec<u8> = (0..16u8).map(|i| 16 * i).collect();
    let z = zlib(&data);
    let got = xobject(dict, &z[..z.len() - 8]).unwrap();
    assert_eq!(got.rows.len(), 3);
    assert!(!got.notes.drawn.is_empty());
    let mut tail = z.clone();
    tail.extend_from_slice(b"garbage!");
    let got = xobject(dict, &tail).unwrap();
    assert_eq!(got.rows.concat(), data);
    assert!(got.notes.repairs.is_empty() && !got.notes.warnings.is_empty());
    let mut bad = z.clone();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    let got = xobject(dict, &bad).unwrap();
    assert_eq!(got.rows.concat(), data);
    assert!(!got.notes.repairs.is_empty());
    // The two rows, drawn; data under 8 KiB, one inflate call.
    //
    let got = xobject(dict, &reserved(&data[..8])).unwrap();
    assert_eq!(got.rows.concat(), data[..8]);
    assert!(got.notes.repairs.is_empty(), "{:?}", got.notes);
    assert!(drawn(&got, "decompression error, the rows before it"));
    // A soft mask with the same data keeps the refusing kind (not measured).
    let got = smask_rows(&reserved(&data[..8]));
    assert!(!got.notes.repairs.is_empty(), "{:?}", got.notes);
    // An incomplete adler32 is class 2 for any number of missing bytes.
    //
    for missing in 1..=4 {
        let got = xobject(dict, &z[..z.len() - missing]).unwrap();
        assert_eq!(
            got.rows.concat(),
            data,
            "without {missing} bytes of adler32"
        );
        assert!(
            got.notes.repairs.is_empty() && !got.notes.warnings.is_empty(),
            "without {missing} bytes of adler32: {:?}",
            got.notes
        );
    }
}

/// zlib of `data` in one stored block that is not the last, then a block of the reserved type 3
/// (RFC 1951, 3.2.3: BTYPE 11 is an error).
fn reserved(data: &[u8]) -> Vec<u8> {
    let length = data.len() as u16;
    let mut out = vec![0x78, 0x01, 0x00];
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&(!length).to_le_bytes());
    out.extend_from_slice(data);
    out.push(0x07);
    out
}

/// Whether the image has a drawn note holding `text`.
fn drawn(got: &Got, text: &str) -> bool {
    got.notes.drawn.iter().any(|note| note.text.contains(text))
}

/// The rows of a DeviceGray 4×4 soft mask with the FlateDecode data `data`, opened by
/// `open_smask` for a 4×4 parent image.
fn smask_rows(data: &[u8]) -> Got {
    let mask = b"/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode";
    let parent = b"/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 12 0 R";
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(11, stream(parent, &[0; 16])), (12, stream(mask, data))],
    );
    let doc = open(&bytes);
    let parent = images(&doc).into_iter().next().expect("the image is drawn");
    let Ok(ifpdf_image::smask::Soft::Image(mut mask, ..)) = ifpdf_image::smask::read(&doc, &parent)
    else {
        panic!("the mask");
    };
    let mut work = ifpdf_model::filter::Work::new(usize::MAX);
    let (mut opened, _) =
        ifpdf_image::smask::open_smask(&doc, &mut mask, &Limits::default(), &mut work).unwrap();
    let layout = opened.layout();
    let mut rows = Vec::new();
    let notes = opened
        .rows(&mut work, |_, row| {
            rows.push(row.to_vec());
            ifpdf_content::Flow::Continue
        })
        .unwrap();
    Got {
        layout,
        rows,
        notes,
    }
}

/// Two images opened on one `Work`, as a page's images are, the PNG tag-5 image first: an LZW
/// error of the second keeps the refusing kind (no fault left from the first).
#[test]
fn decode_fault_is_not_left_for_the_next_image() {
    let raw: Vec<u8> = (0..20u8).collect();
    let mut png = Vec::new();
    for (y, tag) in [0u8, 0, 5, 0].iter().enumerate() {
        png.push(*tag);
        png.extend_from_slice(&raw[5 * y..5 * y + 5]);
    }
    // 9-bit LZW codes, most significant bit first: clear, `A`, 500 (beyond the table), EOD.
    let mut bits = 0u64;
    for code in [256u64, 65, 500, 257] {
        bits = bits << 9 | code;
    }
    let lzw = (bits << 4).to_be_bytes()[3..].to_vec();
    let gray = "/Type /XObject /Subtype /Image /Width 5 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let first = format!("{gray} /Filter /FlateDecode /DecodeParms <</Predictor 15 /Columns 5>>");
    let second = format!("{gray} /Filter /LZWDecode");
    let bytes = pdf(
        b"/Im1 Do /Im2 Do",
        b"<</XObject <</Im1 11 0 R /Im2 12 0 R>>>>",
        &[
            (11, stream(first.as_bytes(), &zlib(&png))),
            (12, stream(second.as_bytes(), &lzw)),
        ],
    );
    let doc = open(&bytes);
    let found = images(&doc);
    let mut work = ifpdf_model::filter::Work::new(usize::MAX);
    let mut notes = Vec::new();
    for image in &found {
        let mut opened =
            ifpdf_image::open(&doc, image, None, &Limits::default(), &mut work).unwrap();
        notes.push(
            opened
                .rows(&mut work, |_, _| ifpdf_content::Flow::Continue)
                .unwrap(),
        );
    }
    assert_eq!(notes.len(), 2);
    assert!(notes[0].repairs.is_empty(), "{:?}", notes[0]);
    assert!(!notes[1].repairs.is_empty(), "{:?}", notes[1]);
}

/// Predictor (M9): a tag ≥ 5 is G drawn and the rows before the tag (K28); wrong parameters are G
/// without rows; a predictor on a filter that is not the last in the chain is R7+ at open.
///
#[test]
fn predictor_kinds() {
    let dict = |parms: &str| {
        format!(
            "/Width 5 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms <<{parms}>>"
        )
    };
    let raw: Vec<u8> = (0..4u32)
        .flat_map(|y| (0..5u32).map(move |x| ((40 * x + 25 * y) % 256) as u8))
        .collect();
    let mut png = Vec::new();
    for (y, tag) in [0u8, 0, 5, 0].iter().enumerate() {
        png.push(*tag);
        png.extend_from_slice(&raw[5 * y..5 * y + 5]);
    }
    let got = xobject(dict("/Predictor 15 /Columns 5").as_bytes(), &zlib(&png)).unwrap();
    assert_eq!(got.rows.concat(), raw[..10]);
    // Drawn.
    //
    assert!(got.notes.repairs.is_empty(), "{:?}", got.notes);
    assert!(drawn(&got, "PNG predictor algorithm tag is 5 or greater"));
    let error = xobject(dict("/Predictor 7 /Columns 5").as_bytes(), &zlib(&raw))
        .err()
        .unwrap();
    assert!(matches!(error, Error::Repair(_)), "{error}");
    let chained = b"/Width 5 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/FlateDecode /FlateDecode] /DecodeParms [<</Predictor 12 /Columns 5>> null]";
    let error = xobject(chained, &zlib(&zlib(&png))).err().unwrap();
    assert!(
        matches!(&error, Error::NotReady(t) if t.contains("predictor is not on the last filter")),
        "{error}"
    );
}

/// The `image_bytes` limit before decompression by W·H for compressed data; without filters the
/// data is the stream itself (A5).
#[test]
fn image_bytes_before_decode() {
    let limits = Limits {
        image_bytes: 1 << 20,
        codec_memory: 1 << 20,
    };
    let error = xobject_with(
        b"/Width 2048 /Height 1024 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
        &zlib(&[0; 16]),
        &[],
        &limits,
    )
    .err()
    .unwrap();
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
    let got = xobject_with(
        b"/Width 2147483648 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[0; 10],
        &[],
        &limits,
    )
    .unwrap();
    assert!(got.rows.is_empty() && !got.notes.drawn.is_empty());
}

/// `jp2` with every size of SIZ (T.800, A.5.1) and of `ihdr` times 255 and `cells`, and each
/// component at `XRsiz` = `YRsiz` = 255: with `cells` 1 the components keep their samples, each
/// covering 255 × 255 pixels.
fn coarse(jp2: &[u8], cells: u32) -> Vec<u8> {
    let mut out = jp2.to_vec();
    let mut scale = |at: usize| {
        let v = u32::from_be_bytes(out[at..at + 4].try_into().unwrap());
        out[at..at + 4].copy_from_slice(&(v * 255 * cells).to_be_bytes());
    };
    let find = |tag: &[u8]| jp2.windows(tag.len()).position(|w| w == tag).unwrap();
    let siz = find(b"\xff\x4f\xff\x51") + 4;
    // Xsiz, Ysiz, XOsiz, YOsiz, XTsiz, YTsiz, XTOsiz, YTOsiz after Lsiz and Rsiz.
    (0..8).for_each(|i| scale(siz + 4 + 4 * i));
    let ihdr = find(b"ihdr") + 4;
    (0..2).for_each(|i| scale(ihdr + 4 * i));
    let components = usize::from(u16::from_be_bytes(
        jp2[siz + 36..siz + 38].try_into().unwrap(),
    ));
    for c in 0..components {
        out[siz + 38 + 3 * c + 1..siz + 38 + 3 * c + 3].fill(255);
    }
    out
}

/// The output of a JPX image has the size of its codestream: with components of `dx` = `dy` = 255
/// neither the `/Width` and `/Height` of the dictionary nor the component samples bound it. It is
/// under `image_bytes` at the opening, before any decompression, whatever the dictionary says; at
/// the limit the image draws, each sample over its 255 × 255 pixels.
#[test]
fn jpx_image_bytes_by_the_codestream_size() {
    let native = std::fs::read(fixtures().join("prec5_cmyk.jp2")).unwrap();
    let data = coarse(&native, 1);
    let dict = |w: u32, h: u32| {
        format!("/Width {w} /Height {h} /ColorSpace /DeviceCMYK /Filter /JPXDecode").into_bytes()
    };
    // 8 × 1 samples of 4 components, 16 bits each.
    let (w, h) = (8 * 255, 255);
    let output = u64::from(w) * u64::from(h) * 4 * 2;
    let limits = |image_bytes| Limits {
        image_bytes,
        ..Limits::default()
    };
    let refused = |data: &[u8], limits: &Limits| {
        let bytes = pdf(
            b"q 1 0 0 1 0 0 cm /Im1 Do Q",
            b"<</XObject <</Im1 11 0 R>>>>",
            &[(
                11,
                stream(
                    &[&b"/Type /XObject /Subtype /Image "[..], &dict(1, 1)].concat(),
                    data,
                ),
            )],
        );
        let doc = open(&bytes);
        let image = images(&doc).remove(0);
        let mut work = Work::new(usize::MAX);
        match ifpdf_image::open(&doc, &image, None, limits, &mut work) {
            Err(Error::Limit {
                what: "image_bytes",
                need,
                ..
            }) => need,
            Err(error) => panic!("{error}"),
            Ok(_) => panic!("opened"),
        }
    };
    assert_eq!(refused(&data, &limits(output - 1)), output);
    // Terabytes of output from 256 MB of component samples, under the limits of the engine.
    assert!(refused(&coarse(&native, 2000), &Limits::default()) > 1 << 40);

    let one = xobject_with(&dict(8, 1), &native, &[], &Limits::default()).unwrap();
    let full = xobject_with(&dict(w, h), &data, &[], &limits(output)).unwrap();
    let repeated: Vec<u8> = one.rows[0]
        .chunks(8)
        .flat_map(|pixel| pixel.repeat(255))
        .collect();
    assert_eq!(full.rows, vec![repeated; h as usize]);
    // The dictionary of 1 × 1: the output past its 8 bytes is in the counted memory.
    let least = xobject_with(&dict(1, 1), &data, &[], &limits(output)).unwrap();
    assert_eq!(least.rows, [&one.rows[0][..8]]);
    assert!(least.layout.codec_memory >= full.layout.codec_memory + output - 8);
}

/// `prec5_cmyk.jp2` (8 × 1, C = 0, 1, 2, 4, 8, 16, 30, 31, reversible) declared as 20 bits in SIZ
/// (T.800, A.5.1) and `ihdr`: the level shift (G.1.2) becomes 2^19, so a sample is 2^19 − 16 + C.
fn cmyk20() -> Vec<u8> {
    let mut jp2 = std::fs::read(fixtures().join("prec5_cmyk.jp2")).unwrap();
    let find = |tag: &[u8]| jp2.windows(tag.len()).position(|w| w == tag).unwrap();
    let siz = find(b"\xff\x4f\xff\x51") + 4;
    let bpc = find(b"ihdr") + 4 + 10;
    for at in [bpc, siz + 38, siz + 41, siz + 44, siz + 47] {
        assert_eq!(jp2[at], 4);
        jp2[at] = 19;
    }
    jp2
}

/// The `/Mask` numbers of a 20-bit image (§8.9.6.4) are compared with its 20-bit samples: C = 0 to
/// 8 give one 16-bit sample, and the key hides 4 and 8 of them. The mask of the hidden pixels is
/// under `image_bytes` with the output, at the opening.
#[test]
fn jpx_key_above_16_bits_compares_the_coded_values() {
    let base = (1 << 19) - 16;
    let dict = |w: u32, h: u32| {
        let (lo, hi) = (base + 4, base + 8);
        format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceCMYK \
             /Filter /JPXDecode /Mask [{lo} {hi} 0 1048575 0 1048575 0 1048575]"
        )
    };
    // The hidden pixels of the first row and its samples of C.
    let run = |w: u32, h: u32, data: &[u8], limits: &Limits| {
        let bytes = pdf(
            b"q 1 0 0 1 0 0 cm /Im1 Do Q",
            b"<</XObject <</Im1 11 0 R>>>>",
            &[(11, stream(dict(w, h).as_bytes(), data))],
        );
        let doc = open(&bytes);
        let image = images(&doc).remove(0);
        let mut work = Work::new(usize::MAX);
        let mut opened = ifpdf_image::open(&doc, &image, None, limits, &mut work)?;
        let key = opened.color_key().expect("key").clone();
        let (mut hidden, mut cyan) = (Vec::new(), Vec::new());
        opened.rows(&mut work, |y, row| {
            if y == 0 {
                hidden.extend((0..w).map(|x| key.hides_at(row, x, y)));
                cyan.extend(row.chunks(8).map(|p| u16::from_be_bytes([p[0], p[1]])));
            }
            ifpdf_content::Flow::Continue
        })?;
        Ok::<_, Error>((hidden, cyan))
    };
    let (hidden, cyan) = run(8, 1, &cmyk20(), &Limits::default()).unwrap();
    assert_eq!(cyan[..5], [cyan[0]; 5]);
    let want = [false, false, false, true, true, false, false, false];
    assert_eq!(hidden, want);

    let data = coarse(&cmyk20(), 1);
    let (w, h) = (8 * 255, 255);
    let need = u64::from(w) * u64::from(h) * 4 * 2 + 255 * 255;
    let limits = |image_bytes| Limits {
        image_bytes,
        ..Limits::default()
    };
    match run(w, h, &data, &limits(need - 1)) {
        Err(Error::Limit {
            what: "image_bytes",
            need: refused,
            ..
        }) => assert_eq!(refused, need),
        other => panic!("{:?}", other.map(|_| ())),
    }
    let (hidden, _) = run(w, h, &data, &limits(need)).unwrap();
    assert_eq!(hidden, want.map(|hides| [hides; 255]).concat());
}

/// JPX files that gs reads or refuses without a rule of the standard: none is left unmodelled.
#[test]
fn jpx_broken_boxes_and_raw_codestream() {
    let fixture = |name: &str| {
        let shared = fixtures()
            .join("../../../ifpdf-jpx/tests/fixtures")
            .join(name);
        std::fs::read(shared).unwrap()
    };
    let find = |jp2: &[u8], tag: &[u8]| jp2.windows(tag.len()).position(|w| w == tag).unwrap();
    let run = |jp2: &[u8], space: &str| {
        let header = ifpdf_jpx::read_header(jp2, &Default::default()).unwrap();
        let (w, h) = (header.width, header.height);
        let dict = format!("/Width {w} /Height {h} {space} /Filter /JPXDecode");
        xobject(dict.as_bytes(), jp2)
    };
    // The codestream alone is read as in its JP2.
    let jp2 = fixture("gray8_53.jp2");
    let raw = &jp2[find(&jp2, b"\xff\x4f\xff\x51")..];
    let (alone, boxed) = (
        run(raw, "/ColorSpace /DeviceGray").unwrap(),
        run(&jp2, "/ColorSpace /DeviceGray").unwrap(),
    );
    assert_eq!(alone.rows, boxed.rows);
    assert!(alone.notes.not_ready.is_empty() && drawn(&alone, "raw J2K codestream"));

    // `cmap` (T.800, I.5.3.5: CMP, MTYP, PCOL) of a component that is not there.
    let mut jp2 = fixture("pclr_cmyk.jp2");
    let cmap = find(&jp2, b"cmap") + 4;
    jp2[cmap..cmap + 2].copy_from_slice(&9u16.to_be_bytes());
    let got = run(&jp2, "/ColorSpace /DeviceCMYK");
    assert!(matches!(got, Err(Error::Repair(_))));

    // `cdef` (I.5.3.6: N, then Cn, Typ, Asoc) names every channel opacity: no colour to draw.
    let mut jp2 = fixture("gray_alpha_cdef.jp2");
    let cdef = find(&jp2, b"cdef") + 4;
    for row in 0..2 {
        jp2[cdef + 2 + 6 * row + 2..][..2].copy_from_slice(&1u16.to_be_bytes());
    }
    let got = run(&jp2, "/ColorSpace /DeviceGray");
    assert!(matches!(got, Err(Error::Repair(text)) if text.contains("opacity")));

    // `colr` with bytes that are no profile; then with the header of one of a space that ICCBased
    // does not allow (XYZ): the device space of the count.
    //
    let mut jp2 = fixture("icc_colr.jp2");
    let got = run(&jp2, "").unwrap();
    assert_eq!(got.layout.jpx, Some(ifpdf_image::JpxColor::Rgb));
    let standard = &got.notes.standard;
    assert!(standard.iter().any(|t| t.contains("no ICC profile")));
    let profile = find(&jp2, b"colr") + 4 + 3;
    jp2[profile + 16..profile + 20].copy_from_slice(b"XYZ ");
    jp2[profile + 36..profile + 40].copy_from_slice(b"acsp");
    let got = run(&jp2, "").unwrap();
    let device = match got.layout.components {
        1 => ifpdf_image::JpxColor::Gray,
        3 => ifpdf_image::JpxColor::Rgb,
        n => panic!("{n} components"),
    };
    assert_eq!(got.layout.jpx, Some(device));
    assert!(
        got.notes
            .standard
            .iter()
            .any(|t| t.contains("ICC profile of a space"))
    );
}

/// An OpenJPEG warning (TPsot==TNsot in the `ifpdf-jpx` fixture) is class 2, not G: gs is silent on
/// such streams. The rows are OpenJPEG samples.
#[test]
fn jpx_openjpeg_warning_is_class_2() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-jpx/tests/fixtures/gray8_tp_tnsot.jp2");
    let data = std::fs::read(path).unwrap();
    let decoded = ifpdf_jpx::decode(&data, &Default::default(), &Default::default()).unwrap();
    assert!(
        decoded.warning_count > 0,
        "a fixture without an OpenJPEG warning"
    );
    let plane: Vec<u8> = decoded.planes[0].iter().map(|&v| v as u8).collect();
    for dict in [
        &b"/Width 40 /Height 30 /Filter /JPXDecode"[..],
        b"/Width 40 /Height 30 /ColorSpace /DeviceGray /Filter /JPXDecode",
    ] {
        let got = xobject(dict, &data).unwrap();
        assert!(got.notes.repairs.is_empty(), "{:?}", got.notes);
        assert!(
            got.notes
                .warnings
                .iter()
                .any(|w| w.contains("JPEG 2000 decoder")),
            "{:?}",
            got.notes
        );
        assert_eq!(got.rows.concat(), plane);
    }
    // Every message, in 16 at most, and the rest as a number. A `colr` box (METH 1, EnumCS 17)
    // behind `jp2h` is misplaced.
    let codestream = data.windows(4).position(|at| at == b"jp2c").unwrap() - 4;
    let colr = [
        &[0, 0, 0, 15][..],
        b"colr",
        &[1, 0, 0],
        &17u32.to_be_bytes(),
    ]
    .concat();
    let warnings = |boxes: usize| {
        let mut data = data.clone();
        data.splice(codestream..codestream, colr.repeat(boxes));
        let got = xobject(b"/Width 40 /Height 30 /Filter /JPXDecode", &data).unwrap();
        assert_eq!(got.rows.concat(), plane);
        got.notes.warnings
    };
    for (boxes, texts) in [
        (1, ["Found a misplaced 'colr' box", "TPsot==TNsot"]),
        (17, ["Found a misplaced 'colr' box", "warning: 2 more"]),
    ] {
        let warnings = warnings(boxes);
        assert_eq!(warnings.len(), 2, "{boxes}: {warnings:?}");
        for (warning, text) in warnings.iter().zip(texts) {
            assert!(warning.contains(text), "{boxes}: {warnings:?}");
        }
    }
}

/// R10, §6.1: the markers decide the DCT colour: Adobe transform, and without it 1 for three
/// components and 0 for the others; transform 2 on three components is YCbCr (M3).
#[test]
fn dct_color_by_markers() {
    use ifpdf_image::dct_color;
    use ifpdf_jpeg::JpegColor::*;
    assert_eq!(dct_color(1, None, None), Some(Gray));
    assert_eq!(dct_color(3, None, None), Some(YCbCr));
    assert_eq!(dct_color(3, Some(0), None), Some(Rgb));
    assert_eq!(dct_color(3, Some(2), None), Some(YCbCr));
    assert_eq!(dct_color(4, None, None), Some(Cmyk));
    assert_eq!(dct_color(4, Some(2), None), Some(Ycck));
    assert_eq!(dct_color(2, None, None), None);
    // The `/ColorTransform` of the dictionary applies without an Adobe marker (ISO 32000-1, Table
    // 13); the marker wins.
    assert_eq!(dct_color(3, None, Some(0)), Some(Rgb));
    assert_eq!(dct_color(4, None, Some(1)), Some(Ycck));
    assert_eq!(dct_color(3, Some(1), Some(0)), Some(YCbCr));
    assert_eq!(dct_color(4, Some(0), Some(1)), Some(Cmyk));
}

/// The JPEG segments before SOS: (marker, body).
fn segments(jpeg: &[u8]) -> Vec<(u8, usize, usize)> {
    let mut out = Vec::new();
    let mut at = 2;
    while at + 4 <= jpeg.len() && jpeg[at] == 0xFF {
        let marker = jpeg[at + 1];
        let len = u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]) as usize;
        out.push((marker, at, at + 2 + len));
        if marker == 0xDA {
            break;
        }
        at += 2 + len;
    }
    out
}

/// A three-component JPEG without JFIF and Adobe with component numbers R, G, B: libjpeg guesses
/// RGB, gs guesses YCbCr (§6.1). The `ifpdf-image` rows equal the decompression with YCbCr, not the
/// guess (a rollback of the 'by markers' rule loses this difference).
#[test]
fn dct_rgb_ids_without_markers_are_ycbcr() {
    let pixels: Vec<u8> = (0..16 * 8 * 3).map(|i| (i * 37 % 251) as u8).collect();
    let jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let mut bare = jpeg[..2].to_vec();
    let mut tail_from = 0;
    for (marker, from, to) in segments(&jpeg) {
        tail_from = to;
        if marker == 0xE0 || marker == 0xEE {
            continue;
        }
        let mut segment = jpeg[from..to].to_vec();
        if marker == 0xC0 {
            // SOF0: length 2, precision 1, height 2, width 2, count 1, then 3 bytes each.
            for (i, id) in b"RGB".iter().enumerate() {
                segment[4 + 6 + 3 * i] = *id;
            }
        }
        if marker == 0xDA {
            // SOS: the number of components, then pairs (number, tables).
            for i in 0..usize::from(segment[4]) {
                segment[5 + 2 * i] = b"RGB"[i];
            }
        }
        bare.extend_from_slice(&segment);
    }
    bare.extend_from_slice(&jpeg[tail_from..]);
    let header = ifpdf_jpeg::read_header(&bare, &ifpdf_jpeg::Limits::default()).unwrap();
    assert!(!header.jfif && header.adobe_transform.is_none());
    let limits = ifpdf_jpeg::Limits::default();
    let ycc = ifpdf_jpeg::decode(&bare, &limits, Some(ifpdf_jpeg::JpegColor::YCbCr)).unwrap();
    let guess = ifpdf_jpeg::decode(&bare, &limits, None).unwrap();
    assert_ne!(ycc.data, guess.data, "libjpeg guesses RGB by the numbers");
    let got = xobject(
        b"/Width 16 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
        &bare,
    )
    .unwrap();
    assert_eq!(got.rows.concat(), ycc.data);
    assert!(
        got.notes.repairs.is_empty() && got.notes.not_ready.is_empty(),
        "{:?}",
        got.notes
    );
}

/// DCT data that end with `JWRN_JPEG_EOF` are drawn as decoded, whatever the cut: a baseline one
/// inside its scan and a progressive one between scans (`dct_scans600.jpg`, its third SOS). The
/// rows are those of the same cut closed by EOI (`FF D9`), the drawn note stands for the
/// `not_ready` entry, and a reader that does not draw as gs ([`Notes::undrawn`]) still has that
/// entry and no repair.
#[test]
fn dct_truncation_is_drawn_as_decoded() {
    let pixels: Vec<u8> = (0..16 * 16).map(|i| (i * 37 % 251) as u8).collect();
    let baseline = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 16,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let scan = segments(&baseline).last().unwrap().2;
    let progressive = std::fs::read(fixtures().join("dct_scans600.jpg")).unwrap();
    let sos = |at: &usize| progressive[*at..].starts_with(b"\xff\xda");
    let third = (0..progressive.len()).filter(sos).nth(2).unwrap();
    let dict =
        b"/Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode";
    let whole = xobject(dict, &baseline).unwrap().notes;
    assert!(whole.not_ready.is_empty() && whole.warnings.is_empty() && whole.drawn.is_empty());
    for (name, cut) in [
        ("baseline", &baseline[..(scan + baseline.len()) / 2]),
        ("progressive", &progressive[..third]),
    ] {
        let got = xobject(dict, cut).unwrap();
        let twin = xobject(dict, &[cut, b"\xff\xd9"].concat()).unwrap();
        assert_eq!(got.rows, twin.rows, "{name}");
        assert!(twin.notes.not_ready.is_empty(), "{name}: {:?}", twin.notes);
        let [entry] = &got.notes.not_ready[..] else {
            panic!("{name}: {:?}", got.notes);
        };
        assert!(entry.contains("JWRN_JPEG_EOF"), "{name}: {entry}");
        let [drawn] = &got.notes.drawn[..] else {
            panic!("{name}: {:?}", got.notes);
        };
        assert_eq!(drawn.was.as_ref(), Some(entry), "{name}");
        let entry = entry.clone();
        let notes = got.notes.undrawn();
        assert!(notes.repairs.is_empty(), "{name}: {notes:?}");
        assert_eq!(notes.not_ready, [entry], "{name}");
    }
}

/// A baseline JPEG with a marker the decoder stops at (`FF 0A`) inside its scan is drawn as
/// decoded: the rows of the same data with EOI there, the `not_ready` entry and the drawn note
/// that stands for it. A progressive one with it in the third scan is an error: gs does not draw
/// it.
#[test]
fn dct_fault_after_the_rows_is_drawn_as_decoded() {
    let pixels: Vec<u8> = (0..16 * 16).map(|i| (i * 37 % 251) as u8).collect();
    let baseline = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 16,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let dict =
        b"/Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode";
    let with = |jpeg: &[u8], at: usize, marker: &[u8]| {
        assert_ne!(jpeg[at - 1], 0xFF, "inside a marker or a stuffed byte");
        [&jpeg[..at], marker, &jpeg[at..]].concat()
    };
    let scan = segments(&baseline).last().unwrap().2;
    let at = (scan + baseline.len()) / 2;
    let got = xobject(dict, &with(&baseline, at, b"\xff\x0a")).unwrap();
    let twin = xobject(dict, &with(&baseline, at, b"\xff\xd9")).unwrap();
    assert_eq!(got.rows, twin.rows);
    assert!(twin.notes.not_ready.is_empty(), "{:?}", twin.notes);
    let ([entry], [drawn]) = (&got.notes.not_ready[..], &got.notes.drawn[..]) else {
        panic!("{:?}", got.notes);
    };
    assert_eq!(drawn.was.as_ref(), Some(entry));

    let progressive = std::fs::read(fixtures().join("dct_scans600.jpg")).unwrap();
    let sos = |at: &usize| progressive[*at..].starts_with(b"\xff\xda");
    let third = (0..progressive.len()).filter(sos).nth(2).unwrap();
    let length = usize::from(u16::from_be_bytes([
        progressive[third + 2],
        progressive[third + 3],
    ]));
    let broken = with(&progressive, third + 2 + length, b"\xff\x0a");
    match xobject(dict, &broken) {
        Err(Error::Repair(text)) => assert!(text.contains("did not decompress"), "{text}"),
        other => panic!("{:?}", other.map(|g| g.notes)),
    }
}

/// An 8×8 JPEG with constant `pixel` samples (CMYK) at quality 100 (a quantisation table of ones: a
/// constant block decodes exactly, as in §9 K1–K7); `ycc` is YCCK (Adobe transform 2), otherwise
/// CMYK (Adobe transform 0).
fn cmyk_jpeg(pixel: [u8; 4], ycc: bool) -> Vec<u8> {
    let data: Vec<u8> = pixel.iter().copied().cycle().take(8 * 8 * 4).collect();
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 8,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Cmyk,
            data: &data,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality: 100,
            ycc: Some(ycc),
            ..ifpdf_jpeg::EncodeOptions::default()
        },
    )
    .unwrap()
}

/// The same JPEG without the `marker` segment.
fn without(jpeg: &[u8], marker: u8) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    let mut tail_from = 2;
    for (m, from, to) in segments(jpeg) {
        if m != marker {
            out.extend_from_slice(&jpeg[from..to]);
        }
        tail_from = to;
    }
    out.extend_from_slice(&jpeg[tail_from..]);
    out
}

/// §9 K2–K6 (gs measurement): CMYK with Adobe 0 and without APP14: plate = sample; YCCK (Adobe 2):
/// C, M, Y = 255 − RGB after YCbCr, K as is (Y = Cb = Cr = 128 → C = M = Y = 7F);
/// `/ColorTransform` is not read. The `ifpdf-image` rows are the CMYK pixels of the plates (for
/// `DeviceCMYK` the value is the sample, §3.6).
#[test]
fn dct_cmyk_and_ycck_k2_to_k6() {
    let dict = |parms: &str| {
        format!(
            "/Width 8 /Height 8 /ColorSpace /DeviceCMYK /BitsPerComponent 8 /Filter /DCTDecode{parms}"
        )
    };
    let pixels = |got: &Got| -> Vec<[u8; 4]> {
        got.rows
            .concat()
            .chunks(4)
            .map(|p| p.try_into().unwrap())
            .collect()
    };
    // K2: Adobe 0 means no inversion; K3: without APP14 the same; K6: /ColorTransform 1 is not
    // read.
    let cmyk = cmyk_jpeg([10, 60, 120, 200], false);
    assert_eq!(
        ifpdf_jpeg::read_header(&cmyk, &ifpdf_jpeg::Limits::default())
            .unwrap()
            .adobe_transform,
        Some(0)
    );
    let bare = without(&cmyk, 0xEE);
    assert_eq!(
        ifpdf_jpeg::read_header(&bare, &ifpdf_jpeg::Limits::default())
            .unwrap()
            .adobe_transform,
        None
    );
    for (case, jpeg, parms) in [
        ("K2", &cmyk, ""),
        ("K3", &bare, ""),
        ("K6", &cmyk, " /DecodeParms <</ColorTransform 1>>"),
    ] {
        let got = xobject(dict(parms).as_bytes(), jpeg).unwrap();
        assert_eq!(pixels(&got), vec![[0x0A, 0x3C, 0x78, 0xC8]; 64], "{case}");
        assert!(got.notes.warnings.is_empty(), "{case}: {:?}", got.notes);
    }
    // K4: YCCK; K5: /ColorTransform 0 is not read.
    let ycck = cmyk_jpeg([127, 127, 127, 30], true);
    assert_eq!(
        ifpdf_jpeg::read_header(&ycck, &ifpdf_jpeg::Limits::default())
            .unwrap()
            .adobe_transform,
        Some(2)
    );
    let raw = ifpdf_jpeg::decode(
        &ycck,
        &ifpdf_jpeg::Limits::default(),
        Some(ifpdf_jpeg::JpegColor::Cmyk),
    )
    .unwrap();
    assert_eq!(
        &raw.data[..4],
        [128, 128, 128, 30],
        "file samples Y Cb Cr K"
    );
    for (case, parms) in [("K4", ""), ("K5", " /DecodeParms <</ColorTransform 0>>")] {
        let got = xobject(dict(parms).as_bytes(), &ycck).unwrap();
        assert_eq!(pixels(&got), vec![[0x7F, 0x7F, 0x7F, 0x1E]; 64], "{case}");
    }
}

/// M3: Adobe transform 2 on three components is YCbCr with a libjpeg warning; gs is silent, the
/// pixels equal `djpeg`: class 2 (`notes.warn`), not G and not R7+.
#[test]
fn dct_unknown_adobe_transform_is_class_2() {
    let pixels: Vec<u8> = (0..16 * 8 * 3).map(|i| (i * 53 % 241) as u8).collect();
    let mut jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions {
            ycc: Some(false),
            ..ifpdf_jpeg::EncodeOptions::default()
        },
    )
    .unwrap();
    let (_, from, _) = segments(&jpeg)
        .into_iter()
        .find(|(m, _, _)| *m == 0xEE)
        .unwrap();
    // APP14: FF EE, length, 'Adobe', version, two flag words, transform.
    assert_eq!(&jpeg[from + 4..from + 9], b"Adobe");
    assert_eq!(jpeg[from + 15], 0);
    jpeg[from + 15] = 2;
    let limits = ifpdf_jpeg::Limits::default();
    let ycc = ifpdf_jpeg::decode(&jpeg, &limits, Some(ifpdf_jpeg::JpegColor::YCbCr)).unwrap();
    assert!(!ycc.warning_codes.is_empty());
    let got = xobject(
        b"/Width 16 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
        &jpeg,
    )
    .unwrap();
    assert_eq!(got.rows.concat(), ycc.data);
    assert!(
        got.notes
            .warnings
            .iter()
            .any(|w| w.contains("JPEG decoder")),
        "{:?}",
        got.notes
    );
    assert!(
        got.notes.repairs.is_empty() && got.notes.not_ready.is_empty(),
        "{:?}",
        got.notes
    );
}

/// M3: 12-bit precision: gs says 'recoverable image error' and does not draw it (G); the facade
/// does not decompress it, but reads the header.
#[test]
fn dct_precision_12_is_repair() {
    let pixels = vec![77u8; 8 * 8];
    let mut jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 8,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let (_, from, _) = segments(&jpeg)
        .into_iter()
        .find(|(m, _, _)| *m == 0xC0)
        .unwrap();
    jpeg[from + 4] = 12;
    let dict = b"/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode";
    match xobject(dict, &jpeg) {
        Err(Error::Repair(text)) => assert!(text.contains("12"), "{text}"),
        other => panic!("{:?}", other.map(|g| g.notes)),
    }
}

/// R13: the scan limit (500) is a `Limit` with `what` = `max_scans`, not codec memory, by the count
/// of SOS markers before decompression: `need` is the number of scans. The fixture is `cjpeg
/// -progressive` with 600 repeats of the last scan: 6 scans of a simple progression of one
/// component (libjpeg-turbo `jcparam.c`, `jpeg_simple_progression`: 2 DC + 4 AC) and 600 repeats;
/// `djpeg -verbose -verbose` prints 606 'Start Of Scan'.
///
#[test]
fn dct_scans_over_facade_limit_are_max_scans() {
    let jpeg = std::fs::read(fixtures().join("dct_scans600.jpg")).unwrap();
    assert!(
        ifpdf_jpeg::read_header(&jpeg, &ifpdf_jpeg::Limits::default())
            .unwrap()
            .progressive
    );
    let dict =
        b"/Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode";
    match xobject(dict, &jpeg) {
        Err(Error::Limit { what, need, limit }) => {
            assert_eq!((what, need, limit), ("max_scans", 6 + 600, 500));
        }
        other => panic!("{:?}", other.map(|g| g.notes)),
    }
}

/// `image_work` charged for the image of a page with the content `content`, on an error too, and its
/// rows.
fn work_of(
    content: &[u8],
    resources: &[u8],
    objects: &[(u32, Vec<u8>)],
) -> (usize, Result<Vec<u8>, Error>) {
    let doc = open(&pdf(content, resources, objects));
    let image = images(&doc).remove(0);
    let start = 1usize << 40;
    let mut work = ifpdf_model::filter::Work::new(start);
    let limits = Limits::default();
    let mut rows = Vec::new();
    let result = ifpdf_image::open(&doc, &image, image.inline_data(), &limits, &mut work)
        .and_then(|mut opened| {
            opened.rows(&mut work, |_, row| {
                rows.extend_from_slice(row);
                ifpdf_content::Flow::Continue
            })
        })
        .map(|_| rows);
    (start - work.left(), result)
}

/// [`work_of`] of an image that decodes: the charge and the bytes of the returned rows.
fn work_spent(content: &[u8], resources: &[u8], objects: &[(u32, Vec<u8>)]) -> (usize, usize) {
    let (spent, rows) = work_of(content, resources, objects);
    (spent, rows.unwrap().len())
}

/// The chain before an image codec charges the output of every filter, at each place that reads one
/// (DCT and CCITT, JPX, JBIG2, `/JBIG2Globals`): data plain and behind Flate charge the same,
/// behind ASCIIHex and Flate more by the Flate data. A chain that fails charges what it did, and
/// one that gives nothing half of what it read.
#[test]
fn codec_input_charges_every_filter() {
    let hex = |data: &[u8]| {
        let mut out: Vec<u8> = data
            .iter()
            .flat_map(|b| format!("{b:02x}").into_bytes())
            .collect();
        out.push(b'>');
        out
    };
    let run = |dict: String, data: &[u8], extra: &[(u32, Vec<u8>)]| {
        let dict = format!("/Type /XObject /Subtype /Image {dict}");
        let mut objects = vec![(11, stream(dict.as_bytes(), data))];
        objects.extend_from_slice(extra);
        work_of(
            b"q 10 0 0 10 0 0 cm /Im1 Do Q",
            b"<</XObject <</Im1 11 0 R>>>>",
            &objects,
        )
    };
    let read = |name: &str| std::fs::read(fixtures().join(name)).unwrap();
    let pixels: Vec<u8> = (0..16 * 8).map(|i| (i * 37 % 251) as u8).collect();
    let jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let gray = "/Width 16 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let bilevel = "/Width 32 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1";
    let globals = read("K26.globals");
    let of_globals = "<</JBIG2Globals 6 0 R>>";
    for (route, keys, codec, data, parms) in [
        ("DCT", gray, "/DCTDecode", jpeg, "null"),
        (
            "JPX",
            "/Width 8 /Height 1 /ColorSpace /DeviceCMYK",
            "/JPXDecode",
            read("prec5_cmyk.jp2"),
            "null",
        ),
        (
            "JBIG2",
            bilevel,
            "/JBIG2Decode",
            read("K26.jb2"),
            of_globals,
        ),
        (
            "globals",
            bilevel,
            "/JBIG2Decode",
            globals.clone(),
            of_globals,
        ),
    ] {
        let flate = zlib(&data);
        let encoded = [
            ("", "", data.clone()),
            ("/FlateDecode", "null", flate.clone()),
            ("/ASCIIHexDecode /FlateDecode", "null null", hex(&flate)),
        ];
        let [plain, one, two] = encoded.map(|(filters, nulls, data)| {
            let (spent, rows) = if route == "globals" {
                let globals = stream(format!("/Filter [{filters}]").as_bytes(), &data);
                run(
                    format!("{keys} /Filter {codec} /DecodeParms {parms}"),
                    &read("K26.jb2"),
                    &[(6, globals)],
                )
            } else {
                run(
                    format!("{keys} /Filter [{filters} {codec}] /DecodeParms [{nulls} {parms}]"),
                    &data,
                    &[(6, stream(b"", &globals))],
                )
            };
            (spent, rows.unwrap_or_else(|e| panic!("{route}: {e}")))
        });
        assert!(plain.0 >= data.len(), "{route}");
        assert_eq!(one, plain, "{route}: one filter");
        assert_eq!(two.0, plain.0 + flate.len(), "{route}: two filters");
        assert_eq!(two.1, plain.1, "{route}: two filters");
    }
    // The first Flate gives 1,000 spaces, which are no zlib data: the chain fails.
    let spaces = vec![b' '; 1000];
    let (spent, rows) = run(
        format!("{gray} /Filter [/FlateDecode /FlateDecode /DCTDecode]"),
        &zlib(&spaces),
        &[],
    );
    assert!(rows.is_err());
    assert_eq!(spent, 1000, "a failed chain");
    // 1,001 bytes that give nothing.
    let blank = [&spaces[..], b">"].concat();
    let (spent, rows) = run(
        format!("{gray} /Filter [/ASCIIHexDecode /DCTDecode]"),
        &blank,
        &[],
    );
    assert!(rows.is_err());
    assert_eq!(spent, 500, "input that gives nothing");
    let content = [
        b"q 10 0 0 10 0 0 cm BI /W 16 /H 8 /CS /G /BPC 8 /F [/AHx /DCT] ID ".as_slice(),
        &blank,
        b"\nEI Q",
    ]
    .concat();
    let (spent, rows) = work_of(&content, b"<<>>", &[]);
    assert!(rows.is_err());
    assert_eq!(spent, 500, "inline input that gives nothing");
}

/// `image_work` charges the codec input (the output of the filters before it, including what was
/// read at open), `/JBIG2Globals` and the data without a filter (as much as the image will take),
/// on top of the codec output, which equals the rows; for CCITT and JBIG2 the pixels stand instead
/// of the output: W·H rows for CCITT, for JBIG2 the page and the regions of the segment scan a
/// pass: the strict and the lax one stop at the garbage of `/JBIG2Globals`, a third reads the data
/// without it.
#[test]
fn image_work_counts_codec_input_globals_and_raw_data() {
    let xobject_page = |dict: &[u8], data: &[u8], extra: &[(u32, Vec<u8>)]| {
        let mut objects = vec![(
            11,
            stream(
                &[b"/Type /XObject /Subtype /Image ".as_slice(), dict].concat(),
                data,
            ),
        )];
        objects.extend_from_slice(extra);
        work_spent(
            b"q 10 0 0 10 0 0 cm /Im1 Do Q",
            b"<</XObject <</Im1 11 0 R>>>>",
            &objects,
        )
    };
    // Without a filter: an XObject smaller than, exactly and larger than W·H; an inline image (its
    // data is exactly W·H by the dictionary).
    let gray = b"/Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8";
    for len in [10usize, 16, 46] {
        let data: Vec<u8> = (0..len).map(|i| i as u8).collect();
        let (spent, _) = xobject_page(gray, &data, &[]);
        assert_eq!(spent, len.min(16), "XObject, {len} bytes");
    }
    let content = [
        b"q 10 0 0 10 0 0 cm BI /W 4 /H 4 /CS /G /BPC 8 ID ".as_slice(),
        &[0x40; 16],
        b"\nEI Q",
    ]
    .concat();
    assert_eq!(work_spent(&content, b"<<>>", &[]), (16, 16), "inline");
    // CCITT: the input is read at `rows`.
    let ccitt = std::fs::read(fixtures().join("K12.ccitt")).unwrap();
    let (spent, rows) = xobject_page(
        b"/Width 32 /Height 8 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms <</K -1 /Columns 32>>",
        &ccitt,
        &[],
    );
    assert_eq!((rows, spent - 32 * 8), (32, ccitt.len()), "CCITT");
    // DCT behind Flate: the codec input is the Flate output.
    let pixels: Vec<u8> = (0..16 * 8).map(|i| (i * 37 % 251) as u8).collect();
    let jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 16,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &pixels,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let (spent, rows) = xobject_page(
        b"/Width 16 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter [/FlateDecode /DCTDecode]",
        &zlib(&jpeg),
        &[],
    );
    assert_eq!((rows, spent - rows), (128, jpeg.len()), "DCT behind Flate");
    // JBIG2: the input is read at open, plus `/JBIG2Globals`.
    let jbig2 = std::fs::read(fixtures().join("K26.jb2")).unwrap();
    let globals = std::fs::read(fixtures().join("K26.globals")).unwrap();
    let (spent, rows) = xobject_page(
        b"/Width 32 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode /DecodeParms <</JBIG2Globals 6 0 R>>",
        &jbig2,
        &[(6, stream(b"", &globals))],
    );
    let scan = ifpdf_image::scan(&jbig2).unwrap();
    let (w, h, _) = scan.page.unwrap();
    let passes = 3;
    let pixels = passes * (u64::from(w) * u64::from(h) + scan.regions_area);
    assert!(pixels >= passes * 32 * 8, "{pixels}");
    assert_eq!(
        (rows, (spent - jbig2.len() - globals.len()) as u64),
        (32, pixels),
        "JBIG2"
    );
}

//
fn s196_pattern() -> Vec<u8> {
    (0..6usize)
        .flat_map(|r| (0..12usize).map(move |c| ((37 + 29 * r + 17 * c) % 256) as u8))
        .collect()
}

/// PNG Paeth predictor rows (RFC 2083 §6.6) of `columns` bytes, bpp 1; a last partial row is
/// encoded over its own bytes, as `png` of `s196_e1_gen.py`.
fn paeth_rows(data: &[u8], columns: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut prev = vec![0u8; columns];
    for row in data.chunks(columns) {
        out.push(4);
        for (j, &x) in row.iter().enumerate() {
            let a = if j > 0 { row[j - 1] } else { 0 };
            let (b, c) = (prev[j], if j > 0 { prev[j - 1] } else { 0 });
            let p = i16::from(a) + i16::from(b) - i16::from(c);
            let (pa, pb, pc) = (
                (p - i16::from(a)).abs(),
                (p - i16::from(b)).abs(),
                (p - i16::from(c)).abs(),
            );
            let pred = if pa <= pb && pa <= pc {
                a
            } else if pb <= pc {
                b
            } else {
                c
            };
            out.push(x.wrapping_sub(pred));
        }
        prev[..row.len()].copy_from_slice(row);
    }
    out
}

/// A predictor tail wholly past the image is class 2, not a drawn kind (inks and downsample would
/// refuse a whole image); inline data keeps the tail switch off; E1 after a JBIG2 output stays G
/// (not measured), not drawn.
#[test]
fn s196_short_data_by_codec_and_predictor_tail() {
    let raw = s196_pattern();
    let gray = "/Width 12 /Height 6 /ColorSpace /DeviceGray /BitsPerComponent 8";
    // Six whole PNG rows of 12 bytes and a seventh of its tag and 2 bytes.
    let mut png: Vec<u8> = raw
        .chunks(12)
        .flat_map(|row| [&[0u8][..], row].concat())
        .collect();
    png.extend_from_slice(&[0, 1, 2]);
    let dict = format!("{gray} /Filter /FlateDecode /DecodeParms <</Predictor 15 /Columns 12>>");
    let got = xobject(dict.as_bytes(), &zlib(&png)).unwrap();
    assert_eq!(got.rows.concat(), raw);
    assert!(got.notes.drawn.is_empty(), "{:?}", got.notes);
    assert!(
        got.notes
            .warnings
            .iter()
            .any(|w| w.contains("incomplete last predictor row")),
        "{:?}",
        got.notes
    );
    // The Flate data of T1 (Paeth, rows of 10 bytes: 7 whole and 2) as an inline image.
    let data = zlib(&paeth_rows(&raw, 10));
    let got = inline(
        b"/W 12 /H 6 /CS /G /BPC 8 /F /Fl /DP <</Predictor 15 /Columns 10>>",
        &data,
    )
    .unwrap();
    assert_eq!(got.rows.concat(), raw[..60]);
    let notes = format!("{:?}", got.notes);
    assert!(!notes.contains("predictor row"), "{notes}");
    // A JBIG2 page of 32 × 8 under /Height 12.
    let fields = tsv("jbig2k.tsv")
        .into_iter()
        .find(|f| !fixtures().join(format!("{}.globals", f[0])).exists())
        .unwrap();
    let data = std::fs::read(fixtures().join(format!("{}.jb2", fields[0]))).unwrap();
    let got = xobject(
        b"/Width 32 /Height 12 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
        &data,
    )
    .unwrap();
    assert!(
        got.notes
            .repairs
            .iter()
            .any(|r| r.contains("data is less than W·H"))
            && got.notes.drawn.is_empty(),
        "{:?}",
        got.notes
    );
}

/// An unfiltered gray 8-bit 12 × 6 XObject stream, `short` bytes short of W·H, with `gap`
/// between the data and `endstream`.
fn short_before_endstream(short: usize, gap: &[u8]) -> Got {
    let raw = s196_pattern();
    let data = &raw[..raw.len() - short];
    let mut object = format!(
        "<</Type /XObject /Subtype /Image /Width 12 /Height 6 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length {}>>stream\n",
        data.len()
    )
    .into_bytes();
    object.extend_from_slice(data);
    object.extend_from_slice(gap);
    object.extend_from_slice(b"endstream");
    xobject_with(b"", b"", &[(11, object)], &Limits::default()).unwrap()
}

/// T2 (rule T): the measured end-of-line bytes before `endstream` complete short unfiltered data,
/// never past the shortfall; any other gap is not measured and E1 stays G.
#[test]
fn s196_bytes_before_endstream() {
    let raw = s196_pattern();
    let e1 = |notes: &[String]| notes.iter().any(|t| t.contains("data is less than W·H"));
    let taken = |notes: &[String]| notes.iter().any(|t| t.contains("before endstream taken"));
    let texts = |notes: &[ifpdf_image::DrawnNote]| -> Vec<String> {
        notes.iter().map(|note| note.text.clone()).collect()
    };
    for (short, gap, last) in [
        (1, &b"\n"[..], &b"\x0a"[..]),
        (2, b"\r\n", b"\x0d\x0a"),
        (1, b"\r\n", b"\x0d"),
    ] {
        let got = short_before_endstream(short, gap);
        let name = format!("{short} short, {gap:?}");
        assert_eq!(got.rows.len(), 6, "{name}");
        let all = got.rows.concat();
        assert_eq!(all[..72 - short], raw[..72 - short], "{name}");
        assert_eq!(&all[72 - short..], last, "{name}");
        assert!(
            taken(&texts(&got.notes.drawn)) && !e1(&texts(&got.notes.drawn)),
            "{name}: {:?}",
            got.notes
        );
        assert!(got.notes.repairs.is_empty(), "{name}: {:?}", got.notes);
        assert!(
            !got.notes
                .warnings
                .iter()
                .any(|w| w.contains("data is more than W·H")),
            "{name}: {:?}",
            got.notes
        );
    }
    let got = short_before_endstream(2, b"\n");
    assert_eq!(got.rows.len(), 5);
    assert!(
        taken(&texts(&got.notes.drawn)) && e1(&texts(&got.notes.drawn)),
        "{:?}",
        got.notes
    );
    for gap in [&b"\t\n"[..], b"  \r\n"] {
        let got = short_before_endstream(1, gap);
        assert_eq!(got.rows.len(), 5, "{gap:?}");
        assert!(
            e1(&got.notes.repairs) && got.notes.drawn.is_empty(),
            "{gap:?}: {:?}",
            got.notes
        );
    }
}

/// The images of the first page of `doc` and the warnings of its run.
fn page_run(doc: &ifpdf_model::Document) -> (Vec<ifpdf_content::Image>, Vec<ifpdf_model::Warning>) {
    #[derive(Default)]
    struct Images(Vec<ifpdf_content::Image>);
    impl ifpdf_content::Sink for Images {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, paint: &ifpdf_content::Paint<'_>) -> ifpdf_content::Flow {
            if let ifpdf_content::PaintKind::Image(image) = paint.kind {
                self.0.push(image.clone());
            }
            ifpdf_content::Flow::Continue
        }
    }
    let interpreter = ifpdf_content::Interpreter::new(doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let mut images = Images::default();
    let outcome = interpreter.run(&page, &mut images).unwrap();
    (images.0, outcome.warnings)
}

/// Inline data with a wrong Adler-32 read with the document's kind `adler32`, with no codec and
/// before a codec; `/Crypt /Identity`, `/DecodeParms` without `/Filter` and extra null items; an
/// image XObject whose `/F` names a file reads that file by `/FFilter` (ISO 32000-2, 7.3.8.2), and
/// a missing file skips the image with `pdf.external_file`.
///
#[test]
fn inline_and_xobject_chains_as_gs() {
    use ifpdf_model::{Bytes, Document, Limits as DocLimits, Repair, RepairKind};
    let by_default = Repair::only(RepairKind::ALL.into_iter().filter(|k| k.by_default()));
    let opened = |bytes: Vec<u8>, repair: Repair| {
        Document::open_with(Bytes::from(bytes), &DocLimits::default(), repair).unwrap()
    };
    let first = |doc: &Document| {
        let image = page_run(doc)
            .0
            .into_iter()
            .next()
            .expect("the image is drawn");
        rows_of(doc, &image, &Limits::default())
    };
    let inline_pdf = |dict: &[u8], data: &[u8]| {
        let content = [
            b"q 10 0 0 10 0 0 cm BI ".as_slice(),
            dict,
            b" ID ",
            data,
            b"\nEI Q",
        ]
        .concat();
        pdf(&content, b"<<>>", &[])
    };
    let samples: Vec<u8> = (0..64u8).map(|i| 4 * i).collect();
    let gray = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: 8,
            height: 8,
            pixels: ifpdf_jpeg::Pixels::Gray,
            data: &samples,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let wrong_sum = |data: &[u8]| {
        let mut z = zlib(data);
        let last = z.len() - 1;
        z[last] ^= 1;
        z
    };
    let gray_dict = b"/W 8 /H 8 /CS /G /BPC 8";

    // D4: no codec. The same data with a right sum gives the rows.
    let plain = inline_pdf(
        &[gray_dict.as_slice(), b" /F /Fl"].concat(),
        &wrong_sum(&samples),
    );
    let got = first(&opened(plain.clone(), by_default)).unwrap();
    assert_eq!(got.rows.concat(), samples);
    assert!(
        got.notes
            .warnings
            .iter()
            .any(|w| w.starts_with("pdf.repair_adler32: ")),
        "{:?}",
        got.notes
    );
    let got = first(&opened(plain, Repair::off())).unwrap();
    assert!(!got.notes.repairs.is_empty(), "{:?}", got.notes);
    // D4: a codec after `/Fl`: the rows of the same JPEG under a right sum.
    let dct_dict = [gray_dict.as_slice(), b" /F [/Fl /DCT]"].concat();
    let right = first(&opened(inline_pdf(&dct_dict, &zlib(&gray)), Repair::off())).unwrap();
    let chained = inline_pdf(&dct_dict, &wrong_sum(&gray));
    let got = first(&opened(chained.clone(), by_default)).unwrap();
    assert_eq!(got.rows, right.rows);
    assert!(
        got.notes
            .warnings
            .iter()
            .any(|w| w.starts_with("pdf.repair_adler32: ")),
        "{:?}",
        got.notes
    );
    assert!(matches!(
        first(&opened(chained, Repair::off())),
        Err(Error::Repair(_))
    ));
    // D3 in the image chain: extra null items with the `pdf.gs_reading` image warning.
    let got = inline(
        &[gray_dict.as_slice(), b" /F [/Fl] /DP [null null]"].concat(),
        &zlib(&samples),
    )
    .unwrap();
    assert_eq!(got.rows.concat(), samples);
    assert!(
        got.notes
            .warnings
            .iter()
            .any(|w| w.starts_with("pdf.gs_reading: ")),
        "{:?}",
        got.notes
    );

    // D1 and D3 on image XObjects.
    let xdict = b"/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 ";
    let got = xobject(
        &[
            xdict.as_slice(),
            b"/Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /Identity >> null]",
        ]
        .concat(),
        &zlib(&samples),
    )
    .unwrap();
    assert_eq!(got.rows.concat(), samples);
    assert!(!got.notes.standard.is_empty(), "{:?}", got.notes);
    let got = xobject(
        &[
            xdict.as_slice(),
            b"/DecodeParms << /Predictor 12 /Columns 8 >>",
        ]
        .concat(),
        &samples,
    )
    .unwrap();
    assert_eq!(got.rows.concat(), samples);

    // D8: `/F` to a present file, read by `/FFilter`: the rows of the same JPEG inside the file.
    let folder = std::env::temp_dir().join(format!(
        "inline_and_xobject_chains_as_gs-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    std::fs::write(folder.join("d.jpg"), &gray).unwrap();
    let inside = xobject(&[xdict.as_slice(), b"/Filter /DCTDecode"].concat(), &gray).unwrap();
    let external = |entries: &[u8]| {
        let object = stream(
            &[
                b"/Type /XObject /Subtype /Image ".as_slice(),
                xdict,
                entries,
            ]
            .concat(),
            b"junk bytes between stream and endstream",
        );
        let bytes = pdf(
            b"q 10 0 0 10 0 0 cm /Im1 Do Q",
            b"<</XObject <</Im1 11 0 R>>>>",
            &[(11, object)],
        );
        let mut doc = opened(bytes, Repair::off());
        doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
        doc
    };
    let doc = external(b"/F (d.jpg) /FFilter /DCTDecode");
    let got = first(&doc).unwrap();
    assert_eq!(got.rows, inside.rows);
    assert!(!got.notes.standard.is_empty(), "{:?}", got.notes);
    // D8: a missing file: the image is not drawn, `pdf.external_file`.
    let doc = external(b"/F (missing.jpg) /FFilter /DCTDecode");
    let (images, warnings) = page_run(&doc);
    assert!(images.is_empty());
    assert!(
        warnings.iter().any(|w| w.code == "pdf.external_file"),
        "{warnings:?}"
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Removes a test's temporary folder when the test ends, also when an assertion fails
/// first.
struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The decode's counted peak within the layout's W (`Layout::codec_memory`): peak ≤ W ≤ 1.25 · peak +
/// 256 KiB. The tiled images hold the terms of W that the small fixtures hide under its 256 KiB:
/// several tiles are copied into the image, and 64 of them have tables of their own. Of the first
/// two the peak is also below two sets of planes: nothing copies them. The last image, 8192 × 4096
/// gray with opacity, is that of the opacity channel decoded alone: OpenJPEG's tables grow with the
/// samples of the skipped component too. `blocks_4` and `precincts_32` are images of small code
/// blocks and precincts, whose tables pass the samples.
///
#[test]
fn jpx_codec_memory_bounds_the_counted_peak() {
    for (name, copied) in [
        ("../../../ifpdf-jpx/tests/fixtures/cmyk8_97.jp2", false),
        ("tiles_1.jp2", true),
        ("tiles_2.jp2", true),
        ("tiles_64.jp2", false),
        ("blocks_4.jp2", false),
        ("precincts_32.jp2", false),
    ] {
        let data = std::fs::read(fixtures().join(name)).unwrap();
        let header = ifpdf_jpx::read_header(&data, &Default::default()).unwrap();
        let space = ["Gray", "CMYK"][usize::from(header.components.len() > 1)];
        let dict = format!(
            "/Width {} /Height {} /ColorSpace /Device{space} /Filter /JPXDecode",
            header.width, header.height
        );
        let got = xobject(dict.as_bytes(), &data).unwrap();
        let options = ifpdf_jpx::Options {
            raw_palette: false,
            strict: true,
        };
        let peak = ifpdf_jpx::decode_view(&data, &Default::default(), &options, |view| {
            view.peak_memory
        })
        .unwrap();
        let w = got.layout.codec_memory;
        assert!(
            peak <= w && w <= peak + peak / 4 + (256 << 10),
            "{name}: peak {peak}, W {w}"
        );
        let planes = ifpdf_jpx::planes_memory(&header, &options);
        assert!(!copied || peak < 2 * planes, "{name}: peak {peak}");
    }
    let data = std::fs::read(fixtures().join(GRAY_ALPHA)).unwrap();
    let peak = ifpdf_jpx::decode_component(&data, &Default::default(), 1, |view| view.peak_memory)
        .unwrap();
    let (layout, _) = opacity_rows(&data, &Limits::default()).unwrap();
    let w = layout.codec_memory;
    assert!(
        peak <= w && w <= peak + peak / 4 + (256 << 10),
        "{GRAY_ALPHA}: peak {peak}, W {w}"
    );
}

/// 8192 × 4096 gray with an opacity channel.
const GRAY_ALPHA: &str = "../../../ifpdf-render/tests/fixtures/jpx_gray_alpha_8192x4096.jp2";

/// The layout of the opacity channel of a gray JPX image and the number of its rows, decoded.
fn opacity_rows(data: &[u8], limits: &Limits) -> Result<(ifpdf_image::Layout, usize), Error> {
    let header = ifpdf_jpx::read_header(data, &Default::default()).unwrap();
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray \
         /SMaskInData 1 /Filter /JPXDecode",
        header.width, header.height
    );
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(11, stream(dict.as_bytes(), data))],
    );
    let doc = open(&bytes);
    let image = images(&doc).into_iter().next().expect("the image is drawn");
    let mut work = Work::new(usize::MAX);
    let ifpdf_image::Opacity::Channel(mut opened) =
        ifpdf_image::opacity(&doc, &image, limits, &mut work)?
    else {
        panic!("the opacity");
    };
    let mut rows = 0;
    opened.rows(&mut work, |_, _| {
        rows += 1;
        ifpdf_content::Flow::Continue
    })?;
    Ok((opened.layout(), rows))
}

/// The least `codec_memory` that lets an image pass is the `need` of the refusal one byte below
/// it, and the image then decodes. `image_bytes` picks the clause: beside the output alone the
/// planes count, with W less half the planes more the sum of both limits. The opacity channel
/// decoded alone keeps to it too: by the first clause OpenJPEG has only W, and what W holds beside
/// the planes counts like them, or a header of many components would raise OpenJPEG's budget past
/// both limits.
#[test]
fn jpx_least_codec_memory_is_the_need() {
    let path = fixtures().join("../../../ifpdf-jpx/tests/fixtures/cmyk8_97.jp2");
    let data = std::fs::read(path).unwrap();
    let run = |limits: &Limits| {
        let dict = b"/Width 64 /Height 48 /ColorSpace /DeviceCMYK /Filter /JPXDecode";
        xobject_with(dict, &data, &[], limits)
    };
    let w = run(&Limits::default()).unwrap().layout.codec_memory;
    let output = 64 * 48 * 4;
    let planes = 4 * output;
    for (image_bytes, least) in [(output, planes), (output + w - planes / 2, planes / 2)] {
        let limits = |codec_memory| Limits {
            image_bytes,
            codec_memory,
        };
        assert_eq!(run(&limits(least)).unwrap().rows.len(), 48);
        match run(&limits(least - 1)) {
            Err(Error::Limit { what, need, limit }) => {
                assert_eq!((what, need, limit), ("codec_memory", least, least - 1));
            }
            other => panic!("{:?}", other.map(|got| got.rows.len())),
        }
    }
    let data = std::fs::read(fixtures().join(GRAY_ALPHA)).unwrap();
    let output = 8192 * 4096;
    let least = 4 * output;
    let run = |codec_memory| {
        let limits = Limits {
            image_bytes: output,
            codec_memory,
        };
        opacity_rows(&data, &limits).map(|(_, rows)| rows)
    };
    assert!(matches!(run(least), Ok(4096)), "{:?}", run(least));
    let refused = run(least - 1);
    assert!(
        matches!(refused, Err(Error::Limit { what: "codec_memory", need, .. }) if need == least),
        "{refused:?}"
    );
    // A small opacity beside 31 full-size components: OpenJPEG's tables count, not the planes.
    let data = std::fs::read(fixtures().join("alpha_small_of_32.jp2")).unwrap();
    let image_bytes = 512 * 512;
    let planes = 64 * 64 * 4;
    let (layout, _) = opacity_rows(&data, &Limits::default()).unwrap();
    let least = layout.codec_memory - planes;
    let run = |codec_memory| {
        let limits = Limits {
            image_bytes,
            codec_memory,
        };
        opacity_rows(&data, &limits).map(|(_, rows)| rows)
    };
    assert!(matches!(run(least), Ok(512)), "{:?}", run(least));
    for codec_memory in [least - 1, planes] {
        let refused = run(codec_memory);
        assert!(
            matches!(refused, Err(Error::Limit { what: "codec_memory", need, .. }) if need == least),
            "{refused:?}"
        );
    }
}

/// The colour of a JPX image with the dictionary entries `keys`, divided by the opacity or not, and
/// its opacity channel.
fn both(data: &[u8], keys: &str, divided: bool) -> (Got, Got) {
    let header = ifpdf_jpx::read_header(data, &Default::default()).unwrap();
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {} /Height {} {keys} /Filter /JPXDecode",
        header.width, header.height
    );
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(11, stream(dict.as_bytes(), data))],
    );
    let doc = open(&bytes);
    let image = images(&doc).into_iter().next().expect("the image is drawn");
    let mut work = Work::new(usize::MAX);
    let mut read = |mut opened: ifpdf_image::Opened| {
        let layout = opened.layout();
        let mut rows = Vec::new();
        let notes = opened
            .rows(&mut work, |_, row| {
                rows.push(row.to_vec());
                ifpdf_content::Flow::Continue
            })
            .unwrap();
        Got {
            layout,
            rows,
            notes,
        }
    };
    let limits = Limits::default();
    let mut work = Work::new(usize::MAX);
    let Ok(ifpdf_image::Opacity::Channel(opacity)) =
        ifpdf_image::opacity(&doc, &image, &limits, &mut work)
    else {
        panic!("the opacity");
    };
    let opacity = read(*opacity);
    let mut colour = ifpdf_image::open(&doc, &image, None, &limits, &mut work).unwrap();
    if divided {
        colour = colour.divided_by_opacity();
    }
    (read(colour), opacity)
}

/// The rows of the opacity channel are its samples, whether the component is decoded alone or not,
/// in its own depth and past a palette, whose indices the colour then holds alone. Its layout has a
/// space of its own though the dictionary names one: the store of kept rows tells the two readings
/// of a stream apart by it.
#[test]
fn jpx_opacity_channel_rows() {
    let jpx = |name: &str| {
        let path = fixtures().join("../../../ifpdf-jpx/tests/fixtures");
        std::fs::read(path.join(name)).unwrap()
    };
    for (name, component) in [("gray_alpha_cdef.jp2", 1), ("alpha_first_cdef.jp2", 0)] {
        let data = jpx(name);
        // The components as they stand in the stream, without `cdef`.
        let raw = ifpdf_jpx::Options {
            raw_palette: true,
            strict: true,
        };
        let planes = ifpdf_jpx::decode(&data, &Default::default(), &raw).unwrap();
        let samples = |c: usize| -> Vec<u8> { planes.planes[c].iter().map(|&v| v as u8).collect() };
        let (colour, opacity) = both(&data, "/ColorSpace /DeviceGray /SMaskInData 1", false);
        assert_eq!(opacity.rows.concat(), samples(component), "{name}");
        assert_eq!(colour.rows.concat(), samples(1 - component), "{name}");
        assert_eq!(opacity.layout.jpx, Some(ifpdf_image::JpxColor::Gray));
        assert_ne!(opacity.layout, colour.layout);
        let first = opacity.notes.standard.iter();
        let first = first.filter(|t| t.contains("before the colour")).count();
        assert_eq!(first, 1 - component, "{name}");
    }

    let grid = || (0..6u32).flat_map(|y| (0..8u32).map(move |x| (x, y)));
    let fixture = |name: &str| std::fs::read(fixtures().join(name)).unwrap();
    let (_, opacity) = both(&fixture("alpha16.jp2"), "/SMaskInData 1", false);
    let want: Vec<u8> = grid()
        .flat_map(|(x, y)| ((x * 7001 + y * 313 + 5) as u16).to_be_bytes())
        .collect();
    assert_eq!((opacity.layout.bits, opacity.rows.concat()), (16, want));

    let space = "/ColorSpace [/Indexed /DeviceRGB 2 <000000808080FFFFFF>] /SMaskInData 1";
    let (indices, opacity) = both(&fixture("alpha_palette.jp2"), space, false);
    let want: Vec<u8> = grid().map(|(x, y)| (30 * x + y) as u8).collect();
    assert_eq!(opacity.rows.concat(), want);
    let want: Vec<u8> = grid().map(|(x, y)| ((x + y) % 3) as u8).collect();
    assert_eq!(indices.rows.concat(), want);
    assert!(indices.notes.repairs.is_empty() && indices.notes.drawn.is_empty());
}

/// sYCC multiplied by its opacity equals the conversion of the samples before it: the division
/// comes first (ITU-T T.800, Table I.16, multiplies the stored samples).
#[test]
fn jpx_division_before_sycc() {
    let fixture = |name: &str| std::fs::read(fixtures().join(name)).unwrap();
    let (plain, one) = both(&fixture("sycc_plain.jp2"), "/SMaskInData 1", false);
    let (divided, two) = both(&fixture("sycc_premultiplied.jp2"), "/SMaskInData 2", true);
    assert_eq!(one.rows, two.rows);
    assert_eq!(plain.rows, divided.rows);
    // gs draws Y, Cb and Cr as R, G and B without the key too (measure `jpx`).
    let bare = b"/Width 8 /Height 6 /Filter /JPXDecode";
    let bare = xobject(bare, &fixture("sycc_plain.jp2")).unwrap();
    assert_eq!(bare.rows, plain.rows);
    let sycc = |note: &&String| note.contains("sYCC");
    assert_eq!(bare.notes.standard.iter().filter(sycc).count(), 1);
}

/// A key beside its abbreviation (measures `inline`, `k_d_*`, `k_dp_*`, and `rare`,
/// `m_image_both`): an inline image reads the abbreviation, an image XObject the full name (ISO
/// 32000-2 8.9.7), whatever their order; `/D` by the reader past a reference chain, `/DP` by the
/// other one.
#[test]
fn a_key_beside_its_abbreviation() {
    let read = |inline: bool, keys: &str, data: &[u8]| {
        let base = "/Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8";
        let dict = format!("{base} {keys}");
        let content = [b"BI ", dict.as_bytes(), b" ID ", data, b"\nEI"].concat();
        let bytes = if inline {
            common::pdf(&content, b"<<>>", &[])
        } else {
            let dict = format!("/Type /XObject /Subtype /Image {dict}");
            let object = common::stream(dict.as_bytes(), data);
            let resources = b"<</XObject <</Im1 11 0 R>>>>";
            common::pdf(b"/Im1 Do", resources, &[(11, object)])
        };
        let doc = common::open(&bytes);
        let image = common::images(&doc).remove(0);
        let limits = Limits::default();
        let mut work = Work::new(usize::MAX);
        let opened =
            ifpdf_image::open(&doc, &image, image.inline_data(), &limits, &mut work).unwrap();
        let decode = format!("{:?}", opened.decode());
        (decode, common::rows_of(&doc, &image, &limits).unwrap().rows)
    };
    let flate = common::zlib(&[1, 1]);
    for (rest, long, short, data) in [
        ("", "/Decode [0 1]", "/D [1 0]", &[1u8, 1][..]),
        (
            "/Filter /FlateDecode ",
            "/DecodeParms <</Predictor 2 /Columns 2>>",
            "/DP <</Predictor 1>>",
            &flate,
        ),
    ] {
        for inline in [true, false] {
            let alone = [long, short].map(|key| read(inline, &format!("{rest}{key}"), data));
            assert_ne!(alone[0], alone[1], "{short}");
            for both in [format!("{long} {short}"), format!("{short} {long}")] {
                let got = read(inline, &format!("{rest}{both}"), data);
                assert_eq!(got, alone[usize::from(inline)], "{both}, inline {inline}");
            }
        }
    }
}

/// The counter spent by the opening of an image with `extra` items more than its components allow in
/// the array `key`, and the result of that opening with `left` of work.
fn long_array(key: &str, extra: usize, left: usize) -> (usize, Option<Error>) {
    let more = "0 ".repeat(extra);
    // The profile has three components and no `/Decode`: a header read here would be charged.
    let mut space = "[/ICCBased 5 0 R]";
    let mut range = String::new();
    let keys = match key {
        "Range" => {
            range = format!("/Range [0 1 0 1 0 1 {more}]");
            String::new()
        }
        "DecodeParms" => {
            space = "/DeviceRGB";
            format!(
                "/Filter /FlateDecode /DecodeParms [null {}]",
                "null ".repeat(extra)
            )
        }
        _ => {
            space = "/DeviceRGB";
            format!("/{key} [0 1 0 1 0 1 {more}]")
        }
    };
    let mut profile = vec![0u8; 256];
    profile[..4].copy_from_slice(&256u32.to_be_bytes());
    profile[16..20].copy_from_slice(b"RGB ");
    profile[36..40].copy_from_slice(b"acsp");
    let image = format!(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace \
         {space} {keys}"
    );
    let doc = open(&pdf(
        b"/Im1 Do",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[
            (5, stream(format!("/N 3 {range}").as_bytes(), &profile)),
            (11, stream(image.as_bytes(), &zlib(&[0, 0, 0]))),
        ],
    ));
    let image = images(&doc).remove(0);
    let mut work = Work::new(left);
    let limits = Limits::default();
    let error = ifpdf_image::open_deferred(&doc, &image, None, &limits, &mut work).err();
    (left - work.left(), error)
}

/// The arrays of [`long_array`].
const LONG_ARRAYS: [&str; 4] = ["Decode", "Mask", "Range", "DecodeParms"];

/// The items of an array beyond those the standard allows are image work, asked before they are
/// read.
#[test]
fn items_beyond_the_allowed_are_image_work() {
    let item = std::mem::size_of::<ifpdf_model::Object>();
    for key in LONG_ARRAYS {
        let (spent, _) = long_array(key, 1000, 1 << 30);
        assert!(spent >= 1000 * item, "/{key}: {spent}");
        let (_, error) = long_array(key, 1000, 1000);
        assert!(
            matches!(
                error,
                Some(Error::Limit {
                    what: "image_work",
                    ..
                })
            ),
            "/{key}: {error:?}"
        );
    }
}

/// T4, guard: an array of the allowed length costs nothing, and an opening whose answer waits reads
/// no profile header.
#[test]
fn items_of_the_allowed_number_are_free() {
    for key in LONG_ARRAYS {
        let (spent, error) = long_array(key, 0, 1 << 30);
        assert_eq!((spent, error.map(|e| e.to_string())), (0, None), "/{key}");
    }
}
