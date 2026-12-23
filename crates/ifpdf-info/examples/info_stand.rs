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
//!   numbers only. Brief S1-274: `links_ok` (every `FormPlacement::parent` of both reports
//!   resolves) and `depth` (the longest chain of links plus 1).
//! - `info_stand --shown <list> --out <CSV>` — corpus, brief S1-313, K1: `info_request` plain (A),
//!   with `forms` (E), as a viewer asks with layers and forms (C: `layer_inks`, `forms`,
//!   `forms_hidden`) and that with `features_shown` (D), alternating, five times each per file;
//!   `features_shown` alone (B) once, untimed. Numbers only: the relations of the brief (1 holds,
//!   0 broken), counts, medians.
//! - `info_stand --grid <dir>` — brief S1-274, K1: writes the step-and-repeat grids `grid-r.pdf`
//!   (one column and one copy form, repeated) and `grid-d.pdf` (a form per placement) into `dir`.
#[path = "../tests/common/mod.rs"]
mod common;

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
        ["--shown", list, "--out", out] => shown(list, out),
        ["--grid", dir] => grid(dir),
        _ => {
            eprintln!(
                "info_stand --json <PDF> | --list <list> --out <CSV> | --layers <list> --out <CSV> | --forms <list> --out <CSV> | --shown <list> --out <CSV> | --grid <dir>"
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
    note_of(note, "forms: ")
}

/// The text of `note`, past a page prefix, starts with `start`.
fn note_of(note: &ifpdf_info::Note, start: &str) -> bool {
    let text = note.text.as_str();
    let rest = match text.split_once(": ") {
        Some((head, rest)) if head.starts_with("page ") => rest,
        _ => text,
    };
    rest.starts_with(start)
}

/// The links of `forms` (brief S1-274): the longest chain of `FormPlacement::parent` plus 1 (0
/// without placements), or `None` when a link names no other form's entry, an index past its
/// `placements`, a placement on another page, or closes a cycle.
fn links(forms: &[ifpdf_info::FormData]) -> Option<usize> {
    let at: BTreeMap<[u32; 2], usize> = forms
        .iter()
        .enumerate()
        .map(|(index, form)| (form.id, index))
        .collect();
    let mut up: Vec<Vec<Option<(usize, usize)>>> = Vec::with_capacity(forms.len());
    for form in forms {
        let mut row = Vec::with_capacity(form.placements.len());
        for placed in &form.placements {
            row.push(match &placed.parent {
                None => None,
                Some(parent) => {
                    let entry = at.get(&parent.form).copied()?;
                    let enclosing = forms.get(entry)?.placements.get(parent.placement)?;
                    if parent.form == form.id || enclosing.page != placed.page {
                        return None;
                    }
                    Some((entry, parent.placement))
                }
            });
        }
        up.push(row);
    }
    let total: usize = up.iter().map(Vec::len).sum();
    // 0: not yet known.
    let mut depth: Vec<Vec<usize>> = up.iter().map(|row| vec![0; row.len()]).collect();
    let mut deepest = 0;
    for start in 0..forms.len() {
        for first in 0..up[start].len() {
            let mut chain = Vec::new();
            let mut next = Some((start, first));
            let mut known = 0;
            while let Some((form, placement)) = next {
                if depth[form][placement] != 0 {
                    known = depth[form][placement];
                    break;
                }
                if chain.len() > total {
                    return None;
                }
                chain.push((form, placement));
                next = up[form][placement];
            }
            for (steps, (form, placement)) in chain.iter().rev().enumerate() {
                depth[*form][*placement] = known + steps + 1;
            }
            deepest = deepest.max(depth[start][first]);
        }
    }
    Some(deepest)
}

fn forms(list: &str, out: &str) {
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let Ok(mut file) = std::fs::File::create(out) else {
        eprintln!("the CSV does not open: {out}");
        std::process::exit(2);
    };
    let _ = writeln!(
        file,
        "label,result,pages,same_forms,same_hidden,operators_off,operators_forms,operators_hidden,second_operators,second_pages,forms,placements,piece_info,max_placements,placements_oc,added_hidden,notes,median_off_s,median_forms_s,median_hidden_s,links_ok,depth"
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
                let _ = writeln!(file, "{label},open:{code},,,,,,,,,,,,,,,,,,,,");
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
            let _ = writeln!(file, "{label},info:refused,,,,,,,,,,,,,,,,,,,,");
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
        let depth = links(listed);
        let links_ok =
            depth.is_some() && links(hidden.data.forms.as_deref().unwrap_or_default()).is_some();
        let (operators_off, ..) = form_operators(&doc, false, false);
        let (operators_forms, ..) = form_operators(&doc, true, false);
        let (operators_hidden, second, twice) = form_operators(&doc, true, true);
        let [time_off, time_forms, time_hidden] = times;
        let _ = writeln!(
            file,
            "{label},ok,{},{},{},{operators_off},{operators_forms},{operators_hidden},{second},{twice},{},{placements},{},{},{},{added},{notes},{:.4},{:.4},{:.4},{},{}",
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
            u8::from(links_ok),
            depth.unwrap_or(0),
        );
        let _ = file.flush();
    }
}

// ---- brief S1-313, K1: the features with every layer shown and the print verdicts ----

/// The pages whose first run says optional content hides something.
fn hiding_pages(doc: &Document) -> BTreeSet<u32> {
    let mut first = Interpreter::with_layers(
        doc,
        doc.layers().unwrap_or_else(|_| doc.layers_absent()),
        Options {
            limits: Limits::default().content,
            ..Options::default()
        },
    );
    first.set_gs_reading(true);
    first.set_census_detail(ifpdf_content::CensusDetail::Base);
    (1..=doc.page_count())
        .filter(|number| {
            doc.page(*number).is_some_and(|page| {
                page.is_ok_and(|page| {
                    first
                        .census(&page, &mut ifpdf_content::NoSink)
                        .is_ok_and(|outcome| outcome.hidden_oc)
                })
            })
        })
        .filter_map(|number| u32::try_from(number).ok())
        .collect()
}

/// The placements of `hidden` whose entries all print are, form by form, those of `with`: ids,
/// order, page and `oc` equal, each matrix entry within 1e-9 × (1 + |value|).
fn printed_placements(hidden: &Data, with: &Data) -> bool {
    let mut left = hidden.forms.clone().unwrap_or_default();
    for form in &mut left {
        form.placements
            .retain(|placed| placed.oc.iter().all(|entry| entry.printed == Some(true)));
    }
    left.retain(|form| !form.placements.is_empty());
    let right = with.forms.as_deref().unwrap_or_default();
    left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| {
            a.id == b.id
                && a.placements.len() == b.placements.len()
                && a.placements.iter().zip(&b.placements).all(|(a, b)| {
                    a.page == b.page
                        && a.oc == b.oc
                        && a.matrix
                            .iter()
                            .zip(&b.matrix)
                            .all(|(a, b)| (a - b).abs() <= 1e-9 * (1.0 + a.abs()))
                })
        })
}

fn shown(list: &str, out: &str) {
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let Ok(mut file) = std::fs::File::create(out) else {
        eprintln!("the CSV does not open: {out}");
        std::process::exit(2);
    };
    let _ = writeln!(
        file,
        "label,result,pages,b_is_a,d_is_c,c_is_a,shown_equal,shown_pages,contains,placements,pages_shown,gain_image,gain_smask,gain_tiling,null_lists,oc_entries,expression,printed_false,printed_null,median_a_s,median_e_s,median_c_s,median_d_s"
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
        let empty = ",".repeat(21);
        let doc = match open(path) {
            Ok(doc) => doc,
            Err((code, _)) => {
                let _ = writeln!(file, "{label},open:{code}{empty}");
                continue;
            }
        };
        // A, E, C, D.
        let mut requests = [ifpdf_info::Request::default(); 4];
        requests[1].forms = true;
        for request in &mut requests[2..] {
            request.layer_inks = true;
            request.forms = true;
            request.forms_hidden = true;
        }
        requests[3].features_shown = true;
        let mut times: [Vec<f64>; 4] = Default::default();
        let mut reports = [None, None, None, None];
        for _ in 0..5 {
            for (at, request) in requests.iter().enumerate() {
                let started = Instant::now();
                let report = ifpdf_info::info_request(&doc, request, &cancel);
                times[at].push(started.elapsed().as_secs_f64());
                reports[at] = Some(report);
            }
        }
        let mut alone = ifpdf_info::Request::default();
        alone.features_shown = true;
        let b = ifpdf_info::info_request(&doc, &alone, &cancel);
        let ([Some(Ok(a)), Some(Ok(e)), Some(Ok(c)), Some(Ok(d))], Ok(b)) = (reports, b) else {
            let _ = writeln!(file, "{label},info:refused{empty}");
            continue;
        };
        let without = |report: &ifpdf_info::Report| {
            let mut plain = report.clone();
            plain.data.features_shown = None;
            plain.notes.retain(|note| !note_of(note, "features: "));
            plain
        };
        let mut c_plain = c.clone();
        c_plain.data.layer_inks = None;
        c_plain.data.forms = None;
        c_plain
            .notes
            .retain(|note| !forms_note(note) && !note_of(note, "layer inks"));
        let entries = b.data.features_shown.as_deref().unwrap_or_default();
        let printed = |page: u32| -> &[String] {
            a.data
                .pages
                .iter()
                .find(|entry| entry.numbers.iter().any(|[x, y]| (*x..=*y).contains(&page)))
                .and_then(|entry| entry.features.as_deref())
                .unwrap_or_default()
        };
        let mut pages = BTreeSet::new();
        let (mut contains, mut nulls, mut gains) = (true, 0usize, [0usize; 3]);
        for entry in entries {
            nulls += usize::from(entry.features.is_none());
            for page in entry.pages.iter().flat_map(|[x, y]| *x..=*y) {
                pages.insert(page);
                let Some(full) = &entry.features else {
                    continue;
                };
                let printed = printed(page);
                contains &= printed.iter().all(|name| full.contains(name));
                let gained = |test: &dyn Fn(&str) -> bool| {
                    usize::from(
                        full.iter()
                            .any(|name| test(name) && !printed.contains(name)),
                    )
                };
                gains[0] += gained(&|name| name == "image_interpolate");
                gains[1] += gained(&|name| name == "image_smask_interpolate");
                gains[2] += gained(&|name| name.starts_with("tiling_"));
            }
        }
        let mut oc: Vec<&ifpdf_info::FormOc> = Vec::new();
        for form in c.data.forms.iter().flatten() {
            for entry in form.placements.iter().flat_map(|placed| &placed.oc) {
                if !oc.contains(&entry) {
                    oc.push(entry);
                }
            }
        }
        let count = |test: &dyn Fn(&ifpdf_info::FormOc) -> bool| {
            oc.iter().filter(|entry| test(entry)).count()
        };
        let [time_a, time_e, time_c, time_d] = times;
        let _ = writeln!(
            file,
            "{label},ok,{},{},{},{},{},{},{},{},{},{},{},{},{nulls},{},{},{},{},{:.4},{:.4},{:.4},{:.4}",
            doc.page_count(),
            u8::from(without(&b) == a),
            u8::from(without(&d) == c),
            u8::from(c_plain == a),
            u8::from(b.data.features_shown == d.data.features_shown),
            u8::from(pages == hiding_pages(&doc)),
            u8::from(contains),
            u8::from(printed_placements(&c.data, &e.data)),
            pages.len(),
            gains[0],
            gains[1],
            gains[2],
            oc.len(),
            count(&|entry| entry.expression),
            count(&|entry| entry.printed == Some(false)),
            count(&|entry| entry.printed.is_none()),
            median(time_a),
            median(time_e),
            median(time_c),
            median(time_d),
        );
        let _ = file.flush();
    }
}

// ---- brief S1-274, K1: the step-and-repeat grids ----

/// A form of the grids: `/BBox [0 0 width height]`, its `/XObject` resources and its content.
fn grid_form(
    width: u32,
    height: u32,
    extra: &str,
    xobjects: &[(String, u32)],
    body: &str,
) -> Vec<u8> {
    let names: Vec<String> = xobjects
        .iter()
        .map(|(name, number)| format!("/{name} {number} 0 R"))
        .collect();
    common::stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 {width} {height}]{extra} /Resources <</XObject <<{}>>>>",
            names.join(" ")
        ),
        body.as_bytes(),
    )
}

/// A copy of the grids: `/Matrix [1 0 0 1 1 1]` and 100 rectangles, each in its own CMYK; `seed`
/// varies the values from copy to copy.
fn grid_copy(seed: usize) -> Vec<u8> {
    let mut body = String::new();
    for rectangle in 0..100usize {
        let value = |step: usize| ((rectangle * step + seed) % 101) as f64 / 100.0;
        body.push_str(&format!(
            "{:.2} {:.2} {:.2} {:.2} k {} {} 0.1 0.1 re f\n",
            value(13),
            value(17),
            value(19),
            value(23),
            1 + rectangle % 10,
            1 + rectangle / 10
        ));
    }
    grid_form(12, 12, " /Matrix [1 0 0 1 1 1]", &[], &body)
}

/// The grid: the sheet `S` at the page, three blocks, 10 columns per block, 49 copies per column
/// (1504 placements, depth 4). `distinct`: every column and copy placement paints its own form.
fn grid_bytes(distinct: bool) -> Vec<u8> {
    const SHEET: u32 = 100;
    let mut doc = common::Doc::new(vec![
        common::Page::new(b"q 1 0 0 1 10 10 cm /S Do Q", "<</XObject <</S 100 0 R>>>>")
            .extra(" /MediaBox [0 0 2000 2000]"),
    ]);
    let blocks = [SHEET + 1, SHEET + 2, SHEET + 3];
    doc = doc.obj(
        SHEET,
        &grid_form(
            1990,
            1990,
            "",
            &[
                ("B1".to_string(), blocks[0]),
                ("B2".to_string(), blocks[1]),
                ("B3".to_string(), blocks[2]),
            ],
            "q /B1 Do Q q 1 0 0 1 600 0 cm /B2 Do Q q 0 1 -1 0 1800 0 cm /B3 Do Q",
        ),
    );
    let mut next = SHEET + 4;
    let mut take = || {
        let number = next;
        next += 1;
        number
    };
    let mut copies = 0usize;
    // grid-r: one column form and one copy form.
    let shared = (!distinct).then(|| (take(), take()));
    if let Some((column, copy)) = shared {
        let body: String = (0..49)
            .map(|i| format!("q 1 0 0 1 0 {} cm /U Do Q ", 12 * i))
            .collect();
        doc = doc
            .obj(
                column,
                &grid_form(20, 600, "", &[("U".to_string(), copy)], &body),
            )
            .obj(copy, &grid_copy(0));
    }
    for block in blocks {
        let mut columns = Vec::new();
        let mut body = String::new();
        for j in 0..10 {
            let (name, column) = match shared {
                Some((column, _)) => ("C".to_string(), column),
                None => (format!("C{j}"), take()),
            };
            body.push_str(&format!("q 1 0 0 1 {} 0 cm /{name} Do Q ", 20 * j));
            if !columns.iter().any(|(_, number)| *number == column) {
                columns.push((name, column));
            }
            if shared.is_none() {
                let mut own = Vec::new();
                let mut text = String::new();
                for i in 0..49 {
                    let copy = take();
                    copies += 1;
                    text.push_str(&format!("q 1 0 0 1 0 {} cm /U{i} Do Q ", 12 * i));
                    own.push((format!("U{i}"), copy));
                    doc = doc.obj(copy, &grid_copy(copies));
                }
                doc = doc.obj(column, &grid_form(20, 600, "", &own, &text));
            }
        }
        doc = doc.obj(block, &grid_form(600, 600, "", &columns, &body));
    }
    doc.bytes()
}

fn grid(dir: &str) {
    for (name, distinct) in [("grid-r.pdf", false), ("grid-d.pdf", true)] {
        let path = std::path::Path::new(dir).join(name);
        if let Err(error) = std::fs::write(&path, grid_bytes(distinct)) {
            eprintln!("{}: {error}", path.display());
            std::process::exit(2);
        }
    }
}
