//! Colour keys of a run: `Options::overrides` and `Converter::set_kind`.
//!
//!
//! Every test is the relation of the rule of a kind: an object of the kind gets the values of a run
//! whose page-wide output profile, intent, `bpc` or black mode is the value of the kind, and an
//! object of another kind (or of none) gets the values of the plain run. The three runs are three
//! converters; the run with the keys paints the same colour space object under the kinds in turn,
//! so a value kept from another kind would show.

mod common;

use std::sync::Arc;

use common::cells::{GREY, ISOCOATED, PSO, SRGB, bytes};
use common::open;
use ifpdf_color::{
    Converter, Error, Intent, KeepBlack, KeepCmyk, Kind, Options, Overrides, Painted, Profiles,
    planes,
};
use ifpdf_content::{ColorSpace, Interpreter};

const RELATIVE: Intent = Intent::RelativeColorimetric;

/// A converter of a one-fill page with `options`.
fn with<T>(options: &Options, run: impl FnOnce(&mut Converter<'_>) -> T) -> Result<T, Error> {
    let doc = open(bytes("0 g 0 0 1 1 re f"));
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("page");
    let inks = interpreter.inks(&page).expect("inks");
    let planes = planes(&inks.inks, &options.limits)?;
    let mut converter = Converter::new(&doc, &planes, options)?;
    Ok(run(&mut converter))
}

fn profiles(cmyk: &'static [u8], output: &'static [u8]) -> Arc<Profiles> {
    Arc::new(Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(cmyk),
        Arc::from(output),
    ))
}

fn options(profiles: Arc<Profiles>) -> Options {
    Options {
        profiles,
        ..Options::default()
    }
}

fn keyed(base: &Options, set: impl FnOnce(&mut Overrides)) -> Options {
    let mut overrides = Overrides::default();
    set(&mut overrides);
    Options {
        overrides: Some(Arc::new(overrides)),
        ..base.clone()
    }
}

struct Colour {
    space: Arc<ColorSpace>,
    components: &'static [f32],
}

fn colours() -> Vec<Colour> {
    let of = |space, components| Colour {
        space: Arc::new(space),
        components,
    };
    vec![
        of(ColorSpace::DeviceRGB, &[0.1, 0.9, 0.2]),
        of(ColorSpace::DeviceRGB, &[0.05, 0.05, 0.05]),
        of(ColorSpace::DeviceCMYK, &[0.2, 0.7, 0.1, 0.3]),
        of(ColorSpace::DeviceCMYK, &[0.0, 0.0, 0.0, 0.5]),
        of(ColorSpace::DeviceGray, &[0.5]),
    ]
}

fn values(converter: &mut Converter<'_>, colour: &Colour, intent: Intent) -> [u16; 4] {
    let mut out = [0u16; 4];
    // A paint colour, as the colour of a painted object: the own black modes act on it.
    let painted = converter
        .convert_paint(&colour.space, colour.components, intent, &mut out)
        .expect("convert");
    assert_eq!(painted, Painted::Ink);
    out
}

/// All colours at `intent` with a plain converter of `options`.
fn plain(options: &Options, intent: Intent) -> Vec<[u16; 4]> {
    with(options, |converter| {
        colours()
            .iter()
            .map(|colour| values(converter, colour, intent))
            .collect()
    })
    .expect("converter")
}

/// The relation of a kind for one key: with `key` set for a kind, the objects of the kind
/// equal `wide` (the page-wide run with the value of the kind) and all other objects equal
/// `base`; the colours at `differ` tell the two runs apart.
fn kind_relation(
    base: &Options,
    key: impl Fn(&mut Overrides, Kind),
    wide: &[[u16; 4]],
    differ: &[usize],
) {
    let plain_run = plain(base, RELATIVE);
    for &at in differ {
        assert_ne!(wide[at], plain_run[at], "colour {at}: the key acts");
    }
    for kind in Kind::ALL {
        let options = keyed(base, |overrides| key(overrides, kind));
        with(&options, |converter| {
            let colours = colours();
            // The same space objects under every kind in turn, the kind of the key twice.
            let order = [Some(kind), None, Some(kind)]
                .into_iter()
                .chain(Kind::ALL.map(Some));
            for now in order {
                converter.set_kind(now);
                for (at, colour) in colours.iter().enumerate() {
                    let want = if now == Some(kind) { wide } else { &plain_run };
                    assert_eq!(
                        values(converter, colour, RELATIVE),
                        want[at],
                        "key of {kind:?}, object of {now:?}, colour {at}"
                    );
                }
            }
        })
        .expect("converter");
    }
}

/// The output profile of a kind: the values of a run whose output profile it is; DeviceRGB
/// and DeviceCMYK (no longer the identity) differ from the plain run.
#[test]
fn kind_profile_gives_the_values_of_a_run_with_that_output_profile() {
    let base = options(profiles(ISOCOATED, ISOCOATED));
    let wide = plain(&options(profiles(ISOCOATED, PSO)), RELATIVE);
    kind_relation(
        &base,
        |overrides, kind| overrides.kind_mut(kind).output = Some(Arc::from(PSO)),
        &wide,
        &[0, 2],
    );
}

/// A kind profile byte-equal to the DeviceCMYK profile: DeviceCMYK of the kind is the
/// identity, as in the page-wide run, while the plain run converts it.
#[test]
fn kind_profile_equal_to_the_cmyk_profile_is_the_identity() {
    let base = options(profiles(PSO, ISOCOATED));
    let wide = plain(&options(profiles(PSO, PSO)), RELATIVE);
    // Identity: the components themselves, in sixteen bits.
    for (value, component) in wide[2].iter().zip(colours()[2].components) {
        assert!(value.abs_diff((component * 65535.0).round() as u16) <= 1);
    }
    kind_relation(
        &base,
        |overrides, kind| overrides.kind_mut(kind).output = Some(Arc::from(PSO)),
        &wide,
        &[2],
    );
}

/// Black point compensation and the black mode of a kind: the values of the page-wide run
/// with them.
#[test]
fn kind_bpc_and_keep_give_the_values_of_the_page_wide_run() {
    //
    //
    let base = Options {
        bpc: true,
        ..options(profiles(PSO, ISOCOATED))
    };
    let no_bpc = Options {
        bpc: false,
        ..base.clone()
    };
    kind_relation(
        &base,
        |overrides, kind| overrides.kind_mut(kind).bpc = Some(false),
        &plain(&no_bpc, RELATIVE),
        &[1],
    );
    // `KeepBlack` is built with the update syntax outside its crate (fields will be added).
    #[allow(clippy::needless_update)]
    let k_only = Options {
        keep_black: KeepBlack {
            cmyk: KeepCmyk::LcmsKOnly,
            ..KeepBlack::OFF
        },
        ..base.clone()
    };
    kind_relation(
        &base,
        |overrides, kind| overrides.kind_mut(kind).keep = Some(KeepCmyk::LcmsKOnly),
        &plain(&k_only, RELATIVE),
        &[3],
    );
}

/// An own black mode (`KeepCmyk::KOnly` keeps a colour of K alone on the K plate, by a correction
/// of the paint colour and not by the link) follows the rule of a kind too: as the mode of a kind
/// it gives the objects of the kind the values of the page-wide run with it, and a page-wide own
/// mode does not reach the objects of a kind whose mode is `Off`.
#[test]
fn kind_own_black_mode_gives_the_values_of_the_page_wide_run() {
    let base = options(profiles(PSO, ISOCOATED));
    #[allow(clippy::needless_update)]
    let own = Options {
        keep_black: KeepBlack {
            cmyk: KeepCmyk::KOnly,
            ..KeepBlack::OFF
        },
        ..base.clone()
    };
    // Colour 3 is `0 0 0 0.5 k`: K alone under the mode, four inks through the link.
    let kept = plain(&own, RELATIVE);
    assert_eq!(kept[3][..3], [0, 0, 0]);
    kind_relation(
        &base,
        |overrides, kind| overrides.kind_mut(kind).keep = Some(KeepCmyk::KOnly),
        &kept,
        &[3],
    );
    kind_relation(
        &own,
        |overrides, kind| overrides.kind_mut(kind).keep = Some(KeepCmyk::Off),
        &plain(&base, RELATIVE),
        &[3],
    );
}

/// The intent of a kind replaces the intent of the page for the objects of the kind.
#[test]
fn kind_intent_gives_the_values_of_that_intent() {
    let base = options(profiles(ISOCOATED, ISOCOATED));
    kind_relation(
        &base,
        |overrides, kind| overrides.kind_mut(kind).intent = Some(Intent::Perceptual),
        &plain(&base, Intent::Perceptual),
        &[0],
    );
}

/// The page-wide intent key replaces the intent of the page for every object, and the
/// intent of a kind is stronger.
#[test]
fn page_intent_key_replaces_the_intent_and_the_kind_is_stronger() {
    let base = options(profiles(ISOCOATED, ISOCOATED));
    let absolute = plain(&base, Intent::AbsoluteColorimetric);
    let perceptual = plain(&base, Intent::Perceptual);
    assert_ne!(absolute[0], plain(&base, RELATIVE)[0]);
    assert_ne!(absolute[0], perceptual[0]);
    let options = keyed(&base, |overrides| {
        overrides.intent = Some(Intent::AbsoluteColorimetric);
        overrides.kind_mut(Kind::Vector).intent = Some(Intent::Perceptual);
    });
    with(&options, |converter| {
        let colours = colours();
        for (now, want) in [
            (None, &absolute),
            (Some(Kind::Vector), &perceptual),
            (Some(Kind::Text), &absolute),
            (Some(Kind::Image), &absolute),
        ] {
            converter.set_kind(now);
            for (at, colour) in colours.iter().enumerate() {
                // The page names Relative and Saturation: neither is taken.
                for page in [RELATIVE, Intent::Saturation] {
                    assert_eq!(
                        values(converter, colour, page),
                        want[at],
                        "object of {now:?}, colour {at}"
                    );
                }
            }
        }
    })
    .expect("converter");
}

/// Keys with no value, and a kind without keys: the plain run.
#[test]
fn empty_keys_change_nothing() {
    let base = options(profiles(PSO, ISOCOATED));
    let plain_run = plain(&base, RELATIVE);
    with(&keyed(&base, |_| {}), |converter| {
        let colours = colours();
        for now in Kind::ALL.map(Some) {
            converter.set_kind(now);
            for (at, colour) in colours.iter().enumerate() {
                assert_eq!(values(converter, colour, RELATIVE), plain_run[at]);
            }
        }
    })
    .expect("converter");
}

/// An output profile of a kind with another colour model than the output profile: an
/// error of the converter, not a wrong plate.
#[test]
fn kind_profile_of_another_model_is_an_error() {
    let base = options(profiles(ISOCOATED, ISOCOATED));
    let options = keyed(&base, |overrides| {
        overrides.kind_mut(Kind::Image).output = Some(Arc::from(SRGB));
    });
    assert!(matches!(with(&options, |_| ()), Err(Error::Profile(_))));
}

fn proofed(profiles: Arc<Profiles>, proof: &'static [u8]) -> Options {
    keyed(&options(profiles), |overrides| {
        overrides.proof = Some(Arc::from(proof));
    })
}

/// A proof profile (item 6) with no kind set: DeviceCMYK equal to the output profile is no longer
/// the identity; a source byte-equal to the proof (DeviceRGB under an sRGB proof) and DeviceGray go
/// as without the key.
#[test]
fn proof_changes_the_cmyk_identity_and_skips_its_own_source_and_gray() {
    let base = options(profiles(ISOCOATED, ISOCOATED));
    let plain_run = plain(&base, RELATIVE);
    let run = plain(&proofed(profiles(ISOCOATED, ISOCOATED), SRGB), RELATIVE);
    assert_eq!(run[0], plain_run[0], "DeviceRGB, S = R");
    assert_eq!(run[1], plain_run[1], "DeviceRGB, S = R");
    assert_ne!(run[2], plain_run[2], "DeviceCMYK, S = D");
    assert_ne!(run[3], plain_run[3], "DeviceCMYK, S = D");
    assert_eq!(run[4], plain_run[4], "DeviceGray");
    // The proof equal to the DeviceCMYK profile: the identity again; DeviceRGB changes.
    let run = plain(
        &proofed(profiles(ISOCOATED, ISOCOATED), ISOCOATED),
        RELATIVE,
    );
    assert_ne!(run[0], plain_run[0], "DeviceRGB under a CMYK proof");
    assert_eq!(run[2], plain_run[2], "DeviceCMYK, S = R = D");
    assert_eq!(run[4], plain_run[4], "DeviceGray");
}

/// The proof is one for every kind (item 6): with a proof and the output profile of a kind, an
/// object of the kind equals the proofed run whose output profile is that of the kind, and the
/// others the proofed run with the page-wide output (`e_proof_vprof`).
#[test]
fn proof_with_a_kind_profile_is_the_proofed_run_with_that_output() {
    let base = proofed(profiles(ISOCOATED, ISOCOATED), SRGB);
    let wide = plain(&proofed(profiles(ISOCOATED, PSO), SRGB), RELATIVE);
    kind_relation(
        &base,
        |overrides, kind| {
            overrides.proof = Some(Arc::from(SRGB));
            overrides.kind_mut(kind).output = Some(Arc::from(PSO));
        },
        &wide,
        &[0, 2],
    );
}

/// A proof profile that is no ICC profile: an error of the converter.
#[test]
fn proof_that_cannot_be_read_is_an_error() {
    let options = proofed(profiles(ISOCOATED, ISOCOATED), b"not a profile");
    assert!(matches!(with(&options, |_| ()), Err(Error::Profile(_))));
}

/// The texts of the `render.profile` warnings of a converter with `options`.
fn damaged(options: &Options) -> Vec<String> {
    let doc = open(bytes("0 g 0 0 1 1 re f"));
    let converter = Converter::new(&doc, &Default::default(), options).expect("converter");
    let warnings = converter.finish().warnings.into_iter();
    let told = warnings.filter(|warning| warning.code == "render.profile");
    told.map(|warning| warning.text).collect()
}

/// A damaged profile of the options is told once, by the first place that holds its bytes,
/// those of the overrides too; the sound set gives nothing.
#[test]
fn damaged_profiles_of_the_options_are_told_once_each() {
    let cut = |bytes: &'static [u8], less: usize| &bytes[..bytes.len() - less];
    let output = cut(ISOCOATED, 4);
    let base = options(profiles(output, output));
    let options = keyed(&base, |overrides| {
        overrides.proof = Some(Arc::from(cut(ISOCOATED, 8)));
        overrides.kind_mut(Kind::Vector).output = Some(Arc::from(cut(ISOCOATED, 12)));
    });
    let told = damaged(&options);
    let slots = ["output", "proof", "vector output"];
    assert_eq!(told.len(), slots.len(), "{told:?}");
    for (text, slot) in told.iter().zip(slots) {
        let start = format!("the {slot} profile is damaged, ");
        assert!(text.starts_with(&start), "{text}");
    }
    assert_eq!(damaged(&Options::default()), [""; 0]);
}

// ---- the device link ------------------------------------

fn link_bytes(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-separate/tests/data")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn device_link(name: &str) -> ifpdf_color::DeviceLink {
    ifpdf_color::DeviceLink::new(&link_bytes(name), &ifpdf_color::Limits::default()).expect(name)
}

/// The swap link (`link_swap.icc`: output = input with C and M exchanged) exchanges the
/// two planes exactly and leaves Y and K, on every 8-bit and every 16-bit value: the way
/// of a sample to the link and back loses nothing.
#[test]
fn device_link_swap_is_exact_on_plate_values() {
    let link = device_link("link_swap.icc");
    let eight: Vec<u8> = (0..=255).collect();
    let (mut c, mut m) = (
        eight.clone(),
        eight.iter().rev().copied().collect::<Vec<u8>>(),
    );
    let (mut y, mut k) = (vec![7u8; 256], eight.clone());
    let before = [c.clone(), m.clone(), y.clone(), k.clone()];
    link.apply::<u8>([&mut c, &mut m, &mut y, &mut k]).unwrap();
    assert!([m, c, y, k] == before);

    let sixteen: Vec<u16> = (0..=u16::MAX).collect();
    let (mut c, mut m) = (
        sixteen.clone(),
        sixteen.iter().rev().copied().collect::<Vec<u16>>(),
    );
    let (mut y, mut k) = (vec![514u16; sixteen.len()], sixteen.clone());
    let before = [c.clone(), m.clone(), y.clone(), k.clone()];
    link.apply::<u16>([&mut c, &mut m, &mut y, &mut k]).unwrap();
    assert!([m, c, y, k] == before);
}

/// A pixel without ink is not sent through the link: the tint link (`link_tint.icc`) maps
/// (0, 0, 0, 0) to Y 51 of 255, and the pixel stays 0; a pixel with ink gets the values
/// of the link (C squared, Y = 51 + 0.8 y, M and K as they are).
#[test]
fn device_link_leaves_the_pixel_without_ink() {
    let link = device_link("link_tint.icc");
    let (mut c, mut m, mut y, mut k) = (
        vec![0u8, 255, 0, 0],
        vec![0u8, 0, 255, 0],
        vec![0u8, 0, 0, 0],
        vec![0u8, 0, 0, 255],
    );
    link.apply::<u8>([&mut c, &mut m, &mut y, &mut k]).unwrap();
    assert_eq!([c[0], m[0], y[0], k[0]], [0, 0, 0, 0]);
    assert_eq!([c[1], m[1], y[1], k[1]], [255, 0, 51, 0]);
    assert_eq!([c[2], m[2], y[2], k[2]], [0, 255, 51, 0]);
    assert_eq!([c[3], m[3], y[3], k[3]], [0, 0, 51, 255]);
    // The same input, the same output; the 16-bit pixel without ink stays too.
    let mut planes = [
        vec![0u16, 65_535],
        vec![0u16, 0],
        vec![0u16, 0],
        vec![0u16, 0],
    ];
    let [c, m, y, k] = &mut planes;
    link.apply::<u16>([c, m, y, k]).unwrap();
    assert_eq!(
        [planes[0][0], planes[1][0], planes[2][0], planes[3][0]],
        [0; 4]
    );
    assert_eq!(planes[0][1], 65_535);
    assert_eq!(ifpdf_color::quant::eight(planes[2][1]), 51);
}

/// A profile that is not a CMYK → CMYK link is refused: an output profile by its class,
/// broken bytes as no profile; planes of different lengths are an error, not a panic.
#[test]
fn device_link_refuses_other_profiles() {
    use ifpdf_color::{DeviceLink, DeviceLinkError, Limits};
    let limits = Limits::default();
    assert_eq!(
        DeviceLink::new(ISOCOATED, &limits).unwrap_err(),
        DeviceLinkError::Class
    );
    assert_eq!(
        DeviceLink::new(SRGB, &limits).unwrap_err(),
        DeviceLinkError::Class
    );
    // The header of the link with RGB as its output side: bytes 20–23 (ICC.1:2022, 7.2.7).
    let mut rgb = link_bytes("link_swap.icc");
    rgb[20..24].copy_from_slice(b"RGB ");
    assert!(matches!(
        DeviceLink::new(&rgb, &limits),
        Err(DeviceLinkError::Space | DeviceLinkError::Profile(_))
    ));
    let cut = &link_bytes("link_swap.icc")[..200];
    assert!(matches!(
        DeviceLink::new(cut, &limits),
        Err(DeviceLinkError::Profile(_) | DeviceLinkError::Transform(_))
    ));
    let small = Limits {
        profile_bytes: 100,
        ..limits
    };
    assert!(matches!(
        DeviceLink::new(&link_bytes("link_swap.icc"), &small),
        Err(DeviceLinkError::Profile(_))
    ));
    let link = device_link("link_swap.icc");
    let (mut a, mut b) = (vec![1u8; 4], vec![1u8; 3]);
    let (mut c, mut d) = (vec![1u8; 4], vec![1u8; 4]);
    assert!(link.apply::<u8>([&mut a, &mut b, &mut c, &mut d]).is_err());
}
