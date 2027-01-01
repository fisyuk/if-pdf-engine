//! What a repair left in the graphics state: the marks.
//!
//! An operator that was skipped, or read another way, changes nothing by itself: the paints after
//! it look different. It leaves a [`Mark`] on each parameter it would have set
//! ([`Param::set_by`]), in [`GState::repairs`](crate::GState), and each paint that uses a marked
//! parameter ([`Param::uses`]) births a [`Repaired`](ifpdf_model::Repaired) record with the place
//! of the mark's note as its cause. A successful set of the parameter ends the mark. No drawing
//! decision reads the marks.
//!
//! A warning that skipped, replaced or reread nothing gives a note
//! ([`Repaired::is_note`]) by the same way out. The note of a colour set by the wrong operator is
//! no mark of a parameter: it lives in the colour itself ([`Color::noted`](crate::Color)), beside a
//! repair of the same operator.

use std::sync::Arc;

use ifpdf_cos::ObjId;
use ifpdf_model::Repaired;

use crate::color::ColorSpace;
use crate::events::Pos;
use crate::run::{Omit, Run};

/// The colour side of a parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Fill,
    Stroke,
}

/// A parameter of the graphics state a repair can leave wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Param {
    Space(Side),
    Colour(Side),
    Alpha(Side),
    Width,
    Cap,
    Join,
    Miter,
    Dash,
    CharSpace,
    WordSpace,
    Scale,
    Leading,
    Font,
    Render,
    Rise,
    TextMatrix,
    Ctm,
    Clip,
    Intent,
    Flatness,
    /// An ExtGState key without an operator of its own.
    Key(&'static str),
    /// A whole ExtGState that was skipped: its keys are unknown.
    Ext,
}

/// What an operator does to the marks of a parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sets {
    /// It does not set the parameter.
    No,
    /// Skipped, it marks the parameter; run, it ends no mark (it changes a value that is already
    /// wrong: `cm`, `Td`, `TD`, `T*`; `gs`, whose keys end their marks one by one).
    Marks,
    /// Run, it ends the mark; skipped, it marks the parameter under another name (the colour goes
    /// with its space).
    Ends,
    Both,
}

/// A paint by what it uses of the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    Path {
        fill: bool,
        stroke: bool,
    },
    Show {
        fill: bool,
        stroke: bool,
    },
    /// An image mask painted with the fill colour.
    Stencil,
    Image,
    Shading,
    /// A show in a Type 3 font: its placement; the rest belongs to its glyphs' paints.
    Glyphs,
}

impl Use {
    /// Whether the paint uses the colour of `side`.
    fn colour(self, side: Side) -> bool {
        match (self, side) {
            (Use::Path { fill, .. } | Use::Show { fill, .. }, Side::Fill) => fill,
            (Use::Path { stroke, .. } | Use::Show { stroke, .. }, Side::Stroke) => stroke,
            (Use::Stencil, Side::Fill) => true,
            _ => false,
        }
    }
}

/// The parameters an operator sets by itself, in the order of their marks.
const PARAMS: [Param; 22] = [
    Param::Space(Side::Fill),
    Param::Space(Side::Stroke),
    Param::Colour(Side::Fill),
    Param::Colour(Side::Stroke),
    Param::Width,
    Param::Cap,
    Param::Join,
    Param::Miter,
    Param::Dash,
    Param::CharSpace,
    Param::WordSpace,
    Param::Scale,
    Param::Leading,
    Param::Font,
    Param::Render,
    Param::Rise,
    Param::TextMatrix,
    Param::Ctm,
    Param::Clip,
    Param::Intent,
    Param::Flatness,
    Param::Ext,
];

impl Param {
    /// What the operator `name` does to the marks of this parameter. `"` is not here: it sets
    /// two parameters and shows in one operator, so it ends its marks itself (`crate::text`).
    ///
    pub(crate) fn set_by(self, name: &[u8]) -> Sets {
        let both = |holds: bool| if holds { Sets::Both } else { Sets::No };
        let marks = |holds: bool| if holds { Sets::Marks } else { Sets::No };
        match self {
            Param::Space(Side::Fill) => both(matches!(name, b"cs" | b"g" | b"rg" | b"k")),
            Param::Space(Side::Stroke) => both(matches!(name, b"CS" | b"G" | b"RG" | b"K")),
            Param::Colour(side) => {
                let set: &[&[u8]] = match side {
                    Side::Fill => &[b"sc", b"scn"],
                    Side::Stroke => &[b"SC", b"SCN"],
                };
                if set.contains(&name) {
                    Sets::Both
                } else if Param::Space(side).set_by(name) == Sets::Both {
                    // The colour goes with its space (ISO 32000-2 Table 73: a space sets the
                    // initial colour).
                    Sets::Ends
                } else {
                    Sets::No
                }
            }
            Param::Width => both(name == b"w"),
            Param::Cap => both(name == b"J"),
            Param::Join => both(name == b"j"),
            Param::Miter => both(name == b"M"),
            Param::Dash => both(name == b"d"),
            Param::CharSpace => both(name == b"Tc"),
            Param::WordSpace => both(name == b"Tw"),
            Param::Scale => both(name == b"Tz"),
            Param::Leading => both(matches!(name, b"TL" | b"TD")),
            Param::Font => both(name == b"Tf"),
            Param::Render => both(name == b"Tr"),
            Param::Rise => both(name == b"Ts"),
            Param::TextMatrix => match name {
                b"Tm" | b"BT" => Sets::Both,
                b"Td" | b"TD" | b"T*" => Sets::Marks,
                _ => Sets::No,
            },
            Param::Ctm => marks(name == b"cm"),
            Param::Intent => both(name == b"ri"),
            Param::Flatness => both(name == b"i"),
            Param::Ext => marks(name == b"gs"),
            Param::Alpha(_) | Param::Clip | Param::Key(_) => Sets::No,
        }
    }

    /// Whether the paint `paint` uses this parameter.
    pub(crate) fn uses(self, paint: Use) -> bool {
        let show = matches!(paint, Use::Show { .. } | Use::Glyphs);
        match self {
            Param::Space(side) | Param::Colour(side) => paint.colour(side),
            // ISO 32000-2 11.6.4.4: the nonstroking alpha is that of an image and of `sh` too.
            Param::Alpha(side) => {
                paint.colour(side)
                    || (side == Side::Fill && matches!(paint, Use::Image | Use::Shading))
            }
            Param::Width | Param::Cap | Param::Join | Param::Miter | Param::Dash => {
                paint.colour(Side::Stroke)
            }
            Param::CharSpace
            | Param::WordSpace
            | Param::Scale
            | Param::Font
            | Param::Render
            | Param::Rise
            | Param::TextMatrix => show,
            // Table 103: only `T*`, `'` and `"` use the leading; `text::next_line` turns its mark
            // into one of the text matrix.
            Param::Leading => false,
            Param::Flatness => matches!(
                paint,
                Use::Path { fill: true, .. } | Use::Path { stroke: true, .. }
            ),
            Param::Ctm | Param::Clip | Param::Intent | Param::Key(_) | Param::Ext => {
                paint != Use::Glyphs
            }
        }
    }

    /// The reason of a mark on this parameter.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Param::Space(_) => "colour_space",
            Param::Colour(_) => "colour",
            Param::CharSpace
            | Param::WordSpace
            | Param::Scale
            | Param::Leading
            | Param::Font
            | Param::Render
            | Param::Rise
            | Param::TextMatrix => "text_state",
            Param::Alpha(_)
            | Param::Width
            | Param::Cap
            | Param::Join
            | Param::Miter
            | Param::Dash
            | Param::Ctm
            | Param::Clip
            | Param::Intent
            | Param::Flatness
            | Param::Key(_)
            | Param::Ext => "graphics_state",
        }
    }

    /// The parameters the skipped operator `name` marks.
    fn skipped(name: &[u8]) -> Vec<Param> {
        if name == b"\"" {
            return vec![Param::CharSpace, Param::WordSpace];
        }
        let marks = |param: &Param| matches!(param.set_by(name), Sets::Marks | Sets::Both);
        PARAMS.into_iter().filter(marks).collect()
    }
}

/// The note that left a parameter wrong, or changed an object by itself: the cause of a record.
#[derive(Debug)]
pub(crate) struct Mark {
    pub(crate) reason: &'static str,
    pub(crate) clause: Option<&'static str>,
    pub(crate) code: &'static str,
    pub(crate) text: Arc<str>,
    pub(crate) stream: Option<ObjId>,
    pub(crate) offset: Option<usize>,
    /// The note is given once for many objects (a font, a colour space): the place of the cause is
    /// the record's own operator, and `stream` and `offset` hold none.
    pub(crate) own: bool,
}

/// The identity of a cause: its stream, its offset, its reason and its text.
pub(crate) type Cause = (Option<ObjId>, Option<usize>, &'static str, Arc<str>);

impl Mark {
    /// The identity of this cause at the place of its record.
    pub(crate) fn cause(&self, stream: Option<ObjId>, offset: Option<usize>) -> Cause {
        (stream, offset, self.reason, Arc::clone(&self.text))
    }

    /// Whether both marks are of one cause.
    fn same(&self, other: &Mark) -> bool {
        self.offset == other.offset
            && self.stream == other.stream
            && self.reason == other.reason
            && self.text == other.text
    }
}

/// The marks of a state: at most one per parameter, the last raised last.
pub(crate) type Marks = Vec<(Param, Arc<Mark>)>;

/// The bytes of `marks`.
pub(crate) fn bytes(marks: &Marks) -> usize {
    marks.capacity() * std::mem::size_of::<(Param, Arc<Mark>)>()
}

/// Drops the marks of `gone` from `marks`; an empty list is None again.
pub(crate) fn unmark(marks: &mut Option<Arc<Marks>>, gone: impl Fn(Param) -> bool) {
    let Some(list) = marks else {
        return;
    };
    if !list.iter().any(|(param, _)| gone(*param)) {
        return;
    }
    let kept: Marks = list
        .iter()
        .filter(|(param, _)| !gone(*param))
        .cloned()
        .collect();
    *marks = (!kept.is_empty()).then(|| Arc::new(kept));
}

/// Whether a transparency or soft mask group, or a cell, starts without `param`: its start resets
/// both alphas, the blend mode and the soft mask (ISO 32000-2 11.6.6).
pub(crate) fn group_resets(param: Param) -> bool {
    matches!(param, Param::Alpha(_) | Param::Key("BM" | "SMask"))
}

/// What the next note marks ([`Run::marking`], [`Run::skip`]).
#[derive(Debug)]
pub(crate) struct Mending {
    /// Empty: a repair of the painting operator itself, which waits in [`Run::mended`], or of a
    /// path construction operator ([`Omit::path`]), which the path keeps.
    params: Vec<Param>,
    /// The reason and the clause family of the mark.
    omit: Omit,
}

/// The text of the note of `sc` or `SC` in a space of `family`, which takes only `scn` and `SCN`.
pub(crate) fn operator_note(side: Side, family: &str) -> String {
    let name = match side {
        Side::Fill => "sc",
        Side::Stroke => "SC",
    };
    format!("{name} in space {family} (Table 74 allows only SCN, class 2)")
}

/// Whether the operator `name` paints an object (`n` and the path construction do not).
fn paints(name: &[u8]) -> bool {
    Omit::operator(name, "operands").is_some_and(|omit| !omit.path)
}

// The functions of a note are out of line: no operator of a page without repairs calls them, and
// inside the operators they cost instructions at each.
impl Run<'_, '_> {
    /// The note `note` gives marks `params` for `reason` in the state of the top frame, beside
    /// what the note does today: the mark takes that note's code, text and place. A note `note`
    /// does not give marks nothing.
    #[cold]
    #[inline(never)]
    pub(crate) fn marking(
        &mut self,
        params: &[Param],
        reason: &'static str,
        note: impl FnOnce(&mut Self),
    ) {
        if self.takes_repairs && !params.is_empty() {
            self.mending = Some(Mending {
                params: params.to_vec(),
                omit: Omit::part(ifpdf_model::Painted::Fill, reason),
            });
        }
        note(self);
        self.mending = None;
    }

    /// The note `note` gives is of the operator `name` skipped for `reason`: a painting operator
    /// births its omission ([`Omit::operator`]), a state operator marks the parameters it sets.
    #[cold]
    #[inline(never)]
    pub(crate) fn skip(&mut self, name: &[u8], reason: &'static str, note: impl FnOnce(&mut Self)) {
        let params = if self.takes_repairs {
            Param::skipped(name)
        } else {
            Vec::new()
        };
        if let Some(first) = params.first().copied() {
            let family = matches!(reason, "operands" | "misplaced" | "resource_missing")
                .then(|| crate::run::family_of(name, reason));
            self.mending = Some(Mending {
                params,
                omit: Omit::part(ifpdf_model::Painted::Fill, first.reason()).family(family),
            });
        }
        self.omitting(Omit::operator(name, reason), note);
        self.mending = None;
    }

    /// The note `note` gives is of a repair of the painting operator `name` itself, of its operands
    /// or of the object it names: its record waits until the object is drawn
    /// ([`Run::state_repairs`]). `reason` is the record's, its clause the operator's family where
    /// the text names none.
    #[inline(never)]
    pub(crate) fn mending<T>(
        &mut self,
        name: &[u8],
        reason: &'static str,
        note: impl FnOnce(&mut Self) -> T,
    ) -> T {
        if self.takes_repairs {
            self.mending = Some(Mending {
                params: Vec::new(),
                omit: Omit::part(ifpdf_model::Painted::Fill, reason)
                    .family(Some(crate::run::family_of(name, reason))),
            });
        }
        let done = note(self);
        self.mending = None;
        done
    }

    /// The note `note` gives is of the extra operands of the operator `name`: a repair of what it
    /// paints, or of the path it constructs, whose paint births the record. One that does neither
    /// gets no record.
    #[cold]
    #[inline(never)]
    pub(crate) fn extra(&mut self, name: &[u8], note: impl FnOnce(&mut Self)) {
        let omit = Omit::operator(name, "operands").filter(|_| self.takes_repairs);
        self.mending = omit.map(|omit| Mending {
            params: Vec::new(),
            omit: omit.family(Some(crate::run::family_of(name, "operands"))),
        });
        note(self);
        self.mending = None;
    }

    /// The note `note` gives is of the operator `name` run where it shall not be; one that paints
    /// nothing gets no record.
    #[cold]
    #[inline(never)]
    pub(crate) fn misplaced(&mut self, name: &[u8], note: impl FnOnce(&mut Self)) {
        if paints(name) {
            self.mending(name, "misplaced", note);
        } else {
            note(self);
        }
    }

    /// The repair (`code`, `text`) of the font or the colour space the object being painted uses,
    /// noted once for all of them ([`Mark::own`]): it waits for this paint. `clause`: the family
    /// where the text names none.
    pub(crate) fn mend_own(
        &mut self,
        reason: &'static str,
        clause: &'static str,
        code: &'static str,
        text: &str,
    ) {
        let omit = Omit::part(ifpdf_model::Painted::Fill, reason).family(Some(clause));
        self.wait(Arc::new(Mark {
            reason,
            clause: omit.clause_of(code, text),
            code,
            text: Arc::from(text),
            stream: None,
            offset: None,
            own: true,
        }));
    }

    /// The colours `paint` takes from the state, and those of their shading patterns: one of a
    /// CalGray without `/WhitePoint` is a repair of the paint ([`Run::mend_space`]), one set by the
    /// wrong operator a note ([`Run::colour_note`]).
    pub(crate) fn mend_colours(&mut self, paint: Use) {
        if !self.takes_repairs {
            return;
        }
        for side in [Side::Fill, Side::Stroke] {
            let Some(frame) = self.frame().filter(|_| paint.colour(side)) else {
                continue;
            };
            let color = match side {
                Side::Fill => &frame.state.fill,
                Side::Stroke => &frame.state.stroke,
            };
            let set_by = color.set_by.filter(|_| color.noted);
            let family = color.space.family();
            let shading = color.pattern.as_ref().and_then(|p| p.shading.as_ref());
            let space = shading.map_or(&color.space, |(space, _)| space);
            let gray = crate::space::cal_gray(space).map(|_| Arc::clone(space));
            if let Some(span) = set_by {
                self.colour_note(side, family, span.from);
            }
            if let Some(space) = gray {
                self.mend_space(&space);
            }
        }
    }

    /// A paint with the colour of `side` that `sc` or `SC` at `place` set in a space of `family`
    /// ([`Color::noted`](crate::Color)): the note of that operator waits for the paint. The last
    /// mark of the side is taken again; the place alone does not tell it, since a form that sets no
    /// space runs in its caller's, and one `sc` then gives a text per space.
    fn colour_note(&mut self, side: Side, family: &'static str, place: Pos) {
        let (stream, offset) = (Some(place.stream.id()), Some(place.offset as usize));
        let [fill, stroke] = &mut self.noted;
        let held = match side {
            Side::Fill => fill,
            Side::Stroke => stroke,
        };
        let known = held.as_ref().filter(|(last, _)| *last == family);
        let mark = match known {
            Some((_, mark)) if mark.stream == stream && mark.offset == offset => Arc::clone(mark),
            _ => {
                let text = known.map(|(_, mark)| Arc::clone(&mark.text));
                let mark = Arc::new(Mark {
                    reason: "colour_operator",
                    clause: Some("ISO 32000-2 8.6.8"),
                    code: "pdf.content",
                    text: text.unwrap_or_else(|| operator_note(side, family).into()),
                    stream,
                    offset,
                    own: false,
                });
                *held = Some((family, Arc::clone(&mark)));
                mark
            }
        };
        self.wait(mark);
    }

    /// A paint in `space`, where that is a CalGray without `/WhitePoint` or stands over one: the
    /// converter reads it with D50 and says so once per space. A space that cannot be read is told
    /// by its own path.
    pub(crate) fn mend_space(&mut self, space: &Arc<ColorSpace>) {
        if !self.takes_repairs || crate::space::cal_gray(space).is_none() {
            return;
        }
        let known = self
            .white
            .as_ref()
            .filter(|(held, _)| Arc::ptr_eq(held, space));
        let broken = match known {
            Some((_, broken)) => *broken,
            None => {
                let broken = crate::space::no_white(&mut self.memo, space).unwrap_or(false);
                self.white = Some((Arc::clone(space), broken));
                broken
            }
        };
        if broken {
            let text = crate::space::CALGRAY_NO_WHITE;
            self.mend_own("colour", "ISO 32000-2 Table 62", "pdf.gs_repair", text);
        }
    }

    /// The repair (`code`, `text`) of an annotation, held until the annotation is drawn
    /// ([`Run::annotation_drawn`]): a later entry may leave it out whole.
    pub(crate) fn annotation_repaired(&mut self, omit: Omit, code: &'static str, text: &str) {
        if self.takes_repairs {
            self.annotation_mended.push((omit, code, Arc::from(text)));
        }
    }

    /// The annotation in hand is drawn: the records of its repairs. They have no operator and no
    /// place in a stream.
    pub(crate) fn annotation_drawn(&mut self) {
        for (omit, code, text) in std::mem::take(&mut self.annotation_mended) {
            let mark = Mark {
                reason: omit.reason,
                clause: omit.clause_of(code, &text),
                code,
                text,
                stream: None,
                offset: None,
                own: false,
            };
            self.repaired(&omit, None, 0, &mark);
        }
    }

    /// The note (`code`, `text`) of an operand read another way: the first one of an operator
    /// waits for it.
    #[cold]
    #[inline(never)]
    pub(crate) fn token_mend(
        &mut self,
        code: &'static str,
        text: &str,
        stream: Option<ObjId>,
        offset: Option<usize>,
    ) {
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        if frame.token_repair.is_some() {
            return;
        }
        let omit = Omit::part(ifpdf_model::Painted::Fill, "operands")
            .family(Some(crate::run::family_of(b"", "operands")));
        let mark = Mark {
            reason: omit.reason,
            clause: omit.clause_of(code, text),
            code,
            text: Arc::from(text),
            stream,
            offset,
            own: false,
        };
        frame.token_repair = Some((Arc::new(mark), frame.operands.len() >= 2));
        self.told = true;
    }

    /// Before the operator `name` runs: the repair `mark` of its operand is one of what it paints,
    /// or marks the parameters it sets. `"` does both, but for its string (`last`).
    #[cold]
    #[inline(never)]
    pub(crate) fn spend(&mut self, name: &[u8], mark: &Arc<Mark>, last: bool) {
        if paints(name) {
            self.wait(Arc::clone(mark));
        }
        if !paints(name) || (name == b"\"" && !last) {
            for param in Param::skipped(name) {
                self.raise(param, mark);
            }
        }
    }

    /// After the path construction operator `name` at `at` ran with the repaired operand `mark`:
    /// the path keeps the first one. A skipped operator has its own record.
    #[cold]
    #[inline(never)]
    pub(crate) fn spend_path(&mut self, name: &[u8], mark: Arc<Mark>, at: usize) {
        if Omit::operator(name, "operands").is_some_and(|omit| omit.path)
            && let Some(frame) = self.frames.last_mut()
            && frame.path.skipped.as_ref().is_none_or(|skip| skip.at != at)
        {
            frame.path.repaired.get_or_insert(mark);
        }
    }

    /// `mark` waits for the paint that runs, once per cause.
    pub(crate) fn wait(&mut self, mark: Arc<Mark>) {
        if self.takes_repairs && !self.mended.iter().any(|held| held.same(&mark)) {
            self.mended.push(mark);
            self.told = true;
        }
    }

    /// The records of the repairs that wait for the object `omit` names, now drawn at `at`.
    pub(crate) fn direct_repairs(&mut self, omit: &Omit, at: usize) {
        for cause in std::mem::take(&mut self.mended) {
            self.repaired(omit, None, at, &cause);
        }
    }

    /// The skipped operator set `param` as written all the same: its mark ends, and the note to
    /// come does not mark it.
    pub(crate) fn spare(&mut self, param: Param) {
        self.unraise(param);
        if let Some(mending) = &mut self.mending {
            mending.params.retain(|held| *held != param);
        }
    }

    /// The marks of the note (`code`, `text`) at `stream` and `offset`, where one is due.
    pub(crate) fn mend(
        &mut self,
        code: &'static str,
        text: &str,
        stream: Option<ObjId>,
        offset: Option<usize>,
    ) {
        let Some(Mending { params, omit }) = self.mending.take() else {
            return;
        };
        let mark = Arc::new(Mark {
            reason: omit.reason,
            clause: omit.clause_of(code, text),
            code,
            text: Arc::from(text),
            stream,
            offset,
            own: false,
        });
        if omit.path {
            // The path keeps it once the operator ran ([`Run::close_repairs`]).
            self.token.get_or_insert(mark);
            self.told = true;
            return;
        }
        if params.is_empty() {
            self.wait(mark);
            return;
        }
        for param in params {
            self.raise(param, &mark);
        }
    }

    /// Marks `param` in the state of the top frame; the mark before it goes. No mark of a colour
    /// where the state's colour has no effect: a `d1` glyph, an uncoloured cell (ISO 32000-2
    /// 9.6.4, 8.7.3.3).
    pub(crate) fn raise(&mut self, param: Param, mark: &Arc<Mark>) {
        if !self.takes_repairs {
            return;
        }
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        if (frame.mode.d1 || frame.mode.uncolored)
            && matches!(param, Param::Space(_) | Param::Colour(_))
        {
            return;
        }
        let marks = Arc::make_mut(frame.state.repairs.get_or_insert_default());
        marks.retain(|(held, _)| *held != param);
        marks.push((param, Arc::clone(mark)));
        self.raised.push(param);
        self.told = true;
    }

    /// Whether a paint now is drawn under a mark or with a repair of its own.
    pub(crate) fn under_mark(&self) -> bool {
        self.told
            && (!self.mended.is_empty()
                || self
                    .frame()
                    .is_some_and(|frame| frame.state.repairs.is_some()))
    }

    /// The mark of `param` in the state of the top frame.
    pub(crate) fn held_mark(&self, param: Param) -> Option<Arc<Mark>> {
        let marks = self.frame()?.state.repairs.as_ref()?;
        let held = marks.iter().find(|(held, _)| *held == param);
        held.map(|(_, mark)| Arc::clone(mark))
    }

    /// Ends the marks of `param` in the state of the top frame.
    pub(crate) fn unraise(&mut self, param: Param) {
        if let Some(frame) = self.frames.last_mut() {
            unmark(&mut frame.state.repairs, |held| held == param);
        }
    }

    /// Before the operator `name` of a run that told a repair: nothing waits and no mark is raised
    /// yet. The repair of its operands goes where the operator does ([`Run::spend`]); one skipped
    /// for an operand (`poisoned`) has its own record.
    #[cold]
    #[inline(never)]
    pub(crate) fn open_repairs(&mut self, name: &[u8], poisoned: bool) {
        self.raised.clear();
        self.mended.clear();
        self.emitted = false;
        let token = self
            .frames
            .last_mut()
            .and_then(|frame| frame.token_repair.take())
            .filter(|_| !poisoned);
        if let Some((mark, last)) = &token {
            self.spend(name, mark, *last);
        }
        self.token = token.map(|(mark, _)| mark);
    }

    /// After the operator `name` at `at`: the marks it ends, and its path keeps the repair of its
    /// operands.
    #[cold]
    #[inline(never)]
    pub(crate) fn close_repairs(&mut self, name: &[u8], at: usize) {
        if let Some(mark) = self.token.take() {
            self.spend_path(name, mark, at);
        }
        self.settle(name);
    }

    /// After the operator `name`: one that ran and raised no mark ends the marks of the parameters
    /// it sets, one that raised a mark replaces theirs by its own.
    pub(crate) fn settle(&mut self, name: &[u8]) {
        if !self.emitted && self.raised.is_empty() {
            return;
        }
        let raised = &self.raised;
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        unmark(&mut frame.state.repairs, |param| {
            matches!(param.set_by(name), Sets::Ends | Sets::Both) && !raised.contains(&param)
        });
    }

    /// An ExtGState was applied, `set` the parameters of its keys: their marks end, but for those
    /// its own notes raised. A mark [`Param::Ext`] of a skipped one stays: its keys are unknown.
    pub(crate) fn applied(&mut self, set: &[Param]) {
        let raised = &self.raised;
        if let Some(frame) = self.frames.last_mut() {
            unmark(&mut frame.state.repairs, |param| {
                set.contains(&param) && !raised.contains(&param)
            });
        }
    }

    /// The records of a paint: its own repairs that wait ([`Run::mended`]), then one per other
    /// cause among the marks of the parameters `paint` uses, with the kind, bounds, object and
    /// fold of `omit` and the place `at`. Called after the paint: the device then knows whether it
    /// left the object out. `seen`: the occurrence of the outer paint this one is to its own cells
    /// and glyphs, so that a cause they inherit does not come twice.
    pub(crate) fn state_repairs(&mut self, omit: &Omit, paint: Use, seen: Option<u64>, at: usize) {
        if !self.told {
            return;
        }
        let mut causes = std::mem::take(&mut self.mended);
        if let Some(marks) = self.frame().and_then(|frame| frame.state.repairs.clone()) {
            for (param, mark) in marks.iter() {
                if param.uses(paint) && !causes.iter().any(|cause| cause.same(mark)) {
                    causes.push(Arc::clone(mark));
                }
            }
        }
        for cause in causes {
            self.repaired(omit, seen, at, &cause);
        }
    }

    /// The record of the object `omit` names, drawn with the repair `cause`, by the conditions of
    /// an omission's ([`Run::spot`]).
    pub(crate) fn repaired(&mut self, omit: &Omit, seen: Option<u64>, at: usize, cause: &Mark) {
        let Some(spot) = self.spot(omit, at) else {
            return;
        };
        let (cause_stream, cause_offset) = if cause.own {
            (spot.stream, spot.offset)
        } else {
            (cause.stream, cause.offset)
        };
        if let Some(occurrence) = spot.fold.or(seen)
            && !self
                .folded
                .first_repair(occurrence, cause.cause(cause_stream, cause_offset))
        {
            return;
        }
        let mut record =
            Repaired::new(spot.kind, cause.reason, cause.code, Arc::clone(&cause.text));
        record.clause = cause.clause;
        record.bounds = spot.bounds;
        record.object = spot.object;
        record.stream = spot.stream;
        record.offset = spot.offset;
        record.cause_stream = cause_stream;
        record.cause_offset = cause_offset;
        self.sink.repaired(record);
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_model::{Omitted, Painted, Rect, Repaired, Warning};

    use crate::run::folds::file;
    use crate::{Interpreter, Options, Sink};

    #[derive(Default)]
    struct Records {
        omitted: Vec<Omitted>,
        repaired: Vec<Repaired>,
        noted: Vec<Repaired>,
        warnings: Vec<Warning>,
    }

    impl Sink for Records {
        fn takes_repairs(&self) -> bool {
            true
        }

        fn omitted(&mut self, record: Omitted) {
            self.omitted.push(record);
        }

        fn repaired(&mut self, record: Repaired) {
            if record.is_note() {
                self.noted.push(record);
            } else {
                self.repaired.push(record);
            }
        }
    }

    /// The streams of a test page; every stream finds the same resources.
    #[derive(Clone, Copy, Default)]
    struct Page<'a> {
        content: &'a str,
        form: &'a str,
        cell: &'a str,
        glyph: &'a str,
        gs: bool,
        /// `operands.value_items`; 0: the default.
        value_items: usize,
    }

    const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources 5 0 R";
    const TYPE3: &str = "/Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FirstChar 97 /LastChar 97 /Widths [10] /Encoding << /Differences [97 /a] >> /Resources 5 0 R";
    /// The alternate and the tint transform of a space of one ink.
    const TINT: &str = "/DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    /// ExtGStates: a correct one and one with a broken value, by the key of each kind of
    /// parameter.
    const STATES: [(&str, &str, &str); 11] = [
        ("LW", "3", "/X"),
        ("LC", "1", "/X"),
        ("LJ", "1", "/X"),
        ("ML", "5", "/X"),
        ("D", "[[2] 0]", "/X"),
        ("Font", "[6 0 R 9]", "[6 0 R /X]"),
        ("RI", "/Saturation", "7"),
        ("FL", "10", "/X"),
        ("CA", "0.5", "/X"),
        ("ca", "0.5", "/X"),
        ("BM", "/Multiply", "7"),
    ];

    fn run(page: Page<'_>) -> Records {
        let stream = |dict: &str, data: &str| {
            format!(
                "<< {dict} /Length {} >>\nstream\n{data}\nendstream",
                data.len()
            )
        };
        let states: String = STATES
            .iter()
            .map(|(key, good, bad)| {
                format!("/Good{key} << /{key} {good} >> /Bad{key} << /{key} {bad} >> ")
            })
            .collect();
        let doc = file(&[
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [12 0 R] /D << /OFF [12 0 R] >> >> >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources 5 0 R /Contents 4 0 R >>".to_owned(),
            stream("", page.content),
            format!(
                "<< /Font << /F 6 0 R /T 7 0 R /Flat 14 0 R /Wide 17 0 R >> /XObject << /Form 8 0 R /Image 9 0 R /Flat 15 0 R /Long 16 0 R >> \
                 /ColorSpace << /White [/CalGray << >>] /Sep [/Separation /S {TINT}] \
                 /One [/DeviceN [/S] {TINT}] >> \
                 /Pattern << /Cell 10 0 R >> /Properties << /Off 12 0 R >> \
                 /ExtGState << {states} /Three << /ca 2 /TR /X /BG /X >> \
                 /Masked << /SMask << /Type /Mask /S /Luminosity /G 13 0 R >> >> >> >>"
            ),
            "<< /Type /Font /Subtype /TrueType /BaseFont /A /FirstChar 97 /LastChar 99 /Widths [500 500 500] /FontDescriptor << /Type /FontDescriptor /FontName /A /Flags 32 /FontBBox [0 -200 1000 800] >> >>".to_owned(),
            format!("<< {TYPE3} /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /a 11 0 R >> >>"),
            stream(FORM, page.form),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                "0",
            ),
            stream(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources 5 0 R",
                page.cell,
            ),
            stream("", page.glyph),
            "<< /Type /OCG /Name (Off) >>".to_owned(),
            stream(
                &format!("{FORM} /Group << /S /Transparency /CS /DeviceGray >>"),
                page.form,
            ),
            format!("<< {TYPE3} /FontMatrix [0 0 0 0 0 0] /CharProcs << /a 11 0 R >> >>"),
            stream("/Type /XObject /Subtype /Form /BBox [0 0 50 0]", FILL),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Decode [0 1 0 1]",
                "0",
            ),
            "<< /Type /Font /Subtype /Type0 /BaseFont /A /Encoding /Identity-H /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /A /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor << /Type /FontDescriptor /FontName /A /Flags 4 /FontBBox [0 -200 1000 800] >> >>] >>".to_owned(),
        ]);
        let read = doc.page(1).expect("page 1").expect("page 1");
        let mut options = Options::default();
        if page.value_items > 0 {
            options.limits.operands.value_items = page.value_items;
        }
        let mut interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
        interpreter.set_gs_reading(page.gs);
        let mut sink = Records::default();
        let outcome = interpreter.run(&read, &mut sink).expect("run");
        sink.warnings = outcome.warnings;
        sink
    }

    const FILL: &str = "0 0 9 9 re f";
    const STROKE: &str = "0 0 9 9 re S";
    const IMAGE: &str = "/Image Do";
    /// A show in a Type 3 font whose glyph paints nothing: it uses the text parameters alone.
    const GLYPHS: &str = "q /T 9 Tf (a) Tj Q";
    const SHOW: &str = "(a) Tj";

    /// Each state operator, broken: a paint that uses its parameter is recorded once, with the
    /// operator as the cause; a paint that does not is not; the operator written correctly ends
    /// the mark, but for the ones that change a value already wrong.
    #[test]
    fn state_operators_mark() {
        // The broken operator, the correct one, a paint that uses the parameter, one that does
        // not, whether the mark outlives the correct one, the reason.
        let mut rows: Vec<(String, String, &str, &str, bool, &str)> = [
            (
                "/X cs",
                "/DeviceGray cs",
                FILL,
                STROKE,
                false,
                "colour_space",
            ),
            (
                "/X CS",
                "/DeviceGray CS",
                STROKE,
                FILL,
                false,
                "colour_space",
            ),
            ("/X g", "0 g", FILL, STROKE, false, "colour_space"),
            ("/X 0 0 rg", "0 0 0 rg", FILL, STROKE, false, "colour_space"),
            (
                "/X 0 0 0 k",
                "0 0 0 1 k",
                FILL,
                STROKE,
                false,
                "colour_space",
            ),
            ("/X G", "0 G", STROKE, FILL, false, "colour_space"),
            ("/X 0 0 RG", "0 0 0 RG", STROKE, FILL, false, "colour_space"),
            (
                "/X 0 0 0 K",
                "0 0 0 1 K",
                STROKE,
                FILL,
                false,
                "colour_space",
            ),
            ("/X sc", "0 sc", FILL, STROKE, false, "colour"),
            ("/X scn", "0 scn", FILL, STROKE, false, "colour"),
            ("/X SC", "0 SC", STROKE, FILL, false, "colour"),
            ("/X SCN", "0 SCN", STROKE, FILL, false, "colour"),
            ("/X w", "2 w", STROKE, FILL, false, "graphics_state"),
            ("/X J", "1 J", STROKE, FILL, false, "graphics_state"),
            ("/X j", "1 j", STROKE, FILL, false, "graphics_state"),
            ("/X M", "5 M", STROKE, FILL, false, "graphics_state"),
            ("[/X] 0 d", "[2] 0 d", STROKE, FILL, false, "graphics_state"),
            (
                "7 ri",
                "/Saturation ri",
                FILL,
                GLYPHS,
                false,
                "graphics_state",
            ),
            ("/X i", "10 i", FILL, IMAGE, false, "graphics_state"),
            (
                "/X 0 0 1 0 0 cm",
                "1 0 0 1 0 0 cm",
                FILL,
                GLYPHS,
                true,
                "graphics_state",
            ),
            (
                "/Missing gs",
                "/GoodLW gs",
                FILL,
                GLYPHS,
                true,
                "graphics_state",
            ),
            ("/X Tc", "1 Tc", SHOW, FILL, false, "text_state"),
            ("/X Tw", "1 Tw", SHOW, FILL, false, "text_state"),
            ("/X Tz", "90 Tz", SHOW, FILL, false, "text_state"),
            ("/X Ts", "1 Ts", SHOW, FILL, false, "text_state"),
            ("/X Tr", "0 Tr", SHOW, FILL, false, "text_state"),
            ("/Missing 9 Tf", "/F 9 Tf", SHOW, FILL, false, "font"),
            (
                "/X 0 0 1 0 0 Tm",
                "1 0 0 1 0 0 Tm",
                SHOW,
                FILL,
                false,
                "text_state",
            ),
            ("/X 0 Td", "1 0 Td", SHOW, FILL, true, "text_state"),
            ("/X 0 TD", "1 0 TD", SHOW, FILL, true, "text_state"),
        ]
        .map(|(bad, good, uses, other, stays, reason)| {
            (bad.to_owned(), good.to_owned(), uses, other, stays, reason)
        })
        .to_vec();
        for (key, ..) in STATES {
            let (uses, other) = match key {
                "Font" => (SHOW, FILL),
                "FL" => (FILL, IMAGE),
                "ca" => (IMAGE, STROKE),
                "RI" | "BM" => (IMAGE, GLYPHS),
                _ => (STROKE, FILL),
            };
            let reason = "graphics_state";
            rows.push((
                format!("/Bad{key} gs"),
                format!("/Good{key} gs"),
                uses,
                other,
                false,
                reason,
            ));
        }
        // A path painted inside a text object is a repair of its own, beside the mark's.
        let marked = |mut records: Vec<Repaired>| {
            records.retain(|record| record.reason != "misplaced");
            records
        };
        for (bad, good, uses, other, stays, reason) in rows {
            let page = |tail: &str| {
                let content = format!("BT /F 9 Tf {bad} {tail} ET");
                let from = content.find(&bad);
                let records = run(Page {
                    content: &content,
                    glyph: "10 0 d0",
                    ..Page::default()
                });
                (marked(records.repaired), from)
            };
            let (seen, from) = page(uses);
            assert_eq!(seen.len(), 1, "{bad}: {seen:?}");
            assert_eq!(
                (seen[0].reason, seen[0].cause_offset),
                (reason, from),
                "{bad}"
            );
            assert!(seen[0].offset > from, "{bad}: {seen:?}");
            let (seen, _) = page(other);
            assert!(seen.is_empty(), "{bad}: {seen:?}");
            let (seen, _) = page(&format!("{good} {uses}"));
            assert_eq!(seen.len(), usize::from(stays), "{bad} {good}: {seen:?}");
        }
        // Marks an operator turns or ends in its own way: the content, the records, gs mode.
        for (content, count, gs) in [
            // Only `T*`, `'` and `"` use the leading; its mark becomes one of the text position.
            ("/X TL (a) Tj", 0, false),
            ("/X TL T* 9 TL (a) Tj", 1, false),
            ("/X TL (a) '", 1, false),
            // `"` sets both spacings before its show.
            ("/X Tc 1 1 (a) \"", 0, false),
            // The gs reading: the character spacing is set as written.
            ("/X 2 (a) \" 1 Tw (a) Tj", 0, true),
            // A closing delimiter with nothing open is no operand.
            (") (a) Tj", 0, true),
            // It runs in the middle of a path.
            ("0 0 m 0 0 1 rg 9 0 l 9 9 l f", 0, false),
        ] {
            let seen = run(Page {
                content: &format!("BT /F 9 Tf {content} ET"),
                gs,
                ..Page::default()
            });
            let seen = marked(seen.repaired);
            assert_eq!(seen.len(), count, "{content}: {seen:?}");
        }
    }

    /// Where a mark holds: the paths a state takes from the skipped operator to a paint, and the
    /// place, the bounds and the cause of the record at its end.
    #[test]
    fn scope_of_a_skipped_space() {
        let page = Page::default();
        let square = "10 0 0 0 10 10 d1 0 0 10 10 re f";
        let show = "BT /T 10 Tf 1 0 0 1 50 60 Tm (a) Tj ET";
        let count = |name: &str, page: Page<'_>, reasons: &[&str]| {
            let records = run(page);
            let seen: Vec<_> = records.repaired.iter().map(|r| r.reason).collect();
            assert_eq!(seen, reasons, "{name}: {:?}", records.repaired);
            records
        };
        let content = |content| Page { content, ..page };
        // One glyph more than a batch holds (`text::BATCH`).
        let long = format!("/X w 2 Tr BT /F 9 Tf ({}) Tj ET", "a".repeat(65_537));
        for (name, row, reasons) in [
            (
                "sc in the kept space",
                content("/X cs 0 sc 0 0 9 9 re f"),
                &["colour_space"][..],
            ),
            ("g", content("/X cs 0 g 0 0 9 9 re f"), &[]),
            ("Q", content("q /X cs Q 0 0 9 9 re f"), &[]),
            (
                "a hidden layer",
                content("/X cs /OC /Off BDC 0 0 9 9 re f EMC"),
                &[],
            ),
            (
                "a soft mask group",
                Page {
                    content: "/X cs /Masked gs",
                    form: FILL,
                    ..page
                },
                &["colour_space"],
            ),
            // `ca` ends in the form, and the cell starts without it; the two other keys mark the
            // fill, whose cell inherits them.
            (
                "a cell under a gs with three bad keys",
                Page {
                    content: "/Three gs /Form Do",
                    form: "/Goodca gs /Pattern cs /Cell scn 0 0 40 40 re f",
                    cell: "0 0 5 5 re f 0 0 m 5 5 l S",
                    ..page
                },
                &["graphics_state", "graphics_state"],
            ),
            (
                "a cell under the mark of its outer paint",
                Page {
                    content: "/X w /Form Do",
                    form: "/Pattern cs /Cell scn 0 0 40 40 re B",
                    cell: "0 0 m 5 5 l S 0 5 m 5 0 l S",
                    ..page
                },
                &["graphics_state"],
            ),
            (
                "a clip of nothing",
                content("/X 0 9 9 re W n 0 0 9 9 re f"),
                &["graphics_state"],
            ),
            (
                "a clip of nothing in q and Q",
                content("q /X 0 9 9 re W n Q 0 0 9 9 re f"),
                &[],
            ),
            (
                "a late stroke",
                Page {
                    content: "/X CS /Pattern cs /Cell scn /X 0 9 9 re 0 0 40 40 re W B 0 g 0 0 9 9 re f",
                    cell: "0 0 5 5 re f",
                    ..page
                },
                &["colour_space", "graphics_state"],
            ),
            (
                "a d0 glyph of its own colour",
                Page {
                    content: &format!("/X cs {show}"),
                    glyph: "10 0 d0 0 g 0 0 10 10 re f",
                    ..page
                },
                &[],
            ),
            (
                "a CalGray without a white point",
                content("/White cs 0 sc 0 0 9 9 re f 0 0 9 9 re S"),
                &["colour"],
            ),
            // The show is the object of both paints, and the place of their cause.
            (
                "two paints of a d1 glyph in a CalGray without a white point",
                Page {
                    content: &format!("/White cs {show}"),
                    glyph: "10 0 0 0 10 10 d1 0 0 5 5 re f 5 5 5 5 re f",
                    ..page
                },
                &["colour"],
            ),
            (
                "a Type 3 show that draws nothing",
                Page {
                    content: "BT /T 10 Tf 3 Tr /X 0 0 1 9 9 Tm (aa) Tj ET",
                    ..page
                },
                &[],
            ),
            (
                "a degenerate font matrix",
                Page {
                    content: "BT /Flat 10 Tf /X 0 0 1 9 9 Tm (aa) Tj ET",
                    glyph: square,
                    ..page
                },
                &[],
            ),
            (
                "several batches of one show",
                Page {
                    content: "/X w 2 Tr /Pattern cs /Cell scn BT /F 9 Tf (abc) Tj ET",
                    cell: "0 0 5 5 re f",
                    ..page
                },
                &["graphics_state"],
            ),
            (
                "a show longer than a batch",
                content(&long),
                &["graphics_state"],
            ),
            (
                "a Type 3 show outside a text object",
                Page {
                    content: "/T 10 Tf (a) Tj",
                    glyph: square,
                    ..page
                },
                &["misplaced"],
            ),
            (
                "an invisible show",
                content("BT /F 9 Tf 3 Tr /X 0 0 1 9 9 Tm (a) Tj ET"),
                &[],
            ),
        ] {
            count(name, row, reasons);
        }
        // The record's place is the paint's, in the stream it is in.
        let form = Page {
            content: "/X cs /Form Do",
            form: FILL,
            ..page
        };
        let seen = count("a form", form, &["colour_space"]).repaired;
        let at = |of: Option<ifpdf_cos::ObjId>| of.map(|id| id.num);
        assert_eq!(
            (at(seen[0].stream), seen[0].offset),
            (Some(8), FILL.rfind('f'))
        );
        assert_eq!(
            (at(seen[0].cause_stream), seen[0].cause_offset),
            (Some(4), Some(0))
        );
        // The clip marks the paints after its operator, not its own.
        let clip = "/X 0 9 9 re 0 0 9 9 re W f 0 0 5 5 re f";
        let seen = count("a clip", content(clip), &["graphics_state"]).repaired;
        assert_eq!(
            (seen[0].offset, seen[0].cause_offset),
            (clip.rfind('f'), Some(0))
        );
        // A path with a broken number: the clip's mark, its cause the number.
        let clip = Page {
            content: "/X cs 0 0 9e0 9 re W n 0 g 0 0 5 5 re f",
            gs: true,
            ..page
        };
        let seen = count("a clip with a broken number", clip, &["graphics_state"]).repaired;
        assert_eq!(seen[0].cause_offset, clip.content.find("9e0"));
        // The box of a show is that of its glyphs: `/FontBBox` [0 0 10 10] by `/FontMatrix` 0.1
        // and size 10 at the text position.
        let glyph = Page {
            content: &format!("/X cs {show}"),
            glyph: square,
            ..page
        };
        let seen = count("a d1 glyph", glyph, &["colour_space"]).repaired;
        assert_eq!(seen[0].bounds, Some(rect(50.0, 60.0, 60.0, 70.0)));
        let two = Page {
            content: "BT /T 10 Tf /X 0 0 1 9 9 Tm (aa) Tj ET",
            glyph: square,
            ..page
        };
        let seen = count("a Type 3 show", two, &["text_state"]).repaired;
        assert_eq!(seen[0].bounds, Some(rect(0.0, 0.0, 10.0, 10.0)));
    }

    /// T1: each object painted with a colour `sc` or `SC` set in a space only `scn` and `SCN` take
    /// has a note, as long as the colour stays, with the place and the text of that operator's own
    /// warning; no other object has.
    #[test]
    fn colour_operator_notes() {
        const OTHER: &str = "9 9 9 9 re f";
        const BOTH: &str = "20 0 9 9 re B";
        let page = Page::default();
        // The streams, the notes (the stream and the text of the paint, those of its cause, the
        // family of the space), the reasons of the repairs.
        type Note<'a> = (u32, &'a str, u32, &'a str, &'a str);
        let rows: [(Page<'_>, &[Note<'_>], &[&str]); 7] = [
            (
                Page {
                    content: &format!("/Sep cs .5 sc {FILL} {OTHER} {STROKE}"),
                    ..page
                },
                &[
                    (4, FILL, 4, ".5 sc", "Separation"),
                    (4, OTHER, 4, ".5 sc", "Separation"),
                ],
                &[],
            ),
            (
                Page {
                    content: &format!("/Sep CS .5 SC {STROKE} {FILL} {BOTH}"),
                    ..page
                },
                &[
                    (4, STROKE, 4, ".5 SC", "Separation"),
                    (4, BOTH, 4, ".5 SC", "Separation"),
                ],
                &[],
            ),
            (
                Page {
                    content: &format!("/Sep cs .5 sc {FILL} .5 scn {OTHER}"),
                    ..page
                },
                &[(4, FILL, 4, ".5 sc", "Separation")],
                &[],
            ),
            (
                Page {
                    content: &format!("/Sep cs .5 sc {FILL} .7 sc {OTHER}"),
                    ..page
                },
                &[
                    (4, FILL, 4, ".5 sc", "Separation"),
                    (4, OTHER, 4, ".7 sc", "Separation"),
                ],
                &[],
            ),
            (
                Page {
                    content: "/Sep cs /Form Do /One cs /Form Do",
                    form: &format!(".5 sc {FILL}"),
                    ..page
                },
                &[
                    (8, FILL, 8, ".5 sc", "Separation"),
                    (8, FILL, 8, ".5 sc", "DeviceN"),
                ],
                &[],
            ),
            (
                Page {
                    content: &format!("/Sep cs 9e0 sc {FILL} /X sc {OTHER}"),
                    gs: true,
                    ..page
                },
                &[
                    (4, FILL, 4, "9e0 sc", "Separation"),
                    (4, OTHER, 4, "9e0 sc", "Separation"),
                ],
                &["operands", "colour"],
            ),
            (
                Page {
                    content: &format!("q /Sep cs .5 sc /Form Do Q {FILL}"),
                    form: OTHER,
                    ..page
                },
                &[(8, OTHER, 4, ".5 sc", "Separation")],
                &[],
            ),
        ];
        for (page, notes, repairs) in rows {
            let name = page.content;
            let seen = run(page);
            let at = |stream: u32, text: &str| {
                let content = if stream == 4 { page.content } else { page.form };
                content.find(text).expect("the text is in the stream")
            };
            let reasons: Vec<_> = seen.repaired.iter().map(|r| r.reason).collect();
            assert_eq!(reasons, repairs, "{name}: {:?}", seen.repaired);
            assert_eq!(seen.noted.len(), notes.len(), "{name}: {:?}", seen.noted);
            for (note, (stream, paint, cause_stream, cause, family)) in seen.noted.iter().zip(notes)
            {
                let (kind, bounds) = match *paint {
                    FILL => (Painted::Fill, rect(0.0, 0.0, 9.0, 9.0)),
                    OTHER => (Painted::Fill, rect(9.0, 9.0, 18.0, 18.0)),
                    // Half the line width 1 more on each side.
                    STROKE => (Painted::Stroke, rect(-0.5, -0.5, 9.5, 9.5)),
                    _ => (Painted::FillStroke, rect(19.5, -0.5, 29.5, 9.5)),
                };
                assert_eq!(
                    (note.reason, note.clause, note.kind, note.bounds),
                    (
                        "colour_operator",
                        Some("ISO 32000-2 8.6.8"),
                        kind,
                        Some(bounds)
                    ),
                    "{name}"
                );
                let place = |id: Option<ifpdf_cos::ObjId>, offset| (id.map(|id| id.num), offset);
                assert_eq!(
                    (
                        place(note.stream, note.offset),
                        place(note.cause_stream, note.cause_offset)
                    ),
                    (
                        (Some(*stream), Some(at(*stream, paint) + paint.len() - 1)),
                        (Some(*cause_stream), Some(at(*cause_stream, cause)))
                    ),
                    "{name}"
                );
                assert!(note.text.contains(family), "{name}: {note:?}");
                assert!(warned(&seen, note), "{name}: {note:?}");
            }
        }
    }

    /// T2: a form whose `/BBox` has no height has a note at its `Do`, with the box on the page; the
    /// repaired operand of a `Do` that draws nothing gives no record.
    #[test]
    fn empty_form_note() {
        let content = format!("q 1 0 0 1 10 20 cm 9e0 /Flat Do Q {FILL}");
        let seen = run(Page {
            content: &content,
            gs: true,
            ..Page::default()
        });
        assert!(seen.repaired.is_empty(), "{:?}", seen.repaired);
        assert!(seen.omitted.is_empty(), "{:?}", seen.omitted);
        let [note] = &seen.noted[..] else {
            panic!("{:?}", seen.noted);
        };
        assert_eq!(
            (note.reason, note.clause, note.kind, note.bounds),
            (
                "form_empty",
                Some("ISO 32000-2 8.10.2"),
                Painted::Form,
                Some(rect(10.0, 20.0, 60.0, 20.0))
            )
        );
        assert_eq!(note.object.map(|id| id.num), Some(15));
        assert_eq!(
            (note.stream, note.offset),
            (note.cause_stream, note.cause_offset)
        );
        assert!(warned(&seen, note), "{note:?} {:?}", seen.warnings);
    }

    /// The `pdf.content` notes of a painted object that are its repairs: each gives one record with
    /// its reason, its clause and the places of the paint and of the note; of an operator that
    /// paints nothing, and of a path no operator paints, none.
    #[test]
    fn content_notes_of_a_paint_are_records() {
        let (syntax, objects) = ("ISO 32000-2 7.8.2", "ISO 32000-2 8.2");
        // Two arrays past the elements of a line of operands: the first is dropped, and what is
        // left is the right count of operands.
        let heavy = format!("BT /F 9 Tf [1 {0}] [(a) {0}] TJ ET", "0 ".repeat(199));
        // The content, the painting operator, the cause, the reason and the clause.
        let rows: [(&str, &str, &str, &str, &str); 10] = [
            (&heavy, "[1 ", "TJ", "operands", syntax),
            ("7 /Image Do", "7 /Image Do", "7 /Image", "operands", syntax),
            (
                "BT /F 9 Tf 7 (a) Tj ET",
                "7 (a) Tj",
                "7 (a)",
                "operands",
                syntax,
            ),
            ("7 0 0 9 9 re f", "f", "7 0", "operands", syntax),
            (
                "7 BI /W 1 /H 1 /BPC 8 /CS /G ID x EI",
                "BI",
                "BI",
                "operands",
                syntax,
            ),
            (
                "BT BI /W 1 /H 1 /BPC 8 /CS /G ID x EI ET",
                "BI",
                "BI",
                "misplaced",
                objects,
            ),
            (
                "0 0 9 9 re BI /W 1 /H 1 /BPC 8 /CS /G ID x EI n",
                "BI",
                "BI",
                "misplaced",
                objects,
            ),
            (
                "0 0 9 9 re /Image Do n",
                "/Image",
                "/Image",
                "misplaced",
                objects,
            ),
            (
                "BI /W 1 /H 1 /BPC 8 /CS /G /D [0 1 0 1] ID x EI",
                "BI",
                "BI",
                "image_dict",
                "ISO 32000-2 8.9.7",
            ),
            (
                "/Long Do",
                "/Long",
                "/Long",
                "image_dict",
                "ISO 32000-2 8.9.5",
            ),
        ];
        for (content, paint, cause, reason, clause) in rows {
            let seen = run(Page {
                content,
                value_items: 200,
                ..Page::default()
            });
            let [record] = &seen.repaired[..] else {
                panic!("{content}: {:?}", seen.repaired);
            };
            assert_eq!(
                (record.reason, record.clause, record.code),
                (reason, Some(clause), "pdf.content"),
                "{content}"
            );
            assert_eq!(
                (record.offset, record.cause_offset),
                (content.rfind(paint), content.find(cause)),
                "{content}"
            );
            assert!(warned(&seen, record), "{content}: {record:?}");
        }
        for content in ["7 3 w 0 0 9 9 re f", "7 0 0 9 9 re n"] {
            let seen = run(Page {
                content,
                ..Page::default()
            });
            assert!(seen.repaired.is_empty(), "{content}: {:?}", seen.repaired);
        }
    }

    /// An incomplete code of a Type0 string is one record a show, not one a code; an invisible show
    /// gives none, to the next paint neither.
    #[test]
    fn an_incomplete_code_is_a_record_of_its_show() {
        let content =
            "BT /Wide 9 Tf [<004100> <004200>] TJ <00> Tj 3 Tr <004300> Tj ET 0 0 9 9 re f";
        let seen = run(Page {
            content,
            ..Page::default()
        });
        let records: Vec<_> = (seen.repaired.iter())
            .map(|record| (record.reason, record.clause, record.offset))
            .collect();
        let clause = Some("ISO 32000-2 7.8.2");
        let expected = ["[<0041", "<00> Tj"].map(|show| ("operands", clause, content.find(show)));
        assert_eq!(records, expected, "{:?}", seen.repaired);
        assert!(seen.repaired.iter().all(|record| warned(&seen, record)));
    }

    /// Whether the run gave the warning `note` is about: its code, its text, its place.
    fn warned(seen: &Records, note: &Repaired) -> bool {
        seen.warnings.iter().any(|warning| {
            warning.code == note.code
                && *warning.text == *note.text
                && warning.object == note.cause_stream
                && warning.offset == note.cause_offset
        })
    }

    fn rect(left: f64, bottom: f64, right: f64, top: f64) -> Rect {
        Rect {
            left,
            bottom,
            right,
            top,
        }
    }
}
