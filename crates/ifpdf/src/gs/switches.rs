//! The tables of keys of the gs mode: the key classes are data, the snapshot is `DOC_KEYS`. The
//! `-h` help and the tests K1 are built from the tables.
//!

use super::parse::{Form, Switch, Value};
use crate::PREFIX;

/// The `-d`/`-s` key names of the gs 10.08.0 help pages `Use.html`, `Devices.html`,
/// `VectorDevices.html` and the names of the 'Distiller Parameters' table of `VectorDevices.html`
/// (there they have
/// no `-d`/`-s`; the string ones are `-s`) are the 'help keys' of R5: a name with no row in the
/// class table is a 'refusal' (`switch.unsupported … not classified yet`), a name outside the
/// snapshot is 'not
/// applied'. The snapshot is taken from the pages downloaded with `curl` from
/// `https://ghostscript.readthedocs.io/en/gs10.08.0/` on 2026-12-03; non-keys (examples `-dXYZ`,
/// the template `-dAutoFilterxxxImages`, the joined `-dTumbleswitches`) are removed.
///
pub const DOC_KEYS_DATE: &str = "2026-12-03";

pub const DOC_KEYS: &[&str] = &[
    "dALLOWPSTRANSPARENCY",
    "dASCII85EncodePages",
    "dAdjustWidth",
    "dAlignToPixels",
    "dAlwaysEmbed",
    "dAntiAliasColorImages",
    "dAntiAliasGrayImages",
    "dAntiAliasMonoImages",
    "dAutoFilterColorImages",
    "dAutoFilterGrayImages",
    "dAutoPositionEPSFiles",
    "dAutoRotatePages",
    "dBATCH",
    "dBackgroundColor",
    "dBinding",
    "dBitsPerComponent",
    "dBitsPerSample",
    "dBlackPtComp",
    "dBlackText",
    "dBlackThresholdC",
    "dBlackThresholdL",
    "dBlackVector",
    "dBufferSpace",
    "dCCFONTDEBUG",
    "dCFFDEBUG",
    "dCMAPDEBUG",
    "dCOLORSCREEN",
    "dCannotEmbedFontPolicy",
    "dCenterPages",
    "dColorACSImageDict",
    "dColorAccuracy",
    "dColorConversionStrategy",
    "dColorImageDepth",
    "dColorImageDict",
    "dColorImageDownsampleThreshold",
    "dColorImageDownsampleType",
    "dColorImageFilter",
    "dColorImageResolution",
    "dCompatibilityLevel",
    "dCompressEntireFile",
    "dCompressFonts",
    "dCompressMode",
    "dCompressPages",
    "dCompressStreams",
    "dConvertCMYKImagesToRGB",
    "dConvertImagesToIndexed",
    "dCoreDistVersion",
    "dCreateJobTicket",
    "dDEBUG",
    "dDELAYBIND",
    "dDELAYSAFER",
    "dDEVICEHEIGHT",
    "dDEVICEHEIGHTPOINTS",
    "dDEVICEWIDTH",
    "dDEVICEWIDTHPOINTS",
    "dDEVICEXRESOLUTION",
    "dDEVICEYRESOLUTION",
    "dDITHERPPI",
    "dDOCIEDEBUG",
    "dDOINTERPOLATE",
    "dDOPDFMARKS",
    "dDOPS",
    "dDefaultRenderingIntent",
    "dDeskew",
    "dDetectBlends",
    "dDetectDuplicateImages",
    "dDeviceGrayToK",
    "dDisplayFormat",
    "dDisplayResolution",
    "dDoNumCopies",
    "dDoThumbnails",
    "dDownScaleETS",
    "dDownScaleFactor",
    "dDownsampleColorImages",
    "dDownsampleGrayImages",
    "dDownsampleMonoImages",
    "dDuplex",
    "dEPSCrop",
    "dEPSDEBUG",
    "dEPSFitPage",
    "dEmbedAllFonts",
    "dEmbedProfiler",
    "dEmbedSubstituteFonts",
    "dEmitDSCWarnings",
    "dEncodeColorImages",
    "dEncodeGrayImages",
    "dEncodeMonoImages",
    "dEncryptionR",
    "dEndPage",
    "dFAPIDEBUG",
    "dFILTERIMAGE",
    "dFILTERTEXT",
    "dFILTERVECTOR",
    "dFIXEDMEDIA",
    "dFIXEDRESOLUTION",
    "dFastWebView",
    "dFillOrder",
    "dFirstPage",
    "dFitPage",
    "dFitPages",
    "dGraphicsAlphaBits",
    "dGrayACSImageDict",
    "dGrayImageDepth",
    "dGrayImageDict",
    "dGrayImageDownsampleThreshold",
    "dGrayImageDownsampleType",
    "dGrayImageFilter",
    "dGrayImageResolution",
    "dGrayValues",
    "dGridFitTT",
    "dHaveTransparency",
    "dHaveTrueTypes",
    "dINITDEBUG",
    "dIjsUseOutputFD",
    "dImageBlackPt",
    "dImageIntent",
    "dImageKPreserve",
    "dImageMemory",
    "dInterpolateControl",
    "dJOBSERVER",
    "dJPEGQ",
    "dKPreserve",
    "dKeyLength",
    "dLOCALFONTS",
    "dLZWEncodePages",
    "dLastPage",
    "dLockDistillerParams",
    "dMaxBitmap",
    "dMaxClipPathSize",
    "dMaxInlineImageSize",
    "dMaxPatternBitmap",
    "dMaxShadingBitmapSize",
    "dMaxSpots",
    "dMaxStripSize",
    "dMaxSubsetPct",
    "dMinFeatureSize",
    "dModifiesPageOrder",
    "dModifiesPageSize",
    "dMonoImageDepth",
    "dMonoImageDict",
    "dMonoImageDownsampleThreshold",
    "dMonoImageDownsampleType",
    "dMonoImageFilter",
    "dMonoImageResolution",
    "dNOCACHE",
    "dNOCIE",
    "dNODISPLAY",
    "dNOEPS",
    "dNOFONTMAP",
    "dNOFONTPATH",
    "dNOGC",
    "dNOINTERPOLATE",
    "dNONATIVEFONTMAP",
    "dNOOUTERSAVE",
    "dNOPAGEPROMPT",
    "dNOPAUSE",
    "dNOPLATFONTS",
    "dNOPROMPT",
    "dNOPSICC",
    "dNORANGEPAGESIZE",
    "dNOSAFER",
    "dNOSUBSTDEVICECOLORS",
    "dNOTRANSPARENCY",
    "dNO_PDFMARK_OUTLINES",
    "dNO_TN5044",
    "dNeverEmbed",
    "dNoCancel",
    "dNoOutputFonts",
    "dNoSeparationFiles",
    "dNoUserUnit",
    "dNumRenderingThreads",
    "dOPM",
    "dORIENT1",
    "dOffOptimizations",
    "dOmitID",
    "dOmitInfoDate",
    "dOmitXMP",
    "dOptimize",
    "dOverprint",
    "dOverrideICC",
    "dPDFA",
    "dPDFCACHE",
    "dPDFDEBUG",
    "dPDFFitPage",
    "dPDFINFO",
    "dPDFNOCIDFALLBACK",
    "dPDFSETTINGS",
    "dPDFSTOPONERROR",
    "dPDFSTOPONWARNING",
    "dPDFWRDEBUG",
    "dPDFX",
    "dPSFitPage",
    "dParseDSCComments",
    "dParseDSCCommentsForDocInfo",
    "dPassThroughJPEGImages",
    "dPassThroughJPXImages",
    "dPatternImagemask",
    "dPermissions",
    "dPermute",
    "dPreBandThreshold",
    "dPreserveAnnots",
    "dPreserveCopyPage",
    "dPreserveEPSInfo",
    "dPreserveHalftoneInfo",
    "dPreserveMarkedContent",
    "dPreserveOPIComments",
    "dPreserveOverprintSettings",
    "dPrintSpotCMYK",
    "dPrinted",
    "dProduceDSC",
    "dQFactor",
    "dQUIET",
    "dRENDERTTNOTDEF",
    "dRenderIntent",
    "dReopenPerPage",
    "dRotatePages",
    "dSAFER",
    "dSETPDDEBUG",
    "dSHORTERRORS",
    "dSTRESDEBUG",
    "dSetPageSize",
    "dShowAcroForm",
    "dShowAnnots",
    "dSimulateOverprint",
    "dStartPage",
    "dStreamEffort",
    "dStripHeight",
    "dSubsetFonts",
    "dTIFFDateTime",
    "dTTFDEBUG",
    "dTTYPAUSE",
    "dTextAlphaBits",
    "dTextBlackPt",
    "dTextFormat",
    "dTextIntent",
    "dTextKPreserve",
    "dToUnicodeForStdEnc",
    "dTransferFunctionInfo",
    "dTrapX",
    "dTrapY",
    "dTrapy",
    "dTumble",
    "dTumble2",
    "dUCRandBGInfo",
    "dUNIDIRECTIONAL",
    "dUNROLLFORMS",
    "dUNSAFEMARGINS",
    "dUseArtBox",
    "dUseBigTIFF",
    "dUseBleedBox",
    "dUseBrotli",
    "dUseCIEColor",
    "dUseCropBox",
    "dUseFastColor",
    "dUseFlateCompression",
    "dUsePDFX3Profile",
    "dUsePrologue",
    "dUseTrimBox",
    "dVGIFDEBUG",
    "dVJPGDEBUG",
    "dVectorBlackPt",
    "dVectorIntent",
    "dVectorKPreserve",
    "dWRITESYSTEMDICT",
    "dWantsOptionalContent",
    "dWriteObjStms",
    "dWriteXRefStm",
    "sBlendColorProfile",
    "sBlendConversionStrategy",
    "sCIDFMAP",
    "sCIDFSubstFont",
    "sCIDFSubstPath",
    "sCalCMYKProfile",
    "sCalGrayProfile",
    "sCalRGBProfile",
    "sColorConversionStrategy",
    "sCompression",
    "sDEFAULTPAPERSIZE",
    "sDEVICE",
    "sDSCEncoding",
    "sDefaultCMYKProfile",
    "sDefaultGrayProfile",
    "sDefaultRGBProfile",
    "sDeviceLinkProfile",
    "sDeviceManufacturer",
    "sDeviceModel",
    "sDeviceNProfile",
    "sDocumentTimeSeq",
    "sDocumentUUID",
    "sFONTDIR",
    "sFONTMAP",
    "sFONTPATH",
    "sFontResourceDir",
    "sGenericResourceDir",
    "sICCOutputColors",
    "sICCProfilesDir",
    "sIjsParams",
    "sIjsServer",
    "sImageICCProfile",
    "sInstanceUUID",
    "sNamedProfile",
    "sNupControl",
    "sOCRLanguage",
    "sOUTPUTFILE",
    "sOutputFile",
    "sOutputICCProfile",
    "sOwnerPassword",
    "sPAPERSIZE",
    "sPDFPassword",
    "sPageList",
    "sPostRenderProfile",
    "sProcessColorModel",
    "sProfileOut",
    "sProofProfile",
    "sSUBSTFONT",
    "sSetupFile",
    "sSourceObjectICC",
    "sTextICCProfile",
    "sUseOCR",
    "sUseOutputIntent",
    "sUserPassword",
    "sVectorICCProfile",
    "ssRGBProfile",
];

/// The class of a key (R5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    /// Executed; code 0.
    Supported,
    /// Our output is already like that; service; the value is the gs default. Code 0, silently.
    NoAction,
    /// A quality or service key: the output is a correct rendering of the same page.
    /// Code 0, `Warning: switch.ignored`; with `-difPDFStrict` — an error.
    Ignored,
    /// No capability; without it the output is of another kind. Code 1, nothing written.
    Refused,
    /// A `pdfwrite` key whose step is not there yet. Code 1.
    NotReady,
}

/// The device family for the classes (R5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Cmyk,
    /// RGB.
    Rgb,
    /// Gray; class — as [`Kind::Rgb`].
    Gray,
    /// RGB device without `-d<PREFIX>Proof`: output in the device colour space; class —
    /// `device` of the row, else as [`Kind::Rgb`].
    RgbDevice,
    /// Grey device without `-d<PREFIX>Proof`; class — `device` of the row, else as
    /// [`Kind::Gray`].
    GrayDevice,
    /// `nullpage`, `-dNODISPLAY`: keys of the output kind — no action (there is no output;
    /// measurement P1:
    /// gs on `nullpage` with `-dPrinted=false`, `-dNoUserUnit`, `-r72.5` — code 0, nothing).
    Null,
    /// `pdfwrite`: its own table `crate::pdfwrite::keys`.
    Pdfwrite,
    /// `txtwrite`: as [`Kind::Null`], except the keys of page geometry ([`GEOMETRY_KEYS`]), which
    /// act as on the CMYK devices.
    Text,
    /// `bbox`: as [`Kind::Text`]; the keys that change which marks there are have rows of their
    /// own.
    Bbox,
}

/// The keys of page geometry: on `txtwrite` and `bbox` they place the page as on the raster
/// devices.
pub const GEOMETRY_KEYS: [&str; 14] = [
    "r",
    "g",
    "FIXEDMEDIA",
    "PDFFitPage",
    "FitPage",
    "PAPERSIZE",
    "DEVICEWIDTH",
    "DEVICEHEIGHT",
    "DEVICEWIDTHPOINTS",
    "DEVICEHEIGHTPOINTS",
    "UseCropBox",
    "UseTrimBox",
    "UseBleedBox",
    "UseArtBox",
];

/// A condition on the file: the class is decided by the selected pages of the inputs (R5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cond {
    /// Substitution fonts: the selected pages have a non-embedded font.
    Fonts,
    /// `-dMaxSpots=N`: the selected page has more than N spot inks.
    MaxSpots,
    /// The output profile is the output intent of the file: not CMYK.
    OutputIntent,
    /// `-dNOCACHE`: a selected page has a font whose Type 0 descendant is `CIDFontType0` (gs draws
    /// its glyphs without the glyph cache in a shape not described yet).
    CidType0,
}

/// Which values a row of the key takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum When {
    Any,
    Bool(bool),
    Int(i64),
    Ints(&'static [i64]),
    /// Any integer.
    Integer,
    /// A name or a string (`/X`, `-sX=X`).
    Name(&'static str),
    Names(&'static [&'static str]),
    /// `-r`: an integer and X = Y.
    Whole,
    /// `-r`: X and Y in 1…10⁶, any.
    Res,
    /// Any boolean.
    Boolean,
    /// A number from a list, in thousandths (`-dCompatibilityLevel=1.4` — 1400).
    Levels(&'static [i64]),
    /// A number in a range, in thousandths, ends included.
    Range(i64, i64),
    /// An integer in a range, ends included; only the integer form (`50`), `50.0` and `1e1` are not
    /// (gs on `-dJPEGQ=50.0` — code 255).
    IntIn(i64, i64),
}

impl When {
    pub fn matches(self, value: &Value) -> bool {
        match self {
            When::Any => true,
            When::Bool(b) => *value == Value::Bool(b),
            When::Int(n) => value.int() == Some(n),
            When::Ints(ns) => value.int().is_some_and(|v| ns.contains(&v)),
            When::Integer => value.int().is_some(),
            When::Name(n) => value.text() == Some(n),
            When::Names(ns) => value.text().is_some_and(|v| ns.contains(&v)),
            When::Whole => match value {
                Value::Res(x, y) => x == y && x.fract() == 0.0 && *x >= 1.0 && *x <= 1e6,
                _ => false,
            },
            When::Res => match value {
                Value::Res(x, y) => [x, y].iter().all(|r| (1.0..=1e6).contains(*r)),
                _ => false,
            },
            When::Boolean => matches!(value, Value::Bool(_)),
            When::Levels(ns) => When::milli(value).is_some_and(|v| ns.contains(&v)),
            When::Range(lo, hi) => When::milli(value).is_some_and(|v| (lo..=hi).contains(&v)),
            When::IntIn(lo, hi) => matches!(value, Value::Int(v) if (lo..=hi).contains(v)),
        }
    }

    /// A number in thousandths, rounded: `1.4` — 1400, `2` — 2000.
    pub fn milli(value: &Value) -> Option<i64> {
        match value {
            Value::Int(n) => n.checked_mul(1000),
            Value::Real(r) if r.is_finite() && r.abs() < 1e12 => Some((r * 1000.0).round() as i64),
            _ => None,
        }
    }
}

/// A row of the class table.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// Names without `-d`/`-s`.
    pub names: &'static [&'static str],
    pub when: When,
    pub cmyk: Class,
    pub rgb: Class,
    /// A key of the raster output kind: on `nullpage` — no action.
    pub look: bool,
    pub cond: Option<Cond>,
    /// The condition `cond` also acts on RGB devices; if not — the class `rgb` there has no
    /// condition. Gray — as RGB.
    ///
    pub rgb_cond: bool,
    /// Class and hint on RGB and grey devices without `-d<PREFIX>Proof`, if not as with
    /// it; an empty hint — the row's.
    pub device: Option<(Class, &'static str)>,
    /// The devices of the row; empty — all.
    pub devices: &'static [&'static str],
    /// The gs default and its source: the value at which the class is the absence of the key (C-4).
    pub default: Option<(&'static str, &'static str)>,
    pub hint: &'static str,
    /// The hint on RGB and gray devices, with or without `-d<PREFIX>Proof`, if not the
    /// row's: what the key does there.
    pub rgb_hint: Option<&'static str>,
}

const fn all(
    names: &'static [&'static str],
    when: When,
    class: Class,
    look: bool,
    hint: &'static str,
) -> Row {
    Row {
        names,
        when,
        cmyk: class,
        rgb: class,
        look,
        cond: None,
        rgb_cond: true,
        device: None,
        devices: &[],
        default: None,
        hint,
        rgb_hint: None,
    }
}

const fn cond(names: &'static [&'static str], when: When, cond: Cond, hint: &'static str) -> Row {
    Row {
        cond: Some(cond),
        ..all(names, when, Class::NoAction, true, hint)
    }
}

const fn by_default(row: Row, value: &'static str, source: &'static str) -> Row {
    Row {
        default: Some((value, source)),
        ..row
    }
}

/// The hint on RGB and gray devices, with or without the proof.
const fn rgb_hint(row: Row, hint: &'static str) -> Row {
    Row {
        rgb_hint: Some(hint),
        ..row
    }
}

const fn split(row: Row, cmyk: Class, rgb: Class) -> Row {
    Row { cmyk, rgb, ..row }
}

/// Class on RGB and grey devices without `-d<PREFIX>Proof`, other than with it; `hint` —
/// empty: the row's.
const fn device(row: Row, class: Class, hint: &'static str) -> Row {
    Row {
        device: Some((class, hint)),
        ..row
    }
}

/// A row only for the devices `devices`.
const fn on(row: Row, devices: &'static [&'static str]) -> Row {
    Row { devices, ..row }
}

/// The banding switches on the CMYK and separation devices: [`BANDING_HINT`] without its clause
/// of the anti-aliased preview.
const BANDING_CMYK_HINT: &str = "memory: the pass budget of the streaming render, at least 256 MiB, -dBandBufferSpace before -dBufferSpace; a page whose output bitmap is at most -dMaxBitmap has no budget; the pixels do not depend on it";

/// The banding switches on RGB and gray devices.
const BANDING_HINT: &str = "memory: the pass budget of the streaming render, at least 256 MiB, -dBandBufferSpace before -dBufferSpace; a page whose output bitmap is at most -dMaxBitmap has no budget; the pixels do not depend on it, except that a page near a work limit may be drawn at a smaller k";

/// JPEG devices: `-dJPEGQ` is the file quality on them.
pub const JPEG_DEVICES: &[&str] = &["jpeg", "jpeggray", "jpegcmyk"];

/// Devices without a compression to choose: `-sCompression` does not change the output
/// (measurement: `psdcmyk` with `lzw` — compression 0, `jpegcmyk` with `lzw` and `none` —
/// equal files).
///
pub const NO_COMPRESSION_DEVICES: &[&str] = &["psdcmyk", "psdcmyk16", "jpegcmyk"];

/// The RGB and gray devices that average N × N blocks of the page image by
/// `-dDownScaleFactor`.
pub const DOWNSCALED: &[&str] = &[
    "tiffscaled8",
    "tiffscaled24",
    "png16m",
    "pngalpha",
    "png16malpha",
    "pnggray",
    "jpeg",
    "jpeggray",
];

/// The 8-bit RGB and gray devices: a file made for print is drawn there as in print. The 1-bit
/// ones stay on the device path.
pub const SIMULATED: &[&str] = &[
    "png16m",
    "jpeg",
    "tiff24nc",
    "tiffscaled24",
    "pngalpha",
    "png16malpha",
    "pnggray",
    "jpeggray",
    "tiffgray",
    "tiffscaled8",
];

/// The devices of one CMYK composite: a document in which a spot ink takes part in overprint is
/// drawn there as in print, its spot inks added into the four channels.
pub const COMPOSITES: &[&str] = &[
    "tiff32nc",
    "tiffscaled32",
    "pamcmyk32",
    "jpegcmyk",
    "tiff64nc",
    "tiffscaled4",
    "inkcov",
    "ink_cov",
];

/// The error diffusion devices.
pub const ONEBIT_DIFFUSED: &[&str] = &["tiffscaled", "pngmonod", "tiffscaled4"];

/// The screened devices.
pub const ONEBIT_SCREENED: &[&str] = &["pbmraw", "pngmono", "tiffsep1"];

/// A condition only on CMYK: on RGB devices the class is `rgb` without the condition.
///
const fn cmyk_cond(row: Row, rgb: Class) -> Row {
    Row {
        rgb,
        rgb_cond: false,
        ..row
    }
}

use Class::{Ignored, NoAction, Refused, Supported};

const BOXES: &[&str] = &["UseCropBox", "UseTrimBox", "UseBleedBox", "UseArtBox"];
const ALPHA: &[&str] = &["TextAlphaBits", "GraphicsAlphaBits"];
const FILTERS: &[&str] = &["FILTERIMAGE", "FILTERTEXT", "FILTERVECTOR"];

/// Input keys: allowed anywhere and act on the inputs after them (R2; Table B). `PreserveAnnots`
/// is an input key of `pdfwrite`; `ShowAcroForm` is there for the position: the gs output does not
/// depend on it (same place, §1 item 6), and after an input it is not `switch.ignored`. The list
/// is shared with the raster: there `-dShowAcroForm=false` after an input is a refusal of its own
/// row.
///
///
pub const INPUT_KEYS: [&str; 13] = [
    "FirstPage",
    "LastPage",
    "PageList",
    "UseCropBox",
    "UseTrimBox",
    "UseBleedBox",
    "UseArtBox",
    "ShowAnnots",
    "NoUserUnit",
    "Printed",
    "PDFSTOPONERROR",
    "PreserveAnnots",
    "ShowAcroForm",
];

/// The `pdfwrite` keys (`VectorDevices.html`, from `DOC_KEYS`) and the names of the Distiller
/// table: on
/// the raster gs does not apply them — no action (R5; Table F).
///
pub const PDFWRITE_KEYS: &[&str] = &[
    "AutoRotatePages",
    "CompatibilityLevel",
    "ColorConversionStrategy",
    "PDFSETTINGS",
    "PDFA",
    "PDFX",
    "CompressPages",
    "CompressStreams",
    "CompressFonts",
    "CompressEntireFile",
    "EmbedSubstituteFonts",
    "EncryptionR",
    "FastWebView",
    "KeyLength",
    "NoOutputFonts",
    "OmitID",
    "OmitInfoDate",
    "OmitXMP",
    "OwnerPassword",
    "UserPassword",
    "Permissions",
    "PreserveAnnots",
    "PreserveMarkedContent",
    "WriteObjStms",
    "WriteXRefStm",
    "UseBrotli",
    "DOPDFMARKS",
    "DocumentUUID",
    "InstanceUUID",
    "DocumentTimeSeq",
    "ToUnicodeForStdEnc",
    "MaxInlineImageSize",
    "DSCEncoding",
    "ProduceDSC",
    "HaveTransparency",
    "HaveTrueTypes",
    "MaxClipPathSize",
    "MaxShadingBitmapSize",
    "DoNumCopies",
    "DetectDuplicateImages",
    // The 'Distiller Parameters' table of `VectorDevices.html`.
    "ASCII85EncodePages",
    "AlwaysEmbed",
    "AntiAliasColorImages",
    "AntiAliasGrayImages",
    "AntiAliasMonoImages",
    "AutoFilterColorImages",
    "AutoFilterGrayImages",
    "AutoPositionEPSFiles",
    "Binding",
    "CalCMYKProfile",
    "CalGrayProfile",
    "CalRGBProfile",
    "CannotEmbedFontPolicy",
    "ColorACSImageDict",
    "ColorImageDepth",
    "ColorImageDict",
    "ColorImageDownsampleThreshold",
    "ColorImageDownsampleType",
    "ColorImageFilter",
    "ColorImageResolution",
    "ConvertCMYKImagesToRGB",
    "ConvertImagesToIndexed",
    "CoreDistVersion",
    "CreateJobTicket",
    "DefaultRenderingIntent",
    "DetectBlends",
    "DoThumbnails",
    "DownsampleColorImages",
    "DownsampleGrayImages",
    "DownsampleMonoImages",
    "EmbedAllFonts",
    "EmitDSCWarnings",
    "EncodeColorImages",
    "EncodeGrayImages",
    "EncodeMonoImages",
    "EndPage",
    "GrayACSImageDict",
    "GrayImageDepth",
    "GrayImageDict",
    "GrayImageDownsampleThreshold",
    "GrayImageDownsampleType",
    "GrayImageFilter",
    "GrayImageResolution",
    "ImageMemory",
    "LZWEncodePages",
    "LockDistillerParams",
    "MaxSubsetPct",
    "MonoImageDepth",
    "MonoImageDict",
    "MonoImageDownsampleThreshold",
    "MonoImageDownsampleType",
    "MonoImageFilter",
    "MonoImageResolution",
    "NeverEmbed",
    "OPM",
    "OffOptimizations",
    "Optimize",
    "ParseDSCComments",
    "ParseDSCCommentsForDocInfo",
    "PassThroughJPEGImages",
    "PassThroughJPXImages",
    "PreserveCopyPage",
    "PreserveEPSInfo",
    "PreserveHalftoneInfo",
    "PreserveOPIComments",
    "PreserveOverprintSettings",
    "StartPage",
    "SubsetFonts",
    "TransferFunctionInfo",
    "UCRandBGInfo",
    "UseFlateCompression",
    "UsePrologue",
    "sRGBProfile",
];

/// gs debugging (`Use.html`, 'Debug switches'): like `-Z`, `-T` — no action,
/// silently.
pub const DEBUG_KEYS: &[&str] = &[
    "CCFONTDEBUG",
    "CFFDEBUG",
    "CMAPDEBUG",
    "DEBUG",
    "DOCIEDEBUG",
    "EPSDEBUG",
    "FAPIDEBUG",
    "INITDEBUG",
    "PDFDEBUG",
    "PDFWRDEBUG",
    "SETPDDEBUG",
    "STRESDEBUG",
    "TTFDEBUG",
    "VGIFDEBUG",
    "VJPGDEBUG",
];

/// The class table of the common keys (R5). The order matters: the first row whose name and
/// value fit is taken.
pub const ROWS: &[Row] = &[
    all(
        &["OutputFile"],
        When::Any,
        Supported,
        true,
        "output file; %d, %0Nd, %Nd, %ld, %x, %%; - for stdout",
    ),
    all(&["DEVICE"], When::Any, Supported, false, "device"),
    all(
        &["NODISPLAY"],
        When::Bool(true),
        Supported,
        false,
        "null device; stronger than -sDEVICE",
    ),
    all(
        &["r"],
        When::Whole,
        Supported,
        true,
        "resolution; without -r: 72, inkcov and ink_cov 75, bbox 4000, tiffscaled, tiffscaled4, tiffscaled8, tiffscaled24 and tiffscaled32 600",
    ),
    all(
        &["r"],
        When::Res,
        Supported,
        true,
        "fractional resolution or different X and Y",
    ),
    all(&["r"], When::Any, Refused, true, "resolution above 1000000"),
    // Canvas: supported on every raster device.
    //
    all(
        &["g"],
        When::Any,
        Supported,
        true,
        "canvas WxH pixels, fixed as with -dFIXEDMEDIA",
    ),
    all(
        &["FIXEDMEDIA"],
        When::Any,
        Supported,
        true,
        "fixed canvas: the page at the lower left, not scaled; any value, false too",
    ),
    all(
        &["PDFFitPage", "FitPage"],
        When::Any,
        Supported,
        true,
        "the page fitted to the canvas: a quarter turn by orientation, scaled and centred; any value, false too",
    ),
    all(
        &["DEVICEWIDTH", "DEVICEHEIGHT"],
        When::IntIn(1, 1_000_000),
        Supported,
        true,
        "canvas side in pixels",
    ),
    all(
        &["DEVICEWIDTH", "DEVICEHEIGHT"],
        When::Any,
        Refused,
        true,
        "a canvas side is a whole number of pixels",
    ),
    // gs `jpegcmyk` at N = 2 does not write the JPEG of the `tiffscaled32` raster (probe13
    // measurement), so N 2…8 is refused there; other values are checked in `raster.rs`
    // (`switch.value`).
    on(
        all(
            &["DownScaleFactor"],
            When::IntIn(2, ifpdf_separate::DOWNSCALE_MAX as i64),
            Refused,
            true,
            "a factor above 1 is not supported on jpegcmyk",
        ),
        &["jpegcmyk"],
    ),
    // `txtwrite`: formats 0–4; for another value gs reports a page drawing error and writes
    // nothing for the page.
    on(
        all(
            &["TextFormat"],
            When::IntIn(0, 4),
            Supported,
            false,
            "txtwrite output: 0 and 1 XML with positions (1 in blocks), 2 UTF-16LE text, 3 UTF-8 text (default), 4 XML with per-character attributes",
        ),
        &["txtwrite"],
    ),
    on(
        all(
            &["TextFormat"],
            When::Any,
            Refused,
            false,
            "txtwrite formats are 0 to 4",
        ),
        &["txtwrite"],
    ),
    // `bbox`: what counts as a mark. The keys that take marks out or recolour them are not
    // measured there.
    on(
        all(
            &["WhiteIsOpaque"],
            When::Bool(true),
            Supported,
            false,
            "bbox: white marks count too",
        ),
        &["bbox"],
    ),
    on(
        all(
            &["WhiteIsOpaque"],
            When::Bool(false),
            NoAction,
            false,
            "bbox: as without the switch (default false)",
        ),
        &["bbox"],
    ),
    on(
        all(
            &[
                "FILTERIMAGE",
                "FILTERTEXT",
                "FILTERVECTOR",
                "BlackText",
                "BlackVector",
            ],
            When::Bool(true),
            Refused,
            false,
            "they change which marks there are, which is not supported on bbox",
        ),
        &["bbox"],
    ),
    // The error diffusion devices sum the N x N blocks (the value is checked in
    // `raster.rs`); the screened devices write full size, as gs (`p5_dev`).
    //
    on(
        all(
            &["DownScaleFactor"],
            When::Any,
            Supported,
            true,
            "N x N pixel blocks summed before the error diffusion on tiffscaled, pngmonod and tiffscaled4, a whole number 1 to 8, -r at least N",
        ),
        ONEBIT_DIFFUSED,
    ),
    on(
        all(
            &["DownScaleFactor"],
            When::Any,
            NoAction,
            true,
            "no effect on pbmraw, pngmono and tiffsep1: written full size",
        ),
        ONEBIT_SCREENED,
    ),
    on(
        all(
            &["MinFeatureSize"],
            When::Any,
            Supported,
            true,
            "error diffusion on tiffscaled, pngmonod and tiffscaled4: 0 and 1 plain, 2 to 4 keep lone pixels in 2 x 2 groups (one output for 2, 3 and 4); another value is refused; not measured on the other devices",
        ),
        ONEBIT_DIFFUSED,
    ),
    // The gray and RGB devices that apply the switch; the value is checked in `raster.rs`
    // (`switch.value`), as on CMYK.
    on(
        all(
            &["DownScaleFactor"],
            When::Any,
            Supported,
            true,
            "N x N pixel blocks averaged into one, colours weighted by alpha, a whole number 1 to 8, -r at least N",
        ),
        DOWNSCALED,
    ),
    // gs ignores the switch there with any value (`s1389_dsval`).
    on(
        all(
            &["DownScaleFactor"],
            When::Any,
            NoAction,
            true,
            "no effect on tiff24nc and tiffgray, at any value: written full size",
        ),
        &["tiff24nc", "tiffgray"],
    ),
    // On CMYK the device decides the class (`raster.rs`). The RGB and gray devices have their
    // rows above.
    all(
        &["DownScaleFactor"],
        When::Any,
        Supported,
        true,
        "CMYK devices: N x N pixel blocks averaged into one on tiffsep, tiffscaled32, psdcmyk and psdcmyk16, a whole number 1 to 8, -r at least N; jpegcmyk takes 1 only; tiffscaled4 sums them before the error diffusion; no effect on the others",
    ),
    all(
        &["NupControl"],
        When::Names(&["", "1x1"]),
        NoAction,
        true,
        "one page per sheet, as without the switch",
    ),
    all(
        &["NupControl"],
        When::Any,
        Refused,
        true,
        "device geometry is not supported",
    ),
    all(
        &["FirstPage", "LastPage"],
        When::Integer,
        Supported,
        false,
        "pages of each input after the switch",
    ),
    all(
        &["PageList"],
        When::Any,
        Supported,
        false,
        "pages of each input after the switch, items in increasing order; stronger than FirstPage and LastPage",
    ),
    all(
        BOXES,
        When::Bool(true),
        Supported,
        true,
        "page box; with several, per page the first of Bleed, Trim, Art, Crop that the page has with an area, else MediaBox",
    ),
    by_default(
        all(BOXES, When::Bool(false), NoAction, true, "MediaBox"),
        "false",
        "Use.html",
    ),
    all(
        &["ShowAnnots"],
        When::Bool(false),
        Supported,
        true,
        "no annotations",
    ),
    by_default(
        all(
            &["ShowAnnots"],
            When::Bool(true),
            NoAction,
            true,
            "annotations shown",
        ),
        "true",
        "Use.html",
    ),
    by_default(
        all(
            &["Printed"],
            When::Bool(true),
            NoAction,
            true,
            "print mode of annotations and layers",
        ),
        "true",
        "measured",
    ),
    all(
        &["Printed"],
        When::Bool(false),
        Supported,
        true,
        "screen mode: annotations drawn unless Hidden or NoView, a popup only when open; layers by /AS for the View event. With -dBlackText or -dBlackVector: refused if a selected page has an annotation print and screen draw differently, or /OCProperties /D has /AS",
    ),
    all(
        &["NoUserUnit"],
        When::Bool(true),
        Supported,
        true,
        "/UserUnit removed from the selected pages in memory before rendering",
    ),
    by_default(
        all(
            &["NoUserUnit"],
            When::Bool(false),
            NoAction,
            true,
            "/UserUnit applied",
        ),
        "false",
        "Use.html",
    ),
    rgb_hint(
        all(
            &["DefaultGrayProfile"],
            When::Any,
            Supported,
            true,
            "ICC profile of DeviceGray; default is ours: sGrey",
        ),
        "the DeviceGray source, not the device profile; a file drawn as in print does not take it (a switch.ignored warning): DeviceGray is its black ink",
    ),
    rgb_hint(
        all(
            &["DefaultCMYKProfile"],
            When::Any,
            Supported,
            true,
            "ICC profile of DeviceCMYK; default: the CMYK output intent of a file that claims PDF/X, else ours: ISO Coated v2; on CMYK devices without -sOutputICCProfile the output of such a file stays its intent",
        ),
        "for a file drawn as in print it is the press: the DeviceCMYK source and the print profile at once",
    ),
    rgb_hint(
        all(
            &["DefaultRGBProfile"],
            When::Any,
            Supported,
            true,
            "ICC profile of DeviceRGB; default: the RGB output intent of a file that claims PDF/X, else ours: sRGB",
        ),
        "the DeviceRGB source, not the device profile",
    ),
    rgb_hint(
        all(
            &["OutputICCProfile"],
            When::Any,
            Supported,
            true,
            "output (print) profile; default: the CMYK output intent of a file that claims PDF/X, else ours: ISO Coated v2; on CMYK devices DeviceCMYK of such a file is converted from its intent into this profile, unless -sDefaultCMYKProfile names the same one",
        ),
        "the device profile, never the press (RGB or GRAY; default is ours: sRGB, sGrey); the file carries it",
    ),
    cond(
        &["UsePDFX3Profile"],
        When::Any,
        Cond::OutputIntent,
        "output profile and DeviceCMYK source, also of the print proof: the output intent profile (=0 or no number: the first intent, =N: intent N+1); refused unless CMYK, and on CMYK devices with -sOutputICCProfile; without the switch a file that claims PDF/X goes through its one GTS_PDFX intent, and =false gives the built-in profile; on RGB and gray devices refused for a file that is not drawn as in print and has the intent (use -difPDFProof -dUsePDFX3Profile)",
    ),
    all(
        &["UseOutputIntent"],
        When::Any,
        NoAction,
        true,
        "no effect, alone or with -dUsePDFX3Profile",
    ),
    device(
        split(
            all(
                &["BlackPtComp"],
                When::Int(1),
                Supported,
                true,
                "black point compensation with the output profile, passed to the renderer explicitly; without the switch: on at the default relative colorimetric intent",
            ),
            Supported,
            NoAction,
        ),
        Supported,
        "",
    ),
    rgb_hint(
        all(
            &["BlackPtComp"],
            When::Int(0),
            Supported,
            true,
            "no black point compensation with the output profile",
        ),
        "for a file drawn as in print, on the way into the plates; the way from press to screen keeps it",
    ),
    // `=1`: on CMYK the default; on RGB supported: `pngalpha` has default 4 (Devices.html,
    // PNG), `png16m`, `png16malpha` 1. There is no single default on RGB, so the row has no
    // `default` field (S-4), the defaults are in the hint. gs output on pbmraw and pngmono does
    // not change (`p5b_src`).
    //
    on(
        all(
            ALPHA,
            When::Ints(&[1, 2, 4]),
            NoAction,
            true,
            "no effect on pbmraw and pngmono: screened without anti-aliasing",
        ),
        &["pbmraw", "pngmono"],
    ),
    split(
        all(
            ALPHA,
            When::Int(1),
            NoAction,
            true,
            "no anti-aliasing; default 1, on pngalpha 4",
        ),
        NoAction,
        Supported,
    ),
    split(
        all(
            ALPHA,
            When::Ints(&[2, 4]),
            Supported,
            true,
            "anti-aliasing: RGB and gray devices; plates are drawn without it",
        ),
        Ignored,
        Supported,
    ),
    // What the default does there; a request on a 1-bit device is not dropped.
    on(
        all(
            &["Overprint"],
            When::Name("simulate"),
            NoAction,
            true,
            "a file made for print is drawn as in print without the switch",
        ),
        SIMULATED,
    ),
    //
    on(
        all(
            &["Overprint"],
            When::Name("simulate"),
            NoAction,
            true,
            "a document with overprint of a spot ink is drawn as in print without the switch",
        ),
        COMPOSITES,
    ),
    device(
        all(
            &["Overprint"],
            When::Name("simulate"),
            NoAction,
            true,
            "plates overprint by themselves; the proof always simulates",
        ),
        Refused,
        "a 1-bit device without the print proof does not overprint (ISO 32000-2 8.6.7); use -difPDFProof",
    ),
    all(
        &["Overprint"],
        When::Name("enable"),
        NoAction,
        true,
        "plates overprint by themselves; the proof always simulates",
    ),
    on(
        all(
            &["Overprint"],
            When::Name("disable"),
            Supported,
            true,
            "every object knocks out: /OP, /op, /OPM of the graphics state are not applied, and overprint alone does not make a file one for print",
        ),
        SIMULATED,
    ),
    // `/OP`, `/op`, `/OPM` of ExtGState are not applied, on the CMYK devices and with the print
    // proof; no action on RGB and gray without it.
    //
    device(
        all(
            &["Overprint"],
            When::Name("disable"),
            Supported,
            true,
            "every object knocks out: /OP, /op, /OPM of the graphics state are not applied",
        ),
        NoAction,
        "a 1-bit device without the print proof does not overprint anyway (ISO 32000-2 8.6.7)",
    ),
    // Printer's options on every raster device; `false` — the gs default.
    //
    all(
        FILTERS,
        When::Bool(true),
        Supported,
        true,
        "objects of the kind are not painted, at every anti-aliasing (image: images and stencil masks; text: glyphs; vector: fills, strokes, shadings, text with a stroke); clips and plates stay; nothing is dropped inside a tiling pattern cell",
    ),
    all(
        FILTERS,
        When::Bool(false),
        NoAction,
        true,
        "as without the switch (default false)",
    ),
    // By presence, as gs (`s1389_nt`).
    all(
        &["NOTRANSPARENCY"],
        When::Any,
        Supported,
        true,
        "no transparency: opacity, blend modes, soft masks and groups are not applied; overprint stays; any value, false too",
    ),
    // The black step of the `pdfwrite` path runs on the document before the render (`black.rs`).
    //
    all(
        &["BlackText", "BlackVector"],
        When::Bool(true),
        Supported,
        true,
        "text (-dBlackText) or paths (-dBlackVector) become black, or white when L* >= -dBlackThresholdL and |a*|, |b*| <= -dBlackThresholdC, before rendering, as the pdfwrite device writes them (see there); refused with -sProofProfile, -sDeviceLinkProfile, the profile, intent, black point and K keys by object kind, -dKPreserve=1|2, -sICCProfilesDir; every page of the file is changed, also outside -dFirstPage/-dLastPage",
    ),
    all(
        &["BlackText", "BlackVector"],
        When::Bool(false),
        NoAction,
        true,
        "as without the switch (default false)",
    ),
    // Every value comes here; one that is not a number is `switch.value` in `black.rs`.
    all(
        &["BlackThresholdL", "BlackThresholdC"],
        When::Any,
        Supported,
        true,
        "any number (default 90 and 3); acts only with -dBlackText or -dBlackVector",
    ),
    by_default(
        all(
            &["MaxSpots"],
            When::Int(10),
            NoAction,
            true,
            "spot plates per page",
        ),
        "10",
        "measured",
    ),
    cmyk_cond(
        cond(
            &["MaxSpots"],
            When::Integer,
            Cond::MaxSpots,
            "refused if a selected page has more spot colours than N; the print proof blends every spot colour",
        ),
        NoAction,
    ),
    all(
        &["NumRenderingThreads"],
        When::Integer,
        Supported,
        true,
        "threads",
    ),
    // The 1-bit TIFF devices.
    on(
        all(
            &["Compression"],
            When::Names(&["none", "lzw", "pack", "g3", "g4", "crle"]),
            Supported,
            true,
            "1-bit TIFF compression: none, lzw, pack, g3, g4, crle (Modified Huffman, TIFF 6.0 section 10); default g4 on tiffsep1, none on tiffscaled",
        ),
        &["tiffsep1", "tiffscaled"],
    ),
    on(
        all(
            &["Compression"],
            When::Names(&["none", "lzw", "pack"]),
            Supported,
            true,
            "1-bit CMYK TIFF compression: none (default), lzw, pack",
        ),
        &["tiffscaled4"],
    ),
    on(
        all(
            &["Compression"],
            When::Names(&["g3", "g4", "crle"]),
            Refused,
            true,
            "CCITT compression is defined for bilevel images (TIFF 6.0 sections 10 and 11); tiffscaled4 takes none, lzw, pack",
        ),
        &["tiffscaled4"],
    ),
    on(
        all(
            &["Compression"],
            When::Any,
            Refused,
            true,
            "1-bit TIFF compression: none, lzw, pack, g3, g4, crle (not g3, g4, crle on tiffscaled4)",
        ),
        &["tiffsep1", "tiffscaled", "tiffscaled4"],
    ),
    on(
        all(
            &["Compression"],
            When::Any,
            NoAction,
            true,
            "PSD and JPEG files are not compressed on choice",
        ),
        NO_COMPRESSION_DEVICES,
    ),
    all(
        &["Compression"],
        When::Names(&["lzw", "none"]),
        Supported,
        true,
        "TIFF compression",
    ),
    all(
        &["Compression"],
        When::Any,
        Refused,
        true,
        "TIFF compression: lzw or none",
    ),
    // On JPEG devices 1…100, 0 as without the key (75); anything else is a refusal (gs — code
    // 255, measurement A). On other devices the row is as before.
    on(
        all(
            &["JPEGQ"],
            When::IntIn(0, 100),
            Supported,
            true,
            "JPEG quality; 0 or no switch: 75",
        ),
        JPEG_DEVICES,
    ),
    on(
        all(
            &["JPEGQ"],
            When::Any,
            Refused,
            true,
            "JPEG quality: an integer 0 to 100",
        ),
        JPEG_DEVICES,
    ),
    split(
        all(&["JPEGQ"], When::Integer, Supported, true, "JPEG quality"),
        NoAction,
        Supported,
    ),
    all(
        &["stdout"],
        When::Name("%stderr"),
        Supported,
        false,
        "interpreter messages to stderr",
    ),
    all(
        &["NOPAUSE", "BATCH", "NOPROMPT", "NOPAGEPROMPT", "QUIET"],
        When::Any,
        NoAction,
        false,
        "service switch",
    ),
    // The files an input names.
    all(&["SAFER"], When::Any, Supported, false, SAFER_HINT),
    all(
        &["NOSAFER", "DELAYSAFER"],
        When::Any,
        Supported,
        false,
        NOSAFER_HINT,
    ),
    // Any value and the `-s` form; applies to the inputs after it.
    all(
        &["PDFSTOPONERROR"],
        When::Any,
        Supported,
        false,
        "any value: inputs after it are repaired only by the repair kinds this switch keeps",
    ),
    all(
        &["DeviceGrayToK"],
        When::Bool(true),
        NoAction,
        true,
        "gray is K = 1 - gray by the standard",
    ),
    device(
        all(
            &["DeviceGrayToK"],
            When::Bool(false),
            Refused,
            true,
            "gray is K = 1 - gray by the standard",
        ),
        NoAction,
        "the device path has no K; a file drawn as in print does not take the switch (a switch.ignored warning)",
    ),
    all(
        &["TIFFDateTime"],
        When::Bool(false),
        NoAction,
        true,
        "no time in TIFF (same input, same bytes)",
    ),
    all(
        &["TIFFDateTime"],
        When::Bool(true),
        Ignored,
        true,
        "no time in TIFF (same input, same bytes)",
    ),
    // The banding switches: the pass budget of the streaming render on the raster devices; no
    // action on `-dBandHeight` and on the device path of the screened 1-bit devices, whose
    // default screen does not stream.
    on(
        device(
            split(
                rgb_hint(
                    all(
                        &["MaxBitmap", "BufferSpace", "BandBufferSpace"],
                        When::Any,
                        NoAction,
                        false,
                        "memory: the output does not depend on it",
                    ),
                    BANDING_HINT,
                ),
                NoAction,
                Supported,
            ),
            NoAction,
            "memory: the output does not depend on it",
        ),
        &["pbmraw", "pngmono"],
    ),
    rgb_hint(
        all(
            &["MaxBitmap", "BufferSpace", "BandBufferSpace"],
            When::Any,
            Supported,
            false,
            BANDING_CMYK_HINT,
        ),
        BANDING_HINT,
    ),
    all(
        &["BandHeight"],
        When::Any,
        NoAction,
        false,
        "memory: the output does not depend on it",
    ),
    // Paper size: the canvas at `-dFIXEDMEDIA`, `-g` and fitting, without them the raster follows
    // the page. On every device the start size of a page with no `/MediaBox`.
    //
    all(
        &["PAPERSIZE"],
        When::Names(super::paper::NAMES),
        Supported,
        true,
        "canvas size with -dFIXEDMEDIA or -dPDFFitPage; without them the PDF page size wins; the size of a page with no /MediaBox that opens an input's run; ignored beside -dDEVICEWIDTHPOINTS or -dDEVICEHEIGHTPOINTS",
    ),
    all(
        &["PAPERSIZE"],
        When::Any,
        Ignored,
        true,
        "unknown paper size: Letter; names are case-sensitive",
    ),
    all(
        &["DEVICEWIDTHPOINTS", "DEVICEHEIGHTPOINTS"],
        When::Range(1, 1_000_000_000),
        Supported,
        true,
        "canvas side in points with -dFIXEDMEDIA, -g or -dPDFFitPage; without them the PDF page size wins; a side in points of a page with no /MediaBox that opens an input's run; -sPAPERSIZE is then ignored",
    ),
    all(
        &["DEVICEWIDTHPOINTS", "DEVICEHEIGHTPOINTS"],
        When::Any,
        Refused,
        true,
        "a canvas side is a number of points above 0",
    ),
    all(
        PDFWRITE_KEYS,
        When::Any,
        NoAction,
        true,
        "pdfwrite switch: not applied on raster devices",
    ),
    // The first of the three names that is given decides (`keys::image_filter`).
    all(
        &["NOINTERPOLATE"],
        When::Boolean,
        Supported,
        true,
        "true: images are not filtered, each pixel takes one sample, but a stencil mask with /Interpolate true at more than 2 pixels per sample is smoothed; false: images are filtered as the file asks, the default; decides before -dDOINTERPOLATE and -dInterpolateControl, whatever the order; with anti-aliasing too",
    ),
    all(
        &["DOINTERPOLATE"],
        When::Bool(false),
        Supported,
        true,
        "images are filtered as the file asks, the default; decides after -dNOINTERPOLATE and before -dInterpolateControl, whatever the order",
    ),
    all(
        &["InterpolateControl"],
        When::IntIn(0, 1),
        Supported,
        true,
        "0: as -dNOINTERPOLATE; 1: images are filtered as the file asks, the default; decides only without -dNOINTERPOLATE and -dDOINTERPOLATE; with anti-aliasing too",
    ),
    all(
        &["NOINTERPOLATE", "DOINTERPOLATE", "InterpolateControl"],
        When::Any,
        Ignored,
        true,
        "any other value is not applied: images are filtered as the file asks",
    ),
    all(
        &[
            "PrintSpotCMYK",
            "GridFitTT",
            "AlignToPixels",
            "ColorAccuracy",
            "PDFSTOPONWARNING",
            "UseCIEColor",
            "NOCIE",
            "QFactor",
            "PDFPassword",
        ],
        When::Any,
        Ignored,
        true,
        "quality or service switch: not applied",
    ),
    cond(
        &[
            "FONTPATH",
            "FONTMAP",
            "NOFONTMAP",
            "NONATIVEFONTMAP",
            "CIDFSubstPath",
            "CIDFSubstFont",
        ],
        When::Any,
        Cond::Fonts,
        "substitute fonts: refused if a selected page has a font that is not embedded",
    ),
    // Any value turns the switch on; the condition is pushed for the `Supported` class too
    // (`plan.rs`).
    Row {
        cond: Some(Cond::CidType0),
        ..all(
            &["NOCACHE"],
            When::Any,
            Supported,
            true,
            "glyphs as drawn without a glyph cache: Tr 0 and the fill of Tr 4 are the pixel-centre fill of the glyph outline at the whole-pixel origin, a Type 3 glyph with d1 is cut and stroked as when the cache refuses; any value, false too; no effect with anti-aliasing (-dTextAlphaBits or -dGraphicsAlphaBits above 1, pngalpha); refused if a selected page has a CIDFontType0 font, with anti-aliasing too",
        )
    },
    all(
        &[
            "DeviceNProfile",
            "NamedProfile",
            "BlendColorProfile",
            "OverrideICC",
            "SourceObjectICC",
            "UseFastColor",
        ],
        When::Any,
        Refused,
        true,
        "changes objects or plate colour: not supported",
    ),
    // Colour keys of the render on the CMYK devices. Every value comes here; one outside
    // the list is `switch.value` in `keys.rs`, a wrong profile file is `profile.*` in
    // `exec.rs`. No `default` field: on RGB and gray the rows keep the refusal of the
    // family.
    split(
        all(
            &["RenderIntent", "VectorIntent", "TextIntent", "ImageIntent"],
            When::Any,
            Supported,
            true,
            "rendering intent 0…3 (Perceptual, RelativeColorimetric, Saturation, AbsoluteColorimetric) instead of every intent of the page; by object kind (vector, text, image) it is stronger than -dRenderIntent; other values: switch.value; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    split(
        all(
            &["VectorBlackPt", "TextBlackPt", "ImageBlackPt"],
            When::Any,
            Supported,
            true,
            "black point compensation of the objects of the kind, 0 or 1, stronger than -dBlackPtComp; other values: switch.value; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    split(
        all(
            &["VectorKPreserve", "TextKPreserve", "ImageKPreserve"],
            When::Any,
            Supported,
            true,
            "black preservation of the objects of the kind, 0, 1 or 2 as -dKPreserve and stronger than it; other values: switch.value; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    split(
        all(
            &["VectorICCProfile", "TextICCProfile", "ImageICCProfile"],
            When::Any,
            Supported,
            true,
            "output profile of the objects of the kind (a CMYK profile of class prtr); the kind is the painting operator, not the order of objects; pages with transparency are not converted once more; the embedded profile stays the output profile; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    split(
        all(
            &["ProofProfile"],
            When::Any,
            Supported,
            true,
            "proof profile (RGB, CMYK or Gray of class mntr, prtr or scnr): object colour goes source → proof → proof → output, DeviceGray unchanged; a page with transparency is composed in the proof space and goes proof → output once, DeviceGray included, and is refused (render.not_ready) together with another output profile of an object kind; spot plates unchanged; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    // The device link of the finished process plates.
    split(
        all(
            &["DeviceLinkProfile"],
            When::Any,
            Supported,
            true,
            "device link profile (class link, CMYK to CMYK): the process plates of the rendered page go through it pixel by pixel, after -sProofProfile and before -dDownScaleFactor; spot plates unchanged; a pixel without process ink stays without ink; DeviceCMYK is not converted on the way; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    // `-dKPreserve=1|2`: on CMYK the lcms modes K only and K plane in CMYK → CMYK links of the
    // object colour, as gs (measurement Ch1a); on RGB and gray a refusal. Other values are not
    // measured in gs — a refusal with a 'value' line.
    //
    split(
        all(
            &["KPreserve"],
            When::Ints(&[1, 2]),
            Supported,
            true,
            "black preservation for CMYK → CMYK object colour: 1 — black-preserving K only, 2 — black-preserving K plane, by the object's rendering intent (not Absolute); group buffers and soft masks unchanged; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    by_default(
        all(
            &["KPreserve"],
            When::Int(0),
            NoAction,
            true,
            "no black preservation",
        ),
        "0",
        "GhostscriptColorManagement.html",
    ),
    all(
        &["ShowAcroForm"],
        When::Bool(false),
        Refused,
        true,
        "hiding form fields is not supported",
    ),
    // The gs default (`Use.html`): the gs output with the key equals the output without the key,
    // our output without the key equals the gs output without the key (a field with a kind —
    // matched on the stand; a field without a kind — render 'not ready' at any key): the class of a
    // missing key (S-4; Table G).
    by_default(
        all(
            &["ShowAcroForm"],
            When::Bool(true),
            NoAction,
            true,
            "form fields shown",
        ),
        "true",
        "Use.html; measured",
    ),
    all(&["PDFINFO"], When::Any, Refused, false, "use ifpdf info"),
    all(
        &["TrapX", "TrapY"],
        When::Any,
        Refused,
        true,
        "trapping is not part of the engine",
    ),
    all(
        DEBUG_KEYS,
        When::Any,
        NoAction,
        false,
        "a debugging switch: no effect",
    ),
];

/// The meaning of `-d<PREFIX>KeepUnconverted`.
const KEEP_UNCONVERTED_HINT: &str = "objects that colour conversion or downsampling cannot convert are left as written, each named in a warning; without the switch such an object fails the run (exit 1)";

/// Own keys: `-d<PREFIX>Draft`, `-d<PREFIX>Strict`, `-d<PREFIX>Proof`,
/// `-d<PREFIX>KeepUnconverted` (the name is after [`PREFIX`]; the first matching row decides).
pub const OWN_ROWS: &[Row] = &[
    // Only the raster devices skip what is not ready.
    on(
        all(
            &["Draft"],
            When::Bool(true),
            Ignored,
            false,
            "not applied on this device",
        ),
        &["pdfwrite", "nullpage", "txtwrite", "bbox"],
    ),
    all(
        &["Draft"],
        When::Bool(true),
        Supported,
        false,
        "draft: what is not ready is skipped and listed as warnings, exit 0",
    ),
    all(
        &["Strict"],
        When::Bool(true),
        Supported,
        false,
        "strict: an ignored switch is an error",
    ),
    split(
        all(
            &["Proof"],
            When::Bool(true),
            Supported,
            true,
            "print proof: every file is drawn as in print, plates through the print profile (ISO Coated v2, -sDefaultCMYKProfile, or the CMYK output intent of a file that claims PDF/X or with -dUsePDFX3Profile) to the device profile; spot colours by their equivalents, overprint simulated; without the switch the 8-bit RGB and gray devices draw so the files with overprint or a PDF/X claim (not one whose print conditions are all RGB or gray)",
        ),
        Ignored,
        Supported,
    ),
    //
    on(
        all(
            &["Proof"],
            When::Bool(false),
            Supported,
            true,
            "spot inks are drawn through their alternate colours, so what overprints them knocks them out; without the key a document with overprint of a spot ink is drawn as in print, its spot inks added into the four channels",
        ),
        COMPOSITES,
    ),
    //
    split(
        all(
            &["Proof"],
            When::Bool(false),
            NoAction,
            true,
            "no file is drawn as in print: the colours of the device, without overprint",
        ),
        NoAction,
        Supported,
    ),
    on(
        all(
            &["KeepUnconverted"],
            When::Bool(true),
            Supported,
            false,
            KEEP_UNCONVERTED_HINT,
        ),
        &["pdfwrite"],
    ),
    // Raster devices convert no document.
    all(
        &["KeepUnconverted"],
        When::Bool(true),
        NoAction,
        false,
        KEEP_UNCONVERTED_HINT,
    ),
];

/// Own `-s` keys: `-s<PREFIX>Omitted=<file>` (the name is after [`PREFIX`]).
pub const OWN_S_ROWS: &[Row] = &[all(
    &["Omitted"],
    When::Any,
    Supported,
    false,
    "records of what each drawn page leaves out: one JSON line per page appended to <file>; raster devices only",
)];

/// The hint of `-dSAFER`.
pub const SAFER_HINT: &str = "any value but false, anywhere on the line: every input reads only the files that --permit-file-read and --permit-file-all name, not its own folder";

/// The hint of `-dNOSAFER` and `-dDELAYSAFER`.
pub const NOSAFER_HINT: &str = "any value, before the first input: the files an input names are read at any local path; wins over -dSAFER";

/// The meaning of `--repair`: the help and the class.
pub const REPAIR_HINT: &str = "also repair the kinds with several candidates (bodies, trailers, catalogs), unreadable bodies at a correct entry and object streams with an unknown filter or broken Flate data that loses an object (every device and info)";

/// The meaning of `--memory=<size>`: the help and the class.
pub const MEMORY_HINT: &str = "memory limit of page rendering (4GiB, 512MiB); \
     by default 3/4 of physical memory, or of the cgroup memory limit on Linux when it is lower; \
     output does not depend on it";

/// The meaning of `--limit=<name>=<count>`: the help and the class.
pub const LIMIT_HINT: &str = "limit of page rendering that a refusal render.limit names: \
     work, pixels, image_work or shade_pieces; the count is taken as given at every resolution, but \
     with anti-aliasing a supersampled raster above 600 ppi raises work, pixels and shade_pieces as \
     their defaults; \
     may repeat, the last one of a name applies; for memory see --memory; \
     output does not depend on it";

/// The decision about a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Decision {
    pub class: Class,
    pub cond: Option<Cond>,
    /// No action only together with the key `-d<name>=<value>`, otherwise a refusal (the row
    /// `pdfwrite` `State::With`).
    pub with: Option<(&'static str, &'static str)>,
    pub hint: &'static str,
}

/// The class of a key on a device family (R5) and on the device `device`.
///
pub fn classify(switch: &Switch, kind: Kind, device: &str) -> Decision {
    let decide = |class, hint| Decision {
        class,
        cond: None,
        with: None,
        hint,
    };
    match switch.form {
        Form::Silent | Form::Quiet => return decide(NoAction, "service switch"),
        Form::Refuse => {
            return decide(
                Refused,
                "deferred page rendering and PostScript parameters are not supported",
            );
        }
        Form::Unknown => return decide(Ignored, "unknown switch"),
        Form::Repair => return decide(Supported, REPAIR_HINT),
        Form::Memory => return decide(Supported, MEMORY_HINT),
        Form::Limit => return decide(Supported, LIMIT_HINT),
        _ => {}
    }
    let (rows, name) = match switch.name.strip_prefix(PREFIX) {
        Some(own) if switch.form == Form::D => (OWN_ROWS, own),
        Some(own) if switch.form == Form::S => (OWN_S_ROWS, own),
        _ if kind == Kind::Pdfwrite => match crate::pdfwrite::keys::classify(switch) {
            Some(decision) => return decision,
            None => (&[][..], switch.name.as_str()),
        },
        _ => (ROWS, switch.name.as_str()),
    };
    let mut named = false;
    for row in rows
        .iter()
        .filter(|r| r.names.contains(&name))
        .filter(|r| r.devices.is_empty() || r.devices.contains(&device))
    {
        named = true;
        if !row.when.matches(&switch.value) {
            continue;
        }
        let geometry = GEOMETRY_KEYS.contains(&name);
        let placed = matches!(kind, Kind::Text | Kind::Bbox);
        if (kind == Kind::Null || (placed && !geometry)) && row.look {
            return decide(NoAction, row.hint);
        }
        // Own keys on `pdfwrite` follow the CMYK column: there is no colour proof.
        let proof = match kind {
            Kind::Cmyk | Kind::Pdfwrite => row.cmyk,
            Kind::Text | Kind::Bbox if geometry => row.cmyk,
            _ => row.rgb,
        };
        let additive = matches!(
            kind,
            Kind::Rgb | Kind::Gray | Kind::RgbDevice | Kind::GrayDevice
        );
        let own = match row.rgb_hint {
            Some(hint) if additive => hint,
            _ => row.hint,
        };
        let (class, hint) = match (kind, row.device) {
            (Kind::RgbDevice | Kind::GrayDevice, Some((class, hint))) if !hint.is_empty() => {
                (class, hint)
            }
            (Kind::RgbDevice | Kind::GrayDevice, Some((class, _))) => (class, own),
            _ => (proof, own),
        };
        let cond = if additive && !row.rgb_cond {
            None
        } else {
            row.cond
        };
        return Decision {
            class,
            cond,
            with: None,
            hint,
        };
    }
    if named {
        return decide(Refused, "this value is not supported");
    }
    let documented = ["d", "s"]
        .iter()
        .any(|p| DOC_KEYS.contains(&format!("{p}{name}").as_str()));
    if documented {
        decide(Refused, "not classified yet")
    } else {
        decide(Ignored, "an undocumented switch")
    }
}
