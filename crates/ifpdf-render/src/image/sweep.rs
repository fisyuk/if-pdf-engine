//! A page whose image rows go by raw values, by shared tables and by runs equals the same page
//! drawn span by span ([`BY_SPAN`]) on one thread: the result, its counts and its content. One
//! fixed-seed sweep of small pages, and the refusals by hand. So do the blocks of a turned image's
//! rows, in a sweep of its own.

use std::fmt::Write as _;
use std::sync::Arc;

use ifpdf_model::Document;

use crate::device::BY_SPAN;
use crate::{Bits, Options, Process, Spent, Window};

/// The page, pt; 72 ppi.
const PAGE: (u32, u32) = (120, 90);

/// A fixed-seed xorshift64* stream.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize) % n
    }

    fn of<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())]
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

/// A file of one page: the image is object 5, the soft mask's group object 6.
fn file(content: &str, group: &str, image: Vec<u8>) -> Arc<Document> {
    file_of(content, group, image, true)
}

/// [`file`], or without its graphics states, which bring in the compositor.
fn file_of(content: &str, group: &str, image: Vec<u8>, states: bool) -> Arc<Document> {
    let (w, h) = PAGE;
    let mask = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 {w} {h}] \
             /Group << /S /Transparency /CS /DeviceGray >>"
        ),
        format!("0.4 g 0 0 {w} {h} re f 1 g 15 20 50 40 re f").as_bytes(),
    );
    let states = match states {
        true => {
            "/ExtGState << /A << /ca 0.5 >> /R << /RI /Perceptual /UseBlackPtComp /ON >> \
             /O << /OP true /op true /SMask << /S /Luminosity /G 6 0 R >> >> >>"
        }
        false => "",
    };
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents 4 0 R {group} \
         /Resources << /XObject << /Im 5 0 R >> {states} \
         /Pattern << /P << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
         /Coords [0 0 {w} {h}] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] \
         /C0 [1 0 0 0] /C1 [0 0 1 0.5] /N 1 >> >> >> >> >> >>"
    );
    let all = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page.into_bytes(),
        stream("", content.as_bytes()),
        image,
        mask,
        stream(
            "/N 1 /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ dup 1 ge { 0 div } if 0.3 0 0.1 }",
        ),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in all.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let (xref, count) = (pdf.len(), all.len() + 1);
    pdf.extend_from_slice(format!("xref\n0 {count}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    Arc::new(Document::open(pdf.into(), &ifpdf_model::Limits::default()).unwrap())
}

/// The counts that rise at each conversion, which fall with the conversions (D1), taken out:
/// `function_ops`, `group_cie`, `bpc_key` and `bpc_iso`.
fn conversions(spent: &mut Spent) -> [u64; 4] {
    let mut kind = |name: &str| {
        let kind = crate::ColorKind::from_name(name).unwrap();
        std::mem::take(&mut spent.color_gs_differs[kind.index()])
    };
    let [cie, key, iso] = ["group_cie", "bpc", "bpc_iso"].map(&mut kind);
    [std::mem::take(&mut spent.color.function_ops), cie, key, iso]
}

/// The `Debug` text of all a measured render gives, its peak memory and the counts by conversion
/// set aside, in the warnings that print one too; those counts.
fn measured(doc: &Document, options: &Options, by_span: bool) -> (String, [u64; 4]) {
    let page = doc.page(1).unwrap().unwrap();
    BY_SPAN.set(by_span);
    let (mut result, mut spent, content) = crate::render_measured(doc, &page, options);
    BY_SPAN.set(false);
    if let Ok(rendered) = &mut result {
        rendered.spent.memory = 0;
        rendered.spent.color.memory = 0;
        conversions(&mut rendered.spent);
        for warning in &mut rendered.warnings {
            let texts = [
                crate::GROUP_CIE_BY_STANDARD,
                crate::BPC_KEY_BY_STANDARD,
                crate::BPC_ISO_BY_STANDARD,
            ];
            if let Some(text) = texts.iter().find(|text| warning.text.starts_with(**text)) {
                warning.text.truncate(text.len());
            }
        }
    }
    spent.memory = 0;
    spent.color.memory = 0;
    let counts = conversions(&mut spent);
    (format!("{:?}", (result, spent, content)), counts)
}

/// The page over `options` equals the page by spans on one thread: its text, and whether a colour
/// kind counts fewer events than by spans.
fn check(name: &str, doc: &Document, options: &Options) -> (String, bool) {
    let mut one = options.clone();
    one.threads = 1;
    let (want, most) = measured(doc, &one, true);
    let (got, counts) = measured(doc, options, false);
    if got != want {
        let at = (got.bytes().zip(want.bytes())).position(|(a, b)| a != b);
        let at = at.unwrap_or(0).saturating_sub(120);
        let part = |text: &str| text.chars().skip(at).take(400).collect::<String>();
        panic!("{name}:\n{}\nfor\n{}", part(&got), part(&want));
    }
    for (n, most) in counts.iter().zip(most) {
        assert!(
            *n <= most && (*n == 0) == (most == 0),
            "{name}: {counts:?} for {most:?}"
        );
    }
    (want, counts[1..] != most[1..])
}

/// What the pages of a sweep draw.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Draws {
    Image,
    Mask,
    /// An image turned by 8 or 30 degrees under the compositor, on threads.
    Turned,
}

/// One page of the sweep.
struct Case {
    name: String,
    doc: Arc<Document>,
    options: Options,
}

/// The samples of an image of `width` × `height`, `comps` components of `bits` bits: one value,
/// long runs or noise, the bits past the width set.
fn samples(rng: &mut Rng, (width, height): (usize, usize), comps: usize, bits: usize) -> Vec<u8> {
    let kind = rng.below(4);
    let top = (1usize << bits.min(8)) - 1;
    let flat = rng.below(top + 1);
    let few = [flat, rng.below(top + 1), rng.below(top + 1)];
    let stride = (width * comps * bits).div_ceil(8);
    let mut data = Vec::new();
    for _ in 0..height {
        let mut row = vec![0xffu8; stride];
        let mut value = few[0];
        for x in 0..width * comps {
            value = match kind {
                0 => flat,
                1 if rng.below(12) > 0 => value,
                1 | 2 => few[rng.below(3)],
                _ => rng.below(top + 1),
            };
            match bits {
                16 => {
                    row[2 * x] = value as u8;
                    row[2 * x + 1] = rng.below(3) as u8;
                }
                8 => row[x] = value as u8,
                _ => {
                    let shift = 8 - bits - x * bits % 8;
                    row[x * bits / 8] &= !((top << shift) as u8);
                    row[x * bits / 8] |= (value << shift) as u8;
                }
            }
        }
        data.extend_from_slice(&row);
    }
    data
}

fn case(rng: &mut Rng, draws: Draws) -> Case {
    let mask = draws == Draws::Mask;
    let mut name = String::new();
    // The colour, and with it the depth.
    let color = if mask {
        9
    } else {
        rng.of(&[0, 0, 1, 1, 2, 3, 3, 4, 5])
    };
    let bits = match color {
        4 => 8,
        5 => 16,
        9 => 1,
        _ => rng.of(&[1usize, 1, 2, 4, 8, 8]),
    };
    let comps = if color == 4 { 3 } else { 1 };
    let size = (
        rng.of(&[1usize, 7, 8, 9, 130]),
        rng.of(&[1usize, 3, 17, 40]),
    );
    let inverted = rng.below(2) == 1;
    // Indexed: some value's index is rounded apart by the standard and by gs.
    let most = [0.0, 1.6, 1.8, 0.0, 2.4, 0.0, 0.0, 0.0, 2.55][bits % 9];
    let decode = |most: f64, comps: usize| match inverted {
        true => format!("/Decode [{}]", format!("{most} 0 ").repeat(comps)),
        false if most != 1.0 => format!("/Decode [0 {most}]"),
        false => String::new(),
    };
    let space = match color {
        1 => format!(
            "/ColorSpace [/Indexed /DeviceCMYK 2 <10204000FF0080101000FF40>] {}",
            decode(most, 1)
        ),
        3 => format!(
            "/ColorSpace [/Indexed [/Separation /Spot /DeviceCMYK 7 0 R] 2 <20FF90>] {}",
            decode(most, 1)
        ),
        2 => {
            let lo = rng.below(1 << bits);
            let hi = (lo + (1 << bits) / 3).min((1 << bits) - 1);
            format!(
                "/ColorSpace /DeviceGray /Mask [{lo} {hi}] {}",
                decode(1.0, 1)
            )
        }
        4 => format!("/ColorSpace /DeviceRGB {}", decode(1.0, 3)),
        9 => format!("/ImageMask true {}", decode(1.0, 1)),
        _ => format!("/ColorSpace /DeviceGray {}", decode(1.0, 1)),
    };
    let data = samples(rng, size, comps, bits);
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {} /Height {} /BitsPerComponent {bits} {space}",
            size.0, size.1
        ),
        &data,
    );
    // The matrix: the image over the page, or partly outside it.
    let (sx, sy) = rng.of(&[(1.0, 1.0), (0.31, 0.37), (3.3, 2.7), (1.0, 3.0), (0.6, 1.0)]);
    let (w, h) = (size.0 as f64 * sx, size.1 as f64 * sy);
    let at = |rng: &mut Rng| {
        (
            rng.below(400) as f64 / 10.0 - 6.0,
            rng.below(400) as f64 / 10.0 - 4.0,
        )
    };
    let (x, y) = at(rng);
    let turn = match draws {
        Draws::Turned => rng.of(&[8, 30]),
        _ => rng.below(6),
    };
    let matrix = match turn {
        8 | 30 => {
            let (sin, cos) = (turn as f64).to_radians().sin_cos();
            [w * cos, w * sin, -h * sin, h * cos, x + h * sin, y]
        }
        0 => [w, 0.0, 0.0, h, x, y],
        1 => [-w, 0.0, 0.0, h, x + w, y],
        2 => [w, 0.0, 0.0, -h, x, y + h],
        3 => [-w, 0.0, 0.0, -h, x + w, y + h],
        4 => [0.0, w, -h, 0.0, x + h, y],
        _ => [0.0, -w, h, 0.0, x, y + w],
    };
    let clip = rng.of(&["", "12 9 60.5 47 re W n", "2 5 m 100 20 l 55 85 l h W n"]);
    let paint = match mask {
        true => rng.of(&["0.1 0.6 0.9 0 k", "/Pattern cs /P scn"]),
        false => "",
    };
    let target = match draws {
        Draws::Turned => rng.of(&["alpha", "op", "cal"]),
        _ => rng.of(&["gray", "rgb", "cmyk", "alpha", "op", "cal", "screen"]),
    };
    let state = match target {
        "alpha" | "cal" => "/A gs",
        "op" => "/O gs",
        // Each conversion counts as `bpc_key` and `bpc_iso`, which D1 lets fall.
        "gray" | "rgb" if matches!(color, 1 | 3) && inverted => "/R gs",
        _ => "",
    };
    let content = format!(
        "0.2 0.7 0.1 0 k 0 0 70 50 re f q {clip} {state} {paint} {:.3} {:.3} {:.3} {:.3} {:.3} \
         {:.3} cm /Im Do Q",
        matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5]
    );
    let group = match target {
        "cal" => {
            "/Group << /S /Transparency /CS [/CalRGB << /WhitePoint [0.9505 1 1.089] \
             /Gamma [1.8 1.8 1.8] >>] >>"
        }
        _ => "",
    };
    let threaded = draws == Draws::Turned || rng.below(2) == 1;
    let window = rng.below(2) == 1 && target != "screen";
    let mut options = Options::new(72);
    options.process = match target {
        "gray" => Process::Gray,
        "rgb" => Process::Rgb,
        _ => Process::Cmyk,
    };
    options.profiles = output_of(target, &options);
    options.bits = match target {
        "alpha" | "screen" => Bits::Sixteen,
        _ => Bits::Eight,
    };
    options.screen = target == "screen";
    options.threads = 1;
    if threaded {
        options.threads = 4;
        options.band_rows = 7;
    }
    options.window = window.then_some(Window {
        x: 13,
        y: 21,
        width: 61,
        height: 48,
    });
    let _ = write!(
        name,
        "{target} color {color} bits {bits} {size:?} turn {turn} scale {sx} {sy} threads \
         {threaded} window {window} inverted {inverted}: {content}"
    );
    Case {
        name,
        doc: file(&content, group, image),
        options,
    }
}

/// The profiles of `options` with the output profile of the device `target`.
fn output_of(target: &str, options: &Options) -> crate::Profiles {
    let bytes = options.profiles.bytes();
    let output = match target {
        "gray" => bytes.gray,
        "rgb" => bytes.rgb,
        _ => bytes.output,
    };
    let [gray, rgb, cmyk, output] = [bytes.gray, bytes.rgb, bytes.cmyk, output].map(Arc::from);
    crate::Profiles::new(gray, rgb, cmyk, output)
}

/// 400 pages.
#[test]
fn pages_by_raw_values_equal_the_spans() {
    let mut rng = Rng(0x5138_3000_0000_0001);
    let (mut drawn, mut fewer) = (0, 0);
    for n in 0..400 {
        let case = case(&mut rng, Draws::Image);
        let (text, falls) = check(
            &format!("page {n}, {}", case.name),
            &case.doc,
            &case.options,
        );
        assert!(
            text.starts_with("(Ok("),
            "page {n}, {}: {text:.300}",
            case.name
        );
        drawn += u32::from(!text.contains(" work: 0"));
        fewer += u32::from(falls);
    }
    assert!(drawn > 300, "{drawn} pages draw");
    assert!(
        fewer > 0,
        "no page counts fewer colour events by raw values"
    );
}

/// 60 pages of image masks.
#[test]
fn image_masks_by_runs_equal_the_spans() {
    let mut rng = Rng(0x5138_3000_0000_0002);
    for n in 0..60 {
        let case = case(&mut rng, Draws::Mask);
        let (text, _) = check(
            &format!("mask {n}, {}", case.name),
            &case.doc,
            &case.options,
        );
        assert!(
            text.starts_with("(Ok("),
            "mask {n}, {}: {text:.300}",
            case.name
        );
    }
}

/// 60 pages of a turned image, its rows in blocks.
#[test]
fn turned_blocks_equal_the_spans() {
    let mut rng = Rng(0x5139_1000_0000_0001);
    let mut blocks = 0;
    for n in 0..60 {
        let case = case(&mut rng, Draws::Turned);
        let name = format!("turned {n}, {}", case.name);
        super::skew::BLOCKS.set(0);
        let (text, _) = check(&name, &case.doc, &case.options);
        assert!(text.starts_with("(Ok("), "{name}: {text:.300}");
        blocks += u32::from(super::skew::BLOCKS.get() > 0);
    }
    assert!(blocks > 20, "{blocks} pages with a block");
}

/// D5: a page turned by 90 of more image rows than a block holds, the tint function failing in row
/// 70, in the middle of the second block, or nowhere. The same turned by 30, 600 rows in blocks of
/// 512, every sample of row 550 failing (the row paints three).
#[test]
fn blocks_of_turned_rows_equal_the_spans() {
    let quarter: &[&str] = &["0 80 -100 0 110 5", "0 -80 100 0 5 90"];
    let skew: &[&str] = &["38.971 22.5 -22.5 38.971 40 10"];
    for (height, fault, matrices) in [
        (90, None, quarter),
        (90, Some(70 * 40 + 17..70 * 40 + 18), quarter),
        (600, None, skew),
        (600, Some(550 * 40..551 * 40), skew),
    ] {
        let data: Vec<u8> = (0..height * 40u32)
            .map(|i| match &fault {
                Some(fault) if fault.contains(&i) => 255,
                _ => (i / 40 % 5 * 40 + i % 40 / 9) as u8,
            })
            .collect();
        let image = stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 40 /Height {height} /BitsPerComponent 8 \
                 /ColorSpace [/Separation /S /DeviceCMYK 7 0 R]"
            ),
            &data,
        );
        for matrix in matrices {
            let doc = file(&format!("/A gs {matrix} cm /Im Do"), "", image.clone());
            for band_rows in [100, 7] {
                let mut options = Options::new(72);
                options.threads = 1;
                options.band_rows = band_rows;
                // An additive device takes the colour from the tint function.
                options.process = crate::Process::Gray;
                options.profiles = output_of("gray", &options);
                let name = format!("fault {fault:?}, {matrix}, bands {band_rows}");
                let (text, _) = check(&name, &doc, &options);
                assert!(text.starts_with("(Ok("), "{name}: {text:.300}");
                let failed = text.contains("division by 0");
                assert_eq!(failed, fault.is_some(), "{name}: the fault");
            }
        }
    }
}

/// The limits `work` and `pixels` at half of what the page spends: the refusal is the one by spans.
#[test]
fn refusals_equal_the_spans() {
    let mut rng = Rng(0x5138_3000_0000_0003);
    let data = samples(&mut rng, (100, 80), 1, 8);
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 100 /Height 80 /BitsPerComponent 8 \
         /ColorSpace /DeviceGray",
        &data,
    );
    for matrix in [
        "100 0 0 80 5 5",
        "0 80 -100 0 110 5",
        "60.622 35 -30 51.962 40 5",
    ] {
        for state in ["", "/A gs"] {
            let content = format!("{state} {matrix} cm /Im Do");
            let doc = file(&content, "", image.clone());
            for band_rows in [0, 7] {
                let mut options = Options::new(72);
                options.threads = 1;
                if band_rows > 0 {
                    options.band_rows = band_rows;
                }
                let page = doc.page(1).unwrap().unwrap();
                let (_, spent, _) = crate::render_measured(&doc, &page, &options);
                for limit in ["work", "pixels"] {
                    let mut options = options.clone();
                    match limit {
                        "work" => options.limits.work = spent.work / 2,
                        _ => options.limits.pixels = spent.pixels / 2,
                    }
                    // The counts at the refusal depend on the bands: the errors are compared.
                    let error = |by_span| {
                        BY_SPAN.set(by_span);
                        let (result, ..) = crate::render_measured(&doc, &page, &options);
                        BY_SPAN.set(false);
                        format!("{:?}", result.expect_err(limit))
                    };
                    let name = format!("{limit}, {content}, bands {band_rows}");
                    assert_eq!(error(false), error(true), "{name}");
                }
            }
        }
    }
}

/// The plates of a render by name: a sample a byte, a plane nothing is on left out.
fn plates_of(doc: &Document, options: &Options) -> std::collections::BTreeMap<Vec<u8>, Vec<u8>> {
    let page = doc.page(1).unwrap().unwrap();
    let rendered = crate::render(doc, &page, options).unwrap();
    (rendered.plates.planes.iter())
        .map(|plane| {
            let samples = match &plane.samples {
                crate::Samples::U8(samples) => samples.clone(),
                crate::Samples::U16(samples) => samples.iter().map(|&v| (v >> 8) as u8).collect(),
            };
            (plane.name.as_bytes().to_vec(), samples)
        })
        .filter(|(_, samples)| samples.iter().any(|&v| v > 0))
        .collect()
}

/// Whether the pixel `x` meets step `k` of an axis of `n` steps from `base` over `d` units of
/// 1/256 pixel, counted by hand: the centre of the pixel where a step is a pixel or more, else any
/// point shared.
fn meets((base, d, n): (i64, i64, i64), k: i64, x: i64) -> bool {
    let at = |k: i64| base + (k * d).div_euclid(n);
    let (a, b) = (at(k).min(at(k + 1)), at(k).max(at(k + 1)));
    if d.abs() >= 256 * n {
        return (a..b).contains(&(256 * x + 128));
    }
    match a < b {
        true => a < 256 * x + 256 && b > 256 * x,
        false => a.div_euclid(256) == x,
    }
}

/// Whether the axis covers the pixel `x` from end to end; a step of a pixel or more: every pixel
/// it paints.
fn covered((base, d, n): (i64, i64, i64), x: i64) -> bool {
    let (a, b) = (base.min(base + d), base.max(base + d));
    d.abs() >= 256 * n || a <= 256 * x && 256 * x + 256 <= b
}

/// The pixels `[x0, x1)` that the convex figure `quad` has in the device row `y`, in units of
/// 1/256: from the least to the greatest x of its part in the row, in exact fractions.
fn in_row(quad: &[(i64, i64); 4], y: i64) -> Option<(i64, i64)> {
    let (top, end) = (256 * y, 256 * y + 256);
    let (low, high) = (
        quad.iter().map(|p| p.1).min()?,
        quad.iter().map(|p| p.1).max()?,
    );
    if low.max(top) >= high.min(end) {
        return None;
    }
    let mut found: Vec<(i64, i64)> = (quad.iter())
        .filter(|p| (top..=end).contains(&p.1))
        .map(|p| (p.0, 1))
        .collect();
    for k in 0..4 {
        let (a, b) = (quad[k], quad[(k + 1) % 4]);
        let (a, b) = if a.1 < b.1 { (a, b) } else { (b, a) };
        for line in [top, end] {
            if a.1 < line && line < b.1 {
                let rise = b.1 - a.1;
                found.push((a.0 * rise + (b.0 - a.0) * (line - a.1), rise));
            }
        }
    }
    let first = found
        .iter()
        .map(|&(x, over)| x.div_euclid(256 * over))
        .min()?;
    let last = found
        .iter()
        .map(|&(x, over)| (x + 256 * over - 1).div_euclid(256 * over));
    Some((first, last.max()?))
}

/// The samples that meet each pixel, counted by hand, and how the image covers it: whole, in part
/// or, at a hair of a skewed edge, not said.
struct Met {
    samples: Vec<Vec<(usize, usize)>>,
    whole: Vec<Option<bool>>,
}

/// [`Met`] over the page for an image of `size` samples at `m`, whose corners are whole units.
fn met_by_hand(m: [f64; 6], size: (usize, usize)) -> Met {
    let (columns, rows) = (i64::from(PAGE.0), i64::from(PAGE.1));
    let [a, b, c, d, e, f] = m.map(|v| (v * 256.0) as i64);
    let (w, h) = (size.0 as i64, size.1 as i64);
    // Sample (0, 0) has its corner at the end of the column vector; y goes down.
    let (ox, oy) = (e + c, 256 * rows - f - d);
    let pixels = (0..rows).flat_map(|y| (0..columns).map(move |x| (x, y)));
    if (b, c) == (0, 0) || (a, d) == (0, 0) {
        let (along, across) = match (b, c) {
            (0, 0) => ((ox, a, w), (oy, d, h)),
            _ => ((oy, -b, w), (ox, -c, h)),
        };
        let (mut samples, mut whole) = (Vec::new(), Vec::new());
        for (x, y) in pixels {
            let (u, v) = if b == 0 && c == 0 { (x, y) } else { (y, x) };
            let columns: Vec<_> = (0..w).filter(|&i| meets(along, i, u)).collect();
            let rows = (0..h).filter(|&j| meets(across, j, v));
            let of = |j: i64| columns.iter().map(move |&i| (i as usize, j as usize));
            samples.push(rows.flat_map(of).collect());
            whole.push(Some(covered(along, u) && covered(across, v)));
        }
        return Met { samples, whole };
    }
    let corner = |i: i64, j: i64| (ox + a * i / w - c * j / h, oy - b * i / w + d * j / h);
    let quad = |i: i64, j: i64, n: i64, k: i64| {
        [
            corner(i, j),
            corner(i + n, j),
            corner(i + n, j + k),
            corner(i, j + k),
        ]
    };
    let mut samples = vec![Vec::new(); (columns * rows) as usize];
    for (i, j) in (0..h).flat_map(|j| (0..w).map(move |i| (i, j))) {
        for y in 0..rows {
            let Some((x0, x1)) = in_row(&quad(i, j, 1, 1), y) else {
                continue;
            };
            for x in x0.max(0)..x1.min(columns) {
                samples[(y * columns + x) as usize].push((i as usize, j as usize));
            }
        }
    }
    // How far the points of the pixel lie inside the edges, in units: the least of them.
    let all = quad(0, 0, w, h);
    let depth = |x: i64, y: i64| {
        let points =
            [(0, 0), (256, 0), (256, 256), (0, 256)].map(|(p, q)| (256 * x + p, 256 * y + q));
        let middle = (
            (all[0].0 + all[2].0) as f64 / 2.0,
            (all[0].1 + all[2].1) as f64 / 2.0,
        );
        let mut least = f64::MAX;
        for k in 0..4 {
            let (from, to) = (all[k], all[(k + 1) % 4]);
            let (ex, ey) = ((to.0 - from.0) as f64, (to.1 - from.1) as f64);
            let side = |p: (f64, f64)| {
                (ex * (p.1 - from.1 as f64) - ey * (p.0 - from.0 as f64)) / ex.hypot(ey)
            };
            for p in points {
                least = least.min(side((p.0 as f64, p.1 as f64)) * side(middle).signum());
            }
        }
        least
    };
    let whole = pixels
        .map(|(x, y)| match depth(x, y) {
            depth if depth < 0.0 => Some(false),
            depth if depth > 4.0 => Some(true),
            _ => None,
        })
        .collect();
    Met { samples, whole }
}

/// A draw by the greatest tint equals the reduction written out. Each pixel takes of each plate
/// the greatest value of the samples counted by hand; a sample's value is that of the same image
/// drawn at one pixel a sample, so it is the greatest after the conversion. Where a colour key
/// hides a sample of the pixel, or the image covers it in part, the plate keeps what was there if
/// that is more.
#[test]
fn a_filtered_draw_is_the_greatest_of_its_samples() {
    let seed = 0x5404_0003;
    let mut rng = Rng(seed);
    let (mut windows, mut folded, mut keyed, mut parts) = (0, 0, 0, 0);
    for n in 0..60 {
        // A palette of tints that fall and rise with the index, or the components as they are.
        let palette = n % 10 < 3;
        let (comps, bits) = match n % 10 {
            0..3 => (1, rng.of(&[1usize, 2, 4, 8])),
            3..6 => (1, rng.of(&[1, 1, 2, 4, 8])),
            6 => (1, 16),
            7 => (3, 8),
            _ => (4, rng.of(&[1, 4, 8, 16])),
        };
        let size = (1 + rng.below(40), 1 + rng.below(40));
        let most = (1usize << bits) - 1;
        let space = match (palette, comps) {
            (true, _) => {
                let entries: String = (0..4 << bits)
                    .map(|_| format!("{:02X}", rng.of(&[0, 0, 40, 90, 160, 255])))
                    .collect();
                format!("/ColorSpace [/Indexed /DeviceCMYK {most} <{entries}>]")
            }
            (_, 3) => "/ColorSpace /DeviceRGB".into(),
            (_, 4) => "/ColorSpace /DeviceCMYK".into(),
            _ if rng.below(2) == 1 => "/ColorSpace /DeviceGray".into(),
            _ => "/ColorSpace /DeviceGray /Decode [1 0]".into(),
        };
        let data = samples(&mut rng, size, comps, bits);
        let key: Option<Vec<(usize, usize)>> = (rng.below(3) == 0).then(|| {
            let half = |rng: &mut Rng| {
                if comps == 1 {
                    0
                } else {
                    rng.below(2) * most / 2
                }
            };
            (0..comps)
                .map(|_| half(&mut rng))
                .map(|from| (from, from + most / 2))
                .collect()
        });
        let image = |key: &Option<Vec<(usize, usize)>>| {
            let key = key.iter().flatten();
            let key: Vec<_> = key.map(|(a, b)| format!("{a} {b}")).collect();
            let mask = match key.is_empty() {
                true => String::new(),
                false => format!("/Mask [{}]", key.join(" ")),
            };
            let head = format!(
                "/Type /XObject /Subtype /Image /Width {} /Height {} /BitsPerComponent {bits} \
                 {space} {mask}",
                size.0, size.1
            );
            stream(&head, &data)
        };
        let raw = |(i, j): (usize, usize), c: usize| {
            let row = j * (size.0 * comps * bits).div_ceil(8);
            let first = (i * comps + c) * bits;
            (first..first + bits).fold(0, |v, at| {
                v << 1 | usize::from(data[row + at / 8] >> (7 - at % 8) & 1)
            })
        };
        let hides = |at: (usize, usize)| {
            (key.as_ref()).is_some_and(|key| {
                (key.iter().enumerate()).all(|(c, &(from, to))| (from..=to).contains(&raw(at, c)))
            })
        };
        // Steps under and over a pixel, in 1/32 of it.
        let side = |rng: &mut Rng, n: usize| {
            let step = rng.of(&[0.09, 0.3, 0.7, 1.0, 1.6]);
            ((n as f64 * step * 32.0).ceil() / 32.0).max(1.0 / 32.0)
        };
        let (w, h) = (side(&mut rng, size.0), side(&mut rng, size.1));
        let at = |rng: &mut Rng| rng.of(&[1.0, 0.5, 1.0 / 32.0]) * rng.below(24) as f64;
        let (x, y) = (at(&mut rng), at(&mut rng));
        let turn = rng.below(9);
        let matrix = match turn {
            0 => [w, 0.0, 0.0, h, x, y],
            1 => [-w, 0.0, 0.0, h, x + w, y],
            2 => [w, 0.0, 0.0, -h, x, y + h],
            3 => [-w, 0.0, 0.0, -h, x + w, y + h],
            4 => [0.0, w, -h, 0.0, x + h, y],
            5 => [0.0, -w, h, 0.0, x, y + w],
            // Skewed, the corners of every sample whole units and its least height under 1.4.
            _ => {
                let mut unit = |n: usize, from: usize, below: usize| {
                    (n * (from + rng.below(below))) as f64 / 256.0
                };
                let (a, b) = (unit(size.0, 30, 200), unit(size.0, 1, 90));
                let (c, d) = (unit(size.1, 1, 90), unit(size.1, 30, 200));
                match turn {
                    6 => [a, b, -c, d, x + c, y],
                    7 => [-b, a, d, c, x + b, y],
                    _ => [a, -b, c, d, x, y + b],
                }
            }
        };
        // With the compositor and without.
        let composed = rng.below(2) == 1;
        let page = |content: &str, image: Vec<u8>| file_of(content, "", image, composed);
        let draw = |m: [f64; 6], under: &str, image: Vec<u8>| {
            let m = m.map(|v| v.to_string()).join(" ");
            page(&format!("{under} q {m} cm /Im Do Q"), image)
        };
        let mut plain = Options::new(72);
        plain.image_filter = crate::ImageFilter::Off;
        plain.threads = 1;
        let each = [size.0 as f64, 0.0, 0.0, size.1 as f64, 0.0, 0.0];
        let each = plates_of(&draw(each, "", image(&None)), &plain);
        let under = "0.2 0.7 0.1 0.05 k 0 0 70 50 re f";
        let doc = draw(matrix, under, image(&key));
        let below = plates_of(&page(under, image(&None)), &plain);
        let mut options = plain.clone();
        options.image_filter = crate::ImageFilter::Greatest;
        if rng.below(2) == 1 {
            options.threads = 4;
            options.band_rows = 7;
        }
        let window = rng.below(2) == 1;
        let (left, top, width, height) = match window {
            true => (3, 71, 17, 14),
            false => (0, 0, PAGE.0 as usize, PAGE.1 as usize),
        };
        options.window = window.then_some(Window {
            x: left as i32,
            y: top as i32,
            width: width as u32,
            height: height as u32,
        });
        let label = format!(
            "{n}, seed {seed:#x}: {comps} of {bits} bits {size:?} turn {turn} {matrix:?} {space} \
             key {key:?} window {window} composed {composed}"
        );
        let got = plates_of(&doc, &options);
        let met = met_by_hand(matrix, size);
        let names: std::collections::BTreeSet<_> = each.keys().chain(below.keys()).collect();
        for (row, col) in (0..height).flat_map(|y| (0..width).map(move |x| (y, x))) {
            let at = (top + row) * PAGE.0 as usize + left + col;
            let samples = &met.samples[at];
            let shown: Vec<_> = samples.iter().filter(|&&at| !hides(at)).collect();
            folded += usize::from(samples.len() > 1);
            keyed += usize::from(!shown.is_empty() && shown.len() < samples.len());
            let part = match shown.len() < samples.len() {
                true => Some(true),
                false => met.whole[at].map(|whole| !whole),
            };
            parts += usize::from(part == Some(true) && !shown.is_empty());
            for name in names.iter().copied().chain(got.keys()) {
                // Row j of the image is row 90 − h + j of its own draw.
                let sample = |&&(i, j): &&(usize, usize)| {
                    let at = (PAGE.1 as usize - size.1 + j) * PAGE.0 as usize + i;
                    each.get(name).map_or(0, |plane| plane[at])
                };
                let old = below.get(name).map_or(0, |plane| plane[at]);
                let new = shown.iter().map(sample).max();
                let got = got.get(name).map_or(0, |plane| plane[row * width + col]);
                let kept = new.map_or(old, |new| new.max(old));
                let right = match part {
                    Some(true) => got == kept,
                    Some(false) => got == new.unwrap_or(old),
                    None => got == kept || got == new.unwrap_or(old),
                };
                let name = String::from_utf8_lossy(name);
                assert!(
                    right,
                    "{label}: {name} at {}, {}: {got}, below {old}, painted {new:?}, in part \
                     {part:?}, samples {samples:?}",
                    left + col,
                    top + row,
                );
            }
        }
        windows += usize::from(window);
    }
    assert!(
        windows > 15 && folded > 5000 && keyed > 300 && parts > 1000,
        "{windows} {folded} {keyed} {parts}"
    );
}
