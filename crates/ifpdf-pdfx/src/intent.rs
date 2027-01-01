//! The X-4/X-4p output intent rules (15930-7 §6.4.1, 6.4.2.1, Annex A.1–A.2; T5, T6, T18).
use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_model::{Dict, Object};

use crate::X4p;
use crate::facts::{Facts, Got, Intent, Intents, Profile, got, text_of};
use crate::registry::{listed, registry_date};

/// `RegistryName` of the ICC registry (15930-7 §6.4.2.1).
const ICC_REGISTRY: &str = "http://www.color.org";

fn at(intent: &Intent, key: &str) -> Place {
    Place {
        object: intent.value.id(),
        key: Some(key.to_string()),
        ..Place::default()
    }
}

fn string(facts: &Facts<'_>, dict: &Dict, key: &[u8]) -> Option<String> {
    match got(facts.doc, dict.get(key)).object()? {
        Object::Str(bytes) => Some(ifpdf_info::text(bytes)),
        _ => None,
    }
}

/// The URI by RFC 3986 §6.2.2–6.2.3: the scheme and host in lower case, the default and the empty
/// port removed, an empty path — `/`. Not like `scheme://` — as is.
fn normalize(uri: &str) -> String {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return uri.to_string();
    };
    let scheme = scheme.to_ascii_lowercase();
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(cut);
    let mut authority = authority.to_ascii_lowercase();
    let default = match scheme.as_str() {
        "http" => ":80",
        "https" => ":443",
        _ => "",
    };
    if authority.ends_with(':') {
        authority.pop();
    } else if !default.is_empty() && authority.ends_with(default) {
        authority.truncate(authority.len() - default.len());
    }
    let tail = if tail.starts_with('/') {
        tail.to_string()
    } else {
        format!("/{tail}")
    };
    format!("{scheme}://{authority}{tail}")
}

fn icc_registry(name: &str) -> bool {
    normalize(name) == normalize(ICC_REGISTRY)
}

/// The URL kind: a scheme by RFC 3986 §3.1 and a non-empty remainder.
fn url_like(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        && !rest.is_empty()
}

/// 6.4.2.1: exactly one intent `/S /GTS_PDFX`.
pub(crate) fn count(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.count";
    let (n, broken) = match &facts.intents {
        Intents::Absent => (0, 0),
        Intents::Broken(reason) => {
            out.unchecked(RULE, reason.clone(), Cause::File);
            return;
        }
        Intents::List(_, broken) => (facts.gts().len(), broken.len()),
    };
    if n == 1 && broken == 0 {
        return;
    }
    if n <= 1 && broken > 0 {
        out.unchecked(
            RULE,
            format!("/OutputIntents items not read: {broken}"),
            Cause::File,
        );
        return;
    }
    out.finding(
        RULE,
        Level::Error,
        Place {
            key: Some("OutputIntents".to_string()),
            ..Place::default()
        },
        format!("intents /S /GTS_PDFX: {n}, exactly one is needed"),
    );
}

/// 6.4.2.1: `OutputConditionIdentifier` is present, a text string.
pub(crate) fn identifier(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        if string(facts, intent.dict(), b"OutputConditionIdentifier").is_none() {
            out.finding(
                "pdfx.oi.identifier",
                Level::Error,
                at(intent, "OutputConditionIdentifier"),
                "no OutputConditionIdentifier as a text string",
            );
        }
    }
}

/// 6.4.2.1: the identifier `Custom` (case-insensitive) — do not write.
pub(crate) fn custom(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        if let Some(oci) = string(facts, intent.dict(), b"OutputConditionIdentifier")
            && oci.eq_ignore_ascii_case("custom")
        {
            out.finding(
                "pdfx.oi.custom",
                Level::Warning,
                at(intent, "OutputConditionIdentifier"),
                format!("OutputConditionIdentifier {oci:?}"),
            );
        }
    }
}

/// The intent's `RegistryName`: no key — `None`; not a string — `Some(Err)`.
fn registry_of(facts: &Facts<'_>, intent: &Intent) -> Option<Result<String, ()>> {
    let found = got(facts.doc, intent.dict().get(b"RegistryName"));
    if found.missing() {
        return None;
    }
    Some(match found.object() {
        Some(Object::Str(bytes)) => Ok(ifpdf_info::text(bytes)),
        _ => Err(()),
    })
}

/// 6.4.2.1: `RegistryName` of the ICC registry is `http://www.color.org`; a snapshot entry with
/// another `RegistryName` is an error (T5).
pub(crate) fn registry_name(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.registry_name";
    for intent in facts.gts() {
        let problem = match registry_of(facts, intent) {
            None => continue,
            Some(Err(())) => "RegistryName is not a string".to_string(),
            Some(Ok(name)) if icc_registry(&name) => continue,
            Some(Ok(name)) => match string(facts, intent.dict(), b"OutputConditionIdentifier") {
                Some(oci) if listed(&oci) => format!(
                    "condition {oci:?} is from the ICC registry, RegistryName is {name:?}, {ICC_REGISTRY:?} is needed"
                ),
                _ => continue,
            },
        };
        out.finding(RULE, Level::Error, at(intent, "RegistryName"), problem);
    }
}

/// `pdfx.oi.registry_required` (15930-1 §6.3.2, 15930-3 §6.2.2): an identifier that is an
/// entry of the ICC registry (by the snapshot, T5) needs `RegistryName`.
pub(crate) fn registry_required(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        if let Some(oci) = string(facts, intent.dict(), b"OutputConditionIdentifier")
            && listed(&oci)
            && registry_of(facts, intent).is_none()
        {
            out.finding(
                "pdfx.oi.registry_required",
                Level::Error,
                at(intent, "RegistryName"),
                format!("condition {oci:?} is an ICC registry entry, and RegistryName is missing"),
            );
        }
    }
}

/// 6.4.2.1: with the ICC `RegistryName` the identifier is the name of a registry entry; not in the
/// snapshot — a `warning` with the snapshot date (T5).
pub(crate) fn registry_entry(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        let Some(Ok(name)) = registry_of(facts, intent) else {
            continue;
        };
        if !icc_registry(&name) {
            continue;
        }
        if let Some(oci) = string(facts, intent.dict(), b"OutputConditionIdentifier")
            && !listed(&oci)
        {
            out.finding(
                "pdfx.oi.registry_entry",
                Level::Warning,
                at(intent, "OutputConditionIdentifier"),
                format!(
                    "OutputConditionIdentifier {oci:?} is not in the ICC registry snapshot of {}",
                    registry_date()
                ),
            );
        }
    }
}

/// 6.4.2.1: a `RegistryName` that is not ICC — the registry URL should be given.
pub(crate) fn registry_url(facts: &Facts<'_>, out: &mut Collector) {
    for intent in facts.gts() {
        if let Some(Ok(name)) = registry_of(facts, intent)
            && !icc_registry(&name)
            && !url_like(&name)
        {
            out.finding(
                "pdfx.oi.registry_url",
                Level::Warning,
                at(intent, "RegistryName"),
                format!("RegistryName {name:?} is not a URL"),
            );
        }
    }
}

/// 6.4.2.1: `DestOutputProfile` is present, `DestOutputProfileRef` is not (X-4).
pub(crate) fn profile_embedded(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_embedded";
    if crate::old(facts.part) {
        profile_embedded_old(facts, out);
        return;
    }
    for intent in facts.gts() {
        let embedded = got(facts.doc, intent.dict().get(b"DestOutputProfile"));
        match &embedded {
            Got::Missing => out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfile"),
                "no DestOutputProfile",
            ),
            Got::Broken(reason) => out.unchecked(RULE, reason.clone(), Cause::File),
            _ if embedded.stream().is_none() => out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfile"),
                "DestOutputProfile is not a stream",
            ),
            _ => {}
        }
        if !got(facts.doc, intent.dict().get(b"DestOutputProfileRef")).missing() {
            out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfileRef"),
                "DestOutputProfileRef in X-4",
            );
        }
    }
}

/// `pdfx.oi.profile_atob1` (15930-1 §6.3.2): the profile of the output intent has an
/// `A2B1` tag (ICC.1:2010 §9.2.2). A missing profile is `pdfx.oi.profile_embedded`.
pub(crate) fn profile_atob1(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_atob1";
    for intent in facts.gts() {
        let found = got(facts.doc, intent.dict().get(b"DestOutputProfile"));
        let Some(stream) = found.stream() else {
            continue;
        };
        let tags = facts.bytes(stream).and_then(|bytes| tag_signatures(&bytes));
        match tags {
            Err(reason) => out.unchecked(
                RULE,
                format!("output intent profile: {reason}"),
                Cause::File,
            ),
            Ok(tags) if tags.iter().any(|tag| tag == b"A2B1") => {}
            Ok(_) => out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfile"),
                "the output intent profile has no A2B1 tag",
            ),
        }
    }
}

/// Tag signatures of an ICC profile: the tag count at byte 128, then 12-byte entries whose
/// first 4 bytes are the signature (ICC.1:2010 §7.3, table 24).
fn tag_signatures(bytes: &[u8]) -> Result<Vec<[u8; 4]>, String> {
    let count = bytes
        .get(128..132)
        .and_then(|count| <[u8; 4]>::try_from(count).ok())
        .map(u32::from_be_bytes)
        .ok_or("shorter than its tag count (byte 128)")?;
    let end = usize::try_from(count)
        .ok()
        .and_then(|count| count.checked_mul(12))
        .and_then(|size| size.checked_add(132))
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| format!("tag table of {count} entries beyond the profile"))?;
    Ok(bytes
        .get(132..end)
        .unwrap_or_default()
        .as_chunks::<12>()
        .0
        .iter()
        .map(|entry| {
            let [a, b, c, d, ..] = *entry;
            [a, b, c, d]
        })
        .collect())
}

/// `pdfx.oi.profile_embedded` of the old parts (T21). A present profile must be a stream. Without
/// one: - X-1:2001, X-1a:2001 (15930-1 §6.3.2), X-3:2002 (15930-3 §6.2.2): the profile is required
/// for a condition outside the ICC registry; "outside" is by the registry snapshot (T5), which may
/// lag, so a `warning`. The X-3:2002 exemption "all colour in the condition's model" is not read
/// (`requirements.md`: partial); - X-1a:2003, X-3:2003 (15930-4 and 15930-6 §6.2.2): required
/// without `RegistryName` `http://www.color.org`, an `error`. In X-3:2003 it is required also when
/// printing elements use colorimetric spaces; this rule reads no content stream (a `Document`
/// rule), so with the ICC `RegistryName` it gives `unchecked` `Engine`.
fn profile_embedded_old(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_embedded";
    let part = facts.part;
    for intent in facts.gts() {
        let embedded = got(facts.doc, intent.dict().get(b"DestOutputProfile"));
        match &embedded {
            Got::Missing => {}
            Got::Broken(reason) => {
                out.unchecked(RULE, reason.clone(), Cause::File);
                continue;
            }
            _ if embedded.stream().is_none() => {
                out.finding(
                    RULE,
                    Level::Error,
                    at(intent, "DestOutputProfile"),
                    "DestOutputProfile is not a stream",
                );
                continue;
            }
            _ => continue,
        }
        if *part == crate::X1a2003 || *part == crate::X3_2003 {
            match registry_of(facts, intent) {
                Some(Ok(name)) if icc_registry(&name) => {
                    if *part == crate::X3_2003 {
                        out.unchecked(
                            RULE,
                            "no DestOutputProfile: colorimetric spaces of printing elements \
                             (15930-6 §6.2.2) are not read by this rule",
                            Cause::Engine,
                        );
                    }
                }
                _ => out.finding(
                    RULE,
                    Level::Error,
                    at(intent, "DestOutputProfile"),
                    format!("no DestOutputProfile, and RegistryName is not {ICC_REGISTRY:?}"),
                ),
            }
            continue;
        }
        let oci = string(facts, intent.dict(), b"OutputConditionIdentifier");
        if !oci.as_deref().is_some_and(listed) {
            out.finding(
                RULE,
                Level::Warning,
                at(intent, "DestOutputProfile"),
                format!(
                    "no DestOutputProfile, and OutputConditionIdentifier {} is not in the ICC \
                     registry snapshot of {}",
                    oci.map_or("(none)".to_string(), |oci| format!("{oci:?}")),
                    registry_date()
                ),
            );
        }
    }
}

/// The profile header by the `GTS_PDFX` intents for a rule: X-4p — `unchecked` 'set' (T18); no
/// profile — skipped (`pdfx.oi.profile_embedded`); unreadable — `unchecked`.
fn headers(facts: &Facts<'_>, out: &mut Collector, rule: &'static str) -> Vec<(Place, Vec<u8>)> {
    if *facts.part == X4p {
        out.unchecked(
            rule,
            "set: the X-4p profile is an external file, the engine does not open it",
            Cause::File,
        );
        return Vec::new();
    }
    let mut list = Vec::new();
    for intent in facts.gts() {
        match facts.profile(intent) {
            Profile::Missing => {}
            Profile::Broken(reason) => out.unchecked(rule, reason, Cause::File),
            Profile::Header(bytes) => list.push((at(intent, "DestOutputProfile"), bytes)),
        }
    }
    list
}

/// 6.4.2.1: the profile class is `prtr` (ICC.1:2022 §7.2.5: bytes 12–15).
pub(crate) fn profile_class(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_class";
    for (place, bytes) in headers(facts, out, RULE) {
        let class = bytes.get(12..16);
        if class != Some(b"prtr".as_slice()) {
            out.finding(
                RULE,
                Level::Error,
                place,
                format!(
                    "profile class {:?}, prtr is needed",
                    class.map(String::from_utf8_lossy)
                ),
            );
        }
    }
}

/// 6.4.2.1, NOTE 5: the profile version is 2.x or 4.0–4.2 (T6 a; ICC.1:2022 §7.2.4: byte 8 is the
/// major, the high nibble of byte 9 is the minor). The old parts name ICC.1:1998-09: any 2.x, and
/// 4.x is an error (T6 a).
pub(crate) fn profile_version(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.profile_version";
    let old = crate::old(facts.part);
    for (place, bytes) in headers(facts, out, RULE) {
        let version = bytes
            .get(8)
            .zip(bytes.get(9))
            .map(|(&major, &minor)| (major, minor >> 4));
        let ok = matches!(version, Some((2, _))) || (!old && matches!(version, Some((4, 0..=2))));
        if !ok {
            out.finding(
                RULE,
                Level::Error,
                place,
                match version {
                    Some((major, minor)) if old => {
                        format!("profile version {major}.{minor}: the part needs 2.x")
                    }
                    Some((major, minor)) => {
                        format!("profile version {major}.{minor}: 2.x or 4.0–4.2 is needed")
                    }
                    None => "profile header is shorter than 10 bytes".to_string(),
                },
            );
        }
    }
}

/// 6.4.1: the condition is 1, 3 or 4 channels: the profile space `GRAY`, `RGB `, `CMYK` (ICC.1:2022
/// §7.2.6: bytes 16–19). X-1a (15930-1 §6.3.2, 15930-4 §6.2.2): the data are CMYK, grey and spots,
/// so the condition is `CMYK` (T21).
pub(crate) fn channels(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.oi.channels";
    let old = crate::old(facts.part);
    for (place, bytes) in headers(facts, out, RULE) {
        let space = bytes.get(16..20);
        if old && space != Some(b"CMYK".as_slice()) {
            out.finding(
                RULE,
                Level::Error,
                place,
                format!(
                    "profile colour space {:?}: the part needs CMYK",
                    space.map(String::from_utf8_lossy)
                ),
            );
        } else if !old && !matches!(space, Some(b"GRAY" | b"RGB " | b"CMYK")) {
            out.finding(
                RULE,
                Level::Error,
                place,
                format!(
                    "profile space {:?}: GRAY, RGB or CMYK is needed",
                    space.map(String::from_utf8_lossy)
                ),
            );
        }
    }
}

/// 6.4.2.1: `OutputCondition` should be given. X-1 and X-1a:2001 (15930-1 §6.3.2): only when the
/// identifier is not a registry entry (by the snapshot, T5).
pub(crate) fn condition(facts: &Facts<'_>, out: &mut Collector) {
    let x1 = *facts.part == crate::X1_2001 || *facts.part == crate::X1a2001;
    for intent in facts.gts() {
        if x1
            && string(facts, intent.dict(), b"OutputConditionIdentifier")
                .is_some_and(|oci| listed(&oci))
        {
            continue;
        }
        if got(facts.doc, intent.dict().get(b"OutputCondition")).missing() {
            out.finding(
                "pdfx.oi.condition",
                Level::Warning,
                at(intent, "OutputCondition"),
                "no OutputCondition",
            );
        }
    }
}

/// 6.4.2.1 NOTE 7, PDF Reference 1.6 Table 10.50: the identifier is not in the registry snapshot
/// and there is no `Info` — a `warning` with the snapshot date (T5).
pub(crate) fn info(facts: &Facts<'_>, out: &mut Collector) {
    // X-3:2002 (15930-3 §6.2.2): `Info` should be present whatever the identifier.
    if *facts.part == crate::X3_2002 {
        for intent in facts.gts() {
            if got(facts.doc, intent.dict().get(b"Info")).missing() {
                out.finding(
                    "pdfx.oi.info",
                    Level::Warning,
                    at(intent, "Info"),
                    "no Info in the output intent",
                );
            }
        }
        return;
    }
    for intent in facts.gts() {
        let Some(oci) = string(facts, intent.dict(), b"OutputConditionIdentifier") else {
            continue;
        };
        if !listed(&oci) && got(facts.doc, intent.dict().get(b"Info")).missing() {
            out.finding(
                "pdfx.oi.info",
                Level::Warning,
                at(intent, "Info"),
                format!(
                    "OutputConditionIdentifier {oci:?} is not in the ICC registry snapshot of {}, and there is no Info",
                    registry_date()
                ),
            );
        }
    }
}

/// A.1: a 'file + external profile' set — the external profile is not checked (T18).
pub(crate) fn x4p_set(_facts: &Facts<'_>, out: &mut Collector) {
    out.unchecked(
        "pdfx.x4p.set",
        "set: the engine does not open an external profile by URLs",
        Cause::File,
    );
}

/// A.2: `DestOutputProfileRef` with all keys, without `ColorantTable`; no `DestOutputProfile`.
pub(crate) fn x4p_profile_ref(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = "pdfx.x4p.profile_ref";
    for intent in facts.gts() {
        let mut problems = Vec::new();
        if !got(facts.doc, intent.dict().get(b"DestOutputProfile")).missing() {
            problems.push("DestOutputProfile in X-4p".to_string());
        }
        let reference = got(facts.doc, intent.dict().get(b"DestOutputProfileRef"));
        match (&reference, reference.dict()) {
            (Got::Broken(reason), _) => {
                out.unchecked(RULE, reason.clone(), Cause::File);
                continue;
            }
            (Got::Missing, _) => problems.push("no DestOutputProfileRef".to_string()),
            (_, None) => problems.push("DestOutputProfileRef is not a dictionary".to_string()),
            (_, Some(dict)) => profile_ref(facts, dict, &mut problems),
        }
        for problem in problems {
            out.finding(
                RULE,
                Level::Error,
                at(intent, "DestOutputProfileRef"),
                problem,
            );
        }
    }
}

fn profile_ref(facts: &Facts<'_>, dict: &Dict, problems: &mut Vec<String>) {
    if string(facts, dict, b"ProfileName").is_none() {
        problems.push("ProfileName is not a text string".to_string());
    }
    let raw = |key: &[u8]| match got(facts.doc, dict.get(key)).object() {
        Some(Object::Str(bytes)) => Some(bytes.clone()),
        _ => None,
    };
    if raw(b"CheckSum").is_none_or(|sum| sum.len() != 16) {
        problems.push("CheckSum is not a string of 16 bytes".to_string());
    }
    match raw(b"ProfileCS") {
        Some(cs) if matches!(cs.as_slice(), b"GRAY" | b"CMYK" | b"RGB ") => {}
        _ => problems.push("ProfileCS is not GRAY, CMYK or 'RGB '".to_string()),
    }
    if raw(b"ICCVersion").is_none() {
        problems.push("ICCVersion is not a string".to_string());
    }
    if !got(facts.doc, dict.get(b"ColorantTable")).missing() {
        problems.push("ColorantTable in X-4p".to_string());
    }
    let urls = got(facts.doc, dict.get(b"URLs"));
    let items = match urls.object() {
        Some(Object::Array(items)) if !items.is_empty() => items.clone(),
        _ => {
            problems.push("URLs is not a non-empty array".to_string());
            return;
        }
    };
    for (index, item) in items.iter().enumerate() {
        let spec = got(facts.doc, Some(item));
        let Some(spec) = spec.dict() else {
            problems.push(format!(
                "URLs[{index}] is not a file specification dictionary"
            ));
            continue;
        };
        if spec.get(b"FS").and_then(Object::as_name) != Some(b"URL".as_slice()) {
            problems.push(format!(
                "URLs[{index}] is not a URL specification (/FS /URL)"
            ));
        }
        if text_of(spec.get(b"F")).is_none() {
            problems.push(format!("URLs[{index}] has no /F"));
        }
        for key in ["EF", "DOS", "Mac", "Unix"] {
            if spec.contains_key(key.as_bytes()) {
                problems.push(format!("URLs[{index}] has the key /{key}"));
            }
        }
    }
}
