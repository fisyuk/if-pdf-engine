//! The colour conversion target: plates, the space of an isolated transparency group or the gray
//! of a soft mask.
//!
//! The target is a state of [`crate::Converter`] ([`crate::Converter::set_target`]); the
//! calls without a target work with [`Target::Planes`].
//!
//! - **Group** ([`Target::Process`]): the colour of an object — into the group space by an lcms
//!   link of the colour chain (16 bits, `HIGHRESPRECALC | BLACKPOINTCOMPENSATION`, the intent of
//!   the object), the value — by the same path as for plates (K, C for the alternate and the
//!   Indexed base); the 8 bits of the buffer — `cv ≫ 8`. Gray (DeviceGray and ICCBased equal to the
//!   gray profile of the recipe) in a CMYK group — only K of the gray curve; in RGB and Gray groups
//!   — by a link (measurement of step 3, rule 11). A spot colourant — into its own channel by the
//!   path T, the process channels of the spot-colourant object — the white of the group model.
//! - **Mask** ([`Target::MaskGray`]): the Device profiles of the mask by the number of components
//!   (`crate::mask`), Separation and DeviceN — always through the alternate, by path C.
//! - **A nested isolated group with `/CS` in a mask** ([`Target::Process`] with a service space,
//!   [`GroupSpace::mask`]): the buffer — the service mask profile by the number of components of
//!   `/CS`, the colour — by a link of the service profiles, its 8 bits by rounding
//!   ([`crate::quant::device_eight`]); on closing the buffer is converted into the parent (a nested
//!   group or the gray of the mask) relative colorimetric with BPC whatever the intent at the `Do`.
//!
//! - **A group buffer** into the parent space and the page group into plates — [`BufferConvert`]:
//!   Relative + BPC, input ×257, output ⌊(o·65281 + 2²³) / 2²⁴⌋; a 16-bit buffer — a link by
//!   16-bit formats as is ([`BufferConvert::convert16`]).
//!
//! Links between the profiles of the recipe are constants of the profile set (outside the page
//! count, like the default links); a link with a profile from a file — into the `links`
//! count and the page cache with its limits.
//!

use std::sync::Arc;

use crate::convert::Loaded;
use crate::link::Model;

/// The colour conversion target.
#[derive(Clone, Debug, Default)]
pub enum Target {
    /// The plates.
    #[default]
    Planes,
    /// The space of an isolated group: the process channels of the space model, then the page spot
    /// colourants.
    Process(GroupSpace),
    /// The gray of a soft mask: one value (plane 0).
    MaskGray,
}

impl Target {
    /// The target is the buffer of a soft mask or of a group nested in it: there are no spot
    /// colourants, the sources go by internal profiles.
    pub fn in_mask(&self) -> bool {
        match self {
            Target::MaskGray => true,
            Target::Process(group) => group.is_mask(),
            Target::Planes => false,
        }
    }
}

/// The profile of the buffer space: the recipe profile, the output one, or the profile of a file
/// stream.
#[derive(Clone, Debug)]
pub struct GroupSpace {
    pub(crate) kind: SpaceKind,
    /// The space is CIE-based for ISO 32000-2 §11.7.2: an ICCBased `/CS` whose profile is
    /// not the output's, or, by rule (c), the CIE-based space of an ancestor.
    pub(crate) cie: bool,
    /// The `/CS` is DeviceGray, DeviceRGB or DeviceCMYK (§11.7.2 (c)).
    pub(crate) device: bool,
    /// The nearest CIE-based space among this group and its ancestors by number of
    /// components (Gray, RGB, CMYK): the space of a Device object of that count (§11.7.2 (b)).
    pub(crate) near: [Option<SpaceKind>; 3],
}

#[derive(Clone, Debug)]
pub(crate) enum SpaceKind {
    /// The gray profile of the recipe.
    Gray,
    /// The RGB profile of the recipe.
    Rgb,
    /// The CMYK profile of the recipe (not equal to the output one).
    Cmyk,
    /// The device profile: plates (CMYK) or an RGB or gray device — the model of the device
    /// profile.
    Output(Model),
    /// An ICCBased stream profile: the bytes are equal to no profile of the recipe.
    File(Arc<Loaded>),
    /// A service mask profile (gray, RGB, CMYK): the buffer of an isolated group with `/CS` inside
    /// a soft mask.
    Mask(Model),
}

impl GroupSpace {
    /// The plate space (a CMYK device).
    pub fn output() -> GroupSpace {
        GroupSpace::device(Model::Cmyk)
    }

    /// The device space of the model `model`: CMYK is the plates, RGB and gray are an RGB or
    /// gray device buffer. The device space of the converter is
    /// [`crate::Converter::output_space`]; Lab is gray.
    pub fn device(model: Model) -> GroupSpace {
        let model = if model == Model::Lab {
            Model::Gray
        } else {
            model
        };
        GroupSpace::of(SpaceKind::Output(model))
    }

    /// The internal mask space of the model `model` (gray, RGB, CMYK; Lab is gray): a mask buffer
    /// is gray, a nested isolated group with `/CS` is by the number of components.
    pub fn mask(model: Model) -> GroupSpace {
        let model = if model == Model::Lab {
            Model::Gray
        } else {
            model
        };
        GroupSpace::of(SpaceKind::Mask(model))
    }

    /// A space of kind `kind`, neither CIE-based nor Device, without ancestors.
    pub(crate) fn of(kind: SpaceKind) -> GroupSpace {
        GroupSpace {
            kind,
            cie: false,
            device: false,
            near: Default::default(),
        }
    }

    /// The place of a Gray, RGB or CMYK model in [`GroupSpace::near`]; Lab has none.
    pub(crate) fn slot(model: Model) -> Option<usize> {
        match model {
            Model::Gray => Some(0),
            Model::Rgb => Some(1),
            Model::Cmyk => Some(2),
            Model::Lab => None,
        }
    }

    /// The nearest CIE-based space with the components of `model` among this group and its
    /// ancestors (§11.7.2 (b)).
    pub(crate) fn near(&self, model: Model) -> Option<&SpaceKind> {
        GroupSpace::slot(model).and_then(|slot| self.near.get(slot)?.as_ref())
    }

    /// This group's space under the parent buffer space `parent` (ISO 32000-2 §11.7.2): a
    /// Device `/CS` with the components of a CIE-based ancestor takes the nearest such space
    /// (rule (c)); the nearest CIE-based spaces are inherited from `parent`, this one first.
    /// `true` — rule (c) changed the space. Soft masks are outside (b) and (c).
    pub(crate) fn within(mut self, parent: Option<&GroupSpace>) -> (GroupSpace, bool) {
        let inherited = parent
            .filter(|parent| !parent.is_mask())
            .map(|parent| parent.near.clone())
            .unwrap_or_default();
        let mut changed = false;
        if self.device
            && !self.is_mask()
            && let Some(slot) = GroupSpace::slot(self.model())
            && let Some(Some(kind)) = inherited.get(slot)
        {
            self.kind = kind.clone();
            self.cie = true;
            self.device = false;
            changed = true;
        }
        self.near = inherited;
        if self.cie
            && let Some(slot) = GroupSpace::slot(self.model())
            && let Some(near) = self.near.get_mut(slot)
        {
            *near = Some(self.kind.clone());
        }
        (self, changed)
    }

    pub fn model(&self) -> Model {
        match &self.kind {
            SpaceKind::Gray => Model::Gray,
            SpaceKind::Rgb => Model::Rgb,
            SpaceKind::Cmyk => Model::Cmyk,
            SpaceKind::Output(model) => *model,
            SpaceKind::File(loaded) => loaded.model(),
            SpaceKind::Mask(model) => *model,
        }
    }

    /// Process channels: 1, 3 or 4.
    pub fn channels(&self) -> usize {
        self.model().channels()
    }

    /// The channels are additive (RGB, gray): white is 255.
    pub fn additive(&self) -> bool {
        self.model() != Model::Cmyk
    }

    /// One profile for gs: the same kind, for file profiles byte-equal bytes.
    pub fn same(&self, other: &GroupSpace) -> bool {
        match (&self.kind, &other.kind) {
            (SpaceKind::Gray, SpaceKind::Gray)
            | (SpaceKind::Rgb, SpaceKind::Rgb)
            | (SpaceKind::Cmyk, SpaceKind::Cmyk) => true,
            (SpaceKind::Output(a), SpaceKind::Output(b)) => a == b,
            (SpaceKind::File(a), SpaceKind::File(b)) => a.id() == b.id(),
            (SpaceKind::Mask(a), SpaceKind::Mask(b)) => a == b,
            _ => false,
        }
    }

    /// The device space: the plates or the buffer of an RGB or gray device.
    pub fn is_output(&self) -> bool {
        matches!(self.kind, SpaceKind::Output(_))
    }

    /// The plate space (a CMYK device): the process channels are the device channels, the
    /// colourants are the plates.
    pub fn is_plates(&self) -> bool {
        matches!(self.kind, SpaceKind::Output(Model::Cmyk))
    }

    /// The buffer of an RGB or gray device: additive, without spot colourants; 8 bits by rounding
    /// ([`crate::quant::device_eight`]).
    pub fn is_device_additive(&self) -> bool {
        matches!(self.kind, SpaceKind::Output(Model::Rgb | Model::Gray))
    }

    /// The internal mask space.
    pub fn is_mask(&self) -> bool {
        matches!(self.kind, SpaceKind::Mask(_))
    }
}

/// The space [`crate::Converter::group_walk`] takes for a group `/CS`.
#[derive(Clone, Debug)]
pub struct GroupTaken {
    /// The place in the walk: 0 is the `/CS` itself.
    pub at: usize,
    /// The space taken.
    pub space: ifpdf_content::ColorSpace,
    /// Its group space.
    pub group: GroupSpace,
    /// It is the `/Alternate` of the `/CS`, not the Device space by `/N`.
    pub alternate: bool,
}

/// The outcome of [`crate::Converter::group_walk`].
#[derive(Clone, Debug, Default)]
pub struct GroupWalk {
    /// The first space with a group space; `None`: no space is left.
    pub taken: Option<GroupTaken>,
    /// Why the first space passed over in this walk has none.
    pub refused: Option<&'static str>,
}

/// The buffer conversion between spaces (§6.7, §11): the identity for one profile, otherwise a
/// 16-bit Relative + BPC link: for an 8-bit buffer with ×257 at the input and reduction at the
/// output, for a 16-bit one as it is.
#[derive(Clone)]
pub struct BufferConvert {
    pub(crate) link: Option<Arc<ifpdf_icc::Transform>>,
    /// A DeviceGray buffer into CMYK (ISO 32000-2 §10.3.2 → §10.4.2.3): C = M = Y = 0, K = 1 − g by
    /// the sample, then the link, where there is one: that of a page composed under a CMYK proof
    /// profile ([`crate::Converter::page_convert`]).
    pub(crate) gray_k: bool,
    pub(crate) from: usize,
    pub(crate) to: usize,
}

impl std::fmt::Debug for BufferConvert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BufferConvert")
            .field("identity", &self.is_identity())
            .field("gray_k", &self.gray_k)
            .field("from", &self.from)
            .field("to", &self.to)
            .finish()
    }
}

impl BufferConvert {
    /// The channels at the input and at the output.
    pub fn channels(&self) -> (usize, usize) {
        (self.from, self.to)
    }

    /// The identity: one profile.
    pub fn is_identity(&self) -> bool {
        self.link.is_none() && !self.gray_k
    }

    /// Converts pixels: `src` is by `from` values per point (gray and RGB as they are, CMYK is a
    /// colourant), `dst` is by `to`; the working buffers are the caller's.
    pub fn convert(
        &self,
        src: &[u8],
        dst: &mut [u8],
        wide: &mut Vec<u16>,
        out: &mut Vec<u16>,
    ) -> Result<(), &'static str> {
        if self.gray_k {
            // 8 bits: K = 255 − b (path K from f32(1 − b/255) gives the same).
            if dst.len() != 4 * src.len() {
                return Err("lengths of the gray and CMYK buffers differ");
            }
            let Some(link) = &self.link else {
                for (d, &b) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src) {
                    *d = [0, 0, 0, 255 - b];
                }
                return Ok(());
            };
            wide.clear();
            wide.extend(
                src.iter()
                    .flat_map(|&b| [0, 0, 0, crate::group::widen(255 - b)]),
            );
            return linked(link, wide, dst, out);
        }
        let Some(link) = &self.link else {
            if src.len() != dst.len() {
                return Err("lengths of the identity link buffers differ");
            }
            dst.copy_from_slice(src);
            return Ok(());
        };
        wide.clear();
        wide.extend(src.iter().map(|&v| crate::group::widen(v)));
        linked(link, wide, dst, out)
    }

    /// Converts the pixels of a 16-bit buffer: the same link by 16-bit formats as they are,
    /// without ×257 at the input and without reduction at the output. `src` is by `from` values
    /// per point, `dst` is by `to`.
    pub fn convert16(&self, src: &[u16], dst: &mut [u16]) -> Result<(), &'static str> {
        if self.gray_k {
            // 16 bits: K — path K from f32(1 − b/65535), as for `0 0 0 (1−g) k` (not 65535 − b:
            // path K is not an identity).
            if dst.len() != 4 * src.len() {
                return Err("lengths of the gray and CMYK buffers differ");
            }
            let k = |b: u16| {
                let k = crate::quant::unit(1.0 - f32::from(b) / 65535.0);
                [0, 0, 0, crate::quant::path_k(k)]
            };
            let Some(link) = &self.link else {
                for (d, &b) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src) {
                    *d = k(b);
                }
                return Ok(());
            };
            let mut inks = [[0u16; 4]; 64];
            for (dst, src) in dst.chunks_mut(4 * inks.len()).zip(src.chunks(inks.len())) {
                let inks = inks.get_mut(..src.len()).unwrap_or(&mut []);
                for (ink, &b) in inks.iter_mut().zip(src) {
                    *ink = k(b);
                }
                link.apply(inks.as_flattened(), dst)
                    .map_err(|_| "group buffer link failed")?;
            }
            return Ok(());
        }
        let Some(link) = &self.link else {
            if src.len() != dst.len() {
                return Err("lengths of the identity link buffers differ");
            }
            dst.copy_from_slice(src);
            return Ok(());
        };
        link.apply(src, dst).map_err(|_| "group buffer link failed")
    }
}

/// The 8-bit samples of `wide` through `link`.
fn linked(
    link: &ifpdf_icc::Transform,
    wide: &[u16],
    dst: &mut [u8],
    out: &mut Vec<u16>,
) -> Result<(), &'static str> {
    out.clear();
    out.resize(dst.len(), 0);
    link.apply(wide, out)
        .map_err(|_| "group buffer link failed")?;
    for (d, &o) in dst.iter_mut().zip(out.iter()) {
        *d = crate::group::narrow(o);
    }
    Ok(())
}

/// Whether the page group colour space turns the compositor on by itself (ISO 32000-2 §11.4.7: the
/// page is a transparency group; Table 145, `CS`: the page group is in effect isolated and its
/// colour space "shall therefore be honoured"). `space` is the page group colour space
/// ([`ifpdf_content::Outcome::page_cs`]), `options` the colour options of the output it is compared
/// with; under a proof profile ([`crate::Overrides::proof`]) of a CMYK device the page is made for
/// the simulated device, and the proof profile stands for the output. It composes when it is not
/// the output: DeviceGray, DeviceRGB, CalGray, CalRGB, an ICCBased Gray, RGB or CMYK space whose
/// group space ([`crate::Converter::group_space`]) is not the output, DeviceCMYK and CalCMYK, which
/// is read as DeviceCMYK (§8.6.5.1), only with `/DefaultCMYK` in the page resources (Table 145,
/// §8.6.5.6). An ICCBased space whose profile gives no group space takes its fallback, as the
/// painting does ([`crate::Converter::group_walk`]; §8.6.5.5, Table 65, `Alternate`): a DeviceCMYK
/// or CalCMYK taken so is the output's own space, as a `/CS` without `/DefaultCMYK` is. Spaces
/// outside Table 145 or without a group model (Lab, Indexed, Separation, DeviceN, Pattern) and no
/// space do not. Neither does an ICCBased that [`crate::Options::icc_cmyk`] reads as DeviceCMYK,
/// nor a DeviceCMYK whose `/DefaultCMYK` it reads so. A converter that cannot be built decides
/// `false`, as the census check of ICCBased spaces does. The one decision of the render
/// (`ifpdf-render`) and of the `Blend::Keep` keep-black correction of `ifpdf-transform`.
///
///
pub fn page_group_composes(
    doc: &ifpdf_model::Document,
    page: &ifpdf_model::Page<'_>,
    space: Option<&ifpdf_content::ColorSpace>,
    options: &crate::Options,
) -> Result<bool, crate::Error> {
    Ok(page_group_dependence(doc, page, space, options)?.0)
}

/// [`page_group_composes`] with what of the page depends on the output profile by its `/CS`
/// ([`crate::Converter::mark_page_space`]): marked for a space that may turn the compositor on,
/// whatever the answer.
pub fn page_group_dependence(
    doc: &ifpdf_model::Document,
    page: &ifpdf_model::Page<'_>,
    space: Option<&ifpdf_content::ColorSpace>,
    options: &crate::Options,
) -> Result<(bool, crate::OutputDependence), crate::Error> {
    use ifpdf_content::ColorSpace;
    let mut dependence = crate::OutputDependence::default();
    let Some(space) = space else {
        return Ok((false, dependence));
    };
    let composes = match space {
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => {
            dependence.plates = !options.profiles.cmyk_identity();
            let found = page
                .resources()
                .lookup(ifpdf_model::Category::ColorSpace, b"DefaultCMYK")
                .map_err(crate::Error::Pdf)?;
            let composes = match found.value {
                None => false,
                Some(_) if options.icc_cmyk == crate::IccCmyk::Convert => true,
                Some(value) => {
                    let no_planes = crate::Planes::default();
                    match crate::Converter::new(doc, &no_planes, options) {
                        Ok(mut converter) => !converter.cmyk_value_replaced(&value)?,
                        Err(_) => true,
                    }
                }
            };
            dependence.plates |= composes;
            composes
        }
        ColorSpace::DeviceGray
        | ColorSpace::DeviceRGB
        | ColorSpace::IccBased { .. }
        | ColorSpace::CalGray(_)
        | ColorSpace::CalRGB(_) => {
            let no_planes = crate::Planes::default();
            let Ok(mut converter) = crate::Converter::new(doc, &no_planes, options) else {
                return Ok((false, dependence));
            };
            converter.mark_group_space(space)?;
            dependence.join(converter.output_dependence());
            converter.compose_under_proof()?;
            // The device's own space, whatever `/DefaultCMYK` holds (ISO 32000-2 8.6.5.7).
            !converter.cmyk_replaced(space)?
                && converter.group_walk(space, 0)?.taken.is_some_and(|taken| {
                    let cmyk =
                        matches!(taken.space, ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_));
                    !cmyk && !converter.is_page_space(&taken.group)
                })
        }
        _ => false,
    };
    Ok((composes, dependence))
}

#[cfg(test)]
mod tests;
