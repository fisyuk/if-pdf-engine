//! Common to the `separate` tests: an API run (`ifpdf_separate::Separate::run`, brief S1-46, R3), a
//! PDF of several pages, TIFF parsing by a second path (LZW `ifpdf_cos`).
#![allow(dead_code)]

use std::sync::Mutex;

use ifpdf_cos::filter::{Filter, Params, Work, decode};
use ifpdf_host::{HostFile, MemorySink, OutputSink, Resources, SinkKind};
use ifpdf_model::{Bytes, Document};
use ifpdf_separate::{Limits, Separate};
use serde::Serialize;
use serde_json::Value;

/// API options: `sep::Options { ppi: 72, ..Default::default() }`.
pub use ifpdf_separate as sep;

pub fn engine() -> Separate {
    engine_with(Limits::default())
}

pub fn engine_with(limits: Limits) -> Separate {
    Separate {
        limits,
        ..Default::default()
    }
}

/// Bit depth by the number of bits of the tests (8 or 16).
pub fn bits_of(bits: u32) -> sep::Bits {
    match bits {
        8 => sep::Bits::Eight,
        16 => sep::Bits::Sixteen,
        other => panic!("{other} bit"),
    }
}

/// The format by the name of the tests: `tiff`, `png`, `jpeg`.
pub fn format_of(name: &str) -> sep::Format {
    match name {
        "tiff" => sep::Format::Tiff,
        "png" => sep::Format::Png,
        "jpeg" => sep::Format::Jpeg,
        other => panic!("format {other}"),
    }
}

/// The result of a call: an error, warnings or clean.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Status {
    Ok,
    Warning,
    Error,
}

/// The result message: an API warning or the (last) error.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Message {
    pub code: String,
    pub text: String,
}

/// The result of an API call: status, warnings (on an error — it too, last), the data
/// `Separated::data` in JSON (on an error — none).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Outcome {
    pub status: Status,
    pub messages: Vec<Message>,
    pub data: Option<Value>,
}

/// A sink file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Output {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// A run: the result and the sink files in memory in the order of creation (on an error — none: the
/// call is refused as a whole).
pub struct Run {
    pub outcome: Outcome,
    pub outputs: Vec<Output>,
}

/// A sink into memory `ifpdf_host::MemorySink` with the order of file creation.
#[derive(Default)]
pub struct Memory {
    sink: MemorySink,
    names: Mutex<Vec<String>>,
}

impl Memory {
    /// The committed files in the order of creation.
    pub fn files(&self) -> Vec<Output> {
        let names = self.names.lock().unwrap();
        names
            .iter()
            .map(|name| Output {
                name: name.clone(),
                bytes: self.sink.take(name).unwrap_or_default(),
            })
            .collect()
    }
}

impl OutputSink for Memory {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, ifpdf_host::Error> {
        self.names.lock().unwrap().push(name.to_string());
        self.sink.create(name)
    }

    fn free_space(&self) -> Option<u64> {
        self.sink.free_space()
    }

    fn kind(&self) -> SinkKind {
        self.sink.kind()
    }
}

/// An API run with a sink into memory and default resources.
pub fn run(engine: &Separate, options: sep::Options, pdf: &[u8]) -> Run {
    let sink = Memory::default();
    let outcome = outcome(engine, &options, pdf, &sink, Resources::default());
    let outputs = match outcome.status {
        Status::Error => Vec::new(),
        _ => sink.files(),
    };
    Run { outcome, outputs }
}

/// An API run with the sink `sink` and resources `resources`: the files stay in the sink.
pub fn run_with(
    engine: &Separate,
    options: &sep::Options,
    pdf: &[u8],
    sink: &dyn OutputSink,
    resources: Resources,
) -> Run {
    Run {
        outcome: outcome(engine, options, pdf, sink, resources),
        outputs: Vec::new(),
    }
}

/// Opening a document (default limits) and an API call.
fn outcome(
    engine: &Separate,
    options: &sep::Options,
    pdf: &[u8],
    sink: &dyn OutputSink,
    resources: Resources,
) -> Outcome {
    let failed = |code: &str, text: String| Outcome {
        status: Status::Error,
        messages: vec![Message {
            code: code.to_string(),
            text,
        }],
        data: None,
    };
    let doc = match Document::open(Bytes::from(pdf.to_vec()), &ifpdf_model::Limits::default()) {
        Ok(doc) => doc,
        Err(error) => return failed(error.kind.code(), error.message.clone()),
    };
    let result = engine.run(&doc, options, sink, resources);
    // The document is dropped before `to_value`: otherwise it and the JSON of the data live at
    // once, and the memory peak of the harness is higher than the operation's (diff review of P0a,
    // item 2; `bombs.rs`).
    drop(doc);
    match result {
        Ok(separated) => {
            let messages: Vec<Message> = separated
                .warnings
                .into_iter()
                .map(|(code, text)| Message {
                    code: code.to_string(),
                    text,
                })
                .collect();
            Outcome {
                status: if messages.is_empty() {
                    Status::Ok
                } else {
                    Status::Warning
                },
                messages,
                data: Some(serde_json::to_value(&separated.data).unwrap()),
            }
        }
        Err(error) => failed(&error.code, error.text),
    }
}

/// The error code of the result; `None` — not an error.
pub fn error_code(run: &Run) -> Option<String> {
    if run.outcome.status != Status::Error {
        return None;
    }
    run.outcome.messages.last().map(|m| m.code.clone())
}

/// The error text of the result.
pub fn error_text(run: &Run) -> String {
    run.outcome
        .messages
        .last()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

/// An output by file name.
pub fn output<'a>(run: &'a Run, name: &str) -> &'a Output {
    run.outputs
        .iter()
        .find(|o| o.name == name)
        .unwrap_or_else(|| panic!("no output {name}: {:?}", names(run)))
}

pub fn names(run: &Run) -> Vec<String> {
    run.outputs.iter().map(|o| o.name.clone()).collect()
}

/// A page: MediaBox, resources without `<< >>`, content.
#[derive(Clone, Copy)]
pub struct PageSpec<'a> {
    pub media: &'a str,
    pub resources: &'a str,
    pub content: &'a str,
}

pub fn page<'a>(media: &'a str, content: &'a str) -> PageSpec<'a> {
    PageSpec {
        media,
        resources: "",
        content,
    }
}

/// A PDF of pages `pages`: catalog 1, tree 2, pages and streams — a pair of objects each.
pub fn pdf(pages: &[PageSpec<'_>]) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let kids: Vec<String> = (0..pages.len())
        .map(|k| format!("{} 0 R", 3 + 2 * k))
        .collect();
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        )
        .into_bytes(),
    );
    for (k, spec) in pages.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [{}] /Resources << {} >> /Contents {} 0 R >>",
                spec.media,
                spec.resources,
                4 + 2 * k
            )
            .into_bytes(),
        );
        let mut stream = format!("<< /Length {} >>\nstream\n", spec.content.len()).into_bytes();
        stream.extend_from_slice(spec.content.as_bytes());
        stream.extend_from_slice(b"\nendstream");
        objects.push(stream);
    }
    assemble(&objects)
}

/// A file from the bodies of objects 1, 2, …
pub fn assemble(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// A page tree of repeats: `levels` levels of 10 references to one node — 10^levels pages `media`
/// in a file of about 1 KB; the content is the stream `content` (dictionary and data).
pub fn kids(levels: u32, media: &str, content_dict: &str, content: &[u8]) -> Vec<u8> {
    let tens = |n: u32| vec![format!("{n} 0 R"); 10].join(" ");
    let mut stream =
        format!("<< /Length {} {content_dict} >>\nstream\n", content.len()).into_bytes();
    stream.extend_from_slice(content);
    stream.extend_from_slice(b"\nendstream");
    // Level l is object 2 + l with references to 3 + l; the page is 2 + levels, the stream is 3 +
    // levels.
    let mut objects = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()];
    for level in 0..levels {
        let count = 10u64.pow(levels - level);
        objects.push(
            format!(
                "<< /Type /Pages /Kids [{}] /Count {count} >>",
                tens(3 + level)
            )
            .into_bytes(),
        );
    }
    objects.push(
        format!(
            "<< /Type /Page /MediaBox [{media}] /Resources << >> /Contents {} 0 R >>",
            3 + levels
        )
        .into_bytes(),
    );
    objects.push(stream);
    assemble(&objects)
}

/// A zlib stream of `n` spaces.
pub fn deflated_spaces(n: usize) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    let chunk = vec![b' '; 1 << 20];
    let mut left = n;
    while left > 0 {
        let take = left.min(chunk.len());
        encoder.write_all(&chunk[..take]).unwrap();
        left -= take;
    }
    encoder.finish().unwrap()
}

/// The font `/F1` for a page with text: a vertical `/Type0` over a `/CIDFontType2`
/// without a program whose `/W2` is a string, not an array (9.7.4.3) — a font the engine refuses,
/// so its show is left out.
pub const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /FooBar \
                        /Encoding /Identity-V /DescendantFonts [<< /Type /Font \
                        /Subtype /CIDFontType2 /BaseFont /FooBar /W2 (x) /CIDSystemInfo << \
                        /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>] >> >>";

// ---------- TIFF by a second path ----------

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The values of tag `tag` of the first IFD (SHORT or LONG).
pub fn tiff_values(b: &[u8], tag: u16) -> Vec<u32> {
    assert_eq!(&b[..4], b"II\x2a\x00", "TIFF header");
    let ifd = u32_at(b, 4) as usize;
    let n = u16_at(b, ifd) as usize;
    for i in 0..n {
        let e = ifd + 2 + 12 * i;
        if u16_at(b, e) != tag {
            continue;
        }
        let kind = u16_at(b, e + 2);
        let count = u32_at(b, e + 4) as usize;
        let size = match kind {
            3 => 2,
            4 => 4,
            other => panic!("type {other} at tag {tag}"),
        };
        let at = if size * count <= 4 {
            e + 8
        } else {
            u32_at(b, e + 8) as usize
        };
        return (0..count)
            .map(|k| match kind {
                3 => u32::from(u16_at(b, at + 2 * k)),
                _ => u32_at(b, at + 4 * k),
            })
            .collect();
    }
    panic!("no tag {tag}")
}

/// The values of a TIFF file (all strips in a row): LZW — through `ifpdf_cos` with `EarlyChange 1`.
pub fn tiff_raw(b: &[u8]) -> Vec<u8> {
    let compression = tiff_values(b, 259)[0];
    let offsets = tiff_values(b, 273);
    let counts = tiff_values(b, 279);
    let mut out = Vec::new();
    for (&o, &c) in offsets.iter().zip(&counts) {
        let strip = &b[o as usize..(o + c) as usize];
        match compression {
            1 => out.extend_from_slice(strip),
            5 => {
                let mut work = Work::new(usize::MAX);
                decode(
                    strip,
                    &[Filter::Lzw],
                    &[Params { early_change: true }],
                    usize::MAX,
                    &mut work,
                    |chunk| out.extend_from_slice(chunk),
                )
                .expect("ifpdf_cos LZW");
            }
            other => panic!("compression {other}"),
        }
    }
    out
}

/// The ink of a grey TIFF plate by a second path: 8 bit — 255 − b, 16 bit — 65535 − LE.
pub fn tiff_ink(b: &[u8]) -> Ink {
    let raw = tiff_raw(b);
    match tiff_values(b, 258)[0] {
        8 => Ink::U8(raw.iter().map(|v| 255 - v).collect()),
        16 => Ink::U16(
            raw.as_chunks::<2>()
                .0
                .iter()
                .map(|c| 65535 - u16::from_le_bytes(*c))
                .collect(),
        ),
        other => panic!("{other} bit"),
    }
}

/// The ink of a grey PNG plate by the crate `png`: 8 bit — 255 − v, 16 bit — 65535 − BE.
pub fn png_ink(b: &[u8]) -> (u32, u32, Ink) {
    let decoder = png::Decoder::new(std::io::Cursor::new(b));
    let mut reader = decoder.read_info().expect("PNG");
    let mut buffer = vec![0; reader.output_buffer_size().expect("size")];
    let frame = reader.next_frame(&mut buffer).expect("frame");
    assert_eq!(frame.color_type, png::ColorType::Grayscale);
    let data = &buffer[..frame.buffer_size()];
    let ink = match frame.bit_depth {
        png::BitDepth::Eight => Ink::U8(data.iter().map(|v| 255 - v).collect()),
        png::BitDepth::Sixteen => Ink::U16(
            data.as_chunks::<2>()
                .0
                .iter()
                .map(|c| 65535 - u16::from_be_bytes(*c))
                .collect(),
        ),
        other => panic!("{other:?}"),
    };
    (frame.width, frame.height, ink)
}

/// The plate ink decompressed by the test.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Ink {
    U8(Vec<u8>),
    U16(Vec<u16>),
}

/// A sink to disk (kind `Disk`): files into the directory `dir` (measurements A7 of S1-36).
pub struct FileSink {
    pub dir: std::path::PathBuf,
    names: Mutex<Vec<String>>,
}

impl FileSink {
    pub fn new(dir: std::path::PathBuf) -> Self {
        FileSink {
            dir,
            names: Mutex::new(Vec::new()),
        }
    }

    /// File names in the order of creation.
    pub fn names(&self) -> Vec<String> {
        self.names.lock().unwrap().clone()
    }
}

pub struct DirFile(std::fs::File);

impl std::io::Write for DirFile {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.write(data)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl std::io::Seek for DirFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(pos)
    }
}

impl HostFile for DirFile {
    fn commit(self: Box<Self>) -> std::io::Result<()> {
        self.0.sync_all()
    }
}

impl OutputSink for FileSink {
    fn create(&self, name: &str) -> Result<Box<dyn HostFile>, ifpdf_host::Error> {
        let file = std::fs::File::create(self.dir.join(name))
            .map_err(|error| ifpdf_host::Error::new("io", error.to_string()))?;
        self.names.lock().unwrap().push(name.to_string());
        Ok(Box::new(DirFile(file)))
    }

    fn kind(&self) -> SinkKind {
        SinkKind::Disk
    }
}
