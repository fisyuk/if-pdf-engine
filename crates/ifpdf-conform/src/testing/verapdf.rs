//! veraPDF wrapper for tests.
//!
//!
//! veraPDF is an external comparison program (decision 2026-12-03), not part of the engine's
//! dependencies. The script is from `PDFE_VERAPDF`, Java comes from the environment. The build is
//! pinned by the manifest `verapdf-manifest.txt`; a change — only by the maintainer's decision. The
//! verdict — only from the XML of the report.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

/// Variable with the absolute path of the veraPDF script.
pub const VAR: &str = "PDFE_VERAPDF";
/// `1` — the absence of veraPDF is not a skip but a panic (CI and the full run of a landing).
pub const REQUIRED_VAR: &str = "PDFE_VERAPDF_REQUIRED";
/// Manifest of the pinned build: `version`, `archive`, jar hashes relative to the script's folder.
pub const MANIFEST: &str = include_str!("verapdf-manifest.txt");

/// Validation profile — the value of `--flavour`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Flavour {
    A1b,
    A2b,
    A3b,
    A1a,
    A2a,
    A2u,
    A3a,
    A3u,
}

impl Flavour {
    pub fn arg(self) -> &'static str {
        match self {
            Flavour::A1b => "1b",
            Flavour::A2b => "2b",
            Flavour::A3b => "3b",
            Flavour::A1a => "1a",
            Flavour::A2a => "2a",
            Flavour::A2u => "2u",
            Flavour::A3a => "3a",
            Flavour::A3u => "3u",
        }
    }
}

/// A veraPDF report rule: clause, test number, status. The order of `<rule>` in the report does not
/// matter.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Rule {
    pub clause: String,
    pub test: String,
    pub status: String,
}

/// Result per file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// File parsed: `isCompliant` and the report's rules (by default — only violated ones).
    Validated {
        compliant: bool,
        rules: BTreeSet<Rule>,
    },
    /// `taskException type="PARSE"` — a parse error.
    ParseError,
    /// `PARSE` in a folder where all files are encrypted (`batchSummary@encrypted`).
    Encrypted,
    /// `taskException` of another type — the value of `type` (no attribute — an empty string): a
    /// veraPDF exception on one file does not abort the comparison of the folder.
    Exception(String),
}

impl Outcome {
    /// Whether rule `clause`-`test` is violated (`status="failed"`).
    pub fn failed(&self, clause: &str, test: &str) -> bool {
        match self {
            Outcome::Validated { rules, .. } => rules
                .iter()
                .any(|rule| rule.clause == clause && rule.test == test && rule.status == "failed"),
            Outcome::ParseError | Outcome::Encrypted | Outcome::Exception(_) => false,
        }
    }
}

/// Result of a call on a folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    /// veraPDF exit code: 0, 1, 7 or 8.
    pub code: i32,
    /// Result by the name of a folder file.
    pub files: BTreeMap<String, Outcome>,
}

/// A checked veraPDF script.
#[derive(Clone, Debug)]
pub struct VeraPdf {
    script: PathBuf,
}

static VERIFIED: OnceLock<()> = OnceLock::new();

/// `ETXTBSY`, "Text file busy": `exec` of a file that some process holds open for writing
/// (<https://man7.org/linux/man-pages/man2/execve.2.html>, ERRORS). A test's wrapper script
/// just written by one thread is still open for writing in a child that another thread forked
/// before its `exec`; the value 26 is the one Linux CI reported (bundle 22, "os error 26").
#[cfg(unix)]
const ETXTBSY: i32 = 26;
/// Spawn retries on [`ETXTBSY`], 50 ms apart: the forked child closes the descriptor at its
/// `exec`.
#[cfg(unix)]
const BUSY_RETRIES: u32 = 20;

impl VeraPdf {
    /// The script from the environment. No `PDFE_VERAPDF` — `None` and a line on stderr (the test
    /// is skipped); with `PDFE_VERAPDF_REQUIRED=1` — a panic. The build is checked once per
    /// process.
    pub fn find() -> Option<VeraPdf> {
        VeraPdf::locate(std::env::var_os(VAR), std::env::var_os(REQUIRED_VAR))
    }

    /// [`VeraPdf::find`] by the values of the variables `PDFE_VERAPDF` and `PDFE_VERAPDF_REQUIRED`.
    pub fn locate(script: Option<OsString>, required: Option<OsString>) -> Option<VeraPdf> {
        let required = required.is_some_and(|value| value == "1");
        let Some(script) = script.filter(|script| !script.is_empty()) else {
            if required {
                panic!("veraPDF: {REQUIRED_VAR}=1, but {VAR} is not set");
            }
            eprintln!("veraPDF: {VAR} is not set — comparison skipped");
            return None;
        };
        let script = PathBuf::from(script);
        assert!(
            script.is_absolute(),
            "veraPDF: {VAR} is not an absolute path: {}",
            script.display()
        );
        VERIFIED.get_or_init(|| verify(&script));
        Some(VeraPdf { script })
    }

    /// Check folder `dir` with profile `flavour`: one call `--format xml -r <dir>`.
    ///
    /// The folder holds only `*.pdf` files with names without spaces and `%^&|<>"`; encrypted ones
    /// — in a folder of their own. No report twice ([`answered`]) — a panic. Prints `veraPDF:
    /// compared <n> files`.
    pub fn validate(&self, dir: &Path, flavour: Flavour) -> Run {
        let names = inputs(dir);
        let answer = answered(|| {
            let output = self
                .spawn(dir, flavour)
                .unwrap_or_else(|e| panic!("veraPDF: cannot start {}: {e}", self.script.display()));
            Answer {
                code: output.status.code(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            }
        });
        let files = report(&answer.stdout, &names);
        println!("veraPDF: compared {} files", files.len());
        Run {
            code: answer.code.unwrap_or_default(),
            files,
        }
    }

    /// One veraPDF run on `dir`; on Unix a spawn refused with [`ETXTBSY`] is retried
    /// [`BUSY_RETRIES`] times.
    fn spawn(&self, dir: &Path, flavour: Flavour) -> std::io::Result<std::process::Output> {
        let run = || {
            Command::new(&self.script)
                .args(["--flavour", flavour.arg(), "--format", "xml", "-r"])
                .arg(dir)
                .output()
        };
        #[cfg(unix)]
        for _ in 0..BUSY_RETRIES {
            match run() {
                Err(e) if e.raw_os_error() == Some(ETXTBSY) => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                other => return other,
            }
        }
        run()
    }
}

/// What one veraPDF process left.
#[derive(Clone, Debug)]
pub struct Answer {
    /// Exit code; `None` — ended by a signal.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Answer {
    /// Whether it is a report: XML with the exit code 0, 1, 7 or 8.
    fn is_report(&self) -> bool {
        matches!(self.code, Some(0 | 1 | 7 | 8)) && roxmltree::Document::parse(&self.stdout).is_ok()
    }

    /// The exit code and the beginnings of both outputs, in one line.
    fn told(&self) -> String {
        let start = |text: &str| text.chars().take(600).collect::<String>();
        let (stdout, stderr) = (start(&self.stdout), start(&self.stderr));
        format!(
            "exit code {:?}, stdout {stdout:?}, stderr {stderr:?}",
            self.code
        )
    }
}

/// The answer of `ask` that is a report, asked twice at most; twice none — a panic with what both
/// said. A loaded machine can refuse Java something (Linux CI, 2026-12-11 and 2026-12-17: text in
/// place of the report, with an exit code of the report's). The first refusal goes to stderr past
/// the capture of the test harness, so that the log of a green run holds it too.
pub fn answered(mut ask: impl FnMut() -> Answer) -> Answer {
    let first = ask();
    if first.is_report() {
        return first;
    }
    let _ = writeln!(
        std::io::stderr(),
        "veraPDF: no report, asked once more: {}",
        first.told()
    );
    let second = ask();
    assert!(
        second.is_report(),
        "veraPDF: no report twice: {}; then {}",
        first.told(),
        second.told()
    );
    second
}

/// Names of the files of the comparison folder: only `*.pdf` (`-r` takes only those), no
/// subfolders, spaces or `%^&|<>"` (on Windows the script is a `.bat`).
fn inputs(dir: &Path) -> Vec<String> {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|e| panic!("veraPDF: folder {}: {e}", dir.display()));
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("veraPDF: folder {}: {e}", dir.display()));
        let name = entry.file_name().into_string().unwrap_or_else(|name| {
            panic!("veraPDF: the name is not UTF-8: {name:?}");
        });
        let is_file = entry
            .file_type()
            .map(|kind| kind.is_file())
            .unwrap_or(false);
        assert!(
            is_file
                && name.ends_with(".pdf")
                && !name.contains([' ', '%', '^', '&', '|', '<', '>', '"']),
            "veraPDF: the comparison folder takes only *.pdf files without spaces and %^&|<>\": {name:?}"
        );
        names.push(name);
    }
    assert!(
        !names.is_empty(),
        "veraPDF: no PDF in folder {}",
        dir.display()
    );
    names.sort();
    names
}

/// Parse the veraPDF XML report on a folder with the files `names`.
///
/// `<job>` is matched to a file by name; an input file without its own `<job>`, a `<job>` of a
/// foreign file — a panic; an exception other than `PARSE` — [`Outcome::Exception`]. All files with
/// `PARSE` and `batchSummary@encrypted` equal to the number of files — `Encrypted`; any other
/// number of encrypted ones — a panic (a folder of their own).
pub fn report(xml: &str, names: &[String]) -> BTreeMap<String, Outcome> {
    let document = roxmltree::Document::parse(xml)
        .unwrap_or_else(|e| panic!("veraPDF: the report is not XML: {e}"));
    let root = document.root_element();
    assert!(
        root.has_tag_name("report"),
        "veraPDF: the root of the report is {:?}",
        root.tag_name().name()
    );
    let mut files = BTreeMap::new();
    let jobs = child(root, "jobs")
        .into_iter()
        .flat_map(|jobs| jobs.children().filter(|node| node.has_tag_name("job")));
    for job in jobs {
        let path = child(job, "item")
            .and_then(|item| child(item, "name"))
            .and_then(|name| name.text())
            .unwrap_or_else(|| panic!("veraPDF: <job> without a file name"));
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
        assert!(
            names.contains(&name),
            "veraPDF: <job> of a foreign file {path:?}"
        );
        let outcome = if let Some(validation) = child(job, "validationReport") {
            let compliant = match validation.attribute("isCompliant") {
                Some("true") => true,
                Some("false") => false,
                other => panic!("veraPDF: isCompliant = {other:?} for {name}"),
            };
            let rules = validation
                .descendants()
                .filter(|node| node.has_tag_name("rule"))
                .map(|rule| {
                    let attribute = |key: &str| {
                        rule.attribute(key)
                            .unwrap_or_else(|| panic!("veraPDF: <rule> without {key} for {name}"))
                            .to_owned()
                    };
                    Rule {
                        clause: attribute("clause"),
                        test: attribute("testNumber"),
                        status: attribute("status"),
                    }
                })
                .collect();
            Outcome::Validated { compliant, rules }
        } else if let Some(exception) = child(job, "taskException") {
            match exception.attribute("type") {
                Some("PARSE") => Outcome::ParseError,
                other => Outcome::Exception(other.unwrap_or_default().to_owned()),
            }
        } else {
            panic!("veraPDF: <job> {name} without validationReport and taskException");
        };
        assert!(
            files.insert(name.clone(), outcome).is_none(),
            "veraPDF: two <job> of the file {name}"
        );
    }
    for name in names {
        assert!(
            files.contains_key(name),
            "veraPDF: no <job> of the file {name}"
        );
    }
    let encrypted: usize = child(root, "batchSummary")
        .and_then(|summary| summary.attribute("encrypted"))
        .map(|count| {
            count
                .parse()
                .unwrap_or_else(|e| panic!("veraPDF: encrypted = {count:?}: {e}"))
        })
        .unwrap_or_else(|| panic!("veraPDF: no batchSummary@encrypted"));
    if encrypted > 0 {
        assert!(
            encrypted == names.len()
                && files
                    .values()
                    .all(|outcome| *outcome == Outcome::ParseError),
            "veraPDF: {encrypted} of {} files are encrypted — encrypted ones go into a folder of their own",
            names.len()
        );
        for outcome in files.values_mut() {
            *outcome = Outcome::Encrypted;
        }
    }
    files
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

/// Check of the build: the first line of `--version` and the jar hashes from the manifest.
fn verify(script: &Path) {
    let output = Command::new(script)
        .arg("--version")
        .output()
        .unwrap_or_else(|e| panic!("veraPDF: cannot start {}: {e}", script.display()));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().next().unwrap_or("").trim_end_matches('\r');
    assert!(
        first.starts_with("veraPDF "),
        "veraPDF: no Java — the first line of `--version`: {first:?}; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut version = None;
    let mut jars = Vec::new();
    for line in MANIFEST.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once(' ') {
            Some(("version", value)) => version = Some(value),
            Some(("archive", _)) => {}
            Some((jar, hash)) if jar.ends_with(".jar") => jars.push((jar, hash)),
            _ => panic!("veraPDF: manifest line {line:?}"),
        }
    }
    let version = version.unwrap_or_else(|| panic!("veraPDF: no version in the manifest"));
    assert!(
        first == format!("veraPDF {version}"),
        "veraPDF is not of that build; changing it is a decision of the maintainer: `--version` gives {first:?}, the manifest {version}"
    );
    assert!(!jars.is_empty(), "veraPDF: no jar in the manifest");
    let dir = script
        .parent()
        .unwrap_or_else(|| panic!("veraPDF: {} has no folder", script.display()));
    for (jar, hash) in jars {
        let path = jar
            .split('/')
            .fold(dir.to_path_buf(), |path, part| path.join(part));
        let bytes = fs::read(&path).unwrap_or_else(|e| panic!("veraPDF: {}: {e}", path.display()));
        let actual: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(
            actual == hash,
            "veraPDF is not of that build; changing it is a decision of the maintainer: SHA-256 {jar} = {actual}, the manifest {hash}"
        );
    }
}
