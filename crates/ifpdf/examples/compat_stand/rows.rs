//! Rows of real gs callers: verbatim from the sources, file places are `{in}`, `{in2}`,
//! `{in3}`, `{ps}` (a file of one space), `{x3}` (the dummy `PDFX_def.ps`). Shared by the
//! `callers` test and the stand.

/// A caller row: table number, device, arguments with the file places `{in}`,
/// `{in2}`, `{in3}`, `{ps}`, `{x3}`.
pub struct Row {
    pub n: &'static str,
    pub device: &'static str,
    /// Codes of the 'Expectation' column: our code 1 is allowed only with them, empty: only outcome
    /// (a). Row 1 is `switch.unsupported` on a page with an annotation that the modes paint
    /// differently; row 14 is `pages.none` on an input shorter than 5 pages.
    ///
    pub codes: &'static [&'static str],
    pub args: &'static [&'static str],
}

// ImageMagick c9b80a95e9ade05a7f7211643ea12e5cbe08dd28: `config/delegates.xml.in`, line 108
// (`ps:cmyk`), 107 (`ps:alpha`), 113 (`ps:mono`); `%u` is 4 (smoothing), `-r%s` is `72x72`; the
// options are in `coders/pdf.c`, lines 600–643; `-sOutputFile=%s` is a temporary name with `%d`
// (here `magick-o%d`); `-f%s` is a file of one space, then the input.
const IM: [&str; 13] = [
    "-sstdout=%stderr",
    "-dQUIET",
    "-dSAFER",
    "-dBATCH",
    "-dNOPAUSE",
    "-dNOPROMPT",
    "-dMaxBitmap=500000000",
    "-dAlignToPixels=0",
    "-dGridFitTT=2",
    "-sDEVICE=pamcmyk32",
    "-dTextAlphaBits=4",
    "-dGraphicsAlphaBits=4",
    "-r72x72",
];
const IM_TAIL: [&str; 3] = ["-sOutputFile=magick-o%d", "-f{ps}", "-f{in}"];

macro_rules! im {
    ($device:literal, [$($opt:literal),*]) => {
        &[
            IM[0], IM[1], IM[2], IM[3], IM[4], IM[5], IM[6], IM[7], IM[8],
            concat!("-sDEVICE=", $device),
            IM[10], IM[11], IM[12], $($opt,)* IM_TAIL[0], IM_TAIL[1], IM_TAIL[2],
        ]
    };
}

pub const ROWS: &[Row] = &[
    Row {
        n: "1",
        device: "pamcmyk32",
        codes: &["switch.unsupported"],
        args: im!("pamcmyk32", ["-dPrinted=false"]),
    },
    Row {
        n: "2",
        device: "pamcmyk32",
        codes: &[],
        args: im!(
            "pamcmyk32",
            [
                "-dPrinted=false",
                "-dUseCropBox",
                "-dInterpolateControl=-1",
                "-dShowAnnots=false",
                "-dFirstPage=2",
                "-dLastPage=2"
            ]
        ),
    },
    Row {
        n: "3",
        device: "pamcmyk32",
        codes: &[],
        args: im!("pamcmyk32", ["-dPrinted=true"]),
    },
    Row {
        n: "4",
        device: "png16malpha",
        codes: &["device.not_ready"],
        args: im!("png16malpha", ["-dPrinted=false"]),
    },
    Row {
        n: "5",
        device: "pbmraw",
        codes: &["device.unsupported"],
        args: im!("pbmraw", ["-dPrinted=false"]),
    },
    // OCRmyPDF e3c7cb869365dc61882f104cf7a9951c2b8471c9: `src/ocrmypdf/_exec/ghostscript.py`,
    // `rasterize_pdf`, lines 288–311 (page 1, 300 ppi; `-dUseCropBox`, `-dFILTERVECTOR`,
    // `-dPDFSTOPONERROR` by flags).
    Row {
        n: "6",
        device: "png16m",
        codes: &["device.not_ready"],
        args: &[
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dInterpolateControl=-1",
            "-sDEVICE=png16m",
            "-dFirstPage=1",
            "-dLastPage=1",
            "-r300.000000x300.000000",
            "-dTextAlphaBits=4",
            "-dGraphicsAlphaBits=4",
            "-o",
            "out.png",
            "-sstdout=%stderr",
            "-dAutoRotatePages=/None",
            "-f",
            "{in}",
        ],
    },
    Row {
        n: "7 pnggray",
        device: "pnggray",
        codes: &["device.not_ready"],
        args: &[
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dInterpolateControl=-1",
            "-sDEVICE=pnggray",
            "-dFirstPage=1",
            "-dLastPage=1",
            "-r300.000000x300.000000",
            "-dTextAlphaBits=4",
            "-dGraphicsAlphaBits=4",
            "-o",
            "out.png",
            "-sstdout=%stderr",
            "-dAutoRotatePages=/None",
            "-f",
            "{in}",
        ],
    },
    // `pngmono` is without AlphaBits (lines 281–286 of the same file).
    Row {
        n: "7 pngmono",
        device: "pngmono",
        codes: &["device.unsupported"],
        args: &[
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dInterpolateControl=-1",
            "-sDEVICE=pngmono",
            "-dFirstPage=1",
            "-dLastPage=1",
            "-r300.000000x300.000000",
            "-o",
            "out.png",
            "-sstdout=%stderr",
            "-dAutoRotatePages=/None",
            "-f",
            "{in}",
        ],
    },
    Row {
        n: "8",
        device: "png16m",
        codes: &["device.not_ready", "switch.unsupported"],
        args: &[
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dInterpolateControl=-1",
            "-sDEVICE=png16m",
            "-dFirstPage=1",
            "-dLastPage=1",
            "-r300.000000x300.000000",
            "-dTextAlphaBits=4",
            "-dGraphicsAlphaBits=4",
            "-dUseCropBox",
            "-dFILTERVECTOR",
            "-o",
            "out.png",
            "-sstdout=%stderr",
            "-dAutoRotatePages=/None",
            "-f",
            "{in}",
        ],
    },
    // The same file, `generate_pdfa`, lines 510–534: `pdf_version` is `1.5` by default, compression
    // is the `else` branch (lines 451–454), `jpeg_quality` is 95 by default, `pdfa_part` is `2`,
    // `stop_on_error`, `jpeg_maxdpi`, `subset_fonts=False` are not set. The level 1.5 lowers the
    // 1.7 input; the code comes from the PDF/A-2 rules on its DeviceRGB (pdfa2:6.2.4.3-2) under
    // policy 1, the same at level 1.7.
    Row {
        n: "9",
        device: "pdfwrite",
        codes: &["pdfa.cannot_conform"],
        args: &[
            "-dBATCH",
            "-dNOPAUSE",
            "-dSAFER",
            "-dCompatibilityLevel=1.5",
            "-sDEVICE=pdfwrite",
            "-dAutoRotatePages=/None",
            "-sColorConversionStrategy=LeaveColorUnchanged",
            "-dAutoFilterColorImages=true",
            "-dAutoFilterGrayImages=true",
            "-dNONATIVEFONTMAP",
            "-dJPEGQ=95",
            "-dPDFA=2",
            "-dPDFACompatibilityPolicy=1",
            "-o",
            "out.pdf",
            "-sstdout=%stderr",
            "{in}",
        ],
    },
    // https://ghostscript.readthedocs.io/en/gs10.08.0/VectorDevices.html (PDF/X-3):
    // `PDFX_def.ps` is the dummy `x3def.ps`, `input.ps` is the input.
    // `-dPDFX=3` is accepted; the dummy `{x3}` (`%!PS` alone, no `pdfmark`) is not a
    // definition file the engine reads, so the run stops on it.
    Row {
        n: "10",
        device: "pdfwrite",
        codes: &["input.not_pdf"],
        args: &[
            "-dPDFX=3",
            "-dBATCH",
            "-dNOPAUSE",
            "-sColorConversionStrategy=CMYK",
            "-sDEVICE=pdfwrite",
            "-sOutputFile=out-x3.pdf",
            "{x3}",
            "{in}",
        ],
    },
    // The same place, `AlwaysOutline`.
    Row {
        n: "11",
        device: "pdfwrite",
        codes: &["postscript.setdistillerparams"],
        args: &[
            "-sDEVICE=pdfwrite",
            "-o",
            "out.pdf",
            "-c",
            "<< /AlwaysOutline [/Calibri (Comic Sans) cvn] >> setdistillerparams",
            "-f",
            "{in}",
        ],
    },
    // https://computing.stat.berkeley.edu/kb/pdf-manipulations/ (copy
    // https://web.archive.org/web/20260322191026/…): Merge, Subsetting (5–10), Compress, Convert to
    // Grayscale, Rotate Pages.
    Row {
        n: "12",
        device: "pdfwrite",
        codes: &[],
        args: &[
            "-dNOPAUSE",
            "-sDEVICE=pdfwrite",
            "-sOutputFile=output.pdf",
            "-dBATCH",
            "{in}",
            "{in2}",
            "{in3}",
        ],
    },
    Row {
        n: "13",
        device: "pdfwrite",
        // The set converts to RGB: what the conversion cannot do yet is its refusal.
        codes: &["transform.not_ready"],
        args: &[
            "-sDEVICE=pdfwrite",
            "-dCompatibilityLevel=1.4",
            "-dPDFSETTINGS=/ebook",
            "-dNOPAUSE",
            "-dQUIET",
            "-dBATCH",
            "-sOutputFile=output.pdf",
            "{in}",
        ],
    },
    Row {
        n: "14",
        device: "pdfwrite",
        codes: &["pages.none"],
        args: &[
            "-sDEVICE=pdfwrite",
            "-dNOPAUSE",
            "-dQUIET",
            "-dBATCH",
            "-dFirstPage=5",
            "-dLastPage=10",
            "-sOutputFile=output.pdf",
            "{in}",
        ],
    },
    Row {
        n: "15",
        device: "pdfwrite",
        //
        //
        codes: &[
            "transform.not_ready",
            "transform.context",
            "transform.group_space",
        ],
        args: &[
            "-sDEVICE=pdfwrite",
            "-dNOPAUSE",
            "-dBATCH",
            "-dQUIET",
            "-sColorConversionStrategy=Gray",
            "-dProcessColorModel=/DeviceGray",
            "-sOutputFile=output.pdf",
            "{in}",
        ],
    },
    Row {
        n: "16",
        device: "pdfwrite",
        codes: &["postscript.setpagedevice"],
        args: &[
            "-sDEVICE=pdfwrite",
            "-dNOPAUSE",
            "-dBATCH",
            "-dQUIET",
            "-sOutputFile=output.pdf",
            "-c",
            "<</Orientation 1>> setpagedevice",
            "-f",
            "{in}",
        ],
    },
    // https://ghostscript.readthedocs.io/en/gs10.08.0/Devices.html (Ink coverage).
    Row {
        n: "17",
        device: "inkcov",
        codes: &[],
        args: &[
            "-dSAFER",
            "-dNOPAUSE",
            "-dBATCH",
            "-o-",
            "-sDEVICE=inkcov",
            "{in}",
        ],
    },
    // Own row: there is no `tiffsep` command line in `Devices.html` (measurement §1, §2 E).
    Row {
        n: "18",
        device: "tiffsep",
        codes: &[],
        args: &["-sDEVICE=tiffsep", "-r300", "-o", "out%d.tif", "{in}"],
    },
];
