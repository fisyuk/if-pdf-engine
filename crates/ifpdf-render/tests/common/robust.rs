//! Render robustness inputs: random paths and spaces. Shared by `robust.rs` and `device_rgb.rs`.
//!

use super::*;

/// A number in decimal notation, |v| up to 10³⁰ (the lexer does not read an exponent).
pub fn number(rng: &mut Lcg) -> String {
    match rng.below(6) {
        0 => format!("{}", rng.below(200) as i64 - 50),
        1 => format!("{:.3}", rng.unit() * 120.0 - 30.0),
        2 => format!("{:.0}", (rng.unit() - 0.5) * 1e30),
        3 => format!("{:.0}", (rng.unit() - 0.5) * 2e9),
        4 => format!("-{:.9}", rng.unit()),
        _ => format!("{:.7}", rng.unit() * 1e7),
    }
}

pub const PAINT: [&str; 7] = ["f", "f*", "F", "n", "W n", "W* n", "h f"];
pub const STROKE: [&str; 6] = ["S", "s", "B", "B*", "b", "b*"];

/// A random path: path and painting operators, `cm` (including ones giving ∞ and NaN in `f32`),
/// `i`, colour.
pub fn random_path(rng: &mut Lcg) -> String {
    let mut s = String::new();
    if rng.below(4) == 0 {
        let big = ["1000000000", "0", "-1000000000", "0.000000001"];
        let m: Vec<String> = (0..6)
            .map(|_| {
                if rng.below(3) == 0 {
                    big[rng.below(4) as usize].to_string()
                } else {
                    number(rng)
                }
            })
            .collect();
        s.push_str(&format!("{} cm ", m.join(" ")));
    }
    if rng.below(5) == 0 {
        s.push_str(&format!("{} i ", number(rng)));
    }
    match rng.below(3) {
        0 => s.push_str(&format!("{} g ", number(rng))),
        1 => s.push_str(&format!(
            "{} {} {} {} k ",
            number(rng),
            number(rng),
            number(rng),
            number(rng)
        )),
        _ => {}
    }
    for _ in 0..1 + rng.below(8) {
        let op = match rng.below(8) {
            0 => "m",
            1 | 2 => "l",
            3 => "c",
            4 => "v",
            5 => "y",
            6 => "re",
            _ => "h",
        };
        let n = match op {
            "m" | "l" => 2,
            "c" => 6,
            "v" | "y" | "re" => 4,
            _ => 0,
        };
        for _ in 0..n {
            s.push_str(&number(rng));
            s.push(' ');
        }
        s.push_str(op);
        s.push(' ');
    }
    if rng.below(30) == 0 {
        s.push_str(STROKE[rng.below(STROKE.len() as u64) as usize]);
    } else {
        s.push_str(PAINT[rng.below(PAINT.len() as u64) as usize]);
    }
    s.push(' ');
    s
}

pub const INK_NAMES: [&str; 12] = [
    "/Cyan",
    "/Magenta",
    "/Yellow",
    "/Black",
    "/All",
    "/None",
    "/SpotA",
    "/SpotB",
    "/Spot#20C",
    "/",
    "/Orange",
    "/Green",
];

/// A random tint in PDF notation: usually [0, 1], sometimes beyond the edges, integers and large
/// ones.
pub fn tone_of(rng: &mut Lcg) -> String {
    match rng.below(10) {
        0 => "-0.5".into(),
        1 => "1.5".into(),
        2 => format!("{}", rng.below(300)),
        3 => "0".into(),
        4 => "1".into(),
        _ => format!("{:.4}", rng.unit()),
    }
}

/// A tint transform from `inputs` inputs into `outputs` outputs: direct or an object in `objects`
/// (the number is 5 + the index); sometimes wrong.
pub fn tint(rng: &mut Lcg, objects: &mut Vec<Vec<u8>>, inputs: usize, outputs: usize) -> String {
    let outputs = if rng.below(12) == 0 {
        outputs + 1
    } else {
        outputs
    };
    let domain = vec!["0 1"; inputs].join(" ");
    let range = vec!["0 1"; outputs].join(" ");
    let mut object = |body: Vec<u8>| {
        objects.push(body);
        format!("{} 0 R", 4 + objects.len())
    };
    match rng.below(10) {
        0..=3 => {
            let pops = "pop ".repeat(inputs);
            let values: Vec<String> = (0..outputs).map(|_| format!("{:.3}", rng.unit())).collect();
            object(stream(
                &format!("/FunctionType 4 /Domain [{domain}] /Range [{range}]"),
                format!("{{ {pops}{} }}", values.join(" ")).as_bytes(),
            ))
        }
        4..=6 if inputs == 1 => {
            let c1: Vec<String> = (0..outputs).map(|_| format!("{:.3}", rng.unit())).collect();
            format!(
                "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >>",
                vec!["0"; outputs].join(" "),
                c1.join(" ")
            )
        }
        4..=7 if inputs <= 6 => {
            let size = vec!["2"; inputs].join(" ");
            let count = (1usize << inputs) * outputs;
            let data: Vec<u8> = (0..count).map(|_| rng.below(256) as u8).collect();
            object(stream(
                &format!(
                    "/FunctionType 0 /Domain [{domain}] /Range [{range}] /Size [{size}] \
                     /BitsPerSample 8"
                ),
                &data,
            ))
        }
        _ => ["/Identity", "null", "99 0 R", "[]", "<< /FunctionType 2 >>"][rng.below(5) as usize]
            .to_string(),
    }
}

/// A random space and the number of its components (for invalid ones — a guess).
pub fn random_space(rng: &mut Lcg, objects: &mut Vec<Vec<u8>>, depth: u32) -> (String, usize) {
    let deep = depth < 3;
    match rng.below(if deep { 14 } else { 7 }) {
        0 => ("/DeviceGray".into(), 1),
        1 => ("/DeviceRGB".into(), 3),
        2 => ("/DeviceCMYK".into(), 4),
        3 => (
            format!(
                "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [{} {} {} {}] >>]",
                tone_of(rng),
                tone_of(rng),
                tone_of(rng),
                tone_of(rng)
            ),
            3,
        ),
        4 => (
            "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]".into(),
            3,
        ),
        5 => ("[/CalGray << /WhitePoint [0.9505 1 1.089] >>]".into(), 1),
        6 => {
            let (profile, n) = if rng.below(2) == 0 {
                (GREY, 1)
            } else {
                (SRGB, 3)
            };
            let n_key = if rng.below(8) == 0 { 4 } else { n };
            objects.push(stream(&format!("/N {n_key}"), profile));
            (format!("[/ICCBased {} 0 R]", 4 + objects.len()), n_key)
        }
        7 | 8 => {
            let name = INK_NAMES[rng.below(INK_NAMES.len() as u64) as usize];
            let (alternate, m) = random_space(rng, objects, depth + 1);
            let function = tint(rng, objects, 1, m);
            (format!("[/Separation {name} {alternate} {function}]"), 1)
        }
        9 | 10 => {
            let count = 1 + rng.below(8) as usize;
            let names: Vec<&str> = (0..count)
                .map(|_| INK_NAMES[rng.below(INK_NAMES.len() as u64) as usize])
                .collect();
            let (alternate, m) = random_space(rng, objects, depth + 1);
            let function = tint(rng, objects, count, m);
            let attributes = match rng.below(4) {
                0 => " << /Subtype /NChannel /Process << /ColorSpace /DeviceCMYK \
                      /Components [/Cyan /Magenta /Yellow /Black] >> >>"
                    .to_string(),
                1 => {
                    let (colorant, _) = random_space(rng, objects, depth + 1);
                    format!(" << /Colorants << /SpotA {colorant} >> >>")
                }
                _ => String::new(),
            };
            (
                format!(
                    "[/DeviceN [{}] {alternate} {function}{attributes}]",
                    names.join(" ")
                ),
                count,
            )
        }
        11 | 12 => {
            let (base, m) = random_space(rng, objects, depth + 1);
            let hival = ["-1", "0", "1", "3", "255", "256", "2.5"][rng.below(7) as usize];
            let len = rng.below(4 * m as u64 + 20) as usize;
            let table: String = (0..len)
                .map(|_| format!("{:02X}", rng.below(256)))
                .collect();
            (format!("[/Indexed {base} {hival} <{table}>]"), 1)
        }
        _ => {
            let (base, _) = random_space(rng, objects, depth + 1);
            (format!("[/Pattern {base}]"), 1)
        }
    }
}

/// Replacement bytes.
pub const REPLACEMENTS: [u8; 6] = [0x00, b'(', b'[', b'<', b'9', b'/'];

/// Five synthetics files for byte replacements and their resources.
pub const BYTE_FILES: [&str; 5] = [
    "0 0 0 1 k 50 10 m 72.09 10 90 27.91 90 50 c 90 72.09 72.09 90 50 90 c h W n \
     10 10 80 80 re f 0.5 g 20 20 m 120 80 -20 80 80 20 c h f*",
    "q 0.866 0.5 -0.5 0.866 50 10 cm 0 0 30 10 re f Q 1 0 0 0 k 30.5 10 20 20 re f",
    "10 10 50 50 re 40 40 50 50 re f* /G0 gs 0.2 i 10 30 m 30 35 50 35 70 30 c h f",
    "/Perceptual ri 0.0625 g 0 0 10 10 re f /RP gs 0.5625 g 10 0 10 10 re f \
     0.1 0.2 0.3 0.4 k 20 20 m 40 20 l 30 40 l h f",
    "q 20.3 20.6 40 40 re W n 0.866 0.5 -0.5 0.866 50 0 cm 0 0 60 30 re f Q \
     10 50 m W n 0 0 100 100 re f",
];

pub const BYTE_RESOURCES: &str = "/ExtGState << /G0 << /FL 5 >> /RP << /RI /Perceptual >> >>";

/// Parameters `base` on the device `process`: profiles sGrey, sRGB, ISOcoated; the output
/// profile is sGrey for `Gray`, sRGB for `Rgb`, for `Cmyk` the old one.
pub fn on_device(
    base: &ifpdf_render::Options,
    process: ifpdf_render::Process,
) -> ifpdf_render::Options {
    use std::sync::Arc;
    let mut o = base.clone();
    let output: &[u8] = match process {
        ifpdf_render::Process::Gray => GREY,
        ifpdf_render::Process::Rgb => SRGB,
        _ => return o,
    };
    o.profiles = ifpdf_render::Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(ISOCOATED),
        Arc::from(output),
    );
    o.process = process;
    o
}
