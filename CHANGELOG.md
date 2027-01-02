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

## [Unreleased]

Changes in `main` since 0.6.0. The version number changes only with a release.

### Added

#### ifpdf

- `pdfwrite` with `-sColorConversionStrategy=Gray` or `=RGB`, also under `-dPDFA`, converts
  documents with spot colours (Separation, DeviceN, NChannel), Indexed colour and
  uncoloured patterns over a base colour space. Before, such a document stopped with
  `transform.not_ready`. A spot ink stays an ink: its alternate space goes to DeviceGray or
  DeviceRGB and its tint transform is sampled anew; an Indexed table is written in the
  components of the target. Soft masks keep their colours as written.
- Warning `version.changed`: the file written at an older PDF version has samples rounded
  to 8 bits, or keys that an older reader ignores (`/VE`, `/UseBlackPtComp`, `/HTO`, a
  page's `/OutputIntents`, keys of transparency that could not be removed).
- `tiff32nc`, `tiff64nc`, `tiffscaled32`, `tiffscaled4`, `tiff24nc`, `tiffgray`,
  `tiffscaled24`, `tiffscaled8` and `tiffscaled` write one TIFF of all pages, over all inputs,
  when the output name has no page number, as Ghostscript does; before, more than one page
  stopped with `output.template`. PageNumber holds the page index from 0 and the number of
  pages, where Ghostscript writes 0 as the number; a file of one page has neither
  NewSubfileType nor PageNumber, where Ghostscript writes both. `tiffsep`, `tiffsep1`,
  `psdcmyk` and `psdcmyk16` still need `%d` for more than one page, as does a TIFF device
  whose output is not a regular file, such as `/dev/null`.
- `-dBlackText` and `-dBlackVector` work with `-sColorConversionStrategy=Gray` and `=RGB`:
  black is written `0 g` and white `1 g`, as Ghostscript writes them. Under a
  `/DefaultGray` with `=RGB` the engine writes `0 0 0 rg` and `1 1 1 rg`, where
  Ghostscript writes `0 g` and `1 g`. Before, such a run stopped with
  `transform.not_ready`.
- `-dPDFSETTINGS=/screen`, `/ebook`, `/printer`, `/prepress` and `/default` work on
  `pdfwrite`; before, each stopped the run with `switch.unsupported`. A set applies what it
  changes against `/default`, so `/default` changes nothing, and an explicit switch wins
  over the set in any order. `/screen` and `/ebook` convert colour to RGB, write PDF 1.5
  and downsample images to 72 and 150 ppi; `/printer` and `/prepress` keep colour,
  downsample to 300 ppi and embed fonts. All four write lossless photographs as JPEG
  and encode JPEG images with a mask or a colour key again. `/screen` and `/ebook` stop on
  a file that `-sColorConversionStrategy=RGB` cannot convert.
  A part of a set that the engine does not do is named in a `switch.ignored` warning, an
  error with `-difPDFStrict`; unlike Ghostscript, colours are not tagged with ICC profiles.
  Where a file cannot be lowered to 1.5, `/screen` and `/ebook` keep its version and warn.
- The output of a set can be larger than the input, above all under `/screen` and `/ebook`
  with spot inks, whose tint functions are written as tables of samples in RGB.
- `ifpdf info` lists the alternate layer configurations of a file (`/OCProperties`
  `/Configs`, the variants of a job in PDF/X-4) in the new key `alternate_configs`: name,
  order, radio-button groups and, for each layer, its `default` and `print` states, `locked`
  and `unchanged`. Ghostscript does not read `/Configs`, and the command line
  draws nothing by them.
- The warning `transform.uncalled` of a colour conversion of `pdfwrite`. It counts and names
  the forms and images left out because nothing paints them ("left out, as nothing paints
  them"), and the objects that no page shows and that stay as written ("not converted in
  full: N objects that no page shows").
- `-dSAFER` now acts: anywhere on the line, with any value but `false`, no input reads its own
  folder unless a permit names it. With it a server can keep the uploads of all users in one
  folder: an upload that names another one (`/F` of a stream, `file` of a pdfmark definition
  file) does not read it. An input that names itself is refused too, where Ghostscript lets it
  read itself with no permit. `ifpdf::run`, `GS_OPTIONS` and `ifpdf info -dSAFER` take the
  switch; `ifpdf info` does not read `GS_OPTIONS`. The guide has a new section, "Untrusted
  input".
- `--permit-file-read` and `--permit-file-all` take the forms of Ghostscript: a list split at
  ":" (on Windows ";"), a star as the last character for every path that begins so, at any
  depth (`<folder>/*`), any other star for a run of characters without a separator, `*` alone
  for every path. A symbolic link in a permitted folder that leads out of it stays refused,
  where Ghostscript reads it. The other differences are in the guide, "Ghostscript
  compatibility".
- `-dDELAYSAFER` before the first input permits every local path, as `-dNOSAFER` does.
- `-dSubsetFonts=false` on `pdfwrite` writes the whole programs of the simple fonts that
  the run embeds; before, it was ignored with a `switch.ignored` warning (an error with
  `-difPDFStrict`). CID fonts stay subsets, as in Ghostscript. Unlike Ghostscript, a whole TrueType program is written with
  one symbolic `cmap` and the font has no `/Encoding`, and whole programs over 64 MiB in
  one file give way to subsets, with the warning `transform.embed_limit` (an error with
  `-difPDFStrict`).
- Symbol and ZapfDingbats are embedded where the standard 14 fonts are (`/printer`,
  `/prepress`, PDF/A, PDF/X); before, they stayed unembedded with the warning
  `transform.embed_unavailable`. They get a `/ToUnicode`, which Ghostscript does not write
  for them.
- Fonts whose dictionary is written directly in the resources are embedded; before, they
  stayed unembedded with the warning `transform.embed_unavailable`.
- `ifpdf info` prints `page_output_intents`: the pages that have output intents of their
  own, equal sets grouped.
- The RGB and gray raster devices take `-r` with a fraction and with one value per axis
  (`-r100.5`, `-r150x300`), with and without `-difPDFProof`; they took one whole number.
  The PNG and JPEG files record the resolution of each axis.
- `-dPDFFitPage` and `-dFitPage` place the page on the canvas on the RGB and gray devices
  too, as on the CMYK devices.
- `-sNupControl` with an empty value or `1x1` is taken on the RGB and gray devices, with no
  effect.
- `-dDownScaleFactor` from 1 to 8 on `png16m`, `pngalpha`, `png16malpha`, `pnggray`, `jpeg`
  and `jpeggray`: each block of N × N pixels becomes one, and the file records the
  resolution divided by N. Unlike Ghostscript, `jpeg` and `jpeggray` record that
  resolution as the JFIF density, to the nearest whole ppi (Ghostscript writes the whole
  part of `-r`, not divided by N), and `pngalpha` and `png16malpha` weight the colour of a
  block by its alpha, so an edge keeps the colour of its object (Ghostscript averages
  without the weight, which darkens or lightens the edges). `tiff24nc` and `tiffgray` take
  the switch with any value and ignore it, as Ghostscript does.
- `-dFILTERIMAGE`, `-dFILTERTEXT`, `-dFILTERVECTOR` and `-dNOTRANSPARENCY` on the RGB and
  gray devices. `-dFILTERVECTOR` leaves out fills and strokes under anti-aliasing too,
  `pngalpha` by default included, where Ghostscript leaves out shadings only.
  `-dFILTERIMAGE` on `pngmono` keeps text, which Ghostscript drops there.
- `-dOverprint=/disable` acts in the print proof of the RGB and gray devices: every object
  knocks out.
- `-dBlackText`, `-dBlackVector`, `-dBlackThresholdL` and `-dBlackThresholdC` on the RGB and
  gray devices. Without `-difPDFProof` black is the black of the device, not K alone:
  0, 0, 0 on `png16m` and 0 on `pnggray` with the built-in profiles, under overprint mode 1
  too.
- `-dPreserveOverprintSettings=false`, `-dUCRandBGInfo=/Remove` and
  `-dTransferFunctionInfo=/Remove` work on `pdfwrite`; before, each stopped the run with
  `switch.unsupported`. They remove `/OP` and `/op`; `/BG`, `/BG2`, `/UCR` and `/UCR2`;
  `/TR` and `/TR2` from every graphics state, before colour conversion, black paint and
  flattening. Unlike Ghostscript, `/TR` of a soft mask stays.
- `-dHaveTransparency=false` works on `pdfwrite`; before, it stopped the run with
  `switch.unsupported`. A transparent page becomes one image at `-r`, 720 ppi without it, in
  the colour of `-sColorConversionStrategy`, else DeviceCMYK through the CMYK output intent,
  else DeviceRGB; Ghostscript writes DeviceRGB also beside a CMYK output intent. An output
  intent that a definition file or `-c` sets counts too, in place of that of the input. The
  image follows `-dRenderIntent`, `-dVectorIntent`, `-dTextIntent`, `-dImageIntent`,
  `-dKPreserve` and `-dBlackPtComp`, which is on without the key, also under `-dPDFX=4`,
  `-dPDFA=2` and `=3`. Its printed annotations are drawn into the image, so links whose
  border prints are lost. Unlike Ghostscript, the other annotations stay, links of border
  width 0 among them, a CMYK image keeps spot inks as `/DeviceN`, and two different
  resolutions in `-r` are refused.
- `-dAutoRotatePages=/PageByPage` and `/All` work on `pdfwrite`; before, each stopped the
  run with `switch.unsupported`. They set `/Rotate` by the direction of the text. Unlike
  Ghostscript, a string that leaves the page or the clip counts by its characters inside,
  and annotations that do not print do not count.
- `-dFastWebView` writes a linearized file (ISO 32000-2, Annex F), with `%d`, `-dPDFA` and
  `-dPDFX` too; before, it was refused with exit code 1. The objects get new numbers, and
  the file has cross-reference tables and no object streams, so `-dWriteObjStms=true` and
  `-dWriteXRefStm=true` with it give `switch.ignored`. A document that cannot be linearized
  is written as an ordinary file with the warning `pdf.linearization`. The differences from
  Ghostscript are listed in `docs/guide/compatibility.md`.
- `-c` takes pdfmarks: `-c "[/CropBox [24 72 559 794] /PAGES pdfmark" -f in.pdf` crops the
  pages that have no crop box of their own, `in.pdf -c "[/Title (New) /DOCINFO pdfmark"`
  sets the title. Before, such a text was refused. A mark may be split over two `-c`, and it
  runs at its place on the line: before an input it leaves the input's own document
  information and view settings, behind it it replaces them. Devices other than `pdfwrite`
  read the marks, and their output stays the same.
- Four more kinds of pdfmark, in `-c` and in definition files: `/PAGES` (the crop of pages
  without one), `/PAGE` (the crop, trim and bleed box of one page), `/OUT` (bookmarks) and
  `/DOCVIEW` (page mode, page layout and the opening page).
- The error of an operator outside the subset lists the operators there are.
- The device `bbox`: for each selected page `%%BoundingBox:` and `%%HiResBoundingBox:` on
  standard error, as in Ghostscript, at 4000 ppi without `-r`. The box comes from the page
  content: no page is rendered and no file is made. White marks do not count; with the new
  switch `-dWhiteIsOpaque`, which acts on `bbox` alone, they do. `-dFILTERIMAGE`,
  `-dFILTERTEXT`, `-dFILTERVECTOR`, `-dBlackText` and `-dBlackVector` are refused on it with
  `switch.unsupported`.
- In the box of `bbox` a dash of length 0 with butt ends counts as the line across the path.
  A line of width 0 along a side or an edge of a clip counts; one whose coordinates lie
  thousands of points from the origin, brought back by `cm`, can be left out or cut short.
  Stroked text under a matrix without an inverse does not count, as the page does not show
  it.
- `bbox` stops with `geometry.limit` on a damaged or hostile page whose box takes more than
  a fixed amount of work or memory, for example one with very many dashed curves or very
  many tints of a very long ink name. No key raises these bounds.
- The box of `bbox` is not always that of Ghostscript, for example for text at a low
  resolution, where the engine gives the box of the glyph outlines. The differences are
  listed in [Ghostscript compatibility](docs/guide/compatibility.md).
- `ifpdf info` shows the note `info.content_lost`.
- `-dUsePDFX3Profile` on `pdfwrite` with `-sColorConversionStrategy=CMYK`: the colours go to the CMYK
  profile of the output intent the key names in the first input, whether the file claims PDF/X or
  not. `=false` gives the built-in profile. Until now the key was refused. Ghostscript takes that
  profile as the source of DeviceCMYK instead.
- `-dNoOutputFonts` has a new warning, `transform.text_knockout`, one line for each font.
  At `/TK false` a `d0` glyph of a Type 3 font with several paints, under overprint (`op`
  or `OP`) and with no transparency, is written paint by paint, as Ghostscript does, and
  where the paints overlap the output can differ from the source (ISO 32000-2, 9.3.8).
  Before, there was no message.
- `--limit=<name>=<count>` sets the limit of page rendering that a refusal `render.limit` names:
  `work`, `pixels`, `image_work` or `shade_pieces`. It may repeat, and the last one of a name
  applies. The count is taken as given at every resolution; with anti-aliasing, `work`, `pixels`
  and `shade_pieces` grow with a supersampled raster of more than 600 ppi as their defaults do.
  A wrong name or count is refused with `switch.value`; for `memory` there is `--memory`.
- `ifpdf info` prints `print_set` for each layer, and for each alternate configuration its
  `intents` and the `counts` of its layers.

#### ifpdf-blend

- `Work::spend_row`: counts the samples of one row or mark and the price of reaching it.
- `Stack::mark_part`, `Stack::mark_noted` and `Stack::pop_between`: compositing of an object
  that paints some pixels only in part.

#### ifpdf-color

- `Function::extent`: the least and the greatest value of each output over an interval of the
  inputs, where they can be proved.
- `function::Budget`: a `Reader` whose `work` is one pays for the objects it reads too, not only for
  the bytes it decodes. `Reader` has a type parameter for it, by default `Work`, as before.
- `Converter::group_walk`, with `GroupWalk` and `GroupTaken`: the space a transparency group
  `/CS` takes, by the same walk as the painting.
- `Converter::image_numbers` tells what the samples of an image in an ICCBased space stand
  for, and `Converter::convert_sample` converts a sample, which the `/Range` of the space
  clamps only where a non-Device `/Alternate` stands in for the profile.
- `Spent::gray_device` and `Spent::gray_profile` count the DeviceGray and the ICCBased gray
  events of `Spent::gray_exact` apart.
- `Converter::compose_under_proof`, called before the first conversion of a page that goes to the
  transparency compositor: under `Overrides::proof` its colours go to the proof profile as to the
  output profile of a device. `Converter::page_convert` gives the conversion of the finished page
  to the output profile, and `Converter::is_page_space` tells whether a group space is the page's
  own.
- `Converter::icc_ranges`, with `IccRanges`: how the numbers of an ICCBased space are read, a
  colour, an entry of an Indexed table and an image sample.
- `ShadeSpace::clamp` and `ShadeSpace::entry` give the ranges a shading colour is clamped
  to and those of an Indexed table entry; `ShadeSpace::is_leaf` and `ShadeSpace::is_lab`
  say what the numbers of the space are.
- `DeviceLink::damage`: what is missing in a damaged device link profile, which is read
  without it.
- `Converter::image_entry` gives the colour of an `Indexed` image entry from components of
  the base space, also components between those of two entries.

#### ifpdf-conform

- `check_cancellable`: `check` with a cancel flag (`ifpdf_host::Cancel`). A flag set by the time
  the call returns gives the error `conform.cancelled`, whatever the check found
  (`docs/guide/embedding.md`, "Cancelling a run").
- `Collector::cancel`, the flag of the check for the loops of a `RuleSet`, and
  `Error::cancelled`.
- The note `conform.null_item` (constant `NULL_ITEM`): null items of a page's `/Annots` are
  passed over, and the verdict does not change.
- `broken_rules` and `same_claim`: what `Guard::save` calls a broken claim, for a caller who writes
  the file by other means and has the reports of before and after the edit.

#### ifpdf-content

- `Interpreter::image` reads an image XObject without page content.
- `Interpreter::set_ink_definitions`, off by default: a run records in `Inks::further` (of the
  new type `Further`) the spaces it sets whose colorants other spaces registered before, and
  `Inks::further_cut` says that a bound ended the recording.
- `colorant_entries` reads the `/Colorants` entries of a DeviceN space for the inks asked.
- `Feature` variants `AnnotationComposes` (`annotation_composes`) and `ContentComposes`
  (`content_composes`), `compositor::content_composes` and `ANNOT_BLEND_START`.
- The module `colorants`, the one reading of colorant names and process components of
  Separation and DeviceN spaces: `colorant`, `Colorant`, `nchannel`, `cmyk_space`,
  `cmyk_process`, `Cmyk`, `components`, `ProcessInks`, and the trait `Follow` with `At`
  and `at`, which read references. `Follow::ink`, a method with a default, lets a reader of
  many references to one name keep its ink.
- `Interpreter::census_measured_with`: `census_measured` over annotations that the caller
  has read.
- `cmap::tounicode_chain` and `cmap::Link` read a `/ToUnicode` CMap together with the bases
  of its `/UseCMap`.
- `agl::dingbat` gives the character of a ZapfDingbats glyph name.
- `Interpreter::markup`: a run of the drawn markup annotations of a page, without its content.
- `Interpreter::set_census_values` and `Sink::inherited`: a census that runs a repeated form,
  glyph or pattern cell again where it inherits something that no earlier run of it had.
- `MARK_SIZE`: the largest size, 97 points, at which `Sink::marked` is asked to measure an
  own appearance text.
- `IccNumbers`, `ICC_RANGE_NOTE` and `ICC_RANGE_SHORT_NOTE`.
- `edit::states::states` calls a function on every graphics state dictionary of a document
  and gives the changed objects.
- `keeps_text` tells whether a `pdf.gs_repair` note changes no text operator; `blend_effective`,
  the blend mode a `/BM` value gives, is public.
- `Image::short_data` is set for an inline image without a filter whose `/L` or `/Length`
  holds and is less than its W·H bytes; it is painted with the missing samples completed.
- Breaking: `Limits` has the new field `work` (2^31), the work of the interpreter in units of
  about the price of a number, and `Spent` its count. A struct literal without
  `..Default::default()` must name them.
- `PaintName` and `PaintNames`, the names of the paints of a page, and
  `Interpreter::set_left_out`: a run leaves out the named operators. `inks` and `census` ignore
  the set.
- `Image::held_space`: the colour space of an image where the run keeps it, `None` for one written
  in an inline image's own dictionary.
- `ColorSpace::same_within`: `ColorSpace::same` by a bounded number of steps, `None` where they run
  out.
- `Visibility` and `Unread`: the visibility of optional content for a caller outside a page
  run. Each answer that can be reused is read once, and what is read counts against a limit.
- `Image::drawn_repairs`: the texts of the `pdf.gs_repair` notes of an image dictionary that is
  drawn as Ghostscript draws it.
- `ANNOT_OWN_UNMARKED`, `ANNOT_OWN_COMB`, `ANNOT_OWN_MK_R`, `ANNOT_LINK_C_EMPTY` and
  `ANNOT_INVISIBLE_HIDES`, the texts of the new `pdf.by_standard` notes on annotations.
- `edit::Selection`: a list of chosen operators and objects of a document. Its
  `check_operators` checks that its operators are in the document and have one of the names
  given.
- `edit::Rewrite::prepare_each`: as `prepare`, but an edit that cannot be made does not end
  the call. It is given back with its reason, as is every other edit of its stream.
- `edit::Side` and `edit::Selection::add_side`: a list can name one side of a painting
  operator, its fill or its stroke, or both; `Selection::side` gives the side named.
- `edit::buffer_names` gives the distinct names of a content outside a document, each with the place
  of its first use, and whether the content is broken. It takes the memory for the names; past it,
  it ends with `pdf.limit`.
- `edit::Reading` and `edit::each_operator_within`: as `each_operator`, but several calls share
  what they may decode. A call past what is left fails with a limit error.
- `edit::taken_by_page`: the resource names taken on each of the given pages, in the categories
  and with the prefix asked for, found in one walk within a bound on memory.

#### ifpdf-cos

- `File::foreign_externals` and `Store::foreign_externals` take the external file names of
  streams copied from another document: under another setting of external files than that
  document's, none of these names is read ("named by a stream of another document").
- `File::external_files` returns the setting of `File::set_external_files`.
- `Store::external_file` and `Store::external_bytes` do what the methods of `File` do, with
  the references of `/F` resolved in the store.
- `Limits::by_length` (default `true`): `false`, for a file the user has chosen to trust,
  lifts the three bounds of one open that follow the length of the file, on the
  cross-reference index (128 MiB and 64 bytes per byte), on the decompression of xref
  streams and `/ObjStm` (64 MiB and 16 bytes per byte) and on what the engine makes for
  the file (256 MiB and its length). These three are then bounded by `index_bytes`,
  `structural` and `file_bytes` alone, so a file of a few kilobytes may take all of them.
  Every other limit stays, and a save of the opened file is held to the same: a file saved
  this way may exceed the first two bounds itself and then opens only with `by_length` set
  to `false`. The command line keeps the default and has no switch for it.
- `Name::shared`, and `Dict::pair` and `Dict::position`, which give a pair by its number in
  dictionary order and the number of a key.
- `Limits::edit_items`: the array items and dictionary pairs that the changed objects of a
  document may hold, a 64th of `Limits::file_bytes`.
- `Store::text_room` and `Store::add_text_room`: the room for the strings, names and keys of
  objects copied from one document into another.
- `SaveOptions::linearized`, false by default, asks for a linearized file. It needs the
  pages of the document, so `Document::save` writes it and `Store::save` refuses it.
  `Layout::Compact` with it is refused too.
- `Store::save_to` sends the output of a save on in pieces, to a `Spool` that a `Spools`
  gives; the bytes are those of `Store::save`.
- `filter::coded_end`: where the coded data of one filter end by its end-of-data code, for
  RunLength, LZW, ASCII85, ASCIIHex and Flate data, within a work budget the caller gives.
- `SaveOptions::dense`: when more object numbers are free than used, the saved objects get
  new numbers from 1. It is `false` by default. A `SaveOptions` literal without `..` needs
  the new field.
- `Dict::retain` keeps the pairs of a dictionary that a closure chooses, in their order. To take
  many keys out it is cheaper than a `Dict::remove` for each.

#### ifpdf-downsample

- `run_with` with `RunOptions`: `only` limits the run to a list of chosen image XObjects and
  inline images (`Selection`, exported here too). `RunReport::items` gives for each image of
  the list, and each mask it is drawn with, the outcome (`Outcome`) and the pages.
- An image outside the list is not changed or counted and refuses nothing, so a damaged one
  does not stop the change of another. The exception is an inline image of the list: where the
  content of its page or form cannot be edited, for example because another inline image there
  has no readable end, it is left, or the run fails without `ImagePlan::keep_unconverted`.
- `ImagePlan::skip` wins over the list, and an empty list changes nothing. An item that is not
  there or is no image is `transform.image_plan`, and nothing is changed.
- A mask changes with its image and need not be in the list. It is left, as
  `Outcome::Shared`, where an image outside the list uses it too, or where a `Do` draws it
  and it is not in the list; with `/Matte` the mask and its images are left together.
- `RunOptions::keep_unreachable` frees only what the run itself made unreachable, for an
  incremental update.

#### ifpdf-flatten

- `neutralize` and `Neutralized`: remove the keys of transparency from a document that
  has no transparent page, without rasterising.
- A flattened page can be a DeviceRGB or DeviceGray image: the new `Target` in
  `Color::target` chooses the space. `Color::bpc` sets black point compensation of the
  raster, at every target, where the graphics state has no `/UseBlackPtComp` `ON` or `OFF`.
- `Management` and the field `Color::management`: rendering intents (for the whole page and for
  the marks of one kind) and black preservation for the raster of a flattened page. The default
  changes nothing.
- `transparent(doc, limits, threads)`: whether a page of the document is transparent, the views
  the engine draws of annotations without `/AP` included.
- `detect_pages`: the detections of all pages in one pass, each with the limits of a document
  of its own.
- `Management::kinds_bpc` and `kinds_black`: black point compensation and black preservation of the
  marks of one kind (paths, images, text) on a flattened page, stronger than those of the page.

#### ifpdf-font

- `open_type` and `OpenType` say what an OpenType font program holds.
- `cidtable::text` gives the text of a CID of Adobe-GB1, -CNS1, -Japan1, -Korea1 and -KR,
  from Adobe's CID to Unicode maps, which the crate now ships (BSD-3-Clause).
- `embed::Embed::whole` and `Embed::with_whole` ask for whole programs,
  `embed::Report::whole` says whether they were written, and `Embed::whole_refused` gives
  the text of the warning, which the PDF/A and PDF/X conversions add to their notes.
- `embed::Class::Symbolic` is the class of an embedded Symbol or ZapfDingbats.
- Breaking: `Spent` has the new field `outline_work`; a struct literal without
  `..Default::default()` must name it.
- `Embed::with_unshown` also embeds the fonts of content that is not shown: layers that are
  off and the states of printed annotations that are not in effect. It is off by default.
- `embed::UnshownStates` gives each such state once over the pages of a document, once for
  each resource dictionary of the pages where the state can depend on it, and asks a closure
  for the steps of the search, so that the caller can bound it.
- `Fonts::flat_outline` tells whether `Fonts::outline` gives `None` because the FontMatrix of the
  glyph has no inverse; such a glyph lets nothing through as a clip.

#### ifpdf-freetype

- Breaking: `Limits` has the new fields `call_outline_work` (2^29) and `outline_work` (2^32),
  the work of a TrueType glyph beside the number of its instructions, and `Spent` has both
  counts. A struct literal without `..Default::default()` must name them.

#### ifpdf-geometry

- `markup_on_screen` and `MarkupArea`: the boxes outside which a page with its comments equals
  the page without them, or the whole page.
- `Query::parts`, a `Parts` with `fill`, `stroke` and `bounds`, all on by default: which parts of
  the objects `PageGeometry::edges` gives. A part left out is not computed and takes nothing from
  the budget, so a caller who needs only strokes no longer waits for the areas of large fills.
- `Options::left_out`, empty by default: the paints named, those a render leaves out by
  `ifpdf_render::Options::left_out`, give no object. The clip and the text position go on as they
  would, and the objects that are left are numbered anew.
- `Query::objects`, `None` by default: which objects `PageGeometry::edges` gives, by their
  numbers in `PageGeometry::objects` (`Object::index`). What is not in the list is not
  computed, and the hits of the objects asked for are those of the whole query. A number the
  page does not have is `geometry.options`.

#### ifpdf-host

- `open_permitted` and `open_regular` open a file that an input names, under permits or with no
  check of its path, with the error `AccessError`. `plain_path` takes `.` and `..` out of a
  path as text, and `is_device_name` tells a Windows device name.
- `OutputFile` writes a file beside its target and renames it over the target when it is
  complete; `placement` and `Placement` tell how a target can be written.
- `OutputFile` is `Read`, `Write` and `Seek` too, for a writer that goes back to patch what
  it wrote. `OutputFile::finish` asks the system to write the file out only on a volume not
  known to be local.

#### ifpdf-icc

- `Profile::has_from_cie`: whether the profile has the "from CIE" information a blending
  space needs.
- `Profile::colorants`: the names of the device channels of a profile, in their order, from
  the tag `clrt`; `None` where there is no usable tag.
- `Transform::from_inks`: the link of a source profile of five to seven inks, `apply` taking
  that many words a pixel.
- `damage` and `Damage`: what is wrong with the container of an ICC profile that the library
  reads all the same: a size field over the bytes there are, a tag outside the profile, an empty
  entry of the tag table.

#### ifpdf-image

- `opacity` opens the opacity channel of a JPEG 2000 image as a DeviceGray image
  (`Opacity`), `smask::opacity_event` gives its image event, and
  `Opened::divided_by_opacity` divides premultiplied colour samples by it.
- JBIG2 symbol dictionaries and text regions, the form of most scanned text pages, are decoded, in
  `/JBIG2Globals` too, with generic regions of unknown length, pages of unknown height and
  arithmetic patterns wider than 127 pixels. Their symbol bitmaps decode under a budget inside
  `Limits::codec_memory`, and their work counts to the image work.
- A generic region with the extended template is decoded, with a `pdf.by_standard` note:
  Ghostscript draws another picture.
- Symbols with retained coding contexts, Huffman coding with refinement, and a symbol dictionary
  or a text region that refers to more than 4 segments are decoded by ISO/IEC 14492, with a
  `pdf.by_standard` note: Ghostscript leaves them out or draws them otherwise.
- `Opened::asks_numbers`, `Opened::answer_numbers` and `DefaultDecode`, for the default
  `/Decode` of an ICCBased image with a `/Range` other than [0 1].
- `table_plane` and `Decode::filter_plane`: the samples of a component of a row as the filter takes
  them, a row at a time, from any pixel on.
- `Opened::jpx_precision` gives the bits of a sample in the data of a JPEG 2000 image.

#### ifpdf-info

- `Data::alternate_configs` and the types `AlternateConfig` and `AlternateLayer`.
- `Data::page_output_intents`, a list of `PageIntents`: the pages that have output intents of
  their own, equal sets grouped. For a page in an entry its set stands in place of the
  document's; a page in no entry has the document's, unless `unread` or an `info.limit` note
  names it. The records of the pages take at most 64 MiB in a call.
- `Request::annotations_as_written`: the report reads only the annotation appearances written
  in the file, as it did before.
- `Request::annotations`: the annotations the lists of a page count. `WithoutMarkup` gives the
  inks, fonts, images and colour spaces of the page without its comments.
- `Request::ink_values`, `Request::output_profile`, `Request::extent` and `Request::white` fill
  `Data::ink_values`: the pages where an ink is above zero, zero in every painting, or not known;
  the pages that set a process ink, painted or not; with `Request::layer_inks` the same by set of
  layers; the spot inks that only hidden content has. The plates it holds for are named in
  `docs/guide/embedding.md`, "Inks that are zero everywhere". Asked in a call with `layer_inks`,
  `forms` and `forms_hidden`, with both hooks, it takes 9.7 % more instructions over 1,398
  files, and about a fifth more CPU time; on the file with the most added, 82 ms of CPU time become
  109 ms, in a second run 80 ms become 108 ms, on a machine under load. Without `ink_values` the
  report differs only in the schema number.
- The report gives a page whose content is lost or cannot be read one note
  `info.content_lost`, with the reasons and the text of the first loss: a content stream
  that ends early or is absent, data that do not decode, a painting operator skipped, an
  inline image without a filter with fewer data than its samples, the same inside a form,
  a pattern cell or a Type 3 glyph. Content that is drawn whole though written outside the
  standard does not get it. A check of a file's integrity that matched `pdf.content`
  matches this code instead; `pdf.content` stays as it was, and a program that uses it for
  something else needs no change.
- Breaking: `Work` has the new field `work` (2^33), the work of the interpreter over the
  pages of a call; a struct literal without `..Default::default()` must name it.
- `print_set` of a layer, in `LayerData` and `AlternateLayer`: a print takes the state from `/AS`,
  also where it is the default one.
- `AlternateConfig::intents` and `AlternateLayer::counts`: the intents of an alternate
  configuration, and whether a layer has an effect under them.

#### ifpdf-inks

- `Compose` has a new field `whole_nchannel` (default `false`): set it when the target is
  not DeviceCMYK, and an NChannel is converted whole, through its alternate and tint
  transform, without mixing its `/Colorants`. A struct literal without
  `..Default::default()` needs the field.
- `Walk::name_of` gives the name of an element of a names container, an order or a
  Separation, direct or by reference. `Space::components` gives the process components of
  that space: a name in a shared names array can be an ink in one space and a process
  component in another.
- `extent` and `white`, the hooks for `Request::extent` and `Request::white`.
- `Limits::page_work`: ceilings on the work of reading the pages for one replacement of spot inks,
  in the quantities of `ifpdf_info::Work`. The defaults: 2^32 `operators`, 2^36 `bytes`, 2^35
  `work`, 2^36 `decoded`, 2^29 `items`, 2^30 `glyphs`. Past one the answer is `pdf.limit`; the
  message names the quantity and the page. A `Limits` written out field by field needs the new
  field, or `..Default::default()`.

#### ifpdf-jpx

- `decode_view` reads the decoded planes in the decoder's memory, without a copy (`View`);
  `decode_component` decodes one component alone, with `stands_alone`, `component_memory`
  and `component_planes`.
- `header_memory` gives what reading the header of a JPEG 2000 image takes at most for the
  tables of its declared tiles.

#### ifpdf-model

- `NOTE_REASONS`: a closed list of reasons beside `REPAIR_REASONS`, no id in both, and
  `Repaired::is_note`: whether a record's reason is one of them. A note is the record of an object
  a warning concerns that itself skipped, replaced or reread nothing (`docs/guide/noted.md`).
- `Document::page_output_intents`: the output intents of a page's own `/OutputIntents` (PDF
  2.0), read as those of the catalog are. No render and no command reads it.
- `transfer_steps::Session::set_external_as_is`: a stream with data in an external file is
  copied as it is instead of being refused. Off by default. The target reads no file under
  a name these streams give unless its setting of external files is that of the source.
- The field `Pending::blend` and the method `Annotation::stroke_opacity`.
- `Layers::alternates` and the types `AlternateConfiguration` and `AlternateState`: each
  entry of `/Configs` with its name, order, radio-button groups, locks and states.
- The type `Key`, the key of a path step, with `Key::name`.
- `Document::page_value`: a page as `Document::page_dict` reads it, without a copy of its
  dictionary.
- `Permit`, also in `ifpdf-cos` and `ifpdf-host`: the files an input may read, made by
  `Permit::file`, `Permit::folder`, `Permit::below` or, from the text of a permit key,
  `Permit::list`.
- `AnnotationChoice`: which annotations are drawn: `None`, `Print`, `Screen`,
  `WithoutMarkup` (no comments, for readings) and `MarkupOnScreen` (with them, for showing).
- `Page::annotations_chosen` and `Annotation::is_markup`.
- `LayerChoice::Screen`: the layers of the `View` event, as Ghostscript reads them with
  `-dPrinted=false`.
- `Value::items`: the weight of the indirect object a value lies in, what reading it costs.
- `OwnText::auto_size`, `OwnText::last_gray`, `OwnText::short_color` and
  `OwnSpace::pattern`, and the texts `ANNOT_OWN_DA_LAST_GRAY` and `ANNOT_OWN_DA_SHORT`.
  Code that builds `OwnText` or `OwnSpace` field by field must set the new fields.
- `Document::set_spools` makes every later save of the document write to a `Spools`
  instead of gathering the output in memory. `Spool` and `Spools` are re-exported.
- `is_loss`, also exported by `ifpdf-render`, says of the reason of a record of
  `Rendered::omitted` whether it means lost content of the file.
- The reason `truncated` of `Rendered::omitted`: the content stream ends inside an operand,
  an operator, a path or an inline image.
- `Document::keep_pages` keeps only the pages given, without the warnings of
  `Document::remove_pages`, and reads no object of a page that leaves.
- `Annotation::unshown_states` gives the states in `/AP /N` of an annotation other than the
  one in effect, one copy of the annotation for each stream; without a valid `/AS` it gives
  all of them. Its closure `enter` gets the dictionary of states before an entry is read, and
  can refuse it.
- `LayerChoice::Configuration { states, intents }` draws an alternate configuration of
  `/Configs`: the states of its layers with the intents that decide which of them have an effect
  (ISO 32000-2, 8.11.2.3). `Layers::with_intents` sets such intents on a reading of the layers.
- `Layers::print_is_set`: whether an `/AS` entry sets the state of a layer.
- The fields `AlternateConfiguration::intents`, `AlternateState::counts` and
  `AlternateState::print_set`. Code that builds these structs by hand has to name them.
- `OwnField::turn`, the turn of a field's text by `/MK /R`; the variant `OwnLayout::Comb` and
  the function `OwnLayout::line`.
- `Annotation::link_c_empty` and `Annotation::hidden_by_invisible`.

#### ifpdf-pdfa

- `check_cancellable` and `check_bytes_cancellable`: the PDF/A check stops on a cancel flag
  with `conform.cancelled`.
- `unknown_claim` and `drop_unknown_claim` read and remove a PDF/A claim that names no part
  of the set.
- `check_bytes_with(bytes, limits, options)`: `check_bytes` with the caller's limits of the
  open.
- PDF/A-2 and PDF/A-3: rule `5.1-2`, one annotation in the `/Annots` of two pages (ISO
  32000-1, 12.5.2), and rule `5.1-3`, a pop-up annotation with an appearance (ISO 32000-1,
  12.5.6.14). A file that conformed before can fail by either.
- `info_into_packet` carries `/Info` values into the XMP packet of the catalog in place, and
  `packet_keys` names the `/Info` keys whose property the packet holds.
- `Converted::flattened`: the pages that became images, from 1. A struct literal of
  `Converted` or a pattern without `..` must name it.
- `write_with` takes `SaveOptions::dense` from the save options of the document.

#### ifpdf-pdfx

- `check_cancellable` and `check_bytes_cancellable`: the PDF/X check stops on a cancel flag
  with `conform.cancelled`.
- `unknown_claims` and `drop_unknown_claim` read and remove a PDF/X claim whose value names
  no part of the set.
- `halftone_incomplete(doc, dict)`: why a halftone does not define its screens without a
  name, `None` when it does.
- `write` takes `SaveOptions::dense` from the save options of the document.

#### ifpdf-plates

- `TiffPages`: joins single-page TIFF files of this crate into one TIFF of several pages,
  classic TIFF up to 2³² − 1 bytes and BigTIFF above.
- `jfif_density` and `pixels_per_meter`: the JFIF density and the PNG `pHYs` value of a
  resolution in ppi.
- `FileFormat::Bilevel(OneBitCompression)`: a 1-bit TIFF of one plate as a file of `PageWriter`,
  with its halftone screen in the new field `FileSpec::screen` (`FileSpec::with_screen`). The rows
  are screened and encoded strip by strip on the threads of the writer. A `match` on `FileFormat`
  without `_` must name the variant; a struct literal of `FileSpec` without `..` must name the field.
- `OneBitRows`: a 1-bit TIFF of one or four planes written row by row, one strip in memory;
  `OneBitRows::reserve` gives the memory it takes.
- `composite_row16`: one row of a 16-bit CMYK composite from the 16-bit rows of the plates, as
  `composite_row8` does at 8 bits.

#### ifpdf-preview

- `Encoded`, `Preview`, `PageRows`, `DevicePage`, `PreviewPlates` and `ScreenPage` have a `noted`
  field: the notes of the same render.
- `NOTE_REASONS` is re-exported beside `REPAIR_REASONS`.
- `spot_colours`, `SpotColours` and `SpotColour`: the colour of each spot ink of a page at 256
  tints, as the file defines it, without a render.
- `ScreenLink` and `Show`: the composite of chosen plates in 16 bits of a wide RGB, the process
  inks through the output profile and each spot ink by its own colour, so that inks are hidden
  and recoloured without a new render.
- `wide_profile` and `wide_from_srgb`: that wide RGB (Rec.2020 primaries, D50, the curve of
  sRGB) as an ICC profile, and an sRGB colour in it.
- `Image::png_at`, `Image::jpeg_at` and `PngRows::at` write a resolution per axis.
- `preview_plates_beside`: `preview_plates_max_k` that also lends the k × k samples behind each
  averaged pixel to functions of the caller (`BlockFn`, which gets a `BlockRow`) and returns
  what they make of them in `PreviewPlates::beside`, one set of plates a function, such as the
  greatest sample of each block. The samples are 8-bit, so a tint under 0.39 % is 0 in them.
- Each such function reserves as much of `limits.memory` as the averaged plates do, so with
  functions a heavy page can take another number of passes, be refused with `memory` or come
  at a smaller k.
- `PreviewOptions::keep_faint` (`false` by default): every tint over 0 stays over 0 in the
  raster the picture is averaged from, so a tint under 0.39 % is at least 1 there, also in
  the samples `preview_plates_beside` lends. The page is then drawn in 16 bits: the raster
  takes twice the memory, a render takes more CPU time, and the means may differ from those
  without it. The proof image, device and screen calls do not read it, and a process of RGB
  or gray refuses it (`render.options`).
- `ScreenLink::with_profile`: the composite of chosen inks through a print profile of five to
  seven inks, so that the overprint of the further inks comes from the profile. The plates
  stay those of the file.
- `ScreenLink::spot_colours`: `spot_colours` with the CMYK definitions of spot inks through
  the profile of the link.
- `Show::Channel`: a plane goes through the profile of the link as its channel of this number.

#### ifpdf-raster

- `image::Context::Centres`: places an image or a stencil mask by the pixel centres of
  ISO 32000-2, 10.7.4. A `match` on `Context` that names every variant needs the new one.
- `image::Joint`, `Placement::with_joints` and `Placement::may_overhang`: the pixel that a
  tiling pattern cell drawn at whole pixels would otherwise lose at its greater end.
- `image::Met`, and on `image::Placement` `of_pixels`, `met`, `met_lines`, `met_bounds`,
  `met_rows`, `met_samples`, `met_row`, `fine_sides`, `skew_by_centres` and `covers`: which
  pixels each sample of an image meets.
- `Filter::push_planes`: the samples of an input row of an `/Interpolate` filter by component, one
  component after another. `Filter::push_window` takes them interleaved, as before.
- `Along`, given by `Filter::along`: the pass along the rows, which threads can share.
  `Filter::push_made` takes a row that it made; the count of work is the same.
- `image::Branch::Composite`: the edge rule of an image of several components on a composite
  device. A `match` on `Branch` that names every variant needs the new one.
- `image::Placement::filter_joints`: whether the filter of `/Interpolate` paints the pixel
  that a tiling pattern cell drawn at whole pixels would otherwise lose.
- `Coverage::Touched`: every pixel a path meets, also where a part of it has no area and lies
  on a whole pixel coordinate. The new field `Work::touched` counts such parts.
- The new fields `Grid::whole` (`false`: each line is placed by itself, across it only) and
  `StrokeKinds::width` (a line or a dot under `/SA true` took its width in whole pixels).
- `Runs::met`: the segments of a row that meet a range of columns, found by a search.

#### ifpdf-render

- `Rendered::noted`: the objects two warnings of the page concern, each with its bounds and the
  place of the warning's operator. `colour_operator`: an object painted with a colour set by `SC`
  or `sc` in a Separation, DeviceN or ICCBased space. `form_empty`: a form whose `/BBox` has no
  width or no height. The pixels, the warnings, `omitted` and `repaired` are unchanged, and the
  command line prints nothing new.
- `NOTE_REASONS` is re-exported beside `REPAIR_REASONS`.
- The opacity channel of a JPEG 2000 image with `/SMaskInData` 1 or 2 is drawn, as an
  `/SMask` of the same samples; before, such an image was left out. Some kinds outside ISO
  32000-2 are drawn as Ghostscript draws them, with `pdf.gs_repair`; an image with both
  `/SMask` and `/SMaskInData` is now drawn, by its `/SMask`.
- `Options::free_restart` (default `false`): with `true`, the first attempt of a render that
  starts again because the record of `Options::pass_bytes` passed its bound is left out of
  the work limits and of the returned work.
- `Composes::page_cancellable`: `Composes::page` that a flag stops with `render.cancelled`. The
  sum over the pages of a file is the caller's to bound: one flag for all of them, set by its own
  timer.
- Images with such data are drawn; they were left out as `unmodelled`. The budget of their symbols
  counts in `Limits::memory` and `Spent::memory`, in a render served from a store too.
- `Options::crop_clip`, `true` by default: at `false` a render of the MediaBox is not clipped
  by the CropBox and shows what lies outside it too, with the rotation, the unit, windows, a
  canvas and `translate` as before. The size and the matrices `geometry` gives do not change.
  The option has no effect with `page_space`, or where `page_box` names another box, which
  the page has with an area. `docs/guide/embedding.md` ("Windows of a page") says more.
- `ColorSpent::gray_device` and `ColorSpent::gray_profile`, the two parts of
  `ColorSpent::gray_exact`.
- `PROOF_ON_DEVICE`: the item of `Error::NotReady` for a page that goes to the transparency
  compositor under a proof profile on an RGB or gray device.
- Breaking: `FontLimits` has the new fields `call_outline_work` and `outline_work`, with the
  defaults of `ifpdf-freetype`, and `FontSpent` has `outline_work`. A struct literal without
  `..Default::default()` must name them.
- `ImageFilter::Greatest`, for a search of a plate for lone dots: in every image, stencil
  mask, `/Mask`, `/SMask` and inline image a pixel takes for each ink the greatest value of
  all samples it meets (on a gray or RGB device and in groups of such a space the least of
  each additive component; in a luminosity mask the other way round), so a dot smaller than
  a pixel stays. It departs from ISO 32000-2, 10.7.4 without a warning, grows an image by up
  to one pixel a side, can overstate tints under masks and colour keys, and is refused with
  `Options::gs_mode` (`render.options`). The command line has no switch for it. Renders
  that do not ask for it are unchanged.
- With this filter an image turned by another angle than 90 degrees, and an image with a
  `/Matte`, take more memory, which `Limits::memory` must hold.
- `Options::left_out`, empty by default: a page is rendered without chosen paints, each named by
  its operator and the `Do` operators above it, so one copy of a form placed many times is left
  out alone. A `Do` left out takes all it draws, and a group is composed without what is left
  out. The clip, the text position and the graphics state go on as they would. The plates are
  still those of the whole page: one whose objects are all left out stays, at zero. The previews
  of `ifpdf-preview` take it from `PreviewOptions::render`. With a `KeptDocument` a change of the
  set decodes no image again.
- `Options::turn`: the page drawn turned clockwise by any angle from -45 to 45 degrees, for
  a viewer that lays one page over another. The content is drawn at the angle, no finished
  raster is turned. `geometry` gives the size of the box about the turned page and its
  matrix; windows, the store and the previews of `ifpdf-preview` take the option as any
  other. 0, the default, draws as before.
- `SetLimits`: values for `work`, `pixels`, `image_work` and `shade_pieces` that replace those a
  caller above the render makes from the resolution; `SetLimits::apply` puts them into `Limits`.
- `Spent::fill_gs_differs`: not 0 where pixels may differ from Ghostscript by the row that a
  page covers by half at its top, or by a fill or a clip without an area.

#### ifpdf-separate

- `PageData::noted`: the same records for a page; the JSON report does not carry them.
- `Options::layers`: the layers of the plates and of the ink census.
- Breaking: `Work` has the new field `work` (2^33), the work of the interpreter over the
  pages of a call; a struct literal without `..Default::default()` must name it.
- `Separate::pass_bytes`: the pass budget of the render in bytes. 0, the default, sets none. The
  files do not depend on it. A struct literal of `Separate` without `..` must name it.
- `Separate::set_limits`: the same for every page of a separation. A struct literal of `Separate`
  without `..` must name the field.

#### ifpdf-text

- `Run::fill`, `Run::stroke` and `Run::paints_known`: the inks each run of `page_text`
  fills and strokes in, with their tints, and whether the list knows them. `Ink`, `Paint`
  and `PatternKind` of `ifpdf-geometry` are exported too.
- The warning `text.paints`: the inks of the runs reached `Limits::geometry.points`, or
  the work of finding them reached 16 times that limit. The list is whole; for the runs
  after it, the runs in pattern cells and the parts painted with a coloured pattern
  `Run::paints_known` is `false`.
- `Options::left_out`, empty by default: a show left out gives no glyph and still moves the text
  position, and a paint left out covers no glyph for `Glyph::shown`.

#### ifpdf-text-paths

- `codes::KNOCKOUT`, the code of this warning.
- `run_with` with `RunOptions`: `only` turns into paths only the text-showing operators
  (`Tj`, `TJ`, `'`, `"`) of a list (`Selection`, exported here too). `RunReport::items`
  gives for each the outcome (`Outcome`) and the pages.
- Text outside the list keeps its place, its order in the painting and its fonts, and what
  `run` would refuse in it ends no run. No font leaves the document.
- An item that cannot turn is `Outcome::Left` with the code and text of the reason, and the
  others still turn where they can. Among these are text in a Type 3 glyph procedure, the
  show of such a glyph, and `'` or `"` outside a text object. An item can also be left for
  the sake of another: all items of a text object are left where splitting it would change
  how it paints, under a clipping mode (4 to 7) or with transparency at `/TK true`. And where
  a show that stays stands outside a text object, the items of all text objects of its page
  that would be written whole are left, since that show begins where the last one ended.
- A page whose run fails, a limit of the interpreter included, leaves the items it reaches,
  a page that cannot be read leaves all items, and a stream that cannot be edited leaves its
  items. None of these ends the run.
- A text object whose shows are all named and turn is written as `run` writes it, except
  that its `Tf` operators stay. Any other is split at each show that turns.
- An item that is not a text-showing operator of the document is `transform.text_plan`, and
  nothing is changed. An empty list, or a run in which no item changes, leaves the document
  as it was.
- `RunOptions::keep_unreachable` frees only what the run itself made unreachable, for an
  incremental update.

#### ifpdf-transform

- Conversion to the gray and RGB models covers Separation, DeviceN, NChannel and Indexed
  spaces and patterns with a base colour space. Before, it refused them
  (`transform.not_ready`).
- `Plan::black` works with a gray and an RGB target.
- The `KOnly` mode of `ColorTarget::keep_black` for gray works together with `Plan::black`
  and `Plan::inks`. At the RGB target a spot over a replaced gray is refused
  (`transform.not_ready`).
- `Limits::threads` (default 1): the number of threads, the calling one among them, on which
  `run` converts the tables of tint functions and the rows of large images. The output does
  not depend on it.
- `Uncalled::left_forms` and `Uncalled::left_images` in `Report::uncalled`, and the code
  `code::UNCALLED`.
- `Report::space_versions`: the number of new colour space objects `/CV<n>` of a colour
  conversion.
- `Plan::settings`, of the type `Settings`, removes overprint, black generation and
  undercolour removal, transfer functions and halftones from the graphics states;
  `Report::states` counts the changed states.
- `Report::uncalled_kept`: the number of objects that no page shows and that are not
  converted in full.
- `code` has `GS_READING`, `GS_REPAIR`, `IMAGE` and `BY_STANDARD`, the codes of the new warnings of a
  colour conversion.
- `run_with` with `RunOptions`: `only` converts the colour of the objects in a list
  (`Selection`, exported here too with `Side`): image and shading objects, and paths, shows,
  `sh`, inline images and the `Do` of image masks. `RunReport::items` gives for each its
  outcome (`Outcome`) and the pages.
- What is not in the list keeps its colour to the last number, streams keep their bytes
  outside the changes, and what `run` would refuse in it ends no run. An image or shading
  object is converted for all that draw it.
- The plan has `colors` alone, and an absent `blend` is `Keep`. Another step, `blend:
  Replace`, `output_intent: Drop`, or an item that is not in the document or has no colour of
  its own is `transform.color_plan`, and nothing is changed. An empty list changes nothing.
  `keep_unconverted` has no effect: each item is left by itself.
- Where something that is not in the list, or stays itself, also uses what an item needs
  changed, the item is `Outcome::Shared` and names it. With `copy_shared` a path, show or
  image mask can get a colour of its own, and `sh` copies of its shading; image and shading
  objects are never copied.
- An item that cannot be converted is `Outcome::Left` with the code and text of the reason,
  and the others are still converted. A spot colour keeps its definition: such an item is
  `Unchanged` where the alternate space needs no conversion, and `transform.spot_definition`
  where it would. A coloured tiling pattern or a shading pattern is left when a painting
  operator uses it; name its own operators or its shading instead.
- A page whose run fails, a limit of the interpreter included, leaves the items it reaches,
  and a page that does not open leaves all items. Neither ends the run; a limit of `Limits`
  does.
- An output intent of the document that differs from the destination is
  `transform.intent_mismatch`, as in `run`; one of a page leaves the items of that page.

#### ifpdf-version

- Code `CHANGED` (`version.changed`) and the counts `Lowered::images`, `fonts` and
  `strings`.
- `Feature` variants `Utf8`, `AnnotationBlend`, `BlackPoint`, `HalftoneOrigin`,
  `PageIntents`, `Membership`, `Inline16` and `Unconvertible`.
- `Feature::CMap`: a predefined CMap newer than the target.

#### ifpdf-xmp

- `Shape::with_repeats` adds the fault `Fault::Repeated`: a property, a field or a
  qualifier given more than once. `Shape::with_repeats_until` ends the search when its
  closure answers `true`.
- `Packet::single` keeps the first of equal repeats and refuses repeats that differ.
- `edit` changes, removes and adds properties of a packet in one pass, `insert` adds
  properties and leaves every byte of the packet, and `holds` tells whether a packet can
  hold a text.
- `Packet::retain`: keeps the top properties a predicate holds for, in one pass.
- `XMP_URIS`: the most bytes of namespace URIs the properties of one packet may hold,
  67108864 (2^26).

### Changed

#### ifpdf

- Under `-sColorConversionStrategy=Gray` or `=RGB` a DeviceN `/Process` in a colour space
  other than the target's, DeviceCMYK included, is removed and an NChannel is written as a
  DeviceN, also where the alternate already is the target's Device space. A component named
  other than `Cyan`, `Magenta`, `Yellow` or `Black` then has no `/Colorants` entry, and a
  PDF/A-2 claim is withheld (`pdfa2:6.2.4.4-1`).
- `-dCompatibilityLevel` and `-dPDFX=1` and `=3` now write an older PDF version from
  files with JPEG 2000, JBIG2 and 16-bit images and OpenType fonts, which they refused.
  The images are written with Flate or CCITT, so the file grows, several times where the
  images of the input are lossy.
- `-dCompatibilityLevel` also lowers PDF 2.0 files, which it refused. Their UTF-8 text becomes
  UTF-16BE, also where it is kept in a stream (`/RV`, `/V`, `/JS`) or in a property list of
  marked content; a property list that cannot be rewritten stays, with `version.changed`, and
  so does content that cannot be read.
- A version below 1.4 also removes the keys of transparency from a file with no
  transparent page, and can warn with `flatten.annotation_view` or `flatten.layers`.
- `pdfwrite` with several inputs keeps the bookmarks, page labels, named destinations, form
  fields and attachments of every input, where it kept those of the first only. A field
  name or attachment key that is taken gets a new one, and so does a field whose name an
  action or a signature lock of an earlier input gives without having it; the warnings are
  `pdfwrite.join_fields`, `pdfwrite.join_files`, `pdfwrite.join_form`,
  `pdfwrite.join_names`, `pdfwrite.join_scripts` and `pdfwrite.tree`. Unlike Ghostscript,
  form fields stay fields and attachments of an equal key are both kept
  (`docs/guide/compatibility.md`).
- A page selection keeps the label each page had, and removes names, destinations and GoTo
  actions that lead to a page left out instead of setting them to `null`.
- A page selection no longer prints `edit.page_labels`.
- A PDF/X or PDF/A claim of the first input is dropped with `conform.dropped` when an
  attachment, a form field or an action carried from a later input breaks it.
- With an annotation switch (`-dPreserveAnnots`, `-dShowAnnots`, `-dPrinted`,
  `-dShowAcroForm`) the form widgets of joined inputs are treated as those of the first;
  before, such a run stopped with `switch.unsupported` or warned that they were dropped.
- An input joined after the first, or one whose page list takes a page again, stops with
  `pdf.limit` where its repeated annotations, pages and form fields would take more than
  256 MiB and its own length in the output. So do joined inputs where the `/DR` of a form
  uses one dictionary for more than eight categories of resources.
- `-dPDFX=4` removes `/HalftoneName` from a halftone of type 1 or 5 that defines its screen
  without it, and `/TransferFunction /Identity` where ISO 15930-7, 6.13 forbids it, also when the
  file gets no claim. `-dPDFX=1` and `=3` do so only when the input or the definition file states
  a PDF/X claim the engine can check. A device that knew the name now takes the frequency, angle
  and spot function of the halftone, or its own screen; a device with a tone curve of its own
  now applies it to these inks. A tone function, or a halftone incomplete without its name,
  stays, with the reason in a warning.
- `-dPDFX=4` names a default optional content configuration without a name `Default` and adds
  the groups its `/Order` lacks to the end: a viewer then lists layers it hid. Which layers are
  visible does not change.
- `-dPDFX=4` adds to a DeviceN the `/Colorants` entries it lacks from the Separations of the
  file, all the inks of a space or none. Separation plates do not change; previews that show
  inks by their look (the `tiffsep` composite, `-difPDFProof`) may follow the Separation.
- A file whose only violations are repaired this way now gets the PDF/X-4 claim under
  `-dPDFX=4`; under `-dPDFACompatibilityPolicy=1` or `=2` it is written where the run was
  refused.
- When `/Trapped` is missing, or a date key is missing or unreadable, the warning or refusal of
  `-dPDFX=4` names the keys to give in the `/DOCINFO` of a definition file that follows the
  input.
- A TIFF file is BigTIFF only when its real size needs it. Before, a compressed file whose
  largest possible size was over 4 GiB was BigTIFF even when it was small; it is now classic
  TIFF, which readers without BigTIFF can open.
- `tiffsep1` and `tiffscaled4` write their files strip by strip and no longer hold the encoded
  file in memory, so peak memory is lower.
- The CMYK composite of a page with spot colours takes less CPU time.
- `ifpdf info`: `definitions` of a spot ink lists every distinct definition set by the spaces
  of the pages, painted with or not (soft mask groups apart), not only the one that first
  registered the ink on a page. The `pages` of a definition are all the pages that set it, so
  those of two definitions of one ink may overlap. The first definition is the same as before;
  others may move. Entries of different `source` are not a conflict by themselves: a
  Separation X beside a DeviceN [X Y] gives two. Past fixed bounds a note `info.limit` says what
  is not listed (`docs/guide/codes.md`).
- The limit on plate samples (`separate.limit`) is 2^40, up from 2^35; the command line
  counts it for one page at a time. Large production sheets at 2400 and 2540 dpi, refused
  before on any machine, now separate. The message of this refusal now advises to lower the
  resolution or to separate fewer pages at a time.
- A page of the separation and CMYK devices that takes several passes because of the memory
  limit is now interpreted once: less repeated work, lower peak memory and fewer
  `render.limit` refusals in the middle of the raster. The files are the same. Every pass
  still interprets the page when the memory limit is too low to keep a record of it (for a
  large sheet, `--memory` under about 3.0 to 3.5 GiB) or when the record does not fit.
- `-sColorConversionStrategy=CMYK`, `=Gray` and `=RGB` drop a PDF/X or PDF/A claim of an
  unknown part with a `conform.dropped` warning. Before, the claim stayed in the output, and
  a file with an output intent stopped with `transform.not_ready`.
- `/BM` of an annotation is applied in every PDF version, to an appearance stream, to an
  annotation without `/AP` and to the border of a `Link`, each as one group; before, only
  in PDF 2.0, object by object. Ghostscript does not read the key.
- `/CA` (strokes) and `/ca` (fills and text) apply to every annotation without `/AP` but
  `Popup`. Ghostscript draws several of these kinds, `Highlight` and `Ink` among them, opaque.
- `-dCompatibilityLevel` below 1.4 also minds `/BM` of an annotation in a PDF 1.x file: a page
  with a printed one becomes an image with the annotation drawn in, also under `-dPDFX=1` and
  `=3` with an output condition. Without one, and in some runs beside a colour strategy with
  `-difPDFKeepUnconverted=true`, it stops the run with `version.lower`; the cases are in
  `docs/guide/output.md`. With `-dPreserveAnnots=false` it is painted into the page. One that
  is not printed can lose the key, with `flatten.annotation_view`.
- Under `-dPDFSTOPONERROR` two more faults of an annotation stop the run: without `/AP`, a
  `/CA` or `/ca` that is not a number (but on `Highlight`, `Underline`, `StrikeOut`,
  `Squiggly`, `Text` and `Widget`), and in a PDF 1.x file a `/BM` whose reference chain
  loops. Ghostscript stops on a name and on the loop.
- The `pdf.by_standard` warning of a page composed for what Ghostscript does not find names
  its cause.
- `ifpdf info` reports `transparency` for a `/BM` of an annotation in a PDF 1.x file too.
- Flattening or removing annotations in `pdfwrite` (`-dPreserveAnnots=false`,
  `-dShowAnnots=false`) keeps at most 256 MiB of its page plans in memory. A document that
  needs more stops with `pdf.limit`, "edit plan memory limit exceeded".
- `-dPreserveSeparation=false` and `-dPreserveDeviceN=false` now act on a spot ink that
  only an inline image with its colour space written in it (`/CS [/Separation …]`, which
  ISO 32000-2, 8.9.7 does not allow) paints: it is converted, or the run stops with
  `inks.convert_unsupported`. Before, it stayed in the output without a message.
- `-dPreserveSeparation=false` and `-dPreserveDeviceN=false` can now stop with `pdf.limit`
  on a file that repeats colorant names kilobytes long many thousands of times: a name of
  128 bytes or more counts toward the fixed work bound of the ink conversion by its length.
- `pdfwrite` with a colour conversion (`-sColorConversionStrategy=CMYK`, `=Gray`, `=RGB`,
  `/screen`, `/ebook`) writes smaller tables for the tint functions of `Separation` and
  `DeviceN` spaces: each input of a function with two or more inputs has its own number of
  points, to the same target of half an 8-bit step where the table fits under its size
  ceiling. The bytes of the output differ from those of earlier versions.
- Such a conversion is faster: tint functions and large images are converted on all cores of
  the machine. `-dNumRenderingThreads` has no action here, as in Ghostscript.
- Such a conversion leaves out forms and images that nothing paints, as Ghostscript does.
  Before, such a form could refuse the whole file, and such an image was written unconverted
  without a message. Unlike Ghostscript, the engine keeps and converts the `/D`, `/R` and
  other `/N` appearances of annotations and objects that something else refers to (a
  structure element, `/PieceInfo`). In a document with template pages nothing is left out.
- `transform.sampled` is given only for a tint table at the size ceiling, so fewer files
  have it, and its text is new.
- `-dPDFA=2` and `=3` remove the appearance (`/AP`) of a pop-up annotation. Under
  `-dPDFACompatibilityPolicy=1` and `=2` the run still stops when something else in the file
  uses that appearance and it has a fault that the conversion cannot fix, for example
  DeviceRGB without an output intent.
- `-dPDFA=2` and `=3` write no claim for a file with one annotation on two pages, unless the
  conversion removes the annotation; under `-dPDFACompatibilityPolicy=1` and `=2` the run
  stops.
- The PDF/A check behind `-dPDFA=2` and `=3` runs a page with hidden content twice, which
  cost up to 43 % more instructions on the files with hidden content that were measured.
- `pdfwrite` stops with `pdf.limit` where repeated pages would make the changed objects
  hold more strings and names than the size limit and the sizes of the inputs allow, or
  where what repeats in one transfer of pages passes 16777216 array items and dictionary
  pairs (`docs/guide/limits.md`).
- `-dSAFER` had no action before. With it and no permit, a PDF whose data lie in files beside
  it now loses these data, with a `pdf.external_file` warning. Permit the files by
  `--permit-file-read` or leave the switch out.
- `--permit-file-read=<folder>/` permits a definition file the files directly in the folder,
  no longer those of its subfolders, as in Ghostscript; `<folder>/*` permits all.
- A file asked for by another name than the permit gives (through a symbolic link, or on
  macOS in another letter case) is no longer read, as in Ghostscript. The real path of the
  permitted folder is permitted too.
- A ":" in a permit (on Windows a ";") splits it into two; before, it was part of the path.
- `-dNOSAFER` after the first input no longer acts on definition files, as it never did on
  external stream files. There it and `-dDELAYSAFER` give a `switch.ignored` warning (an error
  with `-difPDFStrict`).
- `-dSAFER` beside `-dNOSAFER` or `-dDELAYSAFER` before the first input gives a
  `switch.ignored` warning (an error with `-difPDFStrict`): they win, as before.
- The `output.name` error for a name with two `*` in a row names the switches that lift the
  refusal, `-dNOSAFER` and `-dDELAYSAFER`; before, it named `-dSAFER`.
- Under a permit the message for an external file that no permit names is "outside the
  permitted paths", the same whether the file exists or not.
- `pdfwrite` writes what several embedded fonts have in common (`/ToUnicode`, `/Widths`,
  descriptors, CID maps) once: a file with 1,500 dictionaries of one font took 6.8 MB and
  now takes 0.4 MB.
- A page with hundreds of CID fonts that are not embedded is drawn; before, it was refused
  with `render.limit`.
- `-dUseCropBox`, `-dUseTrimBox`, `-dUseBleedBox` and `-dUseArtBox` put the corners of an
  inverted box in order on the raster devices and in `pdfwrite`. Where such a box reaches beyond
  the MediaBox along an axis whose corners are inverted, the page has another size than in
  Ghostscript (`/CropBox [90 10 -50 90]` on a page of 100 × 100 pt: 90 × 80 pt, not 140 × 80 pt),
  with a `pdf.by_standard` warning.
- `pdfwrite -dCompatibilityLevel=1.3` now sees the transparency of a shading pattern written
  in the resources without an object of its own, where a form already painted under another
  such pattern is painted again under this one, and flattens the page. Before, it wrote `/ca`
  into the PDF 1.3 file. The PDF/X check now reads such a file as it reads the same file with
  its patterns as objects.
- `ifpdf info` lists the inks, colour spaces and fonts of an annotation without an appearance
  that the engine draws itself.
- `-dPrinted=false` draws on every raster device, the print proof, `nullpage` and `txtwrite`:
  every annotation with neither Hidden nor NoView, a popup only when open, and the layers by the
  `/AS` entries of the `View` event. Before, a page with an annotation that print and screen
  draw differently, or a document with `/AS`, was refused; it still is beside `-dBlackText` and
  `-dBlackVector`. Unlike Ghostscript, an annotation whose own `/OC` is off is not drawn, and
  an optional content membership dictionary whose `/OCGs` is one dictionary takes `/Usage`
  only through `/AS` and follows a valid `/VE`, by ISO 32000-2.
- A colour conversion counts what it keeps for each `cs` and `CS` that names a colour space
  in a resource dictionary against its memory limit, about 260 bytes each of 1 GiB: a file
  with millions of them stops with `pdf.limit`.
- A field or a `FreeText` without `/AP` shows its text at every size, in every font and
  with every `Tz`; before, many sizes above 30 points were left out. Up to 97 points the
  line height is within 0.1 point of Ghostscript's. Above 97 points the text stands inside
  `/Rect`, with a `pdf.by_standard` note, where Ghostscript lets it rise above it; so in a
  Type 3 font too.
- A font size of zero in `/DA` is auto-size, however it is written: 0.75 of the height of a
  field, the smaller of that and 12 points in a `FreeText`. Where Ghostscript shows no
  text for it (`0.0` or `-0`, and any zero in a `FreeText`), there is a `pdf.by_standard`
  note.
- A character the `/DA` font has no code for is shown in another face of the engine (Liberation,
  Symbol, ZapfDingbats, PDFE CJK Sans), with a `pdf.by_standard` note; Ghostscript takes no
  other face. This holds for every string: one without a byte order mark is read in
  PDFDocEncoding (ISO 32000-2, 7.9.2.2), also in the font that `/DA` names. It is left out, with
  `render.unmodelled`, where no face has it, in vertical writing and in a `Stamp` caption.
  Flattening (`-dPreserveAnnots=false`) refuses a text that takes a character or a white space
  from another face (`annots.own_view`).
- A `/Pattern` colour of `/DA` paints the text and the border of a `FreeText`, and the text
  of a field; before, the annotation was left out. Flattening refuses it
  (`annots.own_view`).
- `sc` or `scn` of `/DA` with a wrong number of operands is drawn as in Ghostscript in two
  cases, with `pdf.gs_repair`: two or more in the initial DeviceGray give the gray of the
  last; too few for a device space set before give the colour before it, and
  `-dPDFSTOPONERROR` refuses the page.
- A text whose `/DA` font is a Type 0 font of an unknown CMap, under a name the engine's
  font map holds, is drawn in the face of that name, as in Ghostscript; before, it was left
  out.
- A page whose raster has a side of 0 pixels no longer stops a run on a raster device with
  `separate.size`: as in Ghostscript, it is left out with the new warning `pages.too_small`,
  and the other pages are numbered without a gap, in `%d`, in the pages of one TIFF and in
  the `inkcov` lines. The need for `%d` in the output name counts only the drawn pages. A
  run of such pages alone writes no file and exits with 0. Unlike in
  Ghostscript, the progress lines name the drawn pages only: no `Page N` for a page left
  out, and `Processing pages` gives the first and the last drawn page.
- Under `-dPDFSTOPONERROR` before the input such a page still stops the run with
  `separate.size` before anything is written, where Ghostscript keeps the files of the pages
  before it. The message now points to `-sPageList`.
- With `-dDownScaleFactor=N` a page side of 1 to N - 1 pixels still stops the run with
  `separate.size`, now before any page is rendered on every device the factor acts on,
  `tiffscaled8` and `tiffscaled24` included, and the message points to `-sPageList`.
  Ghostscript writes a broken file there and exits with 0.
- A box chosen with `-dUseCropBox`, `-dUseTrimBox`, `-dUseBleedBox` or `-dUseArtBox` that
  has an area, but a raster side of 0 pixels, is no longer refused with
  `switch.unsupported`: a raster device leaves the page out as above, and `txtwrite` reads
  it. A box with no area inside MediaBox is still refused; the message now says only that.
- `-dPDFA` writes a PDF 2.0 file as PDF 1.7, for every part, unless `-dCompatibilityLevel`
  is given; before, the run stopped with `pdfa.version`. Ghostscript writes 1.4 with
  `-dPDFA=1`.
- `-dPDFA` on a file that claims PDF/X no longer stops with `pdfa.other_claim`. A claim that
  the converted file still conforms to stays, with its dates updated; any other is dropped
  with a `conform.dropped` warning, under every `-dPDFACompatibilityPolicy`. Ghostscript
  drops every PDF/X claim.
- `-dPDFA` with `-dPDFACompatibilityPolicy=1` removes every key of the `/AP` of an annotation
  but `/N`; before, the run stopped. The page looks the same, the rollover and pressed looks
  are lost. Ghostscript leaves them and claims PDF/A-2b.
- `-dPDFA` with `-dPDFACompatibilityPolicy=1` removes what PDF/A forbids also from an
  annotation written directly in `/Annots`; before, the run stopped. Ghostscript leaves such
  an annotation as it is and claims PDF/A-2b.
- `-dPDFA` makes an annotation written directly in `/Annots` an object of its own where it
  fixes or removes something in it, reported with `pdfa.fixed: direct_annotations`, under
  every `-dPDFACompatibilityPolicy`.
- `-dPDFA` with `-dPDFACompatibilityPolicy=1`: an annotation that stays loses `/IRT` and
  `/RT`, and a pop-up its `/Parent`, where they lead to a removed annotation, reported with
  `pdfa.removed`. A `-dPDFA=1` run on an attachment annotation that another annotation
  replies to no longer stops for this link.
- `-dPDFA=2` and `=3` keep a complete halftone and take out only `/HalftoneName` and a
  `/TransferFunction /Identity` that PDF/A forbids, under every
  `-dPDFACompatibilityPolicy`, reported with `pdfa.fixed`; before, `=1` removed the whole
  `/HT` and `=2` stopped. Other forbidden halftones, an incomplete one or one with a
  transfer function of its own among them, are still removed whole under `=1`.
- `-dNOTRANSPARENCY` counts by its presence, as in Ghostscript: `-dNOTRANSPARENCY=false`
  turns transparency off too, where it was read as if the switch were not given.
- More damaged files are read without `--repair`, as in Ghostscript, each with a warning: a
  page tree with a wrong or missing `/Count`, an odd item, a wrong `/Type`, a page or node
  that is a stream or a node that leads back to itself, a catalog without `/Type /Catalog`,
  a trailer `/Info` that is a direct dictionary or no dictionary, an `/OutputIntents` that
  is no array, a catalog `/Version` whose references loop. The pages are always those the
  page tree lists: where Ghostscript goes by a wrong `/Count` or stops at an odd item and
  loses pages, the engine draws them.
- With `-dPDFSTOPONERROR` before the input the run stops on these where Ghostscript does,
  and also on a whole `/Count` that does not fit where Ghostscript exits 0 with pages lost.
  An `/Info` behind a chain of references is read, where Ghostscript exits 1.
- With `--repair` a page tree item or an `/Info` whose object does not read is left out with
  a warning, where the run stopped before, so the output can have fewer pages than the file
  names. Without `--repair` the run still stops.
- `-dNoUserUnit`, `-dBlackText` and `-dBlackVector` on a raster device refuse a page that
  is a stream with `pdf.unsupported` where they have to edit it, though it is drawn without
  them. Write the file with `-sDEVICE=pdfwrite` first: the output has an ordinary page.
- `pdfwrite` mends the page tree it writes, so other programs find the same pages in the
  output, and gives a direct `/Info` dictionary an object of its own; an `/Info` of another
  kind in the trailer is left out of the output.
- Where `pdfwrite` mends a page that is a stream or has the `/Type` of something else, the
  page gets a new object and the old one stays, since the file can use it otherwise too.
- A file whose page tree lists no page, and has lost none, now opens: a raster device warns
  with `pages.none` and exits with 0, as in Ghostscript; `pdfwrite` refuses with
  `pages.none`.
- An optional content membership dictionary with an odd `/OCGs` no longer stops the page:
  the odd items are skipped, and `/BaseState` decides when no layer is left, as in
  Ghostscript.
- Images and stencil masks paint the pixels whose centres lie inside them (ISO 32000-2,
  10.7.4), as they already did under a soft mask. A thin rule drawn as an image can disappear
  at a low resolution, where Ghostscript makes it one pixel wide; a rule drawn as a fill or a
  stroke does not. The page reports `pdf.by_standard` where Ghostscript's placement gives
  other pixels.
- In detail: a stencil mask one sample wide or high is not grown to whole pixels. An image or
  a stencil mask with one sample across a side narrower than a pixel is not moved to the
  nearest pixel centre, also under a soft mask, so it paints nothing where it covers none.
  Where an outer edge of an image falls exactly on pixel centres, the pixels of the edge at
  the smaller device coordinate are painted and those of the other edge are not. Inside a Type
  3 glyph (but for the last item here) and where the filter of `/Interpolate true` draws the
  image, images are placed as before.
- The same holds for every image and stencil mask in a tiling pattern cell: an image is no
  longer grown to whole pixels there, nor averaged when it is reduced without
  `/Interpolate true`. In a pattern along the device axes whose step is not a whole number
  of pixels, upright images that fill a cell leave no seam between the cells. Before, a cell
  whose resources name transparency left bare columns or rows, as Ghostscript does at
  `TilingType` 2.
- A stencil mask one sample wide or high in a Type 3 glyph is no longer grown to whole
  pixels, as in Ghostscript, also where the glyph is shown in a tiling pattern cell or
  paints one.
- `-dPreserveHalftoneInfo=false` removes `/HT` from every graphics state; before, it stopped
  the run on a page that has one. Without the key halftones are kept, where Ghostscript
  removes them.
- `-dPDFSETTINGS=/screen` and `/ebook` remove overprint, black generation and undercolour
  removal from the graphics states, and `/ebook` turns the pages as
  `-dAutoRotatePages=/All`; the `switch.ignored` warnings for these parts are gone.
- `-dCompatibilityLevel=1.3` without `-dPDFX` and `-dPDFA` no longer stops with
  `version.lower` on a transparent file without a CMYK profile: the pages are flattened to
  DeviceRGB. With `-sColorConversionStrategy=Gray` or `=RGB` they are flattened to
  DeviceGray or DeviceRGB, also beside a CMYK output intent.
- `-dBlackPtComp`, on without the key, acts on flattened pages in CMYK, gray and RGB. Before,
  a flattened page had no black point compensation, so its converted colours can differ;
  `-dBlackPtComp=0` gives the old ones.
- On a local disk `pdfwrite` writes the output to the file as it is made, so a run no
  longer holds further copies of it in memory. On a volume not known to be local it waits
  until the system has sent the file there, so that a full disk told late leaves the old file.
- The new field `gs::exec::Report::document` holds the output of `pdfwrite` for standard
  output, which `Report::data` held before. The new field breaks code that builds `Report`
  or takes it apart field by field.
- `-dNoOutputFonts` turns more text into outlines and stops less often. Before, it stopped
  with `transform.text_not_ready` or `transform.text_repair` on:
  - text whose stroke is painted with a tiling pattern;
  - a stroke in a Type 3 glyph with `d1`: it takes the nonstroking colour of the show
    (ISO 32000-2, Table 111), where Ghostscript's output strokes in the stroking colour. It is
    still refused when the two colours differ and the nonstroking one is outside DeviceGray,
    DeviceRGB and DeviceCMYK, or when `op` and `OP` differ. `gs` in such a glyph is kept when
    it sets the line only and left out when it sets transparency only;
  - text in a form or a Type 3 font in a layer that is off. The layer goes on hiding it, and the
    outlines show when it is switched on;
  - text in a Type 3 font under transparency at `/TK true`, the default, also where no glyphs
    overlap;
  - glyphs of a text object that overlap under transparency at `/TK true` (9.3.8), when only
    text operators stand between their shows, and glyphs with outline points painted by
    `2 Tr` or `6 Tr` under transparency: they are written into forms with a knockout
    transparency group;
  - text after a `Tf` with a name the resources do not hold: the outlines of Helvetica, with the
    warning `transform.text_substituted`;
  - pages with an annotation `/Rect` of zero width or height, or with a font whose program has a
    filter that is not read.
- Text in the appearance of an annotation that its layer hides is now converted. Before, it stayed
  text with the warning `transform.text_kept`.
- The content of hidden forms is now read. An error there, or something in hidden text that cannot
  be converted, stops the run as it does in shown content.
- `-sProofProfile` renders pages with transparency on the CMYK raster devices. The page is
  composed in the space of the proof profile, and its process plates go to the output profile
  once. Before, such a page stopped with `render.not_ready`. It still stops when, under a proof
  profile other than the output profile, `-sVectorICCProfile`, `-sImageICCProfile` or
  `-sTextICCProfile` names a profile other than the output profile; with `-difPDFDraft` the
  page is drawn without that profile, and a `render.draft` warning names it. Differences from
  Ghostscript are listed in `docs/guide/compatibility.md`.
- Under a `-sProofProfile` other than the output profile the `/CS` of the page `/Group` is
  compared with the proof profile. An opaque page whose `/CS` is the proof profile is no
  longer composed for that; one whose `/CS` is the output profile now is.
- The `render.omitted` line and the file of `-sifPDFOmitted` count and list the new records
  of `ifpdf-render`, and give the reasons as `ifpdf-render` now does.
- A TrueType font whose glyphs refer to others in a fan, or whose glyph programs each copy
  a large table, could keep a run busy for hours. It now ends within a minute on a Mac of
  2026, with `render.limit` (`font_freetype`).
- A page of numbers or of closing brackets without operators ran for many minutes. The
  interpreter's work now has a limit, `pdf.limit` with "page work limit exceeded", which
  such a page reaches within about four minutes; `ifpdf info` notes `info.limit` for the
  work of all pages of a call. Forms repeated through many levels stop at it too. No page
  of the test corpora reaches a hundredth of this limit or of the limit of font work.
- `function_ops` counts what a function costs, not how many operators it has. The defaults are
  2^34 for a conversion (was 2^32) and 2^39 for a rendered page at up to 600 ppi (was 2^36).
  Pages painted with usual functions are drawn as before, and sampled functions with more bits
  or more inks are drawn on larger sheets. A sheet of A0 at 600 ppi painted once by a very
  dear PostScript function can now end with `render.limit`; a smaller sheet or a lower
  resolution is drawn. A caller of the library can raise the limit. The units are in
  `docs/guide/limits.md`.
- Images in a DeviceN or Separation space spend `function_ops` too, where their colours are
  converted to the output: each sample that differs from the one before it pays for the tint
  function, again at every draw of the image. A page holds more such samples than before with
  a sampled tint function, and fewer with an exponential one, still over 14 sheets of A0 at
  600 ppi.
- The limits `work` and `pixels` count more of what a page really costs: each image, mask,
  shading and glyph drawn, the pieces a clip cuts them into, and the marks and rows of
  transparency. `work` is 2^32 at up to 600 ppi (was 2^34), `pixels` stays at 2^38. The units
  are in `docs/guide/limits.md`.
- Some extreme pages that were drawn before now end with `render.limit`: over 33 million
  images or 67 million glyphs, over 4 billion narrow marks under transparency, or several
  sheets of A0 at 600 ppi full of tiny spans. The limits are shared, so a page that uses
  several of these at once is refused sooner. Production pages measured at 600 ppi stay at
  least 4.7 times below the limits; large sheets that need `--memory` raised, 1.8 times.
  Ghostscript has no such limits. A caller of the library can raise every limit; on the
  command line `--memory` raises `memory`, and `--limit` raises `work`, `pixels`, `image_work`
  and `shade_pieces`.
- Now drawn, refused before with `render.limit`: more of the skewed images with samples finer
  than the pixels, of the images under `/Interpolate` that are shown far reduced, and of the
  finely turned hatches, such as one with a step of .01 pt over A4 at 600 ppi.
- The macOS programs of the release archives are signed with a Developer ID and notarized by Apple:
  a downloaded copy starts without removing the quarantine attribute. Its first start needs the
  network. The Windows program is still not signed.
- An image with `/Interpolate true` that is far larger than its place on the page, such as a large
  one-bit separation shown at screen resolution, and a stencil mask of that kind, is drawn faster.
  A large one is filtered on several cores. The pixels are those of before.
- Such an image takes less of the render's work limit, `work`, so a page that this limit refused
  may be drawn now. A page over the limit is still refused only after the time is spent,
  which may now take longer.
- `painted` of `ifpdf info` follows the transparency groups and blend modes. A page can gain the
  four process inks, also where a plate stays empty. It can lose a spot ink of a DeviceN that also
  names a process ink, where a group converts it, and Cyan, Magenta and Yellow under overprint
  mode 1 in a group that is not isolated.
- A page whose resources have wide colour spaces parsed over and over can lack inks of further
  DeviceN spaces in `ifpdf info`, with an `info.limit` note.
- The `schema` number of `ifpdf info` is 22 (was 17).
- A colour conversion of `pdfwrite` converts what a layer that is off hides, as if the layer
  were on, and `-dBlackText` and `-dBlackVector` reach it there, with or without a
  conversion. Hidden content can now stop the run as visible content does.
- Tiling patterns and Type 3 glyphs that nothing paints, forms and appearances whose `/BBox`
  has no width or height, button icons, overlays of redactions, appearances of `/Names /AP`
  and images of `/Alternates` are converted. One that cannot be converted in full stays as
  written, is named in the warning `transform.uncalled`, and no longer refuses the file.
- A shading pattern that nothing paints, not even one of these objects, and the template
  pages of `/Names /Templates` stay as written, and the same warning names them; for a
  shading pattern written directly in a resource dictionary it names the object that holds
  it.
- A colour conversion no longer refuses `/UseBlackPtComp` in a graphics state: it follows
  `ON` and `OFF`.
- A colour conversion also follows `/RI` and `/UseBlackPtComp` in the `/ExtGState` of a
  shading pattern.
- A JPEG 2000 image without `/ColorSpace` is converted by the space of its data.
- More damaged and unusual JPEG 2000 and CCITT images are drawn, and what was wrong with them
  is said in `pdf.image` or `pdf.by_standard`.
- CCITT Group 3 rows without an EOL pattern that are drawn at `/K` above 0 without
  `/EndOfLine true` give `pdf.by_standard` (ISO 32000-2, 7.4.6, Table 11); Ghostscript draws
  none of them, or the first and part of the second (`docs/guide/compatibility.md`).
- Every warning of the JPEG 2000 decoder is reported as `pdf.image`, not the first alone;
  past the first 16, their number.
- A tile that the header of a JPEG 2000 image declares and the data do not hold is reported
  as `pdf.image`, with the number of such tiles; Ghostscript gives no message. A version
  change (`-dCompatibilityLevel`) that has to rewrite such an image refuses it as damaged.
- `/BitsPerComponent` of a JPEG 2000 image or `/SMask` that is not 1, 2, 4, 8 or 16 gives
  `pdf.by_standard`: it is ignored, the data give the depth (ISO 32000-2, Table 87). A JPEG
  2000 `/SMask` without the key no longer gets the note that it is absent.
- sYCC JPEG 2000 data with an opacity channel give `pdf.by_standard` also without
  `/SMaskInData`: they are converted, where Ghostscript draws Y, Cb and Cr as R, G and B. The
  drawing is the same as before.
- For JPEG 2000 images with small code blocks or precincts `codec_memory` and the memory of
  the page count more than before (`docs/guide/limits.md`).
- Pages that `pdfwrite` flattens at `-dCompatibilityLevel` below 1.4, `-dPDFX=1`, `=3` and
  `-dPDFA=1` follow `-sDefaultGrayProfile`, `-sDefaultRGBProfile`, `-dRenderIntent`,
  `-dVectorIntent`, `-dTextIntent`, `-dImageIntent`, `-dBlackPtComp`, `-dKPreserve` and `-r`,
  as under `-dHaveTransparency=false`. So PDF/X-1a, PDF/X-3 and PDF/A-1 files with a flattened
  page change. Unlike Ghostscript, beside a CMYK output intent DeviceCMYK keeps its numbers.
- At `-dPDFX=1`, `=3` and `-dPDFA=1` the keys `-r`, `-dRenderIntent`, `-dVectorIntent`,
  `-dTextIntent`, `-dImageIntent`, `-dBlackPtComp`, `-dKPreserve`, `-dOverrideICC` and
  `-dUseFastColor` after the first input now give the warning `switch.ignored`, an error with
  `-difPDFStrict`; before, they were passed over in silence.
- At `-dPDFX=1`, `=3` and `-dPDFA=1` a `-sDefaultGrayProfile`, `-sDefaultRGBProfile` or
  `-sDefaultCMYKProfile` of another colour space than its key names now stops a run that can
  flatten with `profile.space` (before, the keys were not read).
- Of an `-r` of two values the image of a page flattened by a version below 1.4, `-dPDFX=1`,
  `=3` or `-dPDFA=1` takes the larger, with the warning `switch.ignored` (before, the first
  value below 1.4, without a message); Ghostscript writes both resolutions.
  `-dHaveTransparency=false` refuses two values. The same warning names `-dOverrideICC=true`
  without a colour strategy and `-dUseFastColor=true` where a page was flattened, keys that
  act in Ghostscript; with `-difPDFStrict` it is an error.
- `-dCompatibilityLevel` below 1.4 on a file with a transparent page, now also on one that is
  already PDF 1.3, does what `-dHaveTransparency=false` does: the image keys act on the image, the source images leave the
  file, `/NeedAppearances true` is no obstacle beside a colour strategy. With
  `-sColorConversionStrategy` the image has the colour of the strategy; a CMYK output intent no
  longer comes first. A page that cannot be flattened stops the run with the code of the
  flattening (`flatten.spots`, `flatten.not_ready`, `flatten.render`), no longer with
  `version.lower`. The image is made before the other steps, so `-dAutoRotatePages` finds no
  text on such a page.
- At such a level a page whose only transparency is the view of a printed annotation without
  `/AP` (a Highlight, `/CA` below 1, `/BM`) becomes an image; before, the annotation lost its
  opacity, or the run stopped at the `/BM`.
- Printed annotations of a transparent page are drawn into its image at each of these ways, and
  the form fields among them leave the form (`flatten.form`). Before, a transparent one stopped
  the run and the others stayed over the image.
- `-dBlackText` and `-dBlackVector` on `pdfwrite` run beside `-dKPreserve`, `-dVectorIntent`,
  `-dTextIntent`, `-dImageIntent`, `-dUseFastColor` and `-dOverrideICC=false`.
  `-dOverrideICC=true` is still refused, and the raster devices still refuse all of them.
- A file that claims PDF/X is drawn through the profile of its own output intent, without a
  switch, on the CMYK devices (`tiffsep`, `tiff32nc` and the others) and in the print proof
  (`-difPDFProof`), as ISO 15930 says; under a claim of PDF/X-6 each page goes by its own intent
  where it has one. Until now the built-in ISO Coated v2 served; Ghostscript uses the intent
  only with `-dUsePDFX3Profile`. Plates can change in PDF/X files with RGB, Lab or ICC-based
  colour, or spot colours drawn through their alternate; DeviceCMYK and DeviceGray keep their
  numbers when no profile switch is given. The proof of such a file changes too. A
  `pdf.by_standard` line names the output condition where it takes the place of a built-in
  profile; an intent that cannot be used gives a `pdf.output_intent` line and the built-in
  profile. On the CMYK devices `-sOutputICCProfile` and
  `-sDefaultCMYKProfile` have priority over the file, each for its own profile. So with one of
  them alone DeviceCMYK of a PDF/X file is now converted between the profile of the file and the
  given one, and pure black becomes four inks. To keep the numbers, give both switches the same
  profile. `-dUsePDFX3Profile=false` gives the former plates. The library crates keep their
  default.
- Files made for print are drawn as in print on the 8-bit RGB and gray devices (`png16m`,
  `jpeg`, `tiff24nc`, `tiffscaled24`, `pngalpha`, `png16malpha`, `pnggray`, `jpeggray`,
  `tiffgray`, `tiffscaled8`), without a switch: a file with overprint, or one that claims PDF/X
  (unless every print condition is an RGB or a gray one). The colours of these files change:
  overprinted inks mix instead of hiding what is below, RGB colours go through the print
  profile, and DeviceGray is black ink, so `0.5 g` is 157 on `png16m`, not 127. One
  `pdf.by_standard` line for each such input says so. `-difPDFProof=false` gives the former
  colours; every other file keeps its former bytes. Ghostscript simulates the press only with
  `-dOverprint=/simulate`.
- Such files can take longer to draw: on three measured files up to 1.6 times the CPU time on
  `png16m` and up to 1.8 times on `pngalpha`, where the page is drawn twice.
- `-dOverprint=/simulate` is accepted on these devices. With `-dOverprint=/disable` overprint
  alone does not make a file one for print there; a claim to PDF/X still does, and every object
  knocks out.
- The profile keys mean the same with the print proof and without: `-sOutputICCProfile` is the
  profile of the device and of the file written, `-sDefaultRGBProfile` the source of DeviceRGB,
  `-sDefaultCMYKProfile` the source of DeviceCMYK and, for a file drawn as in print, the print
  profile too, so DeviceCMYK keeps its numbers and its overprint. With `-difPDFProof` this
  changes the picture under `-sDefaultCMYKProfile`, which gave the source alone. An RGB print
  condition of a PDF/X file is the source of DeviceRGB in the print proof too.
- The print proof no longer refuses `-sOutputICCProfile` and `-dBlackPtComp=0`, nor
  `-sDefaultRGBProfile` on RGB devices. `-dUsePDFX3Profile` no longer needs `-difPDFProof`
  for a file drawn as in print.
- For a file drawn as in print `-sDefaultGrayProfile` and, without `-difPDFProof`,
  `-dDeviceGrayToK=false` have no effect and give a `switch.ignored` line, an error with
  `-difPDFStrict`. With `-difPDFProof` the gray devices used to refuse
  `-sDefaultGrayProfile`; `-dDeviceGrayToK=false` stays refused.
- `pngalpha` and `png16malpha` drawn as in print keep painted white opaque and the alpha of a
  translucent object. With `-difPDFProof` white used to be a hole, and a soft shadow stood in
  an opaque box.
- The print proof on RGB and gray devices keeps the thin stems of small text on pages with
  transparency.
- `pbmraw`, `pngmono`, `pngmonod` and `tiffscaled` without `-difPDFProof` keep their pixels; a
  `pdf.by_standard` line tells that the overprint of a file is not applied there.
- `pdfwrite -sColorConversionStrategy=CMYK` converts to the profile of the output intent of a first
  input that claims PDF/X, and under a definition file or `-c` that sets `/OutputIntents` to the
  profile given there. Until now the built-in ISO Coated v2 served, as in Ghostscript. RGB, Lab,
  ICC-based colour and the alternates of spot colours change in such files; DeviceCMYK keeps its
  numbers. One `pdf.by_standard` line tells it. `-dBlackText`, `-dBlackVector` and the flattening
  of such a run use the same profiles. `-sOutputICCProfile` comes first, and
  `-dUsePDFX3Profile=false` gives the former colours.
- In the same conversion the RGB profile of the output intent of a first input that claims PDF/X is
  now the profile of DeviceRGB, unless `-sDefaultRGBProfile` or `-dUsePDFX3Profile` is given or a
  definition sets `/OutputIntents`.
- The same conversion keeps the output intent whose profile the colours went to, removes the others,
  and keeps the PDF/X and PDF/A claims that still hold. Until now all of them were dropped. This
  holds for a profile given with `-sOutputICCProfile` too, and for a file whose output intent is the
  built-in ISO Coated v2, with a claim or without. Where a page was made for another CMYK condition
  all output intents go, with a `pdf.output_intent` line.
- Where the output intent of such a PDF/X file or of a definition cannot be used, for example because
  it names its condition without a profile, the built-in profile serves as before, and a new
  `pdf.output_intent` line gives the reason.
- The same conversion keeps what covers under overprint mode 1 (ISO 32000-2, 8.6.7): an RGB, gray or
  ICC-based colour that becomes a CMYK colour with a zero is written in DeviceN of the four process
  inks, with a `pdf.by_standard` line. Until now it was written in DeviceCMYK, as Ghostscript does,
  and the colour beneath showed through, with a `transform.opm_zero` line. Where such a colour
  cannot be written so, the run stops with `transform.not_ready`: on a page without a resource
  dictionary and in a resource dictionary shared with a mask. `-difPDFKeepUnconverted=true` leaves
  the object as written.
- The `g3`, `g4` and `crle` compressions of 1-bit TIFF take far less CPU time, and `tiffsep1`
  screens and encodes its plates on every thread.
- `-dBufferSpace`, `-dBandBufferSpace` and `-dMaxBitmap` now act on the CMYK and separation
  devices; before, they had no action there. The first two set the pass budget of a large page, at
  least 256 MiB, and a page whose output bitmap is at most `-dMaxBitmap` has no budget. The
  pixels do not depend on them. A command line that already gives `-dBufferSpace` or
  `-dBandBufferSpace` to these devices now takes less memory on a page over the budget and may
  take longer; `-dMaxBitmap` at or above the output bitmap of the page lifts the budget.
- `pdfwrite` with `%d` opens and prepares an input once instead of once for each file, which
  makes splitting a long file much faster. The warnings of the steps done once come once an
  input, and `edit.page_widgets` once a run for a page.
- With `%d`, a file of one page from a longer input has no bookmarks, as in Ghostscript, and
  no page mode `/UseOutlines`; `pdfwrite.outline_dropped` tells it. That warning is now given
  in this case only: a join keeps the bookmarks of every input. An input of one page keeps
  both.
- When `pdfwrite` leaves pages of an input out, the structure tree goes with the pages: an
  element whose content is all on pages left out is removed, with its `/ActualText`.
- When pages of the first input are left out and more object numbers would be free than
  used, the objects get new numbers, so a file of a few pages of a long input is much
  smaller.
- An annotation without `/Subtype`, or a shown widget without `/FT` or `/T`, in an input
  joined after the first is left out with `pdf.gs_repair`, as Ghostscript leaves it out,
  instead of stopping the run with `pdf.malformed`.
- `pdfwrite.tree` also tells of parts of a structure tree that repeat or do not read, when
  pages are left out.
- A join names the trees of `/Names` of a later input that are not carried
  (`pdfwrite.join_names`).
- A document in which a spot ink takes part in overprint is drawn as in print on `tiff32nc`,
  `tiffscaled32`, `tiff64nc`, `tiffscaled4`, `pamcmyk32`, `jpegcmyk`, `inkcov` and `ink_cov`,
  without a switch: its spot inks are added into the four channels, so that what overprints them no
  longer knocks them out. The picture and the ink coverage of these documents change; a tint
  changes too where the tint function of the ink is not a straight line. One `pdf.by_standard`
  line for each such input says so. Every other document keeps its former bytes.
- `-difPDFProof=false` acts on these devices, where it had no action: it gives the former picture,
  which is the default of Ghostscript. Ghostscript draws such a page as in print only with
  `-dOverprint=/simulate`, goes by the resources of each page and not by what the document paints,
  and draws text there as on `tiffsep`; the engine keeps the glyph edges of these devices.
- Documents drawn as in print can take longer and take more memory, a plane for each spot ink. A
  document with overprint states and spot inks is first looked through over all its pages, which
  can add time to a run over a few of its pages.
- Warnings and errors of the PDF reader and of page content write a control character of a
  quoted name or operator of the file (a line feed or an escape, for example) as `#` and
  two hexadecimal digits a byte, so that it does not break the message into lines or reach
  the terminal. More of these messages cut a name of more than 64 bytes and give its length.
- `-dNoOutputFonts` turns three more kinds of text into outlines, where it stopped with
  `transform.text_not_ready`:
  - text in a font set by the `/Font` of an ExtGState that is an object of its own (ISO
    32000-2, Table 57);
  - a Type 3 glyph with `d1` that calls a form, when the form sets no colour and no
    rendering intent, names no resource, shows no text, holds no inline image other than a
    mask and has no transparency `/Group`;
  - `gs` in such a glyph with keys of the line beside keys of transparency or colour
    rendering (such as `/ca` or `/TR`): the line keys become operators. `/SA` beside such
    keys, and there a line key with a value out of its range, are still refused.
- `-dNoOutputFonts` refuses, with `transform.text_not_ready`, a Type 3 font written in the
  `/Font` array of an ExtGState in place of a reference.
- `-dNoOutputFonts` refuses, with `transform.text_context`, a form XObject called both at
  `/TK false` and at `/TK true` that shows a `d0` glyph of several paints which is
  transparent itself, in an opaque show.
- `-dPDFA` embeds the fonts of layers that are off and of the states of printed annotations
  that are not in effect. Before, a font that only such content uses stayed unembedded in a
  file written with the PDF/A claim.
- `-dPDFA` takes out a chain of references that leads back to itself, under any key; in an
  array the item becomes null. Before, it could stay in a file written with a claim, which
  a validator could not check. Reported with `pdfa.fixed`, which names the first 20 places in
  an object and counts the rest. A loop in `/Fields` of `/AcroForm` still ends with no file,
  and one in a `/Contents` array with no claim, or with `=1` and `=2` no file.
- `-dPDFA` takes out `/TR /Identity`, `/TR2 /Identity` and a `/TR` beside `/TR2` under every
  `-dPDFACompatibilityPolicy`, when no graphics state of the file has a transfer function in
  effect; before, `=0` wrote no claim for them. Reported with `pdfa.fixed`, which names the
  first 20 of an object and counts the rest. Where Ghostscript lightens a 1-bit device by a
  default transfer that `/Identity` switches off, the written file comes out lighter there
  than the input.
- `-dPDFA` no longer stops with `-dPDFACompatibilityPolicy=1` or `=2`, or warns `pdfa.kept`
  with `=0`, for a TrueType font that is not embedded and whose `/Encoding` is missing or
  breaks a rule, when the font gets embedded: the embedding writes a lawful font dictionary.
- `-dPDFX=4` no longer claims PDF/X-4 for a file whose XMP gives a property twice with two
  values that the conversion does not set, or has an `xmp:CreateDate`, `xmp:ModifyDate` or
  `xmp:MetadataDate` that is not a date and that the conversion cannot replace; under
  `-dPDFACompatibilityPolicy=1` or `=2` the run is refused. A bad `xmp:CreateDate` or
  `xmp:ModifyDate` is replaced from `/CreationDate` or `/ModDate`; no key mends a bad
  `xmp:MetadataDate`.
- `-dPDFX=4` writes a property that the XMP gives twice with one value once, and of several
  `pdfxid:GTS_PDFXVersion` only `PDF/X-4`. Another known claim among them is dropped with a
  `pdfx.no_claim` warning, and refused under `-dPDFACompatibilityPolicy=2`.
- With `-dPDFX`, a claim of the input that a colour conversion removes, or that goes because the
  dates cannot be read, now has its `conform.dropped` line, as with `-dPDFA`.
- `-dPDFA` checks every PDF/X version that the XMP gives, not only the first, and drops a PDF/X
  claim whose XMP gives a property twice, with a `conform.dropped` line for each.
- The devices that draw a PDF/X file through its output intent read every version that the XMP
  gives, as they read the one in `/Info`. A file with PDF/X-6 after another version is drawn
  through the output intents of its pages, where before the one of the document served.
- Every device that writes files writes each one beside its target and renames it over the
  target at the end of the run. The folder must allow a new file and the target must allow
  being replaced: a folder that allows no new file, or a file bind-mounted into a container,
  is now `output.write`. The new file keeps the permission bits of the old one, not its owner,
  access lists, extended attributes or hard links. With `%d` no page file appears before the
  end of the run, and the old and the new files take disk space together. Ghostscript writes
  into the target page by page and keeps the pages before an error. Details are in
  `docs/guide/output.md`, "How the files reach their names".
- A target that is not a regular file (`/dev/null`, a named pipe) or that names a
  descriptor (`/dev/fd/3`) takes the finished file and is never removed. A TIFF or PSD file
  for such a target is held in memory until it is complete.
- On Unix, SIGINT or SIGTERM after `pdfwrite` or `txtwrite` has created its first new file
  stops the run, which leaves the targets as they were, removes its new files and ends by the
  same signal without a message. A second signal ends the process at once and leaves the
  hidden `.part` files.
- A page box chosen with `-dUse*Box` that has no area inside MediaBox now stops the run with
  `switch.unsupported` under `-dPDFFitPage` and on `nullpage` too, as Ghostscript stops
  there.
- The checks of `-sFONTPATH` and the other substitute font keys, `-dMaxSpots` and
  `-dNOCACHE` read the annotations as the device draws them. On the raster devices and on
  `pdfwrite -dPreserveAnnots=false`, a font that is not embedded in an appearance the engine
  makes itself now stops the run with `switch.unsupported`, and with `-dShowAnnots=false` no
  annotation counts.
- `gs::cond::facts` takes the family of the device as a third argument. It breaks code that
  calls it.
- `-dCompatibilityLevel` and `-dPDFX` convert a JPEG 2000 image with opacity in its data
  (`/SMaskInData`), where the run stopped with `version.lower`: at 1.4 the opacity becomes an
  `/SMask`, at 1.3 the pages that draw the image are flattened, with `version.changed` for the
  opacity that is not written. Opacity data of some kinds outside the standard are read as
  Ghostscript draws them, with `pdf.gs_repair`.
- The messages `version.changed` and `version.lower` name the page and the object, where there
  is one: `(page 3, object 5 0)`.
- `-dCompatibilityLevel=1.3` takes less processor time on files of many pages.
- `-dCompatibilityLevel` of 1.5 to 1.7 reads the content of a PDF 2.0 input to look for UTF-8
  text, on every core. On a file of 30,000 pages of compressed text this adds about half as
  much processor time as the rest of the run takes.
- `pdfwrite` with `-sColorConversionStrategy=RGB`, also as part of `-dPDFSETTINGS=/screen` and
  `/ebook`, or `=Gray` reads DeviceCMYK, and with `=Gray` DeviceRGB, of a first input that claims
  PDF/X through the profile of its output intent, with a `pdf.by_standard` line. Until now
  the built-in profiles served; in Ghostscript the intent of the input changes nothing here.
  `-sDefaultCMYKProfile` and `-sDefaultRGBProfile` come first, and `-dUsePDFX3Profile=false`
  gives the former colours. All pages of one output file are read through the profiles of the
  first selected page; a `pdf.output_intent` line names a later input with another condition,
  but for an RGB condition at `=RGB`, which changes nothing there.
- `-dBlackText` and `-dBlackVector` judge a colour by the same profiles, so whether it becomes
  black or white can differ from before. Without a colour conversion they take the profiles that
  `=CMYK` would take, those of the output intent of a definition file or `-c` included; no
  colour is converted. `-dUsePDFX3Profile=false` gives the built-in profiles.
- Flattening under `-dHaveTransparency=false` or a lowered PDF version, and a run that takes its
  CMYK profile from a definition file or `-c`, now take that of the output intent with
  `/S /GTS_PDFX` before that of any other intent. Until now the first CMYK profile of the list
  served.
- Breaking, in the library of the command-line crate: `pdfwrite::plan::Colours` has a lifetime
  and the new fields `black`, `removed` and `more`; `pdfwrite::plan::version_flatten` and
  `pdfa_flatten` take a `pdfwrite::plan::Raster`, a new type, in place of the colour target;
  `gs::pdfmark::Condition::NotCmyk` carries a profile.
- Where the edge between two samples of an image falls on a pixel centre, as it does for an
  RGB image drawn at exactly half its size, the composite devices (`png16m`, `pnggray`,
  `tiff32nc`, `tiff64nc` and the like) now take the sample that Ghostscript takes on them.
  Before, they took that of the plates. Pixels change in images of up to 8 bits a component
  with several components (not DeviceN) and in 16-bit images, but for those with a colour
  key.
- The plates (`tiffsep`, `tiffsep1`, `psdcmyk`, `psdcmyk16`) take the composite rule, as
  Ghostscript does, for an image's own `/SMask` (seen at 16 bits) and for an image painted
  directly in the content of a luminosity soft mask.
- An image of up to 8 bits a component that the filter of `/Interpolate true` enlarges to
  more rows than it has is now converted first and filtered after, as in Ghostscript, on the
  RGB and gray devices, `tiff32nc` and `tiff64nc`, and on every device directly in the content
  of a luminosity soft mask. Its colours change. Separation and DeviceN images, reduced
  images and other images on the plates are filtered first, as before.
- With that order the time of a page changes, and it takes more memory. On `tiff32nc` at
  300 dpi an image of 2000 × 2000 samples enlarged to an A4 page took 45 % less processor
  time. One of 8000 × 1000 samples drawn 1000 × 1400 pixels, reduced along its rows, took
  4.6 times as much.
- On the 1-bit devices (`tiffsep1`, `pngmono`) the filter of `/Interpolate true` draws an
  image outside a tiling pattern cell only where it is enlarged to 4 pixels a sample or more
  along an axis, and a stencil mask is drawn as with `-dNOINTERPOLATE`, as in Ghostscript.
- `pdfwrite -sColorConversionStrategy=CMYK` removes the `/Process` of a DeviceN space in another
  space than DeviceCMYK or the output profile, and writes an NChannel as a DeviceN, as `=Gray` and
  `=RGB` do. Until now the run stopped with `transform.not_ready`. Where an NChannel names a
  component of a CMYK `/Process` with another profile, a `pdf.gs_reading` line tells how its number
  was read. Where Ghostscript differs is listed in
  [Ghostscript compatibility](docs/guide/compatibility.md).
- `pdfwrite` with a colour conversion converts a page or a form with a transparency group in a Device
  space under a `/Default*` space, unless `-sBlendConversionStrategy=None` is given or a soft mask
  uses that `/Default*` space too. Until now it stopped with `transform.not_ready`.
- The same correction acts with `-dBlackPtComp=0`, for the objects of one kind with
  `-dVectorBlackPt=0`, `-dTextBlackPt=0` or `-dImageBlackPt=0`, and under
  `/UseBlackPtComp /OFF`. A default command line has compensation on and gives the plates it
  gave.
- `ifpdf info` no longer reports `transparency` for `/CA` or `/ca` of an annotation that has
  an appearance stream, where ISO 32000-2, Table 166 gives the keys no use; without `/AP`
  it still does.
- In `features` of `ifpdf info`, `annotation_opacity` now stands for `/BM` of an annotation
  alone, and `content_composes` stands on every page whose content, outside annotations,
  paints an alpha below 1, a soft mask, an image with `/SMask` or an isolated or knockout
  group.
- A CID that a `/CIDFontType0` program lacks is drawn with the glyph of the notdef CID that
  the CMap gives for its code, where the program has it (ISO 32000-2, 9.7.6.3), with a
  `pdf.by_standard` note where that glyph is not the one of CID 0. Before, as in Ghostscript,
  it was the glyph of CID 0, which stays where there is no such notdef CID.
- A stroke in a Type 3 glyph opened by `d1` takes the fill colour, alpha and overprint of the
  show at every size and under `-dNOCACHE`, and where the stroke colour is a pattern too (ISO
  32000-2, Table 111). Ghostscript uses the stroke colour for a glyph too large for its glyph
  cache and under `-dNOCACHE`; where the colours differ there, a `pdf.by_standard` note
  says so. Where the show fills with a tiling pattern, such strokes are as before.
- `-dPDFA=2`, `-dPDFA=3` and `-dPDFX=4` find text that shows `.notdef` where a CID is not in
  the CFF program of its `/CIDFontType0` font, for every kind of CFF program. Such a file gets
  no claim; under `-dPDFACompatibilityPolicy=1` and `=2` the run stops.
- `ifpdf info`: a page whose forms set one large `DeviceN` space, with a name inside it
  that leads to two objects in turn, no longer ends with `pdf.limit` at the item limit. The
  report lists the names of the space at each image, so with thousands of images it can take
  more than a gigabyte of memory.
- A conversion by `-sColorConversionStrategy` converts more of what no page shows: named spaces
  (ICCBased, CalGray, CalRGB, Lab, and Separation over one of these or a Device space), images,
  shadings, shading patterns and tiling patterns in the `/D`, `/R` and other `/N` appearances of
  annotations, in annotations that do not print, in patterns, glyphs, icons and forms that
  nothing paints.
- Under `-dPDFX=1`, `=3` and `-dPDFA=1` a transparent page becomes an image before the image keys
  run, where the output condition is known: `-dColorImageResolution`, `-dPDFSETTINGS` and the other
  image keys now act on it, as at a version below 1.4 and as in Ghostscript. An annotation without
  an appearance stream that is transparent alone on its page (a Highlight, `/CA`, `/BM`) makes the
  image too, where it lost its transparency or stopped the run with `version.lower`. Such a page is
  no longer turned by `-dAutoRotatePages` or outlined by `-dNoOutputFonts`, and its fonts are not
  embedded. As before, the image is made after the image keys beside a colour strategy with
  `-difPDFKeepUnconverted=true`, and where a definition file or `-c` brings the output intent beside
  a strategy whose colours go to another profile.
- For pages that become images before the image keys, `<n>` of `flatten: <n> object(s)` in the
  line `pdfx.fixed` or `pdfa.fixed` is the number of pages; under `-dPDFA=1` it took in other
  changed objects too. Where pages are flattened both before and after the image keys the line
  comes twice.
- A page that cannot be made an image before the image keys run stops the run with its own
  `flatten.*` code in place of `version.lower` or `pdfa.field`. Where the image is made after them
  the code stays `version.lower` or `pdfa.field`, with the `flatten.*` code in the text.
- `-dVectorBlackPt`, `-dTextBlackPt`, `-dImageBlackPt`, `-dVectorKPreserve`, `-dTextKPreserve` and
  `-dImageKPreserve` act on the marks of their kind on a flattened page. `-sVectorICCProfile`,
  `-sTextICCProfile` and `-sImageICCProfile` do not, unlike in Ghostscript, since an image has one
  colour space; they now give the warning `switch.ignored` (an error under `-difPDFStrict`).
- **Breaking:** `gs::pdfmark::Condition::Cmyk` has named fields: `profile`, the one it held, and
  `pdfx` and `pdfa`, the CMYK profiles of the first `GTS_PDFX` and `GTS_PDFA1` intent.
- Splitting a long file into single pages with `pdfwrite` (`-o p%d.pdf`) takes much less work
  for each file after the first: in the tagged 2,000-page books measured, less than a
  thirtieth of the processor instructions it took before. The files are byte for byte the
  same. A damaged input may split as slowly as before.
- An input file of up to 2 GiB is read, or of ¾ of the memory of the machine where that is less,
  but always of 256 MiB; it was 256 MiB everywhere. A longer file is refused with `pdf.limit`
  before it is read, by `ifpdf info` too, which before read it whole first. No key changes this
  bound.
- `pdfwrite` writes an output of up to 2 GiB.
- `-dPDFA` counts a key whose value is null, or a reference to null or to no object, as
  absent. At a key that PDF/A forbids or limits, such as `/TR`, `/HTP` or
  `/NeedAppearances`, such a reference is taken out of the file as a fix (`pdfa.fixed`)
  under every `-dPDFACompatibilityPolicy`, also from a file that conforms and has its claim;
  a direct null stays. Before, `=0` wrote no claim, or one that did not hold, `=1` reported
  a removal and `=2` stopped.
- `-dPDFA=2` and `=3` treat an annotation whose `/F` refers to nothing as one without `/F`
  (6.3.2-1), and an embedded file whose `/F` or `/UF` does as one without that key (6.8-2);
  a missing `/UF` is written from `/F`.
- `-dPDFA` with `-dPDFACompatibilityPolicy=0` names with `pdfa.kept` every rule that keeps
  the claim away, also one that could not be checked; before, `pdfa.no_claim` could stand
  alone.
- Pages are drawn by the two rules above for membership dictionaries and for `/BaseState /OFF`,
  in print and with `-dPrinted=false`, and a conversion below PDF 1.5, which removes hidden
  content, keeps and removes by them. See
  [Ghostscript compatibility](docs/guide/compatibility.md).
- `ifpdf info` reads alternate configurations by the categories above, and counts the labels of
  the layer tree towards its limit of items.
- In the content of a luminosity soft mask, a DeviceGray, DeviceRGB or DeviceCMYK colour that
  `/DefaultGray`, `/DefaultRGB` or `/DefaultCMYK` replaces goes to the mask by the profile of
  that default space (ISO 32000-2, 8.6.5.6). Before, `/DefaultGray` and `/DefaultCMYK` had no
  effect there and an ICCBased, CalGray or CalRGB `/DefaultRGB` was read as DeviceRGB, so the
  picture did not change with it. The same holds for a colour set on the page that the mask
  inherits. A space set in the mask explicitly, the group `/CS` and `/BC` are read as before. In
  the mask Ghostscript applies no default space to an image, to the base of an
  Indexed space, to the alternate of a Separation or to the underlying space of a Pattern; these
  and its other differences carry a `pdf.by_standard` note (`docs/guide/compatibility.md`).
- `ifpdf info` names the ICCBased space and the profile of a `/DefaultGray` or `/DefaultCMYK` that
  a colour in a soft mask is taken by, where it named DeviceGray or DeviceCMYK. For `/DefaultRGB`
  it did so before.
- `pdfwrite` with `-sColorConversionStrategy` converts a soft mask that inherits, from the mask
  around it, a colour that a default space replaces; before, the run was refused with
  `transform.not_ready`.
- Without anti-aliasing a horizontal or vertical line of a pixel and wider under `/SA true` is
  as many whole pixels thick as is nearest to its width: `1 w` at 72 ppi is one pixel and
  `2 w` two, as with anti-aliasing. Before, and in Ghostscript, they are two and three. A
  round dot of such a width is likewise as many pixels across. The page reports both with
  `pdf.by_standard`.
- The text of a field or a `FreeText` without `/AP`, where it has no byte order mark, is read
  as PDFDocEncoding (ISO 32000-2 7.9.2.2) also in the font its `/DA` names: a byte stays a
  code of the font only where the font maps it to the same character, or to another space or
  hyphen in place of the space or the hyphen, or says nothing of it.
  So in a WinAnsiEncoding font the byte 92 is the trade mark sign, and under `Identity-H` the
  string is read as text, not as codes. A character the font has no code for is shown in
  another face, and flattening refuses such a text (`annots.own_view`). Ghostscript shows
  each byte as a code of the font.
- A comb field without `/AP` has one character in each of its `/MaxLen` cells. Ghostscript
  draws one line. A Comb flag that the field cannot carry is read as absent, with a
  `pdf.content` note.
- `/MK /R` of a field without `/AP` turns its text. Ghostscript draws it upright. A value that
  is no integer multiple of 90 gives upright text with a `pdf.content` note.
- A `Link` with an appearance stream and `/C []` shows the appearance, without a border.
  Ghostscript draws nothing of it. The former `pdf.gs_reading` note is gone.
- An annotation of a type the standard does not define with the flag `Invisible` is neither
  printed nor shown, and flattening takes it out of the file. Ghostscript draws and stamps
  it. The former `pdf.gs_reading` note is gone.
- A glyph of a Type 3 font moves by the horizontal component of its width through
  `/FontMatrix`, with its sign (ISO 32000-2, Table 110), on the page, in the outlines of
  `-dNoOutputFonts`, in the `bbox` device and in `txtwrite`. Before, as in Ghostscript, it
  moved by the length of the whole vector, so where the first number of the matrix is negative
  or the second is not 0 the letters after the first now stand elsewhere. The page reports
  `pdf.by_standard` where a glyph is shown after such a move, and such a font no longer gives
  the `pdf.gs_reading` warning.
- An ICC profile with a multi-process tag (`multiProcessElementsType`) that would take more
  than 1024 steps for one colour, or 2^(channels + 3) if that is more, is not supported. A
  JPEG 2000 image whose header has more than 255 `cdef` or `cmap` rows, or more than 255
  `colr` boxes, is not drawn. No key changes these bounds.
- `image_work` also counts the rows a stencil is filled up with where its data end early,
  and the items that an array of an image has over the number the standard allows.
- Colour conversion no longer stops with `transform.matte` at an image whose soft mask has a
  `/Matte` of more than 32 numbers: the image is converted without a warning, and the wrong
  `/Matte` stays in the file. When rendered, such an image is still not drawn, and the
  `pdf.content` warning now says that the `/Matte` has more numbers than an image has components.
- `pdfwrite` with `-sColorConversionStrategy` and `-dPreserveSeparation=false` or
  `-dPreserveDeviceN=false` stops with `inks.malformed` on two kinds of broken input that it
  converted before: an NChannel space whose tint function has another number of inputs than the
  space has names, and a shading in a spot colour space with more functions than the space has
  components.
- A page that shares a long list (`/Widths`, `/W`, `/D` or `/Decode`, for example) among very
  many fonts, graphics states, images or colour spaces now counts it toward the item limit again
  at each further holder, and can be refused with `pdf.limit`. An ordinary page counts as
  before.
- The count of further cases in a repeated warning ("more such cases") no longer grows with each
  paint by the same pattern: it counts the cases, not the paints.
- While `pdfwrite` embeds the fonts that a file does not embed, what it keeps of the fonts of
  the document is bounded: 256 MiB, plus 512 bytes for each byte of the input files, at most
  2 GiB more. Beyond that the run ends with `transform.embed_limit`. For very many fonts it
  needs less memory than before.
- `pdfwrite`: an `/OutputIntents` array and a named destination with a page number that several
  places share by one reference stay shared in the output where they are changed: one new
  object, not a copy at each page or name.
- A warning about output intents that several pages share is given once, with the number of the
  first of these pages.
- `pdfwrite`: the profiles read to find the CMYK profile of an output intent to flatten
  transparency to now share 67108864 (2^26) bytes of decoded data. Before, each profile had
  that much for itself. Past it the run stops with `pdf.limit`.
- Breaking, in the library of the command-line crate: `gs::exec::Report` and
  `pdfwrite::plan::Steps` have a new private field, so code outside the crate can no longer
  build them with a struct literal, not even with `..Default::default()`, and a pattern that
  takes them apart needs `..`.
- `ifpdf info` reads documents with many images, fonts and pages that share colour spaces with less
  memory and time.
- The report of `ifpdf info` has fixed bounds for what it repeats, each with a note `info.limit`:
  64 MiB of texts (layer, font and colorant names, processing steps, the values of `/Info` and
  more) and 1,048,576 items of mixing hints. A text that does not fit is `null`, empty or missing,
  and the note counts what is left out. The ink list keeps all its names
  (`docs/guide/limits.md`).
- The elements of an `/Annots` or `/Contents` array that pages share count toward the work limit of
  `ifpdf info` for each of these pages, so the last pages of a very large document can be listed in
  `unread`.
- With `-dPDFX`, the numbers in the `pdfx.kept` warnings can be lower: an annotation of an
  `/Annots` array that several pages share counts once, and the findings in content streams
  are listed within bounds.
- Flattening and a change of the PDF version (`-dCompatibilityLevel`, `-dPDFX`) can now stop
  on a file whose pages name more than 4194304 elements of `/Annots` in total, a shared array
  counting on each page (`flatten.limit`, `version.lower`; in a version change appearance
  states count too).
- A change of the PDF version has new limits on ICC profiles and OpenType programs behind two
  or more of `FlateDecode`, `LZWDecode` and `RunLengthDecode`, on the CFF tables that replace
  OpenType programs (1 GiB), on page content that pages share and on what is written again in
  it, and, below 1.5, on the nesting of graphics states and of marked content in a stream
  (100000 each; `docs/guide/limits.md`).
- Downsampling has new limits on images behind two or more of these filters and on the number
  of different matrices images are drawn with, their place aside (`transform.limit`,
  `docs/guide/limits.md`). Inline images are not changed on a page whose `/Contents`
  shares a stream with earlier pages once 34359738368 bytes of such streams were read again
  (`transform.image_kept`).
- A page with several inherited `/Resources` entries that refer to missing objects has one
  `pdf.missing_object` warning: it names the nearest entry and counts the others. Before,
  each entry had a warning of its own.
- A join writes once a group of `/RBGroups` or an entry of `/AS` that an input after the
  first refers to several times, and a nested `/Order` array that it reaches through
  different objects. Before, it wrote them once for each reference.
- A join ends with `pdf.limit` where the `/AS` entries of an input after the first would
  copy more than 1,000,000 layers out of shared `/OCGs` arrays. Such a file was accepted
  before.
- `pdfwrite` counts more of what a conversion keeps against its memory limit of 1 GiB: a
  document with very many colour operators or very large mesh shadings may now end with
  `pdf.limit` where it was converted before. No key raises this limit.
- `-dPDFA`: when annotations are removed, pages that share one `/Annots` array kept as an
  object of its own still share it; before, each of them got an array of its own.
- `-dPDFA`: `pdfa.kept` counts fewer places in two cases. A shading pattern under a
  `/Default*` space that conversion does not fix counts once for its colour family, not
  once for each resource dictionary that names it. With `-dPDFA=1`, `FileAttachment`
  annotations written directly in the `/Annots` of a page count once each.
- `-dPDFA`: messages cut long texts taken from the file: the names of CMaps, colourants and
  resources, the `/Subtype` of an embedded file, and the name and namespace URI of an XMP
  property that has no description or is removed.
- An XMP packet whose properties hold more than 67108864 (2^26) bytes of namespace URIs is
  past a limit and is not read; `ifpdf info` notes the limit. So is a packet whose `rdf:RDF`
  elements lie inside properties, when its properties, read once for each `rdf:RDF` around
  them, come to more than 1114112 values or 67108864 bytes of names and values.
- Colour conversion and black text and vector: more than 100,000 nested `q` in an appearance
  that the page does not show, and for black text and vector also in a form that is only
  named in `/Resources`, ends the run with `pdf.limit`; such a file was converted before.
- An `Indexed` image of up to 8 bits over an `ICCBased` or `Lab` base, with
  `/Interpolate true`, the default `/Decode` and no stream `/Mask`, is now smoothed. Before,
  it was drawn without smoothing, with a `pdf.by_standard` note. Over `ICCBased` it matches
  Ghostscript within one level (measured on `tiff32nc` and `tiffsep`), except where the
  profile cannot be used and the `/Alternate` is not a Device space: there Ghostscript paints
  through a Device space, as it does without `/Interpolate`. Over `Lab` it is the picture of
  the same image without `Indexed`; Ghostscript can draw it otherwise.
- Such an image now takes longer to draw, most on `tiffsep`: about as long as the same image
  over `DeviceRGB`.
- A page rendered in several passes under a memory limit no longer keeps a copy of an image
  without a filter between the passes. The output is the same.

#### ifpdf-blend

- `Work` counts 64 more for each row that a group or a mask makes, closes or fills, and 32
  more for each pixel under `Hue`, `Saturation`, `Color` or `Luminosity`.
- `Work::pixels` counts 1 more for each level past 64 that a row begun in nested groups looks at for
  its backdrop.
- `Work::memory` and `Mask::bytes` count the rows of a group or a mask by blocks of 64 as they are
  first painted, and nothing for the height of one that nothing touches.

#### ifpdf-color

- `Converter::image_fork` has a last argument `sample`: whether the fork converts image
  samples (`true`) or colours. `ImageFork::take_marks` and `Converter::add_image_marks` carry
  the marks as `u16` instead of `u8`.
- `page_group_composes` and `page_group_dependence` compare the page `/CS` with
  `Overrides::proof` where it is given, on a CMYK device.
- Breaking: `Function::cost` is in the new units, and with it `function_ops`.
- A function of type 0 with many inputs takes less time, and one of type 3 with many bounds
  finds its part by halves; the values are the same to the bit.
- A function of type 0 whose input position is not a number gives outputs that are not numbers
  at once, without a walk over its table.
- `Converter::convert_shade` no longer clamps a value to a reversed `/Range` pair of an
  ICCBased or Lab space: the caller clamps it first, by the ranges of `ShadeSpace::clamp`.
- The colours of such a pair of profiles change by that correction wherever `Options::bpc` is off,
  the default here, in `ifpdf-render` and in the plans of `ifpdf-transform`: K 100 % of PSO
  Uncoated with version 4.3 in its header goes to ISO Coated v2 as 180, 182, 187, 218 of 255
  where it was 178, 174, 176, 208.
- `Quirks::LONG_NUMBER` now stands for a number of a type 4 function that is read whole where
  Ghostscript cuts, wraps or refuses it; its note is `pdf.by_standard`.
- `Converter::register` takes the space as `&Arc<ColorSpace>`, not `&ColorSpace`.
- New `Purse::walk`, with a default that does nothing: what a function parse tells before it goes
  through an array of the file.

#### ifpdf-conform

- The checks list as `conform.page_tree` every page tree that `Document::drop_null_kids`
  would mend, not only one with skipped `/Kids` items.

#### ifpdf-content

- `Sink::repaired` also gets the notes, where the sink's `takes_repairs` is `true`:
  `Repaired::is_note` tells them from the repairs.
- Breaking: the new fields `Inks::further` and `Inks::further_cut` break code that builds
  `Inks` or takes it apart field by field without `..`.
- A cancel flag now also stops the look-through of a page's colour spaces, so
  `ifpdf_info::info_cancellable` and a render return sooner on pages with very many spaces.
- The new variants of `Feature` break a `match` without a wildcard arm.
- Breaking: `PagePlan::taken` is now `Arc<BTreeSet<Name>>` (was `BTreeSet<Name>`), and pages
  with equal names share one set. `&plan.taken` still passes where a `&BTreeSet<Name>` is
  expected; a caller that moves the set out uses `Arc::unwrap_or_clone`.
- `plan_pages`, `taken_names`, `isolate` and the calls of `edit::annots` keep at most
  `Limits::held` bytes per call for their pages. Beyond that they return `Limit`, "edit plan
  memory limit exceeded", and the document stays as it was; `flatten_for_drawing` instead
  leaves the pages that do not fit as they were. `edit::Rewrite` keeps at most 256 MiB, the
  default of `Limits::held`, of its lists of reachable streams and ends in the same `Limit`.
- A lookup of a resource name through calling streams counts one step more for each 64 bytes
  of the name, so deeply nested forms with very long names can now end in `Limit`. Pages that
  share one content spend these steps too, on the distinct colour space names of its inline
  images: a call has 4,194,304.
- `edit::resolve` and `edit::resolve_dict` follow a chain of references to the object at its
  end (ISO 32000-2, 7.3.10). A chain that loops gives `Ok(None)`; an end that cannot be read
  is an error.
- `GState::blend` and `Caller::blend` hold a `/BM` array reduced: its first item (null where that
  is no name), then the names of the known blend modes, each once, in the order of the file. What
  the array means to a reader of its first item or of its first known mode is unchanged.
- The census runs a repeated form, glyph or pattern cell again under another inherited pattern
  written in the resources without an object of its own. With `CensusDetail::Halftone` or
  `CensusDetail::Placement` it also does so under an inherited pattern that was set in a
  content stream begun with another halftone.
- Breaking: `Options::annotations` and the argument of `compositor::signs` are an
  `AnnotationChoice` (were `bool`): `true` is `Print`, `false` is `None`.
- A box of `Sink::marked` that is not finite now means a failed gauge, whose text is not
  drawn; before, it was also the answer for a large glyph, which now has its finite box.
- An inline image inside path construction is drawn in place and the path stays, with a
  `pdf.content` note, as in Ghostscript. It was skipped, and refused the page under
  `-dPDFSTOPONERROR`.
- A Separation or DeviceN space, or an Indexed over one, written in an inline image has a
  `pdf.content` note; the drawing does not change.
- Type 3 text in text rendering mode 7 gives a `pdf.by_standard` note (ISO 32000-2, 9.3.6).
- The cancel flag is polled by the work of the interpreter, every 4,096 units, not by its
  operators: a content stream without operators stops at it too.
- Breaking: `space` of `PaintKind::Shading` is `&Arc<ColorSpace>` (was `&ColorSpace`), and that of
  `PaintKindOwned::Shading` is `Arc<ColorSpace>`.
- `sh`, and `Do` of an image or a form, inside path construction are drawn in place, the path
  and a pending `W` or `W*` kept, with a `pdf.content` note, as Ghostscript draws them. They
  were skipped. A form with a path of its own keeps it apart from that of the page, where
  Ghostscript has one path for both.
- An image XObject, `/Mask` or `/SMask` with a full key beside its abbreviation of another
  value still takes the full key, where Ghostscript takes the abbreviation, and now says so in
  a `pdf.by_standard` note.
- `Rendered::repaired` has records for more `pdf.content` notes: extra operands of a painting
  or path operator or of `BI` (`operands`); `sh`, `Do` or an inline image inside path
  construction, and an inline image inside a text object (`misplaced`); faults of an image
  dictionary (`image_dict`).
- The search for the end of a filtered inline image counts into `Limits::work` and has a fixed
  bound of 2^28 bytes for each content stream.
- `icc_header`: the second value is the cost of the decode. It is larger than the decoded
  length where the filters before the last give more than the stream's data, or where the
  decode fails.
- An edit of the annotations reads at most 16,777,216 elements of optional content arrays for
  their `/OC`; more gives `pdf.limit`.
- `Clip::Text` holds a glyph under a matrix without an inverse with zeros for the linear part
  of `matrix` and `gs.matrix`.
- `Limits::held` counts each different parse of a colour space once, to the end of the run.
- `Interpreter::set_ink_definitions` has a third bound, 2^24 steps to compare the spaces of
  inline images; past it `Inks::further_cut` is set. `ColorSpace::same_within` takes a step
  for each 64 bytes of a name too.
- `Masks::soft_interpolate` is `true` also where `/Interpolate` of the soft mask is a reference
  to `true`.
- `Paint`, `PaintOwned`, `PatternRef`, `PatternOwned` and `ColorOwned` have the new field
  `default_in_mask`, which code that builds one with a struct literal must set; `Color` and
  `Image` have a method of this name. It says that the space is a default space that replaced a
  Device space in a soft mask. `Color`, `ColorOwned` and `PatternRef` have the method
  `default_for_mask`, true also for a default space applied outside the mask that inherits it.
- `Font::width` of a Type 3 font is the horizontal component of the width through
  `/FontMatrix`, with its sign, 0 where the matrix turns by 90 degrees, no longer the length
  of the vector. `Glyph::width` follows it, and keeps the length in gs mode
  (`Interpreter::set_gs_mode`).
- `Limits::items` counts a list of more than 64 elements that several holders share at each
  holder after the first, and an array inside `/W` or `/W2` that is an object of its own so at
  any length.
- `Limits::work` counts 3 for each nested pattern start in the colours of a region asked for
  in the count of inks and in the census, repeats included.
- `Spent::held` also counts what a run now keeps to recognise a shared list or dictionary
  that it has already gone through.
- `Walked::items` counts every entry of a resource sub-dictionary that the search for
  transparency goes through, also one that leads nowhere.
- `Outcome::pdfwrite_stops` holds at most one text, the first of the run.
- A `/ToUnicode` map whose `bfrange` arrays in one section hold more than 1048576 items is
  no longer used: `load_tounicode` returns an error and `tounicode_chain` gives no map.
- `edit::Scan::names` has each distinct name once by its first place as an operand, and once as
  the space of an inline image; `edit::Scan::unknown` has the first 1,024 places.
  `edit::operators` gives every operator with its place. Both lists count in `Limits::held`: past
  it `edit::scan` ends with `pdf.limit`, and `edit::scan_buffer` ends there and sets `broken`.
- One edit call is bounded by `Limits::work` too, and more of what it keeps counts in
  `Limits::held`.
- `Limits::work` counts 32 for a form, a cell, a glyph procedure, an appearance or a soft mask group
  that the `Sink` leaves out, as for one that is entered.
- `Limits::items` now counts the long arrays of tint functions too: an array of more than 64
  elements counts whole each time after the first that tint functions go through it. An
  ordinary page counts as before.

#### ifpdf-cos

- Breaking: `Limits` has the new field `index_bytes` (default 2^31), the memory the
  cross-reference index may take on opening; one open has at most 128 MiB and 64 bytes per
  byte of the file, and above it is `pdf.limit`. A literal without `..Limits::default()`
  must name the field.
- The defaults are higher: `entries` 8388607 (was 100000), `chain_entries` 33554428 (was
  400000), `structural` 1 GiB (was 64 MiB); of the last, one open has at most 64 MiB and 16
  bytes per byte of the file.
- Opening takes about half the memory per object that it took, saving takes less too, and
  both take less time.
- In a save with more than 100000 numbers without an object, a cross-reference stream
  usually lists only object 0 and the numbers in use.
- `Store::add` and a save with object streams refuse with `pdf.limit` instead of giving a new
  object a number that a reference of the input, far above its numbers, already names.
- Breaking: a `Limits` literal without `..Limits::default()` must name the new field
  `by_length`.
- The strings, names and dictionary keys of the changed objects of a document have a limit:
  `Limits::file_bytes`, plus what the source file and its object streams can hold, plus the
  same for each document transferred from. Beyond it an edit returns `Limit`, "strings and
  names of the changed objects take N bytes, the limit is M: the file size limit and the
  size of the sources".
- The new field `SaveOptions::linearized` breaks code that builds `SaveOptions` without
  `..` or takes it apart field by field.
- The new variant `ErrorKind::Output`, with the code `output.write`, says that the `Spool`
  of a save failed or stopped it. It breaks code that matches `ErrorKind` with no wildcard
  arm.
- `filter::Work`: a decode takes at least half of the bytes its first filter read, white space
  after the end of the data included, on an error too; before only the output of the filters
  counted. Ordinary streams are charged as before, but for a few bytes more on very short ones
  and a few per cent more on ASCIIHex data with line breaks.
- `File::decode` and `Store::decode` also take 256 of `Work` for each array item and dictionary
  pair above 64 of the values they read for `/Filter`, `/DecodeParms` and `/F`. With the counter
  at 0 such a value behind a reference is `pdf.limit` before it is read.
- `Store::hold` can be called inside another hold; it no longer gives `Unsupported`.
- `quote` writes control characters, U+2028 and U+2029 as `#` and two hexadecimal digits a
  byte.
- With `SaveOptions::strip_unreachable`, later saves of one `Store` no longer go over every
  object of the source to choose what they write, for most files. They may still do so for a
  damaged source, for one where another object refers to an object of its linearization, and
  after an edit that changes or refers to such an object.
- The default of `Limits::file_bytes` is 2 GiB. It was 256 MiB.
- What the engine makes for an opened file does not follow the larger default: while
  `Limits::by_length` is true, the edits, copied names and strings, rewritten content and
  converted images and external stream files of a file have at most 256 MiB + the length of the
  file, never more than the value given. A caller that raised `file_bytes` for an opened file and
  makes more than that sets `by_length` to `false`, which lifts this bound too, beside those of
  `index_bytes` and `structural`. `Store::limits` gives the value in force. A saved file may be
  as long as the value given, and a document made with `Store::new` or `Document::new` keeps it.

#### ifpdf-downsample

- `Limits::reachable` also bounds the elements of the optional content arrays read for the
  annotations, in a count of its own (`transform.limit`).
- `Limits::reachable` also bounds the values walked from hidden annotations and forms and
  from pages that could not be read whole, and the drawings of images, each in a count of its
  own (`transform.limit`).
- `Limits::document` also counts the colour space arrays copied into the new dictionaries
  (`transform.limit`).

#### ifpdf-flatten

- `detect` reports `Reason::Blend` also for a transparency group painted under a blend mode;
  `stream` is `None` where the annotation has no appearance stream and no object number.
- The detection of transparency sees the second of two shading patterns written in the
  resources without objects of their own, where one form is painted with each in turn.
- Type 3 text in mode 7 is no paint for the detection of transparency, as in mode 3.
- `Color::output` is renamed to `Color::cmyk`, and `Color` has the new fields `target` and
  `bpc`. `flatten.target` now means that the profile of the target's space is of another
  colour space.
- Breaking: `Color` has the new field `management`; a struct literal must name it.
- `neutralize` takes the detections of the pages, as `detect_pages` gives them. Another number
  of them is `flatten.input`.
- `Limits::walk` also bounds the elements of the optional content arrays read for the
  annotations, in a count of its own (`flatten.limit`), and for all content where a version
  below 1.5 resolves it (`version.lower`).
- `Limits::walk` also bounds the elements of `/Annots` of all pages, each counted as 4, in a
  count of its own (`flatten.limit`). `transparent` answers `true` for a file over that count,
  and for a transparent page where an appearance that is not drawn cannot be judged; the step
  that writes the document gives the error.
- A stream read for the names that annotations kept on a flattened page take from it is
  refused with `flatten.limit` when its distinct names need more than `content.held` bytes.

#### ifpdf-font

- `Fonts::unicode` and `Fonts::unicode_stated` may give several characters for one CID of a
  CJK collection.
- `Fonts::program_name` returns an empty name, not `None`, for a Type 1 or CFF program
  without a readable name.
- The `programs` limit of font loading counts, for each decoding of a font program, a
  `/ToUnicode` CMap or a `CIDToGIDMap` stream, a failed one too, the data read or the output
  of all its filters, whichever is larger; before, it counted the decoded length. A page
  built so that these streams cost much work and give little can now be refused, with
  `pdf.limit` by `txtwrite` and `render.limit` by the raster devices; before, it was read.
  A font program that is stored or has one `/FlateDecode` filter counts as before. One with
  an ASCII filter counts more: about 2 times its decoded length with `/ASCIIHexDecode`, 1.25
  times with `/ASCII85Decode`, and the length of the compressed data on top of the decoded
  length with `/FlateDecode` after either. A page that decodes many such large fonts again
  and again meets the limit that much earlier
  ([Limits and protection](docs/guide/limits.md)).
- `embed::Embedded::font` is an `Option`, `None` for a direct font dictionary in
  `Prepared::report`; `Embedded` has the font's `name` and its `notdef`, `empty`,
  `empty_cids` and `acroform`, which were lists of `embed::Report`. `embed::Reason::Direct`
  is gone.
- The `programs` limit of font loading counts the file of a substitute font in full once a
  page and at most 128 KiB each further time.
- `embed::Embed` can no longer be built with a struct literal, since it has a private field;
  build it with `Embed::new`.
- `Pick::gid` of a CID that a CFF program does not have is the notdef CID of the CMap or 0,
  no longer the CID itself.
- `Limits::sizes` counts the changes of the character matrix of each font, and its default is
  2^20, up from 2^16.
- `embed::Limits::content.held` bounds also what one embedding keeps of the fonts of the
  document, with 512 bytes more for each byte of its sources, at most 2^31 more. Beyond that
  `embed::prepare` returns `embed::LIMIT`.

#### ifpdf-freetype

- A composite TrueType glyph of many components loads in a time that grows with their number,
  not with its square.

#### ifpdf-geometry

- Breaking: `Options::annotations` is an `AnnotationChoice` (was `bool`).
- `PageGeometry::edges` with `StrokeAs::Outline` is faster on most long strokes. Two strokes
  of 13,804 points at a tolerance of 0.005 pt: 3.4 s of processor time instead of 36 where the
  stroke overlaps itself, with a memory peak of 0.6 GB instead of 5.7; 14 s instead of 26
  where long curves cross, with 2.7 GB instead of 3.3. Some strokes that overlap themselves
  many times over take as little as 3% to 18% of the time they took. A stroke of some hundred to
  a thousand long lines that cross one another may take 5% to 10% longer. The vertices of an
  outline move by about 0.0001 pt at most in the shapes measured.
- Without a `Query::budget`, `Query::cancel` is heard much sooner in a stroke whose pieces
  cross more often than they have edges. The wait between two polls grows with the outline that
  results: about 0.2 s for 13,804 points of a stroke that overlaps itself, about 0.9 s for 3,000
  long lines that all cross.
- The `work` of such a stroke is another number, mostly a smaller one. So under a
  `Query::budget` the query may now finish where it gave up or, more rarely, give up where it
  finished.
- `PageGeometry::edges` finds the unchanged subpaths of a fill faster: the time of a path of
  many letters set apart grows with their number, not with its square. 5,000 letters in one
  path take 0.044 s instead of 0.25; letters piled on one spot gain nothing and may take about
  a tenth longer. The points compared are charged to the `work`, so a fill with unchanged
  subpaths, a text included, has a slightly larger one, and `Query::cancel` is polled while
  they are compared.
- A fill that crosses itself many times may take up to a third longer in a release build with
  the default codegen units: a star of 601 points takes 1.0 s instead of 0.77. With
  `codegen-units = 1` set for `ifpdf-geometry` in the workspace of your program it takes
  0.72 s.
- `Limits::points` also counts the ink names that the page keeps: in each distinct list of
  inks, 1 for each 16 bytes of a name, beside the 1 for an ink. A name under 16 bytes adds
  nothing. A page of very many tints of a very long name gives `geometry.limit` where it took
  memory without a bound.
- The names in `OcEntry::Group` and `OcEntry::Membership` are `Arc<str>`, not `String`: a
  name is held once for its group. A name used as `&str` compiles as before. A comparison
  with a literal becomes `&**name == "Off"`, and a place that needs a `String` takes
  `name.to_string()`.
- `Limits::points` counts the name of an optional content group, 1 for each 16 bytes, once
  for the group, and a dash array of eight numbers or more that a stroke uses, 1 for each
  eight, once for each array (each run of the operator `d` makes a new one).
- `Limits::flattened` counts the spans a clip cuts a line into, all but the first of each
  segment. `PageGeometry::ink`, `PageGeometry::edges` and `PageGeometry::extent` end with
  `geometry.limit` past it.
- `PageGeometry::edges`: `Answer::work` counts the numbers of a dash array of eight or more,
  1 for each eight at each use, and the sweep of a segment that a clip cuts into more than
  eight spans, past the first 65,536 units of such sweeps in a query.
- `PageGeometry::ink` also polls `cancel` every 65,536 edges of a clip area that it reads.
- `Object::bounds` of stroked text can be larger than before, never smaller, where a glyph
  outline has a point on its own and the text is rotated or skewed.
- `TreeLimits::data` also counts the object that holds the `/XObject` dictionary of a form,
  once, if it has more than 1,024 items or more than 64 KiB of names and strings. Past the
  limit the forms named there are left out, with `geometry.tree_cut`.
- `Limits::flattened`, and `Answer::work` for a segment that a clip cuts into more than eight
  spans, also count the spans made by the ends of clip edges beside a line. For a thin line
  `Answer::work` of such a segment also counts the clip edges within the rounding of its stroke.
- `edges`, strokes as outlines: a dash of length 0 with butt ends is one `Edge::Hairline`
  of two points, the line across the path, as ISO 32000-2, 8.5.3.2 paints it. It was a ring
  along the path, a quarter of the tolerance wide.
- Text under a matrix without an inverse has an empty `Object::bounds`; its object stays in
  `PageGeometry::objects`, so the numbers of the others do not change. Stroked, such text has
  no edges, as it has none on the page, and the warning `geometry.content` no longer counts it.
- `edges`, strokes as outlines: to keep the tolerance, a curve under a wide pen can be split
  further, so the outline has more points and takes more of the query's budget. A stroke of very
  many curves is split as before, and `Hit::tolerance` tells how far its cut ends may lie.

#### ifpdf-icc

- Without black point compensation (`BpcMode::None`) a Perceptual link from a version 4 profile
  with tables to a profile before version 4 is corrected by ICC.1:2022, 6.3.4.3, as the link the
  other way was: the black of the version 4 connection space goes to the black 0 of the older
  one.
- `Profile::from_bytes` answers `ErrorKind::Unsupported` for a profile with a multi-process
  tag over the bound of steps for one colour.

#### ifpdf-image

- A JPEG 2000 image is refused by `codec_memory` only when its decoded samples, or what
  the decoder holds beside them if above 512 KiB, pass that limit and all its decode holds,
  the output too, passes `codec_memory` and `image_bytes` together: an A3 CMYK sheet at
  600 ppi, refused before, passes the default limits. The decoder's memory and
  `Layout::codec_memory` can so be larger than `Limits::codec_memory`.
- A JPEG 2000 header may take 256 KiB under a smaller `codec_memory`; a header over the
  limit is refused by the name `codec_memory`, not `image_bytes`.
- The `/Decode` of a JPEG 2000 image that has `/ColorSpace` is applied; before, it had no
  effect.
- Without `/ColorSpace`, the `colr` boxes of a JPX file are tried by precedence and
  approximation, and a box the engine cannot draw gives way to the next one. An image
  whose boxes are only an unknown EnumCS or bytes that are no ICC profile, and a JP2 file
  or a bare codestream without a `colr` box, are now read as DeviceGray, DeviceRGB or
  DeviceCMYK by their 1, 3 or 4 colour channels; before, they were left out. EnumCS 20, 24
  and a CIELab box not drawn still leave the image out when no other box can be drawn.
  Ghostscript takes the first box and draws nothing where there is no `colr` box.
- The `Work` given by the caller is charged with the output of every filter before an image
  codec (of `/JBIG2Globals` too) and at least half of the chain's input, also where the
  chain fails.
- JPEG data with a fault met after the last row give their samples, with a note in
  `Notes::drawn` whose `was` is set, as for data that end early; they were an error.
- `hayro-jbig2` 0.5.0. A JBIG2 image without violations decodes once, not twice, and its image
  work is counted once. Data with violations decode again without the strict checks, then without
  their symbols ("JBIG2: broken symbol data: the text left out", `pdf.gs_repair`).
- `Opened::set_room` bounds a JBIG2 decode with symbols too: a step of their budget past the room
  is refused by the memory limit. `Opened::working` returns that budget.
- Broken JBIG2 streams are drawn as Ghostscript draws them, with `pdf.gs_repair`: a second page
  information segment, a segment of an unknown kind, a page of unknown height without stripes or
  with end rows that do not grow. They were left out as `unmodelled`.
- The notes on JBIG2 table segments and refinement regions are given only where Ghostscript does
  not draw them.
- An inline image with both `/D` and `/Decode`, or `/DP` and `/DecodeParms`, takes the
  abbreviation, as Ghostscript does and as the engine did for the other keys. An image XObject
  keeps the full name.
- `default_decode` returns `DefaultDecode` instead of the pairs. For an ICCBased space with
  a `/Range` other than [0 1] and no Lab profile its pairs are [0 1] until
  `DefaultDecode::answer`, and those of an image from `open` or `open_deferred` until
  `Opened::answer_numbers`; before, they were the `/Range`.
- `Notes::warnings` holds every warning of the JPEG 2000 decoder, not the first alone, and
  one on declared tiles without data.
- The image event of a JPEG 2000 `/SMask` has no `bits`, whatever its `/BitsPerComponent`
  says.
- Breaking: the notes of `smask::Soft::Image` are pairs of a diagnostic code and a text, no
  longer texts alone.

#### ifpdf-info

- `InkData::definitions` lists every distinct definition set by the spaces of the pages (soft
  mask groups apart), not only the one that first registered the ink on a page, and
  `InkDefData::pages` names all the pages that set it, so the pages of two definitions of one
  ink may overlap. The fields and the data schema number are unchanged. `inks_with` lists
  the same, and may return the notes `info.limit` of the new bounds (`docs/guide/codes.md`).
- Breaking: `Data` has the new field `alternate_configs`; a struct literal must name it.
- `ifpdf-info` depends on `ifpdf-image`.
- Breaking: `Data` has the new field `page_output_intents`, which a struct literal has to
  give.
- The report reads the pages as the render draws them: the inks, colour spaces, fonts and
  halftones of an annotation without an appearance that the engine draws itself are listed.
  The feature `annotation_synth` is left for what the engine does not draw. `inks_with` reads
  only the appearances written in the file.
- `screening` gives a shading pattern the halftone of its own `/ExtGState`, else the one at the
  start of the stream the pattern is set in (ISO 32000-2, 8.7.4.1, Table 75). Before, it was
  the one in effect at the paint. A `/HT` of the pattern that is no halftone is left out with an
  `info.value` note, and an operator that fills under one halftone and strokes under another
  counts once under each.
- Breaking: `Data` has the new field `ink_values`, which a struct literal has to give.
- Breaking: `Request` has a lifetime, that of `output_profile`: a type that stores one writes
  `Request<'a>` or `Request<'static>`.
- The report may hold more than 101 notes: past the first 100 it keeps the first note of
  each further code and up to 100 notes `info.content_lost`.
- `painted`, `layer_inks` and `screening` follow the groups and blend modes; the rules are in
  `docs/guide/embedding.md`, "Process inks in the ink list". A page can gain the four process inks,
  also where a plate stays empty. It can lose a spot ink of a DeviceN that also names a process ink,
  where a group converts it (`ink_values.above` still names it), and Cyan, Magenta and Yellow under
  overprint mode 1 in a group that is not isolated.
- The colour spaces that the ink lists keep in memory for a page hold at most 1048576 names
  together. A page that goes far past that lacks inks of further DeviceN spaces, and of
  Separations with a name of 64 bytes or more, with an `info.limit` note. Spaces written in the
  dictionaries of inline images do not count.
- The Separation spaces that a page sets are compared by content by at most 1048576 steps. Past them
  one that would have to be compared is not taken for the source of a definition, with an
  `info.limit` note.
- In `Data::ink_values`, `set` can gain process inks, and `zero` can lose Cyan, Magenta and Yellow
  in a group that is not isolated.
- A form, glyph or pattern cell painted again can run again in every call, not only with
  `Request::ink_values`. The `matrix` of a form inside one can differ in its last digits, and a page
  near a bound of a run or of `Request::forms` reaches it sooner.
- The report of a document with many images, fonts and pages that share colour spaces takes less
  memory and time.
- The report has the bounds named under `ifpdf`, and two more: `Request::layer_inks` and
  `Request::screening` go through at most 67,108,864 names each, and the note gives the page from
  which the list is not complete. In `layer_inks` an ink with a long name takes more of the
  1,048,576 items (`docs/guide/embedding.md`). The bounds are fixed, and the data schema number is
  unchanged.
- `Limits::ceiling.items` counts the elements of an `/Annots` or `/Contents` array that is an object
  of its own for each page that refers to it.
- `InkData::definitions`: a definition whose function is written directly in the colour space and
  nested deeper than 12 levels is listed once with all its pages, not once for each page.

#### ifpdf-inks

- Its budget of decompressed bytes, one per document, takes more than before for an image
  with two or more filters before its codec or in `/JBIG2Globals`, a filter chain that
  failed, or data of which the first filter gives less than half. An image is refused newly
  where the whole count then passes the budget.
- Breaking: `Container::names` is `Vec<Name>`, the names as written, those by reference
  included, and `Role::Components { names }` is `BTreeSet<Name>` and holds inks. Use
  `Walk::name_of` where an element was read with `as_name`. `Space` has the new field
  `components`, and `Walk` can no longer be built by a struct literal.
- The ink of a colorant name ends at its first byte 0 (`#00`), in the walk, the plan and the
  conversion, and in the names of a ticket. `/Cyan#00X` is thus the process ink Cyan, not a
  spot ink. A name cut to `All` stays a spot ink `All`, selected by `*` or a ticket name
  `All#00…`; a name cut to `None` is no ink.
- A spot ink that only an inline image with its colour space written in it paints is now a
  target of the conversion: it is converted, or the call stops with
  `inks.convert_unsupported`. Before, it stayed in the document without a message.
- A Separation or DeviceN array longer than its kind allows is read by its first elements,
  as it is painted, with an `inks.malformed` warning. Before, it was left out.
- A colorant name of 128 bytes or more counts toward the fixed work bounds of the walk, the
  plan and the conversion by its length, so names kilobytes long repeated many thousands of
  times can now end the call with `pdf.limit`.
- What `white` answers holds with black point compensation (`ifpdf_color::Options::bpc`)
  on as well as off: a process plate that is zero stays zero. Before, the hook was for the
  default colour options alone; the other colour options must still be the default.
- Replacing a spot ink whose alternate is Lab, CalRGB, CalGray, ICCBased RGB or gray,
  DeviceRGB or DeviceGray now writes DeviceCMYK; before, the objects stayed in that space
  with `inks.convert_not_cmyk`. Colours are converted as the engine renders them, with the
  rendering intent, black point setting and `/Default` space in effect where the ink is
  painted. This holds under `Destination::Render` without a map of alternates. The cases
  that still stay are listed in `docs/guide/codes.md`.
- Under overprint, an object converted this way leaves the backdrop in the process inks of
  which its colour has none; a component under 1/255 is written as 0.
- A shading converted this way is sampled, with `inks.convert_sampled`.
- For a file that claims PDF/X, `Destination::Render` goes by the profile of its output
  intent, not by the built-in one, also to tell which ICCBased CMYK alternate is written as
  DeviceCMYK. Where that condition cannot be used, the inks given in Lab, RGB or gray stay.
- Under `Destination::Render`, an entry of an NChannel's `/Colorants` beside other
  components now joins the CMYK mix when its alternate is Lab, RGB or gray, a CMYK profile
  other than the output one, or the output profile with a clamping `/Range`; before, the
  whole space was converted with `inks.convert_nchannel`.

#### ifpdf-jpeg

- Breaking: `Decoded` has the new field `fault`, the decoder's text of a fault met after the
  last row. Code that builds the struct or takes it apart field by field must name it.
- `decode`, `decode_threaded` and `decode_threaded_in` give `Ok` with `fault` set for such
  data, where they gave an error; the rows after a marker that breaks into the scan are
  filled. A caller that must refuse damaged data checks `fault`.

#### ifpdf-jpx

- `Boxes::colr` of a JPX file is in the order of precedence and approximation, not of the
  file; `Boxes::colr_first` gives the place of the file's first box.
- The new fields `Boxes::colr_first` and `Header::tile`, `tiled`, `coded`, `memory` and
  `part2` break code that builds these structures or takes them apart field by field
  without `..`.
- `working_memory` is what `decode_view` holds: without the second copy of the planes that
  `decode` makes, with the coded stream, the planes of one tile and the tables of the
  header.
- Breaking: `Header` has private fields. Code can no longer build it by a literal or take it
  apart without `..`.
- `read_header` refuses a header whose `header_memory` is above `max_memory` before the
  decoder makes its tables.
- `working_memory` counts the code blocks and precincts of a tile: it is larger than before
  where they are small.
- `warnings` of a decode begins with one on declared tiles without data where there are
  such, and so can hold 17 texts.

#### ifpdf-model

- The counts that repeat one object (pages, nodes and `/Kids` references of the page tree)
  no longer follow an `entries` raised above 100000;
  they follow the number of objects of the file (`docs/guide/limits.md`).
- `Pending::opacity` now marks only `/CA` and `/ca` of PDF 2.0; `/BM` is `Pending::blend`.
  A literal of `Pending` without `..Default::default()` must name the new field.
- `ANNOT_OWN_STOP` has 13 texts (was 12).
- In one `edit_pages`, pages that `PageEdit::add_resource` or `add_resources` give equal
  resource category dictionaries share one object; the output for a single page is
  unchanged. A dictionary that its last page has left stays in the file unreferenced: to add
  several resources to a page, use `add_resources`.
- Breaking: `Step::Key` holds a `Key` in place of `Arc<[u8]>`.
- Breaking: `transfer_steps::PageWidget::dict` is now `Arc<Dict>` (was `Dict`), one for all
  places of the widget in a call.
- One call of `Transfer::pages` may repeat pages, annotations and long values that pages
  inherit up to four times `Limits::edit_items()` items (16777216 with the default limits).
  Beyond that it returns `Limit`, "transfer: pages and annotations that repeat in the call
  take N items, the limit is M".
- `Transfer::pages` no longer refuses a source for the number of its annotations and field
  nodes counted with repeats ("annotations and field nodes of the source exceed the
  limit").
- Breaking, also in `ifpdf-cos`: `ExternalFiles::Permitted` holds `permits: Vec<Permit>`, and
  its `folder` only locates a relative name. To read the folder of the input as before, add
  `Permit::below(folder)`.
- `ANNOT_OWN_LOOP_DRAWN` holds 5 texts, was 4.
- `Document::open` and `Document::open_with` read the files above. A document can now have 0
  pages.
- `Document::drop_null_kids` mends the whole page tree, not only skipped `/Kids` items:
  `/Count`, `/Kids`, `/Type`, and pages and nodes that are streams. A stream, or an object of
  another `/Type` such as a form or the catalog, that `/Kids` lists as a page or node stays as
  it is, and the page or node gets a new object. Only a dictionary whose `/Parent` is a node
  of the tree that keeps its number is mended in place.
- New: `Document::mends_page_tree` names the first place `drop_null_kids` would mend, or
  `None`. Until `drop_null_kids`, an edit of a page or node that is a stream refuses with
  `pdf.unsupported`.
- New: `Document::info_id`, `Batch::info` and `Batch::put_info`. With `Document::info` they
  give the document information also behind a chain of references or directly in the
  trailer.
- The texts "null /Kids items" are now "skipped /Kids items".
- `Document::all_or_nothing` can be called inside another one; it no longer gives
  `Unsupported`.
- The omission reason `truncated` also means a content stream whose compressed data ends before
  its last block.
- A document that takes pages from others may make more for each source: the length of its file,
  its decoded cross-reference and object streams and the text of its changes, up to the value of
  `file_bytes` given.
- An optional content membership dictionary follows its `/P` from the states that `/AS` sets
  (ISO 32000-2, 8.11.2.2, 8.11.4.4), where its `/OCGs` is one group and where it is an array.
  Content under `/P /AllOff` over one layer now shows exactly when `/AS` hides that layer.
  Ghostscript draws these otherwise, so the result has `pdf.by_standard`. A null `/P` counts as
  `AnyOn` there too: over one layer that `/AS` hides, the content is now hidden.
- Under `/BaseState /OFF` a layer in both `/ON` and `/OFF` is on (8.11.4.5 b). It was off, as in
  Ghostscript, so the result now has `pdf.by_standard`. In an alternate configuration the same
  holds for its state in print. Pages transferred into another document carry such a layer as on;
  it arrived in `/OFF` before.
- In an alternate configuration the categories `/View` and `/Export` of an `/AS` entry are read
  beside `/Print`: a layer is on in print when every state it has for the named categories is on.
  An `/Intent` other than `/View` no longer has a note.
- Labels in the layer tree, and `/Name` and `/Intent` names in an alternate configuration, count
  towards `Limits::items`, one item for every 16 bytes or part of them, and no longer towards
  `Limits::file_bytes`. A tree whose labels repeat one long text is refused before it takes much
  memory; the layers themselves and the drawing stay.
- `OwnField::text` takes one more argument, `cells`, the number of cells of a comb field.
- `Annotation::printed` and `Annotation::shown` are false for an annotation that `Invisible`
  hides. `RichMedia` and `Projection` count as types of the standard.
- A page with several inherited `/Resources` entries that refer to missing objects has one
  `pdf.missing_object` warning, as for `/MediaBox`, `/CropBox` and `/Rotate`.
- `Transfer` writes a shared group of `/RBGroups`, entry of `/AS` or nested `/Order` array
  once, and refuses with `pdf.limit` past `Limits::items` layers copied for `/AS` entries
  out of shared `/OCGs` arrays.

#### ifpdf-pdfa

- A file opened with a repair of its syntax does not conform: each kind of repair is a
  finding of rule `5.1-1` (part 1: `5.1-2`). A wrong checksum of a stream decoded after the
  open is not one of them.
- `check_bytes` opens a malformed file again with repairs and returns a report with the
  verdict `Fails`, where it returned `Err(pdf.malformed)`.
- An embedded file is opened under the limits that the outer file is opened with.
- The place of a value written directly in an object names the whole way from the object,
  for example `Resources/Pattern/P/ExtGState`: names as a PDF file writes them (`#xx`), an
  array index as `[n]`. A way of more than 1,024 bytes is cut after a whole step and ends
  with `[...]`; the conversion refuses to repair a value at the end of such a way.
- Each state of an appearance (`/AP /N`) costs a step of the check before it is read. A
  check that runs out reports `annotations: over the step cap` and does not say that the
  file conforms.
- `convert` no longer refuses a file that claims PDF/X. It judges each such claim on the
  converted document: those that stay are in the new field `Converted::pdfx`, the others
  are dropped with a `conform.dropped` warning. `write` and `write_with` check the output
  against the claims that stay too.
- Breaking: `Converted` has the new public field `pdfx`. `Converted::unchanged` is also
  `false` when a PDF/X claim of a conforming input is dropped or gets new dates.
- `convert` still refuses a PDF 2.0 document with `pdfa.version`; lower it first with
  `ifpdf_version::lower`.
- In PDF/A-2 and PDF/A-3 the check reads a `/BM` array as a reader does, by the first mode it
  recognises, when it looks for transparency: `[/Foo /Normal]` is none.
- The check names the place of a finding in an annotation written directly in `/Annots`,
  for example `Annots[2]/AP`, or `[2]/AP` where the array is an object of its own.
- The check also judges `/N` of an `/AP` dictionary that holds other keys, so such an
  annotation can get one finding more.
- `convert` gives a file with such a page tree no claim before `Document::drop_null_kids`: a
  kept item under `Policy::Keep`, a refusal otherwise.
- `write` and `write_with` write a linearized file when `Document::save_options` has
  `linearized`. A failed output is returned as `output.write`, not as `conform.writer`.
- PDF/A-1 conversion passes on the warnings of the flattening in `Converted::warnings`. A page
  that becomes an image only for its page group keeps its annotations, also with
  `Annotations::Render`.
- `convert` embeds the fonts of content that is not shown when `target.fonts` is given.
- `convert` takes out references that loop before it checks the input: `Converted::before`
  reports the document without them, and a document refused on the plan has lost them. They
  are the step `loops` of `Converted::fixed`.
- `check` reports a CID that the CFF program of a `/CIDFontType0` font lacks, where the CMap
  gives no notdef CID that the program has, also for a CFF with glyph names and for a CFF in
  an OpenType file: rules `6.2.11.4.1-2` and `6.2.11.8-1` of PDF/A-2 and PDF/A-3, rule
  `6.3.5-1` of PDF/A-1. A file that conformed before can fail by them. Before, only a bare
  CID-keyed CFF was judged so.
- The check judges the transparency of every appearance stream of a printed annotation
  (6.2.10-2): also of the states that are not shown, and of an annotation that a layer
  hides.
- In PDF/A-1 every `/BM` array is a violation (6.4-4), also an empty one and `[/Normal]`,
  and `convert` writes the mode a reader takes from it.
- A key whose value is null, or a reference to nothing, counts as absent in the rules on the
  presence of a key. At a key that PDF/A forbids, `convert` still takes such a reference
  out; a direct null stays.
- `convert` under `Keep` gives a `pdfa.kept` note for every rule that keeps the claim away,
  also one that could not be checked.
- `convert` for parts 2 and 3 writes a document of a version 1.n with n above 7 as PDF 1.7
  and reports it as a fix of the kind `version`.

#### ifpdf-pdfx

- `convert` makes the same repairs, with the new step kinds `halftones`, `layers` and
  `colorants` in `Converted::fixed`; the halftones are also judged after
  `PdfxTarget::output_intent` sets a new intent. `class` returns `Fix` for
  `pdfx.gs.halftone`, and under `Mode::X4` for `pdfx.oc.name`, `pdfx.oc.order` and
  `pdfx.color.devicen_colorants`, where it returned `Cannot`.
- `convert` drops the `pdfaid` identification it finds, in every mode and policy, with a
  `pdfx.no_claim` warning.
- `convert` gives a file with such a page tree no claim before `Document::drop_null_kids`: a
  kept item under `Policy::Keep`, a refusal otherwise.
- `write` writes a linearized file when `Document::save_options` has `linearized`. A failed
  output is returned as `output.write`, not as `conform.writer`.
- `check` judges more files as not conforming: a text that is not a date in `xmp:CreateDate`,
  `xmp:ModifyDate` or `xmp:MetadataDate` (`pdfx.meta.required`); a property, a field or a
  qualifier given twice in XMP (`pdfx.meta.wellformed`); in PDF/X-1:2001 and PDF/X-1a:2001 a
  DCT or CCITT filter given through a reference (`pdfx.filter.image_only`).
- `SET.claims` and `unknown_claims` read every `GTS_PDFXVersion` of the XMP packet, not only the
  first: a file with two versions has two claims and the note `pdfx.id.multiple`, and a known
  version beside an unknown one is a claim.
- `convert` for `X4` treats another version in the packet beside PDF/X-4 as a claim in conflict:
  `Remove` and `Keep` drop it, from `/Info` too, and `Fail` refuses. The packet it writes gives
  each property once; a property with two different values that no step sets keeps the file from
  the claim.
- `Converted::kept` has no items of a part whose check after the conversion is clean.
- `check` reports `pdfx.font.notdef` (ISO 15930-7, 6.5.2) for a CID that the CFF program of a
  `/CIDFontType0` font lacks, where the CMap gives no notdef CID that the program has. A file
  that conformed before can fail by it.
- `convert` judges the document as `write` writes it: where an object that nothing reaches breaks a
  rule, such objects are removed and the part is checked again. A file with a PDF/X-3:2003 claim
  whose transparent pages were flattened keeps the claim, and policies 1 and 2 convert it instead of
  refusing. `check` still judges a given file with all its objects.
- The PDF/X check lists at most 1024 different values of one rule for one content stream and
  about 16384 findings of all operator rules for one document, and says where it leaves the
  rest out. Every rule still lists its first finding, so no verdict hangs on these bounds.
- An annotation in an `/Annots` array that several pages share has one finding, not one for
  each page, and a second one only where a later page makes its warning an error.
- Past `ceiling.items`, the comparisons of annotations with page boxes, of `/Order` with the
  layers and of `/PrintingOrder` arrays leave the rule `unchecked`. The nested places of all
  objects are held to a quarter of it, and an object past that is not read (`over the walk
  cap`).
- Long texts are cut: the `/Name` of a layer configuration and `/PCM` of a trap network in a
  finding, the filter name in the reason why an LZW stream stays, and key paths past 16 MiB in
  all. The conversion leaves the halftones whose key
  paths pass 16 MiB and says so.
- Two places whose names differ only in bytes that are not UTF-8, or in a `/` inside a name,
  have a finding each.
- A refusal to edit the XMP packet begins `XMP packet: ` in place of the name of the
  property.

#### ifpdf-plates

- A TIFF whose largest possible size is over 2³² − 1 bytes, and whose real size is not, is
  classic TIFF, no longer BigTIFF.
- `composite_row8` is faster; its output is the same.
- `PageWriter` writes a 16-bit TIFF composite from plates with spot inks; it used to refuse them.

#### ifpdf-preview

- The new `noted` field breaks code that builds these results or takes them apart field by field
  without `..`.
- Breaking: `EncodeError` is now a `#[non_exhaustive]` struct with the fields `text` and
  `cap`, no longer a tuple struct. `e.0` becomes `e.text`, `EncodeError(s)` becomes
  `EncodeError::new(s)`, and the pattern `EncodeError(s)` becomes
  `EncodeError { text, .. }`. `cap` is the ceiling in bytes that a file exceeded, `None`
  for any other failure. `Display` prints the same text.
- `FileOptions::page_box`, the CropBox by default: the corners of an inverted box are put in order,
  as in `ifpdf-render`. So the preview of a page with such a CropBox may have another size than
  before with no option set; the result then has a `pdf.by_standard` warning.
- Breaking: `FileOptions::annotations` is an `AnnotationChoice` (was `bool`).
- A page image at the size of its raster (`k` = 1) without alpha is made faster, with the
  same bytes.
- `Image::downscale` of an image with alpha weights the colour of a block by alpha and
  writes 255 as the colour where the new alpha is 0; an alpha exactly between two values
  takes the lower one.
- `PreviewPlates` has a new public field, `beside`: code that builds the struct, or takes it
  apart without `..`, must name it. `preview_plates_max_k` leaves it empty and gives the same
  plates, k and warnings as before.
- Breaking: `PreviewOptions` has the new field `keep_faint`; a struct literal without
  `..PreviewOptions::default()` must name it.
- `Show` has the new variant `Channel`: a `match` on `Show` without a wildcard arm has to
  name it.
- `ScreenLink::compose`: for two process planes of one name the message now says that the
  channel is taken; the code is still `render.options`.
- `PreviewOptions` has a new field `target`, hidden from the documentation: the output profile of
  the picture, apart from the source of DeviceRGB. `None` is the former behaviour. Code that names
  every field of `PreviewOptions` has to add it.
- `ScreenLink::with_profile` also refuses a profile with an empty entry in its tag table.

#### ifpdf-raster

- `Filter::work` counts 1/128 for each multiplication of the `/Interpolate` filter along the
  rows of the image, 1/8 for each one down the columns and 1/4 for each weight of both axes;
  before, it counted 1 for each multiplication. `Filter::new` refuses a filter whose weights
  alone are over `Limits::work`, before it makes them. A skewed image row counts a sixteenth
  of what it examines and does not paint, a quarter of all it examines under the greatest
  tint.
- `image::Placement::interpolation` gives `None` for an image with a side or the origin past
  8.4 million pixels.
- `Stroke::grid` acts at `Stroke::output_pixel` 1 as well: a stroke of a pixel and wider that
  adjusts has its horizontal and vertical lines on whole pixels, without a `grid` too.
- `Work::records`, and with it `Limits::work`, also counts what a cut by a clip other than a
  rectangle writes, a clip path that lies beside the clip around it and the further rounds of
  a search for a pixel. `Limits::records` does not hold these prices.
- `stroke_marks` takes one more argument, `left`, before `spent`. `None` gives the pieces the
  renderer draws, as before; `Some` gives those of an outline that keeps the tolerance.
- New `stroke_depths`: whether `stroke_marks` may split the curves of a stroke further to keep that
  tolerance; not where they are too many, and then they are split as the renderer splits them. New
  `StrokeWork::depths`: the points it made to look for that.
- New `stroke::stroke_marks_charged`: `stroke_marks` that tells the chords of a dashed stroke's
  curves before it goes over them.

#### ifpdf-render

- The new field `Rendered::noted` breaks code that builds `Rendered` or takes it apart field by
  field without `..`.
- An 8-bit JPEG 2000 image of `colr` EnumCS 17 without `/ColorSpace` is gray of the sRGB
  curve, also in a luminosity soft mask, and takes `/Interpolate`; its row colours now go
  to the workers as those of other gray images. Before, it was drawn by values taken from
  Ghostscript output under the default profiles. Ghostscript differs by up to 19 levels on
  `png16m`.
- A window of a function-based (type 1) shading costs by the window, not by the page: the
  shading was walked over the whole page, which took minutes for a window of 128 px at
  4608 ppi and now takes milliseconds. `Spent::pixels`, `Spent::shade_pieces` and
  `function_ops` of `Spent::color` are below the page's for such a window, so a window may
  render where the whole page goes over one of these limits.
- A pixel of a type 1 shading whose function or tint transform fails stays unpainted and the
  drawing goes on, with a `pdf.gs_repair` note (for a tint transform, one for each kind of
  failure); before, the shading stopped at the first such pixel. In a shading pattern the `/Background` stays under such a pixel where the
  function fails (ISO 32000-2, Table 77); Ghostscript leaves it unpainted. At a failing tint
  function Ghostscript stops with an error. A tint transform that also fails with every tint
  0 leaves the shading out whole, as before.
- An `/Indexed` index of a mesh vertex, or of the `/Background` of a shading, is rounded to
  the nearest integer and adjusted into the range 0 to `hival` (ISO 32000-2, 8.6.6.3), with
  a `pdf.by_standard` note; before, a fraction was cut off and a vertex index outside the
  range stopped the shading with `pdf.gs_repair`. Ghostscript cuts the fraction off; outside
  the range it stops types 5 to 7 and leaves out triangles of type 4.
- The text of the `pdf.content` warning for a mesh over an `/Indexed` space with an ICCBased
  base whose `/Range` does not match the profile now says that the base may be
  `/DefaultRGB`, as the warning for a fill does.
- `passes` now answers how many passes interpret the page: 1 when a plan of
  `Options::pass_bytes` serves the later passes from the first one. With `pass_bytes` 0 the
  number is as before.
- `Options::page_box`: the corners of an inverted box are put in order (ISO 32000-2 7.9.5).
  Where such a box reaches beyond the MediaBox along an axis whose corners are inverted, the page
  has another size than in Ghostscript, and the call warns with `pdf.by_standard`.
- A kept document (`Options::kept`) serves one census of a page both to `ppi` = n and to
  `resolution` `[n, n]`.
- Breaking: `Options::annotations` and the argument of `Composes::new` and of
  `compositor_enabled` are an `AnnotationChoice` (were `bool`).
- The records of an `ImageRecords` hook have a new format: each is asked for under a new key and
  offered again.
- A JBIG2 image with a colour palette segment or a colour region is left out with `pdf.content`
  naming ISO 32000-2, 7.4.7, which does not allow it, no longer as `unmodelled`.
- With a JPEG image that decodes in bands (sequential, with restart markers, one scan and no
  vertical subsampling), a page record or the stored rows of the image serve fewer thread counts
  in some cases, so that `Spent` and the refusals stay those of a fresh render: a damaged image
  decoded on one thread only, a `Limits::codec_memory` below the thread count times one decoder's
  working set, and, for a page record, a `Limits::image_work` that leaves less than one more
  decode. `docs/guide/embedding.md` ("Repeated renders") gives the rules.
- An upright image of one component and at most 8 bits a sample, such as a black-and-white
  or gray scan, an `Indexed` image or an image mask, is drawn faster, often several times,
  in whole pages and in windows. The pixels and omissions are the same.
- Such an image turned by 90 or 270 degrees is faster too on `pnggray`, `png16m` and other
  gray or RGB output, and on a page with transparency. On `tiffsep` and other plate output
  it is drawn as before unless the page needs compositing, as a page with transparency
  does. A turned image mask is drawn as before.
- Images of 16 bits or of several components, images turned by other angles, images
  smoothed by `/Interpolate`, images with a `/Mask` image and image masks filled with a
  tiling pattern gain little or nothing.
- An image that is drawn faster converts each sample value at most once in a draw, so the
  counts of `Spent::color` can be lower than before, and a page that ran over the
  `function_ops` limit of `ifpdf_render::ColorLimits` on such an image may now be drawn.
- For the same reason the number at the end of three `pdf.by_standard` warnings can be lower
  than before, and so can `Spent::color_gs_differs`: the colour events whose mode
  `/UseBlackPtComp` changed, those at Perceptual or Saturation, and those in a group with a
  CIE-based blending space. No warning appears or disappears.
- Type 3 text in text rendering mode 7 is not drawn (ISO 32000-2, 9.3.6), where Ghostscript
  draws it.
- A tiling pattern on a turned or skewed lattice has no seams between its tiles, and a shading
  in its cell lies the same in every tile. TilingType 2 is laid as in Ghostscript. Types 1 and 3
  stand a constant, whole number of pixels apart, except at steps of about a pixel, as
  ISO 32000-2, 8.7.3.1, Table 74 asks, where Ghostscript keeps the exact step and can leave gaps;
  the page reports `pdf.by_standard`. The text of that message has changed, also for patterns
  that are not turned.
  `Options::gs_mode` lays them as Ghostscript does. With TilingType 2 an image that fills such a
  cell can leave single pixels unpainted between the tiles.
- The rollback `tiling_tt1_spacing` covers turned and skewed lattices too.
- A fill with a turned or skewed tiling pattern, and one under transparency, can now draw its
  cell once and repeat it, counting as one tile in `Limits::tiles`: a fine hatch that was slow,
  or refused as `tiles`, is drawn. A cell with an image or a shading is still drawn tile by tile,
  and under transparency so is one with a form, a nested pattern, a soft mask, a Type 3 font, or a
  blend mode as its only transparency. `tiling_raster_off` draws every tile. The
  `pdf.by_standard` message on strokes counts those of a repeated cell once a fill, no longer
  once a tile.
- The repeated cell of a tiling pattern is kept once for all threads: `Spent::memory` no longer
  grows with their number on its account, and the pattern no longer ties a kept page record to
  one thread count.
- With `Options::output_pixel` = k above 1 the raster is k times the finished picture, and
  no longer always the size of the page at k times the resolution (40.5 pt at 288 ppi with
  k = 4: 164 columns, not 162). Take its size from `geometry` with the same options. The
  blocks a caller averages start at column 0 and row 0.
- A mesh shading over a function takes less CPU time, about a fifth less on the measured
  one, over a PostScript calculator. The output is the same.
- A page drawn with compositing (transparency, for example) with images turned by an angle
  other than 90, 180 or 270 degrees takes less processor time and less memory to render, on
  any number of threads, and `Options::kept` holds less for it. This does not apply to image
  masks or to images with a `/Mask` image.
- Where the decoded rows of large turned images on such a page are already in memory
  (`Options::kept`), a render also uses more of the threads it is given, in whole pages and in
  windows: one heavy page was ready 25 to 45 % sooner on 15 threads. This applies to images in a
  gray, RGB, CMYK or ICC-based space or an `Indexed` space over one, not to images in Separation,
  DeviceN or Lab or to `Indexed` images with a short table. The output, the warnings and the
  omissions are the same.
- The `pdf.by_standard` records of `GS_MODE_RECORDS` for images: the new kind
  `image_centres` is for an image or a stencil mask away from soft masks and tiling pattern
  cells; `image_cell_fit` now covers every image and stencil mask in a cell, and its text is
  new.
- A mesh shading of types 4 and 5 takes at each pixel the colour of ISO 32000-2 (8.7.4.5.5,
  8.7.4.5.6): the vertex colours or `t` interpolated to the centre of the pixel, then the
  function, whatever `/SM`. Before, each triangle was divided into parts of almost one
  colour, as Ghostscript divides it; the colours now differ from Ghostscript's, mostly
  within the smoothness, at single pixels by more (measured: up to 49 of 255 levels on pages
  with small icons, up to 112 along the edges of the elements). Types 1, 2 and 3 are drawn
  as before.
- A pixel of such a mesh whose function or tint transform fails stays unpainted and the
  drawing goes on, with a `pdf.gs_repair` note; before, the mesh stopped at the first vertex
  that failed.
- A vertex `t` outside the domain of the function is interpolated as it is, and the function
  clips each interpolated value (ISO 32000-2, 7.10.1), with a `pdf.by_standard` note. Before,
  `t` was clipped at the vertex, as Ghostscript clips it.
- An edge flag of a type 4 mesh above 3 is read by its two lowest bits (ISO 32000-2,
  Table 81), with a `pdf.by_standard` note. Before, the mesh ended there, as it does in
  Ghostscript.
- `function_ops` counts a call for each painted pixel of each triangle of such a mesh. A very
  large sheet with a costly function, which was drawn before, can now end in `render.limit`:
  an A0 sheet at 600 ppi has 558 million pixels, so the default of 2^39 leaves 985 units a
  pixel for one layer, of which a call takes 16.
- A mesh of types 4 and 5 counts 8 MiB more against `limits.memory`.
- A window of such a mesh costs by the window, not by the page: `function_ops` and
  `Spent::shade_pieces` are below the page's, and a failure of the function or tint transform
  outside the window gives it no note.
- The `threads` of a render also compute the pixels of a large mesh of types 4 and 5, those of
  a Separation or DeviceN space with a tint transform too, with the same output at any number
  of them.
- The time of such a mesh now goes by its pixels, not by the parts it was divided into. Many
  small elements are drawn faster: 1.5 million triangles on a page of 168 x 130 mm at 2304
  ppi took 19.3 s and take 6.4 s in `png16m`, 11.2 s and 5.2 s in `tiffsep`. A few triangles
  over the whole page take longer: at 2304 ppi 0.9 s became 1.7 s in `tiffsep`, and with a
  function 1.8 s became 4.4 s in `png16m`; at 600 ppi the difference is under 0.1 s.
- A mesh shading of patches (types 6 and 7) takes at each pixel the colour of ISO 32000-2
  (8.7.4.5.7, 8.7.4.5.8): the corner colours or `t` interpolated at the point of the patch
  under the centre of the pixel, then the function, whatever `/SM`; where the patch folds,
  the largest `v`, then the largest `u`. Before, each patch was divided into parts of almost
  one colour, as Ghostscript divides it. The colours now differ from Ghostscript's, most
  beside a fold or an edge (measured on 100 x 100 pages of folded patches: up to 60 pixels
  over 13 of 255 levels). Inside a fold Ghostscript shows another
  sheet of the patch in narrow runs of pixels, and where the colour changes steeply it can
  have the colour of a point beside the centre.
- A pixel of such a mesh whose function or tint transform fails stays unpainted and the
  drawing goes on, with a `pdf.gs_repair` note; before, the shading ended at the failure or
  was left out whole, as in Ghostscript.
- A corner `t` outside the domain of the function is interpolated as it is, and the function
  clips each interpolated value (ISO 32000-2, 7.10.1), with a `pdf.by_standard` note.
  Before, `t` was clipped at the corner, as Ghostscript clips it.
- An edge flag of a patch mesh above 3 is read by its two lowest bits (ISO 32000-2,
  Table 83), as Ghostscript reads it, with no note. Before, the mesh ended there.
- The `pdf.by_standard` note on the colour of the wedges at the joints of patch pieces is no
  longer raised.
- `function_ops` counts a call for each painted pixel of each patch, and a painted pixel of
  a patch counts 65 in `pixels`, as in mesh shadings of types 4 and 5. A very large sheet,
  drawn before, can now end in `render.limit`: over about 4.2 billion painted pixels of
  patches, 7 sheets of A0 at 600 ppi, or with a function of more than 985 units a pixel for
  one layer over such a sheet, 328 for three.
- The cells of a patch mesh count in `shade_pieces` beside its pieces, one for each block of
  16 near the drawn part, as does the search for the colour of a pixel far from its patch.
- A mesh of types 6 and 7 counts 8 MiB more against `limits.memory`.
- A window of such a mesh costs by the window, not by the page: `function_ops` and
  `Spent::shade_pieces` are below the page's, and a failure of the function or tint
  transform outside the window gives it no note.
- The `threads` of a render also compute the pixels of a large patch mesh, with the same
  output at any number of them.
- The time of such a mesh now goes by its pixels, not by the parts it was divided into.
  Measured as CPU time on five pages of patches of 168 x 130 mm. At 600 ppi many small
  patches are faster: 121,879 of them took 3.4 s and take 1.8 s in `png16m`, 4.8 s and 2.6 s
  in `tiffsep`. Slower there are one large patch, 0.24 s and 0.27 s in `png16m`, 0.6 s and
  1.0 s in `tiffsep`, and 108 bent patches in `tiffsep`, 1.0 s and 1.3 s. At 2304 ppi
  `tiffsep` takes 6 to 80 % more on every page, most on the one large patch, 6.6 s and
  12.0 s; `png16m` takes about 20 % more on the one large patch and on the bent patches with
  a function, and 26 to 37 % less on the other three. A page of folded patches with a calculator function took 11 s at 600 ppi and
  takes 0.2 s.
- A page that goes to the transparency compositor renders under `ifpdf_color::Overrides::proof`.
  `Error::NotReady` with `PROOF_WITH_TRANSPARENCY` stays for a proof profile together with an
  output profile of an object kind; the text of the item is new.
- In draft mode what a proof profile does not support is named in `Rendered::skipped`. Before, it
  was lost there.
- Pages whose content ends early, name a content stream the file does not have, or hold an
  inline image whose `EI` comes before the end of its samples have new records in
  `Rendered::omitted`.
- The record of an annotation or a font that the engine does not draw yet has the reason
  `unmodelled` in place of `annotation_appearance` or `font`.
- `Limits::work` is 2^32 by default (was 2^34), and `Limits::for_ppi` scales from it. A caller
  that sets `work` or `pixels` to a number of its own should set it anew: the units changed,
  also in what `Spent` reports.
- With `Options::threads` over 1 the rows of a large image or stencil mask with `/Interpolate true`
  are filtered along their length on the worker threads, where `limits.memory` has room for them.
  The output does not depend on the number of threads; `Spent::memory` may.
- `Options::glyph_bitmap_in_compositor` now also chooses, for the images of a `Process::Cmyk`
  render, the sample on an edge and the order of filter and colour conversion: `true` gives
  those of the composite devices, `false` (the default) those of the plates. `Rgb` and `Gray`
  take those of the composite devices. A caller that shows a CMYK page as a composite, also
  through `PreviewOptions::render`, sets it to `true`.
- `Options::gs_mode` composes a page only for what Ghostscript finds, also where the content
  has a blend mode that it does not find. `GS_MODE_RECORDS` gains `content_composes`,
  `blend_array` and `far_chain`.
- `FontLimits::sizes` and `FontSpent::sizes` count the changes of the character matrix of
  each font; the default limit is 2^20.
- The refusal of a whole page by `memory` names all buffers of the page itself at once: for a
  transparent page the page buffer of the compositor, for `Options::smooth_mask` its mask, for a
  window its plates. For a page composed in another space than the device's, that of its page
  group or of a proof profile, that is the page buffer of that space with the output planes of
  its conversion. Transparency groups and soft masks inside the page come on top, as images,
  fonts, colours and the caches do. Before, it named the plates alone, and a caller that raised
  `memory` to that number was refused again.
- Pages with many small marks, shadings or Type 3 glyphs under a complex clip, one of very
  many separate pieces, are drawn faster, those with Type 3 glyphs also in less memory.
- `Limits::work` also counts the clips built, the outlines read for a text clip that is empty
  or changes nothing, the pieces a complex clip cuts a paint into, the rows of a rectangle
  filled under such a clip with transparency, a blend mode or overprint and, in a window, the
  edges of a path again for each further round of the search for its pixels. `Limits::pixels`
  also counts the rows of a shading that meet nothing of the clip or shape it is painted in, where that is not
  a rectangle. So a page near these limits can now be refused, and `Spent` reports the higher
  counts. See [Limits](docs/guide/limits.md).
- `Limits::pixels` counts the levels past 64 that a row begun in nested transparency groups looks at
  for its backdrop.
- On a page without transparency `Limits::memory` and `Spent::memory` count the marks of a
  pattern cell kept to repeat it, and a cell whose marks do not fit is drawn tile by tile. With
  more tiles than `Limits::tiles`, or than the rest of `Limits::work` allows, the page is
  refused with `render.limit` (`memory`); it could be drawn before, in memory that no limit
  counted.
- `Spent::memory` of a page with transparency groups or soft masks differs a little from before.
- `KeptDocument` keeps no copy of the rows of an image without a filter: its record points
  into the bytes the document was opened from, takes little memory and is kept whatever the
  size of the image. If those bytes are a mapped file that is overwritten in place, the
  change reaches images already drawn.
- Such an image is kept by its object, not by its content: two image objects with equal bytes
  have two records.
- An `ImageRecords` hook is no longer asked for or offered an image without a filter. The
  first draw of such an image after the file is opened again is not served by the hook.
- The page record of a window that counts fewer rows of a repeated cell in this way serves
  that window alone, and `Limits::cut_page_bytes` bounds it.

#### ifpdf-separate

- The new field `PageData::noted` breaks code that builds `PageData` or takes it apart field by
  field without `..`.
- A TIFF whose largest possible size is over 2³² − 1 bytes, and whose real size is not, is
  classic TIFF, no longer BigTIFF.
- The 1-bit files are written strip by strip into the sink, so the encoded file is no longer
  held in memory.
- The default of `Limits::samples` is 2^40, up from 2^35. A caller that relied on the old
  number to stop long jobs now sets it itself. The message of this refusal now advises to
  lower the resolution or to separate fewer pages at a time.
- A page that takes several passes because of the memory limit is interpreted once when the
  record of the page fits; its files are the same.
- `Options::page_box`: the same for the plates. The default, the MediaBox, gives the plates of
  before.
- Breaking: `Options::annotations` is an `AnnotationChoice` (was `bool`); `Options` has the new
  field `layers`, a struct literal must name it.
- A 16-bit composite without plate files (`Options::composite`, `Bits::Sixteen`) takes spot inks;
  it used to stop with `separate.ticket`.
- The 1-bit composite (`OneBit::Composite`) leaves out a spot ink without a CMYK equivalent, with a
  warning, as the 8-bit one does; it used to stop with `render.not_ready`.
- A composite without plate files adds its spot inks before `Options::downscale` and
  `Options::device_link` act; it used to add them after. With plate files nothing changes.

#### ifpdf-text

- Breaking: `Options::annotations` is an `AnnotationChoice` (was `bool`).
- `Limits::geometry.points` also bounds what the inks of the runs keep and, at 16 times
  its value, the work of finding them, with `Options::shown` off too.
- At the limit `Limits::glyphs` the list of a page where every show holds one glyph takes
  about 1.5 GB (was 1.3 GB).
- The visibility test of `Options::shown` counts these names too, under
  `Limits::geometry.points`: past it the test is off for the page, with one `text.shown`
  warning. What `text.paints` counts is unchanged.
- `Limits::geometry`: its `objects` bounds the soft masks the test of `Options::shown` keeps
  too. Past it every glyph is `None`, with one `text.shown` warning naming `geometry.limit`.

#### ifpdf-text-paths

- `Report::knockout_groups` counts the transparency groups above.
- Two fixed bounds: after 2^31 pieces and points compared between repeated runs of content
  streams the conversion stops with `transform.limit` (`comparisons`); after 2^30 pairs of glyph boxes compared
  in a document it is refused with `transform.text_not_ready`.
- `Limits::memory` counts the numbers that the conversion keeps from a `TD` or a `"` by
  their length, so content with very long numbers can now stop with `transform.limit`.
- A font whose embedded program is not read (a Type 1 program with `/WeightVector`, a damaged
  one) counts as not embedded: without `TextPaths::unembedded` its text is refused with
  `transform.text_unembedded`, where it was turned into the outlines of a substitute; with
  `Unembedded::Substitute` the warning `transform.text_substituted` gives the reason.
- `Limits::memory` also bounds the names of the pages that the glyph forms avoid, the direct
  `/Resources` of Type 3 fonts and, for each stream, the pages that run it, so a conversion can
  now stop with `transform.limit`.
- `Limits::bytes` also bounds, in a count of their own, the bytes decoded of streams that no
  page runs. Past it their fonts stay, with the usual warnings.
- `Limits::bytes` also counts the `/FontMatrix` that each form of a Type 3 glyph takes over.
- The fixed bound of `comparisons` also counts the names looked up for the glyph forms and the
  search for the name of a Type 3 font written directly in a dictionary.

#### ifpdf-transform

- `run` with `Plan::flatten` and colour conversion, black paint or inks now converts all
  pages first and flattens the result, so a rasterized page has the colours it has as vector.
  The outcome is that of `run` without `flatten` followed by `ifpdf_flatten::flatten`; to
  make the raster from the source colours, call `ifpdf_flatten::flatten` first.
- With that order, a construct the conversion refuses stops the run on a page the raster
  would replace too, `blend: None` gives `transform.group_space` for a foreign page group on
  a transparent page as well, `Report` counts the conversion of replaced pages, and inside
  your own `all_or_nothing` such a plan gives `Unsupported`.
- `Limits::memory`, as counted for one image, takes more than before in the same three
  cases, and an image is refused newly where the whole count then passes it.
- `run` with `Plan::inks` follows the conversion of `ifpdf-inks`: a spot ink that only an
  inline image with its colour space written in it paints is converted, or the run stops
  with `inks.convert_unsupported`. Very long colorant names repeated many thousands of
  times can stop it with `pdf.limit`, as in `ifpdf-inks`.
- `run` with a colour conversion leaves out forms and images that nothing paints and removes
  their `/XObject` entries.
- Breaking: `Report::functions` counts the new functions by their `/Size` (a `Vec<u32>`), not
  by one number of points per input (`u32`).
- `Uncalled::unused_forms` no longer counts the forms that are left out of the output.
- `Limits::work` also counts the bytes of a stream that is read outside the run of the pages,
  one for each 64 encoded and one for each 64 decoded bytes.
- `Limits::memory` also counts what `run` keeps while it walks the content, about 260 bytes
  for each `cs` or `CS` that names a colour space in a resource dictionary, and
  `Limits::work` the bytes of the tint function results it tells apart. Either can end the
  run with `pdf.limit`.
- `ColorTarget::claims_guarded` also decides whether a `Separation` or `DeviceN` space that
  needs a new colour space `/CV<n>` converts in a file with a PDF/X or PDF/A claim, or with
  claims that cannot be identified: `false` refuses with `transform.context`; `true`
  converts, and the conformance guard judges the result.
- `-dBlackVector` refuses a stencil mask written as an inline image inside path construction
  (`transform.context`), since the new colour of the path would paint it too.
- A colour conversion that would change an inline image with a boundary of the `/Contents` parts
  inside it stops by name (`transform.not_ready`).
- The black step without colour conversion (`Plan::black` without `Plan::colors`) writes
  black and white in the colour model of the output profile of its `sources`. With an RGB
  or gray profile that is `0 g` and `1 g` under overprint mode 1 too, where it could write
  `0 0 0 1 k`; with an RGB profile under `/DefaultGray` it is `0 0 0 rg` and `1 1 1 rg`.
- `run` with `Plan::flatten` accepts a gray or RGB conversion; before, it stopped with
  `transform.not_ready`. A flattening target or profile that differs from the conversion's
  gives `transform.destination`.
- The nodes of the sampled shadings of a document share the `function_ops` of the colour
  limits; beyond it the conversion ends in `pdf.limit`.
- `run` does the same.
- `Uncalled::hidden` counts the called forms that no state of the layers shows, first of all
  those whose `/BBox` has no width or height; a form under a layer that is off is converted
  as a shown one and is not counted.
- `Limits::work`: comparing the samples of tint functions to find equal ones counts too, one
  for each 64 bytes. What no page shows is converted within half of the work that is left.
- `Limits::memory`: the colour profile of a JPEG 2000 image without `/ColorSpace` counts,
  each profile once.
- `-dBlackVector` also refuses a stencil mask or a form painted by `Do` inside path
  construction (`transform.context`), and the text is now "stencil or form inside a path".
- An ICC-based colour with the profile of the destination, under overprint mode 1 with a zero tone, is
  written in DeviceCMYK: `Overprint::Visible` no longer refuses it, and `Overprint::Gs` no longer
  counts it in `transform.opm_zero`, since both rules give the same result for it. One with another
  profile, taken by its numbers through `override_embedded`, is written in DeviceN under
  `Overprint::Visible` in what a page prints, where it was refused too.
- `run` with a plan that uses `Document::all_or_nothing` works inside a caller's own.
- A `Plan` that replaces spot inks without a colour conversion follows `ifpdf-inks`: inks
  given in Lab, RGB or gray now become DeviceCMYK.
- `Report::device_n_spaces` counts, in a conversion to CMYK too, the DeviceN and NChannel objects
  whose `/Process` of another space is removed.
- A spot colour with a DeviceCMYK alternate, converted to process inside a soft mask for a gray
  or RGB target, under a `/DefaultCMYK` of another profile than the CMYK source of the settings,
  is converted from the profile of that default space, not from that source.
- A spot colour with a DeviceRGB alternate, converted to process inside a soft mask under a
  `/DefaultRGB` equal to the RGB target, has the numbers of its tint function, not sampled ones.
- A soft mask that inherits a colour under a default space from the mask around it is converted,
  and so are some spot colours under a `/DefaultRGB` in a soft mask; before, these runs were
  refused. Some runs that stay refused report `transform.context` where they reported
  `transform.not_ready`.
- `Limits::memory` counts what the conversion keeps while it runs, at its size in memory,
  beside the new streams and objects: a caller that sets a small one may get `pdf.limit`
  earlier.
- `Limits::work` also counts what is read of the `/Default*` colour spaces, appearance
  states, functions, JPEG 2000 codestreams, their profiles and `/OutputIntents` arrays.
- `Limits::work` also counts the comparison of tint functions, tables and colour spaces,
  the decoding of streams by the black paint and what the filters of an inline image give:
  a caller that sets a small one may get `pdf.limit` earlier.

#### ifpdf-version

- `lower` converts those images, fonts and PDF 2.0 documents instead of refusing them. A
  16-bit inline image is listed as `Feature::Inline16`, no longer as `Image16`.
- The new fields of `Lowered` break code that builds it or takes it apart field by field,
  the new variants of `Feature` break a `match` without a wildcard arm.
- `census` lists `/BM` of a printed annotation without an appearance stream in a PDF 1.x
  file as `Feature::AnnotationBlend`, class `Refuse`, for a version below 1.4.
- An image whose JPEG 2000 data do not hold all declared tiles, and that has to be rewritten,
  is refused as damaged. JPEG 2000 data behind a second filter, whose decoder warnings leave
  the samples whole, are converted.
- `Feature::Utf8` and `Lowered::strings` also cover text streams and the property lists of
  marked content.
- `lower` also counts against `Limits::walk`, each by itself, the annotations with their
  appearance states and what it writes again in the content, and against `Limits::bytes` the
  CFF tables that replace OpenType programs (`version.lower`). `raise_to_2` stops on a file
  with more than 4194304 elements of `/Annots` (`version.lower`).
- `Found::places` of `census` has one place for a content stream where it had one for each
  inline image of 16 bits or each text showing in it that cannot be converted.

#### ifpdf-xmp

- Breaking: `Fault` has the new variant `Repeated`, so an exhaustive `match` must name it.
- `Packet::declare` gives the namespace the prefix asked for also where the packet binds
  another prefix to it, and takes the prefix from another namespace that does not need it.
- `parse` and `shape` return `ErrorKind::Limit` for a packet whose properties hold more
  than `XMP_URIS` bytes of namespace URIs, and for one whose nested `rdf:RDF` elements make
  more than `XMP_NODES` + `XMP_EQ` values or 4 × `XMP_BUDGET` bytes of names and values
  (for a longer packet, its own length).

### Fixed

#### ifpdf

- `-sColorConversionStrategy=CMYK`: a soft mask whose shading or image uses a Separation,
  DeviceN or Indexed colour space object that the page uses too keeps that space as
  written, and the page gets a converted copy. Before, the space of the mask changed with
  the page's, and with it the mask's luminosity. A file where the two share an object
  deep inside a space, such as an entry of `/Colorants`, no longer stops with
  `transform.context`.
- An input after the first with a stream in an external file, with `/NeedsRendering true`,
  or with a null or missing `/Annots` item is joined instead of stopping the run. An
  external file that a later input of another folder, or with other file-access keys than
  the first, names is not read (`pdf.external_file`).
- A page number in place of the page reference in a local destination of a later input is
  read as a page of its own file, with `pdf.gs_repair`; it led to a page of the output
  before.
- An embedded go-to link of a later input opens the attachment of its own file, not that of
  the first input with the same name.
- Repair warnings are printed also when putting the output together ends with an error.
- With an annotation switch, `edit.page_widgets` and `transfer.widget_dropped` are no longer
  printed for fields that the switch removes.
- A `/PageLabels` tree of the first input that does not read no longer refuses a join, or a
  page selection that leaves pages out: it counts as none, with `pdfwrite.tree`.
- `-dPDFX` without `-sColorConversionStrategy` no longer leaves the PDF/A claim of the input in
  the output, which this conversion does not check.
- `-dPDFX=4` no longer loses the claim over `/Info`: values given by reference are read (a
  referred `/Title` was overwritten by `Untitled` in XMP), a `/CreationDate` without a time
  zone reaches `xmp:CreateDate` instead of the date of the edit, and an empty title counts as
  missing.
- `-dPDFX=4` applies the JPX rules to an image whose `/JPXDecode` is behind a reference; before,
  such an image could get the claim unchecked.
- Files of more than 100000 objects, up to 8388607, are read and written; before, they ended
  in `pdf.limit`. A file whose cross-reference index needs more memory than its length allows
  still ends in `pdf.limit`, and so does a save with a cross-reference table that would list
  too many numbers without an object (`docs/guide/limits.md`).
- `ifpdf info`: when a function of an ink reaches the limit of function decompression, the
  note `ink equivalents: the limit of function decompression per call` says why the
  equivalent is null; before, there was no reason. After a stream over the limit of ink
  definition signatures, the later definitions with a stream are told apart by objects too.
- PDF/A check: an ICC profile larger than what is left of the decompression budget now uses
  that budget up.
- A TIFF or 1-bit PNG page file over its ceiling of 2 GiB on the RGB, gray and 1-bit
  devices now stops with `separate.limit`, the ceiling and the advice to lower the
  resolution; before, it was reported as `internal.encode`.
- `pdfwrite`: a colour key after the first input that would have acted or been refused
  before it now gives `switch.ignored` (an error with `-difPDFStrict`); before, it was
  dropped silently.
- `-difPDFDraft` on `pdfwrite`, `nullpage` and `txtwrite` gives a `switch.ignored` warning
  (an error with `-difPDFStrict`); before, it was taken silently and had no effect.
- A baseline JPEG with one scan for all components that a stray marker breaks into, or that
  is damaged between its last block and the end-of-image marker, is drawn as in
  Ghostscript, with the warning `pdf.gs_repair`; it was left out.
- CCITT Group 3 images with EOL patterns under `/EncodedByteAlign true` without
  `/EndOfLine` are drawn; they were left out. Where the patterns end on a byte boundary,
  all rows are drawn by ISO 32000-2, with `pdf.by_standard` where the rows differ from
  Ghostscript's (`docs/guide/compatibility.md`).
- A page whose only transparency is in an appearance state of an annotation, or in an
  isolated or knockout group of its appearance, is composed; on the CMYK and separation
  devices it was painted opaque, or the group directly, as Ghostscript paints it.
- A page whose transparency stands in an `/ExtGState` after an entry that refers to a
  missing object is composed; it was painted opaque there, without a message, as
  Ghostscript paints it.
- An annotation without `/AP` whose `/CA` or `/ca` is not a number from 0 to 1 is drawn as
  without the key; before, some kinds were left out.
- `pdfwrite` that flattens or removes annotations follows chains of references in `/Annots`,
  an annotation and its `/Subtype` and `/Popup`, and the form fields (ISO 32000-2, 7.3.10).
- Removing annotations, also under `-dPDFA`, no longer drops the whole `/AcroForm` while a
  parent field given through a chain of references stays on a page: such a file is treated
  as the one with direct references.
- A resource name that a page uses behind a chain of references is now seen as taken, so
  content that `pdfwrite` adds does not reuse it.
- `pdfwrite` conversions that read a dictionary or value given through a chain of references
  now read the object at its end, so the output of such a file can differ.
- Flattening annotations in `pdfwrite` no longer stops with `pdf.malformed` on a page whose
  `/Resources` is `null` or refers to a missing object: it counts as absent (ISO 32000-2,
  7.3.7, 7.3.10).
- Flattening annotations on many pages that share one `/Annots` array or one large resource
  dictionary takes much less memory and time.
- `ifpdf info` lists the inks and the colour space of a JPEG 2000 image without
  `/ColorSpace`, taken from its data (ISO 32000-2, 7.4.9). An image the renderer refuses
  has a note `info.value` or `info.limit`.
- `-dPreserveSeparation=false` and `-dPreserveDeviceN=false` convert spot inks whose names
  are given by reference; before, they stayed in the output without a message. A spot ink
  with byte 0 (`#00`) in its name is converted, where the run could stop with
  `inks.malformed`; an object that has to be rewritten and still keeps such a name stops
  the run with `pdf.malformed`.
- `ifpdf info` no longer takes seconds on a file with thousands of ink definitions under a
  dictionary key of megabytes.
- A colour conversion of `pdfwrite` no longer writes, unconverted and without a message, a
  drawn image whose external file (`/F`) gives no data: the run stops with
  `transform.not_ready`, which names the objects. Ghostscript writes the file without the
  image. With `-difPDFKeepUnconverted=true` the image is left as written, with a warning.
- `-dPDFA` no longer writes the claim over a fault in a hidden or non-printing annotation,
  or over a fault that only a later page's resources make in an appearance shared by
  annotations.
- `-dPDFA` no longer writes the claim over an XMP property given twice with different
  values; equal repeats are written once.
- `-dPDFA` takes a font whose `/FontFile*` key leads to null as not embedded and embeds a
  font for it; before, the claim was written with the font missing.
- `-dPDFA` no longer withholds the claim for a null item in `/Annots`, or for forms with
  their own `/Resources` drawn so often that the check ran over its step cap.
- `-dPDFACompatibilityPolicy=1` with `-dPDFA` removes a forbidden `/TR` or `/HT` of a
  graphics state written directly in a Type 3 font or a shading pattern.
- Text extracted by `txtwrite` from CID fonts of the Chinese, Japanese and Korean
  collections that have no `/ToUnicode` entry for a code holds the usual characters instead
  of radicals where both exist, so a search finds the words; 16,396 CIDs that came out as
  the CID number, as in Ghostscript, now have their character, and Adobe-KR fonts give
  characters instead of codes
  ([Ghostscript compatibility](docs/guide/compatibility.md)).
- A `/ToUnicode` CMap with `/UseCMap` keeps the entries of the CMap it builds on; before,
  they were lost. Its own entries win, where Ghostscript lets the base win. A page may also
  draw differently: a CID font that is not embedded, and the text of an annotation without
  `/AP`. A `/UseCMap` that cannot be used now gives a warning, `pdf.gs_reading` or
  `pdf.content`, and the entries read before it are kept
  ([Diagnostic codes](docs/guide/codes.md)).
- `pdfwrite` writes the same characters into the `/ToUnicode` of a substitute CJK font that
  it embeds, where the text of the CID is one character.
- `txtwrite` with `-dTextFormat=4` is closer to Ghostscript: the `ctm`, `x` and `y` of a
  piece of Type 3 text, `x` of simple and Type 3 fonts at the glyphs that take no character or
  word spacing, and `Tw` of a Type0 font, which now counts in `adv` and not in `x`.
- `txtwrite` writes an empty font name, as Ghostscript does, for a font drawn with an
  embedded Type 1 or CFF program that has no readable name; it wrote `/BaseFont`.
- In the pages that `pdfwrite` takes from joined inputs, or again after a page list goes
  back, a link that reaches an annotation through a chain of references, or by another
  number than `/Annots` uses, leads to its one copy; before, the target could be copied a
  second time or lost.
- The same transfer of pages from a form with large `/Kids`, `/Fields` or `/Annots` arrays
  takes time by the size of the file, not by its square.
- Joined inputs whose pages share a large `/Annots` array are written; before, they could
  end in `pdf.limit` ("annotations and field nodes of the source exceed the limit").
- A widget of the first input whose `/Subtype` stands behind a reference is treated as a
  widget: a page list that leaves its page out warns `edit.page_widgets`.
- A pdfmark definition file of a few megabytes could hold the engine for minutes, or fill the
  memory with warnings, by long names, strings and paths or by many `/PUT` into one object.
  This work now counts towards the step limit of the file, and such a file ends with
  `limitcheck`; the message about an undefined name holds at most its first 127 bytes.
- On Windows a path that an input gives and that holds a device name (`COM1`, `nul.txt`) is
  refused as not a file, so the device is not opened.
- Text in a CID-keyed CFF font whose font matrix is in the FDArray and whose `/W` is
  unusable is placed correctly: before, the glyphs after the first were drawn off the page,
  and `txtwrite` gave wrong positions with `-dTextFormat=0` and `=1`.
- `-dPDFA` and `-dPDFX` no longer report the widths of such a CFF font, with a correct `/W`
  too, falsely (`pdfa2:6.2.11.5-1`, `pdfx.font.widths`).
- `ifpdf info` no longer fails a page that has an annotation without `/Subtype`.
- `ifpdf info` gives `file.bytes` and `file.sha256` of the file as given, bytes before `%PDF-`
  included.
- `ifpdf info` notes a repair of the document that a page repeats with the same text once.
- A colour conversion (`-sColorConversionStrategy`, `-dPDFSETTINGS=/screen` and `/ebook`) no
  longer stops with `transform.not_ready` on an alpha soft mask that inherits the colour of
  its caller. Where the conversion makes the inherited space a Device space, an operator of
  the mask that sets a colour in it is left out: an alpha mask ignores colour. A luminosity
  mask that inherits colour is still refused.
- A colour conversion no longer stops with `transform.context` on a `Separation` or `DeviceN`
  space painted under several rendering intents, each `cs` or `CS` operator under one. The
  file gets a new colour space `/CV<n>` for each further result of the tint function, a
  `DeviceN` with `/Colorants` entries of its own. Still refused where the results of the
  intents differ: images, shadings, `Indexed` spaces or uncoloured patterns that use the space
  under several intents; and one `cs` or `CS` painted under several, which Ghostscript
  converts for a `Separation`.
- A `Square`, `Circle` or `Polygon` without `/AP`, filled by `/IC` with no `/C` or an empty
  one, whose border key refers to a reference chain that loops has its fill drawn, with
  `pdf.gs_repair`; `-dPDFSTOPONERROR` does not stop there, as in Ghostscript.
- `-dPDFA` converts a non-standard `/RI` in a graphics state written directly in a resource
  dictionary, and a shading pattern written directly, with a device colour space under a
  `/Default*` space; before, both were refused.
- `-dPDFA=2` and `=3` convert a shading pattern named in resources that two pages inherit
  from the page tree; before, it was refused.
- `-dPDFA=2` and `=3` with `-dPDFACompatibilityPolicy=1` remove `/TR`, `/TR2` and a forbidden
  `/HT` also from a graphics state written directly in a `/Resources` dictionary that itself
  stands directly in the page tree and that a page inherits; before, the run stopped.
- `-dPDFA` writes the mode a reader takes in place of a `/BM` array such as `[/Foo /Normal]`,
  where the part allows that mode, and no longer counts that array as transparency.
- `-dPDFA` no longer drops a claim without a warning: a PDF/X or PDF/A claim with
  `-sColorConversionStrategy`, and a PDF/X or PDF/A claim of a file that gives no date.
- `-dPDFA` no longer writes its claim into the XMP packet of another object, an image for
  example, that names the same metadata stream as the catalog.
- The `pdfa.fixed` line of the flattening under `-dPDFA=1` counts the objects it changed; it
  could say 0 when it had changed the opacity of an annotation.
- Under anti-aliasing (`pngalpha`, or `-dGraphicsAlphaBits` and `-dTextAlphaBits`) a pixel
  that a side of the page, of its canvas, of a moved page or of the CropBox ends inside is
  painted whole or not at all, as without anti-aliasing and as in Ghostscript. It was
  painted in part.
- `-dPDFA=1` and `-dPDFA=2` no longer stop with `pdf.unsupported` on a file whose object or
  cross-reference streams the conversion tried to rewrite.
- `pdfwrite` no longer stops on a file whose trailer `/Info` is a reference to a reference.
  From three references on the information is read with `pdf.by_standard`, where
  Ghostscript loses it.
- A file whose trailer names a catalog without `/Type /Catalog` and that holds another
  catalog object is read through the one the trailer names, as in Ghostscript; before, the
  pages of the other one could be drawn.
- `-r` sets the resolution of the pages that `-dCompatibilityLevel` below 1.4, `-dPDFX=1`,
  `=3` and `-dPDFA=1` flatten; before, they were at 720 ppi whatever `-r` was. An `-r` after
  the first input comes too late for them and gives a `switch.ignored` warning, an error with
  `-difPDFStrict`.
- `-dPDFX` removes `/TR` in the graphics state of a shading pattern; before, it stayed, and
  `/TR` of that state's soft mask was removed instead.
- `/DOCINFO` of a definition file now changes the XMP packet too. Before, a new title or a
  cleared author stayed in the packet as it was, and with `-dPDFA` the old value won. The
  rest of the packet stays byte for byte.
- A `/DOCINFO` key before the input, in a definition file too, is no longer written when the
  input holds that property in its XMP packet alone: such a value is the input's own. Before,
  the key went into the document information beside the packet's other value. To replace the
  value, put the mark behind the input.
- A `%` comment in `-c` ends with its argument, as in Ghostscript. Before, it also hid the
  arguments behind it.
- Of two definition files before the input the later one's `/DOCINFO` key now wins, not the
  first one's.
- `-dNoOutputFonts`, a Type 3 glyph of several paints that overlap, shown under transparency: the
  overlap came out darker than in the source, without a message (144 pixels of a 40 pt
  glyph, up to 64 of 255 levels at `/ca 0.5`). The glyph is now one knockout group. Three
  kinds of such `d0` glyphs are refused with `transform.text_not_ready`, since a group would
  not give their picture: one that sets transparency itself, one that strokes at `ca` unlike
  `CA`, and one that fills and strokes in one operator under both `op` and `OP`. A form that
  shows such a glyph of several paints both opaque under `op` or `OP` and under transparency
  is refused with `transform.text_context`.
- A `/BM` array of an ExtGState counts by its first name the reader knows (Table 51), so
  `[/Foo /Normal]` no longer passes for transparency.
- A hostile page could keep one core busy for twenty minutes to over four hours before a
  limit of the render stopped it: a shading or an image through a clip of narrow slits, tiny
  images drawn over and over, a triangle mesh whose every pixel has a colour of its own,
  `Hue` over full-page fills. Such a page now ends with `render.limit` within about 10
  minutes of one core, and within 13 for a large image under transparency or a skewed one
  drawn by the greatest tint, on the machine named in `docs/guide/limits.md`. A page that is
  drawn in several passes, or that comes near several limits at once, can take longer.
- A tiling whose cell is far larger than the page counts the part that the page shows, and
  is drawn where it was refused with `render.limit` (`work`). So is a tiling with an empty
  cell and a very small step under transparency (`tiles`).
- A spot ink no longer goes to a process plate, on `tiffsep` and other plate output, where a form
  that inherits two tiling patterns is painted again and the cell of one begins with the colour of
  another caller.
- `ifpdf info` names in `painted` the inks that a page paints in a transparency group of another
  colour space, under a blend mode such as Difference, or in a form painted again under other
  overprint, another colour, group or profile. A Separation whose name is `None` only up to a zero
  byte now counts for the four process inks; before, it counted for no ink.
- `ifpdf info` lists the second profile where one form is painted under two ICCBased colours.
- An inline image whose colour space is a resource with many names no longer costs `ifpdf info`
  more at every painting than an image XObject.
- `pdfwrite` with `-dPreserveSeparation=false` or `-dPreserveDeviceN=false`: numbers that an
  image, a shading or its function writes as indirect references are read as the numbers, and
  an image XObject with the abbreviated keys `/CS`, `/BPC`, `/W`, `/H` or `/D` is converted by
  them (the converted image has the full names). Before, the converted colour could be wrong,
  or the spot ink of such an image could stay.
- `pdfwrite` with the same options stops with `inks.convert_unsupported` on an image whose
  `/SMask` with `/Matte` is reached through two or more references, as it does through one.
  Before, such an image was converted with a wrong colour.
- Colour conversion: a space that is copied for the page is also copied where an `/Indexed`
  array or an image dictionary refers to it.
- Colour conversion: a content stream that is a part of `/Contents` in one page and the
  whole or another part in the next one gets one edit, not two. Where the two need
  different results, the run stops with `transform.context`.
- Black paint with a colour conversion restores the converted colour, not the source one.
- A JPEG 2000 image with `/SMaskInData` as a real number is no longer converted without its
  opacity: it is treated as one with an integer.
- An abbreviated key of an image dictionary (`/BPC`, `/CS`, `/D`, `/DP`) or an external
  file (`/F`) goes when the conversion writes the full key or the data.
- Downsampling: `/SMaskInData` by a reference or as a real number keeps the image as it is,
  and the keys of an external file go when the new data are written.
- CCITT Group 3 images (`/K` of 0 or above, neither `/EndOfLine true` nor
  `/EncodedByteAlign true`) whose data begin with an EOL pattern and have rows without one
  are no longer cut at the first such row: of eight rows with the pattern before the first
  alone, all are drawn, not one. At `/K` above 0 this holds where at most half of the rows
  have the pattern.
- JPEG 2000 images with code blocks or precincts smaller than 64 × 64 are no longer refused
  in the decode by `codec_memory` for memory that was not counted.
- A JPEG 2000 image whose tables for the declared tiles pass `codec_memory` is refused with
  the bytes they need; the refusal named the limit plus one byte.
- An image with a JPEG 2000 `/SMask` whose `/BitsPerComponent` is not 1, 2, 4, 8 or 16, as
  12 for a 12-bit mask, is drawn; it was left out.
- `/Interpolate` of an `/SMask` given as a reference is read; it was taken as absent.
- A small damaged file can no longer make the engine read thousands of times its size: after a
  rebuild of the cross-reference table, and for objects the table gives offset 0, the bytes
  that streams take past the next object, by `/Length` or up to `endstream`, are at most 4
  times the file length in all. A stream beyond that is refused with `pdf.malformed`, the rest
  of the file is read. Blanks and comments after such streams no longer make the open slow.
- Data whose first filter reads much and gives little now count at least half of what it read
  against the decode limits (`image_work`, `decoded` of the colour and ink conversion), and
  `image_work` counts the output of every filter before an image codec and of those of
  `/JBIG2Globals`, also where the image is then not drawn. Before, a page could draw an image
  whose filters unpack much and give little, or fail, any number of times
  (`docs/guide/limits.md`). Filter parameters with many entries count there as well.
- `tiffsep1` and `tiffscaled4` no longer hold the 1-bit planes of the page, so a large sheet that
  was refused over the memory limit can now be written. The peak memory of the process does not
  fall in every case: the render passes use the room that is free under the limit, and a page
  written without compression may peak higher than before. A file up to 4 GiB has the same bytes
  as before; a larger 1-bit file has the same strips and tags at other offsets.
- On the CMYK and separation devices with 8 or 16 bits an `output.write` error met while a page is
  written names the file that failed, not only the page; the 1-bit devices already named it.
- Under a page selection, a page number in place of the page reference of a local
  destination is read as a page of the input, with `pdf.gs_repair`; the link led to another
  page.
- The page number and annotation place that an embedded go-to action gives for an attachment
  follow the output after a page selection or a join.
- A destination on a structure element, in a later input or where a page list goes back to
  an earlier page, leads to the page of the element. It copied the structure tree with the
  text of pages not taken.
- Where the page tree was mended and a page got a new object, links, bookmarks, named
  destinations and article beads lead to it.
- A page tree whose nodes share one `/Kids` array no longer makes an output many times the
  size of the input.
- `info`: the output intents of the document take at most 64 MiB of records, a record
  counted at each reference to it, and a note `info.limit` says how many are not listed. A
  small file that refers many times to one large intent no longer makes a report that grows
  with the number of references.
- Many Separation or DeviceN spaces that share one very long colorant name cut by `#00` no
  longer copy it once for each space.
- Many DeviceN spaces that share one long `/Colorants`, names array or `/Components` now
  meet the item limit of the page (`pdf.limit`) instead of going through the list for each
  space without a bound.
- Listing the inks of a page no longer searches a long `/Colorants` again for each of its
  entries.
- A stream whose filters give much in the middle of the chain and little or nothing at the
  end counts what they gave against the decoded bytes of the page, and a damaged stream that
  is referred to again is not decoded again.
- `-dNoOutputFonts`, text under a matrix without an inverse (such as `1 0 0 0 x y Tm`):
  stroked text, and filled text where the page matrix hides the missing inverse in
  rounding, left marks that Ghostscript does not draw. Nothing is written for such text
  now.
- `-dNoOutputFonts` at `/TK false`: a `d0` glyph of several paints that is transparent
  itself (its own `ca`, `BM` or soft mask, an image with a soft mask, a form with a
  transparency `/Group`) came out wrong in an opaque show where the paints overlap. Its
  form is now a knockout transparency group there too; Ghostscript writes none.
- `-dNoOutputFonts` left in the file the fonts set by the `/Font` of an ExtGState written
  directly in its dictionary. The key is now removed with the fonts, a font written in the
  `/Font` array itself among them, and the other keys stay. An ExtGState stays whole where text that remains uses it or its font does not
  load.
- `-dPDFA` could write a claim that did not hold for a font or the initial gray of a state
  of an annotation that is not in effect, or for the initial gray of a hidden layer. Such
  fonts are now embedded. Where no `/DefaultGray` or output intent covers such gray, the
  file gets no claim, and with `-dPDFACompatibilityPolicy=1` or `=2` no file is written.
- An item of `/Annots` that is null or refers to no object, as a deleted annotation leaves
  it, no longer stops the embedding of the fonts with `transform.embed_pdf` and no file:
  `-dPDFA`, `-dPDFX` and `-dPDFSETTINGS=/prepress` pass over the item.
- `-dPDFA` no longer loses the claim of a file because its font programs come to more than
  32 MiB in sum, as with `-dSubsetFonts=false` and more than about 100 fonts.
- `-dPDFX` no longer keeps a claim that the output does not earn: PDF/X-1a:2001 over a
  `DCTDecode` or `CCITTFaxDecode` filter given through a reference, and under `=1` and `=3` a
  PDF/X-4 claim whose XMP gives a property twice. Under `-dPDFACompatibilityPolicy=1` or `=2` such
  a run is refused with `pdfx.cannot_conform` and writes no file.
- `-dPDFX=4` no longer loses the claim over a `/CreationDate` or `/ModDate` in UTF-16 or UTF-8,
  which it writes in ASCII, or over equal tint functions or equal Lab alternates of one ink that
  lie in different objects.
- `-dPDFX=4` converts a file whose XMP gives PDF/X-4 beside another version that `/Info`
  repeats; before, it could stop with `conform.writer` or `pdfx.cannot_conform`.
- `-dPDFX=1` and `=3` with `-dPDFACompatibilityPolicy=1` or `=2` no longer refuse a file over an
  image that the lowering to PDF 1.3 recompresses, and `-dPDFX` no longer warns `pdfx.kept` for
  a part that the converted file conforms to.
- `-sColorConversionStrategy` no longer leaves a claim in the output without its output intent
  when the XMP gives the claim after another `GTS_PDFXVersion` value that is not text.
- `pdfwrite` writes a file that gives two PDF/X versions and has no dates, and drops both
  claims; before, it could stop with `conform.writer` and write nothing.
- A run that fails or is interrupted no longer leaves its target empty, cut or removed: a file
  that stood there keeps its old bytes. If a rename fails at the end of a `%d` run, the files
  renamed before it stay.
- One page of `tiff32nc` can be written into a named pipe: before, the run ended with
  `output.write` and removed the pipe. `-o /dev/null` with one page no longer stops
  `tiff32nc`, `psdcmyk` and the like with `separate.limit`.
- On the raster devices a page left out as too small no longer stops the run by a switch
  that is supported only for some inputs (`-dMaxSpots`, `-sFONTPATH`, `-dNOCACHE` and the
  like), and an input with no page to draw is not checked against these switches.
- `-dBlackText` and `-dBlackVector` on a raster device change the selected pages only: a
  page outside `-dFirstPage`, `-dLastPage` or `-sPageList` no longer stops the run, unless its
  page object stands in the page tree twice or directly in `/Kids`.
- On the CMYK devices a warning about the file is printed once for each input, not once for
  each page.
- A font with a predefined CMap that the version of `-dCompatibilityLevel` or `-dPDFX` does not
  know yet (`UniJIS-UTF16-H` below 1.5, `GBK2K-H` below 1.4 and the others of ISO 32000-1,
  Table 119) kept its name, which an older reader need not support (ISO 32000-2, 9.7.5.2). The
  CMap now stands in the file as a stream.
- Below 1.4 a content stream shared by a page that is flattened and one that is not kept its
  optional content operators on the other page, where hidden content was then drawn.
- An image of 16 bits that gives its depth as `/BPC` was not converted below 1.5.
- Files with thousands of annotations whose membership dictionaries name one long array of
  layers took from seconds to more than a minute to lower, to downsample or to flatten the
  annotations of (a file of 2 MB with 8,000 annotations and layers: 35 s at version 1.4).
  They now take well under a second, with the same output.
- A join without a colour conversion of files made for different print conditions no longer
  keeps the output intent and the PDF/X or PDF/A claim of the first file, where that file has an
  intent with `/S /GTS_PDFX`. The warnings `pdf.output_intent` and `conform.dropped` say so, and
  the colours keep their numbers. With `-dPDFACompatibilityPolicy=1` or `=2` under `-dPDFX` or
  `-dPDFA` such a join can now end with code 1 (`pdfx.cannot_conform`,
  `pdfa.cannot_conform`), where Ghostscript exits with 0. A definition file that sets
  `/OutputIntents` states the condition of the joined file.
- With `-sColorConversionStrategy=CMYK` or `RGB`, a definition file or `-c` whose output intent
  names another profile than the one the colours went to now gets a `pdf.output_intent` line.
  The intent is still written, as asked. At `=RGB` an RGB intent is judged only beside
  `-sOutputICCProfile`.
- The `pdf.by_standard` line on colours written in DeviceN under overprint no longer gives a
  number and no longer comes again for each file of `%d` from one input; in a join it names the
  first input and the number of the others. A line on the print condition of an input listed
  twice comes once.
- An image with a side longer than 8.4 million pixels, or a corner as far from the page, is
  painted where its matrix puts it, without the filter of `/Interpolate`, and the page
  reports `pdf.by_standard`. Inside a Type 3 glyph nothing changes. Before, the page could stay white there without a message.
  Ghostscript cuts such an image and draws it elsewhere or not at all.
- An image drawn by the filter of `/Interpolate true` that fills a tiling pattern cell along
  the device axes no longer leaves bare pixels between the cells where the step is not a
  whole number of pixels. Ghostscript leaves them bare at `TilingType` 2 in a cell whose
  resources name transparency.
- The decoded rows of a DCT or CCITT image that is read whole to undo its `/Matte` now count
  against `limits.memory`: a page where they do not fit stops at the `memory` limit.
- `pdfwrite -sColorConversionStrategy=CMYK` did not always keep what covers under overprint mode 1
  where a form is called in several colours or a stream that no page shows is involved: zeros of the
  converted colour let the colour beneath show through, without a message. Such a stream could also
  show a form it shares with the page in the page's colour. A pattern or a glyph that nothing paints,
  and whose conversion would lose the rule, now stays as written, with `transform.uncalled`.
- In the same conversion with `-dBlackText`, the paint after a black text could lose what covers in
  the same way. Where such a colour cannot be given back in a form that inherits it, the run now stops
  with `transform.not_ready`.
- With `-dOverrideICC` in the same conversion, an ICC-based CMYK space in an appearance or a form
  that the page does not show could stay in its profile or lose what covers under overprint mode 1,
  without a message. It is now written as DeviceCMYK with the same numbers, and the rule is kept.
- A form that sets colour values in the colour space of its callers, which call it in different
  spaces, stops the CMYK conversion with `transform.context` where they would need it written
  differently, as `=Gray` and `=RGB` do. Until now it was written with the values of one of them.
  With `-dOverrideICC` it also stops for a form called in an ICC-based CMYK space and in DeviceCMYK,
  both under overprint mode 1: until now the ink beneath could be lost in the second.
  Ghostscript gives each call its own colour.
- The colour conversion reports what the decoder of an image repaired or read its own way
  (`pdf.gs_repair`, `pdf.image`, `pdf.by_standard`), with the image. Until now an image with a cut
  JPEG scan was converted without a message. Data the engine cannot decode as Ghostscript does, such as
  a damaged CCITT row under `/DamagedRowsBeforeError`, stop the run with `transform.not_ready`;
  `-difPDFKeepUnconverted=true` leaves the image as written.
- A CalCMYK space, or an `Indexed` or `Pattern` space over it or over a Device space (with
  `-dOverrideICC` an ICC-based CMYK space too), under a `/Default*` space in a stream that no page
  shows stays as written in the CMYK conversion, with `transform.uncalled`. Until now it was left so
  without a message.
- A re-encoded JPEG 2000 image whose colour space stands under `/CS`, without `/ColorSpace`, keeps
  that space and its `/Decode`. Until now it got a Device space by the number of its components, and
  its colours changed.
- Where pages are drawn, a damaged ICC profile (cut off, or with a tag table that points outside
  it or to nothing) is no longer read in silence. The warning says what is wrong and that the
  colours may come from the table of another rendering intent: `pdf.content` for an ICCBased
  profile of the file, the new code `render.profile` for a profile of the options (output,
  DeviceCMYK, DeviceRGB, DeviceGray, proof, or the output profile of an object kind), once for
  each page. The colours are as before, those of Ghostscript.
- A page is composed also where its only transparency stands after a missing entry of
  `/XObject`, `/Pattern` or `/Font`, or in the resources of a form, a tiling pattern cell or
  a Type 3 font: an alpha below 1, a soft mask, an image with `/SMask`, a group with
  `/I true` or `/K true`. On the CMYK and separation devices it was painted opaque, without
  a message, as Ghostscript paints it. On the RGB devices, where a page is drawn as in
  print, an isolated or knockout group with overprint was painted as opaque content too.
- In a knockout group, the stroke of `B`, `B*`, `b`, `b*` and of text in modes 2 and 6 with
  `op` and `OP` true and `CA` equal to `ca` no longer removes the fill of its own operator:
  the two are one object, as in a plain group (ISO 32000-2, 11.7.4.4). Ghostscript paints
  such a fill without overprint in a group with `/K true` and in the text group of
  `/TK true`, and loses it under the stroke.
- Text in a CID-keyed CFF font with matrices in its inner dictionaries is drawn with the
  product of each inner matrix and the top one, as Ghostscript draws it. A font with a
  matrix in only some of the inner dictionaries and none in the top one is no longer
  refused: the glyphs of an inner dictionary without one have the default matrix, with a
  `pdf.by_standard` note where Ghostscript draws none of them. A glyph whose matrix has no
  inverse is left out alone, with a `pdf.content` note; `-dNoOutputFonts` leaves it out of the
  written file too, without a note.
- `-dNoOutputFonts` writes accurate outlines for a CID-keyed CFF font with matrices in its
  inner dictionaries and none in the top one.
- A CID font with a broken `/W` is spaced by the groups of `/W` before the first broken one
  and by `/DW` for the other CIDs, no longer by the widths of the font program.
- A page with very many changes of font is no longer refused for them: the limit
  `font_sizes` counts the changes of size of each font, so fonts shown in turn at fixed sizes
  no longer use it up, and it is 1,048,576, up from 65,536.
- Text under a text matrix or a CTM without an inverse draws nothing, and as a clip it lets
  nothing through. Text at size 0 or with `Tz 0` still neither draws nor clips.
- A Type 3 font whose `/Differences` names a code twice, or gives names before the first
  code, shows the glyphs that Ghostscript shows. A code given as a real number is read as
  before, now with a `pdf.content` note. The text of the appearances that the engine makes
  itself reads `/Differences` by the same rule, for every kind of simple font.
- `ifpdf info` and rendering: a small file whose forms use the same colour spaces, with
  other meanings for the names inside them, no longer makes memory grow with every form. A
  space is read once for each meaning and counts toward the 256 MiB that the run of a page
  may hold; past them the page ends with `pdf.limit`.
- `ifpdf info`: thousands of inline images over colour spaces of `/ColorSpace` resources
  that differ only at their end no longer take many seconds. Past 16,777,216 steps of
  comparison the further ink definitions are not listed, with the note `info.limit`.
- Messages: a control character in the name or URL of an external file, or in the version
  of the header, is written as `#` and two hexadecimal digits, and a name or URL of an
  external file longer than 1,024 bytes is cut and followed by its length.
- A conversion by `-sColorConversionStrategy` no longer refuses a file for an object that no
  page shows, such as the rollover of a button. What it cannot convert there stays as
  written, with what it draws, and is named by `transform.uncalled`. The run still stops there
  only at the limits of work and memory, or where what such an object shares with other content
  cannot be kept apart. The black paint keys leave such an appearance as written.
- A conversion by `-sColorConversionStrategy` no longer ends with exit code 0 where a page paints
  a pattern, a Type 3 font, a printed appearance or an alternate image for printing that cannot
  be read and that it cannot convert, also in a layer that is off: the run stops with
  `transform.not_ready` now, and so it does for what such an object paints in turn. The same
  holds for an image without data that a soft mask draws too, also where the page draws it only
  through a pattern, a glyph, a form or an appearance without `/Resources`: whether the run
  stopped depended on the order of the objects and on what else the page names. In such a place
  an image that has an alternate for printing is converted too, and a form that cannot be read
  stops the run. `-difPDFKeepUnconverted=true` leaves such an object as written, with a warning.
- A conversion by a damaged ICC profile is no longer silent: `pdf.content` names the damaged
  ICCBased profiles of the file that it read, one that does not open included, and
  `render.profile` a damaged profile of the options, once a run. The colours are as before.
- A damaged device link of `-sDeviceLinkProfile` gives one `render.profile` a run. The
  plates are as before.
- An annotation that does not print and stays on a flattened page was empty, without a message,
  where its appearance took a name from the page through two references, through its own
  `/Resources` that is null or undefined, or through a form, a pattern or a Type 3 glyph inside
  it.
- Under `-dPDFX` an object that nothing reaches no longer refuses the file under
  `-dPDFACompatibilityPolicy=1` and `=2`, or drops its claim under policy 0. So a file with a
  PDF/X-3:2003 claim whose transparent pages were flattened is converted and keeps the claim.
- `pdfwrite` with a `-sPageList` of the first input that goes back (`3,even:4-` on three pages:
  pages 3, 2) keeps the form fields, links, bookmarks, destination names and structure of the
  page taken later.
- With a list that takes a page again (`1-3,5-` on three pages: pages 1, 2, 3, 3) the second
  of the two has annotations and form fields of its own, the fields under new names
  (`two_2`, `pdfwrite.join_fields`), and keeps its page label; links of other pages lead to
  the first. It came without its widgets and with links to other pages that had no
  destination. What the copies take is bounded as in a join (`pdf.limit`).
- Such lists are no longer refused for files that are copied whole: with an annotation without
  `/Subtype`, a stream with data in an external file, `/NeedsRendering`, a page written
  directly in `/Kids` or a page label tree that does not read (`pdfwrite.tree`). Under an
  annotation switch, form widgets on the pages taken later no longer stop the run
  (`switch.unsupported`).
- An inline image with a filter whose `EI` is glued to an operator without operands (`EIQ`) is
  drawn, and that operator runs, as in Ghostscript, with a `pdf.gs_repair` note. Unlike in
  Ghostscript, `EI` glued to an operator that takes operands (`EIrg`, `EIw`) is still not read,
  nor is `EIQ` after some coded data without their end where `/L` or `/Length` does not give the
  place (`docs/guide/compatibility.md`).
- Conversions read `EIQ` too: `-dBlackVector` left the colours after such an image as they
  were, and downsampling could delete the content after it, the next image included. A page with
  `EIQ`, which `-dBlackVector` (after an image without a filter), colour conversion or
  downsampling could refuse, is now converted. The checks of PDF/A and PDF/X report `EIQ` as an
  unknown operator.
- `-dBlackVector` and the other edits of page content no longer refuse a change beside an inline
  image or a string that begins in one part of `/Contents` and ends in a later one. So lowering
  a PDF 2.0 file also converts the UTF-8 text of a marked-content sequence in such a part.
- `ifpdf info` gives `info.content_lost`, and drawing counts an object left out
  (`render.omitted`, reason `truncated`), for a form that is cut inside a hidden section of its
  own and for content whose compressed data ends before its last block.
- `-dPDFA=1` no longer writes the claim over a `/BM` array such as `[]` or `[/Normal]`: the
  file is written with the name of the mode a reader takes, `/Normal` for an empty array.
- `-dPDFA=2` and `=3` no longer write the claim over transparency in an appearance that is
  not shown, or of an annotation that a layer hides. A file with such transparency and
  neither a PDF/A output intent nor a `/CS` in the page group gets no claim, and with
  `-dPDFACompatibilityPolicy=1` or `=2` no file is written (`pdfa.cannot_conform`).
- `-dPDFA` no longer ends with `conform.writer` and no file for a malformed hexadecimal
  string in content data (6.1.6): where the string stays in the output, the file is written
  without the claim, or refused under `-dPDFACompatibilityPolicy=1` and `=2`.
- `-dPDFA` no longer ends with `conform.writer` for an input whose XMP holds a PDF/A
  identification under another prefix than `pdfaid`: the new claim takes its place. Where
  the packet uses `pdfaid` for another namespace that cannot do without it, the file is
  written without the claim or refused (6.6.4-4, in PDF/A-1 6.7.11-4).
- `-dPDFA=2` and `=3` no longer end with `conform.writer` for a header such as `%PDF-1.9`:
  a file of a version 1.n with n above 7, in the header or in `/Version` of the catalog, is
  written as PDF 1.7, reported with `pdfa.fixed: version`.
- The error `conform.writer` for an output that does not conform names the first rule that
  is violated or not checked.
- `-dPDFA` on a file with many halftones to mend, each in its own graphics state, no longer
  takes time that grows with the square of their number.
- `-dNoOutputFonts` cut off parts of a `d0` glyph of a Type 3 font, without a message:
  what a form of the glyph draws (text, filled or stroked, a glyph of another Type 3 font,
  a shading painted by `sh`), and an `sh` of the glyph itself whose shading `/BBox` is
  written as a reference. Such glyphs are no longer cut off.
- `-dNoOutputFonts` decoded the images, font programs and ICC profiles of the file in
  search of text. That search no longer reads them: in two measured files the peak memory
  fell from 5.5 GB and 3.5 GB to under 0.3 GB.
- A colour painted in a soft mask is no longer lost where the `/DefaultRGB` it is under is a
  broken CalRGB: it is drawn as without that default space, with a `pdf.gs_repair` note. So is a
  colour the mask inherits from the page under a broken CalGray or CalRGB default space.
- A type 4 function with a number of more than 16 characters, with a leading `+` or with an
  integer beyond 32 bits is read by its value (ISO 32000-2, 7.10.5.2, 7.3.3), with a
  `pdf.by_standard` note. Before, it was read as Ghostscript reads it: cut, wrapped, or the
  object was not drawn.
- Without anti-aliasing a round dot thinner than a pixel, but not of width 0, under `/SA true`
  no longer vanishes, nor does a dotted line of such dots. On the right or bottom edge of its
  clip or of the page it still leaves nothing, as in Ghostscript.
- A fill or a clip without width or height paints the pixels it touches wherever it lies. On a
  whole pixel coordinate it could paint nothing, as in Ghostscript.
- A page whose height is a whole number of pixels and a half has the row at its top painted. It
  stayed white, as in Ghostscript.
- A field or a `FreeText` without `/AP` whose text begins with a byte order mark could show
  wrong characters in a `/DA` font that is not embedded: a `/TrueType` font without
  `/Encoding`, a font whose `/Encoding` is a name the standard does not have, and Symbol or
  ZapfDingbats whose `/Flags` say they are not symbolic.
- Overlapping glyphs of one show filled or stroked with a tiling pattern at `/TK false` now
  build up under transparency, as separate objects (ISO 32000-2, 9.3.8). The pattern cell is
  painted again for the further layers of overlap, so such a page takes longer. Ghostscript
  paints a stroke, and any show under a soft mask, once.
- Some damaged and hostile files no longer end the program or hang it: in a colour conversion, a
  mesh shading of type 5 whose row is longer than its data; everywhere, functions of type 3 that
  share their subfunctions again and again; under `-dPDFA`, chains of actions that share their
  `/Next` lists, and XMP with a value type whose name has very many words.
- Small damaged or hostile images, type 4 functions and ICC profiles that could take very much
  memory or time now end in a message or are read within the limits.
- A `DeviceN` space of more than 8 colourants that a page sets again and again is no longer
  read through name by name at each setting of the space when the page is rendered.
- Damaged or hostile pages that make the engine go through one long list or dictionary again for
  each font, graphics state, image, form or pattern no longer exhaust the memory or run for
  hours: they are read within the limits or refused with a clear message. The same holds for the
  numbers of CalRGB and CalGray colour spaces and the members of a colour space array.
- `txtwrite` gives the text of a page with very many glyphs of a Type 3 font that has its
  `/Encoding` in its own dictionary. Before, it ended with `pdf.limit`.
- In a CID-keyed CFF font program with more than 256 Font DICTs, glyphs that need their Font
  DICT, for example those drawn by its local subroutines, are drawn. Before, they were lost
  without a message. Ghostscript draws no text of such a font.
- Some small damaged or hostile files no longer cost time or memory far out of proportion to
  their size: in opening a damaged file, in page selection and joining, in reading output
  intents and their profiles, and in collecting warnings.
- `-dPDFX` on a damaged file ends within the limits.
- `-dPDFX=4` finds breaches of the DeviceN mixing hints and process colour rules behind
  indirect values.
- `-dPDFX` removes annotations also where `/Annots` is a reference to a reference.
- `pdfwrite` with an older PDF version, with flattening of transparency or with downsampling of
  images takes much less memory on files whose pages share resources, annotations, content or
  images; what still multiplies has a limit (`docs/guide/limits.md`).
- Downsampling no longer stops with `transform.image_inline` when inline images change in two
  parts of the `/Contents` of one page, or in a part that an earlier page shares.
- Downsampling reports inline images as kept where the new content of all streams together is
  over the file limit; it counted them as changed though nothing was written.
- In a join, a page whose `/Resources` leads through a chain of references to null or to a
  missing object keeps the resources of its ancestor, as it does when it is read. So does a
  page that stands in the page tree more than once, in every `pdfwrite` output: before, such a
  page could be drawn with the resources of its other place.
- Documents with deep page trees, shared layer lists or annotations that share their boxes
  are processed with less processor time, and joins with shared layer lists also with less
  memory. Some joins of files that refer to one shared list of `/RBGroups` very many times
  were refused and are now written.
- Converting the colours of a damaged file stays within the memory limit and ends with
  `pdf.limit` where it is passed.
- `pdfwrite` reads the `/Default*` colour spaces, output intents, JPEG 2000 images and
  functions that pages and draws share once, not again for each use.
- Pages that differ only in a colour space with another name beginning with `/Default` no
  longer count as different: an appearance that no page shows and that they share is
  converted, not kept as written.
- The default colour spaces of a page count also where another entry of its `/ColorSpace` cannot
  be read: such an appearance stays as written and is named where they differ.
- Conversions that draw, flatten or remove annotations take less memory on documents whose
  pages share much of their content, resources or annotations, and what an edit keeps or walks
  for such a document is bounded: past a limit the conversion fails instead of going on.
- `-dPDFA` of a damaged file ends within the limits in more cases. A page past the new
  bounds is not checked to the end, so the file does not get the PDF/A claim; a removal of
  annotations past its bound is refused.
- `-dPDFA`: a file with many layer configurations over one `/Order` no longer leaves the
  rules after the layer rules unchecked.
- Removing the PDF/A claim no longer damages the XMP packet when one claim property lies
  inside another.
- `-dNoOutputFonts` takes less memory where pages share their resources.
- `-dNoOutputFonts` lost text and ended with exit code 0 where the `/Resources` of a page or a
  form, or the `/XObject` in it, is a reference to an object that is itself only a reference;
  where `/XObject` refers to `null`; and where `/Resources` is `null` or refers to it, so that a
  page inherits its resources and a form uses those of the page. Where `/XObject` refers to a
  missing object, the file was refused with `transform.text_not_ready`. The text is now turned
  into outlines.
- `-dNoOutputFonts` now warns with `transform.text_substituted`, naming the font and the reason,
  when it turns text in a font whose embedded program is not read into the outlines of a
  substitute.
- Colour conversion and black text and vector: a damaged file that uses large objects very
  many times, or calls forms in a chain that doubles at each step, could run for hours or
  run out of memory. Far less is read again at each use now, and more of what is still
  repeated counts against the limits of work and memory (`pdf.limit`).
- Colour conversion: where pages draw one content stream and a named colour space or a
  `/Default*` space differs between them, its colours could be converted for one page and
  come out wrong on the other. Where the stream would have to differ for them, the run
  stops with `transform.context` now; with `-difPDFKeepUnconverted=true` the stream is
  left as written, with a warning. Ghostscript gives each page its own colour (measured at
  `-sColorConversionStrategy=CMYK`, 10.08.0).
- Colour conversion: a Type 3 font written directly in the `/Font` resources of a page,
  with `/Resources` of its own, had a colour space or shading name that also stands in the
  page's resources looked up there, so a glyph could change its colour and the page's
  space could be rewritten in place of the font's. The glyphs of such a font that no page
  shows, left as written before, are converted now.
- Colour conversion, also of spot colours (`-dPreserveSeparation=false`,
  `-dPreserveDeviceN=false`), and black text and vector: an operator with more operands
  than it takes, such as `9 1 0 0 rg`, could be passed over, or its numbers converted
  without its colour space. Its last operands count everywhere now, as on the page.
- Colour conversion: a new colour space in a form that no page shows could get a name that
  the form's `/Resources` already had, so an object was painted in the wrong space.
- Colour conversion of shadings: a sharp colour step set by a function inside another
  function could come out soft. The `/Bounds` of the converted function has it now.
- `-sColorConversionStrategy=CMYK` under overprint mode 1: a colour set, or restored by
  `Q`, inside an open path could be written so that its zeros left what lies beneath
  showing where the source covers it. It covers it now.
- Colour conversion: a `/DefaultGray`, `/DefaultRGB` or `/DefaultCMYK` space was passed
  over where another entry of the same `/ColorSpace` resources cannot be read; it counts
  now.
- Black text and vector: a form that the page calls and does not show, called with the
  same numbers in two colour spaces, got the edit of its first call for both. The run
  stops with `transform.context` now, as for a form that shows.
- A damaged or hostile page whose tint functions share one long array is now held by the item
  limit and, past it, refused with `pdf.limit`. A second key of one function over the same
  array (`/C0` and `/C1`) counts too. This covers colour spaces that `cs`, `CS` or an
  annotation's `/DA` sets, not a space that only an image names.
- Colour conversion of images no longer takes up to several times longer for some lengths
  of the command line or the environment. The output is the same.

#### ifpdf-color

- A sampled (type 0) function whose Flate data has a PNG predictor and more than 65,536
  rows is read.
- `page_group_composes` and `page_group_dependence` answer as the painting does for a page
  group whose ICC profile gives no group space, and for CalCMYK beside a `/DefaultCMYK`.
- A fill or a tint of an ICCBased space of one or four components whose profile cannot be
  used is clamped to its `/Range` also where it becomes black ink or gray by a formula.
  Ghostscript ignores the `/Range` there.
- An Indexed colour over an ICCBased space whose Lab `/Alternate` stands in takes L* from
  the range of the base, not from 0 to 100.
- An Indexed colour over a Lab base whose `/Range` pair of a* or b* is reversed reads the
  table bytes of that component into -128 to 127 with every white point, as it did with
  D50 and as Ghostscript does.
- A sampled function (type 0) with a `/Domain` or `/Encode` so wide, about 1e38, that the
  position in its table overflowed is now evaluated. Before, a wide `/Domain` painted
  nothing with `/Order` 3 and the last sample over most of the axis with `/Order` 1.
- `Notes::warnings` of a `Converter` holds `pdf.content` for a damaged ICCBased profile and
  `render.profile` for a damaged profile of `Options`, the latter once for each converter.

#### ifpdf-conform

- The error `conform.writer` for an output that does not conform names the first rule that
  is violated or not checked.

#### ifpdf-content

- The memory and time of `plan_pages` and `taken_names` no longer grow with the pages times
  the size of a resource dictionary that they share: its names are read once.
- `plan_pages` and `taken_names` over several pages that share one `/Contents`, but give a
  colour space name of its inline images different spaces, now answer for each page as for
  that page alone. Before, the reading of the first page served the others, so an isolation
  or a name in use could be wrong.
- `plan_pages` and `taken_names` list a name used behind a chain of references, so an
  overlay does not take it.
- `edit::annots` follows chains of references in `/Annots`, `/Popup`, `/Fields`, `/Kids`
  and `/CO` when it removes annotations.
- The time of a page no longer grows with the square of its size on content built for that: many
  missing resource names beside a large resource dictionary in the page object, many `gs`
  operators with a long `/BM` array, many `sh` operators under many clips.
- An inline image with a boundary of the `/Contents` parts between the tokens of its dictionary,
  or before `ID`, is drawn (ISO 32000-2, Table 31), as in Ghostscript. It was left out. One with
  the boundary inside a string of the dictionary, right after `ID` or inside its data stays left
  out.
- The data of an inline image with a filter end where `/L` or `/Length` says, if an `EI` stands
  there (ISO 32000-2, 8.9.7); an `EI` inside the data no longer cuts them. Without a length that
  holds they end at the first `EI`, as before.
- A fill or stroke left without its pattern by a shading pattern whose colour space is of an
  unknown family or has a broken CalRGB or CalGray process space has an omission record, and the
  records of the paints a refused shading pattern leaves out name a clause.
- An integer beyond 64 bits that is itself an operand in a content stream no longer stops an
  edit of that stream.
- A CalCMYK colour, of a group or of an object, takes the `/DefaultCMYK` of the page, as
  DeviceCMYK does (ISO 32000-2, 8.6.5.1, 8.6.5.6).
- A spot ink no longer goes to a process plate where a form that inherits two tiling patterns is
  painted again and the cell of one begins with the colour of another caller. That painting was
  passed over when the plates of the page were looked for, so its spot had none and was drawn
  through its alternate space.
- The data of a filtered inline image end at the end-of-data code of the first filter
  (ISO 32000-2, 8.9.7, 7.3.8.2). A valid image is no longer cut at an `EI` inside its coded
  data, or read past an `EI` that stands right after them, with the rest run as operators.
- A RunLength, LZW or ASCII85 image with bytes between its end-of-data code and `EI` is drawn,
  with a `pdf.gs_repair` note. It was left out.
- Content editing ends an inline image where rendering does. A `pdfwrite` colour conversion no
  longer stops with `edit.argument` on images where the two differed.
- A null value in the dictionary of an image XObject, `/Mask`, `/SMask` or inline image is an
  absent key (ISO 32000-2, 7.3.7), in rendering, editing and conversion. Valid images with such
  a key were read wrongly or not drawn.
- The runs of one `Interpreter` read the header of an ICC profile once; each page is charged
  as if it had read it.
- Page content edits no longer copy the resource names of a `/Contents` that several pages
  share once for each of these pages.
- `Paint::omitted` gives the bounds of a text paint where the font descriptor, its
  `/FontBBox` or the numbers of it are references, as in most files. Before, `bounds` was
  `None` there. The repair records of `ifpdf-render` for text (`Repaired::bounds`) have their
  bounds in the same files.
- `Interpreter::image` refused an image XObject whose colour space is `/G`, `/RGB` or `/CMYK`,
  short names that only an inline image may have (ISO 32000-2, 8.9.7). It reads them as a page
  does. So such an image is converted below 1.5 (16 bits, JPEG 2000, JBIG2), with
  `pdf.gs_repair`, and by a colour conversion where no page draws it.
- `edit::scan` and the other edit calls count the colour spaces of inline images by the
  steps of the call, and the decompression budget counts the work of a decode that gave less
  than it took. A hostile file ends with `pdf.limit` where it took seconds or minutes. An
  annotation edit counts these colour spaces for each appearance apart, and past the steps
  takes them as spaces that do not parse.
- `annots.xfa` is given where `/XFA` is one stream.
- The repairs of a painted object also name operands dropped for their number of elements, and
  a string that ends inside a code of its composite font (reason `operands`).
- Edits of documents whose pages share much of their content, resources or annotations take less
  memory, and one that passes `Limits::held` or `Limits::work` ends with `pdf.limit`.
- An edit through `edit::Rewrite` no longer fails for a page it does not touch that cannot be read.
- A glyph procedure that stands in two Type 3 fonts is edited with the resources of both.

#### ifpdf-cos

- The total decompression budget (`Work`) also counts what a stream that breaks off or passes
  a limit had unpacked; before, it cost nothing.
- With `RepairKind::Xref`, a `/Root` dictionary that has `/Pages` but no `/Type /Catalog` no
  longer starts a rebuild of the cross-reference table.

#### ifpdf-downsample

- Inline images inside path construction are downsampled. One with a boundary of the `/Contents`
  parts inside it stops the run by name if it would change (`transform.image_kept`); before,
  both were left as written without a message.
- A downsampled image XObject, `/Mask` or `/SMask` that had abbreviations of inline images (`/W`,
  `/H`, `/BPC`, `/DP`) is written with the full names alone. The old values stayed beside the new
  ones, and Ghostscript, which takes the abbreviation, drew the file wrong.
- `/SMaskInData` by a reference or as a real number keeps the image from downsampling, as an
  integer does.
- The keys of an external file go when the downsampled data are written.

#### ifpdf-flatten

- The `/DeviceN` image of a flattened page with spot inks shows them in a viewer without those
  inks by the tint curve of their own space. Before, each tint was a straight share of the solid,
  up to 25 levels of 255 off for a Lab alternate and 63 for an exponent of 2.
- A page with a JPEG 2000 image whose `/SMaskInData` is negative counted as opaque and was not
  flattened.
- An annotation that stays on a flattened page (one that does not print) was empty where its
  appearance took a name from the page through two references, through its own `/Resources` that is
  null or undefined, or through a form, a pattern or a Type 3 glyph inside it. The streams read for
  these names are bounded per document, at four times `Limits::content.decoded` (1 GiB by default);
  beyond it the flattening stops with `flatten.limit`.

#### ifpdf-font

- The advance widths of a CID-keyed CFF program whose font matrix is in the FDArray are no
  longer 1,000 times too large. The PDF/X and PDF/A checks compare the widths of such fonts
  again.
- `embed::prepare` passes over an item of `/Annots` that is null or refers to no object;
  before, it refused the document.

#### ifpdf-geometry

- `PageGeometry::new` no longer slows down with the depth of coloured tiling patterns one
  inside another: 500 such cells with 20,000 rectangles in a `DeviceN` of 32 inks took
  11.6 s, now 0.01 s. What it answers is unchanged.
- `PageGeometry` places the text of a `FreeText` without `/AP` as the render does; it
  stood one line off.
- `PageGeometry::new` gives no objects for the glyphs of a Type 3 font shown in the text
  rendering modes 3 and 7, which are not rendered (ISO 32000-2, 9.3.6): `ink` and `edges` no
  longer give text that is not on the page, and the inks of such glyphs no longer count in a
  pattern cell.
- A marked-content sequence that a tiling pattern cell or a `d1` glyph leaves open ends with
  its stream (ISO 32000-2, 14.6.1). What is painted after it no longer stands under its layer
  or its tag.
- The time of `PageGeometry::new` no longer grows with the length of an ink name times the
  number of paints and coloured patterns, and such a page takes less memory.
- `piece_info`: `TreeLimits::data` counts the work of a decode that gave less than it took.
  Four `/PieceInfo` streams of more than 16 MiB each use up the default 64 MiB, and those
  behind them give `geometry.tree_cut`.
- A page whose coloured pattern cells are read again and again for the patterns painted
  with them ends with `geometry.limit` once the inks, links and cells read pass
  `Limits::points`.
- Measuring a page of a damaged file (page geometry, and the visible text of `ifpdf-text`)
  stays within the limits in more cases, and ends with `geometry.limit` where they are
  passed.
- `PageGeometry::ink` and `PageGeometry::edges`: a stroke's path or a thin line along an edge
  of a clip that is not an upright rectangle, or through a corner of it, gives the part inside
  the clip. A path that the reading of its numbers in single precision puts off the edge is
  judged where it then lies, and far from the origin, the sooner the finer the tolerance, some
  thin lines still come out wrong.
- The outline of a stroke with butt or square ends keeps the tolerance where a curve or a dash
  is cut too, where a wide pen could go several times farther. Where it cannot,
  `Hit::tolerance` tells how far it may lie. A pen wider than its curve is long, and the tip of
  a mitre joint between curves, can still go farther than told.
- The outline of a pen wider than the turn of its curve no longer has false holes along the
  inside of the turn. At a page's finest tolerance a round pen on a very tight arc can still
  keep a narrow slit.
- The outline of a stroke no longer runs in and back along a joint between neighbouring parts
  of its path.
- `edges` gives a line of width 0 that lies along a side of a rectangular clip. It could be lost
  to rounding.
- `edges`, strokes as outlines: each chord of a curve under a dash now takes one unit of the
  query's budget, in a gap too. A query over very many dashed curves gives up where it ran on
  past its budget; the outlines are the same.

#### ifpdf-image

- `/W`, `/H` and `/BPC` of an `/SMask` are read where the full name is absent; the image was left
  out. Every abbreviation read in a `/Mask` (`pdf.image`) or an `/SMask` (`pdf.content`) has a
  note.

#### ifpdf-info

- `inks`, `screening`, `layer_inks` and `color_spaces` take the colour of a JPEG 2000 image
  without `/ColorSpace` from its data, with the `/DefaultGray`, `/DefaultRGB` or
  `/DefaultCMYK` in place of a device space. `images` still gives such an image no space,
  and a profile inside its data is not in `profiles`. Before, the image gave no ink and no
  colour space.
- `file.bytes` and `file.sha256` are those of the file as given, bytes before `%PDF-` included.
  Before, the bytes before the header were left out.
- An annotation without a usable `/Subtype` no longer fails the page, nor is it counted in
  `annotations` under an empty name; a note names it, printed or not.
- `painted` of an ink that only a shading pattern without an object of its own paints is no
  longer `null` where the form that paints it repeats.
- `info_cancellable` and `info_request` answer a cancel while the file is hashed.
- A repair of the document that a page repeats with the same text is noted once.
- `Data::inks` (`painted`), `Data::layer_inks`, `Data::screening` and `inks_with` name the inks that
  a page paints in a transparency group of another colour space, under a blend mode such as
  Difference, or in a form painted again under other overprint, another colour, group or profile.
- A Separation whose name is `None` only up to a zero byte now counts for the four process inks in
  these lists; before, it counted for no ink.
- `Data::profiles` has the second profile where one form is painted under two ICCBased colours.
- An inline image whose colour space is a resource with many names costs no more at every painting
  than an image XObject.
- Ink values no longer compare a long spot name byte by byte at each painting.
- `painted`, `screening` and `layer_inks` compare an ICCBased CMYK colour with the profile of
  the first output intent with `/S /GTS_PDFX`, else of the first intent. Until now the first
  intent of the list served, so these inks could differ from the plates of a PDF/X file.

#### ifpdf-inks

- The walk and the conversion see colorant names, family names, names arrays and
  `/Subtype` given by reference, as the renderer reads them. Before, such inks were left
  out, and converting them changed nothing without a warning.
- A process component of an NChannel is left out of a names array, `/Colorants` or
  `/MixingHints` shared with other spaces only if every space that reads that place has it
  as a component. Before, an ink of a plain DeviceN sharing the array could be lost, and its
  plate stayed without a warning.
- A component named in `/MixingHints`, or by a `/Colorants` entry given by reference, is no
  longer counted as a spot ink.
- A space with byte 0 in a name beside the converted one no longer stops the plan with
  `inks.malformed`. `apply` still refuses, with `pdf.malformed` and the document unchanged,
  to rewrite an object that keeps such a name.
- Spot ink conversion of a DeviceN image over an ICCBased alternate whose `/Range` is not
  [0 1] writes the pairs of the `/Range` as `/Decode`. Before, it left the key out, and the
  converted image had other colours in Ghostscript, which reads such an image as [0 1].
- Spot ink conversion no longer panics on an image, or an Indexed space, over an ICCBased or Lab
  alternate with a reversed `/Range`, such as [1 0 0 1 0 1]. Its values are clamped in the order
  of the rendering, and a shading over a pair with an end in [0 1] no longer loses its colours.
- Spot ink conversion reads the `/Range` of an ICCBased alternate that stays in the converted page
  as the rendering reads that of a fill, so images and shadings keep their colours: a `/Range` or
  its numbers given by reference, one that is not 2·N numbers (read as absent), one with more, and
  one wider than the profile, such as [0 255]. The numbers of a Lab alternate are read by
  reference too. An alternate with the output profile still becomes DeviceCMYK, without its
  `/Range`.
- A Separation image, and an Indexed space over the ink, converted over such an alternate whose
  `/Range` is not [0 1] keep their colours: the entries of the new Indexed table are written on the
  scale of the profile. Before, they were scaled to the `/Range`.
- Spot ink conversion of images and shadings over an ICCBased alternate with a Lab profile and no
  `/Range`, or a wrong one, no longer comes out almost black: the Lab range of the profile stands.
- Where a document has very many different profiles with such a `/Range`, or Lab ones (over about 50
  large ones), the ink conversion reads the rest by the `/Range` as it is written, as it did before,
  or by the Lab range where a Lab profile has no `/Range`.
- A number written as an indirect reference is read as the number in the arrays and single
  values the ink conversion reads, `/Decode`, `/Domain`, `/Range`, `/C0` and `/N` among them.
  Before, the converted colour could be wrong, a fill over the output profile could give a
  false `inks.convert_not_cmyk`, and a `/Domain` or `/FunctionType` of a function written so
  was refused with `inks.malformed`.
- An image XObject with the abbreviated keys `/CS`, `/BPC`, `/W`, `/H` or `/D` is converted by
  them, and the converted image has the full names. A `/SMask` with `/Matte` reached through
  two or more references is refused with `inks.convert_unsupported`, as through one.
- The `/Range` of an ICC-based alternate equal to the output profile clamps the converted
  colour, as the engine renders the source: fills, images, shadings, inherited colours and
  overprint. Not where the caller gives a map of alternates.
- An ICC-based alternate whose profile does not open, with an `/Alternate` that is not a
  Device space, is read by that `/Alternate` also where the profile's header says RGB. Past
  the budget of the colour conversion a profile is read as one that opens, with an
  `info.limit` warning that counts such profiles.
- Without a colour target and without a map of alternates, the ink of an NChannel space that
  is its only component is converted by its own `/Colorants` entry, a Separation, as the engine
  renders it (ISO 32000-2, 8.6.6.5); beside other components, an entry over the output profile
  without a clamping `/Range` is mixed in as one over DeviceCMYK. The text of
  `inks.convert_nchannel` has changed.
- An ink that `/DeviceColorant` names by a reference to a string is in the plan, as one named
  directly.
- Spot ink conversion reads the table of an Indexed colour over an ICCBased space with a
  Lab `/Alternate` by the same ranges as rendering does.
- A converted DeviceN image whose data is shorter than its size says no longer gets the
  missing samples written as zeros, which painted over the backdrop: it keeps the whole rows
  it has, and the rest stays undrawn.
- A conversion reads an array or number that a function takes by reference once, not anew
  for every function that names it.
- Replacing spot inks keeps to its memory and work limits also where many pages, fonts or images
  share large objects.
- Two kinds of broken input that the renderer does not draw are now refused with
  `inks.malformed` instead of being converted: an NChannel space whose tint function has another
  number of inputs than the space has names, and a shading with more functions than its space has
  components.
- A page or form with more nested `q` than the interpreter allows (100,000) now ends in
  `pdf.limit`, also where the conversion does not run the interpreter or no page draws the form.
- A spot colour space in resources given through more than one reference is now converted
  together with the colours that use it.
- In the counts of `inks.convert_overprint_zero` and `inks.convert_paints_nothing`, a glyph
  of two Type 3 fonts with the same `/CharProcs` and `/Resources` now counts once, and so
  does in `inks.convert_not_cmyk` and `inks.convert_nchannel` a definition that two references
  lead to.
- Replacing spot inks ends within a limit also where many pages share large contents or forms, and
  where a colour space has thousands of names.
- An annotation whose appearance states are given by reference is converted like one that holds them
  directly.

#### ifpdf-model

- `Document::external_file` and `Document::external_bytes` resolve a reference in `/F` to
  an object that an edit added.
- `PageEdit::resources`, `add_resource` and `add_resources` treat a page `/Resources` that is
  `null` or a missing object as absent, so the inherited one counts (ISO 32000-2, 7.3.7,
  7.3.10); before, they refused the page.
- A read of a value no longer compares the dictionary keys of its path again, so long keys
  no longer make many reads slow.
- `Transfer::pages`: a link that reaches an annotation or a field through a chain of
  references, or by another number than `/Annots` uses, names its one copy (ISO 32000-2,
  7.3.10); before, the target could be copied a second time or lost. `Transfer::field_copy`
  takes any link to the field.
- A widget whose `/Subtype` stands behind a reference is a widget to `Transfer::pages`
  (`transfer.widget_dropped`) and `Document::remove_pages` (`edit.page_widgets`); before,
  the first carried it as an ordinary annotation and the second gave no warning.
- `Transfer::pages` and `Document::split_repeated_pages` no longer copy a value shared by
  many pages for each of them before a limit is reached; a file of under a megabyte could
  take gigabytes of memory.
- Page transfer from a form with large `/Kids`, `/Fields` or `/Annots` arrays takes time by
  the size of the file, not by its square.
- `Document::drop_null_kids` moves destinations, `/P` of annotations and article beads, and
  `/Pg` to the new object of a page, and keeps a `/Kids` array that several nodes share as
  one array where none of its items gets a new object.
- `Document::all_or_nothing` also takes back a version set by `Document::set_version`.
- `PageEdit::remove_annotation` reads a `/Subtype` given by reference.
- `Document::follow` does not read an object of more than 1,024 items again.
- `Transfer` writes a destination on a structure element, in `/Dest` or in `/D` of a GoTo
  action, as one on the page of that element (ISO 32000-2, 12.3.2.3), `null` where that page
  is not transferred, and no longer copies the element. Such a destination array given by
  reference is written in place of the reference, with at most five items after the page: a
  name or real of up to 127 bytes, an integer or `null`; anything else becomes `null`.
- A page written as a stream no longer brings the keys of a stream dictionary (ISO 32000-2,
  Table 5), such as `/Length` and `/Filter`, into the page that `Transfer` makes of it.
- An `/Intent` array that many layers share is read once for all of them, also where each refers to
  it through a chain of its own, and its items count towards the budget of the reading.
- Where `/OCProperties` is refused and optional content has no effect, a membership dictionary no
  longer gets a `pdf.by_standard` note about Ghostscript, of which the engine makes no claim
  there.
- A page whose `/Resources` leads through a chain of references to null or to a missing object
  keeps the resources of its ancestor in a transfer and after
  `Document::split_repeated_pages`, as it does when it is read. `PageTree::holds` and
  `PageTree::source` pass such an entry too.
- Deep page trees, shared layer lists, annotation boxes, signature dictionaries and
  destination names that many references lead to take less processor time and fewer
  copies.

#### ifpdf-pdfa

- Every annotation of a page is judged, shared, hidden, non-printing and pop-up ones too; an
  appearance shared by several annotations is judged for each page that lists it.
- PDF/A-2 and PDF/A-3: the fonts of hidden optional content are judged.
- A `/FontFile*` key that leads to null is no font program.
- A repeated XMP property is found (`6.6.2.1-4`, part 1: `6.7.9-1`).
- A null item of `/Annots` no longer leaves rules unchecked. A widget without a field beside
  such an item does leave the content rules unchecked.
- Equal resource lists are walked once a page, so files that ended over the step cap for
  them get a full verdict.
- Faults in two values written directly in one object get two places, and the conversion
  edits the one that the finding names.
- `convert` no longer fails with `pdf.unsupported` on a file whose object or
  cross-reference streams it tried to rewrite.
- The check judges the fonts and the initial gray of the states of printed annotations that
  are not in effect, in every part, and the initial gray of hidden layers in PDF/A-2 and -3.
  A file that conformed before can now fail.
- The check takes a null value for no entry at a second key of `/AP`, at `/AS` of a layer
  configuration, at `/F`, `/FFilter` and `/FDecodeParms` of a stream and, in PDF/A-1, at
  `/OCProperties` of the catalog.
- The check gives each font program up to 32 MiB, within its decompression limit; before,
  all font programs of a file shared 32 MiB.
- A page that the check could not read to its end leaves the font rules unchecked also when
  no font was found before that place.
- At levels A and U a `ToUnicode` CMap is read with the streams its `/UseCMap` names: a code
  that only a base maps has its text, and a forbidden value in a base is found.
- At level A the `/ActualText` of a marked-content sequence that a form, a pattern cell or
  the page leaves open no longer covers text after the end of that stream.
- `convert` no longer takes time that grows with the square of the number of halftones to
  mend, each in its own graphics state.
- The PDF/A check and conversion of a damaged file end within the limits in more cases.

#### ifpdf-pdfx

- The PDF/X check applies the JPX rules to an image whose `/Filter`, or an item of it, is a
  reference to `/JPXDecode`.
- `output_intents::edit` keeps an equal output intent whose strings are UTF-8 with its mark or
  carry a language escape; before, it replaced it.
- The conversion removes `/TR` in the graphics state of a shading pattern and leaves `/TR`
  of its soft mask.
- With `-dPDFACompatibilityPolicy=1` the message on removed annotations counts those taken out,
  not those already drawn into the image of their page.
- A date of `/Info` in UTF-16 or UTF-8 is read as a date. The conversion to PDF/X-4 writes it in
  ASCII and takes `xmp:CreateDate` from it.
- `pdfx.color.separation_consistent` compares the definitions of an ink through references, so
  equal tint functions and equal Lab or other CIE-based alternates in different objects agree.
  The step that adds colorant entries compares them in the same way.
- `convert` with the policy `Remove` or `Fail` no longer refuses a file over an image that the
  lowering of the version recompresses.
- `output_intents::edit` takes an `/OutputIntents` that is no array as none and one behind a
  chain of references as the array at its end; it refused both with `intents.internal`.
  `IntentFacts::had_intents` tells of an array only.
- The PDF/X check and the conversion to PDF/X of a damaged file end within the limits.
- `pdfx.color.process_space`, `pdfx.color.mixing_dotgain` and `pdfx.color.mixing_consistent`
  follow an indirect `/MixingHints`, `/Solidities`, `/PrintingOrder` or `/Process`; before,
  a breach there went unreported. A broken reference there leaves the rule `unchecked`.
- `pdfx.color.process_space` no longer reports an indirect `/ColorSpace` of `/Process` that
  names the right device space.
- The conversion removes annotations also where `/Annots` is a reference to a reference;
  before, only the check saw them.
- Removing a claim from an XMP packet in which one removed property lies inside another no
  longer cuts the bytes behind it.

#### ifpdf-preview

- A preview with k above 1 paints the pixels at the sides of the page, of its canvas and
  of the CropBox whole or not at all, as at k = 1. A page whose sides are whole pixels
  keeps its pixels, except for a line along a side.

#### ifpdf-render

- A window of a page where a type 1 shading fails gives the pixels of the page; before, the
  page could stop at a failure above the window while the window went on painting. A failure
  outside the window gives the window no note and no repair.
- A shading in an ICCBased space whose `/Range` holds more than two numbers for each
  component is read by the first two for each, as a fill is; before, the whole `/Range` was
  ignored.
- The warning that `/SM` in the `/ExtGState` of a shading pattern is outside [0, 1] is given
  only for a number of that `/ExtGState`, not for one taken from the page's state.
- With `Options::pass_bytes` set, a debug build no longer panics on a page whose record
  passes its bound; release builds were not affected.
- A render that looked for an external file (`/F`), found or not, keeps neither its page record
  nor its prepared page, a JBIG2 image with external `/JBIG2Globals` is not kept, and the header
  of a colour profile in an external file is read anew: after such a file changed or appeared, a
  later render was served the old result.
- A render served from a store refuses by `Limits::memory` and reports `Spent::memory` and
  `Spent::image_work` as a fresh render does: the memory of a JPEG or JPEG 2000 decode was not
  checked where the store held the image, and a damaged JPEG image could be charged as at another
  thread count.
- An image whose wrong Flate checksum the document repairs (`pdf.repair_adler32`) is decoded in
  every render, so its warning is not lost; an `ImageRecords` hook no longer serves rows written
  by a document with the repair to one without it, or the reverse.
- `KeptStats::held` counts a clip area that several draws or entries share once. Before, it was
  counted more than once, and entries left the store early.
- A page record that does not serve a window no longer counts as used.
- A decoded image with fewer rows than its `/Height` holds the memory of its rows only.
- With a `Limits::codec_memory` below the thread count times one decoder's working set, a render
  that took the stored rows of an intact JPEG image that decodes in bands could report the
  `Spent::image_work` of another thread count.
- A page group whose ICC profile cannot be used takes effect through its `/Alternate`, or
  the Device space by `/N`, also on a page without other transparency.
- Objects no longer vanish in a transparency group whose ICC profile has no "from CIE"
  information: the group takes that fallback, with a `pdf.by_standard` note. An object with
  a rendering intent the group profile has no table for goes into the group by
  RelativeColorimetric, with a `pdf.content` note, where Ghostscript stops with an error.
- An image in an ICCBased space over a Gray, RGB or CMYK profile whose `/Range` is wrong,
  such as [0 255], no longer comes out white: its samples are read without the `/Range`, as
  in Ghostscript. Fills, tints and shadings are still clamped to it. Such a space has a
  `pdf.content` note, also where no colour changes, and so has a `/Range` with too few
  numbers, which is read as absent.
- An image over an ICC profile that cannot be used, with a Lab `/Alternate`, no longer comes
  out almost black on `tiff32nc` and `png16m`, nor makes the object vanish as a soft mask.
  The `/Range` holds for it, since its numbers are those of the alternate (ISO 32000-2,
  Table 65); Ghostscript paints it through the Device space of `/N`.
- A soft mask from an image over a Lab profile, or over a Lab `/Alternate`, has the right
  values on `psdcmyk16`.
- A Lab `/Alternate` of an unusable profile gives the right lightness: L* is clamped, and a
  profile whose header names Lab data has the Lab range (ISO 32000-2, 8.6.5.5, Table 65).
- An NChannel spot ink whose `/Colorants` Separation has an alternate other than DeviceCMYK
  is painted through that alternate on composite output; before, through the alternate of
  the whole DeviceN, which could give yellow for blue. Ghostscript paints the whole colour
  through the DeviceN alternate. See
  [Ghostscript compatibility](docs/guide/compatibility.md).
- The `pdf.by_standard` note of an ICCBased gray no longer says that DeviceGray was
  converted to K = 1 − g: it has its own text and count, and a page with both grays has
  both notes. No pixel changes: the engine paints it through its profile, while Ghostscript
  paints the default gray profile as DeviceGray, in K alone.
- A page that the engine composes and Ghostscript does not keeps the edge pixels of a page
  without transparency for its glyphs, strokes and fills, as in Ghostscript. Such a page has a
  page group `/CS` that differs from the output colour space and no transparency, a `/BM`
  written as an array on a painted object, transparency values that all stand behind three
  or more references, transparency only in an annotation's appearance that Ghostscript does not
  compose, or only in a graphics state after an `/ExtGState` entry that refers to a missing
  object. Before, the edges of glyphs could cover other pixels on the separation devices
  (`tiffsep`, `psdcmyk`), those of strokes under `/OP` and fills under `/op` on every CMYK
  device, and those of objects with their own `/CA`, `/ca` or `/BM` on RGB and gray devices too.
- `Composes::page` no longer reads the header of an ICC profile again for each page that
  uses it. A profile that is the colour space of page groups is still decoded once a page.
- A shading, its `/Background` and a mesh give the colour of a fill in the same space over
  a reversed `/Range` pair, over a profile that cannot be used and over a Lab
  `/Alternate`. Two cases still differ: an axial shading or a mesh over a profile that
  cannot be used with an Indexed `/Alternate`; and, by about 2 levels of 255, a Lab space
  or `/Alternate` with a white point other than D50 and a `/Range` of a* or b* beyond
  -128 to 127.
- An Indexed mesh no longer gives the `pdf.content` note that its entry is b/255 over a
  Lab `/Alternate`, or over a profile that cannot be used whose `/Range` is reversed or
  wider than 0 to 1.
- A shading no longer gives the `pdf.gs_limit` note of a clamp to 0 to 1 over a Lab
  `/Alternate`, nor over a profile that cannot be used whose `/Range` is reversed or wider
  than 0 to 1. Over a reversed Lab pair that goes beyond -128 to 127 the note of the
  colour conversion stands alone, without a second one for the shading.
- `passes` counts the passes that the render makes for a transparent page under
  `Options::screen` (`tiffsep1`), which is drawn at 8 bits, and for a page with inks in
  `Options::unavailable`, which have no plates. It counted more, and a separation could be
  refused for work it would not do.
- A render at `/TK false` builds up overlapping glyphs of a show painted by a tiling pattern
  in the same way. Under `Options::gs_mode` only a fill without a soft mask does, as in
  Ghostscript.
- A shading whose colour space comes from the resources of the form that paints it (`/Default` or a
  named alternate space) is drawn in the colours of that form; it could take those of a form before it.
- A window of a page that its `KeptDocument` has no room to keep draws each object in its own colour,
  line and clip; one object could take those of the object before it.
- A Type 3 glyph with a soft mask in a pattern cell whose `/ExtGState` sets the font keeps its mask in a
  window and with several threads; it could be drawn without it.
- Pages with very many soft masks, groups, clips or marks in a pattern cell are drawn within
  `Limits::memory` or refused with `render.limit`.
- A page without transparency was refused where the repeated form of a pattern cell did not
  fit in `Limits::memory`; the cell is now drawn tile by tile, within `Limits::tiles` and
  `Limits::work`.
- A window drawn with `Options::kept` after another window of the same page no longer loses parts
  of an area painted with a tall tiling pattern, or gets stray marks beside it, on a page with
  transparency. A debug build no longer panics there.
- A window of less than half the page's rows, not a rough one (`Options::rough_window`), now
  counts toward `Limits::work` only the rows it shows of a tiling pattern cell that is
  repeated on a page with transparency. A page with many large patterned areas could be
  refused with `render.limit` (`work`) in every small window. At 16 bits the tiles read outside
  the window to find where the marks lie count as well, at most up to the count of the whole
  page.
- A window drawn with `Options::kept` after another window of the same page no longer loses
  pattern tiles or gets stray ones when the page is close to `Limits::work`. Such a window is
  rendered again from the content, and `KeptStats::redone` counts it.

#### ifpdf-separate

- 1-bit output no longer holds or counts the planes of the page against the memory limit.
- On the 8- and 16-bit outputs an `output.write` error met while a page is written has the text
  `"<file name>": <reason>` and the flag `sink_write`, as an error at the commit does; before, its
  text named only the page. The 1-bit outputs already did so.
- A damaged device link profile adds one `render.profile` warning a run.
- `tiffsep` and the other separation devices: a page whose passes each interpret it again, and
  whose passes would add up to more than `operators`, `content_work`, `bytes` or `decoded`, is
  refused before the raster instead of in the middle of it, with the same code `render.limit`
  and the number of passes, and no file is begun.

#### ifpdf-text

- `page_text` gives the same characters for CID fonts of the CJK collections and reads the
  bases of a `/ToUnicode` `/UseCMap`, as `txtwrite` does.
- The time of the text list of a page no longer grows with the length of an ink name times the
  number of paints.
- A long ink name counts as work only where its bytes are read, so fewer pages give the
  warning `text.paints`.
- A pattern cell that takes a resource, such as a font, from the content painting it is listed
  once for each chain of streams that paint it; the text of all runs but the first was missing.
  A page where these runs keep more than `Limits::content.held` gives `text.limit`.

#### ifpdf-text-paths

- `Report::degenerate` counts stroked glyphs under a matrix without an inverse too, and
  `Report::in_place` no longer counts them.

#### ifpdf-transform

- `run` with `flatten` no longer refuses, when pages are rasterized, a rendering intent,
  `bpc: false`, keep-black, `override_embedded`, `black` or `inks`, a partial `inks_scope`
  included.
- With `bpc: true`, the setting it accepted before, rasterized pages now get black point
  compensation as vector pages do.
- `/NeedAppearances` true no longer refuses the run when the flattening renders the
  annotations and removes `/AcroForm`.
- `run` converts both: an alpha soft mask that inherits the colour of its caller, and, with
  the same exceptions, a `Separation` or `DeviceN` space painted under several rendering
  intents. A space whose inks `Plan::inks` converts in the same run is still refused there.
- A colour conversion (`-sColorConversionStrategy`) no longer clamps the samples of an image
  to a wrong `/Range` of its ICCBased space; it reads them as the rendering does.
- With `Plan::inks`, an image XObject that writes `/CS` for `/ColorSpace` is converted as one
  with the full name, with a colour target too.
- `run`: the same.
- `pdfwrite -sColorConversionStrategy=CMYK`, and the library with `Overprint::Visible`: under
  overprint mode 1, a path with a stencil mask painted inside its construction could be converted
  to a wrong colour in `DeviceN` with a zero tone. The run now stops (`transform.not_ready`).
- `run` no longer returns an error for what no page shows and it cannot convert: it leaves
  it as written and names it in `Report::warnings` and `Report::uncalled_kept`.
  `Report::warnings` also has `pdf.content` and `render.profile` for damaged profiles.
- A spot colour with a DeviceRGB alternate, converted to process inside a soft mask under a
  broken CalRGB `/DefaultRGB` for a CMYK or gray target, is converted from DeviceRGB; before, it
  was written with the numbers of a white or empty colour.
- `run_with` with `RunOptions`: with `only` and `copy_shared`, where one object is both
  the `/ColorSpace` and the `/Shading` of resources, a new pattern space and a new shading
  could get one name, so that `sh` painted nothing although its item was `Changed`.

### Removed

#### ifpdf

- Breaking: `pdfwrite::plan::images::preset` and `pdfwrite::plan::images::Preset` of the
  command-line crate. The sets are now in `pdfwrite::preset`.

#### ifpdf-color

- `Converter::icc_group_fallbacks` is no longer public: `Converter::group_walk` takes its
  place.
- `ShadeSpace::lab_profile`.

#### ifpdf-model

- `OWN_TEXT_MAX_SIZE`, `OWN_TEXT_MAP_FONT_SIZES` and `OWN_TEXT_TZ_MAX_SIZE`.

#### ifpdf-pdfa

- The constant `OTHER_CLAIM` and the code `pdfa.other_claim`.

#### ifpdf-render

- The `pdf.gs_reading` note of an axial shading with a zero-length axis: it paints nothing,
  as ISO 32000-2, Table 79 says and as Ghostscript does.
- The warning code `render.shade_approx`, which no render gave any more.

#### ifpdf-text-paths

- `Report::hidden_glyphs`: hidden text is converted like the rest.

## [0.6.0] - 2026-12-27

Thin lines stay sharp with anti-aliasing, and more is drawn that 0.5.0 left out: JPEG 2000
and JBIG2 images, OpenType `CFF2` fonts, broken shadings, images and CMaps, annotations
without an appearance. A visibility expression decides optional content by the standard. A
render of a window leaves out what misses it, so its time follows the window, and its
memory too, but for the cases the guide lists. A program that embeds the engine gets the
records of the objects drawn with a repair, a rough first picture of a window, a reading
of ICC CMYK as DeviceCMYK, and the answer whether a picture depends on the output profile.
No device, switch, subcommand or diagnostic code is removed; `pdfwrite` stops with exit
code 1, where it passed without a message, on an image that its switches would downsample
or re-encode and that the engine cannot convert, and on some broken inline images, unless
`-difPDFKeepUnconverted=true` leaves them as written (its item under "Added" names what it
does not cover). With `-dPreserveAnnots=false` it also stops so on some form fields whose
value it cannot draw. The library API changes in ways that break code built on 0.5.0 (see
"Changed" and "Removed"). Each difference from Ghostscript is in
[Ghostscript compatibility](docs/guide/compatibility.md), the codes in
[Diagnostic codes](docs/guide/codes.md), the library calls in
[Using the engine as a library](docs/guide/embedding.md), the records in
[Objects a page leaves out](docs/guide/omitted.md) and
[Objects a page draws with a repair](docs/guide/repaired.md).

### Added

#### ifpdf

- The switch `-difPDFKeepUnconverted=true` on `pdfwrite`: an object that colour conversion
  cannot convert, or an image that has to be downsampled or re-encoded and cannot be, is
  left as written and named in a warning. Without it such an object stops the run with
  exit code 1, naming the object. The run still stops with the switch where the cause is
  no single object (for example `/NeedAppearances` true), or where colour conversion would
  leave an object as written in a run that also converts spot colours, sets black
  (`-dBlackText`, `-dBlackVector`) or flattens transparency (`transform.not_ready`). On
  every other device the switch has no action.
- Rendering draws the text of a `FreeText` or `Widget` without `/AP` whose `/DA` font is a
  Type 0 font, as Ghostscript does, and `pdfwrite -dPreserveAnnots=false` writes it;
  before, it was left out. A `FreeText` and a multi-line `Widget` pass each byte to the
  CMap on its own, so under `Identity-H` every byte is CID 0; a one-line `Widget` passes
  the whole string.
- More `Widget` annotations without `/AP` that have a `/Parent` are drawn and flattened:
  their `/MK` colours, and for `/Tx` and `/Ch` the text of the value, also where `/V` or
  `/FT` stands on the `/Parent` chain (ISO 32000-2 Table 226), there with
  `pdf.by_standard`; Ghostscript draws the `/MK` colours alone there. A `/Btn` or `/Sig`
  widget without its own `/T` draws the `/MK` colours alone.
- More annotations without `/AP` are drawn and flattened that were reported with
  `render.unmodelled` and refused by flattening (`annots.own_view`): a `/DA` with a
  negative size, a Type 3 font (text height up to 194 points), a font found nowhere whose
  name the engine's font map holds (drawn in that face), or a named colour space set by
  `cs` and `scn`; a `Highlight` with an arc of length 0, or under `-dNOTRANSPARENCY`; a
  `PolyLine` `/Path` with `/LE`; an `Ink` `/Path` without `/BS`; a `Line` of width 0 from
  `/Border` or of negative width with `/LE` (its ending fills alone); a `Squiggly` of up
  to 1,000,000 teeth (before 100,000). A `PolyLine` with filled endings, and a `FreeText`
  whose callout has an ending, take `/CA` and `/ca` (ISO 32000-2 Table 166), with a
  `pdf.by_standard` note; Ghostscript reads neither key there.
- A `FreeText` with a callout and `w`, `d` or `J` in its `/DA` is drawn: `/BS` styles the
  callout line, `/DA` the text (ISO 32000-2 Table 177). Ghostscript draws the callout with
  them; the warning is `pdf.by_standard`.
- After a hidden marked-content sequence that the page leaves open, the graphics of an
  annotation without `/AP` are drawn and its text is not.

#### ifpdf-blend

- `Rules::gs_ko_iso_zero`, `Rules::gs_mask_lost`, `Work::ko_iso_zero` and
  `Stack::alpha_is_shape`.

#### ifpdf-color

- `builtin_romm_rgb_profile`.
- `function::Function::fault_free_unit`: proves whether a parsed PDF function (types 0, 2,
  3, and 4) cannot return `function::Fault` and yields finite outputs across `[0.0,
  1.0]^m` without calling `Function::eval` or emitting `function::Quirks`.
- `Converter::tint_safe`: checks (and caches per target and colour space) whether
  evaluating an image in that space is free of tint function faults.
- `Converter::image_fork` gives an `ImageFork`, a copy of what the conversions of one
  image's samples read, which another thread can use, or `None` where the converter has to
  convert them all. It is public for `ifpdf-render` alone, not an interface for other
  callers. `ImageFork::image` answers `Event` for a sample it leaves to the converter;
  `ImageFork::take_marks` and `Converter::add_image_marks` carry the colour marks of the
  converted samples back.
- `Converter::image_row_begin` and `Converter::image_row_end` enclose a row of image
  samples, which converts faster and gives the same values, notes and `Spent` as single
  calls. Between the two nothing else may use the converter, and the object kind and the
  target stay as they are.
- `Converter::indexed_table_filled`: the table of an `Indexed` space with the missing
  bytes as 0, and whether any were missing; `SHORT_TABLE`, the text of that fault, is
  public.
- `Function::quiet_unit`: whether it is proved that evaluating the function on [0, 1]
  gives no fault and no note but that of a stitching bound.
- `Converter::shade_quiet`: whether it is proved that a shading may convert any colour of
  a space without a note, a refusal, a repair or a colour count.
- `Options::icc_cmyk` (`IccCmyk`): ICCBased spaces of four components can be read as
  DeviceCMYK, all of them or those whose profiles are listed by SHA-256. By default they
  are converted, as before. `Converter::cmyk_replaced` tells whether a space is read so.
- `Converter::output_dependence` (`OutputDependence`): whether the converted colours can
  change with the output profile, and the CMYK profiles met. `page_group_dependence` tells
  the same of a page's `/CS`, beside the answer of `page_group_composes`.
- `Converter::read_as_device_cmyk`, `mark_group_space`, `mark_page_space` and
  `mark_plates`: a caller that reads a space as DeviceCMYK or opens a group by itself
  reports it through them; otherwise `cmyk_sources` may miss a profile, and `plates` may
  wrongly say "no".

#### ifpdf-content

- The field `mask_no_g` of `GState` and `GStateOwned`.
- `cmap::CMapFault` and `cmap::CMapFaultKind` tell why a CMap could not be read;
  `Font::cmap_fault` returns the fault of a font.
- `Sink::draws_broken_cmaps`: a sink that answers `true` draws a Type0 font whose CMap
  name or base is unknown, or whose CMap stream maps nothing, instead of refusing it; a
  circular or too deep `/UseCMap` chain is still refused. It is `false` unless the sink
  overrides it; a sink that wraps another one forwards it.
- `cmap::repaired` tells whether a warning is the `pdf.gs_repair` note of a Type0 font's
  CMap.
- `Sink::repaired` takes the records of the objects the interpreter draws with a repair,
  `Sink::takes_repairs` asks for them; a sink that does not implement them gets none.
- The page census names an image whose own `/SMask` has a direct `/Interpolate true`:
  `Feature::ImageSmaskInterpolate` (`image_smask_interpolate`). `/Interpolate` of the
  image itself stays `ImageInterpolate`.
- `image::Masks::soft_interpolate`, the same fact for a sink; code that builds a `Masks`
  by its fields sets it.
- `edit::annots::flatten_for_drawing` writes the shown annotations of pages that have one
  without `/AP` into the page content of a document that is drawn and never written;
  `edit::annots::Drawing` is its answer.
- `edit::annots::Prepared::draws` says whether a drawing of the engine's own or a blend
  mode is written.
- `PagePlan::operands`, `edit::annots::Drawing::closing` and `edit::annots::leftover` tell
  a page whose content ends with operands without an operator, and where they stand.

#### ifpdf-cos

- `Store::hold`, `Store::release` and `Store::undo` keep one journal over several
  transactions.

#### ifpdf-downsample

- `ImagePlan::keep_unconverted` (the plan has no default: every caller sets it), the
  warning and error code `transform.image_kept`, `Reason::NotDrawn` and `Report::notes`
  (the notes of the `/SMask` and `/Matte` reading), `Reason::refuses` (whether a reason
  stops the run without `keep_unconverted`) and `Reason` as text (`Display`).

#### ifpdf-font

- A simple TrueType font whose `loca` table holds more glyphs than `maxp.numGlyphs` says
  now draws those glyphs, as Ghostscript does, with a `pdf.gs_repair` note when the page
  uses one; a symbolic font keeps its own bound.
- A Type 1 program whose encrypted part puts `/FontMatrix` into the font dictionary after
  the glyphs is drawn with the last definition, with a `pdf.by_standard` note; Ghostscript
  takes the clear-text matrix where there is one, and draws nothing where the only matrix
  is put so. One whose only `/FontMatrix` is defined by `def` in the encrypted part,
  before `/Private`, inside it or after the glyphs, is drawn with it, as in Ghostscript,
  with `pdf.gs_repair`; one that `put` alone sets before the glyphs is refused as
  `pdf.content`.
- Embedded OpenType `CFF2` font programs (ISO 32000-2 Table 125), for simple fonts and
  `CIDFontType0` fonts under `/FontFile3 /OpenType` or other font-file keys, are drawn,
  with a `pdf.by_standard` warning that names Table 125; Ghostscript rejects OpenType
  `CFF2` and draws the font without its program
  ([Ghostscript compatibility](docs/guide/compatibility.md)). A bare `CFF2` stream outside
  an OpenType container is refused as broken (`Refusal::Broken`, `pdf.content` naming ISO
  32000-2 9.9).
- Text whose glyph matrix overflows 16.16 fixed point is drawn, not left out as
  `render.unmodelled`: `Fonts::glyph` and `Fonts::charpath` return scaled outlines there,
  where they refused with `Refusal::Later`.

#### ifpdf-image

- `smask::read`, the one reading of an image's `/SMask` that the render, colour conversion
  and downsampling share, with its outcome `Soft`; `Error::Forbidden` for a `/Mask` stream
  whose `/BitsPerComponent` is not 1 (ISO 32000-2, Table 87).
- `mask_bits_text` and `MASK_BITS_CLAUSE`, the text and clause of a `/Mask` stream that is
  not 1 bit; `smask::SMASK_NAME`, `smask::SMASK_NO_BPC`, `smask::MATTE_ITEMS` and
  `smask::MATTE_TYPE`, the texts of the `/SMask` reading's notes and refusals.
- A JBIG2 image with a pattern dictionary and a halftone region, a refinement region or a
  table segment is drawn; it was left out as `unmodelled`. A halftone region equals the
  generic-region image of the same bitmap, as Ghostscript draws it. A refinement region or
  a table segment is drawn by the standard with a `pdf.by_standard` note; Ghostscript
  10.08 leaves out the measured synthetic images that hold them. The memory and work of
  these segments, the dictionaries of `/JBIG2Globals` included, are counted before
  decoding and stay under the `codec_memory` limit. An arithmetic pattern dictionary of
  patterns wider than 127 pixels is still left out as `unmodelled`.
- A JPEG 2000 image without `/ColorSpace` of `colr` EnumCS 14 (CIELab, illuminant D50) or
  21 (ROMM RGB) is drawn; it was left out as `unmodelled`. CIELab takes the ranges of the
  box, with a `pdf.by_standard` note where they differ from the fixed ones Ghostscript
  reads. EnumCS 20 and 24 are still left out.
- A JPEG 2000 image without `/ColorSpace` of `colr` EnumCS 18 (sYCC) is drawn: Y, Cb and
  Cr are converted into sRGB by IEC 61966-2-1 Amd. 1, Annex F, as Ghostscript does, within
  1 level on the measured image, and a colour-key `/Mask` is compared with the coded
  values. The page's `/DefaultRGB` does not replace it (ISO 32000-2, 8.6.5.6), with a
  `pdf.by_standard` note; Ghostscript replaces it. Signed components are still not drawn.
- A JPEG 2000 image without `/ColorSpace` is drawn with a `colr` box of method 3 or with a
  Lab ICC profile, as in Ghostscript.
- A JPEG 2000 image with subsampled components is drawn, each sample repeated over its
  cell, as in Ghostscript; `image_bytes` and `codec_memory` count the repeated samples.
- A JPEG 2000 image of 17 to 31 bits per component with a colour-key `/Mask` is drawn, the
  key compared with the coded values; it was left out as `unmodelled`.
- A raw JPEG 2000 codestream under `/ColorSpace` is drawn, as in Ghostscript, with
  `pdf.gs_repair`; it was left out as `unmodelled`.
- `JpxColor::SYcc`, `JpxColor::Lab`, `JpxColor::RommRgb`, `LabRange`, `ColorKey::hides_at`
  and `ColorKey::is_coded`. Ask `hides_at` for every key: `hides` does not answer for a
  coded one.

#### ifpdf-info

- Each form placement in `Data::forms` has a `parent` that names the placement enclosing
  it: the enclosing form's `id` and the index of its placement in that form's
  `placements`. It is `null` for a form the page's content paints and for an annotation's
  appearance stream, so the nesting of the forms on a page can be rebuilt from the report.
  The enclosing placement is always listed, on the same page. The index refers to the same
  report: a request with `forms_hidden` can index the same placement differently. The type
  is `FormParent`.
- The `features` of a page in the report list `image_smask_interpolate` where an image's
  own `/SMask` has a direct `/Interpolate true`.
- `Request::file_sha256`: a host that already holds the SHA-256 of the file passes it, and
  the report carries it as given, unchecked, instead of hashing the file again
  ([Using the engine as a library](docs/guide/embedding.md)).
- `Request::features_shown` fills `Data::features_shown` (`ShownFeatures`): for each page
  where optional content hides something, its features with all optional content shown,
  for a viewer that draws with a choice of layers. A list is `null`, with a note, when the
  run that gives it fails or is past the call ceiling.
- `FormOc::printed` says whether content under an optional content entry of a form
  placement prints, as the engine draws the page; `FormOc::expression` says that a
  membership dictionary has a visibility expression `/VE`. `FormOc::layers` and
  `FormOc::printed` follow the expression.
- Each entry of `profiles` gains `object`, the object `"N G"` of the profile's stream,
  also in the output of `ifpdf info`.

#### ifpdf-jpx

- `Colr::CieLab`, and the fields `x0` and `y0` of `Header` and `Component`.

#### ifpdf-model

- The omission reason `font_missing` (`REASONS`): a non-embedded font is missing from the
  environment. Such a show had the reason `font` and `render.unmodelled`; it now gives
  `pdf.content` ([Objects a page leaves out](docs/guide/omitted.md)).
- `Repaired`, `RepairedSet` and `REPAIR_REASONS`: the record of an object painted while an
  operator, an operand, an entry or data the file gives for it was skipped or replaced
  because it violates the standard, with the place of the object and the place of the
  cause. A page keeps 128 records of one defect and 1024 in all; the rest are counted by
  reason ([Objects a page draws with a repair](docs/guide/repaired.md)).
- `ANNOT_LINK_UNDERLINE`, `ANNOT_LINK_ROUNDED` and `ANNOT_OWN_NULL_ALPHA`: the texts of
  the `pdf.by_standard` notes of a print `Link` without `/AP` with an underline border
  (`/BS /S /U`), of one whose `/Border` has corner radii, and of an annotation without
  `/AP` with a null `/CA` or `/ca`. `Annotation::own_appearance_noted` gives the last note
  beside the drawing.
- `Document::all_or_nothing` runs several edits as one: an error undoes them all.
- `Annotation::link_ap_noted` says whether a `Link` with an appearance gets the
  `pdf.by_standard` note that it is drawn without a border of its own.
- `Layers::visible_metered` and `Layers::members_metered` are `Layers::visible` and
  `Layers::members` under the caller's budget: each array is charged by its length before
  it is read. `visible_metered` gives an `Evaluation`: whether the content prints, and the
  `OcKind` of the value (a group or a membership dictionary).
- `text` and `marked_text` read a PDF text string: UTF-16BE or UTF-8 by the byte order
  mark, else PDFDocEncoding (`marked_text` answers `None` there).
- For own appearances: `OwnSpace`, `OwnText::space`, `OwnKind::Stroked`,
  `OwnPiece::opaque`, the provided methods `Resolve::charge` and `Resolve::hold`, the new
  `ANNOT_OWN_*` texts and `ANNOT_NOT_PRINTED_3D`.
- The `icc` module: `description` reads the text of the `desc` tag of an ICC profile.

#### ifpdf-preview

- `Encoded`, `Preview`, `PageRows`, `DevicePage`, `PreviewPlates` and `ScreenPage` have a
  `repaired` field: the records of what the same render drew with a repair.
- `PreviewPlates::output_dependence`: whether the plates of a preview and the CMYK
  equivalents of its spots can change with the output profile, as
  `Rendered::output_dependence`.

#### ifpdf-raster

- `fill_walk` and `stroke_walk`: the pixels of a fill or a stroke given a piece at a time,
  not built as one set.
- `clip::start` with `clip::Start`, `clip::Shape` and `clip::Chains`, to fill a clip a
  part of its rows at a time, `clip::Facts`, to make an `Area` from such parts, and
  `clip::Shape::covers`: whether a clip path is a rectangle around the whole old clip,
  which it then leaves as it is.
- `Area::holds`, `Band`, `Runs::append`, `Runs::from_bands`, `Runs::bands_memory`,
  `PixelRect::join`, `block_rows`, `FIRST_BLOCK` and `path_memory`.
- `image::FilterSpec::reads` tells which input rows, and which samples of a row, a filter
  of the given output columns and rows reads, before the filter is made.

#### ifpdf-render

- `Options::rough_window` (`false` by default): a rough first picture of a window, for a
  viewer that shows it at once after a zoom and replaces it with the exact render of the
  same window. It acts only with `Options::window`. The render leaves out what its box
  puts outside the window, forms, groups, paths, shows, images and shading patterns
  included, and builds clips, groups and masks over the window alone, which is much faster
  at a high zoom. Its pixels, warnings and omissions may differ from the exact render's. A
  rough render puts no page record into the store and takes none, so leave the option off
  for a window that holds the whole page. A preview takes it
  (`PreviewOptions::render.rough_window`) only when it is asked at `max_k` 1; at a larger
  `max_k` the picture is exact
  ([Windows of a page](docs/guide/embedding.md#windows-of-a-page)).
- `Spent::ko_iso_zero`, and the `GS_MODE_RECORDS` entries `mask_no_g_stroke_ca`,
  `ko_iso_zero`, `mask_after_q` and those of the underlined and the rounded `Link` border.
- `Rendered::repaired`: the objects of the page drawn with a repair
  ([Objects a page draws with a repair](docs/guide/repaired.md)). Among them a `shading`
  record for each shading drawn by one of the readings listed under "Fixed", and for one
  whose `/BBox`, radial `/Domain`, `/Extend` or `/Coords` has a wrong length, or whose
  mesh `/Decode` lacks the pairs of some colour components (`pdf.content`). The warnings
  of a page are unchanged, and the command line prints nothing new.
- `KeptStats::census`, the ink lists held, and `KeptStats::census_hits`, the times an ink
  list was taken from the store, one per pass of a render.
- `Options::icc_cmyk`: the mode of `ifpdf-color` that can read ICCBased CMYK as
  DeviceCMYK, for a render; by default such a space is converted through its profile, as
  before. Where the `cmyk` and `output` profiles are the same bytes, the plates hold the
  percentages the file gives.
- `Rendered::output_dependence`: whether the plates and the CMYK equivalents of the spots
  can change with the output profile, and the CMYK profiles of the page's objects. When
  the output profile changes, a viewer renders again only what depends on it.
- `Options::output_pixel` (1 to 16, default 1; another value is refused with
  `render.options`): the side, in pixels of the raster, of one pixel of the picture the
  caller makes by averaging the raster. Above 1 a line of width 0, and a line thinner than
  that under `/SA true`, is drawn that many pixels thick (ISO 32000-2, 8.4.3.2 and
  10.7.5), and the straight horizontal and vertical lines of width 0, and under `/SA true`
  those of any width, stand on whole pixels of the finished picture and are a whole number
  of them thick. At 1 nothing changes. The previews set it by themselves; a caller that
  averages a `render` or `render_rows` raster sets it, and starts its blocks at column 0
  and row H_k − k·H of the whole page's raster, otherwise such a line is spread over two
  pixels ([Windows of a page](docs/guide/embedding.md#windows-of-a-page)). An opaque line
  placed so counts in `stroke_thin_pixels` at any width. Pages are kept apart by it: 72
  ppi at k 4 and 288 ppi at k 1 were one page record and are now two; the census of a page
  is still shared.

#### ifpdf-separate

- `PageData::repaired`: the same records for a page; the JSON report does not carry them.
- `Options::leftover` names the operands that page content leaves without an operator at
  its end, before an operator the caller appended: no `pdf.content` line on extra operands
  is given for them.

#### ifpdf-transform

- `Plan::keep_unconverted` (false by default): an object colour conversion cannot convert
  is left as written, with a warning of the refusal's own code (`transform.not_ready`,
  `transform.matte`, `transform.color_key`, `transform.context`) that names the object
  after `left as written:`. What keeps the object's meaning stays with it: a page keeps
  all its content, an image its `/SMask` and `/Mask`, a colour space resource every
  content stream that looks it up, a form or Type 3 glyph that sets colour values in the
  colour space its caller set keeps that caller (`transform.not_ready`, "kept stream
  inherits caller's color"). A run that leaves an object as written while `inks`, `black`
  or `flatten` is set stops with `transform.not_ready`.

### Changed

- Rust API, breaking for code that builds these structs field by field, matches these
  enums exhaustively, implements these traits or calls these functions. New public fields:
  `Rules::gs_ko_iso_zero` and `Rules::gs_mask_lost` in `ifpdf-blend`; `Options::icc_cmyk`
  in `ifpdf-color`; `Masks::soft_interpolate`, `Outcome::device_read` and
  `PagePlan::operands` in `ifpdf-content`; `ImagePlan::keep_unconverted` and
  `Report::notes` in `ifpdf-downsample`; `dictionaries`, `dictionary_work`,
  `pattern_cell`, `grid_cells`, `tables` and `refinements` of `Scan` in `ifpdf-image`;
  `Data::features_shown`, `FormOc::printed`, `FormOc::expression`, `FormPlacement::parent`
  and `ProfileUseData::object` in `ifpdf-info`; `x0` and `y0` of `Header` and `Component`
  in `ifpdf-jpx`; `OwnText::space` in `ifpdf-model`; `repaired` in `Encoded`, `Preview`,
  `PageRows`, `DevicePage`, `PreviewPlates` and `ScreenPage` and
  `PreviewPlates::output_dependence` in `ifpdf-preview`; `Stroke::output_pixel` and
  `Stroke::grid` in `ifpdf-raster`; `Rendered::repaired` and `Rendered::output_dependence`
  in `ifpdf-render`; `PageData::repaired` and `Options::leftover` in `ifpdf-separate`. New
  enum variants: `Feature::ImageSmaskInterpolate` in `ifpdf-content` (the numeric values
  of the variants after it move by one), `Reason::NotDrawn` in `ifpdf-downsample`,
  `Error::Forbidden`, `JpxColor::SYcc`, `JpxColor::Lab` and `JpxColor::RommRgb` in
  `ifpdf-image`, `Colr::CieLab` in `ifpdf-jpx`, `OwnKind::Stroked` in `ifpdf-model`,
  `Area::Cut` in `ifpdf-raster`. In `ifpdf-model` the trait `Resolve` has a new required
  method, `loops`, and `ANNOT_OWN_STOP` has 12 texts instead of 9. Other arguments or
  results: `cmap::load_stream` returns `Result<CMap, CMapFault>` instead of a `String`
  error in `ifpdf-content`, and `Refusal::CMap` holds a `CMapFault` in `ifpdf-font`;
  `open_smask` takes `&mut Image` and returns `(Opened, &Image)` in `ifpdf-image`;
  `fill_search`, `stroke_search`, `stroke_reaches` and `image::Filter::push_window` in
  `ifpdf-raster` (below); `pdfwrite::images::run` of the command-line crate takes `(doc,
  switches, label, steps)`. `Converter` of `ifpdf-color` is no longer `Sync`. The
  constants `pdfwrite::keys::COLOUR_QUEUE` and `QUEUE_WITH_CONVERSION` of the command-line
  crate are now `COLOUR_UNSUPPORTED` and `UNSUPPORTED_WITH_CONVERSION`. What is gone is
  listed under "Removed".
- The descriptive strings of `pdfwrite::keys::Key` and `gs::devices::Device::landing` in
  the command-line crate, `Feature::task` in `ifpdf-content` and `Entry::landing` in
  `ifpdf-pdfa` changed; they are not an interface to compare against.
- The website of the engine is now `https://ifpdf.app/engine` ([README](README.md)), and
  the public repository receives an export after each change instead of a daily one
  ([CONTRIBUTING](CONTRIBUTING.md)).

#### ifpdf

- Downsampling errors on the command line carry the input's label and the places of the
  images, as the colour conversion errors do: `<label>: <text> [places]`.
- A note of the `/SMask` reading is printed once, as a `pdf.content` warning that names
  the mask (`obj N G`), whichever of the two steps meets the mask first.
- `pdfwrite` stops with `transform.image_kept` and exit code 1, names the images and
  writes no file, where its switches ask to downsample or re-encode an image that the
  engine cannot convert; before, it left the image as it was, without a message. The
  switches are `-dDownsampleColorImages`, `-dDownsampleGrayImages` and
  `-dDownsampleMonoImages` with `true`, `-dAutoFilterColorImages` and
  `-dAutoFilterGrayImages` (with `true`, or with `false` and no `/FlateEncode` filter),
  `-dPassThroughJPEGImages`, and `-dPassThroughJPXImages=false`. The engine cannot convert
  JPEG 2000 with `/SMaskInData`, or without `/ColorSpace` where its `colr` box gives a
  space other than CMYK (sRGB, gray, an ICC profile); damaged or unreadable data; a soft
  mask with `/Matte` that cannot be rewritten or whose images cannot all be scaled alike;
  an inline image that cannot be replaced or whose new data would hold `EI`. Where the
  class or the resolution of such an image is not known (a JPEG 2000 header that cannot be
  read, a page whose content did not run to the end), it stops the run if the switches
  could change it. An image that needs no change stays byte for byte as written, without a
  message. With `-difPDFKeepUnconverted=true` the images are left as written, one warning
  per reason.
- An unfiltered inline image with bytes before its `EI` or with no `EI`, or an inline
  image whose `EI` is in the next part of `/Contents`, stops the run with exit code 1
  where it would be changed: with `transform.image_kept` by downsampling or re-encoding,
  with `transform.not_ready` by a colour conversion; with `-difPDFKeepUnconverted=true`
  the image is left as written, with a warning, but for the runs the item on the switch
  under "Added" names. An inline image of these shapes that neither step changes passes.
  Before, a run over bytes before `EI` or an `EI` in the next part succeeded without a
  message.
- Rendering, `-dNoOutputFonts`, flattening and the geometry walk draw a Type0 font whose
  CMap is unknown with Helvetica and WinAnsiEncoding, with a `pdf.gs_repair` note, as
  Ghostscript does, instead of leaving its text out; an ExtGState `/Font` with such a font
  is not set. `ifpdf info`, `txtwrite`, PDF/A and PDF/X still judge the document's own
  font ([Ghostscript compatibility](docs/guide/compatibility.md)).
- Broken CMap streams are read as Ghostscript reads them, with `pdf.gs_repair`. A valid
  CMap with a codespace range and no mapping is still read by the standard, now with
  `pdf.by_standard` where Ghostscript differs ([Diagnostic codes](docs/guide/codes.md)).
- A `/UseCMap` chain of up to 129 streams is read, where a chain deeper than 8 was not; a
  circle of two or more streams is refused as `pdf.content`.
- A ToUnicode CMap that breaks off, or whose `bfrange` array holds an item that is no
  hexadecimal string, no longer loses the whole map: the sections closed before the break
  are read, and such an item alone is skipped, with `pdf.gs_reading`.
- `/PaintType` of a Type 1 or CFF program is ignored (ISO 32000-2 9.9.1) instead of
  leaving the text out; Ghostscript strokes such Type 1 glyphs, and the engine notes
  `pdf.by_standard` for a Type 1 program.
- A `/FontFile3` program that holds several fonts is read as the font without a program,
  with `pdf.gs_repair`, as Ghostscript draws it, for `/Type1`, `/MMType1`, `/TrueType` and
  `/CIDFontType0` fonts; it was left out as `render.unmodelled`. A CIDFont keeps its
  refusal under `-dPDFSTOPONERROR`.
- The file of `-sifPDFOmitted`, as `Rendered::omitted` and `Sink::omitted` in the library,
  gives `bounds` where it gave none for a text show left out, wholly or in part, and for
  what a tiling pattern cell or a Type 3 glyph inside it leaves out. A show in a font
  other than Type 3 without a font descriptor still has none. The number and the order of
  the records are unchanged.
- Rendering a page with transparency uses less CPU time where it paints upright images at
  less than 8 device pixels per sample: `tiffsep` of one production page at 300 ppi used
  20 % less. Images turned by a quarter turn or skewed, images with `/Interpolate` or an
  explicit `/Mask`, and image masks are as before, and so is a whole-page render on one
  thread in one band. The plates do not change.
- A `Widget` with nothing to draw whose `/DA` font is not found now gets a `pdf.content`
  note, no longer a `pdf.gs_repair` one. The `pdf.gs_repair` note on a circular `/Parent`
  reference has a new text and covers every drawn `/Tx` or `/Ch` widget with a `/Parent`
  and a `/DA` that names a font.
- `pdfwrite -dPreserveAnnots=false` refuses a `/Tx` or `/Ch` `Widget` without `/AP` that
  has `/MK` colours, a `/Parent` and neither its own `/FT` nor its own `/T`, where the
  value of the field is no string, such as the array of several choices or a text stream
  (`annots.own_view`, exit code 1); before, it wrote the colours without the value.
  Rendering draws the colours and reports the value left out (`render.unmodelled`).
- `pdfwrite -dPreserveAnnots=false` writes annotations rendering draws that it refused
  before (`annots.own_view`, `annots.unsupported`; a looping `/BM` of PDF 1.x,
  `pdf.malformed`), each as the render draws it and with its notes: NoRotate on a rotated
  page, the underlined, beveled, inset and rounded borders of a `Link`, `/BM` of a PDF 2.0
  file (`/CA` and `/ca` beside an appearance are not applied), `/FixedPrint`, an `/AP`
  without `/N`, and a `Link` with `/AP` whose `/Border` is short or broken. A file with an
  annotation it cannot write is still refused; the refusal no longer lists the other
  annotations of the page. Ghostscript applies no NoRotate, `/FixedPrint`, `/BM`,
  underline or rounded corner ([Ghostscript compatibility](docs/guide/compatibility.md)).
- A flattened file knows no target media, so `pdfwrite -dPreserveAnnots=false` places a
  `/FixedPrint` annotation on the page's `MediaBox` (ISO 32000-2 Table 193): on a page
  with `/Rotate` or `/UserUnit`, or on another canvas, it differs from the raster.
- `-dBlackText` and `-dBlackVector` on a raster device convert what the engine draws of an
  annotation without `/AP`, as Ghostscript does; before, such a page was refused
  (`render.not_ready`), or with `-difPDFDraft=true` drawn without it. Pages where the
  engine cannot do this still are
  ([Ghostscript compatibility](docs/guide/compatibility.md)).
- `sh` in a cell of an uncoloured tiling pattern, and in a form the cell invokes, is
  ignored (ISO 32000-2, 8.6.8) with a `pdf.content` warning and an omitted-object record
  of the reason `place`; it was painted. Ghostscript fills the area of the shading with
  the colour of `scn`, without a message. Colour conversion leaves a shading that only
  such a cell uses unconverted.
- A membership dictionary with a visibility expression `/VE` is drawn by the expression,
  as ISO 32000-2 8.11.2.2 says, not by `/OCGs` and `/P`; Ghostscript reads only `/OCGs`
  and `/P`, so such content can now show or hide where Ghostscript does otherwise. The
  `pdf.by_standard` warning says so where the result differs, in place of the former
  `pdf.gs_reading` one. A `/VE` that is not a visibility expression is passed over for
  `/OCGs` and `/P`, with `pdf.oc`. An expression of more than 64 levels or 1,000,000
  elements is refused with `pdf.limit`.
- A membership dictionary whose `/OCGs` is empty or names only null or undefined objects
  is visible also under `/BaseState /OFF`, with `pdf.by_standard`; Ghostscript hides it
  there.
- A text string of an annotation without `/AP` that begins with a byte order mark
  (`/Contents`, `/T` of a `Popup`, `/V`, also in a multi-line field, which was not drawn
  with such a value) is shown as its characters, without the mark and without language
  escape sequences; Ghostscript shows its bytes or pairs of bytes, and where it shows the
  mark as text there is a `pdf.by_standard` note. A character the font has no code for is
  left out, with `render.unmodelled` unless it is white space or invisible, and flattening
  then refuses the annotation (`annots.own_view`).
- A string without a mark in a font of the engine (a `/DA` font not found) is read in
  PDFDocEncoding; Ghostscript shows its bytes in WinAnsiEncoding. The warning
  `pdf.by_standard` is given where the two differ for a byte of the string.
- The value of a password field is no longer drawn or flattened (ISO 32000-2 Table 231),
  with `pdf.by_standard`; Ghostscript draws it.
- `/CA` and `/ca` set the opacity of strokes and of all else in an `Underline`,
  `StrikeOut`, `Squiggly`, `Text` or `Widget` without `/AP`, with `pdf.by_standard`;
  Ghostscript reads neither there.
- A key of an annotation without `/AP` that is null or refers to a missing object, `/CA`
  and `/ca` among them, is an absent key (ISO 32000-2 7.3.7, 7.3.10). Ghostscript mostly
  ends the annotation there, and exits 1 under `-dPDFSTOPONERROR`; the engine draws it as
  without the key and exits 0, with `pdf.by_standard` where the pictures differ.
- A `PolyLine` or `Polygon` without `/AP` whose `/Vertices` holds any item that is not a
  number draws nothing, with `pdf.gs_repair`. A `FreeText` `/Rotate` that is a real with a
  fraction ends the annotation before its text, with `pdf.gs_repair`.
- `pdfwrite -dPreserveAnnots=false` writes an appearance stream without `/BBox`, which it
  refused (`annots.unsupported`), as a copy with `/BBox [0 0 1 1]`, as rendering draws it;
  a stream without `/Resources` too is still refused. For a `3D` annotation without the
  Print flag, which it leaves out and Ghostscript writes, it now warns `pdf.by_standard`.
- The arrays, strings and `/Parent` chains of annotations without `/AP` count against the
  limits of the run.
- `ifpdf info`, and the PDF/X, PDF/A and ink readings of text strings, remove a language
  escape sequence only where it is one (`ESC`, 2 or 4 letters, `ESC`), now also in UTF-8
  strings; any other `ESC` stays with the text after it.
- The refusal of a `pdfwrite` switch or value that is not supported yet no longer ends
  with a note in parentheses about the engine's plans: it says `not supported yet` and,
  where it did so before, names what is missing. The notes of these switches in the
  command line help read the same way.

#### ifpdf-blend

- Transparency compositing uses less CPU time, with byte-identical output. For layouts of
  up to 13 colourants (for example four process and nine spot colourants) its inner loops
  make fewer memory allocations; wider layouts allocate as before, with nothing truncated.
  On one large production page, rendered in two zoomed windows, the second of two calls
  used 11.5 % and 6.7 % less CPU time than before (one round, under unequal load); its
  wall time stayed within the run-to-run spread of about 8 % measured on this page.

#### ifpdf-color

- A Pattern colour space met by `Converter::prepare` inside another space or object, where
  the standard excludes it, is refused as broken (a `pdf.content` note naming the clauses,
  the object left out), not as not ready.
- `Spent::color.memory`, the estimate of the colour caches, is higher on pages with
  images, by 20 to 24 bytes on the measured ones, the same at every thread count.

#### ifpdf-content

- The omission records of a font name its clause (`Omitted::clause`) also for ISO 32000-2
  9.7.4.3, 9.7.5.3, 9.9 and Table 110, where the warnings name them
  ([Objects a page leaves out](docs/guide/omitted.md)).
- `Image::past_ei` is set for every unfiltered inline image whose W·H bytes are drawn
  though its `EI` does not follow them, also with bytes before `EI` or with no `EI`.
- `OcValue::membership` is `true` also when the `/Type /OCMD` of the dictionary is a
  reference.

#### ifpdf-downsample

- An image whose `/SMask` or `/Mask` the standard forbids is counted as not drawn and does
  not stop the run. An image that the plan would change and the step cannot convert stops
  it with `transform.image_kept`, unless `ImagePlan::keep_unconverted` is set. One that
  the plan would not change stays as written, also where opening it meets a size or memory
  limit.
- An `/SMask` without `/BitsPerComponent` is read at 1 bit with a `pdf.content` note, and
  downsampling now downsamples such an image and its mask instead of keeping them.

#### ifpdf-flatten

- `Annotations::Render` paints what the engine draws of an annotation without `/AP` into
  the raster and removes the annotation; before, such a page was refused
  (`flatten.render`).

#### ifpdf-font

- A TrueType program with no `loca`, `hhea` or `hmtx` table, or with bitmaps only and no
  `glyf`, leaves the show out with `pdf.content` naming ISO 32000-2 9.9; it was
  `render.unmodelled`.
- Under `-dPDFSTOPONERROR` a Multiple Master Type 1 program is drawn with the substitute
  of an unknown name with flags 32 for every `/Flags` value, not only 32 and 34.
- Embedded `/FontFile2` streams of a `/TrueType` font whose sfnt table directory extends
  past the end of the program or is shorter than its header are now repaired as not
  embedded with `pdf.gs_repair`, as Ghostscript draws them, and keep the refusal under
  `-dPDFSTOPONERROR` ([Diagnostic codes](docs/guide/codes.md)).
- Valid TrueType programs with a `glyf` table and embedded bitmap strikes (`EBLC`, `EBDT`,
  `CBLC`, `CBDT`, `bloc`, `bdat`, `sbix`) that FreeType marks non-scalable now strip their
  bitmap-strike tables and draw from their `glyf` outlines, matching Ghostscript on
  `.notdef`-only outline fonts with bitmap strikes
  ([Ghostscript compatibility](docs/guide/compatibility.md)).

#### ifpdf-geometry

- The geometry walk keeps the objects of a `Watermark` with a valid `/FixedPrint`, placed
  on the page's `MediaBox` (ISO 32000-2, Table 193); before, they were left out. The
  `geometry.content` warning for it is now raised only on a page with no usable media.
- `OcEntry::Membership` names the groups of the visibility expression. The elements of
  optional content dictionaries the walk reads are bounded by `Limits::content.items`
  (`geometry.limit`).

#### ifpdf-image

- An `/SMask` dictionary outside Table 143 and a `/Mask` stream that is not 1 bit are read
  as the render reads them: the image is not drawn (`Error::Forbidden` for the `/Mask`
  stream), where they were refused as errors. A `/Matte` that is not an array of numbers
  reads as absent.
- A JBIG2 region larger than its page is drawn clipped to the page, as Ghostscript draws
  it, no longer left out as `unmodelled`.
- A JBIG2 stream without a page information segment is not drawn, with `image_data` and a
  `pdf.gs_repair` note, as Ghostscript draws no such image; it was left out as
  `unmodelled`.
- An image with a filter name outside ISO 32000-2 Table 6 (`/FooDecode`), `/BrotliDecode`
  apart, or an image XObject with a chain of more than 4 general filters, is not drawn,
  with `image_data` and a `pdf.gs_repair` note, as Ghostscript draws no such image; it was
  left out as `unmodelled`.
- A JPEG 2000 image without `/ColorSpace` whose only `colr` boxes are of a method other
  than 1, 2 and 3, or hold an ICC profile of a data space other than gray, RGB, CMYK or
  Lab, is read as a device space by its 1, 3 or 4 colour channels, with `pdf.by_standard`.
  Ghostscript applies such a profile.
- A JPEG 2000 `colr` box of method 2 that holds no ICC profile leaves the image out, as in
  Ghostscript, now reported as `pdf.gs_repair` instead of `unmodelled`.
- A JPEG 2000 image left out because it has no supported `colr` box and a number of colour
  channels other than 1, 3 and 4, or because the decoded data does not match its header,
  is now recorded with the reason `image_data` and `pdf.gs_repair` instead of
  `unmodelled`.
- `image_work` counts at least one byte per decoded sample of a JPEG 2000 image, up to 8
  times more than before for an image below 8 bits per component. A page near a lowered
  limit may now be refused.
- `Notes::drawn` reports DCT data that end early on every image route, not only for the
  own data of an image XObject: a caller that draws the image passes over the `not_ready`
  entry named in `DrawnNote::was`.

#### ifpdf-info

- The data schema number goes from 14 to 17 by the additions above
  ([info-schema.json](docs/guide/info-schema.json)); `features_shown` is in the output of
  `ifpdf info` too, `null` there.
- A page's `features` no longer lists `annotation_fixed_print` for a `Watermark` with a
  valid `/FixedPrint` on a page with usable media: the page content run now places it on
  the `MediaBox`.
- The elements of the `/OCGs` and `/VE` arrays read for the entries of `forms` are bounded
  by `FORM_ITEMS` in a count of their own (`info.limit`).

#### ifpdf-model

- `OwnField::text` gives the bytes of the whole value, a UTF-16BE mark included, and also
  answers for a multi-line field whose value has the mark.
- `Annotation::placement_on_page` no longer refuses an annotation for NoRotate,
  `/FixedPrint`, `/BM`, the `/CA` or `/ca` of PDF 2.0, the border of a `Link` or an `/AP`
  without `/N`: it places the appearance alone, without the turn, the target media or the
  blend mode. `Annotation::placement` refuses as before.
- The text of the reason `place` in `REASONS` names a shading too.
- The `pdf.oc` and `pdf.gs_reading` messages on optional content cite the tables of ISO
  32000-2.
- `Layers::members` names the groups of a valid visibility expression in place of those of
  `/OCGs`, and `Layers::visible` follows the expression.
- `Layers::visible` returns a value, not an error, for an `/OC` that is null, refers to an
  undefined object or is not a dictionary: the content is visible.
- The count of hiding membership dictionaries in the `transfer.oc_revived` warning follows
  the visibility expression. The `/VE` elements read for the count are bounded by
  `Limits::value_items` of the source; past it the message says "at least" before the
  number.

#### ifpdf-pdfx

- Reasons for what a check leaves unchecked say `not supported yet` where they said
  `queued`: the OPI level of PDF/X-1:2001, and the encryption rules of an encrypted file
  at that level.

#### ifpdf-preview

- `preview_plates_max_k` takes less time: its k x k averaging reads whole rows and runs on
  up to `Options::threads` threads, and at k 1 the rows are only copied. The plates do not
  change.
- Screen-sized windows of two production pages at 144 ppi, a call at k 1 followed by one
  at k 2, 17 threads on a loaded machine, took 1.36 s where they took 2.09, and 0.83 s
  where they took 1.17, with this change and the one in `ifpdf-render` together.
- A call of `preview_plates_max_k` that renders in several passes may keep up to 32 MiB of
  rows while the next pass renders. `Limits::memory` is not charged for them.

#### ifpdf-raster

- `Placement::rows_meeting` of `ifpdf_raster::image` gives a skewed placement only the
  rows whose band box meets `visible` (none for an empty `visible`), not every row.
- `fill_search` and `stroke_search` take one more argument, `within: Rows`, the only rows
  searched (`None`: every row, as before). `Area::Cut` is a set whose pixels are known in
  some rows only; `clip::clip` and `clip::clip_with` never return it.
- The callback of `image::Filter::push_window` returns `std::ops::ControlFlow<()>`:
  `Break` ends the push at that output row, and the filter is of no further use after it.
  `Filter::push` takes the same callback as before.
- `Stroke` has the fields `output_pixel` (1: as before) and `grid` (`Option<Grid>`, the
  pixels of the finished picture on which the straight lines of a smoothed stroke stand;
  `None`: as before). `stroke_reaches` takes `margin: f64`, how far past the widened path
  it looks: half the pixels across a thin segment, which the new `thin_side` gives, and
  that whole number more for a stroke with a grid.

#### ifpdf-render

- The device pixels of large image draws are walked on worker threads, while the paints
  stay in content order on the calling thread, also on a page that renders in one band at
  more than one thread (a small preview), and, for skewed images (neither upright nor
  turned by a quarter turn), on a page that takes the fill list (a large page at a higher
  resolution) and in a window. The output is the same bytes, `Err` values and notes at any
  thread count. A call may use up to `2 * threads - 1` threads, and a draw goes to the
  workers only where `limits.memory` leaves room for what they hold: at most 4 MiB of rows
  a draw in one band without a window, 32 MiB otherwise, and up to 5 MiB for each worker.
  On one production sheet at 17 threads `tiffsep` at 300 ppi took 11.3 s against 21.4, and
  two large windows 5.1 and 2.4 s against 11.2 and 4.7; on a sheet with 812 image draws
  `tiffsep` at 36 ppi took about 9 % less time (one run each). The peak memory of the
  measured windows rose by up to 314 MiB, or about 10 %.
- A render with `Options::window` leaves out the objects that miss the window: a fill,
  stroke, shading, image or glyph whose box, cut by its clip, misses the window's area
  widened by a small margin is in most cases left out, not decoded, converted or drawn. It
  is still processed inside a tiling pattern cell or a Type 3 glyph, when painted with a
  pattern, as Type 3 text, and under some transparency and overprint states. A window over
  a large page with many images renders faster. Pixels are unchanged: every window still
  equals the crop of the whole-page render, and a render without a window changes in
  nothing, records included.
- The records, warnings, repairs and notes of a window render are those of what the window
  processes. An object left out gives none, and a window can pass where the whole page is
  refused by a limit reached only by an object it leaves out (building its clip, decoding
  its image); an image cut to the window reports only on the samples, rows and paints
  inside it. The records of one window are still the same along threads, bands, passes and
  the kept store, but the window is no longer one of the axes along which the
  omitted-object records stay unchanged
  ([Objects a page leaves out](docs/guide/omitted.md)).
- A page record put into the kept store by a window render that left an object out or cut
  a draw serves that window only; one that did neither serves renders without a window and
  windows that hold its window; one put by a render without a window serves only renders
  without a window. The store's prepared page serves the other windows, so a sequence of
  windows of one page (the tiles of a zoom, a pan) still walks the content once.
  `KeptStats::redone` counts a served render that took a shading or image record and then
  refused, and no text show takes a shortcut in place of its glyphs
  ([Repeated renders](docs/guide/embedding.md#repeated-renders)).
- A window render cuts an image draw to the window in more cases, with the output of the
  whole page's crop and a lower `Spent::work`: in every colour space but a tint space
  (`Separation`, `DeviceN`, or `Indexed` or `ICCBased` over one) whose function is not
  proven free of faults; such an image stays uncut in an exact render, so that a fault
  outside the window still leaves it out. Cut draws report notes only on the samples
  inside the window ([Objects a page leaves out](docs/guide/omitted.md)). The rows of a
  skewed image that miss the window are no longer walked in full.
- The window cull, and the speed work of `ifpdf-blend`, draw on ideas from a preview speed
  package by Stanislav Khoffman.
- A `Watermark` annotation with a valid `/FixedPrint` is now placed on a canvas (`-g`,
  `-dFIXEDMEDIA`, `-dPDFFitPage`) relative to the canvas, and, where no target media is
  known (page space), relative to the page's `MediaBox` (ISO 32000-2, Table 193). It was
  left out with a `render.unmodelled` warning. The `pdf.by_standard` note stays;
  Ghostscript ignores the key.
- A DeviceN `/DefaultRGB` space of the calling stream met in a soft mask group is
  substituted as a default of the mask's own stream (8.6.5.6, 11.6.5.1) and drawn, with a
  `pdf.by_standard` note (`/DefaultGray` and `/DefaultCMYK` do not replace in a soft mask
  group). The objects under the mask were left out before.
- `/Interpolate` of an Indexed image over a Lab or ICCBased base, and of a stencil mask
  where transparency is composited, is taken as a hint (8.9.5.3): the object is drawn
  without interpolation, with a `pdf.by_standard` note. It was left out before.
- Font input the standard forbids leaves its show out with a record of the reason `font`
  and a `pdf.content` note that names the clause, no longer a `render.unmodelled` warning:
  a font program outside the bounds of its format (9.9), a Type 3 font without `/FontBBox`
  or `/Encoding` (Table 110), a vertical CID font whose `/W2` does not parse (9.7.4.3,
  Table 115). A show left out for another cause stays `unmodelled`.
- An RGB, CMYK or Lab colour painted in an isolated group nested in a luminosity soft mask
  is drawn for every pair of group colour spaces, also in a nested group inside another
  one; such objects were left out as `unmodelled`. Colours and group buffers go through
  the mask's own internal profiles, as Ghostscript does: 876 of 879 measured mask patches
  equal Ghostscript's, 3 differ by one level, and the measured CMYK shading in a nested
  `/DeviceRGB` group equals Ghostscript's on `tiffsep` and `psdcmyk16`. On `psdcmyk16` a
  nested `/DeviceRGB` group inside a nested `/DeviceCMYK` group differs from Ghostscript
  by 16 of 65535 in the measured case.
- A transparency group drawn inside a soft mask is converted into the mask's buffer by
  relative colorimetric with black point compensation, whatever the rendering intent at
  its `Do`, as Ghostscript does (21 of 21 measured cases), and such a group no longer adds
  to the `pdf.by_standard` warning on the intent at `Do`. Outside a mask the intent at
  `Do` still applies.
- `/Matte` of an image painted in the content of a luminosity soft mask is de-matted by
  ISO 32000-2, 11.6.5.2 and drawn, with no note; it was left out (`unmodelled`). On the
  measured image the picture differs from Ghostscript's by one level in 12 samples at 72
  ppi on `tiffsep`, and beyond one level in up to 25 samples at 150 to 600 ppi.
- `/Matte` of an image over an ICCBased parent space the engine builds no image group of
  (a profile with Lab data in the measured case) is de-matted by 11.6.5.2 and drawn
  through the image's own ICCBased path; it was left out (`unmodelled`).
- A Type 3 glyph with `d0` shown at `/TK false` is composited as one knockout group (ISO
  32000-2, 9.3.8, 11.4.6), each paint with the `ca`, blend mode and soft mask of its own
  state. A paint under a soft mask the glyph sets itself, inside a show under a soft mask,
  is drawn under that mask only, with a `pdf.by_standard` note; Ghostscript applies both
  masks (up to 51 levels in the measured case). It was left out (`unmodelled`) from that
  mask on. On `psdcmyk16` at 72 ppi the measured glyph strips under the show's mask now
  equal Ghostscript's, where they were within one 8-bit step.
- A `d1` glyph whose fills the glyph cache does not collect composes them in one knockout
  group under the show's soft mask, as Ghostscript does in the measured case. Its
  overlapping fills were left out from the first overlap on (`unmodelled`).
- A print `Link` without `/AP` whose `/BS /S` is `/U` draws one line along the bottom of
  its `/Rect` (Table 168), and one whose `/Border` holds corner radii both above 0 draws a
  rounded frame (Table 166), each with a `pdf.by_standard` note; `/S /B` and `/S /I` draw
  the solid frame with a `pdf.gs_reading` note, and one radius 0 leaves the solid frame
  with no note. Ghostscript draws the solid frame in all these cases. These shapes were
  left out (`unmodelled`).
- A print `Link` with `/AP` whose `/Border` is an array with a name or a string item, a
  boolean or a stream, whose `/BS` is a number or a name, or whose `/C` is a string or of
  mixed items is drawn as its appearance alone (12.5.5), with a `pdf.by_standard` note.
  Ghostscript draws nothing of it with an error, or the appearance with a border over it
  for an array with a name or a string item. It was left out (`unmodelled`).
- The NoRotate flag turns what the engine draws of an annotation without `/AP` (a `Text`
  icon, the border of a `Link`) back on a turned page, with a `pdf.by_standard` note, as
  it does for an appearance stream. In a PDF 2.0 file its `/BM` is applied to that
  drawing, and the note that the annotation is drawn from its other entries is
  `pdf.gs_repair`, not `pdf.gs_reading`.
- With `Options::viewer_appearances` off, the render draws none of the appearances a
  reader draws by its own means and records none of them: no `render.unmodelled` warning
  and no record of the reason `unmodelled` for them. Under `-difPDFDraft=true` the black
  step of the command line reports no `render.unmodelled` for a `Link` border any more.
- A JPEG 2000 image without `/ColorSpace` that Ghostscript's own tables do not cover is
  drawn in its own space (7.4.9), through a profile the engine holds: `colr` method 2 with
  the file's profile, EnumCS 16 as sRGB under a default RGB profile that is not the
  recipe's, EnumCS 17 as gray of the sRGB curve where Ghostscript's table does not cover
  it (12 or 4 bits, or an output profile that is not the recipe's), with a
  `pdf.by_standard` note where Ghostscript departs. These images were left out
  (`unmodelled`).
- A tiling pattern painted at `/ca` other than 1 under a soft mask, whose cell names
  `/ca`, `/CA` or `/SMask` in its resources without using it, or paints with a `/BM`,
  keeps the standard's single `ca` (11.6.7) and reports a `pdf.by_standard` note on the
  pattern; Ghostscript applies the `ca` twice (64 of 255 where the engine gives 128 in the
  measured case).
- An image with a `/Mask` stream in a tiling pattern cell, and any image in a cell whose
  resources name transparency, paints the pixels whose centres lie inside it (10.7.4),
  also under a soft mask. The page reports `pdf.by_standard` where Ghostscript's placement
  gives other pixels (256 to 592 pixels in the three measured cases).
- `KeptStats` splits its misses by kind: `image_misses` (image records), `page_misses`
  (page records), `link_misses` (colour links) and `entry_misses` (`KeptDocument::entry`).
  `misses` stays their sum. The struct is `#[non_exhaustive]`, so code that reads it keeps
  compiling.
- An image with its own `/SMask` paints the pixels whose centres lie inside it;
  Ghostscript grows it to whole pixels. Such pages render differently than before, with
  `pdf.by_standard` where the pixels differ; `Options::gs_mode` keeps the grown placement.
- A soft mask of the graphics state stays after the `Q` of a deeper level where an object
  has used it. Ghostscript loses it there. `pdf.by_standard`.
- A stroke after an `/SMask` dictionary without `/G` takes the stroke alpha `CA`;
  Ghostscript takes `ca`. `pdf.by_standard`.
- In a knockout group, an isolated group painted at an alpha other than 1 knocks out also
  where it is painted with opacity 0. Ghostscript leaves what was there.
  `pdf.by_standard`.
- The group of an `Alpha` soft mask follows the same `/CS` rule as that of a `Luminosity`
  mask: for a space that cannot be a group colour space, with `pdf.content`, `/CS` is
  ignored (Lab, ICCBased Lab, Indexed, Pattern, DeviceN) or the object under the mask is
  not drawn (Separation, NChannel).
- New `pdf.by_standard` notes, the output unchanged: a turned or skewed `/BBox` of a soft
  mask group, and a later one-sample-wide or one-sample-high stencil mask under a soft
  mask. Ghostscript paints both larger.
- Glyphs of unknown position caused by a CMap stream that cannot be read (ISO 32000-2
  9.7.5.3) or by a broken embedded font program (9.9) are left out with `pdf.content`
  instead of `render.unmodelled`
  ([Ghostscript compatibility](docs/guide/compatibility.md)).
- Every render with `Options::window` (and `Options::rough_window` off) takes the fill
  list, also in one band. Plates, warnings and refusals do not change, with two exceptions
  on a composed page (transparency) that took one band before: `Spent::memory`, and with
  it the least `Limits::memory` of the call, may differ; and `Spent::pixels` may differ
  when the render is refused, with the same error. So under a memory limit between the two
  least values `preview_plates_max_k` may choose another k; on the pages measured the
  least value did not move. The list costs a cheap page little: 40 fills on 960 x 800 px
  take 1.40 ms instead of 1.26 at 17 threads, and 1.02 instead of 1.08 at one.
- `Limits::cut_page_bytes` bounds the page record of every window render that left an
  object out or cut a draw, as the record grows: past the limit the record is freed and no
  more of it is collected, where a finished record was dropped at the end. Under `0`, on
  one production sheet, the peak memory of the process after one window at 652 ppi, drawn
  at k 1 and then at k 2, fell from 4.7 to 1.8 GiB. The record of a window that holds the
  whole page is not bounded by it and does not leave the store before the other entries.
  `KeptStats::cut_pages_dropped` counts the dropped records, whose prepared page is kept.
  No output changes.
- `ColorLimits::spots` is no longer part of the key of a kept page or of a kept link: a
  page drawn under one spot ceiling serves a render under another, and its links are not
  built again. A page with more spot planes than the ceiling is refused as before, also
  when the store holds it.
- One window over a page of images now uses more of the threads it is given. The colours
  of image rows, and the ink records made from them, are made ahead on `Options::threads -
  1` workers; before, the calling thread made them alone, so 17 threads took as long as 4.
  On two production sheets with their images in `Options::kept`, at 17 threads: a window
  of 2900 x 2304 px at 72 ppi took about 1,190 ms and now takes about 330, one of 3840 x
  2560 px at 144 ppi 1,050 and now 315; on the lighter sheet a window of 3840 x 2560 px at
  72 ppi 660 and now 120. Plates, warnings and refusals do not change.
- This applies to a call with `Options::window`, and to a whole page that takes the fill
  list, for upright and quarter-turned image draws that paint at least 32,768 samples,
  whose decoded rows are already in memory (`Options::kept` holds them), in a gray, RGB,
  CMYK or ICC-based space or an `Indexed` space over one. Images in Separation, DeviceN or
  Lab, images smoothed by `/Interpolate`, images under a `/UseBlackPtComp` that goes
  against `Options::bpc` and rows decoded in the call itself stay on the calling thread;
  [the guide](docs/guide/embedding.md) lists the other cases.
- The workers hold at most 32 MiB of converted rows per draw and a colour map each (1.6
  MiB for an RGB image on four plates), and only where `Limits::memory` leaves that much
  above the live bytes. The process took 60 to 105 MiB more on such windows, up to 140
  with `Options::rough_window`. `Spent::memory` may differ by a few bytes between thread
  counts.
- A call may use more CPU time in all while it returns sooner, since the same work is
  spread over more cores: on the lighter sheet 12 to 19 % more CPU time (22 % with
  `Options::rough_window`) for 77 to 82 % less time, on the other sheet at most 2 % more.
  A page of many small images of few colours gains least: 200 images of 200 x 200 samples
  use about a tenth more CPU time and take about 7 % less time.
- One thread is faster too: the heavier sheet's window at 72 ppi took 3,030 ms at one
  thread and now takes 2,690.
- A window served from the store's prepared page passes the paths, images and shadings
  whose boxes miss it without a visit, on pages with transparency too, where it tested
  each of them before: a small block of a page with many objects is served sooner. Text,
  paints with a pattern or under a soft mask and a few others are still visited one by
  one. The output bytes, `Spent` and the warnings of every window are unchanged.
- `KeptStats::units_skipped` counts the paints passed this way. Before, it counted the
  path and text paints of pages without transparency that the record served
  ([Repeated renders](docs/guide/embedding.md#repeated-renders)).
- A prepared page takes 36 bytes more for each path, image or shading it can pass this
  way: 1.2 MB a resolution on a measured production page.
- The window render that puts a prepared page may take a few per cent longer: about 5 % on
  a measured production page, within the spread between runs.
- The first render of a page at another `Options::ppi` through one `KeptDocument` takes
  the page's ink list from the store instead of reading the content for it once more,
  rough windows and renders without a window too, and so does each later pass of a render
  in several passes (not under `Options::pass_bytes`): on a measured production page the
  first 512 px window at 2304 ppi takes about 0.2 s less. The output bytes, `Spent`, the
  warnings and the refusals are unchanged. `Options::resolution` is part of the ink list's
  key, so a zoom set by it reads the list again. None is kept for a page with a valid
  `/FixedPrint`, a document that reads external files and one opened with
  `Document::open_gs_reading_stop`
  ([Repeated renders](docs/guide/embedding.md#repeated-renders)).
- The ink list is one more entry of the store, in `KeptStats::items` and
  `KeptStats::held`.
- Several first calls at one new zoom level at once through one `KeptDocument` record its
  prepared page once, not once each: the store no longer drops the levels beside it for
  the copies. No call waits for another. If the recording call is cancelled or refused
  after another has started without recording, the next new window there is a first call
  once more.
- The memory of a render under `Options::window` follows the window's size in pixels, not
  the resolution: for one content, in the tests, the peak at 4608 ppi is at most twice the
  peak at 72 ppi for a window of as many pixels, and 2 MiB more. Before, long straight
  sides, clips, composed or pattern-painted paths and text, shadings with a `/BBox`,
  tiling patterns and Type 3 glyphs made it grow with the resolution, to over 400 MiB for
  a 128 × 128 pixel window at 4608 ppi. The pixels are unchanged. Where a cell sets a clip
  or has a turned lattice, and where a Type 3 glyph with `d1` is painted under a clip that
  is no rectangle, the memory follows the size of the cell or glyph; the guide lists what
  still grows with the resolution
  ([Windows of a page](docs/guide/embedding.md#windows-of-a-page)). A window over such a
  region takes longer at 1152 and 4608 ppi: in the measured cases about 1.5 times for a
  tiling over a path in a rough render, up to 2.7 times in the gs mode, 3 times for a
  shading with a `/BBox` and twice for small `d1` glyphs.
- Under a window, a note or a count of pixels painted twice or of parts that overlap, from
  a path, a clip, a text or a shading with a `/BBox`, comes from the window's rows alone.
  `Spent`, the counters and a refusal by `pixels`, `work`, `records` or `memory` may
  differ from before.
- In an exact render under `Options::window`, a fill of a path, without a stroke, by an
  axial or radial shading pattern that misses the window is no longer evaluated where its
  graphics state and its dictionary prove that it would give no omission record, repair,
  refusal, warning or colour count. The pixels and the records are unchanged but for one
  warning, which does not arise for such a fill: `pdf.by_standard` for a stitching
  function whose input falls exactly on a value of `/Bounds`. A window over a page with
  many such fills outside it renders faster: on a measured production page in a little
  over half the time.
- For a fill left out so, the work counters of `Spent` are lower: `work`, `memory`,
  `pixels`, `records`, `edges`, `shade_pieces`, `color.function_ops` and `color.memory`. A
  limit on them is reached later or not at all, so a window refused before with
  `render.limit` may now render. `KeptStats::shadings` no longer counts such a fill. A
  fill of this kind that is still processed may count slightly more `work`, `memory` and
  `color.decoded` than before.
- A fresh exact window (`Options::window`, not `Options::rough_window`) can be slower
  where small clips lie inside a tall clip that is no rectangle: the tall clip is now read
  over all its rows, a block at a time, never held whole. On a measured page of 1,000
  clips in triangles the window that fills `Options::kept` went from 34 to 166 ms at 576
  ppi and from 0.3 to 1.1 s at 4608 ppi; windows served from the store are not slower
  there.
- A window may now search objects outside it: for the first one that used a soft mask, to
  give the soft mask notes as the whole page does, and for the first one that paints on
  the page, which decides how later groups are rounded. Outside the gs mode a render makes
  up to four such searches; past them the note is not given
  ([The contract](docs/guide/omitted.md#the-contract)). On measured pages under soft masks
  a window took up to about 0.1 s longer at 4608 ppi, a served one too.
- `Spent` and `KeptStats::units_skipped` of a window may differ from before.
- Two grouping keys have new values: `Missing::task` of the repairs that fail a page is
  `gs-repair`, and `PROOF_TASK` is `Soft proof`. The keys are never printed: the words of
  `task_words`, the messages and the reports are the same.
- A window over an image or a stencil mask with `/Interpolate true` is filtered for the
  part the window holds, not for the whole visible image, and costs far less; its samples
  are the same. On a measured page of one 2160 x 2160 RGB image over 2160 x 2160 pt, a
  fresh window of 512 x 512 pixels at 144 ppi went from 0.9 s to 59 ms at k 1 and from
  11.3 s to 172 ms at k 4. A fresh window still decodes the image whole.
- `Spent::work`, `Spent::pixels` and `Spent::memory` of such a window are lower;
  `Spent::image_work`, which counts the decode, is not.
- The `pdf.by_standard` warnings on DeviceGray converted to K, and their counts, now
  follow the samples such a window converts: a window may lack a warning it gave before,
  or count fewer events. The warnings of the whole page are the same.
- A window is still filtered as before for a draw in a tiling pattern cell, in a tiling
  pattern collected as a region or in a Type 3 glyph, and for an image in a tint space
  whose function may fault.
- Whole pages with such images and stencil masks render somewhat faster: by 5 to 15 % on
  measured pages at 144 ppi.
- Pages with images turned by other than a quarter turn render faster, the samples the
  same: on a measured page of six CMYK images of 2850 x 2200 turned by 7 degrees, with
  soft masks from 2.1 to 1.3 s at 110 ppi and from 10.1 to 5.1 s at 300 ppi, opaque ones
  from 5.3 to 3.7 s at 88 ppi.
- A window at a very large scale renders faster, the samples the same: on measured
  production pages a window of 3456 x 2160 at 4608 ppi from 3.0 to 1.7 s where the page
  has many clips taller than the window's memory allows to hold, and from 0.68 to 0.39 s
  with 2 x 2 smoothing (1.67 to 1.15 s with 4 x 4) where rectangular clips lie around tall
  clips of other shapes; one of 4352 x 3072 at 1152 ppi from 0.67 to 0.58 s where few
  commands paint large areas; one of 4352 x 2816 at 4608 ppi from 542 to 377 ms where
  heavy bands are painted on several threads, which holds for whole pages too. The rows of
  images and the pieces of shadings are found faster as well.

#### ifpdf-text

- `page_text` lists the text of a `Watermark` with a valid `/FixedPrint`, placed on the
  page's `MediaBox`; the `text.annotation` warning for it is now raised only on a page
  with no usable media.

#### ifpdf-transform

- Colour conversion reads an image's `/SMask` and `/Matte` as the render does: a `/Matte`
  that is not an array of numbers is read as absent (ISO 32000-2, Table 144), with a
  `pdf.content` warning, and the image is converted instead of stopping with
  `transform.matte`. An image whose `/SMask` dictionary the standard forbids, which the
  render does not draw, is converted as without `/Matte`.
- A run with `keep_unconverted` counts `limits.work` over all its repeats.
- `run` takes `annotations` together with `flatten`: the annotations are written first,
  and the flattening sees them. Before, it refused (`transform.not_ready`).
- With `colors`, `black` or `inks`, what the engine draws of an annotation is written
  before these steps, which see it as page content.

### Fixed

#### ifpdf

- The text of the warning `preview.equivalent`, which the previews and the print proof
  (`-difPDFProof`) give for a plate without a CMYK equivalent, no longer gives draft mode
  as the cause: the warning also comes where an equivalent cannot be computed, for example
  from a tint transform that gives fewer results than its alternate colour space needs.
- A `Widget` takes `/DA`, `/Q` and `/Ff` from its `/Parent` chain; before, a `/Parent`
  value was ignored without a record.
- A `/CA`, `/ca` or `/BM` whose reference chain loops no longer refuses the page or leaves
  the annotation out without `-dPDFSTOPONERROR`: it is drawn as Ghostscript draws it, with
  a `pdf.gs_repair` note where the key is read. A `Highlight` gets no note, and a few
  kinds are not drawn yet, listed in [Diagnostic codes](docs/guide/codes.md).
- `pdfwrite -dPreserveAnnots=false` converts what the engine draws of an annotation
  without `/AP` by `-sColorConversionStrategy`, `-dBlackText` and `-dBlackVector`, as
  Ghostscript does; before, it wrote it in the colour of the file, with exit 0 and no
  message.
- `pdfwrite -dPreserveAnnots=false` gives the `pdf.by_standard` note of a `Link` with
  `/AP` and a border, which it wrote without one before.
- `pdfwrite -dPreserveAnnots=false -dPDFSTOPONERROR` no longer stops on a broken `/Border`
  of a `Link` after a cut of the page content, as Ghostscript.
- A shading in an `/Indexed` space whose table is shorter than the standard requires is
  drawn, the missing bytes as 0, with `pdf.gs_repair`, at `sh` and in a shading pattern;
  it was left out. Ghostscript also takes the end-of-line bytes before `endstream` into
  the table of an unfiltered stream, so a few levels can differ there.
- A type 5 lattice whose data end inside a row, after at least one whole row, is drawn
  with `pdf.gs_repair`: the whole vertices of that row, then the vertex above the first
  missing one, where the row ends. It was left out. Samples along the slanted edge of that
  row can differ from Ghostscript by a few levels.
- Under `-dPDFSTOPONERROR` a short `/Indexed` table and a cut lattice still refuse the
  page, also where Ghostscript exits 0: a short table in a shading pattern or a soft mask,
  and a cut lattice at `sh`.
- A mesh shading whose `/Decode` has an odd length, or lacks the pair of its function's
  `t`, is read with 0 for the missing numbers, as Ghostscript reads it, with
  `pdf.content`. An odd length left the shading out; without the pair of `t` nothing was
  drawn.
- A page is no longer refused for an annotation's `/OC` that is null, undefined or not a
  dictionary, for an undefined `/OC` of an XObject or of an appearance stream, for an item
  of an OCMD's `/OCGs` that refers to a null object, or for a `/Type` of an `/OC`
  dictionary that refers to an undefined object.
- A null `/OC` of an XObject or of an appearance stream is read as no `/OC`, without a
  `pdf.gs_repair` warning, and does not stop the page under `-dPDFSTOPONERROR`.
- A key of an annotation without `/AP` whose reference chain loops ends that annotation
  with `pdf.gs_repair`, or is passed over, where a loop in `/C`, `/Border`, `/L`,
  `/Vertices` or `/Open` refused the page (`pdf.malformed`).
- `-dBlackText` and `-dBlackVector` on a raster device no longer warn of extra operands of
  an operator the engine itself added, where page content ends in operands without an
  operator.
- With anti-aliasing (`-dGraphicsAlphaBits` or `-dTextAlphaBits` above 1, `-difPDFProof`
  included, and `pngalpha`) a line of width 0, and a line thinner than one pixel under
  `/SA true`, is one pixel thick, as without anti-aliasing; before, it was a fraction of a
  pixel thick and pale. Straight horizontal and vertical lines of width 0, and under `/SA
  true` those of any width, stand on whole pixels of the output: `1 w` under `/SA true` at
  72 ppi is one pixel, two without anti-aliasing. Dashes, and lines shorter than one
  pixel, stay paler than without anti-aliasing. Ghostscript draws the line of width 0 one
  sample thick and places such lines on the samples: with 4 alpha bits that `1 w` lies on
  two pixels there. `0 w` is now darker than a nonzero hair line such as `0.1 w` without
  `/SA`; both follow the standard. Output changes on pages with such lines. What stays as
  before: [Ghostscript compatibility](docs/guide/compatibility.md).

#### ifpdf-content

- An unfiltered inline image with bytes between its W·H bytes and `EI` is drawn from the
  W·H bytes after `ID`. The other bytes are skipped; Ghostscript runs them as operators.
- An unfiltered inline image with no `EI` of its own is drawn from its W·H bytes, and the
  content is read on right after them. Before, the image of either of these two shapes was
  left out, or the content after it was lost.
- An unfiltered inline image whose `/L` or `/Length` holds and is less than W·H is drawn
  with those bytes, and the rows after them stay unpainted; Ghostscript ignores the key
  and fills them with the content after `EI`. Before, it was left out.
- An inline image whose data are whole in one part of `/Contents` and whose `EI` is in the
  next one is drawn without a note. Before, it was left out as cut by the boundary.

#### ifpdf-cos

- A stream whose `/F` is a name, a number, an array or a dictionary without a file name
  has no data (`pdf.external_file`): in an image, a mask, a form or a content part it is
  never the short name of `/Filter`. What needs the stream is skipped and the page drawn;
  under `-dPDFSTOPONERROR` a form or a content part still stops the page, as in
  Ghostscript. Before, the page could be refused (`pdf.unsupported` or
  `render.not_ready`).
- `/F null` and an `/F` that refers to no object are no `/F` (ISO 32000-2, 7.3.9, 7.3.10):
  drawing reads the stream from the input. Ghostscript draws nothing of such a stream.

#### ifpdf-geometry

- The groups of an `/OCGs` written as a reference to an array are named, and `BDC` with
  more than two operands is read by its last two.

#### ifpdf-image

- An image with a soft mask (`/SMask`) in `/DeviceCMYK` or `/DeviceRGB`, on a page that
  replaces that space with `/DefaultCMYK` or `/DefaultRGB`, is drawn whole. Before, a part
  of its rows, or all of them, was missing, and `omitted` did not tell of it.

#### ifpdf-preview

- With anti-aliasing (k 2 and 4) a line of width 0, and a line thinner than one pixel
  under `/SA true`, is one pixel of the picture thick, as at k 1; before, it was 1/k of
  that and pale. A straight horizontal or vertical line of width 0 is one full pixel, and
  under `/SA true` such lines of every width are full pixels, the number nearest the width
  and at least one: `1 w` at 72 ppi is one, `1.5 w` two; before, `1 w` lay on two pixels.
  Dashes, and lines shorter than one pixel, gain the same k times but stay paler than at k
  1. The k a preview falls back to under its limits does not change.
- A line of width 0 exactly on the bottom edge of the page, or on the right edge where the
  page is a whole number of pixels wide, which k 1 does not show, is drawn in the last
  pixel. Where the page ends in a part of a pixel that the picture drops (the right edge
  of A4 at 72 ppi, the top of a page 100.3 pt high), such a line, pale before, is not
  drawn, as at k 1.
- An area hatched with touching strokes stays solid: a line that touches one of the last
  two parallel ones is widened to meet it, by a pixel at most, where whole pixels would
  leave a gap. Touching strokes drawn in another order can show a gap of a pixel.
- As before stay: a path with a slanted or curved piece, a path with a line on or within a
  pixel of an edge of its clip (such as table cells clipped to themselves), a path of more
  than four straight lines one of which is shorter than a pixel, Type 3 glyphs, stroked
  text, pattern cells, and nonzero widths without `/SA`. The ends of dashes, and of
  separate lines shorter than 8 pixels, can be gray, and so can a line in an edge pixel
  that the k-times raster holds only in part.
- Pictures and hashes kept for k > 1 change on pages with such lines; at k 1 these lines
  stay byte for byte.

#### ifpdf-raster

- A very thin vertical line (about 1/128 of a pixel or less, width not 0) that lies
  exactly on the edge between two pixels is drawn. Before, it left no pixel. A horizontal
  line of that width on an edge now covers the pixels on both sides of it, as a wider line
  does.

#### ifpdf-render

- An 8-bit image over an ICCBased space whose profile holds Lab data, drawn on `png16m`,
  had its Lab values read as plain 8-bit samples and came out saturated; they are read as
  Lab data now (144 pixels of the measured image differed from Ghostscript's up to 191
  levels, now none).
- An image with `/Matte` whose own `/SMask` Ghostscript does not draw (a mask whose data
  do not inflate) builds no image group, so the page no longer adds the `pdf.by_standard`
  note on the rendering intent at `Do` for it.
- A render whose window holds the whole page (a viewer's overview) is served from
  `Options::kept` when it repeats, at any height of the window and any thread count. A
  page painted in one band (a small page, or any page at one thread) put no record before,
  so every repeat walked the page again: on one production sheet at 36 ppi (595 x 806 px,
  17 threads) a repeat took about 1,015 ms and now takes about 165. A page rendered
  without a window in one band and a render in several passes still put no record.
- The place of an omitted soft mask in a render with a store is that of a render without
  one.
- A DCT image, image mask, `/Mask`, `/SMask` or inline image whose data end inside a scan,
  baseline or progressive, is drawn as far as it decodes, with `pdf.gs_repair`, also under
  `-dPDFSTOPONERROR`. Before, such an image could be reported as left out, and an image
  under such a mask or soft mask was left out. The output differs from Ghostscript's in
  the block, or the row of blocks, where the data end; after cut DCT data of an inline
  image Ghostscript also takes the content after `EI` as image data.
- An image or image mask whose external file, or that of its `/Mask` or `/SMask`, gives no
  data or is over the image work of the page is left out with `pdf.external_file` and a
  record `external_file`, and the page is drawn. Before, the page could be refused
  (`render.not_ready` or `render.limit`).
- An image under a `/Mask` stream without `/Filter` whose data are in an external file is
  drawn through that mask. Before, the image was left out.
- `Limits::memory` now counts the pixels of each glyph while they are joined, for a
  showing that a shading pattern strokes without filling it (`Tr` 1, 5). Before, a long
  showing held them outside the limit. Near the limit it may now be refused with
  `render.limit`, and `Spent::memory` may differ.
- An exact window, fresh or served from `Options::kept`, paints what the whole page
  paints: a clip inside a larger clip does not lose or move a pixel at the end of a span;
  a shading pattern inside a Type 3 `d1` glyph is cut by the glyph's box; at 16 bits a
  first object of the page outside the window leaves no sample one unit off, but where
  that object paints nothing, a broken image say
  ([Windows of a page](docs/guide/embedding.md#windows-of-a-page)). A served window gives
  the notes of the same window rendered fresh, and an exact window gives no
  `pdf.by_standard` note that the whole page does not give on a soft mask in force after a
  `Q`, an image's `/Mask` that cancels the mask of the graphics state, a pixel touched
  twice by one fill or stroke, or a text knockout group composed with Normal at alpha 1.
- A window over a large image with `/Interpolate true` at a high resolution is no longer
  refused with `render.limit` (`work`) for filtering what lies outside it: on a measured
  page of one 2160 x 2160 image, a window of 512 x 512 pixels at 4608 ppi takes 59 ms.
- A cancelled render (`render.cancelled`) stops sooner inside a filtered image or a
  stencil mask: the longest stop measured there went from 106 to 3 ms.
- A page with an image turned by other than a quarter turn, inside a group whose space is
  an ICC profile, no longer takes minutes: the time does not depend on the size of the
  profile any more. On a measured page of four CMYK images of 1200 x 900 with soft masks,
  turned by 7 degrees, with a CMYK profile of 1 MB at 110 ppi, it went from 424 to 1.2 s.
  The samples are the same.

### Removed

#### ifpdf-content

- `formatted_lines` and `own_text_content` are no longer exported.
- `Sink::mask_left_out`: a sink no longer hears of a soft mask left out.

#### ifpdf-image

- `smask::soft_mask` and `smask::SoftMask`, whose place `smask::read` and `smask::Soft`
  take, and `Scan::region_area`.

#### ifpdf-info

- `text`; `ifpdf_model::text` reads a PDF text string.

#### ifpdf-raster

- `Placement::first_sample` of `ifpdf_raster::image`: a window no longer keeps the records
  of samples it does not process.

#### ifpdf-render

- `KeptStats::units_jumped`: a served render no longer replays the end of a page in place
  of its units.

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
