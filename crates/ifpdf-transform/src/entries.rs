//! The colour entries of annotations, fields and the form: `/C`, `/IC`, `/MK /BC`, `/MK /BG` —
//! arrays of 1, 3, 4 numbers, `/DA` — a string of operators (§12.7.4.3). The conversion leaves
//! them untouched; [`appearances_refused`] — the refusal of `/NeedAppearances true` (item 6).
//!
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::ColorSpace;
use ifpdf_cos::lexer::{Lexer, TokenKind};
use ifpdf_model::{Document, ObjId, Object, Step, Value};

use crate::error::{Error, code};
use crate::pass::{Colors, Kind, ValueAt};

/// A place for refusals and warnings: `obj N G`, the path, the key.
fn place(at: &Value, key: &[u8]) -> String {
    let holder = at.holder();
    let mut text = format!("obj {} {}", holder.num, holder.r#gen);
    for step in at.path() {
        match step {
            Step::Key(key) => {
                text.push_str(" /");
                text.push_str(&String::from_utf8_lossy(key.name().as_bytes()));
            }
            Step::Index(i) => text.push_str(&format!("[{i}]")),
        }
    }
    if !key.is_empty() {
        text.push_str(" /");
        text.push_str(&String::from_utf8_lossy(key));
    }
    text
}

fn written_at(value: &Value) -> ValueAt {
    (value.holder(), value.path().to_vec())
}

/// The role of a holder dictionary (item 2).
#[derive(Clone, Copy, Debug, Default)]
struct Role {
    /// An annotation: an element of `/Annots` or a field tree dictionary with `/Subtype`.
    annotation: bool,
    /// A node of the `/AcroForm /Fields` tree.
    field: bool,
    /// The `/AcroForm` dictionary.
    form: bool,
    /// The `/MK` dictionary.
    mk: bool,
    /// A widget (`/Subtype /Widget` or a field tree node): `/MK` under the `/Default*` from `/DR`.
    widget: bool,
}

/// A dictionary that holds entries: lent, many widgets and pages can share what it names.
struct Holder {
    dict: Value,
    role: Role,
}

/// The work of the holder traversal and the write goes into the `limits.work` count after the
/// streams (principle 7): an array element, a holder, an entry, a `/DA` token, a path step, a
/// `/Parent` ancestor.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Work {
    pub(crate) used: u64,
    pub(crate) limit: u64,
}

impl Work {
    /// Count `n` units; `false` — the limit is exceeded.
    fn tick(&mut self, n: u64) -> bool {
        self.used = self.used.saturating_add(n);
        self.used <= self.limit
    }

    fn check(&mut self, n: u64) -> Result<(), Error> {
        if self.tick(n) {
            Ok(())
        } else {
            Err(Error::new(
                code::LIMIT,
                "annotation entries: work limit exceeded",
            ))
        }
    }
}

/// The object `id`; a stream, a free or a broken one: `None`.
fn object(doc: &Document, id: ObjId) -> Option<Value> {
    let value = doc.value(id).ok().flatten()?;
    value.stream().is_none().then_some(value)
}

/// The value itself or the object it names.
fn resolve(doc: &Document, value: Value) -> Option<Value> {
    match value.object() {
        Some(Object::Ref(id)) => object(doc, *id),
        _ => Some(value),
    }
}

/// The entry `key` of `value`, resolved.
fn entry(doc: &Document, value: &Value, key: &[u8]) -> Option<Value> {
    resolve(doc, value.key(key)?)
}

fn has(value: &Value, key: &[u8]) -> bool {
    value.dict().is_some_and(|dict| dict.contains_key(key))
}

fn subtype_is(value: &Value, name: &[u8]) -> bool {
    let subtype = value.dict().and_then(|dict| dict.get(b"Subtype"));
    subtype.and_then(Object::as_name) == Some(name)
}

/// The holder traversal of item 2: the pages' `/Annots`, `/AcroForm`, the `/Fields` → `/Kids` tree,
/// the `/MK` dictionaries. A repeated place is one holder with a merged role.
struct Walk<'d> {
    doc: &'d Document,
    depth: usize,
    holders: BTreeMap<ValueAt, Holder>,
    /// Visited nodes of the field tree (a repeat is not traversed).
    fields: BTreeSet<ObjId>,
    /// The field tree depth beyond the limit: a place.
    too_deep: Option<String>,
    work: Work,
    /// The work limit is exceeded: the traversal stopped.
    over: bool,
}

impl<'d> Walk<'d> {
    fn new(doc: &'d Document, depth: usize, work: Work) -> Walk<'d> {
        Walk {
            doc,
            depth,
            holders: BTreeMap::new(),
            fields: BTreeSet::new(),
            too_deep: None,
            work,
            over: false,
        }
    }

    /// A unit of work; `false` — the limit is exceeded, the traversal stops.
    fn tick(&mut self) -> bool {
        if !self.over && !self.work.tick(1) {
            self.over = true;
        }
        !self.over
    }

    /// The dictionary that `value` is or names.
    fn dict_at(&self, value: Value) -> Option<Value> {
        resolve(self.doc, value).filter(|value| value.dict().is_some())
    }

    /// The array that `value` is or names, and its length.
    fn array_at(&self, value: Value) -> Option<(Value, usize)> {
        let value = resolve(self.doc, value)?;
        let Some(Object::Array(items)) = value.object() else {
            return None;
        };
        let count = items.len();
        Some((value, count))
    }

    fn add(&mut self, dict: &Value, role: Role) {
        if !self.tick() {
            return;
        }
        let holder = (self.holders.entry(written_at(dict))).or_insert_with(|| Holder {
            dict: dict.clone(),
            role: Role::default(),
        });
        holder.role.annotation |= role.annotation;
        holder.role.field |= role.field;
        holder.role.form |= role.form;
        holder.role.mk |= role.mk;
        holder.role.widget |= role.widget;
        if !(role.annotation || role.field) {
            return;
        }
        // The `/MK` dictionary is its own holder; a repeated place merges the widget flag.
        if let Some(mk) = dict.key(b"MK").and_then(|mk| self.dict_at(mk)) {
            self.add(
                &mk,
                Role {
                    mk: true,
                    widget: role.widget,
                    ..Role::default()
                },
            );
        }
    }

    /// The `/Annots` of the page `page`.
    fn page(&mut self, page: &Value) {
        let annots = page.key(b"Annots").and_then(|held| self.array_at(held));
        let Some((annots, count)) = annots else {
            return;
        };
        for i in 0..count {
            if !self.tick() {
                return;
            }
            if let Some(dict) = annots.item(i).and_then(|item| self.dict_at(item)) {
                let widget = subtype_is(&dict, b"Widget");
                self.add(
                    &dict,
                    Role {
                        annotation: true,
                        widget,
                        ..Role::default()
                    },
                );
            }
        }
    }

    /// The `/AcroForm` of the catalog and the field tree; the form dictionary, if any.
    fn form(&mut self, catalog: &Value) -> Option<Value> {
        let form = self.dict_at(catalog.key(b"AcroForm")?)?;
        self.add(
            &form,
            Role {
                form: true,
                ..Role::default()
            },
        );
        if let Some((fields, count)) = form.key(b"Fields").and_then(|held| self.array_at(held)) {
            for i in 0..count {
                if !self.tick() {
                    break;
                }
                if let Some(item) = fields.item(i) {
                    self.field(item, 0);
                }
            }
        }
        Some(form)
    }

    fn field(&mut self, value: Value, depth: usize) {
        if self.too_deep.is_some() || self.over {
            return;
        }
        if depth > self.depth {
            self.too_deep = Some(place(&value, b""));
            return;
        }
        if let Some(Object::Ref(id)) = value.object()
            && !self.fields.insert(*id)
        {
            return;
        }
        let Some(dict) = self.dict_at(value) else {
            return;
        };
        self.add(
            &dict,
            Role {
                annotation: has(&dict, b"Subtype"),
                field: true,
                widget: true,
                ..Role::default()
            },
        );
        if let Some((kids, count)) = dict.key(b"Kids").and_then(|held| self.array_at(held)) {
            for i in 0..count {
                if !self.tick() {
                    return;
                }
                if let Some(item) = kids.item(i) {
                    self.field(item, depth + 1);
                }
            }
        }
    }
}

/// The document traversal from the pages `pages` and the catalog: the holders and the form
/// dictionary; the work goes into `work`, an excess — `over`.
fn walk<'d>(
    doc: &'d Document,
    pages: &[ObjId],
    root: Option<ObjId>,
    depth: usize,
    work: Work,
) -> (Walk<'d>, Option<Value>) {
    let mut walk = Walk::new(doc, depth, work);
    for id in pages {
        if !walk.tick() {
            return (walk, None);
        }
        if let Some(page) = object(doc, *id) {
            walk.page(&page);
        }
    }
    let catalog = root.and_then(|root| object(doc, root));
    let form = catalog.and_then(|catalog| walk.form(&catalog));
    (walk, form)
}

pub(crate) fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// The Device space of an array or an operator of `n` numbers (Table 166; §8.6.4).
fn device(n: usize) -> Option<ColorSpace> {
    match n {
        1 => Some(ColorSpace::DeviceGray),
        3 => Some(ColorSpace::DeviceRGB),
        4 => Some(ColorSpace::DeviceCMYK),
        _ => None,
    }
}

/// The components of a colour array: 0, 1, 3 or 4 numbers; anything else — `None`.
fn array_components(value: &Object) -> Option<Vec<f64>> {
    let Object::Array(items) = value else {
        return None;
    };
    // A long array can be that of many widgets.
    if !matches!(items.len(), 0 | 1 | 3 | 4) {
        return None;
    }
    items.iter().map(number).collect()
}

/// A Device space of `n` components is converted (the rows of R2 'without `/Default*`').
fn translates(colors: &mut Colors<'_>, n: usize) -> bool {
    device(n).is_some_and(|space| matches!(colors.kind(&space), Kind::Translate))
}

/// A `/DA` colour operator of the six (`g`, `G`, `rg`, `RG`, `k`, `K`).
struct DaOp {
    /// The number of the operator's components: 1, 3, 4.
    family: usize,
    /// The operands are numbers of the needed count; otherwise `None`.
    components: Option<Vec<f64>>,
}

/// Parsing `/DA` into the tokens of §7.2.
#[derive(Default)]
struct Da {
    ops: Vec<DaOp>,
    /// An operator under which the refusal of item 4 applies: `cs`, `CS`, `sc`, `scn`, `SC`,
    /// `SCN`, `ri`, `gs`.
    refused: bool,
    /// A truncated token.
    broken: bool,
    /// Tokens parsed (work).
    tokens: u64,
}

fn parse_da(bytes: &[u8]) -> Da {
    let limits = ifpdf_cos::Limits::default();
    let mut lexer = Lexer::new(bytes, 0);
    let mut stack: Vec<(Object, usize)> = Vec::new();
    let mut da = Da::default();
    loop {
        let token = match lexer.next() {
            Ok(Some(token)) => token,
            Ok(None) => break,
            Err(_) => {
                da.broken = true;
                break;
            }
        };
        da.tokens += 1;
        let word = token.bytes(bytes);
        if token.kind == TokenKind::Word && !matches!(word, b"true" | b"false" | b"null") {
            let family = match word {
                b"g" | b"G" => Some(1),
                b"rg" | b"RG" => Some(3),
                b"k" | b"K" => Some(4),
                _ => None,
            };
            if let Some(family) = family {
                let components = (stack.len() == family)
                    .then(|| {
                        stack
                            .iter()
                            .map(|(o, _)| number(o))
                            .collect::<Option<Vec<_>>>()
                    })
                    .flatten();
                da.ops.push(DaOp { family, components });
            } else if matches!(
                word,
                b"cs" | b"CS" | b"sc" | b"scn" | b"SC" | b"SCN" | b"ri" | b"gs"
            ) {
                da.refused = true;
            }
            stack.clear();
            continue;
        }
        let start = token.span.start;
        match ifpdf_cos::operand(&mut lexer, token, &limits) {
            Ok((object, _)) => stack.push((object, start)),
            Err(_) => {
                da.broken = true;
                break;
            }
        }
    }
    da
}

/// What a `/DA` says: found once for each place, since a field or the form gives one to many widgets.
struct Said {
    /// Item 4: an operator that is not read, or a token cut short.
    refused: bool,
    translated: bool,
    /// The values under `/Default*`: the operators of the six and, if anything is converted, the
    /// family of the target's model.
    families: BTreeSet<usize>,
}

fn said(colors: &mut Colors<'_>, da: &Da) -> Said {
    let mut families: BTreeSet<usize> = da.ops.iter().map(|op| op.family).collect();
    let translated =
        (da.ops.iter()).any(|op| op.components.is_some() && translates(colors, op.family));
    if translated {
        families.insert(colors.target.model.components());
    }
    Said {
        refused: da.broken || da.refused,
        translated,
        families,
    }
}

/// The `/Default*` families of the resource dictionary `resources` (1 — Gray, 3 — RGB, 4 — CMYK).
fn defaults_of(doc: &Document, resources: Option<Value>) -> BTreeSet<usize> {
    let spaces = (resources.and_then(|held| resolve(doc, held)))
        .and_then(|resources| entry(doc, &resources, b"ColorSpace"));
    let Some(spaces) = spaces else {
        return BTreeSet::new();
    };
    [
        (&b"DefaultGray"[..], 1),
        (&b"DefaultRGB"[..], 3),
        (&b"DefaultCMYK"[..], 4),
    ]
    .into_iter()
    .filter(|(name, _)| has(&spaces, name))
    .map(|(_, family)| family)
    .collect()
}

fn array_families(colors: &mut Colors<'_>, value: &Object) -> BTreeSet<usize> {
    let mut families = BTreeSet::new();
    if let Some(components) = array_components(value)
        && !components.is_empty()
    {
        families.insert(components.len());
        if translates(colors, components.len()) {
            families.insert(colors.target.model.components());
        }
    }
    families
}

fn page_ids(doc: &Document) -> Result<Vec<ObjId>, Error> {
    let mut pages = Vec::new();
    let mut seen = BTreeSet::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        if let Some(id) = page?.id()
            && seen.insert(id)
        {
            pages.push(id);
        }
    }
    Ok(pages)
}

/// The stream that `value` names.
fn stream(doc: &Document, value: &Value) -> Option<Value> {
    let named = doc.value(value.object()?.as_ref_id()?).ok().flatten()?;
    named.stream().is_some().then_some(named)
}

/// The `/Resources` of the widget's current `/AP /N` appearance: a stream or the `/AS` state.
fn appearance_resources(doc: &Document, widget: &Value) -> Option<Value> {
    let normal = entry(doc, widget, b"AP")?.key(b"N")?;
    let shown = match stream(doc, &normal) {
        Some(shown) => shown,
        None => {
            let states = resolve(doc, normal)?;
            let state = widget.key(b"AS")?;
            stream(doc, &states.key(state.object()?.as_name()?)?)?
        }
    };
    shown.key(b"Resources")
}

/// The refusal of `/NeedAppearances true` (item 6): for some widget an appearance rebuilt by the
/// reader would give a colour outside the model. A climb by `/Parent` deeper than `depth` and
/// work beyond `work.limit` — `pdf.limit`.
pub(crate) fn appearances_refused(
    doc: &Document,
    colors: &mut Colors<'_>,
    depth: usize,
    work: &mut Work,
) -> Result<bool, Error> {
    let pages = page_ids(doc)?;
    let (walk, form) = walk(doc, &pages, doc.store().root(), depth, *work);
    *work = walk.work;
    if walk.over {
        work.check(0)?;
    }
    if let Some(place) = walk.too_deep {
        return Err(Error::new(code::LIMIT, "field tree depth exceeds limit").with_places([place]));
    }
    let form_da = form.as_ref().and_then(|form| form.key(b"DA"));
    let dr = defaults_of(doc, form.as_ref().and_then(|form| form.key(b"DR")));
    let mut known: BTreeMap<ValueAt, Said> = BTreeMap::new();
    for holder in walk.holders.values() {
        let widget = &holder.dict;
        work.check(1)?;
        if !subtype_is(widget, b"Widget") {
            continue;
        }
        // The chain: the widget, then its ancestors by `/Parent` (a repeat ends the climb).
        let mut chain: Vec<Value> = vec![widget.clone()];
        let mut seen: BTreeSet<ObjId> = widget.id().into_iter().collect();
        while let Some(parent) = chain.last().and_then(|last| last.key(b"Parent")) {
            if let Some(Object::Ref(id)) = parent.object()
                && !seen.insert(*id)
            {
                break;
            }
            if chain.len() > depth {
                return Err(Error::new(code::LIMIT, "field /Parent depth exceeds limit")
                    .with_places([place(widget, b"Parent")]));
            }
            work.check(1)?;
            let Some(parent) = resolve(doc, parent).filter(|parent| parent.dict().is_some()) else {
                break;
            };
            chain.push(parent);
        }
        let inherited = |name: &[u8]| chain.iter().find_map(|d| d.key(name));
        let da = inherited(b"DA")
            .or_else(|| form_da.clone())
            .and_then(|held| resolve(doc, held));
        let ff = inherited(b"Ff")
            .and_then(|held| resolve(doc, held)?.object()?.as_int())
            .unwrap_or(0);
        // Bit 26 (RichText) of `/Ff` (Table 231); `/DS`, `/RV` (Table 228).
        if ff & (1 << 25) != 0 || has(widget, b"DS") || has(widget, b"RV") {
            return Ok(true);
        }
        // `/AA /F` of the widget or an ancestor (Table 199; §12.6.3).
        let format = |d: &Value| entry(doc, d, b"AA").is_some_and(|aa| has(&aa, b"F"));
        if chain.iter().any(format) {
            return Ok(true);
        }
        let mut defaults = dr.clone();
        defaults.extend(defaults_of(doc, appearance_resources(doc, widget)));
        let mut families: BTreeSet<usize> = BTreeSet::new();
        let mut translated = false;
        if let Some(da) = &da
            && let Some(Object::Str(bytes)) = da.object()
        {
            let at = written_at(da);
            if !known.contains_key(&at) {
                let parsed = parse_da(bytes);
                work.check(parsed.tokens.saturating_add(bytes.len() as u64 / 64))?;
                known.insert(at.clone(), said(colors, &parsed));
            }
            if let Some(said) = known.get(&at) {
                if said.refused {
                    return Ok(true);
                }
                translated |= said.translated;
                families.extend(&said.families);
            }
        }
        if let Some(mk) = entry(doc, widget, b"MK") {
            // `/I`, `/RI`, `/IX` — icons (Table 192).
            if [&b"I"[..], b"RI", b"IX"].iter().any(|key| has(&mk, key)) {
                return Ok(true);
            }
            for name in [&b"BC"[..], b"BG"] {
                let held = entry(doc, &mk, name);
                if let Some(value) = held.as_ref().and_then(Value::object) {
                    if let Some(components) = array_components(value) {
                        translated |=
                            !components.is_empty() && translates(colors, components.len());
                    }
                    families.extend(array_families(colors, value));
                }
            }
        }
        if translated {
            return Ok(true);
        }
        if families.iter().any(|f| defaults.contains(f)) {
            return Ok(true);
        }
    }
    Ok(false)
}
