# Output files and determinism

This page describes the files that each output device writes: the file format, the
colour and number of channels, the bits per sample, the compression, the file names and
what the file records about itself. The [full help](cli-help.txt) gives the class of
every switch on every device, and the [command line](cli.md) page explains the classes.
Where the engine writes something other than Ghostscript, the help and the
[compatibility](compatibility.md) page say so; this page does not repeat it.

## Rules for every device

The output is named with `-o <name>` or `-sOutputFile=<name>`; `-` writes to standard
output. A number in the name (`%d`, `%0Nd`, `%Nd`, `%ld` or `%x`; `%%` for a percent
sign) is replaced by the number of the output page, counted from 1 across all inputs of
the command line.

Without a number in the name, `tiff32nc`, `tiff64nc`, `tiffscaled32`, `tiffscaled4`,
`tiff24nc`, `tiffgray`, `tiffscaled24`, `tiffscaled8` and `tiffscaled` write the pages
into one TIFF (see [Several pages in one TIFF](#several-pages-in-one-tiff) below).
`tiffsep`, `tiffsep1`, `psdcmyk` and `psdcmyk16` take one page only: more pages are an
`output.template` error before anything is rendered, on the PSD devices for standard
output as well. The other devices write the pages one after another into the same file,
or to standard output. TIFF devices cannot write to standard output (`output.stdout`):
the file is finished by going back to its header.

A file takes its name when the whole run has succeeded: a run that fails or is interrupted leaves
the files that were there [as they were](#how-the-files-reach-their-names), and none of its own.

Resolution is the pixel density of a raster, in ppi (pixels per inch): the density of PNG
`pHYs` (per metre, converted), TIFF `XResolution` and JFIF `Xdensity`, and the value of
`-r` (`gs -h`: "pixels/inch resolution").

Raster devices render at `-r<ppi>`, which may have a fraction and one value per axis
(`-r100.5`, `-r150x300`). Without `-r` the devices render at 72 ppi, `inkcov` and `ink_cov` at
75 ppi, `bbox` at 4000 ppi, and `tiffscaled32`, `tiffscaled24`, `tiffscaled8`, `tiffscaled`
and `tiffscaled4` at 600 ppi, as in gs. The raster covers the MediaBox, or the box chosen with
`-dUseCropBox`, `-dUseTrimBox`, `-dUseBleedBox` or `-dUseArtBox`.

## How the files reach their names

This holds for every device that writes files.

- Each file is written beside its target, as `.ifpdf-<process>-<number>.part` in the same folder,
  and renamed to the target when the whole run has succeeded; `pdfwrite` checks its file there
  first. A full disk, a page that cannot be drawn, any other error, SIGINT or SIGTERM leaves an old
  file at the target with its old bytes, and the new files are removed.
- The folder must therefore allow a new file, and the target must allow being replaced. A folder
  that allows no new file, or a target that cannot be renamed over (a file bind-mounted into a
  container), is an `output.write` error; there is no fallback to writing in place.
- With a page number in the name every file is finished before the first is renamed, in page order:
  a program that waits for the files sees none of them until the end, and the disk holds the old
  files and the new ones together for that time. If a rename fails midway, the files renamed before
  it stay and the rest are removed.
- The new file has the permission bits of the file it replaces. The owner, access lists, extended
  attributes and hard links of the old file are not kept. A symbolic link stays a link: the file it
  leads to is replaced.
- A target that is not a regular file (`/dev/null`, a named pipe), or whose path names a descriptor
  of the process (`/dev/stdout`, `/dev/fd/3`, anything under `/proc/`), is written directly, once
  the output file is complete, and is never removed.
- `pdfwrite` on a local disk writes the output to the file as it is made, and the memory of the run
  does not hold a second copy of it. On a volume not known to be local, and for standard output, it
  is complete in memory first. On such a volume every device also waits until the system has sent
  the file there, since a full disk or a quota may be told only then.
- On Unix the first SIGINT or SIGTERM stops the run at the next piece written, or before the next
  page, and the run ends by the same signal without a message, as Ghostscript 10.08 ends
  (measured); a raster run stops within a fraction of a second. `pdfwrite` and `txtwrite` take the
  signal so from their first new file on, and before it a signal ends them at once. A signal that
  is ignored when the run starts stays ignored, and the run goes on to its end, as with
  Ghostscript.
- A second signal ends the process at once and leaves the hidden `.part` files of the finished pages
  and of the one being written. So do SIGKILL and a power cut, and on Windows every end of the
  process from outside, Ctrl-C included. The targets are unchanged in every case, and the engine
  removes no `.part` file of an earlier run, since another run may be writing it.

## Several pages in one TIFF

On the nine devices named above, a run of more than one page with no number in the output
name writes one TIFF, as gs does: one image file directory per page, in output order,
over all inputs.

- Each page has the size, samples, compression and resolution of the file the device
  writes for that page with a number in the name, and its own copy of the ICC profile
  where the device embeds one.
- Each page records NewSubfileType 2 (one page of a multi-page image) and PageNumber:
  its index from 0 and the number of pages of the run; gs writes 0 as that number. Over
  65,535 pages PageNumber is left out.
- A run of one page, or a number in the name, writes files without these two tags.
- The output must be a regular file or not exist yet; `/dev/null` with more than one
  page is an `output.template` error.
- Pages are added to the new file as they are done, so memory does not grow with the number
  of pages; the file takes its [name](#how-the-files-reach-their-names) after the last one.
  An output named by a descriptor (`-o /dev/fd/3` that leads to a file) is held in memory
  whole instead, and written after the last page.

```sh
# every page in one CMYK TIFF with LZW compression
ifpdf -q -sDEVICE=tiff32nc -r72 -sCompression=lzw -o cmyk.tif input.pdf
```

## CMYK devices

These devices separate each selected page into plates and build the CMYK image from
them; the PSD devices write the plates themselves as channels. Colour is converted with
the built-in profiles unless switches name others; a file that claims PDF/X goes through the
profile of its own output intent ([Ghostscript compatibility](compatibility.md), "Differs by
the standard"). The help lists the profile switches.

### `tiffsep`

For each page, a CMYK composite and one plate per ink: the four process inks always,
and every spot ink the page uses.

- The composite has the name of the output page. A plate adds the ink name in
  parentheses before the extension: `sep1.tif` gives `sep1(Cyan).tif`,
  `sep1(Magenta).tif`, `sep1(Yellow).tif`, `sep1(Black).tif` and, for a spot ink named
  Orange, `sep1(Orange).tif`. A name that does not end in `.tif` or `.tiff` gets
  `(<ink>).tif` added at the end.
- In a plate name, bytes of the ink name outside printable ASCII and the characters
  `/`, `%`, `:` and `\` are written as `%` and two hexadecimal digits.
- A spot ink whose name differs only in case from a process ink or from another spot ink
  of the page gets a number after its name, so that no plate overwrites another on a
  file system that ignores case: `Gold` and `GOLD` give `sep1(Gold).tif` and
  `sep1(GOLD0).tif`.
- A plate is a TIFF with one 8-bit channel. Full ink is stored as 0 and no ink as 255,
  so the plate looks like a film: ink is dark.
- The ink amount of a plate is the 16-bit ink amount cut to its upper 8 bits, as in gs:
  7 % ink is 17 (stored as 238), 50 % is 127 (stored as 128).
- The composite is a CMYK TIFF with four 8-bit channels; each spot plate is added to it
  through the CMYK equivalent of the ink. It carries no ICC profile. An ink whose CMYK
  equivalent is not computed is left out of the composite, its plate written: one whose tint
  transform leaves too few results (`pdf.gs_repair`), or one whose alternate colour space is
  of a kind not drawn yet (`pdf.content`).
- Compression is LZW; `-sCompression=none` writes the files uncompressed.
- Each file records its resolution in ppi.
- More than one page needs a number in the output name.

```sh
# every page as a composite and five plates: four process inks and the spot ink Orange
ifpdf -q -sDEVICE=tiffsep -r72 -o sep%d.tif input.pdf
```

### `tiff32nc`

- One CMYK image per page, four 8-bit channels, without plates. Spot colours are drawn
  through their alternate colour space, and as in print in a document with
  [overprint of a spot ink](#overprint-of-a-spot-ink).
- An ink value is the nearest of the 256 levels to the 16-bit ink amount, as gs on this
  device: 7 % gives 18 where a `tiffsep` plate's ink amount is 17; shadings on a page
  without transparency keep the `tiffsep` values.
- The files are uncompressed; `-sCompression=lzw` writes LZW.
- The file carries the output profile as its ICC profile: the built-in print profile,
  the profile given with `-sOutputICCProfile`, or the output intent profile of a file that
  claims PDF/X or, with `-dUsePDFX3Profile`, of any file. It records its resolution in ppi.

```sh
# every page as a CMYK TIFF with LZW compression
ifpdf -q -sDEVICE=tiff32nc -r72 -sCompression=lzw -o cmyk%d.tif input.pdf
```

### `tiffscaled32`

- The file of `tiff32nc` with `-dDownScaleFactor` applied (see Downscaling below):
  compression, profile, resolution and names as on `tiff32nc`. Without the switch, or
  with `-dDownScaleFactor=1`, it writes the same bytes as `tiff32nc` at the same `-r`.
- Without `-r` it renders at 600 ppi, as gs; `tiff32nc` renders at 72.

```sh
# every page rendered at 144 ppi and reduced to 72 ppi
ifpdf -q -sDEVICE=tiffscaled32 -r144 -dDownScaleFactor=2 -o cmyk%d.tif input.pdf
```

### `tiff64nc`

- One CMYK image per page, four 16-bit channels, without plates. Spot colours are drawn
  as on `tiff32nc`.
- The files are uncompressed; `-sCompression=lzw` writes LZW.
- The file carries the output profile, as on `tiff32nc`, and records its resolution in
  ppi.

### `pamcmyk32`

- One CMYK image per page in the Netpbm PAM format: a text header (`P7`, the width and
  height, `DEPTH 4`, `MAXVAL 255`, `TUPLTYPE CMYK`, `ENDHDR`), then four 8-bit samples
  per pixel, row by row, where 255 is full ink; the samples are those of `tiff32nc`.
  There is no compression.
- The header has no comment line, and the file records no resolution.
- Spot colours are drawn as on `tiff32nc`.
- Without a number in the output name, the images of all pages follow each other in one
  file or on standard output.

```sh
# every page as a PAM image
ifpdf -q -sDEVICE=pamcmyk32 -r72 -o page%d.pam input.pdf
```

### `psdcmyk` and `psdcmyk16`

- One Photoshop (PSD) file per page with a channel per plate: cyan, magenta, yellow and
  black, then one channel for every spot ink the page uses, in ascending byte order of
  the ink names. `psdcmyk` writes 8 bits per channel, `psdcmyk16` 16 bits.
- Full ink is stored as 0 and no ink as 255, or 65535 on `psdcmyk16`.
- The file records the name of each spot channel and its display colour, taken from the
  CMYK equivalent of the ink; an ink without one (as on `tiffsep`) is shown as 0 0 0 1, as
  Ghostscript writes it for a tint transform with too few results.
- The file is uncompressed; `-sCompression` has no effect.
- The file carries the output profile, as on `tiff32nc`, and records its resolution in
  ppi.
- More than one page needs a number in the output name, also on standard output; a
  single page can go to standard output.
- A side over 30 000 pixels, more than 52 spot inks or an ink name longer than 255 bytes
  is refused with `separate.size` before anything is rendered.

```sh
# every page as a PSD file with five channels: four process inks and the spot ink Orange
ifpdf -q -sDEVICE=psdcmyk -r72 -o page%d.psd input.pdf
```

### `jpegcmyk`

- One CMYK JPEG per page with four 8-bit components, none of them subsampled, without
  plates; the samples it compresses are those of `tiff32nc`.
- Full ink is stored as 0 and no ink as 255. The file has an Adobe segment that marks
  the colours as not transformed, and no JFIF segment.
- The quality is set as on `jpeg`; `-sCompression` has no effect.
- The file carries the output profile, as on `tiff32nc`, and records no resolution.
- Without a number in the output name, the JPEG files of all pages follow each other in
  one file or on standard output.

### `tiffsep1`

- One bilevel TIFF per plate, named as the `tiffsep` plates, and no composite file. Each
  plate is the `tiffsep` plate of the page, process and spot, put through the default
  screen of its ink (see 1-bit output below); paints other than the 8-bit images named
  there keep the 16-bit level of their colour, also with `-sDeviceLinkProfile`, which
  then maps that level at 16 bits. 0 is ink (Photometric 1).
- `-sCompression` takes `none`, `lzw`, `pack`, `g3`, `g4` and `crle` (Modified Huffman,
  TIFF Compression 2: each row's codes from a byte boundary, no EOL); the default is `g4`.
- The file carries no profile. `-dDownScaleFactor` has no effect: the plates are written
  at the full resolution, as in gs. A fractional resolution is taken as on `tiffsep`.

### `tiffscaled4`

- One 1-bit CMYK image per page: the `tiff32nc` composite of the page put through the
  error diffusion (see 1-bit output below), 1 is ink. Spot colours are drawn as on
  `tiff32nc`.
- `-sCompression` takes `none` (the default), `lzw` and `pack`; CCITT `g3`, `g4` and
  `crle` are refused, because TIFF 6.0 defines them for bilevel images only.
- The file carries the output profile, as on `tiff32nc`.

### `inkcov` and `ink_cov`

- Text: one line per page with four numbers for cyan, magenta, yellow and black, each
  eight characters wide with five decimals, followed by ` CMYK OK`.
- `inkcov` gives the share of pixels where the ink is not zero, from 0 to 1. `ink_cov`
  gives the mean ink amount in percent, from 0 to 100.
- The numbers are counted on the CMYK image of the page at the resolution of the run,
  whose samples are those of `tiff32nc`.
- Without a number in the output name, the lines of all pages go into one file or to
  standard output; with a number, each page has its own file.

```sh
# ink coverage of each page, one line per page, into a text file
ifpdf -q -sDEVICE=inkcov -o coverage.txt input.pdf
```

### Overprint of a spot ink

`tiff32nc`, `tiffscaled32`, `tiff64nc`, `tiffscaled4`, `pamcmyk32`, `jpegcmyk`, `inkcov` and
`ink_cov` have no plate for a spot ink, so its colour goes into the four process inks. This
happens in one of two ways, one input at a time:

- **Through the alternate colour space**, object by object. An object that overprints a spot ink
  then knocks it out, because its colour is in the process inks (ISO 32000-2, 8.6.7).
- **As in print**, for a document in which a spot ink takes part in overprint: each spot ink is
  kept as a plane of its own, overprint works on the planes as on the plates of `tiffsep`, and the
  planes are then added into the four channels by the CMYK of the solid ink, cut at 100 %.

A spot ink takes part in overprint if, on any page of the document, an object is painted with
overprint on, and either its own colour names a spot ink or a spot ink was painted before it on
the page. One case of the second kind does not count, because it comes out the same both ways: a
path or text in process inks alone, each ink it paints at 100 %, such as `0 0 0 1 k` under overprint
mode 1. It counts all the same where the process inks can change on their way to the output:

- on a page with transparency;
- on a page whose own group, or an isolated group on it, has a `/CS` other than DeviceCMYK, or
  DeviceCMYK replaced by `/DefaultCMYK`;
- in a run with `-dBlackText` or `-dBlackVector`;
- in a run with `-sOutputICCProfile`, `-sDefaultCMYKProfile`, `-sProofProfile`, `-sVectorICCProfile`
  or `-sTextICCProfile`, whatever the profile.

On a page with a spot ink, an overprinting object whose inks cannot be told without drawing it, such
as a tiling pattern, can count too. So does a page with too much content to look through.

All pages of a document are looked at, not only the selected ones, so a tint looks the same on all
its pages. A document drawn as in print gets a line, with the first such page:

```text
Warning: pdf.by_standard: input.pdf: drawn as in print: overprint of a spot ink on page 3; -difPDFProof=false draws spot inks through their alternate colours
```

- `-difPDFProof=false`, before the first input, gives the first way for every document, and no
  line.
- `-dOverprint=/disable` turns overprint off, so no document is drawn the second way.
  `-dOverprint=/simulate` asks for what the default does.
- As in print, a tint of a spot ink goes straight towards the CMYK of its solid ink, as in the
  composite of `tiffsep`. Where the tint function is not a straight line from paper to the solid
  ink, the tint differs from the one through the alternate, on every page of the document.
- Text and images are sampled as the first way samples them, not as `tiffsep` does, so their edges
  can differ from its composite.
- `-dDownScaleFactor` and `-sDeviceLinkProfile` act on the four channels with the spot inks added.
- Each spot ink takes memory for its plane.

```sh
# every page; spot inks always through their alternate colours
ifpdf -q -sDEVICE=tiff32nc -difPDFProof=false -r72 -o cmyk%d.tif input.pdf
```

### Downscaling

`-dDownScaleFactor=N` on `tiffsep`, `tiffscaled32`, `psdcmyk` and `psdcmyk16`, and on
the RGB and gray devices `tiffscaled24`, `tiffscaled8`, `png16m`, `pngalpha`,
`png16malpha`, `pnggray`, `jpeg` and `jpeggray`, renders the page at the
resolution of `-r` and reduces each block of N × N pixels to one pixel. The error
diffusion devices `tiffscaled`, `pngmonod` and `tiffscaled4` take the same N, but sum
the block instead (see 1-bit output below).

- Each ink of the output pixel is the sum of the ink over the block, plus half of N²
  rounded down, divided by N² and rounded down; 8 and 16 bits alike. Pixels on the right
  and bottom edges that do not fill a block are dropped.
- On the RGB and gray devices the same rule takes each channel as the file stores
  it (255 is white), after the page is drawn in the device colour space or as the print
  proof. On `pngalpha` and `png16malpha` each colour counts by
  its alpha, so an edge keeps the colour of its object, and the alpha is the mean of the
  block, an exact half rounded down.
- Spot plates are reduced the same way, and the composite of `tiffsep` is built from the reduced
  plates. On `tiffscaled32` the spot inks are in the four channels before the reduction.
- N is a whole number from 1 to 8 written as one (`2`, not `2.0`), and the resolution
  divided by N is at least 1 on both axes; otherwise the run stops with `switch.value`,
  exit code 1, before anything is written. A page with a side of 1 to N - 1 pixels
  stops the run with `separate.size`, also before anything is written; a page with a side
  of 0 pixels is left out of the run with the warning `pages.too_small`.
- TIFF, PNG and JPEG files record the resolution divided by N. A PSD file records the resolution
  multiplied by the output side and divided by the rendered side, so the physical size
  of the rendered page is kept.
- With N = 1 the files are the same as without the switch.
- On `jpegcmyk` only N = 1 is taken; 2 to 8 stop with `switch.unsupported`, because gs
  reduces the page there otherwise than on `tiffscaled32`, in a way not yet measured.
- On `tiff32nc`, `tiff64nc`, `pamcmyk32`, `inkcov`, `ink_cov`, `tiffsep1`, `tiff24nc`,
  `tiffgray`, `pbmraw` and `pngmono` the switch has no effect at any value, as in gs.

## RGB and gray devices

These devices draw a file in one of two ways, and the file itself decides which, one input
at a time:

- **In the colour space of the device**, as ISO 32000-2 describes it (8.6.4.1, 10.2):
  DeviceRGB stays as it is on RGB devices, other colour goes through ICC profiles to the
  device profile, overprint is not applied (8.6.7).
- **As the print proof**, for a file made for print: the page is separated into plates, the
  plates are combined into CMYK, and the CMYK is converted through the print profile to the
  device profile. Overprint shows as it prints. Text and graphics share one anti-aliasing
  setting, the larger of `-dTextAlphaBits` and `-dGraphicsAlphaBits`; without these switches
  it is 1 (none), and 4 on `pngalpha`. On a page with transparency small text keeps the
  pixels it has on a page without it.

A file is made for print if either of these holds:

- Overprint: a graphics state with `/OP true` or `/op true` can be reached from the resources
  of a page, also through forms, patterns, Type 3 fonts, soft masks and annotations, whether
  the content sets it or not.
- It claims PDF/X, unless the print condition (the `GTS_PDFX` output intent) of every page is
  an RGB or a gray one.

All pages of the document are looked at, not only the selected ones, so a page looks the same
whatever the selection. A file with too many resources to look through counts as one with
overprint. Such a file gets a line, for example:

```text
Warning: pdf.by_standard: input.pdf: drawn as in print: PDF/X; -difPDFProof=false draws the colours of the device
```

Without a claim that counts, `overprint on page 3` stands in place of `PDF/X`. The line does not
stop a run under `-difPDFStrict`.

The keys choose the way too:

| Key, before the first input | A file made for print | Any other file |
|---|---|---|
| none, `-dOverprint=/enable`, `-dOverprint=/simulate` | print proof | colour space of the device |
| `-difPDFProof` | print proof | print proof |
| `-difPDFProof=false` | colour space of the device | colour space of the device |
| `-dOverprint=/disable` | overprint does not count: a file that claims PDF/X gives the print proof with every object knocking out, any other file the colour space of the device | colour space of the device |

The last `-difPDFProof` counts; with it there is no line.

The 1-bit devices `pbmraw`, `pngmono`, `pngmonod` and `tiffscaled` draw every file in the colour
space of the device, because a simulated black there would be a screen of dots. A file with
overprint gets a line that says it is not applied; `-difPDFProof` applies it, and
`-dOverprint=/simulate` without it is refused.

The profile keys mean the same both ways:

| Key | What it gives |
|---|---|
| `-sOutputICCProfile` | the device profile, RGB on RGB devices and gray on gray ones, also the one in the file; by default the engine's sRGB or sGrey |
| `-sDefaultRGBProfile` | the source of DeviceRGB; without it, in the print proof, the RGB print condition of a PDF/X file |
| `-sDefaultCMYKProfile` | the source of DeviceCMYK; in the print proof the print profile as well, so DeviceCMYK keeps its numbers and its overprint |
| `-sDefaultGrayProfile` | the source of DeviceGray; not applied in the print proof, where DeviceGray is the black ink, with a `switch.ignored` line |
| `-dBlackPtComp=0` | no black point compensation; in the print proof on the way into the plates only |
| `-dUsePDFX3Profile` | the print profile from the output intent, in the print proof; refused for a file with an output intent that is drawn in the colour space of the device |
| `-dDeviceGrayToK=false` | no action; `switch.ignored` where the file chose the print proof, refused with `-difPDFProof` |

On an RGB device DeviceRGB drawn in the colour space of the device keeps its numbers, whatever
`-sDefaultRGBProfile` says. The files carry the device profile (see each device below).

On `pngalpha` and `png16malpha` painted white is opaque, bare paper is transparent, and a
translucent object keeps its alpha, both ways. In the print proof the alpha is that of the page
drawn in the colour space of the device, raised only where the print colour needs more to show
over white, and over white the picture is that of `png16m`, to one level. The page is drawn
twice for it.

PNG and JPEG files record the resolution of the picture per axis: PNG in whole pixels per metre,
JPEG as its JFIF density in whole pixels per inch (none above 65,535). Without a number in
the output name, the PNG or JPEG files of all pages follow each other in one file or on
standard output.

### `png16m`

PNG with three 8-bit channels (RGB) on a white background. With the built-in sRGB the file
has an `sRGB` chunk (relative colorimetric) and the `gAMA` chunk PNG recommends with it;
with `-sOutputICCProfile` it has an `iCCP` chunk with that profile, named after the switch
value.

```sh
# every page; a file made for print is drawn as in print
ifpdf -q -sDEVICE=png16m -r72 -o page%d.png input.pdf
# every page as a print proof
ifpdf -q -sDEVICE=png16m -difPDFProof -r72 -o proof%d.png input.pdf
# every page in the colour space of the device
ifpdf -q -sDEVICE=png16m -difPDFProof=false -r72 -o device%d.png input.pdf
```

### `pngalpha`

PNG with four 8-bit channels (RGB and alpha): where the page has nothing drawn, the
image is transparent. The colour profile as on `png16m`.

### `png16malpha`

The same file as `pngalpha`; only the default anti-aliasing differs (see above).

### `jpeg`

JPEG with three colour components, the colour channels subsampled by two in both
directions. The quality is `-dJPEGQ` from 1 to 100; 0 or no switch gives 75. The colour
profile is embedded in APP2 `ICC_PROFILE` markers.

### `tiff24nc`

TIFF with three 8-bit channels (RGB). The files are uncompressed; `-sCompression=lzw`
writes LZW. The file carries the device profile (sRGB by default) and records its
resolution in ppi.

### `tiffscaled24`

- The file of `tiff24nc` with `-dDownScaleFactor` applied (see Downscaling above):
  samples, compression, profile, the print proof and the page rule as on `tiff24nc`. The
  file records the resolution divided by N, to 1/1000. Without the switch, or with
  `-dDownScaleFactor=1`, it writes the bytes of `tiff24nc` at the same `-r`.

```sh
# every page rendered at 144 ppi and reduced to 72 ppi
ifpdf -q -sDEVICE=tiffscaled24 -r144 -dDownScaleFactor=2 -o rgb%d.tif input.pdf
```

### `pnggray`

PNG with one 8-bit gray channel and an `iCCP` chunk with the gray profile, named
`sGrey-v4.icc` by default or after the `-sOutputICCProfile` value.

### `jpeggray`

JPEG with one component. The quality is set as on `jpeg`. The gray profile is embedded
in APP2 `ICC_PROFILE` markers.

### `tiffgray`

TIFF with one 8-bit gray channel where 255 is white. Compression is as on `tiff24nc`.
The file carries the device profile (sGrey by default) and records its resolution in
ppi.

### `tiffscaled8`

The file of `tiffgray` with `-dDownScaleFactor` applied, as `tiffscaled24` is the file of
`tiff24nc`.

### `pbmraw`

PBM (P4) with 1 = black: the `tiffgray` image of the page, with or without
`-difPDFProof`, put through the default gray screen (see 1-bit output below); without
`-difPDFProof` every paint but the 8-bit images named there keeps the 16-bit level of its
colour.
Without a
number in the output name the images of all pages follow each other in one file.
`-dDownScaleFactor`, `-dTextAlphaBits` and `-dGraphicsAlphaBits` have no effect, as in gs.

```sh
# every page as a screened 1-bit image at 150 ppi, one after another in one file
ifpdf -q -sDEVICE=pbmraw -r150 -o pages.pbm input.pdf
```

### `pngmono`

The pixels of `pbmraw` as a 1-bit gray PNG (0 is black), with the profile chunks of
`pnggray`. Pages are written as on `pnggray`.

### `pngmonod`

As `pngmono`, with the error diffusion instead of the screen; it takes
`-dDownScaleFactor` and `-dMinFeatureSize`, and anti-aliasing as `tiffgray`.

### `tiffscaled`

A bilevel TIFF (0 is black, Photometric 1) of the error diffusion of the `tiffgray`
image, with the profile of `tiffgray`. `-sCompression` takes `none` (the default), `lzw`,
`pack`, `g3`, `g4` and `crle` (as on `tiffsep1`); `-dDownScaleFactor` and
`-dMinFeatureSize` as on `pngmonod`.

## 1-bit output

ISO 32000-2 leaves the halftone and the transfer function to the output device and fixes
their order: colour conversion, then transfer, then halftone (10.5, 10.6). The 1-bit
devices take the 8-bit image of their family after every colour step and follow gs's
default device choices. One exception: on `pbmraw` and `pngmono` without
`-difPDFProof` and on `tiffsep1`, on a page whose resources carry no transparency sign
(used or not), that paints no `/BM` array, that has no transparency which only the engine
finds ([Ghostscript compatibility](compatibility.md)) and whose page group colour space, if
any, is the output's, every paint goes to the screen at the 16-bit level of its colour: fills,
strokes, glyphs, stencil masks, shadings, tiling patterns, images of 1, 2, 4 and 16 bits,
and images of 8 bits per component in Separation and DeviceN, and on `tiffsep1` also in
DeviceRGB, DeviceCMYK and ICCBased RGB and CMYK; the other 8-bit images (gray, `Indexed`,
and RGB and CMYK on `pbmraw` and `pngmono`) and every other page go at the 8-bit sample.
With `-sDeviceLinkProfile` on `tiffsep1` the link maps that 16-bit level and the plate
screens its 16-bit output; the 8-bit plate bytes below take the link at 8 bits. An 8-bit
DeviceGray image with a `/Decode` other than `[0 1]` or `[1 0]`, and on `pbmraw` and `pngmono`
an RGB or CMYK image of 1 to 8 bits with such a `/Decode`, goes at the 8-bit sample
⌊f·255⌋ of its decoded value f, as gs does.
On a page that paints a `/BM` array, has such transparency or whose page group colour space
differs from the output's, gs keeps the 16-bit level; the engine composes such a page by the standard and
screens its 8-bit composite. A coloured tiling pattern is screened in the phase of the
page; gs differs where its cells do not lie on whole screen tiles from the page origin.
On `tiffsep1`, on a page without spot inks, an 8-bit image of one component per sample
(DeviceGray, ICCBased gray, `Indexed` with the default `/Decode`) with no `/Mask`, drawn
with its axes along the device axes and with no transfer function of its own in effect, is
screened by its 8-bit plate byte as gs's 8-bit screen does: a byte b carries ink where the
gray screen turns the sample 255 − b black, which differs from a fill of b at 72 ppi for
b = 127 and 128 and at 300 ppi for b = 172 on cyan and magenta. An `Indexed` DeviceRGB
image there converts each palette entry as a DeviceRGB colour and takes the byte
round(o/257) of its 16-bit output o; over DeviceCMYK the palette bytes stay as they are.
Every other 8-bit image goes as above.

- Screen (`pbmraw`, `pngmono`, `tiffsep1`): below 150 ppi a 16 × 16 dispersed dither;
  from 150 ppi a dot screen at 45°, on `tiffsep1` cyan 75°, magenta 15°, yellow 90°, black
  and spot 45°; one 45° screen from 800 ppi. From 150 to 799 ppi the default transfer
  lightens the tones once. A fractional resolution builds the screen from the exact value.
- Error diffusion (`tiffscaled`, `pngmonod`, `tiffscaled4`): serpentine rows, the error
  in whole numbers truncated toward zero, weights 7, 3, 5 and 1 sixteenths; with
  `-dDownScaleFactor=N` each output pixel diffuses the sum of its N × N block.
  `-dMinFeatureSize` takes 0 to 4: 2, 3 and 4 keep lone pixels in 2 × 2 groups, 0 and 1
  leave the diffusion plain; other values stop with `switch.value`. On `tiffscaled4` the
  four inks of a row are diffused in the order C, M, Y, K, the error carried from one to
  the next.
- `/HT` halftones of the file are not used (10.6.5.1 lets a processor ignore them).

## PDF output

### `pdfwrite`

- Writes a complete new PDF file.
- Without switches that change content, the selected pages are copied: every object of
  the input is written with the same bytes, and the PDF version of the input is kept.
- When pages are left out or several inputs are joined, objects that nothing in the
  output refers to are not written.
- When pages of the first input are left out and more object numbers would be free than used,
  the objects get new numbers from 1, generation 0, and a reference to no object becomes `null`.
  Stream data are copied as they are. In the Rust API: `SaveOptions::dense`.
- A colour conversion (`-sColorConversionStrategy`, `/screen`, `/ebook`) converts the
  tables of tint functions and large images on all cores of the machine, and the output does
  not depend on their number. `-dNumRenderingThreads` has no action here, as in
  Ghostscript.
- `-sColorConversionStrategy=CMYK` converts to the profile of `-sOutputICCProfile`, else to that
  of the output intent of a definition file, or of a first input that claims PDF/X, else to the
  built-in print profile. The output intent with that profile stays in the output;
  `-dUsePDFX3Profile` takes the output intent of any file, `=false` the built-in profile
  ([Ghostscript compatibility](compatibility.md)).
- `-sColorConversionStrategy=RGB`, also as part of `-dPDFSETTINGS=/screen` and `/ebook`, and
  `=Gray` read the colours of a first input that claims PDF/X through the profile of its output
  intent, unless `-sDefaultCMYKProfile`, or for DeviceRGB `-sDefaultRGBProfile`, is given;
  `-dBlackText` and `-dBlackVector` judge by the same profiles. `-dUsePDFX3Profile=false` gives
  the built-in ones.
- Under a colour conversion a `Separation` or `DeviceN` space painted under several rendering
  intents, each `cs` or `CS` operator under one, gets a new colour space `/CV<n>` for each
  further result of its tint function, and the operators of that result select it; a `DeviceN`
  gets `/Colorants` entries of that result too. Two arrays of one ink name then differ, which
  PDF/X-4 and PDF/A-2 do not allow. Where the results differ and no operator can select them,
  the run stops with `transform.context`: one `cs` or `CS` painted under several intents;
  images, shadings, `Indexed` spaces or uncoloured patterns that use the space under several.
- Under a colour conversion an alpha soft mask that paints in the colour space of its caller
  converts. Where the conversion makes that space a Device space, an operator of the mask
  that sets a colour in it is left out: an alpha mask ignores colour.
- `-dCompatibilityLevel` sets the version of the output, from 1.3 to 1.7, or 2. A
  version below that of the input is reached by changing the document:
  - below 1.4 transparency is flattened as by
    [`-dHaveTransparency=false`](#-dhavetransparencyfalse), with the same colour, the same
    keys and the annotations drawn in; of an uneven `-r<x>x<y>` the image takes the larger
    value. The same holds for a file that is already PDF 1.3. Under `-dPDFX=1`, `=3` and `-dPDFA=1` the image is
    DeviceCMYK of the output condition; the same section lists what else differs there. In a file
    with no transparent page the keys of transparency are removed where a page, a kept
    annotation or the default resources of the form (`/DR`) reach them. An annotation
    that is not printed and has a transparent appearance keeps them, except a form field
    or a popup, which loses them with the warning `flatten.annotation_view`, and one
    hidden by a layer, which loses them with `flatten.layers`. A `/BM` of an annotation
    that is not printed and whose appearance is not transparent is taken out, with
    `flatten.annotation_view`. An object that none of these reaches keeps them too;
  - JBIG2 images below 1.4, JPEG 2000 and 16-bit images below 1.5 are written with
    Flate, or CCITT for 1 bit per pixel. Samples deeper than 8 bits are rounded to 8;
    nothing else is lost, so the file grows, several times where the images of the input
    are lossy. The opacity in the data of a JPEG 2000 image (`/SMaskInData`) becomes its
    `/SMask` at 1.4, where an image that has an `/SMask` of its own keeps that one; at 1.3
    the pages that draw such an image are flattened, and the image itself is written opaque;
  - a font with a predefined CMap that the version does not know yet gets the CMap as a
    stream in the file: `GBKp-EUC`, `GBK2K` and `HKscs-B5` below 1.4, `UniGB-UTF16`,
    `UniCNS-UTF16`, `UniJIS-UTF16` and `UniKS-UTF16` below 1.5, each with `-H` and `-V`
    (ISO 32000-2, 9.7.5.2);
  - below 1.5 optional content is resolved, its hidden content removed;
  - below 1.6 an OpenType font program is written as what it holds: a TrueType program
    (`/FontFile2`) or a bare CFF program (`/FontFile3` with `/Type1C` or
    `/CIDFontType0C`);
  - a PDF 2.0 input is lowered by what it uses; its UTF-8 text strings become UTF-16BE,
    also those kept in a stream (the rich text `/RV` of a field, a script `/JS`) and those in
    the property lists of marked content on the pages.

  The warning `version.changed` reports lost sample depth and what stays in the file for
  an older reader to ignore: `/VE` at 1.5; `/UseBlackPtComp`, `/HTO` and a page's
  `/OutputIntents` of a PDF 2.0 file; keys of transparency that could not be removed; UTF-8
  text in a marked-content sequence that could not be rewritten, and content that could not be
  read and so was not searched for such text. At 1.3 it also gives the
  number of images whose opacity in the data is not written: only a flattened page keeps
  it. It names the page and the object, where there
  is one, and so does `version.lower`: `(page 3, object 5 0)`.
  What cannot be converted stops the run with `version.lower`, which gives the reason:
  - `/UserUnit` below 1.6;
  - in a PDF 2.0 file, an annotation with a blend mode other than Normal or Compatible, with an
    appearance stream or without. A printed one passes where its page becomes an image before the
    image keys run: below 1.4 without `-dPDFA`, unless a strategy stands beside
    `-difPDFKeepUnconverted=true`, and under `-dPDFA=1` with an output condition, except in
    [the cases where the image is made after them](#-dhavetransparencyfalse);
  - below 1.4 in a PDF 1.x file, a printed annotation with such a blend mode under `-dPDFX=1`,
    `=3` or `-dPDFA` without an output condition;
  - below 1.4 in a PDF 1.x file, a printed annotation with such a blend mode and no appearance
    stream, on a page without other transparency, also where the page is not made an image before
    the image keys run: beside a strategy with `-difPDFKeepUnconverted=true`, in the other cases
    of that section, and beside `-dPDFA=2` or `=3`. With an appearance stream its page becomes an
    image there;
  - neither stops the run for its blend mode with `-dPreserveAnnots=false`, where a printed one is
    painted into the page and another one leaves, or with `-dHaveTransparency=false` without
    `-dPDFX` and `-dPDFA`;
  - at 1.4, a JPEG 2000 image with opacity in its data that is itself used as a soft mask,
    whose opacity channels are arranged in a way the engine does not read, or that is
    indexed with `/SMaskInData` 2 over a base colour space whose value range the engine
    cannot take for `/Matte` (such as an `ICCBased` one with a `/Range` of its own);
  - an image with a colour key
    `/Mask` whose values would no longer fit the new samples, with data in an external
    file, or with data that do not decode or are damaged (a JPEG 2000 image whose header declares
    tiles the data do not hold among them); an indexed image of 16 bits;
    a 16-bit inline image;
  - a JPEG 2000 image without `/ColorSpace` used as a soft mask that has more than one
    component, or that is used as an image too while its data name a colour space;
  - an OpenType program with a `CFF2` table, with tables that do not fit the type of its
    font, that cannot be read, or in an external file;
  - hidden optional content that cannot be removed, or membership dictionaries with more than
    16,777,216 elements to read.

  Below 1.5 the file has a cross-reference table. `2` writes the PDF 2.0 header and
  changes nothing else; a graphics state with transfer functions stops the run with
  `version.lower`.
- With `-dWriteObjStms=false` and `-dWriteXRefStm=false` the file has a cross-reference
  table and no object streams; without them the layout of the input is kept.
- With `-dFastWebView` the file is linearized (ISO 32000-2, Annex F): a viewer can show its
  first page before the whole file has arrived. Each file of `%d` is, and a PDF/A or PDF/X file
  too. The objects get new numbers; their values stay. Such a file has cross-reference
  tables and no object streams, so `-dWriteObjStms=true` and `-dWriteXRefStm=true` with it give
  the warning `switch.ignored`. A document that cannot be linearized is written as an ordinary
  file with the warning `pdf.linearization`. In the Rust API: `SaveOptions::linearized`.
- Numbers without an object are free. When there are more than 100000 of them, a
  cross-reference stream lists only object 0 and the numbers in use, unless the numbers in
  use form too many separate ranges (250000 at the default limits): then it lists the free
  numbers too. A cross-reference table, which lists every number, may be refused with
  `pdf.limit` (see [limits.md](limits.md)).
- `-dPDFX=1` and `=3` write PDF 1.3 with transparency flattened, `=4` writes PDF 1.6. A
  page without a TrimBox gets one equal to its visible area (the CropBox within the
  MediaBox), and under `=3` and `=4` a BleedBox too; transfer functions are removed. The
  output intent comes from pdfmarks, in a definition file given as an input or in `-c`. `=4` writes the
  PDF/X-4 claim when the written file passes the PDF/X-4 check; `=1` and `=3` write only
  the claim of a `/DOCINFO` mark. Under every policy a TrimBox, ArtBox or
  BleedBox that is not an array, an array with an item that refers to a reference chain
  that loops, or a reference chain that ends at an object-stream member whose value is a
  single reference, which the engine and Ghostscript read as absent, is removed, or
  replaced where a box is written at that key; the box rules are then judged on the
  written file.
- `-dPDFX=4` removes `/HalftoneName` from a halftone that defines its screen without it,
  and `/TransferFunction /Identity` where ISO 15930-7, 6.13 forbids it; the other entries
  of the halftones stay. `=1` and `=3` do so only when the input or a `/DOCINFO` mark
  states a PDF/X claim the engine can check; without one the halftones stay as they are,
  with no warning. Every `-dPDFX` mode drops the PDF/A identification of the input, which
  this conversion does not check.
- `-dPDFX=4` names a default optional content configuration without a name `Default` and
  adds the groups its `/Order` lacks to the end, so a viewer lists layers it hid. It adds
  to a DeviceN the `/Colorants` entries it lacks from the Separations of the file.
- `-dPDFX=4` writes a property that the XMP gives twice with one value once, and of several
  `pdfxid:GTS_PDFXVersion` only `PDF/X-4`; another known claim among them is dropped with a
  warning, and refused under `-dPDFACompatibilityPolicy=2`. Two different values of a property
  that the conversion does not set keep the file from the claim.
- An `xmp:CreateDate` or `xmp:ModifyDate` that is not a date is replaced from `/CreationDate`
  or `/ModDate` under `-dPDFX=4`. An `xmp:MetadataDate` that is not a date keeps the file from
  the claim, and no key mends it.
- `-dPDFX=4` never invents `/Trapped`, and has no date to write when the file has none.
  When only the author can state what is missing, the warning (or, under
  `-dPDFACompatibilityPolicy=1` and `=2`, the error) names the keys. Give them in the
  `/DOCINFO` of a definition file that follows the input, as in
  `ifpdf -sDEVICE=pdfwrite -dPDFX=4 -o out.pdf in.pdf author.ps` with this `author.ps`
  (use your own values):

  ```postscript
  [ /Trapped /False /CreationDate (D:20261226120000Z) /DOCINFO pdfmark
  ```

  Without a file: `in.pdf -c "[ /Trapped /False … /DOCINFO pdfmark"`, the mark behind the
  input (see [Marks in `-c`](cli.md#marks-in--c)).
- With a number in the output name, each page is its own PDF, without the bookmarks of an
  input of more than one page (`pdfwrite.outline_dropped`); `-` writes to standard output.
- Several inputs are joined in their order, with the bookmarks, page labels, named
  destinations, form fields and attachments of every input:
  - the bookmarks of a later input follow at the top level, open or closed as in their
    file; an item whose page is not taken keeps its title and has no destination;
  - each page keeps the label it shows in its own file; pages of a file without labels
    count 1, 2, 3; if no input has labels, the output has none;
  - a link of a later input leads to a page of its own file; a destination name that the
    output has already is not carried (`pdfwrite.join_names`);
  - form fields come with the widgets of the pages taken; a field name that is taken gets
    `_2`, `_3` and so on (`pdfwrite.join_fields`), and a name that an action or a signature lock
    gives without the file having such a field counts as taken from then on; `/XFA`, which describes the form of one
    file, is not carried from a later input, and that of the first input goes where both
    have fields (`pdfwrite.join_form`);
  - attachments come whatever pages are taken; the same file under the same key stays one
    entry, another file under a taken key gets a new key (`pdfwrite.join_files`);
  - a destination on a structure element becomes one on the page of the element;
  - an embedded go-to action into the file itself names the page and the place of the
    attachment's annotation in the output, and is removed where that page is not taken;
  - an annotation without `/Subtype`, and a shown widget without a field type or name, are
    left out (`pdf.gs_repair`);
  - a stream with data in an external file is copied as it is; its file is not read for a
    later input of another folder or with other file-access keys than the first
    (`pdf.external_file`);
  - document scripts, metadata, the opening action, the page mode, the viewer preferences,
    the structure tree and the trees of `/Names` other than destinations and attachments are
    those of the first input only; those trees of a later input are named by
    `pdfwrite.join_names`.
- When pages of one input are left out, each page that stays keeps its label, and names,
  destinations and GoTo actions that lead to a page left out are removed; an outline item
  keeps its title. A page number in place of the page reference in a destination of the file
  itself counts the pages of the input (`pdf.gs_repair`). The structure of the pages that stay
  is kept; a structure element whose content is all on pages left out is removed, with its
  `/ActualText`, `/Alt` and `/E`.
- A page list of one input may go back to an earlier page (`-sPageList=3,even:4-` on three
  pages: pages 3, 2) or take a page again (`-sPageList=1-3,5-` on three pages: pages 1, 2,
  3, 3):
  - a page that only comes later keeps its form fields, links, bookmarks, names and
    structure;
  - a page taken again has annotations and form fields of its own; its fields get a new
    name (`two_2`, `pdfwrite.join_fields`), for two fields of one name would be one field,
    and where fields are copied, `/XFA` and `/NeedsRendering` go (`pdfwrite.join_form`);
  - links of the other pages, names and bookmarks lead to the first of the two pages; a link of
    the second page to itself, given by a page reference, stays on it;
  - the second page is not in the structure tree and has no article beads (`/B`);
  - such a list is refused (`pdf.unsupported`) where the last page of the part that rises
    from its start is one page object that stands twice in that part, or lies below a page
    tree node written directly in `/Kids`.
- Files made for different print conditions give an output without an output intent and without a
  PDF/X or PDF/A claim, with the warnings `pdf.output_intent` and `conform.dropped`; the colours
  keep their numbers ([Ghostscript compatibility](compatibility.md)).
- A PDF/X or PDF/A claim of the first input that the joined file breaks is removed
  (`conform.dropped`).
- The help lists the rest: what happens to dates, `/ID` and `/Rotate`.

```sh
# copy the pages of input.pdf into a new file
ifpdf -q -sDEVICE=pdfwrite -o copy.pdf input.pdf
```

#### Removing device settings

Four keys take settings of the output device out of every graphics state dictionary
(`/ExtGState`, ISO 32000-2, 8.4.5) of the document, whatever their value:

| Key | Entries removed |
|---|---|
| `-dPreserveOverprintSettings=false` | `/OP`, `/op` (`/OPM` stays) |
| `-dUCRandBGInfo=/Remove` | `/BG`, `/BG2`, `/UCR`, `/UCR2` |
| `-dTransferFunctionInfo=/Remove` | `/TR`, `/TR2` |
| `-dPreserveHalftoneInfo=false` | `/HT` |

- The `gs` operators, the dictionaries and their other entries stay. Without a key or a
  `-dPDFSETTINGS` set all these entries stay; Ghostscript removes `/HT` without a key too.
- The removal comes first: black paint, colour conversion and flattening see a document
  that never had the entries. A page with `/TR` is flattened without the key too: the
  transfer function is ignored (ISO 32000-2, 10.5) and is not in the image.
- `/TR` of a soft mask dictionary stays: it is the function of the mask (ISO 32000-2,
  11.6.5.1), not a device setting. Ghostscript removes it under `/Remove`, though not
  under `-dPDFX=4` and `-dPDFA=2`, and the masked page changes (measured).
- A graphics state reached through a reference to another reference keeps its entries.
- `-dTransferFunctionInfo=/Apply` is refused with `switch.unsupported`.

#### `-dHaveTransparency=false`

Each transparent page becomes one image of the whole page; opaque pages stay as they are.

- The resolution is that of `-r`, 720 ppi without it. Two different values (`-r300x150`)
  are refused with `switch.unsupported`.
- The colour of the image is the first of these that applies:
  1. the space of `-sColorConversionStrategy=CMYK`, `Gray` or `RGB`;
  2. DeviceCMYK through the CMYK profile of an output intent of the file: the first with
     `/S /GTS_PDFX` that has one, else the first that has one (Ghostscript writes DeviceRGB here);
  3. DeviceRGB, through `-sOutputICCProfile` when it is an RGB profile, else
     `-sDefaultRGBProfile`, else the engine's RGB profile.
- A CMYK image keeps the spot inks as plates of their own, in a `/DeviceN` image
  (Ghostscript writes DeviceCMYK). In a gray or RGB image a spot ink is painted through
  its alternate space.
- `-sDefaultGrayProfile` and `-sDefaultRGBProfile` are the sources of Device colour, and
  `-sDefaultCMYKProfile` where the file has no CMYK output intent: beside one DeviceCMYK
  stays the numbers of that condition.
- `-dBlackPtComp` acts on the image, on without it, where the graphics state has no
  `/UseBlackPtComp` `ON` or `OFF` and the intent is not absolute colorimetric (ISO 32000-2,
  8.6.5.9).
- `-dRenderIntent` replaces the rendering intents of the page, without it they stand.
  `-dVectorIntent`, `-dTextIntent` and `-dImageIntent` come before it for the marks of their
  kind, and so do `-dVectorBlackPt`, `-dTextBlackPt` and `-dImageBlackPt` before
  `-dBlackPtComp`, `-dVectorKPreserve`, `-dTextKPreserve` and `-dImageKPreserve` before
  `-dKPreserve`; beside `-sColorConversionStrategy` they are refused.
- `-dKPreserve=1` and `=2` act in a CMYK image only, those of the kinds too.
- `-dOverrideICC=true` without a strategy and `-dUseFastColor=true` do not act on the image: the
  warning `switch.ignored` names them where a page was flattened. `-sVectorICCProfile`,
  `-sTextICCProfile` and `-sImageICCProfile` do not act on it either, with the same warning:
  an image has one colour space.
- The image keys and `-dPDFSETTINGS` act on the image as on any other, except beside a
  strategy with `-difPDFKeepUnconverted=true` at a version below 1.4.
- The annotations that print are drawn into the image and leave `/Annots`. A link whose
  border prints is one of them and loses its action; a link of border width 0 stays.
  Ghostscript draws annotations that do not print too and drops `/Annots`. Form fields
  whose widgets are drawn into the image leave the form (`flatten.form`).
- A flattened page has no layers and no structure tags left: its visible content is in the
  image, with the warnings `flatten.layers` and `flatten.structure`.
- A page that cannot be flattened stops the run (`flatten.not_ready`, `flatten.render`), and
  so do more spot inks than a CMYK image can hold (`flatten.spots`): four in a PDF below 1.5.
- Under `-dPDFX=4`, `-dPDFA=2` and `=3` the rules above hold.
- Rule 2 counts an output intent of a definition file or of `-c` too; it replaces those of
  the input. In a join of files for different print conditions it counts the intent of the first
  input, though the output has none.

Under `-dPDFX=1`, `=3` and `-dPDFA=1` the key changes nothing: these flatten to their output
condition themselves. The rules above hold for that image too, with these differences:

- It is always DeviceCMYK, with spot inks as plates, through the CMYK profile of the output
  intent; under `-dPDFX=1` and `=3` without one, through that of
  `-sColorConversionStrategy=CMYK`. Without either, `-dPDFX=1` and `=3` stop with
  `version.lower`. `-dPDFA=1` without an output intent with a CMYK profile keeps the
  transparency and writes no claim; under `-dPDFACompatibilityPolicy=1` and `=2` the run stops.
- Of an uneven `-r<x>x<y>` it takes the larger value on both axes, with the warning
  `switch.ignored`.
- `-dPDFA=1` also makes an image of an opaque page with a transparency group; such a page
  keeps its annotations and form fields. That image is made after the image keys have run, so
  they and `-dPDFSETTINGS` leave it as it is.
- They leave the image as it is too beside a strategy with `-difPDFKeepUnconverted=true`, and
  where a definition file or `-c` brings the output intent beside a strategy whose colours go to
  another profile.

```sh
# every transparent page as one image at 150 ppi
ifpdf -q -sDEVICE=pdfwrite -dHaveTransparency=false -r150 -o flat.pdf input.pdf
```

#### `-dAutoRotatePages`

`/PageByPage` turns each page by its own text, `/All` turns all pages by one angle, found
from the text of all of them; `/None`, the default, keeps `/Rotate`. Only `/Rotate`
changes: page boxes and content stay as they are.

- The new `/Rotate` is the one at which most of the text reads upright. The direction of
  the text is taken to the nearest quarter turn; text on an exact diagonal does not count.
  On a tie, text already upright on the shown page wins, else the direction with the
  smallest counter-clockwise angle there.
- Each character counts by the bytes of its code, whatever its size, spaces and invisible
  text included. Text in forms, tiling patterns (once for each pattern of a page), Type 3
  glyphs, hidden layers and soft mask groups counts.
- A character outside the crop box or outside the bounds of the clipping path does not
  count, and of the annotations only those that print. The crop box is that of the input:
  a crop by a pdfmark comes after the turn, as in Ghostscript (measured). Ghostscript counts a string that
  leaves the page or the clip whole, and hidden annotations too (measured).
- A page without counted text keeps its `/Rotate` under `/PageByPage` and turns with the
  others under `/All`; a document without text stays as it is.
- A page whose content ends in an error neither counts nor turns, with a
  `switch.ignored` warning that names it.
- With `-dNoOutputFonts` no page is turned, as in Ghostscript. A page flattened by
  `-dHaveTransparency=false`, by a `-dCompatibilityLevel` below 1.4 without `-dPDFX` and
  `-dPDFA`, or by `-dPDFX=1`, `=3` and `-dPDFA=1` before the image keys run
  ([the cases where it is made after them](#-dhavetransparencyfalse)), has no text left.

```sh
# turn each page to the direction of its text
ifpdf -q -sDEVICE=pdfwrite -dAutoRotatePages=/PageByPage -o upright.pdf input.pdf
```

#### `-dPDFSETTINGS`

`-dPDFSETTINGS=/screen`, `/ebook`, `/printer` and `/prepress` apply what the set changes
against `/default`. `/default` is accepted and changes nothing.

| Set | Colour | PDF version | Colour and gray images | 1-bit images | Fonts |
|---|---|---|---|---|---|
| `/screen` | to RGB | 1.5 | 72 ppi, average; JPEG QFactor 0.76, 4:2:0 | 300 ppi | as without a set |
| `/ebook` | to RGB | 1.5 | 150 ppi, average; JPEG QFactor 0.76, 4:2:0 | 300 ppi | as without a set |
| `/printer` | as written | as written | 300 ppi, average; JPEG QFactor 0.4, 4:4:4 | 1200 ppi | embedded |
| `/prepress` | as written | as written | 300 ppi, bicubic; JPEG QFactor 0.15, 4:4:4 | 1200 ppi | embedded |

- The ppi values are the target resolutions; the downsampling threshold is 1.5 in every
  set.
- Lossless photographs are written as JPEG, also where they are not downsampled, and JPEG
  images with a mask or a colour key are encoded again. To keep photographs lossless, give
  `-dAutoFilterColorImages=false -dColorImageFilter=/FlateEncode` and the same pair for
  `Gray`.
- `/screen` and `/ebook` take overprint, black generation and undercolour removal out of
  the graphics states, as `-dPreserveOverprintSettings=false` and `-dUCRandBGInfo=/Remove`
  do ([above](#removing-device-settings)); `/ebook` also turns the pages, as
  [`-dAutoRotatePages=/All`](#-dautorotatepages). `-dPreserveOverprintSettings=true`,
  `-dUCRandBGInfo=/Preserve` and `-dAutoRotatePages=/None` keep them.
- An explicit switch wins over the set, in any order. Of two sets the last one acts.
- The colour conversion of `/screen` and `/ebook` is that of
  `-sColorConversionStrategy=RGB`: it refuses what that switch refuses, and
  `-difPDFKeepUnconverted=true` applies to it.
- With `-dPDFA` or `-dPDFX` the version follows that switch, not the set.
- Where the file cannot be lowered to 1.5 (`/UserUnit`, for example), `/screen` and
  `/ebook` keep its version and warn. An explicit `-dCompatibilityLevel=1.5`, and
  `-difPDFStrict`, stop the run with `version.lower` instead.
- `/printer` and `/prepress` embed the standard 14 fonts too, Symbol and ZapfDingbats
  among them. `-dEmbedSubstituteFonts=false` turns embedding off.

The file can come out larger than the input, above all under `/screen` and `/ebook` with
spot inks: the conversion to RGB writes the tint functions of the inks as tables of
samples, which can take megabytes. Private application data (`/PieceInfo`) is kept.

A part of a set that the engine does not do is named in a `switch.ignored` warning, once a
run; with `-difPDFStrict` it is an error.

| What is left out | Set | Warned | No warning with |
|---|---|---|---|
| Colours are not tagged with ICC profiles | `/printer` | on every run | `-sColorConversionStrategy=LeaveColorUnchanged` |
| The PDF version is kept | `/screen`, `/ebook` | when the file cannot be lowered to 1.5 | |

```sh
# a smaller copy for the screen: RGB, images at 72 ppi
ifpdf -q -sDEVICE=pdfwrite -dPDFSETTINGS=/screen -o small.pdf input.pdf
```

## Text output

### `txtwrite`

- The text of the selected pages, with the Unicode of each glyph from the font's
  `/ToUnicode`, its glyph name or the Unicode map of its CJK collection
  (`Adobe-<Ordering>-UCS2`), in that order (ISO 32000-2, 9.10.2).
- `-dTextFormat` chooses the form, 3 by default: 0 and 1 are XML with the position of every
  string and character (1 groups them into blocks and lines), 2 is plain text in UTF-16LE
  with a byte order mark, 3 is plain text in UTF-8, and 4 is XML with the text matrices.
  Plain text places each string on a line and column of a character grid of the page.
- Positions are pixels at the resolution of the run, from the top left of the page.
- `-o` with a name writes all pages into one file; a number in the name, such as `%d`,
  gives each page its own file; `-o -` writes to standard output (use `-q` with it).

```sh
# the text of every page as UTF-8 plain text
ifpdf -q -sDEVICE=txtwrite -o text.txt input.pdf
```

## Page boxes

### `bbox`

- For each selected page two lines on standard error with the box of its marks, in points
  from the lower left corner of the page as printed: `%%BoundingBox:` in whole points and
  `%%HiResBoundingBox:` with six decimals. No file is made, also with `-o`, and `-q` does
  not hide the lines.
- The box holds the pixels the marks touch at the resolution of the run, 4000 ppi without
  `-r`. No page is rendered, so a high resolution costs no memory.
- A page without marks gives `0 0 0 0` and four times `0.000000`.
- White does not count: fills, strokes and text in a colour that the 8-bit RGB devices give
  as 255 255 255. With `-dWhiteIsOpaque` it counts. Images, patterns and shadings count
  whole, whatever their colour; a fully transparent mark counts too.
- Marks are cut to the part of the page the raster devices show (without a page box switch,
  the `/MediaBox` cut to the `/CropBox`) and to the sheet of `-g`. The page box switches,
  `/Rotate`, `/UserUnit`, `-dShowAnnots` and `-dPrinted` act as on the raster devices.
- `-dFILTERIMAGE`, `-dFILTERTEXT`, `-dFILTERVECTOR`, `-dBlackText` and `-dBlackVector` are
  refused.
- With `-dPDFSTOPONERROR` before the input the run stops at the first broken page, after
  the lines of the pages before it.

```sh
# the box of the marks of every page, on standard error
ifpdf -q -sDEVICE=bbox input.pdf
```

## No output

### `nullpage`

Reads and draws the selected pages and writes nothing; `-dNODISPLAY` selects it as well.

## Devices that are not supported

The devices on the `not supported:` line of the [help](cli-help.txt), and any other
name, are refused with `device.unsupported` and exit code 1.

## Large TIFF files

A TIFF file is classic TIFF while it is at most 4 GiB minus one byte, and BigTIFF, with
64-bit offsets, above that. The choice follows the size of the file as written, so with
compression it depends on the content; the same input and switches always give the same
choice. A 1-bit file is BigTIFF already just below the limit, within 1,024 bytes and one
byte a strip of it. For a TIFF of several pages the size is that of the whole file. A
reader of a BigTIFF file must support it.

## Colour profiles in files

`tiff32nc`, `tiffscaled32`, `tiffscaled4`, `tiff64nc`, `psdcmyk`, `psdcmyk16` and `jpegcmyk`
carry the output profile. The RGB and gray devices carry the profile of their pixels: TIFF
files as their ICC profile tag, JPEG files in APP2 markers, PNG files in an `iCCP` chunk, or
with the built-in sRGB as an `sRGB` chunk. `tiffsep`, `tiffsep1`, `pamcmyk32` and `pbmraw`
carry no profile.

## Determinism

The same build of the engine, the same input and the same switches give the same bytes
in every output file and the same standard output. TIFF files have no software or date
tags, PAM files no comment line, PNG files no time or text chunks, and `pdfwrite` takes no
date and no `/ID` from the clock or at random: where an edit changes a file that claims PDF/X,
or `-dPDFX=4` converts it, the new date is one second after the latest date in the file. A PDF/A
claim needs none. The tests run every example on these guide pages twice and compare the files
and the standard output byte for byte.

Output of another build, for example on another operating system or processor, is not
promised to be the same bytes.
