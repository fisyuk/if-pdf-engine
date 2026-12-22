//! JBIG2 segment kinds admitted by brief S1-280-P3i, I4: a pattern dictionary with a halftone
//! region, a refinement region, a table segment. Each fixture's decoded rows against the same
//! bitmap coded as one generic region (the twin); gs beside once
//! (`docs/tasks/S1-280-P3i/measurements.md`, measure `i4_jbig2`). A kind refused again fails its
//! test. The fixtures are built by the coder of `jbig2_enc`.

mod common;
#[path = "jbig2_enc/mod.rs"]
mod enc;

use common::{Got, stream, xobject, xobject_with};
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

/// `codec_memory` of 256 MiB: half of what the dictionary of [`shifted_patterns`] takes.
fn quarter_gib() -> Limits {
    Limits {
        codec_memory: 256 << 20,
        ..Limits::default()
    }
}

/// A pattern dictionary of 65 535 patterns 1 × 32 without data: 512 MiB of shifted copies.
fn shifted_patterns(number: u32) -> Vec<u8> {
    segment(number, 16, &[], &[0, 1, 32, 0, 0, 0xff, 0xfe])
}

fn is_codec_limit(got: &Result<Got, Error>) -> bool {
    matches!(got, Err(Error::Limit { what, .. }) if *what == "codec_memory")
}

/// A halftone region too short for its grid, which the decoder skips, does not hide the segments
/// after it from the memory estimate (diff review of S1-280-P3i, finding 1).
#[test]
fn segments_after_a_short_halftone_are_counted() {
    let short = segment(1, 22, &[], &[0; 7]);
    let data = [page_info(0, 1, 1), short, shifted_patterns(2)].concat();
    let got = mask(1, 1, &data, None, &quarter_gib());
    assert!(is_codec_limit(&got), "{:?}", got.err());
}

/// The dictionaries of `/JBIG2Globals` count into the page's memory, and a halftone region of the
/// page takes its patterns from them.
#[test]
fn dictionaries_of_the_globals() {
    let page = page_info(0, 1, 1);
    let got = mask(1, 1, &page, Some(&shifted_patterns(1)), &quarter_gib());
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

/// The decoder draws noise for an arithmetic pattern dictionary of patterns wider than 128 and
/// overflows at 128, so the image is left out; an MMR one and one of 127 are not refused (diff
/// review, finding 2).
#[test]
fn arithmetic_patterns_wider_than_127_are_refused() {
    let get = |flags: u8, width: u8| {
        let dict = segment(1, 16, &[], &[flags, width, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        let data = [page_info(0, W as u32, H as u32), dict].concat();
        mask(W, H, &data, None, &Limits::default()).err()
    };
    for width in [128, 129] {
        let error = get(0, width);
        assert!(
            matches!(&error, Some(Error::NotReady(t)) if t.contains("wider than 127")),
            "{width}: {error:?}"
        );
    }
    for (flags, width) in [(0, 127), (1, 129)] {
        let error = get(flags, width);
        assert!(!matches!(error, Some(Error::NotReady(_))), "{error:?}");
    }
}

/// A broken dictionary the decoder allocates nothing for is no limit, which would refuse the page:
/// patterns without a width, and a table segment cut after 20 of its 65 536 bytes (diff review,
/// finding 3).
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
         \"asker\": \"executor S1-280-P3i P3\",\n\"cases\": [\n{}\n],\n\
         \"variants\": {{\"gs\": {{\"program\": \"gs\", \"device\": \"pnggray\", \"keys\": [\"-r72\"]}},\n\
         \"eng\": {{\"program\": \"engine\", \"device\": \"pnggray\", \"keys\": [\"-r72\"]}}}},\n\
         \"twin\": {{\"suffix\": \"_twin\"}},\n\
         \"compare\": [{{\"a\": \"gs\", \"b\": \"eng\", \"what\": [\"code\", \"dims\", \"raster\", \"msgs\"]}}]}}\n",
        json_cases.join(",\n")
    );
    std::fs::write(path, request).unwrap();
}
