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
//! The step walks a whole document, so the pages that are not selected are emptied before it
//! ([`selected_alone`]): gs reads the selected pages only.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_content::edit::annots::{Drawing, flatten_for_drawing};
use ifpdf_model::{Dict, Document, Name, Object, Put};
use ifpdf_transform::{BlackPaint, Limits};

use super::condition::{Choice, Conditions};
use super::exec::{Opened, Report};
use super::parse::Switch;
use super::plan::Plan;
use super::switches::Kind;
use super::{proof, raster, simulated};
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
        // Nothing to draw, nothing to ask for.
        if o.pages.is_empty() {
            continue;
        }
        let device_path = simulated::on_device(plan, o);
        let Some(doc) = &mut o.doc else { continue };
        let ([gray, rgb, cmyk, output], line) =
            profiles(plan, device_path, doc, &o.label, &o.conditions, &o.pages)?;
        report.warnings.extend(line);
        let mut step = ifpdf_transform::Plan::default();
        step.black = Some(BlackPaint {
            sources: Arc::new(ifpdf_color::Profiles::new(gray, rgb, cmyk, output)),
            ..paint.clone()
        });
        // The step edits a document that is only drawn.
        doc.edits_for_drawing();
        selected_alone(doc, &o.pages);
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

/// Empties every page of `doc` that is not in `pages`, so the step neither reads nor changes for it:
/// no `/Contents`, no `/Annots` and an empty `/Resources` of its own, since the step also walks the
/// forms and images that the resources name and no content paints. Only the entry of the page
/// changes, not an object other pages share, and the page numbers stay.
///
/// It adds no refusal: a page object used twice or a dictionary directly in `/Kids`, which
/// [`page_id`](ifpdf_model::PageEdit::page_id) refuses, is left whole, and so is the document when
/// the edit fails.
fn selected_alone(doc: &mut Document, pages: &[u32]) {
    let pages: BTreeSet<usize> = pages.iter().map(|&number| number as usize).collect();
    let rest: Vec<usize> = (1..=doc.page_count())
        .filter(|number| !pages.contains(number))
        .collect();
    if rest.is_empty() {
        return;
    }
    let _ = doc.edit_pages(|edit| {
        for number in rest {
            let Ok(id) = edit.page_id(number) else {
                continue;
            };
            let mut page = edit.page_dict(number)?;
            page.remove(b"Contents");
            page.remove(b"Annots");
            page.insert(Name::new(b"Resources"), Object::Dict(Dict::default()));
            edit.batch().put(id, Put::Object(Object::Dict(page)))?;
        }
        Ok(())
    });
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

/// Gray, RGB, CMYK, output.
type Set = [Arc<[u8]>; 4];

/// The profiles of the step for `doc` — gray, RGB, CMYK, output: the bytes the render of its first
/// selected page gets (`raster::profiles`, on the device path `proof::device_profiles`). They
/// differ from the profiles of the switches alone where the output intent of the file is taken: by
/// the claim of a PDF/X file or under `-dUsePDFX3Profile`.
///
/// The step walks the whole document with one set, so with them comes the warning line of the first
/// selected page whose render gets another set.
fn profiles(
    plan: &Plan,
    device_path: bool,
    doc: &Document,
    label: &str,
    conditions: &Conditions,
    pages: &[u32],
) -> Result<(Set, Option<String>), CliError> {
    let first = (pages.first()).map_or(Choice::Nothing, |&n| conditions.page(n).choice);
    let gray = matches!(plan.kind, Kind::Gray | Kind::GrayDevice);
    let set = match device_path {
        true => proof::device_profiles(plan, gray)?,
        false => raster::profiles(plan, doc, &first)?,
    };
    let other = (pages.iter()).find(|&&n| !raster::same(plan, &first, &conditions.page(n).choice));
    let line = other.map(|n| {
        format!(
            "Warning: pdf.output_intent: {label}: page {n}: another output intent than that of the first selected page, whose profiles the black step takes for every page"
        )
    });
    let b = set.bytes();
    Ok(([b.gray, b.rgb, b.cmyk, b.output].map(Arc::from), line))
}

#[cfg(test)]
mod tests {
    use super::super::condition::{
        self,
        tests::{A, B, Carrier, file},
    };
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
    /// switch they are the profiles of the switches (here the built-in set), since the file does
    /// not claim PDF/X. Two pages of a PDF/X-6 file with different conditions: the set of the first
    /// selected page, and one line that names the other.
    #[test]
    fn step_profiles_follow_the_output_intent() {
        let pso = std::fs::read(PSO).expect("the profile");
        let doc = with_intent(&pso);
        let builtin = ifpdf_render::Profiles::default();
        let b = builtin.bytes();
        assert_ne!(b.output, &pso[..], "the intent differs from the default");
        let step = |keys: &[&str], doc: &Document, pages: &[u32]| {
            let conditions = condition::conditions(doc, pages);
            profiles(&plan_of(keys), false, doc, "In.pdf", &conditions, pages).expect("profiles")
        };

        let ([gray, rgb, cmyk, output], _) = step(&["-dUsePDFX3Profile"], &doc, &[1]);
        assert_eq!(&output[..], &pso[..]);
        assert_eq!(&cmyk[..], &pso[..]);
        assert_eq!((&gray[..], &rgb[..]), (b.gray, b.rgb));

        let ([.., cmyk, output], line) = step(&[], &doc, &[1]);
        assert_eq!((&cmyk[..], &output[..]), (b.cmyk, b.output));
        assert_eq!(line, None);

        let claim = Some((Carrier::Xmp, "PDF/X-6"));
        let doc = file(claim, [A, "", B], [("", &pso), ("", b.output)]);
        for (pages, set, other) in [([1, 2], &pso[..], "page 2"), ([2, 1], b.output, "page 1")] {
            let ([.., cmyk, output], line) = step(&[], &doc, &pages);
            assert!(cmyk[..] == *set && output[..] == *set, "{pages:?}");
            assert!(line.is_some_and(|line| line.contains(other)), "{pages:?}");
        }
    }
}
