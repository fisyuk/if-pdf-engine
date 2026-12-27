# Objects a warning concerns and the page draws as written

A `pdf.content` warning may concern an object although the warning itself skipped, replaced or
reread nothing: a colour set by `sc` in a Separation space is the colour the file gives, and a form
whose `/BBox` has no area shows nothing, as it should. The warning names only the operator, once for
the page or the place. For each of these two warnings, `Rendered::noted` says which objects it is
about, so that a viewer can lead from the warning to each of them. Other warnings give no record
here. A warning that dropped or replaced something belongs to
[another set](repaired.md), and an object left out to [a third](omitted.md).

## What a record is

An object is what a record of [`Rendered::omitted`](omitted.md#what-a-record-is) counts as one. A
record is one occurrence of an object a warning concerns where what the warning names takes effect as
written.

The set speaks of the warning, not of the whole object: a record does not say that the object is
painted as the file asks. One object may stand in both sets; its other repairs are in
[`Rendered::repaired`](repaired.md). After `9e0 sc` in a Separation space, read as Ghostscript reads
it, a fill has a repair for the operand and a note for the operator.

- A colour set by `SC` or `sc` in a space only `SCN` and `scn` take gives a record to every object
  painted with it, in forms, pattern cells and Type 3 glyphs too, until the colour is set again or
  `Q` restores another. The cause is the `SC` or `sc`.
- A form whose `/BBox` has no width or no height gives a record to each `Do` that names it, with
  `kind` `Form` and the form's number. The cause is the `Do`; the bounds are the rectangle around the
  `/BBox` on the page, without width or height unless the form is rotated or skewed.
- Inside a tiling pattern cell or a Type 3 glyph the occurrence is the outer paint, as in
  [`Rendered::repaired`](repaired.md#what-a-record-is). What is not a record there for its place
  (hidden optional content, invisible text, a path that only clips, what the options leave out) is
  not one here.

The type and the fields are those of [`Rendered::repaired`](repaired.md#what-a-record-is):
`cause_stream` and `cause_offset` give the place of the operator the warning is about, `clause` the
clause of ISO 32000-2, whatever table number the warning's text carries. `Repaired::is_note` tells a
record of this set from a repair by its reason alone.

## Reasons

Each id keeps its meaning whatever the warning texts say, and no id is one of the
[repairs](repaired.md#reasons). A viewer keys its own texts on the id.

| Reason | Meaning |
|---|---|
| `colour_operator` | The colour was set by `SC` or `sc` in a colour space only `SCN` and `scn` take; the operator took effect all the same. |
| `form_empty` | The form's `/BBox` has no width or no height, so nothing of the form can show. |

## From a warning to its records

A record belongs to every warning with the record's `code` whose text is the record's `text`, or that
text followed by ` (more such cases: N)`.

- The first 16 warnings of one code and text keep a place of their own; there `cause_stream` and
  `cause_offset` name the exact one.
- `N` counts warnings, for `sc` its operators; `list` and `more` count objects. The two numbers
  differ.
- Where a page reaches the limit of distinct warnings, a record may have no warning with its text.

## The limit

That of the [repairs](repaired.md#the-limit), counted apart: 128 records of one defect and 1024 in
all, the rest by reason in `more`. An empty set takes no memory.

## The contract

That of the [repairs](repaired.md#the-contract). Both reasons are found while the content is read, so
a window reports those of the whole page.

The library gives the set; the command line prints the warnings only.
