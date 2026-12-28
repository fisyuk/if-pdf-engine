//! Helpers of the embedding tests. A common module for the tests of parts 1 and 2: each takes its
//! own part of the helpers.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

use ifpdf_font::embed::{self, Embed, Report, Unavailable};
use ifpdf_model::{Bytes, Document, Layout, Limits, SaveOptions};
use ifpdf_render::Samples;

pub const PPI: [u32; 4] = [72, 150, 300, 600];
pub const SIZES: [u32; 4] = [6, 9, 24, 100];
const PDFTOTEXT: &str = "/opt/homebrew/bin/pdftotext";
const PDFFONTS: &str = "/opt/homebrew/bin/pdffonts";

/// The file: 1 — catalog, 2 — pages, 3 — page, 4 — content, 5 — the font `/F1`, then `extra` from
/// number 6. `resources` — an addition to the page's resource dictionary.
pub fn pdf(font: &str, extra: &[String], content: &str) -> Vec<u8> {
    pdf_with(&[font.to_string()], extra, content, "", "")
}

/// `n` pages with a shared content stream and one font (object 3) — the 'one font on many pages'
/// bomb.
pub fn pages(n: usize, font: &str, content: &str) -> Vec<u8> {
    let kids: String = (0..n).map(|i| format!("{} 0 R ", 5 + i)).collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {n} >>"),
        font.to_string(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ),
    ];
    objects.extend((0..n).map(|_| {
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 720 280] /Contents 4 0 R \
         /Resources << /Font << /F1 3 0 R >> >> >>"
            .to_string()
    }));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// As [`pdf`], but with several fonts (`/F1`, `/F2`, … — objects 5, 6, …, then `extra`) and
/// additions to the catalog and the resources.
pub fn pdf_with(
    fonts: &[String],
    extra: &[String],
    content: &str,
    catalog: &str,
    resources: &str,
) -> Vec<u8> {
    let names: String = (0..fonts.len())
        .map(|i| format!("/F{} {} 0 R ", i + 1, 5 + i))
        .collect();
    let names = if fonts.is_empty() {
        String::new()
    } else {
        format!("/Font << {names}>> ")
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog}>>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 720 280] /Contents 4 0 R \
             /Resources << {names}{resources}>> >>"
        ),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ),
    ];
    objects.extend(fonts.iter().cloned());
    objects.extend(extra.iter().cloned());
    file(&objects)
}

/// A PDF of `objects` from number 1, the catalogue first.
pub fn file(objects: &[String]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// Content: the show `show` (operands and operator) with the font `/F1` at sizes 6, 9, 24, 100.
pub fn lines(show: &str) -> String {
    lines_with("", show)
}

pub fn lines_with(prefix: &str, show: &str) -> String {
    let mut out = String::new();
    let mut y = 262;
    for size in SIZES {
        y -= size + 6;
        out.push_str(&format!("BT /F1 {size} Tf {prefix} 10 {y} Td {show} ET\n"));
    }
    out
}

pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("open")
}

pub fn save(doc: &Document) -> Vec<u8> {
    let options = SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    };
    doc.save(&options).expect("write").bytes.to_vec()
}

pub fn gs_mode() -> Embed {
    Embed::new(
        embed::STANDARD_14.iter().map(|n| n.to_vec()).collect(),
        Unavailable::Keep,
    )
}

pub fn all(unavailable: Unavailable) -> Embed {
    Embed::new(Vec::new(), unavailable)
}

/// Embedding: the output (`Layout::Classic`) and the report.
pub fn embed_with(input: &[u8], order: &Embed, limits: &embed::Limits) -> (Vec<u8>, Report) {
    let mut doc = open(input);
    let report = embed::run(&mut doc, order, limits).expect("embedding");
    (save(&doc), report)
}

pub fn embed(input: &[u8], order: &Embed) -> (Vec<u8>, Report) {
    embed_with(input, order, &embed::Limits::default())
}

fn planes(doc: &Document, ppi: u32) -> (usize, usize, Vec<Vec<u8>>) {
    planes_at(doc, 1, ppi)
}

fn planes_at(doc: &Document, number: usize, ppi: u32) -> (usize, usize, Vec<Vec<u8>>) {
    let page = doc.page(number).expect("page").expect("the page reads");
    let rendered =
        ifpdf_render::render(doc, &page, &ifpdf_render::Options::new(ppi)).expect("render");
    let planes = rendered
        .plates
        .planes
        .iter()
        .map(|p| match &p.samples {
            Samples::U8(v) => v.clone(),
            Samples::U16(v) => v.iter().map(|s| (s >> 8) as u8).collect(),
        })
        .collect();
    (
        rendered.plates.width as usize,
        rendered.plates.height as usize,
        planes,
    )
}

/// Raster difference: (differing, far, colourant `a`); a far pixel — its value is not among the 3×3
/// neighbours in the other raster.
pub fn diff_rasters(w: usize, h: usize, a: &[Vec<u8>], b: &[Vec<u8>]) -> (u64, u64, u64) {
    let at = |p: &[Vec<u8>], i: usize| -> Vec<u8> { p.iter().map(|x| x[i]).collect() };
    let ink = (0..w * h).filter(|&i| a.iter().any(|p| p[i] != 0)).count() as u64;
    if a == b {
        return (0, 0, ink);
    }
    let near = |p: &[Vec<u8>], x: usize, y: usize, v: &[u8]| {
        (y.saturating_sub(1)..=(y + 1).min(h - 1))
            .any(|yy| (x.saturating_sub(1)..=(x + 1).min(w - 1)).any(|xx| at(p, yy * w + xx) == v))
    };
    let (mut n, mut far) = (0, 0);
    for i in 0..w * h {
        if a.iter().zip(b).all(|(p, q)| p[i] == q[i]) {
            continue;
        }
        n += 1;
        let (x, y) = (i % w, i / w);
        if !(near(b, x, y, &at(a, i)) && near(a, x, y, &at(b, i))) {
            far += 1;
        }
    }
    (n, far, ink)
}

/// (a): the engine render of the input and the output at 72/150/300/600 ppi — (ppi, differing, far,
/// colourant).
pub fn engine_diff(input: &[u8], output: &[u8]) -> Vec<(u32, u64, u64, u64)> {
    let (a, b) = (open(input), open(output));
    PPI.iter()
        .map(|&ppi| {
            let (w, h, pa) = planes(&a, ppi);
            let (_, _, pb) = planes(&b, ppi);
            let (n, far, ink) = diff_rasters(w, h, &pa, &pb);
            (ppi, n, far, ink)
        })
        .collect()
}

/// (a) of page `number`: the engine render of the input and the output at 72/150/300/600 ppi.
pub fn engine_diff_page(input: &[u8], output: &[u8], number: usize) -> Vec<(u32, u64, u64, u64)> {
    let (a, b) = (open(input), open(output));
    PPI.iter()
        .map(|&ppi| {
            let (w, h, pa) = planes_at(&a, number, ppi);
            let (_, _, pb) = planes_at(&b, number, ppi);
            let (n, far, ink) = diff_rasters(w, h, &pa, &pb);
            (ppi, n, far, ink)
        })
        .collect()
}

/// Whether the test runs with external programs: outside macOS and with `PDFE_GSREF_SKIP=1` —
/// skipped.
pub fn external_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: skipped — external comparison programs only on macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("{test}: skipped — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

pub fn temp_dir(name: &str) -> Temp {
    let dir = std::env::temp_dir().join(format!("pdfe-s158-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("folder");
    Temp(dir)
}

/// A temporary folder; removed with its content when it goes out of scope.
pub struct Temp(PathBuf);

impl std::ops::Deref for Temp {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("file write");
    path
}

/// gs with the engine map (`gsref::fonts::prepare`), `pgmraw`: the raster of page 1.
fn gs_raster(dir: &Path, pdf: &Path, ppi: u32) -> (usize, usize, Vec<u8>) {
    gs_raster_with(dir, pdf, ppi, 1, &[])
}

fn gs_raster_with(
    dir: &Path,
    pdf: &Path,
    ppi: u32,
    page: usize,
    extra: &[String],
) -> (usize, usize, Vec<u8>) {
    let (map, _) = gsref::fonts::prepare(dir).expect("gsref map");
    let out = pdf.with_extension(format!("{ppi}.{page}.pgm"));
    let status = Command::new("gs")
        .args(["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-dNONATIVEFONTMAP"])
        .arg(format!("-sFONTMAP={}", map.display()))
        .arg(format!("--permit-file-read={}/", dir.display()))
        .args(extra)
        .args([
            "-sDEVICE=pgmraw",
            &format!("-r{ppi}"),
            &format!("-dFirstPage={page}"),
            &format!("-dLastPage={page}"),
            "-o",
        ])
        .arg(&out)
        .arg(pdf)
        .status()
        .expect("gs does not start");
    assert!(status.success(), "gs: {status}");
    let data = std::fs::read(&out).expect("pgm");
    let mut fields = Vec::new();
    let mut pos = 0;
    while fields.len() < 4 {
        let end = pos + data[pos..].iter().position(|b| *b == b'\n').expect("pgm");
        let line = &data[pos..end];
        let line = line.split(|b| *b == b'#').next().unwrap_or_default();
        fields.extend(
            line.split(|b| b.is_ascii_whitespace())
                .filter(|f| !f.is_empty())
                .map(|f| String::from_utf8_lossy(f).to_string()),
        );
        pos = end + 1;
    }
    (
        fields[1].parse().expect("width"),
        fields[2].parse().expect("height"),
        data[pos..].to_vec(),
    )
}

/// (b): the gs render of the input and the output — (ppi, differing, far, colourant).
pub fn gs_diff(name: &str, input: &[u8], output: &[u8]) -> Vec<(u32, u64, u64, u64)> {
    let dir = temp_dir(name);
    let (a, b) = (write(&dir, "in.pdf", input), write(&dir, "out.pdf", output));
    PPI.iter()
        .map(|&ppi| {
            let (w, h, ra) = gs_raster(&dir, &a, ppi);
            let (_, _, rb) = gs_raster(&dir, &b, ppi);
            // pgm: 255 is white; colourant is not 255. The raster is one 'plate' with inversion.
            let inv = |r: Vec<u8>| vec![r.into_iter().map(|v| 255 - v).collect::<Vec<u8>>()];
            let (n, far, ink) = diff_rasters(w, h, &inv(ra), &inv(rb));
            (ppi, n, far, ink)
        })
        .collect()
}

/// (b) for CID, by report: the gs render (engine map) of the input and the output, page `page`. The
/// input's CIDFont substitution is gs's own: `-sCIDFSUBSTPATH`/`-sCIDFSUBSTFONT` of gs 10.08.0 do
/// not change the raster on a PDF input.
pub fn gs_diff_cid(
    name: &str,
    input: &[u8],
    output: &[u8],
    page: usize,
) -> Vec<(u32, u64, u64, u64)> {
    let dir = temp_dir(name);
    let (a, b) = (write(&dir, "in.pdf", input), write(&dir, "out.pdf", output));
    PPI.iter()
        .map(|&ppi| {
            let (w, h, ra) = gs_raster_with(&dir, &a, ppi, page, &[]);
            let (_, _, rb) = gs_raster_with(&dir, &b, ppi, page, &[]);
            let inv = |r: Vec<u8>| vec![r.into_iter().map(|v| 255 - v).collect::<Vec<u8>>()];
            let (n, far, ink) = diff_rasters(w, h, &inv(ra), &inv(rb));
            (ppi, n, far, ink)
        })
        .collect()
}

/// (v): the file's `pdftotext` (UTF-8).
pub fn pdftotext(name: &str, which: &str, bytes: &[u8]) -> String {
    let dir = temp_dir(name);
    let path = write(&dir, &format!("{which}.pdf"), bytes);
    let out = Command::new(PDFTOTEXT)
        .args(["-q", "-enc", "UTF-8"])
        .arg(&path)
        .arg("-")
        .output()
        .expect("pdftotext does not start");
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// (g): the output's `pdffonts` lines — (name, type, emb, sub, uni).
pub fn pdffonts(name: &str, bytes: &[u8]) -> Vec<(String, String, String, String, String)> {
    let dir = temp_dir(name);
    let path = write(&dir, "fonts.pdf", bytes);
    let out = Command::new(PDFFONTS)
        .arg(&path)
        .output()
        .expect("pdffonts does not start");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    text.lines()
        .skip(2)
        .filter_map(|l| {
            let name = l.get(0..36)?.trim().to_string();
            let kind = l.get(37..54)?.trim().to_string();
            let emb = l.get(72..75)?.trim().to_string();
            let sub = l.get(76..79)?.trim().to_string();
            let uni = l.get(80..83)?.trim().to_string();
            Some((name, kind, emb, sub, uni))
        })
        .collect()
}

//
pub fn check_py(name: &str, bytes: &[u8], args: &[String]) -> (bool, String) {
    let script_path = "docs/tasks/S1-58/method/s158_check.py";
    if !Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/tasks")
        .is_dir()
    {
        eprintln!("skipped: {script_path} is not in this tree");
        return (true, String::new());
    }
    let dir = temp_dir(name);
    let path = write(&dir, "check.pdf", bytes);
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/tasks/S1-58/method/s158_check.py");
    let out = Command::new("python3")
        .args(["-B", "-I"])
        .arg(script)
        .arg(&path)
        .args(args)
        .output()
        .expect("python3 does not start");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

/// The font dictionary number of an embedded font after the write.
pub fn num(e: &embed::Embedded) -> u32 {
    e.font.expect("written").num
}

/// The (d) arguments from the report: the object and the substitution file of each embedded font.
pub fn check_args(report: &Report, source: &str) -> Vec<String> {
    let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts/liberation-2.1.5");
    report
        .embedded
        .iter()
        .map(|e| format!("--font={}:{}", num(e), lib.join(source).display()))
        .collect()
}

/// The veraPDF path from `PDFE_VERAPDF`; the variable is absent or empty — `None` (skip).
pub fn verapdf_path() -> Option<std::ffi::OsString> {
    std::env::var_os("PDFE_VERAPDF").filter(|v| !v.is_empty())
}

/// (e): veraPDF `--flavour 2b`; `None` — no `PDFE_VERAPDF` (skipped with a line).
pub fn verapdf(test: &str, bytes: &[u8]) -> Option<String> {
    let Some(vera) = verapdf_path() else {
        eprintln!(
            "{test}: \u{43f}\u{440}\u{43e}\u{43f}\u{443}\u{441}\u{43a} — \u{43d}\u{435}\u{442} PDFE_VERAPDF"
        );
        return None;
    };
    let version = Command::new(&vera)
        .arg("--version")
        .output()
        .expect("veraPDF does not start");
    let first = String::from_utf8_lossy(&version.stdout)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    assert!(
        first.starts_with("veraPDF 1.30.4"),
        "veraPDF version: {first}"
    );
    let dir = temp_dir(test);
    let path = write(&dir, "vera.pdf", bytes);
    let out = Command::new(&vera)
        .args(["--flavour", "2b", "--format", "xml"])
        .arg(&path)
        .output()
        .expect("veraPDF does not start");
    // Exit code 1 — the file does not conform, not a launch error.
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "veraPDF: {:?}",
        out.status
    );
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// The refusals of veraPDF rules 6.2.11.* whose `context` names the font `base` (by `BaseFont`).
pub fn vera_font_failures(xml: &str, base: &str) -> Vec<String> {
    let mut out = Vec::new();
    for rule in xml.split("<rule ").skip(1) {
        let head = rule.split('>').next().unwrap_or_default();
        if !head.contains("status=\"failed\"") || !head.contains("clause=\"6.2.11") {
            continue;
        }
        let clause = head
            .split("clause=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap_or_default();
        let number = head
            .split("testNumber=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap_or_default();
        let body = rule.split("</rule>").next().unwrap_or_default();
        if body
            .split("<context>")
            .skip(1)
            .any(|c| c.contains(&format!("({base})")) || c.contains(&format!("({base} ")))
        {
            out.push(format!("{clause}-{number}"));
        }
    }
    out
}

/// The `BaseFont` of an output object.
pub fn base_font(bytes: &[u8], num: u32) -> String {
    let doc = open(bytes);
    let value = doc
        .value(ifpdf_model::ObjId::new(num, 0))
        .expect("object")
        .expect("the object exists");
    let name = value
        .dict()
        .and_then(|d| d.get(b"BaseFont"))
        .and_then(|o| o.as_name())
        .expect("BaseFont");
    String::from_utf8_lossy(name).to_string()
}

/// The embedded program of the output's font `num`: the unpacked `FontFile2` of its descriptor.
pub fn program(bytes: &[u8], num: u32) -> Vec<u8> {
    stream_of(bytes, num, true, b"FontFile2")
}

/// The unpacked stream `key` of the output's dictionary `num`; `desc` — first go into
/// `/FontDescriptor`.
pub fn stream_of(bytes: &[u8], num: u32, desc: bool, key: &[u8]) -> Vec<u8> {
    use std::io::Read as _;
    let doc = open(bytes);
    let value = |id: ifpdf_model::ObjId| doc.value(id).expect("object").expect("present");
    let mut d = value(ifpdf_model::ObjId::new(num, 0));
    if desc {
        let at = d
            .dict()
            .and_then(|d| d.get(b"FontDescriptor"))
            .and_then(|o| o.as_ref_id())
            .expect("FontDescriptor");
        d = value(at);
    }
    let at = d
        .dict()
        .and_then(|d| d.get(key))
        .and_then(|o| o.as_ref_id())
        .expect("reference to a stream");
    let ifpdf_model::Body::Stream(s) = &doc.get(at).expect("stream").expect("present").body else {
        panic!("not a stream");
    };
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(&*s.data)
        .read_to_end(&mut out)
        .expect("FlateDecode");
    out
}

/// The sfnt table `tag` (OpenType: the table directory).
pub fn table<'a>(font: &'a [u8], tag: &[u8; 4]) -> &'a [u8] {
    let be16 = |at: usize| u16::from_be_bytes([font[at], font[at + 1]]) as usize;
    let be32 = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) as usize;
    (0..be16(4))
        .map(|i| 12 + 16 * i)
        .find(|at| &font[*at..*at + 4] == tag)
        .map(|at| &font[be32(at + 8)..be32(at + 8) + be32(at + 12)])
        .expect("table")
}

fn be16(d: &[u8], at: usize) -> usize {
    u16::from_be_bytes([d[at], d[at + 1]]) as usize
}

/// The program's `unitsPerEm` (`head`, offset 18).
pub fn upem_of(font: &[u8]) -> usize {
    be16(table(font, b"head"), 18)
}

/// The glyph of code `c` by the `cmap` subtable (3,0) of format 4 (0 — none).
pub fn gid_of(font: &[u8], c: u16) -> usize {
    let cmap = table(font, b"cmap");
    let sub = (0..be16(cmap, 2))
        .map(|i| 4 + 8 * i)
        .find(|at| (be16(cmap, *at), be16(cmap, at + 2)) == (3, 0))
        .map(|at| &cmap[u32::from_be_bytes(cmap[at + 4..at + 8].try_into().unwrap()) as usize..])
        .expect("(3,0)");
    assert_eq!(be16(sub, 0), 4, "format 4");
    let seg = be16(sub, 6) / 2;
    let c = usize::from(c);
    for i in 0..seg {
        let end = be16(sub, 14 + 2 * i);
        let start = be16(sub, 16 + 2 * seg + 2 * i);
        if c < start || c > end {
            continue;
        }
        let delta = be16(sub, 16 + 4 * seg + 2 * i);
        let ro_at = 16 + 6 * seg + 2 * i;
        let ro = be16(sub, ro_at);
        if ro == 0 {
            return (c + delta) & 0xFFFF;
        }
        let g = be16(sub, ro_at + ro + 2 * (c - start));
        return if g == 0 { 0 } else { (g + delta) & 0xFFFF };
    }
    0
}

/// The `glyf` bytes of glyph `gid` (by `loca`).
pub fn glyf_of(font: &[u8], gid: usize) -> Vec<u8> {
    let long = be16(table(font, b"head"), 50) == 1;
    let loca = table(font, b"loca");
    let (a, b) = if long {
        let at = |i: usize| u32::from_be_bytes(loca[4 * i..4 * i + 4].try_into().unwrap()) as usize;
        (at(gid), at(gid + 1))
    } else {
        (2 * be16(loca, 2 * gid), 2 * be16(loca, 2 * gid + 2))
    };
    table(font, b"glyf")[a..b].to_vec()
}

/// The `advanceWidth` of glyph `gid` (`hmtx`, `hhea.numberOfHMetrics`).
pub fn advance_of(font: &[u8], gid: usize) -> usize {
    let n = be16(table(font, b"hhea"), 34);
    be16(table(font, b"hmtx"), 4 * gid.min(n - 1))
}

/// No hinting bytecode (OpenType, tables `fpgm`, `prep`, `glyf`): no `fpgm` and `prep`, simple
/// glyphs have `instructionLength` = 0, composite ones lack the flag `WE_HAVE_INSTRUCTIONS`
/// (0x0100). The condition of the temporary class (a) 'subset autohinter without bytecode'.
///
pub fn bytecode_free(font: &[u8]) -> bool {
    let has = |tag: &[u8; 4]| (0..be16(font, 4)).any(|i| &font[12 + 16 * i..16 + 16 * i] == tag);
    if has(b"fpgm") || has(b"prep") {
        return false;
    }
    let n = be16(table(font, b"maxp"), 4);
    (0..n).all(|gid| {
        let g = glyf_of(font, gid);
        if g.len() < 10 {
            return true;
        }
        let contours = i16::from_be_bytes([g[0], g[1]]);
        if let Ok(contours) = usize::try_from(contours) {
            return be16(&g, 10 + 2 * contours) == 0;
        }
        let mut at = 10;
        loop {
            let flags = be16(&g, at);
            if flags & 0x0100 != 0 {
                return false;
            }
            at += 4 + if flags & 0x0001 != 0 { 4 } else { 2 };
            at += if flags & 0x0008 != 0 {
                2
            } else if flags & 0x0040 != 0 {
                4
            } else if flags & 0x0080 != 0 {
                8
            } else {
                0
            };
            if flags & 0x0020 == 0 {
                return true;
            }
        }
    })
}

pub fn objects(bytes: &[u8]) -> Vec<(u32, String)> {
    let doc = open(bytes);
    (1..doc.store().next_id().num)
        .filter_map(|n| {
            let parsed = doc.get(ifpdf_model::ObjId::new(n, 0)).ok()??;
            Some((
                n,
                match &parsed.body {
                    ifpdf_model::Body::Stream(s) => format!("{:?} {:?}", s.dict, &*s.data),
                    other => format!("{other:?}"),
                },
            ))
        })
        .collect()
}

/// Non-interference: the input's objects, except `edited`, are the same in the output.
pub fn untouched(input: &[u8], output: &[u8], edited: &[u32]) {
    let after: std::collections::BTreeMap<u32, String> = objects(output).into_iter().collect();
    for (n, body) in objects(input) {
        if !edited.contains(&n) {
            assert_eq!(after.get(&n), Some(&body), "object {n} changed");
        }
    }
}
