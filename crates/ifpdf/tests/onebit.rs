//! The halftoned 1-bit devices of the gs CLI: K2 (`tiffsep1` against gs), K4 (device wiring
//! against gs), K5 (engine only). Before the bits of a row, the engine's 8-bit raster of the
//! same family equals gs's on the same page and switches: a difference there is a render
//! difference, not a halftone one.
//!
//!
//!
mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::onebit;
use common::{GS, bin, call, dir, raw, stream_bytes, without_gs};

const MAX_PIXELS: u64 = 1 << 24;

/// The LCG of `gen_ds.py`, seed 1.
fn lcg(n: usize) -> Vec<u8> {
    let mut seed = 1u64;
    (0..n)
        .map(|_| {
            seed = (seed * 1_103_515_245 + 12_345) & 0x7FFF_FFFF;
            (seed >> 23) as u8
        })
        .collect()
}

/// An n × n inline image of `comps` components over a side × side pt square at (x, 0).
fn image(side: u32, x: u32, n: usize, cs: &str, comps: usize) -> String {
    let hex: String = lcg(n * n * comps)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("q {side} 0 0 {side} {x} 0 cm BI /W {n} /H {n} /CS {cs} /BPC 8 /F /AHx ID {hex}> EI Q")
}

/// One page of `w` × `h` pt with `content` and the resource dictionary body `resources`.
fn page(w: u32, h: u32, content: &str, resources: &str) -> Vec<u8> {
    raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources 5 0 R /Contents 4 0 R >>"
        )
        .into_bytes(),
        stream_bytes("", content.as_bytes()),
        format!("<< {resources} >>").into_bytes(),
    ])
}

const SPOT: &str = "/ColorSpace << /CS0 [/Separation /SpotA /DeviceCMYK << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 0.8 0] /N 1 >>] >>";

/// K2 page `k2_<r>`: 36 × 18 pt, a DeviceCMYK and a Separation `SpotA` image of n × n samples,
/// n = 18·r/72.
fn k2_pdf(r: u32) -> Vec<u8> {
    let n = (18 * r / 72) as usize;
    let content = format!(
        "{} {}",
        image(18, 0, n, "/DeviceCMYK", 4),
        image(18, 18, n, "/CS0", 1)
    );
    page(36, 18, &content, SPOT)
}

/// The K4 page: 48 × 48 pt with one n × n image over it.
fn square_pdf(n: usize, cs: &str, comps: usize) -> Vec<u8> {
    page(48, 48, &image(48, 0, n, cs, comps), "")
}

/// k/255 rounded up to 12 decimals.
fn up12(k: u64) -> String {
    let q = (k * 1_000_000_000_000).div_ceil(255);
    format!("{}.{:012}", q / 1_000_000_000_000, q % 1_000_000_000_000)
}

/// The band page: 48 × 48 pt, four 12 pt gray bands at 32, 96, 160, 224 / 255.
fn bands_pdf() -> Vec<u8> {
    let content: Vec<String> = [32, 96, 160, 224]
        .iter()
        .enumerate()
        .map(|(i, &k)| format!("{} g {} 0 12 48 re f", up12(k), 12 * i))
        .collect();
    page(48, 48, &content.join(" "), "")
}

type Files = BTreeMap<String, Vec<u8>>;

/// A run in the empty folder `run` under `d`: `-q -sDEVICE=<device> <args> -o <output>
/// ../<input>`; the exit code, stderr and the files it wrote.
fn run(
    program: &Path,
    d: &Path,
    run: &str,
    device: &str,
    args: &[&str],
    (input, output): (&str, &str),
) -> (Option<i32>, String, Files) {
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

/// The files of a run with code 0, output `o.<ext>`.
fn written(program: &Path, d: &Path, device: &str, args: &[&str], input: &str) -> Files {
    let ext = match device {
        "pbmraw" => "pbm",
        "pngmono" | "pngmonod" => "png",
        _ => "tif",
    };
    let output = format!("o.{ext}");
    let name = if program == Path::new(GS) {
        "gs"
    } else {
        "ours"
    };
    let (code, err, files) = run(program, d, name, device, args, (input, &output));
    assert_eq!(
        code,
        Some(0),
        "{program:?} {device} {args:?} {input}: {err}"
    );
    assert!(!files.is_empty(), "{program:?} {device} {args:?}: no file");
    files
}

/// The 8-bit raster of a TIFF file: one sample per pixel (a plate, `tiffgray`) or a CMYK
/// composite.
fn raster8(name: &str, b: &[u8]) -> (u32, u32, Vec<u8>) {
    if onebit::tiff(b).tag(277).unwrap_or(1) == 1 {
        let g = gsref::read::tiff(b, MAX_PIXELS).expect("TIFF plate");
        let ink = match g.ink {
            gsref::Samples::U8(v) => v,
            gsref::Samples::U16(_) => panic!("{name}: 16 bit"),
        };
        (g.width, g.height, ink)
    } else {
        gsref::read::tiff_composite(b, MAX_PIXELS).expect("TIFF composite")
    }
}

/// The 8-bit rasters of a run by file name: width, height, samples.
type Rasters = BTreeMap<String, (u32, u32, Vec<u8>)>;

/// The render pre-check: the engine's 8-bit `device` files equal gs's at tolerance 0; the
/// engine's rasters.
fn pre_check(d: &Path, device: &str, args: &[&str], input: &str) -> Rasters {
    let ours = written(&bin(), d, device, args, input);
    let theirs = written(Path::new(GS), d, device, args, input);
    assert!(
        ours.keys().eq(theirs.keys()),
        "render difference, not a halftone one: {device} {args:?} {input}: files {:?} against gs {:?}",
        ours.keys(),
        theirs.keys()
    );
    for (name, b) in &ours {
        let (a, g) = (raster8(name, b), raster8(name, &theirs[name]));
        let bad = a.2.iter().zip(&g.2).filter(|(x, y)| x != y).count();
        assert!(
            (a.0, a.1) == (g.0, g.1) && bad == 0,
            "render difference, not a halftone one: {device} {args:?} {input} {name}: {:?} against gs {:?}, {bad} samples differ",
            (a.0, a.1),
            (g.0, g.1)
        );
    }
    ours.iter()
        .map(|(name, b)| (name.clone(), raster8(name, b)))
        .collect()
}

/// The 1-bit TIFF files of both programs: the same names, sizes, pixels and `tags`.
/// The data of the first PNG chunk `name` (PNG 3rd ed. §5.3: length, type, data, CRC).
fn png_chunk<'a>(b: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 8;
    while at + 8 <= b.len() {
        let len = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        if &b[at + 4..at + 8] == name {
            return b.get(at + 8..at + 8 + len);
        }
        at += 12 + len;
    }
    None
}

fn same_tiffs(ours: &Files, theirs: &Files, tags: &[u16], what: &str) {
    for (name, bad) in tiff_diff(ours, theirs, tags, what) {
        assert!(bad.is_empty(), "{what} {name}: {} pixels differ", bad.len());
    }
}

/// The 1-bit TIFF files of both programs: the same names, sizes and `tags`; the indexes of the
/// differing pixels of every file.
fn tiff_diff(
    ours: &Files,
    theirs: &Files,
    tags: &[u16],
    what: &str,
) -> BTreeMap<String, Vec<usize>> {
    assert!(
        ours.keys().eq(theirs.keys()),
        "{what}: files {:?} against gs {:?}",
        ours.keys(),
        theirs.keys()
    );
    let mut diff = BTreeMap::new();
    for (name, b) in ours {
        let (a, g) = (onebit::tiff(b), onebit::tiff(&theirs[name]));
        let (pa, pg) = (a.pixels(), g.pixels());
        assert_eq!(
            (pa.0, pa.1, pa.2),
            (pg.0, pg.1, pg.2),
            "{what} {name}: size"
        );
        for &tag in tags {
            assert_eq!(
                a.tags.get(&tag),
                g.tags.get(&tag),
                "{what} {name}: tag {tag}"
            );
        }
        let bad =
            pa.3.iter()
                .zip(&pg.3)
                .enumerate()
                .filter(|(_, (x, y))| x != y)
                .map(|(i, _)| i)
                .collect();
        diff.insert(name.clone(), bad);
    }
    diff
}

/// The 8-bit `tiffsep` plates equal gs's, yet the SpotA plate of gs `tiffsep1` is not the 45°
/// screen of its 8-bit plate (cause `TO MEASURE`). Measured: 25 of 80 000 pixels of
/// `o(SpotA).tif` differ, all where the 8-bit plate has one of six levels. The bound is that
/// measurement; the process plates of the same run stay exact.
///
const SPOT_800_MAX: usize = 25;
/// The ink levels of the 8-bit SpotA plate where the measured 800 ppi pixels differ: the file
/// samples 135, 165, 190, 195, 225, 235 of the measurement (Photometric 1, ink = 255 − sample).
const SPOT_800_LEVELS: [u8; 6] = [20, 30, 60, 65, 90, 120];

/// K2 at 800 ppi: the process plates exact, the SpotA plate within the bound of ruling (B).
fn spot_800_bound(diff: &BTreeMap<String, Vec<usize>>, plates8: &Rasters) {
    for (name, bad) in diff {
        if name != "o(SpotA).tif" {
            assert!(
                bad.is_empty(),
                "tiffsep1 -r800 {name}: {} pixels differ",
                bad.len()
            );
            continue;
        }
        let ink = &plates8[name].2;
        let mut levels = BTreeMap::<u8, usize>::new();
        for &i in bad {
            *levels.entry(ink[i]).or_default() += 1;
        }
        assert!(
            bad.len() <= SPOT_800_MAX && levels.keys().all(|l| SPOT_800_LEVELS.contains(l)),
            "tiffsep1 -r800 {name}: {} pixels differ (bound {SPOT_800_MAX} on levels \
             {SPOT_800_LEVELS:?}), by 8-bit level {levels:?}",
            bad.len()
        );
    }
}

fn gs_ready(test: &str) -> bool {
    if without_gs(test) {
        return false;
    }
    gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    true
}

/// K2: `tiffsep1` against gs at 72 (dither on every plate), 300 (four angles and the transfer)
/// and 800 ppi (45° on every plate, no transfer): for C, M, Y, K and SpotA the file names and
/// bits equal gs's, except the SpotA plate at 800 ppi within the bound of ruling (B)
/// (`spot_800_bound`); without `-sCompression` every plate is G4 (259 = 4) and no composite.
#[test]
fn k2_tiffsep1_equals_gs() {
    if !gs_ready("k2_tiffsep1_equals_gs") {
        return;
    }
    let d = dir("p5b-k2");
    for r in [72, 300, 800] {
        let input = format!("k2_{r}.pdf");
        std::fs::write(d.join(&input), k2_pdf(r)).expect("input");
        let res = format!("-r{r}");
        let args = [res.as_str(), "-sCompression=none"];
        let plates8 = pre_check(&d, "tiffsep", &args, &input);
        let ours = written(&bin(), &d, "tiffsep1", &args, &input);
        let theirs = written(Path::new(GS), &d, "tiffsep1", &args, &input);
        assert_eq!(ours.len(), 5, "{res}: {:?}", ours.keys());
        let what = format!("tiffsep1 {res}");
        if r == 800 {
            spot_800_bound(&tiff_diff(&ours, &theirs, &[262, 277], &what), &plates8);
        } else {
            same_tiffs(&ours, &theirs, &[262, 277], &what);
        }
    }
    let ours = written(&bin(), &d, "tiffsep1", &["-r72"], "k2_72.pdf");
    assert_eq!(ours.len(), 5, "{:?}", ours.keys());
    for (name, b) in &ours {
        assert!(name.contains('('), "{name}: a composite file");
        assert_eq!(onebit::tiff(b).tag(259), Some(4), "{name}: G4");
    }
}

/// K4, the CMYK rows: `tiffscaled4 -r144 -dDownScaleFactor=2` on a CMYK image (pre-check
/// `tiff32nc`), and `tiffsep1 -r289.4` on the band page (pre-check `tiffsep`), where the exact
/// r gives a 10 × 10 tile and ⌊r⌋ or round(r) an 8 × 8 one (decision 5).
#[test]
fn k4_cmyk_equals_gs() {
    if !gs_ready("k4_cmyk_equals_gs") {
        return;
    }
    let d = dir("p5b-k4c");
    std::fs::write(d.join("c48.pdf"), square_pdf(96, "/DeviceCMYK", 4)).expect("input");
    std::fs::write(d.join("bands.pdf"), bands_pdf()).expect("input");
    pre_check(&d, "tiff32nc", &["-r144", "-sCompression=none"], "c48.pdf");
    let args = ["-r144", "-dDownScaleFactor=2"];
    let ours = written(&bin(), &d, "tiffscaled4", &args, "c48.pdf");
    let theirs = written(Path::new(GS), &d, "tiffscaled4", &args, "c48.pdf");
    same_tiffs(&ours, &theirs, &[259, 262, 277], "tiffscaled4");
    let tiff = onebit::tiff(&ours["o.tif"]);
    assert_eq!(tiff.pixels().0, 48, "48 × 48");
    assert_eq!(
        (tiff.tag(259), tiff.tag(262), tiff.tag(277)),
        (Some(1), Some(5), Some(4))
    );
    assert!(tiff.tags.contains_key(&34675), "ICC tag");
    let args = ["-r289.4", "-sCompression=none"];
    pre_check(&d, "tiffsep", &args, "bands.pdf");
    let ours = written(&bin(), &d, "tiffsep1", &args, "bands.pdf");
    let theirs = written(Path::new(GS), &d, "tiffsep1", &args, "bands.pdf");
    same_tiffs(&ours, &theirs, &[], "tiffsep1 -r289.4");
}

/// K5, `tiffsep1`: `-dDownScaleFactor=2` at `-r144` writes full size (400 × 200 for 200 × 100
/// pt), as gs (`p5_dev`).
#[test]
fn k5_tiffsep1_full_size() {
    let d = dir("p5b-k5c");
    std::fs::write(
        d.join("p.pdf"),
        page(200, 100, "0 0 0 0.5 k 0 0 100 100 re f", ""),
    )
    .expect("input");
    let args = ["-r144", "-dDownScaleFactor=2", "-sCompression=none"];
    let ours = written(&bin(), &d, "tiffsep1", &args, "p.pdf");
    for (name, b) in &ours {
        let (w, h, _, _) = onebit::tiff(b).pixels();
        assert_eq!((w, h), (400, 200), "{name}");
    }
}

/// K4, the gray rows: `pbmraw -r300` (the dot screen, additive), `pngmono -r72` (inverted
/// polarity, `iCCP`), `pngmonod -r144 -dDownScaleFactor=2` and `tiffscaled -r144
/// -dDownScaleFactor=2 -dMinFeatureSize=2` (the diffusion with N as a sum; pre-check
/// `tiffgray -r144`).
#[test]
fn k4_gray_equals_gs() {
    if !gs_ready("k4_gray_equals_gs") {
        return;
    }
    let d = dir("p5b-k4g");
    for (name, n) in [("g48_72", 48), ("g48", 96), ("g48_300", 200)] {
        std::fs::write(
            d.join(format!("{name}.pdf")),
            square_pdf(n, "/DeviceGray", 1),
        )
        .expect("input");
    }
    let both = |device: &str, args: &[&str], input: &str| {
        (
            written(&bin(), &d, device, args, input),
            written(Path::new(GS), &d, device, args, input),
        )
    };
    let (ours, theirs) = both("pbmraw", &["-r300"], "g48_300.pdf");
    let (a, g) = (onebit::pbm(&ours["o.pbm"]), onebit::pbm(&theirs["o.pbm"]));
    assert_eq!(a.len(), 1, "one image");
    assert_eq!((a[0].0, a[0].1), (g[0].0, g[0].1), "pbmraw size");
    let bad = a[0].2.iter().zip(&g[0].2).filter(|(x, y)| x != y).count();
    assert_eq!(bad, 0, "pbmraw -r300: {bad} pixels differ");
    // The screen takes both axes.
    for r in ["-r72", "-r150x300"] {
        let (ours, theirs) = both("pngmono", &[r], "g48_72.pdf");
        let (a, g) = (onebit::png(&ours["o.png"]), onebit::png(&theirs["o.png"]));
        assert_eq!(
            (a.0, a.1, a.2, a.3),
            (g.0, g.1, g.2, g.3),
            "pngmono {r} IHDR"
        );
        assert!(a.4.iter().any(|c| c == "iCCP"), "pngmono iCCP: {:?}", a.4);
        let bad = a.5.iter().zip(&g.5).filter(|(x, y)| x != y).count();
        assert_eq!(bad, 0, "pngmono {r}: {bad} pixels differ");
    }
    pre_check(&d, "tiffgray", &["-r144", "-sCompression=none"], "g48.pdf");
    let (ours, theirs) = both("pngmonod", &["-r144", "-dDownScaleFactor=2"], "g48.pdf");
    let (a, g) = (onebit::png(&ours["o.png"]), onebit::png(&theirs["o.png"]));
    assert_eq!((a.0, a.1), (48, 48), "pngmonod size");
    assert_eq!((a.0, a.1, a.2, a.3), (g.0, g.1, g.2, g.3), "pngmonod IHDR");
    let phys = |f: &Files| png_chunk(&f["o.png"], b"pHYs").map(<[u8]>::to_vec);
    assert!(phys(&theirs).is_some(), "gs pngmonod pHYs");
    assert_eq!(phys(&ours), phys(&theirs), "pngmonod pHYs (r/N)");
    let bad = a.5.iter().zip(&g.5).filter(|(x, y)| x != y).count();
    assert_eq!(bad, 0, "pngmonod: {bad} pixels differ");
    let args = ["-r144", "-dDownScaleFactor=2", "-dMinFeatureSize=2"];
    let (ours, theirs) = both("tiffscaled", &args, "g48.pdf");
    same_tiffs(&ours, &theirs, &[259, 262, 282], "tiffscaled");
    let tiff = onebit::tiff(&ours["o.tif"]);
    let x = &tiff.tags[&282];
    assert_eq!((tiff.tag(259), tiff.tag(262)), (Some(1), Some(1)));
    assert_eq!(x[0], 72 * x[1], "XResolution 144 / 2");
    assert!(tiff.tags.contains_key(&34675), "ICC tag");
}

/// Two pages of 72 × 36 pt, one content stream.
fn two_pages() -> Vec<u8> {
    raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 5 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 5 0 R >>".to_vec(),
        stream_bytes("", b"0.3 g 0 0 50 36 re f"),
    ])
}

/// K5, the gray path: `pbmraw` pages without `%d` follow one another in one file; the print
/// proof goes through the halftone; `-dDownScaleFactor=2` writes full size; on the K4 page at
/// `-r72` `tiffscaled -dMinFeatureSize=3` gives the file of `=2`, which differs from no switch.
#[test]
fn k5_gray_path() {
    let d = dir("p5b-k5g");
    std::fs::write(d.join("two.pdf"), two_pages()).expect("input");
    std::fs::write(
        d.join("p.pdf"),
        page(200, 100, "0.5 g 0 0 100 100 re f", ""),
    )
    .expect("input");
    std::fs::write(d.join("g48_72.pdf"), square_pdf(48, "/DeviceGray", 1)).expect("input");
    let images = onebit::pbm(&written(&bin(), &d, "pbmraw", &[], "two.pdf")["o.pbm"]);
    let sizes: Vec<_> = images.iter().map(|i| (i.0, i.1)).collect();
    assert_eq!(sizes, [(72, 36), (72, 36)], "two P4 images in one file");
    let proof = onebit::pbm(&written(&bin(), &d, "pbmraw", &["-difPDFProof"], "p.pdf")["o.pbm"]);
    assert_eq!(
        (proof.len(), proof[0].0, proof[0].1),
        (1, 200, 100),
        "proof P4"
    );
    let full = written(
        &bin(),
        &d,
        "pbmraw",
        &["-r144", "-dDownScaleFactor=2"],
        "p.pdf",
    );
    let full = onebit::pbm(&full["o.pbm"]);
    assert_eq!((full[0].0, full[0].1), (400, 200), "pbmraw full size");
    let file =
        |args: &[&str]| written(&bin(), &d, "tiffscaled", args, "g48_72.pdf")["o.tif"].clone();
    let two = file(&["-r72", "-dMinFeatureSize=2"]);
    assert_eq!(file(&["-r72", "-dMinFeatureSize=3"]), two, "M = 3 as M = 2");
    assert_ne!(file(&["-r72"]), two, "M = 2 changes this page");
}

/// One 16 × 16 dither tile (a 16 × 16 pt page at `-r72` on `pngmono`, 1 = white).
///
///
///
///
///
///
#[test]
fn k6_screen_takes_16_bits() {
    let d = dir("s1136-k6");
    let one = |content: &str, resources: &str| page(16, 16, content, resources);
    // (g) the cell of a coloured tiling pattern (object 6) fills the page.
    let tiling = raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Resources 5 0 R /Contents 4 0 R >>"
            .to_vec(),
        stream_bytes("", b"/Pattern cs /P0 scn 0 0 16 16 re f"),
        b"<< /Pattern << /P0 6 0 R >> >>".to_vec(),
        stream_bytes(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 16 16] \
             /XStep 16 /YStep 16 /Resources << >>",
            b"0.5 g 0 0 16 16 re f",
        ),
    ]);
    let pages = [
        // (a) a solid fill: the 16-bit level.
        ("a", one("0.5 g 0 0 16 16 re f", ""), 128),
        // (b) the same on a page the render composes for gs: its 8-bit composite.
        (
            "b",
            one(
                "/A gs 0.5 g 0 0 16 16 re f",
                "/ExtGState << /A << /Type /ExtGState /BM /Multiply >> >>",
            ),
            127,
        ),
        // (c) an 8-bit image, sample 255 by `/Decode [0 0.5]`: its 8-bit sample.
        (
            "c",
            one(
                "q 16 0 0 16 0 0 cm BI /W 1 /H 1 /CS /DeviceGray /BPC 8 /Decode [0 0.5] /F /AHx ID ff> EI Q",
                "",
            ),
            127,
        ),
        // (d) an axial shading of 0.5: the 16-bit level.
        (
            "d",
            one(
                "/S0 sh",
                "/Shading << /S0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 16 0] \
                 /Function << /FunctionType 2 /Domain [0 1] /C0 [0.5] /C1 [0.5] /N 1 >> \
                 /Extend [true true] >> >>",
            ),
            128,
        ),
        // (e) a 16-bit image, sample 0x8000: the 16-bit level.
        (
            "e",
            one(
                "q 16 0 0 16 0 0 cm BI /W 1 /H 1 /CS /DeviceGray /BPC 16 /F /AHx ID 8000> EI Q",
                "",
            ),
            128,
        ),
        // (f) a 4-bit image, sample 0 by `/Decode [0.5 1]`: the 16-bit level.
        (
            "f",
            one(
                "q 16 0 0 16 0 0 cm BI /W 1 /H 1 /CS /DeviceGray /BPC 4 /Decode [0.5 1] /F /AHx ID 00> EI Q",
                "",
            ),
            128,
        ),
        // (g) a coloured tiling cell of 0.5: the 16-bit level.
        ("g", tiling, 128),
    ];
    for (name, pdf, white) in pages {
        let input = format!("{name}.pdf");
        std::fs::write(d.join(&input), pdf).expect("input");
        let png = onebit::png(&written(&bin(), &d, "pngmono", &["-r72"], &input)["o.png"]);
        assert_eq!((png.0, png.1), (16, 16), "({name}) one tile");
        let count = png.5.iter().filter(|&&bit| bit == 1).count();
        assert_eq!(count, white, "({name}) white pixels");
    }
}

/// One 16 × 16 dither tile of the Black plate of `tiffsep1` (a 16 × 16 pt page at `-r72`), its
/// ink pixels by the level k of `k6`: a `0.5` K fill by its 16-bit plate value (n = 16380, k =
/// 128); the same on a page the render composes for gs by its 8-bit plate sample 127
/// (`tiffsep`; n = 16316, k = 127). Catches `tiffsep1` screening 8-bit plates and the 16-bit
/// arm on a composed page.
#[test]
fn k8_sep1_screen_takes_16_bits() {
    let d = dir("s1154-k8");
    let pages = [
        ("a", "0 0 0 0.5 k 0 0 16 16 re f", "", 128),
        (
            "b",
            "/A gs 0 0 0 0.5 k 0 0 16 16 re f",
            "/ExtGState << /A << /Type /ExtGState /BM /Multiply >> >>",
            127,
        ),
    ];
    for (name, content, resources, ink) in pages {
        let input = format!("{name}.pdf");
        std::fs::write(d.join(&input), page(16, 16, content, resources)).expect("input");
        let files = written(
            &bin(),
            &d,
            "tiffsep1",
            &["-r72", "-sCompression=none"],
            &input,
        );
        let black = files
            .iter()
            .find(|(file, _)| file.contains("Black"))
            .unwrap_or_else(|| panic!("({name}) no Black plate in {:?}", files.keys()));
        let tiff = onebit::tiff(black.1);
        let (w, h, _, pixels) = tiff.pixels();
        assert_eq!((w, h), (16, 16), "({name}) one tile");
        // TIFF 6.0 section 3: PhotometricInterpretation 1, BlackIsZero — 0 is ink.
        assert_eq!(tiff.tag(262), Some(1), "({name}) photometric");
        let count = pixels.iter().filter(|&&bit| bit == 0).count();
        assert_eq!(count, ink, "({name}) ink pixels");
    }
}

/// The screen input of an 8-bit image by its space, 16 × 16 pt pages at `-r72`, one image over
/// the page, each against its twin of the other candidate. (a) `pngmono`: a DeviceGray image,
/// sample 0, `/Decode [c 1]` with c·255 = 100.7, gives the white pixels of the plain image of
/// ⌊f·255⌋ = 100 (rule B; the number f would round to 101). (b) `pngmono`: a Separation image of
/// sample s = 100 gives those of the fill of s/255 in that Separation (rule C, `Solid`). (c)
/// `tiffsep1 -sCompression=none`: a plain DeviceRGB image of (75, 100, 50) gives the ink pixels,
/// per plate, of the fill of its colour (rule C, `Solid`). The values of (b) and (c) are ones
/// where the 8-bit sample (`Eight`) gives other counts on this tile (218 against 219; 171, 85,
/// 222, 99 against 171, 86, 222, 100). (d) `pngmono`: a DeviceRGB image, samples 128, `/Decode
/// [0.1 0.9 …]`, gives the white pixels of the plain image of ⌊f·255⌋ = 127 (rule B on the screen
/// input of `Process::Gray`).
///
///
///
#[test]
fn k9_image_screen_by_space() {
    let d = dir("s1166-k9");
    let one = |body: &str| format!("q 16 0 0 16 0 0 cm BI /W 1 /H 1 {body} EI Q");
    // The 1 bits of the `pngmono` page (white), or the 0 bits per `tiffsep1` plate (ink).
    let counts = |name: &str, device: &str, content: &str, resources: &str| -> Vec<usize> {
        let input = format!("{name}.pdf");
        std::fs::write(d.join(&input), page(16, 16, content, resources)).expect("input");
        if device == "pngmono" {
            let png = onebit::png(&written(&bin(), &d, "pngmono", &["-r72"], &input)["o.png"]);
            assert_eq!((png.0, png.1), (16, 16), "({name}) one tile");
            return vec![png.5.iter().filter(|&&bit| bit == 1).count()];
        }
        let files = written(
            &bin(),
            &d,
            "tiffsep1",
            &["-r72", "-sCompression=none"],
            &input,
        );
        ["Cyan", "Magenta", "Yellow", "Black"]
            .iter()
            .map(|plate| {
                let file = files
                    .iter()
                    .find(|(file, _)| file.contains(plate))
                    .unwrap_or_else(|| panic!("({name}) no {plate} plate in {:?}", files.keys()));
                let (w, h, _, pixels) = onebit::tiff(file.1).pixels();
                assert_eq!((w, h), (16, 16), "({name}) one tile");
                pixels.iter().filter(|&&bit| bit == 0).count()
            })
            .collect()
    };
    let cases = [
        (
            "a",
            "pngmono",
            one("/CS /DeviceGray /BPC 8 /Decode [0.394902 1] /F /AHx ID 00>"),
            one("/CS /DeviceGray /BPC 8 /F /AHx ID 64>"),
            "",
        ),
        (
            "b",
            "pngmono",
            format!("/CS0 cs {}", one("/CS /CS0 /BPC 8 /F /AHx ID 64>")),
            format!("/CS0 cs {:.9} scn 0 0 16 16 re f", 100.0 / 255.0),
            SPOT,
        ),
        (
            "c",
            "tiffsep1",
            one("/CS /DeviceRGB /BPC 8 /F /AHx ID 4b6432>"),
            format!(
                "{:.9} {:.9} {:.9} rg 0 0 16 16 re f",
                75.0 / 255.0,
                100.0 / 255.0,
                50.0 / 255.0
            ),
            "",
        ),
        (
            "d",
            "pngmono",
            one("/CS /DeviceRGB /BPC 8 /Decode [0.1 0.9 0.1 0.9 0.1 0.9] /F /AHx ID 808080>"),
            one("/CS /DeviceRGB /BPC 8 /F /AHx ID 7f7f7f>"),
            "",
        ),
    ];
    for (name, device, case, twin, resources) in cases {
        let ours = counts(name, device, &case, resources);
        let other = counts(&format!("{name}_t"), device, &twin, resources);
        assert_eq!(ours, other, "({name}) {device}: the image against its twin");
    }
}

/// A DeviceGray fill whose K by the standard and by the gs curve differ at 16 bits (the note on
/// `tiff64nc`) and agree at 8 (none on `tiffsep`) gives no `GRAY_BY_STANDARD` note on `tiffsep1`.
/// Catches the sub-counts taken at the render depth.
///
///
#[test]
fn k8_sep1_notes_at_8_bits() {
    let d = dir("s1154-k8-notes");
    // The stripe i = 5 of `s1154_kind`: the 16-bit value v = round((i + 0.37) / 60 · 65535),
    // the fill component (v + 0.5) / 65535.
    let v = ((5.0 + 0.37) / 60.0 * 65535.0_f64).round();
    let content = format!("{:.9} g 0 0 16 16 re f", (v + 0.5) / 65535.0);
    std::fs::write(d.join("g.pdf"), page(16, 16, &content, "")).expect("input");
    let note = |device: &str| {
        let (code, err, files) = run(
            &bin(),
            &d,
            device,
            device,
            &["-r72", "-sCompression=none"],
            ("g.pdf", "o.tif"),
        );
        assert_eq!(code, Some(0), "{device}: {err}");
        assert!(!files.is_empty(), "{device}: no file");
        err.contains(ifpdf_render::GRAY_BY_STANDARD)
    };
    assert!(note("tiff64nc"), "the fill differs at 16 bits");
    assert!(!note("tiffsep"), "the fill agrees at 8 bits");
    assert!(!note("tiffsep1"), "tiffsep1 counts at 8 bits");
}

/// One page of `w` × `h` pt with `content`, the resource dictionary body `resources` and the
/// objects `extra` from number 6 on.
fn page_with(w: u32, h: u32, content: &str, resources: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources 5 0 R /Contents 4 0 R >>"
        )
        .into_bytes(),
        stream_bytes("", content.as_bytes()),
        format!("<< {resources} >>").into_bytes(),
    ];
    objects.extend_from_slice(extra);
    raw(&objects)
}

/// The decoded pixels of every `tiffsep1` plate of a run, by plate name (0 = ink).
fn plates1(files: &Files) -> BTreeMap<String, (u32, u32, Vec<u8>)> {
    ["Cyan", "Magenta", "Yellow", "Black"]
        .iter()
        .map(|plate| {
            let file = files
                .iter()
                .find(|(file, _)| file.contains(plate))
                .unwrap_or_else(|| panic!("no {plate} plate in {:?}", files.keys()));
            let (w, h, _, pixels) = onebit::tiff(file.1).pixels();
            (plate.to_string(), (w, h, pixels))
        })
        .collect()
}

/// The ink pixels of each process plate (C, M, Y, K) in the columns `x < columns`.
fn ink(plates: &BTreeMap<String, (u32, u32, Vec<u8>)>, columns: u32) -> Vec<usize> {
    ["Cyan", "Magenta", "Yellow", "Black"]
        .iter()
        .map(|plate| {
            let (w, _, pixels) = &plates[*plate];
            pixels
                .iter()
                .enumerate()
                .filter(|&(i, &bit)| bit == 0 && (i as u32 % w) < columns)
                .count()
        })
        .collect()
}

/// Paint inside a coloured tiling cell is screened at the device-space phase (ISO 32000-2
/// 10.6.1: "All halftones are defined in device space"; 10.6.4). Catches a cell screened at its
/// own raster origin, as gs does (2, 060 and 300 px off on these pages).
///
///
///
#[test]
fn k10_cell_page_phase() {
    let d = dir("s1166-k10");
    let cell = |size: &str, color: &str| {
        stream_bytes(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {size} {size}] \
                 /XStep {size} /YStep {size} /Resources << >>"
            ),
            format!("{color} 0 0 {size} {size} re f").as_bytes(),
        )
    };
    let cases = [
        ("c_g10", "pngmono", "10", "0.3 g"),
        ("c_c8", "tiffsep1", "8", "0.3 0.5 0.7 0.2 k"),
    ];
    for (name, device, size, color) in cases {
        let tiled = page_with(
            160,
            160,
            "/Pattern cs /P1 scn 0 0 160 160 re f",
            "/Pattern << /P1 6 0 R >>",
            &[cell(size, color)],
        );
        let fill = page(160, 160, &format!("{color} 0 0 160 160 re f"), "");
        let mut pixels = Vec::new();
        for (input, bytes) in [
            (format!("{name}.pdf"), tiled),
            (format!("{name}_t.pdf"), fill),
        ] {
            std::fs::write(d.join(&input), bytes).expect("input");
            let args: &[&str] = if device == "pngmono" {
                &["-r72"]
            } else {
                &["-r72", "-sCompression=none"]
            };
            let files = written(&bin(), &d, device, args, &input);
            pixels.push(if device == "pngmono" {
                let png = onebit::png(&files["o.png"]);
                BTreeMap::from([("Gray".to_string(), (png.0, png.1, png.5))])
            } else {
                plates1(&files)
            });
        }
        assert_eq!(
            pixels[0], pixels[1],
            "{name} {device}: the cell against its fill"
        );
    }
}

/// The reference profile keys of `crates/ifpdf-color/profiles/gsref.txt` (the measure tool's
/// `profiles: "ref"`): without them the engine converts by its own default profiles.
fn ref_keys() -> Vec<String> {
    common::slots::profile_keys()
}

/// `tiffsep1 -sCompression=none` with the reference profiles, one 1 × 1 image over a 16 × 16 pt
/// page, ink pixels per plate C, M, Y, K. The counts are gs's. (a) 72 ppi, DeviceGray 127 (K
/// byte 128): 129 by the 8-bit plate screen (C − k(B(127)) with C = 256), where the fill rule
/// gives 128. (b) 72 ppi, `Indexed` DeviceRGB of the entry (0, 255, 0): the palette bytes
/// round(u′/257) (`cv >> 8` gives 140, 239). (c) 300 ppi, `Indexed` DeviceCMYK of the `i_c`
/// entry (172, 4, 92, 180): Cyan byte 172, where the 8-bit plate screen and the fill rule differ
/// on C. (d) 72 ppi, the image of (a) with a colour-key `/Mask [0 0]`, and beside a 1 × 16 pt
/// Separation fill (a spot plate on the page): both off the 8-bit path, K 128 in the image area.
/// Catches the fill rule kept for gated bytes, the palette byte kept at `cv >> 8`, the transfer
/// in the plate direction for codes, and the gate dropped.
///
///
///
///
///
#[test]
fn k11_sep1_eight_bit_screen() {
    let d = dir("s1166-k11");
    let one = |body: &str| format!("q 16 0 0 16 0 0 cm BI /W 1 /H 1 {body} EI Q");
    let gray = one("/CS /G /BPC 8 /F /AHx ID 7f>");
    let spot = "/ColorSpace << /CS0 [/Separation /SpotA /DeviceCMYK << /FunctionType 2 \
                /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>] >>";
    let cases = [
        ("a", 72, 16, gray.clone(), "", vec![0, 0, 0, 129]),
        (
            "b",
            72,
            16,
            one("/CS [/I /RGB 0 <00ff00>] /BPC 8 /F /AHx ID 00>"),
            "",
            vec![139, 0, 238, 0],
        ),
        (
            "c",
            300,
            16,
            one("/CS [/I /CMYK 0 <ac045cb4>] /BPC 8 /F /AHx ID 00>"),
            "",
            vec![2759, 0, 1262, 2811],
        ),
        (
            "dm",
            72,
            16,
            one("/CS /G /BPC 8 /Mask [0 0] /F /AHx ID 7f>"),
            "",
            vec![0, 0, 0, 128],
        ),
        (
            "ds",
            72,
            17,
            format!("{gray} /CS0 cs 1 scn 16 0 1 16 re f"),
            spot,
            vec![0, 0, 0, 128],
        ),
        (
            "dt",
            72,
            16,
            format!("/GS0 gs {gray}"),
            "/ExtGState << /GS0 << /TR << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> \
             >> >>",
            vec![0, 0, 0, 128],
        ),
    ];
    let keys = ref_keys();
    for (name, r, w, content, resources, want) in cases {
        let input = format!("{name}.pdf");
        std::fs::write(d.join(&input), page(w, 16, &content, resources)).expect("input");
        let res = format!("-r{r}");
        let mut args = vec![res.as_str(), "-sCompression=none"];
        args.extend(keys.iter().map(String::as_str));
        let plates = plates1(&written(&bin(), &d, "tiffsep1", &args, &input));
        let columns = (16 * r as u32).div_ceil(72);
        assert_eq!(ink(&plates, columns), want, "({name}) ink per plate");
    }
    // (dr): the unit square scaled to 100 pt, rotated by 30° about the page centre (32, 32):
    // its inscribed circle (radius 50) holds the page corners (32·√2 ≈ 45.3 from the centre).
    let (cos, sin) = (100.0 * 0.866_025_404_f64, 100.0 * 0.5);
    let (e, f) = (32.0 - 0.5 * (cos - sin), 32.0 - 0.5 * (sin + cos));
    let rotated = |mask: &str| {
        format!(
            "q {cos:.6} {sin:.6} {:.6} {cos:.6} {e:.6} {f:.6} cm BI /W 1 /H 1 /CS /G /BPC 8 {mask}\
             /F /AHx ID 7f> EI Q",
            -sin
        )
    };
    let mut args = vec!["-r72", "-sCompression=none"];
    args.extend(keys.iter().map(String::as_str));
    let mut sides = Vec::new();
    for (name, mask) in [("dr", ""), ("dr_m", "/Mask [0 0] ")] {
        let input = format!("{name}.pdf");
        std::fs::write(d.join(&input), page(64, 64, &rotated(mask), "")).expect("input");
        sides.push(plates1(&written(&bin(), &d, "tiffsep1", &args, &input)));
    }
    assert_eq!(
        sides[0], sides[1],
        "(dr) the rotated image as the masked one"
    );
}

/// `tiffsep1 -r72 -sCompression=none` with `-sDeviceLinkProfile=link_swap.icc` and the reference
/// profiles, 16 × 16 pt pages. (a) A DeviceCMYK fill C = (w + 0.5)/65535, w = 33032, whose plate
/// value path_k(w) is its own screen input (`quant::screen_w`): the linked plates equal the
/// plates without the link of the fill of the 16-bit link outputs o of `psdcmyk16` with the
/// link, (o + 0.5)/65535 per component (the plate screens o at its level). With 8-bit rows under
/// the link the Magenta plate has 130 ink pixels, not 129. (b) The DeviceGray 8-bit image of
/// 127: K 129, gs's count (`s1166_p2u_summary.tsv`, `u2a` on `s1l`), the 8-bit link of its byte
/// (§2.1 item 4). Catches 8-bit rows kept under the link and codes sent through the 16-bit link
/// as values.
#[test]
fn k12_sep1_link_16_bits() {
    let d = dir("s1166-k12");
    let link = format!(
        "-sDeviceLinkProfile={}",
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-separate/tests/data/link_swap.icc")
            .display()
    );
    let keys = ref_keys();
    let sep1 = |name: &str, content: &str, linked: bool| {
        let input = format!("{name}.pdf");
        std::fs::write(d.join(&input), page(16, 16, content, "")).expect("input");
        let mut args = vec!["-r72", "-sCompression=none"];
        args.extend(keys.iter().map(String::as_str));
        if linked {
            args.push(link.as_str());
        }
        plates1(&written(&bin(), &d, "tiffsep1", &args, &input))
    };
    // (a)
    let w = 33032u16;
    let cv = ifpdf_color::quant::path_k(w);
    assert_eq!(
        cv,
        ifpdf_color::quant::screen_w(cv),
        "(a) the screen input is the plate value"
    );
    let fill = format!(
        "{:.9} 0 0 0 k 0 0 16 16 re f",
        (f64::from(w) + 0.5) / 65535.0
    );
    std::fs::write(d.join("a16.pdf"), page(16, 16, &fill, "")).expect("input");
    let mut args = vec!["-r72"];
    args.extend(keys.iter().map(String::as_str));
    args.push(link.as_str());
    let psd = &written(&bin(), &d, "psdcmyk16", &args, "a16.pdf")["o.tif"];
    // Adobe Photoshop File Formats: header 26 bytes, three sections of a 4-byte length, the
    // compression (0, raw), then the channel planes, 16-bit big-endian, 255 − ink scaled.
    let mut at = 26;
    for _ in 0..3 {
        let len = u32::from_be_bytes([psd[at], psd[at + 1], psd[at + 2], psd[at + 3]]);
        at += 4 + len as usize;
    }
    assert_eq!(&psd[at..at + 2], [0, 0], "(a) raw image data");
    at += 2;
    let plane = 16 * 16 * 2;
    let center = (8 * 16 + 8) * 2;
    let o: Vec<u16> = (0..4)
        .map(|k| {
            let i = at + k * plane + center;
            65535 - u16::from_be_bytes([psd[i], psd[i + 1]])
        })
        .collect();
    let numbers: Vec<String> = o
        .iter()
        .map(|&o| format!("{:.9}", (f64::from(o) + 0.5) / 65535.0))
        .collect();
    let twin = format!("{} k 0 0 16 16 re f", numbers.join(" "));
    assert_eq!(
        sep1("a", &fill, true),
        sep1("a_t", &twin, false),
        "(a) the link of the screen input at 16 bits, o = {o:?}"
    );
    // (b)
    let gray = "q 16 0 0 16 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 7f> EI Q";
    assert_eq!(
        ink(&sep1("b", gray, true), 16),
        [0, 0, 0, 129],
        "(b) ink per plate"
    );
}
