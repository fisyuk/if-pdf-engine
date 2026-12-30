//! The cancel of a render: another thread sets the flag of `Options::cancel` 50 ms after the
//! start, and the render returns `render.cancelled` within 5 s of it. A watchdog of 60 s turns a
//! hang into a failure of the test.

mod common;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{Pdf, open, stream};
use ifpdf_host::Cancel;
use ifpdf_render::Options;

/// The page `ops`: a form of 16384 no-paint operators (`q Q` pairs) drawn 4096 times, 2^26
/// counted operators.
fn ops() -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 612 792", &"/F Do\n".repeat(4096));
    pdf.resources = "/XObject << /F 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 612 792]",
        "q Q\n".repeat(8192).as_bytes(),
    )];
    pdf.bytes()
}

/// The page `fills`: 2,000 full-page fills of changing colour.
fn fills() -> Vec<u8> {
    let content: String = (0..2000)
        .map(|i| {
            let c = (i % 100) as f64 / 100.0;
            format!("{c:.2} {:.2} 0.3 0.1 k 0 0 612 792 re f\n", 1.0 - c)
        })
        .collect();
    Pdf::new("0 0 612 792", &content).bytes()
}

/// `r` copies of `paint` over a 612 × 792 pt page, with `resources` and the objects from number 5.
/// The interpreter polls at every 4,096 units of its work: no fewer than 36 `paint`s of either
/// page, over 9 s of a debug build, so only a poll inside one operator stops the run in time.
///
fn heavy(paint: &str, r: usize, resources: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 612 792", &paint.repeat(r));
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf.bytes()
}

/// A radial shading over the page, the label's path through `patch::Filler`.
const RADIAL: &str = "/Shading << /Sh0 << /ShadingType 3 /ColorSpace /DeviceRGB \
                      /Coords [306 396 0 306 396 500] /Function << /FunctionType 2 /Domain [0 1] \
                      /C0 [1 0 0] /C1 [0 0 1] /N 1 >> /Extend [true true] >> >>";

/// Renders page 1 of `bytes` on another thread, sets the flag at 50 ms and returns the error code
/// and the time from the flag to the return.
fn cancel_at_50ms(bytes: Vec<u8>, mut options: Options) -> (Result<(), &'static str>, Duration) {
    let cancel = Cancel::new();
    options.cancel = cancel.clone();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let result = ifpdf_render::render(&doc, &page, &options)
            .map(|_| ())
            .map_err(|e| e.code());
        let _ = sender.send((result, Instant::now()));
    });
    std::thread::sleep(Duration::from_millis(50));
    let set = Instant::now();
    cancel.cancel();
    let (result, done) = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("watchdog: the render did not return within 60 s of the cancel");
    (result, done.saturating_duration_since(set))
}

/// T3: a missing interpreter poll or a missing boundary rule runs the 2^26 operators to the end
/// (tens of seconds in debug).
#[test]
fn cancel_ops_page_renders() {
    let (result, took) = cancel_at_50ms(ops(), Options::new(72));
    assert_eq!(result, Err("render.cancelled"));
    assert!(
        took <= Duration::from_secs(5),
        "returned {took:?} after the cancel"
    );
}

/// T4: the band pipeline on four threads stops without a hang: phase A does not wait for window
/// space forever and no band thread waits forever. The unpolled band replay is caught without
/// timing by the unit test `handed_windows_are_not_replayed_after_cancel` of `list.rs`.
#[test]
fn cancel_band_pipeline_four_threads() {
    let mut options = Options::new(300);
    options.threads = 4;
    let (result, took) = cancel_at_50ms(fills(), options);
    assert_eq!(result, Err("render.cancelled"));
    assert!(
        took <= Duration::from_secs(5),
        "returned {took:?} after the cancel"
    );
}

/// 150 `sh` operators of type 3 over the page at 300 ppi, about 0.2 s each in a debug build (30 s
/// in all); each is one operator whose rows the shading fill writes, so only the poll in
/// `Canvas::count` stops it (R3).
#[test]
fn cancel_inside_one_shading_radial() {
    let page = heavy("/Sh0 sh\n", 150, RADIAL, vec![]);
    let (result, took) = cancel_at_50ms(page, Options::new(300));
    assert_eq!(result, Err("render.cancelled"));
    assert!(
        took <= Duration::from_secs(5),
        "returned {took:?} after the cancel"
    );
}

/// A tiling pattern of 3 pt cells, each holding a red circle of radius 1.2 pt, as object 5.
///
fn cells() -> Vec<u8> {
    stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 3 3] /XStep 3 \
         /YStep 3 /Resources << >>",
        b"1 0 0 rg 1.5 0.3 m 2.163 0.3 2.7 0.837 2.7 1.5 c 2.7 2.163 2.163 2.7 1.5 2.7 c \
          0.837 2.7 0.3 2.163 0.3 1.5 c 0.3 0.837 0.837 0.3 1.5 0.3 c f",
    )
}

/// 75 full-page fills of the tiling pattern at 432 ppi (18-pixel cells), about 0.32 s each in a
/// debug build (24 s in all), at most 825 operators with the cell's. Each fill is one replication
/// of the cell over every row of the page, so only the poll per row of `Band::periodic` stops it
/// (R4).
///
/// A hatch of 0.05 pt, turned, and axial under `ca 0.5`: one fill of 2.0·10⁸ tiles, one
/// command, which its own poll alone stops.
#[test]
fn cancel_inside_one_tiling() {
    let hatch = |matrix: &str| {
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 2 /BBox [0 0 0.05 0.05] \
                 /XStep 0.05 /YStep 0.05 /Matrix [{matrix}] /Resources << >>"
            ),
            b"1 0 0 0 k 0 0 0.025 0.05 re f",
        )
    };
    let fill = "/Pattern cs /P0 scn 0 0 612 792 re f\n";
    let patterns = "/Pattern << /P0 5 0 R >>";
    for (name, page, ppi) in [
        ("cells", heavy(fill, 75, patterns, vec![cells()]), 432),
        (
            "turned",
            heavy(
                fill,
                1,
                patterns,
                vec![hatch("0.866025 0.5 -0.5 0.866025 0 0")],
            ),
            600,
        ),
        (
            "composed",
            heavy(
                &format!("/S gs {fill}"),
                1,
                &format!("{patterns} /ExtGState << /S << /ca 0.5 >> >>"),
                vec![hatch("1 0 0 1 0 0")],
            ),
            600,
        ),
    ] {
        let (result, took) = cancel_at_50ms(page, Options::new(ppi));
        assert_eq!(result, Err("render.cancelled"), "{name}");
        assert!(
            took <= Duration::from_secs(5),
            "{name}: returned {took:?} after the cancel"
        );
    }
}
