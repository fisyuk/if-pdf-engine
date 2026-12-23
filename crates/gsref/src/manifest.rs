//! Manifest of the reference Ghostscript build. `brew` is not called.
//!
//! The hashed part is the lines `bin`, `lib`, `share` in byte order; its sha256 is the manifest
//! hash. Paths are from the root of `Cellar`, so the same code computes the manifest also for kegs
//! unpacked into another directory (`manifest_in_cellar`, check A9).
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::{Error, hex, sha256};

/// Version of the reference gs (the pinned Homebrew build of this machine).
pub const GS_VERSION: &str = "10.08.0";
/// Default path of gs.
pub const DEFAULT_GS: &str = "/opt/homebrew/bin/gs";
/// `Cellar` of the Homebrew installation.
const LIVE_CELLAR: &str = "/opt/homebrew/Cellar";
/// The expected manifest from git. A change of the file is only by the maintainer's decision.
pub const EXPECTED: &str = include_str!("../manifest.txt");
/// Path of `manifest.txt` in the sources (for `gsref manifest --write`).
pub const EXPECTED_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/manifest.txt");

/// Libraries that are hashed: those pinned with gs in the reference build.
pub const HASHED_LIBS: [&str; 7] = [
    "freetype",
    "little-cms2",
    "jpeg-turbo",
    "openjpeg",
    "jbig2dec",
    "libpng",
    "libtiff",
];
/// Libraries without a hash: they do not affect the pixels of the reference (`fontconfig` — with
/// `-dNONATIVEFONTMAP`, Z5; the others — OCR and the rest, Z6).
pub const IGNORED_LIBS: [&str; 5] = [
    "fontconfig",
    "libidn",
    "tesseract",
    "leptonica",
    "libarchive",
];

/// Hint on a manifest mismatch: recovery steps.
pub const RESTORE_HINT: &str = "\
Эталонная сборка gs изменилась. Восстановление — docs/FACTS.md, «Восстановление эталонной \
сборки Ghostscript»:
  основной путь — архивы кегов corpus-private/brew-kegs/ основной копии:
    1) shasum -a 256 -c SHA256SUMS в папке кегов;
    2) для формулы, у которой при той же версии разошлись файлы или пропал кег:
       rm -rf /opt/homebrew/Cellar/<формула>/<версия>, затем
       tar -xpf <папка кегов>/<формула>-<версия>.tar -C /opt/homebrew/Cellar;
    3) cargo xtask gsref manifest — код 0;
  запасной путь — бутылки corpus-private/brew-bottles/, если Homebrew поставил другую версию:
    shasum -a 256 -c SHA256SUMS; brew unpin <формула>;
    brew uninstall --ignore-dependencies <формула>;
    HOMEBREW_NO_AUTO_UPDATE=1 brew install <папка>/<формула>--<версия>.bottle.tar.gz;
    brew pin <формула>; cargo xtask gsref manifest.
Пропустить тесты с gs: PDFE_GSREF_SKIP=1.";

/// Manifest of the build.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Manifest {
    /// Hashed part: the lines `bin`, `lib`, `share` in byte order.
    pub hashed: Vec<String>,
    /// Lines `ignored <formula>/<version>` in order.
    pub ignored: Vec<String>,
    /// The line `os <macOS build>`.
    pub os: Option<String>,
}

/// Result of the comparison with the expected manifest.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Comparison {
    /// Expected hashed lines that are missing.
    pub missing: Vec<String>,
    /// Hashed lines that were not expected.
    pub extra: Vec<String>,
    /// Mismatches of `ignored` and `os`.
    pub warnings: Vec<String>,
}

impl Comparison {
    pub fn matches(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty()
    }
}

impl Manifest {
    /// Manifest hash: sha256 of the hashed lines, each with a line feed.
    pub fn hash(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for line in &self.hashed {
            hasher.update(line.as_bytes());
            hasher.update(b"\n");
        }
        hasher.finalize().into()
    }

    /// The first 12 characters of the hash are the name of the cache directory.
    pub fn short(&self) -> String {
        hex(&self.hash()).chars().take(12).collect()
    }

    /// Text of `manifest.txt`.
    pub fn text(&self) -> String {
        let mut text = String::from(
            "# Manifest of the reference Ghostscript build. Written by `gsref manifest --write`.\n\
             # Changed only by the maintainer's decision. The lines bin, lib and share are hashed.\n",
        );
        for line in self.hashed.iter().chain(&self.ignored).chain(&self.os) {
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        let mut manifest = Self::default();
        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line.split(' ').next() {
                Some("bin" | "lib" | "share") => manifest.hashed.push(line.to_string()),
                Some("ignored") => manifest.ignored.push(line.to_string()),
                Some("os") => manifest.os = Some(line.to_string()),
                _ => return Err(Error::new("manifest", format!("manifest line '{line}'"))),
            }
        }
        manifest.hashed.sort();
        manifest.ignored.sort();
        Ok(manifest)
    }

    /// Comparison with the expected one: the hashed part — by lines, `ignored` and `os` — warnings.
    pub fn compare(&self, expected: &Self) -> Comparison {
        let have: BTreeSet<&String> = self.hashed.iter().collect();
        let want: BTreeSet<&String> = expected.hashed.iter().collect();
        let mut warnings = Vec::new();
        if self.ignored != expected.ignored {
            warnings.push(format!(
                "libraries without a hash: expected [{}], found [{}]",
                expected.ignored.join("; "),
                self.ignored.join("; ")
            ));
        }
        if self.os != expected.os {
            warnings.push(format!(
                "macOS build: expected '{}', found '{}'",
                expected.os.as_deref().unwrap_or("—"),
                self.os.as_deref().unwrap_or("—")
            ));
        }
        Comparison {
            missing: want.difference(&have).map(|s| s.to_string()).collect(),
            extra: have.difference(&want).map(|s| s.to_string()).collect(),
            warnings,
        }
    }
}

/// The expected manifest from `manifest.txt`.
pub fn expected() -> Result<Manifest, Error> {
    Manifest::parse(EXPECTED)
}

fn fail(message: impl Into<String>) -> Error {
    Error::new("manifest", message)
}

/// Manifest of the installed build by the path of gs (`/opt/homebrew/bin/gs`).
pub fn manifest(gs: &Path) -> Result<Manifest, Error> {
    build(gs, None)
}

/// Manifest by the kegs unpacked into `cellar` (`<cellar>/<formula>/<version>/…`): dependencies
/// `…/opt/<formula>/lib/<file>` are looked up in `cellar`, not in the installation.
pub fn manifest_in_cellar(cellar: &Path) -> Result<Manifest, Error> {
    let cellar =
        fs::canonicalize(cellar).map_err(|e| fail(format!("{}: {e}", cellar.display())))?;
    let version = single_version(&cellar, "ghostscript")?;
    build(&version.join("bin").join("gs"), Some(&cellar))
}

/// Compute the manifest and compare it with `manifest.txt`. A mismatch of the hashed part and any
/// counting error is a refusal with a recovery hint. Returns the manifest and the warnings
/// (`ignored`, `os`).
pub fn verify(gs: &Path) -> Result<(Manifest, Vec<String>), Error> {
    let with_hint = |message: String| fail(format!("{message}\n\n{RESTORE_HINT}"));
    let actual = manifest(gs).map_err(|e| with_hint(e.message))?;
    let expected = expected().map_err(|e| with_hint(e.message))?;
    let comparison = actual.compare(&expected);
    if !comparison.matches() {
        let mut message = format!(
            "the gs manifest {} does not match crates/gsref/manifest.txt:\n",
            gs.display()
        );
        for line in &comparison.missing {
            message.push_str(&format!("- {line}\n"));
        }
        for line in &comparison.extra {
            message.push_str(&format!("+ {line}\n"));
        }
        return Err(with_hint(message));
    }
    Ok((actual, comparison.warnings))
}

fn build(gs: &Path, cellar_override: Option<&Path>) -> Result<Manifest, Error> {
    if !cfg!(target_os = "macos") {
        return Err(fail("the manifest is computed only on macOS"));
    }
    let version = capture(gs, &["--version"], true)?;
    if version.trim() != GS_VERSION {
        return Err(fail(format!(
            "gs --version: '{}', need {GS_VERSION}",
            version.trim()
        )));
    }
    let bin = fs::canonicalize(gs).map_err(|e| fail(format!("{}: {e}", gs.display())))?;
    let (cellar, keg) = keg_of(&bin)?;
    if let Some(expected) = cellar_override
        && expected != cellar
    {
        return Err(fail(format!(
            "gs {} is not in {}",
            bin.display(),
            expected.display()
        )));
    }
    let mut hashed = Vec::new();
    let mut ignored = BTreeSet::new();
    hashed.push(format!(
        "bin {} {}",
        relative(&cellar, &bin)?,
        hex(&sha256(&read(&bin)?))
    ));

    let share = keg.join("share").join("ghostscript");
    if !share.is_dir() {
        return Err(fail(format!("нет {}", share.display())));
    }
    let (files, tree) = tree_hash(&share)?;
    hashed.push(format!(
        "share {} {files} {}",
        relative(&cellar, &share)?,
        hex(&tree)
    ));

    let listing = capture(
        Path::new("otool"),
        &[OsStr::new("-L"), bin.as_os_str()],
        false,
    )?;
    let mut dependencies = 0;
    for line in listing.lines().skip(1) {
        let Some((path, _)) = line.trim().split_once(" (") else {
            continue;
        };
        dependencies += 1;
        if path.starts_with("/usr/lib/") || path.starts_with("/System/") {
            continue;
        }
        let live = || fs::canonicalize(path).map_err(|e| fail(format!("{path}: {e}")));
        let resolved = match cellar_override {
            None => live()?,
            // Hashed libraries are only from the unpacked kegs; libraries without a hash that are
            // not among the kegs are from the installation.
            Some(cellar) => match opt_formula(path) {
                Some(formula)
                    if !HASHED_LIBS.contains(&formula.as_str())
                        && !cellar.join(&formula).is_dir() =>
                {
                    live()?
                }
                _ => in_cellar(cellar, path)?,
            },
        };
        let rel = resolved
            .strip_prefix(&cellar)
            .or_else(|_| resolved.strip_prefix(LIVE_CELLAR))
            .map_err(|_| fail(format!("unknown dependency outside the Cellar: {path}")))?;
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let [formula, version, lib, file @ ..] = parts.as_slice() else {
            return Err(fail(format!("unknown dependency: {path}")));
        };
        if lib != "lib" || file.is_empty() {
            return Err(fail(format!("unknown dependency: {path}")));
        }
        if HASHED_LIBS.contains(&formula.as_str()) {
            hashed.push(format!(
                "lib {formula}/{version} {} {}",
                file.join("/"),
                hex(&sha256(&read(&resolved)?))
            ));
        } else if IGNORED_LIBS.contains(&formula.as_str()) {
            ignored.insert(format!("ignored {formula}/{version}"));
        } else {
            return Err(fail(format!("unknown non-system dependency: {path}")));
        }
    }
    if dependencies == 0 {
        return Err(fail(format!("otool -L {} gave no list", bin.display())));
    }
    let os = capture(Path::new("sw_vers"), &["-buildVersion"], false)?;
    hashed.sort();
    Ok(Manifest {
        hashed,
        ignored: ignored.into_iter().collect(),
        os: Some(format!("os {}", os.trim())),
    })
}

/// `<cellar>/<formula>/<version>/bin/gs` → the root of `Cellar` and the keg.
fn keg_of(bin: &Path) -> Result<(PathBuf, PathBuf), Error> {
    let not_keg = || fail(format!("gs {} is not in a Homebrew keg", bin.display()));
    let dir = bin.parent().ok_or_else(not_keg)?;
    if dir.file_name().is_none_or(|n| n != "bin") {
        return Err(not_keg());
    }
    let keg = dir.parent().ok_or_else(not_keg)?;
    let cellar = keg.parent().and_then(Path::parent).ok_or_else(not_keg)?;
    Ok((cellar.to_path_buf(), keg.to_path_buf()))
}

fn relative(cellar: &Path, path: &Path) -> Result<String, Error> {
    let rel = path
        .strip_prefix(cellar)
        .map_err(|_| fail(format!("{} вне {}", path.display(), cellar.display())))?;
    Ok(slash_path(rel))
}

fn slash_path(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// The only version of a formula in `cellar`.
fn single_version(cellar: &Path, formula: &str) -> Result<PathBuf, Error> {
    let dir = cellar.join(formula);
    let mut versions = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| fail(format!("{}: {e}", dir.display())))? {
        let entry = entry.map_err(|e| fail(e.to_string()))?;
        if !entry.file_name().to_string_lossy().starts_with('.') {
            versions.push(entry.path());
        }
    }
    match versions.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(fail(format!(
            "{} does not hold exactly one version: {}",
            dir.display(),
            versions.len()
        ))),
    }
}

/// Formula and the path inside `lib/` of a dependency `…/opt/<formula>/lib/<file>`.
fn opt_parts(path: &str) -> Option<(String, Vec<String>)> {
    let names: Vec<String> = Path::new(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let at = names
        .iter()
        .enumerate()
        .rev()
        .find(|(i, n)| *n == "opt" && names.get(i + 2).is_some_and(|l| l == "lib"))
        .map(|(i, _)| i)?;
    Some((names.get(at + 1)?.clone(), names.get(at + 3..)?.to_vec()))
}

fn opt_formula(path: &str) -> Option<String> {
    opt_parts(path).map(|(formula, _)| formula)
}

/// Dependency `…/opt/<formula>/lib/<file>` inside the unpacked `cellar`.
fn in_cellar(cellar: &Path, path: &str) -> Result<PathBuf, Error> {
    let (formula, rest) =
        opt_parts(path).ok_or_else(|| fail(format!("unknown dependency: {path}")))?;
    let mut candidate = single_version(cellar, &formula)?.join("lib");
    candidate.extend(rest);
    let resolved =
        fs::canonicalize(&candidate).map_err(|e| fail(format!("{}: {e}", candidate.display())))?;
    if !resolved.starts_with(cellar) {
        return Err(fail(format!("{} leads outside {}", path, cellar.display())));
    }
    Ok(resolved)
}

fn read(path: &Path) -> Result<Vec<u8>, Error> {
    fs::read(path).map_err(|e| fail(format!("{}: {e}", path.display())))
}

/// sha256 of a tree: the file paths in byte order and the sha256 of each; a symbolic link — its
/// target. Returns the number of entries and the hash.
pub fn tree_hash(root: &Path) -> Result<(usize, [u8; 32]), Error> {
    let mut entries = Vec::new();
    walk(root, root, &mut entries)?;
    entries.sort();
    let mut hasher = Sha256::new();
    for (path, digest) in &entries {
        hasher.update(path);
        hasher.update(b"\t");
        hasher.update(digest.as_bytes());
        hasher.update(b"\n");
    }
    Ok((entries.len(), hasher.finalize().into()))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(Vec<u8>, String)>) -> Result<(), Error> {
    for entry in fs::read_dir(dir).map_err(|e| fail(format!("{}: {e}", dir.display())))? {
        let path = entry.map_err(|e| fail(e.to_string()))?.path();
        let meta =
            fs::symlink_metadata(&path).map_err(|e| fail(format!("{}: {e}", path.display())))?;
        let rel = path
            .strip_prefix(root)
            .map_err(|_| fail("the path is outside the tree"))?;
        let mut key = Vec::new();
        for (k, component) in rel.components().enumerate() {
            if k > 0 {
                key.push(b'/');
            }
            key.extend_from_slice(component.as_os_str().as_encoded_bytes());
        }
        if meta.is_symlink() {
            let target = fs::read_link(&path).map_err(|e| fail(e.to_string()))?;
            out.push((key, format!("link {}", target.display())));
        } else if meta.is_dir() {
            walk(root, &path, out)?;
        } else {
            out.push((key, hex(&sha256(&read(&path)?))));
        }
    }
    Ok(())
}

/// Output of a command. `clean` — an empty environment, as for the gs run.
fn capture(program: &Path, args: &[impl AsRef<OsStr>], clean: bool) -> Result<String, Error> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    if clean {
        command.env_clear().env("PATH", "/usr/bin:/bin");
    }
    let output = command
        .output()
        .map_err(|e| fail(format!("{}: {e}", program.display())))?;
    if !output.status.success() {
        return Err(fail(format!(
            "{} exited with {}",
            program.display(),
            output.status
        )));
    }
    String::from_utf8(output.stdout)
        .map_err(|_| fail(format!("{}: output is not UTF-8", program.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The versions of `manifest.txt` equal the maintainer's decision on the reference build: 'The
    /// reference build of Ghostscript is Homebrew of this machine: `ghostscript` 10.08.0 … freetype
    /// 2.15.0, jpeg-turbo 3.2.1, libpng 1.6.59, libtiff 4.7.2, little-cms2 2.19.1, openjpeg 2.5.4_1;
    /// jbig2dec 0.20 …'.
    #[test]
    fn expected_versions_follow_decisions() {
        let manifest = expected().unwrap();
        let mut versions: Vec<String> = manifest
            .hashed
            .iter()
            .filter_map(|line| {
                let mut words = line.split(' ');
                match (words.next(), words.next()) {
                    (Some("lib"), Some(version)) => Some(version.to_string()),
                    (Some("bin"), Some(path)) => {
                        Some(path.split('/').take(2).collect::<Vec<_>>().join("/"))
                    }
                    _ => None,
                }
            })
            .collect();
        versions.sort();
        assert_eq!(
            versions,
            [
                "freetype/2.15.0",
                "ghostscript/10.08.0",
                "jbig2dec/0.20",
                "jpeg-turbo/3.2.1",
                "libpng/1.6.59",
                "libtiff/4.7.2",
                "little-cms2/2.19.1",
                "openjpeg/2.5.4_1",
            ]
        );
        assert!(
            manifest
                .hashed
                .iter()
                .any(|l| l.starts_with("share ghostscript/10.08.0/"))
        );
        assert!(manifest.os.is_some());
    }

    #[test]
    fn comparison_separates_hashed_part() {
        let base = Manifest::parse("bin a 1\nlib b/1 x 2\nignored c/1\nos A\n").unwrap();
        let mut other = base.clone();
        other.os = Some("os B".into());
        other.ignored = vec!["ignored c/2".into()];
        let comparison = other.compare(&base);
        assert!(comparison.matches());
        assert_eq!(comparison.warnings.len(), 2);
        assert_eq!(base.hash(), other.hash());
        other.hashed[0] = "bin a 3".into();
        let comparison = other.compare(&base);
        assert!(!comparison.matches());
        assert_eq!(comparison.missing, ["bin a 1"]);
        assert_eq!(comparison.extra, ["bin a 3"]);
        assert_ne!(base.hash(), other.hash());
        assert_eq!(Manifest::parse(&base.text()).unwrap(), base);
        assert!(Manifest::parse("what 1\n").is_err());
    }
}
