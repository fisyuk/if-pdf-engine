//! Downscale of the API: K2 (own relation: the rule of decision 1 over the engine's own N = 1
//! plates, the composite by the writer from the reduced plates), K3 (resolution pairs), K5 (passes
//! and principle 5), K6 (sizes).
//!
mod util;

use std::io::Cursor;

use ifpdf_host::Resources;
use ifpdf_model::{Bytes, Document};
use ifpdf_plates::{
    Bits as PlateBits, Equivalent, FileContent, FileFormat, FileSpec, Ink as PlateInk, PageWriter,
    PlateSpec, TiffCompression,
};
use ifpdf_render::Samples;
use util::{
    Ink, Memory, Run, assemble, engine, error_code, run, run_with, sep, tiff_ink, tiff_raw,
};

/// Page 73 × 37 pt: a random CMYK image, one image sample per pixel at 72 ppi (sides not
/// divisible by 2, 3, 8).
fn image_pdf() -> Vec<u8> {
    let (w, h) = (73usize, 37usize);
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let data: Vec<u8> = (0..w * h * 4)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    let content = format!("q {w} 0 0 {h} 0 0 cm /Im Do Q");
    let mut image = format!(
        "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /Length {} >>\nstream\n",
        data.len()
    )
    .into_bytes();
    image.extend_from_slice(&data);
    image.extend_from_slice(b"\nendstream");
    assemble(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources << /XObject << \
             /Im 5 0 R >> >> /Contents 4 0 R >>"
        )
        .into_bytes(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        )
        .into_bytes(),
        image,
    ])
}

/// Page 73 × 37 pt: a Separation fill overlapping two CMYK fills, edges off the 2, 3 and
/// 8 grids.
fn spot_pdf() -> Vec<u8> {
    util::pdf(&[util::PageSpec {
        media: "0 0 73 37",
        resources: "/ColorSpace << /CS0 [/Separation /Spot1 /DeviceCMYK << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [0.1 0.9 0.3 0] /N 1 >>] >>",
        content: "0.6 0.1 0 0.2 k 3 2 41 23 re f 0 0.4 0.7 0 k 29 13 37 21 re f \
                  /CS0 cs 0.7 scn 17 7 31 19 re f",
    }])
}

fn options(n: u32) -> sep::Options {
    sep::Options {
        ppi: 72,
        downscale: n,
        compression: sep::Compression::None,
        ..Default::default()
    }
}

fn ok(run: &Run, what: &str) {
    assert_eq!(error_code(run), None, "{what}: {}", util::error_text(run));
}

/// Plates of the engine's own render at N = 1: (width, height, planes with equivalents).
struct Own {
    width: u32,
    height: u32,
    planes: Vec<(Vec<u32>, Option<[u16; 4]>)>,
}

fn own(pdf: &[u8], sixteen: bool) -> Own {
    let doc = Document::open(Bytes::from(pdf.to_vec()), &ifpdf_model::Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let mut options = ifpdf_render::Options::new(72);
    if sixteen {
        options.bits = ifpdf_render::Bits::Sixteen;
    }
    let plates = ifpdf_render::render(&doc, &page, &options).unwrap().plates;
    Own {
        width: plates.width,
        height: plates.height,
        planes: plates
            .planes
            .iter()
            .map(|p| {
                let values = match &p.samples {
                    Samples::U8(v) => v.iter().map(|&s| u32::from(s)).collect(),
                    Samples::U16(v) => v.iter().map(|&s| u32::from(s)).collect(),
                };
                (values, p.equivalent)
            })
            .collect(),
    }
}

/// The rule of decision 1 over a full plate: ⌊W/N⌋ × ⌊H/N⌋, (Σ + ⌊N²/2⌋) div N².
fn reduced(own: &Own, n: u32) -> Own {
    let (w, h) = (own.width / n, own.height / n);
    let planes = own
        .planes
        .iter()
        .map(|(plane, equivalent)| {
            let mut out = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                for x in 0..w {
                    let mut sum = 0;
                    for by in 0..n {
                        for bx in 0..n {
                            sum += plane[((y * n + by) * own.width + x * n + bx) as usize];
                        }
                    }
                    out.push((sum + n * n / 2) / (n * n));
                }
            }
            (out, *equivalent)
        })
        .collect();
    Own {
        width: w,
        height: h,
        planes,
    }
}

/// The composite of `plates` by the writer's rule: PAM 8 bit, or TIFF 16 bit data.
fn composite(plates: &Own, sixteen: bool) -> Vec<u8> {
    let specs = plates
        .planes
        .iter()
        .map(|(_, e)| PlateSpec {
            bits: if sixteen {
                PlateBits::Sixteen
            } else {
                PlateBits::Eight
            },
            equivalent: e.map(Equivalent),
        })
        .collect();
    let format = if sixteen {
        FileFormat::Tiff(TiffCompression::None)
    } else {
        FileFormat::Pam
    };
    let file = FileSpec::new(FileContent::Composite, format, Cursor::new(Vec::new()));
    let mut writer = PageWriter::with_resolution(
        plates.width,
        plates.height,
        [72.0; 2],
        specs,
        vec![file],
        1,
        u64::MAX,
    )
    .unwrap();
    let eight: Vec<Vec<u8>> = plates
        .planes
        .iter()
        .map(|(p, _)| p.iter().map(|&v| v as u8).collect())
        .collect();
    let wide: Vec<Vec<u16>> = plates
        .planes
        .iter()
        .map(|(p, _)| p.iter().map(|&v| v as u16).collect())
        .collect();
    let inks: Vec<PlateInk<'_>> = if sixteen {
        wide.iter().map(|p| PlateInk::U16(p)).collect()
    } else {
        eight.iter().map(|p| PlateInk::U8(p)).collect()
    };
    writer.rows(0, plates.height, &inks).unwrap();
    let file = writer.finish().unwrap().remove(0).0.into_inner();
    if sixteen { tiff_raw(&file) } else { file }
}

fn values(ink: Ink) -> Vec<u32> {
    match ink {
        Ink::U8(v) => v.into_iter().map(u32::from).collect(),
        Ink::U16(v) => v.into_iter().map(u32::from).collect(),
    }
}

/// K2: output at N = 2, 3, 8 equals the rule of decision 1 over the engine's own N = 1 plates; the
/// composite equals the writer's composite of those reduced plates. 8 bit: both pages, plates and
/// composite; 16 bit: the CMYK page composite, the spot page plates.
#[test]
fn k2_own_relation() {
    for (label, pdf) in [("image", image_pdf()), ("spot", spot_pdf())] {
        for sixteen in [false, true] {
            let full = own(&pdf, sixteen);
            for n in [1, 2, 3, 8] {
                let want = reduced(&full, n);
                let mut o = options(n);
                o.composite_format = sep::CompositeFormat::Pam;
                if sixteen {
                    o.bits = sep::Bits::Sixteen;
                    o.composite_format = sep::CompositeFormat::Tiff;
                    // A 16-bit composite goes without plate files.
                    o.plates = label == "spot";
                    o.composite = label == "image";
                }
                let what = format!("{label}, 16 bit {sixteen}, N {n}");
                let got = run(&engine(), o.clone(), &pdf);
                ok(&got, &what);
                if o.plates {
                    let plates: Vec<_> = got
                        .outputs
                        .iter()
                        .filter(|f| f.name.ends_with(".tif"))
                        .collect();
                    assert_eq!(plates.len(), want.planes.len(), "{what}");
                    for (file, (plane, _)) in plates.iter().zip(&want.planes) {
                        assert!(
                            values(tiff_ink(&file.bytes)) == *plane,
                            "{what}: {}",
                            file.name
                        );
                    }
                }
                if o.composite {
                    let name = if sixteen { "p1.tif" } else { "p1.pam" };
                    let file = util::output(&got, name);
                    let ours = if sixteen {
                        tiff_raw(&file.bytes)
                    } else {
                        file.bytes.clone()
                    };
                    assert!(ours == composite(&want, sixteen), "{what}: composite");
                }
            }
        }
    }
}

/// `own` with every ink added into the four channels and cut at 100 %, counted pixel by pixel.
fn folded(own: &Own, top: u64) -> Own {
    let planes = (0..4)
        .map(|c| {
            let sum = |x: usize| {
                let part = |(plane, e): &(Vec<u32>, Option<[u16; 4]>)| {
                    u64::from(plane[x]) * e.map_or(0, |e| u64::from(e[c]))
                };
                (own.planes.iter().map(part).sum::<u64>() / 32760).min(top) as u32
            };
            let mut process = [0; 4];
            process[c] = 32760;
            let size = (own.width * own.height) as usize;
            ((0..size).map(sum).collect(), Some(process))
        })
        .collect();
    Own { planes, ..*own }
}

/// Without plate files the spot inks are added and cut at 100 % at the resolution of the render,
/// then come the device link (`link_swap.icc`: C and M exchanged) and the mean; the same bytes
/// on 1 and 4 threads. The page: a spot ink of K .7 over K .6, its edges at odd rows.
#[test]
fn a_composite_adds_its_spot_inks_first() {
    let pdf = util::pdf(&[util::PageSpec {
        media: "0 0 20 1100",
        resources: "/ColorSpace << /CS0 [/Separation /Spot1 /DeviceCMYK << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [0.1 0.9 0.3 0.7] /N 1 >>] >> \
                    /ExtGState << /O << /op true >> >>",
        content: "0.6 0.1 0 0.6 k 0 0 20 1095 re f /O gs /CS0 cs 1 scn 3 7 11 1080 re f",
    }]);
    let swap = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/link_swap.icc");
    let swap: std::sync::Arc<[u8]> = std::fs::read(swap).unwrap().into();
    for sixteen in [false, true] {
        let full = own(&pdf, sixteen);
        let sums = folded(&full, if sixteen { 65535 } else { 255 });
        let late = reduced(&full, 2);
        assert!(
            composite(&reduced(&sums, 2), sixteen) != composite(&late, sixteen),
            "the page tells the two orders apart"
        );
        for (link, n) in [(false, 2), (true, 1), (true, 2)] {
            let mut want = reduced(&sums, n);
            if link {
                let (left, right) = want.planes.split_at_mut(1);
                std::mem::swap(&mut left[0].0, &mut right[0].0);
            }
            let mut o = options(n);
            o.plates = false;
            o.device_link = link.then(|| swap.clone());
            o.composite_format = sep::CompositeFormat::Pam;
            if sixteen {
                o.bits = sep::Bits::Sixteen;
                o.composite_format = sep::CompositeFormat::Tiff;
            }
            for threads in [1, 4] {
                let sink = Memory::default();
                let resources = Resources {
                    threads,
                    ..Resources::default()
                };
                let what = format!("16 bit {sixteen}, link {link}, N {n}, threads {threads}");
                ok(&run_with(&engine(), &o, &pdf, &sink, resources), &what);
                let file = sink.files().remove(0).bytes;
                let ours = if sixteen { tiff_raw(&file) } else { file };
                assert!(ours == composite(&want, sixteen), "{what}");
            }
        }
    }
}

/// RATIONAL tag `tag` of the first IFD of a little-endian TIFF: (numerator, denominator).
fn tiff_rational(tiff: &[u8], tag: u16) -> (u32, u32) {
    let u16_at = |i: usize| u16::from_le_bytes([tiff[i], tiff[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes(tiff[i..i + 4].try_into().unwrap());
    assert_eq!(&tiff[..4], b"II*\0", "classic TIFF");
    let ifd = u32_at(4) as usize;
    let at = (0..usize::from(u16_at(ifd)))
        .map(|k| ifd + 2 + 12 * k)
        .find(|&e| u16_at(e) == tag)
        .expect("tag");
    let value = u32_at(at + 8) as usize;
    (u32_at(value), u32_at(value + 4))
}

/// Data of PSD image resource `id`.
fn psd_resource(psd: &[u8], id: u16) -> Vec<u8> {
    let be32 = |i: usize| u32::from_be_bytes(psd[i..i + 4].try_into().unwrap()) as usize;
    let mut q = 26 + 4 + be32(26) + 4;
    loop {
        let rid = u16::from_be_bytes([psd[q + 4], psd[q + 5]]);
        let name = usize::from(psd[q + 6]);
        q += 7 + name + (1 + name) % 2;
        let size = be32(q);
        if rid == id {
            return psd[q + 4..q + 4 + size].to_vec();
        }
        q += 4 + size + size % 2;
    }
}

/// K3: TIFF pairs (rx/N, ry/N); PSD 1005 = gs (measured).
///
#[test]
fn k3_resolution_pairs() {
    let marked = util::pdf(&[util::page(
        "0 0 72 36",
        "0 0 0 1 k 0 0 72 36 re f 1 0 0 0 k 0 30 6 6 re f",
    )]);
    for (pair, want) in [
        ([72.0, 72.0], [(36, 1), (36, 1)]),
        ([100.5, 50.0], [(201, 4), (25, 1)]),
    ] {
        let mut o = options(2);
        o.resolution = Some(pair);
        let got = run(&engine(), o, &marked);
        ok(&got, &format!("{pair:?}"));
        assert_eq!(got.outputs.len(), 5);
        for file in &got.outputs {
            let tags = [282u16, 283].map(|t| tiff_rational(&file.bytes, t));
            assert_eq!(tags, want, "{pair:?}: {}", file.name);
        }
    }
    let letter = util::pdf(&[util::page("0 0 612 792", "0 0 0 1 k 0 0 9 9 re f")]);
    let page_73 = util::pdf(&[util::page("0 0 73 37", "0 0 0 1 k 0 0 9 9 re f")]);
    for (pdf, r, n, want) in [
        (&marked, 100.5, 2, ["0031C0A2", "00324000"]),
        (&page_73, 72.0, 2, ["002381C1", "002306EB"]),
        (&letter, 2.0, 2, ["0000F0F1", "00010000"]),
        (&marked, 10.000_194_55, 1, ["000A000D", "000A000D"]),
    ] {
        for bits in [sep::Bits::Eight, sep::Bits::Sixteen] {
            let mut o = options(n);
            o.resolution = Some([r; 2]);
            o.format = sep::Format::Psd;
            o.composite = false;
            o.bits = bits;
            let got = run(&engine(), o, pdf);
            ok(&got, &format!("PSD r {r}, N {n}"));
            let res = psd_resource(&got.outputs[0].bytes, 1005);
            let axes: Vec<String> = [0, 8]
                .iter()
                .map(|&at| res[at..at + 4].iter().map(|b| format!("{b:02X}")).collect())
                .collect();
            assert_eq!(axes, want, "PSD r {r}, N {n}, {bits:?}");
        }
    }
}

/// K5: N = 3, passes of 7 rows and the default plan give the same bytes; two runs too.
#[test]
fn k5_passes_and_repeat() {
    let pdf = spot_pdf();
    let image = image_pdf();
    let tiff = options(3);
    let jpeg = sep::Options {
        plates: false,
        composite_format: sep::CompositeFormat::Jpeg,
        ..options(3)
    };
    let psd = sep::Options {
        format: sep::Format::Psd,
        composite: false,
        bits: sep::Bits::Sixteen,
        ..options(3)
    };
    let passes = sep::Separate {
        pass_rows: 7,
        ..engine()
    };
    for (label, o, input) in [
        ("TIFF", &tiff, &pdf),
        ("JPEG", &jpeg, &image),
        ("PSD 16", &psd, &pdf),
    ] {
        let one = run(&engine(), o.clone(), input);
        ok(&one, label);
        assert!(!one.outputs.is_empty(), "{label}");
        let again = run(&engine(), o.clone(), input);
        assert!(one.outputs == again.outputs, "{label}: two runs");
        let rows = run(&passes, o.clone(), input);
        ok(&rows, label);
        assert!(one.outputs == rows.outputs, "{label}: passes of 7 rows");
    }
}

/// K6: PSD sides are checked on the output, render checks on the render raster; a factor with r/N
/// below 1 is refused before any file.
#[test]
fn k6_sizes() {
    let wide = util::pdf(&[util::page("0 0 600 1", "0 0 0 1 k 0 0 300 1 re f")]);
    for (r, n, code) in [
        (7200.0, 2, None),
        (7201.2, 2, Some("separate.size")),
        (7200.0, 1, Some("separate.size")),
        (7201.2, 1, Some("separate.size")),
    ] {
        let o = sep::Options {
            resolution: Some([r; 2]),
            format: sep::Format::Psd,
            composite: false,
            ..options(n)
        };
        let got = run(&engine(), o, &wide);
        assert_eq!(error_code(&got).as_deref(), code, "r {r}, N {n}");
        if code.is_none() {
            let psd = &got.outputs[0].bytes;
            let width = u32::from_be_bytes(psd[18..22].try_into().unwrap());
            assert_eq!(width, 30_000, "r {r}, N {n}");
        }
    }
    for pair in [[3.0, 3.0], [72.0, 3.0]] {
        let sink = Memory::default();
        let o = sep::Options {
            resolution: Some(pair),
            ..options(4)
        };
        let got = run_with(&engine(), &o, &spot_pdf(), &sink, Resources::default());
        assert_eq!(
            error_code(&got).as_deref(),
            Some("separate.ticket"),
            "{pair:?}"
        );
        assert!(sink.files().is_empty(), "{pair:?}: no file");
    }
    // A render side shorter than N: `separate.size` before any file.
    let thin = util::pdf(&[util::page("0 0 1 40", "0 0 0 1 k 0 0 1 40 re f")]);
    let sink = Memory::default();
    let got = run_with(&engine(), &options(2), &thin, &sink, Resources::default());
    assert_eq!(error_code(&got).as_deref(), Some("separate.size"));
    assert!(sink.files().is_empty(), "no file");
}
