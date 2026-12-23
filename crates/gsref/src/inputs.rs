//! List of inputs and the input store.
//!
//! The list is a TSV, lines `path[\tlabel[\tpages[\ttags[\tsha256]]]]`; lines with `#` and extra
//! columns are skipped, so `baseline.tsv` serves as a list. An input is copied to the store as
//! `<sha256>.pdf`; if sha256 is given and the file is in the store, the source path is not read.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{Error, Input, hex, parse_sha256, sha256};

/// A line of the list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    /// Line number in the file, from 1.
    pub line: usize,
    pub path: PathBuf,
    pub label: Option<String>,
    pub pages: Vec<u32>,
    pub tags: Vec<String>,
    pub sha256: Option<[u8; 32]>,
}

impl Row {
    /// Name of the line in the report: the label, otherwise the path.
    pub fn name(&self) -> String {
        self.label
            .clone()
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

/// The largest number of pages of one line.
const MAX_PAGES: usize = 10_000;

/// Parsing the list. A relative path is from the directory of the list.
pub fn parse_list(text: &str, base: &Path) -> Result<Vec<Row>, Error> {
    let mut rows = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line_no = number + 1;
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = |what: &str| Error::new("args", format!("list, line {line_no}: {what}"));
        let mut columns = line.split('\t');
        let path = columns.next().unwrap_or_default();
        if path.is_empty() {
            return Err(bad("empty path"));
        }
        let label = columns.next().filter(|s| !s.is_empty()).map(str::to_string);
        let pages = parse_pages(columns.next().unwrap_or_default()).map_err(|e| bad(&e))?;
        let tags = columns
            .next()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect();
        let sha256 = match columns.next().unwrap_or_default() {
            "" => None,
            text => Some(parse_sha256(text).ok_or_else(|| bad("sha256 is not 64 digits"))?),
        };
        rows.push(Row {
            line: line_no,
            path: base.join(path),
            label,
            pages,
            tags,
            sha256,
        });
    }
    Ok(rows)
}

/// `1` (default) or `1-3,5`.
pub fn parse_pages(text: &str) -> Result<Vec<u32>, String> {
    if text.trim().is_empty() {
        return Ok(vec![1]);
    }
    let mut pages = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        let number = |s: &str| {
            s.trim()
                .parse::<u32>()
                .ok()
                .filter(|&n| n >= 1)
                .ok_or_else(|| format!("page '{s}'"))
        };
        let (first, last) = match part.split_once('-') {
            Some((a, b)) => (number(a)?, number(b)?),
            None => {
                let n = number(part)?;
                (n, n)
            }
        };
        if first > last {
            return Err(format!("range '{part}'"));
        }
        for page in first..=last {
            if pages.len() >= MAX_PAGES {
                return Err(format!("больше {MAX_PAGES} страниц"));
            }
            pages.push(page);
        }
    }
    Ok(pages)
}

/// Input store `<directory>/<sha256>.pdf`.
#[derive(Debug)]
pub struct Store {
    pub dir: PathBuf,
    counter: AtomicU64,
}

/// Result of looking up an input.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Resolved {
    Ready(Input),
    /// The sha256 of the source file ≠ the column of the list, and the store has no input
    /// (`input.changed`).
    Changed {
        actual: [u8; 32],
    },
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self, Error> {
        fs::create_dir_all(dir)
            .map_err(|e| Error::new("inputs", format!("{}: {e}", dir.display())))?;
        let dir = fs::canonicalize(dir)
            .map_err(|e| Error::new("inputs", format!("{}: {e}", dir.display())))?;
        if dir.to_string_lossy().contains(['%', ':']) {
            return Err(Error::new(
                "args",
                format!("the input store path has `%` or `:`: {}", dir.display()),
            ));
        }
        Ok(Self {
            dir,
            counter: AtomicU64::new(0),
        })
    }

    pub fn path_of(&self, sha: &[u8; 32]) -> PathBuf {
        self.dir.join(format!("{}.pdf", hex(sha)))
    }

    /// Find the input of a line in the store or put it there.
    pub fn resolve(&self, row: &Row) -> Result<Resolved, Error> {
        let ready = |sha: [u8; 32], path: PathBuf| {
            Resolved::Ready(Input {
                path,
                label: row.label.clone(),
                sha256: sha,
                tags: row.tags.clone(),
            })
        };
        if let Some(sha) = row.sha256 {
            let stored = self.path_of(&sha);
            if stored.is_file() {
                let bytes = fs::read(&stored)
                    .map_err(|e| Error::new("inputs", format!("{}: {e}", stored.display())))?;
                if sha256(&bytes) != sha {
                    return Err(Error::new(
                        "inputs",
                        format!("input store: {} is not equal to its name", stored.display()),
                    ));
                }
                return Ok(ready(sha, stored));
            }
        }
        let bytes = fs::read(&row.path).map_err(|e| {
            Error::new(
                "args",
                format!("list, line {}: {}: {e}", row.line, row.path.display()),
            )
        })?;
        let actual = sha256(&bytes);
        if row.sha256.is_some_and(|sha| sha != actual) {
            return Ok(Resolved::Changed { actual });
        }
        let stored = self.path_of(&actual);
        if stored.is_file() {
            // The copy in the store is checked even without the sha256 column.
            //
            let copy = fs::read(&stored)
                .map_err(|e| Error::new("inputs", format!("{}: {e}", stored.display())))?;
            if sha256(&copy) != actual {
                return Err(Error::new(
                    "inputs",
                    format!("input store: {} is not equal to its name", stored.display()),
                ));
            }
        } else {
            let n = self.counter.fetch_add(1, Ordering::Relaxed);
            let temp = self.dir.join(format!(".tmp-{}-{n}", std::process::id()));
            fs::write(&temp, &bytes)
                .and_then(|()| fs::rename(&temp, &stored))
                .map_err(|e| {
                    let _ = fs::remove_file(&temp);
                    Error::new("inputs", format!("{}: {e}", stored.display()))
                })?;
        }
        Ok(ready(actual, stored))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_columns() {
        let sha = "d026a2e6eec667c3ba074808112a48a26dffddf0f22e85f5ecd203535923be3d";
        let text = format!(
            "# комментарий\n/a b/c.pdf\tc001\t1\t\t{sha}\t1\t500\n\nrel.pdf\nx.pdf\tm\t1-3,5\tt1, t2\n"
        );
        let rows = parse_list(&text, Path::new("/base")).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].path, PathBuf::from("/a b/c.pdf"));
        assert_eq!(rows[0].label.as_deref(), Some("c001"));
        assert_eq!(rows[0].pages, [1]);
        assert_eq!(rows[0].sha256.map(|s| hex(&s)), Some(sha.to_string()));
        assert_eq!(rows[1].path, PathBuf::from("/base/rel.pdf"));
        assert_eq!(
            (rows[1].label.clone(), rows[1].pages.clone()),
            (None, vec![1])
        );
        assert_eq!(rows[2].pages, [1, 2, 3, 5]);
        assert_eq!(rows[2].tags, ["t1", "t2"]);
        assert!(parse_list("x\tl\t0\n", Path::new("/")).is_err());
        assert!(parse_list("x\tl\t3-1\n", Path::new("/")).is_err());
        assert!(parse_list("x\tl\t1\t\tabc\n", Path::new("/")).is_err());
        assert!(parse_pages("1-100000").is_err());
    }

    #[test]
    fn stored_copy_is_checked_without_sha_column() {
        let dir = std::env::temp_dir().join(format!("gsref-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("a.pdf");
        fs::write(&source, b"%PDF-1.7 a").unwrap();
        // The store is assembled without `Store::open`: the test checks `resolve`, and `open`
        // forbids `:` in the path, which is always present on Windows (`C:`).
        let store = Store {
            dir: dir.join("store"),
            counter: AtomicU64::new(0),
        };
        fs::create_dir_all(&store.dir).unwrap();
        let row = Row {
            line: 1,
            path: source,
            label: None,
            pages: vec![1],
            tags: Vec::new(),
            sha256: None,
        };
        let Resolved::Ready(input) = store.resolve(&row).unwrap() else {
            panic!()
        };
        assert!(store.resolve(&row).is_ok());
        fs::write(&input.path, b"%PDF-1.7 b").unwrap();
        assert!(store.resolve(&row).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
