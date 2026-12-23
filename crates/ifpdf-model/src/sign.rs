//! Signatures on save: whether the document is signed and the `pdf.signature` warnings of the
//! full save in `Saved::warnings`. Checking signatures and signing are out of the task. Reading
//! signatures and permissions (`Source`, `signed`, `perms`, `docmdp`, `present`) is an API for
//! the product's appending rules (`pdfe-incremental`).
//!
//! A document is signed if the catalog has `/Perms` (§12.8.4), `/AcroForm /SigFlags` has bit 2
//! AppendOnly (Table 219), or the tree `/AcroForm /Fields` has a field `/FT /Sig` with a `/V`
//! dictionary (§12.7.4.5). `/FT` and `/V` are inherited (§12.7.3.1, Table 220). Bit 1
//! SignaturesExist alone is an empty signature field, not a signature.
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_cos::{Body, Dict, Error, File, Limits, ObjId, Object, Parsed, Store, Warning};

use crate::document::Document;
use crate::read::number;

const CODE: &str = "pdf.signature";

/// The full write of a signed document.
pub(crate) const FULL: &str = "full save makes digital signatures invalid";
/// An addition to [`FULL`] with `/Perms /DocMDP` with P = 1.
pub(crate) const FINAL: &str =
    "certifying signature forbids any edit (DocMDP P = 1, ISO 32000-1 Table 254)";
/// P by default (Table 254).
const DEFAULT_P: i64 = 2;

/// Full write warnings: a signed document — [`FULL`], with `/Perms /DocMDP` with P = 1 — with the
/// addition [`FINAL`]; signature fields not read — a warning with the reason.
pub(crate) fn warnings(doc: &Document) -> Vec<Warning> {
    let src = Source::of(doc);
    let mut out = Vec::new();
    match signed(src) {
        Ok(true) => {
            let p = perms(src)
                .ok()
                .flatten()
                .and_then(|perms| docmdp(src, &perms).ok().flatten());
            out.push(warning(if p == Some(1) {
                format!("{FULL}; {FINAL}")
            } else {
                FULL.to_string()
            }));
        }
        Ok(false) => {}
        Err(text) => out.push(warning(format!("signature fields are not checked: {text}"))),
    }
    out
}

/// The source revision of the document: the untouched file as it was parsed on opening
/// (`Store::file`). Signatures and their permissions belong to the source bytes, and edits of the
/// change layer do not affect the rule: an edit that removed `/Perms`, changed P or replaced the
/// catalog does not lift the P = 1 prohibition, and one that added `/Perms` does not create a
/// signature.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    store: &'a Store,
    limits: &'a Limits,
}

impl<'a> Source<'a> {
    pub fn of(doc: &'a Document) -> Self {
        Source {
            store: &doc.store,
            limits: &doc.limits,
        }
    }

    /// A source object: `None` — absent (§7.3.10); a read error — text.
    fn get(self, id: ObjId) -> Result<Option<Arc<Parsed>>, String> {
        let source = self.store.file().map_or(Ok(None), |file| file.get(id));
        source.map_err(|error| failed(id, &error))
    }

    /// The end of the reference chain of `id` in the source (ISO 32000-2 §7.3.10): its number and
    /// the object read there (`None` — absent); a chain that loops — the loop text. `chains`
    /// remembers where the chain of every object of a walked path ends: the walks of one call are
    /// linear in the file.
    fn reach(self, id: ObjId, chains: &mut Chains) -> Result<(ObjId, Option<Arc<Parsed>>), String> {
        let mut path = Vec::new();
        let mut seen = BTreeSet::new();
        let mut at = id;
        let parsed = loop {
            if let Some(end) = chains.get(&at) {
                at = *end;
                break self.get(at)?;
            }
            if !seen.insert(at) {
                return Err(format!(
                    "object {} refers to a reference chain that loops at object {}",
                    number(id),
                    number(at)
                ));
            }
            let parsed = self.get(at)?;
            match parsed.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Object(Object::Ref(next))) => {
                    path.push(at);
                    at = *next;
                }
                _ => break parsed,
            }
        };
        chains.extend(path.into_iter().map(|link| (link, at)));
        Ok((at, parsed))
    }

    /// The source catalog (the `/Root` of its trailer); without a source — empty.
    fn catalog(self) -> Result<Dict, String> {
        let Some(root) = self.store.file().map(File::root) else {
            return Ok(Dict::default());
        };
        match self.get(root)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Dict(catalog))) => Ok(catalog.clone()),
            _ => Err("source catalog is not a dictionary".into()),
        }
    }
}

/// Where the reference chains of the source end, by every object of a walked path ([`Source::reach`]).
type Chains = BTreeMap<ObjId, ObjId>;

fn warning(text: String) -> Warning {
    Warning {
        code: CODE,
        text,
        object: None,
        offset: None,
    }
}

/// A value after dereferencing, a reference chain to its end (§7.3.10): `null` (§7.3.7: the same
/// as no key) and a reference to a missing or free object (§7.3.10) — `None`; a read error or a
/// chain that loops — the text for the warning. A stream — `Some(Object::Null)`: 'not that type'
/// at every call site (a dictionary, array, name or number is expected).
fn resolve(
    src: Source<'_>,
    chains: &mut Chains,
    object: &Object,
) -> Result<Option<Object>, String> {
    let Object::Ref(id) = object else {
        return Ok(Some(object.clone()).filter(|object| *object != Object::Null));
    };
    let (_, parsed) = src.reach(*id, chains)?;
    Ok(parsed.and_then(|parsed| match &parsed.body {
        Body::Object(Object::Null) => None,
        Body::Object(object) => Some(object.clone()),
        Body::Stream(_) => Some(Object::Null),
    }))
}

/// Whether a key has a value (`null` — no, §7.3.7); a read error — it has: the signature rule is
/// cautious. The product uses the same to check `/Perms /UR3` when appending.
pub fn present(src: Source<'_>, dict: &Dict, key: &[u8]) -> bool {
    !matches!(entry(src, &mut Chains::new(), dict, key), Ok(None))
}

fn failed(id: ObjId, error: &Error) -> String {
    format!("object {}: {}", number(id), error.message)
}

/// The catalog's `/Perms`: a dictionary or `None`.
pub fn perms(src: Source<'_>) -> Result<Option<Dict>, String> {
    let catalog = src.catalog()?;
    let Some(raw) = catalog.get(b"Perms") else {
        return Ok(None);
    };
    match resolve(src, &mut Chains::new(), raw)? {
        None => Ok(None),
        Some(Object::Dict(dict)) => Ok(Some(dict)),
        Some(_) => Err("catalog /Perms is not a dictionary".into()),
    }
}

/// P of the certifying signature `/Perms /DocMDP` (Table 258): the signature dictionary →
/// `/Reference` (Table 252) → the reference dictionary with `/TransformMethod /DocMDP` (Table 253)
/// → `/TransformParams /P` (Table 254). `None` — no `/DocMDP`. No `/Reference`, DocMDP reference,
/// `/TransformParams` or `/P` — 2, the default value of Table 254.
pub fn docmdp(src: Source<'_>, perms: &Dict) -> Result<Option<i64>, String> {
    let Some(raw) = perms.get(b"DocMDP") else {
        return Ok(None);
    };
    let chains = &mut Chains::new();
    let signature = match resolve(src, chains, raw)? {
        None => return Ok(None),
        Some(Object::Dict(signature)) => signature,
        Some(_) => return Err("/Perms /DocMDP is not a signature dictionary".into()),
    };
    let references = match entry(src, chains, &signature, b"Reference")? {
        None => return Ok(Some(DEFAULT_P)),
        Some(Object::Array(references)) => references,
        // Table 258 calls `/Reference` a reference dictionary, Table 252 — an array of such.
        Some(reference @ Object::Dict(_)) => vec![reference],
        Some(_) => return Err("DocMDP signature /Reference is not an array".into()),
    };
    for reference in references {
        let reference = match resolve(src, chains, &reference)? {
            None => continue,
            Some(Object::Dict(reference)) => reference,
            Some(_) => return Err("DocMDP signature /Reference item is not a dictionary".into()),
        };
        let method = entry(src, chains, &reference, b"TransformMethod")?;
        if !matches!(&method, Some(Object::Name(name)) if name.as_bytes() == b"DocMDP") {
            continue;
        }
        let params = match entry(src, chains, &reference, b"TransformParams")? {
            None => return Ok(Some(DEFAULT_P)),
            Some(Object::Dict(params)) => params,
            Some(_) => return Err("DocMDP /TransformParams is not a dictionary".into()),
        };
        return match entry(src, chains, &params, b"P")? {
            None => Ok(Some(DEFAULT_P)),
            Some(Object::Int(p)) => Ok(Some(p)),
            Some(Object::Real(p)) if p.value().fract() == 0.0 && p.value().abs() < 1e15 => {
                Ok(Some(p.value() as i64))
            }
            Some(_) => Err("DocMDP /P is not an integer".into()),
        };
    }
    Ok(Some(DEFAULT_P))
}

/// The value of the key `key` after dereferencing; no key — `None`.
fn entry(
    src: Source<'_>,
    chains: &mut Chains,
    dict: &Dict,
    key: &[u8],
) -> Result<Option<Object>, String> {
    match dict.get(key) {
        None => Ok(None),
        Some(raw) => resolve(src, chains, raw),
    }
}

/// Whether the document is signed (R11).
pub fn signed(src: Source<'_>) -> Result<bool, String> {
    signed_with(src, &mut Walk::default())
}

/// [`signed`] with a field walk count.
pub(crate) fn signed_with(src: Source<'_>, walk: &mut Walk) -> Result<bool, String> {
    let catalog = src.catalog()?;
    if present(src, &catalog, b"Perms") {
        return Ok(true);
    }
    let Some(raw) = catalog.get(b"AcroForm") else {
        return Ok(false);
    };
    let chains = &mut Chains::new();
    let form = match resolve(src, chains, raw)? {
        None => return Ok(false),
        Some(Object::Dict(form)) => form,
        Some(_) => return Err("/AcroForm is not a dictionary".into()),
    };
    if let Some(flags) = form.get(b"SigFlags")
        && let Some(Object::Int(flags)) = resolve(src, chains, flags)?
        && flags & 2 != 0
    {
        return Ok(true);
    }
    let Some(raw) = form.get(b"Fields") else {
        return Ok(false);
    };
    let roots = match resolve(src, chains, raw)? {
        None => return Ok(false),
        Some(Object::Array(roots)) => roots,
        Some(_) => return Err("/Fields is not an array".into()),
    };
    fields(src, chains, roots, walk)
}

/// A field in the walk: an `/Fields` or `/Kids` item, the inherited `/FT` and `/V` (shared by all
/// children, without a copy), the depth.
struct Item {
    object: Object,
    kind: Option<Rc<Object>>,
    value: Option<Rc<Object>>,
    depth: usize,
}

/// The field walk count: the items put on the stack during the walk, and the greatest stack size.
#[derive(Debug, Default)]
pub(crate) struct Walk {
    pub(crate) pushed: usize,
    pub(crate) peak: usize,
}

/// A walk of the field tree without recursion: `/Kids` nesting ≤ `Limits::depth`; a field and a
/// `/Kids` array by reference — once (a repeat is skipped); the items put on the stack during the
/// walk — at most `Limits::items`, beyond — 'limit'. This makes the walk linear in the file size:
/// each object by reference is read and copied at most once.
fn fields(
    src: Source<'_>,
    chains: &mut Chains,
    roots: Vec<Object>,
    walk: &mut Walk,
) -> Result<bool, String> {
    let mut stack: Vec<Item> = Vec::new();
    push(src, &mut stack, walk, roots, (None, None, 0))?;
    let mut visited = BTreeSet::new();
    let mut arrays = BTreeSet::new();
    while let Some(item) = stack.pop() {
        // `/FT`, `/V` and `/Kids` of a field: for a field by reference — copies from the file
        // value, for a direct one — `/Kids` is taken out without a copy.
        let (kind, value, kids) = match item.object {
            Object::Ref(id) => {
                if !visited.insert(id) {
                    continue;
                }
                // A field by a reference chain: the one at its end, once.
                let (end, parsed) = src.reach(id, chains)?;
                if end != id && !visited.insert(end) {
                    continue;
                }
                let Some(parsed) = parsed else {
                    continue;
                };
                match &parsed.body {
                    Body::Object(Object::Dict(field)) => {
                        (own(field, b"FT"), own(field, b"V"), own(field, b"Kids"))
                    }
                    // A stream instead of a field is skipped, as `null`.
                    Body::Object(Object::Null) | Body::Stream(_) => continue,
                    Body::Object(_) => return Err(NOT_FIELD.into()),
                }
            }
            Object::Dict(mut field) => (
                own(&field, b"FT"),
                own(&field, b"V"),
                field.remove(b"Kids").filter(|kids| *kids != Object::Null),
            ),
            Object::Null => continue,
            _ => return Err(NOT_FIELD.into()),
        };
        // The pair (`/FT`, `/V`) of a field without its own keys is the same as the parent's, and
        // already checked.
        let own = kind.is_some() || value.is_some();
        let kind = kind.map(Rc::new).or(item.kind);
        let value = value.map(Rc::new).or(item.value);
        if own
            && let (Some(kind), Some(value)) = (&kind, &value)
            && is(
                src,
                chains,
                kind,
                |kind| matches!(kind, Object::Name(name) if name.as_bytes() == b"Sig"),
            )?
            && is(src, chains, value, |value| matches!(value, Object::Dict(_)))?
        {
            return Ok(true);
        }
        let kids = match kids {
            None => continue,
            Some(Object::Array(kids)) => kids,
            Some(Object::Ref(id)) => {
                // An array by reference — once: a repeat does not put its items again.
                if !arrays.insert(id) {
                    continue;
                }
                let (end, parsed) = src.reach(id, chains)?;
                if end != id && !arrays.insert(end) {
                    continue;
                }
                let Some(parsed) = parsed else {
                    continue;
                };
                match &parsed.body {
                    Body::Object(Object::Array(kids)) => kids.clone(),
                    Body::Object(Object::Null) => continue,
                    _ => return Err(NOT_KIDS.into()),
                }
            }
            Some(_) => return Err(NOT_KIDS.into()),
        };
        let depth = item.depth + 1;
        if depth > src.limits.depth && !kids.is_empty() {
            return Err("field /Kids nesting exceeds the limit".into());
        }
        push(src, &mut stack, walk, kids, (kind, value, depth))?;
    }
    Ok(false)
}

const NOT_FIELD: &str = "/Fields or /Kids item is not a dictionary";

/// A field's own key: a direct `null` is the same as no key (§7.3.7), and `/FT`, `/V` are inherited
/// from the parent.
fn own(field: &Dict, key: &[u8]) -> Option<Object> {
    field
        .get(key)
        .filter(|value| **value != Object::Null)
        .cloned()
}

const NOT_KIDS: &str = "field /Kids is not an array";

/// Put items on the walk stack: the count per walk — at most `Limits::items`.
fn push(
    src: Source<'_>,
    stack: &mut Vec<Item>,
    walk: &mut Walk,
    objects: Vec<Object>,
    (kind, value, depth): (Option<Rc<Object>>, Option<Rc<Object>>, usize),
) -> Result<(), String> {
    let limit = src.limits.items;
    walk.pushed = walk.pushed.saturating_add(objects.len());
    if walk.pushed > limit {
        return Err(format!(
            "limit: more than {limit} items in the walk of /Fields and /Kids (Limits::items)"
        ));
    }
    stack.extend(objects.into_iter().rev().map(|object| Item {
        object,
        kind: kind.clone(),
        value: value.clone(),
        depth,
    }));
    walk.peak = walk.peak.max(stack.len());
    Ok(())
}

/// A value (direct or by reference) satisfies `test` — without a copy of the value.
fn is(
    src: Source<'_>,
    chains: &mut Chains,
    object: &Object,
    test: impl FnOnce(&Object) -> bool,
) -> Result<bool, String> {
    match object {
        Object::Ref(id) => Ok(src
            .reach(*id, chains)?
            .1
            .is_some_and(|parsed| matches!(&parsed.body, Body::Object(object) if test(object)))),
        object => Ok(test(object)),
    }
}

#[cfg(test)]
mod tests;
