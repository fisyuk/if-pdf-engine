//! What of a render depends on the output profile, and its CMYK profiles.
use std::sync::Arc;

use crate::convert::Loaded;

/// What of a render depends on the output profile, and the CMYK profiles its page uses.
///
/// A mark answers one question: would the samples change if the `output` of the set
/// ([`Profiles::new`](crate::Profiles::new)) were replaced, and `cmyk` with it where the two are
/// equal. It is about the plates and the CMYK equivalents of the spot colourants, not about a
/// composite or an sRGB picture made of them. "Yes" may be too much, "no" is never wrong.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OutputDependence {
    /// The plates depend on it. Always so on an RGB or gray device, with a proof profile or an own
    /// output profile of an object kind ([`Overrides`](crate::Overrides)), and on a page whose
    /// `/CS` is not the output's own space.
    pub plates: bool,
    /// The CMYK equivalents of the spot colourants depend on it.
    pub equivalents: bool,
    /// The profiles of ICCBased spaces of four components outside soft masks, by digest, each once:
    /// those used, and those named by the alternate of a painted colourant even where its own plate
    /// alone was painted.
    pub cmyk_sources: Vec<CmykSource>,
}

/// A CMYK profile of [`OutputDependence::cmyk_sources`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CmykSource {
    /// The SHA-256 of the decoded profile, as
    /// [`IccCmyk::DeviceListed`](crate::IccCmyk::DeviceListed) takes it.
    pub sha256: [u8; 32],
    /// The text of its `desc` tag, at most 1024 characters.
    pub description: Option<String>,
    /// The profile is the `output` of the page-wide set, byte for byte, whatever output an object
    /// kind has of its own.
    pub equals_output: bool,
    /// [`Options::icc_cmyk`](crate::Options::icc_cmyk) read every space met with the profile as
    /// DeviceCMYK: always false under [`IccCmyk::Convert`](crate::IccCmyk::Convert). The marks may
    /// cover more than the window, so an object outside it may make it false.
    pub replaced: bool,
}

impl OutputDependence {
    /// Joins the answer of another part of the same render: a mark is set where either has it, a
    /// profile is replaced only where both say so.
    pub fn join(&mut self, other: &OutputDependence) {
        self.join_marks(other);
        for source in &other.cmyk_sources {
            match self.place(&source.sha256) {
                Ok(known) => known.replaced &= source.replaced,
                Err(at) => self.cmyk_sources.insert(at, source.clone()),
            }
        }
    }

    /// [`OutputDependence::join`] of the two marks alone.
    pub fn join_marks(&mut self, other: &OutputDependence) {
        self.plates |= other.plates;
        self.equivalents |= other.equivalents;
    }

    /// A space with the profile `loaded` was met, read as DeviceCMYK where `replaced`; `output` is
    /// the page-wide output profile. The description is read once per digest.
    pub(crate) fn meet(&mut self, loaded: &Arc<Loaded>, replaced: bool, output: &[u8]) {
        let id = loaded.id();
        match self.place(id.bytes()) {
            Ok(known) => known.replaced &= replaced,
            Err(at) => self.cmyk_sources.insert(
                at,
                CmykSource {
                    sha256: *id.bytes(),
                    description: ifpdf_model::icc::description(loaded.bytes(), &mut Vec::new()),
                    equals_output: loaded.bytes() == output,
                    replaced,
                },
            ),
        }
    }

    /// The source with the digest, or where it goes.
    fn place(&mut self, digest: &[u8; 32]) -> Result<&mut CmykSource, usize> {
        let at = self
            .cmyk_sources
            .binary_search_by(|source| source.sha256.cmp(digest))?;
        self.cmyk_sources.get_mut(at).ok_or(at)
    }
}
