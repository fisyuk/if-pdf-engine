//! The tint check of a target: whether a Separation or DeviceN space, at the components of a
//! paint, is painted through its tint function on the target and the function leaves fewer results
//! than outputs ([`Fault::FewResults`]). gs 10.08 stops on such a paint under `-dPDFSTOPONERROR`
//! on the devices that paint the colour through the tint function (measures `s1184`); the content
//! run asks the check there ([`ifpdf_content::TintCheck`]). Its second question: the fault of the
//! tint function at `cs` and `CS`.
//!

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use ifpdf_content::{ColorSpace, Src, TintCheck, TintWalk};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, Name, ObjId, Object, Step, Value};

use super::{Fault, Function, Node, Purse, Reader};
use crate::{Error, Limits, Reading};

/// The colourants a target paints through the tint function of their space.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TintTarget {
    /// Every colourant: a composite RGB or gray target, `txtwrite`, the `pdfwrite` check.
    Every,
    /// These colourants: a CMYK target without their plates paints them through the tint
    /// function (the colourants it lacks); the others have a plate. Inside a soft mask group
    /// every colourant (the `mask` of [`TintCheck::fewer`]).
    These(BTreeSet<Name>),
}

/// What the check keeps between calls: the functions parsed by place, the decompression budget
/// and the function steps left.
struct Kept {
    /// By the function's place: its object (an empty path) or, for a direct function, the object
    /// it lies in and the way inside it (a direct function is parsed once, not at each `cs`).
    ///
    functions: BTreeMap<(ObjId, Vec<Step>), Parsed>,
    memory: usize,
    work: Work,
    ops_left: u64,
}

/// The budget of a check that tells the arrays it goes through ([`TintWalk`]).
struct Telling<'w, 't> {
    work: &'w mut Work,
    walk: &'w mut TintWalk<'t>,
    /// The error of `walk`: that of the run, not of the function.
    refused: Option<ifpdf_model::Error>,
}

impl Purse for Telling<'_, '_> {
    const COUNTS: bool = false;

    fn work(&mut self) -> &mut Work {
        self.work
    }

    fn take(&mut self, _: usize) -> bool {
        true
    }

    fn walk(&mut self, list: &Value, elements: usize) -> Result<(), Error> {
        (self.walk)(list, elements).map_err(|error| {
            self.refused = Some(error.clone());
            Error::Pdf(error)
        })
    }
}

/// What a check that has run its questions passes on to a later check of the same document,
/// limits and target: the parses by place, their bytes and what is left of the decompression
/// budget. The function steps left are not in it: only a document of the stop variant spends
/// them.
#[derive(Clone)]
pub struct TintState {
    functions: BTreeMap<(ObjId, Vec<Step>), Parsed>,
    memory: usize,
    work: Work,
}

impl TintState {
    /// An estimate of the bytes the state holds: the functions by their own estimate, the places
    /// and the table.
    pub fn bytes(&self) -> u64 {
        let step = |step: &Step| match step {
            Step::Key(key) => key.name().as_bytes().len() + 16,
            Step::Index(_) => 0,
        };
        let row = std::mem::size_of::<((ObjId, Vec<Step>), Parsed)>();
        let places = (self.functions.keys())
            .map(|(_, path)| {
                row + path.capacity() * std::mem::size_of::<Step>()
                    + path.iter().map(step).sum::<usize>()
            })
            .sum::<usize>();
        self.memory.saturating_add(places) as u64
    }
}

/// The state of a live check of [`tint_check_from`].
pub struct TintHandle(Arc<Mutex<Kept>>);

impl TintHandle {
    /// A copy of the check's state now; `None` when its lock is poisoned.
    pub fn state(&self) -> Option<TintState> {
        let kept = self.0.lock().ok()?;
        Some(TintState {
            functions: kept.functions.clone(),
            memory: kept.memory,
            work: kept.work,
        })
    }
}

/// The parse of a tint function: the function, a function that does not parse (the clause of
/// its type, ISO 32000-2 7.10), or over a limit.
#[derive(Clone)]
enum Parsed {
    Sound(Arc<Function>),
    Broken(&'static str),
    Over,
}

/// The tint check of `target` within `limits`: `true` for a space of the document where a colourant of
/// the space is painted through the tint function on the target or inside a soft mask group
/// ([`painted`]) and the function,
/// parsed once per function place and evaluated at the components, gives
/// [`Fault::FewResults`]. A function that does not parse, does not fit the space (its inputs or
/// outputs) or is over a limit: `false`, the converter decides on it.
pub fn tint_check(limits: Limits, target: TintTarget) -> TintCheck {
    fewer_check(&Arc::new(Mutex::new(Kept::new(&limits))), limits, target)
}

/// [`tint_check`] with the second question: at `cs` and `CS` the fault of the tint function of a
/// Separation or DeviceN space, sharing the parse cache by function place, whatever the target: a
/// function that does not parse names the clause of its type (7.10.5 for type 4, 7.10.2 to 7.10.4
/// for types 0, 2, 3, else 7.10.1); fewer outputs than the alternate space's components name
/// 8.6.6.4. A function over a limit, or whose inputs do not fit the space: no fault (the
/// converter decides).
pub fn tint_check_faults(limits: Limits, target: TintTarget) -> TintCheck {
    tint_check_from(limits, target, None).0
}

/// [`tint_check_faults`] that starts from `state`, the state another check of the same document,
/// limits and target left, with the function steps of its own `limits`; `None`: afresh. The
/// handle copies the check's state out.
pub fn tint_check_from(
    limits: Limits,
    target: TintTarget,
    state: Option<TintState>,
) -> (TintCheck, TintHandle) {
    let mut start = Kept::new(&limits);
    if let Some(state) = state {
        start.functions = state.functions;
        start.memory = state.memory;
        start.work = state.work;
    }
    let kept = Arc::new(Mutex::new(start));
    let shared = Arc::clone(&kept);
    let check = fewer_check(&kept, limits, target).with_counted_fault(move |doc, space, walk| {
        let (tint, alternate) = match space {
            ColorSpace::Separation {
                tint, alternate, ..
            }
            | ColorSpace::DeviceN {
                tint, alternate, ..
            } => (tint, alternate),
            _ => return Ok(None),
        };
        let Ok(mut kept) = shared.lock() else {
            return Ok(None);
        };
        Ok(match kept.parsed(doc, &limits, tint, walk)? {
            Parsed::Broken(clause) => Some(format!(
                "tint function does not parse (ISO 32000-2 {clause})"
            )),
            Parsed::Sound(function) if function.outputs() < alternate.components() => {
                Some(format!(
                    "tint function has {} outputs, the alternate space {} components (ISO \
                     32000-2 8.6.6.4)",
                    function.outputs(),
                    alternate.components()
                ))
            }
            Parsed::Sound(_) | Parsed::Over => None,
        })
    });
    (check, TintHandle(kept))
}

//
fn fewer_check(kept: &Arc<Mutex<Kept>>, limits: Limits, target: TintTarget) -> TintCheck {
    let kept = Arc::clone(kept);
    TintCheck::counted(move |doc, space, components, mask, walk| {
        let (tint, alternate) = match space {
            ColorSpace::Separation {
                tint, alternate, ..
            }
            | ColorSpace::DeviceN {
                tint, alternate, ..
            } => (tint, alternate),
            _ => return Ok(false),
        };
        if !painted(space, &target, mask) {
            return Ok(false);
        }
        let Ok(mut kept) = kept.lock() else {
            return Ok(false);
        };
        let Parsed::Sound(function) = kept.parsed(doc, &limits, tint, walk)? else {
            return Ok(false);
        };
        if function.inputs() != components.len() || function.outputs() != alternate.components() {
            return Ok(false);
        }
        Ok(kept.fewer(&function, components))
    })
}

/// Whether a colourant of the Separation or DeviceN `space` is painted through the tint function
/// on `target`: every colourant, or one of the list; inside a soft mask group (`mask`) every
/// colourant on either target, the colour converted into the group's colour space (ISO 32000-2
/// §11.7.2); the special names `All` and `None` never (§8.6.6.4: no tint transform paints them),
/// a name cut to them at byte 0 is a colourant ([`ColorSpace::cut_name`]).
fn painted(space: &ColorSpace, target: &TintTarget, mask: bool) -> bool {
    let names = match space {
        ColorSpace::Separation { name, .. } => std::slice::from_ref(name),
        ColorSpace::DeviceN { names, .. } => names.as_slice(),
        _ => return false,
    };
    names.iter().enumerate().any(|(index, name)| {
        let special = matches!(name.as_bytes(), b"All" | b"None") && !space.cut_name(index);
        !special
            && match target {
                TintTarget::Every => true,
                TintTarget::These(list) => mask || list.contains(name),
            }
    })
}

impl Kept {
    fn new(limits: &Limits) -> Self {
        Kept {
            functions: BTreeMap::new(),
            memory: 0,
            work: Work::new(limits.decoded),
            ops_left: limits.function_ops,
        }
    }

    /// The parse of the tint function of `tint`: by place from the cache; the function of an
    /// inline image's space parsed at each call. A parse tells `walk` its arrays; an error of `walk`
    /// is not kept as an answer.
    fn parsed(
        &mut self,
        doc: &Document,
        limits: &Limits,
        tint: &Src,
        walk: &mut TintWalk<'_>,
    ) -> Result<Parsed, ifpdf_model::Error> {
        let node = match tint {
            Src::Value(value) => Node::Value(value.clone()),
            Src::Inline(object) => Node::Object(object.clone()),
        };
        let id = match &node {
            Node::Value(value) => match value.object() {
                Some(Object::Ref(id)) => Some((*id, Vec::new())),
                _ => Some((value.holder(), value.path().to_vec())),
            },
            Node::Object(_) => None,
        };
        if let Some(id) = &id
            && let Some(found) = self.functions.get(id)
        {
            return Ok(found.clone());
        }
        let mut purse = Telling {
            work: &mut self.work,
            walk,
            refused: None,
        };
        let mut reader = Reader {
            doc,
            limits,
            work: &mut purse,
            reading: Reading::Gs,
        };
        let parsed = match Function::parse(&mut reader, node.clone()) {
            Ok(Ok(function)) if function.memory() <= limits.cache => {
                Parsed::Sound(Arc::new(function))
            }
            Ok(Err(_)) => Parsed::Broken(type_clause(&mut reader, node)),
            _ => Parsed::Over,
        };
        if let Some(error) = purse.refused {
            return Err(error);
        }
        if let Some(id) = id {
            let memory = match &parsed {
                Parsed::Sound(function) => function.memory(),
                Parsed::Broken(_) | Parsed::Over => 64,
            };
            if self.memory.saturating_add(memory) > limits.cache {
                self.functions.clear();
                self.memory = 0;
            }
            self.memory += memory;
            self.functions.insert(id, parsed.clone());
        }
        Ok(parsed)
    }

    /// Whether `function` at `components` leaves fewer results than outputs; over the function
    /// steps left, `false`.
    fn fewer(&mut self, function: &Function, components: &[f64]) -> bool {
        let cost = function.cost();
        if cost > self.ops_left {
            return false;
        }
        self.ops_left -= cost;
        let input: Vec<f32> = components.iter().map(|&value| value as f32).collect();
        let mut output = vec![0f32; function.outputs()];
        matches!(
            function.eval(&input, &mut output, Reading::Gs),
            Err(Fault::FewResults)
        )
    }
}

/// The clause of the type of the function `node` that does not parse (ISO 32000-2 7.10): 7.10.2
/// to 7.10.5 for types 0, 2, 3, 4, else (no type, another type, not a dictionary) 7.10.1.
fn type_clause<P: Purse>(reader: &mut Reader<'_, P>, node: Node) -> &'static str {
    let kind = match reader.resolve(node) {
        Ok(Some(node)) => reader
            .integer(&node, b"FunctionType")
            .ok()
            .flatten()
            .flatten(),
        _ => None,
    };
    match kind {
        Some(0) => "7.10.2",
        Some(2) => "7.10.3",
        Some(3) => "7.10.4",
        Some(4) => "7.10.5",
        _ => "7.10.1",
    }
}
