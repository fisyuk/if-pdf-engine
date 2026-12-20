//! Stand S1-9 (A5, A6, A10).
//!
//! - `info_stand --json <PDF>` — `data` in JSON for `docs/tasks/S1-9/check.py`; a refusal —
//!   `{"error": {"code", "text"}}`.
//! - `info_stand --list <list> --out <CSV>` — corpus: a line per file right after the file,
//!   resumable (labels already written to the CSV are skipped). A list line is 'path' or
//!   'path<TAB>label'; without a label — the line number. The CSV holds only numbers and codes:
//!   refusals, pages with an error by code, mode A2 (event sets of `census` and `run` per page,
//!   inks of `census` and `inks`), `painted` ⊆ `plates` ∪ `dropped`, two runs, time of `info` and
//!   `inks`.
//! - `info_stand --layers <list> --out <CSV>` — corpus, brief S1-259 P2, K2: `info_request` with
//!   `Request::layer_inks` off and on, alternating, five times each per file; numbers only (the
//!   list's labels, counts, sums, times).
//! - `info_stand --forms <list> --out <CSV>` — corpus, brief S1-261, K1: `info_request` off, with
//!   `Request::forms`, and with `forms` and `forms_hidden`, alternating, five times each per file;
//!   numbers only.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::time::Instant;

use ifpdf_content::{
    Color, ColorSpace, Flow, Interpreter, Options, Paint, PaintKind, Scope, Sink, Src,
};
use ifpdf_info::{Data, InkKind, Limits, info};
use ifpdf_model::{Bytes, Document, Name, Value};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--json", path] => json(path),
        ["--list", list, "--out", out] => stand(list, out),
        ["--layers", list, "--out", out] => layers(list, out),
        ["--forms", list, "--out", out] => forms(list, out),
        _ => {
            eprintln!(
                "info_stand --json <PDF> | --list <list> --out <CSV> | --layers <list> --out <CSV> | --forms <list> --out <CSV>"
            );
            std::process::exit(2);
        }
    }
}

fn open(path: &str) -> Result<Document, (String, String)> {
    let raw = std::fs::read(path).map_err(|error| ("read".to_string(), error.to_string()))?;
    Document::open(Bytes::from(raw), &ifpdf_model::Limits::default())
        .map_err(|error| (error.code().to_string(), error.to_string()))
}

fn json(path: &str) {
    let result = open(path).and_then(|doc| {
        info(&doc, &Limits::default())
            .map_err(|error| (error.code().to_string(), error.to_string()))
    });
    let value = match result {
        Ok(report) => serde_json::to_value(&report.data).unwrap_or_default(),
        Err((code, text)) => serde_json::json!({"error": {"code": code, "text": text}}),
    };
    println!("{value}");
}

// ---- mode A2: event set of a page ----

type Tuple = (
    &'static str,
    String,
    bool,
    bool,
    Vec<String>,
    Option<String>,
    Option<String>,
);

#[derive(Clone, Copy, PartialEq)]
enum Tag {
    Annotation,
    Mask,
    HiddenGlyph,
    Other,
}

#[derive(Default)]
struct Set {
    stack: Vec<Tag>,
    seen: BTreeSet<Tuple>,
}

fn name(name: &Name) -> String {
    ifpdf_info::name(name.as_bytes())
}

fn family(space: &ColorSpace) -> String {
    match space {
        ColorSpace::Indexed { base, .. } => format!("Indexed/{}", family(base)),
        ColorSpace::IccBased { n, .. } => format!("ICCBased {n}"),
        ColorSpace::Pattern { base } => {
            format!("Pattern/{}", base.as_deref().map_or("-".into(), family))
        }
        ColorSpace::Separation { name: n, .. } => format!("Separation {}", name(n)),
        ColorSpace::DeviceN { names, .. } => format!(
            "DeviceN [{}]",
            names.iter().map(name).collect::<Vec<_>>().join(" ")
        ),
        other => other.family().to_string(),
    }
}

fn color(color: &Color<'_>) -> Option<String> {
    match &color.pattern {
        Some(pattern) => match &pattern.shading {
            Some((space, _)) => Some(format!("shading {}", family(space))),
            None if pattern.uncolored => Some(family(&color.space)),
            None => None,
        },
        None => Some(family(&color.space)),
    }
}

fn place(value: &Value) -> String {
    format!("{:?}/{:?}", value.id(), value.holder())
}

impl Sink for Set {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.stack.push(match scope {
            Scope::Annotation { .. } => Tag::Annotation,
            Scope::SoftMask { .. } => Tag::Mask,
            Scope::Glyph { render: 3 | 7, .. } => Tag::HiddenGlyph,
            _ => Tag::Other,
        });
        Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.stack.pop();
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let context = if self.stack.contains(&Tag::Mask) {
            "smask"
        } else if self.stack.contains(&Tag::Annotation) {
            "annotation"
        } else {
            "page"
        };
        let hidden = self.stack.contains(&Tag::HiddenGlyph);
        let state = paint.state;
        let mut colors = Vec::new();
        let mut image = None;
        let mut font_of = None;
        let kind = match &paint.kind {
            PaintKind::Path {
                fill, stroke, clip, ..
            } => {
                if fill.is_some() {
                    colors.extend(color(&state.fill));
                }
                if *stroke {
                    colors.extend(color(&state.stroke).map(|c| format!("stroke {c}")));
                }
                format!("path {} {} {}", fill.is_some(), stroke, clip.is_some())
            }
            PaintKind::Text { font, .. } => {
                let render = state.text.render;
                if font.type3.is_none() {
                    if matches!(render, 0 | 2 | 4 | 6) {
                        colors.extend(color(&state.fill));
                    }
                    if matches!(render, 1 | 2 | 5 | 6) {
                        colors.extend(color(&state.stroke).map(|c| format!("stroke {c}")));
                    }
                }
                font_of = Some(place(&font.value));
                format!("text {render} {}", font.type3.is_some())
            }
            PaintKind::Image(img) => {
                if img.masks.stencil {
                    colors.extend(color(&state.fill));
                } else if let Some(space) = &img.space {
                    colors.push(family(space));
                }
                image = Some(match &img.dict {
                    Src::Value(found) => place(found),
                    Src::Inline(_) => "inline".to_string(),
                });
                format!("image {}", img.masks.stencil)
            }
            PaintKind::Shading { space, .. } => {
                colors.push(family(space));
                "shading".to_string()
            }
        };
        self.seen
            .insert((context, kind, paint.visible, hidden, colors, image, font_of));
        Flow::Continue
    }
}

/// Mode A2 per page: (compared, sets differ, inks differ, `run` refused).
fn a2(doc: &Document, label: &str) -> (u64, u64, u64, u64, f64) {
    let mut out = (0, 0, 0, 0, 0.0);
    let Ok(read) = Interpreter::new(doc, Options::default()) else {
        return out;
    };
    let it = read.value;
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let started = Instant::now();
        let inks = it.inks(&page);
        out.4 += started.elapsed().as_secs_f64();
        let mut full = Set::default();
        if it.run(&page, &mut full).is_err() {
            out.3 += 1;
            continue;
        }
        let mut census = Set::default();
        let Ok(counted) = it.census(&page, &mut census) else {
            out.1 += 1;
            eprintln!("{label}: page {number}: census refused, run did not");
            continue;
        };
        out.0 += 1;
        if full.seen != census.seen {
            out.1 += 1;
            eprintln!("{label}: page {number}: the census and run sets differ");
        }
        if inks.map(|inks| inks.inks).ok() != Some(counted.inks) {
            out.2 += 1;
            eprintln!("{label}: page {number}: census inks ≠ inks");
        }
    }
    out
}

/// `painted` ⊆ `plates` ∪ `dropped` of `spot` and `all`, per page: the number of violations.
fn painted_violations(data: &Data) -> u64 {
    let contains = |groups: &Option<Vec<[u32; 2]>>, page: u32| {
        groups
            .as_ref()
            .is_some_and(|groups| groups.iter().any(|[a, b]| (*a..=*b).contains(&page)))
    };
    let mut violations = 0;
    for ink in &data.inks {
        if ink.kind == InkKind::Process {
            continue;
        }
        for [first, last] in ink.painted.iter().flatten() {
            for page in *first..=*last {
                if !contains(&ink.plates, page) && !contains(&ink.dropped, page) {
                    violations += 1;
                }
            }
        }
    }
    violations
}

fn stand(list: &str, out: &str) {
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let done: BTreeSet<String> = std::fs::read_to_string(out)
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|line| line.split(',').next().map(str::to_string))
        .collect();
    let fresh = !std::path::Path::new(out).exists();
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
    else {
        eprintln!("the CSV does not open: {out}");
        std::process::exit(2);
    };
    if fresh {
        let _ = writeln!(
            file,
            "метка,итог,страниц,ошибки_страниц,предел_вызова,a2_сравнено,a2_наборы,a2_краски,a2_run_отказ,painted_вне,два_прогона,info_с,inks_с,заметок"
        );
    }
    for (index, line) in text.lines().enumerate() {
        let mut fields = line.split('\t');
        let path = fields.next().unwrap_or("").trim();
        if path.is_empty() {
            continue;
        }
        let label = fields
            .next()
            .map_or((index + 1).to_string(), str::to_string);
        if done.contains(&label) {
            continue;
        }
        let row = match open(path) {
            Err((code, _)) => format!("{label},open:{code},,,,,,,,,,,,"),
            Ok(doc) => {
                let started = Instant::now();
                let first = info(&doc, &Limits::default());
                let info_s = started.elapsed().as_secs_f64();
                match first {
                    Err(error) => format!(
                        "{label},info:{},{},,,,,,,,,{info_s:.4},,",
                        error.code(),
                        doc.page_count()
                    ),
                    Ok(report) => {
                        let second = info(&doc, &Limits::default());
                        let same = second.is_ok_and(|second| second.data == report.data);
                        let mut errors: BTreeMap<String, u64> = BTreeMap::new();
                        let mut limit = 0;
                        for page in &report.data.pages {
                            if let Some(error) = &page.error {
                                let count: u64 =
                                    page.numbers.iter().map(|[a, b]| u64::from(b - a + 1)).sum();
                                *errors.entry(error.code.clone()).or_default() += count;
                                if error.code == "info.limit" {
                                    limit += count;
                                }
                            }
                        }
                        let errors: Vec<String> = errors
                            .iter()
                            .map(|(code, n)| format!("{code}:{n}"))
                            .collect();
                        let (compared, sets, inks, refused, inks_s) = a2(&doc, &label);
                        format!(
                            "{label},ok,{},{},{limit},{compared},{sets},{inks},{refused},{},{},{info_s:.4},{inks_s:.4},{}",
                            doc.page_count(),
                            errors.join(";"),
                            painted_violations(&report.data),
                            u8::from(same),
                            report.notes.len()
                        )
                    }
                }
            }
        };
        let _ = writeln!(file, "{row}");
        let _ = file.flush();
    }
}

// ---- brief S1-259 P2, K2: the layer inks over a batch ----

/// The census operators of every page, as `info_request` sets the runs up: with the layers switch
/// off; on, with the second run's on the pages whose first run hid something; those pages.
fn layer_operators(doc: &Document) -> (u64, u64, u64) {
    fn setup<'d>(doc: &'d Document, layers: ifpdf_model::Layers<'d>, on: bool) -> Interpreter<'d> {
        let mut it = Interpreter::with_layers(
            doc,
            layers,
            Options {
                limits: Limits::default().content,
                ..Options::default()
            },
        );
        it.set_gs_reading(true);
        it.set_census_detail(ifpdf_content::CensusDetail::Base);
        it.set_census_layers(on);
        it
    }
    let read = || doc.layers().unwrap_or_else(|_| doc.layers_absent());
    let (off, on, all) = (
        setup(doc, read(), false),
        setup(doc, read(), true),
        setup(doc, doc.layers_ignored(), true),
    );
    let (mut sum_off, mut sum_on, mut twice) = (0u64, 0u64, 0u64);
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        sum_off += off
            .census_measured(&page, &mut ifpdf_content::NoSink)
            .1
            .operators;
        let (first, spent) = on.census_measured(&page, &mut ifpdf_content::NoSink);
        sum_on += spent.operators;
        if first.is_ok_and(|outcome| outcome.hidden_oc) {
            twice += 1;
            sum_on += all
                .census_measured(&page, &mut ifpdf_content::NoSink)
                .1
                .operators;
        }
    }
    (sum_off, sum_on, twice)
}

/// The pages of `data` where an ink is painted but no `layer_inks` set lists it, by name.
fn uncovered(data: &Data) -> u64 {
    let sets = data.layer_inks.as_deref().unwrap_or_default();
    let mut missing = 0u64;
    for ink in &data.inks {
        for [first, last] in ink.painted.iter().flatten() {
            for page in *first..=*last {
                let found = sets.iter().any(|set| {
                    set.inks.iter().any(|entry| {
                        entry.name == ink.name
                            && entry.pages.iter().any(|[a, b]| (*a..=*b).contains(&page))
                    })
                });
                missing += u64::from(!found);
            }
        }
    }
    missing
}

fn median(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times.get(times.len() / 2).copied().unwrap_or_default()
}

fn layers(list: &str, out: &str) {
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let Ok(mut file) = std::fs::File::create(out) else {
        eprintln!("the CSV does not open: {out}");
        std::process::exit(2);
    };
    let _ = writeln!(
        file,
        "label,result,pages,same,uncovered,entries,annotations_oc,operators_off,operators_on,pages_twice,d6_notes,unread_off,unread_on,median_off_s,median_on_s,layers_off_print"
    );
    let cancel = ifpdf_host::Cancel::new();
    for (index, line) in text.lines().enumerate() {
        let mut fields = line.split('\t');
        let path = fields.next().unwrap_or("").trim();
        if path.is_empty() {
            continue;
        }
        let label = fields
            .next()
            .map_or((index + 1).to_string(), str::to_string);
        let doc = match open(path) {
            Ok(doc) => doc,
            Err((code, _)) => {
                let _ = writeln!(file, "{label},open:{code},,,,,,,,,,,,,,");
                continue;
            }
        };
        let off_request = ifpdf_info::Request::default();
        let mut on_request = ifpdf_info::Request::default();
        on_request.layer_inks = true;
        let (mut off_times, mut on_times) = (Vec::new(), Vec::new());
        let (mut off, mut on) = (None, None);
        for _ in 0..5 {
            let started = Instant::now();
            let report = ifpdf_info::info_request(&doc, &off_request, &cancel);
            off_times.push(started.elapsed().as_secs_f64());
            off = Some(report);
            let started = Instant::now();
            let report = ifpdf_info::info_request(&doc, &on_request, &cancel);
            on_times.push(started.elapsed().as_secs_f64());
            on = Some(report);
        }
        let (Some(Ok(off)), Some(Ok(on))) = (off, on) else {
            let _ = writeln!(file, "{label},info:refused,,,,,,,,,,,,,,");
            continue;
        };
        let mut plain = on.clone();
        plain.data.layer_inks = None;
        let same = plain == off;
        let d6 = on
            .notes
            .iter()
            .filter(|note| note.text.contains("layer inks of the page not recorded"))
            .count();
        let mut annotations_oc = 0u64;
        for number in 1..=doc.page_count() {
            if let Some(Ok(page)) = doc.page(number)
                && let Ok(read) = page.annotations()
            {
                annotations_oc += read.value.iter().filter(|a| a.oc().is_some()).count() as u64;
            }
        }
        let (operators_off, operators_on, twice) = layer_operators(&doc);
        let count = |pages: &ifpdf_info::Pages| -> u64 {
            pages.iter().map(|[a, b]| u64::from(b - a + 1)).sum()
        };
        let _ = writeln!(
            file,
            "{label},ok,{},{},{},{},{annotations_oc},{operators_off},{operators_on},{twice},{d6},{},{},{:.4},{:.4},{}",
            doc.page_count(),
            u8::from(same),
            uncovered(&on.data),
            on.data.layer_inks.as_ref().map_or(0, Vec::len),
            count(&off.data.unread),
            count(&on.data.unread),
            median(off_times),
            median(on_times),
            off.data
                .layers
                .iter()
                .filter(|layer| layer.print == ifpdf_info::State::Off)
                .count(),
        );
        let _ = file.flush();
    }
}

// ---- brief S1-261, K1: the forms over a batch ----

/// The census operators of the first runs of every page, as `info_request` sets them up with the
/// forms switch `forms`; with `hidden`, also the operators and the pages of the runs with every
/// optional content shown.
fn form_operators(doc: &Document, forms: bool, hidden: bool) -> (u64, u64, u64) {
    fn setup<'d>(doc: &'d Document, layers: ifpdf_model::Layers<'d>, on: bool) -> Interpreter<'d> {
        let mut it = Interpreter::with_layers(
            doc,
            layers,
            Options {
                limits: Limits::default().content,
                ..Options::default()
            },
        );
        it.set_gs_reading(true);
        it.set_census_detail(ifpdf_content::CensusDetail::Base);
        it.set_census_forms(on);
        it
    }
    let first = setup(
        doc,
        doc.layers().unwrap_or_else(|_| doc.layers_absent()),
        forms,
    );
    let all = setup(doc, doc.layers_ignored(), true);
    let (mut sum, mut second, mut twice) = (0u64, 0u64, 0u64);
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let (outcome, spent) = first.census_measured(&page, &mut ifpdf_content::NoSink);
        sum += spent.operators;
        if hidden && outcome.is_ok_and(|outcome| outcome.hidden_oc) {
            twice += 1;
            second += all
                .census_measured(&page, &mut ifpdf_content::NoSink)
                .1
                .operators;
        }
    }
    (sum, second, twice)
}

/// A note of brief S1-261, D3, D5 or D8: its text, past a page prefix, starts with `forms: `.
fn forms_note(note: &ifpdf_info::Note) -> bool {
    let text = note.text.as_str();
    let rest = match text.split_once(": ") {
        Some((head, rest)) if head.starts_with("page ") => rest,
        _ => text,
    };
    rest.starts_with("forms: ")
}

fn forms(list: &str, out: &str) {
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let Ok(mut file) = std::fs::File::create(out) else {
        eprintln!("the CSV does not open: {out}");
        std::process::exit(2);
    };
    let _ = writeln!(
        file,
        "label,result,pages,same_forms,same_hidden,operators_off,operators_forms,operators_hidden,second_operators,second_pages,forms,placements,piece_info,max_placements,placements_oc,added_hidden,notes,median_off_s,median_forms_s,median_hidden_s"
    );
    let cancel = ifpdf_host::Cancel::new();
    for (index, line) in text.lines().enumerate() {
        let mut fields = line.split('\t');
        let path = fields.next().unwrap_or("").trim();
        if path.is_empty() {
            continue;
        }
        let label = fields
            .next()
            .map_or((index + 1).to_string(), str::to_string);
        let doc = match open(path) {
            Ok(doc) => doc,
            Err((code, _)) => {
                let _ = writeln!(file, "{label},open:{code},,,,,,,,,,,,,,,,,,");
                continue;
            }
        };
        let mut requests = [ifpdf_info::Request::default(); 3];
        requests[1].forms = true;
        requests[2].forms = true;
        requests[2].forms_hidden = true;
        let mut times = [Vec::new(), Vec::new(), Vec::new()];
        let mut reports = [None, None, None];
        for _ in 0..5 {
            for (at, request) in requests.iter().enumerate() {
                let started = Instant::now();
                let report = ifpdf_info::info_request(&doc, request, &cancel);
                times[at].push(started.elapsed().as_secs_f64());
                reports[at] = Some(report);
            }
        }
        let [Some(Ok(off)), Some(Ok(with)), Some(Ok(hidden))] = reports else {
            let _ = writeln!(file, "{label},info:refused,,,,,,,,,,,,,,,,,,");
            continue;
        };
        let same = |report: &ifpdf_info::Report| {
            let mut plain = report.clone();
            plain.data.forms = None;
            plain.notes.retain(|note| !forms_note(note));
            plain == off
        };
        let listed = with.data.forms.as_deref().unwrap_or_default();
        let placements: usize = listed.iter().map(|form| form.placements.len()).sum();
        let ids: BTreeSet<[u32; 2]> = listed.iter().map(|form| form.id).collect();
        let added = hidden
            .data
            .forms
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|form| !ids.contains(&form.id))
            .count();
        let notes = with.notes.iter().filter(|note| forms_note(note)).count()
            + hidden.notes.iter().filter(|note| forms_note(note)).count();
        let (operators_off, ..) = form_operators(&doc, false, false);
        let (operators_forms, ..) = form_operators(&doc, true, false);
        let (operators_hidden, second, twice) = form_operators(&doc, true, true);
        let [time_off, time_forms, time_hidden] = times;
        let _ = writeln!(
            file,
            "{label},ok,{},{},{},{operators_off},{operators_forms},{operators_hidden},{second},{twice},{},{placements},{},{},{},{added},{notes},{:.4},{:.4},{:.4}",
            doc.page_count(),
            u8::from(same(&with)),
            u8::from(same(&hidden)),
            listed.len(),
            listed.iter().filter(|form| form.piece_info).count(),
            listed
                .iter()
                .map(|form| form.placements.len())
                .max()
                .unwrap_or(0),
            listed
                .iter()
                .flat_map(|form| &form.placements)
                .filter(|placed| !placed.oc.is_empty())
                .count(),
            median(time_off),
            median(time_forms),
            median(time_hidden),
        );
        let _ = file.flush();
    }
}
