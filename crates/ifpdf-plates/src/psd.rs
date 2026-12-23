//! PSD CMYK 8 and 16 bit — devices `psdcmyk`, `psdcmyk16`.
//!
//! The format is the Adobe Photoshop File Format Specification: the header `8BPS`, version 1, mode
//! 4 (CMYK), the colour mode and layer sections of length 0, compression 0, channel planes in a
//! row, big-endian. Where the description leaves a choice — as the gs measurement: resources 1006,
//! 1007, 1005, 1039 in this order, spot ink channels in ascending bytes of the name. The resource
//! size is by the format description: the padding byte to even comes after the data and is not in
//! the size (in gs it is — we do not repeat that).
//!
//!
//! The channel value is 255 − ink (65535 − ink): an inverted plate. The plane of channel k, row y —
//! at the offset `data start + (k·H + y)·W·b`: rows accumulate by channels and are written as a
//! block per channel (`Write + Seek`) at the end of a call and every time [`PSD_FLUSH_BYTES`] has
//! accumulated: there are no whole planes in memory even with a call for the whole page.

use std::io::{Seek, Write};

use crate::error::Error;
use crate::out::Out;
use crate::{Bits, Equivalent, FULL};

/// The largest PSD side (format description; gs does not write PSB, and neither do we).
pub const PSD_MAX_SIDE: u32 = 30_000;
/// The largest number of PSD channels (format description).
pub const PSD_MAX_CHANNELS: usize = 56;
/// The largest channel name length: a Pascal string, the length is a byte.
pub const PSD_NAME_MAX: usize = 255;
/// The threshold of accumulated bytes (all channels): beyond it — writes in blocks.
///
pub const PSD_FLUSH_BYTES: usize = 8 << 20;

/// A spot ink channel: the plate, the ink name from the PDF as is, and the CMYK equivalent (frac
/// 0…32760).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PsdSpot {
    pub plate: usize,
    pub name: Vec<u8>,
    pub equivalent: Equivalent,
}

/// The channels of a PSD file: the process plates C, M, Y, K and the page spot inks (in any order:
/// in the file they go by ascending bytes of the name).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PsdChannels {
    pub process: [usize; 4],
    pub spots: Vec<PsdSpot>,
}

impl PsdChannels {
    /// Spot inks in channel order: by ascending bytes of the name, as in gs (measured, P1).
    pub fn sorted_spots(&self) -> Vec<&PsdSpot> {
        let mut spots: Vec<&PsdSpot> = self.spots.iter().collect();
        spots.sort_by(|a, b| a.name.cmp(&b.name));
        spots
    }

    /// Plates in the channel order of the file.
    pub fn order(&self) -> Vec<usize> {
        let mut order = self.process.to_vec();
        order.extend(self.sorted_spots().iter().map(|s| s.plate));
        order
    }
}

/// The limits of the format description: sides 1…30 000, channels (4 + spot inks) up to 56, name
/// up to 255 bytes.
pub fn psd_check(w: u32, h: u32, names: &[&[u8]]) -> Result<(), Error> {
    let side = w.max(h);
    if side > PSD_MAX_SIDE {
        return Err(Error::Size {
            what: "PSD side",
            need: u64::from(side),
            limit: u64::from(PSD_MAX_SIDE),
        });
    }
    let channels = 4 + names.len();
    if channels > PSD_MAX_CHANNELS {
        return Err(Error::Size {
            what: "PSD channels",
            need: channels as u64,
            limit: PSD_MAX_CHANNELS as u64,
        });
    }
    if let Some(long) = names.iter().map(|n| n.len()).find(|&n| n > PSD_NAME_MAX) {
        return Err(Error::Size {
            what: "PSD channel name",
            need: long as u64,
            limit: PSD_NAME_MAX as u64,
        });
    }
    Ok(())
}

/// The exact size of a PSD file `w × h` with the spot inks `names` and an ICC profile of length
/// `icc`.
pub fn psd_size(w: u32, h: u32, bits: Bits, names: &[&[u8]], icc: Option<usize>) -> u64 {
    let resource = |size: u64| 12 + size + size % 2;
    let names_size: u64 = names.iter().map(|n| 1 + n.len() as u64).sum();
    let mut resources = resource(names_size) + resource(14 * names.len() as u64) + resource(16);
    if let Some(len) = icc {
        resources += resource(len as u64);
    }
    let channels = 4 + names.len() as u64;
    let data = channels
        .saturating_mul(u64::from(w))
        .saturating_mul(u64::from(h))
        .saturating_mul(u64::from(bits.bytes()));
    (26 + 4 + 4 + resources + 4 + 2).saturating_add(data)
}

/// The value of 1007 by the equivalent: 65535 − ⌊e·65535/32760 + ½⌋ (gs measurement).
fn display_value(e: u16) -> u16 {
    let scaled = (2 * u64::from(e) * 65_535 + u64::from(FULL)) / (2 * u64::from(FULL));
    65_535 - u16::try_from(scaled.min(65_535)).unwrap_or(u16::MAX)
}

/// A resource block: `8BIM`, the number, an empty name (two zeros), the size without padding, the
/// data, a padding byte at an odd size.
fn resource(out: &mut Vec<u8>, id: u16, data: &[u8]) {
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

/// The header and everything before the planes: header, sections, resources, compression 0.
fn head(
    w: u32,
    h: u32,
    bits: Bits,
    ppi: [f64; 2],
    spots: &[&PsdSpot],
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, Error> {
    let channels = u16::try_from(4 + spots.len())
        .map_err(|_| Error::Usage(format!("channels {}", 4 + spots.len())))?;
    // Resource 1005: round(r·65,536) in 16.16 per axis, as gs (measured with and without a
    // downscale: trunc misses 5 of 12 axis values).
    let fixed = |r: f64| {
        let v = (r * 65_536.0).round();
        if v >= 0.0 && v <= f64::from(u32::MAX) {
            Ok(v as u32)
        } else {
            Err(Error::Usage(format!("ppi {r} does not fit in 16.16")))
        }
    };
    let fixed = [fixed(ppi[0])?, fixed(ppi[1])?];
    let mut names = Vec::new();
    let mut display = Vec::new();
    for spot in spots {
        names.push(u8::try_from(spot.name.len()).unwrap_or(u8::MAX));
        names.extend_from_slice(&spot.name);
        display.extend_from_slice(&2u16.to_be_bytes());
        for e in spot.equivalent.0 {
            display.extend_from_slice(&display_value(e).to_be_bytes());
        }
        display.extend_from_slice(&0u16.to_be_bytes());
        display.extend_from_slice(&[2, 0]);
    }
    let mut resolution = Vec::with_capacity(16);
    for axis in fixed {
        resolution.extend_from_slice(&axis.to_be_bytes());
        resolution.extend_from_slice(&1u16.to_be_bytes());
        resolution.extend_from_slice(&1u16.to_be_bytes());
    }
    let mut resources = Vec::new();
    resource(&mut resources, 1006, &names);
    resource(&mut resources, 1007, &display);
    resource(&mut resources, 1005, &resolution);
    if let Some(icc) = icc {
        resource(&mut resources, 1039, icc);
    }

    let mut out = Vec::with_capacity(40 + resources.len());
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&channels.to_be_bytes());
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&(u16::from(bits.bytes()) * 8).to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(
        &u32::try_from(resources.len())
            .map_err(|_| Error::Usage("PSD resources exceed 4 GiB".into()))?
            .to_be_bytes(),
    );
    out.extend_from_slice(&resources);
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    Ok(out)
}

/// A PSD file being written: the header is written; rows accumulate by channels until the threshold
/// or the end of a call.
pub(crate) struct PsdFile<W> {
    out: Out<W>,
    /// The start of the planes.
    data: u64,
    h: u64,
    /// Bytes of a row of one channel.
    plane_row: usize,
    /// The call's rows by channels.
    planes: Vec<Vec<u8>>,
    /// The first row in `planes`.
    first: u64,
    /// Rows in `planes`.
    held: u64,
    /// The byte threshold of `planes` — [`PSD_FLUSH_BYTES`].
    flush_at: usize,
}

impl<W: Write + Seek> PsdFile<W> {
    pub(crate) fn start(
        mut out: Out<W>,
        (w, h): (u32, u32),
        bits: Bits,
        ppi: [f64; 2],
        channels: &PsdChannels,
        icc: Option<&[u8]>,
    ) -> Result<Self, Error> {
        let spots = channels.sorted_spots();
        let names: Vec<&[u8]> = spots.iter().map(|s| s.name.as_slice()).collect();
        psd_check(w, h, &names)?;
        let head = head(w, h, bits, ppi, &spots, icc)?;
        out.write(&head)?;
        let plane_row = w as usize * usize::from(bits.bytes());
        Ok(PsdFile {
            data: out.len(),
            out,
            h: u64::from(h),
            plane_row,
            planes: vec![Vec::new(); 4 + spots.len()],
            first: 0,
            held: 0,
            flush_at: PSD_FLUSH_BYTES,
        })
    }

    /// A row of all channels one after another in file values.
    pub(crate) fn row(&mut self, data: &[u8]) -> Result<(), Error> {
        let parts = data.chunks(self.plane_row.max(1));
        if data.len() != self.plane_row * self.planes.len() {
            return Err(Error::Codec(format!(
                "PSD row is {} bytes, need {}",
                data.len(),
                self.plane_row * self.planes.len()
            )));
        }
        for (plane, part) in self.planes.iter_mut().zip(parts) {
            plane
                .try_reserve(part.len())
                .map_err(|_| Error::Codec("no memory for the PSD rows".into()))?;
            plane.extend_from_slice(part);
        }
        self.held += 1;
        if self.held as usize * data.len() >= self.flush_at {
            self.flush()?;
        }
        Ok(())
    }

    /// Accumulated rows — a block per channel at their place in the file.
    pub(crate) fn flush(&mut self) -> Result<(), Error> {
        if self.held == 0 {
            return Ok(());
        }
        let row = self.plane_row as u64;
        for (k, plane) in self.planes.iter_mut().enumerate() {
            let at = self.data + (k as u64 * self.h + self.first) * row;
            self.out.write_at(at, plane)?;
            plane.clear();
        }
        self.first += self.held;
        self.held = 0;
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<(W, u64), Error> {
        self.flush()?;
        if self.first != self.h {
            return Err(Error::Codec(format!(
                "PSD rows {} of {}",
                self.first, self.h
            )));
        }
        self.out.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_value_matches_gs_measure() {
        // `Gold` [0 0.2 0.8 0.1] in frac 32760 → `ffff cccc 3333 e665`.
        let e = [0u16, 6552, 26208, 3276];
        let got: Vec<u16> = e.iter().map(|&v| display_value(v)).collect();
        assert_eq!(got, [0xffff, 0xcccc, 0x3333, 0xe665]);
    }

    /// A sink that counts write calls.
    struct Counted {
        inner: std::io::Cursor<Vec<u8>>,
        writes: usize,
    }

    impl Write for Counted {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writes += 1;
            self.inner.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Counted {
        fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    /// All rows of a page in one call: with a threshold less than the page the planes go out in
    /// several writes per channel (not the whole page in memory), the bytes of the file are the
    /// same.
    fn one_call(flush_at: Option<usize>) -> (Vec<u8>, usize) {
        let (w, h) = (3u32, 8u32);
        let channels = PsdChannels {
            process: [0, 1, 2, 3],
            spots: vec![PsdSpot {
                plate: 4,
                name: b"Gold".to_vec(),
                equivalent: Equivalent([0, 6552, 26208, 3276]),
            }],
        };
        let sink = Counted {
            inner: std::io::Cursor::new(Vec::new()),
            writes: 0,
        };
        let out = Out::new(sink, crate::out::Budget::new(u64::MAX));
        let mut file =
            PsdFile::start(out, (w, h), Bits::Eight, [72.0; 2], &channels, None).unwrap();
        if let Some(at) = flush_at {
            file.flush_at = at;
        }
        let head = file.out.len();
        for y in 0..h {
            let row: Vec<u8> = (0..5 * w).map(|i| (y * 16 + i) as u8).collect();
            file.row(&row).unwrap();
        }
        let (sink, len) = file.finish().unwrap();
        let bytes = sink.inner.into_inner();
        assert_eq!(len, head + u64::from(5 * w * h));
        (bytes, sink.writes)
    }

    #[test]
    fn rows_flush_by_threshold() {
        let (whole, whole_writes) = one_call(None);
        // The threshold is two rows of all channels: 4 blocks per channel instead of one.
        let (parts, parts_writes) = one_call(Some(2 * 5 * 3));
        assert_eq!(parts, whole);
        assert!(
            parts_writes > whole_writes,
            "{parts_writes} ≤ {whole_writes}"
        );
    }
}
