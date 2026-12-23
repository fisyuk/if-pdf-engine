//! 'Keep black' in colour conversion.
//!
//! `cmyk: LcmsKOnly | LcmsKPlane` — the CMYK → CMYK link from the colour of an object to the target
//! is built in the lcms mode K only or K plane (codes 10–15, `ifpdf_icc::BlackPreservation`): this
//! is the gs mode `-dKPreserve=1|2`. The standard does not define K modes; the option is off by
//! default: keeping black is an explicit choice, never a default.
//!
//! Where it acts: the default links and ICCBased links to the output ([`crate::Profiles`], the file
//! link), the links of an object to the group space. Where it does not act: a group buffer →
//! parent, soft masks (the service `Link` and leaf links with `Target::in_mask()`), a source or
//! destination that is not CMYK (the link is built as an ordinary one).
//!
//! Own modes (Ch1b): `cmyk: Pure | KOnly`, `gray: Pure`, `rgb: Pure` correct only the paint colour
//! of the top leaf on a link with a CMYK destination ([`fix`]); their links and cache indices are
//! those of `Off` ([`KeepCmyk::link`]). `gray: KOnly` replaces ICCBased N = 1 (`/Range` [0 1] or
//! none) and CalGray with DeviceGray when the space is prepared.

use ifpdf_icc::{BlackPreservation, Model, Options, Profile, Transform};

/// What to do with black in colour conversion.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct KeepBlack {
    /// A CMYK colour (DeviceCMYK, ICCBased N = 4).
    pub cmyk: KeepCmyk,
    /// Grey colour (ICCBased N = 1, CalGray, DeviceGray under `/DefaultGray`).
    pub gray: KeepGray,
    /// RGB colour (DeviceRGB, ICCBased N = 3, CalRGB).
    pub rgb: KeepRgb,
}

impl KeepBlack {
    /// Off: the conversion is as without the option.
    pub const OFF: KeepBlack = KeepBlack {
        cmyk: KeepCmyk::Off,
        gray: KeepGray::Off,
        rgb: KeepRgb::Off,
    };

    /// An own correction of the paint colour can fire ([`fix`]): `cmyk: Pure | KOnly`,
    /// `gray: Pure`, `rgb: Pure`.
    pub(crate) fn corrects(self) -> bool {
        matches!(self.cmyk, KeepCmyk::Pure | KeepCmyk::KOnly)
            || self.gray == KeepGray::Pure
            || self.rgb == KeepRgb::Pure
    }

    /// `gray: KOnly`: ICCBased N = 1 and CalGray are read as DeviceGray.
    pub(crate) fn gray_device(self) -> bool {
        self.gray == KeepGray::KOnly
    }

    /// The own correction of a paint colour ([`fix`]) for a caller that converts it past
    /// [`crate::Converter`] (`ifpdf-transform`: ICC grey under `override_embedded`); `model` and
    /// `u` as in [`fix`]. The caller keeps the conditions of the converter: a paint colour of
    /// the top leaf, a CMYK destination, not in a soft mask, an intent other than Absolute.
    ///
    #[doc(hidden)]
    pub fn paint_fix(self, model: Model, u: &[u16]) -> Option<[u16; 4]> {
        fix(self, model, u)
    }
}

/// The CMYK colour mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum KeepCmyk {
    #[default]
    Off,
    /// Paint colour (0, 0, 0, 1) stays (0, 0, 0, 1): exact comparison of u16 inputs.
    Pure,
    /// Paint colour (0, 0, 0, k) stays (0, 0, 0, k) for any k, 0 included.
    KOnly,
    /// lcms K only (codes 10–12): K without C, M, Y stays a single K; gs `-dKPreserve=1`.
    LcmsKOnly,
    /// lcms K plane (codes 13–15): the K plane is preserved; gs `-dKPreserve=2`.
    LcmsKPlane,
}

/// Grey mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum KeepGray {
    #[default]
    Off,
    /// Paint colour 0 gives (0, 0, 0, 1).
    Pure,
    /// ICCBased N = 1 (`/Range` [0 1] or none) and CalGray are read as DeviceGray: K by the
    /// DeviceGray leaf, everywhere but in soft masks.
    KOnly,
}

/// RGB mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum KeepRgb {
    #[default]
    Off,
    /// Paint colour (0, 0, 0) gives (0, 0, 0, 1).
    Pure,
}

impl KeepCmyk {
    /// Link mode: the one place that maps a mode to the link it builds. `LcmsKOnly` and
    /// `LcmsKPlane` stay themselves; the others (own modes included) give `Off`, so their
    /// links and cache indices are those of `Off`.
    pub(crate) fn link(self) -> KeepCmyk {
        match self {
            KeepCmyk::LcmsKOnly | KeepCmyk::LcmsKPlane => self,
            _ => KeepCmyk::Off,
        }
    }

    /// The mode that the link `src` → `dst` really gets: for a non-CMYK → CMYK pair — `Off` (the
    /// link is ordinary, there are no copies in the caches).
    pub(crate) fn effective(self, src: Model, dst: Model) -> KeepCmyk {
        if src == Model::Cmyk && dst == Model::Cmyk {
            self.link()
        } else {
            KeepCmyk::Off
        }
    }

    /// The number of the link mode for the cache indices: `Off` — 0.
    pub(crate) fn code(self) -> usize {
        match self.link() {
            KeepCmyk::LcmsKOnly => 1,
            KeepCmyk::LcmsKPlane => 2,
            _ => 0,
        }
    }

    /// The number of modes (the size of the index dimension).
    pub(crate) const COUNT: usize = 3;
}

/// lcms link with the mode `keep`, the one place where object colour links are built: `Off` is
/// [`Transform::with_bpc`] with the black point mode `bpc`, otherwise
/// [`Transform::new_preserving_black`] (a plain link where the mode does not act).
#[allow(clippy::too_many_arguments)]
pub(crate) fn transform(
    src: &Profile,
    src_model: Model,
    dst: &Profile,
    dst_model: Model,
    options: &Options,
    bpc: ifpdf_icc::BpcMode,
    keep: KeepCmyk,
    limits: &ifpdf_icc::Limits,
) -> Result<Transform, ifpdf_icc::Error> {
    let mode = match keep.link() {
        KeepCmyk::LcmsKOnly => BlackPreservation::KOnly,
        KeepCmyk::LcmsKPlane => BlackPreservation::KPlane,
        _ => return Transform::with_bpc(src, src_model, dst, dst_model, options, bpc, limits),
    };
    Transform::new_preserving_black(src, src_model, dst, dst_model, options, mode, limits)
}

/// The link of an object's colour under a proof profile: source `src` → proof `proof` → `proof` →
/// output `dst`, as one transform.
///
///
/// - `options.intent` RelativeColorimetric: the chain `[src, proof, proof, dst]` at that intent
///   with the black point compensation of `options` (at Relative every mode of `bpc` is the lcms2
///   flag or none); `keep` is not used.
/// - Another intent: the first leg is the ordinary link `src` → `proof` with the intent, the
///   compensation mode `bpc` and, at Perceptual and Saturation, the black mode `keep` (where it
///   acts: `src` and `proof` both CMYK); it is frozen into a device link. The return leg is the
///   chain `[frozen, proof, dst]` at RelativeColorimetric with the same compensation, whatever
///   the intent of the object.
///
/// Every transform is built as the ordinary link (`options.precalc`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn proofed(
    src: &Profile,
    src_model: Model,
    proof: &Profile,
    proof_model: Model,
    dst: &Profile,
    dst_model: Model,
    options: &Options,
    bpc: ifpdf_icc::BpcMode,
    keep: KeepCmyk,
    limits: &ifpdf_icc::Limits,
) -> Result<Transform, ifpdf_icc::Error> {
    let relative = Options {
        intent: ifpdf_icc::Intent::RelativeColorimetric,
        ..*options
    };
    if options.intent == ifpdf_icc::Intent::RelativeColorimetric {
        return Transform::chain(
            &[src, proof, proof, dst],
            src_model,
            dst_model,
            &relative,
            limits,
        );
    }
    let keep = match options.intent {
        ifpdf_icc::Intent::Perceptual | ifpdf_icc::Intent::Saturation
            if src_model == Model::Cmyk && proof_model == Model::Cmyk =>
        {
            keep
        }
        _ => KeepCmyk::Off,
    };
    let first = transform(
        src,
        src_model,
        proof,
        proof_model,
        options,
        bpc,
        keep,
        limits,
    )?;
    let frozen = first.freeze(limits)?;
    // The frozen first leg is a profile and loses the C12 mark; the return leg runs at
    // RelativeColorimetric, where ISO 18619 equals the lcms flag: the link carries the mark of
    // the first leg.
    Transform::chain(
        &[&frozen, proof, dst],
        src_model,
        dst_model,
        &relative,
        limits,
    )
    .map(|link| link.marked(first.differs_from_lcms()))
}

/// Correction of the paint colour by the own modes: input — the leaf model and its u16 inputs after
/// `quant::unit` (one per channel, values of the source before the link); output — C, M, Y, K u16
/// before the path quantisation, or `None`: the colour goes by the link. The comparison is exact.
///
pub(crate) fn fix(keep: KeepBlack, model: Model, u: &[u16]) -> Option<[u16; 4]> {
    const BLACK: [u16; 4] = [0, 0, 0, u16::MAX];
    match (model, u) {
        (Model::Cmyk, &[0, 0, 0, k]) => match keep.cmyk {
            KeepCmyk::Pure if k == u16::MAX => Some(BLACK),
            KeepCmyk::KOnly => Some([0, 0, 0, k]),
            _ => None,
        },
        (Model::Gray, &[0]) if keep.gray == KeepGray::Pure => Some(BLACK),
        (Model::Rgb, &[0, 0, 0]) if keep.rgb == KeepRgb::Pure => Some(BLACK),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMYK: [KeepCmyk; 5] = [
        KeepCmyk::Off,
        KeepCmyk::Pure,
        KeepCmyk::KOnly,
        KeepCmyk::LcmsKOnly,
        KeepCmyk::LcmsKPlane,
    ];
    const GRAY: [KeepGray; 3] = [KeepGray::Off, KeepGray::Pure, KeepGray::KOnly];
    const RGB: [KeepRgb; 2] = [KeepRgb::Off, KeepRgb::Pure];
    const MAX: u16 = u16::MAX;

    fn all() -> Vec<KeepBlack> {
        let mut out = Vec::new();
        for cmyk in CMYK {
            for gray in GRAY {
                for rgb in RGB {
                    out.push(KeepBlack { cmyk, gray, rgb });
                }
            }
        }
        out
    }

    /// What each field gives on one input; the other fields do not act on it.
    ///
    fn expected(keep: KeepBlack, model: Model, u: &[u16]) -> Option<[u16; 4]> {
        let process_zero = u.len() == 4 && u[..3] == [0, 0, 0];
        match model {
            Model::Cmyk if process_zero && keep.cmyk == KeepCmyk::KOnly => Some([0, 0, 0, u[3]]),
            Model::Cmyk if process_zero && keep.cmyk == KeepCmyk::Pure && u[3] == MAX => {
                Some([0, 0, 0, MAX])
            }
            Model::Gray if u == [0] && keep.gray == KeepGray::Pure => Some([0, 0, 0, MAX]),
            Model::Rgb if u == [0, 0, 0] && keep.rgb == KeepRgb::Pure => Some([0, 0, 0, MAX]),
            _ => None,
        }
    }

    #[test]
    fn rule_on_axis_and_next_to_it() {
        let cmyk: [[u16; 4]; 9] = [
            [0, 0, 0, MAX],
            [0, 0, 0, 0],
            [0, 0, 0, MAX - 1],
            [0, 0, 0, 1],
            [0, 0, 0, 32768],
            [1, 0, 0, MAX],
            [0, 1, 0, MAX],
            [0, 0, 1, MAX],
            [1, 0, 0, 0],
        ];
        let gray: [[u16; 1]; 3] = [[0], [1], [MAX]];
        let rgb: [[u16; 3]; 5] = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [MAX; 3]];
        let mut fired = [0usize; 3];
        for keep in all() {
            for u in &cmyk {
                let got = fix(keep, Model::Cmyk, u);
                assert_eq!(got, expected(keep, Model::Cmyk, u), "{keep:?} CMYK {u:?}");
                fired[0] += usize::from(got.is_some());
            }
            for u in &gray {
                let got = fix(keep, Model::Gray, u);
                assert_eq!(got, expected(keep, Model::Gray, u), "{keep:?} gray {u:?}");
                fired[1] += usize::from(got.is_some());
            }
            for u in &rgb {
                let got = fix(keep, Model::Rgb, u);
                assert_eq!(got, expected(keep, Model::Rgb, u), "{keep:?} RGB {u:?}");
                fired[2] += usize::from(got.is_some());
            }
            // Lab has no correction: (0, 0, 0) is not black there.
            assert_eq!(fix(keep, Model::Lab, &[0, 0, 0]), None);
            // A channel count that is not the model's never matches.
            assert_eq!(fix(keep, Model::Cmyk, &[0, 0, 0]), None);
            assert_eq!(fix(keep, Model::Gray, &[0, 0]), None);
        }
        // Each field fires: K only on the five K-axis inputs (× 6 gray and rgb modes), Pure
        // on K = 65535 only; gray and RGB Pure on the zero input only.
        assert_eq!(fired, [(5 + 1) * 6, 5 * 2, 15]);
    }

    #[test]
    fn off_corrects_nothing() {
        assert!(!KeepBlack::OFF.corrects());
        assert!(!KeepBlack::OFF.gray_device());
        for keep in all() {
            let own = matches!(keep.cmyk, KeepCmyk::Pure | KeepCmyk::KOnly)
                || keep.gray == KeepGray::Pure
                || keep.rgb == KeepRgb::Pure;
            assert_eq!(keep.corrects(), own, "{keep:?}");
            if !own {
                for model in [Model::Gray, Model::Rgb, Model::Cmyk] {
                    let n = model.channels();
                    assert_eq!(fix(keep, model, &[0, 0, 0, MAX][4 - n..]), None);
                    assert_eq!(fix(keep, model, &vec![0; n]), None);
                }
            }
        }
    }

    #[test]
    fn own_modes_link_as_off() {
        let models = [Model::Gray, Model::Rgb, Model::Cmyk, Model::Lab];
        for keep in CMYK {
            let lcms = matches!(keep, KeepCmyk::LcmsKOnly | KeepCmyk::LcmsKPlane);
            assert_eq!(keep.link(), if lcms { keep } else { KeepCmyk::Off });
            assert_eq!(keep.code(), keep.link().code());
            assert!(keep.code() < KeepCmyk::COUNT);
            for src in models {
                for dst in models {
                    let got = keep.effective(src, dst);
                    if !lcms {
                        assert_eq!(got, KeepCmyk::Off.effective(src, dst), "{keep:?}");
                        assert_eq!(got.code(), 0);
                    }
                }
            }
        }
    }
}
