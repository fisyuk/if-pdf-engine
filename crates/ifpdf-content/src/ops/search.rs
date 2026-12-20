//! The search of resources by name is the only path to the resource memory: [`Memo::lookup`] takes
//! a [`Probe`], and only this module builds it. Every outcome of a search is the event
//! [`crate::Sink::lookup`] (brief S1-44, the coordinator's decisions on the resource lookup; the
//! fourth review of the edits of part 1a, S2: `/DefaultRGB`, `/DefaultGray`, `/DefaultCMYK`, the
//! widget's `/DA` font are here too, [`Run::resolve_in`]).
//!
//! [`Memo::lookup`]: crate::memo::Memo::lookup

use std::borrow::Cow;
use std::collections::BTreeSet;

use ifpdf_model::{Category, Error, ErrorKind, Name, Value, Warning};

use super::{Found, bound, cuts};
use crate::events::Lookup;
use crate::memo::{Dangle, Null, Place};
use crate::run::{Frame, Level, Run, quoted};

/// The mark of the two K15 notes (brief S1-102, D3): a name taken from the resources of the calling
/// stream, drawn as gs draws it; [`crate::caller_resources`] keys on it.
pub(crate) const CALLER: &str = "the stream inherited a resource; drawn repaired";

/// The D2 notes of brief S1-117 (`pdf.by_standard`, once per page and text): a name found through
/// the page reading of a nested stream whose own `/Resources` is null or refers to an undefined
/// object. First a form XObject's, an annotation appearance and a soft mask group included; then a
/// Type 3 font's.
pub(crate) const VOID_BY_STANDARD: [&str; 2] = [
    "by the standard (ISO 32000-2 §7.3.9, §7.3.10: a /Resources entry that is null or refers to an undefined object is omitted; §7.8.3: a form XObject without /Resources, an annotation appearance or a soft mask group included, takes the page resources)",
    "by the standard (ISO 32000-2 §7.3.9, §7.3.10: a /Resources entry that is null or refers to an undefined object is omitted; §7.8.3, §9.6.4: a Type 3 font without /Resources takes the page resources)",
];

/// Whether a name search stops at a dangling entry (brief S1-117, D3): at the own resource
/// dictionary of the stream and at a calling form XObject's, a category entry or an entry for the
/// name that is null or refers to an undefined object defines no such name (ISO 32000-2 §7.3.9,
/// §7.3.10), and the search ends there (measure `s1117_names`: gs skips the operator). Only the
/// lookups whose miss is K4 (`Run::missing`) stop; `Tf`, the `/SMask` name of an ExtGState and the
/// `/CS` of an inline image pass, as before.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Dangling {
    Stops,
    Passes,
}

/// The shape of the entry that made a name search miss (brief S1-121, D5), kept for
/// `Run::missing` by [`Run::resolve`] under the stop variant of the document: gs stops on a miss
/// by it (measures `s1121_stop`, `n117`, `p95`; `s1121_stop2`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Miss {
    /// No entry defines the name: the resources or the category absent, or the category a
    /// dictionary without it.
    #[default]
    Plain,
    /// The own `/Resources` of the top frame reads as null ([`crate::run::Frame::void`]).
    Resources(Null),
    /// A dangling entry of the own dictionary of the top frame.
    Own(Dangle),
    /// A dangling entry of the dictionary of a calling form.
    Caller,
}

/// The bytes of a name for texts, a byte 0x00 written `#00` (brief S1-153, D5).
pub(crate) fn nul_name(bytes: &[u8]) -> String {
    quoted(bytes).replace('\0', "#00")
}

/// Whether `context`, searched for `frame`, is a resource dictionary of its own for the D3 stop
/// ([`Dangling`]): not the page dictionary that the frame takes because its own `/Resources` is
/// omitted (ISO 32000-2 §7.8.3), whose reading stays as before (brief S1-117, D3 and
/// Prohibitions). A gs context of a calling form (the Ts6 split frame) is that form's own.
fn own_dictionary(frame: &Frame<'_>, context: usize) -> bool {
    frame.inherited != Some(true) || context != frame.context
}

/// The right to access the resource memory ([`crate::memo::Memo::lookup`]): built only here, and a
/// search that bypasses the event cannot be assembled.
pub(crate) struct Probe(());

impl Run<'_, '_> {
    /// A resource, its place and the context where it was found, as in gs (S1-22 measurement,
    /// `docs/tasks/S1-22/method/measure.py`). For the top frame T:
    /// 1. the resources of T;
    /// 2. for a bound T (a cell, a Type 3 glyph, a mask group, an appearance), the page resources:
    ///    gs is silent, class 2;
    /// 3. the frames below T, from the nearest one towards the page; behind a bound frame at once
    ///    the page resources. A search that went below the frame of a cell, glyph or mask is class
    ///    G (in gs, the errors section); otherwise a drawn `pdf.gs_repair` (K15: decision
    ///    2026-11-28, one warning code for every drawn gs repair; in gs, warnings),
    ///    told apart by [`crate::caller_resources`].
    ///
    /// Each step 2–3 is counted into operators, and with the context repeat: otherwise depth ×
    /// names (diff review of S1-12, item 11). A context repeat is skipped without a probe. The
    /// result of steps 2–3 is not remembered: misses do not grow the memory (item 7).
    ///
    /// A search that went beyond step 1, and for a bound T beyond step 2, sets on T the feature
    /// 'took from the callers' for any outcome, in O(1): the result of T depends on the callers,
    /// and `Run::leave` passes the feature down to the frame above the page (brief S1-22, fix 4).
    ///
    /// Every outcome of a search is the event [`crate::Sink::lookup`] (brief S1-44, the
    /// coordinator's decisions on the resource lookup): the category, the name, the found value and
    /// the resource dictionary of the context of the find, the frame number of the find.
    ///
    /// A name a content operand gives is first taken through [`Run::operand_name`].
    pub(crate) fn resolve(
        &mut self,
        category: Category,
        name: &Name,
        dangling: Dangling,
    ) -> Result<Option<(Value, Place, usize)>, Error> {
        self.form_resources_probe(category, name, dangling)?;
        let (found, frame) = self.search(category, name, dangling)?;
        if found.is_some() {
            self.above = None;
        }
        let resources = found
            .as_ref()
            .and_then(|(_, _, context)| self.memo.contexts.get(*context))
            .map(|context| &context.resources);
        let value = found.as_ref().map(|(value, _, _)| value);
        self.sink.lookup(&Lookup {
            category,
            name: name.as_bytes(),
            found: value.zip(resources),
            frame,
        });
        Ok(found)
    }

    /// D5 (c) of S1-153 (measures `s1153_shapes`, `s1153_more`, `s1153_fix`: `n_do_plain`,
    /// `n_do_key`, `n_tf`, `n_gs`, `n_sh`, `n_scn`, `n_cs`, `n_inline_cs`): the name that the
    /// content operand of `Do`, `Tf`, `gs`, `cs`, `CS`, `sh`, `scn` or `SCN`, or the `/CS` of an
    /// inline image, looks up in the resources. A name holding the byte 0x00 (`#00`, read so only
    /// under the gs reading) is looked up by its bytes before the first 0x00, as gs looks it up,
    /// with a class 2 note at the operator: a key holding `#00` is never found. Any other name as
    /// it is. Only those call sites take it; a name taken from an object compares whole.
    pub(crate) fn operand_name<'n>(&mut self, name: &'n Name) -> Cow<'n, Name> {
        let bytes = name.as_bytes();
        let Some(cut) = bytes.iter().position(|byte| *byte == 0) else {
            return Cow::Borrowed(name);
        };
        let short = bytes.get(..cut).unwrap_or_default();
        let at = self.frame().map_or(0, |frame| frame.current);
        self.content(
            format!(
                "name /{} looked up as /{}, the bytes before #00 (class 2)",
                nul_name(bytes),
                quoted(short)
            ),
            at,
        );
        Cow::Owned(Name::new(short))
    }

    /// The Ts6 count (part Ts6 of S1-50): if the stack has a frame whose gs context is not its own
    /// context (a form without its own `/Resources` called not from a page), the result of the gs
    /// chain (the search [`Run::search`] by the gs contexts of the frames, as with the gs rule) is
    /// compared with the result by the standard (the same search by the contexts of the frames).
    /// The event is: the find places differ or only one search missed; a read error of the gs
    /// chain, except `Limit`, is also an event: the standard does not read that dictionary (diff
    /// review of Ts6, item 2), and the error of the chain by the standard is the same as that of
    /// the search. Without the event [`crate::Sink::lookup`] and notes; the steps along the callers
    /// go into the operator count, as in the search; a probe that went to the callers sets the
    /// 'took from the callers' feature on the frame. With the gs rule, none.
    fn form_resources_probe(
        &mut self,
        category: Category,
        name: &Name,
        dangling: Dangling,
    ) -> Result<(), Error> {
        if self.it.form_resources_gs || self.gs_split == 0 {
            return Ok(());
        }
        let by_gs = match self.probe_chain(true, category, name, dangling) {
            Err(error) if error.kind != ErrorKind::Limit => None,
            by_gs => Some(by_gs?),
        };
        let by_standard = self.probe_chain(false, category, name, dangling)?;
        if by_gs != Some(by_standard) {
            self.form_resources_differs += 1;
        }
        Ok(())
    }

    /// The Ts6 probe chain: the steps of [`Run::search`] by the gs contexts of the frames (`gs`) or
    /// by their contexts: the find place. Both chains stop at a dangling entry as the search does.
    fn probe_chain(
        &mut self,
        gs: bool,
        category: Category,
        name: &Name,
        dangling: Dangling,
    ) -> Result<Option<Place>, Error> {
        let Some(frame) = self.frame() else {
            return Ok(None);
        };
        let first = if gs { frame.gs_context } else { frame.context };
        let level = frame.level;
        let own = own_dictionary(frame, first);
        let void = self.void_step();
        if void != Some(false)
            && let Some((_, place)) = self.memo.lookup(Probe(()), first, category, name)?
        {
            return Ok(Some(place));
        }
        if void.is_some() || (own && self.stops(dangling, first, category, name)?.is_some()) {
            return Ok(None);
        }
        let mut seen = BTreeSet::from([first]);
        if bound(level)
            && let Some((_, place, _)) = self.page_step(&mut seen, category, name)?
        {
            return Ok(Some(place));
        }
        if self.frames.len() > 1
            && let Some(frame) = self.frame_mut()
        {
            frame.borrowed = true;
        }
        Ok(self
            .callers(gs, &mut seen, category, name, dangling)?
            .map(|((_, place, _), _, _)| place))
    }

    /// The place where a `/ColorSpace` name of a cached parse resolves now (brief S1-198, D4): the
    /// steps of [`Run::search`] by the contexts of the frames, without a note, a
    /// [`crate::Sink::lookup`] event or the shape of a miss; the steps beyond the top frame are
    /// counted and the frame marked as taking from its callers as the search counts and marks
    /// them. `None`: not held.
    pub(crate) fn quiet_place(&mut self, name: &Name) -> Result<Option<Place>, Error> {
        let miss = std::mem::take(&mut self.miss);
        let above = self.above.take();
        let found = self.probe_chain(false, Category::ColorSpace, name, Dangling::Stops);
        self.miss = miss;
        self.above = above;
        found
    }

    /// D5 of brief S1-262 ([`crate::Interpreter::set_marked_properties`]): the search `BDC /OC`
    /// makes, for the property name `name` of a `BDC` whose tag `tag` is not `/OC`, run quiet. It
    /// sends its [`crate::Sink::lookup`] event and keeps its frame state (`borrowed`, the step
    /// counts), but gives none of its own notes, so sets neither `Feature::GsRepair` nor a record
    /// and raises no held note, and it leaves `Run::miss`, `Run::above` and the void notes' flags
    /// as they were: gs never looks these names up. The level is read with one `pdf.content` note
    /// where the standard is violated (§14.6.2): the name found outside the top frame's own
    /// `/Resources` (by the context of the find: an inherited one, the void step, the page step or
    /// a caller), not found, not a dictionary, or not read. A limit or a cancel ends the run.
    pub(crate) fn marked_search(
        &mut self,
        tag: &Name,
        name: &Name,
        at: usize,
    ) -> Result<(), Error> {
        let own = self
            .frame()
            .and_then(|frame| (frame.inherited.is_none() && !frame.void).then_some(frame.context));
        let miss = std::mem::take(&mut self.miss);
        let above = self.above.take();
        let void_said = self.void_said;
        self.quiet = true;
        let found = self.resolve(Category::Properties, name, Dangling::Stops);
        self.quiet = false;
        self.miss = miss;
        self.above = above;
        self.void_said = void_said;
        let base = format!(
            "BDC /{}: property /{}",
            quoted(tag.as_bytes()),
            quoted(name.as_bytes())
        );
        let text = match found {
            Err(error) if error.kind == ErrorKind::Limit => return Err(error),
            Err(error) => format!("{base} not read: {error}"),
            Ok(None) => format!("{base} not found in /Properties (§14.6.2)"),
            Ok(Some((value, _, context))) => {
                let from = if context == self.page_context {
                    "the page"
                } else {
                    "a calling stream"
                };
                let from = (Some(context) != own).then_some(from);
                let written = value.stream().is_some() || value.dict().is_none();
                match (written, from) {
                    (false, None) => return Ok(()),
                    (false, Some(from)) => format!(
                        "{base} is not in the stream's own /Properties (§14.6.2): taken from {from}"
                    ),
                    (true, None) => {
                        format!("{base} is not a dictionary (§14.6.2): given as written")
                    }
                    (true, Some(from)) => format!(
                        "{base} is not a dictionary (§14.6.2): given as written; it is not in the stream's own /Properties: taken from {from}"
                    ),
                }
            }
        };
        self.content(text, at);
        Ok(())
    }

    /// The D2 stop (brief S1-117) of the top frame, whose own `/Resources` is null or refers to an
    /// undefined object ([`crate::run::Frame::void`]): `None` for any other frame; `Some(own)`: the
    /// search ends after its own step, at the page's dictionary, which a form under the gs rule
    /// and a pattern cell do not take (`own` false).
    fn void_step(&self) -> Option<bool> {
        let frame = self.frame()?;
        let own = match frame.level {
            Level::Pattern => false,
            Level::Form => !self.it.form_resources_gs,
            _ => true,
        };
        frame.void.then_some(own)
    }

    /// The D2 note (brief S1-117, [`VOID_BY_STANDARD`]) at a find through the page reading of a
    /// frame of `level`: once per page and text, without a place.
    fn void_note(&mut self, level: Level) {
        if self.quiet {
            return;
        }
        let index = usize::from(level == Level::Glyph);
        let (Some(said), Some(text)) = (self.void_said.get_mut(index), VOID_BY_STANDARD.get(index))
        else {
            return;
        };
        if std::mem::replace(said, true) {
            return;
        }
        let object = self.page.id();
        self.memo.notes.push(Warning {
            code: crate::BY_STANDARD,
            text: (*text).into(),
            object,
            offset: None,
        });
    }

    /// The D3 stop (brief S1-117): a lookup that stops at a dangling entry missed `name` in the
    /// context, and its dictionary holds a dangling entry for it: its shape.
    fn stops(
        &mut self,
        dangling: Dangling,
        context: usize,
        category: Category,
        name: &Name,
    ) -> Result<Option<Dangle>, Error> {
        if dangling != Dangling::Stops {
            return Ok(None);
        }
        self.memo.dangling(context, category, name)
    }

    /// The miss of `name` in the context `context` searched (S1-133 D1): the first reference on
    /// the search path that points to a number above `/Size` goes to `Run::above` (the page's own
    /// `/Resources` for the page context, the category entry, the entry for the name), with and
    /// without the stop variant. The entries are read as [`Run::stops`] reads them.
    fn above_in(&mut self, context: usize, category: Category, name: &Name) -> Result<(), Error> {
        if self.above.is_some() {
            return Ok(());
        }
        if context == self.page_context {
            let raw = self.page.dict().get(b"Resources").cloned();
            if let Some(end) = self.memo.above_size(raw.as_ref()) {
                self.above = Some(end);
                return Ok(());
            }
        }
        if let Some(Dangle::Category(Null::AboveSize(end)) | Dangle::Item(Null::AboveSize(end))) =
            self.memo.dangling(context, category, name)?
        {
            self.above = Some(end);
        }
        Ok(())
    }

    /// The shape of a miss for `Run::missing` (brief S1-121, D5), read only under the stop variant
    /// of the document: an undefined item and a calling form's dangling entry with the probe of
    /// [`Run::held_below`].
    fn note_miss(&mut self, miss: Miss, category: Category, name: &Name) -> Result<(), Error> {
        if !self.it.gs_stop {
            return Ok(());
        }
        let held = match miss {
            Miss::Own(Dangle::Item(Null::Undefined)) | Miss::Caller => {
                self.held_below(category, name)?
            }
            _ => false,
        };
        self.miss = (miss, held);
        Ok(())
    }

    /// Whether a stream below the top frame or the page holds `name`, past any dangling entry
    /// (brief S1-121, D5; measures `s1121_stop2`, `form_item_m_x`, and `s1121_stop`,
    /// `form_item_m`, `form2_item_mid`, `form2_cat_mid`): gs stops on a miss at an undefined item
    /// or at a calling form's dangling entry only when none does. Each step is an operator, as in
    /// the search.
    fn held_below(&mut self, category: Category, name: &Name) -> Result<bool, Error> {
        let top = self.frames.len().saturating_sub(1);
        let mut contexts: Vec<usize> = self.frames.iter().take(top).map(|f| f.context).collect();
        contexts.push(self.page_context);
        let mut seen = BTreeSet::new();
        for context in contexts {
            if !seen.insert(context) {
                continue;
            }
            self.walk()?;
            if self
                .memo
                .lookup(Probe(()), context, category, name)?
                .is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The search [`Run::resolve`]: the found value and the frame number of the find (the page step
    /// and 'not found' are 0).
    fn search(
        &mut self,
        category: Category,
        name: &Name,
        dangling: Dangling,
    ) -> Result<(Option<Found>, usize), Error> {
        self.miss = Default::default();
        self.above = None;
        let top = self.frames.len().saturating_sub(1);
        let Some(frame) = self.frame() else {
            return Ok((None, 0));
        };
        let context = frame.context;
        let object = frame.object;
        let inherited = frame.inherited;
        let level = frame.level;
        let at = frame.current;
        let own = own_dictionary(frame, context);
        let void = self.void_step();
        if void != Some(false)
            && let Some((found, place)) = self.memo.lookup(Probe(()), context, category, name)?
        {
            match inherited {
                _ if void.is_some() => self.void_note(level),
                Some(true) => self.content(
                    "stream without /Resources takes the page resources (§7.8.3, class A)",
                    at,
                ),
                Some(false) => self.drawn_repair(
                    format!(
                        "nested stream without /Resources takes the resources of the calling stream ({CALLER}); the standard says the page"
                    ),
                    at,
                ),
                None => {}
            }
            return Ok((Some((found, place, context)), top));
        }
        if void.is_some() {
            // The own `/Resources` above `/Size` comes first on the path (S1-133 D1).
            let shape = match object {
                Some(id) => self.memo.resources_null(id)?,
                None => None,
            };
            if let Some(Null::AboveSize(end)) = shape {
                self.above = Some(end);
            }
            if void == Some(true) {
                self.above_in(context, category, name)?;
            }
            if self.it.gs_stop {
                self.note_miss(
                    Miss::Resources(shape.unwrap_or(Null::Other)),
                    category,
                    name,
                )?;
            }
            return Ok((None, 0));
        }
        self.above_in(context, category, name)?;
        if own && let Some(dangle) = self.stops(dangling, context, category, name)? {
            self.note_miss(Miss::Own(dangle), category, name)?;
            return Ok((None, 0));
        }
        let missing = || {
            format!(
                "resource /{} /{} is not in the stream resources",
                String::from_utf8_lossy(crate::memo::category_key(category)),
                quoted(name.as_bytes())
            )
        };
        let mut seen = BTreeSet::from([context]);
        if bound(level)
            && let Some(found) = self.page_step(&mut seen, category, name)?
        {
            self.content(
                format!("{}: taken from the page resources (class 2)", missing()),
                at,
            );
            return Ok((Some(found), 0));
        }
        if self.frames.len() > 1
            && let Some(frame) = self.frame_mut()
        {
            frame.borrowed = true;
        }
        let Some((found, cut, index)) = self.callers(false, &mut seen, category, name, dangling)?
        else {
            return Ok((None, 0));
        };
        if cut {
            self.repair(
                format!(
                    "{}: taken from the calling stream: the search went below the frame of a cell, glyph or mask",
                    missing()
                ),
                at,
            );
        } else {
            self.drawn_repair(
                format!("{}: taken from the calling stream ({CALLER})", missing()),
                at,
            );
        }
        Ok((Some(found), index))
    }

    /// Step 3 of the search: the frames below the top one, from the nearest one towards the page;
    /// behind a bound frame the page step, its place is this frame. The result is the found value,
    /// the flag 'among the frames from the top one inclusive to the find place, not including it,
    /// there is a frame of a cell, a glyph or a mask group', and the frame number of the find (the
    /// page step is 0). `gs` is by the gs contexts of the frames (the gs chain of the Ts6 probe),
    /// otherwise by their contexts. A lookup that stops at a dangling entry ends at a calling form
    /// (or the page frame) whose own dictionary holds one ([`own_dictionary`]); a calling cell,
    /// glyph, mask or appearance is passed as before (brief S1-117, D3: not measured).
    fn callers(
        &mut self,
        gs: bool,
        seen: &mut BTreeSet<usize>,
        category: Category,
        name: &Name,
        dangling: Dangling,
    ) -> Result<Option<(Found, bool, usize)>, Error> {
        let top = self.frames.len().saturating_sub(1);
        let mut cut = self.frame().is_some_and(|frame| cuts(frame.level));
        for index in (0..top).rev() {
            self.walk()?;
            let Some((context, level, own)) = self.frames.get(index).map(|frame| {
                let context = if gs { frame.gs_context } else { frame.context };
                (context, frame.level, own_dictionary(frame, context))
            }) else {
                continue;
            };
            if seen.insert(context) {
                if let Some((found, place)) =
                    self.memo.lookup(Probe(()), context, category, name)?
                {
                    return Ok(Some(((found, place, context), cut, index)));
                }
                self.above_in(context, category, name)?;
                if !bound(level) && own && self.stops(dangling, context, category, name)?.is_some()
                {
                    if !gs {
                        self.note_miss(Miss::Caller, category, name)?;
                    }
                    return Ok(None);
                }
            }
            if bound(level)
                && let Some(found) = self.page_step(seen, category, name)?
            {
                return Ok(Some((found, cut, 0)));
            }
            cut |= cuts(level);
        }
        Ok(None)
    }

    /// The page step of the search: an operator into the count, a context repeat without a probe.
    fn page_step(
        &mut self,
        seen: &mut BTreeSet<usize>,
        category: Category,
        name: &Name,
    ) -> Result<Option<Found>, Error> {
        self.walk()?;
        let page = self.page_context;
        if !seen.insert(page) {
            return Ok(None);
        }
        let found = self.memo.lookup(Probe(()), page, category, name)?;
        if found.is_none() {
            self.above_in(page, category, name)?;
        }
        Ok(found.map(|(found, place)| (found, place, page)))
    }

    /// A search in one resource dictionary: of the context `context` of the frame `frame` (the
    /// stream's `/DefaultRGB`, `/DefaultGray`, `/DefaultCMYK`; the widget's `/DA` font at the
    /// page): an event at every call, on every outcome, with the frame `frame`, and on a miss the
    /// result does not depend on the callers (the fourth review of the edits of part 1a, S2).
    pub(crate) fn resolve_in(
        &mut self,
        context: usize,
        frame: usize,
        category: Category,
        name: &[u8],
    ) -> Result<Option<(Value, Place)>, Error> {
        let found = self
            .memo
            .lookup(Probe(()), context, category, &Name::new(name))?;
        self.report(
            category,
            name,
            found.as_ref().map(|(value, _)| (value, context)),
            frame,
        );
        Ok(found)
    }

    /// A search event without a new access to the memory is the result of [`Run::resolve_in`] taken
    /// from the cache of the caller's parse: the parse is cached, the event is not (S2).
    pub(crate) fn report(
        &mut self,
        category: Category,
        name: &[u8],
        found: Option<(&Value, usize)>,
        frame: usize,
    ) {
        let resources = found
            .and_then(|(_, context)| self.memo.contexts.get(context))
            .map(|context| &context.resources);
        self.sink.lookup(&Lookup {
            category,
            name,
            found: found.map(|(value, _)| value).zip(resources),
            frame,
        });
    }
}
