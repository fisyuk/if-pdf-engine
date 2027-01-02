//! Streams without calls (T9): kinds of non-printing annotations, `/D`, `/R`, unselected `/AS`,
//! forms under `Do` whose `/BBox` has no width or height, forms that the pass did not reach ([`crate::calls`]). The traversal is lexical (`edit::each_operator`)
//! with its own accounting of `q`/`Q`, `ri`, `gs`, `cs`/`CS` and nested forms; the initial state is
//! §8.4.1 (RelativeColorimetric), for a hidden form and a nested form — the caller's intent, spaces
//! and overprint ([`Caller`]).
//!
//! Converted here is DeviceRGB without `/DefaultRGB` in the scope (the Device spaces that the
//! target's model converts — DeviceRGB at CMYK and gray, DeviceCMYK at gray and RGB), and what
//! [`crate::attributes::plain`] reads: the spaces of resource names, `sh` and shading patterns.
//! The images that a `Do` names and the cells of tiling patterns are the matter of
//! [`crate::calls`]. The scope's `/Default*`, Indexed, DeviceN and patterns with a base, inline
//! images and Type 3 fonts — `transform.not_ready` with a place (a refusal, not a half), for which
//! the stream is left as written.
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_content::edit::{OpRecord, OpTarget, each_operator, resolve};
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, Parsed, Value};

use crate::Limits;
use crate::attributes::resolved;
use crate::calls::{FontNames, entry_at, weight};
use crate::code;
use crate::pass::{
    Collected, Colors, Drawn, Held, KeepList, KeepMap, KeepSet, Kind, Paints, Pass, Place, Places,
    ResDict, SetKey, ShadingAt, Unit, Way, at_end, bpc_key, decode_cost, dict_at, end_of, enough,
    fill_operator, found_at, last, last_numbers, name_at, named, place_at, place_of, rule,
    takes_space, zero_tone,
};
use crate::plan::{Model, Overprint};

/// The space of the lexical account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Space {
    /// DeviceRGB: `sc`/`scn` are converted.
    Rgb,
    /// DeviceCMYK at a gray and RGB target: `sc`/`scn` are converted.
    Cmyk,
    /// The target's own space: its Device space, P (or refused at its own `cs`).
    #[default]
    Other,
    /// Any other space that stays, with its number of components.
    Stays(usize),
    /// An ICC-based CMYK that is P only by `override_embedded`: the numbers stay, but its zeros
    /// cover, as those of a converted colour.
    Held,
    /// A named space that converts, by its number in [`Colors::named`]: the numbers of `sc`/`scn`
    /// are converted, but the tint of a Separation, whose function is.
    Named(usize),
    /// Any other convertible space of the caller: `sc`/`scn` before its own `cs` —
    /// `transform.not_ready` (§8.6.8: the operand count is by the current space).
    Translated,
}

/// The caller's state that a stream without calls inherits (T9): the fill and stroke spaces,
/// overprint (`OP`/`op`, `OPM 1`; T5, §8.6.7) and the black point key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Caller {
    pub fill: Space,
    pub stroke: Space,
    pub op_fill: bool,
    pub op_stroke: bool,
    pub opm: bool,
    /// `/UseBlackPtComp` ([`crate::pass::bpc_key`]).
    pub bpc: Option<bool>,
}

impl Caller {
    /// The state at the start of a stream that nothing calls: DeviceGray (8.6.8).
    pub(crate) fn initial(model: Model) -> Caller {
        let gray = device_gray(model);
        Caller {
            fill: gray,
            stroke: gray,
            ..Caller::default()
        }
    }

    /// Whether overprint of the channel and mode 1 are both on.
    fn rule(&self, fill: bool) -> bool {
        self.opm && if fill { self.op_fill } else { self.op_stroke }
    }

    fn space(&mut self, fill: bool) -> &mut Space {
        if fill {
            &mut self.fill
        } else {
            &mut self.stroke
        }
    }
}

fn device_gray(model: Model) -> Space {
    if model == Model::Gray {
        Space::Other
    } else {
        Space::Stays(1)
    }
}

/// What a try of a stream that no page shows walks with ([`crate::calls`]).
#[derive(Default)]
pub(crate) struct Strict {
    /// Moved in for the walk and back: a set of the whole document is not copied for each try.
    pub got: Got,
    /// Of a glyph: the names of its font.
    pub font: Option<Rc<FontNames>>,
    /// The images that a `Do` names, with the state there.
    pub images: Images,
}

/// Images with the ways they are drawn, each once, in the order found.
#[derive(Default)]
pub(crate) struct Images {
    pub list: Vec<(ObjId, Drawn)>,
    pub known: BTreeMap<ObjId, BTreeSet<Drawn>>,
}

impl Images {
    pub(crate) fn push(&mut self, id: ObjId, drawn: Drawn, stored: &mut usize) {
        let known = self.known.entry(id).or_default();
        if known.keep(drawn.clone(), stored) {
            self.list.keep_last((id, drawn), stored);
        }
    }
}

/// What the pass, the walks and the merged tries have already: the streams and images of the region,
/// and those that only soft masks and kept units reach.
#[derive(Default)]
pub(crate) struct Got {
    pub region: BTreeSet<ObjId>,
    pub masks: BTreeSet<ObjId>,
    /// Streams of the region with a wrapper for a colour that another stream sets, or with a
    /// DeviceN name that their own `/Resources` do not give.
    pub devicen: BTreeSet<ObjId>,
}

/// The refusal of a try that draws what keeps its source colours.
pub(crate) const KEPT_BELOW: &str = "uncalled stream: an object of a soft mask or left as written";

/// The depth of `q` in one stream without calls: that of the interpreter for all streams of a page
/// together, so what a page draws is never refused for it.
pub(crate) fn saves() -> usize {
    ifpdf_content::Limits::default().saves
}

#[derive(Clone)]
struct State {
    intent: Name,
    g: Caller,
    /// The colour in force: fill, stroke.
    set: [InForce; 2],
}

impl Held for State {
    fn held(&self) -> usize {
        self.intent.held()
    }
}

impl State {
    fn set(&self, fill: bool) -> InForce {
        let [fill_set, stroke_set] = self.set;
        if fill { fill_set } else { stroke_set }
    }

    fn put(&mut self, fill: bool, set: InForce) {
        let [fill_set, stroke_set] = &mut self.set;
        *(if fill { fill_set } else { stroke_set }) = set;
    }
}

/// The setting of a channel in force in a walk.
#[derive(Clone, Copy)]
enum InForce {
    /// That of the caller.
    Caller,
    /// One of this stream, with the zero tone of its written colour.
    Set(SetKey, Zero),
}

/// Whether a colour has a zero tone, and what the tone does under the rule in the source.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Zero {
    /// No such tone, or one of an operator that sets its space itself.
    None,
    /// It covers: the colour needs DeviceN.
    Covers,
    /// It leaves what lies beneath, in the target's own space: DeviceN would be wrong.
    Leaves,
}

impl Zero {
    fn covers(zero: bool) -> Zero {
        if zero { Zero::Covers } else { Zero::None }
    }
}

/// What a walked stream does with the colour of its caller.
#[derive(Default)]
pub(crate) struct Answer {
    /// Overprint and mode 1 were both on while it was in force: fill, stroke.
    rule: [bool; 2],
    /// `sc`, `scn`, `SC`, `SCN` that had it as the setting before.
    after: BTreeSet<SetKey>,
    /// The stream, or one below it, was refused: a root that draws it is left as written.
    ///
    pub refused: bool,
}

/// Traversals of streams without calls, shared by all roots: a stream with the same intent, the
/// same `/Default*` and the same caller state is not traversed a second time.
#[derive(Default)]
pub(crate) struct Seen {
    walked: BTreeMap<Entered, Rc<Answer>>,
    /// Forms of the page that a try calls, with the overprint of the call and whether its spaces
    /// are still those of the try ([`skim`]).
    skimmed: BTreeSet<(ObjId, Skim)>,
}

/// Its set counts as it grows.
impl Held for Rc<Answer> {}
impl Held for Skim {}

/// A stream with what it is entered in: intent, `/Default*` of the page, the caller's state, the
/// chain of a mask.
type Entered = (ObjId, Name, bool, Caller, Option<bool>);

/// The state of [`skim`]: `op`, `OP`, mode 1; the fill and stroke spaces are the caller's.
type Skim = ([bool; 3], [bool; 2]);

/// The refusal of a zero tone under overprint mode 1 that cannot be written.
pub(crate) const DEVICEN: &str = "overprint mode 1 with zero tone (DeviceN)";
const CALLERS_SPACE: &str = "uncalled stream: caller's color space";
const TYPE3: &str = "uncalled stream: Type 3 font";
const PATTERN: &str = "uncalled stream: pattern";
const SHADING: &str = "uncalled stream: shading";
const NAMED_SPACE: &str = "uncalled stream: named color space";
/// The refusal of a stream that uses a shading, a tint function or an image that is written once
/// and has another way already.
pub(crate) const OTHER_WAY: &str = "uncalled stream: an object converted in another way";

/// The traversal of the stream `id` with the intent `intent` and the caller state `caller`;
/// `page_defaults` — the `/Default*` of the pages from which the stream is reachable. The work, the
/// operators and the decoded bytes, is counted in `out.work`: beyond `limits.work` the traversal ends with the refusal `pdf.limit` with
/// a place — the stream where the limit was exceeded. The forms and images that the stream only
/// names are the matter of [`crate::calls`]. `chain` — the nearest effective CIE group of
/// the traversal's model: `Some(profile P)`. Returns what the stream does with the caller's colour,
/// and whether something in it was refused.
#[allow(clippy::too_many_arguments)]
pub(crate) fn walk(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    id: ObjId,
    intent: Name,
    caller: Caller,
    chain: Option<bool>,
    page_defaults: bool,
    depth: usize,
    limits: &Limits,
    seen: &mut Seen,
) -> Rc<Answer> {
    let nothing = Rc::new(Answer::default());
    let refused = || {
        Rc::new(Answer {
            refused: true,
            ..Answer::default()
        })
    };
    if out.work > limits.work {
        return nothing;
    }
    let visible =
        colors.target.model == Model::Cmyk && colors.target.overprint == Overprint::Visible;
    // A try: what the page has is not read again, whatever the state here; what only a mask or a
    // kept unit has keeps its source colours.
    if let Some(strict) = out.strict.as_ref().filter(|_| depth > 0) {
        if strict.got.region.contains(&id) {
            // What a page paints draws it too.
            if out.walk_shown {
                out.paint(id, limits.work);
            }
            if visible {
                let state = ([caller.op_fill, caller.op_stroke, caller.opm], [true; 2]);
                skim(doc, out, id, state, depth, limits, seen);
            }
            return nothing;
        }
        // What a page paints draws what the key keeps as it is, below.
        let refuses = match out.unconverted.stream(id) {
            true => !out.walk_shown,
            false => strict.got.masks.contains(&id),
        };
        if refuses {
            let place = format!("obj {} {}", id.num, id.r#gen);
            out.refuse(code::NOT_READY, KEPT_BELOW, place, Unit::Stream(id));
            return refused();
        }
    }
    // A kept stream is left as written, as a stream of a mask.
    if out.unconverted.stream(id) {
        out.mask_streams.insert(id);
        return nothing;
    }
    if depth > limits.depth {
        out.refuse(
            code::LIMIT,
            "form nesting",
            format!("obj {} {}", id.num, id.r#gen),
            Unit::None,
        );
        return refused();
    }
    let signature = out.signature;
    let on = out.read_on.entry(id).or_default();
    on.keep(signature, &mut out.stored);
    let key = (id, intent.clone(), page_defaults, caller, chain);
    if let Some(answer) = seen.walked.get(&key) {
        return answer.clone();
    }
    // In a cycle the form inside is not drawn: it answers nothing.
    (seen.walked).keep_at(key.clone(), &mut out.stored, || nothing.clone());
    let before = out.refused;
    let left = limits.work.saturating_sub(out.work);
    out.work = out.work.saturating_add(decode_cost(doc, id, left));
    if out.work > limits.work {
        out.refuse(
            code::LIMIT,
            "work limit exceeded",
            format!("obj {} {}", id.num, id.r#gen),
            Unit::None,
        );
        return nothing;
    }
    let walked = (id, out.signature);
    out.walked.keep_last(walked, &mut out.stored);
    out.foreign_streams.insert(id);
    out.walk_streams.insert(id);
    // The names of a glyph are those of its font (ISO 32000-2, 9.6.4).
    let glyph = out.strict.as_ref().filter(|_| depth == 0);
    let glyph = glyph.and_then(|strict| strict.font.clone());
    let (own, none) = (OwnNames::of(doc, id), Dict::default());
    let (dict, resources) = match &glyph {
        Some(font) => (font.dict, &font.names),
        None => (
            res_holder(doc, id),
            own.as_ref().and_then(OwnNames::read).unwrap_or(&none),
        ),
    };
    // The region of the copies: a converted stream draws the copies of the region.
    out.region_streams.insert(id);
    out.region_objs.extend(dict.map(|dict| dict.holder));
    let own_defaults = [&b"DefaultRGB"[..], b"DefaultGray", b"DefaultCMYK"]
        .iter()
        .any(|k| name_at(doc, resources, b"ColorSpace", k, |_| Some(())).is_some());
    let defaults = own_defaults || page_defaults;
    let chain = group(doc, colors, out, id, chain, defaults, limits);
    let keep_blend = colors.target.blend == Some(crate::Blend::Keep);
    let rgb = Arc::new(ColorSpace::DeviceRGB);
    let cmyk = Arc::new(ColorSpace::DeviceCMYK);
    let model = colors.target.model;
    let rgb_translated = model != Model::Rgb;
    let cmyk_translated = model != Model::Cmyk;
    let mut stack: Vec<State> = Vec::new();
    // A pattern takes the state in which the stream that sets it began (ISO 32000-2, 8.7.3.1,
    // 11.6.7); the cells are tried in the initial one ([`crate::calls`]).
    let begins = (intent.clone(), caller.bpc);
    let foreign_group = keep_blend && chain == Some(false);
    let initial = !foreign_group
        && intent.as_bytes() == b"RelativeColorimetric"
        && caller == Caller::initial(model);
    let mut state = State {
        intent,
        g: caller,
        set: [InForce::Caller; 2],
    };
    let mut answer = Answer {
        rule: [visible && caller.rule(true), visible && caller.rule(false)],
        after: BTreeSet::new(),
        refused: false,
    };
    let mut nested: Vec<(ObjId, State)> = Vec::new();
    // What `nested` counts while it waits for the end of the stream.
    let mut waits = 0usize;
    let result = each_operator(doc, OpTarget::Stream(id), &mut |record| {
        out.work += 1;
        if out.work > limits.work {
            out.refuse(
                code::LIMIT,
                "work limit exceeded",
                format!("obj {} {}", id.num, id.r#gen),
                Unit::None,
            );
            return false;
        }
        if out.stored > limits.memory {
            out.refuse(
                code::LIMIT,
                "memory limit exceeded",
                format!("obj {} {}", id.num, id.r#gen),
                Unit::None,
            );
            return false;
        }
        let name = record.name.as_slice();
        let fill = fill_operator(name);
        let key = SetKey(record.span);
        // The numbers that the operator takes in the space in force.
        let space = match (takes_space(name), state.g.space(fill)) {
            (false, _) | (true, Space::Translated | Space::Other) => 0,
            (true, Space::Rgb) => 3,
            (true, Space::Cmyk | Space::Held) => 4,
            (true, Space::Named(number)) => {
                (colors.named(*number)).map_or(0, |(space, _)| space.components())
            }
            (true, Space::Stays(count)) => *count,
        };
        let numbers = last_numbers(name, &record.operands, space);
        let numbers: Vec<f64> = numbers.iter().filter_map(number).collect();
        let place = place_of(&record.span);
        let refuse = |out: &mut Collected, kind: &str| {
            out.refuse(code::NOT_READY, kind, place.clone(), Unit::Stream(id));
        };
        let edit_place = |out: &mut Collected,
                          colors: &mut Colors<'_>,
                          st: &State,
                          space: &Arc<ColorSpace>,
                          comps: &[f64],
                          kind: Kind|
         -> bool {
            if defaults {
                refuse(out, "uncalled stream under /Default*");
                return false;
            }
            if foreign_group {
                out.refuse(
                    code::GROUP_SPACE,
                    "Keep: CIE group /CS ≠ destination",
                    place.clone(),
                    Unit::None,
                );
                return false;
            }
            let way = colors.way(&st.intent, st.g.bpc);
            match rule(colors, name, &record.operands, space, comps, kind, way) {
                Ok(edit) => {
                    let zero = model == Model::Cmyk && zero_tone(&edit, comps, kind);
                    if zero && !visible && st.g.rule(fill) {
                        out.opm_zero += 1;
                    }
                    let stored = &mut out.stored;
                    let (_, entry) = place_at(&mut out.places, stored, record.span, || {
                        Place::new(name, &record.operands)
                    });
                    entry.paint(edit, stored);
                    if visible {
                        entry.under(dict, stored);
                    }
                    zero
                }
                Err(message) => {
                    refuse(out, &message);
                    false
                }
            }
        };
        // The tint function of a Separation, for a selection or a painting.
        let tint = |out: &mut Collected,
                    colors: &mut Colors<'_>,
                    st: &State,
                    space: &Arc<ColorSpace>,
                    painted: bool| {
            let way = colors.way(&st.intent, st.g.bpc);
            if defaults {
                refuse(out, "uncalled stream under /Default*");
            } else if foreign_group {
                out.refuse(
                    code::GROUP_SPACE,
                    "Keep: CIE group /CS ≠ destination",
                    place.clone(),
                    Unit::None,
                );
            } else if !out.tint_fits(space, way, limits.work) {
                // Past the limit the walk ends there.
                if out.work <= limits.work {
                    refuse(out, OTHER_WAY);
                }
            } else {
                noted(colors, out, id, limits, |pass| {
                    pass.note_object(space, way, painted, place.clone(), None);
                });
            }
        };
        let operand = named(name, &record.operands);
        // A name that is not found: a viewer may look it up elsewhere (7.8.3), so the stream may stay
        // unconverted in part.
        if let Some((category, wanted)) = lookup(name, &record)
            && !holds_name(doc, resources, category, &wanted)
        {
            out.missing.insert(id);
        }
        match name {
            b"q" if stack.len() >= saves() => {
                let place = format!("obj {} {}", id.num, id.r#gen);
                let kind = format!("q nesting at {place}");
                out.refuse(code::LIMIT, &kind, place, Unit::None);
                return false;
            }
            b"q" => stack.push(state.clone()),
            b"Q" => {
                if let Some(saved) = stack.pop() {
                    state = saved;
                }
            }
            b"ri" => {
                if let Some(n) = operand {
                    state.intent = Name::new(n);
                }
            }
            b"gs" => {
                let mut read = |d: &Dict| {
                    if let Some(ri) = d.get(b"RI").and_then(Object::as_name) {
                        state.intent = Name::new(ri);
                    }
                    if let Some(key) = d.get(b"UseBlackPtComp") {
                        // Null or an undefined object: an absent key (§7.3.7, §7.3.10).
                        match last(doc, key) {
                            None | Some(Object::Null) => {}
                            Some(key) => {
                                let key = ifpdf_content::black_point_read(key.as_name()).0;
                                state.g.bpc = bpc_key(key);
                            }
                        }
                    }
                    let g = &mut state.g;
                    let mut op = [g.op_fill, g.op_stroke, g.opm];
                    overprint(doc, d, &mut op);
                    [g.op_fill, g.op_stroke, g.opm] = op;
                    Some(())
                };
                operand.and_then(|n| res_dict(doc, resources, b"ExtGState", n, &mut read));
            }
            b"rg" | b"RG" if rgb_translated => {
                let zero = edit_place(out, colors, &state, &rgb, &numbers, Kind::Translate);
                *state.g.space(fill) = Space::Rgb;
                state.put(fill, InForce::Set(key, Zero::covers(zero)));
            }
            b"k" | b"K" if cmyk_translated => {
                edit_place(out, colors, &state, &cmyk, &numbers, Kind::Translate);
                *state.g.space(fill) = Space::Cmyk;
                state.put(fill, InForce::Set(key, Zero::None));
            }
            b"g" | b"G" | b"k" | b"K" | b"rg" | b"RG" => {
                if defaults {
                    refuse(out, "uncalled stream under /Default*");
                }
                *state.g.space(fill) = match name {
                    b"g" | b"G" => device_gray(model),
                    _ => Space::Other,
                };
                state.put(fill, InForce::Set(key, Zero::None));
            }
            b"cs" | b"CS" => {
                let mut zero = false;
                let space = match operand {
                    Some(b"DeviceRGB") if rgb_translated => {
                        let black = [0.0, 0.0, 0.0];
                        zero = edit_place(out, colors, &state, &rgb, &black, Kind::Translate);
                        Space::Rgb
                    }
                    Some(b"DeviceCMYK") if cmyk_translated => {
                        let black = [0.0, 0.0, 0.0, 1.0];
                        edit_place(out, colors, &state, &cmyk, &black, Kind::Translate);
                        Space::Cmyk
                    }
                    Some(device @ (b"DeviceGray" | b"DeviceCMYK" | b"DeviceRGB")) => {
                        if defaults {
                            refuse(out, "uncalled stream under /Default*");
                        }
                        if device == b"DeviceGray" {
                            device_gray(model)
                        } else {
                            Space::Other
                        }
                    }
                    Some(b"Pattern") => Space::Stays(0),
                    None => Space::Other,
                    Some(other) => {
                        // Spot colourants: an entry that the spot colourants step replaces —
                        // without colour rules; any `/Default*` of the scope is a refusal (to be
                        // safe).
                        let replaced =
                            dict.map(|dict| (dict, Name::new(other))).and_then(|entry| {
                                colors
                                    .inks
                                    .as_mut()
                                    .and_then(|inks| inks.output(doc, &colors.places, &entry))
                            });
                        let value = entry(doc, resources, b"ColorSpace", other);
                        if replaced.is_some() {
                            if defaults {
                                refuse(out, "inks under /Default*");
                            }
                            Space::Stays(components(doc, value.as_ref(), 0))
                        } else if let Some(value) = &value
                            && let Some(initial) = held_cmyk(doc, colors, value)
                        {
                            // The entry is written `/DeviceCMYK`, which a `/DefaultCMYK` would map.
                            if let Some(dict) = dict.filter(|_| !defaults) {
                                out.resources
                                    .entry((dict, Name::new(other)))
                                    .or_insert_with(|| Arc::new(value.clone()));
                            }
                            zero = edit_place(out, colors, &state, &cmyk, &initial, Kind::Identity);
                            Space::Held
                        } else if let Some(value) = &value
                            && translatable(doc, colors, value, 0)
                        {
                            let found = dict.filter(|_| !defaults).and_then(|dict| {
                                let value =
                                    entry_value(doc, &colors.places, dict, b"ColorSpace", other)?;
                                let at = (dict, Name::new(other));
                                let number = colors.named_entry(&at, &value, &mut out.work)?;
                                let (space, kind) = colors.named(number)?;
                                let object = Arc::new(value.object()?.clone());
                                Some((at, value.id(), object, number, space, kind))
                            });
                            match found {
                                Some((at, _, object, number, space, Kind::Translate)) => {
                                    let first = space.initial();
                                    let kind = Kind::Translate;
                                    zero = edit_place(out, colors, &state, &space, &first, kind);
                                    out.resources.insert(at, object);
                                    Space::Named(number)
                                }
                                Some((at, _, object, _, space, kind @ Kind::GrayDevice)) => {
                                    out.gray_entries.insert(at.clone());
                                    out.resources.insert(at, object);
                                    match colors.stays(&space, kind) {
                                        Some(Some(n)) => Space::Stays(n),
                                        _ => Space::Other,
                                    }
                                }
                                Some((at, id, object, number, space, Kind::Object)) => {
                                    tint(out, colors, &state, &space, false);
                                    out.spaces.entry(at).or_insert((id, object, space));
                                    Space::Named(number)
                                }
                                _ => {
                                    refuse(out, NAMED_SPACE);
                                    Space::Other
                                }
                            }
                        } else if defaults
                            && (value.as_ref()).is_some_and(|value| default_maps(doc, value, 0))
                        {
                            refuse(out, "uncalled stream under /Default*");
                            Space::Other
                        } else {
                            named_space(doc, colors, value.as_ref())
                        }
                    }
                };
                *state.g.space(fill) = space;
                state.put(fill, InForce::Set(key, Zero::covers(zero)));
            }
            b"sc" | b"scn" | b"SC" | b"SCN" => {
                let current = *state.g.space(fill);
                if let Some(name) = record.operands.last().and_then(Object::as_name) {
                    // Alone in the plain space `/Pattern`: one with a base has its numbers too.
                    let plain = current == Space::Stays(0) && record.operands.len() == 1;
                    let found = dict.filter(|_| plain && !defaults).and_then(|dict| {
                        let entry = entry_value(doc, &colors.places, dict, b"Pattern", name)?;
                        let kind = entry.key(b"PatternType");
                        let kind = kind.and_then(|kind| resolved(doc, kind))?;
                        Some((dict, kind.object()?.as_int()?, entry))
                    });
                    let read = match found {
                        Some((_, 1, cell)) if initial => tiling(doc, out, id, &cell),
                        Some((dict, 2, entry)) => {
                            let way = colors.pattern_way_in(&entry, &begins.0, begins.1);
                            let at = Shaded {
                                names: resources,
                                dict,
                                name,
                                pattern: true,
                            };
                            shade(
                                colors,
                                out,
                                id,
                                at,
                                entry,
                                way,
                                foreign_group,
                                &record,
                                limits,
                            )
                        }
                        _ => Err(PATTERN),
                    };
                    if let Err(kind) = read {
                        refuse(out, kind);
                    }
                    state.put(fill, InForce::Set(key, Zero::None));
                } else {
                    let mut written =
                        |space, kind| Some(edit_place(out, colors, &state, space, &numbers, kind));
                    let zero = match current {
                        Space::Rgb => written(&rgb, Kind::Translate),
                        Space::Cmyk => written(&cmyk, Kind::Translate),
                        Space::Held => written(&cmyk, Kind::Identity),
                        Space::Named(number) => match colors.named(number) {
                            Some((space, Kind::Translate)) => Some(edit_place(
                                out,
                                colors,
                                &state,
                                &space,
                                &numbers,
                                Kind::Translate,
                            )),
                            Some((space, _)) => {
                                tint(out, colors, &state, &space, true);
                                if enough(numbers.len(), space.components()) {
                                    taken(out, key).1 = true;
                                }
                                None
                            }
                            None => None,
                        },
                        Space::Translated => {
                            refuse(out, CALLERS_SPACE);
                            None
                        }
                        // The numbers stay for this call: another one may not change them.
                        Space::Other => {
                            taken(out, key).0 = true;
                            None
                        }
                        Space::Stays(n) => {
                            if enough(numbers.len(), n) {
                                taken(out, key).1 = true;
                            }
                            None
                        }
                    };
                    // It may not follow the setting before it into DeviceN.
                    if visible && zero.is_some() {
                        match state.set(fill) {
                            InForce::Set(before, Zero::Covers) => {
                                out.work += 1;
                                out.dn_pairs.keep((key, before), &mut out.stored);
                            }
                            InForce::Set(..) => {}
                            InForce::Caller => {
                                answer.after.keep(key, &mut out.stored);
                            }
                        }
                    }
                    let zero = match zero {
                        Some(zero) => Zero::covers(zero),
                        None if current == Space::Other && numbers.contains(&0.0) => Zero::Leaves,
                        None => Zero::None,
                    };
                    state.put(fill, InForce::Set(key, zero));
                }
            }
            b"sh" => {
                let space = operand.and_then(|n| {
                    res_dict(doc, resources, b"Shading", n, |d| {
                        d.get(b"ColorSpace").cloned()
                    })
                });
                if defaults || space.is_none_or(|s| translatable(doc, colors, &s, 0)) {
                    let found = dict.filter(|_| !defaults).zip(operand);
                    let found = found.and_then(|(dict, name)| {
                        Some((
                            dict,
                            name,
                            entry_value(doc, &colors.places, dict, b"Shading", name)?,
                        ))
                    });
                    let read = match found {
                        Some((dict, name, entry)) => {
                            let way = colors.way(&state.intent, state.g.bpc);
                            let at = Shaded {
                                names: resources,
                                dict,
                                name,
                                pattern: false,
                            };
                            shade(
                                colors,
                                out,
                                id,
                                at,
                                entry,
                                way,
                                foreign_group,
                                &record,
                                limits,
                            )
                        }
                        None => Err(SHADING),
                    };
                    if let Err(kind) = read {
                        refuse(out, kind);
                    }
                }
            }
            b"BI" => {
                let dict = record.inline.as_ref().and_then(|i| i.dict.as_ref());
                let get = |a: &[u8], b: &[u8]| dict.and_then(|d| d.get(a).or_else(|| d.get(b)));
                let mask = get(b"IM", b"ImageMask") == Some(&Object::Bool(true));
                let space = get(b"CS", b"ColorSpace").cloned();
                let translated = space.is_some_and(|cs| match &cs {
                    Object::Name(n) => match n.as_bytes() {
                        b"G" | b"DeviceGray" => false,
                        b"CMYK" | b"DeviceCMYK" => cmyk_translated,
                        b"RGB" | b"DeviceRGB" => rgb_translated,
                        other => name_at(doc, resources, b"ColorSpace", other, |value| {
                            found_at(doc, value, |v| Some(translatable(doc, colors, v, 0)))
                        })
                        .unwrap_or(true),
                    },
                    other => translatable(doc, colors, other, 0),
                });
                if !mask && (defaults || translated) {
                    refuse(out, "image");
                }
            }
            b"Do" => {
                if let Some(n) = operand
                    && let Some(xid) =
                        name_at(doc, resources, b"XObject", n, |value| end_of(doc, value))
                {
                    if is_form(doc, xid) {
                        let painted = (xid, Paints::Form);
                        let paints = out.paints.entry(id).or_default();
                        paints.keep(painted, &mut out.stored);
                        let before = out.stored;
                        nested.keep_last((xid, state.clone()), &mut out.stored);
                        waits = waits.saturating_add(out.stored - before);
                    } else if let Some(d) = dict_at(doc, xid, |d| Some(d.clone()))
                        && d.get(b"Subtype")
                            .and_then(Object::as_name)
                            .is_some_and(|s| s == b"Image")
                    {
                        out.lexical_images.insert(xid);
                        let painted = (xid, Paints::Image(defaults));
                        let paints = out.paints.entry(id).or_default();
                        paints.keep(painted, &mut out.stored);
                        if out.walk_shown && !out.seen_images.contains(&xid) {
                            let on = out.shown.entry(xid).or_default();
                            on.keep(out.signature, &mut out.stored);
                            if defaults {
                                out.shown_defaults.insert(xid);
                            }
                        }
                        // A try converts the image as a called one ([`crate::calls`]).
                        if let Some(strict) = &mut out.strict {
                            let drawn = (state.intent.clone(), state.g.bpc);
                            strict.images.push(xid, drawn, &mut out.stored);
                            return true;
                        }
                        // A stencil is painted with the current fill: its setting is converted
                        // or refuses itself.
                        let mask = d
                            .get(b"ImageMask")
                            .and_then(|v| resolve(doc, v).ok().flatten())
                            == Some(Object::Bool(true));
                        // A null space is an absent one (ISO 32000-2 7.3.7).
                        let space = (d.get(b"ColorSpace").cloned())
                            .filter(|space| last(doc, space).is_some_and(|v| v != Object::Null));
                        if !mask
                            && (defaults || space.is_none_or(|s| translatable(doc, colors, &s, 0)))
                        {
                            let drawn = (state.intent.clone(), state.g.bpc);
                            if defaults {
                                refuse(out, "uncalled stream: image");
                            } else if let Some(kind) = drawn_image(colors, out, xid, drawn) {
                                refuse(out, kind);
                            }
                        }
                    }
                }
            }
            b"Tf" if type3(doc, resources, operand) => refuse(out, TYPE3),
            _ => {}
        }
        // The rule holds whether or not something paints: a mark costs one name.
        if visible
            && matches!(
                name,
                b"gs" | b"rg" | b"RG" | b"cs" | b"CS" | b"sc" | b"scn" | b"SC" | b"SCN"
            )
        {
            for fill in [true, false] {
                if state.g.rule(fill) {
                    under_rule(out, &state, fill, &mut answer);
                }
            }
        }
        true
    });
    if let Err(e) = result {
        out.refuse(
            code::NOT_READY,
            &format!("unreadable uncalled stream ({})", e.kind.code()),
            format!("obj {} {}", id.num, id.r#gen),
            Unit::Stream(id),
        );
    }
    for (form, state) in nested {
        let below = walk(
            doc,
            colors,
            out,
            form,
            state.intent.clone(),
            state.g,
            chain,
            defaults,
            depth + 1,
            limits,
            seen,
        );
        answer.refused |= below.refused;
        for (fill, on) in [true, false].into_iter().zip(below.rule) {
            if on {
                under_rule(out, &state, fill, &mut answer);
            }
        }
        out.work = out.work.saturating_add(below.after.len() as u64);
        if out.work > limits.work {
            out.refuse(
                code::LIMIT,
                "work limit exceeded",
                format!("obj {} {}", id.num, id.r#gen),
                Unit::None,
            );
            break;
        }
        for after in &below.after {
            crate::rows::steps(1);
            let fill = out.places.get(after).is_some_and(Place::fill);
            match state.set(fill) {
                InForce::Set(before, Zero::Covers) => {
                    out.dn_pairs.keep((*after, before), &mut out.stored);
                }
                InForce::Set(..) => {}
                InForce::Caller => {
                    answer.after.keep(*after, &mut out.stored);
                }
            }
        }
    }
    out.stored = out.stored.saturating_sub(waits);
    answer.refused |= out.refused != before;
    let answer = Rc::new(answer);
    seen.walked.insert(key, answer.clone());
    answer
}

/// Where a stream without calls finds a shading or a shading pattern.
struct Shaded<'a> {
    names: &'a Dict,
    dict: ResDict,
    name: &'a [u8],
    pattern: bool,
}

/// A shading that a stream without calls paints by `sh` or as a type 2 pattern: noted as the pass
/// notes one of the page. `entry`: the value under the name. `Err`: why the stream is refused.
///
#[allow(clippy::too_many_arguments)]
fn shade(
    colors: &mut Colors<'_>,
    out: &mut Collected,
    id: ObjId,
    found: Shaded<'_>,
    entry: Value,
    way: Way,
    foreign_group: bool,
    record: &OpRecord,
    limits: &Limits,
) -> Result<(), &'static str> {
    let doc = colors.doc;
    let (category, refusal): (&[u8], _) = match found.pattern {
        true => (b"Pattern", PATTERN),
        false => (b"Shading", SHADING),
    };
    let shading = match found.pattern {
        true => entry.key(b"Shading").and_then(|value| resolved(doc, value)),
        false => Some(entry.clone()),
    };
    let shading = shading.ok_or(refusal)?;
    let of = |key: &[u8]| shading.key(key).and_then(|value| resolved(doc, value));
    let space = of(b"ColorSpace").ok_or(refusal)?;
    if !translatable(doc, colors, space.object().ok_or(refusal)?, 0) {
        return Ok(());
    }
    let (space, kind) = colors.plain(&space).ok_or(refusal)?;
    // The inks step writes the shadings of its inks itself.
    if foreign_group || colors.inks.is_some() && kind == Kind::Object {
        return Err(refusal);
    }
    // The pattern holds its shading: the plan of the copies looks for holders there.
    out.region_objs.extend(entry.id());
    let (at, value) = match (shading.id(), entry.id()) {
        (Some(shading), _) => (ShadingAt::Object(shading), None),
        (None, Some(pattern)) => (ShadingAt::Pattern(pattern), None),
        (None, None) => {
            let name = Name::new(found.name);
            let at = entry_at(found.names, found.dict, category, &name);
            (at.ok_or(refusal)?, Some(entry))
        }
    };
    let known = out.shading_fits(&at, (way, kind), &space, limits.work);
    let fits = known.unwrap_or_else(|| out.tint_fits(&space, way, limits.work));
    // Past the limit the walk ends there.
    if out.work > limits.work || known == Some(true) {
        return Ok(());
    }
    if !fits {
        return Err(OTHER_WAY);
    }
    let shading_type = of(b"ShadingType").and_then(|value| value.object()?.as_int());
    let (targets, span) = (vec![(at, value)], Some(&record.span));
    noted(colors, out, id, limits, |pass| {
        pass.note_shading(targets, shading_type.unwrap_or(0), &space, way, span);
    });
    Ok(())
}

/// A tiling pattern that the stream `by` without calls paints with: its cell is a stream of its
/// own, tried apart ([`crate::calls`]), unless only a mask or a kept unit has it.
fn tiling(
    doc: &Document,
    out: &mut Collected,
    by: ObjId,
    cell: &Value,
) -> Result<(), &'static str> {
    let id = cell.stream().and(cell.id()).ok_or(PATTERN)?;
    // An uncoloured cell needs a space with a base (8.7.3.3).
    let paint = cell.key(b"PaintType").and_then(|kind| resolved(doc, kind));
    if paint.and_then(|kind| kind.object()?.as_int()) == Some(2) {
        return Err(PATTERN);
    }
    let kept = match &out.strict {
        Some(strict) => strict.got.masks.contains(&id),
        None => out.mask_streams.contains(&id) && !out.region_streams.contains(&id),
    };
    if kept {
        return Err(KEPT_BELOW);
    }
    let painted = (id, Paints::Cell);
    let paints = out.paints.entry(by).or_default();
    paints.keep(painted, &mut out.stored);
    // What a page paints here paints with the cell too.
    if out.walk_shown {
        out.lost.insert((id, Vec::new()));
        let cell = (id, out.signature);
        out.lost_cells.keep(cell, &mut out.stored);
    }
    Ok(())
}

/// An image that a root without calls draws, converted after the walks unless the page has
/// it. Returns why the stream is refused.
fn drawn_image(
    colors: &Colors<'_>,
    out: &mut Collected,
    id: ObjId,
    drawn: Drawn,
) -> Option<&'static str> {
    let masked = out.mask_images.contains(&id);
    let inks = colors.inks.as_ref();
    if out.images.contains_key(&id)
        || out.seen_images.contains(&id) && !masked
        || inks.is_some_and(|inks| inks.image(id).is_some())
    {
        return None;
    }
    if masked {
        return Some(KEPT_BELOW);
    }
    let signature = out.signature;
    let known = out.drawn_images.entry(id);
    let (first, _) = known.or_insert_with(|| (drawn.clone(), signature));
    (*first != drawn).then_some(OTHER_WAY)
}

/// `note` over `out`: what the pass notes of an object is the same for a stream without calls.
fn noted(
    colors: &mut Colors<'_>,
    out: &mut Collected,
    id: ObjId,
    limits: &Limits,
    note: impl FnOnce(&mut Pass<'_, '_>),
) {
    let mut pass = Pass::over(colors, out, limits.work, limits.memory);
    pass.within(id);
    note(&mut pass);
    let memory = pass.stopped && pass.memory_out;
    *out = pass.collected();
    if memory {
        out.refuse(
            code::LIMIT,
            "memory limit exceeded",
            format!("obj {} {}", id.num, id.r#gen),
            Unit::None,
        );
    }
}

/// The entry `name` of a category of the resource dictionary `dict`, as a value of the file.
fn entry_value(
    doc: &Document,
    places: &Places,
    dict: ResDict,
    category: &[u8],
    name: &[u8],
) -> Option<Value> {
    let resources = places.value(doc, dict)?;
    let entries = resolved(doc, resources.key(category)?)?;
    resolved(doc, entries.key(name)?)
}

/// The entry of `key` in [`Collected::taken`].
fn taken(out: &mut Collected, key: SetKey) -> &mut (bool, bool) {
    (out.taken).keep_at(key, &mut out.stored, Default::default)
}

/// The colour in force of a channel is under the rule: its setting is marked, that of the caller
/// is the matter of the caller.
fn under_rule(out: &mut Collected, state: &State, fill: bool, answer: &mut Answer) {
    match state.set(fill) {
        InForce::Set(key, Zero::Covers) => {
            out.dn_marks.keep(key, &mut out.stored);
        }
        InForce::Set(key, Zero::Leaves) => {
            out.dn_own.keep(key, &mut out.stored);
        }
        InForce::Set(_, Zero::None) => {}
        InForce::Caller => {
            let [fill_rule, stroke_rule] = &mut answer.rule;
            *(if fill { fill_rule } else { stroke_rule }) = true;
        }
    }
}

/// A form of the page that a try calls, with the forms below it: nothing is edited, since the page
/// has its colours, but the try is refused where they would be wrong for it.
fn skim(
    doc: &Document,
    out: &mut Collected,
    id: ObjId,
    (mut op, mut callers): Skim,
    depth: usize,
    limits: &Limits,
    seen: &mut Seen,
) {
    if out.work > limits.work || !(seen.skimmed).keep((id, (op, callers)), &mut out.stored) {
        return;
    }
    let place = format!("obj {} {}", id.num, id.r#gen);
    let refuse = |out: &mut Collected, kind: &str| {
        out.refuse(code::NOT_READY, kind, place.clone(), Unit::Stream(id));
    };
    let strict = out.strict.as_ref();
    let left = limits.work.saturating_sub(out.work);
    let wrapped = strict.is_some_and(|strict| strict.got.devicen.contains(&id));
    let on = |[fill, stroke, mode]: [bool; 3]| mode && (fill || stroke);
    if wrapped || on(op) {
        refuse(out, DEVICEN);
        return;
    }
    out.work = out.work.saturating_add(decode_cost(doc, id, left));
    if out.work > limits.work || depth > limits.depth {
        out.refuse(
            code::LIMIT,
            "work limit exceeded",
            place.clone(),
            Unit::None,
        );
        return;
    }
    let (own, none) = (OwnNames::of(doc, id), Dict::default());
    let resources = own.as_ref().and_then(OwnNames::read).unwrap_or(&none);
    let mut stack: Vec<Skim> = Vec::new();
    let mut nested: Vec<(ObjId, Skim)> = Vec::new();
    let (mut waits, mut deep) = (0usize, false);
    let mut found: Option<&str> = None;
    let read = each_operator(doc, OpTarget::Stream(id), &mut |record| {
        out.work += 1;
        let name = record.name.as_slice();
        let operand = named(name, &record.operands);
        let [fill_space, stroke_space] = &mut callers;
        match name {
            b"q" if stack.len() >= saves() => deep = true,
            b"q" => stack.push((op, callers)),
            b"Q" => {
                if let Some(saved) = stack.pop() {
                    (op, callers) = saved;
                }
            }
            b"gs" => {
                let read = |d: &Dict| {
                    overprint(doc, d, &mut op);
                    Some(())
                };
                let read = operand.and_then(|n| res_dict(doc, resources, b"ExtGState", n, read));
                if read.is_some() && on(op) {
                    found = Some(DEVICEN);
                }
            }
            b"rg" | b"g" | b"k" | b"cs" => *fill_space = false,
            b"RG" | b"G" | b"K" | b"CS" => *stroke_space = false,
            b"sc" | b"scn" if *fill_space => found = Some(CALLERS_SPACE),
            b"SC" | b"SCN" if *stroke_space => found = Some(CALLERS_SPACE),
            b"Tf" if type3(doc, resources, operand) => found = Some(TYPE3),
            b"Do" => {
                if let Some(n) = operand
                    && let Some(xid) =
                        name_at(doc, resources, b"XObject", n, |value| end_of(doc, value))
                    && is_form(doc, xid)
                {
                    let before = out.stored;
                    nested.keep_last((xid, (op, callers)), &mut out.stored);
                    waits = waits.saturating_add(out.stored - before);
                }
            }
            _ => {}
        }
        found.is_none() && !deep && out.work <= limits.work && out.stored <= limits.memory
    });
    if deep {
        let kind = format!("q nesting at {place}");
        out.refuse(code::LIMIT, &kind, place.clone(), Unit::None);
        return;
    }
    if read.is_err() {
        found = Some("unreadable uncalled stream");
    }
    if let Some(kind) = found {
        refuse(out, kind);
        return;
    }
    // The rest of the form was not looked at, and what waits leaves the count below. Work never
    // goes down: past it no try holds and the run ends.
    if out.stored > limits.memory {
        out.refuse(code::LIMIT, "memory limit exceeded", place, Unit::None);
        return;
    }
    for (form, state) in nested {
        skim(doc, out, form, state, depth + 1, limits, seen);
    }
    out.stored = out.stored.saturating_sub(waits);
}

/// `OP`, `op` and `OPM` of a graphics state dictionary: into `op`, `OP`, mode 1.
fn overprint(doc: &Document, state: &Dict, [fill, stroke, mode]: &mut [bool; 3]) {
    let value = |key: &[u8]| state.get(key).and_then(|v| resolve(doc, v).ok().flatten());
    let flag = |key: &[u8]| match value(key) {
        Some(Object::Bool(b)) => Some(b),
        _ => None,
    };
    // Table 57: `OP` — stroke and, without `op`, fill.
    if let Some(op) = flag(b"OP") {
        *stroke = op;
        if state.get(b"op").is_none() {
            *fill = op;
        }
    }
    if let Some(op) = flag(b"op") {
        *fill = op;
    }
    if let Some(value) = value(b"OPM").as_ref().and_then(Object::as_int) {
        *mode = value == 1;
    }
}

/// The font `name` of the resources is a Type 3 font.
fn type3(doc: &Document, resources: &Dict, name: Option<&[u8]>) -> bool {
    let subtype = |font: &Dict| Some(font.get(b"Subtype")?.as_name()? == b"Type3");
    name.and_then(|n| res_dict(doc, resources, b"Font", n, subtype)) == Some(true)
}

/// The `/Group` of the stream `id` without calls — by the value of `blend` and isolation, as in the
/// pass: `None` — a refusal at an effective group ≠ the target; `Replace` — an edit of `/CS`;
/// `Keep` — the T6 (a) chain. `defaults` — the `/Default*` in the scope (its own or the pages'): a
/// Device group under them and the `Replace` write are a refusal, as the `/Default*` rule of the
/// pass (here — by presence: a conversion in such a scope is a refusal anyway). Returns the T6 (a)
/// chain for the stream.
fn group(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    id: ObjId,
    chain: Option<bool>,
    defaults: bool,
    limits: &Limits,
) -> Option<bool> {
    let Some(raw) = dict_at(doc, id, |d| d.get(b"Group").cloned()) else {
        return chain;
    };
    // The group is read again for each stream that names it.
    let left = limits.work.saturating_sub(out.work);
    out.work = out.work.saturating_add(weight(doc, &raw, left));
    if out.work > limits.work {
        return chain;
    }
    let Some(Object::Dict(dict)) = last(doc, &raw) else {
        return chain;
    };
    let key: &[u8] = if dict.get(b"CS").is_some() {
        b"CS"
    } else {
        b"ColorSpace"
    };
    let Some(cs) = dict.get(key).and_then(|v| resolve(doc, v).ok().flatten()) else {
        return chain;
    };
    let isolated = dict
        .get(b"I")
        .and_then(|v| resolve(doc, v).ok().flatten())
        .is_some_and(|v| matches!(v, Object::Bool(true)));
    let model = colors.target.model;
    let n = model.components();
    let family = match cs.as_name() {
        Some(b"DeviceGray") => Some(1),
        Some(b"DeviceRGB") => Some(3),
        Some(b"DeviceCMYK") => Some(4),
        _ => None,
    };
    let device = family == Some(n);
    let cie = match &cs {
        Object::Array(items) => match items.first().and_then(Object::as_name) {
            Some(b"ICCBased") => items
                .get(1)
                .and_then(Object::as_ref_id)
                .and_then(|profile| {
                    let m = dict_at(doc, profile, |d| d.get(b"N").and_then(Object::as_int))
                        .and_then(|m| usize::try_from(m).ok());
                    (m == Some(n)).then(|| colors.icc_is_p(profile))
                }),
            Some(b"CalGray") if n == 1 => Some(false),
            Some(b"CalRGB" | b"Lab") if n == 3 => Some(false),
            _ => None,
        },
        _ => None,
    };
    let place = format!("obj {} {}", id.num, id.r#gen);
    let at = match end_of(doc, &raw) {
        Some(group) => (group, true),
        None => (id, false),
    };
    let blend = colors.target.blend;
    let replace = blend == Some(crate::Blend::Replace);
    if replace && !device {
        out.group_edits.insert(at, place.clone());
    }
    if !isolated {
        return chain;
    }
    if defaults && (family.is_some() || (replace && !device)) {
        out.refuse(
            code::NOT_READY,
            "group /CS under /Default*",
            place.clone(),
            Unit::Stream(id),
        );
    }
    if !device && cie != Some(true) {
        match blend {
            None => out.refuse(
                code::GROUP_SPACE,
                "group /CS other than destination",
                place.clone(),
                Unit::None,
            ),
            Some(crate::Blend::Keep) => {
                out.groups_kept.insert(at);
            }
            Some(crate::Blend::Replace) => {}
        }
    }
    cie.or(chain)
}

/// The `/XObject` forms of the resources of the stream `id`, and how many names these have.
pub(crate) fn resource_forms(doc: &Document, id: ObjId) -> (usize, Vec<ObjId>) {
    let forms = |names: &Object| {
        let names = names.as_dict()?;
        let forms = names.iter().filter_map(|(_, v)| end_of(doc, v));
        let forms = forms.filter(|form| is_form(doc, *form)).collect();
        Some((names.len(), forms))
    };
    let found = resources_at(doc, id, |resources| {
        found_at(doc, resources.get(b"XObject")?, forms)
    });
    found.unwrap_or_default()
}

/// The name that the operator `name` looks up in the resources, with its category; `None`: none, or
/// a name that needs no entry.
pub(crate) fn lookup(name: &[u8], record: &OpRecord) -> Option<(&'static [u8], Vec<u8>)> {
    let operand = named(name, &record.operands);
    let space = |name: &&[u8]| !crate::pass::inline_device(name) && *name != b"Pattern";
    let (category, found): (&'static [u8], _) = match name {
        b"cs" | b"CS" => (b"ColorSpace", operand.filter(space)),
        b"scn" | b"SCN" => (b"Pattern", operand),
        b"sh" => (b"Shading", operand),
        b"Do" => (b"XObject", operand),
        b"gs" => (b"ExtGState", operand),
        b"Tf" => (b"Font", operand),
        b"BI" => {
            let dict = record
                .inline
                .as_ref()
                .and_then(|inline| inline.dict.as_ref())?;
            let space_name = dict.get(b"CS").or_else(|| dict.get(b"ColorSpace"));
            let found = space_name.and_then(Object::as_name).filter(space);
            (b"ColorSpace", found.filter(|name| *name != b"I"))
        }
        _ => return None,
    };
    found.map(|name| (category, name.to_vec()))
}

/// The resource dictionary of the stream `id`, as in the pass: the holder is the stream (direct
/// `/Resources`) or the resource dictionary (a reference).
pub(crate) fn res_holder(doc: &Document, id: ObjId) -> Option<ResDict> {
    dict_at(doc, id, |dict| match dict.get(b"Resources")? {
        Object::Ref(resources) => Some(ResDict::object(*resources)),
        Object::Dict(_) => Some(ResDict::own(id)),
        _ => None,
    })
}

/// What `read` finds in the dictionary `name` of the category `category` (a stream: its dictionary).
fn res_dict<T>(
    doc: &Document,
    resources: &Dict,
    category: &[u8],
    name: &[u8],
    read: impl FnOnce(&Dict) -> Option<T>,
) -> Option<T> {
    name_at(doc, resources, category, name, |value| {
        match value.as_ref_id() {
            Some(id) => dict_at(doc, id, read),
            None => read(value.as_dict()?),
        }
    })
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// The `/Resources` of the stream `id` (direct or by reference).
pub(crate) fn stream_resources(doc: &Document, id: ObjId) -> Option<Dict> {
    resources_at(doc, id, |resources| Some(resources.clone()))
}

/// The `/Resources` of a stream, held and not copied.
struct OwnNames(Arc<Parsed>);

impl OwnNames {
    fn of(doc: &Document, id: ObjId) -> Option<Self> {
        let parsed = doc.get(id).ok()??;
        let Body::Stream(stream) = &parsed.body else {
            return None;
        };
        match stream.dict.get(b"Resources")? {
            value @ Object::Ref(_) => {
                let end = doc.get(end_of(doc, value)?).ok()??;
                matches!(end.body, Body::Object(_)).then_some(Self(end))
            }
            _ => Some(Self(Arc::clone(&parsed))),
        }
    }

    fn read(&self) -> Option<&Dict> {
        match &self.0.body {
            Body::Stream(stream) => stream.dict.get(b"Resources")?.as_dict(),
            Body::Object(object) => object.as_dict(),
        }
    }
}

/// What `read` finds in the `/Resources` of the stream `id`.
fn resources_at<T>(doc: &Document, id: ObjId, read: impl FnOnce(&Dict) -> Option<T>) -> Option<T> {
    let parsed = doc.get(id).ok()??;
    let Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let value = stream.dict.get(b"Resources")?;
    found_at(doc, value, |value| read(value.as_dict()?))
}

/// Whether the resources have an entry of this name with a value.
fn holds_name(doc: &Document, resources: &Dict, category: &[u8], name: &[u8]) -> bool {
    let held = |sub: &Object| match sub.as_dict()?.get(name)? {
        Object::Null => None,
        value @ Object::Ref(_) => {
            end_of(doc, value).filter(|id| matches!(doc.get(*id), Ok(Some(_))))?;
            Some(())
        }
        _ => Some(()),
    };
    // Asked at every operator: the category is not copied.
    let sub = resources.get(category);
    sub.and_then(|sub| at_end(doc, sub, held)).is_some()
}

fn entry(doc: &Document, resources: &Dict, category: &[u8], name: &[u8]) -> Option<Object> {
    name_at(doc, resources, category, name, |value| {
        found_at(doc, value, |value| Some(value.clone()))
    })
}

pub(crate) fn is_form(doc: &Document, id: ObjId) -> bool {
    let Some(parsed) = doc.get(id).ok().flatten() else {
        return false;
    };
    let Body::Stream(stream) = &parsed.body else {
        return false;
    };
    stream
        .dict
        .get(b"Subtype")
        .and_then(Object::as_name)
        .is_some_and(|n| n == b"Form")
}

/// The initial colour of an ICC-based CMYK that is P only by `override_embedded`: zeros within
/// its `/Range` (ISO 32000-2, Table 73, `CS`).
fn held_cmyk(doc: &Document, colors: &mut Colors<'_>, value: &Object) -> Option<[f64; 4]> {
    if colors.target.model != Model::Cmyk || !colors.target.override_embedded {
        return None;
    }
    let value = resolve(doc, value).ok().flatten()?;
    let Object::Array(items) = &value else {
        return None;
    };
    let family = items.first().and_then(Object::as_name);
    let profile = items.get(1).and_then(Object::as_ref_id)?;
    if family != Some(b"ICCBased") || colors.is_p_id(profile) || !colors.override_is_p() {
        return None;
    }
    let range = dict_at(doc, profile, |dict| {
        let four = dict.get(b"N").and_then(Object::as_int) == Some(4);
        let range = || resolve(doc, dict.get(b"Range")?).ok().flatten();
        four.then(range)
    })?;
    let mut initial = [0.0; 4];
    if let Some(Object::Array(range)) = range {
        let range: Vec<f64> = range.iter().filter_map(number).collect();
        for (value, bounds) in initial.iter_mut().zip(range.as_chunks::<2>().0) {
            let [low, high] = bounds;
            *value = 0f64.min(*high).max(*low);
        }
    }
    Some(initial)
}

/// The space of a named entry that the walk does not convert.
fn named_space(doc: &Document, colors: &mut Colors<'_>, value: Option<&Object>) -> Space {
    let own = match value {
        Some(Object::Name(name)) => name.as_bytes() == colors.target.model.device(),
        Some(Object::Array(items)) => match items.first().and_then(Object::as_name) {
            // One that is not P refused at its `cs`.
            Some(b"ICCBased") => true,
            Some(b"CalCMYK") => colors.target.model == Model::Cmyk,
            _ => false,
        },
        _ => false,
    };
    if own {
        Space::Other
    } else {
        Space::Stays(components(doc, value, 0))
    }
}

/// A `/Default*` maps the named space `value`: CalCMYK, which is DeviceCMYK (ISO 32000-2,
/// 8.6.5.1), and Indexed or Pattern over it or over a Device space (8.6.5.6).
fn default_maps(doc: &Document, value: &Object, depth: usize) -> bool {
    found_at(doc, value, |value| Some(default_maps_at(doc, value, depth))) == Some(true)
}

/// [`default_maps`] of a value that is no reference.
fn default_maps_at(doc: &Document, value: &Object, depth: usize) -> bool {
    let (family, base) = match value {
        Object::Name(name) => (Some(name.as_bytes()), None),
        Object::Array(items) => (items.first().and_then(Object::as_name), items.get(1)),
        _ => (None, None),
    };
    match family {
        Some(b"CalCMYK") => true,
        Some(b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK") => depth > 0,
        Some(b"Indexed" | b"Pattern") => {
            depth > 8 || base.is_some_and(|base| default_maps(doc, base, depth + 1))
        }
        _ => false,
    }
}

/// The number of components of a colour space; for Pattern, those of the base. 0: not known.
fn components(doc: &Document, value: Option<&Object>, depth: usize) -> usize {
    let read = |value: &Object| Some(components_at(doc, value, depth));
    value
        .and_then(|value| found_at(doc, value, read))
        .unwrap_or_default()
}

/// [`components`] of a value that is no reference.
fn components_at(doc: &Document, value: &Object, depth: usize) -> usize {
    let (family, items) = match value {
        Object::Name(name) => (Some(name.as_bytes()), &[][..]),
        Object::Array(items) => (items.first().and_then(Object::as_name), items.as_slice()),
        _ => (None, &[][..]),
    };
    match family {
        Some(b"DeviceGray" | b"G" | b"CalGray" | b"Indexed" | b"I" | b"Separation") => 1,
        Some(b"DeviceRGB" | b"RGB" | b"CalRGB" | b"Lab") => 3,
        Some(b"DeviceCMYK" | b"CMYK" | b"CalCMYK") => 4,
        Some(b"ICCBased") => items
            .get(1)
            .and_then(Object::as_ref_id)
            .and_then(|profile| dict_at(doc, profile, |d| d.get(b"N").and_then(Object::as_int)))
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or_default(),
        Some(b"DeviceN") => (items.get(1))
            .and_then(|names| {
                found_at(doc, names, |names| match names {
                    Object::Array(names) => Some(names.len()),
                    _ => None,
                })
            })
            .unwrap_or_default(),
        Some(b"Pattern") if depth < 8 => components(doc, items.get(1), depth + 1),
        _ => 0,
    }
}

/// The space by a resource value is convertible (or contains a convertible one).
pub(crate) fn translatable(
    doc: &Document,
    colors: &mut Colors<'_>,
    value: &Object,
    depth: usize,
) -> bool {
    if depth > 8 {
        return true;
    }
    found_at(doc, value, |value| {
        Some(translatable_at(doc, colors, value, depth))
    }) == Some(true)
}

/// [`translatable`] of a value that is no reference.
fn translatable_at(doc: &Document, colors: &mut Colors<'_>, value: &Object, depth: usize) -> bool {
    match value {
        Object::Name(n) => match n.as_bytes() {
            b"DeviceRGB" | b"RGB" => colors.target.model != Model::Rgb,
            b"DeviceCMYK" | b"CMYK" => colors.target.model != Model::Cmyk,
            _ => false,
        },
        Object::Array(items) => {
            let family = items.first().and_then(Object::as_name);
            match family {
                Some(b"ICCBased") => !items
                    .get(1)
                    .and_then(Object::as_ref_id)
                    .is_some_and(|id| colors.icc_is_p(id)),
                Some(b"CalRGB") | Some(b"CalGray") | Some(b"Lab") => true,
                Some(b"CalCMYK") => colors.target.model != Model::Cmyk,
                Some(b"Indexed") | Some(b"I") | Some(b"Pattern") => items
                    .get(1)
                    .is_some_and(|base| translatable(doc, colors, base, depth + 1)),
                Some(b"Separation") | Some(b"DeviceN") => items
                    .get(2)
                    .is_some_and(|base| translatable(doc, colors, base, depth + 1)),
                _ => false,
            }
        }
        _ => false,
    }
}
