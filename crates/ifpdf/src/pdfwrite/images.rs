//! The 'images' step of the `pdfwrite` pipeline (brief S1-56, P3; 'Junction', items 2, 6): the
//! assembly of
//! `ImagePlan` from the gs keys and defaults, and the call of `ifpdf_downsample::run`.
//!
//! The defaults are the gs set `/default` (`research/24` §10.13.4: without `-dPDFSETTINGS` gs
//! applies it): downsampling is off; type C — Bicubic, G — Subsample, M — Subsample;
//! target 150, 150, 300; threshold 1.5. The table of sets is [`preset`]; `-dPDFSETTINGS` itself is
//! a
//! refusal (the brief, 'Junction', item 5), the set is taken from it when the key row lets it pass.
//! A threshold outside [1, 10] is replaced by gs: for C by 1.5, for G and M by 2.0; a target less
//! than 1 — as 1
//! (`research/24` §10.2). The last value of a key is stronger than the earlier ones, a key is
//! stronger than a set
//! (§8 of the S1-56 measurements).

use ifpdf_downsample::{
    ClassEncode, ClassRule, Dct, Downsample, ImagePlan, Kind, Limits, MonoDownsample, MonoEncode,
    MonoRule, Recompress, Reencode, Subsampling, Target,
};
use ifpdf_model::Document;

use crate::CliError;
use crate::gs::parse::{Switch, Value};

/// The ACS dictionary and ImageDict of gs by default: s = 90, `[2 1 1 2]` (brief, 'Keys', note 7).
const DCT: Dct = Dct {
    scale: 90,
    sampling: Subsampling::S420,
    transform: None,
};

/// The defaults of the `-dPDFSETTINGS` set (`research/24` §10.13.4): whether downsampling is on,
/// the type of C and G, the target of C, G, M.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub downsample: bool,
    pub kind: [Kind; 2],
    pub target: [f64; 3],
}

/// The set by name; `None` and `/default` — the set without a key.
pub fn preset(name: Option<&str>) -> Preset {
    let (downsample, kind, target) = match name {
        Some("screen") => (true, Kind::Average, [72.0, 72.0, 300.0]),
        Some("ebook") => (true, Kind::Average, [150.0, 150.0, 300.0]),
        Some("printer") => (true, Kind::Average, [300.0, 300.0, 1200.0]),
        Some("prepress") => (true, Kind::Bicubic, [300.0, 300.0, 1200.0]),
        _ => {
            return Preset {
                downsample: false,
                kind: [Kind::Bicubic, Kind::Subsample],
                target: [150.0, 150.0, 300.0],
            };
        }
    };
    Preset {
        downsample,
        kind: [kind, kind],
        target,
    }
}

/// The last value of the key `name`.
fn last<'s>(switches: &'s [Switch], name: &str) -> Option<&'s Value> {
    switches
        .iter()
        .rev()
        .find(|s| s.name == name)
        .map(|s| &s.value)
}

fn flag(switches: &[Switch], name: &str) -> Option<bool> {
    match last(switches, name)? {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

fn number(switches: &[Switch], name: &str) -> Option<f64> {
    match last(switches, name)? {
        Value::Int(n) => Some(*n as f64),
        Value::Real(r) => Some(*r),
        _ => None,
    }
}

fn name<'s>(switches: &'s [Switch], key: &str) -> Option<&'s str> {
    last(switches, key)?.text()
}

/// The target (an integer, below 1 — 1) and the threshold (outside [1, 10] — `fallback`) of the
/// class `class`.
fn target_threshold(switches: &[Switch], class: &str, target: f64, fallback: f64) -> (f64, f64) {
    let target = last(switches, &format!("{class}ImageResolution"))
        .and_then(Value::int)
        .map_or(target, |n| n.max(1) as f64);
    let threshold =
        number(switches, &format!("{class}ImageDownsampleThreshold")).map_or(1.5, |t| {
            if (1.0..=10.0).contains(&t) {
                t
            } else {
                fallback
            }
        });
    (target, threshold)
}

/// The rule of class C (`class` = `Color`) or G (`Gray`).
fn class_rule(switches: &[Switch], class: &str, set: &Preset, i: usize) -> ClassRule {
    let downsample = flag(switches, &format!("Downsample{class}Images"))
        .unwrap_or(set.downsample)
        .then(|| {
            let fallback = if i == 0 { 1.5 } else { 2.0 };
            let (target, threshold) = target_threshold(switches, class, set.target[i], fallback);
            let kind = match name(switches, &format!("{class}ImageDownsampleType")) {
                Some("Subsample") => Kind::Subsample,
                Some("Average") => Kind::Average,
                Some("Bicubic") => Kind::Bicubic,
                _ => set.kind[i],
            };
            Downsample {
                target,
                threshold,
                kind,
            }
        });
    let (mut encode, mut recompress) = match flag(switches, &format!("AutoFilter{class}Images")) {
        None => (ClassEncode::Auto(DCT), Recompress::Off),
        Some(true) => (ClassEncode::Auto(DCT), Recompress::Auto),
        Some(false) => match name(switches, &format!("{class}ImageFilter")) {
            Some("FlateEncode" | "LZWEncode") => (ClassEncode::Flate, Recompress::Off),
            _ => (ClassEncode::Dct(DCT), Recompress::Lossy),
        },
    };
    if flag(switches, &format!("Encode{class}Images")) == Some(false) {
        (encode, recompress) = (ClassEncode::Plain, Recompress::Off);
    }
    let depth = last(switches, &format!("{class}ImageDepth"))
        .and_then(Value::int)
        .filter(|n| [1, 2, 4, 8].contains(n))
        .map(|n| n as u8);
    ClassRule {
        downsample,
        encode,
        depth,
        recompress,
    }
}

/// `ImagePlan` from the keys; `None` — the keys ask for nothing (the document is not touched).
pub fn plan(switches: &[Switch]) -> Option<ImagePlan> {
    let set = preset(name(switches, "PDFSETTINGS"));
    let color = class_rule(switches, "Color", &set, 0);
    let gray = class_rule(switches, "Gray", &set, 1);
    let mono = MonoRule {
        downsample: flag(switches, "DownsampleMonoImages")
            .unwrap_or(set.downsample)
            .then(|| {
                let (target, threshold) = target_threshold(switches, "Mono", set.target[2], 2.0);
                MonoDownsample { target, threshold }
            }),
        encode: if flag(switches, "EncodeMonoImages") == Some(false) {
            MonoEncode::Plain
        } else {
            match name(switches, "MonoImageFilter") {
                Some("FlateEncode" | "RunLengthEncode" | "LZWEncode") => MonoEncode::Flate,
                _ => MonoEncode::Ccitt,
            }
        },
    };
    let reencode_dct = match flag(switches, "PassThroughJPEGImages") {
        None => Reencode::Off,
        Some(true) => Reencode::Masked,
        Some(false) => Reencode::All,
    };
    let reencode_jpx = flag(switches, "PassThroughJPXImages") == Some(false);
    let asked = |r: &ClassRule| r.downsample.is_some() || r.recompress != Recompress::Off;
    (asked(&color)
        || asked(&gray)
        || mono.downsample.is_some()
        || reencode_dct != Reencode::Off
        || reencode_jpx)
        .then(|| ImagePlan {
            color,
            gray,
            mono,
            reencode_dct,
            reencode_jpx,
            skip: Default::default(),
            keep_unconverted: keep_unconverted(switches),
        })
}

/// `-difPDFKeepUnconverted=true` (brief S1-263 P6-1): an object the document transforms cannot
/// convert is left as written, named in a warning; without it the object fails the run.
pub fn keep_unconverted(switches: &[Switch]) -> bool {
    flag(switches, &format!("{}KeepUnconverted", crate::PREFIX)) == Some(true)
}

/// The pipeline step: `ifpdf_downsample::run` by the plan of the keys; an error — its code
/// (`transform.*`), the text `<label>: <text> [places]` as [`super::transform_error`]
/// gives it (brief S1-263 P6-4). Its warnings go to `steps`: one `transform.image_kept` line per
/// distinct reason the step cannot convert (with `-difPDFKeepUnconverted`), the images as places,
/// and the notes of the `/SMask` reading, a line the colour step printed not again (P6-7).
pub fn run(
    doc: &mut Document,
    switches: &[Switch],
    label: &str,
    steps: &mut super::Steps,
) -> Result<(), CliError> {
    // The target is an integer: gs does not take `72.0` (rangecheck), while the parse gives it an
    // `int` (brief, 'Keys'; the `keys.rs` row itself rejects a fraction with a non-zero part).
    if let Some(s) = switches
        .iter()
        .find(|s| s.name.ends_with("ImageResolution") && matches!(s.value, Value::Real(_)))
    {
        return Err(CliError::new(
            "switch.unsupported",
            format!("{}: rangecheck: an integer is required", s.raw),
        ));
    }
    let Some(plan) = plan(switches) else {
        return Ok(());
    };
    let report = ifpdf_downsample::run(doc, &plan, &Limits::default()).map_err(|e| {
        let places: Vec<String> = e.places.iter().map(ToString::to_string).collect();
        CliError::new(
            e.code,
            format!("{label}: {}{}", e.text, super::places(&places)),
        )
    })?;
    let mut kept: Vec<(String, Vec<String>)> = Vec::new();
    for (target, reason) in report.kept.iter().filter(|(_, r)| r.refuses()) {
        let text = reason.to_string();
        let place = target.to_string();
        match kept.iter_mut().find(|(t, _)| *t == text) {
            Some((_, places)) => places.push(place),
            None => kept.push((text, vec![place])),
        }
    }
    for (text, places) in kept {
        steps.line(
            ifpdf_downsample::codes::IMAGE_KEPT,
            label,
            &format!("{text}; left as written{}", super::places(&places)),
        );
    }
    for (target, text) in &report.notes {
        let place = match target {
            Target::Object(id) => format!("obj {} {}", id.num, id.r#gen),
            other => other.to_string(),
        };
        steps.line_once("pdf.content", label, &format!("{text} [{place}]"));
    }
    Ok(())
}
