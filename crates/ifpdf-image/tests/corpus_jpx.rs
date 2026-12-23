//! Streams are written under the first 16 hex digits of their SHA-256 into `PDFE_JPX_OUT`, else
//! `<copy>/target/tmp/corpus_jpx` (`CARGO_TARGET_TMPDIR`); the output path goes to stderr, run with
//! `-- --no-capture` to see it. `cargo clean` and removing the worktree erase `target/`: for long
//! runs set `PDFE_JPX_OUT` outside it. The former layout (the streams `ifpdf-jpx/tests/hayro.rs`
//! reads) — `PDFE_JPX_OUT=<main checkout>/corpus-private/s117/jpx`. Corpus file names go to stderr
//! only. `#[ignore]`: needs the corpus and Homebrew. `cargo test --release -p ifpdf-image --test
//! corpus_jpx -- --ignored --no-capture`.
//!
//!
//!
//!

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Bytes, Entry, File, Limits, ObjId, Object};
use sha2::{Digest, Sha256};

/// Stand list of the main checkout.
fn stand_list() -> PathBuf {
    gsref::cli::main_checkout()
        .expect("main checkout")
        .join("corpus-private/s112/stand_list.txt")
}

/// Output folder: `PDFE_JPX_OUT`, else `<copy>/target/tmp/corpus_jpx`.
fn out_dir() -> PathBuf {
    std::env::var_os("PDFE_JPX_OUT").map_or_else(
        || Path::new(env!("CARGO_TARGET_TMPDIR")).join("corpus_jpx"),
        PathBuf::from,
    )
}

/// The `/ColorSpace` of the image stream: absent; present, not `Indexed`; `Indexed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Space {
    None,
    Plain,
    Indexed,
}

fn space(file: &File, dict: &ifpdf_cos::Dict) -> Space {
    let resolve = |object: &Object| match object {
        Object::Ref(id) => match file.get(*id) {
            Ok(Some(parsed)) => match &parsed.body {
                Body::Object(object) => object.clone(),
                Body::Stream(_) => Object::Null,
            },
            _ => Object::Null,
        },
        other => other.clone(),
    };
    match dict.get(b"ColorSpace").map(resolve) {
        None | Some(Object::Null) => Space::None,
        Some(Object::Array(items)) => match items.first().map(resolve) {
            Some(Object::Name(name)) if name.as_bytes() == b"Indexed" => Space::Indexed,
            _ => Space::Plain,
        },
        Some(_) => Space::Plain,
    }
}

/// The data before the codec and the `/ColorSpace` of every `/JPXDecode` stream of a file.
fn jpx_streams(bytes: Vec<u8>) -> Vec<(Vec<u8>, Space)> {
    let Ok(file) = File::open(Bytes::from(bytes), &Limits::default()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (&num, entry) in &file.index().entries {
        let r#gen = match entry {
            Entry::Direct { r#gen, .. } => *r#gen,
            Entry::Packed { .. } => 0,
            _ => continue,
        };
        let Ok(Some(parsed)) = file.get(ObjId { num, r#gen }) else {
            continue;
        };
        let Body::Stream(stream) = &parsed.body else {
            continue;
        };
        let mut data = Vec::new();
        let mut work = Work::new(1 << 30);
        let Ok(decoded) = file.decode(stream, 1 << 30, &mut work, |b| data.extend_from_slice(b))
        else {
            continue;
        };
        if decoded
            .image
            .is_some_and(|codec| codec.name.as_bytes() == b"JPXDecode")
        {
            out.push((data, space(&file, &stream.dict)));
        }
    }
    out
}

//
fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    let mut h: u64 = 1469598103934665603;
    for b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(1099511628211);
    }
    h
}

/// The fields of a harness row after the colour: the number of components and
/// 'prec:sgnd:alpha:w:h:fnv'.
fn ours(data: &[u8], raw_palette: bool) -> String {
    let options = ifpdf_jpx::Options {
        raw_palette,
        strict: true,
    };
    match ifpdf_jpx::decode(data, &ifpdf_jpx::Limits::default(), &options) {
        Ok(decoded) => {
            let mut line = decoded.planes.len().to_string();
            for (c, plane) in decoded.header.components.iter().zip(&decoded.planes) {
                line.push_str(&format!(
                    "\t{}:{}:{}:{}:{}:{:016x}",
                    c.precision,
                    u8::from(c.signed),
                    u8::from(c.alpha),
                    c.width,
                    c.height,
                    fnv(plane.iter().flat_map(|v| v.to_le_bytes()))
                ));
            }
            line
        }
        Err(_) => "error".to_string(),
    }
}

fn harness(dir: &Path) -> PathBuf {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/tasks/S1-17/method/jpx_ref.c");
    let out = dir.join("jpx_ref");
    let status = Command::new("cc")
        .args(["-O0", "-I/opt/homebrew/include/openjpeg-2.5"])
        .arg(&source)
        .args(["-L/opt/homebrew/lib", "-lopenjp2", "-o"])
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success(), "build {}", source.display());
    out
}

#[test]
#[ignore]
fn corpus_jpx_streams_match_homebrew() {
    if closed_absent("docs/tasks/S1-17/method/jpx_ref.c") {
        return;
    }
    let list_path = stand_list();
    let Ok(list) = std::fs::read_to_string(&list_path) else {
        eprintln!("corpus_jpx: no {} — skipped", list_path.display());
        return;
    };
    let out = out_dir();
    eprintln!("corpus_jpx: output {}", out.display());
    std::fs::create_dir_all(&out).unwrap();
    // Streams by sum and the number of their occurrences: a repeat of one stream is checked once.
    let mut streams: BTreeMap<String, (Vec<u8>, usize)> = BTreeMap::new();
    let (mut files, mut total) = (0usize, 0usize);
    // For steps 7–8: `colr` 16, 17 and the table R11 apply only without `/ColorSpace`.
    let mut spaces: BTreeMap<Space, usize> = BTreeMap::new();
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let path = line.split_once('\t').map_or(line, |(path, _)| path);
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let found = jpx_streams(bytes);
        if found.is_empty() {
            continue;
        }
        files += 1;
        total += found.len();
        for (data, space) in found {
            *spaces.entry(space).or_default() += 1;
            let name: String = Sha256::digest(&data)[..8]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let target = out.join(format!("{name}.jpx"));
            if !target.exists() {
                std::fs::write(&target, &data).unwrap();
            }
            streams.entry(name).or_insert((data, 0)).1 += 1;
        }
    }
    eprintln!(
        "corpus_jpx: files with JPX {files}, streams {total}, distinct {}; /ColorSpace {spaces:?}",
        streams.len()
    );
    assert!(!streams.is_empty(), "no JPX streams in the corpus");

    let dir = std::env::temp_dir().join(format!("pdfe-image-jpx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let program = harness(&dir);
    let names: Vec<&String> = streams.keys().collect();
    let mut mismatched = Vec::new();
    let mut bad: BTreeMap<&String, usize> = BTreeMap::new();
    for raw in [false, true] {
        for chunk in names.chunks(32) {
            let output = Command::new(&program)
                .arg(if raw { "1" } else { "0" })
                .args(chunk.iter().map(|n| out.join(format!("{n}.jpx"))))
                .output()
                .unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines.len(), chunk.len(), "harness: fewer rows than files");
            for (name, line) in chunk.iter().zip(lines) {
                let fields: Vec<&str> = line.split('\t').collect();
                let want = if fields.get(1) == Some(&"error") {
                    "error".to_string()
                } else {
                    fields[4..].join("\t")
                };
                let (data, count) = &streams[*name];
                let got = ours(data, raw);
                if got != want {
                    bad.insert(name, *count);
                    mismatched.push(format!("{name} raw {raw}: {got} ≠ {want}"));
                }
            }
        }
    }
    let failed: usize = bad.values().sum();
    eprintln!(
        "corpus_jpx: {} streams of {total} matched (with a palette and without)",
        total - failed
    );
    assert!(mismatched.is_empty(), "{}", mismatched.join("\n"));
}

/// Whether the closed directory `path` starts with is absent, as in the public tree; if
/// so, prints the skip line.
fn closed_absent(path: &str) -> bool {
    let dir: String = path.split_inclusive('/').take(2).collect();
    let absent = !Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir)
        .is_dir();
    if absent {
        eprintln!("skipped: {path} is not in this tree");
    }
    absent
}
