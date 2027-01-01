//! The `pdfwrite` keys: the rows of the table 'gs keys → `Plan`' as data — key, values, state, gs
//! default (C-4), owner — and the common keys `U` on `pdfwrite` (R5 'On `pdfwrite`'). The classes,
//! the `-h` help and the tests are built from the table.
//!
//!
//!
//! The owner of a row names the work that executes it:
//! - 'base' — this table itself (no action, a write parameter, a refusal);
//! - 'cmyk', 'gray-rgb', 'black', 'images', 'fonts', 'annotations', 'text-paths', 'flattening',
//!   'repair', 'one-bit', 'pdfa', 'pdfx' — the step of that name; a row whose `Plan` field is
//!   missing is 'not ready' (`switch.not_ready`);
//! - 'open' — not done: the refusal `switch.unsupported`.

use crate::gs::parse::{Switch, Value};
use crate::gs::switches::{Class, Cond, Decision, NOSAFER_HINT, SAFER_HINT, When};

/// The state of a row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// The pipeline executes it.
    Base,
    /// No action, code 0.
    NoAction,
    /// Not applied: `Warning: switch.ignored`; with `-difPDFStrict` — an error.
    Ignored,
    /// No action if the condition on the selected pages is not violated; otherwise a refusal.
    Cond(Cond),
    /// No action only together with the key `-d<name>=<value>`; otherwise a refusal.
    With(&'static str, &'static str),
    /// The write parameter `Layout::Classic`: an xref table, no object streams.
    Classic,
    /// The write parameter `linearized`: a linearized file with classic tables.
    Linear,
    /// `-dCompatibilityLevel`: the output version is not below N; N below the document version is a
    /// refusal.
    Version,
    /// The refusal `switch.unsupported`.
    Refused,
    /// The field of the owner part is not yet in `main`: `switch.not_ready`.
    NotReady,
}

impl State {
    /// The class of a key (R5).
    pub fn class(self) -> Class {
        match self {
            State::Base | State::Classic | State::Linear | State::Version => Class::Supported,
            State::NoAction | State::Cond(_) | State::With(..) => Class::NoAction,
            State::Ignored => Class::Ignored,
            State::Refused => Class::Refused,
            State::NotReady => Class::NotReady,
        }
    }
}

/// A row of the `pdfwrite` key table.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    /// Names without `-d`/`-s`.
    pub names: &'static [&'static str],
    pub when: When,
    pub state: State,
    /// The gs default and its source: the value at which the class is the absence of the key (C-4).
    pub default: Option<(&'static str, &'static str)>,
    /// The owner of a row (see the start of the module).
    pub owner: &'static str,
    pub hint: &'static str,
}

const fn key(
    names: &'static [&'static str],
    when: When,
    state: State,
    owner: &'static str,
    hint: &'static str,
) -> Key {
    Key {
        names,
        when,
        state,
        default: None,
        owner,
        hint,
    }
}

//
const fn same(
    names: &'static [&'static str],
    when: When,
    default: &'static str,
    source: &'static str,
    hint: &'static str,
) -> Key {
    Key {
        default: Some((default, source)),
        ..key(names, when, NoAction, S147, hint)
    }
}

use State::{Base, Classic, Ignored, Linear, NoAction, Refused, Version};

const S147: &str = "base";
/// Owner of the annotation rows.
const S157: &str = "annotations";
const S156: &str = "images";
const S158: &str = "fonts";
/// Hint `-dPDFSETTINGS`.
const PRESETS: &str = "applies what the set changes against /default, an explicit switch wins in any order: /screen and /ebook convert colour to RGB, as -sColorConversionStrategy=RGB, write PDF 1.5 and take overprint, black generation and undercolour removal out of the graphics states; /ebook turns all pages by the majority of the text; all four downsample images and write lossless photographs as JPEG (-dAutoFilterColorImages=false -dColorImageFilter=/FlateEncode, and the same pair for Gray, keeps them lossless); /printer and /prepress embed fonts, the base 14 included; /default changes nothing; a part of a set the engine does not do is named in a warning switch.ignored";
/// Hint `-dEmbedAllFonts`, `-dEmbedSubstituteFonts=true`.
const EMBED: &str = "embeds the substitutes the engine draws with, except the base 14; warnings for fonts left unembedded";
const ANY: When = When::Any;
const S154: &str = "black";
/// Hint `-dBlackText`, `-dBlackVector`: the class, the record and the differences from gs (a)–(e)
/// and (zh) — a refusal on a stream the step cannot read.
///
const BLACK: &str = "text (-dBlackText) or paths (-dBlackVector) in gray, RGB, CMYK, CalGray, CalRGB, Lab or ICC colour become black 0 g, or white 1 g when L* >= -dBlackThresholdL and |a*|, |b*| <= -dBlackThresholdC; under overprint with /OPM 1 an object in DeviceCMYK or in an ICC CMYK equal to the output profile is written 0 0 0 1 k (0 0 0 0 k) and does not knock out; under /DefaultGray it is written 0 0 0 1 k; with -sColorConversionStrategy=Gray or RGB it is 0 g or 1 g in these cases too, under /DefaultGray with =RGB 0 0 0 rg or 1 1 1 rg; the white area is centred on a* = b* = 0; without -sDefault*Profile the thresholds use the profile of the output intent of a first input that claims PDF/X or, without a colour conversion or with =CMYK, of a definition file or of -c, else the built-in profiles (the DeviceCMYK boundary is K 0.155); -dUsePDFX3Profile=false: the built-in profiles; transform.context, exit 1 and no output file where an object colour cannot be written in place, the error names the kind; without a colour conversion a non-CMYK -sOutputICCProfile is profile.space, exit 1; a stream with a filter the engine cannot decode is pdf.unsupported, exit 1 and no output file";
/// Thresholds: any number, as in gs (§6); |v| ≥ 10¹² is a value refusal.
const THRESHOLD: When = When::Range(-999_999_999_999_999, 999_999_999_999_999);
const THRESHOLD_HINT: &str = "any number; acts only with -dBlackText or -dBlackVector";
/// Profile keys: the sources of the `-dBlackText`/`-dBlackVector` thresholds, the output one is P
/// (T9);
/// on conversion to gray and RGB — the sources of Device colour and P (`plan::colors`).
pub const PROFILES: [&str; 4] = [
    "DefaultGrayProfile",
    "DefaultRGBProfile",
    "DefaultCMYKProfile",
    "OutputICCProfile",
];
/// Keys of 'colour management' without profiles: no action, with `-dBlackText` or
/// `-dBlackVector` — a refusal (`plan::black`). The table rows are by class on conversion to
/// gray and RGB: `OverrideICC`, `UseFastColor`, [`COLOUR_UNSUPPORTED`], [`COLOUR_INERT`].
///
pub const COLOUR_MANAGEMENT: &[&str] = &[
    "OverrideICC",
    "UseFastColor",
    "ProofProfile",
    "DeviceLinkProfile",
    "NamedProfile",
    "DeviceNProfile",
    "BlendColorProfile",
    "SourceObjectICC",
    "VectorICCProfile",
    "TextICCProfile",
    "ImageICCProfile",
    "VectorIntent",
    "TextIntent",
    "ImageIntent",
    "VectorBlackPt",
    "TextBlackPt",
    "ImageBlackPt",
    "VectorKPreserve",
    "TextKPreserve",
    "ImageKPreserve",
    "ICCOutputColors",
    "UseCIEColor",
    "NOCIE",
    "NOSUBSTDEVICECOLORS",
    "DeviceGrayToK",
];

/// Keys not supported yet: on conversion — a refusal (`plan::colors`), without it — no action.
pub const COLOUR_UNSUPPORTED: &[&str] = &[
    "ProofProfile",
    "DeviceLinkProfile",
    "NamedProfile",
    "DeviceNProfile",
    "BlendColorProfile",
    "SourceObjectICC",
    "VectorICCProfile",
    "TextICCProfile",
    "ImageICCProfile",
    "VectorIntent",
    "TextIntent",
    "ImageIntent",
    "VectorBlackPt",
    "TextBlackPt",
    "ImageBlackPt",
    "VectorKPreserve",
    "TextKPreserve",
    "ImageKPreserve",
    "ICCOutputColors",
];

/// Keys without action also under conversion to gray and RGB.
const COLOUR_INERT: &[&str] = &[
    "UseCIEColor",
    "NOCIE",
    "NOSUBSTDEVICECOLORS",
    "DeviceGrayToK",
];

/// The reason for refusing a key of [`COLOUR_UNSUPPORTED`] on conversion (`plan::colors`).
/// The text follows 'with -sColorConversionStrategy=<value>: '.
pub const UNSUPPORTED_WITH_CONVERSION: &str =
    "not supported yet: proofing, device links and per-object ICC settings";

/// Owner of the rows of conversion to gray and RGB.
const S172: &str = "gray-rgb";
/// Hint `-sColorConversionStrategy=Gray`, `=RGB`.
const GRAY_RGB: &str = "converts colour to DeviceGray or DeviceRGB through ICC profiles: the target is -sOutputICCProfile, without it the built-in sGrey or sRGB; DeviceCMYK, and with =Gray DeviceRGB, of a first input that claims PDF/X are read through the profile of its output intent, unless -sDefaultCMYKProfile, -sDefaultRGBProfile or -dUsePDFX3Profile=false says otherwise; output intents are dropped, PDF/X and PDF/A claims, those of an unknown part too, are dropped with conform.dropped warnings";

/// Owner of the `=CMYK` row and of the Preserve pair.
const S152: &str = "cmyk";
/// Hint of `-sColorConversionStrategy=CMYK`.
const CMYK: &str = "converts colour to DeviceCMYK through ICC profiles: the target is -sOutputICCProfile, without it the CMYK profile of the output intent of a definition file or of -c, or of a first input that claims PDF/X (-dUsePDFX3Profile: of any file), else the built-in output profile; DeviceCMYK and DeviceGray stay as they are; the output intent with the target profile is kept, with the PDF/X and PDF/A claims that still hold; other output intents are dropped, and claims that no longer hold or are of an unknown part with conform.dropped warnings; a colour under overprint mode 1 keeps covering what lies beneath (DeviceN of the process inks); with it -dKPreserve=1 and =2 preserve black where ICC CMYK colour other than the output profile is converted (black-preserving K only and K plane)";
/// Hint of `-dPreserveSeparation=false`, `-dPreserveDeviceN=false` (ruling 5b).
///
const PAIR: &str = "with -sColorConversionStrategy=CMYK, Gray or RGB: spot colours of this kind whose alternate is the Device space of the strategy are converted to it, other spots are kept; without a strategy: refused";

/// The 'not ready' text of a colour conversion key.
pub const TRANSFORM_NOT_READY: &str = "pdfwrite transform not available yet";

// Refusal causes of the rows not done.
const Q4: &str = "not supported yet: device-independent colour and CMYK images to RGB";
const Q13: &str = "not supported yet: filtering object kinds";
const Q14: &str = "not supported yet";
const FIT: &str = "not supported yet: fitting and N-up";
/// Owner of the `-dPDFA` rows.
const S186: &str = "pdfa";
/// Owner of the rows of device settings, flattening and page rotation.
const S1394: &str = "press-settings";
/// Owner of the PDF/X and version rows.
const S188: &str = "pdfx";
const PDFX: &str = "PDF/X: =1 PDF/X-1a mode, =3 (also no value, true, false, 2) PDF/X-3 mode, \
     both PDF 1.3, transparency flattened; =4 PDF/X-4, PDF 1.6; =1 and =3 write no claim of \
     their own (a /DOCINFO pdfmark in a definition file or in -c gives GTS_PDFXVersion), =4 \
     writes it when the file conforms; -dPDFACompatibilityPolicy is the policy; the output \
     intent comes from the definition file or from -c, else it is that of the input, which \
     -sColorConversionStrategy=CMYK keeps when it converts to its profile";
const PDFX_VALUES: &str = "-dPDFX takes 0 to 4, true, false or no value";
const PDFA: &str = "PDF/A-1b, -2b or -3b: level b only; -dPDFACompatibilityPolicy chooses what happens when the file cannot conform; a PDF 2.0 file, and with =2 and =3 one of a version such as 1.9, is written as 1.7 unless -dCompatibilityLevel is given; a PDF/X claim stays when the converted file still conforms to it, else it is dropped with a warning; the output intent comes from pdfmarks before or after the PDF, in a definition file given as an input or in -c (/DOCINFO, /OBJ, /PUT); without one the PDF/A rules judge device colour";
const PDFA_VALUES: &str = "-dPDFA takes 1, 2, 3, true, false or no value (PDF/A-1b, -2b, -3b) and 0 (no PDF/A); another value is refused";
const PS: &str = "only through -c setdistillerparams, which is not supported";

const BOXES: &[&str] = &["UseCropBox", "UseTrimBox", "UseBleedBox", "UseArtBox"];
const ALPHA: &[&str] = &["TextAlphaBits", "GraphicsAlphaBits"];

/// The `pdfwrite` key table. The order matters: the first row whose name and value fit is taken;
/// a named key with no fitting row is 'value not supported' (R5).
pub const KEYS: &[Key] = &[
    //
    key(
        &["OutputFile"],
        ANY,
        Base,
        S147,
        "output file; %d: a file per page; - for stdout",
    ),
    key(&["DEVICE"], ANY, Base, S147, "device"),
    key(
        &["NODISPLAY"],
        When::Bool(true),
        Base,
        S147,
        "null device; stronger than -sDEVICE",
    ),
    key(
        &["FirstPage", "LastPage"],
        When::Integer,
        Base,
        S147,
        "pages of each input after the switch",
    ),
    key(
        &["PageList"],
        ANY,
        Base,
        S147,
        "pages of each input after the switch, items in increasing order",
    ),
    key(
        BOXES,
        When::Bool(true),
        Base,
        S147,
        "MediaBox is the box clipped to MediaBox, other boxes removed; without the box the CropBox stays; with several, the box is chosen per page as on raster devices",
    ),
    same(BOXES, When::Bool(false), "false", "Use.html", "MediaBox"),
    key(
        &["NoUserUnit"],
        When::Bool(true),
        Base,
        S147,
        "/UserUnit removed",
    ),
    same(
        &["NoUserUnit"],
        When::Bool(false),
        "false",
        "Use.html",
        "/UserUnit kept",
    ),
    key(
        &["stdout"],
        When::Name("%stderr"),
        Base,
        S147,
        "interpreter messages to stderr",
    ),
    // `-dFIXEDMEDIA=false` in gs acts as `-dFIXEDMEDIA` (measurement of edits P2, P2-E).
    key(
        &["g", "FIXEDMEDIA"],
        ANY,
        Refused,
        S147,
        "setting the page to the sheet size and clipping the content to the old MediaBox (-dFIXEDMEDIA=false too); not supported",
    ),
    key(
        &[
            "PAPERSIZE",
            "DEVICEWIDTHPOINTS",
            "DEVICEHEIGHTPOINTS",
            "DEVICEWIDTH",
            "DEVICEHEIGHT",
        ],
        ANY,
        NoAction,
        S147,
        "without -dFIXEDMEDIA the PDF page size wins",
    ),
    key(
        &["r"],
        ANY,
        NoAction,
        S147,
        "resolution of the pages flattened by -dHaveTransparency=false, by a -dCompatibilityLevel \
         below 1.4, by -dPDFX=1 and =3 or by -dPDFA=1, 720 without it; two different values are \
         refused with -dHaveTransparency=false, elsewhere a flattened page takes the larger on both \
         axes, with a switch.ignored warning; nothing else is rasterized",
    ),
    same(ALPHA, When::Int(1), "1", "measured", "no anti-aliasing"),
    key(
        ALPHA,
        When::Ints(&[2, 4]),
        Refused,
        S147,
        "a rangecheck on pdfwrite",
    ),
    key(
        &["Overprint"],
        When::Names(&["simulate", "enable", "disable"]),
        NoAction,
        S147,
        "rendering switch: not applied on pdfwrite",
    ),
    key(
        &["MaxSpots", "NumRenderingThreads"],
        When::Integer,
        NoAction,
        S147,
        "rendering switch: not applied on pdfwrite",
    ),
    key(
        &[
            "Compression",
            "TIFFDateTime",
            "PrintSpotCMYK",
            "DownScaleFactor",
            "GridFitTT",
            "AlignToPixels",
            "ColorAccuracy",
            "MaxBitmap",
            "BufferSpace",
            "BandHeight",
            "BandBufferSpace",
        ],
        ANY,
        NoAction,
        S147,
        "rendering switch: not applied on pdfwrite",
    ),
    key(
        &["MinFeatureSize"],
        ANY,
        Refused,
        "one-bit",
        "rendering switch of the error diffusion devices; not measured on pdfwrite",
    ),
    key(
        &["NOINTERPOLATE", "InterpolateControl"],
        ANY,
        Refused,
        S147,
        "removing /Interpolate from images; not supported",
    ),
    key(
        &["DOINTERPOLATE"],
        When::Bool(true),
        Refused,
        S147,
        "setting /Interpolate on images; not supported",
    ),
    same(
        &["DOINTERPOLATE"],
        When::Bool(false),
        "false",
        "measured",
        "/Interpolate kept",
    ),
    key(
        &["PDFPassword"],
        ANY,
        Ignored,
        S147,
        "encrypted input is not read",
    ),
    key(
        &["NOPAUSE", "BATCH", "NOPROMPT", "NOPAGEPROMPT", "QUIET"],
        ANY,
        NoAction,
        S147,
        "service switch",
    ),
    key(&["SAFER"], ANY, Base, S147, SAFER_HINT),
    key(&["NOSAFER", "DELAYSAFER"], ANY, Base, S147, NOSAFER_HINT),
    key(
        &[
            "FONTPATH",
            "FONTMAP",
            "NOFONTMAP",
            "NONATIVEFONTMAP",
            "CIDFSubstPath",
            "CIDFSubstFont",
        ],
        ANY,
        State::Cond(Cond::Fonts),
        S147,
        "substitute fonts: refused if a selected page has a font that is not embedded",
    ),
    key(&["PDFINFO"], ANY, Refused, S147, "use ifpdf info"),
    key(
        &["TrapX", "TrapY"],
        ANY,
        Refused,
        S147,
        "trapping is not part of the engine",
    ),
    key(
        crate::gs::switches::DEBUG_KEYS,
        ANY,
        NoAction,
        S147,
        "a debugging switch: no effect",
    ),
    key(
        &["DOPDFMARKS"],
        When::Boolean,
        NoAction,
        S147,
        "no effect on the output",
    ),
    // Colour.
    key(
        &["ColorConversionStrategy"],
        When::Name("CMYK"),
        Base,
        S152,
        CMYK,
    ),
    same(
        &["ColorConversionStrategy"],
        When::Name("LeaveColorUnchanged"),
        "LeaveColorUnchanged",
        "VectorDevices.html",
        "colour unchanged",
    ),
    key(
        &["ColorConversionStrategy"],
        When::Names(&["Gray", "RGB"]),
        Base,
        S172,
        GRAY_RGB,
    ),
    key(
        &["ColorConversionStrategy"],
        When::Names(&[
            "UseDeviceIndependentColor",
            "UseDeviceIndependentColorForImages",
            "sRGB",
        ]),
        Refused,
        "open",
        Q4,
    ),
    key(
        &["ConvertCMYKImagesToRGB"],
        When::Bool(true),
        Refused,
        "open",
        Q4,
    ),
    same(
        &["ConvertCMYKImagesToRGB"],
        When::Bool(false),
        "false",
        "VectorDevices.html",
        "CMYK images unchanged",
    ),
    // Profiles: `Base` — `plan::black` reads them; after the first input they are not applied
    // (`switch.ignored`); without `-dBlackText`/ `-dBlackVector` there is no action.
    //
    key(
        &PROFILES,
        ANY,
        Base,
        S154,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: -sDefault*Profile are the sources of \
         Device colour (a profile of another colour space is profile.space, exit 1) and \
         -sOutputICCProfile is the target profile; sources for the -dBlackText/-dBlackVector \
         thresholds, the output profile sets the page CMYK they write in; the profiles also give \
         the colour of flattened pages: -sOutputICCProfile without a strategy only when it is an \
         RGB profile, -sDefaultCMYKProfile not beside a CMYK output intent; otherwise no effect",
    ),
    key(
        &["OverrideICC"],
        ANY,
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: ICCBased colour is converted from the \
         -sDefault*Profile with the same number of components instead of its embedded profile; \
         no effect without colour conversion, with a switch.ignored warning where a page is \
         flattened; true is refused with -dBlackText or -dBlackVector",
    ),
    key(
        &["UseFastColor"],
        ANY,
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: true is refused (conversion only through \
         ICC profiles), false has no effect; no effect without colour conversion, with a \
         switch.ignored warning where a page is flattened",
    ),
    key(
        &["VectorIntent", "TextIntent", "ImageIntent"],
        ANY,
        NoAction,
        S147,
        "rendering intent of the marks of one kind in flattened pages, before -dRenderIntent; \
         refused with -sColorConversionStrategy=CMYK, Gray or RGB; no effect elsewhere",
    ),
    key(
        &["VectorBlackPt", "TextBlackPt", "ImageBlackPt"],
        ANY,
        NoAction,
        S147,
        "black point compensation of the marks of one kind in flattened pages, 0 or 1, before \
         -dBlackPtComp; refused with -sColorConversionStrategy=CMYK, Gray or RGB and with \
         -dBlackText or -dBlackVector; no effect elsewhere",
    ),
    key(
        &["VectorKPreserve", "TextKPreserve", "ImageKPreserve"],
        ANY,
        NoAction,
        S147,
        "black preservation of the marks of one kind in flattened pages that become a CMYK image, \
         0, 1 or 2 as -dKPreserve and before it; refused with -sColorConversionStrategy=CMYK, Gray \
         or RGB and with -dBlackText or -dBlackVector; no effect elsewhere",
    ),
    key(
        &["VectorICCProfile", "TextICCProfile", "ImageICCProfile"],
        ANY,
        NoAction,
        S147,
        "refused with -sColorConversionStrategy=CMYK, Gray or RGB and with -dBlackText or \
         -dBlackVector; no effect elsewhere, with a switch.ignored warning where a page is \
         flattened, which has one output profile",
    ),
    key(
        COLOUR_UNSUPPORTED,
        ANY,
        NoAction,
        S147,
        "refused with -sColorConversionStrategy=CMYK, Gray or RGB; no effect without \
         colour conversion; refused with -dBlackText or -dBlackVector",
    ),
    key(
        COLOUR_INERT,
        ANY,
        NoAction,
        S147,
        "no effect, also with -sColorConversionStrategy=CMYK, Gray or RGB; refused with -dBlackText or \
         -dBlackVector",
    ),
    key(
        &["RenderIntent"],
        When::Ints(&[0, 1, 2, 3]),
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: one rendering intent for all objects (0 \
         perceptual, 1 relative colorimetric, 2 saturation, 3 absolute colorimetric), without \
         it the intent of each object; the same for the marks of flattened pages, with and \
         without a strategy; no effect elsewhere",
    ),
    key(
        &["BlackPtComp"],
        When::Ints(&[0, 1]),
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: 0 turns off black point compensation where \
         the document does not set it, without it on; the same in flattened pages, whatever key \
         flattens them; no effect elsewhere",
    ),
    // The last value at `=CMYK` sets the lcms mode (`plan::colors`); no effect
    // elsewhere, as before.
    key(
        &["KPreserve"],
        When::Ints(&[0, 1, 2]),
        NoAction,
        S154,
        "black preservation: with -sColorConversionStrategy=CMYK the last value 1 (black-preserving K only) or 2 (black-preserving K plane) acts where ICC CMYK colour other than the output profile is converted (fills, strokes, text, images, shadings, Indexed tables, spot alternates), not on RGB, grey or Lab colour, at the rendering intents other than absolute colorimetric, so not with -dRenderIntent=3; 1 and 2 act the same way on a flattened page that becomes a CMYK image; 0, a gray or RGB image, -sColorConversionStrategy=Gray or RGB and no strategy: no effect",
    ),
    // `destination`.
    key(
        &["UsePDFX3Profile"],
        When::Bool(false),
        NoAction,
        S152,
        "with -sColorConversionStrategy=CMYK the target is the built-in output profile where \
         -sOutputICCProfile gives none: neither the output intent of a PDF/X file nor that of a \
         definition is asked; with =RGB and =Gray, and with -dBlackText or -dBlackVector, the \
         built-in profiles serve where -sDefault*Profile gives none; no effect elsewhere",
    ),
    key(
        &["UsePDFX3Profile"],
        ANY,
        State::With("ColorConversionStrategy", "CMYK"),
        S152,
        "the target of the conversion is the CMYK profile of the output intent number N, from 0, \
         of the first input (no value or true: the first; an intent without a profile: the \
         built-in one); refused with -sOutputICCProfile, with a definition that sets \
         /OutputIntents and for a profile that is not CMYK; refused without \
         -sColorConversionStrategy=CMYK, where a file that claims PDF/X is read by its own output \
         intent and with DeviceCMYK kept there is nothing to convert",
    ),
    key(
        &["UseOutputIntent"],
        ANY,
        Refused,
        "open",
        "not supported yet: DeviceCMYK through the output intent profile",
    ),
    same(
        &["ICCProfilesDir"],
        ANY,
        "profile folder",
        "Use.html",
        "the engine profiles are built in, profile paths are read from the current folder; \
         refused with -sColorConversionStrategy=CMYK, Gray or RGB and with -dBlackText or -dBlackVector",
    ),
    key(
        &["PostRenderProfile"],
        ANY,
        Refused,
        S147,
        "pdfwrite does not open with it",
    ),
    key(
        &["ProcessColorModel"],
        When::Names(&["DeviceGray", "DeviceRGB", "DeviceCMYK"]),
        NoAction,
        S147,
        "process colour model: no effect, also with -sColorConversionStrategy=CMYK, Gray or RGB, which \
         sets the target model",
    ),
    same(
        &["BlendConversionStrategy"],
        When::Name("Simple"),
        "Simple",
        "VectorDevices.html",
        "blending space conversion",
    ),
    key(
        &["BlendConversionStrategy"],
        When::Name("None"),
        NoAction,
        S147,
        "with -sColorConversionStrategy=CMYK, Gray or RGB: transparency group colour spaces are kept; \
         no effect without colour conversion",
    ),
    key(
        &["BlendConversionStrategy"],
        When::Name("Managed"),
        Refused,
        "open",
        "not supported yet: ICC-managed blending space conversion",
    ),
    same(
        &["PreserveSeparation", "PreserveDeviceN"],
        When::Bool(true),
        "true",
        "VectorDevices.html;measured",
        "spot colours kept",
    ),
    key(
        &["PreserveSeparation", "PreserveDeviceN"],
        When::Bool(false),
        Base,
        S152,
        PAIR,
    ),
    same(
        &["PreserveOverprintSettings"],
        When::Bool(true),
        "true",
        "measured",
        "overprint kept",
    ),
    key(
        &["PreserveOverprintSettings"],
        When::Bool(false),
        Base,
        S1394,
        "removes /OP and /op from every graphics state, so overprint is off; /OPM stays",
    ),
    same(
        &["TransferFunctionInfo"],
        When::Name("Preserve"),
        "/Preserve",
        "VectorDevices.html",
        "transfer functions kept",
    ),
    key(
        &["TransferFunctionInfo"],
        When::Name("Remove"),
        Base,
        S1394,
        "removes /TR and /TR2 from every graphics state; /TR of a soft mask stays",
    ),
    key(
        &["TransferFunctionInfo"],
        When::Name("Apply"),
        Refused,
        "open",
        "not supported yet: applying transfer functions",
    ),
    same(
        &["UCRandBGInfo"],
        When::Name("Preserve"),
        "/Preserve",
        "measured",
        "UCR and BG kept",
    ),
    key(
        &["UCRandBGInfo"],
        When::Name("Remove"),
        Base,
        S1394,
        "removes /BG, /BG2, /UCR and /UCR2 from every graphics state",
    ),
    key(
        &["PreserveHalftoneInfo"],
        When::Bool(true),
        NoAction,
        S147,
        "halftones kept",
    ),
    Key {
        default: Some(("false", "VectorDevices.html;measured")),
        ..key(
            &["PreserveHalftoneInfo"],
            When::Bool(false),
            Base,
            S1394,
            "removes /HT from every graphics state; without the key halftones are kept",
        )
    },
    same(
        &["OPM"],
        When::Integer,
        "1",
        "VectorDevices.html",
        "overprint mode kept",
    ),
    same(
        &["DefaultRenderingIntent"],
        When::Name("Default"),
        "/Default",
        "VectorDevices.html",
        "rendering intents kept",
    ),
    key(
        &["DefaultRenderingIntent"],
        When::Names(&[
            "Perceptual",
            "Saturation",
            "RelativeColorimetric",
            "AbsoluteColorimetric",
        ]),
        Refused,
        "open",
        Q14,
    ),
    // Black: `plan::black` → `ifpdf_transform::Plan::black`. `Base` for both `false` and the
    // thresholds: the plan reads them, after the first input — `switch.ignored`.
    key(
        &["BlackText", "BlackVector"],
        When::Bool(true),
        Base,
        S154,
        BLACK,
    ),
    Key {
        default: Some(("false", "Use.html")),
        ..key(
            &["BlackText", "BlackVector"],
            When::Bool(false),
            Base,
            S154,
            "as without the switch",
        )
    },
    Key {
        default: Some(("90", "Use.html")),
        ..key(&["BlackThresholdL"], THRESHOLD, Base, S154, THRESHOLD_HINT)
    },
    Key {
        default: Some(("3", "Use.html")),
        ..key(&["BlackThresholdC"], THRESHOLD, Base, S154, THRESHOLD_HINT)
    },
    // Images (the plan is collected in `images.rs`).
    key(
        &[
            "DownsampleColorImages",
            "DownsampleGrayImages",
            "DownsampleMonoImages",
        ],
        When::Bool(false),
        NoAction,
        S147,
        "images kept",
    ),
    key(
        &[
            "DownsampleColorImages",
            "DownsampleGrayImages",
            "DownsampleMonoImages",
        ],
        When::Bool(true),
        Base,
        S156,
        "downsampling",
    ),
    key(
        &["AutoFilterColorImages", "AutoFilterGrayImages"],
        When::Boolean,
        Base,
        S156,
        "filter choice of the downsampled (true: lossless images recompressed; false: -d*ImageFilter, /DCTEncode recompresses with loss)",
    ),
    key(
        &["EncodeColorImages", "EncodeGrayImages", "EncodeMonoImages"],
        When::Bool(false),
        Base,
        S156,
        "rewritten images without a filter",
    ),
    key(
        &[
            "EncodeColorImages",
            "EncodeGrayImages",
            "EncodeMonoImages",
            "DetectDuplicateImages",
        ],
        When::Boolean,
        NoAction,
        S147,
        "write structure: image samples kept",
    ),
    key(
        &["PassThroughJPEGImages"],
        When::Boolean,
        Base,
        S156,
        "JPEG recompression (true: with /SMask or a color key; false: all)",
    ),
    key(
        &["PassThroughJPXImages"],
        When::Bool(true),
        NoAction,
        S147,
        "images kept",
    ),
    key(
        &["PassThroughJPXImages"],
        When::Bool(false),
        Base,
        S156,
        "JPEG 2000 recompression",
    ),
    key(
        &["ColorImageDepth", "GrayImageDepth", "MonoImageDepth"],
        When::Int(-1),
        NoAction,
        S147,
        "image depth kept",
    ),
    key(
        &["ColorImageDepth", "GrayImageDepth"],
        When::Ints(&[1, 2, 4, 8]),
        Base,
        S156,
        "depth of the downsampled",
    ),
    key(
        &["ColorImageDepth", "GrayImageDepth"],
        When::Int(16),
        NoAction,
        S147,
        "image depth kept",
    ),
    key(
        &["MonoImageDepth"],
        When::Int(1),
        NoAction,
        S147,
        "image depth kept",
    ),
    key(
        &["ColorImageDepth", "GrayImageDepth", "MonoImageDepth"],
        When::Integer,
        Refused,
        S147,
        "this value is not supported",
    ),
    key(
        &[
            "ColorImageResolution",
            "GrayImageResolution",
            "MonoImageResolution",
        ],
        When::Integer,
        Base,
        S156,
        "target resolution of downsampling",
    ),
    key(
        &[
            "ColorImageResolution",
            "GrayImageResolution",
            "MonoImageResolution",
        ],
        ANY,
        Refused,
        S156,
        "rangecheck: an integer is required",
    ),
    key(
        &[
            "ColorImageDownsampleThreshold",
            "GrayImageDownsampleThreshold",
            "MonoImageDownsampleThreshold",
        ],
        ANY,
        Base,
        S156,
        "downsampling threshold",
    ),
    key(
        &["ColorImageDownsampleType", "GrayImageDownsampleType"],
        When::Names(&["Subsample", "Average", "Bicubic"]),
        Base,
        S156,
        "downsampling type",
    ),
    key(
        &["MonoImageDownsampleType"],
        When::Name("Subsample"),
        Base,
        S156,
        "downsampling type",
    ),
    key(
        &["MonoImageDownsampleType"],
        When::Names(&["Average", "Bicubic"]),
        Ignored,
        S156,
        "monochrome images are downsampled only by /Subsample",
    ),
    key(
        &["ColorImageFilter", "GrayImageFilter"],
        When::Names(&["DCTEncode", "FlateEncode"]),
        Base,
        S156,
        "filter of the rewritten with -dAutoFilter*Images=false",
    ),
    key(
        &["ColorImageFilter", "GrayImageFilter"],
        When::Name("LZWEncode"),
        Ignored,
        S156,
        "written as /FlateEncode",
    ),
    key(
        &["ColorImageFilter", "GrayImageFilter"],
        When::Names(&["RunLengthEncode", "JPXEncode"]),
        Refused,
        S147,
        "this filter is refused",
    ),
    key(
        &["MonoImageFilter"],
        When::Names(&["CCITTFaxEncode", "FlateEncode"]),
        Base,
        S156,
        "filter of the rewritten monochrome images",
    ),
    key(
        &["MonoImageFilter"],
        When::Names(&["RunLengthEncode", "LZWEncode"]),
        Ignored,
        S156,
        "written as /FlateEncode",
    ),
    key(
        &[
            "JPEGQ",
            "QFactor",
            "MaxInlineImageSize",
            "MaxShadingBitmapSize",
        ],
        ANY,
        NoAction,
        S147,
        "no effect without downsampling or recompression",
    ),
    key(
        &["PDFSETTINGS"],
        When::Names(&["default", "screen", "ebook", "printer", "prepress"]),
        Base,
        S156,
        PRESETS,
    ),
    key(
        &[
            "ColorImageDict",
            "ColorACSImageDict",
            "GrayImageDict",
            "GrayACSImageDict",
            "MonoImageDict",
            "AlwaysEmbed",
            "NeverEmbed",
            "AlwaysOutline",
            "NeverOutline",
        ],
        ANY,
        Refused,
        "base",
        PS,
    ),
    // Fonts and text.
    // Embedding fonts: `pdfwrite::plan::embed`.
    key(&["EmbedAllFonts"], When::Boolean, Base, S158, EMBED),
    key(
        &["EmbedSubstituteFonts"],
        When::Bool(true),
        Base,
        S158,
        EMBED,
    ),
    // `Base`, not `NoAction`: `plan::embed` reads `false`, so after the first input —
    // `switch.ignored`, like `true`; gs does not apply it there.
    //
    key(
        &["EmbedSubstituteFonts"],
        When::Bool(false),
        Base,
        S158,
        "substitutes not embedded; cancels -dEmbedAllFonts",
    ),
    key(
        &["SubsetFonts"],
        When::Bool(true),
        NoAction,
        S158,
        "embedded simple fonts are subsets",
    ),
    // `Base`, as `-dEmbedSubstituteFonts=false`: after the first input gs writes subsets, here
    // `switch.ignored`.
    key(
        &["SubsetFonts"],
        When::Bool(false),
        Base,
        S158,
        "whole programs of embedded simple fonts",
    ),
    key(
        &["CompressFonts", "ToUnicodeForStdEnc"],
        When::Boolean,
        NoAction,
        S147,
        "write structure: embedded fonts kept",
    ),
    key(
        &["MaxSubsetPct"],
        When::Integer,
        NoAction,
        S147,
        "write structure: embedded fonts kept",
    ),
    same(
        &["CannotEmbedFontPolicy"],
        ANY,
        "/Warning",
        "VectorDevices.html",
        "no effect",
    ),
    key(
        &["NoOutputFonts"],
        When::Bool(true),
        Base,
        "text-paths",
        "text to outlines",
    ),
    same(
        &["NoOutputFonts"],
        When::Bool(false),
        "false",
        "VectorDevices.html",
        "text kept as text",
    ),
    same(
        &["UseOCR"],
        When::Name("Never"),
        "Never",
        "VectorDevices.html",
        "no OCR",
    ),
    key(
        &["UseOCR"],
        When::Names(&["AsNeeded", "Always"]),
        Refused,
        "open",
        Q14,
    ),
    // Any of the four keys anywhere in the line turns on the `annotations` operation (R7); without
    // them — a copy (S-3). A default value is also a request for the action (S-4): without a key
    // gs stamps or removes annotations outside D and removes `/AcroForm`.
    //
    key(
        &["PreserveAnnots", "ShowAnnots", "Printed", "ShowAcroForm"],
        When::Bool(true),
        Base,
        S157,
        "annotations: kept set stays, others flattened when printable, else removed; /AcroForm removed. By the standard: /OC of an annotation kept, a popup goes with its parent, /Popup and /Parent links kept; an annotation that needs a generated appearance is refused",
    ),
    key(
        &["ShowAcroForm"],
        When::Bool(false),
        Base,
        S157,
        "as -dShowAcroForm=true: the output does not depend on it",
    ),
    key(
        &["ShowAnnots"],
        When::Bool(false),
        Base,
        S157,
        "all annotations and their appearances removed; /AcroForm removed",
    ),
    key(
        &["PreserveAnnots"],
        When::Bool(false),
        Base,
        S157,
        "no annotation stays: each is flattened when printable, else removed; /AcroForm removed",
    ),
    key(
        &["Printed"],
        When::Bool(false),
        Base,
        S157,
        "annotations outside the kept set are flattened when visible on screen (not Hidden, not NoView) rather than when printable; content layers untouched",
    ),
    // Version, transparency, standards.
    key(
        &["CompatibilityLevel"],
        When::Levels(&[1300, 1400, 1500, 1600, 1700]),
        Version,
        S188,
        "the output version is N: a higher input version is lowered (transparency flattened \
         below 1.4, to DeviceRGB without a CMYK profile or a colour strategy, optional content \
         resolved below 1.5, newer images, font programs, CMaps and UTF-8 text converted); what \
         cannot be converted is refused (version.lower)",
    ),
    key(
        &["CompatibilityLevel"],
        When::Levels(&[2000]),
        Version,
        S188,
        "PDF 2.0 header, nothing else; refused when a graphics state has transfer functions",
    ),
    key(
        &["CompatibilityLevel"],
        When::Range(1000, 1299),
        Refused,
        S188,
        "the lowest level is 1.3",
    ),
    key(
        &["CompatibilityLevel"],
        When::Range(1701, 1999),
        Refused,
        "open",
        "writing PDF 2.0 with transfer functions applied; not supported yet",
    ),
    same(
        &["HaveTransparency"],
        When::Bool(true),
        "true",
        "VectorDevices.html",
        "transparency kept",
    ),
    key(
        &["HaveTransparency"],
        When::Bool(false),
        Base,
        S1394,
        "a transparent page becomes one image at -r, 720 without it, with its printed annotations \
         and their links drawn in; opaque pages stay as they are; the colour is that of \
         -sColorConversionStrategy, else the CMYK profile of the output intent, else DeviceRGB; \
         the image keys act on the image; a -dCompatibilityLevel below 1.4 does the same; with \
         -dPDFX=1, =3 and -dPDFA=1 no effect, they flatten themselves",
    ),
    key(
        &["HaveTrueTypes", "PatternImagemask", "MaxClipPathSize"],
        ANY,
        NoAction,
        S147,
        "acts only below PDF 1.3, which the engine does not write",
    ),
    key(&["PDFX"], When::Boolean, Base, S188, PDFX),
    key(&["PDFX"], When::IntIn(1, 4), Base, S188, PDFX),
    key(&["PDFX"], When::IntIn(0, 0), NoAction, S188, "no PDF/X"),
    key(&["PDFX"], ANY, Refused, S188, PDFX_VALUES),
    key(
        &["PDFXTrimBoxToMediaBoxOffset", "PDFXBleedBoxToTrimBoxOffset"],
        ANY,
        Refused,
        S188,
        "these offsets come only from PostScript setdistillerparams, which the engine does not run",
    ),
    key(
        &["PDFXSetBleedBoxToMediaBox"],
        When::Boolean,
        NoAction,
        S188,
        "no effect without the box offsets",
    ),
    key(
        &["PDFXSetBleedBoxToMediaBox"],
        ANY,
        Refused,
        S188,
        "-dPDFXSetBleedBoxToMediaBox takes true or false",
    ),
    key(&["PDFA"], When::IntIn(1, 3), Base, S186, PDFA),
    key(
        &["PDFA"],
        When::Boolean,
        Base,
        S186,
        "true, false and no value: PDF/A-1b",
    ),
    key(
        &["PDFA"],
        When::IntIn(0, 0),
        NoAction,
        S186,
        "no PDF/A; the pdfmarks of a definition file or of -c still apply",
    ),
    key(&["PDFA"], ANY, Refused, S186, PDFA_VALUES),
    key(
        &["PDFACompatibilityPolicy"],
        When::Integer,
        Base,
        S186,
        "with -dPDFA or -dPDFX: 0 (default) writes the file without the claim when it cannot conform, 1 removes what breaks the claim, 2 refuses (exit 1, no file); other integers act as 0 with a pdfa.policy warning; no effect without -dPDFA or -dPDFX",
    ),
    key(
        &["PDFSTOPONERROR"],
        ANY,
        Base,
        "repair;content-check",
        "any value: inputs after it are repaired only by the repair kinds this switch keeps, and refused where a written page holds damage this switch stops on (exit 1, nothing is written)",
    ),
    key(
        &["PDFSTOPONWARNING"],
        ANY,
        Ignored,
        S147,
        "service switch: not applied",
    ),
    // Write structure and metadata.
    key(
        &[
            "CompressPages",
            "CompressStreams",
            "UseFlateCompression",
            "LZWEncodePages",
            "ASCII85EncodePages",
            "UseBrotli",
            "StreamEffort",
        ],
        ANY,
        NoAction,
        S147,
        "write structure",
    ),
    key(
        &["WriteXRefStm", "WriteObjStms"],
        When::Bool(true),
        NoAction,
        S147,
        "layout as in the input",
    ),
    key(
        &["WriteXRefStm", "WriteObjStms"],
        When::Bool(false),
        Classic,
        S147,
        "classic xref table, no object streams",
    ),
    key(
        &["AutoRotatePages"],
        When::Name("None"),
        NoAction,
        S147,
        "/Rotate kept",
    ),
    key(
        &["AutoRotatePages"],
        When::Names(&["PageByPage", "All"]),
        Base,
        S1394,
        "sets /Rotate of the pages so that most of the text of each page (/PageByPage) or of all \
         pages together (/All) reads upright; a page without text keeps its /Rotate, under /All it \
         turns with the others",
    ),
    key(
        &["PDFFitPage", "FitPage", "NupControl"],
        ANY,
        Refused,
        "open",
        FIT,
    ),
    same(
        &["ModifiesPageSize", "ModifiesPageOrder"],
        When::Bool(false),
        "false",
        "VectorDevices.html",
        "boxes and outlines kept",
    ),
    key(
        &["ModifiesPageSize", "ModifiesPageOrder"],
        When::Bool(true),
        Refused,
        "open",
        Q14,
    ),
    same(
        &["FastWebView"],
        When::Bool(false),
        "false",
        "VectorDevices.html",
        "not linearized",
    ),
    key(
        &["FastWebView"],
        When::Bool(true),
        Linear,
        "VectorDevices.html",
        "linearized, classic xref tables",
    ),
    key(
        &[
            "OmitInfoDate",
            "OmitID",
            "OmitXMP",
            "DocumentUUID",
            "InstanceUUID",
            "DocumentTimeSeq",
        ],
        ANY,
        NoAction,
        S147,
        "no date or /ID comes from the clock or at random; the dates of the input stay, but for a PDF/X claim, -dPDFX=4 and -dPDFA=1 (see Differences)",
    ),
    key(
        &[
            "OwnerPassword",
            "UserPassword",
            "Permissions",
            "EncryptionR",
            "KeyLength",
        ],
        ANY,
        Refused,
        "open",
        Q14,
    ),
    same(
        &["PreserveMarkedContent", "WantsOptionalContent"],
        When::Bool(true),
        "true",
        "VectorDevices.html",
        "marked content and layers kept",
    ),
    key(
        &["PreserveMarkedContent", "WantsOptionalContent"],
        When::Bool(false),
        Refused,
        "open",
        Q14,
    ),
    key(
        &["NO_PDFMARK_OUTLINES", "NOTRANSPARENCY"],
        ANY,
        Refused,
        "open",
        Q14,
    ),
    key(
        &["FILTERIMAGE", "FILTERTEXT", "FILTERVECTOR"],
        ANY,
        Refused,
        "open",
        Q13,
    ),
    key(
        &[
            "AntiAliasColorImages",
            "AntiAliasGrayImages",
            "AntiAliasMonoImages",
            "AutoPositionEPSFiles",
            "Binding",
            "CalGrayProfile",
            "CalRGBProfile",
            "CalCMYKProfile",
            "sRGBProfile",
            "ConvertImagesToIndexed",
            "CreateJobTicket",
            "DetectBlends",
            "DoThumbnails",
            "EmitDSCWarnings",
            "StartPage",
            "EndPage",
            "ImageMemory",
            "Optimize",
            "PreserveCopyPage",
            "PreserveEPSInfo",
            "PreserveOPIComments",
            "UsePrologue",
            "LockDistillerParams",
            "CoreDistVersion",
            "OffOptimizations",
        ],
        ANY,
        NoAction,
        S147,
        "no effect (VectorDevices.html)",
    ),
    key(
        &[
            "ParseDSCComments",
            "ParseDSCCommentsForDocInfo",
            "DSCEncoding",
            "UNROLLFORMS",
            "DoNumCopies",
        ],
        ANY,
        NoAction,
        S147,
        "PostScript input only",
    ),
    key(
        &[
            "ProduceDSC",
            "CompressEntireFile",
            "RotatePages",
            "FitPages",
            "CenterPages",
            "SetPageSize",
            "PSDocOptions",
            "PSPageOptions",
            "TextFormat",
            "CompressMode",
        ],
        ANY,
        NoAction,
        S147,
        "switch of another device",
    ),
    key(&["WhiteIsOpaque"], ANY, Ignored, S147, "acts on bbox alone"),
    //
    key(
        &["NOCACHE"],
        ANY,
        NoAction,
        "fonts",
        "no effect on the written pages",
    ),
];

/// The result of the key row search ([`find`]).
#[derive(Clone, Copy, Debug)]
pub enum Found {
    /// The first row whose name and value fit.
    Row(&'static Key),
    /// The key is named in the table, but the value fits no row.
    Value,
    /// The key is not in the table.
    Absent,
}

/// A key row in [`KEYS`].
pub fn find(switch: &Switch) -> Found {
    let mut named = false;
    for key in KEYS
        .iter()
        .filter(|k| k.names.contains(&switch.name.as_str()))
    {
        named = true;
        if key.when.matches(&switch.value) {
            return Found::Row(key);
        }
    }
    if named { Found::Value } else { Found::Absent }
}

/// The class of a key on `pdfwrite`; `None` — the key is not in the table (the class is decided by
/// R5: a help key —
/// 'not classified', the others — 'not applied').
pub fn classify(switch: &Switch) -> Option<Decision> {
    match find(switch) {
        Found::Value => Some(Decision {
            class: Class::Refused,
            cond: None,
            with: None,
            hint: "this value is not supported",
        }),
        Found::Absent => None,
        Found::Row(key) => Some(Decision {
            class: key.state.class(),
            cond: match key.state {
                State::Cond(cond) => Some(cond),
                _ => None,
            },
            with: match key.state {
                State::With(name, value) => Some((name, value)),
                _ => None,
            },
            hint: key.hint,
        }),
    }
}

/// The state of the key, if the row exists.
pub fn state(switch: &Switch) -> Option<State> {
    match find(switch) {
        Found::Row(key) => Some(key.state),
        Found::Value | Found::Absent => None,
    }
}

/// The version of `-dCompatibilityLevel` (the `Version` row): N in thousandths → `(major, minor)`.
pub fn level(value: &Value) -> Option<(u8, u8)> {
    let milli = When::milli(value)?;
    let major = u8::try_from(milli / 1000).ok()?;
    let minor = u8::try_from((milli % 1000) / 100).ok()?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gs::parse::{Item, parse};

    fn switch(raw: &str) -> Switch {
        let args = vec![raw.to_owned()];
        parse(&args, &mut |_| Err(String::new()))
            .expect("switch")
            .into_iter()
            .find_map(|item| match item {
                Item::Switch(s) => Some(s),
                _ => None,
            })
            .expect("a switch")
    }

    /// E4: `-dPDFX` forms of D1 → a base row or off; `=5`, `=-1` and the offset keys refused;
    /// `-dPDFXSetBleedBoxToMediaBox=false` no action; the levels: 1.3 → `Version` (lowering),
    /// 1.2 refused, 2.0 → `Version` (raise). Catches bare `-dPDFX` or `=false` taken as off.
    #[test]
    fn pdfx_and_level_rows() {
        for raw in [
            "-dPDFX",
            "-dPDFX=true",
            "-dPDFX=false",
            "-dPDFX=1",
            "-dPDFX=3",
            "-dPDFX=4",
        ] {
            assert_eq!(state(&switch(raw)), Some(State::Base), "{raw}");
        }
        assert_eq!(state(&switch("-dPDFX=0")), Some(State::NoAction));
        for raw in [
            "-dPDFX=5",
            "-dPDFX=-1",
            "-dPDFXTrimBoxToMediaBoxOffset=1",
            "-dPDFXBleedBoxToTrimBoxOffset=1",
            "-dCompatibilityLevel=1.2",
        ] {
            assert_eq!(state(&switch(raw)), Some(State::Refused), "{raw}");
        }
        assert_eq!(
            state(&switch("-dPDFXSetBleedBoxToMediaBox=false")),
            Some(State::NoAction)
        );
        for raw in ["-dCompatibilityLevel=1.3", "-dCompatibilityLevel=2.0"] {
            assert_eq!(state(&switch(raw)), Some(State::Version), "{raw}");
        }
    }
}
