//! Black text and vector (T7–T12): `BlackPaint` is a `run` step before colour conversion. The class
//! is by interpreter events (T7, measurement §1), the value is the Lab of the colour through the
//! source profile by a Relative link with BPC (T8), the write is by overprint and the scope's
//! `/Default*` (T9), the edit is by insertions before painting and a return of the previous colour
//! before the next operator that needs it (T10). The stream is not rebuilt: only insertions by
//! span, the rest is byte for byte (principle 1).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_color::link::{Link, Space};
use ifpdf_color::{Intent, Profiles, quant, transform_api};
use ifpdf_content::edit::{OpTarget, each_operator, resolve_dict};
use ifpdf_content::{
    Color, ColorSpace, Flow, Lookup, Operator, Paint, PaintKind, Pos, Scope, Sink, Span, Src,
    StreamRef,
};
use ifpdf_model::{Category, Document, ObjId, Object, Resources};

use crate::Limits;
use crate::error::{Error, code};
use crate::pass::{
    Edit, Pass, Place, PosKey, ResDict, ResEntry, SetKey, Whole, Wholes, Written, decoded,
    place_of, same_profile,
};
use crate::plan::Model;

/// Black text and vector (`-dBlackText`, `-dBlackVector`; T7–T9). Without `Default`:
/// the thresholds are mandatory fields, the gs values (90, 3) are set by the gs mode of the CLI
/// (T14).
#[derive(Clone, Debug)]
pub struct BlackPaint {
    /// Text (showing glyphs with a font that is not Type 3).
    pub text: bool,
    /// Paths: fill and stroke.
    pub vector: bool,
    /// Threshold L\*: a colour with L\* ≥ the threshold and max(|a\*|, |b\*|) ≤ `threshold_c` is
    /// white.
    pub threshold_l: f64,
    pub threshold_c: f64,
    /// Device colour profiles for the Lab thresholds; the output one is the P of the T9 entry, if
    /// `Plan` has no
    /// conversion.
    pub sources: Arc<Profiles>,
}

impl BlackPaint {
    /// Thresholds — any finite number (§6; decision 6), otherwise `transform.black_threshold`.
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.threshold_l.is_finite() && self.threshold_c.is_finite() {
            return Ok(());
        }
        Err(Error::new(
            code::BLACK_THRESHOLD,
            format!(
                "black thresholds must be finite numbers, got L {} C {}",
                self.threshold_l, self.threshold_c
            ),
        ))
    }
}

/// Result of the step (`Report::black`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlackReport {
    /// Text paint operations: (black, white).
    pub text: (usize, usize),
    /// Path paint operations: (black, white).
    pub vector: (usize, usize),
    /// Edited streams.
    pub streams: usize,
    /// Bytes inserted.
    pub inserted_bytes: usize,
}

/// The result of a threshold (T8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shade {
    Black,
    White,
}

/// T8: white is L\* ≥ `l` and max(|a\*|, |b\*|) ≤ `c` (a square centred on the CIELAB neutral,
/// ISO 13655 §5.3.2), otherwise black.
pub(crate) fn shade(lab: [f64; 3], l: f64, c: f64) -> Shade {
    let [lightness, a, b] = lab;
    if lightness >= l && a.abs().max(b.abs()) <= c {
        Shade::White
    } else {
        Shade::Black
    }
}

/// The key of a link in Lab.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LinkKey {
    Gray,
    Rgb,
    Cmyk,
    Icc(ObjId),
    Cal(Vec<u8>),
}

/// Links source → Lab D50, Relative, BPC (T8); `None` — the profile is not read.
#[derive(Default)]
struct Labs {
    links: BTreeMap<LinkKey, Option<Link>>,
}

impl Labs {
    fn link(&mut self, key: LinkKey, bytes: impl FnOnce() -> Option<Vec<u8>>) -> Option<&Link> {
        self.links
            .entry(key)
            .or_insert_with(|| {
                let bytes: Arc<[u8]> = bytes()?.into();
                let space = Space::from_bytes(bytes).ok()?;
                Link::new(&space, &Space::lab(), Intent::RelativeColorimetric).ok()
            })
            .as_ref()
    }
}

/// The source profile bytes — only at the first link of a key.
type ProfileBytes<'a> = Box<dyn FnOnce() -> Option<Vec<u8>> + 'a>;

/// The Lab D50 of a colour (T8): Device — the `sources` profiles, ICCBased — its own profile, Cal —
/// a profile by the parameters, as in the render, Lab — the values as is. `None` — not the class or
/// the profile is not read (the object is not touched).
fn lab_of(
    doc: &Document,
    sources: &Profiles,
    labs: &mut Labs,
    space: &ColorSpace,
    components: &[f64],
) -> Option<[f64; 3]> {
    let (key, bytes): (LinkKey, ProfileBytes<'_>) = match space {
        ColorSpace::DeviceGray => (
            LinkKey::Gray,
            Box::new(|| Some(transform_api::gray(sources).to_vec())),
        ),
        ColorSpace::DeviceRGB => (
            LinkKey::Rgb,
            Box::new(|| Some(transform_api::rgb(sources).to_vec())),
        ),
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => (
            LinkKey::Cmyk,
            Box::new(|| Some(transform_api::cmyk(sources).to_vec())),
        ),
        ColorSpace::Lab(_) => {
            return match components {
                [l, a, b] => Some([*l, *a, *b]),
                _ => None,
            };
        }
        ColorSpace::CalGray(src) | ColorSpace::CalRGB(src) => {
            let rgb = matches!(space, ColorSpace::CalRGB(_));
            let bytes = cal_bytes(doc, src, rgb)?;
            (LinkKey::Cal(bytes.clone()), Box::new(move || Some(bytes)))
        }
        ColorSpace::IccBased {
            n: 1 | 3 | 4,
            profile,
            ..
        } => {
            let id = profile.value()?.id()?;
            (LinkKey::Icc(id), Box::new(move || decoded(doc, id)))
        }
        _ => return None,
    };
    let link = labs.link(key, bytes)?;
    if link.channels() != (components.len(), 3) {
        return None;
    }
    let input: Vec<u16> = components.iter().map(|c| quant::unit(*c as f32)).collect();
    let mut out = [0u16; 3];
    link.apply(&input, &mut out).ok()?;
    let [l, a, b] = out.map(f64::from);
    // Lab v4 16 bit (ICC.1:2022 §6.3.4.2, Table 12): L\* = v·100/65535, a\*, b\* = v·255/65535 −
    // 128.
    Some([
        l * 100.0 / 65535.0,
        a * 255.0 / 65535.0 - 128.0,
        b * 255.0 / 65535.0 - 128.0,
    ])
}

fn number(object: &Object) -> Option<f32> {
    match object {
        Object::Int(i) => Some(*i as f32),
        Object::Real(r) => Some(r.value() as f32),
        _ => None,
    }
}

/// A CalGray or CalRGB profile by the dictionary parameters, as in the render (`transform_api`);
/// without `/WhitePoint` or with wrong arrays — `None` (the render does not paint such). `src` of a
/// Cal is the parameter dictionary (the second element of the space array), not an array, both on
/// the called path (`ifpdf-content`) and in streams without calls (`space_of`).
fn cal_bytes(doc: &Document, src: &Src, rgb: bool) -> Option<Vec<u8>> {
    let dict = resolve_dict(doc, src.object()?).ok()??;
    let numbers = |key: &[u8]| -> Option<Option<Vec<f32>>> {
        let Some(value) = dict.get(key) else {
            return Some(None);
        };
        let value = ifpdf_content::edit::resolve(doc, value).ok()??;
        match value {
            Object::Array(items) => items.iter().map(number).collect::<Option<_>>().map(Some),
            other => number(&other).map(|n| Some(vec![n])),
        }
    };
    let three = |v: Vec<f32>| <[f32; 3]>::try_from(v).ok();
    let white = three(numbers(b"WhitePoint")??)?;
    let black = match numbers(b"BlackPoint")? {
        Some(v) => three(v)?,
        None => [0.0; 3],
    };
    let (gamma, matrix) = if rgb {
        let gamma = numbers(b"Gamma")?.unwrap_or_else(|| vec![1.0; 3]);
        if gamma.len() != 3 {
            return None;
        }
        let matrix = match numbers(b"Matrix")? {
            Some(m) => <[f32; 9]>::try_from(m).ok()?,
            None => [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        };
        (gamma, Some(matrix))
    } else {
        let gamma = numbers(b"Gamma")?.unwrap_or_else(|| vec![1.0]);
        (gamma.into_iter().take(1).collect(), None)
    };
    Some(transform_api::cal_profile_bytes(
        white, black, &gamma, matrix,
    ))
}

/// The class space (T7): Device, ICCBased N = 1, 3, 4, Cal, Lab (after the `/Default*`
/// substitution). Indexed, Separation, DeviceN, Pattern — no.
fn class_space(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::DeviceGray
        | ColorSpace::DeviceRGB
        | ColorSpace::DeviceCMYK
        | ColorSpace::CalGray(_)
        | ColorSpace::CalRGB(_)
        | ColorSpace::CalCMYK(_)
        | ColorSpace::Lab(_) => true,
        ColorSpace::IccBased { n, .. } => matches!(n, 1 | 3 | 4),
        _ => false,
    }
}

/// Return of the colour (T10): copies of the stream's operators or a synthesis of a Device operator
/// for the caller's colour; the bytes — after the pass (with conversion — its write).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Restore {
    /// The span of operators (`cs`/`CS` and the value operator) in order.
    Copy(Vec<SetKey>),
    /// The caller's colour in a Device space: the operands of the operator `from` (or the numbers
    /// of the initial colour) and the channel's operator `g`/`rg`/`k`.
    Synth {
        from: Option<SetKey>,
        numbers: String,
        op: &'static str,
    },
}

/// A series of paintings of the class with one result without a change of the source colour (T10).
#[derive(Clone)]
struct Series {
    /// The `q` level of the frame at the start of the series: a `Q` below it removes both the edit
    /// and the need for a return.
    depth: usize,
    source: Option<Span>,
    components: Arc<[f64]>,
    space: Arc<ColorSpace>,
    bytes: Vec<u8>,
    stream: StreamRef,
    /// The `cs`/`CS` of the current colour in this frame (by the state with `q`/`Q`).
    cs: Option<Span>,
}

/// An execution frame: the stream (a page — all parts of `/Contents`), the `q` level, series per
/// channel (0 — fill, 1 — stroke), the frame's `cs`/`CS` by space; at `q` both `cs`/`CS` and series
/// are saved: the series' inserted colour after `Q` is in effect again (T10).
struct Frame {
    act: bool,
    depth: usize,
    series: [Option<Series>; 2],
    /// The `cs`/`CS` of the current colour per channel (`None` — the colour is set by `g`/`rg`/`k`
    /// or inherited) and their copies per `q` level.
    cs: [Option<Span>; 2],
    saved: Vec<Saved>,
    /// A path is under construction: an inline image here is executed inside it.
    path: bool,
}

/// The frame state at `q`: `cs`/`CS` and series per channel.
type Saved = ([Option<Span>; 2], [Option<Series>; 2]);

impl Frame {
    fn new(act: bool) -> Frame {
        Frame {
            act,
            depth: 0,
            series: [None, None],
            cs: [None, None],
            saved: Vec::new(),
            path: false,
        }
    }
}

/// The painting colour for a step: the space, components and the setting operator — from an
/// interpreter event or from the lexical account of a stream without calls.
#[derive(Clone, Copy)]
struct Ink<'a> {
    space: &'a Arc<ColorSpace>,
    components: &'a Arc<[f64]>,
    set_by: Option<Span>,
}

impl<'a> Ink<'a> {
    fn of(color: &'a Color<'_>) -> Ink<'a> {
        Ink {
            space: &color.space,
            components: &color.components,
            set_by: color.set_by,
        }
    }
}

/// A colour of the lexical account (T11): a space outside the class — `Pattern` without a base.
#[derive(Clone)]
struct Owned {
    space: Arc<ColorSpace>,
    components: Arc<[f64]>,
    set_by: Option<Span>,
}

impl Owned {
    fn of(color: &Color<'_>) -> Owned {
        Owned {
            space: color.space.clone(),
            components: color.components.clone(),
            set_by: color.set_by,
        }
    }
}

/// The state of the lexical account of a stream without calls (T11): colours, overprint (`OP`/`op`,
/// `OPM 1`), `Tr` and a Type 3 font. The initial one is §8.4.1: DeviceGray 0, no overprint, `Tr` 0.
#[derive(Clone)]
struct Lex {
    fill: Owned,
    stroke: Owned,
    op_fill: bool,
    op_stroke: bool,
    opm: bool,
    tr: u8,
    type3: bool,
}

impl Lex {
    fn ink(&mut self, name: &[u8]) -> &mut Owned {
        if name.first().is_some_and(u8::is_ascii_uppercase) {
            &mut self.stroke
        } else {
            &mut self.fill
        }
    }
}

/// A form under `Do` that the interpreter did not enter (a `/BBox` of no width or height, a cycle, a limit):
/// it is traversed lexically with the caller's state.
#[derive(Clone)]
struct Called {
    form: ObjId,
    page: usize,
    lex: Lex,
}

/// The key of repeats of hidden forms: the form, the page, the colour operators, the components,
/// the flags.
type CalledKey = (
    ObjId,
    usize,
    [Option<Span>; 2],
    Vec<u64>,
    [bool; 3],
    u8,
    bool,
);

impl Called {
    fn key(&self) -> CalledKey {
        let l = &self.lex;
        let bits = l
            .fill
            .components
            .iter()
            .chain(l.stroke.components.iter())
            .map(|c| c.to_bits())
            .chain([
                u64::from(class_space(&l.fill.space)),
                u64::from(class_space(&l.stroke.space)),
            ])
            .collect();
        (
            self.form,
            self.page,
            [l.fill.set_by, l.stroke.set_by],
            bits,
            [l.op_fill, l.op_stroke, l.opm],
            l.tr,
            l.type3,
        )
    }
}

/// Insertion slots in one place: returns before new colours.
const RESTORE: [u8; 2] = [0, 1];
const SET: [u8; 2] = [2, 3];

/// What the step collected: insertions per call and refusals.
#[derive(Default)]
pub(crate) struct Collected {
    /// (place, slot) → insertions per call; `None` — a call where the painting is outside the
    /// class.
    sets: BTreeMap<(PosKey, u8), BTreeSet<Option<Vec<u8>>>>,
    restores: BTreeMap<(PosKey, u8), BTreeSet<Restore>>,
    /// Refusals `transform.context`: kind → places.
    pub refusals: BTreeMap<String, BTreeSet<String>>,
    pub report: BlackReport,
    pub work: u64,
    /// `/Default*` entries of the target's Device space above a write in that space: converted
    /// uses for the pass.
    pub defaults: BTreeMap<ResEntry, ifpdf_model::Value>,
}

impl Collected {
    fn refuse(&mut self, kind: &str, place: String) {
        self.refusals
            .entry(kind.to_string())
            .or_default()
            .insert(place);
    }
}

/// The `BlackPaint` step sink.
pub(crate) struct Black<'d> {
    doc: &'d Document,
    options: &'d BlackPaint,
    /// The target model: the space of a write.
    model: Model,
    /// The P of a T9 write.
    p: Arc<[u8]>,
    labs: Labs,
    same_p: BTreeMap<ObjId, bool>,
    frames: Vec<Frame>,
    /// Unpacked streams of the page for the name of the operator that is the source of a return:
    /// without a cache each return unpacked the stream again — the time is quadratic in the number
    /// of returns.
    decoded: BTreeMap<ObjId, Option<Vec<u8>>>,
    work_limit: u64,
    /// DeviceGray, DeviceRGB, DeviceCMYK and 'outside the class' of the lexical account (one `Arc`
    /// per step: series compare the space by pointer).
    device: [Arc<ColorSpace>; 4],
    /// Forms that the interpreter entered (not streams without calls).
    entered: BTreeSet<ObjId>,
    /// The walk enters the forms that a stream without calls only names.
    named: bool,
    /// The page number of the pass (by `start`).
    page: usize,
    /// The form of the last `XObject` lookup in the current frame.
    pending_form: Option<ObjId>,
    /// The form after `Do`: 'not entered' — if the next event was not an entry into it.
    after_do: Option<Called>,
    hidden: Vec<Called>,
    hidden_keys: BTreeSet<CalledKey>,
    /// Traversals with an initial state: the stream and the holder of the page resources.
    walked: BTreeSet<(ObjId, Option<ObjId>)>,
    pub stopped: bool,
    pub out: Collected,
}

impl<'d> Black<'d> {
    pub(crate) fn new(
        doc: &'d Document,
        options: &'d BlackPaint,
        model: Model,
        p: Arc<[u8]>,
        work_limit: u64,
    ) -> Black<'d> {
        Black {
            doc,
            options,
            model,
            p,
            labs: Labs::default(),
            same_p: BTreeMap::new(),
            frames: Vec::new(),
            decoded: BTreeMap::new(),
            work_limit,
            device: [
                Arc::new(ColorSpace::DeviceGray),
                Arc::new(ColorSpace::DeviceRGB),
                Arc::new(ColorSpace::DeviceCMYK),
                Arc::new(ColorSpace::Pattern { base: None }),
            ],
            entered: BTreeSet::new(),
            named: true,
            page: 0,
            pending_form: None,
            after_do: None,
            hidden: Vec::new(),
            hidden_keys: BTreeSet::new(),
            walked: BTreeSet::new(),
            stopped: false,
            out: Collected::default(),
        }
    }

    /// The page start.
    pub(crate) fn start(&mut self) {
        self.settle();
        self.page += 1;
        self.pending_form = None;
        self.frames.clear();
        self.decoded.clear();
        self.frames.push(Frame::new(true));
    }

    fn tick(&mut self) -> Flow {
        self.out.work += 1;
        if self.out.work > self.work_limit {
            self.stopped = true;
            return Flow::Stop;
        }
        Flow::Continue
    }

    fn icc_is_p(&mut self, profile: &Src) -> bool {
        let Some(id) = profile.value().and_then(|v| v.id()) else {
            return false;
        };
        if let Some(same) = self.same_p.get(&id) {
            return *same;
        }
        let same = decoded(self.doc, id).is_some_and(|bytes| same_profile(&bytes, &self.p));
        self.same_p.insert(id, same);
        same
    }

    /// The scope's `/DefaultCMYK` is not P (T9): DeviceCMYK goes there through a link.
    fn default_cmyk_not_p(&mut self, resources: Option<&Resources<'_>>) -> bool {
        let Some(value) = resources.and_then(|r| lookup(r, b"DefaultCMYK")) else {
            return false;
        };
        let Some(object) = value
            .object()
            .and_then(|o| ifpdf_content::edit::resolve(self.doc, o).ok().flatten())
        else {
            return true;
        };
        let id = match &object {
            Object::Array(items)
                if items.first().and_then(Object::as_name) == Some(b"ICCBased") =>
            {
                items.get(1).and_then(Object::as_ref_id)
            }
            _ => None,
        };
        let Some(id) = id else {
            return true;
        };
        if let Some(same) = self.same_p.get(&id) {
            return !*same;
        }
        let same = decoded(self.doc, id).is_some_and(|bytes| same_profile(&bytes, &self.p));
        self.same_p.insert(id, same);
        !same
    }

    /// A write of black or white (T9); `Err` — a `transform.context` kind of refusal.
    ///
    /// Gray target: DeviceGray. RGB target: DeviceGray, under a `/DefaultGray` in scope DeviceRGB.
    /// The DeviceCMYK form for overprint is the CMYK target's alone: `/OPM` speaks of DeviceCMYK
    /// (ISO 32000-2 §8.6.7). A write in the target's own Device space is a use of the scope's
    /// `/Default*` of that space (§8.6.5.6), noted in [`Collected::defaults`].
    fn write(
        &mut self,
        shade: Shade,
        fill: bool,
        space: &ColorSpace,
        overprint: bool,
        resources: Option<&Resources<'_>>,
    ) -> Result<Vec<u8>, &'static str> {
        let gray_default = resources.is_some_and(|r| lookup(r, b"DefaultGray").is_some());
        match self.model {
            Model::Gray => {
                self.uses_default(resources);
                return Ok(gray_bytes(shade, fill));
            }
            Model::Rgb if gray_default => {
                self.uses_default(resources);
                return Ok(rgb_bytes(shade, fill));
            }
            Model::Rgb => return Ok(gray_bytes(shade, fill)),
            Model::Cmyk => {}
        }
        let device_cmyk = match space {
            ColorSpace::DeviceCMYK => true,
            ColorSpace::IccBased { n: 4, profile, .. } => self.icc_is_p(profile),
            _ => false,
        };
        let cmyk = (overprint && device_cmyk) || gray_default;
        if !cmyk {
            return Ok(gray_bytes(shade, fill));
        }
        if self.default_cmyk_not_p(resources) {
            return Err("/DefaultCMYK other than destination where black is written as DeviceCMYK");
        }
        if !device_cmyk && overprint {
            return Err("/DefaultGray under overprint mode 1 with a source other than DeviceCMYK");
        }
        Ok(cmyk_bytes(shade, fill))
    }

    /// The scope's `/Default*` entry of the target's Device space, if there is one, is used.
    fn uses_default(&mut self, resources: Option<&Resources<'_>>) {
        let name = self.model.default_name();
        if let Some(resources) = resources
            && let Some(dict) = ResDict::of(resources)
            && let Some(value) = lookup(resources, name)
        {
            self.out
                .defaults
                .insert((dict, ifpdf_model::Name::new(name)), value);
        }
    }

    /// Painting by the channel `ch` (0 — fill, 1 — stroke), the insertion is at `at`; `overprint` —
    /// the channel's overprint at `OPM 1`. `true` — a painting of the class (the conversion does
    /// not see it).
    #[allow(clippy::too_many_arguments)]
    fn used(
        &mut self,
        ch: usize,
        text: bool,
        enabled: bool,
        color: Ink<'_>,
        overprint: bool,
        resources: Option<&Resources<'_>>,
        at: Span,
    ) -> bool {
        let fill = ch == 0;
        let lab = if enabled && class_space(color.space) {
            lab_of(
                self.doc,
                &self.options.sources,
                &mut self.labs,
                color.space,
                color.components,
            )
        } else {
            None
        };
        let Some(lab) = lab else {
            // Outside the class: the previous colour is needed.
            self.close(ch, at.from);
            self.record_set(at.from, ch, None);
            return false;
        };
        let shade = shade(lab, self.options.threshold_l, self.options.threshold_c);
        let bytes = match self.write(shade, fill, color.space, overprint, resources) {
            Ok(bytes) => bytes,
            Err(kind) => {
                self.out.refuse(kind, place_of(&at));
                self.close(ch, at.from);
                self.record_set(at.from, ch, None);
                return false;
            }
        };
        let counts = if text {
            &mut self.out.report.text
        } else {
            &mut self.out.report.vector
        };
        match shade {
            Shade::Black => counts.0 += 1,
            Shade::White => counts.1 += 1,
        }
        let Some(frame) = self.frames.last_mut() else {
            return false;
        };
        let depth = frame.depth;
        let same = frame
            .series
            .get(ch)
            .and_then(Option::as_ref)
            .is_some_and(|s| {
                s.source == color.set_by
                    && s.components == *color.components
                    && Arc::ptr_eq(&s.space, color.space)
                    && s.bytes == bytes
            });
        if same {
            return true;
        }
        self.close(ch, at.from);
        self.record_set(at.from, ch, Some(bytes.clone()));
        if let Some(frame) = self.frames.last_mut() {
            let cs = frame.cs.get(ch).copied().flatten();
            let Some(slot) = frame.series.get_mut(ch) else {
                return true;
            };
            *slot = Some(Series {
                cs,
                depth,
                source: color.set_by,
                components: color.components.clone(),
                space: color.space.clone(),
                bytes,
                stream: at.from.stream,
            });
        }
        true
    }

    fn record_set(&mut self, at: Pos, ch: usize, bytes: Option<Vec<u8>>) {
        let Some(slot) = SET.get(ch) else {
            return;
        };
        self.out
            .sets
            .entry((PosKey(at), *slot))
            .or_default()
            .insert(bytes);
    }

    /// A channel's series ends before an operator that needs the previous colour: the return is at
    /// `at`.
    fn close(&mut self, ch: usize, at: Pos) {
        let Some(series) = self
            .frames
            .last_mut()
            .and_then(|frame| frame.series.get_mut(ch))
            .and_then(Option::take)
        else {
            return;
        };
        match self.restore(&series, ch) {
            Ok(restore) => {
                if let Some(slot) = RESTORE.get(ch) {
                    self.out
                        .restores
                        .entry((PosKey(at), *slot))
                        .or_default()
                        .insert(restore);
                }
            }
            Err(kind) => {
                let place = series
                    .source
                    .map_or_else(|| format!("stream at {at:?}"), |s| place_of(&s));
                self.out.refuse(kind, place);
            }
        }
    }

    /// A stencil or a form inside path construction: the new colour of a fill is written at the
    /// start of the path, so the stencil, or what the form paints with its caller's colour, would
    /// take it too; the run is refused, whether or not a series is open and however the path ends.
    ///
    fn painted_in_path(&mut self, at: Span) {
        if self.options.vector {
            self.out
                .refuse("stencil or form inside a path", place_of(&at));
        }
    }

    /// What to return the series' colour with (T10).
    fn restore(&mut self, series: &Series, ch: usize) -> Result<Restore, &'static str> {
        let fill = ch == 0;
        let device_op = |space: &ColorSpace| -> Option<&'static str> {
            Some(match (space, fill) {
                (ColorSpace::DeviceGray, true) => "g",
                (ColorSpace::DeviceGray, false) => "G",
                (ColorSpace::DeviceRGB, true) => "rg",
                (ColorSpace::DeviceRGB, false) => "RG",
                (ColorSpace::DeviceCMYK, true) => "k",
                (ColorSpace::DeviceCMYK, false) => "K",
                _ => return None,
            })
        };
        let Some(source) = series.source else {
            // The initial colour of a stream without a setting: a synthesis by numbers.
            let op = device_op(&series.space).ok_or("initial color in a named space")?;
            return Ok(Restore::Synth {
                from: None,
                numbers: numbers_text(&series.components),
                op,
            });
        };
        let here = same_stream(source.from.stream, series.stream)
            && source.from.stream == source.to.stream;
        let name = self.op_name(&source).ok_or("color operator not readable")?;
        if here {
            return match name.as_slice() {
                b"g" | b"rg" | b"k" | b"G" | b"RG" | b"K" | b"cs" | b"CS" => {
                    Ok(Restore::Copy(vec![SetKey(source)]))
                }
                _ => {
                    if let Some(cs) = series.cs {
                        return Ok(Restore::Copy(vec![SetKey(cs), SetKey(source)]));
                    }
                    // The space is set by the caller: Device — a synthesis with the numbers of
                    // `sc`.
                    let op = device_op(&series.space).ok_or("color space set in another stream")?;
                    Ok(Restore::Synth {
                        from: Some(SetKey(source)),
                        numbers: String::new(),
                        op,
                    })
                }
            };
        }
        // The caller's colour (a form, a cell, an appearance): Device — a synthesis, the rest — a
        // refusal.
        let op = device_op(&series.space).ok_or("inherited color in a named space")?;
        Ok(Restore::Synth {
            from: Some(SetKey(source)),
            numbers: if matches!(name.as_slice(), b"cs" | b"CS") {
                numbers_text(&series.components)
            } else {
                String::new()
            },
            op,
        })
    }

    /// The operator name at the end of the span.
    fn op_name(&mut self, span: &Span) -> Option<Vec<u8>> {
        let bytes = span_bytes(self.doc, span, &mut self.decoded)?;
        Some(last_token(&bytes).to_vec())
    }
}

/// Lookup of a `/ColorSpace` entry in the scope's resource dictionary.
fn lookup(resources: &Resources<'_>, name: &[u8]) -> Option<ifpdf_model::Value> {
    resources
        .lookup(Category::ColorSpace, name)
        .ok()
        .and_then(|read| read.value)
}

/// One stream for a return: the parts of `/Contents` are one stream (§7.7.3.3, Table 31).
fn same_stream(a: StreamRef, b: StreamRef) -> bool {
    match (a, b) {
        (StreamRef::Contents { .. }, StreamRef::Contents { .. }) => true,
        _ => a == b,
    }
}

fn gray_bytes(shade: Shade, fill: bool) -> Vec<u8> {
    let value = if shade == Shade::Black { "0" } else { "1" };
    let op = if fill { "g" } else { "G" };
    format!(" {value} {op} ").into_bytes()
}

fn rgb_bytes(shade: Shade, fill: bool) -> Vec<u8> {
    let value = if shade == Shade::Black { "0" } else { "1" };
    let op = if fill { "rg" } else { "RG" };
    format!(" {value} {value} {value} {op} ").into_bytes()
}

fn cmyk_bytes(shade: Shade, fill: bool) -> Vec<u8> {
    let k = if shade == Shade::Black { "1" } else { "0" };
    let op = if fill { "k" } else { "K" };
    format!(" 0 0 0 {k} {op} ").into_bytes()
}

fn numbers_text(components: &[f64]) -> String {
    components
        .iter()
        .map(|c| format!("{c}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The last token (the operator name).
fn last_token(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(0, |i| i + 1);
    let head = bytes.get(..end).unwrap_or_default();
    let start = head
        .iter()
        .rposition(|b| b.is_ascii_whitespace() || b"()<>[]{}/%".contains(b))
        .map_or(0, |i| i + 1);
    head.get(start..).unwrap_or_default()
}

/// The span bytes in one part; a cache of unpacked streams.
fn span_bytes(
    doc: &Document,
    span: &Span,
    cache: &mut BTreeMap<ObjId, Option<Vec<u8>>>,
) -> Option<Vec<u8>> {
    if span.from.stream != span.to.stream {
        return None;
    }
    let id = span.from.stream.id();
    let data = cache
        .entry(id)
        .or_insert_with(|| decoded(doc, id))
        .as_ref()?;
    let from = usize::try_from(span.from.offset).ok()?;
    let to = usize::try_from(span.to.offset).ok()?;
    data.get(from..to).map(<[u8]>::to_vec)
}

impl Black<'_> {
    /// Painting: `true` — all channels of a painting of the class (the conversion does not see it).
    fn on_paint(&mut self, paint: &Paint<'_>) -> bool {
        self.settle();
        let Some(first) = paint.spans.first().copied() else {
            return false;
        };
        if !self.frames.last().is_some_and(|f| f.act) {
            return false;
        }
        let state = paint.state;
        let overprint = |fill: bool| {
            (if fill {
                state.overprint.fill
            } else {
                state.overprint.stroke
            }) && state.overprint.mode == 1
        };
        let resources = Some(paint.resources);
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                let mut all = true;
                let mut any = false;
                if fill.is_some() {
                    any = true;
                    all &= self.used(
                        0,
                        false,
                        self.options.vector,
                        Ink::of(&state.fill),
                        overprint(true),
                        resources,
                        first,
                    );
                }
                if *stroke {
                    any = true;
                    all &= self.used(
                        1,
                        false,
                        self.options.vector,
                        Ink::of(&state.stroke),
                        overprint(false),
                        resources,
                        first,
                    );
                }
                any && all
            }
            PaintKind::Text { font, .. } => {
                let enabled = self.options.text && font.type3.is_none();
                let render = state.text.render;
                let mut all = true;
                let mut any = false;
                if matches!(render, 0 | 2 | 4 | 6) {
                    any = true;
                    all &= self.used(
                        0,
                        true,
                        enabled,
                        Ink::of(&state.fill),
                        overprint(true),
                        resources,
                        first,
                    );
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    any = true;
                    all &= self.used(
                        1,
                        true,
                        enabled,
                        Ink::of(&state.stroke),
                        overprint(false),
                        resources,
                        first,
                    );
                }
                any && all
            }
            PaintKind::Image(image) => {
                // Only a stencil mask is painted with the fill colour (T10); another image
                // does not need the previous colour.
                if image.masks.stencil {
                    if self.frames.last().is_some_and(|f| f.path) {
                        self.painted_in_path(first);
                    }
                    self.close(0, first.from);
                }
                false
            }
            PaintKind::Shading { .. } => false,
        }
    }

    /// Accounting of an operator in the frame: the `q` level, `cs`/`CS` and the end of series
    /// (T10).
    fn on_op(&mut self, name: &[u8], span: Span) {
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        if !frame.act {
            return;
        }
        match name {
            b"q" => {
                frame.depth += 1;
                frame.saved.push((frame.cs, frame.series.clone()));
            }
            b"Q" => {
                frame.depth = frame.depth.saturating_sub(1);
                if let Some((cs, series)) = frame.saved.pop() {
                    frame.cs = cs;
                    frame.series = series;
                }
                let depth = frame.depth;
                for series in &mut frame.series {
                    if series.as_ref().is_some_and(|s| s.depth > depth) {
                        *series = None;
                    }
                }
            }
            b"cs" | b"CS" => {
                let ch = usize::from(name == b"CS");
                if let Some(cs) = frame.cs.get_mut(ch) {
                    *cs = Some(span);
                }
                if let Some(series) = frame.series.get_mut(ch) {
                    *series = None;
                }
            }
            b"g" | b"rg" | b"k" => {
                frame.series[0] = None;
                frame.cs[0] = None;
            }
            b"G" | b"RG" | b"K" => {
                frame.series[1] = None;
                frame.cs[1] = None;
            }
            b"sc" | b"scn" => self.close(0, span.from),
            b"SC" | b"SCN" => self.close(1, span.from),
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => frame.path = true,
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                frame.path = false;
            }
            b"Do" => {
                self.close(0, span.from);
                self.close(1, span.from);
            }
            _ => {}
        }
    }

    /// The event operator: a hidden form under `Do` (T11) and the frame accounting.
    fn on_operator(&mut self, op: &Operator<'_>) {
        self.settle();
        if op.name == b"Do" && self.pending_form.is_none() {
            // `Do` of an image: only a stencil needs the previous colour — its series is ended by
            // `on_paint` (T10). The lexical traversal ends series at any `Do` (`on_op`).
            return;
        }
        if op.name == b"Do"
            && let Some(form) = self.pending_form.take()
        {
            if self.frames.last().is_some_and(|f| f.path) {
                self.painted_in_path(op.span);
            }
            let state = op.state;
            self.after_do = Some(Called {
                form,
                page: self.page,
                lex: Lex {
                    fill: Owned::of(&state.fill),
                    stroke: Owned::of(&state.stroke),
                    op_fill: state.overprint.fill,
                    op_stroke: state.overprint.stroke,
                    opm: state.overprint.mode == 1,
                    tr: state.text.render,
                    type3: state.text.font.as_ref().is_some_and(|f| f.type3.is_some()),
                },
            });
        }
        self.on_op(op.name, op.span);
    }

    /// Lookup of an `XObject` in the current frame: the form for `Do`.
    fn on_lookup(&mut self, lookup: &Lookup<'_>) {
        if lookup.category != Category::XObject {
            return;
        }
        let act = self.frames.last().is_some_and(|f| f.act);
        self.pending_form = lookup
            .found
            .and_then(|(value, _)| value.id())
            .filter(|id| act && crate::lexical::is_form(self.doc, *id));
    }

    /// The form of the last `Do` without an entry into it — to the list of hidden ones.
    fn settle(&mut self) {
        if let Some(called) = self.after_do.take()
            && self.hidden_keys.insert(called.key())
        {
            self.hidden.push(called);
        }
    }

    fn on_enter(&mut self, scope: &Scope<'_>) {
        if let Scope::Form { form, .. } = scope
            && let Some(id) = form.id()
        {
            self.entered.insert(id);
            if self.after_do.as_ref().is_some_and(|c| c.form == id) {
                self.after_do = None;
            }
        }
        // A soft mask group is executed (outside the class, T11): not a stream without calls.
        if let Scope::SoftMask { mask, .. } = scope
            && let Some(id) = mask.group.id()
        {
            self.entered.insert(id);
        }
        self.settle();
        let outer = self.frames.last().is_none_or(|f| f.act);
        let act = outer
            && match scope {
                Scope::Glyph { .. } | Scope::SoftMask { .. } => false,
                Scope::Pattern { pattern, .. } => {
                    pattern
                        .dict()
                        .and_then(|d| d.get(b"PaintType"))
                        .and_then(Object::as_int)
                        != Some(2)
                }
                _ => true,
            };
        if matches!(scope, Scope::Page { .. }) {
            self.frames.clear();
        }
        self.frames.push(Frame::new(act));
    }

    fn on_leave(&mut self) {
        self.settle();
        self.frames.pop();
    }
}

impl Sink for Black<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        self.on_enter(scope);
        self.tick()
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.on_leave();
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.on_operator(op);
        self.tick()
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        self.on_paint(paint);
        self.tick()
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.on_lookup(lookup);
    }
}

//
//
pub(crate) struct Both<'a, 'c, 'd> {
    pub black: &'a mut Black<'d>,
    pub pass: &'a mut Pass<'c, 'd>,
}

fn worst(a: Flow, b: Flow) -> Flow {
    if a == Flow::Stop || b == Flow::Stop {
        Flow::Stop
    } else if a == Flow::Skip || b == Flow::Skip {
        Flow::Skip
    } else {
        Flow::Continue
    }
}

impl Sink for Both<'_, '_, '_> {
    fn omitted(&mut self, record: ifpdf_content::Omitted) {
        self.pass.omitted(record);
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        worst(self.black.enter(scope), self.pass.enter(scope))
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.black.leave(scope);
        self.pass.leave(scope);
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        worst(self.black.operator(op), self.pass.operator(op))
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let class = self.black.on_paint(paint);
        let flow = self.black.tick();
        if class {
            return flow;
        }
        worst(flow, self.pass.paint(paint))
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.black.on_lookup(lookup);
        self.pass.lookup(lookup);
    }
}

/// The step's insertions by place (T10): returns are copies of bytes (with conversion — its write
/// for this operator) or a synthesis; different insertions of one place per call —
/// `transform.context`.
pub(crate) fn inserts(
    doc: &Document,
    out: &mut Collected,
    places: Option<&BTreeMap<SetKey, Place>>,
    wholes: Option<&Wholes>,
) -> BTreeMap<PosKey, Vec<u8>> {
    let mut cache: BTreeMap<ObjId, Option<Vec<u8>>> = BTreeMap::new();
    let mut by: BTreeMap<(PosKey, u8), Vec<u8>> = BTreeMap::new();
    let mut conflicts: Vec<String> = Vec::new();
    let mut devicen: Vec<String> = Vec::new();
    for ((at, slot), sets) in &out.sets {
        let mut values = sets.iter();
        match (values.next(), values.next()) {
            (Some(Some(bytes)), None) => {
                by.insert((*at, *slot), bytes.clone());
            }
            (Some(_), Some(_)) => conflicts.push(format!("{:?}", at.0)),
            _ => {}
        }
    }
    for ((at, slot), restores) in &out.restores {
        let mut written: BTreeSet<Option<Vec<u8>>> = BTreeSet::new();
        for restore in restores {
            // The name of a setting in DeviceN is in the resources of its own stream.
            let elsewhere = |key: &SetKey| {
                !same_stream(key.0.from.stream, at.0.stream)
                    && (wholes.and_then(|wholes| wholes.get(key))).is_some_and(|whole| whole.named)
            };
            let named = match restore {
                Restore::Copy(keys) => keys.last(),
                Restore::Synth { from, .. } => from.as_ref(),
            };
            if named.is_some_and(elsewhere) {
                devicen.push(format!("{:?} (restore)", at.0));
                continue;
            }
            written.insert(materialize(doc, restore, places, wholes, &mut cache));
        }
        let mut values = written.into_iter();
        match (values.next(), values.next()) {
            (Some(Some(bytes)), None) => {
                by.insert((*at, *slot), bytes);
            }
            (None, _) => {}
            (Some(None), None) => conflicts.push(format!("{:?} (restore)", at.0)),
            _ => conflicts.push(format!("{:?}", at.0)),
        }
    }
    for place in conflicts {
        out.refuse("different black edits across calls", place);
    }
    for place in devicen {
        out.refuse("overprint mode 1 with zero tone (DeviceN)", place);
    }
    let mut merged: BTreeMap<PosKey, Vec<u8>> = BTreeMap::new();
    for ((at, _), bytes) in by {
        merged.entry(at).or_default().extend_from_slice(&bytes);
    }
    let streams: BTreeSet<ObjId> = merged.keys().map(|p| p.0.stream.id()).collect();
    out.report.streams = streams.len();
    out.report.inserted_bytes = merged.values().map(Vec::len).sum();
    merged
}

/// The colour of the operator `bytes` (`cs`, `CS`) with the insertion `extra` after it, for another
/// stream. The name of a resource of the caller need not be known there: its space becomes the
/// Device space of the target, so the numbers go under the operator of that space.
fn converted_initial(bytes: &[u8], extra: &[u8]) -> Option<Vec<u8>> {
    let operator = String::from_utf8_lossy(bytes);
    let operand = operator.split_ascii_whitespace().next()?;
    if matches!(operand, "/DeviceGray" | "/DeviceRGB" | "/DeviceCMYK") {
        return Some([b" ".as_slice(), bytes, extra, b" "].concat());
    }
    let extra = String::from_utf8_lossy(extra);
    let (numbers, set) = extra.trim().rsplit_once(' ')?;
    let op = match (numbers.split_ascii_whitespace().count(), set == "sc") {
        (1, true) => "g",
        (1, false) => "G",
        (3, true) => "rg",
        (3, false) => "RG",
        (4, true) => "k",
        (4, false) => "K",
        _ => return None,
    };
    Some(format!(" {numbers} {op} ").into_bytes())
}

/// The return bytes; `None` — not read.
fn materialize(
    doc: &Document,
    restore: &Restore,
    places: Option<&BTreeMap<SetKey, Place>>,
    wholes: Option<&Wholes>,
    cache: &mut BTreeMap<ObjId, Option<Vec<u8>>>,
) -> Option<Vec<u8>> {
    // The text, and whether it sets the space too.
    let translated = |key: &SetKey, bytes: Vec<u8>| -> Option<(Vec<u8>, bool)> {
        let Some(place) = places.and_then(|p| p.get(key)) else {
            return Some((bytes, false));
        };
        Some(match place.written(key, wholes) {
            Written::Whole(whole) => (whole.text.clone(), true),
            Written::Edit(Edit::Replace(new)) => (new.clone(), false),
            Written::Edit(Edit::Insert(extra)) => ([bytes, extra.clone()].concat(), false),
            Written::Kept => (bytes, false),
            Written::Several => return None,
        })
    };
    match restore {
        Restore::Copy(spans) => {
            let mut out = Vec::new();
            for span in spans {
                let bytes = span_bytes(doc, &span.0, cache)?;
                let (text, whole) = translated(span, bytes)?;
                if whole {
                    out.clear();
                }
                out.push(b' ');
                out.extend(text);
            }
            out.push(b' ');
            Some(out)
        }
        Restore::Synth { from, numbers, op } => {
            // The initial colour of a bare `cs` of the caller: the colour that the conversion gives
            // it.
            let written = from
                .as_ref()
                .filter(|_| !numbers.is_empty())
                .and_then(|key| Some(places?.get(key)?.written(key, wholes)));
            match written {
                Some(
                    Written::Whole(Whole { text: new, .. }) | Written::Edit(Edit::Replace(new)),
                ) => return Some([b" ".as_slice(), new, b" "].concat()),
                Some(Written::Edit(Edit::Insert(extra))) => {
                    let bytes = span_bytes(doc, &from.as_ref()?.0, cache)?;
                    return converted_initial(&bytes, extra);
                }
                Some(Written::Several) => return None,
                Some(Written::Kept) | None => {}
            }
            let numbers = match from {
                Some(span) if numbers.is_empty() => {
                    let bytes = span_bytes(doc, &span.0, cache)?;
                    let name = last_token(&bytes);
                    let device = matches!(name, b"g" | b"rg" | b"k" | b"G" | b"RG" | b"K");
                    if places.is_some_and(|p| p.contains_key(span)) {
                        // With conversion: the caller's operator, as the conversion writes it.
                        let (bytes, whole) = translated(span, bytes)?;
                        if !device && !whole {
                            return None;
                        }
                        return Some([b" ".as_slice(), &bytes, b" "].concat());
                    }
                    let operands = bytes.get(..bytes.len().saturating_sub(name.len()))?;
                    String::from_utf8_lossy(operands).trim().to_string()
                }
                _ => numbers.clone(),
            };
            Some(format!(" {numbers} {op} ").into_bytes())
        }
    }
}

impl<'d> Black<'d> {
    /// The initial state of a stream without calls (§8.4.1).
    fn initial(&self) -> Lex {
        let gray = Owned {
            space: self.device[0].clone(),
            components: Arc::from([0.0]),
            set_by: None,
        };
        Lex {
            fill: gray.clone(),
            stroke: gray,
            op_fill: false,
            op_stroke: false,
            opm: false,
            tr: 0,
            type3: false,
        }
    }

    /// Streams without calls (T11) after the pass of the pages: kinds of non-printing annotations,
    /// `/D`, `/R`, unselected `/N`, unused forms of the resources — with the initial state; hidden
    /// forms — with the caller's state. The roots are as for the conversion. `extra`: with a
    /// conversion, the forms it walks besides them, by pages ([`crate::calls`]); the others that no
    /// content calls are left out of the output. `kept`: the hidden forms that stay as written.
    /// `held`: the roots that stay so.
    pub(crate) fn uncalled(
        &mut self,
        limits: &Limits,
        extra: Option<&[(usize, ObjId)]>,
        kept: &BTreeSet<ObjId>,
        held: &BTreeSet<ObjId>,
    ) -> Result<(), Error> {
        self.settle();
        self.named = extra.is_none();
        let extra = extra.map(|extra| {
            let mut by: BTreeMap<usize, Vec<ObjId>> = BTreeMap::new();
            for (page, id) in extra {
                by.entry(*page).or_default().push(*id);
            }
            by
        });
        let doc = self.doc;
        let hidden = std::mem::take(&mut self.hidden);
        let mut index = 0;
        for number in 1..=doc.page_count() {
            let Some(page) = doc.page(number) else {
                continue;
            };
            let page = page?;
            index += 1;
            let resources = page.resources().clone();
            let views = crate::calls::views(doc, &page, &mut |_| {})?;
            let mut roots: Vec<ObjId> = views
                .iter()
                .filter(|view| !view.current)
                .map(|view| view.id)
                .collect();
            match &extra {
                Some(extra) => roots.extend(extra.get(&number).into_iter().flatten()),
                // Forms of the page resources and of the entered forms that were neither entered
                // themselves nor hidden.
                None => {
                    let mut forms: Vec<ObjId> = resources
                        .entries(Category::XObject)
                        .map(|read| {
                            read.value
                                .iter()
                                .filter_map(|(_, v)| v.id())
                                .filter(|id| crate::lexical::is_form(doc, *id))
                                .collect()
                        })
                        .unwrap_or_default();
                    forms.extend(
                        views
                            .iter()
                            .filter(|view| view.current && self.entered.contains(&view.id))
                            .map(|view| view.id),
                    );
                    let mut visited: BTreeSet<ObjId> = BTreeSet::new();
                    while let Some(id) = forms.pop() {
                        if !visited.insert(id) {
                            continue;
                        }
                        if self.entered.contains(&id) {
                            forms.extend(crate::lexical::resource_forms(doc, id));
                        } else if !hidden.iter().any(|c| c.form == id) {
                            roots.push(id);
                        }
                    }
                }
            }
            for id in roots {
                if !self.entered.contains(&id) && !held.contains(&id) {
                    self.root(id, Some(&resources), 0, limits)?;
                }
            }
            for called in hidden.iter().filter(|c| c.page == index) {
                if kept.contains(&called.form) {
                    continue;
                }
                self.walk(called.form, called.lex.clone(), Some(&resources), 0, limits)?;
            }
        }
        Ok(())
    }

    /// A traversal with an initial state, once per stream and page resources.
    fn root(
        &mut self,
        id: ObjId,
        fallback: Option<&Resources<'d>>,
        depth: usize,
        limits: &Limits,
    ) -> Result<(), Error> {
        if !self
            .walked
            .insert((id, fallback.and_then(Resources::holder)))
        {
            return Ok(());
        }
        let lex = self.initial();
        self.walk(id, lex, fallback, depth, limits)
    }

    /// The space by a resource value or array (T7): Device, ICCBased N = 1, 3, 4,
    /// Cal, Lab; the rest — 'outside the class'.
    fn space_of(&self, object: &Object) -> Arc<ColorSpace> {
        let doc = self.doc;
        let [gray, rgb, cmyk, other] = &self.device;
        let object = match object {
            Object::Ref(_) => ifpdf_content::edit::resolve(doc, object).ok().flatten(),
            direct => Some(direct.clone()),
        };
        match object {
            Some(Object::Name(name)) => match name.as_bytes() {
                b"DeviceGray" => gray.clone(),
                b"DeviceRGB" => rgb.clone(),
                b"DeviceCMYK" => cmyk.clone(),
                _ => other.clone(),
            },
            Some(Object::Array(items)) => {
                let family = items.first().and_then(Object::as_name).map(<[u8]>::to_vec);
                // Cal and Lab — the parameter dictionary (the second element), as in
                // `ifpdf-content` on the called path: one form of `src` for `cal_bytes`.
                let inline = || Src::Inline(items.get(1).cloned().unwrap_or(Object::Null));
                match family.as_deref() {
                    Some(b"ICCBased") => {
                        let value = items
                            .get(1)
                            .and_then(Object::as_ref_id)
                            .and_then(|id| doc.value(id).ok().flatten());
                        let n = value
                            .as_ref()
                            .and_then(|v| v.dict())
                            .and_then(|d| d.get(b"N").cloned())
                            .and_then(|n| ifpdf_content::edit::resolve(doc, &n).ok().flatten())
                            .and_then(|n| n.as_int());
                        match (value, n) {
                            (Some(value), Some(n @ (1 | 3 | 4))) => {
                                Arc::new(ColorSpace::IccBased {
                                    n: n as u8,
                                    p: None,
                                    alternate: None,
                                    alternate_dropped: false,
                                    profile: Src::Value(value),
                                })
                            }
                            _ => other.clone(),
                        }
                    }
                    Some(b"CalGray") => Arc::new(ColorSpace::CalGray(inline())),
                    Some(b"CalRGB") => Arc::new(ColorSpace::CalRGB(inline())),
                    Some(b"CalCMYK") => Arc::new(ColorSpace::CalCMYK(inline())),
                    Some(b"Lab") => Arc::new(ColorSpace::Lab(inline())),
                    _ => other.clone(),
                }
            }
            _ => other.clone(),
        }
    }

    /// Painting of the lexical account: the scope's `/Default*` replaces the Device space.
    #[allow(clippy::too_many_arguments)]
    fn lex_used(
        &mut self,
        ch: usize,
        text: bool,
        enabled: bool,
        lex: &Lex,
        defaults: &[Option<Arc<ColorSpace>>; 3],
        resources: Option<&Resources<'_>>,
        at: Span,
    ) {
        let (ink, op) = if ch == 0 {
            (&lex.fill, lex.op_fill)
        } else {
            (&lex.stroke, lex.op_stroke)
        };
        let default = match *ink.space {
            ColorSpace::DeviceGray => defaults[0].as_ref(),
            ColorSpace::DeviceRGB => defaults[1].as_ref(),
            ColorSpace::DeviceCMYK => defaults[2].as_ref(),
            _ => None,
        };
        let ink = Ink {
            space: default.unwrap_or(&ink.space),
            components: &ink.components,
            set_by: ink.set_by,
        };
        self.used(ch, text, enabled, ink, op && lex.opm, resources, at);
    }

    /// The lexical traversal of a stream without calls (T11) with the state `lex`; its own
    /// resources, without them `fallback` (the page's or the caller's, §7.8.3). Nested forms — with
    /// the caller's state; forms of the resources that the stream does not call and the pass did
    /// not execute — with the initial one. Patterns, `sh`, images are not traversed: they only end
    /// a series.
    fn walk(
        &mut self,
        id: ObjId,
        lex: Lex,
        fallback: Option<&Resources<'d>>,
        depth: usize,
        limits: &Limits,
    ) -> Result<(), Error> {
        let place = format!("obj {} {}", id.num, id.r#gen);
        if depth > limits.depth {
            return Err(Error::new(code::LIMIT, format!("form nesting at {place}")));
        }
        let doc = self.doc;
        let own = doc
            .value(id)
            .ok()
            .flatten()
            .and_then(|v| Resources::of(doc, &v).ok())
            .and_then(|read| read.value);
        let resources = own.or_else(|| fallback.cloned());
        let resources = resources.as_ref();
        let mut records = Vec::new();
        if let Err(e) = each_operator(doc, OpTarget::Stream(id), &mut |record| {
            records.push(record);
            true
        }) {
            self.out.refuse(
                &format!("unreadable uncalled stream ({})", e.kind.code()),
                place,
            );
            return Ok(());
        }
        let [gray, rgb, cmyk, other] = self.device.clone();
        let defaults = [&b"DefaultGray"[..], b"DefaultRGB", b"DefaultCMYK"].map(|key| {
            let value = resources.and_then(|r| lookup(r, key))?;
            Some(self.space_of(value.object()?))
        });
        let res = |category: Category, name: &[u8]| -> Option<ifpdf_model::Value> {
            resources?.lookup(category, name).ok()?.value
        };
        let mut lex = lex;
        let mut stack: Vec<Lex> = Vec::new();
        let mut path: Option<Span> = None;
        let mut called: BTreeSet<ObjId> = BTreeSet::new();
        self.frames.push(Frame::new(true));
        for record in &records {
            if self.tick() == Flow::Stop {
                return Err(Error::new(code::LIMIT, "work limit exceeded"));
            }
            let name = record.name.as_slice();
            let span = record.span;
            let operand = record.operands.first().and_then(Object::as_name);
            let numbers = || -> Arc<[f64]> {
                record
                    .operands
                    .iter()
                    .filter_map(|o| number(o).map(f64::from))
                    .collect()
            };
            self.on_op(name, span);
            match name {
                b"q" => stack.push(lex.clone()),
                b"Q" => {
                    if let Some(saved) = stack.pop() {
                        lex = saved;
                    }
                }
                b"g" | b"rg" | b"k" | b"G" | b"RG" | b"K" => {
                    let space = match name {
                        b"g" | b"G" => &gray,
                        b"rg" | b"RG" => &rgb,
                        _ => &cmyk,
                    };
                    *lex.ink(name) = Owned {
                        space: space.clone(),
                        components: numbers(),
                        set_by: Some(span),
                    };
                }
                b"cs" | b"CS" => {
                    let space = match operand {
                        Some(b"DeviceGray") => gray.clone(),
                        Some(b"DeviceRGB") => rgb.clone(),
                        Some(b"DeviceCMYK") => cmyk.clone(),
                        Some(b"Pattern") | None => other.clone(),
                        Some(n) => match res(Category::ColorSpace, n) {
                            Some(value) => value
                                .object()
                                .map_or_else(|| other.clone(), |o| self.space_of(o)),
                            None => other.clone(),
                        },
                    };
                    let components: Arc<[f64]> = space.initial().into();
                    *lex.ink(name) = Owned {
                        space,
                        components,
                        set_by: Some(span),
                    };
                }
                b"sc" | b"scn" | b"SC" | b"SCN" => {
                    let pattern = record.operands.last().and_then(Object::as_name).is_some();
                    let ink = lex.ink(name);
                    if pattern {
                        ink.space = other.clone();
                    }
                    ink.components = numbers();
                    ink.set_by = Some(span);
                }
                b"gs" => {
                    if let Some(d) = operand
                        .and_then(|n| res(Category::ExtGState, n))
                        .and_then(|v| v.dict().cloned())
                    {
                        let value = |key: &[u8]| {
                            d.get(key)
                                .and_then(|v| ifpdf_content::edit::resolve(doc, v).ok().flatten())
                        };
                        let flag = |key: &[u8]| match value(key) {
                            Some(Object::Bool(b)) => Some(b),
                            _ => None,
                        };
                        // Table 57: `OP` — stroke and, without `op`, fill.
                        if let Some(op) = flag(b"OP") {
                            lex.op_stroke = op;
                            if d.get(b"op").is_none() {
                                lex.op_fill = op;
                            }
                        }
                        if let Some(op) = flag(b"op") {
                            lex.op_fill = op;
                        }
                        if let Some(mode) = value(b"OPM").as_ref().and_then(Object::as_int) {
                            lex.opm = mode == 1;
                        }
                    }
                }
                b"Tr" => {
                    if let Some(mode) = record
                        .operands
                        .first()
                        .and_then(Object::as_int)
                        .and_then(|m| u8::try_from(m).ok())
                        .filter(|m| *m <= 7)
                    {
                        lex.tr = mode;
                    }
                }
                b"Tf" => {
                    lex.type3 = operand
                        .and_then(|n| res(Category::Font, n))
                        .and_then(|v| v.dict().and_then(|d| d.get(b"Subtype")).cloned())
                        .is_some_and(|s| s.as_name() == Some(b"Type3"));
                }
                b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => {
                    path.get_or_insert(span);
                }
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                    let at = path.take().unwrap_or(span);
                    let vector = self.options.vector;
                    if matches!(name, b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*") {
                        self.lex_used(0, false, vector, &lex, &defaults, resources, at);
                    }
                    if matches!(name, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*") {
                        self.lex_used(1, false, vector, &lex, &defaults, resources, at);
                    }
                }
                b"Tj" | b"TJ" | b"'" | b"\"" => {
                    let enabled = self.options.text && !lex.type3;
                    if matches!(lex.tr, 0 | 2 | 4 | 6) {
                        self.lex_used(0, true, enabled, &lex, &defaults, resources, span);
                    }
                    if matches!(lex.tr, 1 | 2 | 5 | 6) {
                        self.lex_used(1, true, enabled, &lex, &defaults, resources, span);
                    }
                }
                // An inline image (a stencil — with the fill colour) ends the fill series.
                b"BI" => {
                    let dict = record.inline.as_ref().and_then(|i| i.dict.as_ref());
                    let mask = dict.and_then(|d| d.get(b"IM").or_else(|| d.get(b"ImageMask")));
                    if path.is_some() && mask == Some(&Object::Bool(true)) {
                        self.painted_in_path(span);
                    }
                    self.close(0, span.from);
                }
                b"Do" => {
                    let found = operand.and_then(|n| res(Category::XObject, n));
                    let form = (found.as_ref().and_then(|v| v.id()))
                        .filter(|f| crate::lexical::is_form(doc, *f));
                    let stencil = || {
                        let mask = found.as_ref()?.dict()?.get(b"ImageMask")?;
                        ifpdf_content::edit::resolve(doc, mask).ok().flatten()
                    };
                    if path.is_some() && (form.is_some() || stencil() == Some(Object::Bool(true))) {
                        self.painted_in_path(span);
                    }
                    if let Some(form) = form {
                        called.insert(form);
                        self.walk(form, lex.clone(), resources, depth + 1, limits)?;
                    }
                }
                _ => {}
            }
        }
        self.frames.pop();
        if !self.named {
            return Ok(());
        }
        for form in crate::lexical::resource_forms(doc, id) {
            if !called.contains(&form) && !self.entered.contains(&form) {
                self.root(form, resources, depth + 1, limits)?;
            }
        }
        Ok(())
    }
}

/// The model of the output profile `p` by the colour space of its header (ICC.1:2022, 7.2.6): the
/// RGB and gray raster devices have an RGB or a gray one.
fn model_of(p: &[u8]) -> Model {
    match p.get(16..20) {
        Some(b"GRAY") => Model::Gray,
        Some(b"RGB ") => Model::Rgb,
        _ => Model::Cmyk,
    }
}

/// The step's pass without conversion (P is the output profile of `sources`, and the black is
/// written in its model).
pub(crate) fn pass_alone(
    doc: &Document,
    options: &BlackPaint,
    limits: &Limits,
) -> Result<Collected, Error> {
    let p: Arc<[u8]> = transform_api::output(&options.sources).to_vec().into();
    // An `/OCProperties` that cannot be read refuses; the pass itself runs with every layer on.
    doc.layers()?;
    let interpreter = ifpdf_content::Interpreter::with_layers(
        doc,
        doc.layers_ignored(),
        ifpdf_content::Options {
            annotations: ifpdf_model::AnnotationChoice::Print,
            ..ifpdf_content::Options::default()
        },
    );
    let mut black = Black::new(doc, options, model_of(&p), p, limits.work);
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page?;
        black.start();
        interpreter.run(&page, &mut black)?;
        if black.stopped {
            return Err(Error::new(code::LIMIT, "work limit exceeded"));
        }
    }
    black.uncalled(limits, None, &BTreeSet::new(), &BTreeSet::new())?;
    Ok(black.out)
}

/// A step refusal: `transform.context` with places.
pub(crate) fn refusal(out: &Collected) -> Result<(), Error> {
    if out.refusals.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = out.refusals.keys().map(String::as_str).collect();
    let places = out.refusals.values().flatten().cloned();
    Err(Error::new(code::CONTEXT, names.join("; ")).with_places(places))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_not_l1() {
        // T8: a square by a*, b* centred on the neutral; the L* boundary is inclusive.
        assert_eq!(shade([90.0, 0.0, 0.0], 90.0, 3.0), Shade::White);
        assert_eq!(shade([89.999, 0.0, 0.0], 90.0, 3.0), Shade::Black);
        assert_eq!(shade([95.0, -2.5161, 2.2936], 90.0, 3.0), Shade::White);
        assert_eq!(shade([95.0, -3.1988, 0.0015], 90.0, 3.0), Shade::Black);
        assert_eq!(shade([95.0, 0.0, 0.0], 101.0, 3.0), Shade::Black);
        assert_eq!(shade([95.0, 0.0, 0.0], 90.0, -1.0), Shade::Black);
    }

    #[test]
    fn last_token_reads_operator() {
        assert_eq!(last_token(b"0.5 0 0 sc"), b"sc");
        assert_eq!(last_token(b"/CS0 cs\n"), b"cs");
        assert_eq!(last_token(b"[/a]rg"), b"rg");
    }
}
