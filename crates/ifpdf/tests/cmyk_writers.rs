//! `tiff64nc`, `psdcmyk`, `psdcmyk16`, `jpegcmyk` — the CLI output against the `separate` API,
//! file format, limits, several pages and stdout, determinism, comparison with gs.
//!
mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{bin, call, dir};
use ifpdf_host::MemorySink;
use ifpdf_separate::{Bits, CompositeFormat, Compression, Format, Limits, Options, Separate};

const GS: &str = gsref::manifest::DEFAULT_GS;
const MAX: u64 = 1 << 32;

fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: the check against gs is skipped — gs only on macOS");
    }
    skip
}

/// The PDF name `/Name`: bytes outside letters and digits — `#XX`.
fn pdf_name(n: &[u8]) -> String {
    n.iter()
        .map(|&b| {
            if b.is_ascii_alphanumeric() {
                char::from(b).to_string()
            } else {
                format!("#{b:02X}")
            }
        })
        .collect()
}

/// A page: MediaBox, content, spot inks (`/C<i>`, alternate `C1 [0 0.2 0.8 0.1]`).
struct Pg<'a> {
    media: &'a str,
    content: String,
    spots: Vec<Vec<u8>>,
}

fn pdf(pages: &[Pg<'_>]) -> Vec<u8> {
    let n = pages.len();
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + 2 * i)).collect();
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")),
    ];
    for (i, p) in pages.iter().enumerate() {
        let spaces: String = p
            .spots
            .iter()
            .enumerate()
            .map(|(k, s)| {
                format!(
                    "/C{k} [/Separation /{} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                     /C0 [0 0 0 0] /C1 [0 0.2 0.8 0.1] /N 1 >>] ",
                    pdf_name(s)
                )
            })
            .collect();
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{}] /Resources << /ColorSpace << {spaces}>> \
             >> /Contents {} 0 R >>",
            p.media,
            4 + 2 * i
        ));
        objs.push(common::stream("", &p.content));
    }
    common::raw_pdf(&objs)
}

/// Fills by the spot inks `spots` as strips along the width `w` pt.
fn spot_fills(spots: &[Vec<u8>], w: usize) -> String {
    let step = (w / spots.len().max(1)).max(1);
    (0..spots.len())
        .map(|k| format!("/C{k} cs 0.5 scn {} 0 {step} 36 re f ", k * step))
        .collect()
}

/// Page 1 — C 0.3 over the whole page, M 0.4 K 0.1 in a corner, `Gold` 0.5; page 2 — K, without
/// spot inks.
fn gold_pdf() -> Vec<u8> {
    pdf(&[
        Pg {
            media: "0 0 72 36",
            content: "0.3 0 0 0 k 0 0 72 36 re f 0 0.4 0 0.1 k 0 0 36 18 re f \
                      /C0 cs 0.5 scn 40 10 24 20 re f"
                .into(),
            spots: vec![b"Gold".to_vec()],
        },
        Pg {
            media: "0 0 72 36",
            content: "0 0 0 1 k 0 0 72 36 re f".into(),
            spots: vec![],
        },
    ])
}

fn spots_pdf(names: &[&[u8]], media: &str) -> Vec<u8> {
    let spots: Vec<Vec<u8>> = names.iter().map(|n| n.to_vec()).collect();
    pdf(&[Pg {
        media,
        content: format!("0.2 0 0 0 k 0 0 72 36 re f {}", spot_fills(&spots, 72)),
        spots,
    }])
}

fn run(d: &Path, args: &[&str]) -> std::process::Output {
    call(&bin(), args, d)
}

fn ok(out: &std::process::Output) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Code 1 and the error code in stderr.
fn fails(out: &std::process::Output, code: &str) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains(code), "{err}");
}

fn files(d: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(d)
        .expect("folder")
        .map(|e| e.expect("record"))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name, std::fs::read(e.path()).expect("file"))
        })
        .filter(|(n, _)| !n.ends_with(".pdf"))
        .collect()
}

fn output_profile() -> Vec<u8> {
    ifpdf_render::Profiles::default().bytes().output.to_vec()
}

/// PSD resources as in the file: (number, size from the block, data, padding byte).
fn psd_resources(b: &[u8]) -> Vec<(u16, u32, Vec<u8>, bool)> {
    let be32 = |at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap());
    let color = be32(26) as usize;
    let start = 30 + color;
    let len = be32(start) as usize;
    let mut at = start + 4;
    let mut out = Vec::new();
    while at < start + 4 + len {
        assert_eq!(&b[at..at + 4], b"8BIM");
        let id = u16::from_be_bytes([b[at + 4], b[at + 5]]);
        assert_eq!(&b[at + 6..at + 8], [0, 0], "empty name");
        let size = be32(at + 8);
        let data = b[at + 12..at + 12 + size as usize].to_vec();
        at += 12 + size as usize;
        let pad = size % 2 == 1;
        if pad {
            assert_eq!(b[at], 0);
            at += 1;
        }
        out.push((id, size, data, pad));
    }
    assert_eq!(at, start + 4 + len);
    out
}

/// The expected 14 bytes of 1007 by the frac equivalent.
fn display_info(e: [u16; 4]) -> Vec<u8> {
    let mut out = 2u16.to_be_bytes().to_vec();
    for c in e {
        let v = 65535 - ((2 * u64::from(c) * 65535 + 32760) / 65520) as u16;
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(&[0, 0, 2, 0]);
    out
}

/// Plates of `separate` (TIFF, `gsref`) of the page `page`: ink name → ink.
fn plates(
    doc: &ifpdf_model::Document,
    page: u32,
    bits: Bits,
    unavailable: Vec<Vec<u8>>,
) -> BTreeMap<String, gsref::Samples> {
    let sink = MemorySink::new();
    let options = Options {
        pages: Some(vec![page]),
        ppi: 72,
        bits,
        composite: false,
        unavailable,
        ..Options::default()
    };
    let done = Separate::default()
        .run(doc, &options, &sink, ifpdf_host::Resources::default())
        .expect("separate");
    done.data.pages[0]
        .plates
        .iter()
        .map(|p| {
            let file = sink.take(&p.file).expect("plate");
            (
                p.ink.clone(),
                gsref::read::tiff(&file, MAX).expect("tiff").ink,
            )
        })
        .collect()
}

const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// K3-P1 and 'Format' for PSD: channel = a `separate` plate; header, resources, order.
#[test]
fn psd_equals_separate_and_format() {
    let d = dir("s178_psd");
    let pdf = gold_pdf();
    std::fs::write(d.join("g.pdf"), &pdf).expect("input");
    let doc = common::open(&pdf);
    for (device, bits, depth) in [
        ("psdcmyk", Bits::Eight, 8u16),
        ("psdcmyk16", Bits::Sixteen, 16),
    ] {
        ok(&run(
            &d,
            &[
                &format!("-sDEVICE={device}"),
                "-r72",
                "-o",
                "p%d.psd",
                "g.pdf",
            ],
        ));
        let out = files(&d);
        for page in 1..=2u32 {
            let b = &out[&format!("p{page}.psd")];
            let spots = if page == 1 { 1 } else { 0 };
            assert_eq!(&b[..4], b"8BPS");
            assert_eq!(&b[4..6], 1u16.to_be_bytes());
            assert_eq!(&b[12..14], (4 + spots as u16).to_be_bytes());
            assert_eq!(&b[14..22], [0, 0, 0, 36, 0, 0, 0, 72]);
            assert_eq!(&b[22..24], depth.to_be_bytes());
            assert_eq!(&b[24..26], 4u16.to_be_bytes());
            let res = psd_resources(b);
            let ids: Vec<u16> = res.iter().map(|r| r.0).collect();
            assert_eq!(ids, [1006, 1007, 1005, 1039]);
            if page == 1 {
                assert_eq!(res[0].1, 5);
                assert_eq!(res[0].2, b"\x04Gold");
                assert!(res[0].3, "padding byte after 1006");
                assert_eq!(res[1].2, display_info([0, 6552, 26208, 3276]));
            } else {
                assert_eq!((res[0].1, res[1].1), (0, 0));
            }
            let mut ppi = Vec::new();
            for _ in 0..2 {
                ppi.extend_from_slice(&(72u32 << 16).to_be_bytes());
                ppi.extend_from_slice(&[0, 1, 0, 1]);
            }
            assert_eq!(res[2].2, ppi);
            assert_eq!(res[3].2, output_profile());
            let psd = gsref::read::psd(b, MAX).expect("psd");
            let api = plates(&doc, page, bits, vec![]);
            let names: Vec<String> = psd
                .channels
                .iter()
                .skip(4)
                .map(|(n, _)| String::from_utf8(n.clone()).unwrap())
                .collect();
            let api_spots: Vec<String> = api
                .keys()
                .filter(|k| !PROCESS.contains(&k.as_str()))
                .cloned()
                .collect();
            assert_eq!(names, api_spots);
            for (k, (name, samples)) in psd.channels.iter().enumerate() {
                let key = match PROCESS.get(k) {
                    Some(p) => p.to_string(),
                    None => String::from_utf8(name.clone()).unwrap(),
                };
                assert!(samples == &api[&key], "{device} page {page} {key}");
            }
        }
        for f in out.keys() {
            std::fs::remove_file(d.join(f)).unwrap();
        }
    }

    // Channel order: `Zeta`, `Alpha`, `YELLOW` are drawn and declared → by name bytes.
    let order = spots_pdf(&[b"Zeta", b"Alpha", b"YELLOW"], "0 0 72 36");
    std::fs::write(d.join("o.pdf"), &order).expect("input");
    ok(&run(
        &d,
        &["-sDEVICE=psdcmyk", "-r72", "-o", "o.psd", "o.pdf"],
    ));
    let psd = gsref::read::psd(&std::fs::read(d.join("o.psd")).unwrap(), MAX).unwrap();
    let names: Vec<&[u8]> = psd.channels.iter().skip(4).map(|(n, _)| &n[..]).collect();
    assert_eq!(names, [&b"Alpha"[..], b"YELLOW", b"Zeta"]);
}

/// Raw 16-bit samples of an uncompressed `II` TIFF: strips by tags 273 and 279 (SHORT or LONG).
/// IFD entries: tag → (type, count, value or offset).
type Tags = BTreeMap<u16, (u16, u32, u32)>;

fn tiff_tags(b: &[u8]) -> Tags {
    assert_eq!(&b[..2], b"II");
    let le16 = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let le32 = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let ifd = le32(4) as usize;
    let mut tags = BTreeMap::new();
    for i in 0..le16(ifd) as usize {
        let e = ifd + 2 + 12 * i;
        tags.insert(le16(e), (le16(e + 2), le32(e + 4), le32(e + 8)));
    }
    tags
}

fn tiff16(b: &[u8]) -> (Vec<u16>, Tags) {
    let le16 = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let le32 = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let tags = tiff_tags(b);
    let list = |tag: u16| -> Vec<usize> {
        let (typ, count, value) = tags[&tag];
        let size = if typ == 3 { 2 } else { 4 };
        if count as usize * size <= 4 {
            return if typ == 3 {
                vec![(value & 0xFFFF) as usize]
            } else {
                vec![value as usize]
            };
        }
        (0..count as usize)
            .map(|i| {
                let at = value as usize + i * size;
                if typ == 3 {
                    le16(at) as usize
                } else {
                    le32(at) as usize
                }
            })
            .collect()
    };
    let mut raw = Vec::new();
    for (at, len) in list(273).into_iter().zip(list(279)) {
        raw.extend_from_slice(&b[at..at + len]);
    }
    let v = raw
        .chunks(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect();
    (v, tags)
}

/// K3-P1 and 'Format' for `tiff64nc`: composite = the 16-bit process plates of `separate`.
#[test]
fn tiff64nc_equals_separate_and_format() {
    let d = dir("s178_t64");
    let pdf = gold_pdf();
    std::fs::write(d.join("g.pdf"), &pdf).expect("input");
    let doc = common::open(&pdf);
    ok(&run(
        &d,
        &["-sDEVICE=tiff64nc", "-r72", "-o", "t%d.tif", "g.pdf"],
    ));
    for page in 1..=2u32 {
        let b = std::fs::read(d.join(format!("t{page}.tif"))).unwrap();
        let (values, tags) = tiff16(&b);
        assert_eq!(tags[&262].2, 5, "Photometric");
        let (typ, count, at) = tags[&258];
        assert_eq!((typ, count), (3, 4), "BitsPerSample: SHORT × 4");
        let at = at as usize;
        let bps: Vec<u16> = (0..4)
            .map(|i| u16::from_le_bytes([b[at + 2 * i], b[at + 2 * i + 1]]))
            .collect();
        assert_eq!(bps, [16; 4], "BitsPerSample");
        assert_eq!(tags[&259].2, 1, "no compression");
        assert!(tags.contains_key(&34675), "ICC tag");
        let unavailable = if page == 1 {
            vec![b"Gold".to_vec()]
        } else {
            vec![]
        };
        let api = plates(&doc, page, Bits::Sixteen, unavailable);
        for (c, p) in PROCESS.iter().enumerate() {
            let gsref::Samples::U16(ink) = &api[*p] else {
                panic!("16 bit")
            };
            let got: Vec<u16> = values.iter().skip(c).step_by(4).copied().collect();
            assert!(&got == ink, "page {page} {p}");
        }
        if page == 1 {
            // C 0.3 in the top left corner: 16 bit — 19660, as in gs 10.08, not 8 bit × 257 =
            // 77·257 = 19789.
            assert_eq!(values[0], 19660);
            assert_ne!(values[0], 77 * 257);
        }
    }
    // `-sCompression=lzw` — compression 5, the same values (the `gsref` reader has no 8-bit
    // composite).
    ok(&run(
        &d,
        &[
            "-sDEVICE=tiff64nc",
            "-sCompression=lzw",
            "-r72",
            "-o",
            "l%d.tif",
            "g.pdf",
        ],
    ));
    let lzw = std::fs::read(d.join("l1.tif")).unwrap();
    let tags = tiff_tags(&lzw);
    assert_eq!(tags[&259].2, 5, "LZW");
    assert!(!tags.contains_key(&317), "LZW without a predictor");
}

/// K3-P1 for `jpegcmyk`: the CLI file = the JPEG composite of `separate` with the same keys;
/// markers.
#[test]
fn jpegcmyk_equals_separate_and_format() {
    let d = dir("s178_jpeg");
    let pdf = gold_pdf();
    std::fs::write(d.join("g.pdf"), &pdf).expect("input");
    let doc = common::open(&pdf);
    ok(&run(
        &d,
        &["-sDEVICE=jpegcmyk", "-r72", "-o", "j%d.jpg", "g.pdf"],
    ));
    ok(&run(
        &d,
        &["-sDEVICE=jpegcmyk", "-r72", "-o", "all.jpg", "g.pdf"],
    ));
    let out = files(&d);
    let mut joined = Vec::new();
    for page in 1..=2u32 {
        let b = &out[&format!("j{page}.jpg")];
        joined.extend_from_slice(b);
        let sink = MemorySink::new();
        let options = Options {
            pages: Some(vec![page]),
            ppi: 72,
            plates: false,
            composite_format: CompositeFormat::Jpeg,
            compression: Compression::None,
            quality: 75,
            icc: true,
            unavailable: if page == 1 {
                vec![b"Gold".to_vec()]
            } else {
                vec![]
            },
            ..Options::default()
        };
        Separate::default()
            .run(&doc, &options, &sink, ifpdf_host::Resources::default())
            .expect("separate");
        assert_eq!(sink.take(&format!("p{page}.jpg")).as_ref(), Some(b));
        // SOI, APP14 (transform 0), APP2 ICC_PROFILE…, SOF0 C M Y K 1×1, no APP0.
        assert_eq!(&b[..4], [0xFF, 0xD8, 0xFF, 0xEE]);
        assert_eq!(&b[6..11], b"Adobe");
        assert_eq!(b[17], 0, "transform 0");
        let mut at = 2;
        let mut codes = Vec::new();
        let mut icc = Vec::new();
        loop {
            let code = b[at + 1];
            let len = usize::from(u16::from_be_bytes([b[at + 2], b[at + 3]]));
            codes.push(code);
            if code == 0xE2 && &b[at + 4..at + 16] == b"ICC_PROFILE\0" {
                icc.extend_from_slice(&b[at + 18..at + 2 + len]);
            }
            if code == 0xC0 {
                let comps = &b[at + 9..at + 10 + 12];
                assert_eq!(comps[0], 4);
                for (i, id) in b"CMYK".iter().enumerate() {
                    assert_eq!(comps[1 + 3 * i], *id);
                    assert_eq!(comps[2 + 3 * i], 0x11);
                }
            }
            if code == 0xDA {
                break;
            }
            at += 2 + len;
        }
        assert!(!codes.contains(&0xE0), "no JFIF");
        assert_eq!(codes[1], 0xE2, "APP2 right after APP14");
        assert_eq!(icc, output_profile());
    }
    assert_eq!(
        out["all.jpg"], joined,
        "without %d — a concatenation of files"
    );
}

/// Limits of the PSD format description and of the JPEG sides — `separate.size`, code 1, no files.
#[test]
fn limits_before_render() {
    let d = dir("s178_limits");
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("w30001.pdf", spots_pdf(&[], "0 0 30001 1"), "psdcmyk"),
        (
            "s53.pdf",
            spots_pdf(
                &names(53).iter().map(|n| &n[..]).collect::<Vec<_>>(),
                "0 0 72 36",
            ),
            "psdcmyk",
        ),
        (
            "n256.pdf",
            spots_pdf(&[&[b'N'; 256]], "0 0 72 36"),
            "psdcmyk",
        ),
        ("j65501.pdf", spots_pdf(&[], "0 0 65501 1"), "jpegcmyk"),
    ];
    for (name, pdf, device) in cases {
        std::fs::write(d.join(name), pdf).unwrap();
        let out = run(
            &d,
            &[&format!("-sDEVICE={device}"), "-r72", "-o", "x%d.out", name],
        );
        fails(&out, "separate.size");
        assert!(files(&d).is_empty(), "{name}: the files exist");
    }
    // Exactly at the limit — written: 30,000 px; 52 spot inks — 56 channels; a 255-byte name.
    std::fs::write(d.join("w.pdf"), spots_pdf(&[], "0 0 30000 1")).unwrap();
    ok(&run(
        &d,
        &["-sDEVICE=psdcmyk", "-r72", "-o", "w.psd", "w.pdf"],
    ));
    let n52 = names(52);
    std::fs::write(
        d.join("s52.pdf"),
        spots_pdf(&n52.iter().map(|n| &n[..]).collect::<Vec<_>>(), "0 0 72 36"),
    )
    .unwrap();
    ok(&run(
        &d,
        &["-sDEVICE=psdcmyk", "-r72", "-o", "s52.psd", "s52.pdf"],
    ));
    let b = std::fs::read(d.join("s52.psd")).unwrap();
    assert_eq!(&b[12..14], 56u16.to_be_bytes());
    std::fs::write(d.join("n.pdf"), spots_pdf(&[&[b'N'; 255]], "0 0 72 36")).unwrap();
    ok(&run(
        &d,
        &["-sDEVICE=psdcmyk", "-r72", "-o", "n.psd", "n.pdf"],
    ));
    let res = psd_resources(&std::fs::read(d.join("n.psd")).unwrap());
    assert_eq!(res[0].1, 256);
    assert_eq!(res[0].2[0], 0xFF);
    assert_eq!(&res[0].2[1..], [b'N'; 255]);

    // Two pages, the second 30,001 px — a refusal, there is no `p1.psd`.
    let d = dir("s178_limits2");
    let two = pdf(&[
        Pg {
            media: "0 0 72 36",
            content: "0 0 0 1 k 0 0 72 36 re f".into(),
            spots: vec![],
        },
        Pg {
            media: "0 0 30001 1",
            content: "0 0 0 1 k 0 0 9 1 re f".into(),
            spots: vec![],
        },
    ]);
    std::fs::write(d.join("two.pdf"), two).unwrap();
    fails(
        &run(
            &d,
            &["-sDEVICE=psdcmyk", "-r72", "-o", "p%d.psd", "two.pdf"],
        ),
        "separate.size",
    );
    assert!(files(&d).is_empty());
}

fn names(n: usize) -> Vec<Vec<u8>> {
    (0..n).map(|i| format!("S{i:02}").into_bytes()).collect()
}

/// Limit of outputs in memory (API, `MemorySink`): the exact size of PSD and the estimate of JPEG
/// with ICC.
#[test]
fn memory_limit_exact() {
    let pdf = gold_pdf();
    let doc = common::open(&pdf);
    let attempt = |options: &Options, limit: u64| {
        let separate = Separate {
            limits: Limits {
                output_bytes: limit,
                ..Limits::default()
            },
            ..Separate::default()
        };
        separate
            .run(
                &doc,
                options,
                &MemorySink::new(),
                ifpdf_host::Resources::default(),
            )
            .map(|_| ())
            .map_err(|e| (e.code.to_string(), e.text))
    };
    // The refusal before the render names the needed size: with an underestimate the refusal would
    // come from the write with the same code and without that size.
    let refused = |options: &Options, need: u64| {
        let (code, text) = attempt(options, need - 1).unwrap_err();
        assert_eq!(code, "separate.limit", "{text}");
        assert!(text.contains(&format!("{need} more needed)")), "{text}");
    };
    let icc = output_profile().len() as u64;
    let psd = Options {
        pages: Some(vec![1]),
        ppi: 72,
        format: Format::Psd,
        composite: false,
        compression: Compression::None,
        icc: true,
        ..Options::default()
    };
    // Header 26, sections 4 + 4 + 4, compression 2; resources: 1006 (5 + 1), 1007 (14), 1005 (16),
    // 1039 (profile, even?) 12 bytes of block each; planes 5 × 72 × 36.
    let exact =
        26 + 4 + 4 + (12 + 6) + (12 + 14) + (12 + 16) + (12 + icc + icc % 2) + 4 + 2 + 5 * 72 * 36;
    refused(&psd, exact);
    assert_eq!(attempt(&psd, exact), Ok(()));
    // `icc: false`: there is no resource 1039, the file and the exact size are shorter by its
    // block.
    let plain = Options {
        icc: false,
        ..psd.clone()
    };
    let plain_exact = exact - (12 + icc + icc % 2);
    refused(&plain, plain_exact);
    assert_eq!(attempt(&plain, plain_exact), Ok(()));
    let sink = MemorySink::new();
    Separate::default()
        .run(&doc, &plain, &sink, ifpdf_host::Resources::default())
        .expect("separate");
    let b = sink.take("p1.psd").expect("PSD");
    let ids: Vec<u16> = psd_resources(&b).iter().map(|r| r.0).collect();
    assert_eq!(ids, [1006, 1007, 1005]);
    assert_eq!(b.len() as u64, plain_exact);
    let jpeg = Options {
        pages: Some(vec![1]),
        ppi: 72,
        plates: false,
        composite_format: CompositeFormat::Jpeg,
        compression: Compression::None,
        icc: true,
        unavailable: vec![b"Gold".to_vec()],
        ..Options::default()
    };
    // Estimate: 2 × 121 bytes per 8 × 8 block per channel + 333 + profile + 18 per piece.
    //
    let blocks = 9 * 5 * 4;
    let estimate = 242 * blocks + 333 + icc + 18 * icc.div_ceil(65_519);
    refused(&jpeg, estimate);
    assert_eq!(attempt(&jpeg, estimate), Ok(()));
}

/// Option combinations (item 3) and a 16-bit composite with a spot ink plate — `separate.ticket`.
#[test]
fn options_check() {
    let ticket = |o: Options| assert_eq!(o.check().unwrap_err().code, "separate.ticket");
    let psd = Options {
        format: Format::Psd,
        composite: false,
        compression: Compression::None,
        ..Options::default()
    };
    assert!(psd.check().is_ok());
    ticket(Options {
        composite: true,
        ..psd.clone()
    });
    ticket(Options {
        plates: false,
        ..psd.clone()
    });
    ticket(Options {
        compression: Compression::Lzw,
        ..psd.clone()
    });
    let c16 = Options {
        bits: Bits::Sixteen,
        plates: false,
        ..Options::default()
    };
    assert!(c16.check().is_ok());
    ticket(Options {
        plates: true,
        ..c16.clone()
    });
    for format in [CompositeFormat::Pam, CompositeFormat::Jpeg] {
        ticket(Options {
            composite_format: format,
            ..c16.clone()
        });
    }
    let doc = common::open(&gold_pdf());
    let error = Separate::default()
        .run(
            &doc,
            &Options { ppi: 72, ..c16 },
            &MemorySink::new(),
            ifpdf_host::Resources::default(),
        )
        .expect_err("refusal");
    assert_eq!(error.code, "separate.ticket");
    assert!(
        error.text.contains("page 1") && error.text.contains("Gold"),
        "{}",
        error.text
    );
}

/// Several pages and stdout; determinism of the streams.
#[test]
fn pages_stdout_threads() {
    let d = dir("s178_pages");
    std::fs::write(d.join("g.pdf"), gold_pdf()).unwrap();
    for (device, out) in [
        ("psdcmyk", "x.psd"),
        ("psdcmyk", "-"),
        ("tiff64nc", "x.tif"),
    ] {
        fails(
            &run(
                &d,
                &[&format!("-sDEVICE={device}"), "-r72", "-o", out, "g.pdf"],
            ),
            "output.template",
        );
        assert!(files(&d).is_empty(), "{device} {out}");
    }
    fails(
        &run(&d, &["-sDEVICE=tiff64nc", "-r72", "-o", "-", "g.pdf"]),
        "output.stdout",
    );
    // One page in `-o -` = the file.
    let one = run(
        &d,
        &[
            "-q",
            "-sDEVICE=psdcmyk",
            "-r72",
            "-dLastPage=1",
            "-o",
            "-",
            "g.pdf",
        ],
    );
    ok(&one);
    ok(&run(
        &d,
        &[
            "-sDEVICE=psdcmyk",
            "-r72",
            "-dLastPage=1",
            "-o",
            "x.psd",
            "g.pdf",
        ],
    ));
    assert_eq!(one.stdout, std::fs::read(d.join("x.psd")).unwrap());
    // Determinism.
    for (device, ext) in [
        ("psdcmyk16", "psd"),
        ("tiff64nc", "tif"),
        ("jpegcmyk", "jpg"),
    ] {
        let a = format!("a%d.{ext}");
        let b = format!("b%d.{ext}");
        ok(&run(
            &d,
            &[
                &format!("-sDEVICE={device}"),
                "-r72",
                "-dNumRenderingThreads=1",
                "-o",
                &a,
                "g.pdf",
            ],
        ));
        ok(&run(
            &d,
            &[&format!("-sDEVICE={device}"), "-r72", "-o", &b, "g.pdf"],
        ));
        for page in 1..=2 {
            let read = |p: &str| std::fs::read(d.join(p.replace("%d", &page.to_string()))).unwrap();
            assert!(read(&a) == read(&b), "{device} page {page}");
        }
    }
}

/// Check against gs: PSD — channels, names, order, header, 1005, planes; 1007 ±1;
/// `tiff64nc` — values; a 255-byte name — 1006 as in gs.
#[test]
fn against_gs() {
    if without_gs("against_gs") {
        return;
    }
    let d = dir("s178_gs");
    let order = spots_pdf(&[b"Zeta", b"Alpha", b"YELLOW"], "0 0 72 36");
    std::fs::write(d.join("o.pdf"), &order).unwrap();
    std::fs::write(d.join("n.pdf"), spots_pdf(&[&[b'N'; 255]], "0 0 72 36")).unwrap();
    for device in ["psdcmyk", "psdcmyk16"] {
        let ours = format!("ours_{device}.psd");
        let theirs = format!("gs_{device}.psd");
        ok(&run(
            &d,
            &[&format!("-sDEVICE={device}"), "-r72", "-o", &ours, "o.pdf"],
        ));
        ok(&call(
            Path::new(GS),
            &[
                "-q",
                &format!("-sDEVICE={device}"),
                "-r72",
                "-o",
                &theirs,
                "o.pdf",
            ],
            &d,
        ));
        let a = std::fs::read(d.join(&ours)).unwrap();
        let b = std::fs::read(d.join(&theirs)).unwrap();
        assert_eq!(a[..26], b[..26], "{device}: header");
        let (pa, pb) = (
            gsref::read::psd(&a, MAX).unwrap(),
            gsref::read::psd(&b, MAX).unwrap(),
        );
        assert_eq!(pa, pb, "{device}: channels, names, order, planes");
        let (ra, rb) = (psd_resources(&a), psd_resources(&b));
        let find =
            |r: &[(u16, u32, Vec<u8>, bool)], id| r.iter().find(|x| x.0 == id).unwrap().2.clone();
        assert_eq!(find(&ra, 1005), find(&rb, 1005));
        let (da, db) = (find(&ra, 1007), find(&rb, 1007));
        assert_eq!(da.len(), db.len());
        for (x, y) in da.chunks(2).zip(db.chunks(2)) {
            let (x, y) = (
                u16::from_be_bytes([x[0], x[1]]),
                u16::from_be_bytes([y[0], y[1]]),
            );
            assert!(x.abs_diff(y) <= 1, "{device}: 1007 {x} against {y}");
        }
    }
    ok(&run(
        &d,
        &["-sDEVICE=psdcmyk", "-r72", "-o", "n_ours.psd", "n.pdf"],
    ));
    ok(&call(
        Path::new(GS),
        &["-q", "-sDEVICE=psdcmyk", "-r72", "-o", "n_gs.psd", "n.pdf"],
        &d,
    ));
    let one = |p: &str| {
        let r = psd_resources(&std::fs::read(d.join(p)).unwrap());
        r.iter().find(|x| x.0 == 1006).unwrap().2.clone()
    };
    assert_eq!(one("n_ours.psd"), one("n_gs.psd"));

    std::fs::write(d.join("g.pdf"), gold_pdf()).unwrap();
    ok(&run(
        &d,
        &["-sDEVICE=tiff64nc", "-r72", "-o", "t%d.tif", "g.pdf"],
    ));
    ok(&call(
        Path::new(GS),
        &["-q", "-sDEVICE=tiff64nc", "-r72", "-o", "g%d.tif", "g.pdf"],
        &d,
    ));
    for page in 1..=2 {
        let read = |p: String| tiff16(&std::fs::read(d.join(p)).unwrap()).0;
        assert!(
            read(format!("t{page}.tif")) == read(format!("g{page}.tif")),
            "tiff64nc page {page}"
        );
    }
}
