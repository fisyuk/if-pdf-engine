//! The names of the paints of a page, for the tests of `left_out` in the crates that take it.
use ifpdf_content::{Flow, Interpreter, Omitted, Operator, PaintName, Scope, Sink, Span};
use ifpdf_model::Document;

/// The names of the paints of page 1 in order, a `Do` before what it draws.
#[derive(Default)]
pub struct Names {
    last: Option<Span>,
    within: Vec<Span>,
    /// For each open form, whether a `Do` opened it.
    open: Vec<bool>,
    names: Vec<PaintName>,
}

impl Names {
    fn keep(&mut self, operator: Span) {
        self.names.push(PaintName {
            annotation: None,
            within: self.within.clone(),
            operator,
        });
    }

    pub fn of(doc: &Document) -> Vec<PaintName> {
        let read = Interpreter::new(doc, ifpdf_content::Options::default());
        let mut interpreter = read.expect("an interpreter").value;
        interpreter.set_gs_reading(true);
        let mut names = Names::default();
        let page = doc.page(1).expect("page 1").expect("page");
        interpreter.run(&page, &mut names).expect("a run");
        names.names
    }
}

impl Sink for Names {
    fn omitted(&mut self, _: Omitted) {}

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.last = (op.name == b"Do").then_some(op.span);
        if let Some(span) = self.last {
            self.keep(span);
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &ifpdf_content::Paint<'_>) -> Flow {
        self.keep(*paint.spans.last().expect("the span of the operator"));
        Flow::Continue
    }

    fn enter(&mut self, _: &Scope<'_>) -> Flow {
        let form = self.last.take();
        self.within.extend(form);
        self.open.push(form.is_some());
        Flow::Continue
    }

    fn leave(&mut self, _: &Scope<'_>) {
        if self.open.pop().expect("a region is open") {
            self.within.pop();
        }
    }
}
