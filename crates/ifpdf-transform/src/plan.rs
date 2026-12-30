//! What was asked: `Plan` and `ColorTarget` — all the fields at once, behaviour is added by the
//! parts. No behavioural defaults (decision 2026-12-02): fields that call for a prepress operator's
//! judgement are `Option` with no default.
use std::sync::Arc;

pub use ifpdf_color::Intent;

/// Plan of the document transformations. An empty plan means `run` changes nothing.
#[non_exhaustive]
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// Device settings removed from every graphics state: the first step. The annotations, the
    /// black paint, the inks, the colours and the flattening see a document in which the entries
    /// never were, so the outcome is that of two calls of `run`; a refusal of a later step takes
    /// the removal back too.
    pub settings: Settings,
    /// Conversion of colour to the CMYK of the output condition.
    pub colors: Option<ColorTarget>,
    /// Black text and vector: a `run` step before the conversion (T12). Black and white are
    /// written as DeviceGray at every target; at RGB as DeviceRGB and at CMYK as DeviceCMYK
    /// under a `/DefaultGray` in scope, at CMYK also for overprint.
    pub black: Option<crate::black::BlackPaint>,
    /// Annotations: keep, flatten or remove by subtype. Prepared on the source document. Written
    /// before the other steps are prepared where those must see it: with `flatten`, and with
    /// `colors`, `black` or `inks` when a drawing of the engine's own is written (an annotation
    /// without `/AP`, the border of a `Link`); else last in the transaction of the other steps.
    /// This step does not count against the [`crate::Limits`]: the operation has the document
    /// limits.
    ///
    pub annotations: Option<ifpdf_content::edit::annots::Annotations>,
    /// Flattening of transparency, the last step: with `colors`, `black` or `inks` they are
    /// written over all pages first, then the converted document is flattened, so a raster holds
    /// numbers of the destination and its page has the colours it has as vector. The outcome is
    /// that of `run` without this field and then [`ifpdf_flatten::flatten`]; a refusal of either
    /// leaves the document as it was. What follows from the order:
    ///
    /// - A construct the colour conversion refuses refuses the run on a page the raster would
    ///   replace too.
    /// - `blend: None` with a group space other than the destination is
    ///   `transform.group_space` on a transparent page too: the choice decides the raster. Under
    ///   [`Blend::Keep`] the raster is composed in the kept group from destination numbers.
    /// - [`crate::Report`] counts the conversion of pages the raster then replaced.
    ///
    /// To make the raster from the source colours, call [`ifpdf_flatten::flatten`] first, then
    /// `run`. With one of those three fields, or with `settings` that remove an entry, `run` uses
    /// [`all_or_nothing`](ifpdf_model::Document::all_or_nothing), so inside a caller's own it
    /// gives `Unsupported`.
    ///
    /// Refused (`transform.destination`): a target other than the model of `colors`, and profiles
    /// other than theirs. The profile of the target's space is `destination`, the two others are
    /// those of `sources`, so a page converted before the raster is not converted again. The
    /// command-line key is `-dHaveTransparency=false`. There are no defaults (decision 2026-12-02).
    pub flatten: Option<ifpdf_flatten::Flatten>,
    /// Spot colourants to process: the mechanism of `ifpdf-inks` one step before the colour conversion
    /// (T1); name patterns are case-sensitive (the default of the `ifpdf-inks` ticket). Inside
    /// soft-mask groups a replaced definition is rewritten as on the page when its alternate is on the
    /// target, and one whose alternate is off the target is composed only where the nearest effective
    /// group space of the paint is the target's own, else the document is refused `transform.not_ready`
    /// 'replaced ink with an alternate off the target inside a kept non-target frame' (ruling of
    /// 2026-12-07).
    ///
    ///
    pub inks: Option<ifpdf_inks::Convert>,
    /// Which definitions `inks` converts; `Default`: both kinds, any alternate.
    ///
    pub inks_scope: InksScope,
    /// Objects colour conversion cannot convert are left as written, each named in a
    /// `Report` warning with its refusal's code, `<kind>; left as written: <units>`. Off (the
    /// default): such an object fails the run, as before. The unit kept is what keeps the
    /// object's meaning: a place in a content stream keeps the stream (a page: all its
    /// `/Contents` parts), an image, shading, function or table keeps that object, a resource
    /// entry every stream that looks it up; all a unit reaches keeps its bytes. Refusals that
    /// name no object (the plan, profiles, limits, encoders) stay refusals, and a unit kept
    /// while `inks`, `black` or `flatten` is planned refuses the run (`transform.not_ready`):
    /// those steps do not know the kept set.
    pub keep_unconverted: bool,
}

/// Kinds of device settings to remove from the graphics state parameter dictionaries (ISO 32000-2,
/// 8.4.5, Table 57), `/Default` values too; `Default`: none. The states, their other entries and
/// the `gs` operators stay. `/TR` of a `/SMask` dictionary stays as well: it is the function of the
/// mask (11.6.5.1, Table 142), no device setting.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// `/OP`, `/op`; `/OPM` stays, it has no effect without them.
    pub overprint: bool,
    /// `/BG`, `/BG2`, `/UCR`, `/UCR2`.
    pub black_generation: bool,
    /// `/TR`, `/TR2`. A `/TransferFunction` inside a halftone (10.6.5) is a part of the halftone.
    pub transfer: bool,
    /// `/HT`.
    pub halftone: bool,
}

/// Definitions the inks step converts: a rejected definition is left untouched by the
/// inks step, and the colors step treats it as without `inks`. NChannel counts as
/// DeviceN.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InksScope {
    /// Separation definitions.
    pub separation: bool,
    /// DeviceN and NChannel definitions.
    pub device_n: bool,
    /// Only definitions whose alternate is the target's own Device space: DeviceCMYK at
    /// the CMYK target and without `colors`, DeviceGray at gray, DeviceRGB at RGB (gs
    /// converts these and keeps the other spots).
    pub cmyk_alternate_only: bool,
}

impl Default for InksScope {
    fn default() -> InksScope {
        InksScope {
            separation: true,
            device_n: true,
            cmyk_alternate_only: false,
        }
    }
}

/// Target model: the CMYK of the output condition, or the gray or RGB of profile P.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Model {
    #[default]
    Cmyk,
    Gray,
    Rgb,
}

impl Model {
    /// The number of components of the model's Device space.
    pub(crate) fn components(self) -> usize {
        match self {
            Model::Cmyk => 4,
            Model::Gray => 1,
            Model::Rgb => 3,
        }
    }

    /// The name of the model's Device space.
    pub(crate) fn device(self) -> &'static [u8] {
        match self {
            Model::Cmyk => b"DeviceCMYK",
            Model::Gray => b"DeviceGray",
            Model::Rgb => b"DeviceRGB",
        }
    }

    /// A `/Default*` entry of the same model as the target.
    pub(crate) fn default_name(self) -> &'static [u8] {
        match self {
            Model::Cmyk => b"DefaultCMYK",
            Model::Gray => b"DefaultGray",
            Model::Rgb => b"DefaultRGB",
        }
    }

    /// The operator that sets a colour of the model: fill or stroke.
    pub(crate) fn set_op(self, fill: bool) -> &'static str {
        match (self, fill) {
            (Model::Cmyk, true) => "k",
            (Model::Cmyk, false) => "K",
            (Model::Gray, true) => "g",
            (Model::Gray, false) => "G",
            (Model::Rgb, true) => "rg",
            (Model::Rgb, false) => "RG",
        }
    }
}

/// Device colour profiles without `/Default*` and with `override_embedded` (§8.6.5.6).
#[derive(Clone, Debug)]
pub struct Sources {
    pub gray: Arc<[u8]>,
    pub rgb: Arc<[u8]>,
    pub cmyk: Arc<[u8]>,
}

impl Sources {
    pub fn new(gray: Arc<[u8]>, rgb: Arc<[u8]>, cmyk: Arc<[u8]>) -> Sources {
        Sources { gray, rgb, cmyk }
    }
}

/// `/CS` of groups with a space ≠ the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Keep,
    Replace,
}

/// Overprint after conversion (T5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overprint {
    /// What is visible is kept, by ISO 32000-2, 8.6.7: under overprint mode 1 a zero of a
    /// converted colour marks its plate, as it does in the source, so a colour with a zero is
    /// written in DeviceN of the four process inks. An ICCBased whose own profile is P is written
    /// in DeviceCMYK: the zero rule holds for it in the source too (8.6.5.7). What cannot be
    /// written so is refused, `transform.not_ready`.
    #[default]
    Visible,
    /// As gs does: DeviceCMYK, whose zeros leave what lies beneath; the warning
    /// `transform.opm_zero`.
    Gs,
}

/// Output intent of the document (T10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputIntentRule {
    Drop,
}

/// Writing of the converted images (P2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageEncode {
    Flate,
}

/// Conversion of document colour to model `model` of profile `destination` (P).
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct ColorTarget {
    pub model: Model,
    /// Bytes of profile P: for `Cmyk`, CMYK, class `prtr` (ICC.1:2022 §7.2.5, §7.2.6); for `Gray`
    /// and `Rgb`, the data space of the model, a class that is not `link`, `abst`, `nmcl`, and a
    /// link
    /// `sources` of the model → P can be built.
    pub destination: Arc<[u8]>,
    pub sources: Sources,
    /// Profile `sources` of the same N instead of the embedded one in ICCBased.
    pub override_embedded: bool,
    /// `None` is the intent of the object (T7); `Some` is one for all.
    pub intent: Option<Intent>,
    /// BPC where the document does not set it (T7).
    pub bpc: bool,
    pub blend: Option<Blend>,
    pub overprint: Overprint,
    pub output_intent: Option<OutputIntentRule>,
    pub image_encode: Option<ImageEncode>,
    /// Confirmation that the guard removes PDF/X and PDF/A claims: `true` means the caller began
    /// `ifpdf_conform::Guard::begin` before [`run`](fn@crate::run) with the sets
    /// `ifpdf_pdfx::SET`, `ifpdf_pdfa::SET` and `ifpdf_conform::Limits::default()` (the same
    /// limits as the identification of claims in `run`) and writes through `Guard::save` with
    /// `OnBreak::Drop`. It takes effect in two places, both only when there is a claim:
    ///
    ///
    /// - `output_intent: Some(Drop)`, which removes the intent: `false` gives the refusal
    ///   `transform.claim`; `true` gives the warning `transform.claim` if the guard removes every
    ///   claim, otherwise `transform.not_ready`.
    /// - A Separation or DeviceN space painted under several rendering intents, each `cs` or `CS`
    ///   under one, whatever `output_intent` is. It needs a colour space `/CV<n>` for each result,
    ///   a DeviceN with the `/Colorants` entries of that result, and the parts want the Separation
    ///   arrays of one name alike (PDF/X-4, ISO 15930-7, 6.4.3.4): `false`, also with claims that
    ///   cannot be identified, gives the refusal `transform.context`; `true` converts, and the guard
    ///   judges the result. Other uses of a space under several intents with different results (one
    ///   `cs`, images, shadings, nested spaces) are refused with either value.
    pub claims_guarded: bool,
    /// Keep black and gray: passed to the colour conversion as in the render
    /// (`ifpdf_color::Options::keep_black`). The own modes (`cmyk: Pure | KOnly`, `gray:
    /// Pure`, `rgb: Pure`) correct only operands of colour operators; `cmyk: LcmsKOnly |
    /// LcmsKPlane` act through the links of every converted kind. Gray and RGB targets: those
    /// modes do nothing, as in the render.
    ///
    /// `gray: KOnly` replaces, at every model, an ICCBased N = 1 space (with `/Range` [0 1] or none, a
    /// grey profile that loads) and a CalGray space (points accepted at `OFF`), wherever the render
    /// reads them as DeviceGray (`ifpdf_color::Converter::gray_replaced`): outside soft masks they are
    /// written `/DeviceGray` with the same numbers (DeviceGray on CMYK is K = 1 − g, ISO 32000-2
    /// §10.4.2.3); data, functions, tables and operands stay byte for byte, no image is re-encoded,
    /// overprint does not change (§8.6.7). A replaced `/DefaultGray` is removed (seen by a mask:
    /// `transform.context`); a group kept by [`Blend::Keep`] with a replaced ICCBased `/CS` gets `/CS
    /// /DeviceGray`. What is not replaced goes as at `OFF`. With the inks step a spot whose alternate
    /// is a replaced grey converts as one over DeviceGray; at the RGB target it is refused
    /// (`transform.not_ready`, 'inks alternate not on destination'), since the step would write
    /// DeviceRGB there.
    ///
    ///
    /// Groups whose space is not the destination. The nearest effective group of a place
    /// decides: the page group on a page the render composes, or an isolated form group
    /// with `/CS`. When that group is kept by [`Blend::Keep`] and its space is not CMYK,
    /// the operands are written as at `OFF`, as the render in the mode converts them (the
    /// modes act on a CMYK destination only); inside a CMYK group nested in it the modes
    /// act again. Under `cmyk: LcmsKOnly | LcmsKPlane` a CMYK operand in such a group, and
    /// a painted Indexed or spot space over a translated CMYK base or alternate, is refused
    /// (`transform.not_ready`: "keep_black inside a kept non-CMYK group"); one operator
    /// painted both inside and outside such a group with different results is refused
    /// (`transform.context`).
    ///
    ///
    /// The render composes a page, and only then builds any group space, when the page
    /// resources hold a transparency sign, used or not (an `ExtGState` with `/BM`, `/SMask`,
    /// `/CA` or `/ca`, a form with `/Group`, an image with a soft mask; the page group is
    /// not a sign), or when the content sets a blend mode other than Normal. On a page it
    /// does not compose the page group is not honoured, and the modes act as on a page
    /// with no group. The transform takes this as the render does with printed annotations
    /// on (the default of the render and of the engine CLI): a sign in the resources of an
    /// annotation appearance counts.
    ///
    /// Two recorded differences from the render of the source in the mode: under
    /// [`Blend::Replace`] a group that is not CMYK becomes CMYK and its operands are
    /// corrected as the mode means, while the render converts them into the source group
    /// uncorrected.
    pub keep_black: ifpdf_color::KeepBlack,
}

impl ColorTarget {
    /// Values by the standard: the intent of the object, BPC off (decision 2026-12-03),
    /// what is visible under overprint is kept, no replacement of embedded profiles; the
    /// judgement fields (`blend`, `output_intent`, `image_encode`) are `None`; claims are not
    /// entrusted to the guard (`claims_guarded: false`: a refusal, not a behavioural default);
    /// keep-black off (`KeepBlack::OFF`: keeping black is an explicit choice, never a default).
    pub fn new(destination: Arc<[u8]>, sources: Sources) -> ColorTarget {
        ColorTarget {
            model: Model::Cmyk,
            destination,
            sources,
            override_embedded: false,
            intent: None,
            bpc: false,
            blend: None,
            overprint: Overprint::Visible,
            output_intent: None,
            image_encode: None,
            claims_guarded: false,
            keep_black: ifpdf_color::KeepBlack::OFF,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Plan;

    /// Part stop: a new `Plan` field breaks the build — its combination with flatten is brought
    /// in by a separate pass, then the sample is fixed. The test is in the crate: outside it a
    /// destructuring of a `#[non_exhaustive]` struct without `..` does not build (E0638).
    ///
    #[test]
    fn plan_fields() {
        let Plan {
            // A step before all others, also before flatten.
            settings: _,
            colors: _,
            black: _,
            annotations: _,
            flatten: _,
            inks: _,
            // A filter of `inks`, a step before flatten.
            inks_scope: _,
            // With flatten a unit left as written refuses the run (class N).
            keep_unconverted: _,
        } = Plan::default();
    }
}
