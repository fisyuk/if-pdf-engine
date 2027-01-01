<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/fisyuk/if-pdf-engine/main/docs/brand/lockup/lockup-dark.svg">
  <img src="https://raw.githubusercontent.com/fisyuk/if-pdf-engine/main/docs/brand/lockup/lockup.svg" alt="ifPDF" width="222" height="74">
</picture>
</p>

`ifpdf` is the command-line program of ifPDF Engine, an open prepress engine for PDF written in
Rust. It works on native PDF, with no intermediate format, and changes only what it is asked to
change:

- **Inspect:** `ifpdf info` prints document facts as JSON without rendering: pages and boxes,
  inks, colour spaces, fonts, PDF/X facts.
- **Render:** pages to separations, one plate per ink, and composite previews.
- **Write and edit:** a new PDF with selected pages, page and content editing.
- **Ghostscript command line:** a Ghostscript command line that processes PDF keeps working when
  `gs` is replaced with `ifpdf`, within what the engine does; what it does not do, such as
  PostScript input, is refused with a clear message and exit code.

## Install

The build needs a C compiler: the program bundles C libraries (LittleCMS, libjpeg-turbo, OpenJPEG,
FreeType) and compiles them from source.

```sh
cargo install --locked ifpdf
```

The build uses the dependency versions recorded in the package; with `--locked` cargo stops
instead of changing them. Ready-made archives for
macOS, Linux and Windows are on the [Releases](https://github.com/fisyuk/if-pdf-engine/releases) page.

## First commands

```sh
# help: devices, switches and how each switch is treated
ifpdf -h

# document facts as JSON, without rendering
ifpdf info input.pdf

# separations of every page at 72 ppi: one TIFF per ink
ifpdf -q -sDEVICE=tiffsep -r72 -o plates%d.tif input.pdf
```

## Documentation

The [repository README](https://github.com/fisyuk/if-pdf-engine/blob/main/README.md) and the
[guide](https://github.com/fisyuk/if-pdf-engine/tree/main/docs/guide): the
[command line](https://github.com/fisyuk/if-pdf-engine/blob/main/docs/guide/cli.md),
[Ghostscript compatibility](https://github.com/fisyuk/if-pdf-engine/blob/main/docs/guide/compatibility.md),
[limits and protection](https://github.com/fisyuk/if-pdf-engine/blob/main/docs/guide/limits.md) and
[using the engine as a library](https://github.com/fisyuk/if-pdf-engine/blob/main/docs/guide/embedding.md).

Ghostscript is a trademark of Artifex Software, Inc.; ifPDF Engine is not affiliated with Artifex.

## License

Apache License 2.0; see `LICENSE` and `NOTICE`. Bundled third-party code and data (C libraries,
fonts, ICC profiles) keep their own licenses: see
[THIRD-PARTY-LICENSES.md](https://github.com/fisyuk/if-pdf-engine/blob/main/THIRD-PARTY-LICENSES.md).
