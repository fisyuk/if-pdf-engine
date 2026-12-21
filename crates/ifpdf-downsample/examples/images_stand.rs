//! Stand S1-56 (brief, P2, step 5): our `run` against gs `pdfwrite` with the same keys.
//!
//! Sets: K1 (C and G — 150, Average, Flate), K2 (72, Subsample, Flate), K3 (300, Bicubic, Flate),
//! K4 (150, gs default types: C — Bicubic, G — Subsample; `Auto`), K5 (K4 and `reencode_dct: All`),
//! K6 (K4 and `AutoFilter=false`: `Dct(ImageDict)`, `recompress: Lossy`). M is not downsampled in
//! any set, the filter is CCITT (the gs default).
//!
//! Images are matched by the order of drawings of the interpreter pass (printed annotations,
//! `Options::default`) in the input, our output and the gs output, page to page. A drawing:
//! dimensions, filter family (`Codec`), hash of the decompressed samples (δ = 0 and δ_dct = 0 — P1,
//! 'Result'). The drawing class (coordinator ruling 2026-12-05 on `research/24` §10.13): 'matched'
//! (dimensions, samples and filter = gs); 'gs merges' (gs has fewer drawings on the page — a Type 3
//! glyph once, equal patterns — and our image is among the gs images of the page); 'gs recompressed
//! unasked' (ours is as the input, gs has the same dimensions, other compression); 'T1' (the object
//! is drawn in the input more than once, our size = the gs copy at another drawing of the same
//! object); 'by the standard' (16 bit, colour key, `/SMask` with `/Matte`); 'kept' (the reason from
//! `Report`); 'pattern/glyph: the gs rule is not repeated' (`cell`: gs computes ppi from its
//! initial matrix of the cell or glyph, the engine — from the full one); 'Indexed: gs averages
//! indices' (`indexed`: Indexed under 4,000 bytes, gs writes it inline and downsamples the indices
//! with the given type); 'transfer: gs changes the type' (`transfer`); 'gs removes the drawing'
//! (`gs_removed`: a degenerate matrix, the data are not opened, — ours is an image byte for byte).
//! Ruling 3 (2026-12-05): a lossy pair (input, ours or gs — DCT, JPX) is compared exactly by
//! dimensions, number of components, bits and filter, and the samples — by a tolerance: mean
//! absolute difference ≤ 2, largest ≤ 32 (8 bit) — 'matched' (`img_match_tol`), and 'T1' by the
//! same tolerance; on a page where gs merged drawings — 'gs merges' without comparison; 'gs writes
//! inline' (`gs_inline`: the gs drawing is inline, ours is an XObject, the filters differ); 'Auto:
//! the gs choice by implementation' (`auto_choice`: a set with `Auto`, dimensions equal, ours and
//! gs have DCT and Flate in a different order); 'bicubic of P1: edge' (`bicubic_edge`: input and
//! output lossless, dimensions and filter = gs, the path is bicubic: type Bicubic or a non-integer
//! factor). Otherwise 'divergence' — the gate is on it. The page class — the worst of its drawings;
//! a page 'with downsampling' — where our or the gs size differs from the input; `page_count` —
//! pages where gs has more drawings than the input.
//!
//! Run: `cargo run --release -p ifpdf-downsample --example images_stand -- <K1…K6> <list>
//! <output.tsv> <folder> [<share>/<shares>]`; the list — lines 'group<TAB>label<TAB>path';
//! `<folder>` — temporary, for the gs outputs. One output line per file: group, label, `key=number`
//! pairs, `sha` of our output (determinism — two processes). Divergences — as `#` lines in
//! `<output>.detail` (label, page, drawing, dimensions, filters; no file names).
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ifpdf_content::{Flow, Interpreter, Options, Paint, PaintKind, Scope, Sink, Src};
use ifpdf_downsample::{
    ClassEncode, ClassRule, Downsample, ImagePlan, Kind, Limits, MonoEncode, MonoRule, Reason,
    Recompress, Reencode, Report, Target, run,
};
use ifpdf_image::Limits as ImageLimits;
use ifpdf_image::encode::{Dct, Subsampling};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Document, Limits as DocLimits, ObjId, Object, SaveOptions};

type Counts = BTreeMap<String, u64>;

fn bump(c: &mut Counts, key: impl AsRef<str>, n: u64) {
    *c.entry(key.as_ref().to_string()).or_default() += n;
}

/// gs default ACS and ImageDict: s = 90, `[2 1 1 2]` (brief, 'Keys', note 7).
const ACS: Dct = Dct {
    scale: 90,
    sampling: Subsampling::S420,
    transform: None,
};

/// The plan and the gs keys of a set.
fn set(name: &str) -> Option<(ImagePlan, Vec<String>)> {
    let rule = |target: f64, kind: Kind, encode: ClassEncode, recompress: Recompress| ClassRule {
        downsample: Some(Downsample {
            target,
            threshold: 1.5,
            kind,
        }),
        encode,
        depth: None,
        recompress,
    };
    let plan = |color: ClassRule, gray: ClassRule, reencode_dct: Reencode| ImagePlan {
        color,
        gray,
        mono: MonoRule {
            downsample: None,
            encode: MonoEncode::Ccitt,
        },
        reencode_dct,
        reencode_jpx: false,
        skip: BTreeSet::new(),
        // As the switch `-difPDFKeepUnconverted=true`: the stand compares sizes, not refusals.
        keep_unconverted: true,
    };
    let down = |r: u32| {
        vec![
            "-dDownsampleColorImages=true".to_string(),
            "-dDownsampleGrayImages=true".into(),
            format!("-dColorImageResolution={r}"),
            format!("-dGrayImageResolution={r}"),
        ]
    };
    let flate = |r: u32, kind: Kind, gs_kind: &str| {
        let mut keys = down(r);
        keys.extend([
            format!("-dColorImageDownsampleType=/{gs_kind}"),
            format!("-dGrayImageDownsampleType=/{gs_kind}"),
            "-dAutoFilterColorImages=false".into(),
            "-dAutoFilterGrayImages=false".into(),
            "-dColorImageFilter=/FlateEncode".into(),
            "-dGrayImageFilter=/FlateEncode".into(),
        ]);
        let r = rule(f64::from(r), kind, ClassEncode::Flate, Recompress::Off);
        (plan(r.clone(), r, Reencode::Off), keys)
    };
    let k4 = |encode: ClassEncode, recompress: Recompress, reencode: Reencode| {
        plan(
            rule(150.0, Kind::Bicubic, encode, recompress),
            rule(150.0, Kind::Subsample, encode, recompress),
            reencode,
        )
    };
    Some(match name {
        "K1" => flate(150, Kind::Average, "Average"),
        "K2" => flate(72, Kind::Subsample, "Subsample"),
        "K3" => flate(300, Kind::Bicubic, "Bicubic"),
        "K4" => (
            k4(ClassEncode::Auto(ACS), Recompress::Off, Reencode::Off),
            down(150),
        ),
        "K5" => {
            let mut keys = down(150);
            keys.push("-dPassThroughJPEGImages=false".into());
            (
                k4(ClassEncode::Auto(ACS), Recompress::Off, Reencode::All),
                keys,
            )
        }
        "K6" => {
            let mut keys = down(150);
            keys.extend([
                "-dAutoFilterColorImages=false".to_string(),
                "-dAutoFilterGrayImages=false".into(),
            ]);
            (
                k4(ClassEncode::Dct(ACS), Recompress::Lossy, Reencode::Off),
                keys,
            )
        }
        _ => return None,
    })
}

/// An image drawing.
#[derive(Clone, Debug)]
struct Drawn {
    key: Option<ObjId>,
    width: u32,
    height: u32,
    bits: u8,
    codec: String,
    hash: Option<[u8; 32]>,
    /// The page (from zero) and the drawing number on it — for re-reading the samples.
    page: usize,
    index: usize,
    /// Number of components (the colour space is checked by it).
    comps: u8,
    /// An inline image (`BI … EI`).
    inline: bool,
    /// Drawing resolution — the smaller of the axes, W·72/|CTM·e₁| and H·72/|CTM·e₂| (`FACTS.md`,
    /// S1-56 §2).
    ppi: f64,
    /// 16 bit, colour key, `/SMask` with `/Matte` — rules by the standard (T5, T6).
    standard: bool,
    /// In a tiling pattern cell or a Type 3 glyph: gs computes ppi from its initial matrix
    /// (`research/24` §10.13.1), the engine — from the full one (ruling 2026-12-05, item 2).
    cell: bool,
    /// Indexed, samples under 4,000 bytes: gs writes it inline and downsamples the indices with the
    /// given colour type (§10.13.2, item 2; ruling, item 3).
    indexed: bool,
    /// A non-identity transfer function: gs changes the colour type to Subsample (§10.13.2, item 3;
    /// ruling, item 4).
    transfer: bool,
    /// gs removes the drawing: a degenerate matrix, the data are not opened (§10.13.3; ruling, item
    /// 5).
    removable: bool,
}

struct Pass<'a> {
    doc: &'a Document,
    page: usize,
    /// Number of the drawing whose samples are needed (`samples`).
    want: Option<usize>,
    data: Option<Vec<u8>>,
    out: Vec<Drawn>,
    /// Depth of pattern cells and Type 3 glyphs.
    cells: u32,
}

/// The transfer function is not the identity: present and neither `/Identity` nor `/Default`.
fn transfer(state: &ifpdf_content::GState<'_>) -> bool {
    let d = &state.device;
    [&d.transfer, &d.transfer2].into_iter().flatten().any(|v| {
        !matches!(
            v.object().and_then(Object::as_name),
            Some(b"Identity" | b"Default")
        )
    })
}

fn standard(doc: &Document, image: &ifpdf_content::Image) -> bool {
    let Src::Value(v) = &image.dict else {
        return false;
    };
    let Some(s) = v.stream() else { return false };
    let key = matches!(s.dict.get(b"Mask"), Some(Object::Array(_)));
    let matte = s
        .dict
        .get(b"SMask")
        .and_then(Object::as_ref_id)
        .and_then(|id| doc.get(id).ok().flatten())
        .is_some_and(|o| matches!(&o.body, Body::Stream(m) if m.dict.get(b"Matte").is_some()));
    key || matte
}

impl Sink for Pass<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if matches!(scope, Scope::Pattern { .. } | Scope::Glyph { .. }) {
            self.cells += 1;
        }
        Flow::Continue
    }
    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::Pattern { .. } | Scope::Glyph { .. }) {
            self.cells = self.cells.saturating_sub(1);
        }
    }
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Image(image) = &paint.kind else {
            return Flow::Continue;
        };
        let key = match &image.dict {
            Src::Value(v) if !image.inline() => v.id(),
            _ => None,
        };
        let mut work = Work::new(usize::MAX);
        let limits = ImageLimits::default();
        let mut d = Drawn {
            key,
            width: image.width as u32,
            height: image.height as u32,
            bits: 0,
            codec: "open_error".into(),
            hash: None,
            page: self.page,
            index: self.out.len(),
            comps: 0,
            inline: image.inline(),
            ppi: {
                let [a, b, c, d, _, _] = paint.state.ctm.exact;
                let x = image.width * 72.0 / a.hypot(b);
                let y = image.height * 72.0 / c.hypot(d);
                x.min(y)
            },
            standard: standard(self.doc, image),
            cell: self.cells > 0,
            indexed: false,
            transfer: transfer(paint.state),
            removable: {
                let [a, b, c, d, _, _] = paint.state.ctm.exact;
                a * d - b * c == 0.0 || image.width <= 0.0 || image.height <= 0.0
            },
        };
        if let Some(space) = &image.space
            && matches!(**space, ifpdf_content::ColorSpace::Indexed { .. })
        {
            let bits = image.bits.unwrap_or(8).clamp(1, 16) as u64;
            let row = (image.width.max(0.0) as u64 * bits).div_ceil(8);
            d.indexed = row * (image.height.max(0.0) as u64) < 4000;
        }
        if let Ok(mut opened) =
            ifpdf_image::open(self.doc, image, image.inline_data(), &limits, &mut work)
        {
            let l = opened.layout();
            d.width = l.width;
            d.height = l.height;
            d.bits = l.bits;
            d.comps = l.components;
            d.standard |= l.bits == 16;
            d.codec = format!("{:?}", l.codec);
            let mut data = Vec::new();
            if opened
                .rows(&mut work, |_, row| {
                    data.extend_from_slice(row);
                    Flow::Continue
                })
                .is_ok()
            {
                d.hash = Some(gsref::sha256(&data));
                if self.want == Some(d.index) {
                    self.data = Some(data);
                }
            }
        } else {
            d.removable = true;
        }
        self.out.push(d);
        Flow::Continue
    }
}

/// Image drawings per page.
fn drawn(doc: &Document) -> Option<Vec<Vec<Drawn>>> {
    let interp = Interpreter::new(doc, Options::default()).ok()?.value;
    let mut pages = Vec::new();
    for n in 1..=doc.page_count() {
        let mut pass = Pass {
            doc,
            page: n - 1,
            want: None,
            data: None,
            out: Vec::new(),
            cells: 0,
        };
        if let Some(Ok(page)) = doc.page(n) {
            let _ = interp.run(&page, &mut pass);
        }
        pages.push(pass.out);
    }
    Some(pages)
}

/// Decompressed samples of drawing `index` of page `page` (from zero).
fn samples(doc: &Document, page: usize, index: usize) -> Option<Vec<u8>> {
    let interp = Interpreter::new(doc, Options::default()).ok()?.value;
    let mut pass = Pass {
        doc,
        page,
        want: Some(index),
        data: None,
        out: Vec::new(),
        cells: 0,
    };
    let Some(Ok(p)) = doc.page(page + 1) else {
        return None;
    };
    let _ = interp.run(&p, &mut pass);
    pass.data
}

/// Tolerance of a lossy pair (ruling 3, item 2 (v)): the mean absolute difference of samples and
/// the largest, 8 bit.
const TOL_MEAN: f64 = 2.0;
const TOL_MAX: u8 = 32;

fn lossy(d: &Drawn) -> bool {
    d.codec == "Dct" || d.codec == "Jpx"
}

/// Dimensions, number of components, bits and filter are equal — compared exactly.
fn shape(a: &Drawn, g: &Drawn) -> bool {
    size(a) == size(g) && a.comps == g.comps && a.bits == g.bits && a.codec == g.codec
}

/// The mean and the largest absolute difference of samples (8 bit, equal length).
fn diff(x: &[u8], y: &[u8]) -> Option<(f64, u8)> {
    if x.len() != y.len() || x.is_empty() {
        return None;
    }
    let (mut sum, mut max) = (0u64, 0u8);
    for (a, b) in x.iter().zip(y) {
        let d = a.abs_diff(*b);
        sum += u64::from(d);
        max = max.max(d);
    }
    Some((sum as f64 / x.len() as f64, max))
}

/// gs `pdfwrite` with the keys of the set; `None` — refusal or 300 s.
fn gs(keys: &[String], input: &Path, out: &Path) -> Option<Vec<u8>> {
    let _ = std::fs::remove_file(out);
    let mut child = Command::new(gsref::manifest::DEFAULT_GS)
        .args(["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=pdfwrite"])
        .args(keys)
        .arg(format!("-sOutputFile={}", out.display()))
        .arg(input)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return status.success().then(|| std::fs::read(out).ok()).flatten();
            }
            Ok(None) if start.elapsed() < Duration::from_secs(300) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Drawing classes from best to worst; the page class is the worst of its drawings.
/// The gate is on 'mismatch' (ruling 2026-12-05, item 6).
const ORDER: [&str; 15] = [
    "match",
    "gs_merged",
    "gs_recompressed",
    "t1",
    "standard",
    "kept",
    "cell",
    "indexed",
    "transfer",
    "gs_removed",
    "gs_inline",
    "auto_choice",
    "bicubic_edge",
    "refused",
    "mismatch",
];

/// The input object, the size and hash of the gs drawing paired with it, the page and the gs
/// drawing number.
type Pair = (ObjId, (u32, u32), Option<[u8; 32]>, usize, usize);

fn size(d: &Drawn) -> (u32, u32) {
    (d.width, d.height)
}

fn same(a: &Drawn, g: &Drawn) -> bool {
    size(a) == size(g) && a.hash.is_some() && a.hash == g.hash && a.codec == g.codec
}

/// The whole file: our output and the gs output, 'input object — gs drawing' pairs (for 'T1'), what
/// the engine kept, objects with several drawings, the plan of the set.
struct Cx<'a> {
    ours: &'a Document,
    gs: &'a Document,
    theirs: &'a [Vec<Drawn>],
    pairs: &'a [Pair],
    kept: &'a BTreeMap<ObjId, &'a Reason>,
    multi: &'a BTreeSet<ObjId>,
    /// The smallest drawing resolution of an object in the input.
    min_ppi: &'a BTreeMap<ObjId, f64>,
    plan: &'a ImagePlan,
}

impl Cx<'_> {
    /// Difference of samples of our drawing `a` and the gs drawing `g` (8 bit).
    fn near(&self, a: &Drawn, g: &Drawn) -> Option<(f64, u8)> {
        if a.bits != 8 || g.bits != 8 {
            return None;
        }
        let x = samples(self.ours, a.page, a.index)?;
        let y = samples(self.gs, g.page, g.index)?;
        diff(&x, &y)
    }

    /// The downsampling path is bicubic: type Bicubic or a non-integer factor (by the larger axis).
    fn bicubic(&self, inp: &Drawn, a: &Drawn) -> bool {
        let rule = if inp.comps == 1 {
            &self.plan.gray
        } else {
            &self.plan.color
        };
        let Some(d) = &rule.downsample else {
            return false;
        };
        if matches!(d.kind, Kind::Bicubic) {
            return true;
        }
        let (wi, wo) = if inp.width >= inp.height {
            (inp.width, a.width)
        } else {
            (inp.height, a.height)
        };
        if wo == 0 {
            return false;
        }
        let r = f64::from(wi) / f64::from(wo);
        (r - r.round()).abs() >= 0.1
    }
}

fn within((mean, max): (f64, u8)) -> bool {
    mean <= TOL_MEAN && max <= TOL_MAX
}

/// Drawing class: input `inp`, ours `a`, gs pair `g` (`None` — gs has fewer drawings on the page:
/// 'gs merges', ruling 3, item 2 (d)); `page_gs` — the gs drawings of the page.
fn class(
    cx: &Cx<'_>,
    inp: &Drawn,
    a: &Drawn,
    g: Option<&Drawn>,
    page_gs: &[Drawn],
) -> (&'static str, String) {
    let lossy_pair = lossy(inp) || lossy(a) || g.is_some_and(lossy);
    let mut lossy_diff = None;
    match g {
        Some(g) if same(a, g) => return ("match", String::new()),
        Some(g) if lossy_pair && shape(a, g) => {
            if let Some(d) = cx.near(a, g) {
                if within(d) {
                    return ("match", format!("tol mean {:.3} max {}", d.0, d.1));
                }
                lossy_diff = Some(d);
            }
        }
        None if page_gs.iter().any(|y| same(a, y)) => return ("gs_merged", String::new()),
        _ => {}
    }
    if let Some(r) = inp.key.and_then(|k| cx.kept.get(&k)) {
        let r = format!("{r:?}");
        let r = r.split('(').next().unwrap_or("").to_string();
        return ("kept", r);
    }
    if inp.standard {
        return ("standard", String::new());
    }
    if let Some(k) = inp.key.filter(|k| cx.multi.contains(k)) {
        let copies = || {
            cx.pairs
                .iter()
                .filter(move |(x, s, ..)| *x == k && *s == size(a))
        };
        if copies().any(|(.., h, _, _)| *h == a.hash) {
            return ("t1", String::new());
        }
        // Ours is as the input: one of the drawings of the object is below the threshold (f <
        // threshold), T1 does not downsample the object (ruling 3, item 2 (v)).
        let rule = if inp.comps == 1 {
            &cx.plan.gray
        } else {
            &cx.plan.color
        };
        if same(a, inp)
            && let (Some(d), Some(ppi)) = (&rule.downsample, cx.min_ppi.get(&k))
            && ppi / d.target < d.threshold
        {
            return ("t1", "below".into());
        }
        if lossy_pair
            && copies().take(4).any(|(.., p, j)| {
                let y = &cx.theirs[*p][*j];
                shape(a, y) && cx.near(a, y).is_some_and(within)
            })
        {
            return ("t1", "tol".into());
        }
    }
    // Ours is as the input, gs has the same dimensions, other compression (on a page where gs
    // merged drawings — any gs drawing of the page).
    let same_size = match g {
        Some(g) => size(g) == size(inp),
        None => page_gs.iter().any(|y| size(y) == size(inp)),
    };
    if same(a, inp) && same_size {
        return ("gs_recompressed", String::new());
    }
    if inp.cell {
        return ("cell", String::new());
    }
    if inp.indexed {
        return ("indexed", String::new());
    }
    if inp.transfer {
        return ("transfer", String::new());
    }
    let Some(g) = g else {
        return (
            "gs_merged",
            format!(
                "in {}x{} {} ours {}x{} {}",
                inp.width, inp.height, inp.codec, a.width, a.height, a.codec
            ),
        );
    };
    let codecs = a.codec != g.codec && size(a) == size(g);
    if codecs && g.inline && !a.inline {
        return ("gs_inline", String::new());
    }
    let auto = matches!(cx.plan.color.encode, ClassEncode::Auto(_));
    let flate_dct = |c: &str| c == "Dct" || c == "None";
    if codecs && auto && flate_dct(&a.codec) && flate_dct(&g.codec) {
        return ("auto_choice", format!("ours {} gs {}", a.codec, g.codec));
    }
    let what = if size(a) != size(g) {
        "size"
    } else if a.codec != g.codec {
        "codec"
    } else if !shape(a, g) {
        "space"
    } else {
        "samples"
    };
    let numbers = match (what, lossy_diff) {
        (_, Some((m, x))) => format!(" mean {m:.3} max {x}"),
        ("samples", None) => match cx.near(a, g) {
            Some((m, x)) => {
                if !lossy_pair && cx.bicubic(inp, a) {
                    return (
                        "bicubic_edge",
                        format!(
                            "in {}x{} ours {}x{} mean {m:.3} max {x}",
                            inp.width, inp.height, a.width, a.height
                        ),
                    );
                }
                format!(" mean {m:.3} max {x}")
            }
            None => String::new(),
        },
        _ => String::new(),
    };
    (
        "mismatch",
        format!(
            "{what} in {}x{} {}/{} ours {}x{} {}/{} gs {}x{} {}/{}{numbers}",
            inp.width,
            inp.height,
            inp.codec,
            inp.bits,
            a.width,
            a.height,
            a.codec,
            a.bits,
            g.width,
            g.height,
            g.codec,
            g.bits
        ),
    )
}

/// Drawing pairs of a page: the input index and the gs index (`None` — gs removed or merged). Equal
/// count — in order; gs has fewer by the number of removable ones (`removable`) — in order without
/// them; fewer still — `None` for all except the removable ones (comparison by unique); gs has more
/// — `Err`.
fn align(input: &[Drawn], gs: usize) -> Result<Vec<Option<usize>>, ()> {
    if gs == input.len() {
        return Ok((0..gs).map(Some).collect());
    }
    let keep = input.iter().filter(|d| !d.removable).count();
    if gs > input.len() || (gs > keep) {
        return Err(());
    }
    let mut j = 0;
    Ok(input
        .iter()
        .map(|d| {
            if d.removable || gs < keep {
                None
            } else {
                j += 1;
                Some(j - 1)
            }
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn stand(
    label: &str,
    bytes: Vec<u8>,
    path: &Path,
    plan: &ImagePlan,
    keys: &[String],
    work: &Path,
    c: &mut Counts,
    detail: &mut Vec<String>,
) {
    let Ok(mut doc) = Document::open(Bytes::from(bytes), &DocLimits::default()) else {
        bump(c, "open_error", 1);
        return;
    };
    let Some(input) = drawn(&doc) else {
        bump(c, "open_error", 1);
        return;
    };
    let t = Instant::now();
    let report: Result<Report, _> = run(&mut doc, plan, &Limits::default());
    bump(c, "ms_ours", t.elapsed().as_millis() as u64);
    let out = match &report {
        Ok(_) => doc.save(&SaveOptions::default()).map(|s| s.bytes.to_vec()),
        Err(_) => Ok(Vec::new()),
    };
    let t = Instant::now();
    let gs_out = gs(
        keys,
        path,
        &work.join(format!("{}.pdf", std::process::id())),
    );
    bump(c, "ms_gs", t.elapsed().as_millis() as u64);
    let pages_with_images = input.iter().filter(|p| !p.is_empty()).count() as u64;
    let (report, out) = match (report, out) {
        (Ok(r), Ok(o)) => (r, o),
        (Err(e), _) => {
            bump(c, format!("refused_{}", e.code), 1);
            bump(c, "page_refused", pages_with_images);
            return;
        }
        (_, Err(_)) => {
            bump(c, "save_error", 1);
            bump(c, "page_refused", pages_with_images);
            return;
        }
    };
    c.insert(
        format!("sha={}", &gsref::hex(&gsref::sha256(&out))[..16]),
        1,
    );
    let ours_doc = Document::open(Bytes::from(out), &DocLimits::default()).ok();
    let gs_doc = gs_out.and_then(|b| Document::open(Bytes::from(b), &DocLimits::default()).ok());
    let (Some(ours_doc), Some(gs_doc)) = (ours_doc, gs_doc) else {
        bump(c, "page_refused_gs", pages_with_images);
        return;
    };
    let (Some(ours), Some(theirs)) = (drawn(&ours_doc), drawn(&gs_doc)) else {
        bump(c, "page_refused_gs", pages_with_images);
        return;
    };
    let kept: BTreeMap<ObjId, &Reason> = report
        .kept
        .iter()
        .filter_map(|(t, r)| match t {
            Target::Object(id) => Some((*id, r)),
            Target::Inline { .. } => None,
        })
        .collect();
    let mut paints = BTreeMap::<ObjId, u32>::new();
    for d in input.iter().flatten() {
        if let Some(k) = d.key {
            *paints.entry(k).or_default() += 1;
        }
    }
    let mut min_ppi = BTreeMap::<ObjId, f64>::new();
    for d in input.iter().flatten() {
        if let Some(k) = d.key {
            let m = min_ppi.entry(k).or_insert(f64::INFINITY);
            *m = m.min(d.ppi);
        }
    }
    let multi: BTreeSet<ObjId> = paints
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(k, _)| *k)
        .collect();
    if input.len() != theirs.len() || input.len() != ours.len() {
        bump(c, "page_count", pages_with_images);
        detail.push(format!(
            "{label}\tcount pages {}/{}/{}",
            input.len(),
            ours.len(),
            theirs.len()
        ));
        return;
    }
    let aligned: Vec<_> = input
        .iter()
        .zip(&theirs)
        .map(|(i, g)| align(i, g.len()))
        .collect();
    let mut pairs = Vec::new();
    for (p, al) in aligned.iter().enumerate() {
        for (i, j) in al.iter().flatten().enumerate() {
            if let (Some(j), Some(k)) = (j, input[p][i].key) {
                pairs.push((k, size(&theirs[p][*j]), theirs[p][*j].hash, p, *j));
            }
        }
    }
    let cx = Cx {
        ours: &ours_doc,
        gs: &gs_doc,
        theirs: &theirs,
        pairs: &pairs,
        kept: &kept,
        multi: &multi,
        min_ppi: &min_ppi,
        plan,
    };
    for (p, page) in input.iter().enumerate() {
        if page.is_empty() {
            continue;
        }
        let (a, g) = (&ours[p], &theirs[p]);
        let al = match &aligned[p] {
            Ok(al) if a.len() == page.len() => al,
            _ => {
                bump(c, "page_count", 1);
                detail.push(format!(
                    "{label}\tp{}\tcount {}/{}/{}",
                    p + 1,
                    page.len(),
                    a.len(),
                    g.len()
                ));
                continue;
            }
        };
        let mut worst = 0;
        let mut down = false;
        for (i, j) in al.iter().enumerate() {
            let gi = j.map(|j| &g[j]);
            down |= size(&a[i]) != size(&page[i]) || gi.is_some_and(|y| size(y) != size(&page[i]));
            let (k, why) = if page[i].removable && gi.is_none() {
                ("gs_removed", String::new())
            } else {
                class(&cx, &page[i], &a[i], gi, g)
            };
            bump(c, format!("img_{k}"), 1);
            if k == "kept" {
                bump(c, format!("img_kept_{why}"), 1);
            }
            if k == "match" && !why.is_empty() {
                bump(c, "img_match_tol", 1);
            }
            if k == "t1" && !why.is_empty() {
                bump(c, "img_t1_tol", 1);
            }
            if !why.is_empty() && matches!(k, "mismatch" | "match" | "bicubic_edge" | "gs_merged") {
                detail.push(format!("{label}\tp{}\ti{i}\t{k}\t{why}", p + 1));
            }
            worst = worst.max(
                ORDER
                    .iter()
                    .position(|o| *o == k)
                    .unwrap_or(ORDER.len() - 1),
            );
        }
        bump(c, format!("page_{}", ORDER[worst]), 1);
        if down {
            bump(c, format!("page_down_{}", ORDER[worst]), 1);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (name, list, out, work) = (&args[1], &args[2], &args[3], PathBuf::from(&args[4]));
    let (part, parts) = args
        .get(5)
        .and_then(|s| s.split_once('/'))
        .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)))
        .unwrap_or((0, 1));
    let (plan, keys) = set(name).expect("set K1…K6");
    gsref::manifest::verify(Path::new(gsref::manifest::DEFAULT_GS)).expect("reference gs");
    let done: BTreeSet<String> = std::fs::read_to_string(out)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split('\t').nth(1).map(str::to_string))
        .collect();
    let open = |p: String| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .unwrap()
    };
    let mut file = open(out.clone());
    let mut detail_file = open(format!("{out}.detail"));
    std::panic::set_hook(Box::new(|_| {}));
    let text = std::fs::read_to_string(list).unwrap();
    for (n, line) in text.lines().enumerate() {
        if n % parts != part {
            continue;
        }
        let mut f = line.splitn(3, '\t');
        let (Some(group), Some(label), Some(path)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        if done.contains(label) {
            continue;
        }
        let path = PathBuf::from(path);
        let mut c = Counts::new();
        let mut detail = Vec::new();
        match std::fs::read(&path) {
            Ok(bytes) => {
                if catch_unwind(AssertUnwindSafe(|| {
                    stand(
                        label,
                        bytes,
                        &path,
                        &plan,
                        &keys,
                        &work,
                        &mut c,
                        &mut detail,
                    )
                }))
                .is_err()
                {
                    bump(&mut c, "panic", 1);
                }
            }
            Err(_) => bump(&mut c, "read_error", 1),
        }
        for d in detail {
            writeln!(detail_file, "#{name}\t{d}").unwrap();
        }
        let pairs: Vec<String> = c.iter().map(|(k, v)| format!("{k}={v}")).collect();
        writeln!(file, "{group}\t{label}\t{}", pairs.join("\t")).unwrap();
    }
}
