//! The fast parse of a real on all tokens of the corpus — the same `f64` as `str::parse`. Ignored:
//! the corpus is the folders of `PDFE_REALS_CORPUS` (separated by `:`), the `.pdf` and `.ai` files;
//! only numbers are printed (files, tokens, streams), the tokens are not. The lexer goes over the
//! streams with PDF syntax (`syntax`): binary streams (images, fonts, profiles) hold no tokens, and
//! an unclosed `(` in binary data with a one-byte backtrack makes the pass quadratic.
//!

use std::path::{Path, PathBuf};

use ifpdf_cos::filter::Work;
use ifpdf_cos::lexer::{self, Lexer, TokenKind};
use ifpdf_cos::{Body, Bytes, Dict, File, Limits, ObjId, Object};

/// A stream with PDF syntax: a form XObject, a pattern, a type 4 function, an object stream or a
/// stream without `/Type` and `/Subtype` (page content, a Type 3 glyph procedure), if the
/// dictionary has no signs of binary data (`/Width`, `/BitsPerComponent` — an image and a
/// thumbnail; `/Length1…3` — a font; `/N` — an ICC profile; `/FunctionType` not 4 — a sampled
/// function).
fn syntax(dict: &Dict) -> bool {
    let name = |key: &[u8]| dict.get(key).and_then(Object::as_name);
    if name(b"Subtype") == Some(b"Form".as_slice()) || name(b"Type") == Some(b"ObjStm".as_slice()) {
        return true;
    }
    if dict.get(b"PatternType").and_then(Object::as_int) == Some(1) {
        return true;
    }
    if let Some(kind) = dict.get(b"FunctionType") {
        return kind.as_int() == Some(4);
    }
    let binary: [&[u8]; 8] = [
        b"Type",
        b"Subtype",
        b"Width",
        b"BitsPerComponent",
        b"Length1",
        b"Length2",
        b"Length3",
        b"N",
    ];
    binary.iter().all(|key| dict.get(key).is_none())
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            files(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf") || e.eq_ignore_ascii_case("ai"))
        {
            out.push(path);
        }
    }
}

/// A real token: `lexer::real` (the fast path) = `str::parse`, bit for bit.
fn check(lexeme: &[u8], count: &mut usize) {
    let Ok(text) = std::str::from_utf8(lexeme) else {
        return;
    };
    let want = text.parse::<f64>().ok().filter(|v| v.is_finite());
    let got = lexer::real(lexeme).ok();
    assert_eq!(
        got.map(f64::to_bits),
        want.map(f64::to_bits),
        "token #{count}"
    );
    *count += 1;
}

fn walk(object: &Object, count: &mut usize) {
    match object {
        Object::Real(real) => {
            check(real.lexeme(), count);
            assert_eq!(
                real.value().to_bits(),
                lexer::real(real.lexeme()).unwrap().to_bits()
            );
        }
        Object::Array(items) => items.iter().for_each(|item| walk(item, count)),
        Object::Dict(dict) => dict.iter().for_each(|(_, value)| walk(value, count)),
        _ => {}
    }
}

/// All number tokens with a point in the bytes of `data` (the decompressed stream).
fn lex(data: &[u8], count: &mut usize) {
    let mut lexer = Lexer::new(data, 0);
    while lexer.position() < data.len() {
        let at = lexer.position();
        match lexer.next() {
            Ok(Some(token)) => {
                let bytes = token.bytes(data);
                if token.kind == TokenKind::Number && bytes.contains(&b'.') {
                    check(bytes, count);
                }
            }
            Ok(None) => break,
            Err(_) => lexer.set_position(at + 1),
        }
    }
}

#[test]
#[ignore = "corpus at the path from PDFE_REALS_CORPUS"]
fn every_real_of_the_corpus_parses_as_str_parse() {
    let Ok(dirs) = std::env::var("PDFE_REALS_CORPUS") else {
        panic!("PDFE_REALS_CORPUS is not set");
    };
    let mut paths = Vec::new();
    for dir in dirs.split(':') {
        files(Path::new(dir), &mut paths);
    }
    let (mut count, mut opened, mut lexed, mut skipped) = (0usize, 0usize, 0usize, 0usize);
    for path in &paths {
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        let Ok(file) = File::open(Bytes::from(data), &Limits::default()) else {
            continue;
        };
        opened += 1;
        let ids: Vec<ObjId> = file
            .index()
            .entries
            .iter()
            .filter_map(|(num, entry)| match entry {
                ifpdf_cos::Entry::Direct { r#gen, .. } => Some(ObjId::new(*num, *r#gen)),
                ifpdf_cos::Entry::Packed { .. } => Some(ObjId::new(*num, 0)),
                _ => None,
            })
            .collect();
        for id in ids {
            let Ok(Some(parsed)) = file.get(id) else {
                continue;
            };
            match &parsed.body {
                Body::Object(object) => walk(object, &mut count),
                Body::Stream(stream) => {
                    stream
                        .dict
                        .iter()
                        .for_each(|(_, value)| walk(value, &mut count));
                    if !syntax(&stream.dict) {
                        skipped += 1;
                        continue;
                    }
                    lexed += 1;
                    let mut data = Vec::new();
                    let mut work = Work::new(usize::MAX);
                    if file
                        .decode(stream, 1 << 28, &mut work, |block| {
                            data.extend_from_slice(block)
                        })
                        .is_ok()
                    {
                        lex(&data, &mut count);
                    }
                }
            }
        }
    }
    eprintln!(
        "files {opened} of {}, reals {count}, streams with syntax {lexed}, binary {skipped}",
        paths.len()
    );
    assert!(count > 0);
}
