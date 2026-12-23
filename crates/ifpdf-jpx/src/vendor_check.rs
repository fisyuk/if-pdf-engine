//! Checking the bundled C slice: `vendor/SHA256SUMS` lists the files of the patched slice with
//! SHA-256 sums, paths from the archive root. The set of files on disk must equal the list exactly;
//! names with a leading dot (`.DS_Store`) are skipped. The patch sums are checked against the list
//! in `vendor/UPSTREAM`. The code is as in `ifpdf-jpeg`, plus the patch address lines and a
//! restoration test 'archive + patches = slice' (`#[ignore]`, network).
//!

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The `vendor/UPSTREAM` fields the check needs.
pub(crate) struct Upstream {
    pub url: String,
    pub dir: String,
    pub sha256: String,
    pub version: String,
    pub formula: String,
    /// Patches in the order of application: (sum, file name in `vendor/patches`).
    pub patches: Vec<(String, String)>,
    /// The patch addresses in the same order.
    pub patch_urls: Vec<String>,
    /// The archive size in bytes.
    pub size: u64,
}

pub(crate) fn read_upstream(vendor: &Path) -> Result<Upstream, String> {
    let path = vendor.join("UPSTREAM");
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut fields = BTreeMap::new();
    let mut patches = Vec::new();
    let mut patch_urls = Vec::new();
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
            let (name, url) = name.split_once(' ').unwrap_or((name, ""));
            patches.push((sum.to_string(), name.to_string()));
            patch_urls.push(url.trim().to_string());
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
        size: field("size")?
            .parse()
            .map_err(|e| format!("{}: size: {e}", path.display()))?,
        patches,
        patch_urls,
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

/// Files under `root` with `/` paths; names with a leading dot are skipped.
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
/// lists every differing file.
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

    // Names with a leading dot do not count as slice files.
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

/// Whether the comparison with Homebrew runs: outside macOS and with `PDFE_GSREF_SKIP=1` it is
/// skipped with a line in stderr; on macOS without Homebrew the test fails.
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
        "the gs reference changed {} without changing the `vendor/` slice",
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
        "{} does not point into the Cellar: {}",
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
        "the archive SHA-256 in `vendor/UPSTREAM` is not equal to the formula sum {}",
        formula.display()
    );
}

#[test]
fn homebrew_formula_lists_the_same_patches() {
    if !homebrew_ready("homebrew_formula_lists_the_same_patches") {
        return;
    }
    let upstream = read_upstream(&vendor_dir()).unwrap();
    let formula = PathBuf::from("/opt/homebrew/opt")
        .join(&upstream.formula)
        .join(".brew")
        .join(format!("{}.rb", upstream.formula));
    let text = fs::read_to_string(&formula).unwrap();
    let urls: Vec<&str> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("url \"")?.split('"').next())
        .filter(|url| url.contains("/commit/"))
        .collect();
    let sums: Vec<&str> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("sha256 \"")?.split('"').next())
        .skip(1)
        .collect();
    assert_eq!(urls, upstream.patch_urls, "{}", formula.display());
    let ours: Vec<&str> = upstream.patches.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(
        &sums[..ours.len().min(sums.len())],
        &ours[..],
        "{}",
        formula.display()
    );
}

/// Restoring the slice: the archive by `UPSTREAM`, sum and size, unpacking, the `patch -p1`
/// patches, a byte-for-byte comparison of the slice files. External `curl`, `tar`, `patch`; the
/// folder is a temporary one outside the repository. Needs the network.
#[test]
#[ignore = "needs the network: curl of the archive and patches"]
fn vendor_slice_restores_from_archive() {
    use std::process::Command;
    let vendor = vendor_dir();
    let upstream = read_upstream(&vendor).unwrap();
    let work = std::env::temp_dir().join(format!(
        "pdfe-jpx-restore-{}-{}",
        std::process::id(),
        upstream.version
    ));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(work.join("unpacked")).unwrap();
    let archive = work.join("archive.tar.gz");
    let ok = Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&archive)
        .arg(&upstream.url)
        .status()
        .unwrap();
    assert!(ok.success(), "curl {}", upstream.url);
    let bytes = fs::read(&archive).unwrap();
    assert_eq!(bytes.len() as u64, upstream.size, "archive size");
    assert_eq!(
        sha256_hex(&bytes),
        upstream.sha256,
        "SHA-256 of the archive"
    );
    let ok = Command::new("tar")
        .arg("xzf")
        .arg(&archive)
        .arg("-C")
        .arg(work.join("unpacked"))
        .status()
        .unwrap();
    assert!(ok.success(), "tar");
    let tree = work.join("unpacked").join(&upstream.dir);
    for ((sum, name), url) in upstream.patches.iter().zip(&upstream.patch_urls) {
        let patch = work.join(name);
        let ok = Command::new("curl")
            .args(["-fsSL", "-o"])
            .arg(&patch)
            .arg(url)
            .status()
            .unwrap();
        assert!(ok.success(), "curl {url}");
        let text = fs::read(&patch).unwrap();
        assert_eq!(&sha256_hex(&text), sum, "SHA-256 of patch {name}");
        assert_eq!(
            text,
            fs::read(vendor.join("patches").join(name)).unwrap(),
            "patch {name} is not equal to vendor/patches"
        );
        let ok = Command::new("patch")
            .arg("-p1")
            .arg("-i")
            .arg(&patch)
            .current_dir(&tree)
            .status()
            .unwrap();
        assert!(ok.success(), "patch -p1 {name}");
    }
    let sums = fs::read_to_string(vendor.join("SHA256SUMS")).unwrap();
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let (_, path) = line.split_once("  ").unwrap();
        let restored = fs::read(tree.join(path)).unwrap();
        let slice = fs::read(vendor.join(&upstream.dir).join(path)).unwrap();
        assert!(restored == slice, "{path}: archive + patches ≠ slice");
    }
    fs::remove_dir_all(&work).unwrap();
}
