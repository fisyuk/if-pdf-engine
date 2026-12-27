//! `pdfwrite`: image keys: the rows of the table 'gs keys → `ImagePlan`' — the code and the plan
//! field; type C by default, the sizes and the output filter against gs (live gs — via `gsref` if
//! the manifest converges), warnings, a copy without keys.

mod common;

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use common::{dir, page_pdf, raws, stream};
use ifpdf::gs::parse::{self, Item};
use ifpdf::pdfwrite::plan::images;
use ifpdf::{GsEnv, run};
use ifpdf_downsample::{
    ClassEncode, Downsample, ImagePlan, Kind, MonoDownsample, MonoEncode, Recompress, Reencode,
};

const GS: &str = gsref::manifest::DEFAULT_GS;

/// The outcome of an in-process run.
struct Ran {
    code: i32,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite <keys> -o <d>/o.pdf <d>/in.pdf` in process.
fn pdfwrite(d: &Path, keys: &[&str]) -> Ran {
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into()];
    all.extend(keys.iter().map(OsString::from));
    all.extend(["-o".into(), d.join("o.pdf").into(), d.join("in.pdf").into()]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

/// Live gs 10.08.0 with the same keys; `None` — there is no gs or the manifest does not converge.
fn gs(d: &Path, keys: &[&str]) -> Option<Vec<u8>> {
    gsref::manifest::verify(Path::new(GS)).ok()?;
    let out = d.join("gs.pdf");
    let status = Command::new(GS)
        .args(["-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=pdfwrite"])
        .args(keys)
        .arg(format!("-sOutputFile={}", out.display()))
        .arg(d.join("in.pdf"))
        .status()
        .ok()?;
    assert!(status.success(), "gs {keys:?}");
    std::fs::read(out).ok()
}

/// 8-bit noise (a deterministic LCG); in gs and in ours — `FlateDecode` at `Auto`.
fn noise(n: usize) -> Vec<u8> {
    let mut x: u32 = 0x5156_0056;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

/// A page with an image `w × h` (`/ASCIIHexDecode`, lossless) of `size` pt.
fn image_pdf(space: &str, bits: u32, w: usize, h: usize, size: u32) -> Vec<u8> {
    let n = if space == "/DeviceRGB" { 3 } else { 1 };
    let bytes = (w * n * bits as usize).div_ceil(8) * h;
    data_pdf(space, bits, w, h, size, &noise(bytes))
}

/// The same with the samples `data`.
fn data_pdf(space: &str, bits: u32, w: usize, h: usize, size: u32, data: &[u8]) -> Vec<u8> {
    let hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
    page_pdf(
        &format!("q {size} 0 0 {size} 0 0 cm /Im0 Do Q"),
        "/XObject << /Im0 5 0 R >>",
        "",
        "",
        &[stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace {space} \
                 /BitsPerComponent {bits} /Filter /ASCIIHexDecode"
            ),
            &format!("{hex}>"),
        )],
    )
}

/// An RGB 8-bit 'photo' — the input `photo300` of the fixture `auto.txt` P1
/// (`ifpdf-image/examples/gs_fixtures.rs`): gs without keys picks `DCTDecode`.
fn photo(w: u32, h: u32) -> Vec<u8> {
    let mut x: u32 = 7;
    let mut out = Vec::new();
    for y in 0..h {
        for i in 0..w {
            for base in [i * 255 / w, y * 255 / h, (i + y) * 127 / (w + h)] {
                x = (x.wrapping_mul(1_103_515_245).wrapping_add(12_345)) & 0x7FFF_FFFF;
                let noise = i64::from((x >> 16) % 41) - 20;
                out.push((i64::from(base) + noise).clamp(0, 255) as u8);
            }
        }
    }
    out
}

/// The number after the name `key` in the object bytes.
fn number(raw: &[u8], key: &[u8]) -> Option<u32> {
    let at = raw.windows(key.len()).position(|w| w == key)? + key.len();
    let text: String = raw[at..]
        .iter()
        .skip_while(|b| b.is_ascii_whitespace())
        .take_while(|b| b.is_ascii_digit())
        .map(|b| char::from(*b))
        .collect();
    text.parse().ok()
}

/// Output images: sizes and filter (`DCTDecode`, `FlateDecode`, …).
fn images_of(pdf: &[u8]) -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    for raw in raws(pdf).values() {
        let dict_end = raw
            .windows(6)
            .position(|w| w == b"stream")
            .unwrap_or(raw.len());
        let dict = String::from_utf8_lossy(&raw[..dict_end]).replace(' ', "");
        if !dict.contains("/Subtype/Image") {
            continue;
        }
        let filter = [
            "DCTDecode",
            "FlateDecode",
            "ASCIIHexDecode",
            "CCITTFaxDecode",
        ]
        .into_iter()
        .find(|f| dict.contains(&format!("/{f}")))
        .unwrap_or("none");
        out.push((
            number(&raw[..dict_end], b"/Width").unwrap_or(0),
            number(&raw[..dict_end], b"/Height").unwrap_or(0),
            filter.to_owned(),
        ));
    }
    out
}

/// The plan by the command line.
fn plan_of(line: &str) -> Option<ImagePlan> {
    let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    let items = parse::parse(&words, &mut |p| Err(format!("{p}: no @-files"))).expect("parse");
    let switches: Vec<_> = items
        .into_iter()
        .filter_map(|i| match i {
            Item::Switch(s) => Some(s),
            _ => None,
        })
        .collect();
    images::plan(&switches)
}

fn down(target: f64, threshold: f64, kind: Kind) -> Option<Downsample> {
    Some(Downsample {
        target,
        threshold,
        kind,
    })
}

/// Table rows — an `ImagePlan` field (the defaults are the set `/default`; a threshold outside
/// [1, 10] — 1.5 for C and 2.0 for G and M, a target below 1 — 1, §10.2).
///
#[test]
fn rows_fill_plan() {
    assert!(plan_of("").is_none());
    assert!(plan_of("-dDownsampleColorImages=false -dColorImageResolution=72").is_none());
    assert!(plan_of("-dAutoFilterColorImages=false -dColorImageFilter=/FlateEncode").is_none());
    assert!(plan_of("-dPassThroughJPXImages=true -dColorImageDepth=4").is_none());
    let p = plan_of("-dDownsampleColorImages=true").expect("plan");
    assert_eq!(p.color.downsample, down(150.0, 1.5, Kind::Bicubic));
    assert_eq!(p.gray.downsample, None);
    assert_eq!(p.color.encode, ClassEncode::Auto(DCT));
    assert_eq!(p.color.recompress, Recompress::Off);
    assert_eq!(p.reencode_dct, Reencode::Off);
    let p = plan_of("-dDownsampleGrayImages=true -dDownsampleMonoImages=true").expect("plan");
    assert_eq!(p.gray.downsample, down(150.0, 1.5, Kind::Subsample));
    assert_eq!(
        p.mono.downsample,
        Some(MonoDownsample {
            target: 300.0,
            threshold: 1.5
        })
    );
    assert_eq!(p.mono.encode, MonoEncode::Ccitt);
    let p = plan_of(
        "-dDownsampleColorImages=true -dDownsampleGrayImages=true -dColorImageResolution=105 \
         -dGrayImageResolution=0 -dColorImageDownsampleThreshold=0.5 \
         -dGrayImageDownsampleThreshold=11 -dColorImageDownsampleType=/Average \
         -dGrayImageDownsampleType=/Bicubic -dColorImageDepth=4 -dGrayImageDepth=16",
    )
    .expect("plan");
    assert_eq!(p.color.downsample, down(105.0, 1.5, Kind::Average));
    assert_eq!(p.gray.downsample, down(1.0, 2.0, Kind::Bicubic));
    assert_eq!((p.color.depth, p.gray.depth), (Some(4), None));
    let p =
        plan_of("-dDownsampleGrayImages=true -dGrayImageDownsampleThreshold=1.7").expect("plan");
    assert_eq!(p.gray.downsample, down(150.0, 1.7, Kind::Subsample));
    let p = plan_of("-dAutoFilterColorImages=true").expect("plan");
    assert_eq!(
        (p.color.encode, p.color.recompress),
        (ClassEncode::Auto(DCT), Recompress::Auto)
    );
    let p = plan_of("-dAutoFilterGrayImages=false").expect("plan");
    assert_eq!(
        (p.gray.encode, p.gray.recompress),
        (ClassEncode::Dct(DCT), Recompress::Lossy)
    );
    let p = plan_of(
        "-dDownsampleColorImages=true -dAutoFilterColorImages=false -dColorImageFilter=/LZWEncode",
    )
    .expect("plan");
    assert_eq!(
        (p.color.encode, p.color.recompress),
        (ClassEncode::Flate, Recompress::Off)
    );
    let p = plan_of("-dDownsampleColorImages=true -dEncodeColorImages=false").expect("plan");
    assert_eq!(p.color.encode, ClassEncode::Plain);
    let p = plan_of("-dDownsampleMonoImages=true -dMonoImageFilter=/LZWEncode").expect("plan");
    assert_eq!(p.mono.encode, MonoEncode::Flate);
    let p = plan_of("-dDownsampleMonoImages=true -dEncodeMonoImages=false").expect("plan");
    assert_eq!(p.mono.encode, MonoEncode::Plain);
    let p = plan_of("-dPassThroughJPEGImages=true").expect("plan");
    assert_eq!(p.reencode_dct, Reencode::Masked);
    let p = plan_of("-dPassThroughJPEGImages=false -dPassThroughJPXImages=false").expect("plan");
    assert_eq!((p.reencode_dct, p.reencode_jpx), (Reencode::All, true));
    // The last value is stronger.
    let p = plan_of(
        "-dColorImageResolution=300 -dDownsampleColorImages=true -dColorImageResolution=72",
    )
    .expect("plan");
    assert_eq!(p.color.downsample, down(72.0, 1.5, Kind::Bicubic));
}

const DCT: ifpdf_downsample::Dct = ifpdf_downsample::Dct {
    scale: 90,
    sampling: ifpdf_downsample::Subsampling::S420,
    transform: None,
};

/// Row codes: refusals — code 1, no file; 'not applied' — code 0 and one line
/// `Warning: switch.ignored`.
#[test]
fn row_codes() {
    let d = dir("pdfwrite_images_codes");
    std::fs::write(d.join("in.pdf"), image_pdf("/DeviceGray", 1, 64, 64, 50)).expect("record");
    for keys in [
        &["-dPDFSETTINGS=/screen"][..],
        &[
            "-dDownsampleColorImages=true",
            "-dColorImageResolution=72.0",
        ],
        &["-dColorImageResolution=43.2"],
        &["-dColorImageFilter=/JPXEncode"],
        &["-dGrayImageFilter=/RunLengthEncode"],
        &["-dMonoImageDepth=4"],
        &["-dColorImageDownsampleType=/Foo"],
    ] {
        let _ = std::fs::remove_file(d.join("o.pdf"));
        let r = pdfwrite(&d, keys);
        assert_eq!(r.code, 1, "{keys:?}: {}", r.err);
        assert!(
            r.err.starts_with("Error: switch.unsupported: "),
            "{keys:?}: {}",
            r.err
        );
        assert!(!d.join("o.pdf").exists(), "{keys:?}");
    }
    for (keys, warned) in [
        (
            &[
                "-dDownsampleMonoImages=true",
                "-dMonoImageDownsampleType=/Average",
            ][..],
            "-dMonoImageDownsampleType=/Average",
        ),
        (
            &[
                "-dDownsampleMonoImages=true",
                "-dMonoImageFilter=/RunLengthEncode",
            ],
            "-dMonoImageFilter=/RunLengthEncode",
        ),
    ] {
        let r = pdfwrite(&d, keys);
        assert_eq!(r.code, 0, "{keys:?}: {}", r.err);
        let lines: Vec<&str> = r
            .err
            .lines()
            .filter(|l| l.starts_with("Warning:"))
            .collect();
        assert_eq!(
            lines,
            [format!("Warning: switch.ignored: {warned}")],
            "{keys:?}"
        );
    }
}

/// Type C without a key — Bicubic (M§4): 300×300 in 100 pt (216 ppi), target 105 — f = 2.057:
/// Bicubic — 145×145, Subsample would be 150×150 (§1); target 72 — 100×100; sizes and filter — as
/// in gs.
#[test]
fn color_default_kind_is_bicubic() {
    let d = dir("pdfwrite_images_bicubic");
    std::fs::write(d.join("in.pdf"), image_pdf("/DeviceRGB", 8, 300, 300, 100)).expect("record");
    let flate = [
        "-dAutoFilterColorImages=false",
        "-dColorImageFilter=/FlateEncode",
    ];
    for (res, side) in [("105", 145), ("72", 100)] {
        let mut keys = vec!["-dDownsampleColorImages=true".to_owned()];
        keys.push(format!("-dColorImageResolution={res}"));
        keys.extend(flate.map(str::to_owned));
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        let r = pdfwrite(&d, &keys);
        assert_eq!(r.code, 0, "{}", r.err);
        let ours = images_of(&std::fs::read(d.join("o.pdf")).expect("output"));
        assert_eq!(ours, [(side, side, "FlateDecode".to_owned())], "{res}");
        if let Some(theirs) = gs(&d, &keys) {
            assert_eq!(images_of(&theirs), ours, "gs, {res}");
        }
    }
}

/// A target without `-d*ImageResolution` — as in gs without `-dPDFSETTINGS` (measurement: 150 for
/// colour and gray, the help says 72): 600 ppi → the gs size.
#[test]
fn default_target_is_gs() {
    let d = dir("pdfwrite_images_default_target");
    let keys = [
        "-dDownsampleColorImages=true",
        "-dDownsampleGrayImages=true",
        "-dAutoFilterColorImages=false",
        "-dColorImageFilter=/FlateEncode",
        "-dAutoFilterGrayImages=false",
        "-dGrayImageFilter=/FlateEncode",
    ];
    for space in ["/DeviceRGB", "/DeviceGray"] {
        std::fs::write(d.join("in.pdf"), image_pdf(space, 8, 600, 600, 72)).expect("record");
        let r = pdfwrite(&d, &keys);
        assert_eq!(r.code, 0, "{}", r.err);
        let ours = images_of(&std::fs::read(d.join("o.pdf")).expect("output"));
        assert_ne!(ours[0].0, 600, "{space}: not downsampled");
        if let Some(theirs) = gs(&d, &keys) {
            assert_eq!(images_of(&theirs), ours, "gs, {space}");
        }
    }
}

/// `-dColorImageFilter=/LZWEncode -dAutoFilterColorImages=false` — `FlateDecode` and one
/// line `Warning: switch.ignored` (write structure; gs writes LZW, M§7).
#[test]
fn lzw_written_as_flate() {
    let d = dir("pdfwrite_images_lzw");
    std::fs::write(d.join("in.pdf"), image_pdf("/DeviceRGB", 8, 300, 300, 100)).expect("record");
    let r = pdfwrite(
        &d,
        &[
            "-dDownsampleColorImages=true",
            "-dColorImageResolution=72",
            "-dColorImageFilter=/LZWEncode",
            "-dAutoFilterColorImages=false",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let ours = images_of(&std::fs::read(d.join("o.pdf")).expect("output"));
    assert_eq!(ours, [(100, 100, "FlateDecode".to_owned())]);
    let lines: Vec<&str> = r
        .err
        .lines()
        .filter(|l| l.starts_with("Warning:"))
        .collect();
    assert_eq!(
        lines,
        ["Warning: switch.ignored: -dColorImageFilter=/LZWEncode"]
    );
}

/// An explicit `-dAutoFilterColorImages=true` — a lossless 'photo' into DCT, as gs (M§7, fixture
/// `auto.txt` P1); without a key — the image byte for byte (S-3).
#[test]
fn explicit_autofilter_recompresses_photo() {
    let d = dir("pdfwrite_images_auto");
    let data = photo(300, 300);
    let fixture = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ifpdf-image/tests/fixtures/downsample/auto.txt"
    ))
    .expect("fixture auto.txt");
    let line = format!("photo300 {} DCTDecode", gsref::hex(&gsref::sha256(&data)));
    assert!(fixture.lines().any(|l| l == line), "{line}");
    let input = data_pdf("/DeviceRGB", 8, 300, 300, 300, &data);
    std::fs::write(d.join("in.pdf"), &input).expect("record");
    let r = pdfwrite(&d, &["-dAutoFilterColorImages=true"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let ours = images_of(&std::fs::read(d.join("o.pdf")).expect("output"));
    assert_eq!(ours, [(300, 300, "DCTDecode".to_owned())]);
    if let Some(theirs) = gs(&d, &["-dAutoFilterColorImages=true"]) {
        assert_eq!(images_of(&theirs), ours, "gs");
    }
    let r = pdfwrite(&d, &[]);
    assert_eq!(r.code, 0, "{}", r.err);
    let image = |pdf: &[u8]| {
        raws(pdf)
            .into_values()
            .find(|raw| raw.windows(6).any(|w| w == b"/Image"))
            .expect("image")
    };
    assert_eq!(
        image(&std::fs::read(d.join("o.pdf")).expect("output")),
        image(&input)
    );
}

/// A cut Flate image above the threshold fails the run without `-difPDFKeepUnconverted`, the error
/// naming the image, and is left as written with a warning naming it with the switch. An RGB image
/// whose `/SMask` has `/Matte [/a 0 0]` (Table 144), under colour conversion and downsampling
/// both: the note is printed once.
#[test]
fn unconverted_images_and_notes() {
    let d = dir("s263_c2");
    // A zlib stream whose stored block promises 65 535 bytes and holds 1 000 (RFC 1950, 1951
    // 3.2.4): cut.
    let mut cut = vec![0x78, 0x01, 0x00, 0xFF, 0xFF, 0x00, 0x00];
    cut.extend(noise(1000));
    let hex: String = cut.iter().map(|b| format!("{b:02X}")).collect();
    let pdf = page_pdf(
        "q 100 0 0 100 0 0 cm /Im0 Do Q",
        "/XObject << /Im0 5 0 R >>",
        "",
        "",
        &[stream(
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter [/ASCIIHexDecode /FlateDecode]",
            &format!("{hex}>"),
        )],
    );
    std::fs::write(d.join("in.pdf"), pdf).unwrap();
    let keys = ["-dDownsampleGrayImages=true", "-dGrayImageResolution=72"];
    let refused = pdfwrite(&d, &keys);
    assert_eq!(refused.code, 1, "{}", refused.err);
    assert!(
        refused
            .err
            .lines()
            .any(|l| l.starts_with("Error: transform.image_kept") && l.contains("object 5 0")),
        "{}",
        refused.err
    );
    let kept = pdfwrite(&d, &[keys[0], keys[1], "-difPDFKeepUnconverted=true"]);
    assert_eq!(kept.code, 0, "{}", kept.err);
    assert!(
        kept.err
            .lines()
            .any(|l| l.starts_with("Warning: transform.image_kept:") && l.contains("object 5 0")),
        "{}",
        kept.err
    );
    // 60 × 60 at 10 pt: 432 ppi, above 1.5 × 72.
    let rgb: String = noise(60 * 60 * 3)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let alpha: String = noise(60 * 60).iter().map(|b| format!("{b:02X}")).collect();
    let pdf = page_pdf(
        "q 10 0 0 10 0 0 cm /Im0 Do Q",
        "/XObject << /Im0 5 0 R >>",
        "",
        "",
        &[
            stream(
                "/Type /XObject /Subtype /Image /Width 60 /Height 60 /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /SMask 6 0 R /Filter /ASCIIHexDecode",
                &format!("{rgb}>"),
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 60 /Height 60 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /Matte [/a 0 0] /Filter /ASCIIHexDecode",
                &format!("{alpha}>"),
            ),
        ],
    );
    std::fs::write(d.join("in.pdf"), pdf).unwrap();
    let both = pdfwrite(
        &d,
        &[
            "-sColorConversionStrategy=CMYK",
            "-dDownsampleColorImages=true",
            "-dColorImageResolution=72",
        ],
    );
    assert_eq!(both.code, 0, "{}", both.err);
    let notes: Vec<&str> = both
        .err
        .lines()
        .filter(|l| l.contains("Table 144"))
        .collect();
    assert_eq!(notes.len(), 1, "{}", both.err);
    assert!(
        notes[0].starts_with("Warning: pdf.content: "),
        "{}",
        both.err
    );
}

/// The JP2 `jp2` with its `colr` box replaced by one with an ICC profile (method 2, ISO/IEC
/// 15444-1 I.5.3.3): the header of an RGB profile alone.
fn with_rgb_profile(jp2: &[u8]) -> Vec<u8> {
    let at = |tag: &[u8]| jp2.windows(4).position(|w| w == tag).unwrap() - 4;
    let len = |i: usize| u32::from_be_bytes(jp2[i..i + 4].try_into().unwrap()) as usize;
    let (colr, jp2h) = (at(b"colr"), at(b"jp2h"));
    let mut profile = vec![0u8; 128];
    profile[..4].copy_from_slice(&128u32.to_be_bytes());
    profile[12..24].copy_from_slice(b"mntrRGB XYZ ");
    profile[36..40].copy_from_slice(b"acsp");
    let boxed = [&139u32.to_be_bytes(), b"colr", &[2, 0, 0][..], &profile].concat();
    let mut out = [&jp2[..colr], &boxed, &jp2[colr + len(colr)..]].concat();
    let grown = (len(jp2h) + boxed.len() - len(colr)) as u32;
    out[jp2h..jp2h + 4].copy_from_slice(&grown.to_be_bytes());
    out
}

/// JPEG 2000 images the step cannot write back, drawn at 100 pt: without `/ColorSpace` and with an
/// own `colr` (sRGB, gray, ICC), with `/SMaskInData 1`, with data that do not open. Below the
/// target resolution nothing is to be converted: code 0, no warning, the image byte for byte. Above
/// the threshold, and where the keys ask to re-encode JPX, the run stops naming the image; with
/// `-difPDFKeepUnconverted=true` the image is written with a warning.
#[test]
fn unconvertible_images_stop_only_a_change() {
    let d = dir("s352");
    let rgb = include_bytes!("../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2").as_slice();
    let gray = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2").as_slice();
    let icc = &with_rgb_profile(rgb);
    let down = |resolution: u32| {
        vec![
            "-dDownsampleColorImages=true".to_owned(),
            "-dDownsampleGrayImages=true".to_owned(),
            format!("-dColorImageResolution={resolution}"),
            format!("-dGrayImageResolution={resolution}"),
        ]
    };
    // At most 96 samples over 100 pt: under 70 ppi. At least 23: over 16 ppi, three times 5.
    let (below, above) = (down(72), down(5));
    let mut reencode = below.clone();
    reencode.push("-dPassThroughJPXImages=false".to_owned());
    for (what, w, h, extra, data) in [
        ("sRGB", 96, 64, "", rgb),
        ("gray", 37, 23, "", gray),
        ("ICC", 96, 64, "", icc),
        ("SMaskInData", 96, 64, "/SMaskInData 1", rgb),
        ("not opened", 96, 64, "", b"no codestream".as_slice()),
    ] {
        let hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
        let input = page_pdf(
            "q 100 0 0 100 0 0 cm /Im0 Do Q",
            "/XObject << /Im0 5 0 R >>",
            "",
            "",
            &[stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width {w} /Height {h} {extra} \
                     /Filter [/ASCIIHexDecode /JPXDecode]"
                ),
                &format!("{hex}>"),
            )],
        );
        std::fs::write(d.join("in.pdf"), &input).unwrap();
        let written = |keys: &[String], keep: bool| {
            let _ = std::fs::remove_file(d.join("o.pdf"));
            let mut keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            if keep {
                keys.push("-difPDFKeepUnconverted=true");
            }
            let ran = pdfwrite(&d, &keys);
            if ran.code == 0 {
                let output = std::fs::read(d.join("o.pdf")).unwrap();
                assert_eq!(raws(&output)[&5], raws(&input)[&5], "{what}");
            }
            ran
        };
        for keep in [false, true] {
            let ran = written(&below, keep);
            assert_eq!((ran.code, ran.err.as_str()), (0, ""), "{what}, {keep}");
        }
        for keys in [&above, &reencode] {
            let ran = written(keys, false);
            assert_eq!(ran.code, 1, "{what} {keys:?}: {}", ran.err);
            assert!(
                ran.err.contains("Error: transform.image_kept") && ran.err.contains("object 5 0"),
                "{what} {keys:?}: {}",
                ran.err
            );
            let ran = written(keys, true);
            assert_eq!(ran.code, 0, "{what} {keys:?}: {}", ran.err);
            assert!(
                ran.err.contains("Warning: transform.image_kept:")
                    && ran.err.contains("object 5 0"),
                "{what} {keys:?}: {}",
                ran.err
            );
        }
    }
}
