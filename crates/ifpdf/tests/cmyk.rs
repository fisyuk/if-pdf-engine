//! P3: `tiffsep`, `tiff32nc`, `pamcmyk32`, `inkcov`, `ink_cov`.
mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{bin, call, dir};
use ifpdf::gs::raster::{coverage, ink_record, plate_name};
use ifpdf_host::MemorySink;
use ifpdf_separate::{CompositeFormat, Compression, Options, Separate};

const GS: &str = gsref::manifest::DEFAULT_GS;

/// The check against gs is only on macOS (the `gsref` keg), as for the other stands.
fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: the check against gs is skipped — gs only on macOS");
    }
    skip
}

/// The composite of gs: a spot ink through its alternate colour, also under overprint. Without the
/// key page 2 of `sp.pdf` is drawn as in print (`spot_overprint.rs`).
const ALTERNATE: &str = "-difPDFProof=false";

/// Two pages of 72 × 36 pt (synthetic `sp.pdf` of measurement P3): page 1 — K over the whole page
/// and C 30 × 10 pt; page 2 — C over the whole page, then Gold 1 (`C1 [0 0.2 0.8 0.1]`) 24 × 24 pt
/// with `/OP true` (under it C is knocked out, by the standard and in gs: the alternate CMYK, all
/// components).
fn spot_pdf() -> Vec<u8> {
    let contents = [
        "0 0 0 1 k 0 0 72 36 re f 1 0 0 0 k 10 10 30 10 re f",
        "1 0 0 0 k 0 0 72 36 re f /GS0 gs /CS0 cs 1 scn 0 0 24 24 re f",
    ];
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
    ];
    for i in 0..2 {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Resources << /ColorSpace \
             << /CS0 7 0 R >> /ExtGState << /GS0 << /OP true /op true >> >> >> /Contents {} 0 R >>",
            5 + i
        ));
    }
    for c in contents {
        objs.push(format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len()));
    }
    objs.push(
        "[/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [0 0.2 0.8 0.1] /N 1 >>]"
            .to_owned(),
    );
    common::raw_pdf(&objs)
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
        .filter(|(n, _)| n != "sp.pdf")
        .collect()
}

fn run(d: &Path, args: &[&str]) -> std::process::Output {
    call(&bin(), args, d)
}

/// PAM samples: (width, height, data) of every image in a row.
fn pams(mut b: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let end = b.windows(7).position(|w| w == b"ENDHDR\n").expect("ENDHDR") + 7;
        let head = String::from_utf8(b[..end].to_vec()).expect("header");
        let field = |k: &str| -> usize {
            head.lines()
                .find_map(|l| l.strip_prefix(k))
                .expect("field")
                .trim()
                .parse()
                .expect("number")
        };
        let size = field("WIDTH ") * field("HEIGHT ") * 4;
        let head: String = head
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| format!("{l}\n"))
            .collect();
        out.push((head, b[end..end + size].to_vec()));
        b = &b[end + size..];
    }
    out
}

/// The ink record and the plate name by the gs rule (R4; the name table).
#[test]
fn names_by_gs_rule() {
    assert_eq!(ink_record(b"Cyan"), "Cyan");
    assert_eq!(ink_record(b"%"), "%25");
    assert_eq!(ink_record(b":"), "%3A");
    assert_eq!(ink_record(b"\\"), "%5C");
    assert_eq!(ink_record(b"("), "(");
    assert_eq!(ink_record(b")"), ")");
    assert_eq!(ink_record(b"PANTONE 185 C"), "PANTONE 185 C");
    assert_eq!(ink_record(b"a/b"), "a%2Fb");
    assert_eq!(ink_record("Ж".as_bytes()), "%D0%96");
    assert_eq!(plate_name("out1.TIF", "Cyan"), "out1(Cyan).tif");
    assert_eq!(plate_name("o1.Tiff", "Cyan"), "o1(Cyan).tiff");
    assert_eq!(plate_name("out1", "Cyan"), "out1(Cyan).tif");
    assert_eq!(plate_name("o001.tif", "Gold"), "o001(Gold).tif");
}

/// K2: names and number of `tiffsep` files — §1, §2 E (`out%d`, `.TIF`, `%03d`); two inputs —
/// the number runs through; an input key after an input.
#[test]
fn k2_tiffsep_names() {
    let d = dir("k2_names");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("input");
    let cases: [(&[&str], &[&str]); 3] = [
        (
            &["-q", "-sDEVICE=tiffsep", "-r72", "-o", "out%d", "sp.pdf"],
            &[
                "out1",
                "out1(Black).tif",
                "out1(Cyan).tif",
                "out1(Magenta).tif",
                "out1(Yellow).tif",
                "out2",
                "out2(Black).tif",
                "out2(Cyan).tif",
                "out2(Gold).tif",
                "out2(Magenta).tif",
                "out2(Yellow).tif",
            ],
        ),
        (
            &[
                "-q",
                "-sDEVICE=tiffsep",
                "-o",
                "o%03d.TIF",
                "-dLastPage=1",
                "sp.pdf",
            ],
            &[
                "o001(Black).tif",
                "o001(Cyan).tif",
                "o001(Magenta).tif",
                "o001(Yellow).tif",
                "o001.TIF",
            ],
        ),
        (
            &[
                "-q",
                "-sDEVICE=tiffsep",
                "-o",
                "s%d.tif",
                "-dFirstPage=2",
                "sp.pdf",
                "-dFirstPage=1",
                "-dLastPage=1",
                "sp.pdf",
            ],
            &[
                "s1(Black).tif",
                "s1(Cyan).tif",
                "s1(Gold).tif",
                "s1(Magenta).tif",
                "s1(Yellow).tif",
                "s1.tif",
                "s2(Black).tif",
                "s2(Cyan).tif",
                "s2(Magenta).tif",
                "s2(Yellow).tif",
                "s2.tif",
            ],
        ),
    ];
    for (args, want) in cases {
        let d = dir("k2_names_case");
        std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("input");
        let out = run(&d, args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let got: Vec<String> = files(&d).into_keys().collect();
        assert_eq!(got, want, "{args:?}");
    }
}

/// K3: the `tiffsep` plates and composite from the CLI are byte-equal to the `separate` files of
/// the same page and ppi; the `tiff32nc` composite equals the `separate` composite with the same
/// `unavailable` (all spot inks of the page), without compression and with an ICC tag; the
/// `pamcmyk32` data are a strip of the same composite (an uncompressed TIFF: one strip right after
/// the 8-byte header).
#[test]
fn k3_equals_separate() {
    let d = dir("k3");
    let pdf = spot_pdf();
    std::fs::write(d.join("sp.pdf"), &pdf).expect("input");
    let out = run(
        &d,
        &["-q", "-sDEVICE=tiffsep", "-r72", "-o", "t%d.tif", "sp.pdf"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ours = files(&d);
    let doc = common::open(&pdf);
    for page in 1..=2u32 {
        let sink = MemorySink::new();
        let options = Options {
            pages: Some(vec![page]),
            ppi: 72,
            ..Options::default()
        };
        let done = Separate::default()
            .run(&doc, &options, &sink, ifpdf_host::Resources::default())
            .expect("separate");
        let data = &done.data.pages[0];
        for plate in &data.plates {
            let name = plate_name(&format!("t{page}.tif"), &ink_record(plate.ink.as_bytes()));
            assert_eq!(sink.take(&plate.file).as_ref(), ours.get(&name), "{name}");
        }
        let composite = data.composite.as_ref().expect("composite");
        assert_eq!(
            sink.take(composite).as_ref(),
            ours.get(&format!("t{page}.tif"))
        );
    }

    let d = dir("k3_composite");
    std::fs::write(d.join("sp.pdf"), &pdf).expect("input");
    let out = run(
        &d,
        &[
            "-q",
            "-sDEVICE=tiff32nc",
            ALTERNATE,
            "-r72",
            "-o",
            "c%d.tif",
            "sp.pdf",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pam = run(
        &d,
        &[
            "-q",
            "-sDEVICE=pamcmyk32",
            ALTERNATE,
            "-r72",
            "-o",
            "-",
            "sp.pdf",
        ],
    );
    assert!(pam.status.success());
    let pam = pams(&pam.stdout);
    assert_eq!(pam.len(), 2, "without %d — images in a row");
    let ours = files(&d);
    let spots: [&[&[u8]]; 2] = [&[], &[b"Gold"]];
    for page in 1..=2u32 {
        let sink = MemorySink::new();
        let options = Options {
            pages: Some(vec![page]),
            ppi: 72,
            plates: false,
            compression: Compression::None,
            composite_format: CompositeFormat::Tiff,
            icc: true,
            unavailable: spots[page as usize - 1]
                .iter()
                .map(|s| s.to_vec())
                .collect(),
            ..Options::default()
        };
        let done = Separate::default()
            .run(&doc, &options, &sink, ifpdf_host::Resources::default())
            .expect("separate");
        assert!(done.data.pages[0].plates.is_empty());
        let want = sink.take(done.data.pages[0].composite.as_ref().expect("composite"));
        let got = ours.get(&format!("c{page}.tif")).expect("tiff32nc");
        assert_eq!(Some(got), want.as_ref(), "page {page}");
        let strip = &got[8..8 + 72 * 36 * 4];
        assert_eq!(pam[page as usize - 1].1, strip, "PAM page {page}");
        assert_eq!(
            pam[page as usize - 1].0,
            "P7\nWIDTH 72\nHEIGHT 36\nDEPTH 4\nMAXVAL 255\nTUPLTYPE CMYK\nENDHDR\n"
        );
    }
    // A spot ink via the alternate (R3; §2 F: gs — (0, 51, 204, 25)); under `/OP` C is knocked out,
    // as in gs (measurement P3). With an empty `unavailable` C would stay on the Cyan plate.
    let px = |x: usize, y: usize| pam[1].1[(y * 72 + x) * 4..(y * 72 + x) * 4 + 4].to_vec();
    assert_eq!(px(5, 30), [0, 51, 204, 25]);
    assert_eq!(px(40, 10), [255, 0, 0, 0]);
}

/// K4, gate 1: the `inkcov`/`ink_cov` number is the formula on our composite; the line format —
/// measurement P3 (`%8.5f` separated by spaces, ` CMYK OK`). Gate 2 — gs on the same synthetics
/// (edges on the pixel grid at 72 ppi, at 75 ppi — the half-up rule). At 75 ppi the page is 37.5
/// pixels high: the row it covers by half at its top is painted (ISO 32000-2 §10.7.4), and gs
/// leaves it white. So there the gs number is that of our composite with a white top row.
///
#[test]
fn k4_coverage() {
    let d = dir("k4");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("input");
    for (dev, r) in [
        ("inkcov", None),
        ("ink_cov", None),
        ("inkcov", Some("-r72")),
        ("ink_cov", Some("-r72")),
    ] {
        let mut args = vec!["-q", "-sDEVICE=pamcmyk32", ALTERNATE, "-o", "-", "sp.pdf"];
        let mut cov = vec!["-q", "-sDEVICE", ALTERNATE, "-o", "-", "sp.pdf"];
        let device = format!("-sDEVICE={dev}");
        cov[1] = &device;
        let r75 = r.unwrap_or("-r75");
        args.insert(1, r75);
        if let Some(r) = r {
            cov.insert(1, r);
        }
        let pam = run(&d, &args);
        let line = run(&d, &cov);
        assert!(
            line.status.success(),
            "{}",
            String::from_utf8_lossy(&line.stderr)
        );
        let pages = pams(&pam.stdout);
        let lines = |white: usize| -> String {
            pages
                .iter()
                .map(|(h, data)| {
                    let mut b = h.clone().into_bytes();
                    b.resize(b.len() + white, 0);
                    b.extend_from_slice(&data[white..]);
                    coverage(&b, dev == "ink_cov").expect("coverage")
                })
                .collect()
        };
        assert_eq!(
            String::from_utf8_lossy(&line.stdout),
            lines(0),
            "{dev} {r:?}"
        );
        let by_gs = if r.is_none() {
            // 72 pt are 75 pixels of four inks.
            let row = 75 * 4;
            for (_, data) in &pages {
                assert_eq!(data.len(), row * 38);
                assert!(data[..row].chunks(4).all(|px| px != [0; 4]), "the top row");
            }
            lines(row)
        } else {
            lines(0)
        };
        // Gate 2 on CI — by the recorded gs 10.08.0 lines (measurement P3; in the table of part 1
        // page 2 wrongly has C = 0).
        let recorded = match (dev, r) {
            ("inkcov", None) => Some(
                " 0.12351  0.00000  0.00000  0.85018 CMYK OK\n \
                 0.75439  0.21930  0.21930  0.21930 CMYK OK\n",
            ),
            ("ink_cov", Some("-r72")) => Some(
                "11.57407  0.00000  0.00000 88.42593 CMYK OK\n\
                77.77778  4.44444 17.77778  2.17865 CMYK OK\n",
            ),
            _ => None,
        };
        if let Some(g) = recorded {
            assert_eq!(by_gs, g, "recorded with gs: {dev} {r:?}");
        }
        if !without_gs("k4_coverage") {
            gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
            let g = call(Path::new(GS), &cov, &d);
            assert_eq!(String::from_utf8_lossy(&g.stdout), by_gs, "gs: {dev} {r:?}");
        }
    }
    // Without `%d` lines in a row into one file, with `%d` a file per page (R7).
    let out = run(&d, &["-q", "-sDEVICE=inkcov", "-o", "cov.txt", "sp.pdf"]);
    assert!(out.status.success());
    let one = std::fs::read_to_string(d.join("cov.txt")).expect("cov.txt");
    assert_eq!(one.lines().count(), 2);
    let out = run(&d, &["-q", "-sDEVICE=inkcov", "-o", "cov%d.txt", "sp.pdf"]);
    assert!(out.status.success());
    let two = std::fs::read_to_string(d.join("cov1.txt")).expect("cov1")
        + &std::fs::read_to_string(d.join("cov2.txt")).expect("cov2");
    assert_eq!(one, two);
}

/// K5, R7, R10: several pages without `%d` for `tiffsep` and stdout for TIFF devices — an error
/// before the render, nothing written; without `-q` the progress lines on stdout; two runs — the same
/// bytes.
#[test]
fn k5_codes_and_determinism() {
    let d = dir("k5");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("input");
    for dev in ["tiffsep", "tiff32nc"] {
        let device = format!("-sDEVICE={dev}");
        if dev == "tiffsep" {
            let out = run(&d, &["-q", &device, "-o", "x.tif", "sp.pdf"]);
            assert_eq!(out.status.code(), Some(1));
            assert!(String::from_utf8_lossy(&out.stderr).contains("output.template"));
        }
        let out = run(&d, &["-q", &device, "-o", "-", "sp.pdf"]);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(files(&d).is_empty(), "{dev}: nothing is written");
    }
    let out = run(&d, &["-sDEVICE=inkcov", "-o", "c.txt", "sp.pdf"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Processing pages 1 through 2.") && text.contains("Page 2"));
    for dev in ["tiffsep", "tiff32nc", "pamcmyk32"] {
        let device = format!("-sDEVICE={dev}");
        let mut seen = Vec::new();
        for threads in ["-dNumRenderingThreads=1", "-dNumRenderingThreads=4"] {
            let d = dir("k5_det");
            std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("input");
            let out = run(&d, &["-q", &device, threads, "-o", "d%d.out", "sp.pdf"]);
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            seen.push(files(&d));
        }
        assert_eq!(seen[0], seen[1], "{dev}");
    }
}

/// BPC in gs mode (R5): a DeviceRGB page with `-sOutputICCProfile` (CMYK) — without the key as
/// `-dBlackPtComp=1` (the gs rule at RelativeColorimetric), `=0` — another shadow pixel; the pixel
/// — as recorded with gs 10.08.0 (measurement P3, the engine's profiles to both programs) ±1.
#[test]
fn bpc_explicit() {
    let d = dir("bpc");
    let content = "0.08 0.06 0.05 rg 0 0 72 36 re f";
    let objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R >>".to_owned(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
    ];
    std::fs::write(d.join("rgb.pdf"), common::raw_pdf(&objs)).expect("input");
    let profiles = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color/profiles");
    let out = format!(
        "-sOutputICCProfile={}",
        profiles.join("ISOcoated_v2_bas.ICC").display()
    );
    let rgb = format!(
        "-sDefaultRGBProfile={}",
        profiles.join("sRGB.icc").display()
    );
    let pixel = |key: &str| -> Vec<u8> {
        let mut args = vec![
            "-q",
            "-sDEVICE=pamcmyk32",
            "-r72",
            &out,
            &rgb,
            "-o",
            "-",
            "rgb.pdf",
        ];
        if !key.is_empty() {
            args.insert(1, key);
        }
        let o = run(&d, &args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        pams(&o.stdout)[0].1[..4].to_vec()
    };
    let (none, on, off) = (
        pixel(""),
        pixel("-dBlackPtComp=1"),
        pixel("-dBlackPtComp=0"),
    );
    assert_eq!(none, on);
    assert_ne!(on, off);
    let near = |a: &[u8], b: [u8; 4]| a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= 1);
    assert!(near(&on, [195, 186, 168, 219]), "{on:?}");
    assert!(near(&off, [207, 205, 183, 238]), "{off:?}");
}

/// A 72 × 36 pt page with the spot inks `names` in order (strips of equal width).
fn spots_pdf(names: &[&str]) -> Vec<u8> {
    let w = 72 / names.len();
    let mut content = String::new();
    let mut spaces = String::new();
    for (i, n) in names.iter().enumerate() {
        content.push_str(&format!("/C{i} cs 1 scn {} 0 {w} 36 re f ", i * w));
        let name: String = n
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() {
                    char::from(b).to_string()
                } else {
                    format!("#{b:02X}")
                }
            })
            .collect();
        spaces.push_str(&format!(
            "/C{i} [/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0.1 0.2 0.3 0] /N 1 >>] "
        ));
    }
    common::page_pdf(&content, &format!("/ColorSpace << {spaces}>>"), "", "", &[])
}

/// Plate names against gs (measurement P3, P3-C): a case-insensitive match with a process ink — the
/// spot ink number on the page from 0; `* ? " < > |` as is. A case-insensitive match of two spot
/// inks — the smallest new number (a deliberate difference: gs has one name, and on a
/// case-insensitive volume the plate is overwritten). A name longer than 255 bytes — code 1 before
/// the render, nothing written.
#[test]
fn p3_plate_names() {
    let cases: [(&[&str], &[&str]); 4] = [
        (&["cyan", "Black0", "BLACK"], &["BLACK2", "Black0", "cyan0"]),
        // The number does not match the entry of another ink of the page: in gs `(GOLD0).tif` is
        // the ink `GOLD0`, in ours too.
        (&["Gold", "GOLD", "GOLD0"], &["GOLD0", "GOLD1", "Gold"]),
        (&["YELLOW", "Yellow0"], &["YELLOW00", "Yellow0"]),
        (
            &["YELLOW", "yellow", "Gold", "GOLD"],
            &["GOLD0", "Gold", "YELLOW0", "yellow1"],
        ),
    ];
    for (inks, want) in cases {
        let d = dir("p3_names");
        std::fs::write(d.join("sp.pdf"), spots_pdf(inks)).expect("input");
        let o = run(
            &d,
            &["-q", "-sDEVICE=tiffsep", "-r72", "-o", "n.tif", "sp.pdf"],
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let mut expect: Vec<String> = ["Black", "Cyan", "Magenta", "Yellow"]
            .iter()
            .chain(want)
            .map(|p| format!("n({p}).tif"))
            .collect();
        expect.push("n.tif".to_owned());
        expect.sort();
        let got: Vec<String> = files(&d).into_keys().collect();
        assert_eq!(got, expect, "{inks:?}");
    }
    // `* ? " < > |` in a spot ink name are written, as in gs (P3-C); on Windows an OS refusal
    // is an output error.
    if cfg!(unix) {
        for ink in ["A*B", "Q?R", "S\"T", "L<M", "G>H", "P|Q"] {
            let d = dir("p6b_name_chars");
            std::fs::write(d.join("sp.pdf"), spots_pdf(&[ink])).expect("input");
            let o = run(
                &d,
                &["-q", "-sDEVICE=tiffsep", "-r9", "-o", "n.tif", "sp.pdf"],
            );
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            assert!(d.join(format!("n({ink}).tif")).exists(), "{ink}");
        }
        // Characters in the output name — the same for `tiffsep` and `tiff32nc`.
        for device in ["tiffsep", "tiff32nc"] {
            for c in ['*', '?', '"', '<', '>', '|'] {
                let d = dir("p6b_out_chars");
                let k = common::page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]);
                std::fs::write(d.join("k.pdf"), k).expect("input");
                let dev = format!("-sDEVICE={device}");
                // `*` right next to the number is an `output.name` refusal (measurement D2), hence
                // `a*b%d`.
                let stem = if c == '*' {
                    "a*b".to_owned()
                } else {
                    format!("a{c}")
                };
                let out = format!("{stem}%d.tif");
                let o = run(&d, &["-q", &dev, "-r9", "-o", &out, "k.pdf"]);
                assert!(
                    o.status.success(),
                    "{device} {c}: {}",
                    String::from_utf8_lossy(&o.stderr)
                );
                assert!(d.join(format!("{stem}1.tif")).exists(), "{device} {c}");
            }
        }
    }
    // A name longer than 255 bytes — `output.name`, code 1; a spot ink on page 2: page 1 without
    // spot inks is not drawn and not written (the check is before the render).
    let long = "L".repeat(250);
    {
        let ink = long.as_str();
        let d = dir("p3_bad_name");
        std::fs::write(d.join("sp.pdf"), spots_pdf(&[ink])).expect("input");
        let k = common::page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]);
        std::fs::write(d.join("k.pdf"), k).expect("input");
        let args = [
            "-sDEVICE=tiffsep",
            "-r72",
            "-o",
            "n%d.tif",
            "k.pdf",
            "sp.pdf",
        ];
        let o = run(&d, &args);
        assert_eq!(o.status.code(), Some(1), "{ink}");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(err.contains("output.name"), "{err}");
        // Before the render: not a single `Page N` progress line (without `-q`).
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(
            !out.contains("Page ") && !err.contains("Page "),
            "{out}{err}"
        );
        let left: Vec<String> = files(&d).into_keys().filter(|f| f != "k.pdf").collect();
        assert!(left.is_empty(), "{ink}: {left:?}");
    }
    // `tiff32nc`: the composite name — likewise before the render.
    let d = dir("p3_bad_name_nc");
    let k = common::page_pdf("0 0 0 1 k 0 0 9 9 re f", "", "", "", &[]);
    std::fs::write(d.join("k.pdf"), k).expect("input");
    let out = format!("a?{}%d.tif", "L".repeat(250));
    let o = run(
        &d,
        &["-sDEVICE=tiff32nc", "-r72", "-o", &out, "k.pdf", "k.pdf"],
    );
    assert_eq!(o.status.code(), Some(1));
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert!(err.contains("output.name"), "{err}");
    assert!(
        !out.contains("Page ") && !err.contains("Page "),
        "{out}{err}"
    );
}

/// `-dNoUserUnit` on a raster: a page with `/UserUnit 2` is drawn as the same page without
/// it (R5); without the key — twice as large. A page of 0.4 pt is 1 px wide with it and has no
/// pixel without it, so it is left out.
#[test]
fn p3_no_user_unit() {
    let d = dir("p3_uu");
    let content = "0 0 0 1 k 0 0 36 36 re f";
    std::fs::write(
        d.join("uu.pdf"),
        common::page_pdf(content, "", "/UserUnit 2", "", &[]),
    )
    .expect("input");
    std::fs::write(
        d.join("plain.pdf"),
        common::page_pdf(content, "", "", "", &[]),
    )
    .expect("input");
    let pam = |args: &[&str]| -> Vec<u8> {
        let mut all = vec!["-q", "-sDEVICE=pamcmyk32", "-r72", "-o", "-"];
        all.extend_from_slice(args);
        let o = run(&d, &all);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        o.stdout
    };
    let with = pam(&["uu.pdf"]);
    assert!(String::from_utf8_lossy(&with[..60]).contains("WIDTH 144"));
    assert_eq!(pam(&["-dNoUserUnit", "uu.pdf"]), pam(&["plain.pdf"]));
    assert_eq!(pam(&["-dNoUserUnit=false", "uu.pdf"]), with);
    std::fs::write(
        d.join("thin.pdf"),
        common::boxed(0.0, 0.0, 0.4, 50.0, "/UserUnit 2", Some(content)),
    )
    .expect("input");
    assert!(String::from_utf8_lossy(&pam(&["thin.pdf"])).contains("WIDTH 1\n"));
    assert!(pam(&["-dNoUserUnit", "thin.pdf"]).is_empty());
}

/// A page: DeviceRGB on the left, DeviceCMYK on the right; output intents — (profile, N, name).
fn intents_pdf(intents: &[(&str, u32, &str)]) -> Vec<u8> {
    let profiles = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut extra = Vec::new();
    let mut refs = String::new();
    for (i, (path, n, id)) in intents.iter().enumerate() {
        let bytes = std::fs::read(profiles.join(path)).expect("profile");
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        extra.push(common::stream(
            &format!("/N {n} /Filter /ASCIIHexDecode"),
            &format!("{hex}>"),
        ));
        extra.push(format!(
            "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier ({id}) \
             /DestOutputProfile {} 0 R >>",
            5 + 2 * i
        ));
        refs.push_str(&format!("{} 0 R ", 6 + 2 * i));
    }
    common::page_pdf(
        "0.08 0.06 0.05 rg 0 0 36 36 re f 0.2 0.3 0.4 0.1 k 36 0 36 36 re f",
        "",
        "",
        &format!("/OutputIntents [{refs}]"),
        &extra,
    )
}

const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";
const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";

/// `-dUsePDFX3Profile` (`cond::intent`, R5): the profile of the selected intent is the output
/// profile and the source of DeviceCMYK, as in gs (measurement P3, P3-A): without a number and `=0`
/// — the first, `=1` — the second, a number past the end — the default; `-sDefaultCMYKProfile` is
/// weaker; `-sUseOutputIntent` has no effect. A non-CMYK intent with `-sOutputICCProfile` — code 1.
#[test]
fn p3_output_intent() {
    let d = dir("p3_oi");
    std::fs::write(
        d.join("oi2.pdf"),
        intents_pdf(&[(PSO, 4, "PSOU"), (ISO, 4, "ISOC")]),
    )
    .expect("input");
    std::fs::write(d.join("rgb.pdf"), intents_pdf(&[(SRGB, 3, "sRGB")])).expect("input");
    std::fs::write(d.join("none.pdf"), intents_pdf(&[])).expect("input");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let pso = root.join(PSO).display().to_string();
    let iso = root.join(ISO).display().to_string();
    let call_pam = |keys: &[String], input: &str| {
        let mut all: Vec<&str> = vec!["-q", "-sDEVICE=pamcmyk32", "-r72"];
        all.extend(keys.iter().map(String::as_str));
        all.extend(["-o", "-", input]);
        run(&d, &all)
    };
    let pam = |keys: &[&str], input: &str| -> Vec<u8> {
        let keys: Vec<String> = keys
            .iter()
            .map(|k| k.replace("{pso}", &pso).replace("{iso}", &iso))
            .collect();
        let o = call_pam(&keys, input);
        assert!(
            o.status.success(),
            "{keys:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        o.stdout
    };
    let code = |keys: &[&str], input: &str| {
        let keys: Vec<String> = keys.iter().map(|k| k.replace("{iso}", &iso)).collect();
        call_pam(&keys, input).status.code()
    };
    let none = pam(&[], "oi2.pdf");
    let first = pam(
        &["-sOutputICCProfile={pso}", "-sDefaultCMYKProfile={pso}"],
        "oi2.pdf",
    );
    let second = pam(
        &["-sOutputICCProfile={iso}", "-sDefaultCMYKProfile={iso}"],
        "oi2.pdf",
    );
    assert_ne!(first, none);
    assert_ne!(first, second);
    assert_eq!(pam(&["-dUsePDFX3Profile"], "oi2.pdf"), first);
    assert_eq!(pam(&["-dUsePDFX3Profile=0"], "oi2.pdf"), first);
    assert_eq!(pam(&["-dUsePDFX3Profile=1"], "oi2.pdf"), second);
    assert_eq!(pam(&["-dUsePDFX3Profile=2"], "oi2.pdf"), none);
    assert_eq!(pam(&["-dUsePDFX3Profile=false"], "oi2.pdf"), none);
    assert_eq!(
        pam(
            &["-sDefaultCMYKProfile={iso}", "-dUsePDFX3Profile"],
            "oi2.pdf"
        ),
        first
    );
    assert_eq!(pam(&["-sUseOutputIntent=ISOC"], "oi2.pdf"), none);
    assert_eq!(
        pam(&["-dUsePDFX3Profile"], "none.pdf"),
        pam(&[], "none.pdf")
    );
    assert_eq!(code(&["-dUsePDFX3Profile"], "rgb.pdf"), Some(1));
    assert_eq!(code(&["-dUsePDFX3Profile=1"], "rgb.pdf"), Some(0));
    assert_eq!(
        code(
            &["-sOutputICCProfile={iso}", "-dUsePDFX3Profile"],
            "oi2.pdf"
        ),
        Some(1)
    );
}

/// Two pages of [`intents_pdf`]'s content: the intent of the catalog holds [`PSO`], that of page 2
/// [`ISO`], the bytes of the built-in profile. `claim` is the claim of PDF/X-6 in XMP.
fn page_intents_pdf(claim: bool) -> Vec<u8> {
    let profiles = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let icc = |path: &str| {
        let bytes = std::fs::read(profiles.join(path)).expect("profile");
        common::stream_bytes("/N 4", &bytes)
    };
    let intent = |name: &str, profile: u32| {
        format!(
            "[<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier ({name}) \
             /DestOutputProfile {profile} 0 R >>]"
        )
    };
    let page = |keys: &str| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 5 0 R /Resources << >> {keys} >>")
            .into_bytes()
    };
    let version = match claim {
        true => "pdfxid:GTS_PDFXVersion=\"PDF/X-6\"",
        false => "",
    };
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
         xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description \
         rdf:about=\"\" xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\" {version}/>\
         </rdf:RDF></x:xmpmeta>"
    );
    common::raw(&[
        format!(
            "<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R /OutputIntents {} >>",
            intent("PSOU", 6)
        )
        .into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        page(""),
        page(&format!("/OutputIntents {}", intent("ISOC", 7))),
        common::stream_bytes(
            "",
            b"0.08 0.06 0.05 rg 0 0 36 36 re f 0.2 0.3 0.4 0.1 k 36 0 36 36 re f",
        ),
        icc(PSO),
        icc(ISO),
        common::stream_bytes("/Type /Metadata /Subtype /XML", xmp.as_bytes()),
    ])
}

/// A PDF/X file goes through the profile of its own output intent, page by page. Every reference is
/// the same file without the claim, `twin`, with the profiles given by keys: the claim alone makes
/// the difference, and a profile key or `-dUsePDFX3Profile` comes before it. The print proof
/// follows the page too; an RGB device with `-difPDFProof=false` does not.
#[test]
fn a_pdfx_file_goes_through_its_own_output_intent() {
    let d = dir("pdfx_own_intent");
    std::fs::write(d.join("claimed.pdf"), page_intents_pdf(true)).expect("input");
    std::fs::write(d.join("twin.pdf"), page_intents_pdf(false)).expect("input");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let key = |name: &str, path: &str| format!("-s{name}={}", root.join(path).display());
    let source = |path: &str| key("DefaultCMYKProfile", path);
    let output = |path: &str| key("OutputICCProfile", path);
    // The two pages and stderr.
    let pages = |input: &str, keys: &[&str]| -> ([Vec<u8>; 2], String) {
        let mut args = vec!["-q", "-r72", "-o", "page%d"];
        args.extend(keys);
        if !keys.iter().any(|k| k.starts_with("-sDEVICE")) {
            args.push("-sDEVICE=pamcmyk32");
        }
        args.push(input);
        let o = run(&d, &args);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(o.status.success(), "{input} {keys:?}: {err}");
        let page = |n: u32| std::fs::read(d.join(format!("page{n}"))).expect("page");
        ([page(1), page(2)], err)
    };

    let (none, err) = pages("twin.pdf", &[]);
    assert_eq!(err, "", "no claim, no line");
    let [both, _] = pages("twin.pdf", &[&source(PSO), &output(PSO)]).0;
    let [to_iso, _] = pages("twin.pdf", &[&source(PSO), &output(ISO)]).0;
    let [to_pso, _] = pages("twin.pdf", &[&source(ISO), &output(PSO)]).0;
    let four = [&none[0], &both, &to_iso, &to_pso];
    for (i, one) in four.iter().enumerate() {
        assert!(!four[..i].contains(one), "the references differ: {i}");
    }

    let (claimed, err) = pages("claimed.pdf", &[]);
    assert!(claimed[0] == both, "page 1: the intent of the catalog");
    assert!(claimed[1] == none[1], "page 2: its own intent");
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(
        err.contains("pdf.by_standard") && err.contains("PSOU"),
        "{err}"
    );
    let [first, _] = pages("claimed.pdf", &[&output(ISO)]).0;
    assert!(
        first == to_iso,
        "-sOutputICCProfile is the output, the intent the source"
    );
    let [first, _] = pages("claimed.pdf", &[&source(ISO)]).0;
    assert!(
        first == to_pso,
        "-sDefaultCMYKProfile is the source, the intent the output"
    );
    for (input, switch) in [
        ("claimed.pdf", "-dUsePDFX3Profile=1"),
        ("claimed.pdf", "-dUsePDFX3Profile=false"),
        ("twin.pdf", "-dUsePDFX3Profile=false"),
    ] {
        let (found, err) = pages(input, &[switch]);
        assert!(found == none, "{input} {switch}: the key decides alone");
        assert_eq!(err, "", "{input} {switch}");
    }

    let (_, err) = pages("claimed.pdf", &["-dBlackText"]);
    assert!(
        (err.lines()).any(|l| l.contains("pdf.output_intent") && l.contains("page 2")),
        "the black step takes the profiles of page 1 for page 2 and says so: {err}"
    );

    let png = |input: &str, keys: &[&str]| {
        let mut all = vec!["-sDEVICE=png16m"];
        all.extend(keys);
        pages(input, &all)
    };
    let proof = format!("-d{}Proof", ifpdf::PREFIX);
    let [own, builtin] = [&["-dUsePDFX3Profile"][..], &[]].map(|keys| {
        let mut all = vec![proof.as_str()];
        all.extend(keys);
        png("twin.pdf", &all).0
    });
    assert!(own[0] != builtin[0], "the proofs differ");
    let (claimed, _) = png("claimed.pdf", &[&proof]);
    assert!(claimed[0] == own[0], "the proof of page 1");
    assert!(claimed[1] == builtin[1], "the proof of page 2");
    // The claim makes it a file for print: the proof without its key.
    let (plain, err) = png("claimed.pdf", &[]);
    assert!(plain == claimed, "the proof by default");
    assert!(err.contains("drawn as in print: PDF/X;"), "{err}");
    assert!(err.contains("PSOU") && err.lines().count() == 2, "{err}");
    let (plain, _) = png("claimed.pdf", &["-dUsePDFX3Profile=false"]);
    assert!(
        plain == builtin,
        "the built-in profile, the claim still a sign"
    );
    let (plain, err) = png("claimed.pdf", &[&format!("{proof}=false")]);
    assert_eq!(err, "", "an RGB device without the proof asks no condition");
    assert!(plain == png("twin.pdf", &[]).0);
}

/// `-dMaxSpots` (`cond::spots`, R5; per page — §3 C): N less than the number of spot inks of the
/// selected page — code 1, nothing written; a page without spot inks or N not less — code 0.
#[test]
fn p3_max_spots() {
    let d = dir("p3_maxspots");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("input");
    let code = |keys: &[&str]| {
        let mut all = vec!["-q", "-sDEVICE=tiffsep", "-r72"];
        all.extend_from_slice(keys);
        all.extend(["-o", "m%d.tif", "sp.pdf"]);
        let o = run(&d, &all);
        let written = files(&d).len();
        for f in files(&d).keys() {
            std::fs::remove_file(d.join(f)).expect("delete");
        }
        (o.status.code(), written)
    };
    assert_eq!(code(&["-dMaxSpots=0"]), (Some(1), 0));
    assert_eq!(code(&["-dMaxSpots=0", "-dLastPage=1"]), (Some(0), 5));
    assert_eq!(code(&["-dMaxSpots=1"]), (Some(0), 11));
}

/// A file condition is answered for each input by its own file information: the first input has
/// no spot inks, the second has one; `-dMaxSpots=0` refuses the run and names the second input,
/// nothing written.
#[test]
fn conditions_follow_each_input() {
    let d = dir("conditions_each_input");
    let plain = common::page_pdf("0 0 1 0 k 0 0 72 36 re f", "", "", "", &[]);
    std::fs::write(d.join("plain.pdf"), plain).expect("input");
    std::fs::write(d.join("gold.pdf"), spots_pdf(&["Gold"])).expect("input");
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=tiffsep",
            "-r72",
            "-dMaxSpots=0",
            "-o",
            "m%d.tif",
            "plain.pdf",
            "gold.pdf",
        ],
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("gold.pdf"), "{err}");
    assert!(!err.contains("plain.pdf"), "{err}");
    let tifs = files(&d)
        .into_keys()
        .filter(|n| n.ends_with(".tif"))
        .count();
    assert_eq!(tifs, 0);
}

/// A profile of another space given by a key on a CMYK device — `profile.space`, code 1 before the
/// render, nothing written (gs — code 0); a profile of its own space — code 0.
///
#[test]
fn p3_profile_space() {
    let d = dir("p3_space");
    std::fs::write(d.join("sp.pdf"), spot_pdf()).expect("input");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let srgb = root.join(SRGB).display().to_string();
    let iso = root.join(ISO).display().to_string();
    let grey = root
        .join("ifpdf-color/profiles/sGrey-v4.icc")
        .display()
        .to_string();
    for (key, path, ok) in [
        ("DefaultCMYKProfile", &srgb, false),
        ("OutputICCProfile", &srgb, false),
        ("DefaultRGBProfile", &iso, false),
        ("DefaultGrayProfile", &srgb, false),
        ("DefaultCMYKProfile", &iso, true),
        ("DefaultRGBProfile", &srgb, true),
        ("DefaultGrayProfile", &grey, true),
    ] {
        let switch = format!("-s{key}={path}");
        let o = run(
            &d,
            &[
                "-q",
                "-sDEVICE=tiff32nc",
                "-r72",
                &switch,
                "-o",
                "t%d.tif",
                "sp.pdf",
            ],
        );
        let err = String::from_utf8_lossy(&o.stderr);
        let written = files(&d);
        for f in written.keys() {
            std::fs::remove_file(d.join(f)).expect("delete");
        }
        if ok {
            assert!(o.status.success(), "{switch}: {err}");
        } else {
            assert_eq!(o.status.code(), Some(1), "{switch}");
            assert!(err.contains("profile.space"), "{switch}: {err}");
            assert!(written.is_empty(), "{switch}");
        }
    }
}
