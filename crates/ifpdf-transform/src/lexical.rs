//! Streams without calls (T9): kinds of non-printing annotations, `/D`, `/R`, unselected `/AS`,
//! forms under `Do` whose `/BBox` has no width or height, forms that the pass did not reach ([`crate::calls`]). The traversal is lexical (`edit::each_operator`)
//! with its own accounting of `q`/`Q`, `ri`, `gs`, `cs`/`CS` and nested forms; the initial state is
//! §8.4.1 (RelativeColorimetric), for a hidden form and a nested form — the caller's intent, spaces
//! and overprint ([`Caller`]).
//!
//! Converted here is DeviceRGB without `/DefaultRGB` in the scope (the Device spaces that the
//! target's model converts — DeviceRGB at CMYK and gray, DeviceCMYK at gray and RGB); the scope's
//! `/Default*`, other convertible spaces by resource name, images and `sh` in a convertible space,
//! patterns, Type 3 fonts and `sc` in the caller's convertible space — `transform.not_ready` with a
//! place (a refusal, not a half).
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_content::edit::{OpRecord, OpTarget, each_operator, resolve, resolve_dict};
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object};

use crate::Limits;
use crate::calls::{FontNames, weight};
use crate::code;
use crate::pass::{
    Collected, Colors, Drawn, Kind, Place, SetKey, Unit, at_end, bpc_key, decode_cost, end_of,
    last, place_of, rule, zero_tone,
};
use crate::plan::{Model, Overprint};

/// The space of the lexical account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Space {
    /// DeviceRGB: `sc`/`scn` are converted.
    Rgb,
    /// DeviceCMYK at a gray and RGB target: `sc`/`scn` are converted.
    Cmyk,
    /// Not convertible (or refused at its own `cs`).
    #[default]
    Other,
    /// The caller's convertible space, except DeviceRGB: `sc`/`scn` before its own `cs` —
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
    pub(crate) fn push(&mut self, id: ObjId, drawn: Drawn) {
        if self.known.entry(id).or_default().insert(drawn.clone()) {
            self.list.push((id, drawn));
        }
    }
}

/// What the pass, the walks and the merged tries have already: the streams and images of the region,
/// and those that only soft masks and kept units reach.
#[derive(Default)]
pub(crate) struct Got {
    pub region: BTreeSet<ObjId>,
    pub masks: BTreeSet<ObjId>,
}

/// The refusal of a try that draws what keeps its source colours.
pub(crate) const KEPT_BELOW: &str = "uncalled stream: an object of a soft mask or left as written";

#[derive(Clone)]
struct State {
    intent: Name,
    g: Caller,
}

/// Traversals of streams without calls, shared by all roots: a stream with the same intent, the
/// same `/Default*` and the same caller state is not traversed a second time.
pub(crate) type Seen = BTreeSet<(ObjId, Name, bool, Caller, Option<bool>)>;

/// The traversal of the stream `id` with the intent `intent` and the caller state `caller`;
/// `page_defaults` — the `/Default*` of the pages from which the stream is reachable. The work, the
/// operators and the decoded bytes, is counted in `out.work`: beyond `limits.work` the traversal ends with the refusal `pdf.limit` with
/// a place — the stream where the limit was exceeded. The forms and images that the stream only
/// names are the matter of [`crate::calls`]. `chain` — the nearest effective CIE group of
/// the traversal's model: `Some(profile P)`.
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
) {
    if out.work > limits.work {
        return;
    }
    // A try: what the page has is not read again, whatever the state here; what only a mask or a
    // kept unit has keeps its source colours.
    if let Some(strict) = out.strict.as_ref().filter(|_| depth > 0) {
        if strict.got.region.contains(&id) {
            return;
        }
        if strict.got.masks.contains(&id) || out.unconverted.stream(id) {
            let place = format!("obj {} {}", id.num, id.r#gen);
            out.refuse(code::NOT_READY, KEPT_BELOW, place, Unit::Stream(id));
            return;
        }
    }
    // A kept stream is left as written, as a stream of a mask.
    if out.unconverted.stream(id) {
        out.mask_streams.insert(id);
        return;
    }
    if depth > limits.depth {
        out.refuse(
            code::LIMIT,
            "form nesting",
            format!("obj {} {}", id.num, id.r#gen),
            Unit::None,
        );
        return;
    }
    if !seen.insert((id, intent.clone(), page_defaults, caller, chain)) {
        return;
    }
    let left = limits.work.saturating_sub(out.work);
    out.work = out.work.saturating_add(decode_cost(doc, id, left));
    if out.work > limits.work {
        out.refuse(
            code::LIMIT,
            "work limit exceeded",
            format!("obj {} {}", id.num, id.r#gen),
            Unit::None,
        );
        return;
    }
    out.walked.push((id, out.signature));
    out.foreign_streams.insert(id);
    // The names of a glyph are those of its font (ISO 32000-2, 9.6.4).
    let glyph = out.strict.as_ref().filter(|_| depth == 0);
    let glyph = glyph.and_then(|strict| strict.font.clone());
    let own;
    let (dict, resources) = match &glyph {
        Some(font) => (font.dict, &font.names),
        None => {
            own = stream_resources(doc, id).unwrap_or_default();
            (res_holder(doc, id), &own)
        }
    };
    // The region of the copies: a converted stream draws the copies of the region.
    out.region_streams.insert(id);
    out.region_objs.extend(dict.map(|dict| dict.holder));
    let sub = |category: &[u8]| {
        resources
            .get(category)
            .and_then(|v| resolve_dict(doc, v).ok().flatten())
            .unwrap_or_default()
    };
    let spaces = sub(b"ColorSpace");
    let xobjects = sub(b"XObject");
    let own_defaults = [&b"DefaultRGB"[..], b"DefaultGray", b"DefaultCMYK"]
        .iter()
        .any(|k| spaces.get(k).is_some());
    let defaults = own_defaults || page_defaults;
    let chain = group(doc, colors, out, id, chain, defaults, limits);
    let keep_blend = colors.target.blend == Some(crate::Blend::Keep);
    let rgb = Arc::new(ColorSpace::DeviceRGB);
    let cmyk = Arc::new(ColorSpace::DeviceCMYK);
    let model = colors.target.model;
    let rgb_translated = model != Model::Rgb;
    let cmyk_translated = model != Model::Cmyk;
    let mut stack: Vec<State> = Vec::new();
    let mut state = State { intent, g: caller };
    let mut nested: Vec<(ObjId, Name, Caller)> = Vec::new();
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
        let name = record.name.as_slice();
        let fill = matches!(name, b"rg" | b"g" | b"k" | b"cs" | b"sc" | b"scn");
        let numbers: Vec<f64> = record.operands.iter().filter_map(number).collect();
        let place = place_of(&record.span);
        let refuse = |out: &mut Collected, kind: &str| {
            out.refuse(code::NOT_READY, kind, place.clone(), Unit::Stream(id));
        };
        let edit_place = |out: &mut Collected,
                          colors: &mut Colors<'_>,
                          st: &State,
                          space: &Arc<ColorSpace>,
                          comps: &[f64]| {
            if defaults {
                refuse(out, "uncalled stream under /Default*");
                return;
            }
            if keep_blend && chain == Some(false) {
                out.refuse(
                    code::GROUP_SPACE,
                    "Keep: CIE group /CS ≠ destination",
                    place.clone(),
                    Unit::None,
                );
                return;
            }
            let way = colors.way(&st.intent, st.g.bpc);
            match rule(
                colors,
                name,
                &record.operands,
                space,
                comps,
                Kind::Translate,
                way,
            ) {
                Ok(edit) => {
                    let flag = if fill { st.g.op_fill } else { st.g.op_stroke };
                    if model == Model::Cmyk
                        && flag
                        && st.g.opm
                        && zero_tone(&edit, comps, Kind::Translate)
                    {
                        match colors.target.overprint {
                            Overprint::Visible => {
                                refuse(out, "overprint mode 1 with zero tone (DeviceN)")
                            }
                            Overprint::Gs => out.opm_zero += 1,
                        }
                    }
                    let entry = out
                        .places
                        .entry(SetKey(record.span))
                        .or_insert_with(|| Place {
                            name: name.to_vec(),
                            operands: record.operands.clone(),
                            painted: BTreeSet::new(),
                            unpainted: BTreeSet::new(),
                            also: BTreeSet::new(),
                        });
                    entry.painted.insert(edit);
                }
                Err(message) => refuse(out, &message),
            }
        };
        let operand = record.operands.first().and_then(Object::as_name);
        // A name that is not found: a viewer may look it up elsewhere (7.8.3), so the stream may stay
        // unconverted in part.
        if let Some((category, wanted)) = lookup(name, &record)
            && !holds_name(doc, resources, category, &wanted)
        {
            out.missing.insert(id);
        }
        match name {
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
                if let Some(d) = operand.and_then(|n| res_dict(doc, resources, b"ExtGState", n)) {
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
                    let value =
                        |key: &[u8]| d.get(key).and_then(|v| resolve(doc, v).ok().flatten());
                    let flag = |key: &[u8]| match value(key) {
                        Some(Object::Bool(b)) => Some(b),
                        _ => None,
                    };
                    // Table 57: `OP` — stroke and, without `op`, fill.
                    if let Some(op) = flag(b"OP") {
                        state.g.op_stroke = op;
                        if d.get(b"op").is_none() {
                            state.g.op_fill = op;
                        }
                    }
                    if let Some(op) = flag(b"op") {
                        state.g.op_fill = op;
                    }
                    if let Some(mode) = value(b"OPM").as_ref().and_then(Object::as_int) {
                        state.g.opm = mode == 1;
                    }
                }
            }
            b"rg" | b"RG" if rgb_translated => {
                edit_place(out, colors, &state, &rgb, &numbers);
                if fill {
                    state.g.fill = Space::Rgb;
                } else {
                    state.g.stroke = Space::Rgb;
                }
            }
            b"k" | b"K" if cmyk_translated => {
                edit_place(out, colors, &state, &cmyk, &numbers);
                if fill {
                    state.g.fill = Space::Cmyk;
                } else {
                    state.g.stroke = Space::Cmyk;
                }
            }
            b"g" | b"G" | b"k" | b"K" | b"rg" | b"RG" => {
                if defaults {
                    refuse(out, "uncalled stream under /Default*");
                }
                if fill {
                    state.g.fill = Space::Other;
                } else {
                    state.g.stroke = Space::Other;
                }
            }
            b"cs" | b"CS" => {
                let space = match operand {
                    Some(b"DeviceRGB") if rgb_translated => {
                        edit_place(out, colors, &state, &rgb, &[0.0, 0.0, 0.0]);
                        Space::Rgb
                    }
                    Some(b"DeviceCMYK") if cmyk_translated => {
                        edit_place(out, colors, &state, &cmyk, &[0.0, 0.0, 0.0, 1.0]);
                        Space::Cmyk
                    }
                    Some(b"DeviceGray") | Some(b"DeviceCMYK") | Some(b"DeviceRGB") => {
                        if defaults {
                            refuse(out, "uncalled stream under /Default*");
                        }
                        Space::Other
                    }
                    Some(b"Pattern") | None => Space::Other,
                    Some(other) => {
                        // Spot colourants: an entry that the spot colourants step replaces —
                        // without colour rules; any `/Default*` of the scope is a refusal (to be
                        // safe).
                        let replaced =
                            dict.map(|dict| (dict, Name::new(other))).and_then(|entry| {
                                colors
                                    .inks
                                    .as_mut()
                                    .and_then(|inks| inks.output(doc, &entry))
                            });
                        if replaced.is_some() {
                            if defaults {
                                refuse(out, "inks under /Default*");
                            }
                        } else if let Some(value) = entry(doc, resources, b"ColorSpace", other)
                            && translatable(doc, colors, &value, 0)
                        {
                            refuse(out, "uncalled stream: named color space");
                        }
                        Space::Other
                    }
                };
                if fill {
                    state.g.fill = space;
                } else {
                    state.g.stroke = space;
                }
            }
            b"sc" | b"scn" | b"SC" | b"SCN" => {
                let current = if fill { state.g.fill } else { state.g.stroke };
                if record.operands.last().and_then(Object::as_name).is_some() {
                    // A pattern: the cells and shadings of patterns are other steps.
                    refuse(out, "uncalled stream: pattern");
                } else {
                    match current {
                        Space::Rgb => edit_place(out, colors, &state, &rgb, &numbers),
                        Space::Cmyk => edit_place(out, colors, &state, &cmyk, &numbers),
                        Space::Translated => refuse(out, "uncalled stream: caller's color space"),
                        Space::Other => {}
                    }
                }
            }
            b"sh" => {
                let space = operand
                    .and_then(|n| res_dict(doc, resources, b"Shading", n))
                    .and_then(|d| d.get(b"ColorSpace").cloned());
                if defaults || space.is_none_or(|s| translatable(doc, colors, &s, 0)) {
                    refuse(out, "uncalled stream: shading");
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
                        other => entry(doc, resources, b"ColorSpace", other)
                            .is_none_or(|v| translatable(doc, colors, &v, 0)),
                    },
                    other => translatable(doc, colors, other, 0),
                });
                if !mask && (defaults || translated) {
                    refuse(out, "image");
                }
            }
            b"Do" => {
                if let Some(n) = operand
                    && let Some(xid) = xobjects.get(n).and_then(|value| end_of(doc, value))
                {
                    if is_form(doc, xid) {
                        nested.push((xid, state.intent.clone(), state.g));
                    } else if let Some(d) = stream_dict(doc, xid)
                        && d.get(b"Subtype")
                            .and_then(Object::as_name)
                            .is_some_and(|s| s == b"Image")
                    {
                        out.lexical_images.insert(xid);
                        // A try converts the image as a called one ([`crate::calls`]).
                        if let Some(strict) = &mut out.strict {
                            strict.images.push(xid, (state.intent.clone(), state.g.bpc));
                            return true;
                        }
                        // A stencil is painted with the current fill: its setting is converted
                        // or refuses itself.
                        let mask = d
                            .get(b"ImageMask")
                            .and_then(|v| resolve(doc, v).ok().flatten())
                            == Some(Object::Bool(true));
                        let space = d.get(b"ColorSpace").cloned();
                        if !mask
                            && (defaults || space.is_none_or(|s| translatable(doc, colors, &s, 0)))
                        {
                            refuse(out, "uncalled stream: image");
                        }
                    }
                }
            }
            b"Tf" => {
                let type3 = operand
                    .and_then(|n| res_dict(doc, resources, b"Font", n))
                    .and_then(|d| {
                        d.get(b"Subtype")
                            .and_then(Object::as_name)
                            .map(|s| s == b"Type3")
                    })
                    .unwrap_or(false);
                if type3 {
                    refuse(out, "uncalled stream: Type 3 font");
                }
            }
            _ => {}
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
    for (form, intent, caller) in nested {
        walk(
            doc,
            colors,
            out,
            form,
            intent,
            caller,
            chain,
            defaults,
            depth + 1,
            limits,
            seen,
        );
    }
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
    let Some(raw) = stream_dict(doc, id).and_then(|d| d.get(b"Group").cloned()) else {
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
                    let m = stream_dict(doc, profile)
                        .and_then(|d| d.get(b"N").and_then(Object::as_int))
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

/// The `/XObject` forms of the resources of the stream `id`.
pub(crate) fn resource_forms(doc: &Document, id: ObjId) -> Vec<ObjId> {
    stream_resources(doc, id)
        .and_then(|r| {
            r.get(b"XObject")
                .and_then(|v| resolve_dict(doc, v).ok().flatten())
        })
        .map(|x| {
            x.iter()
                .filter_map(|(_, v)| end_of(doc, v))
                .filter(|f| is_form(doc, *f))
                .collect()
        })
        .unwrap_or_default()
}

/// The dictionary of the object `id`: a stream dictionary or the dictionary itself.
fn stream_dict(doc: &Document, id: ObjId) -> Option<Dict> {
    let parsed = doc.get(id).ok()??;
    match &parsed.body {
        Body::Stream(stream) => Some(stream.dict.clone()),
        Body::Object(object) => resolve_dict(doc, object).ok().flatten(),
    }
}

/// The name that the operator `name` looks up in the resources, with its category; `None`: none, or
/// a name that needs no entry.
pub(crate) fn lookup(name: &[u8], record: &OpRecord) -> Option<(&'static [u8], Vec<u8>)> {
    let last = record.operands.last().and_then(Object::as_name);
    let first = record.operands.first().and_then(Object::as_name);
    let space = |name: &&[u8]| !crate::pass::inline_device(name) && *name != b"Pattern";
    let (category, found): (&'static [u8], _) = match name {
        b"cs" | b"CS" => (b"ColorSpace", first.filter(space)),
        b"scn" | b"SCN" => (b"Pattern", last),
        b"sh" => (b"Shading", first),
        b"Do" => (b"XObject", first),
        b"gs" => (b"ExtGState", first),
        b"Tf" => (b"Font", first),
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
pub(crate) fn res_holder(doc: &Document, id: ObjId) -> Option<crate::pass::ResDict> {
    let dict = stream_dict(doc, id)?;
    let holder = match dict.get(b"Resources")? {
        Object::Ref(resources) => crate::pass::ResDict {
            holder: *resources,
            indirect: true,
        },
        Object::Dict(_) => crate::pass::ResDict {
            holder: id,
            indirect: false,
        },
        _ => return None,
    };
    Some(holder)
}

/// The resource dictionary `name` of the category `category` (a stream — its dictionary).
fn res_dict(doc: &Document, resources: &Dict, category: &[u8], name: &[u8]) -> Option<Dict> {
    let sub = resources
        .get(category)
        .and_then(|v| resolve_dict(doc, v).ok().flatten())?;
    let value = sub.get(name)?;
    match value.as_ref_id() {
        Some(id) => stream_dict(doc, id),
        None => resolve_dict(doc, value).ok().flatten(),
    }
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
    let parsed = doc.get(id).ok()??;
    let Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let value = stream.dict.get(b"Resources")?;
    resolve_dict(doc, value).ok().flatten()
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
    let sub = resources
        .get(category)
        .and_then(|v| resolve_dict(doc, v).ok().flatten())?;
    let value = sub.get(name)?.clone();
    resolve(doc, &value).ok().flatten()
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
    let value = resolve(doc, value).ok().flatten().unwrap_or(Object::Null);
    match &value {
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
