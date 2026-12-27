//! Font map in the recipe: the same table `crates/ifpdf-content/data/fontmap.txt` as the
//! engine's, and the same Liberation 2.1.5 TTF.
//!
//! Each TTF of the map lies in the reference cache as `fonts/<sha256>.ttf`; the sum is checked
//! before each gs run. The map in Fontmap syntax (`/Name (path) ;`) points to these copies, not
//! into the working copy: a deleted worktree will not replace a font under the same key. The recipe
//! key hashes the pairs 'name — SHA-256' ([`key`]), there are no paths in it.
//!
//! The gs output: every line `Loading font X (or substitute) from P`, where X is a map name, must
//! point P to a copy of the map ([`check`]); otherwise the reference is not accepted. Other lines
//! are not checked: gs loads only the fonts selected by `Tf`, and a name not from the map it may
//! take from its own distribution.
//!
//! The TTF for substituting a non-embedded CID font for the twin reference — likewise: a copy
//! `fonts/<sha256>.ttf` with a sum before each run, in the recipe key — the SHA-256, the path —
//! `-sCIDFSubstFont` at launch; every line `Loading CIDFont X substitute from P` must point P to
//! a copy ([`check_cid`]).
//!
//! Symbol fonts of the reference: the Type 1 programs `Symbol` and `ZapfDingbats` of the engine —
//! copies `fonts/<sha256>.pfa` with a sum before each run; the map with their lines is a separate
//! file `fontmap-<sha256 of its text>.map` ([`prepare_with`]), the former Liberation map is not
//! touched. In the recipe key — the pairs 'name — SHA-256' ([`symbol_key`]); the `Loading font`
//! lines of these names are checked by [`check`].
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use crate::{Error, hex, sha256};

/// Text of the engine's map: lines 'name file', `#` is a comment.
pub const FONTMAP: &str = include_str!("../../ifpdf-content/data/fontmap.txt");

macro_rules! file {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!("../../ifpdf-font/fonts/liberation-2.1.5/", $name)),
        )
    };
}

/// Files of the map: the same bytes as embedded in the engine.
const FILES: [(&str, &[u8]); 12] = [
    file!("LiberationSans-Regular.ttf"),
    file!("LiberationSans-Bold.ttf"),
    file!("LiberationSans-Italic.ttf"),
    file!("LiberationSans-BoldItalic.ttf"),
    file!("LiberationSerif-Regular.ttf"),
    file!("LiberationSerif-Bold.ttf"),
    file!("LiberationSerif-Italic.ttf"),
    file!("LiberationSerif-BoldItalic.ttf"),
    file!("LiberationMono-Regular.ttf"),
    file!("LiberationMono-Bold.ttf"),
    file!("LiberationMono-Italic.ttf"),
    file!("LiberationMono-BoldItalic.ttf"),
];

/// Map line: name, file, its SHA-256.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub name: &'static str,
    pub file: &'static str,
    pub sha256: [u8; 32],
}

/// Map lines in file order; a file without bytes is skipped (the test
/// [`tests::every_name_has_a_file`] catches it).
pub fn entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let sums: Vec<(&str, [u8; 32])> = FILES
            .iter()
            .map(|(file, bytes)| (*file, sha256(bytes)))
            .collect();
        FONTMAP
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split_once(' '))
            .filter_map(|(name, file)| {
                let file = file.trim();
                let (file, sha256) = sums.iter().find(|(f, _)| *f == file)?;
                Some(Entry {
                    name: name.trim(),
                    file,
                    sha256: *sha256,
                })
            })
            .collect()
    })
}

/// Canonical text of the map for the recipe key: 'name sha256' per line.
pub fn canonical() -> String {
    entries()
        .iter()
        .map(|e| format!("{} {}\n", e.name, hex(&e.sha256)))
        .collect()
}

/// Map key: sha256 of the canonical text.
pub fn key() -> String {
    hex(&sha256(canonical().as_bytes()))
}

/// A PostScript string: `(`, `)` and `\` are escaped.
fn ps_string(path: &Path) -> String {
    let mut out = String::from("(");
    for c in path.to_string_lossy().chars() {
        if matches!(c, '(' | ')' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push(')');
    out
}

/// Pairs 'map name — path of the copy'.
pub type Named = Vec<(&'static str, PathBuf)>;

/// Name of a temporary file next to `name`: its own for each call — threads of one process prepare
/// the cache at the same time.
fn temp_name(name: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(".{name}.{}.{n}", std::process::id())
}

fn io_error(path: &Path, e: std::io::Error) -> Error {
    Error::new("cache", format!("{}: {e}", path.display()))
}

/// Writes `bytes` to `path` through `temp` and a rename. Several threads or processes may write the
/// same content to the same `path` at once: on Windows a rename over a file that another one is
/// replacing or reading is refused ("Access is denied"), and so may be a read of it. So the content
/// of `path` decides, not the rename, and a refusal is tried again for up to a second.
fn store(temp: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    const TRIES: u32 = 50;
    let mut tries = 0;
    let result = loop {
        let placed = fs::write(temp, bytes).and_then(|()| fs::rename(temp, path));
        let held = fs::read(path);
        if held.as_ref().is_ok_and(|held| held == bytes) {
            break Ok(());
        }
        tries += 1;
        if tries == TRIES {
            break Err(match placed.and(held) {
                Err(e) => e,
                Ok(_) => std::io::Error::other("the content written does not match"),
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let _ = fs::remove_file(temp);
    result
}

/// Copy of `bytes` with the sum `sum` in `<dir>/<sha256>.<ext>`: the sum is checked, a damaged one
/// is written anew. `what` is the name in the error.
fn copy(dir: &Path, bytes: &[u8], sum: &[u8; 32], ext: &str, what: &str) -> Result<PathBuf, Error> {
    let path = dir.join(format!("{}.{ext}", hex(sum)));
    let fresh = fs::read(&path).is_ok_and(|have| sha256(&have) == *sum);
    if !fresh {
        if sha256(bytes) != *sum {
            return Err(Error::new(
                "cache",
                format!("font copy {what}: the sum does not match"),
            ));
        }
        store(&dir.join(temp_name(&hex(sum))), &path, bytes).map_err(|e| io_error(&path, e))?;
    }
    Ok(path)
}

/// TTF copies of the map and the map file in `<cache root>/fonts/`; the sum of each copy is checked
/// (a damaged one is written anew). Returns the path of the map file and the pairs 'name — path of
/// the copy'.
pub fn prepare(root: &Path) -> Result<(PathBuf, Named), Error> {
    prepare_with(root, &[])
}

/// [`prepare`] with the lines of the symbol fonts `symbols`: their copies — `fonts/<sha256>.pfa`
/// with a sum, the map — `fontmap-<sha256 of its text>.map`, the pairs 'name — path of the copy' —
/// at the end. An empty list — the former map, path and pairs.
pub fn prepare_with(root: &Path, symbols: &[SymbolFont]) -> Result<(PathBuf, Named), Error> {
    let io = io_error;
    let dir = root.join("fonts");
    fs::create_dir_all(&dir).map_err(|e| io(&dir, e))?;
    let mut copies: Vec<(&'static str, PathBuf)> = Vec::new();
    for (file, bytes) in FILES {
        let path = copy(&dir, bytes, &sha256(bytes), "ttf", &format!("карты {file}"))?;
        copies.push((file, path));
    }
    let mut text = String::from("% Карта gsref (бриф S1-18, Р13): копии Liberation 2.1.5.\n");
    let mut named = Vec::new();
    for entry in entries() {
        let Some((_, path)) = copies.iter().find(|(f, _)| *f == entry.file) else {
            continue;
        };
        text.push_str(&format!("/{} {} ;\n", entry.name, ps_string(path)));
        named.push((entry.name, path.clone()));
    }
    let stem = if symbols.is_empty() {
        let short: String = key().chars().take(16).collect();
        format!("fontmap-{short}")
    } else {
        text.push_str("% Символьные шрифты (бриф S1-74, Р6): копии программ Type 1 движка.\n");
        for font in symbols {
            let what = format!("of the symbolic {}", font.name);
            let path = copy(&dir, &font.bytes, &font.sha256, "pfa", &what)?;
            text.push_str(&format!("/{} {} ;\n", font.name, ps_string(&path)));
            named.push((font.name, path));
        }
        format!("fontmap-{}", hex(&sha256(text.as_bytes())))
    };
    let map = dir.join(format!("{stem}.map"));
    if fs::read_to_string(&map).ok().as_deref() != Some(text.as_str()) {
        store(&dir.join(temp_name(&stem)), &map, text.as_bytes()).map_err(|e| io(&map, e))?;
    }
    Ok((map, named))
}

/// Symbol font of the reference map: the map name (`Symbol`, `ZapfDingbats`), the bytes of the Type
/// 1 program (`.pfa`) and their SHA-256. Equality and form — by name and sum: only they are in the
/// recipe key.
#[derive(Clone)]
pub struct SymbolFont {
    name: &'static str,
    sha256: [u8; 32],
    bytes: Arc<[u8]>,
}

impl SymbolFont {
    pub fn new(name: &'static str, bytes: Arc<[u8]>) -> Self {
        Self {
            name,
            sha256: sha256(&bytes),
            bytes,
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }
}

impl PartialEq for SymbolFont {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.sha256 == other.sha256
    }
}

impl Eq for SymbolFont {}

impl fmt::Debug for SymbolFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SymbolFont({} {})", self.name, hex(&self.sha256))
    }
}

/// Key of the symbol fonts of the recipe: sha256 of the lines 'name sha256' in list order.
pub fn symbol_key(symbols: &[SymbolFont]) -> String {
    let text: String = symbols
        .iter()
        .map(|f| format!("{} {}\n", f.name, hex(&f.sha256)))
        .collect();
    hex(&sha256(text.as_bytes()))
}

/// TTF for substituting a non-embedded CID font of the side for the twin reference: the bytes
/// and their SHA-256. Equality and form — by sum: only it is in the recipe key.
#[derive(Clone)]
pub struct CidFont {
    sha256: [u8; 32],
    bytes: Arc<[u8]>,
}

impl CidFont {
    pub fn new(bytes: Arc<[u8]>) -> Self {
        Self {
            sha256: sha256(&bytes),
            bytes,
        }
    }

    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }
}

impl PartialEq for CidFont {
    fn eq(&self, other: &Self) -> bool {
        self.sha256 == other.sha256
    }
}

impl Eq for CidFont {}

impl fmt::Debug for CidFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CidFont({})", hex(&self.sha256))
    }
}

/// Copy of the TTF of the CID substitution in `<cache root>/fonts/<sha256>.ttf` (as for the map
/// fonts): the sum is checked before each gs run. Returns the path of the copy.
pub fn prepare_cid(root: &Path, font: &CidFont) -> Result<PathBuf, Error> {
    let dir = root.join("fonts");
    fs::create_dir_all(&dir).map_err(|e| io_error(&dir, e))?;
    copy(
        &dir,
        &font.bytes,
        &font.sha256,
        "ttf",
        "of the CID substitution",
    )
}

/// Line `Loading CIDFont X substitute from P` (gs with `-sCIDFSubstFont`): name and path.
///
pub fn loading_cid(line: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let rest = line.strip_prefix(b"Loading CIDFont ")?;
    let rest = rest.strip_suffix(b"\r").unwrap_or(rest);
    let (name, path) = split_last(rest, b" substitute from ")?;
    Some((name.to_vec(), path.to_vec()))
}

/// Check of the gs output for the twin: every substitution of a CID font is from the copy `copy`.
/// `Err` — the name of the first substitution not from the copy (without the path).
pub fn check_cid(loaded: &[(Vec<u8>, Vec<u8>)], copy: &Path) -> Result<(), String> {
    match loaded
        .iter()
        .find(|(_, path)| path.as_slice() != copy.to_string_lossy().as_bytes())
    {
        Some((name, _)) => Err(format!(
            "gs substituted the CID font /{} not from the cache copy",
            String::from_utf8_lossy(name)
        )),
        None => Ok(()),
    }
}

/// Line `Loading font X (or substitute) from P` (or `Loading font X from P`): name and path.
pub fn loading(line: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let rest = line.strip_prefix(b"Loading font ")?;
    let rest = rest.strip_suffix(b"\r").unwrap_or(rest);
    let (name, path) =
        split_last(rest, b" (or substitute) from ").or_else(|| split_last(rest, b" from "))?;
    Some((name.to_vec(), path.to_vec()))
}

fn split_last<'a>(text: &'a [u8], sep: &[u8]) -> Option<(&'a [u8], &'a [u8])> {
    let at = text.windows(sep.len()).rposition(|w| w == sep)?;
    Some((text.get(..at)?, text.get(at + sep.len()..)?))
}

/// Check of the gs output: every load of a map name is from its copy. `Err` — the name of the first
/// load not from a copy (without the path: the path may hold the gs distribution).
pub fn check(loaded: &[(Vec<u8>, Vec<u8>)], named: &[(&str, PathBuf)]) -> Result<(), String> {
    for (name, path) in loaded {
        let Some((_, want)) = named.iter().find(|(n, _)| n.as_bytes() == name.as_slice()) else {
            continue;
        };
        if path.as_slice() != want.to_string_lossy().as_bytes() {
            return Err(format!(
                "gs took the map font /{} not from the cache copy",
                String::from_utf8_lossy(name)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each map name — to its own file; there are 12 files, all in the map.
    #[test]
    fn every_name_has_a_file() {
        let lines = FONTMAP
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .count();
        assert_eq!(entries().len(), lines);
        for (file, _) in FILES {
            assert!(entries().iter().any(|e| e.file == file), "{file}");
        }
        assert!(entries().iter().any(|e| e.name == "Helvetica"));
    }

    /// Copies and map: sums, Fontmap syntax, a damaged copy is written anew; the key does not
    /// depend on the cache root.
    #[test]
    fn prepare_copies_and_map() {
        let root = std::env::temp_dir().join(format!("gsref-fonts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (map, named) = prepare(&root).unwrap();
        let text = fs::read_to_string(&map).unwrap();
        assert!(
            text.lines()
                .skip(1)
                .all(|l| l.starts_with('/') && l.ends_with(") ;"))
        );
        assert_eq!(named.len(), entries().len());
        let (_, helvetica) = named.iter().find(|(n, _)| *n == "Helvetica").unwrap();
        fs::write(helvetica, b"broken").unwrap();
        let (again, named2) = prepare(&root).unwrap();
        assert_eq!(again, map);
        assert_eq!(named2, named);
        let bytes = fs::read(helvetica).unwrap();
        assert_eq!(
            hex(&sha256(&bytes)),
            helvetica.file_stem().unwrap().to_string_lossy()
        );
        assert_eq!(key().len(), 64);
        fs::remove_dir_all(&root).unwrap();
    }

    /// Symbol fonts: without them the map and path are the former ones; with them — the map
    /// `fontmap-<sha256 of the text>.map` next to it, the former one is untouched; the copy —
    /// `<sha256>.pfa` with a sum, a damaged one is written anew; the line `Loading font Symbol` is
    /// checked against the copy.
    #[test]
    fn symbolic_copies_and_map() {
        let root = std::env::temp_dir().join(format!("gsref-fonts-sym-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (plain, plain_named) = prepare(&root).unwrap();
        let plain_text = fs::read_to_string(&plain).unwrap();
        let short: String = key().chars().take(16).collect();
        assert_eq!(
            plain,
            root.join("fonts").join(format!("fontmap-{short}.map"))
        );
        assert_eq!(
            prepare_with(&root, &[]).unwrap(),
            (plain.clone(), plain_named.clone())
        );

        let font = SymbolFont::new("Symbol", Arc::from(&b"%!PS-AdobeFont-1.0: X"[..]));
        let (map, named) = prepare_with(&root, std::slice::from_ref(&font)).unwrap();
        let text = fs::read_to_string(&map).unwrap();
        assert_ne!(map, plain);
        assert_eq!(
            map.file_name().unwrap().to_string_lossy(),
            format!("fontmap-{}.map", hex(&sha256(text.as_bytes())))
        );
        assert_eq!(fs::read_to_string(&plain).unwrap(), plain_text);
        let copy = root
            .join("fonts")
            .join(format!("{}.pfa", hex(&font.sha256())));
        assert!(text.starts_with(&plain_text));
        assert!(text.ends_with(&format!("/Symbol {} ;\n", ps_string(&copy))));
        assert_eq!(named[..plain_named.len()], plain_named[..]);
        assert_eq!(named[plain_named.len()..], [("Symbol", copy.clone())]);

        fs::write(&copy, b"broken").unwrap();
        assert_eq!(
            prepare_with(&root, std::slice::from_ref(&font)).unwrap().0,
            map
        );
        assert_eq!(fs::read(&copy).unwrap(), b"%!PS-AdobeFont-1.0: X");

        let ours = vec![(
            b"Symbol".to_vec(),
            copy.to_string_lossy().as_bytes().to_vec(),
        )];
        assert!(check(&ours, &named).is_ok());
        let theirs = vec![(b"Symbol".to_vec(), b"/gs/Resource/Font/S".to_vec())];
        assert!(check(&theirs, &named).is_err());
        assert!(check(&theirs, &plain_named).is_ok());
        fs::remove_dir_all(&root).unwrap();
    }

    /// Threads of one process prepare an empty cache at the same time: each has its own temporary
    /// file, all get the same map.
    #[test]
    fn prepare_in_parallel() {
        let root = std::env::temp_dir().join(format!("gsref-fonts-par-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let results: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| prepare(&root))).collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let first = results[0].as_ref().unwrap().clone();
        for result in &results {
            assert_eq!(result.as_ref().unwrap(), &first);
        }
        fs::remove_dir_all(&root).unwrap();
    }

    /// `Loading font` lines: name and path; a load of a map name not from the copy is a refusal, a
    /// name not from the map is not checked.
    #[test]
    fn loading_lines() {
        assert_eq!(
            loading(b"Loading font Helvetica (or substitute) from /c/fonts/a.ttf"),
            Some((b"Helvetica".to_vec(), b"/c/fonts/a.ttf".to_vec()))
        );
        assert_eq!(
            loading(b"Loading font Arial,Bold from /x y/b.ttf"),
            Some((b"Arial,Bold".to_vec(), b"/x y/b.ttf".to_vec()))
        );
        assert_eq!(loading(b"Loading NimbusSans font from x"), None);
        let named = vec![("Helvetica", PathBuf::from("/c/fonts/a.ttf"))];
        let ours = vec![(b"Helvetica".to_vec(), b"/c/fonts/a.ttf".to_vec())];
        assert!(check(&ours, &named).is_ok());
        let theirs = vec![(b"Helvetica".to_vec(), b"/elsewhere/h.ttf".to_vec())];
        assert!(check(&theirs, &named).is_err());
        let other = vec![(b"FooBar".to_vec(), b"/elsewhere/f.ttf".to_vec())];
        assert!(check(&other, &named).is_ok());
    }

    /// CID substitution: lines `Loading CIDFont … substitute from P` — name and path; any
    /// substitution not from the copy is a refusal; the copy — `<sha256>.ttf` with a sum, a damaged
    /// one is written anew; equality of fonts — by sum.
    #[test]
    fn cid_substitute_copy_and_lines() {
        assert_eq!(
            loading_cid(b"Loading CIDFont SimHei substitute from /c/fonts/c.ttf\r"),
            Some((b"SimHei".to_vec(), b"/c/fonts/c.ttf".to_vec()))
        );
        assert_eq!(
            loading_cid(b"Loading font SimHei (or substitute) from x"),
            None
        );
        assert_eq!(loading(b"Loading CIDFont SimHei substitute from x"), None);
        let copy = PathBuf::from("/c/fonts/c.ttf");
        let ours = vec![
            (b"SimHei".to_vec(), b"/c/fonts/c.ttf".to_vec()),
            (b"Gulim".to_vec(), b"/c/fonts/c.ttf".to_vec()),
        ];
        assert!(check_cid(&ours, &copy).is_ok());
        assert!(check_cid(&[], &copy).is_ok());
        let mut theirs = ours.clone();
        theirs.push((b"Gulim".to_vec(), b"/gs/DroidSansFallback.ttf".to_vec()));
        assert!(check_cid(&theirs, &copy).is_err());

        let root = std::env::temp_dir().join(format!("gsref-fonts-cid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let font = CidFont::new(Arc::from(&b"ttf bytes"[..]));
        let path = prepare_cid(&root, &font).unwrap();
        assert_eq!(
            path,
            root.join("fonts")
                .join(format!("{}.ttf", hex(&font.sha256())))
        );
        fs::write(&path, b"broken").unwrap();
        assert_eq!(prepare_cid(&root, &font).unwrap(), path);
        assert_eq!(fs::read(&path).unwrap(), b"ttf bytes");
        assert_eq!(font, CidFont::new(Arc::from(&b"ttf bytes"[..])));
        assert_ne!(font, CidFont::new(Arc::from(&b"other"[..])));
        fs::remove_dir_all(&root).unwrap();
    }
}
