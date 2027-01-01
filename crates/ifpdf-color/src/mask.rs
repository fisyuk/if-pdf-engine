//! The gray of a soft mask.
//!
//! For the time of building the mask the content is converted to gray by the mask's own profiles,
//! not by the recipe profiles. The mask profiles are its own: built by the PostScript CMYK → RGB
//! formula and the measurement of the gs output (§8.3):
//! - **gray** is v4.2 `mntr`, PCS XYZ, white D50, `kTRC` gamma 1;
//! - **RGB** is a matrix with the Y row [`Y_ROW`] and the X and Z of each primary
//!   ([`RGB_XZ`]), the curves are gamma 1;
//! - **CMYK** is `prtr`, A2B0 is `mft2` 4 → 3, grid 5⁴, linear curves; X, Y and Z of a node are
//!   those of its PostScript RGB through the RGB mask matrix (Y alone is the §8.3 formula); B2A0 is
//!   the inverse table ([`inverse_nodes`]): `mft2` 3 → 4, grid 5³ over XYZ divided by the white and
//!   clipped to [0, 1], K = 0. By its v4 perceptual round trip lcms finds the black point for BPC.
//!
//!
//! The conversion is an lcms link of 16 bits, `HIGHRESPRECALC | BLACKPOINTCOMPENSATION`, the intent
//! from the graphics state inside the mask group; the input u = ⌊f32(c)·65535⌋, the output v
//! becomes the mask value by path K (`m₁₆` = cv of path K from v, in an 8-bit buffer `m₁₆ ≫ 8`).
//! DeviceGray is the identity (the mask gray profile into itself).
//!
//! Beyond §8.3, by the measurement of step 3:
//! - **ICCBased** is not by its own profile but by the mask Device profile by the number of
//!   components (1 is gray, 3 is RGB, 4 is CMYK), whatever the stream profile is;
//! - **Separation and DeviceN through the alternate**: the alternate colour by the mask Device
//!   profile, but by path C ([`Path::C`]), as outside a mask;
//! - **images**: a 16-bit link from b·257 and reduction to 8 bits, without path K
//!   ([`image_value`]); in the 16-bit compositor a 16-bit colour sample is the link as it is
//!   ([`image_value16`]).
//!
//! The profiles are one per process: they do not depend on the recipe and document profiles (§8.3).

use std::sync::{Arc, OnceLock};

use crate::iccw::{self, D50, Tag};
use crate::link::{Link, LinkError, LinkErrorKind, Model, Space};
use crate::profiles::ProfileId;
use crate::quant::{Intent, path_c, path_k};

/// The Y row of the RGB mask matrix (§8.3). Origin — a measurement of the gs output: with these
/// numbers all the RGB rows of the Z1 measurement match, and each neighbour ±1/65536 (the
/// s15Fixed16 step of the profile) of any of the three components breaks at least one (the test
/// `y_row_neighbours_break_rgb`).
pub(crate) const Y_ROW: [f64; 3] = [0.311096, 0.625656, 0.063217];

/// X and Z of the R, G and B primaries of the RGB mask matrix; Y is [`Y_ROW`]. They do not affect
/// the gray of an object straight in the mask (§8.3), only links into a nested RGB or CMYK group
/// and out of it.
pub(crate) const RGB_XZ: [[f64; 2]; 3] = [
    [0.609726, 0.019455],
    [0.205276, 0.060867],
    [0.149185, 0.744568],
];

/// R, G and B of the PostScript conversion CMYK → RGB (§8.3), in `f64`.
fn node_rgb(c: f64, m: f64, y: f64, k: f64) -> [f64; 3] {
    [
        1.0 - (c + k).min(1.0),
        1.0 - (m + k).min(1.0),
        1.0 - (y + k).min(1.0),
    ]
}

/// Y of a node of the PostScript conversion CMYK → RGB → Y (§8.3), in `f64`.
pub(crate) fn y_ps(c: f64, m: f64, y: f64, k: f64) -> f64 {
    let [r, g, b] = node_rgb(c, m, y, k);
    Y_ROW[0] * r + Y_ROW[1] * g + Y_ROW[2] * b
}

/// The gray profile of the mask.
pub(crate) fn gray_bytes() -> Vec<u8> {
    iccw::profile(
        b"mntr",
        b"GRAY",
        b"XYZ ",
        &[
            Tag {
                sig: *b"wtpt",
                data: iccw::xyz(D50),
            },
            Tag {
                sig: *b"kTRC",
                data: iccw::curv_gamma(1.0),
            },
        ],
    )
}

/// The RGB profile of the mask with the Y row `y` and the X and Z of [`RGB_XZ`].
pub(crate) fn rgb_bytes(y: [f64; 3]) -> Vec<u8> {
    let [[xr, zr], [xg, zg], [xb, zb]] = RGB_XZ;
    let tags = [
        (*b"wtpt", iccw::xyz(D50)),
        (*b"rXYZ", iccw::xyz([xr, y[0], zr])),
        (*b"gXYZ", iccw::xyz([xg, y[1], zg])),
        (*b"bXYZ", iccw::xyz([xb, y[2], zb])),
        (*b"rTRC", iccw::curv_gamma(1.0)),
        (*b"gTRC", iccw::curv_gamma(1.0)),
        (*b"bTRC", iccw::curv_gamma(1.0)),
    ]
    .map(|(sig, data)| Tag { sig, data });
    iccw::profile(b"mntr", b"RGB ", b"XYZ ", &tags)
}

/// The inverse of the RGB mask matrix (rows X, Y, Z; columns R, G, B: [`RGB_XZ`], [`Y_ROW`]), by
/// cofactors.
fn rgb_inverse() -> [[f64; 3]; 3] {
    let [[a, g], [b, h], [c, i]] = RGB_XZ;
    let [d, e, f] = Y_ROW;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    [
        [
            (e * i - f * h) / det,
            (c * h - b * i) / det,
            (b * f - c * e) / det,
        ],
        [
            (f * g - d * i) / det,
            (a * i - c * g) / det,
            (c * d - a * f) / det,
        ],
        [
            (d * h - e * g) / det,
            (b * g - a * h) / det,
            (a * e - b * d) / det,
        ],
    ]
}

/// The nodes of the inverse table of the internal CMYK profile: a 5 × 5 × 5 grid over XYZ divided
/// by the white, node (i, j, k) the colour XYZ = (0.9642·i/4, j/4, 0.8249·k/4); its R, G, B by the
/// inverse of the RGB mask matrix; C, M, Y = 1 − clip₀₁ of R, G, B, K = 0; 16 bits ⌊65535·v + ½⌋.
/// The nodes come from this formula, not from gs's profile.
pub(crate) fn inverse_nodes() -> Vec<u16> {
    let inverse = rgb_inverse();
    let mut nodes = Vec::with_capacity(125 * 4);
    for i in 0..5 {
        for j in 0..5 {
            for k in 0..5 {
                let xyz = [
                    D50[0] * f64::from(i) / 4.0,
                    D50[1] * f64::from(j) / 4.0,
                    D50[2] * f64::from(k) / 4.0,
                ];
                for row in inverse {
                    let v = row[0] * xyz[0] + row[1] * xyz[1] + row[2] * xyz[2];
                    let ink = 1.0 - v.clamp(0.0, 1.0);
                    nodes.push((65535.0 * ink + 0.5).floor() as u16);
                }
                nodes.push(0);
            }
        }
    }
    nodes
}

/// B2A0 of the internal CMYK profile: `lut16Type` with the inverse table ([`inverse_nodes`]). The
/// PCS XYZ enters as the 16-bit encoding X·32768 (ICC.1:2010 §6.3.4.2, Table 11: 1,0 is 8000h),
/// the table input is that value / 65535: the matrix (ICC.1:2010 §10.8, not the identity only for
/// a PCSXYZ input) scales each axis to X/Xw (a diagonal of 65535/(32768·Xw)), and the input [0, 1]
/// of the table clips it (the unit test of the inverse table checks the encoding on the link).
fn inverse_b2a() -> Vec<u8> {
    let mut data = iccw::mft2(3, 4, 5, &inverse_nodes());
    // The matrix e00, e11, e22 after the type, reserved and the channel and grid bytes (§10.8).
    for (axis, at) in [12usize, 28, 44].into_iter().enumerate() {
        let scale = 65535.0 / (32768.0 * D50.get(axis).copied().unwrap_or(1.0));
        if let Some(slot) = data.get_mut(at..at + 4) {
            slot.copy_from_slice(&iccw::s15(scale));
        }
    }
    data
}

/// The CMYK profile of the mask: a node is the X, Y, Z of its PostScript RGB through the RGB mask
/// matrix ([`RGB_XZ`], [`Y_ROW`]; chromatic, so a CMYK colour entering a nested RGB group keeps
/// its hue), each as 32768·v rounded; `inverse` — with the B2A0 of [`inverse_b2a`] (`false` —
/// without B2A0, a rollback).
pub(crate) fn cmyk_bytes(inverse: bool) -> Vec<u8> {
    let mut clut = Vec::with_capacity(625 * 3);
    let level = |i: usize| i as f64 / 4.0;
    let encode = |v: f64| ((32768.0 * v + 0.5).floor() as i64).clamp(0, 65535) as u16;
    let [[xr, zr], [xg, zg], [xb, zb]] = RGB_XZ;
    for c in 0..5 {
        for m in 0..5 {
            for y in 0..5 {
                for k in 0..5 {
                    let [r, g, b] = node_rgb(level(c), level(m), level(y), level(k));
                    let yy = encode(y_ps(level(c), level(m), level(y), level(k)));
                    let x = encode(xr * r + xg * g + xb * b);
                    let z = encode(zr * r + zg * g + zb * b);
                    clut.extend([x, yy, z]);
                }
            }
        }
    }
    let mut tags = vec![
        Tag {
            sig: *b"wtpt",
            data: iccw::xyz(D50),
        },
        Tag {
            sig: *b"A2B0",
            data: iccw::mft2(4, 3, 5, &clut),
        },
    ];
    if inverse {
        tags.push(Tag {
            sig: *b"B2A0",
            data: inverse_b2a(),
        });
    }
    iccw::profile(b"prtr", b"CMYK", b"XYZ ", &tags)
}

const INTENTS: [Intent; 4] = [
    Intent::Perceptual,
    Intent::RelativeColorimetric,
    Intent::Saturation,
    Intent::AbsoluteColorimetric,
];

fn intent_index(intent: Intent) -> usize {
    INTENTS.iter().position(|&i| i == intent).unwrap_or(1)
}

/// The mask profiles and the links between them by intent (`OnceLock`, outside the page count): the
/// source is gray, RGB, CMYK or Lab, the destination is the mask gray or the internal profile of a
/// nested isolated group with `/CS`. The stream profiles have no links of their own: ICCBased goes
/// by a Device link by the number of components (measurement of step 3).
///
pub struct MaskProfiles {
    gray: Space,
    rgb: Space,
    cmyk: Space,
    lab: Space,
    /// Gray, RGB and CMYK as the destinations of the links of [`crate::Converter`], once asked.
    ends: [OnceLock<Option<(ProfileId, ifpdf_icc::Profile)>>; 3],
    identity: Link,
    /// Source (4) × destination (gray, RGB, CMYK) × intent (4).
    links: [OnceLock<Result<Link, LinkError>>; 48],
}

impl MaskProfiles {
    pub(crate) fn build(
        gray: Vec<u8>,
        rgb: Vec<u8>,
        cmyk: Vec<u8>,
    ) -> Result<MaskProfiles, LinkError> {
        let gray = Space::from_bytes(Arc::from(gray))?;
        let rgb = Space::from_bytes(Arc::from(rgb))?;
        let cmyk = Space::from_bytes(Arc::from(cmyk))?;
        let identity = Link::new(&gray, &gray, Intent::RelativeColorimetric)?;
        Ok(MaskProfiles {
            gray,
            rgb,
            cmyk,
            lab: Space::lab(),
            ends: Default::default(),
            identity,
            links: std::array::from_fn(|_| OnceLock::new()),
        })
    }

    /// The mask gray profile is the destination of all mask links.
    pub fn gray(&self) -> &Space {
        &self.gray
    }

    /// The mask RGB profile (instead of the recipe DeviceRGB profile).
    pub fn rgb(&self) -> &Space {
        &self.rgb
    }

    /// The mask CMYK profile (instead of the recipe DeviceCMYK profile).
    pub fn cmyk(&self) -> &Space {
        &self.cmyk
    }

    /// The internal profile of a model (Lab is the built-in Lab D50).
    pub fn space(&self, model: Model) -> &Space {
        match model {
            Model::Gray => &self.gray,
            Model::Rgb => &self.rgb,
            Model::Cmyk => &self.cmyk,
            Model::Lab => &self.lab,
        }
    }

    /// The name and the profile of [`MaskProfiles::space`]; Lab has none.
    pub(crate) fn end(&self, model: Model) -> Option<&(ProfileId, ifpdf_icc::Profile)> {
        let at = match model {
            Model::Gray => 0,
            Model::Rgb => 1,
            Model::Cmyk => 2,
            Model::Lab => return None,
        };
        let end = self.ends.get(at)?.get_or_init(|| {
            let bytes = self.space(model).bytes()?;
            let limits = ifpdf_icc::Limits::default();
            let profile = ifpdf_icc::Profile::from_bytes(bytes, &limits).ok()?;
            Some((ProfileId::of(bytes), profile))
        });
        end.as_ref()
    }

    /// The link into the mask gray with an intent: DeviceGray is the identity, DeviceRGB and
    /// DeviceCMYK by the mask profiles, Lab by the built-in Lab D50. ICCBased by the link of
    /// the Device model with the same number of components (measurement of step 3), Separation
    /// and DeviceN by the link of the alternate space.
    pub fn device(&self, model: Model, intent: Intent) -> Result<&Link, LinkError> {
        self.link(model, Model::Gray, intent)
    }

    /// The link of the internal profile `from` into the internal profile `to` (gray, RGB or CMYK)
    /// with the intent and BPC: the colour of an object in a nested mask group by the intent of the
    /// graphics state, the conversion of a nested group's buffer into its parent always relative
    /// colorimetric. One model is the identity.
    pub fn link(&self, from: Model, to: Model, intent: Intent) -> Result<&Link, LinkError> {
        if from == to {
            return Ok(&self.identity);
        }
        let row = match from {
            Model::Gray => 0,
            Model::Rgb => 1,
            Model::Cmyk => 2,
            Model::Lab => 3,
        };
        let column = match to {
            Model::Gray => 0,
            Model::Rgb => 1,
            Model::Cmyk => 2,
            Model::Lab => {
                return Err(LinkError::new(
                    LinkErrorKind::Usage,
                    "mask link: Lab is not a destination",
                ));
            }
        };
        let slot = (row * 3 + column) * 4 + intent_index(intent);
        let Some(cell) = self.links.get(slot) else {
            return Err(LinkError::new(LinkErrorKind::Usage, "mask link"));
        };
        cell.get_or_init(|| Link::new(self.space(from), self.space(to), intent))
            .as_ref()
            .map_err(Clone::clone)
    }
}

/// The mask profiles of the process: built once.
pub fn profiles() -> Result<&'static MaskProfiles, LinkError> {
    static PROFILES: OnceLock<Result<MaskProfiles, LinkError>> = OnceLock::new();
    PROFILES
        .get_or_init(|| MaskProfiles::build(gray_bytes(), rgb_bytes(Y_ROW), cmyk_bytes(true)))
        .as_ref()
        .map_err(Clone::clone)
}

/// The path from the link output v to the mask value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Path {
    /// Colour in an ICC space (Device*, ICCBased, Lab): frac = (v ≫ 1) − (v ≫ 13).
    K,
    /// The alternate space of Separation and DeviceN (through the function):
    /// frac = ⌊v·32760/65535 + ½⌋ (measurement of step 3).
    C,
}

fn through(link: &Link, u: &[u16]) -> Result<u16, LinkError> {
    let mut v = [0u16; 1];
    if link.channels().1 != 1 {
        return Err(LinkError::new(
            LinkErrorKind::Usage,
            "mask link is not to gray",
        ));
    }
    link.apply(u, &mut v)?;
    Ok(v[0])
}

/// The mask value `m₁₆` of a fill (and stroke, shading) for the input u (by the link channels; u =
/// ⌊f32(c)·65535⌋): v = link(u), then the path `path` (§8.3). In an 8-bit mask buffer `m₁₆ ≫ 8`.
///
pub fn value(link: &Link, u: &[u16], path: Path) -> Result<u16, LinkError> {
    let v = through(link, u)?;
    Ok(match path {
        Path::K => path_k(v),
        Path::C => path_c(v),
    })
}

/// The 8-bit mask value from an 8-bit image sample (measurement of step 3: ramps and random RGB and
/// CMYK): v = link(b·257) in 16 bits, the value is ⌊(v·65281 + 2²³) / 2²⁴⌋, not path K. Images in
/// masks are drawn by step 5.
pub fn image_value(link: &Link, samples: &[u8]) -> Result<u8, LinkError> {
    let u: Vec<u16> = samples.iter().map(|&b| crate::group::widen(b)).collect();
    Ok(crate::group::narrow(through(link, &u)?))
}

/// The mask value of the 16-bit compositor from a 16-bit sample of a colour image (measurement
/// M2g): link(s) by 16-bit formats as they are, without path K and without reduction. From an 8-bit
/// sample at 16 bits it is 257·[`image_value`] (the same measurement).
///
pub fn image_value16(link: &Link, samples: &[u16]) -> Result<u16, LinkError> {
    through(link, samples)
}

#[cfg(test)]
mod tests;
