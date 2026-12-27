//! Font and colorant names (design "P5", step 4; 15930-7 §6.6): `pdfx.name.utf8`,
//! `pdfx.name.escaped`.
//!
//! The names are those the object walk holds ([`crate::walk::Objects::names`]): `/BaseFont`,
//! `/FontName`, Separation colorants, DeviceN components and `/Colorants` keys of printing objects,
//! with a byte outside 33–126. The model keeps a name after `#xx`, so its spelling is read again
//! from the body of its object in the source file (T9).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_cos::lexer::{self, Lexer, TokenKind};
use ifpdf_model::ObjId;

use crate::facts::{Facts, named};
use crate::walk::HeldName;

const UTF8: &str = "pdfx.name.utf8";
const ESCAPED: &str = "pdfx.name.escaped";

fn place(held: &HeldName) -> Place {
    Place {
        object: Some(held.object),
        key: held.key.clone(),
        ..Place::default()
    }
}

/// `unchecked` of `rule` for objects not read and names not held.
fn unread(facts: &Facts<'_>, out: &mut Collector, rule: &'static str) {
    let objects = facts.objects();
    for text in [&objects.unread, &objects.names_over].into_iter().flatten() {
        out.unchecked(rule, text.clone(), Cause::File);
    }
}

/// `pdfx.name.utf8` (§6.6): the name after `#xx` is UTF-8.
pub(crate) fn utf8(facts: &Facts<'_>, out: &mut Collector) {
    let objects = facts.objects();
    unread(facts, out, UTF8);
    for held in facts.polled(&objects.names) {
        if std::str::from_utf8(&held.name).is_err() {
            out.finding(
                UTF8,
                Level::Error,
                place(held),
                format!("name /{} is not UTF-8", named(&held.name)),
            );
        }
    }
}

/// `pdfx.name.escaped` (§6.6): a byte outside 33–126 of the name is written `#xx`. Only
/// objects of the source file are read; an edited object is spelled by the writer (T9).
pub(crate) fn escaped(facts: &Facts<'_>, out: &mut Collector) {
    let objects = facts.objects();
    unread(facts, out, ESCAPED);
    let store = facts.doc.store();
    let Some(file) = store.file() else {
        return;
    };
    // Per object, the first held name of each spelling after `#xx` (no scan of the
    // held names per raw name).
    let mut by_object: BTreeMap<ObjId, BTreeMap<&[u8], &HeldName>> = BTreeMap::new();
    for held in facts.polled(&objects.names) {
        by_object
            .entry(held.object)
            .or_default()
            .entry(held.name.as_slice())
            .or_insert(held);
    }
    for (id, held) in by_object {
        if facts.cancel.is_cancelled() {
            return;
        }
        if store.changes().contains_key(&id.num) {
            continue;
        }
        let body = match file.raw_value(id) {
            Ok(Some(body)) => body,
            Ok(None) => continue,
            Err(error) => {
                out.unchecked(
                    ESCAPED,
                    format!("object {} {}: {error}", id.num, id.r#gen),
                    Cause::File,
                );
                continue;
            }
        };
        let raw = match raw_names(&body, objects.held_whole.contains(&id)) {
            Ok(raw) => raw,
            Err(reason) => {
                out.unchecked(
                    ESCAPED,
                    format!("object {} {}: {reason}", id.num, id.r#gen),
                    Cause::File,
                );
                continue;
            }
        };
        let mut reported: BTreeSet<&[u8]> = BTreeSet::new();
        for (decoded, spelled) in facts.polled(&raw) {
            let spelled: &[u8] = spelled;
            if !spelled.iter().any(|byte| !(33..=126).contains(byte))
                || reported.contains(decoded.as_slice())
            {
                continue;
            }
            let Some(&first) = held.get(decoded.as_slice()) else {
                continue;
            };
            reported.insert(decoded);
            out.finding(
                ESCAPED,
                Level::Error,
                place(first),
                format!(
                    "name /{} is written with bytes outside 33–126, not as #xx",
                    named(decoded)
                ),
            );
        }
    }
}

/// A name token: the name after `#xx` and its lexeme without `/`.
type Spelled = (Vec<u8>, Vec<u8>);

/// Where a token of an object body stands: the innermost dictionary or array.
enum Frame {
    /// A dictionary: the key just read (`None` at a key position), and whether its keys are
    /// §6.6 names (a `/Colorants` dictionary).
    Dict {
        key: Option<Vec<u8>>,
        held_keys: bool,
    },
    /// An array: the index of the next element, the first element when a name, and whether
    /// every name in it is held (the components of `/DeviceN`).
    Array {
        index: usize,
        head: Option<Vec<u8>>,
        held_all: bool,
    },
}

/// The name tokens of an object body at a §6.6 holder position, as the walk holds them: the value
/// of `/BaseFont` or `/FontName`, the colorant of `[/Separation name …]`, the components of
/// `[/DeviceN [names] …]`, the keys of `/Colorants`; in an object that is a holder as a whole
/// (`whole`: an indirect name, array of names or `/Colorants` dictionary), its own name, array
/// elements or keys. A name elsewhere is not a §6.6 name, even with the value of a held one.
///
fn raw_names(body: &[u8], whole: bool) -> Result<Vec<Spelled>, String> {
    let mut lexer = Lexer::new(body, 0);
    let mut names = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    while let Some(token) = lexer.next().map_err(|error| format!("lexing: {error}"))? {
        match token.kind {
            TokenKind::DictOpen | TokenKind::ArrayOpen => {
                let (held_keys, held_all) = match stack.last() {
                    None => (whole, whole),
                    Some(Frame::Dict { key: Some(key), .. }) => (key == b"Colorants", false),
                    Some(Frame::Array {
                        index: 1,
                        head: Some(head),
                        ..
                    }) => (false, head == b"DeviceN"),
                    _ => (false, false),
                };
                stack.push(if token.kind == TokenKind::DictOpen {
                    Frame::Dict {
                        key: None,
                        held_keys,
                    }
                } else {
                    Frame::Array {
                        index: 0,
                        head: None,
                        held_all,
                    }
                });
            }
            TokenKind::DictClose | TokenKind::ArrayClose => {
                stack.pop();
                done(&mut stack, None);
            }
            TokenKind::Name => {
                let spelled = token.bytes(body).get(1..).unwrap_or_default();
                // A malformed `#` escape is not one of the names held: the model could not
                // read it.
                let decoded = lexer::name(spelled).ok();
                if let Some(Frame::Dict {
                    key: key @ None,
                    held_keys,
                }) = stack.last_mut()
                {
                    if let (true, Some(decoded)) = (*held_keys, &decoded) {
                        names.push((decoded.clone(), spelled.to_vec()));
                    }
                    *key = Some(decoded.unwrap_or_default());
                    continue;
                }
                if let (true, Some(decoded)) = (holds(stack.last(), whole), &decoded) {
                    names.push((decoded.clone(), spelled.to_vec()));
                }
                done(&mut stack, decoded);
            }
            // The generation and `R` of `n g R` stand at a key position once the number
            // completed the value: skipped there.
            _ if matches!(stack.last(), Some(Frame::Dict { key: None, .. })) => {}
            _ => done(&mut stack, None),
        }
    }
    Ok(names)
}

/// A name value at this position is a §6.6 name.
fn holds(frame: Option<&Frame>, whole: bool) -> bool {
    match frame {
        None => whole,
        Some(Frame::Dict { key: Some(key), .. }) => key == b"BaseFont" || key == b"FontName",
        Some(Frame::Dict { key: None, .. }) => false,
        Some(Frame::Array {
            index,
            head,
            held_all,
        }) => *held_all || (*index == 1 && head.as_deref() == Some(b"Separation".as_slice())),
    }
}

/// A value of the innermost frame is complete: a dictionary goes back to a key position, an
/// array to its next element (the first one kept when a name).
fn done(stack: &mut [Frame], name: Option<Vec<u8>>) {
    match stack.last_mut() {
        Some(Frame::Dict { key, .. }) => *key = None,
        Some(Frame::Array { index, head, .. }) => {
            if *index == 0 {
                *head = name;
            }
            *index += 1;
        }
        None => {}
    }
}
