//! What of the Type 3 glyphs is visible in print: a second run over the pages, with the layers of
//! the document. [`crate::collect::Pass`] draws every layer, so by it alone a paint that nobody
//! sees makes a glyph transparent.
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ifpdf_content::{Flow, Interpreter, Operator, Options, Paint, PaintKind, Scope, Sink};
use ifpdf_model::{Document, Error, ObjId};

use crate::collect::Call;

/// `CharProcs` streams over the pages.
#[derive(Default)]
pub(crate) struct Seen {
    /// Entered from a visible opaque show that draws.
    shown: BTreeSet<ObjId>,
    /// With a visible paint that is transparent, by the rule of `Facts::soft`.
    soft: BTreeSet<ObjId>,
}

impl Seen {
    /// The glyph is shown, and all that is seen of it is opaque.
    pub(crate) fn opaque(&self, proc: ObjId) -> bool {
        self.shown.contains(&proc) && !self.soft.contains(&proc)
    }
}

/// The run over all pages, shared out among the cores, an interpreter for each page. `None`: a page
/// fails. The sets are unions, so the answer does not depend on the threads.
pub(crate) fn seen(doc: &Document, options: Options) -> Option<Seen> {
    let count = doc.page_count();
    let next = AtomicUsize::new(1);
    let failed = AtomicBool::new(false);
    let all = Mutex::new(Seen::default());
    let work = || {
        while !failed.load(Ordering::Relaxed) {
            let number = next.fetch_add(1, Ordering::Relaxed);
            if number > count {
                break;
            }
            match (page(doc, options, number), all.lock()) {
                (Ok(mut found), Ok(mut all)) => {
                    all.shown.append(&mut found.shown);
                    all.soft.append(&mut found.soft);
                }
                _ => failed.store(true, Ordering::Relaxed),
            }
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    // The calling thread works too, so threads that did not start leave no page out.
    let helpers = threads.min(count).saturating_sub(1);
    std::thread::scope(|scope| {
        for _ in 0..helpers {
            let started = std::thread::Builder::new().spawn_scoped(scope, work);
            if started.is_err() {
                break;
            }
        }
        work();
    });
    if failed.into_inner() {
        return None;
    }
    all.into_inner().ok()
}

fn page(doc: &Document, options: Options, number: usize) -> Result<Seen, Error> {
    let mut watch = Watch {
        doc,
        found: Seen::default(),
        calls: Vec::new(),
        pending: None,
        last_do: None,
    };
    if let Some(page) = doc.page(number) {
        Interpreter::new(doc, options)?
            .value
            .run(&page?, &mut watch)?;
    }
    Ok(watch.found)
}

struct Watch<'d> {
    doc: &'d Document,
    found: Seen,
    /// Open glyph calls.
    calls: Vec<Call>,
    /// The call of the show just drawn, and whether the show is visible.
    pending: Option<(Call, bool)>,
    /// Visibility of the last `Do`: its form is entered right after it.
    last_do: Option<bool>,
}

impl Sink for Watch<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}

    /// The shows are those that `Pass` meets.
    fn draws_broken_cmaps(&self) -> bool {
        true
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.last_do = (op.name == b"Do").then_some(op.visible);
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let Some(call) = self.calls.last_mut() {
            call.facts.soft |= paint.visible && call.soft(self.doc, paint);
        }
        if let PaintKind::Text { font, glyphs } = &paint.kind {
            let call = Call::shown(paint.state, font, glyphs);
            self.pending = call.map(|call| (call, paint.visible));
        }
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let visible = self.last_do.take().unwrap_or(true);
        if let Scope::Glyph { render, .. } = scope {
            let (mut call, visible) = self.pending.take().unwrap_or_default();
            call.render = *render;
            let (opaque, proc) = (visible && call.opaque, call.proc);
            self.calls.push(call);
            if opaque
                && let Some(proc) = proc
                && !self.calls.iter().any(|c| matches!(c.render, 3 | 7))
            {
                self.found.shown.insert(proc);
            }
        } else if let Some(call) = self.calls.last_mut() {
            call.facts.soft |= call.enter(scope) && visible;
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::Glyph { .. }) {
            if let Some(call) = self.calls.pop() {
                if let Some(proc) = call.proc.filter(|_| call.facts.soft) {
                    self.found.soft.insert(proc);
                }
                if let Some(outer) = self.calls.last_mut() {
                    outer.include(&call.facts);
                }
            }
        } else if let Some(call) = self.calls.last_mut() {
            call.leave();
        }
    }
}
