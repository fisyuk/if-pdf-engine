//! The output: `OutputFile` and the template with the page number (measurement P1, step 0).
//!

use crate::CliError;

/// Where the device writes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Output {
    /// `-`, `%stdout`, `%stdout%`.
    Stdout,
    File(Template),
}

/// The number in the template: `%d`, `%0Nd`, `%Nd`, `%ld`, `%x`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Number {
    pub width: usize,
    pub zero: bool,
    pub hex: bool,
}

/// The file name template: before the number, the number, after the number (`%%` is already
/// removed).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Template {
    pub raw: String,
    pub head: String,
    pub number: Option<Number>,
    pub tail: String,
}

impl Template {
    /// The file name of the output page `n` (from 1, continuous over the inputs).
    pub fn name(&self, n: u32) -> String {
        let num = match self.number {
            None => String::new(),
            Some(Number {
                width,
                zero: true,
                hex: false,
            }) => format!("{n:0width$}"),
            Some(Number {
                width,
                zero: false,
                hex: false,
            }) => format!("{n:width$}"),
            Some(Number {
                width,
                zero: true,
                hex: true,
            }) => format!("{n:0width$x}"),
            Some(Number {
                width,
                zero: false,
                hex: true,
            }) => format!("{n:width$x}"),
        };
        format!("{}{num}{}", self.head, self.tail)
    }
}

/// An output name that gs rejects before writing under `-dSAFER` (measurement D2): after replacing
/// the number with `*` in a path with directories, two `*` in a row; for `pdfwrite` — only when
/// there is a number. Other `*` gs writes as they are.
///
///
pub fn stars(template: &Template, pdfwrite: bool) -> bool {
    if pdfwrite && template.number.is_none() {
        return false;
    }
    let number = if template.number.is_some() { "*" } else { "" };
    format!("{}{number}{}", template.head, template.tail).contains("**")
}

/// Parse `OutputFile`. A pipe — `output.pipe`; `%s`, two numbers and other `%` forms —
/// `output.template` (gs writes nothing on them; measurement P1, step 0).
pub fn parse(raw: &str) -> Result<Output, CliError> {
    if matches!(raw, "-" | "%stdout" | "%stdout%") {
        return Ok(Output::Stdout);
    }
    if raw.starts_with('|') || raw.starts_with("%pipe%") {
        return Err(CliError::new(
            "output.pipe",
            format!("{raw}: output to a pipe is not supported; use -o - | command"),
        ));
    }
    let bad = |what: &str| {
        CliError::new(
            "output.template",
            format!("{raw}: {what}; use %d, %0Nd, %Nd, %ld, %x or %%"),
        )
    };
    let mut head = String::new();
    let mut tail = String::new();
    let mut number = None;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        let part = if number.is_some() {
            &mut tail
        } else {
            &mut head
        };
        if c != '%' {
            part.push(c);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            part.push('%');
            continue;
        }
        let zero = chars.next_if_eq(&'0').is_some();
        let mut digits = String::new();
        while let Some(d) = chars.next_if(char::is_ascii_digit) {
            digits.push(d);
        }
        chars.next_if_eq(&'l');
        let hex = match chars.next() {
            Some('d') => false,
            Some('x') => true,
            _ => return Err(bad("unsupported % form")),
        };
        if number.is_some() {
            return Err(bad("two page numbers in the name"));
        }
        let width = digits.parse().unwrap_or(0);
        if width > 32 {
            return Err(bad("page number width over 32"));
        }
        number = Some(Number { width, zero, hex });
    }
    Ok(Output::File(Template {
        raw: raw.to_owned(),
        head,
        number,
        tail,
    }))
}
