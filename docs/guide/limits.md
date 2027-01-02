# Limits and protection

Broken or hostile input gives an error, not a crash: every operation of the engine runs
under limits on what it may count, decode and hold. A limit hit ends the operation with
an error whose code ends in `limit` (see [codes.md](codes.md)); the message names the
limit, what was needed and what was allowed. Only the `info` report goes on: it notes
the limit and what it left unread.

Time is not limited. The engine counts work, not seconds; a caller that needs a deadline
holds it itself, for example by running the command under a timeout.
On one core of an Apple M5 Max (2026) the defaults of the interpreter's work, of the
outline work of fonts and of the function evaluation of a conversion are used up in half a
minute to a few minutes. The function evaluation of a rendered page, whose default leaves
room for large images in DeviceN and Separation spaces, lasts about nine minutes at the
price of usual functions and up to about fifty at that of the dearest. The other counts of a
rendered page last at most about ten minutes each, up to 13 in a transparent page for skewed
images and images whose every pixel is a span of its own, and for skewed images drawn by the
greatest tint; a page that uses up several of them adds their times, and `work` may take four times as long where every
pass interprets the page again (see below). More cores shorten the parts that run in bands. A
shorter deadline is the caller's, by the cancel flag of the library or a timeout.

## On the command line

The command line uses the defaults below, with these exceptions. The memory limit of page
rendering is ¾ of physical memory, or of the cgroup memory limit on Linux when it is
lower, unless `--memory=<size>` sets it (see [cli-help.txt](cli-help.txt)). Above 600 ppi, the render limits on the area and the
length of what is drawn grow with the resolution. And `--limit=<name>=<count>` sets one of the
render limits `work`, `pixels`, `image_work` and `shade_pieces`, the words that a refusal
`render.limit` prints:

```sh
ifpdf -q --limit=pixels=1000000000000 -sDEVICE=tiffsep -r150 -o plates%d.tif input.pdf
```

The count is taken as given at every resolution, where the default grows above 600 ppi. With
anti-aliasing, a page whose supersampled raster has more than 600 ppi gets `work`, `pixels` and
`shade_pieces` raised as their defaults would be; `image_work` stays as given. A larger count lets a hostile file run longer, so set it for a file you know.
It lifts no bound of memory: `memory`, `image_bytes`, `codec_memory` and `plate_samples` hold at
any count. Of these only `memory` has a key, `--memory`.

An input file may be as long as `file_bytes` of `ifpdf_model::Limits`, 2 GiB, or ¾ of the memory
of the machine where that is less, but always 256 MiB. A longer one is refused with `pdf.limit`
before it is read, and no key changes this: `--memory` is the memory of the render.

On RGB, gray, CMYK and separation devices a
page that needs several passes by the memory limit is interpreted once: the later passes are
served from the first pass's record. In two cases every pass interprets the page again, so its
work counts once per pass and a heavy page can hit a work limit such as `decoded` in the middle
of the raster: when the memory limit is too low for a record beside the passes (for a large
sheet, `--memory` under about 3.0 to 3.5 GiB, the default of a machine with 4 GiB included), and
when the record does not fit. A larger `--memory` helps in both. In the first case a separation
whose passes would add up to more than `operators`, `content_work`, `bytes` or `decoded` is
refused before the raster; in the second the refusal comes in the middle of it. The limit `work`
of the rendering allows for the passes: one pass may take the default, all passes of a page
together four times as much.

On the raster devices (on `pbmraw` and `pngmono` only with `-difPDFProof`) the pass budget
`-dBufferSpace=N` or `-dBandBufferSpace=N` (which wins when both are given) splits a larger page
into passes of N bytes, at least 256 MiB, and a page whose output bitmap is at most
`-dMaxBitmap=N` bytes has no budget: it is split only where the memory limit needs it. On the CMYK
and separation devices the output bitmap counts the four process colours of a pixel at the bit
depth of the device (1, 8 or 16 bits each), after the downscale; spot plates are not counted. The
pixels do not depend on these switches, except that on RGB and gray devices a page near a work
limit may be drawn at a smaller k.

```sh
ifpdf -q --memory=512MiB -sDEVICE=tiffsep -r150 -o plates%d.tif input.pdf
```

Lowering the PDF version (`-dCompatibilityLevel`, `-dPDFX`) limits the images it converts
in one document: 34359738368 (2^35) bytes of decoded samples, counting for each image
what exceeds 1024 times its stored size. A hit stops the run with `version.lower`; the
message names the limit `image_work`. The ICC profiles and the OpenType programs it reads count in
the same sum where they have two or more filters of `FlateDecode`, `LZWDecode` and
`RunLengthDecode`. Downsampling images (`-dDownsampleColorImages` and the like, `-dPDFSETTINGS`)
counts so, in a sum of its own, the images behind two or more of these filters: a hit stops the run
with `transform.limit`. To change inline images, downsampling also counts at most 2^35 bytes of page
content for further pages that share a stream among the parts of their `/Contents`, each page once: past that,
the inline images of such a page stop the run with `transform.image_kept`, or stay as they are with
`-difPDFKeepUnconverted=true`; the message names the limit `image_work`, which `--limit` does not raise here. Lowering also reads at most 2^35 bytes of page content again for further
pages that share its streams: past that, resolving optional content (below 1.5) stops with
`version.lower`, as it does where a stream nests `q` or marked content deeper than `saves` or
`marks` of `ifpdf_content::Limits`, and the marked content of a PDF 2.0 input that was not searched for UTF-8 text is
named with `version.changed`.

The device `bbox` reads a page under the defaults of `ifpdf_geometry::Limits`, and the box of
one page may take 2147483648 (2^31) units of `ifpdf_geometry::WORK_PER_MS`, about 20 seconds
of work. No key changes this. A hit stops the run with `geometry.limit` and exit 1; the
message names "the work of a page's box".

The output intent profiles that a PDF/X file is drawn through without `-dUsePDFX3Profile`
share 67108864 (2^26) bytes of decoded data in one file. No key changes this. A profile beyond
that is not an error: the built-in profile serves, with the warning `pdf.output_intent`. The
same holds on `jpegcmyk` for a profile over 16707345 bytes, the most a JPEG file can embed (255
chunks of 65519 bytes; ICC.1:2010, B.4), unless `-sOutputICCProfile` names another one.

The profiles `pdfwrite` reads to find the CMYK profile of an output intent to flatten
transparency to share 67108864 (2^26) bytes of decoded data in one call. No key changes this.
Past it the run stops with `pdf.limit`.

The PDF/A check and conversion hold at most a sixteenth of the limit `items` of
`ifpdf_content::Limits` (250000 by default) in records of colours that one page sets in another
content stream, and in one file a quarter of it (1000000) in further fonts of shared glyph streams
and all of it (4000000) in pairs of a stream or an object with a resource dictionary; past these the
page is not checked to the end. The conversion refuses a removal of annotations that touches more
than `file_bytes` / 64 pairs of a page and an annotation (`ifpdf_model::Limits`; 4194304 where
`file_bytes` is 2^28).

The PDF/X check lists at most 1024 different values of one rule for one content stream and about
16384 findings of all operator rules for one document, and says where it leaves the rest out. The
cap `ceiling.items` of `ifpdf_info::Limits` also holds, for each rule, the comparisons of
annotations with page boxes, of `/Order` with the layers and of `/PrintingOrder` arrays with each
other: past it the rule is reported as unchecked, and the conversion to PDF/X says which layer
order it left. What the check sets aside for places nested in one another inside objects is held
to a quarter of that cap; an object past it is not read (`over the walk cap`). The key paths in a
report share 16 MiB, past which a path is cut to its first 127 bytes and `…`. The conversion
keeps 16 MiB more for the key paths of halftones, and says when it leaves some of them.

An XMP packet whose properties hold more than 67108864 (2^26) bytes of namespace URIs
(`ifpdf_xmp::XMP_URIS`) is not read by any operation. Nor is one in which `rdf:RDF` elements lie
inside properties and the properties, read once for each `rdf:RDF` around them, come to more than
1114112 (2^20 + 2^16) values or 67108864 bytes of names and values. No key changes this.

## In a library

Each operation takes a `Limits` value of its crate. `Limits::default()` gives the values
below; change a field on the value it returns. Some of these types are
`#[non_exhaustive]`, so struct update syntax does not compile outside their crate:

```rust,ignore
let mut limits = ifpdf_render::Limits::default();
limits.memory = 1 << 30;
```

A large sheet does not fit the default `memory` of `ifpdf_render::Limits`, 4 GiB, as a whole page.
There are two ways to draw it:

- `ifpdf_render::render_rows` with `Options::pass_bytes` set to `u64::MAX` and
  `Options::free_restart` to `true` draws it in passes, under the default `memory`, and hands out
  the rows as they are done. The page is interpreted once, unless the record of it that serves
  the later passes grows past its own bound.
- `ifpdf_render::render` holds the whole page. Give it the `memory` of
  `ifpdf_host::Resources::for_machine`. The `need` of a refusal by `memory` before the raster names
  the buffers of the page alone: the plates, or the page buffer of a transparent page that holds
  them, the mask of `Options::smooth_mask` and the plates of a window. A page composed in another
  space than the device's, that of its page group or of a proof profile, has the page buffer of
  that space and the output planes of its conversion in it. Images, fonts, colours and the
  caches come on top, at most the sum of their own limits (about 2.9 GiB at the defaults), and
  are not known before the page is walked. The transparency groups open at one time and the soft
  masks inside the page also come on top, and those limits do not bound them: one group as large
  as the page takes about one more page buffer, and a group inside it another one. So for a page
  with groups or soft masks `need` and the sum of those limits may not be enough: give the
  `memory` of `Resources::for_machine`, or use `render_rows`. The largest `need` among 176 pages of print production
  at 600 ppi is 26,449,317,180 bytes, for 1,580 × 2,500 mm and 11 plates. For a sheet of about
  1,000 × 1,500 mm with ten plates or more raise `pixels` too: such a page is only 1.8 times below
  its default.

`ifpdf_flatten::Limits` has no `Default`: start from `Limits::for_ppi`, as its section says.

Decoding a stream takes its cost from the counter the caller gives (`ifpdf_cos::filter::Work`): the
output of every filter of the chain, or half of the bytes its first filter read where that is more,
white space after the end of the data included. The values of `/Filter`, `/DecodeParms` and `/F` count
too: above 64 array items and dictionary pairs in one decode each takes 256. The streams decoded
while a file opens count their output only.

## Types and defaults

Each section names a type, the operation that takes it and the code a hit gives. A row
is a field: its default and its meaning. A field that holds another type of this page
says `defaults of` that type.

<!-- limits: begin -->
## `ifpdf_color::Limits`

Colour conversion of a document conversion: the `color` field of `ifpdf_transform::Limits`. A hit ends the conversion with a `.limit` code.

| Field | Default | Meaning |
|---|---|---|
| `spots` | 64 | spot-colour planes with a buffer of their own, per page |
| `profile_bytes` | 67108864 (2^26) | bytes of one ICC profile, decoded |
| `icc_memory` | 268435456 (2^28) | bytes of colour-management memory per profile or transform |
| `links` | 128 | colour transforms built per page, rebuilt ones included |
| `function_ops` | 17179869184 (2^34) | function evaluation work per page, a unit being about a nanosecond: 16 for a call; 1 for an operator of type 4 (up to 32 for a dear one); of type 2, 1 for each output and 32 for the power at an `/N` other than 1; of type 0, for each interpolation node and output, 4 and 1 for each byte or bit read of the sample; of type 3, its dearest subfunction. The nodes of all sampled shadings of a document are also counted together against this number, each node as 64 and the work of its functions |
| `function_bytes` | 67108864 (2^26) | decoded bytes of one function or Indexed lookup table |
| `function_depth` | 32 | nesting depth of type 3 subfunctions and type 4 procedures |
| `decoded` | 268435456 (2^28) | bytes decoded by colour conversion per page |
| `cache` | 268435456 (2^28) | bytes of the colour caches (estimate) |

## `ifpdf_content::Limits`

The content-stream interpreter: one run per page, taken by rendering, `info`, separation and every conversion step that reads pages. A hit gives `pdf.limit`, or the `.limit` code of the calling operation.

| Field | Default | Meaning |
|---|---|---|
| `operators` | 268435456 (2^28) | operators run per run, repeated forms included |
| `items` | 4000000 | items of objects read in full per run; also, each time a DeviceN space held in objects of the file is read, the elements of its names array and of its `/Colorants` past 64 and of `/Components` of its `/Process` past 4; a list of more than 64 elements that several holders share (`/Widths`, `/W`, `/W2` and `/DW2` of fonts, `/D`, `/BM` and `/HT` of a graphics state dictionary, the `/ExtGState` of a shading pattern, `/Decode` and `/Mask` of images, the arrays of a colour space, among them those of the tint function of a space that `cs`, `CS` or the `/DA` of an annotation sets) whole at each holder after the first, and an array inside `/W` or `/W2` that is an object of its own at any length; where an image has both the long and the short name of a key, the value of the short one at each comparison after the first: its elements at all levels and 1/64 of the bytes it takes in memory, where that is more than 64 |
| `decoded` | 268435456 (2^28) | decoded stream bytes per run, each stream once; a stream whose filters before the last give more than its data counts what they gave, and one that fails to decode counts too and is not decoded again |
| `segments` | 1048576 (2^20) | path segments in open paths and clipping chains per run |
| `depth` | 1024 (2^10) | nesting depth of graphics regions: forms, patterns, glyphs |
| `saves` | 100000 | depth of `q` over all streams |
| `marks` | 100000 | depth of `BMC` and `BDC` marked content |
| `operands` | defaults of `ifpdf_model::Limits` | limits of operand values, those of the file reader |
| `bytes` | 17179869184 (2^34) | bytes through the lexer per run, repeats and inline image data included |
| `work` | 2147483648 (2^31) | work of the interpreter per run, a unit being about the price of a number: 1 for a token and for each element inside an array or a dictionary, 1 more for a name or a string that is an operand, 3 more for an operator, 32 for an inline image and for a form, a pattern cell, a glyph procedure, an annotation appearance or a soft mask group, entered or left out by what reads the page, 4 for a warning, 3 for each nested pattern start in the colours of a region asked for in the count of inks and in the census, repeats included; what a failed or a repeated reading of an operand costs counts too; 1 for each 32 bytes gone through to find where the coded data of a filtered inline image end. One content edit call has the same bound for the walks over what its pages share: 1 for each entry of a list of resources, parts or appearances passed, 1 for each resource name put into a set of a page, 2 for each name that a form lends to a page, 1 and its items for each object read for them |
| `glyphs` | 268435456 (2^28) | glyphs shown per run, hidden and repeated ones included |
| `warnings` | 4096 (2^12) | distinct warnings and repairs kept; beyond it, one count per code |
| `held` | 268435456 (2^28) | bytes the run holds for file data: resources and parsed caches (estimate); also what one content edit call keeps for its pages: plans, resource names, lists of streams, the parts of the content and which pages use them; and what one embedding keeps of the fonts of the document (then plus 512 for each byte of its sources, at most 2147483648 (2^31) more); each different parse of a colour space is counted once and stays counted to the end of the run |
| `tiles` | 16777216 (2^24) | tiling-pattern cells run per page |

An edit of page content (`ifpdf_content::edit`) takes its decompression budget from `decoded`:
a decode that gave less than its work (a large middle of a filter chain, a failure, one that ends
in an image filter) counts its work. One call also takes at most 4194304 (2^22) steps to find
colour spaces by name in the calling streams and pages and to read those of inline images; this
bound is not a field. Past it the call ends with `pdf.limit`; `scan_buffer` and `buffer_names`
go on and take every colour space but a device name as one that does not parse. The names and the
unknown operators that a scan lists (of the latter at most 1024) count in `held`: past it `scan`
ends with `pdf.limit`, and `scan_buffer`, which returns no error, ends there and sets `broken`.
`buffer_names` takes the bytes for the distinct names that it keeps; past them it ends with
`pdf.limit`.

The search for where the coded data of a filtered inline image end also has a fixed bound of
its own for each content stream, 2^28 bytes read, inflated or decoded; it is not a field. It
ends no operation: past it, an inline image ends as one whose data have no end-of-data code,
where `/L` or `/Length` says, if an `EI` stands there, else at the first `EI`.

An edit of the annotations (`edit`, the flattening of annotations into the page) reads at most
2^24 elements of optional content arrays for their `/OC`; more gives `pdf.limit`. This is not a
field.

## `ifpdf_downsample::Limits`

Image downsampling and recompression of `pdfwrite`. A hit gives `transform.limit`.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of each page |
| `image` | defaults of `ifpdf_image::Limits` | one image: data, codec output and codec memory |
| `reachable` | 16777216 (2^24) | objects walked to find the reachable ones, per document; also, in a count of its own each, the elements of the optional content arrays read for the annotations, the values walked from hidden annotations and forms and from the pages that could not be read whole, and the drawings of the images (8 for each different matrix of an image) |
| `document` | 4294967296 (2^32) | bytes of new image data held before writing, with the colour space arrays copied into the new dictionaries, per document |

## `ifpdf_flatten::Limits`

Transparency flattening of a document conversion. It has no `Default`: the values below are those for any resolution up to 600 ppi; above, `pixels` grows as the render limit does. A hit gives `flatten.limit`.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of each page; its `decoded` also bounds the streams read for the names that annotations kept on a flattened page take from it: that many bytes for one stream, four times as many for all of them in a document (1 GiB at the default); its `held` also bounds the distinct names of each such stream |
| `walk` | 16777216 (2^24) | dictionary entries walked per document; the search for those names has a count of its own, of dictionary entries and names, where the names of a stream count again for each such page; also, in a count of its own, the elements of the optional content arrays read for the annotations, and for all content where a version below 1.5 resolves it (`version.lower`); also, in a count of its own, the elements of the `/Annots` arrays, each as 4 and again for each page that shares the array (at most 4194304 elements at the default); lowering the version counts the annotations so too, 1 more for each appearance state, and, by itself, what it writes again in the page content (`version.lower`) |
| `bytes` | 1073741824 (2^30) | bytes of compressed rasters per document; lowering the version counts so the CFF tables that replace OpenType fonts (`version.lower`) |
| `pixels` | 274877906944 (2^38) | pixels of one page raster |

## `ifpdf_font::Limits`

Font loading for text: the fonts of a page, embedded or substituted. A hit gives the `.limit` code of the operation that draws the text.

| Field | Default | Meaning |
|---|---|---|
| `freetype` | defaults of `ifpdf_freetype::Limits` | the limits of the font library |
| `cache` | 67108864 (2^26) | bytes of the face and glyph caches; a face over a substitute font counts the memory of the font library only |
| `loads` | 4194304 (2^22) | glyph requests per page |
| `sizes` | 1048576 (2^20) | changes of the character matrix of a font per page |
| `programs` | 1073741824 (2^30) | bytes of font work per page, repeats included: font programs prepared (a file of a substitute font counts its size once, and at most 128 KiB each further time), and for each decoding of a font program, a `/ToUnicode` CMap or a `CIDToGIDMap` stream, a failed one too, the data read or the output of all its filters, whichever is larger |
| `held` | 134217728 (2^27) | bytes of font data outside the caches per page: names, encodings, CID maps |
| `no_fit` | false | test switch, off: substitute width fitting stays on |
| `no_cid_table` | false | test switch, off: the CID to Unicode table stays on |

## `ifpdf_font::embed::Limits`

Embedding of fonts that the file does not embed. A hit gives `transform.embed_limit`.

| Field | Default | Meaning |
|---|---|---|
| `font` | defaults of `ifpdf_font::Limits` | font loading for each target font |
| `content` | defaults of `ifpdf_content::Limits` | the interpreter pass over the pages; its `held` is also the bytes one embedding keeps of the fonts of the document, plus 512 for each byte of its sources, at most 2147483648 (2^31) more |
| `bytes` | 67108864 (2^26) | bytes of new font programs and CID streams per document; whole programs (`Embed::whole`) over it give way to subsets for all fonts, and only subsets over it are the error |
| `keep_hmtx` | false | test switch, off: horizontal metrics are rebuilt |
| `whole_cid` | false | test switch, off: CID fonts are subset |

## `ifpdf_freetype::Limits`

The font library (FreeType) behind font loading. A hit refuses the font with a `.limit` code.

| Field | Default | Meaning |
|---|---|---|
| `memory` | 268435456 (2^28) | bytes of font-library memory per library instance |
| `program_bytes` | 67108864 (2^26) | bytes of one font program |
| `call_opcodes` | 10000000 | hinting bytecode instructions per call |
| `opcodes` | 1000000000 | hinting bytecode instructions per library instance |
| `call_outline_work` | 536870912 (2^29) | outline work per call |
| `outline_work` | 4294967296 (2^32) | outline work per library instance: what a TrueType glyph costs beside the number of its instructions. A component of a composite is 16 units, a point 1 and 1 more for every composite around it, a loop, a copy or a skip of the bytecode its length; a glyph that the hinter of FreeType works on adds n²/8 for its n points, n taken as 2000 at most |

## `ifpdf_geometry::Limits`

The painted geometry of a page (`PageGeometry::new` and its queries). A hit gives `geometry.limit` and no answer; a hit of the content limits gives `pdf.limit`.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of the page; its `items` also bounds, in a count of its own, the elements of optional content dictionaries the walk reads (`geometry.limit`) |
| `objects` | 4194304 (2^22) | painted objects of a page |
| `points` | 16777216 (2^24) | points a prepared page stores: control points of paths, clips and glyph outlines, entries of the ink and optional content lists; an ink counts 1, and 1 more for each 16 bytes of its name, in each distinct list of inks; the name of an optional content group counts 1 for each 16 bytes, once for the group; a dash array of eight numbers or more that a stroke uses counts 1 for each eight, once for each array (each run of `d` makes a new one); in a count of its own, up to the same number, the inks and the links read to unite the inks of coloured pattern cells, and 1 for each cell read |
| `flattened` | 33554432 (2^25) | points flattening makes for one `ink` call, one `edges` hit or one part of a page's box (`extent`, the device `bbox`), and the spans a clip cuts their lines into, all but the first of each segment |
| `marked` | defaults of `ifpdf_geometry::MarkedLimits` | what a page keeps under `Options::marked` |

## `ifpdf_geometry::MarkedLimits`

The marked content a page keeps under `Options::marked` (`PageGeometry::marked`): its distinct levels and the raw trees of their property lists. A hit of `levels` gives `geometry.limit` and no answer. A hit of another bound cuts the tree where it is hit (a container that does not fit is cut whole), with one `geometry.tree_cut` warning per bound naming it; the page still answers. Tags and names are not charged: each is held once per page, and they lie in the page's decoded content, which `ifpdf_content::Limits::decoded` bounds.

| Field | Default | Meaning |
|---|---|---|
| `levels` | 4194304 (2^22) | distinct marked-content levels of a page |
| `tree_nodes` | 4096 (2^12) | nodes of one property list's tree |
| `nodes` | 1048576 (2^20) | nodes of all the trees of a page |
| `bytes` | 16777216 (2^24) | bytes of the names, strings and dictionary keys of all the trees of a page |
| `depth` | 64 | levels of one tree; a container or a followed reference is a level; at most 256 |

## `ifpdf_geometry::TreeLimits`

The raw tree of a page's `/PieceInfo` (`piece_info`) or of a Form XObject's (`form_piece_info`). A hit cuts the tree where it is hit, with one `geometry.tree_cut` warning naming the bound; the call still returns. A stream over `stream` gives `geometry.stream`.

| Field | Default | Meaning |
|---|---|---|
| `nodes` | 65536 (2^16) | nodes of the tree |
| `bytes` | 4194304 (2^22) | bytes of the names and strings of the tree |
| `depth` | 64 | levels of the tree; a container or a followed reference is a level; at most 256 |
| `stream` | 16777216 (2^24) | bytes of one stream's decoded data |
| `data` | 67108864 (2^26) | bytes of decoded data per call, with the operators of forms the walk keeps; a decode that gave less than its work (a large middle of a filter chain, a failure, a stream over `stream`, one that ends in an image filter) counts its work; the object that holds the `/XObject` dictionary of a form counts once, by its items and the bytes of its names and strings, if it has more than 1,024 items or more than 64 KiB of names and strings; past the bound the forms named there are left out |
| `forms` | 1024 (2^10) | walks of forms per call, a form walked again included |
| `operators` | 16777216 (2^24) | operators of forms walked per call, a form walked again included |
| `points` | 16777216 (2^24) | flattened points per call; each path of a form and each of its rings count one more |

## `ifpdf_icc::Limits`

The colour-management engine (Little CMS) behind colour conversion. A hit refuses the profile or transform with a `.limit` code.

| Field | Default | Meaning |
|---|---|---|
| `max_profile_bytes` | 67108864 (2^26) | bytes of one ICC profile |
| `max_memory` | 268435456 (2^28) | bytes of colour-management memory per context |

A profile with a multi-process tag (`multiProcessElementsType`) that would take more than 1024
steps for one colour, or 2^(channels + 3) if that is more, is not supported, like one the library
cannot read. No key changes this bound; a tag for CMYK takes about 250 steps.

## `ifpdf_image::Limits`

Decoding of one image (JPEG, JPEG 2000, JBIG2, CCITT and the other filters). A hit gives the `.limit` code of the calling operation.

| Field | Default | Meaning |
|---|---|---|
| `image_bytes` | 1073741824 (2^30) | bytes of one image's data or decoded output |
| `codec_memory` | 1073741824 (2^30) | bytes of codec memory for one image |

A JPEG 2000 image is refused by `codec_memory` only when both hold: its decoded samples (4 bytes
each), or what the decoder holds beside them if above 512 KiB, pass `codec_memory` with the rows and
the mask the decode builds, and all its decode holds, the output too, passes `codec_memory` and
`image_bytes` together. The decoder's memory can so be larger than `codec_memory`. The need such a
refusal names is the least `codec_memory` that lets the image pass; an image with a region of
interest (RGN) may need more. The memory counted for the decoder is an upper bound: with small code
blocks that end a segment on each coding pass it can be several times what the decoder takes.
Reading the header may take 256 KiB under a smaller `codec_memory`; a refusal there names what the
tables for all declared tiles take, about 10 KB a tile for one component, also for tiles without
data; only a header made large by other segments is refused with the limit in force plus one byte.
With the default limits an A3 CMYK sheet of 8 bits at 600 ppi (7016 × 9921 samples) passes, with an
opacity channel too.

A JBIG2 image with symbol dictionaries or text regions (scanned text) decodes under a budget, as only
its data tell the size of its symbols: 4 MiB beside the memory its headers ask for, then 8 times more
at each step up to `codec_memory`; the whole step counts to the memory of the page. Data that need
more are refused by `codec_memory`. The work of such a decode counts to the image work of the page,
each step anew: up to 8 pixels for a byte of the budget and dictionary, and the pixels decoded; a
decode that passes the rest of the limit stops.

## `ifpdf_info::Limits`

The `info` report. A hit is a note `info.limit`, not an error: the report names the limit and what was left unread. The list of alternate layer configurations (`alternate_configs`) is bounded by `items` of `ifpdf_model::Limits`, with the same note; the layer tree of `/D` (`order`, `rb_groups`, `locked`) is bounded by it too, and past it none of the three is given. The output intents of the document (`output_intents`) take at most 64 MiB of records, a record counted at each reference to it; the note names how many of the last ones are not listed.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of each page |
| `ceiling.operators` | 1073741824 (2^30) | operators run, summed over the pages, per call |
| `ceiling.bytes` | 17179869184 (2^34) | bytes through the lexer, summed over the pages, per call |
| `ceiling.work` | 8589934592 (2^33) | work of the interpreter, summed over the pages, per call |
| `ceiling.decoded` | 17179869184 (2^34) | decoded stream bytes, summed over the pages, per call; the data of a JPEG 2000 image without `/ColorSpace`, read once for its colour space, count too |
| `ceiling.items` | 64000000 | items of objects read, summed over the pages, per call; the elements of an `/Annots` or `/Contents` array that is an object of its own count for each page that refers to it |
| `ceiling.glyphs` | 1073741824 (2^30) | glyphs shown, summed over the pages, per call |

What the report repeats has fixed bounds per call, each with a note `info.limit`:

- 64 MiB of texts: the values of `/Info`, the names of layers and processing steps, the colorants of
  images and the colour spaces of their masks, the names of fonts, of their CMaps and programs, the
  subtypes of annotations, the inks, components and spot functions of halftones, and the mixing
  hints. A text costs its bytes in the file and 16 more; one that does not fit is left out, and the
  note counts those of each kind: for a list, the images, the sources of hints, or the halftones on
  each page whose list is not complete. The names in the ink list (`inks`) are never left out by it.
- 1048576 (2^20) items of mixing hints: the entries of the `/MixingHints` dictionaries read and the
  names of the colour spaces that have them, a name one more for each 64 bytes, and 256 for each
  `/DotGain` function sampled.
- 67108864 (2^26) names of colour spaces and layers gone through for `Request::layer_inks`, and as
  many names of colour spaces for `Request::screening`. The note gives the page from which the list
  is not complete.

The definitions of the spot inks (`definitions` of the report) have fixed bounds of their own,
listed under `info.limit` in [codes.md](codes.md).

## `ifpdf_inks::Limits`

Conversion of spot inks to process colours. A hit gives `pdf.limit`.

| Field | Default | Meaning |
|---|---|---|
| `edit_memory` | 268435456 (2^28) | bytes of stream edits held per document (estimate), with the Type 3 glyphs taken in, the keys of the overprint pass and of direct shadings, and the copies of base colour spaces for converted Indexed and pattern spaces and images |
| `repeat_decoded` | 1073741824 (2^30) | bytes decoded again for streams edited more than once, per document; the repeated parts of `/Contents`, counted at 64 bytes each, stay within the same bound, so that empty ones count too |
| `page_work.operators` | 4294967296 (2^32) | operators run, repeats of forms included; summed over all page runs of one conversion |
| `page_work.bytes` | 68719476736 (2^36) | bytes through the lexer, repeats included; summed over all page runs of one conversion |
| `page_work.work` | 34359738368 (2^35) | work of the interpreter, in the units of `work` of `ifpdf_content::Limits`; summed over all page runs of one conversion |
| `page_work.decoded` | 68719476736 (2^36) | decoded stream bytes, each stream once for each page run; summed over all page runs of one conversion |
| `page_work.items` | 536870912 (2^29) | elements of the objects read, with those of the `/Annots` and `/Contents` arrays a page names by a reference; summed over all page runs of one conversion |
| `page_work.glyphs` | 1073741824 (2^30) | glyphs shown; summed over all page runs of one conversion |
| `overprint_census` | false | diagnostic switch, off: no overprint census |

`page_work` counts the passes of the conversion over the pages: at most two, and up to four where it
starts again without the colour step. The sums are looked at after each page, so a call ends within
the ceiling and one page more; the message names the quantity and the page. The ceilings leave room
for four passes over a variable-data job of 100,000 pages that share a form of 100 KB and show 1,000
glyphs each; a job with more pages or heavier ones can reach a ceiling. At the dearest price measured
for a unit, on one core of an Apple M5 Max (2026), the longest of them, `work`, lasts about 35
minutes; a file that uses up several adds their times. That is the price of reading the pages: what
the conversion collects for each paint comes on top and is not measured. The list of the inks, read
before these passes in the same call, has its own ceilings, `ceiling` of `ifpdf_info::Limits`.

Besides these fields, the edit plan with its walk of the document, and the conversion, each have
a fixed bound of 2^25 units of work on the names and elements of the objects they read. A
colorant name costs one unit more for each full 128 bytes of its length, so names kilobytes long
repeated many thousands of times reach the bound. The conversion also spends these units on
composing the functions of shadings (one for each link of a composition and for each full 128
bytes of its program) and on comparing colour spaces. A hit gives `pdf.limit`.

The conversion keeps at most 100,000 nested `q` in the content of one page or form, also of an
appearance that the page does not show. A hit gives `pdf.limit`. An object that `/Resources` only
name does not end the run: it is left out or stays as written (`transform.uncalled`).

The conversion of inks given in Lab, RGB or gray to CMYK builds at most 64 colour links in a
file, one for each pair of alternate space and paint setting. Past this bound, or another one
met only in CMYK, these inks stay in their alternate with `inks.convert_not_cmyk`.

## `ifpdf_jpeg::Limits`

The JPEG decoder (libjpeg-turbo). A hit gives the `.limit` code of the calling operation.

| Field | Default | Meaning |
|---|---|---|
| `max_output_bytes` | 1073741824 (2^30) | bytes of decoded output: width × height × components |
| `coefficient_memory` | 1073741824 (2^30) | bytes of the coefficient buffer of multi-scan files |
| `max_scans` | 500 | scans in one file |

## `ifpdf_jpx::Limits`

The JPEG 2000 decoder (OpenJPEG). A hit gives the `.limit` code of the calling operation.

| Field | Default | Meaning |
|---|---|---|
| `max_output_bytes` | 1073741824 (2^30) | bytes of decoded output: width × height × 4 per component |
| `max_memory` | 1073741824 (2^30) | bytes of decoder memory |
| `max_components` | 32 | components of one image |

A file whose header has more than 255 rows in a channel definition (`cdef`) or a component mapping
(`cmap`), or more than 255 colour specifications (`colr`), is malformed. No field changes this
bound.

## `ifpdf_model::Limits`

The file reader: every operation opens its input with it. A hit gives `pdf.limit`. `entries` and `chain_entries` are ceilings only: the memory of the cross-reference index is bounded by `index_bytes`, and the streams it opens by `structural`. While `by_length` is true (the default) the length of the file bounds both further, so a small file that claims millions of entries is refused before they are allocated. It bounds what the engine makes for the file too: after the length of the file is checked against `file_bytes`, the document works with the lesser of `file_bytes` and 256 MiB + the length of the file (`Store::limits` gives the value in force). A document that takes pages from others has more, never over the value given: for each source the length of its file, its decoded cross-reference and object streams (while `by_length` is true at most 64 MiB + 16 bytes for each byte of the file) and the text of its changes. A saved file may be as long as the value given. A document made by the caller (`Store::new`, `Document::new`) keeps the value given. Set `by_length` to false only for a file the user has chosen to trust: the three are then bounded by `index_bytes`, `structural` and `file_bytes` alone, so a file of a few kilobytes may take all of them. A file saved this way may exceed the bounds of an open itself and then opens only with `by_length` set to false. Counts that repeat one object do not follow `entries` above 100000: in the page tree (pages, nodes, `/Kids` references) they may reach the number of objects of the file where that is more. A save is held to the bounds of an open, also with `SaveOptions::verify` off. It is refused too when its cross-reference table would list more than 100000 numbers without an object, and more than four times both the objects of the output and the entries of the input; and `Store::add` refuses a number that a reference of the input names more than 100000 above the input's numbers, as a save with object streams does for the numbers of its own new streams. After a rebuild of the cross-reference table, and for objects the table gives offset 0, a stream may reach over the objects after it, as one that holds an uncompressed PDF does; the bytes that all such streams take past the next object are at most 4 times the file length, a fixed bound and not a field, and a stream beyond it is refused with `pdf.malformed`.

| Field | Default | Meaning |
|---|---|---|
| `file_bytes` | 2147483648 (2^31) | bytes of the input file. The rest of this row goes by the value in force for the file: while `by_length` is true at most 2^28 + the file length. It is also what the changed objects of a document may take: 64 bytes for each array item and dictionary pair with the new stream data, and, apart from that, the bytes of their strings, names and keys, which may take on top the size of the source file with its decoded cross-reference and object streams, and the same for each document transferred from; one call of `Transfer::pages` may repeat pages, annotations and long values that pages inherit up to 4 × `file_bytes` / 64 array items and dictionary pairs (16777216 for a value in force of 2^28); on the command line also what the repeated annotations, pages and form fields of a joined input, or of a page list that takes a page again, may take |
| `entries` | 8388607 | cross-reference entries in one section, and live entries of the file |
| `chain_entries` | 33554428 | cross-reference entries over all sections of the chain |
| `index_bytes` | 2147483648 (2^31) | bytes of memory reckoned for the cross-reference index at open; while `by_length` is true, one open has at most 2^27 + 64 × the file length |
| `sections` | 256 | cross-reference sections: tables and streams |
| `depth` | 64 | nesting depth of arrays and dictionaries; levels of one visibility expression (`/VE`), across its references, at most 256 |
| `items` | 1000000 | elements of one array or pairs of one dictionary; also, summed over one call of `Layers::alternates`: 1 plus the number of layers per entry of `/Configs`, the items of the objects read, and the elements of `/Order`, `/RBGroups` and `/Locked` walked or taken over from `/D` and of each `/Intent` read, one that several layers share once, with one more for every 16 bytes, or part of them, of a label, of `/Name` and of a name of `/Intent`; and, for `/D` by itself, the elements of its `/Order`, `/RBGroups` and `/Locked` with its labels counted the same way; also, summed over one call that transfers pages, the layers copied for the `/AS` entries of `/D` out of `/OCGs` arrays that are objects of their own |
| `value_items` | 1000000 | elements and pairs of one value read in full; elements of one visibility expression |
| `cache_items` | 4000000 | elements and pairs of values kept in the object cache; 0 turns the cache off. The walk and the conversion of `ifpdf-inks` each hold at most as many, beside the cache, of the objects they read by reference |
| `structural` | 1073741824 (2^30) | decoded bytes of cross-reference and object streams at open; while `by_length` is true, one open has at most 2^26 + 16 × the file length |
| `by_length` | true | whether the file length bounds `index_bytes`, `structural` and what `file_bytes` lets the engine make for the file further; set false only for a file the user has chosen to trust |
| `open_items` | 16000000 | elements and pairs read to build the document view |
| `header_window` | 1024 (2^10) | bytes from the file start within which `%PDF-` must begin |

## `ifpdf_pdfx::output_intents::IntentLimits`

The output intent writer of `-dPDFX` and `-dPDFA`. A hit gives `intents.profile`.

| Field | Default | Meaning |
|---|---|---|
| `icc_bytes` | 16777216 (2^24) | bytes of the new ICC profile |

## `ifpdf_raster::Limits`

The rasteriser: one fill or one clip area. A hit gives the `.limit` code of the calling operation.

| Field | Default | Meaning |
|---|---|---|
| `edges` | 4194304 (2^22) | edges of one fill or clip area after flattening |
| `records` | 33554432 (2^25) | scanline records of one fill or clip area |
| `work` | 18446744073709551615 | work of one fill or clip area: edges plus records, and as records an eighth of the segments of the result under a clip that is no rectangle, with the rows of a rectangle painted under it, the items and subpaths of a clip path beside the old clip, and the edges again for each further round of a search for a pixel |
| `memory` | 18446744073709551615 | bytes of the working structures of one fill or clip area |

## `ifpdf_raster::stroke::StrokeLimits`

Stroking of one path into pieces for the rasteriser. A hit gives the `.limit` code of the calling operation.

| Field | Default | Meaning |
|---|---|---|
| `segments` | 67108864 (2^26) | stroke segments after flattening and dashing, per stroke |
| `edges` | 1073741824 (2^30) | edges of stroke pieces per stroke |
| `thin_pixels` | 4294967296 (2^32) | pixels of thin segments inside the clip, per stroke (estimate; counted along the line: the up to 16 pixels across of `output_pixel` are not charged; an opaque line that `output_pixel` places on whole pixels counts here at any width) |

## `ifpdf_render::ColorLimits`

Colour conversion inside page rendering. Above 600 ppi, `ifpdf_render::ColorLimits::for_ppi` raises `function_ops` as `pixels`: a type 1 shading calls its function once per pixel, a mesh of types 4 to 7 once per painted pixel of each triangle or patch. For a mesh of types 6 and 7 this is about 985 units a pixel for one sheet of A0 at 600 ppi and 328 for three layers over it, and `pixels` holds about 4.2 × 10⁹ of its painted pixels a page, 7 such sheets. A hit gives `render.limit`.

| Field | Default | Meaning |
|---|---|---|
| `spots` | 64 | spot-colour planes with a buffer of their own, per page |
| `profile_bytes` | 67108864 (2^26) | bytes of one ICC profile, decoded |
| `icc_memory` | 268435456 (2^28) | bytes of colour-management memory per profile or transform |
| `links` | 128 | colour transforms built per page, rebuilt ones included |
| `function_ops` | 549755813888 (2^39) | function evaluation work per page, a unit being about a nanosecond: 16 for a call; 1 for an operator of type 4 (up to 32 for a dear one); of type 2, 1 for each output and 32 for the power at an `/N` other than 1; of type 0, for each interpolation node and output, 4 and 1 for each byte or bit read of the sample; of type 3, its dearest subfunction |
| `function_bytes` | 67108864 (2^26) | decoded bytes of one function or Indexed lookup table |
| `function_depth` | 32 | nesting depth of type 3 subfunctions and type 4 procedures |
| `decoded` | 268435456 (2^28) | bytes decoded by colour conversion per page |
| `cache` | 268435456 (2^28) | bytes of the colour caches (estimate) |

## `ifpdf_render::FontLimits`

Font loading inside page rendering. A hit gives `render.limit`.

| Field | Default | Meaning |
|---|---|---|
| `memory` | 268435456 (2^28) | bytes of font-library memory per page |
| `program_bytes` | 67108864 (2^26) | bytes of one font program |
| `cache` | 67108864 (2^26) | bytes of the face and glyph caches |
| `call_opcodes` | 10000000 | hinting bytecode instructions per call |
| `opcodes` | 1000000000 | hinting bytecode instructions per page |
| `call_outline_work` | 536870912 (2^29) | outline work per call |
| `outline_work` | 4294967296 (2^32) | outline work per page: components and points of TrueType glyphs, what the bytecode costs beside the number of its instructions, and the hinter of FreeType (the units of `ifpdf_freetype::Limits::outline_work`) |
| `loads` | 4194304 (2^22) | glyph requests per page |
| `sizes` | 1048576 (2^20) | changes of the character matrix of a font per page |
| `programs` | 1073741824 (2^30) | bytes of font work per page, repeats included: font programs prepared, and for each decoding of a font program, a `/ToUnicode` CMap or a `CIDToGIDMap` stream, a failed one too, the data read or the output of all its filters, whichever is larger |
| `held` | 134217728 (2^27) | bytes of font data outside the caches per page: names, encodings, CID maps |
| `no_fit` | false | test switch, off: substitute width fitting stays on |
| `no_cid_table` | false | test switch, off: the CID to Unicode table stays on |

## `ifpdf_render::Limits`

Page rendering: every raster device, preview and separation. Above 600 ppi, `ifpdf_render::Limits::for_ppi` raises the area and length limits. A hit gives `render.limit`. The largest of 176 production pages at 600 ppi stay below the defaults 2.7 times (`image_work`), 4.7 (`work`), 9.5 (`pixels`) and 3,134 times (`shade_pieces`); below those of `ifpdf_content::Limits` 226 times (`operators`) and 235 (`work`), and 29,238 times below `function_ops` of `ifpdf_render::ColorLimits`. For a JPEG 2000 image and a JBIG2 image with symbols `codec_memory` acts as told under `ifpdf_image::Limits`.

| Field | Default | Meaning |
|---|---|---|
| `memory` | 4294967296 (2^32) | bytes of render memory per page (estimate): planes, clip cache, fill structures, the marks of a pattern cell kept to repeat it (on a page without transparency, marks that do not fit are dropped and the tiles drawn one by one; where they are more than `tiles` or the rest of `work` allows, the page is refused by `memory`); for a large sheet see "In a library" above |
| `edges` | 4194304 (2^22) | edges of one fill or clip area after flattening |
| `records` | 33554432 (2^25) | scanline records of one fill or clip area |
| `pixels` | 274877906944 (2^38) | samples written per page, one per pixel for all plates, in a transparent page one for each plane. Beside its samples a span of a fill, a stroke or a glyph counts 8, a segment of a shading, a mark of the compositor other than an image's and a row of a group or a mask 64, a row begun in more than 64 nested groups 1 more for each level past them that it looks at for its backdrop, a pixel of a shading of types 1 and 4 to 7 64, a row of a shading, or a pixel of one painted column by column, that meets nothing of a region that is no rectangle 64, and a pixel under `Hue`, `Saturation`, `Color` or `Luminosity` 32 |
| `work` | 4294967296 (2^32) | drawing work per page: 1 for an edge and for a record of a fill, a stroke or a clip area, for a painted span of an image, and for each segment that a clip other than a rectangle has in the box of an image or a stencil mask beyond the first on a row; 4 for a clip built and, beside that, 1 for each item and subpath of a clip path that lies beside the clip around it and for each glyph and each outline segment read of a text clip that is empty or changes nothing; 1 for each row of a rectangle filled under a clip other than a rectangle with transparency, a blend mode or overprint; 1/8 for each segment that a fill, a stroke, a clip or the first paint of a Type 3 glyph is cut into by a clip other than a rectangle; in a window, the edges of a path again for each further round of the search for its pixels; 128 for an image or a stencil mask drawn and for the mask of an image; 64 for a shading operator and for a glyph shown; 1/16 for a sample that a skewed image examines and does not paint and for a pixel of a repeated pattern cell, and 4 for a span of it, both in every tile of the box of the painted area, in a window of less than half the page's rows, not a rough one (`Options::rough_window`), only in the rows of the tiles it shows, with 1/16 for each row of the cell and with what is read of the other tiles to find where the marks lie; 1/4 for a sample or a row that a skewed image drawn by the greatest tint (`ImageFilter::Greatest`) examines; of the `/Interpolate` filter, 1/4 for a weight of its two axes, 1/128 for a multiplication of its pass along the rows and 1/8 for one of its pass down the columns. A page whose passes each interpret it again may take four times this in all |
| `image_bytes` | 1073741824 (2^30) | bytes of one image's data or decoded output |
| `codec_memory` | 1073741824 (2^30) | bytes of codec memory for one image |
| `image_work` | 34359738368 (2^35) | bytes decoded by images per page, repeats included; for JPEG 2000 at least one per decoded sample; for JBIG2 one for each pixel of its page, regions and symbols, in each pass over the data, and before symbols are decoded a bound on their pixels; the output of every filter (before an image codec and for `/JBIG2Globals` too) and at least half of what the first one read, also where the image is then not drawn; the rows a stencil is filled up with where its data end early; and the items an array of an image (`/Decode`, a colour key `/Mask`, `/DecodeParms`, the `/Range` of its space) has over the number the standard allows, each at its size in memory |
| `image_cache` | 268435456 (2^28) | bytes of the colour cache of one image |
| `stroke_segments` | 67108864 (2^26) | stroke segments per page after flattening and dashing |
| `stroke_edges` | 1073741824 (2^30) | edges of stroke pieces per page |
| `stroke_thin_pixels` | 4294967296 (2^32) | pixels of thin stroke segments per page (estimate; counted along the line: the up to 16 pixels across of `Options::output_pixel` are not charged; an opaque line that `Options::output_pixel` places on whole pixels counts here at any width) |
| `shade_bytes` | 268435456 (2^28) | decoded bytes of shading mesh streams per page, repeats included |
| `shade_pieces` | 268435456 (2^28) | shading pieces per page: quadrilaterals, triangles, edge strips. A patch of types 6 and 7 is also divided into cells, up to 1/16 pixel off its surface, which count one for each block of 16 that comes within 2 pixels of the drawn part. A pixel far from its cells and its border, which only a patch out of all proportion has, counts the search for its colour, one for 16 steps |
| `plate_samples` | 1099511627776 (2^40) | plate samples of a page, width × height × planes, checked before the pass |
| `clip_cache` | 67108864 (2^26) | bytes of the clip-area cache |
| `tiles` | 16777216 (2^24) | tiling-pattern cells drawn per page |
| `tile_raster` | 8388608 (2^23) | bytes a pattern cell would take as a raster, and of its marks under transparency: a larger cell is drawn anew at every tile, no refusal |
| `cut_page_bytes` | 18446744073709551615 | bytes of a kept page record whose render left an object out or cut a draw to its window; a larger record is dropped as it grows and not kept, no refusal; a window that holds the whole page is not bounded |

## `ifpdf_render::SetLimits`

Values that replace those of `ifpdf_render::Limits` where a caller above the render makes them from the resolution: `ifpdf_separate::Separate::set_limits` for every page of a separation. `None` leaves the value as made; a value is taken as given, also above 600 ppi. The command line sets them with `--limit`.

| Field | Default | Meaning |
|---|---|---|
| `work` | none | `ifpdf_render::Limits::work` |
| `pixels` | none | `ifpdf_render::Limits::pixels` |
| `image_work` | none | `ifpdf_render::Limits::image_work` |
| `shade_pieces` | none | `ifpdf_render::Limits::shade_pieces` |

## `ifpdf_separate::Limits`

Separation into plates (`tiffsep` and the other separation devices). A hit gives `separate.limit`.

| Field | Default | Meaning |
|---|---|---|
| `output_bytes` | 2147483648 (2^31) | bytes of outputs written to memory, per call |
| `disk_bytes` | 1099511627776 (2^40) | bytes of outputs written to disk, per call; free space caps it too |
| `samples` | 1099511627776 (2^40) | plate samples of the requested pages, per call; the command line separates one page per call |
| `work.operators` | 1073741824 (2^30) | operators run, summed over the pages, per call |
| `work.bytes` | 68719476736 (2^36) | bytes through the lexer, summed over the pages, per call |
| `work.work` | 8589934592 (2^33) | work of the interpreter, summed over the pages, per call |
| `work.decoded` | 1073741824 (2^30) | decoded stream bytes, summed over the pages, per call |

## `ifpdf_text::Limits`

The text of a page. A hit of `glyphs`, or of a font limit, gives `text.limit` and no list; a hit of the content limits gives `pdf.limit`.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of the page; its `held` also bounds, in a count of its own, the bytes kept for the chains of streams that paint pattern cells and for the runs of a cell after its first: a cell that takes a name from the streams painting it runs once for each chain (`text.limit`) |
| `glyphs` | 4194304 (2^22) | glyphs of the list per page; a glyph with several characters of Unicode text counts once for each |
| `shown` | 4194304 (2^22) | work of the visibility test of `Options::shown` per page, in units of `ifpdf_geometry::WORK_PER_MS`; past it the glyphs not reached are `None`, with one `text.shown` warning (measured: six production pages took at most 25,661) |
| `geometry` | defaults of `ifpdf_geometry::Limits` | the geometry the visibility test of `Options::shown` stores and flattens: `objects` (also caps the test's group frames and, in a count of their own, its soft masks), `points` (the inks of its paints and their names included, as in `ifpdf_geometry::Limits`), `flattened`; its `content` is not read. A hit leaves the glyphs not reached `None`, with one `text.shown` warning naming `geometry.limit`. `points` also bounds, in a count of its own and with `shown` off too, what the inks of the runs keep (`Run::fill`, `Run::stroke`): 4 for each ink and 1 for each 16 bytes of its name, in each distinct list of inks and in the record of a pattern cell. What is read to find these inks, each colour that is not the last one again, counts in the same units apart, against 16 times `points`; there a name counts only where its bytes are read. After a hit of either `Run::paints_known` is `false` for the runs left, for the runs in pattern cells and for the parts painted with a coloured pattern, with one `text.paints` warning |

## `ifpdf_text_paths::Limits`

Turning text into outlines. A hit gives `transform.limit`. Two bounds are fixed and are not
fields. Comparing the outlines that repeated runs of a content stream need, and measuring those
of the text that a Type 3 glyph shows, stop together at 2^31 pieces, segments and points per
document (`transform.limit`, `comparisons`). The same bound, per document, also covers the
names looked up for the glyph forms, and the entries passed and the items compared in the
search for the name of a Type 3 font that is written directly in a dictionary. Comparing glyph
boxes under transparency at `/TK true` stops at 2^24 pairs in one text object and 2^30 in a
document, and the conversion is then refused with `transform.text_not_ready`; with a list
(`RunOptions::only`) the items of that text object are left with that code instead. With a
list, a page whose run hits a limit of the interpreter (`content`) likewise leaves the items
that it reaches, and the run goes on.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of each page |
| `fonts` | defaults of `ifpdf_font::Limits` | font loading |
| `forms` | 1048576 (2^20) | glyph forms created per document |
| `segments` | 16777216 (2^24) | segments and points of all glyph outlines per document |
| `bytes` | 1073741824 (2^30) | bytes of new streams and replacements per document, with the `/FontMatrix` that each form of a Type 3 glyph takes over (an estimate, 64 bytes an item and the digits of reals); in a count of their own, also the bytes decoded of streams that no page runs, read to see whether they show text. Past it for these the run goes on and their fonts stay, with the warning `transform.text_fonts_remain`, and for an appearance `transform.text_kept` |
| `memory` | 1073741824 (2^30) | bytes of memory of the conversion (estimate): what is collected from the pages, the names of the pages that the names of the glyph forms must avoid, the direct `/Resources` of Type 3 fonts and, for each stream, the pages that run it |
| `holders` | 16777216 (2^24) | objects walked over the input holders, per document |
| `reachable` | 16777216 (2^24) | objects walked after the edit, per document; in counts of their own, also those walked before it with `RunOptions::keep_unreachable`, and, with a list (`RunOptions::only`), the objects and values reached from the pages whose run fails |

## `ifpdf_transform::Limits`

Document conversion (`pdfwrite` and its colour, ink and transparency steps). A hit gives `pdf.limit`.
A run over a list of chosen objects (`run_with` with `RunOptions::only`) counts to the same limits: to `memory` also what it keeps for the items, to `work` also the values it goes over from a page whose run fails, the entries of the resource dictionaries where it looks for other users and for free names, and each conversion of an inline image or a mesh.

The conversion and the black paint keep at most 100,000 nested `q` in the content of one page or
form, also of an appearance that the page does not show. A hit gives `pdf.limit`. In an object that
`/Resources` only name it ends the black paint alone: the conversion leaves the object out or as
written (`transform.uncalled`).

| Field | Default | Meaning |
|---|---|---|
| `work` | 4294967296 (2^32) | operators and events of the pass over all streams, per document; a stream read outside the run of the pages also counts one for each 64 encoded and one for each 64 decoded bytes; telling apart the results of tint functions that several rendering intents need counts one for each byte of their samples; comparing the samples of converted tint functions to find equal ones counts one for each 64 bytes; comparing tint functions, tables and colour spaces to find equal ones counts what the comparison goes through; the decoding of streams by the black paint counts as that of the conversion, and an inline image counts one for each 64 bytes that each of its filters gives; what is read of the three `/Default*` colour spaces, of functions, of JPEG 2000 codestreams and of the profiles that come from these counts one for each 64 bytes, and each state of an appearance and each item of an `/OutputIntents` array one; what no page shows is converted within half of the work that is left, and a pass that such an object ends in a refusal is made again without it and does not count; that half holds for all such passes of a run together |
| `memory` | 1073741824 (2^30) | bytes of new streams and objects written, per document; before that the conversion counts against it what it keeps, at its size in memory: a record for each operator that sets a colour, for each painting and each place where an object is used, the converted tables and functions, the colour profiles of JPEG 2000 images without `/ColorSpace`, each once, the cells of meshes, before and after a split, the dictionaries of shadings and patterns that are written anew, the states of appearances and the texts of messages; each pass over the document begins from zero, and the black paint has a count of its own; the functions read are held apart from it, within `decoded` of `ifpdf_color::Limits` |
| `depth` | 64 | nesting depth of forms |
| `color` | defaults of `ifpdf_color::Limits` | colour conversion |
| `flatten` | none | transparency flattening; none: the values for the render resolution |
| `inks` | none | spot-to-process conversion; none: its defaults |
| `mesh_rounds` | 6 | split rounds of a mesh shading without a function; each splits every cell into four |
| `threads` | 1 | threads of the conversion, the calling one among them; the output does not depend on it |

<!-- limits: end -->
