//! Parsing and the pixel model.
//!
//!
//! One scene record serves two levels: the model here computes the sample pixel without gs and
//! without PDF, `ifpdf-render` builds a PDF from the same record and checks the render. The
//! grammar:
//!
//! ```text
//! scene   := [page[param]';'] element (';' element)*
//! element := f(colour[, param]*)       fill of the whole 8 × 8 pt tile
//!          | g[elements; param]        form with a group; param — ExtGState before Do
//!          | s[elements; param]        soft mask ExtGState /SMask to the end of the level
//!          | s0                        /SMask /None
//! colour  := C M Y K W K½ C½ X Z       DeviceCMYK
//!          | A A½ B B½                 Separation SpotA / SpotB
//!          | X+A.3                     DeviceN [C M Y K SpotA SpotB]
//!          | cmyk[c m y k] | n[c m y k a b] | sepA[t] | sepB[t]   bytes 0…255
//!          | cmyk[0.57 0.632 0.817 0.277] …                       fractions 0…1
//!          | G[v]                      DeviceGray (in a mask), byte 0…255
//! param f := ca x | AIS | op | OPM 0|1 | mode | out
//! param g := I | ¬I | K | ca x | AIS | mode | CS /Name
//! param s := Alpha | Luminosity | BC x… | TR x2|inv|id | out | CS /Name
//! param page := K | CS /Name | Gfirst   (page[] — a group without keys)
//! ```
//!
//! The model: the page is 3 × 1 pixels — sample pixel 0, pixel 1 is 'not covered' (`out`), pixel 2
//! is the first page operation (a white fill or an empty form with a group at `Gfirst`), as in the
//! PDF generator.
//!
//! Bit depth: [`model`] — 8 bits, [`model16`] — 16 bits. A colour holds the 16-bit value of the gs
//! chain (path K or T, §19.4) from the number written in the PDF: for byte b — `num(b/255)` with
//! six digits (as the generator writes it), for a fraction — itself. 8 bits take cv ≫ 8 (for a byte
//! that is the byte itself, the test `byte_is_cv_shifted`).

use std::fmt;

use crate::depth::{D8, D16, Depth, Sample};
use crate::mode::{Layout, Mode};
use crate::rules::Rules;
use crate::stack::{Drawn, Ink, Mask, PageGroup, Params, Source, Stack};
use crate::work::{Error, Rect, Work};

/// A scene parse or model error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneError(pub String);

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "scene: {}", self.0)
    }
}

impl std::error::Error for SceneError {}

impl From<Error> for SceneError {
    fn from(e: Error) -> Self {
        SceneError(e.to_string())
    }
}

fn err<T>(msg: impl Into<String>) -> Result<T, SceneError> {
    Err(SceneError(msg.into()))
}

/// The colour kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorKind {
    Cmyk,
    DeviceN,
    SepA,
    SepB,
    Gray,
}

/// A colour: kind and device values: bytes (fractions converted by the gs paths and reduced by ≫
/// 8), 16-bit values of the gs chain and fractions as written in the notation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Color {
    pub kind: ColorKind,
    pub v: Vec<u8>,
    /// c16 of path K or T (§19.4) from the number in the PDF.
    pub cv: Vec<u16>,
    /// Fractions 0…1 as in the record (`None` — bytes).
    pub dec: Option<Vec<String>>,
}

/// The mode in the record: the `/BM` name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeName(pub String);

/// Fill parameters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FillParams {
    pub ca: Option<f32>,
    pub ais: bool,
    pub op: bool,
    pub opm: u8,
    pub mode: Option<ModeName>,
    pub out: bool,
}

/// Parameters of a form with a group.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupParams {
    pub isolated: bool,
    pub knockout: bool,
    pub ca: Option<f32>,
    pub ais: bool,
    pub mode: Option<ModeName>,
    pub cs: Option<String>,
}

/// The mask transfer function.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transfer {
    #[default]
    None,
    Identity,
    Square,
    Invert,
}

/// Soft mask parameters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaskParams {
    pub alpha: bool,
    pub bc: Vec<f32>,
    pub tr: Transfer,
    pub out: bool,
    pub cs: Option<String>,
}

/// The page group and the first operation of the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageParams {
    pub knockout: bool,
    pub cs: Option<String>,
    pub gfirst: bool,
}

/// A scene element.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Fill(Color, FillParams),
    Group(Vec<Item>, GroupParams),
    Mask(Vec<Item>, MaskParams),
    NoMask,
}

/// A scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub page: Option<PageParams>,
    pub items: Vec<Item>,
}

impl Scene {
    /// Whether there are spot colourants (then the page has two: SpotA, SpotB).
    pub fn uses_spots(&self) -> bool {
        fn walk(items: &[Item]) -> bool {
            items.iter().any(|it| match it {
                Item::Fill(c, _) => matches!(
                    c.kind,
                    ColorKind::DeviceN | ColorKind::SepA | ColorKind::SepB
                ),
                Item::Group(i, _) | Item::Mask(i, _) => walk(i),
                Item::NoMask => false,
            })
        }
        walk(&self.items)
    }
}

const MODES: [&str; 18] = [
    "Normal",
    "Compatible",
    "Multiply",
    "Screen",
    "Overlay",
    "SoftLight",
    "HardLight",
    "ColorDodge",
    "ColorBurn",
    "Darken",
    "Lighten",
    "Difference",
    "Exclusion",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
    "CompatibleOverprint",
];

fn split_top(text: &str, sep: char) -> Result<Vec<String>, SceneError> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for ch in text.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => {
                depth -= 1;
                if depth < 0 {
                    return err(format!("extra bracket: {text}"));
                }
            }
            _ => {}
        }
        if ch == sep && depth == 0 {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    if depth != 0 {
        return err(format!("unclosed bracket: {text}"));
    }
    out.push(cur.trim().to_string());
    Ok(out)
}

/// c16 of the gs path K: u = ⌊f32(c)·65535⌋, frac, cv.
pub fn path_k16(c: f32) -> u16 {
    let u = (f64::from(c.clamp(0.0, 1.0)) * 65535.0).floor() as i64;
    let frac = (u >> 1) - (u >> 13);
    (2 * frac + (frac >> 11)).clamp(0, 65535) as u16
}

/// c16 of the gs path T (Separation, DeviceN): frac = ⌊t·32760 + ½⌋.
pub fn path_t16(t: f32) -> u16 {
    let frac = if t <= 0.0 {
        0
    } else if t >= 1.0 {
        32760
    } else {
        (f64::from(t) * 32760.0 + 0.5).floor() as i64
    };
    (2 * frac + (frac >> 11)).clamp(0, 65535) as u16
}

/// The number the generator writes into the PDF for byte b: `num(b/255)` — six
/// digits, as gs will read it (f32).
pub fn byte_number(b: u8) -> f32 {
    format!("{:.6}", f64::from(b) / 255.0)
        .parse::<f64>()
        .unwrap_or(0.0) as f32
}

/// c16 of a colour of kind `kind` from a number in the PDF: path K for DeviceCMYK and DeviceGray, T
/// for Separation and DeviceN.
fn c16(kind: ColorKind, t: f32) -> u16 {
    match kind {
        ColorKind::Cmyk | ColorKind::Gray => path_k16(t),
        _ => path_t16(t),
    }
}

/// Component `i` of the colour is greater than 0 as a number in the PDF (byte b > 0 or fraction t >
/// 0).
fn positive(c: &Color, i: usize) -> bool {
    match &c.dec {
        Some(dec) => dec
            .get(i)
            .and_then(|x| x.parse::<f64>().ok())
            .is_some_and(|t| t > 0.0),
        None => c.v.get(i).is_some_and(|&b| b > 0),
    }
}

fn parse_color(tok: &str) -> Result<Color, SceneError> {
    let named = |kind, v: &[u8]| {
        Ok(Color {
            kind,
            v: v.to_vec(),
            cv: v.iter().map(|&b| c16(kind, byte_number(b))).collect(),
            dec: None,
        })
    };
    match tok {
        "C" => return named(ColorKind::Cmyk, &[255, 0, 0, 0]),
        "M" => return named(ColorKind::Cmyk, &[0, 255, 0, 0]),
        "Y" => return named(ColorKind::Cmyk, &[0, 0, 255, 0]),
        "K" => return named(ColorKind::Cmyk, &[0, 0, 0, 255]),
        "W" => return named(ColorKind::Cmyk, &[0, 0, 0, 0]),
        "K½" => return named(ColorKind::Cmyk, &[0, 0, 0, 127]),
        "C½" => return named(ColorKind::Cmyk, &[127, 0, 0, 0]),
        "X" => return named(ColorKind::Cmyk, &[51, 102, 153, 25]),
        "Z" => return named(ColorKind::Cmyk, &[179, 76, 204, 63]),
        "A" => return named(ColorKind::SepA, &[255]),
        "A½" => return named(ColorKind::SepA, &[127]),
        "B" => return named(ColorKind::SepB, &[255]),
        "B½" => return named(ColorKind::SepB, &[127]),
        "X+A.3" => return named(ColorKind::DeviceN, &[51, 102, 153, 25, 76, 0]),
        _ => {}
    }
    let Some((head, rest)) = tok.split_once('[') else {
        return err(format!("colour: {tok}"));
    };
    let Some(body) = rest.strip_suffix(']') else {
        return err(format!("colour: {tok}"));
    };
    let (kind, len) = match head {
        "cmyk" => (ColorKind::Cmyk, 4),
        "n" => (ColorKind::DeviceN, 6),
        "sepA" => (ColorKind::SepA, 1),
        "sepB" => (ColorKind::SepB, 1),
        "G" => (ColorKind::Gray, 1),
        _ => return err(format!("colour: {tok}")),
    };
    let raw: Vec<&str> = body.split_whitespace().collect();
    if raw.len() != len {
        return err(format!("colour: {tok}"));
    }
    let decimal = raw.iter().any(|x| x.contains('.'));
    let mut v = Vec::with_capacity(len);
    let mut cv = Vec::with_capacity(len);
    for x in &raw {
        if decimal {
            let f: f32 = x
                .parse()
                .map_err(|_| SceneError(format!("colour: {tok}")))?;
            if !(0.0..=1.0).contains(&f) {
                return err(format!("colour: {tok}"));
            }
            // A PDF number — as in gs: f64, then f32; a byte — c16 ≫ 8 (§19.4).
            let t = x.parse::<f64>().unwrap_or(0.0) as f32;
            let c = c16(kind, t);
            cv.push(c);
            v.push((c >> 8) as u8);
        } else {
            let b = x
                .parse::<u8>()
                .map_err(|_| SceneError(format!("colour: {tok}")))?;
            v.push(b);
            cv.push(c16(kind, byte_number(b)));
        }
    }
    let dec = decimal.then(|| raw.iter().map(|x| x.to_string()).collect());
    Ok(Color { kind, v, cv, dec })
}

fn parse_f32(tok: Option<&&str>) -> Result<f32, SceneError> {
    tok.and_then(|t| t.parse::<f32>().ok())
        .ok_or_else(|| SceneError("number".into()))
}

#[derive(Default)]
struct Raw {
    ca: Option<f32>,
    flags: Vec<String>,
    mode: Option<ModeName>,
    opm: Option<u8>,
    cs: Option<String>,
    tr: Option<String>,
    bc: Option<Vec<f32>>,
    isolated: Option<bool>,
}

fn parse_params(text: &str, allowed: &[&str]) -> Result<Raw, SceneError> {
    let toks: Vec<&str> = text.split_whitespace().collect();
    let mut r = Raw::default();
    let mut i = 0;
    while let Some(&t) = toks.get(i) {
        // `Luminosity` of a mask is the mask kind, of a fill and a group — the mode.
        let key = if MODES.contains(&t) && !(t == "Luminosity" && allowed.contains(&"Luminosity")) {
            r.mode = Some(ModeName(t.to_string()));
            "mode"
        } else {
            match t {
                "ca" => {
                    r.ca = Some(parse_f32(toks.get(i + 1))?);
                    i += 1;
                    "ca"
                }
                "OPM" => {
                    r.opm = Some(
                        toks.get(i + 1)
                            .and_then(|v| v.parse().ok())
                            .ok_or_else(|| SceneError("OPM".into()))?,
                    );
                    i += 1;
                    "OPM"
                }
                "CS" => {
                    r.cs = Some(
                        toks.get(i + 1)
                            .ok_or_else(|| SceneError("CS".into()))?
                            .to_string(),
                    );
                    i += 1;
                    "CS"
                }
                "TR" => {
                    r.tr = Some(
                        toks.get(i + 1)
                            .ok_or_else(|| SceneError("TR".into()))?
                            .to_string(),
                    );
                    i += 1;
                    "TR"
                }
                "BC" => {
                    let mut vals = Vec::new();
                    while let Some(v) = toks.get(i + 1).and_then(|v| v.parse::<f32>().ok()) {
                        vals.push(v);
                        i += 1;
                    }
                    r.bc = Some(vals);
                    "BC"
                }
                "I" => {
                    r.isolated = Some(true);
                    "I"
                }
                "¬I" | "!I" => {
                    r.isolated = Some(false);
                    "I"
                }
                "K" | "AIS" | "op" | "out" | "Alpha" | "Luminosity" | "Gfirst" => {
                    r.flags.push(t.to_string());
                    t
                }
                _ => return err(format!("parameter: {t}")),
            }
        };
        if !allowed.contains(&key) {
            return err(format!("parameter {t} is not allowed here"));
        }
        i += 1;
    }
    Ok(r)
}

impl Raw {
    fn has(&self, f: &str) -> bool {
        self.flags.iter().any(|x| x == f)
    }
}

/// The largest nesting of groups and masks in a scene record: parsing and the model are recursive,
/// deeper gives [`SceneError`], not a stack overflow. In §15 and `sweeps.tsv` — not deeper than 4.
///
pub const MAX_NESTING: usize = 256;

fn is_item(t: &str) -> bool {
    t.starts_with("f(") || t.starts_with("g[") || t.starts_with("s[") || t == "s0"
}

/// An element at depth `depth` (the number of enclosing groups and masks).
fn parse_item(text: &str, depth: usize) -> Result<Item, SceneError> {
    if text == "s0" {
        return Ok(Item::NoMask);
    }
    if let Some(inner) = text.strip_prefix("f(").and_then(|t| t.strip_suffix(')')) {
        let parts = split_top(inner, ',')?;
        let Some((first, rest)) = parts.split_first() else {
            return err("empty fill");
        };
        let color = parse_color(first)?;
        let r = parse_params(&rest.join(" "), &["ca", "AIS", "op", "OPM", "mode", "out"])?;
        return Ok(Item::Fill(
            color,
            FillParams {
                ca: r.ca,
                ais: r.has("AIS"),
                op: r.has("op"),
                opm: r.opm.unwrap_or(0),
                out: r.has("out"),
                mode: r.mode,
            },
        ));
    }
    let group = text.starts_with("g[");
    if let Some(inner) = text
        .strip_prefix(if group { "g[" } else { "s[" })
        .and_then(|t| t.strip_suffix(']'))
    {
        if depth >= MAX_NESTING {
            return err(format!("nesting of groups and masks exceeds {MAX_NESTING}"));
        }
        let mut parts = split_top(inner, ';')?;
        let ptext = match parts.last() {
            Some(last) if !is_item(last) => parts.pop().unwrap_or_default(),
            _ => String::new(),
        };
        let items = parts
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| parse_item(p, depth + 1))
            .collect::<Result<Vec<_>, _>>()?;
        if group {
            let r = parse_params(&ptext, &["I", "K", "ca", "AIS", "mode", "CS"])?;
            return Ok(Item::Group(
                items,
                GroupParams {
                    isolated: r.isolated.unwrap_or(false),
                    knockout: r.has("K"),
                    ca: r.ca,
                    ais: r.has("AIS"),
                    mode: r.mode,
                    cs: r.cs,
                },
            ));
        }
        let r = parse_params(&ptext, &["Alpha", "Luminosity", "BC", "TR", "out", "CS"])?;
        let tr = match r.tr.as_deref() {
            None => Transfer::None,
            Some("id") => Transfer::Identity,
            Some("x2") => Transfer::Square,
            Some("inv") => Transfer::Invert,
            Some(t) => return err(format!("TR {t}")),
        };
        return Ok(Item::Mask(
            items,
            MaskParams {
                alpha: r.has("Alpha"),
                out: r.has("out"),
                tr,
                bc: r.bc.unwrap_or_default(),
                cs: r.cs,
            },
        ));
    }
    err(format!("element: {text}"))
}

/// Parse a scene.
pub fn parse(text: &str) -> Result<Scene, SceneError> {
    let mut parts = split_top(text, ';')?;
    let mut page = None;
    if let Some(first) = parts.first()
        && let Some(body) = first
            .strip_prefix("page[")
            .and_then(|t| t.strip_suffix(']'))
    {
        let r = parse_params(body, &["K", "CS", "Gfirst"])?;
        page = Some(PageParams {
            knockout: r.has("K"),
            gfirst: r.has("Gfirst"),
            cs: r.cs,
        });
        parts.remove(0);
    }
    let items = parts
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| parse_item(p, 0))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Scene { page, items })
}

fn mode_of(name: &Option<ModeName>) -> Result<Mode, SceneError> {
    match name {
        None => Ok(Mode::Normal),
        Some(ModeName(n)) => Mode::from_name(n.as_bytes())
            .ok_or_else(|| SceneError(format!("mode {n} is not computed by the model"))),
    }
}

/// The `/TR` table (§8.4): `T[i] = ⌊255·f(f32(i/255)) + ½⌋`.
pub fn transfer_table(tr: Transfer) -> [u8; 256] {
    D8::transfer_table(&|x| transfer_fn(tr, x))
}

/// The `/TR` function of the notation.
pub fn transfer_fn(tr: Transfer, x: f32) -> f32 {
    match tr {
        Transfer::None | Transfer::Identity => x,
        Transfer::Square => x * x,
        Transfer::Invert => 1.0 - x,
    }
}

/// The gray backdrop GB from `/BC` (§8.2, PLRM formulas) in `f32`.
pub fn gray_backdrop(bc: &[f32]) -> Option<f32> {
    let c: Vec<f32> = bc.iter().map(|v| v.clamp(0.0, 1.0)).collect();
    let g = match c.as_slice() {
        [g] => *g,
        [r, g, b] => 0.3 * r + 0.59 * g + 0.11 * b,
        [c, m, y, k] => 1.0 - (0.3 * c + 0.59 * m + 0.11 * y + k),
        _ => return None,
    };
    Some(g.clamp(0.0, 1.0))
}

struct Eval<'r, D: Depth> {
    stack: Stack<D>,
    work: Work,
    rules: &'r Rules,
    spots: usize,
    /// An object with `op` has already been drawn on the page (after it `CompatibleOverprint`
    /// without `op` is drawn as Normal).
    op_seen: bool,
    /// `/AIS true` is in effect: `ExtGState` sets it before `Do` of a form, and pdfi inside a form
    /// with a group resets `ca`, `CA`, the mode and the mask, but not `AIS` — for nested objects
    /// and groups `ca` goes into the form.
    ///
    ais: bool,
}

const SAMPLE: Rect = Rect {
    x0: 0,
    y0: 0,
    x1: 2,
    y1: 1,
};
const OUT: Rect = Rect {
    x0: 1,
    y0: 0,
    x1: 2,
    y1: 1,
};

/// Colour values of depth `D`: bytes at 8 bits, c16 at 16.
fn values<D: Depth>(c: &Color) -> Vec<D::S> {
    c.cv.iter()
        .map(|&x| D::S::of(depth_value::<D>(x)))
        .collect()
}

/// c16 at depth `D`: as is at 16 bits, `cv ≫ 8` at 8 bits (§19.4).
fn depth_value<D: Depth>(cv: u16) -> i32 {
    i32::from(if D::SIXTEEN { cv } else { cv >> 8 })
}

impl<D: Depth> Eval<'_, D> {
    fn galpha(&self, opacity: f32, shape: f32) -> D::S {
        D::group_alpha(opacity, shape, self.rules)
    }

    /// Device values for the top buffer.
    fn device(&self, c: &Color) -> Result<Vec<D::S>, SceneError> {
        let gray = self.stack.top_layout().process == 1;
        let cv = values::<D>(c);
        if gray {
            return match c.kind {
                ColorKind::Gray => Ok(cv),
                _ => err("in a mask the model knows only gray G[v]"),
            };
        }
        let mut v = vec![D::S::default(); 4 + self.spots];
        match c.kind {
            ColorKind::Cmyk => v.iter_mut().zip(&cv).for_each(|(d, s)| *d = *s),
            ColorKind::DeviceN => v.iter_mut().zip(&cv).for_each(|(d, s)| *d = *s),
            ColorKind::SepA => {
                if let (Some(d), Some(s)) = (v.get_mut(4), cv.first()) {
                    *d = *s;
                }
            }
            ColorKind::SepB => {
                if let (Some(d), Some(s)) = (v.get_mut(5), cv.first()) {
                    *d = *s;
                }
            }
            ColorKind::Gray => {
                return err("gray outside a mask is not computed by the model (profile)");
            }
        }
        Ok(v)
    }

    /// Drawn channels. OPM 1 (ISO 32000-1 §8.6.7): a DeviceCMYK component is drawn if its number in
    /// the PDF is greater than 0 (as `ifpdf-color`), without the gs threshold (§19.12).
    fn drawn(&self, c: &Color, opm: u8) -> (Vec<bool>, bool) {
        let n = 4 + self.spots;
        let mut d = vec![false; n];
        let opm1 = c.kind == ColorKind::Cmyk && opm == 1 && self.stack.top_layout().process == 4;
        match c.kind {
            ColorKind::Cmyk => {
                for (i, x) in d.iter_mut().take(4).enumerate() {
                    *x = opm != 1 || positive(c, i);
                }
            }
            ColorKind::DeviceN => d.iter_mut().for_each(|x| *x = true),
            ColorKind::SepA => {
                if let Some(x) = d.get_mut(4) {
                    *x = true;
                }
            }
            ColorKind::SepB => {
                if let Some(x) = d.get_mut(5) {
                    *x = true;
                }
            }
            ColorKind::Gray => d.iter_mut().take(4).for_each(|x| *x = true),
        }
        (d, opm1)
    }

    fn run(&mut self, items: &[Item], mask: &mut Option<Mask<D>>) -> Result<(), SceneError> {
        for it in items {
            match it {
                Item::Fill(c, p) => {
                    let drawn = self.fill(c, p, mask.as_ref())?;
                    if drawn && let Some(m) = mask.take() {
                        // Each element is in its own `q … Q`: a mask built inside `q` is lost after
                        // `Q`.
                        m.release(&mut self.work);
                    }
                }
                Item::Group(inner, p) => {
                    let ca = p.ca.unwrap_or(1.0);
                    let ais = p.ais || self.ais;
                    let (op, sh) = if ais { (1.0, ca) } else { (ca, 1.0) };
                    let mode = mode_of(&p.mode)?;
                    if let Some(cs) = &p.cs
                        && cs != "/DeviceCMYK"
                    {
                        return err(format!("group CS {cs} needs colour conversion"));
                    }
                    let params = Params {
                        isolated: p.isolated,
                        knockout: p.knockout,
                        alpha: self.galpha(op, sh),
                        mode,
                    };
                    self.stack
                        .push_group(SAMPLE, params, None, &mut self.work)?;
                    let mut inner_mask = None;
                    let outer_ais = std::mem::replace(&mut self.ais, ais);
                    let ran = self.run(inner, &mut inner_mask);
                    self.ais = outer_ais;
                    ran?;
                    if let Some(m) = inner_mask {
                        m.release(&mut self.work);
                    }
                    self.stack.pop_group(mask.as_ref(), None, &mut self.work)?;
                    if let Some(m) = mask.take() {
                        m.release(&mut self.work);
                    }
                }
                Item::Mask(inner, p) => {
                    let gb = if p.alpha || p.bc.is_empty() {
                        None
                    } else {
                        gray_backdrop(&p.bc)
                    };
                    self.stack
                        .push_mask(if p.out { OUT } else { SAMPLE }, gb, &mut self.work)?;
                    let mut inner_mask = None;
                    self.run(inner, &mut inner_mask)?;
                    if let Some(m) = inner_mask {
                        m.release(&mut self.work);
                    }
                    let tr = p.tr;
                    let table = D::transfer_table(&|x| transfer_fn(tr, x));
                    let built = self.stack.pop_mask(p.alpha, &table, &mut self.work)?;
                    if let Some(old) = mask.replace(built) {
                        old.release(&mut self.work);
                    }
                }
                Item::NoMask => {
                    if let Some(old) = mask.take() {
                        old.release(&mut self.work);
                    }
                    self.stack.mask_state(false);
                }
            }
        }
        Ok(())
    }

    /// Fill; `false` — the object is not drawn.
    fn fill(
        &mut self,
        c: &Color,
        p: &FillParams,
        mask: Option<&Mask<D>>,
    ) -> Result<bool, SceneError> {
        let ca = p.ca.unwrap_or(1.0);
        let (opacity, shape) = if p.ais || self.ais {
            (1.0, ca)
        } else {
            (ca, 1.0)
        };
        let mut mode = mode_of(&p.mode)?;
        // `/BM /CompatibleOverprint` without `op`: the set of drawn channels is empty — the object
        // is not drawn (§14, Q3) until an object with `op` has been drawn on the page; after that —
        // as Normal.
        if mode == Mode::CompatibleOverprint && !p.op {
            if !self.op_seen {
                return Ok(false);
            }
            mode = Mode::Normal;
        }
        if p.op {
            self.op_seen = true;
        }
        let ink = self.device(c)?;
        let (x0, x1) = if p.out { (1, 2) } else { (0, 2) };
        let frame = Rect::new(x0, 0, x1, 1);
        let drawn = if p.op && self.stack.top_layout().process != 1 {
            Some(self.drawn(c, p.opm))
        } else {
            None
        };
        if let Some((d, _)) = &drawn
            && !d.iter().any(|&x| x)
        {
            return Ok(false);
        }
        let ov = drawn.as_ref().map(|(d, opm1)| Drawn {
            flat: true,
            channels: d,
            opm1: *opm1,
        });
        let inner_mode = if ov.is_some() {
            Mode::CompatibleOverprint
        } else {
            mode
        };
        if mask.is_some() || (ov.is_some() && mode != Mode::Normal && self.rules.overprint_group) {
            let isolated = mask.is_some() && mode != Mode::Normal;
            let params = Params {
                isolated,
                knockout: false,
                alpha: self.galpha(opacity, shape),
                mode,
            };
            self.stack.push_group(frame, params, None, &mut self.work)?;
            let src = Source {
                ink: Ink::Const(&ink),
                alpha: D::S::MAX,
                shape: D::S::MAX,
                mode: inner_mode,
                overprint: ov,
            };
            self.stack.mark(0, x0, x1, &src, &mut self.work)?;
            self.stack.pop_group(mask, None, &mut self.work)?;
            return Ok(true);
        }
        let src = Source {
            ink: Ink::Const(&ink),
            alpha: D::object_alpha(opacity, shape),
            shape: D::object_alpha(1.0, shape),
            mode: inner_mode,
            overprint: ov,
        };
        self.stack.mark(0, x0, x1, &src, &mut self.work)?;
        Ok(true)
    }
}

/// The scene model: the colourant of the sample pixel by plates C, M, Y, K (and SpotA, SpotB if the
/// scene has spot colourants).
pub fn model(scene: &Scene, rules: &Rules) -> Result<Vec<u8>, SceneError> {
    Ok(model_work(scene, rules)?.0)
}

/// The same and the work count.
pub fn model_work(scene: &Scene, rules: &Rules) -> Result<(Vec<u8>, Work), SceneError> {
    model_depth::<D8>(scene, rules)
}

/// The scene model at 16 bits (`psdcmyk16`, §19): colourant 0…65535.
pub fn model16(scene: &Scene, rules: &Rules) -> Result<Vec<u16>, SceneError> {
    Ok(model_depth::<D16>(scene, rules)?.0)
}

/// The scene model of bit depth `D` and the work count (including the 16-bit gs errors).
pub fn model_depth<D: Depth>(
    scene: &Scene,
    rules: &Rules,
) -> Result<(Vec<D::S>, Work), SceneError> {
    let spots = if scene.uses_spots() { 2 } else { 0 };
    let mut work = Work::new(u64::MAX, u64::MAX);
    let page_group = match &scene.page {
        Some(pg) => {
            if let Some(cs) = &pg.cs
                && cs != "/DeviceCMYK"
            {
                return err(format!("page group CS {cs} needs colour conversion"));
            }
            let group = pg.knockout || pg.cs.is_some() || !pg.gfirst;
            group.then_some(PageGroup {
                knockout: pg.knockout,
                process: 4,
            })
        }
        None => None,
    };
    let page = Rect::new(0, 0, 3, 1);
    let layout = Layout { process: 4, spots };
    let stack = Stack::<D>::with_depth(page, layout, page_group, *rules, &mut work)?;
    let mut ev = Eval {
        stack,
        work,
        rules,
        spots,
        op_seen: false,
        ais: false,
    };
    // The first operation of the page is outside the tiles (pixel 2).
    let white = vec![D::S::default(); 4 + spots];
    let corner = Rect::new(2, 0, 3, 1);
    let first = Source {
        ink: Ink::Const(&white),
        alpha: D::S::MAX,
        shape: D::S::MAX,
        mode: Mode::Normal,
        overprint: None,
    };
    if scene.page.as_ref().is_some_and(|p| p.gfirst) {
        let p = Params {
            isolated: true,
            knockout: false,
            alpha: D::S::MAX,
            mode: Mode::Normal,
        };
        ev.stack.push_group(corner, p, None, &mut ev.work)?;
        ev.stack.mark(0, 2, 3, &first, &mut ev.work)?;
        ev.stack.pop_group(None, None, &mut ev.work)?;
    } else {
        ev.stack.mark(0, 2, 3, &first, &mut ev.work)?;
    }
    let mut mask = None;
    ev.run(&scene.items, &mut mask)?;
    if let Some(m) = mask {
        m.release(&mut ev.work);
    }
    let Eval {
        stack, mut work, ..
    } = ev;
    let planes = stack.finish(None, &mut work)?;
    Ok((
        planes
            .iter()
            .map(|p| p.first().copied().unwrap_or_default())
            .collect(),
        work,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A byte b written in the PDF as `num(b/255)` gives, by paths K and T, c16 with `cv ≫ 8 = b`:
    /// the 8-bit model (the byte as is) and the reduction of a 16-bit input coincide (§19.4).
    ///
    #[test]
    fn byte_is_cv_shifted() {
        for b in 0..=255u8 {
            let t = byte_number(b);
            assert_eq!(path_k16(t) >> 8, u16::from(b), "K {b}");
            assert_eq!(path_t16(t) >> 8, u16::from(b), "T {b}");
        }
    }

    /// OPM 1 threshold: per ISO 32000-1 §8.6.7 with OPM 1 a DeviceCMYK component equal to 0 does
    /// not change the backdrop, a non-zero one is drawn. C 0.001 (f64: 0.001·65535 ≈ 66) over C +
    /// M with `op` is drawn, M stays; gs at 16 bits does not draw it (threshold 0.5/255, §19.12).
    ///
    #[test]
    fn opm1_faint_component_is_drawn() {
        let sc = parse("f(cmyk[255 255 0 0]); f(cmyk[0.001 0 0 0], op, OPM 1)").expect("scene");
        let v = model16(&sc, &Rules::ENGINE).expect("model");
        let iso = 0.001 * 65535.0;
        assert!(
            (f64::from(v[0]) - iso).abs() <= 2.0,
            "C {} against {iso}",
            v[0]
        );
        assert_eq!(v[1], 65535, "M is not drawn");
    }
}
