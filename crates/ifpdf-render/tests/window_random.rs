//! A window paints, and notes, what the whole page does there, on random pages.
//!
//! A seed makes a page and two windows. Each window is rendered fresh and, in turn, through one kept
//! document. Fresh and served, its samples are the crop of the page's; fresh, it gives no note that
//! the page lacks; served, it gives the notes of its fresh render.
//!
//! What varies, and the code it reaches:
//! - the shape: 144 x 108 pt at 100 ppi, where windows hold over half of the rows and paths stay
//!   whole; 72 x 432 pt at 100 ppi, windows under half, where clips and regions are cut; 72 x 576 pt
//!   at 144 ppi, where many clips and glyphs are taller than a block of rows and are known by rows;
//! - the mode: plain, gs, the gs gray rule, 16 bits, each a branch of the compositor or the colour
//!   converter of its own; an RGB device with alpha on a few pages, one costs 40 ms of a thread;
//! - fresh and served: the replay of a prepared page.
//!
//! What it does not see: a note that a window loses for an object inside it (the rows of
//! `check_notes_ref` in `window.rs` see that), a rough window, whose pixels nothing promises (`ROUGH`
//! there holds its rows), and `Plates::shared`, where a whole page leaves values under a stencil or
//! a form painted by a function-based shading at 16 bits.
//!
//!
//!
//!
//! `random_windows` takes about 5 s of a debug run on 8 threads. The long run, 400,000 pages in about
//! 5 minutes: `cargo test --release -p ifpdf-render --test window_random -- --ignored`.
//!
//! The generator is frozen: a draw added, dropped or given another range turns every seed into
//! another page. A fault found here goes into `window.rs` as a row with its shrunk page.

mod common;

use std::sync::Arc;

use common::*;
use ifpdf_render::{
    Bits, ColorKind, KeptDocument, Options, Plates, Process, Rendered, Samples, Window,
};

struct Rng(u64);

impl Rng {
    fn of(seed: u64) -> Rng {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        for _ in 0..4 {
            r.next();
        }
        r
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 11) % n
    }
    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len() as u64) as usize]
    }
    /// A number of hundredths below `n`.
    fn c(&mut self, n: u64) -> f64 {
        self.below(n * 100) as f64 / 100.0
    }
}

/// The page in points and its resolution.
#[derive(Clone, Copy, Debug)]
struct Shape {
    w: u64,
    h: u64,
    ppi: u32,
}

const SHAPES: [Shape; 2] = [
    Shape {
        w: 144,
        h: 108,
        ppi: 100,
    },
    Shape {
        w: 72,
        h: 432,
        ppi: 100,
    },
];
/// The shape that replaces the seed's own in a run of its own.
const TALL: Shape = Shape {
    w: 72,
    h: 576,
    ppi: 144,
};

fn path(r: &mut Rng, s: Shape) -> String {
    let (w, h) = (s.w, s.h);
    match r.below(9) {
        0..=2 => format!(
            "{:.2} {:.2} {:.2} {:.2} re",
            r.c(w),
            r.c(h),
            1.0 + r.c(w / 3),
            1.0 + r.c(h / 5)
        ),
        3 => format!(
            "{:.2} {:.2} {:.2} {:.2} re",
            r.c(w / 2),
            r.c(h / 3),
            1.0 + r.c(w),
            1.0 + r.c(h)
        ),
        4 | 5 => {
            let mut out = String::new();
            for k in 0..3 + r.below(3) {
                out += &format!(
                    "{:.2} {:.2} {} ",
                    r.c(w),
                    r.c(h),
                    if k == 0 { "m" } else { "l" }
                );
            }
            out + "h"
        }
        6 => {
            let (x, y) = (r.c(w), r.c(h));
            let mut out = String::new();
            for k in 0..3 {
                out += &format!(
                    "{:.2} {:.2} {} ",
                    x + r.c(20),
                    y + r.c(20),
                    if k == 0 { "m" } else { "l" }
                );
            }
            out + "h"
        }
        7 => format!(
            "{:.2} {:.2} m {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c",
            r.c(w),
            r.c(h),
            r.c(w),
            r.c(h),
            r.c(w),
            r.c(h),
            r.c(w),
            r.c(h)
        ),
        _ => format!(
            "{:.2} {:.2} m {:.2} {:.2} l",
            r.c(w),
            r.c(h),
            r.c(w),
            r.c(h)
        ),
    }
}

const COLORS: [&str; 34] = [
    "0 0.5 0 0 k",
    "1 0 0 0 k",
    "0.3 g",
    "1 0 0 rg",
    "0 0 0.4 0.2 K",
    "0.6 G",
    "0 1 0 RG",
    "/S cs 0.5 scn",
    "/S CS 0.3 SCN",
    "/S2 cs 0.4 scn",
    "/S2 CS 0.8 SCN",
    "/DN cs 0.3 0.6 scn",
    "/DN CS 0.2 0.9 SCN",
    "/IC cs 2.4999999 sc",
    "/IC cs 1 sc",
    "/IC CS 1.4999999 SC",
    "/L cs 50 10 -20 sc",
    "/CG cs 0.5 sc",
    "/S cs",
    "/S2 CS",
    "/Pattern cs /P2 scn",
    "/Pattern cs /P2 scn",
    "/Pattern CS /P2 SCN",
    "/Pattern cs /P3 scn",
    "/Pattern cs /PB scn",
    "/Pattern cs /P1 scn",
    "/Pattern cs /T scn",
    "/Pattern cs /T scn",
    "/Pattern CS /T SCN",
    "/Pattern cs /TB scn",
    "/Pattern cs /TO scn",
    "/Pattern cs /TI scn",
    "/PU cs 0 0.7 0 0 /TU scn",
    "/Pattern cs /TS scn",
];
const STATES: [&str; 31] = [
    "/Perceptual ri",
    "/Saturation ri",
    "/RelativeColorimetric ri",
    "/AbsoluteColorimetric ri",
    "/SA gs",
    "/NSA gs",
    "/O gs",
    "/O gs",
    "/O0 gs",
    "/OF gs",
    "/M gs",
    "/MA gs",
    "/N gs",
    "/C gs",
    "/C gs",
    "/MU gs",
    "/A gs",
    "/A gs",
    "/OA gs",
    "/NO gs",
    "/BP gs",
    "/TKF gs",
    "/AIS gs",
    "4 w",
    "0 w",
    "10 w",
    "1 J",
    "2 j",
    "[5 2] 0 d",
    "[] 0 d",
    "0.2 i",
];
const IMAGES: [&str; 13] = [
    "/I1", "/I1", "/I2", "/I2", "/I3", "/I4", "/I5", "/I6", "/I7", "/I8", "/I9", "/Broken", "/None",
];
const FORMS: [&str; 7] = ["/F", "/F2", "/G", "/GK", "/GS", "/GR", "/GC"];

fn paint(r: &mut Rng, s: Shape) -> String {
    let (w, h) = (s.w, s.h);
    match r.below(18) {
        0..=5 => format!(
            "{} {}",
            path(r, s),
            r.pick(&["f", "f", "f", "f*", "S", "S", "s", "B", "b*"])
        ),
        6..=8 => {
            let (x, y) = (r.c(w), r.c(h));
            let (a, b) = (1.0 + r.c(40), 1.0 + r.c(40));
            let m = match r.below(5) {
                0 => format!("{a:.2} {:.2} {:.2} {b:.2}", r.c(20) - 10.0, r.c(20) - 10.0),
                1 => format!("0 {b:.2} {:.2} 0", -a),
                2 => format!("{a:.2} 0 0 {:.2}", -b),
                _ => format!("{a:.2} 0 0 {b:.2}"),
            };
            format!("q {m} {x:.2} {y:.2} cm {} Do Q", r.pick(&IMAGES))
        }
        9 => {
            format!(
                "q 1 0 0 1 {:.2} {:.2} cm {} Do Q",
                r.c(w) - 20.0,
                r.c(h) - 10.0,
                r.pick(&FORMS)
            )
        }
        10 => format!(
            "q {} W n {} sh Q",
            path(r, s),
            r.pick(&["/S2", "/S3", "/SB", "/S1"])
        ),
        11 | 12 => format!(
            "BT /T3 {} Tf {} Tr {:.2} {:.2} Td ({}) Tj ET",
            r.pick(&["1", "1", "2", "0.5", "10"]),
            r.pick(&["0", "0", "0", "1", "2", "3", "7"]),
            r.c(w),
            r.c(h),
            r.pick(&["ab", "a", "b", "cd", "ba", "dc", "aaa"])
        ),
        13 => format!(
            "BT /T3 1 Tf 1 0 0 1 {:.2} {:.2} Tm ({}) Tj ET",
            r.c(w / 2),
            r.c(h) - 0.4 * h as f64,
            r.pick(&["ef", "e", "f", "fe"])
        ),
        14 | 15 => format!(
            "BT /F1 {} Tf {} Tr {:.2} {:.2} Td ({}) Tj {}ET",
            r.pick(&["9", "24", "60", "150"]),
            r.pick(&["0", "0", "0", "1", "2", "3", "7", "5"]),
            r.c(w),
            r.c(h),
            r.pick(&["Window", "Tiles", "Cut", "Win"]),
            r.pick(&["", "", "0 20 Td (Tile) Tj "])
        ),
        16 => format!(
            "{:.2} 0 0 {:.2} {:.2} {:.2} cm BI /W 1 /H 1 /IM true /D [0 1] /F /AHx ID 00> EI",
            1.0 + r.c(9),
            1.0 + r.c(60),
            r.c(w),
            r.c(h)
        ),
        _ => format!("{} n", path(r, s)),
    }
}

fn tokens(r: &mut Rng, s: Shape) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0;
    for _ in 0..3 + r.below(16) {
        match r.below(20) {
            0 | 1 => {
                out.push("q".to_string());
                depth += 1;
            }
            2 | 3 if depth > 0 => {
                out.push("Q".to_string());
                depth -= 1;
            }
            4..=7 => out.push(r.pick(&COLORS).to_string()),
            8..=11 => out.push(r.pick(&STATES).to_string()),
            12 => out.push(format!("{} {} n", path(r, s), r.pick(&["W", "W*"]))),
            _ => {
                let p = paint(r, s);
                // The matrix of an inline image stays its own.
                out.push(if p.contains("BI ") {
                    format!("q {p} Q")
                } else {
                    p
                });
            }
        }
    }
    out
}

/// What of the page's dictionary the seed picks: its group, the content in a group form.
#[derive(Clone, Copy, Debug)]
struct Frame {
    page: &'static str,
    group: Option<&'static str>,
}

fn font() -> Vec<u8> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures/f1-nobytecode.ttf");
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn pdf_of(content: &str, s: Shape, frame: Frame, font: &[u8]) -> Pdf {
    let media = format!("0 0 {} {}", s.w, s.h);
    let (w, h) = (s.w, s.h);
    let ramp = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >>";
    let gray = "[/Separation /Spot /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.2] /N 1 >>]";
    let gold = "[/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.3 0.8 0.1] /N 1 >>]";
    let axial = |more: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace /DeviceCMYK {more} /Coords [0 0 {w} {h}] /Extend [true true] /Function {ramp} >>"
        )
    };
    let radial = format!(
        "<< /ShadingType 3 /ColorSpace /DeviceGray /Coords [{} {} 2 {} {} 30] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>",
        w / 2,
        h / 2,
        w / 2,
        h / 2
    );
    let kind1 = format!(
        "<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 1 0 1] /Matrix [{w} 0 0 {h} 0 0] /Function 27 0 R >>"
    );
    let bbox = axial(&format!(
        "/BBox [{} {} {} {}]",
        w / 6,
        h / 4,
        w * 2 / 3,
        h * 5 / 6
    ));
    let spaces = format!(
        "/ColorSpace << /S {gray} /S2 {gold} /DN [/DeviceN [/Cyan /Gold] /DeviceCMYK 26 0 R] \
         /IC [/Indexed /DeviceCMYK 3 <00000000 00FF0000 FF000000 0000FF00>] /PU [/Pattern /DeviceCMYK] \
         /L [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>] \
         /CG [/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2 >>] >>"
    );
    let mask = |kind: &str| format!("<< /SMask << /Type /Mask /S {kind} /G 12 0 R >> >>");
    let states = format!(
        "/ExtGState << /SA << /SA true >> /NSA << /SA false >> /O << /OP true /op true /OPM 1 >> /O0 << /OP true /op true /OPM 0 >> \
         /OF << /OP false /op false >> /M {} /MA {} /N << /SMask /None >> /C << /BM /CompatibleOverprint >> /MU << /BM /Multiply >> \
         /A << /ca 0.5 /CA 0.4 >> /OA << /OP true /op true /OPM 1 /ca 0.5 /CA 0.5 >> /NO << /BM /Normal /ca 1 /CA 1 >> \
         /BP << /UseBlackPtComp /ON >> /TKF << /TK false >> /AIS << /AIS true >> >>",
        mask("/Luminosity"),
        mask("/Alpha")
    );
    let patterns = "/Pattern << /P2 << /PatternType 2 /Shading 28 0 R >> /P3 << /PatternType 2 /Shading 29 0 R >> /PB << /PatternType 2 /Shading 30 0 R >> /P1 << /PatternType 2 /Shading 31 0 R >> /T 19 0 R /TB 20 0 R /TO 21 0 R /TI 22 0 R /TU 23 0 R /TS 24 0 R >>";
    let shadings = "/Shading << /S2 28 0 R /S3 29 0 R /SB 30 0 R /S1 31 0 R >>";
    let images = "/I1 5 0 R /I2 6 0 R /I3 7 0 R /I4 8 0 R /I5 9 0 R /I6 10 0 R /I7 11 0 R /I8 32 0 R /I9 33 0 R /Broken 13 0 R /None 99 0 R";
    let fonts = "/Font << /T3 25 0 R /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /Encoding /WinAnsiEncoding /FontDescriptor 35 0 R >> >>";
    let resources = format!(
        "{spaces} {states} {shadings} {patterns} {fonts} /XObject << {images} /F 14 0 R /F2 15 0 R /G 16 0 R /GK 17 0 R /GS 18 0 R /GR 42 0 R /GC 43 0 R /Page 44 0 R >>"
    );
    let mut pdf = Pdf::new(
        &media,
        if frame.group.is_some() {
            "/Page Do"
        } else {
            content
        },
    );
    pdf.page.push_str(frame.page);
    pdf.resources = resources.clone();
    let inner = format!("{spaces} {states} /XObject << {images} >>");
    let form = |keys: &str, data: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 {}] {keys} /Resources << {inner} {shadings} {patterns} >>",
                h / 6
            ),
            data.as_bytes(),
        )
    };
    let cell = |keys: &str, data: &str| {
        stream(
            &format!("/Type /Pattern /PatternType 1 {keys} /Resources << {inner} {shadings} >>"),
            data.as_bytes(),
        )
    };
    let image =
        |keys: &str, data: &[u8]| stream(&format!("/Type /XObject /Subtype /Image {keys}"), data);
    let glyph = |data: &str| stream("", data.as_bytes());
    let tall = h as f64 * 0.9;
    pdf.objects = vec![
        // 5 to 11: images.
        image("/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", &[0, 90, 180, 250]),
        image(&format!("/Width 1 /Height 1 /ColorSpace {gray} /BitsPerComponent 8"), &[90]),
        image("/Width 8 /Height 2 /ImageMask true /BitsPerComponent 1", &[0xA5, 0x5A]),
        image("/Width 2 /Height 1 /ColorSpace [/Indexed /DeviceCMYK 3 <00000000 00FF0000 FF000000 0000FF00>] /BitsPerComponent 8", &[1, 2]),
        image(&format!("/Width 1 /Height 2 /ColorSpace {gold} /BitsPerComponent 8 /Intent /Saturation"), &[200, 90]),
        image("/Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 34 0 R", &[0, 90, 180, 250, 20, 30, 99, 98, 97, 10, 200, 100]),
        image("/Width 2 /Height 2 /ColorSpace /DeviceCMYK /BitsPerComponent 8 /Mask 7 0 R", &[0, 90, 180, 250, 20, 30, 99, 98, 97, 10, 200, 100, 0, 0, 90, 9]),
        // 12: the mask.
        stream(&format!("/Type /XObject /Subtype /Form /BBox [{media}] /Group << /S /Transparency /CS /DeviceGray >>"), format!("0.4 g 0 0 {w} {h} re f 0.9 g 0 {} {w} {} re f", h / 3, h / 4).as_bytes()),
        // 13: a broken image.
        image("/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode", b"\xff\xd8\xff\xd9"),
        // 14 to 18: forms.
        form("", "/S2 cs 0.7 scn 0 0 10 5 re f q 1 J 3 w 14 3 m 34 3 l S Q 0.2 g 20 8 8 4 re f"),
        form("", "/O gs 0.5 g 0 0 6 6 re f q 9 0 0 9 8 0 cm /I2 Do Q /S cs 0.4 scn 20 0 9 6 re f"),
        form("/Group << /S /Transparency >>", "/O gs 0 0 0 1 K 2 w 0 2 m 38 2 l S /C gs 0 1 0 0 k 4 4 9 6 re f /N gs 20 4 9 6 re f"),
        form("/Group << /S /Transparency /K true >>", "0.3 0 0 0 k 0 0 9 9 re f /A gs 5 5 9 9 re f q /M gs 20 2 9 9 re f Q 30 1 5 5 re f"),
        form("/Group << /S /Transparency /I true >>", "/M gs 0 0 9 9 re f /MU gs 12 1 9 9 re f q 9 0 0 9 26 2 cm /I2 Do Q 4 12 9 3 re f"),
        // 19 to 24: tilings: small, tall, overprinted, with an image, uncoloured, with a clip and `sh`.
        cell("/PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 6 /YStep 6", "0 0.4 0.4 0 k 0 0 3 3 re f /S cs 0.6 scn 3 3 2 2 re f"),
        cell(&format!("/PaintType 1 /TilingType 1 /BBox [0 0 {w} {tall}] /XStep {} /YStep {h}", w + 3), &format!("0 0.4 0.4 0 k 0 0 m {w} {tall} l {w} 0 l h f 0.5 G 3 w 0 {tall} m {w} 9 l S")),
        cell("/PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 11 /YStep 10", "/O gs 0 0.4 0 0 k 0 0 6 3 re f 0.8 0 0 0 k 2 2 3 7 re f"),
        cell("/PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 /Matrix [1 0.2 -0.1 1 0 0]", "q 6 0 0 6 1 1 cm /I2 Do Q q 2 0 0 2 7 7 cm /Broken Do Q"),
        cell("/PaintType 2 /TilingType 1 /BBox [0 0 5 5] /XStep 6 /YStep 7", "0 0 3 3 re f 1 w 0 4 m 5 4 l S"),
        cell("/PaintType 1 /TilingType 1 /BBox [0 0 30 40] /XStep 33 /YStep 44", "q 0 0 m 30 40 l 30 0 l h W n /S2 sh Q /A gs 1 0 0 0 k 2 20 9 15 re f"),
        // 25: the Type 3 font.
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 {w} {h}] /FontMatrix [1 0 0 1 0 0] /FirstChar 97 /LastChar 102 \
             /Widths [14 14 14 14 30 30] /Encoding << /Type /Encoding /Differences [97 /a /b /c /d /e /f] >> \
             /CharProcs << /a 36 0 R /b 37 0 R /c 38 0 R /d 39 0 R /e 40 0 R /f 41 0 R >> /Resources << {inner} >> >>"
        )
        .into_bytes(),
        // 26, 27: functions.
        stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{ dup 0.3 mul exch 0.8 mul 0 }"),
        stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]", b"{ 2 copy mul }"),
        // 28 to 31: shadings.
        axial("").into_bytes(),
        radial.into_bytes(),
        bbox.into_bytes(),
        kind1.into_bytes(),
        // 32, 33: images: 16 bits, a colour key.
        image("/Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 16", &[10, 20, 200, 7]),
        image("/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Mask [80 100]", &[0, 90, 180, 250]),
        // 34: the soft mask of 10.
        image("/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", &[255, 128, 200, 60]),
        // 35: the descriptor.
        b"<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 45 0 R >>".to_vec(),
        // 36 to 41: the glyphs.
        glyph("14 0 0 0 12 12 d1 0 0 6 9 re f 7 2 4 4 re f"),
        glyph("14 0 d0 /S2 cs 0.6 scn 0 0 6 6 re f 2 w 1 9 m 11 9 l S"),
        glyph("14 0 d0 q 0.5 0 0 0 k 1 1 8 3 re f Q /A gs 2 2 8 8 re f"),
        glyph("14 0 0 0 12 12 d1 0 0 m 12 12 l 12 0 l h f 2 w 0 11 m 11 0 l S"),
        glyph(&format!("30 0 0 0 66 {tall} d1 5 w q 5.80 {t} m 0.98 40.79 l 38.37 12.25 l h W n 50.37 9.66 m 26.19 {t} l 49.23 11.28 l h 38.13 8.37 21.46 39.52 re 67.61 78.99 m 20.27 11.58 l 6.83 7.83 l h S Q q 40 0 0 {} 5 9 cm BI /W 1 /H 1 /IM true /D [0 1] /F /AHx ID 00> EI Q", tall * 0.6, t = tall * 0.97)),
        glyph(&format!("30 0 0 3 66 {t} d1 2.5 3 m 7 3 l 27 {t} l 22.4 {t} l h 11.3 3 m 14 3 l 19 {t} l 17.6 {t} l h f 25.3 3 m 28.9 3 l 3.1 {t} l 1 {t} l h f", t = tall * 0.6)),
        // 42, 43: group forms of RGB and of the Lab-based kind.
        form("/Group << /S /Transparency /I true /CS /DeviceRGB >>", "1 0 0 rg 0 0 30 9 re f /MU gs 0 0.4 0.9 rg 5 5 30 9 re f q 9 0 0 9 26 2 cm /I6 Do Q"),
        form("/Group << /S /Transparency /CS /DeviceCMYK >>", "/A gs 1 0 0 0 k 0 0 30 9 re f /O gs 0 0.4 0.9 0 k 5 5 30 9 re f q 9 0 0 9 26 2 cm /I1 Do Q"),
        // 44: the page's content in a group.
        stream(&format!("/Type /XObject /Subtype /Form /BBox [{media}] {} /Resources << {} >>", frame.group.unwrap_or(""), resources.replace("/Page 44 0 R", "")), content.as_bytes()),
        // 45: the font program.
        stream(&format!("/Length1 {}", font.len()), font),
    ];
    pdf
}

fn options_of(mode: u64, ppi: u32) -> (&'static str, Options) {
    let mut o = Options::new(ppi);
    let name = match mode {
        0 | 1 => "plain",
        2 => {
            o.gs_mode = true;
            "gs"
        }
        3 => {
            o.color_gs = o.color_gs.with(ColorKind::Gray);
            "gray"
        }
        4 => {
            o.process = Process::Rgb;
            o.profiles = ifpdf_render::Profiles::new(
                Arc::from(GREY),
                Arc::from(SRGB),
                Arc::from(ISOCOATED),
                Arc::from(SRGB),
            );
            o.alpha = true;
            "rgb"
        }
        _ => {
            o.bits = Bits::Sixteen;
            "sixteen"
        }
    };
    (name, o)
}

/// Notes a window gives and the page does not, which are no fault: the place of the first gray event
/// is told of the colours that a render converts (`docs/guide/omitted.md`).
const PASSED: [&str; 1] = ["from the first gray event of the page"];

/// `text` without its counts: every number but that of an object.
fn uncounted(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let number = c.is_ascii_digit() || c == '.';
        let object = out.trim_end_matches(|c: char| c.is_ascii_digit());
        if !number || object.ends_with("num: ") || object.ends_with("object ") {
            out.push(c);
        } else if !out.ends_with('#') {
            out.push('#');
        }
    }
    ["object", "stroke", "point", "image"]
        .iter()
        .fold(out, |text, noun| text.replace(&format!("{noun}s"), noun))
}

/// The notes of a render without their counts, the parts of a merged text one by one.
fn notes(r: &Rendered) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for w in &r.warnings {
        // `by the standard (ISO 32000-2: a; b): 3 strokes`.
        let merged = (w.text.strip_prefix("by the standard (ISO 32000-2: "))
            .and_then(|text| text.rsplit_once("): "));
        let parts = merged.map_or(vec![w.text.as_str()], |(items, _)| {
            items.split("; ").collect()
        });
        for part in parts {
            out.insert(uncounted(&format!("{} {:?} {part}", w.code, w.object)));
        }
    }
    out.extend(r.repairs.iter().map(|w| uncounted(&format!("{w:?}"))));
    out.extend(r.skipped.iter().map(|w| uncounted(&format!("{w:?}"))));
    out.extend((r.omitted.list.iter()).map(|w| {
        uncounted(&format!(
            "{:?} {:?} {} {}",
            w.kind, w.object, w.reason, w.text
        ))
    }));
    out
}

fn level(s: &Samples, k: usize) -> u16 {
    match s {
        Samples::U8(v) => u16::from(v[k]),
        Samples::U16(v) => v[k],
    }
}

/// The first sample of `got` other than that of `whole` at `window`, and how many differ.
fn differs(got: &Plates, whole: &Plates, window: &Window) -> Option<String> {
    assert_eq!(got.planes.len(), whole.planes.len());
    let (mut first, mut n) = (None, 0);
    for (a, b) in got.planes.iter().zip(&whole.planes) {
        for y in 0..window.height {
            for x in 0..window.width {
                let (px, py) = (x as i32 + window.x, y as i32 + window.y);
                let at = (py as u32 * whole.width + px as u32) as usize;
                let g = level(&a.samples, (y * got.width + x) as usize);
                let w = level(&b.samples, at);
                if g != w {
                    n += 1;
                    let name = String::from_utf8_lossy(a.name.as_bytes());
                    first.get_or_insert_with(|| format!("{name} ({px}, {py}) {g} for {w}"));
                }
            }
        }
    }
    first.map(|f| format!("{f}, {n} samples"))
}

#[derive(Clone, Debug)]
struct Case {
    tokens: Vec<String>,
    shape: Shape,
    frame: Frame,
    mode: u64,
    windows: [Window; 2],
}

/// The page of `seed`; `tall`: a shape in place of its own.
fn case(seed: u64, tall: Option<Shape>) -> Case {
    let mut r = Rng::of(seed);
    let shape = SHAPES[r.below(2) as usize];
    let shape = tall.unwrap_or(shape);
    let tokens = tokens(&mut r, shape);
    let frame = Frame {
        page: [
            "",
            "",
            " /Group << /S /Transparency /CS /DeviceCMYK >>",
            " /Group << /S /Transparency /I true /CS /DeviceRGB >>",
        ][r.below(4) as usize],
        group: [
            None,
            None,
            Some("/Group << /S /Transparency >>"),
            Some("/Group << /S /Transparency /I true /CS /DeviceRGB >>"),
            Some("/Group << /S /Transparency /K true >>"),
        ][r.below(5) as usize],
    };
    let mode = r.below(6);
    let (w, h) = (
        (shape.w * u64::from(shape.ppi)).div_ceil(72),
        (shape.h * u64::from(shape.ppi)).div_ceil(72),
    );
    let mut window = || {
        let (a, b) = match r.below(4) {
            0 => (w, 8 + r.below(h / 3)),
            1 => (10 + r.below(w / 2), 10 + r.below(h - 10)),
            _ => (10 + r.below(w / 2), 8 + r.below(h / 4)),
        };
        Window {
            x: r.below(w - a + 1) as i32,
            y: r.below(h - b + 1) as i32,
            width: a as u32,
            height: b as u32,
        }
    };
    Case {
        tokens,
        shape,
        frame,
        mode,
        windows: [window(), window()],
    }
}

/// What is wrong with the case, by a short kind; `None`: nothing.
fn wrong(case: &Case, font: &[u8]) -> Option<String> {
    let pdf = pdf_of(&case.tokens.join("\n"), case.shape, case.frame, font);
    let doc = Arc::new(open(&pdf.bytes()));
    let page = doc.page(1).expect("page 1").expect("page");
    let (_, options) = options_of(case.mode, case.shape.ppi);
    let whole = ifpdf_render::render(&doc, &page, &options);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    for window in &case.windows {
        let mut windowed = options.clone();
        windowed.window = Some(*window);
        let fresh = ifpdf_render::render(&doc, &page, &windowed);
        windowed.kept = Some(kept.clone());
        let served = ifpdf_render::render(&doc, &page, &windowed);
        let (whole, fresh, served) = match (&whole, &fresh, &served) {
            (Ok(whole), Ok(fresh), Ok(served)) => (whole, fresh, served),
            // A refusal of what the window leaves out does not arise there.
            (Err(_), Ok(_), Ok(_)) | (Err(_), Err(_), Err(_)) => continue,
            _ => {
                return Some(format!(
                    "refusal: page {:?}, fresh {:?}, served {:?}",
                    whole.as_ref().err(),
                    fresh.as_ref().err(),
                    served.as_ref().err()
                ));
            }
        };
        if let Some(d) = differs(&fresh.plates, &whole.plates, window) {
            return Some(format!("pixels: {window:?}: {d}"));
        }
        if let Some(d) = differs(&served.plates, &whole.plates, window) {
            return Some(format!("served pixels: {window:?}: {d}"));
        }
        let (page, fresh, served) = (notes(whole), notes(fresh), notes(served));
        let own = |note: &&String| !PASSED.iter().any(|passed| note.contains(passed));
        if let Some(note) = fresh.difference(&page).find(own) {
            return Some(format!("a note of the window alone: {window:?}: {note}"));
        }
        if fresh != served {
            let notes: Vec<_> = fresh.symmetric_difference(&served).collect();
            return Some(format!("served notes: {window:?}: {notes:?}"));
        }
    }
    None
}

fn guarded(case: &Case, font: &[u8]) -> Option<String> {
    let run = std::panic::AssertUnwindSafe(|| wrong(case, font));
    std::panic::catch_unwind(run).unwrap_or_else(|_| Some("panic".into()))
}

/// The kind of a finding: its text up to the first colon.
fn kind(text: &str) -> &str {
    text.split(':').next().unwrap_or("")
}

/// The case with every token, group and mode dropped that its fault does without.
fn shrunk(mut case: Case, text: &str, font: &[u8]) -> (Case, String) {
    let mut text = text.to_string();
    loop {
        let n = case.tokens.len();
        let mut k = 0;
        while k < case.tokens.len() {
            let mut less = case.clone();
            less.tokens.remove(k);
            match guarded(&less, font) {
                Some(t) if kind(&t) == kind(&text) => (case, text) = (less, t),
                _ => k += 1,
            }
        }
        if case.tokens.len() == n {
            break;
        }
    }
    for frame in [
        Frame {
            page: "",
            group: None,
        },
        Frame {
            page: "",
            ..case.frame
        },
        Frame {
            group: None,
            ..case.frame
        },
    ] {
        let less = Case {
            frame,
            ..case.clone()
        };
        if let Some(t) = guarded(&less, font)
            && kind(&t) == kind(&text)
        {
            (case, text) = (less, t);
            break;
        }
    }
    let less = Case {
        mode: 0,
        ..case.clone()
    };
    if let Some(t) = guarded(&less, font)
        && kind(&t) == kind(&text)
    {
        (case, text) = (less, t);
    }
    (case, text)
}

/// The pages of the seeds `seeds`, those of an RGB device up to the seed `rgb` alone; at most three
/// that go wrong are shrunk and printed.
fn check(seeds: std::ops::Range<u64>, rgb: u64, tall: Option<Shape>) {
    let font = font();
    let found = std::sync::Mutex::new(Vec::new());
    let next = std::sync::atomic::AtomicU64::new(seeds.start);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if seed >= seeds.end {
                        break;
                    }
                    let case = case(seed, tall);
                    if case.mode == 4 && seed > rgb {
                        continue;
                    }
                    if let Some(text) = guarded(&case, &font) {
                        found.lock().expect("the findings").push((seed, text));
                    }
                }
            });
        }
    });
    let mut found = found.into_inner().expect("the findings");
    found.sort();
    let shown: Vec<String> = (found.iter().take(3))
        .map(|(seed, text)| {
            let (less, last) = shrunk(case(*seed, tall), text, &font);
            format!(
                "seed {seed}, {}, {:?}, {:?}, {:?}\n{last}\n{}\n",
                options_of(less.mode, 72).0,
                less.shape,
                less.frame,
                less.windows,
                less.tokens.join("\n")
            )
        })
        .collect();
    std::panic::set_hook(hook);
    assert!(
        found.is_empty(),
        "{} of the seeds {seeds:?} go wrong\n{}",
        found.len(),
        shown.join("\n")
    );
}

/// The two shapes a seed picks from, then the tall one.
#[test]
fn random_windows() {
    check(1..3501, 120, None);
    check(1..2001, 0, Some(TALL));
}

/// The long run of the file's head.
#[test]
#[ignore = "400,000 pages: a release build, about 5 minutes"]
fn random_windows_long() {
    check(1..200_001, 120, None);
    check(1..200_001, 0, Some(TALL));
}
