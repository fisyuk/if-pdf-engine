//! Runs of `pdfwrite` and the comparison of page boxes, shared by `tests/pdfwrite_gs.rs` and
//! the test over a corpus.

use std::path::Path;

use crate::common::{call, open};

/// gs of the stands: the same path as `gsref`.
pub const GS: &str = gsref::manifest::DEFAULT_GS;

/// gs is checked only on macOS (the `gsref` path and manifest).
pub fn without_gs(test: &str) -> bool {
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
pub struct Sheet {
    pub size: [f64; 2],
    pub rotate: u16,
    pub boxes: [[f64; 4]; 5],
    pub unit: f64,
}

/// Pages of a file in number order.
pub fn sheets(bytes: &[u8]) -> Vec<Sheet> {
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
pub fn near(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
}

/// Boxes rotated clockwise by `angle` (as `/Rotate`, ISO 32000-2 §7.7.3.3);
/// the origin is at MediaBox, `boxes[0]` is MediaBox.
pub fn turn(boxes: &[[f64; 4]; 5], angle: u16) -> [[f64; 4]; 5] {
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
pub fn agree(gs: &[Sheet], ours: &[Sheet], mut turned: Option<&mut usize>) -> Result<(), String> {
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
pub fn without_crop(o: &Sheet) -> Option<Sheet> {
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

/// A case: arguments after `-o <output>` (inputs are names in the test folder), the output (`%d` —
/// a file per page) and the visible sizes of the output pages by the construction of the
/// synthetics.
pub struct Case {
    pub name: &'static str,
    pub args: &'static [&'static str],
    pub out: &'static str,
    /// Read by `tests/pdfwrite_gs.rs` alone.
    #[allow(dead_code)]
    pub sizes: &'static [[f64; 2]],
    /// A deliberate difference: pages without a box `-dUse<Box>Box` are compared with gs through
    /// [`without_crop`].
    #[allow(dead_code)]
    pub crop_kept: bool,
}

/// Run `program [gs] -q -sDEVICE=pdfwrite -o <sub>/<out> args…` in the folder `d`; the result —
/// the output files in page order (`%d` — by number) or the code and stderr.
pub fn try_produce(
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
pub fn produce(program: &Path, d: &Path, sub: &str, case: &Case) -> Vec<Vec<u8>> {
    try_produce(program, d, sub, case).unwrap_or_else(|(code, text)| {
        panic!("{} {}: code {code:?}: {text}", program.display(), case.name)
    })
}

pub fn all_sheets(files: &[Vec<u8>]) -> Vec<Sheet> {
    files.iter().flat_map(|f| sheets(f)).collect()
}
