//! The outline work of a TrueType face: what a composite, a point and the bytecode cost beside
//! the number of its instructions. The fonts are built here, by the OpenType specification
//! (`https://learn.microsoft.com/typography/opentype/spec/`: `glyf`, `tt_instructions`).
//!

#[path = "../../../ifpdf-cos/tests/cpu_time/mod.rs"]
#[allow(unsafe_code)]
mod cpu_time;

use std::sync::Arc;
use std::time::Duration;

use super::TT_FLAGS;
use super::random::bombfonts;
use crate::{Error, ErrorKind, Face, Library, Limits, LoadFlags};

/// A font of its glyphs and of what surrounds a glyph program.
#[derive(Default)]
struct Font<'a> {
    glyphs: Vec<Vec<u8>>,
    font: &'a [u8],
    cvt: &'a [u8],
    /// Entries of `cvt `, all 0.
    entries: usize,
    storage: u16,
    twilight: u16,
    functions: u16,
    instructions: u16,
    stack: u16,
    /// No font program at all: the hinter of FreeType works, not the bytecode.
    auto: bool,
}

impl Font<'_> {
    fn build(&self) -> Arc<[u8]> {
        let mut all = bombfonts::tables(&bombfonts::tiny_truetype());
        for (tag, data) in &mut all {
            if &*tag == b"maxp" {
                for (at, v) in [
                    (16, self.twilight),
                    (18, self.storage),
                    (20, self.functions),
                    (22, self.instructions),
                    (24, self.stack.max(32)),
                ] {
                    data[at..at + 2].copy_from_slice(&v.to_be_bytes());
                }
            }
        }
        // FreeType hints by itself, without the glyph programs, where a font has neither a font
        // program nor a CVT program of 8 bytes; a rounding state changes nothing.
        let font = if self.font.is_empty() && !self.auto {
            &[0x18]
        } else {
            self.font
        };
        for (tag, data) in [
            (b"fpgm", font.to_vec()),
            (b"prep", self.cvt.to_vec()),
            (b"cvt ", vec![0; 2 * self.entries]),
        ] {
            if !data.is_empty() {
                all.push((*tag, data));
            }
        }
        bombfonts::with_glyphs(all, &self.glyphs).into()
    }
}

/// A simple glyph: one contour of `points` points at the origin, on the curve.
fn simple(points: u16, program: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
    out.extend_from_slice(&(points - 1).to_be_bytes());
    out.extend_from_slice(&u16::try_from(program.len()).unwrap().to_be_bytes());
    out.extend_from_slice(program);
    let mut left = usize::from(points);
    while left > 0 {
        let run = left.min(256);
        // ON_CURVE, X and Y the same, REPEAT: no coordinate bytes follow.
        out.extend_from_slice(&[0x39, u8::try_from(run - 1).unwrap()]);
        left -= run;
    }
    out
}

/// A simple glyph of one contour: a comb of `teeth` teeth, 4 points each, of rising height, drawn from left to right, or
/// `back`: the hinter then puts every edge before all the others.
fn comb(teeth: u16, back: bool) -> Vec<u8> {
    let points = usize::from(teeth) * 4;
    let mut out = vec![0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
    out.extend_from_slice(&u16::try_from(points - 1).unwrap().to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend(vec![1; points]); // on the curve, both coordinates in two bytes
    let step = 64_000 / i32::from(teeth) * if back { -1 } else { 1 };
    let from = if back { 32_000 } else { -32_000 };
    let at = |k: i32| {
        [
            (from + k * step, -20 * (k % 500)),
            (from + k * step, 300 + 20 * (k % 500)),
            (from + k * step + step / 2, 300 + 20 * (k % 500)),
            (from + k * step + step / 2, -20 * (k % 500) - 10),
        ]
    };
    let all: Vec<(i32, i32)> = (0..i32::from(teeth)).flat_map(at).collect();
    for axis in [0, 1] {
        let mut last = 0;
        for &(x, y) in &all {
            let to = if axis == 0 { x } else { y };
            out.extend_from_slice(&i16::try_from(to - last).unwrap().to_be_bytes());
            last = to;
        }
    }
    out
}

/// A composite of one part, turned by a matrix.
fn turned(part: u16) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0];
    // ARGS_ARE_XY_VALUES, WE_HAVE_A_TWO_BY_TWO.
    out.extend_from_slice(&0x0082u16.to_be_bytes());
    out.extend_from_slice(&part.to_be_bytes());
    out.extend_from_slice(&[1, 1]);
    for v in [0i16, 0x4000, -0x4000, 0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out
}

/// A composite of `parts`, each at (0, 0).
fn composite(parts: &[u16], program: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0];
    for (k, part) in parts.iter().enumerate() {
        // ARGS_ARE_XY_VALUES; MORE_COMPONENTS but for the last; WE_HAVE_INSTRUCTIONS.
        let more = if k + 1 < parts.len() { 0x20 } else { 0 };
        let with = if program.is_empty() { 0 } else { 0x100 };
        out.extend_from_slice(&(0x0002u16 | more | with).to_be_bytes());
        out.extend_from_slice(&part.to_be_bytes());
        out.extend_from_slice(&[0, 0]);
    }
    if !program.is_empty() {
        out.extend_from_slice(&u16::try_from(program.len()).unwrap().to_be_bytes());
        out.extend_from_slice(program);
    }
    out
}

/// Glyph 0 is empty, glyph k a composite of `width` references to glyph k − 1, up to `depth`.
fn fan(width: usize, depth: u16) -> Vec<Vec<u8>> {
    let mut glyphs = vec![Vec::new()];
    glyphs.extend((0..depth).map(|below| composite(&vec![below; width], &[])));
    glyphs
}

/// A face at 12 pt and 300 ppi.
fn sized<'a>(lib: &'a Library, font: &Arc<[u8]>) -> Result<Face<'a>, Error> {
    let mut face = Face::new(lib, font.clone())?;
    face.set_size(12 * 64, 12 * 64, 300, 300)?;
    Ok(face)
}

/// The least thread time of a load of the last glyph, over fresh faces: the arrays grow anew.
fn load_time(glyphs: Vec<Vec<u8>>) -> Duration {
    let gid = u32::try_from(glyphs.len() - 1).unwrap();
    let font = Font {
        glyphs,
        ..Font::default()
    }
    .build();
    let lib = Library::new(&Limits::default()).unwrap();
    let [time] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let mut face = sized(&lib, &font).unwrap();
        let (time, loaded) = cpu_time::spent(|| face.load(gid, TT_FLAGS));
        loaded.unwrap();
        time
    });
    time
}

/// The units of a component and of a point, `COMPONENT` and `POINT` of the shim.
const COMPONENT: u64 = 16;
const POINT: u64 = 1;

/// The array of components grows by half. Growing by two copied it for every component: the fan
/// took 2.2 s.
#[test]
fn composites_load_in_linear_time() {
    for (name, glyphs) in [("4^8", fan(4, 8)), ("65,536 in one", fan(1 << 16, 1))] {
        let time = load_time(glyphs);
        println!("{name}: {time:?}");
        assert!(time < Duration::from_millis(500), "{name}: {time:?}");
    }
}

/// The units of a run of a glyph program of `bytes`, with `twilight` points in `maxp`; FreeType adds
/// 4 to them.
fn run(bytes: usize, twilight: u64) -> u64 {
    4 + bytes as u64 / 64 + (twilight + 4) / 4
}

/// A program of 65,535 bytes that jumps past its end at once: PUSHW 32,767, DUP, ADD, JMPR.
fn past_the_end() -> Vec<u8> {
    let mut program = vec![0xB8, 0x7F, 0xFF, 0x20, 0x60, 0x1C];
    program.resize(65_535, 0x18);
    program
}

/// A case of [`outline_work_is_charged`]: the font, the units of a change of size, those of loading
/// its last glyph.
struct Case<'a> {
    name: &'static str,
    font: Font<'a>,
    size: u64,
    load: u64,
}

/// The count is exact: a budget equal to it passes, one unit less is `Limit`, for the call and for
/// the library.
///
#[test]
fn outline_work_is_charged() {
    let mut cases = vec![
        Case {
            name: "simple",
            font: Font {
                glyphs: vec![simple(300, &[])],
                ..Font::default()
            },
            size: 0,
            load: 300 * POINT,
        },
        Case {
            name: "composite",
            font: Font {
                glyphs: vec![Vec::new(), composite(&[0; 5], &[])],
                ..Font::default()
            },
            size: 0,
            load: 5 * COMPONENT,
        },
        Case {
            name: "simple with a long program",
            font: Font {
                glyphs: vec![simple(8, &past_the_end())],
                ..Font::default()
            },
            size: 0,
            load: 8 * POINT + run(65_535, 0),
        },
        Case {
            name: "composite with a long program",
            font: Font {
                glyphs: vec![simple(8, &[]), composite(&[0], &past_the_end())],
                ..Font::default()
            },
            size: 0,
            load: COMPONENT + 8 * (POINT + 1) + run(65_535, 0),
        },
        // The hinter of FreeType: the square of the points over 8, up to 2,000 points.
        Case {
            name: "hinted by FreeType",
            font: Font {
                glyphs: vec![comb(10, false)],
                auto: true,
                ..Font::default()
            },
            size: 0,
            load: 40 * POINT + 40 * 40 / 8,
        },
        Case {
            name: "a composite hinted by FreeType",
            font: Font {
                glyphs: vec![comb(10, false), composite(&[0; 2], &[])],
                auto: true,
                ..Font::default()
            },
            size: 0,
            load: 2 * (COMPONENT + 40 * (POINT + 1)) + 80 * 80 / 8,
        },
        Case {
            name: "3,000 points hinted by FreeType",
            font: Font {
                glyphs: vec![simple(3000, &[])],
                auto: true,
                ..Font::default()
            },
            size: 0,
            load: 3000 * POINT + 2000 * 2000 / 8,
        },
        Case {
            name: "a size of 64 CVT entries, 32 of storage and 12 twilight points, no CVT program",
            font: Font {
                glyphs: vec![simple(8, &[])],
                entries: 64,
                storage: 32,
                twilight: 12,
                ..Font::default()
            },
            size: (64 + 32 + 12) / 4,
            load: 8 * POINT,
        },
    ];
    // The line of the table, the font program, the glyph program, the units of both; the glyph has 8
    // points and 4 phantom ones, the font 64 CVT entries, 64 of storage and 12 twilight points.
    let instructions: [(&'static str, &[u8], &[u8], u64); 30] = [
        ("nothing", &[], &[0x18], 0),
        ("IUP", &[], &[0x30], 12),
        ("SHC", &[], &[0xB0, 0, 0x34], 12),
        ("SHZ", &[], &[0xB0, 1, 0x36], 12),
        ("SHZ, twilight", &[], &[0xB0, 0, 0x36], 16),
        // 2^32 from 2^14 by doubling: the instruction takes the low 32 bits, zone 0.
        (
            "SHZ, twilight by 2^32",
            &[],
            &[
                0xB8, 0x40, 0x00, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x20,
                0x60, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x20,
                0x60, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x20, 0x60, 0x36,
            ],
            16,
        ),
        ("FLIPRGON", &[], &[0xB1, 0, 1, 0x81], 12),
        ("FLIPRGOFF", &[], &[0xB1, 0, 1, 0x82], 12),
        ("SHP", &[], &[0xB3, 1, 2, 3, 3, 0x17, 0x32], 3),
        ("SHPIX", &[], &[0xB4, 1, 2, 3, 64, 3, 0x17, 0x38], 3),
        ("ALIGNRP", &[], &[0xB3, 1, 2, 3, 3, 0x17, 0x3C], 3),
        ("IP", &[], &[0xB3, 1, 2, 3, 3, 0x17, 0x39], 3),
        ("FLIPPT", &[], &[0xB3, 1, 2, 3, 3, 0x17, 0x80], 3),
        ("DELTAP1", &[], &[0xB4, 8, 1, 8, 2, 2, 0x5D], 2),
        (
            "DELTAC1 of another size",
            &[],
            &[0xB4, 8, 1, 8, 2, 2, 0x73],
            2,
        ),
        // 50 pixels per em: 9 + 32 + 9, so DELTAC3 with 9 in the high half applies.
        (
            "DELTAC3, a copy",
            &[],
            &[0xB4, 0x98, 1, 0x98, 2, 2, 0x75],
            2 + 16,
        ),
        ("NPUSHB", &[], &[0x40, 3, 1, 2, 3], 3),
        ("NPUSHW", &[], &[0x41, 2, 0, 1, 0, 2], 2),
        (
            "MINDEX",
            &[],
            &[
                0x40, 17, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 16, 0x26,
            ],
            17 + 2,
        ),
        // Function 5 alone: its place in the table is not its number; the body is one byte.
        ("CALL", &[0xB0, 5, 0x2C, 0x2D], &[0xB0, 5, 0x2B], 1 + 1),
        (
            "LOOPCALL",
            &[0xB0, 5, 0x2C, 0x2D],
            &[0xB1, 1, 5, 0x2A],
            1 + 1,
        ),
        // One argument for two: both become 0. Function 2 is in its own place and would be free;
        // function 0 is in the second.
        (
            "LOOPCALL of one argument",
            &[
                0xB0, 1, 0x2C, 0x2D, 0xB0, 0, 0x2C, 0x2D, 0xB0, 2, 0x2C, 0x2D,
            ],
            &[0xB0, 2, 0x2A],
            3 + (1 + 2) + 3,
        ),
        (
            "CALL by the number",
            &[0xB0, 0, 0x2C, 0x2D],
            &[0xB0, 0, 0x2B],
            1,
        ),
        // The second definition searches one; the bodies are 4 bytes and 1.
        (
            "FDEF",
            &[0xB0, 0, 0x2C, 0x18, 0x18, 0x18, 0x2D, 0xB0, 1, 0x2C, 0x2D],
            &[0x18],
            4 + 1 + 1,
        ),
        // Two instructions, 0x28 and 0x7B, and a use of each: a search over both.
        (
            "IDEF",
            &[0xB0, 0x28, 0x89, 0x2D, 0xB0, 0x7B, 0x89, 0x2D],
            &[0x28, 0x7B],
            1 + 1 + 1 + 2 + 2,
        ),
        (
            "IF not taken",
            &[],
            &[0xB0, 0, 0x58, 0x18, 0x18, 0x18, 0x59],
            4,
        ),
        ("ELSE", &[], &[0xB0, 1, 0x58, 0x1B, 0x18, 0x59], 2),
        ("WS twice", &[], &[0xB3, 0, 5, 1, 6, 0x42, 0x42], 16),
        ("WCVTP twice", &[], &[0xB3, 0, 5, 1, 6, 0x44, 0x44], 16),
        ("WCVTF", &[], &[0xB1, 0, 5, 0x70], 16),
    ];
    for (name, font, program, units) in instructions {
        cases.push(Case {
            name,
            font: Font {
                glyphs: vec![simple(8, program)],
                font,
                entries: 64,
                storage: 64,
                twilight: 12,
                functions: 8,
                instructions: 8,
                ..Font::default()
            },
            size: (64 + 64 + 12) / 4,
            load: 8 * POINT + run(program.len(), 12) + units,
        });
    }
    // Without PEDANTIC an instruction with too few arguments is no error and takes zeros.
    let flags = LoadFlags::MONOCHROME | LoadFlags::NO_BITMAP | LoadFlags::LINEAR_DESIGN;
    for case in cases {
        let gid = u32::try_from(case.font.glyphs.len() - 1).unwrap();
        let font = case.font.build();
        let load = |limits: &Limits| {
            let lib = Library::new(limits).unwrap();
            let loaded = sized(&lib, &font).and_then(|mut face| {
                assert_eq!(
                    lib.spent().call_outline_work,
                    case.size,
                    "{}: size",
                    case.name
                );
                face.load(gid, flags)
            });
            (lib.spent(), loaded.map(|_| ()))
        };
        let (spent, loaded) = load(&Limits::default());
        loaded.unwrap_or_else(|e| panic!("{}: {e}", case.name));
        assert_eq!(spent.call_outline_work, case.load, "{}: load", case.name);
        assert_eq!(spent.outline_work, case.size + case.load, "{}", case.name);
        // The dearer of the two calls.
        let call = case.size.max(case.load);
        for (outline_work, call_outline_work, passes) in [
            (case.size + case.load, u64::MAX, true),
            (case.size + case.load - 1, u64::MAX, false),
            (u64::MAX, call, true),
            (u64::MAX, call - 1, false),
        ] {
            let (spent, loaded) = load(&Limits {
                outline_work,
                call_outline_work,
                ..Limits::default()
            });
            let kind = loaded.err().map(|e| e.kind);
            let limit = (!passes).then_some(ErrorKind::Limit);
            assert_eq!(
                kind, limit,
                "{}: {outline_work}, {call_outline_work}",
                case.name
            );
            assert!(spent.outline_work <= outline_work, "{}", case.name);
        }
    }
}

/// A point costs one unit more under every composite around it. The count is of the glyph alone: a
/// deeper glyph loaded before does not raise it.
#[test]
fn a_point_costs_more_per_level() {
    let points = 1000;
    let mut glyphs = vec![simple(points, &[])];
    glyphs.extend((0..6).map(|below| composite(&[below], &[])));
    let font = Font {
        glyphs,
        ..Font::default()
    }
    .build();
    let lib = Library::new(&Limits::default()).unwrap();
    let mut face = sized(&lib, &font).unwrap();
    for level in [0u32, 1, 5] {
        let units = u64::from(points) * (POINT + u64::from(level)) + COMPONENT * u64::from(level);
        for _ in 0..2 {
            face.load(level, TT_FLAGS).unwrap();
            assert_eq!(lib.spent().call_outline_work, units, "level {level}");
            face.load(6, TT_FLAGS).unwrap();
        }
    }
}

/// Budgets that a series of loads does not reach.
fn unlimited() -> Library {
    Library::new(&Limits {
        call_opcodes: u64::MAX,
        opcodes: u64::MAX,
        call_outline_work: u64::MAX,
        outline_work: u64::MAX,
        ..Limits::default()
    })
    .unwrap()
}

/// The least price of a unit over loads of the last glyph at 50 pixels per em.
fn price(name: &str, font: &Font<'_>) {
    price_at(name, font, 12);
}

/// The same at a size in points, at 300 ppi.
fn price_at(name: &str, font: &Font<'_>, points: i64) {
    let gid = u32::try_from(font.glyphs.len() - 1).unwrap();
    let bytes = font.build();
    let lib = unlimited();
    let mut face = sized(&lib, &bytes).unwrap();
    face.set_size(points * 64, points * 64, 300, 300).unwrap();
    let mut load = || {
        face.load(gid, TT_FLAGS)
            .unwrap_or_else(|e| panic!("{name}: {e}"))
    };
    load();
    // A sample of a short load is of many.
    let (once, _) = cpu_time::spent(&mut load);
    let times = u32::try_from(1 + 300_000 / once.as_nanos().max(1)).unwrap();
    let [time] = cpu_time::least(cpu_time::ROUNDS, |_| {
        cpu_time::per_run(|| (), |()| (0..times).for_each(|_| _ = load())).0 / times
    });
    let spent = lib.spent();
    println!(
        "{name}: {time:?}, {} units, {} opcodes, {:.2} ns a unit, {:.2} ns an opcode",
        spent.call_outline_work,
        spent.call_opcodes,
        time.as_nanos() as f64 / spent.call_outline_work as f64,
        time.as_nanos() as f64 / spent.call_opcodes as f64
    );
}

/// The price of a component and of a point.
#[test]
#[ignore = "measurement: prints the prices of outline work"]
fn prices_of_outlines() {
    for depth in [6, 7] {
        let components: usize = (1..=u32::from(depth)).map(|k| 4usize.pow(k)).sum();
        let time = load_time(fan(4, depth));
        println!(
            "fan 4^{depth}: {components} components, {time:?}, {:.1} ns each",
            time.as_nanos() as f64 / components as f64
        );
    }
    let of = |glyphs| Font {
        glyphs,
        ..Font::default()
    };
    // `glyphs` under single composites up to the greatest depth of FreeType, 100.
    let deep = |mut glyphs: Vec<Vec<u8>>, levels: u16| {
        for _ in 0..levels {
            let below = u16::try_from(glyphs.len() - 1).unwrap();
            glyphs.push(composite(&[below], &[]));
        }
        glyphs
    };
    price("empty component", &of(fan(60_000, 1)));
    price(
        "composite of an empty glyph under 98 levels",
        &of(deep(
            vec![
                Vec::new(),
                composite(&[0], &[]),
                composite(&vec![1; 30_000], &[]),
            ],
            97,
        )),
    );
    price("point, level 1", &of(vec![simple(65_000, &[])]));
    price("point, level 100", &of(deep(vec![simple(65_000, &[])], 99)));
    let mut spiral = vec![simple(65_000, &[])];
    spiral.extend((0..99).map(turned));
    price("point, level 100, each turned", &of(spiral));
    for twilight in [0, 252] {
        let long = past_the_end();
        let glyphs = [
            simple(1, &long),
            composite(&[0], &long),
            composite(&[0; 4000], &[]),
            composite(&[1; 4000], &[]),
        ];
        for (name, take) in [("a leaf", 3), ("a composite of one", 4)] {
            price(
                &format!(
                    "{name}, program of 65,535 bytes, {} twilight points",
                    twilight + 4
                ),
                &Font {
                    glyphs: glyphs[..take].to_vec(),
                    twilight,
                    entries: 256,
                    ..Font::default()
                },
            );
        }
    }
    // The hinter of FreeType on an outline of `teeth` teeth: two segments for each.
    for (teeth, points, back) in [
        (10u16, 12, false),
        (50, 12, false),
        (500, 12, false),
        (500, 12, true),
        (500, 240, false),
        (500, 240, true),
        (1500, 240, false),
        (1500, 240, true),
        (1500, 2400, true),
    ] {
        price_at(
            &format!("{teeth} teeth at {points} pt, back: {back}, hinted by FreeType"),
            &Font {
                glyphs: vec![comb(teeth, back)],
                auto: true,
                ..Font::default()
            },
            points,
        );
    }
    price_at(
        "10 times 1,500 teeth back at 240 pt, hinted by FreeType",
        &Font {
            glyphs: vec![comb(1500, true), composite(&[0; 10], &[])],
            auto: true,
            ..Font::default()
        },
        240,
    );
    price(
        "65,000 points in one place, hinted by FreeType",
        &Font {
            glyphs: vec![simple(65_000, &[])],
            auto: true,
            ..Font::default()
        },
    );
    price(
        "one-point component",
        &of(vec![simple(1, &[]), composite(&vec![0; 60_000], &[])]),
    );
}

/// The price of an instruction that costs more than its opcode, at the largest loop, and of a usual
/// one. The loops over the stack are fed by NPUSHB, which costs as many units.
#[test]
#[ignore = "measurement: prints the prices of instructions"]
fn prices_of_instructions() {
    let repeat = |start: &[u8], block: &[u8], times: usize| {
        let mut program = start.to_vec();
        program.extend(block.repeat(times));
        program
    };
    // Point 0 moves, so that the reference point has a displacement.
    let moved = [0xB1, 0, 64, 0x38];
    let one = |points: u16, program: &[u8]| Font {
        glyphs: vec![simple(points, program)],
        entries: 4,
        storage: 4,
        stack: 4096,
        ..Font::default()
    };
    price(
        "usual: PUSHB POP",
        &one(1, &repeat(&[], &[0xB0, 1, 0x21], 20_000)),
    );
    let touched = repeat(&moved, &[0xB0, 0, 0x34], 1);
    for (name, start, block) in [
        ("IUP, one point touched", &moved[..], &[0x30u8, 0x31][..]),
        ("IUP, all points touched", &touched, &[0x30, 0x31]),
        ("SHC", &moved, &[0xB0, 0, 0x34]),
        ("SHZ", &moved, &[0xB0, 1, 0x36]),
        ("FLIPRGON", &moved, &[0xB8, 0, 0, 0xB8, 0x7F, 0xFF, 0x81]),
    ] {
        let points = if name == "FLIPRGON" { 32_768 } else { 65_000 };
        price(name, &one(points, &repeat(start, block, 200)));
    }
    let pushed = |values: &[u8]| {
        let mut block = vec![0x40, 254];
        block.extend(values.iter().cycle().take(254));
        block
    };
    price(
        "NPUSHB",
        &one(8, &repeat(&[], &[pushed(&[1]), vec![0x22]].concat(), 200)),
    );
    let words = [vec![0x41, 254], [0u8, 1].repeat(254), vec![0x22]].concat();
    price("NPUSHW", &one(8, &repeat(&[], &words, 100)));
    for (name, opcode) in [
        ("SHP", 0x32),
        ("IP", 0x39),
        ("ALIGNRP", 0x3C),
        ("FLIPPT", 0x80),
    ] {
        let block = [pushed(&[1, 2, 3, 4, 5]), vec![0xB0, 254, 0x17, opcode]].concat();
        price(name, &one(8, &repeat(&moved, &block, 200)));
    }
    let block = [pushed(&[1, 2, 3, 4, 5]), vec![0xB1, 64, 254, 0x17, 0x38]].concat();
    price("SHPIX", &one(8, &repeat(&moved, &block, 200)));
    for (name, opcode) in [("DELTAP3", 0x72), ("DELTAC3", 0x75)] {
        let block = [pushed(&[0x98, 1]), vec![0xB0, 127, opcode]].concat();
        price(name, &one(8, &repeat(&moved, &block, 200)));
    }
    let mut skip = vec![0xB0, 0, 0x58];
    skip.resize(65_000, 0x18);
    skip.push(0x59);
    price("IF not taken", &one(1, &skip));

    // Function 0 pushes 255 values; 200 calls of it fill the stack.
    let fill = [vec![0xB0, 0, 0x2C, 0x40, 255], vec![1; 255], vec![0x2D]].concat();
    price(
        "MINDEX",
        &Font {
            glyphs: {
                let start = [0xB1, 200, 0, 0x2A];
                let mut glyphs = vec![Vec::new(); 99];
                glyphs.push(simple(
                    1000,
                    &repeat(&start, &[0xB8, 0x7F, 0xFF, 0x26], 10_000),
                ));
                glyphs
            },
            font: &fill,
            functions: 1,
            stack: 60_000,
            ..Font::default()
        },
    );
    // Functions 1 to 16,000: none stands at its number, the last is found last.
    let define: Vec<u8> = (1..=16_000u16)
        .flat_map(|k| [0xB8, k.to_be_bytes()[0], k.to_be_bytes()[1], 0x2C, 0x2D])
        .collect();
    let last = 16_000u16.to_be_bytes();
    let calls = Font {
        glyphs: vec![simple(
            1,
            &repeat(&[], &[0xB8, last[0], last[1], 0x2B], 1000),
        )],
        font: &define,
        functions: 16_000,
        ..Font::default()
    };
    let lib = unlimited();
    let mut face = sized(&lib, &calls.build()).unwrap();
    let (time, loaded) = cpu_time::spent(|| face.load(0, TT_FLAGS));
    loaded.unwrap();
    let units = lib.spent().call_outline_work;
    println!(
        "FDEF of 16,000 functions: {time:?}, {units} units, {:.2} ns a unit",
        time.as_nanos() as f64 / units as f64
    );
    price("CALL by a search", &calls);
    let own: Vec<u8> = (0..=255u8)
        .filter(|&k| k != 0x28)
        .chain([0x28])
        .flat_map(|k| [0xB0, k, 0x89, 0x2D])
        .collect();
    price(
        "an instruction of IDEF",
        &Font {
            glyphs: vec![simple(1, &[0x28; 10_000])],
            font: &own,
            instructions: 256,
            ..Font::default()
        },
    );
    let large = |program: &[u8]| Font {
        glyphs: vec![simple(1, program)],
        entries: 2_000_000,
        storage: 65_535,
        ..Font::default()
    };
    price("a copy of the CVT", &large(&[0xB1, 0, 5, 0x44]));
    price(
        "a copy of the storage area",
        &Font {
            entries: 0,
            ..large(&[0xB1, 0, 5, 0x42])
        },
    );
    let bytes = large(&[]).build();
    let mut face = sized(&lib, &bytes).unwrap();
    face.load(0, TT_FLAGS).unwrap();
    let mut units = 0;
    let [time] = cpu_time::least(cpu_time::ROUNDS, |round| {
        let mut size = 700 + round as i64;
        cpu_time::per_run(
            || (),
            |()| {
                size += 1;
                face.set_size(size, size, 300, 300).unwrap();
                units = lib.spent().call_outline_work;
                face.load(0, TT_FLAGS).unwrap();
            },
        )
        .0
    });
    println!(
        "a change of size: {time:?}, {units} units, {:.2} ns a unit",
        time.as_nanos() as f64 / units as f64
    );
}

/// The largest outline work of a glyph and of a whole font over the TrueType fonts of the folder
/// `IFPDF_FONTS_DIR` and the folders in it (the first face of a collection), each glyph loaded once
/// at 12 pt and 300 ppi. A glyph the default limits refuse is a failure.
#[test]
#[ignore = "measurement: needs IFPDF_FONTS_DIR"]
fn outline_work_of_real_fonts() {
    let mut folders = vec![std::path::PathBuf::from(
        std::env::var_os("IFPDF_FONTS_DIR").expect("IFPDF_FONTS_DIR"),
    )];
    let (mut fonts, mut glyphs) = (0u32, 0u64);
    let mut glyph = (0u64, String::new());
    let mut font = (0u64, String::new());
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let lib = Library::new(&Limits {
                memory: 1 << 30,
                ..Limits::default()
            })
            .unwrap();
            let Ok(mut face) = Face::new(&lib, std::fs::read(&path).unwrap().into()) else {
                continue;
            };
            if face.format() != crate::Format::TrueType || !face.is_scalable() {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            face.set_size(12 * 64, 12 * 64, 300, 300).unwrap();
            fonts += 1;
            for gid in 0..face.num_glyphs() {
                if let Err(e) = face.load(gid, TT_FLAGS) {
                    assert_ne!(e.kind, ErrorKind::Limit, "{name}, glyph {gid}: {e}");
                }
                glyphs += 1;
                let work = lib.spent().call_outline_work;
                if work > glyph.0 {
                    glyph = (work, format!("{name}, glyph {gid}"));
                }
            }
            let work = lib.spent().outline_work;
            if work > font.0 {
                font = (work, name);
            }
        }
    }
    println!("{fonts} fonts, {glyphs} glyphs; a glyph: {glyph:?}; all glyphs of a font: {font:?}");
}
