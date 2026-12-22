//! Census of the corpus by the S1-56 features (brief, P2, step 0): no writing, only counting.
//!
//! A pass of the interpreter over all pages (printed annotations, `Options::default`): image
//! drawings, drawing ppi — min(W / (|CTM·(1,0)|·u/72), H / (|CTM·(0,1)|·u/72)) (T2, T15), the
//! smallest per object (T1: an XObject by number, an inline image by the place of `BI`); a hidden
//! `Do` (an XObject with `/OC` off is not executed: `Lookup`, then `Do` without drawing and area) —
//! an image by the CTM of `Do`, a form — counted separately. Then each image is opened by
//! `ifpdf_image::open` and decompressed whole (`Notes`): class (T4), filters, bit depth, masks,
//! JPX, damage (T17). Undrawable — images reachable from the trailer without drawings (T13), except
//! masks of drawable ones.
//!
//! Run: `cargo run --release -p ifpdf-downsample --example census -- <list> <output.tsv>`; the list
//! — lines 'group<TAB>label<TAB>path'. One output line per file: group, label, `key=number` pairs.
//! Finished labels are skipped on restart. The output has no file names, `/Info`, colourants or
//! fonts (`prod` labels — `bN-NN`).
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;

use ifpdf_content::{
    ColorSpace, Flow, Image, Interpreter, Lookup, Operator, Options, Paint, PaintKind, Scope, Sink,
    Src,
};
use ifpdf_image::{Codec, Error as ImageError, JpxColor, Limits as ImageLimits};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Category, Dict, Document, Limits, ObjId, Object};

type Counts = BTreeMap<String, u64>;

fn bump(c: &mut Counts, key: impl AsRef<str>, n: u64) {
    *c.entry(key.as_ref().to_string()).or_default() += n;
}

/// Image: an XObject by number or an inline image by the place of `BI`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Object(ObjId),
    Inline(String),
}

/// Document image: the event of the first drawing, ppi, pages of the drawings.
struct Seen {
    image: Option<Image>,
    width: f64,
    height: f64,
    min: f64,
    max: f64,
    paints: u64,
    pages: BTreeSet<usize>,
    hidden_bdc: bool,
    hidden_do: bool,
}

impl Seen {
    fn new(image: Option<Image>, width: f64, height: f64) -> Self {
        Seen {
            image,
            width,
            height,
            min: f64::INFINITY,
            max: 0.0,
            paints: 0,
            pages: BTreeSet::new(),
            hidden_bdc: false,
            hidden_do: false,
        }
    }
    fn add(&mut self, ppi: f64, page: usize) {
        self.min = self.min.min(ppi);
        self.max = self.max.max(ppi);
        self.paints += 1;
        self.pages.insert(page);
    }
}

fn num(o: &Object) -> Option<f64> {
    match o {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// ppi of drawing the unit square with CTM `m` at `UserUnit` `u` (T2, T15); `None` — a degenerate
/// axis.
fn ppi(m: &[f64; 6], w: f64, h: f64, u: f64) -> Option<f64> {
    let sx = m[0].hypot(m[1]) * u / 72.0;
    let sy = m[2].hypot(m[3]) * u / 72.0;
    (sx > 0.0 && sy > 0.0 && sx.is_finite() && sy.is_finite()).then(|| (w / sx).min(h / sy))
}

fn resolve(doc: &Document, o: &Object) -> Option<Object> {
    match o {
        Object::Ref(r) => match &doc.get(*r).ok()??.body {
            Body::Object(x) => Some(x.clone()),
            Body::Stream(_) => Some(Object::Ref(*r)),
        },
        x => Some(x.clone()),
    }
}

fn stream_dict(doc: &Document, id: ObjId) -> Option<Dict> {
    match &doc.get(id).ok()??.body {
        Body::Stream(s) => Some(s.dict.clone()),
        _ => None,
    }
}

struct Pass<'d> {
    doc: &'d Document,
    page: usize,
    unit: f64,
    images: BTreeMap<Key, Seen>,
    /// The last XObject found and whether a drawing or an area followed it.
    pending: Option<ObjId>,
    executed: bool,
    /// A form whose `Do` arrived: executed if the next event is entering it.
    form_check: Option<(ObjId, bool)>,
    /// The holder of the current stream (for the place of an inline image).
    holders: Vec<String>,
    hidden_forms: BTreeSet<ObjId>,
    c: Counts,
}

impl Pass<'_> {
    /// A form whose `Do` arrived without the next entry into it: not executed (`/OC` off — `Do`
    /// with `visible: false`; a zero `BBox` — with `visible: true`).
    fn flush(&mut self) {
        if let Some((id, visible)) = self.form_check.take() {
            if !visible {
                self.hidden_forms.insert(id);
            }
            let visible = if visible { "vis" } else { "hid" };
            bump(&mut self.c, format!("do_unexecuted_form_{visible}"), 1);
        }
    }
}

impl Sink for Pass<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn lookup(&mut self, l: &Lookup<'_>) {
        // Lookups between the `Do` of a form and the entry into it (group, resources) do not change
        // the decision.
        if l.category == Category::XObject {
            self.pending = l.found.and_then(|(v, _)| v.id());
            self.executed = false;
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let holder = match scope {
            Scope::Form { form, .. } => {
                if self.form_check.is_some_and(|(id, _)| form.id() == Some(id)) {
                    self.form_check = None;
                }
                format!("f{:?}", form.id())
            }
            Scope::Pattern { pattern, .. } => format!("p{:?}", pattern.id()),
            Scope::Glyph { font, code, .. } => format!("g{:?}/{code}", font.id()),
            _ => format!("s{}", self.page),
        };
        self.flush();
        self.pending = None;
        self.holders.push(holder);
        Flow::Continue
    }

    fn leave(&mut self, _: &Scope<'_>) {
        self.flush();
        self.pending = None;
        self.holders.pop();
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.flush();
        if op.name != b"Do" {
            return Flow::Continue;
        }
        let Some(id) = self.pending.take() else {
            return Flow::Continue;
        };
        if self.executed {
            return Flow::Continue;
        }
        let Some(dict) = stream_dict(self.doc, id) else {
            return Flow::Continue;
        };
        match dict.get(b"Subtype").and_then(|s| s.as_name()) {
            Some(b"Image") => {
                let visible = if op.visible { "vis" } else { "hid" };
                bump(&mut self.c, format!("do_unexecuted_image_{visible}"), 1);
                let w = dict.get(b"Width").and_then(num).unwrap_or(0.0);
                let h = dict.get(b"Height").and_then(num).unwrap_or(0.0);
                let seen = self
                    .images
                    .entry(Key::Object(id))
                    .or_insert_with(|| Seen::new(None, w, h));
                seen.hidden_do = true;
                if let Some(p) = ppi(&op.state.ctm.exact, w, h, self.unit) {
                    seen.add(p, self.page);
                }
            }
            Some(b"Form") => {
                // Entry into a form comes after the `Do` event: the next event decides.
                self.form_check = Some((id, op.visible));
            }
            _ => {}
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.flush();
        self.executed = true;
        let PaintKind::Image(image) = &paint.kind else {
            return Flow::Continue;
        };
        let image: &Image = image;
        bump(&mut self.c, "paints", 1);
        let key = match &image.dict {
            Src::Value(v) if !image.inline() => match v.id() {
                Some(id) => Key::Object(id),
                None => return Flow::Continue,
            },
            _ => {
                let at = paint.spans.first().map(|s| format!("{:?}", s.from));
                Key::Inline(format!(
                    "{}@{}",
                    self.holders.last().cloned().unwrap_or_default(),
                    at.unwrap_or_default()
                ))
            }
        };
        let seen = self
            .images
            .entry(key)
            .or_insert_with(|| Seen::new(Some(image.clone()), image.width, image.height));
        if seen.image.is_none() {
            seen.image = Some(image.clone());
        }
        if !paint.visible {
            seen.hidden_bdc = true;
        }
        match ppi(&paint.state.ctm.exact, image.width, image.height, self.unit) {
            Some(p) => seen.add(p, self.page),
            None => bump(&mut self.c, "paints_degenerate", 1),
        }
        Flow::Continue
    }
}

fn refs(o: &Object, out: &mut dyn FnMut(ObjId)) {
    match o {
        Object::Ref(r) => out(*r),
        Object::Array(a) => a.iter().for_each(|x| refs(x, out)),
        Object::Dict(d) => d.iter().for_each(|(_, x)| refs(x, out)),
        _ => {}
    }
}

/// Images reachable from the trailer; numbers from `/Alternates` and `/Thumb`; masks.
struct Reach {
    images: BTreeSet<ObjId>,
    alternates: BTreeSet<ObjId>,
    thumbs: BTreeSet<ObjId>,
    masks: BTreeSet<ObjId>,
}

fn reach(doc: &Document) -> Reach {
    let store = doc.store();
    let mut r = Reach {
        images: BTreeSet::new(),
        alternates: BTreeSet::new(),
        thumbs: BTreeSet::new(),
        masks: BTreeSet::new(),
    };
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::new();
    for (_, v) in store.trailer().iter() {
        refs(v, &mut |id| queue.push_back(id));
    }
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id) || seen.len() > 5_000_000 {
            continue;
        }
        let Ok(Some(p)) = store.get(id) else {
            continue;
        };
        let dict = match &p.body {
            Body::Object(o) => {
                refs(o, &mut |x| queue.push_back(x));
                o.as_dict()
            }
            Body::Stream(s) => {
                for (_, v) in s.dict.iter() {
                    refs(v, &mut |x| queue.push_back(x));
                }
                if s.dict.get(b"Subtype").and_then(|x| x.as_name()) == Some(b"Image") {
                    r.images.insert(id);
                    for k in [&b"SMask"[..], b"Mask"] {
                        if let Some(m) = s.dict.get(k).and_then(|x| x.as_ref_id()) {
                            r.masks.insert(m);
                        }
                    }
                }
                Some(&s.dict)
            }
        };
        if let Some(d) = dict {
            if let Some(a) = d.get(b"Alternates") {
                refs(a, &mut |x| {
                    r.alternates.insert(x);
                });
            }
            if let Some(t) = d.get(b"Thumb").and_then(|x| x.as_ref_id()) {
                r.thumbs.insert(t);
            }
        }
    }
    r
}

/// Image XObjects in the resources of the forms `forms` (with nested forms and patterns).
fn images_in_forms(doc: &Document, forms: &BTreeSet<ObjId>) -> BTreeSet<ObjId> {
    let mut out = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut queue: VecDeque<ObjId> = forms.iter().copied().collect();
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id) || seen.len() > 1_000_000 {
            continue;
        }
        let Some(dict) = stream_dict(doc, id).or_else(|| match resolve(doc, &Object::Ref(id)) {
            Some(Object::Dict(d)) => Some(d),
            _ => None,
        }) else {
            continue;
        };
        if dict.get(b"Subtype").and_then(|x| x.as_name()) == Some(b"Image") {
            out.insert(id);
            continue;
        }
        let Some(Object::Dict(res)) = dict.get(b"Resources").and_then(|r| resolve(doc, r)) else {
            continue;
        };
        for cat in [&b"XObject"[..], b"Pattern"] {
            if let Some(Object::Dict(d)) = res.get(cat).and_then(|r| resolve(doc, r)) {
                for (_, v) in d.iter() {
                    if let Some(r) = v.as_ref_id() {
                        queue.push_back(r);
                    }
                }
            }
        }
    }
    out
}

fn dict_of(src: &Src) -> Option<Dict> {
    match src {
        Src::Value(v) => v.stream().map(|s| s.dict.clone()).or(v.dict().cloned()),
        Src::Inline(o) => o.as_dict().cloned(),
    }
}

fn indexed(space: &ColorSpace) -> bool {
    matches!(space, ColorSpace::Indexed { .. })
}

/// Description of one image: class, filters, bits, masks, JPX, damage.
fn describe(doc: &Document, key: &Key, seen: &Seen, c: &mut Counts) -> Option<&'static str> {
    let image = seen.image.as_ref()?;
    let inline = matches!(key, Key::Inline(_));
    let dict = dict_of(&image.dict).unwrap_or_default();
    let get = |k: &[u8], short: &[u8]| {
        dict.get(k)
            .or_else(|| inline.then(|| dict.get(short)).flatten())
    };
    let filters: Vec<String> = image
        .filters
        .iter()
        .map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned())
        .collect();
    bump(
        c,
        format!(
            "filter_{}",
            if filters.is_empty() {
                "none".to_string()
            } else {
                filters.join("+")
            }
        ),
        1,
    );
    let is_indexed = image.space.as_deref().is_some_and(indexed);
    if is_indexed {
        bump(c, "indexed", 1);
    }
    if image.masks.color_key {
        bump(c, "color_key", 1);
    }
    if image.masks.explicit {
        bump(c, "mask_stream", 1);
    }
    if let Some(sm) = get(b"SMask", b"SMask").and_then(|x| x.as_ref_id()) {
        bump(c, "smask", 1);
        if stream_dict(doc, sm).is_some_and(|d| d.get(b"Matte").is_some()) {
            bump(c, "smask_matte", 1);
        }
    }
    let smask_in_data = get(b"SMaskInData", b"SMaskInData")
        .and_then(num)
        .is_some_and(|v| v != 0.0);
    if get(b"Alternates", b"Alternates").is_some() {
        bump(c, "with_alternates", 1);
    }
    let mut work = Work::new(usize::MAX);
    let limits = ImageLimits::default();
    let mut opened = match ifpdf_image::open(doc, image, image.inline_data(), &limits, &mut work) {
        Ok(o) => o,
        Err(e) => {
            let kind = match e.undrawn() {
                ImageError::Limit { .. } => "limit",
                ImageError::Pdf(_) => "pdf",
                ImageError::Repair(_) => "repair",
                ImageError::NotReady(_) => "not_ready",
                ImageError::Forbidden { .. } => "forbidden",
                // Not after `undrawn`.
                ImageError::Drawn { .. } | ImageError::External { .. } => "drawn",
            };
            bump(c, format!("open_err_{kind}"), 1);
            return None;
        }
    };
    let layout = opened.layout();
    let class = if layout.stencil || (layout.components == 1 && layout.bits == 1 && !is_indexed) {
        "M"
    } else if layout.components == 1 && !is_indexed {
        "G"
    } else {
        "C"
    };
    bump(c, format!("bits_{}", layout.bits), 1);
    bump(c, format!("class_{class}"), 1);
    if layout.codec == Codec::Jpx {
        bump(c, "jpx", 1);
        if smask_in_data {
            bump(c, "jpx_smaskindata", 1);
        }
        match &layout.jpx {
            None => bump(c, "jpx_with_cs", 1),
            Some(JpxColor::Cmyk) => bump(c, "jpx_nocs_cmyk", 1),
            Some(JpxColor::Rgb) => bump(c, "jpx_nocs_rgb", 1),
            Some(JpxColor::SRgb) => bump(c, "jpx_nocs_srgb", 1),
            Some(JpxColor::SYcc) => bump(c, "jpx_nocs_sycc", 1),
            Some(JpxColor::SGray) => bump(c, "jpx_nocs_sgray", 1),
            Some(JpxColor::Icc(_)) => bump(c, "jpx_nocs_icc", 1),
            Some(JpxColor::Gray) => bump(c, "jpx_nocs_gray", 1),
            Some(JpxColor::Lab(_)) => bump(c, "jpx_nocs_lab", 1),
            Some(JpxColor::RommRgb) => bump(c, "jpx_nocs_romm", 1),
        }
    }
    match opened.rows(&mut work, |_, _| Flow::Continue) {
        Ok(notes) => {
            let notes = notes.undrawn();
            if !notes.repairs.is_empty() {
                bump(c, "damaged_repairs", 1);
            }
            if !notes.not_ready.is_empty() {
                bump(c, "damaged_not_ready", 1);
            }
        }
        Err(_) => bump(c, "rows_err", 1),
    }
    Some(class)
}

/// ppi bucket relative to the targets 72, 150, 300 and the threshold 1.5.
fn bucket(p: f64) -> &'static str {
    match p {
        p if p <= 72.0 => "le72",
        p if p <= 108.0 => "72_108",
        p if p <= 150.0 => "108_150",
        p if p <= 225.0 => "150_225",
        p if p <= 300.0 => "225_300",
        p if p <= 450.0 => "300_450",
        _ => "gt450",
    }
}

fn census(doc: &Document) -> Counts {
    let mut c = Counts::new();
    let interp = match Interpreter::new(doc, Options::default()) {
        Ok(i) => i.value,
        Err(_) => {
            bump(&mut c, "open_error", 1);
            return c;
        }
    };
    let layers = doc.layers().ok();
    let mut pass = Pass {
        doc,
        page: 0,
        unit: 1.0,
        images: BTreeMap::new(),
        pending: None,
        executed: false,
        form_check: None,
        holders: Vec::new(),
        hidden_forms: BTreeSet::new(),
        c: Counts::new(),
    };
    let mut errors = BTreeSet::new();
    for n in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(n) else {
            bump(&mut c, "page_error", 1);
            continue;
        };
        bump(&mut c, "pages", 1);
        let unit = page.dict().get(b"UserUnit").and_then(num).unwrap_or(1.0);
        if unit != 1.0 {
            bump(&mut c, "pages_userunit", 1);
        }
        if let Some(Object::Array(annots)) =
            page.dict().get(b"Annots").and_then(|a| resolve(doc, a))
        {
            for a in &annots {
                let Some(Object::Dict(a)) = resolve(doc, a) else {
                    continue;
                };
                let Some(oc) = a.get(b"OC") else { continue };
                let hidden = layers
                    .as_ref()
                    .and_then(|l| l.visible(oc).ok())
                    .is_some_and(|r| !r.value);
                if hidden {
                    bump(&mut c, "annots_oc_hidden", 1);
                    if a.get(b"AP").is_some() {
                        bump(&mut c, "annots_oc_hidden_ap", 1);
                    }
                }
            }
        }
        pass.page = n;
        pass.unit = unit;
        pass.pending = None;
        pass.form_check = None;
        pass.holders = vec![format!("s{n}")];
        if interp.run(&page, &mut pass).is_err() {
            bump(&mut c, "pages_run_error", 1);
            errors.insert(n);
        }
        pass.flush();
    }
    for (k, v) in std::mem::take(&mut pass.c) {
        bump(&mut c, k, v);
    }
    bump(&mut c, "hidden_forms", pass.hidden_forms.len() as u64);
    let in_hidden = images_in_forms(doc, &pass.hidden_forms);
    bump(&mut c, "images_in_hidden_forms", in_hidden.len() as u64);
    let only_hidden = in_hidden
        .iter()
        .filter(|id| !pass.images.contains_key(&Key::Object(**id)))
        .count();
    bump(&mut c, "images_only_in_hidden_forms", only_hidden as u64);
    let reach = reach(doc);
    let painted: BTreeSet<ObjId> = pass
        .images
        .keys()
        .filter_map(|k| match k {
            Key::Object(id) => Some(*id),
            Key::Inline(_) => None,
        })
        .collect();
    for id in reach.images.difference(&painted) {
        let why = if reach.masks.contains(id) {
            "mask_of_image"
        } else if reach.alternates.contains(id) {
            "alternates"
        } else if reach.thumbs.contains(id) {
            "thumb"
        } else {
            "other"
        };
        bump(&mut c, format!("unpainted_{why}"), 1);
    }
    // Pages with an image above the threshold at the targets 72, 150, 300 (C and G; M —
    // separately).
    let mut pages_k: BTreeMap<(&str, &str), BTreeSet<usize>> = BTreeMap::new();
    let mut pages_with_images = BTreeSet::new();
    for (key, seen) in &pass.images {
        bump(
            &mut c,
            match key {
                Key::Object(_) => "images_xobject",
                Key::Inline(_) => "images_inline",
            },
            1,
        );
        if seen.hidden_bdc {
            bump(&mut c, "images_hidden_bdc", 1);
        }
        if seen.hidden_do {
            bump(&mut c, "images_hidden_do", 1);
        }
        if seen.paints > 1 {
            bump(&mut c, "images_multi_paint", 1);
        }
        if seen.paints > 0 && seen.max > seen.min * 1.01 {
            bump(&mut c, "images_multi_ppi", 1);
        }
        let on_error = seen.pages.iter().any(|p| errors.contains(p));
        if on_error {
            bump(&mut c, "images_on_error_pages", 1);
        }
        let class = describe(doc, key, seen, &mut c).unwrap_or("X");
        if seen.width < 4.0 || seen.height < 4.0 {
            bump(&mut c, "images_tiny", 1);
        }
        if seen.paints == 0 {
            continue;
        }
        pages_with_images.extend(seen.pages.iter().copied());
        bump(&mut c, format!("ppi_{class}_{}", bucket(seen.min)), 1);
        if on_error {
            continue;
        }
        for (k, target) in [("k2", 72.0), ("k1", 150.0), ("k3", 300.0)] {
            if seen.min > 1.5 * target {
                let cls = if class == "M" { "M" } else { "CG" };
                pages_k
                    .entry((k, cls))
                    .or_default()
                    .extend(seen.pages.iter().copied());
            }
        }
    }
    bump(&mut c, "pages_with_images", pages_with_images.len() as u64);
    for ((k, cls), pages) in pages_k {
        bump(&mut c, format!("pages_{k}_{cls}"), pages.len() as u64);
    }
    c
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (list, out) = (&args[1], &args[2]);
    let done: BTreeSet<String> = std::fs::read_to_string(out)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split('\t').nth(1).map(str::to_string))
        .collect();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
        .unwrap();
    std::panic::set_hook(Box::new(|_| {}));
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(group), Some(label), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if done.contains(label) {
            continue;
        }
        let start = Instant::now();
        let mut c = match std::fs::read(path)
            .ok()
            .and_then(|b| Document::open(Bytes::from(b), &Limits::default()).ok())
        {
            Some(doc) => match catch_unwind(AssertUnwindSafe(|| census(&doc))) {
                Ok(c) => c,
                Err(_) => {
                    let mut c = Counts::new();
                    bump(&mut c, "panic", 1);
                    c
                }
            },
            None => {
                let mut c = Counts::new();
                bump(&mut c, "open_error", 1);
                c
            }
        };
        bump(&mut c, "ms", start.elapsed().as_millis() as u64);
        let pairs: Vec<String> = c.iter().map(|(k, v)| format!("{k}={v}")).collect();
        writeln!(file, "{group}\t{label}\t{}", pairs.join("\t")).unwrap();
    }
}
