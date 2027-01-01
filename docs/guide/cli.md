# Command line

The engine ships as one program, `ifpdf`. It has two ways in:

- **The Ghostscript-style command line**: `ifpdf [switches] [file.pdf ...]`.
  A command line written for Ghostscript to process PDF files runs here with the same
  switches, devices and environment variables (`GS_OPTIONS`, `GS_DEVICE`), within what
  the engine does. The input is PDF only.
- **`info`**: `ifpdf info [--repair] [-dSAFER] <file.pdf>` prints facts about the document as JSON:
  pages and boxes, inks, colour spaces and their ICC profiles, fonts and more. It reads the file and never
  renders it. The JSON follows [`info-schema.json`](info-schema.json) (JSON Schema
  2020-12), and its field `schema` is the schema number, which grows with any change.

With no arguments, or with `-h`, the program prints its help; `--version` prints the
engine version.

## Examples

`input.pdf` stands for your file. These commands are run by the test suite on a
one-page file with a spot colour, so they stay correct as the engine changes.

```sh
# help and version
ifpdf -h
ifpdf --version

# document facts as JSON
ifpdf info input.pdf

# one TIFF per plate of every page: process inks and each spot ink, at 72 ppi
ifpdf -q -sDEVICE=tiffsep -r72 -o plates%d.tif input.pdf

# a composite CMYK TIFF of every page
ifpdf -q -sDEVICE=tiff32nc -r72 -o composite%d.tif input.pdf

# copy page 1 into a new PDF
ifpdf -q -sDEVICE=pdfwrite -dFirstPage=1 -dLastPage=1 -o first.pdf input.pdf

# ink coverage per page, printed to standard output
ifpdf -q -sDEVICE=inkcov -o - input.pdf
```

A `-` in place of the file name reads the PDF from standard input. It must be the last
argument.

`-h` prints the full help, `-v` its first line, and `--version` the program name and version.
Switches can also stand in the environment variable `GS_OPTIONS`: it is split at blanks and
read before the command line. Double quotes are not supported there (`env.quote`).

## How switches are treated

Every switch the engine knows has a class, and the class depends on the device: the
help lists one table for raster devices and one for `pdfwrite`.

| Class | What happens | Exit code |
|---|---|---|
| supported | The engine does what the switch asks. For `pdfwrite` this class is called "base". | 0 |
| no action | The output already is what the switch asks for, the value is the Ghostscript default, or the switch only concerns the session. Nothing is printed. | 0 |
| ignored with a warning | The switch would only change quality or service details, so the page is still drawn correctly without it; a `switch.ignored` warning is printed. With `-difPDFStrict=true` it is an error. | 0, or 1 when strict |
| refused | Without this feature the output would be of a different kind, so the engine stops before writing anything. | 1 |
| by file | The class depends on the selected pages of the input: for example a substitute-font switch is refused only when a selected page uses a font that is not embedded. | 0 or 1 |
| output version, classic xref table, linearized file | `pdfwrite` only: supported; the name says what the switch changes in the file. | 0 |

Documented Ghostscript switches that are not classified yet are refused; switches
Ghostscript does not document are ignored with a warning.

## Marks in `-c`

`pdfwrite` takes pdfmarks in the text of `-c`, as Ghostscript does. `-f` ends the text. Two
common lines, after `ifpdf -sDEVICE=pdfwrite -o out.pdf`:

- crop every page that has no crop box of its own:
  `-c "[/CropBox [24 72 559 794] /PAGES pdfmark" -f in.pdf`;
- give the output a title: `in.pdf -c "[/Title (New title) /DOCINFO pdfmark"`.

The marks:

- `/PAGES` takes `/CropBox`, the default of the document: a page with its own crop box keeps
  it, wherever the mark stands.
- `/PAGE` takes `/CropBox`, `/TrimBox` and `/BleedBox` and sets them on one page, the current
  page: the first one written from the next input.
- `/DOCINFO` takes any key. The eight keys that XMP repeats, such as `/Title` and `/Author`,
  also change in the XMP packet of the document, where it has one; the rest of the packet
  stays as it is. An empty string, as in `/Author ()`, clears the author in both.
- `/OUT` adds a bookmark: `/Title` (required), `/Page` (a page of the output, from 1; without
  it the current page), `/View` and `/Count` (the number of the next `/OUT` marks that lie
  under it, negative for a closed one). Among the bookmarks of the inputs it stands by the
  place of the mark.
- `/DOCVIEW` takes `/PageMode`, `/PageLayout`, and `/Page` and `/View` for the page the
  document opens at.
- `/OBJ` and `/PUT` work as in a PDF/A definition file. Every mark also works in such a
  file, given as an input.

The place counts: a mark before the input leaves the input's own document information,
page mode, page layout and opening page, one behind the input replaces them. So a `/PAGE`
or an `/OUT` without `/Page` stands before its input: behind the last input there is no
current page, and the run warns. A value that the input holds in its XMP packet alone is
also its own: with such a title, `/Title` before the input is not written, and no message
says so. A mark may be split over two `-c`, but not left open over
an input. Write text outside ASCII as UTF-16 in hexadecimal, `/Title <FEFF0416>`: UTF-8
typed in a shell is read as PDFDocEncoding. There is no PostScript interpreter: a kind of
mark outside this list, or an operator outside the set named in
[Diagnostic codes](codes.md), stops the run with `postscript.pdfmark`, and nothing is
written. Every other device reads the marks too and reports their errors; they change
nothing in its output.

## Exit codes and messages

- `0`: the run is complete. Warnings may have been printed.
- `1`: the run stopped on an error. The message starts with `Error: <code>:` on standard
  error. Unless standard output carries data or `-sstdout=%stderr` is given, the
  error is repeated on standard output after `**** `, as Ghostscript does.
- A raster, `txtwrite` or `pdfwrite` run stopped by SIGINT or SIGTERM (Unix) ends by that
  signal, with no message, as Ghostscript 10.08 ends a raster run (measured), and leaves the
  files at the targets [as they were](output.md#how-the-files-reach-their-names). A shell
  reports a status above 128 (POSIX.1-2017, Shell Command Language, 2.8.2): 130 or 143
  in bash, zsh and dash.

Warnings start with `Warning: <code>:`. Every code is listed, with what to do about
it, in [Diagnostic codes](codes.md). Where a warning or an error of the PDF reader or of page
content quotes a name, an operator, or the name or URL of an external file, a control character
in it is written as `#` and two hexadecimal digits a byte; a name or URL of an external file
longer than 1,024 bytes is cut, with its length.

## Untrusted input

An input can name other files: a stream with `/F` keeps its data in one (ISO 32000-2,
7.3.8.2), and `file` in a pdfmark definition file or in the marks of `-c` opens one. Without a switch a PDF reads
the files of its own folder and below, so on a server that keeps all uploads in one folder
one upload can read another. Whoever runs a server:

- gives `-dSAFER`, anywhere on the line. Then no input reads its own folder, and one folder
  for all uploads is safe for reading. `ifpdf::run` and `GS_OPTIONS` take the switch too.
  `ifpdf info` does not read `GS_OPTIONS`: give it the word `-dSAFER`.
- permits single files, for example a profile, with `--permit-file-read=<file>`, not folders.
  A permit holds for every input after it, an upload included.
- expects that an upload named `.pdf` can be a definition file: it follows the same permits,
  and what it reads can go into the output.
- never gives `-dNOSAFER` or `-dDELAYSAFER`: before the first input either one lets an input
  read any local file and wins over `-dSAFER` (a `switch.ignored` warning), also when it comes
  from `GS_OPTIONS`. In the library the setting for untrusted input is `ExternalFiles::Off`,
  the default.
- knows that `pdfwrite` copies a stream with `/F` as it is: the output still names the file,
  and a program that opens the output may read it.
- sets the limits on memory, time and pages: [Limits and protection](limits.md).

The forms of a permit are in "Differs by decision" of
[Ghostscript compatibility](compatibility.md#differs-by-decision).

## Objects a page leaves out

A raster device reports every object a drawn page leaves out, wholly or in part. A
page with such objects prints one line with their total:
`Warning: render.omitted: <input>: page <n>: <total> objects left out`. The own switch
`-sifPDFOmitted=<file>` writes the records themselves as JSON Lines: the file is
created empty at the start of the run, whatever the device and before any input is
read, and the line of each drawn page is appended and flushed when the page is drawn,
so a run that stops later keeps the lines written before, and a file left by an
earlier run never reads as this run's. A line reads `{"input":1,"page":3,"omitted":[…],"more":{…}}`: `input` is the
input file's number on the command line, `page` the page number in the document.
What a record holds, the reasons and the limit of 1024 records per page are in
[Objects a page leaves out](omitted.md); [omitted-schema.json](omitted-schema.json) is
the JSON Schema of a line. `pdfwrite`, `txtwrite`, `bbox` and `nullpage` draw no pages:
the file stays empty, and one line says so:
`Warning: render.omitted: -sifPDFOmitted writes nothing for <device>: it draws no page`.

## Full reference

[cli-help.txt](cli-help.txt) is the exact text of `ifpdf -h`: every device,
every switch with its class for raster devices and for `pdfwrite`, and the list of
differences from Ghostscript. The file is generated from the code, and a test fails
when it falls behind.
