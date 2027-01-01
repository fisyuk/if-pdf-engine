//! Definition files and the programs of marks of `-c`.
//!
//!
//! A non-PDF input with a `pdfmark` token, or a program of `-c` texts (`ps::is_program`), runs as a
//! small PostScript subset: the tokens of such a file, an operand stack, the operators `pdfmark def
//! file systemdict known get cvn currentpagedevice dup pop eq if ifelse stopped cleartomark print
//! =` and the pdfmark kinds `/DOCINFO`, `/OBJ`, `/PUT` and those of [`marks`]. The run gives
//! [`Definition`] edits, the text of `print` and `=`, and warnings; [`marks::apply`] puts the edits
//! into an output document. Anything outside the subset is an error with the input label and the
//! line.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_host::{AccessError, open_permitted, open_regular, plain_path};
use ifpdf_model::{Bytes, Dict, Document, Name, ObjId, Object, Permit, Put, Real, StreamData};

use super::parse::{Form, Switch, Value};
use crate::CliError;

pub mod marks;

/// Code of every definition file error and warning.
pub const CODE: &str = "postscript.pdfmark";

/// Command-line switches whose values are paths an input may read (`exec::file_access`).
pub const PERMIT_READ: [&str; 2] = ["--permit-file-read=", "--permit-file-all="];

/// Nesting of procedures, arrays, dictionaries and procedure calls.
const NESTING: usize = 64;

/// Units of work per run: executed tokens, PDF values built from `pdfmark` operands,
/// stack items a failed operator passed or copied, dictionary entries `get` and `known`
/// passed, keys `/PUT` passed, and [`UNIT`] bytes of a name or a string each time it is looked
/// up, compared or copied. No loop operator exists, but a name bound to a procedure that calls
/// itself twice would double the work at every level. Also the most tokens a file may hold: every
/// top-level token is executed.
const STEPS: u64 = 1 << 20;

/// Bytes of a name in one unit of work: a run handles at most 256 MiB, as [`RUN_BYTES`], and a
/// shorter name is free.
const UNIT: usize = 256;

/// The bytes that `file` may read in one run, and those a run may copy into the output. It has
/// nothing to do with the length of an input file.
const RUN_BYTES: usize = 256 << 20;

/// The bytes of a name in the text of `undefined`: the longest PostScript name (PLRM, Appendix B).
const SHOWN: usize = 127;

/// What a definition file run needs from the command line.
pub struct Context<'a> {
    /// Input label for messages.
    pub label: &'a str,
    /// The switches before this input, in command-line order: the `systemdict` defines,
    /// `-sProcessColorModel`.
    pub switches: &'a [Switch],
    /// Current folder: relative `file` paths resolve against it.
    pub cwd: &'a Path,
    /// What `file` may read (`exec::file_access`); `None`: any local path.
    pub permits: Option<&'a [Permit]>,
}

/// A PDF value of a definition: a named object reference is resolved when applied.
#[derive(Clone, Debug, PartialEq)]
enum Node {
    Leaf(Object),
    Named(usize),
    Array(Vec<Node>),
    Dict(Vec<(Name, Node)>),
}

/// An object defined by `/OBJ`.
#[derive(Clone, Debug, PartialEq)]
struct Named {
    name: Vec<u8>,
    /// `/type /stream` (with data) or `/type /dict`.
    stream: bool,
    dict: Vec<(Name, Node)>,
    data: Vec<u8>,
}

/// The edits of one definition file or program of `-c`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Definition {
    /// The input label or `-c`, for the lines [`marks::apply`] writes.
    label: String,
    marks: marks::Marks,
    /// `/DOCINFO` keys in order.
    info: Vec<(Name, Node)>,
    objects: Vec<Named>,
    /// The last `/PUT` of `/OutputIntents` into `{Catalog}`.
    intents: Option<Vec<Node>>,
}

/// Outcome of a run: edits, the text of `print` and `=`, warnings (`Warning: …` lines).
#[derive(Debug)]
pub struct Run {
    pub definition: Definition,
    pub printed: String,
    pub warnings: Vec<String>,
}

/// Whether bytes of a non-PDF input are a definition file: they hold a `pdfmark` name.
pub fn is_definition(bytes: &[u8]) -> bool {
    // Tokens cost memory: a file without the word is never tokenized.
    if !bytes.windows(7).any(|w| w == b"pdfmark") {
        return false;
    }
    match tokens(bytes, 1) {
        Ok(tokens) => mentions(&tokens),
        // A file the scanner refuses is still a definition file when the word is there:
        // the run then reports the scanner's error with its line.
        Err(_) => bytes.split(|b| !regular(*b)).any(|word| word == b"pdfmark"),
    }
}

fn mentions(tokens: &[Tok]) -> bool {
    tokens.iter().any(|t| match &t.kind {
        Kind::Exec(name) => name[..] == b"pdfmark"[..],
        Kind::Proc(body) => mentions(body),
        _ => false,
    })
}

/// Run a definition file.
pub fn run(bytes: &[u8], context: &Context<'_>) -> Result<Run, CliError> {
    execute(tokens(bytes, 1), context)
}

/// Run a program of marks: the arguments of its `-c` items, each scanned on its own, as in gs, and
/// counted as a new line. One `quit` at the end is dropped.
pub fn run_args(args: &[String], context: &Context<'_>) -> Result<Run, CliError> {
    let mut all = Vec::new();
    let mut line = 1u32;
    for arg in args {
        match tokens(arg.as_bytes(), line) {
            Ok(found) => all.extend(found),
            Err(e) => return execute(Err(e), context),
        }
        line = line.saturating_add(lines(arg.as_bytes())).saturating_add(1);
    }
    all.pop_if(|token| matches!(&token.kind, Kind::Exec(name) if name[..] == b"quit"[..]));
    execute(Ok(all), context)
}

/// Line ends in a text: LF, CR, CR LF.
fn lines(src: &[u8]) -> u32 {
    let ends = (src.iter().enumerate())
        .filter(|&(at, &b)| b == b'\n' || (b == b'\r' && src.get(at + 1) != Some(&b'\n')))
        .count();
    u32::try_from(ends).unwrap_or(u32::MAX)
}

fn execute(tokens: Result<Vec<Tok>, ScanError>, context: &Context<'_>) -> Result<Run, CliError> {
    let label = context.label;
    let tokens = tokens.map_err(|(line, error, what)| {
        CliError::new(CODE, format!("{label}:{line}: {error}: {what}"))
    })?;
    let mut machine = Machine::new(context);
    match machine.body(&tokens, 0) {
        Ok(()) => {}
        Err(Fail::Ps {
            error,
            line,
            what,
            unknown,
        }) => {
            let mut text = format!("{label}:{line}: {error} in {what}");
            if unknown {
                // The machine is small, and the text says so.
                let names: Vec<&str> = OPS.iter().map(|(name, _)| *name).collect();
                text = format!(
                    "{text}; pdfmarks run without a PostScript interpreter, with these operators \
                     alone: {} >>",
                    names.join(" ")
                );
            }
            return Err(CliError::new(CODE, text));
        }
        Err(Fail::Stop(e)) => return Err(e),
    }
    Ok(Run {
        definition: machine.definition,
        printed: String::from_utf8_lossy(&machine.printed).into_owned(),
        warnings: machine.warnings,
    })
}

// ---------------------------------------------------------------------------------------
// Tokens

#[derive(Clone, Debug)]
struct Tok {
    line: u32,
    kind: Kind,
}

#[derive(Clone, Debug)]
enum Kind {
    Int(i64),
    Real(f64),
    Str(Rc<[u8]>),
    /// `/name`.
    Lit(Rc<[u8]>),
    /// `name`, also `[`, `]`, `<<`, `>>`.
    Exec(Rc<[u8]>),
    /// `{ … }`: deferred.
    Proc(Rc<[Tok]>),
}

/// Scanner error: line, PostScript error name, what.
type ScanError = (u32, &'static str, String);

fn white(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\0')
}

/// A regular character (PLRM §3.2.2): not white space and not a delimiter.
fn regular(b: u8) -> bool {
    !white(b) && !b"()<>[]{}/%".contains(&b)
}

/// Tokens of a file or an argument whose first line is number `line`; procedures nest up to
/// [`NESTING`].
fn tokens(src: &[u8], mut line: u32) -> Result<Vec<Tok>, ScanError> {
    let mut frames: Vec<(u32, Vec<Tok>)> = vec![(0, Vec::new())];
    let mut i = 0;
    let mut count = 0u64;
    let syntax = |line: u32, what: &str| Err((line, "syntaxerror", what.to_owned()));
    while i < src.len() {
        let c = src[i];
        let start = line;
        let kind = match c {
            b'\n' => {
                line += 1;
                i += 1;
                continue;
            }
            b'\r' => {
                line += 1;
                i += 1;
                if src.get(i) == Some(&b'\n') {
                    i += 1;
                }
                continue;
            }
            _ if white(c) => {
                i += 1;
                continue;
            }
            b'%' => {
                while i < src.len() && !matches!(src[i], b'\r' | b'\n') {
                    i += 1;
                }
                continue;
            }
            b'(' => {
                let (bytes, next, lines) = string(src, i + 1).ok_or((
                    start,
                    "syntaxerror",
                    "unterminated string".to_owned(),
                ))?;
                i = next;
                line += lines;
                Kind::Str(bytes.into())
            }
            b'<' if src.get(i + 1) == Some(&b'<') => {
                i += 2;
                Kind::Exec(Rc::from(&b"<<"[..]))
            }
            b'<' => {
                let (bytes, next, lines) = hex(src, i + 1).ok_or((
                    start,
                    "syntaxerror",
                    "bad or unterminated hex string".to_owned(),
                ))?;
                i = next;
                line += lines;
                Kind::Str(bytes.into())
            }
            b'>' if src.get(i + 1) == Some(&b'>') => {
                i += 2;
                Kind::Exec(Rc::from(&b">>"[..]))
            }
            b'[' | b']' => {
                i += 1;
                Kind::Exec(Rc::from(&src[i - 1..i]))
            }
            b'{' => {
                if frames.len() > NESTING {
                    return Err((line, "limitcheck", "procedures nested too deeply".into()));
                }
                frames.push((line, Vec::new()));
                i += 1;
                continue;
            }
            b'}' => {
                i += 1;
                match frames.pop() {
                    Some((_, body)) if !frames.is_empty() => Kind::Proc(body.into()),
                    _ => return syntax(line, "unmatched }"),
                }
            }
            b'/' => {
                let immediate = src.get(i + 1) == Some(&b'/');
                i += if immediate { 2 } else { 1 };
                let from = i;
                while i < src.len() && regular(src[i]) {
                    i += 1;
                }
                let name: Rc<[u8]> = Rc::from(&src[from..i]);
                // `//name` (immediately evaluated) is looked up when executed here.
                if immediate {
                    Kind::Exec(name)
                } else {
                    Kind::Lit(name)
                }
            }
            _ if regular(c) => {
                let from = i;
                while i < src.len() && regular(src[i]) {
                    i += 1;
                }
                number(&src[from..i]).unwrap_or_else(|| Kind::Exec(Rc::from(&src[from..i])))
            }
            _ => return syntax(line, &format!("unexpected {:?}", char::from(c))),
        };
        count += 1;
        if count > STEPS {
            return Err((start, "limitcheck", format!("more than {STEPS} tokens")));
        }
        if let Some((_, body)) = frames.last_mut() {
            body.push(Tok { line: start, kind });
        }
    }
    if frames.len() > 1 {
        let open = frames.last().map_or(line, |(l, _)| *l);
        return syntax(open, "unterminated procedure");
    }
    Ok(frames.pop().map(|(_, body)| body).unwrap_or_default())
}

/// An integer or a real (PLRM §3.2.2); radix numbers are names here.
fn number(word: &[u8]) -> Option<Kind> {
    let text = std::str::from_utf8(word).ok()?;
    let digits = text.trim_start_matches(['+', '-']);
    if text.len() - digits.len() > 1 || digits.is_empty() {
        return None;
    }
    if digits.bytes().all(|b| b.is_ascii_digit()) {
        return Some(match text.parse::<i64>() {
            Ok(n) => Kind::Int(n),
            Err(_) => Kind::Real(text.parse().ok()?),
        });
    }
    let (mantissa, exponent) = match digits.find(['e', 'E']) {
        Some(at) => (&digits[..at], Some(&digits[at + 1..])),
        None => (digits, None),
    };
    let dots = mantissa.bytes().filter(|&b| b == b'.').count();
    let mantissa_ok = dots <= 1
        && mantissa.bytes().any(|b| b.is_ascii_digit())
        && mantissa.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit())
    });
    if !(mantissa_ok && exponent_ok) {
        return None;
    }
    text.parse::<f64>()
        .ok()
        .filter(|r| r.is_finite())
        .map(Kind::Real)
}

/// A literal string from just after `(`: bytes, the index after `)`, lines crossed.
fn string(src: &[u8], mut i: usize) -> Option<(Vec<u8>, usize, u32)> {
    let mut out = Vec::new();
    let mut depth = 1usize;
    let mut lines = 0u32;
    while i < src.len() {
        let c = src[i];
        i += 1;
        match c {
            b'(' => {
                depth += 1;
                out.push(c);
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((out, i, lines));
                }
                out.push(c);
            }
            b'\\' => {
                let n = *src.get(i)?;
                i += 1;
                match n {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'0'..=b'7' => {
                        let mut value = u32::from(n - b'0');
                        for _ in 0..2 {
                            match src.get(i) {
                                Some(&d @ b'0'..=b'7') => {
                                    value = value * 8 + u32::from(d - b'0');
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push((value & 0xFF) as u8);
                    }
                    // Backslash and end of line: both dropped (PLRM §3.2.2).
                    b'\n' => lines += 1,
                    b'\r' => {
                        lines += 1;
                        if src.get(i) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    other => out.push(other),
                }
            }
            // A bare end of line is read as LF.
            b'\r' => {
                lines += 1;
                if src.get(i) == Some(&b'\n') {
                    i += 1;
                }
                out.push(b'\n');
            }
            b'\n' => {
                lines += 1;
                out.push(b'\n');
            }
            _ => out.push(c),
        }
    }
    None
}

/// A hex string from just after `<`: white space skipped, an odd last digit padded with 0.
fn hex(src: &[u8], mut i: usize) -> Option<(Vec<u8>, usize, u32)> {
    let mut out = Vec::new();
    let mut high: Option<u8> = None;
    let mut lines = 0u32;
    while i < src.len() {
        let c = src[i];
        i += 1;
        let digit = match c {
            b'>' => {
                if let Some(h) = high {
                    out.push(h << 4);
                }
                return Some((out, i, lines));
            }
            b'\n' => {
                lines += 1;
                continue;
            }
            b'\r' => {
                if src.get(i) != Some(&b'\n') {
                    lines += 1;
                }
                continue;
            }
            _ if white(c) => continue,
            _ => char::from(c).to_digit(16)? as u8,
        };
        match high.take() {
            Some(h) => out.push(h << 4 | digit),
            None => high = Some(digit),
        }
    }
    None
}

// ---------------------------------------------------------------------------------------
// Values and the machine

/// An array or a dictionary on the stack, with its nesting depth.
#[derive(Debug)]
struct Agg {
    items: Vec<V>,
    depth: usize,
}

#[derive(Clone, Debug)]
enum V {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Str(Rc<[u8]>),
    Name(Rc<[u8]>),
    Proc(Rc<[Tok]>),
    Mark,
    Array(Rc<Agg>),
    /// Keys and values alternate.
    Dict(Rc<Agg>),
    File(Rc<[u8]>),
    Op(Op),
    System,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Pdfmark,
    Def,
    File,
    Systemdict,
    Known,
    Get,
    Cvn,
    CurrentPageDevice,
    Dup,
    Pop,
    Eq,
    If,
    Ifelse,
    Stopped,
    Cleartomark,
    Print,
    Show,
    Mark,
    ArrayEnd,
    DictEnd,
}

const OPS: [(&str, Op); 20] = [
    ("pdfmark", Op::Pdfmark),
    ("def", Op::Def),
    ("file", Op::File),
    ("systemdict", Op::Systemdict),
    ("known", Op::Known),
    ("get", Op::Get),
    ("cvn", Op::Cvn),
    ("currentpagedevice", Op::CurrentPageDevice),
    ("dup", Op::Dup),
    ("pop", Op::Pop),
    ("eq", Op::Eq),
    ("if", Op::If),
    ("ifelse", Op::Ifelse),
    ("stopped", Op::Stopped),
    ("cleartomark", Op::Cleartomark),
    ("print", Op::Print),
    ("=", Op::Show),
    ("[", Op::Mark),
    ("<<", Op::Mark),
    ("]", Op::ArrayEnd),
];

/// A PostScript error (`stopped` catches it) or a refusal (it does not).
enum Fail {
    Ps {
        error: &'static str,
        line: u32,
        what: String,
        /// A name the machine does not know, not a key that is absent.
        unknown: bool,
    },
    Stop(CliError),
}

struct Machine<'a> {
    context: &'a Context<'a>,
    stack: Vec<V>,
    user: BTreeMap<Vec<u8>, V>,
    definition: Definition,
    printed: Vec<u8>,
    warnings: Vec<String>,
    /// `undefined` warnings given: one per line and name.
    warned: BTreeSet<(u32, String)>,
    /// Units of work so far, at most [`STEPS`].
    steps: Cell<u64>,
    /// Index of each `/OBJ` name in `definition.objects`.
    names: BTreeMap<Vec<u8>, usize>,
    /// Bytes read by `file` so far; at most [`RUN_BYTES`] per run.
    read: usize,
    /// Bytes copied into the output so far: stream data, the text of `print` and `=`,
    /// strings and names of `/DOCINFO`, `/PUT` and `/OutputIntents` values; at most
    /// [`RUN_BYTES`] per run, as a loop may copy one value again and again.
    written: Cell<usize>,
    line: u32,
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The name in the text of `undefined`, which a warning keeps: at most [`SHOWN`] bytes, then `...`.
fn short(name: &[u8]) -> String {
    match name.get(..SHOWN) {
        Some(head) if name.len() > SHOWN => format!("{}...", text(head)),
        _ => text(name),
    }
}

impl<'a> Machine<'a> {
    fn new(context: &'a Context<'a>) -> Self {
        Machine {
            context,
            stack: Vec::new(),
            user: BTreeMap::new(),
            definition: Definition {
                label: context.label.to_owned(),
                ..Definition::default()
            },
            printed: Vec::new(),
            warnings: Vec::new(),
            warned: BTreeSet::new(),
            steps: Cell::new(0),
            names: BTreeMap::new(),
            read: 0,
            written: Cell::new(0),
            line: 0,
        }
    }

    /// Count `bytes` about to be copied into the output; past [`RUN_BYTES`] per
    /// run the run is refused (`stopped` does not catch it) before the copy.
    fn charge(&self, bytes: usize) -> Result<(), Fail> {
        let limit = RUN_BYTES;
        match self.written.get().checked_add(bytes) {
            Some(total) if total <= limit => {
                self.written.set(total);
                Ok(())
            }
            _ => Err(self.refuse(format!(
                "limitcheck: more than {limit} bytes of stream data, strings and printed text"
            ))),
        }
    }

    /// Count `n` units of work; past [`STEPS`] per run the run is refused (`stopped` does
    /// not catch it).
    fn step(&self, n: usize) -> Result<(), Fail> {
        let steps = self.steps.get().saturating_add(n as u64);
        self.steps.set(steps);
        if steps > STEPS {
            return Err(self.refuse(format!("limitcheck: more than {STEPS} steps")));
        }
        Ok(())
    }

    /// Count `n` bytes about to be looked up, compared or copied: 1 for each [`UNIT`].
    fn weigh(&self, n: usize) -> Result<(), Fail> {
        self.step(n / UNIT)
    }

    /// Count a lookup of `name` in a map of `entries` keys, which compares it once per level.
    fn weigh_in(&self, name: &[u8], entries: usize) -> Result<(), Fail> {
        let levels = usize::BITS - entries.leading_zeros();
        self.step((name.len() / UNIT).saturating_mul(levels.max(1) as usize))
    }

    fn ps(&self, error: &'static str, what: impl Into<String>) -> Fail {
        Fail::Ps {
            error,
            line: self.line,
            what: what.into(),
            unknown: false,
        }
    }

    fn refuse(&self, what: impl std::fmt::Display) -> Fail {
        Fail::Stop(CliError::new(
            CODE,
            format!("{}:{}: {what}", self.context.label, self.line),
        ))
    }

    fn body(&mut self, tokens: &[Tok], depth: usize) -> Result<(), Fail> {
        if depth > NESTING {
            return Err(self.refuse("limitcheck: procedure calls nested too deeply"));
        }
        for token in tokens {
            self.line = token.line;
            self.step(1)?;
            match &token.kind {
                Kind::Int(n) => self.stack.push(V::Int(*n)),
                Kind::Real(r) => self.stack.push(V::Real(*r)),
                Kind::Str(s) => self.stack.push(V::Str(s.clone())),
                Kind::Lit(n) => self.stack.push(V::Name(n.clone())),
                Kind::Proc(p) => self.stack.push(V::Proc(p.clone())),
                Kind::Exec(name) => self.exec(name, depth)?,
            }
        }
        Ok(())
    }

    /// Look a name up: the file's definitions, then `systemdict`.
    fn lookup(&self, name: &[u8]) -> Option<V> {
        self.user.get(name).cloned().or_else(|| self.system(name))
    }

    /// `systemdict`: operators, `true`, `false`, `null`, then the command-line defines
    /// (the last of a name wins).
    fn system(&self, name: &[u8]) -> Option<V> {
        if let Some((_, op)) = OPS.iter().find(|(n, _)| n.as_bytes() == name) {
            return Some(V::Op(*op));
        }
        match name {
            b">>" => return Some(V::Op(Op::DictEnd)),
            b"true" => return Some(V::Bool(true)),
            b"false" => return Some(V::Bool(false)),
            b"null" => return Some(V::Null),
            _ => {}
        }
        self.context
            .switches
            .iter()
            .rev()
            .filter(|s| s.name.as_bytes() == name)
            .find_map(define)
    }

    fn exec(&mut self, name: &Rc<[u8]>, depth: usize) -> Result<(), Fail> {
        self.weigh_in(name, self.user.len())?;
        match self.lookup(name) {
            Some(V::Op(op)) => self.op(op, depth),
            Some(V::Proc(body)) => self.body(&body, depth + 1),
            Some(value) => {
                self.stack.push(value);
                Ok(())
            }
            None => Err(Fail::Ps {
                error: "undefined",
                line: self.line,
                what: short(name),
                unknown: true,
            }),
        }
    }

    fn need(&self, n: usize, op: &str) -> Result<(), Fail> {
        if self.stack.len() < n {
            return Err(self.ps("stackunderflow", op));
        }
        Ok(())
    }

    /// The value `back` places below the top (0 — the top).
    fn at(&self, back: usize) -> &V {
        &self.stack[self.stack.len() - 1 - back]
    }

    fn drop_n(&mut self, n: usize) {
        let len = self.stack.len() - n;
        self.stack.truncate(len);
    }

    /// The place of the topmost mark. A search without a mark passed the whole stack, which
    /// `stopped` leaves for the next search: it is charged.
    fn mark(&self, op: &str) -> Result<usize, Fail> {
        match self.stack.iter().rposition(|v| matches!(v, V::Mark)) {
            Some(at) => Ok(at),
            None => {
                self.step(self.stack.len())?;
                Err(self.ps("unmatchedmark", op))
            }
        }
    }

    fn proc_at(&self, back: usize, op: &str) -> Result<Rc<[Tok]>, Fail> {
        match self.at(back) {
            V::Proc(p) => Ok(p.clone()),
            _ => Err(self.ps("typecheck", op)),
        }
    }

    fn bool_at(&self, back: usize, op: &str) -> Result<bool, Fail> {
        match self.at(back) {
            V::Bool(b) => Ok(*b),
            _ => Err(self.ps("typecheck", op)),
        }
    }

    fn aggregate(&self, items: Vec<V>) -> Result<Rc<Agg>, Fail> {
        let depth = 1 + items.iter().map(depth).max().unwrap_or(0);
        if depth > NESTING {
            return Err(self.refuse("limitcheck: arrays or dictionaries nested too deeply"));
        }
        Ok(Rc::new(Agg { items, depth }))
    }

    fn op(&mut self, op: Op, depth: usize) -> Result<(), Fail> {
        match op {
            Op::Mark => self.stack.push(V::Mark),
            Op::ArrayEnd => {
                let at = self.mark("]")?;
                let items = self.stack.split_off(at + 1);
                let array = self.aggregate(items)?;
                self.stack.pop();
                self.stack.push(V::Array(array));
            }
            Op::DictEnd => {
                let at = self.mark(">>")?;
                if (self.stack.len() - at - 1) % 2 == 1 {
                    // The items stay for the next search: charged.
                    self.step(self.stack.len() - at)?;
                    return Err(self.ps("rangecheck", ">>"));
                }
                let items = self.stack.split_off(at + 1);
                let dict = self.aggregate(items)?;
                self.stack.pop();
                self.stack.push(V::Dict(dict));
            }
            Op::Cleartomark => {
                let at = self.mark("cleartomark")?;
                self.stack.truncate(at);
            }
            Op::Dup => {
                self.need(1, "dup")?;
                self.stack.push(self.at(0).clone());
            }
            Op::Pop => {
                self.need(1, "pop")?;
                self.stack.pop();
            }
            Op::Eq => {
                self.need(2, "eq")?;
                if let (V::Str(a) | V::Name(a), V::Str(b) | V::Name(b)) = (self.at(1), self.at(0)) {
                    self.weigh(a.len().min(b.len()))?;
                }
                let same = equal(self.at(1), self.at(0));
                self.drop_n(2);
                self.stack.push(V::Bool(same));
            }
            Op::Def => {
                self.need(2, "def")?;
                let key = match self.at(1) {
                    V::Name(n) | V::Str(n) => n.clone(),
                    _ => return Err(self.ps("typecheck", "def")),
                };
                self.weigh_in(&key, self.user.len())?;
                let value = self.at(0).clone();
                self.drop_n(2);
                self.user.insert(key.to_vec(), value);
            }
            Op::Systemdict => self.stack.push(V::System),
            Op::CurrentPageDevice => {
                let model = self
                    .context
                    .switches
                    .iter()
                    .rev()
                    .find(|s| s.name == "ProcessColorModel" && matches!(s.form, Form::S | Form::D))
                    .and_then(|s| s.value.text())
                    .unwrap_or("DeviceRGB");
                let items = vec![
                    V::Name(Rc::from(&b"ProcessColorModel"[..])),
                    V::Name(Rc::from(model.as_bytes())),
                ];
                let dict = self.aggregate(items)?;
                self.stack.push(V::Dict(dict));
            }
            Op::Known | Op::Get => {
                let name = if op == Op::Known { "known" } else { "get" };
                self.need(2, name)?;
                let key = match self.at(0) {
                    V::Name(n) | V::Str(n) => n.clone(),
                    _ => return Err(self.ps("typecheck", name)),
                };
                self.weigh(key.len())?;
                let found = match self.at(1) {
                    V::System => self.system(&key),
                    V::Dict(dict) => {
                        let mut found = None;
                        for pair in dict.items.chunks(2) {
                            // Charged inside the search: a dictionary can hold one long key in
                            // every item.
                            self.step(1 + key.len() / UNIT)?;
                            if matches!(&pair[0], V::Name(n) | V::Str(n) if n[..] == key[..]) {
                                found = Some(pair[1].clone());
                                break;
                            }
                        }
                        found
                    }
                    _ => return Err(self.ps("typecheck", name)),
                };
                let value = match (op, found) {
                    (Op::Known, found) => V::Bool(found.is_some()),
                    (_, Some(value)) => value,
                    (_, None) => return Err(self.ps("undefined", short(&key))),
                };
                self.drop_n(2);
                self.stack.push(value);
            }
            Op::Cvn => {
                self.need(1, "cvn")?;
                let V::Str(s) = self.at(0) else {
                    return Err(self.ps("typecheck", "cvn"));
                };
                let name = V::Name(s.clone());
                self.drop_n(1);
                self.stack.push(name);
            }
            Op::If => {
                self.need(2, "if")?;
                let body = self.proc_at(0, "if")?;
                let yes = self.bool_at(1, "if")?;
                self.drop_n(2);
                if yes {
                    self.body(&body, depth + 1)?;
                }
            }
            Op::Ifelse => {
                self.need(3, "ifelse")?;
                let no = self.proc_at(0, "ifelse")?;
                let yes = self.proc_at(1, "ifelse")?;
                let which = self.bool_at(2, "ifelse")?;
                self.drop_n(3);
                self.body(if which { &yes } else { &no }, depth + 1)?;
            }
            Op::Stopped => {
                self.need(1, "stopped")?;
                let body = self.proc_at(0, "stopped")?;
                self.drop_n(1);
                match self.body(&body, depth + 1) {
                    Ok(()) => self.stack.push(V::Bool(false)),
                    Err(Fail::Ps {
                        error, line, what, ..
                    }) => {
                        // An operator outside the subset is never silent (C5, errors).
                        if error == "undefined" && self.warned.insert((line, what.clone())) {
                            self.warnings.push(format!(
                                "Warning: {CODE}: {}:{line}: {what} undefined",
                                self.context.label
                            ));
                        }
                        self.stack.push(V::Bool(true));
                    }
                    Err(stop) => return Err(stop),
                }
            }
            Op::Print => {
                self.need(1, "print")?;
                let V::Str(s) = self.at(0).clone() else {
                    return Err(self.ps("typecheck", "print"));
                };
                self.charge(s.len())?;
                self.printed.extend_from_slice(&s);
                self.drop_n(1);
            }
            Op::Show => {
                self.need(1, "=")?;
                let shown = show(self.at(0));
                self.charge(shown.len() + 1)?;
                self.printed.extend_from_slice(&shown);
                self.printed.push(b'\n');
                self.drop_n(1);
            }
            Op::File => self.file()?,
            Op::Pdfmark => self.pdfmark()?,
        }
        Ok(())
    }

    /// `(path) (r) file` (C5, `file`).
    fn file(&mut self) -> Result<(), Fail> {
        self.need(2, "file")?;
        let (V::Str(path), V::Str(mode)) = (self.at(1), self.at(0)) else {
            return Err(self.ps("typecheck", "file"));
        };
        if &mode[..] != b"r" {
            return Err(self.ps("invalidfileaccess", "file"));
        }
        self.weigh(path.len())?;
        let Ok(path) = std::str::from_utf8(path) else {
            return Err(self.ps("undefinedfilename", "file"));
        };
        let path = plain_path(&self.context.cwd.join(path));
        let opened = match self.context.permits {
            Some(permits) => open_permitted(&path, permits),
            None => open_regular(&path),
        };
        let file = opened.map_err(|error| match error {
            // Only a permitted path tells that it is missing.
            AccessError::Missing => self.ps("undefinedfilename", "file"),
            _ => self.ps("invalidfileaccess", "file"),
        })?;
        let unreadable = |_| self.ps("invalidfileaccess", "file");
        let limit = RUN_BYTES;
        let left = limit.saturating_sub(self.read) as u64;
        if file.metadata().map_err(unreadable)?.len() > left {
            return Err(self.ps("limitcheck", "file"));
        }
        let mut bytes = Vec::new();
        (file.take(left + 1).read_to_end(&mut bytes)).map_err(unreadable)?;
        if bytes.len() as u64 > left {
            return Err(self.ps("limitcheck", "file"));
        }
        self.read += bytes.len();
        self.drop_n(2);
        self.stack.push(V::File(bytes.into()));
        Ok(())
    }

    /// `[ … /KIND pdfmark`.
    fn pdfmark(&mut self) -> Result<(), Fail> {
        let at = self.mark("pdfmark")?;
        let Some(V::Name(kind)) = self.stack.last().filter(|_| self.stack.len() > at + 1) else {
            self.step(self.stack.len() - at)?;
            return Err(self.ps("typecheck", "pdfmark"));
        };
        let kind = kind.clone();
        let operands: Vec<V> = self.stack[at + 1..self.stack.len() - 1].to_vec();
        let done = match &kind[..] {
            b"DOCINFO" => self.docinfo(&operands),
            b"OBJ" => self.obj(&operands),
            b"PUT" => self.put(&operands),
            b"PAGES" => self.pages(&operands),
            b"PAGE" => self.page(&operands),
            b"OUT" => self.out(&operands),
            b"DOCVIEW" => self.docview(&operands),
            other => {
                return Err(self.refuse(format!(
                    "/{} pdfmark is not supported; the kinds taken are /DOCINFO, /PAGES, /PAGE, \
                     /OUT, /DOCVIEW, /OBJ and /PUT",
                    text(other)
                )));
            }
        };
        if let Err(e) = done {
            // The mark search passed the operands and copied them; they stay for the next
            // attempt: charged.
            self.step(self.stack.len() - at)?;
            return Err(e);
        }
        self.stack.truncate(at);
        Ok(())
    }

    fn pairs<'v>(&self, operands: &'v [V]) -> Result<Vec<(Name, &'v V)>, Fail> {
        if operands.len() % 2 == 1 {
            return Err(self.ps("rangecheck", "pdfmark"));
        }
        operands
            .chunks(2)
            .map(|pair| match &pair[0] {
                V::Name(n) => {
                    self.charge(n.len())?;
                    Ok((Name::new(n.to_vec()), &pair[1]))
                }
                _ => Err(self.ps("typecheck", "pdfmark")),
            })
            .collect()
    }

    fn docinfo(&mut self, operands: &[V]) -> Result<(), Fail> {
        let mut info = Vec::new();
        for (key, value) in self.pairs(operands)? {
            info.push((key, self.node(value)?));
        }
        self.definition.info.extend(info);
        Ok(())
    }

    fn obj(&mut self, operands: &[V]) -> Result<(), Fail> {
        let mut name = None;
        let mut stream = None;
        for (key, value) in self.pairs(operands)? {
            match (key.as_bytes(), value) {
                (b"_objdef", V::Proc(p)) => name = single(p),
                (b"type", V::Name(t)) if &t[..] == b"stream" => stream = Some(true),
                (b"type", V::Name(t)) if &t[..] == b"dict" => stream = Some(false),
                _ => {
                    return Err(self.refuse(format!(
                        "/OBJ takes /_objdef {{name}} and /type /stream or /dict, not /{}",
                        text(key.as_bytes())
                    )));
                }
            }
        }
        let (Some(name), Some(stream)) = (name, stream) else {
            return Err(self.refuse("/OBJ needs /_objdef {name} and /type /stream or /dict"));
        };
        if self.index(name)?.is_some() || name == b"Catalog" {
            return Err(self.refuse(format!("object {{{}}} defined twice", text(name))));
        }
        self.names
            .insert(name.to_vec(), self.definition.objects.len());
        self.definition.objects.push(Named {
            name: name.to_vec(),
            stream,
            dict: Vec::new(),
            data: Vec::new(),
        });
        Ok(())
    }

    /// The object of the name `{n}`: its lookup, and the insert and the text that may follow, are
    /// charged here.
    fn index(&self, name: &[u8]) -> Result<Option<usize>, Fail> {
        self.weigh_in(name, self.names.len())?;
        Ok(self.names.get(name).copied())
    }

    fn put(&mut self, operands: &[V]) -> Result<(), Fail> {
        let [target, value] = operands else {
            return Err(self.ps("rangecheck", "pdfmark"));
        };
        let V::Proc(target) = target else {
            return Err(self.ps("typecheck", "pdfmark"));
        };
        let Some(target) = single(target) else {
            return Err(self.ps("typecheck", "pdfmark"));
        };
        if target == b"Catalog" {
            let pairs = match value {
                V::Dict(dict) => self.pairs(&dict.items)?,
                _ => return Err(self.refuse("/PUT into {Catalog} takes a dictionary")),
            };
            for (key, value) in pairs {
                match (key.as_bytes(), value) {
                    (b"OutputIntents", V::Array(items)) => {
                        let nodes = items
                            .items
                            .iter()
                            .map(|v| self.node(v))
                            .collect::<Result<Vec<_>, _>>()?;
                        self.definition.intents = Some(nodes);
                    }
                    _ => {
                        return Err(self.refuse(format!(
                            "/PUT of /{} into {{Catalog}} is not supported; only /OutputIntents [ … ]",
                            text(key.as_bytes())
                        )));
                    }
                }
            }
            return Ok(());
        }
        let Some(index) = self.index(target)? else {
            return Err(self.refuse(format!(
                "/PUT into {{{}}}: not an object defined by /OBJ",
                text(target)
            )));
        };
        let stream = self.definition.objects[index].stream;
        match value {
            V::Dict(dict) => {
                let mut nodes = Vec::new();
                for (key, value) in self.pairs(&dict.items)? {
                    nodes.push((key, self.node(value)?));
                }
                let nodes = last_wins(nodes);
                let held = &self.definition.objects[index].dict;
                self.step(
                    held.iter()
                        .map(|(k, _)| 1 + k.as_bytes().len() / UNIT)
                        .sum(),
                )?;
                let object = &mut self.definition.objects[index];
                {
                    let new: BTreeSet<&[u8]> = nodes.iter().map(|(k, _)| k.as_bytes()).collect();
                    object.dict.retain(|(k, _)| !new.contains(k.as_bytes()));
                }
                object.dict.extend(nodes);
            }
            V::Str(bytes) | V::File(bytes) if stream => {
                self.charge(bytes.len())?;
                self.definition.objects[index].data.extend_from_slice(bytes);
            }
            _ => {
                return Err(self.refuse(format!(
                    "/PUT into {{{}}}: a dictionary, or a string or a file into a stream",
                    text(target)
                )));
            }
        }
        Ok(())
    }

    /// A pdfmark operand as a PDF value; a one-name procedure is a named object.
    fn node(&self, value: &V) -> Result<Node, Fail> {
        // An array shared through `Rc` is built once per reference: each node is charged.
        self.step(1)?;
        Ok(match value {
            V::Null => Node::Leaf(Object::Null),
            V::Bool(b) => Node::Leaf(Object::Bool(*b)),
            V::Int(n) => Node::Leaf(Object::Int(*n)),
            V::Real(r) => Node::Leaf(Object::Real(
                Real::new(*r).map_err(|_| self.ps("rangecheck", "pdfmark"))?,
            )),
            V::Str(s) => {
                self.charge(s.len())?;
                Node::Leaf(Object::Str(s.to_vec()))
            }
            V::Name(n) => {
                self.charge(n.len())?;
                Node::Leaf(Object::Name(Name::new(n.to_vec())))
            }
            V::Array(items) => Node::Array(
                items
                    .items
                    .iter()
                    .map(|v| self.node(v))
                    .collect::<Result<_, _>>()?,
            ),
            V::Dict(dict) => {
                let mut pairs = Vec::new();
                for (key, value) in self.pairs(&dict.items)? {
                    pairs.push((key, self.node(value)?));
                }
                Node::Dict(last_wins(pairs))
            }
            V::Proc(p) => {
                let Some(name) = single(p) else {
                    return Err(self.ps("typecheck", "pdfmark"));
                };
                match self.index(name)? {
                    Some(index) => Node::Named(index),
                    None => {
                        return Err(self.refuse(format!(
                            "{{{}}} is not an object defined by /OBJ",
                            text(name)
                        )));
                    }
                }
            }
            V::Mark | V::File(_) | V::Op(_) | V::System => {
                return Err(self.ps("typecheck", "pdfmark"));
            }
        })
    }
}

/// Pairs with each key once: its last value, at the place of its last occurrence.
fn last_wins(pairs: Vec<(Name, Node)>) -> Vec<(Name, Node)> {
    let keep: Vec<bool> = {
        let mut last: BTreeMap<&[u8], usize> = BTreeMap::new();
        for (i, (key, _)) in pairs.iter().enumerate() {
            last.insert(key.as_bytes(), i);
        }
        pairs
            .iter()
            .enumerate()
            .map(|(i, (key, _))| last.get(key.as_bytes()) == Some(&i))
            .collect()
    };
    pairs
        .into_iter()
        .zip(keep)
        .filter_map(|(pair, keep)| keep.then_some(pair))
        .collect()
}

/// The name of a one-name procedure `{n}`.
fn single(body: &[Tok]) -> Option<&[u8]> {
    match body {
        [
            Tok {
                kind: Kind::Exec(n),
                ..
            },
        ] => Some(n),
        _ => None,
    }
}

fn depth(value: &V) -> usize {
    match value {
        V::Array(agg) | V::Dict(agg) => agg.depth,
        _ => 0,
    }
}

/// A command-line define as a `systemdict` value (C5): `-sX=v` a string, `-dX` true,
/// `-dX=v` as `parse` types it.
fn define(switch: &Switch) -> Option<V> {
    let bytes = |s: &str| Rc::from(s.as_bytes());
    match (switch.form, &switch.value) {
        (Form::S, Value::Str(s) | Value::Name(s)) => Some(V::Str(bytes(s))),
        (Form::D, Value::Bool(b)) => Some(V::Bool(*b)),
        (Form::D, Value::Int(n)) => Some(V::Int(*n)),
        (Form::D, Value::Real(r)) => Some(V::Real(*r)),
        (Form::D, Value::Null) => Some(V::Null),
        (Form::D, Value::Name(s)) => Some(V::Name(bytes(s))),
        (Form::D, Value::Str(s)) => Some(V::Str(bytes(s))),
        _ => None,
    }
}

/// `eq` (PLRM): numbers by value, a string and a name by their text.
fn equal(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Int(x), V::Int(y)) => x == y,
        (V::Int(x), V::Real(y)) | (V::Real(y), V::Int(x)) => (*x as f64) == *y,
        (V::Real(x), V::Real(y)) => x == y,
        (V::Bool(x), V::Bool(y)) => x == y,
        (V::Null, V::Null) | (V::Mark, V::Mark) | (V::System, V::System) => true,
        (V::Str(x) | V::Name(x), V::Str(y) | V::Name(y)) => x == y,
        (V::Op(x), V::Op(y)) => x == y,
        (V::Array(x), V::Array(y)) | (V::Dict(x), V::Dict(y)) => Rc::ptr_eq(x, y),
        (V::Proc(x), V::Proc(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

/// Text of `=`.
fn show(value: &V) -> Vec<u8> {
    match value {
        V::Str(s) | V::Name(s) => s.to_vec(),
        V::Int(n) => n.to_string().into_bytes(),
        V::Real(r) if r.fract() == 0.0 && r.abs() < 1e15 => format!("{r:.1}").into_bytes(),
        V::Real(r) => r.to_string().into_bytes(),
        V::Bool(b) => b.to_string().into_bytes(),
        V::Null => b"null".to_vec(),
        _ => b"--nostringval--".to_vec(),
    }
}

// ---------------------------------------------------------------------------------------
// Applying

/// The output condition the definitions of a run bring, known before they are applied.
#[derive(Clone, Debug, PartialEq)]
pub enum Condition {
    /// No definition sets `/OutputIntents`: those of the document count.
    Document,
    /// The last definition that sets them has no CMYK profile among them: the profile of its first
    /// PDF/X intent with one, else of its first intent with one, if there is any.
    NotCmyk(Option<Arc<[u8]>>),
    /// The CMYK profiles of the last definition that sets them.
    Cmyk {
        /// Of its first PDF/X intent with one (ISO 15930-7, 6.4.2.1: the others are ignored), else
        /// of its first intent with one.
        profile: Arc<[u8]>,
        /// Of its first `GTS_PDFX` intent with one.
        pdfx: Option<Arc<[u8]>>,
        /// Of its first `GTS_PDFA1` intent with one.
        pdfa: Option<Arc<[u8]>>,
    },
}

/// The [`Condition`] of `definitions`, sorted as [`marks::apply`] takes them.
pub fn condition(definitions: &[(marks::Place, &Definition)]) -> Condition {
    let last = |(_, d): &(marks::Place, &'_ Definition)| d.intents.is_some();
    let Some((_, definition)) = definitions.iter().rfind(|d| last(d)) else {
        return Condition::Document;
    };
    let object = |node: &Node| match node {
        Node::Named(index) => definition.objects.get(*index),
        _ => None,
    };
    let value = |intent: &'_ Node, name: &[u8]| {
        let pairs = match intent {
            Node::Dict(pairs) => pairs,
            node => &object(node)?.dict,
        };
        let (_, value) = pairs.iter().rfind(|(key, _)| key.as_bytes() == name)?;
        Some(value.clone())
    };
    // A stable sort: the PDF/X intents first.
    let mut intents: Vec<&Node> = definition.intents.iter().flatten().collect();
    let is = |intent: &Node, subtype: &[u8]| match value(intent, b"S") {
        Some(Node::Leaf(Object::Name(name))) => name.as_bytes() == subtype,
        _ => false,
    };
    intents.sort_by_key(|intent| !is(intent, b"GTS_PDFX"));
    let profile = |intent: &Node| {
        let stream = value(intent, b"DestOutputProfile")?;
        let stream = object(&stream).filter(|named| named.stream)?;
        Some(stream.data.as_slice())
    };
    let mut profiles = intents.iter().filter_map(|intent| profile(intent));
    // The data space of the header: ICC.1:2010, 7.2.6, bytes 16-19.
    let cmyk = |data: &&[u8]| data.get(16..20) == Some(b"CMYK".as_slice());
    let of = |subtype: &[u8]| {
        let own = intents.iter().filter(|intent| is(intent, subtype));
        own.filter_map(|intent| profile(intent))
            .find(cmyk)
            .map(Arc::from)
    };
    match profiles.clone().find(cmyk) {
        Some(data) => Condition::Cmyk {
            profile: Arc::from(data),
            pdfx: of(b"GTS_PDFX"),
            pdfa: of(b"GTS_PDFA1"),
        },
        None => Condition::NotCmyk(profiles.next().map(Arc::from)),
    }
}

/// Apply a definition to an output document (C5, "Applying") in one batch: the
/// `/OutputIntents` of `{Catalog}` replaced, the named objects reachable from it and from
/// the Info keys added (streams as plain data, the write compresses them), the `/DOCINFO`
/// keys merged into Info but those `keeps` names: the input's own, of a definition before the PDF
/// input whose Info the output carries.
fn apply(
    doc: &mut Document,
    definition: &Definition,
    keeps: impl Fn(&[u8]) -> bool,
) -> Result<(), ifpdf_model::Error> {
    if definition.info.is_empty() && definition.intents.is_none() {
        return Ok(());
    }
    // Named objects reachable from the edits, in the order first reached.
    let mut order: BTreeSet<usize> = BTreeSet::new();
    let mut pending: Vec<&Node> = definition.info.iter().map(|(_, n)| n).collect();
    pending.extend(definition.intents.iter().flatten());
    while let Some(node) = pending.pop() {
        match node {
            Node::Leaf(_) => {}
            Node::Named(index) => {
                if order.insert(*index) {
                    pending.extend(definition.objects[*index].dict.iter().map(|(_, n)| n));
                }
            }
            Node::Array(items) => pending.extend(items),
            Node::Dict(pairs) => pending.extend(pairs.iter().map(|(_, n)| n)),
        }
    }
    doc.batch(|batch| {
        let mut ids: BTreeMap<usize, ObjId> = BTreeMap::new();
        for &index in &order {
            ids.insert(index, batch.add(Put::Object(Object::Null))?);
        }
        for &index in &order {
            let named = &definition.objects[index];
            let dict = dict(&named.dict, &ids)?;
            let value = if named.stream {
                let mut dict = dict;
                for key in [&b"Length"[..], b"Filter", b"DecodeParms"] {
                    dict.remove(key);
                }
                Put::Stream {
                    dict,
                    data: StreamData::Plain(Bytes::from(named.data.clone())),
                }
            } else {
                Put::Object(Object::Dict(dict))
            };
            batch.put(ids[&index], value)?;
        }
        if let Some(intents) = &definition.intents {
            let array = Object::Array(
                intents
                    .iter()
                    .map(|n| object(n, &ids))
                    .collect::<Result<_, _>>()?,
            );
            let root = batch.store().root().ok_or_else(|| {
                ifpdf_model::Error::new(ifpdf_model::ErrorKind::Malformed, "no catalog")
            })?;
            batch.edit(root, |put| match put {
                Put::Object(Object::Dict(catalog)) => {
                    catalog.insert(Name::new("OutputIntents"), array);
                    Ok(())
                }
                _ => Err(ifpdf_model::Error::new(
                    ifpdf_model::ErrorKind::Malformed,
                    "the catalog is not a dictionary",
                )),
            })?;
        }
        if !definition.info.is_empty() {
            let (id, mut info) = batch.info()?.unwrap_or_default();
            for (key, node) in &definition.info {
                if !keeps(key.as_bytes()) {
                    info.insert(key.clone(), object(node, &ids)?);
                }
            }
            batch.put_info(id, info)?;
        }
        Ok(())
    })
}

fn object(node: &Node, ids: &BTreeMap<usize, ObjId>) -> Result<Object, ifpdf_model::Error> {
    Ok(match node {
        Node::Leaf(o) => o.clone(),
        Node::Named(index) => ids.get(index).map_or(Object::Null, |id| Object::Ref(*id)),
        Node::Array(items) => Object::Array(
            items
                .iter()
                .map(|n| object(n, ids))
                .collect::<Result<_, _>>()?,
        ),
        Node::Dict(pairs) => Object::Dict(dict(pairs, ids)?),
    })
}

fn dict(pairs: &[(Name, Node)], ids: &BTreeMap<usize, ObjId>) -> Result<Dict, ifpdf_model::Error> {
    let mut dict = Dict::default();
    for (key, node) in pairs {
        dict.insert(key.clone(), object(node, ids)?);
    }
    Ok(dict)
}

/// Thread CPU clock of `tests::obj_definitions_scale_linearly`: the helper of the linearity
/// tests of `ifpdf-cos`, included as is. Its system calls are the only `unsafe` of this
/// crate, in test builds alone.
#[cfg(test)]
#[allow(unsafe_code)]
#[path = "../../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ifpdf_model::Body;

    use super::*;
    use crate::gs::parse::{Input, Item, parse};

    const SAMPLE: &[u8] = include_bytes!("../../tests/pdfa_cli/def-sample.ps");
    const PROFILE: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
    const PROFILE_DIR: &str = "crates/ifpdf-color/profiles";

    /// A temp folder holding the profile where the sample's path variable names it.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pdfe-s186-def-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(PROFILE_DIR)).expect("folder");
        std::fs::write(dir.join(PROFILE_DIR).join("sRGB.icc"), PROFILE).expect("profile");
        dir
    }

    fn switches(args: &[&str]) -> Vec<Switch> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        parse(&args, &mut |_| Err(String::new()))
            .expect("switches")
            .into_iter()
            .filter_map(|item| match item {
                Item::Switch(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    fn run_with(bytes: &[u8], args: &[&str], cwd: &Path) -> Result<Run, CliError> {
        run_after(bytes, &switches(args), cwd)
    }

    fn run_after(bytes: &[u8], switches: &[Switch], cwd: &Path) -> Result<Run, CliError> {
        let access = crate::gs::exec::file_access(false, switches, switches, Some(cwd));
        run(
            bytes,
            &Context {
                label: "def",
                switches,
                cwd,
                permits: access.permits.as_deref(),
            },
        )
    }

    fn named<'d>(def: &'d Definition, name: &str) -> &'d Named {
        def.objects
            .iter()
            .find(|o| o.name == name.as_bytes())
            .expect("named object")
    }

    fn leaf(object: Object) -> Node {
        Node::Leaf(object)
    }

    /// E5: the sample under `-sColorConversionStrategy=RGB` and a permitted folder. Catches
    /// dictionary pairs taken from the text instead of the stack, a `systemdict` without
    /// the command-line defines.
    #[test]
    fn sample_with_strategy() {
        let dir = folder("rgb");
        let permit = format!("--permit-file-read={PROFILE_DIR}/");
        let run = run_with(SAMPLE, &["-sColorConversionStrategy=RGB", &permit], &dir).expect("run");
        let def = &run.definition;
        let icc = named(def, "own_icc");
        assert!(icc.stream);
        assert_eq!(icc.dict, vec![(Name::new("N"), leaf(Object::Int(3)))]);
        assert_eq!(icc.data, PROFILE);
        let intent = named(def, "own_intent");
        assert!(!intent.stream);
        assert!(
            intent
                .dict
                .contains(&(Name::new("S"), leaf(Object::Name(Name::new("GTS_PDFA1")))))
        );
        let icc_index = def.objects.iter().position(|o| o.name == b"own_icc");
        assert!(intent.dict.contains(&(
            Name::new("DestOutputProfile"),
            Node::Named(icc_index.expect("icc"))
        )));
        let intent_index = def.objects.iter().position(|o| o.name == b"own_intent");
        assert_eq!(
            def.intents,
            Some(vec![Node::Named(intent_index.expect("intent"))])
        );
        assert_eq!(
            def.info,
            vec![(
                Name::new("Title"),
                leaf(Object::Str(b"Own PDF/A definition sample".to_vec()))
            )]
        );
        assert!(run.printed.is_empty(), "{}", run.printed);
        assert!(run.warnings.is_empty(), "{:?}", run.warnings);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The definition file before the first input and between two inputs sees
    /// `-dPDFSETTINGS=/screen` and no strategy, as in gs. Catches the set's switches in
    /// `plan.before`.
    #[test]
    fn sample_under_a_preset() {
        let dir = folder("preset");
        let permit = format!("--permit-file-read={PROFILE_DIR}/sRGB.icc");
        let args: Vec<String> = [
            "-sDEVICE=pdfwrite",
            "-dPDFSETTINGS=/screen",
            "-sProcessColorModel=DeviceCMYK",
            &permit,
            "-o",
            "o.pdf",
            "a.pdf",
            "def.ps",
        ]
        .iter()
        .map(|a| (*a).to_owned())
        .collect();
        let items = parse(&args, &mut |_| Err(String::new())).expect("the line parses");
        let plan = crate::gs::plan::plan(&items, None).expect("the plan builds");
        assert!(
            plan.switches
                .iter()
                .any(|s| s.name == "ColorConversionStrategy"),
            "the set asks for a conversion"
        );
        for switches in &plan.before {
            let run = run_after(SAMPLE, switches, &dir).expect("run");
            assert!(run.printed.contains("no ColorConversionStrategy"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// E5: no strategy, `-sProcessColorModel=DeviceCMYK` — `/N 4` from
    /// `currentpagedevice`, the sample's message on the output. Catches the fallback.
    #[test]
    fn sample_from_the_device_model() {
        let dir = folder("cmyk");
        let permit = format!("--permit-file-read={PROFILE_DIR}/sRGB.icc");
        let run =
            run_with(SAMPLE, &["-sProcessColorModel=DeviceCMYK", &permit], &dir).expect("run");
        let icc = named(&run.definition, "own_icc");
        assert_eq!(icc.dict, vec![(Name::new("N"), leaf(Object::Int(4)))]);
        assert!(run.printed.contains("no ColorConversionStrategy"));
        assert!(run.definition.intents.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// E5: the path not permitted (a folder without `/`), and the path variable removed:
    /// no intent, the sample's message; the removed name gives the `undefined` warning.
    /// Catches `--permit-file-read` ignored, an error not caught by `stopped`.
    #[test]
    fn sample_failure_branch() {
        let dir = folder("fail");
        let bare = format!("--permit-file-read={PROFILE_DIR}");
        let args = ["-sColorConversionStrategy=RGB", bare.as_str()];
        let run = run_with(SAMPLE, &args, &dir).expect("run");
        assert_eq!(run.definition.intents, None);
        assert!(run.printed.contains("cannot open the profile"));
        assert!(run.warnings.is_empty(), "{:?}", run.warnings);
        let text = String::from_utf8_lossy(SAMPLE).replace(
            "/OwnProfilePath (crates/ifpdf-color/profiles/sRGB.icc) def",
            "",
        );
        let slash = format!("--permit-file-read={PROFILE_DIR}/");
        let args = ["-sColorConversionStrategy=RGB", slash.as_str()];
        let run = run_with(text.as_bytes(), &args, &dir).expect("run");
        assert_eq!(run.definition.intents, None);
        assert!(run.printed.contains("cannot open the profile"));
        assert_eq!(
            run.warnings,
            vec![format!("Warning: {CODE}: def:55: OwnProfilePath undefined")]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// E5: a name-form strategy fails in `cvn`.
    #[test]
    fn sample_with_a_name_strategy() {
        let dir = folder("name");
        let e =
            run_with(SAMPLE, &["-dColorConversionStrategy=/CMYK"], &dir).expect_err("typecheck");
        assert_eq!(e.code, CODE);
        assert_eq!(e.text, "def:16: typecheck in cvn");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// E5: string escapes and a hex string across lines (PLRM §3.2.2).
    #[test]
    fn escapes() {
        let src = b"[ /Title (a\\)b\\\\c\\351d\\\ne(f)) /Author <48 65\n6C\r\n6C 6F> /Subject (x\ny)\n  /DOCINFO pdfmark\n";
        let dir = folder("escapes");
        let run = run_with(src, &[], &dir).expect("run");
        let info = &run.definition.info;
        assert_eq!(info[0].1, leaf(Object::Str(b"a)b\\c\xE9de(f)".to_vec())));
        assert_eq!(info[1].1, leaf(Object::Str(b"Hello".to_vec())));
        assert_eq!(info[2].1, leaf(Object::Str(b"x\ny".to_vec())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// E5: refusals with the label and the line.
    #[test]
    fn refusals() {
        let dir = folder("refusals");
        let cases: [(&[u8], &str); 6] = [
            (
                b"%!\n\n[ /Rect [0 0 1 1] /ANN pdfmark\n",
                "def:3: /ANN pdfmark is not supported; the kinds taken are /DOCINFO, /PAGES,",
            ),
            (b"[ {Page1} << /A 1 >> /PUT pdfmark\n", "def:1: /PUT into {Page1}"),
            (
                b"[ /_objdef {a} /type /dict /OBJ pdfmark\n[ {a} << /B {x} >> /PUT pdfmark\n",
                "def:2: {x}",
            ),
            (
                b"[ /_objdef {a} /type /dict /OBJ pdfmark\n\n[ /_objdef {a} /type /stream /OBJ pdfmark\n",
                "def:3: object {a} defined twice",
            ),
            (b"[ /Title (t) /DOCINFO pdfmark\n(x.ps) run\n", "def:2: undefined in run; "),
            (b"[ /Title (t) /DOCINFO pdfmark\n\n[ /Author (open\n", "def:3: syntaxerror"),
        ];
        for (src, start) in cases {
            assert!(is_definition(src), "{start}");
            let e = run_with(src, &[], &dir).expect_err(start);
            assert_eq!(e.code, CODE);
            assert!(e.text.starts_with(start), "{} vs {start}", e.text);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A loop (doubling procedures, the subset has no `repeat`) putting one file value
    /// into a stream 2^17 times, within the step limit, ends in `limitcheck` once the
    /// stream data would pass [`RUN_BYTES`]. Catches stream data without a total cap.
    ///
    #[test]
    fn put_loop_is_capped() {
        let dir = folder("put-loop");
        let chunk = vec![b'x'; 4096];
        std::fs::write(dir.join("chunk"), &chunk).expect("chunk");
        let mut src = b"/F (chunk) (r) file def\n[ /_objdef {s} /type /stream /OBJ pdfmark\n/p0 { [ {s} F /PUT pdfmark } def\n".to_vec();
        for k in 1..=17 {
            src.extend_from_slice(format!("/p{k} {{ p{0} p{0} }} def\n", k - 1).as_bytes());
        }
        src.extend_from_slice(b"p17\n");
        let limit = RUN_BYTES;
        // 917 569 steps for all 2^17 puts (5 per put, 2 per call of p1…p17, 67 outside the
        // loop); the cap comes at put 65 537, about half of them.
        assert!((1usize << 17) * chunk.len() > limit);
        let e = run_with(&src, &["--permit-file-read=chunk"], &dir).expect_err("limitcheck");
        assert_eq!(e.code, CODE);
        assert_eq!(
            e.text,
            format!(
                "def:3: limitcheck: more than {limit} bytes of stream data, strings and printed text"
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 40 lines doubling one shared array make a value of 2^40 nodes; building it is
    /// charged per node, so the run ends in the step limit. Catches a value built without
    /// a charge (the run then runs out of memory).
    #[test]
    fn shared_arrays_are_charged_per_node() {
        let dir = folder("shared");
        let mut src = b"/a [ null null ] def\n".to_vec();
        for _ in 1..40 {
            src.extend_from_slice(b"/a [ a a ] def\n");
        }
        src.extend_from_slice(b"[ /Title a /DOCINFO pdfmark\n");
        let e = run_with(&src, &[], &dir).expect_err("limitcheck");
        assert_eq!(e.code, CODE);
        assert_eq!(
            e.text,
            format!("def:41: limitcheck: more than {STEPS} steps")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file of more than [`STEPS`] tokens is refused by the scanner, at the token past
    /// the limit. Catches a file tokenized in full (the run then ends in the step limit,
    /// with that message).
    #[test]
    fn scanner_caps_tokens() {
        let dir = folder("tokens");
        let mut src = b"0 ".repeat(1 << 20);
        src.extend_from_slice(b"\n[ /Title (t) /DOCINFO pdfmark\n");
        assert!(is_definition(&src));
        let e = run_with(&src, &[], &dir).expect_err("limitcheck");
        assert_eq!(e.code, CODE);
        assert_eq!(
            e.text,
            format!("def:2: limitcheck: more than {STEPS} tokens")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A `pdfmark` failing inside `stopped` leaves 2^16 operands on the stack; 2^12
    /// attempts (doubling procedures) pass and copy them 2^28 times in 2^12 · 4 steps.
    /// Charged per item, the run ends in the step limit. Catches the uncharged search and
    /// copy (the run then succeeds).
    #[test]
    fn failed_pdfmark_attempts_are_charged() {
        let dir = folder("attempts");
        let mut src = b"[ ".to_vec();
        src.extend_from_slice(&b"0 ".repeat(1 << 16));
        src.extend_from_slice(b"\n/q0 { { /DOCINFO pdfmark } stopped pop } def\n");
        for k in 1..=12 {
            src.extend_from_slice(format!("/q{k} {{ q{0} q{0} }} def\n", k - 1).as_bytes());
        }
        src.extend_from_slice(b"q12\n");
        let e = run_with(&src, &[], &dir).expect_err("limitcheck");
        assert_eq!(e.code, CODE);
        assert_eq!(
            e.text,
            format!("def:2: limitcheck: more than {STEPS} steps")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every place that looks up, compares or copies a name is charged by its length, and `/PUT` by
    /// the keys the object has; the text of `undefined` holds 127 bytes of the name. Catches a place
    /// left out: its run then succeeds.
    #[test]
    fn long_names_and_puts_are_charged() {
        let dir = folder("long");
        let long = "a".repeat(1 << 20);
        // `body` 2^9 times, by procedures that call the one before twice.
        let run_of = |head: &str, body: &str| {
            let levels: String = (1..=9)
                .map(|k| format!("/t{k} {{ t{0} t{0} }} def\n", k - 1))
                .collect();
            format!("/k ({long}) def\n{head}\n/t0 {{ {body} }} def\n{levels}t9\n")
        };
        let object = "[ /_objdef {x} /type /dict /OBJ pdfmark\n";
        let puts: String = (0..2000)
            .map(|n| format!("[ {{x}} << /K{n} 0 >> /PUT pdfmark\n"))
            .collect();
        for (row, src) in [
            ("eq", run_of(&format!("/l ({long}) def"), "k l eq pop")),
            ("def", run_of("", "k 0 def")),
            // One call on 2^9 pairs, whose keys differ from the searched one in the last byte:
            // the key once on entry is 2^12 steps, only the charge per item reaches the limit.
            (
                "known",
                run_of(&format!("/l ({}b) def <<", &long[1..]), "k 0") + ">> l known pop\n",
            ),
            (
                "get",
                run_of("/e << >> def", "{ e k get } stopped pop pop pop"),
            ),
            ("file", run_of("", "{ k (r) file } stopped pop pop pop")),
            (
                "name",
                run_of(&format!("/{long} 0 def"), &format!("{long} pop")),
            ),
            (
                "{name}",
                run_of(
                    &format!("[ /_objdef {{{long}}} /type /dict /OBJ pdfmark"),
                    &format!("[ /T {{{long}}} /DOCINFO pdfmark"),
                ),
            ),
            ("/PUT", format!("{object}{puts}")),
        ] {
            let e = run_with(src.as_bytes(), &[], &dir)
                .map(|_| ())
                .expect_err(row);
            assert!(
                e.text
                    .ends_with(&format!(": limitcheck: more than {STEPS} steps")),
                "{row}: {:.200}",
                e.text
            );
        }
        let once = format!("/k ({long}) def\n{{ << >> k get }} stopped\n");
        let run = run_with(once.as_bytes(), &[], &dir).expect("one search");
        let shown = &long[..127];
        assert_eq!(
            run.warnings,
            [format!("Warning: {CODE}: def:2: {shown}... undefined")]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Defining 2n named objects takes about twice the time of n (under 2.5, as the bomb tests
    /// of `pdfa_levels`). Catches a linear search of the names per `/OBJ` (3.5 to 3.6). The
    /// times are the least of `cpu_time::ROUNDS` thread-CPU samples per size, the sizes taking
    /// turns: on the wall clock the same ratio reached 2.52 on Linux CI and 5.68 as 36 copies of
    /// this test on 18 cores, past the 3.5 of the defect. On the thread CPU clock the least pair
    /// of the twin test `ifpdf-pdfx` `escaped_names_in_one_object_are_linear` still reached 2.74
    /// on Linux CI under four CI runs on one node, so a ratio at or above 2.5 is measured again,
    /// up to `cpu_time::TRIES` pairs (`cpu_time::assert_ratio_below`): a stretch of load passes,
    /// a linear search is red on every try. The interpreter runs on the calling thread.
    ///
    ///
    #[test]
    fn obj_definitions_scale_linearly() {
        let dir = folder("objs");
        let file = |n: usize| {
            let mut src = Vec::new();
            for i in 0..n {
                src.extend_from_slice(
                    format!("[ /_objdef {{o{i}}} /type /dict /OBJ pdfmark\n").as_bytes(),
                );
            }
            src
        };
        let n = 8192;
        let files = [(file(n), n), (file(2 * n), 2 * n)];
        cpu_time::assert_ratio_below([n, 2 * n], 2.5, |index| {
            let (src, count) = &files[index];
            let (spent, run) = cpu_time::spent(|| run_with(src, &[], &dir).expect("objects"));
            assert_eq!(run.definition.objects.len(), *count);
            spent
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A symbolic link in a permitted folder to a file outside it is refused (`invalidfileaccess`),
    /// where one to a file deeper in the folder is read; that file by its own name only under a
    /// star. Catches a check of the text alone, a rule of its own for definition files.
    ///
    #[cfg(unix)]
    #[test]
    fn link_out_of_a_permitted_folder_is_refused() {
        use std::os::unix::fs::symlink;
        let dir = folder("link");
        std::fs::create_dir_all(dir.join("in/sub")).expect("in");
        std::fs::create_dir_all(dir.join("out")).expect("out");
        for file in ["in/p.icc", "in/sub/p.icc", "out/p.icc"] {
            std::fs::write(dir.join(file), PROFILE).expect("file");
        }
        symlink(dir.join("out/p.icc"), dir.join("in/link.icc")).expect("link");
        symlink("sub/p.icc", dir.join("in/deep.icc")).expect("link");
        for (permit, path, read) in [
            ("in/", "in/p.icc", true),
            ("in/", "in/link.icc", false),
            ("in/", "in/sub/p.icc", false),
            ("in/", "in/deep.icc", true),
            ("in/*", "in/sub/p.icc", true),
            ("in/*", "in/link.icc", false),
        ] {
            let src = format!(
                "[ /_objdef {{s}} /type /stream /OBJ pdfmark\n[ {{s}} ({path}) (r) file /PUT pdfmark\n"
            );
            let args = [format!("--permit-file-read={permit}")];
            let run = run_with(src.as_bytes(), &[&args[0]], &dir);
            match (run, read) {
                (Ok(run), true) => assert_eq!(named(&run.definition, "s").data, PROFILE),
                (Err(e), false) => {
                    assert_eq!(e.code, CODE);
                    assert_eq!(e.text, "def:2: invalidfileaccess in file");
                }
                (run, _) => panic!("{permit} {path}: {:?}", run.map(|run| run.warnings)),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// E5: a page description without `pdfmark` stays `input.not_pdf`; with it, the input
    /// is a definition file without pages.
    #[test]
    fn only_pdfmark_makes_a_definition() {
        let source = crate::gs::plan::Source {
            input: Input::Stdin,
            keys: Default::default(),
        };
        let page =
            b"%!PS\n/Helvetica findfont 12 scalefont setfont 72 72 moveto (Hi) show showpage\n";
        let e = crate::gs::exec::open(&source, &mut &page[..])
            .err()
            .expect("not pdf");
        assert_eq!(e.code, "input.not_pdf");
        let def = b"[ /Title (t) /DOCINFO pdfmark\n";
        let opened = crate::gs::exec::open(&source, &mut &def[..]).expect("definition");
        assert!(opened.doc.is_none() && opened.pages.is_empty());
        assert!(opened.definition.is_some());
    }

    /// A synthetic document: a `GTS_PDFX` intent, Info with `/Title` and `/Author`.
    fn document() -> Document {
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R /OutputIntents [ << /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) >> ] >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>".to_vec(),
            b"<< /Title (Input title) /Author (Input author) >>".to_vec(),
        ];
        let pdf = ifpdf_cos::testing::document(&objects);
        let pdf = String::from_utf8_lossy(&pdf).replace("/Root 1 0 R", "/Root 1 0 R /Info 4 0 R");
        Document::open(
            Bytes::from(pdf.into_bytes()),
            &ifpdf_model::Limits::default(),
        )
        .expect("open")
    }

    /// Written and read again: the catalog's intents and the Info dictionary.
    fn written(doc: &Document) -> (Vec<Dict>, Dict) {
        let saved = doc
            .save(&ifpdf_model::SaveOptions::default())
            .expect("save");
        let doc = Document::open(saved.bytes, &ifpdf_model::Limits::default()).expect("reopen");
        let intents = match doc.catalog().get(b"OutputIntents") {
            Some(Object::Array(items)) => items
                .iter()
                .map(|item| match item {
                    Object::Ref(id) => match doc.get(*id).expect("get").as_deref() {
                        Some(ifpdf_model::Parsed {
                            body: Body::Object(Object::Dict(d)),
                            ..
                        }) => d.clone(),
                        other => panic!("intent {other:?}"),
                    },
                    Object::Dict(d) => d.clone(),
                    other => panic!("intent {other:?}"),
                })
                .collect(),
            other => panic!("intents {other:?}"),
        };
        (intents, doc.info().cloned().expect("info"))
    }

    /// E6: the definition's intent replaces the input's; a `/DOCINFO` title before the
    /// input leaves the input's title, after it replaces it; the author stays. Catches
    /// appending instead of replacing and the merge order reversed.
    #[test]
    fn apply_replaces_intents_and_merges_info() {
        let src = b"[ /Title (Definition title) /DOCINFO pdfmark\n\
            [ /_objdef {i} /type /dict /OBJ pdfmark\n\
            [ {i} << /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (sRGB) >> /PUT pdfmark\n\
            [ {Catalog} << /OutputIntents [ {i} ] >> /PUT pdfmark\n";
        let dir = folder("apply");
        let definition = run_with(src, &[], &dir).expect("run").definition;
        let title = |info: &Dict| info.get(b"Title").cloned();
        let author = Some(Object::Str(b"Input author".to_vec()));
        for (at, want) in [(0, "Input title"), (2, "Definition title")] {
            let mut doc = document();
            let place = marks::Place::Before(at);
            let file = marks::File {
                pages: &marks::Pages::of(&[(1, 1)]),
                before: 0,
                first: 1,
                tops: &[],
            };
            marks::apply(&mut doc, &[(place, &definition)], &file).expect("apply");
            let (intents, info) = written(&doc);
            assert_eq!(intents.len(), 1);
            assert_eq!(
                intents[0].get(b"S"),
                Some(&Object::Name(Name::new("GTS_PDFA1")))
            );
            assert_eq!(title(&info), Some(Object::Str(want.as_bytes().to_vec())));
            assert_eq!(info.get(b"Author").cloned(), author);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
