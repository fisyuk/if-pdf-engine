//! The pure parts of the engine identity of image records (brief S1-266-P4, D3): the engine
//! packages a manifest names, the folder of a package beside `ifpdf-render`, and the digest of a
//! package folder or, without one, of the package's name and version. `build.rs` takes this file
//! with `#[path]`; the crate's unit tests (T5) take it as a module; the library never calls it.

use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

/// The prefix of an engine package's name.
const ENGINE: &str = "ifpdf-";

/// The tag of [`fallback_digest`]. It has a space, which no package name has, so no package
/// digest starts with its text.
const FALLBACK_TAG: &[u8] = b"ifpdf-render records fallback 1";

/// The top-level entries of a package folder left out of its digest: tests, examples, benches,
/// build output, and the manifest `cargo package` keeps as written.
const LEFT_OUT: [&str; 5] = ["tests", "examples", "benches", "target", "Cargo.toml.orig"];

/// The engine packages `manifest` (a `Cargo.toml` text) names in its non-dev dependency tables:
/// `[dependencies]`, `[build-dependencies]` and their `[target.<cfg>.…]` forms, a key written
/// inline (`ifpdf-a = …`), dotted (`ifpdf-a.workspace = true`) or as a table
/// (`[dependencies.ifpdf-a]`, the form `cargo vendor` writes). In name order, each once.
pub(crate) fn engine_dependencies(manifest: &str) -> Vec<String> {
    let mut found = Vec::new();
    // Whether the keys of the current table name dependencies.
    let mut listing = false;
    // The open brackets of a value that goes on over the next lines (a multi-line array).
    let mut depth = 0i32;
    for raw in manifest.lines() {
        let line = uncommented(raw).trim();
        if depth > 0 {
            depth += brackets(line);
            continue;
        }
        if line.starts_with('[') {
            listing = false;
            if line.starts_with("[[") {
                continue;
            }
            let Some(header) = line.strip_prefix('[').and_then(|h| h.strip_suffix(']')) else {
                continue;
            };
            let parts = split_dotted(header);
            let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            let rest = match parts.as_slice() {
                ["target", _cfg, rest @ ..] => rest,
                rest => rest,
            };
            match rest {
                [table] if is_listing(table) => listing = true,
                [table, name] if is_listing(table) => add(&mut found, name),
                _ => {}
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        depth = brackets(value);
        if listing && let Some(name) = split_dotted(key.trim()).first() {
            add(&mut found, name);
        }
    }
    found.sort();
    found.dedup();
    found
}

/// A dependency table that is not a dev one.
fn is_listing(table: &str) -> bool {
    matches!(table, "dependencies" | "build-dependencies")
}

fn add(found: &mut Vec<String>, name: &str) {
    if name.starts_with(ENGINE) {
        found.push(name.to_string());
    }
}

/// The line up to a `#` outside a string.
fn uncommented(line: &str) -> &str {
    let mut quote = None;
    for (at, c) in line.char_indices() {
        match (quote, c) {
            (None, '#') => return &line[..at],
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            _ => {}
        }
    }
    line
}

/// The open brackets of `text` less the closed ones, outside strings.
fn brackets(text: &str) -> i32 {
    let mut quote = None;
    let mut depth = 0;
    for c in text.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// The parts of a dotted key or table name, unquoted and trimmed.
fn split_dotted(text: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut quote = None;
    for c in text.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '.') => parts.push(String::new()),
            (None, c) if c.is_whitespace() => {}
            (_, c) => {
                if let Some(last) = parts.last_mut() {
                    last.push(c);
                }
            }
        }
    }
    parts
}

/// The folder of the engine package `name` beside `own` (the folder of `ifpdf-render`):
/// `../<name>` (a workspace, a git checkout, `cargo vendor`), else `../<name>-<version>` (a
/// registry); `None` when neither holds a `Cargo.toml`.
pub(crate) fn package_folder(own: &Path, name: &str, version: &str) -> Option<PathBuf> {
    let parent = own.parent().unwrap_or(own);
    [parent.join(name), parent.join(format!("{name}-{version}"))]
        .into_iter()
        .find(|dir| dir.join("Cargo.toml").is_file())
}

/// The files of a package folder its digest takes, as (path relative to `dir` with `/`, path),
/// in byte order of the relative path: every file but those under the top-level entries of
/// [`LEFT_OUT`] and those whose name starts with `.` at any depth.
pub(crate) fn package_files(dir: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    for entry in top_entries(dir)? {
        walk(&entry, &relative(dir, &entry), &mut files)?;
    }
    files.sort();
    Ok(files)
}

/// The top-level entries of a package folder its digest takes, in name order (each a
/// `rerun-if-changed` of `build.rs`).
pub(crate) fn top_entries(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || LEFT_OUT.contains(&name.as_ref()) {
            continue;
        }
        entries.push(entry.path());
    }
    entries.sort();
    Ok(entries)
}

fn relative(dir: &Path, path: &Path) -> String {
    let rest = path.strip_prefix(dir).unwrap_or(path);
    let parts: Vec<String> = rest
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

fn walk(path: &Path, rel: &str, files: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    let meta = std::fs::metadata(path)?;
    if meta.is_file() {
        files.push((rel.to_string(), path.to_path_buf()));
    } else if meta.is_dir() {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            walk(&entry.path(), &format!("{rel}/{name}"), files)?;
        }
    }
    Ok(())
}

/// The digest of the package `name` in `dir`: SHA-256 of its name and, per file of
/// [`package_files`], its relative path, its length (u64 LE) and its bytes; each text as a u64
/// LE length and its bytes. No absolute path, time or owner enters. With the file count.
pub(crate) fn package_digest(name: &str, dir: &Path) -> std::io::Result<([u8; 32], usize)> {
    let mut hash = Sha256::new();
    text(&mut hash, name.as_bytes());
    let files = package_files(dir)?;
    for (rel, path) in &files {
        let bytes = std::fs::read(path)?;
        text(&mut hash, rel.as_bytes());
        text(&mut hash, &bytes);
    }
    Ok((hash.finalize().into(), files.len()))
}

/// The digest of the engine package `name` with no folder beside `ifpdf-render` (the verify build
/// of `cargo publish`, which holds the packed crate alone; any layout D3 did not foresee): SHA-256
/// of [`FALLBACK_TAG`], its name and its version, each text as a u64 LE length and its bytes. A
/// published package's name and version name immutable registry source, and its exact `=`
/// requirements fix its own engine dependencies.
pub(crate) fn fallback_digest(name: &str, version: &str) -> [u8; 32] {
    let mut hash = Sha256::new();
    text(&mut hash, FALLBACK_TAG);
    text(&mut hash, name.as_bytes());
    text(&mut hash, version.as_bytes());
    hash.finalize().into()
}

/// A text into the hash: its length (u64 LE), then its bytes.
pub(crate) fn text(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T5 (a): the manifest forms that name a dependency, and those that do not.
    fn manifest_forms() {
        let manifest = r#"
[package]
name = "ifpdf-x"

[dependencies]
ifpdf-a = { workspace = true }
ifpdf-b.workspace = true # a dotted key
serde = "1"

[dependencies.ifpdf-c]
version = "0.4.0"

[target.'cfg(unix)'.dependencies]
ifpdf-d = "0.4"

[build-dependencies]
ifpdf-e = { path = "../ifpdf-e" }

[dev-dependencies]
ifpdf-f = { path = "../ifpdf-f" }

[dev-dependencies.ifpdf-g]
path = "../ifpdf-g"
"#;
        assert_eq!(
            engine_dependencies(manifest),
            ["ifpdf-a", "ifpdf-b", "ifpdf-c", "ifpdf-d", "ifpdf-e"]
        );
    }

    fn tree(root: &Path, files: &[(&str, &[u8])]) {
        for (rel, bytes) in files {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ifpdf-render-identity-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// T5 (b): a package's digest depends on its files' paths and bytes only, not on its folder's
    /// name, the order the files were written in, tests, examples or hidden files.
    fn digest_inputs() {
        let files: [(&str, &[u8]); 4] = [
            ("Cargo.toml", b"[package]\nname = \"ifpdf-t\"\n"),
            ("src/lib.rs", b"pub fn f() {}\n"),
            ("src/deep/mod.rs", b"// mod\n"),
            ("data/table.tsv", b"1\t2\n"),
        ];
        let mut reversed = files;
        reversed.reverse();
        let (one, two) = (scratch("one"), scratch("another-name"));
        tree(&one, &files);
        tree(&two, &reversed);
        let digest = |dir: &Path| package_digest("ifpdf-t", dir).unwrap();
        let base = digest(&one);
        assert_eq!(base.1, 4);
        assert_eq!(digest(&two), base, "two folders, one tree");

        // Not hashed: a test, an example, a hidden file.
        tree(&two, &[("tests/t.rs", b"#[test] fn t() {}\n")]);
        tree(&two, &[("examples/e.rs", b"fn main() {}\n")]);
        tree(&two, &[(".DS_Store", b"\0\0"), ("src/.DS_Store", b"\0")]);
        assert_eq!(digest(&two), base, "tests, examples and hidden files");

        // Hashed: one byte of a source or of the manifest, a file's name.
        tree(&two, &[("src/lib.rs", b"pub fn g() {}\n")]);
        assert_ne!(digest(&two), base, "a source byte");
        tree(&two, &[("src/lib.rs", b"pub fn f() {}\n")]);
        assert_eq!(digest(&two), base);
        tree(&two, &[("Cargo.toml", b"[package]\nname = \"ifpdf-u\"\n")]);
        assert_ne!(digest(&two), base, "a manifest byte");
        tree(&two, &[("Cargo.toml", files[0].1)]);
        std::fs::rename(two.join("data/table.tsv"), two.join("data/tables.tsv")).unwrap();
        assert_ne!(digest(&two), base, "a renamed file");
        for dir in [one, two] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A package not beside `ifpdf-render` (the coordinator's diff review decision 2 of P4): no
    /// folder, so its entry is the digest of its name and version, as documented, apart from its
    /// digest with files and moved by the version.
    fn missing_sibling() {
        let root = scratch("siblings");
        let manifest: &[u8] = b"[package]\nname = \"ifpdf-t\"\n";
        tree(
            &root,
            &[
                (
                    "ifpdf-render/Cargo.toml",
                    b"[package]\nname = \"ifpdf-render\"\n",
                ),
                ("ifpdf-t/Cargo.toml", manifest),
                ("ifpdf-t/src/lib.rs", b"pub fn f() {}\n"),
            ],
        );
        let own = root.join("ifpdf-render");
        let beside = package_folder(&own, "ifpdf-t", "0.4.0");
        assert_eq!(beside.as_deref(), Some(root.join("ifpdf-t").as_path()));
        let with_files = package_digest("ifpdf-t", &root.join("ifpdf-t")).unwrap().0;
        std::fs::rename(root.join("ifpdf-t"), root.join("ifpdf-t-0.4.0")).unwrap();
        let registry = package_folder(&own, "ifpdf-t", "0.4.0");
        assert_eq!(
            registry,
            Some(root.join("ifpdf-t-0.4.0")),
            "a registry folder"
        );
        assert_eq!(
            package_folder(&own, "ifpdf-t", "0.4.1"),
            None,
            "another version's"
        );
        std::fs::remove_dir_all(root.join("ifpdf-t-0.4.0")).unwrap();
        assert_eq!(
            package_folder(&own, "ifpdf-t", "0.4.0"),
            None,
            "a missing sibling"
        );

        let missing = fallback_digest("ifpdf-t", "0.4.0");
        let mut documented = Sha256::new();
        let parts: [&[u8]; 3] = [FALLBACK_TAG, b"ifpdf-t", b"0.4.0"];
        for part in parts {
            documented.update((part.len() as u64).to_le_bytes());
            documented.update(part);
        }
        let documented: [u8; 32] = documented.finalize().into();
        assert_eq!(
            missing, documented,
            "the tag, the name and the version only"
        );
        assert_ne!(missing, with_files, "the same package with files");
        assert_ne!(
            fallback_digest("ifpdf-t", "0.4.1"),
            missing,
            "another version"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// T5: the identity's inputs.
    #[test]
    fn identity_inputs() {
        manifest_forms();
        digest_inputs();
        missing_sibling();
    }
}
