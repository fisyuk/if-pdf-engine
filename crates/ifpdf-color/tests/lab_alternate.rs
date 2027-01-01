//! An ICCBased space with a Lab profile as an alternate and as an Indexed base, and an ink with
//! its own plate whose alternate is of a kind that is not ready (part 2).
//!
//! - `icc_lab_is_the_lab_space` — a Separation, DeviceN and NChannel through the alternate, an
//!   Indexed fill and a spot ink equivalent with an ICCBased alternate or base on a generated Lab
//!   identity profile (ICC.1:2010 §6.3.4.2 Lab encoding; a v4 `lutAtoBType` with a CLUT and one
//!   with a matrix) give the values of the same page with a `/Lab` D50 space of the Lab range of
//!   the profile (ISO 32000-2 §8.6.5.5, Table 68), whatever the `/Range`: absent, or narrow, wide
//!   or reversed — broken input (Table 65 'shall match'), read with the Lab range of the profile
//!   and a `pdf.content` note.
//! - `range_is_the_profile_range` — with a v2 `lut16Type` profile as well: no `/Range`, the
//!   explicit Lab range of the profile, [0 1 0 1 0 1] and an L\* range of [0, 50] read alike, the
//!   last two with the note.
//! - `own_plate_does_not_wait_for_the_alternate` — an ink with its own plate is painted on it as
//!   with a DeviceCMYK alternate (ISO 32000-2 §8.6.6.4: the alternate is not used); only its
//!   equivalent is lost, with a `pdf.content` note; an ink without a plate still refuses.
//! - `entry_of_a_lab_base_goes_into_its_ranges` — an Indexed entry over a Lab `/Alternate` and over
//!   a Lab space with reversed pairs.
//!
//! Catches: an ICCBased Lab alternate or base refused, or read in [0, 1] or in a `/Range` that
//! does not match the profile, or such a `/Range` read silently; a page refused for an alternate
//! its plates do not use.
mod common;

use std::collections::BTreeMap;

use common::cells::{Cell, cell_of, equivalents_of, options};
use common::{file, stream};
use ifpdf_color::{Equivalent, Painted, Profiles, Reading};

/// An ICC header of 128 bytes: class `spac`, data space and PCS `Lab `, D50, `version`.
fn header(size: usize, version: u32, tags: usize) -> Vec<u8> {
    let mut out = (size as u32).to_be_bytes().to_vec();
    out.extend([0u8; 4]);
    out.extend(version.to_be_bytes());
    out.extend(b"spacLab Lab ");
    out.extend([0u8; 12]);
    out.extend(b"acsp");
    out.extend([0u8; 16 + 8 + 4]);
    out.extend(d50());
    out.extend([0u8; 4 + 44]);
    assert_eq!(out.len(), 128);
    out.extend((tags as u32).to_be_bytes());
    out
}

fn s15(v: f64) -> [u8; 4] {
    ((v * 65536.0).round() as i32).to_be_bytes()
}

fn d50() -> Vec<u8> {
    [0.9642, 1.0, 0.8249].iter().flat_map(|&v| s15(v)).collect()
}

/// A profile of the tags `tags` (ICC.1:2010 §7.3).
fn profile(version: u32, tags: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let offset = 128 + 4 + 12 * tags.len();
    let mut table = Vec::new();
    let mut body = Vec::new();
    for (sig, data) in tags {
        table.extend(*sig);
        table.extend(((offset + body.len()) as u32).to_be_bytes());
        table.extend((data.len() as u32).to_be_bytes());
        body.extend(data);
        body.resize(body.len().div_ceil(4) * 4, 0);
    }
    let mut out = header(offset + body.len(), version, tags.len());
    out.extend(table);
    out.extend(body);
    out
}

fn wtpt() -> Vec<u8> {
    let mut tag = b"XYZ ".to_vec();
    tag.extend([0u8; 4]);
    tag.extend(d50());
    tag
}

/// A v2 Lab identity: `A2B0` a `lut16Type` (ICC.1:2001-04 §6.5.8) of a 2-node grid.
fn lut_profile() -> Vec<u8> {
    let mut lut = b"mft2".to_vec();
    lut.extend([0u8; 4]);
    lut.extend([3u8, 3, 2, 0]);
    for r in 0..3 {
        for c in 0..3 {
            lut.extend(s15(if r == c { 1.0 } else { 0.0 }));
        }
    }
    lut.extend(2u16.to_be_bytes());
    lut.extend(2u16.to_be_bytes());
    let ends = |lut: &mut Vec<u8>| {
        for _ in 0..3 {
            lut.extend(0u16.to_be_bytes());
            lut.extend(65535u16.to_be_bytes());
        }
    };
    ends(&mut lut);
    for i in 0..8u32 {
        for k in [2u32, 1, 0] {
            lut.extend((65535 * ((i >> k) & 1) as u16).to_be_bytes());
        }
    }
    ends(&mut lut);
    profile(0x0210_0000, &[(b"wtpt", wtpt()), (b"A2B0", lut)])
}

/// An identity `curveType` (ICC.1:2010 §10.5: no entries).
fn curve() -> Vec<u8> {
    let mut c = b"curv".to_vec();
    c.extend([0u8; 8]);
    c
}

/// A v4 Lab identity: `A2B0` a `lutAtoBType` (ICC.1:2010 §10.10) of A curves, a 16-bit CLUT of
/// a 2-node grid and B curves, all identities.
fn clut_profile() -> Vec<u8> {
    let mut lut = b"mAB ".to_vec();
    lut.extend([0u8; 4]);
    lut.extend([3u8, 3, 0, 0]);
    let (b, clut, a) = (32u32, 32 + 36, 32 + 36 + 20 + 48);
    for offset in [b, 0, 0, clut, a] {
        lut.extend(offset.to_be_bytes());
    }
    (0..3).for_each(|_| lut.extend(curve()));
    let mut grid = [0u8; 16];
    grid[..3].copy_from_slice(&[2, 2, 2]);
    lut.extend(grid);
    lut.extend([2u8, 0, 0, 0]);
    for i in 0..8u32 {
        for k in [2u32, 1, 0] {
            lut.extend((65535 * ((i >> k) & 1) as u16).to_be_bytes());
        }
    }
    (0..3).for_each(|_| lut.extend(curve()));
    profile(0x0440_0000, &[(b"wtpt", wtpt()), (b"A2B0", lut)])
}

/// A v4 Lab identity: `A2B0` a `lutAtoBType` (ICC.1:2010 §10.10) of M curves, a matrix and B
/// curves, all identities.
fn matrix_profile() -> Vec<u8> {
    let mut lut = b"mAB ".to_vec();
    lut.extend([0u8; 4]);
    lut.extend([3u8, 3, 0, 0]);
    let (b, matrix, m) = (32u32, 32 + 36, 32 + 36 + 48);
    for offset in [b, matrix, m, 0, 0] {
        lut.extend(offset.to_be_bytes());
    }
    (0..3).for_each(|_| lut.extend(curve()));
    for k in 0..12 {
        lut.extend(s15(if k < 9 && k % 4 == 0 { 1.0 } else { 0.0 }));
    }
    (0..3).for_each(|_| lut.extend(curve()));
    profile(0x0440_0000, &[(b"wtpt", wtpt()), (b"A2B0", lut)])
}

/// The page `content` with the alternate or base `alternate` of the spaces: `/S` a Separation not on
/// the device, `/D` a DeviceN, `/X` an NChannel (both of names not on the device), `/T` an Indexed
/// of two entries, `/P` a Separation with its own plate. The tint functions give L* a* b* `lab`
/// at tint 1 (L* 100 at 0); the DeviceN ones L* 100 − 50·(t₁ + t₂), a* = a·t₁, b* = b·t₂.
fn page(alternate: &str, lab: [f32; 3], objects: &BTreeMap<u32, Vec<u8>>) -> Vec<u8> {
    let [l, a, b] = lab;
    let tint = format!("<< /FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [{l} {a} {b}] /N 1 >>");
    let resources = format!(
        "<< /ColorSpace << /S [/Separation /No {alternate} {tint}] /D [/DeviceN [/No /Non] \
         {alternate} 20 0 R] /X [/DeviceN [/No /Non] {alternate} 20 0 R << /Subtype /NChannel \
         >>] /T [/Indexed {alternate} 1 <0040C0FF10E0>] /P [/Separation /Spot {alternate} {tint}] \
         >> >>"
    );
    let mut objects = objects.clone();
    let program =
        format!("{{ 2 copy add 50 mul 100 exch sub 3 1 roll {b} mul exch {a} mul exch }}");
    objects.insert(
        20,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 100 -200 200 -200 200]",
            program.as_bytes(),
        ),
    );
    let f = "0 0 1 1 re f";
    let content = format!(
        "/S cs 0.3 scn {f} /S cs 1 scn {f} /D cs 0.3 0.6 scn {f} /D cs 1 1 scn {f} /X cs 0.6 \
         0.3 scn {f} /T cs 0 sc {f} /T cs 1 sc {f} /P cs 0.5 scn {f}"
    );
    file(content.as_bytes(), &resources, &objects)
}

/// A file of the page with an ICCBased alternate of `bytes` and the dictionary keys `keys`.
fn icc_page(bytes: &[u8], keys: &str, lab: [f32; 3]) -> Vec<u8> {
    let mut objects = BTreeMap::new();
    objects.insert(10, stream(&format!("/N 3{keys}"), bytes));
    page("[/ICCBased 10 0 R]", lab, &objects)
}

/// A file of the page with a `/Lab` D50 alternate of the a* and b* ranges `range`.
fn lab_page(range: &str, lab: [f32; 3]) -> Vec<u8> {
    let space = format!("[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [{range}] >>]");
    page(&space, lab, &BTreeMap::new())
}

fn run(bytes: Vec<u8>) -> (Cell, Vec<Equivalent>) {
    let options = options(Profiles::builtin(), false, Reading::Gs);
    equivalents_of(bytes, &options, &["Spot"]).expect("cell")
}

/// The values of each painting.
fn values(cell: &Cell) -> Vec<Vec<u16>> {
    cell.inks.iter().map(|ink| ink.values.clone()).collect()
}

fn has_note(cell: &Cell, text: &str) -> bool {
    cell.notes
        .warnings
        .iter()
        .any(|w| w.code == "pdf.content" && w.text.contains(text))
}

#[test]
fn icc_lab_is_the_lab_space() {
    let lab = [30.0, 150.0, -150.0];
    let (plain, plain_equivalents) = run(lab_page("-128 127 -128 127", lab));
    for (kind, bytes) in [("lut", clut_profile()), ("matrix", matrix_profile())] {
        for (case, keys, note) in [
            ("absent", "", false),
            ("narrow", " /Range [0 100 -50 50 -50 50]", true),
            ("wide", " /Range [0 100 -200 200 -200 200]", true),
            ("reversed", " /Range [0 100 127 -128 -128 127]", true),
        ] {
            let (icc, icc_equivalents) = run(icc_page(&bytes, keys, lab));
            assert!(
                icc.painted.iter().all(|&p| p == Painted::Ink),
                "{kind} {case}: {:?} {:?}",
                icc.painted,
                icc.notes
            );
            assert_eq!(icc.painted, plain.painted, "{kind} {case}");
            assert_eq!(values(&icc), values(&plain), "{kind} {case}");
            assert_eq!(icc.pixel, plain.pixel, "{kind} {case}");
            assert!(
                matches!(icc_equivalents[..], [Equivalent::Frac(_)]),
                "{kind} {case}: {icc_equivalents:?}"
            );
            assert_eq!(icc_equivalents, plain_equivalents, "{kind} {case}");
            assert!(icc.notes.skipped.is_empty(), "{kind} {case}");
            assert_eq!(has_note(&icc, NOTE), note, "{kind} {case}");
        }
    }
}

/// The note of a `/Range` that does not match a Lab profile.
const NOTE: &str = "/Range does not match the profile";

/// The v2 `lut16Type` profile too (its legacy Lab encoding, ICC.1:2010 §10.8, rounds where
/// the built-in Lab does not, so it is compared with itself).
#[test]
fn range_is_the_profile_range() {
    let lab = [80.0, 150.0, -150.0];
    for bytes in [lut_profile(), clut_profile(), matrix_profile()] {
        let (absent, absent_eq) = run(icc_page(&bytes, "", lab));
        assert!(absent.painted.iter().all(|&p| p == Painted::Ink));
        assert!(!has_note(&absent, NOTE));
        for (keys, note) in [
            (" /Range [0 100 -128 127 -128 127]", false),
            (" /Range [0 1 0 1 0 1]", true),
            (" /Range [0 50 -128 127 -128 127]", true),
        ] {
            let (cell, equivalents) = run(icc_page(&bytes, keys, lab));
            assert_eq!(values(&cell), values(&absent), "{keys}");
            assert_eq!(equivalents, absent_eq, "{keys}");
            assert_eq!(has_note(&cell, NOTE), note, "{keys}");
        }
    }
}

/// The bytes of an Indexed table go into the ranges of the base (ISO 32000-2 8.6.6.3): over the Lab
/// `/Alternate` of a profile that does not open into the `/Range` of the ICCBased space, L* too, so
/// the byte 153 of [0 50] is the fill of L* 30; over a Lab space with a white point other than D50
/// and reversed pairs into the encoding, as over the same space with the encoding as its `/Range`.
#[test]
fn entry_of_a_lab_base_goes_into_its_ranges() {
    let lab =
        |white: &str, range: &str| format!("[/Lab << /WhitePoint [{white}] /Range [{range}] >>]");
    let (d50, d65) = ("0.9642 1 0.8249", "0.9505 1 1.089");
    let encoding = "-128 127 -128 127";
    let resources = format!(
        "<< /ColorSpace << /A [/ICCBased 10 0 R] /X [/Indexed [/ICCBased 10 0 R] 0 <99805A>] \
         /R [/Indexed {} 1 <99008099FF80>] /E [/Indexed {} 1 <99008099FF80>] >> >>",
        lab(d65, "20 -20 30 -30"),
        lab(d65, encoding),
    );
    let alternate = format!(
        "/N 3 /Range [0 50 {encoding}] /Alternate {}",
        lab(d50, encoding)
    );
    let objects = BTreeMap::from([(10, stream(&alternate, b"not a profile"))]);
    let f = "0 0 1 1 re f";
    let content = format!(
        "/A cs 30 0 -38 scn {f} /X cs 0 scn {f} /R cs 0 scn {f} /R cs 1 scn {f} /E cs 0 scn {f} \
         /E cs 1 scn {f}"
    );
    let options = options(Profiles::builtin(), false, Reading::Gs);
    let bytes = file(content.as_bytes(), &resources, &objects);
    let cell = cell_of(bytes, &options).expect("cell");
    let [fill, entry, r0, r1, e0, e1] = &values(&cell)[..] else {
        panic!("{:?}", cell.painted);
    };
    // Within a quarter of a level of 255: the two paths round apart.
    let near = |a: &[u16], b: &[u16]| a.iter().zip(b).all(|(&a, &b)| a.abs_diff(b) <= 64);
    assert!(near(fill, entry), "{fill:?} and {entry:?}");
    assert_eq!((r0, r1), (e0, e1));
    assert_ne!(e0, e1);
}

/// The page of `Spot` with its own plate and `/S` not on the device, both with the alternate
/// `alternate`; `/K` a DeviceN of `Spot` and Cyan.
fn own_plate_page(alternate: &str) -> Vec<u8> {
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >>";
    let resources = format!(
        "<< /ColorSpace << /P [/Separation /Spot {alternate} {tint}] /K [/DeviceN [/Spot /Cyan] \
         {alternate} 20 0 R] /S [/Separation /No {alternate} {tint}] >> >>"
    );
    let mut objects = BTreeMap::new();
    objects.insert(
        20,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
            b"{ add 0 0 }",
        ),
    );
    let f = "0 0 1 1 re f";
    let content = format!("/P cs 0.5 scn {f} /K cs 0.25 0.75 scn {f} /S cs 0.5 scn {f}");
    file(content.as_bytes(), &resources, &objects)
}

#[test]
fn own_plate_does_not_wait_for_the_alternate() {
    // A CalRGB of three `/Matrix` numbers: broken input (Table 63), whose object is not drawn
    // through it.
    let broken = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Matrix [1 0 0] >>]";
    let (cell, equivalents) = run(own_plate_page(broken));
    let (rgb, _) = run(own_plate_page("/DeviceRGB"));
    assert_eq!(
        cell.painted,
        [Painted::Ink, Painted::Ink, Painted::Nothing],
        "{:?}",
        cell.notes
    );
    assert_eq!(values(&cell)[..2], values(&rgb)[..2]);
    assert_eq!(equivalents, [Equivalent::Unready]);
    assert!(has_note(
        &cell,
        "colourant Spot: its alternate colour space is not drawn"
    ));
    // Only the ink without a plate (`/S`) is not drawn, by the note of the clause; no page refusal.
    assert!(has_note(
        &cell,
        "(ISO 32000-2 Table 63): the object is not drawn"
    ));
    assert!(cell.notes.skipped.is_empty(), "{:?}", cell.notes.skipped);
}
