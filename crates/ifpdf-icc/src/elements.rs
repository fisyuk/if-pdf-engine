//! The price of a tag of processing elements (`multiProcessElementsType`, ICC.1:2022, 10.16): what
//! one evaluation of it costs, in steps of a nanosecond or two. ICC.1 bounds neither the elements
//! nor the segments of a curve, and all elements may name one place, so a small profile can ask
//! for hours at the nodes of one link.
//!
//! Positions are taken as lcms2 takes them: offsets from the start of the tag, or of the element,
//! added in 32 bits and looked up in the whole profile. The size fields are not used.

use crate::{Error, ErrorKind};

/// The steps a tag may take, or 2^(channels + 3) if larger: a profile of 8 to 15 inks opens with a
/// table of its own, though no link is built from it. An honest CMYK tag takes about 250.
const LIMIT: u64 = 1024;

/// The steps of any element and of any curve of a set.
const STEP: u64 = 16;

/// The first tag of the table (ICC.1:2022, 7.3): after the header and the number of tags.
const TABLE: u64 = 132;

/// Refuses a profile with a tag of processing elements over the limit; `channels` are those of its
/// data colour space.
pub(crate) fn check(profile: &[u8], channels: Option<u8>) -> Result<(), Error> {
    let wide = 1u64.checked_shl(u32::from(channels.unwrap_or(0)) + 3);
    let limit = wide.unwrap_or(u64::MAX).max(LIMIT);
    for index in 0..u64::from(word(profile, 128).unwrap_or(0)) {
        let Some(tag) = word(profile, TABLE + 12 * index + 4) else {
            break;
        };
        if bytes(profile, tag.into()) == Some(b"mpet") && price(profile, tag, limit) > limit {
            return Err(Error::new(
                ErrorKind::Unsupported,
                format!(
                    "the multi-process elements of a tag take more than {limit} steps for a colour"
                ),
            ));
        }
    }
    Ok(())
}

/// The steps of the tag at `tag`; the reading ends once they pass `limit`.
fn price(profile: &[u8], tag: u32, limit: u64) -> u64 {
    let at = u64::from(tag);
    let mut steps = 0u64;
    for index in 0..u64::from(word(profile, at + 12).unwrap_or(0)) {
        let Some(offset) = word(profile, at + 16 + 8 * index) else {
            break;
        };
        steps = steps.saturating_add(element(profile, tag.wrapping_add(offset), limit));
        if steps > limit {
            break;
        }
    }
    steps
}

/// The steps of the element at `element`. One that lies past the end of the profile costs a step
/// alone: lcms2 refuses its tag.
fn element(profile: &[u8], element: u32, limit: u64) -> u64 {
    let at = u64::from(element);
    let (Some(kind), Some(inputs), Some(outputs)) = (
        bytes::<4>(profile, at),
        half(profile, at + 8),
        half(profile, at + 10),
    ) else {
        return STEP;
    };
    let work = match kind {
        b"matf" => inputs * outputs,
        b"clut" => u32::try_from(inputs)
            .ok()
            .and_then(|inputs| 1u64.checked_shl(inputs))
            .map_or(u64::MAX, |corners| corners.saturating_mul(outputs)),
        b"cvst" => {
            let mut steps = 0u64;
            for index in 0..inputs {
                let Some(offset) = word(profile, at + 12 + 8 * index) else {
                    break;
                };
                let curve = u64::from(element.wrapping_add(offset));
                steps += STEP + half(profile, curve + 8).unwrap_or(0);
                if steps > limit {
                    break;
                }
            }
            steps
        }
        _ => 0,
    };
    work.saturating_add(STEP)
}

fn bytes<const N: usize>(profile: &[u8], at: u64) -> Option<&[u8; N]> {
    profile.get(usize::try_from(at).ok()?..)?.first_chunk()
}

fn word(profile: &[u8], at: u64) -> Option<u32> {
    bytes(profile, at).map(|&field| u32::from_be_bytes(field))
}

fn half(profile: &[u8], at: u64) -> Option<u64> {
    bytes(profile, at).map(|&field| u16::from_be_bytes(field).into())
}
