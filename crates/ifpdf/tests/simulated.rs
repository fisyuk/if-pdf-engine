//! The default of the RGB and gray devices: a file for print is drawn as in print, any other in
//! the colours of the device. A reference is another path to the same page: the explicit
//! `-difPDFProof` or `-difPDFProof=false`, or the same file without its claim.
mod common;

use std::path::{Path, PathBuf};

use common::{bin, call, chunk, dir, inflate, pixels};
use ifpdf::gs::{parse, plan};

const PROOF: &str = "-difPDFProof";
const DEVICE: &str = "-difPDFProof=false";
const KNOCK: &str = "-dOverprint=/disable";
const PSO: &str = "../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";
const ISO: &str = "../ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const SRGB: &str = "../ifpdf-color/profiles/sRGB.icc";
const GREY: &str = "../ifpdf-color/profiles/sGrey-v4.icc";
const WIDE: &str = "../ifpdf-color/src/group/WideGamutCompat-v4.icc";
const GRAY18: &str = "../ifpdf-transform/tests/data/s172_gray_g18.icc";

fn path(profile: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(profile)
}

fn read(profile: &str) -> Vec<u8> {
    std::fs::read(path(profile)).expect("profile")
}

fn key(name: &str, profile: &str) -> String {
    format!("-s{name}={}", path(profile).display())
}

/// Pages of 72 x 36 pt with a content and graphics states; the intent of the catalog and the
/// colour space `/CS` hold `profile`, and `claim` says that the file is PDF/X-4.
fn file(claim: bool, profile: &[u8], pages: &[(&str, &str)]) -> Vec<u8> {
    let version = match claim {
        true => "pdfxid:GTS_PDFXVersion=\"PDF/X-4\"",
        false => "",
    };
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
         xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description \
         rdf:about=\"\" xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\" {version}/>\
         </rdf:RDF></x:xmpmeta>"
    );
    let n = match &profile[16..20] {
        b"CMYK" => 4,
        _ => 3,
    };
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 5 + 2 * i))
        .collect();
    let mut objects =
        vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 3 0 R /OutputIntents [<< /Type /OutputIntent \
          /S /GTS_PDFX /OutputConditionIdentifier (Cond) /DestOutputProfile 4 0 R >>] >>"
            .to_vec(),
        format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len())
            .into_bytes(),
        common::stream_bytes("/Type /Metadata /Subtype /XML", xmp.as_bytes()),
        common::stream_bytes(&format!("/N {n}"), profile),
    ];
    for (i, (content, states)) in pages.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents {} 0 R /Resources \
                 << /ExtGState << {states} >> /ColorSpace << /CS [/ICCBased 4 0 R] >> >> >>",
                6 + 2 * i
            )
            .into_bytes(),
        );
        objects.push(common::stream_bytes("", content.as_bytes()));
    }
    common::raw(&objects)
}

/// Magenta over a part of cyan, and gray beside them.
const INKS: &str = "0.5 g 40 0 32 36 re f 1 0 0 0 k 0 0 36 36 re f /G gs 0 1 0 0 k 8 8 20 20 re f";
const OVER: &str = "/G << /OP true /op true /OPM 1 >>";
const KNOCKED: &str = "/G << /OP false /op false /OPM 1 >>";
/// Pixels of a page at 72 ppi: the magenta, the cyan, the gray.
const OVERLAP: usize = 18 * 72 + 18;
const CYAN: usize = 18 * 72 + 2;
const GRAY: usize = 18 * 72 + 60;

struct Runs {
    dir: PathBuf,
}

impl Runs {
    fn new(name: &str) -> Runs {
        Runs { dir: dir(name) }
    }

    fn input(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.dir.join(name), bytes).expect("input");
    }

    /// The files of the pages 1 to `n`, and stderr.
    fn pages(
        &self,
        n: u32,
        device: &str,
        keys: &[&str],
        inputs: &[&str],
    ) -> (Vec<Vec<u8>>, String) {
        let device = format!("-sDEVICE={device}");
        let mut args = vec!["-q", "-r72", "-o", "page%d", &device];
        args.extend(keys);
        args.extend(inputs);
        let o = call(&bin(), &args, &self.dir);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(o.status.success(), "{keys:?} {inputs:?}: {err}");
        let page = |n: u32| std::fs::read(self.dir.join(format!("page{n}"))).expect("page");
        ((1..=n).map(page).collect(), err)
    }

    fn page(&self, device: &str, keys: &[&str], input: &str) -> (Vec<u8>, String) {
        let (mut pages, err) = self.pages(1, device, keys, &[input]);
        (pages.remove(0), err)
    }
}

fn at(page: &[u8], pixel: usize) -> Vec<u8> {
    let (_, n, samples) = pixels(page);
    samples[pixel * n..][..n].to_vec()
}

/// D1, D2: one sign is enough, looked for on every page; a claim with an RGB condition is none
/// (ISO 15930-7, 6.4.2.4: DeviceGray is the black of the condition, here there is none).
#[test]
fn a_file_for_print_is_drawn_as_in_print() {
    let r = Runs::new("s1426_sign");
    let pso = read(PSO);
    r.input(
        "second.pdf",
        &file(false, &pso, &[(INKS, KNOCKED), (INKS, OVER)]),
    );
    let first = "-dLastPage=1";
    let (page, err) = r.page("png16m", &[first], "second.pdf");
    assert!(page == r.page("png16m", &[first, PROOF], "second.pdf").0);
    assert!(page != r.page("png16m", &[first, DEVICE], "second.pdf").0);
    assert!(err.contains("overprint on page 2"), "{err}");

    let gray = "0.5 g 0 0 36 36 re f 0 0 0 0.5 k 36 0 36 36 re f";
    let mut rgb = read(SRGB);
    rgb[12..16].copy_from_slice(b"prtr");
    r.input("claim.pdf", &file(true, &pso, &[(gray, "")]));
    r.input("rgb.pdf", &file(true, &rgb, &[(gray, "")]));
    r.input("plain.pdf", &file(false, &pso, &[(gray, "")]));
    let (page, _) = r.page("png16m", &[], "claim.pdf");
    assert_eq!(at(&page, CYAN), at(&page, GRAY), "0.5 g is 0 0 0 0.5 k");
    for input in ["rgb.pdf", "plain.pdf"] {
        let (page, err) = r.page("png16m", &[], input);
        assert!(page == r.page("png16m", &[DEVICE], input).0, "{input}");
        assert_eq!(at(&page, CYAN), [127; 3], "{input}");
        assert_eq!(err, "", "{input}");
    }
}

/// D4: which path each switch gives a file with overprint, one that claims PDF/X too, and one
/// without a sign.
#[test]
fn the_switches_choose_the_path() {
    let r = Runs::new("s1426_table");
    let iso = read(ISO);
    r.input("over.pdf", &file(false, &iso, &[(INKS, OVER)]));
    r.input("claim.pdf", &file(true, &iso, &[(INKS, OVER)]));
    r.input("plain.pdf", &file(false, &iso, &[(INKS, KNOCKED)]));
    let page = |keys: &[&str], input: &str| r.page("png16m", keys, input).0;
    let [proof, knock] = [&[PROOF][..], &[PROOF, KNOCK]].map(|keys| page(keys, "over.pdf"));
    // Nothing knocks out or overprints on the device path: without the state the page is the same.
    let device = page(&[], "plain.pdf");
    assert!(proof != device && knock != device && proof != knock);
    let simulate = "-dOverprint=/simulate";
    for (keys, input, want) in [
        (&[][..], "over.pdf", &proof),
        (&[], "claim.pdf", &proof),
        (&["-dOverprint=/enable"], "over.pdf", &proof),
        (&[simulate], "over.pdf", &proof),
        (&[simulate], "plain.pdf", &device),
        (&[KNOCK], "over.pdf", &device),
        (&[KNOCK], "claim.pdf", &knock),
        (&[KNOCK], "plain.pdf", &device),
        (&[PROOF, DEVICE], "claim.pdf", &device),
        (&[DEVICE, PROOF], "over.pdf", &proof),
    ] {
        assert!(page(keys, input) == *want, "{keys:?} {input}");
    }

    let args = ["-sDEVICE=pngmono", simulate, "-o", "no.png", "over.pdf"];
    let o = call(&bin(), &args, &r.dir);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && err.contains(PROOF), "{err}");

    let late = |switch: &str| {
        let args = ["-sDEVICE=png16m", "-o", "Out", "In.pdf", switch, "In.pdf"];
        let args = args.map(str::to_owned);
        let items = parse::parse(&args, &mut |_| Err(String::new())).expect("the line parses");
        plan::plan(&items, None).expect("the plan").warnings
    };
    for switch in [KNOCK, DEVICE] {
        assert_eq!(late(switch), [format!("Warning: switch.ignored: {switch}")]);
    }
}

/// D7: the path is that of the input, not of the run.
#[test]
fn each_input_has_its_own_path() {
    let r = Runs::new("s1426_inputs");
    let iso = read(ISO);
    r.input("over.pdf", &file(false, &iso, &[(INKS, OVER)]));
    r.input("plain.pdf", &file(false, &iso, &[(INKS, KNOCKED)]));
    let proof = r.page("png16m", &[PROOF], "over.pdf").0;
    let device = r.page("png16m", &[DEVICE], "plain.pdf").0;
    let (pages, _) = r.pages(3, "png16m", &[], &["over.pdf", "plain.pdf", "over.pdf"]);
    assert!(pages == [proof.clone(), device, proof]);
}

/// D5: `-sDefaultCMYKProfile` is the press, source and print profile at once: overprint of
/// DeviceCMYK stays, and the condition of the file takes no part and gives no line.
#[test]
fn the_cmyk_profile_is_the_press() {
    let r = Runs::new("s1426_press");
    let pso = read(PSO);
    // Beside the overprint, the colour it must give.
    let inks = "1 0 0 0 k 0 0 36 36 re f /G gs 0 1 0 0 k 8 8 20 20 re f 1 1 0 0 k 40 0 32 36 re f";
    for (name, claim) in [("claimed.pdf", true), ("twin.pdf", false)] {
        r.input(name, &file(claim, &pso, &[(inks, OVER)]));
    }
    let press = key("DefaultCMYKProfile", ISO);
    let (page, err) = r.page("png16m", &[&press], "claimed.pdf");
    assert!(page == r.page("png16m", &[&press], "twin.pdf").0);
    assert_eq!(at(&page, OVERLAP), at(&page, GRAY), "the cyan stays");
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(
        page != r.page("png16m", &[], "claimed.pdf").0,
        "PSO differs"
    );
    // A condition that cannot be used is told only where the built-in profile takes its place.
    r.input("broken.pdf", &file(true, &pso[..200], &[(inks, OVER)]));
    let told = |keys: &[&str]| {
        let (_, err) = r.page("png16m", keys, "broken.pdf");
        err.contains("pdf.output_intent")
    };
    assert!(told(&[]) && !told(&[&press]));
}

/// D5: `-sOutputICCProfile` is the device, `-sDefaultRGBProfile` the source of DeviceRGB alone, on
/// both paths; neither moves the press.
#[test]
fn the_device_profile_is_not_the_rgb_source() {
    let r = Runs::new("s1426_rgb");
    let wide = read(WIDE);
    // DeviceRGB beside the same numbers in the space of the source profile.
    let two = "0.2 0.7 0.4 rg 0 0 36 36 re f /CS cs 0.2 0.7 0.4 scn 36 0 36 36 re f";
    r.input("over.pdf", &file(false, &wide, &[(two, OVER)]));
    r.input("plain.pdf", &file(false, &wide, &[(two, "")]));
    let source = key("DefaultRGBProfile", WIDE);
    // An RGB device takes the numbers of DeviceRGB as they are on its own path: the source shows
    // there on a gray one.
    for (device, keys, input, own, other) in [
        ("pnggray", &[][..], "plain.pdf", GREY, GRAY18),
        ("pnggray", &[], "over.pdf", GREY, GRAY18),
        ("png16m", &[], "over.pdf", SRGB, WIDE),
        ("png16m", &[PROOF], "plain.pdf", SRGB, WIDE),
    ] {
        let output = key("OutputICCProfile", own);
        let with = |more: &[&str]| r.page(device, &[keys, more].concat(), input).0;
        let page = with(&[&output, &source]);
        assert_eq!(at(&page, CYAN), at(&page, GRAY), "{keys:?} {input}");
        let icc = chunk(&page, b"iCCP").expect("the profile of the key");
        let name = icc.iter().position(|&b| b == 0).expect("the name ends");
        assert!(inflate(&icc[name + 2..]) == read(own), "{keys:?} {input}");
        let page = with(&[&output]);
        assert_ne!(at(&page, CYAN), at(&page, GRAY), "{keys:?} {input}");
        // The device profile moves the pixels, on the way out.
        let page = with(&[&key("OutputICCProfile", other)]);
        assert_ne!(at(&page, CYAN), at(&with(&[]), CYAN), "{keys:?} {input}");
    }

    let (pso, output) = (read(PSO), key("OutputICCProfile", SRGB));
    r.input("claimed.pdf", &file(true, &pso, &[(INKS, OVER)]));
    r.input("twin.pdf", &file(false, &pso, &[(INKS, OVER)]));
    let press = key("DefaultCMYKProfile", PSO);
    let (page, _) = r.page("png16m", &[&output, &source], "claimed.pdf");
    assert!(page == r.page("png16m", &[&output, &source, &press], "twin.pdf").0);
    // The intent by its key stands beside the profile of the device.
    let (page, _) = r.page("png16m", &["-dUsePDFX3Profile", &output], "claimed.pdf");
    assert!(page == r.page("png16m", &[&output, &press], "twin.pdf").0);
}

/// D5: `-dBlackPtComp=0` acts on a file drawn as in print, on the way of its RGB into the plates.
#[test]
fn black_point_compensation_can_be_switched_off() {
    let r = Runs::new("s1426_bpc");
    let dark = "0.1 0.1 0.1 rg 0 0 72 36 re f";
    r.input("dark.pdf", &file(false, &read(ISO), &[(dark, OVER)]));
    let page = |keys: &[&str]| r.page("png16m", keys, "dark.pdf").0;
    assert!(page(&["-dBlackPtComp=0"]) != page(&[]));
}

/// D1: the walk reads pages that are not drawn; a repair met there is not of this run.
#[test]
fn a_repair_beyond_the_selection_is_not_told() {
    let r = Runs::new("s1426_repairs");
    let page = |state: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Resources << /ExtGState \
             << /G {state} >> >> >>"
        )
    };
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        page("<< /CA 1 >>"),
        page("5 0 R"),
        "<< /CA 5e-1 /OP true >>".to_owned(),
    ];
    r.input("two.pdf", &common::raw(&objects.map(String::into_bytes)));
    let repair = "pdf.repair_number";
    let (_, first) = r.page("png16m", &["-dLastPage=1"], "two.pdf");
    assert!(first.contains("overprint on page 2"), "{first}");
    assert!(!first.contains(repair), "{first}");
    let (_, both) = r.pages(2, "png16m", &[], &["two.pdf"]);
    assert!(both.contains(repair), "{both}");
}

/// D3: a device with alpha gives the picture of `png16m` over white; painted white is opaque and a
/// translucent object stays so, also scaled down.
#[test]
fn alpha_is_that_of_the_device_path() {
    let r = Runs::new("s1426_alpha");
    let content = "1 g 0 0 18 36 re f /H gs 0 g 18 0 18 36 re f /G gs 1 0 0 0 k 40 8 16 16 re f \
                   0 1 0 0 k 44 4 20 13 re f";
    let states = "/H << /ca 0.5 >> /G << /ca 1 /OP true /op true /OPM 1 >>";
    r.input("a.pdf", &file(false, &read(ISO), &[(content, states)]));
    let (small, large) = ("-dDownScaleFactor=2", "-dDownScaleFactor=1");
    for (keys, scale) in [
        (&["-dTextAlphaBits=4", large][..], 1),
        (&["-dTextAlphaBits=1", "-dGraphicsAlphaBits=1", small], 2),
        (&["-dTextAlphaBits=4", large, PROOF], 1),
    ] {
        let (alpha, over) = ("pngalpha", "png16m");
        let page = pixels(&r.page(alpha, keys, "a.pdf").0).2;
        let white = pixels(&r.page(over, keys, "a.pdf").0);
        let row = 18 / scale * white.0;
        let of = |x: usize| page[(row + x / scale) * 4 + 3];
        assert_eq!([of(9), of(27), of(70)], [255, 128, 0], "{keys:?}");
        for (i, (px, want)) in page.chunks(4).zip(white.2.chunks(3)).enumerate() {
            for (&c, &want) in px.iter().zip(want) {
                let a = u32::from(px[3]);
                let got = (u32::from(c) * a + 255 * (255 - a) + 127) / 255;
                assert!(got.abs_diff(u32::from(want)) <= 1, "{keys:?}: pixel {i}");
            }
        }
    }
}

/// D3, D6: a 1-bit device draws as before and says so once, unless asked to knock out.
#[test]
fn a_one_bit_device_tells_the_overprint_it_drops() {
    let r = Runs::new("s1426_onebit");
    r.input("over.pdf", &file(false, &read(ISO), &[(INKS, OVER)]));
    let (device, none) = r.page("pngmono", &[DEVICE], "over.pdf");
    assert_eq!(none, "");
    let (page, err) = r.page("pngmono", &[], "over.pdf");
    assert!(page == device);
    assert_eq!(
        err,
        "Warning: pdf.by_standard: over.pdf: overprint on page 1 is not applied on a 1-bit \
         device; -difPDFProof applies it\n"
    );
    let (page, err) = r.page("pngmono", &[KNOCK], "over.pdf");
    assert!(page == device);
    assert_eq!(err, "");
}

/// D5, D6: the lines of a run, and what strict mode stops.
#[test]
fn a_line_per_input_that_chose_its_path() {
    let r = Runs::new("s1426_lines");
    let pso = read(PSO);
    r.input(
        "claim.pdf",
        &file(true, &pso, &[(INKS, OVER), (INKS, OVER)]),
    );
    r.input(
        "over.pdf",
        &file(false, &pso, &[(INKS, KNOCKED), (INKS, OVER)]),
    );
    let lines = |keys: &[&str], inputs: &[&str]| -> Vec<String> {
        let (_, err) = r.pages(1, "pnggray", keys, inputs);
        err.lines().map(str::to_owned).collect()
    };
    let drawn = |file: &str, why: &str| {
        format!(
            "Warning: pdf.by_standard: {file}: drawn as in print: {why}; -difPDFProof=false draws \
             the colours of the device"
        )
    };
    let claim = lines(&["-difPDFStrict"], &["claim.pdf"]);
    assert_eq!(claim.len(), 2, "{claim:?}");
    assert_eq!(claim[0], drawn("claim.pdf", "PDF/X"));
    assert!(claim[1].contains("its output intent (Cond)"), "{claim:?}");
    assert_eq!(lines(&[PROOF], &["claim.pdf"]), claim[1..]);
    assert_eq!(lines(&[DEVICE], &["claim.pdf"]), [""; 0]);
    assert_eq!(
        lines(&["-difPDFStrict"], &["over.pdf"]),
        [drawn("over.pdf", "overprint on page 2")]
    );

    let gray = key("DefaultGrayProfile", GREY);
    let to_k = "-dDeviceGrayToK=false";
    let ignored = |lines: Vec<String>| -> Vec<String> {
        let code = "Warning: switch.ignored: ";
        lines
            .iter()
            .filter_map(|l| l.strip_prefix(code))
            .map(str::to_owned)
            .collect()
    };
    let told = ignored(lines(&[&gray, to_k], &["over.pdf", "claim.pdf"]));
    assert_eq!(told.len(), 2, "{told:?}");
    for (line, switch) in told.iter().zip([gray.as_str(), to_k]) {
        assert!(line.starts_with(&format!("{switch}: over.pdf: ")), "{line}");
        assert!(line.contains(DEVICE), "{line}");
    }
    // On the device path there is no K: `-dDeviceGrayToK=false` acts there neither.
    assert!(!told[1].contains("applies the switch"), "{told:?}");
    assert_eq!(ignored(lines(&[&gray, PROOF], &["over.pdf"])).len(), 1);
    assert_eq!(lines(&[&gray, to_k, DEVICE], &["over.pdf"]), [""; 0]);

    let args = [
        "-sDEVICE=pnggray",
        "-difPDFStrict",
        &gray,
        "-o",
        "no.png",
        "over.pdf",
    ];
    let o = call(&bin(), &args, &r.dir);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && err.contains("switch.ignored"),
        "{err}"
    );
    assert!(!r.dir.join("no.png").exists());
}
