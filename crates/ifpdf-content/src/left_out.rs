//! The paints a run leaves out by name: a choice of the caller, empty by default.

use std::sync::Arc;

use crate::events::Span;
use crate::run::{Level, ScopeData};

/// The name of one paint of a page: its operator, and the `Do` operators above it. One copy of a
/// form placed many times is so named apart from the others.
///
/// A [`Sink`](crate::Sink) reads a name from the events of a run:
///
/// - **`operator`** is the last of [`Paint::spans`](crate::Paint::spans), equal to
///   [`Operator::span`](crate::Operator::span) of the same operator: from its first operand to the
///   end of its name, for an inline image from `BI` to `EI`. A `Do` is named by the span of its own
///   event.
/// - **`within`** holds the spans of the `Do`s whose forms are open: of each, the span of the `Do`
///   whose event came directly before [`Sink::enter`](crate::Sink::enter) with
///   [`Scope::Form`](crate::Scope::Form). A `Do` of an image, or a hidden one, is followed by no
///   `enter`, so a sink that remembers the last `Do` has to forget it at the next operator and at
///   [`Scope::Annotation`](crate::Scope::Annotation).
/// - **`annotation`** is the `index` of the annotation of [`Scope::Annotation`](crate::Scope::Annotation),
///   its place in `/Annots`. Its appearance stream is entered as a `Scope::Form` without a `Do` and
///   adds nothing to `within`. Two annotations may share one appearance stream, whose spans are then
///   equal: only this field tells their paints apart.
///
/// The operator is the smallest thing a name holds: where one paints several times (`B`, a long
/// `TJ`), all of it goes. An annotation without `/AP` whose appearance is made in pieces has spans
/// that start at 0 again in each, so one name may take several paints of that annotation.
///
/// What is painted inside a tiling pattern cell, a Type 3 glyph procedure or a soft mask group has no
/// name: it goes with the paint that uses it. A name built from the events inside one names nothing.
///
/// A name is good for one page of one document: after an edit the spans are others. The names for a
/// run come from a walk with the same settings: a render turns on
/// [`Interpreter::set_gs_reading`](crate::Interpreter::set_gs_reading) and by default
/// [`Interpreter::set_viewer_appearances`](crate::Interpreter::set_viewer_appearances), and a walk
/// without them misses paints it draws.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PaintName {
    // The order of the fields is the order of a set, by which a run finds the names of a frame
    // (`LeftOut`): do not change it.
    /// `None`: the page's own content.
    pub annotation: Option<usize>,
    /// The `Do`s above, the outermost first.
    pub within: Vec<Span>,
    pub operator: Span,
}

/// A set of names ([`PaintName`]): sorted, without repeats, shared by its clones. Two sets of the
/// same names are equal, whatever the order and the repeats they were collected from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaintNames(Arc<[PaintName]>);

impl PaintNames {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The names, sorted.
    pub fn names(&self) -> &[PaintName] {
        &self.0
    }
}

impl FromIterator<PaintName> for PaintNames {
    fn from_iter<I: IntoIterator<Item = PaintName>>(names: I) -> PaintNames {
        let mut names: Vec<PaintName> = names.into_iter().collect();
        names.sort_unstable();
        names.dedup();
        PaintNames(names.into())
    }
}

/// The names of a run, frame by frame.
///
/// Names of one annotation and of the same first `Do`s stand together in the sorted set, so those a
/// frame can meet are one range of it, and the names of the frame itself are its front.
#[derive(Debug)]
pub(crate) struct LeftOut {
    names: PaintNames,
    /// Beside each frame of the run.
    frames: Vec<Named>,
    /// The names of the form the running `Do` enters ([`LeftOut::narrow`]).
    form: Named,
    /// The operator being run is left out.
    pub(crate) now: bool,
}

/// The names a frame can meet: `from..to` of the set.
#[derive(Clone, Copy, Debug, Default)]
struct Named {
    /// The next name of the frame itself: those before it are of operators that are past.
    from: usize,
    to: usize,
    /// The `Do`s above the frame: its own names have as many.
    depth: usize,
}

impl LeftOut {
    /// `None` for the empty set.
    pub(crate) fn new(names: &PaintNames) -> Option<LeftOut> {
        (!names.is_empty()).then(|| LeftOut {
            names: names.clone(),
            frames: Vec::new(),
            form: Named::default(),
            now: false,
        })
    }

    /// A frame of `scope` is pushed. A pattern cell, a Type 3 glyph and a soft mask group have no
    /// names, and so none of the frames above one.
    pub(crate) fn enter(&mut self, scope: &ScopeData<'_>, level: Level) {
        let named = match scope {
            ScopeData::Page { .. } => self.of(None),
            ScopeData::Annotation { annotation, .. } => self.of(Some(annotation.index)),
            // An appearance stream: no `Do` entered it.
            ScopeData::Form { .. } if level == Level::Annotation => self.top(),
            ScopeData::Form { .. } => self.form,
            ScopeData::Pattern { .. } | ScopeData::Glyph { .. } | ScopeData::SoftMask { .. } => {
                Named::default()
            }
        };
        self.frames.push(named);
    }

    pub(crate) fn leave(&mut self) {
        self.frames.pop();
    }

    fn top(&self) -> Named {
        self.frames.last().copied().unwrap_or_default()
    }

    /// The names of the page's own content, or of an annotation.
    fn of(&self, annotation: Option<usize>) -> Named {
        let names = self.names.names();
        Named {
            from: names.partition_point(|name| name.annotation < annotation),
            to: names.partition_point(|name| name.annotation <= annotation),
            depth: 0,
        }
    }

    /// The names under the `Do` at `span` of the top frame, for the form it enters.
    pub(crate) fn narrow(&mut self, span: &Span) {
        let Named { from, to, depth } = self.top();
        let names = self.names.names().get(from..to).unwrap_or_default();
        // The names of the frame itself have no `Do` at `depth` and stand first.
        let at = |name: &PaintName| name.within.get(depth).cmp(&Some(span));
        self.form = Named {
            from: from + names.partition_point(|name| at(name).is_lt()),
            to: from + names.partition_point(|name| at(name).is_le()),
            depth: depth + 1,
        };
    }

    /// Whether the top frame names the operator at `span` ([`LeftOut::now`]). The spans of a frame
    /// only grow, since it reads one content forwards: no search, the names before `span` are past.
    pub(crate) fn ask(&mut self, span: &Span) {
        self.now = false;
        let Some(top) = self.frames.last_mut() else {
            return;
        };
        let names = self.names.names();
        while top.from < top.to
            && let Some(name) = names.get(top.from)
            && name.within.len() == top.depth
        {
            match name.operator.cmp(span) {
                std::cmp::Ordering::Less => top.from += 1,
                order => {
                    self.now = order.is_eq();
                    return;
                }
            }
        }
    }
}
