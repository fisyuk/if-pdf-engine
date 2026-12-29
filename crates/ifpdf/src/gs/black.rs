//! `-dBlackText`, `-dBlackVector`, `-dBlackThresholdL`, `-dBlackThresholdC` on the raster devices:
//! the black step of the `pdfwrite` path (`ifpdf_transform::Plan::black`) runs on every opened
//! document in memory, before the render. The class, the thresholds and the refusals are those of
//! `pdfwrite::plan::black`; the profiles of the step are the ones the render of the document gets,
//! so the output profile of the step is the output profile of the run: on an RGB or gray device
//! without the print proof the device profile, and the black is written in its model.
//!
//!
//! The step converts page content, and what the engine draws for an annotation without `/AP` is
//! none: the annotations of a page with such a drawing are made page content first.
//!
//!
//! The step walks the whole document whatever pages are selected: a page outside
//! `-dFirstPage`, `-dLastPage` can refuse the run (`docs/guide/compatibility.md`).

use std::cell::OnceCell;
use std::sync::Arc;

use ifpdf_content::edit::annots::{Drawing, flatten_for_drawing};
use ifpdf_model::Document;
use ifpdf_transform::{BlackPaint, Limits};

use super::exec::{Opened, Report};
use super::parse::Switch;
use super::plan::Plan;
use super::switches::Kind;
use super::{proof, raster};
use crate::CliError;
use crate::pdfwrite::{keys, plan as pdfwrite};

const THRESHOLDS: [&str; 2] = ["BlackThresholdL", "BlackThresholdC"];

/// Run the step on every document of `opened`; without `-dBlackText` and `-dBlackVector`
/// (or with both `false`) nothing is changed. Errors come before any file is written:
/// `switch.value` for a threshold that is not a number, `switch.unsupported` for a key
/// the step is refused with, and the code of the step itself (`transform.context` and the
/// like) with the text of the `pdfwrite` path. Warnings of the step go to `report`.
///
/// The answer is, per document of `opened`, what became of the pages with an annotation the engine
/// draws itself; empty without the step and for an input whose annotations are off.
pub(super) fn run(
    plan: &Plan,
    opened: &mut [Opened],
    report: &mut Report,
) -> Result<Vec<Drawing>, CliError> {
    let mut drawings = vec![Drawing::default(); opened.len()];
    thresholds(&plan.switches)?;
    let Some(paint) = pdfwrite::black(&plan.switches, false, plan.kind)? else {
        return Ok(drawings);
    };
    // The font library of the render, for the text the engine lays out itself; without it such
    // text leaves its page as it was.
    let fonts: OnceCell<Option<ifpdf_render::GaugeFonts>> = OnceCell::new();
    for ((source, o), drawing) in plan.inputs.iter().zip(opened).zip(&mut drawings) {
        let Some(doc) = &mut o.doc else { continue };
        let [gray, rgb, cmyk, output] = profiles(plan, doc)?;
        let mut step = ifpdf_transform::Plan::default();
        step.black = Some(BlackPaint {
            sources: Arc::new(ifpdf_color::Profiles::new(gray, rgb, cmyk, output)),
            ..paint.clone()
        });
        // The step edits a document that is only drawn.
        doc.edits_for_drawing();
        if !source.keys.hide_annots {
            let pages = o.pages.iter().map(|&number| number as usize).collect();
            *drawing = flatten_for_drawing(doc, &pages, &fonts, |fonts, doc| {
                let fonts = fonts
                    .get_or_init(|| {
                        ifpdf_render::GaugeFonts::new(&ifpdf_render::Options::default()).ok()
                    })
                    .as_ref()?;
                Some(Box::new(fonts.gauge(doc)))
            });
        }
        let done = ifpdf_transform::run(doc, &step, &Limits::default())
            .map_err(|e| pdfwrite::transform_error(&e, &o.label))?;
        let mut lines = pdfwrite::Steps::default();
        for w in &done.warnings {
            let text = format!("{}{}", w.message, pdfwrite::places(&w.places));
            lines.line(&w.code, &o.label, &text);
        }
        report.warnings.append(&mut lines.warnings);
    }
    Ok(drawings)
}

/// A threshold takes the values the `pdfwrite` table takes (any number); another value is
/// `switch.value`, with or without `-dBlackText`, `-dBlackVector`.
fn thresholds(switches: &[Switch]) -> Result<(), CliError> {
    for switch in switches
        .iter()
        .filter(|s| THRESHOLDS.contains(&s.name.as_str()))
    {
        if !matches!(keys::find(switch), keys::Found::Row(_)) {
            return Err(CliError::new(
                "switch.value",
                format!("{}: the threshold is a number", switch.raw),
            ));
        }
    }
    Ok(())
}

/// The profiles of the step for `doc` — gray, RGB, CMYK, output: the bytes its render
/// gets (`raster::profiles`, on the device path `proof::device_profiles`). They differ from the
/// profiles of the switches alone under `-dUsePDFX3Profile`, where the output intent of the file is
/// both the output profile and the source of DeviceCMYK.
fn profiles(plan: &Plan, doc: &Document) -> Result<[Arc<[u8]>; 4], CliError> {
    let set = match plan.kind {
        Kind::RgbDevice => proof::device_profiles(plan, false)?,
        Kind::GrayDevice => proof::device_profiles(plan, true)?,
        _ => raster::profiles(plan, doc)?,
    };
    let b = set.bytes();
    Ok([b.gray, b.rgb, b.cmyk, b.output].map(Arc::from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gs::parse::parse;
    use ifpdf_model::Bytes;

    const PSO: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"
    );

    /// A one-page file whose only output intent holds `profile`.
    fn with_intent(profile: &[u8]) -> Document {
        let mut stream = format!("<< /N 4 /Length {} >>\nstream\n", profile.len()).into_bytes();
        stream.extend_from_slice(profile);
        stream.extend_from_slice(b"\nendstream");
        let objects: [Vec<u8>; 5] = [
            b"<< /Type /Catalog /Pages 2 0 R /OutputIntents [5 0 R] >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] >>".to_vec(),
            stream,
            b"<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (PSOU) \
              /DestOutputProfile 4 0 R >>"
                .to_vec(),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        Document::open(Bytes::from(out), &ifpdf_model::Limits::default()).expect("the file opens")
    }

    fn plan_of(keys: &[&str]) -> Plan {
        let mut args = vec!["-sDEVICE=tiff32nc".to_owned(), "-dBlackText".to_owned()];
        args.extend(keys.iter().map(|k| (*k).to_owned()));
        // Capitals: a lower-case `name.ext` literal reads as a message code to `cargo xtask check`.
        args.extend(["-o".to_owned(), "Out.tif".to_owned(), "In.pdf".to_owned()]);
        let items = parse(&args, &mut |_| Err(String::new())).expect("the line parses");
        super::super::plan::plan(&items, None).expect("the plan builds")
    }

    /// K10 (h): under `-dUsePDFX3Profile` the profiles of the step hold the output intent
    /// of the file as the output profile and as the source of DeviceCMYK; without the
    /// switch they are the profiles of the switches (here the built-in set).
    #[test]
    fn step_profiles_follow_the_output_intent() {
        let pso = std::fs::read(PSO).expect("the profile");
        let doc = with_intent(&pso);
        let builtin = ifpdf_render::Profiles::default();
        let b = builtin.bytes();
        assert_ne!(b.output, &pso[..], "the intent differs from the default");

        let [gray, rgb, cmyk, output] =
            profiles(&plan_of(&["-dUsePDFX3Profile"]), &doc).expect("profiles");
        assert_eq!(&output[..], &pso[..]);
        assert_eq!(&cmyk[..], &pso[..]);
        assert_eq!((&gray[..], &rgb[..]), (b.gray, b.rgb));

        let [.., cmyk, output] = profiles(&plan_of(&[]), &doc).expect("profiles");
        assert_eq!((&cmyk[..], &output[..]), (b.cmyk, b.output));
    }
}
