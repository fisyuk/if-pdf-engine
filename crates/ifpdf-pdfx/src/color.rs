//! Colour rules of P4 (design "P4", step 2): 15930-7 §6.4.3.2–6.4.3.4 and §6.20 over the colour
//! uses of printing content ([`Facts::content`]). The space of a use is the one after `/Default*`
//! (the interpreter substitutes it, B0); bases of Indexed and Pattern and alternates of Separation
//! and DeviceN count (6.4.3.1, 6.4.3.4). Without a single `GTS_PDFX` intent the rules comparing
//! with the printing condition are `unchecked` `File` (T43).
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_content::{ColorSpace, Src};
use ifpdf_model::{Dict, Name, ObjId, Object, Stream, Value};
use sha2::{Digest, Sha256};

use crate::content::{Content, Painted, Use};
use crate::facts::{Facts, Got, PAST, Profile, got, held, named};
use crate::oc::{At, at};

pub(crate) const DEVICE_SPACE: &str = "pdfx.color.device_space";
pub(crate) const ICC_VERSION: &str = "pdfx.color.icc_version";
pub(crate) const ICC_CMYK_OPM: &str = "pdfx.color.icc_cmyk_opm";
pub(crate) const ICC_SAME_AS_OI: &str = "pdfx.color.icc_same_as_oi";
pub(crate) const DEVICEN_COLORANTS: &str = "pdfx.color.devicen_colorants";
pub(crate) const SEPARATION_CONSISTENT: &str = "pdfx.color.separation_consistent";
pub(crate) const SPOT_NAME_CONFUSING: &str = "pdfx.color.spot_name_confusing";
pub(crate) const PROCESS_SPACE: &str = "pdfx.color.process_space";
pub(crate) const MIXING_DOTGAIN: &str = "pdfx.color.mixing_dotgain";
pub(crate) const MIXING_CONSISTENT: &str = "pdfx.color.mixing_consistent";
pub(crate) const COLORIMETRIC_FORBIDDEN: &str = "pdfx.color.colorimetric_forbidden";
pub(crate) const ALT_SPACE: &str = "pdfx.color.alt_space";
pub(crate) const DEFAULT_FORBIDDEN: &str = "pdfx.color.default_forbidden";
pub(crate) const DEFAULT_COLORIMETRIC: &str = "pdfx.color.default_colorimetric";

/// Process colorant names of a CMYK condition; with `None` and `All` they are not spots.
const PROCESS: [&[u8]; 6] = [b"Cyan", b"Magenta", b"Yellow", b"Black", b"None", b"All"];
/// Spot names 6.4.3.4 discourages (translations are not listed by the standard).
const CONFUSING: [&[u8]; 4] = [b"Red", b"Green", b"Blue", b"Gray"];

pub(crate) fn place(page: u32) -> Place {
    Place {
        page: Some(page),
        ..Place::default()
    }
}

/// Pages the census could not run: `unchecked` `File` of `rule` (T4).
pub(crate) fn failed(content: &Content, rule: &'static str, out: &mut Collector) {
    for (page, reason) in &content.failed {
        out.unchecked(rule, format!("page {page}: {reason}"), Cause::File);
    }
    for (page, subtype) in &content.unprinted {
        out.unchecked(
            rule,
            format!("page {page}: /{subtype} without the Print flag is not run"),
            Cause::Engine,
        );
    }
}

/// Every space reachable from `space` in a use: itself, Indexed and Pattern bases,
/// Separation and DeviceN alternates; `alternate` marks the alternates.
fn each(space: &ColorSpace, alternate: bool, visit: &mut dyn FnMut(&ColorSpace, bool)) {
    visit(space, alternate);
    match space {
        ColorSpace::Indexed { base, .. } => each(base, alternate, visit),
        ColorSpace::Pattern { base: Some(base) } => each(base, alternate, visit),
        ColorSpace::Separation { alternate: alt, .. }
        | ColorSpace::DeviceN { alternate: alt, .. } => each(alt, true, visit),
        _ => {}
    }
}

fn device(space: &ColorSpace) -> Option<&'static str> {
    match space {
        ColorSpace::DeviceGray => Some("DeviceGray"),
        ColorSpace::DeviceRGB => Some("DeviceRGB"),
        ColorSpace::DeviceCMYK => Some("DeviceCMYK"),
        _ => None,
    }
}

/// 6.4.3.2: a device space equal to the condition's, or DeviceGray under CMYK.
fn allowed(name: &str, condition: &[u8; 4]) -> bool {
    match name {
        "DeviceCMYK" => condition == b"CMYK",
        "DeviceRGB" => condition == b"RGB ",
        "DeviceGray" => condition == b"GRAY" || condition == b"CMYK",
        _ => true,
    }
}

fn condition(facts: &Facts<'_>, rule: &'static str, out: &mut Collector) -> Option<[u8; 4]> {
    match facts.condition_space() {
        Ok(space) => Some(space),
        Err(reason) => {
            out.unchecked(
                rule,
                format!("no GTS_PDFX output intent: {reason}"),
                Cause::File,
            );
            None
        }
    }
}

fn painted(p: Painted) -> &'static str {
    match p {
        Painted::Fill => "fill",
        Painted::Stroke => "stroke",
        Painted::Image => "image",
        Painted::Shading => "shading",
        Painted::Group => "group /CS",
    }
}

/// Code of the preseparation note (T3): the rule itself is `NotChecked`.
const PRESEPARATED: &str = "pdfx.preseparated";

/// The one ink a use paints (T3), or why it is not one ink.
enum Ink {
    One(String),
    /// Paints nothing by itself: `/None`, a coloured pattern (its cells are uses of their own).
    Neutral,
    Many,
}

fn ink(space: &ColorSpace) -> Ink {
    let one = |name: &ifpdf_model::Name| match name.as_bytes() {
        b"None" => Ink::Neutral,
        b"All" => Ink::Many,
        bytes => Ink::One(ifpdf_info::name(bytes)),
    };
    match space {
        ColorSpace::DeviceGray | ColorSpace::CalGray(_) | ColorSpace::IccBased { n: 1, .. } => {
            Ink::One("Gray".to_string())
        }
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => ink(base),
        ColorSpace::Pattern { base: None } => Ink::Neutral,
        ColorSpace::Separation { name, .. } => one(name),
        ColorSpace::DeviceN { names, .. } => match names.as_slice() {
            [name] => one(name),
            _ => Ink::Many,
        },
        _ => Ink::Many,
    }
}

/// Note of T3 (15930-7 §6.1.2 is not decided from the file): every page run draws with
/// exactly one ink — a single-channel space or one colorant; group `/CS` is not drawing.
fn preseparation(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    if !content.failed.is_empty() || content.pages.is_empty() {
        return;
    }
    let mut inks: BTreeMap<u32, std::collections::BTreeSet<String>> = BTreeMap::new();
    for Use {
        page,
        space,
        painted: p,
        ..
    } in facts.polled(&content.uses)
    {
        if *p == Painted::Group {
            continue;
        }
        match ink(space) {
            Ink::One(name) => {
                inks.entry(*page).or_default().insert(name);
            }
            Ink::Neutral => {}
            Ink::Many => return,
        }
    }
    let one = content
        .pages
        .iter()
        .all(|(page, _)| inks.get(page).is_some_and(|set| set.len() == 1));
    if !one {
        return;
    }
    let names: std::collections::BTreeSet<&String> = inks.values().flatten().collect();
    let mut list: Vec<&str> = names.iter().take(8).map(|name| name.as_str()).collect();
    if names.len() > 8 {
        list.push("…");
    }
    out.note(
        PRESEPARATED,
        format!(
            "every page draws exactly one ink: {} pages; inks {}",
            content.pages.len(),
            list.join(", ")
        ),
    );
}

/// X-1:2001, X-1a:2001 and X-1a:2003: colour by the letter of the part, no colorimetry
/// (15930-1 §6.3.1, 15930-4 §6.2.1); the condition is not consulted.
fn x1a(facts: &Facts<'_>) -> bool {
    [crate::X1_2001, crate::X1a2001, crate::X1a2003].contains(facts.part)
}

/// X-3:2002 leaves the colour of every annotation appearance free (15930-3 §6.2.9, T2).
fn free_annotations(facts: &Facts<'_>) -> bool {
    *facts.part == crate::X3_2002
}

fn colorimetric(space: &ColorSpace) -> Option<&'static str> {
    match space {
        ColorSpace::CalGray(_) => Some("CalGray"),
        ColorSpace::CalRGB(_) => Some("CalRGB"),
        ColorSpace::Lab(_) => Some("Lab"),
        ColorSpace::IccBased { .. } => Some("ICCBased"),
        _ => None,
    }
}

fn family(space: &ColorSpace) -> &'static str {
    match space {
        ColorSpace::Indexed { .. } => "Indexed",
        ColorSpace::Pattern { .. } => "Pattern",
        ColorSpace::Separation { .. } => "Separation",
        ColorSpace::DeviceN { .. } => "DeviceN",
        ColorSpace::CalCMYK(_) => "CalCMYK",
        other => device(other)
            .or_else(|| colorimetric(other))
            .unwrap_or("other"),
    }
}

/// X-1a `pdfx.color.device_space` (15930-1 §6.3.1, 15930-4 §6.2.1): no DeviceRGB in printing
/// content, its Indexed and Pattern bases included (alternates: `pdfx.color.alt_space`): an
/// `error`. An `rg` or `RG` operator is a `warning` on its own: the normative clause covers
/// print elements, and the ban on the operators is only in the informative Annex A (15930-1,
/// 15930-4), so a colour set and never painted is graded as `ri` is (T36).
/// A painted one is also a DeviceRGB use above, an `error` (under a `/DefaultRGB`,
/// a `pdfx.color.default_forbidden` one).
fn device_space_x1a(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    let mut uses: BTreeMap<(u32, &str), ()> = BTreeMap::new();
    for Use {
        page,
        space,
        painted: p,
        ..
    } in facts.polled(&content.uses)
    {
        each(space, false, &mut |space, alternate| {
            if !alternate && matches!(space, ColorSpace::DeviceRGB) {
                uses.insert((*page, painted(*p)), ());
            }
        });
    }
    for (page, what) in uses.into_keys() {
        out.finding(
            DEVICE_SPACE,
            Level::Error,
            place(page),
            format!("DeviceRGB as {what} (X-1a: only DeviceCMYK and DeviceGray)"),
        );
    }
    for page in facts.polled(&content.rgb_operators) {
        out.finding(
            DEVICE_SPACE,
            Level::Warning,
            place(*page),
            "rg or RG operator in printing content (X-1a: prohibited by informative Annex A)",
        );
    }
}

/// `pdfx.color.colorimetric_forbidden` (15930-1 §6.3.1, §6.3.4; 15930-4 §6.2.1): no
/// ICCBased, CalGray, CalRGB or Lab in printing content, as the space drawn or a base of
/// Indexed and Pattern (an alternate is `pdfx.color.alt_space`). A `/Default*` space the
/// interpreter substituted counts as drawn (T24).
pub(crate) fn colorimetric_forbidden(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, COLORIMETRIC_FORBIDDEN, out);
    let mut uses: BTreeMap<(u32, &str, &str), ()> = BTreeMap::new();
    for Use {
        page,
        space,
        painted: p,
        ..
    } in facts.polled(&content.uses)
    {
        each(space, false, &mut |space, alternate| {
            if let (false, Some(name)) = (alternate, colorimetric(space)) {
                uses.insert((*page, name, painted(*p)), ());
            }
        });
    }
    for (page, name, what) in uses.into_keys() {
        out.finding(
            COLORIMETRIC_FORBIDDEN,
            Level::Error,
            place(page),
            format!("{name} as {what} (X-1a: no colorimetric spaces)"),
        );
    }
}

/// The alternate spaces of Separation and DeviceN reachable from `space`, with the family
/// that holds each.
fn alternates(space: &ColorSpace, visit: &mut dyn FnMut(&ColorSpace, &'static str)) {
    match space {
        ColorSpace::Indexed { base, .. } => alternates(base, visit),
        ColorSpace::Pattern { base: Some(base) } => alternates(base, visit),
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            visit(alternate, family(space));
            alternates(alternate, visit);
        }
        _ => {}
    }
}

/// `pdfx.color.alt_space` (15930-1 §6.3.3, 15930-4 §6.2.3): the alternate of Separation and
/// DeviceN is DeviceGray or DeviceCMYK.
pub(crate) fn alt_space(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, ALT_SPACE, out);
    let mut found: BTreeMap<(u32, &str, &str), ()> = BTreeMap::new();
    for Use { page, space, .. } in facts.polled(&content.uses) {
        alternates(space, &mut |alternate, holder| {
            if !matches!(alternate, ColorSpace::DeviceGray | ColorSpace::DeviceCMYK) {
                found.insert((*page, family(alternate), holder), ());
            }
        });
    }
    for (page, name, holder) in found.into_keys() {
        out.finding(
            ALT_SPACE,
            Level::Error,
            place(page),
            format!("{name} as alternate of {holder} (only DeviceGray or DeviceCMYK)"),
        );
    }
}

/// `pdfx.color.default_forbidden` (15930-1 §6.3.1, 15930-4 §6.2.1 NOTE; T24): a `/Default*`
/// space in the resources of a printing stream makes device colour colorimetric.
pub(crate) fn default_forbidden(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, DEFAULT_FORBIDDEN, out);
    for default in facts.polled(&content.defaults) {
        out.finding(
            DEFAULT_FORBIDDEN,
            Level::Error,
            place(default.page),
            format!(
                "/{} in the resources of a printing stream (X-1a: device colour stays device)",
                default.key
            ),
        );
    }
}

/// Components of a CIE-based space value (ICCBased by its `/N`, CalGray 1, CalRGB and Lab 3),
/// or what the value is instead.
fn cie_components(facts: &Facts<'_>, value: &ifpdf_model::Value) -> Result<i64, String> {
    let items = match value.object() {
        Some(Object::Array(items)) => items,
        Some(Object::Name(name)) => return Err(format!("/{}", ifpdf_info::name(name.as_bytes()))),
        _ => return Err("not a colour space array".to_string()),
    };
    let family = items.first().and_then(Object::as_name).unwrap_or_default();
    match family {
        b"CalGray" => Ok(1),
        b"CalRGB" | b"Lab" => Ok(3),
        b"ICCBased" => {
            let stream = crate::facts::got(facts.doc, items.get(1));
            match stream.stream().and_then(|s| s.dict.get(b"N")) {
                Some(Object::Int(n)) => Ok(*n),
                _ => Err("ICCBased without an integer /N".to_string()),
            }
        }
        other => Err(format!("/{}", ifpdf_info::name(other))),
    }
}

/// `pdfx.color.default_colorimetric` (15930-3 §6.2.3, 15930-6 §6.2.3; T24): a `/Default*` of
/// a printing stream is a CIE-based space of its components (Gray 1, RGB 3, CMYK 4).
pub(crate) fn default_colorimetric(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, DEFAULT_COLORIMETRIC, out);
    let free = free_annotations(facts);
    for default in facts.polled(&content.defaults) {
        if free && default.annotation {
            continue;
        }
        let want = match default.key {
            "DefaultGray" => 1,
            "DefaultRGB" => 3,
            _ => 4,
        };
        let why = match cie_components(facts, &default.value) {
            Ok(n) if n == want => continue,
            Ok(n) => format!("a CIE-based space of {n} components, not {want}"),
            Err(what) => format!("{what}, not a CIE-based space"),
        };
        out.finding(
            DEFAULT_COLORIMETRIC,
            Level::Error,
            place(default.page),
            format!("/{} is {why}", default.key),
        );
    }
}

/// `pdfx.color.device_space` (6.4.3.2, 6.4.3.4, 6.20). X-1a: [`device_space_x1a`]. X-3: as
/// X-4 over the spaces after `/Default*` (15930-3, -6 §6.2.3–6.2.5); X-3:2002 leaves
/// annotation appearances free (§6.2.9).
pub(crate) fn device_space(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, DEVICE_SPACE, out);
    preseparation(facts, out);
    if x1a(facts) {
        device_space_x1a(facts, out);
        return;
    }
    let free = free_annotations(facts);
    let mut uses: BTreeMap<(u32, &str, &str, bool), ()> = BTreeMap::new();
    for Use {
        page,
        space,
        painted: p,
        annotation,
        ..
    } in facts.polled(&content.uses)
    {
        if free && *annotation {
            continue;
        }
        each(space, false, &mut |space, alternate| {
            if let Some(name) = device(space) {
                uses.insert((*page, name, painted(*p), alternate), ());
            }
        });
    }
    // A JPX image without `/ColorSpace` with CMYK data and no profile is DeviceCMYK (15930-7 §6.27;
    // design "P5", step 5).
    for (&id, &page) in &content.jpx {
        if facts.cancel.is_cancelled() {
            return;
        }
        match facts.jpx(id) {
            Ok(summary) if crate::jpx::bare_cmyk(&summary) => {
                uses.insert((page, "DeviceCMYK", painted(Painted::Image), false), ());
            }
            Ok(_) => {}
            Err((cause, reason)) => out.unchecked(
                DEVICE_SPACE,
                format!("JPX image {} {}: {reason}", id.num, id.r#gen),
                cause,
            ),
        }
    }
    // Nothing to compare: the condition is not needed (T43 applies to a comparison).
    if uses.is_empty() {
        return;
    }
    let Some(condition) = condition(facts, DEVICE_SPACE, out) else {
        return;
    };
    let text = String::from_utf8_lossy(&condition).trim().to_string();
    for (page, name, what, alternate) in uses.into_keys() {
        if allowed(name, &condition) {
            continue;
        }
        let role = if alternate { "alternate of " } else { "" };
        out.finding(
            DEVICE_SPACE,
            Level::Error,
            place(page),
            format!("{name} as {role}{what} under a {text} output intent"),
        );
    }
}

/// ICCBased profiles of uses, first page of each (by stream object, or once per use).
fn profiles(facts: &Facts<'_>, n: Option<u8>) -> Vec<(u32, Value, Option<u8>)> {
    let content = facts.content();
    let mut seen = std::collections::BTreeSet::new();
    let mut list = Vec::new();
    for Use {
        page,
        space,
        overprint,
        painted: p,
        ..
    } in facts.polled(&content.uses)
    {
        each(space, false, &mut |space, _| {
            if let ColorSpace::IccBased {
                n: channels,
                profile: Src::Value(value),
                ..
            } = space
                && n.is_none_or(|n| n == *channels)
            {
                let over = if *p == Painted::Group {
                    None
                } else {
                    *overprint
                };
                if seen.insert((value.id(), *page, over)) {
                    list.push((*page, value.clone(), over));
                }
            }
        });
    }
    list
}

/// `pdfx.color.icc_version` (6.4.3.3, T6 a): 2.x, or 4.0–4.2.
pub(crate) fn icc_version(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, ICC_VERSION, out);
    let mut done = std::collections::BTreeSet::new();
    for (page, value, _) in facts.polled(profiles(facts, None)) {
        if !done.insert(
            value
                .id()
                .map(|id| (id, 0))
                .unwrap_or((value.holder(), page)),
        ) {
            continue;
        }
        match facts.icc(&value) {
            Profile::Header(header) if let Some(&[major, minor]) = header.get(8..10) => {
                let minor = minor >> 4;
                if !(major == 2 || (major == 4 && minor <= 2)) {
                    out.finding(
                        ICC_VERSION,
                        Level::Error,
                        Place {
                            object: value.id(),
                            ..place(page)
                        },
                        format!("ICC profile version {major}.{minor}"),
                    );
                }
            }
            Profile::Header(_) => out.unchecked(
                ICC_VERSION,
                format!("page {page}: ICC profile shorter than its header"),
                Cause::File,
            ),
            Profile::Broken(reason) => {
                out.unchecked(ICC_VERSION, format!("page {page}: {reason}"), Cause::File)
            }
            Profile::Missing => {}
        }
    }
}

/// `pdfx.color.icc_cmyk_opm` (6.4.3.3): a four-channel ICCBased painted with overprint
/// under a CMYK condition needs `OPM 0`.
pub(crate) fn icc_cmyk_opm(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, ICC_CMYK_OPM, out);
    let mut pages = std::collections::BTreeSet::new();
    for (page, _, overprint) in facts.polled(profiles(facts, Some(4))) {
        if overprint == Some(1) {
            pages.insert(page);
        }
    }
    if pages.is_empty() {
        return;
    }
    let Some(condition) = condition(facts, ICC_CMYK_OPM, out) else {
        return;
    };
    if &condition != b"CMYK" {
        return;
    }
    for page in pages {
        out.finding(
            ICC_CMYK_OPM,
            Level::Error,
            place(page),
            "four-channel ICCBased painted with overprint and OPM 1",
        );
    }
}

/// Profile bytes with the fields of ICC.1:2022 §7.2.18 zeroed (T6 b).
fn zeroed(mut bytes: Vec<u8>) -> Vec<u8> {
    for range in [44..48, 64..68, 84..100] {
        if let Some(slice) = bytes.get_mut(range) {
            slice.fill(0);
        }
    }
    bytes
}

/// `pdfx.color.icc_same_as_oi` (6.4.3.3, T6 b).
pub(crate) fn icc_same_as_oi(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, ICC_SAME_AS_OI, out);
    let list = profiles(facts, Some(4));
    if list.is_empty() {
        return;
    }
    let (oi_id, oi_bytes) = match facts.oi_profile() {
        Ok(found) => found,
        Err(reason) => {
            out.unchecked(
                ICC_SAME_AS_OI,
                format!("output intent profile: {reason}"),
                Cause::File,
            );
            return;
        }
    };
    let oi_md5 = oi_bytes
        .get(84..100)
        .filter(|id| id.iter().any(|b| *b != 0));
    let mut oi_zeroed = None;
    let mut decide = |stream: &ifpdf_model::Stream| -> Result<bool, String> {
        let bytes = facts.bytes(stream)?;
        let md5 = bytes.get(84..100).filter(|id| id.iter().any(|b| *b != 0));
        Ok(match (md5, oi_md5) {
            (Some(a), Some(b)) => a == b,
            _ => {
                let oi = oi_zeroed.get_or_insert_with(|| zeroed(oi_bytes.clone()));
                zeroed(bytes) == *oi
            }
        })
    };
    // Decided once per profile object, whatever the number of pages using it: every decode spends
    // the shared ceiling.
    let mut decided: BTreeMap<_, Result<bool, String>> = BTreeMap::new();
    let mut done = std::collections::BTreeSet::new();
    for (page, value, _) in facts.polled(list) {
        if !done.insert((value.id(), page)) {
            continue;
        }
        let same = if value.id().is_some() && value.id() == oi_id {
            Ok(true)
        } else {
            let Some(stream) = value.stream() else {
                continue;
            };
            match value.id() {
                Some(id) => decided.entry(id).or_insert_with(|| decide(stream)).clone(),
                None => decide(stream),
            }
        };
        let same = match same {
            Ok(same) => same,
            Err(reason) => {
                out.unchecked(
                    ICC_SAME_AS_OI,
                    format!("page {page}: profile {reason}"),
                    Cause::File,
                );
                continue;
            }
        };
        if same {
            out.finding(
                ICC_SAME_AS_OI,
                Level::Error,
                Place {
                    object: value.id(),
                    ..place(page)
                },
                "four-channel ICCBased with the output intent profile",
            );
        }
    }
}

/// Separation and DeviceN spaces of the uses with their first page.
fn specials<'f>(facts: &'f Facts<'_>) -> Vec<(u32, &'f ColorSpace)> {
    let content = facts.content();
    let mut list = Vec::new();
    for Use { page, space, .. } in facts.polled(&content.uses) {
        let mut stack: Vec<&ColorSpace> = vec![space];
        while let Some(space) = stack.pop() {
            match space {
                ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                    stack.push(base)
                }
                ColorSpace::Separation { alternate, .. }
                | ColorSpace::DeviceN { alternate, .. } => {
                    list.push((*page, space));
                    stack.push(alternate);
                }
                _ => {}
            }
        }
    }
    list
}

/// [`specials`], each space once at its first page: for the rules that report no other page. The
/// address stands for the space while the content of `facts` holds it.
fn distinct<'f>(facts: &'f Facts<'_>) -> Vec<(u32, &'f ColorSpace)> {
    let mut met: BTreeSet<*const ColorSpace> = BTreeSet::new();
    let mut list = specials(facts);
    list.retain(|(_, space)| met.insert(std::ptr::from_ref(*space)));
    list
}

/// Spot names of a DeviceN: not process (CMYK names or NChannel `/Process`), not `None`.
pub(crate) fn spots<'s>(
    names: &'s [ifpdf_model::Name],
    process: &[ifpdf_model::Name],
) -> Vec<&'s [u8]> {
    crate::tally::add("spots", names.len() + process.len());
    let process: BTreeSet<&[u8]> = process.iter().map(|name| name.as_bytes()).collect();
    names
        .iter()
        .map(|n| n.as_bytes())
        .filter(|n| !PROCESS.contains(n) && !process.contains(n))
        .collect()
}

/// `pdfx.color.devicen_colorants` (6.4.3.4): every spot of a DeviceN is in `/Colorants`.
pub(crate) fn devicen_colorants(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, DEVICEN_COLORANTS, out);
    let mut found = BTreeMap::new();
    for (page, space) in facts.polled(distinct(facts)) {
        if let ColorSpace::DeviceN {
            names,
            colorants,
            process,
            ..
        } = space
        {
            let colorants: BTreeSet<&[u8]> = colorants.iter().map(|c| c.as_bytes()).collect();
            for spot in spots(names, process) {
                if !colorants.contains(spot) {
                    found.entry(spot.to_vec()).or_insert(page);
                }
            }
        }
    }
    for (spot, page) in found {
        out.finding(
            DEVICEN_COLORANTS,
            Level::Error,
            place(page),
            format!(
                "spot /{} of a DeviceN has no /Colorants entry",
                String::from_utf8_lossy(&spot)
            ),
        );
    }
}

/// `pdfx.color.spot_name_confusing` (6.4.3.4, should): spots named Red, Green, Blue, Gray.
/// X-1:2001, X-1a:2001 (15930-1 §6.3.3 NOTE) and X-1a:2003 (15930-4 §6.2.3 NOTE) name only Red,
/// Green and Blue.
pub(crate) fn spot_name_confusing(facts: &Facts<'_>, out: &mut Collector) {
    let confusing = if crate::old(facts.part) {
        CONFUSING.get(..3).unwrap_or_default()
    } else {
        &CONFUSING
    };
    let content = facts.content();
    failed(content, SPOT_NAME_CONFUSING, out);
    let mut found = BTreeMap::new();
    for (page, space) in facts.polled(distinct(facts)) {
        let names: Vec<&[u8]> = match space {
            ColorSpace::Separation { name, .. } => vec![name.as_bytes()],
            ColorSpace::DeviceN { names, process, .. } => spots(names, process),
            _ => Vec::new(),
        };
        for name in names {
            if confusing.contains(&name) {
                found.entry(name.to_vec()).or_insert(page);
            }
        }
    }
    for (name, page) in found {
        out.finding(
            SPOT_NAME_CONFUSING,
            Level::Warning,
            place(page),
            format!("spot colour named /{}", String::from_utf8_lossy(&name)),
        );
    }
}

/// The structural form of a value (6.4.3.4) by its digest: direct or indirect alike, a stream by its
/// decoded data, a dictionary without `/Filter`, `/DecodeParms`, `/Length`.
pub(crate) type Form = [u8; 32];

/// The deepest nesting of a value with a form.
const DEEPEST: usize = 32;

/// Why a value has no form.
#[derive(Clone)]
enum NoForm {
    /// It is in the value: kept with the object.
    Own(String),
    /// Deeper than [`DEEPEST`] from where the walk began: not kept.
    Deep,
}

impl From<String> for NoForm {
    fn from(reason: String) -> NoForm {
        NoForm::Own(reason)
    }
}

impl From<NoForm> for String {
    fn from(fault: NoForm) -> String {
        match fault {
            NoForm::Own(reason) => reason,
            NoForm::Deep => format!("objects nested deeper than {DEEPEST}"),
        }
    }
}

/// A form and how deep the value goes, 0 for one with nothing in it.
type Known = (Form, usize);

/// The forms of values, built from below: a nested value stands in the form of its container as its
/// digest, so each object is read once, however many name it.
pub(crate) struct Forms<'f, 'd> {
    facts: &'f Facts<'d>,
    /// By object; `None`: the walk is inside it.
    known: BTreeMap<ObjId, Option<Result<Known, String>>>,
    /// The digests of the decoded data of streams.
    data: BTreeMap<ObjId, Result<Form, String>>,
    /// The entries still to read, a string or name by each 64 bytes: `Limits::ceiling.items`.
    room: u64,
}

/// The form of a value that has nothing nested in it: its kind and its bytes.
fn leaf(kind: &[u8], bytes: &[u8]) -> Form {
    let mut sum = Sha256::new();
    sum.update((kind.len() as u64).to_be_bytes());
    sum.update(kind);
    sum.update(bytes);
    sum.finalize().into()
}

/// The form of a device space by its name.
pub(crate) fn device_form(name: &[u8]) -> Form {
    leaf(b"device", name)
}

impl<'f, 'd> Forms<'f, 'd> {
    pub(crate) fn new(facts: &'f Facts<'d>) -> Forms<'f, 'd> {
        Forms {
            facts,
            known: BTreeMap::new(),
            data: BTreeMap::new(),
            room: facts.items,
        }
    }

    /// The form of `value` past a reference chain; an error where it has none.
    pub(crate) fn value(&mut self, value: &Value) -> Result<Form, String> {
        let found = match value.object() {
            Some(object) if value.id().is_none() || matches!(object, Object::Ref(_)) => {
                self.item(object, 0)
            }
            _ => self.whole(value, 0),
        };
        Ok(found?.ok_or("no value")?.0)
    }

    /// Whether the data of `value` can be read, where it is a stream: what is not compared, being
    /// one object, is not read further.
    pub(crate) fn decodes(&mut self, value: &Value) -> Result<(), String> {
        match (value.id(), value.stream()) {
            (Some(id), Some(stream)) => self.data(id, stream).map(|_| ()),
            _ => Ok(()),
        }
    }

    /// The form of an alternate space: a device space by its name, an ICCBased one by its profile,
    /// the others by their kind and dictionary.
    fn space(&mut self, space: &ColorSpace) -> Result<Form, String> {
        let (kind, src) = match space {
            ColorSpace::IccBased { profile, .. } => ("ICCBased", profile),
            ColorSpace::CalGray(src) => ("CalGray", src),
            ColorSpace::CalRGB(src) => ("CalRGB", src),
            ColorSpace::CalCMYK(src) => ("CalCMYK", src),
            ColorSpace::Lab(src) => ("Lab", src),
            other => {
                let name = device(other).ok_or("an alternate space that is no plain one")?;
                return Ok(device_form(name.as_bytes()));
            }
        };
        Ok(leaf(kind.as_bytes(), &self.src(src)?))
    }

    fn src(&mut self, src: &Src) -> Result<Form, String> {
        match src {
            Src::Value(value) => self.value(value),
            Src::Inline(object) => Ok(self.item(object, 0)?.ok_or("no value")?.0),
        }
    }

    /// Takes `entries` entries and `bytes` bytes from the room, before they are read.
    fn take(&mut self, entries: usize, bytes: usize) -> Result<(), NoForm> {
        let cost = (entries + bytes / 64) as u64;
        let rest = self.room.checked_sub(cost);
        self.room = rest.unwrap_or(0);
        match rest {
            Some(_) if !self.facts.cancel.is_cancelled() => Ok(()),
            _ => Err(NoForm::Own(PAST.to_string())),
        }
    }

    fn data(&mut self, id: ObjId, stream: &Stream) -> Result<Form, String> {
        if let Some(known) = self.data.get(&id) {
            return known.clone();
        }
        let data = self.facts.bytes(stream).map(|data| leaf(b"data", &data));
        self.data.insert(id, data.clone());
        data
    }

    /// The form of the value of a whole object, read once; `None`: `null`.
    fn whole(&mut self, value: &Value, depth: usize) -> Result<Option<Known>, NoForm> {
        let id = value.holder();
        let found = match self.known.get(&id) {
            Some(Some(known)) => known.clone(),
            Some(None) => Err(format!(
                "a value that contains itself: object {} {}",
                id.num, id.r#gen
            )),
            None => {
                self.known.insert(id, None);
                let found = match (value.stream(), value.object()) {
                    (Some(stream), _) => self.stream(id, stream, depth),
                    (None, Some(object)) => match self.item(object, depth) {
                        Ok(Some(found)) => Ok(found),
                        Ok(None) => {
                            self.known.remove(&id);
                            return Ok(None);
                        }
                        Err(fault) => Err(fault),
                    },
                    (None, None) => Err(NoForm::Own("no value".to_string())),
                };
                let found = match found {
                    Ok(found) => Ok(found),
                    Err(NoForm::Own(reason)) => Err(reason),
                    Err(NoForm::Deep) => {
                        self.known.remove(&id);
                        return Err(NoForm::Deep);
                    }
                };
                self.known.insert(id, Some(found.clone()));
                found
            }
        };
        let (form, height) = found?;
        if depth + height > DEEPEST {
            return Err(NoForm::Deep);
        }
        Ok(Some((form, height)))
    }

    /// The form of a value in a container; `None`: `null` or a missing object.
    fn item(&mut self, object: &Object, depth: usize) -> Result<Option<Known>, NoForm> {
        let form = match object {
            // What is not there has no depth either: it leaves no height in the forms kept.
            Object::Null => return Ok(None),
            Object::Ref(_) => {
                return match got(self.facts.doc, Some(object)) {
                    Got::Missing => Ok(None),
                    _ if depth > DEEPEST => Err(NoForm::Deep),
                    Got::Broken(reason) => Err(NoForm::Own(reason)),
                    Got::Indirect(value) => self.whole(&value, depth),
                    Got::Direct(_) => Err(NoForm::Own("no value".to_string())),
                };
            }
            _ if depth > DEEPEST => return Err(NoForm::Deep),
            Object::Bool(on) => leaf(b"boolean", &[u8::from(*on)]),
            Object::Int(int) => leaf(b"number", &(*int as f64).to_be_bytes()),
            Object::Real(real) => leaf(b"number", &real.value().to_be_bytes()),
            Object::Str(bytes) => {
                self.take(0, bytes.len())?;
                leaf(b"string", bytes)
            }
            Object::Name(name) => {
                self.take(0, name.as_bytes().len())?;
                leaf(b"name", name.as_bytes())
            }
            Object::Array(items) => {
                self.take(items.len(), 0)?;
                let mut forms = Vec::with_capacity(items.len() * size_of::<Form>());
                let mut height = 0;
                for item in items {
                    let (form, own) = match self.item(item, depth + 1)? {
                        Some(found) => found,
                        None => (leaf(b"null", &[]), 0),
                    };
                    forms.extend_from_slice(&form);
                    height = height.max(own + 1);
                }
                return Ok(Some((leaf(b"array", &forms), height)));
            }
            Object::Dict(dict) => {
                let (entries, height) = self.entries(dict, depth)?;
                return Ok(Some((leaf(b"dictionary", &entries), height)));
            }
        };
        Ok(Some((form, 0)))
    }

    fn stream(&mut self, id: ObjId, stream: &Stream, depth: usize) -> Result<Known, NoForm> {
        let data = self.data(id, stream)?;
        let (mut entries, height) = self.entries(&stream.dict, depth)?;
        entries.extend_from_slice(&data);
        Ok((leaf(b"stream", &entries), height))
    }

    /// The entries of a dictionary by key, each a digest of the key and that of the value. One whose
    /// value is `null` or missing is as one that is not there (ISO 32000-2, 7.3.7, 7.3.10).
    fn entries(&mut self, dict: &Dict, depth: usize) -> Result<(Vec<u8>, usize), NoForm> {
        self.take(dict.len(), 0)?;
        let mut pairs: Vec<(&Name, &Object)> = dict
            .iter()
            .filter(|(key, _)| !matches!(key.as_bytes(), b"Filter" | b"DecodeParms" | b"Length"))
            .collect();
        pairs.sort_by(|(a, _), (b, _)| a.as_bytes().cmp(b.as_bytes()));
        let mut out = Vec::new();
        let mut height = 0;
        for (key, value) in pairs {
            let Some((form, own)) = self.item(value, depth + 1)? else {
                continue;
            };
            self.take(0, key.as_bytes().len())?;
            out.extend_from_slice(&leaf(b"key", key.as_bytes()));
            out.extend_from_slice(&form);
            height = height.max(own + 1);
        }
        Ok((out, height))
    }
}

/// The first definition of an ink, and its form once another one had to be compared with it.
struct Defined<'s> {
    space: &'s ColorSpace,
    form: Option<Result<(Form, Form), String>>,
}

/// `pdfx.color.separation_consistent` (6.4.3.4): Separations of one name have the same
/// `tintTransform` and `alternateSpace`. X-3:2002 asks it in a NOTE (15930-3 §6.2.7 NOTE 2): a
/// `warning` there.
pub(crate) fn separation_consistent(facts: &Facts<'_>, out: &mut Collector) {
    let level = if *facts.part == crate::X3_2002 {
        Level::Warning
    } else {
        Level::Error
    };
    let content = facts.content();
    failed(content, SEPARATION_CONSISTENT, out);
    let mut forms = Forms::new(facts);
    // What the comparison of definitions as objects may read of the file.
    let mut steps = usize::try_from(facts.items).unwrap_or(usize::MAX);
    let mut inks: BTreeMap<&[u8], Defined<'_>> = BTreeMap::new();
    let mut reported = std::collections::BTreeSet::new();
    for (page, space) in specials(facts) {
        if facts.cancel.is_cancelled() {
            return;
        }
        let ColorSpace::Separation {
            name,
            alternate,
            tint,
            ..
        } = space
        else {
            continue;
        };
        let name = name.as_bytes();
        if matches!(name, b"All" | b"None") {
            continue;
        }
        let mut unread = |reason: String| {
            let text = format!("page {page}: {reason}");
            out.unchecked(SEPARATION_CONSISTENT, text, Cause::File);
        };
        let profile = match &**alternate {
            ColorSpace::IccBased { profile, .. } => profile.value(),
            _ => None,
        };
        let mut streams = [profile, tint.value()].into_iter().flatten();
        if let Err(reason) = streams.try_for_each(|value| forms.decodes(value)) {
            unread(reason);
            continue;
        }
        let known = match inks.entry(name) {
            Entry::Vacant(entry) => {
                entry.insert(Defined { space, form: None });
                continue;
            }
            Entry::Occupied(entry) => entry.into_mut(),
        };
        // One and the same objects are equal whatever is in them.
        if reported.contains(name) || space.same_within(known.space, &mut steps) == Some(true) {
            continue;
        }
        let mut form = |space: &ColorSpace| match space {
            ColorSpace::Separation {
                alternate, tint, ..
            } => Ok((forms.space(alternate)?, forms.src(tint)?)),
            _ => Err("no Separation".to_string()),
        };
        let first = known.form.get_or_insert_with(|| form(known.space));
        match (first, form(space)) {
            (Err(reason), _) => unread(reason.clone()),
            (_, Err(reason)) => unread(reason),
            (Ok(first), Ok(own)) if *first == own => {}
            _ => {
                reported.insert(name);
                out.finding(
                    SEPARATION_CONSISTENT,
                    level,
                    place(page),
                    format!(
                        "Separation /{} with another tintTransform or alternateSpace",
                        named(name)
                    ),
                );
            }
        }
    }
}

/// Attributes dictionaries of the NChannel and DeviceN spaces drawn, with their page.
fn attributes(facts: &Facts<'_>) -> Vec<(u32, Value)> {
    let mut list = Vec::new();
    for (page, space) in facts.polled(specials(facts)) {
        if let ColorSpace::DeviceN {
            attributes: Some(Src::Value(value)),
            ..
        } = space
        {
            list.push((page, value.clone()));
        }
    }
    list
}

/// The attributes in the text of a reason.
const ATTRIBUTES: &str = "attributes of a DeviceN";

/// The places a rule has read: a value many spaces name is read once, at its first page.
#[derive(Default)]
struct Read(BTreeSet<(&'static str, At)>);

impl Read {
    /// `value`, the `what` of a space, past a reference chain (ISO 32000-2, 7.3.10) where it was not
    /// read as one before; one that cannot be read leaves `rule` unchecked.
    fn first(
        &mut self,
        facts: &Facts<'_>,
        out: &mut Collector,
        rule: &'static str,
        what: &'static str,
        value: Option<Value>,
    ) -> Option<Value> {
        // The place of the reference first: a chain that breaks is said once for it.
        let value = value.filter(|value| self.0.insert((what, at(value))))?;
        let own = at(&value);
        match held(facts.doc, Some(value)) {
            Got::Indirect(value) => {
                let end = at(&value);
                (end == own || self.0.insert((what, end))).then_some(value)
            }
            Got::Broken(reason) => {
                out.unchecked(rule, format!("{what}: {reason}"), Cause::File);
                None
            }
            _ => None,
        }
    }
}

/// `pdfx.color.process_space` (6.4.3.4): `/Process /ColorSpace` of an NChannel is the
/// device space of the condition (or DeviceGray under CMYK).
pub(crate) fn process_space(facts: &Facts<'_>, out: &mut Collector) {
    let rule = PROCESS_SPACE;
    let content = facts.content();
    failed(content, rule, out);
    let list = attributes(facts);
    let mut read = Read::default();
    let mut found = BTreeMap::new();
    let mut condition_space = None;
    for (page, value) in facts.polled(list) {
        let Some(space) = read
            .first(facts, out, rule, ATTRIBUTES, Some(value))
            .and_then(|value| read.first(facts, out, rule, "/Process", value.key(b"Process")))
            .and_then(|process| process.key(b"ColorSpace"))
        else {
            continue;
        };
        if condition_space.is_none() {
            condition_space = Some(condition(facts, rule, out));
        }
        let Some(Some(cond)) = condition_space else {
            return;
        };
        let space = held(facts.doc, Some(space));
        if let Got::Broken(reason) = &space {
            out.unchecked(rule, format!("/Process /ColorSpace: {reason}"), Cause::File);
            continue;
        }
        let name = match space.object() {
            Some(Object::Name(name)) => String::from_utf8_lossy(name.as_bytes()).into_owned(),
            _ => "a non-device space".to_string(),
        };
        if !matches!(name.as_str(), "DeviceGray" | "DeviceRGB" | "DeviceCMYK")
            || !allowed(&name, &cond)
        {
            found.entry(name).or_insert(page);
        }
    }
    for (name, page) in found {
        out.finding(
            rule,
            Level::Error,
            place(page),
            format!("/Process /ColorSpace {name} does not match the output intent"),
        );
    }
}

/// `pdfx.color.mixing_dotgain` (6.4.3.4): `/MixingHints` without `/DotGain`.
pub(crate) fn mixing_dotgain(facts: &Facts<'_>, out: &mut Collector) {
    let rule = MIXING_DOTGAIN;
    let content = facts.content();
    failed(content, rule, out);
    let mut pages = BTreeSet::new();
    // Every page has its line, so the answers are kept: by the place of the attributes and by that
    // of the hints.
    let mut known: BTreeMap<At, bool> = BTreeMap::new();
    let mut dotgain: BTreeMap<At, bool> = BTreeMap::new();
    for (page, value) in facts.polled(attributes(facts)) {
        let own = at(&value);
        let has = match known.get(&own) {
            Some(has) => *has,
            None => {
                let hints = match held(facts.doc, Some(value)) {
                    Got::Indirect(value) => held(facts.doc, value.key(b"MixingHints")),
                    other => other,
                };
                let has = match hints {
                    Got::Indirect(hints) => *dotgain
                        .entry(at(&hints))
                        .or_insert_with(|| hints.key(b"DotGain").is_some()),
                    Got::Broken(reason) => {
                        out.unchecked(rule, format!("/MixingHints: {reason}"), Cause::File);
                        false
                    }
                    _ => false,
                };
                known.insert(own, has);
                has
            }
        };
        if has {
            pages.insert(page);
        }
    }
    for page in pages {
        out.finding(
            rule,
            Level::Error,
            place(page),
            "/MixingHints with /DotGain",
        );
    }
}

/// A `/PrintingOrder`: its names in order, repeated ones too, and to ask for one.
struct Printing {
    order: Vec<Name>,
    names: BTreeSet<Name>,
}

impl Printing {
    fn new(value: &Value) -> Printing {
        let order: Vec<Name> = match value.object() {
            Some(Object::Array(items)) => {
                let names = items.iter().filter_map(|item| match item {
                    Object::Name(name) => Some(name.clone()),
                    _ => None,
                });
                names.collect()
            }
            _ => Vec::new(),
        };
        let names = order.iter().cloned().collect();
        Printing { order, names }
    }

    /// Whether the inks both have follow in the same order.
    fn agrees(&self, other: &Printing) -> bool {
        let own = self.order.iter().filter(|name| other.names.contains(*name));
        let others = other.order.iter().filter(|name| self.names.contains(*name));
        own.eq(others)
    }

    /// What a comparison of the two costs.
    fn cost(&self, other: &Printing) -> usize {
        self.order.len() + other.order.len()
    }
}

/// `pdfx.color.mixing_consistent` (6.4.3.4, T7): common inks of any two `/PrintingOrder`
/// in one order; one `/Solidities` value per ink.
pub(crate) fn mixing_consistent(facts: &Facts<'_>, out: &mut Collector) {
    let rule = MIXING_CONSISTENT;
    let content = facts.content();
    failed(content, rule, out);
    let mut read = Read::default();
    let mut orders: Vec<Printing> = Vec::new();
    let mut met: BTreeSet<Vec<Name>> = BTreeSet::new();
    // The comparisons left; `None`: one found a difference, which is all the rule says, or there
    // were too many.
    let mut room = Some(facts.items);
    let mut solidities: BTreeMap<Name, f64> = BTreeMap::new();
    let mut found = BTreeMap::new();
    for (page, value) in facts.polled(attributes(facts)) {
        let Some(hints) = read
            .first(facts, out, rule, ATTRIBUTES, Some(value))
            .and_then(|value| {
                read.first(facts, out, rule, "/MixingHints", value.key(b"MixingHints"))
            })
        else {
            continue;
        };
        if room.is_some()
            && let Some(order) = read.first(
                facts,
                out,
                rule,
                "/PrintingOrder",
                hints.key(b"PrintingOrder"),
            )
        {
            let order = Printing::new(&order);
            crate::tally::add("hints", order.order.len());
            if met.insert(order.order.clone()) {
                for other in facts.polled(&orders) {
                    let cost = order.cost(other);
                    room = room.and_then(|left| left.checked_sub(cost as u64));
                    if room.is_none() {
                        out.unchecked(rule, PAST, Cause::File);
                        break;
                    }
                    crate::tally::add("inks_compared", cost);
                    if !order.agrees(other) {
                        found.insert("/PrintingOrder".to_string(), page);
                        room = None;
                        break;
                    }
                }
                orders.push(order);
            }
        }
        let list = read.first(facts, out, rule, "/Solidities", hints.key(b"Solidities"));
        if let Some(Object::Dict(dict)) = list.as_ref().and_then(Value::object) {
            crate::tally::add("hints", dict.len());
            for (ink, number) in facts.polled(dict.iter()) {
                let number = match number {
                    Object::Int(int) => *int as f64,
                    Object::Real(real) => real.value(),
                    _ => continue,
                };
                let known = *solidities.entry(ink.clone()).or_insert(number);
                if known != number {
                    found
                        .entry(format!(
                            "/Solidities /{}",
                            String::from_utf8_lossy(ink.as_bytes())
                        ))
                        .or_insert(page);
                }
            }
        }
    }
    for (what, page) in found {
        out.finding(
            rule,
            Level::Error,
            place(page),
            format!("{what} differs between /MixingHints"),
        );
    }
}
