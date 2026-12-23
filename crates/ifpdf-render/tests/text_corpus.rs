//! The fonts of the ready corpus pages with text: a dry run of `Fonts::program` (without a
//! render) and the count of fonts when a page is rendered.
//!
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test text_corpus -- --ignored --nocapture --test-threads=1
//! ```
//!
//! For the report, only numbers and the labels `<sha256, 12>-p<N>`: no names of fonts and files.
//!

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_content::{Flow, Font, FontKind, Interpreter, Paint, PaintKind, Sink};
use ifpdf_font::{Fonts, Library, Limits, Refusal};
use ifpdf_render::{Error, render};

/// The fonts of the page's text shows: by the `Arc` object (the same dictionary is the same `Arc`).
#[derive(Default)]
struct Shown {
    fonts: Vec<Arc<Font>>,
    seen: BTreeSet<usize>,
}

impl Sink for Shown {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, .. } = &paint.kind
            && self.seen.insert(Arc::as_ptr(font) as *const () as usize)
        {
            self.fonts.push(Arc::clone(font));
        }
        Flow::Continue
    }
}

/// The rows of `ready.tsv`: path, page, label `<sha256, 12>-p<N>`.
fn ready() -> Vec<(String, usize, String)> {
    let root = gsref::cli::main_checkout().expect("the main copy");
    let list = root.join("corpus-private/s118/ready.tsv");
    let text = std::fs::read_to_string(&list).expect("corpus-private/s118/ready.tsv");
    text.lines()
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            let page: usize = c[2].parse().unwrap();
            (c[0].to_string(), page, format!("{}-p{page}", &c[4][..12]))
        })
        .collect()
}

/// The kind of failure for the count.
fn kind(refusal: &Refusal) -> &'static str {
    match refusal {
        Refusal::Unmapped(_) => "Unmapped",
        Refusal::Broken(_) => "Broken",
        Refusal::GsOnly(_) => "GsOnly",
        Refusal::CMap(_) => "CMap",
        Refusal::Later(_) => "Later",
        Refusal::Limit { .. } => "Limit",
        Refusal::Pdf(_) => "Pdf",
    }
}

/// The largest value and where.
#[derive(Default)]
struct Max(u64, String);

impl Max {
    fn put(&mut self, v: u64, at: &str) {
        if v > self.0 {
            self.0 = v;
            self.1 = at.to_string();
        }
    }
}

/// A7: all the font programs of the ready pages with text pass through `Fonts::program`; the number
/// of faces, failures by kinds, substitutions; then a page render at 300 ppi: the largest `loads`,
/// `sizes`, opcodes and bytecode runs, the font memory per page. The time of the dry run is the
/// font load time of the page (A11).
#[test]
#[ignore]
fn ready_fonts_dry_run() {
    let rows = ready();
    let limits = Limits::default();
    let mut faces = 0u64;
    let mut type3 = 0u64;
    let mut refusals: BTreeMap<(&'static str, String), u64> = BTreeMap::new();
    let mut substitutes: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut mismatched = 0u64;
    let mut formats: BTreeMap<String, u64> = BTreeMap::new();
    let mut fonts_total = 0u64;
    // Fonts are counted by document: an object on another page of the same file is the same font.
    let mut counted: BTreeSet<(String, String)> = BTreeSet::new();
    let (mut loads, mut sizes, mut opcodes, mut runs, mut memory, mut programs) = (
        Max::default(),
        Max::default(),
        Max::default(),
        Max::default(),
        Max::default(),
        Max::default(),
    );
    let mut load_time = (Duration::ZERO, String::new());
    let mut load_total = Duration::ZERO;
    let mut errors = Vec::new();
    let mut not_ready: BTreeMap<String, u64> = BTreeMap::new();
    for (path, number, label) in &rows {
        let bytes = std::fs::read(path).unwrap();
        let doc = open(&bytes);
        let page = doc.page(*number).unwrap().unwrap();
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .unwrap()
            .value;
        let mut shown = Shown::default();
        if let Err(e) = interpreter.run(&page, &mut shown) {
            errors.push(format!("{label}: прогон {}", e.code()));
            continue;
        }
        let library = Library::new(&limits.freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &library, &limits).unwrap();
        let start = Instant::now();
        for font in &shown.fonts {
            if font.kind == FontKind::Type3 {
                type3 += 1;
                continue;
            }
            let outcome = fonts.program(font);
            // The font key in the document is its dictionary (`Debug` of the value: no names in the
            // report).
            let key = (
                label.split('-').next().unwrap().to_string(),
                format!("{:?}", font.value),
            );
            let first = counted.insert(key);
            if first {
                fonts_total += 1;
            }
            match outcome {
                Ok(program) => {
                    if first {
                        faces += 1;
                        *formats
                            .entry(format!(
                                "{:?}{}",
                                program.format,
                                if program.cid { " CID" } else { "" }
                            ))
                            .or_default() += 1;
                        if let Some(file) = program.substitute {
                            *substitutes.entry(file).or_default() += 1;
                        }
                        mismatched += u64::from(program.mismatch);
                    }
                }
                Err(refusal) => {
                    if first {
                        let why = match &refusal {
                            Refusal::Unmapped(_) => String::new(),
                            other => other.to_string(),
                        };
                        *refusals.entry((kind(&refusal), why)).or_default() += 1;
                    }
                }
            }
        }
        let took = start.elapsed();
        load_total += took;
        if took > load_time.0 {
            load_time = (took, label.clone());
        }
        match render(&doc, &page, &common::gs_options(300)) {
            Ok(r) => {
                let f = r.spent.fonts;
                loads.put(f.loads, label);
                sizes.put(f.sizes, label);
                opcodes.put(f.opcodes, label);
                runs.put(f.runs, label);
                memory.put(f.memory, label);
                programs.put(f.programs, label);
            }
            Err(Error::NotReady(missing)) => {
                // Kinds of failure without font names (A12): only the task, the features and the
                // number of kinds.
                for m in missing {
                    let features: Vec<&str> = m.features.iter().map(|f| f.name()).collect();
                    *not_ready
                        .entry(format!(
                            "{}: {} (видов {})",
                            m.task,
                            features.join(", "),
                            m.kinds.len()
                        ))
                        .or_default() += 1;
                }
            }
            Err(e) => errors.push(format!("{label}: {}", e.code())),
        }
    }
    eprintln!(
        "A7: pages {}, fonts (by document) {fonts_total}, faces {faces}, Type 3 (shows) {type3}",
        rows.len()
    );
    for (format, n) in &formats {
        eprintln!("A7: face {format}: {n}");
    }
    for ((kind, why), n) in &refusals {
        eprintln!("A7: refusal {kind} {why}: {n}");
    }
    for (file, n) in &substitutes {
        eprintln!("A7: substitution {file}: {n}");
    }
    eprintln!("A7: type not by key: {mismatched}");
    let limits = ifpdf_render::FontLimits::default();
    for (what, max, limit) in [
        ("loads", &loads, limits.loads),
        ("sizes", &sizes, limits.sizes),
        ("opcodes", &opcodes, limits.opcodes),
        ("runs", &runs, 0),
        ("memory", &memory, limits.memory as u64),
        ("programs", &programs, limits.programs),
    ] {
        let margin = if limit > 0 {
            format!("{}×", limit / max.0.max(1))
        } else {
            "-".into()
        };
        eprintln!(
            "A7: largest {what}\t{}\tlimit {limit}\tmargin {margin}\t{}",
            max.0, max.1
        );
    }
    eprintln!(
        "A11: loading the fonts of a page (a dry run): largest {:.1} ms ({}), on average {:.2} ms",
        load_time.0.as_secs_f64() * 1e3,
        load_time.1,
        load_total.as_secs_f64() * 1e3 / rows.len().max(1) as f64
    );
    for (what, n) in &not_ready {
        eprintln!("A7: not supported at 300 ppi: {what}: {n}");
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// The value after dereferencing references (not deeper than 8).
fn deref(
    doc: &ifpdf_model::Document,
    value: Option<ifpdf_model::Value>,
) -> Option<ifpdf_model::Value> {
    let mut value = value?;
    for _ in 0..8 {
        match value.object() {
            Some(ifpdf_model::Object::Ref(id)) => value = doc.value(*id).ok()??,
            _ => return Some(value),
        }
    }
    None
}

/// The `FontFile3` program of a CIDFontType0 descendant of a Type0, decompressed.
fn cid_type0_program(doc: &ifpdf_model::Document, font: &Font) -> Option<Vec<u8>> {
    let descendant = deref(doc, deref(doc, font.value.key(b"DescendantFonts"))?.item(0))?;
    let subtype = deref(doc, descendant.key(b"Subtype"))?;
    if subtype.object().and_then(ifpdf_model::Object::as_name) != Some(b"CIDFontType0") {
        return None;
    }
    let descriptor = deref(doc, descendant.key(b"FontDescriptor"))?;
    let program = deref(doc, descriptor.key(b"FontFile3"))?;
    let stream = program.stream()?;
    let mut data = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(64 << 20);
    doc.decode(stream, 64 << 20, &mut work, |b| data.extend_from_slice(b))
        .ok()?;
    Some(data)
}

/// A fractional number in `/W` of a CIDFontType0 descendant of a Type0 (gs reads it as `f32`); not
/// CIDFontType0 gives `None`.
fn cid_type0_fractional_w(doc: &ifpdf_model::Document, font: &Font) -> Option<bool> {
    let descendant = deref(doc, deref(doc, font.value.key(b"DescendantFonts"))?.item(0))?;
    let subtype = deref(doc, descendant.key(b"Subtype"))?;
    if subtype.object().and_then(ifpdf_model::Object::as_name) != Some(b"CIDFontType0") {
        return None;
    }
    let fractional = |v: &ifpdf_model::Value| matches!(v.object(), Some(ifpdf_model::Object::Real(r)) if r.value().fract() != 0.0);
    let Some(w) = deref(doc, descendant.key(b"W")) else {
        return Some(false);
    };
    for i in 0.. {
        let Some(item) = deref(doc, w.item(i)) else {
            break;
        };
        if fractional(&item) {
            return Some(true);
        }
        for j in 0.. {
            let Some(inner) = deref(doc, item.item(j)) else {
                break;
            };
            if fractional(&inner) {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// The matrix as numbers (A12: numbers only).
fn matrix_text(m: &Option<Option<[f64; 6]>>) -> String {
    match m {
        None => "нет".into(),
        Some(None) => "битая".into(),
        Some(Some(v)) => format!(
            "[{}]",
            v.iter()
                .map(|x| format!("{x}"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    }
}

/// A program is counted by content; pages are where its font is shown. Also the CIDFontType0 fonts
/// with a fractional number in `/W` (item 2). Numbers only.
///
///
///
///
/// ```sh
/// cargo test --release -p ifpdf-render --test text_corpus cid_font_matrices -- --ignored --nocapture
/// ```
#[test]
#[ignore]
fn cid_font_matrices() {
    use std::hash::{Hash, Hasher};
    let root = gsref::cli::main_checkout().expect("the main copy");
    let text = std::fs::read_to_string(root.join("corpus-private/s118/pages.tsv"))
        .expect("corpus-private/s118/pages.tsv");
    let mut files: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for line in text.lines() {
        let c: Vec<&str> = line.split('\t').collect();
        files
            .entry(c[0].to_string())
            .or_default()
            .push(c[2].parse().unwrap());
    }
    let ready: BTreeSet<(String, usize)> = ready()
        .into_iter()
        .map(|(path, page, _)| (path, page))
        .collect();
    // CIDFontType0 fonts with a fractional `/W` (item 2): (shows, pages, ready pages).
    let mut fractional = (0u64, 0u64, 0u64);
    let limits = Limits::default();
    // The kind of program → (programs, pages); a program is by the hash of its content.
    let mut classes: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut seen: BTreeSet<(u64, usize)> = BTreeSet::new();
    let (mut pages, mut errors, mut shown_cid) = (0u64, 0u64, 0u64);
    for (path, numbers) in &files {
        let bytes = std::fs::read(path).unwrap();
        let doc = open(&bytes);
        for number in numbers {
            pages += 1;
            let Some(Ok(page)) = doc.page(*number) else {
                errors += 1;
                continue;
            };
            let Ok(interpreter) = Interpreter::new(&doc, ifpdf_content::Options::default()) else {
                errors += 1;
                continue;
            };
            let mut shown = Shown::default();
            if interpreter.value.run(&page, &mut shown).is_err() {
                errors += 1;
            }
            let library = Library::new(&limits.freetype).unwrap();
            let mut fonts = Fonts::new(&doc, &library, &limits).unwrap();
            let mut on_page: BTreeSet<String> = BTreeSet::new();
            let mut fractional_here = false;
            for font in &shown.fonts {
                if font.kind != FontKind::Type0 {
                    continue;
                }
                if cid_type0_fractional_w(&doc, font) == Some(true) {
                    fractional.0 += 1;
                    fractional_here = true;
                }
                let Some(data) = cid_type0_program(&doc, font) else {
                    continue;
                };
                shown_cid += 1;
                let Some((ros, top, fds)) = ifpdf_font::probe::font_matrices(&data) else {
                    continue;
                };
                let with = fds.iter().filter(|m| matches!(m, Some(Some(_)))).count();
                let mut fd_values: BTreeSet<String> = fds.iter().map(matrix_text).collect();
                if fd_values.len() > 4 {
                    fd_values = [format!("{} разных", fd_values.len())].into();
                }
                let outcome = match fonts.program(font) {
                    Ok(p) => format!("матрица символа {}", matrix_text(&Some(Some(p.matrix)))),
                    Err(r) => format!("отказ {} ({r})", kind(&r)),
                };
                let class = format!(
                    "{}; верхний {}; FD {} (с FontMatrix {with}): {}; {outcome}",
                    if ros { "CID-keyed" } else { "без ROS" },
                    matrix_text(&top),
                    fds.len(),
                    fd_values.into_iter().collect::<Vec<_>>().join(", "),
                );
                let mut h = std::collections::hash_map::DefaultHasher::new();
                data.hash(&mut h);
                let entry = classes.entry(class.clone()).or_default();
                if seen.insert((h.finish(), data.len())) {
                    entry.0 += 1;
                }
                if on_page.insert(class) {
                    entry.1 += 1;
                }
            }
            if fractional_here {
                fractional.1 += 1;
                fractional.2 += u64::from(ready.contains(&(path.clone(), *number)));
            }
        }
    }
    eprintln!(
        "item 1: pages {pages}, files {}, shows of CIDFontType0 fonts with FontFile3 {shown_cid}, run errors {errors}",
        files.len()
    );
    for (class, (n, p)) in &classes {
        eprintln!("item 1: {class}: programs {n}, pages {p}");
    }
    eprintln!(
        "item 2: CIDFontType0 with a fractional /W: font shows {}, pages {}, of them ready with text {}",
        fractional.0, fractional.1, fractional.2
    );
}
