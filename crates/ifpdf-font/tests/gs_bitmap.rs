//! Comparison of glyph bitmaps with gs: `glyph_at` on an empty plate against the Black plate of
//! `tiffsep` through the `gsref` library, pixel by pixel (threshold 127). The cases —
//! `tests/gs_bitmap.tsv`.
//!
//! `cargo test -p ifpdf-font --test gs_bitmap -- --ignored --nocapture`; macOS only (the gs
//! reference), `PDFE_GSREF_SKIP=1` — skipped.
//!
//! `gs_bitmap_corpus` reads the corpus of the main checkout and writes `gs_bitmap_corpus.tsv` into
//! `PDFE_GS_BITMAP_OUT`, else `<copy>/target/tmp/gs_bitmap` (`CARGO_TARGET_TMPDIR`); the output
//! path goes to stderr, run with `-- --no-capture` to see it. `cargo clean` and removing the
//! worktree erase `target/`: for long runs set `PDFE_GS_BITMAP_OUT` outside it. The former layout —
//! `PDFE_GS_BITMAP_OUT=<main checkout>/corpus-private/s118`.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{Embed, FontSpec, first_font, fixture, liberation, open, pdf};
use gsref::inputs::{Resolved, Row, Store};
use gsref::{Cache, Device, Options, Recipe, Samples, reference};
use ifpdf_font::{Fonts, GlyphImage, Library, Limits};

const GS: &str = "/opt/homebrew/bin/gs";
const SIZES: [u32; 5] = [6, 9, 12, 24, 72];
const PPIS: [u32; 3] = [72, 300, 600];

struct Case {
    path: String,
    file: String,
    kind: String,
    text: String,
}

fn cases() -> Vec<Case> {
    let text =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/gs_bitmap.tsv"))
            .unwrap();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 5, "{l}");
            assert_eq!(f[4], "совпал", "{l}");
            Case {
                path: f[0].into(),
                file: f[1].into(),
                kind: f[2].into(),
                text: f[3].into(),
            }
        })
        .collect()
}

/// CID = GID of Liberation Sans (CID-keyed fixtures, README).
fn cid_of(ch: char) -> u32 {
    let lib = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
    let mut face =
        ifpdf_freetype::Face::new(&lib, Arc::from(liberation("LiberationSans-Regular"))).unwrap();
    face.char_index(ch as u32).unwrap()
}

/// The GID of a character in a TrueType fixture (a CIDFontType2 with `/Identity`: code = GID).
fn gid_of(file: &str, ch: char) -> u32 {
    let lib = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
    let mut face = ifpdf_freetype::Face::new(&lib, Arc::from(fixture(file))).unwrap();
    face.char_index(ch as u32).unwrap()
}

fn spec(case: &Case) -> (FontSpec, bool) {
    let data = fixture(&case.file);
    let win = "/Encoding /WinAnsiEncoding";
    match case.kind.as_str() {
        "tt" => (
            FontSpec::simple(
                &format!("/Subtype /TrueType /BaseFont /PdfeTest {win}"),
                32,
                Some(Embed::new("FontFile2", "", data)),
            ),
            false,
        ),
        "t1" => (
            FontSpec::simple(
                &format!("/Subtype /Type1 /BaseFont /PdfeTest {win}"),
                32,
                Some(Embed::new(
                    "FontFile",
                    "/Length1 0 /Length2 0 /Length3 0",
                    data,
                )),
            ),
            false,
        ),
        "cff" => (
            FontSpec::simple(
                &format!("/Subtype /Type1 /BaseFont /PdfeTest {win}"),
                32,
                Some(Embed::new("FontFile3", "/Subtype /Type1C", data)),
            ),
            false,
        ),
        "otf" => (
            FontSpec::simple(
                &format!("/Subtype /Type1 /BaseFont /PdfeTest {win}"),
                32,
                Some(Embed::new("FontFile3", "/Subtype /OpenType", data)),
            ),
            false,
        ),
        "cid-tt" => (
            FontSpec::type0(
                "PdfeTest",
                "/Subtype /CIDFontType2 /BaseFont /PdfeTest /CIDToGIDMap /Identity",
                Some(Embed::new("FontFile2", "", data)),
            ),
            true,
        ),
        "cid-cff" => (
            FontSpec::type0(
                "PdfeTest",
                "/Subtype /CIDFontType0 /BaseFont /PdfeTest",
                Some(Embed::new("FontFile3", "/Subtype /CIDFontType0C", data)),
            ),
            true,
        ),
        "otf-cid" => (
            FontSpec::type0(
                "PdfeTest",
                "/Subtype /CIDFontType0 /BaseFont /PdfeTest",
                Some(Embed::new("FontFile3", "/Subtype /OpenType", data)),
            ),
            true,
        ),
        other => panic!("kind {other}"),
    }
}

/// A glyph on the page: the code and the origin in points.
struct Placed {
    code: u32,
    size: u32,
    x: u32,
    y: u32,
}

/// The page: a line per point size, glyphs with a step that is a multiple of 36 pt; `keep` selects
/// (size, code) — glyphs above the §6.2 threshold do not go into the step 2 comparison.
fn layout(
    codes: &[u32],
    cid: bool,
    keep: &dyn Fn(u32, u32) -> bool,
) -> (String, Vec<Placed>, u32, u32) {
    let mut content = String::from("0 0 0 1 k\n");
    let mut placed = Vec::new();
    let mut y = 36;
    let mut width = 0;
    for size in SIZES {
        let step = 36 * size.div_ceil(36).max(1);
        let mut x = 36;
        content.push_str(&format!("BT /F1 {size} Tf\n"));
        for &code in codes {
            if !keep(size, code) {
                x += step;
                continue;
            }
            let hex = if cid {
                format!("{code:04x}")
            } else {
                format!("{code:02x}")
            };
            content.push_str(&format!("1 0 0 1 {x} {y} Tm <{hex}> Tj\n"));
            placed.push(Placed { code, size, x, y });
            x += step;
        }
        content.push_str("ET\n");
        width = width.max(x + 36);
        y += 36 * (size * 3 / 2).div_ceil(36).max(1);
    }
    (content, placed, width, y + 36)
}

/// FreeType's 16.16 glyph matrix (§4.2): FontMatrix × fs × diag(1, −1).
fn char_tm(matrix: [f64; 6], size: u32) -> [i32; 4] {
    let el = |v: f64| {
        let f = v * 65536.0;
        assert!(
            (f.fract().abs() - 0.5).abs() > 1e-3,
            "input at the rounding boundary: {f}"
        );
        (if f >= 0.0 { f + 0.5 } else { f - 0.5 }).trunc() as i32
    };
    let fs = f64::from(size);
    [
        el(matrix[0] * fs),
        el(matrix[2] * fs),
        el(matrix[1] * fs),
        el(matrix[3] * fs),
    ]
}

/// Our raster of the page: `glyph_at` glyphs at integer origins.
fn ours(
    doc: &ifpdf_model::Document,
    placed: &[Placed],
    ppi: u32,
    w: usize,
    h: usize,
    height_pt: u32,
) -> Result<Vec<bool>, String> {
    let font = first_font(doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(doc, &lib, &Limits::default()).unwrap();
    let program = fonts.program(&font).map_err(|e| e.to_string())?;
    let mut out = vec![false; w * h];
    for p in placed {
        let m = char_tm(program.matrix, p.size);
        let ox = (p.x * ppi / 72) as i64;
        let oy = ((height_pt - p.y) * ppi / 72) as i64;
        match fonts
            .glyph_at(&font, p.code, m, ppi)
            .map_err(|e| e.to_string())?
        {
            GlyphImage::Bitmap(b) => {
                for row in 0..b.rows as i64 {
                    for col in 0..b.width as i64 {
                        let byte = b.bits[(row as usize) * b.pitch as usize + (col as usize) / 8];
                        if byte & (0x80 >> (col % 8)) == 0 {
                            continue;
                        }
                        let (px, py) = (ox + i64::from(b.x) + col, oy + i64::from(b.y) + row);
                        if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                            out[py as usize * w + px as usize] = true;
                        }
                    }
                }
            }
            GlyphImage::Empty => {}
            GlyphImage::Outline(_) => {
                return Err(format!("{} pt: контур выше порога §6.2", p.size));
            }
        }
    }
    Ok(out)
}

fn input(dir: &Path, name: &str, bytes: &[u8]) -> gsref::Input {
    let source = dir.join(format!("src/{name}.pdf"));
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, bytes).unwrap();
    let store = Store::open(&dir.join("inputs")).unwrap();
    let row = Row {
        line: 1,
        path: source,
        label: Some(name.into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    };
    match store.resolve(&row).unwrap() {
        Resolved::Ready(input) => input,
        _ => panic!("the input was not accepted"),
    }
}

/// Comparison of one program at 72, 300, 600 ppi: lines 'ppi, differing, painted, bitmaps, above
/// the threshold, complaint' or 'ppi refusal: …'.
fn compare(
    dir: &Path,
    cache: &Cache,
    name: &str,
    spec: &FontSpec,
    codes: &[u32],
    cid: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    for ppi in PPIS {
        // Glyphs above the §6.2 threshold at this resolution are outside step 2.
        let (content, _, width_pt, height_pt) = layout(codes, cid, &|_, _| true);
        let probe = open(&pdf(spec, &content, width_pt, height_pt));
        let font = first_font(&probe);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&probe, &lib, &Limits::default()).unwrap();
        let matrix = match fonts.program(&font) {
            Ok(p) => p.matrix,
            Err(e) => {
                lines.push(format!("{ppi} refusal: {e}"));
                continue;
            }
        };
        let mut outlines = 0;
        let mut keep = std::collections::HashSet::new();
        for size in SIZES {
            for &code in codes {
                match fonts.glyph_at(&font, code, char_tm(matrix, size), ppi) {
                    Ok(GlyphImage::Outline(_)) => outlines += 1,
                    _ => {
                        keep.insert((size, code));
                    }
                }
            }
        }
        let (content, placed, width_pt, height_pt) =
            layout(codes, cid, &|s, c| keep.contains(&(s, c)));
        let bytes = pdf(spec, &content, width_pt, height_pt);
        let doc = open(&bytes);
        let input = input(dir, &format!("{name}-{ppi}"), &bytes);
        let (rendered, complaint) =
            reference(cache, &input, 1, &Recipe::new(Device::Tiffsep, ppi)).unwrap();
        let (w, h) = (rendered.width as usize, rendered.height as usize);
        let black = rendered
            .plates
            .iter()
            .find(|p| p.name == b"Black")
            .expect("Black plate");
        let Samples::U8(gs) = &black.ink else {
            panic!("8 bits")
        };
        lines.push(match ours(&doc, &placed, ppi, w, h, height_pt) {
            Ok(ours) => {
                let diff = gs
                    .iter()
                    .zip(&ours)
                    .filter(|(g, o)| (**g > 127) != **o)
                    .count();
                let inked = gs.iter().filter(|g| **g > 127).count();
                format!(
                    "{ppi}\t{diff}\t{inked}\t{} битмапов, {outlines} выше порога\t{}",
                    placed.len(),
                    if complaint { "gs complaint" } else { "" }
                )
            }
            Err(e) => format!("{ppi} refusal: {e}"),
        });
    }
    lines
}

#[test]
#[ignore = "gs reference: cargo test -p ifpdf-font --test gs_bitmap -- --ignored"]
fn gs_bitmap() {
    if !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("gs_bitmap: skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdfe-font-gs-bitmap-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dir = fs::canonicalize(&dir).unwrap();
    let cache = Cache::open(&dir.join("cache"), Path::new(GS), Options::default()).unwrap();
    let mut failed = Vec::new();
    for case in cases() {
        let (spec, cid) = spec(&case);
        let codes: Vec<u32> = case
            .text
            .chars()
            .map(|c| match (cid, case.kind.as_str()) {
                (true, "cid-tt") => gid_of(&case.file, c),
                (true, _) => cid_of(c),
                _ => c as u32,
            })
            .collect();
        for line in compare(&dir, &cache, &case.path, &spec, &codes, cid) {
            eprintln!("{}\t{line}", case.path);
            if !line.starts_with(|c: char| c.is_ascii_digit())
                || line.split('\t').nth(1) != Some("0")
            {
                failed.push(format!("{}: {line}", case.path));
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
    assert!(failed.is_empty(), "did not match: {failed:#?}");
}

/// The repository's main checkout.
fn main_checkout() -> PathBuf {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
        .parent()
        .unwrap()
        .to_path_buf()
}

fn hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The corpus programs by paths (three different per path): (path, key, bytes).
fn corpus_programs(list: &Path) -> Vec<(&'static str, ifpdf_font::Key, Vec<u8>)> {
    use ifpdf_font::Key;
    use ifpdf_model::{ObjId, Object};
    let mut found: Vec<(&'static str, Key, Vec<u8>)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let text = fs::read_to_string(list).unwrap();
    let full = |found: &Vec<(&'static str, Key, Vec<u8>)>| {
        ["tt-nocmap", "cid-cff", "type1c-2048"]
            .iter()
            .all(|p| found.iter().filter(|f| f.0 == *p).count() >= 3)
    };
    for line in text.lines() {
        if full(&found) {
            break;
        }
        let path = line.split('\t').next().unwrap_or_default();
        let Ok(bytes) = fs::read(path) else { continue };
        let Ok(doc) = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(bytes),
            &ifpdf_model::Limits::default(),
        ) else {
            continue;
        };
        let mut misses = 0;
        for num in 1.. {
            if misses > 2000 {
                break;
            }
            let Ok(Some(value)) = doc.value(ObjId { num, r#gen: 0 }) else {
                misses += 1;
                continue;
            };
            misses = 0;
            let Some(dict) = value.dict() else { continue };
            for (name, key) in [
                (&b"FontFile2"[..], Key::FontFile2),
                (b"FontFile3", Key::FontFile3),
            ] {
                let Some(Object::Ref(id)) = dict.get(name) else {
                    continue;
                };
                let Ok(Some(stream)) = doc.value(*id) else {
                    continue;
                };
                let subtype = stream
                    .dict()
                    .and_then(|d| d.get(b"Subtype"))
                    .and_then(Object::as_name);
                let key = match (key, subtype) {
                    (Key::FontFile3, Some(b"CIDFontType0C")) => Key::FontFile3CidType0C,
                    (Key::FontFile3, Some(b"Type1C")) => Key::FontFile3Type1C,
                    (k, _) => k,
                };
                let Some(s) = stream.stream() else { continue };
                let mut data = Vec::new();
                let mut work = ifpdf_model::filter::Work::new(64 << 20);
                if doc
                    .decode(s, 64 << 20, &mut work, |b| data.extend_from_slice(b))
                    .is_err()
                {
                    continue;
                }
                let Some(p) = ifpdf_font::probe::path(&data, key) else {
                    continue;
                };
                if found.iter().filter(|f| f.0 == p).count() < 3 && seen.insert(hex(&data)) {
                    found.push((p, key, data));
                }
            }
        }
    }
    found
}

/// A font of the probe page and `Fonts` over it.
fn with_fonts<T>(
    spec: &FontSpec,
    content: &str,
    f: impl FnOnce(&mut Fonts<'_, '_>, &Arc<ifpdf_content::Font>) -> T,
) -> T {
    let doc = open(&pdf(spec, content, 200, 100));
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    f(&mut fonts, &font)
}

/// The comparison page of a corpus program: TrueType and CID-keyed CFF — through Type0
/// (`/Identity`: code = GID or CID), Type1C — codes 1…24 through `/Differences` with glyph names
/// 1…24.
fn corpus_spec(path: &str, key: ifpdf_font::Key, data: &[u8]) -> (FontSpec, Vec<u32>, bool) {
    match path {
        "tt-nocmap" => {
            let lib = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
            let face = ifpdf_freetype::Face::new(&lib, Arc::from(data)).unwrap();
            let codes: Vec<u32> = (1..face.num_glyphs().min(25)).collect();
            let cid = "/Subtype /CIDFontType2 /BaseFont /X /CIDToGIDMap /Identity";
            (
                FontSpec::type0("X", cid, Some(Embed::new("FontFile2", "", data.to_vec()))),
                codes,
                true,
            )
        }
        "cid-cff" => {
            let codes: Vec<u32> = ifpdf_font::probe::cids(data).into_iter().take(24).collect();
            let cid = "/Subtype /CIDFontType0 /BaseFont /X";
            let embed = Embed::new("FontFile3", "/Subtype /CIDFontType0C", data.to_vec());
            (FontSpec::type0("X", cid, Some(embed)), codes, true)
        }
        _ => {
            let extra = if key == ifpdf_font::Key::FontFile3Type1C {
                "/Subtype /Type1C"
            } else {
                ""
            };
            let embed = Embed::new("FontFile3", extra, data.to_vec());
            let bare = FontSpec::simple("/Subtype /Type1 /BaseFont /X", 32, Some(embed.clone()));
            let names: Vec<String> =
                with_fonts(&bare, "BT /F1 12 Tf 10 15 Td <41> Tj ET", |fonts, font| {
                    (1..25).filter_map(|g| fonts.glyph_name(font, g)).collect()
                });
            let dict = format!(
                "/Subtype /Type1 /BaseFont /X /Encoding <</Differences [1 /{}]>>",
                names.join(" /")
            );
            let codes = (1..=names.len() as u32).collect();
            (FontSpec::simple(&dict, 32, Some(embed)), codes, false)
        }
    }
}

/// Three programs of each frequent path of the corpus (A5, step 2): sums and counts go into
/// `gs_bitmap_corpus.tsv` of the output folder (module doc) and the report, font names nowhere.
#[test]
#[ignore = "corpus and gs reference: cargo test -p ifpdf-font --test gs_bitmap -- --ignored"]
fn gs_bitmap_corpus() {
    if !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("gs_bitmap_corpus: skipped");
        return;
    }
    let main = main_checkout();
    let programs = corpus_programs(&main.join("corpus-private/s112/stand_list.txt"));
    let dir = std::env::temp_dir().join(format!("pdfe-font-gs-corpus-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dir = fs::canonicalize(&dir).unwrap();
    let cache = Cache::open(&dir.join("cache"), Path::new(GS), Options::default()).unwrap();
    let mut report =
        String::from("# путь\tsha256 программы\tppi\tразных\tзакрашено\tглифы\tжалоба\n");
    let mut failed = Vec::new();
    for (path, key, data) in &programs {
        let sum = hex(data);
        let (spec, codes, cid) = corpus_spec(path, *key, data);
        for line in compare(&dir, &cache, &sum[..12], &spec, &codes, cid) {
            eprintln!("{path}\t{}\t{line}", &sum[..12]);
            report.push_str(&format!("{path}\t{sum}\t{line}\n"));
            if line.split('\t').nth(1) != Some("0") {
                failed.push(format!("{path} {}: {line}", &sum[..12]));
            }
        }
    }
    let out = std::env::var_os("PDFE_GS_BITMAP_OUT").map_or_else(
        || Path::new(env!("CARGO_TARGET_TMPDIR")).join("gs_bitmap"),
        PathBuf::from,
    );
    eprintln!("gs_bitmap_corpus: output {}", out.display());
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("gs_bitmap_corpus.tsv"), report).unwrap();
    let _ = fs::remove_dir_all(&dir);
    for p in ["tt-nocmap", "cid-cff", "type1c-2048"] {
        eprintln!(
            "{p}: programs {}",
            programs.iter().filter(|f| f.0 == p).count()
        );
    }
    assert!(failed.is_empty(), "did not match: {failed:#?}");
}
