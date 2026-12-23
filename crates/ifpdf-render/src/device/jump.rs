//! What a served render of a prepared page asks of the device beside the calls it replays
//! ([`crate::prepared::replay`]).

use super::compose::CullOp;
use super::{CullFacts, Device};

impl CullFacts {
    /// Whether the paint is an image.
    pub(crate) fn image(&self) -> bool {
        self.kind == ifpdf_color::Kind::Image
    }
}

/// What the paints of a run of spans leave of the device's state where the window culls each
/// (S1-304 P1, D3).
#[derive(Default)]
pub(crate) struct Run {
    paints: u64,
    /// The facts of the last paint: the colour converter keeps its kind and black point.
    last: Option<CullFacts>,
    event: bool,
    erases: bool,
    op_seen: bool,
    /// The least `q` depth inside the run and the depth after it, from the depth before it.
    low: i64,
    net: i64,
}

impl Run {
    /// The run goes on with a paint of these facts, its span with these depths.
    pub(crate) fn add(&mut self, facts: CullFacts, low: i8, net: i8) {
        self.paints += 1;
        self.event |= facts.event;
        self.erases |= facts.erases;
        self.op_seen |= facts.op == CullOp::Sets;
        self.low = self.low.min(self.net + i64::from(low));
        self.net += i64::from(net);
        self.last = Some(facts);
    }
}

impl Device<'_> {
    /// Whether the window culls a paint of these facts by its box alone ([`Device::cull`]) after
    /// the paints of `run`.
    pub(crate) fn culls(&self, facts: &CullFacts, run: &Run) -> bool {
        self.image_cut.window
            && self.image_cut.misses(&facts.drawn)
            && (run.op_seen || self.facts_hold(facts))
    }

    /// Whether the paint of these facts, recorded in another window, has them in this one too.
    pub(crate) fn facts_hold(&self, facts: &CullFacts) -> bool {
        self.cull_op_holds(facts.op)
    }

    /// S1-304 P1 (D3): the effect of `run` at once, as [`Device::cull`] and the compositor's `q`
    /// and `Q` leave it paint by paint. An exact render: a rough one takes no prepared page, so no
    /// soft mask is touched here.
    pub(crate) fn pass_run(&mut self, run: &Run) {
        let Some(last) = run.last else {
            return;
        };
        self.leave_culled(&CullFacts {
            event: run.event,
            erases: run.erases,
            op: if run.op_seen {
                CullOp::Sets
            } else {
                CullOp::Free
            },
            ..last
        });
        self.pass_saves(run.low, run.net);
        self.sites.units += run.paints;
    }

    /// The number of exact Indexed numbers kept so far ([`Device::remember_index`]).
    pub(crate) fn exact_indices(&self) -> usize {
        self.exact_index.len()
    }

    /// Whether the run holds a refusal.
    pub(crate) fn has_error(&self) -> bool {
        self.error.is_some()
    }
}
