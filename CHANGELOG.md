# Changelog

All notable changes to ifPDF Engine are written down in this file. The format follows
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/), with one difference: a
version that is not published yet is headed `Unreleased`, and its date is set when it is
published.

## Versioning

Versions follow [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html). The
public interface is the command line of `ifpdf` (subcommands, devices, switches,
exit codes and the diagnostic codes of [Diagnostic codes](docs/guide/codes.md)) and the
public API of the library crates. While the major version is 0, anything may change at
any time (Semantic Versioning, item 4).

## [0.5.0] - 2026-12-20

The engine serves a viewer: the painted geometry, the text, the forms, the layers and the
inks of a page without drawing it, records of what a drawn page leaves out, and previews of
windows at a deep zoom that cost what the window holds, cancel within a fraction of a second
and keep less memory. A page no longer stops where the standard allows an object the engine
does not draw yet, nor, outside `-dPDFSTOPONERROR`, where Ghostscript repairs its content:
the object is left out with a record and the rest of the page is drawn. Capabilities that no
path of the command line uses (creating PDF, editing output intents, the parts edit, page
tree edits, a page as a form) leave the engine; what every kept path writes and prints stays
byte for byte. The library API changes in ways that break code built on 0.4.0 (see
"Changed" and "Removed"). Each difference from Ghostscript is in
[Ghostscript compatibility](docs/guide/compatibility.md), the codes in
[Diagnostic codes](docs/guide/codes.md), the new library calls in
[Using the engine as a library](docs/guide/embedding.md), the records in
[Objects a page leaves out](docs/guide/omitted.md).

### Added

- The crate `ifpdf-geometry`: the painted geometry of a page without drawing it, in default
  user space. `PageGeometry::ink` gives the paths painted in one ink (fills, strokes as
  outlines, text, images and shadings named apart); `PageGeometry::edges` gives the edges of
  what is painted near a point or in a region, within a work budget (an answer or "gave
  up"); `piece_info` gives the raw `/PieceInfo` tree of a page and the paths of its forms
  (ISO 32000-2, 14.5). Bounded and cancelable
  ([Painted geometry](docs/guide/embedding.md#painted-geometry)).
- The crate `ifpdf-text`: `page_text` lists the text of a page without drawing it: fonts and
  substitutes, effective sizes in points, the box and Unicode of each glyph, letter heights
  ([The text of a page](docs/guide/embedding.md#the-text-of-a-page)).
- The records of what a drawn page leaves out (`Rendered::omitted`, `Omissions`, `Omitted`,
  `Painted`, `REASONS` in `ifpdf-render`, `ifpdf-model` and `ifpdf-preview`): one record per
  object left out wholly or in part, with its reason, clause, warning, bounds, object and
  operator offset; the same set along the resolution, k, window, threads, bands, passes and
  the kept store, but for the four exceptions of the contract (`matrix`, `draft` records in
  cells and glyphs, bounds inside a `/FixedPrint` appearance, a colour refused inside a cell
  no tile ran; [Objects a page leaves out](docs/guide/omitted.md)). On the command line a
  `render.omitted` warning per page with records and the own switch `-sifPDFOmitted=<file>`
  (JSON Lines, one line per page, [schema](docs/guide/omitted-schema.json)), created empty at
  the start of every run. Ghostscript has no such report.
- `ifpdf_content::Sink::takes_records` (default `false`): a sink that answers `true` gets the
  records-only entry of a tiling cell it ran for no tile.
- `Options::image_filter` (`ImageFilter`) in `ifpdf-render` and `ifpdf-separate`: with
  `ImageFilter::Off` images and stencil masks are drawn without the `/Interpolate` filter,
  each pixel taking one sample.
- Plates for a viewer that hides inks: `ifpdf_preview::preview_plates_max_k` renders the
  plates of a region before they are blended, `compose` blends the plates shown and
  `SrgbLink::convert` takes them to sRGB with one link built once, so an ink change needs no
  new render; with every plate shown the bytes are those of `preview_max_k`.
  `SrgbLink::from_lab` and `to_lab` take a colour between Lab D50 and the same sRGB.
- Page images by rows: `ifpdf_preview::proof_rows_max_k` and `device_rows_max_k` hand the
  image of `proof_image_max_k` and `device_max_k` to an `ImageRows` consumer row by row,
  without the whole image; `PngRows` writes a PNG file that way. `png16m`, `pngalpha`,
  `png16malpha` and `pnggray` without downscaling, screening or 1-bit output write through
  it.
- File information for a viewer, in `ifpdf-info`: `info_cancellable` stops on the cancel
  flag `ifpdf_host::Cancel` with `info.cancelled`; `info_request` takes a `Request` that adds
  on request the mixing hints of each ink (`InkData::mixing`: `/MixingHints` of the output
  intents and of DeviceN spaces), the raw catalog, XMP, output-intent and page `/PieceInfo`
  trees (`Data::trees`) and the halftones in effect with the inks and boxes painted under
  them (`Data::screening`). Every report lists the ICC profiles of drawing
  (`Data::profiles`) and the layer configuration of `/D` for a layer panel
  (`Data::layer_config`: order, radio groups, locks; `LayerData` gains `id`, `locked` and
  `counts`). The data schema number goes from 7 to 10 by these
  ([Mixing hints, raw trees, screening](docs/guide/embedding.md#mixing-hints-raw-trees-screening),
  [Layers of a viewer](docs/guide/embedding.md#layers-of-a-viewer)).
- Layers of a viewer: `ifpdf_render::Options::layers` draws by the file's reading
  (`LayerChoice::Document`, the default), without optional content (`LayerChoice::Absent`)
  or by a state per layer of the caller (`LayerChoice::States`); `render.options` refuses an
  id outside `/OCGs`. `ifpdf_text::Options::layers` takes the same choice.
- `ifpdf_cos::Bytes::from_owner` (also `ifpdf_model::Bytes`): a document over memory the
  caller owns, such as a memory map, without a copy; the owner must keep the same bytes
  while the document lives.
- `ifpdf_jpeg::decode_threaded` and `ifpdf_image::Opened::with_threads`: a baseline JPEG with
  restart markers is decoded in bands of whole MCU rows on the render's threads, the bands
  sharing the memory limit of one decode. The render uses it; the output is the same.
- `KeptStats` of `ifpdf-render` counts what a served window render took from the prepared
  page instead of doing it: `units_skipped` (drawing units whose operators were given
  unbound and whose path sites the record served), `units_jumped` (of these, the units a
  served render did not visit), `redone` (served renders made again without jumps because a
  jumped unit held a limit check the record cannot decide), `clip_areas` (clip areas taken
  from the prepared page, kept within the smaller of 512 MiB and an eighth of the store's
  limit and counted in `KeptStats::held` and `prepared_held`), `shadings` (draws by a
  shading of types 2 to 7 that miss the window) and `images` (passes over an image's
  samples, or its `/SMask`'s, whose stream is not decoded); also `shortcuts` in
  `ifpdf-render` and `ifpdf-preview`. Path art inside a form XObject is not jumped.
- `Converter::shading_sum`, `shading_quirks` and `monotonic_marked` and
  `Function::monotonic_marked` in `ifpdf-color`: the calls such a record needs; `Reach` and
  `Held` in `ifpdf-raster`, with `RowCut::reach`: the pieces of a stroke that a window meets.
- `Fonts::loads_remembered` in `ifpdf-font` and `Library::remembered` in `ifpdf-freetype`:
  whether a later glyph may depend on an earlier one, and the count of font programs that
  left such a trace.
- `Options::stream_bands`: band-by-band delivery of a pass's rows in `render_rows` and
  `render_rows_measured`, off in `Options::new`.
- `ifpdf_raster::Need` (`#[non_exhaustive]`): the least room of work and memory at which a
  walk's or a stroke's limit comparisons pass; `StrokeWork::need` and
  `ifpdf_raster::reach_cols` beside `reach_rows`.
- `ifpdf_pdfx::output_intents`: the output intent writer of `-dPDFX` and `-dPDFA` (`edit`,
  `IntentEdit`, `OutputIntentSpec`, `IntentLimits`, `check_profile`); its errors are
  `intents.spec`, `intents.profile` and `intents.internal`.
- `ifpdf_model::page_tree`: a read-only view of the page tree (`Document::page_tree`,
  `PageTree`, `TreeEntry`, `Inheritable`), `Document::insert_with`, which inserts pages a
  caller writes at a place, and `rect_object`, `number_object`.
- Hooks for edits built on top of the engine, with their refusal texts: in `ifpdf-model`,
  `geometry` (`resolve`, `present`, `framed`, `IDENTITY`), `largest_pdfe`, `free_pdfe`,
  `loop_refusal`, in `page_tree` `dict_of`, `kids_of`, `page_of`, `check_range`, `distinct`,
  `null_kids_refusal` and `page_labels_warning`, `Rect::is_finite`, `Rect::is_zero_area` and
  `Display` for `ObjId` (`12 0`); for transfer, `Session::set_refuse_bare_forms`,
  `Session::alive`, `Done::used`, `Done::check_used`, `transfer_steps::refuse_external`, and
  the public `Rewriter::copy_dict`, `Budget::charge` and `Budget::left`; `ifpdf_inks::function`
  with `number`.
- `ifpdf_host::ThreadClass`: the priority class of a thread (macOS: its QoS class), taken on
  the calling thread (`current`) and given to a worker (`apply`) when it is below the default
  class (macOS: `QOS_CLASS_UTILITY`, `QOS_CLASS_BACKGROUND`); nothing off macOS.
- `Value::path`, `Resources::path` and `Step` of `ifpdf-model`: the way to a value written
  directly in an object, inside that object.
- Diagnostic codes `geometry.cancelled`, `geometry.content`, `geometry.font`,
  `geometry.limit`, `geometry.options`, `geometry.stream`, `geometry.tolerance`,
  `geometry.tree_cut`, `info.cancelled`, `intents.internal`, `intents.profile`,
  `intents.spec`, `render.omitted`, `render.unmodelled`, `text.annotation`, `text.cancelled`,
  `text.content`, `text.font`, `text.limit`, `text.options` and `text.shown`.

#### ifpdf-content

- `Interpreter::set_census_forms`, and the `Sink` methods `form_region`, `oc_mark` and
  `oc_unmark` with `FormRegion` and `OcValue`: with the switch on, a census run tells its sink
  each form region (entered, or skipped as a repeat of an earlier entry) and every push and
  pop of the marked content stack. Off by default; a sink that does not define the methods
  sees no change.
- `Interpreter::set_marked_properties` (off by default): every `BDC` whose property list
  is a name, not only `BDC /OC`, searches `/Properties` and sends its `Sink::lookup` event.
  The search hides nothing and sets no layer. A `pdf.content` warning is given when the
  name is not in the stream's own `/Properties`, is not found, is not a dictionary or
  cannot be read (ISO 32000-2, 14.6.2).

#### ifpdf-geometry

- `WORK_PER_MS`: the units of query work per millisecond on the reference machine.
- `form_piece_info`: the raw tree of the `/PieceInfo` of a Form XObject given by its object
  `[number, generation]`, as `piece_info` gives a page's, under the same `TreeLimits` per call.
  A missing object, one that is not a stream, or a generation above 65535 gives
  `Error::Options`.
- `Options::marked` (off by default): each painted `Object` gets `Object::marked`, the
  innermost `BMC`/`BDC` level in effect where it is painted, an index into
  `PageGeometry::marked`, the page's table of distinct levels. A `Marked` level holds its
  `tag`, its `properties` (`Properties::Absent` for `BMC`, `Inline` as written, or `Named`
  with the entry found in `/Properties`, as stored, `None` when not found or not read) and
  the level `below` it. `PageGeometry::marked_stack` gives a level and those below it,
  innermost first. A property list is a raw `Node` tree, a stream given by its dictionary
  only. Inside a form the stack is the one at its `Do` plus the form's own levels, and a
  level a stream leaves open stays open after it, while an `EMC` in a form can close a
  level of the stream that placed it. With the option off, objects and warnings are as
  before.
- `MarkedLimits` and `Limits::marked`: at most 2^22 levels a page (past it, `geometry.limit`
  and no answer), 4 096 nodes in one property list, 2^20 nodes and 2^24 bytes in all of a
  page's trees, 64 levels of depth. A tree that does not fit a bound is cut where it is
  hit (`Node::Cut`), with one `geometry.tree_cut` warning per bound.

#### ifpdf-info

- `LayerData::processing_step` (`ProcessingStepData { group, kind }`, JSON `group` and
  `type`): the ISO 19593-1 processing step of a layer, read from the `/GTS_Metadata` of the
  layer's OCG as the file writes it, or `null`. The values are not checked against the lists of
  the standard. A broken entry gives `null` and an `info.value` note; a `/GTS_ProcStepsType`
  that is not a name keeps the group and adds the note.
- `Request::layer_inks` and `Data::layer_inks` (`LayerInks { layers, inks }`,
  `LayerInk { name, pages }`): on request, the inks painted under each set of layers, by
  page. `layers` holds indexes into `Data::layers`; the set `[]` holds what is painted
  outside every layer. Every painting counts whatever its print state: a page where optional
  content hides something is run a second time with every optional content shown, and a
  failure of that run gives the page one note and no layer inks, not an error. The field is
  `null` unless asked, and always from `info`, `info_with`, `info_cancellable` and
  `ifpdf info`. With it on, the work of the extra runs counts toward the call ceiling: near
  it, later pages may land in `unread` where the call without the switch reads them. Near a
  run's memory or operator limits, a page may fail with the limit error where it reads
  without the switch.
- `LAYER_ITEMS`: the call holds at most 1048576 items (sets, inks, page ranges) for
  `layer_inks`; what needs more is not recorded, with one `info.limit` note.
- `Request::forms` and `Data::forms` (`FormData { id, bbox, piece_info, placements }`,
  `FormPlacement { page, matrix, oc }`, `FormOc { object, membership, layers }`): on
  request, every Form XObject the pages paint, nested ones and annotation appearance streams
  included, with its `/BBox`, whether it has a `/PieceInfo`, and each placement. A placement's
  `matrix` takes form space to the page's default user space, with every enclosing placement
  composed; its `oc` lists the optional content in effect at the `Do`, outermost first, with
  the layers each entry names as indexes into `Data::layers`. The field is `null` unless
  asked, and always from `info`, `info_with`, `info_cancellable` and `ifpdf info`. Forms in a
  tiling pattern cell, a Type 3 glyph or a soft mask group are not listed.
- `Request::forms_hidden`: with `forms`, also lists the forms that optional content hides.
  A page where optional content hides something is run a second time with every optional
  content shown; if that run fails, the page lists the forms of the first run and gets one
  note. Without `layer_inks`, the work of these runs is summed apart from the call's work, so
  no other field changes near the call ceiling, and checked against the call ceiling before
  each run; once past it, the later pages list the forms of their first run, with one
  `info.limit` note. With `layer_inks`, these runs count toward the call ceiling.
- `FORM_ITEMS`: for `forms`, at most 1048576 items on each page (form regions recorded,
  placements visited) and in the call (placements listed, reads of the layers of optional
  content), the optional content entries of each counted with it; what needs more is not
  recorded, with one `info.limit` note per bound.
- The ink list (`Data::inks`, `info`, `info_with`, `info_cancellable`, `info_request`,
  `inks_with` and `ifpdf info`) now has a record of kind `process` for `Cyan`, `Magenta`,
  `Yellow` and `Black` whenever some page marks that ink, whatever the colour space that
  paints it, with its `painted` pages as ranges. Before, a process ink had a record only
  when a Separation or DeviceN named it. DeviceCMYK, DeviceRGB, Lab, CIE-based and ICCBased
  colours mark all four inks, images and shadings in such spaces too; DeviceGray marks
  `Black` only. There is no new flag: the records are always given. See `docs/guide/embedding.md`.
- With overprint on and `/OPM 1`, a zero component of a DeviceCMYK or CalCMYK current colour
  (a path, text or a stencil mask) marks no ink: `0 0 0 1 k` marks `Black` only. A
  4-component ICCBased colour whose profile equals the first output intent's
  `/DestOutputProfile` takes the same rule. Inside a transparency group whose `/CS` is not
  CMYK, such paints mark all four; a 4-component ICCBased colour also marks all four inside
  a group whose `/CS` is an ICCBased CMYK space with another profile.
- The profile comparison reads the first output intent's profile and the ICCBased CMYK
  profiles of such colours and those of the ICCBased CMYK transparency groups around them,
  each object once per call, `inks_with` included; the reads
  count into `Limits::ceiling`. Past it a profile is not compared, its colours mark all
  four inks, and one `info.limit` note gives the number of profile objects left uncompared.

#### ifpdf-model

- `ANNOT_LINK_C_COUNT`: the note text for a Link whose `/C` has 2 or 5 and more numbers
  (ISO 32000-2 Table 166), with `/AP` (with `/N` or only `/R`).
- The omitted-object reason `unmodelled`: "The standard allows the object; the engine does
  not draw its kind yet."

#### ifpdf-render

- The warning `render.unmodelled`: the page leaves out an object of a kind the engine does
  not draw yet, and the message names the kind. Each such object has an omitted-object
  record of the reason `unmodelled`, and the rest of the page is drawn.
- `KeptDocument::with_records` takes a hook, `ImageRecords` (`get`, `put`, `reject`), that
  keeps decoded image records outside the process, so that a viewer reopening a file reads
  the rows of its images instead of decoding them again. The engine writes no file: `put`
  offers a record that shares the store's rows (`ImageRecord::size`, `write_to`), `get`
  returns the bytes as anything that is `AsRef<[u8]> + Send + Sync` (a `Vec<u8>`, a memory
  map), and `reject` names a record that failed the engine's check (`Rejected`). A missing,
  short or damaged record is a miss, and the render gives the plates, warnings, repairs, counters and
  refusals it gives without the hook. See `docs/guide/embedding.md`, "Records outside the
  process".
- `RecordKey` names a record (`Display` gives 64 hex digits, usable as a file name), and
  `records_identity()` names the engine's sources and build settings, not the build. The
  versions of third-party crates are not in it: the embedder adds them from its own
  `Cargo.lock`.
- `KeptStats` has the new fields `records_asked`, `records_read`, `records_rejected` and
  `records_put`.
- `Limits::cut_page_bytes` (default `u64::MAX`, no bound): the most bytes of a kept page
  record whose render cut an image or a shading draw to its window. A larger record is not
  kept and `KeptStats::cut_pages_dropped` counts it; `0` keeps none. Nothing is refused and
  the output does not change. A cut record kept under a bound leaves the store before every
  other entry, so at a high zoom it no longer pushes the decoded images out. See
  `docs/guide/embedding.md` and `docs/guide/limits.md`.

#### ifpdf-text

- `Options::shown` (off by default): each glyph with a box gets `Glyph::shown`, a `Shown`
  with `share`, the part of its box that shows on the page from 0 to 1, and `unsure`, set
  when the share is above 0 and something the test does not evaluate may hide more. The
  box is the glyph's `quad`, grown by the reach of the stroke in a stroked mode, so a share
  of 0 means the ink is wholly hidden, and a share above 0 can come from the box's empty
  corners. The test runs over the same interpreter pass as the list: later opaque path
  fills and images are subtracted within their clip regions, the glyph's clip region and
  the frames of soft masks that are 0 outside them cut it, and rendering modes 3 and 7, a
  colour that paints nothing and alpha 0 give 0. `unsure` is set by a later paint under
  overprint or in a blend mode other than Normal, a later stroke, pattern, shading or
  masked image, a later paint in a knockout group shared with the glyph, a later
  annotation appearance with `/CA` or `/ca` other than 1 or `/BM` not Normal, a soft mask
  on the glyph and the glyph's own white under overprint. Later text is never a cover.
  Type 3 runs, runs of tiling cells and glyphs without a box are not judged (`None`).
  With the option off nothing is computed and the list is as before; with it on, the call
  keeps the page's paints in memory while it judges.
- `Options::shown_within`: with `shown` on, only the glyphs whose box meets this
  rectangle, edges included, are judged; the page is still walked whole, so a call per
  band pays the walk each time. A rectangle that is not finite or not ordered is
  `text.options`.
- `Limits::shown` (2^22 by default): the work budget of the test per page, in the units of
  `ifpdf_geometry::WORK_PER_MS`; past it the glyphs not reached are `None`, with one
  `text.shown` warning. A glyph under more than 4,096 opaque covers stops the test the same
  way, with `geometry.limit`.
- `Limits::geometry` (the defaults of `ifpdf_geometry::Limits`): the objects, points and
  flattened points the test keeps and makes. A hit of `objects` (which also counts the
  test's group frames) or `points` leaves every glyph `None`, a hit of `flattened` the
  glyphs not reached; each with one `text.shown` warning naming `geometry.limit`.
- The warning `text.shown`, also raised when the page cannot be walked for the test, with
  no glyph judged; `Rect` is re-exported from `ifpdf-model`.

### Changed

- Rust API, breaking for code that builds these structs field by field, matches these enums
  exhaustively or implements `ifpdf_content::Sink`: `Sink::omitted` is a required method (a
  sink outside the render says `fn omitted(&mut self, _: Omitted) {}`); new public fields
  `omitted` in `ifpdf_render::Rendered`, in `Preview`, `DevicePage`, `ScreenPage` and
  `file::Encoded` of `ifpdf-preview`, in `ifpdf_separate::PageData` and in `Plan` and
  `Report` of the `ifpdf::gs` modules of the command-line crate; the fields `outer` and
  `records_only` of `Scope::Pattern` and `outer` of `Scope::Glyph`, and the fields
  `Outcome::hidden_oc` and `Paint::layers`, in `ifpdf-content`; `ifpdf_raster::Work::need`
  and `StrokeWork::need`; `ifpdf_render::Limits::cut_page_bytes`;
  `ifpdf_separate::Options::image_filter`; in `ifpdf-info`, `id`, `locked`, `counts` and
  `processing_step` of `LayerData`, `profiles`, `layer_config`, `trees`, `screening`,
  `layer_inks` and `forms` of `Data`, and `InkData::mixing`; the new variant
  `ifpdf_image::Error::External`. `ifpdf_color::Equivalent::Refused` is gone (see
  `ifpdf-color` below). `ifpdf_content::Derived` is no longer `UnwindSafe` and
  `RefUnwindSafe`, and `Color::initial`, `Color::short_table` and `GState::clip_segments` of
  `ifpdf-content` are hidden from the documentation. The `dpi` names of `ifpdf`,
  `ifpdf-content`, `ifpdf-flatten`, `ifpdf-jpeg`, `ifpdf-preview`, `ifpdf-render` and
  `ifpdf-separate` are now `ppi` (below), and the items of the removed capabilities of
  `ifpdf-inks`, `ifpdf-model` and `ifpdf-transform` are listed under "Removed".
- Capabilities that no path of the command line or of the gs-compatible output uses leave the
  engine (listed under "Removed"); the engine keeps the hooks such code needs (under
  "Added"). What every kept path writes and prints stays byte for byte.
- ifpdf-separate: the `pages[].skipped[].task` value is a user phrase (not supported yet, with
  what is not drawn where the label named it, such as "not supported yet: tiling pattern"; not
  repaired; font not drawn) instead of an internal task label; entries with the same phrase
  join, so `skipped[]` may hold fewer entries.
- Warning, error and command-line texts name no other program, embedded library or internal
  label: a repair says what was repaired, and a difference from Ghostscript is listed in
  [Ghostscript compatibility](docs/guide/compatibility.md). The diagnostic codes do not
  change. A refusal that names a missing repair kind, and a command-line error on a malformed
  input, say how the command line repairs the file. `render.not_ready` names draft mode.
- Pixel density is written ppi (pixels per inch), not dpi, in the API, messages, help and
  guide: `ifpdf_render` (`Options::ppi`, `Options::new(ppi)`, `Limits::for_ppi`,
  `ColorLimits::for_ppi`), `ifpdf_flatten` (`Flatten::ppi`, `PageReport::ppi`,
  `Limits::for_ppi`, also reached as `ifpdf_version::Limits`, `error::PPI`), `ifpdf_separate`
  (`Options::ppi`), `ifpdf_preview` (`FileOptions::ppi`, the report `Data::ppi`), `ifpdf_jpeg`
  (`EncodeOptions::ppi`), `ifpdf_content` (`MARK_PPI`), and `ifpdf::gs` (`Device::ppi`,
  `Plan::ppi`, `FileParams::ppi`); the preview report key `dpi` is `ppi`; the code
  `flatten.dpi` is `flatten.ppi`; `ifpdf -h` shows `-r<ppi>`; no aliases.
- The repository is now `github.com/fisyuk/if-pdf-engine`; the former address
  `github.com/fisyuk/if-pdf` redirects. The command, the crates and the release archives
  keep their names.
- The gs switches `-dNOINTERPOLATE`, `-dDOINTERPOLATE=false` and `-dInterpolateControl=0` or
  `1` act on the raster devices and no longer warn `switch.ignored`. A command line with
  `-dNOINTERPOLATE` or `-dInterpolateControl=0` now draws other pixels where an image has
  `/Interpolate true` or is reduced in a tiling pattern cell, as Ghostscript does.
  `-dDOINTERPOLATE`, with which Ghostscript filters every image, and the other values of
  `-dInterpolateControl` are not applied, with `switch.ignored`.
- `-dBufferSpace`, `-dBandBufferSpace` and `-dMaxBitmap` act on the RGB and gray devices (they
  did nothing): a page that needs several passes by the memory limit is split into passes of
  the budget `-dBandBufferSpace` or `-dBufferSpace` gives, at least 256 MiB, and a page whose
  output bitmap is at most `-dMaxBitmap` bytes renders in one pass. The later passes are
  served from the first pass's record when it fits. The pixels do not depend on them, except
  that a page near a work limit may be drawn at a smaller k ([Limits](docs/guide/limits.md)).
  On the CMYK devices, and on `pbmraw` and `pngmono` without `-difPDFProof`, they still do
  nothing; so does `-dBandHeight`.
- Previews and the PNG devices keep less memory a pixel: the page record of a render keeps
  runs of equal spans and marks instead of each one, and the PNG devices write the page row
  by row. The output is the same byte for byte.
- A window render costs what the window holds, so a viewer at a deep zoom pays for the
  window, not the page: an image is resampled only over the window, and a large Flate image
  keeps restart points beside its record (at most 16 MiB of them) so that a window
  decompresses only its rows; fills, strokes, clips and shadings
  (opaque or under transparency) are drawn only in the window; the prepared page of a
  resolution serves the next window. The passes under the memory limit are planned by the
  memory the codecs and colour caches hold, so the limit bounds the process's peak footprint
  and a deep zoom at k 4 needs fewer passes. A kept store holds image rows in chunks and
  counts the rows still being captured against its limit. The pixels in the window are the
  same byte for byte. `ifpdf-cos` now depends on `libz-rs-sys` (Zlib licence).
- Shadings are drawn faster, byte for byte the same: function-based (type 1) about 2.4 times,
  the other types 1.4 to 1.7 times in the measured cases.
- A function-based (type 1) shading: each pixel takes the value of the function at its centre
  (ISO 32000-2, 8.7.4.5.2), whatever the smoothness `/SM`. Ghostscript divides the domain and
  interpolates; at `/SM 0.2` its colour differs from its own `/SM 0` render by up to 81 of 255
  levels in the measured case, and the colour at the end of one of its division lists may
  differ by one pixel.
- On `tiff32nc` and the composite CMYK devices that take its samples (`pamcmyk32`,
  `tiffscaled32`, `jpegcmyk`, `inkcov`, `ink_cov`) an ink value is the nearest of the 256
  levels to the 16-bit ink amount, as Ghostscript writes these devices: 7 % gives 18 where a
  `tiffsep` plate's ink amount is 17 (the upper 8 bits, as in Ghostscript); shadings on a page
  without transparency keep the `tiffsep` values ([Output files](docs/guide/output.md)).
- An image or a stencil mask under a soft mask of the graphics state, in a transparency group
  painted under one or inside a soft mask group paints the pixels whose centres lie inside it
  (ISO 32000-2, 10.7.4) and is no longer grown to whole pixels as in Ghostscript: up to one
  pixel less at each edge and other samples inside. The page says so in `pdf.by_standard`
  where an image differs.
- NChannel with a spot colorant that is not on the device, on the CMYK composite devices and
  the RGB and gray devices: a spot colorant is painted through its own `/Colorants`
  Separation and a process component as its process colorant, mixed (ISO 32000-2, 8.6.6.5,
  Table 70); Ghostscript paints the whole colour through the DeviceN alternate. Without a
  `/Colorants` entry for it, without `/Subtype /NChannel`, or with an entry that is not a
  Separation over DeviceCMYK the colour is painted through the alternate, as Ghostscript
  paints it.
- Where the document is read as Ghostscript reads it (rendering, previews, `info`, the
  devices), a name of the `/ColorSpace` resources is read as that resource, as Ghostscript
  reads it, with `pdf.gs_reading` and never a stop, also under `-dPDFSTOPONERROR`, in places
  where ISO 32000-2 (8.6.3) gives the colour space directly: the `/ColorSpace` of a shading
  or of an image XObject, the group `/CS` of the page or of a form, a name inside a
  colour-space array (an `/Indexed` base, an alternate, a Pattern base, an NChannel
  `/Colorants` entry or `/Process /ColorSpace`) and a resource value that names another
  resource. `/G`, `/RGB` and `/CMYK`
  there read as their device family, with a drawn `pdf.gs_repair`. On a page with
  transparency a page group whose `/CS` gives no colour space is ignored, `/K` and `/I`
  included, with a drawn `pdf.gs_repair` that stops under `-dPDFSTOPONERROR`, as Ghostscript
  does. A resource whose space names itself refuses only that space (`cs` skipped), where
  Ghostscript ends the whole run with exit code 1.
- `/G`, `/RGB` and `/CMYK` at `cs` or `CS` that no `/ColorSpace` resource holds read as
  DeviceGray, DeviceRGB and DeviceCMYK, with a drawn `pdf.gs_repair`, never a stop, as
  Ghostscript reads them. Where a resource holds the name the engine still reads the resource
  (ISO 32000-2, 8.6.8, Table 73), where Ghostscript reads the device space. A shading pattern
  whose shading has a colour space of an unknown family is skipped at `scn` and `SCN` with a
  drawn `pdf.gs_repair`, the colour before it staying.
- Under `-dPDFSTOPONERROR` broken colour stops the page where Ghostscript stops: a shading of
  an unknown colour space family, and a fill, stroke or text show in a Separation or DeviceN colour
  whose tint transform leaves fewer results than outputs (on `png16m`, `pnggray`, `tiff24nc`,
  `txtwrite` and `pdfwrite` for every colourant, on `tiff32nc` for the spot colourants it
  lacks, inside a soft mask group on every device but `nullpage`). After a skipped `cs` or
  `CS`, an `sc` or `scn` with too few operands for the colour kept is skipped with
  `pdf.by_standard` and never stops. A colourant that a DeviceN naming `All` pushes beyond
  the spot count is dropped as Ghostscript drops it, with a drawn `pdf.gs_repair` note, also
  under the switch.
- Malformed `/OCProperties` and `/OutputIntents` parts that Ghostscript draws are read as it
  reads them, where the document is read so, with `pdf.gs_repair` (the list is under
  "Malformed catalog parts" in [Diagnostic codes](docs/guide/codes.md)). A boolean before
  another item of an `/AS` entry's `/OCGs` refuses the document in every reading, where
  Ghostscript crashes.
- Where the document is read as Ghostscript reads it, a spot colourant of a colour space
  written in an inline image beyond the page's spot count is dropped as Ghostscript drops it:
  no plate on `tiffsep`, no channel on `psdcmyk`, its alternate on a composite device, with
  one `pdf.content` note per colourant (ISO 32000-2, 8.9.7 allows there only a device space,
  an Indexed over one or a resource name) and no stop under `-dPDFSTOPONERROR`.
- A reference to a number with no cross-reference entry at or above `/Size`, where a body of
  that number lies outside the cross-reference sections, reads null (ISO 32000-2, 7.3.10;
  Table 15), and such bodies are counted in one `pdf.by_standard` warning at open;
  Ghostscript rebuilds the table at the reference and reads the body.
- A window under half of the page's rows builds only the pieces of a stroke that meet its rows
  and columns: the same plates and notes, smaller `Spent::work`, `edges`, `records` and
  `memory`. The page record of a window that left a piece out serves that window alone. The
  strokers of `ifpdf-raster` take the window's columns beside its rows.
- The prepared page keeps no graphics state for an operator that nothing reads the state of:
  on a measured production page `KeptStats::held` falls by 337 MiB a resolution.
- `ifpdf_raster::clip::clip` and `clip_with` report `Work::need`, the least room of work and
  memory at which the clip is built.
- A window render of `ifpdf-render` builds a clip's area over the window where the clip's box
  lies in it; its work fields (`Spent::work`, `edges`, `records`, `memory`) may be lower than
  before; plates, notes and the other fields are unchanged.
- A window under half of the page's rows cuts the text of `Tr` 0 and 4 with an em of 32
  device rows or more as it cuts paths: the same plates, smaller `Spent::work`, `edges`,
  `records` and `memory`. On a page without the compositor text no longer keeps a served
  window from jumping the units that miss it, where the font engine's answers do not depend
  on the window; such text paints count in `KeptStats::shortcuts`, `units_skipped` and
  `units_jumped`. A composed page of such text alone is replayed for a new window instead of
  served as a page hit; so is a page of it on which a TrueType program left something a later
  glyph may read or a CFF glyph used `random`.
- A render served through the store equals the fresh render of the same window in plates,
  notes and every `Spent` field, the work fields included, so its refusals equal the fresh
  render's for every limit.
- `KeptStats::held` and the store limit count the system allocator's blocks (the macOS class
  table; an estimate elsewhere): `held` grows about 9 to 10 %, and a store of the same limit
  keeps fewer entries.
- A path fill or clip area of many rows is built faster: its row records are put in order by
  row, and only the records of one row are compared. The output and the work fields are the
  same.
- The worker threads the engine spawns for a call (render fill list and band copy, JPEG band
  decode, plate strips, the batch commit of `ifpdf_host::commit_all`) take the calling
  thread's priority class when it is below the default (macOS: `QOS_CLASS_UTILITY`,
  `QOS_CLASS_BACKGROUND`); before, they always started at `QOS_CLASS_DEFAULT`. A caller at the
  default class or above it, the command line included, sees no change; a host lowers its
  engine calls by calling from a lower-class thread. The output is the same. `ifpdf-jpeg` and
  `ifpdf-plates` now depend on `ifpdf-host`.
- A name of the ink ticket's `Convert::inks` is an ink name, or `*` alone for every ink; a
  `*` elsewhere is `ticket.invalid` (a literal `*` in a name is written `#2a`).
- A page under one pixel on `png16m` and the other proof devices fails with `separate.size`,
  as on the CMYK devices, instead of `internal.encode`.
- An image that is not an image mask in a Type 3 glyph with `d1` or in a cell of an
  uncoloured tiling pattern, and in the streams they invoke, is not drawn, with a
  `pdf.content` note (ISO 32000-2 8.6.8: "all image painting operators shall be ignored";
  9.6.4); Ghostscript draws it in the cell and not in the glyph.

#### ifpdf-color

- `Equivalent::Refused` is gone: an equivalent that cannot be computed is
  `Equivalent::Unready`, with a `pdf.content` note instead of a `pdf.gs_repair` one.
- A colour the converter cannot convert, for example an ICCBased space whose `/N` does not
  match its profile, no longer refuses the page outside `-dPDFSTOPONERROR`: the object is
  left out, with an omitted-object record of the reason `colour` and a drawn
  `pdf.gs_repair` note.

#### ifpdf-content

- A kind of `pdf.gs_repair` fails the page with `render.not_ready` only under
  `-dPDFSTOPONERROR`. Otherwise the operator is skipped, the note is drawn and the page goes
  on; a skipped painting operator leaves an omitted-object record that names the clause of
  its operator (ISO 32000-2, for example 8.5 for a path, 9.4.3 for a show). A fractional `j`
  or one outside 0 to 4, a dash array with a negative item, `gs` of an ExtGState that is not
  a dictionary, `d0` outside a glyph procedure and `Tr` outside 0 to 7 are skipped this way.
  `Tf` of a font entry that is not a dictionary is a missing font. Ghostscript differs from
  the skipped operators in the measured cases by 6 to 96 pixels.
- In rendering and separations, a Separation or DeviceN tint function that does not parse or
  has fewer outputs than the alternate space has components skips `cs` and `CS`: the colour
  set before stays, with a `pdf.gs_repair` note naming ISO 32000-2 7.10.5 or 8.6.6.4.

#### ifpdf-flatten

- An annotation of a PDF 2.0 file with an appearance stream and `/CA` is flattened without
  `/CA` applied (ISO 32000-2, Table 166), as rendering draws it; it is no longer refused.

#### ifpdf-geometry

- The work budget of `PageGeometry::edges` is counted in units that track time: one unit is
  about 10 ns of a query's work on the reference machine, `WORK_PER_MS` (100 000) units a
  millisecond. Each kind of work is charged by its own size: index candidates, path points,
  flattening steps, the input and the crossings of every polygon operation (including the
  clip area's vertices of an intersection), the stroker's pieces, stroke marks and bounds. On
  21 production pages the units per millisecond of a whole-page query stay within a factor of
  2 of each other (before: a factor of about 20).
- `DEFAULT_BUDGET` is 2^21 units, about 20 ms of reference-machine work (was 2^18). A
  budget set by hand keeps its number but now means much less work (about a tenth at the
  median of the measured pages): for an answer within `ms` milliseconds set
  `Some(ms * WORK_PER_MS)`.
- A charge that would pass the budget is not made: the query gives up before it, so the
  work of an answer, `Answer::GaveUp` included, never passes the budget. A budget the query
  does not reach changes no hit, no edge and no `work`. A polygon operation whose crossings
  could pass the budget is counted before it runs.
- Edges queries take about a quarter longer than before: the count of edge crossings that
  lets polygon operations be charged before they run.
- `Query::cancel` is polled at the charges, every 4 096 units; an operation runs whole between
  two polls.
- Outside `-dPDFSTOPONERROR`, content that Ghostscript repairs and the engine skips is
  reported as `pdf.gs_repair`, no longer as `geometry.content`.

#### ifpdf-image

- `Error::External { text, was }`: the external file of an image stream that gives no data
  (missing, not permitted, or longer than what the page's image work has left), or whose
  `/FFilter` output is over the work left. `Error::undrawn` gives `was`, the error it replaced.

#### ifpdf-info

- The data schema number is 11 (was 10): every layer in `ifpdf info` and `Data::layers`
  gains `processing_step`; `docs/guide/info-schema.json` is updated.
- The data schema number is 12 (was 11): `Data` gains `layer_inks`, `null` unless asked;
  `docs/guide/info-schema.json` is updated.
- The data schema number is 13 (was 12): `Data` gains `forms`, `null` unless asked;
  `docs/guide/info-schema.json` is updated.
- `/ca`, `/CA`, `/BM` and `/SMask` set by `gs` inside a Type 3 glyph with `d1` no longer count as
  transparency: they are ignored there (ISO 32000-2, 9.6.4), so on a page with no other
  transparency `transparency` is false and `features` lists neither `constant_alpha` nor
  `blend_mode` nor a soft mask for them. A glyph with `d0` is unchanged.
- The `features` list of a page no longer names `gs_repair` for content that Ghostscript
  repairs and the engine skips outside `-dPDFSTOPONERROR`.
- `Data::screening` (the inks of each page under a halftone) and `Data::layer_inks` apply
  the same overprint mode 1 rule: a DeviceCMYK paint under overprint and `/OPM 1` no longer
  lists the inks of its zero components.
- The data schema number is 14 (was 13): the ink list has the process records above, and
  `docs/guide/info-schema.json` is updated.

#### ifpdf-model

- In the default reading `Page::annotations_omitted` keeps an annotation whose `/Subtype` is
  absent, undefined or not a name, marked, and `Annotation::subtype_note` gives `pdf.content`
  for it with an appearance stream and `pdf.gs_repair` without one. `Page::annotations` and
  `Page::annotations_for` still refuse it.

#### ifpdf-raster

- Images turned by an angle other than a quarter, or skewed, are placed faster at low
  resolution, where one device pixel covers many image samples. The pixels painted are the
  same as before: output is byte-identical in the measured cases. On a sheet of repeated
  forms with turned images, `png16m` at 72 ppi took 12.9 s (was 45.2 s) and `tiffsep` at
  72 ppi 12.5 s (was 44.7 s). At 300 ppi the time is unchanged on that sheet.
- Images turned by an angle other than a quarter, or skewed, are placed faster when an image
  sample covers less than about a quarter of a device pixel, or when most of the image lies
  outside the drawn area, as in a window; images whose samples cover more of a pixel are
  placed as before. The pixels painted are the same as before: output is byte-identical in
  the measured cases. On a sheet of repeated forms with turned images, `png16m` at 72 ppi took
  3.8 s (was 14.4 s) and at 300 ppi 17.2 s (was 58.1 s); `tiffsep` at 72 ppi took 3.8 s
  (was 13.2 s) and at 300 ppi 15.4 s (was 57.3 s).
- Drawing a window of a page with such images, as a viewer does for a tile at a high zoom,
  takes less time on a cold start: a 1024-pixel window at 150, 300 and 600 ppi took 3.5 s,
  3.4 s and 4.2 s (was 6.7 s, 10.8 s and 10.1 s). Repeated draws of the same window take
  as long as before.

#### ifpdf-render

- `render.shade_approx` is no longer raised: no shading kind is drawn without an exact
  rule any more. The code stays in the catalogue.
- A fill and stroke by one operator (`B`, `B*`, `b`, `b*`, text `2 Tr`, `6 Tr`) under
  `/BM /CompatibleOverprint` is drawn as the fill, then the stroke (ISO 32000-2, 11.6.3,
  11.7.4.4), with one `pdf.content` note and no omitted-object record; the page was refused.
  Over yellow and magenta the result equals Ghostscript's. On a blank page Ghostscript draws
  the object and the engine nothing, and over cyan under `op`, `OP` and `OPM 1` Ghostscript
  draws the fill and not the stroke.
- `KeptDocument` keeps a decoded image by its content, not by its object: images in
  several objects with the same encoded data and the same image entries of ISO 32000-2
  (private keys, `/Name`, `/StructParent`, `/ID`, `/OPI`, `/Metadata`, `/OC`, `/AF`,
  `/Measure` and `/PtData` aside) share one record, one decode and one charge against the
  limit. A sheet that places the same image many times as separate objects no longer holds
  one record per object. The output is unchanged. An image whose data is in an external
  file, like one whose record is over the limit or `Limits::image_bytes`, is still not kept
  (the Flate restart points of the latter are kept by its object). An image whose masks,
  colour profiles or parameters loop, nest over 32 levels, fail to parse or have their data
  in an external file, whose colour space is a name from the resources, or whose key would
  pass the hashing cap is kept by its object. See `docs/guide/embedding.md`, "Repeated
  renders".
- `KeptStats` has a new field `key_bytes`, the bytes hashed to key image records. The
  keys' tables count in `KeptStats::held`.
- Building `ifpdf-render` reads the sources of the engine's other packages beside it, as a
  workspace, a git checkout, `cargo vendor` or the registry gives them: its new build script
  hashes the sources of the engine packages it reaches for `records_identity()`, and takes a
  package it cannot find by its name and version. A documentation build on docs.rs reads none
  of them.
- Images turned by an angle other than a quarter, or skewed, are placed with less work on
  the calling thread when the render draws in bands (several threads, or `Options::band_rows`
  set) and the page uses transparency or the output is RGB or gray: the recording of their
  painted pixels moves to the band workers. CMYK and separation output of a page without
  transparency, images with a `/Mask` stream and some images inside tiling patterns are placed
  as before. Output is byte-identical in the measured cases. On a page of such images the cold
  window call of a preview at k 2 took 0.72 (whole raster) and 0.77 (512-pixel window) of its
  time before, `png16m` at 300 ppi 0.77 and `tiffsep` at 300 ppi 0.80. One measured case was
  slower: a page of skewed images at `png16m` 72 ppi took about 9 % longer, and another such
  page at 72 ppi used about 10 % more peak memory. The slower case was also slower on one
  thread (about 15 %), where this placement does not run.

#### ifpdf-text

- Outside `-dPDFSTOPONERROR`, content that Ghostscript repairs and the engine skips is
  reported as `pdf.gs_repair`, no longer as `text.content`.
- `ifpdf-text` now depends on `ifpdf-geometry`, and so on `ifpdf-raster` and the polygon
  overlay library `i_overlay` with its `i_*` crates.

### Fixed

- Cancelling a preview or a render stops it within about 100 ms in every phase, also inside
  one heavy shading or a tiling pattern, which ran on to their end before.
- A preview with `max_k` above 1 and the render's `resolution` set renders its k-times
  raster at k times that resolution on each axis, with the limits of that resolution.
- `ifpdf info` and the information calls read an `/OCProperties` or `/OutputIntents` that
  the document model refuses as absent, with one note naming the refusal, instead of failing
  the report: no layers and all optional content visible, or no output intents.
- On `psdcmyk` and `psdcmyk16` a spot channel whose ink has no CMYK equivalent is written with
  the display colour 0 0 0 1, as Ghostscript writes it, instead of refusing the page with
  `render.not_ready`.
- A function-based (type 1) shading whose function holds a cubic sampled table (`/Order 3`)
  is drawn instead of refusing the page (ISO 32000-2, 7.10.2).
- A transparency value given by a reference is read as the value itself: `/ca 5 0 R` in an
  ExtGState, also `/CA`, `/BM` and the names in its array, `/SMask`, the `/Group` and
  `/Subtype` of a form, `/SMaskInData` of an image, the same keys of an annotation. A page
  with no other transparency was painted opaque, with no message. Where a page has its
  transparency only past three references or more, which Ghostscript does not follow, the
  engine composes it by ISO 32000-2 and says so in a warning `pdf.by_standard`.
- Writing PDF 1.3 (`-dCompatibilityLevel=1.3`, `-dPDFX`) reads a transparency value given by
  a reference as the value itself too: `/ca`, `/CA`, `/BM` and the names in its array in the
  `/ExtGState` of a shading pattern, and `/SMask`, `/SMaskInData` of an image or that
  `/ExtGState` behind any number of references. The page was taken for opaque, with no
  message: the file kept the keys of PDF 1.4, or lost the soft mask of an image. A value that
  is no transparency (a reference to 1, `/Normal`, `/None` or 0, a null) and `/SMaskInData`
  of an image that is no JPX stay as they are written, and the latter makes no raster of the
  page.
- The PDF/A check reads `/ca`, `/CA`, `/BM` and the names in its array, `/SMask` of an
  ExtGState and of an XObject at the end of their references: a value behind two or more was
  a violation whatever it was. So are read the `/Group` of a form and a page and the
  `/Subtype` of an XObject: a file that kept a transparency group, or an image with a soft
  mask, got the claim of PDF/A-1b.
- The PDF/A check and the repairs of `-dPDFA` read every object and value at the end of its
  references, also names that were read only where written directly (the family of a colour
  space, the type of an action, `/Differences`). An annotation or a colour space behind
  references was passed over: a file with such a reference may now be refused or repaired
  where it was claimed before, and one refused for a value it did not break is claimed. The
  kids of a structure element in an array of its own are checked too.
- The PDF/A check judges each of several values of one name written directly in one object.
  It judged the first only: the `/ExtGState` of two shading patterns, the `/CS` of a page
  group and a colour space named `CS`, the states and the `/Default*` spaces of two Type 3
  fonts, or of such a font and the page. A file with a fault in the second got the claim of
  `-dPDFA`.
- The PDF/A check judges a content stream with each resource dictionary it is read with: a
  form without `/Resources` drawn by two pages, a Type 3 glyph shared by fonts of two pages,
  the glyphs of a Type 3 font that a page only selects. It judged them with the first only,
  and a fault that only a later page's resources make (DeviceRGB without the page's
  `/DefaultRGB`, a state of the same name) got the claim of PDF/A. The font that `/Font` of
  an ExtGState sets is judged as one selected by `Tf`: a font not embedded set that way was
  claimed.
- `-dPDFA` adds the layers an `/Order` array lacks to a copy of the array when `/OFF`, `/ON`
  or an OCMD names it too: they were added for both, and a layer could vanish from the page.
- Converting colours (`-sColorConversionStrategy`) reads at the end of the references:
  `/SMaskInData` of a JPX, which was converted without its alpha and is refused as with the
  value itself; the `/SMask` of an image with `/Matte`, which was left in the old colour
  space, a file the engine then did not draw; the `/Group` of a form that nothing calls. An
  image of another filter with `/SMaskInData` is converted; it was refused as a JPX.
- `/SMaskInData` of an image that is no JPX has no effect, as ISO 32000-2 (Table 87) has it
  and as Ghostscript draws it; the page was refused (`render.not_ready`).
- A key of an ExtGState that is null or refers to an object the file does not define is an
  absent key (ISO 32000-2 7.3.7, 7.3.10). The page was refused (`render.not_ready`), in the
  state of a shading pattern too. Ghostscript drops the keys after it, or paints nothing with
  the pattern: a warning `pdf.by_standard` says where.
- In a tiling pattern cell a form with a transparency group, an image with `/SMask` and what
  is painted under a soft mask set in the cell are painted in every tile. So is a path filled
  and stroked by one operator (`B`, `B*`, `b`, `b*`) at `/ca` or `/CA` below 1, or in a blend
  mode other than Normal, in a file with neither a group nor a mask. They were painted in the
  first tile only, and lost in the others with no message.
- Text filled with a tiling pattern and stroked (`Tr` 2 and 6) at `/ca 1` and `/CA` other
  than 1 is painted; the page was refused with the error "text group: the stack is not at its
  level".
- An image or a stencil mask in a tiling pattern cell whose resources name transparency, used
  or not, is placed as on the page, as in Ghostscript, and by the rule of the cell in every
  other cell. A soft mask around the pattern counts in two cases, as in Ghostscript: for an
  image that is not reduced in a cell that names a blend mode, and for an image with a `/Mask`
  stream in a cell without transparency. Under a soft mask set in the cell an image no longer
  takes one row and one column too many on the CMYK devices.
- A glyph of a CFF or Type 1 font that uses the charstring operator `random` is drawn the same
  in every run and on every platform, whatever is drawn before it. In a CFF font its numbers
  start from the font's `initialRandomSeed`, or from a fixed value where the font gives none;
  in a Type 1 font always from the fixed value.
- A stencil mask reduced in a tiling pattern cell is painted on a page with transparency;
  without `/Interpolate` it was lost there, with no message.
- A stencil mask in a tiling pattern cell, painted with a tiling pattern, or in a Type 3 glyph
  with `d1` of a size the glyph cache of Ghostscript takes is not filtered by default, as in
  Ghostscript: it was filtered without transparency, and with `/Interpolate true` refused
  (`render.not_ready`) under transparency, between 2 and 4 pixels per sample, and wherever a
  tiling pattern painted it.
- A spot ink whose alternate is an ICCBased space with a Lab profile, and an Indexed space over
  such a base, are drawn: such a page refused with `render.not_ready` ("ICCBased Lab alternate
  (not measured)"), taking its plates, coverage and checks with it. An ink with its own plate
  is painted on it even where its alternate is of a kind the engine does not draw (ISO
  32000-2 §8.6.6.4); its CMYK equivalent is then missing from the composite, with a
  `pdf.content` note. An ICCBased Lab `/Range` that does not match the profile is read with
  the profile's Lab range in an alternate and an Indexed base (ISO 32000-2 Table 65), with a
  `pdf.content` note wherever such a space is used, an NChannel `/Process /ColorSpace`
  included.
- Separation `/All` and `/None`, and a DeviceN of `/None` names only, are painted without
  their alternate on every target (ISO 32000-2 §8.6.6.4): such a page no longer refuses when
  the alternate is one the engine does not draw. `/All` puts its tint on every plate, so the
  `tiffsep` composite is the plates combined; C = M = Y = K = t on `tiff32nc`, 1 − t on
  `png16m`, as before for a drawable alternate. Over a CalRGB with a two-number `/Gamma`
  Ghostscript paints the spot plates only.
- Colour spaces that break ISO 32000-2 take only their object, not the page, with a note
  naming the clause. A broken CalRGB dictionary, a tint function of the wrong counts, an
  image in a Pattern colour space and an Indexed shading where 8.7.4.4 forbids it are not
  drawn, with a `pdf.content` note; an Indexed mesh over an ICCBased Lab base is drawn; a
  CalGray without `/WhitePoint` is drawn with D50; DeviceN `/All` is drawn as Separation
  `/All` with a note. A Separation or DeviceN whose alternate is a Separation `/All` or
  `/None` no longer refuses its page: drawn as Ghostscript reads it, with a note naming
  8.6.6.4 or 8.6.6.5; over a CalRGB or CalGray that breaks Tables 62 and 63 `cs` is skipped,
  as Ghostscript skips it. One whose alternate is a DeviceN with one colourant in
  `/Colorants` now paints that colourant's Separation (was: `cs` skipped). A DeviceN
  `/Process /ColorSpace` that Table 71 excludes is noted and ignored; one that is, or is an
  `/All` over, a broken CalRGB or CalGray skips `cs`. At `sh` the spaces whose `cs` is
  skipped for a broken CalRGB or CalGray paint nothing and a shading pattern in them skips
  its `scn`, with a `pdf.content` note naming the clause; an image in them is not drawn, as
  Ghostscript does not draw it. A `/DefaultGray`, `/DefaultRGB` or `/DefaultCMYK` that is
  not a default space no longer refuses its page: drawn as without it, with a `pdf.content`
  note naming 8.6.5.6. The skipped `cs` of a forbidden alternate, of an Indexed base or
  `hival`, and an ICCBased `/N` read by its profile name their clause; a Pattern space under
  a Pattern space is noted (8.7.3.3); an ICCBased stream without an ICC header and with
  `/Alternate /Pattern` is read as that Pattern space, as Ghostscript reads it. An Indexed
  mesh over an ICCBased Lab base is interpolated in the base space, where Ghostscript draws
  it unlike the same colours given directly. None of 231 local label and production files
  (608 pages) reaches the converter paths of the Separation `/All` and `/None`, CalRGB,
  CalGray, tint function and Indexed shading changes: every page and plate on `png16m`,
  `tiff32nc` and `tiffsep`, every exit code and message is the same before and after.
- Images the standard allows no longer refuse their page: `/Interpolate` with a stream `/Mask`
  or over an Indexed space with a non-default `/Decode` (drawn without interpolation, where
  Ghostscript interpolates), `/Matte` over a Lab, CalGray, CalRGB, CalCMYK, Separation,
  DeviceN or Indexed parent (de-matted before colour conversion, ISO 32000-2 11.6.5.2;
  Ghostscript differs there by up to 179 levels in the measured cases), and an image in a
  Type 3 glyph shown under a soft mask. An image that breaks the standard takes only itself,
  not its page: an image in a Pattern space, a soft-mask image that is not DeviceGray, is an
  image mask or has its own `/Mask` or `/SMask`, a `/Matte` of the wrong count or over a mask
  of another size, a `/Mask` stream of more than one bit, a CCITTFax, JBIG2 or DCT image whose
  BitsPerComponent contradicts its filter, a JPEG 2000 image with both `/SMask` and
  `SMaskInData`, an inline JPEG 2000 image, an image mask whose BitsPerComponent is not 1:
  not drawn, with a `pdf.content` note naming the clause; a RunLength image of other than 8
  bits, an image mask with `/Mask` or with `/ColorSpace`, an inline JBIG2 image, a `/Matte`
  with a non-number or that is not an array (read as absent), and a CIE-based space written
  in an inline image are drawn as Ghostscript draws them, with the note. `sh` on a Pattern
  space, or on a Separation or DeviceN whose alternate is Indexed, Pattern or DeviceN, paints
  nothing, with a `pdf.content` note (Table 77, 8.6.6.4, 8.6.6.5).
- Pages with an annotation whose `/AP` has no `/N`, or whose `/AP /N` state dictionary has no
  `/AS`, and pages with a shading pattern on a Pattern space are drawn: the broken annotation
  takes only itself; for the shading pattern `scn` is skipped with a `pdf.content` note naming
  Table 77 and the colour before it stays, as Ghostscript does.
- An image mask painted with a shading pattern is drawn (ISO 32000-2 8.9.6.2); it was refused
  with "pattern outside the drawing area".
- An ICCBased image or inline image with a Lab profile and no `/Decode` reads its samples with
  the profile's Lab range when `/Range` differs (Table 65), as fills already do.
- CalGray, CalRGB and CalCMYK group spaces are drawn. An excluded group `/CS` (ISO 32000-2
  11.6.6: Lab, ICCBased Lab, Pattern, Indexed, Separation, DeviceN) refused the page; it is
  now ignored, or its form is not drawn, with a `pdf.content` note.
- `ifpdf-transform`, `Blend::Keep` with a keep-black mode: a page group with a CalGray or
  CalRGB colour space now composes the page, as in the render, so the keep-black correction is
  taken away there as for any other composed page. Before, such a page group did not compose.

#### ifpdf-content

- A pattern given at `scn` that cannot be used no longer refuses the page with
  `pdf.gs_repair`: `scn` is skipped, the colour before it stays, and one `pdf.content`
  warning names the clause, as for a shading pattern on a Pattern space (Table 77). The
  shapes: a shading pattern over a Separation or DeviceN with an Indexed, Pattern or
  DeviceN alternate (8.6.6.4, 8.6.6.5), a tiling pattern that is not a stream (8.7.3.1), a
  `/PaintType` other than 1 or 2 (Table 74), a `/PatternType` other than 1 or 2 (8.7.2), a
  shading pattern without `/Shading` (Table 75), and any other shading pattern whose shading
  cannot be used there. A page with such a pattern is drawn, as Ghostscript draws it, and
  `-dPDFSTOPONERROR` no longer stops on it.
- A Link annotation with `/AP` whose `/C` has 2 or 5 and more numbers (Table 166) is not
  drawn and the rest of the page is, with `pdf.gs_repair`. Under `-dPDFSTOPONERROR` the
  page is refused, as Ghostscript stops. With `/N`, without the switch the page was refused
  as not ready. A Link whose `/AP` has only `/R` was drawn with a `pdf.content` note; it now
  has the `pdf.gs_repair` note and refuses the page under `-dPDFSTOPONERROR`, as Ghostscript
  stops.
- An annotation whose `/Subtype` is absent, undefined or not a name (ISO 32000-2
  Table 166) no longer refuses the page in the default reading: it is not drawn and the
  rest of the page is. Ghostscript reports an error on the shapes measured; the note is
  `pdf.content` where the annotation has an appearance stream to leave out, and the drawn
  `pdf.gs_repair` where there is nothing to draw. The annotation lists for editing,
  conversion and the file information still refuse it.
- A form XObject whose `/Group` has an `/S` other than `/Transparency` no longer reports
  the `group_subtype` feature and gives the form no group (ISO 32000-2, Table 94), with one
  `pdf.by_standard` note naming the form, once per form and page.

#### ifpdf-geometry

- The geometry walk includes an annotation with the NoRotate flag on a rotated page; it
  was skipped.

#### ifpdf-raster

- A dash pattern with a phase far beyond its length (for example `[0 0.0075]` with a phase
  of -3.96e29) no longer keeps the stroke running without end: the pattern starts from the
  phase modulo its length. The picture differs from Ghostscript's by 12 pixels in the
  measured case.

#### ifpdf-render

- A stroke, of a path or of text, in a Pattern space with no pattern set paints nothing
  and the page is drawn, with no warning (ISO 32000-2 Table 73); the page was refused. A
  fill and stroke still fills.
- An image whose `/SMask` is a name (an unknown name, `/None` or a name of the
  `/ExtGState`) is drawn without its soft mask, with a `pdf.content` warning naming
  Table 87; the page was refused.
- An image whose `/SMask` has no `/BitsPerComponent` is drawn with the mask read at 1 bit,
  as Ghostscript draws it, with a `pdf.content` warning (Table 143). An image whose
  `/SMask` has no `/Width` or `/Height` or one below 1, a `/BitsPerComponent` outside 1,
  2, 4, 8 and 16, or a `/Filter` that is neither a name nor an array of names (Tables 87,
  5), is left out with a `pdf.content` warning, and the rest of the page is drawn; the page
  was refused.
- An image whose external file is longer than what the page's image work has left, or
  whose `/FFilter` unpacks past it, is not drawn and the page is, with
  `pdf.external_file`, in every reading, never a stop. Before, the page was refused
  (`render.not_ready` or `render.limit`). The file of a `/Mask` or `/SMask` stream or of an
  image mask still refuses.
- A spot ink whose CMYK equivalent cannot be computed (a tint transform that fails, an
  alternate colour space refused, a `/Colorants` entry not read) no longer refuses the
  page: its plate is painted and it is left out of the composite, with a `pdf.content`
  note naming the ink and the cause. Ghostscript writes the equivalent `0 0 0 0` without a
  message.
- A shading pattern whose `/ExtGState` holds any key no longer refuses the page as not
  ready (ISO 32000-2, Table 75, 11.6.7). `/RI` and `/UseBlackPtComp` apply to the shading's
  colour as at a page's `gs`; `/TR` and `/TR2` are read as on a page (not applied, one
  `pdf.by_standard` note per page); the line, text, device and overprint keys and unknown
  keys are not used, with no message.
- A shading of type 2 to 7 whose function holds a cubic sampled table (`/Order 3`), alone,
  stitched, in an array, with `/Encode`, with more than eight outputs or in a shading
  pattern, is drawn instead of refusing the page (ISO 32000-2, 7.10.2). With a non-default
  `/Encode` the `pdf.by_standard` note stays and the picture differs from Ghostscript by
  up to 255 levels (measure `o3_encode`).
- A shading in an ICCBased space other than Lab with a `/Range` beyond 0 to 1, in a soft
  mask, is drawn instead of refusing the page: the value is restricted to 0 to 1 with
  `pdf.gs_limit`, as outside a soft mask.
- A Type 3 glyph with `d1` that the glyph cache takes is drawn when it fills with a shading
  pattern, or holds an image mask under `/ca` below 1, a blend mode or a soft mask (ISO
  32000-2, 9.6.4); the page was refused. The shapes of the glyph's fills and image masks are
  painted once, with the transparency of the show, so a fill and an image mask that overlap
  under `/ca 0.5` give one shape, as in Ghostscript. A stencil mask painted with a shading
  pattern, where the glyph is not taken by the cache, is drawn by its region. A stroke or a
  `sh` inside such a glyph painted with a shading pattern still refuses the page.
- An annotation with the NoRotate flag on a page whose `/Rotate` is not 0 is drawn keeping
  its orientation (ISO 32000-2, 12.5.3, Table 167), with one `pdf.by_standard` note per
  page; the page was refused as not ready. Ghostscript draws it as without the flag.
  An annotation placed by `/FixedPrint` keeps its own placement.
- A form XObject whose `/Group` has an `/S` other than `/Transparency` (ISO 32000-2,
  Table 94) is drawn as a form without `/Group` instead of refusing the page, with one
  `pdf.by_standard` note naming the form, once per form and page. Ghostscript composites
  such a form as a group, so where its objects overlap under `/ca` below 1 the output
  differs (up to 64 of 255 levels, measure `form.group.foo_ca`). An annotation appearance
  with such a `/Group` is drawn too, with no note.
- A Type 3 glyph with `d1` that holds a text stroke (`1 Tr`, `5 Tr`), or text where the
  glyph cache collects the glyph, is drawn (ISO 32000-2, 9.6.4); the page was refused. So is
  one shown with a shading pattern that holds a path stroke or text (8.6.8). The stroke and the
  text join the glyph's shape, painted with the show's fill colour or pattern, as in
  Ghostscript; a text stroke adds its outline. A text stroke inside such a glyph now takes the
  show's fill colour, not its stroke colour, also on pages that were drawn before.
- `sh` inside a `d1` glyph is ignored, with a `pdf.content` note and an omitted-object record
  of the reason `place`; the page was refused where the glyph cache takes the glyph, and the
  shading was painted in its own colours where it does not. Ghostscript draws nothing of
  such a glyph either.
- A soft mask or a transparency group inside a `d1` glyph no longer refuses the page:
  `/SMask`, `/ca`, `/CA`, `/BM`, `/AIS` and `/TK` set by `gs` there are ignored, with no note
  (ISO 32000-2, 9.6.4), and a form whose `/Group` is a transparency group is drawn as a form
  without `/Group`, with one `pdf.by_standard` note per form and page. Ghostscript draws
  nothing of a glyph with such a form, so the picture differs (on the measured page up to 1800
  pixels on `tiffsep`, 900 on `png16m`, 255 levels at most). A glyph with `d0` is unchanged.
- A Separation or DeviceN tint transform whose evaluation fails (for a type 4 function, for
  example a division by 0, a stack over 256 or an invalid operand) no longer refuses the page.
  On a device that converts the colour through the alternate space (RGB, gray, composite
  CMYK) the fill, stroke or shading is left out whole, with an omitted-object record of the
  reason `colour` and one `pdf.gs_repair` note "error evaluating the tint function: <fault>,
  drawn", as Ghostscript does; on a separation device the spot plate takes the tint as
  before. An image is left out from its first failing sample on; the
  samples painted before it stay, where Ghostscript paints nothing of the image. Under
  `-dPDFSTOPONERROR` a fill or a stroke still refuses the page.
- A Type 3 glyph with `d0` shown under a soft mask at `/TK false`, whose fills overlap, is
  drawn as one object (ISO 32000-2, 9.3.8): its paints compose as a knockout group (11.4.6)
  and are composited once with the show's alpha and soft mask, as Ghostscript does. Where
  the glyph sets its own `/SMask`, its paints from that mask on are left out, the earlier
  ones drawn; a `d0` glyph inside a `d1` glyph that the glyph cache collects leaves its
  parts out from the first overlap on (`unmodelled`). A `d0` glyph group with no mask of the
  show is kept by the standard, with a `pdf.by_standard` note; Ghostscript opens none and
  the picture differs (28 pixels on `tiffsep` at 72 ppi in the measured case).
- A group colour space the engine cannot use no longer refuses the page. An ICCBased `/CS`
  takes its `/Alternate`, else the Device space by `/N` (ISO 32000-2, 8.6.5.5, Table 66),
  with one `pdf.by_standard` note. A broken CalGray or CalRGB `/CS` of a page group is read
  as no `/CS` (`pdf.gs_repair`); a form group with one, or with a space the engine has no
  model for, is left out (reasons `colour` and `unmodelled`).
- An image the engine cannot decode or draw is left out with an omitted-object record, not
  a refused page: reason `image_data` for a decode fault, `image_dict` for a dictionary the
  standard forbids (with a `pdf.content` note naming the clause) and `unmodelled` for an
  allowed shape. Ghostscript draws some of them: a truncated DCT image (60 pixels in the
  measured case), an unfiltered inline image whose data are not W·H bytes before `EI`
  (1120 pixels), `/Interpolate` of an Indexed image over a Lab or ICCBased base, and some
  JPEG 2000, CCITT and JBIG2 images. The content after an inline image whose data fail but
  whose end the syntax finds is drawn, with a `pdf.by_standard` note (8.9.7); Ghostscript
  paints nothing more of the stream (900 pixels in the measured case). `/Interpolate` of a
  JPEG 2000 image with `colr` 17 and of a 16-bit Indexed image is drawn without
  interpolation, with a `pdf.by_standard` note (8.9.5.3).
- A shading the engine cannot draw is left out, `sh` or the paint with the pattern, with a
  record of the reason `shading` (ISO 32000-2, 8.7.4.3), no longer refusing the page. A
  mesh whose first item is not a start and a type 5 lattice with an incomplete last row are
  left out this way, and a shading in a short Indexed space too, where Ghostscript draws
  them (89 to 6743 pixels in the measured cases).
- A show with a font the engine cannot draw is left out, with a record of the reason `font`
  and a `render.unmodelled` warning, no longer refusing the page. A Type0 `/Encoding` name
  outside the predefined CMaps (9.7.5.2) is noted `pdf.content`, and the show is left out;
  Ghostscript substitutes a simple font there.
- An annotation that Ghostscript draws by its own means (a `Square` without `/AP`, a print
  `Link`, an open `Popup`), a valid `/FixedPrint` with no usable media, and a Widget whose
  appearance Ghostscript repairs with a message are left out, with a record of the reason
  `annotation_appearance` and a `render.unmodelled` warning, where the page was refused;
  with `-difPDFDraft` no `render.draft` line is written for them. Ghostscript draws them
  (a Widget's `/MK /BG` background: 10000 pixels in two inks in the measured case). The
  flattening and the black step of the command line still refuse such a page.
- In a PDF 2.0 file the `/BM` of an annotation with an appearance is applied to it (ISO
  32000-2, Table 166); a name outside Tables 134 and 135 is `/Normal`, with a
  `pdf.content` note. `/CA` and `/ca` are not applied. Ghostscript paints the appearance
  without `/BM` (288 samples on `tiffsep`, 144 pixels on `png16m` in the measured case).
- A marked-content sequence that a tiling pattern cell, a soft mask group or a `d1` glyph
  opens and does not close ends with its stream (ISO 32000-2, 14.6.1), with one
  `pdf.by_standard` note. Ghostscript keeps it in effect until the caller's `EMC` (400
  pixels in the measured cases).
- A Separation or DeviceN space with a `/Default*` space as its alternate is drawn as
  written, with a `pdf.by_standard` note (8.6.5.6, 8.6.6.4); Ghostscript differs in the
  measured cases (up to 2500 pixels). A `/Default*` space of a kind the engine does not
  draw, met in a soft mask group, makes the mask zero and leaves the objects under it out
  (`unmodelled`, one record each).

#### ifpdf-text

- The text listing includes an annotation with the NoRotate flag on a rotated page; it was
  left out with a `text.annotation` warning.

### Removed

- The crates `ifpdf-draw` (creating PDF) and `ifpdf-output-intent` (setting, replacing or
  removing output intents), with their codes `draw.*` and the `intents.*` codes of the
  output intent edit (`intents.class`, `intents.no_match`, `intents.page_level`,
  `intents.pdfx_claim`, `intents.profile_header`, `intents.profile_size`,
  `intents.profiles_differ`, `intents.subtype`, `intents.version`); the writer of `-dPDFX`
  and `-dPDFA` is `ifpdf_pdfx::output_intents`.
- The parts edit of `ifpdf-inks` (`ifpdf_inks::parts`, the codes `parts.*`) and the name
  patterns of the ink ticket (`pub mod pattern`, `Ticket::case_sensitive`,
  `Ticket::modified`, `Convert::except`).
- A page as a Form XObject: `Transfer::forms`, `FormOptions`, `FormGroup`, `Stamp`, `Form`,
  `FormBoxes`; the codes `transfer.annotations` and `transfer.page_output_intent`.
- The page tree edits `Document::insert_pages`, `reorder_pages`, `move_page`,
  `set_rotations`, `set_rotate`, `rotate` and `PageSpec`.
- Conversion options of `ifpdf-transform` that the command line does not set:
  `Blend::KeepContent` (with `Groups::keep_content` and `keep_content_paints`),
  `OutputIntentRule::Keep` and `Replace` (with the code `transform.output_intent`),
  `ImageEncode::Dct`, and `ColorTarget::annotation_colors` (with the written counts of
  `AnnotationEntries` and the code `transform.redact_ic`). The annotation colour entries
  stay untouched, as before by default.
- The code `flatten.dpi`, now `flatten.ppi`.

## [0.4.0] - 2026-12-13

More of what Ghostscript 10.08 opens, draws and writes is opened, drawn and written as it
does; where Ghostscript departs from ISO 32000-2, the engine follows the standard and the
page reports `pdf.by_standard`. Each difference is in
[Ghostscript compatibility](docs/guide/compatibility.md), the codes in
[Diagnostic codes](docs/guide/codes.md), the new library calls in
[Using the engine as a library](docs/guide/embedding.md).

### Added

- Cancelling a run: `Cancel::cancel` on the `ifpdf_host::Cancel` flag of
  `Resources::cancel`, or of the render's `Options::cancel`, from any thread stops
  `Separate::run`, the previews and the render within a fraction of a second with the
  error `render.cancelled`; the pages committed before stay in the sink
  ([Cancelling a run](docs/guide/embedding.md#cancelling-a-run)).
- On Unix a raster run interrupted by SIGINT or SIGTERM stops within a fraction of a
  second, removes every file it has written and ends by the same signal, with no message.
  Ghostscript ends by the signal too, but leaves the file of the page in progress
  truncated and, with one file per page, the files of the earlier pages.
- Windows of a page: `Options::window` of `ifpdf-render` and `ifpdf-separate`, and of the
  previews, renders one rectangle of the page raster, every pixel equal to the whole-page
  render, so tiles butt with no seam; `ifpdf_render::geometry` gives the raster size
  without rendering. `Options::translate` moves the page on its medium by any fraction of
  a pixel ([Windows of a page](docs/guide/embedding.md#windows-of-a-page)).
- `-c "<</PageOffset [x y]>> setpagedevice" -f` before the first input moves the page on
  its canvas as Ghostscript does, on the contone raster devices and with `-difPDFProof`.
  `PageOffset` is the only `setpagedevice` key taken; `postscript.setpagedevice` refuses
  it on the 1-bit devices, `inkcov`, `ink_cov`, `nullpage`, `pdfwrite` and `txtwrite`,
  with `-dDownScaleFactor` above 1 and with `-dPDFFitPage`. With anti-aliasing a pixel a
  moved page side ends inside is smoothed, where Ghostscript inks it fully.
- Repeated renders: an `ifpdf_render::KeptDocument` named in `Options::kept` keeps the
  colour links, the decoded images and the page's fill list between the renders of one
  document, so the next zoom or tile of a viewer does less work; the output is the same
  byte for byte ([Repeated renders](docs/guide/embedding.md#repeated-renders)).
- `ifpdf_preview::proof_image_max_k` fills the RGB, RGBA or gray print-proof image row by
  row without a whole composite; the print proof of the command line uses it.
- External stream files: a stream with `/F` reads its data from the file it names,
  decoded by `/FFilter` and `/FDecodeParms` (ISO 32000-2, 7.3.8.2), with
  `pdf.by_standard`, only from inside the folder of the input. An absolute path, a `..`
  or a symbolic link leading out of it, a URL or a missing file give no data and the
  warning `pdf.external_file`. Ghostscript reads no such file without a file-access key,
  and never resolves a relative path against the folder of the input. Saving and
  `pdfwrite` copy the stream as it is. Through the Rust API no external file is read
  until `Document::set_external_files` allows it (`ExternalFiles::Off` is the default).
- `--permit-file-read`, `--permit-file-all` and `-dNOSAFER` widen the reading of external
  stream files as in Ghostscript: the first two to the paths they name (a folder with a
  trailing `/` for the files directly inside it), for the inputs after them; `-dNOSAFER`
  to any local path, before the first input. On Windows an absolute path stays refused.
  `-dDELAYSAFER`, a `<folder>/*` permit and a permit value that lists several paths are
  not mapped.
- `-dNOCACHE` on the raster devices draws glyphs as Ghostscript draws them without its
  glyph cache: text rendering mode 0 and the fill of mode 4 fill the pixel centres of the
  outline at the whole-pixel origin, and a Type 3 glyph with `d1` is cut and stroked as
  when the cache refuses it; any value, `false` too, as in Ghostscript. It has no effect
  with anti-aliasing, is refused with `switch.unsupported` on a page with a CIDFontType0
  font, and does nothing on `pdfwrite`.
- `-sCompression=crle` (Modified Huffman, TIFF Compression 2) on `tiffsep1` and
  `tiffscaled`. `tiffscaled4` refuses it, as it refuses `g3` and `g4`; Ghostscript exits
  0 there and leaves no readable page.
- A fixed canvas on the RGB and gray devices, also with `-difPDFProof`: `-g`,
  `-dFIXEDMEDIA` with `-sPAPERSIZE`, `-dDEVICEWIDTHPOINTS` or `-dDEVICEWIDTH`, and
  `-dDEVICEWIDTH` and `-dDEVICEHEIGHT` (refused there before). Fractional or per-axis
  resolution and `-dPDFFitPage` stay on the CMYK devices only.
- Print annotations without an appearance stream (ISO 32000-2, Table 166, requires one)
  are drawn as Ghostscript draws its own appearance of each, with a `pdf.gs_reading` or
  `pdf.gs_repair` note: the `Square`, `Circle`, `Polygon`, `PolyLine`, `Line`, `Ink`,
  `Highlight`, `Underline`, `StrikeOut` and `Squiggly` shapes, the Note icon of a `Text`,
  the `/MK` border and the one-line value of a text `Widget`, a `FreeText` with its text
  and callout, an open `Popup`, the caption of a `Stamp` of one of the 14 standard names,
  and the solid or dashed border of a `Link`. A few text sizes and key combinations are
  not drawn yet. `pdfwrite -dPreserveAnnots=false` writes each such appearance into the
  page as the render draws it, and a page placed as a form carries the `Link` border.
- A printed `Watermark` with a valid `/FixedPrint` (ISO 32000-2, 12.5.6.22) is placed
  relative to the target media, with `pdf.by_standard`; Ghostscript ignores `/FixedPrint`
  and draws it at its `/Rect`. Without a target media (a canvas of `-dFIXEDMEDIA` or
  `-dPDFFitPage`, flattening, a page placed as a form) it stays refused.
- Diagnostic codes `conform.page_tree`, `pdf.beyond_gs`, `pdf.external_file`,
  `pdf.flate_broken`, `pdf.repair_adler32`, `pdf.repair_header` and `render.cancelled`.
- [Contributing](CONTRIBUTING.md): how a pull request to the public repository is taken
  in, its licence terms and the sign-off every commit carries.

### Changed

- Rust API, breaking for code that builds these structs field by field or matches these
  enums exhaustively: new public fields in `ifpdf_host::Resources` (`cancel`; it is no
  longer `Copy`), `ifpdf_separate::Options` (`window`, `translate`,
  `viewer_appearances`), `ifpdf_render::Keys` and `Geometry`, `ifpdf_content::Outcome`,
  `ifpdf_cos::Decoded`, `ifpdf_color::Notes`, `ifpdf_raster::StrokeWork` and
  `ifpdf_font::Program` (which also gains a private field); new fields of the
  `ColorSpace::IccBased` and `ColorSpace::Separation` variants of `ifpdf-content`; new
  variants of `ifpdf_cos::RepairKind` (`Adler32`, `Header`), `ifpdf_image::JpxColor`
  (`Gray`), `ifpdf_plates::OneBitCompression` (`Mh`) and `ifpdf_color::Equivalent`
  (`Drawn`); `ifpdf_model::Place::ZeroRect` now carries data. `ifpdf_render::Options` and
  `ifpdf_preview::PreviewOptions` are no longer `UnwindSafe` and `RefUnwindSafe`. In the
  `ifpdf::gs` modules of the command-line crate, `Plan`, `Report`, `Opened` and
  `Row` have new fields, `Cond` a new variant, and the `Token` variants `Number`,
  `Literal` and `Delim` carry data.
- The code `annots.zero_rect` is removed: an annotation appearance on a `/Rect` of zero
  width or height is stamped as Ghostscript and the engine raster draw it, moved to the
  `/Rect` corner and not scaled, with `pdf.gs_repair`.
- A null or undefined item of `/Contents` or `/Kids` followed by other items is skipped
  and the items after it are read, with the warning `pdf.beyond_gs` (was: the run
  stopped). Ghostscript draws none of the later streams and finds no page at or after the
  item, so pages after it can have other numbers than in Ghostscript. `pdfwrite` drops
  such `/Kids` items and sets `/Count` to the pages found (`pdf.page_tree`); a PDF/X or
  PDF/A claim of such an input is dropped (`conform.dropped`).
- `-dPDFSTOPONERROR` before an input, on every device but `pdfwrite`: the content kinds
  Ghostscript stops on (listed under the kinds of `pdf.gs_repair` in
  [Diagnostic codes](docs/guide/codes.md)), a null or undefined `/Kids` item or
  `/MediaBox` item, and a null or undefined page `/Group`, `/Contents`, `/Annots`,
  annotation `/Rect` or `/AP`, trailer `/Info` or inherited `/Rotate` give exit 1 and no
  page; Ghostscript writes the pages before them, then exits 1. Inside a soft mask group
  both drop the soft mask and go on; inside a text object or a Type 3 glyph both draw the
  page cut there, and stop only where an annotation appearance runs after the cut.
- `-dPDFSTOPONERROR` before a `pdfwrite` input: the written pages are checked as the
  raster devices read them under the switch, and where Ghostscript `pdfwrite` stops the
  run gives exit 1 and writes nothing; Ghostscript writes the file up to the error, then
  exits 1. The switch now repairs six kinds: Flate data with a wrong adler32 is read
  whole.
- Damaged files read with a warning: Flate data whose adler32 differs from the data is
  read whole (`pdf.repair_adler32`), as Ghostscript takes it; an object stream whose Flate
  data breaks opens with `pdf.flate_broken` and stops only where a lost object is read
  (was: at open), where Ghostscript reads that object as undefined; a `%PDF-` header
  without a version number is read as 1.0 (`pdf.repair_header`; refused under
  `-dPDFSTOPONERROR`); an object above `/Size` of a trailer or cross-reference stream
  is missing (`pdf.size`), also with `-dPDFSTOPONERROR`, where Ghostscript reads and draws
  it; a `/Prev` that points to no cross-reference section keeps the sections read before
  it, where Ghostscript rebuilds the table.
- An entry that refers to an object whose value is itself a reference is read at the
  end of the chain (ISO 32000-2, 7.3.10): in page boxes, `/Rotate` and `/UserUnit`, the
  page tree, `/Contents`, `/Resources`, `/Annots`, graphics state values, forms, images,
  shadings, patterns, soft masks and optional content. Ghostscript reads many of them as
  absent or does not draw the object; the page then reports `pdf.by_standard`.
- A transfer function in an ExtGState (`/TR`, `/TR2`) is ignored on every device, as
  deprecated in PDF 2.0, with one `pdf.by_standard` per page (was: `render.not_ready`);
  Ghostscript applies it. A shading pattern's ExtGState still refuses one.
- Text at font size 0 or with `Tz 0` draws no glyph and moves the text position by the
  character and word spacing (ISO 32000-2, 9.4.4), with `pdf.by_standard` where a glyph
  follows such a move; Ghostscript does not move, so later glyphs stand elsewhere. It was
  drawn as Ghostscript draws it.
- Strokes: the page reports one `pdf.by_standard` with the number of strokes that
  Ghostscript draws otherwise: by its stroke adjustment below 150 dpi, its one pixel per
  row for thin lines, its solid stroke for dashes under half a pixel or its text-space
  pen for text strokes; the message names the clause and what Ghostscript does.
- Fonts that are not embedded: a non-symbolic font without `/Encoding` (in rendering a
  `/Type1` font) is read by StandardEncoding in rendering as in `txtwrite` (ISO 32000-2,
  9.6.5.1), with `pdf.by_standard` where a glyph differs; Ghostscript with a TrueType
  substitute such as Liberation Sans in its font map reads it by WinAnsiEncoding. A
  substitute fitted to `/Widths` takes `/MissingWidth` as it is for a code outside
  `/FirstChar`…`/LastChar`, and a negative fitting factor does not reverse the advance,
  each with `pdf.by_standard`; Ghostscript scales the one and reverses the other, so
  later glyphs stand elsewhere.
- `txtwrite`, a simple font with a bare CFF program whose FontMatrix is not
  [0.001 0 0 0.001]: the text size is the size and each glyph advances by its `/Widths`
  width (ISO 32000-2, 9.2.4); Ghostscript writes 1000/2048 of both.
- 1-bit output: on `pbmraw` and `pngmono` without `-difPDFProof` and on `tiffsep1`, on a
  page without transparency, every paint but some 8-bit images goes to the screen at the
  16-bit level of its colour, as in Ghostscript, also through `-sDeviceLinkProfile` on
  `tiffsep1`; an 8-bit image with an unusual `/Decode` goes at the 8-bit sample of its
  decoded value, as in Ghostscript. A coloured tiling pattern is screened in the phase of
  the page, where Ghostscript anchors the screen at the cell; a page with a `/BM` array or
  another group colour space is composed by the standard and screened from its 8-bit
  composite, where Ghostscript keeps 16 bits.
- Page selection: `-sPageList` pages past the end of a document are skipped with one
  warning per input (`pages.not_found`; was an error), where Ghostscript prints an error
  block for each, and give exit 1 and no page under `-dPDFSTOPONERROR`, where Ghostscript
  writes the pages before them, then exits 1; a number above 2147483647 is refused
  (`pages.list`), where Ghostscript reads it modulo 2^32. `pdfwrite` leaves out a selected
  page with a null or undefined `/MediaBox` item, as Ghostscript does, and gives
  `pages.none` when none is left, where Ghostscript writes an empty Letter page. A page
  `pdfwrite` writes whose `/MediaBox` or `/CropBox` is not of four items refuses the run,
  where Ghostscript writes the pages before it, then exits 1.
- A page with no `/MediaBox` as Ghostscript reads it (none on its path, or one Ghostscript
  reads as absent) takes the current page size, as in Ghostscript, with `pdf.gs_repair`:
  Letter or the size of `-sPAPERSIZE`, `-dDEVICEWIDTHPOINTS` or `-g` at the start of an
  input, then the size of the page drawn before it.
- `pdfwrite`: a page object that stands in the page tree more than once is written once
  per occurrence with the values Ghostscript reads, as Ghostscript `pdfwrite` does; the
  engine keeps that reading at any distance between the occurrences, Ghostscript only
  while fewer than about 200 objects were read between them. Without an annotation switch
  every annotation is copied as it is, where Ghostscript writes those outside its kept set
  into the page content. Under `-dPDFX` a BleedBox is written only where the TrimBox is,
  where Ghostscript writes one equal to the MediaBox, and an ArtBox is kept, where
  Ghostscript moves it to the TrimBox under `-dPDFX=3`; a TrimBox, ArtBox or BleedBox that
  is not an array is removed under every `-dPDFACompatibilityPolicy`.
- A spot colourant beyond the number Ghostscript counts from the page resources is
  painted like any other (ISO 32000-2, 8.6.6.5): its own plate on `tiffsep`, its
  alternate on a composite device, with one `pdf.gs_limit` note; Ghostscript leaves it off
  its separation. A DeviceN colourant named `All` is still dropped.
- More damaged page content is drawn as Ghostscript draws it, with `pdf.gs_repair`:
  operand faults of `Tj`, `TJ`, `'`, `"`, `re`, `m`, `l`, `c`, `v`, `y` and `d`; unknown
  operators and stray tokens; text operators outside a text object and path operators
  inside one; `Tf` of a font the resources do not hold (Helvetica); names with `#00`;
  numbers beyond the 32-bit float or 64-bit integer range; forms and images with unknown
  filters or broken Flate data; font programs with such filters or of broken shapes;
  colour spaces that do not parse, short `/Indexed` tables, tint transforms with too few
  results and `/CA` outside [0, 1]; widgets without a field. The full list is under the
  kinds of `pdf.gs_repair` in [Diagnostic codes](docs/guide/codes.md).
- Colour read as Ghostscript reads it: an `/Indexed` `hival` written as a real, as that
  integer (`pdf.gs_reading`); an ICCBased space whose `/Alternate` does not parse, as
  without it, though an image in it still refuses the page, where Ghostscript leaves the
  image out; an ICCBased space whose `/N` disagrees with its profile, by the profile in
  rendering, with unset components 0, where Ghostscript keeps K at 1; colorant names cut
  at a `#00` byte to `All` or `None`, as plain names, though `pdfwrite` copies the colour
  space unchanged, where Ghostscript writes the cut name.
- Inside `BX`…`EX` a name that is several operators written together is skipped with its
  operands (ISO 32000-2, 7.8.2), with `pdf.by_standard`; Ghostscript runs `fQ` and `EXQ`
  there as their operators.
- Read by the standard with `pdf.by_standard`, where Ghostscript draws nothing or draws
  otherwise: a stream whose first filter is `/Crypt` `/Identity` in a file without
  `/Encrypt`; a JPEG 2000 image whose `colr` boxes are all of EnumCS 19 or method 4, by
  its channel count; a name found in an ancestor's or the page's resources under a null or
  undefined `/Resources`, also with `-dPDFSTOPONERROR`, where Ghostscript stops.
- Annotations by the standard, where Ghostscript draws otherwise: the `/RD` of a `Square`,
  `Circle` or `FreeText` as left, top, right, bottom; a text `Widget` with `/Q 2` right
  justified; the `/DA` font looked up first in `/AcroForm /DR`; a `FreeText` callout only
  under `/IT /FreeTextCallout`; a null `/BS`, `/BS /S`, `/Border` or `/C` of a `Link` read
  as absent; a print `Link` with `/AP` drawn by its appearance alone, where Ghostscript
  strokes a border first.
- A content number of 256 characters or more keeps its value, and a path point beyond
  ±2²³ device pixels is drawn by its exact geometry, each with `pdf.gs_limit`;
  Ghostscript reads such a number from what follows its first 256 characters and draws
  such a path otherwise.

### Fixed

- A profile switch given twice before the first input: only the last value is opened and
  checked, as in Ghostscript; an earlier missing file or a profile of another colour
  space no longer stops the run.
- On the CMYK composite devices (`tiff32nc`, `pamcmyk32`, `tiffscaled32`, `jpegcmyk`) a
  glyph on a page with transparency is drawn as the same bitmap as on an opaque page, as
  Ghostscript draws it there; the separation devices keep the outline fill.

## [0.3.0] - 2026-12-10

The first version on crates.io. The new devices are described in
[Output files and determinism](docs/guide/output.md), the differences from Ghostscript
in [Ghostscript compatibility](docs/guide/compatibility.md), the codes in
[Diagnostic codes](docs/guide/codes.md).

### Added

- crates.io: the program is the crate `ifpdf`, installed with
  `cargo install --locked ifpdf`; the libraries are the `ifpdf-*` crates, released
  together at one version.
- Text extraction: the `txtwrite` device writes the text of the selected pages in the
  format of `-dTextFormat`: 0 and 1 XML with the positions of strings and characters,
  2 UTF-16LE text, 3 UTF-8 text laid out in lines (the default), 4 XML with
  per-character attributes; another value is refused (exit 1). The Unicode of a glyph
  comes from the font's `/ToUnicode`, then the glyph name or the CJK collection, then
  the character code. It is written as Unicode scalar values, where Ghostscript writes
  UTF-16 units.
- RGB and gray devices with downscaling: `tiffscaled24` and `tiffscaled8`, the files of
  `tiff24nc` and `tiffgray` with `-dDownScaleFactor` 1 to 8 applied, also as a print
  proof with `-difPDFProof`.
- 1-bit devices: `tiffsep1` (one bilevel TIFF per plate, each ink through its default
  screen), `pbmraw` and `pngmono` (the gray image through the default screen),
  `pngmonod`, `tiffscaled` and `tiffscaled4` (error diffusion of the gray or CMYK
  image, with `-dDownScaleFactor` and `-dMinFeatureSize`). `-sCompression` on the 1-bit
  TIFF devices takes `none`, `lzw`, `pack`, `g3` and `g4`; `tiffscaled4` refuses `g3`
  and `g4`, and `crle` is refused on all three. Halftones of the file (`/HT`) are not
  used.
- Reading: object streams and cross-reference streams are read under `LZWDecode`, a
  chain of filters and the TIFF or PNG predictors, not only under `FlateDecode`;
  `startxref` may point at a comment before the cross-reference section (warning
  `pdf.startxref`).
- Two repairs that drop objects, done only with `--repair`, as the three where
  Ghostscript picks one of several candidates: an object body that cannot be read at a
  correct cross-reference entry (`pdf.repair_body`), and an object stream with an
  unknown filter or broken Flate data (`pdf.repair_objstm`). Without `--repair` the run
  stops with an error.
- Diagnostic codes `pdf.missing_object`, `pdf.name_nul`, `pdf.reference_range`,
  `pdf.repair_body`, `pdf.repair_number` and `pdf.repair_objstm`.

### Changed

- `tiffscaled32` renders at 600 dpi without `-r`, as Ghostscript does (was 72); the
  other `tiffscaled` devices have the same default.
- A reference to an object the file does not define is read as null, with the warning
  `pdf.missing_object`, and an entry that is null counts as absent (ISO 32000-2, 7.3.7
  and 7.3.10); many such entries were refused before. A page `/Resources`, `/MediaBox`,
  `/CropBox` or `/Rotate` is then inherited from the nearest ancestor with a value. In
  optional content the defaults of the standard apply: `/BaseState` is `ON`, an OCMD
  `/P` is `AnyOn`, the configuration's `/Intent` is `View`, and an OCMD whose `/OCGs`
  is such an entry is visible. Where Ghostscript gives another result, the page
  reports `pdf.by_standard`.
- Damaged files read with a warning: a reference with a generation above 65,535 or an
  object number out of range is null (`pdf.reference_range`); `#00` in a name is the
  byte 0 (`pdf.name_nul`); a number in exponent form in an object, such as `5e1`, is a
  real number (`pdf.repair_number`); Flate data shorter than its 2-byte header is
  truncated data (`pdf.flate_truncated`).
- `-dPDFSTOPONERROR` repairs five kinds (numbers in exponent form added), with
  `--repair` also object streams with an unknown filter or broken Flate data; any other
  repair is refused with exit 1.
- Page content that Ghostscript reports as an error and repairs (`pdf.gs_repair`).
  Rendering draws these kinds as Ghostscript draws them: a colour operator with too few
  operands or an operand of the wrong type; text shown at font size 0 or `Tz 0`; a form
  that calls itself; a name the resources do not hold at a colour space, graphics
  state, pattern, shading, XObject or optional content operator; a number in exponent
  form; a form or an image with a filter such as `/XXXDecode`; an annotation `/Rect` of
  zero width or height; `/DCTDecode` data that is PNG data, empty, without an image or
  without the end-of-image marker; image data shorter than its declared size. Rendering
  without the `draft` option fails the page on any other kind, and the refusal names
  the kind. The exact shapes are in the `pdf.gs_repair` row of
  [Diagnostic codes](docs/guide/codes.md).
- Null items and items that refer to an undefined object in the `/Annots`, `/AS`,
  `/OutputIntents`, `/Contents` and `/Kids` arrays are read as Ghostscript reads them
  where it loses nothing else (`pdf.gs_repair`; `pdf.missing_object` once per read of
  the array); a null item followed by content streams or page tree items stops the
  run. `nullpage` and `txtwrite` print the warnings of opening a file, as the raster
  devices do.
- The code `pdf.gs_accepted` is removed: a name missing from the resources of a form
  and taken from the calling streams is reported as `pdf.gs_repair`.
- A soft mask set inside a Type 3 glyph that uses `d0` starts with the text colour,
  converted into the group colour space and then into luminosity (ISO 32000-2, 9.6.4
  and 11.6.5.1); the page reports `pdf.by_standard`.
- Rust API: `ifpdf_cos::RepairKind` has three new kinds, `Number`, `Body` and `Objstm`.
- `--memory`: on Linux the default is ¾ of the cgroup memory limit when that is lower
  than physical memory; `ifpdf_host::physical_memory()` returns the lower of the two.

### Fixed

- Rendering and separation of a page in several passes stay within the memory limit
  (`--memory`, `Limits::memory` in the Rust API): the transparency work of a band and
  the buffers of the page writers count against it. Separation stops with
  `separate.limit` when the writers' reserve alone reaches the limit.
- New objects of an edit, a transfer or a compact save are numbered above every number
  the source file refers to, so a reference of the source to an undefined object does
  not come to point at a new object.

## [0.2.0] - 2026-12-08

### Changed

- The program and its command are `ifpdf`; release 0.1.0 named them `if-pdf-engine`.
  The repository is `fisyuk/if-pdf` (was `fisyuk/if-pdf-engine`, which redirects), and
  the release archives are `if-pdf-<version>-<target>`. The crates are `ifpdf-*` (were
  `pdfe-*`), the command-line crate is `ifpdf`.

## [0.1.0] - 2026-12-07

The first version. Each feature, and whether it is reached through the command line or
only through the Rust API, is described in [What the engine does](docs/guide/features.md);
the command line in [Command line](docs/guide/cli.md) and
[Ghostscript compatibility](docs/guide/compatibility.md).

### Added

- Reading: a PDF parser of its own (classic and stream cross-reference data, incremental
  updates), stream filters with a budget on decoded bytes, the document model and the
  content interpreter. Damaged input gives an error, not a crash.
- File facts without rendering: the `info` subcommand reports inks, fonts, images,
  transparency and layers as JSON, described by a JSON Schema
  ([info-schema.json](docs/guide/info-schema.json)).
- Rendering to plates: paths, strokes, colour spaces up to DeviceN, ICC colour, images
  (DCT, JPEG 2000, JBIG2, CCITT), text through FreeType with substitutes for fonts that
  are not embedded, shadings, patterns, transparency, overprint, optional content and
  annotation appearances; rendering in bands at device resolution. Colour follows
  ISO 32000-2 where Ghostscript departs from it: DeviceGray, CIE-based spaces, rendering
  intents of groups and soft masks, ink names, ICC profiles that cannot be used, the
  page group colour space, blend modes and black point compensation. On the CMYK raster
  devices, switches that leave out objects of a kind, turn off overprint or
  transparency, set rendering intents, profiles and black preservation by object kind,
  convert through a proof or device link profile, and keep black text and vectors black.
- RGB and gray devices (`png16m`, `jpeg`, `pnggray` and others): the page in the device
  colour space by the standard, or a print proof made from the plates with
  `-difPDFProof`; the files carry their colour profile.
- Separations: CMYK and spot plates as TIFF, PNG or JPEG files, 8 or 16 bits per sample,
  or as PSD; a composite image and a preview built from the plates. On the command line:
  the `tiffsep`, `tiff32nc`, `tiffscaled32`, `tiff64nc`, `pamcmyk32`, `psdcmyk`,
  `psdcmyk16`, `jpegcmyk`, `inkcov` and `ink_cov` devices, with downscaling, a
  fractional or per-axis resolution, a fixed canvas and a page fitted to it.
- Documents and writing: changes in transactions, full writing that copies untouched
  objects byte for byte, incremental writing, object and cross-reference streams; on the
  command line, the `pdfwrite` device.
- Whole-document changes on `pdfwrite`: downsampling and recompressing images, colour
  conversion to CMYK, gray or RGB (output intents and the PDF/X and PDF/A claims are
  dropped with a warning), keeping black text and vectors black, embedding fonts, text
  to outlines, keeping, removing or stamping annotations, repairing damaged input, and
  lowering the PDF version to 1.3–1.7 with `-dCompatibilityLevel` (transparency
  flattened below 1.4, optional content resolved below 1.5). Transparency flattening
  also in the Rust API.
- Editing: several edits of one document written in one pass; pages, page boxes,
  rotation, content above or below a page, resources, annotations, and edits of one
  span of a content stream.
- Moving between documents: a page as a form or as a page, with annotations, form
  fields, optional content and output intents.
- Creating (Rust API): new documents with inks, overprint, transparency, layers, forms,
  embedded font subsets and images.
- Inks and colour edits: the list of inks, replacing a spot ink with process colours,
  rule-based changes of overprint and colour, output intents.
- Print standards: a check by the parts of ISO 15930 (PDF/X), and keeping or dropping a
  claim of PDF/X conformance when a document is written, also on `pdfwrite`; a check by
  ISO 19005-1, -2 and -3 (PDF/A) at levels A, B and U, and conversion to PDF/A; on the
  command line `-dPDFA` writes PDF/A-1b, -2b or -3b. Conversion to PDF/X: `-dPDFX`
  converts to PDF/X-1a or PDF/X-3 in PDF 1.3 or to PDF/X-4 in PDF 1.6, with page boxes,
  the output intent and claims of a definition file, and the PDF/X-4 claim when the
  file conforms.
- Licenses of the third-party parts of the binary: [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).
