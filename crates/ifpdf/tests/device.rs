//! RGB and gray devices without `-difPDFProof`: output in the device colour space through the
//! CLI.
//!
//!
mod common;

use std::path::Path;

use common::{bin, call, dir, raw_pdf, sizes_pdf, stream};
use ifpdf_host::Resources;
use ifpdf_model::{BoxKind, Bytes, Document, Limits};
use ifpdf_preview::{FileProfile, PreviewOptions, device_max_k, device_memory, png_keyword};

const PROOF: &str = "-difPDFProof";
const SRGB: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/sRGB.icc"
);
const GREY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/sGrey-v4.icc"
);
const COATED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"
);
const WIDE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/src/group/WideGamutCompat-v4.icc"
);
const GRAY18: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-transform/tests/data/s172_gray_g18.icc"
);
const UNCOATED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"
);
const HALF: &str = "/ExtGState << /G0 << /ca 0.5 >> >>";
const RECT: &str = "0 0 10 10 re f";

/// Page 10 × 10 pt: resources, content, more of the page and the catalog, objects from 5.
fn square(resources: &str, content: &str, page: &str, catalog: &str, extra: &[String]) -> Vec<u8> {
    let mut objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R /Resources << {resources} >> {page} >>"
        ),
        stream("", content),
    ];
    objs.extend_from_slice(extra);
    raw_pdf(&objs)
}

fn fill(color: &str) -> Vec<u8> {
    square("", &format!("{color} {RECT}"), "", "", &[])
}

/// Page with an output intent `/S /GTS_PDFX`, profile `COATED`, `/OutputConditionIdentifier (X)`.
fn with_intent(content: &str) -> Vec<u8> {
    let hex: String = std::fs::read(COATED)
        .unwrap()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    square(
        "",
        content,
        "",
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /DestOutputProfile 5 0 R >>]",
        &[stream("/N 4 /Filter /ASCIIHexDecode", &format!("{hex}>"))],
    )
}

/// CLI on `pdf` (written as `in.pdf` in `d`) with `args`; output file bytes or the error.
fn cli(d: &Path, pdf: &[u8], args: &[&str], out: &str) -> Result<Vec<u8>, String> {
    std::fs::write(d.join("in.pdf"), pdf).unwrap();
    let _ = std::fs::remove_file(d.join(out));
    let mut all = vec!["-q"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["-o", out, "in.pdf"]);
    let o = call(&bin(), &all, d);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    match o.status.code() {
        Some(0) => Ok(std::fs::read(d.join(out)).unwrap()),
        code => {
            assert!(!d.join(out).exists(), "{args:?}: a file on error");
            Err(format!("{code:?} {err}"))
        }
    }
}

/// PNG chunks: type and data.
fn chunks(png: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let (mut at, mut out) = (8, Vec::new());
    while at + 8 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        out.push((
            png[at + 4..at + 8].try_into().unwrap(),
            png[at + 8..at + 8 + len].to_vec(),
        ));
        at += 12 + len;
    }
    out
}

fn chunk(png: &[u8], kind: &[u8; 4]) -> Option<Vec<u8>> {
    chunks(png)
        .into_iter()
        .find(|(k, _)| k == kind)
        .map(|(_, d)| d)
}

fn inflate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    ifpdf_cos::filter::inflate(data, 1 << 30, |b| out.extend_from_slice(b)).unwrap();
    out
}

/// PNG 8 bit, colour type 0, 2 or 6: width, channels and unfiltered samples (PNG 3rd ed. §9).
fn pixels(png: &[u8]) -> (usize, usize, Vec<u8>) {
    let ihdr = chunk(png, b"IHDR").unwrap();
    let w = u32::from_be_bytes(ihdr[..4].try_into().unwrap()) as usize;
    let h = u32::from_be_bytes(ihdr[4..8].try_into().unwrap()) as usize;
    assert_eq!(ihdr[8], 8);
    let n = match ihdr[9] {
        0 => 1,
        2 => 3,
        6 => 4,
        t => panic!("colour type {t}"),
    };
    let idat: Vec<u8> = chunks(png)
        .into_iter()
        .filter(|(k, _)| k == b"IDAT")
        .flat_map(|(_, d)| d)
        .collect();
    let raw = inflate(&idat);
    let stride = w * n;
    let mut out = vec![0u8; stride * h];
    for y in 0..h {
        let line = &raw[y * (stride + 1)..(y + 1) * (stride + 1)];
        for x in 0..stride {
            let a = if x >= n { out[y * stride + x - n] } else { 0 };
            let b = if y > 0 { out[(y - 1) * stride + x] } else { 0 };
            let c = if x >= n && y > 0 {
                out[(y - 1) * stride + x - n]
            } else {
                0
            };
            let paeth = {
                let p = i16::from(a) + i16::from(b) - i16::from(c);
                let (pa, pb, pc) = (
                    (p - i16::from(a)).abs(),
                    (p - i16::from(b)).abs(),
                    (p - i16::from(c)).abs(),
                );
                if pa <= pb && pa <= pc {
                    a
                } else if pb <= pc {
                    b
                } else {
                    c
                }
            };
            let pred = match line[0] {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => paeth,
                f => panic!("filter {f}"),
            };
            out[y * stride + x] = line[1 + x].wrapping_add(pred);
        }
    }
    (w, n, out)
}

/// Centre pixel (5, 5) of a 10 × 10 PNG.
fn centre(png: &[u8]) -> Vec<u8> {
    let (w, n, data) = pixels(png);
    let at = (5 * w + 5) * n;
    data[at..at + n].to_vec()
}

/// `iCCP` keyword and inflated profile.
fn iccp(png: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let data = chunk(png, b"iCCP")?;
    let end = data.iter().position(|&b| b == 0).unwrap();
    assert_eq!(data[end + 1], 0, "compression method 0");
    Some((data[..end].to_vec(), inflate(&data[end + 2..])))
}

/// Profile of a JPEG from its APP2 `ICC_PROFILE` markers (ICC.1:2010, B.4).
fn jpeg_icc(jpeg: &[u8]) -> Vec<u8> {
    let (mut at, mut icc) = (2, Vec::new());
    while jpeg[at] == 0xFF && jpeg[at + 1] != 0xDA {
        let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        let data = &jpeg[at + 4..at + 2 + len];
        if jpeg[at + 1] == 0xE2 && data.starts_with(b"ICC_PROFILE\0") {
            icc.extend_from_slice(&data[14..]);
        }
        at += 2 + len;
    }
    icc
}

/// TIFF: width, height and tag 34675 of the first IFD (TIFF 6.0 §2; ICC.1:2010, B.3).
fn tiff(t: &[u8]) -> (u32, u32, Vec<u8>) {
    let le = &t[..2] == b"II";
    let u16_at = |at: usize| {
        let b = [t[at], t[at + 1]];
        if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let u32_at = |at: usize| {
        let b: [u8; 4] = t[at..at + 4].try_into().unwrap();
        if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let ifd = u32_at(4) as usize;
    let (mut w, mut h, mut icc) = (0, 0, Vec::new());
    for i in 0..usize::from(u16_at(ifd)) {
        let e = ifd + 2 + 12 * i;
        let value = if u16_at(e + 2) == 3 {
            u32::from(u16_at(e + 8))
        } else {
            u32_at(e + 8)
        };
        match u16_at(e) {
            256 => w = value,
            257 => h = value,
            34675 => {
                let (n, off) = (u32_at(e + 4) as usize, u32_at(e + 8) as usize);
                icc = t[off..off + n].to_vec();
            }
            _ => {}
        }
    }
    (w, h, icc)
}

fn gs_profiles(gray: bool) -> Vec<String> {
    vec![
        format!("-sDefaultGrayProfile={GREY}"),
        format!("-sDefaultRGBProfile={SRGB}"),
        format!("-sDefaultCMYKProfile={COATED}"),
        format!("-sOutputICCProfile={}", if gray { GREY } else { SRGB }),
    ]
}

/// M1, M3, M5, M10, M11, M12, M17 through the CLI with the profiles of 'gs measurement': the gs
/// values of the table.
#[test]
fn m_values_through_cli() {
    let d = dir("s171_m");
    let m10 = square(HALF, &format!("/G0 gs 1 0 0 rg {RECT}"), "", "", &[]);
    let m12 = square(
        HALF,
        &format!("/G0 gs 1 0 0 rg {RECT}"),
        "/Group << /S /Transparency /CS /DeviceCMYK >>",
        "",
        &[],
    );
    let empty = square("", "", "", "", &[]);
    let cases: Vec<(&str, Vec<u8>, &str, Vec<u8>)> = vec![
        ("M1", fill("0 1 0 rg"), "png16m", vec![0, 255, 0]),
        ("M1", fill("0 1 0 rg"), "pnggray", vec![220]),
        ("M1", fill("0 1 0 rg"), "pngalpha", vec![0, 255, 0, 255]),
        ("M3", fill("0 0 0 1 k"), "png16m", vec![26, 25, 24]),
        ("M3", fill("0 0 0 1 k"), "pnggray", vec![26]),
        ("M5", fill("1 0.5 0.25 rg"), "png16m", vec![255, 127, 64]),
        ("M5", fill("1 0.5 0.25 rg"), "pnggray", vec![166]),
        ("M10", m10.clone(), "png16m", vec![255, 127, 127]),
        ("M10", m10.clone(), "pnggray", vec![192]),
        ("M11", m10, "pngalpha", vec![255, 0, 0, 128]),
        ("M12", m12.clone(), "png16m", vec![245, 161, 128]),
        ("M12", m12, "pnggray", vec![182]),
        ("M17", empty.clone(), "png16m", vec![255, 255, 255]),
        ("M17", empty, "pngalpha", vec![255, 255, 255, 0]),
    ];
    let mut bad = Vec::new();
    for (m, pdf, device, want) in cases {
        let dev = format!("-sDEVICE={device}");
        let profiles = gs_profiles(device == "pnggray");
        let mut args: Vec<&str> = vec![&dev];
        args.extend(profiles.iter().map(String::as_str));
        let png = cli(&d, &pdf, &args, "o.png").unwrap();
        let got = centre(&png);
        if got != want {
            bad.push(format!("{m} {device}: {got:?}, gs {want:?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// M1 on `png16m`: without the switch DeviceRGB as is; with `-difPDFProof` — through the
/// print profile, so not 0, 255, 0.
#[test]
fn m1_proof_differs() {
    let d = dir("s171_m1p");
    let pdf = fill("0 1 0 rg");
    assert_eq!(
        centre(&cli(&d, &pdf, &["-sDEVICE=png16m"], "o.png").unwrap()),
        [0, 255, 0]
    );
    let proof = cli(&d, &pdf, &["-sDEVICE=png16m", PROOF], "o.png").unwrap();
    assert_ne!(centre(&proof), [0, 255, 0]);
}

/// Profile in the file (item 5) and size on every device.
#[test]
fn files_carry_the_device_profile() {
    let d = dir("s171_files");
    let pdf = fill("1 0.5 0.25 rg");
    let srgb = std::fs::read(SRGB).unwrap();
    let grey = std::fs::read(GREY).unwrap();
    // PNG RGB, built-in: `sRGB` 1 and `gAMA` 45455, no `iCCP`.
    for device in ["png16m", "pngalpha", "png16malpha"] {
        let png = cli(&d, &pdf, &[&format!("-sDEVICE={device}")], "o.png").unwrap();
        assert_eq!(chunk(&png, b"sRGB"), Some(vec![1]), "{device}");
        assert_eq!(chunk(&png, b"gAMA"), Some(45_455u32.to_be_bytes().to_vec()));
        assert!(iccp(&png).is_none());
        let (w, n, _) = pixels(&png);
        assert_eq!((w, n), (10, if device == "png16m" { 3 } else { 4 }));
    }
    // With the switch: `iCCP` named by its value (as a PNG keyword), the profile bytes.
    let key = format!("-sOutputICCProfile={WIDE}");
    let png = cli(&d, &pdf, &["-sDEVICE=png16m", &key], "o.png").unwrap();
    let name = png_keyword(WIDE.as_bytes()).unwrap();
    assert_eq!(iccp(&png), Some((name, std::fs::read(WIDE).unwrap())));
    assert!(chunk(&png, b"sRGB").is_none() && chunk(&png, b"gAMA").is_none());
    // PNG gray, built-in: `iCCP` `sGrey-v4.icc`.
    let png = cli(&d, &pdf, &["-sDEVICE=pnggray"], "o.png").unwrap();
    assert_eq!(iccp(&png), Some((b"sGrey-v4.icc".to_vec(), grey.clone())));
    assert_eq!(pixels(&png).1, 1);
    // JPEG: APP2 with the device profile.
    let jpeg = cli(&d, &pdf, &["-sDEVICE=jpeg"], "o.jpg").unwrap();
    assert_eq!(jpeg_icc(&jpeg), srgb);
    let jpeg = cli(&d, &pdf, &["-sDEVICE=jpeggray"], "o.jpg").unwrap();
    assert_eq!(jpeg_icc(&jpeg), grey);
    let jpeg = cli(&d, &pdf, &["-sDEVICE=jpeg", &key], "o.jpg").unwrap();
    assert_eq!(jpeg_icc(&jpeg), std::fs::read(WIDE).unwrap());
    // TIFF: tag 34675.
    let t = cli(&d, &pdf, &["-sDEVICE=tiff24nc"], "o.tif").unwrap();
    assert_eq!(tiff(&t), (10, 10, srgb));
    let t = cli(&d, &pdf, &["-sDEVICE=tiffgray"], "o.tif").unwrap();
    assert_eq!(tiff(&t), (10, 10, grey));
}

/// `-sOutputICCProfile` of another space — `profile.space`; a name with no keyword byte —
/// `profile.name`; both exit 1 and no file.
#[test]
fn profile_errors() {
    let d = dir("s171_perr");
    let pdf = fill("0 1 0 rg");
    for (device, profile) in [("png16m", COATED), ("pnggray", SRGB)] {
        let key = format!("-sOutputICCProfile={profile}");
        let e = cli(&d, &pdf, &[&format!("-sDEVICE={device}"), &key], "o.png").unwrap_err();
        assert!(
            e.starts_with("Some(1) ") && e.contains("Error: profile.space: "),
            "{e}"
        );
    }
    // Windows has no file whose name is spaces only (`CreateFile` refuses it), and no other
    // name gives an empty PNG keyword there: the `profile.name` case runs on the other systems.
    if cfg!(windows) {
        return;
    }
    std::fs::copy(SRGB, d.join("   ")).unwrap();
    let e = cli(
        &d,
        &pdf,
        &["-sDEVICE=png16m", "-sOutputICCProfile=   "],
        "o.png",
    )
    .unwrap_err();
    assert!(
        e.starts_with("Some(1) ") && e.contains("Error: profile.name: "),
        "{e}"
    );
}

/// `-sOutputICCProfile` given twice before the input: only the last value is opened and checked,
/// as in gs (`rgb_o_xp2`, `rgb_o_mp2` code 0, the raster of the last value alone). An earlier
/// profile of another space and an earlier missing file each give the bytes of the last value
/// alone, its `iCCP` name included.
#[test]
fn profile_last_value() {
    let d = dir("s1132_last");
    let pdf = fill("0 1 0 rg");
    let last = format!("-sOutputICCProfile={SRGB}");
    let alone = cli(&d, &pdf, &["-sDEVICE=png16m", &last], "o.png").unwrap();
    let outcomes: Vec<String> = [
        format!("-sOutputICCProfile={COATED}"),
        "-sOutputICCProfile=missing.icc".to_owned(),
    ]
    .iter()
    .map(
        |first| match cli(&d, &pdf, &["-sDEVICE=png16m", first, &last], "o.png") {
            Ok(png) => format!("0, same bytes: {}", png == alone),
            Err(e) => e.lines().next().unwrap_or_default().to_owned(),
        },
    )
    .collect();
    assert_eq!(outcomes, ["0, same bytes: true"; 2], "{last}");
}

/// Every row of the table of item 6, with and without `-difPDFProof`: refused (exit 1) or not;
/// hints of `/simulate` and `-dUsePDFX3Profile`.
#[test]
fn classes_of_item_6() {
    let d = dir("s171_classes");
    let pdf = fill("0.5 g");
    let intent = with_intent(&format!("0.5 g {RECT}"));
    let (rgb, gray_d, cmyk) = (
        format!("-sDefaultRGBProfile={SRGB}"),
        format!("-sDefaultGrayProfile={GREY}"),
        format!("-sOutputICCProfile={COATED}"),
    );
    let out_rgb = format!("-sOutputICCProfile={SRGB}");
    // (device, switch, pdf, refused without the proof, refused with it)
    let rows: Vec<(&str, &str, &[u8], bool, bool)> = vec![
        ("png16m", &out_rgb, &pdf, false, true),
        ("png16m", &cmyk, &pdf, true, true),
        ("png16m", &rgb, &pdf, false, true),
        ("pnggray", &gray_d, &pdf, false, true),
        ("png16m", "-dBlackPtComp=0", &pdf, false, true),
        ("png16m", "-dBlackPtComp=1", &pdf, false, false),
        ("png16m", "-dOverprint=/disable", &pdf, false, false),
        ("png16m", "-dOverprint=/simulate", &pdf, true, false),
        ("png16m", "-dUsePDFX3Profile", &intent, true, false),
        ("png16m", "-dUsePDFX3Profile", &pdf, false, false),
        ("png16m", "-sUseOutputIntent=X", &intent, false, false),
        ("pnggray", "-dDeviceGrayToK=false", &pdf, false, true),
    ];
    for (device, switch, input, device_refused, proof_refused) in rows {
        let dev = format!("-sDEVICE={device}");
        for (proof, refused) in [(false, device_refused), (true, proof_refused)] {
            let mut args = vec![dev.as_str(), switch];
            if proof {
                args.push(PROOF);
            }
            let got = cli(&d, input, &args, "o.png");
            assert_eq!(got.is_err(), refused, "{args:?}: {got:?}");
            if let Err(e) = got {
                assert!(e.starts_with("Some(1) "), "{args:?}: {e}");
            }
        }
    }
    let hint = |args: &[&str], input: &[u8]| cli(&d, input, args, "o.png").unwrap_err();
    let e = hint(&["-sDEVICE=png16m", "-dOverprint=/simulate"], &pdf);
    assert!(
        e.contains("switch.unsupported") && e.contains("use -difPDFProof"),
        "{e}"
    );
    let e = hint(&["-sDEVICE=pnggray", "-dUsePDFX3Profile"], &intent);
    assert!(e.contains("use -difPDFProof -dUsePDFX3Profile"), "{e}");
}

/// Default profiles act on the other family; `-dUsePDFX3Profile` without an intent changes
/// nothing.
#[test]
fn default_profiles_and_intent() {
    let d = dir("s171_defaults");
    let rgb = fill("1 0.5 0.25 rg");
    let gray = fill("0.5 g");
    let with = |pdf: &[u8], args: &[&str]| cli(&d, pdf, args, "o.png").unwrap();
    let wide = format!("-sDefaultRGBProfile={WIDE}");
    assert_ne!(
        with(&rgb, &["-sDEVICE=pnggray"]),
        with(&rgb, &["-sDEVICE=pnggray", &wide])
    );
    let g18 = format!("-sDefaultGrayProfile={GRAY18}");
    assert_ne!(
        with(&gray, &["-sDEVICE=png16m"]),
        with(&gray, &["-sDEVICE=png16m", &g18])
    );
    assert_eq!(
        with(&rgb, &["-sDEVICE=png16m"]),
        with(&rgb, &["-sDEVICE=png16m", "-dUsePDFX3Profile"])
    );
}

/// The device page of the API with the CLI parameters (`media`, 72 ppi, built-in profiles,
/// `pngalpha`), written as the CLI writes it.
fn api_pngalpha(pdf: &[u8], k: u8) -> Vec<u8> {
    api_device(pdf, k, true, true)
}

/// The RGB device page of the API with the CLI parameters (`media`, 72 ppi, built-in
/// profiles): `transparent` — `pngalpha`, else `png16m`; `bpc` — black point compensation.
fn api_device(pdf: &[u8], k: u8, transparent: bool, bpc: bool) -> Vec<u8> {
    let doc = Document::open(Bytes::from(pdf.to_vec()), &Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let (resources, _) = Resources::for_machine(cores, ifpdf_host::physical_memory());
    let mut render = ifpdf_render::Options::new(72);
    render.page_box = BoxKind::Media;
    render.process = ifpdf_render::Process::Rgb;
    render.bpc = bpc;
    let b = ifpdf_render::Profiles::default();
    let b = b.bytes();
    render.profiles =
        ifpdf_render::Profiles::new(b.gray.into(), b.rgb.into(), b.cmyk.into(), b.rgb.into());
    render.limits.memory = resources.memory;
    render.threads = resources.threads;
    let srgb = b.rgb.to_vec();
    let o = PreviewOptions {
        render,
        antialias: k > 1,
        transparent,
        keep_faint: false,
    };
    device_max_k(&doc, &page, &o, k)
        .unwrap()
        .image
        .png(72, Some(FileProfile::Srgb(&srgb)))
        .unwrap()
}

/// `-dBlackPtComp=0` and `-sDefaultCMYKProfile` act on the device path: a `0 0 0 1 k` page
/// on `png16m` without compensation differs from the default run and equals the API page
/// with `bpc = false`; another CMYK source profile changes it too.
///
#[test]
fn bpc_and_cmyk_profile_act() {
    let d = dir("s171_bpc");
    let pdf = fill("0 0 0 1 k");
    let run = |args: &[&str]| centre(&cli(&d, &pdf, args, "o.png").unwrap());
    let plain = run(&["-sDEVICE=png16m"]);
    assert_eq!(plain, centre(&api_device(&pdf, 1, false, true)));
    let off = run(&["-sDEVICE=png16m", "-dBlackPtComp=0"]);
    assert_ne!(off, plain);
    assert_eq!(off, centre(&api_device(&pdf, 1, false, false)));
    let uncoated = format!("-sDefaultCMYKProfile={UNCOATED}");
    assert_ne!(run(&["-sDEVICE=png16m", &uncoated]), plain);
}

/// `pngalpha` without switches — k = 4; with `-dTextAlphaBits=1 -dGraphicsAlphaBits=1` — the
/// k = 1 page byte for byte; the two differ on an edge inside a pixel.
#[test]
fn pngalpha_antialias() {
    let d = dir("s171_aa");
    let pdf = square("", "1 0 0 rg 2.3 2.3 5.2 5.2 re f", "", "", &[]);
    let four = cli(&d, &pdf, &["-sDEVICE=pngalpha"], "o.png").unwrap();
    assert_eq!(four, api_pngalpha(&pdf, 4));
    let one = cli(
        &d,
        &pdf,
        &[
            "-sDEVICE=pngalpha",
            "-dTextAlphaBits=1",
            "-dGraphicsAlphaBits=1",
        ],
        "o.png",
    )
    .unwrap();
    assert_eq!(one, api_pngalpha(&pdf, 1));
    assert_ne!(one, four);
}

/// `--memory` on the device path: on `png16m` and `pnggray` a limit the page fits gives the
/// bytes of the run without the switch; one byte below the memory of the device page
/// (`device_memory` of the output size and channels) is the `memory` refusal before rendering:
/// the need is that memory, the limit the switch value, exit 1, no file.
#[test]
fn memory_switch_on_device() {
    let d = dir("s171_memory");
    let pdf = fill("1 0.5 0.25 rg");
    for device in ["png16m", "pnggray"] {
        let dev = format!("-sDEVICE={device}");
        let plain = cli(&d, &pdf, &[&dev], "o.png").unwrap();
        // 64 KiB: far below the default share of physical memory, far above the page need.
        let fits = cli(&d, &pdf, &[&dev, "--memory=64KiB"], "o.png").unwrap();
        assert!(plain == fits, "{device}: the limit changed the bytes");
        let (w, n, samples) = pixels(&plain);
        let h = samples.len() / (w * n);
        let need = device_memory(w as u32, h as u32, n);
        let below = format!("--memory={}", need - 1);
        let e = cli(&d, &pdf, &[&dev, &below], "o.png").unwrap_err();
        assert!(
            e.starts_with("Some(1) ")
                && e.contains(&format!(
                    "Error: render.limit: in.pdf: page 1: memory: need {need}, limit {}",
                    need - 1
                )),
            "{device}: {e}"
        );
    }
}

/// `-sPageList` past the page count on a raster device: (a) the numbers past it are skipped with
/// one warning per input, code 0; (b) under `-dPDFSTOPONERROR` they are the `pages.not_found`
/// error, code 1, no file; (c) an open item walking down repeats a page, drawn twice, also under
/// `-dNoUserUnit`, whose edit takes each page once.
#[test]
fn page_list_past_count() {
    let sizes = [(100, 60), (80, 80), (60, 100)];
    let run = |name: &str, args: &[&str]| {
        let d = dir(name);
        std::fs::write(d.join("a.pdf"), sizes_pdf(&sizes)).expect("a.pdf");
        std::fs::write(d.join("b.pdf"), sizes_pdf(&sizes[..2])).expect("b.pdf");
        let mut all = vec!["-sDEVICE=png16m", "-r72", "-o", "o%d.png"];
        all.extend(args);
        let out = call(&bin(), &all, &d);
        let files: Vec<Vec<u8>> = (1..)
            .map_while(|n| std::fs::read(d.join(format!("o{n}.png"))).ok())
            .collect();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.code(), files, stderr)
    };
    let (code, files, stderr) = run("s1126_skip", &["-sPageList=2,5", "a.pdf", "a.pdf"]);
    let warnings = stderr
        .lines()
        .filter(|l| l.starts_with("Warning: pages.not_found:"))
        .count();
    assert_eq!((code, files.len(), warnings), (Some(0), 2, 2), "{stderr}");
    assert!(!stderr.contains("Error:"), "{stderr}");
    let (code, files, stderr) = run(
        "s1126_stop",
        &["-dPDFSTOPONERROR", "-sPageList=2,5", "a.pdf"],
    );
    assert_eq!((code, files.len()), (Some(1), 0), "{stderr}");
    assert!(stderr.contains("Error: pages.not_found:"), "{stderr}");
    let (code, files, stderr) = run(
        "s1126_repeat",
        &["-dNoUserUnit", "-sPageList=2,3-", "b.pdf"],
    );
    assert_eq!((code, files.len()), (Some(0), 2), "{stderr}");
    assert!(files[0] == files[1], "the repeated page differs");
}

/// A fill in a spot Separation whose type 4 tint function `{ dup dup }` leaves 2 results for 4
/// outputs, at `0.7 scn`, under `-dPDFSTOPONERROR`: `tiff32nc` (a CMYK target that lacks the
/// spot), `png16m` (RGB), `txtwrite` and `pdfwrite` stop, code 1; `tiffsep` (the spot has its
/// plate) draws, code 0. Catches a caller or a target mapping that sets no check, or one set on a
/// plate device.
#[test]
fn tint_function_short_stops_by_device() {
    let pdf = square(
        "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK 5 0 R] >>",
        "/CS0 cs 0.7 scn 0 0 10 10 re f",
        "",
        "",
        &[stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            "{ dup dup }",
        )],
    );
    let d = dir("s1184_tf_fill");
    let mut wrong = Vec::new();
    for (device, out, code) in [
        ("tiff32nc", "out.tif", 1),
        ("png16m", "out.png", 1),
        ("txtwrite", "out.txt", 1),
        ("pdfwrite", "out.pdf", 1),
        ("tiffsep", "out.tif", 0),
    ] {
        let arg = format!("-sDEVICE={device}");
        let got = cli(&d, &pdf, &[&arg, "-dPDFSTOPONERROR"], out);
        let ok = match &got {
            Ok(_) => code == 0,
            Err(err) => code == 1 && err.starts_with("Some(1)"),
        };
        if !ok {
            wrong.push(format!("{device}: {:?}", got.map(|bytes| bytes.len())));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The spot fill of `tint_function_short_stops_by_device` inside a luminosity soft mask group
/// over a black fill, the page filling yellow through the mask, under `-dPDFSTOPONERROR` on
/// `tiff32nc`. The spot lies only in the group, so `unavailable` is empty; inside the group
/// every colourant is painted through the tint function, the mask is dropped: code 0 and the
/// raster of the same page whose mask group is a white fill alone (a mask that lets everything
/// through), within 1. Catches the check missing on a CMYK composite target with an empty
/// `unavailable` (the square stays masked out). The same on the plate device `tiffsep`, its
/// composite `out.tif` uncompressed. Catches the plate class without a check.
///
///
#[test]
fn tint_function_short_in_mask_group_drops_mask() {
    let page = |group: &str| {
        square(
            "/ExtGState << /GS1 << /SMask << /S /Luminosity /G 6 0 R >> >> >>",
            "q /GS1 gs 0 0 1 0 k 0 0 10 10 re f Q",
            "",
            "",
            &[
                stream(
                    "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                    "{ dup dup }",
                ),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency \
                     /CS /DeviceGray >> /Resources << /ColorSpace << /CS0 [/Separation /Spot \
                     /DeviceCMYK 5 0 R] >> >>",
                    group,
                ),
            ],
        )
    };
    let d = dir("s1184_tf_maskb");
    let mut wrong = Vec::new();
    for (device, more) in [("tiff32nc", None), ("tiffsep", Some("-sCompression=none"))] {
        let arg = format!("-sDEVICE={device}");
        let mut args = vec![arg.as_str(), "-dPDFSTOPONERROR"];
        args.extend(more);
        let dropped = cli(
            &d,
            &page("0 g 0 0 10 10 re f /CS0 cs 0.7 scn 0 0 10 10 re f"),
            &args,
            "out.tif",
        )
        .unwrap_or_else(|err| panic!("{device}: the tint fill in the mask group: {err}"));
        let open = cli(&d, &page("1 g 0 0 10 10 re f"), &args, "out.tif")
            .unwrap_or_else(|err| panic!("{device}: the white mask group: {err}"));
        let near = dropped.len() == open.len()
            && dropped.iter().zip(&open).all(|(a, b)| a.abs_diff(*b) <= 1);
        if !near {
            wrong.push(device);
        }
    }
    assert!(
        wrong.is_empty(),
        "the mask is not dropped: the raster differs from the open mask on {wrong:?}"
    );
}

/// A DeviceN `[/All /SpotB]` fills, then a Separation `SpotB` fills; `SpotB` is beyond the
/// capacity the `All` name leaves. On `tiff32nc` the page draws, code 0, as its twin `[/SpotA
/// /SpotB]` draws, within 1: the dropped `SpotB` is painted through its alternate. Catches the
/// dropped colourant not put into `unavailable` (the `SpotB` square knocked out).
///
#[test]
fn all_named_devicen_drop_painted_through_alternate() {
    let page = |names: &str| {
        square(
            &format!(
                "/ColorSpace << /NV [/DeviceN [{names}] /DeviceCMYK 5 0 R] /SB [/Separation /SpotB \
                 /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >>"
            ),
            "/NV cs 0.5 1 scn 0 0 5 10 re f /SB cs 1 scn 5 0 5 10 re f",
            "",
            "",
            &[stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                "{ pop 0 0 0 }",
            )],
        )
    };
    let d = dir("s1184_all_fill");
    let mut got = Vec::new();
    for names in ["/All /SpotB", "/SpotA /SpotB"] {
        for stop in [false, true] {
            let mut args = vec!["-sDEVICE=tiff32nc"];
            if stop {
                args.push("-dPDFSTOPONERROR");
            }
            let tif = cli(&d, &page(names), &args, "out.tif")
                .unwrap_or_else(|err| panic!("{names} (switch {stop}): {err}"));
            got.push((names, stop, tif));
        }
    }
    let (_, _, twin) = &got[got.len() - 1];
    for (names, stop, tif) in &got {
        let near =
            tif.len() == twin.len() && tif.iter().zip(twin).all(|(a, b)| a.abs_diff(*b) <= 1);
        assert!(
            near,
            "{names} (switch {stop}): the raster differs from the twin"
        );
    }
}
