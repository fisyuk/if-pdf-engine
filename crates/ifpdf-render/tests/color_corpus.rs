//! A3 'corpus spaces': each distinct Separation, DeviceN and Indexed from the resources of the
//! `stand_list.txt` pages (and the forms in them) — a synthetic page with a space ramp against gs
//! at 72 ppi on `tiffsep` and `psdcmyk16`, the recipe `gsref.txt`. Separation — 256 tints and
//! edges; DeviceN — each component 0…1 and 64 seeded sets; Indexed — all entries. The synthetic
//! pages and `report.tsv` are written into `PDFE_SPACES_OUT`, else
//! `<copy>/target/tmp/color_corpus/spaces` (`CARGO_TARGET_TMPDIR`); the output path goes to stderr,
//! run with `-- --no-capture` to see it. `cargo clean` and removing the worktree erase `target/`:
//! for long runs set `PDFE_SPACES_OUT` outside it. The former layout — `PDFE_SPACES_OUT=<main
//! checkout>/corpus-private/s115/spaces`. Without `corpus-private` — skipped with a line in stderr;
//! there are no hashes in git, the output holds only a count. `#[ignore]`, release, gs — one
//! process at a time:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test color_corpus -- --ignored --nocapture
//! ```

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use common::*;
use ifpdf_model::{Body, Category, Document, Limits, ObjId, Object, Resources};
use ifpdf_render::{Bits, Error, render};

/// The space family.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Family {
    Separation,
    DeviceN,
    Indexed,
}

impl Family {
    fn of(object: &Object) -> Option<Family> {
        let Object::Array(items) = object else {
            return None;
        };
        match items.first().and_then(Object::as_name)? {
            b"Separation" => Some(Family::Separation),
            b"DeviceN" => Some(Family::DeviceN),
            b"Indexed" | b"I" => Some(Family::Indexed),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Family::Separation => "Separation",
            Family::DeviceN => "DeviceN",
            Family::Indexed => "Indexed",
        }
    }
}

/// A copy of a space into a new file: the space text and objects from number 5.
struct Copy<'d> {
    doc: &'d Document,
    numbers: BTreeMap<ObjId, u32>,
    objects: Vec<Vec<u8>>,
    bytes: usize,
}

/// A copy larger than this is skipped (a profile or a table of megabytes).
const MAX_COPY: usize = 16 << 20;

impl Copy<'_> {
    fn name(out: &mut Vec<u8>, name: &[u8]) {
        out.push(b'/');
        for &b in name {
            if b.is_ascii_alphanumeric() || b"-_.+*".contains(&b) {
                out.push(b);
            } else {
                out.extend_from_slice(format!("#{b:02X}").as_bytes());
            }
        }
    }

    fn object(&mut self, object: &Object, out: &mut Vec<u8>) -> Option<()> {
        match object {
            Object::Null => out.extend_from_slice(b"null"),
            Object::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
            Object::Int(i) => out.extend_from_slice(i.to_string().as_bytes()),
            Object::Real(r) => out.extend_from_slice(r.lexeme()),
            Object::Str(s) => {
                out.push(b'<');
                for b in s {
                    out.extend_from_slice(format!("{b:02X}").as_bytes());
                }
                out.push(b'>');
            }
            Object::Name(n) => Self::name(out, n.as_bytes()),
            Object::Array(items) => {
                out.push(b'[');
                for (k, item) in items.iter().enumerate() {
                    if k > 0 {
                        out.push(b' ');
                    }
                    self.object(item, out)?;
                }
                out.push(b']');
            }
            Object::Dict(dict) => {
                out.extend_from_slice(b"<<");
                for (key, value) in dict.iter() {
                    Self::name(out, key.as_bytes());
                    out.push(b' ');
                    self.object(value, out)?;
                }
                out.extend_from_slice(b">>");
            }
            Object::Ref(id) => {
                let number = self.reference(*id)?;
                out.extend_from_slice(format!("{number} 0 R").as_bytes());
            }
        }
        (out.len() < MAX_COPY).then_some(())
    }

    fn reference(&mut self, id: ObjId) -> Option<u32> {
        if let Some(&number) = self.numbers.get(&id) {
            return Some(number);
        }
        let number = 5 + self.objects.len() as u32;
        self.numbers.insert(id, number);
        self.objects.push(Vec::new());
        let mut out = Vec::new();
        match self.doc.get(id).ok().flatten().as_deref().map(|p| &p.body) {
            None => out.extend_from_slice(b"null"),
            Some(Body::Object(object)) => self.object(object, &mut out)?,
            Some(Body::Stream(stream)) => {
                out.extend_from_slice(b"<<");
                for (key, value) in stream.dict.iter() {
                    if key.as_bytes() == b"Length" {
                        continue;
                    }
                    Self::name(&mut out, key.as_bytes());
                    out.push(b' ');
                    self.object(value, &mut out)?;
                }
                out.extend_from_slice(
                    format!("/Length {}>>\nstream\n", stream.data.len()).as_bytes(),
                );
                out.extend_from_slice(&stream.data);
                out.extend_from_slice(b"\nendstream");
            }
        }
        self.bytes += out.len();
        if self.bytes > MAX_COPY {
            return None;
        }
        self.objects[(number - 5) as usize] = out;
        Some(number)
    }
}

/// A different space: family, text, objects, component count, hival.
struct Space {
    family: Family,
    text: Vec<u8>,
    objects: Vec<Vec<u8>>,
    components: usize,
    hival: usize,
}

/// Spaces of the families from the `resources` (and the forms in them, to depth 8).
fn collect(
    doc: &Document,
    resources: &Resources<'_>,
    depth: u32,
    spaces: &mut BTreeMap<Vec<u8>, Space>,
    skipped: &mut usize,
) {
    if let Ok(read) = resources.entries(Category::ColorSpace) {
        for (_, value) in read.value {
            let Some(object) = value.object() else {
                continue;
            };
            let Some(family) = Family::of(object) else {
                continue;
            };
            let mut copy = Copy {
                doc,
                numbers: BTreeMap::new(),
                objects: Vec::new(),
                bytes: 0,
            };
            let mut text = Vec::new();
            if copy.object(object, &mut text).is_none() {
                *skipped += 1;
                continue;
            }
            let Object::Array(items) = object else {
                continue;
            };
            let components = match family {
                Family::DeviceN => match items.get(1) {
                    Some(Object::Array(names)) => names.len(),
                    Some(Object::Ref(id)) => match doc.get(*id).ok().flatten().as_deref() {
                        Some(ifpdf_model::Parsed {
                            body: Body::Object(Object::Array(names)),
                            ..
                        }) => names.len(),
                        _ => 1,
                    },
                    _ => 1,
                },
                _ => 1,
            };
            let hival = match items.get(2) {
                Some(Object::Int(h)) if family == Family::Indexed => (*h).clamp(0, 255) as usize,
                _ => 0,
            };
            let mut key = text.clone();
            for object in &copy.objects {
                key.extend_from_slice(object);
            }
            spaces.entry(key).or_insert(Space {
                family,
                text,
                objects: copy.objects,
                components: components.clamp(1, 64),
                hival,
            });
        }
    }
    if depth >= 8 {
        return;
    }
    if let Ok(read) = resources.entries(Category::XObject) {
        for (_, value) in read.value {
            let is_form = value
                .stream()
                .and_then(|s| s.dict.get(b"Subtype"))
                .and_then(Object::as_name)
                == Some(b"Form");
            if !is_form {
                continue;
            }
            if let Ok(read) = Resources::of(doc, &value)
                && let Some(inner) = read.value
            {
                collect(doc, &inner, depth + 1, spaces, skipped);
            }
        }
    }
}

/// A synthetic page with a space ramp: 1 × 1 pt cells, 32 per row.
fn ramp(space: &Space, rng: &mut Lcg) -> Vec<u8> {
    let mut cells: Vec<String> = Vec::new();
    match space.family {
        Family::Separation => {
            cells.extend((0..256).map(|k| format!("{} scn", fmt(f64::from(k) / 255.0))));
            cells.push("-0.25 scn".into());
            cells.push("1.25 scn".into());
        }
        Family::DeviceN => {
            let n = space.components;
            for i in 0..n {
                for j in 0..=16 {
                    let tones: Vec<String> = (0..n)
                        .map(|c| {
                            if c == i {
                                fmt(f64::from(j) / 16.0)
                            } else {
                                "0".into()
                            }
                        })
                        .collect();
                    cells.push(format!("{} scn", tones.join(" ")));
                }
            }
            for _ in 0..64 {
                let tones: Vec<String> = (0..n).map(|_| rng.grid(0.0, 1.0)).collect();
                cells.push(format!("{} scn", tones.join(" ")));
            }
        }
        Family::Indexed => {
            cells.extend((0..=space.hival).map(|k| format!("{k} sc")));
        }
    }
    let rows = cells.len().div_ceil(32);
    let mut content = String::from("/X cs ");
    for (k, cell) in cells.iter().enumerate() {
        content.push_str(&format!("{cell} {} {} 1 1 re f ", k % 32, k / 32));
    }
    let mut pdf = Pdf::new(&format!("0 0 32 {rows}"), &content);
    pdf.resources = format!(
        "/ColorSpace << /X {} >>",
        String::from_utf8_lossy(&space.text)
    );
    pdf.objects = space.objects.clone();
    pdf.bytes()
}

/// The comparison outcome of one device.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Verdict {
    Match,
    /// gs with a complaint (the `gsref` flag).
    Complaint,
    /// The own refusal `NotReady` only with `R5+`.
    Later,
    /// The own refusal `NotReady` with another label.
    NotReady,
    /// A parse or render error.
    Error,
    Mismatch,
}

#[test]
#[ignore]
fn corpus_spaces() {
    if !gs_ready("corpus_spaces") {
        return;
    }
    let Ok(root) = gsref::cli::main_checkout() else {
        eprintln!("corpus_spaces: skipped — no main copy");
        return;
    };
    let list = root.join("corpus-private/s112/stand_list.txt");
    let Ok(text) = fs::read_to_string(&list) else {
        eprintln!("corpus_spaces: skipped — no corpus-private/s112/stand_list.txt");
        return;
    };
    let rows = gsref::inputs::parse_list(&text, list.parent().unwrap()).expect("list");
    let mut spaces = BTreeMap::new();
    let mut skipped = 0;
    for row in &rows {
        let Ok(bytes) = fs::read(&row.path) else {
            continue;
        };
        let Ok(doc) = Document::open(ifpdf_model::Bytes::from(bytes), &Limits::default()) else {
            continue;
        };
        for number in 1..=doc.page_count() {
            if !row.pages.is_empty() && !row.pages.contains(&(number as u32)) {
                continue;
            }
            let Some(Ok(page)) = doc.page(number) else {
                continue;
            };
            collect(&doc, page.resources(), 0, &mut spaces, &mut skipped);
        }
    }
    let out = std::env::var_os("PDFE_SPACES_OUT").map_or_else(
        || std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("color_corpus/spaces"),
        std::path::PathBuf::from,
    );
    eprintln!("corpus_spaces: output {}", out.display());
    fs::create_dir_all(&out).unwrap();
    let cache = cache();
    let recipe_profiles = Set::Gsref.recipe();
    let mut rng = Lcg(0x5115_a3c0);
    let mut tally: BTreeMap<(Family, &'static str, Verdict), usize> = BTreeMap::new();
    let mut report = String::from("# sha256 синтетики\tсемейство\tустройство\tитог\n");
    for space in spaces.values() {
        let pdf = ramp(space, &mut rng);
        let sha = gsref::hex(&gsref::sha256(&pdf));
        let input = input(&out, &sha, &pdf);
        for device in [gsref::Device::Tiffsep, gsref::Device::Psdcmyk16] {
            let mut options = common::gs_options(72);
            options.bits = if device == gsref::Device::Tiffsep {
                Bits::Eight
            } else {
                Bits::Sixteen
            };
            let ours = (|| {
                let doc = Document::open(ifpdf_model::Bytes::from(pdf.clone()), &Limits::default())
                    .map_err(Error::Pdf)?;
                let page = doc.page(1).expect("page").map_err(Error::Pdf)?;
                render(&doc, &page, &options).map(|r| match device {
                    gsref::Device::Tiffsep => to_gsref(&r.plates),
                    _ => to_gsref_psd(&r.plates),
                })
            })();
            let mut recipe = gsref::Recipe::new(device, 72);
            recipe.profiles = Some(recipe_profiles.clone());
            let reference = gsref::reference(&cache, &input, 1, &recipe);
            let (verdict, detail) = match (&ours, &reference) {
                (_, Ok((_, true))) => (Verdict::Complaint, String::new()),
                (Err(Error::NotReady(missing)), _) if missing.iter().all(|m| m.task == "R5+") => {
                    (Verdict::Later, String::new())
                }
                (Err(Error::NotReady(missing)), _) => (Verdict::NotReady, format!("{missing:?}")),
                (Err(e), _) => (Verdict::Error, e.to_string()),
                (Ok(_), Err(e)) => (Verdict::Error, format!("нет эталона: {e:?}")),
                (Ok(side), Ok((reference, false))) => {
                    let mut ordered = reference.clone();
                    let names: Vec<&[u8]> = side
                        .plates
                        .iter()
                        .map(|p| p.name.as_slice())
                        .filter(|n| !n.is_empty())
                        .collect();
                    ordered.plates.sort_by_key(|plane| {
                        if plane.name.is_empty() {
                            usize::MAX
                        } else {
                            names
                                .iter()
                                .position(|n| *n == plane.name.as_slice())
                                .unwrap_or(usize::MAX - 1)
                        }
                    });
                    if plates_hash(side) == plates_hash(&ordered) {
                        (Verdict::Match, String::new())
                    } else {
                        let results = gsref::compare(side, &ordered, &gsref::Thresholds::default());
                        (Verdict::Mismatch, format!("{:?}", results.verdict()))
                    }
                }
            };
            let device_name = if device == gsref::Device::Tiffsep {
                "tiffsep"
            } else {
                "psdcmyk16"
            };
            *tally
                .entry((space.family, device_name, verdict))
                .or_default() += 1;
            report.push_str(&format!(
                "{sha}\t{}\t{device_name}\t{verdict:?}\t{detail}\n",
                space.family.name()
            ));
        }
    }
    fs::write(out.join("report.tsv"), &report).unwrap();
    let mut by_family: BTreeMap<Family, usize> = BTreeMap::new();
    for space in spaces.values() {
        *by_family.entry(space.family).or_default() += 1;
    }
    eprintln!("corpus spaces: different {by_family:?}, skipped (over 16 MiB) {skipped}");
    for ((family, device, verdict), count) in &tally {
        eprintln!("  {} {device} {verdict:?}: {count}", family.name());
    }
    let bad: usize = tally
        .iter()
        .filter(|((_, _, v), _)| {
            matches!(v, Verdict::Mismatch | Verdict::Error | Verdict::NotReady)
        })
        .map(|(_, n)| n)
        .sum();
    assert_eq!(
        bad, 0,
        "not 'matched' outside the gs complaints and R5+: {bad} (report.tsv in spaces/)"
    );
}

/// R14 limits without a render: the greatest over the spaces from the `ColorSpace` resources of
/// the `stand_list.txt` pages, images and shadings (and the forms in them, to depth 8) — the
/// unpacked ICCBased profile (`profile_bytes`), type 0 samples, a type 4 program, an Indexed table
/// (`function_bytes`), the nesting of type 3 and of type 4 procedures (`function_depth`), DeviceN
/// names. The table is in stderr (the place is a list row label or a path); the margin
/// `function_bytes` — at least 1000×, `profile_bytes` — at least 16× (one CMYK profile sets it).
/// Without gs.
///
///
/// ```sh
/// cargo test --release -p ifpdf-render --test color_corpus -- --ignored corpus_color_sizes --nocapture
/// ```
#[test]
#[ignore]
fn corpus_color_sizes() {
    let Ok(root) = gsref::cli::main_checkout() else {
        eprintln!("corpus_color_sizes: skipped — no main copy");
        return;
    };
    let list = root.join("corpus-private/s112/stand_list.txt");
    let Ok(text) = fs::read_to_string(&list) else {
        eprintln!("corpus_color_sizes: skipped — no corpus-private/s112/stand_list.txt");
        return;
    };
    let rows = gsref::inputs::parse_list(&text, list.parent().unwrap()).expect("list");
    let mut max = BTreeMap::new();
    for row in &rows {
        let Ok(bytes) = fs::read(&row.path) else {
            continue;
        };
        let Ok(doc) = Document::open(ifpdf_model::Bytes::from(bytes), &Limits::default()) else {
            continue;
        };
        let mut walk = Walk {
            doc: &doc,
            at: row
                .label
                .clone()
                .unwrap_or_else(|| row.path.display().to_string()),
            max: &mut max,
            seen: BTreeSet::new(),
        };
        for number in 1..=doc.page_count() {
            if !row.pages.is_empty() && !row.pages.contains(&(number as u32)) {
                continue;
            }
            let Some(Ok(page)) = doc.page(number) else {
                continue;
            };
            walk.resources(page.resources(), 0);
        }
    }
    let limits = ifpdf_render::ColorLimits::default();
    eprintln!("corpus_color_sizes: count\tmaximum\tmargin\twhere");
    let mut short = Vec::new();
    for (what, (value, at)) in &max {
        // The limit and the smallest margin.
        let limit = if what.starts_with("profile_bytes") {
            Some((limits.profile_bytes, 16))
        } else if what.starts_with("function_bytes") {
            Some((limits.function_bytes, 1000))
        } else {
            None
        };
        let margin = limit.map(|(l, least)| (l / (*value).max(1), least));
        let shown = margin.map_or("-".to_string(), |(m, _)| format!("{m}×"));
        eprintln!("corpus_color_sizes: {what}\t{value}\t{shown}\t{at}");
        if let Some((m, least)) = margin
            && m < least
        {
            short.push(format!("{what} {m}× < {least}×"));
        }
    }
    assert!(
        short.is_empty(),
        "the margin is below the threshold: {}",
        short.join(", ")
    );
}

/// A walk over the spaces and functions of one file for [`corpus_color_sizes`].
struct Walk<'d> {
    doc: &'d Document,
    at: String,
    max: &'d mut BTreeMap<&'static str, (usize, String)>,
    /// Indirect objects already measured (spaces, functions, streams).
    seen: BTreeSet<ObjId>,
}

impl Walk<'_> {
    fn put(&mut self, what: &'static str, value: usize) {
        let slot = self.max.entry(what).or_default();
        if value > slot.0 {
            *slot = (value, self.at.clone());
        }
    }

    /// A value by reference (or itself) and the stream, if it is a stream.
    fn resolve(&self, object: &Object) -> (Option<Object>, Option<ifpdf_model::Stream>) {
        match object {
            Object::Ref(id) => match self.doc.get(*id).ok().flatten().as_deref() {
                Some(ifpdf_model::Parsed {
                    body: Body::Object(o),
                    ..
                }) => (Some(o.clone()), None),
                Some(ifpdf_model::Parsed {
                    body: Body::Stream(s),
                    ..
                }) => (None, Some(s.clone())),
                None => (None, None),
            },
            other => (Some(other.clone()), None),
        }
    }

    /// The first time for an indirect object (always for a direct one).
    fn first(&mut self, object: &Object) -> bool {
        match object {
            Object::Ref(id) => self.seen.insert(*id),
            _ => true,
        }
    }

    fn decoded(&self, stream: &ifpdf_model::Stream) -> usize {
        let mut n = 0usize;
        let mut work = ifpdf_model::filter::Work::new(1 << 34);
        let _ = self
            .doc
            .decode(stream, 1 << 30, &mut work, |b| n += b.len());
        n
    }

    fn resources(&mut self, resources: &Resources<'_>, depth: u32) {
        if let Ok(read) = resources.entries(Category::ColorSpace) {
            for (_, value) in read.value {
                if let Some(object) = value.object() {
                    self.space(object, 0);
                }
            }
        }
        if let Ok(read) = resources.entries(Category::Shading) {
            for (_, value) in read.value {
                let dict = value.stream().map(|s| &s.dict).or(value.dict());
                if let Some(dict) = dict {
                    if let Some(space) = dict.get(b"ColorSpace") {
                        self.space(space, 0);
                    }
                    if let Some(function) = dict.get(b"Function") {
                        self.functions(function);
                    }
                }
            }
        }
        if depth >= 8 {
            return;
        }
        if let Ok(read) = resources.entries(Category::XObject) {
            for (_, value) in read.value {
                let Some(stream) = value.stream() else {
                    continue;
                };
                match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                    Some(b"Image") => {
                        if let Some(space) = stream.dict.get(b"ColorSpace") {
                            self.space(space, 0);
                        }
                    }
                    Some(b"Form") => {
                        if let Ok(read) = Resources::of(self.doc, &value)
                            && let Some(inner) = read.value
                        {
                            self.resources(&inner, depth + 1);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// A space: profile, table, functions, nested spaces.
    fn space(&mut self, object: &Object, level: u32) {
        if level > 8 || !self.first(object) {
            return;
        }
        let (Some(Object::Array(items)), _) = self.resolve(object) else {
            return;
        };
        let family = items.first().and_then(Object::as_name);
        match family {
            Some(b"ICCBased") => {
                if let Some(item) = items.get(1)
                    && self.first(item)
                    && let (_, Some(stream)) = self.resolve(item)
                {
                    let n = self.decoded(&stream);
                    self.put("profile_bytes: профиль ICCBased", n);
                }
            }
            Some(b"Indexed" | b"I") => {
                if let Some(base) = items.get(1) {
                    self.space(base, level + 1);
                }
                match items.get(3).map(|item| self.resolve(item)) {
                    Some((Some(Object::Str(s)), _)) => {
                        self.put("function_bytes: таблица Indexed", s.len())
                    }
                    Some((_, Some(stream))) => {
                        let n = self.decoded(&stream);
                        self.put("function_bytes: таблица Indexed", n);
                    }
                    _ => {}
                }
            }
            Some(b"Separation") => {
                if let Some(alternate) = items.get(2) {
                    self.space(alternate, level + 1);
                }
                if let Some(tint) = items.get(3) {
                    self.functions(tint);
                }
            }
            Some(b"DeviceN") => {
                if let Some(names) = items.get(1)
                    && let (Some(Object::Array(names)), _) = self.resolve(names)
                {
                    self.put("имён DeviceN", names.len());
                }
                if let Some(alternate) = items.get(2) {
                    self.space(alternate, level + 1);
                }
                if let Some(tint) = items.get(3) {
                    self.functions(tint);
                }
                if let Some(attributes) = items.get(4)
                    && let (Some(Object::Dict(attributes)), _) = self.resolve(attributes)
                {
                    if let Some(colorants) = attributes.get(b"Colorants")
                        && let (Some(Object::Dict(colorants)), _) = self.resolve(colorants)
                    {
                        for (_, space) in colorants.iter() {
                            self.space(space, level + 1);
                        }
                    }
                    if let Some(process) = attributes.get(b"Process")
                        && let (Some(Object::Dict(process)), _) = self.resolve(process)
                        && let Some(space) = process.get(b"ColorSpace")
                    {
                        self.space(space, level + 1);
                    }
                }
            }
            Some(b"Pattern") => {
                if let Some(base) = items.get(1) {
                    self.space(base, level + 1);
                }
            }
            _ => {}
        }
    }

    /// A function or an array of functions.
    fn functions(&mut self, object: &Object) {
        if let (Some(Object::Array(items)), None) = self.resolve(object) {
            for item in &items {
                self.function(item, 1);
            }
        } else {
            self.function(object, 1);
        }
    }

    /// A function at level `level` (1 — the top): sizes and nesting.
    fn function(&mut self, object: &Object, level: usize) {
        if level > 64 || !self.first(object) {
            return;
        }
        let (dict, stream) = self.resolve(object);
        let dict = match (&dict, &stream) {
            (Some(Object::Dict(d)), _) => d.clone(),
            (_, Some(s)) => s.dict.clone(),
            _ => return,
        };
        match dict.get(b"FunctionType") {
            Some(Object::Int(0)) => {
                if let Some(stream) = &stream {
                    let n = self.decoded(stream);
                    self.put("function_bytes: отсчёты типа 0", n);
                }
            }
            Some(Object::Int(4)) => {
                if let Some(stream) = &stream {
                    let mut program = Vec::new();
                    let mut work = ifpdf_model::filter::Work::new(1 << 34);
                    let _ = self
                        .doc
                        .decode(stream, 1 << 30, &mut work, |b| program.extend_from_slice(b));
                    self.put("function_bytes: программа типа 4", program.len());
                    let (mut open, mut deepest) = (0usize, 0usize);
                    for b in &program {
                        match b {
                            b'{' => {
                                open += 1;
                                deepest = deepest.max(open);
                            }
                            b'}' => open = open.saturating_sub(1),
                            _ => {}
                        }
                    }
                    self.put("function_depth: процедур типа 4 (с внешней)", deepest);
                }
            }
            Some(Object::Int(3)) => {
                self.put("function_depth: уровней типа 3", level);
                if let Some(functions) = dict.get(b"Functions")
                    && let (Some(Object::Array(items)), _) = self.resolve(functions)
                {
                    for item in &items {
                        self.function(item, level + 1);
                    }
                }
            }
            _ => {}
        }
    }
}
