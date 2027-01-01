//! One TIFF for all pages of the run: the page of the joined file against the file of `%d`, the
//! refusals that stay, no file after an error.
mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::onebit::{Tiff, tiff};
use common::{bin, call, dir, sizes_pdf, synth};

/// The output files `<stem>*.tif` by name.
fn files(d: &Path, stem: &str) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(d).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if name.starts_with(stem) && name.ends_with(".tif") {
            found.insert(name, std::fs::read(path).unwrap());
        }
    }
    found
}

/// The exit code and the stderr of a run in `d`.
fn run(d: &Path, device: &str, args: &[&str]) -> (Option<i32>, String) {
    let device = format!("-sDEVICE={device}");
    let out = call(&bin(), &[&["-q", &device][..], args].concat(), d);
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into(),
    )
}

/// The directories of a classic file in their order: each by the reader of a one-page file, on a
/// copy whose header points to it.
fn pages(file: &[u8]) -> Vec<Tiff> {
    let u32_at = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    assert_eq!(&file[..4], b"II\x2a\x00", "a classic file");
    let mut found = Vec::new();
    let mut at = u32_at(4);
    while at != 0 {
        let mut copy = file.to_vec();
        copy[4..8].copy_from_slice(&at.to_le_bytes());
        found.push(tiff(&copy));
        let at_dir = at as usize;
        let entries = u16::from_le_bytes([file[at_dir], file[at_dir + 1]]);
        at = u32_at(at_dir + 2 + 12 * usize::from(entries));
    }
    found
}

/// Page k of `x.tif` is file k of `x%d.tif`: the strips and the tags, but for the offsets of the
/// strips and the two tags of a page; the pages are counted over both inputs.
#[test]
fn page_of_the_file_is_the_file_of_the_page() {
    let d = dir("s1346_pages");
    synth(&d);
    for (device, keys) in [
        ("tiff32nc", &["-sCompression=lzw"][..]),
        ("tiffscaled4", &[]),
        ("tiff24nc", &[]),
        ("tiffscaled", &[]),
    ] {
        for out in ["x.tif", "n%d.tif"] {
            let args = [keys, &["-r20", "-o", out, "three.pdf", "one.pdf"]].concat();
            let (code, err) = run(&d, device, &args);
            assert_eq!(code, Some(0), "{device} {out}: {err}");
        }
        let joined = files(&d, "x");
        assert_eq!(joined.len(), 1, "{device}: {:?}", joined.keys());
        let joined = pages(&joined["x.tif"]);
        let single = files(&d, "n");
        assert_eq!((joined.len(), single.len()), (4, 4), "{device}");
        for (k, (mut page, file)) in joined.into_iter().zip(single.values()).enumerate() {
            let mut file = tiff(file);
            assert!(page.strips == file.strips, "{device}, page {k}: strips");
            assert_eq!(page.tags.remove(&254), Some(vec![2]), "{device}, page {k}");
            let number = Some(vec![k as u64, 4]);
            assert_eq!(page.tags.remove(&297), number, "{device}, page {k}");
            page.tags.remove(&273);
            file.tags.remove(&273);
            assert_eq!(page.tags, file.tags, "{device}, page {k}");
        }
    }
}

/// One page in all takes the path of today: the bytes of the file of `%d`.
#[test]
fn one_page_is_the_file_of_the_page() {
    let d = dir("s1346_one");
    synth(&d);
    for device in ["tiff32nc", "tiff24nc"] {
        for out in ["x.tif", "n%d.tif"] {
            let (code, err) = run(&d, device, &["-r20", "-o", out, "one.pdf"]);
            assert_eq!(code, Some(0), "{device} {out}: {err}");
        }
        assert!(
            files(&d, "x")["x.tif"] == files(&d, "n")["n1.tif"],
            "{device}"
        );
    }
}

/// A page smaller than a pixel is no page of the file, neither by the directories nor by the
/// count of PageNumber.
#[test]
fn a_page_under_a_pixel_is_not_counted() {
    let d = dir("s1386_count");
    let sizes = [(72, 36), (2, 2), (72, 72)];
    std::fs::write(d.join("three.pdf"), sizes_pdf(&sizes)).unwrap();
    for device in ["tiff32nc", "tiff24nc"] {
        let (code, err) = run(&d, device, &["-r10", "-o", "x.tif", "three.pdf"]);
        assert_eq!(code, Some(0), "{device}: {err}");
        let numbers: Vec<_> = pages(&files(&d, "x")["x.tif"])
            .into_iter()
            .map(|page| page.tags[&297].clone())
            .collect();
        assert_eq!(numbers, [[0, 2], [1, 2]], "{device}");
    }
}

/// An error on page 2, a MediaBox without a width, after page 1 is written leaves no file with
/// page 1 in it.
#[test]
fn an_error_leaves_no_file() {
    let d = dir("s1346_error");
    std::fs::write(d.join("small.pdf"), sizes_pdf(&[(72, 36), (0, 36)])).unwrap();
    for device in ["tiff32nc", "tiff24nc"] {
        let (code, err) = run(&d, device, &["-r10", "-o", "x.tif", "small.pdf"]);
        assert_eq!(code, Some(1), "{device}: {err}");
        assert!(err.contains("Error: pdf.malformed: "), "{device}: {err}");
        let left = files(&d, "x");
        assert!(left.is_empty(), "{device}: {:?}", left.keys());
    }
}

/// A path that cannot be read back takes no joined file; the refusal comes before the render.
#[cfg(unix)]
#[test]
fn a_device_file_is_refused() {
    let d = dir("s1346_null");
    std::fs::write(d.join("three.pdf"), common::pdf(&["", "", ""])).unwrap();
    let (code, err) = run(&d, "tiff32nc", &["-r20", "-o", "/dev/null", "three.pdf"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("Error: output.template: "), "{err}");
}

/// A target that is no file takes the finished bytes: a named pipe is written through and stays,
/// also after a run that fails; `/dev/null` is no full volume; two pages go to a descriptor that
/// leads to a regular file.
#[cfg(unix)]
#[test]
fn one_page_into_a_pipe() {
    use std::os::unix::fs::FileTypeExt as _;
    let d = dir("s1438_pipe");
    synth(&d);
    let bad = common::raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R >>".to_owned(),
        "7".to_owned(),
    ]);
    std::fs::write(d.join("bad.pdf"), bad).unwrap();
    let fifo = d.join("fifo");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    assert!(made.unwrap().success());
    let is_pipe = || {
        let found = std::fs::symlink_metadata(&fifo);
        found.is_ok_and(|found| found.file_type().is_fifo())
    };
    let ok = |args: &[&str]| {
        let (code, err) = run(&d, "tiff32nc", &[&["-r20"][..], args].concat());
        assert_eq!(code, Some(0), "{args:?}: {err}");
    };
    // A failed run opens no pipe, so the reader waits on for the next one.
    let reader = std::thread::spawn({
        let fifo = fifo.clone();
        move || std::fs::read(fifo)
    });
    let (code, err) = run(&d, "tiff32nc", &["-r20", "-o", "fifo", "bad.pdf"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(is_pipe(), "the pipe after a failed run");
    ok(&["-o", "one.tif", "one.pdf"]);
    let (code, err) = run(&d, "tiff32nc", &["-r20", "-o", "fifo", "one.pdf"]);
    // A run that never opened the pipe leaves its reader waiting: only then is it not joined.
    assert_eq!(code, Some(0), "{err}");
    assert!(is_pipe(), "the pipe after a run");
    let read = reader.join().unwrap().unwrap();
    assert!(read == std::fs::read(d.join("one.tif")).unwrap(), "bytes");

    ok(&["-o", "/dev/null", "one.pdf"]);

    ok(&["-o", "two.tif", "one.pdf", "one.pdf"]);
    let target = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(d.join("stdin.tif"))
        .unwrap();
    let status = std::process::Command::new(bin())
        .args(["-q", "-sDEVICE=tiff32nc", "-r20", "-o", "/dev/fd/0"])
        .args(["one.pdf", "one.pdf"])
        .current_dir(&d)
        .stdin(target)
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    let read = |name: &str| std::fs::read(d.join(name)).unwrap();
    assert!(read("stdin.tif") == read("two.tif"), "the descriptor");
}
