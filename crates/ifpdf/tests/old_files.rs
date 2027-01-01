//! The files an earlier run left at the targets: a run that fails leaves them as they were, a run
//! that succeeds replaces them whole. One row for each way a file is made.
//!
mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::{bin, call, dir, raw_pdf, stream};

/// The device and the name of the output.
const WAYS: [(&str, &str); 6] = [
    ("tiff32nc", "p%d.tif"),
    ("tiffsep", "p%d.tif"),
    ("tiff32nc", "all.tif"),
    ("tiff24nc", "all.tif"),
    ("png16m", "p%d.png"),
    ("txtwrite", "p%d.txt"),
];

/// Two pages with a fill and a word; `second` is `/Contents` of page 2 and what follows it.
fn two(second: &str) -> Vec<u8> {
    let page = |contents: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents {contents} /Resources \
             << /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>"
        )
    };
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        page("5 0 R"),
        page(second),
        stream(
            "",
            "0 0.5 1 0 k 4 4 9 9 re f BT /F 12 Tf 20 10 Td (one) Tj ET",
        ),
        stream(
            "",
            "1 0.5 0 0 k 9 9 9 9 re f BT /F 12 Tf 20 10 Td (two) Tj ET",
        ),
        "7".to_owned(),
    ])
}

/// The folder `d/name`, with the files `old` alone in it.
fn folder(d: &Path, name: &str, old: &BTreeMap<String, Vec<u8>>) -> PathBuf {
    let folder = d.join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("folder");
    for (name, bytes) in old {
        std::fs::write(folder.join(name), bytes).expect("an old file");
    }
    folder
}

fn files(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let entries = std::fs::read_dir(folder).expect("folder");
    let read = |path: PathBuf| {
        let name = path.file_name().expect("a name").to_string_lossy();
        (name.into_owned(), std::fs::read(&path).expect("a file"))
    };
    entries
        .map(|entry| read(entry.expect("an entry").path()))
        .collect()
}

/// The exit code of `input` on `way` in `folder`, and the stderr.
fn run((device, output): (&str, &str), folder: &Path, input: &str) -> (Option<i32>, String) {
    let device = format!("-sDEVICE={device}");
    let input = format!("../{input}");
    let args = ["-q", "-r20", &device, "-o", output, &input];
    let done = call(&bin(), &args, folder);
    let err = String::from_utf8_lossy(&done.stderr).into_owned();
    (done.status.code(), err)
}

/// The files of the good input on `way` in an empty folder, and old files at every one of their
/// names, each longer than the new one.
fn new_and_old(d: &Path, way: (&str, &str)) -> [BTreeMap<String, Vec<u8>>; 2] {
    let fresh = folder(d, "fresh", &BTreeMap::new());
    let (code, err) = run(way, &fresh, "good.pdf");
    assert_eq!(code, Some(0), "{way:?}: {err}");
    let new = files(&fresh);
    assert!(!new.is_empty(), "{way:?}");
    let old = new.iter().map(|(name, bytes)| {
        let old = format!("old {name} ").repeat(bytes.len() / 8 + 9);
        (name.clone(), old.into_bytes())
    });
    let old = old.collect();
    [new, old]
}

/// Page 2 cannot be read: exit 1, the old bytes at every target, and no other name in the folder.
/// `tiffsep` reads the inks of every page before the first file is made, so its page 2 is one the
/// render refuses, by the size of its raster.
#[test]
fn a_failed_run_keeps_the_old_files() {
    let d = dir("s1438_failed");
    std::fs::write(d.join("good.pdf"), two("6 0 R")).expect("input");
    std::fs::write(d.join("bad.pdf"), two("7 0 R")).expect("input");
    std::fs::write(d.join("huge.pdf"), two("6 0 R /UserUnit 90000")).expect("input");
    let mut spoilt = Vec::new();
    for way in WAYS {
        let [_, old] = new_and_old(&d, way);
        let at = folder(&d, "old", &old);
        let bad = if way.0 == "tiffsep" {
            "huge.pdf"
        } else {
            "bad.pdf"
        };
        let (code, err) = run(way, &at, bad);
        assert_eq!(code, Some(1), "{way:?}: {err}");
        let left = files(&at);
        if left != old {
            spoilt.push((way, left.into_keys().collect::<Vec<_>>()));
        }
    }
    assert!(spoilt.is_empty(), "{spoilt:?}");
}

/// Over old files that are longer: the bytes of the same run into an empty folder.
#[test]
fn a_run_replaces_the_old_files() {
    let d = dir("s1438_replaced");
    std::fs::write(d.join("good.pdf"), two("6 0 R")).expect("input");
    for way in WAYS {
        let [new, old] = new_and_old(&d, way);
        let at = folder(&d, "old", &old);
        let (code, err) = run(way, &at, "good.pdf");
        assert_eq!(code, Some(0), "{way:?}: {err}");
        let left = files(&at);
        let same = left.keys().eq(new.keys());
        assert!(same, "{way:?}: {:?}", left.keys());
        assert!(left == new, "{way:?}: other bytes");
    }
}
