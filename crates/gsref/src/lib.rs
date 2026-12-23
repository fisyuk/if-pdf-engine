//! Stand for comparing with Ghostscript: the gs reference by a pinned build, the raster of the
//! compared side by channels and the class of each difference.
//!
//! For development only: Ghostscript (AGPL) is an external program, its code is not taken.
//! Platform-specific code only through `cfg!()` in function bodies: the crate builds everywhere,
//! but the manifest and the reference are computed only on macOS.
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

use std::fmt;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

pub mod aa;
pub mod arbiter;
pub mod cache;
pub mod classes;
pub mod cli;
pub mod fonts;
pub mod gs;
pub mod inks;
pub mod inputs;
pub mod manifest;
pub mod progress;
pub mod read;
pub mod recipe;
pub mod report;
pub mod run;
pub mod sample;
pub mod side;
pub mod smooth;

pub use aa::{AaResult, AaThresholds, SignGroup, SignTest, compare_aa, compare_aa_units};
pub use arbiter::rows::{CHECK_BAND, Mix, check_bound, check_rows};
pub use cache::{Cache, FetchedRows, Options, fetch_rows, reference, reference_full};
pub use classes::stream::{
    Comparator, Head, RenderedRows, RowSource, Rows, StreamError, Streamed, bound,
};
pub use classes::{COMPOSITE, Thresholds, UnitResult, UnitResults, Verdict, compare};
pub use manifest::{Manifest, manifest};
pub use read::rows::{Band, PageRows, PlaneRows};
pub use recipe::{Annots, Device, Frame, Media, PageBox, Profiles, Recipe};
pub use smooth::{INTERPOLATE, Levels, SMOOTH_SHADE, Smooth, SmoothStats, Source, compare_smooth};

/// Bit depth of a raster.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Bits {
    Eight,
    Sixteen,
}

impl Bits {
    /// The largest sample value.
    pub fn max(self) -> u32 {
        match self {
            Self::Eight => 255,
            Self::Sixteen => 65535,
        }
    }

    /// Number of bits of a sample.
    pub fn depth(self) -> u8 {
        match self {
            Self::Eight => 8,
            Self::Sixteen => 16,
        }
    }
}

/// Samples of one plane by rows from top to bottom: colourant, 0 — no colourant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
}

impl Samples {
    pub fn len(&self) -> usize {
        match self {
            Self::U8(values) => values.len(),
            Self::U16(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn bits(&self) -> Bits {
        match self {
            Self::U8(_) => Bits::Eight,
            Self::U16(_) => Bits::Sixteen,
        }
    }

    /// There is no sample with colourant.
    pub fn is_blank(&self) -> bool {
        match self {
            Self::U8(values) => values.iter().all(|&v| v == 0),
            Self::U16(values) => values.iter().all(|&v| v == 0),
        }
    }

    /// An empty plane of the same bit depth.
    pub fn blank(bits: Bits, len: usize) -> Self {
        match bits {
            Bits::Eight => Self::U8(vec![0; len]),
            Bits::Sixteen => Self::U16(vec![0; len]),
        }
    }
}

/// Plane: a colourant plate or an RGB channel. The name is bytes as they are.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plane {
    pub name: Vec<u8>,
    pub ink: Samples,
}

/// Raster of a page: plates (process and spot) or RGB (`R`, `G`, `B`); for `tiffsep` also the CMYK
/// composite.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub bits: Bits,
    pub plates: Vec<Plane>,
    pub rgb: Option<Vec<Plane>>,
    /// Composite: for the reference — `p<N>.tif` of the recipe `tiffsep` ([`reference_full`]), for
    /// the side — if it gave one.
    pub composite: Option<Composite>,
}

impl Rendered {
    /// Number of samples of one plane.
    pub fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// All planes: plates, then RGB channels.
    pub fn planes(&self) -> impl Iterator<Item = &Plane> {
        self.plates.iter().chain(self.rgb.iter().flatten())
    }

    /// The size and bit depth of each plane agree with the raster header.
    pub fn check(&self) -> Result<(), String> {
        let area =
            usize::try_from(self.area()).map_err(|_| "the raster is too large".to_string())?;
        for plane in self.planes() {
            if plane.ink.len() != area {
                return Err(format!(
                    "plane {} has {} samples instead of {area}",
                    inks::encode(&plane.name),
                    plane.ink.len()
                ));
            }
            if plane.ink.bits() != self.bits {
                return Err(format!(
                    "plane {} has a different bit depth",
                    inks::encode(&plane.name)
                ));
            }
        }
        if let Some(rgb) = &self.rgb
            && rgb.len() != 3
        {
            return Err(format!("RGB channels {} instead of 3", rgb.len()));
        }
        if let Some(composite) = &self.composite
            && ((composite.width, composite.height) != (self.width, self.height)
                || composite.cmyk.len() as u64 != self.area() * 4)
        {
            return Err("the composite is of a different size than the raster".into());
        }
        Ok(())
    }
}

/// 8-bit CMYK composite: `p<N>.tif` of `tiffsep` or the composite of the side. Compared as the
/// unit [`COMPOSITE`] — a tuple of four channels, if both sides gave it (the reference has it
/// only with the recipe `tiffsep`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Composite {
    pub width: u32,
    pub height: u32,
    /// C, M, Y, K per pixel, rows from top to bottom; colourant as it is.
    pub cmyk: Vec<u8>,
    /// CMYK equivalents of the spot colourants in frac 0…32760 (`%%SeparationColor`) in plate order
    /// after the process ones; for the side — empty.
    pub colors: Vec<[u16; 4]>,
}

/// Hash of the composite: sha256 of `gsref-composite-1`, the width and height (`u32` BE) and the
/// bytes C, M, Y, K per pixel (on the model of [`plane_hash`]).
pub fn composite_hash(composite: &Composite) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"gsref-composite-1");
    hasher.update(composite.width.to_be_bytes());
    hasher.update(composite.height.to_be_bytes());
    hasher.update(&composite.cmyk);
    hasher.finalize().into()
}

/// Input file: a copy in the input store (`<inputs>/<sha256>.pdf`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Input {
    pub path: PathBuf,
    pub label: Option<String>,
    pub sha256: [u8; 32],
    pub tags: Vec<String>,
}

impl Input {
    /// Name of an input in the report: the label, otherwise the first 12 characters of the sha256.
    pub fn name(&self) -> String {
        match &self.label {
            Some(label) => label.clone(),
            None => hex(&self.sha256).chars().take(12).collect(),
        }
    }
}

/// Stand error: the run is impossible (exit code 2). `code` is the machine code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

/// Why there is no reference.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefError {
    /// A page result 'no reference' with a code (`gs.exit`, `gs.spots`…) is not a stand error.
    NoReference { code: &'static str, complaint: bool },
    /// Cache or launch error: the run is impossible.
    Cache(Error),
}

impl From<Error> for RefError {
    fn from(error: Error) -> Self {
        Self::Cache(error)
    }
}

/// sha256 of the bytes.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Lower-case hexadecimal digits.
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Parsing 64 hexadecimal digits.
pub fn parse_sha256(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (slot, pair) in out.iter_mut().zip(bytes.chunks(2)) {
        let pair = std::str::from_utf8(pair).ok()?;
        *slot = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

/// Hash of a plane: sha256 of `gsref-plane-1`, the length of the name (`u32` BE), the name, the
/// width and height (`u32` BE), the bit depth (`u8`) and the colourant values (a byte or `u16`
/// BE).
pub fn plane_hash(width: u32, height: u32, bits: Bits, plane: &Plane) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"gsref-plane-1");
    let name_len = u32::try_from(plane.name.len()).unwrap_or(u32::MAX);
    hasher.update(name_len.to_be_bytes());
    hasher.update(&plane.name);
    hasher.update(width.to_be_bytes());
    hasher.update(height.to_be_bytes());
    hasher.update([bits.depth()]);
    match &plane.ink {
        Samples::U8(values) => hasher.update(values),
        Samples::U16(values) => {
            let mut buffer = Vec::with_capacity(values.len().min(1 << 20) * 2);
            for chunk in values.chunks(1 << 20) {
                buffer.clear();
                for value in chunk {
                    buffer.extend_from_slice(&value.to_be_bytes());
                }
                hasher.update(&buffer);
            }
        }
    }
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha_text_round_trip() {
        let digest = sha256(b"abc");
        assert_eq!(
            hex(&digest),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(parse_sha256(&hex(&digest)), Some(digest));
        assert_eq!(parse_sha256("xyz"), None);
    }

    #[test]
    fn plane_hash_covers_every_field() {
        let plane = Plane {
            name: b"Die".to_vec(),
            ink: Samples::U8(vec![0, 1, 2, 3]),
        };
        let base = plane_hash(2, 2, Bits::Eight, &plane);
        assert_ne!(base, plane_hash(4, 1, Bits::Eight, &plane));
        assert_ne!(base, plane_hash(2, 2, Bits::Sixteen, &plane));
        let renamed = Plane {
            name: b"Die2".to_vec(),
            ..plane.clone()
        };
        assert_ne!(base, plane_hash(2, 2, Bits::Eight, &renamed));
        let wide = Plane {
            name: b"Die".to_vec(),
            ink: Samples::U16(vec![0, 1, 2, 3]),
        };
        assert_ne!(base, plane_hash(2, 2, Bits::Eight, &wide));
    }
}
