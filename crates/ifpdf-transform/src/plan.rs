//! What was asked (`design.md`, 'API'): `Plan` and `ColorTarget` — all the fields at once,
//! behaviour is added by the parts. No behavioural defaults (decision 2026-12-02): fields that call
//! for a prepress operator's judgement are `Option` with no default.
use std::sync::Arc;

pub use ifpdf_color::Intent;

/// Plan of the document transformations. An empty plan means `run` changes nothing.
#[non_exhaustive]
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// Conversion of colour to the CMYK of the output condition (P1a).
    pub colors: Option<ColorTarget>,
    /// Black text and vector (S1-54, Ch2): a `run` step before the conversion (T12).
    pub black: Option<crate::black::BlackPaint>,
    /// Annotations: keep, flatten or remove by subtype (S1-57 P3, R1). Prepared on the source
    /// document. Written before the other steps are prepared where those must see it (S1-308 P2,
    /// D5): with `flatten`, and with `colors`, `black` or `inks` when a drawing of the engine's
    /// own is written (an annotation without `/AP`, the border of a `Link`); else last in the
    /// transaction of the other steps.
    /// This step does not count against the [`crate::Limits`]: the operation has the document
    /// limits.
    pub annotations: Option<ifpdf_content::edit::annots::Annotations>,
    /// Flattening of transparency (S1-59 P3). The order of the `run` steps (T1 of S1-52):
    /// `BlackPaint` →
    /// flattening → spot colourants → colour; all are prepared on the document with the
    /// annotations already written (S1-308 P2, D5) and written in one transaction: resources and output intent, colour streams, then the rasters and the key edits
    /// of
    /// flattening. Combinations with other steps give `transform.not_ready` or
    /// `transform.destination` (brief S1-59 P3, R4). The gs mode `-dHaveTransparency=false` is in
    /// `docs/tasks/S1-59/design.md`, T17. There are no defaults (decision 2026-12-02).
    pub flatten: Option<ifpdf_flatten::Flatten>,
    /// Spot colourants to process (S1-52 P1g): the S1-43 mechanism one step before the colour
    /// conversion (T1); name
    /// patterns are case-sensitive (the default of the S1-43 ticket).
    /// Inside soft-mask groups a replaced definition is rewritten
    /// as on the page when its alternate is on the target, and one whose alternate is off
    /// the target is composed only where the nearest effective group space of the paint
    /// is the target's own, else the document is refused `transform.not_ready` 'replaced
    /// ink with an alternate off the target inside a kept non-target frame' (ruling of
    /// 2026-12-07).
    pub inks: Option<ifpdf_inks::Convert>,
    /// Which definitions `inks` converts (S1-52 decision 6); `Default`: both kinds, any
    /// alternate.
    pub inks_scope: InksScope,
    /// Objects colour conversion cannot convert are left as written, each named in a
    /// `Report` warning with its refusal's code, `<kind>; left as written: <units>` (S1-263
    /// P6-1, P6-4). Off (the default): such an object fails the run, as before. The unit kept
    /// is what keeps the object's meaning (P6-2): a place in a content stream keeps the stream
    /// (a page: all its `/Contents` parts), an image, shading, function or table keeps that
    /// object, a resource entry every stream that looks it up; all a unit reaches keeps its
    /// bytes. Refusals that name no object (the plan, profiles, limits, encoders) stay
    /// refusals, and a unit kept while `inks`, `black` or `flatten` is planned refuses the run
    /// (`transform.not_ready`): those steps do not know the kept set.
    pub keep_unconverted: bool,
}

/// Definitions the inks step converts (S1-52 decision 6): a rejected definition is left
/// untouched by the inks step, and the colors step treats it as without `inks`. NChannel
/// counts as DeviceN.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InksScope {
    /// Separation definitions.
    pub separation: bool,
    /// DeviceN and NChannel definitions.
    pub device_n: bool,
    /// Only definitions whose alternate is the target's own Device space: DeviceCMYK at
    /// the CMYK target and without `colors`, DeviceGray at gray, DeviceRGB at RGB (S1-52
    /// ruling 5b: gs converts these and keeps the other spots).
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

/// Target model (S1-72 P1): the CMYK of the output condition, or the gray or RGB of profile P.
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

/// `/CS` of groups with a space ≠ the target (T6, P1v).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Keep,
    Replace,
}

/// Overprint after conversion (T5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overprint {
    /// What is visible is kept (by the standard).
    #[default]
    Visible,
    /// As gs does: DeviceCMYK, the warning `transform.opm_zero`.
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
    /// `sources` of the model → P can be built (S1-72 R1).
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
    /// Confirmation that the guard removes PDF/X and PDF/A claims (S1-72 P3, design R10): `true`
    /// means
    /// the caller began `ifpdf_conform::Guard::begin` before [`run`](fn@crate::run) with the sets
    /// `ifpdf_pdfx::SET`, `ifpdf_pdfa::SET` and `ifpdf_conform::Limits::default()` (the same
    /// limits as the identification of claims in `run`) and writes through `Guard::save` with
    /// `OnBreak::Drop`. It takes effect only with `output_intent: Some(Drop)`, which removes the
    /// intent: `false` gives the refusal `transform.claim` when there is a claim; `true` gives the
    /// warning
    /// `transform.claim` if the guard removes every claim, otherwise `transform.not_ready`.
    pub claims_guarded: bool,
    /// Keep black and gray (S1-54 Ch3a, `docs/tasks/S1-54/design.md`, 'Ch3'): passed to the
    /// colour conversion as in the render (`ifpdf_color::Options::keep_black`). The own modes
    /// (`cmyk: Pure | KOnly`, `gray: Pure`, `rgb: Pure`) correct only operands of colour
    /// operators; `cmyk: LcmsKOnly | LcmsKPlane` act through the links of every converted
    /// kind. Gray and RGB targets: those modes do nothing, as in the render.
    ///
    /// `gray: KOnly` (brief S1-54-Ch3b) replaces, at every model, an ICCBased N = 1 space
    /// (with `/Range` [0 1] or none, a grey profile that loads) and a CalGray space (points
    /// accepted at `OFF`), wherever the render reads them as DeviceGray
    /// (`ifpdf_color::Converter::gray_replaced`): outside soft masks they are written
    /// `/DeviceGray` with the same numbers (DeviceGray on CMYK is K = 1 − g, ISO 32000-2
    /// §10.4.2.3); data, functions, tables and operands stay byte for byte, no image is
    /// re-encoded, overprint does not change (§8.6.7). A replaced `/DefaultGray` is removed
    /// (seen by a mask: `transform.context`); a group kept by [`Blend::Keep`] with a replaced
    /// ICCBased `/CS` gets `/CS /DeviceGray`. What is not replaced goes as at `OFF`. With the inks step or
    /// the black paint `gray: KOnly` is refused (`transform.not_ready`). With flattened pages
    /// ([`Plan::flatten`]) a mode is refused (`transform.not_ready`): their raster is built
    /// at `OFF`.
    ///
    /// Groups whose space is not the destination (`docs/tasks/S1-54/review.md`, rulings on
    /// diff review D2 of Ch3a and on its delta). The nearest effective group of a place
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

    /// Part stop (brief S1-59 P3, 'Seam', item 3): a new `Plan` field breaks the build — its
    /// combination with flatten (as R4 (5) for `Plan::annotations` of S1-57) is brought in by a
    /// separate pass, then the sample is fixed. The test is in the crate: outside it a
    /// destructuring of a `#[non_exhaustive]` struct without `..` does not build (E0638).
    #[test]
    fn plan_fields() {
        let Plan {
            colors: _,
            black: _,
            annotations: _,
            flatten: _,
            inks: _,
            // S1-52 decision 6: a filter of `inks`; with flatten it adds no combination.
            inks_scope: _,
            // S1-263 P6-3: with flatten a unit left as written refuses the run (class N).
            keep_unconverted: _,
        } = Plan::default();
    }
}
