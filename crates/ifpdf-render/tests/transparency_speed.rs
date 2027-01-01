//! A8 of transparency: the own render against gs with the reference recipe (`tiffsep`, the whole
//! process) on A4 pages: fills and groups at 300 and 600 ppi, `TK` text at 600 ppi (step 5b),
//! stroke and `B` at 300 and 600 ppi (step 5v), shadings at 300 and 600 ppi, text stroke at 600
//! ppi (step 5g). `#[ignore]`, release, one at a time; gs runs one process at a time:
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --features probes --test transparency_speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The time is the best of three runs. The goal is not slower than gs; twice or more is a test
//! failure.
//!
//! Bit depth: `PDFE_A8_BITS=16`: the own render at 16 bits, the gs reference is `psdcmyk16` (the
//! default is 8 bits and `tiffsep`).

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{Bits, Options, render};

/// The bit depth of the run: `PDFE_A8_BITS=16` means 16 bits.
fn bits() -> Bits {
    match std::env::var("PDFE_A8_BITS").as_deref() {
        Ok("16") => Bits::Sixteen,
        _ => Bits::Eight,
    }
}

/// The render parameters with the bit depth of the run.
fn opts(ppi: u32) -> Options {
    let mut o = Options::new(ppi);
    o.bits = bits();
    o
}

fn best(mut f: impl FnMut()) -> Duration {
    (0..3)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .min()
        .unwrap()
}

const A4: &str = "0 0 595.28 841.89";

const MODES: [&str; 15] = [
    "Normal",
    "Multiply",
    "Screen",
    "Overlay",
    "Darken",
    "Lighten",
    "ColorDodge",
    "ColorBurn",
    "HardLight",
    "SoftLight",
    "Difference",
    "Exclusion",
    "Hue",
    "Saturation",
    "Color",
];

fn rect(rng: &mut Lcg) -> (f64, f64, f64, f64) {
    (
        rng.unit() * 560.0,
        rng.unit() * 800.0,
        5.0 + rng.unit() * 60.0,
        5.0 + rng.unit() * 60.0,
    )
}

fn cmyk(rng: &mut Lcg) -> String {
    format!(
        "{:.3} {:.3} {:.3} {:.3} k",
        rng.unit(),
        rng.unit(),
        rng.unit(),
        rng.unit()
    )
}

/// The A8 pages (the seed is in the test) and their resolutions: 10 000 fills with `ca 0.5` and
/// modes (before it Normal instead); 1 000 form groups under a mask over the whole page; 2 000
/// `BT…ET` with a Type 3 glyph, `ca 0.5`, `TK` true (step 5b); 10 000 strokes and 10 000 `re B`
/// with `ca`, `CA` 0.5 and modes (step 5v).
fn pages() -> [(&'static str, Vec<u8>, &'static [u32]); 9] {
    let mut rng = Lcg(0x5120_a8a8);
    let mut gstates = String::new();
    for (i, mode) in MODES.iter().enumerate() {
        gstates.push_str(&format!("/E{i} << /ca 0.5 /BM /{mode} >> "));
    }
    let mut fills = String::new();
    for _ in 0..10_000 {
        let (x, y, w, h) = rect(&mut rng);
        let e = rng.below(15);
        fills.push_str(&format!(
            "/E{e} gs {} {x:.2} {y:.2} {w:.2} {h:.2} re f\n",
            cmyk(&mut rng)
        ));
    }
    let mut first = Pdf::new(A4, &fills);
    first.resources = format!("/ExtGState << {gstates}>>");

    // The mask: a Luminosity group over the whole page, 20 gray stripes.
    let mut mask = String::new();
    for i in 0..20 {
        mask.push_str(&format!(
            "{:.3} g 0 {:.2} 595.28 42.1 re f\n",
            0.2 + 0.04 * f64::from(i),
            42.1 * f64::from(i)
        ));
    }
    let mut objects = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 595.28 841.89] \
         /Group << /S /Transparency /CS /DeviceGray >>",
        mask.as_bytes(),
    )];
    let mut content = String::from("/M gs\n");
    let mut xobjects = String::new();
    for i in 0..1_000 {
        let (x, y, w, h) = rect(&mut rng);
        let isolated = if rng.below(2) == 0 { " /I true" } else { "" };
        let body = format!(
            "{} {x:.2} {y:.2} {w:.2} {h:.2} re f /H gs {} {:.2} {:.2} {:.2} {:.2} re f",
            cmyk(&mut rng),
            cmyk(&mut rng),
            x + w / 4.0,
            y + h / 4.0,
            w / 2.0,
            h / 2.0
        );
        objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{x:.2} {y:.2} {:.2} {:.2}] \
                 /Group << /S /Transparency{isolated} >> \
                 /Resources << /ExtGState << /H << /ca 0.6 /BM /Multiply >> >> >>",
                x + w,
                y + h
            ),
            body.as_bytes(),
        ));
        xobjects.push_str(&format!("/F{i} {} 0 R ", 6 + i));
        let e = rng.below(15);
        content.push_str(&format!("q /E{e} gs /F{i} Do Q\n"));
    }
    let mut second = Pdf::new(A4, &content);
    second.resources = format!(
        "/ExtGState << {gstates} /M << /SMask << /S /Luminosity /G 5 0 R >> >> >> \
         /XObject << {xobjects}>>"
    );
    second.objects = objects;

    // Text: a Type 3 glyph `a` is a square of 700 with `d1`; font size 10–60 pt, colour and place
    // from the seed.
    let mut text = String::from("/H gs\n");
    for _ in 0..2_000 {
        let (x, y, _, _) = rect(&mut rng);
        let size = 10 + rng.below(51);
        text.push_str(&format!(
            "{} BT /T {size} Tf {x:.2} {y:.2} Td (a) Tj ET\n",
            cmyk(&mut rng)
        ));
    }
    let mut third = Pdf::new(A4, &text);
    third.resources = "/ExtGState << /H << /ca 0.5 >> >> /Font << /T 6 0 R >>".into();
    third.objects = vec![
        stream("", b"700 0 0 0 700 700 d1 0 0 700 700 re f"),
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
          /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> \
          /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
          /Widths [400] /Resources << >> >>"
            .to_vec(),
    ];

    // TrueType under a compositor (T1: the glyph is an outline, no cache): 2 000 `BT…ET`
    // Liberation Sans, font size 10–60 pt, `ca 0.5`.
    let program = std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf"),
    )
    .expect("Liberation Sans");
    let mut sans = String::from("/H gs\n");
    for _ in 0..2_000 {
        let (x, y, _, _) = rect(&mut rng);
        let size = 10 + rng.below(51);
        sans.push_str(&format!(
            "{} BT /S {size} Tf {x:.2} {y:.2} Td (Hamburg) Tj ET\n",
            cmyk(&mut rng)
        ));
    }
    let mut fourth = Pdf::new(A4, &sans);
    fourth.resources = "/ExtGState << /H << /ca 0.5 >> >> /Font << /S 5 0 R >>".into();
    fourth.objects = vec![
        b"<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans \
          /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>"
            .to_vec(),
        b"<< /Type /FontDescriptor /FontName /LiberationSans /Flags 32 \
          /FontBBox [-543 -303 1301 980] /ItalicAngle 0 /Ascent 905 /Descent -212 \
          /CapHeight 729 /StemV 80 /FontFile2 7 0 R >>"
            .to_vec(),
        stream(&format!("/Length1 {}", program.len()), &program),
    ];

    // 10 000 shows under a state mask (`TK` true: the `TK` group on the frame of the
    // parent): a Type 3 glyph, font size 10–60 pt.
    let mut masked = String::from("/M gs\n");
    for _ in 0..10_000 {
        let (x, y, _, _) = rect(&mut rng);
        let size = 10 + rng.below(51);
        masked.push_str(&format!(
            "{} BT /T {size} Tf {x:.2} {y:.2} Td (a) Tj ET\n",
            cmyk(&mut rng)
        ));
    }
    let mut fifth = Pdf::new(A4, &masked);
    fifth.resources = "/ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R >> >> >> \
                       /Font << /T 7 0 R >>"
        .into();
    fifth.objects = vec![
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 595.28 841.89] \
             /Group << /S /Transparency /CS /DeviceGray >>",
            mask.as_bytes(),
        ),
        stream("", b"700 0 0 0 700 700 d1 0 0 700 700 re f"),
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
          /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 6 0 R >> \
          /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
          /Widths [400] /Resources << >> >>"
            .to_vec(),
    ];

    // Stroke under a compositor (step 5v): 10 000 strokes of rectangles and polylines with `CA 0.5`
    // and modes, width 0.5–4 pt, every fifth dashed; 10 000 `re B` with `ca` and `CA` 0.5 and
    // modes: an implicit group §11.7.4.4 for each.
    let mut sgs = String::new();
    for (i, mode) in MODES.iter().enumerate() {
        sgs.push_str(&format!("/S{i} << /ca 0.5 /CA 0.5 /BM /{mode} >> "));
    }
    let mut strokes = String::new();
    let mut both = String::new();
    for i in 0..10_000 {
        let (x, y, w, h) = rect(&mut rng);
        let e = rng.below(15);
        let width = 0.5 + rng.unit() * 3.5;
        let dash = if i % 5 == 0 { "[3 2] 0 d" } else { "[] 0 d" };
        let color = cmyk(&mut rng).replace(" k", " K");
        let path = if i % 2 == 0 {
            format!("{x:.2} {y:.2} {w:.2} {h:.2} re")
        } else {
            format!(
                "{x:.2} {y:.2} m {:.2} {:.2} l {:.2} {y:.2} l",
                x + w / 2.0,
                y + h,
                x + w
            )
        };
        strokes.push_str(&format!(
            "/S{e} gs {width:.2} w {dash} {color} {path} S
"
        ));
        let fill = cmyk(&mut rng);
        both.push_str(&format!(
            "/S{e} gs {width:.2} w {fill} {color} {x:.2} {y:.2} {w:.2} {h:.2} re B
"
        ));
    }
    let mut sixth = Pdf::new(A4, &strokes);
    sixth.resources = format!("/ExtGState << {sgs}>>");
    let mut seventh = Pdf::new(A4, &both);
    seventh.resources = format!("/ExtGState << {sgs}>>");

    // Shadings under a compositor (step 5g): 2 000: an axial and a radial `sh` under a rectangle
    // clip and fills by a shading pattern, `ca 0.5` and 15 modes (a shading group §7.4 for each).
    let mut shades = String::new();
    for i in 0..2_000 {
        let (x, y, w, h) = rect(&mut rng);
        let e = rng.below(15);
        let name = if i % 2 == 0 { "A" } else { "R" };
        if i % 4 < 2 {
            shades.push_str(&format!(
                "q /E{e} gs {x:.2} {y:.2} {w:.2} {h:.2} re W n /S{name} sh Q\n"
            ));
        } else {
            shades.push_str(&format!(
                "q /E{e} gs /Pattern cs /P{name} scn {x:.2} {y:.2} {w:.2} {h:.2} re f Q\n"
            ));
        }
    }
    let mut eighth = Pdf::new(A4, &shades);
    eighth.resources = format!(
        "/ExtGState << {gstates}>> /Shading << /SA 5 0 R /SR 6 0 R >> \
         /Pattern << /PA 7 0 R /PR 8 0 R >>"
    );
    eighth.objects = vec![
        b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 595 842] /Extend [true true] \
          /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.5 0 1] /N 1 >> >>"
            .to_vec(),
        b"<< /ShadingType 3 /ColorSpace /DeviceCMYK /Coords [300 420 0 300 420 500] \
          /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 1 0 0] \
          /C1 [0 0 1 0.3] /N 1 >> >>"
            .to_vec(),
        b"<< /PatternType 2 /Shading 5 0 R >>".to_vec(),
        b"<< /PatternType 2 /Shading 6 0 R >>".to_vec(),
    ];

    // Text stroke under a compositor (step 5g): 2 000 shows of mode 2 in Liberation Sans, font size
    // 10–60 pt, `ca` and `CA` 0.5, `TK` false: glyph by glyph with a comparison of overlaps.
    let mut outlined = String::from("/O gs 0.6 w 2 Tr\n");
    for _ in 0..2_000 {
        let (x, y, _, _) = rect(&mut rng);
        let size = 10 + rng.below(51);
        let color = cmyk(&mut rng).replace(" k", " K");
        outlined.push_str(&format!(
            "{} {color} BT /S {size} Tf 2 Tr {x:.2} {y:.2} Td (Hamburg) Tj ET\n",
            cmyk(&mut rng)
        ));
    }
    let mut ninth = Pdf::new(A4, &outlined);
    ninth.resources =
        "/ExtGState << /O << /ca 0.5 /CA 0.5 /TK false >> >> /Font << /S 5 0 R >>".into();
    ninth.objects = fourth.objects.clone();
    [
        ("10 000 заливок с ca и режимами", first.bytes(), &[300, 600]),
        ("1 000 групп форм под маской", second.bytes(), &[300, 600]),
        ("2 000 BT…ET Type 3, ca 0.5, TK", third.bytes(), &[600]),
        ("2 000 BT…ET TrueType, ca 0.5", fourth.bytes(), &[600]),
        ("10 000 показов под маской, TK", fifth.bytes(), &[600]),
        ("10 000 обводок с CA и режимами", sixth.bytes(), &[300, 600]),
        (
            "10 000 re B с ca, CA и режимами",
            seventh.bytes(),
            &[300, 600],
        ),
        (
            "2 000 шейдингов с ca и режимами",
            eighth.bytes(),
            &[300, 600],
        ),
        (
            "2 000 показов Tr 2, ca CA 0.5, TK false",
            ninth.bytes(),
            &[600],
        ),
    ]
}

#[test]
#[ignore]
fn transparency_against_gs() {
    if !gs_ready("transparency_against_gs") {
        return;
    }
    let dir = Temp::new("transparency-speed");
    let mut slow = Vec::new();
    for (k, (name, bytes, ppis)) in pages().into_iter().enumerate() {
        let path = dir.0.join(format!("p{k}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        for &ppi in ppis {
            let mut work = 0;
            let ours = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &opts(ppi)).unwrap();
                work = r.spent.work;
            });
            let out = dir.0.join(format!("p{k}-{ppi}"));
            std::fs::create_dir_all(&out).unwrap();
            let (device, file): (&[&str], &str) = match bits() {
                Bits::Eight => (
                    &[
                        "-sDEVICE=tiffsep",
                        "-dTIFFDateTime=false",
                        "-dPrintSpotCMYK=true",
                    ],
                    "p.tif",
                ),
                Bits::Sixteen => (&["-sDEVICE=psdcmyk16"], "p.psd"),
            };
            let gs = best(|| {
                let status = Command::new(GS)
                    .args([
                        "-q",
                        "-dSAFER",
                        "-dBATCH",
                        "-dNOPAUSE",
                        "-dNONATIVEFONTMAP",
                        &format!("-r{ppi}"),
                    ])
                    .args(device)
                    .args([
                        "-dMaxSpots=60",
                        "-dMaxBitmap=1000000000000000",
                        "-dFirstPage=1",
                        "-dLastPage=1",
                    ])
                    .arg(format!("-sOutputFile={}", out.join(file).display()))
                    .arg(&path)
                    .status()
                    .unwrap();
                assert!(status.success());
            });
            let ratio = ours.as_secs_f64() / gs.as_secs_f64();
            eprintln!(
                "{name}, {ppi} ppi, {:?}: own {:.3} s, gs {:.3} s, ratio {ratio:.2}, work {work}",
                bits(),
                ours.as_secs_f64(),
                gs.as_secs_f64()
            );
            if ratio >= 2.0 {
                slow.push(format!("{name} {ppi}"));
            }
        }
    }
    assert!(
        slow.is_empty(),
        "slower than gs by a factor of two or more: {slow:?}"
    );
}

/// The own side of A8 without gs (V5: the number before and after the speed-up of blending): the
/// time is the best of three, the hash of the plates is byte equality before and after the edit.
/// `PDFE_A8_DPI` is the resolutions separated by commas (default 300,600); `PDFE_A8_ONLY` is a part
/// of the page name; `PDFE_A8_BITS` is the bit depth.
///
/// ```sh
/// cargo test --release -p ifpdf-render --features probes --test transparency_speed ours -- --ignored --nocapture
/// ```
#[test]
#[ignore]
fn ours() {
    let ppis: Vec<u32> = std::env::var("PDFE_A8_DPI")
        .unwrap_or_else(|_| "300,600".into())
        .split(',')
        .map(|v| v.trim().parse().expect("PDFE_A8_DPI"))
        .collect();
    let only = std::env::var("PDFE_A8_ONLY").ok();
    for (name, bytes, own) in pages() {
        if only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            continue;
        }
        for &ppi in ppis.iter().filter(|d| own.contains(d)) {
            let mut hash = String::new();
            let time = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &opts(ppi)).unwrap();
                hash = plates_hash(&to_gsref(&r.plates));
            });
            eprintln!(
                "{name}, {ppi} ppi, {:?}: own {:.3} s, plates {hash}",
                bits(),
                time.as_secs_f64()
            );
        }
    }
}

/// The speed of SoftLight: an A4 page at 300 ppi, two fills of the whole page, the second in the
/// mode SoftLight, Overlay or Multiply; 8 and 16 bits, work (16 bits with the count O13), the best
/// of 5. SoftLight no longer than 1.8 × (at 8 bits) and 3 × (at 16 bits) of Overlay and Multiply
/// of the same scene; measure at a machine load < 24. The load (load per minute) is printed before
/// and after the measurement of every bit depth next to the times ([`load_1m`]).
///
///
///
///
/// ```sh
/// cargo test --release -p ifpdf-render --features probes --test transparency_speed softlight_speed -- --ignored --nocapture
/// ```
/// The machine load is the load per minute: `sysctl -n vm.loadavg` (macOS), otherwise
/// `/proc/loadavg` (Linux); `None` if it cannot be read.
fn load_1m() -> Option<f64> {
    let text = Command::new("sysctl")
        .args(["-n", "vm.loadavg"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .or_else(|| std::fs::read_to_string("/proc/loadavg").ok())?;
    text.split(|c: char| c.is_whitespace() || c == '{' || c == '}')
        .find(|w| !w.is_empty())?
        .parse()
        .ok()
}

/// The load for printing: a number or '?'.
fn load_text(load: Option<f64>) -> String {
    load.map_or_else(|| "?".into(), |l| format!("{l:.1}"))
}

#[test]
#[ignore]
fn softlight_speed() {
    // The three modes are interleaved, one run of each per round: a burst of foreign load hits all
    // three, not one (the best of 5 for each mode).
    let page = |mode: &str| {
        let content =
            "0.3 0.5 0.7 0.2 k 0 0 596 842 re f /E gs 0.2 0.6 0.45 0.8 k 0 0 596 842 re f";
        let mut pdf = Pdf::new(A4, content);
        pdf.resources = format!("/ExtGState << /E << /BM /{mode} >> >>");
        pdf.bytes()
    };
    let pages = ["SoftLight", "Overlay", "Multiply"].map(page);
    let mut slow = Vec::new();
    for bits in [Bits::Eight, Bits::Sixteen] {
        let mut o = Options::new(300);
        o.bits = bits;
        let mut best = [f64::INFINITY; 3];
        let load_before = load_1m();
        for _ in 0..5 {
            for (bytes, best) in pages.iter().zip(best.iter_mut()) {
                let doc = open(bytes);
                let page = doc.page(1).unwrap().unwrap();
                let t = Instant::now();
                render(&doc, &page, &o).unwrap();
                *best = best.min(t.elapsed().as_secs_f64());
            }
        }
        let [soft, overlay, multiply] = best;
        let load = format!(
            "load (load per minute) {} → {}",
            load_text(load_before),
            load_text(load_1m())
        );
        eprintln!(
            "{bits:?}: SoftLight {soft:.3} s, Overlay {overlay:.3} s, Multiply {multiply:.3} s; SoftLight / Overlay {:.2}, SoftLight / Multiply {:.2}; {load}",
            soft / overlay,
            soft / multiply
        );
        let limit = match bits {
            Bits::Eight => 1.8,
            Bits::Sixteen => 3.0,
        };
        if soft > limit * overlay.min(multiply) {
            slow.push(format!("{bits:?} (threshold {limit} ×; {load})"));
        }
    }
    assert!(
        slow.is_empty(),
        "SoftLight is longer than the threshold to Overlay or Multiply: {slow:?}"
    );
}
