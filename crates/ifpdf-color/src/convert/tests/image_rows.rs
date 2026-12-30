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
const SPACES: [(&str, &str); 23] = [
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
    ("Pair", "[/DeviceN [/Cyan /Spot] /DeviceCMYK 16 0 R]"),
    (
        "Mix",
        "[/DeviceN [/Cyan /Spot] /DeviceCMYK 16 0 R << /Subtype /NChannel \
         /Colorants << /Spot [/Separation /Spot /DeviceCMYK 11 0 R] >> >>]",
    ),
    ("GrayIcc", "[/ICCBased 17 0 R]"),
    ("ShortRange", "[/ICCBased 18 0 R]"),
    ("Half", "[/ICCBased 19 0 R]"),
    ("CalCmyk", "[/CalCMYK << /WhitePoint [0.9642 1 0.8249] >>]"),
    // A colourant by the alternate of its own entry: beside a process one, beside one over
    // DeviceCMYK, and over a space with a wide `/Range`.
    (
        "Own",
        "[/DeviceN [/Cyan /Spot] /DeviceCMYK 16 0 R << /Subtype /NChannel \
         /Colorants << /Spot [/Separation /Spot /DeviceRGB 21 0 R] >> >>]",
    ),
    (
        "OwnLab",
        "[/DeviceN [/Cyan /Spot] /DeviceCMYK 16 0 R << /Subtype /NChannel \
         /Colorants << /Spot [/Separation /Spot [/Lab << /WhitePoint [0.9505 1 1.089] \
         /Range [-100 100 -100 100] >>] 22 0 R] >> >>]",
    ),
    (
        "OwnPair",
        "[/DeviceN [/Spot /Other] /DeviceCMYK 16 0 R << /Subtype /NChannel \
         /Colorants << /Spot [/Separation /Spot /DeviceCMYK 11 0 R] \
         /Other [/Separation /Other [/ICCBased 10 0 R] 21 0 R] >> >>]",
    ),
    (
        "OwnHalf",
        "[/DeviceN [/Cyan /Spot] /DeviceCMYK 16 0 R << /Subtype /NChannel \
         /Colorants << /Spot [/Separation /Spot [/ICCBased 19 0 R] 21 0 R] >> >>]",
    ),
    ("Group", "[/ICCBased 20 0 R]"),
];

/// The coated profile without the "from CIE" tables of Perceptual and Saturation.
fn relative_alone() -> Vec<u8> {
    let mut iso = testing::recipe(testing::ISO).bytes().unwrap().to_vec();
    let count = u32::from_be_bytes(iso[128..132].try_into().unwrap()) as usize;
    for entry in iso[132..132 + 12 * count].as_chunks_mut::<12>().0 {
        if &entry[..4] == b"B2A0" || &entry[..4] == b"B2A2" {
            // A signature of no tag, each its own: lcms2 takes no profile with one twice.
            entry[..3].copy_from_slice(b"zzz");
        }
    }
    iso
}

fn page() -> (Document, Planes, Vec<Arc<ColorSpace>>) {
    let (doc, _, spaces) = page_inks("");
    // No spot plates: a Separation goes by its function.
    let planes = crate::planes(&Default::default(), &Limits::default()).unwrap();
    (doc, planes, spaces)
}

/// The page with its inks, `defaults` among its spaces.
fn page_inks(defaults: &str) -> (Document, ifpdf_content::Inks, Vec<Arc<ColorSpace>>) {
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
        (
            16,
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ 0 0 }",
            ),
        ),
        (
            17,
            stream("/N 1", testing::recipe(testing::SGREY).bytes().unwrap()),
        ),
        (18, stream("/N 3 /Range [0 1]", wide)),
        (19, stream("/N 3 /Range [0 0.5 0 0.5 0 0.5]", wide)),
        (20, stream("/N 4", &relative_alone())),
        (
            21,
            b"<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [1 1 1] /C1 [0 0.2 1] >>".to_vec(),
        ),
        (
            22,
            b"<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [100 0 0] /C1 [40 60 -50] >>".to_vec(),
        ),
    ];
    let dict: String = SPACES
        .iter()
        .map(|(name, space)| format!("/{name} {space} "))
        .chain([defaults.to_owned()])
        .collect();
    let fills: String = SPACES
        .iter()
        .map(|(name, _)| format!("/{name} cs 0 0 1 1 re f "))
        .collect();
    let (doc, inks, spaces) = setup(pdf_with_spaces(&dict, &objects, fills.as_bytes()));
    assert_eq!(spaces.len(), SPACES.len());
    (doc, inks, spaces)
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

/// A fork for the pixels of a shading gives the values and the marks of
/// [`Converter::convert_shade`], in each form it takes, with a link to the output profile of the
/// kind of the object too, under a `/DefaultCMYK`, and by the tint functions of a space without a
/// plate of its own, whose steps [`Converter::add_tints`] charges as the converter does; it takes
/// no Lab and no wide `/Range`. In pieces, as the painter has them: one with an event is converted
/// again by the converter, whose notes and counts are those of one thread.
#[test]
fn shade_fork_equals_convert_shade() {
    let (doc, inks, spaces) = page_inks("");
    let (doc_default, _, spaces_default) = page_inks("/DefaultCMYK [/ICCBased 15 0 R]");
    let plates = crate::planes(&inks, &Limits::default()).unwrap();
    // The spots are not on the device.
    let away = [b"Spot".to_vec(), b"Other".to_vec()];
    let away = crate::planes_device(&inks, &Limits::default(), &away).unwrap();
    let mut own = Overrides::default();
    own.kind_mut(Kind::Image).output = Some(press());
    let own = Options {
        overrides: Some(Arc::new(own)),
        ..Options::default()
    };
    let page_wide = Options::default();
    let (page, page_default) = ((&doc, &spaces), (&doc_default, &spaces_default));
    let forms = [
        ("Gray", 1, true),
        ("Rgb", 3, true),
        ("Cmyk", 4, true),
        ("Icc", 3, true),
        ("GrayIcc", 1, true),
        ("ShortRange", 3, true),
        ("Cal", 3, true),
        ("CalCmyk", 4, true),
        // Every colourant on a plate of its own, or tint functions: of the space, of a colourant.
        ("Tint", 1, true),
        ("Pair", 2, true),
        ("Mix", 2, true),
        ("Own", 2, true),
        ("OwnLab", 2, true),
        ("OwnPair", 2, true),
        ("Lab", 3, false),
        ("LabIcc", 3, false),
        ("Wide", 3, false),
        ("Half", 3, false),
    ];
    // Into a group whose profile has no table for the intent: the link of the default one.
    let grouped = [("Rgb", 3, true), ("Icc", 3, true), ("OwnPair", 2, true)];
    let half = [("OwnHalf", 2, false)];
    let mut marked = 0;
    for (row, (doc, spaces), options, planes, group, forms) in [
        ("plates", page, &page_wide, &plates, false, &forms[..]),
        ("kind", page, &own, &plates, false, &forms),
        ("away", page, &page_wide, &away, false, &forms),
        ("away, kind", page, &own, &away, false, &forms),
        ("default", page_default, &page_wide, &away, false, &forms),
        ("half", page, &page_wide, &away, false, &half),
        ("group", page, &page_wide, &away, true, &grouped),
    ] {
        let intent = if group { Intent::Perceptual } else { INTENT };
        let mut seen = BTreeMap::new();
        for &(name, n, forked) in forms {
            let at = format!("{row}, {name}");
            let space = space(spaces, name);
            let converter = || {
                let mut c = Converter::new(doc, planes, options).unwrap();
                c.set_kind(Some(Kind::Image));
                if group {
                    into_group(&mut c, self::space(spaces, "Group"));
                }
                c
            };
            let shade = |c: &mut Converter<'_>, colour: &[f32]| {
                let mut out = vec![0; planes.count()];
                let painted = c.convert_shade(space, colour, intent, &mut out);
                assert!(matches!(painted, Ok(Painted::Ink)), "{at}: {painted:?}");
                (out, std::mem::take(&mut c.gray_pending))
            };
            let colours: Vec<Vec<f32>> = (0..200u32)
                .map(|i| {
                    let steps = [i, i * 37, i * 91, i * 151];
                    let own = steps[..n].iter().map(|v| (v % 211) as f32 / 210.0);
                    // Every tenth near the white of a gray: other than gs by 16 bits alone.
                    let near = |v: f32| if i % 10 == 9 { 1.0 - v / 400.0 } else { v };
                    own.map(near).collect()
                })
                .collect();
            let mut c = converter();
            shade(&mut c, &colours[0]);
            let held = c.spent().function_ops;
            let fork = c.shade_fork(space, &colours[0], intent, 200);
            assert_eq!(fork.is_some(), forked, "{at}");
            let Some(mut fork) = fork else {
                continue;
            };
            let mut alone = converter();
            shade(&mut alone, &colours[0]);
            // The first colour of the run repeats the last one of the converter, and the next one
            // there the last of the run.
            let (mut marks, mut again) = ([0; 2], 0);
            let mut values = Vec::new();
            for piece in colours.chunks(20) {
                let mut made = Vec::new();
                let event = piece.iter().any(|colour| {
                    let mut out = Ink::new(planes);
                    let result = fork.shade(colour, &mut out);
                    made.push((out.values, fork.take_shade_marks()));
                    result.is_err()
                });
                let tints = fork.take_tints();
                if event {
                    again += 1;
                    made = piece.iter().map(|colour| shade(&mut c, colour)).collect();
                } else {
                    c.add_tints(space, tints).unwrap();
                }
                for (colour, own) in piece.iter().zip(made) {
                    let one = shade(&mut alone, colour);
                    assert_eq!(own, one, "{at}, {colour:?}");
                    marks[0] |= own.1;
                    marks[1] |= one.1;
                    values.push(own.0);
                }
            }
            // The link of the process part into the group, which the colour before the fork did
            // not ask for.
            let late = group && name == "OwnPair";
            assert_eq!(again, u32::from(late), "{at}");
            assert_eq!(
                shade(&mut c, &colours[199]),
                shade(&mut alone, &colours[199])
            );
            let called = c.spent().function_ops > held;
            let tints = ["Tint", "Pair", "Mix", "Own", "OwnLab", "OwnPair"];
            let calls = !["plates", "kind"].contains(&row) && tints.contains(&name);
            assert_eq!(called, calls, "{at}");
            for (c, marks) in [&mut c, &mut alone].into_iter().zip(marks) {
                c.add_image_marks(marks);
                c.event();
            }
            marked |= marks[0];
            let spent = (c.spent(), c.cache.total());
            assert_eq!(spent, (alone.spent(), alone.cache.total()), "{at}");
            assert_eq!(c.spent().gray_profile[1], u64::from(name == "GrayIcc"));
            let notes = c.finish();
            assert_eq!(notes, alone.finish(), "{at}");
            for (text, noted) in [
                (ifpdf_content::ICC_RANGE_SHORT_NOTE, name == "ShortRange"),
                ("the profile of the group /CS has no usable", group),
            ] {
                let texts = notes.warnings.iter().filter(|w| w.text.starts_with(text));
                assert_eq!(texts.count(), usize::from(noted), "{at}: {text}");
            }
            seen.insert(name, values);
        }
        // CalCMYK is DeviceCMYK, and takes the `/DefaultCMYK` as it does.
        assert_eq!(seen.get("CalCmyk"), seen.get("Cmyk"), "{row}");
    }
    for [_, sixteen] in MARKS {
        // No intent here but the relative one has a "first event".
        assert_eq!(marked & sixteen != 0, sixteen != MARK_FIRST[1], "{sixteen}");
    }
}

/// Where a plate takes its value straight from a component, it is that of
/// [`Converter::convert_shade`] on every level of 16 bits, just below each, outside [0, 1] and for
/// a number that is none; a space that goes through a link has no such plates.
#[test]
fn straight_plates_equal_convert_shade() {
    let (doc, inks, spaces) = page_inks("");
    let plates = crate::planes(&inks, &Limits::default()).unwrap();
    let screen = Options {
        profiles: Profiles::builtin()
            .with_output(&testing::recipe(testing::SRGB).bytes().unwrap().into()),
        ..Options::default()
    };
    let page_wide = Options::default();
    for (name, n, options, group, straight) in [
        ("Cmyk", 4, &page_wide, None, true),
        ("Tint", 1, &page_wide, None, true),
        ("Pair", 2, &page_wide, None, true),
        ("Rgb", 3, &screen, None, true),
        ("Icc", 3, &page_wide, Some("Icc"), true),
        ("Rgb", 3, &page_wide, None, false),
        ("Cmyk", 4, &screen, None, false),
    ] {
        let at = format!("{name}, {group:?}");
        let space = space(&spaces, name);
        let mut c = Converter::new(&doc, &plates, options).unwrap();
        if let Some(group) = group {
            into_group(&mut c, self::space(&spaces, group));
        }
        let mut one = vec![0; plates.count()];
        let first = vec![0.25; n];
        c.convert_shade(space, &first, INTENT, &mut one).unwrap();
        let fork = c.shade_fork(space, &first, INTENT, 1 << 18);
        let mut fork = fork.unwrap_or_else(|| panic!("{at}: no fork"));
        assert_eq!(!fork.steps.is_empty(), straight, "{at}");
        if !straight {
            continue;
        }
        let mut ink = Ink::default();
        let levels = (0..=u32::from(u16::MAX)).map(|v| v as f32 / 65535.0);
        let below = levels.clone().map(f32::next_down);
        let all: Vec<f32> = levels.chain(below).chain([-0.25, 1.5]).collect();
        let (mut colours, mut singles) = (Vec::new(), Vec::new());
        for i in 0..all.len() {
            // Each component on a level of its own.
            let colour: Vec<f32> = (0..n).map(|k| all[(i + k * 16411) % all.len()]).collect();
            c.convert_shade(space, &colour, INTENT, &mut one).unwrap();
            let mut own = Vec::new();
            fork.shade_to(&colour, &mut ink, one.len(), &mut own)
                .unwrap();
            assert_eq!(own, one, "{at}, {colour:?}");
            colours.extend(colour);
            singles.extend(own);
        }
        // The same colours in one call.
        let mut own = Vec::new();
        assert!(fork.plain(), "{at}");
        fork.shade_run((&colours, n), &mut ink, one.len(), &mut own)
            .unwrap();
        assert!(own == singles, "{at}");
        // The first plates alone, one for each component: the short ways where they apply.
        let mut own = Vec::new();
        fork.shade_run((&colours, n), &mut ink, n, &mut own)
            .unwrap();
        let first = singles.chunks_exact(one.len()).flat_map(|p| &p[..n]);
        assert!(own.iter().eq(first), "{at}");
        colours[n * 1000] = f32::NAN;
        let nan = fork.shade_run((&colours, n), &mut ink, one.len(), &mut Vec::new());
        assert_eq!(nan, Err(fork::Event), "{at}");
        let nan = fork.shade_to(&vec![f32::NAN; n], &mut ink, one.len(), &mut Vec::new());
        assert_eq!(nan, Err(fork::Event), "{at}");
        assert_eq!(fork.take_shade_marks(), 0, "{at}");
    }
}

/// The pixels of a piece that a link converts in one call have the values, quirks, marks and events
/// of [`fork::ImageFork::shade`] one by one, and leave the converter the counts and the last colour
/// of [`Converter::convert_shade`]; with repeats, also from one call of the link to the next, and a
/// number that is none among them.
#[test]
fn runs_equal_single_colours() {
    let (doc, inks, spaces) = page_inks("");
    let plates = crate::planes(&inks, &Limits::default()).unwrap();
    let screen = Options {
        profiles: Profiles::builtin()
            .with_output(&testing::recipe(testing::SRGB).bytes().unwrap().into()),
        ..Options::default()
    };
    let page_wide = Options::default();
    for (name, n, options, group, run) in [
        ("Rgb", 3, &page_wide, None, true),
        ("Press", 4, &page_wide, None, true),
        ("Rgb", 3, &page_wide, Some("Group"), true),
        ("Cmyk", 4, &screen, None, true),
        ("Tint", 1, &screen, None, true),
        ("Pair", 2, &screen, None, true),
        // Its colours leave marks.
        ("GrayIcc", 1, &page_wide, None, false),
    ] {
        let at = format!("{name}, {group:?}");
        let space = space(&spaces, name);
        let first = vec![0.25; n];
        let intent = group.map_or(INTENT, |_| Intent::Perceptual);
        let mut one = vec![0; plates.count()];
        let [mut c, mut alone] = [(); 2].map(|()| {
            let mut c = Converter::new(&doc, &plates, options).unwrap();
            if let Some(group) = group {
                into_group(&mut c, self::space(&spaces, group));
            }
            c.convert_shade(space, &first, intent, &mut one).unwrap();
            c
        });
        let fork = c.shade_fork(space, &first, intent, 1 << 18);
        let mut fork = fork.unwrap_or_else(|| panic!("{at}: no fork"));
        assert_eq!(fork.run.is_some(), run, "{at}");
        let mut single = fork.clone();
        // 700 pixels in pairs of one colour, the second and the third call of the link with a pair
        // across their border; the first colour is the converter's last.
        let colour = |i: usize| -> Vec<f32> {
            let i = i.div_ceil(2);
            (0..n)
                .map(|k| 0.25 + ((i * (7 + 30 * k)) % 211) as f32 / 260.0)
                .collect()
        };
        let good: Vec<Vec<f32>> = (0..700).map(colour).collect();
        let mut bad = good.clone();
        bad[300][0] = f32::NAN;
        let mut ink = Ink::default();
        let mut events = 0;
        for piece in [&good, &bad, &good] {
            let (mut own, mut told) = (Vec::new(), Vec::new());
            let event = piece.iter().any(|colour| {
                let result = fork.shade_to(colour, &mut ink, one.len(), &mut own);
                told.push(fork.tint_quirks().to_vec());
                result.is_err()
            }) || fork.shade_end(one.len(), &mut own).is_err();
            let (mut wanted, mut quirks) = (Vec::new(), Vec::new());
            let wants = piece.iter().any(|colour| {
                let result = single.shade(colour, &mut ink);
                quirks.push(single.tint_quirks().to_vec());
                wanted.extend(&ink.values);
                result.is_err()
            });
            assert_eq!(event, wants, "{at}");
            let marks = (fork.take_shade_marks(), single.take_shade_marks());
            let tints = fork.take_tints();
            single.take_tints();
            if event {
                events += 1;
                continue;
            }
            assert_eq!((own == wanted, told), (true, quirks), "{at}");
            assert_eq!(marks.0, marks.1, "{at}");
            c.add_tints(space, tints).unwrap();
            for colour in piece {
                alone
                    .convert_shade(space, colour, intent, &mut one)
                    .unwrap();
            }
            // The record of the last colour: its values without a call.
            let mut last = vec![0; one.len()];
            (c.convert_shade(space, &piece[699], intent, &mut last)).unwrap();
            assert_eq!(last, one, "{at}");
            assert_eq!(c.spent().function_ops, alone.spent().function_ops, "{at}");
        }
        // A tint that is no number is 0; a leaf has a note for it.
        let tint = ["Tint", "Pair"].contains(&name);
        assert_eq!(events, u32::from(!tint), "{at}");
    }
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
