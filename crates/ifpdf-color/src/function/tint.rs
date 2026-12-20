//! The tint check of a target (brief S1-184, D2): whether a Separation or DeviceN space, at the
//! components of a paint, is painted through its tint function on the target and the function
//! leaves fewer results than outputs ([`Fault::FewResults`]). gs 10.08 stops on such a paint under
//! `-dPDFSTOPONERROR` on the devices that paint the colour through the tint function (measures
//! `s1184`, `s1184_dev` of `docs/tasks/S1-184/measurements.md`); the content run asks the check
//! there ([`ifpdf_content::TintCheck`]). Its second question (brief S1-263 P5-4,
//! [`tint_check_faults`]): the fault of the tint function at `cs` and `CS`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use ifpdf_content::{ColorSpace, Src, TintCheck};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, Name, ObjId, Object, Step};

use super::{Fault, Function, Node, Reader};
use crate::{Limits, Reading};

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
    /// it lies in and the way inside it (brief S1-263 P5-4, the speed request `p5_speed`: a direct
    /// function is parsed once, not at each `cs`).
    functions: BTreeMap<(ObjId, Vec<Step>), Parsed>,
    memory: usize,
    work: Work,
    ops_left: u64,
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

/// [`tint_check`] with the second question (brief S1-263 P5-4): at `cs` and `CS` the fault of
/// the tint function of a Separation or DeviceN space, sharing the parse cache by function
/// place, whatever the target: a function that does not parse names the clause of its type
/// (7.10.5 for type 4, 7.10.2 to 7.10.4 for types 0, 2, 3, else 7.10.1); fewer outputs than the
/// alternate space's components name 8.6.6.4. A function over a limit, or whose inputs do not fit
/// the space: no fault (the converter decides).
pub fn tint_check_faults(limits: Limits, target: TintTarget) -> TintCheck {
    let kept = Arc::new(Mutex::new(Kept::new(&limits)));
    let shared = Arc::clone(&kept);
    fewer_check(&kept, limits, target).with_fault(move |doc, space| {
        let (tint, alternate) = match space {
            ColorSpace::Separation {
                tint, alternate, ..
            }
            | ColorSpace::DeviceN {
                tint, alternate, ..
            } => (tint, alternate),
            _ => return None,
        };
        let mut kept = shared.lock().ok()?;
        match kept.parsed(doc, &limits, tint) {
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
        }
    })
}

/// The S1-184 question over the cache `kept`.
fn fewer_check(kept: &Arc<Mutex<Kept>>, limits: Limits, target: TintTarget) -> TintCheck {
    let kept = Arc::clone(kept);
    TintCheck::new(move |doc, space, components, mask| {
        let (tint, alternate) = match space {
            ColorSpace::Separation {
                tint, alternate, ..
            }
            | ColorSpace::DeviceN {
                tint, alternate, ..
            } => (tint, alternate),
            _ => return false,
        };
        if !painted(space, &target, mask) {
            return false;
        }
        let Ok(mut kept) = kept.lock() else {
            return false;
        };
        let Some(function) = kept.function(doc, &limits, tint) else {
            return false;
        };
        if function.inputs() != components.len() || function.outputs() != alternate.components() {
            return false;
        }
        kept.fewer(&function, components)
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

    /// The tint function of `tint` where it parses within the limits.
    fn function(&mut self, doc: &Document, limits: &Limits, tint: &Src) -> Option<Arc<Function>> {
        match self.parsed(doc, limits, tint) {
            Parsed::Sound(function) => Some(function),
            Parsed::Broken(_) | Parsed::Over => None,
        }
    }

    /// The parse of the tint function of `tint`: by place from the cache; the function of an
    /// inline image's space parsed at each call.
    fn parsed(&mut self, doc: &Document, limits: &Limits, tint: &Src) -> Parsed {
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
            return found.clone();
        }
        let mut reader = Reader {
            doc,
            limits,
            work: &mut self.work,
            reading: Reading::Gs,
        };
        let parsed = match Function::parse(&mut reader, node.clone()) {
            Ok(Ok(function)) if function.memory() <= limits.cache => {
                Parsed::Sound(Arc::new(function))
            }
            Ok(Err(_)) => Parsed::Broken(type_clause(&mut reader, node)),
            _ => Parsed::Over,
        };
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
        parsed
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
fn type_clause(reader: &mut Reader<'_>, node: Node) -> &'static str {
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
