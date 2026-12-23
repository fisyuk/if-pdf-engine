//! Brief S1-302 P1, tests T1–T3, T6, T7: a window call whose row colours come from workers equals
//! the fresh render of that window on one thread.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ifpdf_model::Document;

use super::super::{Counts, Params};
use super::COLOR_WINDOW;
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

/// Bytes that differ along and across the rows.
fn varied(j: usize, i: usize) -> u8 {
    ((j * 29 + i * 7 + j * i) % 251) as u8
}

/// A file of one page with `content`, which `/G gs` alone makes transparent; `objects` are its
/// objects 5 on, the first its image `/Im`.
fn page(content: &str, objects: &[Vec<u8>]) -> Arc<Document> {
    let state = if content.contains("/G gs") {
        "/ExtGState << /G << /ca 0.5 >> >>"
    } else {
        ""
    };
    let tint = "/FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /N 1";
    let head = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE} {PAGE}] /Contents 4 0 R /Resources << \
         /XObject << /Im 5 0 R >> {state} /ColorSpace << \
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

/// `options` over the window, where they take one, on `threads` threads.
fn over(options: &Options, threads: usize) -> Options {
    let mut options = options.clone();
    // The screen input goes without a window.
    options.window = (!options.screen).then_some(WINDOW);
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
    let (fresh, _) = measured(doc, &over(options, 1), test);
    assert!(fresh.starts_with("(Ok("), "{name}: {}", &fresh[..300]);
    let mut options = over(options, 4);
    options.kept = Some(kept.clone());
    let (ahead, counts) = measured(doc, &options, test);
    assert!(ahead == fresh, "{name}: not the render of one thread");
    counts.colors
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
    let based = image(
        "/ColorSpace [/ICCBased 6 0 R] /BitsPerComponent 8",
        3 * SIDE,
        varied,
    );
    let doc = page(&format!("/G gs {PORTRAIT}"), &[based, icc.clone()]);
    let hook = Arc::new(Records::default());
    let store = || KeptDocument::with_records(Arc::clone(&doc), 1 << 30, hook.clone());
    let mut fill = options.clone();
    fill.kept = Some(store());
    crate::render(&doc, &doc.page(1).unwrap().unwrap(), &fill).unwrap();
    assert_eq!(hook.0.lock().unwrap().len(), 1, "one record offered");
    assert_eq!(equal("icc", &doc, &options, &store(), TEST), AHEAD);

    // Composed, Landscape, Indexed over ICCBased.
    let table = "<00102030405060708090A0B0C0D0E0F0FF80402060>";
    let space = format!("[/Indexed [/ICCBased 6 0 R] 6 {table}]");
    let index = image(
        &format!("/ColorSpace {space} /BitsPerComponent 8"),
        SIDE,
        |j, i| varied(j, i) % 7,
    );
    let doc = page(&format!("/G gs {LANDSCAPE}"), &[index, icc]);
    let kept = filled(&doc, &options);
    assert_eq!(equal("indexed", &doc, &options, &kept, TEST), AHEAD);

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
/// gray sample near white, and an index the standard and gs round apart.
#[test]
fn last_row_notes_from_workers() {
    let options = sixteen();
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
            page(PORTRAIT, &[image(dict, SIDE, value)])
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
        let kept = filled(&with, &options);
        assert_eq!(equal(name, &with, &options, &kept, TEST), AHEAD);
    }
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
