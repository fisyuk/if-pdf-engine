//! Unit tests of `ifpdf-jpeg`. The inputs are synthetic, built by the test; the reference is
//! Homebrew 3.2.1 `cjpeg`/`djpeg` (macOS only).

mod bands;
mod golden;
mod homebrew;
mod robust;
mod scaled;
mod threads;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{EncodeOptions, Image, Pixels, Subsampling};

/// An xorshift64 generator with a seed in the test.
pub(crate) struct XorShift(pub u64);

impl XorShift {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn byte(&mut self) -> u8 {
        (self.next() >> 56) as u8
    }
}

/// A synthetic image.
pub(crate) struct Img {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub data: Vec<u8>,
}

impl Img {
    pub fn image(&self) -> Image<'_> {
        Image {
            width: self.width,
            height: self.height,
            pixels: self.pixels,
            data: &self.data,
        }
    }
}

pub(crate) const SIZES: [(u32, u32); 3] = [(333, 217), (64, 64), (17, 9)];
pub(crate) const PATTERNS: [&str; 4] = ["gradient", "noise", "edges", "mix"];

fn components(pixels: Pixels) -> usize {
    match pixels {
        Pixels::Gray => 1,
        Pixels::Rgb => 3,
        Pixels::Cmyk => 4,
    }
}

/// The value of channel `c` at the point (x, y) by pattern.
fn sample(pattern: &str, x: u32, y: u32, c: usize, w: u32, h: u32, rng: &mut XorShift) -> u8 {
    let gx = (x * 255) / (w - 1).max(1);
    let gy = (y * 255) / (h - 1).max(1);
    let c32 = u32::try_from(c).unwrap();
    match pattern {
        "gradient" => ((gx * (c32 + 1) + gy * (3 - c32.min(3)) + c32 * 40) % 256) as u8,
        "noise" => rng.byte(),
        "edges" => {
            if ((x / 7) + (y / 5) + c32).is_multiple_of(2) {
                16
            } else {
                240
            }
        }
        _ => {
            let base = (gx + gy * c32 + c32 * 60) % 256;
            u8::try_from((base + u32::from(rng.byte() >> 3)).min(255)).unwrap()
        }
    }
}

/// All synthetic images of a layout: 4 patterns × 3 sizes. For CMYK the K channel is held in
/// 230…255.
pub(crate) fn images(pixels: Pixels) -> Vec<Img> {
    let n = components(pixels);
    let mut out = Vec::new();
    for (p, pattern) in PATTERNS.iter().enumerate() {
        for (w, h) in SIZES {
            let mut rng = XorShift(0x0123_4567_89AB_CDEF ^ ((p as u64) << 32) ^ u64::from(w * h));
            let mut data = Vec::with_capacity((w * h) as usize * n);
            for y in 0..h {
                for x in 0..w {
                    for c in 0..n {
                        let v = sample(pattern, x, y, c, w, h, &mut rng);
                        data.push(if pixels == Pixels::Cmyk && c == 3 {
                            230 + v % 26
                        } else {
                            v
                        });
                    }
                }
            }
            out.push(Img {
                name: format!("{pattern}-{w}x{h}"),
                width: w,
                height: h,
                pixels,
                data,
            });
        }
    }
    out
}

/// PGM (gray) or PPM (RGB) for `cjpeg`.
pub(crate) fn pnm(img: &Img) -> Vec<u8> {
    let magic = match img.pixels {
        Pixels::Gray => "P5",
        Pixels::Rgb => "P6",
        Pixels::Cmyk => panic!("PNM has no CMYK"),
    };
    let mut out = format!("{magic}\n{} {}\n255\n", img.width, img.height).into_bytes();
    out.extend_from_slice(&img.data);
    out
}

/// The PGM/PPM body: (width, height, components, bytes).
pub(crate) fn pnm_body(bytes: &[u8]) -> (u32, u32, usize, Vec<u8>) {
    let channels = match bytes.get(..2) {
        Some(b"P5") => 1,
        Some(b"P6") => 3,
        other => panic!("not PNM: {other:?}"),
    };
    let mut pos = 2;
    let mut fields = Vec::new();
    while fields.len() < 3 {
        while bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        fields.push(
            std::str::from_utf8(&bytes[start..pos])
                .unwrap()
                .parse::<u32>()
                .unwrap(),
        );
    }
    pos += 1;
    assert_eq!(fields[2], 255, "maxval");
    (fields[0], fields[1], channels, bytes[pos..].to_vec())
}

pub(crate) fn options(quality: u8, subsampling: Subsampling) -> EncodeOptions {
    EncodeOptions {
        quality,
        subsampling,
        ..EncodeOptions::default()
    }
}

/// The `-sample` argument of `cjpeg` for a facade sampling.
pub(crate) fn sample_arg(subsampling: Subsampling) -> &'static str {
    match subsampling {
        Subsampling::S444 => "1x1",
        Subsampling::S422 => "2x1",
        Subsampling::S420 => "2x2",
    }
}

/// Homebrew 3.2.1 `cjpeg` and `djpeg` with a temporary folder `temp_dir()/pdfe-jpeg-<test>-<pid>`.
pub(crate) struct Tools {
    dir: PathBuf,
    counter: AtomicUsize,
}

const BIN: &str = "/opt/homebrew/opt/jpeg-turbo/bin";

impl Tools {
    pub fn open(test: &str) -> Tools {
        for tool in ["cjpeg", "djpeg"] {
            let out = Command::new(Path::new(BIN).join(tool))
                .arg("-version")
                .output()
                .unwrap_or_else(|e| panic!("{BIN}/{tool}: {e} — no Homebrew jpeg-turbo"));
            let text = String::from_utf8_lossy(&out.stderr).into_owned()
                + &String::from_utf8_lossy(&out.stdout);
            assert!(text.contains("version 3.2.1"), "{tool} -version: {text}");
        }
        let dir = std::env::temp_dir().join(format!("pdfe-jpeg-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Tools {
            dir,
            counter: AtomicUsize::new(0),
        }
    }

    fn file(&self, ext: &str) -> PathBuf {
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        self.dir.join(format!("{n}.{ext}"))
    }

    fn run(&self, tool: &str, args: &[&str], input: &[u8], in_ext: &str, out_ext: &str) -> Vec<u8> {
        let src = self.file(in_ext);
        let dst = self.file(out_ext);
        fs::write(&src, input).unwrap();
        let out = Command::new(Path::new(BIN).join(tool))
            .args(args)
            .arg("-outfile")
            .arg(&dst)
            .arg(&src)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{tool} {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let bytes = fs::read(&dst).unwrap();
        let _ = fs::remove_file(&src);
        let _ = fs::remove_file(&dst);
        bytes
    }

    /// `cjpeg <args>` from PGM/PPM.
    pub fn cjpeg(&self, input: &[u8], args: &[&str]) -> Vec<u8> {
        self.run("cjpeg", args, input, "pnm", "jpg")
    }

    /// `djpeg` (PNM) from JPEG.
    pub fn djpeg(&self, jpeg: &[u8]) -> Vec<u8> {
        self.run("djpeg", &["-pnm"], jpeg, "jpg", "pnm")
    }
}

impl Drop for Tools {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn library_reports_upstream() {
    let upstream = crate::vendor_check::read_upstream(&crate::vendor_check::vendor_dir()).unwrap();
    let lib = crate::library();
    assert_eq!(lib.name, upstream.formula);
    assert_eq!(lib.version, upstream.version);
    assert_eq!((lib.name, lib.version), ("jpeg-turbo", "3.2.1"));
}

/// Gray is always 1×1: `encode(gray, S420)` = `encode(gray, S444)` (R7).
#[test]
fn gray_ignores_subsampling() {
    for img in images(Pixels::Gray) {
        let a = crate::encode(&img.image(), &options(75, Subsampling::S420)).unwrap();
        let b = crate::encode(&img.image(), &options(75, Subsampling::S444)).unwrap();
        assert_eq!(a, b, "{}", img.name);
    }
}

/// The JFIF density: units 1, densities 300 and 300 by the APP0 JFIF layout (ITU-T T.871:
/// identifier 5 bytes, version 2, units 1, X 2, Y 2).
#[test]
fn ppi_goes_to_jfif() {
    for pixels in [Pixels::Gray, Pixels::Rgb] {
        let img = &images(pixels)[0];
        let opts = EncodeOptions {
            ppi: Some(300),
            ..EncodeOptions::default()
        };
        let jpeg = crate::encode(&img.image(), &opts).unwrap();
        assert_eq!(
            &jpeg[..4],
            &[0xFF, 0xD8, 0xFF, 0xE0],
            "{pixels:?}: SOI and APP0"
        );
        assert_eq!(&jpeg[6..11], b"JFIF\0", "{pixels:?}");
        assert_eq!(jpeg[13], 1, "{pixels:?}: units byte is 1 (per inch)");
        assert_eq!(
            u16::from_be_bytes([jpeg[14], jpeg[15]]),
            300,
            "{pixels:?}: X"
        );
        assert_eq!(
            u16::from_be_bytes([jpeg[16], jpeg[17]]),
            300,
            "{pixels:?}: Y"
        );
        let plain = crate::encode(&img.image(), &EncodeOptions::default()).unwrap();
        assert_eq!(plain[13], 0, "{pixels:?}: without ppi — without units");
    }
    let cmyk = &images(Pixels::Cmyk)[0];
    let opts = EncodeOptions {
        ppi: Some(300),
        ..EncodeOptions::default()
    };
    let err = crate::encode(&cmyk.image(), &opts).unwrap_err();
    assert_eq!(err.kind, crate::ErrorKind::Usage, "{err}");
}

/// Row-by-row compression: [`crate::Encoder`] with any slicing of rows gives the same bytes as
/// [`crate::encode`] on the whole image: gray, RGB, CMYK, three samplings, with and without
/// density, YCC and without.
#[test]
fn rows_encoder_is_encode() {
    for pixels in [Pixels::Gray, Pixels::Rgb, Pixels::Cmyk] {
        for img in images(pixels) {
            let stride = img.width as usize * components(pixels);
            for options in [
                EncodeOptions::default(),
                EncodeOptions {
                    quality: 100,
                    subsampling: Subsampling::S444,
                    ycc: Some(pixels != Pixels::Gray),
                    ppi: (pixels != Pixels::Cmyk).then_some(300),
                },
                EncodeOptions {
                    quality: 30,
                    subsampling: Subsampling::S422,
                    ycc: (pixels != Pixels::Gray).then_some(false),
                    ppi: None,
                },
            ] {
                let whole = crate::encode(&img.image(), &options).unwrap();
                for rows in [1usize, 7, 16, img.height as usize] {
                    let mut enc =
                        crate::Encoder::new(img.width, img.height, pixels, &options).unwrap();
                    let mut out = Vec::new();
                    for chunk in img.data.chunks(rows * stride) {
                        enc.write_rows(chunk).unwrap();
                        out.extend_from_slice(enc.output());
                        enc.consume();
                    }
                    enc.finish().unwrap();
                    out.extend_from_slice(enc.output());
                    assert_eq!(out, whole, "{} {pixels:?} {options:?} by {rows}", img.name);
                }
            }
        }
    }
}

/// Wrong calls of row-by-row compression give `Usage`, without a panic: extra rows, an incomplete
/// row, an end before the last row.
#[test]
fn rows_encoder_usage() {
    let options = EncodeOptions::default();
    let mut enc = crate::Encoder::new(4, 2, Pixels::Gray, &options).unwrap();
    let usage = |r: Result<(), crate::Error>| {
        assert_eq!(r.unwrap_err().kind, crate::ErrorKind::Usage);
    };
    usage(enc.write_rows(&[0; 3]));
    usage(enc.write_rows(&[0; 12]));
    enc.write_rows(&[0; 4]).unwrap();
    usage(enc.finish());
    enc.write_rows(&[0; 4]).unwrap();
    usage(enc.write_rows(&[0; 4]));
    enc.finish().unwrap();
    assert!(crate::Encoder::new(0, 2, Pixels::Gray, &options).is_err());
}
