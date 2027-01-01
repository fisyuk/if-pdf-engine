//! The mode compatible with the Ghostscript 10.08.0 command line.

mod alpha;
pub mod bbox;
mod black;
pub mod boxes;
pub mod cond;
pub(crate) mod condition;
pub mod devices;
pub mod exec;
mod joined;
pub mod keys;
pub mod omitted;
pub mod output;
pub mod pages;
pub mod paper;
pub mod parse;
pub mod pdfmark;
pub mod plan;
pub mod proof;
pub mod ps;
pub mod raster;
mod simulated;
mod spot_overprint;
pub(crate) mod stop;
pub mod switches;
pub mod txtwrite;

use std::ffi::OsString;
use std::io::{Read, Write};

use crate::{BIN, CliError, GS_COMPAT, GsEnv, PREFIX, VERSION, banner, fail, strings};
use parse::{Item, Value};

/// The trademark line is only in the `-h` help (R1).
pub const TRADEMARK: &str = "Ghostscript is a registered trademark of Artifex Software, Inc.; \
     ifPDF Engine is not affiliated with Artifex";

/// The address of the gs help of the version from which the tables were taken.
pub const GS_DOCS: &str = "https://ghostscript.readthedocs.io/en/gs10.08.0/Use.html";

/// The output streams by the command line (R10): `-q`; `-sstdout=%stderr`; data to stdout.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Streams {
    pub quiet: bool,
    /// The lines that would go to stdout go to stderr.
    pub to_stderr: bool,
    /// stdout is taken by the device data (`-o -`, `%stdout`).
    pub data: bool,
}

impl Streams {
    /// By the parsed items, with the keys from `@` files: `-q`, `-dQUIET`;
    /// `-sstdout=%stderr`; the last output — `-`, `%stdout`.
    pub fn of_items(items: &[Item]) -> Streams {
        let mut s = Streams::default();
        for item in items {
            let Item::Switch(switch) = item else { continue };
            match (switch.name.as_str(), &switch.value) {
                ("QUIET", Value::None | Value::Bool(true)) => s.quiet = true,
                ("stdout", v) if v.text() == Some("%stderr") => s.to_stderr = true,
                ("OutputFile", v) => s.data = v.text().is_some_and(stdout_name),
                _ => {}
            }
        }
        s
    }

    /// A look at the arguments as they are — for parse and environment errors, when there are no
    /// items.
    pub fn of(args: &[String]) -> Streams {
        let mut s = Streams::default();
        let stdout = stdout_name;
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let arg = arg.as_str();
            let def = arg
                .strip_prefix("-d")
                .or_else(|| arg.strip_prefix("-D"))
                .or_else(|| arg.strip_prefix("-s"))
                .or_else(|| arg.strip_prefix("-S"))
                .map(|rest| match rest.find(['=', '#']) {
                    Some(i) => (&rest[..i], Some(&rest[i + 1..])),
                    None => (rest, None),
                });
            match (arg, def) {
                ("-q", _) | (_, Some(("QUIET", _))) => s.quiet = true,
                (_, Some(("stdout", Some("%stderr")))) => s.to_stderr = true,
                (_, Some(("OutputFile", Some(v)))) if stdout(v) => s.data = true,
                ("-o", _) => s.data |= it.next().is_some_and(|v| stdout(v)),
                _ if arg.starts_with("-o") => s.data |= stdout(&arg[2..]),
                _ => {}
            }
        }
        s
    }
}

/// Output to stdout: `-`, `%stdout`, `%stdout%`.
fn stdout_name(v: &str) -> bool {
    matches!(v, "-" | "%stdout" | "%stdout%")
}

/// An error: to stderr; duplicated as `**** Error: …` to stdout, if it is not taken by data and not
/// redirected to stderr (R10). Code 1.
pub fn report(error: &CliError, streams: Streams, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let code = fail(error, err);
    if !streams.data && !streams.to_stderr {
        let _ = writeln!(out, "**** {error}");
    }
    code
}

/// Execute a gs command line. `env` is the gs environment: `GS_OPTIONS` goes before the
/// arguments, `GS_DEVICE` is the device if the line has none.
pub fn run(
    args: &[OsString],
    env: &GsEnv,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    run_signals(args, env, stdin, out, err, false).0
}

/// [`run`], with `signals` the raster run installs the handler of SIGINT and SIGTERM: the exit
/// code and the signal that cancelled the run. After such a cancel nothing is printed of the
/// error, as Ghostscript 10.08 prints nothing on these signals.
///
pub(crate) fn run_signals(
    args: &[OsString],
    env: &GsEnv,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
    signals: bool,
) -> (i32, Option<i32>) {
    let mut received = None;
    let code = run_in(args, env, stdin, out, err, (signals, &mut received));
    (code, received)
}

fn run_in(
    args: &[OsString],
    env: &GsEnv,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
    (signals, received): (bool, &mut Option<i32>),
) -> i32 {
    let cmd = match strings(args) {
        Ok(args) => args,
        Err(e) => return fail(&e, err),
    };
    let all = match with_env(cmd.clone(), env) {
        Ok(all) => all,
        Err(env_error) => {
            // Order of the R10 checks: parsing before the environment.
            let e = parse::parse(&cmd, &mut read_args)
                .err()
                .unwrap_or(env_error);
            return report(&e, Streams::of(&cmd), out, err);
        }
    };
    for arg in &all {
        match arg.as_str() {
            "--version" => {
                let _ = writeln!(out, "{BIN} {VERSION}");
                return 0;
            }
            "-v" => {
                let _ = writeln!(out, "{}", banner());
                return 0;
            }
            "-h" | "-?" | "--help" => {
                let _ = out.write_all(help().as_bytes());
                return 0;
            }
            _ => {}
        }
    }
    let parsed = parse::parse(&all, &mut read_args);
    let streams = match &parsed {
        Ok(items) => Streams::of_items(items),
        Err(_) => Streams::of(&all),
    };
    // A line on the progress route; with `-o -` the route is `TO MEASURE` against gs.
    let tell = |out: &mut dyn Write, err: &mut dyn Write, line: &str| {
        let _ = if streams.to_stderr {
            writeln!(err, "{line}")
        } else {
            writeln!(out, "{line}")
        };
    };
    let say = |out: &mut dyn Write, err: &mut dyn Write, line: &str| {
        if !streams.quiet {
            tell(out, err, line);
        }
    };
    say(out, err, &banner());
    let mut progress = exec::Report {
        signals,
        ..exec::Report::default()
    };
    let result = parsed
        .and_then(|items| plan::plan(&items, env.device.as_deref()))
        .and_then(|plan| {
            for w in &plan.warnings {
                let _ = writeln!(err, "{w}");
            }
            exec::run(&plan, stdin, &mut progress)
        });
    // Definition file text keeps its place among the progress lines and is not hidden by
    // `-q`.
    let mut printed = progress.printed.iter().peekable();
    for (i, line) in progress.progress.iter().enumerate() {
        while let Some((_, text)) = printed.next_if(|(at, _)| *at <= i) {
            tell(out, err, text);
        }
        say(out, err, line);
    }
    for (_, text) in printed {
        tell(out, err, text);
    }
    // The lines of `bbox` go to stderr whatever the streams, also when a later page
    // fails.
    for line in &progress.boxes {
        let _ = writeln!(err, "{line}");
    }
    for w in &progress.warnings {
        let _ = writeln!(err, "{w}");
    }
    *received = progress.received;
    if received.is_some() {
        // Cancelled by a signal: the files are removed, nothing of the error is printed.
        return 1;
    }
    match result {
        Ok(()) => {
            // Device data to stdout (`-o -`) after the progress lines, as in gs.
            let document = progress.document.as_deref().unwrap_or_default();
            for data in [&progress.data[..], document] {
                if !data.is_empty() {
                    let _ = out.write_all(data);
                    let _ = out.flush();
                }
            }
            0
        }
        Err(e) => report(&e, streams, out, err),
    }
}

fn read_args(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// `GS_OPTIONS` is split on spaces and goes before the arguments (`Use.html`; §2 G).
/// A double quote in it is `env.quote` (gs: 'Unterminated quote', code 1).
fn with_env(args: Vec<String>, env: &GsEnv) -> Result<Vec<String>, CliError> {
    let Some(options) = env.options.as_deref() else {
        return Ok(args);
    };
    if options.contains('"') {
        return Err(CliError::new(
            "env.quote",
            format!("double quote in GS_OPTIONS is not supported: {options}"),
        ));
    }
    Ok(options
        .split_whitespace()
        .map(str::to_owned)
        .chain(args)
        .collect())
}

/// The `pdfwrite` section of the help (R12): the lines `crate::pdfwrite::keys::KEYS`.
fn pdfwrite_help() -> String {
    use crate::pdfwrite::keys::{KEYS, State};
    let mut s = String::from("pdfwrite switches (base: done by the pdfwrite pipeline):\n");
    for key in KEYS {
        let names: Vec<String> = key.names.iter().map(|n| spelled(n)).collect();
        let when = values(key.names[0], key.when);
        let state = match key.state {
            State::Base => "base".to_owned(),
            State::NoAction => "no action".to_owned(),
            State::Ignored => "ignored with a warning".to_owned(),
            State::Cond(_) => "by file".to_owned(),
            State::With(name, value) => format!("acts only with -s{name}={value}"),
            State::Classic => "classic xref table".to_owned(),
            State::Linear => "linearized file".to_owned(),
            State::Version => "output version".to_owned(),
            State::Refused => "refused (exit 1)".to_owned(),
            State::NotReady => "not ready (exit 1)".to_owned(),
        };
        let default = key
            .default
            .map(|(v, _)| format!("; gs default {v}"))
            .unwrap_or_default();
        s.push_str(&format!(
            "  {}{when}: {state}{default}; {}\n",
            names.join(" "),
            key.hint
        ));
    }
    s
}

/// Values of a help line: ` (value: …)`; any value — empty (without Rust
/// debug printing).
fn values(name: &str, when: switches::When) -> String {
    use switches::When;
    let s_key = spelled(name).starts_with("-s");
    let text = |v: &str| {
        if s_key { v.to_owned() } else { format!("/{v}") }
    };
    let milli = |n: i64| format!("{}", n as f64 / 1000.0);
    let join = |items: Vec<String>| items.join(", ");
    let list = match when {
        When::Any => return String::new(),
        When::Bool(b) => b.to_string(),
        When::Boolean => "true, false".to_owned(),
        When::Int(n) => n.to_string(),
        When::Ints(ns) => join(ns.iter().map(i64::to_string).collect()),
        When::Integer => "an integer".to_owned(),
        When::Name(n) => text(n),
        When::Names(ns) => join(ns.iter().map(|n| text(n)).collect()),
        When::Whole => "a whole ppi, the same for X and Y".to_owned(),
        When::Res => "X and Y from 1 to 1000000".to_owned(),
        When::Levels(ns) => join(ns.iter().map(|n| milli(*n)).collect()),
        When::Range(lo, hi) => format!("{} to {}", milli(lo), milli(hi)),
        When::IntIn(lo, hi) if lo == hi => lo.to_string(),
        When::IntIn(lo, hi) => format!("an integer {lo} to {hi}"),
    };
    format!(" (value: {list})")
}

/// How a key is written in the help: `-d`/`-s` per the snapshot of the gs help; `-sstdout` per
/// `Use.html` ('-sstdout=filename'), it is not in the snapshot.
fn spelled(name: &str) -> String {
    match name {
        "r" | "g" => format!("-{name}"),
        "stdout" => "-sstdout".to_owned(),
        _ if switches::DOC_KEYS.contains(&format!("s{name}").as_str()) => format!("-s{name}"),
        _ => format!("-d{name}"),
    }
}

/// The help (R12): the top is in our own words; the devices and the keys by class are from the same
/// tables as the parse. Printed on `-h`, `-?`, `--help` and without arguments.
///
pub fn help() -> String {
    use switches::{Class, ROWS};
    let mut s = format!(
        "{}\n\n\
         Usage:\n  \
         {BIN} [switches] [file.pdf ...]  gs-style command line\n  \
         {BIN} info [--repair] [-dSAFER] <file.pdf> document facts as JSON, no rendering\n  \
         {BIN} --version                  engine version\n  \
         {BIN} -h                         this help (also -? and --help)\n\n\
         Command lines written for Ghostscript {GS_COMPAT} to work on PDF run here with the\n\
         same switches, devices, GS_OPTIONS and GS_DEVICE, as far as the engine goes.\n\
         Switches the engine cannot use are skipped, silently or with a warning, or stop\n\
         the run with exit code 1 and a message; the class of each is listed below.\n\n\
         Common switches:\n  \
         device       -sDEVICE=<name> (list below)\n  \
         output       -o <file> or -sOutputFile=<file>; %d in the name numbers pages, - is stdout\n  \
         resolution   -r<ppi>\n  \
         pages        -dFirstPage=<n> -dLastPage=<n> or -sPageList=<list>\n  \
         quiet        -q: no banner, no progress lines\n  \
         arguments    @<file> takes more arguments from a file\n  \
         = or #       -sDEVICE#tiffsep is the same as -sDEVICE=tiffsep\n  \
         pdfmarks     -c <marks>: pdfmarks and the few operators listed in the guide; -f ends them\n  \
         input        -: the PDF from standard input, as the last argument\n  \
         version      -v: the first line of this help\n\n",
        banner()
    );
    s.push_str("Devices:\n");
    for (title, ready) in [("  available:", true), ("  not available yet:", false)] {
        let mut listed = devices::DEVICES
            .iter()
            .filter(|d| (d.ready || d.proof) == ready)
            .peekable();
        if listed.peek().is_none() {
            continue;
        }
        s.push_str(title);
        for d in listed {
            s.push(' ');
            s.push_str(d.name);
            if d.proof {
                s.push('*');
            }
        }
        s.push('\n');
    }
    s.push_str(&format!(
        "  * output in the device colour space; a print proof with -d{PREFIX}Proof, and without it on the 8-bit devices for a file with overprint or a PDF/X claim (not one whose print conditions are all RGB or gray)\n"
    ));
    s.push_str("  -dNODISPLAY is nullpage\n  not supported:");
    for d in devices::NOT_SUPPORTED {
        s.push(' ');
        s.push_str(d);
    }
    s.push_str(
        "\n\nSwitches (class on CMYK / RGB and gray devices; on nullpage, and on txtwrite and bbox except the page geometry switches, output switches have no action):\n",
    );
    let class = |c: Class| match c {
        Class::Supported => "supported",
        Class::NoAction => "no action",
        Class::Ignored => "ignored with a warning",
        Class::Refused => "refused (exit 1)",
        Class::NotReady => "not ready (exit 1)",
    };
    let own: Vec<_> = switches::OWN_ROWS.iter().map(|r| (r, true)).collect();
    let own_s = switches::OWN_S_ROWS.iter().map(|r| (r, true));
    for (row, mine) in ROWS.iter().map(|r| (r, false)).chain(own).chain(own_s) {
        let s_key = switches::OWN_S_ROWS.iter().any(|r| std::ptr::eq(r, row));
        let names: Vec<String> = row
            .names
            .iter()
            .map(|n| {
                if s_key {
                    format!("-s{PREFIX}{n}=<file>")
                } else if mine {
                    format!("-d{PREFIX}{n}")
                } else {
                    spelled(n)
                }
            })
            .collect();
        let when = if mine {
            values("", row.when)
        } else {
            values(row.names[0], row.when)
        };
        let (cmyk, rgb) = match row.cond {
            Some(_) if row.rgb_cond => ("by file", "by file"),
            Some(_) => ("by file", class(row.rgb)),
            None => (class(row.cmyk), class(row.rgb)),
        };
        let classes = if cmyk == rgb {
            cmyk.to_owned()
        } else {
            format!("{cmyk} / {rgb}")
        };
        let default = row
            .default
            .map(|(v, _)| format!("; gs default {v}"))
            .unwrap_or_default();
        // Without a colour proof.
        let device = row
            .device
            .map(|(c, hint)| {
                let hint = if hint.is_empty() {
                    String::new()
                } else {
                    format!(" ({hint})")
                };
                format!("; without -d{PREFIX}Proof: {}{hint}", class(c))
            })
            .unwrap_or_default();
        // Rows of separate devices.
        let on = if row.devices.is_empty() {
            String::new()
        } else {
            format!(" on {}", row.devices.join(", "))
        };
        // What the key does on RGB and gray devices, if not the row's hint.
        let additive = row
            .rgb_hint
            .map(|hint| format!("; on RGB and gray devices: {hint}"))
            .unwrap_or_default();
        s.push_str(&format!(
            "  {}{when}{on}: {classes}{device}{default}; {}{additive}\n",
            names.join(" "),
            row.hint
        ));
    }
    s.push_str(&format!(
        "  {}: supported; {}\n",
        parse::REPAIR,
        switches::REPAIR_HINT
    ));
    s.push_str(&format!(
        "  {}=<size>: supported; {}\n",
        parse::MEMORY,
        switches::MEMORY_HINT
    ));
    s.push_str(&format!(
        "  {}=<name>=<count>: supported; {}\n",
        parse::LIMIT,
        switches::LIMIT_HINT
    ));
    s.push_str(
        "  other documented gs switches: refused (not classified yet); \
         undocumented: ignored with a warning\n  \
         --permit-file-read=<path> --permit-file-all=<path>: the files the inputs after it may read, by file in a pdfmark definition file or in the pdfmarks of -c and by /F of an external stream: <d>/f the file, <d>/ the files directly in the folder, a * as the last character every path that begins so, any other * a run of characters without /, * alone every path; a list is split at : (on Windows ;)\n  \
         -P -I -K -M -N -u -Z -T other --permit-* --debug: no action; -p --saved-pages: refused\n\n",
    );
    s.push_str(&pdfwrite_help());
    s.push_str(
        "\nDifferences from gs:\n  \
         the program has its own name; the file name of the binary changes nothing\n  \
         --version prints the engine version\n  \
         no arguments: this help (there is no interactive mode)\n  \
         an input file named info is given as ./info: info first is the subcommand\n  \
         only PDF input, and pdfmarks (/DOCINFO, /PAGES, /PAGE, /OUT, /DOCVIEW, /OBJ, /PUT) in -c or in a definition file, as the gs PDF/A definition file, whose edits pdfwrite applies; missing or encrypted input is an error and nothing is written\n  \
         broken input is repaired the way gs reads it, with a Warning: pdf.repair_<kind> line for each kind; input the engine cannot repair is an error and nothing is written (gs: exit 0, pdfwrite writes an empty page)\n  \
         three repairs where gs picks one of several candidates (object bodies of one number, trailers, catalogs) are done only with --repair (gs picks silently); unreadable bodies at a correct entry and object streams with an unknown filter or broken Flate data that loses an object (they drop objects) are also repaired only with --repair\n  \
         -dPDFSTOPONERROR: only six kinds are repaired (19-byte xref entries, an entry numbered /Size, one CR after the stream keyword, a generation mismatch, numbers in exponent form, Flate data with a wrong adler32), with --repair also object streams with an unknown filter or broken Flate data that loses an object; any other repair is refused: exit 1, nothing is written (gs writes the file up to the error or exits 0 without the repair)\n  \
         -dPDFSTOPONERROR before a pdfwrite input: the written pages are checked as the raster devices read them under the switch (an annotation pdfwrite keeps: only its own entries, an undefined /F, a name its appearance misses with the category null); where gs pdfwrite stops: exit 1, nothing is written (gs writes the file up to the error, then exits 1)\n  \
         read by the standard, not as gs reads it: offsets count from %PDF- after leading junk, also with -dPDFSTOPONERROR (gs stops); an entry past /Size, of a trailer or of an xref stream's /Index, is no object, also with -dPDFSTOPONERROR (gs reads it); a body without an xref entry is not read; an entry and body of generation 1 under a reference of generation 0 are null (gs reads the last three)\n  \
         a reference with a generation above 65,535 or an object number out of range is null (gs reads the object of that number, or stops under -dPDFSTOPONERROR)\n  \
         -dPDFSTOPONERROR before an input: a null or undefined /Kids item, or such an item of a page's /MediaBox, a content kind gs stops on (a colour operator fault, cs of a colour space that does not parse, a missing resource name, a form calling itself, a stray ] >> ) >, and the rest listed at https://github.com/fisyuk/if-pdf-engine/blob/main/docs/guide/codes.md), or a null or undefined page /Group, /Contents, /Annots, annotation /Rect or /AP, trailer /Info or inherited /Rotate where gs stops on it, gives exit 1 and no page (gs writes the pages before it, then exits 1), also on nullpage (not in a pattern cell), txtwrite and bbox (which prints the lines of the pages before it); inside a soft mask group set on the page or in its forms the group ends there and its soft mask is dropped, as gs paints it, and nothing stops; inside a text object or a Type 3 glyph run from the page or its forms (not from a pattern cell) the page is drawn cut there and stops only with an annotation appearance stream run after it (no own appearance, nor one hidden by its /OC); from an annotation appearance that appearance is cut there, no later annotation is drawn and nothing stops, a null annotation /Rect included (a null or undefined /AP still does)\n  \
         %PDF- starting at bytes 1019 to 1023 is read (gs: not a PDF); an xref entry with offset 0 is repaired for that number only (gs rebuilds the whole table)\n  \
         pdfwrite without switches copies the selected pages: gs defaults that change content are not applied\n  \
         -dPDFSETTINGS applies what the set changes against /default, JPEG for lossless photographs included; an explicit switch wins over the set in any order; a part of the set the engine lacks is named in a warning\n  \
         an empty page selection on pdfwrite is an error (exit 1), also where every selected page is one gs does not draw (a null or undefined /MediaBox item)\n  \
         -sPageList pages past the end of a document are skipped with one warning per input on stderr (gs prints an error block for each to stdout); under -dPDFSTOPONERROR they give exit 1 and no page (gs writes the pages before them, then exits 1)\n  \
         a -sPageList number above 2147483647 is refused (gs reads it modulo 2^32)\n  \
         MaxSpots: without the switch every spot plate is written (gs: 10)\n  \
         spot colours on CMYK devices without spot plates go through the alternate colour space\n  \
         default profiles are ours: sGrey, sRGB, ISO Coated v2\n  \
         device switches after the first input are not applied, as in gs: a warning switch.ignored (an error in strict mode)\n  \
         errors are also printed to stdout as **** Error: ... unless stdout carries data or -sstdout=%stderr\n  \
         pdfwrite without -dCompatibilityLevel, -dPDFX and -dPDFSETTINGS=/screen or /ebook keeps the input PDF version (gs writes 1.7)\n  \
         pdfwrite keeps /Rotate (gs bakes rotation into the content) and the first string of /ID (the second, and both where the input has none, come from the data of the file); it writes no new dates but where an edit changes a file that claims PDF/X, and under -dPDFX=4: ModDate, xmp:ModifyDate and xmp:MetadataDate are then 1 s after the latest date in the file; -dPDFA=1 makes the dates of /Info and of the XMP agree; a claim that the edit breaks or that cannot be checked is dropped with a warning (gs without -dPDFX or -dPDFA drops the claims and output intents)\n  \
         pdfwrite: destinations, names and GoTo actions on removed pages are removed; other references to them are removed or become null\n  \
         pdfwrite merging inputs: bookmarks, page labels, named destinations, form fields and attachments of every input are kept; a field or attachment whose name is taken gets a new one (a warning; gs paints form fields into the page and keeps only the last attachment of a name); document scripts, metadata and the opening action come from the first input only\n  \
         pdfwrite: objects of removed pages are not written\n  \
         pdfwrite -dUse<Box>Box: a page without the box keeps its CropBox and is seen at the CropBox size (gs keeps the MediaBox size and clips the content by the CropBox)\n  \
         pdfwrite -dFIXEDMEDIA (any value) and -g: refused (gs clips the content to the old MediaBox)\n  \
         a page within 0.032 pt of a gs paper size, or, on the raster devices, of the -sPAPERSIZE, -dDEVICEWIDTHPOINTS, -dDEVICEWIDTH size without -dFIXEDMEDIA, -g or -dPDFFitPage, keeps its own size with a warning (gs resizes it to that size)\n  \
         tiff32nc, tiffscaled32, tiffscaled4, tiff64nc, psdcmyk, psdcmyk16 and jpegcmyk embed our output profile (ISO Coated v2 or -sOutputICCProfile), not the gs default profile\n  \
         tiffsep and tiffsep1 with more than one page need %d in the output name (gs: the plates of page 1); the other TIFF devices write one TIFF, as in gs\n  \
         psdcmyk and psdcmyk16 with more than one page need %d in the output name, also with -o - (gs: an empty file, exit 0)\n  \
         psdcmyk and psdcmyk16: a side over 30000 px, more than 52 spot colours or a spot name over 255 bytes is an error before rendering (gs writes a file outside the PSD format)\n  \
         psdcmyk and psdcmyk16: every spot colour is a channel without -dMaxSpots (gs: 10 channels, the rest merged into CMYK); a spot colour declared but not painted has no channel (gs: an unnamed empty channel)\n  \
         psdcmyk and psdcmyk16: image resource sizes do not count the pad byte (gs counts it)\n  \
         jpegcmyk: -dQFactor is not applied (a warning); the quality is -dJPEGQ, 75 by default\n  \
         -dDownScaleFactor (tiffsep, tiffscaled32, tiffscaled24, tiffscaled8, tiffscaled, pngmonod, psdcmyk, psdcmyk16, png16m, pngalpha, png16malpha, pnggray, jpeg, jpeggray) above 8 is an error before rendering (gs: a garbage page, exit 0); so are -r below N (gs: TIFF resolution 0/1) and a page side shorter than N pixels (gs: a broken file, exit 0)\n  \
         -dDownScaleFactor with -r not divisible by N: the TIFF resolution is r/N to 1/1000 (gs: the whole part of r/N); png16m, pngalpha, png16malpha and pnggray have r/N in pixels per metre as in gs, jpeg and jpeggray the density below\n  \
         jpeg and jpeggray: the JFIF density is r/N to the nearest whole ppi per axis, the density of the picture in the file (gs: the whole part of r, not divided by N); above 65535 no density (gs: r modulo 65536)\n  \
         pngalpha and png16malpha with -dDownScaleFactor: the colour of a block is the mean weighted by alpha, as PNG asks of colour not multiplied by alpha (gs: the mean without the weight, so the black or white it keeps under alpha 0 darkens or lightens every edge)\n  \
         -dFILTERVECTOR with -dGraphicsAlphaBits above 1, the default of pngalpha: fills and strokes are left out as without anti-aliasing (gs: shadings only)\n  \
         tiffsep, tiff32nc and tiffscaled32 output and plate names longer than 255 bytes are errors before rendering (gs writes them as is); * ? \" < > | are written as in gs\n  \
         pdfwrite: an output name that gs refuses (** after %d is replaced by *) leaves no file (gs keeps the first page file)\n  \
         CMYK devices and the print proof: a profile switch with a profile of another colour space is an error before rendering (gs: exit 0)\n  \
         tiffsep: two spot plates whose names differ only in case get distinct names (gs: one name, one plate overwrites the other on case-insensitive volumes)\n  \
         CMYK devices and the print proof: a file that claims PDF/X goes through the profile of its own output intent, with one warning (ISO 15930; gs: only with -dUsePDFX3Profile); -dUsePDFX3Profile=false: the built-in profile\n  \
         -dUsePDFX3Profile with a non-CMYK output intent or, on CMYK devices, with -sOutputICCProfile: refused (gs proofs with the intent profile)\n  \
         black point compensation: at Relative colorimetric shadow pixels may differ from gs by 1 level; at Perceptual and Saturation it follows ISO 18619 (gs: the lcms rule) and shadows may differ more\n  \
         print proof: one anti-aliasing for text and graphics, the larger of -dTextAlphaBits and -dGraphicsAlphaBits (gs: separate)\n  \
         RGB and gray devices: PNG RGB with the built-in sRGB has sRGB and gAMA chunks (gs: sRGB alone); pnggray names the built-in profile sGrey-v4.icc and carries ours\n  \
         RGB and gray devices without the print proof: anti-aliasing averages everything (gs: fills, strokes and text only); default profiles are ours; -dOverprint=/simulate refused on the 1-bit devices; -dUsePDFX3Profile refused with an output intent (gs proofs with it)\n  \
         gray print proof: every colour, DeviceGray too, goes through the print profile to the device profile, sGrey or -sOutputICCProfile (gs gray devices keep DeviceGray as is)\n\n",
    );
    s.push_str(&format!("{TRADEMARK}.\ngs documentation: {GS_DOCS}\n"));
    s
}
