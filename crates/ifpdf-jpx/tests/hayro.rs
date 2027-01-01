//! The component samples before the palette are compared (`raw_palette`, `resolve_palette_indices:
//! false`): for `hayro-jpeg2000` it is `f32` rounded to an integer. The colour conversion of
//! `hayro-jpeg2000` (`colr` 13 YCCK, 14 CIELab, 18 sYCC) is not compared: such inputs are skipped
//! with a count. The output is a count only.
//!
//!
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-jpx --features probes --test hayro -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

//
fn corpus_dir() -> PathBuf {
    main_checkout().join("corpus-private/s117/jpx")
}

/// Main checkout: the parent of `git rev-parse --path-format=absolute --git-common-dir`.
fn main_checkout() -> PathBuf {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("git rev-parse");
    let common = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    common
        .parent()
        .expect("git common dir has a parent")
        .to_path_buf()
}

/// The codestream transform by the first COD: 9/7 or 5/3; `None` means COD was not found.
fn wavelet(data: &[u8]) -> Option<&'static str> {
    let soc = data
        .windows(4)
        .position(|w| w == [0xFF, 0x4F, 0xFF, 0x51])?;
    let cod = soc + data[soc..].windows(2).position(|w| w == [0xFF, 0x52])?;
    // COD: marker (2), length (2), Scod (1), SGcod (4), SPcod: levels, block width and height,
    // style, transform (ITU-T T.800, Tables A.12, A.15).
    match data.get(cod + 2 + 2 + 1 + 4 + 4)? {
        0 => Some("9/7"),
        1 => Some("5/3"),
        _ => None,
    }
}

/// The enumerated space of the first `colr` box with METH 1 (T.800, I.5.3.3).
fn enumerated(data: &[u8]) -> Option<u32> {
    let at = data.windows(4).position(|w| w == b"colr")? + 4;
    if *data.get(at)? != 1 {
        return None;
    }
    let bytes: [u8; 4] = data.get(at + 3..at + 7)?.try_into().ok()?;
    Some(u32::from_be_bytes(bytes))
}

#[derive(Default)]
struct Tally {
    files: usize,
    samples: u64,
    equal: u64,
    one: u64,
    more: u64,
    max: i64,
}

fn inputs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let corpus = corpus_dir();
    for dir in [fixtures.as_path(), corpus.as_path()] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("jp2" | "j2k" | "jpx")
                )
            })
            .collect();
        paths.sort();
        out.extend(paths);
    }
    out
}

#[test]
#[ignore]
fn hayro_against_openjpeg() {
    let mut by: BTreeMap<(&str, &str), Tally> = BTreeMap::new();
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    let corpus = corpus_dir();
    for path in inputs() {
        let data = std::fs::read(&path).unwrap();
        let source = if path.starts_with(&corpus) {
            "корпус"
        } else {
            "фикстуры"
        };
        let Some(kind) = wavelet(&data) else {
            *skipped.entry("нет COD".into()).or_default() += 1;
            continue;
        };
        let options = ifpdf_jpx::Options {
            raw_palette: true,
            strict: true,
        };
        let Ok(ours) = ifpdf_jpx::decode(&data, &ifpdf_jpx::Limits::default(), &options) else {
            *skipped.entry("OpenJPEG: ошибка".into()).or_default() += 1;
            continue;
        };
        let settings = hayro_jpeg2000::DecodeSettings {
            resolve_palette_indices: false,
            strict: false,
            target_resolution: None,
        };
        let image = match hayro_jpeg2000::Image::new(&data, &settings) {
            Ok(image) => image,
            Err(e) => {
                *skipped.entry(format!("hayro: {e:?}")).or_default() += 1;
                continue;
            }
        };
        if let Some(e @ (13 | 14 | 18)) = enumerated(&data) {
            *skipped
                .entry(format!("перевод цвета hayro, colr {e}"))
                .or_default() += 1;
            continue;
        }
        let mut context = hayro_jpeg2000::DecoderContext::default();
        let theirs = match image.decode(&mut context) {
            Ok(decoded) => decoded,
            Err(e) => {
                *skipped.entry(format!("hayro: {e:?}")).or_default() += 1;
                continue;
            }
        };
        let components = theirs.components();
        if components.len() != ours.planes.len()
            || components
                .iter()
                .zip(&ours.planes)
                .any(|(c, p)| c.samples().len() != p.len())
        {
            *skipped
                .entry("разное число компонент или отсчётов".into())
                .or_default() += 1;
            continue;
        }
        let mut file = Tally::default();
        for (component, plane) in components.iter().zip(&ours.planes) {
            for (&h, &o) in component.samples().iter().zip(plane) {
                let d = (h.round() as i64 - i64::from(o)).abs();
                file.samples += 1;
                match d {
                    0 => file.equal += 1,
                    1 => file.one += 1,
                    _ => file.more += 1,
                }
                file.max = file.max.max(d);
            }
        }
        if file.more > 0 {
            let name = path.file_name().unwrap().to_string_lossy();
            eprintln!(
                "{source} {kind} {name}: |Δ| > 1 for {} of {}, largest {}; component {}, precision {:?}",
                file.more,
                file.samples,
                file.max,
                ours.planes.len(),
                ours.header
                    .components
                    .iter()
                    .map(|c| (c.precision, c.signed, c.width, c.height))
                    .collect::<Vec<_>>()
            );
        }
        let tally = by.entry((source, kind)).or_default();
        tally.files += 1;
        tally.samples += file.samples;
        tally.equal += file.equal;
        tally.one += file.one;
        tally.more += file.more;
        tally.max = tally.max.max(file.max);
    }
    for ((source, kind), t) in &by {
        eprintln!(
            "{source}\t{kind}\tfiles {}\tsamples {}\tequal {}\t|Δ| = 1: {} ({:.3} %)\t|Δ| > 1: {}\tlargest {}",
            t.files,
            t.samples,
            t.equal,
            t.one,
            100.0 * t.one as f64 / t.samples.max(1) as f64,
            t.more,
            t.max
        );
    }
    for (why, n) in &skipped {
        eprintln!("skipped: {why} — {n}");
    }
    assert!(!by.is_empty(), "no inputs");
}
