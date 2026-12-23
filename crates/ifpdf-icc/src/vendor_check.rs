//! Checking the bundled C slice against the archive: `vendor/SHA256SUMS` lists the slice files
//! with SHA-256 sums, the paths — from the archive root. The set of files on disk must exactly
//! equal the list; names with a leading dot (`.DS_Store`) are skipped. The patch sums are checked
//! against the list in `vendor/UPSTREAM`. The code is the same in `ifpdf-icc` and `ifpdf-jpeg`.
//!

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The fields of `vendor/UPSTREAM` the check needs.
pub(crate) struct Upstream {
    pub url: String,
    pub dir: String,
    pub sha256: String,
    pub version: String,
    pub formula: String,
    /// The patches in the order of application: (sum, file name in `vendor/patches`).
    pub patches: Vec<(String, String)>,
}

pub(crate) fn read_upstream(vendor: &Path) -> Result<Upstream, String> {
    let path = vendor.join("UPSTREAM");
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut fields = BTreeMap::new();
    let mut patches = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once(' ')
            .ok_or_else(|| format!("{}: line without a value: {line}", path.display()))?;
        if key == "patch" {
            let (sum, name) = value
                .split_once(' ')
                .ok_or_else(|| format!("{}: patch without a name: {line}", path.display()))?;
            patches.push((sum.to_string(), name.to_string()));
        } else {
            fields.insert(key.to_string(), value.trim().to_string());
        }
    }
    let field = |key: &str| {
        fields
            .get(key)
            .cloned()
            .ok_or_else(|| format!("{}: no field `{key}`", path.display()))
    };
    Ok(Upstream {
        url: field("url")?,
        dir: field("dir")?,
        sha256: field("sha256")?,
        version: field("version")?,
        formula: field("formula")?,
        patches,
    })
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest.iter() {
        out.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        out.push(char::from(b"0123456789abcdef"[usize::from(byte & 0x0f)]));
    }
    out
}

/// The files under `root` with paths through `/`; names with a leading dot are skipped.
fn walk(root: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), String> {
    let entries = fs::read_dir(root).map_err(|e| format!("{}: {e}", root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", root.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let kind = entry.file_type().map_err(|e| format!("{rel}: {e}"))?;
        if kind.is_dir() {
            walk(&entry.path(), &rel, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

/// Checks `vendor/<dir>` against `vendor/SHA256SUMS` and the patches against `UPSTREAM`. The error
/// lists every divergent file.
pub(crate) fn check_slice(vendor: &Path) -> Result<(), String> {
    let upstream = read_upstream(vendor)?;
    let sums_path = vendor.join("SHA256SUMS");
    let sums =
        fs::read_to_string(&sums_path).map_err(|e| format!("{}: {e}", sums_path.display()))?;
    let mut problems = Vec::new();

    let mut listed = BTreeMap::new();
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        match line.split_once("  ") {
            Some((sum, path)) if sum.len() == 64 => {
                listed.insert(path.to_string(), sum.to_string());
            }
            _ => problems.push(format!(
                "SHA256SUMS: line not in the `shasum -a 256` format: {line}"
            )),
        }
    }

    let slice = vendor.join(&upstream.dir);
    let mut on_disk = Vec::new();
    walk(&slice, "", &mut on_disk)?;
    for path in &on_disk {
        if !listed.contains_key(path) {
            problems.push(format!(
                "{}/{path}: лишний файл, его нет в SHA256SUMS",
                upstream.dir
            ));
        }
    }
    for (path, sum) in &listed {
        let file: PathBuf = slice.join(path);
        match fs::read(&file) {
            Ok(bytes) => {
                let actual = sha256_hex(&bytes);
                if &actual != sum {
                    problems.push(format!(
                        "{}/{path}: SHA-256 {actual}, in SHA256SUMS {sum}",
                        upstream.dir
                    ));
                }
            }
            Err(e) => problems.push(format!("{}/{path}: файла нет ({e})", upstream.dir)),
        }
    }

    let patches_dir = vendor.join("patches");
    let mut patch_files = Vec::new();
    if patches_dir.is_dir() {
        walk(&patches_dir, "", &mut patch_files)?;
    }
    for name in &patch_files {
        if !upstream.patches.iter().any(|(_, n)| n == name) {
            problems.push(format!(
                "patches/{name}: the patch is not in the UPSTREAM list"
            ));
        }
    }
    for (sum, name) in &upstream.patches {
        match fs::read(patches_dir.join(name)) {
            Ok(bytes) => {
                let actual = sha256_hex(&bytes);
                if &actual != sum {
                    problems.push(format!(
                        "patches/{name}: SHA-256 {actual}, in UPSTREAM {sum}"
                    ));
                }
            }
            Err(e) => problems.push(format!("patches/{name}: файла нет ({e})")),
        }
    }

    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the `vendor/` slice does not match the archive `{}`; see `vendor/UPSTREAM`:\n{}",
            upstream.url,
            problems.join("\n")
        ))
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

pub(crate) fn vendor_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor")
}

#[test]
fn vendor_slice_matches_archive() {
    let vendor = vendor_dir();
    check_slice(&vendor).unwrap();

    let upstream = read_upstream(&vendor).unwrap();
    let copy = std::env::temp_dir().join(format!(
        "{}-vendor_slice_matches_archive-{}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&copy);
    copy_tree(&vendor, &copy);
    let slice = copy.join(&upstream.dir);

    // Names with a leading dot are not slice files.
    fs::write(slice.join(".DS_Store"), b"x").unwrap();
    check_slice(&copy).unwrap();

    // A one-byte edit in the first file of the list.
    let sums = fs::read_to_string(copy.join("SHA256SUMS")).unwrap();
    let first = sums
        .lines()
        .next()
        .unwrap()
        .split_once("  ")
        .unwrap()
        .1
        .to_string();
    let path = slice.join(&first);
    let original = fs::read(&path).unwrap();
    let mut changed = original.clone();
    changed[0] ^= 1;
    fs::write(&path, &changed).unwrap();
    let err = check_slice(&copy).unwrap_err();
    assert!(err.contains(&first) && err.contains("SHA-256"), "{err}");
    assert!(err.contains(&upstream.url), "{err}");
    fs::write(&path, &original).unwrap();

    // An extra file.
    fs::write(slice.join("extra.c"), b"int x;\n").unwrap();
    let err = check_slice(&copy).unwrap_err();
    assert!(err.contains("extra.c") && err.contains("лишний"), "{err}");
    fs::remove_file(slice.join("extra.c")).unwrap();

    // A missing file.
    fs::remove_file(&path).unwrap();
    let err = check_slice(&copy).unwrap_err();
    assert!(err.contains(&first) && err.contains("файла нет"), "{err}");

    fs::remove_dir_all(&copy).unwrap();
}

/// Whether the check against Homebrew runs: outside macOS and with `PDFE_GSREF_SKIP=1` — a skip
/// with a line in stderr; on macOS without Homebrew the test fails.
pub(crate) fn homebrew_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: skipped — the Homebrew reference libraries exist only on macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|value| value == "1") {
        eprintln!("{test}: skipped — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

/// A version without the Homebrew revision: `2.5.4_1` → `2.5.4`.
fn strip_revision(version: &str) -> &str {
    match version.rsplit_once('_') {
        Some((base, rev)) if !rev.is_empty() && rev.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => version,
    }
}

/// The library version in the gs reference manifest (`crates/gsref/manifest.txt`).
fn manifest_version(manifest: &str, formula: &str) -> Option<String> {
    manifest.lines().find_map(|line| {
        let rest = line.strip_prefix("lib ")?;
        let (name_version, _) = rest.split_once(' ')?;
        let version = name_version.strip_prefix(formula)?.strip_prefix('/')?;
        Some(strip_revision(version).to_string())
    })
}

#[test]
fn upstream_version_matches_gsref_manifest() {
    let upstream = read_upstream(&vendor_dir()).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../gsref/manifest.txt");
    let manifest = fs::read_to_string(&path).unwrap();
    let version = manifest_version(&manifest, &upstream.formula).unwrap_or_else(|| {
        panic!(
            "{} has no line `lib {}/…`",
            path.display(),
            upstream.formula
        )
    });
    assert_eq!(
        version, upstream.version,
        "the gs reference changed {} without a change of the `vendor/` slice",
        upstream.formula
    );
}

#[test]
fn upstream_archive_matches_homebrew_formula() {
    if !homebrew_ready("upstream_archive_matches_homebrew_formula") {
        return;
    }
    let upstream = read_upstream(&vendor_dir()).unwrap();
    let opt = PathBuf::from("/opt/homebrew/opt").join(&upstream.formula);
    let keg = fs::canonicalize(&opt)
        .unwrap_or_else(|e| panic!("{}: {e} — no Homebrew keg", opt.display()));
    let tail: Vec<String> = keg
        .components()
        .rev()
        .take(3)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        tail.get(2).map(String::as_str),
        Some("Cellar"),
        "{} points not into the Cellar: {}",
        opt.display(),
        keg.display()
    );
    assert_eq!(tail.get(1), Some(&upstream.formula), "{}", keg.display());
    assert_eq!(
        tail.first().map(|v| strip_revision(v)),
        Some(upstream.version.as_str()),
        "{}",
        keg.display()
    );
    let formula = opt.join(".brew").join(format!("{}.rb", upstream.formula));
    let text =
        fs::read_to_string(&formula).unwrap_or_else(|e| panic!("{}: {e}", formula.display()));
    let sum = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("sha256 \"")?.split('"').next())
        .unwrap_or_else(|| panic!("{}: no sha256 line", formula.display()));
    assert_eq!(
        sum,
        upstream.sha256,
        "the SHA-256 of the archive in `vendor/UPSTREAM` is not equal to the formula sum {}",
        formula.display()
    );
}
