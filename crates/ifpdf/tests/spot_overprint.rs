//! A document in which a spot ink takes part in overprint on the CMYK composite devices: drawn
//! as in print, every other one as `-difPDFProof=false` draws it.
mod common;

use std::path::PathBuf;

use common::onebit::tiff;
use common::{bin, call, dir};

const DEVICE: &str = "-difPDFProof=false";

/// Pages of 400 x 40 pt over one set of resources: the spot ink `/A` = 0 .5 1 .1, its tint by a
/// line, `/R` the same ink with a tint that is no line, `/B` = .8 0 .2 0, `/E` = 0 .5 1 .4, `/D`
/// Cyan and `/A`; `/O` and `/Z`: overprint of mode 1 and 0, `/N` none; `/F0` a group of `0 0 0 1 k`
/// that overprints.
fn file(pages: &[&str], states: bool) -> Vec<u8> {
    let tint = |c1: &str, n: u8| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N {n} >>")
    };
    let on = |mode: u8| match states {
        true => format!("<< /OP true /op true /OPM {mode} >>"),
        false => "<< >>".to_owned(),
    };
    let resources = format!(
        "<< /ColorSpace << /A [/Separation /A /DeviceCMYK {a}] /R [/Separation /A /DeviceCMYK {r}] \
         /B [/Separation /B /DeviceCMYK {b}] /E [/Separation /E /DeviceCMYK {e}] \
         /D [/DeviceN [/Cyan /A] /DeviceCMYK 4 0 R] >> \
         /ExtGState << /O {o} /Z {z} /N << /OP false /op false >> /H << /ca .5 >> \
         /X << /BM /Multiply >> >> /XObject << /F0 5 0 R >> >>",
        a = tint("0 .5 1 .1", 1),
        r = tint("0 .5 1 .1", 2),
        b = tint(".8 0 .2 0", 1),
        e = tint("0 .5 1 .4", 1),
        o = on(1),
        z = on(0),
    );
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 6 + 2 * i))
        .collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        ),
        resources,
        common::stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            "{ dup .5 mul exch dup .1 mul }",
        ),
        common::stream(
            "/Subtype /Form /BBox [0 0 400 40] /Resources 3 0 R /Group << /S /Transparency >>",
            "/O gs 0 0 0 1 k 0 0 400 40 re f",
        ),
    ];
    for (i, content) in pages.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 40] /Resources 3 0 R /Contents {} 0 R >>",
            7 + 2 * i
        ));
        objects.push(common::stream("", content));
    }
    common::raw_pdf(&objects)
}

/// Squares of 20 x 20 pt in columns of 20 x 40: what lies under them, what is painted, and the
/// values C, M, Y, K of its middle. Those of `/A` and `/D` are gs with
/// `-dOverprint=/simulate`, those of `/E` the composite of `tiffsep` ("Covering black and
/// transparency").
const SQUARES: &[(&str, &str, [u8; 4])] = &[
    ("0 .6 0 0 k", "/O gs /A cs 1 scn", [0, 255, 255, 25]),
    ("0 .6 0 0 k", "/O gs /A cs .5 scn", [0, 216, 127, 12]),
    ("/A cs 1 scn", "/O gs 0 0 0 1 k", [0, 127, 255, 255]),
    ("/A cs 1 scn", "/Z gs 1 0 0 0 k", [255, 127, 255, 25]),
    ("/A cs 1 scn", "/O gs .5 g", [0, 127, 255, 152]),
    ("/A cs 1 scn", "/O gs /B cs 1 scn", [204, 127, 255, 25]),
    ("0 .6 0 0 k", "/O gs /D cs 1 .5 scn", [255, 216, 127, 12]),
    ("0 .6 0 0 k", "/O gs /A cs 0 scn", [0, 153, 0, 0]),
    ("0 .6 0 0 k", "/X gs /O gs /A cs 1 scn", [0, 255, 255, 25]),
    ("0 .6 0 0 k", "/H gs /O gs /A cs 1 scn", [0, 217, 128, 12]),
];
const COVERED: [[u8; 4]; 2] = [[0, 63, 127, 177], [0, 127, 255, 230]];

fn squares() -> String {
    let mut out = String::new();
    for (i, (under, over, _)) in SQUARES.iter().enumerate() {
        let x = 20 * i;
        out += &format!("q {under} {x} 0 20 40 re f Q q {over} {x} 10 20 20 re f Q ");
    }
    let x = 20 * SQUARES.len();
    // Black over a spot ink, a white object at half its opacity after it.
    out += &format!(
        "q /E cs 1 scn {x} 0 40 40 re f Q q /O gs 0 0 0 1 k {x} 10 20 20 re f Q \
         q /H gs 0 0 0 0 k {x} 10 20 20 re f Q "
    );
    // The black in a group at half its opacity.
    let x = x + 20;
    out + &format!("q {x} 10 20 20 re W n /H gs /F0 Do Q")
}

/// The middles of the squares of [`squares`].
fn middles(samples: &[u8]) -> Vec<[u8; 4]> {
    (0..SQUARES.len() + COVERED.len())
        .map(|i| {
            let at = 4 * (20 * 400 + 20 * i + 10);
            samples[at..at + 4].try_into().expect("a pixel")
        })
        .collect()
}

struct Runs {
    dir: PathBuf,
}

impl Runs {
    fn new(name: &str, inputs: &[(&str, Vec<u8>)]) -> Runs {
        let dir = dir(name);
        for (name, bytes) in inputs {
            std::fs::write(dir.join(name), bytes).expect("input");
        }
        Runs { dir }
    }

    /// The files of the pages 1 to `n`, and stderr.
    fn pages(&self, n: u32, device: &str, args: &[&str]) -> (Vec<Vec<u8>>, String) {
        let device = format!("-sDEVICE={device}");
        let all = [&["-q", "-r72", "-o", "page%d", &device], args].concat();
        let o = call(&bin(), &all, &self.dir);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(o.status.success(), "{device} {args:?}: {err}");
        let page = |n: u32| std::fs::read(self.dir.join(format!("page{n}"))).expect("page");
        ((1..=n).map(page).collect(), err)
    }

    fn page(&self, device: &str, args: &[&str]) -> (Vec<u8>, String) {
        let (mut pages, err) = self.pages(1, device, args);
        (pages.remove(0), err)
    }
}

/// T1: overprint of a spot ink and over one, by plain colours, a blend mode and an opacity.
#[test]
fn spot_inks_overprint_as_in_print() {
    let r = Runs::new("s1431_print", &[("a.pdf", file(&[&squares()], true))]);
    let (page, err) = r.page("tiff32nc", &["a.pdf"]);
    let want: Vec<[u8; 4]> = SQUARES.iter().map(|s| s.2).chain(COVERED).collect();
    assert_eq!(middles(&tiff(&page).strips), want);
    assert!(
        err.contains(
            "a.pdf: drawn as in print: overprint of a spot ink on page 1; -difPDFProof=false"
        ),
        "{err}"
    );
    let (page, err) = r.page("tiff32nc", &[DEVICE, "a.pdf"]);
    let knocked = middles(&tiff(&page).strips);
    assert_eq!(knocked[0], [0, 127, 255, 25], "through the alternate");
    assert!(!err.contains("drawn as in print"), "{err}");
}

/// T1: a profile key converts the process inks an object paints and not the plane of the spot ink
/// under it, so white that overprints has the sign, and the picture is the composite of `tiffsep`.
#[test]
fn converted_process_inks_cover_nothing() {
    let white = "/A cs 1 scn 0 0 40 40 re f /O gs 0 0 0 0 k 0 0 40 40 re f";
    let r = Runs::new("s1431_converted", &[("a.pdf", file(&[white], true))]);
    let profile = concat!(
        "-sOutputICCProfile=",
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-transform/tests/data/s152_cmyk_linear.icc"
    );
    let first = |device: &str| {
        let (page, err) = r.page(device, &[profile, "-sCompression=none", "a.pdf"]);
        (middles(&tiff(&page).strips)[0], err)
    };
    let (got, err) = first("tiff32nc");
    assert_eq!(got, first("tiffsep").0);
    assert!(err.contains("overprint of a spot ink on page 1"), "{err}");
}

/// T2: every device of a composite shows the picture of `tiff32nc`, each on its own way to the file.
#[test]
fn every_composite_device_draws_the_same() {
    let r = Runs::new("s1431_devices", &[("a.pdf", file(&[&squares()], true))]);
    let page = |device: &str, args: &[&str]| r.page(device, &[args, &["a.pdf"]].concat()).0;
    let base = tiff(&page("tiff32nc", &[])).strips;
    let pam = page("pamcmyk32", &[]);
    assert!(pam.ends_with(&base), "pamcmyk32");
    assert_eq!(
        tiff(&page("tiffscaled32", &[])).strips,
        base,
        "tiffscaled32"
    );
    let deep = tiff(&page("tiff64nc", &[])).strips;
    let high: Vec<u8> = deep.iter().skip(1).step_by(2).copied().collect();
    for (i, (got, want)) in middles(&high).iter().zip(middles(&base)).enumerate() {
        // A level for each plate cut to 8 bits: in the last two squares two of them add up on K.
        let bound = if i < SQUARES.len() { 1 } else { 2 };
        let far = got.iter().zip(want).map(|(a, b)| a.abs_diff(b)).max();
        assert!(far <= Some(bound), "tiff64nc, {i}: {got:?}, {want:?}");
    }

    let jpeg = page("jpegcmyk", &["-dJPEGQ=100"]);
    let jpeg = ifpdf_jpeg::decode(&jpeg, &ifpdf_jpeg::Limits::default(), None).expect("a JPEG");
    for (got, want) in middles(&jpeg.data).iter().zip(middles(&base)) {
        // The samples of a CMYK JPEG are inverted, as its Adobe marker says.
        let far = got
            .iter()
            .zip(want)
            .map(|(a, b)| (255 - a).abs_diff(b))
            .max();
        assert!(far <= Some(3), "jpegcmyk: {got:?}, {want:?}");
    }

    // 80 x 80 pixels of a square, a sample a bit.
    let bits = tiff(&page("tiffscaled4", &["-r288"]));
    let (w, _, n, samples) = bits.pixels();
    let (w, n) = (w as usize, n as usize);
    for (i, want) in middles(&base).iter().enumerate() {
        for (c, want) in want.iter().enumerate() {
            let ink: usize = (40..120)
                .flat_map(|y| (80 * i..80 * (i + 1)).map(move |x| (y, x)))
                .map(|(y, x)| usize::from(samples[(y * w + x) * n + c]))
                .sum();
            let far = (ink as f64 / 6400.0 - f64::from(*want) / 255.0).abs();
            assert!(far < 0.02, "tiffscaled4: square {i}, channel {c}: {far}");
        }
    }

    let count = |tone: bool| {
        let value = |c: usize| {
            let ink = base.iter().skip(c).step_by(4);
            let part: f64 = match tone {
                true => ink.map(|v| f64::from(*v) / 2.55).sum(),
                false => ink.map(|v| f64::from(u8::from(*v != 0))).sum(),
            };
            part * 4.0 / base.len() as f64
        };
        let [c, m, y, k] = [0, 1, 2, 3].map(value);
        format!("{c:8.5} {m:8.5} {y:8.5} {k:8.5} CMYK OK\n")
    };
    for (device, tone) in [("inkcov", false), ("ink_cov", true)] {
        let line = page(device, &[]);
        assert_eq!(String::from_utf8_lossy(&line), count(tone), "{device}");
    }
}

/// T3: a document without the sign keeps its bytes and gets no line; `/disable` leaves none.
#[test]
fn a_document_without_the_sign_keeps_its_bytes() {
    let spot = "/A cs 1 scn 0 0 20 40 re f";
    let pages = [
        (
            "overprint before the spot ink",
            "/O gs .5 g 0 0 20 40 re f /N gs /R cs .5 scn 9 9 20 20 re f",
        ),
        ("a state never used", "/R cs .5 scn 0 0 20 40 re f"),
        (
            "black over it",
            &format!("{spot} /O gs 0 0 0 1 k 0 10 20 20 re f"),
        ),
        (
            "no overprint",
            &format!("{spot} 0 .6 0 0 k 0 10 20 20 re f"),
        ),
        (
            "process inks alone",
            "0 .6 0 0 k 0 0 20 40 re f /O gs 1 0 0 0 k 0 10 20 20 re f",
        ),
    ];
    let r = Runs::new("s1431_no_sign", &[]);
    for (name, content) in pages {
        std::fs::write(r.dir.join("a.pdf"), file(&[content], true)).expect("input");
        let (page, err) = r.page("tiff32nc", &["a.pdf"]);
        assert!(page == r.page("tiff32nc", &[DEVICE, "a.pdf"]).0, "{name}");
        assert!(!err.contains("drawn as in print"), "{name}: {err}");
    }
    std::fs::write(r.dir.join("a.pdf"), file(&[&squares()], true)).expect("input");
    std::fs::write(r.dir.join("b.pdf"), file(&[&squares()], false)).expect("input");
    let (page, err) = r.page("tiff32nc", &["-dOverprint=/disable", "a.pdf"]);
    assert!(page == r.page("tiff32nc", &["b.pdf"]).0, "/disable");
    assert!(!err.contains("drawn as in print"), "{err}");
}

/// T7: the sign is that of the document, one line an input; the key turns it off before the inputs.
#[test]
fn keys_and_inputs() {
    let curve = "/R cs .5 scn 0 0 400 40 re f";
    let over = format!("{curve} /O gs .5 g 0 0 20 40 re f");
    let r = Runs::new(
        "s1431_keys",
        &[
            ("a.pdf", file(&[curve], true)),
            ("b.pdf", file(&[curve, &over, &over], true)),
        ],
    );
    let tint = |page: &[u8]| middles(&tiff(page).strips)[5];
    let (alternate, solid) = ([0, 32, 64, 6], [0, 63, 127, 12]);
    let (pages, err) = r.pages(4, "tiff32nc", &["a.pdf", "b.pdf"]);
    assert_eq!(
        pages[0],
        r.page("tiff32nc", &["a.pdf"]).0,
        "the first input"
    );
    let tints: Vec<_> = pages.iter().map(|p| tint(p)).collect();
    assert_eq!(tints, [alternate, solid, solid, solid]);
    let lines: Vec<_> = err
        .lines()
        .filter(|l| l.contains("drawn as in print"))
        .collect();
    assert_eq!(
        lines,
        [
            "Warning: pdf.by_standard: b.pdf: drawn as in print: overprint of a spot ink on page 2; \
          -difPDFProof=false draws spot inks through their alternate colours"
        ]
    );
    let first = |args: &[&str]| tint(&r.page("tiff32nc", args).0);
    assert_eq!(
        first(&["-dLastPage=1", "b.pdf"]),
        solid,
        "the sign is on page 2"
    );
    let simulate = "-dOverprint=/simulate";
    assert_eq!(first(&[DEVICE, simulate, "b.pdf"]), alternate);
    assert_eq!(first(&[simulate, DEVICE, "b.pdf"]), alternate);
    assert_eq!(first(&["b.pdf", DEVICE]), solid, "after the input");
}
