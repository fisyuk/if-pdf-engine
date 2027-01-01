//! Whether an input is drawn as in print on an RGB or gray device: the sign of a file for print
//! (D1), the switches (D4), and the lines the person gets (D5, D6). On a CMYK composite:
//! whether its spot inks are drawn as in print.

use ifpdf_content::compositor::{Overprint, overprint};

use super::condition;
use super::exec::{Opened, Report, reopened};
use super::parse::{Switch, Value};
use super::plan::Plan;
use super::raster::{free, last, resources};
use super::spot_overprint::{self, Reading, Sign};
use super::switches::{COMPOSITES, Kind, SIMULATED};
use crate::{CliError, PREFIX};

/// The device takes RGB or gray: a page is drawn in its colour space or as in print.
pub(super) fn additive(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Rgb | Kind::Gray | Kind::RgbDevice | Kind::GrayDevice
    )
}

/// The pages of the input are drawn in the colour space of the device.
pub(super) fn on_device(plan: &Plan, o: &Opened) -> bool {
    additive(plan.kind) && !o.simulated
}

/// Set [`Opened::simulated`] of every input with pages to draw, and give its line. By
/// `-d<PREFIX>Proof` where it is given; else on a device of [`SIMULATED`] or [`COMPOSITES`] by the
/// file.
pub(super) fn decide(
    plan: &Plan,
    opened: &mut [Opened],
    report: &mut Report,
) -> Result<(), CliError> {
    if COMPOSITES.contains(&plan.device.name) {
        return composites(plan, opened, report);
    }
    if !additive(plan.kind) {
        return Ok(());
    }
    let one_bit = !SIMULATED.contains(&plan.device.name);
    let off = super::keys::keys(&plan.switches).force.overprint_off;
    for (source, o) in plan.inputs.iter().zip(opened.iter_mut()) {
        if o.pages.is_empty() {
            continue;
        }
        let Some(doc) = &o.doc else { continue };
        if let Some(proof) = plan.proof {
            o.simulated = proof;
            continue;
        }
        let repairs = doc.repair_warnings().len();
        let why = if !one_bit && condition::for_print(doc) {
            Some("PDF/X".to_owned())
        } else {
            let found = match off {
                true => None,
                false => overprint(doc, &ifpdf_content::Limits::default()),
            };
            found.map(|found| shown(&found, one_bit))
        };
        // Pages that are not drawn were read too: their repairs are not of this run.
        if doc.repair_warnings().len() != repairs {
            o.doc = Some(reopened(plan, &source.keys, o)?);
        }
        let Some(why) = why else { continue };
        o.simulated = !one_bit;
        let text = match one_bit {
            true => format!("{why} is not applied on a 1-bit device; -d{PREFIX}Proof applies it"),
            false => format!(
                "drawn as in print: {why}; -d{PREFIX}Proof=false draws the colours of the device"
            ),
        };
        report
            .warnings
            .push(format!("Warning: pdf.by_standard: {}: {text}", o.label));
    }
    unread(plan, opened, report)
}

/// The keys by which DeviceCMYK or a process ink can reach the plates with other numbers. The one of
/// images is not here, since an image is never covering, and the device link is not, since it takes
/// the finished composite.
const CONVERT: [&str; 5] = [
    "OutputICCProfile",
    "DefaultCMYKProfile",
    "ProofProfile",
    "VectorICCProfile",
    "TextICCProfile",
];

/// [`decide`] on a CMYK composite: by the overprint of a spot ink on any page of the document,
/// selected or not, so that a tint looks the same on all its pages.
fn composites(plan: &Plan, opened: &mut [Opened], report: &mut Report) -> Result<(), CliError> {
    // The only value that reaches these devices: the spot inks stay on their alternate.
    if plan.proof.is_some() {
        return Ok(());
    }
    let force = super::keys::keys(&plan.switches).force;
    let black = ["BlackText", "BlackVector"]
        .iter()
        .any(|key| last(&plan.switches, key).is_some_and(|s| s.value == Value::Bool(true)));
    let threads = resources(plan).threads;
    for (source, o) in plan.inputs.iter().zip(opened.iter_mut()) {
        if o.pages.is_empty() {
            continue;
        }
        let Some(doc) = &o.doc else { continue };
        let repairs = doc.repair_warnings().len();
        let reading = Reading {
            keys: &source.keys,
            force,
            converted: black || CONVERT.iter().any(|key| !free(plan, key)),
            threads,
            cancel: &report.cancel,
            label: &o.label,
        };
        let found = spot_overprint::find(doc, &reading)?;
        // Pages that are not drawn were read too: their repairs are not of this run.
        if doc.repair_warnings().len() != repairs {
            o.doc = Some(reopened(plan, &source.keys, o)?);
        }
        let Some(Sign { page, limit }) = found else {
            continue;
        };
        o.simulated = true;
        let why = match limit {
            false => format!("overprint of a spot ink on page {page}"),
            true => format!("the content of page {page} is too much to look through"),
        };
        report.warnings.push(format!(
            "Warning: pdf.by_standard: {}: drawn as in print: {why}; -d{PREFIX}Proof=false draws \
             spot inks through their alternate colours",
            o.label
        ));
    }
    Ok(())
}

/// The sign in a line; on a 1-bit device it is what is not applied.
fn shown(found: &Overprint, one_bit: bool) -> String {
    let Overprint { page, limit, .. } = found;
    match (limit, one_bit) {
        (false, _) => format!("overprint on page {page}"),
        (true, false) => format!("the resources of page {page} are too many to look through"),
        (true, true) => {
            format!("the resources of page {page} are too many to look through; overprint")
        }
    }
}

/// The switches with no effect on an input drawn as in print (D5): one line a run, on the first
/// such input, an error in strict mode.
fn unread(plan: &Plan, opened: &[Opened], report: &mut Report) -> Result<(), CliError> {
    let Some(first) = opened.iter().find(|o| o.simulated) else {
        return Ok(());
    };
    let gray = last(&plan.switches, "DefaultGrayProfile").filter(|s| s.value.text().is_some());
    // With the explicit proof it is refused by its row.
    let to_k = last(&plan.switches, "DeviceGrayToK")
        .filter(|s| plan.proof.is_none() && s.value == Value::Bool(false));
    let given = |switch: Option<&Switch>| switch.map(|s| s.raw.clone());
    // The device path has no action for `-dDeviceGrayToK=false`: there is no K.
    let told = [
        (given(gray), "applies the switch"),
        (given(to_k), "draws the colours of the device"),
    ];
    for (raw, off) in told {
        let Some(raw) = raw else { continue };
        let text = format!(
            "{raw}: {}: DeviceGray is the black ink of a file drawn as in print; -d{PREFIX}Proof=false {off}",
            first.label
        );
        if plan.strict {
            return Err(CliError::new(
                "switch.ignored",
                format!("{text} (-d{PREFIX}Strict)"),
            ));
        }
        report
            .warnings
            .push(format!("Warning: switch.ignored: {text}"));
    }
    Ok(())
}
