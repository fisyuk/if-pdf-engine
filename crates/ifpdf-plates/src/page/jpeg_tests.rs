//! Composite CMYK JPEG `jpegcmyk`: the [`PageWriter`] file is the `ifpdf_jpeg` output of 255
//! − the PAM composite; after the decoder — 255 − ink; against gs — ±2 after the decoder.
//!

use std::io::Cursor;
use std::path::Path;
use std::process::Command;

use ifpdf_jpeg::{EncodeOptions, Image, Limits, OutColor, Pixels, Subsampling, decode};

use super::*;
use crate::size::jpeg_cmyk_worst;

/// The spot ink `Gold` with the alternate `C1 [0 0.2 0.8 0.1]` in units of the equivalent.
const GOLD: Equivalent = Equivalent([0, 6552, 26208, 3276]);

fn specs() -> Vec<PlateSpec> {
    Equivalent::PROCESS
        .into_iter()
        .chain([GOLD])
        .map(|e| PlateSpec {
            bits: Bits::Eight,
            equivalent: Some(e),
        })
        .collect()
}

/// Noise: a linear congruential series (Knuth, MMIX), the high byte.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (s >> 56) as u8
        })
        .collect()
}

/// Composite files of a page `w × h` from plates `plates` (one band, one thread).
fn composites(
    w: u32,
    h: u32,
    plates: &[Vec<u8>],
    files: Vec<FileSpec<Cursor<Vec<u8>>>>,
) -> Vec<Vec<u8>> {
    let mut writer = PageWriter::new(w, h, 72, specs(), files, 1, u64::MAX).unwrap();
    let inks: Vec<Ink<'_>> = plates.iter().map(|p| Ink::U8(p)).collect();
    writer.rows(0, h, &inks).unwrap();
    writer
        .finish()
        .unwrap()
        .into_iter()
        .map(|(cursor, len)| {
            let bytes = cursor.into_inner();
            assert_eq!(bytes.len() as u64, len, "file length");
            bytes
        })
        .collect()
}

/// PAM data after `ENDHDR`.
fn pam_data(pam: &[u8]) -> &[u8] {
    const END: &[u8] = b"ENDHDR\n";
    let at = pam
        .windows(END.len())
        .position(|w| w == END)
        .expect("ENDHDR");
    &pam[at + END.len()..]
}

/// `ifpdf_jpeg` of 255 − composite: `Pixels::Cmyk` without YCC, without density.
fn encode_inverted(w: u32, h: u32, composite: &[u8], quality: u8, icc: Option<&[u8]>) -> Vec<u8> {
    let inverted: Vec<u8> = composite.iter().map(|v| 255 - v).collect();
    let image = Image {
        width: w,
        height: h,
        pixels: Pixels::Cmyk,
        data: &inverted,
    };
    let options = EncodeOptions {
        quality,
        subsampling: Subsampling::S420,
        ycc: Some(false),
        ppi: None,
    };
    ifpdf_jpeg::encode_with_icc(&image, &options, icc).unwrap()
}

fn decoded_cmyk(jpeg: &[u8], w: u32, h: u32) -> Vec<u8> {
    let d = decode(jpeg, &Limits::default(), None).unwrap();
    assert_eq!((d.width, d.height, d.color), (w, h, OutColor::Cmyk));
    d.data
}

/// K3-P1: the JPEG composite is byte for byte equal to `ifpdf_jpeg` of 255 − the PAM composite of
/// the same plates with the same quality and profile (two APP2 pieces); on q100 noise the file is
/// not larger than the estimate [`jpeg_cmyk_worst`].
#[test]
fn jpeg_composite_is_pdfe_jpeg_of_inverted_pam() {
    let (w, h) = (61, 43);
    let plates: Vec<Vec<u8>> = (0..5).map(|i| noise(w as usize * h as usize, i)).collect();
    let icc: Arc<[u8]> = noise(70_000, 99).into();
    let files = vec![
        FileSpec::new(
            FileContent::Composite,
            FileFormat::Pam,
            Cursor::new(Vec::new()),
        ),
        FileSpec::new(
            FileContent::Composite,
            FileFormat::Jpeg { quality: 100 },
            Cursor::new(Vec::new()),
        )
        .with_icc(icc.clone()),
    ];
    let out = composites(w, h, &plates, files);
    let composite = pam_data(&out[0]);
    assert_eq!(composite.len(), w as usize * h as usize * 4);
    assert_eq!(out[1], encode_inverted(w, h, composite, 100, Some(&icc)));
    assert!(out[1].len() as u64 <= jpeg_cmyk_worst(w, h, Some(icc.len())));
}

/// 'Format': a solid fill after the decoder — 255 − the composite ink ±1.
#[test]
fn jpeg_composite_solid_decodes_to_inverted_ink() {
    let (w, h) = (24, 16);
    let values = [77u8, 0, 200, 13, 128];
    let plates: Vec<Vec<u8>> = values.iter().map(|&v| vec![v; (w * h) as usize]).collect();
    let rows: Vec<(&[u8], Equivalent)> = plates
        .iter()
        .zip(specs())
        .map(|(p, s)| (&p[..w as usize], s.equivalent.unwrap()))
        .collect();
    let mut ink = vec![0u8; w as usize * 4];
    composite_row8(&rows, &mut ink);
    let files = vec![FileSpec::new(
        FileContent::Composite,
        FileFormat::Jpeg { quality: 75 },
        Cursor::new(Vec::new()),
    )];
    let out = composites(w, h, &plates, files);
    let data = decoded_cmyk(&out[0], w, h);
    for (i, &v) in data.iter().enumerate() {
        let want = 255 - ink[i % 4];
        assert!(v.abs_diff(want) <= 1, "byte {i}: {v} against {want}");
    }
}

const GS: &str = "/opt/homebrew/bin/gs";

/// Whether the comparison with gs runs: as `gs_ready` in `tests/gs_composite.rs` — outside macOS
/// and with `PDFE_GSREF_SKIP=1` it is skipped.
fn gs_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: skipped — the comparison with gs only on macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("{test}: skipped — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

/// A page 40 × 24 pt of solid process fills.
fn solid_pdf() -> Vec<u8> {
    let content = "0.3 0 0 0 k 0 0 16 24 re f 0 0.6 0.2 0.1 k 16 0 13 24 re f \
                   0.1 0.9 0.8 0.05 k 29 0 11 12 re f 0 0 0 1 k 29 12 11 12 re f";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 24] /Contents 4 0 R >>".to_string(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ),
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for at in offsets {
        pdf.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

fn gs(device: &str, input: &Path, output: &Path) -> Vec<u8> {
    let status = Command::new(GS)
        .args([
            "-q",
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-r72",
            "-dJPEGQ=75",
        ])
        .arg(format!("-sDEVICE={device}"))
        .arg(format!("-sOutputFile={}", output.display()))
        .arg(input)
        .status()
        .unwrap();
    assert!(status.success(), "gs {device}: {status}");
    std::fs::read(output).unwrap()
}

/// Comparison with gs: gs `jpegcmyk` and `ifpdf_jpeg` of 255 − the composite of gs `pamcmyk32` of
/// the same page (quality 75) after the decoder — ±2. Our composite equals gs `pamcmyk32` (P3), the
/// `PageWriter` file is `ifpdf_jpeg` of it (the test above): what is compared is the JPEG write.
#[test]
fn jpeg_composite_matches_gs_after_decoding() {
    if !gs_ready("jpeg_composite_matches_gs_after_decoding") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdfe-plates-jpegcmyk-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("solid").with_extension("pdf");
    std::fs::write(&input, solid_pdf()).unwrap();
    let pam = gs(
        "pamcmyk32",
        &input,
        &dir.join("composite").with_extension("pam"),
    );
    let jpeg = gs(
        "jpegcmyk",
        &input,
        &dir.join("composite").with_extension("jpg"),
    );
    std::fs::remove_dir_all(&dir).unwrap();
    let (w, h) = (40, 24);
    let composite = pam_data(&pam);
    assert_eq!(composite.len(), w as usize * h as usize * 4);
    let theirs = decoded_cmyk(&jpeg, w, h);
    let ours = decoded_cmyk(&encode_inverted(w, h, composite, 75, None), w, h);
    let worst = theirs
        .iter()
        .zip(&ours)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(worst <= 2, "the largest difference {worst}");
}
