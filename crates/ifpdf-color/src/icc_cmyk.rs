//! The reading of ICCBased spaces of four components as DeviceCMYK (ISO 32000-2 8.6.5.7).
use std::collections::BTreeSet;
use std::sync::Arc;

/// How an ICCBased space of four components is read outside soft masks
/// ([`Options::icc_cmyk`](crate::Options::icc_cmyk)).
///
/// A space read as DeviceCMYK is the implicit conversion ISO 32000-2 8.6.5.7 allows: its values are
/// the device's own process components, so a `/DefaultCMYK` does not apply to them. It is read so
/// for a fill, a stroke, an image, a shading, the `/Alternate` of a colourant, a `/DefaultCMYK`, the
/// `/CS` of a group or of the page and the `/Process` of an NChannel. A space whose `/Range` is not
/// [0 1] four times, or whose profile is not a CMYK one the engine processes, stays as under
/// [`IccCmyk::Convert`], and so does every space in a soft mask.
///
/// The percentages of the file reach the plates only where the `cmyk` profile of the set
/// ([`Profiles::new`](crate::Profiles::new)) equals its `output`: to give them so is the caller's
/// duty. With two profiles a replaced space is converted as DeviceCMYK is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum IccCmyk {
    /// Converted by its profile: the default.
    #[default]
    Convert,
    /// Read as DeviceCMYK, whatever the profile.
    Device,
    /// Read as DeviceCMYK where the SHA-256 of the decoded profile is in the set
    /// ([`CmykSource::sha256`](crate::CmykSource::sha256)), else converted.
    DeviceListed(Arc<BTreeSet<[u8; 32]>>),
}

impl IccCmyk {
    /// [`IccCmyk::DeviceListed`] of these digests, in any order.
    pub fn listed(digests: impl IntoIterator<Item = [u8; 32]>) -> IccCmyk {
        IccCmyk::DeviceListed(Arc::new(digests.into_iter().collect()))
    }

    /// Whether a CMYK profile with the digest `id` is read as DeviceCMYK.
    pub(crate) fn takes(&self, id: &[u8; 32]) -> bool {
        match self {
            IccCmyk::Convert => false,
            IccCmyk::Device => true,
            IccCmyk::DeviceListed(digests) => digests.contains(id),
        }
    }
}
