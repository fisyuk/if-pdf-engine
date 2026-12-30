//! Common to the render tests: a PDF builder, reading numbers like gs, a generator, the `gsref`
//! side (a raster, a plate hash, the gs reference).
#![allow(dead_code)]

pub mod robust;
pub mod shared;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_render::{Bits, Plates, Samples};

/// In the sets with gs references they are a means of the alternate path (`/Separation /Non …`): by
/// the standard they are colourants with their own plate (ISO 32000-2 §8.6.6.4), in gs — the
/// alternate. The row leads them by a colourant that is not on the device (`Options::unavailable`):
/// the engine path is the same as gs's, the numbers are the old ones. Where a name is the row's
/// subject, `unavailable` is not set.
pub const NAMES_MEANS: [&[u8]; 4] = [b"", b"N", b"No", b"Non"];

/// [`NAMES_MEANS`] for `Options::unavailable`.
pub fn names_means() -> Vec<Vec<u8>> {
    NAMES_MEANS.iter().map(|name| name.to_vec()).collect()
}

/// Render parameters in the gs setup: everything compared with the gs reference renders with them
/// — `Options::new(ppi)` and `bpc: true` (gs has black point compensation on at Relative and
/// Saturation, the group buffer — with it at any key). Where there is no gs reference — the
/// `Options::new` default.
///
pub fn gs_options(ppi: u32) -> ifpdf_render::Options {
    let mut options = ifpdf_render::Options::new(ppi);
    options.bpc = true;
    options
}

/// The check ([`kind_row_check`]): the own hash ≠ the file's hash; `color_gs_differs[kind] > 0`;
/// the render with this kind in the set (the other fields as in the row) = the file's hash.
///
///
///
#[allow(dead_code)]
pub struct KindRow {
    /// The case name (the page) of the set.
    pub case: &'static str,
    /// The device: `tiffsep` or `psdcmyk16`.
    pub device: &'static str,
    /// The resolution; 0 — any resolution of the set.
    pub ppi: u32,
    pub kind: ifpdf_render::ColorKind,
    /// More kinds by which the row leaves 'matched' (part 2: a §10 family page leaves by both Ts1
    /// and Ts3) — also in the set of the render with kinds and also with count > 0.
    pub also: &'static [ifpdf_render::ColorKind],
    /// The reason — a standard rule against a gs rule.
    pub why: &'static str,
}

/// The reason of a Ts2 kind row.
#[allow(dead_code)]
pub const LAB_WHITE_WHY: &str = "Lab с /WhitePoint ≠ D50: XYZ по белой, линейный Bradford к D50 (ISO 32000-2 §8.6.5.4; ICC.1:2022 приложение E); gs — значения Lab как D50 без адаптации";
/// The reason of a Ts3 kind row.
#[allow(dead_code)]
pub const CAL_WHY: &str = "CalRGB and CalGray: exact gamma, linear Bradford to D50 (ISO 32000-2 §8.6.5.2–§8.6.5.3; ICC.1:2022 Annex E); gs — CAT02 and gamma ⌊γ·256⌋/256";

/// A variant list row by the job key.
#[allow(dead_code)]
pub fn kind_row<'a>(
    rows: &'a [KindRow],
    case: &str,
    device: &str,
    ppi: u32,
) -> Option<&'a KindRow> {
    rows.iter()
        .find(|r| r.case == case && r.device == device && (r.ppi == 0 || r.ppi == ppi))
}

/// Parameters of a row with the row's kind in the set (the gs rule of the kind).
#[allow(dead_code)]
pub fn with_kind(options: &ifpdf_render::Options, row: &KindRow) -> ifpdf_render::Options {
    let mut options = options.clone();
    options.color_gs = options.color_gs.with(row.kind);
    for &kind in row.also {
        options.color_gs = options.color_gs.with(kind);
    }
    options
}

/// Checking a variant row: `own` — the own hash by the standard and its count, `kind_hash` — the
/// hash of the render with the kind in the set, `file` — the gs hash of the row in the TSV.
#[allow(dead_code)]
pub fn kind_row_check(
    row: &KindRow,
    own: &str,
    spent: &ifpdf_render::Spent,
    kind_hash: &str,
    file: &str,
) -> Result<(), String> {
    let kind = row.kind.name();
    if own == file {
        return Err(format!(
            "by the standard = gs, but the row is in the list of kind {kind}"
        ));
    }
    for each in std::iter::once(row.kind).chain(row.also.iter().copied()) {
        if spent.color_gs_differs[each.index()] == 0 {
            return Err(format!(
                "≠ gs without the count of kind {}: {:?}",
                each.name(),
                spent.color_gs_differs
            ));
        }
    }
    // A kind without gs code: no switch — the row is "by the standard without gs
    // reproduction", own ≠ gs with a count.
    if row.kind.has_gs_code() && kind_hash != file {
        return Err(format!("с видом {kind} в наборе {kind_hash} ≠ gs {file}"));
    }
    Ok(())
}

//
//
//
#[allow(dead_code)]
pub fn kinds_on_match(spent: &ifpdf_render::Spent) -> Option<String> {
    let gray = ifpdf_render::ColorKind::Gray.index();
    let others = spent
        .color_gs_differs
        .iter()
        .enumerate()
        .any(|(k, &n)| k != gray && n > 0);
    (spent.color.gray_exact > 0 || others).then(|| {
        format!(
            "a match with gs, but the count of a colour kind (exact Ts1 {}, kinds {:?})",
            spent.color.gray_exact, spent.color_gs_differs
        )
    })
}

/// A 'matched' row with the exact Ts1 sub-count: the count is by the rule, and the pixels matched
/// gs — a reason is required. The pixels are compared as for any 'matched' row.
///
#[allow(dead_code)]
pub struct SameRow {
    pub case: &'static str,
    pub device: &'static str,
    /// The resolution; 0 — any resolution of the set.
    pub ppi: u32,
    /// Why there is a count, yet the pixels are equal.
    pub why: &'static str,
}

/// A list row 'matched with the Ts1 count' by the job key.
#[allow(dead_code)]
pub fn same_row<'a>(
    rows: &'a [SameRow],
    case: &str,
    device: &str,
    ppi: u32,
) -> Option<&'a SameRow> {
    rows.iter()
        .find(|r| r.case == case && r.device == device && (r.ppi == 0 || r.ppi == ppi))
}

/// Narrowing [`kinds_on_match`] for a [`SameRow`] row: the exact Ts1 sub-count is lawful and
/// required (otherwise the row in the list is superfluous); the count of other kinds is an error.
#[allow(dead_code)]
pub fn kinds_on_same(spent: &ifpdf_render::Spent) -> Option<String> {
    let gray = ifpdf_render::ColorKind::Gray.index();
    let others = spent
        .color_gs_differs
        .iter()
        .enumerate()
        .any(|(k, &n)| k != gray && n > 0);
    if others {
        return Some(format!(
            "the row 'matched with the Ts1 count', but the count of the other colour kinds: {:?}",
            spent.color_gs_differs
        ));
    }
    (spent.color.gray_exact == 0).then(|| {
        "the row 'matched with the Ts1 count' without the exact Ts1 sub-count — superfluous in the list".to_string()
    })
}

/// Whether there is a `pdf.by_standard` entry other than the 'first event' Ts1 entry (with it a
/// 'matched' row is lawful).
#[allow(dead_code)]
pub fn by_standard_beyond_first(warnings: &[ifpdf_model::Warning]) -> bool {
    warnings.iter().any(|w| {
        w.code == "pdf.by_standard" && !w.text.starts_with(ifpdf_render::GRAY_FIRST_BY_STANDARD)
    })
}

/// Whether there is a `pdf.by_standard` entry other than the Ts1 entries (the exact sub-count,
/// of DeviceGray and of an ICCBased gray, and the 'first event'): a 'matched with the Ts1 count' row ([`SameRow`]) is lawful only with
/// them.
#[allow(dead_code)]
pub fn by_standard_beyond_gray(warnings: &[ifpdf_model::Warning]) -> bool {
    warnings.iter().any(|w| {
        w.code == "pdf.by_standard"
            && !w.text.starts_with(ifpdf_render::GRAY_FIRST_BY_STANDARD)
            && !w.text.starts_with(ifpdf_render::GRAY_BY_STANDARD)
            && !(w.text).starts_with(ifpdf_render::GRAY_PROFILE_BY_STANDARD)
    })
}

//
//
//
pub fn gs_rules(options: &mut ifpdf_render::Options, on: bool) {
    options.gs_mode = on;
    options.color_gs = if on {
        ifpdf_render::ColorGs::all_gs()
    } else {
        ifpdf_render::ColorGs::NONE
    };
}

/// A PDF page: page keys, resources, content and own objects from number 5.
#[derive(Clone, Debug, Default)]
pub struct Pdf {
    /// Keys of the page dictionary: `/MediaBox [..] /Rotate 90 …`.
    pub page: String,
    /// Keys of the `/Pages` node (inheritable attributes).
    pub pages: String,
    /// A resource dictionary without `<< >>`.
    pub resources: String,
    pub content: Vec<u8>,
    /// Objects 5, 6, …: bodies.
    pub objects: Vec<Vec<u8>>,
    /// Catalog keys on top of `/Type /Pages` with a leading space: ` /OCProperties <<…>>`.
    pub catalog: String,
}

impl Pdf {
    pub fn new(media: &str, content: &str) -> Pdf {
        Pdf {
            page: format!("/MediaBox [{media}]"),
            content: content.as_bytes().to_vec(),
            ..Pdf::default()
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut objects: Vec<Vec<u8>> = vec![
            format!("<< /Type /Catalog /Pages 2 0 R{} >>", self.catalog).into_bytes(),
            format!("<< /Type /Pages /Kids [3 0 R] /Count 1 {} >>", self.pages).into_bytes(),
            format!(
                "<< /Type /Page /Parent 2 0 R {} /Resources << {} >> /Contents 4 0 R >>",
                self.page, self.resources
            )
            .into_bytes(),
            stream("", &self.content),
        ];
        objects.extend(self.objects.iter().cloned());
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
}

/// Contours in the glyph 'A' of the `dots.ttf` fixture: each is one point, the path has one
/// `Move`.
pub const DOTS: u64 = 4_000;

/// A page with an embedded TrueType `/F1` from the fixture
/// `crates/ifpdf-font/tests/fixtures/dots.ttf` (code 65 — a glyph of [`DOTS`] one-point contours);
/// objects 5 and 6.
pub fn dots_pdf(media: &str, content: &str) -> Pdf {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-font/tests/fixtures/dots.ttf");
    let font = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut pdf = Pdf::new(media, content);
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestDots \
                     /FirstChar 65 /LastChar 65 /Widths [667] /FontDescriptor 6 0 R >> >>"
        .into();
    pdf.objects = vec![
        stream(&format!("/Length1 {}", font.len()), &font),
        b"<< /Type /FontDescriptor /FontName /PdfeTestDots /Flags 32 \
           /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
           /CapHeight 700 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
    ];
    pdf
}

/// A stream: dictionary keys and data.
pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

pub fn open(bytes: &[u8]) -> Document {
    let bytes = Bytes::from(bytes.to_vec());
    let doc = Document::open(bytes.clone(), &Limits::default()).expect("the file opens");
    opened()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(doc.instance(), bytes);
    doc
}

/// The bytes of the documents [`open`] opened, by `Document::instance`: the kept check of
/// [`render_with`] reopens them into an `Arc<Document>` for its store.
fn opened() -> &'static std::sync::Mutex<std::collections::HashMap<u64, Bytes>> {
    static OPENED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u64, Bytes>>> =
        std::sync::OnceLock::new();
    OPENED.get_or_init(Default::default)
}

/// A line of the kept checks' log (`S178_KEPT_LOG`): crate, test, outcome.
fn kept_log(outcome: &str) {
    if let Some(path) = std::env::var_os("S178_KEPT_LOG") {
        use std::io::Write;
        let test = std::thread::current().name().unwrap_or("").to_string();
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{}\t{test}\t{outcome}", env!("CARGO_CRATE_NAME"));
        }
    }
}

/// L5, the kept check of a served replay, in the suites whose pages only they hold (knockout,
/// isolated and soft-masked groups, codec images): the reopened document renders with the job's
/// options, `threads` 4 and `band_rows` the random rows of [`A2::Full`], through a new store; that
/// render equals the one-band `want`. When the store then holds a page record, the same options
/// render through it again and equal the capturing render: [`banded_view`],
/// `Rendered::spent.memory` and the second value, whose `image_work` may only be lower.
fn served_check(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
    want: &(Option<Plates>, String),
    (rows, seed): (u32, u64),
) {
    if !matches!(
        env!("CARGO_CRATE_NAME"),
        "transparency" | "group_color" | "images"
    ) || options.kept.is_some()
    {
        return;
    }
    let bytes = opened()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&doc.instance())
        .cloned();
    let Some(bytes) = bytes else {
        kept_log("served: not opened by common::open");
        return;
    };
    let again = std::sync::Arc::new(Document::open(bytes, &Limits::default()).expect("reopens"));
    let Some(Ok(again_page)) = again.page(page.number()) else {
        kept_log("served: page not found");
        return;
    };
    let kept = ifpdf_render::KeptDocument::new(again.clone(), u64::MAX);
    let mut through = options.clone();
    through.threads = 4;
    through.band_rows = rows;
    through.kept = Some(kept.clone());
    let captured = ifpdf_render::render_measured(&again, &again_page, &through);
    let view = banded_view(&captured);
    assert!(
        view.0 == want.0 && view.1 == want.1,
        "L5: the capturing render, bands of {rows} rows (key {seed:016x}) ≠ one band:\n{}\n{}",
        view.1,
        want.1
    );
    if kept.stats().pages == 0 {
        kept_log(match captured.0 {
            Ok(_) => "served: no record, one band",
            Err(_) => "served: no record, refused",
        });
        return;
    }
    let hits = kept.stats().page_hits;
    let mut got = ifpdf_render::render_measured(&again, &again_page, &through);
    assert!(
        got.1.image_work <= captured.1.image_work,
        "L5: the actual image_work {} > {}",
        got.1.image_work,
        captured.1.image_work
    );
    got.1.image_work = captured.1.image_work;
    let memory = |r: &Result<ifpdf_render::Rendered, ifpdf_render::Error>| {
        r.as_ref().ok().map(|r| r.spent.memory)
    };
    assert_eq!(
        memory(&got.0),
        memory(&captured.0),
        "L5: Rendered::spent.memory"
    );
    assert_eq!(
        format!("{:?}", got.1),
        format!("{:?}", captured.1),
        "L5: the second value"
    );
    let (got, want) = (banded_view(&got), banded_view(&captured));
    assert!(
        got.0 == want.0 && got.1 == want.1,
        "L5: a served render (key {seed:016x}) ≠ the capturing one:\n{}\n{}",
        got.1,
        want.1
    );
    kept_log(if kept.stats().page_hits > hits {
        "served: checked"
    } else {
        "served: record not served"
    });
}

/// The kept check of [`A2::Full`]: the document reopened from the bytes [`open`] read, a store
/// without a limit warmed by the same options at half the resolution, then the asked options
/// served by the store give the result of the one-band render `one`: what [`banded_view`] holds
/// and `Rendered::spent.memory`. The actual work of a served render (the second value) may show
/// less `image_work` (a record replaces a decode), never more. A document not opened by [`open`]
/// and a warm-up that left no entry end the check. With the environment variable `S178_KEPT_LOG`,
/// a line per job (crate, test, outcome) is appended to that file.
fn kept_check<C: std::fmt::Debug>(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
    one: &(
        Result<ifpdf_render::Rendered, ifpdf_render::Error>,
        ifpdf_render::Spent,
        C,
    ),
) {
    let log = |outcome: &str| {
        if let Some(path) = std::env::var_os("S178_KEPT_LOG") {
            use std::io::Write;
            let test = std::thread::current().name().unwrap_or("").to_string();
            if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(file, "{}\t{test}\t{outcome}", env!("CARGO_CRATE_NAME"));
            }
        }
    };
    if options.kept.is_some() {
        return;
    }
    let bytes = opened()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&doc.instance())
        .cloned();
    let Some(bytes) = bytes else {
        log("not opened by common::open");
        return;
    };
    let again = std::sync::Arc::new(Document::open(bytes, &Limits::default()).expect("reopens"));
    let Some(Ok(again_page)) = again.page(page.number()) else {
        log("page not found");
        return;
    };
    let kept = ifpdf_render::KeptDocument::new(again.clone(), u64::MAX);
    let mut warm = options.clone();
    warm.kept = Some(kept.clone());
    match options.resolution {
        None => warm.ppi = (options.ppi / 2).max(1),
        Some([x, y]) => warm.resolution = Some([(x / 2.0).max(1.0), (y / 2.0).max(1.0)]),
    }
    let warmed = ifpdf_render::render_measured(&again, &again_page, &warm);
    if kept.stats().items == 0 {
        log(match warmed.0 {
            Ok(_) => "no entries",
            Err(_) => "no entries, warm-up failed",
        });
        return;
    }
    let mut served = options.clone();
    served.kept = Some(kept);
    let mut got = ifpdf_render::render_measured(&again, &again_page, &served);
    assert!(
        got.1.image_work <= one.1.image_work,
        "kept: the actual image_work {} > fresh {}",
        got.1.image_work,
        one.1.image_work
    );
    got.1.image_work = one.1.image_work;
    // `Spent::memory` counts what the render holds: a served image is not decoded, so its codec
    // memory is not in it; every other field is equal.
    let memory = |r: &Result<ifpdf_render::Rendered, ifpdf_render::Error>| {
        r.as_ref().ok().map(|r| r.spent.memory)
    };
    match (memory(&got.0), memory(&one.0)) {
        (Some(served), Some(fresh)) => assert!(
            served <= fresh,
            "kept: Rendered::spent.memory, served {served} > fresh {fresh}"
        ),
        (served, fresh) => assert_eq!(served, fresh, "kept: Rendered::spent.memory"),
    }
    let (got, want) = (banded_view(&got), banded_view(one));
    assert!(
        got.0 == want.0 && got.1 == want.1,
        "kept: a render served by the store ≠ fresh:\n{}\n{}",
        got.1,
        want.1
    );
    log(match warmed.0 {
        Ok(_) => "checked",
        Err(_) => "checked, warm-up failed",
    });
}

//
//
pub fn gs_number(token: &str) -> f32 {
    let Some((int, frac)) = token.split_once('.') else {
        return token.parse::<i64>().unwrap() as f32;
    };
    let negative = int.starts_with('-');
    let int = int.trim_start_matches(['-', '+']);
    let whole = int.bytes().fold(0i32, |n, d| {
        n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
    });
    let (mut n, mut d) = (0f32, 1f32);
    for digit in frac.bytes() {
        if n > (f32::MAX - 9.0) / 10.0 {
            break;
        }
        n = 10f32.mul_add(n, f32::from(digit - b'0'));
        d *= 10.0;
    }
    let v = whole as f32 + n / d;
    if negative { -v } else { v }
}

/// u = ⌊c·65535⌋ of a number read as gs reads it.
pub fn unit_of(token: &str) -> u32 {
    let c = gs_number(token).clamp(0.0, 1.0);
    (f64::from(c) * 65535.0).floor() as u32
}

/// A decimal notation of a component with u = ⌊c·65535⌋ exactly `u`.
pub fn component_for(u: u32) -> String {
    if u == 65535 {
        return "1".into();
    }
    for digits in [9, 10, 8, 11] {
        for shift in [0.5, 0.25, 0.75] {
            let text = format!("{:.*}", digits, (f64::from(u) + shift) / 65535.0);
            if unit_of(&text) == u {
                return text;
            }
        }
    }
    panic!("no entry for u = {u}")
}

/// A deterministic generator (a 64-bit Knuth LCG).
pub struct Lcg(pub u64);

impl Lcg {
    pub fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 11
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        self.next() as f64 / (1u64 << 53) as f64
    }

    /// An integer in [0, n).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// A number in [lo, hi) with the step 1/256.
    pub fn grid(&mut self, lo: f64, hi: f64) -> String {
        let steps = ((hi - lo) * 256.0) as u64;
        let v = lo + self.below(steps) as f64 / 256.0;
        fmt(v)
    }

    /// A number in [lo, hi) with 2–3 digits.
    pub fn decimal(&mut self, lo: f64, hi: f64) -> String {
        let digits = 2 + self.below(2) as usize;
        format!("{:.*}", digits, lo + (hi - lo) * self.unit())
    }
}

/// A number notation without an exponent and extra zeros.
pub fn fmt(v: f64) -> String {
    let mut s = format!("{v:.10}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" { "0".into() } else { s }
}

// ---------- profiles ----------

pub const GREY: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sGrey-v4.icc");
pub const SRGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
pub const ISOCOATED: &[u8] = include_bytes!("../../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
pub const CGATS: &[u8] =
    include_bytes!("../../../ifpdf-color/tests/fixtures/CGATS001Compat-v2-micro.icc");
pub const PSO: &[u8] =
    include_bytes!("../../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");

/// `profile` without its tags of a signature that starts with `of` (ICC.1:2022, 7.3): their entries
/// of the tag table get a signature no reader knows.
pub fn without_tags(profile: &[u8], of: &[u8]) -> Vec<u8> {
    let mut out = profile.to_vec();
    let count = u32::from_be_bytes(profile[128..132].try_into().unwrap()) as usize;
    let mut renamed = 0;
    for entry in out[132..132 + 12 * count].chunks_mut(12) {
        if entry.starts_with(of) {
            entry[0] = b'x';
            renamed += 1;
        }
    }
    assert!(renamed > 0, "no such tag");
    out
}

/// The profile set of a run: the reference one (`gsref.txt`) or a foreign CMYK
/// (`gsref-foreign.txt`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Set {
    Gsref,
    Foreign,
}

impl Set {
    pub fn name(self) -> &'static str {
        match self {
            Set::Gsref => "gsref",
            Set::Foreign => "foreign",
        }
    }

    /// The `--profiles` list file of the `gsref` recipe.
    pub fn list(self) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color");
        match self {
            Set::Gsref => root.join("profiles/gsref.txt"),
            Set::Foreign => root.join("tests/fixtures/gsref-foreign.txt"),
        }
    }

    /// The profiles of the `gsref` recipe.
    pub fn recipe(self) -> gsref::Profiles {
        gsref::Profiles::load(&self.list()).expect("list of profiles")
    }

    /// The render's profiles: built-in or the same bytes as the recipe's; one set per process (the
    /// default links are built once).
    pub fn render(self) -> ifpdf_render::Profiles {
        use std::sync::{Arc, OnceLock};
        static FOREIGN: OnceLock<ifpdf_render::Profiles> = OnceLock::new();
        match self {
            Set::Gsref => ifpdf_render::Profiles::default(),
            Set::Foreign => FOREIGN
                .get_or_init(|| {
                    let cmyk: Arc<[u8]> = Arc::from(ISOCOATED);
                    ifpdf_render::Profiles::new(
                        Arc::from(GREY),
                        Arc::from(SRGB),
                        Arc::from(CGATS),
                        cmyk,
                    )
                })
                .clone(),
        }
    }
}

// ---------- gsref ----------

/// The raster of the `gsref` side from the render's plates.
pub fn to_gsref(plates: &Plates) -> gsref::Rendered {
    let bits = match plates.bits {
        Bits::Eight => gsref::Bits::Eight,
        Bits::Sixteen => gsref::Bits::Sixteen,
    };
    gsref::Rendered {
        width: plates.width,
        height: plates.height,
        bits,
        plates: plates
            .planes
            .iter()
            .map(|plane| gsref::Plane {
                name: plane.name.as_bytes().to_vec(),
                ink: match &plane.samples {
                    Samples::U8(v) => gsref::Samples::U8(v.clone()),
                    Samples::U16(v) => gsref::Samples::U16(v.clone()),
                },
            })
            .collect(),
        rgb: None,
        composite: None,
    }
}

/// The raster of the `gsref` side at `psdcmyk16`: as [`to_gsref`] and, if the shared buffer has
/// free slots for a colourant, its nameless copies for each free slot — as the `pdfe` side of
/// the stand.
pub fn to_gsref_psd(plates: &Plates) -> gsref::Rendered {
    let mut rendered = to_gsref(plates);
    if let Some(shared) = &plates.shared {
        let ink = match shared {
            Samples::U8(v) => gsref::Samples::U8(v.clone()),
            Samples::U16(v) => gsref::Samples::U16(v.clone()),
        };
        if !ink.is_blank() {
            for _ in 0..plates.free {
                rendered.plates.push(gsref::Plane {
                    name: Vec::new(),
                    ink: ink.clone(),
                });
            }
        }
    }
    rendered
}

/// The plate set hash: sha256 of the `gsref::plane_hash` of the plates in order — C, M, Y, K, then
/// the spot colourants in `tiffsep` order.
pub fn plates_hash(rendered: &gsref::Rendered) -> String {
    let mut all = Vec::new();
    for plane in &rendered.plates {
        all.extend_from_slice(&gsref::plane_hash(
            rendered.width,
            rendered.height,
            rendered.bits,
            plane,
        ));
    }
    gsref::hex(&gsref::sha256(&all))
}

/// Whether the comparison with gs runs: off macOS — skipped with a line in stderr; on macOS — only
/// `PDFE_GSREF_SKIP=1`. On macOS without gs or with a foreign manifest the test fails.
pub fn gs_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: skipped — the gs reference is computed on macOS only");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("{test}: skipped — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

pub const GS: &str = "/opt/homebrew/bin/gs";

//
pub fn cache() -> gsref::Cache {
    let root = gsref::cli::cache_root(None).expect("cache root");
    gsref::Cache::open(&root, Path::new(GS), gsref::Options::default()).expect("gsref cache")
}

/// A temporary folder, removed at the end.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(name: &str) -> Temp {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("pdfe-render-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Temp(fs::canonicalize(&dir).unwrap())
    }

    pub fn keep(self) -> PathBuf {
        let path = self.0.clone();
        std::mem::forget(self);
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The `gsref` input: a file in the folder `dir`, the name is the sha256.
pub fn input(dir: &Path, name: &str, pdf: &[u8]) -> gsref::Input {
    let sha256 = gsref::sha256(pdf);
    let path = dir.join(format!("{}.pdf", gsref::hex(&sha256)));
    if !path.exists() {
        fs::write(&path, pdf).unwrap();
    }
    gsref::Input {
        path,
        label: Some(name.to_string()),
        sha256,
        tags: Vec::new(),
    }
}

/// The same file with an explicit `/SA false` at the start of the content: an increment (new
/// objects 3 — the page with `/PDFE_SA0` in `/ExtGState` — and the stream `/PDFE_SA0 gs`,
/// `/Contents [N 0 R 4 0 R]`). The initial `/SA` by ISO 32000-1 (Table 52) is `false`, gs turns
/// stroke adjustment on itself below 150 ppi: this is an equivalent gs input. The files are from
/// `Pdf::bytes` and `Page::bytes` of the text synthetics (the catalog is object 1, the page — 3,
/// the stream — 4).
pub fn sa_false(pdf: &[u8]) -> Vec<u8> {
    let find = |from: usize, what: &[u8]| {
        pdf[from..]
            .windows(what.len())
            .position(|w| w == what)
            .map(|k| k + from)
    };
    let start = find(0, b"\n3 0 obj\n").expect("the page is object 3") + 9;
    let end = find(start, b"\nendobj").expect("end of object 3");
    let page = String::from_utf8(pdf[start..end].to_vec()).expect("page dictionary");
    let tail = String::from_utf8_lossy(&pdf[pdf.len().saturating_sub(64)..]).into_owned();
    let size: usize = {
        let t = String::from_utf8_lossy(pdf);
        let k = t.rfind("/Size ").expect("/Size");
        t[k + 6..]
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let prev: usize = tail
        .rsplit("startxref")
        .next()
        .and_then(|t| t.split_whitespace().next())
        .and_then(|t| t.parse().ok())
        .expect("startxref");
    assert!(page.contains("/Contents 4 0 R"), "{page}");
    let page = page.replace("/Contents 4 0 R", &format!("/Contents [{size} 0 R 4 0 R]"));
    let page = if page.contains("/ExtGState <<") {
        page.replacen(
            "/ExtGState <<",
            "/ExtGState << /PDFE_SA0 << /SA false >>",
            1,
        )
    } else {
        assert!(page.contains("/Resources << "), "{page}");
        page.replacen(
            "/Resources << ",
            "/Resources << /ExtGState << /PDFE_SA0 << /SA false >> >> ",
            1,
        )
    };
    let mut out = pdf.to_vec();
    let at_page = out.len();
    out.extend_from_slice(format!("3 0 obj\n{page}\nendobj\n").as_bytes());
    let at_stream = out.len();
    let body = b"/PDFE_SA0 gs\n";
    out.extend_from_slice(
        format!("{size} 0 obj\n<< /Length {} >>\nstream\n", body.len()).as_bytes(),
    );
    out.extend_from_slice(body);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    let xref = out.len();
    out.extend_from_slice(
        format!(
            "xref\n3 1\n{at_page:010} 00000 n \n{size} 1\n{at_stream:010} 00000 n \ntrailer\n<< \
             /Size {} /Root 1 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n",
            size + 1
        )
        .as_bytes(),
    );
    out
}

/// The A2 check depth of [`render_with`]. Ordered by depth: `Off` < `Light` < `Full`.
///
///
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum A2 {
    /// No check: this input with these settings has already been checked in the process, not
    /// shallower (principle 5 — the render is the same).
    Off,
    /// One small band height — [`LIGHT_ROWS`] rows (for a page not taller than 13 rows — half its
    /// height: a band seam exists for a page of any height), 4 threads at 8 bit and 1 at 16; no
    /// passes.
    Light,
    /// The full set: all band heights 1, 2, 3, 7, 64 rows and a random one (1–32 rows), threads 4
    /// and 1 alternately, and passes (2–3 passes, bands of 1–16 rows, 1 or 4 threads). The sequence
    /// is from the job key (the hash of the one-band render and of the settings), not from a
    /// counter: the heights and threads of a call do not depend on the order of calls and on the
    /// test's threads.
    Full,
}

/// The band height of the light A2 check.
///
pub const LIGHT_ROWS: u32 = 7;

/// The same render by bands (heights 1, 2, 3, 7, 64 rows and a random one; threads 1 and 4) and by
/// passes gives the same plates, `Spent` (except `memory`), warnings, complaints and errors as the
/// one-band render (the caller's `band_rows`). A refusal by the additive limit `pixels` or
/// `memory` — only the kind and the limit (R4).
pub fn render(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
) -> Result<ifpdf_render::Rendered, ifpdf_render::Error> {
    render_with(doc, page, options, A2::Full)
}

/// The job key for the sequence of [`A2::Full`]: the hash of the one-band render (the plate sizes
/// and everything else as a string — [`banded_view`]) and of the settings that the check does not
/// change. Principle 5: the same input with the same settings — the same key in any order of calls.
fn seed(options: &ifpdf_render::Options, want: &(Option<Plates>, String)) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    want.1.hash(&mut h);
    if let Some(plates) = &want.0 {
        (plates.width, plates.height, plates.planes.len()).hash(&mut h);
    }
    (
        options.ppi,
        options.bits == Bits::Sixteen,
        options.draft,
        options.smooth_mask,
        options.band_rows,
        options.threads,
        options.pass_rows,
    )
        .hash(&mut h);
    h.finish()
}

/// The Fibonacci multiplier — the spread of the key bits.
const SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;

/// [`render`] with the chosen check depth.
pub fn render_with(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
    depth: A2,
) -> Result<ifpdf_render::Rendered, ifpdf_render::Error> {
    let one = ifpdf_render::render_measured(doc, page, options);
    if depth == A2::Off {
        return one.0;
    }
    let want = banded_view(&one);
    let seed = seed(options, &want);
    if depth == A2::Light {
        let height = one.0.as_ref().map_or(48, |r| r.plates.height);
        let rows = LIGHT_ROWS.min(height.div_ceil(2)).max(1);
        let threads = if options.bits == Bits::Sixteen { 1 } else { 4 };
        same_in_bands(doc, page, options, &want, (rows, threads, seed));
        return one.0;
    }
    kept_check(doc, page, options, &one);
    let spread = seed.wrapping_mul(SPREAD);
    let random = 1 + (spread >> 59) as u32;
    served_check(doc, page, options, &want, (random, seed));
    for (k, rows) in [1, 2, 3, 7, 64, random].into_iter().enumerate() {
        let threads = if (seed ^ k as u64).is_multiple_of(2) {
            4
        } else {
            1
        };
        same_in_bands(doc, page, options, &want, (rows, threads, seed));
    }
    // Passes (R2, R3): 2 or 3 passes of the streaming render — the same rows and outcome.
    let parts = 2 + ((seed >> 8) % 2) as u32;
    let mut passed = options.clone();
    passed.pass_rows = match &one.0 {
        Ok(r) => r.plates.height.div_ceil(parts).max(1),
        Err(_) => 16,
    };
    passed.band_rows = 1 + (spread.rotate_left(16) >> 60) as u32;
    passed.threads = if (seed >> 16).is_multiple_of(3) { 1 } else { 4 };
    // An error in the first pass — the work of bands (`pixels`, `touched`, the compositor's 'gs
    // differs') only of its rows: with an error it is not compared.
    let mut rows = rows_measured(doc, page, &passed);
    // Work per pass: phase A repeats at each pass out of the page budget, and a page whose work in
    // one pass is within the limit can be refused by the work limit in passes — `need`, the sum
    // over passes, a multiple of the pass work, is above the limit. Then — the same passes with the
    // work limits × 64: the rows and the outcome as with one pass.
    //
    if let (Err(ifpdf_render::Error::Limit { what, need, limit }), Ok(_)) = (&rows.0, &one.0) {
        let each = pass_work(what, &one.1, &format!("{:?}", one.2));
        assert!(
            each.iter()
                .any(|&w| w > 0 && w <= *limit && need % w == 0 && need / w >= 2)
                && need > limit,
            "A2: passes of {} rows — refusal {what} {need} > {limit}, the work of a pass {each:?}",
            passed.pass_rows
        );
        scale_work(&mut passed, 64);
        rows = rows_measured(doc, page, &passed);
    }
    let want = match (&rows.0, &one.0) {
        (Err(_), Err(error)) => {
            let mut whole = (Err(error.clone()), one.1, one.2);
            for spent in [&mut rows.1, &mut whole.1] {
                spent.pixels = 0;
                spent.touched = 0;
                spent.compose_gs_differs = Default::default();
            }
            banded_view(&whole)
        }
        _ => want,
    };
    let got = banded_view(&rows);
    assert!(
        got.0 == want.0 && got.1 == want.1,
        "A2: passes of {} rows, bands of {}, threads {} (key {seed:016x}) ≠ one band:\n{}\n{}",
        passed.pass_rows,
        passed.band_rows,
        passed.threads,
        got.1,
        want.1
    );
    one.0
}

/// A render by bands of `rows` rows in `threads` threads (the job key `seed`) — the same as one
/// band (`want`).
fn same_in_bands(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
    want: &(Option<Plates>, String),
    (rows, threads, seed): (u32, usize, u64),
) {
    let mut banded = options.clone();
    banded.band_rows = rows;
    banded.threads = threads;
    let got = banded_view(&ifpdf_render::render_measured(doc, page, &banded));
    assert!(
        got.0 == want.0 && got.1 == want.1,
        "A2: bands of {rows} rows, threads {threads} (key {seed:016x}) ≠ one band:\n{}\n{}",
        got.1,
        want.1
    );
}

/// The work of one pass by the name of the pass work limit (`ifpdf_render`, `pass_work_over`): from
/// the render's `Spent` or the interpreter's `Spent` (its `Debug` — the module is included by
/// crates without `ifpdf-content`). `decoded` has both counters.
fn pass_work(what: &str, spent: &ifpdf_render::Spent, content: &str) -> Vec<u64> {
    let field = |name: &str| -> Option<u64> {
        let at = content.find(&format!(" {name}: "))? + name.len() + 3;
        content[at..]
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    };
    let render = match what {
        "work" => Some(spent.work),
        "image_work" => Some(spent.image_work),
        "stroke_segments" => Some(spent.stroke_segments),
        "stroke_edges" => Some(spent.stroke_edges),
        "stroke_thin_pixels" => Some(spent.stroke_thin_pixels),
        "shade_bytes" => Some(spent.shade_bytes),
        "shade_pieces" => Some(spent.shade_pieces),
        "function_ops" => Some(spent.color.function_ops),
        "links" => Some(u64::from(spent.color.links)),
        "decoded" => Some(spent.color.decoded),
        "opcodes" => Some(spent.fonts.opcodes),
        "loads" => Some(spent.fonts.loads),
        "sizes" => Some(spent.fonts.sizes),
        "programs" => Some(spent.fonts.programs),
        _ => None,
    };
    let interpreter = match what {
        "operators" | "bytes" | "glyphs" | "decoded" => field(what),
        _ => None,
    };
    render.into_iter().chain(interpreter).collect()
}

/// The pass work limits × `k` (saturating).
pub fn scale_work(o: &mut ifpdf_render::Options, k: u64) {
    let u = |v: &mut u64| *v = v.saturating_mul(k);
    let z = |v: &mut usize| *v = v.saturating_mul(k as usize);
    u(&mut o.content.operators);
    u(&mut o.content.bytes);
    u(&mut o.content.glyphs);
    z(&mut o.content.decoded);
    u(&mut o.limits.work);
    u(&mut o.limits.image_work);
    u(&mut o.limits.stroke_segments);
    u(&mut o.limits.stroke_edges);
    u(&mut o.limits.stroke_thin_pixels);
    u(&mut o.limits.shade_bytes);
    u(&mut o.limits.shade_pieces);
    u(&mut o.color.function_ops);
    o.color.links = o.color.links.saturating_mul(k as u32);
    z(&mut o.color.decoded);
    u(&mut o.fonts.opcodes);
    u(&mut o.fonts.loads);
    u(&mut o.fonts.sizes);
    u(&mut o.fonts.programs);
}

/// A streaming render ([`ifpdf_render::render_rows_masked_measured`]) with plates assembled from
/// the rows of the passes; the masks of the passes are joined into `Rendered::smooth` (every test
/// that sets `smooth_mask` compares the mask of 2–3 passes with that of `render`). The
/// interpreter's work — without a type name: the module is included also by crates without
/// `ifpdf-content` in their dependencies (`ifpdf-preview`).
pub fn rows_measured(
    doc: &Document,
    page: &ifpdf_model::Page<'_>,
    options: &ifpdf_render::Options,
) -> (
    Result<ifpdf_render::Rendered, ifpdf_render::Error>,
    ifpdf_render::Spent,
    impl std::fmt::Debug + use<>,
) {
    let mut parts: Vec<Plates> = Vec::new();
    let mut masks: Vec<ifpdf_render::SmoothMask> = Vec::new();
    let mut next = 0u32;
    let mut sink = |y0: u32, rows: Plates, mask: Option<ifpdf_render::SmoothMask>| {
        assert_eq!(y0, next, "the rows of the passes are not in order");
        next = y0 + rows.height;
        assert_eq!(mask.is_some(), options.smooth_mask, "a mask per pass");
        if let Some(mask) = mask {
            assert_eq!(
                (mask.width, mask.height, mask.sources.len()),
                (
                    rows.width,
                    rows.height,
                    rows.width as usize * rows.height as usize
                ),
                "the mask covers the rows of its pass"
            );
            masks.push(mask);
        }
        parts.push(rows);
        Ok(())
    };
    let (result, spent, content) =
        ifpdf_render::render_rows_masked_measured(doc, page, options, &mut sink);
    let result = result.map(|mut rendered| {
        assert!(rendered.smooth.is_none(), "the outcome keeps no mask");
        if options.smooth_mask {
            rendered.smooth = Some(ifpdf_render::SmoothMask {
                width: rendered.plates.width,
                height: masks.iter().map(|mask| mask.height).sum(),
                sources: masks.iter().flat_map(|mask| mask.sources.clone()).collect(),
            });
        }
        for (index, plane) in rendered.plates.planes.iter_mut().enumerate() {
            for part in &parts {
                match (&mut plane.samples, &part.planes[index].samples) {
                    (Samples::U8(all), Samples::U8(rows)) => all.extend_from_slice(rows),
                    (Samples::U16(all), Samples::U16(rows)) => all.extend_from_slice(rows),
                    _ => panic!("the bit depth of the passes"),
                }
            }
        }
        if let Some(shared) = &mut rendered.plates.shared {
            for part in &parts {
                match (&mut *shared, &part.shared) {
                    (Samples::U8(all), Some(Samples::U8(rows))) => all.extend_from_slice(rows),
                    (Samples::U16(all), Some(Samples::U16(rows))) => all.extend_from_slice(rows),
                    _ => panic!("the shared buffer of the passes"),
                }
            }
        }
        rendered
    });
    (result, spent, content)
}

/// Comparable parts of a render: the plates and everything else as a string (`Spent::memory` — 0).
fn banded_view<C: std::fmt::Debug>(
    r: &(
        Result<ifpdf_render::Rendered, ifpdf_render::Error>,
        ifpdf_render::Spent,
        C,
    ),
) -> (Option<Plates>, String) {
    let mut spent = r.1;
    spent.memory = 0;
    match &r.0 {
        Ok(rendered) => {
            let mut inner = rendered.spent;
            inner.memory = 0;
            (
                Some(rendered.plates.clone()),
                format!(
                    "{:?} {:?} {:?} {:?} {:?} {:?}",
                    rendered.warnings,
                    rendered.repairs,
                    rendered.skipped,
                    inner,
                    rendered.content,
                    rendered.smooth
                ),
            )
        }
        Err(ifpdf_render::Error::Limit {
            what: what @ ("pixels" | "memory"),
            limit,
            ..
        }) => (None, format!("{what} {limit}")),
        Err(error) => (None, format!("{error:?} {spent:?} {:?}", r.2)),
    }
}

/// An ICC v2 GRAY γ 2.2 profile: not the output gray of step 0.
///
pub fn g22_icc() -> Vec<u8> {
    fn s15(x: f64) -> [u8; 4] {
        ((x * 65536.0).round() as i32).to_be_bytes()
    }
    let mut desc = b"desc\0\0\0\0".to_vec();
    desc.extend(9u32.to_be_bytes());
    desc.extend(b"s149 g22\0");
    desc.extend([0u8; 78]);
    let mut wtpt = b"XYZ \0\0\0\0".to_vec();
    for v in [0.9642, 1.0, 0.8249] {
        wtpt.extend(s15(v));
    }
    let mut trc = b"curv\0\0\0\0".to_vec();
    trc.extend(1u32.to_be_bytes());
    trc.extend(563u16.to_be_bytes());
    trc.extend([0u8; 2]);
    let mut tags = vec![(*b"desc", desc), (*b"wtpt", wtpt), (*b"kTRC", trc)];
    let off = 128 + 4 + 12 * tags.len();
    let mut table = (tags.len() as u32).to_be_bytes().to_vec();
    let mut body = Vec::new();
    for (sig, data) in &mut tags {
        while data.len() % 4 != 0 {
            data.push(0);
        }
        table.extend_from_slice(sig);
        table.extend(((off + body.len()) as u32).to_be_bytes());
        table.extend((data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
    }
    let size = (off + body.len()) as u32;
    let mut head = size.to_be_bytes().to_vec();
    head.extend([0u8; 4]);
    head.extend([2, 0x10, 0, 0]);
    head.extend(b"mntrGRAYXYZ ");
    head.extend([0u8; 12]);
    head.extend(b"acsp");
    head.extend([0u8; 28]);
    for v in [0.9642, 1.0, 0.8249] {
        head.extend(s15(v));
    }
    head.extend([0u8; 48]);
    assert_eq!(head.len(), 128);
    head.extend(table);
    head.extend(body);
    head
}
