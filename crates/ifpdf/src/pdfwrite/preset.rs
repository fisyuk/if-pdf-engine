//! The `-dPDFSETTINGS` sets: the one table of what each asks for against `/default`,
//! and what of it reaches the pipeline.
//!
//! The values are measured on gs 10.08.0. No set and `/default` are the same. Colour, version,
//! device settings and page rotation enter as switches weaker than every explicit one ([`weaker`]);
//! images and embedding read the set ([`of`]). What a set asks for and the engine does not do is
//! named in a `switch.ignored` note.

use ifpdf_downsample::{Dct, Kind, Recompress, Reencode, Subsampling};

use super::plan::{one_resolution, pdfa_keys};
use crate::gs::parse::{Form, Switch, Value};
use crate::{CliError, PREFIX};

/// The JPEG image dictionary, the same in every set: what `-dAutoFilter*Images=false` takes.
pub const IMAGE_DICT: Dct = dct(90, Subsampling::S420);

const fn dct(scale: u16, sampling: Subsampling) -> Dct {
    Dct {
        scale,
        sampling,
        transform: None,
    }
}

/// A set. Pairs and triples are by image class: colour, gray and mono.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    /// The value of `ColorConversionStrategy`.
    pub strategy: Option<&'static str>,
    /// The value of `CompatibilityLevel`.
    pub level: Option<f64>,
    pub downsample: bool,
    pub kind: [Kind; 2],
    /// ppi.
    pub target: [f64; 3],
    /// The JPEG dictionary of the filter choice (`-dAutoFilter*Images=true`).
    pub dct: Dct,
    /// Lossless images that are not downsampled.
    pub recompress: Recompress,
    pub reencode: Reencode,
    /// No font is left unembedded for its name.
    pub embed: bool,
    /// All pages turn by the majority of the text (`AutoRotatePages=/All`).
    turns: bool,
    /// Note N2: gs tags Device colour with ICC profiles.
    tags: bool,
    /// Overprint, black generation and undercolour removal leave the graphics states.
    removes: bool,
}

const DEFAULT: Preset = Preset {
    name: "default",
    strategy: None,
    level: None,
    downsample: false,
    kind: [Kind::Bicubic, Kind::Subsample],
    target: [150.0, 150.0, 300.0],
    dct: IMAGE_DICT,
    recompress: Recompress::Off,
    reencode: Reencode::Off,
    embed: false,
    turns: false,
    tags: false,
    removes: false,
};

const SCREEN: Preset = Preset {
    name: "screen",
    strategy: Some("RGB"),
    level: Some(1.5),
    downsample: true,
    kind: [Kind::Average, Kind::Average],
    target: [72.0, 72.0, 300.0],
    dct: dct(76, Subsampling::S420),
    recompress: Recompress::Auto,
    reencode: Reencode::Masked,
    embed: false,
    turns: false,
    tags: false,
    removes: true,
};

const PRINTER: Preset = Preset {
    name: "printer",
    strategy: None,
    level: None,
    target: [300.0, 300.0, 1200.0],
    dct: dct(40, Subsampling::S444),
    embed: true,
    tags: true,
    removes: false,
    ..SCREEN
};

const SETS: [Preset; 5] = [
    DEFAULT,
    SCREEN,
    Preset {
        name: "ebook",
        target: [150.0, 150.0, 300.0],
        turns: true,
        ..SCREEN
    },
    PRINTER,
    Preset {
        name: "prepress",
        kind: [Kind::Bicubic, Kind::Bicubic],
        dct: dct(15, Subsampling::S444),
        tags: false,
        ..PRINTER
    },
];

/// The switch that names the set: of several the last, whole.
fn asked(switches: &[Switch]) -> Option<&Switch> {
    switches.iter().rev().find(|s| s.name == "PDFSETTINGS")
}

/// The set of the switches; without the key `/default`.
pub fn of(switches: &[Switch]) -> &'static Preset {
    let name = asked(switches).and_then(|s| s.value.text());
    SETS.iter()
        .find(|set| Some(set.name) == name)
        .unwrap_or(&SETS[0])
}

/// The switches the set stands for, to go in front of the explicit ones: every reader takes the
/// last value, so an explicit switch wins in any order. `raw` is the text of the set's switch. A
/// PDF/A part sets the version over the set, as in gs.
pub fn weaker(switches: &[Switch]) -> Vec<Switch> {
    let (Some(asked), set) = (asked(switches), of(switches)) else {
        return Vec::new();
    };
    let strategy = set
        .strategy
        .map(|name| ("ColorConversionStrategy", Value::Name(name.to_owned())));
    let level = set
        .level
        .filter(|_| pdfa_keys(switches).is_none())
        .map(|level| ("CompatibilityLevel", Value::Real(level)));
    let overprint = ("PreserveOverprintSettings", Value::Bool(false));
    let black = ("UCRandBGInfo", Value::Name("Remove".to_owned()));
    let turn = ("AutoRotatePages", Value::Name("All".to_owned()));
    strategy
        .into_iter()
        .chain(level)
        .chain(set.removes.then_some(overprint))
        .chain(set.removes.then_some(black))
        .chain(set.turns.then_some(turn))
        .map(|(name, value)| Switch {
            raw: asked.raw.clone(),
            name: name.to_owned(),
            value,
            form: Form::D,
        })
        .collect()
}

/// The set's switch, when the version that acts is the set's and not an explicit
/// `-dCompatibilityLevel`: the `raw` of a [`weaker`] switch does not hold its name.
pub fn level(switches: &[Switch]) -> Option<&Switch> {
    let acts = switches
        .iter()
        .rev()
        .find(|s| s.name == "CompatibilityLevel")?;
    (!acts.raw.contains(&acts.name)).then_some(acts)
}

/// Note N2, `/printer`.
const TAGS: &str = "colours stay in their own spaces; the set asks to tag them with ICC profiles; \
     -sColorConversionStrategy=LeaveColorUnchanged asks for that";

/// A line about a part of the set `switch` names that is left out; an error with
/// `-d<PREFIX>Strict`.
pub fn note(switch: &Switch, text: &str, strict: bool) -> Result<String, CliError> {
    if strict {
        return Err(CliError::new(
            "switch.ignored",
            format!("{}: {text} (-d{PREFIX}Strict)", switch.raw),
        ));
    }
    Ok(format!("Warning: switch.ignored: {}: {text}", switch.raw))
}

/// What the switches alone decide before an input is read: the refusal of a key beside another
/// ([`one_resolution`]) and note N2, which an explicit key for the part silences.
pub fn notes(switches: &[Switch], strict: bool) -> Result<Vec<String>, CliError> {
    one_resolution(switches)?;
    let named = |name: &str| switches.iter().any(|s| s.name == name);
    match asked(switches) {
        Some(asked) if of(switches).tags && !named("ColorConversionStrategy") => {
            Ok(vec![note(asked, TAGS, strict)?])
        }
        _ => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_downsample::{ClassEncode, ClassRule, Downsample, MonoDownsample};

    use super::*;
    use crate::gs::parse::{Item, parse};
    use crate::pdfwrite::plan::images;

    /// The switches of the line as the plan holds them: the set's in front.
    fn switches(line: &str) -> Vec<Switch> {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        let own: Vec<Switch> = parse(&args, &mut |_| Err(String::new()))
            .expect("switches")
            .into_iter()
            .filter_map(|item| match item {
                Item::Switch(s) => Some(s),
                _ => None,
            })
            .collect();
        let mut all = weaker(&own);
        all.extend(own);
        all
    }

    fn last<'s>(switches: &'s [Switch], name: &str) -> Option<&'s Value> {
        switches
            .iter()
            .rev()
            .find(|s| s.name == name)
            .map(|s| &s.value)
    }

    fn strategy(line: &str) -> Option<String> {
        last(&switches(line), "ColorConversionStrategy")
            .and_then(Value::text)
            .map(str::to_owned)
    }

    fn version(line: &str) -> Option<Value> {
        last(&switches(line), "CompatibilityLevel").cloned()
    }

    fn color(line: &str) -> ClassRule {
        images::plan(&switches(line)).expect("an image plan").color
    }

    const V15: Option<Value> = Some(Value::Real(1.5));

    /// Catches a wrong cell, the level kept under PDF/A or lost at `-dPDFA=0`.
    ///
    #[test]
    fn sets_by_the_table() {
        use Kind::{Average, Bicubic};
        use Subsampling::{S420, S444};
        type Images = (Kind, f64, f64, u16, Subsampling);
        type Row = (
            &'static str,
            Option<&'static str>,
            Option<Value>,
            Images,
            bool,
        );
        let rows: [Row; 4] = [
            (
                "screen",
                Some("RGB"),
                V15,
                (Average, 72.0, 300.0, 76, S420),
                false,
            ),
            (
                "ebook",
                Some("RGB"),
                V15,
                (Average, 150.0, 300.0, 76, S420),
                false,
            ),
            (
                "printer",
                None,
                None,
                (Average, 300.0, 1200.0, 40, S444),
                true,
            ),
            (
                "prepress",
                None,
                None,
                (Bicubic, 300.0, 1200.0, 15, S444),
                true,
            ),
        ];
        for (name, colour, level, (kind, target, mono, scale, sampling), embeds) in rows {
            let line = format!("-dPDFSETTINGS=/{name}");
            assert_eq!(strategy(&line).as_deref(), colour, "{name}");
            assert_eq!(version(&line), level, "{name}");
            let class = ClassRule {
                downsample: Some(Downsample {
                    target,
                    threshold: 1.5,
                    kind,
                }),
                encode: ClassEncode::Auto(Dct {
                    scale,
                    sampling,
                    transform: None,
                }),
                depth: None,
                recompress: Recompress::Auto,
            };
            let plan = images::plan(&switches(&line)).expect("an image plan");
            assert_eq!((plan.color, plan.gray), (class.clone(), class), "{name}");
            assert_eq!(
                plan.mono.downsample,
                Some(MonoDownsample {
                    target: mono,
                    threshold: 1.5
                }),
                "{name}"
            );
            assert_eq!(plan.reencode_dct, Reencode::Masked, "{name}");
            assert_eq!(of(&switches(&line)).embed, embeds, "{name}");
        }
        for line in ["", "-dPDFSETTINGS=/default"] {
            let given = switches(line);
            assert_eq!((strategy(line), version(line)), (None, None), "{line}");
            assert!(images::plan(&given).is_none(), "{line}");
            assert!(!of(&given).embed, "{line}");
        }
        // What leaves the graphics states and the turn of the pages, beside a part of PDF/A and
        // PDF/X too.
        for (name, removes, turns) in [
            ("screen", true, false),
            ("ebook", true, true),
            ("printer", false, false),
            ("prepress", false, false),
        ] {
            for part in ["", "-dPDFA=2", "-dPDFX=4"] {
                let given = switches(&format!("-dPDFSETTINGS=/{name} {part}"));
                let name_of = |key: &str| last(&given, key).and_then(Value::text);
                assert_eq!(
                    (
                        last(&given, "PreserveOverprintSettings"),
                        name_of("UCRandBGInfo"),
                        name_of("AutoRotatePages"),
                    ),
                    (
                        removes.then_some(&Value::Bool(false)),
                        removes.then_some("Remove"),
                        turns.then_some("All"),
                    ),
                    "{name} {part}"
                );
            }
        }
        assert_eq!(version("-dPDFSETTINGS=/ebook -dPDFA=2"), None);
        assert_eq!(version("-dPDFSETTINGS=/ebook -dPDFA=0"), V15);
    }

    /// T2: an explicit switch wins over the set in any order, for each reader of the switches; of
    /// two sets the last acts, whole. Catches the set's switches put behind, a reader that prefers
    /// the set, an explicit `-dAutoFilter*Images=true` that brings back the JPEG of no set.
    #[test]
    fn explicit_switch_wins() {
        let set = "-dPDFSETTINGS=/screen";
        let both = |key: &str| [format!("{key} {set}"), format!("{set} {key}")];
        for line in both("-sColorConversionStrategy=Gray") {
            assert_eq!(strategy(&line).as_deref(), Some("Gray"), "{line}");
        }
        for line in both("-dCompatibilityLevel=1.4") {
            assert_eq!(version(&line), Some(Value::Real(1.4)), "{line}");
        }
        for line in both("-dColorImageResolution=100") {
            let target = color(&line).downsample.map(|d| d.target);
            assert_eq!(target, Some(100.0), "{line}");
        }
        for line in both("-dAutoFilterColorImages=false") {
            let encode = ClassEncode::Dct(Dct {
                scale: 90,
                sampling: Subsampling::S420,
                transform: None,
            });
            assert_eq!(color(&line).encode, encode, "{line}");
        }
        let encode = ClassEncode::Auto(Dct {
            scale: 15,
            sampling: Subsampling::S444,
            transform: None,
        });
        let line = "-dPDFSETTINGS=/prepress -dAutoFilterColorImages=true";
        assert_eq!(color(line).encode, encode);
        let line = "-dPDFSETTINGS=/screen -dPDFSETTINGS=/prepress";
        assert_eq!((strategy(line), version(line)), (None, None));
        assert_eq!(color(line).encode, encode);
        let line = "-dPDFSETTINGS=/prepress -dPDFSETTINGS=/screen";
        assert_eq!(
            (strategy(line).as_deref(), version(line)),
            (Some("RGB"), V15)
        );
    }
}
