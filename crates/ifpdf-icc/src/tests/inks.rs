//! Profiles of five to seven inks: the order of the channels and their names.

use super::made::{Inks, entry};
use crate::{Intent, Limits, Model, Options, Precalc, Profile, Transform};

/// T1. At every corner of 5, 6 and 7 inks the link to Lab gives the node written. Defects: a format
/// with the channels reversed or one short.
#[test]
fn every_corner_is_the_node_written() {
    let limits = Limits::default();
    let options = Options {
        intent: Intent::RelativeColorimetric,
        black_point_compensation: false,
        precalc: Precalc::Off,
    };
    for channels in 5..=7 {
        let made = Inks::new(channels);
        let profile = Profile::from_bytes(&made.bytes(), &limits).unwrap();
        let lab = Profile::lab_d50();
        let link = Transform::from_inks(&profile, &lab, Model::Lab, &options, &limits).unwrap();
        for (node, written) in made.clut.chunks(3).enumerate() {
            // The first channel changes slowest (ICC.1:2022 10.12).
            let bit = |at: usize| (node >> (channels - 1 - at) & 1) as u16;
            let inks: Vec<u16> = (0..channels).map(|at| 65535 * bit(at)).collect();
            let mut out = [0; 3];
            link.apply(&inks, &mut out).unwrap();
            for (out, &written) in out.iter().zip(written) {
                // `mft2` puts 100 at 65280, the output at 65535, where it ends.
                let written = (f64::from(written) * 65535.0 / 65280.0).min(65535.0);
                assert!(
                    (f64::from(*out) - written).abs() <= 2.0,
                    "{inks:?}: {out} {written}"
                );
            }
        }
    }
}

/// T2. The names are those written, in their order; none without the tag, with one name less, and
/// with a count lcms2 does not read. Defect: a list shifted against the channels.
#[test]
fn names_are_those_of_the_channels() {
    let limits = Limits::default();
    let names = |bytes: &[u8]| {
        let profile = Profile::from_bytes(bytes, &limits).unwrap();
        profile.colorants(&limits).unwrap()
    };
    let mut made = Inks::new(7);
    let whole = made.bytes();
    let all = [
        "Orange", "Black", "Cyan", "Green", "Yellow", "Magenta", "Violet",
    ];
    assert_eq!(names(&whole), Some(all.map(String::from).to_vec()));
    let mut many = whole.clone();
    let at = entry(&whole, b"clrt") + 4;
    let tag = u32::from_be_bytes(whole[at..at + 4].try_into().unwrap()) as usize;
    many[tag + 8..tag + 12].copy_from_slice(&200u32.to_be_bytes());
    assert_eq!(names(&many), None, "a count of 200");
    made.names.pop();
    assert_eq!(names(&made.bytes()), None, "one name less");
    made.names.clear();
    assert_eq!(names(&made.bytes()), None, "no tag");
}
