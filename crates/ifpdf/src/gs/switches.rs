//! The tables of keys of the gs mode (brief S1-47, R5): the key classes are data, the snapshot is
//! `DOC_KEYS`.
//! The `-h` help and the tests K1 are built from the tables.

use super::parse::{Form, Switch, Value};
use crate::PREFIX;

/// The `-d`/`-s` key names of the gs 10.08.0 help pages `Use.html`, `Devices.html`,
/// `VectorDevices.html` and the names of the 'Distiller Parameters' table of `VectorDevices.html`
/// (there they have
/// no `-d`/`-s`; the string ones are `-s`) are the 'help keys' of R5: a name with no row in the
/// class table is a 'refusal' (`switch.unsupported … not classified yet`), a name outside the
/// snapshot is 'not
/// applied'. The snapshot is `docs/tasks/S1-47/method/s147_gs_cli.py --doc-keys` over the
/// pages downloaded with `curl` from `https://ghostscript.readthedocs.io/en/gs10.08.0/` on
/// 2026-12-03; non-keys (examples `-dXYZ`, the template `-dAutoFilterxxxImages`, the joined
/// `-dTumbleswitches`) are removed (diff review of P1, item 3).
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
    /// A key of the S1-52 table whose `Plan` field is not yet in `main` (P2). Code 1.
    NotReady,
}

/// The device family for the classes (R5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Cmyk,
    /// RGB.
    Rgb,
    /// Gray (brief P5b, item 6): the class is the `gray` of the row, and without it `rgb`.
    Gray,
    /// RGB device without `-d<PREFIX>Proof`: output in the device colour space (brief S1-71
    /// P2b, item 6); class — `device` of the row, else as [`Kind::Rgb`].
    RgbDevice,
    /// Grey device without `-d<PREFIX>Proof`; class — `device` of the row, else as
    /// [`Kind::Gray`].
    GrayDevice,
    /// `nullpage`, `-dNODISPLAY`: keys of the output kind — no action (there is no output;
    /// measurement P1:
    /// gs on `nullpage` with `-dPrinted=false`, `-dNoUserUnit`, `-r72.5` — code 0, nothing).
    Null,
    /// `pdfwrite`: its own table `crate::pdfwrite::keys` ('Junction with S1-52').
    Pdfwrite,
    /// `txtwrite` (brief S1-77, decision 12): as [`Kind::Null`], except the keys of page geometry
    /// ([`GEOMETRY_KEYS`]), which act as on the CMYK devices.
    Text,
}

/// The keys of page geometry: on `txtwrite` they place the text as on the raster devices.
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
    /// `-dPrinted=false`: annotations that the modes draw differently, and `/D /AS`.
    Printed,
    /// Substitution fonts: the selected pages have a non-embedded font.
    Fonts,
    /// `-dMaxSpots=N`: the selected page has more than N spot inks.
    MaxSpots,
    /// The output profile is the output intent of the file: not CMYK.
    OutputIntent,
    /// `pdfwrite`, `-dPreserveHalftoneInfo=false`: the `ExtGState` of the selected pages has
    /// `/HT` (gs removes it; S1-52 table, refusal — queue 11).
    Halftone,
    /// `-dNOCACHE`: a selected page has a font whose Type 0 descendant is `CIDFontType0` (gs draws
    /// its glyphs without the glyph cache in a shape not described yet; S1-123 D5).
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
    /// `-r`: X and Y in 1…10⁶, any (brief S1-78 P2a, item 5).
    Res,
    /// Any boolean.
    Boolean,
    /// A number from a list, in thousandths (`-dCompatibilityLevel=1.4` — 1400).
    Levels(&'static [i64]),
    /// A number in a range, in thousandths, ends included.
    Range(i64, i64),
    /// An integer in a range, ends included; only the integer form (`50`), `50.0` and `1e1` are not
    /// (gs on `-dJPEGQ=50.0` — code 255, diff review of P5b, D-1).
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
    /// condition
    /// (brief P5a, R5). Gray — as RGB.
    pub rgb_cond: bool,
    /// The class on gray devices, if not as on RGB (brief P5b, item 6).
    pub gray: Option<Class>,
    /// Class and hint on RGB and grey devices without `-d<PREFIX>Proof` (brief S1-71 P2b,
    /// item 6), if not as with it; an empty hint — the row's.
    pub device: Option<(Class, &'static str)>,
    /// The devices of the row (brief P5b, item 5); empty — all.
    pub devices: &'static [&'static str],
    /// The gs default and its source: the value at which the class is the absence of the key (C-4).
    pub default: Option<(&'static str, &'static str)>,
    pub hint: &'static str,
    /// The hint on RGB and gray devices, with or without `-d<PREFIX>Proof`, if not the row's
    /// (S1-122): what the key does there.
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
        gray: None,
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

/// The hint on RGB and gray devices, with or without the proof (S1-122).
const fn rgb_hint(row: Row, hint: &'static str) -> Row {
    Row {
        rgb_hint: Some(hint),
        ..row
    }
}

const fn split(row: Row, cmyk: Class, rgb: Class) -> Row {
    Row { cmyk, rgb, ..row }
}

/// A class on gray devices different from that on RGB (brief P5b, item 6).
const fn gray(row: Row, gray: Class) -> Row {
    Row {
        gray: Some(gray),
        ..row
    }
}

/// Class on RGB and grey devices without `-d<PREFIX>Proof`, other than with it (brief S1-71
/// P2b, item 6); `hint` — empty: the row's.
const fn device(row: Row, class: Class, hint: &'static str) -> Row {
    Row {
        device: Some((class, hint)),
        ..row
    }
}

/// A row only for the devices `devices` (brief P5b, item 5).
const fn on(row: Row, devices: &'static [&'static str]) -> Row {
    Row { devices, ..row }
}

/// The banding switches on RGB and gray devices (brief S1-181 P4, D6).
const BANDING_HINT: &str = "memory: the pass budget of the streaming render, at least 256 MiB, -dBandBufferSpace before -dBufferSpace; a page whose output bitmap is at most -dMaxBitmap renders in one pass; the pixels do not depend on it, except that a page near a work limit may be drawn at a smaller k";

/// JPEG devices: `-dJPEGQ` is the file quality on them (brief P5b, item 5).
pub const JPEG_DEVICES: &[&str] = &["jpeg", "jpeggray", "jpegcmyk"];

/// Devices without a compression to choose: `-sCompression` does not change the output (brief
/// S1-78, P1, item 5;
/// measurement: `psdcmyk` with `lzw` — compression 0, `jpegcmyk` with `lzw` and `none` — equal
/// files).
pub const NO_COMPRESSION_DEVICES: &[&str] = &["psdcmyk", "psdcmyk16", "jpegcmyk"];

/// The error diffusion devices (brief S1-78 P5b, decision 6).
pub const ONEBIT_DIFFUSED: &[&str] = &["tiffscaled", "pngmonod", "tiffscaled4"];

/// The screened devices (brief S1-78 P5b, decision 5).
pub const ONEBIT_SCREENED: &[&str] = &["pbmraw", "pngmono", "tiffsep1"];

/// A condition only on CMYK: on RGB devices the class is `rgb` without the condition (brief P5a,
/// R5).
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

/// Input keys: allowed anywhere and act on the inputs after them (R2; measurement P1,
/// step 0, Table B). `PreserveAnnots` is an input key of `pdfwrite` (S1-57 `measurements.md`
/// §4 item 1); `ShowAcroForm` is there for the position: the gs output does not depend on it (same
/// place, §1 item 6),
/// and after an input it is not `switch.ignored` (brief P6b, item 1 (a)). The list is shared with
/// the raster: there
/// `-dShowAcroForm=false` after an input is a refusal of its own row (S1-57 P3, R6).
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
/// the raster gs does not apply them — no action (R5; measurement — `measurements.md`, part P1,
/// Table F).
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

/// gs debugging (`Use.html`, 'Debug switches'): like `-Z`, `-T` — no action, silently
/// (part P1, `measurements.md`).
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
        "resolution; without -r: 72, inkcov and ink_cov 75, tiffscaled, tiffscaled4, tiffscaled8, tiffscaled24 and tiffscaled32 600",
    ),
    split(
        all(
            &["r"],
            When::Res,
            Supported,
            true,
            "fractional resolution or different X and Y; RGB and gray devices, with or without the print proof, take one whole ppi",
        ),
        Supported,
        Refused,
    ),
    all(&["r"], When::Any, Refused, true, "resolution above 1000000"),
    // Canvas (brief S1-78 P2a, item 5): supported on every raster device (brief S1-177 P2,
    // decision 6), but fitting only on CMYK: on RGB and gray it is refused as before.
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
    split(
        all(
            &["PDFFitPage", "FitPage"],
            When::Any,
            Supported,
            true,
            "the page fitted to the canvas: a quarter turn by orientation, scaled and centred; any value, false too; RGB and gray devices, with or without the print proof, take the page size",
        ),
        Supported,
        Refused,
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
    // Coordinator's ruling on K1j (S1-78 P2b, `review.md`), outcome (b): gs `jpegcmyk` at
    // N = 2 does not write the JPEG of the `tiffscaled32` raster (probe13 measurement), so
    // N 2…8 is refused there; other values are checked in `raster.rs` (`switch.value`).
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
    // `txtwrite` (brief S1-77, decision 12): formats 0–4; for another value gs reports a page
    // drawing error and writes nothing for the page (research/34 §7).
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
    // Brief S1-78 P5b, decisions 6 and 8: the error diffusion devices sum the N x N blocks
    // (the value is checked in `raster.rs`); the screened devices write full size, as gs
    // (`p5_dev`).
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
    // Brief S1-78 P5a, decision 2: the gray and RGB devices that apply the switch; the value
    // is checked in `raster.rs` (`switch.value`), as on CMYK.
    on(
        all(
            &["DownScaleFactor"],
            When::Any,
            Supported,
            true,
            "N x N pixel blocks averaged into one on tiffscaled8 and tiffscaled24, a whole number 1 to 8, -r at least N",
        ),
        &["tiffscaled8", "tiffscaled24"],
    ),
    // Brief S1-78 P2b, item 4: on CMYK the device decides the class (`raster.rs`).
    split(
        all(
            &["DownScaleFactor"],
            When::Any,
            Supported,
            true,
            "N x N pixel blocks averaged into one on tiffsep, tiffscaled32, psdcmyk and psdcmyk16, a whole number 1 to 8, -r at least N; jpegcmyk takes 1 only; tiffscaled4 sums them before the error diffusion; no effect on the other CMYK devices; of the RGB and gray devices only tiffscaled8, tiffscaled24, tiffscaled and pngmonod take it (no effect on pbmraw and pngmono), device geometry on the others is not supported",
        ),
        Supported,
        Refused,
    ),
    split(
        all(
            &["NupControl"],
            When::Names(&["", "1x1"]),
            NoAction,
            true,
            "one page per sheet, as without the switch; device geometry on RGB and gray devices is not supported",
        ),
        NoAction,
        Refused,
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
        "measurements.md §3 A",
    ),
    cond(
        &["Printed"],
        When::Bool(false),
        Cond::Printed,
        "screen mode: refused if a selected page has an annotation the modes draw differently, or /OCProperties /D has /AS",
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
    device(
        gray(
            all(
                &["DefaultGrayProfile"],
                When::Any,
                Supported,
                true,
                "ICC profile of DeviceGray; default is ours: sGrey; the gray print proof keeps its own sGrey as the target, so it cannot take another DeviceGray profile",
            ),
            Refused,
        ),
        Supported,
        "the DeviceGray source on RGB devices too, and on gray devices it is not the device profile",
    ),
    all(
        &["DefaultCMYKProfile"],
        When::Any,
        Supported,
        true,
        "ICC profile of DeviceCMYK; default is ours: ISO Coated v2",
    ),
    device(
        gray(
            split(
                all(
                    &["DefaultRGBProfile"],
                    When::Any,
                    Supported,
                    true,
                    "ICC profile of DeviceRGB; default is ours: sRGB; the RGB print proof keeps its own sRGB as the target, so it cannot take another DeviceRGB profile",
                ),
                Supported,
                Refused,
            ),
            Supported,
        ),
        Supported,
        "the DeviceRGB source on gray devices too, and on RGB devices it is not the device profile",
    ),
    device(
        split(
            all(
                &["OutputICCProfile"],
                When::Any,
                Supported,
                true,
                "output (print) profile; default is ours: ISO Coated v2; the print proof always ends in its own sRGB",
            ),
            Supported,
            Refused,
        ),
        Supported,
        "device profile of RGB and gray devices without the print proof (RGB or GRAY; default is ours: sRGB, sGrey); the file carries it",
    ),
    cond(
        &["UsePDFX3Profile"],
        When::Any,
        Cond::OutputIntent,
        "output profile and DeviceCMYK source, also of the print proof: the output intent profile (=0 or no number: the first intent, =N: intent N+1); refused unless CMYK or with -sOutputICCProfile; on RGB and gray devices without the print proof refused when the file has the intent (use -difPDFProof -dUsePDFX3Profile)",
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
                "black point compensation with the output profile, passed to the renderer explicitly; without the switch: on at the default relative colorimetric intent; the print proof always uses it",
            ),
            Supported,
            NoAction,
        ),
        Supported,
        "",
    ),
    device(
        split(
            all(
                &["BlackPtComp"],
                When::Int(0),
                Supported,
                true,
                "no black point compensation with the output profile; the print proof always converts print to sRGB with it",
            ),
            Supported,
            Refused,
        ),
        Supported,
        "",
    ),
    // `=1`: on CMYK the default (measurements.md, P1 step 0); on RGB supported: `pngalpha` has
    // default 4 (Devices.html, PNG), `png16m`, `png16malpha` 1 (measurement of the brief author
    // P5a). There is no single default on RGB, so the row has no `default` field (S-4), the
    // defaults are in the hint (diff review P5a, item 3).
    // Brief S1-78 P5b, decision 8: gs output on pbmraw and pngmono does not change (`p5b_src`).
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
    device(
        all(
            &["Overprint"],
            When::Name("simulate"),
            NoAction,
            true,
            "plates overprint by themselves; the proof always simulates",
        ),
        Refused,
        "RGB and gray devices without the print proof do not overprint (ISO 32000-2 8.6.7); use -difPDFProof",
    ),
    all(
        &["Overprint"],
        When::Name("enable"),
        NoAction,
        true,
        "plates overprint by themselves; the proof always simulates",
    ),
    // Brief S1-78-P3, items 3, 10: on the CMYK devices `/OP`, `/op`, `/OPM` of ExtGState
    // are not applied; RGB and gray keep their classes: the refusal with the print proof, no
    // action without it (S1-71 P2b).
    device(
        split(
            all(
                &["Overprint"],
                When::Name("disable"),
                Supported,
                true,
                "every object knocks out: /OP, /op, /OPM of the graphics state are not applied; CMYK devices only",
            ),
            Supported,
            Refused,
        ),
        NoAction,
        "RGB and gray devices without the print proof do not overprint anyway (ISO 32000-2 8.6.7)",
    ),
    // Brief S1-78-P3, items 2, 4, 10: printer's options, CMYK devices; `false` — the
    // gs default.
    split(
        all(
            FILTERS,
            When::Bool(true),
            Supported,
            true,
            "objects of the kind are not painted (image: images and stencil masks; text: glyphs; vector: fills, strokes, shadings, text with a stroke); clips and plates stay; nothing is dropped inside a tiling pattern cell; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    split(
        all(
            &["NOTRANSPARENCY"],
            When::Bool(true),
            Supported,
            true,
            "no transparency: opacity, blend modes, soft masks and groups are not applied; overprint stays; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    // No `default` field: on RGB and gray the row keeps the refusal of the family.
    split(
        all(
            &[
                "FILTERIMAGE",
                "FILTERTEXT",
                "FILTERVECTOR",
                "NOTRANSPARENCY",
            ],
            When::Bool(false),
            NoAction,
            true,
            "as without the switch (default false)",
        ),
        NoAction,
        Refused,
    ),
    // Brief S1-78-P3, items 8, 10: the black step of the `pdfwrite` path runs on the
    // document before the render (`black.rs`). No `default` field: on RGB and gray the
    // rows keep the refusal of the family.
    split(
        all(
            &["BlackText", "BlackVector"],
            When::Bool(true),
            Supported,
            true,
            "text (-dBlackText) or paths (-dBlackVector) become black, or white when L* >= -dBlackThresholdL and |a*|, |b*| <= -dBlackThresholdC, before rendering, as the pdfwrite device writes them (see there); refused with -sProofProfile, -sDeviceLinkProfile, the profile, intent, black point and K keys by object kind, -dKPreserve=1|2, -sICCProfilesDir; every page of the file is changed, also outside -dFirstPage/-dLastPage; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    split(
        all(
            &["BlackText", "BlackVector"],
            When::Bool(false),
            NoAction,
            true,
            "as without the switch (default false)",
        ),
        NoAction,
        Refused,
    ),
    // Every value comes here; one that is not a number is `switch.value` in `black.rs`.
    split(
        all(
            &["BlackThresholdL", "BlackThresholdC"],
            When::Any,
            Supported,
            true,
            "any number (default 90 and 3); acts only with -dBlackText or -dBlackVector; CMYK devices only",
        ),
        Supported,
        Refused,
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
        "measurements.md §2 F",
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
    // Brief S1-78 P5b, decisions 7 and 8: the 1-bit TIFF devices.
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
    // Brief P5b, item 5: on JPEG devices 1…100, 0 as without the key (75); anything else is a
    // refusal (gs — code 255, measurement A). On other devices the row is as before.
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
        &[
            "NOPAUSE",
            "BATCH",
            "NOPROMPT",
            "NOPAGEPROMPT",
            "SAFER",
            "NOSAFER",
            "DELAYSAFER",
            "QUIET",
        ],
        When::Any,
        NoAction,
        false,
        "service switch",
    ),
    // S1-61 P4 (G15, G16): any value and the `-s` form; applies to the inputs after it.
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
        "RGB and gray devices without the print proof have no K",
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
    // The banding switches (brief S1-181 P4, D6): the pass budget of the streaming render on RGB
    // and gray devices; no action on CMYK, on `-dBandHeight` and on the device path of the
    // screened 1-bit devices, whose default screen does not stream.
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
        split(
            all(
                &["MaxBitmap", "BufferSpace", "BandBufferSpace"],
                When::Any,
                NoAction,
                false,
                "memory: the output does not depend on it",
            ),
            NoAction,
            Supported,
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
    // Paper size (brief S1-78 P2a, item 5): the canvas at `-dFIXEDMEDIA` and `-g`, on CMYK also at
    // fitting, without them the raster follows the page. On every device the start size of a
    // page with no `/MediaBox` (S1-122). RGB and gray refuse fitting, so their hints leave it out
    // (brief S1-177 P2, decision 6).
    rgb_hint(
        all(
            &["PAPERSIZE"],
            When::Names(super::paper::NAMES),
            Supported,
            true,
            "canvas size with -dFIXEDMEDIA or -dPDFFitPage; without them the PDF page size wins; the size of a page with no /MediaBox that opens an input's run; ignored beside -dDEVICEWIDTHPOINTS or -dDEVICEHEIGHTPOINTS",
        ),
        "canvas size with -dFIXEDMEDIA; without it the PDF page size wins; the size of a page with no /MediaBox that opens an input's run; ignored beside -dDEVICEWIDTHPOINTS or -dDEVICEHEIGHTPOINTS",
    ),
    all(
        &["PAPERSIZE"],
        When::Any,
        Ignored,
        true,
        "unknown paper size: Letter; names are case-sensitive",
    ),
    rgb_hint(
        all(
            &["DEVICEWIDTHPOINTS", "DEVICEHEIGHTPOINTS"],
            When::Range(1, 1_000_000_000),
            Supported,
            true,
            "canvas side in points with -dFIXEDMEDIA, -g or -dPDFFitPage; without them the PDF page size wins; a side in points of a page with no /MediaBox that opens an input's run; -sPAPERSIZE is then ignored",
        ),
        "canvas side in points with -dFIXEDMEDIA or -g; without them the PDF page size wins; a side in points of a page with no /MediaBox that opens an input's run; -sPAPERSIZE is then ignored",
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
    // Brief S1-240 D7: the first of the three names that is given decides (`keys::image_filter`).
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
    // Brief S1-123 D1, D5, I1: any value turns the switch on; the condition is pushed for the
    // `Supported` class too (`plan.rs`).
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
    // Brief S1-78-P3, items 5, 6, 10: colour keys of the render on the CMYK devices.
    // Every value comes here; one outside the list is `switch.value` in `keys.rs`, a wrong
    // profile file is `profile.*` in `exec.rs`. No `default` field: on RGB and gray the
    // rows keep the refusal of the family.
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
            "proof profile (RGB, CMYK or Gray of class mntr, prtr or scnr): object colour goes source → proof → proof → output; DeviceGray and spot plates unchanged; a page with transparency is refused (render.not_ready) unless -dNOTRANSPARENCY; CMYK devices only",
        ),
        Supported,
        Refused,
    ),
    // Brief S1-78-P3, item 7: the device link of the finished process plates.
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
    // `-dKPreserve=1|2` (S1-54 Ch1a): on CMYK the lcms modes K only and K plane in CMYK → CMYK
    // links of the object colour, as gs (measurement Ch1a, `docs/tasks/S1-54/measurements.md` §3);
    // on RGB and gray a refusal. Other values are not measured in gs — a refusal with a 'value'
    // line.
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
    // missing key (S-4; `measurements.md`, part P1, Table G).
    by_default(
        all(
            &["ShowAcroForm"],
            When::Bool(true),
            NoAction,
            true,
            "form fields shown",
        ),
        "true",
        "Use.html; measurements.md, part P1, Table G",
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

/// The meaning of `-d<PREFIX>KeepUnconverted` (brief S1-263 P6-1, Q10).
const KEEP_UNCONVERTED_HINT: &str = "objects that colour conversion or downsampling cannot convert are left as written, each named in a warning; without the switch such an object fails the run (exit 1)";

/// Own keys: `-d<PREFIX>Draft`, `-d<PREFIX>Strict`, `-d<PREFIX>Proof`,
/// `-d<PREFIX>KeepUnconverted` (the name is after [`PREFIX`]; the first matching row decides).
pub const OWN_ROWS: &[Row] = &[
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
            "print proof on png16m, pngalpha, png16malpha, jpeg, tiff24nc, tiffscaled24: plates through the print profile (ISO Coated v2, or the CMYK output intent with -dUsePDFX3Profile; -sOutputICCProfile is refused) to sRGB; on pnggray, jpeggray, tiffgray, tiffscaled8: the composite through the print profile to sGrey, so DeviceGray goes through print too; spot colours by their equivalents, overprint simulated",
        ),
        Ignored,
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

/// The meaning of `--repair` (S1-61 P4): the help and the class.
pub const REPAIR_HINT: &str = "also repair the kinds with several candidates (bodies, trailers, catalogs), unreadable bodies at a correct entry and object streams with an unknown filter or broken Flate data that loses an object (every device and info)";

/// The meaning of `--memory=<size>` (S1-75 P3, R1): the help and the class.
pub const MEMORY_HINT: &str = "memory limit of page rendering (4GiB, 512MiB); \
     by default 3/4 of physical memory, or of the cgroup memory limit on Linux when it is lower; \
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

/// The class of a key on a device family (R5) and on the device `device` (rows with
/// devices, brief P5b, item 5).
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
        if (kind == Kind::Null || (kind == Kind::Text && !geometry)) && row.look {
            return decide(NoAction, row.hint);
        }
        // Own keys on `pdfwrite` follow the CMYK column: there is no colour proof.
        let proof = match kind {
            Kind::Cmyk | Kind::Pdfwrite => row.cmyk,
            Kind::Text if geometry => row.cmyk,
            Kind::Gray | Kind::GrayDevice => row.gray.unwrap_or(row.rgb),
            Kind::Rgb | Kind::RgbDevice | Kind::Null | Kind::Text => row.rgb,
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
