//! Info data: one type hierarchy with `Serialize` and `JsonSchema`, `deny_unknown_fields` on
//! every struct; doc comments are the descriptions of the schema fields.
use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Serialize;

/// The data schema number: it grows with any change to the schema (R13).
pub const SCHEMA: u32 = 22;

/// A page group: pairs `[first, last]` in ascending order, numbers from 1.
pub type Pages = Vec<[u32; 2]>;

/// File information without rendering.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Data {
    /// The data schema number.
    pub schema: u32,
    pub file: FileData,
    /// The number of pages of the document (above `u32::MAX` it is `u32::MAX`); equal to the sum of
    /// the lengths of the groups `pages[].numbers`.
    pub page_count: u32,
    /// The pages whose information is not in the lists `inks`, `color_spaces`, `fonts`, `images`:
    /// the numbers of the `pages` entries with `error` (the core does not read the page, or the
    /// call limit was hit, `info.limit`). Empty means the lists are complete. Judge the
    /// completeness of the lists by `unread`, not by the report status.
    pub unread: Pages,
    /// The trailer `/Info`: the key is a name, the value is a text string or a name (`/Trapped`).
    /// Values of other types are skipped with `info.value`.
    pub document_info: BTreeMap<String, String>,
    /// The kind of the value of each read key of the trailer `/Info` (the key is as in
    /// `document_info`); `null` and unread mean there is no key; no `/Info` means empty. With no
    /// `Trapped` key, it is `Unknown` by ISO 32000-1 Table 317; there is no substitution of its
    /// own: the fact is what is in the file. PDF/X requires the name `True` or `False` (NPES PDF/X
    /// Application Notes §2.17).
    pub document_info_kinds: BTreeMap<String, ValueKind>,
    /// The catalog has `/Metadata`, a stream (XMP).
    pub xmp: bool,
    /// The properties of the XMP packet of the catalog. The values are what the file declares, not
    /// a check of conformance to a standard.
    pub metadata: MetadataData,
    /// The elements of the catalog `/OutputIntents`, in order. An `/OutputIntents` the core refuses
    /// is read as absent: empty, with a note carrying the refusal code. A page may have its own:
    /// `page_output_intents`.
    pub output_intents: Vec<IntentData>,
    /// The pages' own `/OutputIntents` (ISO 32000-2 §7.7.3.3, Table 31, and §14.11.5), equal sets
    /// grouped, by first page. The key is not inherited, and nothing of `output_intents` is mixed
    /// in: for a page in an entry its set stands in place of the document's. A page in no entry
    /// has none of its own, and `output_intents` applies to it, unless the page is in `unread` or
    /// an `info.limit` note names it among the pages whose own output intents are not listed: of
    /// those the report does not know. An array the core refuses is read as absent, with a note at
    /// the first page that names the array: later pages with the same array are in no entry and
    /// have no note. The profiles are read once for the document and the pages.
    ///
    /// The other lists do not use it: `painted` of `inks` under overprint mode 1 compares with one
    /// intent of the document, the first PDF/X one, else the first, and `trees` and the mixing
    /// hints read those of the catalog.
    pub page_output_intents: Vec<PageIntents>,
    /// The layers (`/OCProperties /OCGs`) in order; no `/OCProperties` means empty. A
    /// `/OCProperties` the core refuses is read as absent: empty, and the lists count all optional
    /// content visible; a note carries the refusal code.
    pub layers: Vec<LayerData>,
    /// The layer configuration of `/OCProperties /D` (ISO 32000-2 §8.11.4.3, Table 99) for a
    /// layer panel; `None` without `/OCProperties` (absent, null, a missing object, or read as
    /// absent under the gs reading). A `/OCProperties` the core refuses gives `Some` with
    /// `refused`. The engine applies neither the radio-button groups nor the locks when drawing:
    /// they are rules of a viewer's user interface.
    pub layer_config: Option<LayerConfig>,
    /// The alternate configurations of `/OCProperties /Configs` (ISO 32000-2 §8.11.4.2, Tables 98
    /// and 99) in order: in PDF/X-4 the variants of a job, which a viewer lists beside `/D`; `/D`
    /// itself is in `layer_config` and `layers` only. Empty without `/Configs` or `/OCProperties`
    /// and where the core refuses `/OCProperties`. An entry that cannot be read is left out with a
    /// note, a null entry without one. Ghostscript does not read them, and nothing is drawn by
    /// them.
    pub alternate_configs: Vec<AlternateConfig>,
    /// Pages: equal information is one entry with a group of numbers, taken from the first page.
    pub pages: Vec<PageData>,
    /// Inks: by kind (`spot`, `process`, `all`), then by the bytes of the name.
    pub inks: Vec<InkData>,
    /// The colour spaces of visible drawing, except Separation and DeviceN (their names are in
    /// `inks`): by family and component count. A JPEG 2000 image without `/ColorSpace` gives the
    /// space of its data (ISO 32000-2 §7.4.9): `DeviceGray`, `DeviceRGB` or `DeviceCMYK` or the
    /// `/Default*` in place of it, `Lab`, else `ICCBased`; `images` gives such an image no space.
    /// An image whose data are refused has no space and no ink, with a note.
    pub color_spaces: Vec<ColorSpaceData>,
    /// The embedded ICC profiles of the `ICCBased` spaces of `color_spaces`: of a fill, stroke,
    /// shading, image or inline image, Indexed and Pattern expanded to the base, a `/DefaultGray`,
    /// `/DefaultRGB` or `/DefaultCMYK` that replaces a device colour included; not the alternates
    /// of Separation, DeviceN and `ICCBased`, nor the `/CS` of a transparency group, nor a profile
    /// inside the data of a JPEG 2000 image, which is no object of the file. One entry per
    /// profile bytes (`profile.sha256`) and component count, whatever the objects; by
    /// `profile.description` (`null` first), then `profile.sha256`, then `components`. A profile
    /// that is not read (a decode error, an image filter) has no entry and a note. The list is
    /// complete when `unread` is empty and no `info.limit` note names the profiles of drawing.
    pub profiles: Vec<ProfileUseData>,
    /// The shown fonts: by name, object number and the other fields.
    pub fonts: Vec<FontData>,
    /// The drawn image XObjects and their masks: by object number.
    pub images: Vec<ImageData>,
    /// The raw trees of the catalog, its XMP packet, the output intents and the page `/PieceInfo`
    /// (`ifpdf_info::info_request` with `trees`); `null` otherwise.
    pub trees: Option<TreesData>,
    /// The halftones the painting operators paint with, and the inks painted under each per page
    /// (`ifpdf_info::info_request` with `screening`); `null` otherwise. The default halftone
    /// first, then by first use (page, then event order). It is the one in effect, but for a
    /// colour that is a shading pattern: `/HT` of the pattern's `/ExtGState`, else the one at the
    /// start of the pattern's parent content stream (ISO 32000-2 §8.7.4.1, Table 75). An operator
    /// that fills under one and strokes under another counts once under each. This is the reading
    /// of the standard: the engine's own 1-bit output ignores every `/HT`.
    pub screening: Option<Vec<ScreenData>>,
    /// The inks painted under each set of layers, by page (`Request::layer_inks`); `null` when
    /// not asked.
    pub layer_inks: Option<Vec<LayerInks>>,
    /// The Form XObjects the pages paint, with each placement (`Request::forms`); `null` when
    /// not asked.
    pub forms: Option<Vec<FormData>>,
    /// The features of the pages where optional content hides something, with every optional
    /// content shown (`Request::features_shown`), by first page; `null` when not asked. A page
    /// that hides nothing has no entry: `features` of its entry in `pages` is the full list. A
    /// page with `error` has no entry either: its features are not known.
    pub features_shown: Option<Vec<ShownFeatures>>,
    /// The inks by the values the paintings give them (`Request::ink_values`). Unlike the other
    /// lists on request the key is absent, not `null`, when it is not asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ink_values: Option<InkValueData>,
}

/// Which inks of a page get no ink although its content names them: a page of `inks` where an ink
/// is in `zero` paints it with zeros alone.
///
/// The process inks are told for the plates that the engine draws while DeviceCMYK and DeviceGray
/// reach them as written, and `zero` holds for no others: the output profile is also the source of
/// DeviceCMYK, with no device link, no proof and no colour keys by object; transparency is drawn;
/// no plate is made unavailable. `Request::output_profile` names that profile; without it every
/// ICCBased colour and group is taken as converted, and the answer holds for any such profile.
/// The spot inks that have a plate hold for other plates too.
///
/// An ink is empty on a page where neither it nor the ink `All` (kind `all`) is in `above` or
/// `unknown`: a painting in `All` puts ink on every plate.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InkValueData {
    /// The facts by ink: by kind and by the bytes of the name, as `inks` of the report. A process
    /// ink can be here and not there: one that is only set, or one that a blend mode or a group
    /// can put ink on. `painted` there can name an ink that is in none of the three lists of a
    /// page: it asks the profile of the first PDF/X output intent, else of the first one, not
    /// `Request::output_profile`.
    /// `above` can name a spot ink that `painted` leaves out, one that a group converts.
    pub inks: Vec<InkValue>,
    /// The facts under each set of layers, with `Request::layer_inks`; else `null`. The sets and
    /// what counts under them are those of `layer_inks`; the fact of a page under a choice of
    /// layers is the join over the sets that are on. Past the bound of items (`LAYER_ITEMS`) it is
    /// empty, and `missing_hidden` has every page.
    pub layers: Option<Vec<LayerValues>>,
    /// The spot inks that the pages set only in what an `/OC` of its own hides (a form, an image,
    /// an annotation), so that `inks` of the report has no record of them; by the bytes of the
    /// name.
    pub hidden_spots: Vec<HiddenSpot>,
    /// The pages the lists tell nothing of: those with `error` or in `unread`, and those past a
    /// bound: on the names of DeviceN spaces of over 31 in shadings and inline images of the call,
    /// or on the names that the colour spaces of the page hold.
    pub missing: Pages,
    /// The pages whose hidden content could not be read: `layers` tells nothing of them, `set` and
    /// `hidden_spots` may lack an ink.
    pub missing_hidden: Pages,
}

/// The facts of an ink. `above`, `zero` and `unknown` have no page in common; a page in none of
/// them has no visible painting that marks the ink, and no conversion that can give it.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InkValue {
    /// The name as in `inks` of the report.
    pub name: String,
    pub kind: InkKind,
    /// The pages where some visible painting gives the ink a value above zero. Its plate can still
    /// be empty: a clip, or a later painting.
    pub above: Pages,
    /// The pages where visible paintings mark the ink and every one is proved to give it zero.
    pub zero: Pages,
    /// The other pages where a visible painting marks the ink or can put ink on it: a colour that
    /// is converted, an image with samples, a blend mode or a group that turns a zero into ink. A
    /// product shows the ink as in use there.
    pub unknown: Pages,
    /// The pages whose content sets the ink, visible or hidden by a layer, painted or not: by the
    /// colour operators, the images and the shadings, whose space would mark it in a painting
    /// without overprint, and by the group and the blend mode of a painting. Not a space or an image
    /// that is only listed in the resources, nor the initial DeviceGray with nothing painted in it,
    /// nor the content of an annotation that its flags or the request leave out. `null` for a spot
    /// ink and for `All`: they have `plates` in `inks` of the report, which leaves out content that
    /// an `/OC` of its own hides.
    pub set: Option<Pages>,
}

/// The facts under one set of layers.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerValues {
    /// The layers in effect at these paintings: indexes into `layers` of the report, ascending;
    /// empty: none of them.
    pub layers: Vec<usize>,
    /// The inks, by kind and by the bytes of the name.
    pub inks: Vec<LayerValue>,
}

/// The facts of an ink under one set of layers, as of [`InkValue`], whether or not the layers
/// print.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerValue {
    /// The name as in `inks` of the report.
    pub name: String,
    pub kind: InkKind,
    /// The pages where a painting under the set gives the ink a value above zero.
    pub above: Pages,
    /// The pages where every painting under the set that marks the ink is proved to give it zero.
    pub zero: Pages,
    /// The other pages where a painting under the set marks the ink or can put ink on it.
    pub unknown: Pages,
}

/// A spot ink of hidden content alone.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HiddenSpot {
    /// The name as `inks` of the report writes names.
    pub name: String,
    /// The definitions, as `definitions` in `inks` of the report; `pages` of each are those whose
    /// hidden content sets it.
    pub definitions: Vec<InkDefData>,
}

/// The features of a page, or of pages with equal ones, with every optional content shown (ISO
/// 32000-2 §8.11.3).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShownFeatures {
    /// The page numbers.
    pub pages: Pages,
    /// The interpreter census features of all content of the page, printed and hidden, in the
    /// order of `features` in `pages`. `null` when the run that gives them failed or was not
    /// made: a note says why.
    pub features: Option<Vec<String>>,
}

/// A Form XObject the pages paint (ISO 32000-2 §8.10).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FormData {
    /// The form's object: `[number, generation]`.
    pub id: [u32; 2],
    /// `/BBox` in form space, `[left, bottom, right, top]`, normalised as the content run reads it.
    pub bbox: [f64; 4],
    /// The form dictionary has `/PieceInfo` (§14.5): its raw tree is
    /// `ifpdf_geometry::form_piece_info`.
    pub piece_info: bool,
    /// Each placement, by page, then in the order the page paints them.
    pub placements: Vec<FormPlacement>,
}

/// One painting of a form.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FormPlacement {
    /// The page, from 1.
    pub page: u32,
    /// Form space to the page's default user space: `/Matrix` × the CTM at the `Do` (§8.10.1);
    /// for an annotation's appearance stream, `/Matrix` × A (§12.5.5). For a nested form the CTM
    /// holds every enclosing placement, so its matrix composes them all.
    pub matrix: [f64; 6],
    /// The optional content in effect at the `Do`, outermost first (§8.11.3), as
    /// `ifpdf_geometry::Object::oc` gives it: the `BDC /OC` levels open, the `/OC` of every
    /// enclosing form, of the annotation and its appearance stream, and the form's own. `[]`
    /// when none.
    pub oc: Vec<FormOc>,
    /// The placement that encloses this one: the form whose content paints it and the index of
    /// that form's placement. `null` at the page: a form the page's content paints, or an
    /// annotation's appearance stream (§12.5.5). The enclosing placement is always listed, on
    /// the same page. The index is into the `placements` of the same report:
    /// `Request::forms_hidden` adds placements, so two requests may index differently.
    pub parent: Option<FormParent>,
}

/// The placement of a form that encloses another placement.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FormParent {
    /// The enclosing form's object, `[number, generation]`: the `id` of an entry of `forms`.
    pub form: [u32; 2],
    /// The index of its placement in that entry's `placements`, from 0.
    pub placement: usize,
}

/// An optional content entry in effect at a placement: a group or a membership dictionary
/// (§8.11.2).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FormOc {
    /// The dictionary's object, `[number, generation]`; `null` for a direct one.
    pub object: Option<[u32; 2]>,
    /// A membership dictionary (`/Type /OCMD`, direct or by reference); `false`: a group.
    pub membership: bool,
    /// The layers it names, as indexes into `layers`, ascending: a group itself; a membership
    /// dictionary the groups of its visibility expression (§8.11.2.2), without one those of its
    /// `/OCGs`, whatever its `/P`. A group outside the catalog's `/OCGs` (§8.11.4.2: every group
    /// "shall be included") is no layer and is not named: such a group's own entry has `[]`.
    pub layers: Vec<usize>,
    /// Content under this entry prints, as the engine draws the page: a group by its state for
    /// print, a membership dictionary by its visibility expression, without one by its `/OCGs`
    /// and `/P` (§8.11.2.2). A placement prints when every entry of its `oc` does (§8.11.2.1).
    /// `null` when it could not be read.
    pub printed: Option<bool>,
    /// The membership dictionary has a `/VE` (Table 97) other than null; a reference to null or to
    /// a missing object counts as no key (§7.3.10). `layers` and `printed` follow it when it is a
    /// visibility expression (§8.11.2.2); one that is not is passed over for `/OCGs` and `/P`.
    pub expression: bool,
}

/// The inks painted under one set of layers.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerInks {
    /// The layers in effect at these paintings: indexes into `layers`, ascending; empty: none of
    /// them.
    pub layers: Vec<usize>,
    /// The inks, by name bytes, each with the pages where it is painted under this set.
    pub inks: Vec<LayerInk>,
}

/// One ink painted under a set of layers.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerInk {
    /// In the spelling of the other names of the data.
    pub name: String,
    pub pages: Pages,
}

/// The kind of a dictionary value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ValueKind {
    /// A string.
    String,
    /// A name.
    Name,
    /// A boolean.
    Boolean,
    /// Other: a number, array, dictionary, stream.
    Other,
}

/// The XMP packet `/Metadata` of the catalog (XMP Part 1): the properties of the top
/// `rdf:Description` elements by namespace URI and local name, as an attribute or a simple element;
/// the first in document order, the text as in the file (white-space is not stripped), not longer
/// than 1 024 characters.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MetadataData {
    /// The packet is decompressed, passed the limits and parsed as XML; otherwise `false`, the
    /// values are `null`, the reason is in the note (no `/Metadata` means no note).
    pub read: bool,
    /// `GTS_PDFXVersion` of the namespace `http://www.npes.org/pdfx/ns/id/` (`pdfxid`): a claim of
    /// the PDF/X part, not conformance.
    pub gts_pdfx_version: Option<String>,
    /// `Trapped` of the namespace `http://ns.adobe.com/pdf/1.3/` (`pdf:Trapped`).
    pub trapped: Option<String>,
}

/// The file.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileData {
    /// The length of the file as given: any bytes before `%PDF-` count.
    pub bytes: u64,
    /// SHA-256 of the file as given, the same bytes, lower-case hex; the value of
    /// `Request::file_sha256`, unchecked, when the host gives one.
    pub sha256: String,
    /// The header version, `"1.7"`.
    pub header: String,
    /// The effective version: the greater of the header and the catalog `/Version`.
    pub version: String,
    /// The catalog `/Version` if it is a name 'digits.digits'.
    pub catalog_version: Option<String>,
    /// The trailer `/ID`: two strings, lower-case hex; `null` if it is not an array of two strings.
    pub id: Option<[String; 2]>,
    /// The distinct repair codes `pdf.repair_*` that `info` received (opening, document, page and
    /// `/Contents` reads), in ascending order; `[]` means the input was not repaired.
    /// There is no count and no set of kinds.
    pub repairs: Vec<String>,
}

/// The pages that have one set of output intents of their own.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageIntents {
    /// The page numbers.
    pub pages: Pages,
    /// The elements of the page's `/OutputIntents`, in order; never empty.
    pub output_intents: Vec<IntentData>,
}

/// Output intent.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IntentData {
    /// `/S`.
    pub subtype: Option<String>,
    /// `/OutputConditionIdentifier`.
    pub condition_identifier: Option<String>,
    /// `/OutputCondition`.
    pub condition: Option<String>,
    /// `/N` of the `/DestOutputProfile` stream.
    pub profile_components: Option<u32>,
    /// `/RegistryName`, a text string (the URI of the printing condition registry).
    pub registry_name: Option<String>,
    /// `/Info`, a text string.
    pub info: Option<String>,
    /// The key `/DestOutputProfileRef` is present (a reference to an external profile, PDF/X-4p);
    /// its content is not read.
    pub profile_ref: bool,
    /// The embedded profile `/DestOutputProfile`: no key, a decompression error or the profile
    /// count limit gives `null`.
    pub profile: Option<ProfileData>,
}

/// The ICC profile of the output intent: the decompressed bytes, the header (ICC.1:2022 §7.2) and
/// the description.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileData {
    /// The length of the decompressed bytes.
    pub bytes: u64,
    /// SHA-256 of the decompressed bytes, lower-case hex.
    pub sha256: String,
    /// The version `"M.m.b"`: byte 8 is M, byte 9 is m and b by nibble. A profile shorter than the
    /// header (128 bytes) gives `null` for all header fields.
    pub version: Option<String>,
    /// The class (bytes 12–15): a signature of printable ASCII as text without trailing spaces,
    /// otherwise `"0x"` and 8 hex digits.
    pub class: Option<String>,
    /// The data space (bytes 16–19), as `class`.
    pub space: Option<String>,
    /// The profile connection space, PCS (bytes 20–23), as `class`.
    pub pcs: Option<String>,
    /// Bytes 84–99 as is, lower-case hex; all zeros give `null`. The Profile ID (MD5) exists only
    /// in ICC v4 (ICC.1:2022 §7.2.18); in v2 these bytes are reserved (ICC.1:2001-04, Table 9), and
    /// some programs fill them.
    pub id: Option<String>,
    /// The description is the first `desc` tag: ASCII (`desc`, ICC v2) or the first `mluc` record
    /// (ICC v4); not longer than 1 024 characters.
    pub description: Option<String>,
}

/// The layer state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum State {
    On,
    Off,
}

/// A layer (OCG).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerData {
    /// The object number and generation of the OCG: the key of a caller's layer state in the
    /// render.
    pub id: [u32; 2],
    /// `/Name` as text.
    pub name: Option<String>,
    /// The default state: `/D` and the standard (§8.11.4.5), without `/AS`.
    pub default: State,
    /// The state when printing: `/D` by the standard, then its `/AS` as Ghostscript applies it.
    pub print: State,
    /// `print` is a state written in the `/Usage` of the layer that a dictionary of the `/AS` of
    /// `/D` for a print applies (§8.11.4.4), also where it is the default one. A host that prints
    /// takes `print` where this is true or `print` differs from `default`, else the state its user
    /// has now. False for a layer that is on for want of `/PrintState`, as Ghostscript has it. In
    /// data read for the screen it speaks of `/View` and `/ViewState`, as `print` does.
    pub print_set: bool,
    /// The OCG is in `/Locked` of `/D`: a viewer does not let its user change the state.
    pub locked: bool,
    /// The state of the OCG affects visibility as the engine draws: false when its `/Intent` is
    /// valid and lacks `View` while the `/Intent` of `/D` is absent or `View` (§8.11.2.3). Under
    /// any other intent of `/D` every layer counts, as Ghostscript draws.
    pub counts: bool,
    /// The processing step of the layer (ISO 19593-1:2018 §6.2, Tables 1 and 2): `/GTS_Metadata`
    /// of the OCG as the file writes it; `null` without it or when it is broken (a note).
    pub processing_step: Option<ProcessingStepData>,
}

/// A processing step (ISO 19593-1:2018 §6.2, Table 2). The values are as written: not checked
/// against the predefined lists of the standard, nor as second-class names.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessingStepData {
    /// `/GTS_ProcStepsGroup`, a name in the spelling of the other names of the data.
    pub group: String,
    /// `/GTS_ProcStepsType`, the same spelling; `null` without it or when it is not a name.
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

/// The layer configuration `/D` of `/OCProperties` (ISO 32000-2 §8.11.4.3, Table 99). The elements
/// of `/Order`, `/RBGroups` and `/Locked` that are not layers of `layers` are skipped with a
/// `pdf.oc` note.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerConfig {
    /// `/Name` of `/D` as text.
    pub name: Option<String>,
    /// `/Order`, the tree listed in pre-order with levels: an entry's children are the entries
    /// that follow it with level + 1, up to the next entry whose level is at most its own.
    pub order: Vec<OrderEntry>,
    /// `/RBGroups`: the radio-button groups in order, each a set of indices into `layers`. An
    /// empty group, or one none of whose elements is a layer, is not listed.
    pub rb_groups: Vec<Vec<usize>>,
    /// The refusal of `/OCProperties` by the core: then `order` and `rb_groups` are empty.
    pub refused: Option<RefusalData>,
}

/// An alternate configuration: an entry of `/OCProperties /Configs`, read by ISO 32000-2 Table 99.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlternateConfig {
    /// The place in `/Configs`, from 0: an entry left out leaves a gap.
    pub index: usize,
    /// `/Name` as text.
    pub name: Option<String>,
    /// `/Order`, as in `LayerConfig`; without the key that of `/D`.
    pub order: Vec<OrderEntry>,
    /// `/RBGroups`, as in `LayerConfig`; without the key those of `/D`.
    pub rb_groups: Vec<Vec<usize>>,
    /// The names of `/Intent`, sorted, each once, in the spelling of the other names; `View`
    /// without the key, none for an empty array, under which no layer has an effect. With the
    /// states of `layers` they are the choice of the render for this configuration.
    pub intents: Vec<String>,
    /// The layers under this configuration: one element per element of `layers` of the data, in
    /// that order.
    pub layers: Vec<AlternateLayer>,
}

/// A layer under an alternate configuration.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlternateLayer {
    /// The state without `/AS`: by `/BaseState`, `/ON` and `/OFF` of the entry; with `/BaseState`
    /// `/Unchanged`, over the state of `/D`.
    pub default: State,
    /// The state in print: `default` with the `/AS` of the entry for `/Print`, applied by the
    /// standard (§8.11.4.4). A layer without `/PrintState` keeps its state, where `LayerData` has
    /// it on, as Ghostscript does: one dictionary can print differently as `/D` and as an
    /// alternate. Of the categories of `/Category` `/Print`, `/View` and `/Export` are evaluated: the
    /// layer is on when every state it has for them is; another one gets a `pdf.oc` note.
    pub print: State,
    /// `print` is by such a state, as in `LayerData`.
    pub print_set: bool,
    /// The state of the layer affects visibility under `intents` (§8.11.2.3): one of the intents of
    /// the layer is among them, or its `/Intent` cannot be read. `LayerData` answers for `/D`, whose
    /// rule takes a second-class name, or a name by reference, as no intent.
    pub counts: bool,
    /// The layer is in `/Locked` of the entry; the locks of `/D` do not apply.
    pub locked: bool,
    /// `/BaseState` `/Unchanged` leaves the layer alone, as it is in neither `/ON` nor `/OFF`: a
    /// viewer that applies the entry over the states its user has set keeps the user's state.
    pub unchanged: bool,
}

/// An entry of `/Order`: exactly one of `layer` and `label` is set.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OrderEntry {
    /// The nesting level: 0 for the elements of `/Order` itself.
    pub level: u32,
    /// A layer: an index into `layers`.
    pub layer: Option<usize>,
    /// A label: the text string that opens a nested array of `/Order`, as text.
    pub label: Option<String>,
}

/// A refusal by the core: its code and message.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RefusalData {
    /// The machine code, such as `pdf.malformed`.
    pub code: String,
    /// The message.
    pub text: String,
}

/// The box name.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
pub enum BoxName {
    MediaBox,
    CropBox,
    BleedBox,
    TrimBox,
    ArtBox,
}

/// The effective boxes `[left, bottom, right, top]` in user space, without `/UserUnit` and
/// rotation; everything except MediaBox is clamped to MediaBox.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boxes {
    pub media: [f64; 4],
    pub crop: [f64; 4],
    pub bleed: [f64; 4],
    pub trim: [f64; 4],
    pub art: [f64; 4],
}

/// The given page boxes as in the file `[left, bottom, right, top]`; a box that is not given is
/// `null`.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclaredBoxes {
    /// CropBox: its own or inherited.
    pub crop: Option<[f64; 4]>,
    pub bleed: Option<[f64; 4]>,
    pub trim: Option<[f64; 4]>,
    pub art: Option<[f64; 4]>,
}

/// The annotations of one subtype on the page.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnnotationCount {
    pub count: u32,
    /// Printed by the Ghostscript rule (`Annotation::printed`).
    pub printed: u32,
}

/// A page read error: the page is not part of the document lists.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageError {
    pub code: String,
    pub text: String,
}

/// A page or a group of pages with equal information; what was not read is `null`.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageData {
    /// The page numbers.
    pub numbers: Pages,
    /// The effective CropBox × `/UserUnit`, with the sides swapped at 90 and 270; `null` if not
    /// finite.
    pub size: Option<[f64; 2]>,
    /// `/Rotate`: 0, 90, 180 or 270.
    pub rotate: Option<u16>,
    pub user_unit: Option<f64>,
    pub boxes: Option<Boxes>,
    /// The given boxes: MediaBox always, CropBox its own or inherited.
    pub declared: Option<Vec<BoxName>>,
    /// The given boxes as in the file: corners in ascending order, not clamped to MediaBox, without
    /// `/UserUnit` and rotation. MediaBox is `boxes.media`.
    pub declared_boxes: Option<DeclaredBoxes>,
    /// Annotations by subtype. An entry of `/Annots` whose required `/Subtype` is absent or not a
    /// name (ISO 32000-2 Table 166) is not counted: a note says so.
    pub annotations: Option<BTreeMap<String, AnnotationCount>>,
    /// There is transparent drawing: a form group, a soft mask, an image mask, alpha, a blend mode,
    /// an annotation opacity. The page group itself does not count.
    pub transparency: Option<bool>,
    /// An ExtGState with overprint (`/OP`, `/op`) was executed.
    pub overprint: Option<bool>,
    /// The interpreter census features, in order. `annotation_synth`: something of a printed
    /// annotation without `/AP` is not drawn, by a render neither; what the engine draws of such
    /// an annotation is in the inks, spaces, fonts and halftones of the page instead. With
    /// `Request::annotations_as_written`: the page has such an annotation, and nothing of it is
    /// listed.
    pub features: Option<Vec<String>>,
    pub error: Option<PageError>,
}

/// The ink kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum InkKind {
    /// A spot ink.
    Spot,
    /// `Cyan`, `Magenta`, `Yellow`, `Black`: named by a Separation or DeviceN, or implied by the
    /// process colour model for a device or CIE-based space (ISO 32000-2 §8.6.7).
    Process,
    /// Separation `All` or a DeviceN of a single `All`.
    All,
}

/// An ink.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InkData {
    pub name: String,
    pub kind: InkKind,
    /// The pages where the ink has a `separate` plate with `annotations: print` (`tiffsep`): the
    /// space is set, not necessarily drawn: `cs` without drawing and in a hidden `BDC` also give a
    /// plate. For `process` it is `null`: process plates always exist.
    pub plates: Option<Pages>,
    /// The pages with visible drawing that marks this ink: not under a switched-off layer, not in
    /// a soft mask group, not in a Type 3 glyph shown in `Tr 3`/`Tr 7`. A Separation or DeviceN
    /// marks the inks it names; DeviceGray marks `Black` (ISO 32000-2 §10.4.2.3); any other device
    /// or CIE-based space marks the four process inks, except that with overprint on and
    /// overprint mode 1 a zero component of a DeviceCMYK or CalCMYK current colour (a path, text
    /// or a stencil mask) is not marked (§8.6.7). An ICCBased current colour with 4 components whose
    /// profile equals the `/DestOutputProfile` of the output intent takes the same rule
    /// (§8.6.5.7): of the first with `/S /GTS_PDFX` (ISO 15930-7, 6.4.2.1), else of the first one.
    /// Overprint mode does not apply to images and shadings (§8.6.7).
    ///
    /// In a page group, or an isolated group of a form, whose colour space is not DeviceCMYK,
    /// CalCMYK or ICCBased with that profile, a painting is converted (§11.7.2, §11.7.3): it marks
    /// the four process inks, or `Black` alone where the outermost such group is DeviceGray, and
    /// no spot ink that shares a DeviceN with a process ink, unless the innermost group is CMYK.
    /// One in spot inks alone, or in `All`, marks these there too.
    ///
    /// A painting under a blend mode that does not keep white (§11.7.4.2), its own or that of a
    /// group around it, marks the four process inks beside its own; where the outermost converting
    /// group is DeviceGray and the mode is inside it, `Black` alone. An ink named here can have an
    /// empty plate.
    pub painted: Option<Pages>,
    /// The pages where a spot ink is dropped: a colourant of a DeviceN that names `All`, or a
    /// colourant of a colour space written in an inline image (ISO 32000-2 8.9.7), beyond the
    /// Ghostscript plate capacity. Any other spot ink beyond that capacity gets a plate.
    pub dropped: Option<Pages>,
    /// The plate order of the document: `Cyan` 1, `Magenta` 2, `Yellow` 3,
    /// `Black` 4; spot inks from 5 by first registration, page by page (within a page, in
    /// registration order); spot inks without a registration (only `dropped` or `painted`) after
    /// them, by the bytes of the name; `All` last. The `inks` array is sorted by kind and name:
    /// only this field gives the order.
    pub order: u32,
    /// The distinct ink definitions of every space the pages set with this ink, painted with or
    /// not, in order of first registration page by page; within a page the first registration,
    /// then the further ones in the order the page sets them. Equal ones are by value (references
    /// resolved, streams by decompressed data, numbers to 4 decimals). Empty for `process` and
    /// `all`.
    ///
    /// Entries of different `source` are not a conflict by themselves: a Separation X beside a
    /// DeviceN [X Y] is ordinary production and always gives two entries, for a component is
    /// defined by the whole DeviceN function. A conflict in the sense of ISO 15930-7, 6.4.3.4 and
    /// ISO 19005-2, 6.2.4.4 is two entries that are both `separation` or `colorants`.
    ///
    /// Not listed: the spaces of soft mask groups, which register no ink; a further `/Colorants`
    /// entry that holds a resource name inside it (ISO 32000-2, 8.6.3 has the space given
    /// directly); what is past the bounds a note `info.limit` names, among them 256 distinct
    /// definitions of one ink on a page. The first registration of a page is always listed.
    pub definitions: Vec<InkDefData>,
    /// The mixing hints that reach this ink (ISO 32000-2 §8.6.6.5, Tables 70 and 72; §14.11.5,
    /// Table 401), from the `/MixingHints` of the output intents and of the DeviceN and NChannel
    /// spaces installed on the pages, in a file of any version. Distinct entries by value: those
    /// with an output intent first (by the lowest intent index), then the others by first page.
    /// Empty for `all`.
    pub mixing: Vec<MixingData>,
}

/// The mixing hints of one or more sources for one ink.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MixingData {
    /// The indices (from 0) into `output_intents` of the intents giving these hints; an output
    /// intent's hints apply to every ink of the document.
    pub intents: Vec<u32>,
    /// The colorant names of the DeviceN spaces giving these hints, distinct, in first
    /// registration order; such a space's hints reach the inks it names.
    pub spaces: Vec<Vec<String>>,
    /// The registration pages of those spaces (hidden content included, as `plates`).
    pub pages: Pages,
    /// `/Solidities`; `null` without `/Solidities` in the source, or for a malformed value.
    pub solidity: Option<Solidity>,
    /// The whole `/PrintingOrder` array as names (at most 256); `null` without it or when it is
    /// not an array.
    pub printing_order: Option<Vec<String>>,
    /// The index from 0 of this ink in `printing_order`; `null` when it is not listed.
    pub position: Option<u32>,
    /// `/DotGain`; `null` without an entry reaching this ink.
    pub dot_gain: Option<DotGain>,
}

/// A solidity (ISO 32000-2 Table 72): the value as in the file, not clamped.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Solidity {
    pub value: f64,
    pub from: HintFrom,
}

/// A dot gain function (ISO 32000-2 Table 72).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DotGain {
    pub from: HintFrom,
    /// The 256 values of the function at i/255, i = 0…255, rounded to 4 decimals, not clamped;
    /// `null` without the sampling hook in the call or when the hook gives none (not a 1 → 1
    /// function, a parse error, the decompression budget).
    pub samples: Option<Vec<f64>>,
}

/// Which entry of a hint dictionary gives the value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum HintFrom {
    /// The ink's own key.
    Ink,
    /// The `/Default` key.
    Default,
    /// No key: a `/Solidities` with neither the ink nor `/Default` gives 0.0 by Table 72, which
    /// lets interactive processors use other values.
    Unspecified,
}

/// The raw trees of the document (`ifpdf_info::info_request` with `trees`).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TreesData {
    /// The catalog. The values of the keys of ISO 32000-2 Table 29 (the document's structure,
    /// `PieceInfo` excepted) are not followed through references.
    pub catalog: crate::tree::Tree,
    /// The decoded XMP packet of the catalog `/Metadata` (hex); `null` without it or when it is not
    /// decoded. A property the report does not give is read with `ifpdf_xmp::parse` and
    /// `Packet::get`: `part` and `conformance` of the namespace
    /// `http://www.aiim.org/pdfa/ns/id/` are the PDF/A claim. It is what the file declares, not a
    /// check of it.
    #[schemars(with = "Option<String>")]
    #[serde(serialize_with = "hex_option")]
    pub xmp: Option<Vec<u8>>,
    /// Each output intent dictionary, in the order and count of `output_intents`.
    pub output_intents: Vec<crate::tree::Tree>,
    /// The pages' own `/PieceInfo` (ISO 32000-2 §14.5), equal trees grouped, by first page.
    pub piece_info: Vec<PieceInfoData>,
}

fn hex_option<S: serde::Serializer>(
    bytes: &Option<Vec<u8>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match bytes {
        Some(bytes) => serializer.serialize_str(&crate::text::hex(bytes)),
        None => serializer.serialize_none(),
    }
}

/// The pages that have one `/PieceInfo` tree.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PieceInfoData {
    pub pages: Pages,
    pub tree: crate::tree::Tree,
}

/// One halftone painting operators paint with (ISO 32000-2 §10.6.5).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenData {
    pub halftone: HalftoneData,
    /// The indirect objects (`"N G"`) holding this value.
    pub objects: Vec<String>,
    /// The halftone's raw tree; `null` for the default halftone.
    pub tree: Option<crate::tree::Tree>,
    /// The pages where something is painted under this halftone, by page.
    pub pages: Vec<ScreenPage>,
}

/// The standard entries of a halftone (Tables 127, 128, 132), read without failing the page: a
/// wrong type is `null` with a note.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HalftoneData {
    /// No `/HT` set, or `/HT /Default`: the device's halftone at the start of the page.
    pub default: bool,
    /// `/HalftoneType`.
    pub halftone_type: Option<u32>,
    /// Type 1 `/Frequency`.
    pub frequency: Option<f64>,
    /// Type 1 `/Angle`.
    pub angle: Option<f64>,
    /// Type 1 `/SpotFunction`.
    pub spot_function: Option<SpotFunction>,
    /// Type 1 `/TransferFunction`.
    pub transfer: Option<Transfer>,
    /// Type 5: one per colorant key, `Default` included, sorted by name bytes.
    pub components: Vec<ComponentData>,
}

/// A colorant of a type 5 halftone.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComponentData {
    pub colorant: String,
    pub halftone: ComponentHalftone,
}

/// The halftone of a type 5 colorant: the fields of a type 1, or the type alone.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComponentHalftone {
    pub halftone_type: Option<u32>,
    pub frequency: Option<f64>,
    pub angle: Option<f64>,
    pub spot_function: Option<SpotFunction>,
    pub transfer: Option<Transfer>,
}

/// A type 1 `/SpotFunction` by form.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SpotFunction {
    /// A predefined spot function name.
    Name(String),
    /// An array of names (PDF 2.0): the first one known to the device is used.
    Names(Vec<String>),
    /// A function dictionary or stream.
    Function,
}

/// A `/TransferFunction` by form.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Transfer {
    /// The name `Identity`.
    Identity,
    /// A function.
    Function,
}

/// One page under a halftone.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenPage {
    pub page: u32,
    /// The inks painted under the halftone on this page, by name bytes: Separation and DeviceN
    /// names, `Black` for a space whose final base is DeviceGray (ISO 32000-2 §10.4.2.3), the four
    /// process inks for any other space, less the zero components that overprint mode 1 leaves
    /// unmarked, by the rule of the ink's `painted` (§8.6.7, §8.6.5.7).
    pub inks: Vec<InkScreen>,
    /// The placement of the painted objects (`Screening::Boxes`); `null` otherwise.
    pub placed: Option<Placed>,
}

/// An ink painted under a halftone.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InkScreen {
    pub name: String,
    /// For a type 5 halftone, the key that screens the ink: its own name, else `Default`; `null`
    /// when neither exists, and for the other types (one screen for all colorants).
    pub component: Option<String>,
}

/// The painted objects of a page under a halftone, in the page's default user space (the space of
/// `pages[].boxes`).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Placed {
    /// The painting events (a tiling-pattern operator is one).
    pub count: u32,
    /// The union of `boxes`; `null` when no box.
    pub bounds: Option<[f64; 4]>,
    /// The first 1024 boxes `[left, bottom, right, top]` in event order, each clipped and rounded
    /// outward to 1/1000; a glyph box is the font's `/FontBBox`, else an estimate. An event
    /// clipped away has no box. `count` greater than the length tells a cut.
    pub boxes: Vec<[f64; 4]>,
}

/// Where the ink definition comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DefSource {
    /// A Separation with this name (including the base of an Indexed and a Pattern).
    Separation,
    /// A DeviceN component without a `/Colorants` entry: the DeviceN function with a unit vector.
    Devicen,
    /// A `/Colorants` entry of a DeviceN or NChannel (the Separation of this ink).
    Colorants,
}

/// An ink definition: the alternate colour space and the tint function.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InkDefData {
    pub source: DefSource,
    /// The family of the alternate colour space, as `color_spaces[].family`.
    pub alternate: String,
    /// The component count of the alternate colour space.
    pub components: u32,
    /// The type of the tint function (`/FunctionType` 0, 2, 3, 4); `null` if it is not a function
    /// or was not parsed.
    pub function: Option<u32>,
    /// CMYK at tint 1 (for `devicen` the unit vector of the component), four numbers 0…1 to 4
    /// decimal places: only for the alternates `DeviceCMYK` (the function values clamped to [0, 1])
    /// and `DeviceGray` (C = M = Y = 0, K = 1 − g, ISO 32000-1 §10.3.3). For other alternates (the
    /// answer depends on the profile), on a function error and without a function evaluator in the
    /// operation it is `null`.
    pub equivalent: Option<[f64; 4]>,
    /// The pages that set a space with this definition. The pages of two definitions of one ink
    /// may overlap: such a page defines the ink both ways.
    pub pages: Pages,
}

/// Where the drawing happens.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Context {
    /// The page content.
    Page,
    /// The kind of a printed annotation.
    Annotation,
    /// A soft mask group.
    Smask,
}

/// A colour space of visible drawing.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ColorSpaceData {
    /// The family: Indexed and Pattern are expanded to the base or the shading space.
    pub family: String,
    /// The component count; `/N` for ICCBased.
    pub components: u32,
    pub contexts: Vec<Context>,
    pub pages: Pages,
}

/// An embedded ICC profile of an `ICCBased` colour space of visible drawing.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileUseData {
    /// The profile's stream, the object `"N G"`. Several streams of equal bytes are one entry: the
    /// lowest object number of the first page that draws with the profile.
    pub object: Option<String>,
    /// The profile, as `output_intents[].profile` reads it.
    pub profile: ProfileData,
    /// The component count the drawing reads the space with: `components` of its `ICCBased` entry
    /// of `color_spaces`.
    pub components: u32,
    /// Where the drawing with the profile happens.
    pub contexts: Vec<Context>,
    /// The pages that draw with the profile.
    pub pages: Pages,
}

/// A shown font.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontData {
    /// The object `"N G"`; a direct dictionary gives `null`.
    pub object: Option<String>,
    /// `/BaseFont`, for Type 3 `/Name`.
    pub name: Option<String>,
    /// `/Subtype`.
    pub subtype: Option<String>,
    /// The `/Subtype` of the Type0 descendant.
    pub descendant: Option<String>,
    /// The Type0 CMap: the name of a predefined one (as in `/Encoding`,
    /// including an unknown one), `Identity-H`, `Identity-V` or `stream` for a CMap stream. `null`
    /// for simple fonts.
    pub cmap: Option<String>,
    /// The program in the descriptor (for Type0, of the descendant): `Type1` (`FontFile`),
    /// `TrueType` (`FontFile2`) or the `/Subtype` of `FontFile3`.
    pub program: Option<String>,
    /// The program is embedded; always for Type 3.
    pub embedded: bool,
    /// The name has a subset tag: six capital Latin letters and `+` (§9.6.4).
    pub subset: bool,
    /// The engine substitution file for a font that is not embedded, the same choice as the render
    /// makes: for a simple one by the name of the map or by the descriptor flags, for exactly
    /// `Symbol` and `ZapfDingbats` `PDFESymbol-Regular.pfa` and `PDFEDingbats-Regular.pfa`, for
    /// Type0 with a descendant that is not embedded `PDFECJKSans-Regular.ttf`. `null` for an
    /// embedded font, Type 3 and Type0 with an unknown CMap.
    pub substitute: Option<String>,
    pub contexts: Vec<Context>,
    pub pages: Pages,
}

/// The role of an image object.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// A drawn image.
    Image,
    /// The `/SMask` of a drawn image.
    Smask,
    /// The `/Mask` stream of a drawn image.
    Mask,
}

/// The image colour space.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpaceData {
    /// The top-level family; for a mask, the name or the first element of the `/ColorSpace` array.
    pub family: String,
    /// The component count; for a mask, only the `/N` of ICCBased.
    pub components: Option<u32>,
    /// The Separation and DeviceN names, including through an Indexed base.
    pub colorants: Vec<String>,
}

/// An image XObject.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageData {
    /// The object `"N G"`.
    pub object: String,
    pub roles: Vec<Role>,
    /// `/Width`, an integer from the dictionary.
    pub width: Option<u32>,
    /// `/Height`, an integer from the dictionary.
    pub height: Option<u32>,
    /// `/BitsPerComponent`.
    pub bits: Option<u32>,
    /// The colour space; a stencil mask and JPX without `/ColorSpace` give `null`.
    pub space: Option<SpaceData>,
    /// `/ImageMask true`.
    pub image_mask: bool,
    pub contexts: Vec<Context>,
    pub pages: Pages,
}
