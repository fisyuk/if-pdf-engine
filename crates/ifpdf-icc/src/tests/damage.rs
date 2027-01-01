//! What [`crate::damage`] finds in the container of a profile.

use super::fixture;
use crate::{Damage, damage};

/// The big-endian number at `at`.
fn number(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn with(bytes: &[u8], at: usize, value: u32) -> Vec<u8> {
    let mut out = bytes.to_vec();
    out[at..at + 4].copy_from_slice(&value.to_be_bytes());
    out
}

/// A profile cut short, its size field wrong, or one entry of its tag table: each is told as what
/// it is. lcms2 holds the tags against the size field, not the length, and drops one with an offset
/// or a size of 0 (ICC.1:2022, 7.2.2, 7.3.4, 7.3.5, 10.1).
#[test]
fn damage_of_the_container_is_told() {
    let whole = fixture("PSO_Uncoated_ISO12647_bas.ICC");
    let size = whole.len() as u32;
    let count = number(&whole, 128);
    let index = (0..count)
        .find(|&i| whole[132 + 12 * i as usize..].starts_with(b"A2B1"))
        .unwrap();
    let (offset, length) = (136 + 12 * index as usize, 140 + 12 * index as usize);
    let a2b1 = number(&whole, offset);
    assert_eq!(damage(&whole), None);
    let more = [whole.as_slice(), &[0; 400]].concat();
    assert_eq!(damage(&more), None, "400 bytes after the profile");

    let bytes = whole.len() - 4;
    let cut = damage(&whole[..bytes]);
    assert_eq!(cut, Some(Damage::Size { bytes, says: size }));
    let over = damage(&with(&whole, 0, size + 400));
    let says = size + 400;
    let bytes = whole.len();
    assert_eq!(over, Some(Damage::Size { bytes, says }));

    // The size field ends where A2B1 begins: the first tag of the table that lies past it.
    let past = (0..count).find(|&i| {
        let entry = 132 + 12 * i as usize;
        number(&whole, entry + 4) + number(&whole, entry + 8) > a2b1
    });
    let under = past.map(|index| Damage::Tag { index, size: a2b1 });
    assert_eq!(damage(&with(&whole, 0, a2b1)), under);
    assert!(under.is_some());
    let outside = Some(Damage::Tag { index, size });
    assert_eq!(damage(&with(&whole, offset, size + 4)), outside);
    // The end over 32 bits: wrapped, it would lie within the profile.
    let wrapped = 0u32.wrapping_sub(a2b1) + 8;
    assert_eq!(damage(&with(&whole, length, wrapped)), outside);

    let empty = Some(Damage::Empty { index });
    assert_eq!(damage(&with(&whole, length, 0)), empty);
    assert_eq!(damage(&with(&whole, offset, 0)), empty);
}
