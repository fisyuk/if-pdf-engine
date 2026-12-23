//! The support of `ifpdf-transform`: the profile bytes of the set [`Profiles`] (the Lab of the
//! Device colour thresholds and P of the T9 entry without conversion) and the CalGray, CalRGB
//! profile by the same path as the renderer (`cal_profile`). There are no colour rules here: only
//! access to what already exists.
use crate::icc::{Cal, cal_profile};
use crate::profiles::Profiles;

/// The DeviceGray profile of the set.
pub fn gray(profiles: &Profiles) -> &[u8] {
    profiles.gray()
}

/// The DeviceRGB profile of the set.
pub fn rgb(profiles: &Profiles) -> &[u8] {
    profiles.rgb()
}

/// The DeviceCMYK profile of the set.
pub fn cmyk(profiles: &Profiles) -> &[u8] {
    profiles.cmyk()
}

/// The output profile of the set.
pub fn output(profiles: &Profiles) -> &[u8] {
    profiles.output()
}

/// The CalGray profile (`matrix: None`, one gamma) or CalRGB: the same that the renderer builds
/// (ISO 32000-2 §8.6.5.2–§8.6.5.3 → ICC.1:2022 v4.4).
pub fn cal_profile_bytes(
    white: [f32; 3],
    black: [f32; 3],
    gamma: &[f32],
    matrix: Option<[f32; 9]>,
) -> Vec<u8> {
    cal_profile(&Cal {
        white,
        black,
        gamma: gamma.to_vec(),
        matrix,
    })
}
