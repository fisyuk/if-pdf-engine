//! Device link of the finished process plates (`-sDeviceLinkProfile`): a printer's option outside
//! ISO 32000-2, off by default. The page is rendered to the output profile as without it; then
//! every pixel (C, M, Y, K) of the process plates goes through the link — an ICC profile of class
//! `link`, CMYK → CMYK (ICC.1:2022, 8.6). Spot plates do not change. A pixel whose four process
//! samples are all 0 is left as it is.
//!
//! The filter sits between the render and the downscale reducer: it changes render rows in place
//! and holds nothing.
//!
//! On the 16-bit screen input of `tiffsep1` the link maps each pixel's four process values at 16
//! bits and the plate screens its output `o` as a fill, at the level ⌊o/2⌋ − ⌊o/8192⌋; a pixel
//! whose four process values are codes of 8-bit plate bytes (`ifpdf_plates::Screen::byte_code`)
//! takes the 8-bit link of its bytes and stays codes.
//!

use ifpdf_model::Warning;
use ifpdf_plates::Screen;
use ifpdf_render::{DeviceLink, DeviceLinkError, Plates, Samples};

use crate::Error;

/// The link of `bytes`; a profile that is no CMYK → CMYK link is `separate.ticket`.
pub(crate) fn open(bytes: &[u8]) -> Result<DeviceLink, Error> {
    ifpdf_render::device_link(bytes)
        .map_err(|error| Error::new("separate.ticket", format!("device_link: {error}")))
}

/// The warning of a link whose profile is damaged: once a run, as of the other profiles that the
/// caller gives.
pub(crate) fn damaged(link: &DeviceLink) -> Option<Warning> {
    let damage = link.damage()?;
    Some(Warning {
        code: "render.profile",
        text: format!(
            "the device link profile is damaged, {damage} (ICC.1:2022, 7.2.2, 7.3.4, 7.3.5): read \
             without what is missing; colours may come from the table of another rendering intent"
        ),
        object: None,
        offset: None,
    })
}

fn internal(text: String) -> Error {
    Error::new("internal.encode", text)
}

fn failed(error: DeviceLinkError) -> Error {
    internal(format!("device link: {error}"))
}

/// Sends the process plates of `rows` through `link`, in place; `screen`: 16-bit rows are the
/// screen input of `tiffsep1` ([`screen_input`]).
pub(crate) fn apply(link: &DeviceLink, rows: &mut Plates, screen: bool) -> Result<(), Error> {
    let [c, m, y, k, ..] = rows.planes.as_mut_slice() else {
        return Err(internal(format!(
            "device link: {} plates, four process plates expected",
            rows.planes.len()
        )));
    };
    match (
        &mut c.samples,
        &mut m.samples,
        &mut y.samples,
        &mut k.samples,
    ) {
        (Samples::U8(c), Samples::U8(m), Samples::U8(y), Samples::U8(k)) => {
            link.apply::<u8>([c, m, y, k]).map_err(failed)
        }
        (Samples::U16(c), Samples::U16(m), Samples::U16(y), Samples::U16(k)) if screen => {
            screen_input(link, [c, m, y, k])
        }
        (Samples::U16(c), Samples::U16(m), Samples::U16(y), Samples::U16(k)) => {
            link.apply::<u16>([c, m, y, k]).map_err(failed)
        }
        _ => Err(internal(
            "device link: process plates of different depths".to_string(),
        )),
    }
}

/// The link on the 16-bit screen input of `tiffsep1`: a pixel whose four process values are
/// codes takes the 8-bit link of their bytes and is written back as codes; every other pixel
/// takes the 16-bit link of its values, a code among them read as 257·b, and each output `o` is
/// written as the least value of its level ([`level_floor`]), which is never a code. The
/// all-zero pixel is left as it is, as by [`DeviceLink::apply`].
///
fn screen_input(link: &DeviceLink, planes: [&mut [u16]; 4]) -> Result<(), Error> {
    let [c, m, y, k] = planes;
    let len = c.len();
    if m.len() != len || y.len() != len || k.len() != len {
        return Err(internal(
            "device link: process plates of different lengths".to_string(),
        ));
    }
    let chunks = c
        .chunks_mut(CHUNK)
        .zip(m.chunks_mut(CHUNK))
        .zip(y.chunks_mut(CHUNK))
        .zip(k.chunks_mut(CHUNK));
    for (((c, m), y), k) in chunks {
        let coded = [&*c, &*m, &*y, &*k]
            .iter()
            .any(|plane| plane.iter().any(|&v| Screen::code_byte(v).is_some()));
        if coded {
            with_codes(link, [c, m, y, k])?;
        } else {
            // No code among these pixels: the 16-bit link in place, as in `with_codes`.
            link.apply::<u16>([c, m, y, k]).map_err(failed)?;
            for plane in [c, m, y, k] {
                for v in plane.iter_mut() {
                    *v = level_floor(*v);
                }
            }
        }
    }
    Ok(())
}

/// Pixels of the screen input taken a chunk at a time by [`screen_input`], so that each chunk is
/// scanned, linked and floored while it is in the cache.
const CHUNK: usize = 4096;

/// [`screen_input`] on pixels some of which hold codes (planes of equal lengths).
fn with_codes(link: &DeviceLink, planes: [&mut [u16]; 4]) -> Result<(), Error> {
    let [c, m, y, k] = planes;
    let len = c.len();
    let mut bytes: [Vec<u8>; 4] = Default::default();
    let mut values: [Vec<u16>; 4] = Default::default();
    let mut coded: Vec<bool> = Vec::with_capacity(len);
    let pixels = || c.iter().zip(m.iter()).zip(y.iter()).zip(k.iter());
    for (((&c, &m), &y), &k) in pixels() {
        let pixel = [c, m, y, k];
        let codes = pixel.map(Screen::code_byte);
        if let [Some(b0), Some(b1), Some(b2), Some(b3)] = codes {
            for (plane, b) in bytes.iter_mut().zip([b0, b1, b2, b3]) {
                plane.push(b);
            }
            coded.push(true);
        } else {
            for ((plane, v), code) in values.iter_mut().zip(pixel).zip(codes) {
                plane.push(code.map_or(v, |b| 257 * u16::from(b)));
            }
            coded.push(false);
        }
    }
    let [b0, b1, b2, b3] = &mut bytes;
    link.apply::<u8>([b0, b1, b2, b3]).map_err(failed)?;
    let [v0, v1, v2, v3] = &mut values;
    link.apply::<u16>([v0, v1, v2, v3]).map_err(failed)?;
    let mut linked_bytes = bytes.each_ref().map(|plane| plane.iter());
    let mut linked_values = values.each_ref().map(|plane| plane.iter());
    let pixels = c
        .iter_mut()
        .zip(m.iter_mut())
        .zip(y.iter_mut())
        .zip(k.iter_mut())
        .zip(coded);
    for ((((c, m), y), k), coded) in pixels {
        let out = [c, m, y, k];
        if coded {
            for (slot, plane) in out.into_iter().zip(linked_bytes.iter_mut()) {
                *slot = Screen::byte_code(plane.next().copied().unwrap_or(0));
            }
        } else {
            for (slot, plane) in out.into_iter().zip(linked_values.iter_mut()) {
                *slot = level_floor(plane.next().copied().unwrap_or(0));
            }
        }
    }
    Ok(())
}

/// The least 16-bit value `w` whose screen level ⌊w/2⌋ − ⌊w/8192⌋ equals that of `o`: the plate
/// screens it at the level of `o`, and it is even, so never a code.
fn level_floor(o: u16) -> u16 {
    let n = |w: u32| w / 2 - w / 8192;
    let level = n(u32::from(o));
    let mut w = u32::from(o);
    while w > 0 && n(w - 1) == level {
        w -= 1;
    }
    w as u16
}

#[cfg(test)]
mod tests {
    use ifpdf_model::Name;
    use ifpdf_plates::Screen;
    use ifpdf_render::{Bits, Plane, Plates, Samples};

    fn plates(planes: [Vec<u16>; 4]) -> Plates {
        let width = planes.first().map_or(0, Vec::len) as u32;
        let names: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];
        Plates {
            width,
            height: 1,
            bits: Bits::Sixteen,
            planes: planes
                .into_iter()
                .zip(names)
                .map(|(samples, name)| Plane {
                    name: Name::new(name),
                    samples: Samples::U16(samples),
                    equivalent: None,
                })
                .collect(),
            capacity: 0,
            free: 0,
            shared: None,
        }
    }

    fn planes(plates: &Plates) -> Vec<Vec<u16>> {
        plates
            .planes
            .iter()
            .map(|plane| match &plane.samples {
                Samples::U16(v) => v.clone(),
                Samples::U8(_) => Vec::new(),
            })
            .collect()
    }

    /// A CMYK → CMYK link built here: ICC version 2.4, class `link`, one `A2B0` tag of type
    /// `lut8Type` (`mft1`; ICC.1:2022, <https://www.color.org/specification/ICC.1-2022-05.pdf>)
    /// with a CLUT of 2 points per channel. Its 8-bit input tables square each channel (entry i is
    /// ⌊i²/255 + ½⌋), its CLUT and output tables are the identity. The 16-bit link reads a code
    /// between two input-table entries, so it differs from the code of the 8-bit link of its byte,
    /// unlike `link_swap.icc`, whose tables are the identity.
    ///
    fn squared_link() -> Vec<u8> {
        let mut lut = b"mft1\0\0\0\0".to_vec();
        lut.extend_from_slice(&[4, 4, 2, 0]);
        for row in 0..3 {
            for col in 0..3 {
                let e: u32 = if row == col { 0x0001_0000 } else { 0 };
                lut.extend_from_slice(&e.to_be_bytes());
            }
        }
        for _ in 0..4 {
            lut.extend((0..=255u32).map(|i| ((i * i + 127) / 255) as u8));
        }
        for node in 0..16u8 {
            for out in 0..4 {
                lut.push(if (node >> (3 - out)) & 1 == 1 { 255 } else { 0 });
            }
        }
        for _ in 0..4 {
            lut.extend(0..=255u8);
        }
        let offset = 128 + 4 + 12;
        let size = offset + lut.len();
        let mut profile = vec![0u8; 128];
        profile[0..4].copy_from_slice(&(size as u32).to_be_bytes());
        profile[8..12].copy_from_slice(&[2, 0x40, 0, 0]);
        profile[12..16].copy_from_slice(b"link");
        profile[16..20].copy_from_slice(b"CMYK");
        profile[20..24].copy_from_slice(b"CMYK");
        profile[36..40].copy_from_slice(b"acsp");
        // The D50 illuminant (0.9642, 1, 0.8249) in s15Fixed16.
        for (i, v) in [0x0000_f6d6u32, 0x0001_0000, 0x0000_d32d]
            .into_iter()
            .enumerate()
        {
            profile[68 + 4 * i..72 + 4 * i].copy_from_slice(&v.to_be_bytes());
        }
        profile.extend_from_slice(&1u32.to_be_bytes());
        profile.extend_from_slice(b"A2B0");
        profile.extend_from_slice(&(offset as u32).to_be_bytes());
        profile.extend_from_slice(&(lut.len() as u32).to_be_bytes());
        profile.extend_from_slice(&lut);
        profile
    }

    /// On 16-bit rows of the 256 codes the screen-input flag decides: without it each pixel is
    /// the 16-bit link of its values (`psdcmyk16`); with it the code of byte b becomes the
    /// code of the 8-bit link output of b. Run with `link_swap.icc` and with [`squared_link`],
    /// where the two differ, so that a flag-less decode shows.
    #[test]
    fn codes_take_the_eight_bit_link_on_the_screen_input_only() {
        let swap = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/link_swap.icc"
        ))
        .expect("link_swap.icc");
        for (name, profile) in [("link_swap.icc", swap), ("squared", squared_link())] {
            let link = super::open(&profile).expect(name);
            let bytes: [Vec<u8>; 4] = std::array::from_fn(|p| {
                (0..=255u8)
                    .map(|b| b.wrapping_mul(2 * p as u8 + 1))
                    .collect()
            });
            let codes: [Vec<u16>; 4] = bytes
                .each_ref()
                .map(|plane| plane.iter().map(|&b| Screen::byte_code(b)).collect());

            let mut values = plates(codes.clone());
            super::apply(&link, &mut values, false).expect("16-bit link");
            let mut want = codes.clone();
            let [c, m, y, k] = &mut want;
            link.apply::<u16>([c, m, y, k]).expect("16-bit link");
            assert_eq!(planes(&values), want.to_vec(), "{name}");

            let mut screen = plates(codes);
            super::apply(&link, &mut screen, true).expect("screen input");
            let mut want = bytes;
            let [c, m, y, k] = &mut want;
            link.apply::<u8>([c, m, y, k]).expect("8-bit link");
            let want: Vec<Vec<u16>> = want
                .iter()
                .map(|plane| plane.iter().map(|&b| Screen::byte_code(b)).collect())
                .collect();
            assert_eq!(planes(&screen), want, "{name}");
            if name == "squared" {
                assert_ne!(planes(&values), planes(&screen), "{name}: the flag decides");
            }
        }
    }
}
