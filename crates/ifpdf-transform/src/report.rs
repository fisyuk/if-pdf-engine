//! The result of `run`: counts by kind, removed references, warnings.
use std::fmt;

/// Streams without calls, walked lexically (T9), by kind. `hidden`: called forms whose `/BBox` has no
/// width or height, converted or named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Uncalled {
    /// Kinds of non-printing annotations.
    pub non_printing: usize,
    /// `/D`.
    pub down: usize,
    /// `/R`.
    pub rollover: usize,
    /// Unselected `/N` states.
    pub unselected: usize,
    /// Forms that the pass did not enter, but a `Do` names, or an object other than a resource
    /// dictionary refers to.
    pub unused_forms: usize,
    /// Forms under `Do` that no page shows in any state of the layers, first of all with a `/BBox`
    /// of no width or height (the content takes the state of the caller).
    pub hidden: usize,
    /// Forms that nothing paints, left out of the output (`transform.uncalled`).
    pub left_forms: usize,
    /// Images that nothing paints, left out of the output (`transform.uncalled`).
    pub left_images: usize,
}

/// Annotation entries found on page annotations; the conversion leaves them
/// untouched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnnotationEntries {
    pub da: usize,
    pub mk: usize,
    pub c: usize,
    pub ic: usize,
}

/// Transparency groups outside masks.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Groups {
    /// Effective groups ≠ the target, left by `Keep`.
    pub kept: usize,
    /// Groups with `/CS` written by `Replace`.
    pub replaced: usize,
    /// `grpopm`: DeviceCMYK under the overprint flag and `OPM 1` in a group that `Replace`
    /// makes DeviceCMYK (§11.7.4.3): the places that set a colour or paint.
    pub opm_places: Vec<String>,
    /// `grpdev`: a Device colour of the model under a CIE group of a model ≠ P that `Replace` makes
    /// Device (§11.7.2): the places.
    pub dev_places: Vec<String>,
}

/// Warning: code, text, places.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub code: String,
    pub message: String,
    pub places: Vec<String>,
}

/// Result of `run`. An empty plan gives all numbers 0.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Graphics states that lost an entry of `Plan::settings`.
    pub states: usize,
    /// Colour operators rewritten.
    pub operators: usize,
    /// Resource entries rewritten in place.
    pub resources: usize,
    /// Insertions of the initial colour after `cs`/`CS` (§8.6.8).
    pub initial_colors: usize,
    /// Paint operations under `OPM 1` with a zero with `overprint: Visible`, wrapped by setting the
    /// DeviceN of
    /// process colourants and returning `k`/`K`.
    pub devicen: usize,
    /// Colour settings written as DeviceN in place, without wrappers.
    pub devicen_settings: usize,
    /// Resource dictionaries that got a DeviceN name.
    pub devicen_dicts: usize,
    /// Copies for masks.
    pub copies: usize,
    /// `/Default*` entries removed (T2).
    pub defaults_removed: usize,
    /// Indexed space objects rewritten over the target's Device space: indirect arrays in
    /// place and direct resource entries.
    pub indexed_spaces: usize,
    /// `[/Pattern base]` objects rewritten with a base in the target's Device space.
    pub pattern_spaces: usize,
    /// Separation objects with the alternate rewritten to the target's Device space.
    pub separation_spaces: usize,
    /// DeviceN and NChannel objects with the alternate rewritten to the target's Device space
    /// or with a `/Process` of another space removed.
    pub device_n_spaces: usize,
    /// New colour space objects `/CV<n>`: a copy of a rewritten Separation or DeviceN with the tint
    /// function of another rendering intent it is painted under.
    pub space_versions: usize,
    /// `/Colorants` entries of DeviceN attributes rewritten as Separation.
    pub colorants: usize,
    /// Image XObjects with converted data.
    pub images: usize,
    /// Image XObjects whose space alone changed: Indexed, Separation, DeviceN, ICCBased = P.
    pub image_spaces: usize,
    /// Shadings whose colour was converted: new type-0 pieces.
    pub shadings: usize,
    /// Shadings whose space alone changed: Indexed, Separation, DeviceN, ICCBased = P.
    pub shading_spaces: usize,
    /// Cells (triangles, patches) of meshes without `/Function` split into four (T8).
    pub mesh_splits: usize,
    /// `copies` by kind (copy on write for the translatable region): `form`, `image`,
    /// `stream`, `shading`, `pattern`, `color space`, `dictionary`, `resources`,
    /// `object`.
    pub copy_kinds: std::collections::BTreeMap<String, usize>,
    /// New alternate functions (sampled, type 0) by `/Size`.
    pub functions: std::collections::BTreeMap<Vec<u32>, usize>,
    /// Of these, those that failed the midpoint threshold and those at the cap.
    pub functions_ceiling: usize,
    /// What the walks read; what no page shows and stays as written is in [`Report::uncalled_kept`].
    pub uncalled: Uncalled,
    /// Objects that no page shows and that are not converted in full (the second warning
    /// `transform.uncalled`).
    pub uncalled_kept: usize,
    pub annotation_entries: AnnotationEntries,
    /// Transparency groups.
    pub groups: Groups,
    /// References removed by the conversion (profiles of replaced ICCBased, the output intent with
    /// `Drop`,
    /// the Indexed table streams and the bases of the composite spaces):
    /// not 0 means the caller writes with `strip_unreachable: true`.
    pub removed_refs: usize,
    /// Warnings by code, then by text. Among them `transform.uncalled` for what no page shows and
    /// was left out or stays as written, and one for each damaged profile that a conversion read:
    /// `pdf.content` with the profile streams of the file, `render.profile` for the destination and
    /// the sources of [`crate::ColorTarget`].
    pub warnings: Vec<Warning>,
    /// The `BlackPaint` step.
    pub black: crate::black::BlackReport,
    /// The annotation step; `None` means there is no step. The `/PieceInfo` warnings of the shared
    /// `touch_contents` are in its `warnings`.
    ///
    pub annotations: Option<ifpdf_content::edit::annots::Report>,
    /// Flattening of transparency: always `Some` with `Plan::flatten`, even if nothing is
    /// flattened; the flattening warnings are in it.
    pub flatten: Option<ifpdf_flatten::Report>,
    /// The step of spot colourants to process; `None` means there is no step. The warnings of
    /// the shared `Rewrite` and `/PieceInfo` are in the shared [`Report::warnings`].
    ///
    pub inks: Option<crate::inks::Inks>,
}

impl Report {
    /// Do not write what is unreachable (`SaveOptions { strip_unreachable: true, .. }`): the
    /// conversion
    /// removed references; annotations were removed or flattened, `/AcroForm` was removed;
    /// flattening replaced the content, neutralized keys, removed annotations; a graphics state
    /// lost its halftone or function.
    ///
    pub fn strip_unreachable(&self) -> bool {
        self.removed_refs > 0
            || self.states > 0
            || self
                .annotations
                .as_ref()
                .is_some_and(|annotations| annotations.content_removed)
            || self.flatten.as_ref().is_some_and(|flatten| {
                !flatten.pages.is_empty()
                    || !flatten.neutralized.is_empty()
                    || !flatten.dropped_annotations.is_empty()
            })
    }
}

/// Counts by subtype: `Name=N` separated by commas in the order of the names.
fn by_subtype(counts: &std::collections::BTreeMap<ifpdf_model::Name, usize>) -> String {
    counts
        .iter()
        .map(|(name, count)| format!("{}={count}", String::from_utf8_lossy(name.as_bytes())))
        .collect::<Vec<_>>()
        .join(",")
}

impl fmt::Display for Report {
    /// The text, one line per number and per warning, is the same for the same input and plan.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let u = &self.uncalled;
        let a = &self.annotation_entries;
        if self.states > 0 {
            writeln!(f, "states={}", self.states)?;
        }
        writeln!(
            f,
            "operators={} resources={} initial_colors={} devicen={} copies={} defaults_removed={} removed_refs={}",
            self.operators,
            self.resources,
            self.initial_colors,
            self.devicen,
            self.copies,
            self.defaults_removed,
            self.removed_refs
        )?;
        writeln!(
            f,
            "uncalled non_printing={} down={} rollover={} unselected={} unused_forms={} hidden={} left_forms={} left_images={}",
            u.non_printing,
            u.down,
            u.rollover,
            u.unselected,
            u.unused_forms,
            u.hidden,
            u.left_forms,
            u.left_images
        )?;
        writeln!(
            f,
            "annotation_entries da={} mk={} c={} ic={}",
            a.da, a.mk, a.c, a.ic
        )?;
        if self.indexed_spaces + self.pattern_spaces + self.separation_spaces + self.device_n_spaces
            > 0
        {
            let functions: Vec<String> = self
                .functions
                .iter()
                .map(|(size, count)| {
                    let size: Vec<String> = size.iter().map(u32::to_string).collect();
                    format!("{}:{count}", size.join("x"))
                })
                .collect();
            writeln!(
                f,
                "spaces indexed={} pattern={} separation={} device_n={} colorants={} functions=[{}] functions_ceiling={}",
                self.indexed_spaces,
                self.pattern_spaces,
                self.separation_spaces,
                self.device_n_spaces,
                self.colorants,
                functions.join(" "),
                self.functions_ceiling
            )?;
        }
        if self.space_versions > 0 {
            writeln!(f, "space_versions={}", self.space_versions)?;
        }
        let g = &self.groups;
        if *g != Groups::default() {
            writeln!(
                f,
                "groups kept={} replaced={} opm={} dev={}",
                g.kept,
                g.replaced,
                g.opm_places.len(),
                g.dev_places.len()
            )?;
        }
        let b = &self.black;
        if *b != crate::black::BlackReport::default() {
            writeln!(
                f,
                "black text={}/{} vector={}/{} streams={} inserted_bytes={}",
                b.text.0, b.text.1, b.vector.0, b.vector.1, b.streams, b.inserted_bytes
            )?;
        }
        for warning in &self.warnings {
            writeln!(
                f,
                "Warning: {}: {} [{}]",
                warning.code,
                warning.message,
                warning.places.join(", ")
            )?;
        }
        if let Some(a) = &self.annotations {
            writeln!(
                f,
                "annotations kept={} stamped={} stamped_empty={} dropped={} acroform_removed={} pages={}",
                by_subtype(&a.kept),
                by_subtype(&a.stamped),
                by_subtype(&a.stamped_empty),
                by_subtype(&a.dropped),
                a.acroform_removed,
                a.pages.len()
            )?;
            for warning in &a.warnings {
                write!(f, "Warning: {}: {}", warning.code, warning.text)?;
                if let Some(id) = warning.object {
                    write!(f, " [obj {} {}]", id.num, id.r#gen)?;
                }
                writeln!(f)?;
            }
        }
        if let Some(flatten) = &self.flatten {
            writeln!(
                f,
                "flatten pages={} neutralized={} dropped_annotations={} images={}",
                flatten.pages.len(),
                flatten.neutralized.len(),
                flatten.dropped_annotations.len(),
                flatten.images.len()
            )?;
            for warning in &flatten.warnings {
                let places: Vec<String> = warning
                    .page
                    .map(|page| format!("page {}", u64::from(page) + 1))
                    .into_iter()
                    .chain(
                        warning
                            .object
                            .map(|id| format!("obj {} {}", id.num, id.r#gen)),
                    )
                    .collect();
                writeln!(
                    f,
                    "Warning: {}: {} [{}]",
                    warning.code,
                    warning.text,
                    places.join(", ")
                )?;
            }
        }
        Ok(())
    }
}
