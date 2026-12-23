//! External readers of an edited document: `pdfinfo -box` — boxes and rotation, Ghostscript
//! `pgmraw -r72` — the raster sizes of the pages with rotation taken into account. Skipped if
//! there is no `/opt/homebrew/bin/pdfinfo` or `gs`. External programs — one at a time.
mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{build, objects, stream};
use ifpdf_model::{BoxKind, Bytes, Document, Layout, Limits, Rect, SaveOptions};

const PDFINFO: &str = "/opt/homebrew/bin/pdfinfo";
const GS: &str = "/opt/homebrew/bin/gs";

fn rect(left: f64, bottom: f64, right: f64, top: f64) -> Rect {
    Rect {
        left,
        bottom,
        right,
        top,
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The boxes and rotation of pages by `pdfinfo -box`: (MediaBox, CropBox, BleedBox, TrimBox,
/// ArtBox, rot) per page.
fn pdfinfo(path: &Path, pages: usize) -> Vec<(Vec<[f64; 4]>, u16)> {
    let out = Command::new(PDFINFO)
        .args(["-box", "-f", "1", "-l", &pages.to_string()])
        .arg(path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let mut result = vec![(Vec::new(), 0u16); pages];
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.first() != Some(&"Page") || tokens.len() < 4 {
            continue;
        }
        let Ok(number) = tokens[1].parse::<usize>() else {
            continue;
        };
        let slot = &mut result[number - 1];
        match tokens[2] {
            "rot:" => slot.1 = tokens[3].parse().unwrap(),
            "MediaBox:" | "CropBox:" | "BleedBox:" | "TrimBox:" | "ArtBox:" => {
                let values: Vec<f64> = tokens[3..7].iter().map(|t| t.parse().unwrap()).collect();
                slot.0.push([values[0], values[1], values[2], values[3]]);
            }
            _ => {}
        }
    }
    result
}

/// The width and height of the page rasters of `gs -sDEVICE=pgmraw -r72`.
fn gs_sizes(path: &Path, dir: &Path) -> Vec<(usize, usize)> {
    let pattern = dir.join("p%d.pgm");
    let out = Command::new(GS)
        .args([
            "-q",
            "-dNOPAUSE",
            "-dBATCH",
            "-dSAFER",
            "-sDEVICE=pgmraw",
            "-r72",
        ])
        .arg(format!("-sOutputFile={}", pattern.display()))
        .arg(path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut sizes = Vec::new();
    for number in 1.. {
        let Ok(bytes) = std::fs::read(dir.join(format!("p{number}.pgm"))) else {
            break;
        };
        // The PGM header: `P5`, comment lines `#…`, width and height.
        let header = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]).to_string();
        let mut fields = header
            .lines()
            .filter(|line| !line.starts_with('#'))
            .flat_map(str::split_whitespace);
        assert_eq!(fields.next(), Some("P5"));
        let width = fields.next().unwrap().parse().unwrap();
        let height = fields.next().unwrap().parse().unwrap();
        sizes.push((width, height));
    }
    sizes
}

#[test]
fn external_readers_see_the_edits() {
    if !Path::new(PDFINFO).exists() || !Path::new(GS).exists() {
        eprintln!("skipped: no {PDFINFO} or {GS}");
        return;
    }
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] /MediaBox [0 0 200 100] \
             /Resources << >> /Rotate 90 >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>"),
        (4, "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>"),
        (5, "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>"),
    ]);
    list.push((6, stream("", "0 g 0 0 20 20 re f")));
    let source = build("1.7", &list, "", &[]);
    let mut doc = Document::open(Bytes::from(source), &Limits::default()).unwrap();
    doc.set_boxes(&[
        (2, BoxKind::Media, Some(rect(0.0, 0.0, 300.0, 150.0))),
        (2, BoxKind::Trim, Some(rect(10.0, 10.0, 290.0, 140.0))),
        (3, BoxKind::Crop, Some(rect(5.0, 5.0, 195.0, 95.0))),
    ])
    .unwrap();
    let saved = doc
        .save(&SaveOptions {
            layout: Layout::Classic,
            ..SaveOptions::default()
        })
        .unwrap();
    let dir = std::env::temp_dir().join(format!("pdfe-s126-ext-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let _scratch = Scratch(dir.clone());
    let path = dir.join("out.pdf");
    std::fs::write(&path, &saved.bytes[..]).unwrap();
    let out = Document::open(Bytes::from(saved.bytes.to_vec()), &Limits::default()).unwrap();
    let count = out.page_count();
    assert_eq!(count, 3);
    let info = pdfinfo(&path, count);
    let sizes = gs_sizes(&path, &dir);
    assert_eq!(sizes.len(), count);
    for number in 1..=count {
        let page = out.page(number).unwrap().unwrap();
        let expected: Vec<[f64; 4]> = [
            BoxKind::Media,
            BoxKind::Crop,
            BoxKind::Bleed,
            BoxKind::Trim,
            BoxKind::Art,
        ]
        .iter()
        .map(|kind| {
            let r = page.effective(*kind).unwrap().value;
            [r.left, r.bottom, r.right, r.top]
        })
        .collect();
        let (boxes, rot) = &info[number - 1];
        assert_eq!(boxes, &expected, "page {number}");
        assert_eq!(*rot, page.rotate(), "page {number}");
        let media = page.media_box();
        let (w, h) = (
            (media.right - media.left) as usize,
            (media.top - media.bottom) as usize,
        );
        let expected = if page.rotate() % 180 == 0 {
            (w, h)
        } else {
            (h, w)
        };
        assert_eq!(sizes[number - 1], expected, "page {number}");
    }
}
