//! Type 4 — a PostScript calculator (§3.4, F3, F4). Parsing — without recursion on the stack beyond
//! `function_depth`; computation — in float, transcendentals — `libm` in double (decision
//! 2026-11-28).
use super::{
    Broken, CALL, Fault, Function, Kind, Node, POWER, Purse, Quirks, Reader, clamp, clip_output,
};
use crate::{Error, Reading};

/// The largest depth of the operand stack (§3.4).
const STACK: usize = 256;

thread_local! {
    /// The operand stack of this thread's evaluations, kept between calls: building its 256 slots
    /// anew per call was the cost of a type 1 shading piece. A call takes it and gives it back; a
    /// nested call, if any, builds its own.
    static SPARE: std::cell::Cell<Option<Box<Stack>>> = const { std::cell::Cell::new(None) };
}

/// The longest number token that gs reads whole: past it the note [`Quirks::LONG_NUMBER`] is
/// given.
const GS_TOKEN: usize = 16;

/// The cost of `sin`, `cos`, `atan`, `ln` and `log`: 5 to 14 ns, a very large angle 77. `sqrt` is an
/// instruction of the processor and costs as a cheap operator does.
const MATH: u64 = 16;

/// The cost of `roll` and `copy`, which move up to a whole stack.
const SHIFT: u64 = 16;

/// The cost of `round`, `ceiling`, `floor` and `truncate`.
const ROUNDING: u64 = 4;

/// Degrees to radians.
const RADIANS: f64 = std::f64::consts::PI / 180.0;

/// An operator of the program.
#[derive(Clone, Debug, PartialEq)]
enum Op {
    Int(i32),
    Real(f32),
    Bool(bool),
    If(Vec<Op>),
    IfElse(Vec<Op>, Vec<Op>),
    Abs,
    Add,
    Atan,
    Ceiling,
    Cos,
    Cvi,
    Cvr,
    Div,
    Exp,
    Floor,
    Idiv,
    Ln,
    Log,
    Mod,
    Mul,
    Neg,
    Round,
    Sin,
    Sqrt,
    Sub,
    Truncate,
    And,
    Bitshift,
    Eq,
    Ge,
    Gt,
    Le,
    Lt,
    Ne,
    Not,
    Or,
    Xor,
    Copy,
    Dup,
    Exch,
    Index,
    Pop,
    Roll,
}

fn operator(name: &[u8]) -> Option<Op> {
    Some(match name {
        b"abs" => Op::Abs,
        b"add" => Op::Add,
        b"atan" => Op::Atan,
        b"ceiling" => Op::Ceiling,
        b"cos" => Op::Cos,
        b"cvi" => Op::Cvi,
        b"cvr" => Op::Cvr,
        b"div" => Op::Div,
        b"exp" => Op::Exp,
        b"floor" => Op::Floor,
        b"idiv" => Op::Idiv,
        b"ln" => Op::Ln,
        b"log" => Op::Log,
        b"mod" => Op::Mod,
        b"mul" => Op::Mul,
        b"neg" => Op::Neg,
        b"round" => Op::Round,
        b"sin" => Op::Sin,
        b"sqrt" => Op::Sqrt,
        b"sub" => Op::Sub,
        b"truncate" => Op::Truncate,
        b"and" => Op::And,
        b"bitshift" => Op::Bitshift,
        b"eq" => Op::Eq,
        b"false" => Op::Bool(false),
        b"ge" => Op::Ge,
        b"gt" => Op::Gt,
        b"le" => Op::Le,
        b"lt" => Op::Lt,
        b"ne" => Op::Ne,
        b"not" => Op::Not,
        b"or" => Op::Or,
        b"true" => Op::Bool(true),
        b"xor" => Op::Xor,
        b"copy" => Op::Copy,
        b"dup" => Op::Dup,
        b"exch" => Op::Exch,
        b"index" => Op::Index,
        b"pop" => Op::Pop,
        b"roll" => Op::Roll,
        _ => return None,
    })
}

/// A parsed program.
#[derive(Debug)]
pub struct Program {
    ops: Vec<Op>,
}

/// A parse element: an operator, a procedure before `if`/`ifelse`, or `if`, `ifelse` themselves.
enum Item {
    Op(Op),
    Proc(Vec<Op>),
    If,
    IfElse,
}

/// The entries of a program so far, each counted as an operator against the limit `cache` before it
/// is made: a parsed program holds no more operators than entries.
struct Entries {
    count: usize,
    limit: usize,
}

impl Entries {
    fn push(&mut self, frame: &mut Vec<Item>, item: Item) -> Result<(), Error> {
        self.count += 1;
        let need = self.count.saturating_mul(std::mem::size_of::<Op>());
        if need > self.limit {
            return Err(Error::Limit {
                what: "cache",
                need: need as u64,
                limit: self.limit as u64,
            });
        }
        frame.push(item);
        Ok(())
    }
}

/// A PDF space (Table 1) and the program delimiters.
fn space(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

/// A number token: only digits, `-` and `.` (§3.4, 'Parsing'), or one leading `+` before a number
/// without a sign (ISO 32000-2, 7.3.3). A `+` elsewhere is no number.
fn numeric(token: &[u8]) -> bool {
    let rest = match token {
        [b'+', b'.', rest @ ..] | [b'+', rest @ ..] => {
            if !rest.first().is_some_and(u8::is_ascii_digit) {
                return false;
            }
            rest
        }
        _ => token,
    };
    !rest.is_empty()
        && rest
            .iter()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'.'))
}

/// The prefix `[+|-]digits[.digits]` of a number token.
fn prefix(token: &[u8]) -> &[u8] {
    let mut end = 0;
    if matches!(token.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    while token.get(end).is_some_and(u8::is_ascii_digit) {
        end += 1;
    }
    if token.get(end) == Some(&b'.') {
        end += 1;
        while token.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
    }
    token.get(..end).unwrap_or_default()
}

/// A program number, read whole with its sign (ISO 32000-2, 7.10.5.2: operands have the syntax of
/// PDF; 7.3.3 sets no length). An integer beyond 32 bits is a real of its value (PostScript
/// Language Reference, 3.2.2). Gs cuts, refuses or wraps such numbers: the note
/// [`Quirks::LONG_NUMBER`].
fn number(token: &[u8], quirks: &mut Quirks) -> Op {
    if token.len() > GS_TOKEN || token.first() == Some(&b'+') {
        *quirks |= Quirks::LONG_NUMBER;
    }
    let text = std::str::from_utf8(prefix(token)).unwrap_or("");
    // A prefix without a digit (`-`, `.`) is 0.
    let real = || text.parse::<f64>().unwrap_or(0.0) as f32;
    if token.contains(&b'.') {
        return Op::Real(real());
    }
    match text {
        "" | "-" => Op::Int(0),
        _ => text.parse::<i32>().map_or_else(
            |_| {
                *quirks |= Quirks::LONG_NUMBER;
                Op::Real(real())
            },
            Op::Int,
        ),
    }
}

pub(super) fn parse<P: Purse>(
    reader: &mut Reader<'_, P>,
    node: &Node,
    mut base: Function,
) -> Result<Result<Function, Broken>, Error> {
    let Some(range) = &base.range else {
        return Ok(Err(Broken("type 4 function has no /Range")));
    };
    let outputs = range.len() / 2;
    // The needed amount is `function_bytes` + 1, but not more than the remainder of `decoded`: a
    // short program does not run into the remainder; a `decoded` refusal — only if the program is
    // longer than the remainder.
    let limit = reader.limits.function_bytes;
    let need = limit.saturating_add(1).min(reader.work.work().left());
    let (text, produced) = reader.decode_measured(node, need, "function_bytes")?;
    if text.len() > limit {
        return Err(Error::Limit {
            what: "function_bytes",
            need: text.len() as u64,
            limit: limit as u64,
        });
    }
    if produced > text.len() {
        return Err(Error::Limit {
            what: "decoded",
            need: produced as u64,
            limit: reader.limits.decoded as u64,
        });
    }
    let mut quirks = Quirks::NONE;
    let program = match program(
        &text,
        reader.limits.function_depth,
        reader.limits.cache,
        reader.reading,
        &mut quirks,
    )? {
        Ok(program) => program,
        Err(broken) => return Ok(Err(broken)),
    };
    let (cost, memory) = measure(&program.ops);
    base.quirks |= quirks;
    base.outputs = outputs;
    base.cost = cost.saturating_add(CALL);
    base.memory = memory;
    base.kind = Kind::Calculator(program);
    Ok(Ok(base))
}

/// The cost of an operator, in the unit of [`Function::cost`].
fn price(op: &Op) -> u64 {
    match op {
        Op::Exp => POWER,
        Op::Sin | Op::Cos | Op::Atan | Op::Ln | Op::Log => MATH,
        Op::Roll | Op::Copy => SHIFT,
        Op::Round | Op::Ceiling | Op::Floor | Op::Truncate => ROUNDING,
        _ => 1,
    }
}

/// The cost of the operators (with nested ones) and the memory estimate.
fn measure(ops: &[Op]) -> (u64, usize) {
    let mut cost = 0u64;
    let mut memory = 0usize;
    let mut stack = vec![ops];
    while let Some(list) = stack.pop() {
        memory += std::mem::size_of_val(list);
        for op in list {
            cost += price(op);
            match op {
                Op::If(body) => stack.push(body),
                Op::IfElse(yes, no) => {
                    stack.push(yes);
                    stack.push(no);
                }
                _ => {}
            }
        }
    }
    (cost, memory)
}

/// Parsing the program text; `Err` — the nesting limit, or more entries than fit in `cache` bytes.
fn program(
    text: &[u8],
    depth: usize,
    cache: usize,
    reading: Reading,
    quirks: &mut Quirks,
) -> Result<Result<Program, Broken>, Error> {
    let mut entries = Entries {
        count: 0,
        limit: cache,
    };
    let mut frames: Vec<Vec<Item>> = Vec::new();
    let mut done: Option<Vec<Op>> = None;
    let mut at = 0;
    while at < text.len() {
        let Some(&byte) = text.get(at) else { break };
        if space(byte) {
            at += 1;
            continue;
        }
        if byte == b'%' {
            while text.get(at).is_some_and(|&b| b != b'\n' && b != b'\r') {
                at += 1;
            }
            continue;
        }
        if done.is_some() {
            return Ok(Err(Broken("text after the type 4 program")));
        }
        if byte == b'{' {
            if frames.len() >= depth.max(1) {
                return Err(Error::Limit {
                    what: "function_depth",
                    need: frames.len() as u64 + 1,
                    limit: depth as u64,
                });
            }
            frames.push(Vec::new());
            at += 1;
            continue;
        }
        if byte == b'}' {
            at += 1;
            let Some(items) = frames.pop() else {
                return Ok(Err(Broken("extra } in the type 4 program")));
            };
            let ops = match fold(items, quirks) {
                Ok(ops) => ops,
                Err(broken) => return Ok(Err(broken)),
            };
            match frames.last_mut() {
                Some(parent) => entries.push(parent, Item::Proc(ops))?,
                None => done = Some(ops),
            }
            continue;
        }
        let start = at;
        while text
            .get(at)
            .is_some_and(|&b| !space(b) && b != b'{' && b != b'}' && b != b'%')
        {
            at += 1;
        }
        let token = text.get(start..at).unwrap_or_default();
        let Some(frame) = frames.last_mut() else {
            return Ok(Err(Broken("type 4 program does not start with {")));
        };
        if token == b"if" || token == b"ifelse" {
            let item = match token {
                b"if" => Item::If,
                _ => Item::IfElse,
            };
            entries.push(frame, item)?;
            continue;
        }
        let op = if numeric(token) {
            number(token, quirks)
        } else {
            match operator(token) {
                Some(op) => op,
                None if token.len() == 8 && reading == Reading::Gs => {
                    *quirks |= Quirks::EIGHT_LETTERS;
                    Op::Truncate
                }
                None => return Ok(Err(Broken("unknown type 4 operator"))),
            }
        };
        entries.push(frame, Item::Op(op))?;
    }
    match done {
        Some(ops) if frames.is_empty() => Ok(Ok(Program { ops })),
        _ => Ok(Err(Broken("type 4 program is not closed"))),
    }
}

/// Procedures — only before `if` (one) and `ifelse` (two). `if`, `ifelse` without procedures gs
/// silently skips: the stack does not change — the oddity `BARE_IF`. Other wrong forms — a creation
/// error.
fn fold(items: Vec<Item>, quirks: &mut Quirks) -> Result<Vec<Op>, Broken> {
    let mut ops = Vec::with_capacity(items.len());
    let mut procs: Vec<Vec<Op>> = Vec::new();
    for item in items {
        match item {
            Item::Proc(body) => {
                if procs.len() == 2 {
                    return Err(Broken("type 4 procedure is not before if or ifelse"));
                }
                procs.push(body);
            }
            Item::If | Item::IfElse if procs.is_empty() => *quirks |= Quirks::BARE_IF,
            Item::If => {
                let body = procs.pop();
                match (body, procs.is_empty()) {
                    (Some(body), true) => ops.push(Op::If(body)),
                    _ => return Err(Broken("if without one procedure")),
                }
            }
            Item::IfElse => {
                let no = procs.pop();
                let yes = procs.pop();
                match (yes, no) {
                    (Some(yes), Some(no)) => ops.push(Op::IfElse(yes, no)),
                    _ => return Err(Broken("ifelse without two procedures")),
                }
            }
            Item::Op(op) => {
                if !procs.is_empty() {
                    return Err(Broken("type 4 procedure is not before if or ifelse"));
                }
                ops.push(op);
            }
        }
    }
    if !procs.is_empty() {
        return Err(Broken("type 4 procedure is not before if or ifelse"));
    }
    Ok(ops)
}

/// A stack value. A boolean is a pair: as in gs (an integer: true 1, false 0, a condition — 'not
/// 0'; `not` is bitwise, `true not` — −2) and by the standard (logical).
///
#[derive(Clone, Copy, Debug, PartialEq)]
enum Value {
    Int(i32),
    Real(f32),
    Bool(i32, bool),
}

fn truth(value: bool) -> Value {
    Value::Bool(i32::from(value), value)
}

impl Value {
    fn real(self) -> Result<f32, Fault> {
        match self {
            Value::Int(value) => Ok(value as f32),
            Value::Real(value) => Ok(value),
            Value::Bool(..) => Err(Fault::Type),
        }
    }

    fn int(self) -> Result<i32, Fault> {
        match self {
            Value::Int(value) => Ok(value),
            _ => Err(Fault::Type),
        }
    }
}

/// An operand stack of fixed depth (§3.4): without allocations for the computation.
struct Stack {
    values: [Value; STACK],
    len: usize,
}

impl Stack {
    fn new() -> Stack {
        Stack {
            values: [Value::Int(0); STACK],
            len: 0,
        }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn as_slice(&self) -> &[Value] {
        self.values.get(..self.len).unwrap_or_default()
    }

    fn as_mut_slice(&mut self) -> &mut [Value] {
        self.values.get_mut(..self.len).unwrap_or_default()
    }

    /// Push; full — `false`.
    fn push(&mut self, value: Value) -> bool {
        match self.values.get_mut(self.len) {
            Some(slot) => {
                *slot = value;
                self.len += 1;
                true
            }
            None => false,
        }
    }

    fn pop(&mut self) -> Option<Value> {
        let value = self
            .len
            .checked_sub(1)
            .and_then(|top| self.values.get(top).copied())?;
        self.len -= 1;
        Some(value)
    }

    fn last(&self) -> Option<&Value> {
        self.as_slice().last()
    }

    /// Repeat the top `n` values (`copy`); the caller checked the depth.
    fn copy_top(&mut self, n: usize) {
        let from = self.len - n;
        self.values.copy_within(from..self.len, self.len);
        self.len += n;
    }
}

struct Machine {
    stack: Box<Stack>,
    quirks: Quirks,
}

impl Machine {
    fn push(&mut self, value: Value) -> Result<(), Fault> {
        if self.stack.push(value) {
            Ok(())
        } else {
            Err(Fault::StackOverflow)
        }
    }

    fn pop(&mut self) -> Result<Value, Fault> {
        self.stack.pop().ok_or(Fault::StackUnderflow)
    }

    fn pair(&mut self) -> Result<(Value, Value), Fault> {
        let b = self.pop()?;
        let a = self.pop()?;
        Ok((a, b))
    }

    /// The condition of `if`, `ifelse` is a logical value by the standard (S5, ISO 32000-1
    /// §7.10.5.1: the operators are as in PostScript, `not` of a boolean is logical negation);
    /// where gs (a boolean is an integer 0/1, `not` is bitwise, the condition — 'not 0',
    /// measurement V2) would decide differently — the oddity `NOT_BOOL`.
    fn condition(&mut self) -> Result<bool, Fault> {
        match self.pop()? {
            Value::Bool(gs, standard) => {
                if (gs != 0) != standard {
                    self.quirks |= Quirks::NOT_BOOL;
                }
                Ok(standard)
            }
            _ => Err(Fault::Type),
        }
    }

    fn run(&mut self, ops: &[Op]) -> Result<(), Fault> {
        for op in ops {
            self.step(op)?;
        }
        Ok(())
    }

    fn step(&mut self, op: &Op) -> Result<(), Fault> {
        use Value::{Bool, Int, Real};
        match op {
            Op::Int(value) => self.push(Int(*value)),
            Op::Real(value) => self.push(Real(*value)),
            Op::Bool(value) => self.push(truth(*value)),
            Op::If(body) => {
                if self.condition()? {
                    self.run(body)
                } else {
                    Ok(())
                }
            }
            Op::IfElse(yes, no) => {
                if self.condition()? {
                    self.run(yes)
                } else {
                    self.run(no)
                }
            }
            Op::Add | Op::Sub | Op::Mul => {
                let (a, b) = self.pair()?;
                let value = match (a, b) {
                    (Int(x), Int(y)) => {
                        let exact = match op {
                            Op::Add => x.checked_add(y),
                            Op::Sub => x.checked_sub(y),
                            _ => x.checked_mul(y),
                        };
                        match exact {
                            Some(value) => Int(value),
                            None => Real(float_op(op, x as f32, y as f32)),
                        }
                    }
                    _ => Real(float_op(op, a.real()?, b.real()?)),
                };
                self.push(value)
            }
            Op::Div => {
                let (a, b) = self.pair()?;
                let (x, y) = (a.real()?, b.real()?);
                if y == 0.0 {
                    return Err(Fault::DivideByZero);
                }
                self.push(Real(x / y))
            }
            Op::Idiv | Op::Mod => {
                let (a, b) = self.pair()?;
                let (x, y) = (a.int()?, b.int()?);
                let value = match op {
                    Op::Idiv => x.checked_div(y),
                    _ => x.checked_rem(y),
                };
                self.push(Int(value.ok_or(Fault::DivideByZero)?))
            }
            Op::Neg => match self.pop()? {
                Int(x) => self.push(x.checked_neg().map_or(Real(-(x as f32)), Int)),
                Real(x) => self.push(Real(-x)),
                Bool(..) => Err(Fault::Type),
            },
            Op::Abs => match self.pop()? {
                Int(x) => self.push(x.checked_abs().map_or(Real((x as f32).abs()), Int)),
                Real(x) => self.push(Real(x.abs())),
                Bool(..) => Err(Fault::Type),
            },
            Op::Ceiling | Op::Floor | Op::Truncate | Op::Round => match self.pop()? {
                Int(x) => self.push(Int(x)),
                Real(x) => self.push(Real(match op {
                    Op::Ceiling => x.ceil(),
                    Op::Floor => x.floor(),
                    Op::Truncate => x.trunc(),
                    _ => (f64::from(x) + 0.5).floor() as f32,
                })),
                Bool(..) => Err(Fault::Type),
            },
            Op::Sqrt => {
                let x = f64::from(self.pop()?.real()?);
                if x < 0.0 {
                    return Err(Fault::Undefined);
                }
                self.push(Real(x.sqrt() as f32))
            }
            Op::Ln | Op::Log => {
                let x = f64::from(self.pop()?.real()?);
                if x < 0.0 {
                    return Err(Fault::Undefined);
                }
                let value = if *op == Op::Ln {
                    libm::log(x)
                } else {
                    libm::log10(x)
                };
                self.push(Real(value as f32))
            }
            Op::Sin | Op::Cos => {
                let x = f64::from(self.pop()?.real()?) * RADIANS;
                let value = if *op == Op::Sin {
                    libm::sin(x)
                } else {
                    libm::cos(x)
                };
                self.push(Real(value as f32))
            }
            Op::Atan => {
                let (a, b) = self.pair()?;
                let (num, den) = (f64::from(a.real()?), f64::from(b.real()?));
                if num == 0.0 && den == 0.0 {
                    return Err(Fault::Undefined);
                }
                let mut degrees = libm::atan2(num, den) / RADIANS;
                if degrees < 0.0 {
                    degrees += 360.0;
                }
                self.push(Real(degrees as f32))
            }
            Op::Exp => {
                let (a, b) = self.pair()?;
                let value = libm::pow(f64::from(a.real()?), f64::from(b.real()?));
                if value.is_nan() {
                    return Err(Fault::Undefined);
                }
                self.push(Real(value as f32))
            }
            Op::Cvi => match self.pop()? {
                Int(x) => self.push(Int(x)),
                Real(x) => self.push(Int(x.trunc() as i32)),
                Bool(..) => Err(Fault::Type),
            },
            Op::Cvr => {
                let x = self.pop()?.real()?;
                self.push(Real(x))
            }
            Op::And | Op::Or | Op::Xor => {
                let (a, b) = self.pair()?;
                let value = match (a, b) {
                    (Int(x), Int(y)) => Int(match op {
                        Op::And => x & y,
                        Op::Or => x | y,
                        _ => x ^ y,
                    }),
                    (Bool(x, a), Bool(y, b)) => match op {
                        Op::And => Bool(x & y, a & b),
                        Op::Or => Bool(x | y, a | b),
                        _ => Bool(x ^ y, a ^ b),
                    },
                    // A boolean below, an integer on top: gs silently counts over integers (a
                    // boolean — 0/1 or −2 after `not`), the result is a boolean with this integer,
                    // true — 'not 0' (measurement V4). The standard has none — the logical value is
                    // the same.
                    (Bool(x, _), Int(y)) => {
                        self.quirks |= Quirks::BOOL_INT;
                        let value = match op {
                            Op::And => x & y,
                            Op::Or => x | y,
                            _ => x ^ y,
                        };
                        Bool(value, value != 0)
                    }
                    _ => return Err(Fault::Type),
                };
                self.push(value)
            }
            Op::Not => match self.pop()? {
                Int(x) => self.push(Int(!x)),
                // gs: bitwise ~ over 0/1 — `not` of true gives −2, also true (V2).
                Bool(x, a) => self.push(Bool(!x, !a)),
                Real(_) => Err(Fault::Type),
            },
            Op::Bitshift => {
                let (a, b) = self.pair()?;
                let (x, n) = (a.int()?, b.int()?);
                let value = if n >= 32 || n <= -32 {
                    0
                } else if n >= 0 {
                    x.wrapping_shl(n as u32)
                } else {
                    ((x as u32) >> (-n) as u32) as i32
                };
                self.push(Int(value))
            }
            Op::Eq | Op::Ne => {
                let (a, b) = self.pair()?;
                // Booleans: gs compares integers (−2 ≠ 0 and ≠ 1, V2), the standard — values.
                let (gs, standard) = match (a, b) {
                    (Int(x), Int(y)) => (x == y, x == y),
                    (Bool(x, p), Bool(y, q)) => (x == y, p == q),
                    // A boolean with a number — an evaluation error: gs has 'error executing PDF
                    // token', painting is cancelled.
                    (Bool(..), _) | (_, Bool(..)) => return Err(Fault::Type),
                    _ => {
                        let equal = a.real()? == b.real()?;
                        (equal, equal)
                    }
                };
                let ne = *op == Op::Ne;
                self.push(Bool(i32::from(gs != ne), standard != ne))
            }
            Op::Ge | Op::Gt | Op::Le | Op::Lt => {
                let (a, b) = self.pair()?;
                let order = match (a, b) {
                    (Int(x), Int(y)) => x.partial_cmp(&y),
                    _ => a.real()?.partial_cmp(&b.real()?),
                };
                use std::cmp::Ordering::{Equal, Greater, Less};
                let value = match (op, order) {
                    (_, None) => false,
                    (Op::Ge, Some(order)) => matches!(order, Greater | Equal),
                    (Op::Gt, Some(order)) => order == Greater,
                    (Op::Le, Some(order)) => matches!(order, Less | Equal),
                    (_, Some(order)) => order == Less,
                };
                self.push(truth(value))
            }
            Op::Dup => {
                let top = *self.stack.last().ok_or(Fault::StackUnderflow)?;
                self.push(top)
            }
            Op::Exch => {
                let (a, b) = self.pair()?;
                self.push(b)?;
                self.push(a)
            }
            Op::Pop => self.pop().map(|_| ()),
            Op::Copy => {
                let n = self.pop()?.int()?;
                let n = usize::try_from(n).map_err(|_| Fault::Range)?;
                if n > self.stack.len() {
                    return Err(Fault::Range);
                }
                if self.stack.len() + n > STACK {
                    return Err(Fault::StackOverflow);
                }
                self.stack.copy_top(n);
                Ok(())
            }
            Op::Index => {
                let n = self.pop()?.int()?;
                let n = usize::try_from(n).map_err(|_| Fault::Range)?;
                if n >= self.stack.len() {
                    return Err(Fault::Range);
                }
                let value = self
                    .stack
                    .as_slice()
                    .get(self.stack.len() - 1 - n)
                    .copied()
                    .ok_or(Fault::Range)?;
                self.push(value)
            }
            Op::Roll => {
                let j = self.pop()?.int()?;
                let n = self.pop()?.int()?;
                let n = usize::try_from(n).map_err(|_| Fault::Range)?;
                if n > self.stack.len() {
                    return Err(Fault::Range);
                }
                if n > 0 {
                    let from = self.stack.len() - n;
                    let shift = (i64::from(j)).rem_euclid(n as i64) as usize;
                    if let Some(window) = self.stack.as_mut_slice().get_mut(from..) {
                        window.rotate_right(shift);
                    }
                }
                Ok(())
            }
        }
    }
}

fn float_op(op: &Op, x: f32, y: f32) -> f32 {
    match op {
        Op::Add => x + y,
        Op::Sub => x - y,
        _ => x * y,
    }
}

impl Program {
    /// Evaluation (§3.4): inputs — float onto the stack, clamped to `/Domain` (S4; gs does not
    /// clamp, F4); the result — the top n stack values, clamped by its own `/Range` (S3; gs — no).
    pub(super) fn eval(
        &self,
        domain: &[f32],
        range: Option<&[f32]>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<Quirks, Fault> {
        let mut stack = SPARE
            .with(std::cell::Cell::take)
            .unwrap_or_else(|| Box::new(Stack::new()));
        // Only the slots below `len` are ever read: an empty stack whatever its old slots hold.
        stack.len = 0;
        let mut machine = Machine {
            stack,
            quirks: Quirks::NONE,
        };
        let result = self.eval_on(&mut machine, domain, range, input, output);
        SPARE.with(|spare| spare.set(Some(machine.stack)));
        result
    }

    /// [`Program::eval`] on the machine `machine` with an empty stack.
    fn eval_on(
        &self,
        machine: &mut Machine,
        domain: &[f32],
        range: Option<&[f32]>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<Quirks, Fault> {
        let mut quirks = Quirks::NONE;
        let inputs = domain.len() / 2;
        // S4, ISO 32000-1 §7.10.1, Table 38: 'Input values outside the declared domain shall be
        // clipped' — the input is clamped to `/Domain`; gs does not clamp (F4).
        for (d, &x) in input.iter().take(inputs).enumerate() {
            let clipped = clamp(x, domain, d);
            if clipped != x {
                quirks |= Quirks::DOMAIN4;
            }
            machine.push(Value::Real(clipped))?;
        }
        machine.run(&self.ops)?;
        quirks |= machine.quirks;
        let outputs = range.map_or(0, |range| range.len() / 2);
        if machine.stack.len() < outputs {
            return Err(Fault::FewResults);
        }
        let from = machine.stack.len() - outputs;
        for (j, (out, value)) in output
            .iter_mut()
            .zip(machine.stack.as_slice().iter().skip(from))
            .enumerate()
        {
            let value = match value {
                Value::Bool(..) => return Err(Fault::BoolResult),
                Value::Int(value) => *value as f32,
                Value::Real(value) => *value,
            };
            // S3, Table 38: 'Output values outside the declared range shall be clipped'; gs does
            // not clamp (F1).
            *out = match range {
                Some(range) => {
                    let (clipped, odd) = clip_output(value, range, j);
                    quirks |= odd;
                    clipped
                }
                None => value,
            };
        }
        Ok(quirks)
    }

    /// Sound abstract interpretation over `ops` on `[lo, hi]`: returning `true` proves `eval`
    /// cannot fault and produces finite non-boolean outputs for all inputs in `[lo, hi]`.
    ///
    pub(super) fn fault_free(
        &self,
        domain: &[f32],
        range: Option<&[f32]>,
        dims: (usize, usize),
        lo: &[f32],
        hi: &[f32],
        budget: &mut usize,
    ) -> bool {
        let (inputs, outputs) = dims;
        let Some(range) = range else {
            return false;
        };
        if inputs > STACK
            || domain.len() < 2 * inputs
            || range.len() < 2 * outputs
            || lo.len() < inputs
            || hi.len() < inputs
            || domain.iter().take(2 * inputs).any(|v| !v.is_finite())
            || range.iter().take(2 * outputs).any(|v| !v.is_finite())
        {
            return false;
        }
        let mut stack = Vec::with_capacity(inputs);
        for (d, (&l, &h)) in lo.iter().zip(hi).take(inputs).enumerate() {
            let c_lo = clamp(l, domain, d);
            let c_hi = clamp(h, domain, d);
            if !c_lo.is_finite() || !c_hi.is_finite() || c_lo > c_hi {
                return false;
            }
            stack.push(AVal::Num(c_lo, c_hi));
        }
        if !analyze_ops(&self.ops, &mut stack, budget) {
            return false;
        }
        if stack.len() < outputs {
            return false;
        }
        stack
            .iter()
            .skip(stack.len() - outputs)
            .all(|val| matches!(val, AVal::Int(..) | AVal::Num(..)))
    }
}

#[derive(Clone, Copy, Debug)]
enum AVal {
    Int(i32, i32),
    Num(f32, f32),
    Bool,
}

impl AVal {
    fn into_num(self) -> Option<(f32, f32)> {
        match self {
            AVal::Int(lo, hi) => Some(int_to_num(i64::from(lo), i64::from(hi))),
            AVal::Num(lo, hi) => Some((lo, hi)),
            AVal::Bool => None,
        }
    }
}

/// Exact outward `i64` interval -> `f32` interval conversion (`i32` has 31 value bits vs `f32` 24).
fn int_to_num(lo: i64, hi: i64) -> (f32, f32) {
    let mut f_lo = lo as f32;
    if (f_lo as i128) > i128::from(lo) {
        f_lo = f_lo.next_down();
    }
    let mut f_hi = hi as f32;
    if (f_hi as i128) < i128::from(hi) {
        f_hi = f_hi.next_up();
    }
    (f_lo, f_hi)
}

fn push_aval(stack: &mut Vec<AVal>, val: AVal) -> bool {
    if stack.len() >= STACK {
        return false;
    }
    stack.push(val);
    true
}

fn join_stacks(a: &[AVal], b: &[AVal]) -> Option<Vec<AVal>> {
    if a.len() != b.len() {
        return None;
    }
    let mut joined = Vec::with_capacity(a.len());
    for (&x, &y) in a.iter().zip(b) {
        let val = match (x, y) {
            (AVal::Int(x0, x1), AVal::Int(y0, y1)) => AVal::Int(x0.min(y0), x1.max(y1)),
            (AVal::Num(x0, x1), AVal::Num(y0, y1)) => AVal::Num(x0.min(y0), x1.max(y1)),
            (AVal::Int(x0, x1), AVal::Num(y0, y1)) | (AVal::Num(y0, y1), AVal::Int(x0, x1)) => {
                let (ix0, ix1) = int_to_num(i64::from(x0), i64::from(x1));
                AVal::Num(ix0.min(y0), ix1.max(y1))
            }
            (AVal::Bool, AVal::Bool) => AVal::Bool,
            _ => return None,
        };
        joined.push(val);
    }
    Some(joined)
}

fn corner_minmax(
    ax: (f32, f32),
    bx: (f32, f32),
    f: impl Fn(f32, f32) -> f32,
) -> Option<(f32, f32)> {
    let [c0, c1, c2, c3] = [f(ax.0, bx.0), f(ax.0, bx.1), f(ax.1, bx.0), f(ax.1, bx.1)];
    if !c0.is_finite() || !c1.is_finite() || !c2.is_finite() || !c3.is_finite() {
        return None;
    }
    let lo = c0.min(c1).min(c2).min(c3);
    let hi = c0.max(c1).max(c2).max(c3);
    Some((lo, hi))
}

fn analyze_ops(ops: &[Op], stack: &mut Vec<AVal>, budget: &mut usize) -> bool {
    for op in ops {
        let Some(left) = budget.checked_sub(1) else {
            return false;
        };
        *budget = left;
        if !analyze_op(op, stack, budget) {
            return false;
        }
    }
    true
}

fn analyze_op(op: &Op, stack: &mut Vec<AVal>, budget: &mut usize) -> bool {
    match op {
        Op::Int(v) => push_aval(stack, AVal::Int(*v, *v)),
        Op::Real(v) => v.is_finite() && push_aval(stack, AVal::Num(*v, *v)),
        Op::Bool(_) => push_aval(stack, AVal::Bool),
        Op::If(body) => {
            let Some(AVal::Bool) = stack.pop() else {
                return false;
            };
            let mut branch = stack.clone();
            if !analyze_ops(body, &mut branch, budget) {
                return false;
            }
            let Some(joined) = join_stacks(stack, &branch) else {
                return false;
            };
            *stack = joined;
            true
        }
        Op::IfElse(yes, no) => {
            let Some(AVal::Bool) = stack.pop() else {
                return false;
            };
            let mut yes_stack = stack.clone();
            if !analyze_ops(yes, &mut yes_stack, budget) {
                return false;
            }
            let mut no_stack = std::mem::take(stack);
            if !analyze_ops(no, &mut no_stack, budget) {
                return false;
            }
            let Some(joined) = join_stacks(&yes_stack, &no_stack) else {
                return false;
            };
            *stack = joined;
            true
        }
        Op::Add | Op::Sub | Op::Mul => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            let val = match (a, b) {
                (AVal::Int(a0, a1), AVal::Int(b0, b1)) => {
                    let (i64_lo, i64_hi) = match op {
                        Op::Add => (i64::from(a0) + i64::from(b0), i64::from(a1) + i64::from(b1)),
                        Op::Sub => (i64::from(a0) - i64::from(b1), i64::from(a1) - i64::from(b0)),
                        _ => {
                            let prods = [
                                i64::from(a0) * i64::from(b0),
                                i64::from(a0) * i64::from(b1),
                                i64::from(a1) * i64::from(b0),
                                i64::from(a1) * i64::from(b1),
                            ];
                            (
                                *prods.iter().min().unwrap_or(&0),
                                *prods.iter().max().unwrap_or(&0),
                            )
                        }
                    };
                    if i64_lo >= i64::from(i32::MIN) && i64_hi <= i64::from(i32::MAX) {
                        AVal::Int(i64_lo as i32, i64_hi as i32)
                    } else {
                        let (ilo, ihi) = int_to_num(i64_lo, i64_hi);
                        let ax = int_to_num(i64::from(a0), i64::from(a1));
                        let bx = int_to_num(i64::from(b0), i64::from(b1));
                        let Some((flo, fhi)) = corner_minmax(ax, bx, |x, y| float_op(op, x, y))
                        else {
                            return false;
                        };
                        let (lo, hi) = (ilo.min(flo), ihi.max(fhi));
                        if !lo.is_finite() || !hi.is_finite() {
                            return false;
                        }
                        AVal::Num(lo, hi)
                    }
                }
                _ => {
                    let (Some(ax), Some(bx)) = (a.into_num(), b.into_num()) else {
                        return false;
                    };
                    let Some((mut lo, mut hi)) = corner_minmax(ax, bx, |x, y| float_op(op, x, y))
                    else {
                        return false;
                    };
                    // `AVal::Num` may hold a runtime `Value::Int`, for which `Machine::step`
                    // uses exact `i32` arithmetic (`checked_*`). Widen by 1 ULP once `|bound| >= 2^24`
                    // so exact `i32` results that round to nearest in `f32` stay contained.
                    const EXACT_INT_LIMIT: f32 = 16_777_216.0; // 2^24
                    if lo.abs() >= EXACT_INT_LIMIT {
                        lo = lo.next_down();
                    }
                    if hi.abs() >= EXACT_INT_LIMIT {
                        hi = hi.next_up();
                    }
                    if !lo.is_finite() || !hi.is_finite() {
                        return false;
                    }
                    AVal::Num(lo, hi)
                }
            };
            push_aval(stack, val)
        }
        Op::Div => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            let (Some(ax), Some(bx)) = (a.into_num(), b.into_num()) else {
                return false;
            };
            if bx.0 <= 0.0 && 0.0 <= bx.1 {
                return false;
            }
            let Some((lo, hi)) = corner_minmax(ax, bx, |x, y| x / y) else {
                return false;
            };
            push_aval(stack, AVal::Num(lo, hi))
        }
        Op::Idiv | Op::Mod => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            let (AVal::Int(a0, a1), AVal::Int(b0, b1)) = (a, b) else {
                return false;
            };
            if (b0 <= 0 && 0 <= b1) || (a0 == i32::MIN && b0 <= -1 && -1 <= b1) {
                return false;
            }
            let val = if *op == Op::Idiv {
                let corners = [a0 / b0, a0 / b1, a1 / b0, a1 / b1];
                AVal::Int(
                    *corners.iter().min().unwrap_or(&0),
                    *corners.iter().max().unwrap_or(&0),
                )
            } else if a0 == a1 && b0 == b1 {
                AVal::Int(a0 % b0, a0 % b0)
            } else {
                let m = i64::from(b0)
                    .unsigned_abs()
                    .max(i64::from(b1).unsigned_abs())
                    - 1;
                let lo = if a0 < 0 {
                    i64::from(a0).max(-(m as i64)) as i32
                } else {
                    0
                };
                let hi = if a1 > 0 {
                    i64::from(a1).min(m as i64) as i32
                } else {
                    0
                };
                AVal::Int(lo, hi)
            };
            push_aval(stack, val)
        }
        Op::Neg => {
            let Some(a) = stack.pop() else {
                return false;
            };
            let val = match a {
                AVal::Int(a0, a1) => {
                    if a0 == i32::MIN {
                        let (lo, hi) = int_to_num(-i64::from(a1), -i64::from(a0));
                        AVal::Num(lo, hi)
                    } else {
                        AVal::Int(-a1, -a0)
                    }
                }
                AVal::Num(a0, a1) => AVal::Num(-a1, -a0),
                AVal::Bool => return false,
            };
            push_aval(stack, val)
        }
        Op::Abs => {
            let Some(a) = stack.pop() else {
                return false;
            };
            let val = match a {
                AVal::Num(a0, a1) => {
                    if a0 >= 0.0 {
                        AVal::Num(a0, a1)
                    } else if a1 <= 0.0 {
                        AVal::Num(-a1, -a0)
                    } else {
                        AVal::Num(0.0, (-a0).max(a1))
                    }
                }
                AVal::Int(a0, a1) => {
                    if a0 == i32::MIN {
                        let (lo, hi) = int_to_num(
                            if a1 >= 0 { 0 } else { -i64::from(a1) },
                            -i64::from(i32::MIN),
                        );
                        AVal::Num(lo, hi)
                    } else if a0 >= 0 {
                        AVal::Int(a0, a1)
                    } else if a1 <= 0 {
                        AVal::Int(-a1, -a0)
                    } else {
                        AVal::Int(0, (-a0).max(a1))
                    }
                }
                AVal::Bool => return false,
            };
            push_aval(stack, val)
        }
        Op::Ceiling | Op::Floor | Op::Truncate | Op::Round => {
            let Some(a) = stack.pop() else {
                return false;
            };
            let val = match a {
                AVal::Int(a0, a1) => AVal::Int(a0, a1),
                AVal::Num(a0, a1) => {
                    let apply = |x: f32| match op {
                        Op::Ceiling => x.ceil(),
                        Op::Floor => x.floor(),
                        Op::Truncate => x.trunc(),
                        _ => (f64::from(x) + 0.5).floor() as f32,
                    };
                    let (r0, r1) = (apply(a0), apply(a1));
                    if !r0.is_finite() || !r1.is_finite() {
                        return false;
                    }
                    AVal::Num(r0.min(r1), r0.max(r1))
                }
                AVal::Bool => return false,
            };
            push_aval(stack, val)
        }
        Op::Sqrt => {
            let Some((a0, a1)) = stack.pop().and_then(AVal::into_num) else {
                return false;
            };
            if a0 < 0.0 {
                return false;
            }
            let s0 = f64::from(a0).sqrt() as f32;
            let s1 = f64::from(a1).sqrt() as f32;
            if !s0.is_finite() || !s1.is_finite() {
                return false;
            }
            push_aval(stack, AVal::Num(s0, s1))
        }
        Op::Ln | Op::Log => {
            let Some((a0, a1)) = stack.pop().and_then(AVal::into_num) else {
                return false;
            };
            if a0 <= 0.0 {
                return false;
            }
            let eval_log = |x: f32| {
                if *op == Op::Ln {
                    libm::log(f64::from(x))
                } else {
                    libm::log10(f64::from(x))
                }
            };
            let lo = (eval_log(a0) as f32).next_down();
            let hi = (eval_log(a1) as f32).next_up();
            if !lo.is_finite() || !hi.is_finite() {
                return false;
            }
            push_aval(stack, AVal::Num(lo, hi))
        }
        Op::Sin | Op::Cos => {
            if stack.pop().and_then(AVal::into_num).is_none() {
                return false;
            }
            push_aval(stack, AVal::Num(-1.0, 1.0))
        }
        Op::Atan => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            let (Some((a0, a1)), Some((b0, b1))) = (a.into_num(), b.into_num()) else {
                return false;
            };
            if (a0 <= 0.0 && 0.0 <= a1) && (b0 <= 0.0 && 0.0 <= b1) {
                return false;
            }
            push_aval(stack, AVal::Num(0.0, 360.0))
        }
        Op::Exp => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            let (Some((a0, a1)), Some((b0, b1))) = (a.into_num(), b.into_num()) else {
                return false;
            };
            if a0 < 0.0 {
                if b0 != b1 || b0.trunc() != b0 || (a1 >= 0.0 && b0 < 0.0) {
                    return false;
                }
            } else if a0 == 0.0 && b0 < 0.0 {
                return false;
            }
            let mut v_min = f64::INFINITY;
            let mut v_max = f64::NEG_INFINITY;
            let bases = if a0 < 0.0 && a1 >= 0.0 {
                [Some(a0), Some(0.0), Some(a1)]
            } else {
                [Some(a0), Some(a1), None]
            };
            for base in bases.into_iter().flatten() {
                for exp in [b0, b1] {
                    let v = libm::pow(f64::from(base), f64::from(exp));
                    if !v.is_finite() {
                        return false;
                    }
                    v_min = v_min.min(v);
                    v_max = v_max.max(v);
                }
            }
            let mut lo = (v_min as f32).next_down();
            let hi = (v_max as f32).next_up();
            if a0 >= 0.0 && lo < 0.0 {
                lo = 0.0;
            }
            if !lo.is_finite() || !hi.is_finite() {
                return false;
            }
            push_aval(stack, AVal::Num(lo, hi))
        }
        Op::Cvi => {
            let Some(a) = stack.pop() else {
                return false;
            };
            let val = match a {
                AVal::Int(a0, a1) => AVal::Int(a0, a1),
                AVal::Num(a0, a1) => AVal::Int(a0.trunc() as i32, a1.trunc() as i32),
                AVal::Bool => return false,
            };
            push_aval(stack, val)
        }
        Op::Cvr => {
            let Some((lo, hi)) = stack.pop().and_then(AVal::into_num) else {
                return false;
            };
            push_aval(stack, AVal::Num(lo, hi))
        }
        Op::And | Op::Or | Op::Xor => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            let val = match (a, b) {
                (AVal::Int(..), AVal::Int(..)) => AVal::Int(i32::MIN, i32::MAX),
                (AVal::Bool, AVal::Bool | AVal::Int(..)) => AVal::Bool,
                _ => return false,
            };
            push_aval(stack, val)
        }
        Op::Not => {
            let Some(a) = stack.pop() else {
                return false;
            };
            let val = match a {
                AVal::Int(..) => AVal::Int(i32::MIN, i32::MAX),
                AVal::Bool => AVal::Bool,
                AVal::Num(..) => return false,
            };
            push_aval(stack, val)
        }
        Op::Bitshift => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            match (a, b) {
                (AVal::Int(..), AVal::Int(..)) => push_aval(stack, AVal::Int(i32::MIN, i32::MAX)),
                _ => false,
            }
        }
        Op::Eq | Op::Ne => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            match (a, b) {
                (AVal::Bool, AVal::Bool) => push_aval(stack, AVal::Bool),
                (AVal::Bool, _) | (_, AVal::Bool) => false,
                _ => push_aval(stack, AVal::Bool),
            }
        }
        Op::Ge | Op::Gt | Op::Le | Op::Lt => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            match (a, b) {
                (AVal::Bool, _) | (_, AVal::Bool) => false,
                _ => push_aval(stack, AVal::Bool),
            }
        }
        Op::Dup => {
            let Some(&top) = stack.last() else {
                return false;
            };
            push_aval(stack, top)
        }
        Op::Exch => {
            let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                return false;
            };
            push_aval(stack, b) && push_aval(stack, a)
        }
        Op::Pop => stack.pop().is_some(),
        Op::Copy => {
            let Some(AVal::Int(n0, n1)) = stack.pop() else {
                return false;
            };
            if n0 != n1 {
                return false;
            }
            let Ok(n) = usize::try_from(n0) else {
                return false;
            };
            if n > stack.len() || stack.len() + n > STACK {
                return false;
            }
            let from = stack.len() - n;
            stack.extend_from_within(from..);
            true
        }
        Op::Index => {
            let Some(AVal::Int(n0, n1)) = stack.pop() else {
                return false;
            };
            if n0 != n1 {
                return false;
            }
            let Ok(n) = usize::try_from(n0) else {
                return false;
            };
            if n >= stack.len() {
                return false;
            }
            let Some(&val) = stack.get(stack.len() - 1 - n) else {
                return false;
            };
            push_aval(stack, val)
        }
        Op::Roll => {
            let (Some(AVal::Int(j0, j1)), Some(AVal::Int(n0, n1))) = (stack.pop(), stack.pop())
            else {
                return false;
            };
            if j0 != j1 || n0 != n1 {
                return false;
            }
            let Ok(n) = usize::try_from(n0) else {
                return false;
            };
            if n > stack.len() {
                return false;
            }
            if n > 0 {
                let from = stack.len() - n;
                let shift = (i64::from(j0)).rem_euclid(n as i64) as usize;
                if let Some(window) = stack.get_mut(from..) {
                    window.rotate_right(shift);
                }
            }
            true
        }
    }
}
