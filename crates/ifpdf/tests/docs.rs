//! Documentation from code:
//! - D1 — `docs/guide/cli-help.txt` is byte-equal to the `-h` help; with `PDFE_DOCS_BLESS=1`
//!   the file is rewritten first;
//! - D2 — every `ifpdf` command of the ` ```sh ` blocks in `README.md` and
//!   `docs/guide/*.md` is executed: code 0, output on disk, the `info` output is JSON;
//! - D3 — block lines outside the rules are an error with file and line; the `-r` resolution in an
//!   example is not above [`MAX_PPI`];
//! - Every example is executed twice: the second run after deleting what the first
//!   created gives the same files and the same stdout (principle 5);
//! - D5 (R4, R10) — the names in backticks of the `###` headings of the page `output.md` are the
//!   same as in the `available:` line of the help (without `*`);
//! - D6 (R10) — code in backticks of the pages is in `docs/guide/codes.md`;
//! - D7 (R10) — the pages hold no task IDs and no internal paths.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use common::{bin, call, dir, spot_pdf};
use ifpdf::gs::help;

/// The help file from the repository root.
const HELP_FILE: &str = "docs/guide/cli-help.txt";
/// The binary name in the examples.
const PROGRAM: &str = "ifpdf";
/// The ` ```sh ` lines that are not executed: installation and changing into a directory.
const SKIPPED: [&str; 3] = ["cargo ", "git clone ", "cd "];
/// The resolution limit in the examples, ppi: the example run stays fast.
const MAX_PPI: f64 = 150.0;
/// The code catalog from the repository root.
const CODES_FILE: &str = "docs/guide/codes.md";
/// The output devices page from the repository root (D5).
const OUTPUT_FILE: &str = "docs/guide/output.md";
/// D6: the last part that makes the text a file name, not a code (`input.pdf`).
const EXTENSIONS: [&str; 9] = [
    "pdf", "md", "txt", "tif", "png", "jpg", "pam", "json", "icc",
];
/// The published `info` schema from the repository root (test `schema_file` of `ifpdf-info`).
const SCHEMA_FILE: &str = "docs/guide/info-schema.json";
/// D7: internal paths and documents that are not in the public texts (case-sensitive).
const INTERNAL: [&str; 7] = [
    "docs/tasks/",
    "docs/research/",
    "DECISIONS.md",
    "FEATURES.md",
    "QUEUE.md",
    "docs/board/",
    "PLAN.md",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// D1.
#[test]
fn cli_help_file_matches_help() {
    let path = root().join(HELP_FILE);
    let text = help();
    if std::env::var_os("PDFE_DOCS_BLESS").is_some_and(|v| v == "1") {
        std::fs::write(&path, &text).expect("write the help");
    }
    let file = std::fs::read(&path).unwrap_or_default();
    assert!(
        file == text.as_bytes(),
        "{HELP_FILE} differs from `{PROGRAM} -h`; rebuild it with \
         `PDFE_DOCS_BLESS=1 cargo test -p ifpdf --test docs`"
    );
}

/// An example command: the line in the file and the arguments after the program name.
#[derive(Debug, PartialEq)]
struct Example {
    line: usize,
    args: Vec<String>,
}

/// The `ifpdf` commands of the ` ```sh ` blocks of the text `name`; errors are `<name>:<line>: …`.
fn examples(name: &str, text: &str) -> Result<Vec<Example>, Vec<String>> {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    // `Some(true)` — inside ` ```sh `, `Some(false)` — inside another block.
    let mut block: Option<bool> = None;
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let trimmed = raw.trim();
        if let Some(info) = trimmed.strip_prefix("```") {
            block = match block {
                Some(_) if info.trim().is_empty() => None,
                Some(_) => {
                    errors.push(format!("{name}:{line}: fence inside a code block"));
                    block
                }
                None => Some(info.trim() == "sh"),
            };
            continue;
        }
        match block {
            None => {}
            Some(false) => {
                // The first word, as in a ```sh block: `ifpdf-model = …` is a crate.
                if trimmed.split_whitespace().next() == Some(PROGRAM) {
                    errors.push(format!(
                        "{name}:{line}: `{PROGRAM}` outside a ```sh block is not executed"
                    ));
                }
            }
            Some(true) => {
                if trimmed.is_empty()
                    || trimmed.starts_with('#')
                    || SKIPPED.iter().any(|s| trimmed.starts_with(s))
                {
                    continue;
                }
                let mut words = trimmed.split_whitespace();
                if words.next() != Some(PROGRAM) {
                    errors.push(format!(
                        "{name}:{line}: a ```sh line is a comment, `cargo …`, `git clone …`, \
                         `cd …` or `{PROGRAM} …`"
                    ));
                } else if trimmed.contains(['"', '\'', '`', '\\', '|', '>', '<', ';', '&', '$']) {
                    errors.push(format!(
                        "{name}:{line}: quotes and shell syntax are not allowed in examples"
                    ));
                } else {
                    let args: Vec<String> = words.map(str::to_owned).collect();
                    if args.iter().any(|a| above_max_ppi(a)) {
                        errors.push(format!(
                            "{name}:{line}: resolution above {MAX_PPI} ppi in an example"
                        ));
                    } else {
                        out.push(Example { line, args });
                    }
                }
            }
        }
    }
    if block.is_some() {
        errors.push(format!("{name}: code block is not closed"));
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// `-r<N>` or `-r<X>x<Y>` with a number above [`MAX_PPI`]; other arguments — no.
fn above_max_ppi(arg: &str) -> bool {
    arg.strip_prefix("-r").is_some_and(|value| {
        value
            .split('x')
            .filter_map(|n| n.parse::<f64>().ok())
            .any(|n| n > MAX_PPI)
    })
}

/// The example files: `README.md` and `docs/guide/*.md`, by name.
fn documents() -> Vec<String> {
    let mut names = vec!["README.md".to_owned()];
    let guide = root().join("docs/guide");
    let mut more: Vec<String> = std::fs::read_dir(&guide)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| n.ends_with(".md"))
                .map(|n| format!("docs/guide/{n}"))
                .collect()
        })
        .unwrap_or_default();
    more.sort();
    names.extend(more);
    names
}

/// The command output on disk: `-o X` or `-sOutputFile=X`; `%d` — page 1; `-` — skipped.
fn output(args: &[String]) -> Option<String> {
    let mut found = None;
    for (i, arg) in args.iter().enumerate() {
        if arg == "-o" {
            found = args.get(i + 1).cloned();
        } else if let Some(value) = arg.strip_prefix("-sOutputFile=") {
            found = Some(value.to_owned());
        }
    }
    found
        .filter(|name| name != "-")
        .map(|name| name.replace("%d", "1"))
}

/// A directory snapshot: file name → bytes. D4 compares only top-level files:
/// a subdirectory (an example with the output `out/p%d.tif`) is an error with its name, not a skip.
fn snapshot(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(dir).expect("example folder") {
        let path = entry.expect("write the catalog").path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            return Err(format!(
                "directory {name}: examples write only to the example folder"
            ));
        }
        if path.is_file() {
            out.insert(name, std::fs::read(&path).expect("example file"));
        }
    }
    Ok(out)
}

/// D4: how the second run differs from the first — `stdout` or a file name; `None` — not at all.
fn differs(
    first: &BTreeMap<String, Vec<u8>>,
    second: &BTreeMap<String, Vec<u8>>,
    first_out: &[u8],
    second_out: &[u8],
) -> Option<String> {
    if first_out != second_out {
        return Some("stdout".to_owned());
    }
    let names: BTreeSet<&String> = first.keys().chain(second.keys()).collect();
    names
        .into_iter()
        .find(|name| first.get(*name) != second.get(*name))
        .map(|name| format!("file {name}"))
}

/// D2, D4: every command is executed in its own document directory, where `input.pdf` is
/// a page with a spot ink, twice: the files that the first run created or changed
/// are deleted, and the second run must give the same files and the same stdout.
#[test]
fn examples_run() {
    let mut count = 0;
    for name in documents() {
        let text = std::fs::read_to_string(root().join(&name)).expect("document");
        let list = examples(&name, &text).unwrap_or_else(|e| panic!("{}", e.join("\n")));
        if list.is_empty() {
            continue;
        }
        let work = dir(&format!("docs-{}", name.replace('/', "-")));
        std::fs::write(work.join("input.pdf"), spot_pdf()).expect("input");
        for example in list {
            let args: Vec<&str> = example.args.iter().map(String::as_str).collect();
            let place = format!("{name}:{}: {PROGRAM} {}", example.line, args.join(" "));
            let snap = |work: &Path| snapshot(work).unwrap_or_else(|e| panic!("{place}: {e}"));
            let before = snap(&work);
            let run = call(&bin(), &args, &work);
            assert!(
                run.status.success(),
                "{place}: exit {:?}\n{}",
                run.status.code(),
                String::from_utf8_lossy(&run.stderr)
            );
            if let Some(file) = output(&example.args) {
                assert!(work.join(&file).is_file(), "{place}: no {file}");
            }
            if args.first() == Some(&"info") {
                serde_json::from_slice::<serde_json::Value>(&run.stdout)
                    .unwrap_or_else(|e| panic!("{place}: not JSON: {e}"));
            }
            let first = snap(&work);
            for (file, bytes) in &first {
                if before.get(file) != Some(bytes) {
                    std::fs::remove_file(work.join(file)).expect("delete the output");
                }
            }
            let again = call(&bin(), &args, &work);
            assert!(
                again.status.success(),
                "{place}: second run: exit {:?}",
                again.status.code()
            );
            let second = snap(&work);
            if let Some(what) = differs(&first, &second, &run.stdout, &again.stdout) {
                panic!("{place}: the second run differs from the first: {what}");
            }
            count += 1;
        }
    }
    println!("executed examples: {count}");
    assert!(count > 0, "no examples executed");
}

/// D3: block lines outside the rules are errors with file and line.
#[test]
fn example_rules() {
    let good = "text\n```sh\n# comment\n\ngit clone https://x/y.git\ncd y\n\
                cargo install --path crates/ifpdf\nifpdf -h\n```\n\
                ```text\nnot run\n```\n";
    assert_eq!(
        examples("a.md", good),
        Ok(vec![Example {
            line: 8,
            args: vec!["-h".to_owned()],
        }])
    );
    let cases = [
        ("```sh\nls -l\n```\n", "a.md:2: a ```sh line"),
        ("```sh\nifpdf info \"a b.pdf\"\n```\n", "a.md:2: quotes"),
        ("```sh\nifpdf -h | less\n```\n", "a.md:2: quotes"),
        ("```bash\nifpdf -h\n```\n", "a.md:2: `ifpdf` outside"),
        ("```\nifpdf -h\n```\n", "a.md:2: `ifpdf` outside"),
        ("```sh\nifpdf -h\n", "a.md: code block is not closed"),
        (
            "```sh\nifpdf -sDEVICE=tiffsep -r300 -o p%d.tif input.pdf\n```\n",
            "a.md:2: resolution above 150 ppi",
        ),
        (
            "```sh\nifpdf -sDEVICE=tiffsep -r72x151 -o p%d.tif input.pdf\n```\n",
            "a.md:2: resolution above 150 ppi",
        ),
    ];
    for (text, part) in cases {
        let errors = examples("a.md", text).expect_err(text);
        assert!(
            errors.iter().any(|e| e.starts_with(part)),
            "{part}: {errors:?}"
        );
    }
    assert_eq!(
        output(&["-o".into(), "p%d.tif".into()]),
        Some("p1.tif".into())
    );
    assert_eq!(output(&["-sOutputFile=-".into()]), None);
    let edge = "```sh\nifpdf -sDEVICE=tiffsep -r150x72 -o p%d.tif input.pdf\n```\n";
    assert_eq!(examples("a.md", edge).map(|e| e.len()), Ok(1));
    // A crate key outside a ```sh block is not the program: its first word is not `ifpdf`.
    let crate_key = "```toml\nifpdf-model = { git = \"x\" }\n```\n";
    assert_eq!(examples("a.md", crate_key), Ok(vec![]));
}

/// Catalog codes (the first column of the tables) and namespaces (the `## ` headings).
fn catalog() -> (BTreeSet<String>, BTreeSet<String>) {
    let text = std::fs::read_to_string(root().join(CODES_FILE)).expect("code catalog");
    let mut codes = BTreeSet::new();
    let mut spaces = BTreeSet::new();
    for line in text.lines() {
        let quoted = |rest: &str| rest.split('`').nth(1).map(str::to_owned);
        if let Some(rest) = line.strip_prefix("## `") {
            spaces.extend(quoted(&format!("`{rest}")));
        } else if let Some(rest) = line.strip_prefix("| `") {
            codes.extend(quoted(&format!("`{rest}")));
        }
    }
    (codes, spaces)
}

/// Texts in backticks of lines outside fenced blocks: (line, text).
fn spans(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut fenced = false;
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced {
            out.extend(line.split('`').skip(1).step_by(2).map(|s| (index + 1, s)));
        }
    }
    out
}

/// D6: errors `<name>:<line>: …` for page codes that are not in the catalog.
fn unknown_codes(
    name: &str,
    text: &str,
    codes: &BTreeSet<String>,
    spaces: &BTreeSet<String>,
) -> Vec<String> {
    let mut errors = Vec::new();
    for (line, span) in spans(text) {
        let parts: Vec<&str> = span.split('.').collect();
        let looks_like_code = parts.len() > 1
            && spaces.contains(parts[0])
            && parts[1..].iter().all(|p| {
                !p.is_empty()
                    && p.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            })
            && !EXTENSIONS.contains(parts.last().unwrap());
        if looks_like_code && !codes.contains(span) {
            errors.push(format!("{name}:{line}: `{span}` is not in {CODES_FILE}"));
        }
    }
    errors
}

/// D7: errors `<name>:<line>: …` for task IDs (`S<number>-<number>`), internal paths and a
/// research description cited as `research/<number>`.
fn internal_refs(name: &str, text: &str) -> Vec<String> {
    let mut errors = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let bytes = line.as_bytes();
        let task = (0..bytes.len()).find_map(|i| {
            let digits = |from: usize| {
                bytes[from..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count()
            };
            let a = if bytes[i] == b'S' { digits(i + 1) } else { 0 };
            let dash = i + 1 + a;
            (a > 0 && bytes.get(dash) == Some(&b'-') && digits(dash + 1) > 0)
                .then(|| line[i..dash + 1 + digits(dash + 1)].to_owned())
        });
        let found = task
            .or_else(|| {
                INTERNAL
                    .iter()
                    .find(|s| line.contains(*s))
                    .map(|s| (*s).to_owned())
            })
            .or_else(|| {
                line.match_indices("research/")
                    .find(|(at, _)| bytes.get(at + 9).is_some_and(u8::is_ascii_digit))
                    .map(|_| "research/<number>".to_owned())
            });
        if let Some(found) = found {
            errors.push(format!(
                "{name}:{}: internal reference `{found}`",
                index + 1
            ));
        }
    }
    errors
}

/// D5: the device names of the ` available:` help line, without `*`.
fn available_devices(help: &str) -> BTreeSet<String> {
    help.lines()
        .find_map(|l| l.strip_prefix("  available:"))
        .map(|rest| {
            rest.split_whitespace()
                .map(|d| d.trim_end_matches('*').to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// D5: errors `<name>…` — devices `devices` without a `###` heading with their name in backticks
/// and names in backticks of `###` headings (outside blocks) that are not in `devices`.
fn device_headings(name: &str, text: &str, devices: &BTreeSet<String>) -> Vec<String> {
    let mut found = BTreeMap::new();
    let mut fenced = false;
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if let Some(rest) = line.strip_prefix("### ").filter(|_| !fenced) {
            for span in rest.split('`').skip(1).step_by(2) {
                found.entry(span.to_owned()).or_insert(index + 1);
            }
        }
    }
    let missing: Vec<&str> = devices
        .iter()
        .filter(|d| !found.contains_key(*d))
        .map(String::as_str)
        .collect();
    let mut errors = Vec::new();
    if !missing.is_empty() {
        errors.push(format!(
            "{name}: no `###` heading names the devices {} of `available:` in {HELP_FILE}",
            missing.join(" ")
        ));
    }
    for (span, line) in found.iter().filter(|(s, _)| !devices.contains(*s)) {
        errors.push(format!(
            "{name}:{line}: `{span}` in a `###` heading is not a device of `available:` in {HELP_FILE}"
        ));
    }
    errors
}

/// D5 on `docs/guide/output.md` against `docs/guide/cli-help.txt`.
#[test]
fn output_device_headings() {
    let help = std::fs::read_to_string(root().join(HELP_FILE)).expect("help");
    let devices = available_devices(&help);
    assert!(!devices.is_empty(), "{HELP_FILE}: no `available:` line");
    let text = std::fs::read_to_string(root().join(OUTPUT_FILE)).expect("output page");
    let errors = device_headings(OUTPUT_FILE, &text, &devices);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// D6, D7 on `README.md` and `docs/guide/*.md` (D6 — except the catalog itself).
#[test]
fn pages_codes_and_internal_refs() {
    let (codes, spaces) = catalog();
    assert!(
        !codes.is_empty() && !spaces.is_empty(),
        "{CODES_FILE}: no codes"
    );
    let mut errors = Vec::new();
    for name in documents() {
        let text = std::fs::read_to_string(root().join(&name)).expect("document");
        if name != CODES_FILE {
            errors.extend(unknown_codes(&name, &text, &codes, &spaces));
        }
        errors.extend(internal_refs(&name, &text));
    }
    // The published `info` schema: its descriptions are doc comments; internal references only.
    let text = std::fs::read_to_string(root().join(SCHEMA_FILE)).expect("the info schema");
    errors.extend(internal_refs(SCHEMA_FILE, &text));
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// The cases D4, D5, D6, D7.
#[test]
fn page_rule_cases() {
    let one = BTreeMap::from([("a.tif".to_owned(), vec![1u8])]);
    let other = BTreeMap::from([("a.tif".to_owned(), vec![2u8])]);
    assert_eq!(differs(&one, &one, b"x", b"x"), None);
    assert_eq!(differs(&one, &one, b"x", b"y"), Some("stdout".into()));
    assert_eq!(differs(&one, &other, b"", b""), Some("file a.tif".into()));
    assert_eq!(
        differs(&one, &BTreeMap::new(), b"", b""),
        Some("file a.tif".into())
    );
    let work = dir("docs-snapshot-subdir");
    std::fs::write(work.join("a.tif"), [1u8]).expect("file");
    assert_eq!(snapshot(&work), Ok(one.clone()));
    std::fs::create_dir(work.join("out")).expect("subdirectory");
    let error = snapshot(&work).unwrap_err();
    assert!(error.starts_with("directory out:"), "{error}");

    let codes = BTreeSet::from([
        "device.unsupported".to_owned(),
        "pdfx.oi.condition".to_owned(),
    ]);
    let spaces = BTreeSet::from(["device".to_owned(), "pdfx".to_owned(), "input".to_owned()]);
    let page = "`device.unsupported` `pdfx.oi.condition` `input.pdf` `-sDEVICE=x`\n\
                `device.no_such_code`\n```text\n`device.in_block`\n```\n`pdfx.oi.nope` `x.y`\n";
    assert_eq!(
        unknown_codes("a.md", page, &codes, &spaces),
        vec![
            "a.md:2: `device.no_such_code` is not in docs/guide/codes.md".to_owned(),
            "a.md:6: `pdfx.oi.nope` is not in docs/guide/codes.md".to_owned(),
        ]
    );

    let help = "Devices:\n  available: nullpage inkcov ink_cov png16m*\n  not supported: bbox\n";
    let devices = available_devices(help);
    assert_eq!(
        devices.iter().map(String::as_str).collect::<Vec<_>>(),
        ["ink_cov", "inkcov", "nullpage", "png16m"]
    );
    let page = "## Devices\n### `nullpage`\n### `inkcov` and `ink_cov`\n```text\n### `png16m`\n```\n\
                ### `bbox`\nSee `png16m`.\n";
    assert_eq!(
        device_headings("a.md", page, &devices),
        vec![
            format!(
                "a.md: no `###` heading names the devices png16m of `available:` in {HELP_FILE}"
            ),
            format!(
                "a.md:7: `bbox` in a `###` heading is not a device of `available:` in {HELP_FILE}"
            ),
        ]
    );

    // D8: a wrong default, a missing row, an empty Meaning cell.
    let want = vec![LimitsSection {
        path: "a::Limits".to_owned(),
        paragraph: String::new(),
        rows: vec![
            ("x".to_owned(), "1024 (2^10)".to_owned(), String::new()),
            ("y".to_owned(), "none".to_owned(), String::new()),
        ],
        after: String::new(),
    }];
    let block = |rows: &str| {
        format!(
            "\n## `a::Limits`\n\nTaken by a.\n\n| Field | Default | Meaning |\n|---|---|---|\n{rows}"
        )
    };
    let good = "| `x` | 1024 (2^10) | bytes |\n| `y` | none | items |\n";
    assert_eq!(
        limits_errors(&limits_parse(&block(good)), &want),
        Vec::<String>::new()
    );
    assert_eq!(
        limits_errors(
            &limits_parse(&block("| `x` | 1000 | bytes |\n| `y` | none | items |\n")),
            &want
        ),
        ["`a::Limits` `x`: default `1000` on the page, `1024 (2^10)` in code"]
    );
    assert_eq!(
        limits_errors(
            &limits_parse(&block("| `x` | 1024 (2^10) | bytes |\n")),
            &want
        ),
        ["`a::Limits`: missing row `y`"]
    );
    assert_eq!(
        limits_errors(
            &limits_parse(&block("| `x` | 1024 (2^10) |  |\n| `y` | none | items |\n")),
            &want
        ),
        ["`a::Limits` `x`: empty Meaning cell"]
    );

    let page = "ISO 32000-2 and PDF/X-4\nsee S1-48\nin docs/tasks/x\nPLAN.md\nplan.md\nS-1 S1- 1-2\n(research/27 §8.3)\nresearch/x\n";
    assert_eq!(
        internal_refs("a.md", page),
        vec![
            "a.md:2: internal reference `S1-48`".to_owned(),
            "a.md:3: internal reference `docs/tasks/`".to_owned(),
            "a.md:4: internal reference `PLAN.md`".to_owned(),
            "a.md:7: internal reference `research/<number>`".to_owned(),
        ]
    );
}

// ---- D8: the limits page ----------------------------------------------------------------

/// The limits page; its generated block lies between [`LIMITS_BEGIN`] and [`LIMITS_END`].
const LIMITS_FILE: &str = "docs/guide/limits.md";
const LIMITS_BEGIN: &str = "<!-- limits: begin -->";
const LIMITS_END: &str = "<!-- limits: end -->";
/// Directories and files under `src/` the type scan skips (as Yaz does).
const LIMITS_SKIPPED_DIRS: [&str; 4] = ["tests", "testing", "examples", "benches"];
const LIMITS_SKIPPED_FILES: [&str; 2] = ["tests.rs", "testing.rs"];

/// The `Debug` text of a type's `Default`.
type DebugText = fn() -> String;

/// The types of the page: path, source file, `Debug` of `Default`; sorted by path.
/// `ifpdf_flatten::Limits` has no `Default`: its values are those of `for_ppi` at up to 600 ppi,
/// where they do not depend on the resolution.
const LIMITS: [(&str, &str, DebugText); 28] = [
    (
        "ifpdf_color::Limits",
        "crates/ifpdf-color/src/lib.rs",
        || format!("{:?}", ifpdf_color::Limits::default()),
    ),
    (
        "ifpdf_content::Limits",
        "crates/ifpdf-content/src/lib.rs",
        || format!("{:?}", ifpdf_content::Limits::default()),
    ),
    (
        "ifpdf_downsample::Limits",
        "crates/ifpdf-downsample/src/lib.rs",
        || format!("{:?}", ifpdf_downsample::Limits::default()),
    ),
    (
        "ifpdf_flatten::Limits",
        "crates/ifpdf-flatten/src/lib.rs",
        || format!("{:?}", ifpdf_flatten::Limits::for_ppi(600)),
    ),
    ("ifpdf_font::Limits", "crates/ifpdf-font/src/lib.rs", || {
        format!("{:?}", ifpdf_font::Limits::default())
    }),
    (
        "ifpdf_font::embed::Limits",
        "crates/ifpdf-font/src/embed/mod.rs",
        || format!("{:?}", ifpdf_font::embed::Limits::default()),
    ),
    (
        "ifpdf_freetype::Limits",
        "crates/ifpdf-freetype/src/lib.rs",
        || format!("{:?}", ifpdf_freetype::Limits::default()),
    ),
    (
        "ifpdf_geometry::Limits",
        "crates/ifpdf-geometry/src/lib.rs",
        || format!("{:?}", ifpdf_geometry::Limits::default()),
    ),
    (
        "ifpdf_geometry::MarkedLimits",
        "crates/ifpdf-geometry/src/lib.rs",
        || format!("{:?}", ifpdf_geometry::MarkedLimits::default()),
    ),
    (
        "ifpdf_geometry::TreeLimits",
        "crates/ifpdf-geometry/src/lib.rs",
        || format!("{:?}", ifpdf_geometry::TreeLimits::default()),
    ),
    ("ifpdf_icc::Limits", "crates/ifpdf-icc/src/lib.rs", || {
        format!("{:?}", ifpdf_icc::Limits::default())
    }),
    (
        "ifpdf_image::Limits",
        "crates/ifpdf-image/src/lib.rs",
        || format!("{:?}", ifpdf_image::Limits::default()),
    ),
    ("ifpdf_info::Limits", "crates/ifpdf-info/src/lib.rs", || {
        format!("{:?}", ifpdf_info::Limits::default())
    }),
    ("ifpdf_inks::Limits", "crates/ifpdf-inks/src/lib.rs", || {
        format!("{:?}", ifpdf_inks::Limits::default())
    }),
    ("ifpdf_jpeg::Limits", "crates/ifpdf-jpeg/src/lib.rs", || {
        format!("{:?}", ifpdf_jpeg::Limits::default())
    }),
    ("ifpdf_jpx::Limits", "crates/ifpdf-jpx/src/lib.rs", || {
        format!("{:?}", ifpdf_jpx::Limits::default())
    }),
    (
        "ifpdf_model::Limits",
        "crates/ifpdf-cos/src/error.rs",
        || format!("{:?}", ifpdf_model::Limits::default()),
    ),
    (
        "ifpdf_pdfx::output_intents::IntentLimits",
        "crates/ifpdf-pdfx/src/output_intents.rs",
        || format!("{:?}", ifpdf_pdfx::output_intents::IntentLimits::default()),
    ),
    (
        "ifpdf_raster::Limits",
        "crates/ifpdf-raster/src/limits.rs",
        || format!("{:?}", ifpdf_raster::Limits::default()),
    ),
    (
        "ifpdf_raster::stroke::StrokeLimits",
        "crates/ifpdf-raster/src/stroke/mod.rs",
        || format!("{:?}", ifpdf_raster::stroke::StrokeLimits::default()),
    ),
    (
        "ifpdf_render::ColorLimits",
        "crates/ifpdf-render/src/lib.rs",
        || format!("{:?}", ifpdf_render::ColorLimits::default()),
    ),
    (
        "ifpdf_render::FontLimits",
        "crates/ifpdf-render/src/lib.rs",
        || format!("{:?}", ifpdf_render::FontLimits::default()),
    ),
    (
        "ifpdf_render::Limits",
        "crates/ifpdf-render/src/lib.rs",
        || format!("{:?}", ifpdf_render::Limits::default()),
    ),
    (
        "ifpdf_render::SetLimits",
        "crates/ifpdf-render/src/lib.rs",
        || format!("{:?}", ifpdf_render::SetLimits::default()),
    ),
    (
        "ifpdf_separate::Limits",
        "crates/ifpdf-separate/src/lib.rs",
        || format!("{:?}", ifpdf_separate::Limits::default()),
    ),
    ("ifpdf_text::Limits", "crates/ifpdf-text/src/lib.rs", || {
        format!("{:?}", ifpdf_text::Limits::default())
    }),
    (
        "ifpdf_text_paths::Limits",
        "crates/ifpdf-text-paths/src/lib.rs",
        || format!("{:?}", ifpdf_text_paths::Limits::default()),
    ),
    (
        "ifpdf_transform::Limits",
        "crates/ifpdf-transform/src/run.rs",
        || format!("{:?}", ifpdf_transform::Limits::default()),
    ),
];

/// A value of a `Debug` text: a struct keeps its text, to compare it with a listed default.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Struct(Vec<(String, Value)>, String),
    Some(Box<Value>),
    None,
    Atom(String),
}

/// A small parser of `Debug` texts: structs, `Some`, `None`, arrays, numbers, booleans.
struct Parser<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn blanks(&mut self) {
        self.at = self.text.len() - self.rest().trim_start().len();
    }

    fn eat(&mut self, s: &str) -> bool {
        self.blanks();
        let ok = self.rest().starts_with(s);
        if ok {
            self.at += s.len();
        }
        ok
    }

    fn value(&mut self) -> Result<Value, String> {
        self.blanks();
        let start = self.at;
        if self.eat("None") {
            return Ok(Value::None);
        }
        if self.eat("Some(") {
            let inner = self.value()?;
            if !self.eat(")") {
                return Err(format!("`)` expected at {}", self.at));
            }
            return Ok(Value::Some(Box::new(inner)));
        }
        let name = self
            .rest()
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(self.rest().len());
        if name > 0 && self.rest()[name..].starts_with(" {") {
            self.at += name;
            self.eat("{");
            let mut fields = Vec::new();
            while !self.eat("}") {
                self.blanks();
                let key_end = self
                    .rest()
                    .find(':')
                    .ok_or_else(|| format!("`:` expected at {}", self.at))?;
                let key = self.rest()[..key_end].trim().to_owned();
                self.at += key_end + 1;
                fields.push((key, self.value()?));
                self.eat(",");
            }
            return Ok(Value::Struct(fields, self.text[start..self.at].to_owned()));
        }
        // An atom: up to `,`, `}` or `)` at depth 0; arrays and strings inside.
        let mut depth = 0i32;
        let mut quoted = false;
        let mut end = self.rest().len();
        for (i, c) in self.rest().char_indices() {
            match c {
                '"' => quoted = !quoted,
                '[' | '(' | '{' if !quoted => depth += 1,
                ']' | ')' | '}' if !quoted && depth > 0 => depth -= 1,
                ',' | '}' | ')' if !quoted && depth == 0 => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        let atom = self.rest()[..end].trim().to_owned();
        self.at += end;
        Ok(Value::Atom(atom))
    }
}

fn parse_debug(text: &str) -> Result<Value, String> {
    let mut parser = Parser { text, at: 0 };
    let value = parser.value()?;
    parser.blanks();
    if parser.at != text.len() {
        return Err(format!("trailing text at {} of `{text}`", parser.at));
    }
    Ok(value)
}

/// The Default cell of a leaf.
fn default_cell(value: &Value) -> String {
    match value {
        Value::None => "none".to_owned(),
        Value::Some(inner) => default_cell(inner),
        Value::Struct(_, text) => text.clone(),
        Value::Atom(atom) => match atom.parse::<u128>() {
            Ok(n) if n >= 1 << 10 && n.is_power_of_two() => {
                format!("{n} (2^{})", n.trailing_zeros())
            }
            Ok(n) => n.to_string(),
            Err(_) => atom.clone(),
        },
    }
}

/// One section of the page.
#[derive(Debug, Clone, PartialEq, Default)]
struct LimitsSection {
    path: String,
    /// The text between the heading and the table.
    paragraph: String,
    /// (field, default, meaning)
    rows: Vec<(String, String, String)>,
    /// The text below the table.
    after: String,
}

/// Rows of the fields `fields`, dotted under `prefix`.
fn limits_rows(
    prefix: &str,
    fields: &[(String, Value)],
    listed: &[(&str, String)],
    out: &mut Vec<(String, String, String)>,
) {
    for (name, value) in fields {
        let field = format!("{prefix}{name}");
        match value {
            Value::Struct(inner, text) => {
                if let Some((path, _)) = listed.iter().find(|(_, t)| t == text) {
                    out.push((field, format!("defaults of `{path}`"), String::new()));
                } else {
                    limits_rows(&format!("{field}."), inner, listed, out);
                }
            }
            leaf => out.push((field, default_cell(leaf), String::new())),
        }
    }
}

/// The sections code gives: paths, fields and defaults; paragraphs and meanings empty.
fn limits_expected() -> Result<Vec<LimitsSection>, String> {
    let listed: Vec<(&str, String)> = LIMITS.iter().map(|(p, _, f)| (*p, f())).collect();
    let mut out = Vec::new();
    for (path, text) in &listed {
        let Value::Struct(fields, _) = parse_debug(text)? else {
            return Err(format!(
                "{path}: `Debug` of `Default` is not a struct: {text}"
            ));
        };
        let mut section = LimitsSection {
            path: (*path).to_owned(),
            ..Default::default()
        };
        limits_rows("", &fields, &listed, &mut section.rows);
        out.push(section);
    }
    Ok(out)
}

/// The sections of a generated block; the text on each side of a table keeps its blank lines.
fn limits_parse(block: &str) -> Vec<LimitsSection> {
    let mut out: Vec<LimitsSection> = Vec::new();
    let mut below = false;
    for line in block.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            below = false;
            out.push(LimitsSection {
                path: rest.trim().trim_matches('`').to_owned(),
                ..Default::default()
            });
            continue;
        }
        let Some(section) = out.last_mut() else {
            continue;
        };
        below |= line.starts_with('|');
        if let Some(row) = line.strip_prefix("| ") {
            let cells: Vec<&str> = row
                .trim_end_matches('|')
                .split(" | ")
                .map(str::trim)
                .collect();
            if cells
                .first()
                .is_some_and(|c| *c == "Field" || c.starts_with("---"))
                || line.starts_with("|---")
            {
                continue;
            }
            let cell = |i: usize| cells.get(i).copied().unwrap_or("").to_owned();
            section
                .rows
                .push((cell(0).trim_matches('`').to_owned(), cell(1), cell(2)));
        } else if !line.starts_with('|') {
            let text = if below {
                &mut section.after
            } else {
                &mut section.paragraph
            };
            text.push_str(line);
            text.push('\n');
        }
    }
    for section in &mut out {
        section.paragraph = section.paragraph.trim().to_owned();
        section.after = section.after.trim().to_owned();
    }
    out
}

/// The block text of `expected`, with the texts around the tables and the meanings kept from
/// `page`.
fn limits_render(expected: &[LimitsSection], page: &[LimitsSection]) -> String {
    let mut out = String::new();
    for section in expected {
        let old = page.iter().find(|s| s.path == section.path);
        out += &format!("\n## `{}`\n\n", section.path);
        if let Some(old) = old.filter(|o| !o.paragraph.is_empty()) {
            out += &format!("{}\n\n", old.paragraph);
        }
        out += "| Field | Default | Meaning |\n|---|---|---|\n";
        for (field, default, _) in &section.rows {
            let meaning = old
                .and_then(|o| o.rows.iter().find(|r| &r.0 == field))
                .map_or("", |r| r.2.as_str());
            out += &format!("| `{field}` | {default} | {meaning} |\n");
        }
        if let Some(old) = old.filter(|o| !o.after.is_empty()) {
            out += &format!("\n{}\n", old.after);
        }
    }
    out + "\n"
}

/// Errors of the page sections `page` against `expected`.
fn limits_errors(page: &[LimitsSection], expected: &[LimitsSection]) -> Vec<String> {
    let mut out = Vec::new();
    let paths = |s: &[LimitsSection]| s.iter().map(|x| x.path.clone()).collect::<Vec<_>>();
    order_errors("section", "", &paths(page), &paths(expected), &mut out);
    for want in expected {
        let Some(got) = page.iter().find(|s| s.path == want.path) else {
            continue;
        };
        if got.paragraph.trim().is_empty() {
            out.push(format!("`{}`: empty section paragraph", want.path));
        }
        let fields = |s: &LimitsSection| s.rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>();
        order_errors("row", &want.path, &fields(got), &fields(want), &mut out);
        for (field, default, _) in &want.rows {
            let Some(row) = got.rows.iter().find(|r| &r.0 == field) else {
                continue;
            };
            if &row.1 != default {
                out.push(format!(
                    "`{}` `{field}`: default `{}` on the page, `{default}` in code",
                    want.path, row.1
                ));
            }
            if row.2.trim().is_empty() {
                out.push(format!("`{}` `{field}`: empty Meaning cell", want.path));
            }
        }
    }
    out
}

/// Missing, extra and misplaced names of `got` against `want`.
fn order_errors(what: &str, place: &str, got: &[String], want: &[String], out: &mut Vec<String>) {
    let at = if place.is_empty() {
        String::new()
    } else {
        format!("`{place}`: ")
    };
    for name in want.iter().filter(|n| !got.contains(n)) {
        out.push(format!("{at}missing {what} `{name}`"));
    }
    for name in got.iter().filter(|n| !want.contains(n)) {
        out.push(format!("{at}extra {what} `{name}`"));
    }
    let common = |a: &[String], b: &[String]| {
        a.iter()
            .filter(|n| b.contains(n))
            .cloned()
            .collect::<Vec<_>>()
    };
    if common(got, want) != common(want, got) {
        out.push(format!("{at}misplaced {what}s: the order is that of code"));
    }
}

/// `pub struct …Limits` of `src/**/*.rs` of `crates/ifpdf` and `crates/ifpdf-*` without the
/// skipped places: (file, type).
fn limits_scan() -> BTreeSet<(String, String)> {
    fn walk(dir: &Path, rel: &str, out: &mut BTreeSet<(String, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let rel = format!("{rel}/{name}");
            if path.is_dir() {
                if !LIMITS_SKIPPED_DIRS.contains(&name.as_str()) {
                    walk(&path, &rel, out);
                }
            } else if name.ends_with(".rs") && !LIMITS_SKIPPED_FILES.contains(&name.as_str()) {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                for line in text.lines() {
                    let Some(rest) = line.trim_start().strip_prefix("pub struct ") else {
                        continue;
                    };
                    let ty: String = rest
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if ty.ends_with("Limits") {
                        out.insert((rel.clone(), ty));
                    }
                }
            }
        }
    }
    let mut out = BTreeSet::new();
    let crates = root().join("crates");
    for entry in std::fs::read_dir(&crates).expect("crates/").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "ifpdf" || name.starts_with("ifpdf-") {
            walk(
                &entry.path().join("src"),
                &format!("crates/{name}/src"),
                &mut out,
            );
        }
    }
    out
}

/// D8: the limits page lists every `Limits` type with its fields and defaults from code;
/// with `PDFE_DOCS_BLESS=1` the block is rewritten first (meanings and paragraphs kept). A page
/// without other errors is what the rewriting gives, so a blessing moves no text.
#[test]
fn limits_page() {
    let mut errors = Vec::new();
    let table: BTreeSet<(String, String)> = LIMITS
        .iter()
        .map(|(path, file, _)| {
            (
                (*file).to_owned(),
                path.rsplit("::").next().unwrap().to_owned(),
            )
        })
        .collect();
    for (file, ty) in limits_scan().difference(&table) {
        errors.push(format!("{file}: `{ty}` has no row in LIMITS of this test"));
    }
    for (file, ty) in table.difference(&limits_scan()) {
        errors.push(format!("LIMITS: `{ty}` is not a `pub struct` of {file}"));
    }
    let expected = limits_expected().expect("Debug texts");
    let path = root().join(LIMITS_FILE);
    let mut text = std::fs::read_to_string(&path).expect(LIMITS_FILE);
    let (Some(begin), Some(end)) = (text.find(LIMITS_BEGIN), text.find(LIMITS_END)) else {
        panic!("{LIMITS_FILE}: no {LIMITS_BEGIN} … {LIMITS_END}");
    };
    let from = begin + LIMITS_BEGIN.len();
    if std::env::var_os("PDFE_DOCS_BLESS").is_some_and(|v| v == "1") {
        let block = limits_render(&expected, &limits_parse(&text[from..end]));
        text.replace_range(from..end, &block);
        std::fs::write(&path, &text).expect(LIMITS_FILE);
    }
    let end = text.find(LIMITS_END).expect(LIMITS_END);
    let page = limits_parse(&text[from..end]);
    errors.extend(limits_errors(&page, &expected));
    if errors.is_empty() && limits_render(&expected, &page) != text[from..end] {
        errors.push("a blessing would change the layout of the block".to_owned());
    }
    assert!(
        errors.is_empty(),
        "{LIMITS_FILE}:\n{}\n(fields and defaults: `PDFE_DOCS_BLESS=1 cargo test -p ifpdf \
         --test docs limits_page`; meanings and paragraphs are written by hand)",
        errors.join("\n")
    );
}
