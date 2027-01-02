# Using the engine as a library

The `ifpdf` program is a thin layer over library crates. A Rust program can call
the same crates directly: open a file, read its information, make plates, convert it and
check it, without starting a process.

## Depending on the crates

The crates are published on crates.io, all at one version; each depends on the others at
exactly its own version, so name the same version for every crate you use:

```toml
[dependencies]
ifpdf-model = "<version>"
ifpdf-info = "<version>"
```

For a commit between releases, depend on them through git, at the public address, pinned
to a release `tag` or to a `rev`:

```toml
[dependencies]
ifpdf-model = { git = "https://github.com/fisyuk/if-pdf-engine", rev = "<commit>" }
ifpdf-info = { git = "https://github.com/fisyuk/if-pdf-engine", rev = "<commit>" }
```

Every crate then comes from the same `tag` or `rev`; crates of two revisions do not mix. The
crates need Rust 1.100 or later (`rust-version` of the workspace) and a C compiler, as the
program does. FreeType, LittleCMS, libjpeg-turbo and OpenJPEG are built in through FFI
behind the crates' own types; public APIs carry no types of foreign libraries except
those of `serde`, `serde_json` and `schemars`.

Cargo reads profiles only from the root manifest of the workspace it builds and ignores
those of dependencies ([Cargo book, Profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)).
The engine builds the font subsetter `subsetter` with overflow checks in release, so that
an overflow there is a panic the engine turns into an error, not wrong output. Copy the
table into the root `Cargo.toml` of your program to keep that:

```toml
[profile.release.package.subsetter]
overflow-checks = true
debug-assertions = true
```

## Entry functions

These are the functions the command line calls, by task. Each one has limits, options
and a report of its own; the rustdoc of the crate gives them.

| Task | Crate | Entry function |
|---|---|---|
| Open and save | `ifpdf-model` | `Document::open`, `Document::open_with` (with repair), `Document::open_gs_reading` (for drawing and reporting) and its `-dPDFSTOPONERROR` variant `Document::open_gs_reading_stop`, `Document::save`. A null or undefined item of `/Annots`, `/AS`, `/OutputIntents` or `/Contents` is read as Ghostscript reads it or, in `/Contents`, past it (`pdf.beyond_gs`) only in a document opened with `open_gs_reading`; `open` and `open_with` refuse it. Such an item of `/Kids` is skipped by `open` and `open_with` too (`open_gs_reading_stop` keeps its refusals), and `Document::null_kids` names the nodes that hold one. The page tree is read past its other defects too, each with its warning: a `/Count` that does not fit (the pages are those of `/Kids`), an odd `/Kids` item, a wrong `/Type`, a page or node that is a stream ([Diagnostic codes](codes.md), `pdf.page_tree` and "The kinds of `pdf.gs_repair`"); `Document::mends_page_tree` names the first such place. A document can open with 0 pages (`Document::page_count`): a page tree that lists none and has lost none. The page tree edits (`Document::insert_with`, `Document::remove_pages`, `Document::keep_pages`, which keeps only the pages given and reads no object of a page that leaves, `Document::split_repeated_pages`, `Transfer::pages` into such a document) refuse a tree with skipped items until `Document::drop_null_kids` drops them and mends the rest of the tree, so that another reader finds the same pages. The checks read the pages found and list a tree it would mend unchecked (`conform.page_tree`), so their verdict is never a pass, and the PDF/A and PDF/X conversions give it no claim: call `drop_null_kids` before them. `Batch::info` reads the document information of any form, `Batch::put_info` writes it. A document opened with `open_gs_reading` is never written: `Document::save` and a transfer from it refuse. It refuses edits too, unless `Document::edits_for_drawing` declares it a drawing copy that is edited in memory only to be drawn. Under that reading a page standing in the page tree more than once is read by the run that `Document::set_run` sets, a page with no `/MediaBox` as Ghostscript reads it takes the current page size along that run, whose start, canvas and device box `Document::set_page_sizes` sets, and `Document::skipped_by_gs` names a page Ghostscript does not draw ([Diagnostic codes](codes.md), "The kinds of `pdf.gs_repair`"). `Document::skipped_by_gs` names such a page in every reading but `Document::open_gs_reading_stop`, `open` and `open_with` included. |
| File information | `ifpdf-info` | `info`, `info_cancellable` (with the cancel flag `ifpdf_host::Cancel`) |
| Text of a page | `ifpdf-text` | `page_text`: fonts, effective sizes in points, glyph boxes, letter heights, Unicode; nothing is drawn |
| Painted geometry of a page | `ifpdf-geometry` | `PageGeometry::new` walks a page once, then `PageGeometry::ink`: the paths painted in one ink, as areas and lines in points; `PageGeometry::edges`: the edges of what is painted in a circle, a rectangle or the whole page, bounded by a work budget; with `Options::marked`, each object's marked-content levels (`PageGeometry::marked_stack`); nothing is drawn |
| Page-piece data | `ifpdf-geometry` | `piece_info`: the raw tree of a page's `/PieceInfo`, streams decoded, forms also as their paths; `form_piece_info`: the same for a Form XObject's `/PieceInfo` |
| Plates | `ifpdf-separate` | `Separate::run`, with `ifpdf_host::Resources` (threads, memory, the cancel flag `ifpdf_host::Cancel`) and an output sink (`ifpdf_host::MemorySink`) |
| Plates | `ifpdf-render` | `Options::new`, `geometry` (page geometry by render options), `device_link` |
| Preview | `ifpdf-preview` | `preview_max_k`, `device_max_k`, `screen_page`, `gray_from_composite` |
| Preview plates | `ifpdf-preview` | `preview_plates_max_k` and `SrgbLink`: the plates `preview_max_k` averages onto its output grid, before the composite, and one sRGB link built once for many composites; at the same k, `compose` of all the plates at k = 1 is `Preview::cmyk`, and `SrgbLink::convert` of it is `Preview::rgb` without a transparent background. `preview_plates_beside` also lends the k × k samples of every block to functions of yours and gives back what they make of them |
| Composite of chosen inks, 16 bits | `ifpdf-preview` | `spot_colours`, `ScreenLink::new`, `ScreenLink::with_profile`, `ScreenLink::spot_colours`, `ScreenLink::compose` and `wide_profile`: [inks hidden and recoloured](#inks-hidden-and-recoloured) |
| Print-proof image | `ifpdf-preview` | `proof_image_max_k`: the RGB, RGBA or gray image of `preview_max_k` (`Preview::rgb`, `Preview::image`, `gray_from_composite`), filled row by row without a whole composite; the command line's proof devices of other formats than PNG and `preview_file`'s JPEG use it |
| Page image by rows | `ifpdf-preview` | `proof_rows_max_k` and `device_rows_max_k`: the image of `proof_image_max_k` and `device_max_k`, the same k, warnings and skips, its rows handed to an `ImageRows` consumer as each finishes, so the image is never held whole; each attempt at a k starts with `ImageRows::begin`, and the rows of an earlier attempt are void |
| PNG by rows | `ifpdf-preview` | `PngRows`: an `ImageRows` consumer that writes a PNG file row by row, `PngRows::finish` gives the file; every 8-bit PNG of the crate (`Preview::png`, `Image::png`, `preview_file`) and of the command line's PNG devices comes from it. `PngRows::at` and `Image::png_at` take a resolution per axis, as `Image::jpeg_at` does for JPEG |
| Repeated renders | `ifpdf-render` | `KeptDocument::new`, then `Options::kept`; `KeptDocument::with_records` with an `ImageRecords` hook keeps decoded images past the process |
| Colour profiles | `ifpdf-color` | `Profiles::builtin`, `Profiles::new`, `proof_chains` |
| Conversion | `ifpdf-transform` | `run` with a `Plan`: device settings, colour, black, inks, transparency flattening, annotations; `run_with`: the colour of the objects that a list names (`Selection`) and nothing else, with an outcome and the pages for each |
| Conversion | `ifpdf-downsample` | `run`: image resolution and compression; `run_with`: the same over a list of chosen images and inline images (`Selection`), with an outcome and the pages for each |
| Conversion | `ifpdf-text-paths` | `run`: text to outlines; `run_with`: the same for the text-showing operators that a list names (`Selection`), with an outcome and the pages for each |
| Conversion | `ifpdf-version` | `lower` with `Limits::for_ppi`: the PDF version lowered to 1.3–1.6 |
| Conversion | `ifpdf-pdfx` | `convert`, then `write`: PDF/X-1a, PDF/X-3 and PDF/X-4 |
| Conversion | `ifpdf-pdfa` | `convert`, then `write` or `write_with` (the cross-reference layout): PDF/A |
| Conformance checks | `ifpdf-conform` | `check`, or `check_cancellable` (with the cancel flag `ifpdf_host::Cancel`), with `ifpdf_pdfx::SET` or `ifpdf_pdfa::SET`; `ifpdf-pdfx` and `ifpdf-pdfa` have `check`, `check_bytes` and their `_cancellable` forms; `Guard::begin` before edits and `Guard::save` after them check the PDF/X and PDF/A claims of a file again when it is written; `broken_rules` with `same_claim` is their judgement alone, for a caller who writes the file by other means and has the reports of before and after |

The examples below compile with the engine's own tests, so they follow the current API.

### Open, read information, save

```rust,no_run
use ifpdf_model::{Bytes, Document, Limits, SaveOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    println!("{} pages", doc.page_count());

    let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())?;
    println!("{}", serde_json::to_string_pretty(&report.data)?);
    for note in &report.notes {
        eprintln!("Warning: {}: {}", note.code, note.text);
    }

    let saved = doc.save(&SaveOptions::default())?;
    std::fs::write("output.pdf", &*saved.bytes)?;
    Ok(())
}
```

### Lost content

The notes of a report name every deviation from the standard, most of them harmless. A check of a
file's integrity takes the code `info.content_lost`: at most one note a page (`Note::page`), given when
something of the page is lost or cannot be read, with the reasons and the text of the first record. A
page the engine refuses has no such note: it is in `Data::unread`, with its error in `PageData::error`,
so a check takes both. The report keeps 100 notes, the first note of each further code and up to 100
notes `info.content_lost`; `info.messages` counts the rest. The places are in
[`Rendered::omitted`](omitted.md) of a render, where `ifpdf_render::is_loss` divides the records by their
reason. An image that is painted with its missing samples completed is not there: it is in
[`Rendered::repaired`](repaired.md), reason `image_data`, which also names images that are whole, so
its text decides. The report does not decode the data of images with a filter or of image XObjects: a
render tells of those that are broken, in one of these two sets. A stream cut exactly between two
operators, or inside an operator so that another operator is left (`sc` of `scn`), leaves no sign,
unless its compressed data ends before its last block: that is a record `truncated`.

`Bytes::from(Vec<u8>)` takes the whole file into the heap. A host that maps the file into
memory itself passes the mapping to `Bytes::from_owner` (an
`Arc<dyn AsRef<[u8]> + Send + Sync>`): the engine reads the owner's memory without a copy. The
owner must give the same bytes for as long as any `Bytes` made from it lives; a mapped file
truncated or changed meanwhile is the host's risk.

### Save without the output in memory

`Document::save` gathers the output in memory. With `Document::set_spools` every later save of the
document sends it on in pieces, as it is written; the bytes are the same. The `Spools` gives a new
empty output for each attempt, since one save may take several, and the last finished one is the
result. A `Spool` that returns an error, of a full disk or of a cancel of the host, ends the save
with the code `output.write`.

```rust,no_run
use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::Arc;

use ifpdf_model::{Bytes, Document, Limits, SaveOptions, Spool, Spools};

const NEW: &str = "output.pdf.new";

struct ToFile(BufWriter<File>);

impl Spool for ToFile {
    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.0.write_all(bytes)
    }

    // The save checks the output through these bytes: a mapping of the file
    // (`Bytes::from_owner`) keeps them out of the heap.
    fn finish(&mut self) -> std::io::Result<Bytes> {
        self.0.flush()?;
        Ok(Bytes::from(std::fs::read(NEW)?))
    }
}

struct NewFile;

impl Spools for NewFile {
    fn create(&self) -> std::io::Result<Box<dyn Spool>> {
        Ok(Box::new(ToFile(BufWriter::new(File::create(NEW)?))))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    doc.set_spools(Some(Arc::new(NewFile)));
    doc.save(&SaveOptions::default())?;
    // The target changes only once the new file is complete and checked.
    std::fs::rename(NEW, "output.pdf")?;
    Ok(())
}
```

### The text of a page

`ifpdf_text::page_text` lists the text shows of a page in drawing order without drawing
them: form XObjects, tiling pattern cells (once each, or once for each chain of streams that
paint a cell which takes a name from them) and printed annotations included.
A run is one show operator, so a word kerned by several of them is several runs. Sizes and
heights are points on the page, every matrix and `/UserUnit` applied; origins and boxes are
in the default user space, the space of `/MediaBox`, and `ifpdf_render::geometry` gives the
matrix to the pixels of a render. Unicode is what the file states, and absent where it states
nothing. A font that cannot be read spoils its own runs and gives a `text.font` warning.
With `Options::shown` on, each glyph's `Glyph::shown` tells how much of its box shows on the
page (later opaque paints, the clip, alpha, the rendering mode and masks, over the same pass)
and whether something the test does not evaluate may hide more; `Options::shown_within`
judges only the glyphs meeting a rectangle, and the list itself stays what it is without it.
With it on, the call keeps the page's paints while it judges: on six production pages the
peak resident memory of a call with it on was 6.4 to 84.7 MB above that of a process that
only opens the document.

```rust,no_run
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_text::{Options, page_text};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let page = doc.page(1).ok_or("no page 1")??;

    let list = page_text(&doc, &page, &Options::default())?;
    for run in &list.runs {
        let font = &list.fonts[run.font];
        println!("{}, {:.1} pt: {}", font.plain_name, run.size.height, run.text);
    }
    for warning in &list.warnings {
        eprintln!("Warning: {}: {}", warning.code, warning.text);
    }
    Ok(())
}
```

`Run::place` names a run whatever the options: ask again after a change of layers and the
same show has the same place (the text of a pattern cell may move).

A run also tells what it paints: `Run::fill` and `Run::stroke`, by its rendering mode, with the
inks of the colour space and their tints (`Paint`, `Ink` and `PatternKind`, the types of
`ifpdf_geometry`, which `ifpdf_text` exports too). No option switches them. To ask whether a
run prints in any ink of a set:

- `Run::paints_known` is `false`: take it that the run may print in any ink. So for text in
  Type 3 fonts, for some runs in pattern cells or painted with patterns, and after the warning
  `text.paints`.
- It is `true`: `fill` and `stroke` name the inks the run paints in, and the ink `All` prints
  on every plate. No ink in either part: the text prints nothing, as invisible text does.

The lists name the inks of the colour space, whatever their tints: `0 0 0 1 k` names all four
process inks. They tell nothing of what covers the text; that is `Glyph::shown`.

### Painted geometry

`ifpdf_geometry::PageGeometry::new` walks a page once, as a print paints it, and keeps every
painted object with its inks, its optional content groups and its clip; optional content that is
off is walked too, and `Object::visible` tells it. `PageGeometry::ink` then gives the paths painted
in one ink: fill areas under their fill rules and within their clips, strokes as their paths (not
their width), curves flattened to a tolerance in points, in the default user space; text, images
and shadings in the ink are named apart. `PageGeometry::edges` gives the edges of what is painted
in a region (a circle, a rectangle or the whole page), streamed object by object to a callback:
fill boundaries, stroke outlines with their width, joins, caps and dashes (or the stroked paths,
`StrokeAs::Path`), glyph outlines, and the clipped bounds of images, shadings and forms; each edge
cut to the region, Béziers where nothing cut it. `Query::parts` leaves out the fills, the strokes
or the bounds, and their work: a caller who looks for lines sets `parts.fill` to `false`.
`Query::objects` asks for some objects alone, by their numbers in `PageGeometry::objects`
(`Object::index`): what lies beside them is not computed, their own hits stay the same. A query
stops at its work budget
(`Query::budget`, `DEFAULT_BUDGET` by default) with `Answer::GaveUp`, before the charge that would
pass it. The budget's unit is about 10 ns of a query's work on the reference machine
(`WORK_PER_MS` units a millisecond), each kind of work charged by its own size, so the default is
about 20 ms of reference-machine work; a caller who needs an answer in `ms` milliseconds sets
`Some(ms * WORK_PER_MS)`. The work an answer reports never passes the budget, and the units are
counts, so the same page and query give the same work on any machine; on the measured pages the
time of a unit stays within a factor of about 3 between pages of one kind of query.
With `Options::marked` on, each object also gets the innermost `BMC`/`BDC` level in effect where
it is painted (`Object::marked`, inside forms too), and `PageGeometry::marked_stack` gives its
levels with their tags and property lists as raw trees, a named one as the content run finds it in
`/Properties` of the stream where the `BDC` stands.
`ifpdf_geometry::piece_info` gives the raw tree of a
page's `/PieceInfo` as stored, with the decoded data of its streams and the paths of its forms;
the engine reads no application's private data, so the keys are passed through as they are.
`ifpdf_geometry::form_piece_info` does the same for a Form XObject: it takes the form's object
(`[number, generation]`) and gives the raw tree of the `/PieceInfo` of its stream dictionary, with
the same `TreeOptions`, bounds and warnings (see [Forms of a page](#forms-of-a-page)).

```rust,no_run
use ifpdf_geometry::{
    Answer, Flow, Hit, Options, PageGeometry, Query, Region, TreeOptions, piece_info,
};
use ifpdf_host::Cancel;
use ifpdf_model::{Bytes, Document, Limits};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let page = doc.page(1).ok_or("no page 1")??;

    let geometry = PageGeometry::new(&doc, &page, &Options::default())?;
    let found = geometry.ink(b"X", 0.05, &Cancel::new())?;
    for path in &found.paths {
        for shape in &path.area {
            println!("object {}: a ring of {} points", path.object, shape.outer.points.len());
        }
    }
    // The edges within 3 mm of a point.
    let mut query = Query::default();
    query.region = Region::Circle { center: [100.0, 200.0], radius: 8.5 };
    let answer = geometry.edges(&query, &mut |hit: Hit<'_>| {
        println!("object {} {:?}: {} edges", hit.object.index, hit.part, hit.edges.len());
        Flow::Continue
    })?;
    if let Answer::GaveUp { .. } = answer {
        println!("gave up after {} work", answer.work());
    }
    let pieces = piece_info(&doc, &page, &TreeOptions::default())?;
    println!("/PieceInfo present: {}", pieces.tree.is_some());
    Ok(())
}
```

### Mixing hints, raw trees, screening

Each ink of the `info` report carries its mixing hints (`InkData::mixing`): the
`/MixingHints` of the output intents and of the DeviceN and NChannel spaces the pages install.
`ifpdf_info::info_request` takes a `Request` with two hooks and two switches. The hooks are
`equivalent` (`ifpdf_inks::equivalent`, the CMYK equivalents of ink definitions) and `sample`
(`ifpdf_inks::sample`, the 256 samples of each `/DotGain` function; without it they are
`null`). `trees` adds `Data::trees`: the raw catalog, its decoded XMP packet, the output
intent dictionaries and each page's `/PieceInfo`, as stored, for the host to interpret.
`screening` adds `Data::screening`: the halftones the painting operators paint with, and the
inks painted under each per page. That is the halftone in effect, but for a shading pattern its
own `/ExtGState /HT`, else the one at the start of the pattern's parent content stream
(ISO 32000-2, 8.7.4.1, Table 75). `Screening::Pages` costs about what the plain report costs:
ask it first. `Screening::Boxes` also gives the box of each painted object, and skips no
repeated form, glyph or pattern cell, so a page's work grows up to a render's: a page over the
page limits is an entry with `error`, and the work counts toward the call ceiling, so later pages
may land in `unread`. With the default `Request` the report is the one `info_cancellable` gives.

`Data::pages` is grouped: pages with equal information share one entry, which names them in
`numbers` as `[first, last]` ranges. The record of a page is the entry whose `numbers` holds its
number, never the entry at the page's index.

`Data::page_output_intents` lists the pages that have output intents of their own (ISO 32000-2,
14.11.5), equal sets grouped with their `pages`. For a page in an entry that set stands in place of
the document's; for a page in no entry `Data::output_intents` applies, unless the page is in
`Data::unread` or an `info.limit` note names it. An array the engine refuses is read as absent, so
its pages are in no entry: one note tells it, at the first page that names the array, and later pages
with the same array have none. The render does not use a page's own set yet, nor do `painted` and the
mixing hints of the report.

The report reads the pages as the render draws them: an annotation without an appearance that the
engine draws itself is in the inks, spaces, fonts and halftones of its page, and the feature
`annotation_synth` means that something of an annotation is missing in the picture too.
`Request::annotations_as_written` reads only the appearances written in the file. `inks_with`,
the list the ink conversion works from, always does: it may lack an ink of such an annotation.

A host that already holds the SHA-256 of the file passes it as `Request::file_sha256`: the report
carries it in `FileData::sha256` as given, unchecked, and the file is not hashed a second time.
The digest the report computes, and `FileData::bytes`, are of the file as given: bytes before
`%PDF-` count.

### Process inks in the ink list

`Data::inks` (also `inks_with`, and `ifpdf info`) lists `Cyan`, `Magenta`, `Yellow` and `Black`
as records of kind `process` whenever some page marks them, whatever the colour space that
paints them; before, a process ink had a record only when a Separation or DeviceN named it. The
`painted` field of each record lists its pages as `[first, last]` ranges, as it does for a spot
ink. There is no flag: the records are always given. A record has no plates, no `dropped` and no
definitions, and its `order` is 1 to 4. A file that paints
only DeviceRGB, Lab, CIE-based or ICCBased colours, or images and shadings in such spaces, now
lists all four process inks. The records of spot inks and of `All` are as before, and a painting in
`All` does not count for a process ink by its colour space.

What marks a process ink:

- DeviceCMYK, DeviceRGB, Lab, CIE-based and ICCBased colours mark all four, in paths, text,
  images, inline images and shadings.
- DeviceGray marks `Black` only (ISO 32000-2, 10.4.2.3), also in an image or a shading.
- A Separation or DeviceN marks the inks it names, as before.
- With overprint on (`op` for fills, `OP` for strokes) and `/OPM 1`, a zero component of a
  DeviceCMYK or CalCMYK current colour of a path, text or a stencil mask is not marked: `0 0 0 1 k`
  marks `Black`, `0.2 0 0 1 k` marks `Cyan` and `Black` (ISO 32000-2, 8.6.7). Under `/OPM 0`, or
  with overprint off, such a paint marks all four. Images, inline images and shadings are not
  affected.
- A 4-component ICCBased current colour whose profile equals, byte for byte, the
  `/DestOutputProfile` of the output intent takes the same rule, so `0 0 0 1 scn` marks
  `Black` only, as the plates leave the other inks of such a colour untouched when the output
  intent is the output profile: on the command line under `-dUsePDFX3Profile`, or in a file that
  claims PDF/X. The output intent here is the first with `/S /GTS_PDFX`, wherever it stands (ISO
  15930-7, 6.4.2.1: the others are ignored), and without one the first of the list.
- A Separation whose name is `None` only up to a zero byte (`/None#00X`) has no plate and is drawn
  through its alternate space: it marks all four.

Where a painting stands counts too. A transparency group converts what is painted in it when its
colour space is not DeviceCMYK, CalCMYK or an ICCBased space of 4 components with the profile of that
output intent (ISO 32000-2, 11.7.2). Such a group is the `/Group` of the page, or that of a
form with `/I true`: one that is not isolated takes the space around it (11.6.6). In a converting
group:

- A colour of any space but a Separation or DeviceN marks all four inks, under overprint too. Where
  the outermost converting group is DeviceGray, it marks `Black` alone.
- A Separation or DeviceN that names a process ink is converted to its alternate space (11.7.3) and
  marks the same inks as such a colour, not the process inks it names. Its spot inks are marked only
  where the innermost group with a space of its own is a CMYK one, ICCBased included.
- A Separation or DeviceN of spot inks alone, and `All`, mark what they mark elsewhere.

A painting under a blend mode that does not keep white (Difference, Exclusion, Hue, Saturation,
Color, Luminosity; 11.7.4.2) marks all four process inks beside its own, one in spot inks alone too:
the mode changes the components that the painting does not give (11.7.3). So does a painting in a
form or an annotation that is composed by such a mode, and one with a tiling pattern, by the mode in
effect where it is painted. Inside a converting group the same holds, but where the outermost one is
DeviceGray such a mode marks `Black` alone; a mode by which that group itself is composed marks all
four.

Apart from the zero components of overprint mode 1, `painted` looks at spaces, groups and modes,
never at values or at what lies below, so it can name an ink whose plate stays empty.
[Inks that are zero everywhere](#inks-that-are-zero-everywhere) tells more.

The same rules give `Data::screening` (the inks of each page under a halftone) and
`Data::layer_inks`. A form, glyph or pattern cell that is painted again runs again where it takes
something from the page that can mark another ink: a colour, overprint, a blend mode or a group.

The lists keep the Separation and DeviceN spaces of a page until these hold 1048576 names together,
those of `/Colorants` and `/Process` counted, a long name once more for each 64 bytes, and 8 for each
space. Further spaces are read again at every painting, until their names make as many again. After
that `painted`, `screening`, `layer_inks`, the mixing hints and the definitions lack what further
DeviceN spaces of the page give, and Separations with a name of 64 bytes or more. An `info.limit`
note of the page says so, and for `layer_inks` one of the call. Only a page that has wide spaces
parsed over and over comes near. A space written in the dictionary of an inline image itself is not
kept and does not count.

The comparison reads the profile of that output intent and the ICCBased CMYK profiles that
such colours use and those of the ICCBased CMYK transparency groups around them, each object
once per call, even from `inks_with`, which read no profile
before. The reads count into the decompression ceiling of `Limits::ceiling`. Past it, a profile
is not compared: its colours mark all four inks, and one `info.limit` note gives the number of
profile objects left uncompared.

The process records came with the data schema number 14 (was 13), the marks by groups and blend
modes with 21 (was 20).

### Plates

```rust,no_run
use ifpdf_host::{MemorySink, Resources};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_separate::{Options, Separate};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let options = Options {
        ppi: 150,
        ..Options::default()
    };
    let sink = MemorySink::new();
    let done = Separate::default().run(&doc, &options, &sink, Resources::default())?;
    for page in &done.data.pages {
        for plate in &page.plates {
            let file = sink.take(&plate.file).ok_or("plate not written")?;
            std::fs::write(&plate.file, file)?;
        }
    }
    for (code, text) in &done.warnings {
        eprintln!("Warning: {code}: {text}");
    }
    Ok(())
}
```

### Conversion to CMYK

```rust,no_run
use std::sync::Arc;

use ifpdf_color::{Profiles, transform_api};
use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
use ifpdf_transform::{ColorTarget, Plan, Sources};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let builtin = Profiles::builtin();
    let sources = Sources::new(
        Arc::from(transform_api::gray(&builtin)),
        Arc::from(transform_api::rgb(&builtin)),
        Arc::from(transform_api::cmyk(&builtin)),
    );
    let destination: Arc<[u8]> = Arc::from(std::fs::read("press.icc")?);
    let mut plan = Plan::default();
    plan.colors = Some(ColorTarget::new(destination, sources));
    let report = ifpdf_transform::run(&mut doc, &plan, &ifpdf_transform::Limits::default())?;
    for warning in &report.warnings {
        eprintln!("Warning: {}: {}", warning.code, warning.message);
    }
    let saved = doc.save(&SaveOptions::default())?;
    std::fs::write("output.pdf", &*saved.bytes)?;
    Ok(())
}
```

### Conformance check

```rust,no_run
use ifpdf_conform::{Options, check};
use ifpdf_model::{Bytes, Document, Limits};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let report = check(&doc, &ifpdf_pdfx::SET, &Options::default())?;
    println!("{:?}", report.verdict);
    for finding in &report.findings {
        println!("{} ({}): {}", finding.rule, finding.clause, finding.text);
    }
    Ok(())
}
```

## Windows of a page

A window renders one rectangle of a page instead of the whole page: a tile of a viewer,
or a strip of a large sheet. `ifpdf_render::Options::window` and
`ifpdf_separate::Options::window` take an `ifpdf_render::Window` (re-exported by
`ifpdf_separate`), with its first column `x`, its first row `y`, its `width` and its
`height`; the previews of `ifpdf-preview` take it in `PreviewOptions::render.window`.
`None`, the default, renders the whole page.

The grid rule: the window is a part of the raster the same options give for the whole
page. Window pixel (i, j) is page raster pixel (x + i, y + j), rows counted from the top
as in the output files, and every sample of every plane equals the sample of the
whole-page render at that pixel. Windows that partition the page raster give that
raster, with no seam and no overlap. The window never moves the page or changes a
rounding; it only limits what is painted and the size of the buffers. Two cases are
outside this rule. At 16 bits per sample a sample may differ by one unit where an object
outside the window that paints nothing (its clip hides it, say) comes before every object
that the page does paint. In the gs mode (`Options::gs_mode`), at 8 bits too, samples may
differ by more than one unit where a tiling pattern is filled outside the window before any
object with overprint.

The paper rule: a window may reach past the page raster, on any side. Its pixels there
are unpainted, as paper: plates 0, on RGB and gray outputs the value an unpainted pixel
has in a whole-page render, alpha 0. The plate list, the ink names, their CMYK
equivalents are those of the whole page; the warnings are those of what the window
processes (an object that misses it is left out, see below); `Spent` and the band counters
are the window's. A limit that counts painted work (such as `pixels` or `work`), and a limit
reached only by an object the window leaves out (building its clip, decoding its image), may let
a window pass where the whole page is refused. Within one fill of a repeated pattern cell of the
limit `work` the reverse can happen: the window still has the work to repeat the cell, and too
little is left for what follows; the page draws the cell tile by tile, which can cost less.

The memory of a window follows its size in pixels, not the resolution: for one content the
peak at 4608 ppi (`Spent::memory`, and the heap that a render allocates) is in the tests at
most twice the peak at 72 ppi for a window of as many pixels, and 2 MiB more. Clips, paths,
text and the regions of patterns are built in the rows of the window; what the rows past it
tell is read a block at a time. Outside this rule:

- what `Options::kept` keeps, which has a bound of its own;
- a window of half the page's rows or more, which cuts nothing: the page is then at most
  twice the window;
- a clip nested in more than eight others, each taller than a block of 256 rows and none a
  rectangle;
- a clip taller than a block that is no rectangle, where a Type 3 glyph with `d1` is painted
  under it: built in the glyph's rows if the glyph meets the window, and whole if it misses the
  window but a later object may depend on it (it is painted with a pattern, or it may be the first
  object with overprint, the first use of a soft mask in the gs mode, or a part of a text object
  that is composed as one group with CompatibleOverprint), and in a rough render
  (`Options::rough_window`);
- a tiling pattern cell of very many small marks, or of marks that overprint one another, which
  is drawn once and repeated: what is kept of it follows the resolution, up to 8 MiB
  (`Limits::tile_raster`) and its bookkeeping, which can be as much again, once for all threads;
- the region that a tiling pattern paints, built whole whatever the cell: under a soft mask in
  the gs mode (`Options::gs_mode`), in that mode also once an object with overprint was painted,
  inside a Type 3 glyph with `d1`, and inside a text object that is composed as one group with
  CompatibleOverprint;
- the same region where the cell may turn overprint on and no object before it did;
- the same region where the cell is taller than a block and the window: with more than 64 tiles
  in the window of a cell that is not drawn once and repeated, or where the rows of overlapping
  glyphs in the window fill the columns of the region's box;
- the same region in the rows of the window and of one tile on each side of it, where such a cell
  has a lattice that is turned or skewed, or paints the stroke of a path that one operator fills
  and strokes under a soft mask; in the rows of one tile, where such a cell sets a clip or paints a
  shading with a `/BBox`;
- glyph outlines stroked or filled with a shading (text rendering modes 1, 2, 5 and 6) in a rough
  render;
- a stencil image turned by other than right angles or skewed, painted with such a tall cell or
  with a shading that has a `/BBox`;
- such a stencil painted with a shading or tiling pattern under a clip taller than a block that is
  no rectangle.

Clips and regions built whole take memory in proportion to the rows of the object: 171 MB at
4608 ppi for a clip or region of 36 bars over a page of 8 inches in the tests, all of it in
`Spent::memory` and under `Limits::memory`.

Anti-aliasing: the preview with k > 1 renders at k times the resolution and averages
k × k blocks. A window is given on the output grid, and the preview renders the
matching window of the k-times raster with the shift the whole page has, so tiles of the
same k butt as the whole preview does. The fallback from k = 4 to 2 and 1 comes only
after a refusal by a limit that grows with the resolution: the size and the samples of
the raster, the edges, records and work of the fills, the strokes, the steps of the
colour functions. Memory is not among them: a refusal by `limits.memory` stays an error
at any k, so k does not depend on the machine. The fallback is made per call, so a tile
can come back with another k than its neighbour (`Preview::k`, `DevicePage::k`). A viewer
that needs one k for all its tiles
passes the k of its first tile as `max_k` of the others. A caller that renders at k
times the resolution and averages by itself sets `Options::output_pixel` to k (at most 16).
The raster is then the averaged picture times k: take its size from `geometry` with the same
options, `output_pixel` included. It is not always the size of the page at k times the
resolution: 40.5 pt at 288 ppi are 162 columns, and with k = 4 the raster has 164, 41 blocks. The
sides of the page, of its canvas and of the CropBox clip on whole pixels of the picture, so a
pixel there is painted whole or not at all, as at k = 1. A line of width 0, or one thinner than a
pixel under `/SA true`, is then one pixel of the averaged picture thick, not one of the raster.
Straight horizontal and vertical lines of width 0, and of any width under `/SA true`, then stand
on whole pixels of the averaged picture (what stays as before: [compatibility](compatibility.md),
thin lines). The caller's blocks start at column 0 and row 0 of the whole page's raster, and a
window or a band starts a whole multiple of k from there. With blocks that start elsewhere such a
line, and a side of the page, is spread over two pixels. The previews set the option from their
own k, so a caller of a preview leaves it at 1; `-dDownScaleFactor` does not set it.

A viewer that hides inks calls `preview_plates_max_k` per region, then `compose` of the
plates it shows at k = 1, then `SrgbLink::convert` with one link built once; on an ink
change it composes again without a new render. With every plate shown, the bytes are
those of `preview_max_k` at the same k. The plates function reserves its whole result
before the render, so its render may take more passes and, near a limit summed over
passes, fall back one k earlier: `PreviewPlates::k` gives the k taken. An ink's display
colour given in Lab D50 goes to the same sRGB by `SrgbLink::from_lab`, and `SrgbLink::to_lab`
gives the Lab of a swatch. A viewer that also recolours inks, or shows spot inks in the
colours the file gives them, takes the composite of [inks hidden and
recoloured](#inks-hidden-and-recoloured).

A viewer that wants more of a block than its mean, such as the greatest sample, so that a lone
dot stays visible, calls `preview_plates_beside` with functions of its own. One call of a function
is one row of output pixels of one plane, a `BlockRow`: the name of the ink (`None` for the shared
buffer of free places) and k rows of k · w samples, where pixel x has the samples k·x to
k·x + k − 1 of every row. It writes one byte a pixel into a row that comes as zeros. The samples
are those of the raster the mean is made of, 8 bits each: paper is 0, so is a sample outside the
raster, and so is a tint under 1/256 (0.39 %) unless `PreviewOptions::keep_faint` is set
([lone dots and faint tints](#lone-dots-and-faint-tints)). `PreviewPlates::plates` is the mean, with the same
bytes at the same k as without functions, and `PreviewPlates::beside` has one set of plates for
each function, in the order given. The functions run on up to `threads` threads at once and in no
promised order, and an attempt at a larger k that a limit refuses may have called them already:
its planes are dropped, and the answer is of the k that `PreviewPlates::k` gives. Each function
reserves as much memory as the mean, so (1 + n) · (4 + `PreviewOptions::render.color.spots`) ·
w · h bytes are reserved for n functions before the render, and above `limits.memory` that is the
`memory` refusal. The render gets the rest: on a heavy page it may take another number of passes
and, near a limit summed over passes, fall back to a smaller k. With a `KeptDocument`, a render
that no longer fits one pass puts no page record and is served by none, so each repeat reads and
draws the page again. Raising `limits.memory` by n · (4 + `spots`) · w · h gives the render what
it had without the functions. Write a function with k as a constant, chosen by `rows.len()`, as
the example in the rustdoc of `preview_plates_beside` does: a block length the compiler does not
know is many times slower.

Refusals: `render.options` refuses a window with a side of 0 or above
`ifpdf_raster::MAX_SIDE`, or an origin beyond that size in either direction; a window
together with `page_space`, `Media::Fixed`, `Media::Fit`, `smooth_mask` or `screen`; and
`screen_page` with a window. `separate.ticket` refuses a window with `downscale` above 1
and with a 1-bit output (screened plates and the error-diffused composite), whose pixels
depend on pixels outside the window.

A rough first picture: `ifpdf_render::Options::rough_window` (`false` by default; the previews
take it in `PreviewOptions::render.rough_window`) is for a viewer that shows something at once
after a zoom and then replaces it with the exact render of the same window. It acts only with
`Options::window`; without a window it changes nothing, and the command line never sets it. A
rough render leaves out whatever its box puts outside the window (forms, groups, paths, shows,
images, shading patterns) and builds clips, groups and masks over the window alone, which is
much faster at a high zoom. Its pixels, warnings, omissions and counters may differ from the
exact render's: read no colour from it and never let it be the last picture. The differences
seen in the tests are single samples at the window's edge, values of shadings, objects that no
longer set the overprint a later object waits for, and a tint fault above the window that the
rough picture does not meet. Every limit holds as in the exact render, on the smaller work. The
preview applies the option only to a picture asked at `max_k` 1: a picture asked at a larger k
is exact, also when it falls back to k 1 under a limit, so the k 2 and k 4 of a viewer are never
rough. Clear the option for a last picture asked at `max_k` 1: with smoothing off, or when the k of
a first tile that fell back to 1 is passed on to the other tiles. Leave it off for a window that
holds the whole page (an overview): a rough render is neither kept in `Options::kept` nor served
from it, so every repeat would cost a full render. With the option off nothing about any render
changes.

A translated page: `ifpdf_render::Options::translate` and
`ifpdf_separate::Options::translate` (the previews take it in
`PreviewOptions::render.translate`) move the page on the medium by `[tx, ty]` pt, on the
page after `/Rotate`, x to the right and y up, by any fraction of a pixel. The raster keeps
the size of `media`, and the medium does not move: `Geometry::media`, the target media of
`/FixedPrint`, is that of the render without it. Two clips act together. The moved page
box clips outward: every pixel a moved side ends inside is painted, nothing past the box
is. On `Media::Page` and `Media::Paper` the raster's own clip of the unmoved page stays as
well, so `[0, 0]` renders as `None`; on `Media::Fixed` only the canvas bounds the page.
A translated page is not a window and not a crop of any render: moved by a fraction of a
pixel, its pixels are drawn anew. `render.options` refuses a number that is not finite or
above `ifpdf_raster::MAX_SIDE` pixels at the resolution, and `translate` together with
`page_space`, `Media::Fit` or a window.

The whole media box: a render of the MediaBox (`Options::page_box` at `BoxKind::Media`, the
default) is clipped by the CropBox, as ISO 32000-2 asks. `Options::crop_clip` at `false` lifts
that clip, and the render shows what lies outside the CropBox too, with the rotation, the unit,
windows, a canvas and `translate` as before. The picture and the warnings are those of the page
without its `/CropBox`. The raster does not change: `geometry` gives the same size and matrices with both
values, so a viewer plans the same tiles, and only its own key of a tile needs the option. One
`KeptDocument` serves both: images and links are shared, page records are kept apart, so the way
back is served from the store. The information about the file does not follow the option:
`Page::crop_box` and `ifpdf_info` still tell the CropBox of the file. Where `page_box` names
another box, which the page has with an area, the raster is that box and the option has no
effect; where the page lacks that box, the MediaBox is drawn and the option applies. With
`page_space` there is no such clip to lift.

Planning tiles: `ifpdf_render::geometry(page, &options).value` gives the `width` and
`height` of the page raster for those options without rendering the page. Cut that
rectangle into tiles of the size the viewer draws; the last column and row of tiles may
be narrower, or keep the full tile size and reach past the page into paper. Keep every
other option the same for all tiles of a page. Each tile costs buffers of its own size,
but the content of the page is still read in full for every tile, at the resolution of the
tile. An object whose box misses the tile (widened by a small margin and cut by its clip) is
in most cases left out: it gives no warning and no omitted-object record, and an image that
misses the tile is not decoded. It is still processed, with its records, inside a tiling pattern
cell or a Type 3 glyph, when painted with a pattern, as Type 3 text, and under some transparency
and overprint states. One paint with a pattern is left out: a fill of a path, without a stroke,
by an axial or radial shading, where its graphics state and its dictionary prove that it has
nothing to report. The proof leaves aside the `pdf.by_standard` warning of a stitching function
met exactly on a value of `/Bounds`, which then does not arise
([Objects left out](omitted.md#the-contract)). The command line makes no window:
`-c "<</PageOffset [x y]>> setpagedevice" -f` gives a translated page on its canvas, as
Ghostscript does ([Ghostscript compatibility](compatibility.md#matches)).

### A page turned by an angle

`ifpdf_render::Options::turn` draws the page turned clockwise by any angle from -45 to 45 degrees,
for a viewer that lays one file over another whose page is askew. The content is drawn at that
angle; no finished raster is turned, so the page stays as sharp as an upright one. 0, the default,
draws the page as before.

The raster is the box about the turned page, its lower left corner on that of the raster. Take its
size and its matrix from `geometry` with the same options; the rustdoc of the option has the
formulas, by which a viewer computes both at another resolution. A window is a part of this raster,
by the rules above, and the previews take the angle in `PreviewOptions::render.turn`. What lies in
the raster but outside the turned page is unpainted: plates 0, alpha 0.

- The edges of the page and of the CropBox are slanted: every pixel they touch is painted, and
  with k > 1 the averaging smooths them.
- The page is drawn by the rules for slanted objects. An image with `/Interpolate true` goes
  without its filter: to compare an upright page with a turned one, set `ImageFilter::Off` for both.
- An image that stands upright on the page takes more time at any angle but 0, the smallest too.
- With a store (`Options::kept`) another angle reads the content of the page again, once, as another
  zoom level does; the ink list, the decoded images, the fonts and the colour links serve all angles.
- Annotations turn with the page, those with `NoRotate` too: that flag speaks of `/Rotate` alone.

An angle that is not finite or is past 45 degrees either way, or one other than 0 with
`page_space`, `translate` or a `media` other than `Media::Page`, is refused with
`render.options`. For a quarter turn, turn the finished raster.

## Inks hidden and recoloured

`ScreenLink` of `ifpdf-preview` composes chosen inks in 16 bits of a wide RGB: the primaries of
Rec.2020, the white D50 relative to paper, the curve of sRGB. The process planes go together
through the output profile, and each spot ink then multiplies what is there by its own colour. A
page without spot inks is thus its ICC conversion, and a spot ink alone is what the file defines,
also outside the gamut of the output profile. `preview_max_k`, `compose` and `SrgbLink` give what
they gave. The calls, in this order:

1. `preview_plates_max_k` once a region and `spot_colours` once a page, with one `KeptDocument`
   in `o.render.kept` of both ([repeated renders](#repeated-renders)). `SpotColours::colours`
   pairs the name of each spot plate with its `SpotColour`, or with `None` where the file gives
   the ink no colour; `SpotColours::warnings` then has a `preview.equivalent` for it.
2. `ScreenLink::new(&o.render.profiles, threads)` once an output profile.
3. `ScreenLink::compose(&plates, &show, &mut out)` on every change of an ink, with no new render.
   `show` has one `Show` a plane, in the order of `plates.planes`: `Process` for `Cyan`,
   `Magenta`, `Yellow` and `Black` (for any other plane it is an error), `Colour` for a spot ink
   or a recoloured process ink (a process plane shown so counts as 0 in the output profile),
   `Channel(n)` for a plane that goes through the profile of the link as its channel n, from 0
   ([a print profile](#a-print-profile-of-five-to-seven-inks); in a link of `new` Cyan is 0,
   Magenta 1, Yellow 2 and Black 3), or `Hidden`. Two planes shown in one channel are an error.
   `out` has four words a pixel, row by row: the wide RGB and 65535. The plates may be
   of 8 or 16 bits, planes shown as colours join in the order given, and `Plates::shared` stays
   out.
4. For the display, one link of `ifpdf-icc` from `wide_profile` to the display's profile, one a
   display; the rustdoc of `wide_profile` shows it.

A colour of your own: `ScreenLink::recipe` takes CMYK in the units of `Plane::equivalent`
(0 to 32760); `SpotColour::with_solid` puts another solid on the tint curve of an ink, with the
curve of a second ink, normally process Black, where the first is too pale to have one;
`wide_from_srgb` converts a colour a person picks; `SpotColour::tints` and
`SpotColour::from_tints` keep a colour in a cache. The swatch of an ink is the last of its
`tints`.

Ask `spot_colours` again when the output profile or the choice of layers (`o.render.layers`)
changes; `ifpdf_render::OutputDependence` does not tell. The window and k are not read, so the
tiles of a page share one set.

The output profile in `o.render.profiles` is the caller's choice. A suggested order: the profile
the user chose; the page's own output intent (`Document::page_output_intents` of `ifpdf-model`,
an empty list where the page has none; ISO 32000-2, 14.11.5, uses it for that page in place of
the document's); the document's (`Document::output_intents`); your default, shown as assumed.
Pass over a step without a CMYK profile. Where the page names an intent and it was passed over,
mark the picture as assumed too, whatever serves after it. Among several intents of one list the
standard leaves the choice open; one rule is the first `GTS_PDFX` intent with a CMYK profile,
else the first with one.

The command line has no user to ask, and goes by the file only where a standard says so: on the
CMYK devices and in the print proof a file that claims PDF/X goes through its one `GTS_PDFX`
intent, and takes a page's own intent only under a claim of PDF/X-6; any other file goes through
the built-in profile ([Ghostscript compatibility](compatibility.md), "Differs by the standard").
On the RGB and gray devices the command line also chooses between the print proof and the colour
space of the device by the file ([output formats](output.md#rgb-and-gray-devices)). A caller may
choose otherwise: the library keeps the built-in set and the function you call, whatever the file
claims.

The spot ink conversion of `ifpdf-inks` is the exception, since it writes new numbers into the
file. An ink whose alternate is Lab, CalRGB, CalGray, ICCBased RGB or gray, DeviceRGB or
DeviceGray becomes DeviceCMYK under `Destination::Render` (`plan`, `plan_with`) without a map
of alternates. For a file that claims PDF/X the numbers are those of the profile of its one
`GTS_PDFX` output intent, and an ICCBased alternate of four components equal to that profile
is written as DeviceCMYK; one equal only to the built-in profile stays. Where the condition
cannot be used (no such intent or several, no profile in it, a profile that is damaged or is not
a CMYK output profile, or a page with an intent of its own under a claim of PDF/X-6) these
inks stay in their alternate. A file without a claim goes through the built-in profile.
The other cases that stay are listed in [diagnostic codes](codes.md) at
`inks.convert_not_cmyk`. In a transparency group or page group whose colour space is not CMYK,
a converted object is composed from CMYK rather than from the alternate, so its colour can
differ by a few levels.

What the picture is good for: on average it is nearer to print than the sum of CMYK recipes of
`compose`. That is not claimed for solids, spot inks over black, coloured substrates, or pale,
covering and metallic inks. A known limit of the inks shown as `Colour`: orange with cyan comes
out green where print is brown.

### A print profile of five to seven inks

A print profile with the further inks of the press, such as orange, green and violet, takes
their overprint from its own tables. `ScreenLink::with_profile(profile, process, threads)` is
the link of such a profile, given as bytes; it takes the place of `ScreenLink::new` in step 2.

- `process` has the channels of Cyan, Magenta, Yellow and Black in the profile, in this order,
  from 0. `ifpdf_icc::Profile::colorants` gives the names of the channels in their order, from
  the tag `clrt`, and `None` where there is no usable tag: then the order is yours to tell.
- In `show` the process planes stay `Process`, and a spot plate that is one of the further inks
  of the profile is `Channel(n)`. Which ink name is which channel is yours to match. A channel
  no plane is shown as is 0. The other spot inks are `Colour` and multiply the picture as before.
- The profile enters the picture alone. The plates are still those of `preview_plates_max_k`
  under the CMYK output profile of `o.render.profiles`: no further ink is made up for other
  colours of the file.
- Take the colours of the spot inks from `link.spot_colours(doc, page, &o)` in step 1: it puts
  the CMYK definitions of spot inks through this profile; a definition of another kind, such
  as Lab, stays the same. `ScreenLink::recipe` goes through the profile too. For a link of
  `new` the method is `spot_colours` itself.
- Another choice for the further inks is another `show`, with the same link. Another profile
  takes a new link, `spot_colours` again and a new composite, with no new render.

The link is built on the calling thread, in 0.1 to 0.2 s, so keep it off the thread of the
window. A pixel without a further ink goes through a table, as in a link of `new`; one with
such an ink goes through the profile itself, and at the soft edge of an ink over a dark ground
a step of a few levels of 255 can show. The rendering intent is relative colorimetric, with
black point compensation. The black of the profile is found by its table from Lab to the inks
(`B2A0`); a profile without that table is shown without compensation, and its darks stay as
light as print is.

The profile must be of the output class, with five to seven channels; a CMYK profile is for
`ScreenLink::new`. Refused with `pdf.unsupported`, "screen profile: …": a profile that does
not read or link, of another class or number of channels, cut off, with a tag table that
points outside it or has an empty entry, or with an empty or inverted table. Refused with
`render.options`: a number in `process` that is no channel or is there twice; in `compose`, a
channel the profile has not or two shown planes of one channel, and `out` is then left as it
was. The memory limit of colour management is
`icc_memory`, as elsewhere.

## Errors

Every error carries a code of the [diagnostic codes](codes.md) page: `code()` on errors
of opening and saving, a `code` field on the errors of the other crates. The same code
is what the command line prints.

## Objects left out

A page drawn with broken data leaves out only what is broken: the object is not drawn, or is
drawn without the part the engine cannot use (a soft mask, a glyph, an image's own mask), and a
warning says so. `Rendered::omitted` lists each such object as a record: what the file asks to
paint, the reason id, the clause of ISO 32000-2 where the note names one, the code and text of the
warning born with it, its bounds in the page's default user space (may be larger than the
object), its object and its content stream with the operator's offset, and whether it is left out
wholly. A page with no record holds an empty set and no heap. Up to `Omissions::MAX` (1024)
records are kept in birth order, then counted by reason. The set is the same along the
resolution, the preview's k, threads, bands, passes and the kept store, with the four exceptions of
[objects left out](omitted.md#the-contract); a window reports on what it processes (the objects
that meet it, an image's samples inside it), and every other option may change the set. The
preview carries the set of the attempt whose raster it returns, and the command line prints a
`render.omitted` line per page with records and writes the records with `-sifPDFOmitted=<file>`
([objects left out](omitted.md)). `Rendered::repaired` lists the objects drawn while something the
file gives for them was skipped or replaced, each with the place of its cause
([objects drawn with a repair](repaired.md)). `Rendered::noted` lists, in the same type, the objects
concerned by two warnings that skip and replace nothing ([objects noted](noted.md)).

## Limits

Each entry function takes limits; `Default` gives the limits the command line uses, with
the exceptions the [limits page](limits.md) names. That page lists every limit, its
default and what it counts.

A document opened through the API reads no external stream file (a stream with `/F`,
ISO 32000-2, 7.3.8.2) until `Document::set_external_files` names the folder of the input
with `ExternalFiles::InFolder`; then only files inside that folder are read. A server that
takes untrusted files leaves it `ExternalFiles::Off`, the default. `ExternalFiles::Permitted`
reads only the files its list of `Permit` names, as the command-line keys
`--permit-file-read` and `--permit-file-all`: `Permit::file` one file, `Permit::folder` the
files directly in a folder, `Permit::below` every file below it, `Permit::list` the text of
such a key. Its field `folder` only locates a relative name; the folder itself is read when
`Permit::below` names it. `ExternalFiles::Anywhere` reads any local file, as `-dNOSAFER`, and
is not for untrusted input. What a server has to know is in
[Untrusted input](cli.md#untrusted-input).

## Determinism

The same build, the same input and the same options give the same bytes, as described
in [output files and determinism](output.md#determinism). The number of threads does not
change the output.

## Threads

Functions that take `ifpdf_host::Resources` use its `threads` and its memory limit of
page rendering. `Resources::default()` is one thread and 4 GiB;
`Resources::for_machine` takes the number of cores and the physical memory and gives
all cores and ¾ of the memory, as the command line does with `ifpdf_host::physical_memory()`:
¾ of physical memory, or of the cgroup memory limit on Linux when it is lower.
A large sheet does not fit 4 GiB as a whole page. `ifpdf_render::render_rows` with
`Options::pass_bytes` set to `u64::MAX` and `Options::free_restart` to `true` draws it in passes
within them; `ifpdf_render::render` needs the `memory` of `Resources::for_machine`. How much, and
which other limit to raise, is told in [Limits](limits.md#in-a-library).
A render's `threads` also decode a baseline JPEG with restart markers in bands, with the same
bytes as one thread.
Where a page renders in one band (no window, and a band tall enough to hold it), the
walks of large image draws over their device pixels also run ahead on `threads - 1`
workers, with the paints in content order on the calling thread and the same bytes as one
thread. The workers hold at most 4 MiB of walked rows per draw plus 1 MiB for each worker, and
a draw goes to them only where `limits.memory` leaves that much above the live bytes.
The same walks of large skewed image draws (neither upright nor turned by a quarter turn)
run ahead on `threads - 1` workers also where the page takes the fill list and where
`Options::window` is set, beside the workers of the fill list's own bands, so a call may
run up to `2 * threads - 1` threads. The workers hold at most 32 MiB of walked rows per draw,
and a draw goes to them only where `limits.memory` leaves at least 32 MiB plus 5 MiB for each
worker above the live bytes; the bytes, `Err` values and notes do not change.
On a page drawn with compositing (transparency, for example) the workers make the whole rows
of such a skewed draw, their colors included, in place of walking them, where its decoded rows
are already in memory (`Options::kept` holds them) and it is not one of the images named below
as converted on the calling thread; the calling thread then only puts the rows in content
order. The workers hold at most 32 MiB of made rows per draw and up to about 1.3 MiB each for
a page of four inks, more with spot inks, and a draw goes to them this way only where
`limits.memory` leaves that much above the live bytes. The bytes, `Err` values and notes do
not change; `Spent::memory` may differ between thread counts and between runs.
Upright and quarter-turned draws there are walked on the calling thread, but the same
workers convert the colors of their rows ahead, so one window over a page of images uses
more of the threads it is given. This applies to draws that paint at least 32,768 image
samples, whose decoded rows are already in memory (`Options::kept` holds them), in a gray,
RGB, CMYK or ICC-based space or an `Indexed` space over one. An image of one component and at
most 8 bits a sample needs no such workers: a draw of it converts each sample value at most
once. Its colors are still converted ahead where it has a `/Mask` image, where it is a JPX
image with a color key over its coded values, and where it is quarter-turned on a page drawn
without compositing, which only a `Process::Cmyk` render does. The calling thread converts
images in Separation, DeviceN or Lab (an ICC-based space with a Lab profile too, and one with a
`/Range` other than [0 1] where a non-Device `/Alternate` stands in for its profile or under
`Indexed`), `Indexed` images with a short table, 8-bit
`Indexed` DeviceRGB images screened to `tiffsep1` plates (`Options::screen`), images smoothed
by `/Interpolate` (but see the filter's own workers below), and rows decoded in the call itself. It also converts images whose color
conversions raise a count of `Spent::color`: an image under a `/UseBlackPtComp` ON or OFF that
goes against `Options::bpc` (`bpc_key`), a Device image that takes the CIE-based space of a
group (`group_cie`), an image at Perceptual or Saturation whose ISO 18619 link differs from the
Little CMS one (`bpc_iso`). The rest of an image after a color that leaves a warning is its
too, and so are images so wide that one converted row could take over 32 MiB. The workers hold
at most 32 MiB of converted rows per draw and a color map each (1.6 MiB for an RGB image on
four plates), only where `limits.memory` leaves that much above the live bytes; the bytes,
`Err` values and notes do not change, and `Spent::memory` may differ by a few bytes between
thread counts.
The pixels of a mesh shading (types 4 to 7) are computed on the `threads - 1` workers too,
also where a page renders in one band without a window. This applies where at least 32,768
painted pixels of the mesh are computed together and `limits.memory` leaves 8 MiB plus 16 KiB
for each worker (336 KiB for a mesh of types 6 and 7) above the live bytes. The calling thread computes them itself in Lab and in an
ICC-based space with a Lab profile or a `/Range` other than [0 1], for example. A Separation or
DeviceN space goes to the workers, with its tint transform too, but where a call of the tint
transform for each of those pixels could pass `function_ops`. The plates, notes and errors do
not depend on the number of threads.
The rows of a large image or stencil mask smoothed by `/Interpolate` are filtered along their
length on the `threads - 1` workers too, where a page renders in one band or takes the fill list,
with or without `Options::window`. The calling thread decodes the image, filters down the columns
and paints. The rows go to the workers in batches of at most 1,024 rows and 4 MiB of image data,
and a batch goes only where it has at least 262,144 pixels that the filter reads. It applies only
where `limits.memory` leaves above the live bytes room for 6 MiB, one batch, the filter and one
row for each worker; otherwise the calling thread filters the rows, and nothing is refused. Where
an image is converted before the filter
([compatibility](compatibility.md), "Colour spaces and image keys"), these workers convert the
colors of its rows too: the calling thread converts the first row, and a batch goes to them only
where it has at least 32,768 pixels that the filter reads, with room for a color map for each
worker as well. An `Indexed` image converts its table once, and the calling thread converts the
images named above as converted on it and those whose colors leave a warning. The output, notes
and errors do not depend on the number of threads; `Spent::memory` may.

`preview_plates_max_k` also averages its k × k blocks on up to `threads` threads, with the
same plates as one thread. Where it renders in several passes, it may keep up to 32 MiB of
rows, not charged to `limits.memory`, while the next pass renders.

`ifpdf_transform::Limits::threads` (default 1) is the number of threads, the calling one among
them, on which `ifpdf_transform::run` converts the tables of tint functions and the rows of
images of 32,768 pixels or more. Tint functions over Lab, and images in Lab or with a `/Matte`,
are converted on the calling thread. The bytes, warnings and errors do not depend on the number.

`ScreenLink::compose` runs on up to the `threads` given to `ScreenLink::new` or
`ScreenLink::with_profile`, the calling one among them, with the same bytes at any number;
every thread may share one `ScreenLink`.

The engine keeps no thread pool: a call spawns its worker threads and joins them before it
returns. A new thread starts at the system's default class, whatever its creator's class; on
macOS that is `QOS_CLASS_DEFAULT` (Apple's SDK header `sys/qos.h`). A worker takes the class of
the thread that made the call only when that class is below the default: on macOS
`QOS_CLASS_UTILITY` or `QOS_CLASS_BACKGROUND` (`qos_class_self()` of the caller, set on the
worker with `pthread_set_qos_class_self_np`, relative priority 0). A caller at the default class
or above it (`QOS_CLASS_USER_INITIATED`, `QOS_CLASS_USER_INTERACTIVE`) leaves its workers at
`QOS_CLASS_DEFAULT`, so an engine worker never runs above the default; the command line, whose
main thread in a terminal is `QOS_CLASS_USER_INTERACTIVE`, sees no change. On other platforms
the workers start as the system makes them. The output does not depend on the class, only the
scheduling does. A viewer keeps its interface responsive by calling the engine from a thread of
a lower class (`QOS_CLASS_UTILITY`, or `QOS_CLASS_BACKGROUND` for work the user does not wait
for) and by capping `threads`. `ifpdf_host::ThreadClass` is the helper the engine uses
(`current()` on the calling thread, `apply()` in a worker); a host that spawns its own threads
may use it in the same way.

## Annotations of a viewer

`annotations` in the options of `ifpdf-render`, `ifpdf-separate`, `ifpdf-preview`,
`ifpdf-geometry`, `ifpdf-text` and `ifpdf-content`, and in `ifpdf_info::Request`, chooses which
annotations a call draws or reads. The type is one, `ifpdf_model::AnnotationChoice`, re-exported by
each of them:

| Choice | Annotations |
|---|---|
| `None` | none; `/Annots` is not read |
| `Print`, the default | those a print shows, by the rule of Ghostscript |
| `Screen` | those Ghostscript shows with `-dPrinted=false`: neither Hidden nor NoView, a `Popup` only when it is open; replies and states too |
| `WithoutMarkup` | as `Print`, without the markup annotations and without `Popup` |
| `MarkupOnScreen` | as `WithoutMarkup`, and in their places in `/Annots` the markup annotations with neither Hidden nor NoView, without replies and states |

Every choice leaves out an annotation with the flag `Invisible` whose type ISO 32000-2, Table 171
does not list (Table 167), which Ghostscript shows ([compatibility](compatibility.md#differs-by-the-standard)).

Markup is the list of ISO 32000-2, Table 171, `Projection` included: comments, stamps, highlights,
drawings. A form field, a link or a watermark is not markup and is drawn as in a print. A reply is
a markup annotation whose `/IRT` is a dictionary, unless `/RT` is `/Group`; a state is a `Text`
annotation with a `/StateModel`.

A viewer needs two pages. `WithoutMarkup` is the page for every reading: ink values, lists,
measuring, so that a comment never counts as ink. `MarkupOnScreen` is the page to show. A broken
comment does not refuse the first one: an entry the choice does not draw is not judged, and an item
of `/Annots` that is no annotation is passed over with `pdf.annots`. A broken entry that is drawn
refuses the page, as in a print.

Under `MarkupOnScreen` a comment changes nothing outside its own marks: a marked content sequence
it leaves open ends with its appearance stream, and it cannot close one of the page. A page is composed (transparency) if any
of its annotations asks for it, drawn or not, as in Ghostscript, so
`ifpdf_render::Composes::new(doc, choice)` gives one answer for both pages. The exception is a
comment whose drawing alone brings the transparency; `markup_on_screen` then answers `Page`.

`ifpdf_geometry::markup_on_screen` tells which part of the page differs between the two:

```rust,no_run
use ifpdf_geometry::{MarkupArea, Options, markup_on_screen};

fn redraw(doc: &ifpdf_model::Document, page: &ifpdf_model::Page<'_>) {
    match markup_on_screen(doc, page, &Options::default()) {
        // Default user space: draw again the tiles that touch a box.
        Ok(MarkupArea::Boxes(boxes)) => println!("{} boxes", boxes.len()),
        // `MarkupArea::Page`, or an error: draw the whole page.
        _ => println!("the whole page"),
    }
}
```

Outside the boxes, each grown by two output pixels per side, the two renders have equal samples:
continuous tone, `ifpdf_render::Options::keys` at their default, all other options alike. `Page` is
the answer when a comment paints a spot ink, brings the transparency by its drawing alone, or paints
something without bounds, and for a document opened with `Document::open_gs_reading_stop`. The call
runs the comments only, not the page content, so its time does not depend on the length of the page
content. The boxes hold for every choice of layers.

One `KeptDocument` serves both pages: decoded images are shared, the records of a page are kept for
each choice apart.

## Layers of a viewer

A layer panel reads `ifpdf_info::Data`: `layers` gives each layer its `id` (`[num, gen]` of
the group), its states, `locked` (in `/Locked` of `/D`) and `counts` (false when its intent
makes the engine ignore its state when drawing). `layer_config` gives `/D`'s name, its
`order` and its radio groups `rb_groups`, or the refusal of `/OCProperties`. `order` is the
`/Order` tree listed flat: an entry's children are the entries that follow it with level + 1,
up to the next entry whose level is at most its own; an entry is a layer index or a label.

Each layer also carries `processing_step`: the group and the type of its `/GTS_Metadata`
(ISO 19593-1 processing steps, such as cutting or varnish) as the file writes them, in
`{"group": ..., "type": ...}` (`type` is `kind` in Rust; `ifpdf_info::ProcessingStepData`),
or `null`. The names are not checked against the lists of the standard; `type` is `null` when
the file gives none or it is not a name. A layer without `/GTS_Metadata` is `null` with no
note. An entry that is broken (not a dictionary, no group, a group that is not a name) is
`null` with a note (`info.value`, or the code of a read error); a type that is not a name
keeps the group and adds the note. Only layers listed in `/OCProperties` `/OCGs` are
reported.

`ifpdf_render::Options::layers` chooses what a render draws by: `LayerChoice::Document` (the
file's reading for a print, the default), `LayerChoice::Screen` (the file's reading for the
screen: `/AS` entries of the `View` event, by `/ViewState`, as Ghostscript reads them with
`-dPrinted=false`), `LayerChoice::Absent` (no optional content; it also draws a
document whose `/OCProperties` is refused), `LayerChoice::States` (a state per layer
`id`, the others as in the file), or `LayerChoice::Configuration` (such states with the intents
that decide which layers have an effect, for an alternate configuration). The page census follows the choice, so the inks of the
page are those of the drawing. `ifpdf_text::Options::layers` and
`ifpdf_separate::Options::layers` take the same choice for the text list and the plates. The engine
applies neither radio groups nor locks: the panel keeps those rules and passes the states it wants
drawn.

For a print, the `/AS` entries of the file apply over the states the user has now (ISO 32000-2,
8.11.4.5). `print_set` tells which layers they set: such a layer takes `print`, also where that is
the default state, and so does a layer whose `print` differs from its `default`; any other layer
takes the user's state. The second case has `print_set` false for one kind of layer, one that is
off in `/D` and stands in an `/AS` entry without a `/PrintState`: it is on in print, as in
Ghostscript. In `LayerChoice::States` list only the layers whose state now differs from
`default`. With none listed the print is that of `LayerChoice::Document`. A listed state is also
the one a membership dictionary reads, and for a layer of that kind the file's reading takes its
default state there, so listing every layer can change the print of a file nobody touched.

### Alternate configurations

`Data::alternate_configs` (the key `alternate_configs` of `ifpdf info`, `[]` without
`/Configs`) lists the entries of `/OCProperties` `/Configs` in order; in PDF/X-4 they are the
variants of a job. `/D` is not among them: it stays in `layer_config` and `layers`. Each entry
has `index`, its place in `/Configs` from 0 (an entry left out leaves a gap, with a note unless
it is null), `name`, `order`, `rb_groups` and `layers`: one element per element of
`Data::layers`, in that order, with `default`, `print`, `print_set`, `counts`, `locked` and
`unchanged`; and `intents`, the names of its `/Intent` (`View` without the key). An entry
without `/Order` or `/RBGroups` has those of `/D`, an explicit `[]` is empty. Without `/Locked`
nothing is locked: the locks of `/D` do not apply.

To draw an entry, pass `LayerChoice::Configuration` with the states of all its layers, since one
left out follows `/D`, and with its `intents` as bytes (`ifpdf_info::name_bytes` turns a name of
the report back). The states are `default` for the configuration as opened and `print` for the
picture of a print. `unchanged` is true for a layer that `/BaseState` `/Unchanged` leaves alone:
where the user has set such a layer, pass the user's state instead of `default`. For a print of
layers the user has changed, pass `print` where `print_set` is true or `print` differs from
`default`, and the user's state elsewhere.

The `print` of an alternate follows ISO 32000-2 (8.11.4.4), that of `/D` applies `/AS` as
Ghostscript does. A
layer that an `/AS` entry for `/Print` names and that has no state for it keeps its state in
an alternate and is on under `/D`, so one dictionary can print differently in the two places. Of
the categories of `/Category`, `/Print`, `/View` and `/Export` are read in an alternate, by
`/PrintState`, `/ViewState` and `/ExportState`: the layer is on when every state it has for them is
on, over all the `/AS` entries that name it. Another category gets a `pdf.oc` note. Under `/D`
the categories are not read, as in Ghostscript.

A layer has an effect under an entry when one of its intents is among the `intents` of the entry,
or when the entry has `All` (8.11.2.3); one without an effect counts as on. `counts` of a layer of
the entry says so, and `counts` in `Data::layers` stays about `/D`. The two rules differ in two
points. A layer whose `/Intent` has only a second-class name, or names by reference, follows its
state under `/D` and can have no effect under an equal entry. An `/Intent` of `/D` other than
`/View` leaves the intents of the layers out of account, as in Ghostscript, so every layer follows
its state; under an equal entry only the layers that share an intent with it do.

Ghostscript does not read `/Configs`, and the engine draws nothing by it unless the host passes
the states. `ifpdf_model::Layers::alternates` gives the same list without the information
report.

### Inks of each layer

`ifpdf_info::info_request` with `Request::layer_inks` set to `true` fills `Data::layer_inks`
(`null` otherwise, and always `null` from `info`, `info_with` and `info_cancellable` and in the
output of `ifpdf info`). It is a list of `LayerInks { layers, inks }`: `layers` holds the indexes
into `Data::layers`, ascending, of the layers a painting is under; `inks` lists the inks painted
under exactly that set, by name, each with its `pages` as ranges. The entries are ordered by
`layers` (`[]` first), the inks by the bytes of their name. The empty set `[]` holds what is
painted outside every layer. A viewer needs it: the ink of a processing step is one that
content outside the step's layers does not use (ISO 19593-1 §6.3.3). Ink names are those of the
other fields of `Data`, and the painted spaces and inks are counted as `Screening` counts them.

The layers of a painting are all those in effect at it: every enclosing `BDC /OC` mark, also one
a form leaves open for its caller, the `/OC` of the form being run, the `/OC` of an image XObject
it paints, and, for an annotation, the `/OC` of the annotation and of its appearance stream. An
`/OC` that is a membership dictionary names the layers of its visibility expression `/VE`
(ISO 32000-2, 8.11.2.2), without one those of its `/OCGs`, whatever its `/P` policy. A group that is not listed in `/OCProperties` `/OCGs` is not a layer
and adds nothing to a painting's set: a painting under no other layer is in `[]`. A tiling
pattern cell, a Type 3 glyph and a soft mask group add no layers of their own: they take those in
effect at the painting operator. Paintings inside a
soft mask group are not counted, and neither are those of a Type 3 glyph in an invisible text
rendering mode.

Every painting counts whatever its print state: content that optional content hides, and a form
XObject, an image XObject or an annotation appearance whose own `/OC` hides it. A page where
optional content hides something is therefore run a second time with every optional content
shown, and only its layer facts are kept: the rest of that run, notes included, is dropped. A
page where nothing is hidden is run once. An annotation that its `/F` flags or the engine's
reading leave out of print is run by neither: its flags are not a layer state. If the second run
fails on the page (a limit, for example), the page keeps no layer inks and gets one note with the
code of the error: `layer inks of the page not recorded: the run with every optional content
shown failed: <error>`; the page itself does not fail.

With `layer_inks` on, no field of `Data` other than `layer_inks` changes, with these exceptions.
The second run and the runs of forms, glyphs and pattern cells again under another set of
layers are work, and the work counts toward the call ceiling: near it, later pages may land in
`unread` and profiles of drawing may stay unread, each with its `info.limit` note, where the
call without the switch reads them. A page whose runs again, under other sets of layers, go
past the memory or operator limits of a run fails with the run's limit error, as
`Screening::Boxes` can already make it. The second run reads objects the first never reads, so
`Document::repair_warnings()` after the call may list repair warnings of hidden objects; `Data`
does not carry that log.

The call holds at most `ifpdf_info::LAYER_ITEMS` (1 048 576) items for `layer_inks`: a set costs
1 plus its length, a pair of set and ink 1 and one more for each 64 bytes of the ink's name, a
page range 1. What needs a further item is not recorded, with one `info.limit` note: `layer inks:
more than 1048576 items (sets, inks, page ranges) in the call; what needs further ones is not
recorded`. A painting is recorded whole or not at all, and a page that fails gives its items back.
The call also goes through at most 67 108 864 names of colour spaces and layers for `layer_inks`.
Past that nothing more is recorded, and one `info.limit` note names the page from which the list
is not complete.

### Inks that are zero everywhere

`painted` says that a page has a painting that marks an ink by its colour space, group or blend
mode, not that the ink gets anything: `1 0 0 0 k` paints Cyan with 1 and the other three with 0.
`ifpdf_info::info_request` with `Request::ink_values` set to `InkValues::Colors` fills
`Data::ink_values`, which tells the inks by the values the paintings give them. Without it the key
is absent, also in the output of `ifpdf info`. It came with the data schema number 20 (was 19).

Set three more fields of the request:

- `extent`: `Some(ifpdf_inks::extent)`, the evaluator of the functions of shadings. Without it the
  inks of a shading with a function are "not known".
- `output_profile`: the decoded bytes of the profile the plates are drawn in, the `output` of
  `ifpdf_render::Profiles::new`, for example `Profiles::default().bytes().output`. An ICCBased
  colour or group in these bytes is then read as DeviceCMYK. Without the field every ICCBased one
  counts as converted, so less is known. Bytes other than those of the drawing can make `zero`
  false.
- `white`: `Some(ifpdf_inks::white)`, the converter of the white of a colour space. With it and
  `output_profile` a painting in the white of DeviceRGB, CalRGB, CalGray or Lab is `zero` for the
  process inks that this white leaves without ink. Without it such a painting is "not known". It
  is asked only for the exact white (`1 1 1 rg`), under the initial rendering intent and
  `/UseBlackPtComp`, and for at most 64 spaces in a call, none of them behind a dictionary key of
  more than 128 bytes. The white of an ICCBased space stays "not
  known". Black point compensation (`ifpdf_color::Options::bpc`) can be on or off: the plates that
  are `zero` stay at zero with both. Leave the field out if the plates are drawn with other gray or
  RGB profiles than the built-in ones, or with other colour options that are not the default:
  `zero` can be false there.

What is told of the process inks holds for these plates and no others:

- the output profile is also the source of DeviceCMYK (`cmyk` and `output` of `Profiles::new` have
  the same bytes), and no device link, no proof and no colour keys by object are used, so
  DeviceCMYK and DeviceGray reach the plates as written;
- transparency is drawn, not left out with `-dNOTRANSPARENCY`;
- `Options::unavailable` is empty: the tint of an ink made unavailable goes to the process plates.

What is told of a spot ink that has a plate holds for other plates too.

`InkValueData` has these lists; pages are ranges, as elsewhere in `Data`:

- `inks`: for each ink the pages where it is `above` zero in some painting, `zero` in every one,
  or `unknown`. A page is in one of the three: `above` goes before `unknown`, `unknown` before
  `zero`. `above` is told of the colours, not of the plate: a clip, a painting of no area or a
  later painting can leave the plate empty.
- `set` of a process ink: the pages whose content chooses a colour space with the ink, painted in
  or not, hidden content included. An RGB, Lab or converted ICC colour sets all four, as it paints
  all four. A space that is only listed in the resources is not set, and neither is the DeviceGray
  a page begins with while nothing is painted in it. It is `null` for a spot ink and for `All`,
  whose record in `Data::inks` has `plates`.
- `layers`: with `Request::layer_inks` the same by set of layers, as `Data::layer_inks`; `null`
  without it.
- `hidden_spots`: the spot inks with their definitions that only hidden content has, and that have
  no record in `Data::inks`. Where that content meets a bound of the ink definitions, definitions
  and equivalents can be missing here, and an `info.limit` note that names `ink_values.hidden_spots`
  says so.
- `missing`: the pages that the lists tell nothing of: those not read, and those past the two
  bounds on the names of colour spaces below. `missing_hidden`: the pages whose hidden content was
  not read, so that `layers`, `set` and `hidden_spots` can lack something of them.

A page is told by three rules:

- An ink is in use where it, or the ink `All`, is in `above` or `unknown`. `unknown` means "show
  it". For a choice of layers join the entries of `layers` whose layers are all on.
- An ink that is in none of the three lists of a page, or in `zero` alone, gets no ink there, while
  `All` is in neither `above` nor `unknown`.
- For a page in `missing` or `missing_hidden` fall back to `painted` and `layer_inks`, and take all
  four process inks as in use.

`painted` can name an ink that is in none of the three lists: it compares a profile with that of the
output intent (the first with `/S /GTS_PDFX`, else the first), `ink_values` with `output_profile`.
The other way round, `above` can name a spot ink that `painted` leaves out: it is told of the colours, and a
group can convert the spot.

Not known are the inks of:

- a colour in DeviceRGB, CalRGB, CalGray or Lab, but for a white that `white` answers for;
- a colour in an ICC profile other than the output one, white too;
- an image with samples;
- a mesh whose `/Decode` does not settle the values;
- a shading with a function that has no answer.

The four process inks are also not known where a painting

- has a blend mode that does not keep white (ISO 32000-2, 11.7.4.2), such as Difference;
- stands in a transparency group of another colour space; in a DeviceGray group only Black is not
  known. A form group that is not isolated has the space around it;
- has a spot ink without a plate.

With the switch on, the rest of the report equals the report without it, but for what more work
does. A form, glyph or pattern cell runs again under a colour with other values that is new to it,
and a page where optional content hides something is run a second time. The `matrix` of a form in
`Data::forms` can then differ in its last digits. The work counts as described under
[Inks of each layer](#inks-of-each-layer), and a page near the bounds of a run or of
`Request::forms` reaches them sooner.

One second run serves `ink_values`, `layer_inks`, `forms_hidden` and `features_shown`. If it fails
or is not made, the page is in `missing_hidden` and a note that begins with `ink values:` says why.
`layers` holds at most `ifpdf_info::LAYER_ITEMS` items, counted as for `layer_inks`, but that an ink
with a long name costs 1 more for each 64 bytes of it; past them it is an empty list, every page is
in `missing_hidden`, and one `info.limit` note says so. The work of the functions, of the tables, of
the whites and of the profiles compared counts to `decoded` of `Limits::ceiling`, and so does the
reading of the objects of a shading, of its functions and of a table with what its filters refer to:
1024 for each object and for each function, and 256 for each array item or dictionary pair of an
object and for each number of a function. What no longer fits is "not known". Shadings, and
inline images with a space written in their own dictionary, in DeviceN spaces of more than 31 names
are read until these make 1048576 names in a call;
the pages that paint more of them after that are in `missing`, with an `info.limit` note. So is a
page whose DeviceN spaces of more than 31 names and Indexed spaces together hold more than 1048576
names, those of `/Colorants` and `/Process` counted, a long name once more for each 64 bytes.

```rust,no_run
use ifpdf_host::Cancel;
use ifpdf_info::{InkValues, Request, info_request};
use ifpdf_model::{Bytes, Document, Limits};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let profiles = ifpdf_render::Profiles::default();
    let mut request = Request::default();
    request.ink_values = InkValues::Colors;
    request.output_profile = Some(profiles.bytes().output);
    request.extent = Some(ifpdf_inks::extent);
    request.white = Some(ifpdf_inks::white);
    let report = info_request(&doc, &request, &Cancel::new())?;
    for ink in report.data.ink_values.iter().flat_map(|values| &values.inks) {
        println!("{}: above {:?}, not known {:?}", ink.name, ink.above, ink.unknown);
    }
    Ok(())
}
```

### Features with every layer shown

`features` of a page in `Data::pages` can lack what optional content hides: an image XObject,
a form XObject or an annotation appearance that its own `/OC` switches off is not read. A viewer
that draws with a choice of layers may draw that content. `ifpdf_info::info_request` with
`Request::features_shown` set to `true` fills `Data::features_shown` with the features of such
pages with every optional content shown. It is `null` otherwise, and always `null` from `info`,
`info_with` and `info_cancellable` and in the output of `ifpdf info`. `Data::features_shown` came
with the data schema number 16 (was 15).

It is a list of `ShownFeatures { pages, features }`, ordered by first page: `pages` as ranges,
`features` the names used in `features` of `Data::pages`, in the same order. Pages with equal
lists share an entry. For each page:

- No entry, and the page was read without an error: optional content hides nothing on it, and
  `features` of its entry in `Data::pages` is the full list.
- An entry with a list: the features of all content of the page, what prints included. Whatever
  layers are on, what is drawn is a part of what the list covers.
- An entry with `features` of `null`: optional content hides something, and the run that gives
  the list failed or was not made. A note says why.
- A page with `error`, or one in `unread`, has no entry: its features are not known.

So before drawing with a choice of layers, take the list of the page's entry if there is one,
else `features` of the page. For example, `ImageFilter::Off` ([Image sample
values](#image-sample-values)) can differ from `ImageFilter::Document` only where that list has
`image_interpolate`, `image_smask_interpolate`, or `tiling_colored` or `tiling_uncolored`
together with `image` or `inline_image`; `ImageFilter::Greatest` ([Lone dots and faint
tints](#lone-dots-and-faint-tints)) can differ from it on any page with an image. An annotation that its `/F` flags or the engine's
reading leave out of print is in neither list, as for the inks of each layer.

The list comes from a second run of the page with every optional content shown, under the same
page limits. One second run serves `features_shown`, `layer_inks` and `forms_hidden`: beside
either of the other two the switch costs no run, on its own one more run of each page where
optional content hides something. Without `layer_inks`, the work of these runs is summed apart
from the call's work and checked against the call ceiling (`ifpdf_info::Limits::ceiling`)
before each of them: past it, the later pages that hide something get `features` of `null`, and
the report gets one `info.limit` note, `features: the runs with every optional content shown
passed the call work limit: ...; the features with every optional content shown on pages
<n>–<count> are not given`. With `layer_inks` on, the second runs count toward the call ceiling
as described under [Inks of each layer](#inks-of-each-layer). If the run fails on a page, the
page gets one note with the code of the error: `features: the features with every optional
content shown are not given: that run failed: <error>`; the page itself does not fail.

With the switch on, the report without `features_shown` and the `features:` notes equals the
report without the switch (`layer_inks` off or on in both). The second run reads objects the
first never reads, so `Document::repair_warnings()` after the call may list repair warnings of
hidden objects.

## Paints left out by name

A viewer that hides one object to show what lies under it, or draws one object alone, names the
paints it wants left out: `ifpdf_render::Options::left_out`, a set of `ifpdf_content::PaintName`,
empty by default. The set is collected from any iterator of names
(`names.into_iter().collect::<PaintNames>()`); order and repeats do not count. The previews of
`ifpdf-preview` take it from `PreviewOptions::render`.

**The name.** A caller walks the page with an `ifpdf_content::Interpreter` and a `Sink` of its own and
reads each name from the events. `operator` is the last span of the `Paint`, equal to the span of its
`Operator` event; a `Do` is named by the span of its own event. `within` holds the spans of the `Do`s
whose forms are open, the outermost first: of each, the `Do` whose event came directly before `enter`
with `Scope::Form`. A `Do` of an image, or a hidden one, is followed by no `enter`, so the sink forgets
it at the next operator and at `Scope::Annotation`. `annotation` is `annotation.index` of
`Scope::Annotation`, or `None` for the content of the page; the appearance stream itself adds nothing to
`within`. So one copy of a form placed many times is left out alone. A name is good for one page of
one document: after an edit the spans are others.

Walk as the render does, or paints it draws have no name in your walk: the same choices of layers and
annotations, `Interpreter::set_gs_reading(true)`, and `Interpreter::set_viewer_appearances` with the
value of `Options::viewer_appearances` (`true` by default). Both are off in a new `Interpreter`.

**What goes.** The whole operator: the fill and the stroke of `B`, all of a `TJ`, all that a `Do` draws,
a group with its opacity, blend mode and mask. A group is composed of its other elements; in a knockout
group a paint left out knocks nothing out. A name that no paint of the page has does nothing.

**What goes on.** The page is otherwise drawn as if the paint put down nothing. A path with `W` still
clips, a text still moves the pen and in the text rendering modes 4 to 7 still clips, and the graphics
state holds for the paints after.

**What has no name.** The inside of a tiling pattern cell, a Type 3 glyph procedure and a soft mask
group: it goes with the paint that uses it. An annotation as a whole: name its paints and `Do`s. An
annotation without `/AP` whose appearance is made in pieces has spans that start again in each piece,
so one name may take several of its paints.

**What stays of the page.** The plates, the way the page is composed and its refusals are those of
the whole page, whatever is left out. A plate whose objects are all left out stays in the list, at
zero, so the ink list of a viewer does not jump; hiding the only transparent object does not change
its neighbours; a page refused for one object is refused without it too.
[`Rendered::output_dependence`](#object-cmyk-profiles-and-a-new-output-profile) may say "yes" for a
paint left out, never a wrong "no". `Rendered::omitted` and `Rendered::repaired` hold no record of a
paint left out, with one exception: the record that an inline image took in the content after it
speaks of that content and stays. `Rendered::warnings` may still name a paint left out.

**The objects and the text of the page.** `ifpdf_geometry::Options::left_out` and
`ifpdf_text::Options::left_out` take the same set, so what is hidden on the screen is not snapped to,
outlined or read, and covers no glyph for `Glyph::shown`. Both walks run with the settings named above.
The objects that are left are numbered anew: an index found with one set does not name an object of
another. `ifpdf_geometry::markup_on_screen` does not read the set.

**What a change costs.** With a [`KeptDocument`](#repeated-renders) a new set costs one walk of the
page and one drawing, for one name or for a thousand, where the store keeps the page's ink list: the
ink list, the decoded images and the colour links serve every set. Page records are kept per set, so
the way back to an earlier set is served while its record lives. The names count against the limit
of the store, once for the records that share one `PaintNames` and its clones: build the set once
and clone it for every tile. A viewer that keeps finished tiles itself has to put the set into the
key of a tile.

## Forms of a page

A page's own `/PieceInfo` can hold little while an application keeps its data in the
`/PieceInfo` of a Form XObject the page paints (ISO 32000-2, 14.5). `ifpdf_info::info_request`
with `Request::forms` set to `true` fills `Data::forms` with every Form XObject the pages
paint, and where. It is `null` otherwise, and always `null` from `info`, `info_with` and
`info_cancellable` and in the output of `ifpdf info`. `Data::forms` came with the data schema number 13 (was 12); the `parent` of a placement came with 15 (was 14).

`Data::forms` is a list of `FormData`, ordered by `id`:

- `id`: the form's object, `[number, generation]`;
- `bbox`: its `/BBox` in form space, `[left, bottom, right, top]`, normalised: `/BBox [50 50 0 0]`
  gives `[0, 0, 50, 50]`;
- `piece_info`: whether the form dictionary has a `/PieceInfo` key;
- `placements`: each painting of the form, by page and then in the order the page paints
  them. A form painted twice has two placements. With `forms` on and no form painted the list is
  `[]`.

A `FormPlacement` holds the `page` (from 1), the `matrix`, `oc` and `parent`. `matrix` takes form space to
the page's default user space: the form's `/Matrix` times the current transformation matrix at the
`Do` (ISO 32000-2, 8.10.1), as six numbers. For a form painted inside another form, the matrix
holds every enclosing placement, so it is the matrix from the nested form's space all the way to
the page, not to its parent. For an annotation's appearance stream it is the stream's `/Matrix`
times the matrix that maps the appearance onto the annotation's `/Rect` (12.5.5).

`parent` links a placement to the one that encloses it, so a caller can rebuild the nesting of
the forms on a page. It is `null` for a form the page's content paints and for an annotation's
appearance stream. Otherwise it is a `FormParent` with `form`, the enclosing form's `id`
(`[number, generation]`), and `placement`, the index from 0 of the enclosing placement in that
form's `placements`. A form nested in an appearance stream links to the appearance's placement.
Where the census places a repeat of a form from the form's first painting (see below), the forms nested in
the repeat link to the repeat's own placement, not to the placement it was copied from.

The enclosing placement is always listed, on the same page as the placement that links to it,
and before it in the order the page paints: a placement that is not listed lists no form nested
in it. No link passes through a form that is not listed, such as one inside a pattern cell. The
index refers to the `placements` of the same report. `Request::forms_hidden` adds placements, so
the same placement can have a different index in a request with it and in one without.

`oc` is the optional content in effect at the `Do`, outermost first, and `[]` when there is none.
Its entries are every `BDC /OC` level open at the `Do`, the `/OC` of every form that encloses
it, the `/OC` of an annotation and of its appearance stream, and the form's own `/OC`, each one
whose value the engine evaluates as optional content. One it does not evaluate is drawn and gives
no entry: a `BDC /OC` whose property is a direct dictionary, is missing or is not a dictionary,
and the `/OC` of a form or of an appearance stream that is not a dictionary. An entry
(`FormOc`) holds the dictionary's `object` (`null` for a direct dictionary), `membership` (`true`
for an optional content membership dictionary, `/Type /OCMD`) and `layers`: indexes into
`Data::layers`, ascending. A group names its own index; a membership dictionary names the groups
of its visibility expression `/VE`, without one those of its `/OCGs`, whatever its `/P` policy. A group that `/OCProperties`
`/OCGs` does not list is no layer: its entry stays, with its `object` and `layers` of `[]`. A
viewer ties a form to its layer, and so to the layer's `processing_step`, through `layers`.

An entry also holds `printed` and `expression`; both came with the data schema number 16 (was
15). `printed` says whether content under this entry prints, as the engine draws the page for
print: a group by its state for print, a membership dictionary by its visibility expression,
without one by its `/OCGs` and `/P` (ISO 32000-2, 8.11.2.2). A placement prints when every entry of its `oc` has `printed` of `true`
(8.11.2.1), and one with `oc` of `[]` prints. `layers` alone does not tell this: a membership
dictionary with `/P /AnyOff` over one layer prints exactly when that layer is off. `printed` is
`null` when it could not be read.

`expression` is `true` when a membership dictionary has a `/VE` other than
null (a reference to null or to a missing object counts as no key, 7.3.10; one that cannot be
read gives `true`), and always `false` for a group. It says only that there is a `/VE`:
`layers` and `printed` follow it when it is a visibility expression, and one that is not is
passed over for `/OCGs` and `/P` (8.11.2.2).

`printed` is for the file's own reading. For another choice of layers, `Document::chosen_layers`
gives the `Layers` of that choice, and its `visible` answers for the `object` of an entry; an
entry with `object` of `null`, a direct dictionary, has no object to ask about.

What is listed: every Form XObject the census runs on a page that `Data::pages` reads without an
error, those nested in other forms included, and the appearance streams of the annotations the
census runs. What is not listed:

- A form inside a tiling pattern's cell. It is painted once for each tile, and the content gives
  no placement per tile. A form that the page also paints by `Do` outside the cell is listed there.
- A form inside a Type 3 glyph procedure. It is part of the glyph's shape, painted at each glyph
  shown.
- A form inside a soft mask's group. The group gives mask values and is not painted.
- A form on a page that fails or lands in `unread`.
- The own appearance the engine builds for an annotation without `/AP`. It is no Form XObject of
  the file and has no id.
- A form that optional content hides (its own `/OC` is off, or it stands in hidden marked content),
  unless `Request::forms_hidden` is set. Content that a hidden form nests is not listed either.

A placement whose matrix is not finite is not listed. Under a placement whose matrix cannot be
inverted, the forms nested in it are not listed.

`Request::forms_hidden` (default `false`) is read only with `forms`; alone it changes nothing.
With both on, the forms that optional content hides are listed too, with their `oc` naming the
layers that hide them: a viewer finds the forms of a die's layers although the layers are off by
default. A page where optional content hides something is run a second time with every optional
content shown, and its forms come from that run. One second run per page serves
`forms_hidden`, `layer_inks` and [`features_shown`](#features-with-every-layer-shown)
together. If that run fails on a page, the page lists
the forms of the first run and gets one note with the code of the error: `forms: forms that
optional content hides are not listed: the run with every optional content shown failed:
<error>`.

A form that the page paints more than once under one state is not run again for each placement:
the census places the repeats from the first run, so `forms` costs one record per `Do` of a form
(repeats included; a repeat's nested forms are not recorded again) and one matrix product per
placement. The matrices equal those of a run that skips nothing, up to rounding
of floating-point numbers.

With `forms` on, no field of `Data` other than `forms` changes; the report's notes may gain the
ones below.
Without `layer_inks`, the work of the second runs of `forms_hidden` is summed apart from the
call's work and checked against the call ceiling (`ifpdf_info::Limits::ceiling`) before each second run: past
it, the later pages list the forms of their first run, and the report gets one `info.limit` note,
`forms: the runs with every optional content shown passed the call work limit: ...; forms that
optional content hides on pages <n>–<count> are not listed`. `features_shown` shares these runs,
their sum and the check, and gets its own note. `forms_hidden` changes no other field near
the ceiling. With `layer_inks` on as well, the second runs count toward the call ceiling as
described under [Inks of each layer](#inks-of-each-layer). The second run reads objects the first
never reads, so `Document::repair_warnings()` after the call may list repair warnings of hidden
objects; `Data` does not carry that log.

The call holds at most `ifpdf_info::FORM_ITEMS` (1 048 576) items for `forms`. On one page a
form recorded costs 1 and each placement the page's expansion visits costs 1; in the call each
placement listed costs 1. Each also costs 1 for each of its optional content entries and for each
layer they name, and each read of the layers of an entry costs 1 plus their count. The elements
of the `/OCGs` and `/VE` arrays read for the entries are bounded by the same number in a count of
their own. What needs a further item is not recorded or listed, with one `info.limit` note for
each bound in the call:

- `forms: more than 1048576 items (form regions, placements, optional content) on page <n>; the
  rest of its forms are not listed`, on that page;
- `forms: more than 1048576 items (placements, optional content) in the call; further ones are
  not listed`.

A page that fails gives its forms back. If the layers of an optional content entry cannot be
read, the entry has `layers` of `[]` and the page gets one note with the error's code: `forms: the
layers of optional content <object> are not read: <error>`; `printed` of that entry is `null`.
If the layers are read and the print verdict is not, `printed` is `null` and the report gets one
note per call: `forms: whether optional content <object> prints is not read: <error>`.

The raw tree of a form's `/PieceInfo` is not in `Data`: it can hold decoded streams. A form with
`piece_info` set is read by `ifpdf_geometry::form_piece_info`, which gives the same `PieceInfo`
as `piece_info` does for a page, under the same `TreeLimits` per call. It does not check the form's
`/Subtype`. An object that is missing, is not a stream or has a generation above 65535 gives
`Error::Options` naming it. `tree` is `None` when the dictionary has no `/PieceInfo`.

```rust,no_run
use ifpdf_geometry::{TreeOptions, form_piece_info};
use ifpdf_host::Cancel;
use ifpdf_info::{Request, info_request};
use ifpdf_model::{Bytes, Document, Limits};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let mut request = Request::default();
    request.forms = true;
    request.forms_hidden = true;
    let report = info_request(&doc, &request, &Cancel::new())?;
    for form in report.data.forms.unwrap_or_default() {
        println!("form {} {}: {} placements", form.id[0], form.id[1], form.placements.len());
        if form.piece_info {
            let found = form_piece_info(&doc, form.id, &TreeOptions::default())?;
            println!("  /PieceInfo present: {}", found.tree.is_some());
        }
    }
    Ok(())
}
```

## Image sample values

An image with `/Interpolate true` is filtered, so its edges carry tints that no sample
holds. A viewer whose tools read plate values sets `Options::image_filter` to
`ifpdf_render::ImageFilter::Off` (for the previews, `PreviewOptions::render.image_filter`):
each painted pixel of an image or a stencil mask then takes one sample. A preview with
k > 1 still averages k × k pixels, so sample values come from `max_k` 1.

## Lone dots and faint tints

A search of a plate for lone dots loses them in two places, and each has a switch of its own.
Both act only on request. The mean of a call with either is not the mean of the usual picture, so
a viewer that shows both makes two calls.

**Dots in images.** By ISO 32000-2, 10.7.4 a pixel takes the one sample at its centre: of a
plate of 2400 ppi drawn at 240 that is one sample of a hundred. `Options::image_filter` set to
`ImageFilter::Greatest` (for the previews, `PreviewOptions::render.image_filter`) makes a pixel
take for each ink the greatest value of all samples it meets, after their conversion to the
plates. On a gray or RGB device, and in a group of such a space, it takes the least of each
additive component; in a luminosity mask the other way round, towards the light, unless the `/TR`
of that mask ends lower than it starts. This holds for every image, stencil mask, `/Mask`,
`/SMask` and inline image, in pattern cells and Type 3 glyphs too; a stencil painted with a
pattern takes every pixel that any sample paints. A sample counts whole or not at all.

The filter departs from the clause above on purpose, so no warning tells of it, and
`/Interpolate` has no effect. It is refused together with `Options::gs_mode` (`render.options`),
and the command line has no switch for it. What it changes beside bringing the dots back:

- Where samples are large the rule of the centre stays: along an axis where a sample is a pixel
  or more, for an image upright or turned by 90 degrees, and at another angle where a sample is
  at least √2 pixels high. Along a finer axis an image grows by up to a pixel a side.
- Tints are overstated where a mask or a colour key ends within a pixel, and under an `/SMask`.
  A colour that the mask hides can show for one pixel.

A dot stays lost under a paint of another object, also one of tint 0; under a light object
painted through a soft mask of the graphics state; where the blend mode makes it of the lesser
tint (Difference, Exclusion) or of several channels at once (Hue, Saturation, Color,
Luminosity); under a pixel painted in part inside a transparency group, a pattern cell or a
glyph; at the edge of a clip that another image shares; in the last part pixel of a pattern
cell, under the next tile; where tint times alpha is under 1/65535; and in a glyph smaller than
a pixel.

Memory: an image turned by another angle than 90 degrees takes a buffer of 2 bytes for each
channel it paints and 1 more for every pixel of its visible area, and 1 more a channel where its
samples differ in the channels they paint. What does not fit is the `memory` refusal, on which a
render by rows, every preview call among them, halves the rows of its pass and repeats it. An
image with a `/Matte` takes 2n + 4 bytes for each sample of the whole image, n its components;
where that does not fit, the call can end in the `memory` refusal although the usual picture is
drawn. Raise `limits.memory` by these.

**Faint tints.** A tint under 1/256 (0.39 %) is 0 in a raster of 8 bits.
`PreviewOptions::keep_faint` (`false` by default) draws the page in 16 bits and takes each sample
to 8 bits once: 0 stays 0, a sample over 0 is at least 1. `preview`, `preview_max_k`,
`preview_plates_max_k`, `preview_plates_beside` and `spot_colours` read it; `proof_image_max_k`,
`proof_rows_max_k`, `device_max_k`, `device_rows_max_k` and `screen_page` set their own bits and
do not. With a process of RGB or gray it is the `render.options` refusal. A plate of one bit in
solid ink does not need it: its dots are whole.

It costs memory and time. The raster takes twice the memory, so near `limits.memory` a render
takes more passes: it then puts no page record, so a repeat is a full render, and near a limit
summed over passes it can end at a smaller k (`PreviewPlates::k`). CPU time was measured at 1.2
times that of the usual call on a page of many nested groups and 1.9 times on one without
transparency. On a page with transparency `Plates::shared` can be there, all 0, where the usual
call has none, and a function of `preview_plates_beside` is then called for it with no ink.

A preview with k > 1 lowers a lone dot in its mean: to keep it visible on the output grid, take
the greatest sample of each block with `preview_plates_beside` ([windows of a
page](#windows-of-a-page)).

## Repeated renders

A viewer renders one page again at every zoom. `ifpdf_render::KeptDocument` keeps what a
render decodes once and can serve again at any resolution: the ICC links of the colour
conversion and the decoded image rows. A render whose `Options::kept` names the store
skips building a link or decoding an image that the store holds; the previews of
`ifpdf-preview` take it from `PreviewOptions::render`, and keep their own output link there.

The store also keeps a page record per page and options, `Options::window` aside: what the
render derived from the page's content before rasterising it (the fill list of the page).
Whatever serves a render gives that render's fresh output and records, and a window's records are
those of what it processes: it leaves out the objects that miss it and cuts an image draw to its
area. So a record put by a window render that left an object out or cut a draw serves that window
again and no other; one put by a window render that left nothing out and cut nothing serves renders
without a window and windows that hold its window; one put by a render without a window serves only
renders without a window. A window render that counted a repeated tiling cell toward `Limits::work`
only in the rows it shows, and so below the count over the whole box of the painted area, has cut a
draw in this sense, also for `Limits::cut_page_bytes` below. Records of several resolutions live at
once (a viewer's current level and its neighbours), the least recently used leaving first with the
other entries.

A rough window render (`Options::rough_window`) puts no page record and takes none, so an exact
render after it, of the same window, a panned one or at another k, is served and put as if the
rough one had not run. It shares the records that depend on neither the window nor what was
left out: decoded images (put only when every row was decoded), Flate restart indexes, ICC
links and the ink list of the page (below).

A record of the kind that serves one window only is of little use to a viewer that keeps its
own tiles, and at a high zoom a window added one of 274 to 891 MiB in the measured case.
`Limits::cut_page_bytes` (default `u64::MAX`, no bound) bounds it: a page record whose render left
an object out or cut a draw to its window is kept only if its bytes are at most the limit, and
`KeptStats::cut_pages_dropped` counts the ones not kept; `0` keeps none. The bound holds while the
record grows, not only at its end: once the render left something out or cut a draw and the record
passes the limit, it is freed and no more of it is collected. Until something is left out or cut,
the record grows as without the bound. The prepared page of such a render is still kept. A window
that holds the whole page is not bounded: its record serves every repeat of that window and is no
larger than the record of a render without one. The bound refuses nothing: the output, `Spent` and
the warnings do not change, and the records of a render that left nothing out and cut nothing and
the decoded images are not bounded by it. A cut record kept under a limit below `u64::MAX`, that
of a window of the whole page aside, leaves the store before every other entry, so it no longer
pushes the decoded images out. The limit is not part of a record's key: a record kept under one
value serves a render under any other.

A window render puts a prepared page: the calls of its walk through the content. The walk
makes every call of the page whatever the window leaves out, so a later window is served by
replaying them and leaves out again what it misses itself. A sequence of windows of one page
(the tiles of a zoom, a pan) walks the content once, not once per window. The prepared page also
keeps the answers of the objects its own window processed that a later window which misses the
object takes in place of the work: path sites, clip areas, draws by a shading, and the passes
over an image where the putting window missed the image's area too. It keeps no answer about the
whole page, since the objects its window leaves out decide it: no text show takes a shortcut in
place of its glyphs. `KeptStats::units_skipped` counts the paths, images and shadings that served
renders passed without a visit because their boxes miss the window; a text show, a paint with a
pattern or under a soft mask and a paint that a check of its own keeps are visited one by one.
`KeptStats::redone` counts a served render that took a shading or image record from the prepared
page and then refused, and one that near the limit `work` repeated a pattern cell where the
render that prepared the page drew it tile by tile, or the other way round: it is rendered again
from the content. The output, `Spent` and the records of a served window are those of its
fresh render. A prepared page is held against the store's limit like any entry.

The store also keeps the ink list of a page: the answer of the census, the first pass over the
content, which finds the inks, features and page group colour space the plates are chosen by. It
is the same at every resolution, so the first render at a new zoom level reads the content once,
not twice. Its key leaves out `Options::ppi`, `turn`, the window and `rough_window`, `threads`,
`cancel`, `kept`, `left_out`, the whole of `Options::limits`, and of `ColorLimits` the `spots`
ceiling and `function_ops`; every other option is in it. `Options::resolution` is one of those,
so a viewer that zooms by that option reads the census again at each new value. Every render that
would run the census takes the kept one, rough windows and renders without a window too, but for a budget render
(`Options::pass_bytes`). None is kept for a page with a printed `Watermark` whose `/FixedPrint` is
valid (it is placed through the resolution), for a document that reads external files
(`Document::set_external_files` other than `ExternalFiles::Off`, since a changed file is never
served) and for one opened with `Document::open_gs_reading_stop`. `KeptStats::census` counts the
ink lists held, among `KeptStats::items`, and `KeptStats::census_hits` the censuses taken from
them, one per pass of a render.

`spot_colours` of `ifpdf-preview` takes and leaves the same ink list, so one store in
`o.render.kept` serves it and `preview_plates_max_k` with the other options equal, but not
`preview_max_k`; the rustdoc of `spot_colours` lists where each reads the content for itself. A
call after the window adds 0.001 of the window's time, and the colours before the window cost as
much in all as after it. Without a store the content is read once for the colours, and that
reading serves nothing: on the heavy page measured the call then adds 0.27 of the time of the
cheapest window.

Several calls may be the first at a new zoom level at once, such as the strips of one screen on
threads of their own. None waits for another: one of them records the prepared page of the level,
the others only render, so the store holds one growing copy of the level, not one per call, and
the copies do not push the levels beside it out. If the recording call does not finish its
recording (cancelled, refused its growth by the store, or refused by its own smaller
`limits.memory`) after another has started without one, the level has no prepared page and the
next new window there is a first call once more.

Pass one store to every render of a document: a new store per call serves nothing. A store
smaller than the page's decoded images serves none of them when they are read in content
order, since each one is evicted before its next use.

Such a store still keeps, beside each large Flate image (at least 2 MiB decoded, its data one
`/FlateDecode` filter, with no predictor or one whose row is the image row), the restart points
of its compressed data: a few MB per page, put after the image's own record and evicted like any
entry. While the images are drawn again, a window inflates only the rows it samples, from the
latest point before them, instead of the whole stream: panning and zooming a page whose images
outgrow the store no longer decodes them whole on every call. A gray or Indexed image drawn onto
the plates, except an Indexed image over a Separation or DeviceN base, inflates only the rows a
window samples too, its records being those of the samples the
window processes; a window that misses it leaves it out. The first
render of the page builds the points as it decodes, at no visible cost.

A screen too large for one pass under `limits.memory` puts no page record. Ask for it as two or
more windows that each fit one pass: each is recorded, and served when it is drawn again.

- The output equals that of a render without the store, byte for byte: the same plates,
  warnings, counters and refusals. Only the actual work that the `*_measured` functions
  report as their second value is lower.
- One store per document. `KeptDocument::new` takes an `Arc<Document>` and pins it: while
  the store lives the document cannot be edited or dropped. A render of another document
  ignores the store.
- Links are kept per colour configuration, the spot ceiling (`ColorLimits::spots`) aside.
  `Profiles` compares by pointer: reuse one `Profiles` value across the renders of a store; a new
  value builds its links again.
- A page record serves only a render that takes the fill list in one pass: every window render that
  is not rough, at any height of the window and, but for the cases below, any thread count, a window
  that holds the whole page included; and a render without a window of a page taller than one band,
  with `threads` above 1 or `band_rows` set. Its own planes' memory, with the record's largest need
  of the content's run at the render's thread count, must also be within `limits.memory`. A page
  record serves only the thread count it was put at where the page has a JPEG image that decodes in
  bands (sequential, with restart markers, one scan and no vertical subsampling) and one of these:
  the image is damaged and was decoded on one thread; it was decoded on several, and
  `limits.codec_memory` is below their number times one decoder's working set;
  `limits.image_work` leaves less than one more decode above the page's work.
  Nor does the record of a page with such an image serve another count of several threads whose
  number times one decoder's working set is above `limits.codec_memory`. The spot ceiling is not
  part of a record's key: a page put under one ceiling serves a render under any other that its spot
  planes fit in, and a render whose ceiling they pass is refused as a fresh one is. A page rendered
  without a window in one band (one thread, a thumbnail no taller than a band) and a render in
  several passes (`render_rows`) render fresh, with links and images still served, and put no
  record: a viewer that draws an overview again and again asks for it with a window equal to the
  page.
- The store holds at most the limit given to `KeptDocument::new`, in bytes; the least
  recently used entries leave first, and `0` keeps nothing. A clip area that several draws or
  entries share counts once. The store's bytes are outside the
  render's own `memory` limit. An image being decoded for the store counts against the limit
  as it grows, in chunks charged before they are allocated; one that does not fit beside the
  other images in progress is not kept and is drawn as without the store. An image without a
  filter takes no such chunks (below).
  Two renders that draw an image the store misses at once each decode it: neither waits.
  `KeptDocument::stats` reports the bytes held, the entries, hits, misses and evictions, the
  misses by kind (`image_misses`, `page_misses`, `link_misses` for colour links, and
  `entry_misses` for `KeptDocument::entry`; `misses` is their sum), the
  page records held (`pages`) and the renders served from them (`page_hits`), the prepared pages
  held (`prepared`), their bytes (`prepared_held`, a part of `held`) and the renders served from
  them (`prepared_hits`), and the image
  draws served from restart points (`resumed`; their lookups count as neither hits nor misses);
  `KeptDocument::clear` drops the entries. An image with its data in an external file (`/F`)
  is not kept: it is decoded on every render, and so is a JBIG2 image whose `/JBIG2Globals` stream
  has its data there. A render that looked for any external file, found or not, puts neither a
  page record nor a prepared page, so a changed file is never served; the pages of the document
  that name none keep both, unless another render of the document looks for one at the same time.
  An image whose wrong Flate checksum the document repaired (`pdf.repair_adler32`) is not kept
  either, so its warning is that of a fresh render. The rows of a damaged JPEG image that decodes in
  bands, decoded on one thread, serve only renders on one thread, from memory or from the hook
  below, until a render on several threads has decoded them again, so `Spent` is that of a fresh
  render. Where `limits.codec_memory` is below a number of threads times one decoder's working set,
  a render on that number takes the rows of an image that decodes in bands, damaged or not, only if
  they were decoded on that number; such rows serve that number and one thread. A JPEG 2000 image is
  not kept where its colour key (a `/Mask` array) is compared with its coded values: more than 16
  bits per component, or, without `/ColorSpace`, sYCC or a CIELab L\* range other than 0 to 100.
- Of an image without a filter the store keeps no rows, since they are the file's own bytes: its
  record points into them and takes a few hundred bytes, also for an image larger than the
  store's limit or `Limits::image_bytes`. No filter means no `/Filter`, a null one, an empty
  array or a `/Crypt` that changes nothing. Such an image is kept by its object: two objects of
  equal bytes have two records, its data are not hashed for a key, and its record is not given to
  the hook below. A later draw reads the rows from the bytes the document was opened from, so if
  these are a mapped file and it is overwritten in place, the change reaches images already
  drawn. The bytes are free once the store, the document and the renders in progress are gone.
- Decoded images with a filter are kept by their content, not by their object. Images in several
  objects with the same encoded data and the same entries that ISO 32000-2 defines for an image
  (colour space, filters and their parameters, masks, `/Decode` and the like) share one
  record: one decode, one count in `items`, one charge against the limit. Entries that only
  name, structure, describe or hide the image (`/Name`, `/StructParent`, `/ID`, `/OPI`,
  `/Metadata`, `/OC`, `/AF`, `/Measure`, `/PtData`) and private keys do not tell images
  apart; the object numbers of a mask or a colour profile do not either, only what they hold.
  Such an image is kept by its object instead when a stream it reaches (a mask, an alternate image,
  a colour profile) has its data in an external file, when its colour space is a name taken
  from the resources rather than a device space, when what it reaches loops, nests over 32
  levels or does not parse, or when the store would hash more than 64 MiB plus four times the
  encoded bytes of the images it keys; a store with the limit `0` keys by object. An image with a
  filter whose record is larger than the limit or than `Limits::image_bytes` is not kept; only its
  Flate restart points are, by its object. The first draw of an image with a filter reads
  its encoded data once to compute the key; `KeptStats::key_bytes` reports the bytes so
  hashed, and the keys' tables count in `KeptStats::held`, not in `items`. The output does not
  change.
- A clone shares the store. Renders of one store may run at once on several threads.

```rust,no_run
use std::sync::Arc;

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{KeptDocument, Options, Window, render};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Arc::new(Document::open(Bytes::from(bytes), &Limits::default())?);
    // One store for the document, at most 512 MiB.
    let kept = KeptDocument::new(doc.clone(), 512 << 20);
    // A worker thread renders the page at screen resolution.
    let worker = {
        let (doc, kept) = (doc.clone(), kept.clone());
        std::thread::spawn(move || {
            let page = doc.page(1).ok_or("no page 1")?.map_err(|e| e.to_string())?;
            let mut options = Options::new(72);
            options.kept = Some(kept);
            render(&doc, &page, &options)
                .map(|rendered| rendered.plates.width)
                .map_err(|e| e.to_string())
        })
    };
    let width = worker.join().map_err(|_| "worker panicked")??;
    // A zoom: the same page at 150 ppi takes the links and images the worker left.
    let page = doc.page(1).ok_or("no page 1")??;
    let mut options = Options::new(150);
    options.kept = Some(kept.clone());
    let zoomed = render(&doc, &page, &options)?;
    // Two tiles of that level: the first puts the page record, the second replays it.
    options.threads = 4;
    for x in [0, 512] {
        options.window = Some(Window {
            x,
            y: 0,
            width: 512,
            height: 512,
        });
        render(&doc, &page, &options)?;
    }
    println!("{width} and {} pixels wide, {:?}", zoomed.plates.width, kept.stats());
    Ok(())
}
```

### Records outside the process

`KeptDocument::with_records(doc, limit, hook)` is `KeptDocument::new` with a hook, an
`ImageRecords` value of yours, that keeps decoded image records past the store's memory and the
process: a viewer that reopens a file reads its images' rows from a folder instead of decoding
them again. The engine never writes, deletes or lists a file: the folder, its size bound,
clearing it and turning it off are the embedder's. A record holds decoded customer images; keep
the folder writable by the embedder only, since a record with the right key and a valid checksum
is served (the checksum guards against damage, not forgery).

The hook has three calls, made synchronously on the render's threads and never under the store's
lock. One hook may serve any number of stores and documents: a key names no document or object.

- `get(&RecordKey)` returns the bytes of a record as `ImageRecord::write_to` wrote them, or
  `None`, as anything that is `AsRef<[u8]> + Send + Sync` (a `Vec<u8>`, a memory map). The rows
  are served from that buffer without a copy, and the store holds it while it holds the record.
  A buffer counts against the store's limit only once it is served: with heap buffers, about one
  record per render thread can be held beyond the limit, while a memory map keeps them in the
  page cache. A mapped file must not be truncated or rewritten while mapped.
- `put(&RecordKey, ImageRecord)` offers a record decoded whole. The record shares the store's
  rows, so the call copies nothing: write it with `ImageRecord::write_to` (`size` gives its
  length), here or on a thread of your own, so that a render never waits for a disk. The engine
  never assumes a put was kept, and two threads may put one key at once.
- `reject(&RecordKey, Rejected)` names a record that `get` gave and the engine did not serve:
  `Rejected::Length`, `Format`, `Key`, `Size` or `Checksum` (`Display` gives a text for a log).
  Delete the file.

The store asks `get` once for an image that its memory misses, at the first read of its rows,
of a window of a DCT or JPX image or of its colour profile header. It offers each record it decodes whole. A
decode that is stopped, fails or is cancelled offers nothing, and neither does one of a repaired
checksum or a record served from memory or from the hook. Only an image kept by its content is asked and offered: not one
kept by its object (see above; every image without a filter is, so with a hook the first draw of
such an image after the file is opened again is not served by it), an inline image, one whose data
are in an external file, one whose record is larger than the limit or `Limits::image_bytes`, one whose head would pass 1 MiB,
nor any image of a store of limit 0.

A record that is missing, short or damaged is a miss, never an error of the render: the image is
decoded and offered again. A render through the hook gives the plates, warnings, repairs,
counters and refusals of a render without it. `KeptStats::records_asked`, `records_read`,
`records_rejected` and `records_put` count the calls, the records that were served and the ones
rejected.

A `RecordKey` names the record format, the image's content, its row slicing, mask role and
limits, the layout of the opened image, whether the document repairs a wrong Flate checksum, and
the engine. Its `Display` is 64 lowercase hex digits,
usable as a file name. The engine part is `records_identity()`, 32 bytes: a digest of the sources
of the engine's `ifpdf-*` packages that `ifpdf-render` reaches and of the settings it is built
with (target and its features, optimisation level, debug assertions, Rust flags, the `rustc`
version and the C compiler's arguments and version). It names no build, time or path: two builds
of one engine revision from the same kind of source with the same compilers, target and flags
give one identity (a workspace or git checkout, a vendored copy and a registry package each give
their own, since the manifests are hashed as they are on disk), and a change of the engine's
sources gives another, so records of an older engine miss. Name the folder of
records from it, to delete other identities' folders.

Third-party decoder versions are not in `records_identity()`: the versions of the crates the
engine depends on come from your `Cargo.lock`, which a build script of the engine cannot read.
Add them to the folder's name yourself, a digest of the names, versions and sources your
lockfile resolves for the packages `ifpdf-render` reaches, so that a decoder update does not
serve records of the old one. Building `ifpdf-render` reads the sources of the engine's other
packages beside it, as a workspace, a git checkout, `cargo vendor` and a registry give them; a
package it cannot find there enters the identity by its name and version. A documentation build on docs.rs reads none of them and gives an identity of 32 zero bytes; it
never renders.

```rust,no_run
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{ImageRecord, ImageRecords, KeptDocument, Options, RecordKey, Rejected, render};

/// Records in memory; a file store writes the same bytes to a folder.
#[derive(Default)]
struct Memory(Mutex<HashMap<RecordKey, Vec<u8>>>);

impl ImageRecords for Memory {
    fn get(&self, key: &RecordKey) -> Option<Box<dyn AsRef<[u8]> + Send + Sync>> {
        let bytes = self.0.lock().ok()?.get(key)?.clone();
        Some(Box::new(bytes))
    }

    fn put(&self, key: &RecordKey, record: ImageRecord) {
        let mut bytes = Vec::with_capacity(record.size() as usize);
        if record.write_to(&mut bytes).is_ok()
            && let Ok(mut map) = self.0.lock()
        {
            map.insert(*key, bytes);
        }
    }

    fn reject(&self, key: &RecordKey, reason: Rejected) {
        eprintln!("record {key} rejected: {reason}");
        if let Ok(mut map) = self.0.lock() {
            map.remove(key);
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Arc::new(Document::open(Bytes::from(bytes), &Limits::default())?);
    let kept = KeptDocument::with_records(doc.clone(), 512 << 20, Arc::new(Memory::default()));
    let page = doc.page(1).ok_or("no page 1")??;
    let mut options = Options::new(72);
    options.kept = Some(kept.clone());
    render(&doc, &page, &options)?;
    println!("{:?}", kept.stats());
    Ok(())
}
```

## Object CMYK profiles and a new output profile

`Options::icc_cmyk` tells how an ICCBased space of four components is read. By default
(`IccCmyk::Convert`) its colour is converted through its profile. `IccCmyk::Device` reads every
such space as DeviceCMYK, with all the rules of DeviceCMYK (ISO 32000-2, 8.6.5.7), so the plates
hold the percentages the file gives; a `/DefaultCMYK` does not apply to a space read so.
`IccCmyk::listed` does so for the profiles named by their SHA-256, the digest `ifpdf-info`
reports as `sha256` of a profile. The same entry of `Data::profiles` gives `object`, the object
`"N G"` of the profile's stream; it came with the data schema number 17 (was 16). A space stays as it is by default in a soft mask, with a
`/Range` other than [0 1], and where its profile is not a CMYK one the engine processes.

The percentages stay only while the `cmyk` and the `output` profile of `Options::profiles` are the
same bytes: with two different ones DeviceCMYK itself is converted. That is the caller's duty.

`Rendered::output_dependence`, and the same field of `PreviewPlates`, tells what of the answer goes
by the output profile:

- `plates`: a sample of the plates may change when `output` is replaced, and `cmyk` with it where
  the two are equal. "No" is certain, "yes" may be too much: always so on an RGB or gray device,
  with a proof profile or an own output profile of an object kind, and on a page whose `/CS` is not
  the output's own space.
- `equivalents`: the same for the CMYK equivalents of the spot plates (`Plane::equivalent`).
- `cmyk_sources`: the CMYK profiles the objects use, each with its digest, its description, whether
  it equals the output profile, and `replaced`, true where the mode read every space met with it as
  DeviceCMYK.

A viewer keeps the marks beside each tile. When the output profile changes, a tile whose `plates`
is "no" keeps its plates; only its composite or screen picture is made again, for that goes by the
output profile whatever the marks say. If `equivalents` is "no" too, the equivalents of its spots
stay as well. The other tiles are rendered again. The marks may cover objects outside the tile.
`equals_output` speaks of the output profile of its own render: for a kept tile, compare the
`sha256` of the source with the digest of the new profile.

The modes may share one store (`Options::kept`), and a record of one never serves another. A switch
of the mode there and back, with the same `Profiles` value, finds the decoded images and the ICC
links whatever the mode; the ink list, page records and prepared pages are kept for each mode
apart, and those of the first mode serve again while the store's limit still holds them.

## Cancelling a run

`Resources::cancel` is the cancel flag of a run, an `ifpdf_host::Cancel`. The caller keeps
a clone of it, and `Cancel::cancel` from any other thread stops the run: `Separate::run`,
the previews of `ifpdf-preview` and the render of `ifpdf-render` (its `Options::cancel`)
poll the flag, and the call returns the error `render.cancelled` within a fraction of a
second. A call returns that code whenever the flag is set when it returns, even if its
work was done. A deadline is the caller's own timer setting the flag: the engine reads no
clock. The file information `ifpdf_info::info_cancellable` polls the same flag before each MiB
of the file it hashes, between pages, inside each page's census and between profile reads, and
returns `info.cancelled`.
`ifpdf_text::page_text` polls it while the page runs and returns `text.cancelled`.
`ifpdf_render::Composes::page_cancellable` polls a flag of its own argument while the
content of the page runs and returns `render.cancelled`; it does not poll it while it
decodes one content stream or looks for transparency in the page's resources. Nothing is
kept between its calls but the headers of the ICC profiles, each charged to every page that
asks for it as if that page had read it: pages that share one content run it once each. To
bound the sum over a file, pass one flag for all pages and set it from your own timer.

Once the flag is seen, nothing more is committed to the sink: the files of the page in
progress are dropped, and the pages committed before stay in the sink, as after any other
error. The decode of one image by its codec (DCT, JPX, JBIG2, CCITT) is not interrupted;
the run stops after it. Nor is the load of one glyph of a font, which its limits end within a
few seconds.

```rust,no_run
use std::time::Duration;

use ifpdf_host::{Cancel, MemorySink, Resources};
use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_separate::{Options, Separate};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bytes = std::fs::read("input.pdf")?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    let cancel = Cancel::new();
    let resources = Resources {
        cancel: cancel.clone(),
        ..Resources::default()
    };
    // Another thread: a "Stop" button, or the caller's own deadline.
    let stop = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        stop.cancel();
    });
    let sink = MemorySink::new();
    match Separate::default().run(&doc, &Options::default(), &sink, resources) {
        Ok(done) => println!("{} pages", done.data.pages.len()),
        Err(error) if error.code == "render.cancelled" => println!("cancelled"),
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
```

A PDF/X or PDF/A check takes the flag in `ifpdf_conform::check_cancellable`, and in
`check_cancellable` and `check_bytes_cancellable` of `ifpdf-pdfx` and of `ifpdf-pdfa`; the
checks of this engine poll it while they walk the file. A flag set when the call returns
gives the error `conform.cancelled`, even over a finished report, another error or a
verdict given without running the rules; with the flag unset the report is that of
`check`. A flag set before `check_bytes_cancellable` is called opens nothing. A rule set of
your own reads the flag with `Collector::cancel`.

Not interrupted: `Document::open` in `check_bytes_cancellable`, a repair included (to have
it apart, open the document yourself and call `check_cancellable`), the opening of one
embedded PDF, the decompression of one stream, the parse of one object, of one XMP packet
(at most 16 MiB), of one font program or of one ICC profile, the pass over the numbers of
the live objects, and the sort of the findings. The checks that a save runs (`Guard`, the
`write` and `write_with` functions of the conversions, and `-dPDFX` on the command line)
take no flag.
