//! The not-ready by task (brief S1-14, R2, R10; S1-15, R11; S1-18, R11; S1-24, R12): the census
//! flags whose task is not ready (R4 with stroke, R5, R7 and R8 are ready), the not-ready kinds of
//! colour conversion (`R5+`), the gs colour conversion complaints ('Ilya') and the refusals of font
//! drawing — with kinds.

use std::collections::BTreeSet;

use ifpdf_content::Feature;

/// The unfinished work of one task: the internal grouping key, the page features and the kinds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Missing {
    /// 'R5+', 'R6', …, 'Ilya', 'font not drawn': an internal key, never printed ([`words`]).
    pub task: &'static str,
    pub features: Vec<Feature>,
    /// The kinds after the pass (brief S1-15, R11): the unfinished colour conversion kinds of
    /// `R5+`,
    /// gs colour conversion complaints of 'Ilya'; the text has no file lines. For census features
    /// it is
    /// empty. At most 16 kinds, then 'N more' (diff review of S1-18 step 4, N6).
    pub kinds: Vec<String>,
}

/// The key of the font refusals the engine does not draw, and its words (brief S1-255, I10).
pub(crate) const FONT: &str = "font not drawn";
/// The words of every work key.
const NOT_SUPPORTED: &str = "not supported yet";
/// The words of the 'Ilya' group: the repairs that fail the page.
const NOT_REPAIRED: &str = "not repaired";
/// The words of the work keys that name a subject: what is not drawn stays named (the
/// coordinator's ruling after run 2 of S1-255). In this order after [`NOT_SUPPORTED`].
const SUBJECTS: [(&str, &str); 1] = [(
    crate::device::TILING_LATER,
    "not supported yet: tiling pattern",
)];
/// The end of every `render.not_ready` text (brief S1-255, I9): in draft mode the not-ready
/// features are skipped and the 'Ilya' group is drawn repaired. Never in `render.draft`.
pub const DRAFT_HINT: &str = "; draft mode draws the page (-difPDFDraft on the command line)";

/// The place of a task key in the list: `R5+` (the R5 kinds not measured by step 0 of S1-15),
/// R6…R11 and `R11+` (the numbers S — `research/19` §7 and the board), then 'Ilya', then the keys
/// that are not here, by the key. `None` — the flag is ready (R4 with stroke S1-24, R5, R7, R8;
/// R11 — layers from part 1 of S1-21, the annotations kind — from part 2).
fn rank(task: &str) -> Option<u8> {
    Some(match task {
        "R4" | "R5" | "R7" | "R8" | "R11" | "R11 layers" => return None,
        "R5+" => 5,
        "R6" => 6,
        "R7+" => 7,
        // R10 is ready (brief S1-20, step 4; 16 bit — S1-30); the kinds without a model and step 5
        // — their own keys.
        "R9" | "R9 tiling" => 9,
        "R10" => return None,
        "R10+" => 10,
        "R11+" => 12,
        "Ilya" => 20,
        _ => 25,
    })
}

/// The user words of a task key (brief S1-255, I10): "not repaired" for the 'Ilya' group, "font
/// not drawn" for the font refusals, "not supported yet" for every other key, with its subject
/// where the key names one (the tiling pattern's). The only source of the printed group names.
pub fn words(task: &str) -> &'static str {
    match task {
        "Ilya" => NOT_REPAIRED,
        FONT => FONT,
        _ => SUBJECTS
            .iter()
            .find(|(key, _)| *key == task)
            .map_or(NOT_SUPPORTED, |(_, words)| words),
    }
}

/// One printed entry: the groups with the same [`words`], joined.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub words: &'static str,
    /// The features of the groups in their order, each once.
    pub features: Vec<Feature>,
    /// The kinds of the groups in their order, each once; the `<n> more` counts of the groups
    /// summed into one at the end, `up to <n> more` where several groups are joined.
    pub kinds: Vec<String>,
}

/// The groups `missing` joined by their [`words`], in the order "not supported yet" (the
/// groups with a subject after it), "not repaired", "font not drawn"; the features and kinds of
/// each entry keep the order of the groups, and their `<n> more` counts are summed into one kind
/// at the end of the entry (diff review B4): `up to <n> more` where the entry joins several
/// groups, whose hidden kinds may repeat each other or a kind shown (re-review F6).
pub fn entries(missing: &[Missing]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let order = std::iter::once(NOT_SUPPORTED)
        .chain(SUBJECTS.iter().map(|(_, words)| *words))
        .chain([NOT_REPAIRED, FONT]);
    for words in order {
        let mut entry = Entry {
            words,
            features: Vec::new(),
            kinds: Vec::new(),
        };
        let mut more = 0usize;
        let mut groups = 0usize;
        for m in missing.iter().filter(|m| self::words(m.task) == words) {
            groups += 1;
            for feature in &m.features {
                if !entry.features.contains(feature) {
                    entry.features.push(*feature);
                }
            }
            for kind in &m.kinds {
                if let Some(n) = more_count(kind) {
                    more += n;
                } else if !entry.kinds.contains(kind) {
                    entry.kinds.push(kind.clone());
                }
            }
        }
        if more > 0 {
            let up_to = if groups > 1 { "up to " } else { "" };
            entry.kinds.push(format!("{up_to}{more} more"));
        }
        if !entry.features.is_empty() || !entry.kinds.is_empty() {
            out.push(entry);
        }
    }
    out
}

/// The count of a `<n> more` kind: the kinds of a group beyond [`KINDS`].
fn more_count(kind: &str) -> Option<usize> {
    kind.strip_suffix(" more")?.parse().ok()
}

/// The R9 flags that are ready after part 3 of S1-19 (brief S1-19, R9): the shadings of all seven
/// types and the shading pattern (the type of its shading — by its own flag). In the compositor a
/// shading is drawn since step 5g of S1-20: the segments of the painter (`shading::fill::Canvas`)
/// of all types go to the compositor — a new type drawn through it is ready there too.
const READY_R9: [Feature; 10] = [
    Feature::ShadingFunction,
    Feature::ShadingAxial,
    Feature::ShadingRadial,
    Feature::ShadingFreeForm,
    Feature::ShadingLattice,
    Feature::ShadingCoons,
    Feature::ShadingTensor,
    Feature::ShadingPattern,
    // The tiling patterns (brief S1-49, part 3).
    Feature::TilingColored,
    Feature::TilingUncolored,
];

/// The unfinished work of `features` by task; empty means a page with them is ready to render,
/// but for the kinds the page's run leaves out: they are named here, so that a
/// caller refusing by its own flag (the black step of the gs raster command, the flattening's
/// census) names its kind, and the page's own census ([`missing_of`]) skips them. Under the
/// compositor
/// there is no unfinished work of its own: it composes images, text, path strokes and shadings
/// (steps 5a–5d of S1-20), tiling patterns since part 3 of S1-49, and the stroke with a shading
/// pattern since P2 of S1-73 (brief, T4); its kinds without a model come after the pass.
pub fn missing(features: &BTreeSet<Feature>) -> Vec<Missing> {
    group(features.iter().map(|&feature| (feature.task(), feature)))
}

/// S1-263 P5-6, P5-7: a show whose CMap the font engine refuses is left out by the render (record
/// `font`); an annotation drawn by gs's own means, a `/FixedPrint` without usable media, and the
/// `/CA`, `/ca`, `/BM` of a PDF 2.0 annotation are handled by the run (left out with
/// `annotation_appearance`, or `/BM` set and `/CA`, `/ca` ignored by Table 166). The page's census
/// skips them before and after the pass; the flags stay for `info`, the census CSV and the crates
/// that read them, and [`missing`] names them (the coordinator's ruling of S1-263 P5: a refusal
/// with an empty reason is a defect).
fn left_out(feature: Feature) -> bool {
    matches!(
        feature,
        Feature::TextType0CMapRefused
            | Feature::AnnotationSynth
            | Feature::AnnotationFixedPrint
            | Feature::AnnotationOpacity
    )
}

/// The unfinished work of a page by its run `outcome` (QUEUE line 1032): [`missing`] of its
/// features, the 'Ilya' group with the kinds of its gs repairs that fail the page
/// (`default_space (<kind>)` of brief S1-34, R10, among them), at most the `KINDS` limit (16),
/// then 'N more'. The group exists only by the flag `gs_repair`; a drawn kind (a measured gs
/// repair kind is drawn as gs) neither sets it nor is named.
pub fn missing_of(outcome: &ifpdf_content::Outcome) -> Vec<Missing> {
    let page: BTreeSet<Feature> = (outcome.features.iter().copied())
        .filter(|&feature| !left_out(feature))
        .collect();
    let mut missing = missing(&page);
    let kinds = refusing_kinds(outcome);
    for m in missing.iter_mut().filter(|m| m.task == "Ilya") {
        let mut more = 0usize;
        for kind in &kinds {
            if m.kinds.contains(kind) {
                continue;
            }
            if m.kinds.len() < KINDS {
                m.kinds.push(kind.clone());
            } else {
                more += 1;
            }
        }
        if more > 0 {
            m.kinds.push(format!("{more} more"));
        }
    }
    missing
}

/// The texts of the `pdf.gs_repair` notes of `outcome` that fail the page, without repeats, in
/// order: all but the drawn kinds (a text equal to a base text of
/// [`ifpdf_content::Outcome::drawn`], or that base text followed by ` (more such cases`, its
/// summary). The note texts carry no file lines.
pub(crate) fn refusing_kinds(outcome: &ifpdf_content::Outcome) -> Vec<String> {
    let drawn = |text: &str| {
        outcome.drawn.iter().any(|base| {
            text.strip_prefix(base.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(" (more such cases"))
        })
    };
    let mut seen = BTreeSet::new();
    outcome
        .repairs
        .iter()
        .filter(|w| w.code == "pdf.gs_repair" && !drawn(&w.text))
        .filter(|w| seen.insert(w.text.as_str()))
        .map(|w| w.text.clone())
        .collect()
}

/// The flags by task: a group per label, the groups — by the task's place, then by the label; the
/// flags in a group — in order of arrival.
fn group(items: impl IntoIterator<Item = (&'static str, Feature)>) -> Vec<Missing> {
    let mut groups: Vec<(u8, Missing)> = Vec::new();
    for (task, feature) in items {
        if task == "R9" && READY_R9.contains(&feature) {
            continue;
        }
        // A stroke with a pattern (brief S1-24, R10 item 8) — S1-19 paints the stroke region with
        // the shading; a tiling pattern stays 'R9 tiles' through its own flag.
        if task == "S1-19" && feature == Feature::StrokePattern {
            continue;
        }
        // S1-166 P1 D5: a transfer function in an ExtGState is ignored by the standard (ISO
        // 32000-2 3.15, 10.5); the page function turns the feature into `pdf.by_standard`.
        if feature == Feature::Transfer {
            continue;
        }
        // S1-184 D3, S1-201 D1: the colourant a DeviceN naming `All` pushes beyond the capacity,
        // and a colourant of a colour space written in an inline image beyond it, is drawn as gs
        // draws it (no plate on a plate target, through its alternate where the target lacks it);
        // the feature stays for the flattening raster, `info` and the census CSV.
        if feature == Feature::InkDrop {
            continue;
        }
        let Some(rank) = rank(task) else {
            continue;
        };
        match groups.iter_mut().find(|(_, group)| group.task == task) {
            Some((_, group)) if group.features.contains(&feature) => {}
            Some((_, group)) => group.features.push(feature),
            None => groups.push((
                rank,
                Missing {
                    task,
                    features: vec![feature],
                    kinds: Vec::new(),
                },
            )),
        }
    }
    groups.sort_by_key(|(rank, group)| (*rank, group.task));
    groups.into_iter().map(|(_, group)| group).collect()
}

/// A drawing refusal (brief S1-18, R11): the task key ('Ilya', 'R8+', [`FONT`]), the flag and the
/// kind without file lines. The drawing is skipped, the pass runs to the end.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Refused {
    pub(crate) task: &'static str,
    pub(crate) feature: Feature,
    pub(crate) kind: String,
}

/// The kinds of a task in the list: the rest — by the count 'N more' (on a page with 10⁵ fonts
/// outside the map every one has its own kind).
pub(crate) const KINDS: usize = 16;

/// The not-ready after the pass (brief S1-15, R11; S1-18, R11): the flags met by the device; the
/// not-ready kinds of colour conversion — `R5+` with the colour space flag and the kinds `unready`;
/// the gs colour conversion complaints `repairs` — 'Ilya', `gs_repair`, with the kinds; the
/// not-ready kinds of images `images` (brief S1-17, R3, R16) — 'R7+ (S1-17)' with the flag `image`;
/// the drawing refusals `refused` — by their own label with the kind. The refusing gs repair kinds
/// of the content `content` ([`refusing_kinds`]) fill the 'Ilya' group, never create it.
pub(crate) fn after_pass(
    features: &BTreeSet<Feature>,
    unready: &BTreeSet<Feature>,
    unready_kinds: &[String],
    repairs: &[String],
    images: &[String],
    refused: &[Refused],
    content: &[String],
) -> Vec<Missing> {
    let mut items: Vec<(&'static str, Feature)> = features
        .iter()
        .map(|&feature| (feature.task(), feature))
        .collect();
    items.extend(unready.iter().map(|&feature| ("R5+", feature)));
    if !repairs.is_empty() {
        items.push(("Ilya", Feature::GsRepair));
    }
    if !images.is_empty() {
        items.push(("R7+", Feature::Image));
    }
    items.extend(refused.iter().map(|r| (r.task, r.feature)));
    items.retain(|&(_, feature)| !left_out(feature));
    let mut missing = group(items);
    for m in &mut missing {
        let (kinds, content): (&[String], &[String]) = match m.task {
            "R5+" => (unready_kinds, &[]),
            "Ilya" => (repairs, content),
            "R7+" => (images, &[]),
            _ => (&[], &[]),
        };
        let own = refused.iter().filter(|r| r.task == m.task).map(|r| &r.kind);
        let mut seen = BTreeSet::new();
        let mut more = 0usize;
        for kind in kinds.iter().chain(content).chain(own) {
            if !seen.insert(kind) {
                continue;
            }
            if m.kinds.len() < KINDS {
                m.kinds.push(kind.clone());
            } else {
                more += 1;
            }
        }
        if more > 0 {
            m.kinds.push(format!("{more} more"));
        }
    }
    missing
}

/// The text of one kind of the page's `Missing` list (`task`, `feature`, `kind`) in user words
/// ([`words`]): the text of a draft record born where no note is. No record text carries an
/// internal key; a feature whose name starts with `gs_` is not printed.
pub(crate) fn kind_text(task: &'static str, feature: Feature, kind: Option<&str>) -> String {
    let words = words(task);
    let name = Some(feature.name()).filter(|name| !name.starts_with("gs_"));
    match (name, kind) {
        (None, None) => words.to_string(),
        (Some(name), None) => format!("{words}: {name}"),
        (None, Some(kind)) => format!("{words}: ({kind})"),
        (Some(name), Some(kind)) => format!("{words}: {name} ({kind})"),
    }
}

/// The list as a line, by [`entries`]: `not supported yet: icc, page_group (kind); not repaired:
/// (kind)`. A feature name starting `gs_` is not printed (brief S1-255, I10). The source of
/// `render.not_ready` (with [`DRAFT_HINT`] after it) and of `render.draft` (without).
pub fn list(missing: &[Missing]) -> String {
    entries(missing)
        .iter()
        .map(|e| {
            let names: Vec<&str> = e
                .features
                .iter()
                .map(|f| f.name())
                .filter(|name| !name.starts_with("gs_"))
                .collect();
            match (names.is_empty(), e.kinds.is_empty()) {
                (true, true) => e.words.to_string(),
                (false, true) => format!("{}: {}", e.words, names.join(", ")),
                (true, false) => format!("{}: ({})", e.words, e.kinds.join("; ")),
                (false, false) => {
                    format!("{}: {} ({})", e.words, names.join(", "), e.kinds.join("; "))
                }
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The order of the known tasks — `R5+`, R6…R11, 'Ilya'; the flags R4 and R5 are not included
    /// (S1-15 draws them; the expectation of S1-14 was changed by A1 of the brief S1-15), the
    /// stroke too (S1-24 draws it; the expectation was changed by R12 of the brief S1-24).
    #[test]
    fn order_and_labels() {
        let features: BTreeSet<Feature> = [
            Feature::GsRepair,
            Feature::TextTrueType,
            Feature::Path,
            Feature::Overprint,
            Feature::DeviceRgb,
            Feature::Transfer,
            Feature::Stroke,
            Feature::Intent,
            Feature::DeviceCmyk,
        ]
        .into();
        let missing = missing(&features);
        assert_eq!(list(&missing), "not repaired");
        let ready: BTreeSet<Feature> = [
            Feature::Path,
            Feature::ClipPath,
            Feature::DeviceGray,
            Feature::DeviceCmyk,
            Feature::Intent,
            Feature::DeviceRgb,
            Feature::IccBased,
            Feature::Separation,
            Feature::DeviceN,
            Feature::Overprint,
            Feature::DeviceParams,
            Feature::Stroke,
        ]
        .into();
        assert!(super::missing(&ready).is_empty());
    }

    /// The compositor is on: text, images, stroke of paths and text, shadings of all types are
    /// ready (steps 5a–5g), tiling patterns — since part 3 of S1-49, a stroke with a shading
    /// pattern — since P2 of S1-73 (T4); without the compositor — only its own task.
    #[test]
    fn compositor_holds_tiling() {
        let plain: BTreeSet<Feature> = [
            Feature::Path,
            Feature::Image,
            Feature::TextType1,
            Feature::TextType3,
            Feature::TextClip,
            Feature::ConstantAlpha,
        ]
        .into();
        assert!(missing(&plain).is_empty());
        let mut composing = plain.clone();
        composing.insert(Feature::GsCompositor);
        assert!(missing(&composing).is_empty());
        // Shadings of all seven types and the shading pattern are ready since part 3 of S1-19, in
        // the compositor — since step 5g.
        let shadings = [
            Feature::ShadingFunction,
            Feature::ShadingAxial,
            Feature::ShadingRadial,
            Feature::ShadingFreeForm,
            Feature::ShadingLattice,
            Feature::ShadingCoons,
            Feature::ShadingTensor,
            Feature::ShadingPattern,
        ];
        let mut alone = plain.clone();
        alone.extend(shadings);
        assert!(missing(&alone).is_empty());
        composing.extend(shadings);
        assert!(
            missing(&composing).is_empty(),
            "{}",
            list(&missing(&composing))
        );
        // Tiling patterns in the compositor are ready (brief S1-49, part 3), a stroke with a
        // shading pattern — since P2 of S1-73 (T4).
        composing.insert(Feature::TilingColored);
        composing.insert(Feature::TilingUncolored);
        assert!(
            missing(&composing).is_empty(),
            "{}",
            list(&missing(&composing))
        );
        composing.insert(Feature::StrokePattern);
        assert!(
            missing(&composing).is_empty(),
            "{}",
            list(&missing(&composing))
        );
        // A stroke of paths (S1-24) in the compositor is ready (step 5v), a stroke of text — step
        // 5g.
        let mut stroked = plain.clone();
        stroked.insert(Feature::Stroke);
        stroked.insert(Feature::TextStroke);
        assert!(missing(&stroked).is_empty());
        stroked.insert(Feature::GsCompositor);
        assert!(missing(&stroked).is_empty(), "{}", list(&missing(&stroked)));
    }

    /// An item with kinds and no feature (the proof refusal of S1-78-P3) prints one space
    /// before the bracket; an item with features prints as before.
    #[test]
    fn item_without_features_has_one_space() {
        let item = |features: Vec<Feature>| Missing {
            task: crate::PROOF_TASK,
            features,
            kinds: vec![crate::PROOF_WITH_TRANSPARENCY.to_string()],
        };
        assert_eq!(
            list(&[item(Vec::new())]),
            "not supported yet: (proof profile with transparency)"
        );
        assert_eq!(
            list(&[item(vec![Feature::GsRepair])]),
            "not supported yet: (proof profile with transparency)"
        );
    }

    /// After the pass: the not-ready kinds of colour conversion — `R5+` with the colour space flag
    /// and the kinds, the gs complaints — 'Ilya' with the kinds; the census flag `gs_repair` is not
    /// doubled.
    #[test]
    fn after_pass_keeps_kinds() {
        let features: BTreeSet<Feature> = [Feature::Stroke, Feature::GsRepair].into();
        let unready: BTreeSet<Feature> = [Feature::IccBased].into();
        let missing = after_pass(
            &features,
            &unready,
            &["ICCBased: профиль не Gray, RGB, CMYK, Lab".into()],
            &["ошибка вычисления функции оттенка: деление на 0".into()],
            &[],
            &[],
            &[],
        );
        assert_eq!(
            list(&missing),
            "not supported yet: icc (ICCBased: профиль не Gray, RGB, CMYK, Lab); not repaired: \
             (ошибка вычисления функции оттенка: деление на 0)"
        );
        assert!(after_pass(&BTreeSet::new(), &BTreeSet::new(), &[], &[], &[], &[], &[]).is_empty());
    }

    /// The font drawing refusals (brief S1-18, R11): the own label, the flag and the kind; 'Ilya'
    /// shares a group with the gs complaints, the kinds are not doubled.
    #[test]
    fn refused_fonts_keep_kinds() {
        let refused = |task, feature, kind: &str| Refused {
            task,
            feature,
            kind: kind.into(),
        };
        let all = [
            refused(FONT, Feature::TextUnembedded, "шрифт вне карты /FooBar"),
            refused("R8+", Feature::TextTrueType, "CFF2"),
            refused(FONT, Feature::TextTrueType, "нет hmtx"),
            refused(FONT, Feature::TextTrueType, "битая программа шрифта (x)"),
        ];
        let missing = after_pass(
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[],
            &["жалоба".into()],
            &[],
            &all,
            &[],
        );
        assert_eq!(
            list(&missing),
            "not supported yet: text_truetype (CFF2); not repaired: (жалоба); font not drawn: \
             text_unembedded, text_truetype (шрифт вне карты /FooBar; нет hmtx; битая программа \
             шрифта (x))"
        );
    }

    /// T2 of S1-96 (QUEUE line 1032): the refusal before the pass names the refusing gs repair
    /// kinds of the page, at most [`KINDS`] and 'N more', each once, `default_space (…)` among
    /// them; a drawn kind and its summary are not named. Catches an unbounded or repeated refusal
    /// text on a page with 10⁵ repairs and the summary of a drawn kind leaking in.
    #[test]
    fn missing_of_names_refusing_kinds() {
        let note = |text: &str| ifpdf_model::Warning {
            code: "pdf.gs_repair",
            text: text.into(),
            object: None,
            offset: None,
        };
        let space = "default_space (DefaultRGB is not an RGB space)";
        let refusing: Vec<String> = (0..17)
            .map(|k| format!("too few operands for /op{k:02}: operator skipped"))
            .collect();
        let drawn = "form loop: repeated Do skipped";
        let mut repairs = vec![note(space)];
        repairs.extend(refusing.iter().map(|t| note(t)));
        repairs.insert(4, note(&refusing[1]));
        repairs.insert(6, note(drawn));
        repairs.push(note(&format!("{drawn} (more such cases: 3)")));
        let outcome = ifpdf_content::Outcome {
            repairs,
            drawn: vec![drawn.into()],
            features: [Feature::GsRepair].into(),
            ..Default::default()
        };
        let missing = missing_of(&outcome);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].task, "Ilya");
        // The `default_space` text and the 17 refusing ones: 18 distinct kinds.
        let mut expected = vec![space.to_owned()];
        expected.extend(refusing[..KINDS - 1].iter().cloned());
        expected.push(format!("{} more", 18 - KINDS));
        assert_eq!(missing[0].kinds, expected);
    }

    /// 10⁵ fonts outside the map — 10⁵ different kinds (diff review of S1-18 step 4, N6): the list
    /// has the first [`KINDS`] in order of refusals and 'N more'; a repeat of a kind is not
    /// counted.
    #[test]
    fn many_kinds_are_counted() {
        let n = 100_000;
        let mut all: Vec<Refused> = (0..n)
            .map(|k| Refused {
                task: "Ilya",
                feature: Feature::TextUnembedded,
                kind: format!("шрифт вне карты /F{k:06}"),
            })
            .collect();
        all.push(all[0].clone());
        let missing = after_pass(&BTreeSet::new(), &BTreeSet::new(), &[], &[], &[], &all, &[]);
        let kinds = &missing[0].kinds;
        assert_eq!(kinds.len(), KINDS + 1);
        assert_eq!(
            kinds[..KINDS],
            all[..KINDS]
                .iter()
                .map(|r| r.kind.clone())
                .collect::<Vec<_>>()[..]
        );
        assert_eq!(kinds[KINDS], format!("{} more", n - KINDS));
    }

    /// B4 of the S1-255 diff review: groups joined into one entry sum their `<n> more` counts,
    /// equal ones included, into one kind at the end of the entry, an upper bound there (their
    /// hidden kinds may repeat each other, re-review F6); one group keeps its exact count.
    #[test]
    fn joined_more_counts_are_summed() {
        let m = |task, kind: &str| Missing {
            task,
            features: Vec::new(),
            kinds: vec![kind.to_string(), "2 more".to_string()],
        };
        let joined = entries(&[m("R6", "a"), m("R9+", "b")]);
        assert_eq!(joined.len(), 1, "{joined:?}");
        assert_eq!(joined[0].kinds, ["a", "b", "up to 4 more"], "{joined:?}");
        let one = entries(&[m("R6", "a")]);
        assert_eq!(one[0].kinds, ["a", "2 more"], "{one:?}");
    }

    /// A task that is not in the label list (a neighbour's flag, for example `"R9+"`): the label is
    /// the task line, the place — after 'Ilya'; two such tasks — two groups (diff review of steps
    /// 4–5 S1-14, item 2; `R5+` of S1-15 and `R7+` of S1-17 are now known — the example was changed
    /// by A1 of the briefs S1-15 and S1-17).
    #[test]
    fn unknown_task_keeps_its_name() {
        assert_eq!(rank("R9+"), Some(25));
        assert_eq!(rank("R5+"), Some(5));
        assert_eq!(rank("R7+"), Some(7));
        let missing = group([
            ("R8+", Feature::TextTrueType),
            ("R9+", Feature::Overprint),
            ("Ilya", Feature::GsRepair),
            ("R6", Feature::DeviceRgb),
            ("R9+", Feature::DeviceN),
        ]);
        assert_eq!(
            list(&missing),
            "not supported yet: device_rgb, text_truetype, overprint, device_n; not repaired"
        );
    }

    /// T3b of S1-255: the printed words hold no task key, no label and no `gs_` name; equal
    /// words join into one entry; the image kinds and every refusal kind are printed, the font
    /// refusals (`Unmapped` and `Broken` among them) under "font not drawn"; `render.not_ready`
    /// ends with the draft words, the `render.draft` source holds none of them.
    #[test]
    fn printed_words_hide_keys() {
        use ifpdf_font::Refusal;
        let feature = Feature::TextTrueType;
        let font = |refusal| crate::device::refused_font(refusal, feature).expect("an entry");
        let unmapped = font(Refusal::Unmapped(ifpdf_model::Name::new(*b"FooBar")));
        let broken = font(Refusal::Broken("no glyf"));
        let only = font(Refusal::GsOnly("no hmtx"));
        let cmap = font(Refusal::CMap(ifpdf_content::cmap::CMapFault {
            kind: ifpdf_content::cmap::CMapFaultKind::UnknownName,
            text: "CMap /X".into(),
        }));
        let later = font(Refusal::Later("CFF2".into()));
        let unmodeled = Refused {
            task: "R10+",
            feature: Feature::GsCompositor,
            kind: "blend X".into(),
        };
        let refused = [unmapped, broken, only, cmap, later, unmodeled];
        let all: BTreeSet<Feature> = Feature::ALL.iter().copied().collect();
        let missing = after_pass(
            &all,
            &[Feature::IccBased].into(),
            &["icc kind".into()],
            &["repair kind".into()],
            &["image kind".into()],
            &refused,
            &[],
        );
        let text = list(&missing);
        let label = |w: &str| {
            w.starts_with('R') && w[1..].starts_with(|c: char| c.is_ascii_digit())
                || w.starts_with("S1-")
                || w == "Ilya"
        };
        let words: Vec<&str> = text
            .split(|c: char| c.is_whitespace() || ",;:()".contains(c))
            .collect();
        assert!(
            !words
                .iter()
                .any(|w| *w == "gs" || w.starts_with("gs_") || label(w)),
            "{text}"
        );
        let entries = entries(&missing);
        let names: Vec<&str> = entries.iter().map(|e| e.words).collect();
        assert_eq!(names, [NOT_SUPPORTED, NOT_REPAIRED, FONT], "{text}");
        for kind in [
            "icc kind",
            "repair kind",
            "image kind",
            "CFF2",
            "blend X",
            "no hmtx",
        ] {
            assert!(text.contains(kind), "{kind}: {text}");
        }
        let fonts = &entries[2].kinds;
        for kind in [
            "font outside the map /FooBar",
            "broken font program (no glyf)",
            "CMap /X",
        ] {
            assert!(fonts.iter().any(|k| k == kind), "{kind}: {fonts:?}");
        }
        // S1-263 P5-6: the flag refuses no page; the render leaves the show out.
        assert!(!entries[2].features.contains(&Feature::TextType0CMapRefused));
        let not_ready = crate::Error::NotReady(missing.clone()).to_string();
        assert!(not_ready.ends_with(DRAFT_HINT), "{not_ready}");
        assert_eq!(not_ready.matches(DRAFT_HINT).count(), 1, "{not_ready}");
        assert!(!text.contains("draft"), "{text}");
    }
}
