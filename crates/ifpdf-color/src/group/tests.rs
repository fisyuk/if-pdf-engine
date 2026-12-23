//! The group buffer link.
//!
//!
//!
//! Catches: a buffer link that does not round-trip 8 → 16 → 8 bits, or that converts between one
//! profile; axes: the profile pair (one, two) — the identity branch of the link.

use super::*;
use crate::testing;

/// The buffer link: identity with one profile, otherwise 16 bits with ×257 and the reduction.
#[test]
fn buffer_link_widen_and_narrow() {
    assert_eq!((widen(0), widen(1), widen(255)), (0, 257, 65535));
    // ⌊(o·65281 + 2²³) / 2²⁴⌋: 128 → 0, 129 → 1, 65535 → 255.
    assert_eq!((narrow(128), narrow(129), narrow(65535)), (0, 1, 255));
    for v in 0..=255u8 {
        assert_eq!(narrow(widen(v)), v);
    }
    let rgb = testing::recipe(testing::SRGB);
    let same = BufferLink::new(&rgb, &rgb).unwrap();
    let mut out = [0u8; 3];
    same.convert(&[1, 2, 3], &mut out).unwrap();
    assert_eq!(out, [1, 2, 3]);
    assert!(same.convert(&[1, 2, 3], &mut [0u8; 4]).is_err());
}
