# Ghostscript compatibility

The command line of ifPDF Engine is compatible with the Ghostscript command line for PDF
work, within what the engine does. It is not a Ghostscript clone: what the engine does
not do, such as PostScript input or an unsupported device, is refused with a message and
exit code 1.

Ghostscript is a trademark of Artifex Software, Inc.; ifPDF Engine is not affiliated
with Artifex.

## Principles

- Where Ghostscript and the standard disagree, the engine follows the standard; such cases are listed under "Differs by the standard". Ghostscript is the reference where the standard leaves the choice or is silent: rasterisation, rounding, implementation-defined behaviour.
- ISO 32000-2 applies where it differs from ISO 32000-1, also to PDF 1.x files; ICC.1 version 4 (ISO 15076-1) applies where it differs from version 2.
- Without a repair (the Rust API default), the file structure (object boundaries, stream lengths, the page tree) is checked whole when the file is opened, more strictly than Ghostscript, which is silent about a fault in an object it does not read; the command line repairs as listed under "Differs by decision". A bad value fails only the object that holds it, when it is read.
- Colour is converted as the file and the standard say, black included: `/Default` spaces, the
  page group's `/CS`, ICC profiles. Keeping black and similar choices are options, off by
  default. Black point compensation is on by default on the command line (`-dBlackPtComp=0`
  turns it off) and off by default in the Rust API (the option `bpc` turns it on);
  `/UseBlackPtComp` `ON` or `OFF` in the file decides over both. A luminosity mask is not
  colour-managed: an exception to ISO 32000-1 §11.5.3 that follows Ghostscript; only a Device
  colour in it that a `/Default` space of the file replaces goes by the profile of that space
  (ISO 32000-2, 8.6.5.6). Converting a spot ink to process keeps the object's overprint.
- Writing keeps objects nothing refers to, unless the operation removes content (page selection, joining, flattening); a full save writes a linearized input as an ordinary file, unless a linearized one is asked for (`-dFastWebView`).

## How to read this page

Every switch and every device has a class: supported, no action, ignored with a warning,
refused or by file. The [command line](cli.md) page explains the classes. The [full
help](cli-help.txt) gives the class of each switch, for raster devices and for `pdfwrite`, the
list of devices and a short list of differences. Devices marked `*` in its `available:` line
draw in the device colour space or as a print proof: the 8-bit ones choose by the file, and
`-difPDFProof` asks for the proof on all of them.

This page does not repeat those lists. It says which behaviour is checked against
Ghostscript, and where and why the engine does something else. The Ghostscript version
is 10.08.0 throughout; what the page says about Ghostscript is what it writes or prints
when it is run on test files.

## Matches

The test suite checks the engine against output that Ghostscript 10.08.0 wrote for the
same synthetic files, recorded in the repository:

- the `tiffsep` plates of paths: filling, clipping, strokes and dash patterns;
- the `tiffsep` plates of colour spaces, shadings, text, transparency, colour inside
  transparency groups and tiling patterns;
- the composite image that `tiffsep` builds from its plates;
- decoding of CCITT and JBIG2 image data;
- the transparency compositing model;
- the names `tiffsep` gives to plate files, except spot ink names that differ from each
  other only in case;
- reading damaged files: which repair is made and what is read;
- which annotations `pdfwrite` keeps;
- the page of the screen, `-dPrinted=false` on the raster devices and `txtwrite`: every
  annotation without Hidden and NoView, but one that `Invisible` hides ("Differs by the
  standard"), a `Popup` only with `/Open true`, a `Link` without
  `/AP`, and the layers by the `/AS` entries of the `View` event and `/ViewState` (measured: 48
  cases on `png16m` and `pamcmyk32`); an appearance the engine makes itself, of a `Link` or a
  `Square` without `/AP`, equals Ghostscript at 150 ppi and differs at 72 ppi by its outline, as
  in a print (measured); what else differs is under "Differs by the standard" and,
  beside `-dBlackText` and `-dBlackVector`, under "Differs by decision";
- the appearance Ghostscript draws itself for a print annotation without `/AP` (ISO
  32000-2 Table 166 requires one): the `Square`, `Circle`, `Polygon`, `PolyLine` without
  line endings, `Line` with every `/LE` ending, `Ink`, `Underline`, `StrikeOut` and
  `Squiggly` shapes, the Note icon of a `Text`, the `/MK` border of a `Widget` and the
  background and border of a `FreeText` without text, drawn as Ghostscript draws its own
  appearance of each (measured: Ghostscript draws each equal to its twin content at
  72 ppi, the engine draws the twin as Ghostscript draws the annotation at 150 ppi), with a
  `pdf.gs_reading` note; the `Link` with `/RD`, and with a number or a name for its dash.
  Also the `Highlight` (one group per quadrilateral, the second and later composited
  Multiply), the text of a `FreeText` with its border colour, its callout under
  `/IT /FreeTextCallout` and its `/Rotate`, the value of a one-line text `Widget` (`/Q` 0
  or 1), an open `Popup`, the caption of a `Stamp` of one of the 14 names, the `PolyLine`
  endings, the endings of an `/IC` of a wrong form without their fill, and what an
  annotation draws before a colour key of a wrong form, where Ghostscript then ends it with
  an error (measured: Ghostscript draws each equal to its twin content at 72
  ppi, and so does the engine; at 150 ppi the engine draws each as Ghostscript within one
  level per channel but a `Highlight` with an anticlockwise arc, at one pixel, and the `Stamp`
  captions `Draft`, `Confidential` and `ForPublicRelease` at one pixel each, by up to 63
  levels; Ghostscript's own twin differs from it there too). A text is drawn at every size, in
  every font and with every `Tz`; up to 97 points its line height is within 0.1 point of
  Ghostscript's (measured). Above 97 points Ghostscript places the first line with its
  baseline on the top line, so that the letters rise above `/Rect`, and all lines on one
  baseline (measured); the engine places it by its height inside `/Rect` (ISO 32000-2 12.5.5),
  with a `pdf.by_standard` note. A size of zero in `/DA`, however it is written, is auto-size
  (ISO 32000-2 12.7.4.3): 0.75 of the height of a `Widget`, the smaller of that and 12 points
  in a `FreeText`; where Ghostscript shows no text for it (`0.0` or `-0`, and any zero in a
  `FreeText`; measured), with a `pdf.by_standard` note. Keys Ghostscript does not read there
  are read as absent, as it reads them (measured: Ghostscript draws each equal to its twin
  without the key): `/BE`, `/RD` outside `Square`, `Circle`, `FreeText` and `Link`,
  an `/IT` other than `/FreeTextCallout`, an empty `/C` or `/IC`, `w`, `d`, `J` and `j` in a
  `FreeText` `/DA`, the first of two `Tf`; a `FreeText` `/Rotate` real of an integral value is
  read as that integer, with a `pdf.gs_repair` note. Also drawn as Ghostscript draws them: the
  `PolyLine` `/Path` and the `Ink` `/Path`, a `PolyLine` `/LE` that is one name (its ending at
  the first point only, with a `pdf.gs_reading` note), the ending fills of a `Line` under
  `/CA` or `/ca`, the `cm` and text state operators of a `FreeText` `/DA`, the `TL`, `Ts` and
  `Tr` of a widget `/DA`, a widget with no `/DA` font (Helvetica 12), a widget kid without its
  own `/T` and a `Polygon` vertex outside `/Rect`. The multi-line flag of a field is obeyed,
  also from its `/Parent`. A `Widget` takes `/DA`, `/Q` and `/Ff` it does not have from its
  `/Parent` chain, then `/DA` and `/Q` from `/AcroForm` (ISO 32000-2 Tables 226, 228), as
  Ghostscript does (measured). The value of a `Tx` or `Ch` field is drawn also where its `/V`
  or `/FT` stands on the `/Parent` chain (ISO 32000-2 Table 226: inheritable), with a
  `pdf.by_standard` note; Ghostscript draws the `/MK` colours alone there (measured). One of
  `/Btn` or `/Sig` without its own `/T` draws the `/MK` alone. The value of a text field with
  the Password flag in `/Ff`, own or inherited, is not drawn and not flattened (ISO 32000-2,
  Table 231: not to be shown in a readable form), with a `pdf.by_standard` note that does not
  hold it; the `/MK` colours are. Ghostscript draws the value (measured). Where every byte of
  a text without a byte order mark stays a code of its Type 0 `/DA` font ("Differs by the
  standard"), the bytes go to the CMap as in Ghostscript (measured): each as a string of its
  own in a `FreeText` and a multi-line `Widget`, the whole string in a one-line `Widget`.
  The text in a Type 3
  font is placed by the height of the `d1` boxes of its "H" and "y", or of `/FontBBox`,
  whatever that height is (measured up to 270 points); above a size of 97 points as in any
  other font, with the note. A `/DA` font found nowhere whose name the engine's font map holds
  is drawn in that face (measured), a negative size at the height of the positive one, and a
  colour set by `cs` and `scn` in the named space of the resources the font is looked up in,
  or in a pattern of those resources, which paints the text and the border of a `FreeText`
  (measured for a coloured and an uncoloured tiling pattern and an axial shading: equal to
  Ghostscript's to 3 levels of 255, but for the edge pixels of the border, which differ in a
  plain colour as well); a name not found there, and an uncoloured pattern without an
  underlying space (8.7.3.3), are not drawn, and flattening refuses a text painted in a
  pattern (`annots.own_view`). `sc` or `scn` with more than one operand in the initial
  DeviceGray draws the gray of the last, and one with too few operands for the device space
  set before it draws the colour before it, both as in Ghostscript, with a `pdf.gs_repair`
  note; the second refuses the page under `-dPDFSTOPONERROR` (measured). After a hidden
  marked-content sequence the page leaves open the graphics are drawn and the text is not
  (measured). Where Ghostscript ends an annotation on a key of a wrong type (a `FreeText`
  `/Contents`, `/CL` or `/Rotate`, a widget `/Q` or `/Ff` that is not an integer, a `Popup`
  `/Contents` or `/T` that is not a string, a `PolyLine` with `/Path` beside `/Vertices`, a
  `Stamp` `/Name` that is a string), what it drew before the key is drawn, with a
  `pdf.gs_repair` note, and under `-dPDFSTOPONERROR` the page refuses; a `Stamp` of another
  name and a `Polygon` with `/Path` alone draw nothing, with a note. A key whose reference
  chain loops ends the drawing so too ([the kinds](codes.md#the-kinds-of-pdfgs_repair);
  measured). A `PolyLine` `/Path` with `/LE` is the path at width 1, then each ending as on a
  `Line`; a `Line` of width 0 from `/Border` has its ending fills alone, at size 1; a
  `Squiggly` has up to 1,000,000 teeth; under `-dNOTRANSPARENCY` a `Highlight` is its
  contours, stroked (measured). Flattening (`-dPreserveAnnots=false`) writes each own
  appearance into the page as a new form, as the render draws it, up to where the render
  stops, and under `-dPDFSTOPONERROR` refuses where the render refuses (Ghostscript `pdfwrite`
  writes every measured own appearance and stops where `png16m` stops, measured); a text in a
  font of a name (Helvetica for a `/DA` font not found, Times-Bold for a `Stamp` caption) is
  written in a new non-embedded font dictionary with the widths it was laid out with and the
  published metrics of that font. Through the API, flattening without a glyph gauge
  (`ifpdf_transform::run`) refuses an own appearance with text. The page placed as a form
  drops them.
- `-c "<</PageOffset [x y]>> setpagedevice" -f` before the first input: the page moved on
  its canvas. The offset is in pt, on the page after `/Rotate`, y > 0 moves the page down,
  and it may be any fraction of a pixel. The canvas has the `-g` size (with or without
  `-dFIXEDMEDIA`), with `-dFIXEDMEDIA` alone the size of the size keys or Letter, or else
  the size of the page raster; outside the page it holds the device's unpainted value. The
  moved page box clips outward: every pixel a moved side ends inside is painted, nothing
  past the box is; on the page raster its own clip of the unmoved page stays as well
  (measured: `png16m`, `pnggray`, `pngalpha` and the `tiffsep` plates,
  also on a `/Rotate 90` page). The print proof (`-difPDFProof`) takes the same canvas
  and offset (measured);
- the sides of the page under anti-aliasing (`pngalpha`, or `-dGraphicsAlphaBits`): a pixel
  that a side of the page, of its canvas, of a moved page or of the CropBox ends inside is
  painted whole or not at all, as without anti-aliasing (measured).
- A name of the `/ColorSpace` resources given as the `/ColorSpace` of a shading (at `sh` or
  in a shading pattern) or of an image XObject, or as the group `/CS` of the page or of a
  form, where the document is read as Ghostscript reads it (rendering, previews, `info`,
  the devices): outside a content stream a colour space is given directly, not by a
  resource name (ISO 32000-2, 8.6.3), and Ghostscript reads such a name as the resource,
  so the engine reads it so with `pdf.gs_reading` and never stops, also under
  `-dPDFSTOPONERROR` (measured). A shading or image looks the name up as `cs`
  does, in the stream that paints it and then its callers; the page group in the page
  resources; a form group in the stream that runs its `Do`, not in the form's own
  resources. A form group name outside the families that the calling stream does not
  hold leaves the form undrawn (`pdf.gs_repair`, a stop under `-dPDFSTOPONERROR`; measured). A luminosity soft mask group whose
  `/CS` is a name outside the families drops the soft mask, as `/SMask /None` would, with
  no lookup (`pdf.gs_reading`; measured). A page group name not found stays absent; an
  annotation appearance group, an alpha soft mask group and the `/ColorSpace` key of a group
  keep their reading.
- A name of the `/ColorSpace` resources inside a colour-space array (an `/Indexed` base, a
  Separation or DeviceN alternate, a Pattern base, an NChannel `/Colorants` entry or
  `/Process /ColorSpace`, at any depth), and a resource value that names another resource,
  at `cs`, `CS`, an inline image, an image XObject and a shading, where the document is
  read as Ghostscript reads it: a colour space defined in terms of another is given
  directly (ISO 32000-2, 8.6.3), and Ghostscript reads the resource silently, so the
  engine reads it so with `pdf.gs_reading` (silent at a shading) and never stops, also
  under `-dPDFSTOPONERROR` (measured). The name is
  looked up as `cs` looks it up, and each resolved name is one level of nesting.
  `/G`, `/RGB` and `/CMYK` there, valid only in inline images (8.9.7), read as their
  device family before any lookup, with a drawn `pdf.gs_repair` (measured). A `/Colorants`
  entry or a `/Process /ColorSpace` that is a name no resource holds refuses the space, as an
  `/Indexed` base no resource holds does: `cs` is skipped, a stop under `-dPDFSTOPONERROR`,
  `pdfwrite` and `nullpage` included (measured). A group `/CS`, a Default space, an ICCBased
  `/Alternate` and the inks' capacity scan look no member up.
- On a page whose resources hold a transparency sign, a page group whose `/CS` is a name
  the page resources do not hold, hold as null or hold as an array whose first item is no
  colour space family, where the document is read as Ghostscript reads it: Ghostscript
  ignores the whole page group, its `/K` and `/I` included, and stops on it under
  `-dPDFSTOPONERROR`; so does the engine, with a drawn `pdf.gs_repair` ("page group: /CS
  /<name> gives no colour space on a page with transparency: the page group is ignored")
  that stops under the switch on every device that checks, `pdfwrite` and
  `nullpage` included (measured). Without a sign Ghostscript does not read the
  page group, and the engine keeps it, silently (measured).
- `-dNOINTERPOLATE`, `-dDOINTERPOLATE=false` and `-dInterpolateControl=0` or `1` on the raster
  devices: the first of `-dNOINTERPOLATE`, `-dDOINTERPOLATE` and `-dInterpolateControl` that
  is given decides, whatever their order, by its last value (measured). Without
  the filter (`-dNOINTERPOLATE`, `-dInterpolateControl=0`) each pixel of an image takes one
  sample, also where a tiling pattern cell reduces the image, but a stencil mask with
  `/Interpolate true` at more than 2 pixels per sample is still smoothed (measured: `tiffsep`, `tiff32nc`, `pnggray`, `png16m`, `tiffsep1` and `pngmono`), with
  anti-aliasing too (measured: `pngalpha`, and `png16m` with the alpha bits). ISO
  32000-2, 8.9.5.3 calls the key a hint and leaves the filter to the processor. On the 1-bit
  devices (`tiffsep1`, `pngmono`) the filter draws an image outside a tiling pattern cell only
  where it is enlarged to 4 pixels a sample or more along an axis, and a stencil mask is drawn
  there as with `-dNOINTERPOLATE`, as in Ghostscript (measured). Not applied,
  with a `switch.ignored` warning: `-dDOINTERPOLATE`, with which Ghostscript filters every
  image, and the other values of `-dInterpolateControl`, with which it filters every image or
  filters at a lower resolution; the images are then filtered as the file asks. With
  anti-aliasing two departures stay: the k × k samples are averaged
  ([Differs by decision](#differs-by-decision)), and the 2 pixels per sample of a stencil mask
  count at k times the resolution, so a mask between 2/k and 2 pixels per sample is smoothed
  where Ghostscript leaves it.
- A stencil mask in a tiling pattern cell, painted with a tiling pattern, or in a Type 3 glyph
  with `d1` that the glyph cache of Ghostscript takes (by its size, and not under `-dNOCACHE`),
  a glyph it shows included, is drawn by default as with `-dNOINTERPOLATE`, with
  `/Interpolate true` and without it, under transparency too (measured:
  `tiffsep`, `tiff32nc`, `pnggray`, `png16m`, `tiffsep1` and `pngmono`).
  On the page itself, in a glyph with `d0` and in a larger one with `d1` the key filters the
  mask; an image, unlike a mask, is filtered by the key in a cell too. With anti-aliasing the
  size of the glyph counts at k times the resolution here, at the output resolution in
  Ghostscript. Own drawing: Ghostscript filters a mask with `/Interpolate true` in a cell whose
  raster is over 10,000,000 bytes (width × height × channels; for `tiff32nc` a square of 1,582
  pixels) and in a cell whose resources name a blend mode other than `/Normal`, not on `tiffsep`;
  here a mask in a cell is drawn the same way at every cell size, on every device and beside
  every blend mode (measured: the edge is hard instead of soft).
- A stroke, of a path or of text, in a Pattern space with no pattern set paints nothing,
  silently, as ISO 32000-2 Table 73 asks and Ghostscript draws; a fill and stroke still
  fills.
- An annotation whose `/Subtype` is absent, undefined or not a name (ISO 32000-2 Table 166)
  is not drawn and the rest of the page is, in the default reading too, as Ghostscript
  skips it. Ghostscript reports an error on the shapes measured; the note is `pdf.content`
  where the annotation has an appearance stream to leave out, and the drawn `pdf.gs_repair`
  where there is nothing to draw (measured).
- An image or image mask whose external file (`/F`), or that of its `/Mask` or `/SMask`
  stream, is longer than what the page's image work has left, or whose `/FFilter` unpacks
  past it, is not drawn and the page is, with `pdf.external_file`, as Ghostscript, which
  reads no external file, draws the page without it (measured).
- A spot ink whose CMYK equivalent cannot be computed, as for a tint transform that fails,
  is left out of the composite only, its plate painted, with a `pdf.content` note; a composite
  device that draws the document as in print leaves it out too.
  Ghostscript writes the equivalent `0 0 0 0` without a message, and the `tiffsep` plates
  and composite and the `psdcmyk16` channels are the same (measured).
- Colour spaces, image keys and annotation appearances that ISO 32000-2 forbids, where
  Ghostscript draws an allowed twin, are drawn as that twin with a note naming the clause:
  - a skipped `cs`, the colour space and colour before it staying, with `pdf.gs_repair`: a
    Separation or DeviceN whose alternate is Indexed, Pattern or DeviceN (8.6.6.4, 8.6.6.5), or
    a Separation `/All` or `/None` over a CalRGB or CalGray whose dictionary breaks Tables 62
    and 63; an NChannel whose `/Process /ColorSpace` is, or is an `/All` over, such a
    dictionary (Table 71); an Indexed space whose base is Pattern or Indexed or whose `hival`
    is outside 0…255 (8.6.6.3); an image in one of those broken CalRGB or CalGray spaces is
    not drawn, with `pdf.gs_repair` (measured);
  - a Separation or DeviceN whose alternate is a Separation `/All` or `/None` over a device or
    a valid CIE-based space, or a DeviceN with one `/Colorants` Separation: that Separation is
    set with its initial colour;
  - a CalGray without `/WhitePoint`: read with the D50 white point (Table 62);
  - in a soft mask group, a `/DefaultGray` or `/DefaultRGB` that is a CalGray or CalRGB whose
    dictionary breaks Tables 62 and 63, or a Separation or DeviceN over one: drawn as without
    it, with one `pdf.gs_repair` note for each key of a stream; Ghostscript does so without a
    message, also under `-dPDFSTOPONERROR` (measured). A fill or stroke colour
    that the mask inherits is drawn so too. An ICCBased default space with an unreadable profile
    over such an `/Alternate` counts there as one with no `/Alternate` (Table 65);
  - an ICCBased `/N` that disagrees with its Gray profile: read with the profile's component
    and the operand nearest the operator (Table 65); an ICCBased stream without an ICC header
    and with `/Alternate /Pattern`: read as that Pattern space at every site;
  - an annotation whose `/AP /N` is null beside a `/D` stream: the `/D` stream is drawn, with a
    `pdf.content` note (Table 170 requires `/N`; 7.3.7); Ghostscript draws nothing and stops under
    `-dPDFSTOPONERROR` (measured);
  - an annotation whose `/AP` has no `/N`, or whose `/AP /N` state dictionary has no `/AS`
    (Tables 170, 166): drawn as the annotation without `/AP`; an
    annotation without `/AP` in a PDF 2.0 file is drawn with a `pdf.content` note (Table 166);
  - a `/DefaultGray`, `/DefaultRGB` or `/DefaultCMYK` that is not a default space: the page as
    without it (8.6.5.6); a CIE-based space written in an inline image: as that space named in
    the resources (8.9.7); an image mask with `/ColorSpace`: a mask of one bit, else an
    ordinary image (Table 87);
  - a pattern at `scn` that cannot be used: a shading pattern over a Separation or DeviceN
    with an Indexed, Pattern or DeviceN alternate (8.6.6.4, 8.6.6.5), a tiling pattern that is
    not a stream (8.7.3.1), a `/PaintType` or `/PatternType` other than 1 or 2 (Table 74,
    8.7.2), a shading pattern without `/Shading` (Table 75): `scn` skipped, the colour before
    it staying, with `pdf.content`, never a stop;
  - an image `/SMask` that is a name: the image drawn without a soft mask (Table 87); a
    soft-mask image without `/BitsPerComponent`: the mask read at 1 bit (Table 143); a
    soft-mask image without `/Width` or `/Height`, with a `/BitsPerComponent` outside 1, 2, 4,
    8 and 16, or with a `/Filter` that is neither a name nor an array of names (Tables 87, 5):
    the image not drawn; each with `pdf.content`;
  - a `Link` with `/AP` whose `/C` is an array of 2 or of 5 and more numbers (Table 166):
    nothing of it drawn, with `pdf.gs_repair`, refusing the page under `-dPDFSTOPONERROR` as
    Ghostscript stops.
- Colour in a transparency group inside a luminosity soft mask (ISO 32000-2, 11.6.5.1; the
  mask is not colour-managed, see "Principles"): the engine converts what is painted in an
  isolated group nested in the mask, and the group's buffer into its parent, through the
  mask's own internal profiles, as Ghostscript does. An RGB or Lab colour in a nested
  `/DeviceCMYK` group, a nested isolated group inside another nested group, and a CMYK
  colour or shading in a nested `/DeviceRGB` group are drawn; the mask pixels equal
  Ghostscript's in 876 of 879 measured patches and differ by one level in the other 3 (a
  `pnggray` render). A CMYK colour in a nested `/DeviceRGB` group is converted by these
  profiles, no longer by ISO 32000-2, 10.4.2.5, which Ghostscript does not follow there; the
  measured CMYK shading in such a group equals Ghostscript's on `tiffsep` and `psdcmyk16`.
  On `psdcmyk16`, a nested `/DeviceRGB` group inside a nested `/DeviceCMYK` group differs
  from Ghostscript by 16 of 65535 in 16 samples of the Cyan and Black plates in the measured
  case; Ghostscript's 16-bit rule there is not established. A group's buffer is converted
  into its parent in the mask by relative colorimetric with black point compensation,
  whatever the rendering intent at its `Do` that ISO 32000-2, 11.6.6 names (the exception
  for luminosity masks), as Ghostscript does in 21 of 21 measured cases, with no note;
  outside a mask the intent at `Do` applies.
- Embedded font programs that Ghostscript repairs, drawn as it draws them, with
  `pdf.gs_repair` (measured): a simple TrueType font whose `loca` table
  holds more glyphs than `maxp.numGlyphs` says draws those glyphs, noted when the page uses
  one of them; a symbolic font keeps its own bound (a glyph at or past it is glyph 0, and so
  is a composite with a component past it), with no note. A `/FontFile2` stream of a
  `/TrueType` font whose sfnt table directory goes past the end of the program (or is too
  short for its header) is read as the font without a program (and keeps its refusal under
  `-dPDFSTOPONERROR`). A valid TrueType program with a `glyf` table and embedded bitmap
  strikes that FreeType marks non-scalable (such as a `.notdef`-only outline font with
  bitmap strikes) has its bitmap-strike tables stripped and is drawn from its `glyf`
  outlines, as Ghostscript draws it, with no note. A Type 1 program with no `/FontMatrix`
  in the clear text takes the one that `def` defines in its encrypted part, before
  `/Private`, inside it or after the glyphs; one that `put` alone sets before the glyphs is
  refused as broken input (`pdf.content`), as Ghostscript draws nothing of it. A font
  program that holds several fonts, which ISO 32000-2 9.9 does not allow, is read as the
  font without a program: `/FontFile3` `/Type1C` or `/OpenType` of a `/Type1`, `/MMType1`
  or `/TrueType` font, and `/FontFile3` `/CIDFontType0C` or `/OpenType` of a
  `/CIDFontType0` CIDFont, which keeps its refusal under `-dPDFSTOPONERROR`. Under
  `-dPDFSTOPONERROR` a Multiple Master Type 1 program (`/WeightVector`) is drawn with the
  substitute of an unknown name with flags 32 whatever its `/Flags`, as Ghostscript draws
  it.
- Broken CMaps of Type0 fonts, read as Ghostscript reads them, with `pdf.gs_repair`: a CMap
  stream that breaks off is read up to its last closed section; entries that hold a name
  are dropped; `bfchar` and `bfrange` entries are read as CID entries; without a codespace
  range the code lengths are those of the entries; a `/UseCMap` that names the stream
  itself, a stream that maps no code or an unknown CMap, or that is neither a name nor a
  stream, is left aside. Rendering, `-dNoOutputFonts`, flattening and the geometry walk
  also draw what still cannot be read: a stream with no code space or no entry gives codes
  of 4 bytes, each CID 0, and a font whose `/Encoding` names no known CMap, or whose CMap
  stream is based on an unknown one, is drawn with Helvetica and WinAnsiEncoding at `Tf`,
  and in an annotation drawn from its `/DA` with the standard font of its name, or Helvetica. An ExtGState `/Font` with such a font is not
  set: the font before it stays, `/Font` and the keys after it have no effect, and under
  `-dPDFSTOPONERROR` the content is cut there inside a text object and the page is refused
  outside one. `ifpdf info`, `txtwrite`, PDF/A and PDF/X go on judging the document's own
  font.
- A CID font whose `/W` is not by ISO 32000-2, 9.7.4.3: the groups before the first broken one
  count and every other CID has `/DW`, as in Ghostscript; the engine gives a `pdf.content` note,
  Ghostscript prints nothing (measured).
- A `/CIDFontType0` font, a CID that its program lacks: the glyph of the notdef CID that the
  CMap gives for the code, where the program has it, else that of CID 0 (ISO 32000-2,
  9.7.6.3). Ghostscript draws CID 0 in both cases (measured); where the glyph differs, the
  engine gives a `pdf.by_standard` note.
- A CID-keyed CFF with no FontMatrix in its top dictionary, where a Font DICT without one
  comes after a Font DICT with one: the glyphs of the Font DICT without one are drawn at the
  default of the operator (Adobe Technical Note 5176, Table 9), with a `pdf.by_standard` note.
  Ghostscript draws none of them.
- A CID-keyed CFF with 100 or more Font DICTs: the engine reads the first 256 of them, the
  most that a glyph can name (Adobe Technical Note 5176, Tables 27 and 29), and draws the text
  if they are valid. Ghostscript draws no text of such a font (measured).
- A glyph of a CID-keyed CFF whose FontMatrix has no inverse is left out with a `pdf.content`
  note, and the letters after it are drawn; Ghostscript gives an error and leaves out the rest
  of the string. `-dNoOutputFonts` leaves it out in the same way, without a note. In the render
  modes 4 to 7 the page then has an empty clip; the output keeps the clip of the other glyphs of
  the text object, as Ghostscript draws the page, and is empty where there is none (measured).
- A Type 3 font whose `/Differences` gives a code as a real number equal to an integer: it is
  read as that integer, with a `pdf.content` note. Ghostscript shows other letters there.
- Broken shadings, drawn as Ghostscript draws them, at `sh` and in a shading pattern, with
  `pdf.gs_repair` (measured): in an `/Indexed` space whose table is shorter than ISO 32000-2,
  8.6.6.3 requires, the missing bytes are 0 (measured; Ghostscript also takes the
  end-of-line bytes before `endstream` into the table of an unfiltered stream, up to 13 of 255
  levels); in a type 5 lattice whose data ends inside a row (8.7.4.5.6), the whole vertices of
  that row are drawn, the next one has the place and the colour of the vertex above it, and
  the row ends there (measured). Samples along the slanted edge of that row can differ from
  Ghostscript, by up to 9 of 255 levels (measured; 4 in DeviceCMYK). Less
  than a vertex after the whole rows is no fault; with no whole row nothing is drawn. Under
  `-dPDFSTOPONERROR` the engine refuses the page for both, also where Ghostscript exits 0: a
  short table in a shading pattern or a soft mask, where it leaves the shading out (measured),
  and a cut lattice at `sh` (measured).
- A function-based (type 1) shading whose function fails in a part of its domain, at `sh`
  and in a shading pattern: painted where the function is defined, as Ghostscript paints
  it, with `pdf.gs_repair`, which Ghostscript does not give (measured). Under
  `-dPDFSTOPONERROR` the engine refuses the page. A failing tint transform is treated the
  same way by the engine, also under the switch, while Ghostscript stops with an error,
  and whether it has painted the good part by then depends on where the failure lies
  (measured). Where the tint transform also fails with every tint 0, the engine leaves the
  shading out whole. A mesh shading (types 4 to 7) is treated so by the engine too: the
  pixels at which its function or tint transform fails stay unpainted, the others are
  painted.

A case in these tests where the engine follows the standard instead is marked as such.

## Differs by the standard

Where Ghostscript and the standard disagree, the engine follows the standard: ISO 32000-2
for PDF and ICC.1 v4 (ISO 15076-1) for colour profiles. Where the engine meets such a
case in a file, it can report the warning `pdf.by_standard`, which names the clause and
what the engine did; what Ghostscript does is listed on this page.

- A file that claims PDF/X is drawn through the profile of its own output intent, without a
  switch, on the CMYK devices and in the print proof (`-difPDFProof`). Ghostscript uses the
  intent only with `-dUsePDFX3Profile` (measured), and otherwise converts through its default
  profile.
  - The standard: ISO 15930-7:2010 (PDF/X-4), 6.4.2.1: one intent with `/S /GTS_PDFX`, and
    its profile "shall be used to transform the colour data"; 6.4.2.4 and 6.4.2.3: DeviceCMYK,
    or DeviceRGB, is the colour of that condition. ISO 15930-3:2002 and 15930-6:2003 (PDF/X-3),
    6.2.2: the same where a colour is outside the process inks. ISO 15930-1:2001 and
    15930-4:2003 (PDF/X-1, PDF/X-1a): all colour is process and spot, so no plate of a right
    file changes. ISO 15930-8 (PDF/X-5): as PDF/X-4. ISO 32000-2, 14.11.5, leaves the intent of
    a file without a claim as information: such a file is drawn as Ghostscript draws it.
  - The claim is `GTS_PDFXVersion` in XMP or in Info, and it is not checked. The intent is the
    only one of its list with `/S /GTS_PDFX`, wherever it stands. Where the XMP packet gives the
    property several times, every value counts, as the one of Info does.
  - Under a claim of PDF/X-6 a page with such an intent of its own goes by it (14.11.5); a file
    of another part has the intent of its catalog only (15930-7, 6.4.2.1).
  - Switches come first. `-sOutputICCProfile` replaces the output profile, and DeviceCMYK stays
    in the profile of the file; `-sDefaultCMYKProfile` replaces the profile of DeviceCMYK, and the
    output stays that of the file. So with one of the two alone DeviceCMYK is converted between
    the two profiles, and pure black becomes four inks; with both naming the same profile, or
    with neither, it keeps its numbers. `-dUsePDFX3Profile` in any form decides alone, and
    `-dUsePDFX3Profile=false` gives the built-in profile: the intent is then not used, as in
    Ghostscript without a switch.
  - An RGB condition is the profile of DeviceRGB (6.4.2.3) on the CMYK devices, unless
    `-sDefaultRGBProfile` is given; their CMYK profiles stay. The same holds in the print proof.
  - On the RGB and gray devices the keys differ from the above: `-sOutputICCProfile` is the
    profile of the device, never that of the press, and `-sDefaultCMYKProfile` alone gives the
    press, source and output at once, so the CMYK condition of the file is not used.
  - A condition that cannot be used is never an error: the built-in profile serves, with the
    warning `pdf.output_intent` ([diagnostic codes](codes.md)). That is a list with no such intent
    or with several; an intent without a profile, but in a PDF/X-1, PDF/X-1a or PDF/X-3 file,
    where it is valid; a profile outside the file (`/DestOutputProfileRef`); one that is damaged,
    is no output profile, is neither CMYK nor RGB or lacks a direction at some rendering intent.
    The profiles of one file share a limit of 64 MiB of decoded data; on `jpegcmyk` a profile the
    file would embed is at most 16707345 bytes long.
  - The spot ink conversion of `ifpdf-inks` writes numbers into the file and differs here: where
    the file claims PDF/X and no CMYK condition can be used, also for an RGB condition or a
    PDF/X-1a or PDF/X-3 file without a profile, inks given in Lab, RGB or gray stay in their
    alternate colour space, with `inks.convert_not_cmyk` ([diagnostic codes](codes.md)).
  - The black switches (`-dBlackText`, `-dBlackVector`) walk the whole file with one set of
    profiles, that of the first selected page; a page with another condition gets a warning.
  - RGB and gray devices that draw a file in their own colour space do not use the intent.
    `pdfwrite` uses it under a colour conversion and for the black switches: the items on
    `pdfwrite` below.
- Files made for print on the RGB and gray devices of 8 bits (`png16m`, `jpeg`, `pnggray`,
  `pngalpha` and the others): a file with overprint, or with a claim to PDF/X whose print
  condition is not an RGB or a gray one, is drawn as the print proof without a switch, with one
  `pdf.by_standard` line for each input
  ([output formats](output.md#rgb-and-gray-devices)). Ghostscript draws every file in the colour
  space of the device and simulates the press only with `-dOverprint=/simulate`.
  - Why: a PDF/X file is to look as in print (ISO 15930-7, 6.1.4), and its DeviceGray is black
    ink (6.4.2.4); ISO 32000-2, 8.6.7 and 10.8.3, describe overprint and its simulation on a
    device without the inks.
  - What changes: `0.5 g` is 157 instead of 127, and overprinted colours mix instead of knocking
    out. `-difPDFProof=false` gives the picture of the device.
  - By file, not by page: Ghostscript's `/simulate` acts on the pages whose resources have an
    overprint state (measured), so the same gray differs between the pages of one document.
  - `-dOverprint=/simulate` therefore asks for what the default does, and has no effect on a file
    without these signs. `-sDefaultCMYKProfile` is the simulated press, as in Ghostscript
    (measured).
  - On `pngalpha` and `png16malpha` painted white stays opaque and a translucent object keeps its
    alpha, as in Ghostscript with `/simulate` (measured).
- A document in which a spot ink takes part in overprint, on the CMYK composite devices
  (`tiff32nc`, `tiff64nc`, `tiffscaled32`, `tiffscaled4`, `pamcmyk32`, `jpegcmyk`, `inkcov`,
  `ink_cov`): drawn as in print without a switch, its spot inks kept as planes and added into the
  four channels, with one `pdf.by_standard` line for each input
  ([output formats](output.md#overprint-of-a-spot-ink)). By default Ghostscript draws a spot ink
  through its alternate there, so what overprints it knocks it out; it draws such a page as in
  print only with `-dOverprint=/simulate` (measured, `tiff32nc`, `pamcmyk32`, `tiffscaled32`).
  - Why: a PDF/X file is to look as in print (ISO 15930-7, 6.1.4), and all uses of a spot ink in a
    document are converted in one way (6.4.3.4); ISO 32000-2, 8.6.7 and 10.8.3, describe overprint
    and its simulation on a device without the inks. `-difPDFProof=false` gives the picture of
    Ghostscript's default.
  - By document, not by page: Ghostscript's `/simulate` acts on the pages whose resources have an
    overprint state and that have a spot ink, whether the state is used or not (measured, `tiff32nc`,
    `pamcmyk32`, `tiffscaled32`), so a tint can differ between the pages of one document. The engine
    goes by what the pages paint.
  - The engine samples text and images as this device does without overprint. Ghostscript with
    `/simulate` draws text as on `tiffsep` (measured, `tiff32nc`), so the edges of glyphs can
    differ.
  - On `tiffscaled32` the inks are added and cut at 100 % before the pixels are reduced, as in
    Ghostscript with `/simulate` (measured).
  - `-sDeviceLinkProfile` takes the four channels with the spot inks added. Ghostscript with
    `/simulate` puts ink on bare paper there (measured).
- `pdfwrite` with `-sColorConversionStrategy=CMYK` converts to the print profile the file or its
  definition names. The first of these that applies gives the profile:
  1. `-sOutputICCProfile`;
  2. `-dUsePDFX3Profile=false`: the built-in profile;
  3. `-dUsePDFX3Profile` or `=N`: the CMYK profile of that output intent of the first input, or
     the built-in profile where there is none;
  4. a definition file or `-c` that sets `/OutputIntents`: the CMYK profile of its first intent with
     `/S /GTS_PDFX` that has one, else of its first intent that has one, or the built-in profile
     where none has;
  5. a first input that claims PDF/X: the CMYK profile of its output intent, chosen as on the CMYK
     devices (above), for the first selected page;
  6. the built-in profile.
  - The standard: ISO 15930-7:2010, 6.4.2.1: the profile of the intent "shall be used to transform
    the colour data" (15930-3 and 15930-6, 6.2.2, to the same effect); ISO 32000-2, 14.11.5,
    Table 401: `/DestOutputProfile` is the transformation from the source colours of the document to
    the colourants of the output device. DeviceCMYK keeps its numbers in every case.
  - `-dUsePDFX3Profile` has the meaning it has on the CMYK devices. Ghostscript's `pdfwrite` takes
    that profile as the source of DeviceCMYK, not as the destination, and never takes the profile
    of a definition file, with `-dPDFX=4` neither (measured).
  - A value of the key other than `false` is refused (`switch.unsupported`) with
    `-sOutputICCProfile`, with a definition that sets `/OutputIntents`, for an output intent profile
    that is not CMYK, and without `-sColorConversionStrategy=CMYK`.
  - All inputs and pages of one output file go to one profile. With `%d` each file takes the
    condition of its page.
  - An RGB condition of a PDF/X file is the source of DeviceRGB, unless `-sDefaultRGBProfile` is
    given or one of the cases 2 to 4 applies.
  - `-sOutputICCProfile` or `-dUsePDFX3Profile=false` beside a definition that sets
    `/OutputIntents`: the colours go to the profile of the key, and the intent of the definition is
    written as asked, with the claim. Where the two profiles differ, the warning
    `pdf.output_intent` says so. With `-sOutputICCProfile` Ghostscript writes the same and does
    not name the difference (measured).
  - A definition whose output intents have no CMYK profile, but one of another colour space, is
    written as asked too: the colours go to the built-in profile, with the same warning.
- `pdfwrite` with `-sColorConversionStrategy=RGB` or `=Gray` reads the colours of a first input
  that claims PDF/X through the profile of its output intent, chosen as on the CMYK devices
  (above), with a `pdf.by_standard` line. The intent of the input changes nothing in Ghostscript
  (measured).
  - The standard: ISO 15930-7:2010, 6.4.2.4 and 6.4.2.3: DeviceCMYK, or DeviceRGB, is the colour of
    that condition.
  - A CMYK condition is the source of DeviceCMYK, unless `-sDefaultCMYKProfile` is given. At `=Gray`
    an RGB condition is the source of DeviceRGB, unless `-sDefaultRGBProfile` is given; at `=RGB`
    DeviceRGB keeps its numbers. The destination stays that of `-sOutputICCProfile`, or the built-in
    sRGB or sGrey.
  - `-dUsePDFX3Profile=false` gives the built-in profile. A definition that sets `/OutputIntents`
    does not turn this off: it says what the output is, the file says what its colours are.
  - All pages of one output file are read through the profiles of the first selected page. The
    warning `pdf.output_intent` names the first page of a later input with another condition; run
    such inputs apart. At `=RGB` an RGB condition gets no warning: it does nothing in a run of its
    own either. With `%d` each file goes by the condition of its page.
  - A definition whose output intent has a CMYK or a gray profile at `=RGB`, or an RGB profile other
    than that of `-sOutputICCProfile`, is written as asked, with the warning `pdf.output_intent`.
- `-dBlackText` and `-dBlackVector` of `pdfwrite` compare the lightness of a colour, and the profile
  of DeviceCMYK decides it. With a colour conversion they take the source profiles of the
  conversion. Without one they take those that `-sColorConversionStrategy=CMYK` would take: the
  switches, else the output intent of a definition, else the condition of a first input that claims
  PDF/X, with a line that says so; no colour is converted. `-dUsePDFX3Profile=false` gives the
  built-in profile. In Ghostscript the intent of the input changes nothing here (measured). All
  pages of one output file are judged by one set of profiles, that of the first selected page, with
  a `pdf.output_intent` warning where a later input has another condition.
- `pdfwrite` that joins files made for different print conditions, without a colour conversion, writes
  no output intent and no PDF/X or PDF/A claim, as Ghostscript does (measured), and says so with
  `pdf.output_intent` and `conform.dropped`. The numbers of the colours stay.
  - The standard: one document has one print condition (ISO 15930-7:2010, 6.4.2.1), so the intent of
    the first file would be false for the pages of the other.
  - The rule applies where the first input has an intent with `/S /GTS_PDFX`. The same condition is
    the same `/OutputConditionIdentifier` with the same `/RegistryName`, but for `Custom`; else the
    same profile. A page without an output intent forbids nothing. A page with an intent of its own
    in a PDF/X-6 file speaks for itself, and that intent stays (ISO 32000-2, 14.11.5).
  - Under `-dPDFX` or `-dPDFA` with `-dPDFACompatibilityPolicy=1` or `=2`, which ask for a conforming
    file or none, such a join can end with code 1: `pdfx.cannot_conform`, or `pdfa.cannot_conform`
    where a page has DeviceCMYK. Ghostscript exits with 0 (measured).
  - To state a condition for the joined file, give a definition file that sets `/OutputIntents`, or
    convert with `-sColorConversionStrategy=CMYK`.
- `pdfwrite` with `-sColorConversionStrategy=CMYK` keeps the output intent of the first input whose
  profile is the one the colours went to, wherever that profile comes from, and removes the others.
  A PDF/X or PDF/A claim then stays if the conversion breaks none of its rules. The intent of a PDF/X
  file belongs to it (ISO 15930-7, 6.4.2.1) and is still true. All intents go, and the claims with
  them, when the profile is another one or when a selected page of any input is made for another CMYK
  condition (warning `pdf.output_intent`); a definition that sets `/OutputIntents` replaces them. A
  claim of a part the engine does not know is always dropped. Ghostscript removes the intents of the
  input always (measured).
- `pdfwrite` with `-sColorConversionStrategy=CMYK` keeps what covers under overprint mode 1 (ISO
  32000-2, 8.6.7): the rule that a zero component leaves the colour beneath holds for DeviceCMYK
  only, and for ICC-based colour with the profile of the output (8.6.5.7). RGB, gray and other
  ICC-based colour marks all four inks, so where it becomes a CMYK colour with a zero it is written in
  a DeviceN of the four process inks (8.6.6.5). Ghostscript writes DeviceCMYK, and the colour beneath
  shows through (measured).
  - Where the engine cannot write such a colour so, the run stops with `transform.not_ready` and
    names the object: a page without a resource dictionary, a resource dictionary shared with a
    mask. `-difPDFKeepUnconverted=true` leaves the object as written. With `-dBlackText` or
    `-dBlackVector` the run can also stop so at a form that inherits such a colour and in which
    the switch paints black. Content that no page shows (the `/D`, `/R` and other `/N` appearances
    of annotations, annotations that do not print, patterns and glyphs that nothing paints, forms
    with an empty `/BBox`, template pages) does not stop the run: it stays as written, with
    `transform.uncalled`.
- 1-bit devices, the halftone and transfer of the file (ISO 32000-2, 10.5, 10.6.5.1,
  3.15):
  - `/HT` in an ExtGState is ignored: the device's default screen stays. Ghostscript
    takes halftones of type 1 and 6 on `tiffsep1` and `pbmraw`.
  - `/TR /Identity` and `/TR2 /Default` are ignored, as deprecated in PDF 2.0, so the
    default transfer stays; Ghostscript's `/TR /Identity` removes its lightening at 150
    to 799 ppi.
  - The default transfer is applied once (10.5). On a page whose resources hold an
    ExtGState with `/ca` below 1, Ghostscript screens opaque objects as if it were applied
    twice, so at 150 to 799 ppi on `pbmraw`, `pngmono` and `tiffsep1` such pages come out
    darker than in Ghostscript.
  - Paint inside a coloured tiling cell is screened at the device-space phase, as every
    other paint ("All halftones are defined in device space", 10.6.1; 10.6.4). Ghostscript
    anchors each plate's screen at the cell's own raster, so cells that do not lie on
    whole screen tiles from the page origin differ (measured: 43,255 pixels on `pngmono` at
    150 ppi, 693,687 on `tiffsep1` at 300 ppi).
- A transfer function in an ExtGState (`/TR` or `/TR2`, alone or an array of four) is
  ignored on every device, as deprecated in PDF 2.0 (ISO 32000-2, Table 57, 10.5, 3.15):
  the run goes on with the default transfer and the page gets one `pdf.by_standard`
  warning. Ghostscript applies the function to fills and images on every device
  measured (`pnggray`, `png16m`, `tiff32nc`, `tiffsep`, `pngmono`, `tiffsep1`). The
  ExtGState of a shading pattern is read the same way: its `/TR` or `/TR2` is not applied,
  with the same note once per page (measured: on `png16m` Ghostscript applies it, up to 63 of
  255 levels, and on `tiffsep` it does not).
- The ExtGState of a shading pattern (ISO 32000-2, Table 75, 11.6.7) may hold any key; only
  the parameters that affect `sh` are used. `/RI` and `/UseBlackPtComp` change the
  conversion of the shading's colour as they do on a page, `/UseBlackPtComp /OFF` with the
  note of the `/UseBlackPtComp` entry below. The line, text, device and overprint keys and
  unknown keys are not used, with no message, as Ghostscript does not use them (measured); the
  page's own overprint at the fill governs.
- A function-based (type 1) shading: each pixel takes the value of the function at its
  centre (ISO 32000-2, 8.7.4.5.2), whatever the smoothness `/SM`. Ghostscript divides the
  domain and interpolates; at `/SM 0.2` its colour differs from its own `/SM 0` render by
  up to 81 of 255 levels (measured on a 21 × 2 table with a bump, 72 ppi).
  A type 1 shading may also differ from Ghostscript in the colour at the end of one of
  its division lists (measured: one pixel, 20 of 255 levels against
  Ghostscript at `/SM 0`).
- A mesh shading of triangles (types 4 and 5): each pixel takes the colour at its centre,
  the vertex colours or the parameter `t` interpolated linearly in the triangle and the
  function called for that pixel (ISO 32000-2, 8.7.4.5.5, 8.7.4.5.6), whatever `/SM`.
  Ghostscript divides the triangle until a part is smooth enough, so its colours differ,
  mostly within the smoothness, at single pixels by more (measured on pages with small
  icons: Ghostscript up to 49 of 255 levels off the exact colour, which the engine has
  there). Both paint the same pixels (measured). Along the edge of an element, outside its
  triangle, the colour is that of the nearest point of the triangle, and single pixels may
  differ from Ghostscript (measured: up to 20 pixels of a 100 × 100 page, by 14 to 112 of
  255 levels).
- A mesh shading of patches (types 6 and 7): each pixel takes the colour at its centre, that
  of the point of the patch that lies there, the colours or `t` of the corners interpolated in
  both directions and the function called for that pixel, whatever `/SM`; where the patch
  folds, that of the largest `v`, then of the largest `u` (ISO 32000-2, 8.7.4.5.7,
  8.7.4.5.8). Ghostscript shows the same sheet of a fold, but divides the patch until a part is
  smooth enough. Both paint the same pixels (measured). A pixel painted beside the patch takes the
  colour of its nearest point. The colours differ most beside a fold or an edge (measured on
  100 × 100 pages of folded patches: up to 60 pixels over 13 of 255 levels). Inside a
  fold Ghostscript shows another of the sheets in narrow runs of pixels, and where the colour
  changes by over 13 levels a pixel it can have the colour of a point beside the centre, up to
  half a pixel off, at one measured pixel one and a half.
- A mesh shading (types 4 to 7) whose `/Decode` gives a vertex or a corner a `t` outside the
  domain of the function: `t` is interpolated as it is, and the function clips each interpolated
  value to its domain (ISO 32000-2, 7.10.1), with one `pdf.by_standard` note for the
  shading. Ghostscript clips `t` at the vertex, which moves the colours inside the triangle or the
  patch (measured: 128 against 204 of 255 levels in a triangle; a third of the pixels of a patch
  over 13 levels, by up to 102).
- An edge flag of a type 4 mesh above 3: only its two lowest bits are used (ISO 32000-2,
  Table 81), with one `pdf.by_standard` note for the shading. Ghostscript reads the whole
  number and ends the mesh there with "error in shading" (measured).
- Where the function of a type 1 shading in a shading pattern fails, the pixels keep the
  `/Background` of the shading (ISO 32000-2, Table 77: first the background colour, then
  the shading); Ghostscript leaves them unpainted, without the background (measured).
- A mesh shading (types 4 to 7) over an `/Indexed` space: the index of a vertex, and of
  the `/Background` of the shading, is rounded to the nearest integer (0.5 up) and
  adjusted into the range 0 to `hival` (ISO 32000-2, 8.6.6.3, 8.7.4.4), with a
  `pdf.by_standard` note where this differs from cutting the fraction off. Ghostscript
  cuts the fraction off; with a vertex index outside the range it stops a shading of
  types 5 to 7 with an error there and, in type 4, leaves out the triangles that use the
  vertex, without a message (measured).
- DeviceGray on CMYK plates: Ghostscript passes the gray level through a tone curve
  before it becomes K; the engine writes K = 1 − gray and leaves C, M and Y empty,
  whatever the rendering intent (ISO 32000-2, 10.4.2.3). An ICCBased gray goes through its
  profile (8.6.5.5), also when that is the default gray profile, with a `pdf.by_standard` note
  of its own; Ghostscript paints that one as DeviceGray, in K alone (measured).
- DeviceCMYK in a transparency group whose space is DeviceGray, or on a page with
  transparency whose page group is DeviceGray, becomes gray by ISO 32000-2, 10.4.2.3,
  1 − min(1, 0.3 C + 0.59 M + 0.11 Y + K), and the gray becomes K = 1 − gray, with the
  `pdf.by_standard` note of DeviceGray. Ghostscript converts through its default profiles, so
  C, M and Y take part (measured: `0.2 0.3 0.4 0.1 k` at half opacity over red in such a form
  group gives C, M, Y, K 0, 127, 127, 49 in the engine and 44, 160, 161, 7 in Ghostscript).
- Bytes before the `%PDF-` header: Ghostscript counts cross-reference offsets from the
  first byte of the file and rebuilds the table when they count from the header; the
  engine counts them from the `%` of the header (ISO 32000-2, 7.5.2), also with
  `-dPDFSTOPONERROR`.
- A soft mask set inside a Type 3 glyph that uses `d0` (ISO 32000-2, 9.6.4, 11.6.5.1,
  11.6.6): the mask group starts with the text colour, which is converted into the group
  colour space and then into luminosity. Ghostscript takes the first device component of
  the text colour when the mask content paints with it. Where the glyph or the mask content
  sets its own colour, both agree. The page reports `pdf.by_standard`.
- A stencil mask in a Type 3 glyph with `d1` shown under a soft mask of the graphics state is
  painted through the mask (ISO 32000-2, 9.6.4, 11.6.4.3), without a note. Ghostscript
  reports a recoverable image error and does not paint it (measured).
- Strokes (ISO 32000-2, table 51, 10.7.4, 10.7.5, 8.4.3.6 and 9.3.6). The page reports
  `pdf.by_standard` once, with the number of strokes where one of the rules below
  applies; the message names the clause of each rule below that applies on the page:
  - stroke adjustment: unless the file sets `/SA`, the engine does not adjust strokes,
    at any resolution (table 51: initial value false; 10.7.5). Ghostscript adjusts them
    when the lower of the horizontal and vertical resolutions is below 150 ppi, path
    strokes and the strokes of text alike. When the file sets `/SA`, both follow it;
  - thin lines: without stroke adjustment, a stroke thinner than a device pixel marks
    every pixel it touches (10.7.4); Ghostscript draws one pixel per row. The engine
    draws them as Ghostscript does in three cases: with `/SA true`, inside a Type 3
    glyph, and at width 0. With anti-aliasing a line of width 0 (8.4.3.2), and one thinner
    than a pixel under `/SA true` (10.7.5), is as thick as one pixel of the finished
    picture, as without it. A straight horizontal or vertical line of width 0, and one of any
    width under `/SA true`, stands on whole pixels of the finished picture and is a whole number
    of them thick, the nearest to its width and at least one (10.7.5), with anti-aliasing and
    without: `1 w` under `/SA true` at 72 ppi is one pixel and `2 w` two, where Ghostscript
    without anti-aliasing draws two and three (measured). A line that touches one of the last
    two parallel ones is widened to meet it where whole pixels would leave a gap, so a hatched
    area stays solid; touching strokes drawn in another order can show a gap of a pixel. The
    ends of dashes, and of separate lines shorter than 8 pixels, are not moved along the line
    and can be gray. With anti-aliasing these stay spread over the pixels they cross: a path
    with a slanted or curved piece, a path with a line on or within a pixel of an edge of its
    clip (such as table cells clipped to themselves), a path of more than four straight lines
    one of which is shorter than a pixel, Type 3 glyphs, stroked text and pattern cells. Without
    it the horizontal and vertical lines of all these have their whole pixels too, and only
    slanted and curved pieces can be thicker than their width, by up to 1.4 pixels. A pattern
    cell is scaled a hair down, as in Ghostscript, so there a width half way between two whole
    numbers of pixels can take the lower one: `1.5 w` at 72 ppi is one pixel in such a cell.
    Also without anti-aliasing, under `/SA true`: a line of a pixel and wider on the edge of its
    clip or of the page stays, on the pixel inside; a dot (a line without length, with round
    caps) is as many whole pixels across as is nearest to its width, and one thinner than a
    pixel, but not of width 0, is the one pixel that holds its point, where Ghostscript can lose
    it, and a dotted line with it (measured); a line or a dot thinner than a pixel on the right
    or bottom edge of its clip or of the page leaves nothing, as in Ghostscript (measured).
    Ghostscript counts in samples: with 4 alpha bits the line of width 0 is one sample thick,
    about a quarter of the ink, and `1 w` under `/SA true` lies on two pixels wherever it is
    (measured). Of this, the page reports with `pdf.by_standard` only the lines of a pixel and
    wider and the dots under `/SA true`, without anti-aliasing. With `-dDownScaleFactor` the
    pixel is that of `-r`, as in Ghostscript;
  - dash patterns: dashes are drawn at any length, and the array is taken in order
    (8.4.3.6). Ghostscript draws a stroke solid when every element of its dash array is
    shorter than half a device pixel (0.5/h pixels when half the line width, h, exceeds
    1 in user space); and with an odd dash array, when its first element ends
    exactly at a vertex as a gap, Ghostscript takes the first element again instead of
    the second;
  - text strokes: the line width and the dash pattern are in user space, and the glyphs
    are filled and stroked one at a time (9.3.6). Ghostscript measures the line width
    along the horizontal axis of text space and strokes under the text rendering matrix
    of 9.4.4 without the CTM. Its pen therefore equals the engine's at any font size
    when that matrix only rotates, reflects or scales both axes alike, and is an ellipse
    when `Tz` is not 100 or the matrix is skewed or scales its axes unequally. It lays
    the dash pattern out in text space, and in modes 2 and 6 fills a whole string before
    it strokes it.
- A fill or a clip without width or height, such as `10 10 0 20 re`, or a subpath without one,
  paints every pixel it touches wherever it lies (ISO 32000-2, 10.7.4). Ghostscript without
  anti-aliasing paints nothing for one without width, or for a point, on a whole pixel
  coordinate, nor for a flat subpath on one beside another subpath of the same path (measured).
  A piece without width inside a subpath that has an area still paints nothing on a whole pixel
  coordinate, as in Ghostscript. The page reports nothing for this.
- The row of pixels that a page covers by half at its top, such as that of a page 100.5 pt high
  at 72 ppi, is part of the page and is painted (ISO 32000-2, 10.7.4). Ghostscript without
  anti-aliasing leaves it white (measured). The page reports nothing for this.
- Images with their own `/SMask`, images under a soft mask of the graphics state, in a
  transparency group painted under one or inside a soft mask group (ISO 32000-2, 10.7.4): an
  image, its `/SMask` or `/Mask` stream or a stencil mask paints the pixels whose centres lie
  inside it, each with the sample at its centre, as the same image does on a page without a
  soft mask. Ghostscript grows to whole pixels every image with its own `/SMask`, every image
  of the first object painted after the mask of the state is set, and every image inside a
  soft mask group; a later object under the same mask it places as on a page without one.
  Such an image is therefore up to one pixel larger at each edge in Ghostscript and takes
  other samples inside. The page reports `pdf.by_standard` where the pixels of an image
  differ, also for a stencil mask one sample wide or high, which Ghostscript grows when it is
  a later object under a mask of the state.
- Images and stencil masks, on a page and under a soft mask (ISO 32000-2, 10.7.4: "only those
  pixels whose centres lie within the region shall be painted"). Four cases differ from
  Ghostscript, each by up to one pixel at an edge:
  - A stencil mask one sample wide or high covers the pixels whose centres lie inside it.
    Ghostscript grows it to whole pixels on a page, in a form and in a tiling pattern cell
    whose resources name transparency: one sample of 2.6 pixels a side at 6.7 paints 2 × 2
    pixels here and 4 × 4 there (measured). Under a soft mask see the item above.
  - An image or a stencil mask narrower than a pixel paints nothing where it covers no centre.
    Ghostscript moves one with a single sample across that side to the nearest centre
    (measured). A rule drawn as such an image 0.4 pixels high is therefore missing at 6 places
    of 10. Draw such a rule as a fill or a stroke, which always paints, or print at a higher
    resolution.
  - Where an outer edge of an image falls exactly on pixel centres, the pixels of the edge at
    the smaller device coordinate are painted and those of the other edge are not.
    Ghostscript does the opposite along the rows of some kinds of images (measured). An edge
    between two samples on a centre is not settled by the standard, and the sample is that of
    Ghostscript on a device of the same class: plates (`tiffsep`, `tiffsep1`, `psdcmyk`,
    `psdcmyk16`) or composite (`tiff32nc`, `tiff64nc`, `png16m`, `pnggray` and the like; on
    every device also an image's own `/SMask`, and an image painted directly in the content of a
    luminosity mask, not in a group inside it, nor with an `/SMask` of its own, nor under a soft
    mask of the graphics state). The two classes differ for images of several components and of
    16 bits (measured).
    On the 1-bit devices (`tiffsep1`, `pngmono`) Ghostscript has a rule of its own for 8-bit
    images on a page without transparency, by the direction of the row; there the sample is
    still that of the class.
    An image with a side longer than 8.4 million pixels, or a corner as far from the page, which
    Ghostscript cuts there and draws elsewhere or not at all, is painted where its matrix puts it,
    without the filter of `/Interpolate` and with the note. Inside a Type 3 glyph it is cut as in
    Ghostscript, and may be missing there without a note.
  - A tiling pattern cell along the device axes whose step is not a whole number of pixels: an
    upright image that reaches the far edge of the cell, also one that the filter of
    `/Interpolate true` draws, paints there the pixel whose centre it covers at the true place
    of the cell. Ghostscript leaves it bare at `TilingType` 2 in a
    cell whose resources name transparency: 494 pixels of 100 × 100 at a step of 10.3
    (measured).

  The page reports `pdf.by_standard` where Ghostscript's placement gives other pixels, also
  when the image paints none. Ghostscript's placement is kept inside a Type 3 glyph, whose scan
  conversion 10.7.4 leaves open, and for an image that the filter of `/Interpolate true` draws.
- Text at font size 0 or with `Tz 0` (ISO 32000-2, table 103 and 9.4.4): no glyph is
  drawn or clips, and the text position moves by the character and word spacing as 9.4.4
  gives it (vertically also by the glyph's vertical displacement at `Tz 0`), for every
  font kind. Ghostscript shows nothing and does not move, so the later glyphs of the same
  text object stand elsewhere. The page reports `pdf.by_standard` when such a glyph
  follows a move.
- The advance of a Type 3 glyph (ISO 32000-2, Table 110, `Widths`): only the horizontal
  component of the width through the `/FontMatrix` counts, with its sign, and it is 0 where
  the matrix turns by 90 degrees. Ghostscript moves by the length of the whole vector, so
  where the first number of the matrix is negative or the second is not 0 the two put the
  glyphs after the first elsewhere (measured: 256 to 512 pixels at 72 ppi; equal otherwise).
  This holds on the page, in the outlines of `-dNoOutputFonts`, in the `bbox` device and in
  `txtwrite`. The page reports `pdf.by_standard` where a glyph is shown after such a move.
  Under `Options::gs_mode` the engine moves as Ghostscript does.
- Type 3 text in text rendering mode 7 (ISO 32000-2, 9.3.6: with mode 3 or 7 it "shall not be
  rendered"): the glyphs are not drawn, and the position moves as in Ghostscript, which draws
  them at 7 and hides them at 3 (measured: 1344 pixels). The page reports `pdf.by_standard`.
  On `bbox` they do not count either; in Ghostscript they do (measured).
- `bbox`, what counts as a mark and how far it reaches (ISO 32000-2; the behaviour of
  Ghostscript is measured):
  - a Separation `/None` does not count: painting in it has no effect (8.6.6.4).
    Ghostscript counts it;
  - what the group of a soft mask paints does not count: it gives mask values and is not
    painted (11.5.1, 11.6.5.1). Ghostscript counts it, with `-dNOTRANSPARENCY` it does not;
  - `sh` of a shading with a `/BBox` counts inside that box (8.7.4.3, table 77).
    Ghostscript counts the whole clip;
  - every mark ends at the page (14.11.2.1). In Ghostscript a shading and the group of a
    soft mask leave it by a pixel, and so does what touches its right side: a shape that
    begins there counts whole, however far it goes;
  - a line on the right or the top side of the page does not count, its pixel is past the
    page (10.7.4). Ghostscript counts one on the right side;
  - a projecting square cap ends half a line width past the end of the line (8.4.3.3,
    table 53). Ghostscript takes it further, by the half width times the square root of 2;
  - a stroked closed subpath of two points, or a stroked rectangle of zero height, ends at
    its points under mitre and bevel joins: a closed subpath has no caps (8.4.3.3), and a
    mitre that turns back on itself becomes a bevel (8.4.3.5). The box of Ghostscript takes
    half a line width more at each end, with a projecting cap that half width times the
    square root of 2, though it paints neither.
- `txtwrite`, the Unicode of a glyph (ISO 32000-2, 9.10.2 and 9.10.3; Unicode 3.9). The
  engine writes Unicode scalar values where Ghostscript writes UTF-16 units:
  - a `/ToUnicode` surrogate pair such as `<D83DDE00>` is one character, U+1F600;
    Ghostscript writes the two surrogates, in format 3 as two three-byte sequences;
  - a destination of three or more units, such as `<0041004200430044>`, gives those
    characters, `ABCD`; Ghostscript adds the bytes in groups of four into one 32-bit
    number (U+0084 U+0086); `<00000041>` gives U+0000 `A`, where Ghostscript gives `A`;
  - a lone surrogate in a destination, or a character code in D800–DFFF with no other
    source, is U+FFFD with the warning `pdf.content`; Ghostscript writes the surrogate;
  - a string with a glyph that the drawing font has no metrics for is written; Ghostscript
    drops the whole string;
  - a CJK collection value above U+FFFF is one character; Ghostscript writes its high and
    low 16 bits as two characters;
  - the character of a CID of Adobe-GB1, -CNS1, -Japan1, -Korea1 and -KR with no
    `/ToUnicode` entry is taken from Adobe's CMap `Adobe-<Ordering>-UCS2` (ISO 32000-2,
    9.10.2). Where Adobe's Unicode CMaps (`Uni…`) give the CID a usual character beside a
    radical, a compatibility ideograph, a half-width symbol, a private character or a
    variant form of the map, the usual one is written (U+FA10 as U+585A), and in
    Adobe-Korea1 theirs comes before that of the map. An ASCII code of those CMaps is
    written as that ASCII character, and a variation selector never. A CID without a
    character gives the character code. For 16,396 CIDs of GB1, CNS1, Japan1 and Korea1
    that the engine gives a character, Ghostscript writes the CID number (measured); where
    both have a character and differ, Ghostscript's are mostly private characters, vertical
    forms and compatibility ideographs.
- `txtwrite`, the advance of a glyph (ISO 32000-2, 9.7.4.3): every glyph advances by its
  width; Ghostscript gives a glyph of a Type0 font no advance when its text comes from a
  character code of D7FF or above.
- `/UseCMap` of a `/ToUnicode` CMap (ISO 32000-2, 9.10.3, table 118): the entries of the
  map itself win and the base fills the rest, at every level. Ghostscript lets the base win,
  drops the whole map where `/UseCMap` is `/Identity-H` or `/Adobe-Japan1-UCS2` or where the
  CMap says `usecmap` without the key, and crashes on a circle of two maps (measured). This
  also decides, in rendering, the glyph of a CID font that is not embedded and the text of an
  annotation without `/AP`.
- `txtwrite`, format 4 and Type 3 glyphs:
  - `Tw` is not added for the two-byte code `<0020>` (ISO 32000-2, 9.3.3); Ghostscript adds
    it (measured);
  - `adv` of a Type 3 glyph is the horizontal component of its width through the
    `/FontMatrix` (9.2.4, Table 110), with its sign, 0 where the matrix turns by 90 degrees,
    and the next glyph stands by it; Ghostscript writes the width of `d0` or `d1` over 1000
    whatever the matrix (measured);
  - a show inside a Type 3 glyph starts at the exact origin; Ghostscript rounds that origin
    to a whole pixel (measured).
- `txtwrite`, a simple font with a bare CFF program whose FontMatrix is not
  [0.001 0 0 0.001] (ISO 32000-2, 9.2.4, and table 109, `/Widths`): glyph space is
  one-thousandth of text space for every font type but Type 3, so the engine writes the
  text size as the size and advances each glyph by its `/Widths` width over 1000 times the
  size; a width of 600 at 10 pt advances 6 pt. Ghostscript, with a FontMatrix of 1/2048
  (measured), writes the size as 1000/2048 of the text size (`4.8828` at 10 pt) and
  advances by `/Widths` scaled the same way (2.93 pt), though its own drawing advances such
  a glyph by 6 pt. A CID-keyed CFF with a FontMatrix other than 0.001 likewise advances by
  `/W` over 1000 (9.2.4), where Ghostscript multiplies the width by the matrix (measured).
- Rendering and `txtwrite`, a font that is not embedded, is not symbolic and has no
  `/Encoding` (ISO 32000-2, 9.6.5.1, table 112, and annex D.1; in rendering a `/Type1`
  font): its codes are read by StandardEncoding, the built-in encoding of a Type 1
  Latin-text font program, and rendering notes `pdf.by_standard` where the glyph differs.
  Ghostscript with Liberation Sans, a TrueType program, in its font map reads them by
  WinAnsiEncoding: in rendering codes such as 27, 60, 80, A9, E1 and E9 draw other glyphs,
  in `txtwrite` codes such as 80, 8A, A4, D0 and E9 give other text and other widths. In
  rendering Ghostscript with its own Type 1 fonts (`-dNONATIVEFONTMAP`) draws them by
  StandardEncoding, as the engine does; `txtwrite` was not measured so.
  With the symbolic flag the engine reads such a `/Type1` font by StandardEncoding too
  (9.6.5.1 and table 112: the built-in encoding of the font, here of the Type 1 Latin-text
  substitute), and notes `pdf.by_standard`; the measured differences in rendering are codes
  27 and 60 (measured), codes 21–7E otherwise draw as Ghostscript
  draws them (measured), and codes 80–FF with the flag are not measured. The exact names
  Symbol and ZapfDingbats take their own programs, with their own built-in encodings.
- Rendering, a Type 1 program whose encrypted part puts a `/FontMatrix` into the font
  dictionary after the glyphs (Adobe Type 1 Font Format; ISO 32000-2, 9.9.1): the engine
  takes the last definition in the font dictionary and notes `pdf.by_standard`. Ghostscript
  takes the matrix of the clear text where there is one (measured), and draws
  nothing of a program whose only `/FontMatrix` is put so (measured). With no such definition
  after the glyphs, the matrix of the clear text is taken over one in the encrypted part.
  Without a matrix in the clear text, definitions in several places of the encrypted part,
  none of them after the glyphs, are not decided, and the show is left out as
  `render.unmodelled`.
- Rendering, a Type 1 or CFF program with `/PaintType` other than 0 (ISO 32000-2, 9.9.1):
  the entry is ignored and the text rendering mode paints the glyphs. Ghostscript strokes
  those of a Type 1 program (measured), where the engine notes
  `pdf.by_standard`, and fills those of a CFF program (measured), with no note.
- CMap streams (ISO 32000-2, 9.7.5). Streams whose `/UseCMap` chain is a circle of two or
  more are refused (`pdf.content`, 9.7.5.3); Ghostscript 10.08 crashes on such a file
  (measured). A valid CMap with a codespace range and no mapping is read
  by its codespace range, where Ghostscript reads codes of 4 bytes (measured); the page notes
  `pdf.by_standard` where the two differ.
- Rendering, an embedded OpenType `CFF2` font program (ISO 32000-2, Table 125): the engine
  draws it through FreeType and notes `pdf.by_standard`; Ghostscript 10.08 rejects OpenType
  `CFF2` and draws the font without its program (measured). A bare
  `CFF2` stream outside an OpenType container is refused as broken (`9.9`, `pdf.content`).
- Rendering, a font that is not embedded and is substituted by its flags with width
  fitting: a shown code outside FirstChar…LastChar takes `/MissingWidth` as it is (ISO
  32000-2, table 109, `Widths`); Ghostscript scales it by the fitting factor, so the glyphs
  after such a code stand elsewhere (measured). The page notes
  `pdf.by_standard`. A code inside FirstChar…LastChar past the end of a short `/Widths`
  draws as Ghostscript draws it (measured).
- Rendering, a font that is not embedded and is substituted by its flags, with a `/Widths`
  sum that makes the width fitting factor negative: the glyphs are fitted and drawn as
  Ghostscript draws them (scaled by the factor, so turned by 180°), and each glyph advances
  by its `/Widths` width (ISO 32000-2 9.4.4 and table 109); Ghostscript reverses the
  advance, so the following glyphs stand elsewhere (measured). The page notes `pdf.by_standard`.
- Indexed colour: Ghostscript drops the fractional part of an index that is not a whole
  number, for example one that an image sample gives through `/Decode`; the engine
  rounds it to the nearest whole number (ISO 32000-2, 8.6.6.3). For an index a colour
  operator gives, Ghostscript rounds up from a fractional part above 0.49999 (Ghostscript not
  measured).
- A page within 0.032 pt of a paper size, from Ghostscript's own table or set by
  `-sPAPERSIZE`, `-dDEVICEWIDTHPOINTS`, `-dDEVICEHEIGHTPOINTS`, `-dDEVICEWIDTH` or
  `-dDEVICEHEIGHT` without `-dFIXEDMEDIA`, `-g` or `-dPDFFitPage`: Ghostscript resizes
  the page to that size and moves the content to its centre; the engine keeps the page
  box as the medium (ISO 32000-2, table 31, `MediaBox`) and warns.
- `-dUseCropBox`, `-dUseTrimBox`, `-dUseBleedBox` and `-dUseArtBox` on a box whose corners
  stand the other way round, on the raster devices and `pdfwrite`: the engine puts them in
  order, since a rectangle is given by any two diagonally opposite corners (ISO 32000-2,
  7.9.5), and then takes the part of the box within the MediaBox. Ghostscript takes the
  corners in the order of the file, so the page has another size where such a box reaches
  beyond the MediaBox along an axis whose corners are inverted: `/CropBox [90 10 -50 90]` on a
  page of 100 × 100 pt is 90 × 80 pt in the engine and 140 × 80 pt in Ghostscript, on the
  raster and in `pdfwrite` alike (measured with `-dUseCropBox`). There the engine
  warns, `pdfwrite` once per input.
- One of these keys on a box with no area inside the MediaBox: the run stops with
  `switch.unsupported` on every device, also under `-dPDFFitPage` where the device takes it, as
  Ghostscript stops there (measured). Ghostscript keeps the files of the pages before, the engine
  writes none. With `-dFIXEDMEDIA` or `-g` alone, where the device takes them, such a page is
  white, as in Ghostscript.
- `-dPDFX`, a page without a TrimBox and an ArtBox: the engine sets the TrimBox, and
  under `=3` and `=4` the BleedBox, to the visible area, the CropBox within the MediaBox
  (ISO 32000-2, 14.11.2); Ghostscript sets them to the MediaBox, and where the CropBox is
  smaller it writes the whole file without boxes or claim. Under `=1` the engine writes
  only the TrimBox, the box PDF/X recommends (ISO 15930-1, 6.14), and keeps the boxes of
  the input; Ghostscript writes an ArtBox and removes the TrimBox and BleedBox of the
  input. Under `=3` and `=4` Ghostscript writes a BleedBox equal to the MediaBox on a page
  that has none, also beside the page's own TrimBox or ArtBox, and under `=3` over a
  smaller CropBox; under `=4` a page with its own ArtBox and a CropBox smaller than the
  MediaBox keeps its ArtBox and CropBox, gets no TrimBox and no BleedBox, and the file gets
  no claim (one measured page; Ghostscript warns that the TrimBox does not fit inside the
  CropBox). The engine writes a BleedBox only where it writes the TrimBox: the BleedBox is
  optional and must not extend beyond the CropBox (ISO 15930-6, 6.8; ISO 15930-7, 6.12). Under
  `=3` Ghostscript moves an ArtBox to the TrimBox; the engine keeps it, since a page has a
  TrimBox or an ArtBox (same clauses). A TrimBox, ArtBox or BleedBox that is not an array is
  removed, or replaced where the engine writes that box, under every
  `-dPDFACompatibilityPolicy`; Ghostscript writes none either, under policies 1 and 2 too
  (measured).
- `-dPDFX=4`: the engine writes the PDF/X-4 claim only when the written file passes its
  PDF/X-4 check. It invents no `/Trapped` (ISO 15930-7, 6.9), and device colour other
  than that of the output intent is a violation (ISO 15930-7, 6.4.3.2): such a file gets
  no claim and a `pdfx.no_claim` warning. Ghostscript writes the claim there too. The
  author states `/Trapped` and a missing date in a `/DOCINFO` mark, in a definition file or
  in `-c`, that follows the input; the engine repairs some other violations itself ([Output
  files](output.md#pdfwrite)). An XMP packet that gives a property twice with two values (ISO
  16684-1, 6.1), or has an `xmp:CreateDate`, `xmp:ModifyDate` or `xmp:MetadataDate` that is
  not a date, gets no claim unless the conversion mends it.
- Halftones under `-dPDFX`: the engine keeps the `/HT` halftones of the file. Under `=4`,
  and under `=1` and `=3` when the input or a `/DOCINFO` mark states a PDF/X claim the
  engine can check, it removes only `/HalftoneName` and `/TransferFunction /Identity`
  where PDF/X forbids them (ISO 15930-7, 6.13); Ghostscript 10.08.0 writes no `/HT` there
  (measured).
- Annotations under `-dPDFX`: only an annotation not entirely outside the BleedBox
  breaks PDF/X (ISO 15930-7, 6.17), and `-dPDFACompatibilityPolicy=1` removes those.
  Ghostscript treats every annotation but TrapNet and PrinterMark as not allowed,
  wherever it lies: with policy 0 it writes the file without boxes or claim, with policy
  1 it removes them all.
- Ink names: a Separation or DeviceN colorant named `N`, `No`, `Non` or with an empty
  name is an ink with its own plate, and only `All` and `None` are special (ISO 32000-2,
  8.6.6.4). Ghostscript writes no plate for such a Separation and paints it through its
  alternate colour space; in DeviceN it does not paint the component `N`.
- A colorant name cut at byte 0 (`#00`) to `All` or `None`: the engine reads it as Ghostscript
  does, not as the special name: `All` is an ink with its own plate, a Separation `None` paints
  through its alternate colour space, a DeviceN `None` paints nothing. `pdfwrite` copies the
  colour space object unchanged (principle 1), where Ghostscript `pdfwrite` writes the cut name,
  so its output renders as the special name (measured).
- An `/Indexed` `hival` written as a real with an integer value (ISO 32000-2, 8.6.6.3: an
  integer): read as that integer, as Ghostscript does, with `pdf.gs_reading` at `cs`, `CS` and
  an image ("Indexed hival is the real R (ISO 32000-2 §8.6.6.3: an integer): read as N, as gs
  does").
- NChannel: the components named in `/Process` `/Components` are the process colorants
  of a CMYK process space, by place (ISO 32000-2, 8.6.6.5); Ghostscript makes spot
  plates of them.
- NChannel with a spot colorant that is not on the device: its components are evaluated
  individually (ISO 32000-2, 8.6.6.5). On the CMYK composite devices (`tiff32nc`,
  `tiff64nc`, `tiffscaled32`, `tiffscaled4`, `pamcmyk32`, `jpegcmyk`, `inkcov`, `ink_cov`)
  and on the RGB and gray devices, unless the document is drawn as in print and the colorant has
  a plane, the engine paints a spot colorant through its own
  `/Colorants` Separation (Table 70), a process component as its process colorant, and
  mixes them. The clause leaves the mixing open; here the contributions multiply, inks as
  1 − (1 − a)(1 − b) and light, in an RGB or gray space, as a · b. The process components and the
  entries over DeviceCMYK are mixed first, in CMYK; an entry over another space goes
  through that space and is mixed in the space painted in. The Device space of an entry is not
  replaced by a `/Default*` of the page. Ghostscript paints the whole colour through the
  DeviceN alternate (measured). Where the document is read as Ghostscript
  reads it, a `/Colorants` entry that is a name of the `/ColorSpace` resources reads as
  the value the resource holds, as if written there (measured). Painted as Ghostscript paints
  them, through the alternate:
  - a spot colorant with no `/Colorants` entry (measured);
  - an entry that does not parse, is not a Separation, or whose function is broken or does not
    have one input and as many outputs as its alternate has components;
  - a DeviceN without `/Subtype /NChannel` (measured);
  - on RGB and gray devices, an NChannel with a `/Process` that is not CMYK and names
    components, and one with a name Cyan, Magenta, Yellow or Black but no `/Process`,
    broken input by Table 70.

  Where `pdfwrite` converts such a spot colorant, an entry over a space other than DeviceCMYK
  still gives way to the alternate of the whole DeviceN.
- A Separation or DeviceN component named Cyan, Magenta, Yellow or Black is the ink of the device
  (ISO 32000-2, 8.6.6.4): its value goes to the plate as it is, also with a CMYK profile other
  than the output one. An NChannel process component is a value of its `/Process` colour
  space (8.6.6.5) and is converted from that profile to the output one. Ghostscript does the
  opposite in both on a page without a transparency group (measured). With one profile for both
  the two agree.
- An ICCBased colour space whose `/Range` is not that of its profile (ISO 32000-2, 8.6.5.5,
  Table 65: it "shall match"): read as Ghostscript does, with a `pdf.content` note. The colours of
  fills, tints and shadings are clamped to the `/Range`; the samples of an image are not, and
  its default `/Decode` is 0 to 1. A `/Range` of fewer than 2 · `/N` numbers is read as absent,
  with a note. Where the profile cannot be used and the `/Alternate` is not a Device space, the
  numbers are those of the alternate, so the `/Range` holds for images too; Ghostscript paints
  them through the Device space of `/N`.
  A pair of `/Range` with its larger number first, over a profile that is used or in a Lab space,
  turns each value of a fill or a shading into one of its two ends; where the profile cannot be
  used, such a pair of the ICCBased `/Range` is ignored. An Indexed table over a Lab space with
  such a pair of a* or b* reads that component's bytes into -128 to 127, as in Ghostscript. Where
  the profile cannot be used and the space is read as the Device space of its `/N`, a colour is
  clamped to a pair given in order; Ghostscript ignores the `/Range` there.
- An ICCBased colour space whose profile cannot be used, for example a damaged profile
  stream or a profile of version 5: the engine paints through its `/Alternate`, a
  Separation alternate with its own plate (ISO 32000-2, 8.6.5.5). Ghostscript, measured
  on a one-component space, paints it as DeviceGray and writes no plate for a Separation
  alternate.
- A damaged ICC profile that still links: its end is cut off, or its tag table points outside it
  or to nothing (ICC.1:2022, 7.2.2, 7.3.4, 7.3.5). The engine reads it without what is missing and
  so gives the plates of Ghostscript (measured), which may come from the table of another
  rendering intent; Ghostscript says nothing, the engine warns: `pdf.content` for an ICCBased
  profile of the file, `render.profile` for a profile of the options (the output profile, those of
  DeviceCMYK, DeviceRGB and DeviceGray, the proof profile, the output profile of an object kind,
  the device link of `-sDeviceLinkProfile`). Where pages are drawn it warns once for each page, of
  the device link once a run; a conversion by `-sColorConversionStrategy` warns once a run and
  names the profiles of the file that it read, a profile that does not open included. With
  `-dOverrideICC` the conversion does not read them and does not name them. Bytes after the profile
  are no damage.
- An ICCBased colour space whose `/Alternate` does not parse: the engine reads it as
  without `/Alternate` (ISO 32000-2, 8.6.5.5, Table 65), as Ghostscript does; with a
  profile it does not use, a fill takes the device space of `/N`, as in Ghostscript; an
  image in it is left out, as Ghostscript leaves it out, with an omitted-object record of
  the reason `colour` and a `pdf.gs_repair` note; only under `-dPDFSTOPONERROR` does it
  refuse the page.
- An ICCBased colour space whose `/N` disagrees with its Gray, RGB or CMYK profile
  (ISO 32000-2, 8.6.5.5, Table 65 gives no reading): where the engine reads as
  Ghostscript (rendering, `info`, separations, the command line) the space has the
  profile's number of components, and under `-dPDFSTOPONERROR` it is the device space of
  `/N`, as in Ghostscript; editing and conversion read it by `/N`. Components that the
  `sc` operands do not set stay 0.0, the initial colour of the space (ISO 32000-2, 8.6.8,
  Table 73); Ghostscript keeps K at 1.0 there, so a CMYK profile under `/N` 1 or 3 is
  drawn with more black in Ghostscript. Under `-dPDFSTOPONERROR`, `cs` or `CS` of such a
  space with no `/Alternate` that parses keeps the current colour where the current space is
  the device space of `/N` and else sets every component to 0, as Ghostscript does (measured); with an `/Alternate` it sets the initial colour, as
  Ghostscript does, after an ICCBased current space of every `/N` too (measured).
- A `cs` operand `/RGB`, `/G` or `/CMYK` that names a `/ColorSpace` resource: the engine
  reads the resource, since the operand of `cs` is a family without parameters or a
  resource name (ISO 32000-2, 8.6.8, Table 73) and the abbreviations are for inline images
  only (8.9.7, Table 92). Ghostscript reads it as DeviceRGB, DeviceGray, DeviceCMYK, with
  "used inline colour space inappropriately", also where the resources define that name,
  and stops on `/CMYK` so under `-dPDFSTOPONERROR` (measured). So a
  current ICCBased space named `/RGB` gives another colour at a later `cs` of a space read
  by `/N` (measured); the same file with another name is drawn as
  Ghostscript draws it. With no resource of that name (absent, null or referring to an object
  the file does not define, at any level), the engine reads DeviceRGB, DeviceGray or
  DeviceCMYK at `cs` and `CS` as Ghostscript does, with `pdf.gs_repair`, and never stops,
  also under `-dPDFSTOPONERROR` (measured). Two shapes keep the
  reading of a name the resources do not hold: an entry on the search path above `/Size`
  (`pdf.by_standard`), and, under `-dPDFSTOPONERROR`, a null own `/Resources` (on the page a
  stop, as Ghostscript stops there whatever the operator, measured;
  in other streams the rows of a name the resources do not hold, not measured). `/I` is not
  read so: it stays a name the resources do not hold, as in Ghostscript (measured). As the
  `/ColorSpace` of a shading (at `sh` or in a shading pattern) or of an image XObject, and as
  the `/CS` of the page group, a form group or a luminosity soft mask group, `/RGB`, `/G` and
  `/CMYK` are read as DeviceRGB, DeviceGray and DeviceCMYK even where a resource holds the
  name, where the document is read as Ghostscript reads it: there the standard and Ghostscript
  agree, since the abbreviations never name resources (8.9.7, NOTE 3); the engine gives a
  drawn `pdf.gs_repair` and never stops (measured).
- A page group whose `/CS` differs from the output colour space: the engine composes the
  page in that space, with or without transparency (ISO 32000-2, 11.4.7); Ghostscript
  uses the page group's `/CS` only on a page with transparency.
- A reference to a number with no cross-reference entry at or above `/Size`, where a body
  of that number lies outside the cross-reference sections: the engine reads null (ISO
  32000-2, 7.3.10; Table 15) and counts such bodies in one `pdf.by_standard` warning at
  open; Ghostscript rebuilds the table at the reference and reads the body (measured). A free entry, or a number below `/Size` with no entry, reads
  null in both, whatever body of that number lies outside the sections (measured).
- Device colour in a transparency group with an ICCBased `/CS`: DeviceGray, DeviceRGB
  or DeviceCMYK with as many components as the group's space is read in that space
  (ISO 32000-2, 11.7.2); Ghostscript converts it from its default profile into the
  group's space.
- `/UseBlackPtComp` in a graphics state: the engine follows it (ISO 32000-2, 8.6.5.9);
  Ghostscript ignores it, so `/OFF` at RelativeColorimetric is drawn with black point
  compensation.
  A conversion by `-sColorConversionStrategy` follows it too, in the `/ExtGState` of a shading
  pattern as well; Ghostscript gives the same colours with `ON`, `OFF` and `Default`
  (measured, 10.08.0).
- Black point compensation at the Perceptual and Saturation intents: the engine takes the black
  points and the mapping of ISO 18619, which ISO 32000-2, 8.6.5.9, names, with a
  `pdf.by_standard` note where they give another colour; Ghostscript takes those of its colour
  library. K 100 % of an ICCBased PSO Uncoated at Perceptual to ISO Coated v2 is 178, 175, 178,
  210 of 255 in the engine and 195, 163, 166, 207 in Ghostscript (measured); without compensation
  both give 178, 174, 176, 208.
- The black of the Perceptual intent between a profile before version 4 and one of version 4 with
  tables (ICC.1:2022, 6.3.4.3): the older transforms put black at 0 of the connection space, those
  of version 4 at the black of the reference medium. Without black point compensation the engine
  scales the one to the other in both directions, for the encoding of the connection space is no
  compensation: with `-dBlackPtComp=0`, for the objects of one kind with `-dVectorBlackPt=0`,
  `-dTextBlackPt=0` or `-dImageBlackPt=0`, under `/UseBlackPtComp /OFF`, and in the library by
  default, where `bpc` of the options is off. A profile of version 4 without tables, and Lab, have
  no such black. Ghostscript does not scale from version 4 to an older profile (measured): K 100 %
  of PSO Uncoated with version 4.3 in its header goes to ISO Coated v2 as 178, 174, 176, 208
  there and as 180, 182, 187, 218 in the engine. The command line has compensation on by
  default, and this scaling does not act there.
- A spot ink with its own plate at the AbsoluteColorimetric intent: the engine paints that plate
  alone, by the tint, and leaves the alternate space aside (ISO 32000-2, 8.6.6.4). With an output
  profile and no `-sDefaultCMYKProfile`, Ghostscript also puts 19, 15, 34, 0 of 255 on the
  process plates of `tiffsep`, under the tint 0 too; with the two `-sDefaultCMYKProfile`
  measured it puts nothing.
- An entry that is null or refers to an object the file does not define counts as
  absent (ISO 32000-2, 7.3.7, 7.3.10), except a pattern's `/Resources`, which table 74
  requires: it is read as Ghostscript reads each shape, the page resources when absent
  and none when null or undefined. A page `/Resources`, `/MediaBox`, `/CropBox` or
  `/Rotate` is then inherited from the nearest ancestor with a value (7.7.3.4), and the
  page reports `pdf.by_standard` where the result differs. Ghostscript does not inherit
  past such an entry: no resources, no crop, rotation 0, and for `/MediaBox` its current
  page size, the size of the page it drew before in the run, with an error (measured: 100 × 60 after a 100 × 60 page, where the engine inherits the
  root's 80 × 80). So a page that stands in the page tree under two nodes, with its own
  `/Rotate null` and the nodes' `/Rotate 90` and `/Rotate 180`, is rotated by 90 twice by
  the engine and by 0 by Ghostscript (measured). A form XObject (an annotation appearance and a soft mask group
  included) or a Type 3 font whose `/Resources` is such an entry takes the page
  resources (7.8.3, 9.6.4) with `pdf.by_standard`, where Ghostscript takes none and
  skips the operator. In optional content, `/BaseState` of the default configuration is
  `ON`, so the groups of `/OFF` are hidden (table 99), an OCMD `/P` is `AnyOn` (table 97),
  and the configuration's `/Intent` is `View`, so a group without the `View` intent does
  not affect visibility (8.11.2.3). Ghostscript draws the groups of `/OFF` and the OCMD,
  and hides such a group when it is in `/OFF`. An OCMD whose `/OCGs` is such an entry, is
  empty, or names only null or undefined objects is visible, since `/P` then has no effect
  (table 97), with `pdf.by_standard` where the result differs; Ghostscript reads it by
  `/BaseState` and hides it under `/BaseState /OFF` (measured). A key of an ExtGState that is such an entry is
  absent, with `pdf.by_standard` where the result differs: Ghostscript stops reading the
  ExtGState there, so the keys after it in its order are not applied (under `/HT` only
  where the reference names a number with no cross-reference entry, under `/SMask` only
  where the number at its end has none), and paints nothing with a shading pattern whose
  `/ExtGState`, or such a key in it, is one (measured).
- An optional content membership dictionary with a visibility expression `/VE` is drawn by
  it, in preference to `/OCGs` and `/P` (ISO 32000-2, 8.11.2.2), with `pdf.by_standard`
  where the result differs; Ghostscript reads only `/OCGs` and `/P` and gives no message on
  `/VE` (measured). An operand that is null, refers to an undefined
  object, or is a group without the `View` intent where that intent rule applies (8.11.2.3)
  is left out; an expression with nothing left is visible. A `/VE` that is not a visibility
  expression is passed over, so that `/OCGs` and `/P` decide, as Ghostscript draws it, with
  `pdf.oc`. An expression of more than 64 levels or 1,000,000 elements refuses the page
  with `pdf.limit`.
- An `/OC` of an annotation, of its appearance stream or of a form or image XObject that is
  null or refers to an undefined object is no `/OC` (7.3.10): the content is drawn, with
  `pdf.missing_object` for the undefined one. Under `-dPDFSTOPONERROR` Ghostscript stops on
  an undefined `/OC` of a form XObject (`tiff32nc` and `pdfwrite`), of an appearance stream
  (`tiff32nc`) and of an annotation (`pdfwrite`), where the engine goes on (measured).
- An object numbered above `/Size` of a trailer or of a cross-reference stream is missing
  (ISO 32000-2, Table 15, Table 17), with and without `-dPDFSTOPONERROR`: a reference to it
  is read as one to an undefined object, with `pdf.size`, and never stops the reading, also
  with `-dPDFSTOPONERROR` (a resource name missing under a page's inherited `/Resources`
  that refers to it still stops under the switch; with the switch `pdfwrite` writes a page
  tree whose `/Kids` items are such objects without them: measured, 1 page where Ghostscript writes 2); an array item, a resource name or a colour-space member
  (an `/Indexed` base or lookup, an ICCBased profile, a Separation or DeviceN alternate: the
  space is skipped at `cs` and `CS`, an image in it is not drawn) that refers to it reports
  `pdf.by_standard`. Ghostscript
  reads and draws such an object (measured). After such a skipped `cs` or `CS`, an
  `sc` or `scn` with too few operands for the colour kept is skipped with `pdf.by_standard`
  and never stops, as Ghostscript sets the colour in the member's space (measured); for an ICCBased member, whose `/N` the engine does not read, also
  where the operands are too few for its profile, where Ghostscript stops under the switch
  (measured). So is a compressed object of an object stream numbered above `/Size`, whatever
  its own number, the stream listed by the cross-reference stream, unlisted or not in the file
  (Table 15: the stream is ignored, so its objects cannot be read; `pdf.size`); the section is
  read, not rebuilt, and a free entry whose next free number is above `/Size` is read silently
  (Table 18). Ghostscript draws such a page, silently or with "xref table was repaired" and
  then exit 1 under the switch; the engine draws one page fewer and exits 0, with and without
  the switch, and `pdfwrite` drops the `/Kids` item (measured: 1 page where Ghostscript draws
  and writes 2).
- An entry that refers to an object whose value is itself a reference, a chain the
  standard permits outside an object stream: the value is the object at the chain's end
  (ISO 32000-2, 7.3.10). The engine reads it so under a page's `/MediaBox`, `/CropBox`,
  `/Rotate`, `/UserUnit`, its own `/BleedBox`, `/TrimBox`, `/ArtBox` and the items of the
  five boxes. Ghostscript reads the page's own such entry as absent and does not inherit
  past it, but follows the chain in an ancestor's entry; the page reports
  `pdf.by_standard` where its own entry is a chain. So a page whose `/MediaBox 20 0 R`
  leads through object 20 to `[0 0 50 100]` is 50 × 100 in the engine, and in Ghostscript
  the current page size with an error (measured: 100 × 60 after a
  100 × 60 page). `pdfwrite` writes a page whose own `/CropBox` is such a chain as the
  engine draws it, clipped to the box at the chain's end, where Ghostscript reads no
  `/CropBox` (measured). An item of the `/CropBox` a page
  takes, or of its own `/BleedBox`, `/TrimBox` or `/ArtBox`, that is such a chain the
  engine reads at the chain's end, with `pdf.by_standard`; Ghostscript reads no such box
  for the page's own, and none on the first page of a run that takes an ancestor's
  `/CropBox` with such an item, later pages at the crop (measured: with `-dUseCropBox` page 2 at 20 × 25 in the engine,
  at 50 × 30 in Ghostscript; the engine does not follow the run there and notes every
  page that takes it). The engine follows such a chain in the page tree, under `/Contents`,
  `/Resources`, `/Annots` and in the resource entries a content stream names too, where
  Ghostscript follows it at some keys and not at others: it draws neither a `/Kids` item
  that is a chain nor the pages after it in that `/Kids`, at the root and at an
  intermediate node, reads no page from a root `/Kids` that is a chain and no page of a
  node from that node's `/Kids` that is a chain, and draws no stream of `/Contents` from an
  item that is a chain on; the engine reads them by the standard, with `pdf.by_standard`
  (measured: page 2 of 50 × 100 drawn by the engine, not by Ghostscript). In a page content
  stream Ghostscript does not follow such a chain under the ExtGState values `/LW`, `/LC`,
  `/LJ`, `/ML`, `/D`, `/RI`, `/OP`, `/op`, `/OPM`, `/Font`, `/BG`, `/BG2`, `/UCR`, `/UCR2`,
  `/TR`, `/TR2`, `/FL`, `/SM`, `/SA` (it stops reading the ExtGState there: that key and those
  after it in its order are not applied), reports an error under `/HT`, `/AIS`, `/TK` (under
  `/HT` and `/TK` it does not apply the key), and does not draw a form whose `/Matrix` or
  `/BBox` is such a chain; the same in every content stream, a form, a pattern, a Type 3
  glyph, an annotation appearance and a soft mask group included. Nor does it draw an
  annotation whose appearance's own `/Matrix` or `/BBox`, an image whose `/Width`, `/Height`,
  `/BitsPerComponent` or `/ColorSpace`, a shading at `sh` whose `/ShadingType`, `/ColorSpace`,
  `/Coords`, `/Function` or `/Extend` is such a chain; it paints nothing with a tiling pattern
  whose `/Matrix`, `/BBox`, `/XStep`, `/YStep` or `/PaintType`, or a shading pattern whose
  `/Shading` is one; it draws as with no soft mask where a soft mask group's `/BBox` is one,
  reads no `/Decode`, colour-key `/Mask` or `/SMask` of an image that is one, and reads the
  content as visible where an XObject's `/OC`, an OCMD's `/OCGs`, a `/Properties` entry of
  `BDC /OC`, the catalog `/OCProperties`, its `/D`, `/OFF` or an `/OFF` item is one. The
  engine reads them all by the standard, with one `pdf.by_standard` per page at the first
  operator that applies the value (for optional content, the note of the reading of the
  layers) (measured, all 26 keys: the stroke at width 8 in the engine, 1 in Ghostscript).
  Whether a page has transparency Ghostscript finds past two references at one place on the
  path to a value, not past three, nor past two at two places (the ExtGState entry and its
  `/ca`): there it paints the page opaque, and the engine composes it, with `pdf.by_standard`
  where every transparency value of the page stands behind three or more at one place; a name
  in a `/BM` array behind two it does not read (measured). It does not read an ExtGState
  `/OP`, `/op`, `/SA`, `/AIS` or `/TK` whose reference leads to a boolean outside an object
  stream; the engine does, with the same code (measured). An item of `/Contents` that refers
  to a chain that loops: Ghostscript draws no stream from it on, the engine skips it and draws
  the streams after it, with `pdf.beyond_gs` (measured). With `-dPDFSTOPONERROR` the engine
  reads a `/Kids` item and a box item that are chains the same, where Ghostscript exits 1 on
  them, in the raster and in `pdfwrite` (measured for Ghostscript and for the engine).
- Transparency that only an annotation brings composes the page (ISO 32000-2, 12.5.5,
  11.6), with `pdf.by_standard`: an opacity, a soft mask or a blend mode in an appearance
  state (`/AP /N` as a dictionary of states), and the appearance's own group where it is
  isolated or knockout. Ghostscript does not compose a page for these (measured): on the
  CMYK and separation devices it paints the opacity and the soft mask opaque and the
  appearance's group directly. The same values in the resources of a stream `/AP /N` compose
  the page in both.
- Where the only transparency of a page stands after a resource entry that refers to a missing
  object, Ghostscript paints the page opaque (measured: `tiff32nc`, `tiffsep`, `png16m`):
  an entry of `/ExtGState`, `/XObject`, `/Pattern` or `/Font`, in the resources of the page,
  a form, a tiling pattern cell or a Type 3 font. The engine reads that entry as null (ISO
  32000-2, 7.3.10, 7.3.7), applies the entries after it and composes the page, with
  `pdf.by_standard`, where the content paints an alpha below 1, a blend mode, a soft mask, an
  image with `/SMask` or a group with `/I true` or `/K true`. Content that is not painted
  composes nothing. A plain group alone does not compose the page: the picture is the same.
  On a page whose own group has `/K true` it may not be, and the engine paints that page
  opaque too. `pdfwrite` keeps such an `/ExtGState` entry, so Ghostscript draws the engine's
  output as it draws the input.
- An annotation whose own `/OC` is off is not drawn, in a print and with `-dPrinted=false`
  (ISO 32000-2, 8.11.3.3); Ghostscript reads no `/OC` of an annotation (measured).
- The `/P` of an optional content membership dictionary decides from the state in which its
  groups are drawn, with the `/AS` of `/D` applied (ISO 32000-2, 8.11.2.2, 8.11.4.4), in a
  print by `/PrintState` and with `-dPrinted=false` by `/ViewState`; without `/AS`, `/Usage`
  has no effect. So content under `/P /AllOff` shows exactly when `/AS` hides its group.
  Ghostscript takes the state in `/Usage` for an `/OCGs` that is one dictionary, with and
  without `/AS` and whatever name `/P` is, paints it in every state when `/P` is null, and
  leaves `/AS` out for an `/OCGs` that is an array (measured). A null `/P` is `AnyOn` in the
  engine (Table 97). A valid `/VE` wins over `/OCGs` (8.11.2.2), which Ghostscript does not
  read (measured). Where the result differs, the engine gives `pdf.by_standard`.
- Under `/BaseState /OFF` a group in both `/ON` and `/OFF` of the default configuration is on
  (ISO 32000-2, 8.11.4.5 b: only the array opposite to the base state adjusts it), with
  `pdf.by_standard`; Ghostscript hides it (measured).
- An `/AS` item of the default optional content configuration that refers to an object
  number with no cross-reference entry is null (ISO 32000-2, 7.3.10): where array items
  are read as Ghostscript reads them, the engine skips it and applies the later entries,
  with `pdf.by_standard`; Ghostscript applies no later entry (measured).
  With `-dPDFSTOPONERROR` Ghostscript also applies no later entry after a reference to a
  free entry; the engine reads the array the same with and without the key. A boolean
  before another item of an `/AS` entry's `/OCGs` refuses the document in every reading,
  where Ghostscript crashes (measured).
- With `-dPDFSTOPONERROR` before an input, a null item of `/Kids`, or one that refers to an
  object the file does not define, gives exit 1 and no page: the engine refuses the input
  when it opens it, where Ghostscript writes the pages before the item, then exits 1
  (measured). So do the other odd `/Kids` items, a `/Type` that is not the item's own, a page
  or node that is a stream, a catalog without `/Type`, a trailer `/Info` that is neither a
  dictionary nor a reference to one, and a `/Count` that does not fit or is no number: the
  engine refuses each at the open. It refuses a whole `/Count` that does not fit also where
  Ghostscript exits 0 with pages lost (an inner `/Count` too small, the root's the sum of the
  inner ones), and it reads an `/Info` behind a chain of references, where Ghostscript exits 1
  (measured). A cycle as the last item of a node below the root is skipped in both.
  Such an item of a page's `/MediaBox` also gives exit 1
  and no page: the engine refuses the page, where Ghostscript writes the pages before it,
  then exits 1 (measured). A null or undefined item of
  `/Contents` or `/Annots` gives exit 1 in both, with no page where it stands on the first
  page.
- Inside `BX`…`EX` a name that is two or more operators written together is skipped with its
  operands and never stops, as ISO 32000-2 7.8.2 has an unrecognised operator there ignored
  without error; Ghostscript runs `fQ` and `EXQ` there as their operators and stops on `reS`
  under `-dPDFSTOPONERROR` (measured). The note is
  `pdf.by_standard`.
- With `-dPDFSTOPONERROR` before an input (every device but `pdfwrite`), the content kinds
  Ghostscript stops on refuse the page: exit 1 and no page, where Ghostscript writes the
  pages before it, then exits 1 (measured; the list is in
  [Diagnostic codes](codes.md), "The kinds of `pdf.gs_repair`"): a colour operator fault, an
  operand fault of `Tj`, `TJ`, `'` or `"` (measured; where the page content ends at a `TJ`
  item that is neither a string nor a number, both show the items before it first, measured),
  `re` with too few operands, `m`, `l`, `c`, `v` or `y` with too few operands or an operand
  that is not a number, `d` with too few operands or a dash item that is not a number, a
  content word that starts like a number and is no number read as gs stops on it, an integer
  beyond 64 bits, an unsigned integer token beyond the 64-bit float range read from what
  follows its first 256·k characters, a reference beyond 4294967299, a token of the rest of a
  hexadecimal string read past its `>` and a hexadecimal string left open at the end of a
  `/Contents` part (measured), an inline image dictionary in a text object whose items do not
  pair or that holds such a string (exit 1 there, not a cut), a form that calls itself, a form
  with an undrawn filter (any unknown filter name but `/BrotliDecode`), a page content stream
  or form read up to a deflate data error or a PNG row tag of 5 or more, `]`, `>>`, `)`, `>`
  outside an operand and a text object, the two `/BBox` XObject kinds, an XObject of unknown
  `/Subtype` without `/BBox`, drawn as an image with `/Width` and `/Height` or skipped without
  them, an unknown `/BM`, an ExtGState `/TR` or `/TR2` with a name that ISO 32000-2, Table 57
  does not allow, `sh` of a Lab space whose `/Range` is not 4 numbers (measured) or of an
  unknown colour space family (measured), a fill, a stroke or a text show that fills or
  strokes in a Separation or DeviceN colour painted through a tint transform that leaves fewer
  results than outputs at that colour (measured): on `png16m`, `pnggray`, `tiff24nc`,
  `txtwrite` and `pdfwrite` for every colourant, on `tiff32nc` for the spot colourants it
  lacks and, inside a soft mask group, where every colour is converted into the group's colour
  space (ISO 32000-2 11.7.2; gray and CMYK groups measured), for every colourant on every
  device but `nullpage` (measured); outside a soft mask group not on the plate devices
  (`tiffsep`, `tiffsep1`, `psdcmyk`, `psdcmyk16`) nor on `nullpage`, an `/Indexed` space
  without a table at `cs` or `CS`, and a name the resources do not hold, by the shape of the
  entry and the stream kind. Inside a soft mask group set on the page or in its forms both
  paint the objects under that soft mask as with no soft mask, exit 0 on every device
  (measured). Inside a text object of the page or of a form, and in a Type 3 glyph procedure
  shown there, Ghostscript ends the page content at such a kind and stops only when it then
  runs an annotation's appearance stream: not on an annotation it does not draw in the reading
  mode, one without `/AP` of any subtype (measured, 25 kinds) or one whose `/AS` names no
  state (measured); without one both draw the page cut, exit 0, on the raster devices,
  `nullpage` and `txtwrite` (measured); `pdfwrite` writes it whole, where Ghostscript writes
  it cut. So a page with a `BDC` whose property list is neither a name nor a dictionary, which
  only `pdfwrite` stops on under the switch: without it Ghostscript `pdfwrite` writes the page
  without the content after that `BDC`, the engine writes it whole (measured). An annotation
  whose `/OC` is off is not drawn (ISO 32000-2 §8.11.3.3), so it does not stop the engine,
  exit 0, where Ghostscript, which reads no annotation `/OC`, stops, exit 1 (measured). Inside
  a text object of a print annotation's appearance or of a form it calls, and in a Type 3
  glyph shown there, both end that appearance at such a kind and draw no later annotation of
  the page, exit 0 on every device (measured); `pdfwrite` writes the page whole, as for the
  page cut. `nullpage` and `txtwrite` stop where Ghostscript does, `nullpage` not in a pattern
  cell (measured). So do the page `/Group`, `/Contents`, `/Annots`, an annotation's `/Rect`
  and `/AP`, the trailer `/Info` and an inherited `/Rotate`, null or undefined where
  Ghostscript stops on them (ISO 32000-2, 7.3.10 reads them as null). So do the page's own
  `/Resources`, `/Annots` and an `/Annots` item that refer to a reference chain: Ghostscript
  follows the chain there, reports an error and stops on it (measured); a chain in an
  ancestor's `/Resources` is followed silently and does not stop (measured). Without the
  switch both draw these pages. An annotation's null or undefined `/Rect`, and a shown
  widget's `/Parent` that refers to an undefined or null object, stop where the device reaches
  the annotation in `/Annots` order, whatever its flags, reading mode and `/OC`, so not after
  an annotation appearance cut, as in Ghostscript (measured).
- With `-dPDFSTOPONERROR` before an input, `pdfwrite` checks the pages it writes as the
  raster devices read them under the switch and refuses the run where Ghostscript
  `pdfwrite` stops: exit 1 and no file, where Ghostscript writes its file all the same (the
  pages before the error, or one Letter page), then exits 1 (measured; the rule is in
  [Diagnostic codes](codes.md), "The kinds of `pdf.gs_repair`"). An annotation Ghostscript
  `pdfwrite` keeps stops it only on its own entries, on an `/F` that refers to an undefined
  object and on a name its appearance misses where the appearance's `/Resources` holds the
  category entry null; a flattened one (`-dPreserveAnnots=false`) stops it as on the raster
  devices; with `-dShowAnnots=false` none does. After a cut in a flattened annotation's
  appearance no later annotation of the page stops it; after a cut in a kept one's appearance
  a later null or undefined `/Rect` still does, a kept one's `/F` and a widget `/Parent` that
  refer to an undefined object do not (measured).
- A page `pdfwrite` writes whose `/MediaBox` or `/CropBox`, its own, inherited or by
  reference, is an array of other than four items (ISO 32000-2, 7.9.5: a rectangle is an
  array of four numbers) refuses the run: exit 1 and no file, the input and the page named,
  also with `-dPreserveAnnots=false`, `-dShowAnnots=false` and `-dPDFSTOPONERROR`, where
  Ghostscript writes its file all the same (the pages before it, or one Letter page), then
  exits 1. A page outside the selection is not read: both write the selected pages, exit 0
  (measured). The raster devices refuse such a page too: exit 1 and no page, where
  Ghostscript draws the pages before it, then exits 1 (measured, `tiff32nc`).
- `pdfwrite` writes, as Ghostscript `pdfwrite` does, a page object that stands in the page
  tree more than once with values differing on its paths (ISO 32000-2, Table 31 gives a page
  one parent): one page object per occurrence, with the values Ghostscript reads along the
  selected pages. That reading was measured on trees of two and three pages.
  Ghostscript, in the raster and in `pdfwrite` alike, gives an occurrence the earlier
  occurrence's value while fewer than about 200 objects were read since it (190 filler pages
  that share one content stream, 75 with their own) and its own path's value after that, as
  measured on the 20,000-page tree; the engine keeps the run value
  at every distance: the switch follows how Ghostscript reads objects, not a reading of the
  standard, which gives a page one parent. With `-o out%d.pdf` each file's page takes the
  run of the whole selection, in both (measured). By the standard the page's
  own null `/Rotate` passes to the value of its path (7.3.7): on `s119-rp_rotnull` the
  engine writes rotation 90 on both pages, Ghostscript rotation 0 (measured). A member of an object stream that is a single reference (7.5.7 forbids it),
  referred to only from page boxes, `/Rotate` or `/UserUnit`, directly or, from a box, a
  node's `/Rotate` or an item of a node's box, through a reference chain, is written as the
  integer Ghostscript reads (measured); one at the end of a chain
  from a page's own `/Rotate`, `/UserUnit` or box item keeps the refusal, where Ghostscript
  writes the page with the key read as absent. A page the engine cannot read counts as a
  node here: its own chains are written as a node's, with the note, though the page itself
  is left out. With `-dPreserveAnnots=false` or `-dShowAnnots=false`: a `/Annots` that
  is null or undefined is no annotations (7.3.7, 7.3.10); a null `/Annots` item stays; with
  `-dShowAnnots=false` an annotation with no `/Subtype` (Table 166) leaves as every other; a
  flattened appearance without `/Resources` takes the page resources (7.8.3), an annotation
  with no `/Rect` has nothing to flatten, and one on a `/Rect` of zero width or height is
  flattened as both programs draw it.
- A `/Resources` entry that is null or refers to an object the file does not define, where
  the engine still finds the name by the standard: a page under an ancestor that holds the
  resources (ISO 32000-2, 7.3.7, 7.3.10, 7.7.3.4), and a form XObject or an annotation
  appearance that takes the page resources (7.3.10, 7.8.3). Ghostscript reads no resources
  there and, with `-dPDFSTOPONERROR`, stops at the lookup (exit 1, no page); the engine draws
  the name it finds, with `pdf.by_standard`, also under the switch, and `pdfwrite` writes
  such a page where Ghostscript `pdfwrite` exits 1 (measured). On one of the measured files
  Ghostscript ends by signal 11 under the switch; the engine exits 0.
- The border of a print `Link` without `/AP` whose `/BS`, `/BS /S`, `/Border` or `/C` is
  null or refers to an object the file does not define: the key is absent (ISO 32000-2,
  7.3.9, 7.3.10), so a null `/BS` reads `/Border`, a null `/BS /S` is the solid style
  (Table 168), `/BS` and `/Border` both absent or null give the solid frame of width 1
  (12.5.4), and a null `/C` gives the colour without `/C`. The
  engine draws that border, flattens it with `-dPreserveAnnots=false` and stamps it with
  the page placed as a form, with one `pdf.by_standard` note naming the first null key
  read, also under `-dPDFSTOPONERROR` (exit 0). Ghostscript draws no border, reports an
  error, stops under the switch (exit 1), and its `pdfwrite -dPreserveAnnots=false` writes
  nothing (measured; for `/BS /S`). A null key the border does not read (`/Border` beside a `/BS` dictionary,
  `/C` with a width of 0) gives no note.
- A print `Link` with `/AP` whose `/BS` is absent or null, whose `/C` is absent or of 1, 3 or
  4 numbers, and whose `/Border` is absent, null or an array of 3 or more items with a width
  above 0 that Ghostscript reads as a border: appearance streams are "an alternative to the
  simple border" (ISO 32000-2, 12.5.5), so the engine draws the appearance alone, with one
  `pdf.by_standard` note per page, as it draws such a `Link` with a `/BS` dictionary.
  Ghostscript strokes a border first (with `/Border` absent too; measured), then the
  appearance; for a null `/Border`, which the engine reads as absent (7.3.9, with a note at
  the annotation), Ghostscript draws nothing, reports an error and stops under
  `-dPDFSTOPONERROR` (measured cases). So for a null `/C` with such a `/Border` or none: the
  engine reads it as absent and draws the appearance alone, with one `pdf.by_standard` note at
  the annotation, also under `-dPDFSTOPONERROR` (exit 0); Ghostscript draws nothing, reports
  an error and stops under the switch, on `png16m` and on flattening `pdfwrite` (measured).
  After a cut of the page content, Ghostscript runs no appearance stream of a `Link` with a
  null `/Border`, a null `/C`, a `/Border` that is a number or a dash with a negative item, so
  it does not stop on it; the engine does not stop there either and draws its appearance
  (measured).
- A print `Link` without `/AP` whose `/BS /S` is `/U` (ISO 32000-2, Table 168) draws one line of
  the width `/W` along the bottom of its `/Rect`, from side to side, and one whose `/Border`
  holds corner radii both above 0 (Table 166) draws the frame with rounded corners, each radius
  at most half the side; each with one `pdf.by_standard` note naming the table. Ghostscript
  draws the solid frame in both cases (measured). With
  one radius 0 the engine draws the solid frame too, with no note. With `/S /B` or
  `/S /I` the engine draws the solid frame too, with a `pdf.gs_reading` note, as Table 168 names
  no shades. Before, such a `Link` was left out (`render.unmodelled`). Flattening writes these
  borders as the render draws them; the page placed as a form still refuses these shapes.
- A print `Link` with `/AP` whose `/Border` is an array with a name or a string item, a boolean
  or a stream, whose `/BS` is a number or a name, or whose `/C` is a string or an array of
  mixed items is drawn as its appearance alone (ISO 32000-2, 12.5.5), with one
  `pdf.by_standard` note per page; it was left out (`render.unmodelled`). For a `/Border`
  array with a name or a string item Ghostscript draws the appearance with a border over it
  (936 pixels differ in the measured case); for the other shapes it draws nothing of the
  annotation and reports an error (measured).
- The `/RD` of a `Square` or `Circle` without `/AP` is read as left, top, right, bottom
  (ISO 32000-2 Table 180). Ghostscript reads it as left, bottom, right, top, so where top
  and bottom differ its shape lies elsewhere (measured); the engine draws it by the standard with one `pdf.by_standard` note. The
  `/RD` of a `FreeText` without `/AP` is read so too (Table 177), for its background, its
  border and its text field (measured).
- A one-line text `Widget` without `/AP` with `/Q 2` is right-justified (ISO 32000-2 Table
  228) at x₁ − 2 minus the advance of its text (a comb field has places of its own, below), the
  inset of 2 mirroring Ghostscript's left one at `/Q 0`, with one `pdf.by_standard` note;
  Ghostscript places it at x₀ + x₁ minus the advance, outside the field where x₀ is above 0 (measured).
- A text string of an annotation without `/AP` that begins with FE FF or EF BB BF is decoded from
  UTF-16BE or UTF-8, without the mark and without language escape sequences (ISO 32000-2
  7.9.2.2): `/Contents` of a `FreeText` and a `Popup`, `/T` of a `Popup`, `/V` of a `Widget`. Each
  character is shown by the first code the font has for it: by `/ToUnicode`, the glyph names of a
  simple font, a predefined Unicode CMap, or WinAnsiEncoding in a stand-in face of the engine.
  Ghostscript shows the bytes or pairs of bytes as codes, and the engine gives a
  `pdf.by_standard` note (measured). A string without a mark
  is PDFDocEncoding (7.9.2.2). In a stand-in face Ghostscript shows its bytes in
  WinAnsiEncoding, and the engine gives a note where the two differ (measured). In a simple or
  Type 0 font found by the `/DA` name, Ghostscript shows each byte as a code of the font
  (measured); the engine keeps a byte as a code where the font maps that code to the same
  character or to one that looks the same (a no-break or another space for the space, a soft
  hyphen, U+2010 or U+2011 for the hyphen), or says nothing of it (a code the encoding gives no known glyph name, a font
  program's own encoding, as of Symbol and ZapfDingbats without a known `/Encoding`, a CMap
  that is not Unicode, a Type 3 font without a `/ToUnicode` entry for it), and shows any other
  byte by its character, as above, with one `pdf.by_standard` note. So in a WinAnsiEncoding
  font the byte 90 is the right single quotation mark and 92 the trade mark sign, and under
  `Identity-H`, where one byte is no code, the text is read as characters even where its bytes were meant as codes. A byte
  PDFDocEncoding does not define (7F, 9F, AD) stays a code, with a `pdf.content` note where
  the font gives that code a character; where it is no whole code of the font, it is left out
  and the annotation is reported with `render.unmodelled`. To tell the character of a code,
  and to find the code of a character, a simple font that is neither embedded nor symbolic and
  names no known encoding is read by WinAnsiEncoding where it is a `/TrueType` font without
  `/Encoding` or its `/Encoding` is a name the standard does not have, else by
  StandardEncoding; Symbol and ZapfDingbats are symbolic whatever their `/Flags` say. A
  character the font has no code for is shown in another face of the
  engine, at its place in the line, with one `pdf.by_standard` note: in the Liberation face the
  engine takes for a font of the `/DA` font's name and flags that is not embedded (Helvetica's
  where that gives no Liberation face), else in Symbol or ZapfDingbats, else in PDFE CJK Sans. A
  white space the font has neither a code nor a space for is the space of that Liberation face,
  with no note. Flattening refuses such a text (`annots.own_view`). A character no face of the
  engine has is left out, and the annotation is reported with `render.unmodelled`; so are a
  character and a white space without a code in a text with vertical writing and in a `Stamp`
  caption.
- A text field without `/AP` with the Comb flag (ISO 32000-2 Table 231) has one character in
  each of its `/MaxLen` cells (its own or from its `/Parent` chain), with a `pdf.by_standard`
  note; Ghostscript draws one line, as without the flag (measured). The standard asks for
  equally spaced positions and says no more; the engine reads it so: a cell is the width of
  `/Rect` divided by `/MaxLen`, with no margin, and each character stands in the middle of its
  cell, `Tc` and `Tw` of `/DA` not acting. With `/Q 0` the text starts in the first cell, with
  1 it leaves (`/MaxLen` − characters) / 2 empty cells before it, rounded down, and with 2 all
  of them. Height and size are those of a one-line field; a space takes a cell, a character no
  font has leaves its cell empty, and no lines are drawn between the cells. With the Multiline
  or FileSelect flag, without a `/MaxLen` above zero, or with a value of more characters than
  `/MaxLen`, the text is drawn as without the flag, with a `pdf.content` note.
- `/MK /R` of a `Widget` without `/AP` (ISO 32000-2 Table 192: a multiple of 90,
  counterclockwise) turns the text of a field, with a `pdf.by_standard` note; Ghostscript
  draws it upright (measured). The text is laid out in the turned box that fills `/Rect`, as
  wide as `/Rect` is high at 90 and 270, and an automatic size follows that box; a negative
  value or one of 360 or more counts by its remainder. The `/BG` fill and `/BC` border do not
  change. Any other value, such as 45, the real 90.0 or a name, gives upright text with a
  `pdf.content` note; a null `/R` is an absent key.
- A `Link` with `/AP` and an empty `/C` (ISO 32000-2 Table 166: the border is transparent) is
  drawn and flattened as its appearance alone, whatever `/BS` and `/Border` say, with a
  `pdf.by_standard` note; Ghostscript draws nothing of it (measured). Without `/AP` nothing is
  drawn, with no note.
- An annotation with the flag `Invisible` whose `/Subtype` is a name that ISO 32000-2 Table
  171 does not list is neither printed nor shown (Table 167), with a `pdf.by_standard` note;
  Ghostscript prints and shows it (measured). Flattening, `pdfwrite`'s too, takes one it
  would write into the page out of the file, where Ghostscript stamps it (measured); inks,
  `ifpdf-transform`, the PDF/X checks and the lists of fonts do not count it. For the types
  of the table, `Projection` and `RichMedia` among them, the flag does nothing, as in
  Ghostscript.
- On an annotation without `/AP` of every kind but `Popup`, and on the border of a `Link`, `/CA`
  is the opacity of the strokes and `/ca` that of fills and text, `/ca` absent being `/CA` (ISO
  32000-2 Table 166). Ghostscript reads one value, `/CA`, else `/ca`, and only for the fill and
  border of a `Square` or `Polygon` with `/IC`, the fill of a `Circle`, all of a `FreeText` and
  the filled endings of a `Line`; it draws the rest opaque, `Highlight`, `Ink`, `PolyLine`,
  `Stamp`, `Link` and shapes without `/IC` among them. The engine gives a `pdf.by_standard` note
  where the pictures differ (measured).
- A `/CA` or `/ca` of an annotation without `/AP` that is no number from 0 to 1 is read as absent,
  each key by itself, and the annotation is drawn, as Ghostscript draws it (measured). A number
  out of range gives a `pdf.content` note. A value that is no number gives `pdf.gs_repair` and
  refuses under `-dPDFSTOPONERROR` (Ghostscript exits 1 on a name); on a `Highlight`,
  `Underline`, `StrikeOut`, `Squiggly`, `Text` or `Widget` it gives `pdf.content` and no stop.
- `w`, `d` and `J` in the `/DA` of a `FreeText` with a callout do not style the callout line:
  `/DA` formats the text, `/BS` the lines (ISO 32000-2 Table 177). Ghostscript draws the callout
  with them; the engine gives a `pdf.by_standard` note (measured).
- A key of an annotation without `/AP` that is null or refers to a missing object is an absent key
  (ISO 32000-2 7.3.7, 7.3.10). Ghostscript ends the annotation at it, keeping what it drew before,
  and exits 1 under `-dPDFSTOPONERROR`; the engine draws the annotation as without the key, exits
  0, and gives a `pdf.by_standard` note where the pictures differ (measured). So too for a `/Border` beside a `/BS` dictionary, which the standard ignores
  (Table 166); one whose reference chain loops is ignored there with a `pdf.gs_repair` note
  (measured). A `Widget` whose own `/FT` or `/T` is a direct null, with nothing on a `/Parent`
  chain, is not drawn, where Ghostscript draws it (measured).
- A `3D` annotation without the Print flag is not printed (ISO 32000-2 Table 167) and not written
  into the page by flattening, with one `pdf.by_standard` note per page in both; Ghostscript
  draws and writes it (measured).
- A null or undefined `/CA` or `/ca` of an annotation without `/AP` is an absent key (ISO
  32000-2 7.3.7, 7.3.10). On a drawing with a fill under the opacity (a `Square`, `Circle` or
  `Polygon` with an `/IC` colour, a `FreeText`, a `Line` with filled endings), Ghostscript
  draws nothing for `/ca` null alone (a `Line` without its endings) where the engine draws it
  opaque, and draws it opaque for `/CA` null beside `/ca` 0.5 where the engine draws it at
  0.5, each with a `pdf.by_standard` note. Under `-dPDFSTOPONERROR` Ghostscript exits 1 on a
  null or undefined `/CA` or `/ca`, except on a `Highlight`, and the engine exits 0 (measured).
- A `/CA`, `/ca` or `/BM` of an annotation whose reference chain loops is drawn as Ghostscript
  draws it, with a `pdf.gs_repair` note ([the kinds](codes.md#the-kinds-of-pdfgs_repair)), and
  refuses under `-dPDFSTOPONERROR`, where Ghostscript exits 1. Ghostscript exits 1 and the
  engine 0 where the engine does not read the key: for `/CA` and `/ca` with `/AP` in a PDF 1.x
  file, and for a `/BM` array with a looping item, which the engine reads as `/Normal` with a `pdf.content` note (measured).
  Flattening writes what rendering draws, with the same notes and the same exit codes
  (measured).
- An appearance stream without `/BBox`, or with a null one, is drawn without scaling and clipped to
  [0 0 1 1], as in Ghostscript, and flattening writes one copy of the stream with that `/BBox`, the
  original untouched (measured). Flattening refuses one that has no `/Resources` either.
- The `/DA` font of a `FreeText` without `/AP`, and of a `Widget` without `/AP` with its own
  `/DR`, is looked up first in the `/DR` of the interactive form dictionary (ISO 32000-2
  12.7.4.3; Table 177 names it for `/DA`). Ghostscript looks first in the annotation's own
  dictionaries and the page resources, so where both name the font differently it draws
  another font (measured: Courier in
  `/AcroForm /DR`, Helvetica where Ghostscript looks; the engine draws Courier, with no font
  note).
- A `FreeText` without `/AP` with `/CL` and `/IT` absent, `/FreeText` or `/FreeTextTypeWriter`
  is drawn without the callout line and its ending (ISO 32000-2 Table 177: `/CL` is meaningful only
  with `/IT /FreeTextCallout`); Ghostscript draws the callout whatever `/IT` says (measured).
- A reference whose generation differs from that of the object in use, as an item of
  `/Annots`, `/AS`, `/OutputIntents`, `/Contents` or `/Kids`: the object is not defined,
  so the item is null (ISO 32000-2, 7.3.10) and is read as a null item, with
  `pdf.by_standard`; Ghostscript reads the object by its number (measured). In `/Contents` and `/Kids` the
  items after it are read, so the page lacks a stream Ghostscript draws, or the document
  a page, and the pages after it have lower numbers than in Ghostscript
  (measured).
- A stream whose first filter is `/Crypt` naming the crypt filter `/Identity`, or none, in a
  file without `/Encrypt`: the data pass unchanged (ISO 32000-2, 7.4.10, Table 26), with
  `pdf.by_standard`; Ghostscript reads no data from such a stream, so it draws a page
  content stream as an empty page, draws no such image and finds no object in such an
  object stream (measured). A `/Crypt` that is not first or names another crypt filter gives no data, as
  in Ghostscript (measured).
- A `/Prev` that points to no cross-reference section, after at least one whole section:
  the sections read before it are kept, and an object a later kept section frees reads as
  null (ISO 32000-2, 7.5.6), with `pdf.by_standard`; Ghostscript rebuilds the table and
  reads the earlier body of that object (measured: the engine
  draws the page 100 × 50, Ghostscript 50 × 100 by the freed `/Rotate 90`).
- A stream with `/F` reads its data from the external file it names, decoded by
  `/FFilter` and `/FDecodeParms` (ISO 32000-2, 7.3.8.2), with `pdf.by_standard`; a
  relative path resolves against the folder of the input (7.11.2.2), only local files
  inside that folder are read, and with `-dSAFER` none (see "Differs by decision"), and a file
  that gives no data skips the stream with `pdf.external_file`. Ghostscript reads none by default,
  also in the input's own folder (measured), and never resolves a relative
  specification against the input's folder (measured: "Failed to
  open file" with the file beside the input, where the engine draws the square it holds);
  it draws a page content stream it does not read as an empty page and no such form or
  image (measured). Standard input and memory input have no folder: no
  relative specification is read there, an absolute one only under the gs file-access
  keys (see "Differs by decision"). Saving and `pdfwrite` copy such a stream as it is,
  never its file's data. In every stream, an image, an image mask, a `/Mask` and an
  `/SMask` too, `/F` is a file specification and never the short name of `/Filter`, which
  only an inline image has (8.9.7): one that is a name, a number, an array or a dictionary
  without a file name gives no data, and the image, the image under such a mask, the form
  or the content part is skipped, as in Ghostscript (measured). `/F null` and a reference to
  no object are no `/F` (7.3.9, 7.3.10): the engine reads the stream from the input, where
  Ghostscript takes it as external and draws nothing of it (64 to 1136 pixels in the measured
  cases).
- The opacity channel of a JPEG 2000 image with `/SMaskInData` 1 or 2 is drawn (ISO 32000-2, 7.4.9,
  Table 87), as an `/SMask` of the same samples: it overrides `/Mask` and the soft mask of the
  graphics state (11.6.4.3), and with 2 the colour samples are read as premultiplied by it (over
  `Indexed`, the colour table is, 11.6.5.2). Under `-dNOTRANSPARENCY` the image is drawn opaque, the
  samples not divided, as in Ghostscript. Some kinds the standard does not allow are drawn as
  Ghostscript draws them (measured), with `pdf.gs_repair`: without an opacity channel the image is
  opaque; of two opacity channels of the whole image the last one counts; the opacity of one colour
  is that of the image; a value of `/SMaskInData` other than 0, 1 and 2 is read as 1; beside an
  `/SMask` stream, a non-zero key is left and the `/SMask` is drawn (an `/SMask` that is no stream
  leaves the opacity channel in force, a name with `pdf.content`); where the opacity type in `cdef`
  and the key disagree, the key counts. Any other arrangement of opacity channels leaves the image
  out (`unmodelled`). Two kinds differ from Ghostscript by the standard, with `pdf.by_standard`: an
  opacity channel before the colour channels is read by `cdef`, and sYCC (EnumCS 18) with an opacity
  channel is converted as without one, where Ghostscript draws Y, Cb and Cr as R, G and B (measured
  without `/SMaskInData` and with 1 and 2).
- `/BitsPerComponent` of a JPEG 2000 image or `/SMask` is ignored, the data give the depth (ISO
  32000-2, Table 87). Where it is not 1, 2, 4, 8 or 16, as 12 of a 12-bit image, Ghostscript
  leaves out the image, or the image with such a mask (measured with 3 and 12); the engine
  draws it, with `pdf.by_standard`.
- A tile that the header of a JPEG 2000 image declares and the data do not hold is black in a
  gray image, as in Ghostscript; the engine warns with `pdf.image`, Ghostscript gives no
  message (measured).
- A JPEG 2000 image without `/ColorSpace` takes the first `colr` box the engine can draw (ISO
  32000-2, 7.4.9). In a JPX file (`jpx ` or `jpxb` as the brand or in the compatibility list of
  `ftyp`) the boxes are tried by their precedence (PREC) and then their approximation (APPROX); in a
  plain JP2 file both fields are reserved and the file order holds. Ghostscript takes the first box
  (measured). The engine passes over a box of EnumCS 19 (CIEJab, which 7.4.9 excludes) or of another
  EnumCS it does not draw, of a method other than 1, 2 and 3 (method 4 is a vendor space), of bytes
  that are no ICC profile, or with an ICC profile of a data space other than gray, RGB, CMYK or Lab
  (ISO 32000-2, 8.6.5.5, Table 65). Without any box it can draw, or without any `colr` box in a JP2
  file or a bare codestream, the engine reads the image as DeviceGray, DeviceRGB or DeviceCMYK by
  its 1, 3 or 4 colour channels (7.4.9), with the `/DefaultGray`, `/DefaultRGB` or `/DefaultCMYK` of
  the resources applied (8.6.5.6). A box passed over, a box read out of file order and a reading by
  the channel count are reported as `pdf.by_standard`. Ghostscript draws nothing for an unknown
  EnumCS, also before a box it supports, for EnumCS 19 and method 4, and for a file without a `colr`
  box or a bare codestream (measured); it applies a profile of another data space. With another
  channel count the image is left out, with an omitted-object record of the reason `image_data` and
  `pdf.gs_repair`. EnumCS 20 and 24, and a CIELab box the engine does not draw (below), leave the
  image out only where no other box can be drawn.
- A JPEG 2000 image without `/ColorSpace` whose `colr` box is of EnumCS 18 (sYCC, allowed
  by 7.4.9) is drawn: Y, Cb and Cr are converted into sRGB by IEC 61966-2-1 Amd. 1, Annex F,
  then the image goes the way of EnumCS 16. Ghostscript converts it too; on the measured
  2 × 1 image its values were within 1 level of the engine's (measured). Before, such an image
  was left out (`unmodelled`). An image with signed components is still not drawn. Subsampled
  components are drawn, each sample repeated over its cell, as Ghostscript does, before the
  sYCC conversion. The page's `/DefaultRGB` does not replace its space, as 8.6.5.6 replaces a
  device space and sYCC is not one; the page reports `pdf.by_standard`. Ghostscript replaces
  it (measured: 576 samples on `tiffsep`, 144 pixels on `png16m`).
- A JPEG 2000 image without `/ColorSpace` whose `colr` box is of EnumCS 14 (CIELab,
  illuminant D50) takes L\*, a\* and b\* in the ranges the box gives, or in the default ones
  of ITU-T T.801 (ISO 32000-2, 7.4.9). Ghostscript reads L\* 0 to 100 and a\*, b\* -128 to
  127 whatever the box says (measured); where the ranges differ from these, the
  page reports `pdf.by_standard`. A box with another illuminant is left out (`unmodelled`),
  as are EnumCS 20 and 24, where the file has no other `colr` box the engine can draw.
- A soft mask `/G` group whose `/BBox` comes out turned or skewed on the page clips to the
  transformed rectangle (ISO 32000-2, 10.7.4, 11.6.5.1). Ghostscript cuts by the upright
  rectangle around it and so paints more. The page reports `pdf.by_standard`.
- A soft mask of the graphics state stays after the `Q` of a deeper level where an object has
  used it (ISO 32000-2, 8.4.2, 11.6.4.3). Ghostscript loses it there and paints what follows
  without the mask. The page reports `pdf.by_standard`.
- A stroke after an `/SMask` dictionary without `/G`, with no soft mask active, takes the
  stroke alpha `CA` (ISO 32000-2, Table 57). Ghostscript strokes with `ca` until
  `/SMask /None` or `Q`. The page reports `pdf.by_standard`.
- In a knockout group, an isolated group painted at an alpha other than 1 knocks out also
  where it is painted with opacity 0: the initial backdrop shows there (ISO 32000-2,
  11.4.6). Ghostscript leaves what was there. The page reports `pdf.by_standard`. A group
  painted with `/AIS true` is left as in Ghostscript, without a message; ISO 32000-2,
  11.4.6 asks for a partial knockout there.
- An object under overprint in a knockout group keeps the inks of the group's initial
  backdrop that it does not paint (ISO 32000-2, 11.7.4.3, 11.4.6). `B`, `B*`, `b`, `b*` and
  text in modes 2 and 6 with `op` and `OP` true and `CA` equal to `ca` are one object there,
  so the fill stays under the stroke (11.7.4.4 and its NOTE 1). In a group with `/K true` and
  in the text group of `/TK true` Ghostscript keeps neither (measured: a cyan fill and a
  magenta stroke, both 0.7, over cyan 0.4 and magenta 0.2 give under the inner half of the
  stroke C, M, Y, K 179, 179, 0, 0 of 255 in the engine and 0, 179, 0, 0 in Ghostscript). In
  a Type 3 glyph with `d0` at `/TK false` and under `/BM /CompatibleOverprint` Ghostscript
  keeps the fill (measured).
- A soft mask whose group `/CS` is a Separation space over a `CalGray` without
  `/WhitePoint`: the object under the mask is not drawn, as for every Separation `/CS` there
  (ISO 32000-2, 11.6.6). Ghostscript drops the mask and paints the object in full.
- A JPEG 2000 image without `/ColorSpace` is drawn in its own space (7.4.9): `colr` method 2 with
  the profile of the file, EnumCS 16 as sRGB also under a default RGB profile that is not the
  recipe's, EnumCS 17 as gray of the sRGB curve at any bit depth and under any output profile, as
  the same samples in `/ICCBased` with the built-in gray profile, in the group of a luminosity soft
  mask too, with a `pdf.by_standard` note where Ghostscript departs. A `/Decode` of such an image
  has no effect; the engine applies the `/Decode` of a JPEG 2000 image that has `/ColorSpace` (ISO
  32000-2, 7.4.9). Ghostscript draws the 12-bit and the 4-bit EnumCS 17 images as a blank page; an
  8-bit one on `png16m` differs from the engine in 144 pixels, by up to 19 levels (measured).
- A JBIG2 image with a pattern dictionary and a halftone region, a refinement region or a
  table segment is drawn; it was left out (`unmodelled`). A halftone region equals the
  generic-region image of the same bitmap, as Ghostscript draws it (measured). A refinement
  region or a table segment is drawn by the standard (ISO/IEC 14492 and ISO 32000-2, 7.4.7)
  with a `pdf.by_standard` note (the next item names those without it); Ghostscript 10.08
  leaves out the measured synthetic images that hold them, with "recoverable image error"
  (`refinement`, `table`), and what it does with such data from real encoders is not measured.
  A region larger than the page is drawn clipped to the page, silently, as Ghostscript draws
  it (measured). The memory and work of these segments are counted before decoding, and a hit
  of the `codec_memory` limit gives `render.limit` ([Limits](limits.md)).
- A JBIG2 image with symbol dictionaries and text regions, the usual form of a scanned text
  page, is drawn; it was left out (`unmodelled`). On 84 pages of scans of the PDFBox tests and on
  the streams of the PDFium tests that Ghostscript draws as their reference bitmap, the engine
  draws the same pixels (measured). It draws by the standard, with a `pdf.by_standard` note,
  what Ghostscript 10.08 leaves out or draws otherwise: symbols with retained coding contexts
  (ISO/IEC 14492, 7.4.2.2), Huffman coding with refinement (6.5.8.2, 6.4.11), a symbol
  dictionary or a text region that refers to more than 4 segments (7.2.4) and a generic region
  with the extended template (6.2.5.3). A table segment that a symbol dictionary or a text
  region uses, and a refinement region that refines a text region or, referring to no segment,
  covers the page, are drawn as Ghostscript draws them, without the note.
- Broken JBIG2 data is drawn as Ghostscript draws it in the measured cases: a second page
  information segment ends the page, a segment of an unknown kind is skipped, a page of unknown
  height without stripes takes its height from `/Height`, one whose end of stripe rows do not grow
  from the largest of them, and a text region without its dictionary is left out. A page with a
  broken symbol dictionary keeps what needs no symbols; Ghostscript leaves out that text too,
  sometimes the whole image with it, and draws parts of the text of a dictionary that
  exports more symbols than it has. A colour image (a colour palette segment, a region with the
  colour extension) is not drawn, as in Ghostscript: ISO 32000-2, 7.4.7, excludes it. Images with a
  side over 65,535 pixels or with regions of more than 4 page areas are still left out
  (`unmodelled`).
- CCITT Group 3 data (`/K` of 0 or above) under `/EncodedByteAlign true` without
  `/EndOfLine`, with an EOL pattern before each row that ends on a byte boundary: the engine
  accepts the patterns and draws all rows (ISO 32000-2, 7.4.6, Table 11), with a
  `pdf.by_standard` note where Ghostscript's order gives other rows. Ghostscript skips to a
  byte boundary after each row before it looks for the EOL, and so cuts such a pattern: it
  draws 2 of 8 rows (measured: 54 pixels), and in images of 1792 columns or more it can draw
  wrong rows without a message (measured: 602 pixels). Patterns that start on a byte boundary
  are drawn as Ghostscript draws them.
- CCITT Group 3 data with `/K` above 0 and without `/EndOfLine true`, where some rows or all have
  no EOL before them: the filter accepts EOL patterns and does not require them (ISO 32000-2,
  7.4.6, Table 11), so the engine draws these rows, with and without `/EncodedByteAlign`, with a
  `pdf.by_standard` note. Ghostscript draws none of them, or the first row and part of the
  second, with a warning (measured: 59 pixels). One limit, without `/EncodedByteAlign`, for
  data that begin with an EOL: where more than half of the rows have one, a row without it
  cannot be told from damaged data, and the image ends at the first such row, with
  `pdf.gs_repair`, as in Ghostscript. At `/K` 0 Ghostscript reads rows without an EOL too, and
  the engine draws the same rows without a note.
- A printed `Watermark` with a valid `/FixedPrint` (ISO 32000-2, 12.5.6.22, Tables 193
  and 194): rendering places it relative to the target media: by default the
  output page upright as printed (the page box after `/UserUnit` and `/Rotate`), on a canvas
  (`-g`, `-dFIXEDMEDIA`, `-dPDFFitPage`) the canvas, and where the run is given no target
  media (page space, the text listing, the geometry walk) the page's `MediaBox`, in pt from
  its lower-left
  corner, its sides taken times `/UserUnit` (Table 193). Its `/Rect`, moved to the origin
  and transformed by `/Matrix`, gives the smallest upright rectangle; the appearance is
  scaled onto that rectangle, not turned, and moved by `/H` times the media width and `/V`
  times its height, with one `pdf.by_standard` note. A `/Matrix` that leaves the rectangle
  without area draws nothing, with the note. Ghostscript ignores `/FixedPrint` and draws
  the annotation at its `/Rect` (measured). The text listing includes the text of
  the appearance and the geometry walk its objects, placed the same way. Flattening writes it
  placed on the page's `MediaBox`: Table 193 has the drawing relative to it where the target
  media is unknown, and a flattened file knows no media. So on a page with `/Rotate` or
  `/UserUnit`, or on another canvas, the flattened page differs from the page a raster device
  draws, which knows its media (measured). The page placed as a form still refuses the
  annotation. In rendering and `info`, a fixed print dictionary that violates Table 194 (not a
  dictionary, no `/Type /FixedPrint`, a `/Matrix` that is not six numbers, an `/H` or `/V`
  that is not a number) is ignored, as Ghostscript ignores it, with a `pdf.content` note, in
  flattening too; the page as a form still refuses it.
- An annotation with the NoRotate flag on a page whose `/Rotate` is not 0 (ISO 32000-2,
  12.5.3, Table 167) keeps its orientation: the appearance is turned back about the
  upper-left corner of its `/Rect`, with one `pdf.by_standard` note per page.
  Ghostscript draws it as if the flag were not set (measured). The same turn applies to what
  the engine draws of an annotation without `/AP` (the icon of a `Text`, the border of a
  `Link`); Ghostscript does not turn it either (measured). An annotation placed by
  `/FixedPrint` keeps its own placement. The text listing and the geometry walk include it,
  and flattening writes it turned; the page placed as a form still refuses it. Before, the
  page was refused as not ready.
- A form XObject whose `/Group` has an `/S` other than `/Transparency` (ISO 32000-2,
  Table 94) is drawn as a form without `/Group`: no group, and the graphics state of the
  page goes in unchanged. One `pdf.by_standard` note names the form, once per form and page,
  and none is written for such a `/Group` on an annotation appearance. Ghostscript composites
  such a form as a group, so where its objects overlap under `/ca` below 1 the output differs
  (measured: up to 64 of 255 levels).
- A Type 3 glyph with `d1` (ISO 32000-2, 9.6.4, 8.6.8) is the union of its shapes, painted once
  with the colour and transparency of the show:
  - A path stroke and text inside it join that shape, also where the show fills with a shading
    pattern; the text takes neither its fill nor its stroke colour, so a text stroke there takes
    the show's fill colour. Ghostscript draws the same (measured). A text stroke (`1 Tr`, `5
    Tr`) adds its outline to the shape, with no note; with a thin line (`0.2 w`) Ghostscript
    differs from its own `d0` draw of the glyph by a few pixels (measured: 12 on `tiffsep`, 6
    on `png16m`), and the engine draws that stroke as the `d0` glyph does.
  - On the page a stroke in such a glyph, of a path or of text, takes the nonstroking colour,
    alpha and overprint of the show at every size and under `-dNOCACHE`, also where the
    stroking colour is a pattern (Table 111). Ghostscript strokes in the stroking colour a
    glyph too large for its glyph cache, and under `-dNOCACHE` (measured); where the two
    colours differ there, the engine gives a `pdf.by_standard` note, once per page. Where the
    show fills with a tiling pattern, the stroke keeps the stroking colour in a glyph too
    large for the cache and under `-dNOCACHE`.
  - `-dNoOutputFonts` writes a path stroke of such a glyph in the nonstroking colour of the show
    (Table 111: the glyph gives a shape only; 9.3.6). Ghostscript's output strokes in the
    stroking colour, unlike its own draw of the source at text sizes (measured: 142 to 320
    pixels at 40 pt, 72 ppi). The page and the output of the engine agree where
    the show has solid colours. With a pattern as the fill or the stroking colour of the show
    `-dNoOutputFonts` refuses the glyph (`transform.text_not_ready`). A stroke that
    reaches beyond the `d1` box can also be cut differently than in the source (Table 111 calls
    the result there implementation-dependent).
  - `sh` is ignored (8.6.8), with a `pdf.content` note and an omitted-object record of the
    reason `place`. Ghostscript draws nothing of the glyph either and warns (measured).
  - `/SMask`, `/ca`, `/CA`, `/BM`, `/AIS` and `/TK` set by `gs` inside it are ignored, with no
    note (9.6.4); Ghostscript draws the glyph without the mask as well (measured). A form
    whose `/Group` is a transparency group is drawn there as a form without `/Group`, with one
    `pdf.by_standard` note per form and page; Ghostscript draws nothing of such a glyph
    (on the measured page up to 1800 pixels on `tiffsep` and 900 on `png16m`, 255 levels at
    most). A glyph with `d0` keeps its soft mask, `/ca`, blend mode and groups.
- A fill and stroke by one operator (`B`, `B*`, `b`, `b*`, text `2 Tr`, `6 Tr`) under
  `/BM /CompatibleOverprint` (ISO 32000-2, 11.6.3 allows only the names of Tables 134 and 135):
  drawn as the fill, then the stroke (11.7.4.4), each as a lone `f` and `S` under that mode is
  drawn, with one `pdf.content` note and no omitted-object record (in a knockout group under
  overprint the two are one object, as above). Ghostscript draws such an
  object by the backdrop and the two agree over yellow and magenta (measured), but on a blank
  page Ghostscript draws the object and the engine nothing (measured: 288 samples on
  `tiffsep`, 144 pixels on `png16m`), and over cyan with `op`, `OP` and `OPM 1` Ghostscript
  draws the fill and not the stroke.
- A page no longer stops where the standard allows the object and the engine does not draw
  its kind yet: the object is left out, with a record of the reason `unmodelled` and a
  `render.unmodelled` warning that names the kind, and the rest of the page is drawn
  ([Objects a page leaves out](omitted.md)). A repair kind of `pdf.gs_repair` (see
  [the kinds](codes.md)) no longer stops the page either: the operator is skipped, as if the
  page did not hold it (a nested `BT` inside a text object is executed instead), and the
  note is drawn; only under
  `-dPDFSTOPONERROR` does it still stop the page. Where Ghostscript draws what the engine
  leaves out, the pictures differ:
  - A fractional `j` or one outside 0 to 4, a dash array with a negative item, `gs` of an
    ExtGState that is not a dictionary, `d0` outside a glyph procedure, `Tr` outside 0 to 7:
    the operator is skipped and the content goes on; the picture differs from Ghostscript's
    by 6 to 96 pixels in the measured cases. `Tf` of a font entry that is not a dictionary
    is a missing font, as in Ghostscript.
  - A type 4 mesh whose first vertex has a flag other than 0 (ISO 32000-2, 8.7.4.5.5: nothing
    to join it to; Ghostscript's picture changes from run to run, so there is no drawing to
    follow), some JPEG 2000 and CCITT images, and the text of a JBIG2 symbol dictionary that
    exports more symbols than it has: left out where Ghostscript draws them (from 60 to 6743
    pixels where measured). A type 6 or 7 mesh whose first patch has a flag other than 0 is
    left out as in Ghostscript, which draws nothing of it (measured). An inline image whose
    end the syntax finds, after a data fault, is skipped and the content after it is drawn
    (ISO 32000-2, 8.9.7, with a `pdf.by_standard` note); Ghostscript paints nothing more of
    the stream (900 pixels in the measured case).
  - DCT data that end inside the scan, of an image, an image mask, a `/Mask`, an `/SMask` or
    an inline image: drawn as in Ghostscript but for the block, or the row of blocks, where
    the data end. The data of a stream are its `/Length` bytes (ISO 32000-2, 7.3.8.2), and
    Ghostscript also decodes the bytes of the file after them: 27 to 127 pixels differ by the
    bytes before `endstream`, none where nothing stands there or another filter comes before
    `/DCTDecode` (measured). After the cut DCT data of an inline image Ghostscript takes the
    content after `EI` as image data (measured: 141 pixels).
  - A baseline JPEG with one scan for all components that a stray marker breaks into, or that
    is damaged between its last block and the end-of-image marker: drawn as decoded, as in
    Ghostscript, with a `pdf.gs_repair` note, also under `-dPDFSTOPONERROR` (measured). A
    progressive JPEG, or one with a scan per component, with such a fault is drawn by neither.
    Of an inline image with the fault inside its scan Ghostscript loses the content after
    `EI`, and stops there under `-dPDFSTOPONERROR`; the engine draws that content in both
    cases (measured: 36 pixels).
  - An unfiltered inline image whose data are not its W·H bytes before `EI`: drawn from the
    W·H bytes after `ID`, as in Ghostscript, with three differences (measured). Bytes between
    them and `EI` are data of the image (ISO 32000-2, 8.9.7) and are skipped; Ghostscript runs
    them as operators, so the picture differs where they paint (measured: 576 pixels) or where
    they leave a string or a `q` open and the rest of the content is lost (measured: 16
    pixels), and under `-dPDFSTOPONERROR` it stops where they do not parse, while the engine
    draws the page. Where `/L` or `/Length` holds and gives fewer bytes than W·H, the image
    has those bytes only and the rows after them stay unpainted; Ghostscript never reads the
    key and fills them with the content after `EI` (measured: 576 pixels). An image whose W·H
    bytes a boundary of the `/Contents` parts cuts is left out, where Ghostscript draws it
    with other bytes mixed in (measured: 384 pixels). `pdfwrite` does not write back an image
    with bytes before `EI`, with no `EI` or with a boundary of the `/Contents` parts inside
    it: downsampling that would change the image stops with `transform.image_kept`, and a
    colour conversion that would change it with `transform.not_ready`; with
    `-difPDFKeepUnconverted=true` it is left as written, with a warning. An image neither of
    them changes passes.
  - An inline image with a filter: its data end where the first filter of `/Filter` ends them, at
    its end-of-data code (ISO 32000-2, 8.9.7, 7.3.8.2), and the next `EI` ends the image, as in
    Ghostscript: an `EI` inside the data does not cut them, data beyond W·H samples are read to
    their end, `EI` may follow the code without white-space, and bytes between the code and `EI`
    are skipped (measured to be equal in all these shapes for `/RunLengthDecode`,
    `/LZWDecode`, `/ASCII85Decode`, `/ASCIIHexDecode`, `/FlateDecode`, `/DCTDecode`,
    `/CCITTFaxDecode` and the chains measured). Data without the code end where `/L` or
    `/Length` says, if an `EI` stands there, else at the first `EI`. Ghostscript never reads
    that key: it draws such an image under `/RunLengthDecode`, `/ASCII85Decode` or
    `/DCTDecode` and loses the content after it, and under `/LZWDecode` and `/ASCIIHexDecode`
    loses nothing. The engine leaves out such an image under `/RunLengthDecode`, `/LZWDecode`,
    `/ASCII85Decode` and `/ASCIIHexDecode` and draws the content after it, and an `EI` inside
    the data cuts them under `/RunLengthDecode`, `/LZWDecode`, `/ASCII85Decode` and
    `/DCTDecode` (measured: 1152 to 2320 pixels). `EI` glued to an operator without
    operands (`EIQ`) is one other token by the standard; it is read as `EI` and that operator,
    as in Ghostscript, with a `pdf.gs_repair` note, by every device and conversion: after the
    data of these filters, also with white-space or other bytes between, and after the W·H
    bytes of an unfiltered image (measured). After `/RunLengthDecode`, `/LZWDecode`,
    `/ASCII85Decode`, `/ASCIIHexDecode` or `/FlateDecode` data without their end-of-data code,
    such an `EI` is read only at the place `/L` or `/Length` says. Without the key the image
    runs on to a later `EI` or to the end of the stream, while Ghostscript reads `EI` and the
    operator there (measured: 384 to 1152 pixels). An `EI` glued to an operator that takes
    operands (`EIrg`, `EIw`) is not read, unlike in Ghostscript, which draws the page and
    stops there under `-dPDFSTOPONERROR`.
  - `sh`, and `Do` of an image or a form, inside path construction (ISO 32000-2, 8.2, Figure 9
    allows neither): drawn in place with a `pdf.content` note, the path and a pending `W` or `W*`
    kept, as in Ghostscript, which is silent (measured). A form or a Type 3 glyph that
    constructs a path of its own has it apart from that of the page, and both are painted
    (8.5.2.1); Ghostscript has one current path for both, so a painting operator inside takes
    the path of the page too: the same picture where that path is painted by `f` after `re`,
    elsewhere from 52 to 752 pixels, and a stop under `-dPDFSTOPONERROR` where `l` or `h`
    follows.
  - A null value in the dictionary of an image XObject, a `/Mask`, an `/SMask` or an inline image
    is an absent key (ISO 32000-2, 7.3.7, 7.3.10), so the other name of the key, where it stands,
    speaks. Ghostscript reads `/Decode`, `/ColorSpace`, `/Mask`, `/SMask` and `/DecodeParms` so,
    but draws no image with a null `/Filter`, `/ImageMask`, `/Intent`, `/Interpolate`,
    `/BitsPerComponent`, `/SMaskInData` or `/OC`, none whose `/Decode` or `/ColorSpace` refers to
    an object that is not in the file, and in an inline image takes the null over the other name
    (measured: from 528 to 1168 pixels).
  - An image XObject, a `/Mask` or an `/SMask` whose dictionary has a full key and its
    abbreviation with different values: the full key is taken, since the abbreviations "shall not
    be used in image XObjects" (ISO 32000-2, 8.9.7), with one `pdf.by_standard` note that names
    the keys. Ghostscript takes the abbreviation (measured: from 1600 to 3200 pixels).
  - Fonts the engine cannot draw: the show is left out with a record of the reason `unmodelled`
    where the engine does not draw the kind yet, `font` where the standard forbids the font input
    (or `font_missing` for a non-embedded font missing from the environment). Of the first kind is
    a Type0 font whose CMap, with its `/UseCMap` chain, takes more than 129 streams
    (`render.unmodelled`; the chains of 40 and 100 that Ghostscript draws are read, measured). Font input the standard forbids is left out the
    same way, with a `pdf.content` note
    that names the clause (and sets `clause` on the record for ISO 32000-2 9.7.4.3, 9.7.5.3,
    9.9 and Table 110) and no `render.unmodelled` warning: a font program outside the
    bounds of its format (9.9; among them a TrueType program with no `loca`, `hhea` or `hmtx`
    table, or with bitmaps only and no `glyf`, Table 124, and a bare `CFF2` stream outside
    an OpenType container, Table 125), a Type 3 font without `/FontBBox`
    or `/Encoding` (Table 110)
    and a vertical CID font whose `/W2` does not parse (9.7.4.3, Table 115). A glyph of
    unknown position whose cause is a CMap stream that cannot be read (9.7.5.3) or a broken
    font program (9.9) is left out with `pdf.content` too; a show left out for another
    unknown-position cause without such a refusal stays `unmodelled`. An annotation
    Ghostscript draws by its own means (a `Square` without `/AP`, a print `Link`, an open
    `Popup`) that the engine does not draw: left out with a record of the reason
    `unmodelled`.
  - `/BM` of an annotation is applied in every PDF version (ISO 32000-2, Table 166, 12.5.5):
    to an appearance stream, to what the engine draws of an annotation without `/AP` and to
    the border of a `Link`, each composited as one group. A name outside Tables 134 and 135
    is `/Normal` with a `pdf.content` note. `/CA` and `/ca` are not applied to an appearance
    stream. Ghostscript does not read `/BM` of an annotation (measured), and the engine gives
    a `pdf.by_standard` note. In a PDF 2.0 file the note that an annotation without `/AP` is
    drawn from its other entries is `pdf.gs_repair` (Table 166 requires `/AP` there), in an
    older file `pdf.gs_reading`. Flattening writes the annotation in its blend mode.
- Text filled or stroked with a tiling pattern at `/TK false` (ISO 32000-2, 9.3.8): each
  glyph is an object of its own, so where glyphs of one show overlap under transparency they
  build up. Ghostscript does so for a fill without a soft mask. A stroke, and any show under a
  soft mask, it paints once (measured on three overlapping glyphs at 72 ppi: 256 pixels for a
  stroke, 145 for a fill under a soft mask). The page can report `pdf.by_standard` for these
  two; a fill without a soft mask gives no note. Under `Options::gs_mode` the engine paints
  as Ghostscript does.
- A Type 3 glyph with `d0` shown at `/TK false` is one object (ISO 32000-2, 9.3.8): its paints
  compose as a knockout group (11.4.6), each paint with the `ca`, blend mode and soft mask of
  its own graphics state, and the group is composited once. Under a soft mask of the show this
  equals Ghostscript (measured; on `psdcmyk16` at 72 ppi the measured glyph strips equal
  Ghostscript's, within one 8-bit step before). Where the glyph sets its own `/SMask` inside a
  show under a soft mask, the paints after it take that mask only (11.6.5.1), with a
  `pdf.by_standard` note; Ghostscript applies both masks (measured: 204 where the engine gives
  153 of 255 on a cyan plate, up to 51 levels on `tiffsep`). The paints were left out from
  that mask on before. A `d1` glyph whose fills the glyph cache does not collect composes its
  fills in one knockout group under the show's soft mask the same way, and equals Ghostscript
  in the measured case; its overlapping fills were left out from the first overlap on, with a
  `render.unmodelled` warning. An image over a fill in a `d0` glyph at `/ca` below 1 is
  composited with the fill as one object too. A `d0` glyph group with no mask of the show is
  kept by the standard with a `pdf.by_standard` note; Ghostscript opens none, and the picture
  differs (28 pixels on `tiffsep` at 72 ppi, 324 at 300 ppi in the measured case; for an image
  over a fill, 192 samples, up to 64 levels).
- `-dNoOutputFonts` under transparency (ISO 32000-2, 9.3.8): glyphs of one text object that
  overlap at `/TK true` with only text operators between their shows, the paints of a Type 3
  glyph with several, and the fill and the stroke of a glyph with outline points become a form
  with a knockout transparency group, painted once in the state of the show. Ghostscript writes
  no group: where two paints overlap, its output is darker than its own draw of the source (measured:
  144 to 256 pixels, up to 64 of 255 levels at `/ca 0.5`). What one
  group cannot give is refused (`transform.text_not_ready`, `transform.text_context`). At
  `/TK false` a `d0` glyph of several paints that is transparent itself (its own `ca`, `BM` or
  soft mask, an image with one, a form with a transparency `/Group`) gets the group in an opaque
  show too; Ghostscript writes none there either. What counts is what prints: a transparent
  paint in a layer that is off for printing brings no group there, while a glyph shown only in
  content that is off keeps its group. Not refused: under overprint alone a `d0` glyph of
  several paints keeps a form with no group, as Ghostscript's output does, for a group would
  bring transparency into an output that may hold none. Where its paints overlap the output can
  differ from the source (144 pixels, up to 255 levels for two inks under `op` and `OP`); the
  warning `transform.text_knockout` names the font.
- Rendering, text under a text matrix or a CTM without an inverse: nothing is drawn, and in
  the render modes 4 to 7 the clip is empty, as in Ghostscript. ISO 32000-2, 8.3.4, NOTE 3
  leaves the result open. Ghostscript warns of a degenerate text matrix, the engine prints
  nothing. Text at size 0 or with `Tz 0` is another case: it clips nothing (table 103, see
  above), where Ghostscript leaves an empty clip.
- `-dNoOutputFonts`, text under a matrix without an inverse (such as `1 0 0 0 x y Tm`):
  nothing is written, filled or stroked. ISO 32000-2, 8.3.4, NOTE 3 leaves the result open;
  Ghostscript draws nothing.
- `-dNoOutputFonts`, text under a matrix that is nearly flat but has an inverse (such as
  `1 0 0 0.00001 x y Tm`), is written as paths. A path paints every pixel it touches, however
  small the part (ISO 32000-2, 10.7.4): in the measured cases at 72 ppi such text marks 32 to
  672 pixels where Ghostscript marks 0 to 22.
- A marked-content sequence that a tiling pattern cell, a soft mask group or a `d1` glyph
  opens and does not close ends with its stream (ISO 32000-2, 14.6.1), with one
  `pdf.by_standard` note. Ghostscript keeps it in effect until the caller's `EMC` (400
  pixels in the measured cases).
- A Separation or DeviceN space with a `/Default*` space as its alternate is drawn as written
  (8.6.5.6, 8.6.6.4), with a `pdf.by_standard` note; Ghostscript differs in the measured
  cases (up to 2500 pixels). A Separation or DeviceN `/DefaultGray`, `/DefaultRGB` or
  `/DefaultCMYK` space of the calling stream, met in a soft mask group without `/Resources`, is
  substituted as a default of the mask's own stream is (8.6.5.6, 11.6.5.1):
  the spot colour goes through its alternate into the group space (11.7.3), then
  the luminosity (11.5.3), and the output equals the same space given in the mask group
  explicitly, with a `pdf.by_standard` note. Ghostscript's luminosity there differs from that
  of the same space given explicitly (measured). Before, such a mask was left out with its
  objects (`unmodelled`, one record each).
- In the content of a luminosity soft mask, a colour in DeviceGray, DeviceRGB or DeviceCMYK that
  a `/Default*` space of the current resources replaces is a colour of that space (ISO 32000-2,
  8.6.5.6) and goes to the mask by its own ICC profile or CalGray or CalRGB dictionary (11.5.3).
  This holds for fills, strokes, text, images, shadings, the base of an Indexed space, the
  alternate of a Separation or DeviceN, the underlying space of a Pattern and groups nested in
  the mask. A colour set on the page that the mask inherits is one of the default space of the
  content that set it. A mask form without `/Resources` takes the default spaces of its caller,
  one with its own, also empty, only its own.
  Under a gray default space of gamma 2.2, `0.5 g` gives 56 of 255 in the mask, 127 without it.
  - Ghostscript gives the same, within two levels, for fills, shadings and nested groups under a
    default space of the page, where the mask form has no `/Resources`, and for CalGray and
    CalRGB also where the form has its own (measured); and for a colour inherited from the
    page (measured), but for a `/DefaultGray` with the profile that is its own default gray
    profile, which it then takes as none.
  - It differs, with a `pdf.by_standard` note: over empty `/Resources` of the mask form it takes
    the default space of the page (56 where the engine gives 127); an ICCBased default space in
    the resources of the mask form changes nothing in it (127 for 56); an image, the base of an
    Indexed space, the alternate of a Separation and the underlying space of a Pattern, set in the
    mask, take no default space (an image of `0.5`: 128 for 56).
  - The CMYK values depend on black point compensation, which Ghostscript always has there: with
    it, the default of the command line, `0 0 0 0.5 k` under a PSO Uncoated default space gives
    74, as in Ghostscript; without it, the default of the library, 85.
  - The group `/CS` of a mask and `/BC` are not replaced, nor is an ICCBased, CalGray or CalRGB
    space set in the mask explicitly read by its profile or dictionary: these go by the number of
    components. So partly transparent paint is blended in the gray of the mask, and a `/BC`
    between black and white can differ from a fill of the same number (Ghostscript's `/BC` too:
    127 where the fill gives 56).
- A number in the program of a type 4 function has the syntax of PDF (ISO 32000-2, 7.10.5.2,
  7.3.3): it is read whole, however long and with a leading `+` too, and an integer beyond 32
  bits is taken as a real, with a `pdf.by_standard` note. Ghostscript reads such a number up to
  its 16th character, refuses the function where the part before the point is longer or the
  number has a plus sign, and wraps the integer (measured: `000000000000000.5` is 0
  there, an object under `+0.5` is not drawn).
- An ICCBased `/CS` of a transparency group that the engine cannot use takes its `/Alternate`,
  else the Device space by `/N` (8.6.5.5, Table 65), with one `pdf.by_standard` note. So does a
  profile that has no transform from the connection space to its own colours, which a group
  colour space needs (8.6.5.5), and so does the `/CS` of a page group on a page without other
  transparency. Where the profile has that transform but not for the rendering intent asked,
  the relative colorimetric one is taken. CalCMYK is read as DeviceCMYK, also for the
  `/DefaultCMYK` of the page (8.6.5.1, 8.6.5.6). A broken
  CalGray or CalRGB `/CS` of a page group is read as no `/CS` (`pdf.gs_repair`); a form group
  with one is left out, with a record of the reason `colour`.
- Colour spaces and image keys by ISO 32000-2 where Ghostscript differs:
  - `/Interpolate` is a hint (8.9.5.3): with a stream `/Mask` or an Indexed non-default
    `/Decode` the image is drawn without interpolation, where Ghostscript interpolates. So
    are a 16-bit Indexed image and a stencil mask where transparency
    is composited, each with a `pdf.by_standard` note; before, both were left out
    (`unmodelled`). On the 1-bit devices (`tiffsep1`, `pngmono`) such a mask has no note:
    Ghostscript draws it there as with `-dNOINTERPOLATE` too. An Indexed image of up to 8 bits
    over a Lab base is interpolated between its entries, each taken into the `/Range` of the
    base (8.6.6.3). Where that range of a* or b*, given in order, is other than -128 to 127
    (the default, -100 to 100, included), the image has a `pdf.by_standard` note, and on the
    plates Ghostscript takes the entries into other numbers.
  - The standard names no order of the filter and the colour conversion. As in Ghostscript, on
    the RGB and gray devices and on `tiff32nc` and `tiff64nc`, and on every device directly in
    the content of a luminosity soft mask, an image of up to 8 bits a component that the filter
    enlarges to more rows than it has is converted first, and its colours are filtered in 8-bit
    levels of the device or of the isolated group. A reduced image, a Separation or DeviceN
    image and every other image on the plates is filtered first, in its own components, and converted
    after. A 16-bit image is always filtered first, where Ghostscript converts it first if it is
    enlarged to more rows.
  - An image placed on a slant is drawn without the filter of `/Interpolate`, as Ghostscript
    draws it (measured).
  - An 8-bit level is not always the nearest to the value: 1 %, 5 % and 50 % of an ink are 2, 12
    and 127 on the plates and 3, 13 and 127 on `tiff32nc`, as in Ghostscript (measured).
  - `/Matte` over a parent space other than DeviceGray, DeviceRGB, DeviceCMYK or ICCBased (Lab,
    CalGray, CalRGB, CalCMYK, Separation, DeviceN, Indexed) is de-matted by 11.6.5.2 before
    colour conversion, for an Indexed parent on the base colours after the lookup; Ghostscript
    differs there, by up to 179 levels at 72 ppi in the measured cases.
  - `/Matte` over an ICCBased parent space the engine builds no image group of (a profile with
    Lab data in the measured case; likewise a profile that is not Gray, RGB or CMYK or whose
    link does not build) is de-matted by 11.6.5.2 before colour conversion, the image taking
    its own ICCBased colour path; Ghostscript draws the measured image unlike the image
    before pre-blending (648 samples of the plates on `tiffsep`, largest difference 194; 144
    pixels on `png16m`, 204). Before, such an image was left out (`unmodelled`).
  - `/Matte` of an image painted in the content of a luminosity soft mask is de-matted by
    11.6.5.2 and drawn (the colour as any image colour of the mask content), without a note;
    before, the image was left out (`unmodelled`). On a 2 × 2 DeviceRGB image Ghostscript
    follows 11.6.5.2 too, drawing it equal to the image before pre-blending; on the larger
    measured image, for a cause not established, the engine's picture differs from
    Ghostscript's by one level in 12 samples on `tiffsep` at 72 ppi, and, at 150, 300 and
    600 ppi, in 57, 233 and 867 samples, 5, 25 and 17 of them beyond one level; on
    `psdcmyk16` at 72 ppi by 4 of 65535 in 4 samples.
  - A Separation `/All` puts its tint on every colourant, process plates included, whatever its
    alternate (8.6.6.4); over a CalRGB with a two-number `/Gamma` Ghostscript paints the spot
    plates only.
  - An Indexed type 4–7 mesh over an ICCBased Lab base converts each vertex index into the base
    space, in the profile's Lab range, and interpolates there (8.7.4.4, 8.6.6.3); Ghostscript
    draws it unlike the same colours given directly in the base space.
  - An image that is not an image mask in a cell of an uncoloured tiling pattern, and in the
    streams it invokes, is ignored (8.6.8), with a `pdf.content` note; Ghostscript draws it
    (measured). In a `d1` glyph (9.6.4) both ignore it (measured). `sh` in such a cell, and in
    the streams it invokes, is ignored too (8.6.8), with a `pdf.content` note and an
    omitted-object record of the reason `place`; Ghostscript fills the area of the shading
    with the colour of `scn`, without a message (measured).
- A tiling pattern of TilingType 1 or 3 whose step or cell is not a whole number of pixels: its
  tiles stand a constant, whole number of pixels apart and are painted whole (ISO 32000-2,
  8.7.3.1, Table 74: the spacing is constant, a multiple of a device pixel, for which the matrix
  and the steps may be adjusted; 10.7.4). The pixel of distortion the clause allows is counted
  along each device axis, inside one cell. With the sides of the lattice along the device axes
  this concerns a `/BBox` that differs from the step by more than half a pixel, since Ghostscript
  gives the others a whole step too. On a turned or skewed lattice it concerns every step: there
  Ghostscript lays the tiles by the exact step, rounded for each tile, and cuts a cell to a whole
  size, which can leave a column or a row between two touching cells unpainted. The adjusted
  step adds up over the page: a tile can stand several pixels away from its place in Ghostscript.
  At a step of 10 pixels the spacing of a turned lattice is off by at most 7 % and its angle by
  4 degrees; at 3 pixels the angle by up to 14 degrees, at 1 pixel by up to 45. In a viewer the
  angle and the density of a fine hatch change with the zoom. The page reports
  `pdf.by_standard`. TilingType 2, a turned lattice whose whole steps would span nothing, and
  every type under `Options::gs_mode` are laid as in Ghostscript. An image that fills the cell of
  a turned lattice laid so can leave single pixels unpainted between the tiles: it paints only
  the pixels whose centres lie inside it, and each tile stands on whole pixels.
- Text in render modes 2 and 6 with a tiling pattern as the fill: the fill covers the area of
  mode 0, not that of a plain colour in these modes, so along the outline it is missing under a
  stroke that overprints or is transparent. Ghostscript paints it there (measured).
- A tiling pattern painted at `/ca` or `/CA` other than 1 under a soft mask in the Normal blend
  mode, whose cell names `/ca`, `/CA` or `/SMask` in its resources without using it, or paints
  with a `/BM` of its own (ISO 32000-2, 11.6.7, 8.7.3.1): a cell starts with `ca` 1 and its tiles
  are one group painted with the `ca` of the painting, once. Ghostscript applies the `ca` a
  second time inside the cell (measured on a cyan cell at `/ca` 0.5 under a mask: 64 of 255
  where the engine gives 128). The page reports `pdf.by_standard` (a tiling pattern under
  transparency). A cell with no transparency, or one that sets its own `/ca`, equals
  Ghostscript. Other blend modes under a mask are not measured.
- An image or a stencil mask in a tiling pattern cell paints the pixels whose centres lie
  inside it (ISO 32000-2, 10.7.4), also under a soft mask, but inside a Type 3 glyph and where
  the filter of `/Interpolate true` draws it; the page reports `pdf.by_standard` where
  Ghostscript's placement gives other pixels (256 to 592 pixels in the three measured cases on
  `tiff32nc`). Ghostscript grows an image to whole pixels there, unless the resources of the
  cell name transparency, and averages the samples of one it reduces.
- `pdfwrite` with `-sColorConversionStrategy=CMYK`, `=Gray` or `=RGB`, also under `-dPDFA`: the
  `/Process` of a DeviceN space whose colour space is neither the Device space of the
  strategy nor an ICC profile equal to the output profile is removed (at `=Gray` and `=RGB`
  DeviceCMYK included), and an NChannel is written as a DeviceN. Both entries are optional there, and the values
  of `/Process` are the operands themselves, so another colour space cannot take its place
  (ISO 32000-2, 8.6.6.5, Tables 70 and 71). At `=CMYK`, an NChannel that names a component of a
  CMYK `/Process` with another profile keeps the number of that component, which the standard
  reads as a value of that profile, as an ink of the DeviceN: `pdf.gs_reading` tells it, and
  Ghostscript keeps the number too (measured). Ghostscript removes `/Process` too, but leaves an
  NChannel whose alternate already is the Device space of the strategy as it is, a
  `/Process` in another space included (measured); a PDF/A claim fails on such a `/Process`
  (ISO 19005-2, 6.2.4.3), so the engine removes it there as well. A component of a removed
  `/Process` with another name than `Cyan`, `Magenta`, `Yellow` or `Black` is then a spot
  colourant without a `/Colorants` entry: the output is a valid DeviceN, and the PDF/A-2
  claim is withheld (`pdfa2:6.2.4.4-1`).
- `pdfwrite` with a colour conversion: a `Separation` space set by one `cs` or `CS` and
  painted under several rendering intents that convert its tint function differently stops
  the run with `transform.context`; with `-difPDFKeepUnconverted=true` it is left as written,
  with a warning. Ghostscript converts it (measured at `-sColorConversionStrategy=RGB`, a
  `DeviceCMYK` alternate, 10.08.0). With one `cs` or `CS` for each intent the engine
  converts it too.
- `pdfwrite` with a colour conversion: a content stream that several pages or callers draw in
  different colour spaces stops the run with `transform.context` where the conversion would have
  to write one of its colour operators, whichever it is, differently for them. The spaces differ
  where a form sets colour values in the space of its callers, and where a named space or a
  `/Default*` is not the same in the resources of each page or caller. With
  `-difPDFKeepUnconverted=true` the stream is left as written, with a warning.
  With `-dOverrideICC` at `=CMYK` that includes a form called in an ICC-based CMYK space and in
  DeviceCMYK, both under overprint mode 1: its zeros cover in the first and leave what lies
  beneath in the second (ISO 32000-2, 8.6.7).
  Ghostscript gives each call and each page its own colour (measured at
  `-sColorConversionStrategy=CMYK` on forms and on pages that share a content stream, 10.08.0).
- `pdfwrite` with `-sColorConversionStrategy=CMYK`: an appearance or a form that the page does not
  show stays as written, with `transform.uncalled`, where, under a `/Default*` space, it sets a
  CalCMYK or Device space, or an `Indexed` or `Pattern` space over one (with `-dOverrideICC` an
  ICC-based CMYK space too): the engine converts nothing under `/Default*` there. Ghostscript does
  not stop either (measured on a CalCMYK and on an ICC-based CMYK space, 10.08.0).
- `-dFastWebView` writes a linearized file (ISO 32000-2, Annex F), as Ghostscript does, with
  cross-reference tables and without object streams. Measured with Ghostscript 10.08.0 on 14 files:
  - its hint stream has two tables, the engine writes the others of Table F.2 too when the document
    has what they describe (outline, named destinations, form fields, structure tree, thumbnails,
    embedded files and so on);
  - its shared object table gives every group a length of 65536 bytes, which is not the length of
    the objects (Table F.5, item 6; in one of the files they have 19 to 149 bytes);
  - with one file per page (`%d`) it ends by signal 11, and the file it leaves for page 2 does not
    open; the engine linearizes each file.

## Differs by decision

- The work of the functions on a page has a limit, `function_ops`
  ([Limits and protection](limits.md)); Ghostscript 10.08.0 has none. A type 1 shading calls
  its function once per pixel: on an A0 sheet at 600 ppi, painted once, a function of more
  than 985 units a pixel ends the page with `render.limit`, for example one PostScript
  function (type 4) of 60 operators with 30 `exp` among them. A smaller sheet or a lower
  resolution is drawn. A mesh of types 4 to 7 calls its function once per painted pixel of
  each triangle or patch, with the same limit. An image in a DeviceN or Separation space whose colours are converted
  to the output pays for its tint function at each sample that differs from the one before
  it, at every draw: with a sampled function (type 0) of 8 bits to CMYK a page at up to
  600 ppi holds about 1,636 million such samples of 4 inks, or 424 million of 6.
- A run interrupted by SIGINT or SIGTERM leaves no new file and the old ones as they were, as any
  failed run does. Ghostscript 10.08 leaves the file of the page in progress truncated
  (`tiffsep`: the plates it writes while it renders; `png16m`: the part written) and,
  with one file per page, the complete files of the earlier pages (measured). Both end by the signal and print nothing.
- Every device writes a new file beside the target and renames it over the target at the end of the
  run ([how](output.md#how-the-files-reach-their-names)), so a run that fails on page 2 leaves the
  old file of page 1 too. Ghostscript writes into the target page by page and keeps the pages
  before the error. A page file is therefore not seen before the run ends, the disk holds the old
  files and the new ones together until then, and the folder must allow a new file: a target that
  can be written but not replaced, such as a file bind-mounted into a container, is
  `output.write`.
- A file written with `-dFastWebView` has new object numbers, because the order of a linearized file
  asks for them. So has a file from which pages of the first input were left out, where more
  object numbers would be free than used ([PDF output](output.md#pdfwrite)). Every other write
  keeps the numbers of the first input. A document that cannot be linearized is written as an
  ordinary file, with the warning `pdf.linearization`.
- In the hint tables of such a file each item (one column for all pages or objects) ends at a byte
  boundary. ISO 32000-2, F.4.1, asks for fields "without regard to byte boundaries", and
  Ghostscript writes them so. The files of Acrobat Distiller 5.00 and Adobe Designer 6.5 that we
  measured pad each item, and qpdf 12.4.4 reads it so: from tables without padding it takes wrong
  lengths.
- External stream files (`/F`) are read only from inside the folder of the input: an absolute
  specification ("absolute path"), a `..` that would leave the folder and a symbolic link
  whose target lies outside it ("outside the folder of the input") give no data, with
  `pdf.external_file`, where ISO 32000-2, 7.11.2.2 reads them. Through the Rust API no
  external file is read until `Document::set_external_files` names the folder of the input.
  When `pdfwrite` joins several inputs, a name that a stream of a later input gives is read
  for no stream of the output, those of the first input included, if that input has another
  folder or other file-access keys than the first ("named by a stream of another document"):
  one input does not read a file next to another. The gs file-access keys act as in
  Ghostscript 10.08, by one rule for `/F` and for `file` of a pdfmark definition file
  (measured; `file` in the marks of `-c` follows the rule of a definition file), but for what
  is named here:
  - `-dSAFER`, with any value but `false` and anywhere on the line: no input reads its own
    folder, as in Ghostscript, whose default this is. An input itself is then refused too,
    where Ghostscript lets it read itself with no permit. A server gives this key:
    [Untrusted input](cli.md#untrusted-input).
  - `--permit-file-read` and `--permit-file-all`, for the inputs after them, add paths; without
    `-dSAFER` a PDF also reads below its own folder, a definition file and the marks of `-c`
    do not. A value is a
    list split at ":" (on Windows at ";"). `<d>/f` is the file, `<d>/` the files directly in the
    folder, not those of its subfolders; a star as the last character is every path that begins
    with the text before it, at any depth (`<d>/*`, `<d>/s*`); any other star is a run of
    characters without a solidus; `*` alone is every path. Other characters stand for
    themselves, and the letter case counts, as in Ghostscript (measured on macOS); on Windows it
    does not (Ghostscript there: not measured).
  - A symbolic link in a permitted folder that leads out of it is refused, where Ghostscript
    reads it; under `/srv/*/icc/` a link in `/srv/u1/icc` does not open the files below
    `/srv/u2/icc` that the permit does not name itself. A permit of the one file, or `*`, reads it.
  - A file asked for by another name of the permitted folder, through a link to it, is refused,
    as in Ghostscript; its real path is permitted too.
  - A relative permit is taken from the current folder, so `icc/` and `/job/icc/` name one
    folder there; Ghostscript compares the two texts as given, and a relative permit answers a
    relative name only.
  - `-dNOSAFER` and `-dDELAYSAFER` read any local path, only before the first input, and win over
    `-dSAFER`, with a `switch.ignored` warning. Ghostscript is measured with `-dDELAYSAFER`
    for `/F`; for a definition file it is not measured.

  On Windows an absolute specification in `/F` stays refused, and a path with a device name
  (`COM1`, `nul.txt`) is not a file.
- A form or an image that a resource dictionary names and nothing paints stays in the output of
  `pdfwrite` without a colour conversion (change only what was asked), where Ghostscript
  leaves it out (measured, 10.08.0). With `-sColorConversionStrategy`, `/screen` or
  `/ebook` the engine leaves it out too, with `transform.uncalled`, but keeps and converts
  one that something else refers to (a structure element, `/PieceInfo`) and the `/D`, `/R`
  and other `/N` appearances of annotations, which Ghostscript does not write for a widget and
  writes unconverted for a stamp with `/N` states (measured, 10.08.0). One of these that it cannot
  convert in full, or that draws what it cannot, stays as written with what it draws and is named
  by the same code; the page is converted. In a document with template pages the engine leaves
  nothing out, as a template can paint whatever its resources name.
- What a layer that is off hides is converted by `pdfwrite` as if the layer were on, the
  appearance of an annotation with its own `/OC` included; Ghostscript converts such an
  appearance too, but not where `/N` is a dictionary of states (measured on a stamp, 10.08.0).
  `-dBlackText` and `-dBlackVector` reach hidden content too, with or without a conversion.
  Hidden content can stop the run as visible content does: what cannot be converted stops it
  also in a layer that is off.
- What no page shows and a viewer or an edit can still paint stays in the output of `pdfwrite`
  and is converted: a tiling pattern that nothing paints, a Type 3 glyph that no text shows, a
  form or an appearance whose `/BBox` has no width or height, a button icon (`/MK`), the
  overlay of a redaction (`/RO`), the appearances of `/Names /AP` and the images of
  `/Alternates`. One that cannot be converted in full stays as written, and so do a shading
  pattern that nothing paints and the template pages of `/Names /Templates`; `transform.uncalled`
  names them. Not converted there, nor in the appearances above, are inline images, Type 3 text,
  Indexed and DeviceN spaces, an ICCBased space whose profile does not open, uncoloured
  patterns, anything under a `/Default*` space, a tiling pattern painted by a form that is drawn
  under a changed rendering intent, colour or overprint setting, and a shading or a tint function
  that the page uses under another rendering intent.
  The black paint keys leave all of these as they are, but for a called form of no area. They
  also leave an appearance as written where the conversion cannot convert it.
  Ghostscript leaves out the patterns and glyphs that nothing paints, and writes no icon,
  overlay, named appearance, template page or `/Alternates` image (measured, 10.08.0); a form
  whose `/BBox` has no height it does not write, and the appearance of a stamp with such a box
  it writes and converts (measured, 10.08.0).
- An image that the content draws and whose external file (`/F`) gives no data cannot be
  converted: where a colour conversion of `pdfwrite` would change it, the run stops with
  `transform.not_ready`, which names the objects, and Ghostscript writes the file without the
  image (measured, 10.08.0). The run stops in the same way at a form, a pattern, a Type 3 font
  or a printed appearance that a page paints, also in a layer that is off, and whose dictionary
  cannot be read, where the conversion cannot convert what it holds or what that paints in turn.
  With `-difPDFKeepUnconverted=true` the object is left as written, with a warning.
- `-dPrinted=false` together with `-dBlackText` or `-dBlackVector` on the raster devices is
  refused (`switch.unsupported`) where the print and the screen draw another page: the black
  step edits the annotations of a print. The two work together on a page with no annotation
  that only one of the two shows, in a document whose default layer configuration has no
  `/AS`.
- Without an annotation key (`-dPreserveAnnots`, `-dShowAnnots`, `-dPrinted`,
  `-dShowAcroForm`) `pdfwrite` copies every annotation as it is (change only what was
  asked), where Ghostscript `pdfwrite` writes the types outside its kept set into the page
  content, one without `/AP` by its own drawing (measured). So with
  `-dPDFSTOPONERROR` the engine does not refuse such an annotation for its missing
  appearance, exit 0, as Ghostscript (measured); with an
  annotation key, which flattens it, it refuses the one it cannot draw.
- Limits of Ghostscript's own making are not repeated. Where the standard allows what
  Ghostscript refuses only because of an internal limit, the engine reads by the
  standard and may warn with `pdf.gs_limit`; its own limits stay and can be raised
  through the Rust API. For example, Ghostscript treats a file whose `%PDF-` header
  starts after byte 1018 as PostScript; the engine looks for the header in the first
  1024 bytes.
  Ghostscript counts the spot colourants of a page from its resources before it draws
  the page, and leaves a colourant beyond that count off its separation, with a
  complaint. The engine registers such a colourant like any other (ISO 32000-2, 8.6.6.5):
  its own plate on `tiffsep`, its alternate on a composite device, as Ghostscript paints
  it there, with one `pdf.gs_limit` note per colourant (measured). A
  colourant that a DeviceN naming `All`, which 8.6.6.5 does not allow, pushes beyond that
  count keeps the Ghostscript drop, drawn with a `pdf.gs_repair` note, also under
  `-dPDFSTOPONERROR`: no plate on `tiffsep`, its alternate on `tiff32nc` and the RGB and gray
  devices, as Ghostscript paints it (measured). So does, where
  the document is read as Ghostscript reads it, a colourant of a colour space written in an
  inline image beyond that count (Ghostscript counts the resources only, so such a space can
  take a slot it did not count; ISO 32000-2 8.9.7 allows there only a device space, an
  Indexed over one or a `/ColorSpace` resource name): no plate on `tiffsep`, no channel on
  `psdcmyk`, painted
  through its alternate on a composite device, with one `pdf.content` note per colourant,
  beside the one each image with such a space has at any count ("BI: a Separation or DeviceN
  colour space, or an Indexed over one, written in the inline image"),
  and no stop under `-dPDFSTOPONERROR` (measured); a colourant beyond the count that an inline image reaches
  through a resource name given as its `/CS` keeps its own plate and `pdf.gs_limit` note, as
  above (measured). Ghostscript reads a content number token of 256 characters or more from
  what follows its first 256 characters and stops on it under `-dPDFSTOPONERROR`; the engine
  keeps the value of a valid number by ISO 32000-2 7.3.3 (the representation limits of Annex C
  are informative), with one `pdf.gs_limit` note per operator and no stop (measured; an
  unsigned integer beyond the 64-bit float range is read as Ghostscript reads it, see
  [Diagnostic codes](codes.md)). A path point beyond ±2²³ device pixels is drawn by its exact
  geometry through the guard frame, with `pdf.gs_limit`; a `re` there takes the corners of ISO
  32000-2 8.5.2.1, Table 58, so a rectangle of width 1e17 or more draws as the same `m`/`l`
  path, where Ghostscript draws widths of 1e15, 1e18, 1e19 and 1e38, and `-1e30 20 2e30 60
  re`, otherwise than the rectangle cut at 1000 and stops on a content real of 1e10 or more
  under `-dPDFSTOPONERROR` (measured).
- 1-bit devices (`tiffsep1`, `pbmraw`, `pngmono`, `pngmonod`, `tiffscaled`,
  `tiffscaled4`) screen or diffuse the 8-bit image of their family. Ghostscript works
  from the colour before it is stored in 8 bits: on fills whose colour is not a multiple
  of 1/255, up to 0.2 % of the pixels differ. On `tiffsep1` a spot (Separation) plate
  differs at 800 ppi too: on an image of every 8-bit level the 8-bit `tiffsep` plates are
  equal, yet 25 of 80 000 pixels of the 1-bit spot plate differ, on six levels; the
  process plates are equal, and so is the spot plate at 72 and 300 ppi. The cause is not
  measured yet, nor are other resolutions.
- `tiffscaled4` refuses `-sCompression=g3`, `g4` and `crle` (TIFF 6.0 defines CCITT
  compression for bilevel images, sections 10 and 11); Ghostscript writes `g3` and `g4`
  with four samples per pixel, and with `crle` exits 0 after a page drawing error,
  leaving no readable page. `crle` (Modified Huffman, Compression 2) is accepted on
  `tiffsep1` and `tiffscaled`.
- RGB and gray devices (`png16m`, `jpeg`, `pnggray` and the others marked `*` in the
  help), where they draw in their own colour space, follow the standard where Ghostscript departs from it:
  - anti-aliasing averages k × k samples of everything, images, shadings and the edges of the
    clips of the content too, but not the sides of the page and of its CropBox; Ghostscript has
    its own formula and smooths only fills, strokes and text. Straight horizontal and vertical
    strokes under `/SA true` are adjusted to the pixels of the finished picture (10.7.5; the
    thin-lines rule above names what stays), in Ghostscript to the samples;
  - shadings are interpolated in full precision; Ghostscript rounds the vertex colours to
    8 bits first, a few levels inside a shading;
  - with a profile switch, the device space of the device family stays as it is
    (DeviceRGB on RGB devices); Ghostscript converts it through the given profiles;
  - NChannel with a CMYK `/Process`, or of spot colorants only without `/Process`, is
    drawn by components (ISO 32000-2 8.6.6.5; "Differs by the standard", NChannel with a
    spot colorant that is not on the device); Ghostscript draws the alternate space for
    the whole colour;
  - overprint inside a CMYK group is not applied on `pnggray` (8.6.7, 11.7.4.1);
    Ghostscript applies it there, not on `png16m`;
  - overprint of a shading pattern in a Separation space is not applied (8.6.7: a device
    that does not support overprinting ignores the parameter); Ghostscript applies it on
    `png16m` on a page without transparency, not on `pnggray` and not for a flat colour
    (measured);
  - default profiles are the engine's own: `0 0 0 1 k` is 26, 25, 24 on `png16m` with
    them, Ghostscript gives 35, 31, 32 with its own;
  - `-dOverprint=/simulate` is refused on the 1-bit devices (use `-difPDFProof`), and
    `-dUsePDFX3Profile` is refused when a file drawn this way has an output intent
    (Ghostscript proofs with it; use `-difPDFProof -dUsePDFX3Profile`);
  - PNG RGB with the built-in sRGB has an `sRGB` chunk with the `gAMA` chunk the PNG
    specification recommends (11.3.2.5); Ghostscript writes `sRGB` alone.
- TIFF resolution tags with a fractional `-r`: the engine writes the resolution as a
  reduced fraction (100.7 ppi is 1007/10), Ghostscript writes its whole part (100/1);
  TIFF 6.0 defines the tag as the number of pixels per resolution unit. The same holds
  for the resolution divided by `-dDownScaleFactor`.
- The JFIF density of `jpeg` and `jpeggray` is the density of the picture in the file: the
  resolution of each axis, divided by `-dDownScaleFactor`, to the nearest whole number; a
  density above 65,535 is left out (units 0, 1 × 1). Ghostscript writes the whole part of
  `-r`, not divided by the factor and modulo 65,536: another density than in the PNG of the
  same run (measured). `pHYs` in PNG equals Ghostscript.
- Anti-aliasing on `pngalpha`: by default the alpha of an edge goes in steps of 1/16 in the
  engine and of 1/15 in Ghostscript, up to 8 levels of 255 apart (measured). Inside a transparency
  group Ghostscript writes 0, 0, 0 under a pixel of alpha 0, where the engine writes
  255, 255, 255; it cannot be seen (measured).
- `-dDownScaleFactor` on `pngalpha` and `png16malpha`: the colour of a block is the mean
  weighted by alpha, and 255, 255, 255 where the alpha of the block is 0. Ghostscript averages the
  colours without the weight, so the black or white it keeps in transparent pixels enters the
  edge of every object: red beside nothing becomes 128, 0, 0 at half alpha, where its own
  anti-aliasing writes 255, 0, 0 (measured). PNG asks for a colour not multiplied by the alpha
  (PNG Third Edition, 6.2), so such a pixel would say that the object is dark. The alpha itself
  equals Ghostscript.
- TIFF pages (`tiff32nc`, `tiff64nc`, `tiffscaled32`, `tiffscaled4`, `tiff24nc`,
  `tiffgray`, `tiffscaled24`, `tiffscaled8`, `tiffscaled` without a number in the output
  name): in a file of several pages PageNumber holds the page index from 0 and the number
  of pages of the run, where Ghostscript writes 0 as that number (measured; TIFF 6.0
  gives 0 for a total that is not available). A file of one page has neither
  NewSubfileType nor PageNumber, where Ghostscript writes both (measured).
- `-dDownScaleFactor` above 8, a resolution below the factor and a page side of at least 1
  pixel but shorter than the factor stop the run before anything is written; Ghostscript
  writes a garbage page, a TIFF resolution of 0 or a broken file there, with exit code 0.
  A side of 0 pixels leaves the page out (the next item).
- A page whose raster is empty (a side that rounds to 0 pixels at the resolution of the
  run) is left out on the raster devices with the warning `pages.too_small`, and the other
  pages are numbered without a gap, as in Ghostscript. A run of such pages alone writes no
  file and exits with 0. The differences left:
  - under `-dPDFSTOPONERROR` before the input the run stops with `separate.size` and leaves
    no output files, where Ghostscript keeps the files of the pages before;
  - the progress lines name the drawn pages only: no `Page N` for the page left out, and
    `Processing pages` gives the first and the last drawn page (no such line when no page is
    drawn); Ghostscript counts the page left out in both.

  The library (`ifpdf-separate`) refuses such a page with `separate.size`.
- `-dDownScaleFactor` above 1 on `jpegcmyk` is refused with `switch.unsupported`:
  Ghostscript reduces the page there otherwise than on `tiffscaled32`, and that way is
  not measured yet.
- `-sNupControl` other than an empty value and `1x1` is refused: Ghostscript keeps only
  the last page of each sheet.
- Colour keys by object kind (`-sVectorICCProfile`, `-dTextIntent`, `-dImageBlackPt`,
  `-dVectorKPreserve` and the like): a fill or a stencil mask stays a vector or an image
  object wherever it stands on the page; Ghostscript treats one that follows text as
  text. On a page with transparency the engine applies a kind profile to the objects of
  that kind; Ghostscript converts the whole composited page once more.
- `-dFILTERIMAGE` keeps text on every device. Ghostscript drops text too on `tiffsep`, `psdcmyk`
  and `psdcmyk16`, and on `pngmono`, `pbmraw` and `tiffsep1` the text in a colour the device
  screens, though not black text; on `tiff32nc`, `png16m` and the other raster devices it keeps
  it, and text in a Type 3 font everywhere (measured, but not on `tiff64nc` and
  `tiffscaled4`).
- `-dFILTERVECTOR` leaves out fills and strokes at every anti-aliasing. With
  `-dGraphicsAlphaBits` above 1, the default of `pngalpha`, Ghostscript leaves out shadings only
  (measured), so the switch would mean another thing on `pngalpha` than on `png16m`.
- `-sProofProfile`: with overprint mode 1 a component the object does not paint keeps
  what lies under it on every device, as Ghostscript does on `tiffsep`; on `tiff32nc`
  Ghostscript mixes the converted colour into it bit by bit. On a page that does not go
  to the transparency compositor a colour whose profile is the proof profile itself is
  converted as without the key from the first object on, and Ghostscript still sends some
  objects through the proof; DeviceGray keeps its K value there, and Ghostscript changes
  it with profiles of its own. A proof profile must be a display, output or input profile,
  otherwise the run stops with `profile.class`.
- `-sProofProfile` on a page that goes to the transparency compositor: the page is
  composed as on a device whose output profile is the proof profile, each object with its
  own intent. The finished process plates then go from the proof profile to the output
  profile once, relative colorimetric with the black point compensation of the run
  (ISO 32000-2, 11.4.7). The rule is the same on all CMYK devices, and spot plates do not
  change. The process values of two devices agree up to rounding, except where a spot ink
  has its own plate on one and goes into the process inks on the other. Ghostscript blends in the output profile and proofs the composed page
  afterwards on `tiff32nc`, so a colour is converted twice (at 16 bits `0.1 0.9 0.2 rg`
  becomes 39206,2513,58173,0, on an opaque page 41858,2694,58204,0); on `tiffsep` it
  ignores the key on such a page and proofs the opaque pages of the same file.
  - A proof profile equal byte for byte to the output profile changes nothing on such a
    page: it is rendered as without the key. With another proof profile, a page `/Group`
    whose `/CS` is the output profile is composed, and one whose `/CS` is the proof
    profile is not composed for that alone.
  - With an RGB or gray proof profile such a page is blended in that colour model, where
    overprint mode 1 keeps no process ink of what lies beneath (ISO 32000-2, 8.6.7).
  - Together with an output profile of an object kind (`-sVectorICCProfile`,
    `-sImageICCProfile`, `-sTextICCProfile`) other than the output profile such a page
    stops with `render.not_ready`: a composed pixel has no object kind. `-dNOTRANSPARENCY`
    lets it run; with `-difPDFDraft` the page is drawn without the profile of the kind, and
    a `render.draft` warning names what was left out.
  - An opaque page and a composed page of one file differ in these cases. DeviceGray is K
    alone on the opaque page and four inks on the composed one (Ghostscript shows the same
    step). A process ink painted by its name (`/Separation /Cyan`) or by `/All` goes to the
    plate as it is on the opaque page and is converted on the composed one. A colour whose
    profile is the proof profile goes to the output with its own intent on the opaque page,
    relative colorimetric on the composed one. Where the page `/Group` names a `/CS` other
    than the proof profile, DeviceCMYK included, every colour goes to that space first, so
    RGB, gray and CIE colours are converted twice (`0.1 0.9 0.2 rg`: 152,9,227,0 against
    163,10,227,0), and the keys by object kind do not act. Overprint of process inks adds
    converted colours on the opaque page and converts the sum on the composed one
    (`0 0 0 1 k` over `0.6 0 0 0 k`: 152,8,5,209 against 200,156,128,162). Overprint mode 1
    acts on a DeviceCMYK or ICCBased colour whose profile is the proof profile on the
    composed page alone. With a proof profile equal to the output profile an opaque page
    still goes through the proof chain.
- `-sDeviceLinkProfile` sends the finished process plates through the link, pixel by
  pixel; spot plates and pixels without process ink do not change. On a composite device that draws
  the document as in print, the spot inks are in the four channels before the link, so it changes
  them too. A DeviceCMYK colour
  whose profile is the output profile therefore reaches the link as it is; Ghostscript
  converts it through the profile connection space first, so its values differ. With
  overprint mode 1 the overprinted inks stay on `tiffsep`, where Ghostscript leaves none;
  on a page with transparency the link acts on `tiffsep` too, where Ghostscript ignores
  it. On `tiffsep1` the link takes the 16-bit screen input of the plates, and the 8-bit
  images of the 8-bit plate screen (see [1-bit output](output.md#1-bit-output)) at 8 bits; a
  page whose resources carry a transparency sign, that paints a `/BM` array, that has
  transparency which only the engine finds (under "Differs by the standard") or whose page
  group colour space differs from the output's keeps its 8-bit plates and the 8-bit link. A
  profile that is not a CMYK to CMYK device link stops the run with `profile.class` or
  `profile.space`.
- `-dBlackText` and `-dBlackVector` on a raster device change what the engine draws of an
  annotation without `/AP` as page content, as Ghostscript does (measured): its text the
  first, its borders and fills the second. A page with such an annotation stops the run with
  `render.not_ready` where the engine cannot do so: beside an annotation it cannot write into
  the page, one of which it would leave an object out, or one with a valid `/FixedPrint`; on a
  page it cannot edit (one used twice in the page tree, for example); or with drawings over
  what the earlier pages of the file left of 256 MiB. With `-difPDFDraft=true` that page is
  drawn without these drawings. `pdfwrite -dPreserveAnnots=false` converts them too, with
  these keys and with a colour conversion.
- `-dBlackText` and `-dBlackVector` on a raster device change the selected pages, as
  Ghostscript; a page outside the selection neither stops the run nor changes what is drawn, unless
  its page object stands in the page tree twice or directly in `/Kids`: such a page is read too.
  Together with a colour key by kind, `-sProofProfile`,
  `-sDeviceLinkProfile`, `-dKPreserve=1` or `2` or `-sICCProfilesDir` the run is refused with
  `switch.unsupported`, since Ghostscript is not measured for these together. On `pdfwrite`
  `-dKPreserve`, the intents of the kinds and `-dUseFastColor` run beside them, as in
  Ghostscript; `-dOverrideICC=true` is refused: in Ghostscript it moves the limit of white
  (measured). On `pdfwrite`
  Ghostscript writes such an object under overprint with `/OPM 1` in DeviceCMYK, or in an ICC
  CMYK equal to the output profile, as `0 g` (`1 g`) and knocks out, where the engine,
  without a colour conversion or with `-sColorConversionStrategy=CMYK`, writes `0 0 0 1 k`
  (`0 0 0 0 k`) and does not knock out; it writes `0 g` under `/DefaultGray`; it shifts the
  centre of the white area by −0.5 from a* = b* = 0; with its own profiles its DeviceCMYK
  boundary is about K 0.122, the engine's K 0.155; without a colour conversion it takes a
  non-CMYK `-sOutputICCProfile`, which the engine refuses with `profile.space`; and it drops
  from the page a form with a filter it cannot decode and exits 0, where the engine stops
  with `pdf.unsupported` (measured). With `=Gray` and `=RGB` both write `0 g` (`1 g`); under
  a `/DefaultGray` with `=RGB` the engine writes `0 0 0 rg` (`1 1 1 rg`) instead, so that
  the default space does not recolour the black.
- A colour key with a value outside its list (`-dRenderIntent=4`, `-dVectorBlackPt=2`)
  stops the run with `switch.value`; Ghostscript runs on with exit code 0. `-dTextFormat`
  on `txtwrite` takes 0 to 4; with another value Ghostscript writes no page (not measured).
- `-dNOCACHE` on a page with a CIDFontType0 font is refused with `switch.unsupported`,
  with anti-aliasing too: Ghostscript draws those glyphs without its glyph cache in a
  shape not yet described.
- The engine does not stand in for the `gs` program: it has its own name, the file name
  of the binary changes nothing, and `--version` prints the engine version.
- Damaged input is repaired on the command line the way Ghostscript reads it, with one
  warning for each kind of repair; the [full help](cli-help.txt) lists the cases that are
  read by the standard instead. The three repairs where several candidates exist
  (several bodies for one object number, several trailers, several catalogs) are made
  only with `--repair`, and so are the two repairs that drop objects (a body that cannot
  be read at a correct xref entry, an object stream with an unknown filter or broken
  Flate data that loses an object); without it the run stops with an error. By decision,
  broken Flate data that loses objects while the object list reads no longer stops the run at
  open: the file opens with `pdf.flate_broken`, and the run stops only where a lost object is
  read, the message naming the kind `objstm`; Ghostscript reads such an object as undefined
  and draws the page (measured). A direct body of the same number elsewhere in the file is
  never taken for a lost object, as Ghostscript does not take it (measured). The `info`
  subcommand reads such a file with the warning `pdf.flate_broken` ("reading another needs
  kind objstm") and stops only where it reads a lost object (measured). An object stream under
  `/FlateDecode` alone, with no predictor, whose data breaks with every object read whole from
  the data before the break is read without the key, with the warning `pdf.flate_broken` on
  every device and in `info`. Flate data whose adler32 checksum differs from the data is read
  whole without the key, with `pdf.repair_adler32`, also with `-dPDFSTOPONERROR`, as
  Ghostscript takes it with a warning (measured); inline image data keeps the refusal. The
  `info` subcommand repairs the same way. Null and undefined items of the `/Annots`, `/AS`,
  `/OutputIntents`, `/Contents` and `/Kids` arrays are read as Ghostscript reads them where it
  loses nothing else; a null item followed by content streams or page tree items: the next
  item. The page tree, the catalog and the trailer `/Info` are read where Ghostscript reads
  them without `--repair`, in every reading: a `/Count` that does not fit, an odd `/Type`, a
  page that is a stream, a catalog without `/Type`, a direct `/Info` dictionary. A page tree
  without pages that has lost none gives `pages.none` and exit 0 on a raster device, as in
  Ghostscript, and the refusal of an empty selection on `pdfwrite`. The malformed
  `/OCProperties` and `/OutputIntents` parts that Ghostscript draws are read as it reads them,
  as listed in [Diagnostic codes](codes.md); an optional content membership dictionary under
  an `/OCProperties` read as absent is drawn by the standard, as under an absent one.
- A null or undefined item of `/Contents` or `/Kids` followed by other items: Ghostscript
  draws none of the later streams and finds no page at or after the item in its array
  (exit code 0); the engine skips only the item and reads the rest, with `pdf.beyond_gs`,
  by decision, because nothing the file holds is lost; in
  `/Kids` it does so in every reading, `Document::open` included.
  Pages are then the page objects found (ISO 32000-2, table 30), so a page after such an
  item, or after a node whose `/Count` counts a skipped item, can have another number
  than in Ghostscript, which numbers by `/Count`: a page selection can give another page
  or none. The command-line `pdfwrite` writes the pages so found: it drops such `/Kids`
  items and sets `/Count` to the pages found (`Document::drop_null_kids`, `pdf.page_tree`),
  so its output holds no such item and Ghostscript reads in it the pages the engine wrote
  (measured: 2 pages, where Ghostscript `pdfwrite` writes 1);
  a PDF/X or PDF/A claim of such an input stays where the output adds no violation; else it
  is dropped (`conform.dropped`), and the pages are
  written. This does not cover a reference of another generation, which Ghostscript
  reads (`pdf.by_standard`, under "Differs by the standard").
- The same holds for any other `/Kids` item that gives no page: a number, a string, an array,
  a dictionary without a `/Type` name, a node that stands on its own path. Ghostscript drops
  such an item with every item after it (measured: `[A X B]` gives A, the engine A and B); a
  cycle at the root loses it every page. An object that does not read is skipped so only with
  `--repair`.
- The pages of a node are those of its `/Kids`, whatever its `/Count` says (ISO 32000-2,
  Table 30, by decision), with one `pdf.page_tree` warning per document. Ghostscript goes by
  `/Count` (measured on the tree `[[A B] C]`): with an inner `/Count` 1 for 2 pages it draws A
  and C, with 0 only C, with one that is absent, negative or no number no page; with a root
  `/Count` that is absent, no whole number or behind a chain of references it refuses the
  file. A whole root `/Count` that does not fit changes nothing in either.
- A `/Kids` item with a `/Type` name other than `/Page` and `/Pages` and a `/Kids` array is a
  node; Ghostscript takes it for one page or none and loses the pages below it (measured).
  Without a `/Kids` array it is a page in both.
- The trailer `/Info` behind three references or more is read; Ghostscript loses its keys
  (measured).
- The command-line `pdfwrite` mends such a tree before it writes, so Ghostscript reads in the
  output the pages the engine draws. On the raster devices a page that is a stream is drawn,
  but `-dNoUserUnit`, `-dBlackText` and `-dBlackVector` refuse such a page with
  `pdf.unsupported` where they have to edit it in memory: write the file with
  `-sDEVICE=pdfwrite` first, which mends the tree. A trailer `/Info` that is neither a
  reference nor a dictionary is left out of the `pdfwrite` output; a `/DOCINFO` mark then
  gives the document information alone.
- `-dPDFACompatibilityPolicy=2` with `-dPDFX` or `-dPDFA`: a file that cannot conform
  stops the run with exit code 1 and no file; Ghostscript writes the file with the claim
  and exit code 0.
- `-dPDFA=2` and `=3` on a file with one annotation in the `/Annots` of two pages, which
  ISO 32000-1, 12.5.2 forbids, write that one annotation for both pages and, unless the
  conversion removes it, no PDF/A claim (`pdfa2:5.1-2`, `pdfa3:5.1-2`); Ghostscript writes
  a copy of the annotation for each page and claims PDF/A-2b (measured).
- `-dPDFA` on a file that claims PDF/X: one file may conform to both standards (ISO 19005-2,
  6.6.3, note), so the engine checks each PDF/X claim on the converted file and keeps one it
  still earns, with new dates (ISO 15930-7, 6.10.5); any other claim is dropped with
  `conform.dropped`, under every `-dPDFACompatibilityPolicy`. A claim that a `/DOCINFO` mark
  states is checked in the same way, and a claim kept gets the engine's date also over a
  `/ModDate` of a mark. Ghostscript drops every PDF/X claim and its output intent (measured).
- `-dPDFA` on a PDF 2.0 file writes PDF 1.7 (ISO 19005-2, 6.1.2 wants the header `%PDF-1.n`),
  for each part; Ghostscript writes 1.4 with `=1` (measured). An explicit
  `-dCompatibilityLevel=2.0` stops the run with `pdfa.version`.
- `-dPDFA=2` and `=3` with `-dPDFACompatibilityPolicy=1` remove what PDF/A forbids also from an
  annotation written directly in `/Annots`, and every key of `/AP` but `/N`; Ghostscript leaves
  both as they are and claims PDF/A-2b (measured).
- `-dPDFA` takes out, under every `-dPDFACompatibilityPolicy`, `/TR /Identity`, `/TR2 /Identity`
  and a `/TR` beside `/TR2`, when no graphics state of the file has a transfer function in effect
  (ISO 19005-2, 6.2.5), and names them with `pdfa.fixed`. One case can look different: where
  Ghostscript lightens a 1-bit device by its default transfer, `/TR /Identity` switches that off
  (measured), so there it prints the written file lighter than the input.
- `-dPDFX` takes 0 to 4; with `=5` Ghostscript writes a PDF/X claim with no value.
- `-dPDFX=1`, `=3` and `-dPDFA=1` flatten transparency to a CMYK output profile: that of an
  output intent (of the input, of a definition file or of `-c`; an intent with `/S /GTS_PDFX`
  comes before the others), under `-dPDFX` also that of
  `-sColorConversionStrategy=CMYK`. Without one `-dPDFX=1` and `=3` stop with `version.lower`,
  and `-dPDFA=1` keeps the transparency and writes no claim. A version below 1.4 without
  `-dPDFX` and `-dPDFA` flattens as
  [`-dHaveTransparency=false`](output.md#-dhavetransparencyfalse): into DeviceRGB where there is
  neither a colour strategy nor a CMYK output intent. Ghostscript writes such a page as one
  RGB image. Each of these ways gives the image the same profiles, intents, black point
  compensation and `-r`, as in Ghostscript, with these differences (measured):
  - beside a CMYK output intent DeviceCMYK stays the numbers of that condition, and
    `-sDefaultCMYKProfile` does not replace it; Ghostscript reads DeviceCMYK through that key;
  - `-dOverrideICC=true` without a strategy and `-dUseFastColor=true` do not act on the image,
    with the warning `switch.ignored`; in Ghostscript they do;
  - `-sVectorICCProfile`, `-sTextICCProfile` and `-sImageICCProfile` do not act on the image, with
    the warning `switch.ignored`: an image has one colour space (ISO 32000-2, Table 87), and under
    a PDF/X output intent its numbers are those of that condition (ISO 15930-7, 6.4.2.1).
    Ghostscript writes the numbers of such marks for the other profile into the same image;
  - under `-dPDFX=1`, `=3` and `-dPDFA=1` the image keys leave the image as it is where it is made
    after them: beside a strategy with `-difPDFKeepUnconverted=true` or with an output intent of a
    definition whose profile is not the target of the strategy, and under `-dPDFA=1` for a page
    that has a transparency group alone. Ghostscript applies them.
- `-dHaveTransparency=false`, each measured: with a CMYK output intent the engine writes
  a DeviceCMYK image and Ghostscript DeviceRGB; a CMYK image with a spot ink is
  `/DeviceN` in the engine and DeviceCMYK in Ghostscript; Ghostscript draws annotations
  that do not print too and drops `/Annots`, links of border width 0 included (at a version
  below 1.4, `-dPDFX=1`, `=3` and `-dPDFA=1` it keeps the dictionaries of markup and link
  annotations over the image, and those without `/AP` whole, not drawn in; the engine draws
  each printed one in and removes it, links of border width 0 excepted); the image of
  a page 200 pt wide at `-r300` is 834 pixels wide in the engine and 833 in Ghostscript;
  `-r300x150` is refused, where Ghostscript writes an image of those two resolutions; the other
  ways to flatten take the larger value on both axes, with the warning `switch.ignored`.
- A page with nothing transparent but an annotation without `/AP` (a Highlight, `/CA` below 1,
  `/BM`) becomes an image with `-dHaveTransparency=false`, at a version below 1.4 and, where there
  is an output condition, under `-dPDFX=1`, `=3` and `-dPDFA=1`, as in Ghostscript. Without a
  condition, beside a strategy with `-difPDFKeepUnconverted=true` or with an output intent of a
  definition whose profile is not the target of the strategy, and at a version below 1.4 beside
  `-dPDFA=2` and `=3`, the engine does not count each of these views: alone on its
  page such an annotation can stay without its transparency, with `flatten.annotation_view`,
  or stop the run, where Ghostscript makes an image (measured).
- `-dPreserveHalftoneInfo`: without the key the engine keeps `/HT`, Ghostscript removes it.
  Under `-dTransferFunctionInfo=/Remove` the engine keeps `/TR` of a soft mask dictionary
  (ISO 32000-2, 11.6.5.1), Ghostscript removes it and the masked page changes (measured).
- `-dAutoRotatePages`: the engine counts, of a string that leaves the page or the clip,
  only the characters inside, and of the annotations only those that print; Ghostscript
  counts the string whole and hidden annotations too (measured).
- A transparent page with a `/DeviceRGB` page group, flattened under
  `-sColorConversionStrategy=CMYK`: the engine converts the colour first and composes the
  page in CMYK, so DeviceCMYK K 100 % stays 0,0,0,255 (C,M,Y,K of 255), as on a page left as
  vector. Ghostscript composes the page in RGB, and it becomes 192,172,160,209 (measured
  with `-dHaveTransparency=false`).
- A version below 1.5 writes 16-bit images with 8 bits, each the nearest 8-bit sample,
  and warns with `version.changed`; Ghostscript takes the high byte.
- A version below 1.5 writes JPEG 2000 images without loss, with Flate or CCITT, so lossy
  ones take much more space; Ghostscript can write them as lossy JPEG (measured on RGB
  images of 1,000 by 1,000 pixels and more).
- A JPEG 2000 image that is an `/SMask` without `/BitsPerComponent` keeps the depth of its
  data; Ghostscript writes it at 1.4 with 1 bit per pixel, and the picture changes
  (measured).
- At version 1.4 a JPEG 2000 image with `/SMaskInData` 2 is written with its colours divided
  by the opacity and an `/SMask` without `/Matte` (an indexed one keeps its indices, and its
  `/SMask` has `/Matte`); Ghostscript writes `/Matte` (measured).
- At versions 1.3 and 1.4 a CMap name that no PDF version predefines (`UniJIS2004-UTF16-H`,
  `UniJIS-UTF32-H`) stays in the font; Ghostscript writes that CMap into the file
  (measured).
- A version below 2 of a PDF 2.0 input writes its UTF-8 text strings in UTF-16BE (ISO
  32000-2, 7.9.2.2), those in text streams (7.9.3) and in the property lists of marked
  content too; Ghostscript copies them into the older file (measured).
- A version below 2 of a PDF 2.0 input with an annotation blend mode (`/BM`) other than
  Normal or Compatible stops with `version.lower`, unless the annotation is printed and its page
  becomes an image before the image keys run, as at a version below 1.4 and under `-dPDFA=1` with
  an output condition; [the list of `version.lower`](output.md#pdfwrite) has the exceptions.
  `-dPreserveAnnots=false` paints or drops the annotation and does not stop. Ghostscript copies
  the key without a message (measured). `/UserUnit` below 1.6 and a colour key mask whose values would no
  longer fit the converted image stop the run too.
- In a PDF 1.x input the engine applies such a `/BM` too, so a version below 1.4 does not
  drop it from a printed annotation without a word: it makes its page an image with the
  annotation drawn in, and so do `-dPDFX=1`, `=3` and `-dPDFA=1` with an output condition. Under
  `-dPDFX=1` and `=3` without a condition it stops the run with `version.lower`, with an
  appearance stream or without. Where the image is made after the image keys have run, as beside
  a strategy with `-difPDFKeepUnconverted=true`, one without an appearance stream, on a page
  without other transparency, stops a version below 1.4 and `-dPDFX=1` and `=3` too
  ([all cases](output.md#pdfwrite)), and `-dPDFA=1` keeps the key. With
  `-dPreserveAnnots=false` it is painted into the page, which is then flattened where there is a
  profile for that. An annotation
  that is not printed loses the key,
  with `flatten.annotation_view`, unless its appearance is transparent. Versions 1.4 to 1.7
  keep the key.
- `/VE` at version 1.5, and `/UseBlackPtComp` and a page's `/OutputIntents` of a PDF 2.0
  input at a version below 2, stay with the warning `version.changed`. Ghostscript keeps
  `/VE` and leaves the other two out, without a message (measured).
- `-dCompatibilityLevel=2` on a file with transfer functions stops with `version.lower`;
  Ghostscript applies them and writes the colour under them as DeviceRGB.
- Encrypted input is refused with `pdf.encrypted`. Ghostscript draws files encrypted
  with the standard security handler when they open without a password (measured on
  five test files: RC4 (`/V 2`, `/R 3`), AES-128 (`/AESV2`, `/R 4`) and AES-256
  (`/AESV3`, `/R 6`)).
- With `-dPDFSTOPONERROR` before an input, a `-sPageList` page past the page count gives
  exit 1 and no page, where Ghostscript writes the pages before it, then exits 1 (measured). Without the switch both skip it: Ghostscript prints an error
  block for each such number, the engine one warning per input.
- A `-sPageList` number above 2147483647 is refused with `pages.list`. Ghostscript reads
  the number modulo 2^32 as signed: `2147483648` is refused there too, `4294967298` draws
  page 2 (measured).
- `pdfwrite` leaves out a selected page whose `/MediaBox` has a null or undefined item, as
  Ghostscript does, with the `pdf.gs_repair` note. Where that leaves no page the run is
  `pages.none`, exit 1 and no file, as for an empty selection, where Ghostscript writes one
  empty Letter page (with `-o out%d.pdf` no file) and exits 0 (measured).
- `-c "<</PageOffset [x y]>> setpagedevice" -f` before the first input moves the page as
  Ghostscript does ([Matches](#matches)). `PageOffset` is the only `setpagedevice` key
  taken, once; `Margins`, which changes nothing in Ghostscript (measured), stays refused. `postscript.setpagedevice` refuses the offset on the
  1-bit devices, `inkcov`, `ink_cov`, `nullpage`, `pdfwrite`, `txtwrite` and `bbox`, with
  `-dDownScaleFactor` above 1 and with `-dPDFFitPage` or `-dFitPage`. On `bbox` Ghostscript
  moves the box (measured).
- `bbox`: one rule gives the box of every mark, the pixels it touches at the resolution of
  the run. On the test pages (measured) the sides of paths, images, shadings and patterns
  lie within one pixel of those of Ghostscript; the box of text lies within two pixels of the
  outline of its glyphs at 4000 ppi, at every size measured from 1 to 40 pt.
  Where it does otherwise:
  - Ghostscript often puts a side in x half a pixel further out, and some sides of images,
    round caps and stroked rectangles between two pixels; the engine gives whole pixels;
  - text has the box of its outlines at every resolution. Ghostscript places glyphs by
    pixels at a low one: a line at 40 pt lies 5 pt off its own box at 72 ppi, and text at
    1 pt gives no box there. At 4000 ppi it puts the left side of text of 1 to 10 pt up to
    0.13 pt left of the glyphs, and on them at 40 pt (measured). White text never counts; in
    Ghostscript it does at 300 and 72 ppi;
  - spaces never count;
  - a line without height or width that makes a side of the box on a pixel edge adds no
    pixel; in Ghostscript it adds one;
  - a sliver of no area beside something that has area does not count at any resolution, for
    example the common side of two rectangles that are a clip by `W*`; in Ghostscript it
    counts at some resolutions;
  - a fill whose subpaths cancel each other, such as the same rectangle twice with `f*`,
    counts where it lies whole inside the page and a rectangular clip, though nothing is
    painted, and not where the clip cuts it. At 4000 ppi Ghostscript counts both, at 72 ppi
    only the first;
  - a line on the right side of a clip counts; in Ghostscript it does not where that side is
    a pixel edge;
  - a colour just below white counts when the 8-bit RGB devices of the engine give 254, for
    example cyan at 0.003; in Ghostscript it is white;
  - `-dFILTERIMAGE`, `-dFILTERTEXT`, `-dFILTERVECTOR`, `-dBlackText` and `-dBlackVector`
    are refused.
- A `/ColorSpace` resource whose space names itself inside its array, directly or through
  other resources (`/CS0 [/Indexed /CS0 0 <ff>]`), where the document is read as
  Ghostscript reads it: Ghostscript ends the whole run ("Unrecoverable error"), exit code 1
  also without `-dPDFSTOPONERROR`; the engine refuses only that space, nested too deeply
  through resource names, so `cs` is skipped, a stop under the switch (measured): a bad value fails only the object that holds it ([Principles](#principles)).
- `pdfwrite` with several inputs keeps what each file has besides its pages (what
  Ghostscript does here is measured):
  - bookmarks of every file follow one another at the top level, as in Ghostscript; an item
    of a later file with a `/Count` that is not a number is kept, closed, where Ghostscript
    drops it and the items after it;
  - each page keeps its label; Ghostscript keeps the labels of one file only, and after a
    file without labels the ranges of the next are not moved;
  - destination names are kept, but for one the output has already; Ghostscript writes
    every link as an explicit destination and no names;
  - form fields stay fields, a taken name gets `_2`; Ghostscript paints them into the pages
    and writes no `/AcroForm`;
  - different attachments under an equal key are both kept, one under a new key, with the
    catalog `/AF` that leads to them; Ghostscript keeps the file of the last input, writes
    no `/AF` and leaves embedded go-to actions as they are;
  - the opening action and the page mode are those of the first file; Ghostscript takes
    those of the last;
  - a link, bookmark or name whose destination is a structure element leads to the page of
    the element (ISO 32000-2, 12.3.2.3); Ghostscript leaves such a link out. The structure
    itself is that of the first file; Ghostscript writes none;
  - an embedded go-to action names the page and the place of its attachment in the output;
    Ghostscript leaves the numbers of the input;
  - an annotation without `/Subtype`, and a shown widget without `/FT` or `/T`, of a later
    file is left out, as in Ghostscript (`pdf.gs_repair`);
  - the trees of `/Names` other than destinations and attachments are those of the first
    file (`pdfwrite.join_names`); Ghostscript writes none.
- `pdfwrite` with a page selection keeps the label of each page and removes destinations on
  the pages left out; Ghostscript does not renumber the labels and keeps such destinations
  as references to objects that are not in the file (measured). A page number in place of
  the page reference of a local destination is a page of the input; Ghostscript reads it as
  a page of the output (measured). The structure of the pages that stay is kept, that of
  content on the others is removed; Ghostscript writes no structure. A list that goes back
  or takes a page again keeps the form fields, those of a page taken again under new names
  (`_2`); Ghostscript writes no `/AcroForm` (measured). Files of single pages
  (`%d`) have no bookmarks, as in Ghostscript.
- Spot colours and Indexed colour under `pdfwrite` with `-sColorConversionStrategy=Gray`
  or `=RGB`, also under `-dPDFA`: as in Ghostscript (measured), a spot ink stays an ink
  and only its alternate space goes to the Device space of the strategy. The engine samples
  its tint transform anew and writes the table of an Indexed space over a device or ICC-based
  space in the components of the strategy. Where it does otherwise than Ghostscript:
  - at `=RGB` DeviceGray without `/DefaultGray` stays DeviceGray, also as the alternate of
    a spot colour; Ghostscript moves such an alternate to DeviceRGB (measured);
  - an Indexed space over DeviceCMYK stays Indexed; Ghostscript writes a fill in it as a
    plain colour (measured);
  - the `/Colorants` entries of an NChannel are converted too; Ghostscript leaves them in
    their own colour space (measured);
  - `-dPreserveSeparation=false` alone does not act on an NChannel, which is a DeviceN
    space and follows `-dPreserveDeviceN`; Ghostscript turns an NChannel with `/Process`
    and `/Colorants` into process colour with it (measured);
  - with `-dPreserveDeviceN=false` an NChannel whose alternate is the Device space of the
    strategy is converted whole, through its alternate and tint transform: its
    `/Colorants` are not mixed and `inks.convert_nchannel` is not reported;
  - a new tint transform of a DeviceN can take megabytes in the output, where
    Ghostscript's takes a few kilobytes.

  What this output does not keep or convert:
  - soft masks stay as written, so the output can still hold DeviceCMYK and spot inks over
    DeviceCMYK inside them; a PDF/A-2 claim is then withheld (`pdfa2:6.2.4.3-3`,
    `pdfa2:6.2.4.4-2`);
  - black that overprints in the source knocks out: its overprint is not carried over;
  - the converted colour of an NChannel comes from its tint transform, where the engine's
    raster devices paint it by its components: if the tint transform and `/Colorants` of a
    file disagree, the output follows the tint transform.
- `pdfwrite -dPDFSETTINGS` ([the sets](output.md#-dpdfsettings)): on test files the size,
  filter, JPEG quality and sampling of photographs under `/screen`, `/ebook`, `/printer`
  and `/prepress`, and the colour operators under `/screen` and `/ebook`, are those of
  Ghostscript (measured). Where the engine does otherwise, each measured:
  - colours are not tagged with ICC profiles under `/printer`; Ghostscript tags them. A
    `switch.ignored` warning names the part;
  - `/printer` keeps transfer functions (`/TR`); Ghostscript removes them, and the engine
    has no separate warning for it;
  - a file that cannot be lowered to 1.5 for its `/UserUnit` keeps its version and the
    key; Ghostscript writes 1.5 without `/UserUnit`.
- `pdfwrite`, embedding of fonts that the file does not embed (`-dEmbedAllFonts`, the sets
  of `-dPDFSETTINGS`, `-dPDFA`, `-dPDFX`), each measured:
  - with `-dSubsetFonts=false` a TrueType program is written whole with one symbolic `cmap`,
    and the font is symbolic without `/Encoding`: ISO 19005-1 6.3.7 and ISO 15930-7 6.5.4 ask
    for one encoding in the program of a symbolic font. Ghostscript writes three subtables
    and `/WinAnsiEncoding`. A CID font stays a subset in both;
  - a width of 0 in `/Widths` for a code that no page shows is not carried into a whole
    program, so that fonts which differ only there share one, as in Ghostscript. The rule
    that the widths of the dictionary and of the program agree speaks of a font used for
    rendering (ISO 19005-1 6.3.6, ISO 19005-2 6.2.11.5, ISO 15930-7 6.5.3); the engine reads
    it by the glyphs shown;
  - whole programs of more than 64 MiB in one file are not written: all fonts get subsets,
    with the warning `transform.embed_limit`, an error with `-difPDFStrict`;
  - embedded Symbol and ZapfDingbats get a `/ToUnicode` with the characters of their glyphs,
    so the text taken from a written file is those characters (U+2701 for the code 0x21 of
    ZapfDingbats), while the text of the input is read as Ghostscript reads it. Ghostscript
    writes no `/ToUnicode` for these two fonts.
- pdfmarks in `-c` and in definition files (Ghostscript 10.08 is measured). The kinds
  `/DOCINFO`, `/PAGES`, `/PAGE`, `/OUT`, `/DOCVIEW`, `/OBJ` and `/PUT` work; the differences:
  - another kind, a key a kind does not take, a box of other than four numbers, a wrong
    `/View`, a `/PageMode` or `/PageLayout` that ISO 32000-2 does not name, or an `/OUT`
    without `/Title` is refused with `postscript.pdfmark` and nothing is written.
    Ghostscript is silent and writes the value as given or nothing;
  - after an operator outside the subset nothing is written. Ghostscript, at an undefined
    name, exits 1 and still writes a file without the mark;
  - a mark left open over an input is refused. Ghostscript closes it behind the input;
  - `/PAGE` sets the box also on a page that has one of its own. Ghostscript keeps the
    page's own box there. A `/PAGES` crop leaves the page's own in both;
  - a box with no area inside MediaBox is not written, with a warning. Ghostscript writes it.
    A box is written with its corners in order, not as given;
  - on a page with `/Rotate` in the input the boxes and `/View` of a mark count in the
    coordinates of the page before that turn, as the page's own boxes do. Ghostscript writes
    the turn into the content, and they count on the turned page (measured);
  - with `-dUseCropBox` the box of a mark counts from the page's own origin. Ghostscript
    moves the origin to the corner of the crop first, and the box moves with it;
  - a bookmark or an opening view whose page does not exist gets no destination, with a
    warning. Ghostscript writes a reference to an object that is not there. `/Count` of a
    bookmark is counted from the items that follow, not copied;
  - with several inputs Info comes from the first one, and a `/DOCINFO` between two inputs
    wins over it. In Ghostscript the Info of the later input wins;
  - with a file per page (`%d`) `/PAGES`, `/DOCINFO`, `/PageMode` and `/PageLayout` act on
    every file, `/PAGE` changes the file that holds its page, and `/OUT` and an opening page
    are refused. Ghostscript puts marks before the input into the first file only and drops
    the bookmarks;
  - `/DOCINFO` changes its properties in the XMP packet of the input and keeps every other
    byte of it; an input without a packet gets none from a mark. Ghostscript writes a new
    packet. A value XMP cannot hold, such as a name or a date that is empty or does not
    parse, is removed from the packet, where Ghostscript writes the name, the day of the run
    or a broken value;
  - `/Producer` of `/DOCINFO` is written as given. Ghostscript keeps its own;
  - a name defined in one `-c` is unknown behind the next input. Ghostscript keeps it.

## CPU requirements

On x86_64 the JPEG 2000 decoder is built with FMA3 and AVX instructions, and with the
MSVC compiler also with AVX2, so that its arithmetic follows arm64. With clang, GCC and
MSVC it computes the same samples as on arm64 on the test files. The engine checks the
processor before it decodes JPEG 2000 data: on a processor without these instructions,
every raster device stops on a page with a JPEG 2000 image with `render.not_ready`; with
`-difPDFDraft` the page is skipped. On arm64 there is no such check.
