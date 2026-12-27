//! Colour rules of P4 (design "P4", step 2): 15930-7 §6.4.3.2–6.4.3.4 and §6.20 over the colour
//! uses of printing content ([`Facts::content`]). The space of a use is the one after `/Default*`
//! (the interpreter substitutes it, B0); bases of Indexed and Pattern and alternates of Separation
//! and DeviceN count (6.4.3.1, 6.4.3.4). Without a single `GTS_PDFX` intent the rules comparing
//! with the printing condition are `unchecked` `File` (T43).
use std::collections::BTreeMap;

use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_content::{ColorSpace, Src};
use ifpdf_model::{Object, Value};

use crate::content::{Content, Painted, Use};
use crate::facts::{Facts, Profile};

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

/// Spot names of a DeviceN: not process (CMYK names or NChannel `/Process`), not `None`.
pub(crate) fn spots<'s>(
    names: &'s [ifpdf_model::Name],
    process: &[ifpdf_model::Name],
) -> Vec<&'s [u8]> {
    names
        .iter()
        .map(|n| n.as_bytes())
        .filter(|n| !PROCESS.contains(n) && !process.iter().any(|p| p.as_bytes() == *n))
        .collect()
}

/// `pdfx.color.devicen_colorants` (6.4.3.4): every spot of a DeviceN is in `/Colorants`.
pub(crate) fn devicen_colorants(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, DEVICEN_COLORANTS, out);
    let mut found = BTreeMap::new();
    for (page, space) in facts.polled(specials(facts)) {
        if let ColorSpace::DeviceN {
            names,
            colorants,
            process,
            ..
        } = space
        {
            for spot in spots(names, process) {
                if !colorants.iter().any(|c| c.as_bytes() == spot) {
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
    for (page, space) in facts.polled(specials(facts)) {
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

/// Structural form of an object (6.4.3.4): streams by decoded data, dictionaries without
/// `/Filter`, `/DecodeParms`, `/Length`; direct or indirect alike.
pub(crate) fn structure(
    facts: &Facts<'_>,
    value: &Value,
    depth: usize,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    if depth > 32 {
        return Err("objects nested deeper than 32".to_string());
    }
    let dict_items = |dict: &ifpdf_model::Dict, out: &mut Vec<u8>| -> Result<(), String> {
        let mut keys: Vec<&ifpdf_model::Name> = dict
            .iter()
            .map(|(k, _)| k)
            .filter(|k| !matches!(k.as_bytes(), b"Filter" | b"DecodeParms" | b"Length"))
            .collect();
        keys.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        out.extend_from_slice(b"<<");
        for key in keys {
            out.push(b'/');
            out.extend_from_slice(key.as_bytes());
            out.push(b' ');
            match value.key(key.as_bytes()) {
                Some(item) => structure(facts, &item, depth + 1, out)?,
                None => out.extend_from_slice(b"null"),
            }
        }
        out.extend_from_slice(b">>");
        Ok(())
    };
    if let Some(stream) = value.stream() {
        dict_items(&stream.dict, out)?;
        let data = facts.bytes(stream)?;
        out.extend_from_slice(format!("stream{}:", data.len()).as_bytes());
        out.extend_from_slice(&data);
        return Ok(());
    }
    match value.object() {
        Some(Object::Dict(dict)) => dict_items(dict, out)?,
        Some(Object::Array(items)) => {
            out.push(b'[');
            for index in 0..items.len() {
                match value.item(index) {
                    Some(item) => structure(facts, &item, depth + 1, out)?,
                    None => out.extend_from_slice(b"null"),
                }
                out.push(b' ');
            }
            out.push(b']');
        }
        Some(Object::Real(real)) => out.extend_from_slice(format!("{}", real.value()).as_bytes()),
        Some(Object::Int(int)) => out.extend_from_slice(format!("{}", *int as f64).as_bytes()),
        Some(other) => out.extend_from_slice(format!("{other:?}").as_bytes()),
        None => out.extend_from_slice(b"null"),
    }
    Ok(())
}

/// Structural form of a parsed alternate space: device spaces by name, others by the
/// object they came from.
fn alternate_form(facts: &Facts<'_>, space: &ColorSpace) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    match space {
        ColorSpace::IccBased {
            profile: Src::Value(value),
            ..
        } => {
            out.extend_from_slice(b"ICCBased ");
            structure(facts, value, 0, &mut out)?;
        }
        other => match device(other) {
            Some(name) => out.extend_from_slice(name.as_bytes()),
            None => out.extend_from_slice(format!("{other:?}").as_bytes()),
        },
    }
    Ok(out)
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
    let mut forms: BTreeMap<Vec<u8>, (u32, Vec<u8>)> = BTreeMap::new();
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
        if matches!(name.as_bytes(), b"All" | b"None") {
            continue;
        }
        let form = (|| -> Result<Vec<u8>, String> {
            let mut form = alternate_form(facts, alternate)?;
            form.push(b'|');
            match tint {
                Src::Value(value) => structure(facts, value, 0, &mut form)?,
                Src::Inline(object) => form.extend_from_slice(format!("{object:?}").as_bytes()),
            }
            Ok(form)
        })();
        let form = match form {
            Ok(form) => form,
            Err(reason) => {
                out.unchecked(
                    SEPARATION_CONSISTENT,
                    format!("page {page}: {reason}"),
                    Cause::File,
                );
                continue;
            }
        };
        let key = name.as_bytes().to_vec();
        match forms.get(&key) {
            None => {
                forms.insert(key, (page, form));
            }
            Some((_, known)) if *known != form && reported.insert(key.clone()) => {
                out.finding(
                    SEPARATION_CONSISTENT,
                    level,
                    place(page),
                    format!(
                        "Separation /{} with another tintTransform or alternateSpace",
                        String::from_utf8_lossy(&key)
                    ),
                );
            }
            Some(_) => {}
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

/// `pdfx.color.process_space` (6.4.3.4): `/Process /ColorSpace` of an NChannel is the
/// device space of the condition (or DeviceGray under CMYK).
pub(crate) fn process_space(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, PROCESS_SPACE, out);
    let list = attributes(facts);
    let mut found = BTreeMap::new();
    let mut condition_space = None;
    for (page, value) in facts.polled(list) {
        let Some(space) = value.key(b"Process").and_then(|p| p.key(b"ColorSpace")) else {
            continue;
        };
        if condition_space.is_none() {
            condition_space = Some(condition(facts, PROCESS_SPACE, out));
        }
        let Some(Some(cond)) = condition_space else {
            return;
        };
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
            PROCESS_SPACE,
            Level::Error,
            place(page),
            format!("/Process /ColorSpace {name} does not match the output intent"),
        );
    }
}

/// `pdfx.color.mixing_dotgain` (6.4.3.4): `/MixingHints` without `/DotGain`.
pub(crate) fn mixing_dotgain(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, MIXING_DOTGAIN, out);
    let mut pages = std::collections::BTreeSet::new();
    for (page, value) in facts.polled(attributes(facts)) {
        if value
            .key(b"MixingHints")
            .and_then(|m| m.key(b"DotGain"))
            .is_some()
        {
            pages.insert(page);
        }
    }
    for page in pages {
        out.finding(
            MIXING_DOTGAIN,
            Level::Error,
            place(page),
            "/MixingHints with /DotGain",
        );
    }
}

fn names(value: &Value) -> Vec<Vec<u8>> {
    match value.object() {
        Some(Object::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Object::Name(name) => Some(name.as_bytes().to_vec()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `pdfx.color.mixing_consistent` (6.4.3.4, T7): common inks of any two `/PrintingOrder`
/// in one order; one `/Solidities` value per ink.
pub(crate) fn mixing_consistent(facts: &Facts<'_>, out: &mut Collector) {
    let content = facts.content();
    failed(content, MIXING_CONSISTENT, out);
    let mut orders: Vec<(u32, Vec<Vec<u8>>)> = Vec::new();
    let mut solidities: BTreeMap<Vec<u8>, f64> = BTreeMap::new();
    let mut found = BTreeMap::new();
    for (page, value) in facts.polled(attributes(facts)) {
        let Some(hints) = value.key(b"MixingHints") else {
            continue;
        };
        if let Some(order) = hints.key(b"PrintingOrder") {
            let order = names(&order);
            for (_, other) in facts.polled(&orders) {
                let a: Vec<&Vec<u8>> = order.iter().filter(|n| other.contains(n)).collect();
                let b: Vec<&Vec<u8>> = other.iter().filter(|n| order.contains(n)).collect();
                if a != b {
                    found.entry("/PrintingOrder".to_string()).or_insert(page);
                }
            }
            orders.push((page, order));
        }
        if let Some(Object::Dict(dict)) = hints.key(b"Solidities").as_ref().and_then(Value::object)
        {
            for (ink, number) in dict.iter() {
                let number = match number {
                    Object::Int(int) => *int as f64,
                    Object::Real(real) => real.value(),
                    _ => continue,
                };
                let known = *solidities.entry(ink.as_bytes().to_vec()).or_insert(number);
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
            MIXING_CONSISTENT,
            Level::Error,
            place(page),
            format!("{what} differs between /MixingHints"),
        );
    }
}
