//! Writing PDF values (§7.3) and the file (§7.5).
//!
//! A value is written in one form (R5): a space between tokens, and if a line would reach 256
//! characters — LF (§7.5.1, note: lines outside stream data are not longer than 255); tokens are
//! not cut. Numbers are written by their source token, names with `#xx` for everything outside
//! regular characters, strings as a literal of printable bytes or as hex.
use crate::error::{Error, malformed};
use crate::object::{Dict, Name, Object};

pub mod content;
mod save;
mod spool;

pub use save::{Dropped, Layout, SaveOptions, Saved, Summary};
pub use save::{Inherited, Linear, LinearPage, LinearShared};
pub(crate) use save::{save, save_linear};
pub use spool::{Spool, Spools};

/// Parts of the write for an update section (§7.5.6): bodies, trailer, `/ID` from the input bytes,
/// xref stream, output check, store edits. The product's appending (`pdfe-incremental`) writes
/// with them; the engine has only the full save.
pub mod update {
    pub use super::save::pack::{FLATE, Row, XrefStream, xref_stream};
    pub use super::save::verify::{Expect, Kind, check};
    pub use super::save::{
        Expected, Output, catalog, catalog_entry, effective_version, file_id, internal,
        output_version, trailer, with_length, write_value,
    };
    pub use crate::store::{Change, Value};
}

/// The longest line length outside stream data (§7.5.1, note).
pub(crate) const LINE: usize = 255;

/// Write a value to the end of `out`. No separator is put before the first token: the boundary with
/// the previous bytes is the caller's concern. The line is counted from the last CR or LF in `out`.
pub fn object(out: &mut Vec<u8>, value: &Object) -> Result<(), Error> {
    Line::after(out).write(out, Start::Object(value))
}

/// A name `/…` (§7.3.5): regular characters except `#` as they are, others as upper-case `#xx`;
/// byte 0 is `Malformed`.
pub fn name(out: &mut Vec<u8>, name: &[u8]) -> Result<(), Error> {
    out.push(b'/');
    for &byte in name {
        if byte == 0 {
            return Err(malformed("byte 0 in a PDF name"));
        }
        if regular(byte) && byte != b'#' {
            out.push(byte);
        } else {
            out.extend_from_slice(&[b'#', hex(byte >> 4), hex(byte & 15)]);
        }
    }
    Ok(())
}

/// A string (§7.3.4): if all bytes are printable (0x20…0x7E) — a literal with `\(`, `\)`, `\\`;
/// otherwise hex in upper case. CR and LF in a literal would be read as LF (§7.3.4.2), so they
/// appear only in hex.
pub fn string(out: &mut Vec<u8>, bytes: &[u8]) {
    if bytes.iter().all(|byte| (0x20..=0x7E).contains(byte)) {
        out.push(b'(');
        for &byte in bytes {
            if matches!(byte, b'(' | b')' | b'\\') {
                out.push(b'\\');
            }
            out.push(byte);
        }
        out.push(b')');
        return;
    }
    out.push(b'<');
    for &byte in bytes {
        out.extend_from_slice(&[hex(byte >> 4), hex(byte & 15)]);
    }
    out.push(b'>');
}

/// A hexadecimal digit as a capital letter.
fn hex(digit: u8) -> u8 {
    if digit < 10 {
        b'0' + digit
    } else {
        b'A' + digit - 10
    }
}

/// A regular character of §7.2.2: printable, not white space and not a delimiter.
fn regular(byte: u8) -> bool {
    (b'!'..=b'~').contains(&byte) && !crate::lexer::delimiter(byte)
}

/// A whole dictionary, as [`object`]: without a copy into `Object::Dict`.
pub fn dict(out: &mut Vec<u8>, value: &Dict) -> Result<(), Error> {
    Line::after(out).write(out, Start::Dict(value))
}

/// The start of an entry.
enum Start<'a> {
    Object(&'a Object),
    Dict(&'a Dict),
}

/// An open array or dictionary.
enum Frame<'a> {
    Array {
        items: std::slice::Iter<'a, Object>,
        first: bool,
    },
    Dict {
        pairs: std::slice::Iter<'a, (Name, Object)>,
    },
}

/// The position in the output line.
struct Line {
    column: usize,
}

impl Line {
    fn after(out: &[u8]) -> Self {
        let column = out
            .iter()
            .rev()
            .position(|byte| *byte == b'\n' || *byte == b'\r')
            .unwrap_or(out.len());
        Self { column }
    }

    /// The token `token`; `space` — a separator is needed. If the line would reach 256 characters,
    /// an LF goes instead of the separator.
    fn emit(&mut self, out: &mut Vec<u8>, token: &[u8], space: bool) {
        let width = token.len() + usize::from(space);
        if self.column > 0 && self.column + width > LINE {
            out.push(b'\n');
            self.column = 0;
        } else if space {
            out.push(b' ');
            self.column += 1;
        }
        out.extend_from_slice(token);
        self.column += token.len();
    }

    /// A value without recursion: the depth of the value does not limit the stack.
    fn write(&mut self, out: &mut Vec<u8>, start: Start<'_>) -> Result<(), Error> {
        let mut stack: Vec<Frame<'_>> = Vec::new();
        let mut token = Vec::new();
        let mut next = None;
        match start {
            Start::Object(value) => next = Some((value, false)),
            Start::Dict(dict) => {
                self.emit(out, b"<<", false);
                stack.push(Frame::Dict {
                    pairs: dict.pairs().iter(),
                });
            }
        }
        loop {
            if let Some((value, space)) = next.take() {
                match value {
                    Object::Array(items) => {
                        self.emit(out, b"[", space);
                        stack.push(Frame::Array {
                            items: items.iter(),
                            first: true,
                        });
                    }
                    Object::Dict(dict) => {
                        self.emit(out, b"<<", space);
                        stack.push(Frame::Dict {
                            pairs: dict.pairs().iter(),
                        });
                    }
                    scalar => {
                        token.clear();
                        scalar_token(&mut token, scalar)?;
                        self.emit(out, &token, space);
                    }
                }
            }
            let Some(frame) = stack.last_mut() else {
                return Ok(());
            };
            match frame {
                Frame::Array { items, first } => match items.next() {
                    Some(item) => {
                        next = Some((item, !*first));
                        *first = false;
                    }
                    None => {
                        self.emit(out, b"]", false);
                        stack.pop();
                    }
                },
                Frame::Dict { pairs } => match pairs.next() {
                    Some((key, value)) => {
                        token.clear();
                        name(&mut token, key.as_bytes())?;
                        self.emit(out, &token, true);
                        next = Some((value, true));
                    }
                    None => {
                        self.emit(out, b">>", true);
                        stack.pop();
                    }
                },
            }
        }
    }
}

/// The token of a value without nesting.
fn scalar_token(out: &mut Vec<u8>, value: &Object) -> Result<(), Error> {
    match value {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Bool(true) => out.extend_from_slice(b"true"),
        Object::Bool(false) => out.extend_from_slice(b"false"),
        Object::Int(number) => out.extend_from_slice(number.to_string().as_bytes()),
        Object::Real(real) => out.extend_from_slice(real.lexeme()),
        Object::Str(bytes) => string(out, bytes),
        Object::Name(value) => name(out, value.as_bytes())?,
        Object::Ref(id) => out.extend_from_slice(format!("{} {} R", id.num, id.r#gen).as_bytes()),
        Object::Array(_) | Object::Dict(_) => {
            return Err(malformed("internal write error: composite value"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
