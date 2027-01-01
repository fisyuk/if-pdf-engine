# What the engine does

This page lists what ifPDF Engine does, area by area, and how each feature is reached:
through the command line (`ifpdf`: a device, a switch or the `info`
subcommand) or only through the Rust API (a crate of this repository, named in
brackets). Where a feature is not there yet, the page says how the engine answers
instead: the error or warning code it reports. Every code is described in
[Diagnostic codes](codes.md); devices and switches are in the
[command line](cli.md) page and the [full help](cli-help.txt).

## Reading

- Its own PDF parser: objects, classic and stream cross-reference data, files with
  incremental updates (`ifpdf-cos`). Every command reads its input with it.
- Stream filters Flate, LZW, ASCII85, ASCIIHex and RunLength, with a budget on decoded
  bytes (`ifpdf-cos`); a stream over the budget stops reading with `pdf.limit`.
- The document model: pages, page boxes, resources and their inheritance, annotations,
  optional content (`ifpdf-model`).
- Print settings of the document: output intents, those of a page too (library call
  `Document::page_output_intents`), which annotations are printed, PDF 2.0 files
  (`ifpdf-model`).
- Damaged input gives an error, never a crash: `pdf.malformed` when the file cannot be
  read. Encrypted PDF is refused with `pdf.encrypted`.
- The content interpreter: graphics state, drawing events and the inks a page uses
  (`ifpdf-content`).
- File facts without rendering: inks with their mixing hints, fonts, images, ICC profiles
  of drawing, output intents of the document and of single pages, transparency, layers (with
  the ISO 19593-1 processing step each names) and
  their configuration for a layer panel (order, radio groups, locks), and the alternate layer
  configurations (`/Configs`) with the states of each layer. On the command line
  `ifpdf info input.pdf` prints them as JSON (`ifpdf-info`); a report over a limit stops with
  `info.limit`. On request, the raw catalog, XMP, output-intent and `/PieceInfo` trees, and
  the halftones painted with per page, with the inks and boxes painted under them, and the inks
  painted under each set of layers, by page, the features of pages where optional content hides
  something with all of it shown, and the Form XObjects each page paints with their
  boxes, their placements, the optional content at each and whether it prints, with the raw
  `/PieceInfo` tree of a form (library calls `info_request` and `form_piece_info`). Through the
  API,
  the gathering stops on the cancel flag with `info.cancelled`.
- The text of a page as a list, without rendering (`ifpdf-text`, library call `page_text`):
  for each text show its font and the substitute drawn instead, the effective size in points,
  the angle, the rendering mode, the heights of a lower case letter and of a capital, the
  place, outline box and Unicode of each glyph, and what it lies in (a form, a pattern cell, an
  annotation). It is not a command of the command line; the `txtwrite` device writes text as
  Ghostscript does.

## Rendering to plates

Every raster device of the command line draws pages with this renderer
(`ifpdf-render`, `ifpdf-raster`, `ifpdf-color`).

- A comparison bench: the test suite renders synthetic pages with the engine and with
  Ghostscript 10.08.0 and compares the plates (`gsref`, a development tool that is not
  part of the program).
- Paths: filling and clipping (`ifpdf-raster`).
- Strokes and dash patterns: geometry, stroke adjustment (`/SA`) and thin lines by
  ISO 32000-2 (`ifpdf-raster`).
- Colour: DeviceGray, DeviceRGB, DeviceCMYK, ICC-based spaces, Separation, DeviceN,
  Indexed, functions and overprint (`ifpdf-color`, `ifpdf-icc`).
- Where Ghostscript and the standard disagree, the engine follows the standard and
  says so with the warning `pdf.by_standard`; see
  [Ghostscript compatibility](compatibility.md).
- Images: DCT, JPEG 2000, JBIG2 and CCITT data, masks, `/Decode`, 16-bit samples,
  interpolation (`ifpdf-image`, `ifpdf-jpeg`, `ifpdf-jpx`).
- Text: Type 1, TrueType, CFF (including OpenType CFF2) and Type 3 fonts through FreeType,
  every text rendering mode (`Tr`), text used as a clip (`ifpdf-font`, `ifpdf-freetype`).
- Stroked text (`Tr` 1, 2, 5 and 6), also when it clips; where text is drawn by the
  standard rather than as Ghostscript draws it, one warning says so.
- Glyph widths of CID-keyed CFF fonts.
- Fonts that are not embedded: simple fonts get a substitute chosen by the font flags,
  with widths fitted to the PDF; `Symbol` and `ZapfDingbats` get the engine's own Type 1
  substitutes, with their standard encodings and the widths of the Adobe core font
  metrics; predefined Adobe CMaps and embedded CMap streams, with `usecmap`; CID fonts
  without a glyph or not embedded are drawn with a bundled CJK substitute (`ifpdf-font`).
  The `info` report gives the CMap of each font; [fonts and colour
  profiles](resources.md) lists what is bundled.
- Axial and radial shadings (types 2 and 3) (`ifpdf-render`).
- Function-based and mesh shadings (types 1 and 4 to 7), and strokes painted with a
  shading.
- Rare shading cases: sampled functions with two inputs, `Order 3`, more than eight
  outputs, Lab and ICC spaces with a `Range` outside 0 to 1, an ICC space with such a
  `Range` in a soft mask too (read as Ghostscript reads it, with `pdf.gs_limit`).
- Transparency: groups, soft masks, blend modes (`/BM`), spot inks, text and images with
  their `/SMask`, strokes and shadings inside groups, the SoftLight blend mode at 8 and
  16 bits (`ifpdf-blend`).
- Optional content (`/OC`) and the choice of printed annotations; on raster devices
  `-dShowAnnots=false` leaves annotations out and `-dPrinted=false` draws the annotations
  and layers of the screen. Through the API a render also takes a caller's layer states, or
  draws without optional content.
- The two pages of a viewer (`AnnotationChoice`): without the comments, for every reading, and
  with them, for showing; `ifpdf_geometry::markup_on_screen` gives the boxes where the two
  differ.
- Annotation appearances (`/AP`) on the plates; form fields without an appearance are
  drawn as Ghostscript draws them.
- Anti-aliasing and an sRGB or gray preview made from the plates, written as PNG or
  JPEG, all with the engine's own renderer (`ifpdf-preview`). On the command line this is
  the print proof: `png16m`, `jpeg`, `pnggray` and the other 8-bit devices marked `*` in the
  help draw a file made for print (overprint, or a claim to PDF/X for a press that is not RGB
  or gray) that way, without a switch, and any other file in the device colour space by the
  standard, the device profile in the file.
  `-difPDFProof` asks for the proof of every file, `-difPDFProof=false` of none.
- Fill and stroke (`B`) with a shading pattern, and overprint inside a shading
  transparency group, match the Ghostscript output.
- Patterns: a tiling cell and a shading pattern are drawn from the graphics state of the
  stream in which the pattern became the colour (ISO 32000-2, 8.7.3); text filled or
  stroked with a pattern; forms without `/Resources`. Text and paths painted with a
  pattern under transparency (`Tr` 2, `B`, `b`) are drawn in an implicit group.
- Colour inside transparency groups: Separation and DeviceN with process colorants,
  the `All` colorant, a soft mask group whose `/CS` is a CIE-based space,
  `/DefaultGray`, `/DefaultRGB` and `/DefaultCMYK` in the content of a soft mask.
- Images painted with overprint under a soft mask, with and without spot inks; a
  luminosity mask with a CIE-based `/CS` is drawn without colour management, with a
  warning for Lab.
- Cases found in public test sets: WinAnsi encoding, strokes inside a `d1` glyph,
  Multiple Master Type 1 fonts, signature and button widgets without an appearance,
  cross-reference generations above 65535, `/DefaultRGB` taken from the resources of
  the current stream.
- No "cannot do" refusals for the SoftLight blend mode, for `/DefaultGray`,
  `/DefaultRGB` and `/DefaultCMYK` (ISO 32000-2, 8.6.5.6) and for tiling patterns.
- Transparency at 16 bits per sample, for 16-bit plates (`ifpdf-separate`; on the
  command line `tiff64nc` and `psdcmyk16`).
- Rendering in bands at device resolution (1200 to 4000 ppi): memory use does not grow
  with the resolution, plates are written to TIFF or BigTIFF as they are drawn, and
  bands are painted on all cores.
- A window of a page: one rectangle of the page raster rendered alone, every pixel equal
  to the whole-page render at that pixel, so tiles butt with no seam (outside
  [two cases](embedding.md#windows-of-a-page)); its buffers follow the window, past the
  page it shows paper (`Options::window` of `ifpdf-render` and `ifpdf-separate`, and the
  previews; [using the engine as a library](embedding.md#windows-of-a-page)).
  On the command line `-c "<</PageOffset [x y]>> setpagedevice" -f` makes no window: it
  moves the page on its canvas by any fraction of a pixel, as Ghostscript does, on the
  contone raster devices (`Options::translate` of `ifpdf-render` and `ifpdf-separate`).
- The whole media box: a page, or a window of it, drawn with what lies outside its CropBox
  (`Options::crop_clip` of `ifpdf-render`;
  [using the engine as a library](embedding.md#windows-of-a-page)).
- A page drawn turned by any angle from -45 to 45 degrees, at full sharpness, to lay it over
  another (`Options::turn` of `ifpdf-render`, and the previews;
  [using the engine as a library](embedding.md#a-page-turned-by-an-angle)).
- A page drawn without chosen objects, each named by its operator and the forms around it
  (`Options::left_out` of `ifpdf-render`; `ifpdf-geometry` and `ifpdf-text` leave them out too;
  [using the engine as a library](embedding.md#paints-left-out-by-name)).
- Inks hidden and recoloured on screen without a new render: the composite of chosen plates
  in 16 bits of a wide RGB, the spot inks in the colours the file gives them (`spot_colours`
  and `ScreenLink` of `ifpdf-preview`;
  [using the engine as a library](embedding.md#inks-hidden-and-recoloured)). Through a print
  profile of five to seven inks, the further inks go through the profile together with the
  process ones (`ScreenLink::with_profile`;
  [a print profile](embedding.md#a-print-profile-of-five-to-seven-inks)).
- Render keys on the raster devices: `-dFILTERIMAGE`, `-dFILTERTEXT` and
  `-dFILTERVECTOR` leave out the objects of a kind; `-dOverprint=/disable` paints
  every object without overprint (on the RGB and gray devices in the print proof, and overprint
  alone does not choose the proof then); `-dNOTRANSPARENCY`, with any value, paints without opacity, blend
  modes and soft masks.
- Colour keys on the CMYK raster devices: `-dRenderIntent` replaces the rendering
  intent of every object; `-sVectorICCProfile`, `-sImageICCProfile` and
  `-sTextICCProfile`, with the intent, black point and black preservation keys of the
  same three kinds, set the conversion of the objects of one kind; `-sProofProfile`
  converts every colour through a proof profile on the way to the output profile;
  a page with transparency is composed in the space of the proof profile;
  `-dKPreserve=1` or `2` preserves black where CMYK object colour is converted.
  `-sDeviceLinkProfile` sends the process plates of the rendered page through a CMYK to
  CMYK device link profile; spot plates stay as they are.
- `-dBlackText` and `-dBlackVector`, with `-dBlackThresholdL` and `-dBlackThresholdC`,
  on the raster devices: near-black text and vector objects become pure K, or the black
  of the RGB or gray device, before the page is drawn, by the same rules as on `pdfwrite`.
- Colour by the standard (clauses of ISO 32000-2):
  - DeviceGray, Lab with its `/WhitePoint` (8.6.5.4), CalRGB and CalGray through a
    version 4 profile, Indexed (8.6.6.3) and overprint mode 1 (8.6.7);
  - the rendering intent of a transparency group outside a soft mask (11.6.6), and an
    unknown `/Intent` read as RelativeColorimetric (8.6.5.8);
  - ink names: `N`, `No`, `Non` and the empty name are inks with their own plate, only
    `All` and `None` are special (8.6.6.4); Cyan, Magenta, Yellow and Black of a
    Separation or DeviceN without `/Process` are the process inks (8.6.6.4), and the
    `/Process` `/Components` of an NChannel space are process components by place
    (8.6.6.5);
  - an ICCBased space whose profile cannot be used paints through its `/Alternate`
    (8.6.5.5);
  - a form without `/Resources` takes its names from the page (7.8.3);
  - the blend modes Hue, Saturation, Color and Luminosity in real numbers (11.3.5.3);
  - a page group whose `/CS` differs from the output composes the page in that space
    (11.4.7), and device colour in a group with an ICCBased `/CS` is read in the
    group's space (11.7.2);
  - `/UseBlackPtComp` of the graphics state (8.6.5.9), and black point compensation by
    ISO 18619 at the Perceptual and Saturation intents.

  [Ghostscript compatibility](compatibility.md) lists where Ghostscript is known to
  differ.

## Separations

- CMYK plates as TIFF (LZW), PNG or JPEG files, 8 or 16 bits per sample
  (`ifpdf-plates`, `ifpdf-separate`), or as the channels of one PSD file per page. On the
  command line `tiffsep` writes 8-bit TIFF plates, LZW-compressed or, with
  `-sCompression=none`, uncompressed, and `psdcmyk` and `psdcmyk16` write the plates of
  a page as the channels of a PSD file at 8 or 16 bits; PNG, JPEG and 16-bit TIFF plates
  are in the Rust API only.
- Spot inks: a plate for each spot ink, and spot inks in the composite through their
  CMYK equivalents.
- A composite CMYK image built from the process plates, spot colours through their
  alternate colour space: `tiff32nc`, `tiff64nc` (16 bits), `pamcmyk32` and `jpegcmyk`. A
  document in which a spot ink takes part in overprint is drawn there as in print, without a
  switch ([overprint of a spot ink](output.md#overprint-of-a-spot-ink)); `-difPDFProof=false`
  turns that off.
- Downscaling: the page rendered at `-r` and each block of N × N pixels reduced to one,
  plates and composite (`-dDownScaleFactor=N`, N from 1 to 8, on `tiffsep`,
  `tiffscaled32`, `psdcmyk` and `psdcmyk16`; `jpegcmyk` takes only 1), and the pixels of
  the RGB and gray devices `tiffscaled24`, `tiffscaled8`, `png16m`, `pngalpha`,
  `png16malpha`, `pnggray`, `jpeg` and `jpeggray`, and summed before the error
  diffusion on `tiffscaled`, `pngmonod` and `tiffscaled4`; in the Rust API —
  the `downscale` field of the separation options, where the JPEG composite above N = 1
  is not compared with Ghostscript.
- A fixed canvas (`-g`, `-dFIXEDMEDIA` with `-sPAPERSIZE`, `-dDEVICEWIDTHPOINTS` or
  `-dDEVICEWIDTH`), a resolution per axis and fractional (`-r150x300`, `-r100.5`) and a
  page fitted to the canvas (`-dPDFFitPage`, `-dFitPage`) on every raster device; in the
  Rust API —
  the `resolution` and `media` fields of the render and separation options.
- An object of a kind the engine does not draw yet, where the standard allows it, is left
  out and the rest of the page is drawn: the page carries a `render.unmodelled` warning
  that names the kind and a record of the reason `unmodelled`
  ([Objects a page leaves out](omitted.md)). A page that uses something else rendering
  does not support yet stops with `render.not_ready`; with `-difPDFDraft` it is skipped
  instead and listed in `render.draft` warnings.

## Documents and writing

- A document is opened, changed and saved; changes are grouped in transactions that roll
  back as a whole (`ifpdf-model`). A document with a certification signature that forbids
  changes (DocMDP, P = 1) is not written incrementally with changes.
- Full writing: untouched objects are copied as raw bytes with their object numbers (new
  numbers in a linearized file, and where pages are left out and more numbers would be free
  than used), the first string of `/ID` is kept, and the same input gives the same bytes
  (`ifpdf-cos`). On the command line `pdfwrite` writes this way.
- Incremental writing: the original file as is, plus a new section (Rust API).
- Compressed streams of the engine's own, object streams and cross-reference streams in
  the output.
- Writing only the objects reachable from the document; with `pdfwrite`, objects of
  pages left out are not written.
- pdfmarks in `-c` or in a definition file: a crop for all pages (`/PAGES`), the boxes of a
  page (`/PAGE`), document information in Info and XMP (`/DOCINFO`), bookmarks (`/OUT`) and
  the way the document opens (`/DOCVIEW`).
- The command line: Ghostscript-style switches and their classes, `-c`, `@` files, exit
  codes; devices `nullpage`, `pdfwrite` (joining inputs, page selection, page boxes,
  `-dNoUserUnit`), `tiffsep`, `tiff32nc`, `tiffscaled32`, `tiff64nc`, `pamcmyk32`,
  `psdcmyk`, `psdcmyk16`, `jpegcmyk`, `inkcov` and `ink_cov`, where a PDF/X
  file goes through its own output intent (`-dUsePDFX3Profile` for any other file); the
  1-bit devices `tiffsep1`, `tiffscaled4`, `pbmraw`, `pngmono`, `pngmonod` and
  `tiffscaled` (the default screen or the error diffusion of the 8-bit image); the
  print proof on RGB and gray devices (among them `tiffscaled24` and `tiffscaled8`) for files
  made for print and with `-difPDFProof`, and output in the device colour space for the others; its own version and help; the [diagnostic codes](codes.md).
- Whole-document changes of the kind Ghostscript's `pdfwrite` makes:
  - downsampling and recompressing images (`ifpdf-downsample`), in the Rust API also of a
    list of chosen images and inline images alone; on the command line the
    `pdfwrite` switches `-dDownsample*Images`, `-d*ImageResolution` and the image
    filter switches; an image they would change and it cannot convert (for example JPEG 2000 it
    cannot write back, damaged data, an inline image whose new data would hold `EI`) stops the run with
    `transform.image_kept`, naming the images; with `-difPDFKeepUnconverted=true` the
    images are left as written, with a warning of the same code;
  - the `pdfwrite` sets `-dPDFSETTINGS=/screen`, `/ebook`, `/printer`, `/prepress` and
    `/default` ([what each set does](output.md#-dpdfsettings));
  - transparency flattening (`ifpdf-flatten`, Rust API): finding transparency,
    neutralising leftover transparency keys, a raster of a flattened page with its spot
    inks; parts that are not available yet stop with `flatten.not_ready`. On the command
    line it runs when `pdfwrite` writes a version below PDF 1.4 and under
    [`-dHaveTransparency=false`](output.md#-dhavetransparencyfalse), into DeviceCMYK,
    DeviceRGB or DeviceGray, with the profiles, the rendering intents, the black point
    compensation, the black preservation and the `-r` of the command line, and with the
    printed annotations drawn in;
  - removing overprint, transfer, black generation, undercolour removal and halftone
    settings from the graphics states of `pdfwrite`
    ([the keys](output.md#removing-device-settings));
  - turning pages by the direction of their text, on `pdfwrite`
    ([`-dAutoRotatePages`](output.md#-dautorotatepages));
  - keeping, removing or stamping annotations into the page content (`ifpdf-content`);
    on `pdfwrite`, `-dPreserveAnnots`, `-dShowAnnots`, `-dPrinted` and `-dShowAcroForm`
    choose them as Ghostscript does: an annotation outside the kept set is stamped into
    the content when it is printable and removed otherwise; a printable annotation without an
    appearance is stamped as the render draws it (a `Link` as its border, for example), and
    one whose drawing the render does not know whole is refused (`annots.own_view`);
  - embedding fonts that are not embedded: simple fonts, Symbol and ZapfDingbats, as subsets
    or whole, and CID fonts as subsets (`ifpdf-font`); what several fonts have in common is
    written once; on the command line `-dEmbedAllFonts`, `-dEmbedSubstituteFonts` and
    `-dSubsetFonts`;
  - text to outlines (`ifpdf-text-paths`); on the command line `-dNoOutputFonts` on
    `pdfwrite`;
  - repairing damaged input (`ifpdf-cos`): the command line repairs what Ghostscript
    repairs, with a warning for each kind; `--repair` adds the repairs where there are
    several candidates and the two that drop objects (an unreadable body at a correct
    xref entry, an object stream with an unknown filter or broken Flate data that loses
    an object), and
    `-dPDFSTOPONERROR` narrows them; `info --repair` reports on the repaired file;
  - lowering the PDF version (`ifpdf-version`): on the command line `-dCompatibilityLevel`
    from 1.3 to 1.7 below the version of the input flattens transparency below PDF 1.4
    (without a transparent page, removes the keys of transparency),
    resolves optional content below PDF 1.5, removing what is hidden, and converts JBIG2,
    JPEG 2000 and 16-bit images, OpenType font programs, predefined CMaps and the UTF-8
    text of a PDF 2.0 file where the level has no such feature; what cannot be converted
    (`/UserUnit`, for example) stops the run with `version.lower`, and what differs for
    an older reader is reported with `version.changed`;
    `-dCompatibilityLevel=2` writes the PDF 2.0 header and changes nothing else, and a
    graphics state with transfer functions stops it with `version.lower`;
  - converting the colour of a document to CMYK, gray or RGB and keeping black text and
    vectors black (`ifpdf-transform`); on the command line
    `-sColorConversionStrategy=CMYK`, `=Gray` and `=RGB` convert colour, images,
    shadings, resources, transparency groups and the page through ICC profiles
    (`-sOutputICCProfile`, without it the built-in print profile, sGrey or sRGB; for `=CMYK`
    first the profile of the output intent of a PDF/X file or of a definition file, see
    [Ghostscript compatibility](compatibility.md)). `=CMYK` keeps the output intent whose
    profile the colours went to and the claims that still hold; else output intents and the
    PDF/X and PDF/A claims, those of an unknown part too, are dropped with a
    `conform.dropped` warning; `-dBlackText` and `-dBlackVector` work with each of the three;
    `-dPreserveSeparation=false` and `-dPreserveDeviceN=false` convert the spot colours
    whose alternate is the target space, and `-dKPreserve` preserves black in a CMYK
    conversion, beside `-dBlackText` and `-dBlackVector` too. An object colour conversion cannot convert (for example an inline image
    with a colour key mask, or a soft mask with `/Matte` of another size than its
    image) stops the run, naming the object; with `-difPDFKeepUnconverted=true` the
    object is left as written and named in a warning, together with what keeps its
    meaning (a page keeps all its content, an image its masks). The switch applies to
    `pdfwrite` only. It does not lift what names no object, nor a run that leaves an
    object as written while spot colour conversion, black paint or flattening is in the
    same run.

  Not yet: converting every spot ink to process colours for the whole document, and
  device-independent colour (`-sColorConversionStrategy=UseDeviceIndependentColor` and
  `=sRGB` are refused with `switch.unsupported`).

**Text extraction.** The `txtwrite` device writes the text of the selected pages, as
Ghostscript does, in the format of `-dTextFormat`: 0 and 1 XML with the positions of
strings and characters (1 grouped into blocks), 2 UTF-16LE text, 3 UTF-8 text (the
default) laid out in lines, 4 XML with per-character attributes. The Unicode of a glyph
comes from the font's `/ToUnicode`, then the glyph name or, for a CJK collection, the
Unicode map of the collection (`Adobe-<Ordering>-UCS2`, see
[Ghostscript compatibility](compatibility.md)), then the character code (ISO 32000-2,
9.10.2); positions follow `-r` and the page box switches.

**The box of the marks.** The `bbox` device prints `%%BoundingBox:` and
`%%HiResBoundingBox:` for each selected page on standard error, as Ghostscript does, for
cropping and for EPS. It takes the box from the page content without a raster
([Page boxes](output.md#page-boxes)).

## Editing

- Several edits of one document in memory, written in one pass (`ifpdf-model`).
- Pages: remove; page boxes, `/UserUnit`; a read-only view of the page tree and inserting
  pages at a place, for edits built on top (`ifpdf-model`). On the command line `pdfwrite`
  selects pages, applies `-dUseCropBox` and the other box switches, and removes `/UserUnit`
  with `-dNoUserUnit`.
- Content placed above or below a page, with the graphics state of the page isolated
  (`ifpdf-content`).
- Resources and annotations: add and remove.
- Editing a content stream by span: only the span changes, the rest stays byte for byte.

## Moving between documents

- A page as a page: annotations stay annotations; `Transfer::pages` (`ifpdf-model`) leaves
  form fields and bookmarks behind.
- On the command line `pdfwrite` joins several inputs and keeps the bookmarks, page labels,
  named destinations, form fields and attachments of every input
  ([PDF output](output.md#pdfwrite)); what is renamed or does not come along is reported
  with `pdfwrite` and `transfer` warnings.
- Optional content and output intents come along, with one map of copied objects per
  target document.

## Inks and colour edits

- Replacing a spot ink with process colours while keeping overprint, with a choice of
  what happens to zero tones under overprint (keep, erase, erase in vectors only); the
  list of inks and their CMYK equivalents (`ifpdf-inks`). The `info` report lists the
  inks too. An ink whose colour the file gives in Lab, RGB or gray goes to CMYK as well,
  through the built-in print profile or, for a file that claims PDF/X, the profile of its
  output intent.
- Facts for PDF/X in the `info` report: version, page boxes, `/Trapped`, font embedding,
  transparency, output intent.

## Print standards

- PDF/X: a check by the parts of ISO 15930 (`ifpdf-pdfx` on the shared mechanism
  `ifpdf-conform`); rules that are not implemented are reported as not checked. Keeping a
  claim of conformance when a document is edited and written, or dropping the claim;
  `pdfwrite` drops a claim that its edit breaks or that cannot be checked, with a
  warning. Conversion to PDF/X (`ifpdf-pdfx`): on the command line `-dPDFX=1` (PDF/X-1a)
  and `=3` (PDF/X-3) make `pdfwrite` write PDF 1.3 with transparency flattened, and `=4`
  writes PDF/X-4 in PDF 1.6; pages get a TrimBox and, under `=3` and `=4`, a BleedBox
  where they have none, transfer functions are removed, and a PDF/A claim of the input is
  dropped. `=4` also removes the halftone keys PDF/X forbids (`=1` and `=3` only when the
  input or a `/DOCINFO` mark states a PDF/X claim the engine can check), names the
  default layer configuration and completes its `/Order`, and adds missing `/Colorants`
  from the Separations of the file. The output intent comes from pdfmarks, in a
  definition file or in `-c`; `=4` writes the PDF/X-4 claim when the written file passes the PDF/X-4 check,
  `=1` and `=3` only the claim of a `/DOCINFO` mark.
  `-dPDFACompatibilityPolicy` chooses what happens when the file cannot conform. Through the
  Rust API the PDF/X check stops on a cancel flag with `conform.cancelled`.
- PDF/A: a check by ISO 19005-1, -2 and -3 at levels A, B and U: structure, metadata,
  graphics and font rules, including XMP extension schemas (`ifpdf-pdfa`); conversion to
  PDF/A (Rust API). On the command line `-dPDFA` makes `pdfwrite` write PDF/A-1b, -2b or
  -3b, and `-dPDFACompatibilityPolicy` chooses what happens when the file cannot
  conform. The conversion keeps a PDF/X claim that the converted file still conforms to,
  and in parts 2 and 3 keeps a complete halftone, taking out only the keys of it that
  PDF/A forbids; on the command line a PDF 2.0 file is written as 1.7
  ([Ghostscript compatibility](compatibility.md)), and in parts 2 and 3 so is a file of a
  version 1.n with n above 7, such as `%PDF-1.9`. Through the Rust API the PDF/A check stops
  on a cancel flag with `conform.cancelled`.
