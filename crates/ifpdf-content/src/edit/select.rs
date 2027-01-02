//! A list of chosen operators and objects: what a converter is to change, and the check that the
//! operators of the list are in the document.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Document, Error, ErrorKind, ObjId, Page};

use super::{
    Budget, Frame, Lookup, OpRecord, OpTarget, Steps, each_operator, inline_components, limits,
    page_content, scan,
};
use crate::events::Span;

/// A side of an operator that paints with two colours (`B`, `b`, a text in the modes 2 and 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// What the operator fills, in the colour for filling.
    Fill,
    /// What the operator strokes, in the colour for stroking.
    Stroke,
    /// The whole operator.
    Both,
}

/// A list of chosen operators and objects of a document: a converter that takes one changes these
/// and nothing else.
///
/// An operator is known by the place where it begins: the object of its stream and the offset in
/// the decoded stream ([`Span::from`], the first operand, or `BI` of an inline image). So a stream
/// that several pages have as a part of `/Contents`, each at another index, gives one item, and the
/// end of the span is not compared.
///
/// A list holds for the document as it is at the call. A converter that rewrites a stream moves
/// what stands behind its edit, so after a run the offsets of that stream are others: for a second
/// converter take the list from the document anew.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Selection {
    operators: BTreeMap<(ObjId, u64), Side>,
    objects: BTreeSet<ObjId>,
}

impl Selection {
    /// Adds the operator that begins where `span` does, with both sides.
    pub fn add_operator(&mut self, span: Span) {
        self.add_side(span, Side::Both);
    }

    /// Adds one side of the operator that begins where `span` does; the two sides together are
    /// [`Side::Both`]. Only a converter of colour asks for the side.
    pub fn add_side(&mut self, span: Span, side: Side) {
        self.operators
            .entry((span.from.stream.id(), span.from.offset))
            .and_modify(|known| {
                if *known != side {
                    *known = Side::Both;
                }
            })
            .or_insert(side);
    }

    /// Adds an indirect object.
    pub fn add_object(&mut self, id: ObjId) {
        self.objects.insert(id);
    }

    /// Whether the operator that begins at `offset` of the decoded stream `stream` is in the list.
    pub fn has_operator(&self, stream: ObjId, offset: u64) -> bool {
        self.operators.contains_key(&(stream, offset))
    }

    /// The side of the operator that is in the list; `None` for one that is not.
    pub fn side(&self, stream: ObjId, offset: u64) -> Option<Side> {
        self.operators.get(&(stream, offset)).copied()
    }

    /// Whether the object is in the list.
    pub fn has_object(&self, id: ObjId) -> bool {
        self.objects.contains(&id)
    }

    /// The operators of the list, each as its stream and offset, in ascending order.
    pub fn operators(&self) -> impl Iterator<Item = (ObjId, u64)> + '_ {
        self.operators.keys().copied()
    }

    /// The objects of the list in ascending order.
    pub fn objects(&self) -> impl Iterator<Item = ObjId> + '_ {
        self.objects.iter().copied()
    }

    /// Checks that each operator of the list is in the document and is one of `names`; the objects
    /// are not looked at.
    ///
    /// A part of `/Contents` is read within its page, since an operator may begin in one part and
    /// end in the next (ISO 32000-2, Table 31), and alone only if no page that has it can be read;
    /// any other stream is read alone. What cannot be read is passed over: an operator is bad only
    /// if no reading shows it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Argument`] with the stream and the offset of the first operator of the list that
    /// is not there or is of another kind; [`ErrorKind::Limit`] where a limit stops the reading.
    pub fn check_operators(&self, doc: &Document, names: &[&[u8]]) -> Result<(), Error> {
        let mut search = Search {
            names,
            wanted: BTreeMap::new(),
        };
        for (stream, offset) in self.operators() {
            let offsets = search.wanted.entry(stream).or_default();
            offsets.insert(offset, Found::Unread);
        }
        let mut in_page = BTreeSet::new();
        let mut lists = BTreeSet::new();
        for number in 1..=doc.page_count() {
            if search.wanted.is_empty() {
                return Ok(());
            }
            let Some(page) = readable(doc.page(number).transpose())?.flatten() else {
                continue;
            };
            let Some(parts) = readable(page.contents())? else {
                continue;
            };
            let parts: Vec<ObjId> = parts
                .value
                .iter()
                .map(|part| part.id().unwrap_or_else(|| part.holder()))
                .collect();
            if !parts.iter().any(|part| search.wanted.contains_key(part)) || lists.contains(&parts)
            {
                continue;
            }
            let here: BTreeSet<ObjId> = parts.iter().copied().collect();
            if readable(search.page(doc, &page, &here))?.is_some() {
                in_page.extend(here);
            }
            lists.insert(parts);
        }
        let alone: Vec<ObjId> = search
            .wanted
            .keys()
            .filter(|stream| !in_page.contains(stream))
            .copied()
            .collect();
        for stream in alone {
            let here = BTreeSet::from([stream]);
            let read = each_operator(doc, OpTarget::Stream(stream), &mut |record| {
                search.visit(&record, &here)
            });
            if readable(read)?.is_some() {
                search.nothing(&here);
            }
        }
        search.end()
    }
}

/// A reading that failed is passed over, `None`; a limit stays an error.
fn readable<T>(read: Result<T, Error>) -> Result<Option<T>, Error> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind == ErrorKind::Limit => Err(error),
        Err(_) => Ok(None),
    }
}

/// What the readings so far show at a place of the list.
enum Found {
    /// No reading came to the place.
    Unread,
    /// No operator begins there.
    Nothing,
    /// An operator of another kind: its name, cut to [`SHOWN`] bytes.
    Other(Vec<u8>),
}

/// The bytes of a name that a message shows.
const SHOWN: usize = 32;

/// The search for the operators of a list.
struct Search<'n> {
    names: &'n [&'n [u8]],
    /// The places not found yet, by stream; a stream without one is taken out.
    wanted: BTreeMap<ObjId, BTreeMap<u64, Found>>,
}

impl Search<'_> {
    /// Reads the page: `Ok` if its parts could be decoded. They are `here`.
    fn page(
        &mut self,
        doc: &Document,
        page: &Page<'_>,
        here: &BTreeSet<ObjId>,
    ) -> Result<(), Error> {
        let limits = limits(doc);
        let content = page_content(doc, page, &mut Budget::new(limits.decoded))?;
        let steps = Steps::new();
        let frame = Frame::page(page, &steps);
        let lookup = Lookup::Frame(&frame);
        let space = |object: &ifpdf_model::Object| inline_components(doc, &lookup, object);
        let (torn, stopped) = scan::records(&content, &limits.operands, &space, &mut |record| {
            self.visit(&record, here)
        });
        if !stopped {
            steps.check()?;
            // Behind a torn token nothing was read.
            if !torn {
                self.nothing(here);
            }
        }
        Ok(())
    }

    /// Takes one record of a reading of the streams `here`; `false` when nothing more is looked for
    /// in them.
    fn visit(&mut self, record: &OpRecord, here: &BTreeSet<ObjId>) -> bool {
        let from = record.span.from;
        let stream = from.stream.id();
        let Some(offsets) = self.wanted.get_mut(&stream) else {
            return true;
        };
        let Some(found) = offsets.get_mut(&from.offset) else {
            return true;
        };
        if !self.names.contains(&record.name.as_slice()) {
            let shown = record.name.iter().take(SHOWN).copied().collect();
            *found = Found::Other(shown);
            return true;
        }
        offsets.remove(&from.offset);
        if offsets.is_empty() {
            self.wanted.remove(&stream);
        }
        here.iter().any(|part| self.wanted.contains_key(part))
    }

    /// A whole reading of the streams `here` showed no operator at the places still not reached.
    fn nothing(&mut self, here: &BTreeSet<ObjId>) {
        for stream in here {
            for found in self.wanted.get_mut(stream).into_iter().flatten() {
                if matches!(found.1, Found::Unread) {
                    *found.1 = Found::Nothing;
                }
            }
        }
    }

    /// The error of the first place that no reading showed.
    fn end(self) -> Result<(), Error> {
        let first = self.wanted.into_iter().find_map(|(stream, offsets)| {
            offsets
                .into_iter()
                .next()
                .map(|(offset, found)| (stream, offset, found))
        });
        let Some((stream, offset, found)) = first else {
            return Ok(());
        };
        let what = match found {
            Found::Unread => "the stream cannot be read up to there".to_string(),
            Found::Nothing => "no operator begins there".to_string(),
            Found::Other(name) => {
                let names: Vec<_> = self
                    .names
                    .iter()
                    .map(|name| String::from_utf8_lossy(name))
                    .collect();
                format!(
                    "the operator there is {}, not {}",
                    String::from_utf8_lossy(&name),
                    names.join(", ")
                )
            }
        };
        Err(Error {
            kind: ErrorKind::Argument,
            message: format!(
                "stream {} {}, offset {offset}: {what}",
                stream.num, stream.r#gen
            ),
            object: Some(stream),
            offset: usize::try_from(offset).ok(),
        })
    }
}
