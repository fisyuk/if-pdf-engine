//! PDF functions 0, 2, 3, 4 by the gs rules. A common module for colour conversion (R5),
//! shadings (R9) and transparency (R10).
//!
//!
//! **Parse** ([`Function::parse`]): the dictionary numbers are read as gs does (`Real::gs`, §5.1),
//! integers go to float; the creation checks of §3, §3.1–§3.4 and F1–F3. The result is `Ok(Ok)` a
//! function, `Ok(Err)` a creation error ([`Broken`]: gs does not set the space, §2.3 item 5), `Err`
//! a read error or a limit ([`crate::Error`]).
//!
//! **Evaluation** ([`Function::eval`]) is in float by the steps of §3.1–§3.4; one rounding in the
//! type 0 interpolation (`f32::mul_add`). An evaluation error is [`Fault`] (the paint is cancelled,
//! §2.3 item 5). The work is [`Function::cost`]: an estimate from above that the caller subtracts
//! from the `function_ops` remainder before the evaluation.
//!
//! **Reading** [`Reading`]: `Gs` is as the reference, with quirks (the [`Quirks`] marks for the
//! warnings of R16); `Standard` is only the rollbacks of table A2 marked 'std.'.
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use ifpdf_model::filter::Work;
use ifpdf_model::{Document, ObjId, Object, Value};

use crate::{BY_STANDARD, Error, Limits, Reading};

mod calc;
mod sampled;
mod tint;

pub use calc::Program;
#[doc(hidden)]
pub use tint::{TintHandle, TintState, TintTarget, tint_check, tint_check_faults, tint_check_from};

/// The largest number of inputs and outputs of a function (§3).
const MAX_DIMENSION: usize = 64;

/// The cost of a call of a function of any type beside what it computes ([`Function::cost`]).
const CALL: u64 = 16;

/// The cost of an interpolation node beside the steps of reading its sample.
const NODE: u64 = 4;

/// The cost of `libm::pow`: of type 2 and of the operator `exp`.
const POWER: u64 = 32;

/// The steps [`Function::extent`] takes for a function visited, beside one for each output: the
/// lists it makes cost about as much as this many samples read.
const VISIT: u64 = 64;

/// Shared step budget for [`Function::fault_free_unit`]; the quirk walk of
/// [`Function::quiet_unit`] has another of the same size.
const FAULT_FREE_BUDGET: usize = 16_384;

/// A function creation error: gs complains and does not set the space (§2.3 item 5). The kind is a
/// short string without file data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Broken(pub &'static str);

/// An evaluation error (§2.3 item 5, §3.4): the paint is cancelled. Each kind is its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Fault {
    /// `div`, `idiv`, `mod` by 0; `idiv` of the smallest integer by −1.
    DivideByZero,
    /// `sqrt` of a negative; `ln`, `log` of a negative; `atan` of 0 and 0.
    Undefined,
    /// The type 4 stack exceeds 256.
    StackOverflow,
    /// Fewer operands than needed.
    StackUnderflow,
    /// An invalid operand type.
    Type,
    /// An invalid operand of `copy`, `index`, `roll`.
    Range,
    /// Fewer results than outputs.
    FewResults,
    /// A boolean result.
    BoolResult,
    /// A non-finite result where §3 does not describe it.
    NotFinite,
}

impl Fault {
    /// The kind for the warning text.
    pub fn name(self) -> &'static str {
        match self {
            Fault::DivideByZero => "division by 0",
            Fault::Undefined => "value is undefined (sqrt, ln, log, atan)",
            Fault::StackOverflow => "type 4 stack exceeds 256",
            Fault::StackUnderflow => "fewer operands than needed",
            Fault::Type => "invalid operand type",
            Fault::Range => "invalid operand of copy, index or roll",
            Fault::FewResults => "fewer results than outputs",
            Fault::BoolResult => "boolean result",
            Fault::NotFinite => "non-finite result",
        }
    }
}

/// Table functions inside a function: there is a cubic one (`/Order 3` after the `/Size` < 4
/// rule), a cubic one with a non-default `/Encode`, more than 8 outputs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tables {
    pub cubic: bool,
    pub cubic_encode: bool,
    pub wide: bool,
}

impl Tables {
    pub fn join(self, other: Tables) -> Tables {
        Tables {
            cubic: self.cubic || other.cubic,
            cubic_encode: self.cubic_encode || other.cubic_encode,
            wide: self.wide || other.wide,
        }
    }
}

/// The gs quirks met in parsing or evaluation: the caller writes warnings by them. Bit flags.
///
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct Quirks(u16);

impl Quirks {
    /// Type 2 without `/N`: N = 0 (`pdf.content`).
    pub const NO_EXPONENT: Quirks = Quirks(1);
    /// Type 4: an unknown operator of 8 letters is executed as `truncate` (`pdf.content`).
    pub const EIGHT_LETTERS: Quirks = Quirks(2);
    /// Type 0 `/Order 3` with a non-default `/Encode`: by the standard `/Encode` is in effect, gs
    /// does not take it into account (C1, `pdf.by_standard`).
    pub const ORDER3_ENCODE: Quirks = Quirks(4);
    /// Type 3: an input exactly on a `/Bounds` boundary is by the standard the right subfunction,
    /// gs takes the left one (C2, `pdf.by_standard`).
    pub const BOUNDARY: Quirks = Quirks(8);
    /// Type 4: a number longer than 16 characters, with a leading `+` or an integer beyond 32 bits
    /// is by the standard read whole, gs cuts, refuses or wraps it.
    pub const LONG_NUMBER: Quirks = Quirks(16);
    /// Type 4: an input outside `/Domain` is by the standard clamped, gs does not clamp (C4, F4,
    /// `pdf.by_standard`).
    pub const DOMAIN4: Quirks = Quirks(32);
    /// Type 3 or 4: an output outside its own `/Range` is by the standard clamped, gs does not
    /// clamp (C3, F1, §3.4, `pdf.by_standard`).
    pub const RANGE: Quirks = Quirks(64);
    /// Type 4: the condition from a boolean `not` is by the standard the logical negation, in gs
    /// `not` is bitwise over 0/1 and `true not` is true (C5, V2, `pdf.by_standard`).
    pub const NOT_BOOL: Quirks = Quirks(128);
    /// Type 4: `and`, `or`, `xor` of a boolean with an integer on top are over the integers 0/1, as
    /// gs does (V4, `pdf.content`).
    pub const BOOL_INT: Quirks = Quirks(256);
    /// Type 4: `if` or `ifelse` without procedures is skipped, as gs does (V4, `pdf.content`).
    pub const BARE_IF: Quirks = Quirks(512);
    /// Type 3 or 4: an output ±∞ (`ln 0`, `log 0`, overflow) is by the standard an error
    /// (§7.10.5.2), in gs it passes on; as gs does, without clamping to `/Range` (`pdf.content`).
    pub const INFINITE: Quirks = Quirks(1024);
    /// Type 0 `/Order 3` with `/Size` less than 4 on all inputs: by the standard `/Order 3` has no
    /// effect, linear interpolation (ISO 32000-1 §7.10.2), gs computes a cubic (`pdf.by_standard`).
    /// Only where the gs cubic differs from the straight line: there is an input with `/Size` 3.
    ///
    pub const ORDER3_SMALL: Quirks = Quirks(2048);
    /// Type 0 `/Order 3` with `/Size` less than 4 on only some of the inputs: the standard (ISO
    /// 32000-1 §7.10.2) reads two ways, `/Order 3` has no effect at all or only along those inputs;
    /// as gs does, a cubic along all inputs (`pdf.gs_reading`).
    ///
    pub const ORDER3_MIXED: Quirks = Quirks(4096);
    /// Type 0 `/Order 3` (after the `/Size` < 4 rule): there is a node whose value after `/Decode`
    /// is outside `/Range`. By the standard (ISO 32000-1 §7.10.2) only the interpolation result is
    /// clamped; gs clamps the nodes before it (`pdf.by_standard`).
    ///
    pub const ORDER3_DECODE: Quirks = Quirks(8192);

    pub const NONE: Quirks = Quirks(0);

    /// The union of flags (for constants).
    pub const fn union(self, other: Quirks) -> Quirks {
        Quirks(self.0 | other.0)
    }

    pub fn contains(self, other: Quirks) -> bool {
        self.0 & other.0 == other.0 && other.0 != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The flags one by one, in ascending order.
    pub fn each(self) -> impl Iterator<Item = Quirks> {
        (0..16)
            .map(|bit| Quirks(1 << bit))
            .filter(move |flag| self.0 & flag.0 != 0)
    }

    /// The code and the warning text of a flag.
    pub fn warning(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Quirks::NO_EXPONENT => (
                "pdf.content",
                "type 2 function without /N (the standard requires the key): N = 0, C1 everywhere",
            ),
            Quirks::EIGHT_LETTERS => (
                "pdf.content",
                "type 4 function: unknown operator of 8 letters: executed as truncate",
            ),
            Quirks::ORDER3_ENCODE => (
                BY_STANDARD,
                "by the standard (ISO 32000-1 §7.10.2): /Encode of a type 0 function with /Order 3 is in effect",
            ),
            Quirks::ORDER3_SMALL => (
                BY_STANDARD,
                "by the standard (ISO 32000-1 §7.10.2): /Order 3 of a type 0 function with /Size less than 4 has no effect: linear interpolation",
            ),
            Quirks::ORDER3_MIXED => (
                "pdf.gs_reading",
                "standard (ISO 32000-1 §7.10.2): /Order 3 of a type 0 function with /Size less than 4 has no effect on some of the inputs at all, or only along those inputs; read as a cubic along all inputs",
            ),
            Quirks::ORDER3_DECODE => (
                BY_STANDARD,
                "by the standard (ISO 32000-1 §7.10.2): for a type 0 function with /Order 3 a node after /Decode outside /Range: only the interpolation result is clamped to /Range",
            ),
            Quirks::BOUNDARY => (
                BY_STANDARD,
                "by the standard (ISO 32000-1 §7.10.4): an input at a /Bounds boundary of a type 3 function takes the right subfunction",
            ),
            Quirks::LONG_NUMBER => (
                BY_STANDARD,
                "by the standard (ISO 32000-2 §7.10.5.2, §7.3.3): a type 4 program number is read whole, with its sign",
            ),
            Quirks::DOMAIN4 => (
                BY_STANDARD,
                "by the standard (ISO 32000-1 §7.10.1, Table 38): a type 4 function input outside /Domain is clamped",
            ),
            Quirks::RANGE => (
                BY_STANDARD,
                "by the standard (ISO 32000-1 §7.10.1, Table 38): a type 3 or 4 function output outside its /Range is clamped",
            ),
            Quirks::NOT_BOOL => (
                BY_STANDARD,
                "by the standard (ISO 32000-1 §7.10.5.1): not of a boolean in a type 4 function is the logical negation",
            ),
            Quirks::BOOL_INT => (
                "pdf.content",
                "type 4 function: and, or or xor of a boolean with an integer (standard: a type error): over the integers 0/1",
            ),
            Quirks::BARE_IF => (
                "pdf.content",
                "type 4 function: if or ifelse without procedures (standard: an error): skipped",
            ),
            Quirks::INFINITE => (
                "pdf.content",
                "type 3 or 4 function: output ±∞ (standard: an evaluation error, ISO 32000-1 §7.10.5.2): no clamping to /Range",
            ),
            _ => return None,
        })
    }
}

impl std::ops::BitOr for Quirks {
    type Output = Quirks;
    fn bitor(self, other: Quirks) -> Quirks {
        Quirks(self.0 | other.0)
    }
}

impl std::ops::BitOrAssign for Quirks {
    fn bitor_assign(&mut self, other: Quirks) {
        self.0 |= other.0;
    }
}

/// A parsed function.
#[derive(Debug)]
pub struct Function {
    /// `/Domain`: 2·m numbers.
    domain: Vec<f32>,
    /// `/Range`: 2·n numbers, if given.
    range: Option<Vec<f32>>,
    inputs: usize,
    outputs: usize,
    kind: Kind,
    /// The parse quirks (static).
    quirks: Quirks,
    cost: u64,
    memory: usize,
    /// The height of the tree of type 3 subfunctions (a leaf is 0): a repeat of an already parsed
    /// subfunction deeper than the first time is checked against `function_depth` the same way as a
    /// new parse.
    height: usize,
    /// [`Function::tables`] and [`Function::lattice`] of the tree, made at the parse: the parts
    /// are shared, and a walk without a memory of them visits one as often as there are paths to
    /// it.
    tables: Tables,
    lattice: bool,
    /// The work of checking the nodes of the cubic table functions of the tree (the function itself
    /// and the type 3 subfunctions; a shared subfunction once): sample reads at outputs where the
    /// `/Decode` interval goes beyond `/Range`, and the steps of the `/Functions` walk; 0 means no
    /// check is needed. The check goes at the first evaluation, its work is in [`Function::cost`]
    /// before it (into the `function_ops` count).
    scan: u64,
    /// The result of the check: there is a node after `/Decode` outside `/Range` (the
    /// `ORDER3_DECODE` quirk).
    outside: OnceLock<bool>,
}

#[derive(Debug)]
enum Kind {
    Sampled(sampled::Sampled),
    Exponential {
        c0: Vec<f32>,
        c1: Vec<f32>,
        n: f32,
    },
    Stitching {
        functions: Vec<Arc<Function>>,
        bounds: Vec<f32>,
        /// The largest of `bounds` up to each, where they do not ascend: the search needs an
        /// ascending list ([`segment`]).
        rising: Option<Vec<f32>>,
        encode: Vec<f32>,
    },
    Calculator(Program),
}

/// A value node: a file value or an object of an embedded dictionary.
#[derive(Clone, Debug)]
pub enum Node {
    Value(Value),
    Object(Object),
}

impl Node {
    fn object(&self) -> Option<&Object> {
        match self {
            Node::Value(value) => value.object(),
            Node::Object(object) => Some(object),
        }
    }

    fn id(&self) -> Option<ObjId> {
        match self {
            Node::Value(value) => value.id(),
            Node::Object(_) => None,
        }
    }

    /// The length of an array.
    fn len(&self) -> usize {
        match self.object() {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        }
    }
}

/// What an object read from the file, or a function parsed, takes from a [`Budget`], beside
/// [`READ_ITEM`] for each item: in decoded bytes, which cost about a nanosecond each.
pub const READ_OBJECT: usize = 1024;

/// What an array item or a dictionary pair takes, of an object read or of an array gone through: a
/// pair parses in some 300 ns, an array item in 30 to 40, a byte decodes in up to 1.8.
///
pub const READ_ITEM: usize = 256;

/// What a [`Reader`] takes its work from: a [`Work`], which counts the bytes decompressed alone,
/// or a [`Budget`], which the objects read are taken from too.
pub trait Purse {
    /// Whether [`Purse::take`] takes anything.
    const COUNTS: bool;

    fn work(&mut self) -> &mut Work;

    /// Takes `amount` for what was read; `false`, and nothing is left: it was not there.
    fn take(&mut self, amount: usize) -> bool;

    /// The array `list` of the file is about to be gone through, `elements` of it. An error ends the
    /// parse. By default nothing counts it.
    fn walk(&mut self, _list: &Value, _elements: usize) -> Result<(), Error> {
        Ok(())
    }
}

impl Purse for Work {
    const COUNTS: bool = false;

    fn work(&mut self) -> &mut Work {
        self
    }

    fn take(&mut self, _: usize) -> bool {
        true
    }
}

/// A [`Work`] that also pays for the reading: each object resolved, whatever its kind, and each
/// function parsed costs [`READ_OBJECT`]; each item of such an object, and of an array of numbers
/// or functions gone through, [`READ_ITEM`]. It is taken right after the read, so at most one
/// object is read past the end of it; there the parse ends with the limit `decoded`.
pub struct Budget<'w>(pub &'w mut Work);

impl Purse for Budget<'_> {
    const COUNTS: bool = true;

    fn work(&mut self) -> &mut Work {
        self.0
    }

    fn take(&mut self, amount: usize) -> bool {
        let left = self.0.left().checked_sub(amount);
        *self.0 = Work::new(left.unwrap_or(0));
        left.is_some()
    }
}

/// Function reading: the document, the limits, the decompression budget of the page.
pub struct Reader<'a, P = Work> {
    pub doc: &'a Document,
    pub limits: &'a Limits,
    /// The counter of the bytes of the page decompressed by colour conversion (`Limits::decoded`);
    /// a [`Budget`] of it counts the reading too.
    pub work: &'a mut P,
    pub reading: Reading,
}

impl<P: Purse> Reader<'_, P> {
    /// The value after dereferencing; a reference to a missing one — `None`.
    pub(crate) fn resolve(&mut self, node: Node) -> Result<Option<Node>, Error> {
        match node.object() {
            Some(Object::Ref(id)) => Ok(self.read(*id)?.map(Node::Value)),
            _ => Ok(Some(node)),
        }
    }

    /// An object of the file.
    fn read(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        let found = self.doc.value(id).map_err(Error::Pdf);
        let read = found.as_ref().ok().and_then(Option::as_ref);
        self.take(READ_OBJECT, read.map_or(0, Value::items))?;
        found
    }

    /// Takes `fixed` and `items` items from a [`Budget`].
    fn take(&mut self, fixed: usize, items: usize) -> Result<(), Error> {
        let amount = fixed.saturating_add(items.saturating_mul(READ_ITEM));
        match self.work.take(amount) {
            true => Ok(()),
            false => Err(Error::Limit {
                what: "decoded",
                need: amount as u64,
                limit: self.limits.decoded as u64,
            }),
        }
    }

    /// Tells the purse that `count` elements of `list` are about to be gone through.
    fn walk(&mut self, list: &Node, count: usize) -> Result<(), Error> {
        match list {
            Node::Value(value) => self.work.walk(value, count),
            Node::Object(_) => Ok(()),
        }
    }

    /// Reads the objects behind the references in `object`, down to `depth` levels in it: those
    /// of a filter chain, which `ifpdf-cos` resolves by itself, so that a [`Budget`] pays for them.
    /// One that is broken ends nothing here.
    fn read_chain(&mut self, object: &Object, depth: usize) -> Result<(), Error> {
        match object {
            Object::Ref(id) => match self.read(*id) {
                Ok(Some(value)) => match value.object() {
                    Some(Object::Ref(_)) | None => Ok(()),
                    Some(object) => self.read_chain(object, depth),
                },
                Ok(None) | Err(Error::Pdf(_)) => Ok(()),
                Err(error) => Err(error),
            },
            Object::Array(items) if depth > 0 => {
                (items.iter()).try_for_each(|item| self.read_chain(item, depth - 1))
            }
            Object::Dict(dict) if depth > 0 => {
                (dict.iter()).try_for_each(|(_, item)| self.read_chain(item, depth - 1))
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn key(&mut self, node: &Node, key: &[u8]) -> Result<Option<Node>, Error> {
        let child = match node {
            Node::Value(value) => value.key(key).map(Node::Value),
            Node::Object(object) => object
                .as_dict()
                .and_then(|dict| dict.get(key))
                .cloned()
                .map(Node::Object),
        };
        match child {
            Some(child) => self.resolve(child),
            None => Ok(None),
        }
    }

    pub(crate) fn item(&mut self, node: &Node, index: usize) -> Result<Option<Node>, Error> {
        match Self::entry(node, index) {
            Some(child) => self.resolve(child),
            None => Ok(None),
        }
    }

    /// An array element as it is written: a reference stays a reference.
    fn entry(node: &Node, index: usize) -> Option<Node> {
        match node {
            Node::Value(value) => value.item(index).map(Node::Value),
            Node::Object(Object::Array(items)) => items.get(index).cloned().map(Node::Object),
            Node::Object(_) => None,
        }
    }

    /// A numeric array of a key in float (§5.1); `Ok(None)` — no key; `Ok(Some(Err))` — not a
    /// numeric array.
    fn numbers(&mut self, node: &Node, key: &[u8]) -> Result<Option<Option<Vec<f32>>>, Error> {
        let Some(array) = self.key(node, key)? else {
            return Ok(None);
        };
        if !matches!(array.object(), Some(Object::Array(_))) {
            return Ok(Some(None));
        }
        let count = array.len();
        self.take(0, count)?;
        self.walk(&array, count)?;
        let mut out = Vec::with_capacity(count.min(1024));
        for index in 0..count {
            match self.item(&array, index)?.as_ref().and_then(Node::object) {
                Some(object) => match float(object) {
                    Some(value) => out.push(value),
                    None => return Ok(Some(None)),
                },
                None => return Ok(Some(None)),
            }
        }
        Ok(Some(Some(out)))
    }

    fn integer(&mut self, node: &Node, key: &[u8]) -> Result<Option<Option<i64>>, Error> {
        Ok(self.key(node, key)?.map(|found| match found.object() {
            Some(Object::Int(value)) => Some(*value),
            _ => None,
        }))
    }

    /// Unpacking a function or table stream with a budget of `need` bytes: `need` greater than the
    /// remainder of `decoded` — the limit before unpacking; a stream longer than `need` — the first
    /// `need` bytes, the excess has no effect (as in gs, measurement V5). `ifpdf-cos` stops unpacking
    /// only with a budget error and gives the output in portions: the budget is `need` +
    /// [`DECODE_SLACK`] + [`Reader::filter_bytes`] (not more than the remainder of `decoded`), beyond
    /// `need` nothing is copied. Portions before the error total less than `need` (a predictor row
    /// longer than the slack) — an error, not truncated data. A stream without a filter chain ([`raw`])
    /// is not unpacked — the beginning of the data is copied. The debit is by fact ([`owe`]): from
    /// `decoded` goes not less than the copied amount, including for a chain that `ifpdf-cos` allowed
    /// to be empty (`/Filter null` through a reference), and what was given out before a budget error
    /// (`ifpdf-cos` does not debit it) — as with images.
    ///
    pub(crate) fn decode(
        &mut self,
        node: &Node,
        need: usize,
        what: &'static str,
    ) -> Result<Vec<u8>, Error> {
        self.decode_measured(node, need, what).map(|(data, _)| data)
    }

    /// The filter bytes of the PNG rows of `need` bytes: `ifpdf-cos` counts them in the budget, one
    /// before each row (ISO 32000-2, 7.4.4.4), so a table of many short rows gives out more than its
    /// samples. At most `need` for each predictor of the chain, of [`FILTERS`] at most.
    ///
    fn filter_bytes(&mut self, node: &Node, need: usize) -> Result<usize, Error> {
        let Some(parms) = self.key(node, b"DecodeParms")? else {
            return Ok(0);
        };
        let mut rows = 0usize;
        match parms.object() {
            Some(Object::Array(items)) => {
                for index in 0..items.len().min(FILTERS) {
                    if let Some(item) = self.item(&parms, index)?
                        && let Some(row) = predictor_row(self, &item)?
                    {
                        rows = rows.saturating_add(need.div_ceil(row));
                    }
                }
            }
            _ => {
                if let Some(row) = predictor_row(self, &parms)? {
                    rows = need.div_ceil(row);
                }
            }
        }
        Ok(rows)
    }

    /// [`Reader::decode`] and how many bytes the unpacking gave out until the end of the stream or
    /// a budget error: more than the data length — the stream is longer than `need` (or longer than
    /// the remainder of `decoded`).
    pub(crate) fn decode_measured(
        &mut self,
        node: &Node,
        need: usize,
        what: &'static str,
    ) -> Result<(Vec<u8>, usize), Error> {
        let Node::Value(value) = node else {
            return Ok((Vec::new(), 0));
        };
        let Some(stream) = value.stream() else {
            return Ok((Vec::new(), 0));
        };
        if need > self.work.work().left() {
            return Err(Error::Limit {
                what: "decoded",
                need: need as u64,
                limit: self.limits.decoded as u64,
            });
        }
        if P::COUNTS {
            // An array of dictionaries whose values are references is the deepest chain.
            for part in [
                &b"Filter"[..],
                b"DecodeParms",
                b"F",
                b"FFilter",
                b"FDecodeParms",
            ] {
                if let Some(part) = stream.dict.get(part) {
                    self.read_chain(part, 2)?;
                }
            }
        }
        let raw = raw(stream);
        let whole = if raw {
            stream.data.len()
        } else {
            need.saturating_add(DECODE_SLACK)
                .saturating_add(self.filter_bytes(node, need)?)
        };
        // The budget is cut by the remainder of `decoded`: a budget error before `need` bytes is
        // the `decoded` limit of the page, not a corrupted stream.
        let clipped = !raw && whole > self.work.work().left();
        let budget = if raw {
            whole
        } else {
            whole.min(self.work.work().left())
        };
        let before = self.work.work().left();
        let mut data = Vec::with_capacity(need.min(1 << 20));
        let mut produced = 0usize;
        let result = self.doc.decode(stream, budget, self.work.work(), |block| {
            produced += block.len();
            let room = need - data.len();
            data.extend_from_slice(block.get(..room.min(block.len())).unwrap_or_default());
        });
        let _ = what;
        match result {
            Ok(_) => {
                owe(self.work.work(), before, data.len());
                Ok((data, produced))
            }
            Err(error) if error.kind == ifpdf_model::ErrorKind::Limit => {
                owe(self.work.work(), before, produced);
                if data.len() == need {
                    // The budget is exhausted beyond `need`: the stream is longer.
                    Ok((data, produced.max(need + 1)))
                } else if clipped {
                    Err(Error::Limit {
                        what: "decoded",
                        need: (self.limits.decoded.saturating_sub(before)).saturating_add(need)
                            as u64,
                        limit: self.limits.decoded as u64,
                    })
                } else {
                    Err(Error::Pdf(error))
                }
            }
            Err(error) => Err(Error::Pdf(error)),
        }
    }
}

/// Bytes of a predictor row without its filter byte (ISO 32000-2, Table 8), when `parms` name a
/// PNG predictor.
fn predictor_row<P: Purse>(
    reader: &mut Reader<'_, P>,
    parms: &Node,
) -> Result<Option<usize>, Error> {
    let predictor = reader.integer(parms, b"Predictor")?.flatten();
    if predictor.is_none_or(|predictor| predictor < 10) {
        return Ok(None);
    }
    let mut bits = 1usize;
    for (key, default) in [
        (&b"Colors"[..], 1),
        (b"BitsPerComponent", 8),
        (b"Columns", 1),
    ] {
        let value = reader.integer(parms, key)?.flatten().unwrap_or(default);
        bits = bits.saturating_mul(usize::try_from(value).unwrap_or(1).max(1));
    }
    Ok(Some(bits.div_ceil(8)))
}

/// A stream without a filter chain: there is no `/Filter` key, it is `null` or `[]` (directly). A
/// value by reference is not resolved: such a stream is counted as filtered, and the debit by fact
/// ([`owe`]) covers it too.
pub(crate) fn raw(stream: &ifpdf_model::Stream) -> bool {
    match stream.dict.get(b"Filter") {
        None | Some(Object::Null) => true,
        Some(Object::Array(items)) => items.is_empty(),
        Some(_) => false,
    }
}

/// Debit from the remainder of `decoded` what `ifpdf-cos` did not debit: in total from `before` not
/// less than `bytes` (a copy of a stream without a filter, what was given out before a budget
/// error). The remainder does not go below 0: the caller checks the excess.
pub(crate) fn owe(work: &mut Work, before: usize, bytes: usize) {
    let charged = before.saturating_sub(work.left());
    let owed = bytes.saturating_sub(charged);
    *work = Work::new(work.left().saturating_sub(owed));
}

/// Entries of `/DecodeParms` read for [`Reader::filter_bytes`].
const FILTERS: usize = 8;

/// The slack of the unpacking budget beyond the needed: a portion of the `ifpdf-cos` output is up
/// to 8 KiB (the buffer of FlateDecode and of the stages, `crates/ifpdf-cos/src/filter.rs`,
/// `filter/flate.rs`), a stage without Flate has also a not yet given out buffer of up to 8 KiB and
/// an LZW record of up to 4 KiB.
pub(crate) const DECODE_SLACK: usize = 64 << 10;

/// A dictionary number in float (§5.1): a real is read as gs does, an integer — into float.
pub(crate) fn float(object: &Object) -> Option<f32> {
    match object {
        Object::Int(value) => Some(*value as f32),
        Object::Real(real) => Some(real.gs().0),
        _ => None,
    }
}

/// A checked product: overflow — `None`.
pub(crate) fn product(values: impl IntoIterator<Item = u64>) -> Option<u64> {
    values
        .into_iter()
        .try_fold(1u64, |acc, value| acc.checked_mul(value))
}

/// The state of one parse: the function objects on the path from the root (a reference cycle — a
/// creation error); parsed sub-function objects — a repeated reference takes the ready `Arc` and
/// does not parse the subtree anew (otherwise k references per level × d levels — k^d nodes from a
/// file of kilobytes); the memory estimate of unique nodes — not more than `Limits::cache`,
/// checked before parsing each new node (direct nestings grow too).
#[derive(Default)]
struct Parse {
    chain: Vec<ObjId>,
    done: BTreeMap<ObjId, Arc<Function>>,
    memory: usize,
}

impl Parse {
    /// Add `bytes` to the parse memory estimate; beyond `cache` — `Limit`.
    fn charge(&mut self, bytes: usize, limits: &Limits) -> Result<(), Error> {
        self.memory = self.memory.saturating_add(bytes);
        if self.memory > limits.cache {
            return Err(Error::Limit {
                what: "cache",
                need: self.memory as u64,
                limit: limits.cache as u64,
            });
        }
        Ok(())
    }
}

impl Function {
    /// The parse of the function `node`. The nesting of subfunctions and procedures is not more
    /// than `function_depth`; the parse memory estimate is not more than `cache`. A reader with a
    /// [`Budget`] pays for what is read, also where the function turns out broken.
    pub fn parse<P: Purse>(
        reader: &mut Reader<'_, P>,
        node: Node,
    ) -> Result<Result<Function, Broken>, Error> {
        let mut parse = Parse::default();
        Self::parse_at(reader, node, 0, &mut parse)
    }

    /// A type 3 subfunction: an object already parsed in this parse is the same `Arc` (`fresh` =
    /// false), with the same depth check that a new parse would give. A reference to one is
    /// answered before it is resolved: the object is not read again.
    fn parse_shared<P: Purse>(
        reader: &mut Reader<'_, P>,
        node: Node,
        depth: usize,
        parse: &mut Parse,
    ) -> Result<Result<(Arc<Function>, bool), Broken>, Error> {
        let known = match node.object() {
            Some(Object::Ref(id)) if parse.done.contains_key(id) => Some(*id),
            _ => None,
        };
        let node = match known {
            Some(_) => node,
            None => {
                let Some(node) = reader.resolve(node)? else {
                    return Ok(Err(Broken("no subfunction")));
                };
                // An edited object can be a reference itself.
                let Some(node) = reader.resolve(node)? else {
                    return Ok(Err(Broken("no function")));
                };
                node
            }
        };
        let id = known.or_else(|| node.id());
        if let Some(found) = id.and_then(|id| parse.done.get(&id)) {
            let need = depth.saturating_add(found.height);
            if need > reader.limits.function_depth {
                return Err(Error::Limit {
                    what: "function_depth",
                    need: need as u64,
                    limit: reader.limits.function_depth as u64,
                });
            }
            return Ok(Ok((Arc::clone(found), false)));
        }
        let function = match Self::parse_at(reader, node, depth, parse)? {
            Ok(function) => Arc::new(function),
            Err(broken) => return Ok(Err(broken)),
        };
        if let Some(id) = id {
            parse.done.insert(id, Arc::clone(&function));
        }
        Ok(Ok((function, true)))
    }

    fn parse_at<P: Purse>(
        reader: &mut Reader<'_, P>,
        node: Node,
        depth: usize,
        parse: &mut Parse,
    ) -> Result<Result<Function, Broken>, Error> {
        if depth > reader.limits.function_depth {
            return Err(Error::Limit {
                what: "function_depth",
                need: depth as u64,
                limit: reader.limits.function_depth as u64,
            });
        }
        let Some(node) = reader.resolve(node)? else {
            return Ok(Err(Broken("no function")));
        };
        if let Some(id) = node.id() {
            if parse.chain.contains(&id) {
                return Ok(Err(Broken("reference cycle of subfunctions")));
            }
            parse.chain.push(id);
        }
        reader.take(READ_OBJECT, 0)?;
        // A node goes into the estimate before parsing; after parsing — its final memory (with the
        // new sub-functions, without repeats).
        let before = parse.memory;
        let parsed = match parse.charge(std::mem::size_of::<Function>(), reader.limits) {
            Ok(()) => Self::parse_node(reader, &node, depth, parse),
            Err(error) => Err(error),
        };
        if node.id().is_some() {
            parse.chain.pop();
        }
        let parsed = parsed?;
        if let Ok(function) = &parsed {
            let charged = parse.memory.saturating_sub(before);
            parse.memory = before;
            parse.charge(function.memory.max(charged), reader.limits)?;
        }
        Ok(parsed)
    }

    fn parse_node<P: Purse>(
        reader: &mut Reader<'_, P>,
        node: &Node,
        depth: usize,
        parse: &mut Parse,
    ) -> Result<Result<Function, Broken>, Error> {
        let is_dict = match node {
            Node::Value(value) => value.dict().is_some(),
            Node::Object(object) => object.as_dict().is_some(),
        };
        if !is_dict {
            return Ok(Err(Broken("function is neither a dictionary nor a stream")));
        }
        let kind = match reader.integer(node, b"FunctionType")? {
            Some(Some(kind @ (0 | 2 | 3 | 4))) => kind,
            _ => return Ok(Err(Broken("invalid /FunctionType"))),
        };
        let domain = match reader.numbers(node, b"Domain")? {
            Some(Some(domain)) => domain,
            _ => return Ok(Err(Broken("no /Domain"))),
        };
        if domain.is_empty() || domain.len() % 2 != 0 || domain.len() / 2 > MAX_DIMENSION {
            return Ok(Err(Broken("length of /Domain")));
        }
        if domain
            .chunks(2)
            .any(|pair| matches!(pair, [lo, hi] if lo > hi))
        {
            return Ok(Err(Broken("left end of /Domain is greater than the right")));
        }
        let range = match reader.numbers(node, b"Range")? {
            None => None,
            Some(Some(range)) if !range.is_empty() && range.len() % 2 == 0 => Some(range),
            Some(_) => return Ok(Err(Broken("invalid /Range"))),
        };
        // Table 38 requires min ≤ max; gs on an inverted pair complains and does not build the
        // space — rule (3): a function creation error, as for `/Domain`.
        //
        if range.as_ref().is_some_and(|range| {
            range
                .chunks(2)
                .any(|pair| matches!(pair, [lo, hi] if lo > hi))
        }) {
            return Ok(Err(Broken("left end of /Range is greater than the right")));
        }
        if range
            .as_ref()
            .is_some_and(|range| range.len() / 2 > MAX_DIMENSION)
        {
            return Ok(Err(Broken("more than 64 outputs")));
        }
        let inputs = domain.len() / 2;
        let base = Function {
            domain,
            range,
            inputs,
            outputs: 0,
            kind: Kind::Exponential {
                c0: Vec::new(),
                c1: Vec::new(),
                n: 0.0,
            },
            quirks: Quirks::NONE,
            cost: CALL,
            memory: 0,
            height: 0,
            tables: Tables::default(),
            lattice: false,
            scan: 0,
            outside: OnceLock::new(),
        };
        let parsed = match kind {
            0 => sampled::parse(reader, node, base)?,
            2 => Self::exponential(reader, node, base)?,
            3 => Self::stitching(reader, node, base, depth, parse)?,
            _ => calc::parse(reader, node, base)?,
        };
        Ok(parsed.map(|mut function| {
            (function.tables, function.lattice) = match &function.kind {
                Kind::Sampled(sampled) => (sampled.tables(), sampled.lattice()),
                Kind::Stitching { functions, .. } => functions
                    .iter()
                    .fold((Tables::default(), false), |(tables, lattice), f| {
                        (tables.join(f.tables), lattice || f.lattice)
                    }),
                _ => (Tables::default(), false),
            };
            function.memory = function.memory.saturating_add(
                std::mem::size_of::<Function>()
                    + 4 * function.domain.len()
                    + function.range.as_ref().map_or(0, |range| 4 * range.len()),
            );
            function
        }))
    }

    /// Type 2 (§3.2, F2).
    fn exponential<P: Purse>(
        reader: &mut Reader<'_, P>,
        node: &Node,
        mut base: Function,
    ) -> Result<Result<Function, Broken>, Error> {
        if base.inputs != 1 {
            return Ok(Err(Broken(
                "type 2 function does not have exactly one input",
            )));
        }
        let c0 = match reader.numbers(node, b"C0")? {
            None => vec![0.0],
            Some(Some(c0)) => c0,
            Some(None) => return Ok(Err(Broken("invalid /C0"))),
        };
        let c1 = match reader.numbers(node, b"C1")? {
            None => vec![1.0],
            Some(Some(c1)) => c1,
            Some(None) => return Ok(Err(Broken("invalid /C1"))),
        };
        if c0.len() != c1.len() || c0.is_empty() || c0.len() > MAX_DIMENSION {
            return Ok(Err(Broken("lengths of /C0 and /C1 differ")));
        }
        if base
            .range
            .as_ref()
            .is_some_and(|range| range.len() != 2 * c0.len())
        {
            return Ok(Err(Broken(
                "length of /Range does not match the number of outputs",
            )));
        }
        let n = match reader.key(node, b"N")? {
            Some(found) => match found.object().and_then(float) {
                Some(n) => n,
                None => return Ok(Err(Broken("/N is not a number"))),
            },
            None => match reader.reading {
                Reading::Gs => {
                    base.quirks |= Quirks::NO_EXPONENT;
                    0.0
                }
                Reading::Standard => return Ok(Err(Broken("no /N"))),
            },
        };
        base.outputs = c0.len();
        // The power is raised once for all outputs; `libm::pow` returns its input at once at N 1.
        let power = if n == 1.0 { 0 } else { POWER };
        base.cost = CALL + power + c0.len() as u64;
        base.memory = 8 * c0.len();
        base.kind = Kind::Exponential { c0, c1, n };
        Ok(Ok(base))
    }

    /// Type 3 (§3.3, F1).
    fn stitching<P: Purse>(
        reader: &mut Reader<'_, P>,
        node: &Node,
        mut base: Function,
        depth: usize,
        parse: &mut Parse,
    ) -> Result<Result<Function, Broken>, Error> {
        if base.inputs != 1 {
            return Ok(Err(Broken(
                "type 3 function does not have exactly one input",
            )));
        }
        let Some(list) = reader.key(node, b"Functions")? else {
            return Ok(Err(Broken("no /Functions")));
        };
        if !matches!(list.object(), Some(Object::Array(_))) {
            return Ok(Err(Broken("/Functions is not an array")));
        }
        let count = list.len();
        reader.take(0, count)?;
        let bounds = match reader.numbers(node, b"Bounds")? {
            Some(Some(bounds)) => bounds,
            _ => return Ok(Err(Broken("no /Bounds"))),
        };
        let encode = match reader.numbers(node, b"Encode")? {
            Some(Some(encode)) => encode,
            _ => return Ok(Err(Broken("no /Encode"))),
        };
        if count == 0 || bounds.len() + 1 != count || encode.len() != 2 * count {
            return Ok(Err(Broken(
                "lengths of /Bounds, /Encode and /Functions do not match",
            )));
        }
        reader.walk(&list, count)?;
        let mut functions = Vec::with_capacity(count.min(1024));
        let mut outputs = None;
        let mut cost = 0u64;
        let mut scan = 0u64;
        let mut height = 0usize;
        // Own arrays and pointers to sub-functions; a repeated sub-function adds no memory.
        let mut memory = 4 * (bounds.len() + encode.len()) + 8 * count;
        for index in 0..count {
            let Some(child) = Reader::<P>::entry(&list, index) else {
                return Ok(Err(Broken("no subfunction")));
            };
            let (function, fresh) = match Self::parse_shared(reader, child, depth + 1, parse)? {
                Ok(found) => found,
                Err(broken) => return Ok(Err(broken)),
            };
            if function.inputs != 1 {
                return Ok(Err(Broken(
                    "type 3 subfunction does not have exactly one input",
                )));
            }
            match outputs {
                None => outputs = Some(function.outputs),
                Some(outputs) if outputs != function.outputs => {
                    return Ok(Err(Broken(
                        "subfunctions have different numbers of outputs",
                    )));
                }
                Some(_) => {}
            }
            cost = cost.max(function.cost);
            height = height.max(function.height.saturating_add(1));
            if fresh {
                memory = memory.saturating_add(function.memory);
                // The check of the nodes of a shared sub-function runs once (its `OnceLock`): the
                // work — at the first appearance in the parse.
                scan = scan.saturating_add(function.scan);
            }
            base.quirks |= function.quirks;
            functions.push(function);
        }
        base.outputs = outputs.unwrap_or(0);
        if base
            .range
            .as_ref()
            .is_some_and(|range| range.len() != 2 * base.outputs)
        {
            return Ok(Err(Broken(
                "length of /Range does not match the number of outputs",
            )));
        }
        base.cost = cost.saturating_add(CALL);
        // The walk of sub-functions during the check — one step per element of `/Functions`.
        base.scan = if scan > 0 {
            scan.saturating_add(count as u64)
        } else {
            0
        };
        let rising = rising(&bounds);
        base.memory = memory.saturating_add(rising.as_ref().map_or(0, |list| 4 * list.len()));
        base.height = height;
        base.kind = Kind::Stitching {
            functions,
            bounds,
            rising,
            encode,
        };
        Ok(Ok(base))
    }

    pub fn inputs(&self) -> usize {
        self.inputs
    }

    pub fn outputs(&self) -> usize {
        self.outputs
    }

    /// `/Domain`: pairs by inputs, `f32`.
    ///
    pub fn domain(&self) -> &[f32] {
        &self.domain
    }

    /// The parse quirks (static). `ORDER3_DECODE` is not here: the first and every following
    /// evaluation returns it (the node check is at the first, [`Function::cost`]).
    pub fn quirks(&self) -> Quirks {
        self.quirks
    }

    /// An estimate from above of the work of one evaluation, in units of about a nanosecond,
    /// the price of a cheap operator of type 4. A call of any type is [`CALL`] and:
    ///
    ///
    /// - type 0: the interpolation nodes × outputs × ([`NODE`] and the steps of reading a sample).
    ///   The nodes are 2^m for `/Order 1` and 4^m for `/Order 3`, m being the inputs of a `/Size`
    ///   above 1;
    /// - type 2: 1 an output, and [`POWER`] once at an `/N` other than 1;
    /// - type 3: the largest cost of a subfunction;
    /// - type 4: the operators, of all branches: 1 each, a dearer one by its class (`calc.rs`).
    ///
    /// Before the first evaluation also the work of checking the `/Order 3` nodes: the caller
    /// subtracts it from the `function_ops` remainder before the scan of samples.
    ///
    pub fn cost(&self) -> u64 {
        if self.scan > 0 && self.outside.get().is_none() {
            self.cost.saturating_add(self.scan)
        } else {
            self.cost
        }
    }

    /// Whether the tree has a cubic table function with a node after `/Decode` outside `/Range`
    /// (the `ORDER3_DECODE` quirk): the scan of samples is at the first request, for a stitching
    /// function that of all subfunctions, for each shared one once (its `OnceLock`); the work is in
    /// [`Function::cost`] (`scan`: the samples of each subfunction once and the steps of the
    /// `/Functions` walk).
    fn order3_outside(&self) -> bool {
        if self.scan == 0 {
            return false;
        }
        *self.outside.get_or_init(|| match &self.kind {
            Kind::Sampled(sampled) => sampled.node_outside_range(),
            Kind::Stitching { functions, .. } => functions
                .iter()
                .fold(false, |acc, f| f.order3_outside() | acc),
            _ => false,
        })
    }

    /// The memory estimate of a parsed function in bytes (the cache).
    pub fn memory(&self) -> usize {
        self.memory
    }

    /// Evaluation: `input` is m inputs, `output` is n outputs. The result is the quirks met in the
    /// evaluation (a type 3 boundary, a type 4 input outside `/Domain`, an output outside `/Range`
    /// of type 3 and 4), or an evaluation error.
    pub fn eval(
        &self,
        input: &[f32],
        output: &mut [f32],
        reading: Reading,
    ) -> Result<Quirks, Fault> {
        if input.len() < self.inputs || output.len() < self.outputs {
            return Err(Fault::StackUnderflow);
        }
        let mut quirks = Quirks::NONE;
        if self.order3_outside() {
            quirks |= Quirks::ORDER3_DECODE;
        }
        match &self.kind {
            Kind::Sampled(sampled) => sampled.eval(&self.domain, input, output)?,
            Kind::Exponential { c0, c1, n } => self.eval_exponential(c0, c1, *n, input, output)?,
            Kind::Stitching {
                functions,
                bounds,
                rising,
                encode,
            } => {
                let bounds = (&bounds[..], rising.as_deref().unwrap_or(bounds));
                quirks |= self.eval_stitching(functions, bounds, encode, input, output, reading)?;
            }
            Kind::Calculator(program) => {
                quirks |= program.eval(&self.domain, self.range.as_deref(), input, output)?;
            }
        }
        if output.iter().take(self.outputs).any(|value| value.is_nan()) {
            return Err(Fault::NotFinite);
        }
        if !matches!(self.kind, Kind::Calculator(_))
            && output
                .iter()
                .take(self.outputs)
                .any(|value| !value.is_finite())
        {
            return Err(Fault::NotFinite);
        }
        Ok(quirks)
    }

    /// [`Function::eval`] of a function of one input at each of `inputs`: the outputs of the k-th
    /// at `k * stride` of `outputs`. `told` is given the quirks of each evaluation that has any, in
    /// order. After a fault the outputs are not to be read. What does not change from one input to
    /// the next, the segment of type 3 and the ends of type 2, is taken once for many.
    pub fn eval_run(
        &self,
        inputs: &[f32],
        (outputs, stride): (&mut [f32], usize),
        reading: Reading,
        told: &mut dyn FnMut(Quirks),
    ) -> Result<(), Fault> {
        if self.inputs != 1 || stride < self.outputs || outputs.len() < inputs.len() * stride {
            return Err(Fault::StackUnderflow);
        }
        match &self.kind {
            Kind::Exponential { c0, c1, n } => {
                self.exponential_run(c0, c1, *n, inputs, (outputs, stride))
            }
            Kind::Stitching {
                functions,
                bounds,
                rising,
                encode,
            } if self.range.is_none() && self.scan == 0 => {
                let bounds = (&bounds[..], rising.as_deref().unwrap_or(bounds));
                let out = (outputs, stride);
                self.stitching_run(functions, bounds, encode, inputs, out, reading, told)
            }
            _ => (inputs.iter())
                .zip(outputs.chunks_exact_mut(stride.max(1)))
                .try_for_each(|(&x, out)| {
                    let quirks = self.eval(&[x], out, reading)?;
                    if !quirks.is_empty() {
                        told(quirks);
                    }
                    Ok(())
                }),
        }
    }

    /// [`Function::eval_exponential`] of [`Function::eval_run`], with its check of the outputs.
    fn exponential_run(
        &self,
        c0: &[f32],
        c1: &[f32],
        n: f32,
        inputs: &[f32],
        (outputs, stride): (&mut [f32], usize),
    ) -> Result<(), Fault> {
        let ends: Vec<(f64, f64)> = (c0.iter().zip(c1).take(self.outputs))
            .map(|(&a, &b)| (f64::from(a), f64::from(b - a)))
            .collect();
        let power = |x: f32| {
            let x = f64::from(clamp(x, &self.domain, 0));
            // These powers are exact or rounded once: the same bits.
            if n == 1.0 {
                x
            } else if n == 2.0 {
                x * x
            } else if n == 0.5 && x > 0.0 {
                x.sqrt()
            } else {
                libm::pow(x, f64::from(n))
            }
        };
        let mut finite = true;
        let pixels = inputs.iter().zip(outputs.chunks_exact_mut(stride.max(1)));
        if let (Ok(ends), 4) = (<[(f64, f64); 4]>::try_from(&ends[..]), stride) {
            for (&x, out) in pixels {
                let r = power(x);
                let value = ends.map(|(a, step)| (a + r * step) as f32);
                finite &= value.iter().fold(true, |all, v| all & v.is_finite());
                out.copy_from_slice(&value);
            }
        } else {
            for (&x, out) in pixels {
                let r = power(x);
                for (slot, &(a, step)) in out.iter_mut().zip(&ends) {
                    *slot = (a + r * step) as f32;
                    finite &= slot.is_finite();
                }
            }
        }
        let Some(range) = &self.range else {
            return if finite {
                Ok(())
            } else {
                Err(Fault::NotFinite)
            };
        };
        // The clamp comes before the check.
        for out in outputs.chunks_exact_mut(stride.max(1)).take(inputs.len()) {
            for (j, slot) in out.iter_mut().take(self.outputs).enumerate() {
                *slot = clamp(*slot, range, j);
                if !slot.is_finite() {
                    return Err(Fault::NotFinite);
                }
            }
        }
        Ok(())
    }

    /// [`Function::eval_stitching`] of [`Function::eval_run`], without a `/Range` of its own: the
    /// neighbours in one segment go to its subfunction together. An input outside `/Domain`, on a
    /// bound or not a number goes alone by [`Function::eval`].
    #[allow(clippy::too_many_arguments)]
    fn stitching_run(
        &self,
        functions: &[Arc<Function>],
        (bounds, rising): (&[f32], &[f32]),
        encode: &[f32],
        inputs: &[f32],
        (outputs, stride): (&mut [f32], usize),
        reading: Reading,
        told: &mut dyn FnMut(Quirks),
    ) -> Result<(), Fault> {
        let at = |list: &[f32], k: usize, other: f32| list.get(k).copied().unwrap_or(other);
        let (d0, d1) = (at(&self.domain, 0, 0.0), at(&self.domain, 1, 0.0));
        let (mut inputs, mut outputs) = (inputs, outputs);
        let mut encoded = [0f32; GROUP];
        while let Some(&x) = inputs.first() {
            let (_, index) = segment(rising, x);
            let below = index.checked_sub(1);
            let low = below.map_or(f32::NEG_INFINITY, |k| at(rising, k, f32::NAN));
            let high = at(rising, index, f32::INFINITY);
            let inside = |x: &&f32| **x >= d0 && **x <= d1 && **x > low && **x < high;
            let count = inputs.iter().take(GROUP).take_while(inside).count();
            let (own, rest) = inputs.split_at(count.max(1));
            let (out, after) = outputs.split_at_mut(own.len() * stride);
            (inputs, outputs) = (rest, after);
            if count == 0 {
                let quirks = self.eval(own, out, reading)?;
                if !quirks.is_empty() {
                    told(quirks);
                }
                continue;
            }
            let b0 = below.map_or(d0, |k| at(bounds, k, d0));
            let last = index + 1 == functions.len();
            let b1 = if last { d1 } else { at(bounds, index, d1) };
            let (e0, e1) = (at(encode, 2 * index, 0.0), at(encode, 2 * index + 1, 0.0));
            for (e, &x) in encoded.iter_mut().zip(own) {
                *e = if b1 == b0 {
                    e0
                } else {
                    (x - b0) * (e1 - e0) / (b1 - b0) + e0
                };
            }
            let (Some(function), Some(encoded)) = (functions.get(index), encoded.get(..count))
            else {
                return Err(Fault::Range);
            };
            if !matches!(function.kind, Kind::Calculator(_)) {
                function.eval_run(encoded, (out, stride), reading, told)?;
                continue;
            }
            // A type 4 alone may give an infinity, which is a fault of this function: found before
            // the quirks of its input are told.
            for (&e, out) in encoded.iter().zip(out.chunks_exact_mut(stride)) {
                let quirks = function.eval(&[e], out, reading)?;
                if out.iter().take(self.outputs).any(|v| !v.is_finite()) {
                    return Err(Fault::NotFinite);
                }
                if !quirks.is_empty() {
                    told(quirks);
                }
            }
        }
        Ok(())
    }

    /// Type 2 (§3.2): x is clamped to `/Domain`; r = xᴺ in double; the output f32(C0 + r·f32(C1 −
    /// C0)); the clamp to `/Range`, if it is given.
    fn eval_exponential(
        &self,
        c0: &[f32],
        c1: &[f32],
        n: f32,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), Fault> {
        let x = clamp(first(input), &self.domain, 0);
        let r = libm::pow(f64::from(x), f64::from(n));
        for (j, (out, (a, b))) in output.iter_mut().zip(c0.iter().zip(c1)).enumerate() {
            let value = between(*a, *b, r);
            *out = match &self.range {
                Some(range) => clamp(value, range, j),
                None => value,
            };
        }
        Ok(())
    }

    /// Type 3 (§3.3): the segment by `/Bounds` (on a boundary the right one, by the standard; gs
    /// takes the left one: the `BOUNDARY` quirk), the subfunction input by `/Encode` in float; its
    /// own `/Range` of type 3 clamps the output by the standard (gs does not: the `RANGE` quirk).
    /// `rising`: the bounds the segment is searched in ([`segment`]).
    fn eval_stitching(
        &self,
        functions: &[Arc<Function>],
        (bounds, rising): (&[f32], &[f32]),
        encode: &[f32],
        input: &[f32],
        output: &mut [f32],
        reading: Reading,
    ) -> Result<Quirks, Fault> {
        let count = functions.len();
        let (d0, d1) = (
            self.domain.first().copied().unwrap_or(0.0),
            self.domain.get(1).copied().unwrap_or(0.0),
        );
        let mut x = first(input);
        let mut quirks = Quirks::NONE;
        let index = if x.is_nan() {
            return Err(Fault::NotFinite);
        } else if x < d0 {
            x = d0;
            0
        } else if x > d1 {
            x = d1;
            count - 1
        } else {
            let (left, right) = segment(rising, x);
            if left != right {
                quirks |= Quirks::BOUNDARY;
            }
            // ISO 32000-1 7.10.4: intervals are half-open, 'closed on the left and open on the
            // right' — an input exactly on a boundary goes to the right sub-function (S2; gs takes
            // the left, measurement §10 F12–F13).
            right
        };
        let b0 = if index == 0 {
            d0
        } else {
            bounds.get(index - 1).copied().unwrap_or(d0)
        };
        let b1 = if index + 1 == count {
            d1
        } else {
            bounds.get(index).copied().unwrap_or(d1)
        };
        let e0 = encode.get(2 * index).copied().unwrap_or(0.0);
        let e1 = encode.get(2 * index + 1).copied().unwrap_or(0.0);
        let e = if b1 == b0 {
            e0
        } else {
            (x - b0) * (e1 - e0) / (b1 - b0) + e0
        };
        let Some(function) = functions.get(index) else {
            return Err(Fault::Range);
        };
        quirks |= function.eval(&[e], output, reading)?;
        // S3, ISO 32000-1 §7.10.1, Table 38: an output outside the given `/Range` is clamped; gs
        // does not apply its own `/Range` of type 3 (F1).
        if let Some(range) = &self.range {
            for (j, value) in output.iter_mut().take(self.outputs).enumerate() {
                let (clipped, odd) = clip_output(*value, range, j);
                quirks |= odd;
                *value = clipped;
            }
        }
        Ok(quirks)
    }

    /// Sound proof that [`Function::eval`] cannot return `Err(Fault)` and always produces finite
    /// outputs on `[0.0, 1.0]^m` (for either [`Reading::Gs`] or [`Reading::Standard`]).
    ///
    /// Pure: never calls [`Function::eval`], triggers `order3_outside`, or emits [`Quirks`].
    pub fn fault_free_unit(&self) -> bool {
        if self.inputs > MAX_DIMENSION {
            return false;
        }
        let lo_buf = [0.0f32; MAX_DIMENSION];
        let hi_buf = [1.0f32; MAX_DIMENSION];
        let (Some(lo), Some(hi)) = (lo_buf.get(..self.inputs), hi_buf.get(..self.inputs)) else {
            return false;
        };
        let mut budget = FAULT_FREE_BUDGET;
        self.fault_free(lo, hi, &mut budget)
    }

    /// Sound proof that [`Function::eval`] on `[0.0, 1.0]` returns no fault and no quirk but
    /// [`Quirks::BOUNDARY`], and that parsing met none: [`Function::fault_free_unit`], and a
    /// type 2, or a type 3 over functions of the same proof, each without a `/Range`. A
    /// function of type 0 or 4 is not proved, nor one with too many subfunctions for the step
    /// budget. Pure, as [`Function::fault_free_unit`] is.
    pub fn quiet_unit(&self) -> bool {
        // The quirk walk goes first: it counts every element of `/Functions`, and `fault_free` does
        // not count those it passes over, so alone it reads a long list once per path to it.
        let mut budget = FAULT_FREE_BUDGET;
        self.quirk_free(&mut budget) && self.fault_free_unit()
    }

    /// The part of [`Function::quiet_unit`] about quirks. It visits every subfunction, those too
    /// that [`Function::fault_free`] passes over, and a shared one once per path to it, so it has
    /// a step budget of its own: one per visit, `false` when it runs out.
    fn quirk_free(&self, budget: &mut usize) -> bool {
        let Some(left) = budget.checked_sub(1) else {
            return false;
        };
        *budget = left;
        self.range.is_none()
            && self.quirks == Quirks::NONE
            && match &self.kind {
                Kind::Exponential { .. } => true,
                Kind::Stitching { functions, .. } => functions.iter().all(|f| f.quirk_free(budget)),
                Kind::Sampled(_) | Kind::Calculator(_) => false,
            }
    }

    fn fault_free(&self, lo: &[f32], hi: &[f32], budget: &mut usize) -> bool {
        let Some(left) = budget.checked_sub(1) else {
            return false;
        };
        *budget = left;
        if lo.len() < self.inputs
            || hi.len() < self.inputs
            || lo
                .iter()
                .zip(hi)
                .take(self.inputs)
                .any(|(&a, &b)| !a.is_finite() || !b.is_finite() || a > b)
        {
            return false;
        }
        match &self.kind {
            Kind::Sampled(sampled) => sampled.fault_free(&self.domain),
            Kind::Exponential { c0, c1, n } => {
                let (Some(&x_lo), Some(&x_hi)) = (lo.first(), hi.first()) else {
                    return false;
                };
                self.fault_free_exponential(c0, c1, *n, x_lo, x_hi)
            }
            Kind::Stitching {
                functions,
                bounds,
                encode,
                ..
            } => {
                let (Some(&x_lo), Some(&x_hi)) = (lo.first(), hi.first()) else {
                    return false;
                };
                self.fault_free_stitching(functions, bounds, encode, x_lo, x_hi, budget)
            }
            Kind::Calculator(program) => program.fault_free(
                &self.domain,
                self.range.as_deref(),
                (self.inputs, self.outputs),
                lo,
                hi,
                budget,
            ),
        }
    }

    fn fault_free_exponential(&self, c0: &[f32], c1: &[f32], n: f32, lo: f32, hi: f32) -> bool {
        if self.inputs != 1
            || self.domain.len() < 2
            || c0.len() != self.outputs
            || c1.len() != self.outputs
            || !n.is_finite()
        {
            return false;
        }
        if let Some(range) = &self.range
            && range.len() < 2 * self.outputs
        {
            return false;
        }
        let x_lo = clamp(lo, &self.domain, 0);
        let x_hi = clamp(hi, &self.domain, 0);
        if !x_lo.is_finite() || !x_hi.is_finite() || x_lo > x_hi {
            return false;
        }
        if x_lo <= 0.0 && 0.0 <= x_hi && n < 0.0 {
            return false;
        }
        if x_lo < 0.0 && n.trunc() != n {
            return false;
        }
        let r_a = libm::pow(f64::from(x_lo), f64::from(n));
        let r_b = libm::pow(f64::from(x_hi), f64::from(n));
        if !r_a.is_finite() || !r_b.is_finite() {
            return false;
        }
        let mut r_min = r_a.min(r_b);
        let mut r_max = r_a.max(r_b);
        if x_lo < 0.0 && x_hi >= 0.0 {
            let r_0 = libm::pow(0.0, f64::from(n));
            if !r_0.is_finite() {
                return false;
            }
            r_min = r_min.min(r_0);
            r_max = r_max.max(r_0);
        }
        for (j, (&a, &b)) in c0.iter().zip(c1).enumerate() {
            let diff = b - a;
            if !a.is_finite() || !b.is_finite() || !diff.is_finite() {
                return false;
            }
            let v_lo = f64::from(a) + r_min * f64::from(diff);
            let v_hi = f64::from(a) + r_max * f64::from(diff);
            if !v_lo.is_finite() || !v_hi.is_finite() {
                return false;
            }
            if let Some(range) = &self.range {
                let (Some(&r0), Some(&r1)) = (range.get(2 * j), range.get(2 * j + 1)) else {
                    return false;
                };
                if !r0.is_finite() || !r1.is_finite() {
                    return false;
                }
            } else if !(v_lo as f32).is_finite() || !(v_hi as f32).is_finite() {
                return false;
            }
        }
        true
    }

    fn fault_free_stitching(
        &self,
        functions: &[Arc<Function>],
        bounds: &[f32],
        encode: &[f32],
        lo: f32,
        hi: f32,
        budget: &mut usize,
    ) -> bool {
        let count = functions.len();
        if self.inputs != 1 || count == 0 || bounds.len() + 1 != count || encode.len() != 2 * count
        {
            return false;
        }
        let (Some(&d0), Some(&d1)) = (self.domain.first(), self.domain.get(1)) else {
            return false;
        };
        if !d0.is_finite() || !d1.is_finite() || d0 > d1 {
            return false;
        }
        if let Some(range) = &self.range
            && (range.len() < 2 * self.outputs || range.iter().any(|r| !r.is_finite()))
        {
            return false;
        }
        let mut prev = d0;
        for &b in bounds {
            if !b.is_finite() || b < prev {
                return false;
            }
            prev = b;
        }
        if d1 < prev {
            return false;
        }
        let x_lo = clamp(lo, &self.domain, 0);
        let x_hi = clamp(hi, &self.domain, 0);
        if !x_lo.is_finite() || !x_hi.is_finite() || x_lo > x_hi {
            return false;
        }
        for (i, func) in functions.iter().enumerate() {
            let Some(&b0) = (if i == 0 { Some(&d0) } else { bounds.get(i - 1) }) else {
                return false;
            };
            let Some(&b1) = (if i + 1 == count {
                Some(&d1)
            } else {
                bounds.get(i)
            }) else {
                return false;
            };
            if b1 < x_lo || b0 > x_hi {
                continue;
            }
            let Some(left) = budget.checked_sub(1) else {
                return false;
            };
            *budget = left;
            let (Some(&e0), Some(&e1)) = (encode.get(2 * i), encode.get(2 * i + 1)) else {
                return false;
            };
            let b_span = b1 - b0;
            let e_span = e1 - e0;
            if !e0.is_finite() || !e1.is_finite() || !b_span.is_finite() || !e_span.is_finite() {
                return false;
            }
            let (sub_lo, sub_hi) = if b1 == b0 {
                (e0, e0)
            } else {
                if !(b_span * e_span).is_finite() {
                    return false;
                }
                let s_lo = x_lo.max(b0);
                let s_hi = x_hi.min(b1);
                let u0 = (s_lo - b0) * e_span / b_span + e0;
                let u1 = (s_hi - b0) * e_span / b_span + e0;
                if !u0.is_finite() || !u1.is_finite() {
                    return false;
                }
                (u0.min(u1), u0.max(u1))
            };
            if !func.fault_free(&[sub_lo], &[sub_hi], budget) {
                return false;
            }
        }
        true
    }
}

/// The monotonicity answer: bit k is 'non-monotonic or unknown along input k'.
pub type Monotonic = u32;

impl Function {
    /// Monotonicity on a segment of inputs from `a` to `b`: the mask of inputs where the function
    /// is non-monotonic or the answer is unknown. Type 2 is 0; type 4 is always non-monotonic (bits
    /// 0, 3, 6, …); type 3: a subfunction boundary inside the segment is always a kink; type 0 with
    /// one input, `/Order 1` and not more than 8 outputs is by the samples of whole cells.
    /// Otherwise for type 0 the 'grid' rule without a measurement (branch R11 (b)): with one input
    /// by cells (§6.8, the 'otherwise' branch; §21.7 item 3), with several 'unknown' for all
    /// inputs. An input outside `/Domain` is clamped, as in `eval`; monotonicity has no evaluation
    /// error. A degenerate segment (`a = b`) is monotonic for all types except type 4: that one is
    /// non-monotonic on any segment (§6.8, §21.12 item 5); for the 'grid' the cell narrows to a
    /// point and is constant.
    ///
    /// Without a shared marking limit: for one-off queries and tests. The renderer asks through
    /// [`crate::Converter::monotonic`] (a limit per page).
    pub fn monotonic(&self, a: &[f32], b: &[f32]) -> Result<Monotonic, Fault> {
        let mut unlimited = usize::MAX;
        self.monotonic_within(a, b, &mut unlimited)
    }

    /// [`Function::monotonic`] with the marking limit remainder `budget`, in bytes: a table
    /// function builds the marking at the first request if it fits in the remainder (and subtracts
    /// it from the remainder), otherwise answers 'unknown'.
    ///
    pub fn monotonic_within(
        &self,
        a: &[f32],
        b: &[f32],
        budget: &mut usize,
    ) -> Result<Monotonic, Fault> {
        self.monotonic_marked(a, b, budget, &mut false)
    }

    /// [`Function::monotonic_within`]; `decided` is set where this question settled a table's
    /// marking, built or refused for good. That is not a function's first question: equal ends and
    /// a question across a bound of a stitching function reach no table, and each sampled part is
    /// settled at a question of its own.
    pub fn monotonic_marked(
        &self,
        a: &[f32],
        b: &[f32],
        budget: &mut usize,
        decided: &mut bool,
    ) -> Result<Monotonic, Fault> {
        if a == b && !matches!(self.kind, Kind::Calculator(_)) {
            return Ok(0);
        }
        match &self.kind {
            Kind::Exponential { .. } => Ok(0),
            Kind::Calculator(_) => {
                let mut mask = 0;
                for k in (0..self.inputs.min(32)).step_by(3) {
                    mask |= 1 << k;
                }
                Ok(mask)
            }
            Kind::Stitching {
                functions,
                bounds,
                encode,
                ..
            } => {
                let parts = (&functions[..], &bounds[..], &encode[..]);
                self.stitching_monotonic(parts, first(a), first(b), budget, decided)
            }
            Kind::Sampled(sampled) => sampled.monotonic(&self.domain, a, b, budget, decided),
        }
    }

    /// For each output the least and the greatest value [`Function::eval`] gives while every
    /// input stays in its interval; `None` for an output where that is not known: a type 4
    /// function, a table with `/Order 3` whose samples differ, one with more inputs over a part of
    /// its domain, a value that is not finite, or `steps` run out. Each sample read takes from
    /// `steps`, and so do each function visited, by its outputs, and each part of a stitched one,
    /// whether or not the interval meets it.
    pub fn extent(&self, interval: &[[f32; 2]], steps: &mut u64) -> Vec<Option<[f32; 2]>> {
        let unknown = || vec![None; self.outputs];
        let Some(left) = steps.checked_sub(VISIT + self.outputs as u64) else {
            return unknown();
        };
        *steps = left;
        let usable = |[lo, hi]: &[f32; 2]| lo.is_finite() && hi.is_finite() && lo <= hi;
        if interval.len() != self.inputs || !interval.iter().all(usable) {
            return unknown();
        }
        let found = match (&self.kind, interval) {
            (Kind::Sampled(sampled), _) => sampled.extent(&self.domain, interval, steps),
            (Kind::Exponential { c0, c1, n }, [ends]) => self.exponential_extent(c0, c1, *n, *ends),
            (
                Kind::Stitching {
                    functions,
                    bounds,
                    encode,
                    ..
                },
                [ends],
            ) => self.stitching_extent(functions, bounds, encode, *ends, steps),
            _ => None,
        };
        let mut found = found.unwrap_or_else(unknown);
        for slot in &mut found {
            *slot = slot.filter(|[lo, hi]| lo.is_finite() && hi.is_finite());
        }
        found
    }

    /// [`Function::extent`] of type 2: the ends, and 0 between them, where an even power turns.
    /// A power that is not finite at one of them gives nothing: `/Range` would hide it.
    fn exponential_extent(
        &self,
        c0: &[f32],
        c1: &[f32],
        n: f32,
        [lo, hi]: [f32; 2],
    ) -> Option<Vec<Option<[f32; 2]>>> {
        let (lo, hi) = (clamp(lo, &self.domain, 0), clamp(hi, &self.domain, 0));
        let zero = (lo < 0.0 && hi > 0.0).then_some(0.0);
        let mut out = vec![None; self.outputs];
        for x in [Some(lo), zero, Some(hi)].into_iter().flatten() {
            let r = libm::pow(f64::from(x), f64::from(n));
            if !r.is_finite() {
                return None;
            }
            let value: Vec<f32> = (c0.iter().zip(c1).enumerate())
                .map(|(j, (a, b))| {
                    let value = between(*a, *b, r);
                    // An overflow stays one: the caller drops it.
                    match self.range.as_deref().filter(|_| value.is_finite()) {
                        Some(range) => clamp(value, range, j),
                        None => value,
                    }
                })
                .collect();
            join(&mut out, &value);
        }
        Some(out)
    }

    /// [`Function::extent`] of type 3: the join over the parts the interval meets, each over the
    /// interval its `/Encode` maps it to.
    fn stitching_extent(
        &self,
        functions: &[Arc<Function>],
        bounds: &[f32],
        encode: &[f32],
        [lo, hi]: [f32; 2],
        steps: &mut u64,
    ) -> Option<Vec<Option<[f32; 2]>>> {
        let (d0, d1) = (*self.domain.first()?, *self.domain.get(1)?);
        let (lo, hi) = (clamp(lo, &self.domain, 0), clamp(hi, &self.domain, 0));
        let count = functions.len();
        // Every part is looked at, at every visit of a function that others can name.
        *steps = steps.checked_sub(count as u64)?;
        let mut out: Option<Vec<Option<[f32; 2]>>> = None;
        for (index, function) in functions.iter().enumerate() {
            let last = index + 1 == count;
            let b0 = match index.checked_sub(1) {
                Some(before) => *bounds.get(before)?,
                None => d0,
            };
            let b1 = if last { d1 } else { *bounds.get(index)? };
            let (from, to) = (lo.max(b0), hi.min(b1));
            // As in `eval` a part holds its left end and not its right one, but for the last.
            if from > to || (from == b1 && !last) {
                continue;
            }
            let (e0, e1) = (*encode.get(2 * index)?, *encode.get(2 * index + 1)?);
            let map = |x: f32| {
                if b1 == b0 {
                    e0
                } else {
                    (x - b0) * (e1 - e0) / (b1 - b0) + e0
                }
            };
            let (p, q) = (map(from), map(to));
            let mut part = function.extent(&[[p.min(q), p.max(q)]], steps);
            part.resize(self.outputs, None);
            out = Some(match out {
                None => part,
                Some(held) => (held.into_iter().zip(part))
                    .map(|(a, b)| Some([a?[0].min(b?[0]), a?[1].max(b?[1])]))
                    .collect(),
            });
        }
        let mut out = out?;
        if let Some(range) = &self.range {
            for (j, slot) in out.iter_mut().enumerate() {
                *slot = slot.map(|ends| ends.map(|value| clip_output(value, range, j).0));
            }
        }
        Some(out)
    }

    /// Type 3 (§6.8): the subintervals in order with a tolerance of 1e-6 of their width.
    fn stitching_monotonic(
        &self,
        (functions, bounds, encode): (&[Arc<Function>], &[f32], &[f32]),
        a: f32,
        b: f32,
        budget: &mut usize,
        decided: &mut bool,
    ) -> Result<Monotonic, Fault> {
        let (mut a, mut b) = if a <= b { (a, b) } else { (b, a) };
        if a == b {
            return Ok(0);
        }
        let (d0, d1) = (
            self.domain.first().copied().unwrap_or(0.0),
            self.domain.get(1).copied().unwrap_or(0.0),
        );
        // Outside `Domain` — clamping, as in `eval` (§3).
        a = a.clamp(d0.min(d1), d1.max(d0));
        b = b.clamp(d0.min(d1), d1.max(d0));
        let count = functions.len();
        for i in 0..count {
            let lo = if i == 0 {
                d0
            } else {
                bounds.get(i - 1).copied().unwrap_or(d0)
            };
            let hi = if i + 1 == count {
                d1
            } else {
                bounds.get(i).copied().unwrap_or(d1)
            };
            let eps = (1e-6 * f64::from(hi - lo)) as f32;
            if a >= hi - eps {
                continue;
            }
            let a1 = lo.max(a);
            let mut b1 = lo.max(b);
            if b1 > hi && b < hi + eps {
                b1 = hi;
            }
            if a1 == b1 {
                return Ok(0);
            }
            if a1 < hi && hi < b1 {
                return Ok(1);
            }
            if hi == lo {
                return Ok(0);
            }
            let e0 = encode.get(2 * i).copied().unwrap_or(0.0);
            let e1 = encode.get(2 * i + 1).copied().unwrap_or(0.0);
            let w = |x: f32| -> f32 { (x - lo) * (e1 - e0) / (hi - lo) + e0 };
            let (mut w0, mut w1) = (w(a1), w(b1));
            let eps = (1e-6 * f64::from((e1 - e0).abs())) as f32;
            if e0 <= e1 {
                if w0 < e0 && w0 + eps >= e0 {
                    w0 = e0;
                }
                if w1 > e1 && w1 - eps <= e1 {
                    w1 = e1;
                }
            } else {
                if w0 > e0 && w0 - eps <= e0 {
                    w0 = e0;
                }
                if w1 < e1 && w1 + eps >= e1 {
                    w1 = e1;
                }
            }
            let Some(function) = functions.get(i) else {
                return Ok(1);
            };
            return function.monotonic_marked(&[w0.min(w1)], &[w0.max(w1)], budget, decided);
        }
        Ok(0)
    }

    /// The work of the monotonicity question on the segment `a` → `b` before the scan: for a table
    /// function with two `/Order 1` inputs it is rows × cells × guides × outputs × 4 cell nodes ×
    /// sample reads (as in [`Function::cost`]); for the others 0.
    pub fn monotonic_work(&self, a: &[f32], b: &[f32]) -> u64 {
        match &self.kind {
            Kind::Sampled(sampled) if a != b => sampled.monotonic_work(&self.domain, a, b),
            _ => 0,
        }
    }

    /// Table functions inside (with the subfunctions of a stitching one): for the shading
    /// kind.
    pub fn tables(&self) -> Tables {
        self.tables
    }

    /// The function domain covers the segment `a`…`b` on each input (ISO 32000-1 §8.7.4.5.3: 'Each
    /// function's domain shall be a superset of that of the shading dictionary'), for a stitching
    /// one each subfunction with its own `Encode` pair (without ordering the pair).
    pub fn covers(&self, a: &[f32], b: &[f32]) -> bool {
        for (k, (&lo, &hi)) in a.iter().zip(b).enumerate() {
            let d0 = self.domain.get(2 * k).copied().unwrap_or(f32::NAN);
            let d1 = self.domain.get(2 * k + 1).copied().unwrap_or(f32::NAN);
            if !(d0 <= lo && d1 >= hi) {
                return false;
            }
        }
        if let Kind::Stitching {
            functions, encode, ..
        } = &self.kind
        {
            for (i, f) in functions.iter().enumerate() {
                let e0 = encode.get(2 * i).copied().unwrap_or(f32::NAN);
                let e1 = encode.get(2 * i + 1).copied().unwrap_or(f32::NAN);
                let d0 = f.domain.first().copied().unwrap_or(f32::NAN);
                let d1 = f.domain.get(1).copied().unwrap_or(f32::NAN);
                if !(d0 <= e0 && d1 >= e1) {
                    return false;
                }
            }
        }
        true
    }

    /// The §6.8 'grid' rule is needed for a table function (R11 (b)): `/Order 3`, several inputs or
    /// more than 8 outputs.
    pub fn lattice(&self) -> bool {
        self.lattice
    }
}

/// S3: the output of type 3 or 4 by its own `/Range` by the standard — clamping of the final value
/// (`RANGE`, if the value changed; an inverted pair is rejected by the parse). A broken input — as
/// gs, without clamping: ±∞ (`INFINITE`; by §7.10.5.2 this is an error).
pub(crate) fn clip_output(value: f32, range: &[f32], j: usize) -> (f32, Quirks) {
    if range.len() < 2 * j + 2 {
        return (value, Quirks::NONE);
    }
    if value.is_infinite() {
        return (value, Quirks::INFINITE);
    }
    let clipped = clamp(value, range, j);
    if clipped != value {
        (clipped, Quirks::RANGE)
    } else {
        (value, Quirks::NONE)
    }
}

/// The inputs of one segment that [`Function::stitching_run`] takes together, at most.
const GROUP: usize = 64;

/// The output of type 2 at the power `r` (§3.2).
#[inline]
fn between(c0: f32, c1: f32, r: f64) -> f32 {
    (f64::from(c0) + r * f64::from(c1 - c0)) as f32
}

/// Widens the ends in `out`, one pair per output, by the values `value`. A value that is not a
/// number makes both ends so: [`Function::extent`] drops them.
fn join(out: &mut [Option<[f32; 2]>], value: &[f32]) {
    for (slot, &value) in out.iter_mut().zip(value) {
        *slot = Some(match *slot {
            Some([lo, hi]) if !value.is_nan() && !lo.is_nan() => [lo.min(value), hi.max(value)],
            Some(_) => [f32::NAN; 2],
            None => [value; 2],
        });
    }
}

/// The segments of `x` in type 3 before the first bound with x ≤ b and before the first with x < b;
/// `rising`: the bounds, or the largest up to each where they do not ascend ([`rising`]). For any
/// bounds the first with x ≤ b is the first with x ≤ the largest so far, and that list ascends.
fn segment(rising: &[f32], x: f32) -> (usize, usize) {
    // A comparison with a bound that is no number is false, as in a search from the first.
    let left = rising.partition_point(|b| !x.le(b));
    let right = rising.partition_point(|b| !x.lt(b));
    (left, right)
}

/// The largest of `bounds` up to each, `None` where they ascend. The parser does not refuse bounds
/// out of order.
fn rising(bounds: &[f32]) -> Option<Vec<f32>> {
    if bounds.is_sorted() {
        return None;
    }
    let mut most = f32::NAN;
    let list = bounds.iter().map(|&b| {
        most = most.max(b);
        most
    });
    Some(list.collect())
}

/// The first input (NaN if there is no input).
fn first(input: &[f32]) -> f32 {
    input.first().copied().unwrap_or(f32::NAN)
}

/// Clamp `value` into the pair `pairs[2j]`, `pairs[2j + 1]`; NaN stays NaN.
pub(crate) fn clamp(value: f32, pairs: &[f32], j: usize) -> f32 {
    match (pairs.get(2 * j), pairs.get(2 * j + 1)) {
        (Some(&lo), Some(&hi)) => {
            if value < lo {
                lo
            } else if value > hi {
                hi
            } else {
                value
            }
        }
        _ => value,
    }
}

#[cfg(test)]
mod tests;
