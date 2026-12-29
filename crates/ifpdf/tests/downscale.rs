//! `-dDownScaleFactor`, `tiffscaled32` and `-sNupControl` of the gs CLI. K1: equal to gs, an
//! external program, as in `geometry.rs`; K3 (CLI): resolution tags; K4: the CLI rules. The
//! averaging itself against the engine's own N = 1 plates is K2 of
//! `ifpdf-separate/tests/downscale.rs`. `tiffscaled8` and `tiffscaled24`: K1 against gs and K2
//! refusals here, K7 in [`k3_tags`]. The PNG and JPEG devices: [`k1_png_and_jpeg`], [`k3_tags`];
//! the fitted canvas on them: [`fitted_canvas_on_rgb`].
mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{
    GS, bin, boxed, call, dir, psd_1005, raw, sizes_pdf, stream_bytes, tiff_resolution, without_gs,
};

/// Process fills of 0.2 steps (their N = 1 rasters equal gs) on a 73 × 37 pt page;
/// edges off the 2, 3 and 8 pixel grid at `-r72`.
fn fills_pdf() -> Vec<u8> {
    boxed(
        0.0,
        0.0,
        73.0,
        37.0,
        "",
        Some(
            "0 0 0 1 k 0 0 73 37 re f 0.2 0.6 0 0 k 5 3 41 19 re f \
             0 0.4 0.8 0 k 50 11 13 13 re f 1 0 0 0 k 0 31 7 6 re f",
        ),
    )
}

/// 73 × 37 pt: process fills and a Separation `/Orange` fill over both of them.
fn spot_pdf() -> Vec<u8> {
    raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 73 37] /Resources << /ColorSpace \
          << /CS0 [/Separation /Orange /DeviceCMYK 5 0 R] >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream_bytes(
            "",
            b"0.2 0.4 0 0 k 3 5 40 20 re f 0 0 0.6 0 k 30 1 25 11 re f \
              /CS0 cs 0.6 scn 21 9 37 21 re f",
        ),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 0.8 0] /N 1 >>".to_vec(),
    ])
}

/// The inputs, written into `d`.
fn inputs(d: &Path) {
    std::fs::write(d.join("fills.pdf"), fills_pdf()).expect("input");
    std::fs::write(d.join("spot.pdf"), spot_pdf()).expect("input");
}

/// Output name of a device.
fn out_name(device: &str) -> &'static str {
    match device {
        "psdcmyk" | "psdcmyk16" => "o.psd",
        "jpegcmyk" | "jpeg" | "jpeggray" => "o.jpg",
        "png16m" | "pngalpha" | "png16malpha" | "pnggray" => "o.png",
        "pamcmyk32" => "o.pam",
        "inkcov" | "ink_cov" => "o.txt",
        _ => "o.tif",
    }
}

/// A run in the empty folder `run` under `d`: `-q -sDEVICE=<device> <args> -o <name>
/// ../<input>`; the exit code, stderr and the files it wrote.
fn run(
    program: &Path,
    d: &Path,
    run: &str,
    device: &str,
    args: &[&str],
    input: &str,
) -> (Option<i32>, String, BTreeMap<String, Vec<u8>>) {
    run_to(program, d, run, device, args, input, out_name(device))
}

/// [`run`] with the output name `output`.
fn run_to(
    program: &Path,
    d: &Path,
    run: &str,
    device: &str,
    args: &[&str],
    input: &str,
    output: &str,
) -> (Option<i32>, String, BTreeMap<String, Vec<u8>>) {
    let w = d.join(run);
    let _ = std::fs::remove_dir_all(&w);
    std::fs::create_dir_all(&w).expect("folder");
    let device_arg = format!("-sDEVICE={device}");
    let input = format!("../{input}");
    let mut line = vec!["-q", device_arg.as_str()];
    line.extend_from_slice(args);
    line.extend(["-o", output, input.as_str()]);
    let out = call(program, &line, &w);
    let files = std::fs::read_dir(&w)
        .expect("folder")
        .map(|e| {
            let e = e.expect("entry");
            let name = e.file_name().to_string_lossy().into_owned();
            (name, std::fs::read(e.path()).expect("file"))
        })
        .collect();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        files,
    )
}

/// The files of a run with code 0.
fn written(
    program: &Path,
    d: &Path,
    name: &str,
    device: &str,
    args: &[&str],
    input: &str,
) -> BTreeMap<String, Vec<u8>> {
    let (code, err, files) = run(program, d, name, device, args, input);
    assert_eq!(
        code,
        Some(0),
        "{program:?} {device} {args:?} {input}: {err}"
    );
    assert!(
        !files.is_empty(),
        "{program:?} {device} {args:?} {input}: no file"
    );
    files
}

/// Code 1 with `code` in stderr, nothing written.
fn refused(d: &Path, device: &str, args: &[&str], code: &str) {
    let (status, err, files) = run(&bin(), d, "refused", device, args, "fills.pdf");
    assert_eq!(status, Some(1), "{device} {args:?}: {err}");
    assert!(err.contains(code), "{device} {args:?}: {err}");
    assert!(files.is_empty(), "{device} {args:?}: {:?}", files.keys());
}

const MAX_PIXELS: u64 = 1 << 24;

/// Decoded file: width, height, channel names (PSD), samples of all channels.
type Decoded = (u32, u32, Vec<Vec<u8>>, Vec<u16>);

fn wide(s: &gsref::Samples) -> Vec<u16> {
    match s {
        gsref::Samples::U8(v) => v.iter().map(|&x| u16::from(x)).collect(),
        gsref::Samples::U16(v) => v.clone(),
    }
}

/// Size and samples of a TIFF composite, a TIFF plate (name with `(`) or a PSD file.
fn decoded(name: &str, b: &[u8]) -> Decoded {
    if name.ends_with(".psd") {
        let p = gsref::read::psd(b, MAX_PIXELS).expect("PSD");
        let names = p.channels.iter().map(|(n, _)| n.clone()).collect();
        let samples = p.channels.iter().flat_map(|(_, s)| wide(s)).collect();
        (p.width, p.height, names, samples)
    } else if name.contains('(') {
        let g = gsref::read::tiff(b, MAX_PIXELS).expect("TIFF plate");
        (g.width, g.height, Vec::new(), wide(&g.ink))
    } else {
        let (w, h, data) = gsref::read::tiff_composite(b, MAX_PIXELS).expect("TIFF composite");
        (w, h, Vec::new(), data.into_iter().map(u16::from).collect())
    }
}

/// Our files against gs files: the same names, sizes and decoded samples; `None` if equal,
/// else what differs.
fn differs(ours: &BTreeMap<String, Vec<u8>>, theirs: &BTreeMap<String, Vec<u8>>) -> Option<String> {
    if ours.keys().ne(theirs.keys()) {
        return Some(format!(
            "files {:?} against gs {:?}",
            ours.keys(),
            theirs.keys()
        ));
    }
    for (name, b) in ours {
        let (a, g) = (decoded(name, b), decoded(name, &theirs[name]));
        if (a.0, a.1, &a.2) != (g.0, g.1, &g.2) {
            return Some(format!(
                "{name}: {:?} against gs {:?}",
                (a.0, a.1),
                (g.0, g.1)
            ));
        }
        let bad = a.3.iter().zip(&g.3).filter(|(x, y)| x != y).count();
        if bad > 0 {
            return Some(format!("{name}: {bad} of {} samples", a.3.len()));
        }
    }
    None
}

/// K1: size and decoded samples of every file equal gs on `tiffscaled32`, `tiffsep`
/// (composite and every plate), `psdcmyk`, `psdcmyk16`. Each case is first checked at
/// N = 1: the relation is only claimed where the undownscaled output equals gs.
#[test]
fn k1_equals_gs() {
    if without_gs("k1_equals_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    let d = dir("p2b-k1");
    inputs(&d);
    let cases: [(&[&str], &[u32]); 4] = [
        (&["-r72"], &[2, 3, 8]),
        (&["-r100.5x50"], &[2]),
        (&["-r144", "-g101x51", "-dFIXEDMEDIA"], &[2]),
        (&["-r72", "-g100x100", "-dPDFFitPage"], &[2]),
    ];
    let mut checked = 0;
    for input in ["fills.pdf", "spot.pdf"] {
        for device in ["tiffscaled32", "tiffsep", "psdcmyk", "psdcmyk16"] {
            for (geometry, factors) in cases {
                for &n in std::iter::once(&1).chain(factors) {
                    let factor = format!("-dDownScaleFactor={n}");
                    let mut args = geometry.to_vec();
                    args.push(&factor);
                    let ours = written(&bin(), &d, "ours", device, &args, input);
                    let theirs = written(Path::new(GS), &d, "gs", device, &args, input);
                    if let Some(what) = differs(&ours, &theirs) {
                        panic!("{input} {device} {args:?}: {what}");
                    }
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 2 * 4 * 10);
}

/// `n` bytes.
fn lcg(n: usize) -> Vec<u8> {
    let mut seed = 1u64;
    (0..n)
        .map(|_| {
            seed = (seed * 1_103_515_245 + 12_345) & 0x7FFF_FFFF;
            (seed >> 23) as u8
        })
        .collect()
}

/// Cases `img_g` and `img_rgb` of `gen_ds.py` without their two fills: a 100 × 100 pt page
/// with a 200 × 200 image of LCG samples, one sample per pixel at `-r144`.
fn image_pdf(space: &str, channels: usize) -> Vec<u8> {
    let hex: String = lcg(200 * 200 * channels)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let content =
        format!("q 100 0 0 100 0 0 cm BI /W 200 /H 200 /CS {space} /BPC 8 /F /AHx ID {hex}> EI Q");
    boxed(0.0, 0.0, 100.0, 100.0, "", Some(&content))
}

/// An uncompressed 8-bit TIFF (TIFF 6.0, sections 2 and 8): width, height, Photometric and the
/// samples of the first IFD, strips joined.
fn tiff_raster(t: &[u8]) -> (u32, u32, u32, Vec<u8>) {
    let le = &t[..2] == b"II";
    let u16_at = |at: usize| {
        let b = [t[at], t[at + 1]];
        u32::from(if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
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
    let mut tags = BTreeMap::new();
    for i in 0..u16_at(ifd) as usize {
        let e = ifd + 2 + 12 * i;
        let tag = u16_at(e);
        if ![256, 257, 259, 262, 273, 279].contains(&tag) {
            continue;
        }
        let (short, count) = (u16_at(e + 2) == 3, u32_at(e + 4) as usize);
        let size = if short { 2 } else { 4 };
        let at = if size * count <= 4 {
            e + 8
        } else {
            u32_at(e + 8) as usize
        };
        let values: Vec<u32> = (0..count)
            .map(|k| {
                if short {
                    u16_at(at + 2 * k)
                } else {
                    u32_at(at + 4 * k)
                }
            })
            .collect();
        tags.insert(tag, values);
    }
    assert_eq!(tags[&259], [1], "uncompressed");
    let data = tags[&273]
        .iter()
        .zip(&tags[&279])
        .flat_map(|(&o, &n)| t[o as usize..(o + n) as usize].to_vec())
        .collect();
    (tags[&256][0], tags[&257][0], tags[&262][0], data)
}

/// `tiffscaled8` and `tiffscaled24` at `-r144`, N = 1, 2, 3, on the image pages: size,
/// Photometric and every sample equal gs. One engine run without gs: the print proof
/// downscales too (`tiffscaled24 -difPDFProof` N = 2 writes 100 × 100).
#[test]
fn k1_gray_rgb_equal_gs() {
    let d = dir("p5a-k1");
    std::fs::write(d.join("img_g.pdf"), image_pdf("/DeviceGray", 1)).expect("input");
    std::fs::write(d.join("img_rgb.pdf"), image_pdf("/DeviceRGB", 3)).expect("input");
    let proof = format!("-d{}Proof", ifpdf::PREFIX);
    let args = [proof.as_str(), "-r144", "-dDownScaleFactor=2"];
    let files = written(&bin(), &d, "proof", "tiffscaled24", &args, "img_rgb.pdf");
    let (w, h, _, data) = tiff_raster(&files["o.tif"]);
    assert_eq!((w, h, data.len()), (100, 100, 100 * 100 * 3));
    if without_gs("k1_gray_rgb_equal_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    for (device, input) in [
        ("tiffscaled8", "img_g.pdf"),
        ("tiffscaled24", "img_rgb.pdf"),
    ] {
        for n in [1, 2, 3] {
            let factor = format!("-dDownScaleFactor={n}");
            let args = ["-r144", factor.as_str()];
            let ours = tiff_raster(&written(&bin(), &d, "ours", device, &args, input)["o.tif"]);
            let theirs =
                tiff_raster(&written(Path::new(GS), &d, "gs", device, &args, input)["o.tif"]);
            assert_eq!((ours.0, ours.1), (200 / n, 200 / n), "{device} N = {n}");
            assert_eq!(
                (ours.0, ours.1, ours.2),
                (theirs.0, theirs.1, theirs.2),
                "{device} N = {n}"
            );
            let over = ours.3.iter().zip(&theirs.3).filter(|(a, b)| a != b).count();
            assert_eq!(ours.3.len(), theirs.3.len(), "{device} N = {n}");
            assert_eq!(over, 0, "{device} N = {n}: samples off gs");
        }
    }
}

/// The data of the first PNG chunk `name` (PNG 3rd ed., 5.3).
fn png_chunk<'a>(b: &'a [u8], name: &[u8; 4]) -> &'a [u8] {
    let mut at = 8;
    loop {
        let len = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        if &b[at + 4..at + 8] == name {
            return &b[at + 8..at + 8 + len];
        }
        at += 12 + len;
    }
}

/// The two numbers at the start of the PNG chunk `name`: the sides in `IHDR`, the densities in
/// `pHYs`.
fn png_pair(b: &[u8], name: &[u8; 4]) -> (u32, u32) {
    let data = png_chunk(b, name);
    let at = |k: usize| u32::from_be_bytes(data[k..k + 4].try_into().unwrap());
    (at(0), at(4))
}

/// The segment of a JPEG after `marker`, without its length (ITU-T T.81, B.1.1.4).
fn jpeg_segment(b: &[u8], marker: u8) -> &[u8] {
    let mut at = 2;
    loop {
        let len = usize::from(u16::from_be_bytes([b[at + 2], b[at + 3]]));
        if b[at + 1] == marker {
            return &b[at + 4..at + 2 + len];
        }
        at += 2 + len;
    }
}

/// The columns and rows of a baseline JPEG (SOF0, B.2.2).
fn jpeg_size(b: &[u8]) -> (u32, u32) {
    let sof = jpeg_segment(b, 0xC0);
    let at = |k: usize| u32::from(u16::from_be_bytes([sof[k], sof[k + 1]]));
    (at(3), at(1))
}

/// The channels of an RGB PNG as inks, 255 − v.
fn png_inks(b: &[u8]) -> (u32, u32, [Vec<u8>; 3]) {
    match gsref::read::png(b, MAX_PIXELS).expect("PNG") {
        gsref::read::PngImage::Rgb {
            width,
            height,
            channels,
        } => (width, height, channels),
        gsref::read::PngImage::Gray(_) => panic!("a gray PNG"),
    }
}

/// The PNG and JPEG devices average the blocks of `-dDownScaleFactor`, by the rule of
/// `tiffscaled24`, which [`k1_gray_rgb_equal_gs`] holds to gs; `tiff24nc` has no such key in gs
/// and keeps its bytes at any value.
#[test]
fn k1_png_and_jpeg() {
    let d = dir("s1389-k1");
    std::fs::write(d.join("img.pdf"), image_pdf("/DeviceRGB", 3)).expect("input");
    let ours = |device: &str, args: &[&str]| -> Vec<u8> {
        let files = written(&bin(), &d, "k1", device, args, "img.pdf");
        files.into_values().next().expect("one file")
    };
    let half = ["-r144", "-dDownScaleFactor=2"];
    for device in ["pngalpha", "png16malpha", "pnggray"] {
        let size = png_pair(&ours(device, &half), b"IHDR");
        assert_eq!(size, (100, 100), "{device}");
    }
    for device in ["jpeg", "jpeggray"] {
        assert_eq!(jpeg_size(&ours(device, &half)), (100, 100), "{device}");
    }
    let (w, h, inks) = png_inks(&ours("png16m", &half));
    let scaled = tiff_raster(&ours("tiffscaled24", &half));
    let rgb: Vec<u8> = (0..inks[0].len())
        .flat_map(|at| [0, 1, 2].map(|c| 255 - inks[c][at]))
        .collect();
    assert_eq!((w, h), (100, 100));
    assert!(rgb == scaled.3, "png16m is not tiffscaled24");
    let base = ours("tiff24nc", &["-r144"]);
    for v in ["2", "0", "true"] {
        let factor = format!("-dDownScaleFactor={v}");
        assert!(ours("tiff24nc", &["-r144", &factor]) == base, "{factor}");
    }
}

/// `-g` with `-dPDFFitPage` on an RGB device places a turned page where `pamcmyk32` does.
///
#[test]
fn fitted_canvas_on_rgb() {
    let d = dir("s1389-fit");
    let page = boxed(
        0.0,
        0.0,
        73.0,
        37.0,
        "/Rotate 90",
        Some("0 0 0 1 k 5 3 41 19 re f"),
    );
    std::fs::write(d.join("in.pdf"), page).expect("input");
    let args = ["-r72", "-g200x100", "-dPDFFitPage"];
    // The first and last column and row with ink, on a raster of 200 columns.
    let painted = |ink: Vec<bool>| -> [usize; 4] {
        assert_eq!(ink.len(), 200 * 100);
        let at = || (0..ink.len()).filter(|&at| ink[at]);
        let (columns, rows) = (|| at().map(|at| at % 200), || at().map(|at| at / 200));
        [columns().min(), columns().max(), rows().min(), rows().max()].map(|v| v.expect("ink"))
    };
    let pam = &written(&bin(), &d, "pam", "pamcmyk32", &args, "in.pdf")["o.pam"];
    let pam = &pam[pam.len() - 200 * 100 * 4..];
    let cmyk = painted(pam.chunks(4).map(|p| p[3] > 0).collect());
    let (_, _, inks) = png_inks(&written(&bin(), &d, "png", "png16m", &args, "in.pdf")["o.png"]);
    assert_eq!(painted(inks[0].iter().map(|&v| v > 0).collect()), cmyk);
}

/// On `tiffscaled8` the CMYK value check, code 1 `switch.value` and no file; `pnggray` has
/// it too.
#[test]
fn k2_gray_rgb_refusals() {
    let d = dir("p5a-k2");
    inputs(&d);
    for device in ["tiffscaled8", "pnggray"] {
        for v in ["9", "2.0"] {
            let factor = format!("-dDownScaleFactor={v}");
            refused(&d, device, &[&factor], "switch.value");
        }
    }
}

/// K3 (CLI): TIFF `-r72` N = 2 is 36/1, as gs; `-r100.5x50` N = 2 is the fraction of
/// r/N: 50.25 = 201/4 and 25/1. PSD 1005 equals gs: `-r100.5` N = 2, 73 × 37 at `-r72`
/// N = 2, Letter at `-r2` N = 2, `-r10.00019455` N = 1.
#[test]
fn k3_tags() {
    let d = dir("p2b-k3");
    inputs(&d);
    std::fs::write(
        d.join("letter.pdf"),
        boxed(0.0, 0.0, 612.0, 792.0, "", None),
    )
    .expect("input");
    let tiff = |program: &Path, args: &[&str]| {
        let files = written(program, &d, "tags", "tiffscaled32", args, "fills.pdf");
        tiff_resolution(&files["o.tif"])
    };
    let r72 = ["-r72", "-dDownScaleFactor=2"];
    assert_eq!(tiff(&bin(), &r72), [(36, 1), (36, 1)]);
    assert_eq!(
        tiff(&bin(), &["-r100.5x50", "-dDownScaleFactor=2"]),
        [(201, 4), (25, 1)]
    );
    // The gray and RGB TIFF writer takes r/N as `tiffscaled32` does.
    let r100 = ["-r100", "-dDownScaleFactor=3"];
    let scaled8 = written(&bin(), &d, "tags8", "tiffscaled8", &r100, "fills.pdf");
    assert_eq!(tiff_resolution(&scaled8["o.tif"]), tiff(&bin(), &r100));
    // 50.25 and 25 ppi are 1978 and 984 pixels per metre in a PNG, 50 and 25 in the whole numbers
    // of a JFIF; 73 × 37 pt are 102 × 26 px before the factor.
    let axes = ["-r100.5x50", "-dDownScaleFactor=2"];
    let png = &written(&bin(), &d, "tags_png", "png16m", &axes, "fills.pdf")["o.png"];
    assert_eq!(png_pair(png, b"IHDR"), (51, 13));
    assert_eq!(png_pair(png, b"pHYs"), (1978, 984));
    let jpeg = &written(&bin(), &d, "tags_jpg", "jpeg", &axes, "fills.pdf")["o.jpg"];
    assert_eq!(jpeg_size(jpeg), (51, 13));
    assert_eq!(jpeg_segment(jpeg, 0xE0)[7..12], [1, 0, 50, 0, 25]);
    if without_gs("k3_tags") {
        return;
    }
    assert_eq!(tiff(&bin(), &r72), tiff(Path::new(GS), &r72));
    let psd: [(&str, &[&str]); 4] = [
        ("fills.pdf", &["-r100.5", "-dDownScaleFactor=2"]),
        ("fills.pdf", &["-r72", "-dDownScaleFactor=2"]),
        ("letter.pdf", &["-r2", "-dDownScaleFactor=2"]),
        ("fills.pdf", &["-r10.00019455", "-dDownScaleFactor=1"]),
    ];
    for (input, args) in psd {
        let ours = written(&bin(), &d, "ours", "psdcmyk", args, input);
        let theirs = written(Path::new(GS), &d, "gs", "psdcmyk", args, input);
        assert_eq!(
            psd_1005(&ours["o.psd"]),
            psd_1005(&theirs["o.psd"]),
            "{input} {args:?}"
        );
    }
}

/// K4: N = 1 is the output without the switch on the applying devices; values outside
/// the rule are `switch.value` there and no effect elsewhere; `jpegcmyk` above 1 is refused; the
/// print proof takes the factor on RGB and gray.
#[test]
fn k4_cli() {
    let d = dir("p2b-k4");
    inputs(&d);
    let ours =
        |device: &str, args: &[&str], input: &str| written(&bin(), &d, "k4", device, args, input);
    for device in [
        "tiffsep",
        "tiffscaled32",
        "psdcmyk",
        "psdcmyk16",
        "jpegcmyk",
    ] {
        for input in ["fills.pdf", "spot.pdf"] {
            assert_eq!(
                ours(device, &["-r72", "-dDownScaleFactor=1"], input),
                ours(device, &["-r72"], input),
                "{device} {input}"
            );
        }
    }
    let bad = ["0", "-1", "1.5", "2.0", "true", "9"];
    for device in ["tiffsep", "psdcmyk"] {
        for v in bad {
            refused(
                &d,
                device,
                &[&format!("-dDownScaleFactor={v}")],
                "switch.value",
            );
        }
    }
    refused(
        &d,
        "tiffscaled32",
        &["-r3", "-dDownScaleFactor=4"],
        "switch.value",
    );
    refused(
        &d,
        "jpegcmyk",
        &["-dDownScaleFactor=2"],
        "switch.unsupported",
    );
    refused(
        &d,
        "jpegcmyk",
        &["-dDownScaleFactor=8"],
        "switch.unsupported",
    );
    refused(&d, "jpegcmyk", &["-dDownScaleFactor=9"], "switch.value");
    for device in ["tiff32nc", "pamcmyk32", "inkcov"] {
        let base = ours(device, &[], "spot.pdf");
        for v in bad.iter().chain(&["2"]) {
            assert_eq!(
                ours(device, &[&format!("-dDownScaleFactor={v}")], "spot.pdf"),
                base,
                "{device} {v}"
            );
        }
    }
    for device in ["png16m", "pnggray"] {
        let proof = format!("-d{}Proof", ifpdf::PREFIX);
        let args = [proof.as_str(), "-r72", "-dDownScaleFactor=2"];
        let png = &ours(device, &args, "spot.pdf")["o.png"];
        assert_eq!(png_pair(png, b"IHDR"), (36, 18), "{device}");
    }
    for device in ["tiffsep", "psdcmyk", "tiff32nc"] {
        let base = ours(device, &[], "spot.pdf");
        for nup in ["-sNupControl=", "-sNupControl=1x1"] {
            assert_eq!(ours(device, &[nup], "spot.pdf"), base, "{device} {nup}");
        }
    }
    refused(&d, "tiffsep", &["-sNupControl=2x1"], "switch.unsupported");
}

/// K4: `tiffscaled32` without the switch writes the bytes of `tiff32nc`: one page and five
/// pages with `%d` (five files) and without it (one file), also with `-sCompression=lzw`. A page
/// side of 1 to N - 1 px is `separate.size` before any page is rendered, on both device paths.
/// Without `-r` `tiffscaled32` renders at 600 ppi, so `tiff32nc` takes `-r600`.
///
///
#[test]
fn k4_tiffscaled32_is_tiff32nc() {
    let d = dir("p2b-k4-ts");
    inputs(&d);
    let five: Vec<String> = (0..5)
        .map(|i| format!("0 0 0 0.{} k 0 0 20 20 re f", 2 * i))
        .collect();
    let refs: Vec<&str> = five.iter().map(String::as_str).collect();
    std::fs::write(d.join("five.pdf"), common::pdf(&refs)).expect("input");
    for args in [&[][..], &["-sCompression=lzw"][..]] {
        for (input, output, files) in [
            ("spot.pdf", "o.tif", 1),
            ("five.pdf", "o%d.tif", 5),
            ("five.pdf", "o.tif", 1),
        ] {
            let a = run_to(&bin(), &d, "ts", "tiffscaled32", args, input, output);
            let r600 = [args, &["-r600"][..]].concat();
            let b = run_to(&bin(), &d, "nc", "tiff32nc", &r600, input, output);
            let case = format!("{args:?} {input} -o {output}");
            assert_eq!(a.0, Some(0), "{case}: {}", a.1);
            assert_eq!(a.2.len(), files, "{case}: {:?}", a.2.keys());
            assert_eq!((a.0, &a.2), (b.0, &b.2), "{case}: {}", a.1);
            assert_eq!(a.1.replace("tiffscaled32", "tiff32nc"), b.1, "{case}");
        }
    }
    std::fs::write(d.join("thin.pdf"), sizes_pdf(&[(72, 36), (1, 40)])).expect("input");
    for device in ["tiffscaled32", "tiffscaled8"] {
        let w = d.join(format!("thin-{device}"));
        std::fs::create_dir_all(&w).expect("folder");
        let device_arg = format!("-sDEVICE={device}");
        let line = [
            "-r72",
            "-dDownScaleFactor=2",
            "-o",
            "o%d.tif",
            "../thin.pdf",
        ];
        let out = call(&bin(), &[&[&device_arg[..]][..], &line].concat(), &w);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{device}: {err}");
        assert!(err.contains("Error: separate.size: "), "{device}: {err}");
        let shown = String::from_utf8_lossy(&out.stdout);
        assert!(!shown.contains("Page 1"), "{device}: {shown}");
        let left = std::fs::read_dir(&w).expect("folder").count();
        assert_eq!(left, 0, "{device}");
    }
}
