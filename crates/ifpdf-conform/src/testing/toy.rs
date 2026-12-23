//! A toy rule set: the mechanism [`check`](crate::check) on rules of all statuses and strengths
//! without a standard. It is used by the tests of `ifpdf-conform` and the P2 test 'two claims'.
//!
//!
//! A claim is the line `/Info /ToyPart` equal to the part name. The traversals read `/Info`:
//! - `/ToyError [n …]` — finding `toy.error` (`Shall`, `Document`) on every page `n`;
//! - `/ToyWarn` — finding `toy.warn` (`Should`, `Document`), given at level `Error`: the level of a
//!   `Should` rule is lowered by [`Collector`];
//! - `/ToyUnread` — `unchecked` `toy.unread` (`Should`, `Objects`), the reason — the file;
//! - `/ToyMissing` — `unchecked` `toy.missing` (`Shall`, `Objects`), the reason — the file;
//! - `/ToyTypo` — finding `toy.eror` and `unchecked` `toy.mising` (`Objects`): ids not from the set
//!   (typos), caught by [`Collector`]; and finding `toy.skip` — a rule of the set that does not run
//!   (`NotChecked`), discarded by [`Collector`].
//!
//! `toy.pending` (`Shall`, `Content`, `NotImplemented`) is only in [`FULL`]; `toy.skip` (`Fonts`,
//! `NotChecked`) — in both sets. Every `Document` traversal writes the note `toy.part`.
use ifpdf_model::{Batch, Body, Document, Name, ObjId, Object, Put};

use crate::{
    Carrier, Cause, Claim, Collector, Date, Edit, Error, Level, Limits, Part, Place, Rule, RuleSet,
    Scope, Status, Strength,
};

/// Supported part.
pub static TOY: Part = Part {
    set: "toy",
    name: "Toy-1",
    standard: "Toy 1:2026",
    supported: true,
};

/// A part that is recognized but not supported.
pub static TOY_OLD: Part = Part {
    set: "toy",
    name: "Toy-0",
    standard: "Toy 0:2025",
    supported: false,
};

static PARTS: [&Part; 2] = [&TOY, &TOY_OLD];

pub static ERROR: Rule = Rule {
    id: "toy.error",
    clauses: &[(&TOY, "1.1"), (&TOY_OLD, "1")],
    strength: Strength::Shall,
    scope: Scope::Document,
    status: Status::Checked,
};

pub static WARN: Rule = Rule {
    id: "toy.warn",
    clauses: &[(&TOY, "1.2")],
    strength: Strength::Should,
    scope: Scope::Document,
    status: Status::Checked,
};

pub static UNREAD: Rule = Rule {
    id: "toy.unread",
    clauses: &[(&TOY, "2.1")],
    strength: Strength::Should,
    scope: Scope::Objects,
    status: Status::Checked,
};

pub static MISSING: Rule = Rule {
    id: "toy.missing",
    clauses: &[(&TOY, "2.2")],
    strength: Strength::Shall,
    scope: Scope::Objects,
    status: Status::Checked,
};

pub static PENDING: Rule = Rule {
    id: "toy.pending",
    clauses: &[(&TOY, "3")],
    strength: Strength::Shall,
    scope: Scope::Content,
    status: Status::NotImplemented { landing: "П9" },
};

pub static SKIP: Rule = Rule {
    id: "toy.skip",
    clauses: &[(&TOY, "4")],
    strength: Strength::Shall,
    scope: Scope::Fonts,
    status: Status::NotChecked {
        reason: "игрушка шрифтов не смотрит",
    },
};

/// A toy set; `pending` — whether the rule [`PENDING`] is present.
#[derive(Debug)]
pub struct Toy {
    pending: bool,
}

/// All rules, with `NotImplemented`.
pub static FULL: Toy = Toy { pending: true };
/// Without `NotImplemented`.
pub static DONE: Toy = Toy { pending: false };

const INFO: &str = "toy.info";

/// Object number of `/Info` in a transaction.
fn info_id(batch: &Batch<'_>) -> Result<ObjId, Error> {
    batch
        .store()
        .trailer()
        .get(b"Info")
        .and_then(Object::as_ref_id)
        .ok_or_else(|| Error::new(INFO, "/Info — не ссылка"))
}

/// Edit of the `/Info` dictionary in a transaction.
fn edit_info(batch: &mut Batch<'_>, f: impl FnOnce(&mut ifpdf_model::Dict)) -> Result<(), Error> {
    let id = info_id(batch)?;
    let is_dict = matches!(
        batch.get(id)?.as_deref().map(|parsed| &parsed.body),
        Some(Body::Object(Object::Dict(_)))
    );
    if !is_dict {
        return Err(Error::new(INFO, "/Info — не словарь").at(id));
    }
    batch.edit(id, |put| {
        if let Put::Object(Object::Dict(dict)) = put {
            f(dict);
        }
        Ok(())
    })?;
    Ok(())
}

impl RuleSet for Toy {
    fn set(&self) -> &'static str {
        "toy"
    }

    fn parts(&self) -> &'static [&'static Part] {
        &PARTS
    }

    fn rules(&self) -> Vec<&'static Rule> {
        let mut rules = vec![&ERROR, &WARN, &UNREAD, &MISSING, &SKIP];
        if self.pending {
            rules.push(&PENDING);
        }
        rules
    }

    fn claims(&self, doc: &Document, _limits: &Limits) -> Result<Vec<Claim>, Error> {
        let Some(Object::Str(value)) = doc.info().and_then(|info| info.get(b"ToyPart")) else {
            return Ok(Vec::new());
        };
        let value = String::from_utf8_lossy(value).into_owned();
        Ok(PARTS
            .iter()
            .filter(|part| part.name == value)
            .map(|part| Claim {
                part,
                carrier: Carrier::Info,
                value: value.clone(),
            })
            .collect())
    }

    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[Scope],
        _limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        let Some(info) = doc.info() else {
            return Ok(());
        };
        if scopes.contains(&Scope::Document) {
            out.note("toy.part", part.name);
            if let Some(Object::Array(pages)) = info.get(b"ToyError") {
                for page in pages.iter().filter_map(Object::as_int) {
                    let page = u32::try_from(page).ok();
                    let place = Place {
                        page,
                        ..Place::default()
                    };
                    out.finding("toy.error", Level::Error, place, "игрушечное нарушение");
                }
            }
            if info.get(b"ToyWarn").is_some() {
                let place = Place {
                    key: Some("ToyWarn".to_owned()),
                    ..Place::default()
                };
                out.finding("toy.warn", Level::Error, place, "игрушечный совет");
            }
        }
        if scopes.contains(&Scope::Objects) {
            if info.get(b"ToyUnread").is_some() {
                out.unchecked("toy.unread", "объект не читается", Cause::File);
            }
            if info.get(b"ToyMissing").is_some() {
                out.unchecked("toy.missing", "объект не читается", Cause::File);
            }
            if info.get(b"ToyTypo").is_some() {
                out.finding("toy.eror", Level::Error, Place::default(), "опечатка id");
                out.unchecked("toy.mising", "опечатка id", Cause::File);
                out.finding(
                    "toy.skip",
                    Level::Error,
                    Place::default(),
                    "правило не идёт",
                );
            }
        }
        Ok(())
    }

    /// `/Info /ModDate` — date `date`; a content edit also gets `/ToyEdit /Content`.
    fn maintain(
        &self,
        batch: &mut Batch<'_>,
        _claim: &Claim,
        edit: Edit,
        date: &Date,
    ) -> Result<(), Error> {
        let stamp = date.pdf()?;
        edit_info(batch, |dict| {
            dict.insert(Name::new("ModDate"), Object::Str(stamp));
            if edit == Edit::Content {
                dict.insert(Name::new("ToyEdit"), Object::Name(Name::new("Content")));
            }
        })
    }

    /// Remove `/Info /ToyPart`.
    fn drop_claim(&self, batch: &mut Batch<'_>, _claim: &Claim) -> Result<(), Error> {
        edit_info(batch, |dict| {
            dict.remove(b"ToyPart");
        })
    }
}
