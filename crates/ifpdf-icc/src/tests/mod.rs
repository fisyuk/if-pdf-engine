//! Unit tests of `ifpdf-icc`. The inputs are built by the test; the profiles —
//! `tests/fixtures/icc`.

mod bpc;
mod damage;
mod elements;
mod golden;
mod inks;
mod kpreserve;
#[path = "../../tests/common/inks.rs"]
mod made;
mod robust;
mod threads;

use std::fs;
use std::path::Path;

use crate::{Intent, Limits, Model, Options, Precalc, Profile, Transform, ffi};

/// A profile from the fixtures or the built-in one.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Prof {
    File(&'static str),
    Lab,
}

pub(crate) const SRGB: Prof = Prof::File("sRGB.icc");
pub(crate) const SGREY: Prof = Prof::File("sGrey-v4.icc");
pub(crate) const FOGRA39: Prof = Prof::File("ISOcoated_v2_bas.ICC");
pub(crate) const PSO: Prof = Prof::File("PSO_Uncoated_ISO12647_bas.ICC");

pub(crate) fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/icc")
        .join(name);
    fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub(crate) fn profile(prof: Prof) -> Profile {
    match prof {
        Prof::File(name) => Profile::from_bytes(&fixture(name), &Limits::default()).unwrap(),
        Prof::Lab => Profile::lab_d50(),
    }
}

/// An A4 pair: name, source and destination with models.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pair {
    pub name: &'static str,
    pub src: Prof,
    pub src_model: Model,
    pub dst: Prof,
    pub dst_model: Model,
}

const fn pair(name: &'static str, src: Prof, sm: Model, dst: Prof, dm: Model) -> Pair {
    Pair {
        name,
        src,
        src_model: sm,
        dst,
        dst_model: dm,
    }
}

/// The A4 pairs: sRGB.icc↔FOGRA39, FOGRA39→FOGRA39, PSO_Uncoated↔FOGRA39, Lab D50↔FOGRA39,
/// sGrey-v4→FOGRA39, sRGB.icc→Lab D50.
pub(crate) const PAIRS: [Pair; 9] = [
    pair("srgb-fogra39", SRGB, Model::Rgb, FOGRA39, Model::Cmyk),
    pair("fogra39-srgb", FOGRA39, Model::Cmyk, SRGB, Model::Rgb),
    pair(
        "fogra39-fogra39",
        FOGRA39,
        Model::Cmyk,
        FOGRA39,
        Model::Cmyk,
    ),
    pair("pso-fogra39", PSO, Model::Cmyk, FOGRA39, Model::Cmyk),
    pair("fogra39-pso", FOGRA39, Model::Cmyk, PSO, Model::Cmyk),
    pair("lab-fogra39", Prof::Lab, Model::Lab, FOGRA39, Model::Cmyk),
    pair("fogra39-lab", FOGRA39, Model::Cmyk, Prof::Lab, Model::Lab),
    pair("sgrey-fogra39", SGREY, Model::Gray, FOGRA39, Model::Cmyk),
    pair("srgb-lab", SRGB, Model::Rgb, Prof::Lab, Model::Lab),
];

pub(crate) const INTENTS: [Intent; 4] = [
    Intent::Perceptual,
    Intent::RelativeColorimetric,
    Intent::Saturation,
    Intent::AbsoluteColorimetric,
];

/// The A4 flag sets: `Default`, `Default`+BPC, `High`, `High`+BPC.
pub(crate) const FLAG_SETS: [(Precalc, bool); 4] = [
    (Precalc::Default, false),
    (Precalc::Default, true),
    (Precalc::High, false),
    (Precalc::High, true),
];

pub(crate) fn options(intent: Intent, (precalc, bpc): (Precalc, bool)) -> Options {
    Options {
        intent,
        black_point_compensation: bpc,
        precalc,
    }
}

/// `bytes` with every tag named in `drop` renamed to a private signature, and the element of the
/// tag `cut`, if any, cut after 60 bytes at the end of the profile (ICC.1:2022 7.3: signature,
/// offset, size): lcms2 reads a table by its own header, so a shorter size alone cuts nothing.
fn retagged(bytes: &[u8], drop: &[&[u8; 4]], cut: Option<&[u8; 4]>) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let count = word(128);
    for entry in out[132..132 + 12 * count].as_chunks_mut::<12>().0 {
        if drop.iter().any(|tag| entry[..4] == tag[..]) {
            // A signature of no tag, each its own: lcms2 takes no profile with one twice.
            entry[..3].copy_from_slice(b"zzz");
        }
        if cut.is_some_and(|tag| entry[..4] == tag[..]) {
            entry[4..8].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
            entry[8..].copy_from_slice(&60u32.to_be_bytes());
        }
    }
    let kept = (0..count)
        .map(|i| 132 + 12 * i)
        .find(|&at| cut.is_some_and(|tag| bytes[at..at + 4] == tag[..]));
    if let Some(at) = kept {
        out.extend_from_slice(&bytes[word(at + 4)..word(at + 4) + 60]);
        let size = out.len() as u32;
        out[..4].copy_from_slice(&size.to_be_bytes());
    }
    out
}

/// The "from CIE" side is there when Lab → profile builds, by a matrix, a gray curve or tables,
/// whatever intent the tables are of; a missing part or a tag cut short leaves none.
#[test]
fn from_cie_is_a_link_that_builds() {
    let (srgb, grey) = (fixture("sRGB.icc"), fixture("sGrey-v4.icc"));
    let iso = fixture("ISOcoated_v2_bas.ICC");
    let cases: [(&str, Vec<u8>, bool); 7] = [
        ("matrix", srgb.clone(), true),
        ("gray curve", grey, true),
        ("tables", iso.clone(), true),
        (
            "B2A1 alone",
            retagged(&iso, &[b"B2A0", b"B2A2"], None),
            true,
        ),
        ("no bTRC", retagged(&srgb, &[b"bTRC"], None), false),
        (
            "no B2A",
            retagged(&iso, &[b"B2A0", b"B2A1", b"B2A2"], None),
            false,
        ),
        (
            "B2A0 cut",
            retagged(&iso, &[b"B2A1", b"B2A2"], Some(b"B2A0")),
            false,
        ),
    ];
    for (name, bytes, expected) in cases {
        let profile = Profile::from_bytes(&bytes, &Limits::default()).unwrap();
        let has = profile.has_from_cie(&Limits::default()).unwrap();
        assert_eq!(has, expected, "{name}");
    }
}

/// An xorshift64 generator with the seed in the test.
pub(crate) struct XorShift(pub u64);

impl XorShift {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// All combinations of `steps` levels per channel on the 16-bit scale.
fn grid(channels: usize, steps: u32) -> Vec<u16> {
    let level = |i: u32| u16::try_from((i * 65535 + (steps - 1) / 2) / (steps - 1)).unwrap();
    let total = (steps as usize).pow(u32::try_from(channels).unwrap());
    let mut out = Vec::with_capacity(total * channels);
    for n in 0..total {
        let mut rest = n;
        let mut pixel = vec![0u16; channels];
        for slot in pixel.iter_mut().rev() {
            *slot = level(u32::try_from(rest % steps as usize).unwrap());
            rest /= steps as usize;
        }
        out.extend(pixel);
    }
    out
}

/// The A4 input: a grid (CMYK — 18 values per channel, RGB and Lab — 52, gray — all 256) and 20,000
/// random xorshift pixels.
pub(crate) fn input(model: Model) -> Vec<u16> {
    let mut out = match model {
        Model::Gray => (0u16..=255).map(|v| v * 257).collect(),
        Model::Rgb | Model::Lab => grid(3, 52),
        Model::Cmyk => grid(4, 18),
    };
    let mut rng = XorShift(0x5EED_1C00_0000_0023);
    for _ in 0..20_000 * model.channels() {
        out.push((rng.next() >> 48) as u16);
    }
    out
}

/// The facade output.
pub(crate) fn run(pair: &Pair, options: &Options, limits: &Limits, input: &[u16]) -> Vec<u16> {
    let t = Transform::new(
        &profile(pair.src),
        pair.src_model,
        &profile(pair.dst),
        pair.dst_model,
        options,
        limits,
    )
    .unwrap_or_else(|e| panic!("{}: {e}", pair.name));
    let mut out = vec![0u16; input.len() / pair.src_model.channels() * pair.dst_model.channels()];
    t.apply(input, &mut out).unwrap();
    out
}

#[test]
fn library_reports_upstream() {
    let upstream = crate::vendor_check::read_upstream(&crate::vendor_check::vendor_dir()).unwrap();
    let lib = crate::library();
    assert_eq!(lib.name, upstream.formula);
    assert_eq!(lib.version, upstream.version);
    assert_eq!((lib.name, lib.version), ("little-cms2", "2.19.1"));
}

/// `LCMS_VERSION` of the bundled `lcms2.h` equals the `UPSTREAM` version without the fix number:
/// 2.19.1 → 2190.
#[test]
fn lcms_version_matches_upstream() {
    let upstream = crate::vendor_check::read_upstream(&crate::vendor_check::vendor_dir()).unwrap();
    let mut parts = upstream
        .version
        .split('.')
        .map(|p| p.parse::<i32>().unwrap());
    let major = parts.next().unwrap();
    let minor = parts.next().unwrap();
    assert_eq!(
        ffi::lcms_version(),
        major * 1000 + minor * 10,
        "version {}",
        upstream.version
    );
}

/// The header of the built-in Lab D50 in the facade equals what lcms2 reads.
#[test]
fn lab_d50_header_matches_lcms2() {
    let info = ffi::profile_info(ffi::Source::LabD50, 1 << 20).unwrap();
    assert_eq!(crate::Header::from_info(&info), crate::LAB_D50_HEADER);
}

#[test]
fn profile_header_fields() {
    let fogra = profile(FOGRA39);
    assert_eq!(fogra.color_space(), crate::ColorSpace::Cmyk);
    assert_eq!(fogra.pcs(), crate::ColorSpace::Lab);
    assert_eq!(fogra.class(), crate::Class::Output);
    assert_eq!(fogra.channels(), Some(4));
    let grey = profile(SGREY);
    assert_eq!(grey.color_space(), crate::ColorSpace::Gray);
    assert_eq!(grey.channels(), Some(1));
    let srgb = profile(SRGB);
    assert_eq!(srgb.color_space(), crate::ColorSpace::Rgb);
    assert_eq!(srgb.class(), crate::Class::Display);
}

/// A7: `Profile::memory()` — the bytes plus the header; for a built-in one — the header.
#[test]
fn profile_memory() {
    let header = std::mem::size_of::<crate::Header>();
    assert_eq!(profile(FOGRA39).memory(), 1_052_608 + header);
    assert_eq!(Profile::lab_d50().memory(), header);
}
