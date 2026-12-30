use super::tint_safe::{pdf_with_spaces, setup};
use super::*;
use crate::Options;
use crate::overrides::{Kind, Overrides};

const INTENT: Intent = Intent::RelativeColorimetric;

/// A Lab profile: class `spac`, data space and PCS `Lab `, an identity `A2B0` of type `lut16Type`
/// with a grid of 2 nodes (ICC.1:2001-04 §6.1, §6.5.8).
fn lab_profile() -> Vec<u8> {
    let s15 = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let d50 = [0.9642, 1.0, 0.8249].map(s15).concat();
    let mut lut = b"mft2\0\0\0\0\x03\x03\x02\0".to_vec();
    lut.extend((0..9).flat_map(|i| s15(if i % 4 == 0 { 1.0 } else { 0.0 })));
    lut.extend([0u8, 2, 0, 2]);
    let ends = [0u8, 0, 0xff, 0xff].repeat(3);
    lut.extend(&ends);
    for node in 0..8u8 {
        lut.extend([2, 1, 0].map(|k| [0xffu8 * ((node >> k) & 1); 2]).concat());
    }
    lut.extend(&ends);
    let white = [&b"XYZ \0\0\0\0"[..], &d50].concat();
    let start = 128 + 4 + 2 * 12;
    let size = start + white.len() + lut.len();
    let mut out = (size as u32).to_be_bytes().to_vec();
    out.extend(b"\0\0\0\0\x02\x10\0\0spacLab Lab ");
    out.resize(36, 0);
    out.extend(b"acsp");
    out.resize(68, 0);
    out.extend(d50);
    out.resize(128, 0);
    out.extend(2u32.to_be_bytes());
    for (tag, at, len) in [
        (b"wtpt", start, white.len()),
        (b"A2B0", start + white.len(), lut.len()),
    ] {
        out.extend(tag);
        out.extend((at as u32).to_be_bytes());
        out.extend((len as u32).to_be_bytes());
    }
    out.extend(white);
    out.extend(lut);
    out
}

/// A CMYK profile that is not the page-wide output profile.
fn press() -> Arc<[u8]> {
    testing::recipe(testing::PSO).bytes().unwrap().into()
}

/// The spaces of one page, each set once by a fill, in this order.
const SPACES: [(&str, &str); 12] = [
    ("Gray", "/DeviceGray"),
    ("Rgb", "/DeviceRGB"),
    ("Cmyk", "/DeviceCMYK"),
    ("Icc", "[/ICCBased 10 0 R]"),
    (
        "Cal",
        "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]",
    ),
    ("Table", "[/Indexed [/ICCBased 10 0 R] 3 13 0 R]"),
    ("Tint", "[/Separation /Spot /DeviceCMYK 11 0 R]"),
    (
        "Lab",
        "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]",
    ),
    ("LabIcc", "[/ICCBased 12 0 R]"),
    ("Wide", "[/ICCBased 14 0 R]"),
    ("Short", "[/Indexed /DeviceRGB 3 <000000>]"),
    ("Press", "[/ICCBased 15 0 R]"),
];

fn page() -> (Document, Planes, Vec<Arc<ColorSpace>>) {
    let wide = &include_bytes!("../../group/WideGamutCompat-v4.icc")[..];
    let objects = [
        (10, stream("/N 3", wide)),
        (
            11,
            stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ dup dup 0.5 mul exch 0 }",
            ),
        ),
        (12, stream("/N 3", &lab_profile())),
        (
            13,
            stream("", &[0, 40, 80, 200, 100, 0, 9, 90, 190, 255, 255, 255]),
        ),
        (14, stream("/N 3 /Range [0 2 0 1 0 1]", wide)),
        (15, stream("/N 4", &press())),
    ];
    let dict: String = SPACES
        .iter()
        .map(|(name, space)| format!("/{name} {space} "))
        .collect();
    let fills: String = SPACES
        .iter()
        .map(|(name, _)| format!("/{name} cs 0 0 1 1 re f "))
        .collect();
    let (doc, _, spaces) = setup(pdf_with_spaces(&dict, &objects, fills.as_bytes()));
    assert_eq!(spaces.len(), SPACES.len());
    // No spot plates: a Separation goes by its function.
    let planes = crate::planes(&Default::default(), &Limits::default()).unwrap();
    (doc, planes, spaces)
}

fn space<'a>(spaces: &'a [Arc<ColorSpace>], name: &str) -> &'a Arc<ColorSpace> {
    let at = SPACES.iter().position(|(own, _)| *own == name).unwrap();
    &spaces[at]
}

/// Sets the isolated group of `space` as the target.
fn into_group(c: &mut Converter<'_>, space: &ColorSpace) {
    let group = c.group_space(space).unwrap().unwrap();
    let group = c.group_within(group, None);
    c.set_target(Target::Process(group));
}

/// The forms of an image's space a fork is made for, and those it is not made for; a fork made
/// past these conditions answers [`fork::Event`] to a sample whose conversion leaves a note.
///
#[test]
fn image_fork_forms() {
    let (doc, planes, spaces) = page();
    let mut out = Ink::new(&planes);
    for (name, colour, forked) in [
        ("Gray", &[0.5][..], true),
        ("Rgb", &[0.2, 0.4, 0.6], true),
        ("Cmyk", &[0.2, 0.4, 0.6, 0.1], true),
        ("Icc", &[0.2, 0.4, 0.6], true),
        ("Cal", &[0.2, 0.4, 0.6], true),
        ("Table", &[2.0], true),
        ("Tint", &[0.5], false),
        ("Lab", &[50.0, 10.0, 20.0], false),
        ("LabIcc", &[50.0, 10.0, 20.0], false),
        ("Wide", &[0.2, 0.4, 0.6], false),
        ("Short", &[2.0], false),
    ] {
        let space = space(&spaces, name);
        let short = name == "Short";
        let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
        let fork = |c: &mut Converter<'_>, sample| {
            c.image_fork(space, colour, INTENT, false, 0, short, false, sample)
                .is_some()
        };
        assert!(!fork(&mut c, true), "{name}: a space never converted");
        let painted = c.image(space, colour, INTENT, false, 0, short, &mut out);
        assert!(matches!(painted, Ok(Painted::Ink)), "{name}: {painted:?}");
        assert_eq!(fork(&mut c, false), forked, "{name}");
        // The `/Range` of a processed profile clamps no image sample.
        let forked = forked || name == "Wide";
        assert_eq!(fork(&mut c, true), forked, "{name}: samples");
    }

    // A DeviceRGB sample in a group with an ICCBased RGB space of its own is counted.
    let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
    into_group(&mut c, space(&spaces, "Icc"));
    let (rgb, colour) = (space(&spaces, "Rgb"), [0.2, 0.4, 0.6]);
    c.image(rgb, &colour, INTENT, false, 0, false, &mut out)
        .unwrap();
    assert_eq!(c.spent().group_cie, [1, 1]);
    let fork = c.image_fork(rgb, &colour, INTENT, false, 0, false, false, true);
    assert!(fork.is_none());

    let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let wide = space(&spaces, "Wide");
    c.image(wide, &colour, INTENT, false, 0, false, &mut out)
        .unwrap();
    let mut fork = c
        .fork_of(wide, INTENT, false, 0, false, false, false)
        .unwrap();
    assert_eq!(fork.image(&colour, &mut out), Ok(()));
    assert_eq!(fork.image(&[1.5, 0.4, 0.6], &mut out), Err(fork::Event));
}

/// A fork gives the ink, the drawn planes and the marks of the converter it is of, whatever is in
/// effect there: the exact values, the gray of a mask, the set of the kind of the object, a link
/// with a file profile into a group.
#[test]
fn image_fork_equals_image() {
    let (doc, planes, spaces) = page();
    let mut own = Overrides::default();
    own.kind_mut(Kind::Image).output = Some(press());
    let own = Options {
        overrides: Some(Arc::new(own)),
        ..Options::default()
    };
    let page_wide = Options::default();
    let all = ["Gray", "Rgb", "Cmyk", "Icc", "Cal", "Table"];
    type Setup = fn(&mut Converter<'_>, &ColorSpace);
    let plain: Setup = |_, _| {};
    let rows: [(&str, &Options, Setup, bool, &[&str]); 5] = [
        ("plain", &page_wide, plain, false, &all),
        ("exact", &page_wide, plain, true, &all),
        (
            "mask",
            &page_wide,
            |c, _| c.set_target(Target::MaskGray),
            false,
            &all,
        ),
        (
            "kind",
            &own,
            |c, _| c.set_kind(Some(Kind::Image)),
            false,
            &all,
        ),
        ("group", &page_wide, into_group, false, &["Icc", "Table"]),
    ];
    let mut marked = false;
    for (row, options, setup, exact, names) in rows {
        for name in names {
            let mut c = Converter::new(&doc, &planes, options).unwrap();
            setup(&mut c, space(&spaces, "Press"));
            let space = space(&spaces, name);
            let image = |c: &mut Converter<'_>, colour: &[f32]| {
                let mut out = Ink::new(&planes);
                let painted = if exact {
                    c.image_exact(space, colour, INTENT, false, 0, false, &mut out)
                } else {
                    c.image(space, colour, INTENT, false, 0, false, &mut out)
                };
                assert!(matches!(painted, Ok(Painted::Ink)), "{painted:?}");
                let marks = std::mem::take(&mut c.gray_pending);
                (out.values, out.drawn, marks)
            };
            let n = match *name {
                "Gray" | "Table" => 1,
                "Cmyk" => 4,
                _ => 3,
            };
            let colours = (0..256u32).map(|i| -> Vec<f32> {
                if *name == "Table" {
                    return vec![(i % 4) as f32];
                }
                let steps = [i, i * 37, i * 91, i * 151];
                steps[..n]
                    .iter()
                    .map(|v| (v % 256) as f32 / 255.0)
                    .collect()
            });
            let colours: Vec<Vec<f32>> = colours.collect();
            image(&mut c, &colours[0]);
            let links = c.spent().links;
            // D2: the cache does not notice which of the colours the converter itself converts.
            let held = c.cache.total();
            let mut fork = c
                .image_fork(space, &colours[255], INTENT, false, 0, false, exact, true)
                .unwrap_or_else(|| panic!("{row}, {name}: no fork"));
            for colour in &colours {
                let mut out = Ink::new(&planes);
                assert_eq!(fork.image(colour, &mut out), Ok(()), "{row}, {name}");
                let forked = (out.values, out.drawn, fork.take_marks());
                assert_eq!(forked, image(&mut c, colour), "{row}, {name}, {colour:?}");
                marked |= forked.2 != 0;
                assert_eq!(c.cache.total(), held, "{row}, {name}, {colour:?}");
            }
            assert_eq!(c.spent().links, links, "{row}, {name}");
        }
    }
    assert!(marked);
}

/// Samples in rows ([`Converter::image_row_begin`]) give the ink, notes, marks, `spent` and cache
/// of the same samples one by one, with rows of two spaces in turn and a single call between two
/// rows.
#[test]
fn image_row_equals_single_calls() {
    let (doc, planes, spaces) = page();
    let rgb: &[&[f32]] = &[
        &[0.1, 0.2, 0.3],
        &[0.1, 0.2, 0.3],
        &[0.9, 0.5, 0.0],
        &[0.25, 0.75, 1.0],
    ];
    let tint: &[&[f32]] = &[&[0.5], &[0.25], &[0.25], &[1.0]];
    // Beyond the /Range.
    let lab: &[&[f32]] = &[&[50.0, 120.0, -140.0], &[70.0, 10.0, 20.0]];
    // 1.499995: the index by the standard is 1, by the rule of gs 2 (a note).
    let table: &[&[f32]] = &[&[1.499995], &[0.0], &[3.0]];
    let rows = [("Rgb", rgb), ("Tint", tint), ("Lab", lab), ("Table", table)];
    for (a, first) in rows {
        for (b, second) in rows {
            let run = |held: bool| {
                let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
                let mut seen = Vec::new();
                let mut row = |c: &mut Converter<'_>, name: &str, row: &[&[f32]], held: bool| {
                    if held {
                        c.image_row_begin();
                    }
                    for colour in row {
                        let mut out = Ink::new(&planes);
                        let space = space(&spaces, name);
                        let painted = c.image(space, colour, INTENT, false, 0, false, &mut out);
                        seen.push(format!("{painted:?} {out:?} {}", c.gray_pending));
                    }
                    if held {
                        c.image_row_end();
                    }
                    seen.push(format!("{:?} {}", c.spent(), c.cache.total()));
                };
                row(&mut c, a, first, held);
                row(&mut c, b, second, held);
                row(&mut c, a, &first[..1], false);
                row(&mut c, a, first, held);
                (seen, c.finish())
            };
            let single = run(false);
            if a == "Table" {
                assert!(single.1 != Notes::default(), "{single:?}");
            }
            assert_eq!(run(true), single, "{a}, {b}");
        }
    }
}
