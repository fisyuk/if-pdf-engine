//! A window call whose row colours come from workers equals the fresh render of that window on one
//! thread. So does one whose blocks of turned rows come from workers.
//!
//!

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ifpdf_model::Document;
use ifpdf_raster::image::{Depth, Filter, FilterRules, FilterSpec, Target};

use super::super::{Counts, Params};
use super::{COLOR_WINDOW, FILTER_WINDOW};
use crate::{KeptDocument, Options, Window};

/// The side of the test images; 63 rows follow the first one, which the calling thread converts.
const SIDE: usize = 64;
const AHEAD: u64 = SIDE as u64 - 1;

/// The page's side, and a window that holds the image and not the page.
const PAGE: u32 = 300;
const WINDOW: Window = Window {
    x: 40,
    y: 40,
    width: 220,
    height: 220,
};

const PORTRAIT: &str = "200 0 0 200 50 50 cm /Im Do";
const LANDSCAPE: &str = "0 200 -200 0 250 50 cm /Im Do";
/// Turned by 30 degrees, whole inside the window; under `/G gs` its rows go in blocks, [`BLOCKS`]
/// of them after the first row with [`TEST`]'s 2 rows a block.
const TURNED: &str = "/G gs 138.564 80 -80 138.564 121 41 cm /Im Do";
const BLOCKS: u64 = AHEAD.div_ceil(2);

/// Bands of this height put a page without transparency in the fill list, on 1 thread too.
const BAND_ROWS: u32 = 32;

/// Chunks of 2 rows of a draw of any size; the calling thread claims none.
const TEST: Params = Params {
    floor: 0,
    rows: 2,
    wait: true,
    ..Params::COLOR
};

/// 16-bit plates of 4 process inks.
fn sixteen() -> Options {
    Options {
        bits: crate::Bits::Sixteen,
        ..Options::default()
    }
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// An image of `comps` components: `value(row, place in the row)`, 8 bits a value; `dict` holds
/// its space and bits.
fn image(dict: &str, row: usize, value: impl Fn(usize, usize) -> u8) -> Vec<u8> {
    let data: Vec<u8> = (0..SIDE)
        .flat_map(|j| (0..row).map(|i| value(j, i)).collect::<Vec<u8>>())
        .collect();
    let dict = format!("/Type /XObject /Subtype /Image /Width {SIDE} /Height {SIDE} {dict}");
    stream(&dict, &data)
}

/// [`image`] under `/ASCIIHexDecode`: a store's hook is offered no image without a filter.
fn hexed(dict: &str, row: usize, value: impl Fn(usize, usize) -> u8) -> Vec<u8> {
    let data: String = (0..SIDE)
        .flat_map(|j| (0..row).map(move |i| (j, i)))
        .map(|(j, i)| format!("{:02x}", value(j, i)))
        .collect();
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {SIDE} /Height {SIDE} {dict} /Filter \
         /ASCIIHexDecode"
    );
    stream(&dict, format!("{data}>").as_bytes())
}

/// Bytes that differ along and across the rows.
fn varied(j: usize, i: usize) -> u8 {
    ((j * 29 + i * 7 + j * i) % 251) as u8
}

/// A file of one page with `content`, which `/G gs` alone makes transparent; `objects` are its
/// objects 5 on, the first its image `/Im`.
fn page(content: &str, objects: &[Vec<u8>]) -> Arc<Document> {
    sheet(content, "/XObject << /Im 5 0 R >>", objects)
}

/// [`page`] with the resources `more` in place of the image.
fn sheet(content: &str, more: &str, objects: &[Vec<u8>]) -> Arc<Document> {
    let state = if content.contains("/G gs") {
        "/ExtGState << /G << /ca 0.5 >> >>"
    } else {
        ""
    };
    let tint = "/FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /N 1";
    let head = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE} {PAGE}] /Contents 4 0 R /Resources << \
         {more} {state} /ColorSpace << \
         /A [/Separation /SpotA /DeviceCMYK << {tint} /C1 [1 0 0 0] >>] \
         /B [/Separation /SpotB /DeviceCMYK << {tint} /C1 [0 1 0 0] >>] >> >> >>"
    );
    let mut all = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        head.into_bytes(),
        stream("", content.as_bytes()),
    ];
    all.extend_from_slice(objects);
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in all.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    let count = all.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {count}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    Arc::new(Document::open(pdf.into(), &ifpdf_model::Limits::default()).unwrap())
}

/// The `Debug` text of all a measured render gives, its peak memory set aside, and its counts.
fn measured(doc: &Document, options: &Options, params: Params) -> (String, Counts) {
    let page = doc.page(1).unwrap().unwrap();
    crate::device::AHEAD.set(Some(params));
    crate::device::AHEAD_COUNTS.set(Counts::ZERO);
    let (mut result, mut spent, content) = crate::render_measured(doc, &page, options);
    crate::device::AHEAD.set(None);
    if let Ok(rendered) = &mut result {
        rendered.spent.memory = 0;
    }
    spent.memory = 0;
    let text = format!("{:?}", (result, spent, content));
    (text, crate::device::AHEAD_COUNTS.take())
}

/// `options` over their window, else over [`WINDOW`] where they take one, on `threads` threads.
fn over(options: &Options, threads: usize) -> Options {
    let mut options = options.clone();
    // The screen input goes without a window.
    options.window = (options.window).or((!options.screen).then_some(WINDOW));
    options.threads = threads;
    options
}

/// A store of `doc` filled by a call of `options` without a window.
fn filled(doc: &Arc<Document>, options: &Options) -> KeptDocument {
    let kept = KeptDocument::new(Arc::clone(doc), 1 << 30);
    let mut options = options.clone();
    options.kept = Some(kept.clone());
    let page = doc.page(1).unwrap().unwrap();
    crate::render(doc, &page, &options).unwrap();
    kept
}

/// The window call of `doc` on 4 threads over `kept`, which must equal the fresh one on 1 thread;
/// its rows from workers.
fn equal(name: &str, doc: &Document, options: &Options, kept: &KeptDocument, test: Params) -> u64 {
    counted(name, doc, options, kept, test).colors
}

/// [`equal`] with all the counts of the call on 4 threads.
fn counted(
    name: &str,
    doc: &Document,
    options: &Options,
    kept: &KeptDocument,
    test: Params,
) -> Counts {
    let (fresh, _) = measured(doc, &over(options, 1), test);
    assert!(fresh.starts_with("(Ok("), "{name}: {}", &fresh[..300]);
    let mut options = over(options, 4);
    options.kept = Some(kept.clone());
    let (ahead, counts) = measured(doc, &options, test);
    assert!(ahead == fresh, "{name}: not the render of one thread");
    counts
}

/// The blocks of turned rows [`counted`] took from workers; no walk was sent beside them.
fn blocks(name: &str, doc: &Document, options: &Options, kept: &KeptDocument, test: Params) -> u64 {
    let counts = counted(name, doc, options, kept, test);
    assert_eq!(counts.sent, [0; 3], "{name}: walks beside the blocks");
    counts.blocks
}

/// The store's hook: the records it is given.
#[derive(Default)]
struct Records(Mutex<Vec<(crate::RecordKey, Vec<u8>)>>);

impl crate::ImageRecords for Records {
    fn get(&self, key: &crate::RecordKey) -> Option<Box<dyn AsRef<[u8]> + Send + Sync>> {
        let records = self.0.lock().unwrap();
        let (_, bytes) = records.iter().find(|(k, _)| k == key)?;
        Some(Box::new(bytes.clone()))
    }

    fn put(&self, key: &crate::RecordKey, record: crate::ImageRecord) {
        let mut bytes = Vec::new();
        record.write_to(&mut bytes).unwrap();
        self.0.lock().unwrap().push((*key, bytes));
    }

    fn reject(&self, _: &crate::RecordKey, reason: crate::Rejected) {
        panic!("a record refused: {reason:?}");
    }
}

fn rgb() -> Vec<u8> {
    image(
        "/ColorSpace /DeviceRGB /BitsPerComponent 8",
        3 * SIDE,
        varied,
    )
}

fn cmyk() -> Vec<u8> {
    image(
        "/ColorSpace /DeviceCMYK /BitsPerComponent 8",
        4 * SIDE,
        varied,
    )
}

/// T1: each way a row's palette is painted, with every row but the first from a worker, equals one
/// thread's.
#[test]
fn colors_ahead_equal_one_thread() {
    let options = sixteen();
    let icc = stream(
        "/N 3",
        include_bytes!("../../../../ifpdf-color/profiles/sRGB.icc"),
    );

    // Composed, Portrait, ICCBased; the record given by the store's hook.
    let based = hexed(
        "/ColorSpace [/ICCBased 6 0 R] /BitsPerComponent 8",
        3 * SIDE,
        varied,
    );
    let doc = page(&format!("/G gs {PORTRAIT}"), &[based, icc]);
    let hook = Arc::new(Records::default());
    let store = || KeptDocument::with_records(Arc::clone(&doc), 1 << 30, hook.clone());
    let mut fill = options.clone();
    fill.kept = Some(store());
    crate::render(&doc, &doc.page(1).unwrap().unwrap(), &fill).unwrap();
    assert_eq!(hook.0.lock().unwrap().len(), 1, "one record offered");
    assert_eq!(equal("icc", &doc, &options, &store(), TEST), AHEAD);

    // Composed, Landscape.
    let doc = page(&format!("/G gs {LANDSCAPE}"), &[rgb()]);
    let kept = filled(&doc, &options);
    assert_eq!(equal("turned", &doc, &options, &kept, TEST), AHEAD);

    // Whole rows to the bands, Landscape, for a 1-bit screen.
    let mut screen = options.clone();
    screen.screen = true;
    screen.band_rows = BAND_ROWS;
    let doc = page(LANDSCAPE, &[cmyk()]);
    // Filled by a page of other plates: a page record of its own would serve the whole page.
    let kept = filled(&doc, &options);
    assert_eq!(equal("screen", &doc, &screen, &kept, TEST), AHEAD);

    // Per span, Portrait, a colour key.
    let key = "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [0 200 0 60 0 255]";
    let doc = page(PORTRAIT, &[image(key, 3 * SIDE, varied)]);
    let kept = filled(&doc, &options);
    assert_eq!(equal("key", &doc, &options, &kept, TEST), AHEAD);

    // The one-band target of a rough window, 16-bit samples; the store filled by the same call.
    let mut rough = options.clone();
    rough.rough_window = true;
    let deep = image(
        "/ColorSpace /DeviceRGB /BitsPerComponent 16",
        6 * SIDE,
        varied,
    );
    let doc = page(&format!("/G gs {PORTRAIT}"), &[deep]);
    let kept = filled(&doc, &over(&rough, 4));
    assert_eq!(equal("rough", &doc, &rough, &kept, TEST), AHEAD);

    // A 16-bit soft mask into the mask's gray, its base in the page's colours.
    let base = "/ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R";
    let mask = "/ColorSpace /DeviceGray /BitsPerComponent 16";
    let doc = page(
        PORTRAIT,
        &[image(base, 3 * SIDE, varied), image(mask, 2 * SIDE, varied)],
    );
    let kept = filled(&doc, &options);
    assert_eq!(equal("mask", &doc, &options, &kept, TEST), 2 * AHEAD);
}

/// T2: a note the last row alone brings is in the call whose last row a worker built: the mark of a
/// gray sample near white, and an index the standard and gs round apart. By span: images of one
/// component and at most 8 bits otherwise start no row colours; the order of notes serves those
/// outside D1.
#[test]
fn last_row_notes_from_workers() {
    crate::device::BY_SPAN.set(true);
    let options = sixteen();
    for (name, with) in last_row_notes(PORTRAIT) {
        let kept = filled(&with, &options);
        assert_eq!(equal(name, &with, &options, &kept, TEST), AHEAD);
    }
    crate::device::BY_SPAN.set(false);
}

/// Two pages with `content` whose last image row alone brings a note.
fn last_row_notes(content: &str) -> Vec<(&'static str, Arc<Document>)> {
    let options = sixteen();
    let mut pages = Vec::new();
    let gray = "/ColorSpace /DeviceGray /BitsPerComponent 8";
    // 100/255·2.55 is the index 1; 60/255·2.55 is 0.6: 1 by the standard, 0 by gs.
    let table = "/ColorSpace [/Indexed /DeviceCMYK 2 <00000000FF00000000FF0000>] \
                 /BitsPerComponent 8 /Decode [0 2.55]";
    // The image, a second value of its other rows beside 0, and the value of its last row.
    for (name, dict, plain, last) in [("gray", gray, 255, 250), ("index", table, 100, 60)] {
        let doc = |last: Option<u8>| {
            let value = |j, i| match last {
                Some(last) if j == SIDE - 1 => last,
                _ if i % 2 == 0 => 0,
                _ => plain,
            };
            page(content, &[image(dict, SIDE, value)])
        };
        let notes = |doc: &Arc<Document>| {
            let page = doc.page(1).unwrap().unwrap();
            let rendered = crate::render(doc, &page, &over(&options, 1)).unwrap();
            format!(
                "{:?}",
                (rendered.spent.color, rendered.warnings, rendered.repairs)
            )
        };
        let (with, without) = (doc(Some(last)), doc(None));
        assert_ne!(notes(&with), notes(&without), "{name}: no note to lose");
        pages.push((name, with));
    }
    pages
}

/// The blocks of a turned image from workers, each page for the code it alone reaches.
#[test]
fn blocks_ahead_equal_one_thread() {
    let options = sixteen();
    let run = |name: &str, doc: &Arc<Document>, over: &Options, test: Params| {
        blocks(name, doc, over, &filled(doc, &options), test)
    };

    // The way itself.
    let icc = stream(
        "/N 3",
        include_bytes!("../../../../ifpdf-color/profiles/sRGB.icc"),
    );
    let based = "/ColorSpace [/ICCBased 6 0 R] /BitsPerComponent 8";
    let doc = page(TURNED, &[image(based, 3 * SIDE, varied), icc]);
    assert_eq!(run("icc", &doc, &options, TEST), BLOCKS);

    // The marks of a block (gray), the index the standard and gs round apart (index).
    for (name, doc) in last_row_notes(TURNED) {
        assert_eq!(run(name, &doc, &options, TEST), BLOCKS);
    }

    // Blocks without a paint: rows 20 to 29 are hidden.
    let key = "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [0 0 0 0 0 0]";
    let hidden = |j, i| match j {
        20..30 => 0,
        _ => varied(j, i) | 1,
    };
    let doc = page(TURNED, &[image(key, 3 * SIDE, hidden)]);
    assert_eq!(run("key", &doc, &options, TEST), BLOCKS);

    // A window that cuts rows off at both ends: the work of those not delivered.
    let square = |x, y, side| {
        let mut cut = options.clone();
        cut.window = Some(Window {
            x,
            y,
            width: side,
            height: side,
        });
        cut
    };
    let doc = page(TURNED, &[rgb()]);
    let cut = run("cut", &doc, &square(105, 105, 90), TEST);
    assert!((1..BLOCKS).contains(&cut), "cut: {cut}");

    // The image's lowest corner, where its rows get shorter down to the last one: the long ones
    // pass the bound, each block of them alone.
    let corner = square(100, 215, 50);
    let all = run("corner", &doc, &corner, TEST);
    let bound = Params {
        bound: Some(64),
        ..TEST
    };
    let short = run("bound", &doc, &corner, bound);
    assert!((1..all).contains(&short), "{short} of {all} blocks");

    // A tint function has no fork: the walks go, once, after the first row.
    let tint = "/ColorSpace [/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] /BitsPerComponent 8";
    let doc = page(TURNED, &[image(tint, SIDE, varied)]);
    let kept = filled(&doc, &options);
    let counts = counted("tint", &doc, &options, &kept, TEST);
    assert_eq!((counts.blocks, counts.sent), (0, [0, 0, 1]), "tint");
    assert_eq!(counts.composed, AHEAD, "tint: walks from the second row");
}

/// A `/Range` narrower than [0 1] does not clamp the samples of an image over a processed profile,
/// so its blocks go ahead too, with the colours of one thread. The first of the two draws prepares
/// the space, whose note of the `/Range` keeps that draw's blocks back.
#[test]
fn blocks_of_a_narrow_range_ahead() {
    let options = sixteen();
    let icc = stream(
        "/N 3 /Range [0 .5 0 .5 0 .5]",
        include_bytes!("../../../../ifpdf-color/profiles/sRGB.icc"),
    );
    let based = "/ColorSpace [/ICCBased 6 0 R] /BitsPerComponent 8";
    let twice = format!("{TURNED} /Im Do");
    let doc = page(&twice, &[image(based, 3 * SIDE, varied), icc]);
    let kept = filled(&doc, &options);
    let counts = counted("range", &doc, &options, &kept, TEST);
    assert_eq!(counts.blocks, BLOCKS, "{counts:?}");
}

/// A refusal inside a block: the block is dropped, and the error and the work are those of one
/// thread, which stops at the same row.
#[test]
fn refusal_inside_blocks_ahead() {
    let options = sixteen();
    let doc = page(TURNED, &[rgb()]);
    let kept = filled(&doc, &options);
    let sheet = doc.page(1).unwrap().unwrap();
    let (whole, spent, _) = crate::render_measured(&doc, &sheet, &over(&options, 1));
    whole.unwrap();
    let call = |threads| {
        let mut options = over(&options, threads);
        options.kept = Some(kept.clone());
        options.limits.work = spent.work / 2;
        measured(&doc, &options, TEST)
    };
    let ((one, _), (four, counts)) = (call(1), call(4));
    assert!(one.starts_with("(Err("), "{}", &one[..300]);
    assert!(four == one, "{four:.300} for {one:.300}");
    assert!((1..BLOCKS).contains(&counts.blocks), "{counts:?}");
}

/// T3: a refusal in the middle of an image whose rows go to the bands: the error and the work are
/// those of one thread, which stops at the same row.
#[test]
fn refusal_inside_rows_ahead() {
    let options = Options {
        band_rows: BAND_ROWS,
        ..sixteen()
    };
    let doc = page(LANDSCAPE, &[cmyk()]);
    let kept = filled(&doc, &options);
    let sheet = doc.page(1).unwrap().unwrap();
    let (whole, spent, _) = crate::render_measured(&doc, &sheet, &over(&options, 1));
    whole.unwrap();
    for name in ["work", "pixels"] {
        let call = |threads| {
            let mut options = over(&options, threads);
            options.kept = Some(kept.clone());
            match name {
                "work" => options.limits.work = spent.work / 2,
                _ => options.limits.pixels = spent.pixels / 2,
            }
            measured(&doc, &options, TEST)
        };
        let ((one, _), (four, counts)) = (call(1), call(4));
        assert!(one.starts_with("(Err("), "{name}: {}", &one[..300]);
        assert!(four == one, "{name}: {four:.300} for {one:.300}");
        assert!((1..AHEAD).contains(&counts.colors), "{name}: {counts:?}");
    }
}

/// T6: a chunk its worker gave up (a panic) wakes the calling thread, which builds its rows.
#[test]
fn given_up_chunk_wakes_the_caller() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let options = sixteen();
        let doc = page(PORTRAIT, &[rgb()]);
        let kept = filled(&doc, &options);
        // The second row of the chunk of rows 19 and 20.
        let fault = Params {
            fault: Some(20),
            ..TEST
        };
        let _ = tx.send(equal("fault", &doc, &options, &kept, fault));
    });
    let rows = rx.recv_timeout(Duration::from_secs(10));
    assert_eq!(rows, Ok(AHEAD - 2), "a hang, or a panic of the call");
}

/// Meshes of four overlapping triangles, whose pieces come from workers, give the plates, the notes
/// and the work of one thread. The function of the first faults within one triangle and leaves its
/// range in another; the table of the second reports a quirk at every call. The colours of the
/// third, drawn before them, go through a tint function, which faults in its second triangle; its
/// last one has one colour, whose repeats call nothing, and alone reports a quirk. The fourth is a
/// tint of an ICCBased gray, white in the triangle the calling thread begins with: the note comes
/// from the marks of the workers alone; its short `/Range` is noted once. The fifth is an NChannel
/// whose spot goes by the alternate of its own entry. The sixth is a lattice whose function leaves
/// the range of its space; the seventh, on its lower half, one whose type 3 function has a fault of
/// its own, an infinity of the type 4 in it. The eighth has type 7: a folded patch larger than two
/// pieces, a tiny one, and one over both, cut by the end of a batch, whose function faults in a
/// part. The calling thread computes again only the pieces with a fault.
#[test]
fn mesh_batches_by_threads() {
    // The vertices and the `t` of a triangle; the function faults for 0.45 < t < 0.5.
    const FAULTS: [(f64, f64, f64); 3] = [(0.0, 0.0, 0.3), (300.0, 0.0, 0.5), (300.0, 300.0, 0.6)];
    let corners = [
        [(0.0, 0.0, 0.05), (300.0, 0.0, 0.2), (0.0, 300.0, 0.4)],
        FAULTS,
        [(0.0, 0.0, 0.7), (300.0, 300.0, 0.9), (0.0, 300.0, 1.0)],
        [(300.0, 0.0, 0.1), (300.0, 300.0, 0.3), (0.0, 300.0, 0.42)],
    ];
    let tones = [
        [(0.0, 0.0, 0.7), (300.0, 0.0, 0.9), (0.0, 300.0, 1.0)],
        [(0.0, 0.0, 0.42), (300.0, 0.0, 0.5), (300.0, 300.0, 0.6)],
        [(0.0, 0.0, 0.6), (300.0, 300.0, 0.8), (0.0, 300.0, 0.9)],
        // On the bound of the tint function.
        [(300.0, 0.0, 0.4), (300.0, 300.0, 0.4), (0.0, 300.0, 0.4)],
    ];
    let grays = [
        [(0.0, 0.0, 0.0), (300.0, 0.0, 0.0), (0.0, 300.0, 0.0)],
        tones[2],
        tones[0],
        tones[2],
    ];
    let mesh = |space: &str, function: &str, corners: [[(f64, f64, f64); 3]; 4]| {
        let mut data = Vec::new();
        for (x, y, t) in corners.into_iter().flatten() {
            data.push(0u8);
            for v in [x / 300.0, y / 300.0, t] {
                data.extend_from_slice(&((v * 65535.0) as u16).to_be_bytes());
            }
        }
        stream(
            &format!(
                "/ShadingType 4 /ColorSpace {space} /BitsPerCoordinate 16 /BitsPerComponent 16 \
                 /BitsPerFlag 8 /Decode [0 300 0 300 0 1] {function}"
            ),
            &data,
        )
    };
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>";
    // `t` is the height. The cyan is above 1 for 0.7 < t < 0.8 alone, where each segment is long:
    // its pixels are computed together.
    let lattice: Vec<u8> = [0.0, 0.5, 1.0]
        .into_iter()
        .flat_map(|y| [[0.0, y, y], [1.0, y, y]])
        .flatten()
        .flat_map(|v: f64| ((v * 65535.0) as u16).to_be_bytes())
        .collect();
    let flat = |cyan: f64| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{cyan} 0 0 0] /C1 [{cyan} 0 0 0] /N 1 >>")
    };
    let band = |height: u32, middle: &str| {
        let dict = format!(
            "/ShadingType 5 /ColorSpace /DeviceCMYK /BitsPerCoordinate 16 /BitsPerComponent 16 \
             /VerticesPerRow 2 /Decode [0 300 0 {height} 0 1] /Function << /FunctionType 3 \
             /Domain [0 1] /Bounds [0.7 0.8] /Encode [0 1 0 1 0 1] /Functions [{0} {middle} {0}] >>",
            flat(0.5)
        );
        stream(&dict, &lattice)
    };
    // Tensor patches from their poles by rows and the `t` of (u, v) = (0, 0), (0, 1), (1, 1), (1, 0).
    let patches: Vec<u8> = {
        let grid = |x: f64, y: f64, w: f64, h: f64| -> [[(f64, f64); 4]; 4] {
            [0.0, 1.0, 2.0, 3.0]
                .map(|v| [0.0, 1.0, 2.0, 3.0].map(|u| (x + w * u / 3.0, y + h * v / 3.0)))
        };
        // Its map folds along v: y = 4 · 200 · v(1 − v).
        let mut fold = grid(10.0, 10.0, 180.0, 200.0);
        for (row, y) in fold.iter_mut().zip([10.0, 276.0, 276.0, 10.0]) {
            for (u, p) in row.iter_mut().enumerate() {
                p.1 = y + 4.0 * u as f64;
            }
        }
        [
            (fold, [0.1, 0.3, 0.6, 0.42]),
            (grid(60.0, 100.0, 5.0, 4.0), [0.7, 0.8, 0.9, 1.0]),
            (grid(20.0, 20.0, 270.0, 270.0), [0.42, 0.6, 0.9, 0.3]),
        ]
        .into_iter()
        .flat_map(|(p, t)| {
            let order = [
                (0, 0),
                (1, 0),
                (2, 0),
                (3, 0),
                (3, 1),
                (3, 2),
                (3, 3),
                (2, 3),
                (1, 3),
                (0, 3),
                (0, 2),
                (0, 1),
                (1, 1),
                (2, 1),
                (2, 2),
                (1, 2),
            ];
            let points = order.map(|(v, u)| [p[v][u].0 / 300.0, p[v][u].1 / 300.0]);
            let numbers = points.into_iter().flatten().chain(t);
            let numbers = numbers.flat_map(|v| ((v * 65535.0) as u16).to_be_bytes());
            std::iter::once(0).chain(numbers).collect::<Vec<u8>>()
        })
        .collect()
    };
    let objects = [
        mesh("/DeviceRGB", "/Function 6 0 R", corners),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1]",
            b"{ dup 0.45 gt 1 index 0.5 lt and { 0 div } if dup 1.2 mul exch dup 1 exch sub exch }",
        ),
        mesh(
            &format!("[/Separation /SpotA /DeviceCMYK {tint}]"),
            "/Function 8 0 R",
            corners,
        ),
        stream(
            "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [6] /BitsPerSample 8 /Order 3 \
             /Decode [-0.1 0.9]",
            &[10, 200, 90, 250, 30, 128],
        ),
        mesh("[/Separation /SpotC /DeviceCMYK 10 0 R]", "", tones),
        b"<< /FunctionType 3 /Domain [0 1] /Bounds [0.4] /Encode [0 0.4 0.4 1] \
          /Functions [11 0 R 11 0 R] >>"
            .to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ dup 0.45 gt 1 index 0.5 lt and { 0 div } if dup 0.5 mul dup dup }",
        ),
        mesh(
            "[/Separation /SpotC [/ICCBased 13 0 R] \
             << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>]",
            "",
            grays,
        ),
        stream(
            "/N 1 /Range [0]",
            include_bytes!("../../../../ifpdf-color/profiles/sGrey-v4.icc"),
        ),
        mesh(
            "[/DeviceN [/Cyan /SpotC] /DeviceCMYK 15 0 R << /Subtype /NChannel /Colorants << \
             /SpotC [/Separation /SpotC /DeviceRGB << /FunctionType 2 /Domain [0 1] /N 1 \
             /C0 [1 1 1] /C1 [0 0.2 1] >>] >> >>]",
            "/Function 16 0 R",
            tones,
        ),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0 0 }",
        ),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1]",
            b"{ dup 0.5 mul exch }",
        ),
        band(300, &flat(1.2)),
        band(150, "19 0 R"),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop 0 ln 0 0 0 }",
        ),
        stream(
            "/ShadingType 7 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 16 \
             /BitsPerFlag 8 /Decode [0 300 0 300 0 1] /Function 6 0 R",
            &patches,
        ),
    ];
    let content =
        "/A cs 0 scn 0 0 1 1 re f /S3 sh /S1 sh /S2 sh /S4 sh /S5 sh /S6 sh /S7 sh /S8 sh";
    let shadings = "/Shading << /S1 5 0 R /S2 7 0 R /S3 9 0 R /S4 12 0 R /S5 14 0 R /S6 17 0 R /S7 18 0 R \
         /S8 20 0 R >>";
    let doc = sheet(content, shadings, &objects);
    // Of four threads: batches of some 100,000 pixels, in pieces of 8,192. That of one is larger than
    // a mesh, so what the end of a batch does to the element it cuts is a difference too.
    let test = Params {
        batch: Some(1 << 20),
        ..TEST
    };
    let render = |threads, test| {
        let options = Options {
            threads,
            // Without a plate: its colours go through its tint function.
            unavailable: vec![b"SpotC".to_vec()],
            ..sixteen()
        };
        measured(&doc, &options, test)
    };
    let ((one, alone), (four, counts)) = (render(1, TEST), render(4, test));
    assert!(one.starts_with("(Ok("), "{}", &one[..300]);
    assert!(four == one, "not the render of one thread");
    assert_eq!(alone.pieces, [0; 2]);
    // Five meshes of 4 × 45,000 pixels, 22 pieces each, one of 90,000, 11, one of 45,000, 6, and
    // the patches of some 110,000, 14; a triangle with a fault spans 7 at most, and of the patches
    // each piece may have one.
    let [made, again] = counts.pieces;
    assert!(made > 99 && (2..=24).contains(&again), "{made}, {again}");
    for note in [
        "function evaluation error",
        "error evaluating the tint function",
        "a node after /Decode",
        "an input at a /Bounds boundary",
        "the colour of a mesh pixel is limited by the space",
    ] {
        assert!(one.contains(note), "no note of {note}");
    }
    for note in [
        crate::GRAY_PROFILE_BY_STANDARD,
        ifpdf_content::ICC_RANGE_SHORT_NOTE,
    ] {
        assert_eq!(one.matches(note).count(), 1, "{note}");
    }
}

/// T7: the rows go ahead only with the room of the window and of a colour map a worker, its spot
/// plates included.
#[test]
fn colors_ahead_need_room() {
    let mut options = sixteen();
    let content = format!("/A cs 1 scn 0 0 30 30 re f /B cs 1 scn 9 9 30 30 re f {PORTRAIT}");
    let doc = page(&content, &[rgb()]);
    let mut look = over(&options, 4);
    look.kept = Some(filled(&doc, &options));
    let live = measured(&doc, &look, TEST).1.live;
    // A place of the map holds 3 components of 4 bytes, 6 plates of 2 bytes and of 1 byte, and its
    // state; an image of 4096 samples has 4096 places.
    let map = 4096 * (4 * 3 + 3 * 6 + 1);
    let room = live + COLOR_WINDOW + 3 * map;
    for (memory, rows) in [(room - 1, 0), (room, AHEAD)] {
        // A store of its own: a call's page record serves the next call of its window.
        let kept = filled(&doc, &options);
        options.limits.memory = memory;
        assert_eq!(equal("room", &doc, &options, &kept, TEST), rows, "{memory}");
    }
}

/// Images and a stencil through the `/Interpolate` filter, whose rows go to workers in batches of
/// 500 bytes, equal the render of one thread: so does a refusal inside a batch, and without the
/// room of a batch no row goes.
#[test]
fn filtered_rows_by_threads() {
    const ROWS: usize = 90;
    let test = Params {
        batch: Some(500),
        ..TEST
    };
    // `row` bytes a row, `length` of them in all.
    let filtered = |width: usize, row: usize, length: usize, dict: &str| {
        let data: Vec<u8> = (0..length).map(|k| varied(k / row, k % row)).collect();
        let dict = format!(
            "/Type /XObject /Subtype /Image /Width {width} /Height {ROWS} /Interpolate true {dict}"
        );
        stream(&dict, &data)
    };
    let one_bit = |dict: &str| filtered(203, 26, 26 * ROWS, dict);
    let objects = [
        one_bit("/BitsPerComponent 1 /ColorSpace [/Separation /SpotA /DeviceCMYK 10 0 R]"),
        one_bit("/BitsPerComponent 1 /ColorSpace [/Indexed /DeviceCMYK 1 <10E03050C0208000>]"),
        filtered(
            37,
            4 * 37,
            4 * 37 * ROWS,
            "/BitsPerComponent 8 /ColorSpace /DeviceCMYK",
        ),
        one_bit("/ImageMask true"),
        // Its data end inside row 45, in its fourth batch of 13 rows; the filter gets whole rows.
        filtered(
            37,
            37,
            37 * 45 + 11,
            "/BitsPerComponent 8 /ColorSpace /DeviceGray",
        ),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>".to_vec(),
    ];
    // The window cuts the first four, so that the columns read begin inside the rows; the first is
    // mirrored along both axes.
    let content = "q -90 0 0 -60 290 110 cm /S Do Q q 90 0 0 60 20 120 cm /I Do Q \
                   q 30 0 0 60 25 190 cm /C Do Q /A cs 1 scn q 90 0 0 60 20 50 cm /M Do Q \
                   q 60 0 0 60 130 120 cm /G Do Q";
    let more = "/XObject << /S 5 0 R /I 6 0 R /C 7 0 R /M 8 0 R /G 9 0 R >>";
    let doc = sheet(content, more, &objects);
    let options = sixteen();
    let render = |doc: &Document, options: &Options| {
        let (one, alone) = measured(doc, &over(options, 1), test);
        let (four, counts) = measured(doc, &over(options, 4), test);
        assert!(four == one, "not the render of one thread");
        assert_eq!(alone.colors, 0);
        (one, counts)
    };
    let (text, counts) = render(&doc, &options);
    assert!(text.starts_with("(Ok("), "{}", &text[..300]);
    assert_eq!(counts.colors, 4 * ROWS as u64 + 45);

    // One image alone, whole in the window: 90 rows of 37 bytes, 13 a batch.
    let gray = "/BitsPerComponent 8 /ColorSpace /DeviceGray";
    let doc = page(
        "60 0 0 60 130 120 cm /Im Do",
        &[filtered(37, 37, 37 * ROWS, gray)],
    );
    let (text, counts) = render(&doc, &options);
    assert!(text.starts_with("(Ok("), "{}", &text[..300]);
    assert_eq!(counts.colors, ROWS as u64);
    let live = counts.live;

    let mut short = options.clone();
    let page = doc.page(1).unwrap().unwrap();
    short.limits.work = crate::render(&doc, &page, &over(&options, 1))
        .unwrap()
        .spent
        .work
        / 2;
    let (text, counts) = render(&doc, &short);
    assert!(text.starts_with("(Err("), "{}", &text[..300]);
    let rows = counts.colors;
    assert!(rows > 0 && rows % 13 != 0, "{rows}");

    let axis = |n, m| ifpdf_raster::image::Axis { n, m };
    let filter = Filter::new(
        &FilterSpec {
            x: axis(37, 60),
            y: axis(ROWS as u32, 60),
            components: 1,
            depth: Depth::Byte,
            target: Target::Image,
            reverse_row: false,
        },
        0..60,
        0..60,
        &FilterRules::default(),
        &ifpdf_raster::Limits::default(),
    );
    // The window, a batch, the samples of a row for each worker, the filter.
    let room = live + FILTER_WINDOW + 13 * 37 + 3 * 37 * 2 + filter.unwrap().memory();
    for (memory, rows) in [(room - 1, 0), (room, ROWS as u64)] {
        let mut options = options.clone();
        options.limits.memory = memory;
        let (text, counts) = render(&doc, &options);
        assert!(text.starts_with("(Ok("), "{}", &text[..300]);
        assert_eq!(counts.colors, rows, "{memory}");
    }
}
