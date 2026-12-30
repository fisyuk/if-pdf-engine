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
price of usual functions and up to about fifty at that of the dearest. A shorter deadline is
the caller's, by the cancel flag of the library or a timeout.

## On the command line

The command line uses the defaults below, with two exceptions. The memory limit of page
rendering is ¾ of physical memory, or of the cgroup memory limit on Linux when it is
lower, unless `--memory=<size>` sets it (see [cli-help.txt](cli-help.txt)). Above 600 ppi, the render limits on the area and the
length of what is drawn grow with the resolution. On RGB, gray, CMYK and separation devices a
page that needs several passes by the memory limit is interpreted once: the later passes are
served from the first pass's record. In two cases every pass interprets the page again, so its
work counts once per pass and a heavy page can hit a work limit such as `decoded` in the middle
of the raster: when the memory limit is too low for a record beside the passes (for a large
sheet, `--memory` under about 3.0 to 3.5 GiB, the default of a machine with 4 GiB included), and
when the record does not fit. A larger `--memory` helps in both.

On RGB and gray devices only, the pass budget `-dBufferSpace=N` or `-dBandBufferSpace=N` (which
wins when both are given) splits a larger page into passes of N bytes, at least 256 MiB, and a
page whose output bitmap is at most `-dMaxBitmap=N` bytes renders in one pass. The pixels do not
depend on them, except that a page near a work limit may be drawn at a smaller k.

```sh
ifpdf -q --memory=512MiB -sDEVICE=tiffsep -r150 -o plates%d.tif input.pdf
```

Lowering the PDF version (`-dCompatibilityLevel`, `-dPDFX`) limits the images it converts
in one document: 34359738368 (2^35) bytes of decoded samples, counting for each image
what exceeds 1024 times its stored size. A hit stops the run with `version.lower`; the
message names the limit `image_work`.

The device `bbox` reads a page under the defaults of `ifpdf_geometry::Limits`, and the box of
one page may take 2147483648 (2^31) units of `ifpdf_geometry::WORK_PER_MS`, about 20 seconds
of work. No key changes this. A hit stops the run with `geometry.limit` and exit 1; the
message names "the work of a page's box".

The output intent profiles that a PDF/X file is drawn through without `-dUsePDFX3Profile`
share 67108864 (2^26) bytes of decoded data in one file. No key changes this. A profile beyond
that is not an error: the built-in profile serves, with the warning `pdf.output_intent`. The
same holds on `jpegcmyk` for a profile over 16707345 bytes, the most a JPEG file can embed (255
chunks of 65519 bytes; ICC.1:2010, B.4), unless `-sOutputICCProfile` names another one.

## In a library

Each operation takes a `Limits` value of its crate. `Limits::default()` gives the values
below; change a field on the value it returns. Some of these types are
`#[non_exhaustive]`, so struct update syntax does not compile outside their crate:

```rust,ignore
let mut limits = ifpdf_render::Limits::default();
limits.memory = 1 << 30;
```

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
| `items` | 4000000 | items of objects read in full per run |
| `decoded` | 268435456 (2^28) | decoded stream bytes per run, each stream once |
| `segments` | 1048576 (2^20) | path segments in open paths and clipping chains per run |
| `depth` | 1024 (2^10) | nesting depth of graphics regions: forms, patterns, glyphs |
| `saves` | 100000 | depth of `q` over all streams |
| `marks` | 100000 | depth of `BMC` and `BDC` marked content |
| `operands` | defaults of `ifpdf_model::Limits` | limits of operand values, those of the file reader |
| `bytes` | 17179869184 (2^34) | bytes through the lexer per run, repeats and inline image data included |
| `work` | 2147483648 (2^31) | work of the interpreter per run, a unit being about the price of a number: 1 for a token and for each element inside an array or a dictionary, 1 more for a name or a string that is an operand, 3 more for an operator, 32 for an inline image and for a form, a pattern cell, a glyph procedure, an annotation appearance or a soft mask group entered, 4 for a warning; what a failed or a repeated reading of an operand costs counts too |
| `glyphs` | 268435456 (2^28) | glyphs shown per run, hidden and repeated ones included |
| `warnings` | 4096 (2^12) | distinct warnings and repairs kept; beyond it, one count per code |
| `held` | 268435456 (2^28) | bytes the run holds for file data: resources and parsed caches (estimate); also what one content edit call keeps for its pages: plans, resource names, lists of streams |
| `tiles` | 16777216 (2^24) | tiling-pattern cells run per page |

## `ifpdf_downsample::Limits`

Image downsampling and recompression of `pdfwrite`. A hit gives `transform.limit`.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of each page |
| `image` | defaults of `ifpdf_image::Limits` | one image: data, codec output and codec memory |
| `reachable` | 16777216 (2^24) | objects walked to find the reachable ones, per document |
| `document` | 4294967296 (2^32) | bytes of new image data held before writing, per document |

## `ifpdf_flatten::Limits`

Transparency flattening of a document conversion. It has no `Default`: the values below are those for any resolution up to 600 ppi; above, `pixels` grows as the render limit does. A hit gives `flatten.limit`.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of each page |
| `walk` | 16777216 (2^24) | dictionary entries walked per document |
| `bytes` | 1073741824 (2^30) | bytes of compressed rasters per document |
| `pixels` | 274877906944 (2^38) | pixels of one page raster |

## `ifpdf_font::Limits`

Font loading for text: the fonts of a page, embedded or substituted. A hit gives the `.limit` code of the operation that draws the text.

| Field | Default | Meaning |
|---|---|---|
| `freetype` | defaults of `ifpdf_freetype::Limits` | the limits of the font library |
| `cache` | 67108864 (2^26) | bytes of the face and glyph caches; a face over a substitute font counts the memory of the font library only |
| `loads` | 4194304 (2^22) | glyph requests per page |
| `sizes` | 65536 (2^16) | changes of the pair (font, character matrix) per page |
| `programs` | 1073741824 (2^30) | bytes of font work per page, repeats included: font programs prepared (a file of a substitute font counts its size once, and at most 128 KiB each further time), and for each decoding of a font program, a `/ToUnicode` CMap or a `CIDToGIDMap` stream, a failed one too, the data read or the output of all its filters, whichever is larger |
| `held` | 134217728 (2^27) | bytes of font data outside the caches per page: names, encodings, CID maps |
| `no_fit` | false | test switch, off: substitute width fitting stays on |
| `no_cid_table` | false | test switch, off: the CID to Unicode table stays on |

## `ifpdf_font::embed::Limits`

Embedding of fonts that the file does not embed. A hit gives `transform.embed_limit`.

| Field | Default | Meaning |
|---|---|---|
| `font` | defaults of `ifpdf_font::Limits` | font loading for each target font |
| `content` | defaults of `ifpdf_content::Limits` | the interpreter pass over the pages |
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
| `points` | 16777216 (2^24) | points a prepared page stores: control points of paths, clips and glyph outlines, entries of the ink and optional content lists |
| `flattened` | 33554432 (2^25) | points flattening makes for one `ink` call or one `edges` hit |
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
| `data` | 67108864 (2^26) | bytes of decoded data per call, with the operators of forms the walk keeps |
| `forms` | 1024 (2^10) | walks of forms per call, a form walked again included |
| `operators` | 16777216 (2^24) | operators of forms walked per call, a form walked again included |
| `points` | 16777216 (2^24) | flattened points per call; each path of a form and each of its rings count one more |

## `ifpdf_icc::Limits`

The colour-management engine (Little CMS) behind colour conversion. A hit refuses the profile or transform with a `.limit` code.

| Field | Default | Meaning |
|---|---|---|
| `max_profile_bytes` | 67108864 (2^26) | bytes of one ICC profile |
| `max_memory` | 268435456 (2^28) | bytes of colour-management memory per context |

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
refusal names is the least `codec_memory` that lets the image pass; only an image with code blocks
or precincts smaller than 64 × 64 can need more, and is then refused again in the decode. Reading
the header may take 256 KiB under a smaller `codec_memory`; a refusal there names only the limit in
force plus one byte, not what the header needs, so raise `codec_memory` by a larger step. With the
default limits an A3 CMYK sheet of 8 bits at 600 ppi (7016 × 9921 samples) passes, with an opacity
channel too.

A JBIG2 image with symbol dictionaries or text regions (scanned text) decodes under a budget, as only
its data tell the size of its symbols: 4 MiB beside the memory its headers ask for, then 8 times more
at each step up to `codec_memory`; the whole step counts to the memory of the page. Data that need
more are refused by `codec_memory`. The work of such a decode counts to the image work of the page,
each step anew: up to 8 pixels for a byte of the budget and dictionary, and the pixels decoded; a
decode that passes the rest of the limit stops.

## `ifpdf_info::Limits`

The `info` report. A hit is a note `info.limit`, not an error: the report names the limit and what was left unread. The list of alternate layer configurations (`alternate_configs`) is bounded by `items` and `file_bytes` of `ifpdf_model::Limits`, with the same note.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of each page |
| `ceiling.operators` | 1073741824 (2^30) | operators run, summed over the pages, per call |
| `ceiling.bytes` | 17179869184 (2^34) | bytes through the lexer, summed over the pages, per call |
| `ceiling.work` | 8589934592 (2^33) | work of the interpreter, summed over the pages, per call |
| `ceiling.decoded` | 17179869184 (2^34) | decoded stream bytes, summed over the pages, per call; the data of a JPEG 2000 image without `/ColorSpace`, read once for its colour space, count too |
| `ceiling.items` | 64000000 | items of objects read, summed over the pages, per call |
| `ceiling.glyphs` | 1073741824 (2^30) | glyphs shown, summed over the pages, per call |

The definitions of the spot inks (`definitions` of the report) have fixed bounds of their own,
listed under `info.limit` in [codes.md](codes.md).

## `ifpdf_inks::Limits`

Conversion of spot inks to process colours. A hit gives `pdf.limit`.

| Field | Default | Meaning |
|---|---|---|
| `edit_memory` | 268435456 (2^28) | bytes of stream edits held per document (estimate) |
| `repeat_decoded` | 1073741824 (2^30) | bytes decoded again for streams edited more than once, per document |
| `overprint_census` | false | diagnostic switch, off: no overprint census |

Besides these fields, the edit plan with its walk of the document, and the conversion, each have
a fixed bound of 2^25 units of work on the names and elements of the objects they read. A
colorant name costs one unit more for each full 128 bytes of its length, so names kilobytes long
repeated many thousands of times reach the bound. A hit gives `pdf.limit`.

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

## `ifpdf_model::Limits`

The file reader: every operation opens its input with it. A hit gives `pdf.limit`. `entries` and `chain_entries` are ceilings only: the memory of the cross-reference index is bounded by `index_bytes`, and the streams it opens by `structural`. While `by_length` is true (the default) the length of the file bounds both further, so a small file that claims millions of entries is refused before they are allocated. Set it to false only for a file the user has chosen to trust: these two are then bounded by `index_bytes` and `structural` alone, so a file of a few kilobytes may take all of them. A file saved this way may exceed the two bounds itself and then opens only with `by_length` set to false. Counts that repeat one object do not follow `entries` above 100000: in the page tree (pages, nodes, `/Kids` references) they may reach the number of objects of the file where that is more. A save is held to the bounds of an open, also with `SaveOptions::verify` off. It is refused too when its cross-reference table would list more than 100000 numbers without an object, and more than four times both the objects of the output and the entries of the input; and `Store::add` refuses a number that a reference of the input names more than 100000 above the input's numbers, as a save with object streams does for the numbers of its own new streams. After a rebuild of the cross-reference table, and for objects the table gives offset 0, a stream may reach over the objects after it, as one that holds an uncompressed PDF does; the bytes that all such streams take past the next object are at most 4 times the file length, a fixed bound and not a field, and a stream beyond it is refused with `pdf.malformed`.

| Field | Default | Meaning |
|---|---|---|
| `file_bytes` | 268435456 (2^28) | bytes of the input file; also the bytes of the names and labels of the `/Configs` entries, summed over one call of `Layers::alternates`; also what the changed objects of a document may take: 64 bytes for each array item and dictionary pair with the new stream data, and, apart from that, the bytes of their strings, names and keys, which may take on top the size of the source file with its decoded cross-reference and object streams, and the same for each document transferred from; one call of `Transfer::pages` may repeat pages, annotations and long values that pages inherit up to 4 × `file_bytes` / 64 array items and dictionary pairs (16777216 at the default); on the command line also what the repeated annotations, pages and form fields of a joined input may take |
| `entries` | 8388607 | cross-reference entries in one section, and live entries of the file |
| `chain_entries` | 33554428 | cross-reference entries over all sections of the chain |
| `index_bytes` | 2147483648 (2^31) | bytes of memory reckoned for the cross-reference index at open; while `by_length` is true, one open has at most 2^27 + 64 × the file length |
| `sections` | 256 | cross-reference sections: tables and streams |
| `depth` | 64 | nesting depth of arrays and dictionaries; levels of one visibility expression (`/VE`), across its references, at most 256 |
| `items` | 1000000 | elements of one array or pairs of one dictionary; also, summed over one call of `Layers::alternates`: 1 plus the number of layers per entry of `/Configs`, the items of the objects read, and the elements of `/Order`, `/RBGroups` and `/Locked` walked or taken over from `/D` |
| `value_items` | 1000000 | elements and pairs of one value read in full; elements of one visibility expression |
| `cache_items` | 4000000 | elements and pairs of values kept in the object cache; 0 turns the cache off. The walk and the conversion of `ifpdf-inks` each hold at most as many, beside the cache, of the objects they read by reference |
| `structural` | 1073741824 (2^30) | decoded bytes of cross-reference and object streams at open; while `by_length` is true, one open has at most 2^26 + 16 × the file length |
| `by_length` | true | whether the file length bounds `index_bytes` and `structural` further; set false only for a file the user has chosen to trust |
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
| `work` | 18446744073709551615 | work of one fill or clip area: edges plus records |
| `memory` | 18446744073709551615 | bytes of the working structures of one fill or clip area |

## `ifpdf_raster::stroke::StrokeLimits`

Stroking of one path into pieces for the rasteriser. A hit gives the `.limit` code of the calling operation.

| Field | Default | Meaning |
|---|---|---|
| `segments` | 67108864 (2^26) | stroke segments after flattening and dashing, per stroke |
| `edges` | 1073741824 (2^30) | edges of stroke pieces per stroke |
| `thin_pixels` | 4294967296 (2^32) | pixels of thin segments inside the clip, per stroke (estimate; counted along the line: the up to 16 pixels across of `output_pixel` are not charged; an opaque line that `output_pixel` places on whole pixels counts here at any width) |

## `ifpdf_render::ColorLimits`

Colour conversion inside page rendering. Above 600 ppi, `ifpdf_render::ColorLimits::for_ppi` raises `function_ops` as `pixels`: a type 1 shading calls its function once per pixel, a mesh of types 4 and 5 once per painted pixel of each triangle. A hit gives `render.limit`.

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
| `sizes` | 65536 (2^16) | changes of the pair (font, character matrix) per page |
| `programs` | 1073741824 (2^30) | bytes of font work per page, repeats included: font programs prepared, and for each decoding of a font program, a `/ToUnicode` CMap or a `CIDToGIDMap` stream, a failed one too, the data read or the output of all its filters, whichever is larger |
| `held` | 134217728 (2^27) | bytes of font data outside the caches per page: names, encodings, CID maps |
| `no_fit` | false | test switch, off: substitute width fitting stays on |
| `no_cid_table` | false | test switch, off: the CID to Unicode table stays on |

## `ifpdf_render::Limits`

Page rendering: every raster device, preview and separation. Above 600 ppi, `ifpdf_render::Limits::for_ppi` raises the area and length limits. A hit gives `render.limit`. For a JPEG 2000 image and a JBIG2 image with symbols `codec_memory` acts as told under `ifpdf_image::Limits`.

| Field | Default | Meaning |
|---|---|---|
| `memory` | 4294967296 (2^32) | bytes of render memory per page (estimate): planes, clip cache, fill structures |
| `edges` | 4194304 (2^22) | edges of one fill or clip area after flattening |
| `records` | 33554432 (2^25) | scanline records of one fill or clip area |
| `pixels` | 274877906944 (2^38) | samples written per page, one per pixel for all plates |
| `work` | 17179869184 (2^34) | fill work per page: edges plus records of all fills and clip areas |
| `image_bytes` | 1073741824 (2^30) | bytes of one image's data or decoded output |
| `codec_memory` | 1073741824 (2^30) | bytes of codec memory for one image |
| `image_work` | 34359738368 (2^35) | bytes decoded by images per page, repeats included; for JPEG 2000 at least one per decoded sample; for JBIG2 one for each pixel of its page, regions and symbols, in each pass over the data, and before symbols are decoded a bound on their pixels; the output of every filter (before an image codec and for `/JBIG2Globals` too) and at least half of what the first one read, also where the image is then not drawn |
| `image_cache` | 268435456 (2^28) | bytes of the colour cache of one image |
| `stroke_segments` | 67108864 (2^26) | stroke segments per page after flattening and dashing |
| `stroke_edges` | 1073741824 (2^30) | edges of stroke pieces per page |
| `stroke_thin_pixels` | 4294967296 (2^32) | pixels of thin stroke segments per page (estimate; counted along the line: the up to 16 pixels across of `Options::output_pixel` are not charged; an opaque line that `Options::output_pixel` places on whole pixels counts here at any width) |
| `shade_bytes` | 268435456 (2^28) | decoded bytes of shading mesh streams per page, repeats included |
| `shade_pieces` | 268435456 (2^28) | shading pieces per page: quadrilaterals, triangles, edge strips |
| `plate_samples` | 1099511627776 (2^40) | plate samples of a page, width × height × planes, checked before the pass |
| `clip_cache` | 67108864 (2^26) | bytes of the clip-area cache |
| `tiles` | 16777216 (2^24) | tiling-pattern cells drawn per page |
| `tile_raster` | 8388608 (2^23) | bytes a pattern cell would take as a raster, and of its marks under transparency: a larger cell is drawn anew at every tile, no refusal |
| `cut_page_bytes` | 18446744073709551615 | bytes of a kept page record whose render left an object out or cut a draw to its window; a larger record is dropped as it grows and not kept, no refusal; a window that holds the whole page is not bounded |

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
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of the page |
| `glyphs` | 4194304 (2^22) | glyphs of the list per page; a glyph with several characters of Unicode text counts once for each |
| `shown` | 4194304 (2^22) | work of the visibility test of `Options::shown` per page, in units of `ifpdf_geometry::WORK_PER_MS`; past it the glyphs not reached are `None`, with one `text.shown` warning (measured: six production pages took at most 25,661) |
| `geometry` | defaults of `ifpdf_geometry::Limits` | the geometry the visibility test of `Options::shown` stores and flattens: `objects` (also caps the test's group frames), `points`, `flattened`; its `content` is not read. A hit leaves the glyphs not reached `None`, with one `text.shown` warning naming `geometry.limit`. `points` also bounds, in a count of its own and with `shown` off too, what the inks of the runs keep (`Run::fill`, `Run::stroke`): 4 for each ink and 1 for each 16 bytes of its name, in each distinct list of inks and in the record of a pattern cell. What is read to find these inks, each colour that is not the last one again, counts in the same units apart, against 16 times `points`. After a hit of either `Run::paints_known` is `false` for the runs left, for the runs in pattern cells and for the parts painted with a coloured pattern, with one `text.paints` warning |

## `ifpdf_text_paths::Limits`

Turning text into outlines. A hit gives `transform.limit`. Two bounds are fixed and are not
fields. Comparing the outlines that repeated runs of a content stream need stops at 2^31
pieces and points per document (`transform.limit`, `comparisons`). Comparing glyph boxes under transparency at
`/TK true` stops at 2^24 pairs in one text object and 2^30 in a document, and the conversion
is then refused with `transform.text_not_ready`.

| Field | Default | Meaning |
|---|---|---|
| `content` | defaults of `ifpdf_content::Limits` | the interpreter run of each page |
| `fonts` | defaults of `ifpdf_font::Limits` | font loading |
| `forms` | 1048576 (2^20) | glyph forms created per document |
| `segments` | 16777216 (2^24) | segments and points of all glyph outlines per document |
| `bytes` | 1073741824 (2^30) | bytes of new streams and replacements per document |
| `memory` | 1073741824 (2^30) | bytes of memory while collecting (estimate) |
| `holders` | 16777216 (2^24) | objects walked over the input holders, per document |
| `reachable` | 16777216 (2^24) | objects walked after the edit, per document |

## `ifpdf_transform::Limits`

Document conversion (`pdfwrite` and its colour, ink and transparency steps). A hit gives `pdf.limit`.

| Field | Default | Meaning |
|---|---|---|
| `work` | 4294967296 (2^32) | operators and events of the pass over all streams, per document; a stream read outside the run of the pages also counts one for each 64 encoded and one for each 64 decoded bytes; telling apart the results of tint functions that several rendering intents need counts one for each byte of their samples; comparing the samples of converted tint functions to find equal ones counts one for each 64 bytes; what no page shows is converted within half of the work that is left, and a pass that such an object ends in a refusal is made again without it and does not count; that half holds for all such passes of a run together |
| `memory` | 1073741824 (2^30) | bytes of new streams and objects written, per document; the pass counts against it what it keeps for them before that: the converted tables and functions, each `cs` or `CS` through a resource name with its values and paintings, and the colour profiles of JPEG 2000 images without `/ColorSpace`, each once |
| `depth` | 64 | nesting depth of forms |
| `color` | defaults of `ifpdf_color::Limits` | colour conversion |
| `flatten` | none | transparency flattening; none: the values for the render resolution |
| `inks` | none | spot-to-process conversion; none: its defaults |
| `mesh_rounds` | 6 | split rounds of a mesh shading without a function; each splits every cell into four |
| `threads` | 1 | threads of the conversion, the calling one among them; the output does not depend on it |

<!-- limits: end -->
