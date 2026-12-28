//! A pattern dictionary with a halftone region, a refinement region, a table segment. Each
//! fixture's decoded rows against the same bitmap coded as one generic region (the twin); gs
//! beside once. A kind refused again fails its test. The fixtures are built by the coder of
//! `jbig2_enc`. Symbol dictionaries and text regions.
//!
//!

mod common;
#[path = "jbig2_enc/mod.rs"]
mod enc;

use common::{Got, fixtures, images, open, pdf, stream, xobject, xobject_with};
use enc::{
    AT0, Bitmap, Mq, contexts, generic, generic_data, generic_page, page_info, page_info_flags,
    refine, region_info, segment,
};
use ifpdf_image::{Error, Limits};

const W: usize = 24;
const H: usize = 20;
/// The pattern side and the grid of the halftone fixture: 6 × 5 cells of 4 × 4 = W × H.
const CELL: usize = 4;
const GRID: (usize, usize) = (6, 5);

/// Rows of a JBIG2 stencil `/Width W /Height H`: bit 1 is white (K22).
fn rows(data: &[u8]) -> Vec<Vec<u8>> {
    let got = xobject(
        format!("/Width {W} /Height {H} /ImageMask true /Filter /JBIG2Decode").as_bytes(),
        data,
    )
    .unwrap_or_else(|e| panic!("refused: {e}"));
    assert!(got.notes.not_ready.is_empty(), "{:?}", got.notes);
    got.rows
}

/// `b` as the rows the decode gives: bit 1 white (W is a multiple of 8: no padding bits).
fn white_rows(b: &Bitmap) -> Vec<Vec<u8>> {
    b.rows()
        .into_iter()
        .map(|row| row.iter().map(|v| !v).collect())
        .collect()
}

fn check_twin(data: &[u8], expected: &Bitmap) {
    let twin = rows(&generic_page(expected));
    assert_eq!(twin, white_rows(expected), "the twin decodes to its bitmap");
    assert_eq!(rows(data), twin);
}

/// A bitmap with structure in both directions.
fn sample() -> Bitmap {
    Bitmap::from_fn(W, H, |x, y| (x * 3 + y * 5 + x * y) % 7 < 3)
}

/// Pattern `g` of the four: its first `g` rows black.
fn pattern(g: usize) -> Bitmap {
    Bitmap::from_fn(CELL, CELL, |_, y| y < g)
}

fn gray(m: usize, n: usize) -> usize {
    (m + 2 * n) % 4
}

/// The halftone fixture's streams: a pattern dictionary (16) of 4 patterns 4 × 4 and an immediate
/// halftone region (22) of a 6 × 5 grid with the vector (4, 0) (T.88 6.6.5.2: HRX = 4·256), the
/// gray-scale planes Gray-coded (C.5), template 0, arithmetic coding; and the bitmap it paints.
pub fn halftone() -> (Vec<u8>, Bitmap) {
    let collective = Bitmap::from_fn(4 * CELL, CELL, |x, y| {
        pattern(x / CELL).at(x as i64 % 4, y as i64) != 0
    });
    let mut dict = vec![0u8, CELL as u8, CELL as u8];
    dict.extend_from_slice(&3u32.to_be_bytes());
    let mut mq = Mq::new();
    let at = [(-(CELL as i64), 0), AT0[1], AT0[2], AT0[3]];
    generic(&mut mq, &mut contexts(1 << 16), &collective, at);
    dict.extend(mq.finish());

    let mut region = region_info(W as u32, H as u32, 0, 0);
    region.push(0);
    for v in [GRID.0 as u32, GRID.1 as u32, 0, 0] {
        region.extend_from_slice(&v.to_be_bytes());
    }
    region.extend_from_slice(&((CELL * 256) as u16).to_be_bytes());
    region.extend_from_slice(&0u16.to_be_bytes());
    let mut mq = Mq::new();
    let mut cx = contexts(1 << 16);
    for plane in (0..2).rev() {
        let bits = Bitmap::from_fn(GRID.0, GRID.1, |n, m| {
            let v = gray(m, n);
            (v ^ (v >> 1)) >> plane & 1 != 0
        });
        generic(&mut mq, &mut cx, &bits, AT0);
    }
    region.extend(mq.finish());

    let expected = Bitmap::from_fn(W, H, |x, y| {
        pattern(gray(y / CELL, x / CELL)).at((x % CELL) as i64, (y % CELL) as i64) != 0
    });
    let data = [
        page_info(0, W as u32, H as u32),
        segment(1, 16, &[], &dict),
        segment(2, 22, &[1], &region),
    ]
    .concat();
    (data, expected)
}

/// The refinement fixture: an intermediate generic region (36) of `sample()` refined by an
/// immediate refinement region (42) of template 1 (T.88 6.3.5.3) into `sample()` with a column and
/// a few pixels changed; and the refined bitmap.
pub fn refinement() -> (Vec<u8>, Bitmap) {
    let reference = sample();
    let mut refined = reference.clone();
    for y in 0..H {
        refined.set(7, y, 1 - reference.at(7, y as i64));
    }
    for (x, y) in [(0, 0), (23, 19), (12, 3), (5, 17)] {
        refined.set(x, y, 1 - reference.at(x as i64, y as i64));
    }
    let mut body = region_info(W as u32, H as u32, 0, 0);
    body.push(0x01);
    let mut mq = Mq::new();
    refine(&mut mq, &mut contexts(1 << 10), &refined, &reference);
    body.extend(mq.finish());
    // Page flags: might contain refinements (bit 1), requires auxiliary buffers (bit 5).
    let data = [
        page_info_flags(0, W as u32, H as u32, 0x22),
        segment(1, 36, &[], &generic_data(&reference, 0, 0)),
        segment(2, 42, &[1], &body),
    ]
    .concat();
    (data, refined)
}

/// The table fixture: a table segment (53, T.88 B.2: HTPS 2, HTRS 2, HTLOW 0, HTHIGH 8, one line
/// of prefix 1 and range 3, the lower and upper lines of prefix 2) before a generic region.
pub fn table() -> (Vec<u8>, Bitmap) {
    let b = sample();
    let mut table = vec![0x12];
    table.extend_from_slice(&0i32.to_be_bytes());
    table.extend_from_slice(&8i32.to_be_bytes());
    table.push(0b0111_1010);
    let data = [
        page_info(0, W as u32, H as u32),
        segment(1, 53, &[], &table),
        segment(2, 38, &[], &generic_data(&b, 0, 0)),
    ]
    .concat();
    (data, b)
}

#[test]
fn halftone_region_is_its_generic_twin() {
    let (data, expected) = halftone();
    check_twin(&data, &expected);
}

#[test]
fn refinement_region_is_its_generic_twin() {
    let (data, expected) = refinement();
    check_twin(&data, &expected);
    check_standard_note(&data);
}

#[test]
fn table_segment_is_its_generic_twin() {
    let (data, expected) = table();
    check_twin(&data, &expected);
    check_standard_note(&data);
}

/// gs leaves the image out, so the drawn one carries a `pdf.by_standard` note.
fn check_standard_note(data: &[u8]) {
    let got = mask(W, H, data, None, &Limits::default()).expect("drawn");
    assert_eq!(got.notes.standard.len(), 1, "{:?}", got.notes);
}

/// The JBIG2 stencil `data` of `w` × `h`, with `globals` as its `/JBIG2Globals`.
fn mask(
    w: usize,
    h: usize,
    data: &[u8],
    globals: Option<&[u8]>,
    limits: &Limits,
) -> Result<Got, Error> {
    let mut dict = format!("/Width {w} /Height {h} /ImageMask true /Filter /JBIG2Decode");
    let mut objects = Vec::new();
    if let Some(globals) = globals {
        dict.push_str(" /DecodeParms <</JBIG2Globals 12 0 R>>");
        objects.push((12, stream(b"", globals)));
    }
    xobject_with(dict.as_bytes(), data, &objects, limits)
}

/// `codec_memory` of 32 MiB: half of what the dictionary of [`tall_patterns`] takes.
fn half_dictionary() -> Limits {
    Limits {
        codec_memory: 32 << 20,
        ..Limits::default()
    }
}

/// A pattern dictionary of 65 535 patterns 1 × 255 without data: 68 MiB of patterns.
fn tall_patterns(number: u32) -> Vec<u8> {
    segment(number, 16, &[], &[0, 1, 255, 0, 0, 0xff, 0xfe])
}

fn is_codec_limit(got: &Result<Got, Error>) -> bool {
    matches!(got, Err(Error::Limit { what, .. }) if *what == "codec_memory")
}

/// A halftone region too short for its grid, which the decoder skips, does not hide the segments
/// after it from the memory estimate.
#[test]
fn segments_after_a_short_halftone_are_counted() {
    let short = segment(1, 22, &[], &[0; 7]);
    let data = [page_info(0, 1, 1), short, tall_patterns(2)].concat();
    let got = mask(1, 1, &data, None, &half_dictionary());
    assert!(is_codec_limit(&got), "{:?}", got.err());
}

/// The dictionaries of `/JBIG2Globals` count into the page's memory, and a halftone region of the
/// page takes its patterns from them.
#[test]
fn dictionaries_of_the_globals() {
    let page = page_info(0, 1, 1);
    let got = mask(1, 1, &page, Some(&tall_patterns(1)), &half_dictionary());
    assert!(is_codec_limit(&got), "{:?}", got.err());

    let (data, expected) = halftone();
    let page = page_info(0, W as u32, H as u32).len();
    // The dictionary's header: number, flags, references, page (7 bytes), then its length.
    let length = u32::from_be_bytes(data[page + 7..page + 11].try_into().unwrap()) as usize;
    let (dict, region) = data[page..].split_at(11 + length);
    let got = mask(
        W,
        H,
        &[&data[..page], region].concat(),
        Some(dict),
        &Limits::default(),
    )
    .expect("drawn");
    assert_eq!(got.rows, white_rows(&expected));
}

/// Arithmetic patterns wider than 127 pixels: the adaptive pixel lies at −HDPW (T.88 Table 27),
/// past the range of an AT field byte.
#[test]
fn arithmetic_patterns_wider_than_127_are_their_twin() {
    for width in [127usize, 128, 129] {
        let cell = |x: usize, y: usize| (x + y).is_multiple_of(3);
        // Pattern 0 is white, pattern 1 the cell; the grid paints 1 and 0.
        let collective = Bitmap::from_fn(2 * width, 4, |x, y| x >= width && cell(x - width, y));
        let mut dict = vec![0u8, width as u8, 4];
        dict.extend_from_slice(&1u32.to_be_bytes());
        let mut mq = Mq::new();
        let at = [(-(width as i64), 0), AT0[1], AT0[2], AT0[3]];
        generic(&mut mq, &mut contexts(1 << 16), &collective, at);
        dict.extend(mq.finish());
        let (w, h) = (2 * width, 4);
        let mut region = region_info(w as u32, h as u32, 0, 0);
        region.push(0);
        for v in [2u32, 1, 0, 0] {
            region.extend_from_slice(&v.to_be_bytes());
        }
        region.extend_from_slice(&((width * 256) as u16).to_be_bytes());
        region.extend_from_slice(&0u16.to_be_bytes());
        let mut mq = Mq::new();
        let plane = Bitmap::from_fn(2, 1, |x, _| x == 0);
        generic(&mut mq, &mut contexts(1 << 16), &plane, AT0);
        region.extend(mq.finish());
        let data = [
            page_info(0, w as u32, h as u32),
            segment(1, 16, &[], &dict),
            segment(2, 22, &[1], &region),
        ]
        .concat();
        let expected = Bitmap::from_fn(w, h, |x, y| x < width && cell(x, y));
        let got = mask(w, h, &data, None, &Limits::default()).expect("drawn");
        let twin = mask(w, h, &generic_page(&expected), None, &Limits::default()).expect("drawn");
        assert!(got.rows == twin.rows, "{width}");
    }
}

/// A broken dictionary the decoder allocates nothing for is no limit, which would refuse the page:
/// patterns without a width, and a table segment cut after 20 of its 65 536 bytes.
///
#[test]
fn broken_dictionaries_are_no_limit() {
    let page = page_info(0, W as u32, H as u32);
    let widthless = segment(1, 16, &[], &[0, 0, 8, 0xff, 0xff, 0xff, 0xff]);
    let mut table = segment(1, 53, &[], &[0; 20]);
    table[7..11].copy_from_slice(&65_536u32.to_be_bytes());
    for (name, dict) in [("no width", widthless), ("cut table", table)] {
        let data = [page.clone(), dict].concat();
        let got = mask(W, H, &data, None, &Limits::default());
        assert!(
            !matches!(got, Err(Error::Limit { .. })),
            "{name}: {:?}",
            got.err()
        );
    }
}

/// A region larger than the page by area is drawn clipped to the page, as gs draws it (measure
/// `i4_jbig2`, `region_over_page`): its twin is the generic region of the clipped bitmap.
#[test]
fn region_over_page_is_clipped() {
    let big = Bitmap::from_fn(32, 32, |x, y| (x + y) % 3 == 0);
    let data = [
        page_info(0, W as u32, H as u32),
        segment(1, 38, &[], &generic_data(&big, 0, 0)),
    ]
    .concat();
    let clipped = Bitmap::from_fn(W, H, |x, y| big.at(x as i64, y as i64) != 0);
    check_twin(&data, &clipped);
}

/// The nine streams of the PDFium set that code one bitmap, each by a path of the scan that it
/// alone takes; the notes are exact. The strict raster is the lax one: the premise of a lax pass
/// only for violations.
#[test]
fn symbol_streams_give_their_bitmap() {
    let file = |name: &str| std::fs::read(fixtures().join(name)).ok();
    let cases: [(&str, &[&str]); 9] = [
        // A generic region: the bitmap of all, coded without symbols.
        ("initially-unknown-size", &[]),
        ("stripe-initially-unknown-height", &[]),
        ("symbol", &[]),
        ("symbol-global", &[]),
        ("symbol-symhuffcustom-texthuffcustom", &[]),
        ("symbol-symbolrefine-textrefine-export", &[]),
        ("symbol-context-reuse-refagg", &["7.4.2.2"]),
        ("symbol-manyrefs", &["7.2.4"]),
        ("symbol-symhuffrefine-textrefine", &["6.5.8.2", "6.4.11"]),
    ];
    let mut bitmap = None;
    for (name, clauses) in cases {
        let data = file(&format!("sym_{name}.jb2")).expect("the fixture");
        let globals = file(&format!("sym_{name}.globals"));
        let got = mask(399, 400, &data, globals.as_deref(), &Limits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let notes = &got.notes;
        assert!(
            notes.warnings.is_empty() && notes.repairs.is_empty() && notes.not_ready.is_empty(),
            "{name}: {notes:?}"
        );
        assert_eq!(notes.standard.len(), clauses.len(), "{name}: {notes:?}");
        for (note, clause) in notes.standard.iter().zip(clauses) {
            assert!(note.contains(clause), "{name}: {note}");
        }
        let first = bitmap.get_or_insert_with(|| got.rows.clone());
        assert!(got.rows == *first, "{name}: another bitmap");
        // 399 pixels a row: `hayro-jbig2` leaves the bits past the width undefined, a row has 0.
        assert!(
            got.rows
                .iter()
                .all(|row| row.last().is_some_and(|b| b & 1 == 0)),
            "{name}: bits past the width"
        );
        // The dictionary in the globals or in the data: one memory, but for the bytes of the globals.
        if let Some(globals) = &globals {
            let whole = [globals.as_slice(), &data].concat();
            let whole = mask(399, 400, &whole, None, &Limits::default()).expect("one stream");
            assert_eq!(
                got.layout.codec_memory,
                whole.layout.codec_memory + globals.len() as u64,
                "{name}: the memory by the headers"
            );
        }

        let decoded = |strict: bool| {
            let settings = hayro_jbig2::DecodeSettings {
                strict,
                memory_limit: None,
                cancel: None,
            };
            let globals = globals
                .as_ref()
                .map(|g| hayro_jbig2::Globals::new(g, &settings).expect("the globals"));
            let page = hayro_jbig2::Page::new_embedded(&data, globals.as_ref(), &settings)
                .expect("the page");
            let bitmap = page.decode().expect("the bitmap");
            bitmap.rows().map(<[u32]>::to_vec).collect::<Vec<_>>()
        };
        assert!(decoded(true) == decoded(false), "{name}: strict is not lax");
    }
}

/// The JBIG2 stencil `data` of W × `h`, and the working memory of its decode with a room.
fn with_working(h: usize, data: &[u8]) -> (Result<Got, Error>, u64) {
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {W} /Height {h} /ImageMask true /Filter /JBIG2Decode"
    );
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(11, stream(dict.as_bytes(), data))],
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    let mut work = ifpdf_model::filter::Work::new(usize::MAX);
    let mut opened = match ifpdf_image::open(&doc, &image, None, &Limits::default(), &mut work) {
        Ok(opened) => opened,
        Err(error) => return (Err(error), 0),
    };
    let layout = opened.layout();
    let mut rows = Vec::new();
    let notes = opened.rows(&mut work, |_, row| {
        rows.push(row.to_vec());
        ifpdf_content::Flow::Continue
    });
    let working = opened.working();
    let got = notes.map(|notes| Got {
        layout,
        rows,
        notes,
    });
    (got, working)
}

/// The repaired and the refused shapes, each as gs draws it (measures `i1_sets`, `i1_shapes`):
/// the raster, the note and W of the image, the largest of its passes.
#[test]
fn broken_shapes_are_repaired() {
    let b = sample();
    let region = |number: u32, b: &Bitmap| segment(number, 38, &[], &generic_data(b, 0, 0));
    let page = page_info(0, W as u32, H as u32);
    let unknown = page_info(0, W as u32, u32::MAX);
    let stripe = |number: u32, row: u32| segment(number, 50, &[], &row.to_be_bytes());
    let negative = Bitmap::from_fn(W, H, |x, y| b.at(x as i64, y as i64) == 0);
    // Arithmetic, template 0, one exported symbol of no new ones (T.88 6.5.10: not possible).
    let mut dictionary = vec![0u8, 0, 3, 0xff, 0xfd, 0xff, 2, 0xfe, 0xfe, 0xfe];
    dictionary.extend_from_slice(&1u32.to_be_bytes());
    dictionary.extend_from_slice(&0u32.to_be_bytes());
    dictionary.extend_from_slice(&[0; 8]);
    let cases = [
        (
            "a second page information",
            [
                page.clone(),
                region(1, &b),
                page.clone(),
                region(3, &negative),
            ]
            .concat(),
            H,
            "second page information",
            0,
        ),
        (
            "a reserved kind",
            [page.clone(), segment(1, 30, &[], &[]), region(2, &b)].concat(),
            H,
            "unknown kind",
            0,
        ),
        (
            "no height, no stripes",
            [unknown.clone(), region(1, &b)].concat(),
            H,
            "without stripes",
            0,
        ),
        (
            "end rows 499, 399",
            [unknown, region(1, &b), stripe(2, 499), stripe(3, 399)].concat(),
            500,
            "do not grow",
            0,
        ),
        (
            "a broken dictionary",
            [page.clone(), segment(1, 0, &[], &dictionary), region(2, &b)].concat(),
            H,
            "the text left out",
            4 << 20,
        ),
    ];
    for (name, data, h, note, w) in cases {
        let (got, working) = with_working(h, &data);
        let got = got.unwrap_or_else(|e| panic!("{name}: {e}"));
        let expected = white_rows(&Bitmap::from_fn(W, h, |x, y| b.at(x as i64, y as i64) != 0));
        assert!(got.rows == expected, "{name}: another raster");
        assert_eq!(got.notes.repairs.len(), 1, "{name}: {:?}", got.notes);
        assert!(
            got.notes.repairs[0].contains(note),
            "{name}: {:?}",
            got.notes
        );
        assert_eq!(working, w, "{name}: W");
    }
    let palette = [page, segment(1, 54, &[], &[]), region(2, &b)].concat();
    let error = with_working(H, &palette).0.err();
    assert!(
        matches!(&error, Some(Error::NotReady(t)) if t.starts_with("JBIG2: colour")),
        "{error:?}"
    );
}

/// A stream without page information is broken data: gs draws no image (measure `i4_jbig2`,
/// `no_page`).
#[test]
fn no_page_information_is_broken_data() {
    let data = segment(1, 38, &[], &generic_data(&sample(), 0, 0));
    let error = xobject(
        format!("/Width {W} /Height {H} /ImageMask true /Filter /JBIG2Decode").as_bytes(),
        &data,
    )
    .err()
    .expect("refused");
    assert!(
        matches!(&error, ifpdf_image::Error::Repair(t) if t.starts_with("JBIG2 without page information")),
        "{error:?}"
    );
}

/// Writes the request of measure `i4_jbig2` to the path in `IFPDF_P3I_REQUEST`: the fixtures, their
/// twins, a stream without page information and a region larger than the page by area, each an
/// image mask of W × H painted 4 × 4 pt a pixel.
#[test]
#[ignore]
fn write_measure_request() {
    let Ok(path) = std::env::var("IFPDF_P3I_REQUEST") else {
        return;
    };
    let b = sample();
    let mut cases: Vec<(&str, Vec<u8>)> = Vec::new();
    for (name, (data, expected)) in [
        ("halftone", halftone()),
        ("refinement", refinement()),
        ("table", table()),
    ] {
        cases.push((name, data));
        cases.push((
            match name {
                "halftone" => "halftone_twin",
                "refinement" => "refinement_twin",
                _ => "table_twin",
            },
            generic_page(&expected),
        ));
    }
    cases.push(("no_page", segment(1, 38, &[], &generic_data(&b, 0, 0))));
    let big = Bitmap::from_fn(32, 32, |x, y| (x + y) % 3 == 0);
    cases.push((
        "region_over_page",
        [
            page_info(0, W as u32, H as u32),
            segment(1, 38, &[], &generic_data(&big, 0, 0)),
        ]
        .concat(),
    ));
    let json_cases: Vec<String> = cases
        .iter()
        .map(|(name, data)| {
            let hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
            let body = format!(
                "<< /Type /XObject /Subtype /Image /Width {W} /Height {H} /ImageMask true \
                 /Filter [/ASCIIHexDecode /JBIG2Decode] /Length {} >>\\nstream\\n{hex}>\\nendstream",
                hex.len() + 1
            );
            format!(
                "{{\"name\": \"{name}\", \"content\": \"0 g q {} 0 0 {} 0 0 cm /Im Do Q\", \
                 \"resources\": \"/XObject << /Im 5 0 R >>\", \"media\": [0, 0, {}, {}], \
                 \"extra\": [\"{body}\"]}}",
                4 * W,
                4 * H,
                4 * W,
                4 * H
            )
        })
        .collect();
    let request = format!(
        "{{\"question\": \"JBIG2 kinds admitted by I4 (halftone with a pattern dictionary, \
         refinement, a table segment) against their generic-region twins, and two broken streams \
         (no page information, a region larger than the page by area): gs and the engine.\",\n\
         \"asker\": \"jbig2_kinds\",\n\"cases\": [\n{}\n],\n\
         \"variants\": {{\"gs\": {{\"program\": \"gs\", \"device\": \"pnggray\", \"keys\": [\"-r72\"]}},\n\
         \"eng\": {{\"program\": \"engine\", \"device\": \"pnggray\", \"keys\": [\"-r72\"]}}}},\n\
         \"twin\": {{\"suffix\": \"_twin\"}},\n\
         \"compare\": [{{\"a\": \"gs\", \"b\": \"eng\", \"what\": [\"code\", \"dims\", \"raster\", \"msgs\"]}}]}}\n",
        json_cases.join(",\n")
    );
    std::fs::write(path, request).unwrap();
}
