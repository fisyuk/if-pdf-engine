//! Spaces of transparency groups.
//!
//! - **Object colour in a group** RGB, Gray or ICCBased ([`object`]): the lcms link of the colour
//!   chain is the object profile → the group profile, 16 bits, the object intent, BPC; the buffer
//!   value is path K, in an 8-bit buffer `cv ≫ 8`. An object in the space of the group itself is
//!   the identity. In RGB and Gray groups there is no 'gray is only K' rule: gray goes by a link
//!   into four colourants.
//! - **A gray object in a CMYK group** (`/DeviceCMYK`, ICCBased CMYK, a CMYK page group;
//!   [`gray_in_cmyk`]) is only K by the gray curve, as outside groups (measurement of step 3).
//!   Gray is DeviceGray and ICCBased equal to the recipe gray profile; the caller chooses.
//!
//! - **A group buffer into the parent space** at closing and **the page group into the plates**
//!   ([`BufferLink`]): the link is the group profile → the parent profile (the output profile for a
//!   page and for the CMYK buffer of a page), always Relative and BPC. An 8-bit buffer: a 16-bit
//!   link, input ×257, the output o is reduced to ⌊(o·65281 + 2²³) / 2²⁴⌋. With 8-bit lcms formats
//!   this coincides everywhere except the RGB → RGB link, where gs coincided with the 16-bit one
//!   (measurement of step 3: 145 of 145, 8-bit lcms 125).
//! - **The profile of a CMYK group** (`/DeviceCMYK`) is the recipe CMYK profile; a page parent is
//!   the output profile: with different profiles the group buffer is converted (measurement `f_*`).

use crate::link::{Link, LinkError, LinkErrorKind, Space};
use crate::quant::{Intent, gray_k, path_k};

/// The object values in the group space, 16-bit cv by the group channels: u → `link` (the object
/// profile → the group profile) → path K. An 8-bit buffer takes `cv ≫ 8`.
pub fn object(link: &Link, u: &[u16], cv: &mut [u16]) -> Result<(), LinkError> {
    link.apply(u, cv)?;
    for v in cv.iter_mut() {
        *v = path_k(*v);
    }
    Ok(())
}

/// A gray object `g` (after clamping) in a CMYK group: C = M = Y = 0, K is the gray curve by the
/// object intent, 16-bit cv.
pub fn gray_in_cmyk(g: f32, intent: Intent) -> [u16; 4] {
    [0, 0, 0, gray_k(g, intent)]
}

/// 8 bits → the input of a 16-bit link: ×257 (lcms formats).
pub(crate) fn widen(v: u8) -> u16 {
    u16::from(v) * 257
}

/// The output of a 16-bit link → 8 bits: ⌊(o·65281 + 2²³) / 2²⁴⌋ (lcms formats).
pub(crate) fn narrow(o: u16) -> u8 {
    ((u32::from(o) * 65281 + (1 << 23)) >> 24) as u8
}

/// The link of a group buffer with the parent space (§6.7) or of the page group with the output
/// profile (§11): Relative + BPC, an 8-bit buffer.
#[derive(Debug)]
pub struct BufferLink {
    link: Link,
}

impl BufferLink {
    /// The link `group` → `parent`: Relative and BPC with any object intent.
    pub fn new(group: &Space, parent: &Space) -> Result<BufferLink, LinkError> {
        let link = Link::new(group, parent, Intent::RelativeColorimetric)?;
        Ok(BufferLink { link })
    }

    /// The channels at the input and at the output.
    pub fn channels(&self) -> (usize, usize) {
        self.link.channels()
    }

    /// Converts 8-bit pixels: `src` is by the group channels (gray and RGB as they are, CMYK is a
    /// colourant), `dst` is by the parent channels.
    pub fn convert(&self, src: &[u8], dst: &mut [u8]) -> Result<(), LinkError> {
        if self.link.is_identity() {
            if src.len() != dst.len() {
                return Err(LinkError::new(LinkErrorKind::Usage, "buffer lengths"));
            }
            dst.copy_from_slice(src);
            return Ok(());
        }
        let wide: Vec<u16> = src.iter().map(|&v| widen(v)).collect();
        let mut out = vec![0u16; dst.len()];
        self.link.apply(&wide, &mut out)?;
        for (d, &o) in dst.iter_mut().zip(&out) {
            *d = narrow(o);
        }
        Ok(())
    }

    /// The memory of the link.
    pub fn memory(&self) -> usize {
        self.link.memory()
    }
}

#[cfg(test)]
mod tests;
