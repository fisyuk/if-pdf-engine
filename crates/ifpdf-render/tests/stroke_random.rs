//! A3 of the stroke, random pages: the pages of the model generator, the own render against gs on
//! `tiffsep` at the page resolution, plates K and C byte for byte.
//!
//!
//! ```sh
//! python3 -I -B docs/tasks/S1-24/method/pages.py <folder>
//! PDFE_STROKE_PAGES=<folder> cargo test --release -p ifpdf-render --test stroke_random -- --ignored
//! ```
//!
//! The per-page report `report.tsv` goes into `PDFE_STROKE_RANDOM_OUT`, else
//! `<copy>/target/tmp/stroke_random` (`CARGO_TARGET_TMPDIR`); the output path goes to stderr, run
//! with `-- --no-capture` to see it. `cargo clean` and removing the worktree erase `target/`: for
//! long runs set `PDFE_STROKE_RANDOM_OUT` outside it. The former layout (the report beside the
//! pages) — `PDFE_STROKE_RANDOM_OUT=<folder>`. gs is one process at a time, the own render in four
//! threads. Outside macOS: a skip.
//!
//!
//! Below 150 ppi the gs input is the same page after an explicit `/SA false` (`pages.py`: the
//! initial `/SA` by ISO 32000-1, table 52, is `false`, and gs turns the adjustment on itself
//! there); the own render of the original must equal the own render of this input.
//!
//! A page where the engine drew the stroke by the standard and gs does otherwise
//! (`Spent::stroke_gs_differs` > 0 on the gs input), and which is not equal to gs, is rendered once
//! more in the gs mode (`Options::gs_mode`) on the gs input: equal to the reference byte for byte
//! is 'by the standard', otherwise 'differs' with the result of the gs mode (as in the stand
//! `render_stand`). Other pages are compared byte for byte.
//!

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Bits, render};

struct Page {
    set: String,
    seed: u64,
    ppi: u32,
    path: PathBuf,
    /// The gs input: below 150 ppi, with an explicit `/SA false`.
    gs_path: PathBuf,
}

/// The result of a page: 'matched', 'differs' with the number of samples, a 'refusal' of the own
/// side or of gs.
enum Verdict {
    Same,
    Differs(String),
    Failed(String),
}

/// The result and the 'by the standard' flag.
struct Checked {
    verdict: Verdict,
    standard: bool,
}

fn pages(dir: &std::path::Path) -> Vec<Page> {
    let sets: Option<Vec<String>> = std::env::var("PDFE_S124_SETS")
        .ok()
        .map(|s| s.split(',').map(str::to_string).collect());
    let text = fs::read_to_string(dir.join("pages.tsv"))
        .unwrap_or_else(|e| panic!("{}: {e}; run method/pages.py first", dir.display()));
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let [set, seed, ppi, file, gs_file] = cols[..] else {
                panic!("row of pages.tsv: {line}; run method/pages.py again")
            };
            Page {
                set: set.into(),
                seed: seed.parse().unwrap(),
                ppi: ppi.parse().unwrap(),
                path: dir.join(file),
                gs_path: dir.join(gs_file),
            }
        })
        .filter(|p| sets.as_ref().is_none_or(|s| s.contains(&p.set)))
        .collect()
}

fn plate<'a>(r: &'a gsref::Rendered, name: &[u8]) -> Option<&'a gsref::Samples> {
    r.plates.iter().find(|p| p.name == name).map(|p| &p.ink)
}

fn differing(a: &gsref::Samples, b: &gsref::Samples) -> usize {
    match (a, b) {
        (gsref::Samples::U8(a), gsref::Samples::U8(b)) => {
            a.iter().zip(b).filter(|(x, y)| x != y).count()
        }
        _ => usize::MAX,
    }
}

fn check(page: &Page, cache: &gsref::Cache, gs: &Mutex<()>) -> Checked {
    let mut standard = false;
    let verdict = compare(page, cache, gs, &mut standard);
    Checked { verdict, standard }
}

fn compare(page: &Page, cache: &gsref::Cache, gs: &Mutex<()>, standard: &mut bool) -> Verdict {
    let pdf = fs::read(&page.path).unwrap();
    let mut options = common::gs_options(page.ppi);
    options.bits = Bits::Eight;
    let doc = open(&pdf);
    let Some(Ok(first)) = doc.page(1) else {
        return Verdict::Failed("нет страницы".into());
    };
    let ours = match render(&doc, &first, &options) {
        Ok(r) => {
            *standard = r.spent.stroke_gs_differs > 0;
            to_gsref(&r.plates)
        }
        Err(e) => return Verdict::Failed(format!("рендер: {e}")),
    };
    let gs_pdf = if page.gs_path == page.path {
        pdf.clone()
    } else {
        let gs_pdf = fs::read(&page.gs_path).unwrap();
        let doc = open(&gs_pdf);
        let Some(Ok(first)) = doc.page(1) else {
            return Verdict::Failed("нет страницы входа gs".into());
        };
        match render(&doc, &first, &options) {
            Ok(r) => {
                if plates_hash(&to_gsref(&r.plates)) != plates_hash(&ours) {
                    return Verdict::Failed("итог ≠ итогу с явным /SA false".into());
                }
                *standard = r.spent.stroke_gs_differs > 0;
            }
            Err(e) => return Verdict::Failed(format!("рендер с /SA false: {e}")),
        }
        gs_pdf
    };
    let input = gsref::Input {
        path: page.gs_path.clone(),
        label: Some(format!("{}-{}", page.set, page.seed)),
        sha256: gsref::sha256(&gs_pdf),
        tags: Vec::new(),
    };
    let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, page.ppi);
    recipe.profiles = Some(Set::Gsref.recipe());
    let reference = {
        let _one = gs.lock().unwrap();
        gsref::reference(cache, &input, 1, &recipe)
    };
    let reference = match reference {
        Ok((r, _)) => r,
        Err(e) => return Verdict::Failed(format!("нет эталона gs: {e:?}")),
    };
    let diff = plates_diff(&ours, &reference);
    if diff.is_empty() {
        return Verdict::Same;
    }
    if !*standard {
        return Verdict::Differs(diff);
    }
    // 'By the standard' only if the render in the gs mode on the gs input equals the reference byte
    // for byte.
    options.gs_mode = true;
    let doc = open(&gs_pdf);
    let Some(Ok(first)) = doc.page(1) else {
        return Verdict::Failed("нет страницы входа gs".into());
    };
    let gs_mode = match render(&doc, &first, &options) {
        Ok(r) => to_gsref(&r.plates),
        Err(e) => return Verdict::Failed(format!("рендер в режиме gs: {e}")),
    };
    let gs_diff = plates_diff(&gs_mode, &reference);
    if gs_diff.is_empty() {
        Verdict::Differs(diff)
    } else {
        *standard = false;
        Verdict::Differs(format!("режим gs: {gs_diff}"))
    }
}

/// The differences of the plates K and C from the reference; empty means equal byte for byte.
fn plates_diff(ours: &gsref::Rendered, reference: &gsref::Rendered) -> String {
    if (ours.width, ours.height) != (reference.width, reference.height) {
        return format!(
            "размер {}x{} / {}x{}",
            ours.width, ours.height, reference.width, reference.height
        );
    }
    let mut diff = Vec::new();
    for (name, label) in [(&b"Black"[..], "K"), (&b"Cyan"[..], "C")] {
        match (plate(ours, name), plate(reference, name)) {
            (Some(a), Some(b)) => {
                let n = differing(a, b);
                if n > 0 {
                    diff.push(format!("{label} {n}"));
                }
            }
            (a, b) => diff.push(format!(
                "{label}: пластина {} / {}",
                a.is_some(),
                b.is_some()
            )),
        }
    }
    diff.join(", ")
}

#[test]
#[ignore = "16 200 pages with gs: release, macOS, `-- --ignored`"]
fn random_pages_against_gs() {
    if !gs_ready("random_pages_against_gs") {
        return;
    }
    let dir = std::env::var_os("PDFE_STROKE_PAGES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            gsref::cli::main_checkout()
                .unwrap()
                .join("corpus-private/s124/random")
        });
    let report_dir = std::env::var_os("PDFE_STROKE_RANDOM_OUT").map_or_else(
        || PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("stroke_random"),
        PathBuf::from,
    );
    eprintln!("random_pages_against_gs: output {}", report_dir.display());
    let pages = pages(&dir);
    let cache = cache();
    let gs = Mutex::new(());
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<Checked>>> = Mutex::new((0..pages.len()).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(page) = pages.get(k) else { break };
                    let verdict = check(page, &cache, &gs);
                    out.lock().unwrap()[k] = Some(verdict);
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_multiple_of(1000) {
                        eprintln!("random pages: {n} of {}", pages.len());
                    }
                }
            });
        }
    });
    let verdicts: Vec<Checked> = out
        .into_inner()
        .unwrap()
        .into_iter()
        .map(Option::unwrap)
        .collect();
    let mut report = String::from("# набор\tзерно\tppi\tитог\tподробно\n");
    // matched, differs, refusal; with the count 'by the standard': matched gs, did not match, and
    // the gs mode equals the reference ('by the standard').
    let mut totals: BTreeMap<&str, [usize; 5]> = BTreeMap::new();
    let mut bad = Vec::new();
    for (page, checked) in pages.iter().zip(&verdicts) {
        let slot = totals.entry(&page.set).or_default();
        let (code, detail) = match (&checked.verdict, checked.standard) {
            (Verdict::Same, false) => {
                slot[0] += 1;
                ("совпал", String::new())
            }
            (Verdict::Differs(d), false) => {
                slot[1] += 1;
                ("расходится", d.clone())
            }
            (Verdict::Failed(d), _) => {
                slot[2] += 1;
                ("отказ", d.clone())
            }
            (Verdict::Same, true) => {
                slot[3] += 1;
                ("по стандарту, совпал", String::new())
            }
            (Verdict::Differs(d), true) => {
                slot[4] += 1;
                ("по стандарту", d.clone())
            }
        };
        report.push_str(&format!(
            "{}\t{}\t{}\t{code}\t{detail}\n",
            page.set, page.seed, page.ppi
        ));
        if !matches!(
            (&checked.verdict, checked.standard),
            (Verdict::Same, _) | (Verdict::Differs(_), true)
        ) {
            bad.push(format!(
                "{} {} ({} ppi): {code} {detail}",
                page.set, page.seed, page.ppi
            ));
        }
    }
    fs::create_dir_all(&report_dir).unwrap();
    fs::write(report_dir.join("report.tsv"), report).unwrap();
    let summary: Vec<String> = totals
        .iter()
        .map(|(set, [same, differs, failed, std_same, std_differs])| {
            format!(
                "{set}: matched {same} of {}, differs {differs}, refusals {failed}; with the count: matched {std_same}, by the standard (the gs mode equals gs) {std_differs}",
                same + differs + failed + std_same + std_differs
            )
        })
        .collect();
    eprintln!("random pages:\n{}", summary.join("\n"));
    assert!(
        bad.is_empty(),
        "random pages: {} are wrong:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
