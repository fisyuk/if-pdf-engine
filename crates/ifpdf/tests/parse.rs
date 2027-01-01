//! K1 — gs command line parsing: classes, syntax, `-f`, `-c`, the environment, order,
//! pages, output, order of checks. Without files: documents are in memory.
//!

mod common;

use std::ffi::OsString;

use common::{annot_pdf, dir, page_pdf, stream};
use ifpdf::gs::devices::Family;
use ifpdf::gs::output::{self, Output};
use ifpdf::gs::parse::{self, Form, Input, Item, Switch, Value};
use ifpdf::gs::plan::{self, InputKeys, Plan};
use ifpdf::gs::switches::{self, Class, Cond, Kind, classify};
use ifpdf::gs::{cond, exec, pages, ps};
use ifpdf::{BIN, CliError, GsEnv, run};
use ifpdf_model::{Bytes, Document};

fn words(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

fn items(line: &str) -> Result<Vec<Item>, CliError> {
    parse::parse(&words(line), &mut |p| Err(format!("{p}: no @-files")))
}

fn plan_of(line: &str) -> Result<Plan, CliError> {
    plan::plan(&items(line)?, None)
}

fn code(line: &str) -> &'static str {
    plan_of(line).err().map_or("ok", |e| e.code)
}

fn switch(arg: &str) -> Switch {
    match items(arg).expect("key").as_slice() {
        [Item::Switch(s)] => s.clone(),
        other => panic!("{arg}: {other:?}"),
    }
}

fn class(arg: &str, kind: Kind) -> Class {
    classify(&switch(arg), kind, "").class
}

fn doc(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("PDF")
}

/// Each R5 row (and the non-`-d`/`-s` keys, R2) gives its own class.
#[test]
fn classes_by_row() {
    use Class::*;
    use Kind::*;
    let rows: &[(&str, Kind, Class)] = &[
        ("-sOutputFile=x%d.tif", Cmyk, Supported),
        ("-r300", Cmyk, Supported),
        ("-r300.000000x300.000000", Cmyk, Supported),
        ("-r1e2", Rgb, Supported),
        // Fractional and X ≠ Y — on CMYK, the colour proof of RGB and gray — a refusal.
        //
        ("-r72.5", Cmyk, Supported),
        ("-r72x144", Cmyk, Supported),
        ("-r72.5", Rgb, Supported),
        ("-r72x144", Gray, Supported),
        // The same refusal without the print proof.
        ("-r72.5", RgbDevice, Supported),
        ("-r72x144", GrayDevice, Supported),
        ("-r1000000x72", Cmyk, Supported),
        ("-r2000000", Cmyk, Refused),
        ("-r72x1000001", Cmyk, Refused),
        ("-dFirstPage=2", Cmyk, Supported),
        ("-dLastPage=2", Rgb, Supported),
        ("-sPageList=1,3", Cmyk, Supported),
        ("-dUseCropBox", Cmyk, Supported),
        ("-dUseArtBox", Rgb, Supported),
        ("-dShowAnnots=false", Cmyk, Supported),
        ("-dShowAnnots=true", Cmyk, NoAction),
        ("-dPrinted=true", Cmyk, NoAction),
        ("-dPrinted=false", Cmyk, Supported),
        // P3: `/UserUnit` is removed by an in-memory edit of the document.
        ("-dNoUserUnit", Cmyk, Supported),
        // The colour proof removes `/UserUnit` the same way.
        ("-dNoUserUnit", Rgb, Supported),
        ("-dNoUserUnit", Null, NoAction),
        // P3: gs 10.08.0 changes the output with none of them, nor with `-dUsePDFX3Profile` (P3-A).
        ("-sUseOutputIntent=x", Cmyk, NoAction),
        ("-sDefaultCMYKProfile=a.icc", Cmyk, Supported),
        // On RGB — the sources of Device spaces and the profile of the device.
        ("-sOutputICCProfile=a.icc", Cmyk, Supported),
        ("-sOutputICCProfile=a.icc", Rgb, Supported),
        ("-sDefaultRGBProfile=a.icc", Cmyk, Supported),
        ("-sDefaultRGBProfile=a.icc", Rgb, Supported),
        ("-sDefaultGrayProfile=a.icc", Rgb, Supported),
        ("-sDefaultCMYKProfile=a.icc", Rgb, Supported),
        // By file, as on CMYK (a class without a condition — no action).
        ("-dUsePDFX3Profile", Rgb, NoAction),
        ("-dUsePDFX3Profile", Gray, NoAction),
        ("-dMaxSpots=1", Rgb, NoAction),
        // Gray as RGB.
        ("-dMaxSpots=1", Gray, NoAction),
        ("-sDefaultGrayProfile=a.icc", Gray, Supported),
        ("-sDefaultRGBProfile=a.icc", Gray, Supported),
        ("-sDefaultCMYKProfile=a.icc", Gray, Supported),
        ("-sOutputICCProfile=a.icc", Gray, Supported),
        ("-dBlackPtComp=0", Gray, Supported),
        ("-dTextAlphaBits=4", Gray, Supported),
        // P3: the `bpc` field in `main` — the key is passed explicitly (R5).
        ("-dBlackPtComp=1", Cmyk, Supported),
        ("-dBlackPtComp=0", Cmyk, Supported),
        ("-dBlackPtComp=1", Rgb, NoAction),
        ("-dBlackPtComp=0", Rgb, Supported),
        ("-dTextAlphaBits=4", Cmyk, Ignored),
        ("-dTextAlphaBits=4", Rgb, Supported),
        ("-dGraphicsAlphaBits=2", Rgb, Supported),
        // `=1` on RGB changes the `pngalpha` output (default 4).
        ("-dTextAlphaBits=1", Rgb, Supported),
        ("-dGraphicsAlphaBits=1", Cmyk, NoAction),
        ("-dOverprint=/simulate", Cmyk, NoAction),
        ("-sOverprint=enable", Cmyk, NoAction),
        // The keys of items 2–4 on every raster family.
        ("-dOverprint=/disable", Cmyk, Supported),
        ("-sOverprint=disable", Cmyk, Supported),
        ("-dOverprint=/disable", Rgb, Supported),
        ("-dOverprint=/disable", Gray, Supported),
        // K8: `pdfwrite` as before.
        ("-dOverprint=/disable", Pdfwrite, NoAction),
        ("-dFILTERIMAGE", Pdfwrite, Refused),
        ("-dFILTERTEXT", Pdfwrite, Refused),
        ("-dFILTERVECTOR", Pdfwrite, Refused),
        ("-dNOTRANSPARENCY", Pdfwrite, Refused),
        ("-dFILTERIMAGE", Cmyk, Supported),
        ("-dFILTERIMAGE=true", Cmyk, Supported),
        ("-dFILTERIMAGE=false", Cmyk, NoAction),
        ("-dFILTERIMAGE", Rgb, Supported),
        ("-dFILTERIMAGE=false", Rgb, NoAction),
        ("-dFILTERIMAGE", Gray, Supported),
        ("-dFILTERIMAGE=1", Cmyk, Refused),
        ("-dFILTERIMAGE", Null, NoAction),
        ("-dFILTERTEXT", Cmyk, Supported),
        ("-dFILTERTEXT=true", Cmyk, Supported),
        ("-dFILTERTEXT=false", Cmyk, NoAction),
        ("-dFILTERTEXT", Rgb, Supported),
        ("-dFILTERTEXT=false", Rgb, NoAction),
        ("-dFILTERTEXT", Gray, Supported),
        ("-dFILTERTEXT=1", Cmyk, Refused),
        ("-dFILTERTEXT", Null, NoAction),
        ("-dFILTERVECTOR", Cmyk, Supported),
        ("-dFILTERVECTOR=true", Cmyk, Supported),
        ("-dFILTERVECTOR=false", Cmyk, NoAction),
        ("-dFILTERVECTOR", Rgb, Supported),
        ("-dFILTERVECTOR=false", Rgb, NoAction),
        ("-dFILTERVECTOR", Gray, Supported),
        ("-dFILTERVECTOR=1", Cmyk, Refused),
        ("-dFILTERVECTOR", Null, NoAction),
        ("-dNOTRANSPARENCY", Cmyk, Supported),
        ("-dNOTRANSPARENCY=true", Cmyk, Supported),
        ("-dNOTRANSPARENCY=false", Cmyk, Supported),
        ("-dNOTRANSPARENCY", Rgb, Supported),
        ("-dNOTRANSPARENCY=false", Rgb, Supported),
        ("-dNOTRANSPARENCY", Gray, Supported),
        ("-dNOTRANSPARENCY=1", Cmyk, Supported),
        ("-dNOTRANSPARENCY", Null, NoAction),
        ("-dNumRenderingThreads=4", Cmyk, Supported),
        ("-sCompression=lzw", Cmyk, Supported),
        ("-sCompression=none", Cmyk, Supported),
        ("-sCompression=g4", Cmyk, Refused),
        ("-dJPEGQ=90", Rgb, Supported),
        ("-sstdout=%stderr", Cmyk, Supported),
        ("-dNOPAUSE", Cmyk, NoAction),
        ("-dBATCH", Rgb, NoAction),
        ("-dSAFER", Cmyk, Supported),
        ("-dQUIET", Cmyk, NoAction),
        ("-dPDFSTOPONERROR", Cmyk, Supported),
        ("-dDeviceGrayToK=true", Cmyk, NoAction),
        ("-dTIFFDateTime=false", Cmyk, NoAction),
        ("-dMaxBitmap=500000000", Cmyk, Supported),
        //
        //
        ("-sPAPERSIZE=a4", Cmyk, Supported),
        ("-sPAPERSIZE=a4", Rgb, Supported),
        ("-sPAPERSIZE=foo", Cmyk, Ignored),
        ("-sPAPERSIZE=A4", Cmyk, Ignored),
        ("-sPAPERSIZE=foo", Gray, Ignored),
        ("-dDEVICEWIDTHPOINTS=100", Cmyk, Supported),
        ("-dDEVICEHEIGHTPOINTS=0", Cmyk, Refused),
        ("-dDEVICEWIDTHPOINTS=100", Rgb, Supported),
        ("-dDEVICEWIDTH=50", Cmyk, Supported),
        ("-dDEVICEHEIGHT=0", Cmyk, Refused),
        ("-dDEVICEWIDTH=50", Rgb, Supported),
        ("-g100x100", Cmyk, Supported),
        ("-g100x100", Gray, Supported),
        ("-g100x100", RgbDevice, Supported),
        ("-g100x100", GrayDevice, Supported),
        ("-dFIXEDMEDIA", Cmyk, Supported),
        ("-dFIXEDMEDIA=false", Cmyk, Supported),
        ("-dFIXEDMEDIA", Rgb, Supported),
        ("-dPDFFitPage=false", Cmyk, Supported),
        ("-dFitPage", Cmyk, Supported),
        ("-dFitPage", Gray, Supported),
        // On CMYK the device decides the `-dDownScaleFactor` value (`raster.rs`); `-sNupControl`
        // `""` and `1x1` have no effect. On RGB and gray the device decides the class of the
        // factor (`downscale_factor_by_device`).
        ("-sNupControl=2x1", Cmyk, Refused),
        ("-sNupControl=", Cmyk, NoAction),
        ("-sNupControl=1x1", Cmyk, NoAction),
        ("-sNupControl=1x1", Rgb, NoAction),
        ("-sNupControl=", Gray, NoAction),
        ("-sNupControl=2x1", Rgb, Refused),
        ("-sNupControl=1x1", Gray, NoAction),
        ("-dDownScaleFactor=2", Cmyk, Supported),
        ("-dDownScaleFactor=0", Cmyk, Supported),
        ("-dDownScaleFactor=true", Cmyk, Supported),
        ("-dDownScaleFactor=2", Null, NoAction),
        ("-dAutoRotatePages=/None", Cmyk, NoAction),
        // `-sX=/V` of a name key of `pdfwrite`: on a raster and `nullpage` gs does not apply it,
        // code 0 (Table G).
        ("-sAutoRotatePages=/None", Rgb, NoAction),
        ("-sAutoRotatePages=/None", Cmyk, NoAction),
        ("-sAutoRotatePages=/None", Null, NoAction),
        ("-sColorConversionStrategy=/CMYK", Rgb, NoAction),
        ("-dCompatibilityLevel=1.4", Rgb, NoAction),
        ("-dTIFFDateTime=true", Cmyk, Ignored),
        // The values that do not filter more than the file asks.
        ("-dNOINTERPOLATE", Cmyk, Supported),
        ("-dInterpolateControl=0", Cmyk, Supported),
        ("-dInterpolateControl=-1", Cmyk, Ignored),
        ("-dDOINTERPOLATE", Cmyk, Ignored),
        ("-dGridFitTT=2", Rgb, Ignored),
        ("-dAlignToPixels=0", Rgb, Ignored),
        ("-sPDFPassword=x", Cmyk, Ignored),
        ("-dPDFFitPage", Rgb, Supported),
        // The black step on every raster device.
        ("-dBlackText", Cmyk, Supported),
        ("-dBlackVector", Cmyk, Supported),
        ("-dBlackText=false", Cmyk, NoAction),
        ("-dBlackVector=false", Cmyk, NoAction),
        ("-dBlackText=1", Cmyk, Refused),
        ("-dBlackThresholdL=80", Cmyk, Supported),
        ("-dBlackThresholdC=2.5", Cmyk, Supported),
        ("-dBlackText", Rgb, Supported),
        ("-dBlackVector=false", Rgb, NoAction),
        ("-dBlackText", Gray, Supported),
        ("-dBlackThresholdL=80", Rgb, Supported),
        ("-dBlackThresholdC=30", Gray, Supported),
        ("-dBlackText", Null, NoAction),
        ("-dBlackThresholdL=80", Null, NoAction),
        ("-dBlackText", Pdfwrite, Supported),
        ("-dBlackThresholdL=80", Pdfwrite, Supported),
        // Colour keys of the render — CMYK only; a value outside the list is
        // `switch.value` at the run (`tests/render_keys.rs`), not a class.
        ("-sProofProfile=a.icc", Cmyk, Supported),
        ("-sProofProfile=a.icc", Rgb, Refused),
        ("-sProofProfile=a.icc", Gray, Refused),
        ("-sProofProfile=a.icc", Null, NoAction),
        ("-dRenderIntent=0", Cmyk, Supported),
        ("-dRenderIntent=3", Cmyk, Supported),
        ("-dRenderIntent=1", Rgb, Refused),
        ("-dRenderIntent=1", Gray, Refused),
        ("-dRenderIntent=1", Null, NoAction),
        ("-dVectorIntent=0", Cmyk, Supported),
        ("-dTextIntent=3", Cmyk, Supported),
        ("-dImageIntent=2", Cmyk, Supported),
        ("-dImageIntent=2", Rgb, Refused),
        ("-dVectorBlackPt=0", Cmyk, Supported),
        ("-dTextBlackPt=1", Cmyk, Supported),
        ("-dImageBlackPt=1", Gray, Refused),
        ("-dVectorKPreserve=0", Cmyk, Supported),
        ("-dTextKPreserve=1", Cmyk, Supported),
        ("-dImageKPreserve=2", Cmyk, Supported),
        ("-dImageKPreserve=2", Rgb, Refused),
        ("-sVectorICCProfile=a.icc", Cmyk, Supported),
        ("-sTextICCProfile=a.icc", Cmyk, Supported),
        ("-sImageICCProfile=a.icc", Cmyk, Supported),
        ("-sImageICCProfile=a.icc", Rgb, Refused),
        ("-sVectorICCProfile=a.icc", Null, NoAction),
        ("-sDeviceLinkProfile=a.icc", Cmyk, Supported),
        ("-sDeviceLinkProfile=a.icc", Rgb, Refused),
        ("-sDeviceLinkProfile=a.icc", Gray, Refused),
        ("-sDeviceLinkProfile=a.icc", Null, NoAction),
        ("-sDeviceNProfile=a.icc", Cmyk, Refused),
        ("-dShowAcroForm=false", Cmyk, Refused),
        ("-dDeviceGrayToK=false", Cmyk, Refused),
        ("-dKPreserve=1", Rgb, Refused),
        // Raster `-dKPreserve`: 1, 2 — on CMYK, 0 — the gs default everywhere.
        ("-dKPreserve=1", Cmyk, Supported),
        ("-dKPreserve=2", Cmyk, Supported),
        ("-dKPreserve=2", Gray, Refused),
        ("-dKPreserve=0", Cmyk, NoAction),
        ("-dKPreserve=0", Rgb, NoAction),
        ("-dKPreserve=3", Cmyk, Refused),
        ("-dPDFINFO", Null, Refused),
        ("-dTrapX=1", Cmyk, Refused),
        ("-difPDFDraft", Cmyk, Supported),
        ("-difPDFStrict", Cmyk, Supported),
        ("-difPDFProof", Rgb, Supported),
        // Keys not of the form `-d`/`-s` (R2; §2 E).
        ("-P-", Cmyk, NoAction),
        ("-Ifoo", Cmyk, NoAction),
        ("--permit-file-read=/tmp/", Cmyk, NoAction),
        ("--permit-devices=x", Cmyk, NoAction),
        ("-K100000", Cmyk, NoAction),
        ("-uFOO", Cmyk, NoAction),
        ("-Z:", Cmyk, NoAction),
        ("-T", Cmyk, NoAction),
        ("--debug", Cmyk, NoAction),
        ("-p", Cmyk, Refused),
        ("--saved-pages=begin", Cmyk, Refused),
        ("-Q", Cmyk, Ignored),
        ("-DFirstPage=2", Cmyk, Supported),
        ("-SPageList=2", Cmyk, Supported),
        // The key is not in the help — 'not applied'.
        ("-dFooBar", Cmyk, Ignored),
        // Any value turns it on; gray takes the RGB class.
        ("-dNOCACHE", Cmyk, Supported),
        ("-dNOCACHE", Rgb, Supported),
        ("-dNOCACHE=false", Cmyk, Supported),
        ("-dNOCACHE=0", Cmyk, Supported),
        ("-dNOCACHE", Null, NoAction),
        ("-dNOCACHE", Pdfwrite, NoAction),
    ];
    for &(arg, kind, expected) in rows {
        assert_eq!(class(arg, kind), expected, "{arg} on {kind:?}");
    }
    let conds: &[(&str, Cond)] = &[
        ("-dUsePDFX3Profile", Cond::OutputIntent),
        ("-dMaxSpots=3", Cond::MaxSpots),
        ("-sFONTPATH=/f", Cond::Fonts),
        ("-sCIDFSubstFont=X", Cond::Fonts),
        // On every raster family.
        ("-dNOCACHE", Cond::CidType0),
    ];
    for &(arg, c) in conds {
        assert_eq!(
            classify(&switch(arg), Kind::Cmyk, "").cond,
            Some(c),
            "{arg}"
        );
        assert_eq!(
            classify(&switch(arg), Kind::Null, "").cond,
            None,
            "{arg} on nullpage"
        );
        // On RGB and gray there is no `-dMaxSpots` condition; `-dUsePDFX3Profile` — by file, as on
        // CMYK.
        let rgb = (c != Cond::MaxSpots).then_some(c);
        assert_eq!(
            classify(&switch(arg), Kind::Rgb, "").cond,
            rgb,
            "{arg} on RGB"
        );
        assert_eq!(
            classify(&switch(arg), Kind::Gray, "").cond,
            rgb,
            "{arg} on gray"
        );
    }
}

/// Code and text of the class: a refusal — `switch.unsupported` with a hint; 'not applied' —
/// a warning once per key; with `-difPDFStrict` — an error.
#[test]
fn class_codes_and_texts() {
    let e = plan_of("-sDEVICE=nullpage -dPDFINFO").unwrap_err();
    assert_eq!(
        e.to_string(),
        "Error: switch.unsupported: -dPDFINFO: use ifpdf info"
    );
    let e = plan_of("-sDEVICE=nullpage -dCOLORSCREEN").unwrap_err();
    assert_eq!(
        e.to_string(),
        "Error: switch.unsupported: -dCOLORSCREEN: not classified yet"
    );
    let p = plan_of("-sDEVICE=nullpage -Q -Q -dFooBar").expect("plan");
    assert_eq!(
        p.warnings,
        [
            "Warning: switch.ignored: -Q",
            "Warning: switch.ignored: -dFooBar",
            "Warning: input.none: no input files"
        ]
    );
    let e = plan_of("-sDEVICE=nullpage -Q -difPDFStrict").unwrap_err();
    assert_eq!(e.code, "switch.ignored");
    assert_eq!(code("-sDEVICE=nullpage --foo"), "switch.unknown");
}

/// Own keys do not coincide with the gs keys (decision 2026-12-04: compatibility in one
/// direction): neither `d<PREFIX><name>` nor `s<PREFIX><name>` of `OWN_ROWS` is in `DOC_KEYS` —
/// full forms, as `classify` sees them. A guard against a `PREFIX` change.
#[test]
fn own_keys_not_gs_keys() {
    for row in switches::OWN_ROWS {
        for name in row.names {
            for form in ["d", "s"] {
                let full = format!("{form}{}{name}", ifpdf::PREFIX);
                assert!(!switches::DOC_KEYS.contains(&full.as_str()), "{full}");
            }
        }
    }
}

/// Every `DOC_KEYS` name has a class or gives `not classified yet`; there is no such name in
/// the table.
#[test]
fn doc_keys_have_class() {
    let mut unclassified = 0;
    for key in switches::DOC_KEYS {
        let arg = if key.starts_with('s') {
            format!("-{key}=x")
        } else {
            format!("-{key}")
        };
        let decision = classify(&switch(&arg), Kind::Cmyk, "");
        let name = &key[1..];
        // Rows of all devices: a name with rows of some devices only (`-dTextFormat` on
        // `txtwrite`) is not classified on the others.
        let in_rows = switches::ROWS
            .iter()
            .any(|r| r.names.contains(&name) && r.devices.is_empty());
        if decision.hint == "not classified yet" {
            unclassified += 1;
            assert_eq!(decision.class, Class::Refused, "{arg}");
            assert!(!in_rows, "{arg}");
        } else {
            assert!(in_rows, "{arg}: {decision:?}");
        }
    }
    assert!(unclassified > 0 && unclassified < switches::DOC_KEYS.len());
    // The 'Distiller Parameters' table of `VectorDevices.html` — the help keys and the keys of
    // `pdfwrite`: on a raster no action (Table F).
    for (key, arg) in [
        ("dEmbedAllFonts", "-dEmbedAllFonts=false"),
        ("dSubsetFonts", "-dSubsetFonts=false"),
        ("dColorImageResolution", "-dColorImageResolution=10"),
        ("dDownsampleColorImages", "-dDownsampleColorImages=true"),
        ("dAutoFilterColorImages", "-dAutoFilterColorImages=false"),
        ("dDetectDuplicateImages", "-dDetectDuplicateImages=false"),
        ("sCalCMYKProfile", "-sCalCMYKProfile=x.icc"),
    ] {
        assert!(switches::DOC_KEYS.contains(&key), "{key}");
        assert!(switches::PDFWRITE_KEYS.contains(&&key[1..]), "{key}");
        for kind in [Kind::Cmyk, Kind::Rgb] {
            assert_eq!(class(arg, kind), Class::NoAction, "{arg} on {kind:?}");
        }
    }
    // Traces of the help markup are not gs keys: outside the snapshot, 'not applied'.
    for arg in [
        "-dXYZ=35",
        "-sXYZ=35",
        "-dAutoFilterxxxImages=false",
        "-dDetectDuplicateImagesTakes",
        "-dNO",
    ] {
        assert_eq!(class(arg, Kind::Cmyk), Class::Ignored, "{arg}");
    }
}

/// A value equal to the gs default is the class of a missing key (S-4).
#[test]
fn default_value_is_absence() {
    let mut n = 0;
    for row in switches::ROWS {
        let Some((value, _source)) = row.default else {
            continue;
        };
        for name in row.names {
            let arg = format!("-d{name}={value}");
            for kind in [Kind::Cmyk, Kind::Rgb] {
                let d = classify(&switch(&arg), kind, "");
                assert_eq!(
                    (d.class, d.cond),
                    (Class::NoAction, None),
                    "{arg} on {kind:?}"
                );
                n += 1;
            }
        }
    }
    assert!(n >= 12, "{n}");
    // Smoothing 1, MaxSpots 10.
    assert_eq!(class("-dTextAlphaBits=1", Kind::Cmyk), Class::NoAction);
    assert_eq!(class("-dMaxSpots=10", Kind::Cmyk), Class::NoAction);
}

/// `-dPrinted=false`. A page with four places that the print and the screen draw each their own
/// way: a square and a text in a layer with `/ViewState /OFF`, a form in a spot ink whose own `/OC`
/// is a layer off in `/D` with `/ViewState /ON`, a `Square` with `/F 0`, a `Link` without `/AP`.
///
#[test]
fn printed_false() {
    let layer = |name: &str, state: &str| {
        format!("<< /Type /OCG /Name ({name}) /Usage << /View << /ViewState /{state} >> >> >>")
    };
    let page = page_pdf(
        "/OC /L1 BDC 0 0 0 1 k 2 2 10 10 re f BT /F1 8 Tf 2 24 Td (Hidden) Tj ET EMC \
         BT /F1 8 Tf 38 24 Td (Seen) Tj ET /Fm Do",
        "/Properties << /L1 5 0 R >> /XObject << /Fm 7 0 R >> \
         /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        "/Annots [<< /Type /Annot /Subtype /Square /F 0 /Rect [38 2 48 12] /AP << /N 9 0 R >> >> \
         << /Type /Annot /Subtype /Link /F 0 /Rect [56 2 66 12] /Border [0 0 4] >>]",
        "/OCProperties << /OCGs [5 0 R 6 0 R] /D << /OFF [6 0 R] \
         /AS [<< /Event /View /Category [/View] /OCGs [5 0 R 6 0 R] >>] >> >>",
        &[
            layer("One", "OFF"),
            layer("Two", "ON"),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 72 36] /OC 6 0 R /Resources << \
                 /ColorSpace << /X [/Separation /Orange /DeviceCMYK 8 0 R] >> >>",
                "/X cs 1 scn 20 2 10 10 re f",
            ),
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>".to_owned(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
                "0 0 0 1 k 0 0 10 10 re f",
            ),
        ],
    );
    let d = dir("s1373_printed");
    std::fs::write(d.join("a.pdf"), page).expect("input");
    let run = |args: &[&str], out: &str| {
        let mut line = vec!["-q", "-dBATCH", "-dNOPAUSE", "-r72", "-o", out];
        line.extend_from_slice(args);
        line.push("a.pdf");
        let done = common::call(&common::bin(), &line, &d);
        let error = String::from_utf8_lossy(&done.stderr).into_owned();
        assert_eq!(done.status.code(), Some(0), "{args:?}: {error}");
        std::fs::read(d.join(out)).expect("output")
    };
    // The middle of the first three places, a point of the border of the last; the rows go down.
    let places =
        [(7, 7), (25, 7), (43, 7), (56, 7)].map(|(x, y): (usize, usize)| (35 - y) * 72 + x);
    let screen = "-dPrinted=false";
    for (keys, drawn) in [
        (&[][..], [true, false, false, false]),
        (&[screen], [false, true, true, true]),
        (&[screen, "-dShowAnnots=false"], [false, true, false, false]),
        (&["-dShowAnnots=false", screen], [false, true, false, false]),
    ] {
        let rgb = run(&[&["-sDEVICE=png16m"], keys].concat(), "a.png");
        let png = gsref::read::png(&rgb, 1 << 20).expect("PNG");
        // The channels are ink, 0 the paper.
        let gsref::read::PngImage::Rgb { channels, .. } = png else {
            panic!("RGB expected");
        };
        let found = places.map(|at| channels.iter().any(|channel| channel[at] != 0));
        assert_eq!(found, drawn, "png16m {keys:?}");
        // A spot ink the census misses is refused here.
        let (cmyk, _) = common::tiff16(&run(&[&["-sDEVICE=tiff64nc"], keys].concat(), "a.tif"));
        let found = places.map(|at| cmyk[4 * at..4 * at + 4] != [0; 4]);
        assert_eq!(found, drawn, "tiff64nc {keys:?}");
    }
    for (keys, hidden) in [(&[][..], true), (&[screen], false)] {
        let text = run(&[&["-sDEVICE=txtwrite"], keys].concat(), "a.txt");
        let text = String::from_utf8_lossy(&text).into_owned();
        assert!(text.contains("Seen"), "{keys:?}: {text}");
        assert_eq!(text.contains("Hidden"), hidden, "{keys:?}: {text}");
    }

    // A black step edits what the print draws: refused where the screen draws another page.
    let layered = |entries: &str| {
        let ocg = "<< /Type /OCG /Name (L) >>".to_owned();
        let catalog = format!("/OCProperties << /OCGs [5 0 R] /D << /AS [{entries}] >> >>");
        page_pdf("0 0 0 1 k 2 2 10 10 re f", "", "", &catalog, &[ocg])
    };
    let square = |flags: u32| annot_pdf(Some(flags), "Square", true);
    let link = annot_pdf(Some(4), "Link", false);
    for (name, bytes, more, refused) in [
        ("an annotation", square(0), "", true),
        ("printed too", square(4), "", false),
        ("printed only", square(36), "", true),
        ("no annotations", square(0), " -dShowAnnots=false", false),
        // Drawn alike by both.
        ("a link without /AP", link, "", false),
        (
            "/AS",
            layered("<< /Event /Print /OCGs [5 0 R] >>"),
            "",
            true,
        ),
        ("/AS of null items", layered("null null"), "", false),
    ] {
        std::fs::write(d.join("b.pdf"), bytes).expect("input");
        let line = "-q -sDEVICE=tiff32nc -r72 -o b.tif -dBlackText -dPrinted=false";
        let line = format!("{line}{more} b.pdf");
        let line: Vec<&str> = line.split(' ').collect();
        let done = common::call(&common::bin(), &line, &d);
        let error = String::from_utf8_lossy(&done.stderr).into_owned();
        assert_eq!(
            done.status.code(),
            Some(i32::from(refused)),
            "{name}: {error}"
        );
        assert_eq!(
            error.contains("switch.unsupported"),
            refused,
            "{name}: {error}"
        );
    }
}

/// Font keys: fonts are embedded (Type 3, no fonts) — no action; a non-embedded one —
/// a refusal with the font name.
#[test]
fn font_switches() {
    let text = "BT /F1 12 Tf 10 10 Td (a) Tj ET";
    let type3 = page_pdf(
        text,
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &[
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << >> >>".to_owned(),
            stream("", "1000 0 0 0 750 750 d1 0 0 750 750 re f"),
        ],
    );
    assert_eq!(
        cond::fonts(
            &cond::facts(&doc(type3), &InputKeys::default(), Family::Cmyk).expect("info"),
            &[1]
        ),
        None
    );
    let none = page_pdf("0 0 0 1 k 10 10 20 20 re f", "", "", "", &[]);
    assert_eq!(
        cond::fonts(
            &cond::facts(&doc(none), &InputKeys::default(), Family::Cmyk).expect("info"),
            &[1]
        ),
        None
    );
    let helvetica = page_pdf(
        text,
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned()],
    );
    let reason = cond::fonts(
        &cond::facts(&doc(helvetica), &InputKeys::default(), Family::Cmyk).expect("info"),
        &[1],
    )
    .expect("refusal");
    assert!(reason.contains("Helvetica"), "{reason}");
}

/// Syntax: `#` instead of `=`; a bare word at `-d`; `-sX=/V` of a name key (for `PDFSETTINGS` and
/// `Overprint` — a parse error, for the keys of `pdfwrite` — the string `/V`, class by device); an
/// `@file` with quotes at the start and inside a token (§2 G, H; part P1, Table G).
#[test]
fn syntax() {
    let (a, b) = (switch("-sDEVICE#nullpage"), switch("-sDEVICE=nullpage"));
    assert_eq!((a.name, a.value), (b.name, b.value));
    let e = items("-dFoo=bar").unwrap_err();
    assert_eq!(
        e.to_string(),
        "Error: switch.value: invalid value for option -dFoo=bar, use -sNAME= to define string constants"
    );
    // gs — 255 on `png16m`, `nullpage`, `pdfwrite` (Table G); `-r` below 1 — 255 on
    // `pdfwrite` too.
    for arg in [
        "-sPDFSETTINGS=/prepress",
        "-sOverprint=/simulate",
        "-r0",
        "-r0.5",
        "-r-1",
        "-r72x0.9",
    ] {
        assert_eq!(items(arg).unwrap_err().code, "switch.value", "{arg}");
    }
    // gs — 0 on `png16m` and `nullpage`, 255 on `pdfwrite` (Table G, §2 H): the string `/V`.
    for (arg, v) in [
        ("-sColorConversionStrategy=/CMYK", "/CMYK"),
        ("-sAutoRotatePages=/None", "/None"),
    ] {
        assert_eq!(switch(arg).value, Value::Str(v.into()), "{arg}");
    }
    assert_eq!(
        switch("-sColorConversionStrategy=CMYK").value,
        switch("-dColorConversionStrategy=/CMYK").value
    );
    assert_eq!(switch("-dX=1.5").value, Value::Real(1.5));
    assert_eq!(switch("-dX=null").value, Value::Null);
    assert_eq!(switch("-dX").value, Value::Bool(true));
    let file = "-sDEVICE=nullpage\n\"-sOutputFile=c d%d.png\" -sOutputFile=\"e f%d.png\"\n";
    let got = parse::parse(&words("@args.txt in.pdf"), &mut |p| {
        assert_eq!(p, "args.txt");
        Ok(file.to_owned())
    })
    .expect("parse");
    let outs: Vec<_> = got
        .iter()
        .filter_map(|i| match i {
            Item::Switch(s) if s.name == "OutputFile" => s.value.text().map(str::to_owned),
            _ => None,
        })
        .collect();
    assert_eq!(outs, ["c d%d.png", "e f%d.png"]);
    assert_eq!(got.last(), Some(&Item::Input(Input::File("in.pdf".into()))));
    let e = parse::parse(&words("@a"), &mut |_| Ok("\"-sX=y".into())).unwrap_err();
    assert_eq!(e.code, "args.quote");
    let e = parse::parse(&words("@a"), &mut |_| Err("нет".into())).unwrap_err();
    assert_eq!(e.code, "args.file");
}

/// `-f`: attached — an input, even with `-`; a bare `-f` is only the end of `-c` (§2 C).
#[test]
fn dash_f() {
    let file = |s: &str| Item::Input(Input::File(s.into()));
    assert_eq!(items("-fone.pdf").unwrap(), [file("one.pdf")]);
    assert_eq!(items("-f-x.pdf").unwrap(), [file("-x.pdf")]);
    let got = items("-f -dFirstPage=3 three.pdf").unwrap();
    assert!(matches!(&got[0], Item::Switch(s) if s.name == "FirstPage"));
    assert_eq!(got[1], file("three.pdf"));
    let got = items("-f -x.pdf").unwrap();
    assert!(matches!(&got[..], [Item::Switch(s)] if s.form == Form::Unknown && s.raw == "-x.pdf"));
}

/// `-c`: before `-` with a non-digit or `@`; the white list and the refusal codes (R6; §2 C).
#[test]
fn dash_c() {
    let ps_of = |line: &str| -> Vec<String> {
        items(line)
            .unwrap()
            .into_iter()
            .find_map(|i| match i {
                Item::PostScript(t) => Some(t),
                _ => None,
            })
            .expect("-c")
    };
    assert_eq!(
        ps_of("-c 0 -90 add pop -f one.pdf"),
        ["0", "-90", "add", "pop"]
    );
    assert_eq!(ps_of("-c 1 pop /x/one.pdf"), ["1", "pop", "/x/one.pdf"]);
    let got = items("-c 1 pop -dFirstPage=1 one.pdf").unwrap();
    assert_eq!(got.len(), 3);
    let mut read = false;
    let got = parse::parse(&words("-c 1 pop @y"), &mut |_| {
        read = true;
        Ok(String::new())
    })
    .unwrap();
    assert!(read);
    assert_eq!(got, [Item::PostScript(words("1 pop"))]);
    let c = |s: &str| ps::classify(&words(s)).err().map_or("ok", |e| e.code);
    assert_eq!(c("quit"), "ok");
    assert_eq!(c("30000000 setvmthreshold"), "ok");
    assert_eq!(c("save pop"), "ok");
    assert_eq!(c("save pop quit"), "ok");
    assert_eq!(
        c("<< /PageSize [100 100] >> setpagedevice"),
        "postscript.setpagedevice"
    );
    assert_eq!(
        c("<< /NeverEmbed [ ] >> setdistillerparams"),
        "postscript.setdistillerparams"
    );
    assert_eq!(c("[ /Title (x) /DOCINFO pdfmark"), "postscript.pdfmark");
    assert_eq!(c("0 -90 add pop"), "postscript.unsupported");
    assert_eq!(c("quit 1"), "postscript.unsupported");
    assert_eq!(c("(abc"), "postscript.syntax");
    // ASCII85: a string is one token, the code is by operator; an unclosed one — syntax, without a
    // panic on a multibyte character.
    assert_eq!(c("<~abc~>"), "postscript.unsupported");
    assert_eq!(c("<~abc~> pop quit"), "postscript.unsupported");
    assert_eq!(c("<~é"), "postscript.syntax");
    assert_eq!(c("<~é~> pop"), "postscript.unsupported");
    assert_eq!(c("<~abc~> setpagedevice"), "postscript.setpagedevice");
    assert_eq!(code("-sDEVICE=nullpage one.pdf -c quit"), "ok");
}

/// An in-process [`run`] call: the arguments are the words of the line, the gs environment is
/// `env`.
fn call(args: &str, env: GsEnv) -> (i32, String, String) {
    let args: Vec<OsString> = words(args).into_iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(&args, &env, &mut std::io::empty(), &mut out, &mut err);
    let s = |v: Vec<u8>| String::from_utf8(v).expect("UTF-8");
    (code, s(out), s(err))
}

/// `GS_OPTIONS` and `GS_DEVICE` are read at any input; a double quote — an error.
///
#[test]
fn environment() {
    let device = GsEnv {
        options: None,
        device: Some("nullpage".into()),
    };
    let options = GsEnv {
        options: Some("-q -sDEVICE=nullpage".into()),
        device: None,
    };
    for env in [device, options] {
        let (code, out, err) = call("-q", env);
        assert_eq!(code, 0, "{err}");
        assert_eq!(out, "");
        assert_eq!(err, "Warning: input.none: no input files\n");
    }
    let quote = GsEnv {
        options: Some("-sDEVICE=\"nullpage\"".into()),
        device: None,
    };
    let (code, _, err) = call("-q", quote.clone());
    assert_eq!((code, err.split(':').nth(1)), (1, Some(" env.quote")));
    // Parsing before the environment (R10).
    let (_, _, err) = call("-q --foo", quote);
    assert!(err.starts_with("Error: switch.unknown: "), "{err}");
}

/// Key order (R2): an input key applies to the inputs after it; a device key after an input is not
/// applied; `-dSAFER` after an input — code 0; a key after `-`; of two `-sDEVICE` the last.
///
#[test]
fn order() {
    let p = plan_of("-sDEVICE=nullpage a.pdf -dFirstPage=2 b.pdf").expect("plan");
    assert_eq!(p.inputs[0].keys.first, None);
    assert_eq!(p.inputs[1].keys.first, Some(2));
    let p = plan_of("-sDEVICE=nullpage a.pdf -dPrinted=false b.pdf").expect("plan");
    assert!(!p.inputs[0].keys.screen && p.inputs[1].keys.screen);
    assert_eq!(code("-sDEVICE=nullpage a.pdf -sDEVICE=nullpage"), "ok");
    assert_eq!(code("-sDEVICE=nullpage a.pdf -dNODISPLAY"), "ok");
    assert_eq!(code("-sDEVICE=nullpage a.pdf -dSAFER -dBATCH"), "ok");
    assert_eq!(
        items("- -dFirstPage=2").unwrap_err().code,
        "switch.after_stdin"
    );
    assert_eq!(code("-sDEVICE=png16m -sDEVICE=nullpage a.pdf"), "ok");
    // png16m is chosen: without `-o` — `output.none` (it runs without the proof).
    assert_eq!(
        code("-sDEVICE=nullpage -sDEVICE=png16m a.pdf"),
        "output.none"
    );
    // `-dNODISPLAY` is stronger than `-sDEVICE` (measurement P1, Table E).
    assert_eq!(code("-dNODISPLAY -sDEVICE=png16m a.pdf"), "ok");
    assert_eq!(code("-sDEVICE=png16m -dNODISPLAY a.pdf"), "ok");
    let e = plan_of("a.pdf -sDEVICE=nullpage").unwrap_err();
    assert!(e.text.contains("after the first input"), "{e}");
}

/// Pages: `PageList` is stronger than `FirstPage`/`LastPage` in any order; `LastPage` past the
/// end — clipping.
///
///
///
///
///
#[test]
fn page_selection() {
    for line in ["-sPageList=1 -dFirstPage=3", "-dFirstPage=3 -sPageList=1"] {
        let p = plan_of(&format!("-sDEVICE=nullpage {line} a.pdf")).expect("plan");
        let k = &p.inputs[0].keys;
        assert_eq!(
            pages::select(k.first, k.last, k.list.as_deref(), 3)
                .unwrap()
                .pages,
            [1]
        );
    }
    let walked = |l: &str, count: u32| {
        pages::page_list(l, count)
            .map(|s| (s.pages, s.past, s.first_past))
            .map_err(|e| e.code)
    };
    // (list, page count, pages, number past, first past).
    type Row = (&'static str, u32, &'static [u32], u64, Option<u64>);
    let rows: &[Row] = &[
        // s1126_pages
        ("5", 3, &[], 1, Some(5)),
        ("2,5", 3, &[2], 1, Some(5)),
        ("1-9", 3, &[1, 2, 3], 6, Some(4)),
        ("4-6", 3, &[], 3, Some(4)),
        ("4-", 3, &[3], 1, Some(4)),
        ("even:2-6", 3, &[2], 2, Some(4)),
        ("odd:4-9", 3, &[], 3, Some(4)),
        // s1126_open
        ("6-", 4, &[4], 2, Some(6)),
        ("even:6-", 3, &[2], 2, Some(6)),
        ("odd:6-", 3, &[], 2, Some(6)),
        ("odd:6-", 4, &[4], 1, Some(6)),
        ("even:3-", 3, &[3], 0, None),
        // s1126_parity
        ("odd:4-9", 4, &[4], 2, Some(6)),
        ("even:1-4", 4, &[1, 3], 0, None),
        ("odd:2-3", 4, &[2], 0, None),
        // s1126_short
        ("even", 1, &[], 2, Some(2)),
        ("even:3-", 1, &[1], 1, Some(3)),
        // s1126_back, s1126_down
        ("2,3-", 2, &[2, 2], 1, Some(3)),
        ("3,even:4-", 3, &[3, 2], 1, Some(4)),
        ("1,5-", 1, &[1, 1], 4, Some(5)),
        // s1126_order
        ("even:2-6,7", 4, &[2, 4], 2, Some(6)),
        // s1126_plus
        ("1,+3", 3, &[1, 3], 0, None),
        // Part P1, Table E.
        ("2-", 3, &[2, 3], 0, None),
        ("even", 3, &[2], 0, None),
        ("odd", 3, &[1, 3], 0, None),
        ("odd:1-3", 3, &[1, 3], 0, None),
        ("2,3", 3, &[2, 3], 0, None),
        // By the rule, not measured: gs would print two billion blocks.
        ("1-2147483647", 3, &[1, 2, 3], 2_147_483_644, Some(4)),
        ("2147483647-", 3, &[3], 2_147_483_644, Some(2_147_483_647)),
    ];
    for &(list, count, pages, past, first) in rows {
        assert_eq!(
            walked(list, count),
            Ok((pages.to_vec(), past, first)),
            "{list} on {count}"
        );
    }
    for list in [
        // s1126_pages, s1126_more, s1126_order, s1126_open
        "5,2",
        "1,4,3",
        "3-1",
        "5-4",
        "even:6-4",
        "4-,2",
        "even:1-4,4",
        "odd:2-3,3",
        "odd:1-4,4",
        // D4: above 2147483647 (s1126_pages, s1126_more).
        "2147483648",
        "4294967298",
        "1-4294967298",
        // Part P1, Table E.
        "1,1",
        "3,1",
        "-1",
        "0",
        "x",
    ] {
        assert_eq!(walked(list, 3), Err("pages.list"), "{list}");
    }
    assert_eq!(walked("4-,5", 4), Err("pages.list"));
    // `nullpage` walks every item as a valid one is walked, with no order between items; a whole
    // `0` or a word is the number 0, past the count. The other refusals stay.
    //
    let nullpage = |l: &str| {
        pages::page_list_nullpage(l, 6)
            .map(|s| (s.pages, s.past, s.first_past))
            .map_err(|e| e.code)
    };
    let rows: &[Row] = &[
        ("6,2", 6, &[6, 2], 0, None),
        ("3-1", 6, &[3, 2, 1], 0, None),
        ("4-,5", 6, &[4, 5, 6, 5], 0, None),
        ("even:6-2", 6, &[6, 4, 2], 0, None),
        ("2,0", 6, &[2], 1, Some(0)),
        ("x,2", 6, &[2], 1, Some(0)),
    ];
    for &(list, _, pages, past, first) in rows {
        assert_eq!(
            nullpage(list),
            Ok((pages.to_vec(), past, first)),
            "nullpage {list}"
        );
    }
    for list in ["-3", "2,,3", "2147483648", "0-3", "3-x", "2a"] {
        assert_eq!(nullpage(list), Err("pages.list"), "nullpage {list}");
    }
    assert_eq!(
        pages::select(Some(2), Some(9), None, 3).unwrap().pages,
        [2, 3]
    );
    // A number below 1 (part P1, Table G): `FirstPage` — from the first page, with a
    // warning; `LastPage` — no pages; `LastPage` and `PageList` apply.
    let p = plan_of("-sDEVICE=nullpage -dFirstPage=0 -dLastPage=2 a.pdf").expect("plan");
    assert!(
        p.warnings
            .iter()
            .any(|w| w.starts_with("Warning: pages.first: -dFirstPage=0")),
        "{:?}",
        p.warnings
    );
    let k = &p.inputs[0].keys;
    assert_eq!(
        pages::select(k.first, k.last, k.list.as_deref(), 3)
            .unwrap()
            .pages,
        [1, 2]
    );
    assert_eq!(
        pages::select(Some(-1), None, None, 3).unwrap().pages,
        [1, 2, 3]
    );
    assert_eq!(
        pages::select(Some(0), None, Some("2"), 3).unwrap().pages,
        [2]
    );
    let p = plan_of("-sDEVICE=nullpage -dLastPage=0 a.pdf").expect("plan");
    assert!(p.warnings.iter().all(|w| !w.contains("pages.first")));
    let k = &p.inputs[0].keys;
    assert!(
        pages::select(k.first, k.last, k.list.as_deref(), 3)
            .unwrap()
            .pages
            .is_empty()
    );
    assert!(
        pages::select(Some(3), Some(1), None, 3)
            .unwrap()
            .pages
            .is_empty()
    );
    assert!(
        pages::select(Some(5), None, None, 3)
            .unwrap()
            .pages
            .is_empty()
    );
}

/// Output: templates (§1), `-o` = three keys, `-oFILE`, `-o-`.
#[test]
fn output_template() {
    let name = |raw: &str| match output::parse(raw).expect("template") {
        Output::File(t) => t.name(1),
        Output::Stdout => "stdout".into(),
    };
    assert_eq!(name("out%d.tif"), "out1.tif");
    assert_eq!(name("o%03d.tif"), "o001.tif");
    assert_eq!(name("o%3d.tif"), "o  1.tif");
    assert_eq!(name("o%ld.tif"), "o1.tif");
    assert_eq!(name("o%%%d.tif"), "o%1.tif");
    assert_eq!(name("o%x.tif"), "o1.tif");
    assert_eq!(name("t.tif"), "t.tif");
    assert_eq!(name("-"), "stdout");
    assert_eq!(name("%stdout"), "stdout");
    let code = |raw: &str| output::parse(raw).err().map(|e| e.code);
    assert_eq!(code("o%d_%d.tif"), Some("output.template"));
    assert_eq!(code("o%s.tif"), Some("output.template"));
    assert_eq!(code("|cat"), Some("output.pipe"));
    assert_eq!(code("%pipe%lpr"), Some("output.pipe"));
    let out = |line: &str| match items(line).unwrap().as_slice() {
        [Item::Switch(s)] => (s.name.clone(), s.value.clone()),
        other => panic!("{other:?}"),
    };
    let o = out("-o x.tif");
    assert_eq!(o, out("-ox.tif"));
    assert_eq!(o, out("-sOutputFile=x.tif"));
    assert_eq!(out("-o-").1, Value::Str("-".into()));
    assert_eq!(items("-o").unwrap_err().code, "switch.value");
    // `-o` is also `-dBATCH -dNOPAUSE`: both have no action, the plan is the same.
    let a = plan_of("-sDEVICE=nullpage -o x a.pdf").expect("plan");
    let b = plan_of("-sDEVICE=nullpage -sOutputFile=x -dBATCH -dNOPAUSE a.pdf").expect("plan");
    assert_eq!((a.inputs, a.warnings), (b.inputs, b.warnings));
}

/// Order of checks (R10): a 'not ready' device before a 'refusal' key; of two refusals —
/// the first in the line; keys before `-c` if they stand before.
#[test]
fn check_order() {
    // RGB devices run without the proof, `/disable` there has no action.
    assert_eq!(
        code("-sDEVICE=png16m -dOverprint=/disable a.pdf"),
        "output.none"
    );
    assert_eq!(
        code("-dOverprint=/disable -sDEVICE=tiff24nc a.pdf"),
        "output.none"
    );
    assert_eq!(code("-sDEVICE=tiff48nc a.pdf"), "device.unsupported");
    // The `-c` token syntax is the parse stage, before the device (R10); the `-c` class
    // is by line order, after the device.
    assert_eq!(code("-sDEVICE=nosuch -c (abc"), "postscript.syntax");
    assert_eq!(code("-sDEVICE=png16m -c <~é"), "postscript.syntax");
    assert_eq!(code("-sDEVICE=nosuch -c pdfmark"), "device.unsupported");
    assert_eq!(code("a.pdf"), "device.none");
    // Output template and stdout errors of `tiffsep` are at the place of `-o` (R10).
    //
    assert_eq!(
        code("-sDEVICE=tiffsep -o o%s.tif -dUseFastColor a.pdf"),
        "output.template"
    );
    assert_eq!(
        code("-sDEVICE=tiffsep -dUseFastColor -o o%s.tif a.pdf"),
        "switch.unsupported"
    );
    assert_eq!(
        code("-sDEVICE=tiffsep -o - -dUseFastColor a.pdf"),
        "output.stdout"
    );
    let e = plan_of("-sDEVICE=nullpage -dPDFINFO -dCOLORSCREEN").unwrap_err();
    assert!(e.text.starts_with("-dPDFINFO"), "{e}");
    let e = plan_of("-sDEVICE=nullpage -dCOLORSCREEN -dPDFINFO").unwrap_err();
    assert!(e.text.starts_with("-dCOLORSCREEN"), "{e}");
    assert_eq!(
        code("-sDEVICE=nullpage -dPDFINFO -c pdfmark"),
        "switch.unsupported"
    );
    assert_eq!(
        code("-sDEVICE=nullpage -c pdfmark -dPDFINFO"),
        "switch.unsupported"
    );
}

/// The `-c` items between two inputs are one program of marks, tied to the input that follows; what
/// `-c` took before keeps its place. Catches the crop line of the most copied guide (one mark over
/// two `-c`) refused, a program at the wrong input, `/PageOffset` lost, a mark for every page
/// (`/EndPage`) taken for one mark.
#[test]
fn marks_in_dash_c() {
    let marks = |args: &[&str]| {
        let mut line = vec!["-sDEVICE=png16m", "-o", "o%d.png"];
        line.extend(args);
        let line: Vec<String> = line.into_iter().map(str::to_owned).collect();
        let items = parse::parse(&line, &mut |p| Err(format!("{p}: no @-files"))).expect("parses");
        plan::plan(&items, None)
    };
    let (crop, pages) = ("[/CropBox [24 72 559 794]", " /PAGES pdfmark");
    let title = "[ /Title (T) /DOCINFO pdfmark";
    let offset = "<</PageOffset [10 0]>> setpagedevice";
    // The line; the programs as (inputs before, arguments).
    type Programs<'a> = &'a [(usize, &'a [&'a str])];
    let taken: &[(&[&str], Programs<'_>)] = &[
        (
            &["-c", crop, "-c", pages, "-f", "a.pdf"],
            &[(0, &[crop, pages])],
        ),
        (&["a.pdf", "-c", title], &[(1, &[title])]),
        (
            &[
                "-c", title, "-f", "a.pdf", "-c", crop, pages, "-f", "b.pdf", "-c", title,
            ],
            &[(0, &[title]), (1, &[crop, pages]), (2, &[title])],
        ),
        (
            &[
                "-c", crop, "-c", "save pop", "-c", offset, "-c", pages, "-f", "a.pdf",
            ],
            &[(0, &[crop, pages])],
        ),
        (
            &["a.pdf", "-c", "/pdfmark { cleartomark } def", title],
            &[(1, &["/pdfmark { cleartomark } def", title])],
        ),
        // A comment ends with its argument.
        (
            &["a.pdf", "-c", "[ /Title (T) % a title", "/DOCINFO pdfmark"],
            &[(1, &["[ /Title (T) % a title", "/DOCINFO pdfmark"])],
        ),
        (&["-c", offset, "-f", "a.pdf", "-c", "quit"], &[]),
    ];
    for (line, want) in taken {
        let plan = marks(line).unwrap_or_else(|e| panic!("{line:?}: {e}"));
        let got: Vec<(usize, Vec<&str>)> = plan
            .programs
            .iter()
            .map(|p| (p.at, p.args.iter().map(String::as_str).collect()))
            .collect();
        let want: Vec<(usize, Vec<&str>)> =
            want.iter().map(|(at, args)| (*at, args.to_vec())).collect();
        assert_eq!(got, want, "{line:?}");
        let moved = line.contains(&offset).then_some([10.0, 0.0]);
        assert_eq!(plan.translate, moved, "{line:?}");
    }
    let refused: &[(&[&str], &str)] = &[
        (
            &[
                "-c",
                "<< /EndPage { [ /CropBox [0 0 9 9] /PAGE pdfmark } >> setpagedevice",
                "-f",
                "a.pdf",
            ],
            "postscript.pdfmark",
        ),
        // A mark in a procedure nobody runs would be lost.
        (
            &[
                "-c",
                "/p { [ /Title (T) /DOCINFO pdfmark } def",
                "-f",
                "a.pdf",
            ],
            "postscript.pdfmark",
        ),
        (
            &["-c", "/pdfmark { x } def", "-f", "a.pdf"],
            "postscript.unsupported",
        ),
        (
            &["a.pdf", "-c", "[ /Title (New", "T) /DOCINFO pdfmark"],
            "postscript.syntax",
        ),
        (
            &["-c", "<< /A 1 >> setdistillerparams", title, "-f", "a.pdf"],
            "postscript.setdistillerparams",
        ),
        (
            &["-c", title, "-dPDFINFO", "-f", "a.pdf"],
            "switch.unsupported",
        ),
        // The mark stands behind the input: no program before it.
        (
            &["-c", "1 pop", "-f", "a.pdf", "-c", title],
            "postscript.unsupported",
        ),
    ];
    for (line, want) in refused {
        let got = marks(line).err().map_or("ok", |e| e.code);
        assert_eq!(got, *want, "{line:?}");
    }
}

/// `-dDownScaleFactor` by device. `jpegcmyk`: 2…8 is refused by the device row; 1 and other values
/// take the common CMYK row (`raster.rs` checks the value); on the other CMYK devices 2 is
/// supported. RGB and gray: any value is supported on the devices that average blocks, and has no
/// action on `tiff24nc` and `tiffgray`.
#[test]
fn downscale_factor_by_device() {
    let on = |arg: &str, device: &str| classify(&switch(arg), Kind::Cmyk, device).class;
    for (arg, device, expected) in [
        ("-dDownScaleFactor=2", "jpegcmyk", Class::Refused),
        ("-dDownScaleFactor=8", "jpegcmyk", Class::Refused),
        ("-dDownScaleFactor=1", "jpegcmyk", Class::Supported),
        ("-dDownScaleFactor=9", "jpegcmyk", Class::Supported),
        ("-dDownScaleFactor=2", "tiffsep", Class::Supported),
        ("-dDownScaleFactor=2", "tiffscaled32", Class::Supported),
    ] {
        assert_eq!(on(arg, device), expected, "{arg} {device}");
    }
    use Kind::{Gray, GrayDevice, Rgb, RgbDevice};
    for (device, kinds, expected) in [
        ("png16m", [Rgb, RgbDevice], Class::Supported),
        ("pngalpha", [Rgb, RgbDevice], Class::Supported),
        ("png16malpha", [Rgb, RgbDevice], Class::Supported),
        ("jpeg", [Rgb, RgbDevice], Class::Supported),
        ("pnggray", [Gray, GrayDevice], Class::Supported),
        ("jpeggray", [Gray, GrayDevice], Class::Supported),
        ("tiff24nc", [Rgb, RgbDevice], Class::NoAction),
        ("tiffgray", [Gray, GrayDevice], Class::NoAction),
    ] {
        for kind in kinds {
            for arg in ["-dDownScaleFactor=2", "-dDownScaleFactor=true"] {
                let got = classify(&switch(arg), kind, device).class;
                assert_eq!(got, expected, "{arg} {device} {kind:?}");
            }
        }
    }
}

/// `-difPDFDraft` acts on the raster devices only: where nothing reads it, the class is
/// `Ignored`. Catches the general row taken for every device.
#[test]
fn draft_by_device() {
    for (kind, device, expected) in [
        (Kind::Pdfwrite, "pdfwrite", Class::Ignored),
        (Kind::Null, "nullpage", Class::Ignored),
        (Kind::Text, "txtwrite", Class::Ignored),
        (Kind::RgbDevice, "png16m", Class::Supported),
    ] {
        let got = classify(&switch("-difPDFDraft"), kind, device).class;
        assert_eq!(got, expected, "{device}");
    }
}

/// `bbox`: what changes which marks there are is refused and not passed over as a key of the look;
/// `-dWhiteIsOpaque` is known on `bbox` alone.
#[test]
fn bbox_classes() {
    for key in [
        "FILTERIMAGE",
        "FILTERTEXT",
        "FILTERVECTOR",
        "BlackText",
        "BlackVector",
    ] {
        let line = format!("-sDEVICE=bbox -d{key} a.pdf");
        assert_eq!(code(&line), "switch.unsupported", "{line}");
    }
    let line = "-sDEVICE=bbox -dNOTRANSPARENCY -o x a.pdf";
    assert_eq!(code(line), "ok", "{line}");
    let on = |kind, device| classify(&switch("-dWhiteIsOpaque"), kind, device).class;
    assert_eq!(on(Kind::Bbox, "bbox"), Class::Supported);
    assert_eq!(on(Kind::Rgb, "png16m"), Class::Ignored);
}

/// A colour key after the first input that would have acted or been refused before it is
/// named, one with no meaning there is silent. Catches a late key dropped in silence and a
/// false warning, with `-difPDFStrict` a false exit 1.
#[test]
fn late_colour_keys() {
    let cases = [
        ("-dPDFSETTINGS=/screen", "-dRenderIntent=0", true),
        ("-sColorConversionStrategy=RGB", "-dUseFastColor", true),
        (
            "-sColorConversionStrategy=RGB -dOverrideICC",
            "-dOverrideICC=false",
            true,
        ),
        ("-sColorConversionStrategy=CMYK", "-dKPreserve=1", true),
        ("-dBlackText", "-dKPreserve=1", false),
        ("-dBlackText", "-dOverrideICC", true),
        ("-sColorConversionStrategy=RGB", "-dBlackPtComp=1", false),
        ("-sColorConversionStrategy=RGB", "-dKPreserve=1", false),
        ("-dBlackText", "-dRenderIntent=0", false),
        ("-dPDFSETTINGS=/prepress", "-dRenderIntent=1", false),
        ("", "-dRenderIntent=1", false),
        // `-r` where pages are flattened at it.
        ("-dHaveTransparency=false", "-r72", true),
        ("-r72 -dHaveTransparency=false", "-r72x36", true),
        ("-dCompatibilityLevel=1.3", "-r72", true),
        ("-dPDFX=3 -dCompatibilityLevel=1.3", "-r72", true),
        ("-dPDFX=3", "-dRenderIntent=0", true),
        // The keys of a kind of marks; a strategy refuses them, another value is none.
        ("-dPDFX=3", "-dImageBlackPt=0", true),
        ("-sColorConversionStrategy=RGB", "-dTextKPreserve=1", true),
        ("-dPDFX=3", "-dTextKPreserve=3", false),
        ("-dCompatibilityLevel=1.3", "-sVectorICCProfile=a.icc", true),
        // The way back to the built-in destination, behind the file.
        (
            "-sColorConversionStrategy=CMYK",
            "-dUsePDFX3Profile=false",
            true,
        ),
        // It decides what the colours and the black keys are read by, too.
        (
            "-sColorConversionStrategy=RGB",
            "-dUsePDFX3Profile=false",
            true,
        ),
        ("-dBlackText", "-dUsePDFX3Profile=false", true),
        ("", "-dUsePDFX3Profile=false", false),
        ("", "-r72", false),
    ];
    for (before, late, warned) in cases {
        let line = format!("-sDEVICE=pdfwrite -o o.pdf {before} a.pdf {late}");
        let got = plan_of(&line).expect("plan").warnings;
        let want = warned.then(|| format!("Warning: switch.ignored: {late}"));
        assert_eq!(got, Vec::from_iter(want), "{line}");
    }
}

/// Every R3 device has its own class: ready (`nullpage`, since P2 `pdfwrite`, since P3 the CMYK
/// devices), not ready, absent; no device is an error. The expectation follows the row's landing,
/// not `ready`: `code` reads the same `ready`, and a row made not ready again would equal itself.
///
///
#[test]
fn devices_by_row() {
    use ifpdf::gs::devices;
    for d in devices::DEVICES {
        //
        let expected = if matches!(
            d.landing,
            "P1" | "P2"
                | "P3"
                | "cmyk"
                | "cmyk-scaled"
                | "scaled"
                | "one-bit"
                | "P5a"
                | "P5b"
                | "text"
                | "bbox"
        ) {
            "ok"
        } else {
            "device.not_ready"
        };
        assert_eq!(
            code(&format!("-sDEVICE={} -o x a.pdf", d.name)),
            expected,
            "{}",
            d.name
        );
    }
    // The whole `tiffscaled*` family is supported.
    for d in devices::NOT_SUPPORTED {
        assert_eq!(
            code(&format!("-sDEVICE={d} a.pdf")),
            "device.unsupported",
            "{d}"
        );
    }
    let e = plan_of("-sDEVICE=nosuch a.pdf").unwrap_err();
    assert!(
        e.text
            .starts_with("device nosuch is not supported; supported: nullpage, "),
        "{e}"
    );
    let ink = devices::find("inkcov").unwrap();
    assert_eq!((ink.ppi, devices::find("tiffsep").unwrap().ppi), (75, 72));
    // The `tiffscaled*` family renders at 600 ppi without `-r`, as gs (measure p5_dev2).
    //
    for name in ["tiffscaled8", "tiffscaled24", "tiffscaled32"] {
        assert_eq!(devices::find(name).unwrap().ppi, 600, "{name}");
    }
    // 600 on `tiffscaled`, `tiffscaled4`, 72 on the others.
    for (name, ppi) in [
        ("tiffscaled", 600),
        ("tiffscaled4", 600),
        ("tiffsep1", 72),
        ("pbmraw", 72),
        ("pngmono", 72),
        ("pngmonod", 72),
        ("bbox", 4000),
    ] {
        assert_eq!(devices::find(name).unwrap().ppi, ppi, "{name}");
    }
}

/// The switch rows of the halftoned 1-bit devices. Refused by the class table:
/// `-dMinFeatureSize` where it is not measured, CCITT (`crle` included) on `tiffscaled4`;
/// `tiffsep -dBitsPerComponent=1` keeps its class; `crle` is accepted on `tiffscaled` and
/// `tiffsep1`. Code 1 and nothing written: `-dMinFeatureSize=5` on `tiffscaled`
/// (`switch.value`), a fractional `-r` on `pbmraw` (the gray path takes one whole ppi).
///
#[test]
fn p5b_onebit_classes() {
    for line in [
        "-sDEVICE=pbmraw -dMinFeatureSize=2 -o x.pbm a.pdf",
        "-sDEVICE=tiffscaled4 -sCompression=crle -o x.tif a.pdf",
        "-sDEVICE=tiffscaled4 -sCompression=g4 -o x.tif a.pdf",
        "-sDEVICE=tiffsep -dBitsPerComponent=1 -o x.tif a.pdf",
    ] {
        assert_eq!(code(line), "switch.unsupported", "{line}");
    }
    for line in [
        "-sDEVICE=tiffscaled -sCompression=crle -o x.tif a.pdf",
        "-sDEVICE=tiffsep1 -sCompression=crle -o x.tif a.pdf",
    ] {
        assert_eq!(code(line), "ok", "{line}");
    }
    let d = dir("p5b_k6");
    std::fs::write(
        d.join("in.pdf"),
        page_pdf("0.5 g 0 0 36 36 re f", "", "", "", &[]),
    )
    .expect("input");
    let line = "-q -sDEVICE=tiffscaled -dMinFeatureSize=5 -o o.tif in.pdf";
    let args: Vec<&str> = line.split_whitespace().collect();
    let o = common::call(&common::bin(), &args, &d);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{line}: {err}");
    assert!(err.contains("switch.value"), "{line}: {err}");
    assert!(!d.join("o.tif").exists(), "{line}: a file");
}

/// `-r`: an integer and X = Y — `ppi`, otherwise a pair; the last `-r` in the line decides.
///
#[test]
fn resolution_in_plan() {
    for (line, ppi, pair) in [
        (
            "-sDEVICE=tiffsep -o x.tif -r150x300",
            72,
            Some([150.0, 300.0]),
        ),
        (
            "-sDEVICE=tiffsep -o x.tif -r100.5",
            72,
            Some([100.5, 100.5]),
        ),
        ("-sDEVICE=tiffsep -o x.tif -r100.5 -r200", 200, None),
        ("-sDEVICE=tiffsep -o x.tif -r200x200", 200, None),
        (
            "-sDEVICE=tiffsep -o x.tif -r200 -r72x144",
            200,
            Some([72.0, 144.0]),
        ),
    ] {
        let plan = plan_of(line).unwrap();
        assert_eq!((plan.ppi, plan.resolution), (ppi, pair), "{line}");
    }
}

/// `-difPDFStrict` makes a warning an error; an input of only spaces — no action.
#[test]
fn strict_and_blank_input() {
    assert_eq!(code("-sDEVICE=nullpage -dFooBar a.pdf"), "ok");
    assert_eq!(
        code("-sDEVICE=nullpage -dFooBar -difPDFStrict a.pdf"),
        "switch.ignored"
    );
    let p = plan_of("-sDEVICE=nullpage -").expect("plan");
    for blank in [&b" \n\t"[..], b""] {
        let o = exec::open(&p.inputs[0], &mut &blank[..]).expect("dummy");
        assert!(o.doc.is_none() && o.pages.is_empty());
    }
    let mut report = exec::Report::default();
    exec::run(&p, &mut &b"  "[..], &mut report).expect("no action");
    assert!(report.progress.is_empty() && report.warnings.is_empty());
    let e = exec::open(&p.inputs[0], &mut &b"%!PS-Adobe-3.0\nshowpage\n"[..])
        .err()
        .expect("not a PDF");
    assert_eq!(e.code, "input.not_pdf");
}

/// The `-h` help: every device and every key of the tables is in it (R12).
#[test]
fn help_lists_tables() {
    let help = ifpdf::gs::help();
    for d in ifpdf::gs::devices::DEVICES {
        assert!(help.contains(d.name), "{}", d.name);
    }
    for d in ifpdf::gs::devices::NOT_SUPPORTED {
        assert!(help.contains(d), "{d}");
    }
    for row in switches::ROWS.iter().chain(switches::OWN_ROWS) {
        for name in row.names {
            assert!(help.contains(name), "{name}");
        }
    }
    assert!(help.contains(ifpdf::gs::TRADEMARK));
}

/// The top of the help is its own: input lines with the binary name, without `Usage: gs`.
///
#[test]
fn help_top_is_own() {
    let help = ifpdf::gs::help();
    let starts = |head: String| help.lines().any(|l| l.trim_start().starts_with(&head));
    assert!(starts(format!("{BIN} [switches]")), "{help}");
    assert!(starts(format!("{BIN} info ")), "{help}");
    assert!(!help.contains("Usage: gs"));
}

/// The length of a run in words.
const SERIES: usize = 6;

/// A text word: without case and punctuation; line number from 1; a name or a number.
struct Word {
    text: String,
    line: usize,
    name: bool,
}

/// Words by the word check rules: an address (`http://`, `https://` up to the end of the token) is
/// thrown out; a name is a token with `-` at the start or from `DOC_KEYS`, `devices::DEVICES`,
/// `devices::NOT_SUPPORTED`; a number is a word of digits.
///
fn series_words(text: &str) -> Vec<Word> {
    use ifpdf::gs::devices::{DEVICES, NOT_SUPPORTED};
    let known = |t: &str| {
        switches::DOC_KEYS.contains(&t)
            || DEVICES.iter().any(|d| d.name == t)
            || NOT_SUPPORTED.contains(&t)
    };
    let mut words = Vec::new();
    for (i, line) in text.lines().enumerate() {
        for raw in line.split_whitespace() {
            let url = ["http://", "https://"]
                .iter()
                .filter_map(|p| raw.find(p))
                .min();
            let raw = &raw[..url.unwrap_or(raw.len())];
            let text: String = raw
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect();
            if text.is_empty() {
                continue;
            }
            let core = raw
                .trim_start_matches(|c: char| !(c.is_alphanumeric() || c == '-'))
                .trim_end_matches(|c: char| !c.is_alphanumeric());
            let name =
                (core.starts_with('-') && core.chars().any(char::is_alphanumeric)) || known(core);
            let number = text.chars().all(|c| c.is_ascii_digit());
            words.push(Word {
                text,
                line: i + 1,
                name: name || number,
            });
        }
    }
    words
}

/// Runs of `ours` that are also in `theirs` in a row: pairs (line of `ours`, first line of
/// `theirs`). A run where half of the words or more are names or numbers does not count.
fn series(ours: &str, theirs: &str) -> Vec<(usize, usize)> {
    let theirs = series_words(theirs);
    let mut first = std::collections::HashMap::new();
    for w in theirs.windows(SERIES) {
        let key: Vec<&str> = w.iter().map(|x| x.text.as_str()).collect();
        first.entry(key).or_insert(w[0].line);
    }
    series_words(ours)
        .windows(SERIES)
        .filter(|w| w.iter().filter(|x| x.name).count() * 2 < SERIES)
        .filter_map(|w| {
            let key: Vec<&str> = w.iter().map(|x| x.text.as_str()).collect();
            first.get(&key).map(|&line| (w[0].line, line))
        })
        .collect()
}

/// The run function on synthetics: a run inserted into foreign text is found without case
/// and punctuation; foreign text, a run through an address and runs of names and numbers are not.
#[test]
fn series_rules() {
    let foreign = "Alpha beta gamma delta epsilon zeta eta.\nTheta iota kappa lambda mu nu xi.\n";
    let ours = "Our own words here.\nSome text: the quick brown fox jumps over the dog.\n";
    let theirs = format!("{foreign}And then, THE QUICK (brown) fox jumps over: lazily.\n");
    assert_eq!(series(ours, &theirs), vec![(2, 3)]);
    assert!(series(ours, foreign).is_empty());
    let url = "x https://example.org/a two three four five\n";
    assert!(series(url, url).is_empty());
    let names = "-dNOPAUSE -q pdfwrite then stop here\n";
    assert!(series(names, names).is_empty());
    let numbers = "1 2 300 apples and pears\n";
    assert!(series(numbers, numbers).is_empty());
    let two = "-dNOPAUSE -q then stop right here\n";
    assert_eq!(series(two, two), vec![(1, 1)]);
}

/// The help against the `gs -h` output — 0 runs. gs — by the `gsref` path and manifest, only
/// on macOS; the message has line numbers of the gs output, without their text.
#[test]
fn help_against_gs_help() {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("help_against_gs_help: skipped — gs only on macOS");
        return;
    }
    let gs = std::path::Path::new(gsref::manifest::DEFAULT_GS);
    gsref::manifest::verify(gs).expect("gs manifest");
    let o = std::process::Command::new(gs)
        .arg("-h")
        .current_dir(dir("help-gs"))
        .stdin(std::process::Stdio::null())
        .env_remove("GS_OPTIONS")
        .env_remove("GS_DEVICE")
        .output()
        .expect("gs run");
    assert!(o.status.success(), "gs -h: code {:?}", o.status.code());
    let found = series(&ifpdf::gs::help(), &String::from_utf8_lossy(&o.stdout));
    let lines: std::collections::BTreeSet<usize> = found.iter().map(|&(_, l)| l).collect();
    assert!(
        found.is_empty(),
        "{} runs; lines of the gs -h output: {lines:?}",
        found.len()
    );
}

/// Width and height (tags 256, 257) of the first IFD of a classic `II` TIFF.
fn tiff_size(b: &[u8]) -> (u32, u32) {
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    assert_eq!(&b[..4], b"II*\0", "TIFF II");
    let ifd = u32_at(4) as usize;
    let (mut w, mut h) = (0, 0);
    for k in 0..u16_at(ifd) as usize {
        let e = ifd + 2 + 12 * k;
        let v = if u16_at(e + 2) == 3 {
            u32::from(u16_at(e + 8))
        } else {
            u32_at(e + 8)
        };
        match u16_at(e) {
            256 => w = v,
            257 => h = v,
            _ => {}
        }
    }
    (w, h)
}

/// A non-input key after the first input has no effect, as in gs (measurement A, 'P6, brief
/// author'): it does not get into `plan.switches`; the input keys are as before.
#[test]
fn p6a_switch_after_input() {
    let names = |line: &str| -> Vec<String> {
        plan_of(line)
            .expect("plan")
            .switches
            .into_iter()
            .map(|s| s.name)
            .collect()
    };
    let tail = "-dTIFFDateTime=false -dMaxSpots=10 -dNoUserUnit";
    let before = names(&format!("-sDEVICE=tiffsep -o o%d.tif {tail} a.pdf"));
    let after = names(&format!("-sDEVICE=tiffsep -o o%d.tif a.pdf {tail}"));
    for name in ["TIFFDateTime", "MaxSpots", "NoUserUnit"] {
        assert!(
            before.iter().any(|n| n == name),
            "{name} before the input: {before:?}"
        );
    }
    assert!(
        !after.iter().any(|n| n == "TIFFDateTime" || n == "MaxSpots"),
        "no action after the input: {after:?}"
    );
    assert!(
        after.iter().any(|n| n == "NoUserUnit"),
        "input key: {after:?}"
    );
    // After an input the key is not applied (measurement A).
    assert_eq!(
        code("-sDEVICE=jpeg -difPDFProof -dJPEGQ=10 -o o.jpg in.pdf -dJPEGQ=90"),
        "ok"
    );
    // Input keys apply to the inputs after them (measurement A): 72 × 36, then 144 × 72.
    let d = dir("p6a_after_input");
    let content = "0 0 0 1 k 0 0 36 36 re f";
    std::fs::write(
        d.join("u.pdf"),
        page_pdf(content, "", "/UserUnit 2", "", &[]),
    )
    .expect("input");
    let args = [
        "-q",
        "-sDEVICE=tiff32nc",
        "-r72",
        "-o",
        "t%d.tif",
        "-dNoUserUnit",
        "u.pdf",
        "-dNoUserUnit=false",
        "u.pdf",
    ];
    let o = common::call(&common::bin(), &args, &d);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let size = |n: u32| tiff_size(&std::fs::read(d.join(format!("t{n}.tif"))).expect("frame"));
    assert_eq!((size(1), size(2)), ((72, 36), (144, 72)));
}

/// A device key after the first input is not applied, as in gs (measurement A): code 0, `Warning:
/// switch.ignored` once per name, the output byte for byte as without the key; with
/// `-difPDFStrict` — `switch.ignored`, code 1; a 'not ready' key and `-o` after an input — the
/// same, `-o` only after an input — `output.none`.
#[test]
fn p6b_switch_after_input() {
    let d = dir("p6b_after_input");
    let content = "0.2 0.4 0.6 0 k 0 0 36 36 re f";
    std::fs::write(d.join("in.pdf"), page_pdf(content, "", "", "", &[])).expect("input");
    let head = ["-sDEVICE=jpeg", "-difPDFProof", "-dJPEGQ=10", "-r36"];
    let run = |tail: &[&str]| {
        let _ = std::fs::remove_file(d.join("o.jpg"));
        let args: Vec<&str> = head.iter().chain(tail).copied().collect();
        let o = common::call(&common::bin(), &args, &d);
        let out = std::fs::read(d.join("o.jpg")).ok();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
            out,
        )
    };
    let (code0, err0, want) = run(&["-q", "-o", "o.jpg", "in.pdf"]);
    assert_eq!(code0, Some(0), "{err0}");
    assert!(want.is_some() && err0.is_empty(), "{err0}");
    let (code1, err1, got) = run(&["-q", "-o", "o.jpg", "in.pdf", "-dJPEGQ=90", "-dJPEGQ=95"]);
    assert_eq!(code1, Some(0), "{err1}");
    assert_eq!(err1, "Warning: switch.ignored: -dJPEGQ=90\n");
    assert!(got == want, "the output is not as without the key");
    // A supported key and `-o` after an input — the same; the output is by `-o` before the input.
    // 'Not ready' keys after an input — `p6b_not_ready_after_input`.
    let (code2, err2, got) = run(&["-q", "-o", "o.jpg", "in.pdf", "-dJPEGQ=90", "-o", "p.jpg"]);
    assert_eq!(code2, Some(0), "{err2}");
    assert_eq!(err2.matches("switch.ignored").count(), 2, "{err2}");
    assert!(got == want && !d.join("p.jpg").exists(), "{err2}");
    let (code3, err3, got) = run(&["-q", "-difPDFStrict", "-o", "o.jpg", "in.pdf", "-dJPEGQ=90"]);
    assert_eq!(code3, Some(1), "{err3}");
    assert!(
        err3.starts_with("Error: switch.ignored: -dJPEGQ=90: "),
        "{err3}"
    );
    assert!(got.is_none(), "file written");
    let (code4, err4, _) = run(&["-q", "in.pdf", "-o", "o.jpg"]);
    assert_eq!(code4, Some(1), "{err4}");
    assert!(err4.contains("Error: output.none: "), "{err4}");
    let p = plan_of("-sDEVICE=nullpage a.pdf -sDEVICE=nullpage").expect("plan");
    assert_eq!(p.warnings, ["Warning: switch.ignored: -sDEVICE=nullpage"]);
}

/// A 'not ready' key after an input is not applied, like a device key: before the input —
/// `switch.not_ready`, after — the plan without an error, one `switch.ignored`, the plan keys as
/// without the key; the run — code 0, the output byte for byte as without the key. Rollback: a key
/// after an input without `switch.ignored` only for the classes that act — a 'not ready' key is
/// skipped silently.
///
/// Decision 7 makes the last `State::NotReady` rows ready. The table loop stays; the
/// process part runs only when the class is not empty, since both the plan and the process
/// read `KEYS` and take no row outside it.
///
#[test]
fn p6b_not_ready_after_input() {
    use ifpdf::pdfwrite::keys::{KEYS, State};
    let base = "-sDEVICE=pdfwrite -o o.pdf a.pdf";
    let want = format!("{:?}", plan_of(base).expect("plan").switches);
    let mut tried = Vec::new();
    for key in KEYS.iter().filter(|k| k.state == State::NotReady) {
        for name in key.names {
            let raw = match key.when {
                switches::When::Name(v) => format!("-s{name}={v}"),
                switches::When::Bool(b) => format!("-d{name}={b}"),
                other => panic!("{name}: {other:?}"),
            };
            let before = format!("-sDEVICE=pdfwrite -o o.pdf {raw} a.pdf");
            assert_eq!(code(&before), "switch.not_ready", "{raw}");
            let p = plan_of(&format!("{base} {raw}")).unwrap_or_else(|e| panic!("{raw}: {e:?}"));
            assert_eq!(p.warnings, [format!("Warning: switch.ignored: {raw}")]);
            assert_eq!(format!("{:?}", p.switches), want, "{raw}");
            tried.push(raw);
        }
    }
    let Some(raw) = tried.first().cloned() else {
        return;
    };
    let d = dir("p6b_not_ready_after_input");
    let doc = page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]);
    std::fs::write(d.join("in.pdf"), doc).expect("input");
    let run = |tail: &[&str]| {
        let _ = std::fs::remove_file(d.join("o.pdf"));
        let mut args = vec!["-q", "-sDEVICE=pdfwrite", "-o", "o.pdf", "in.pdf"];
        args.extend(tail);
        let o = common::call(&common::bin(), &args, &d);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        (o.status.code(), err, std::fs::read(d.join("o.pdf")).ok())
    };
    let (code0, err0, want) = run(&[]);
    assert!(
        code0 == Some(0) && err0.is_empty() && want.is_some(),
        "{err0}"
    );
    let (code1, err1, got) = run(&[&raw]);
    assert_eq!(code1, Some(0), "{err1}");
    assert_eq!(err1, format!("Warning: switch.ignored: {raw}\n"));
    assert!(got == want, "{raw}: the output is not as without the key");
}

/// The `*` character in the output name (measurement D2): the `output.name` refusal before writing
/// only for two `*` in a row after the number is replaced by `*`, for `pdfwrite` — only with the
/// number; `-dNOSAFER` before the input lifts the refusal (measurement D3). Other `*` are written.
///
#[test]
fn p6b_output_stars() {
    let parsed = |raw: &str| match output::parse(raw).expect("template") {
        Output::File(t) => t,
        Output::Stdout => panic!("{raw}"),
    };
    for raw in [
        "a*%d.x",
        "a%d*.x",
        "*%d.x",
        "a*%03d.x",
        "a%x*.x",
        "a%d**.x",
        "d**x/a%d.x",
    ] {
        let t = parsed(raw);
        assert!(output::stars(&t, false) && output::stars(&t, true), "{raw}");
    }
    for raw in ["a**.x", "d**x/a.x"] {
        let t = parsed(raw);
        assert!(
            output::stars(&t, false) && !output::stars(&t, true),
            "{raw}"
        );
    }
    for raw in [
        "a*.x",
        "*a%d.x",
        "a*b%d.x",
        "a%d.x*",
        "*",
        "d*x/a%d.x",
        "a*%%d.x",
        "a*%%%d.x",
    ] {
        let t = parsed(raw);
        assert!(
            !output::stars(&t, false) && !output::stars(&t, true),
            "{raw}"
        );
    }
    let d = dir("p6b_stars");
    std::fs::write(
        d.join("in.pdf"),
        page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]),
    )
    .expect("input");
    // On Windows the `*` character in a file and folder name is forbidden: the folder `d*x` and
    // outputs with `*` in the name on disk — only on Unix. The `output.name` refusal is before
    // writing, we check it on all OSes.
    let star_names = cfg!(unix);
    let devices = [
        ("png16m", "png", "-difPDFProof"),
        ("tiffsep", "tif", "-q"),
        ("pdfwrite", "pdf", "-q"),
    ];
    for (device, ext, extra) in devices {
        let run = |pattern: &str, safer: &str| {
            let raw = pattern.replace(".x", &format!(".{ext}"));
            let out = d.join("o");
            let _ = std::fs::remove_dir_all(&out);
            let mut dirs = vec![out.clone()];
            if star_names {
                dirs.push(out.join("d*x"));
            }
            for dir in &dirs {
                std::fs::create_dir_all(dir).expect("folders");
            }
            let dev = format!("-sDEVICE={device}");
            let input = d.join("in.pdf");
            let args = [
                "-q",
                safer,
                &dev,
                extra,
                "-r9",
                "-o",
                &raw,
                input.to_str().expect("path"),
            ];
            let o = common::call(&common::bin(), &args, &out);
            let mut files: Vec<String> = Vec::new();
            for dir in dirs {
                for e in std::fs::read_dir(dir).expect("folder") {
                    let name = e.expect("file").file_name().into_string().expect("UTF-8");
                    if name != "d*x" {
                        files.push(name);
                    }
                }
            }
            (
                o.status.code(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
                files,
            )
        };
        for pattern in ["a*%d.x", "a%d*.x"] {
            let (code, err, files) = run(pattern, "-dSAFER");
            assert_eq!(code, Some(1), "{device} {pattern}: {err}");
            assert!(
                err.starts_with("Error: output.name: ")
                    && err
                        .contains(": refused without -dNOSAFER or -dDELAYSAFER before the first "),
                "{device} {pattern}: {err}"
            );
            assert!(files.is_empty(), "{device} {pattern}: {files:?}");
            if star_names {
                let (code, err, files) = run(pattern, "-dNOSAFER");
                assert_eq!(code, Some(0), "{device} {pattern} -dNOSAFER: {err}");
                assert!(!files.is_empty(), "{device} {pattern} -dNOSAFER");
            }
        }
        // `pdfwrite` without the refusal writes `a**.pdf` — a name with `*`.
        if device != "pdfwrite" || star_names {
            let (code, err, _) = run("a**.x", "-dSAFER");
            let want = if device == "pdfwrite" { 0 } else { 1 };
            assert_eq!(code, Some(want), "{device} a**: {err}");
        }
        if star_names {
            for (pattern, name) in [("a*.x", "a*."), ("a*b%d.x", "a*b1."), ("d*x/a%d.x", "a1.")] {
                let (code, err, files) = run(pattern, "-dSAFER");
                assert_eq!(code, Some(0), "{device} {pattern}: {err}");
                let name = format!("{name}{ext}");
                assert!(files.contains(&name), "{device} {pattern}: {files:?}");
            }
        }
    }
}

/// A type conversion in the operand does not set the `-c` code: the code is by the operator after
/// it (K11, row 11 — the `VectorDevices.html` example).
#[test]
fn p6a_dash_c_operand() {
    let c = |text: &str| ps::classify(&[text.to_owned()]).unwrap_err().code;
    assert_eq!(
        c("<< /AlwaysOutline [/Calibri (Comic Sans) cvn] >> setdistillerparams"),
        "postscript.setdistillerparams"
    );
    assert_eq!(
        c("<< /NeverEmbed [ ] >> setdistillerparams"),
        c("<< /NeverEmbed [ (a) cvn ] >> setdistillerparams")
    );
    assert_eq!(c("(a) cvn"), "postscript.unsupported");
}
