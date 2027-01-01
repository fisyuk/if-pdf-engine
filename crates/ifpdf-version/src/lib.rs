//! The PDF version change of a whole document: the census of the features above a target version
//! ([`census`]), lowering to PDF 1.3–1.7 ([`lower`]) and raising to PDF 2.0 ([`raise_to_2`]).
//! Shared by the CLI (`pdfwrite -dCompatibilityLevel`) and `ifpdf-pdfx` (the PDF/X-1a and X-3
//! modes write PDF 1.3).
//!
//! A feature introduced after the target is converted where the engine has the conversion: below 1.4
//! transparency by `ifpdf-flatten` and JBIG2 images; below 1.5 optional content (T306), JPEG 2000 and
//! 16-bit images, predefined CMaps, and the classic layout by the full save under the cap; below 1.6 OpenType font
//! programs; below 2.0 UTF-8 text strings and streams, those of the property lists in content too. It stays when a reader of the target, ignoring it, prints
//! the same page (ISO 15930-3, D.1): with the warning [`CHANGED`], but for a newer ICC profile. Else
//! the change refuses ([`LOWER`]). Every refusal comes before any edit. Then [`ifpdf_model::Document::set_version`] makes the target the
//! header and the cap of the output (T304).
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
//! use ifpdf_version::Lower;
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let change = Lower {
//!     version: ifpdf_version::V14,
//!     flatten: None,
//! };
//! let lowered = ifpdf_version::lower(&mut doc, &change, &ifpdf_version::Limits::for_ppi(300))?;
//! for warning in &lowered.warnings {
//!     eprintln!("Warning: {}: {}", warning.code, warning.text);
//! }
//! let saved = doc.save(&SaveOptions::default())?;
//! std::fs::write("output.pdf", &*saved.bytes)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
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

mod census;
mod cmaps;
mod error;
mod fonts;
mod held;
mod images;
mod inflated;
mod layers;
mod lists;
mod pool;
mod shared;
mod strings;

pub use census::{Census, Class, Feature, Found, Place, census};
pub use error::{CHANGED, Error, LAYERS, LOWER, Warning};

use std::collections::BTreeMap;

use ifpdf_model::{Category, Document, EditOptions, ObjId, Object, Put, Resources, Version};

/// The limits of the census and of the flattening step: those of `ifpdf-flatten`; the content
/// limits of its [`ifpdf_flatten::Limits::content`] serve the optional content analysis too.
pub type Limits = ifpdf_flatten::Limits;

/// PDF 1.4: transparency (ISO 32000-2, 11).
pub const V14: Version = Version { major: 1, minor: 4 };
/// PDF 1.5: optional content, object and cross-reference streams.
pub const V15: Version = Version { major: 1, minor: 5 };
/// PDF 2.0.
pub const V20: Version = Version { major: 2, minor: 0 };
/// The lowest level the engine writes.
pub const LOWEST: Version = Version { major: 1, minor: 3 };

/// The lowering: the target version and the flattening parameters (needed when a page has
/// transparency and the target is below PDF 1.4; T314).
#[derive(Clone, Debug)]
pub struct Lower {
    pub version: Version,
    pub flatten: Option<ifpdf_flatten::Flatten>,
}

/// The optional content step (T306): counts of what changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayersReport {
    /// `/OC` marked-content spans resolved (their `BDC`/`EMC` removed), hidden or visible.
    pub spans: usize,
    /// Of them hidden: their painting removed.
    pub hidden: usize,
    /// Painting operators removed or turned into `n`, `T*`.
    pub operators: usize,
    /// Annotations removed for a hidden `/OC`.
    pub annotations: usize,
    /// Objects that lost their `/OC` key.
    pub keys: usize,
}

/// The result of [`lower`].
#[derive(Clone, Debug, PartialEq)]
pub struct Lowered {
    pub version: Version,
    /// Pages (from 1) whose content was replaced by a raster (below PDF 1.4).
    pub flattened: Vec<usize>,
    /// The optional content step; `None` — the target is PDF 1.5 or later, or the document has
    /// no optional content.
    pub layers: Option<LayersReport>,
    /// Images written under another filter or depth.
    pub images: usize,
    /// OpenType font programs written in an older form.
    pub fonts: usize,
    /// UTF-8 text strings, text streams and strings of property lists written in UTF-16BE.
    pub strings: usize,
    /// The features kept above the target (class [`Class::Keep`]).
    pub kept: Vec<Found>,
    pub warnings: Vec<Warning>,
}

/// Lowers the document to `change.version` (1.3–1.7, below [`Document::version`]): the census and
/// the preparation of every step refuse before any edit; then the keys of transparency or the
/// flattening (below 1.4), optional content (below 1.5), images, font programs, CMaps and text strings
/// are one transaction; [`Document::set_version`] is the next one. A target at or above the document version: only
/// `set_version` when it is below the header, else nothing.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
/// use ifpdf_version::Lower;
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let change = Lower {
///     version: ifpdf_version::V14,
///     flatten: None,
/// };
/// let lowered = ifpdf_version::lower(&mut doc, &change, &ifpdf_version::Limits::for_ppi(300))?;
/// for warning in &lowered.warnings {
///     eprintln!("Warning: {}: {}", warning.code, warning.text);
/// }
/// let saved = doc.save(&SaveOptions::default())?;
/// std::fs::write("output.pdf", &*saved.bytes)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn lower(doc: &mut Document, change: &Lower, limits: &Limits) -> Result<Lowered, Error> {
    lower_threads(doc, change, limits, threads())
}

/// The cores of the machine.
pub(crate) fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// [`lower`] with `threads` threads of its own steps: the result does not depend on them.
#[doc(hidden)]
pub fn lower_threads(
    doc: &mut Document,
    change: &Lower,
    limits: &Limits,
    threads: usize,
) -> Result<Lowered, Error> {
    let target = change.version;
    if target < LOWEST || target >= V20 {
        return Err(Error::new(
            LOWER,
            format!(
                "lowering to PDF {}: the engine writes PDF 1.3 to 1.7 when lowering",
                dotted(target)
            ),
        ));
    }
    let census::Survey {
        census,
        fonts,
        cmaps,
        strings,
        lists,
        detections,
        layers: mut plan,
        inflated,
    } = census::survey(doc, target, limits, threads)?;
    if let Some(found) = census
        .features
        .iter()
        .find(|found| found.class == Class::Refuse)
    {
        return Err(found.refusal(target));
    }
    let transparent = census
        .features
        .iter()
        .find(|found| found.feature == Feature::Transparency);
    let flatten = match (transparent, &change.flatten) {
        (None, _) => None,
        (Some(_), Some(flatten)) => Some(flatten),
        (Some(found), None) => {
            return Err(Error::new(
                LOWER,
                format!(
                    "lowering to PDF {}: flattening below PDF 1.4 needs a CMYK output profile (transparency on page {})",
                    dotted(target),
                    found
                        .places
                        .first()
                        .and_then(|place| place.page)
                        .unwrap_or(1)
                ),
            ));
        }
    };
    let images: BTreeMap<ObjId, String> = census
        .features
        .iter()
        .filter(|found| {
            matches!(
                found.feature,
                Feature::Jpx | Feature::Jbig2 | Feature::Image16
            )
        })
        .flat_map(|found| {
            let ids = found.places.iter().filter_map(|place| place.object);
            ids.map(|id| (id, found.feature.name()))
        })
        .collect();
    let images =
        images::plan(doc, &images, target >= V14, limits, threads, &inflated).map_err(|error| {
            Error {
                text: format!("lowering to PDF {}: {}", dotted(target), error.text),
                ..error
            }
        })?;
    let prepared = match flatten {
        Some(flatten) => {
            let prepared = ifpdf_flatten::prepare(doc, flatten, limits).map_err(|error| {
                let page = error.pages.first().map(|(page, _)| *page as usize + 1);
                Error {
                    code: LOWER.into(),
                    text: format!(
                        "lowering to PDF {}: flattening refused: {error}",
                        dotted(target)
                    ),
                    object: error.object,
                    page,
                }
            })?;
            Some(prepared)
        }
        None => None,
    };
    // Without a transparent page the keys of transparency go, or stay as they are with a line: a
    // reader of PDF 1.3 ignores them.
    let mut left = None;
    let mut keys = None;
    if target < V14 && transparent.is_none() {
        match ifpdf_flatten::neutralize(doc, &detections, limits) {
            Ok(found) => keys = Some(found),
            Err(error) => {
                left = Some(changed(
                    target,
                    &format!("the keys of transparency kept: {error}"),
                    error.object,
                ));
            }
        }
    }
    let pages: Vec<usize> = prepared
        .as_ref()
        .map(|p| p.pages().iter().map(|page| page + 1).collect())
        .unwrap_or_default();
    let resolved = plan.as_mut().map(layers::Plan::edits).unwrap_or_default();
    let (rewrite, in_lists, kept_lists) = lists.prepare(doc, resolved, &pages)?;
    let mut warnings = Vec::new();
    let mut flattened = Vec::new();
    let mut report = None;
    let has_edits = prepared.as_ref().is_some_and(|p| !p.is_empty())
        || plan.as_ref().is_some_and(|plan| !plan.is_empty())
        || keys.as_ref().is_some_and(|keys| !keys.is_empty())
        || !images.is_empty()
        || !fonts.is_empty()
        || !cmaps.is_empty()
        || !strings.is_empty()
        || !rewrite.is_empty();
    let counts = (images.len(), fonts.ids().count(), strings.len() + in_lists);
    if let Some((count, first)) = images.lost() {
        warnings.push(changed(
            target,
            &format!(
                "{} of more than 8 bits per component written with 8 bits",
                counted(count, "image")
            ),
            Some(first),
        ));
    }
    if let Some((count, first)) = images.opaque() {
        warnings.push(changed(
            target,
            &format!(
                "opacity in the data of {} not written: only a flattened page keeps it",
                counted(count, "image")
            ),
            Some(first),
        ));
    }
    warnings.extend(images.drawn().map(|(id, text)| Warning {
        code: "pdf.gs_repair",
        text: format!("lowering to PDF {}: {text}", dotted(target)),
        page: None,
        object: Some(id),
    }));
    warnings.extend(left);
    if let Some(keys) = &keys {
        warnings.extend(keys.warnings().iter().cloned().map(Warning::from));
        if let Some(first) = keys.spared().first() {
            let text = format!(
                "{} not drawn when printing kept with a transparent appearance",
                counted(keys.spared().len(), "annotation")
            );
            warnings.push(changed(target, &text, first.id));
        }
    }
    for (text, object) in kept_lists.lines() {
        warnings.push(changed(target, &text, object));
    }
    if has_edits {
        let (flat, layers) = doc.edit_pages(|edit| {
            // First: its places are paths of the document as it was read.
            if let Some(keys) = keys {
                keys.commit(edit)?;
            }
            let layers = match &plan {
                Some(plan) => Some(plan.commit(edit, &pages)?),
                None => None,
            };
            rewrite.commit(edit, &EditOptions::default(), &[], &[])?;
            let flat = match prepared {
                Some(prepared) if !prepared.is_empty() => {
                    edit.touch_contents(&pages, &[], &EditOptions::default())?;
                    Some(prepared.commit(edit)?)
                }
                _ => None,
            };
            // After the flattening: its objects keep their numbers, and what it removed from an
            // image dictionary stays removed.
            images.commit(edit)?;
            fonts.commit(edit)?;
            cmaps.commit(edit)?;
            strings.commit(edit)?;
            Ok((flat, layers))
        })?;
        if let Some(flat) = flat {
            flattened = flat
                .pages
                .iter()
                .map(|page| page.page as usize + 1)
                .collect();
            warnings.extend(flat.warnings.into_iter().map(Warning::from));
        }
        // Only a document with optional content to resolve gets the line.
        let resolved = plan.as_ref().is_some_and(|plan| !plan.is_empty());
        if let Some(layers) = layers.filter(|_| resolved) {
            warnings.push(Warning {
                code: LAYERS,
                text: format!(
                    "optional content resolved by the default configuration for PDF {}: {} spans ({} hidden), {} painting operators removed, {} annotations removed, {} /OC keys removed",
                    dotted(target),
                    layers.spans,
                    layers.hidden,
                    layers.operators,
                    layers.annotations,
                    layers.keys
                ),
                page: None,
                object: None,
            });
            report = Some(layers);
        }
    }
    if target < doc.version() || target < doc.header() {
        doc.set_version(target)?;
    }
    let kept: Vec<Found> = census
        .features
        .into_iter()
        .filter(|found| found.class == Class::Keep)
        .collect();
    // A profile newer than the target has the Device space of its `/N` for an older reader.
    for found in kept.iter().filter(|f| f.feature != Feature::IccProfile) {
        let text = format!(
            "{} kept in {}: a reader of PDF {} ignores it",
            found.feature.name(),
            counted(found.places.len(), "place"),
            dotted(target)
        );
        let first = found.places.first().and_then(|place| place.object);
        warnings.push(changed(target, &text, first));
    }
    Ok(Lowered {
        version: target,
        flattened,
        layers: report,
        images: counts.0,
        fonts: counts.1,
        strings: counts.2,
        kept,
        warnings,
    })
}

/// `1 image`, `2 images`.
fn counted(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// The warning `version.changed`: one line for a kind.
fn changed(target: Version, text: &str, object: Option<ObjId>) -> Warning {
    Warning {
        code: CHANGED,
        text: format!("lowering to PDF {}: {text}", dotted(target)),
        page: None,
        object,
    }
}

/// Raises the document to PDF 2.0 (T305): the header becomes 2.0 and nothing else changes. An
/// `ExtGState` reachable from a page with `/TR`, or with `/TR2` other than `/Default`, refuses
/// ([`LOWER`]): applying transfer functions is the open item of `-dTransferFunctionInfo=/Apply`.
pub fn raise_to_2(doc: &mut Document) -> Result<(), Error> {
    if let Some((id, key)) = transfer(doc)? {
        return Err(Error {
            code: LOWER.into(),
            text: format!(
                "raising to PDF 2.0: an ExtGState has /{key} (transfer functions are deprecated in PDF 2.0, ISO 32000-2, 8.4.5; applying them is not done)"
            ),
            object: id,
            page: None,
        });
    }
    doc.set_version(V20)?;
    Ok(())
}

/// The first `ExtGState` reachable from a page (page content, forms, patterns, Type 3 glyphs,
/// annotation appearances) with `/TR` or a `/TR2` other than `/Default`.
fn transfer(doc: &Document) -> Result<Option<(Option<ObjId>, &'static str)>, Error> {
    let mut found = None;
    layers::each_resources(doc, &mut |resources: &Resources<'_>| {
        for (_, value) in resources.entries(Category::ExtGState)?.value {
            let Some(dict) = value.dict() else {
                continue;
            };
            if dict.contains_key(b"TR") {
                found = Some((value.id(), "TR"));
                return Ok(false);
            }
            if let Some(tr2) = dict.get(b"TR2") {
                let resolved = held::end(doc, tr2)?;
                if resolved.as_ref().and_then(held::Held::name) != Some(b"Default") {
                    found = Some((value.id(), "TR2"));
                    return Ok(false);
                }
            }
        }
        Ok(true)
    })?;
    Ok(found)
}

/// A version as written in a header: `1.4`.
pub(crate) fn dotted(version: Version) -> String {
    format!("{}.{}", version.major, version.minor)
}

/// The dictionary of a value to edit: an object or the dictionary of a stream.
pub(crate) fn dict_of(put: &mut Put) -> Option<&mut ifpdf_model::Dict> {
    match put {
        Put::Object(Object::Dict(dict)) => Some(dict),
        Put::Stream { dict, .. } => Some(dict),
        Put::Object(_) => None,
    }
}
