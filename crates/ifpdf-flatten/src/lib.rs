//! Flattening of document transparency: the behaviour of `pdfwrite` with
//! `-dHaveTransparency=false` and `-dCompatibilityLevel` < 1.4, by the standard where gs departs
//! from it (decisions 2026-11-29, 2026-12-03 'the standard outranks gs').
//!
//! Detection by Annex Q of ISO 32000-2 ([`detect`]; T1, T10, T15) and
//! neutralization of the residual transparency keys of ISO 15930-4 §6.16 on unflattenable pages and
//! on kept annotations (T2). A flattenable page (transparent by Q or
//! named in [`Flatten::force`]) is replaced by a raster of the whole page in the page space
//! (T3) in the space of the target ([`Target`]). At `Cmyk`: a DeviceCMYK or DeviceN image with spot
//! colourants (T5), the samples are the renderer plates by channels at `ppi`. At `Rgb` and `Gray`:
//! a DeviceRGB or DeviceGray image, the samples are the planes of the renderer's additive device,
//! and spot colourants go through their alternates (ISO 32000-2, 8.6.6.4). All are Flate with the
//! PNG Up predictor (T6). `Annotations::Render` (the drawn annotations of a flattened page go into
//! the raster and out of `/Annots`), `unavailable` (spot colourants through the alternate, T14),
//! warnings about layers and structure (T15).
//!
//!
//! One pass, atomic (T12): preparation ([`prepare`]) does detection on all pages,
//! decisions and edits on `&Document`; writing ([`Prepared::commit`]) is in one `edit_pages`
//! transaction, its own ([`flatten`]) or shared with other steps (`ifpdf-transform`, P3, R2);
//! on a refusal the document is unchanged.
//! An object is edited in place, with the same number; untouched objects are kept byte for byte.
//! Writing after
//! flattening is with `strip_unreachable: true` (T11): removed annotations and keys leave
//! unreachable objects.
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

mod detect;
pub mod error;
mod neutralize;
mod raster;
mod read;
mod walk;

use std::sync::Arc;

use ifpdf_color::{Intent, KeepCmyk, Overrides};
use ifpdf_model::{Document, EditOptions, Name, ObjId, PageEdit};

pub use detect::{AnnotDetection, Detection, Reason, Touched, detect, detect_pages, transparent};
pub use error::{Error, Warning};

/// Flattening parameters: all fields are mandatory, there are no defaults (decision 2026-12-02);
/// the gs mode
/// sets them explicitly (T17).
#[derive(Clone, Debug, PartialEq)]
pub struct Flatten {
    /// Raster resolution, pixels per inch (T3; gs mode: `-r` or 720).
    pub ppi: u32,
    /// Colour target of the raster (T4, T8).
    pub color: Color,
    /// Annotations on a flattenable page (T10).
    pub annotations: Annotations,
    /// Spot colourants that the plan converts to process: drawn through the alternate (T14; P2).
    /// No effect with a gray or RGB target, where every spot colourant is.
    pub unavailable: Vec<Name>,
    /// Pages (from 0) that are flattened independently of detection (T19).
    pub force: Vec<u32>,
    /// Limit of DeviceN components of the raster, 4…32 (T13). No effect with a gray or RGB target.
    pub max_channels: u8,
}

/// Colour target: the space of the raster and the profiles of the Device spaces of the document
/// (T4). The output profile P is the profile of the target's own Device space (T8 for each
/// model), so the numbers of that space go into the raster as they are.
#[derive(Clone, Debug, PartialEq)]
pub struct Color {
    pub gray: Arc<[u8]>,
    pub rgb: Arc<[u8]>,
    pub cmyk: Arc<[u8]>,
    pub target: Target,
    /// Black point compensation of the raster where the graphics state has no `/UseBlackPtComp`
    /// `ON` or `OFF` (ISO 32000-2, 8.6.5.9), at every target.
    pub bpc: bool,
    /// The keys of a printer over the colour the page asks for.
    pub management: Management,
}

/// How the raster departs from the colour the page asks for; the default does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Management {
    /// Replaces every rendering intent of the page.
    pub intent: Option<Intent>,
    /// Replaces the rendering intents of the marks of one kind, stronger than `intent`; at
    /// [`ifpdf_color::Kind::index`].
    pub kinds: [Option<Intent>; 3],
    /// Black of the CMYK marks that go through a profile; no effect with a gray or RGB target.
    pub keep_black: KeepCmyk,
    /// Black point compensation of the marks of one kind, stronger than [`Color::bpc`]; at the index
    /// of `kinds`.
    pub kinds_bpc: [Option<bool>; 3],
    /// Black of the CMYK marks of one kind, stronger than `keep_black` and with its limits; at the
    /// index of `kinds`.
    pub kinds_black: [Option<KeepCmyk>; 3],
}

impl Management {
    /// The colour keys of a run; `None`: the colour the page asks for.
    pub(crate) fn overrides(&self) -> Option<Arc<Overrides>> {
        let mut overrides = Overrides::default();
        overrides.intent = self.intent;
        let black = self.kinds_bpc.into_iter().zip(self.kinds_black);
        let kinds = overrides.kinds.iter_mut().zip(self.kinds).zip(black);
        for ((kind, intent), (bpc, black)) in kinds {
            kind.intent = intent;
            kind.bpc = bpc;
            kind.keep = black;
        }
        (overrides != Overrides::default()).then(|| Arc::new(overrides))
    }
}

impl Color {
    /// The output profile P.
    pub(crate) fn output(&self) -> &Arc<[u8]> {
        match self.target {
            Target::Cmyk => &self.cmyk,
            Target::Rgb => &self.rgb,
            Target::Gray => &self.gray,
        }
    }
}

/// The Device space of the raster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// DeviceCMYK, DeviceN with spot colourants.
    Cmyk,
    /// DeviceRGB.
    Rgb,
    /// DeviceGray.
    Gray,
}

impl Target {
    /// The data space of a profile of the space (ICC.1:2010, 7.2.6, bytes 16 to 19).
    fn data_space(self) -> &'static [u8; 4] {
        match self {
            Target::Cmyk => b"CMYK",
            Target::Rgb => b"RGB ",
            Target::Gray => b"GRAY",
        }
    }
}

/// Annotations on a flattenable page (T10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Annotations {
    /// Drawn ones stay annotations; a drawn transparent one gives
    /// `flatten.annotation`.
    Keep,
    /// Drawn ones are flattened into the raster and removed (P2).
    Render,
}

/// Flattening limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Run of the page interpreter (detection). `decoded` also bounds the search for the names that
    /// kept appearances take from a flattened page: one stream has that many bytes, all streams of
    /// the document together four times as many; each is read once, and again for a page where an
    /// inline image of it names another colour space entry.
    pub content: ifpdf_content::Limits,
    /// Dictionary elements per document (pairs of resource dictionaries and `/AP` states, elements
    /// when searching for places of direct dictionaries). There are six counts, each against its
    /// own `walk` limit: the elements of `/Annots`, null ones included, each counted as 4 (itself
    /// and the keys `/F`, `/AP`, `/OC`) and again for each page that shares the array; the judgement
    /// 'by presence' of the appearance streams (all together) with the items of the `/BM` arrays of
    /// shading pattern states, the neutralization walk, the search for places of direct
    /// dictionaries, the search for the names that kept appearances take from a flattened page, the
    /// names of each stream counted for each such page, the elements of the optional content arrays
    /// read for the `/OC` of the annotations. Bound: the work of the walks per document is at most 6
    /// × `walk` elements (deviation 4); in [`detect_pages`] the second and the sixth count are per
    /// page. `ifpdf_version::lower` takes the limit too, for counts of its own: the lists of the
    /// annotations it walks with their appearances, what a version without optional content writes
    /// again in the content of the document (4 for a place, 1 for each 32 bytes of new text), and
    /// the property lists that a version below 2.0 writes again (the same). In [`Limits::for_ppi`]
    /// it is 2²⁴.
    pub walk: usize,
    /// Bytes of the compressed raster per document (T16); in `ifpdf_version::lower`, by a count of
    /// its own, those of the CFF tables that replace OpenType programs. In [`Limits::for_ppi`] it is
    /// 1 GiB.
    pub bytes: u64,
    /// Pixels of the page raster (T16). In [`Limits::for_ppi`] it is as for the renderer at the
    /// same
    /// resolution (`ifpdf_render::Limits::for_ppi(ppi).pixels`).
    pub pixels: u64,
}

impl Limits {
    /// Limits at raster resolution `ppi` (T16):
    ///
    /// - `content`: `ifpdf_content::Limits::default()`;
    /// - `walk`: 2²⁴: the census of the corpus ran with this limit, no limit refusals;
    /// - `bytes`: 1 GiB: the threshold of the measurement; the largest compressed page raster of the
    ///   corpus is
    ///   18.8 MB (720 ppi);
    /// - `pixels`: the renderer limit at this resolution: the flattening refusal `flatten.limit`
    ///   happens where the renderer would refuse.
    ///
    /// The resolution is in the ticket: the limits do not depend on the machine.
    pub fn for_ppi(ppi: u32) -> Limits {
        Limits {
            content: ifpdf_content::Limits::default(),
            walk: 1 << 24,
            bytes: 1 << 30,
            pixels: ifpdf_render::Limits::for_ppi(ppi).pixels,
        }
    }
}

/// Address of an annotation: page (from 0), number in `/Annots`, object number (`None` is a direct
/// dictionary in `/Annots`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnnotRef {
    pub page: u32,
    pub index: usize,
    pub id: Option<ObjId>,
}

/// A flattened page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageReport {
    pub page: u32,
    /// Reasons by Annex Q; empty for a page from `force` without transparency.
    pub reasons: Vec<Reason>,
    pub forced: bool,
    /// Raster size, pixels (T3).
    pub width: u32,
    pub height: u32,
    pub ppi: u32,
    /// Spot colourants of the raster: DeviceN channels after the process ones (T5); empty means
    /// the Device space of the target.
    pub spots: Vec<Name>,
    /// Bytes of the compressed raster.
    pub bytes: u64,
    /// Colourants of `Flatten::unavailable` that were on the page: drawn through the alternate
    /// (P2, R5).
    pub unavailable: Vec<Name>,
    /// Drawn annotations removed at `Render` (flattened into the raster; P2, R8).
    pub rendered_annotations: Vec<AnnotRef>,
    /// Popup annotations of the removed markup, removed at `Render` (§12.5.6.14; P2, R8).
    pub rendered_popups: Vec<AnnotRef>,
}

/// Result of flattening.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Flattened pages in order.
    pub pages: Vec<PageReport>,
    /// Neutralized keys: object and key. A direct dictionary is listed under the number of its
    /// holder
    /// (the page dictionary, the `/Annots` array, the form stream).
    pub neutralized: Vec<(ObjId, Name)>,
    /// Annotations removed from `/Annots` by the neutralization (T10); those removed at
    /// `Render` are in
    /// [`PageReport`].
    pub dropped_annotations: Vec<AnnotRef>,
    /// Images of the flattening raster. The caller decides whether an image step may touch them:
    /// after a flattening to an output condition (PDF/X, PDF/A) it does not (T6), under the key
    /// `-dHaveTransparency=false` it does, as in gs.
    pub images: Vec<ObjId>,
    /// Nodes taken out of the form field tree (fields and widget kids) because their
    /// widgets were painted into the raster at `Render`, ascending (P4, D8).
    pub fields: Vec<ObjId>,
    /// `/AcroForm` left the catalog: no node of its `/Fields` stays (P4, D8).
    pub acroform_removed: bool,
    pub warnings: Vec<Warning>,
}

/// Prepared flattening (P3, R2): detection, rasters, decisions and edits are made on
/// `&Document`, all refusals are behind; writing is [`Prepared::commit`] in the caller's
/// transaction.
pub struct Prepared {
    plan: neutralize::Plan,
}

impl Prepared {
    /// Nothing to write: no key edits, no removed annotations, no rasters.
    pub fn is_empty(&self) -> bool {
        self.plan.is_empty()
    }

    /// Flattenable pages (from 0) in order: their content is replaced by a raster. The caller sets
    /// their `/LastModified` (ISO 32000-2 §7.7.3.3, Table 31); `commit` does not.
    pub fn pages(&self) -> Vec<usize> {
        self.plan.pages()
    }

    /// Result without writing.
    pub fn into_report(self) -> Report {
        self.plan.into_report()
    }

    /// Writing in the `edit` transaction: key edits, removal of annotations, rasters of the
    /// flattened
    /// pages; [`Report::images`] is filled here. Without its own `edit_pages` and without
    /// `/LastModified`. An error is a guard only (the edit place is not found): the caller's
    /// transaction is rolled back.
    pub fn commit(self, edit: &mut PageEdit<'_>) -> Result<Report, ifpdf_model::Error> {
        self.plan.commit(edit)
    }
}

/// Preparation of flattening on `&Document` (P3, R2): checking the call, detection, rendering and
/// compression of rasters, all refusals. The document does not change.
pub fn prepare(doc: &Document, flatten: &Flatten, limits: &Limits) -> Result<Prepared, Error> {
    check(doc, flatten)?;
    let plan = neutralize::prepare(doc, flatten, limits)?;
    Ok(Prepared { plan })
}

/// Prepared removal of the keys of transparency from a document without a page to flatten
/// ([`neutralize`]).
pub struct Neutralized {
    plan: neutralize::Plan,
}

impl Neutralized {
    /// Nothing to write.
    pub fn is_empty(&self) -> bool {
        self.plan.is_empty()
    }

    /// The annotations that are not drawn when printing and keep their transparent appearance.
    pub fn spared(&self) -> &[AnnotRef] {
        self.plan.spared()
    }

    /// What changes on a screen: the lines [`prepare`] gives for the same edits
    /// ([`error::ANNOTATION_VIEW`], [`error::LAYERS`]).
    pub fn warnings(&self) -> &[Warning] {
        self.plan.warnings()
    }

    /// Writes the key edits in the transaction `edit`.
    pub fn commit(self, edit: &mut PageEdit<'_>) -> Result<Report, ifpdf_model::Error> {
        self.plan.commit(edit)
    }
}

/// The key edits of [`prepare`] for a document no page of which has transparency
/// ([`Detection::transparent`]): the keys of transparency that a page, a kept annotation or
/// `/AcroForm /DR` reaches go. `detections`: those of [`detect_pages`], one for each page (another
/// number is [`error::INPUT`]). No raster and no profile, and no annotation leaves `/Annots`. An
/// error ([`error::NOT_READY`], [`error::LIMIT`]): the keys cannot all be removed; the document does not change.
pub fn neutralize(
    doc: &Document,
    detections: &[Detection],
    limits: &Limits,
) -> Result<Neutralized, Error> {
    let plan = neutralize::keys_only(doc, detections, limits)?;
    Ok(Neutralized { plan })
}

/// Flattens document transparency (without flattenable pages, neutralization only): [`prepare`],
/// then one transaction: `/LastModified` of the flattenable pages with `/PieceInfo` (ISO 32000-2
/// §7.7.3.3, Table 31) and [`Prepared::commit`]. Nothing to write: the document is not touched.
///
pub fn flatten(doc: &mut Document, flatten: &Flatten, limits: &Limits) -> Result<Report, Error> {
    let prepared = prepare(doc, flatten, limits)?;
    if prepared.is_empty() {
        return Ok(prepared.into_report());
    }
    // Numbers of `edit_pages` — from 1.
    let pages: Vec<usize> = prepared.pages().iter().map(|page| page + 1).collect();
    Ok(doc.edit_pages(|edit| {
        edit.touch_contents(&pages, &[], &EditOptions::default())?;
        prepared.commit(edit)
    })?)
}

/// Check of the call before detection.
fn check(doc: &Document, flatten: &Flatten) -> Result<(), Error> {
    if !(4..=32).contains(&flatten.max_channels) {
        return Err(Error::new(
            error::INPUT,
            format!("max_channels {} is outside 4…32", flatten.max_channels),
        ));
    }
    let count = doc.page_count();
    if let Some(page) = flatten
        .force
        .iter()
        .find(|page| usize::try_from(**page).map_or(true, |page| page >= count))
    {
        return Err(Error::new(
            error::INPUT,
            format!("page {page} (from 0) from force does not exist: {count} pages"),
        ));
    }
    if flatten.ppi == 0 {
        return Err(Error::new(error::PPI, "ppi 0"));
    }
    // ICC header (ICC.1 §7.2.6): the data space — bytes 16…20.
    let space = flatten.color.target.data_space();
    if flatten.color.output().get(16..20) != Some(&space[..]) {
        return Err(Error::new(
            error::TARGET,
            format!(
                "output P is not a {} profile",
                String::from_utf8_lossy(space).trim_end()
            ),
        ));
    }
    // P2, R5: the process plates of a CMYK target are always there; `All` and `None` are not
    // colourants (ISO 32000-2 §8.6.6.4).
    if let Some(name) = flatten.unavailable.iter().find(|name| {
        matches!(
            name.as_bytes(),
            b"Cyan" | b"Magenta" | b"Yellow" | b"Black" | b"All" | b"None"
        )
    }) {
        return Err(Error::new(
            error::INPUT,
            format!(
                "unavailable: /{} is not a spot colourant",
                String::from_utf8_lossy(name.as_bytes())
            ),
        ));
    }
    Ok(())
}

/// `Flatten::unavailable` for the render: name bytes, without repeats, sorted (P2, R5).
pub(crate) fn unavailable(flatten: &Flatten) -> Vec<Vec<u8>> {
    let names: std::collections::BTreeSet<Vec<u8>> = flatten
        .unavailable
        .iter()
        .map(|name| name.as_bytes().to_vec())
        .collect();
    names.into_iter().collect()
}
