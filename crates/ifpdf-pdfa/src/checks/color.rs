//! The P3a-2 colour rules by the result of the pass.
//!
//!
//! - Used colour objects — spaces, images, shadings, shading patterns — are traversed with the
//!   nested ones (T60): each indirect object and its mask of the Device families inside — once; a
//!   use intersects the mask with the mask of the streams (`Spread`, T61), there are no 'object ×
//!   stream' pairs.
//! - An ICC profile — the first 128 bytes of the decompressed stream, once per stream; the
//!   decompression call has its own budget ([`ICC_BUDGET`]).
//! - The Device colour of streams and objects — by the intent (T62); OPM (6.2.4.2-2); spot
//!   colourants (T64); JPX (T65); page transparency (T66).
//!
//! A budget step — per space node, DeviceN name and `/Colorants` entry, T64 comparison node and JPX
//! box; when the budget is exhausted — the undecided rules are 'unchecked' (`Engine`).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_conform::{Cause, Place};
use ifpdf_cos::{Dict, ErrorKind, ObjId, Object, Stream};
use ifpdf_model::Category;

use super::content::{
    Family, Halt, Key, Pass, Skipped, Spread, Target, Used, color_rules, describe, device_family,
    place,
};
use super::objects::text;
use super::{Ctx, Got, Intent, Silent, Stop};

/// The decompression budget of the ICC profile header per call: the first piece of `ifpdf-cos`
/// decompression.
pub(crate) const ICC_BUDGET: usize = 8192;

/// The ICC profile header (ICC.1, 7.2).
const HEADER: usize = 128;

/// Nesting limit of colour spaces in one walk (base of Indexed and Pattern, alternate of
/// Separation and DeviceN, `/Process /ColorSpace`, `/Colorants`). A valid space nests a few
/// levels (ISO 32000-1, 8.6.6.3: the base of Indexed is neither Indexed nor Pattern).
const SPACE_DEPTH: usize = 32;

/// Nesting limit of objects compared by value (T64, 6.2.4.4-2): past it the comparison is not
/// decided and the rule is "unchecked" (`File`).
const EQUAL_DEPTH: usize = 32;

/// Names held until the end of the check.
type Names = BTreeSet<Arc<[u8]>>;

/// The process components of DeviceN (ISO 32000-1, 8.6.6.4).
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// The tails of the P3a-2 rules of the part; `None` — the part has no rules.
struct Tails {
    icc: &'static str,
    icc_n: Option<&'static str>,
    opm: Option<&'static str>,
    /// Device colour: Gray, RGB, CMYK.
    device: [&'static str; 3],
    inks: &'static str,
    ink_limit: usize,
    colorants: Option<&'static str>,
    same: Option<&'static str>,
    /// JPX: channels, APPROX, METH, CIEJab, depth.
    jpx: Option<[&'static str; 5]>,
    group: Option<&'static str>,
}

fn tails(number: u8) -> Tails {
    if number == 1 {
        Tails {
            icc: "6.2.3.2-1",
            icc_n: Some("6.2.3.2-2"),
            opm: None,
            device: ["6.2.3.3-3", "6.2.3.3-1", "6.2.3.3-2"],
            inks: "6.1.12-9",
            ink_limit: 8,
            colorants: None,
            same: None,
            jpx: None,
            group: None,
        }
    } else {
        Tails {
            icc: "6.2.4.2-1",
            icc_n: None,
            opm: Some("6.2.4.2-2"),
            device: ["6.2.4.3-4", "6.2.4.3-2", "6.2.4.3-3"],
            inks: "6.1.13-9",
            ink_limit: 32,
            colorants: Some("6.2.4.4-1"),
            same: Some("6.2.4.4-2"),
            jpx: Some([
                "6.2.8.3-1",
                "6.2.8.3-2",
                "6.2.8.3-3",
                "6.2.8.3-4",
                "6.2.8.3-5",
            ]),
            group: Some("6.2.10-2"),
        }
    }
}

impl Tails {
    /// The Device colour rule of a family.
    fn device(&self, family: Family) -> &'static str {
        let [gray, rgb, cmyk] = self.device;
        match family {
            Family::Gray => gray,
            Family::Rgb => rgb,
            Family::Cmyk => cmyk,
        }
    }
}

/// A big-endian number of 2 bytes at `at`.
fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

/// A big-endian number of 4 bytes at `at`.
fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn family_name(family: Family) -> &'static str {
    match family {
        Family::Gray => "DeviceGray",
        Family::Rgb => "DeviceRGB",
        Family::Cmyk => "DeviceCMYK",
    }
}

/// Masks counted, profiles read, Separation compared with the name's representative.
///
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Counts {
    pub masks: u64,
    pub profiles: u64,
    pub compares: u64,
}

/// The place of a used object: the set key and the first page.
#[derive(Clone)]
struct At<'k> {
    key: &'k Key,
    page: usize,
}

impl At<'_> {
    /// [`Key::place`].
    fn place(&self) -> Place {
        self.key.place(Some(self.page))
    }

    /// The place of a nested indirect object `id`.
    fn object(&self, id: ObjId) -> Place {
        Place {
            page: u32::try_from(self.page).ok(),
            object: Some(id),
            span: None,
            key: None,
        }
    }
}

/// The judging state.
struct Judge {
    tails: Tails,
    rules: &'static [&'static str],
    skipped: Skipped,
    /// The budget is exhausted.
    out: bool,
    /// Masks of the Device families of indirect colour objects (T60): once per object.
    masks: BTreeMap<ObjId, u8>,
    /// Objects on the traversal path — a reference cycle gives an empty mask.
    path: BTreeSet<ObjId>,
    /// Nesting of [`Judge::space`] calls now; past [`SPACE_DEPTH`] the walk stops.
    depth: usize,
    /// ICC profiles already judged.
    profiles: BTreeSet<ObjId>,
    /// Separation by name: the representative — the alternate and the function (T64).
    separations: BTreeMap<Vec<u8>, (Object, Object)>,
    /// The `/Components` of NChannel spaces by what the innermost reference on the way to them leads to
    /// and the number of keys from there; spaces direct all the way are not here.
    components: BTreeMap<(ObjId, u8), Arc<Names>>,
    /// The names of all `/Components` read, each once.
    names: Names,
    /// `/Default*` entries judged as having replaced spaces inside objects.
    defaults: BTreeSet<Key>,
    counts: Counts,
}

impl Judge {
    /// A budget step; exhausted — all rules are `unchecked` (`Engine`) once.
    fn spend(&mut self, cx: &mut Ctx<'_>, steps: u64) -> bool {
        if self.out {
            return false;
        }
        if cx.spend(steps) {
            return true;
        }
        self.out = true;
        cx.exhausted(self.rules, "colour rules");
        false
    }

    fn fail(cx: &mut Ctx<'_>, tail: Option<&str>, place: Place, text: String) {
        if let Some(tail) = tail {
            cx.fail(tail, place, text);
        }
    }

    /// The mask of the Device families of space `object` with the nested ones; on the way — ICC
    /// profiles, DeviceN and Separation. Spaces nested deeper than [`SPACE_DEPTH`] are not walked:
    /// the colour rules are "unchecked" (`File`), the stack stays bounded (principle 7).
    fn space(&mut self, cx: &mut Ctx<'_>, object: &Object, at: &At<'_>) -> u8 {
        if !self.spend(cx, 1) {
            return 0;
        }
        if self.depth >= SPACE_DEPTH {
            for &rule in self.rules {
                self.skipped.add(
                    rule,
                    || format!("colour spaces nested deeper than {SPACE_DEPTH}"),
                    Cause::File,
                );
            }
            return 0;
        }
        self.depth += 1;
        let mask = match object {
            Object::Ref(id) => self.space_ref(cx, *id, at),
            Object::Name(name) => device_family(name.as_bytes(), false).map_or(0, Family::bit),
            Object::Array(items) => self.array(cx, items, at),
            _ => 0,
        };
        self.depth -= 1;
        mask
    }

    fn space_ref(&mut self, cx: &mut Ctx<'_>, id: ObjId, at: &At<'_>) -> u8 {
        if let Some(mask) = self.masks.get(&id) {
            return *mask;
        }
        // The space is the object at the end of the references; a chain that loops is none.
        let Some(id) = cx.end_of(&Object::Ref(id)) else {
            return 0;
        };
        if let Some(mask) = self.masks.get(&id) {
            return *mask;
        }
        if !self.path.insert(id) {
            return 0;
        }
        let got = cx.load(id, self.rules);
        let mask = match got.as_ref().and_then(Got::object) {
            Some(Object::Array(items)) => self.array(cx, items, at),
            Some(Object::Name(name)) => {
                device_family(name.as_bytes(), false).map_or(0, Family::bit)
            }
            _ => 0,
        };
        self.path.remove(&id);
        self.masks.insert(id, mask);
        self.counts.masks += 1;
        mask
    }

    fn array(&mut self, cx: &mut Ctx<'_>, items: &[Object], at: &At<'_>) -> u8 {
        let Some(family) = cx.name_of(items.first(), self.rules) else {
            return 0;
        };
        match family.as_slice() {
            b"ICCBased" => {
                if let Some(id) = items.get(1).and_then(|item| cx.end_of(item)) {
                    self.profile(cx, id, at);
                }
                0
            }
            b"Indexed" | b"I" | b"Pattern" => {
                items.get(1).map_or(0, |base| self.space(cx, base, at))
            }
            b"Separation" => {
                let mask = items
                    .get(2)
                    .map_or(0, |alternate| self.space(cx, alternate, at));
                self.separation(cx, items, at);
                mask
            }
            b"DeviceN" => self.device_n(cx, items, at),
            name => device_family(name, false).map_or(0, Family::bit),
        }
    }

    /// The ICC profile `id` (T9; part 1 — also `/N`, 6.2.3.2-2): once per stream.
    fn profile(&mut self, cx: &mut Ctx<'_>, id: ObjId, at: &At<'_>) {
        if !self.profiles.insert(id) {
            return;
        }
        self.counts.profiles += 1;
        let tails = [Some(self.tails.icc), self.tails.icc_n];
        let rules: Vec<&str> = tails.iter().flatten().copied().collect();
        let place = at.object(id);
        let Some(got) = cx.load(id, &rules) else {
            return;
        };
        let Some(stream) = got.stream() else {
            Self::fail(
                cx,
                Some(self.tails.icc),
                place,
                "ICCBased profile is not a stream".to_owned(),
            );
            return;
        };
        let header = match icc_header(cx, id, stream) {
            Ok(header) => header,
            Err(stop) => {
                for rule in rules {
                    self.skipped.add(rule, || stop.reason.clone(), stop.cause);
                }
                return;
            }
        };
        let n = cx.value(&stream.dict, b"N", &rules).and_then(|n| n.int());
        self.judge_profile(cx, &header, Some(n), || place.clone());
    }

    /// The profile header `header`; `n` — the stream's `/N` (`None` — not judged: the profile in
    /// the `colr` of a JPX).
    fn judge_profile(
        &mut self,
        cx: &mut Ctx<'_>,
        header: &[u8],
        n: Option<Option<i64>>,
        place: impl Fn() -> Place,
    ) {
        let full = header.len() >= HEADER;
        let class = header.get(12..16).unwrap_or_default();
        let space = header.get(16..20).unwrap_or_default();
        let major = header.get(8).copied().unwrap_or(0);
        let limit = if cx.number == 1 { 3 } else { 5 };
        if !full
            || !matches!(class, b"prtr" | b"mntr" | b"scnr" | b"spac")
            || !matches!(space, b"GRAY" | b"RGB " | b"CMYK" | b"Lab ")
            || major >= limit
        {
            Self::fail(
                cx,
                Some(self.tails.icc),
                place(),
                format!(
                    "ICC profile: header bytes {}, class '{}', colour space '{}', version {major}",
                    header.len().min(HEADER),
                    String::from_utf8_lossy(class),
                    String::from_utf8_lossy(space)
                ),
            );
        }
        if let (Some(rule), Some(n)) = (self.tails.icc_n, n) {
            let channels = if full { channels(space) } else { None };
            if n.is_none() || channels.is_none() || n != channels {
                Self::fail(
                    cx,
                    Some(rule),
                    place(),
                    format!(
                        "/N {} with {} profile channels",
                        n.map_or_else(|| "none".to_owned(), |n| n.to_string()),
                        channels.map_or_else(|| "unknown".to_owned(), |c| c.to_string())
                    ),
                );
            }
        }
    }

    /// Separation (T64, 6.2.4.4-2): the first per name is the representative, each next one is
    /// compared with it once (an indirect object is traversed once).
    fn separation(&mut self, cx: &mut Ctx<'_>, items: &[Object], at: &At<'_>) {
        let Some(rule) = self.tails.same else {
            return;
        };
        let (Some(name), Some(alternate), Some(tint)) = (
            cx.name_of(items.get(1), &[rule]),
            items.get(2),
            items.get(3),
        ) else {
            return;
        };
        let Some((first_alternate, first_tint)) = self.separations.get(&name).cloned() else {
            self.separations
                .insert(name, (alternate.clone(), tint.clone()));
            return;
        };
        self.counts.compares += 1;
        let same = match self.equal(cx, &first_alternate, alternate, 0) {
            Some(true) => self.equal(cx, &first_tint, tint, 0),
            other => other,
        };
        if same == Some(false) {
            Self::fail(
                cx,
                Some(rule),
                at.place(),
                format!(
                    "Separation /{}: alternate or tintTransform not as in the first",
                    text(&name)
                ),
            );
        }
    }

    /// Equality by value (T64): references removed, directness does not matter; streams — the
    /// dictionary without `/Length`, `/Filter`, `/DecodeParms`, `/DL`, and the decompressed data
    /// (with the same filters and equal raw bytes — without decompression). `None` — not decided.
    fn equal(&mut self, cx: &mut Ctx<'_>, a: &Object, b: &Object, depth: usize) -> Option<bool> {
        if !self.spend(cx, 1) {
            return None;
        }
        if depth > EQUAL_DEPTH {
            if let Some(rule) = self.tails.same {
                self.skipped.add(
                    rule,
                    || format!("objects compared by value nested deeper than {EQUAL_DEPTH}"),
                    Cause::File,
                );
            }
            return None;
        }
        if let (Object::Ref(x), Object::Ref(y)) = (a, b)
            && x == y
        {
            return Some(true);
        }
        let rules: Vec<&str> = self.tails.same.into_iter().collect();
        if matches!(a, Object::Ref(_)) || matches!(b, Object::Ref(_)) {
            let (a, left) = cx.open(a, &rules)?;
            let (b, right) = cx.open(b, &rules)?;
            if a.is_some() && a == b {
                return Some(true);
            }
            return match (left.stream(), right.stream()) {
                (Some(x), Some(y)) => self.streams_equal(cx, (a, x), (b, y), depth),
                (None, None) => match (left.object(), right.object()) {
                    (Some(x), Some(y)) => self.equal(cx, x, y, depth + 1),
                    _ => Some(false),
                },
                _ => Some(false),
            };
        }
        match (a, b) {
            (Object::Array(x), Object::Array(y)) => {
                if x.len() != y.len() {
                    return Some(false);
                }
                for (x, y) in x.iter().zip(y) {
                    if self.equal(cx, x, y, depth + 1)? {
                        continue;
                    }
                    return Some(false);
                }
                Some(true)
            }
            (Object::Dict(x), Object::Dict(y)) => self.dicts_equal(cx, x, y, &[], depth),
            (x, y) => Some(x == y),
        }
    }

    fn dicts_equal(
        &mut self,
        cx: &mut Ctx<'_>,
        x: &Dict,
        y: &Dict,
        skip: &[&[u8]],
        depth: usize,
    ) -> Option<bool> {
        let keys = |dict: &Dict| -> Vec<Vec<u8>> {
            dict.iter()
                .map(|(key, _)| key.as_bytes().to_vec())
                .filter(|key| !skip.contains(&key.as_slice()))
                .collect()
        };
        let (left, right) = (keys(x), keys(y));
        if left.len() != right.len() {
            return Some(false);
        }
        for key in left {
            let (Some(a), Some(b)) = (x.get(&key), y.get(&key)) else {
                return Some(false);
            };
            if !self.equal(cx, a, b, depth + 1)? {
                return Some(false);
            }
        }
        Some(true)
    }

    fn streams_equal(
        &mut self,
        cx: &mut Ctx<'_>,
        (a, x): (Option<ObjId>, &Stream),
        (b, y): (Option<ObjId>, &Stream),
        depth: usize,
    ) -> Option<bool> {
        const SKIP: [&[u8]; 4] = [b"Length", b"Filter", b"DecodeParms", b"DL"];
        if !self.dicts_equal(cx, &x.dict, &y.dict, &SKIP, depth)? {
            return Some(false);
        }
        if x.dict.get(b"Filter") == y.dict.get(b"Filter")
            && x.dict.get(b"DecodeParms") == y.dict.get(b"DecodeParms")
            && raw(x) == raw(y)
        {
            return Some(true);
        }
        let rule = self.tails.same?;
        let mut data = Vec::with_capacity(2);
        for (id, stream) in [(a, x), (b, y)] {
            let id = id.unwrap_or(ObjId::new(0, 0));
            let cap = cx.work.left();
            match cx.unpack(id, stream, cap) {
                Ok(bytes) => data.push(bytes),
                Err(stop) => {
                    self.skipped.add(rule, || stop.reason.clone(), stop.cause);
                    return None;
                }
            }
        }
        Some(data.first() == data.get(1))
    }

    /// `name` as it is held until the end of the check: one copy of each text, paid for by its
    /// length, 64 bytes a step; `None` — the budget is exhausted.
    fn name(&mut self, cx: &mut Ctx<'_>, name: &[u8]) -> Option<Arc<[u8]>> {
        if let Some(known) = self.names.get(name) {
            return Some(Arc::clone(known));
        }
        let steps = u64::try_from(name.len() / 64).unwrap_or(u64::MAX);
        if !self.spend(cx, steps) {
            return None;
        }
        crate::tally::add("component bytes", name.len());
        let name: Arc<[u8]> = Arc::from(name);
        self.names.insert(Arc::clone(&name));
        Some(name)
    }

    /// DeviceN and NChannel (T64): the number of colourants (6.1.13-9), spot colourants in
    /// `/Colorants` (6.2.4.4-1); nested — the alternate, `/Colorants`, `/Process /ColorSpace`.
    fn device_n(&mut self, cx: &mut Ctx<'_>, items: &[Object], at: &At<'_>) -> u8 {
        let rules = self.rules;
        let names_got = items.get(1).and_then(|names| cx.read(names, rules));
        let names: &[Object] = names_got.as_ref().and_then(Got::array).unwrap_or_default();
        if names.len() > self.tails.ink_limit {
            Self::fail(
                cx,
                Some(self.tails.inks),
                at.place(),
                format!(
                    "DeviceN: {} colourants, more than {}",
                    names.len(),
                    self.tails.ink_limit
                ),
            );
        }
        let mut mask = items
            .get(2)
            .map_or(0, |alternate| self.space(cx, alternate, at));
        let attrs_got = items.get(4).and_then(|attrs| cx.read(attrs, rules));
        let attrs = attrs_got.as_ref().and_then(Got::dict);
        let nchannel = attrs
            .and_then(|attrs| cx.name_of(attrs.get(b"Subtype"), rules))
            .is_some_and(|kind| kind == b"NChannel");
        let colorants_got = attrs.and_then(|attrs| cx.value(attrs, b"Colorants", rules));
        let colorants = colorants_got.as_ref().and_then(Got::dict);
        let process_got = attrs.and_then(|attrs| cx.value(attrs, b"Process", rules));
        let process = process_got.as_ref().and_then(Got::dict);
        let components_got = process.and_then(|process| cx.value(process, b"Components", rules));
        let components: &[Object] = components_got
            .as_ref()
            .and_then(Got::array)
            .unwrap_or_default();
        if let Some(rule) = self.tails.colorants {
            let mut missing: Option<Vec<u8>> = None;
            let process_names = if nchannel {
                // What the innermost reference leads to, with the keys from there to the names.
                let written = process.and_then(|process| process.get(b"Components"));
                let below = attrs.and_then(|attrs| attrs.get(b"Process"));
                let ways = [(written, 0), (below, 1), (items.get(4), 2)];
                let mut ways = ways.into_iter();
                let way = ways.find_map(|(object, keys)| Some((cx.end_of(object?)?, keys)));
                match way.and_then(|way| self.components.get(&way)) {
                    Some(known) => Arc::clone(known),
                    None => {
                        let count = u64::try_from(components.len()).unwrap_or(u64::MAX);
                        if !self.spend(cx, count) {
                            return mask;
                        }
                        crate::tally::add("components", components.len());
                        let mut names = Names::new();
                        for item in components {
                            let got = cx.read(item, rules);
                            let Some(name) = got.as_ref().and_then(Got::name) else {
                                continue;
                            };
                            let Some(name) = self.name(cx, name) else {
                                return mask;
                            };
                            names.insert(name);
                        }
                        let names = Arc::new(names);
                        if let Some(way) = way {
                            self.components.insert(way, Arc::clone(&names));
                        }
                        names
                    }
                }
            } else {
                Arc::new(PROCESS.iter().map(|name| Arc::from(*name)).collect())
            };
            for name in names {
                if !self.spend(cx, 1) {
                    return mask;
                }
                let Some(name) = cx.name_of(Some(name), rules) else {
                    continue;
                };
                if name == b"None"
                    || process_names.contains(name.as_slice())
                    || colorants.is_some_and(|colorants| colorants.contains_key(&name))
                {
                    continue;
                }
                missing.get_or_insert(name);
            }
            if let Some(name) = missing {
                Self::fail(
                    cx,
                    Some(rule),
                    at.place(),
                    format!(
                        "DeviceN spot colourant /{} is not in /Colorants",
                        text(&name)
                    ),
                );
            }
        }
        if let Some(space) = process.and_then(|process| process.get(b"ColorSpace")) {
            mask |= self.space(cx, space, at);
        }
        if let Some(colorants) = colorants {
            for (_, value) in colorants.iter() {
                if !self.spend(cx, 1) {
                    break;
                }
                mask |= self.space(cx, value, at);
            }
        }
        mask
    }

    /// An image (T63: a stencil mask does not use colour; `/SMask` and `/Mask` are not traversed):
    /// `/ColorSpace` and the JPX data (T65).
    fn image(&mut self, cx: &mut Ctx<'_>, stream: &Stream, id: Option<ObjId>, at: &At<'_>) -> u8 {
        let dict = &stream.dict;
        let stencil = cx
            .value(dict, b"ImageMask", self.rules)
            .is_some_and(|mask| matches!(mask.object(), Some(Object::Bool(true))));
        if stencil {
            return 0;
        }
        let mut mask = 0;
        let space = dict
            .get(b"ColorSpace")
            .filter(|space| !matches!(space, Object::Null));
        if let Some(space) = space {
            mask = self.space(cx, space, at);
        }
        if last_filter(cx, dict, self.rules).is_some_and(|name| name == b"JPXDecode") {
            mask |= self.jpx(cx, stream, id, space.is_some(), at);
        }
        mask
    }

    /// A shading: `/ColorSpace`.
    fn shading(&mut self, cx: &mut Ctx<'_>, dict: &Dict, at: &At<'_>) -> u8 {
        dict.get(b"ColorSpace")
            .map_or(0, |space| self.space(cx, space, at))
    }

    /// A used object of the set: the mask of Device families inside (once per indirect one).
    fn used(&mut self, cx: &mut Ctx<'_>, category: &Category, key: &Key, used: &Used) -> u8 {
        let at = At {
            key,
            page: used.page,
        };
        let id = used.value.id();
        if let Some(id) = id
            && let Some(mask) = self.masks.get(&id)
        {
            return *mask;
        }
        let mask = match category {
            Category::ColorSpace => match id {
                Some(id) => return self.space(cx, &Object::Ref(id), &at),
                None => match used.value.object() {
                    Some(object) => self.space(cx, object, &at),
                    None => 0,
                },
            },
            Category::Shading => match used.value.dict() {
                Some(dict) => self.shading(cx, dict, &at),
                None => 0,
            },
            Category::XObject => match used.value.stream() {
                Some(stream)
                    if cx
                        .name_of(stream.dict.get(b"Subtype"), self.rules)
                        .is_some_and(|kind| kind == b"Image") =>
                {
                    self.image(cx, stream, id, &at)
                }
                _ => 0,
            },
            Category::Pattern => self.pattern(cx, used, &at),
            _ => return 0,
        };
        if let Some(id) = id {
            self.masks.insert(id, mask);
            self.counts.masks += 1;
        }
        mask
    }

    /// A shading pattern (`/PatternType 2`): the `/ColorSpace` of its shading; a pattern cell is a
    /// stream of the list, its colour is judged by the lexing.
    fn pattern(&mut self, cx: &mut Ctx<'_>, used: &Used, at: &At<'_>) -> u8 {
        let Some(dict) = used.value.dict() else {
            return 0;
        };
        let rules = self.rules;
        let kind = cx
            .value(dict, b"PatternType", rules)
            .and_then(|kind| kind.int());
        if kind != Some(2) {
            return 0;
        }
        let Some(shading) = cx.value(dict, b"Shading", rules) else {
            return 0;
        };
        match shading.any_dict() {
            Some(shading) => {
                let shading = shading.clone();
                self.shading(cx, &shading, at)
            }
            None => 0,
        }
    }

    /// JPX (T65): boxes without decompression; a mask — EnumCS 12 without `/ColorSpace`
    /// (DeviceCMYK).
    fn jpx(
        &mut self,
        cx: &mut Ctx<'_>,
        stream: &Stream,
        id: Option<ObjId>,
        has_space: bool,
        at: &At<'_>,
    ) -> u8 {
        let data = match jpx_data(cx, stream, id) {
            Ok(data) => data,
            Err(stop) => {
                for rule in self.tails.jpx.iter().flatten() {
                    self.skipped.add(rule, || stop.reason.clone(), stop.cause);
                }
                return 0;
            }
        };
        let mut info = Jpx::default();
        if data.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
            info.siz(&data);
        } else if !self.boxes(cx, &data, &mut info, 0) {
            return 0;
        }
        let chosen = info.chosen();
        if let Some(colr) = chosen
            && colr.meth != 1
            && let Some(profile) = colr.profile.as_deref()
        {
            let header = profile.get(..profile.len().min(HEADER)).unwrap_or_default();
            self.judge_profile(cx, header, None, || at.place());
        }
        if let Some([channels, approx, meth, jab, depth]) = self.tails.jpx {
            let colour = info.colour_channels();
            if colour.is_some_and(|count| !matches!(count, 1 | 3 | 4)) {
                cx.fail(
                    channels,
                    at.place(),
                    format!("JPX: colour channels {}", colour.unwrap_or_default()),
                );
            }
            if info.colrs.len() > 1
                && info.colrs.iter().filter(|colr| colr.approx == 1).count() != 1
            {
                cx.fail(
                    approx,
                    at.place(),
                    format!(
                        "JPX: colour specifications {}, APPROX 1 not in just one",
                        info.colrs.len()
                    ),
                );
            }
            if let Some(colr) = chosen
                && !matches!(colr.meth, 1..=3)
            {
                cx.fail(meth, at.place(), format!("JPX: METH {}", colr.meth));
            }
            if info
                .colrs
                .iter()
                .any(|colr| colr.meth == 1 && colr.enum_cs == Some(19))
            {
                cx.fail(jab, at.place(), "JPX: EnumCS 19 (CIEJab)");
            }
            if let Some(first) = info.depths.first()
                && (info.depths.iter().any(|value| value != first) || !(1..=38).contains(first))
            {
                cx.fail(
                    depth,
                    at.place(),
                    format!("JPX: channel depths {:?}", info.depths),
                );
            }
        }
        match chosen {
            Some(colr) if !has_space && colr.meth == 1 && colr.enum_cs == Some(12) => {
                Family::Cmyk.bit()
            }
            _ => 0,
        }
    }

    /// JP2 boxes (`depth` — the nesting of the `jp2h` superbox). `false` — the budget is exhausted.
    fn boxes(&mut self, cx: &mut Ctx<'_>, data: &[u8], info: &mut Jpx, depth: usize) -> bool {
        let mut pos = 0usize;
        while data.len().saturating_sub(pos) >= 8 {
            if !self.spend(cx, 1) {
                return false;
            }
            let length = be32(data, pos).unwrap_or_default();
            let kind = data.get(pos + 4..pos + 8).unwrap_or_default();
            let (head, total) = match length {
                0 => (8usize, data.len() - pos),
                1 => {
                    let Some(bytes) = data.get(pos + 8..pos + 16) else {
                        return true;
                    };
                    let mut long = [0u8; 8];
                    long.copy_from_slice(bytes);
                    (
                        16,
                        usize::try_from(u64::from_be_bytes(long)).unwrap_or(usize::MAX),
                    )
                }
                n => (8, n as usize),
            };
            if total < head {
                return true;
            }
            let end = pos.saturating_add(total).min(data.len());
            let body = data.get(pos + head..end).unwrap_or_default();
            match kind {
                b"jp2h" if depth == 0 => {
                    if !self.boxes(cx, body, info, depth + 1) {
                        return false;
                    }
                }
                b"ihdr" => info.ihdr(body),
                b"colr" => info.colr(body),
                b"bpcc" => info.bpcc = Some(body.iter().map(|value| (value & 0x7F) + 1).collect()),
                b"cdef" => info.cdef(body),
                b"jp2c" if depth == 0 && info.channels.is_none() => info.siz(body),
                _ => {}
            }
            if end >= data.len() {
                break;
            }
            pos = end;
        }
        info.finish();
        true
    }
}

/// The `colr` colour specification.
#[derive(Clone, Debug, Default)]
struct Colr {
    meth: u8,
    approx: u8,
    enum_cs: Option<u32>,
    profile: Option<Vec<u8>>,
}

/// JPX data (T65).
#[derive(Debug, Default)]
struct Jpx {
    /// NC of `ihdr` or `Csiz` of the `SIZ` marker.
    channels: Option<u16>,
    /// The BPC field of `ihdr` (255 — the depths are in `bpcc`).
    bpc: Option<u8>,
    bpcc: Option<Vec<u8>>,
    /// The channel types of `cdef` (0 — colour).
    cdef: Option<Vec<u16>>,
    colrs: Vec<Colr>,
    /// Channel depths.
    depths: Vec<u8>,
}

impl Jpx {
    fn ihdr(&mut self, body: &[u8]) {
        if body.len() >= 11 {
            self.channels = be16(body, 8);
            self.bpc = body.get(10).copied();
        }
    }

    fn colr(&mut self, body: &[u8]) {
        let (Some(&meth), Some(&approx)) = (body.first(), body.get(2)) else {
            return;
        };
        let mut colr = Colr {
            meth,
            approx,
            ..Colr::default()
        };
        if meth == 1 {
            colr.enum_cs = body.get(3..7).and_then(|bytes| be32(bytes, 0));
        } else if matches!(meth, 2 | 3) {
            colr.profile = body
                .get(3..)
                .map(|bytes| bytes.iter().take(HEADER).copied().collect());
        }
        self.colrs.push(colr);
    }

    fn cdef(&mut self, body: &[u8]) {
        let Some(count) = body.get(0..2).and_then(|bytes| be16(bytes, 0)) else {
            return;
        };
        let types = body
            .get(2..)
            .unwrap_or_default()
            .chunks(6)
            .take(usize::from(count))
            .filter_map(|entry| be16(entry, 2))
            .collect();
        self.cdef = Some(types);
    }

    /// The `SIZ` marker of the codestream: the number of channels and their depths.
    fn siz(&mut self, data: &[u8]) {
        if !data.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
            return;
        }
        let Some(count) = data.get(40..42).and_then(|bytes| be16(bytes, 0)) else {
            return;
        };
        self.channels = Some(count);
        self.depths = data
            .get(42..)
            .unwrap_or_default()
            .chunks(3)
            .take(usize::from(count))
            .filter_map(|component| component.first().map(|ssiz| (ssiz & 0x7F) + 1))
            .collect();
        self.bpc = None;
    }

    /// Depths from `ihdr` and `bpcc`.
    fn finish(&mut self) {
        match (self.bpc, &self.bpcc) {
            (Some(255), Some(bpcc)) => self.depths = bpcc.clone(),
            (Some(bpc), _) if bpc != 255 => {
                let count = usize::from(self.channels.unwrap_or(1)).min(16_384);
                self.depths = vec![(bpc & 0x7F) + 1; count.max(1)];
            }
            _ => {}
        }
    }

    /// The colour specification in use: with several — the one with APPROX 1, otherwise the first.
    fn chosen(&self) -> Option<&Colr> {
        if self.colrs.len() > 1
            && let Some(colr) = self.colrs.iter().find(|colr| colr.approx == 1)
        {
            return Some(colr);
        }
        self.colrs.first()
    }

    /// Colour channels: NC without alphas by `cdef` (T65).
    fn colour_channels(&self) -> Option<usize> {
        let channels = usize::from(self.channels?);
        Some(match &self.cdef {
            Some(types) => types.iter().filter(|kind| **kind == 0).count(),
            None => channels,
        })
    }
}

/// Channels of the profile's data space (ICC.1:2010, Table 19).
pub(super) fn channels(space: &[u8]) -> Option<i64> {
    match space {
        b"XYZ " | b"Lab " | b"Luv " | b"YCbr" | b"Yxy " | b"RGB " | b"HSV " | b"HLS " | b"CMY " => {
            Some(3)
        }
        b"GRAY" => Some(1),
        b"CMYK" => Some(4),
        [digit, b'C', b'L', b'R'] => match digit {
            b'2'..=b'9' => Some(i64::from(digit - b'0')),
            b'A'..=b'F' => Some(i64::from(digit - b'A') + 10),
            _ => None,
        },
        _ => None,
    }
}

/// The raw bytes of the stream.
fn raw(stream: &Stream) -> &[u8] {
    let range = stream.data.range();
    stream.data.bytes().get(range).unwrap_or_default()
}

/// The last filter of the stream.
fn last_filter(cx: &mut Ctx<'_>, dict: &Dict, rules: &[&str]) -> Option<Vec<u8>> {
    let filter = cx.value(dict, b"Filter", rules)?;
    match filter.array() {
        Some(items) => cx.name_of(items.last(), rules),
        None => filter.name().map(<[u8]>::to_vec),
    }
}

/// The first 128 bytes of the profile: without a filter — the file bytes; with a filter — its own
/// decompression call with the budget [`ICC_BUDGET`], `Limit` after 128 bytes is success.
fn icc_header(cx: &mut Ctx<'_>, id: ObjId, stream: &Stream) -> Result<Vec<u8>, Stop> {
    if !stream.dict.contains_key(b"Filter") {
        let bytes = raw(stream);
        return Ok(bytes.iter().take(HEADER).copied().collect());
    }
    let mut header = Vec::new();
    let doc = cx.doc;
    let decoded = doc.decode(stream, ICC_BUDGET, &mut cx.work, |chunk| {
        if header.len() < HEADER {
            header.extend_from_slice(chunk);
        }
    });
    let place = format!("ICC profile {} {}", id.num, id.r#gen);
    match decoded {
        Ok(decoded) if decoded.image.is_some() => Err(Stop {
            reason: format!("{place}: image filter"),
            cause: Cause::File,
        }),
        Ok(_) => {
            header.truncate(HEADER);
            Ok(header)
        }
        Err(error) if error.kind == ErrorKind::Limit && header.len() >= HEADER => {
            header.truncate(HEADER);
            Ok(header)
        }
        Err(error) if error.kind == ErrorKind::Limit => Err(Stop {
            reason: format!(
                "{place}: over the decompression budget ({})",
                error.kind.code()
            ),
            cause: Cause::Engine,
        }),
        Err(error) => Err(Stop {
            reason: format!("{place}: cannot be decompressed ({})", error.kind.code()),
            cause: Cause::File,
        }),
    }
}

/// JPX data: the stream up to the `JPXDecode` filter (without other filters — the file bytes).
fn jpx_data(cx: &mut Ctx<'_>, stream: &Stream, id: Option<ObjId>) -> Result<Vec<u8>, Stop> {
    let filter = cx.value(&stream.dict, b"Filter", &[]);
    if filter.is_some_and(|got| got.name().is_some() || got.array().is_some_and(|x| x.len() == 1)) {
        return Ok(raw(stream).to_vec());
    }
    let mut bytes = Vec::new();
    let doc = cx.doc;
    let budget = cx.work.left();
    let decoded = doc.decode(stream, budget, &mut cx.work, |chunk| {
        bytes.extend_from_slice(chunk);
    });
    let place = id.map_or_else(
        || "JPX image".to_owned(),
        |id| format!("image {} {}", id.num, id.r#gen),
    );
    match decoded {
        Ok(_) => Ok(bytes),
        Err(error) if error.kind == ErrorKind::Limit => Err(Stop {
            reason: format!(
                "{place}: over the decompression budget ({})",
                error.kind.code()
            ),
            cause: Cause::Engine,
        }),
        Err(error) => Err(Stop {
            reason: format!("{place}: cannot be decompressed ({})", error.kind.code()),
            cause: Cause::File,
        }),
    }
}

/// The intent (T62): the parse of the objects stage or the same parse without P1 findings.
fn intent(cx: &mut Ctx<'_>) -> Intent {
    if let Some(intent) = &cx.intent {
        return intent.clone();
    }
    let catalog = cx.doc.catalog().clone();
    // `Silent` — without a size: `Box::leak` does not allocate memory.
    let silent: &'static mut Silent = Box::leak(Box::new(Silent));
    let saved = std::mem::replace(&mut cx.out, silent);
    super::objects::intents(cx, &catalog);
    cx.out = saved;
    cx.intent.clone().unwrap_or(Intent::Absent)
}

/// Whether the Device colour of a family is allowed under the intent (T62): `Err` — the profile is
/// not readable.
fn allowed(intent: &Intent, family: Family) -> Result<bool, (String, Cause)> {
    match intent {
        Intent::Absent => Ok(false),
        Intent::Model(space) => Ok(match family {
            Family::Gray => true,
            Family::Rgb => space == b"RGB ",
            Family::Cmyk => space == b"CMYK",
        }),
        Intent::Unreadable(reason, cause) => match family {
            Family::Gray => Ok(true),
            _ => Err((reason.clone(), *cause)),
        },
    }
}

/// The place of stream `target` (the first place — `span`): `page` — the page whose dictionary made
/// the fault, `None` — the first page of the stream.
fn stream_place(
    cx: &Ctx<'_>,
    pass: &Pass,
    target: Target,
    page: Option<usize>,
    span: Option<ifpdf_content::Span>,
) -> Place {
    let page = match (page, pass.streams.get(&target), target) {
        (Some(page), _, _) => page,
        (None, Some(listed), _) => listed.page,
        (None, None, Target::Contents(page)) => page,
        (None, None, Target::Object(_)) => 0,
    };
    match span {
        Some(span) => {
            let bases = pass
                .lexis
                .get(&target)
                .map(|lexis| lexis.bases.as_slice())
                .unwrap_or_default();
            place(cx.doc, target, page, bases, span)
        }
        None => {
            let object = match target {
                Target::Contents(number) => cx
                    .doc
                    .page(number)
                    .and_then(Result::ok)
                    .and_then(|page| page.id()),
                Target::Object(id) => Some(id),
            };
            Place {
                page: u32::try_from(page).ok(),
                object,
                span: None,
                key: None,
            }
        }
    }
}

/// The P3a-2 rules by the result of pass `pass`.
pub(crate) fn run(cx: &mut Ctx<'_>, pass: &Pass) -> Counts {
    let number = cx.number;
    let rules = color_rules(number);
    if !rules
        .iter()
        .any(|tail| cx.id(tail).is_some_and(|id| cx.out.wants(id)))
    {
        return Counts::default();
    }
    let mut judge = Judge {
        tails: tails(number),
        rules,
        skipped: Skipped::default(),
        out: false,
        masks: BTreeMap::new(),
        path: BTreeSet::new(),
        depth: 0,
        profiles: BTreeSet::new(),
        separations: BTreeMap::new(),
        components: BTreeMap::new(),
        names: Names::new(),
        defaults: BTreeSet::new(),
        counts: Counts::default(),
    };
    refusals(&mut judge, pass);
    let intent = intent(cx);
    for ((category, key), used) in &pass.used {
        if judge.out {
            break;
        }
        if !matches!(
            category,
            Category::ColorSpace | Category::Shading | Category::XObject | Category::Pattern
        ) {
            continue;
        }
        let mask = judge.used(cx, category, key, used);
        let Some(spread) = pass.colors.spread.get(&(*category, key.clone())) else {
            continue;
        };
        covering(cx, &mut judge, pass, spread, mask, used.page);
        for family in Family::ALL {
            if mask & spread.mask & family.bit() == 0 {
                continue;
            }
            let rule = judge.tails.device(family);
            match allowed(&intent, family) {
                Ok(true) => continue,
                Err((reason, cause)) => {
                    judge.skipped.add(rule, || reason, cause);
                    continue;
                }
                Ok(false) => {}
            }
            let Some((target, page)) = *spread.first.get(family) else {
                continue;
            };
            let mut place = stream_place(cx, pass, target, Some(page), None);
            place.key = Some(match key {
                Key::Object(id) => format!("{} {} R", id.num, id.r#gen),
                Key::Direct(holder, _, way) => format!(
                    "{} {} R /{}",
                    holder.num,
                    holder.r#gen,
                    crate::way::write(way)
                ),
            });
            cx.fail(
                rule,
                place,
                format!(
                    "{} inside a used object, stream {} without an independent /Default*",
                    family_name(family),
                    describe(target)
                ),
            );
        }
    }
    if !judge.out {
        streams(cx, &mut judge, &intent, pass);
        pages(cx, &judge, &intent, pass);
    }
    let Judge {
        skipped, counts, ..
    } = judge;
    skipped.emit(cx);
    counts
}

/// `/Default*` entries that replaced Device spaces inside an object with mask `mask` in streams
/// with an independent `/Default*` (8.6.5.6, T61): used — judged as spaces (an ICC profile, spot
/// colourants), each entry once.
fn covering(
    cx: &mut Ctx<'_>,
    judge: &mut Judge,
    pass: &Pass,
    spread: &Spread,
    mask: u8,
    page: usize,
) {
    for resources in &spread.covered {
        let Some(defaults) = pass.colors.defaults.get(resources) else {
            continue;
        };
        for family in Family::ALL {
            if judge.out {
                return;
            }
            if mask & defaults.independent & family.bit() == 0 {
                continue;
            }
            let Some((key, value)) = defaults.entries.get(family) else {
                continue;
            };
            if !judge.defaults.insert(key.clone()) {
                continue;
            }
            let used = Used {
                value: value.clone(),
                page,
            };
            judge.used(cx, &Category::ColorSpace, key, &used);
        }
    }
}

/// Pass refusals: a page census, a stream lexing stop, a name resolution refusal T53 — all P3a-2
/// rules are 'unchecked' (findings before the stop stay).
fn refusals(judge: &mut Judge, pass: &Pass) {
    let rules = judge.rules;
    for (page, reason, cause) in &pass.cut {
        for rule in rules {
            judge
                .skipped
                .add(rule, || format!("{reason} (page {page})"), *cause);
        }
    }
    for (target, lexis) in &pass.lexis {
        let stop = match &lexis.halt {
            None => lexis
                .unresolved
                .as_ref()
                .map(|stop| (stop.reason.clone(), stop.cause)),
            Some(Halt::Unpack(stop) | Halt::Failed(stop)) => {
                Some((stop.reason.clone(), stop.cause))
            }
            Some(Halt::Budget) => Some((
                "lexis of content streams: over the step cap".to_owned(),
                Cause::Engine,
            )),
            Some(Halt::Broken) => Some((
                format!(
                    "content stream {}: truncated token or operand",
                    describe(*target)
                ),
                Cause::File,
            )),
        };
        if let Some((reason, cause)) = stop {
            for rule in rules {
                judge.skipped.add(rule, || reason.clone(), cause);
            }
        }
    }
}

/// The Device colour of streams (T60 (a), (b), T61, T62) and OPM (6.2.4.2-2): one finding per
/// (rule, stream) — the first place and the number of places.
fn streams(cx: &mut Ctx<'_>, judge: &mut Judge, intent: &Intent, pass: &Pass) {
    for (target, families) in &pass.colors.device {
        for family in Family::ALL {
            let hit = families.get(family);
            if hit.count == 0 {
                continue;
            }
            let rule = judge.tails.device(family);
            match allowed(intent, family) {
                Ok(true) => continue,
                Err((reason, cause)) => {
                    judge.skipped.add(rule, || reason, cause);
                    continue;
                }
                Ok(false) => {}
            }
            let place = stream_place(cx, pass, *target, hit.page, hit.first);
            cx.fail(
                rule,
                place,
                format!(
                    "{} without an independent /Default* and a suitable PDF/A OutputIntent; places: {}",
                    family_name(family),
                    hit.count
                ),
            );
        }
    }
    if let Some(rule) = judge.tails.opm {
        for (target, hit) in &pass.colors.opm {
            let place = stream_place(cx, pass, *target, hit.page, hit.first);
            cx.fail(
                rule,
                place,
                format!(
                    "OPM 1 with overprint and painting of ICCBased CMYK; places: {}",
                    hit.count
                ),
            );
        }
    }
}

/// 6.2.10-2 (T66): a page with transparency without a PDF/A OutputIntent — `/Group` with `/CS`.
fn pages(cx: &mut Ctx<'_>, judge: &Judge, intent: &Intent, pass: &Pass) {
    let Some(rule) = judge.tails.group else {
        return;
    };
    if *intent != Intent::Absent {
        return;
    }
    for page in &pass.colors.transparent {
        let id = cx
            .doc
            .page(*page)
            .and_then(Result::ok)
            .and_then(|page| page.id());
        let Some(id) = id else {
            continue;
        };
        let rules = [rule];
        let Some(got) = cx.load(id, &rules) else {
            continue;
        };
        let Some(dict) = got.dict() else {
            continue;
        };
        let has_space = cx
            .value(dict, b"Group", &rules)
            .and_then(|group| group.dict().cloned())
            .is_some_and(|group| cx.value(&group, b"CS", &rules).is_some());
        if !has_space {
            cx.fail(
                rule,
                Place {
                    page: u32::try_from(*page).ok(),
                    object: Some(id),
                    span: None,
                    key: None,
                },
                "page with transparency, no PDF/A OutputIntent and no /CS of the group",
            );
        }
    }
}
