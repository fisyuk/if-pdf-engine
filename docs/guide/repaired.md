# Objects a page draws with a repair

A page the engine draws may hold an object that is painted although something the file gives for it
violates the standard: a `cs` that names no colour space is skipped and the fill keeps the space set
before it, short image data is completed, a show outside a text object is shown. The engine says so
in a warning, once for the page or the place. `Rendered::repaired` says which objects of the page
that warning is about, so that a viewer can mark each of them. An object that is left out, wholly or
in part, has a record of the [other set](omitted.md). Two warnings that change nothing give their
records to the [set of notes](noted.md).

## What a record is

An object is what a record of [`Rendered::omitted`](omitted.md#what-a-record-is) counts as one. A
record is one occurrence of an object painted while an operator, an operand, an entry or data the file
gives for it was skipped or replaced because it violates the standard.

- A repair of the graphics state touches every object painted with that parameter until the parameter
  is set correctly or `Q` restores the state: each of them has a record, with the skipped operator as
  its cause. An `sc` or `scn` after a skipped `cs` does not end the repair, since its values are taken
  in the space kept; a `cs`, `g`, `rg` or `k` that works does (`CS`, `G`, `RG`, `K` for the stroke).
- A repair of the object itself (its image dictionary or data, its shading, its font, its annotation,
  the place of its operator) has the painting operator as its cause.
- An object left out wholly has no record here: its omission stands alone.
- Inside a tiling pattern cell the occurrence is the outer paint that uses the pattern, once per outer
  paint and cause, however many tiles it draws. The outer paint may then have both a repair and an
  omission: it was drawn, and a part of it is missing. A Type 3 glyph folds onto its show the same way.

These are not records: an object no repaired parameter applies to (a stroke after a repaired fill
colour), hidden optional content, invisible text, a path that only clips, what the options leave out,
and a substitution the standard allows, such as a font that is not embedded. Neither are a repair of
the file, of the page or of an ink, syntax with no object in it (a `Q` without `q`, an unknown or
surplus token), and a value read by another rule with nothing skipped (`pdf.gs_reading`; also an `/SM`
outside 0 to 1, `pdf.content`).

Known limits. A record the object does not need:

- a surplus operand that was repaired marks the object of its operator although the operator does not
  use it (`9e0 /Image Do`).

A repair that gives a warning and no record:

- a text clip (`Tr` 4 to 7) built while the text state holds a repair does not mark the objects it
  clips;
- a warning of the colour conversion about an object that is drawn, such as a tint function with
  fewer results than outputs on an image on `tiff32nc`; a `CalGray` without `/WhitePoint` does give
  a record;
- a glyph drawn only because the glyph count of its embedded font program was raised.

A record holds:

| Field | Meaning |
|---|---|
| `kind` | the object, as in [`Rendered::omitted`](omitted.md#what-a-record-is) |
| `reason` | an id of the table below |
| `clause` | the clause of ISO 32000-2 that names the defect, where one does |
| `code`, `text` | the code and text of the warning of the repair, byte for byte: one text for all the objects of one cause |
| `bounds` | the object's box in the page's default user space, by the rules of `Rendered::omitted` |
| `object` | the XObject, annotation, shading, pattern or font number, where there is one |
| `stream`, `offset` | the content stream holding the painting operator and the operator's offset in its decoded data |
| `cause_stream`, `cause_offset` | the same two for what was repaired: the skipped operator, or the painting operator itself |

## Reasons

Each id keeps its meaning whatever the warning texts say. A viewer keys its own texts on the id.

| Reason | Meaning |
|---|---|
| `colour_space` | The operator that sets the colour space was skipped, or its space was read another way. |
| `colour` | The operator that sets the colour was skipped, or a colour space lacks a value the standard requires. |
| `graphics_state` | An operator or an ExtGState entry that sets the graphics state was skipped or read another way, or a clipping path lost a segment. |
| `text_state` | An operator that sets the text state or the text position was skipped. |
| `font` | The font named is not usable or its CMap is not known, its embedded program was not read or was repaired, or entries of its CMap or its encoding were dropped or replaced. |
| `operands` | An operand was read another way than it is written. |
| `misplaced` | The object stands where the content syntax does not allow it and was drawn. |
| `resource_kind` | An entry of the object is not of the type its place requires and was read another way. |
| `image_dict` | An entry of the image dictionary was read another way. |
| `image_data` | The image data is broken and was completed or read another way. |
| `shading` | The shading's data or function is broken and was drawn as far as it goes, or a value of its dictionary has a wrong length and was read another way. |
| `annotation` | The annotation's appearance lacks an entry the standard requires, or has it broken, and was drawn. |

`misplaced` names, for example, a path or an inline image inside a text object, and an image, a form,
`sh` or an inline image inside path construction. `operands` also names an object whose operator has
more operands than it takes, or operands of more elements together than the limit: the last ones are
taken; and a text whose string ends inside a code of its composite font, which is taken as CID 0
(within the first 65,536 glyphs of one text operator).

`image_data` alone does not prove that samples are lost: it also names whole images, such as an inline
image without `EI` or with bytes after its samples; the text tells. An inline image without an `/L`
or `/Length` that holds whose `EI` comes before the end of its W·H bytes also has a record among the
[objects left out](omitted.md), for the operators it swallows.

## The limit

One defect may touch every object of a page. A defect is the triple of `reason`, `code` and `text`: a
page keeps the first 128 records of each defect and 1024 records in all, in the order they were found,
and counts the rest by reason (`more`). A viewer that shows one entry per defect groups by the same
triple. An empty set takes no memory.

## The contract

The set is the same along the axes of [`Rendered::omitted`](omitted.md#the-contract), with its four
exceptions. A window reports the repairs made while the content is read (of the graphics state, of
operands, of an object's place, of an annotation) for the whole page, and those made while an object
is drawn (of its image dictionary and data, its shading, its font program) for the objects it
processes. So for an object outside the window the set may hold a repair although a render of the
whole page leaves the object out: the window never opened it.

The library gives the set; the command line prints the warnings only.
