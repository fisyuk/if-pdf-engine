//! The form of a file by its real size, with the limit of a classic file as a parameter.
//!

use std::io::{Cursor, SeekFrom};

use gsref::Samples;

use super::*;
use crate::tiff_pages::tests::Sparse;

/// A sink that counts what is written into it and refuses `seek` when told to.
struct Counted {
    file: Cursor<Vec<u8>>,
    written: u64,
    seeks: bool,
}

impl Write for Counted {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.written += data.len() as u64;
        self.file.write(data)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Counted {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        if !self.seeks {
            return Err(std::io::Error::other("a pipe"));
        }
        self.file.seek(pos)
    }
}

const W: u32 = 600;
const H: u32 = 250;

/// A gray plate of three strips with a profile of an odd length: most of the estimate is not used.
fn plate() -> Vec<u8> {
    let row = |y: u32| (0..W).map(move |x| if x < 40 { (x * y) as u8 } else { 255 });
    (0..H).flat_map(row).collect()
}

/// The plate as a file with the classic limit `limit`.
fn write(limit: u64, force_big: bool, seeks: bool) -> Result<(Vec<u8>, u64), Error> {
    let layout = Layout {
        w: W,
        h: H,
        samples: 1,
        bits: Bits::Eight,
        photometric: 1,
        compression: TiffCompression::Lzw,
        ppi: [300.0; 2],
        inkset: false,
        one_bit: None,
    };
    let sink = Counted {
        file: Cursor::new(Vec::new()),
        written: 0,
        seeks,
    };
    let icc = Some(Arc::from(vec![9u8; 777]));
    let mut out = Out::new(sink, Budget::new(u64::MAX));
    let mut file = TiffFile::start_at(layout, icc, force_big, limit, &mut out)?;
    let plate = plate();
    let mut lzw = None;
    for rows in plate.chunks(file.rps() * W as usize) {
        let mut strip = Strip::begin(TiffCompression::Lzw, &mut lzw)?;
        strip.row(rows)?;
        let bytes = strip.finish()?;
        file.strip(&mut out, &bytes)?;
    }
    assert_eq!(file.done(), 3);
    file.finish(&mut out)?;
    let (sink, len) = out.finish()?;
    let bytes = sink.file.into_inner();
    assert_eq!(bytes.len() as u64, len);
    Ok((bytes, sink.written))
}

/// A file the estimate starts as BigTIFF ends as classic when its classic length is within the
/// limit, to the byte, and stays BigTIFF over it or when BigTIFF was asked for.
#[test]
fn form_is_by_the_real_size() {
    // The length does not depend on the limit while the file starts as BigTIFF: any limit under
    // the estimate and over the real size gives it.
    let (classic, _) = write(100_000, false, true).unwrap();
    let len = classic.len() as u64;
    let estimate = worst_size(Format::Tiff(TiffCompression::Lzw), W, H, Bits::Eight, 1);
    assert!(len < 100_000 && 100_000 < estimate, "{len}");

    let (bytes, written) = write(len, false, true).unwrap();
    assert!(bytes == classic);
    assert_eq!(written, len + 16, "the strips are written once");
    assert_eq!(&bytes[..4], b"II\x2a\x00");
    assert_eq!(&bytes[8..16], &[0; 8], "the rest of the header area");
    let at = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let entry = &bytes[at + 2 + 5 * 12..][..12];
    assert_eq!(
        &entry[..8],
        b"\x11\x01\x04\x00\x03\x00\x00\x00",
        "273 LONG 3"
    );
    let values = u32::from_le_bytes(entry[8..].try_into().unwrap()) as usize;
    assert_eq!(&bytes[values..values + 4], &16u32.to_le_bytes(), "strip 1");

    let same_samples = |bytes: &[u8]| {
        let gray = gsref::read::tiff(bytes, u64::from(W * H)).unwrap();
        assert_eq!((gray.width, gray.height), (W, H));
        let ink: Vec<u8> = plate().iter().map(|v| 255 - v).collect();
        assert!(gray.ink == Samples::U8(ink));
    };
    same_samples(&bytes);
    for (limit, force_big) in [(len - 1, false), (len, true)] {
        let (bytes, written) = write(limit, force_big, true).unwrap();
        assert_eq!(&bytes[..4], b"II\x2b\x00", "limit {limit}, {force_big}");
        assert_eq!(written, bytes.len() as u64 + 8, "the offset in the header");
        same_samples(&bytes);
    }
    assert_eq!(
        write(len, false, false),
        Err(Error::Io("a pipe".into())),
        "a header that is not patched is not a file"
    );
}

/// A file started as BigTIFF whose strips end under 2³² and whose classic IFD does not is the file
/// BigTIFF was asked for, wherever in the IFD the limit falls.
#[test]
fn an_ifd_across_the_limit_stays_bigtiff() {
    let write = |end: u64, force_big: bool| {
        let layout = Layout {
            w: 3_000_000_000,
            h: 1,
            samples: 1,
            bits: Bits::Eight,
            photometric: 1,
            compression: TiffCompression::Lzw,
            ppi: [300.0; 2],
            inkset: false,
            one_bit: None,
        };
        let mut out = Out::new(Sparse::default(), Budget::new(u64::MAX));
        let icc = Some(Arc::from(vec![9u8; 777]));
        let mut file = TiffFile::start(layout, icc, force_big, &mut out).unwrap();
        file.strip(&mut out, &[1, 2]).unwrap();
        out.write_at(end - 1, &[7]).unwrap();
        file.finish(&mut out).unwrap();
        out.finish().unwrap().0
    };
    let form = |file: &Sparse| file.blocks[&0][2];
    let small = write(4096, false);
    let last = (TIFF_MAX - (small.len - 4096)) / 2 * 2;
    let classic = write(last, false);
    assert_eq!((form(&small), form(&classic)), (42, 42));
    assert!(classic.len <= TIFF_MAX);
    for end in (last + 2..=1 << 32).step_by(2) {
        let (got, want) = (write(end, false), write(end, true));
        assert_eq!(form(&got), 43, "end {end}");
        assert!(
            got.len == want.len && got.blocks == want.blocks,
            "end {end}"
        );
    }
}
