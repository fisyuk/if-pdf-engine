//! The plan: the device, the output, the inputs with their keys, the keys by class, `-c`. The
//! order of checks is R10: the device → the keys and `-c` in line order; inputs and pages — at
//! execution.
//!

use super::devices::{self, Device, Family};
use super::exec::{is_safer, lifts_safer};
use super::output::{self, Output};
use super::parse::{Form, Input, Item, Switch, Value};
use super::ps;
use super::switches::{COMPOSITES, Class, Cond, INPUT_KEYS, Kind, classify};
use crate::pdfwrite::preset;
use crate::{CliError, PREFIX};

/// The input keys at the moment of the input (R2): they act on the inputs after them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputKeys {
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub list: Option<String>,
    /// Named boxes with `true`: a set, a repeat with `false` removes the key; the page box is
    /// chosen by `super::boxes`.
    pub boxes: Vec<String>,
    pub hide_annots: bool,
    pub screen: bool,
    /// `-dPreserveAnnots=false` before an input.
    pub flatten_annots: bool,
    pub no_user_unit: bool,
    /// `-dPDFSTOPONERROR` (any value, the `-s` form) is before an input.
    ///
    pub stop: bool,
    /// `--repair` anywhere in the line: acts on all inputs.
    pub repair: bool,
}

/// An input with keys.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub input: Input,
    pub keys: InputKeys,
}

/// A program of marks: the `-c` texts between two inputs that [`ps::is_program`] takes.
///
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    /// The arguments of its `-c` items, in line order.
    pub args: Vec<String>,
    /// The number of inputs before it: it runs right before input number `at` opens, or after all.
    pub at: usize,
    /// The switches before its last item, as `Plan::before` for an input.
    pub switches: Vec<Switch>,
}

/// The condition on a file and the key that set it; `from` is the first input it applies
/// to.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub cond: Cond,
    pub switch: Switch,
    pub from: usize,
}

/// The execution plan.
#[derive(Clone, Debug)]
pub struct Plan {
    pub device: &'static Device,
    pub kind: Kind,
    /// On an RGB or gray device, the last `-d<PREFIX>Proof` before the first input; `None`: the
    /// file decides.
    pub proof: Option<bool>,
    /// The output of the devices that need it (all except `nullpage`).
    pub output: Option<Output>,
    pub inputs: Vec<Source>,
    /// By input: the switches before it, in command-line order; a definition file reads
    /// its `systemdict` defines from them, every input its permitted paths.
    pub before: Vec<Vec<Switch>>,
    /// The programs of marks of `-c`, in line order, at most one per place between inputs.
    pub programs: Vec<Program>,
    /// `-dSAFER` with any value but `false` stands anywhere on the line: no input reads its
    /// own folder.
    pub safer: bool,
    pub checks: Vec<Check>,
    /// `-r` as an integer; without the key — by the device.
    pub ppi: u32,
    /// `-r` with a fraction or X ≠ Y: (X, Y); then `ppi` does not act.
    pub resolution: Option<[f64; 2]>,
    /// The canvas of the keys `-g`, `-dFIXEDMEDIA`, `-dPDFFitPage`, `-sPAPERSIZE` and the sizes
    /// — on every device but `pdfwrite`, which has `Page`. `nullpage` asks it only whether a page
    /// box without area stops the run ([`super::boxes::side`]).
    ///
    pub media: ifpdf_separate::Media,
    /// The start size in pt, on every device: the size a page with no `/MediaBox` as gs reads
    /// it takes when it opens an input's run; the canvas of `media` has the same sides
    /// ([`Canvas::size`]).
    pub start: [f64; 2],
    /// Profile keys [`PROFILE_KEYS`] and, on CMYK, [`COLOR_PROFILE_KEYS`]: (key name, the key as in
    /// the line, path), the last value of each key before the first input, once. The file is
    /// checked before the inputs on any device, also on `nullpage` (Table G).
    ///
    pub profiles: Vec<(String, String, String)>,
    pub draft: bool,
    pub strict: bool,
    /// `Warning: …` in order.
    pub warnings: Vec<String>,
    /// All keys in line order: `pdfwrite` takes the write parameters and the steps of
    /// `plan::apply` from them.
    pub switches: Vec<Switch>,
    /// The translation of every page from `-c "<</PageOffset [x y]>> setpagedevice"`: [x, −y] pt
    /// for [`ifpdf_render::Options::translate`], on the canvas of `media`.
    ///
    pub translate: Option<[f64; 2]>,
    /// `-s<PREFIX>Omitted=<file>`: the file of the records of what each drawn page leaves out
    /// (JSON Lines, one line per page).
    pub omitted: Option<String>,
}

/// The devices whose output is 1 bit: `PageOffset` is refused there.
const ONE_BIT: [&str; 6] = [
    "tiffsep1",
    "tiffscaled",
    "tiffscaled4",
    "pbmraw",
    "pngmono",
    "pngmonod",
];

/// Profile keys (R5): an ICC file.
pub const PROFILE_KEYS: [&str; 4] = [
    "DefaultGrayProfile",
    "DefaultRGBProfile",
    "DefaultCMYKProfile",
    "OutputICCProfile",
];

/// Profile keys of the render keys: the output profile of an object kind, the proof profile
/// and the device link. Checked as [`PROFILE_KEYS`], on the CMYK devices only: the other
/// families refuse the keys or take no action.
pub const COLOR_PROFILE_KEYS: [&str; 5] = [
    "VectorICCProfile",
    "TextICCProfile",
    "ImageICCProfile",
    "ProofProfile",
    "DeviceLinkProfile",
];

/// Build the plan. `gs_device` is `GS_DEVICE` (the gs environment, always read).
pub fn plan(items: &[Item], gs_device: Option<&str>) -> Result<Plan, CliError> {
    let (device, proof) = device(items, gs_device)?;
    let kind = match device.family {
        Family::Cmyk => Kind::Cmyk,
        Family::Rgb if proof == Some(true) => Kind::Rgb,
        Family::Gray if proof == Some(true) => Kind::Gray,
        Family::Rgb => Kind::RgbDevice,
        Family::Gray => Kind::GrayDevice,
        Family::Null => Kind::Null,
        Family::Pdfwrite => Kind::Pdfwrite,
        Family::Text => Kind::Text,
        Family::Bbox => Kind::Bbox,
    };
    let own = |name: &str| {
        items.iter().any(|i| {
            matches!(i, Item::Switch(s) if s.name.strip_prefix(PREFIX) == Some(name)
                && s.value == Value::Bool(true))
        })
    };
    let mut plan = Plan {
        device,
        kind,
        proof,
        output: None,
        inputs: Vec::new(),
        before: Vec::new(),
        programs: Vec::new(),
        safer: items
            .iter()
            .any(|i| matches!(i, Item::Switch(s) if is_safer(s))),
        checks: Vec::new(),
        ppi: device.ppi,
        resolution: None,
        media: ifpdf_separate::Media::Page,
        start: LETTER,
        profiles: Vec::new(),
        draft: own("Draft"),
        strict: own("Strict"),
        warnings: Vec::new(),
        switches: Vec::new(),
        translate: None,
        omitted: items.iter().rev().find_map(|i| match i {
            Item::Switch(s)
                if s.form == Form::S && s.name.strip_prefix(PREFIX) == Some("Omitted") =>
            {
                match &s.value {
                    Value::Str(v) | Value::Name(v) => Some(v.clone()),
                    _ => None,
                }
            }
            _ => None,
        }),
    };
    let mut keys = InputKeys {
        repair: items
            .iter()
            .any(|i| matches!(i, Item::Switch(s) if s.form == Form::Repair)),
        ..InputKeys::default()
    };
    let mut ignored: Vec<String> = Vec::new();
    let mut raw_output = None;
    let mut canvas = Canvas::default();
    // A non-input key after the first input has no effect, as in gs (measurement A, 'P6, brief
    // author'): the last value is looked up before the first input.
    let first_input = items
        .iter()
        .position(|i| matches!(i, Item::Input(_)))
        .unwrap_or(items.len());
    let before = &items[..first_input];
    // `-dNOSAFER` or `-dDELAYSAFER` with any value before the first input lift the refusal of `**`
    // in the output name, after an input they do not, `-dSAFER` does not bring it back (measurement
    // D3).
    let safer = !before
        .iter()
        .any(|i| matches!(i, Item::Switch(s) if lifts_safer(s)));
    // `PageOffset` of `-c`, found before the switches, which it may follow; a `-c` refusal stays
    // in line order (below).
    let offsets: Vec<(usize, [f64; 2])> = items
        .iter()
        .enumerate()
        .filter_map(|(at, item)| match item {
            Item::PostScript(tokens) => Some((at, tokens)),
            _ => None,
        })
        .flat_map(|(at, tokens)| {
            ps::classify(tokens)
                .unwrap_or_default()
                .into_iter()
                .map(move |offset| (at, offset))
        })
        .collect();
    let mut seen: Vec<Switch> = Vec::new();
    for (place, item) in items.iter().enumerate() {
        let switch = match item {
            Item::Input(input) => {
                // `-dPDFSETTINGS`: what the set stands for is weaker than every explicit switch,
                // and a definition file does not see it (`plan.before`).
                if plan.inputs.is_empty() && kind == Kind::Pdfwrite {
                    let notes = preset::notes(&plan.switches, plan.strict)?;
                    plan.warnings.extend(notes);
                    plan.switches.splice(0..0, preset::weaker(&plan.switches));
                }
                plan.inputs.push(Source {
                    input: input.clone(),
                    keys: keys.clone(),
                });
                plan.before.push(seen.clone());
                continue;
            }
            Item::PostScript(tokens) => {
                // A text without action keeps its place and is no part of a program.
                //
                let Err(refusal) = ps::classify(tokens) else {
                    continue;
                };
                let at = plan.inputs.len();
                if let Some(program) = plan.programs.last_mut().filter(|p| p.at == at) {
                    program.args.extend(tokens.iter().cloned());
                    program.switches = seen.clone();
                    continue;
                }
                let program = items[place..]
                    .iter()
                    .take_while(|item| !matches!(item, Item::Input(_)))
                    .filter_map(|item| match item {
                        Item::PostScript(tokens) if ps::classify(tokens).is_err() => Some(tokens),
                        _ => None,
                    })
                    .flatten();
                if !ps::is_program(program)? {
                    return Err(refusal);
                }
                plan.programs.push(Program {
                    args: tokens.clone(),
                    at,
                    switches: seen.clone(),
                });
                continue;
            }
            Item::Switch(switch) => switch,
        };
        seen.push(switch.clone());
        let decision = classify(switch, kind, device.name);
        let input_key = INPUT_KEYS.contains(&switch.name.as_str());
        let acts =
            matches!(decision.class, Class::Supported | Class::Refused) || decision.cond.is_some();
        // `--repair` applies to all inputs, wherever it stands, and so does `-dSAFER`.
        //
        let anywhere = input_key
            || switch.form == Form::Repair
            || (switch.form == Form::D && switch.name == "SAFER");
        // Own keys as before, except `-d<PREFIX>Proof`: the proof device is not turned on after an
        // input, like `-sDEVICE`.
        let own = switch
            .name
            .strip_prefix(PREFIX)
            .is_some_and(|name| name != "Proof");
        // A device key after the first input is not applied, as in gs (measurement A): a
        // `switch.ignored` warning once per name, with `-d<PREFIX>Strict` an error; it does not
        // reach the write parameters. Input keys, `--repair` and own keys as before.
        if !plan.inputs.is_empty() && !anywhere && !own {
            let colour = kind == Kind::Pdfwrite
                && crate::pdfwrite::plan::late_colour(&plan.switches, switch);
            if acts || decision.class != Class::NoAction || colour {
                if plan.strict {
                    return Err(CliError::new(
                        "switch.ignored",
                        format!(
                            "{}: not applied after the first input (-d{PREFIX}Strict)",
                            switch.raw
                        ),
                    ));
                }
                if !ignored.contains(&switch.name) {
                    ignored.push(switch.name.clone());
                    plan.warnings
                        .push(format!("Warning: switch.ignored: {}", switch.raw));
                }
            }
            continue;
        }
        plan.switches.push(switch.clone());
        // A key that lifts the file access control wins over `-dSAFER`, never in silence.
        if !safer && is_safer(switch) {
            if plan.strict {
                return Err(CliError::new(
                    "switch.ignored",
                    format!(
                        "{}: not applied (-dNOSAFER or -dDELAYSAFER before the first input; \
                         -d{PREFIX}Strict)",
                        switch.raw
                    ),
                ));
            }
            if !ignored.contains(&switch.name) {
                ignored.push(switch.name.clone());
                plan.warnings
                    .push(format!("Warning: switch.ignored: {}", switch.raw));
            }
        }
        match decision.class {
            Class::Refused => {
                return Err(CliError::new(
                    "switch.unsupported",
                    format!("{}: {}", switch.raw, decision.hint),
                ));
            }
            // 'Not ready' of `pdfwrite` — by the owner of the row.
            Class::NotReady if kind == Kind::Pdfwrite => {
                crate::pdfwrite::plan::check(std::slice::from_ref(switch))?;
            }
            Class::NotReady => {
                return Err(CliError::new(
                    "switch.not_ready",
                    format!("{}: {}", switch.raw, decision.hint),
                ));
            }
            Class::Ignored if plan.strict => {
                return Err(CliError::new(
                    "switch.ignored",
                    format!(
                        "{}: not applied ({}; -d{PREFIX}Strict)",
                        switch.raw, decision.hint
                    ),
                ));
            }
            Class::Ignored => {
                if !ignored.contains(&switch.name) {
                    ignored.push(switch.name.clone());
                    plan.warnings
                        .push(format!("Warning: switch.ignored: {}", switch.raw));
                }
            }
            Class::Supported | Class::NoAction => {}
        }
        // The last value of the named key before the first input applies, as in gs.
        //
        if let Some((name, value)) = decision.with
            && before
                .iter()
                .rev()
                .find_map(|i| match i {
                    Item::Switch(s) if s.name == name => Some(s),
                    _ => None,
                })
                .is_none_or(|s| s.value.text() != Some(value))
        {
            return Err(CliError::new(
                "switch.unsupported",
                format!("{}: {}", switch.raw, decision.hint),
            ));
        }
        if let Some(cond) = decision.cond {
            plan.checks.push(Check {
                cond,
                switch: switch.clone(),
                from: plan.inputs.len(),
            });
        }
        if input_key {
            input_keys(&mut keys, switch)?;
            if switch.name == "FirstPage" && switch.value.int().is_some_and(|n| n < 1) {
                plan.warnings.push(format!(
                    "Warning: pages.first: {}: page numbers start at 1; from page 1",
                    switch.raw
                ));
            }
        }
        match (switch.name.as_str(), &switch.value) {
            // The output template and stdout for a rewinding file are at the place of `-o`
            // (R10).
            ("OutputFile", v) => {
                raw_output = v.text().map(str::to_owned);
                if !matches!(kind, Kind::Null | Kind::Bbox)
                    && let Some(raw) = &raw_output
                {
                    output_of(raw, device, kind, safer)?;
                }
            }
            (name, v)
                if PROFILE_KEYS.contains(&name)
                    || (kind == Kind::Cmyk && COLOR_PROFILE_KEYS.contains(&name)) =>
            {
                // Only the last switch of the name before the first input is opened and checked,
                // as in gs; an earlier one is dropped silently.
                plan.profiles.retain(|(key, _, _)| key != name);
                if let Some(path) = v.text() {
                    plan.profiles
                        .push((switch.name.clone(), switch.raw.clone(), path.to_owned()));
                }
            }
            ("r", Value::Res(x, y)) if decision.class == Class::Supported => {
                if x == y && x.fract() == 0.0 {
                    plan.ppi = *x as u32;
                    plan.resolution = None;
                } else {
                    plan.resolution = Some([*x, *y]);
                }
            }
            // The size keys before the first input: the canvas on CMYK and `txtwrite`, the start
            // size on every device.
            _ if plan.inputs.is_empty() => canvas.take(switch),
            _ => {}
        }
    }
    let axes = plan.resolution.unwrap_or([f64::from(plan.ppi); 2]);
    plan.start = canvas.size(axes);
    // The canvas on every device but `pdfwrite`.
    if matches!(
        kind,
        Kind::Null
            | Kind::Cmyk
            | Kind::Text
            | Kind::Bbox
            | Kind::Rgb
            | Kind::Gray
            | Kind::RgbDevice
            | Kind::GrayDevice
    ) {
        plan.media = canvas.media(axes);
    }
    // Route (B) of `PageOffset`: the page translated on the plan's own canvas.
    //
    if !offsets.is_empty() {
        plan.translate = Some(page_offset(&offsets, first_input, &plan, &canvas)?);
    }
    // `bbox` makes no file: an output name is taken and not used, as in gs.
    if !matches!(kind, Kind::Null | Kind::Bbox) {
        let raw = raw_output.ok_or_else(|| {
            CliError::new(
                "output.none",
                format!(
                    "device {} needs an output file: -o <file> or -sOutputFile=<file>",
                    device.name
                ),
            )
        })?;
        plan.output = Some(output_of(&raw, device, kind, safer)?);
    }
    // `pdfwrite` without inputs is `pages.none` at execution (R8).
    if plan.inputs.is_empty() && kind != Kind::Pdfwrite {
        plan.warnings
            .push("Warning: input.none: no input files".into());
    }
    Ok(plan)
}

/// The translation of `PageOffset` [x y]: [x, −y] pt, y > 0 moving the page down, after its
/// refusals, each `postscript.setpagedevice`: a second fragment, one after the first input, a
/// device that is not a contone raster, `-dDownScaleFactor` above 1, `-dPDFFitPage`.
///
fn page_offset(
    offsets: &[(usize, [f64; 2])],
    first_input: usize,
    plan: &Plan,
    canvas: &Canvas,
) -> Result<[f64; 2], CliError> {
    let refuse = |what: String| CliError::new("postscript.setpagedevice", format!("-c: {what}"));
    let [(at, [x, y])] = offsets else {
        return Err(refuse(
            "PageOffset is given more than once; one fragment is accepted".into(),
        ));
    };
    if *at > first_input {
        return Err(refuse(
            "PageOffset after the first input; it must come before it".into(),
        ));
    }
    let name = plan.device.name;
    if !matches!(
        plan.kind,
        Kind::Cmyk | Kind::Rgb | Kind::Gray | Kind::RgbDevice | Kind::GrayDevice
    ) || ONE_BIT.contains(&name)
        || matches!(name, "inkcov" | "ink_cov")
    {
        return Err(refuse(format!(
            "PageOffset on device {name}: only the contone raster devices take it"
        )));
    }
    let downscale = plan
        .switches
        .iter()
        .rev()
        .find(|s| s.name == "DownScaleFactor")
        .and_then(|s| s.value.int());
    if downscale.is_some_and(|n| n > 1) {
        return Err(refuse(
            "PageOffset with -dDownScaleFactor above 1: a translated page is not downscaled".into(),
        ));
    }
    if canvas.fit {
        return Err(refuse(
            "PageOffset with -dPDFFitPage or -dFitPage: a translated page is not fitted".into(),
        ));
    }
    Ok([*x, -*y])
}

/// Canvas keys in line order.
///
#[derive(Clone, Copy, Debug, Default)]
struct Canvas {
    /// `-dFIXEDMEDIA` or `-g` — any value.
    fixed: bool,
    /// `-dPDFFitPage`, `-dFitPage` — any value; takes precedence over `fixed`.
    fit: bool,
    /// A size key is present: without pinning — `Paper`.
    sized: bool,
    /// Per axis: `-g` and `-dDEVICEWIDTH` (`-dDEVICEHEIGHT`) in pixels — the last in the line.
    pixels: [Option<f64>; 2],
    /// Per axis: `-dDEVICEWIDTHPOINTS` (`-dDEVICEHEIGHTPOINTS`) in pt — takes precedence over
    /// pixels in any order.
    points: [Option<f64>; 2],
    /// `-sPAPERSIZE`, the last; an unknown name is Letter (`switch.ignored`).
    paper: Option<[f64; 2]>,
}

/// The default gs medium is Letter (measurement).
const LETTER: [f64; 2] = [612.0, 792.0];

impl Canvas {
    fn take(&mut self, switch: &Switch) {
        let number = match &switch.value {
            Value::Int(n) => Some(*n as f64),
            Value::Real(r) => Some(*r),
            _ => None,
        };
        match (switch.name.as_str(), &switch.value) {
            ("g", Value::Size(w, h)) => {
                self.fixed = true;
                self.sized = true;
                self.pixels = [Some(f64::from(*w)), Some(f64::from(*h))];
            }
            ("FIXEDMEDIA", _) => self.fixed = true,
            ("PDFFitPage" | "FitPage", _) => self.fit = true,
            ("PAPERSIZE", v) => {
                self.sized = true;
                self.paper = v.text().and_then(super::paper::size);
            }
            (name @ ("DEVICEWIDTH" | "DEVICEHEIGHT"), _) => {
                self.sized = true;
                self.pixels[usize::from(name == "DEVICEHEIGHT")] = number;
            }
            (name @ ("DEVICEWIDTHPOINTS" | "DEVICEHEIGHTPOINTS"), _) => {
                self.sized = true;
                self.points[usize::from(name == "DEVICEHEIGHTPOINTS")] = number;
            }
            _ => {}
        }
    }

    /// The size at resolution `axes`: per axis the POINTS key, then pixels · 72 / r, then Letter's
    /// side; `-sPAPERSIZE` only when none of these keys is given, on either axis, in any order
    /// (`s1122_start`, `s1122_keys`).
    fn size(&self, axes: [f64; 2]) -> [f64; 2] {
        let keyed = self.points.iter().chain(&self.pixels).any(Option::is_some);
        let paper = self.paper.filter(|_| !keyed).unwrap_or(LETTER);
        let side = |i: usize| {
            self.points[i]
                .or(self.pixels[i].map(|p| p * 72.0 / axes[i]))
                .unwrap_or(paper[i])
        };
        [side(0), side(1)]
    }

    /// The canvas at resolution `axes`, of the sides of [`Canvas::size`].
    fn media(&self, axes: [f64; 2]) -> ifpdf_separate::Media {
        use ifpdf_separate::Media;
        let [width, height] = self.size(axes);
        if self.fit {
            Media::Fit { width, height }
        } else if self.fixed {
            Media::Fixed { width, height }
        } else if self.sized {
            Media::Paper { width, height }
        } else {
            Media::Page
        }
    }
}

/// Output by name: template (`output::parse`), stdout of a rewinding device and `**` unless
/// `-dNOSAFER` or `-dDELAYSAFER` lifts its refusal (`output::stars`).
fn output_of(raw: &str, device: &Device, kind: Kind, safer: bool) -> Result<Output, CliError> {
    let out = output::parse(raw)?;
    if let Output::File(t) = &out
        && safer
        && output::stars(t, kind == Kind::Pdfwrite)
    {
        return Err(CliError::new(
            "output.name",
            format!(
                "{raw}: refused without -dNOSAFER or -dDELAYSAFER before the first input: two * in \
                 a row once the page number is replaced by *"
            ),
        ));
    }
    if out == Output::Stdout && device.seekable {
        return Err(CliError::new(
            "output.stdout",
            format!(
                "device {} writes a seekable file and cannot write to stdout",
                device.name
            ),
        ));
    }
    Ok(out)
}

/// The device (R2, R3): `-dNODISPLAY` is stronger than `-sDEVICE` (`Use.html`; measurement P1,
/// Table E); of several `-sDEVICE` before the first input the last (§1, §2 E); else `GS_DEVICE`.
/// The proof — with `-d<PREFIX>Proof` before the first input; after an input the key does not turn
/// it on, like `-sDEVICE`; the last one wins. `None`: no such key, or a device without a proof,
/// except `false` on the CMYK composites.
fn device(
    items: &[Item],
    gs_device: Option<&str>,
) -> Result<(&'static Device, Option<bool>), CliError> {
    let mut name = None;
    let mut null = false;
    let mut late = false;
    let mut proof = None;
    let mut before = true;
    for item in items {
        match item {
            Item::Input(_) => before = false,
            Item::Switch(s) if s.name == "DEVICE" => {
                if before {
                    name = s.value.text().map(str::to_owned);
                } else {
                    late = true;
                }
            }
            Item::Switch(s) if s.name == "NODISPLAY" && s.value == Value::Bool(true) && before => {
                null = true;
            }
            Item::Switch(s) if before && s.name.strip_prefix(PREFIX) == Some("Proof") => {
                if let Value::Bool(on) = s.value {
                    proof = Some(on);
                }
            }
            _ => {}
        }
    }
    let device = if null {
        devices::null()
    } else if let Some(name) = name.as_deref().or(gs_device) {
        devices::find(name)?
    } else {
        let note = if late {
            " (-sDEVICE after the first input is not applied)"
        } else {
            ""
        };
        return Err(CliError::new(
            "device.none",
            format!("no device given{note}; supported: {}", devices::supported()),
        ));
    };
    devices::ready(device)?;
    let off = COMPOSITES.contains(&device.name);
    Ok((device, proof.filter(|on| device.proof || off && !on)))
}

/// Record an input key. `FirstPage` below 1 — from the first page, `LastPage` below 1 — no
/// pages (`pages::select`): as gs when `FirstPage` comes after `LastPage`
/// (Table G; the help is silent on numbers below 1).
fn input_keys(keys: &mut InputKeys, switch: &Switch) -> Result<(), CliError> {
    let bad = || {
        CliError::new(
            "switch.value",
            format!("{}: a page number is expected", switch.raw),
        )
    };
    let on = switch.value == Value::Bool(true);
    match switch.name.as_str() {
        "FirstPage" | "LastPage" => {
            let n = switch.value.int().ok_or_else(bad)?;
            if switch.name == "FirstPage" {
                keys.first = Some(n);
            } else {
                keys.last = Some(n);
            }
        }
        "PageList" => {
            keys.list = match &switch.value {
                Value::Int(n) => Some(n.to_string()),
                v => v.text().map(str::to_owned),
            }
        }
        "ShowAnnots" => keys.hide_annots = !on,
        "Printed" => keys.screen = !on,
        "PreserveAnnots" => keys.flatten_annots = !on,
        // An input key for the sake of position (R6): it has no value.
        "ShowAcroForm" => {}
        "NoUserUnit" => keys.no_user_unit = on,
        "PDFSTOPONERROR" => keys.stop = true,
        name => {
            keys.boxes.retain(|b| b != name);
            if on {
                keys.boxes.push(name.to_owned());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::parse::parse;
    use super::plan;

    /// On the fixed canvas `-sPAPERSIZE` is ignored beside a POINTS key; the other axis is
    /// Letter's (`s1122_start` `gscfw`: 300 × 792).
    #[test]
    fn paper_size_is_ignored_beside_a_size_key_on_the_canvas() {
        let line = "-sDEVICE=tiff32nc -dFIXEDMEDIA -sPAPERSIZE=a4 -dDEVICEWIDTHPOINTS=300 -o Out.tif In.pdf";
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        let items = parse(&args, &mut |_| Err(String::new())).expect("the line parses");
        let plan = plan(&items, None).expect("the plan builds");
        assert_eq!(
            plan.media,
            ifpdf_separate::Media::Fixed {
                width: 300.0,
                height: 792.0
            }
        );
    }
}
