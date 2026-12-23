//! Names are given as the hexadecimal notation of bytes (there are no ink names in the output).
//!
//!
//!
//!
//! `cargo run --release -p ifpdf-inks --example plates -- <pdf>`.
//!
//!
//!
//! The output is JSON lines: `{"page": n, "plate": "<hex>", "sha256": "…"}` per plate, `{"page": n,
//! "skipped": k}` — what is not ready, skipped by 'draft', `{"page": n, "error": "<code>"}` — a
//! page refusal.
//!
//! `plates --compare <input> <output>` (G1, G2): the output against the input, where the spot inks
//! that are not on the output plates are painted as on a device without them
//! (`Options::unavailable`). Per page — `{"page": n, "worst": d, "over1": k, "over13": m, "keep":
//! b, "missing": p}`: the greatest sample difference, the points over 1 and over 13 (the threshold
//! of 'smooth colour'), of them the points where the reference is 0 and the output is not (a
//! background kept by overprint, answer (B)), plates on one side only; `rest` — the greatest
//! difference where the reference is not 0. The class 'background (B)' is proved (item 4, decision
//! 1): a `keep` point is explained if the output ±1 equals (a) the plain render of the input on the
//! same plate (`keep_plain`) or (b) the conversion value of a converted ink with a non-zero plate
//! at that point — the tint transform through the alternate from the samples of the plates of its
//! space (`keep_spot`); the unexplained ones — `keep_bad` (`keep_worst` — the greatest difference
//! from the plain render), on a page with blending transparency — `keep_mixed` ('not checked');
//! `sources` — spaces of the input with converted inks, `transparency` — the flag; `rest_flat` and
//! `rest_smooth` — `rest` outside and inside the 'smooth' (the render mask: shadings of types 1,
//! 4–7 and `/Interpolate`; a shading of type 2–3 on a page — `axial`, the whole page is smooth);
//! `skipped` — skips of 'draft' of the output, the input and the reference (non-zero — the page is
//! not checked). With `PLATES_DETAIL=<directory>` — one more line per plate with a discrepancy
//! (process ones — by name, the others — `plateN`; `frame` — the frame of the `rest` > 1 points)
//! and the PGM `got`/`want`/`plain` into the directory.
//!
//!
//!
//! `plates --explain <input> <directory>` (gs comparison G1, item 4, decision 1): (b) for the
//! `keep` points of the gs plates not explained by the plain render of the input. In the directory
//! per page n — `pn.json` (`{"translated": [<hex>…], "plates": [<hex>…], "points": [[<hex>, at,
//! ink]…]}`) and the plates of the plain render `pn_<hex>.raw` (ink, 0 — none); the output —
//! `{"page": n, "spot": k, "mixed": m, "bad": b}`.
//!
//! `plates --raw <input> <output>` (B3): `{"objects": n, "raw_same": k}` — the output objects and
//! those whose raw value bytes (and stream data) equal the bytes of the same number in the input;
//! `changed` — the numbers of the edited ones, `added` — the count of new ones.
use std::collections::HashMap;
use std::process::ExitCode;
use std::sync::Arc;

use ifpdf_color::{Converter, Intent, Painted};
use ifpdf_content::{ColorSpace, Feature, Flow, Interpreter, Paint, PaintKind, Sink};
use ifpdf_cos::Entry;
use ifpdf_model::{Body, Bytes, Document, Limits, Name, ObjId};
use ifpdf_render::{Options, Samples, render};
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

/// Raw bytes of values by number: `File::raw_value`, for streams — the data too.
fn raws(path: &str) -> Option<std::collections::BTreeMap<u32, Vec<u8>>> {
    let bytes = std::fs::read(path).ok()?;
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).ok()?;
    let file = doc.store().file()?;
    let mut out = std::collections::BTreeMap::new();
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            Entry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            Entry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let mut raw = match file.raw_value(id) {
            Ok(Some(raw)) => raw.to_vec(),
            _ => Vec::new(),
        };
        if let Ok(Some(parsed)) = doc.get(id)
            && let Body::Stream(stream) = &parsed.body
        {
            raw.extend_from_slice(stream.data.as_ref());
        }
        out.insert(number, raw);
    }
    Some(out)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, input, output] = args.as_slice()
        && flag == "--raw"
    {
        let (Some(before), Some(after)) = (raws(input), raws(output)) else {
            println!("{{\"error\": \"open\"}}");
            return ExitCode::SUCCESS;
        };
        let same = after
            .iter()
            .filter(|(number, raw)| before.get(number) == Some(raw))
            .count();
        // Numbers of edited objects (present in the input, bytes different) and the count of new
        // ones.
        let changed: Vec<String> = after
            .iter()
            .filter(|(number, raw)| before.get(number).is_some_and(|old| old != *raw))
            .map(|(number, _)| number.to_string())
            .collect();
        let added = after
            .keys()
            .filter(|number| !before.contains_key(number))
            .count();
        println!(
            "{{\"objects\": {}, \"raw_same\": {same}, \"changed\": [{}], \"added\": {added}}}",
            after.len(),
            changed.join(", ")
        );
        return ExitCode::SUCCESS;
    }
    if let [flag, input, output] = args.as_slice()
        && flag == "--compare"
    {
        compare(input, output);
        return ExitCode::SUCCESS;
    }
    if let [flag, input, dir] = args.as_slice()
        && flag == "--dump"
    {
        dump(input, dir);
        return ExitCode::SUCCESS;
    }
    if let [flag, input, dir] = args.as_slice()
        && flag == "--explain"
    {
        explain_points(input, dir);
        return ExitCode::SUCCESS;
    }
    let Some(path) = args.first() else {
        eprintln!("plates <pdf>");
        return ExitCode::from(2);
    };
    if args.len() > 1 {
        eprintln!("plates <pdf>: extra arguments");
        return ExitCode::from(2);
    }
    let mut options = Options::new(72);
    options.draft = true;
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let doc = match Document::open(Bytes::from(bytes), &Limits::default()) {
        Ok(doc) => doc,
        Err(error) => {
            println!("{{\"error\": \"{}\"}}", error.code());
            return ExitCode::SUCCESS;
        }
    };
    for number in 1..=doc.page_count() {
        let page = match doc.page(number) {
            Some(Ok(page)) => page,
            Some(Err(error)) => {
                println!("{{\"page\": {number}, \"error\": \"{}\"}}", error.code());
                continue;
            }
            None => continue,
        };
        match render(&doc, &page, &options) {
            Ok(rendered) => {
                if !rendered.skipped.is_empty() {
                    println!(
                        "{{\"page\": {number}, \"skipped\": {}}}",
                        rendered.skipped.len()
                    );
                }
                for plane in &rendered.plates.planes {
                    let mut hasher = Sha256::new();
                    match &plane.samples {
                        Samples::U8(data) => hasher.update(data),
                        Samples::U16(data) => {
                            for value in data {
                                hasher.update(value.to_be_bytes());
                            }
                        }
                    }
                    println!(
                        "{{\"page\": {number}, \"plate\": \"{}\", \"sha256\": \"{}\"}}",
                        hex(plane.name.as_bytes()),
                        hex(&hasher.finalize())
                    );
                }
            }
            Err(error) => println!("{{\"page\": {number}, \"error\": \"{}\"}}", error.code()),
        }
    }
    ExitCode::SUCCESS
}

/// `plates --dump <pdf> <directory>` (costs (A) and (B)): plates of the plain render of all pages
/// — PGM `p<n>_<hex>.pgm` (ink, 0 — none).
fn dump(path: &str, dir: &str) {
    let Some(doc) = open_doc(path) else {
        println!("{{\"error\": \"open\"}}");
        return;
    };
    let mut options = Options::new(72);
    options.draft = true;
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let Ok(rendered) = render(&doc, &page, &options) else {
            println!("{{\"page\": {number}, \"error\": \"render\"}}");
            continue;
        };
        println!(
            "{{\"page\": {number}, \"skipped\": {}}}",
            rendered.skipped.len()
        );
        for plane in &rendered.plates.planes {
            let mut bytes = format!(
                "P5\n{} {}\n255\n",
                rendered.plates.width, rendered.plates.height
            )
            .into_bytes();
            bytes.extend_from_slice(&bytes_of(&plane.samples));
            let file = format!("{dir}/p{number}_{}.pgm", hex(plane.name.as_bytes()));
            if std::fs::write(&file, bytes).is_err() {
                println!("{{\"page\": {number}, \"error\": \"write\"}}");
            }
        }
    }
}

fn open_doc(path: &str) -> Option<Document> {
    let bytes = std::fs::read(path).ok()?;
    Document::open(Bytes::from(bytes), &Limits::default()).ok()
}

fn bytes_of(samples: &Samples) -> Vec<u8> {
    match samples {
        Samples::U8(data) => data.clone(),
        Samples::U16(data) => data.iter().map(|v| (v >> 8) as u8).collect(),
    }
}

/// A shading of type 2 or 3 is reachable from the page (resources and annotation appearances,
/// through forms, patterns, `ExtGState`): such points have no 'smooth colour' mask (the render
/// keeps it only for types 1, 4–7 and `/Interpolate`), so their threshold is per page. The walk —
/// without `/Parent` and `/P`; a shared node — once.
fn reaches_axial(doc: &Document, page: &ifpdf_model::Page<'_>) -> bool {
    use ifpdf_model::Object;
    let mut seen = std::collections::BTreeSet::new();
    let mut stack: Vec<Object> = vec![Object::Dict(page.resources().dict().clone())];
    if let Some(annots) = page.dict().get(b"Annots") {
        stack.push(annots.clone());
    }
    while let Some(object) = stack.pop() {
        let dict = match object {
            Object::Ref(id) => {
                if !seen.insert(id) {
                    continue;
                }
                match doc.get(id) {
                    Ok(Some(parsed)) => match &parsed.body {
                        Body::Object(object) => {
                            stack.push(object.clone());
                            continue;
                        }
                        Body::Stream(stream) => stream.dict.clone(),
                    },
                    _ => continue,
                }
            }
            Object::Array(items) => {
                stack.extend(items);
                continue;
            }
            Object::Dict(dict) => dict,
            _ => continue,
        };
        if matches!(dict.get(b"ShadingType"), Some(Object::Int(2 | 3))) {
            return true;
        }
        for (key, value) in dict.iter() {
            if !matches!(key.as_bytes(), b"Parent" | b"P") {
                stack.push(value.clone());
            }
        }
    }
    false
}

/// Plates of one side of the comparison: name and samples (8 bit, 0 — no ink), the row width.
struct Side {
    width: usize,
    planes: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Side {
    fn of(rendered: &ifpdf_render::Rendered) -> Side {
        Side {
            width: rendered.plates.width as usize,
            planes: rendered
                .plates
                .planes
                .iter()
                .map(|p| (p.name.as_bytes().to_vec(), bytes_of(&p.samples)))
                .collect(),
        }
    }

    fn plate(&self, name: &[u8]) -> Option<&[u8]> {
        self.planes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, data)| data.as_slice())
    }
}

/// Process plate: the colour conversion plane 0–3.
fn process_index(name: &[u8]) -> Option<usize> {
    [b"Cyan".as_slice(), b"Magenta", b"Yellow", b"Black"]
        .iter()
        .position(|p| *p == name)
}

/// A space of an input page with converted inks: the inks in component order, which of them are
/// converted, the rendering intent.
struct Source {
    space: Arc<ColorSpace>,
    intent: Intent,
    names: Vec<Vec<u8>>,
    translated: Vec<bool>,
}

/// Collector [`Source`] of the run of an input page: fills and strokes of paths and text, images (a
/// mask — by the fill colour), shadings, shading patterns; for Indexed and a pattern — the base. A
/// repeat — once.
struct Spaces<'u> {
    translated: &'u [Vec<u8>],
    sources: Vec<Source>,
    /// `Arc`s seen by intent; they are kept so that another object does not take the address.
    seen: HashMap<(usize, Intent), Arc<ColorSpace>>,
}

impl Spaces<'_> {
    fn add(&mut self, space: &Arc<ColorSpace>, intent: Intent) {
        let key = (Arc::as_ptr(space) as usize, intent);
        if self.seen.contains_key(&key) {
            return;
        }
        self.seen.insert(key, Arc::clone(space));
        self.leaf(space, intent, 0);
    }

    fn leaf(&mut self, space: &ColorSpace, intent: Intent, depth: usize) {
        if depth > 8 {
            return;
        }
        let names: Vec<Vec<u8>> = match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                return self.leaf(base, intent, depth + 1);
            }
            ColorSpace::Separation { name, .. } => vec![name.as_bytes().to_vec()],
            ColorSpace::DeviceN { names, .. } => {
                names.iter().map(|n| n.as_bytes().to_vec()).collect()
            }
            _ => return,
        };
        let translated: Vec<bool> = names.iter().map(|n| self.translated.contains(n)).collect();
        if !translated.contains(&true)
            || self
                .sources
                .iter()
                .any(|s| s.intent == intent && s.space.same(space))
        {
            return;
        }
        self.sources.push(Source {
            space: Arc::new(space.clone()),
            intent,
            names,
            translated,
        });
    }
}

impl Sink for Spaces<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        let intent = ifpdf_color::intent_of(&state.intent);
        let mut colors = Vec::new();
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                if fill.is_some() {
                    colors.push(&state.fill);
                }
                if *stroke {
                    colors.push(&state.stroke);
                }
            }
            PaintKind::Text { .. } => colors.extend([&state.fill, &state.stroke]),
            PaintKind::Image(image) => match &image.space {
                Some(space) => self.add(space, intent),
                None => colors.push(&state.fill),
            },
            PaintKind::Shading { space, .. } => self.leaf(space, intent, 0),
        }
        for color in colors {
            self.add(&color.space, intent);
            if let Some((space, _)) = color.pattern.as_ref().and_then(|p| p.shading.as_ref()) {
                self.add(space, intent);
            }
        }
        Flow::Continue
    }
}

/// The second reference for the `keep` points: the conversion values of the converted inks of the
/// input page — the tint transform through the alternate, as in the `unavailable` reference (the
/// same colour conversion, `ifpdf_color::Converter`), from the samples of the plates of their
/// inks in the plain render of the input.
///
struct Explain<'d> {
    converter: Option<Converter<'d>>,
    sources: Vec<Source>,
    /// Plate of the plain render of each source ink (index in [`Side`]); none — 0.
    inputs: Vec<Vec<Option<usize>>>,
    memo: HashMap<(usize, Vec<u8>), Option<Vec<u16>>>,
    /// The input page has blending transparency (`ca`/`CA` < 1, a blend mode, soft masks).
    transparency: bool,
    /// How many unexplained points are yet to be dumped to stderr (`PLATES_EXPLAIN`).
    debug: usize,
}

impl<'d> Explain<'d> {
    fn new(
        doc: &'d Document,
        page: &ifpdf_model::Page<'d>,
        options: &Options,
        translated: &[Vec<u8>],
    ) -> Result<Explain<'d>, &'static str> {
        let interpreter = Interpreter::new(
            doc,
            ifpdf_content::Options {
                limits: options.content,
                annotations: options.annotations,
                ..ifpdf_content::Options::default()
            },
        )
        .map_err(|_| "explain")?
        .value;
        let mut sink = Spaces {
            translated,
            sources: Vec::new(),
            seen: HashMap::new(),
        };
        let outcome = interpreter.census(page, &mut sink).map_err(|_| "explain")?;
        let transparency = outcome.features.iter().any(|f| {
            matches!(
                f,
                Feature::ConstantAlpha
                    | Feature::BlendMode
                    | Feature::SoftMaskAlpha
                    | Feature::SoftMaskLuminosity
                    | Feature::ImageSoftMask
            )
        });
        let converter = match sink.sources.is_empty() {
            true => None,
            false => {
                let limits = ifpdf_color::Limits::default();
                let planes = ifpdf_color::planes_device(&outcome.inks, &limits, translated)
                    .map_err(|_| "explain")?;
                let color = ifpdf_color::Options {
                    draft: true,
                    ..ifpdf_color::Options::default()
                };
                let mut converter = Converter::new(doc, &planes, &color).map_err(|_| "explain")?;
                for source in &sink.sources {
                    converter
                        .register(&source.space, source.intent)
                        .map_err(|_| "explain")?;
                }
                Some(converter)
            }
        };
        Ok(Explain {
            converter,
            sources: sink.sources,
            inputs: Vec::new(),
            memo: HashMap::new(),
            transparency,
            debug: std::env::var("PLATES_EXPLAIN")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        })
    }

    /// Plates of the plain render of the input by the inks of the sources.
    fn bind(&mut self, plain: &Side) {
        self.inputs = self
            .sources
            .iter()
            .map(|s| {
                s.names
                    .iter()
                    .map(|n| plain.planes.iter().position(|(m, _)| m == n))
                    .collect()
            })
            .collect();
    }

    /// (b): the conversion values on the plate `plate` at the point `at` — for each source where
    /// the plate of at least one converted ink is not 0: the components are the samples of the
    /// plates of all its inks (DeviceN — a vector).
    /// Analysis of an unexplained point (`PLATES_EXPLAIN=<n>` — the first n points of a page): the
    /// output plate by index, the output, the plain render; for each source — the kind of space,
    /// the converted components and the samples of the plates of its inks (no names).
    fn describe(
        &self,
        plain: &Side,
        at: usize,
        plate: usize,
        got: u8,
        base: Option<u8>,
        values: &[u8],
    ) {
        let width = plain.width.max(1);
        let sources: Vec<String> = self
            .sources
            .iter()
            .zip(&self.inputs)
            .map(|(s, inputs)| {
                let family = match &*s.space {
                    ColorSpace::Separation { .. } => "sep",
                    ColorSpace::DeviceN { nchannel: true, .. } => "nch",
                    _ => "devn",
                };
                let parts: Vec<String> = s
                    .names
                    .iter()
                    .zip(&s.translated)
                    .zip(inputs)
                    .map(|((name, t), i)| {
                        let kind = match (process_index(name), t) {
                            (Some(k), _) => ["C", "M", "Y", "K"][k].to_string(),
                            (None, true) => "t".to_string(),
                            (None, false) => "s".to_string(),
                        };
                        let v = i.and_then(|i| plain.planes[i].1.get(at).copied());
                        format!("{kind}={v:?}")
                    })
                    .collect();
                format!("{family}[{}]", parts.join(" "))
            })
            .collect();
        eprintln!(
            "unexplained: plate {plate}, point ({}, {}), output {got}, ordinary {base:?}, (b) {values:?}; {}",
            at % width,
            at / width,
            sources.join("; ")
        );
    }

    fn values(&mut self, plain: &Side, at: usize, plate: &[u8], out: &mut Vec<u8>) {
        out.clear();
        let Some(converter) = self.converter.as_mut() else {
            return;
        };
        let Some(target) =
            process_index(plate).or_else(|| converter.planes().spot(&Name::new(plate.to_vec())))
        else {
            return;
        };
        for (index, source) in self.sources.iter().enumerate() {
            let inputs: Vec<u8> = self.inputs[index]
                .iter()
                .map(|i| {
                    i.and_then(|i| plain.planes[i].1.get(at).copied())
                        .unwrap_or(0)
                })
                .collect();
            if !inputs
                .iter()
                .zip(&source.translated)
                .any(|(v, t)| *t && *v != 0)
            {
                continue;
            }
            let values = self
                .memo
                .entry((index, inputs))
                .or_insert_with_key(|(_, inputs)| {
                    let components: Vec<f32> =
                        inputs.iter().map(|v| f32::from(*v) / 255.0).collect();
                    let mut values = vec![0u16; converter.planes().count()];
                    match converter.convert(&source.space, &components, source.intent, &mut values)
                    {
                        Ok(Painted::Ink) => Some(values),
                        _ => None,
                    }
                });
            if let Some(value) = values.as_ref().and_then(|v| v.get(target)) {
                out.push((value >> 8) as u8);
            }
        }
    }
}

/// Tally of the comparison of a page.
#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    worst: u8,
    over1: u64,
    over13: u64,
    keep: u64,
    /// `keep` points explained by (a) the plain render of the input and (b) the conversion of an
    /// ink.
    keep_plain: u64,
    keep_spot: u64,
    /// Unexplained `keep` points of a page with transparency: a mixture, 'not checked'.
    keep_mixed: u64,
    keep_bad: u64,
    keep_worst: u8,
    missing: u64,
    rest: u8,
    rest_flat: u8,
    rest_smooth: u8,
}

/// A plate with a discrepancy (`PLATES_DETAIL`): the index in the output, points > 1, of them
/// `keep`, the greatest difference outside `keep`, the frame of such points.
struct Detail {
    index: usize,
    over1: u64,
    keep: u64,
    rest: u8,
    frame: Option<(usize, usize, usize, usize)>,
}

/// Output plates `got` against the reference `want` (an input with `unavailable` = the plates of
/// the input that the output does not have). A `keep` point (reference 0, output not, difference >
/// 1; answer (B) — overprint kept the background) is explained if the output ±1 equals (a) the
/// plain render of the input `plain` on the same plate or (b) the conversion value of a converted
/// ink with a non-zero plate at that point ([`Explain::values`]); otherwise, if the point is
/// 'smooth' and the difference ≤ 13 — smooth colour scatter; otherwise on a page with transparency
/// — `keep_mixed` ('not checked'); otherwise `keep_bad`. The threshold of the other points — by
/// the object kind: 'smooth' ones — `rest_smooth`, the others — `rest_flat` (expected ±1).
///
fn tally(
    got: &Side,
    want: &Side,
    plain: &Side,
    smooth_at: &dyn Fn(usize) -> bool,
    explain: &mut Explain<'_>,
    details: &mut Vec<Detail>,
) -> Counts {
    let mut c = Counts::default();
    let mut values = Vec::new();
    let width = got.width.max(1);
    for (index, (name, a)) in got.planes.iter().enumerate() {
        let Some(b) = want.plate(name) else {
            c.missing += 1;
            continue;
        };
        let base = plain.plate(name);
        let mut plate = Detail {
            index,
            over1: 0,
            keep: 0,
            rest: 0,
            frame: None,
        };
        for (at, (x, y)) in a.iter().zip(b).enumerate() {
            let d = x.abs_diff(*y);
            c.worst = c.worst.max(d);
            if d > 13 {
                c.over13 += 1;
            }
            if d <= 1 {
                continue;
            }
            c.over1 += 1;
            plate.over1 += 1;
            let smooth = smooth_at(at);
            if *y == 0 {
                c.keep += 1;
                plate.keep += 1;
                let from_plain = base
                    .and_then(|data| data.get(at))
                    .map_or(u8::MAX, |v| x.abs_diff(*v));
                if from_plain <= 1 {
                    c.keep_plain += 1;
                    continue;
                }
                explain.values(plain, at, name, &mut values);
                if values.iter().any(|v| x.abs_diff(*v) <= 1) {
                    c.keep_spot += 1;
                } else if smooth && d <= 13 {
                    c.rest_smooth = c.rest_smooth.max(d);
                } else if explain.transparency {
                    c.keep_mixed += 1;
                } else {
                    c.keep_bad += 1;
                    c.keep_worst = c.keep_worst.max(from_plain);
                    if explain.debug > 0 {
                        explain.debug -= 1;
                        explain.describe(
                            plain,
                            at,
                            index,
                            *x,
                            base.and_then(|d| d.get(at)).copied(),
                            &values,
                        );
                    }
                }
                continue;
            }
            plate.rest = plate.rest.max(d);
            if smooth {
                c.rest_smooth = c.rest_smooth.max(d);
            } else {
                c.rest_flat = c.rest_flat.max(d);
            }
            let (px, py) = (at % width, at / width);
            plate.frame = Some(match plate.frame {
                None => (px, py, px, py),
                Some((x0, y0, x1, y1)) => (x0.min(px), y0.min(py), x1.max(px), y1.max(py)),
            });
        }
        c.rest = c.rest.max(plate.rest);
        if plate.over1 > 0 {
            details.push(plate);
        }
    }
    c.missing += want
        .planes
        .iter()
        .filter(|(n, _)| got.plate(n).is_none())
        .count() as u64;
    c
}

/// Result of a page of `--compare`.
struct Row {
    counts: Counts,
    axial: bool,
    skipped: [usize; 3],
    sources: usize,
    transparency: bool,
}

/// Page `number`: the output against the reference ([`tally`]); `detail` — the directory of PGM
/// `got`/`want`/`plain` of plates with a discrepancy (and a line per plate).
fn compare_page(
    before: &Document,
    after: &Document,
    number: usize,
    detail: Option<&str>,
) -> Result<Row, &'static str> {
    let mut options = Options::new(72);
    options.draft = true;
    options.smooth_mask = true;
    let (Some(Ok(page_in)), Some(Ok(page_out))) = (before.page(number), after.page(number)) else {
        return Err("page");
    };
    let got = render(after, &page_out, &options).map_err(|_| "render_out")?;
    let plain = render(before, &page_in, &options).map_err(|_| "render_in")?;
    let names: Vec<Vec<u8>> = got
        .plates
        .planes
        .iter()
        .map(|p| p.name.as_bytes().to_vec())
        .collect();
    let mut reference = options.clone();
    reference.unavailable = plain
        .plates
        .planes
        .iter()
        .map(|p| p.name.as_bytes().to_vec())
        .filter(|name| !names.contains(name))
        .collect();
    let want = render(before, &page_in, &reference).map_err(|_| "render_ref")?;
    let mut explain = Explain::new(before, &page_in, &options, &reference.unavailable)?;
    let (got_side, want_side, plain_side) = (Side::of(&got), Side::of(&want), Side::of(&plain));
    explain.bind(&plain_side);
    let axial = reaches_axial(before, &page_in) || reaches_axial(after, &page_out);
    let smooth_at = |at: usize| {
        axial
            || [&got.smooth, &want.smooth].iter().any(|mask| {
                mask.as_ref()
                    .is_some_and(|m| m.sources.get(at).copied().flatten().is_some())
            })
    };
    let mut details = Vec::new();
    let counts = tally(
        &got_side,
        &want_side,
        &plain_side,
        &smooth_at,
        &mut explain,
        &mut details,
    );
    if let Some(dir) = detail {
        for plate in details {
            let (name, a) = &got_side.planes[plate.index];
            let label = match process_index(name) {
                Some(_) => String::from_utf8_lossy(name).into_owned(),
                None => format!("plate{}", plate.index),
            };
            let frame = plate.frame.map_or("null".to_string(), |(x0, y0, x1, y1)| {
                format!("[{x0}, {y0}, {x1}, {y1}]")
            });
            println!(
                "{{\"page\": {number}, \"plate\": \"{label}\", \"over1\": {}, \"keep\": {}, \"rest\": {}, \"frame\": {frame}}}",
                plate.over1, plate.keep, plate.rest
            );
            let empty = Vec::new();
            let b = want_side.plate(name).unwrap_or(&empty);
            let base = plain_side.plate(name).unwrap_or(&empty);
            for (side, data) in [("got", a.as_slice()), ("want", b), ("plain", base)] {
                let mut pgm =
                    format!("P5\n{} {}\n255\n", got.plates.width, got.plates.height).into_bytes();
                pgm.extend_from_slice(data);
                let _ = std::fs::write(format!("{dir}/p{number}_{label}_{side}.pgm"), pgm);
            }
        }
    }
    Ok(Row {
        counts,
        axial,
        skipped: [got.skipped.len(), plain.skipped.len(), want.skipped.len()],
        sources: explain.sources.len(),
        transparency: explain.transparency,
    })
}

fn compare(input: &str, output: &str) {
    let (Some(before), Some(after)) = (open_doc(input), open_doc(output)) else {
        println!("{{\"error\": \"open\"}}");
        return;
    };
    let detail = std::env::var("PLATES_DETAIL").ok();
    for number in 1..=before.page_count().max(after.page_count()) {
        let row = match compare_page(&before, &after, number, detail.as_deref()) {
            Ok(row) => row,
            Err(error) => {
                println!("{{\"page\": {number}, \"error\": \"{error}\"}}");
                continue;
            }
        };
        let c = row.counts;
        println!(
            "{{\"page\": {number}, \"worst\": {}, \"over1\": {}, \"over13\": {}, \"keep\": {}, \"keep_plain\": {}, \"keep_spot\": {}, \"keep_mixed\": {}, \"keep_bad\": {}, \"keep_worst\": {}, \"missing\": {}, \"rest\": {}, \"rest_flat\": {}, \"rest_smooth\": {}, \"axial\": {}, \"sources\": {}, \"transparency\": {}, \"skipped\": [{}, {}, {}]}}",
            c.worst,
            c.over1,
            c.over13,
            c.keep,
            c.keep_plain,
            c.keep_spot,
            c.keep_mixed,
            c.keep_bad,
            c.keep_worst,
            c.missing,
            c.rest,
            c.rest_flat,
            c.rest_smooth,
            row.axial,
            row.sources,
            row.transparency,
            row.skipped[0],
            row.skipped[1],
            row.skipped[2]
        );
    }
}

/// `--explain`: the `keep` points of the gs comparison against (b) ([`Explain::values`]) —
/// explained (`spot`), on a page with transparency — `mixed`, otherwise `bad`.
fn explain_points(input: &str, dir: &str) {
    let Some(before) = open_doc(input) else {
        println!("{{\"error\": \"open\"}}");
        return;
    };
    let mut options = Options::new(72);
    options.draft = true;
    let names = |value: &serde_json::Value| -> Vec<Vec<u8>> {
        value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| unhex(item.as_str()?))
                    .collect()
            })
            .unwrap_or_default()
    };
    for number in 1..=before.page_count() {
        let Ok(text) = std::fs::read_to_string(format!("{dir}/p{number}.json")) else {
            continue;
        };
        let (Ok(task), Some(Ok(page))) = (
            serde_json::from_str::<serde_json::Value>(&text),
            before.page(number),
        ) else {
            println!("{{\"page\": {number}, \"error\": \"page\"}}");
            continue;
        };
        let translated = names(&task["translated"]);
        let mut explain = match Explain::new(&before, &page, &options, &translated) {
            Ok(explain) => explain,
            Err(error) => {
                println!("{{\"page\": {number}, \"error\": \"{error}\"}}");
                continue;
            }
        };
        let plain = Side {
            width: 0,
            planes: names(&task["plates"])
                .into_iter()
                .map(|name| {
                    let data = std::fs::read(format!("{dir}/p{number}_{}.raw", hex(&name)))
                        .unwrap_or_default();
                    (name, data)
                })
                .collect(),
        };
        explain.bind(&plain);
        let (mut spot, mut mixed, mut bad) = (0u64, 0u64, 0u64);
        let mut values = Vec::new();
        for point in task["points"].as_array().into_iter().flatten() {
            let (Some(name), Some(at), Some(ink)) = (
                point[0].as_str().and_then(unhex),
                point[1].as_u64(),
                point[2].as_u64(),
            ) else {
                bad += 1;
                continue;
            };
            explain.values(&plain, at as usize, &name, &mut values);
            if values.iter().any(|v| u64::from(*v).abs_diff(ink) <= 1) {
                spot += 1;
            } else if explain.transparency {
                mixed += 1;
            } else {
                bad += 1;
            }
        }
        println!(
            "{{\"page\": {number}, \"spot\": {spot}, \"mixed\": {mixed}, \"bad\": {bad}, \"sources\": {}}}",
            explain.sources.len()
        );
    }
}

/// Synthetic data of the 'background (B)' criterion: correct conversion outputs (the background —
/// process; the background — a converted spot ink; both under one object; the background — DeviceN
/// of two converted ones) — not a single unexplained point; the spoiled ones (the background
/// knocked out by half; the background replaced with a foreign value) — all `keep` points
/// unexplained.
#[cfg(test)]
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::common::{Doc, Page, stream};
    use super::*;

    /// Spot inks A, B (type 2, N 1), Q (N 2), DeviceN `[/A2 /A3]` (type 4: M = (a + b)/2, Y = a)
    /// and DeviceN `[/Cyan /Yellow]` of the output; `/OP` — overprint without `/OPM`, `/T` — `ca`
    /// 0.5.
    fn doc(content: &str) -> Document {
        let resources = "<</ColorSpace <<\
            /A [/Separation /A /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 0 0] /N 1>>] \
            /Q [/Separation /Q /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 0 0] /N 2>>] \
            /B [/Separation /B /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0] /N 1>>] \
            /N [/DeviceN [/A2 /A3] /DeviceCMYK 101 0 R] \
            /BX [/DeviceN [/Cyan /Yellow] /DeviceCMYK 100 0 R]>> \
            /ExtGState <</OP <</OP true /op true>> /T <</ca 0.5 /CA 0.5>>>>>>";
        let page = Page::new(content.as_bytes(), resources).extra(" /MediaBox [0 0 100 100]");
        let four = "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]";
        let bytes = Doc::new(vec![page])
            .obj(100, &stream(four, b"{0 exch 0}"))
            .obj(
                101,
                &stream(four, b"{2 copy add 0.5 mul exch pop exch 0 3 1 roll 0}"),
            )
            .bytes();
        Document::open(Bytes::from(bytes), &Limits::default()).expect("document")
    }

    const TOP_IN: &str = "/OP gs /B cs 1 scn 20 20 60 60 re f\n";
    const TOP_OUT: &str = "/OP gs /BX cs 0.8 0.4 scn 20 20 60 60 re f\n";

    fn counts(input: &str, output: &str) -> Counts {
        let (before, after) = (doc(input), doc(output));
        compare_page(&before, &after, 1, None)
            .expect("comparison")
            .counts
    }

    #[test]
    fn criterion_explains_correct_outputs() {
        let process = "0 1 0 0 k 0 0 100 100 re f\n";
        let spot_in = "/A cs 0.5 scn 0 0 100 100 re f\n";
        let spot_out = "0 0.3 0 0 k 0 0 100 100 re f\n";
        let both_in = "0 1 0 0 k 0 0 50 100 re f\n/A cs 0.5 scn 50 0 50 100 re f\n";
        let both_out = "0 1 0 0 k 0 0 50 100 re f\n0 0.3 0 0 k 50 0 50 100 re f\n";
        let pair_in = "/N cs 0.4 0.8 scn 0 0 100 100 re f\n";
        let pair_out = "0 0.6 0.4 0 k 0 0 100 100 re f\n";
        // (background, input, output, expect (a), expect (b))
        for (what, back_in, back_out, plain, spot) in [
            ("процесс", process, process, true, false),
            ("converted spot ink", spot_in, spot_out, false, true),
            ("both under one object", both_in, both_out, true, true),
            (
                "DeviceN of two converted ones",
                pair_in,
                pair_out,
                false,
                true,
            ),
        ] {
            let c = counts(
                &format!("{back_in}{TOP_IN}"),
                &format!("{back_out}{TOP_OUT}"),
            );
            assert!(c.keep > 0, "{what}: {c:?}");
            assert_eq!((c.keep_bad, c.keep_mixed), (0, 0), "{what}: {c:?}");
            assert_eq!(c.keep_plain + c.keep_spot, c.keep, "{what}: {c:?}");
            assert_eq!(
                (c.keep_plain > 0, c.keep_spot > 0),
                (plain, spot),
                "{what}: {c:?}"
            );
            assert!(c.rest_flat <= 1, "{what}: {c:?}");
        }
    }

    #[test]
    fn criterion_rejects_spoiled_outputs() {
        let process = "0 1 0 0 k 0 0 100 100 re f\n";
        let spot_in = "/A cs 0.5 scn 0 0 100 100 re f\n";
        let spot_out = "0 0.3 0 0 k 0 0 100 100 re f\n";
        let pair_in = "/N cs 0.4 0.8 scn 0 0 100 100 re f\n";
        let pair_out = "0 0.6 0.4 0 k 0 0 100 100 re f\n";
        // A square without overprint: the output M is neither the background nor its conversion.
        for (what, input, output) in [
            (
                "process knocked out by half",
                format!("{process}{TOP_IN}"),
                format!("{process}0.8 0.5 0.4 0 k 20 20 60 60 re f\n"),
            ),
            (
                "spot ink knocked out by half",
                format!("{spot_in}{TOP_IN}"),
                format!("{spot_out}0.8 0.15 0.4 0 k 20 20 60 60 re f\n"),
            ),
            (
                "spot ink replaced by a foreign value",
                format!("{spot_in}{TOP_IN}"),
                format!("{spot_out}0.8 0.9 0.4 0 k 20 20 60 60 re f\n"),
            ),
            (
                "DeviceN: conversion from one component",
                format!("{pair_in}{TOP_IN}"),
                format!("{pair_out}0.8 0.2 0.4 0 k 20 20 60 60 re f\n"),
            ),
        ] {
            let c = counts(&input, &output);
            assert!(c.keep > 0, "{what}: {c:?}");
            assert_eq!(c.keep_bad, c.keep, "{what}: {c:?}");
        }
    }

    /// Transparency: the conversion of a non-linear function under `ca` 0.5 is a mixture equal to
    /// neither (a) nor (b): 'not checked', not 'discrepancy' and not 'matched'.
    #[test]
    fn criterion_transparency_unchecked() {
        let c = counts(
            &format!("q /T gs /Q cs 1 scn 0 0 100 100 re f Q\n{TOP_IN}"),
            &format!("q /T gs 0 0.6 0 0 k 0 0 100 100 re f Q\n{TOP_OUT}"),
        );
        assert!(c.keep > 0, "{c:?}");
        assert_eq!((c.keep_mixed, c.keep_bad), (c.keep, 0), "{c:?}");
    }
}
