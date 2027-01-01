<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/lockup/lockup-dark.svg">
  <img src="docs/brand/lockup/lockup.svg" alt="ifPDF" width="222" height="74">
</picture>
</p>

<p align="center">
<b>Open prepress engine for PDF, written in Rust.</b><br>
Separations, document facts and page editing on native PDF, with a Ghostscript-compatible command line.<br>
Apache License 2.0 · macOS, Linux and Windows
</p>

<p align="center">
<a href="https://github.com/fisyuk/if-pdf-engine/releases/latest"><img src="https://img.shields.io/badge/macOS-Apple%20silicon-5E7A1B?style=for-the-badge&labelColor=372557" alt="Download for macOS, Apple silicon"></a>
<a href="https://github.com/fisyuk/if-pdf-engine/releases/latest"><img src="https://img.shields.io/badge/macOS-Intel-5E7A1B?style=for-the-badge&labelColor=372557" alt="Download for macOS, Intel"></a>
<a href="https://github.com/fisyuk/if-pdf-engine/releases/latest"><img src="https://img.shields.io/badge/Linux-x86__64-5E7A1B?style=for-the-badge&labelColor=372557" alt="Download for Linux, x86_64"></a>
<a href="https://github.com/fisyuk/if-pdf-engine/releases/latest"><img src="https://img.shields.io/badge/Windows-x86__64-5E7A1B?style=for-the-badge&labelColor=372557" alt="Download for Windows, x86_64"></a>
</p>

<p align="center">
<a href="https://ifpdf.app/engine">Website</a> ·
<a href="docs/guide/README.md">Guide</a> ·
<a href="docs/guide/compatibility.md">Ghostscript compatibility</a> ·
<a href="CHANGELOG.md">Changelog</a> ·
<a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
<a href="https://github.com/fisyuk/if-pdf-engine/releases/latest"><img src="https://img.shields.io/github/v/release/fisyuk/if-pdf-engine?label=release&color=372557" alt="Latest release"></a>
<a href="LICENSE"><img src="https://img.shields.io/badge/licence-Apache--2.0-372557" alt="Licence: Apache-2.0"></a>
<a href="https://crates.io/crates/ifpdf"><img src="https://img.shields.io/crates/v/ifpdf?color=372557" alt="ifpdf on crates.io"></a>
<a href="https://docs.rs/ifpdf"><img src="https://img.shields.io/docsrs/ifpdf" alt="Documentation on docs.rs"></a>
</p>

<p align="center">
<img src="docs/guide/img/label-plates.png" alt="The files ifpdf writes for a sample sachet of instant soup: the composite sep1.tif and one plate per ink, sep1(Cyan).tif, sep1(Magenta).tif, sep1(Yellow).tif, sep1(Black).tif and the spot inks sep1(Tomato Red).tif, sep1(Green).tif, sep1(White).tif and sep1(Die).tif." width="760">
<br>
One page, one plate per ink: <code>ifpdf -q -sDEVICE=tiffsep -r150 -o sep%d.tif <a href="docs/guide/examples/label.pdf">label.pdf</a></code><br>
<sub>Engine output; the plates are shown in the colours of their inks.</sub>
</p>

---

**ifPDF Engine** (`ifpdf`) is made for prepress work and for developers who build print
automation around PDF. It works on native PDF, with no intermediate format, and changes only
what it is asked to change.

> **Early development.** While the version is 0.x, the command line and the API may change in
> any release ([versioning](CHANGELOG.md#versioning)).

## What it does

| Area | What you get |
|---|---|
| **Render** | Pages to separations, one plate per ink, and composite previews. |
| **Inspect** | Document facts as JSON without rendering: pages and boxes, inks, colour spaces, fonts, PDF/X. |
| **Text and boxes** | The text of the pages (`txtwrite`), the box of the marks for cropping (`bbox`), ink coverage of each page (`inkcov`). |
| **Write and edit** | New PDF from selected pages, page and content editing, objects moved between documents; inks are first-class objects. |
| **Read** | Parser, document model, content interpreter, colour, fonts and images by ISO 32000-2. |
| **Command line** | One program, `ifpdf`, for every operation; own switches on top of the compatible ones ([compatibility](#ghostscript-compatibility)). |

Standards come first: ISO 32000-2, ICC.1 v4 / ISO 15076-1, PDF/X (ISO 15930).

## Quick start

```sh
# document facts as JSON, without rendering
ifpdf info input.pdf

# separations of every page at 72 ppi: one TIFF per ink
ifpdf -q -sDEVICE=tiffsep -r72 -o plates%d.tif input.pdf

# a new PDF with the selected pages
ifpdf -q -sDEVICE=pdfwrite -sPageList=1 -o selected.pdf input.pdf

# all devices and switches, and how each switch is treated
ifpdf -h
```

`input.pdf` stands for your file. The test suite runs these commands on every change.

## Install

### Download

Pick the archive for your system on the [Releases](https://github.com/fisyuk/if-pdf-engine/releases) page:

| System | Archive |
|---|---|
| macOS 11+, Apple silicon | `if-pdf-<version>-aarch64-apple-darwin.tar.gz` |
| macOS 10.12+, Intel | `if-pdf-<version>-x86_64-apple-darwin.tar.gz` |
| Linux x86_64, glibc 2.17+ | `if-pdf-<version>-x86_64-unknown-linux-gnu.tar.gz` |
| Windows 10+, x86_64 | `if-pdf-<version>-x86_64-pc-windows-msvc.zip` |

Each archive holds the `ifpdf` program with `LICENSE`, `NOTICE`, `README.md`,
`THIRD-PARTY-LICENSES.md` and `RUST-STD-COPYRIGHT.html`.

<details>
<summary>Checking the download, and the first start on macOS and Windows</summary>

Check the archive next to the `SHA256SUMS` file of the release:

```text
shasum -a 256 -c SHA256SUMS --ignore-missing
```

On Windows, compare the hash that `Get-FileHash <archive>` prints with the line of the archive in
`SHA256SUMS`.

On macOS, the programs of releases after 0.6.0 are signed by the developer and checked by Apple
(notarized), and so are those of every nightly build whose `SOURCE` file says
`macos-signature developer-id notarized`. They start without an extra step; the first start of a
downloaded copy needs the network, because macOS asks Apple about it. To check the program yourself:

```text
codesign --verify --check-notarization -R='notarized' ifpdf
```

It prints nothing when the program is notarized.

The programs of 0.6.0 and earlier, and of a nightly build without that line, are not signed, and
Gatekeeper stops a downloaded copy. Remove the quarantine attribute after unpacking:

```text
xattr -d com.apple.quarantine ifpdf
```

Or allow it once: on macOS 14 and earlier, Control-click it in Finder and choose Open; on macOS 15
and later, run it once, then choose Open Anyway in System Settings → Privacy & Security.

On Windows, the program is not signed: SmartScreen warns before it runs, and Smart App Control, when
it is on, blocks it.

</details>

### From crates.io

Rust 1.100 or later and a C compiler:

```sh
cargo install --locked ifpdf
```

The build uses the dependency versions of the published `Cargo.lock`; with `--locked` cargo
stops instead of changing them. The program goes to `~/.cargo/bin`, which must be in your
`PATH`.

### From source

The same tools:

```sh
git clone https://github.com/fisyuk/if-pdf-engine.git
cd if-pdf-engine
cargo install --locked --path crates/ifpdf
```

## Documentation

| Page | What is in it |
|---|---|
| [Guide](docs/guide/README.md) | Start here: the map of the documentation |
| [What the engine does](docs/guide/features.md) | Features, item by item |
| [Command line](docs/guide/cli.md) | Switches, devices, exit codes; the [full help text](docs/guide/cli-help.txt) |
| [Compatibility](docs/guide/compatibility.md) | Which command-line switches work and where the output may differ |
| [Output and determinism](docs/guide/output.md) | Output files; the same input and options give the same bytes |
| [Diagnostic codes](docs/guide/codes.md) | Every warning and error code |
| [`info` schema](docs/guide/info-schema.json) | The JSON of `ifpdf info` |
| [Limits and protection](docs/guide/limits.md) | Memory and work limits against hostile input |
| [Embedding](docs/guide/embedding.md) | Using the engine as a Rust library |
| [Fonts and colour profiles](docs/guide/resources.md) | What is built into the program |

## Ghostscript compatibility

`ifpdf` accepts the Ghostscript command line for PDF work, within what the engine does. It is not
a Ghostscript clone: what the engine does not do, such as PostScript input or a device it does
not have, is refused with a clear message and exit code.

Ghostscript is a trademark of Artifex Software, Inc.; ifPDF Engine is not affiliated with Artifex.

## License

Apache License 2.0: see [`LICENSE`](LICENSE) and [`NOTICE`](NOTICE). Bundled third-party code
(C libraries under `crates/*/vendor/`, fonts, ICC profiles and other data) and the Rust crates
built into the program keep their own licenses: see
[THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).

The logo files in `docs/brand/` are not under the Apache License 2.0: they are © 2026 Fisyuk
Ilya, all rights reserved, and may be used unchanged to refer to ifPDF.
