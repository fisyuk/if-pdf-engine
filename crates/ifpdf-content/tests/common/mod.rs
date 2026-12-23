//! Common to the interpreter tests: the PDF builder, a sink with event recording, a
//! Ghostscript `tiffsep` run.
#![allow(dead_code)]

pub mod cases;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use ifpdf_content::{
    Flow, GlyphGs, Interpreter, Operator, Options, Outcome, Paint, PaintKind, Scope, Sink, Span,
};
use ifpdf_model::{Bytes, Document, Error, Limits};

/// A stream: the dictionary `dict` and the data.
pub fn stream(dict: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = b"<<".to_vec();
    out.extend_from_slice(dict);
    out.extend_from_slice(format!(" /Length {}>>stream\n", data.len()).as_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A file from bodies: the catalog `root`, the xref table, the trailer.
pub fn build(objects: &BTreeMap<u32, Vec<u8>>, trailer_extra: &[u8]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let size = objects.keys().max().map_or(1, |max| max + 1);
    let mut offsets = BTreeMap::new();
    for (number, body) in objects {
        offsets.insert(*number, out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
    out.extend_from_slice(b"0000000000 65535 f\r\n");
    for number in 1..size {
        match offsets.get(&number) {
            Some(offset) => out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f\r\n"),
        }
    }
    out.extend_from_slice(format!("trailer\n<</Size {size} /Root 1 0 R").as_bytes());
    out.extend_from_slice(trailer_extra);
    out.extend_from_slice(format!(">>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

/// A Separation with a type 2 function into DeviceCMYK.
pub fn sep(name: &str, c1: &str) -> Vec<u8> {
    format!(
        "[/Separation /{name} /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N 1>>]"
    )
    .into_bytes()
}

/// One page, as `mk.page`: 1 the catalog, 2 the node, 3 the page, 4 the content (or the parts 40,
/// 41, …), then `objs`.
#[derive(Clone)]
pub struct Page {
    pub content: Vec<Vec<u8>>,
    pub resources: Vec<u8>,
    pub objects: BTreeMap<u32, Vec<u8>>,
    pub page_extra: Vec<u8>,
    pub catalog_extra: Vec<u8>,
    pub size: u32,
}

impl Page {
    pub fn new(content: &[u8], resources: &[u8]) -> Page {
        Page {
            content: vec![content.to_vec()],
            resources: resources.to_vec(),
            objects: BTreeMap::new(),
            page_extra: Vec::new(),
            catalog_extra: Vec::new(),
            size: 100,
        }
    }

    pub fn parts(parts: &[&[u8]], resources: &[u8]) -> Page {
        let mut page = Page::new(b"", resources);
        page.content = parts.iter().map(|part| part.to_vec()).collect();
        page
    }

    pub fn obj(mut self, number: u32, body: &[u8]) -> Page {
        self.objects.insert(number, body.to_vec());
        self
    }

    pub fn objs(mut self, list: &[(u32, Vec<u8>)]) -> Page {
        for (number, body) in list {
            self.objects.insert(*number, body.clone());
        }
        self
    }

    pub fn page_extra(mut self, extra: &[u8]) -> Page {
        self.page_extra = extra.to_vec();
        self
    }

    pub fn catalog_extra(mut self, extra: &[u8]) -> Page {
        self.catalog_extra = extra.to_vec();
        self
    }

    pub fn size(mut self, size: u32) -> Page {
        self.size = size;
        self
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut objects = BTreeMap::new();
        let mut catalog = b"<</Type /Catalog /Pages 2 0 R".to_vec();
        catalog.extend_from_slice(&self.catalog_extra);
        catalog.extend_from_slice(b">>");
        objects.insert(1, catalog);
        objects.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
        let contents = if self.content.len() == 1 {
            objects.insert(4, stream(b"", &self.content[0]));
            b"4 0 R".to_vec()
        } else {
            let mut refs = Vec::new();
            for (index, part) in self.content.iter().enumerate() {
                let number = 40 + index as u32;
                objects.insert(number, stream(b"", part));
                refs.push(format!("{number} 0 R"));
            }
            format!("[{}]", refs.join(" ")).into_bytes()
        };
        let mut page = format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 {0} {0}] /Resources ",
            self.size
        )
        .into_bytes();
        page.extend_from_slice(&self.resources);
        page.extend_from_slice(b" /Contents ");
        page.extend_from_slice(&contents);
        page.extend_from_slice(&self.page_extra);
        page.extend_from_slice(b">>");
        objects.insert(3, page);
        for (number, body) in &self.objects {
            objects.insert(*number, body.clone());
        }
        build(&objects, b"")
    }
}

/// A form with the resources `resources` (without the key if `None`) and the content `body`.
pub fn form(body: &[u8], resources: Option<&[u8]>, extra: &[u8]) -> Vec<u8> {
    let mut dict = b"/Type /XObject /Subtype /Form /BBox [0 0 100 100]".to_vec();
    if let Some(resources) = resources {
        dict.extend_from_slice(b" /Resources ");
        dict.extend_from_slice(resources);
    }
    dict.extend_from_slice(extra);
    stream(&dict, body)
}

pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("the file opens")
}

/// A sink event.
#[derive(Clone, Debug)]
pub enum Event {
    Operator {
        name: Vec<u8>,
        span: Span,
        visible: bool,
        compat: bool,
    },
    Paint {
        kind: &'static str,
        visible: bool,
        spans: Vec<Span>,
        glyphs: usize,
    },
    Enter(&'static str),
    Leave(&'static str),
}

pub type PaintCheck = Box<dyn FnMut(&Paint<'_>)>;
pub type OperatorCheck = Box<dyn FnMut(&Operator<'_>)>;

/// A sink that records the events and checks that the regions are paired.
#[derive(Default)]
pub struct Recorder {
    pub events: Vec<Event>,
    pub depth: usize,
    /// Whether to record the events (otherwise only count).
    pub quiet: bool,
    pub operators: u64,
    pub paints: u64,
    /// The largest glyph batch.
    pub batch: usize,
    /// Its own check: the `Paint` of a path with the last coordinates and the CTM.
    pub check: Option<PaintCheck>,
    pub op_check: Option<OperatorCheck>,
    /// The visible glyphs: the code, the width, the `Trm` of the exact chain, the gs chain.
    pub glyphs: Vec<GlyphShot>,
}

/// A visible glyph of a show.
pub type GlyphShot = (u32, Option<f64>, Option<[f64; 6]>, Option<GlyphGs>);

fn scope_name(scope: &Scope<'_>) -> &'static str {
    match scope {
        Scope::Page { .. } => "page",
        Scope::Form { .. } => "form",
        Scope::Pattern { .. } => "pattern",
        Scope::Glyph { .. } => "glyph",
        Scope::SoftMask { .. } => "mask",
        Scope::Annotation { .. } => "annotation",
    }
}

impl Sink for Recorder {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.operators += 1;
        if let Some(check) = &mut self.op_check {
            check(op);
        }
        if !self.quiet {
            self.events.push(Event::Operator {
                name: op.name.to_vec(),
                span: op.span,
                visible: op.visible,
                compat: op.compat,
            });
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.paints += 1;
        if let Some(check) = &mut self.check {
            check(paint);
        }
        let (kind, glyphs) = match &paint.kind {
            PaintKind::Path { .. } => ("path", 0),
            PaintKind::Text { glyphs, .. } => {
                if paint.visible && !self.quiet {
                    self.glyphs.extend(glyphs.iter().map(|glyph| {
                        (
                            glyph.code,
                            glyph.width,
                            glyph.matrix.map(|m| m.exact),
                            glyph.gs,
                        )
                    }));
                }
                ("text", glyphs.len())
            }
            PaintKind::Image(_) => ("image", 0),
            PaintKind::Shading { .. } => ("shading", 0),
        };
        self.batch = self.batch.max(glyphs);
        if !self.quiet {
            self.events.push(Event::Paint {
                kind,
                visible: paint.visible,
                spans: paint.spans.to_vec(),
                glyphs,
            });
        }
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.depth += 1;
        if !self.quiet {
            self.events.push(Event::Enter(scope_name(scope)));
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.depth -= 1;
        if !self.quiet {
            self.events.push(Event::Leave(scope_name(scope)));
        }
    }
}

/// A run of the first page with a sink; `options` are the parameters.
pub fn run_with(bytes: &[u8], options: Options, sink: &mut Recorder) -> Result<Outcome, Error> {
    let doc = open(bytes);
    let read = Interpreter::new(&doc, options)?;
    let interpreter = read.value;
    let page = doc.page(1).expect("page 1")?;
    let outcome = interpreter.run(&page, sink)?;
    assert_eq!(sink.depth, 0, "each enter is closed by leave");
    Ok(outcome)
}

pub fn run(bytes: &[u8]) -> (Outcome, Recorder) {
    let mut sink = Recorder::default();
    let outcome = run_with(bytes, Options::default(), &mut sink).expect("a run without a refusal");
    (outcome, sink)
}

/// `inks` of the first page.
pub fn inks(bytes: &[u8]) -> Result<Outcome, Error> {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default())?.value;
    let page = doc.page(1).expect("page 1")?;
    interpreter.inks(&page)
}

/// The spot colourant names as strings.
pub fn spots(outcome: &Outcome) -> Vec<String> {
    outcome
        .inks
        .spots
        .iter()
        .map(|name| String::from_utf8_lossy(name.as_bytes()).into_owned())
        .collect()
}

/// The codes of warnings and repairs.
pub fn codes(outcome: &Outcome) -> Vec<&'static str> {
    let mut codes: Vec<_> = outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .map(|warning| warning.code)
        .collect();
    codes.sort_unstable();
    codes.dedup();
    codes
}

/// Whether there is a warning with the code and the text substring.
pub fn has(outcome: &Outcome, code: &str, text: &str) -> bool {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .any(|warning| warning.code == code && warning.text.contains(text))
}

// ---- Ghostscript ----

pub const GS: &str = "/opt/homebrew/bin/gs";

/// The service lines of the gs output.
const SERVICE: [&str; 12] = [
    "GPL Ghostscript",
    "Copyright (C)",
    "This software is supplied",
    "see the file COPYING",
    "Processing pages",
    "Page ",
    "Loading ",
    "Querying ",
    "Can't find (or can't open) font",
    "%%SeparationColor",
    "   **** The file was produced by",
    "   **** >>>>",
];

/// Whether the test runs with gs: not on macOS and with `PDFE_GSREF_SKIP=1` it is skipped with a
/// line in stderr.
pub fn gs_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: skipped — the gs reference is computed only on macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|value| value == "1") {
        eprintln!("{test}: skipped — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

/// The outcome of `tiffsep`: the code, the `%%SeparationColor` spot colourants in order (raw
/// bytes), the message lines without the service ones.
#[derive(Clone, Debug)]
pub struct Gs {
    pub code: i32,
    pub spots: Vec<Vec<u8>>,
    pub messages: Vec<String>,
}

impl Gs {
    pub fn skipping(&self) -> bool {
        self.messages
            .iter()
            .any(|line| line.contains("skipping one or more colour separations"))
    }

    /// The gs complaints: the lines beyond the service ones and the drop.
    pub fn complains(&self) -> bool {
        self.messages
            .iter()
            .any(|line| !line.contains("skipping one or more colour separations"))
    }

    /// The sections of the gs summary where `stream inherited a resource` stands: the section of a
    /// line is by the nearest heading above it, `The following warnings…` or `The following
    /// errors…`.
    pub fn inherited(&self) -> Sections {
        let mut found = Sections::default();
        let mut section = None;
        for line in &self.messages {
            if line.starts_with("The following warnings") {
                section = Some(true);
            } else if line.starts_with("The following errors") {
                section = Some(false);
            } else if line.contains("stream inherited a resource") {
                match section {
                    Some(true) => found.warnings = true,
                    Some(false) => found.errors = true,
                    None => {}
                }
            }
        }
        found
    }
}

/// Where gs prints `stream inherited a resource`: in the warnings section, in the errors
/// section.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Sections {
    pub warnings: bool,
    pub errors: bool,
}

/// A temporary folder, removed at the end.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(name: &str) -> Temp {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("pdfe-content-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temporary folder");
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

//
pub const TIFFSEP: [&str; 9] = [
    "-dSAFER",
    "-dBATCH",
    "-dNOPAUSE",
    "-sDEVICE=tiffsep",
    "-dTIFFDateTime=false",
    "-dPrintSpotCMYK=true",
    "-dMaxSpots=60",
    "-sCompression=none",
    "-r9",
];

//
pub fn tiffsep(pdf: &[u8], dir: &Path, name: &str) -> Gs {
    let path = dir.join(format!("{name}.pdf"));
    std::fs::write(&path, pdf).expect("writing the PDF");
    let out = dir.join(format!("{name}-p%d.tif"));
    let output = Command::new(GS)
        .args(TIFFSEP)
        .arg(format!("-sOutputFile={}", out.display()))
        .arg(&path)
        .output()
        .expect("gs starts");
    gs_text(
        output.status.code().unwrap_or(-1),
        &output.stdout,
        &output.stderr,
    )
}

/// [`tiffsep`] through the cache of gs text runs (`gsref::Cache::text_run`): gs runs only on a
/// miss; the plate files are not kept.
pub fn tiffsep_cached(cache: &gsref::Cache, pdf: &[u8]) -> Gs {
    let run = cache
        .text_run(pdf, &TIFFSEP, "p%d.tif")
        .unwrap_or_else(|e| panic!("gs text run: {e:?}"));
    gs_text(run.code, &run.stdout, &run.stderr)
}

//
pub fn cache() -> gsref::Cache {
    let root = gsref::cli::cache_root(None).expect("cache root");
    gsref::Cache::open(&root, Path::new(GS), gsref::Options::default()).expect("gsref cache")
}

/// What a gs run printed: the colourants of `%%SeparationColor` without the process ones and the
/// lines without the service ones (stdout, then stderr).
fn gs_text(code: i32, stdout: &[u8], stderr: &[u8]) -> Gs {
    let mut text = stdout.to_vec();
    text.extend_from_slice(stderr);
    let spots = separation_colors(&text)
        .into_iter()
        .filter(|name| !matches!(name.as_slice(), b"Cyan" | b"Magenta" | b"Yellow" | b"Black"))
        .collect();
    let messages = String::from_utf8_lossy(&text)
        .lines()
        .filter(|line| !line.trim().is_empty() && !SERVICE.iter().any(|s| line.starts_with(s)))
        .map(str::to_string)
        .collect();
    Gs {
        code,
        spots,
        messages,
    }
}

/// The ink amount of a `tiffsep` plate is the sum of `255 − v` over the pixels. TIFF without
/// compression, 8 bits per channel; the strips are tags 273 (`StripOffsets`) and 279
/// (`StripByteCounts`).
pub fn plate_ink(path: &Path) -> u64 {
    let data = std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let little = data.starts_with(b"II");
    let u16_at = |at: usize| -> usize {
        let bytes = [data[at], data[at + 1]];
        usize::from(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let u32_at = |at: usize| -> usize {
        let bytes = [data[at], data[at + 1], data[at + 2], data[at + 3]];
        (if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }) as usize
    };
    let ifd = u32_at(4);
    let mut tags = BTreeMap::new();
    for index in 0..u16_at(ifd) {
        let entry = ifd + 2 + 12 * index;
        let (tag, kind, count) = (u16_at(entry), u16_at(entry + 2), u32_at(entry + 4));
        let size = if kind == 3 { 2 } else { 4 };
        let at = if count * size <= 4 {
            entry + 8
        } else {
            u32_at(entry + 8)
        };
        let values: Vec<usize> = (0..count)
            .map(|item| {
                if kind == 3 {
                    u16_at(at + 2 * item)
                } else {
                    u32_at(at + 4 * item)
                }
            })
            .collect();
        tags.insert(tag, values);
    }
    let one = |tag: usize| tags.get(&tag).and_then(|values| values.first().copied());
    assert_eq!(
        one(259),
        Some(1),
        "{}: TIFF with compression",
        path.display()
    );
    assert_eq!(one(258), Some(8), "{}: not 8 bit", path.display());
    let offsets = tags.get(&273).expect("StripOffsets");
    let counts = tags.get(&279).expect("StripByteCounts");
    offsets
        .iter()
        .zip(counts)
        .flat_map(|(&offset, &count)| &data[offset..offset + count])
        .map(|&value| u64::from(255 - value))
        .sum()
}

/// The names of the lines `%%SeparationColor: "<name>" 100% ink = …` in order, as raw bytes.
fn separation_colors(text: &[u8]) -> Vec<Vec<u8>> {
    let marker = b"%%SeparationColor: \"";
    let tail = b"\" 100% ink";
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = text
        .get(at..)
        .and_then(|rest| rest.windows(marker.len()).position(|w| w == marker))
    {
        let start = at + found + marker.len();
        let Some(end) = text
            .get(start..)
            .and_then(|rest| rest.windows(tail.len()).position(|w| w == tail))
        else {
            break;
        };
        out.push(text[start..start + end].to_vec());
        at = start + end + tail.len();
    }
    out
}
