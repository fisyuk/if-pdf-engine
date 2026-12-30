//! The PostScript tokens of `-c` without execution, and which `-c` texts are a program of marks.
//!

use crate::CliError;

/// A PostScript token.
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    /// An integer, real or radix number with its value; a radix number whose digits do not fit
    /// its base or `u64` is NaN.
    Number(f64),
    /// An executable name.
    Name(String),
    /// `/name`, without the slash.
    Literal(String),
    /// `(…)`, `<…>`, `<~…~>`.
    String,
    /// `[`, `]`, `{`, `}`, `<<`, `>>`.
    Delim(&'static str),
}

/// Split the `-c` text into tokens. An unclosed string — `postscript.syntax`.
pub fn tokens(text: &str) -> Result<Vec<Token>, CliError> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let delim = |c: u8| b"()<>[]{}/%".contains(&c) || is_space(c);
    let syntax = |what: &str| CliError::new("postscript.syntax", format!("-c: {what}"));
    while let Some(&c) = b.get(i) {
        match c {
            _ if is_space(c) => i += 1,
            b'%' => {
                while b.get(i).is_some_and(|&c| c != b'\n' && c != b'\r') {
                    i += 1;
                }
            }
            b'(' => {
                let mut depth = 0usize;
                loop {
                    match b.get(i) {
                        None => return Err(syntax("unterminated string")),
                        Some(b'\\') => i += 1,
                        Some(b'(') => depth += 1,
                        Some(b')') => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                i += 1;
                out.push(Token::String);
            }
            b'<' if b.get(i + 1) == Some(&b'<') => {
                i += 2;
                out.push(Token::Delim("<<"));
            }
            b'>' if b.get(i + 1) == Some(&b'>') => {
                i += 2;
                out.push(Token::Delim(">>"));
            }
            // ASCII85 `<~…~>`: the end is the first `~>` pair after the opening `<~`.
            b'<' if b.get(i + 1) == Some(&b'~') => {
                i += 2;
                while i < b.len() && !(b[i] == b'~' && b.get(i + 1) == Some(&b'>')) {
                    i += 1;
                }
                if i >= b.len() {
                    return Err(syntax("unterminated ASCII85 string"));
                }
                i += 2;
                out.push(Token::String);
            }
            b'<' => {
                i += 1;
                while b.get(i).is_some_and(|&c| c != b'>') {
                    i += 1;
                }
                if b.get(i).is_none() {
                    return Err(syntax("unterminated hex string"));
                }
                i += 1;
                out.push(Token::String);
            }
            b'[' | b']' | b'{' | b'}' => {
                i += 1;
                out.push(Token::Delim(match c {
                    b'[' => "[",
                    b']' => "]",
                    b'{' => "{",
                    _ => "}",
                }));
            }
            b')' | b'>' => return Err(syntax("unbalanced delimiter")),
            _ => {
                let literal = c == b'/';
                let start = i;
                i += 1;
                while b.get(i).is_some_and(|&c| !delim(c)) {
                    i += 1;
                }
                // Word boundaries are ASCII separator bytes, so the slice is by characters; no
                // panic even on a foreign byte (principle 7).
                let word = String::from_utf8_lossy(&b[start..i]);
                out.push(if literal {
                    Token::Literal(word.get(1..).unwrap_or_default().to_owned())
                } else if let Some(value) = number(&word) {
                    Token::Number(value)
                } else {
                    Token::Name(word.into_owned())
                });
            }
        }
    }
    Ok(out)
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\0')
}

/// The value of a number token: integer or real (`f64` syntax), or radix `base#digits` (PLRM 3rd
/// ed., §3.2.2) with base 2–36; `None` — a name.
fn number(word: &str) -> Option<f64> {
    if let Ok(value) = word.parse::<f64>() {
        return Some(value);
    }
    let (r, d) = word.split_once('#')?;
    let base = r.parse::<u32>().ok().filter(|r| (2..=36).contains(r))?;
    (!d.is_empty() && d.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| u64::from_str_radix(d, base).map_or(f64::NAN, |v| v as f64))
}

/// The one accepted `setpagedevice`: `<< /PageOffset [x y] >> setpagedevice` at
/// `tokens[i..]`, its (x, y) in pt.
fn page_offset(tokens: &[Token], i: usize) -> Option<[f64; 2]> {
    match tokens.get(i..i + 8)? {
        [
            Token::Delim("<<"),
            Token::Literal(key),
            Token::Delim("["),
            Token::Number(x),
            Token::Number(y),
            Token::Delim("]"),
            Token::Delim(">>"),
            Token::Name(op),
        ] if key == "PageOffset" && op == "setpagedevice" => Some([*x, *y]),
        _ => None,
    }
}

/// Type conversion operators: they build an operand and change no state.
const OPERAND: [&str; 5] = ["cvn", "cvx", "cvlit", "cvi", "cvr"];

/// The class of the `-c` text (R6): `Ok` — no action but the `PageOffset` fragments, whose (x, y)
/// it returns in order; otherwise a refusal with the code by the first executable name that is
/// not in the white list.
pub fn classify(args: &[String]) -> Result<Vec<[f64; 2]>, CliError> {
    let text = args.join(" ");
    // A `%` comment ends with its argument.
    let tokens = tokens(&args.join("\n"))?;
    let mut offsets = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let name = |k: usize| match tokens.get(k) {
            Some(Token::Name(n)) => n.as_str(),
            _ => "",
        };
        // `quit` at the end; `N setvmthreshold`; `save pop` (§2 C).
        if name(i) == "quit" && i + 1 == tokens.len() {
            i += 1;
        } else if let Some(offset) = page_offset(&tokens, i) {
            offsets.push(offset);
            i += 8;
        } else if (matches!(tokens.get(i), Some(Token::Number(_)))
            && name(i + 1) == "setvmthreshold")
            || (name(i) == "save" && name(i + 1) == "pop")
        {
            i += 2;
        } else {
            // Operand type conversions (`cvn` etc., PLRM 3rd ed., ch. 8) only build
            // values: the code is by the next name (K11, row 11).
            let op = tokens[i..]
                .iter()
                .find_map(|t| match t {
                    Token::Name(n) if !OPERAND.contains(&n.as_str()) => Some(n.as_str()),
                    _ => None,
                })
                .unwrap_or("");
            let (code, hint) = match op {
                "setpagedevice" => (
                    "postscript.setpagedevice",
                    "page device parameters from PostScript are not supported but `<</PageOffset [x y]>> setpagedevice` (a window of the page); use -d/-s switches",
                ),
                "setdistillerparams" => (
                    "postscript.setdistillerparams",
                    "distiller parameters from PostScript are not supported yet",
                ),
                "pdfmark" => (
                    "postscript.pdfmark",
                    "-c takes the pdfmarks /DOCINFO, /PAGES, /PAGE, /OUT, /DOCVIEW, /OBJ and /PUT outside braces, without setpagedevice or setdistillerparams between the same inputs",
                ),
                _ => (
                    "postscript.unsupported",
                    "only PDF input is supported; -c accepts quit, N setvmthreshold, save pop and pdfmarks",
                ),
            };
            return Err(CliError::new(code, format!("-c {text}: {hint}")));
        }
    }
    Ok(offsets)
}

/// Whether the arguments of the `-c` items between two inputs are a program of marks: outside
/// braces they have the name `pdfmark` and neither `setpagedevice` nor `setdistillerparams`. Each
/// argument is scanned on its own, as gs scans it, so one with a string left open or closed only
/// is `postscript.syntax` in a text that names `pdfmark`.
pub fn is_program<'a>(args: impl Iterator<Item = &'a String> + Clone) -> Result<bool, CliError> {
    let (mut mark, mut other, mut broken) = (false, false, None);
    for arg in args.clone() {
        let tokens = match tokens(arg) {
            Ok(tokens) => tokens,
            Err(e) => {
                broken.get_or_insert(e);
                continue;
            }
        };
        let mut depth = 0usize;
        for token in &tokens {
            match token {
                Token::Delim("{") => depth += 1,
                Token::Delim("}") => depth = depth.saturating_sub(1),
                Token::Name(name) if depth == 0 => match name.as_str() {
                    "pdfmark" => mark = true,
                    "setpagedevice" | "setdistillerparams" => other = true,
                    _ => {}
                },
                _ => {}
            }
        }
    }
    if other {
        return Ok(false);
    }
    match broken {
        Some(e) if mark || args.clone().any(|arg| arg.contains("pdfmark")) => Err(e),
        _ => Ok(mark),
    }
}
