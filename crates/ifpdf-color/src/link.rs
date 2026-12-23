//! Profiles and lcms links for the spaces of groups and soft masks: opaque wrappers of
//! `ifpdf-icc`, its types do not go outside.
//!
//! The link is as in the gs colour chain: 16 bits per channel, the flags `HIGHRESPRECALC |
//! BLACKPOINTCOMPENSATION`, the intent is a parameter. Profiles with identical bytes are one
//! profile for gs (a hash, §4.1): the link is the identity.

use std::fmt;
use std::sync::Arc;

use crate::quant::Intent;

/// The data model of a profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Model {
    Gray,
    Rgb,
    Cmyk,
    Lab,
}

impl Model {
    /// The number of channels.
    pub fn channels(self) -> usize {
        match self {
            Model::Gray => 1,
            Model::Rgb | Model::Lab => 3,
            Model::Cmyk => 4,
        }
    }

    fn icc(self) -> ifpdf_icc::Model {
        match self {
            Model::Gray => ifpdf_icc::Model::Gray,
            Model::Rgb => ifpdf_icc::Model::Rgb,
            Model::Cmyk => ifpdf_icc::Model::Cmyk,
            Model::Lab => ifpdf_icc::Model::Lab,
        }
    }
}

/// The kind of a link error.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum LinkErrorKind {
    /// The profile is broken or lcms2 refused.
    Malformed,
    /// A space or a pair of profiles without a model (for example, an RGB → RGB link in 8 bits).
    Unsupported,
    /// The profile size limit or the lcms2 memory limit.
    Limit,
    /// An invalid call: buffer lengths, models.
    Usage,
}

/// A link error: the kind and the text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkError {
    pub kind: LinkErrorKind,
    pub message: String,
}

impl LinkError {
    pub(crate) fn new(kind: LinkErrorKind, message: impl Into<String>) -> LinkError {
        LinkError {
            kind,
            message: message.into(),
        }
    }

    fn from_icc(e: ifpdf_icc::Error) -> LinkError {
        let kind = match e.kind {
            ifpdf_icc::ErrorKind::Malformed => LinkErrorKind::Malformed,
            ifpdf_icc::ErrorKind::Unsupported => LinkErrorKind::Unsupported,
            ifpdf_icc::ErrorKind::Limit => LinkErrorKind::Limit,
            ifpdf_icc::ErrorKind::Usage => LinkErrorKind::Usage,
        };
        LinkError::new(kind, e.message)
    }
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for LinkError {}

#[derive(Clone)]
enum Source {
    Bytes(Arc<[u8]>),
    Lab,
}

/// The ICC profile of a space: checked bytes or the built-in Lab D50.
#[derive(Clone)]
pub struct Space {
    profile: ifpdf_icc::Profile,
    model: Model,
    source: Source,
}

impl fmt::Debug for Space {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let source = match &self.source {
            Source::Bytes(b) => format!("{} bytes", b.len()),
            Source::Lab => "Lab D50".to_string(),
        };
        f.debug_struct("Space")
            .field("model", &self.model)
            .field("source", &source)
            .finish()
    }
}

impl Space {
    /// A profile from bytes with the default `ifpdf-icc` limits. The model is by the data space of
    /// the profile; other than Gray, RGB, CMYK and Lab it is `Unsupported`.
    pub fn from_bytes(bytes: Arc<[u8]>) -> Result<Space, LinkError> {
        let profile = ifpdf_icc::Profile::from_bytes(&bytes, &ifpdf_icc::Limits::default())
            .map_err(LinkError::from_icc)?;
        let model = match profile.color_space() {
            ifpdf_icc::ColorSpace::Gray => Model::Gray,
            ifpdf_icc::ColorSpace::Rgb => Model::Rgb,
            ifpdf_icc::ColorSpace::Cmyk => Model::Cmyk,
            ifpdf_icc::ColorSpace::Lab => Model::Lab,
            other => {
                return Err(LinkError::new(
                    LinkErrorKind::Unsupported,
                    format!("profile colour space {other:?}"),
                ));
            }
        };
        Ok(Space {
            profile,
            model,
            source: Source::Bytes(bytes),
        })
    }

    /// The built-in Lab D50.
    pub fn lab() -> Space {
        Space {
            profile: ifpdf_icc::Profile::lab_d50(),
            model: Model::Lab,
            source: Source::Lab,
        }
    }

    pub fn model(&self) -> Model {
        self.model
    }

    pub fn channels(&self) -> usize {
        self.model.channels()
    }

    /// The profile bytes; for the built-in Lab, `None`.
    pub fn bytes(&self) -> Option<&[u8]> {
        match &self.source {
            Source::Bytes(b) => Some(b),
            Source::Lab => None,
        }
    }

    /// One profile for gs: byte-equal bytes (the profile hash) or both are the built-in Lab.
    ///
    pub fn same(&self, other: &Space) -> bool {
        match (&self.source, &other.source) {
            (Source::Bytes(a), Source::Bytes(b)) => a == b,
            (Source::Lab, Source::Lab) => true,
            _ => false,
        }
    }
}

/// An lcms link in 16 bits: `HIGHRESPRECALC | BLACKPOINTCOMPENSATION`, the intent is a parameter;
/// for one profile the identity.
pub struct Link {
    transform: Option<Arc<ifpdf_icc::Transform>>,
    from: usize,
    to: usize,
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Link")
            .field("identity", &self.transform.is_none())
            .field("from", &self.from)
            .field("to", &self.to)
            .finish()
    }
}

impl Link {
    /// The link `src` → `dst` with the intent `intent` and BPC.
    pub fn new(src: &Space, dst: &Space, intent: Intent) -> Result<Link, LinkError> {
        Link::with_bpc(src, dst, intent, true)
    }

    pub(crate) fn with_bpc(
        src: &Space,
        dst: &Space,
        intent: Intent,
        bpc: bool,
    ) -> Result<Link, LinkError> {
        let (from, to) = (src.channels(), dst.channels());
        if src.same(dst) {
            return Ok(Link {
                transform: None,
                from,
                to,
            });
        }
        //
        //
        let options = ifpdf_icc::Options {
            black_point_compensation: bpc,
            ..crate::profiles::icc_options(intent, bpc)
        };
        let transform = ifpdf_icc::Transform::new(
            &src.profile,
            src.model.icc(),
            &dst.profile,
            dst.model.icc(),
            &options,
            &ifpdf_icc::Limits::default(),
        )
        .map_err(LinkError::from_icc)?;
        Ok(Link {
            transform: Some(Arc::new(transform)),
            from,
            to,
        })
    }

    /// The channels at the input and at the output.
    pub fn channels(&self) -> (usize, usize) {
        (self.from, self.to)
    }

    /// The identity: the profiles are the same.
    pub fn is_identity(&self) -> bool {
        self.transform.is_none()
    }

    /// An lcms link for the targets of groups and buffers (`None` is the identity).
    pub(crate) fn transform(&self) -> Option<Arc<ifpdf_icc::Transform>> {
        self.transform.clone()
    }

    /// Converts pixels: `input` is by `from` values per point, `output` by `to`.
    pub fn apply(&self, input: &[u16], output: &mut [u16]) -> Result<(), LinkError> {
        match &self.transform {
            Some(t) => t.apply(input, output).map_err(LinkError::from_icc),
            None if input.len() == output.len() => {
                output.copy_from_slice(input);
                Ok(())
            }
            None => Err(LinkError::new(
                LinkErrorKind::Usage,
                "lengths of the identity link buffers differ",
            )),
        }
    }

    /// The link memory by the `ifpdf-icc` counter; for the identity 0.
    pub fn memory(&self) -> usize {
        self.transform.as_ref().map_or(0, |t| t.memory())
    }
}
