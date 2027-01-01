# Objects a page leaves out

A page the engine draws may still leave out an object the file asks to paint, because its data is
broken or the standard forbids it. Such a page is drawn with the rest of its content and carries one
record per object left out, so that a viewer can mark the page and list what is missing, where and
why. A page the engine refuses has no records: the refusal is the error.

## What a record is

An object is a path painting operator (`f`, `F`, `f*`, `S`, `s`, `B`, `B*`, `b`, `b*`), a text show
(`Tj`, `TJ`, `'`, `"`), `Do`, an inline image, `sh`, an annotation or a whole content stream (ISO
32000-2 8.2, Figure 9). A record is one occurrence of an object the engine leaves out, wholly or in
part, on a page it draws: every execution in the page, in a form, in a soft mask group or in an
annotation appearance counts. Inside a tiling pattern cell or a Type 3 glyph procedure the
occurrence is the outer paint that uses the pattern or shows the glyph, once per outer paint and
inner object, however many tiles or glyphs it draws.

These are not records:

- what the standard itself makes empty: hidden optional content, a form or appearance whose
  `/BBox` has no area (a `Do` of such a form has a [note](noted.md)), a Separation `/None`, an
  appearance the standard leaves empty, a path that is not painted, but for a path with segments that
  is open where its content stream ends and no `W` or `W*` waits (`truncated`);
- what the engine draws otherwise: a state operator skipped, a colour read another way, an object
  drawn as its allowed twin, a substituted font; where that repairs a violation of the standard, the
  object has a record of [its own set](repaired.md);
- what the options leave out: layers switched off, images removed by the image filter, annotations
  switched off, [paints left out by name](embedding.md#paints-left-out-by-name), and soft masks,
  constant alpha and blend modes on a device without a compositor (16 bits per sample). What the
  draft option leaves out is the exception: it is a record with the reason `draft`.

A soft mask that is not applied while the objects under it are drawn is one record, kind `Form`,
reason `mask_dropped`, born at the first object drawn under it; an image drawn without its own
`/Mask` or `/SMask` is one record of that image with the same reason.

A record holds:

| Field | Meaning |
|---|---|
| `kind` | the object: `Fill`, `Stroke`, `FillStroke`, `Text`, `Image`, `InlineImage`, `Form`, `Shading`, `Annotation`, `Stream`, `XObject` (a `Do` whose XObject is missing or of an unknown type) |
| `reason` | an id of the table below |
| `clause` | the clause of ISO 32000-2 that names the defect, where one does |
| `code`, `text` | the code and text of the warning born with the record, byte for byte |
| `bounds` | the object's box in the page's default user space (unrotated, before clipping), or none where unknown; a stroke's box is widened by half its line width; `sh` takes the box of the current clip and its `/BBox`; a text show takes the box of its glyphs by the font's `/FontBBox`, of the first 65 536 where it has more (of its first glyph in `Tr` 2 and 6 with a tiling pattern), none where a font other than Type 3 has no font descriptor; a Type 3 show, with what its glyph procedures hold, takes the box of one glyph, the first of the show that gave the record; inside a pattern cell, the box of the outer paint |
| `object` | the XObject, annotation, shading, pattern or font number, where there is one |
| `stream`, `offset` | the content stream holding the operator and the operator's offset in its decoded data |
| `whole` | the object is left out wholly (`true`) or in part (`false`) |

## Reasons

Each id names the defect in the file or the engine's cause and keeps its meaning whatever the
warning texts say. A viewer keys its own texts on the id.

| Reason | Meaning |
|---|---|
| `operands` | The operator's operands are missing or of the wrong type. |
| `unparsed` | An operand of the operator does not parse. |
| `misplaced` | The operator stands where the content syntax does not allow it: a show outside a text object, a path segment without a current point. |
| `font` | The text has no usable font. |
| `font_missing` | The non-embedded font is missing from the environment. |
| `resource_missing` | A named resource is not in the resources in scope. |
| `resource_kind` | An object is not of the type its place requires. |
| `external_file` | The stream's data is in an external file that is not available, or its `/F` names no file; for an image, also the stream of its `/Mask` or `/SMask`. |
| `form` | The form XObject cannot be drawn: no object number, no usable bounding box, or a dictionary that does not define a form. |
| `form_loop` | A form, a pattern cell or a glyph procedure runs inside itself. |
| `group` | A transparency group's colour space is not one a group may have (ISO 32000-2 11.6.6). |
| `image_dict` | The image dictionary holds a key or value the standard forbids or that does not define an image. |
| `image_data` | The image data does not decode, wholly or in part. |
| `mask_dropped` | A soft mask or an image's own mask is not applied while its object is drawn. |
| `colour` | The colour or colour space is one the standard forbids or leaves undefined. |
| `shading` | The shading is one the standard forbids or leaves undefined. |
| `place` | The object stands where the standard does not allow it, such as a sampled image or a shading in a d1 glyph or in a cell of an uncoloured tiling pattern. |
| `annotation_rect` | The annotation's /Rect is not four numbers. |
| `annotation_appearance` | The annotation's appearance cannot be drawn. |
| `matrix` | The transformation matrix leaves the stroke outside the range the device can compute. |
| `cut` | The content ends at a fault under the stop-on-error reading; what follows is not drawn. |
| `draft` | The draft option leaves out a kind the engine does not draw exactly. |
| `unmodelled` | The standard allows the object; the engine does not draw its kind yet. |
| `limit` | A limit of the engine leaves the object out. |
| `stream_data` | A content stream's data does not decode in full; the rest of its content is not drawn. |
| `truncated` | The content stream ends early: inside an operand, an operator, a path or an inline image, or its compressed data ends before its last block; what followed is lost. |
| `pattern` | The tiling pattern cannot run its cell: no object number, a zero step, or a bounding box or matrix that is not numbers. |

## Which records mean a loss

`is_loss(reason)`, exported beside `REASONS`, says whether a record means that content of the file is
lost or cannot be read. It is `false` for `font_missing`, `matrix`, `cut`, `draft`, `unmodelled` and
`limit`, where the environment, the device, an option or the engine leaves the object out, and `true`
for every other reason. It holds for the records of the list and for the counts of `more`. The
[file report](embedding.md#lost-content) tells of loss without a render, by the note
`info.content_lost`.

A content stream that ends early gives a record of kind `Stream` (`InlineImage` where it ends inside
one), left out in part, at the place where the operand, the operator or the path is left; a stream
that leaves both operands and an open path gives two. Compressed data without its last block gives
its record at every entry of the stream: at the start of the page, at each `Do`, at the paint of a
cell or a glyph; cut inside an operand too, such a stream gives two. Data shorter than the 2-byte
header of the compressed format holds nothing that could be cut: no record. An inline image without a filter, and without
an `/L` or `/Length` that holds, whose `EI` comes before the end of its W·H bytes is `image_data`:
the operators after the `EI` are read as its samples and are lost. A limit: where the samples are all
there, hold the letters `EI` between white-space by chance and no `EI` follows them, the record is
given though nothing is lost.

Hidden optional content gives no record, with one exception. In a hidden section that the content
stream itself opened, what is missing after an early end, or what such an inline image takes for
samples, may have held the `EMC` of the section and visible content after it: these two give their
records there too. A form that is cut inside a hidden section of the stream that calls it gives none.

Two losses leave no record. A stream cut exactly between two operators, or inside an operator so that
another operator is left (`sc` of `scn`), looks like a whole one, and an operator cut at the end of a
`/Contents` part that is not the last one is only an unknown operator; only where the compressed data
ends before the last block is the cut seen. And an image whose data are short but whose end is found
is painted, with its missing samples completed: it has a record of
[the set of repairs](repaired.md), reason `image_data`. Where such an image is inline and has no
filter, the file report gives its page `info.content_lost`.

## The limit

A page keeps its first 1024 records in the order they were found; past that, the records are
counted by reason (`more`). An empty set takes no memory.

## The contract

For one document and page the set of records (the list and the counts) is the same along these
axes only: the resolution, the preview's k, threads, bands, passes and pass bytes, and the kept
store (a served render equals the fresh render of the same call). Four exceptions:

1. `matrix` is decided on the device's own matrix: it is the one reason whose presence follows the
   resolution.
2. Records with the reason `draft` may follow the resolution inside a pattern cell drawn without
   device tiles and inside a Type 3 glyph, by its device size.
3. Inside the appearance of a `Watermark` annotation with a valid `/FixedPrint`, bounds follow the
   target media and may differ by rounding across resolutions.
4. A pattern cell the device runs for no tile converts no colour: a colour the converter refuses
   inside it gives a record only where the resolution or the window give the cell a tile.

A window is not one of these axes: a render with `Options::window` set reports on what it
processes. That is the census of the whole page, which every render makes, and the page's objects
less those the window culls: an object whose device box, cut by the box of its clip, misses the
window's area widened by a small margin is in most cases not drawn, and the records it would
give (omission records, warnings, repairs, notes, a refusal) do not arise. Such an object is still
processed, with its records, inside a tiling pattern cell or a Type 3 glyph, when painted with a
pattern, as Type 3 text, and under some transparency and overprint states. One paint with a pattern
is left out: a fill of a path, without a stroke, by an axial or radial shading, where its graphics
state and its dictionary prove that it would give no record, warning, repair, refusal or colour
count. Two notes `pdf.by_standard` are outside this proof and may not arise for a fill left out so:
that for a stitching function whose input falls exactly on a value of `/Bounds`, and that for a
shading that goes past the edge of its transparency group, where `ca` is below 1 and `op` is not set.
An image drawn cut to the window reports
only on the samples, rows and paints it processes, so a record that follows from a sample outside
the window does not arise there either. A path, a clip and a text built in the rows of the window
do the same: a note or a count of pixels painted twice or of parts that overlap comes from
those rows alone, and of a stroke cut to the window from its columns too. A shading that fills a path is not evaluated where the path has no pixel in those
rows, so its notes (an axis whose corners lie outside the fixed range, say) do not arise. A type
1 (function-based) shading and a mesh shading (types 4 to 7) are painted in the window alone, so
a failure of their function or tint transform at a pixel outside the window gives no note and no
repair; what the reading of the mesh data meets (a broken stream, say) is noted in every window.
A count of
colour events, and the place that a note names as the first of them, are
of the colours that the window converts, so another window or the whole page may name another first. A
note that depends on what an earlier object outside the window did (a soft mask still in force after
its `Q`, the colourants that the object before a text painted by a pattern drew) may be missing. The
records of one window are the same along threads,
bands, passes, pass bytes and the kept store; a render without a window culls and cuts nothing.

Every other input may change the set: the document and page, the layers, the image filter, the
annotation switches, the paints left out by name, the draft option, the reading mode, the content
limits, the keys (the device kind and `force.opaque` pick the compositor), and the target device,
process and profiles, about which nothing is claimed.
