//! The way of a direct value inside its object as text, [`ifpdf_conform::Place::key`]: the names by
//! `/`, written as in a PDF file (ISO 32000-1, 7.3.5: a delimiter, a white-space character and `#`
//! as `#xx`, so `/`, `[` and `]` never stand raw in a name), an array index as `[n]`:
//! `Resources/Pattern/P/ExtGState`. The conversion reads it back to find the value. A way of more
//! than 1,024 bytes is cut after a whole step and ends with `[...]`.
use ifpdf_model::{Name, Step};

/// The most bytes of a way before [`CUT`]: a file can write one long name above any number of values,
/// and each finding writes the way. A name of PDF/A-1 has at most 127 bytes (ISO 32000-1, Annex C).
const LONGEST: usize = 1_024;

/// The end of a way that goes on past [`LONGEST`]. No name and no index is written so: [`read`] finds
/// no way in the text, and the conversion edits nothing by it.
const CUT: &str = "[...]";

/// `way` as text, cut before the step that would pass [`LONGEST`].
pub(crate) fn write(way: &[Step]) -> String {
    let mut out = String::new();
    for (at, step) in way.iter().enumerate() {
        let fits = match step {
            Step::Key(key) => push(at > 0, key.name().as_bytes(), &mut out),
            Step::Index(index) => {
                out.push_str(&format!("[{index}]"));
                out.len() <= LONGEST
            }
        };
        if !fits {
            out.push_str(CUT);
            break;
        }
    }
    out
}

/// The way `way` (`None` — the object itself) and the key `name` after it.
pub(crate) fn below(way: Option<&str>, name: &[u8]) -> String {
    let mut out = way.unwrap_or_default().to_owned();
    if !is_cut(&out) && !push(way.is_some(), name, &mut out) {
        out.push_str(CUT);
    }
    out
}

/// Whether the way `text` was cut.
pub(crate) fn is_cut(text: &str) -> bool {
    text.ends_with(CUT)
}

/// Writes the key `name` after the way `out`, by a `/` if there is one (`after`); `false` — it would pass [`LONGEST`], `out` is as it was.
fn push(after: bool, name: &[u8], out: &mut String) -> bool {
    let before = out.len();
    if name.len() > LONGEST {
        return false;
    }
    if after {
        out.push('/');
    }
    escape(name, out);
    let fits = out.len() <= LONGEST;
    if !fits {
        out.truncate(before);
    }
    fits
}

fn escape(name: &[u8], out: &mut String) {
    for &byte in name {
        if byte.is_ascii_graphic() && !b"#()<>[]{}/%".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("#{byte:02X}"));
        }
    }
}

/// The way written as `text`; `None` — not a way.
pub(crate) fn read(text: &str) -> Option<Vec<Step>> {
    let mut way = Vec::new();
    for (at, part) in text.split('/').enumerate() {
        let (name, mut rest) = part.split_at(part.find('[').unwrap_or(part.len()));
        // An index first: the object is an array.
        if at > 0 || !name.is_empty() || rest.is_empty() {
            way.push(Step::Key(Name::new(unescape(name)?).into()));
        }
        while !rest.is_empty() {
            let (index, next) = rest.strip_prefix('[')?.split_once(']')?;
            way.push(Step::Index(index.parse().ok()?));
            rest = next;
        }
    }
    Some(way)
}

fn unescape(name: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bytes = name.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'#' {
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            let value = digit()? * 16 + digit()?;
            out.push(u8::try_from(value).ok()?);
        } else {
            out.push(byte);
        }
    }
    Some(out)
}
