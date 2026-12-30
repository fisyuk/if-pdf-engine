//! The place of a run: the path of the operators that lead to it.
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ifpdf_content::Pos;

/// One level of the path. The order is the drawing order inside one region: its operators, then
/// the annotations, which only the page has.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum Step {
    Operator {
        /// `None`: the region of an own appearance, entered without an operator.
        at: Option<Pos>,
        /// The shows before this one at the same position: those of an own appearance all stand
        /// at the annotation dictionary.
        show: u32,
        /// 0: the operator itself; else the number of the pattern cell it runs, from 1, so the
        /// text of a cell follows the run the cell paints.
        cell: u32,
    },
    Annotation {
        /// In `/Annots`.
        index: usize,
        /// The pieces of an own appearance run one after another.
        piece: u32,
    },
}

/// A region and the regions around it. One node per executed region, shared by its runs: the
/// depth of the nesting does not multiply by them.
#[derive(Debug)]
pub(crate) struct Node {
    parent: Option<Arc<Node>>,
    depth: usize,
    step: Step,
}

impl Node {
    pub(crate) fn new(parent: Option<Arc<Node>>, step: Step) -> Arc<Node> {
        let depth = depth(parent.as_ref()) + 1;
        Arc::new(Node {
            parent,
            depth,
            step,
        })
    }
}

fn depth(node: Option<&Arc<Node>>) -> usize {
    node.map_or(0, |node| node.depth)
}

/// The place of a run on the page, ordered by drawing order: equal for the same show of the same
/// page whatever the options. The text of a pattern cell is the exception: it is listed once, under
/// the first object the chosen layers show with that pattern, so another choice of layers or of
/// [`Options::left_out`](crate::Options::left_out) can move it. So can that set move the texts of an
/// appearance the engine makes itself, which it counts. Meaningful only within one page of one opened document; not for storing.
#[derive(Clone, Debug)]
pub struct Place {
    nesting: Nesting,
    at: Step,
}

impl Place {
    pub(crate) fn new(region: Option<Arc<Node>>, at: Step) -> Place {
        Place {
            nesting: Nesting(region),
            at,
        }
    }

    /// What the run lies in: the page itself, or a form, a pattern cell or an annotation
    /// appearance at its place. Runs of one execution of a form share it.
    pub fn nesting(&self) -> Nesting {
        self.nesting.clone()
    }

    fn path(&self) -> Path<'_> {
        Path {
            at: Some(&self.at),
            node: self.nesting.0.as_ref(),
        }
    }
}

/// See [`Place::nesting`].
#[derive(Clone, Debug)]
pub struct Nesting(Option<Arc<Node>>);

impl Nesting {
    fn path(&self) -> Path<'_> {
        Path {
            at: None,
            node: self.0.as_ref(),
        }
    }
}

/// The steps of a path from the last one up.
struct Path<'a> {
    at: Option<&'a Step>,
    node: Option<&'a Arc<Node>>,
}

impl<'a> Iterator for Path<'a> {
    type Item = &'a Step;

    fn next(&mut self) -> Option<&'a Step> {
        self.at.take().or_else(|| {
            let node = self.node?;
            self.node = node.parent.as_ref();
            Some(&node.step)
        })
    }
}

impl Path<'_> {
    fn len(&self) -> usize {
        usize::from(self.at.is_some()) + depth(self.node)
    }

    /// Both paths go on through the same node, or both are at the page.
    fn joins(&self, other: &Path<'_>) -> bool {
        self.at.is_none()
            && other.at.is_none()
            && match (self.node, other.node) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
    }

    /// Step by step from the page: an operator comes before what it runs. The walk goes upwards,
    /// so the difference found last is the one that decides.
    fn order(mut self, mut other: Path<'_>) -> Ordering {
        let (a, b) = (self.len(), other.len());
        let mut found = a.cmp(&b);
        for _ in b..a {
            self.next();
        }
        for _ in a..b {
            other.next();
        }
        while !self.joins(&other) {
            let (Some(a), Some(b)) = (self.next(), other.next()) else {
                break;
            };
            found = a.cmp(b).then(found);
        }
        found
    }
}

/// The comparison traits of a type with `path()`.
macro_rules! ordered {
    ($type:ty) => {
        impl Ord for $type {
            fn cmp(&self, other: &Self) -> Ordering {
                self.path().order(other.path())
            }
        }
        impl PartialOrd for $type {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl PartialEq for $type {
            fn eq(&self, other: &Self) -> bool {
                self.cmp(other) == Ordering::Equal
            }
        }
        impl Eq for $type {}
        impl Hash for $type {
            fn hash<H: Hasher>(&self, state: &mut H) {
                for step in self.path() {
                    step.hash(state);
                }
            }
        }
    };
}

ordered!(Place);
ordered!(Nesting);
