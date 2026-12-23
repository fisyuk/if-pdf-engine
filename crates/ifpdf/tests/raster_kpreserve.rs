//! Raster `-dKPreserve`. The expectations are gs 10.08.0 pixels on the same synthetics
//! (DeviceCMYK under `-sDefaultCMYKProfile` in gs coincided with it), ±1.
//!
//!
mod common;

use std::path::{Path, PathBuf};

use common::{bin, call, dir};

/// Inputs: the six values of §3, `0.5 0 0 1`, `0.5 0.3 0.2 0.1`.
const VALS: [&str; 8] = [
    "0 0 0 1",
    "0 0 0 0.5",
    "0 0 0 0.2",
    "0.2 0.3 0.4 0",
    "0.01 0 0 1",
    "0.5 0.4 0.3 0.6",
    "0.5 0 0 1",
    "0.5 0.3 0.2 0.1",
];

/// gs `pamcmyk32`: `-dKPreserve=1`, `=2` (C, M, Y, K).
const PAM: [[[u8; 4]; 8]; 2] = [
    [
        [0, 0, 0, 255],
        [0, 0, 0, 140],
        [0, 0, 0, 62],
        [51, 78, 101, 11],
        [42, 38, 33, 242],
        [174, 143, 115, 119],
        [244, 179, 125, 196],
        [140, 84, 61, 22],
    ],
    [
        [0, 0, 0, 255],
        [0, 0, 0, 140],
        [0, 0, 0, 62],
        [59, 82, 105, 0],
        [42, 38, 33, 242],
        [137, 106, 74, 162],
        [244, 179, 125, 196],
        [135, 78, 55, 34],
    ],
];

/// gs `pamcmyk32`: `-dKPreserve=1 -dBlackPtComp=0`.
///
const PAM_NO_BPC: [[u8; 4]; 8] = [
    [0, 0, 0, 255],
    [0, 0, 0, 140],
    [0, 0, 0, 62],
    [51, 80, 103, 12],
    [48, 45, 35, 250],
    [182, 150, 116, 131],
    [243, 202, 119, 201],
    [143, 86, 61, 23],
];

/// gs `tiffsep`, the plates Cyan, Magenta, Yellow, Black (0 — full ink): `=1`, `=2`.
const TIFFSEP: [[[u8; 4]; 8]; 2] = [
    [
        [255, 255, 255, 0],
        [255, 255, 255, 115],
        [255, 255, 255, 194],
        [204, 177, 154, 245],
        [213, 218, 223, 12],
        [81, 112, 140, 136],
        [11, 76, 130, 59],
        [115, 171, 195, 233],
    ],
    [
        [255, 255, 255, 0],
        [255, 255, 255, 115],
        [255, 255, 255, 194],
        [196, 173, 150, 255],
        [213, 218, 223, 12],
        [118, 149, 181, 93],
        [11, 76, 130, 59],
        [120, 177, 201, 222],
    ],
];

fn fixture(path: &str) -> String {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    path.canonicalize()
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .display()
        .to_string()
}

/// Profiles by absolute paths (with a relative one gs 10.08 fails).
fn profile_keys() -> [String; 2] {
    [
        format!(
            "-sOutputICCProfile={}",
            fixture("../ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
        ),
        format!(
            "-sDefaultCMYKProfile={}",
            fixture("../ifpdf-color/tests/fixtures/CGATS001Compat-v2-micro.icc")
        ),
    ]
}

/// A page 80 × 10 pt: eight 10 × 10 DeviceCMYK squares of the inputs [`VALS`].
fn write_input(d: &Path) {
    let content: String = VALS
        .iter()
        .enumerate()
        .map(|(i, v)| format!("{v} k {} 0 10 10 re f\n", 10 * i))
        .collect();
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 10] /Resources << >> /Contents 4 0 R >>"
            .to_string(),
        common::stream("", &content),
    ];
    std::fs::write(d.join("in.pdf"), common::raw_pdf(&objs)).expect("input");
}

fn run(d: &Path, device: &str, keys: &[&str], out: &str) -> std::process::Output {
    run_with(d, &[device], &profile_keys(), keys, out)
}

fn run_with(
    d: &Path,
    device: &[&str],
    profiles: &[String],
    keys: &[&str],
    out: &str,
) -> std::process::Output {
    let mut args = vec!["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER"];
    args.extend(device);
    args.push("-r72");
    args.extend(profiles.iter().map(String::as_str));
    args.extend(keys);
    args.extend(["-o", out, "in.pdf"]);
    call(&bin(), &args, d)
}

/// Pixels of the square centres of `pamcmyk32`.
fn pam_pixels(bytes: &[u8]) -> Vec<[u8; 4]> {
    let end = bytes
        .windows(7)
        .position(|w| w == b"ENDHDR\n")
        .expect("PAM header")
        + 7;
    let head = String::from_utf8_lossy(&bytes[..end]);
    let width: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("WIDTH "))
        .and_then(|w| w.trim().parse().ok())
        .expect("WIDTH");
    let data = &bytes[end..];
    (0..8)
        .map(|i| {
            let at = (5 * width + 5 + 10 * i) * 4;
            [data[at], data[at + 1], data[at + 2], data[at + 3]]
        })
        .collect()
}

/// Samples of an uncompressed 8-bit TIFF of one plane (little-endian, as `tiffsep` writes).
fn tiff_samples(bytes: &[u8]) -> (usize, Vec<u8>) {
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize;
    let u32_at = |at: usize| {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize
    };
    assert_eq!(&bytes[..2], b"II", "TIFF little-endian");
    let ifd = u32_at(4);
    let mut tags = std::collections::BTreeMap::new();
    for k in 0..u16_at(ifd) {
        let at = ifd + 2 + 12 * k;
        let (kind, count) = (u16_at(at + 2), u32_at(at + 4));
        let value = if kind == 3 && count == 1 {
            u16_at(at + 8)
        } else {
            u32_at(at + 8)
        };
        tags.insert(u16_at(at), (kind, count, value));
    }
    assert_eq!(tags.get(&259).map(|t| t.2), Some(1), "no compression");
    let list = |tag: usize| -> Vec<usize> {
        let (kind, count, value) = tags[&tag];
        if count == 1 {
            return vec![value];
        }
        (0..count)
            .map(|k| match kind {
                3 => u16_at(value + 2 * k),
                _ => u32_at(value + 4 * k),
            })
            .collect()
    };
    let data = list(273)
        .into_iter()
        .zip(list(279))
        .flat_map(|(off, len)| bytes[off..off + len].to_vec())
        .collect();
    (tags[&256].2, data)
}

fn tiffsep_pixels(d: &Path) -> Vec<[u8; 4]> {
    let planes: Vec<(usize, Vec<u8>)> = ["Cyan", "Magenta", "Yellow", "Black"]
        .iter()
        .map(|name| {
            let path = d.join(format!("out({name}).tif"));
            tiff_samples(
                &std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
            )
        })
        .collect();
    (0..8)
        .map(|i| {
            let mut px = [0u8; 4];
            for (slot, (width, data)) in px.iter_mut().zip(&planes) {
                *slot = data[5 * width + 5 + 10 * i];
            }
            px
        })
        .collect()
}

fn near(got: &[[u8; 4]], want: &[[u8; 4]; 8], what: &str) {
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        let ok = g.iter().zip(w).all(|(a, b)| a.abs_diff(*b) <= 1);
        assert!(ok, "{what}, {}: {g:?}, gs {w:?} ±1", VALS[i]);
    }
}

/// `-dKPreserve=1|2` on `pamcmyk32` and `tiffsep`, `-dKPreserve=1 -dBlackPtComp=0` on
/// `pamcmyk32` — gs pixels ±1.
#[test]
fn kpreserve_matches_gs() {
    let d = dir("kpreserve_gs");
    write_input(&d);
    for (k, key) in ["-dKPreserve=1", "-dKPreserve=2"].iter().enumerate() {
        let out = run(&d, "-sDEVICE=pamcmyk32", &[key], "out.pam");
        assert!(
            out.status.success(),
            "{key}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let pam = std::fs::read(d.join("out.pam")).expect("PAM");
        near(&pam_pixels(&pam), &PAM[k], &format!("pamcmyk32 {key}"));
        let out = run(
            &d,
            "-sDEVICE=tiffsep",
            &[key, "-sCompression=none"],
            "out.tif",
        );
        assert!(
            out.status.success(),
            "{key}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        near(&tiffsep_pixels(&d), &TIFFSEP[k], &format!("tiffsep {key}"));
    }
    let keys = ["-dKPreserve=1", "-dBlackPtComp=0"];
    let out = run(&d, "-sDEVICE=pamcmyk32", &keys, "nobpc.pam");
    assert!(
        out.status.success(),
        "{keys:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pam = std::fs::read(d.join("nobpc.pam")).expect("PAM");
    near(
        &pam_pixels(&pam),
        &PAM_NO_BPC,
        &format!("pamcmyk32 {keys:?}"),
    );
}

/// `-dKPreserve=0` and `-dKPreserve=1 -dKPreserve=0` (the last applies) — the output byte for byte
/// as without the key, code 0, no `Warning`.
#[test]
fn kpreserve_zero_is_default() {
    let d = dir("kpreserve_zero");
    write_input(&d);
    let plain = run(&d, "-sDEVICE=pamcmyk32", &[], "plain.pam");
    assert!(plain.status.success());
    let plain = std::fs::read(d.join("plain.pam")).expect("PAM");
    for keys in [&["-dKPreserve=0"][..], &["-dKPreserve=1", "-dKPreserve=0"]] {
        let out = run(&d, "-sDEVICE=pamcmyk32", keys, "zero.pam");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{keys:?}: {stderr}");
        assert!(!stderr.contains("Warning"), "{keys:?}: {stderr}");
        assert!(
            std::fs::read(d.join("zero.pam")).expect("PAM") == plain,
            "{keys:?}: the output is not as without the key"
        );
    }
}

/// A refusal — code 1, no file: `-dKPreserve=1` on an RGB device, `-dKPreserve=3`,
/// `-dTextKPreserve=3`.
#[test]
fn kpreserve_refusals() {
    let d = dir("kpreserve_refused");
    write_input(&d);
    // RGB is a proof print `png16m -difPDFProof` (`png16m` without it is rejected even without the
    // key; `-sOutputICCProfile` is rejected by itself at a proof print): without a key — code 0,
    // the file exists.
    let proof = ["-sDEVICE=png16m", "-difPDFProof"];
    let cmyk_only = &profile_keys()[1..];
    let plain = run_with(&d, &proof, cmyk_only, &[], "p.png");
    assert_eq!(
        plain.status.code(),
        Some(0),
        "{proof:?}: {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    assert!(d.join("p.png").exists(), "{proof:?}: no file");
    let refused = run_with(&d, &proof, cmyk_only, &["-dKPreserve=1"], "r.png");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(
        refused.status.code(),
        Some(1),
        "{proof:?} -dKPreserve=1: {stderr}"
    );
    assert!(
        !d.join("r.png").exists(),
        "{proof:?} -dKPreserve=1: the file exists"
    );
    assert!(stderr.contains("-dKPreserve=1"), "{proof:?}: {stderr}");
    for (device, key, out) in [
        ("-sDEVICE=pamcmyk32", "-dKPreserve=3", "r3.pam"),
        ("-sDEVICE=pamcmyk32", "-dTextKPreserve=3", "rt.pam"),
    ] {
        let result = run(&d, device, &[key], out);
        assert_eq!(result.status.code(), Some(1), "{device} {key}");
        assert!(!d.join(out).exists(), "{device} {key}: the file exists");
    }
}
