//! P5a, K8: the PNG of `ifpdf -difPDFProof` by the command of the `preview` side of the `gsref`
//! stand is byte-equal to the API preview with the same parameters. The comparison is with the API
//! in the same run.
//!
//! The same parameters include black point compensation: the CLI is the gs compatibility mode and
//! its proof path keeps `render.bpc = true`, while the engine default and so `preview_file` have it
//! off. `k8_synthetic` compares with `preview_file` where black point compensation does not show;
//! on page 3 with print annotations (a DeviceRGB appearance through an ICC link at Relative) it
//! compares with `ifpdf_preview::preview` at `render.bpc = true` ([`api_bpc`], the `preview_file`
//! parameters copied in this test) and asserts that `preview_file` differs. `corpus_k8` compares
//! every page with [`api_bpc`], so it relies on those copied parameters: telling a page with an ICC
//! link apart takes a render.
//!
//!
//! - `k8_synthetic` (CI): a grid of pages × ppi × box × annotations × antialiasing, all pairs of
//!   values (`PAIRS`), the full product — `k8_synthetic_full` (`#[ignore]`); `pngalpha`,
//!   `png16malpha` — the same command with their device and a transparent background;
//! - `corpus_k8` (`#[ignore]`, release): page 1 of every PDF of the corpus
//!   `PDFE_S147_CORPUS`, 72 ppi, `media`, `print`, `aa` 1 and 4; the gate — 0 byte
//!   divergences among the pages that both sides gave, outside the pages opened with repair
//!   (`Warning: pdf.repair_*`).
//!
//! Catches: a CLI option mapped to the wrong `preview_file` parameter, alone or with another;
//! axes: page, ppi, box, annotations, antialiasing — the option mapping, device — the
//! transparent background of the alpha devices.
mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{bin, dir, raw_pdf, stream};
use gsref::recipe::{Annots, PageBox};
use gsref::side::Preview;
use gsref::{Device, Recipe};
use ifpdf_host::Resources;
use ifpdf_model::{BoxKind, Bytes, Document, ErrorKind, Limits};
use ifpdf_preview::{FileOptions, Format, PreviewOptions, check_input, preview, preview_file};

/// The CLI PNG without its profile chunks: `sRGB` with intent 1 and `gAMA` 45455 (PNG 3rd ed.
/// §11.3.2.5), each once, cut out whole; `None` — not exactly these. The rest is the
/// `preview_file` PNG byte for byte.
fn without_srgb(png: &[u8]) -> Option<Vec<u8>> {
    let mut out = png.get(..8)?.to_vec();
    let mut found = Vec::new();
    let mut at = 8;
    while at < png.len() {
        let len = u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?) as usize;
        let end = at + 12 + len;
        let kind = png.get(at + 4..at + 8)?;
        let data = png.get(at + 8..at + 8 + len)?;
        match kind {
            b"sRGB" | b"gAMA" => found.push((kind.to_vec(), data.to_vec())),
            _ => out.extend_from_slice(png.get(at..end)?),
        }
        at = end;
    }
    let want = vec![
        (b"sRGB".to_vec(), vec![1]),
        (b"gAMA".to_vec(), 45_455u32.to_be_bytes().to_vec()),
    ];
    (found == want).then_some(out)
}

/// The resources that the CLI takes without `-dNumRenderingThreads`.
fn resources() -> Resources {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    Resources::for_machine(cores, ifpdf_host::physical_memory()).0
}

fn recipe(ppi: u32, page_box: PageBox, annots: Annots, aa: u8) -> Recipe {
    let mut r = Recipe::new(Device::Png16m, ppi);
    r.page_box = page_box;
    r.annots = annots;
    r.aa = aa;
    r
}

fn file_options(page: u32, r: &Recipe, transparent: bool) -> FileOptions {
    FileOptions {
        page,
        ppi: r.dpi,
        page_box: match r.page_box {
            PageBox::Crop => BoxKind::Crop,
            PageBox::Trim => BoxKind::Trim,
            PageBox::Bleed => BoxKind::Bleed,
            PageBox::Art => BoxKind::Art,
            PageBox::Media => BoxKind::Media,
        },
        annotations: r.annots == Annots::Print,
        transparent,
        antialias: r.aa > 1,
        format: Format::Png,
        ..FileOptions::default()
    }
}

/// PNG of the API with the CLI proof's parameters: the `preview_file` parameters of
/// [`file_options`] plus `render.bpc = true`, which the CLI proof path always sets, rendered by
/// [`preview`] and encoded as `preview_file` encodes PNG. `Err` is the code `preview_file`
/// gives for the same refusal.
fn api_bpc(
    input: &[u8],
    page: u32,
    r: &Recipe,
    transparent: bool,
    resources: Resources,
) -> Result<Vec<u8>, String> {
    check_input(input).map_err(|e| e.code.into_owned())?;
    let doc = Document::open(Bytes::from(input.to_vec()), &Limits::default()).map_err(|e| {
        match e.kind {
            ErrorKind::Encrypted => "preview.encrypted",
            _ => "preview.open",
        }
        .to_owned()
    })?;
    let at = doc
        .page(page as usize)
        .ok_or_else(|| "preview.page".to_owned())?
        .map_err(|e| e.kind.code().to_owned())?;
    let file = file_options(page, r, transparent);
    let mut render = ifpdf_render::Options::new(file.ppi);
    render.page_box = file.page_box;
    render.annotations = file.annotations;
    render.draft = file.draft;
    render.limits.memory = resources.memory;
    render.threads = resources.threads;
    render.bpc = true;
    let options = PreviewOptions {
        render,
        antialias: file.antialias,
        transparent: file.transparent,
    };
    let proof = preview(&doc, &at, &options).map_err(|e| e.code().to_owned())?;
    proof.png(file.ppi).map_err(|e| e.0)
}

/// The result of an engine call: a PNG or an error code (the last stderr line), and stderr.
struct Called {
    png: Result<Vec<u8>, String>,
    stderr: String,
}

/// A call by the side command; `device` replaces `-sDEVICE=png16m` (the same command otherwise).
fn call(input: &Path, page: u32, r: &Recipe, at: &Path, device: Option<&str>) -> Called {
    let _ = std::fs::remove_dir_all(at);
    std::fs::create_dir_all(at).unwrap();
    let mut command = Preview::command(&bin(), input, page, r, at).unwrap();
    if let Some(device) = device {
        let args: Vec<_> = command
            .get_args()
            .map(|a| match a.to_str() {
                Some("-sDEVICE=png16m") => format!("-sDEVICE={device}").into(),
                _ => a.to_owned(),
            })
            .collect();
        let mut again = Command::new(command.get_program());
        again
            .args(args)
            .current_dir(at)
            .env_remove("GS_OPTIONS")
            .env_remove("GS_DEVICE")
            .stdin(std::process::Stdio::null())
            .stdout(std::fs::File::create(at.join("stdout")).unwrap())
            .stderr(std::fs::File::create(at.join("stderr")).unwrap());
        command = again;
    }
    let status = command.status().unwrap();
    let stderr = std::fs::read_to_string(at.join("stderr")).unwrap_or_default();
    let png = if status.success() {
        Ok(std::fs::read(at.join("p.png")).unwrap())
    } else {
        let code = stderr
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix("Error: "))
            .and_then(|l| l.split_once(": "))
            .map_or("exit", |(code, _)| code);
        Err(code.to_owned())
    };
    Called { png, stderr }
}

/// Five pages: a CMYK fill; a spot ink with overprint; an annotation with an appearance; different
/// Media, Crop, Trim; a slanted edge.
fn grid_pdf() -> Vec<u8> {
    let page = |content: u32, extra: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] {extra} /Contents {content} 0 R \
             /Resources << /ColorSpace << /G 13 0 R >> /ExtGState << /OP << /OP true /op true >> >> >> >>"
        )
    };
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R 6 0 R 7 0 R] /Count 5 >>".to_owned(),
        page(8, ""),
        page(9, ""),
        page(
            10,
            "/Annots [<< /Type /Annot /Subtype /Square /Rect [20 20 90 80] /F 4 /AP << /N 14 0 R >> >>]",
        ),
        page(11, "/CropBox [10 5 190 95] /TrimBox [30 15 170 85]"),
        page(12, ""),
        stream(
            "",
            "0.1 0.8 0.3 0 k 0 0 200 100 re f 0 0 0 1 k 20.4 20.4 60 30 re f",
        ),
        stream(
            "",
            "0.6 0 0 0 k 0 0 120 100 re f /OP gs /G cs 0.8 scn 60 10 120 60 re f",
        ),
        stream("", "0 0.4 1 0 k 0 0 200 100 re f"),
        stream(
            "",
            "0 0 0 0.3 k 0 0 200 100 re f 1 0 0 0 k 0 0 25 25 re f 175 75 25 25 re f 0 1 0 0 k 60 30 80 40 re f",
        ),
        stream(
            "",
            "0.2 0.7 0 0 k 5 3 m 196 70 l 12 97 l f 0 0 0 1 k 100 4 m 190 10 l 120 50 l f",
        ),
        "[/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.2 0.8 0.1] /N 1 >>]"
            .to_owned(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 70 60]",
            "1 0 0 rg 0 0 70 60 re f 0 0 1 RG 4 w 10 10 m 60 50 l S",
        ),
    ])
}

/// The grid of `k8_synthetic`: page (1–5), ppi (72, 150), page box (`media`, `crop`, `trim`),
/// annotations (`print`, none), antialiasing (1, 4). The CLI and the API share one code path
/// past the options, so a defect of this test is a wrong mapping of one option or of two
/// options together: every pair of values of every two factors appears in some row (15 rows,
/// the least for 5 × 3 values; checked in the test). The full product, 120 rows, is
/// `k8_synthetic_full` (`#[ignore]`).
const PAIRS: [(u32, u32, PageBox, Annots, u8); 15] = [
    (1, 150, PageBox::Media, Annots::Print, 4),
    (1, 150, PageBox::Crop, Annots::None, 1),
    (1, 72, PageBox::Trim, Annots::Print, 1),
    (2, 72, PageBox::Media, Annots::None, 1),
    (2, 150, PageBox::Crop, Annots::None, 4),
    (2, 72, PageBox::Trim, Annots::Print, 4),
    (3, 72, PageBox::Media, Annots::Print, 1),
    (3, 150, PageBox::Crop, Annots::None, 4),
    (3, 72, PageBox::Trim, Annots::None, 1),
    (4, 72, PageBox::Media, Annots::None, 1),
    (4, 150, PageBox::Crop, Annots::None, 1),
    (4, 150, PageBox::Trim, Annots::Print, 4),
    (5, 150, PageBox::Media, Annots::Print, 1),
    (5, 72, PageBox::Crop, Annots::Print, 4),
    (5, 72, PageBox::Trim, Annots::None, 4),
];

/// The rows of the full product of the grid of [`PAIRS`].
fn full_grid() -> Vec<(u32, u32, PageBox, Annots, u8)> {
    let mut rows = Vec::new();
    for page in 1..=5 {
        for ppi in [72, 150] {
            for page_box in [PageBox::Media, PageBox::Crop, PageBox::Trim] {
                for annots in [Annots::Print, Annots::None] {
                    for aa in [1, 4] {
                        rows.push((page, ppi, page_box, annots, aa));
                    }
                }
            }
        }
    }
    rows
}

/// K8 on the synthetic grid: the engine PNG by the side's command equals `preview_file` on the
/// rows of `grid`, and on page 3 with print annotations the API with the CLI's parameters
/// ([`api_bpc`]); `pngalpha`, `png16malpha` — pages 2, 4, 5 at `aa` 1 and 4 (all rows: 2 × 3 ×
/// 2).
fn k8_on(grid: &[(u32, u32, PageBox, Annots, u8)]) {
    let d = dir("p5a_k8");
    let input = d.join("grid.pdf");
    let bytes = grid_pdf();
    std::fs::write(&input, &bytes).unwrap();
    let resources = resources();
    let api = |page: u32, r: &Recipe, transparent: bool| {
        api_bpc(&bytes, page, r, transparent, resources.clone()).unwrap()
    };
    let default = |page: u32, r: &Recipe, transparent: bool| {
        let file = file_options(page, r, transparent);
        preview_file(&bytes, &file, resources.clone())
            .result
            .unwrap()
            .bytes
    };
    for &(page, ppi, page_box, annots, aa) in grid {
        let r = recipe(ppi, page_box, annots, aa);
        let got = call(&input, page, &r, &d.join("call"), None);
        let png = got.png.unwrap_or_else(|e| panic!("{e}: {}", got.stderr));
        let png = without_srgb(&png);
        let what = format!("page {page}, {ppi} ppi, {page_box:?}, {annots:?}, aa {aa}");
        if page != 3 || annots != Annots::Print {
            assert!(png == Some(default(page, &r, false)), "{what}");
        } else {
            assert!(png == Some(api(page, &r, false)), "{what}");
            // The DeviceRGB annotation appearance goes through an ICC link at Relative, where
            // black point compensation shows.
            assert!(
                png != Some(default(page, &r, false)),
                "page 3, {ppi} ppi, {page_box:?}, aa {aa}: `preview_file` (engine default) \
                 equals the CLI proof, so either the API default turned black point \
                 compensation on or the CLI proof lost it (the engine default is off)"
            );
        }
    }
    for device in ["pngalpha", "png16malpha"] {
        for page in [2, 4, 5] {
            for aa in [1, 4] {
                let r = recipe(72, PageBox::Crop, Annots::Print, aa);
                let got = call(&input, page, &r, &d.join("call"), Some(device));
                let png = got.png.unwrap_or_else(|e| panic!("{e}: {}", got.stderr));
                assert!(
                    without_srgb(&png) == Some(default(page, &r, true)),
                    "{device}: page {page}, aa {aa}"
                );
            }
        }
    }
}

/// K8 on the synthetics by [`PAIRS`] (CI).
#[test]
fn k8_synthetic() {
    let full = full_grid();
    assert_eq!(full.len(), 120);
    let factor = |row: &(u32, u32, PageBox, Annots, u8), k: usize| match k {
        0 => format!("{}", row.0),
        1 => format!("{}", row.1),
        2 => format!("{:?}", row.2),
        3 => format!("{:?}", row.3),
        _ => format!("{}", row.4),
    };
    for a in 0..5 {
        for b in a + 1..5 {
            let need: std::collections::BTreeSet<_> =
                full.iter().map(|r| (factor(r, a), factor(r, b))).collect();
            let have: std::collections::BTreeSet<_> =
                PAIRS.iter().map(|r| (factor(r, a), factor(r, b))).collect();
            assert_eq!(have, need, "PAIRS: factors {a} and {b}");
        }
    }
    k8_on(&PAIRS);
}

/// K8 on the synthetics: the full product of the grid, 120 rows (`#[ignore]`).
#[test]
#[ignore]
fn k8_synthetic_full() {
    k8_on(&full_grid());
}

//
//
fn corpus_root() -> PathBuf {
    if let Some(root) = std::env::var_os("PDFE_S147_CORPUS") {
        return PathBuf::from(root);
    }
    let out = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let common = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    common.parent().unwrap().join("corpus-private/web")
}

fn pdfs(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            pdfs(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            out.push(path);
        }
    }
}

#[derive(Default)]
struct Tally {
    pages: usize,
    equal: usize,
    /// Divergences on pages opened with repair (outside the gate).
    repaired_diff: Vec<String>,
    repaired: usize,
    /// Divergences — the gate.
    diff: Vec<String>,
    /// (API code, CLI code) → count.
    refused: BTreeMap<(String, String), usize>,
}

/// K8 on the corpus (report, gate): `cargo test --release -p ifpdf --test proof_k8
/// -- --ignored corpus_k8 --nocapture`.
#[test]
#[ignore]
fn corpus_k8() {
    let root = corpus_root();
    let mut files = Vec::new();
    pdfs(&root, &mut files);
    assert!(!files.is_empty(), "no PDF in {}", root.display());
    let resources = resources();
    let tmp = dir("p5a_k8_corpus");
    let next = AtomicUsize::new(0);
    let tally = Mutex::new(Tally::default());
    let jobs = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .min(8);
    std::thread::scope(|s| {
        for job in 0..jobs {
            let (files, next, tally, tmp, root, resources) =
                (&files, &next, &tally, &tmp, &root, &resources);
            s.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(i) else { break };
                    let bytes = std::fs::read(path).unwrap();
                    for aa in [1, 4] {
                        let r = recipe(72, PageBox::Media, Annots::Print, aa);
                        let got = call(path, 1, &r, &tmp.join(format!("j{job}")), None);
                        let api = api_bpc(&bytes, 1, &r, false, resources.clone());
                        let repaired = got.stderr.contains("Warning: pdf.repair_");
                        let name = format!(
                            "{} aa {aa}",
                            path.strip_prefix(root).unwrap_or(path).display()
                        );
                        let mut t = tally.lock().unwrap();
                        t.pages += 1;
                        t.repaired += usize::from(repaired);
                        match (api, got.png) {
                            (Ok(a), Ok(c)) if without_srgb(&c).as_ref() == Some(&a) => t.equal += 1,
                            (Ok(_), Ok(_)) if repaired => t.repaired_diff.push(name),
                            (Ok(_), Ok(_)) => t.diff.push(name),
                            (a, c) => {
                                let a = a.map_or_else(|e| e, |_| "ok".into());
                                let c = c.map_or_else(|e| e, |_| "ok".into());
                                *t.refused.entry((a, c)).or_default() += 1;
                            }
                        }
                    }
                }
            });
        }
    });
    let t = tally.into_inner().unwrap();
    println!("K8, corpus {}: files {}", root.display(), files.len());
    println!(
        "pages (file × aa) {}, equal {}, with repair {}, divergences outside the gate (repair) {}, divergences {}",
        t.pages,
        t.equal,
        t.repaired,
        t.repaired_diff.len(),
        t.diff.len()
    );
    println!("| API code | CLI code | count |\n|---|---|---|");
    for ((a, c), n) in &t.refused {
        println!("| {a} | {c} | {n} |");
    }
    for name in &t.repaired_diff {
        println!("repair, divergence: {name}");
    }
    for name in &t.diff {
        println!("DIVERGENCE: {name}");
    }
    assert!(t.diff.is_empty(), "divergences: {}", t.diff.len());
}
