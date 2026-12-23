//! K9 — the `pdfwrite` base against gs: the number of pages, their order and the boxes of the
//! output equal the gs output; both outputs are read by `ifpdf-info`. Cases: one input,
//! `-dFirstPage`/`-dLastPage`, `-sPageList`, two inputs, an input repeat with its own pages, `%d`,
//! `-dUseTrimBox`, `-dNoUserUnit`. Our output is also checked against the expectation by the
//! construction of the synthetics (the page size `i` of the input is known), so without gs (not
//! macOS, `PDFE_GSREF_SKIP=1`) the test checks us by the expectation. gs — by the `gsref` path and
//! manifest. Render and untouched objects on the synthetics — `pdfwrite_base.rs`; on the public
//! corpus — `corpus_k9` (`#[ignore]`).

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use common::{bin, boxes_pdf, call, dir, open, plates, raws, sizes_pdf};
use ifpdf_model::{ObjId, Object};

/// gs of the stands: the same path as `gsref`.
const GS: &str = gsref::manifest::DEFAULT_GS;

/// gs is checked only on macOS (the `gsref` path and manifest).
fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: the check against gs is skipped — gs only on macOS");
    }
    skip
}

/// An output page by `ifpdf-info`: the visible size (CropBox × `/UserUnit`, at 90 and 270
/// the sides swapped), rotation, the effective boxes relative to the MediaBox origin (Media,
/// Crop, Bleed, Trim, Art) and `/UserUnit`.
#[derive(Clone, Debug)]
struct Sheet {
    size: [f64; 2],
    rotate: u16,
    boxes: [[f64; 4]; 5],
    unit: f64,
}

/// Pages of a file in number order.
fn sheets(bytes: &[u8]) -> Vec<Sheet> {
    let doc = open(bytes);
    let data = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())
        .expect("ifpdf-info")
        .data;
    let mut out: Vec<(u32, Sheet)> = Vec::new();
    for group in &data.pages {
        let size = group.size.expect("page size");
        let b = group.boxes.as_ref().expect("boxes");
        let (x, y) = (b.media[0], b.media[1]);
        let rel = |r: [f64; 4]| [r[0] - x, r[1] - y, r[2] - x, r[3] - y];
        let sheet = Sheet {
            size,
            rotate: group.rotate.unwrap_or(0),
            boxes: [b.media, b.crop, b.bleed, b.trim, b.art].map(rel),
            unit: group.user_unit.unwrap_or(1.0),
        };
        for [first, last] in &group.numbers {
            for n in *first..=*last {
                out.push((n, sheet.clone()));
            }
        }
    }
    out.sort_by_key(|(n, _)| *n);
    assert_eq!(out.len(), data.page_count as usize, "page groups");
    out.into_iter().map(|(_, s)| s).collect()
}

/// Equal within a tolerance of 0.01 pt: gs writes boxes rounded (corpus: MediaBox `595.28` at
/// CropBox `595.276`, `141.73` at `141.732` in the input).
fn near(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
}

/// Boxes rotated clockwise by `angle` (as `/Rotate`, ISO 32000-2 §7.7.3.3);
/// the origin is at MediaBox, `boxes[0]` is MediaBox.
fn turn(boxes: &[[f64; 4]; 5], angle: u16) -> [[f64; 4]; 5] {
    let [_, _, w, h] = boxes[0];
    let point = |x: f64, y: f64| match angle % 360 {
        90 => (y, w - x),
        180 => (w - x, h - y),
        270 => (h - y, x),
        _ => (x, y),
    };
    boxes.map(|[x1, y1, x2, y2]| {
        let ((a, b), (c, d)) = (point(x1, y1), point(x2, y2));
        [a.min(c), b.min(d), a.max(c), b.max(d)]
    })
}

/// Pages are equal: visible size and boxes. gs stamps the page rotation into the content and
/// removes `/Rotate` (measurement P2, step 0, P2-D `rot`, and with `-dAutoRotatePages=/None`), we
/// keep `/Rotate` (principle 1) — our boxes are compared after the rotation by the difference of
/// `/Rotate`. `turned` (corpus): a page that gs rotated beyond `/Rotate` (by text direction) — is
/// equal after rotating our boxes by 90 or 270 more, counted; without `turned` — a divergence.
///
fn agree(gs: &[Sheet], ours: &[Sheet], mut turned: Option<&mut usize>) -> Result<(), String> {
    if gs.len() != ours.len() {
        return Err(format!("pages: gs {}, ours {}", gs.len(), ours.len()));
    }
    for (k, (g, o)) in gs.iter().zip(ours).enumerate() {
        let delta = (o.rotate + 360 - g.rotate % 360) % 360;
        let boxes = |extra: u16| {
            g.boxes
                .iter()
                .zip(&turn(&o.boxes, delta + extra))
                .all(|(a, b)| near(a, b))
        };
        let same = if near(&g.size, &o.size) && boxes(0) {
            true
        } else if let Some(count) = turned.as_deref_mut()
            && near(&g.size, &[o.size[1], o.size[0]])
            && (boxes(90) || boxes(270))
        {
            *count += 1;
            true
        } else {
            false
        };
        if !same {
            return Err(format!("page {}: gs {g:?}, ours {o:?}", k + 1));
        }
    }
    Ok(())
}

/// A deliberate difference of `-dUse<Box>Box` for a page without the box: we keep CropBox — the
/// visible size is by CropBox; gs keeps the MediaBox size, clips the content by CropBox and
/// removes it. Our page 'as in gs' — CropBox and the boxes from it equal MediaBox; `None` — the
/// CropBox of our page equals MediaBox anyway.
///
fn without_crop(o: &Sheet) -> Option<Sheet> {
    let media = o.boxes[0];
    if near(&o.boxes[1], &media) {
        return None;
    }
    let (w, h) = (
        (media[2] - media[0]) * o.unit,
        (media[3] - media[1]) * o.unit,
    );
    Some(Sheet {
        size: if o.rotate % 180 == 90 { [h, w] } else { [w, h] },
        rotate: o.rotate,
        boxes: [media; 5],
        unit: o.unit,
    })
}

/// Input pages without TrimBox or with a TrimBox of zero area — those for which
/// `-dUseTrimBox` of our CLI leaves CropBox (`src/pdfwrite/mod.rs`, `boxes`); only
/// they are compared with gs through [`without_crop`].
fn trimless(doc: &ifpdf_model::Document) -> Vec<bool> {
    (1..=doc.page_count())
        .map(|n| {
            doc.page(n)
                .and_then(|p| p.ok())
                .and_then(|p| p.declared(ifpdf_model::BoxKind::Trim).ok())
                .and_then(|d| d.value)
                .is_none_or(|c| c.0[0] == c.0[2] || c.0[1] == c.0[3])
        })
        .collect()
}

/// A case: arguments after `-o <output>` (inputs are names in the test folder), the output (`%d` —
/// a file per page) and the visible sizes of the output pages by the construction of the
/// synthetics.
struct Case {
    name: &'static str,
    args: &'static [&'static str],
    out: &'static str,
    sizes: &'static [[f64; 2]],
    /// A deliberate difference: pages without a box `-dUse<Box>Box` are compared with gs through
    /// [`without_crop`].
    crop_kept: bool,
}

const A: [[f64; 2]; 4] = [[100.0, 50.0], [110.0, 60.0], [120.0, 70.0], [130.0, 80.0]];
const B: [[f64; 2]; 2] = [[200.0, 100.0], [210.0, 110.0]];

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "one input",
            args: &["a.pdf"],
            out: "x.pdf",
            sizes: &A,
            crop_kept: false,
        },
        Case {
            name: "FirstPage/LastPage",
            args: &["-dFirstPage=2", "-dLastPage=3", "a.pdf"],
            out: "x.pdf",
            sizes: &[A[1], A[2]],
            crop_kept: false,
        },
        Case {
            name: "PageList",
            args: &["-sPageList=1,3,4", "a.pdf"],
            out: "x.pdf",
            sizes: &[A[0], A[2], A[3]],
            crop_kept: false,
        },
        Case {
            name: "two inputs",
            args: &["a.pdf", "b.pdf"],
            out: "x.pdf",
            sizes: &[A[0], A[1], A[2], A[3], B[0], B[1]],
            crop_kept: false,
        },
        Case {
            name: "повтор входа со своими страницами",
            args: &["-sPageList=3", "a.pdf", "-sPageList=1,2", "a.pdf"],
            out: "x.pdf",
            sizes: &[A[2], A[0], A[1]],
            crop_kept: false,
        },
        Case {
            name: "%d",
            args: &["a.pdf", "-sPageList=2", "b.pdf"],
            out: "p%d.pdf",
            sizes: &[A[0], A[1], A[2], A[3], B[1]],
            crop_kept: false,
        },
        // boxes: TrimBox 160 × 160; off: TrimBox 160 × 160 away from the origin; rot:
        // TrimBox 160 × 80 and `/Rotate 90` — visible 80 × 160.
        Case {
            name: "UseTrimBox",
            args: &["-dUseTrimBox", "boxes.pdf", "off.pdf", "rot.pdf"],
            out: "x.pdf",
            sizes: &[[160.0, 160.0], [160.0, 160.0], [80.0, 160.0]],
            crop_kept: false,
        },
        // `/UserUnit 2` on a 72 × 36 page: visible 144 × 72, with the key — 72 × 36.
        Case {
            name: "NoUserUnit",
            args: &["-dNoUserUnit", "uu.pdf"],
            out: "x.pdf",
            sizes: &[[72.0, 36.0]],
            crop_kept: false,
        },
        Case {
            name: "UserUnit без ключа",
            args: &["uu.pdf"],
            out: "x.pdf",
            sizes: &[[144.0, 72.0]],
            crop_kept: false,
        },
        // Without TrimBox: in ours CropBox stays — visible 190 × 190; gs — 200 × 200 (MediaBox),
        // the content clipped by CropBox. The difference is recorded.
        Case {
            name: "UseTrimBox без TrimBox",
            args: &["-dUseTrimBox", "croponly.pdf"],
            out: "x.pdf",
            sizes: &[[190.0, 190.0]],
            crop_kept: true,
        },
    ]
}

fn synth(d: &Path) {
    let all = "/CropBox [5 5 195 195] /BleedBox [10 10 190 190] /TrimBox [20 20 180 180] \
               /ArtBox [30 30 170 170]";
    let size = |s: &[[f64; 2]]| -> Vec<(u32, u32)> {
        s.iter().map(|[w, h]| (*w as u32, *h as u32)).collect()
    };
    let files = [
        ("a.pdf", sizes_pdf(&size(&A))),
        ("b.pdf", sizes_pdf(&size(&B))),
        ("boxes.pdf", boxes_pdf("0 0 200 200", all)),
        (
            "off.pdf",
            boxes_pdf("100 50 300 250", "/TrimBox [120 70 280 230]"),
        ),
        (
            "rot.pdf",
            boxes_pdf("0 0 200 200", "/TrimBox [20 20 180 100] /Rotate 90"),
        ),
        ("uu.pdf", boxes_pdf("0 0 72 36", "/UserUnit 2")),
        (
            "croponly.pdf",
            boxes_pdf("0 0 200 200", "/CropBox [5 5 195 195]"),
        ),
    ];
    for (name, bytes) in files {
        std::fs::write(d.join(name), bytes).expect("synthetics");
    }
}

/// Run `program [gs] -q -sDEVICE=pdfwrite -o <sub>/<out> args…` in the folder `d`; the result —
/// the output files in page order (`%d` — by number) or the code and stderr.
fn try_produce(
    program: &Path,
    d: &Path,
    sub: &str,
    case: &Case,
) -> Result<Vec<Vec<u8>>, (Option<i32>, String)> {
    let folder = d.join(sub);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("output folder");
    let target = format!("{sub}/{}", case.out);
    // gs and our binary — by one command line.
    let mut args = vec!["-q", "-sDEVICE=pdfwrite", "-o", &target];
    args.extend_from_slice(case.args);
    let o = call(program, &args, d);
    if o.status.code() != Some(0) {
        return Err((
            o.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        ));
    }
    Ok(if case.out.contains("%d") {
        (1..)
            .map(|n| folder.join(case.out.replace("%d", &n.to_string())))
            .take_while(|p| p.exists())
            .map(|p| std::fs::read(p).expect("output"))
            .collect()
    } else {
        vec![std::fs::read(folder.join(case.out)).expect("output")]
    })
}

/// [`try_produce`] with code 0.
fn produce(program: &Path, d: &Path, sub: &str, case: &Case) -> Vec<Vec<u8>> {
    try_produce(program, d, sub, case).unwrap_or_else(|(code, text)| {
        panic!("{} {}: code {code:?}: {text}", program.display(), case.name)
    })
}

fn all_sheets(files: &[Vec<u8>]) -> Vec<Sheet> {
    files.iter().flat_map(|f| sheets(f)).collect()
}

/// K9 on the step 0 synthetics.
#[test]
fn k9_synthetic() {
    let d = dir("k9");
    synth(&d);
    let gs = !without_gs("k9_synthetic");
    if gs {
        gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    }
    for case in cases() {
        let ours = produce(&bin(), &d, "o", &case);
        // Determinism (principle 5): a second run — the same bytes.
        assert_eq!(
            ours,
            produce(&bin(), &d, "o", &case),
            "{}: two runs",
            case.name
        );
        let mine = all_sheets(&ours);
        let sizes: Vec<[f64; 2]> = mine.iter().map(|s| s.size).collect();
        assert!(
            sizes.len() == case.sizes.len()
                && sizes.iter().zip(case.sizes).all(|(a, b)| near(a, b)),
            "{}: sizes {sizes:?}, expectation {:?}",
            case.name,
            case.sizes
        );
        if case.out.contains("%d") {
            assert_eq!(ours.len(), case.sizes.len(), "{}: files", case.name);
        }
        if gs {
            let theirs = produce(Path::new(GS), &d, "g", &case);
            assert_eq!(theirs.len(), ours.len(), "{}: gs files", case.name);
            let compared: Vec<Sheet> = if case.crop_kept {
                let kept: Vec<Sheet> = mine.iter().filter_map(without_crop).collect();
                assert_eq!(
                    kept.len(),
                    mine.len(),
                    "{}: CropBox did not stay",
                    case.name
                );
                kept
            } else {
                mine.clone()
            };
            if let Err(e) = agree(&all_sheets(&theirs), &compared, None) {
                panic!("{}: {e}", case.name);
            }
        }
    }
}

/// Files of the public corpus: `PDFE_S147_CORPUS` — a folder, `*.pdf` recursively; names only in
/// stderr.
///
fn corpus() -> Vec<PathBuf> {
    let root = std::env::var_os("PDFE_S147_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            gsref::cli::main_checkout()
                .expect("main checkout")
                .join("corpus-private/web")
        });
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// References of the value to the objects `ids`.
fn refers(object: &Object, ids: &[ObjId]) -> bool {
    match object {
        Object::Ref(id) => ids.contains(id),
        Object::Array(items) => items.iter().any(|i| refers(i, ids)),
        Object::Dict(dict) => dict.iter().any(|(_, v)| refers(v, ids)),
        _ => false,
    }
}

/// K9 on the public corpus: a copy, one page (`-dFirstPage=2 -dLastPage=2` with two or more pages)
/// and `-dUseTrimBox`; in ours and in gs — `-dAutoRotatePages=/None` (no rotation by text). Pages
/// and boxes as in gs (ours — after rotation by `/Rotate`; a page without TrimBox or with a TrimBox
/// of zero area — through [`without_crop`], counted: it equals the number of such input pages for
/// which CropBox is not equal to MediaBox; a page with TrimBox — directly); the render of the
/// output page equals the render of the same input page (at `-dUseTrimBox` — of the input with
/// `page_box: Trim`); the output objects — the old bytes, except the page tree and the objects that
/// referred to removed pages (path (A)); two runs — the same bytes. An input that the model does
/// not open — a skip; a refusal of our CLI (code 1) — a separate count, must be empty (a TrimBox
/// without area in MediaBox — its own count); a gs output that our model does not read — counted,
/// not an error. `cargo test -p ifpdf --test pdfwrite_gs -- --ignored corpus_k9`.
#[test]
#[ignore]
fn corpus_k9() {
    let gs = !without_gs("corpus_k9");
    if gs {
        gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    }
    let d = dir("k9-corpus");
    let options = ifpdf_render::Options::default();
    let mut trim_options = ifpdf_render::Options::default();
    trim_options.page_box = ifpdf_model::BoxKind::Trim;
    let (mut checked, mut skipped, mut unrendered) = (0usize, 0usize, 0usize);
    let (mut compared, mut gs_unread, mut gs_failed, mut turned) = (0usize, 0usize, 0usize, 0usize);
    let (mut crop_kept, mut crop_expected, mut no_area) = (0usize, 0usize, 0usize);
    let mut refused: Vec<String> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    const NONE: &str = "-dAutoRotatePages=/None";
    for (index, path) in corpus().iter().enumerate() {
        let label = format!("#{index} {}", path.display());
        let input = std::fs::read(path).expect("input");
        std::fs::write(d.join("in.pdf"), &input).expect("a copy of the input");
        let Some(count) = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(input.clone()),
            &ifpdf_model::Limits::default(),
        )
        .ok()
        .map(|doc| doc.page_count()) else {
            eprintln!("{label}: the input does not open — skipped");
            skipped += 1;
            continue;
        };
        let mut runs: Vec<(&str, &[&str], usize)> = vec![("копия", &[NONE, "in.pdf"], 1)];
        if count >= 2 {
            runs.push((
                "стр. 2",
                &[NONE, "-dFirstPage=2", "-dLastPage=2", "in.pdf"],
                2,
            ));
        }
        runs.push(("UseTrimBox", &[NONE, "-dUseTrimBox", "in.pdf"], 1));
        for (name, args, first) in runs {
            let trim = name == "UseTrimBox";
            let case = Case {
                name,
                args,
                out: "x.pdf",
                sizes: &[],
                crop_kept: trim,
            };
            let ours = match try_produce(&bin(), &d, "o", &case) {
                Ok(files) => files.into_iter().next().expect("output"),
                Err((code, text)) => {
                    let first_line = text.lines().next().unwrap_or("").to_owned();
                    if code == Some(1) && trim && first_line.contains("has no area inside MediaBox")
                    {
                        eprintln!("{label} {name}: a TrimBox without area in MediaBox — refusal");
                        no_area += 1;
                    } else if code == Some(1) {
                        refused.push(format!("{label} {name}: {first_line}"));
                    } else {
                        failures.push(format!("{label} {name}: код {code:?}: {first_line}"));
                    }
                    continue;
                }
            };
            checked += 1;
            let again = produce(&bin(), &d, "o", &case).remove(0);
            if again != ours {
                failures.push(format!("{label} {name}: two runs — different bytes"));
            }
            let Ok(mine) = catch_unwind(AssertUnwindSafe(|| sheets(&ours))) else {
                failures.push(format!("{label} {name}: our output is not readable"));
                continue;
            };
            if gs {
                match try_produce(Path::new(GS), &d, "g", &case) {
                    // A gs output that our model does not read — without a box check, counted.
                    Ok(theirs) => match catch_unwind(AssertUnwindSafe(|| all_sheets(&theirs))) {
                        Ok(theirs) => {
                            compared += 1;
                            // Input pages without TrimBox: CropBox ≠ MediaBox — the path from the
                            // input to the expected number `without_crop`.
                            let (bare, input_sheets) = if trim {
                                let src = open(&input);
                                (trimless(&src), catch_unwind(|| sheets(&input)).ok())
                            } else {
                                (Vec::new(), None)
                            };
                            if let Some(input_sheets) = &input_sheets {
                                crop_expected += input_sheets
                                    .iter()
                                    .zip(&bare)
                                    .filter(|(i, b)| **b && !near(&i.boxes[1], &i.boxes[0]))
                                    .count();
                            }
                            let ours_as_gs: Vec<Sheet> = mine
                                .iter()
                                .enumerate()
                                .map(|(k, o)| {
                                    let bare = bare.get(first - 1 + k).copied().unwrap_or(false);
                                    match without_crop(o).filter(|_| trim && bare) {
                                        Some(sheet) => {
                                            if input_sheets.is_some() {
                                                crop_kept += 1;
                                            }
                                            sheet
                                        }
                                        None => o.clone(),
                                    }
                                })
                                .collect();
                            if let Err(e) = agree(&theirs, &ours_as_gs, Some(&mut turned)) {
                                failures.push(format!("{label} {name}: {e}"));
                            }
                        }
                        Err(_) => {
                            eprintln!(
                                "{label} {name}: the gs output is not readable — no box check"
                            );
                            gs_unread += 1;
                        }
                    },
                    Err((code, _)) => {
                        eprintln!("{label} {name}: gs refused ({code:?}) — no box check");
                        gs_failed += 1;
                    }
                }
            }
            // The render of the output pages = the render of the same input pages (at
            // `-dUseTrimBox` — by TrimBox).
            let input_options = if trim { &trim_options } else { &options };
            for k in 0..mine.len() {
                let at = catch_unwind(AssertUnwindSafe(|| {
                    plates(&input, first + k, input_options)
                }));
                let Ok(want) = at else {
                    unrendered += 1;
                    continue;
                };
                let got = catch_unwind(AssertUnwindSafe(|| plates(&ours, k + 1, &options)));
                if got.ok() != Some(want) {
                    failures.push(format!("{label} {name}: render of page {}", first + k));
                }
            }
            // Untouched objects: the old bytes, except the page tree and those that referred to
            // removed pages.
            let (before, after) = (raws(&input), raws(&ours));
            let (src, out) = (open(&input), open(&ours));
            let kept: Vec<ObjId> = (1..=out.page_count())
                .filter_map(|n| out.page(n).and_then(|p| p.ok()).and_then(|p| p.id()))
                .collect();
            let removed: Vec<ObjId> = (1..=src.page_count())
                .filter_map(|n| src.page(n).and_then(|p| p.ok()).and_then(|p| p.id()))
                .filter(|id| !kept.contains(id))
                .collect();
            for (number, raw) in &after {
                let Some(old) = before.get(number) else {
                    continue;
                };
                if old == raw {
                    continue;
                }
                let id = ObjId::new(*number, 0);
                let value = src.value(id).ok().flatten();
                let tree = value.as_ref().and_then(|v| v.dict()).is_some_and(|dict| {
                    matches!(dict.get(b"Type"), Some(Object::Name(n))
                        if matches!(n.as_bytes(), b"Page" | b"Pages"))
                });
                let dropped = value
                    .as_ref()
                    .is_some_and(|v| match (v.object(), v.stream()) {
                        (Some(object), _) => refers(object, &removed),
                        (None, Some(stream)) => {
                            stream.dict.iter().any(|(_, x)| refers(x, &removed))
                        }
                        (None, None) => false,
                    });
                if !tree && !dropped {
                    failures.push(format!("{label} {name}: object {number} changed"));
                }
            }
        }
    }
    eprintln!(
        "corpus_k9: checked {checked}, skipped inputs {skipped}, CLI refusals {}, TrimBox without area {no_area}, without the input render {unrendered}; compared with gs {compared}, gs output not readable {gs_unread}, gs refused {gs_failed}; pages without TrimBox (CropBox kept) {crop_kept} of {crop_expected} by the input, pages with a gs rotation beyond /Rotate {turned}",
        refused.len()
    );
    assert!(checked > 0, "the corpus is empty");
    assert!(refused.is_empty(), "CLI refusals:\n{}", refused.join("\n"));
    // With `-dAutoRotatePages=/None` gs does not rotate beyond `/Rotate` (the P2 run of edits).
    assert_eq!(turned, 0, "pages with a gs rotation beyond /Rotate");
    // CropBox stays exactly on pages without TrimBox (or with a zero one) where it is not equal to
    // MediaBox.
    assert_eq!(
        crop_kept, crop_expected,
        "pages without TrimBox with CropBox"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
