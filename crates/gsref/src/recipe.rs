//! Recipe of a reference: device, resolution, box, annotations, anti-aliasing, profiles, its gs
//! keys and the cache key (R4).
use std::path::{Path, PathBuf};

use crate::{Bits, Error, hex, sha256};

/// Single-pass reference of plates: gs keeps a page frame up to 2·10⁹ bytes whole, a larger one
/// it cuts into bands. It was 10¹⁵: gs opens the device at Letter and kept a 64-component frame
/// whole at any resolution — psdcmyk16 600 dpi ≈ 4.3 GB, 4800 dpi ≈ 275 GB on any page.
///
///
pub const MAX_BITMAP: &str = "-dMaxBitmap=2000000000";

/// The bound from [`MAX_BITMAP`], bytes.
pub const MAX_BITMAP_BYTES: u64 = 2_000_000_000;

/// Threshold for 'gs bands': 0.95 · [`MAX_BITMAP_BYTES`] = 1.9·10⁹ bytes — a margin from the bound
/// of `-dMaxBitmap`, where the frame formula (64 components × bytes per sample) is not checked
/// against gs byte for byte.
pub const BANDED_BYTES: u64 = MAX_BITMAP_BYTES / 20 * 19;

/// Key of the single-pass frame: `-dMaxBitmap=10¹⁵` — the page frame whole at any area.
///
pub const SINGLE_BITMAP: &str = "-dMaxBitmap=1000000000000000";

/// Initial frame of 1 × 1 pt: without it at high resolution gs allocates a Letter frame of 64
/// components (38.6 GB at 2540 dpi), and the recipe `2·10⁹` at 600 dpi with a Letter frame beyond
/// the threshold changes the colour of `/CS` groups (§5).
///
pub const ONE_POINT: [&str; 2] = ["-dDEVICEWIDTHPOINTS=1", "-dDEVICEHEIGHTPOINTS=1"];

/// Peak of the single-pass gs per page pixel, bytes: the largest measurement of `tiffsep` is 43 B
/// (`b3-23`, `b3-71`). For `psdcmyk16` — twice (2 bytes per sample).
///
pub const SINGLE_PEAK_PER_PIXEL: u64 = 43;

/// Peak of the gs bands: the band frame is not larger than [`MAX_BITMAP_BYTES`] (measurement
/// 0.05–1.9 GB, §1).
pub const BANDS_PEAK: u64 = MAX_BITMAP_BYTES;

/// The gs frame of the reference.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Frame {
    /// Earlier recipe: `-dMaxBitmap=2·10⁹`, the initial frame Letter (keys and cache as before).
    #[default]
    Recipe,
    /// Single-pass frame: `-dMaxBitmap=10¹⁵`, the initial frame 1 × 1 pt.
    Single,
    /// gs bands: `-dMaxBitmap=2·10⁹`, the initial frame 1 × 1 pt.
    Bands,
}

impl Frame {
    pub fn name(self) -> &'static str {
        match self {
            Self::Recipe => "recipe",
            Self::Single => "single",
            Self::Bands => "bands",
        }
    }

    /// Frame of the reference of a page of `size` pixels (if the side knows it) at `dpi` — before
    /// running gs: at 600 dpi and above or with a gs frame greater than the threshold
    /// [`BANDED_BYTES`] — `single`, otherwise the earlier recipe. For `png16m` — always the earlier
    /// one.
    pub fn choose(device: Device, dpi: u32, size: Option<(u32, u32)>) -> Self {
        if device == Device::Png16m {
            return Self::Recipe;
        }
        let large = size.is_some_and(|(w, h)| device.banded(w, h));
        if dpi >= 600 || large {
            Self::Single
        } else {
            Self::Recipe
        }
    }
}

/// Components of the gs frame for the plate recipe: 4 process colourants and
/// `-dMaxSpots=60`.
pub const GS_COMPONENTS: u64 = 64;

/// The gs device.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Device {
    /// 8 bit, plates one file per colourant.
    Tiffsep,
    /// 16 bit, raw PSD planes.
    Psdcmyk16,
    //
    //
    Png16m,
}

impl Device {
    pub fn name(self) -> &'static str {
        match self {
            Self::Tiffsep => "tiffsep",
            Self::Psdcmyk16 => "psdcmyk16",
            Self::Png16m => "png16m",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "tiffsep" => Self::Tiffsep,
            "psdcmyk16" => Self::Psdcmyk16,
            "png16m" => Self::Png16m,
            _ => return None,
        })
    }

    /// Extension of the output file.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Tiffsep => "tif",
            Self::Psdcmyk16 => "psd",
            Self::Png16m => "png",
        }
    }

    pub fn bits(self) -> Bits {
        match self {
            Self::Psdcmyk16 => Bits::Sixteen,
            Self::Tiffsep | Self::Png16m => Bits::Eight,
        }
    }

    /// The gs frame of a page of `width × height` pixels, bytes: [`GS_COMPONENTS`] × bytes per
    /// sample. `None` — the device has no `-dMaxBitmap` (`png16m`).
    ///
    pub fn frame(self, width: u32, height: u32) -> Option<u64> {
        let bytes = match self {
            Self::Tiffsep => 1,
            Self::Psdcmyk16 => 2,
            Self::Png16m => return None,
        };
        Some(
            u64::from(width)
                .saturating_mul(u64::from(height))
                .saturating_mul(GS_COMPONENTS)
                .saturating_mul(bytes),
        )
    }

    /// Reference 'gs bands': the page frame is greater than [`MAX_BITMAP_BYTES`] — gs cuts it into
    /// bands, each band is a separate fill, and the reference is not single-pass. The threshold is
    /// [`BANDED_BYTES`], with a margin. Such pages are not compared (N5).
    ///
    pub fn banded(self, width: u32, height: u32) -> bool {
        self.frame(width, height)
            .is_some_and(|frame| frame > BANDED_BYTES)
    }

    /// Device keys. For plates — `-dMaxBitmap`: otherwise a page larger than 10⁷ bytes is drawn in
    /// bands, and each band is a separate fill. [`MAX_BITMAP`] is 2·10⁹: a page with a frame up to
    /// 2·10⁹ bytes (64 components × bytes per sample) — in one pass, larger — in bands.
    ///
    ///
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Tiffsep => &[
                "-sDEVICE=tiffsep",
                "-dTIFFDateTime=false",
                "-dPrintSpotCMYK=true",
                "-dMaxSpots=60",
            ],
            Self::Psdcmyk16 => &["-sDEVICE=psdcmyk16", "-dMaxSpots=60"],
            Self::Png16m => &["-sDEVICE=png16m"],
        }
    }
}

/// Page box.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum PageBox {
    Media,
    Crop,
    Trim,
    Bleed,
    Art,
}

impl PageBox {
    pub fn name(self) -> &'static str {
        match self {
            Self::Media => "media",
            Self::Crop => "crop",
            Self::Trim => "trim",
            Self::Bleed => "bleed",
            Self::Art => "art",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "media" => Self::Media,
            "crop" => Self::Crop,
            "trim" => Self::Trim,
            "bleed" => Self::Bleed,
            "art" => Self::Art,
            _ => return None,
        })
    }

    fn arg(self) -> Option<&'static str> {
        match self {
            Self::Media => None,
            Self::Crop => Some("-dUseCropBox"),
            Self::Trim => Some("-dUseTrimBox"),
            Self::Bleed => Some("-dUseBleedBox"),
            Self::Art => Some("-dUseArtBox"),
        }
    }
}

/// Annotations: the print mode (the gs default when writing to a file) or without annotations.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Annots {
    Print,
    None,
}

impl Annots {
    pub fn name(self) -> &'static str {
        match self {
            Self::Print => "print",
            Self::None => "none",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "print" => Self::Print,
            "none" => Self::None,
            _ => return None,
        })
    }
}

/// A profile file and its sha256.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile {
    pub path: PathBuf,
    pub sha256: [u8; 32],
}

/// The four profiles of the recipe: `gray`, `rgb`, `cmyk`, `output`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profiles {
    pub gray: Profile,
    pub rgb: Profile,
    pub cmyk: Profile,
    pub output: Profile,
}

impl Profiles {
    /// A file of four lines `kind path`; a relative path is from the directory of the file.
    pub fn load(list: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(list)
            .map_err(|e| Error::new("args", format!("{}: {e}", list.display())))?;
        let base = list.parent().unwrap_or(Path::new("."));
        let mut slots: [Option<Profile>; 4] = [None, None, None, None];
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let (kind, path) = line
                .trim()
                .split_once(char::is_whitespace)
                .ok_or_else(|| Error::new("args", format!("profile line '{line}'")))?;
            let slot = match kind {
                "gray" => 0,
                "rgb" => 1,
                "cmyk" => 2,
                "output" => 3,
                _ => return Err(Error::new("args", format!("profile kind '{kind}'"))),
            };
            let path = base.join(path.trim());
            let bytes = std::fs::read(&path)
                .map_err(|e| Error::new("args", format!("{}: {e}", path.display())))?;
            let entry = slots
                .get_mut(slot)
                .ok_or_else(|| Error::new("args", "profile kind"))?;
            if entry.is_some() {
                return Err(Error::new("args", format!("профиль {kind} дважды")));
            }
            *entry = Some(Profile {
                path,
                sha256: sha256(&bytes),
            });
        }
        let [Some(gray), Some(rgb), Some(cmyk), Some(output)] = slots else {
            return Err(Error::new(
                "args",
                "four profiles are needed: gray, rgb, cmyk, output",
            ));
        };
        Ok(Self {
            gray,
            rgb,
            cmyk,
            output,
        })
    }

    /// Keys and profiles by kind. The device profile (`-sOutputICCProfile`) of `png16m` is the
    /// `rgb` of the set: an RGB device needs an RGB profile; for plates — `output`.
    ///
    fn named(&self, device: Device) -> [(&'static str, &'static str, &Profile); 4] {
        let output = match device {
            Device::Png16m => &self.rgb,
            Device::Tiffsep | Device::Psdcmyk16 => &self.output,
        };
        [
            ("gray", "-sDefaultGrayProfile=", &self.gray),
            ("rgb", "-sDefaultRGBProfile=", &self.rgb),
            ("cmyk", "-sDefaultCMYKProfile=", &self.cmyk),
            ("output", "-sOutputICCProfile=", output),
        ]
    }
}

/// Recipe of the reference of one page at one resolution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Recipe {
    pub device: Device,
    pub dpi: u32,
    pub page_box: PageBox,
    pub annots: Annots,
    /// 1 or 4 (`-dGraphicsAlphaBits=4 -dTextAlphaBits=4`): `png16m` and `tiffsep`.
    ///
    pub aa: u8,
    /// `-dOverprint=/simulate` (only `png16m`).
    pub simulate: bool,
    /// `None` — the default gs profiles.
    pub profiles: Option<Profiles>,
    /// Map of the engine's non-embedded fonts (`-sFONTMAP`): by default yes for plates, no for
    /// `png16m`. The key holds the pairs 'name — SHA-256' ([`crate::fonts::key`]), the cache
    /// supplies the path of the copies at launch.
    ///
    pub fonts: bool,
    /// Twin reference of a page that gs fits to the format of its table, while the side draws by
    /// the standard without fitting: record 0 of the gs media — the page size P
    /// (`-dDEVICEWIDTHPOINTS`, `-dDEVICEHEIGHTPOINTS`). Its mismatch 0 is smaller than that of the
    /// format, and gs does not fit the page (§24.3–24.4; `-dNORANGEPAGESIZE` does not switch the
    /// rule off). `None` — the ordinary recipe.
    ///
    pub media: Option<Media>,
    /// Twin reference of a page where the side substituted a non-embedded CID font with its
    /// TTF: gs substitutes the same TTF (`-sCIDFSubstFont`, the path of the cache copy —
    /// [`crate::fonts::prepare_cid`] at launch). The key holds the SHA-256 of the TTF. `None` —
    /// the ordinary recipe: the key and the cache are as before.
    pub cid_font: Option<crate::fonts::CidFont>,
    /// Symbol fonts of the map: lines `/Symbol (path) ;` on the copies of the Type 1 programs of
    /// the engine ([`crate::fonts::prepare_with`]); only with [`Self::fonts`]. The key holds the
    /// pairs 'name — SHA-256' ([`crate::fonts::symbol_key`]). Empty — the earlier recipe: the key,
    /// the map and the cache are as before.
    pub symbol_fonts: Vec<crate::fonts::SymbolFont>,
    /// The gs frame; by default — the earlier recipe: the key and the cache as before.
    ///
    pub frame: Frame,
}

/// Page size P in pt (`f32`) for the twin reference ([`Recipe::media`]); stored as `f32` bits, so
/// that the recipe stays `Eq`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Media([u32; 2]);

impl Media {
    /// Page size; not finite or not positive — `None`.
    pub fn points(width: f32, height: f32) -> Option<Self> {
        let ok = |v: f32| v.is_finite() && v > 0.0;
        (ok(width) && ok(height)).then_some(Self([width.to_bits(), height.to_bits()]))
    }

    pub fn size(self) -> [f32; 2] {
        self.0.map(f32::from_bits)
    }

    /// gs keys: the shortest decimal form of the `f32` — gs reads it back into the same `f32`.
    fn args(self) -> [String; 2] {
        let [w, h] = self.size();
        [
            format!("-dDEVICEWIDTHPOINTS={w}"),
            format!("-dDEVICEHEIGHTPOINTS={h}"),
        ]
    }
}

/// Cache format: part of the recipe key, so that different versions of the stand do not share
/// entries. `2` — the complaint flag by the banner `GPL Ghostscript <version> (` and `gs.nopage`
/// only by the line `Requested FirstPage…`: entries of `1` were parsed the old way.
pub const CACHE_FORMAT: &str = "gsref-cache-2";

/// Cache format of the `tiffsep` recipe: `index.txt` keeps the `%%SeparationColor` numbers that
/// the composite needs. The keys and references of other devices are as before and are not
/// recomputed.
pub const CACHE_FORMAT_TIFFSEP: &str = "gsref-cache-3";

impl Recipe {
    pub fn new(device: Device, dpi: u32) -> Self {
        Self {
            device,
            dpi,
            page_box: PageBox::Media,
            annots: Annots::Print,
            aa: 1,
            simulate: false,
            profiles: None,
            fonts: device != Device::Png16m,
            media: None,
            cid_font: None,
            symbol_fonts: Vec::new(),
            frame: Frame::Recipe,
        }
    }

    /// The same recipe with the frame `frame`.
    pub fn with_frame(&self, frame: Frame) -> Self {
        Self {
            frame,
            ..self.clone()
        }
    }

    /// Estimate of the gs peak on a page of `width × height` pixels, bytes: single-pass —
    /// [`SINGLE_PEAK_PER_PIXEL`] per pixel (twice for `psdcmyk16`), for a twin
    /// ([`Recipe::media`]) — plus the 64 components of the frame P; bands and the earlier recipe
    /// — [`BANDS_PEAK`] (for a twin — plus the frame P up to the first band, not more than the
    /// threshold). The raster of a twin is P at the resolution of the recipe, not smaller than
    /// the page on each side (gs fits also to a larger format).
    ///
    pub fn gs_peak(&self, width: u32, height: u32) -> u64 {
        let (width, height) = match self.media {
            Some(media) => {
                let [w, h] = media.size();
                let px = |pt: f32| (f64::from(pt) * f64::from(self.dpi) / 72.0).ceil() as u32;
                (width.max(px(w)), height.max(px(h)))
            }
            None => (width, height),
        };
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        let twin = match self.media {
            Some(_) => self.device.frame(width, height).unwrap_or(0),
            None => 0,
        };
        let per = match self.device {
            Device::Psdcmyk16 => 2 * SINGLE_PEAK_PER_PIXEL,
            Device::Tiffsep | Device::Png16m => SINGLE_PEAK_PER_PIXEL,
        };
        match self.frame {
            Frame::Single => pixels.saturating_mul(per).saturating_add(twin),
            Frame::Bands | Frame::Recipe => BANDS_PEAK.saturating_add(twin.min(BANDS_PEAK)),
        }
    }

    pub fn check(&self) -> Result<(), Error> {
        if !(1..=4800).contains(&self.dpi) {
            return Err(Error::new(
                "args",
                format!("resolution {} outside 1…4800", self.dpi),
            ));
        }
        if self.simulate && self.device != Device::Png16m {
            return Err(Error::new("args", "--simulate only with png16m"));
        }
        match self.aa {
            1 => Ok(()),
            4 if self.device != Device::Psdcmyk16 => Ok(()),
            4 => Err(Error::new("args", "--aa 4 only with png16m and tiffsep")),
            other => Err(Error::new("args", format!("--aa {other}: need 1 or 4"))),
        }?;
        if self.frame != Frame::Recipe && self.device == Device::Png16m {
            return Err(Error::new(
                "args",
                "the frame single and bands — only for plates",
            ));
        }
        // Symbol fonts are map lines: without a map there is nowhere to write them; a name — once.
        if !self.symbol_fonts.is_empty() && !self.fonts {
            return Err(Error::new("args", "symbol fonts — only with a font map"));
        }
        let mut names: Vec<&str> = self.symbol_fonts.iter().map(|f| f.name()).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        if names.len() != count {
            return Err(Error::new("args", "a symbol font is named twice"));
        }
        Ok(())
    }

    /// gs keys without the page, output, input and profile paths (the line `argv=`).
    fn key_args(&self) -> Vec<String> {
        let mut args: Vec<String> = ["-dSAFER", "-dBATCH", "-dNOPAUSE", "-dNONATIVEFONTMAP"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        args.push(format!("-r{}", self.dpi));
        args.extend(self.device.args().iter().map(|s| s.to_string()));
        // Frame: a twin has no initial frame of 1 × 1 pt — its initial frame is already P,
        // otherwise the line has two `-dDEVICE…POINTS`.
        if self.device != Device::Png16m {
            args.push(match self.frame {
                Frame::Single => SINGLE_BITMAP.into(),
                Frame::Recipe | Frame::Bands => MAX_BITMAP.into(),
            });
            if self.frame != Frame::Recipe && self.media.is_none() {
                args.extend(ONE_POINT.iter().map(|s| s.to_string()));
            }
        }
        args.extend(self.page_box.arg().map(str::to_string));
        if self.annots == Annots::None {
            args.push("-dShowAnnots=false".into());
        }
        if self.aa == 4 {
            args.push("-dGraphicsAlphaBits=4".into());
            args.push("-dTextAlphaBits=4".into());
        }
        if self.simulate {
            args.push("-dOverprint=/simulate".into());
        }
        // Twin reference (§24): without it the keys and the canonical text are as before.
        if let Some(media) = self.media {
            args.extend(media.args());
        }
        args
    }

    /// gs keys of the recipe: the common part, the device, the box, annotations, anti-aliasing,
    /// profiles. The page, output, input, `-sFONTMAP` (the path of the cache copies,
    /// [`crate::fonts::prepare`]) and `-sCIDFSubstFont` ([`crate::fonts::prepare_cid`]) are added
    /// at launch.
    pub fn gs_args(&self) -> Vec<String> {
        let mut args = self.key_args();
        if let Some(profiles) = &self.profiles {
            for (_, key, profile) in profiles.named(self.device) {
                args.push(format!("{key}{}", profile.path.display()));
            }
        }
        args
    }

    /// Cache format of this recipe: for `tiffsep` — [`CACHE_FORMAT_TIFFSEP`].
    pub fn cache_format(&self) -> &'static str {
        match self.device {
            Device::Tiffsep => CACHE_FORMAT_TIFFSEP,
            Device::Psdcmyk16 | Device::Png16m => CACHE_FORMAT,
        }
    }

    /// Canonical text of the recipe (`recipe.txt`).
    pub fn canonical(&self) -> String {
        let mut text = format!(
            "format={}\ndevice={}\ndpi={}\nbox={}\nannots={}\naa={}\n",
            self.cache_format(),
            self.device.name(),
            self.dpi,
            self.page_box.name(),
            self.annots.name(),
            self.aa
        );
        // The frame — only if not the default: the keys and the cache of the earlier recipe do not
        // change.
        if self.frame != Frame::Recipe {
            text.push_str(&format!("frame={}\n", self.frame.name()));
        }
        match &self.profiles {
            None => text.push_str("profiles=gs\n"),
            Some(profiles) => {
                for (kind, _, profile) in profiles.named(self.device) {
                    text.push_str(&format!("profile.{kind}={}\n", hex(&profile.sha256)));
                }
            }
        }
        if self.fonts {
            text.push_str(&format!("fontmap={}\n", crate::fonts::key()));
        }
        // Symbol fonts: the line only with a non-empty list.
        if !self.symbol_fonts.is_empty() {
            let key = crate::fonts::symbol_key(&self.symbol_fonts);
            text.push_str(&format!("symfonts={key}\n"));
        }
        // Twin with CID substitution: without it the text is as before.
        if let Some(font) = &self.cid_font {
            text.push_str(&format!("cidfont={}\n", hex(&font.sha256())));
        }
        text.push_str(&format!("argv={}\n", self.key_args().join(" ")));
        text
    }

    /// Recipe key: 16 hexadecimal characters of the sha256 of the canonical text.
    ///
    /// `-dMaxBitmap` 2·10⁹ instead of 10¹⁵ (2026-11-29) changed the plate keys: bands instead of a
    /// Letter frame greater than 2·10⁹ bytes — for the sake of gs memory; the output is byte for
    /// byte the same on all 4 946 comparison tasks. The bound: for all these tasks the page frame
    /// is not larger than 2·10⁹ bytes; a page with a larger frame — the reference 'gs bands'
    /// ([`Device::banded`]), not single-pass, without comparison.
    ///
    ///
    pub fn key(&self) -> String {
        hex(&sha256(self.canonical().as_bytes()))
            .chars()
            .take(16)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frame and 'gs bands': the bound is the number of the key `-dMaxBitmap`; a frame exactly on
    /// the bound — whole, one row more — in bands; `psdcmyk16` — twice the bytes per sample;
    /// `png16m` has no key.
    #[test]
    fn banded_at_max_bitmap() {
        assert_eq!(MAX_BITMAP, format!("-dMaxBitmap={MAX_BITMAP_BYTES}"));
        // A margin of 5 %: 0.95 · 2·10⁹ / 64 = 29 687 500 = 6 250 × 4 750.
        assert_eq!(BANDED_BYTES * 20, MAX_BITMAP_BYTES * 19);
        let (w, h) = (6_250, 4_750);
        assert_eq!(Device::Tiffsep.frame(w, h), Some(BANDED_BYTES));
        assert!(!Device::Tiffsep.banded(w, h));
        assert!(Device::Tiffsep.banded(w, h + 1));
        assert!(Device::Tiffsep.frame(w, h + 1) < Some(MAX_BITMAP_BYTES));
        assert_eq!(Device::Psdcmyk16.frame(w, h / 2), Some(BANDED_BYTES));
        assert!(!Device::Psdcmyk16.banded(w, h / 2));
        assert!(Device::Psdcmyk16.banded(w, h / 2 + 1));
        assert_eq!(Device::Png16m.frame(w, 10 * h), None);
        assert!(!Device::Png16m.banded(u32::MAX, u32::MAX));
    }

    #[test]
    fn args_and_key() {
        let recipe = Recipe::new(Device::Tiffsep, 72);
        assert_eq!(
            recipe.gs_args().join(" "),
            "-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=tiffsep \
-dTIFFDateTime=false -dPrintSpotCMYK=true -dMaxSpots=60 -dMaxBitmap=2000000000"
        );
        assert_eq!(
            Recipe::new(Device::Psdcmyk16, 72).gs_args().join(" "),
            "-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=psdcmyk16 \
-dMaxSpots=60 -dMaxBitmap=2000000000"
        );
        assert_eq!(recipe.key().len(), 16);

        let mut hayro = Recipe::new(Device::Png16m, 72);
        hayro.page_box = PageBox::Crop;
        hayro.annots = Annots::None;
        assert_eq!(
            hayro.gs_args().join(" "),
            "-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=png16m -dUseCropBox \
-dShowAnnots=false"
        );
        let mut aa = hayro.clone();
        aa.aa = 4;
        assert!(aa.check().is_ok());
        assert!(aa.gs_args().ends_with(&[
            "-dGraphicsAlphaBits=4".to_string(),
            "-dTextAlphaBits=4".to_string()
        ]));

        // Each field changes the key.
        let keys = [
            recipe.key(),
            Recipe::new(Device::Tiffsep, 300).key(),
            Recipe::new(Device::Psdcmyk16, 72).key(),
            hayro.key(),
            aa.key(),
        ];
        let mut unique = keys.to_vec();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), keys.len());

        let mut bad = Recipe::new(Device::Psdcmyk16, 72);
        bad.aa = 4;
        assert!(bad.check().is_err());
        bad.aa = 2;
        assert!(bad.check().is_err());
        let mut bad = recipe.clone();
        bad.aa = 2;
        assert!(bad.check().is_err());
        bad.aa = 1;
        bad.simulate = true;
        assert!(bad.check().is_err());
    }

    /// `aa 4` for `tiffsep` and `simulate` for `png16m` — gs keys and a cache key; without them
    /// the canonical text is as before (cache entries of earlier tasks are valid).
    ///
    #[test]
    fn aa_tiffsep_and_simulate() {
        let mut tiffsep = Recipe::new(Device::Tiffsep, 72);
        tiffsep.fonts = false;
        assert_eq!(
            tiffsep.canonical(),
            "format=gsref-cache-3\ndevice=tiffsep\ndpi=72\nbox=media\nannots=print\naa=1\n\
profiles=gs\nargv=-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=tiffsep \
-dTIFFDateTime=false -dPrintSpotCMYK=true -dMaxSpots=60 -dMaxBitmap=2000000000\n"
        );
        let mut png = Recipe::new(Device::Png16m, 72);
        png.aa = 4;
        assert_eq!(
            png.canonical(),
            "format=gsref-cache-2\ndevice=png16m\ndpi=72\nbox=media\nannots=print\naa=4\n\
profiles=gs\nargv=-dSAFER -dBATCH -dNOPAUSE -dNONATIVEFONTMAP -r72 -sDEVICE=png16m \
-dGraphicsAlphaBits=4 -dTextAlphaBits=4\n"
        );

        let mut aa = tiffsep.clone();
        aa.aa = 4;
        assert!(aa.check().is_ok());
        assert!(aa.gs_args().ends_with(&[
            "-dGraphicsAlphaBits=4".to_string(),
            "-dTextAlphaBits=4".to_string()
        ]));
        assert_ne!(aa.key(), tiffsep.key());

        let mut simulate = png.clone();
        simulate.simulate = true;
        assert!(simulate.check().is_ok());
        assert_eq!(
            simulate.gs_args().last().map(String::as_str),
            Some("-dOverprint=/simulate")
        );
        assert_ne!(simulate.key(), png.key());
    }

    /// The font map is the line `fontmap=` of the key, without the path; a recipe without a map
    /// gives the earlier canonical text (old cache entries are valid).
    #[test]
    fn fontmap_in_key_only() {
        let with = Recipe::new(Device::Tiffsep, 72);
        let mut without = with.clone();
        without.fonts = false;
        assert!(with.fonts);
        assert_eq!(with.gs_args(), without.gs_args());
        assert_ne!(with.key(), without.key());
        let line = format!("fontmap={}\n", crate::fonts::key());
        assert!(with.canonical().contains(&line));
        assert_eq!(with.canonical().replace(&line, ""), without.canonical());
        assert!(!with.canonical().contains("ttf"));
        assert!(!Recipe::new(Device::Png16m, 72).fonts);
        assert!(Recipe::new(Device::Psdcmyk16, 72).fonts);
    }

    /// Twin reference (§24): the keys `-dDEVICEWIDTHPOINTS`/`-dDEVICEHEIGHTPOINTS` with the page
    /// `f32` number — in the gs keys and in the cache key; without a twin the recipe is as before.
    #[test]
    fn media_twin_in_args_and_key() {
        let plain = Recipe::new(Device::Tiffsep, 300);
        let mut twin = plain.clone();
        twin.media = Media::points(595.02, 841.98);
        assert!(twin.gs_args().ends_with(&[
            "-dDEVICEWIDTHPOINTS=595.02".to_string(),
            "-dDEVICEHEIGHTPOINTS=841.98".to_string()
        ]));
        assert_eq!(twin.gs_args().len(), plain.gs_args().len() + 2);
        assert_ne!(twin.key(), plain.key());
        assert!(!plain.canonical().contains("DEVICEWIDTHPOINTS"));
        assert_eq!(
            Media::points(595.02, 841.98).map(Media::size),
            Some([595.02, 841.98])
        );
        assert_eq!(Media::points(f32::NAN, 1.0), None);
        assert_eq!(Media::points(0.0, 1.0), None);
    }

    /// Twin with CID substitution: the SHA-256 of the TTF is in the canonical text and the key,
    /// the path is not (the cache sets it at launch); without a TTF the text is as before;
    /// another TTF — another key.
    #[test]
    fn cid_font_in_key_only() {
        use std::sync::Arc;
        let plain = Recipe::new(Device::Tiffsep, 72);
        let mut twin = plain.clone();
        let font = crate::fonts::CidFont::new(Arc::from(&b"ttf"[..]));
        twin.cid_font = Some(font.clone());
        assert_eq!(twin.gs_args(), plain.gs_args());
        let line = format!("cidfont={}\n", hex(&font.sha256()));
        assert!(twin.canonical().contains(&line));
        assert_eq!(twin.canonical().replace(&line, ""), plain.canonical());
        assert_ne!(twin.key(), plain.key());
        let mut other = plain.clone();
        other.cid_font = Some(crate::fonts::CidFont::new(Arc::from(&b"ttf2"[..])));
        assert_ne!(other.key(), twin.key());
    }

    /// Symbol fonts: without them the canonical text is as before — there is no line `symfonts=`;
    /// with them there is one, the rest as in the earlier one; the gs keys are the same; other
    /// bytes or name — another key; without a map or with a repeated name — a refusal.
    ///
    #[test]
    fn symbol_fonts_in_key_only() {
        use crate::fonts::{SymbolFont, symbol_key};
        use std::sync::Arc;
        let plain = Recipe::new(Device::Tiffsep, 72);
        assert!(plain.symbol_fonts.is_empty());
        assert!(!plain.canonical().contains("symfonts="));
        let symbol = SymbolFont::new("Symbol", Arc::from(&b"pfa"[..]));
        let mut twin = plain.clone();
        twin.symbol_fonts = vec![symbol.clone()];
        assert_eq!(twin.gs_args(), plain.gs_args());
        let line = format!("symfonts={}\n", symbol_key(&twin.symbol_fonts));
        assert!(twin.canonical().contains(&line));
        assert_eq!(twin.canonical().replace(&line, ""), plain.canonical());
        assert_ne!(twin.key(), plain.key());
        assert!(twin.check().is_ok());
        let mut bytes = plain.clone();
        bytes.symbol_fonts = vec![SymbolFont::new("Symbol", Arc::from(&b"pfa2"[..]))];
        assert_ne!(bytes.key(), twin.key());
        let mut name = plain.clone();
        name.symbol_fonts = vec![SymbolFont::new("ZapfDingbats", Arc::from(&b"pfa"[..]))];
        assert_ne!(name.key(), twin.key());
        let mut no_map = twin.clone();
        no_map.fonts = false;
        assert!(no_map.check().is_err());
        let mut twice = twin.clone();
        twice.symbol_fonts.push(symbol);
        assert!(twice.check().is_err());
    }

    /// The keys `single` and `bands`; the frame is in the key only if not the default; a twin has
    /// no 1 × 1 pt (one `-dDEVICE…POINTS` entry); the choice of frame before gs — by dpi and by the
    /// page frame.
    #[test]
    fn frames_in_args_and_key() {
        let plain = Recipe::new(Device::Tiffsep, 600);
        assert_eq!(plain.frame, Frame::Recipe);
        assert!(!plain.canonical().contains("frame="));
        let single = plain.with_frame(Frame::Single);
        let bands = plain.with_frame(Frame::Bands);
        let tail = |r: &Recipe| r.gs_args()[9..].join(" ");
        assert_eq!(
            tail(&single),
            "-dMaxBitmap=1000000000000000 -dDEVICEWIDTHPOINTS=1 -dDEVICEHEIGHTPOINTS=1"
        );
        assert_eq!(
            tail(&bands),
            "-dMaxBitmap=2000000000 -dDEVICEWIDTHPOINTS=1 -dDEVICEHEIGHTPOINTS=1"
        );
        assert_eq!(tail(&plain), "-dMaxBitmap=2000000000");
        assert!(single.canonical().contains("\nframe=single\n"));
        assert!(bands.canonical().contains("\nframe=bands\n"));
        let keys = [plain.key(), single.key(), bands.key()];
        assert!(keys[0] != keys[1] && keys[1] != keys[2] && keys[0] != keys[2]);
        // Twin: the initial frame P, without 1 × 1 pt.
        let mut twin = single.clone();
        twin.media = Media::points(595.0, 842.0);
        let args = twin.gs_args().join(" ");
        assert_eq!(args.matches("-dDEVICEWIDTHPOINTS").count(), 1);
        assert!(args.contains("-dMaxBitmap=1000000000000000"));
        assert!(args.ends_with("-dDEVICEWIDTHPOINTS=595 -dDEVICEHEIGHTPOINTS=842"));
        let mut twin_bands = bands.clone();
        twin_bands.media = twin.media;
        assert_eq!(
            twin_bands.gs_args().join(" ").matches("POINTS=1").count(),
            0
        );
        // png16m — without a frame.
        let png = Recipe::new(Device::Png16m, 72).with_frame(Frame::Single);
        assert!(png.check().is_err());
        // Choice before gs.
        let choose = Frame::choose;
        assert_eq!(choose(Device::Tiffsep, 600, None), Frame::Single);
        assert_eq!(choose(Device::Tiffsep, 300, None), Frame::Recipe);
        assert_eq!(
            choose(Device::Tiffsep, 300, Some((6_250, 4_750))),
            Frame::Recipe
        );
        assert_eq!(
            choose(Device::Tiffsep, 300, Some((6_250, 4_751))),
            Frame::Single
        );
        assert_eq!(
            choose(Device::Psdcmyk16, 300, Some((6_250, 2_376))),
            Frame::Single
        );
        assert_eq!(choose(Device::Png16m, 1200, None), Frame::Recipe);
        // Peak estimate: single-pass — 43 B/px, twin — plus the frame P; the raster of a twin is P
        // at 600 dpi (595 × 842 pt — 4959 × 7017 px), not smaller than the page.
        assert_eq!(single.gs_peak(1000, 1000), 43_000_000);
        let p = 4959 * 7017;
        assert_eq!(
            twin.gs_peak(1000, 1000),
            single.gs_peak(4959, 7017) + 64 * p
        );
        assert_eq!(
            twin.gs_peak(10_000, 1000),
            single.gs_peak(10_000, 7017) + 64 * 10_000 * 7017
        );
        assert_eq!(bands.gs_peak(100_000, 100_000), BANDS_PEAK);
    }

    #[test]
    fn only_tiffsep_key_changed_for_composite() {
        // R14: the cache format changed only for tiffsep; the psdcmyk16 and png16m entries are as
        // before — their canonical text still begins with `gsref-cache-2`.
        for dpi in [72, 300] {
            for device in [Device::Psdcmyk16, Device::Png16m] {
                let text = Recipe::new(device, dpi).canonical();
                assert!(text.starts_with("format=gsref-cache-2\n"), "{text}");
            }
            let tiffsep = Recipe::new(Device::Tiffsep, dpi);
            let text = tiffsep.canonical();
            assert!(text.starts_with("format=gsref-cache-3\n"), "{text}");
            // The key is the hash of the canonical text: the earlier tiffsep text gives another
            // key.
            let old = text.replacen("gsref-cache-3", "gsref-cache-2", 1);
            let old_key: String = hex(&sha256(old.as_bytes())).chars().take(16).collect();
            assert_ne!(tiffsep.key(), old_key);
        }
    }

    #[test]
    fn profile_paths_stay_out_of_key() {
        let dir = std::env::temp_dir().join(format!("gsref-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        for sub in ["a", "b"] {
            for kind in ["gray", "rgb", "cmyk", "output"] {
                std::fs::write(dir.join(sub).join(format!("{kind}.icc")), kind).unwrap();
            }
            std::fs::write(
                dir.join(sub).join("list"),
                "gray gray.icc\nrgb rgb.icc\ncmyk cmyk.icc\noutput output.icc\n",
            )
            .unwrap();
        }
        let mut a = Recipe::new(Device::Tiffsep, 72);
        a.profiles = Some(Profiles::load(&dir.join("a/list")).unwrap());
        let mut b = a.clone();
        b.profiles = Some(Profiles::load(&dir.join("b/list")).unwrap());
        assert_ne!(a.gs_args(), b.gs_args());
        assert_eq!(a.key(), b.key());
        assert!(a.canonical().contains("profile.cmyk="));
        assert!(!a.canonical().contains("icc"));
        assert_ne!(a.key(), Recipe::new(Device::Tiffsep, 72).key());

        // The device profile of `png16m` is the `rgb` of the set, for plates — `output`; the key
        // holds the sha256 of the profile that goes into `-sOutputICCProfile`.
        let device = |r: &Recipe| {
            r.gs_args()
                .into_iter()
                .find_map(|a| a.strip_prefix("-sOutputICCProfile=").map(str::to_string))
        };
        let a_list = Profiles::load(&dir.join("a/list")).unwrap();
        let mut png = Recipe::new(Device::Png16m, 72);
        png.profiles = Some(a_list.clone());
        assert_eq!(device(&png), Some(a_list.rgb.path.display().to_string()));
        assert_eq!(device(&a), Some(a_list.output.path.display().to_string()));
        let line = |p: &Profile| format!("profile.output={}\n", hex(&p.sha256));
        assert!(png.canonical().contains(&line(&a_list.rgb)));
        assert!(a.canonical().contains(&line(&a_list.output)));

        // Exactly one profile of each kind: a second `rgb` is a recipe refusal.
        std::fs::write(
            dir.join("a/twice"),
            "gray gray.icc\nrgb rgb.icc\nrgb output.icc\ncmyk cmyk.icc\noutput output.icc\n",
        )
        .unwrap();
        assert!(Profiles::load(&dir.join("a/twice")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
