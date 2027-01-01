//! Parsing of the gs command line into items: keys, inputs, `-c`. A pure function, except
//! for reading `@` files.

use std::collections::VecDeque;

use super::ps;
use crate::CliError;

/// The value of a key after parsing (R2).
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Real(f64),
    Null,
    /// A name `/X` (with `-d`) or the value of a name key given with `-s`.
    Name(String),
    /// A `-s` string.
    Str(String),
    /// `-rX` and `-rXxY`.
    Res(f64, f64),
    /// `-gWxH`.
    Size(u32, u32),
    /// The key has no value (`-P`, `-q`, …).
    None,
}

impl Value {
    /// An integer: `Int` or a real without a fraction.
    pub fn int(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            Value::Real(r) if r.fract() == 0.0 && r.abs() < 1e15 => Some(*r as i64),
            _ => None,
        }
    }

    /// A name or a `-s` string.
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Name(s) | Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

/// The form of a key: the class of keys other than `-d`/`-s` depends on it (R2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Form {
    D,
    S,
    /// `-r`.
    Res,
    /// `-g`.
    Geom,
    /// `-o`, `-oFILE` (= `-sOutputFile=… -dBATCH -dNOPAUSE`).
    Output,
    /// `-q` (= `-dQUIET`).
    Quiet,
    /// No action, silently: `-P`, `-I`, `--permit-*`, `-K`, `-M`, `-N`, `-u`, `-Z`, `-T`,
    /// `--debug`.
    Silent,
    /// Refusal: `-p`, `--saved-pages=`.
    Refuse,
    /// An unknown `-X`: 'not applied' (gs: `Unknown switch -X - ignoring`, code 0).
    Unknown,
    /// Own key `--repair`: all kinds of repair on all inputs.
    Repair,
    /// Own key `--memory=<size>`: the render memory limit; the value is in bytes
    /// (`Value::Int`).
    Memory,
    /// Own key `--limit=<name>=<count>`: `Switch::name` is one of [`LIMITS`], the value the count
    /// (`Value::Int`).
    Limit,
}

/// A command-line key.
#[derive(Clone, Debug, PartialEq)]
pub struct Switch {
    /// As on the command line.
    pub raw: String,
    /// The name without `-d`/`-s` (`FirstPage`); for the other forms — `r`, `g`, `OutputFile`,
    /// `QUIET`
    /// or the key itself.
    pub name: String,
    pub value: Value,
    pub form: Form,
}

/// An input.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Input {
    File(String),
    /// `-`: stdin.
    Stdin,
}

/// A command-line item in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Switch(Switch),
    Input(Input),
    /// The arguments of one `-c` (PostScript tokens — `ps`).
    PostScript(Vec<String>),
}

/// Name keys: `-sX=V` equals `-dX=/V` (R2; §2 H).
pub const NAME_KEYS: [&str; 4] = [
    "ColorConversionStrategy",
    "PDFSETTINGS",
    "Overprint",
    "AutoRotatePages",
];

/// Name keys whose `-sX=/V` is an error on any device (gs gives 255 on `png16m`,
/// `nullpage`, `pdfwrite`; Table G). For the other name keys (`ColorConversionStrategy`,
/// `AutoRotatePages` — `pdfwrite` keys) `-sX=/V` is the string `/V`: on the raster and on
/// `nullpage` gs does not apply them (code 0, Table G), the class is by the table; on `pdfwrite`
/// gs gives 255 (§2 H) — a refusal by a row of the `pdfwrite` table (P2).
///
pub const SLASH_ERROR_KEYS: [&str; 2] = ["PDFSETTINGS", "Overprint"];

/// Keys not of the form `-d`/`-s` have no effect, silently (R2; §2 E).
const SILENT_PREFIXES: [&str; 9] = [
    "--permit-file-read=",
    "--permit-file-write=",
    "--permit-file-control=",
    "--permit-file-all=",
    "--permit-devices=",
    "--debug",
    "-P",
    "-I",
    "-u",
];

/// Own repair key of the gs mode and of `info`.
pub const REPAIR: &str = "--repair";

/// Own key of the render memory limit: `--memory=<size>`, the size as in
/// `Resources::parse_memory` (`4GiB`, `512MiB`).
pub const MEMORY: &str = "--memory";

/// Own key of the other render limits: `--limit=<name>=<count>`, a name of [`LIMITS`].
pub const LIMIT: &str = "--limit";

/// The names of `--limit`: the words by which the refusals of `render.limit` name the quantity.
pub const LIMITS: [&str; 4] = ["work", "pixels", "image_work", "shade_pieces"];

/// Nesting of `@` files.
const AT_FILE_NESTING: usize = 16;

/// The reader of an `@` file: a path to text.
pub type ReadArgs<'a> = &'a mut dyn FnMut(&str) -> Result<String, String>;

/// Parse the arguments (after `GS_OPTIONS`) into items.
pub fn parse(args: &[String], read: ReadArgs<'_>) -> Result<Vec<Item>, CliError> {
    let mut queue: VecDeque<(String, usize)> = args.iter().map(|a| (a.clone(), 0)).collect();
    let mut items = Vec::new();
    let mut ps: Option<Vec<String>> = None;
    let mut stdin = false;
    while let Some((arg, depth)) = queue.pop_front() {
        if let Some(tokens) = ps.as_mut() {
            let ends = arg.starts_with('@')
                || (arg.starts_with('-') && !arg[1..].starts_with(|c: char| c.is_ascii_digit()));
            if !ends {
                tokens.push(arg);
                continue;
            }
            items.push(postscript(ps.take().unwrap_or_default())?);
        }
        if stdin {
            return Err(CliError::new(
                "switch.after_stdin",
                format!("{arg}: arguments after - (stdin) are not supported"),
            ));
        }
        if let Some(path) = arg.strip_prefix('@') {
            if depth >= AT_FILE_NESTING {
                return Err(CliError::new(
                    "args.file",
                    format!("@{path}: command line files nested too deeply"),
                ));
            }
            let text = read(path).map_err(|e| {
                CliError::new(
                    "args.file",
                    format!("unable to open command line file @{path}: {e}"),
                )
            })?;
            let words = split_quoted(&text).ok_or_else(|| {
                CliError::new("args.quote", format!("unterminated quote in @{path}"))
            })?;
            for word in words.into_iter().rev() {
                queue.push_front((word, depth + 1));
            }
            continue;
        }
        match arg.as_str() {
            "-" => {
                stdin = true;
                items.push(Item::Input(Input::Stdin));
                continue;
            }
            "-c" => {
                ps = Some(Vec::new());
                continue;
            }
            // A bare `-f` is only the end of `-c` (§2 C).
            "-f" => continue,
            "-o" => {
                let Some((file, _)) = queue.pop_front() else {
                    return Err(CliError::new(
                        "switch.value",
                        "-o: output file name missing",
                    ));
                };
                items.push(output(&arg, file));
                continue;
            }
            "-q" => {
                items.push(Item::Switch(Switch {
                    raw: arg.clone(),
                    name: "QUIET".into(),
                    value: Value::None,
                    form: Form::Quiet,
                }));
                continue;
            }
            _ => {}
        }
        if let Some(file) = arg.strip_prefix("-f") {
            items.push(Item::Input(Input::File(file.to_owned())));
        } else if let Some(file) = arg.strip_prefix("-o") {
            items.push(output(&arg, file.to_owned()));
        } else if arg.starts_with('-') {
            items.push(Item::Switch(switch(&arg)?));
        } else {
            items.push(Item::Input(Input::File(arg)));
        }
    }
    if let Some(tokens) = ps {
        items.push(postscript(tokens)?);
    }
    Ok(items)
}

/// Arguments of one `-c`: token syntax at the parse stage, before the environment and the
/// device (R10). The class is in the plan, in line order (R6).
fn postscript(args: Vec<String>) -> Result<Item, CliError> {
    ps::tokens(&args.join(" "))?;
    Ok(Item::PostScript(args))
}

fn output(raw: &str, file: String) -> Item {
    Item::Switch(Switch {
        raw: raw.to_owned(),
        name: "OutputFile".into(),
        value: Value::Str(file),
        form: Form::Output,
    })
}

/// One key beginning with `-`, except `-`, `-c`, `-f…`, `-o…`, `-q`.
fn switch(arg: &str) -> Result<Switch, CliError> {
    let simple = |form: Form, name: &str| Switch {
        raw: arg.to_owned(),
        name: name.to_owned(),
        value: Value::None,
        form,
    };
    if let Some(rest) = arg.strip_prefix("--") {
        // The exact word (decision 2026-12-04 'Drop-in — compatibility in one direction').
        if arg == REPAIR {
            return Ok(Switch {
                value: Value::Bool(true),
                ..simple(Form::Repair, "repair")
            });
        }
        // A wrong size or a key without a value is a refusal, like a wrong `-d` value.
        if arg == MEMORY || arg.starts_with("--memory=") {
            let bytes = arg
                .strip_prefix("--memory=")
                .and_then(|size| ifpdf_host::Resources::parse_memory(size).ok())
                .and_then(|bytes| i64::try_from(bytes).ok())
                .ok_or_else(|| value_error(arg))?;
            return Ok(Switch {
                value: Value::Int(bytes),
                ..simple(Form::Memory, "memory")
            });
        }
        if arg == LIMIT || arg.starts_with("--limit=") {
            return limit(arg);
        }
        // The paths a definition file may read: the value is kept.
        if let Some(path) = super::pdfmark::PERMIT_READ
            .iter()
            .find_map(|p| arg.strip_prefix(p))
        {
            return Ok(Switch {
                value: Value::Str(path.to_owned()),
                ..simple(Form::Silent, arg)
            });
        }
        if SILENT_PREFIXES.iter().any(|p| arg.starts_with(p)) {
            return Ok(simple(Form::Silent, arg));
        }
        if rest.starts_with("saved-pages") {
            return Ok(simple(Form::Refuse, arg));
        }
        return Err(CliError::new(
            "switch.unknown",
            format!("unknown switch '{arg}'"),
        ));
    }
    let mut chars = arg[1..].chars();
    let letter = chars.next().unwrap_or(' ');
    let rest = chars.as_str();
    match letter {
        'd' | 'D' => define(arg, rest, Form::D),
        's' | 'S' => define(arg, rest, Form::S),
        'r' => {
            let (x, y) = match rest.split_once('x') {
                Some((x, y)) => (number(x), number(y)),
                None => (number(rest), number(rest)),
            };
            // Less than 1 is a value error on any device (measurement: gs at `-r0`,
            // `-r0.5`, `-r-1` gives code 255, on `pdfwrite` too).
            match (x, y) {
                (Some(x), Some(y)) if x >= 1.0 && y >= 1.0 => Ok(Switch {
                    raw: arg.to_owned(),
                    name: "r".into(),
                    value: Value::Res(x, y),
                    form: Form::Res,
                }),
                _ => Err(value_error(arg)),
            }
        }
        'g' => {
            let size = rest
                .split_once('x')
                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
            match size {
                Some((w, h)) => Ok(Switch {
                    raw: arg.to_owned(),
                    name: "g".into(),
                    value: Value::Size(w, h),
                    form: Form::Geom,
                }),
                None => Err(value_error(arg)),
            }
        }
        'K' | 'M' | 'N' | 'Z' | 'T' => Ok(simple(Form::Silent, arg)),
        'p' => Ok(simple(Form::Refuse, arg)),
        _ if SILENT_PREFIXES.iter().any(|p| arg.starts_with(p)) => Ok(simple(Form::Silent, arg)),
        _ => Ok(simple(Form::Unknown, arg)),
    }
}

/// `-dName[=value]`, `-sName=value`; `#` equals `=`.
fn define(arg: &str, rest: &str, form: Form) -> Result<Switch, CliError> {
    let (name, value) = match rest.find(['=', '#']) {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    if name.is_empty() {
        return Err(value_error(arg));
    }
    let key = NAME_KEYS.contains(&name);
    let value = match (form, value) {
        (Form::D, None) => Value::Bool(true),
        (Form::D, Some(v)) => match v {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" => Value::Null,
            _ if v.starts_with('/') => Value::Name(v[1..].to_owned()),
            _ => {
                if let Ok(n) = v.parse::<i64>() {
                    Value::Int(n)
                } else if let Some(r) = number(v) {
                    Value::Real(r)
                } else {
                    return Err(value_error(arg));
                }
            }
        },
        (_, None) => return Err(value_error(arg)),
        (_, Some(v)) if key && v.starts_with('/') && SLASH_ERROR_KEYS.contains(&name) => {
            return Err(CliError::new(
                "switch.value",
                format!(
                    "{arg}: give the name without / after -s, or use -d{name}=/{}",
                    &v[1..]
                ),
            ));
        }
        (_, Some(v)) if key && !v.starts_with('/') => Value::Name(v.to_owned()),
        (_, Some(v)) => Value::Str(v.to_owned()),
    };
    Ok(Switch {
        raw: arg.to_owned(),
        name: name.to_owned(),
        value,
        form,
    })
}

/// A PostScript-form number: integer or real (`300.000000`, `1e2`).
fn number(s: &str) -> Option<f64> {
    let ok = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
    s.parse::<f64>().ok().filter(|v| ok && v.is_finite())
}

/// `--limit=<name>=<count>`; a wrong name or count is a refusal, like a wrong `--memory`.
fn limit(arg: &str) -> Result<Switch, CliError> {
    let error = |why: String| {
        CliError::new(
            "switch.value",
            format!("invalid value for option {arg}: {why}"),
        )
    };
    let form = || {
        format!(
            "use {LIMIT}=<name>=<count> with a name of {} and a count above 0",
            LIMITS.join(", ")
        )
    };
    let value = arg.strip_prefix("--limit=").unwrap_or_default();
    let (name, count) = value.split_once('=').unwrap_or((value, ""));
    if name == "memory" {
        return Err(error(format!("use {MEMORY}=<size>")));
    }
    if !LIMITS.contains(&name) {
        return Err(error(form()));
    }
    // Digits only: `i64::from_str` takes a sign too.
    let count = Some(count)
        .filter(|count| count.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|count| count.parse::<i64>().ok())
        .filter(|&count| count > 0)
        .ok_or_else(|| error(form()))?;
    Ok(Switch {
        raw: arg.to_owned(),
        name: name.to_owned(),
        value: Value::Int(count),
        form: Form::Limit,
    })
}

fn value_error(arg: &str) -> CliError {
    CliError::new(
        "switch.value",
        format!("invalid value for option {arg}, use -sNAME= to define string constants"),
    )
}

/// The words of an `@` file: the separator is spaces and line breaks; double quotes keep
/// spaces and are removed at the start and inside a word (§2 G). An unclosed quote — `None`.
pub fn split_quoted(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if started {
        words.push(word);
    }
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--memory=<size>` — bytes by `Resources::parse_memory`; a wrong size and a key
    /// without a value are a `switch.value` refusal, like a wrong `-d` value.
    #[test]
    fn memory_switch() {
        for (size, bytes) in [("4GiB", 4u64 << 30), ("512MiB", 512 << 20), ("1000", 1000)] {
            let arg = format!("--memory={size}");
            let parsed = switch(&arg).expect("key");
            assert_eq!(parsed.form, Form::Memory, "{arg}");
            assert_eq!(parsed.value.int(), i64::try_from(bytes).ok(), "{arg}");
            assert_eq!(
                ifpdf_host::Resources::parse_memory(size).ok(),
                Some(bytes),
                "{arg}"
            );
        }
        let wrong = value_error("-dFirstPage=x").code;
        for arg in [
            "--memory",
            "--memory=",
            "--memory=4XB",
            "--memory=0",
            "--memory=1.5GiB",
        ] {
            let error = switch(arg).expect_err(arg);
            assert_eq!(error.code, wrong, "{arg}");
        }
        assert_eq!(switch("-dFirstPage=x").expect_err("-d").code, wrong);
    }

    /// `--limit=<name>=<count>`: every name with its count; a wrong name, a wrong count and
    /// `memory` are `switch.value` refusals, the first two with the names.
    #[test]
    fn limit_switch() {
        for name in LIMITS {
            let arg = format!("--limit={name}=17179869184");
            let parsed = switch(&arg).expect("key");
            assert_eq!(parsed.form, Form::Limit, "{arg}");
            assert_eq!(parsed.name, name, "{arg}");
            assert_eq!(parsed.value, Value::Int(1 << 34), "{arg}");
        }
        for arg in [
            "--limit",
            "--limit=",
            "--limit=pixels",
            "--limit=pixels=",
            "--limit=pixels=0",
            "--limit=pixels=+1",
            "--limit=pixels=1.5",
            "--limit=pixels=1GiB",
            "--limit=pixels=99999999999999999999",
            "--limit=Pixels=1",
            "--limit=edges=1",
        ] {
            let error = switch(arg).expect_err(arg);
            assert_eq!(error.code, "switch.value", "{arg}");
            assert!(error.text.contains(&LIMITS.join(", ")), "{arg}: {error:?}");
        }
        let error = switch("--limit=memory=4GiB").expect_err("memory");
        assert_eq!(error.code, "switch.value");
        assert!(error.text.contains("--memory=<size>"), "{error:?}");
    }
}
