//! A3, 'corpus streams': each DCT and JPX stream of the corpus page images (each image stream
//! object, without inline ones) — as an image on a synthetic page, without `/SMask`, `/Mask` and
//! `SMaskInData`, at 1:1 (72 ppi, sample = pixel) and at a random matrix (the seed — from the hash
//! of the 1:1 page). The own render against gs: the recipe with the profiles `gsref.txt`, `tiffsep`
//! and `psdcmyk16`.
//!
//! Expectation: DCT and JPX — only 'matched', 1,324 works at the current corpus (331 streams × 2
//! pages × 2 devices); 'we cannot', 'matched within tolerance', a discrepancy — a test error. The
//! output — only the count and the first 16 characters of the sha256 of the synthetic page: no
//! corpus file names, `/Info` or colourant names. `#[ignore]`: the corpus and gs are needed; the
//! references — one gs process each, then the comparison in 2 threads. The cache —
//! `PDFE_GSREF_CACHE` or `target/tmp/gsref-streams`.
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test image_streams -- --ignored --nocapture --test-threads=1
//! ```

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Dict, Document, Limits, ObjId, Object};
use ifpdf_render::{Bits, Error, Rendered, render};

//
fn stand_list() -> std::path::PathBuf {
    gsref::cli::main_checkout()
        .expect("main checkout")
        .join("corpus-private/s112/stand_list.txt")
}

/// The image dictionary keys that are carried to the synthetic page.
const KEPT: [&[u8]; 7] = [
    b"Width",
    b"Height",
    b"BitsPerComponent",
    b"ColorSpace",
    b"Decode",
    b"Intent",
    b"Interpolate",
];

/// A corpus stream on a synthetic page.
struct Found {
    codec: &'static str,
    /// The kind of `/ColorSpace`: the name, for an array — the first name (`Indexed` — with the
    /// base).
    space: String,
    interpolate: bool,
    /// Pages: 1:1 and a random matrix.
    pdfs: [Vec<u8>; 2],
    width: u64,
    height: u64,
}

impl Found {
    fn key(&self) -> String {
        gsref::hex(&gsref::sha256(&self.pdfs[0]))[..16].to_string()
    }
}

/// Carrying the objects of a corpus file into a synthetic one: references — copies with new
/// numbers.
struct Copier<'a> {
    doc: &'a Document,
    /// The number of the first carried object; the image is before it.
    first: usize,
    objects: Vec<Vec<u8>>,
    map: BTreeMap<ObjId, usize>,
}

impl Copier<'_> {
    fn object(&mut self, object: &Object, out: &mut Vec<u8>) -> Option<()> {
        match object {
            Object::Null => out.extend_from_slice(b"null"),
            Object::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
            Object::Int(i) => out.extend_from_slice(i.to_string().as_bytes()),
            Object::Real(r) => out.extend_from_slice(r.lexeme()),
            Object::Str(s) => {
                out.push(b'<');
                for b in s {
                    out.extend_from_slice(format!("{b:02x}").as_bytes());
                }
                out.push(b'>');
            }
            Object::Name(n) => name(n.as_bytes(), out),
            Object::Array(items) => {
                out.push(b'[');
                for item in items {
                    out.push(b' ');
                    self.object(item, out)?;
                }
                out.extend_from_slice(b" ]");
            }
            Object::Dict(dict) => self.dict(dict, &[], out)?,
            Object::Ref(id) => {
                let n = self.copy(*id)?;
                out.extend_from_slice(format!("{n} 0 R").as_bytes());
            }
        }
        Some(())
    }

    /// A dictionary without the `skip` keys.
    fn dict(&mut self, dict: &Dict, skip: &[&[u8]], out: &mut Vec<u8>) -> Option<()> {
        out.extend_from_slice(b"<<");
        for (key, value) in dict.iter() {
            if skip.contains(&key.as_bytes()) {
                continue;
            }
            out.push(b' ');
            name(key.as_bytes(), out);
            out.push(b' ');
            self.object(value, out)?;
        }
        out.extend_from_slice(b" >>");
        Some(())
    }

    fn copy(&mut self, id: ObjId) -> Option<usize> {
        if let Some(&n) = self.map.get(&id) {
            return Some(n);
        }
        // The copy limit: chains of colour space references are short.
        if self.objects.len() > 1000 {
            return None;
        }
        let n = self.first + self.objects.len();
        self.objects.push(Vec::new());
        self.map.insert(id, n);
        let parsed = self.doc.get(id).ok()??;
        let mut body = Vec::new();
        match &parsed.body {
            Body::Object(object) => self.object(object, &mut body)?,
            Body::Stream(stream) => {
                self.dict(&stream.dict, &[b"Length"], &mut body)?;
                body.truncate(body.len() - 2);
                body.extend_from_slice(
                    format!("/Length {} >>\nstream\n", stream.data.len()).as_bytes(),
                );
                body.extend_from_slice(&stream.data);
                body.extend_from_slice(b"\nendstream");
            }
        }
        self.objects[n - self.first] = body;
        Some(n)
    }
}

/// A PDF name with `#xx` outside the printable characters and at the delimiters.
fn name(bytes: &[u8], out: &mut Vec<u8>) {
    out.push(b'/');
    for &b in bytes {
        if (0x21..=0x7e).contains(&b) && !b"#()<>[]{}/%".contains(&b) {
            out.push(b);
        } else {
            out.extend_from_slice(format!("#{b:02x}").as_bytes());
        }
    }
}

/// A value by reference — as the object; none — `Null`.
fn resolve(doc: &Document, object: &Object) -> Object {
    match object {
        Object::Ref(id) => match doc.get(*id) {
            Ok(Some(parsed)) => match &parsed.body {
                Body::Object(object) => object.clone(),
                Body::Stream(stream) => Object::Dict(stream.dict.clone()),
            },
            _ => Object::Null,
        },
        other => other.clone(),
    }
}

fn space_kind(doc: &Document, dict: &Dict) -> String {
    let first = |object: &Object| match resolve(doc, object) {
        Object::Name(n) => String::from_utf8_lossy(n.as_bytes()).into_owned(),
        Object::Array(items) => match items.first().map(|o| resolve(doc, o)) {
            Some(Object::Name(n)) => String::from_utf8_lossy(n.as_bytes()).into_owned(),
            _ => "?".into(),
        },
        _ => "?".into(),
    };
    match dict.get(b"ColorSpace").map(|o| resolve(doc, o)) {
        None | Some(Object::Null) => "нет".into(),
        Some(Object::Array(items)) => {
            let head = items.first().map(&first).unwrap_or_default();
            match (head.as_str(), items.get(1)) {
                ("Indexed", Some(base)) => format!("Indexed {}", first(base)),
                (_, _) => head,
            }
        }
        Some(other) => first(&other),
    }
}

fn int(doc: &Document, dict: &Dict, key: &[u8]) -> Option<u64> {
    match dict.get(key).map(|o| resolve(doc, o)) {
        Some(Object::Int(i)) => u64::try_from(i).ok(),
        _ => None,
    }
}

/// A random matrix: rotation, scale 0.3…1.2 per axis, reflection, shear up to 0.3; the page — the
/// frame of the parallelogram with a 2 pt margin.
fn random_page(width: u64, height: u64, seed: u64) -> (String, String) {
    let mut rng = Lcg(seed | 1);
    let theta = rng.unit() * std::f64::consts::TAU;
    let sx = width as f64 * (0.3 + 0.9 * rng.unit()) * if rng.below(2) == 0 { 1.0 } else { -1.0 };
    let sy = height as f64 * (0.3 + 0.9 * rng.unit());
    let shear = 0.3 * (rng.unit() * 2.0 - 1.0);
    let (c, s) = (theta.cos(), theta.sin());
    // [sx 0 0 sy] · [1 0 shear 1] · rotation.
    let a = sx * c;
    let b = sx * s;
    let cc = sy * (shear * c - s);
    let d = sy * (shear * s + c);
    let (a, b, cc, d) = (round(a), round(b), round(cc), round(d));
    let xs = [0.0, a, cc, a + cc];
    let ys = [0.0, b, d, b + d];
    let min = |v: &[f64]| v.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = |v: &[f64]| v.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let (x0, y0) = (round(2.0 - min(&xs)), round(2.0 - min(&ys)));
    let w = (max(&xs) - min(&xs) + 4.0).ceil();
    let h = (max(&ys) - min(&ys) + 4.0).ceil();
    (
        format!("0 0 {w} {h}"),
        format!(
            "q {} {} {} {} {} {} cm /Im Do Q",
            fmt(a),
            fmt(b),
            fmt(cc),
            fmt(d),
            fmt(x0),
            fmt(y0)
        ),
    )
}

/// Four decimal places: the page numbers are read the same by gs and by us.
fn round(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}

/// The stream's pages; `None` — the stream is not carried (references are not read).
fn pages_of(doc: &Document, stream: &ifpdf_model::Stream, codec: &'static str) -> Option<Found> {
    let dict = &stream.dict;
    let (width, height) = (int(doc, dict, b"Width")?, int(doc, dict, b"Height")?);
    if width == 0 || height == 0 {
        return None;
    }
    let mut data = Vec::new();
    let mut work = Work::new(1 << 31);
    let decoded = doc
        .decode(stream, 1 << 31, &mut work, |b| data.extend_from_slice(b))
        .ok()?;
    let filter = decoded.image?;
    let mut copier = Copier {
        doc,
        first: 6,
        objects: Vec::new(),
        map: BTreeMap::new(),
    };
    let mut head = b"<< /Type /XObject /Subtype /Image /Filter ".to_vec();
    name(filter.name.as_bytes(), &mut head);
    if let Some(params) = &filter.params {
        head.extend_from_slice(b" /DecodeParms ");
        copier.dict(params, &[], &mut head)?;
    }
    for key in KEPT {
        if let Some(value) = dict.get(key) {
            head.push(b' ');
            name(key, &mut head);
            head.push(b' ');
            copier.object(value, &mut head)?;
        }
    }
    head.extend_from_slice(format!(" /Length {} >>\nstream\n", data.len()).as_bytes());
    head.extend_from_slice(&data);
    head.extend_from_slice(b"\nendstream");
    let interpolate = matches!(
        dict.get(b"Interpolate").map(|o| resolve(doc, o)),
        Some(Object::Bool(true))
    );
    let page = |media: String, content: String| {
        let mut pdf = Pdf::new(&media, &content);
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        pdf.objects = std::iter::once(head.clone())
            .chain(copier.objects.iter().cloned())
            .collect();
        pdf.bytes()
    };
    let straight = page(
        format!("0 0 {width} {height}"),
        format!("q {width} 0 0 {height} 0 0 cm /Im Do Q"),
    );
    let seed = u64::from_le_bytes(gsref::sha256(&straight)[..8].try_into().unwrap());
    let (media, content) = random_page(width, height, seed);
    let skewed = page(media, content);
    Some(Found {
        codec,
        space: space_kind(doc, dict),
        interpolate,
        pdfs: [straight, skewed],
        width,
        height,
    })
}

fn last_filter(doc: &Document, dict: &Dict) -> Option<Vec<u8>> {
    match dict.get(b"Filter").map(|o| resolve(doc, o))? {
        Object::Name(n) => Some(n.as_bytes().to_vec()),
        Object::Array(items) => match items.last().map(|o| resolve(doc, o))? {
            Object::Name(n) => Some(n.as_bytes().to_vec()),
            _ => None,
        },
        _ => None,
    }
}

/// All DCT and JPX streams of the corpus files (each stream object `/Subtype /Image`, except
/// `ImageMask`) without repeats by the 1:1 page and the number of the non-carriable ones.
fn collect() -> (Vec<Found>, usize) {
    let list = stand_list();
    let text = std::fs::read_to_string(&list).expect("stand list");
    let rows = gsref::inputs::parse_list(&text, list.parent().unwrap()).expect("list parsing");
    let files: BTreeSet<_> = rows.into_iter().map(|row| row.path).collect();
    let (mut all, mut skipped) = (Vec::new(), 0usize);
    let mut keys = BTreeSet::new();
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let bytes = Bytes::from(bytes);
        let Ok(file) = ifpdf_cos::File::open(bytes.clone(), &Limits::default()) else {
            continue;
        };
        let Ok(doc) = Document::open(bytes, &Limits::default()) else {
            continue;
        };
        for (&num, entry) in &file.index().entries {
            let r#gen = match entry {
                ifpdf_cos::Entry::Direct { r#gen, .. } => *r#gen,
                ifpdf_cos::Entry::Packed { .. } => 0,
                _ => continue,
            };
            let Ok(Some(parsed)) = doc.get(ObjId { num, r#gen }) else {
                continue;
            };
            let Body::Stream(stream) = &parsed.body else {
                continue;
            };
            let dict = &stream.dict;
            let is = |key: &[u8], want: &Object| {
                dict.get(key).map(|o| resolve(&doc, o)).as_ref() == Some(want)
            };
            if !is(
                b"Subtype",
                &Object::Name(ifpdf_model::Name::new(b"Image".to_vec())),
            ) || is(b"ImageMask", &Object::Bool(true))
            {
                continue;
            }
            let codec = match last_filter(&doc, dict).as_deref() {
                Some(b"DCTDecode" | b"DCT") => "DCT",
                Some(b"JPXDecode") => "JPX",
                _ => continue,
            };
            match pages_of(&doc, stream, codec) {
                Some(found) if keys.insert(found.key()) => all.push(found),
                Some(_) => {}
                None => skipped += 1,
            }
        }
    }
    (all, skipped)
}

#[test]
#[ignore]
fn corpus_streams_count() {
    let (all, skipped) = collect();
    let mut by: BTreeMap<(String, String), (usize, u64, u64)> = BTreeMap::new();
    for f in &all {
        let e = by.entry((f.codec.into(), f.space.clone())).or_default();
        e.0 += 1;
        e.1 = e.1.max(f.width * f.height);
        e.2 += f.width * f.height;
    }
    eprintln!(
        "streams {} (without repeats), not carried over {skipped}",
        all.len()
    );
    for ((codec, space), (n, max, sum)) in by {
        eprintln!("{codec}\t{space}\t{n}\tmaximum {max} samples\ttotal {sum}");
    }
    let interpolate = all.iter().filter(|f| f.interpolate).count();
    eprintln!("with /Interpolate: {interpolate}");
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Device {
    Tiffsep,
    Psd16,
}

impl Device {
    fn name(self) -> &'static str {
        match self {
            Device::Tiffsep => "tiffsep",
            Device::Psd16 => "psdcmyk16",
        }
    }
}

struct Job<'a> {
    found: &'a Found,
    page: usize,
    device: Device,
}

impl Job<'_> {
    fn recipe(&self) -> gsref::Recipe {
        let device = match self.device {
            Device::Tiffsep => gsref::Device::Tiffsep,
            Device::Psd16 => gsref::Device::Psdcmyk16,
        };
        let mut r = gsref::Recipe::new(device, 72);
        r.profiles = Some(Set::Gsref.recipe());
        r
    }

    fn label(&self) -> String {
        format!(
            "{} {} {} {}",
            self.found.key(),
            self.found.codec,
            ["1:1", "матрица"][self.page],
            self.device.name()
        )
    }
}

fn ours(job: &Job<'_>) -> Result<(gsref::Rendered, Rendered), Error> {
    let doc = Document::open(
        Bytes::from(job.found.pdfs[job.page].clone()),
        &Limits::default(),
    )
    .map_err(Error::Pdf)?;
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    let mut options = common::gs_options(72);
    options.bits = match job.device {
        Device::Tiffsep => Bits::Eight,
        Device::Psd16 => Bits::Sixteen,
    };
    options.smooth_mask = job.found.interpolate;
    render(&doc, &page, &options).map(|r| {
        let side = match job.device {
            Device::Tiffsep => to_gsref(&r.plates),
            Device::Psd16 => to_gsref_psd(&r.plates),
        };
        (side, r)
    })
}

/// The `psdcmyk16` channels of gs — by the spot colourants of the resources; the reference — in the
/// order of the own plates.
fn in_order_of(reference: &gsref::Rendered, own: &gsref::Rendered) -> gsref::Rendered {
    let names: Vec<&[u8]> = own
        .plates
        .iter()
        .map(|p| p.name.as_slice())
        .filter(|n| !n.is_empty())
        .collect();
    let rank = |plane: &gsref::Plane| {
        if plane.name.is_empty() {
            return usize::MAX;
        }
        names
            .iter()
            .position(|n| *n == plane.name.as_slice())
            .unwrap_or(usize::MAX - 1)
    };
    let mut ordered = reference.clone();
    ordered.plates.sort_by_key(rank);
    ordered
}

fn smooth_of(rendered: &Rendered) -> Option<gsref::Smooth> {
    let mask = rendered.smooth.as_ref()?;
    let mut out = gsref::Smooth::new(mask.width, mask.height);
    for (i, source) in mask.sources.iter().enumerate() {
        if source.is_some() {
            let (x, y) = (i as u32 % mask.width, i as u32 / mask.width);
            out.set(x, y, Some(gsref::Source::Interpolate));
        }
    }
    Some(out)
}

/// The largest by works: the `Spent` field → value and work.
///
type Maxima = Mutex<BTreeMap<&'static str, (u64, String)>>;

fn note(maxima: &Maxima, job: &Job<'_>, spent: &ifpdf_render::Spent) {
    let mut m = maxima.lock().unwrap();
    for (name, value) in [
        ("image_bytes", spent.image_bytes),
        ("image_work", spent.image_work),
        ("memory", spent.memory),
        ("work", spent.work),
        ("pixels", spent.pixels),
    ] {
        let e = m.entry(name).or_insert((0, String::new()));
        if value > e.0 {
            *e = (value, job.label());
        }
    }
}

/// The outcome of a work: the count class and the detail for a discrepancy.
fn outcome(
    job: &Job<'_>,
    reference: &gsref::Rendered,
    maxima: &Maxima,
) -> (String, Option<String>) {
    let (side, rendered) = match ours(job) {
        Ok(v) => v,
        Err(Error::NotReady(missing)) => {
            let labels: Vec<String> = missing
                .iter()
                .map(|m| {
                    let kinds: Vec<&str> = m
                        .kinds
                        .iter()
                        .map(|k| k.split(':').next().unwrap_or(k).trim())
                        .collect();
                    format!("{} [{}]", m.task, kinds.join("; "))
                })
                .collect();
            return (format!("не умеем: {}", labels.join(", ")), None);
        }
        Err(e) => return ("отказ стороны".into(), Some(format!("{e}"))),
    };
    note(maxima, job, &rendered.spent);
    let reference = match job.device {
        Device::Psd16 => in_order_of(reference, &side),
        Device::Tiffsep => reference.clone(),
    };
    if plates_hash(&side) == plates_hash(&reference) {
        return ("совпал".into(), None);
    }
    let mask = smooth_of(&rendered);
    let results = gsref::compare_smooth(
        &side,
        &reference,
        mask.as_ref(),
        &gsref::Thresholds::default(),
    );
    match results.verdict() {
        gsref::Verdict::Match => ("совпал".into(), None),
        gsref::Verdict::Tolerance => ("совпал с допуском".into(), None),
        verdict => {
            let mut detail = format!(
                "{verdict:?}: {}x{} / {}x{}; planes {} / {};",
                side.width,
                side.height,
                reference.width,
                reference.height,
                side.plates.len(),
                reference.plates.len()
            );
            for u in results.units.iter().filter(|u| u.diff > 0) {
                let _ = write!(
                    detail,
                    " пластина {}: diff {} real {} real_maxd {} shift {} rounding {};",
                    u.name.len(),
                    u.diff,
                    u.real,
                    u.real_maxd,
                    u.shift,
                    u.rounding
                );
            }
            ("расхождение".into(), Some(detail))
        }
    }
}

#[test]
#[ignore]
fn corpus_streams_against_gs() {
    if !gs_ready("corpus_streams_against_gs") {
        return;
    }
    let (all, skipped) = collect();
    let mut jobs = Vec::new();
    for found in &all {
        for page in 0..2 {
            for device in [Device::Tiffsep, Device::Psd16] {
                jobs.push(Job {
                    found,
                    page,
                    device,
                });
            }
        }
    }
    let root = std::env::var_os("PDFE_GSREF_CACHE")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join("gsref-streams"));
    std::fs::create_dir_all(&root).expect("cache folder");
    let cache = gsref::Cache::open(&root, Path::new(GS), gsref::Options::default()).expect("cache");
    let inputs = Temp::new("streams-inputs");
    let input_of = |job: &Job<'_>| input(&inputs.0, &job.found.key(), &job.found.pdfs[job.page]);
    // References — one gs at a time, into the cache; the comparison — then, in 2 threads.
    let mut no_reference = BTreeSet::new();
    for (k, job) in jobs.iter().enumerate() {
        if let Err(e) = gsref::reference(&cache, &input_of(job), 1, &job.recipe()) {
            eprintln!("{}: no reference: {e:?}", job.label());
            no_reference.insert(k);
        }
    }
    let next = AtomicUsize::new(0);
    let tally: Mutex<BTreeMap<(String, String, String), usize>> = Mutex::new(BTreeMap::new());
    let details: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let maxima: Maxima = Mutex::new(BTreeMap::new());
    // Two threads: the 1:1 page of the largest stream is 38 million pixels, `psdcmyk16` has its own
    // raster, the reference and their copies — about 2 GB per thread (the test's RSS: 7.9 GB in 4
    // threads, 6.7 GB in 2).
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(k) else { break };
                    let (class, detail) = if no_reference.contains(&k) {
                        ("нет эталона".to_string(), None)
                    } else {
                        match gsref::reference(&cache, &input_of(job), 1, &job.recipe()) {
                            Ok((reference, _)) => outcome(job, &reference, &maxima),
                            Err(e) => ("нет эталона".to_string(), Some(format!("{e:?}"))),
                        }
                    };
                    let row = (
                        job.found.codec.to_string(),
                        job.device.name().to_string(),
                        class,
                    );
                    *tally.lock().unwrap().entry(row).or_default() += 1;
                    if let Some(detail) = detail {
                        details.lock().unwrap().push(format!(
                            "{} [{}]: {detail}",
                            job.label(),
                            job.found.space
                        ));
                    }
                }
            });
        }
    });
    let tally = tally.into_inner().unwrap();
    let mut details = details.into_inner().unwrap();
    details.sort();
    eprintln!(
        "streams {} (without repeats), not carried over {skipped}, works {}",
        all.len(),
        jobs.len()
    );
    for ((codec, device, class), n) in &tally {
        eprintln!("{codec}\t{device}\t{class}\t{n}");
    }
    for d in &details {
        eprintln!("{d}");
    }
    let limits = ifpdf_render::Limits::default();
    for (name, (value, label)) in maxima.into_inner().unwrap() {
        let limit = match name {
            "image_bytes" => limits.image_bytes,
            "image_work" => limits.image_work,
            "memory" => limits.memory,
            "work" => limits.work,
            _ => limits.pixels,
        };
        eprintln!(
            "maximum {name}: {value} ({label}); limit {limit}, margin {:.0}×",
            limit as f64 / value.max(1) as f64
        );
    }
    // Only 'matched': a stream's fall back to 'we cannot' or 'matched within tolerance' is an
    // error.
    let matched: usize = tally
        .iter()
        .filter(|((_, _, class), _)| class == "совпал")
        .map(|(_, n)| n)
        .sum();
    assert_eq!(
        matched,
        jobs.len(),
        "corpus streams: 'matched' {matched} of {}",
        jobs.len()
    );
    assert_eq!(
        matched, 1_324,
        "corpus streams: 'matched' {matched}, expected 1 324 — the corpus changed, recount"
    );
}

/// A kind without numbers: the numbers are `N` (kinds of one sort merge into one count line).
fn kind_of(text: &str) -> String {
    let mut out = String::new();
    let mut digits = false;
    for c in text.chars() {
        if c.is_ascii_digit() {
            if !digits {
                out.push('N');
            }
            digits = true;
        } else {
            digits = false;
            out.push(c);
        }
    }
    out
}

/// A census of the corpus images: the pages of the stand list with the `image` flag — ready and
/// not ready by tasks (R10 only because of `/SMask` — separately) and the 'draft' at 72 ppi: the
/// kinds R7+ and G of images with the page count (G — complaints with the prefix 'image: '). The
/// output — only the count and the kinds without numbers.
///
#[test]
#[ignore]
fn corpus_image_pages_draft() {
    use ifpdf_content::Interpreter;
    let list = stand_list();
    let text = std::fs::read_to_string(&list).expect("stand list");
    let rows = gsref::inputs::parse_list(&text, list.parent().unwrap()).expect("list parsing");
    let files: BTreeSet<_> = rows.into_iter().map(|row| row.path).collect();
    let (mut pages, mut ready, mut smask_only, mut draft_err) = (0usize, 0usize, 0usize, 0usize);
    let mut by_task: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut r7: BTreeMap<String, usize> = BTreeMap::new();
    let mut repairs: BTreeMap<String, usize> = BTreeMap::new();
    let mut errors: BTreeMap<String, usize> = BTreeMap::new();
    let smask = |name: &str| matches!(name, "image_soft_mask" | "image_smask_in_mask");
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = Document::open(Bytes::from(bytes), &Limits::default()) else {
            continue;
        };
        let Ok(read) = Interpreter::new(&doc, ifpdf_content::Options::default()) else {
            continue;
        };
        let interpreter = read.value;
        for number in 1..=doc.page_count() {
            let Some(Ok(page)) = doc.page(number) else {
                continue;
            };
            let Ok(outcome) = interpreter.inks(&page) else {
                continue;
            };
            if !outcome.features.iter().any(|f| f.name() == "image") {
                continue;
            }
            pages += 1;
            let missing = ifpdf_render::missing(&outcome.features);
            if missing.is_empty() {
                ready += 1;
            }
            for m in &missing {
                *by_task.entry(m.task).or_default() += 1;
            }
            if let [m] = &missing[..]
                && m.task.starts_with("R10")
                && m.features.iter().all(|f| smask(f.name()))
            {
                smask_only += 1;
            }
            let mut options = common::gs_options(72);
            options.draft = true;
            match render(&doc, &page, &options) {
                Ok(r) => {
                    let mut seen = BTreeSet::new();
                    for m in r.skipped.iter().filter(|m| m.task.starts_with("R7+")) {
                        for k in &m.kinds {
                            let k = k.strip_prefix("R7+ (S1-17): ").unwrap_or(k);
                            seen.insert(("R7+", kind_of(k)));
                        }
                    }
                    for w in &r.repairs {
                        if let Some(k) = w.text.strip_prefix("image: ") {
                            seen.insert(("Г", kind_of(k)));
                        }
                    }
                    for (class, k) in seen {
                        let map = if class == "R7+" {
                            &mut r7
                        } else {
                            &mut repairs
                        };
                        *map.entry(k).or_default() += 1;
                    }
                }
                Err(e) => {
                    draft_err += 1;
                    let what = match &e {
                        Error::Limit { what, .. } => format!("Limit {what}"),
                        Error::Pdf(p) => format!("Pdf {}", p.kind.code()),
                        _ => "иное".into(),
                    };
                    *errors.entry(what).or_default() += 1;
                }
            }
        }
    }
    eprintln!(
        "pages with images {pages}, ready {ready}; R10 only because of /SMask {smask_only}; 'draft' with an error {draft_err}"
    );
    for (task, n) in &by_task {
        eprintln!("not ready\t{task}\t{n}");
    }
    for (k, n) in &r7 {
        eprintln!("R7+\t{n}\t{k}");
    }
    for (k, n) in &repairs {
        eprintln!("G\t{n}\t{k}");
    }
    for (k, n) in &errors {
        eprintln!("'draft': {k}\t{n}");
    }
    assert!(pages > 0, "no pages with images");
}
