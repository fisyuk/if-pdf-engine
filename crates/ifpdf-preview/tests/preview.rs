//! The composite and sRGB preview from plates.
//!
//! - The 8-bit lcms fixture (`tests/fixtures/lcms8.tsv`, measurement Z4): `srgb_from_composite`
//!   equals the lcms link `TYPE_CMYK_8 → TYPE_RGB_8`; the 16 → 8 rounding is the lcms packing.
//! - One Lab D50 colour to and from sRGB: `SrgbLink::from_lab` gives the gs `png16m` bytes of a
//!   `/Lab` fill (measurement `s190_lab_gs`) and clips out-of-range values;
//!   `from_lab(to_lab(c))` is `c` on a grid; the Lab links follow the link's set.
//! - The family **KP** (`kp_cases`): `kp_hashes` — everywhere, without gs: our composite and alpha
//!   against `tests/preview.tsv`; `kp_with_gs` — on macOS: composite = the `tiffsep` composite,
//!   alpha = 'at least one `tiffsep` plate > 0', preview = the same function of the `tiffsep`
//!   composite, `png16m -dOverprint=/simulate` — classes without an error, `png16m` by default on
//!   pages of only `DeviceCMYK` — not more than ±2. Regenerating the file — only from the gs
//!   references: `PDFE_RENDER_REGEN=1`.
//! - A composite without an equivalent and the common buffer of free places; PNG and JPEG.
//!
//! The preview composite on inputs A2 and A3 is compared by `ifpdf-render/tests/r11/harness.rs`.

#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use common::*;
use ifpdf_model::Name;
use ifpdf_preview::{
    Preview, PreviewOptions, SrgbLink, compose, narrow, preview, srgb_from_composite,
};
use ifpdf_render::{Bits, Plane, Plates, Profiles, Samples};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/preview.tsv");
const HINT: &str = "regenerate — PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-preview --test preview kp_with_gs";
const FULL: u16 = 32760;

// ---------- 8-bit lcms fixture ----------

fn fixture() -> Vec<([u8; 4], [u8; 3])> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lcms8.tsv");
    let text = fs::read_to_string(&path).expect("the fixture lcms8.tsv");
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|line| {
            let (cmyk, rgb) = line.split_once('\t').expect("fixture line");
            let nums = |s: &str| -> Vec<u8> { s.split(' ').map(|v| v.parse().unwrap()).collect() };
            (
                nums(cmyk).try_into().unwrap(),
                nums(rgb).try_into().unwrap(),
            )
        })
        .collect()
}

/// R5 item 3, A4: the 16-bit path with rounding = the 8-bit lcms link with the same flags on the
/// set Z4 (4,096 random ones and the 5⁴ nodes).
#[test]
fn srgb_is_lcms_8bit() {
    let rows = fixture();
    assert_eq!(rows.len(), 4096 + 625);
    let cmyk: Vec<u8> = rows.iter().flat_map(|(c, _)| *c).collect();
    let want: Vec<u8> = rows.iter().flat_map(|(_, r)| *r).collect();
    let got = srgb_from_composite(&cmyk, &ifpdf_render::Profiles::default()).unwrap();
    let diff: Vec<usize> = (0..rows.len())
        .filter(|&i| got[3 * i..3 * i + 3] != want[3 * i..3 * i + 3])
        .collect();
    assert!(
        diff.is_empty(),
        "{} of {} ≠ lcms 8 bit, the first {:?}",
        diff.len(),
        rows.len(),
        &diff[..diff.len().min(5)]
    );
    // Known values.
    let known = srgb_from_composite(&[0, 0, 0, 0, 0, 0, 0, 255], &Default::default()).unwrap();
    assert_eq!(known, [255, 255, 255, 26, 25, 24]);
}

/// ⌊(v + 128) / 257⌋ = the lcms packing `FROM_16_TO_8` ⌊(v·65281 + 2²³) / 2²⁴⌋
/// (`crates/ifpdf-icc/vendor/lcms2-2.19.1/src/lcms2_internal.h:126`) on all values.
#[test]
fn rounding_is_lcms_8bit() {
    for v in 0..=u16::MAX {
        let lcms = ((u32::from(v) * 65281 + (1 << 23)) >> 24) as u8;
        assert_eq!(narrow(v), lcms, "v = {v}");
    }
}

// ---------- Lab D50 to and from sRGB ----------

/// Measurement `s190_lab_gs`: L, a, b of a D50 `/Lab` fill (`/Range [-128 127 -128 127]`) and
/// the bytes gs 10.08 `png16m` draws for it through the reference `sRGB.icc`.
///
const S190_LAB_GS: [([f32; 3], [u8; 3]); 16] = [
    ([100.0, 0.0, 0.0], [255, 255, 255]),
    ([0.0, 0.0, 0.0], [0, 0, 0]),
    ([50.0, 0.0, 0.0], [119, 119, 119]),
    ([53.24, 80.09, 67.2], [251, 0, 7]),
    ([50.2, 70.4, 58.9], [228, 35, 20]),
    ([75.0, -20.0, 30.0], [162, 195, 128]),
    ([30.0, 20.0, -40.0], [72, 61, 134]),
    ([87.8, -79.2, 81.0], [1, 255, 0]),
    ([60.0, 127.0, 127.0], [255, 0, 0]),
    ([50.0, 127.0, -128.0], [214, 0, 255]),
    ([90.0, -128.0, 127.0], [0, 255, 0]),
    ([25.0, 10.0, 10.0], [77, 53, 45]),
    ([95.0, -5.0, 90.0], [255, 241, 24]),
    ([40.0, 60.0, -100.0], [87, 53, 255]),
    ([10.0, 0.0, 0.0], [27, 27, 27]),
    ([29.6, 68.3, -112.0], [1, 0, 255]),
];

/// `from_lab` gives the gs bytes of a `/Lab` fill ([`S190_LAB_GS`]), out of gamut too; a component
/// outside its range, ±∞ included, gives the bytes of the value clipped to the nearer end
/// (ICC.1:2022 §6.3.4.1), and NaN those of the lower end; none is an error.
#[test]
fn lab_to_srgb_is_gs_lab_fill() {
    let link = SrgbLink::new(&Profiles::default()).unwrap();
    let off: Vec<_> = S190_LAB_GS
        .iter()
        .filter_map(|&(lab, gs)| {
            let ours = link.from_lab(lab).unwrap();
            (ours != gs).then_some((lab, ours, gs))
        })
        .collect();
    assert!(
        off.is_empty(),
        "{} of 16 ≠ gs (Lab, ours, gs): {off:?}",
        off.len()
    );
    let (inf, nan) = (f32::INFINITY, f32::NAN);
    let clipped = [
        ([-5.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
        ([120.0, 0.0, 0.0], [100.0, 0.0, 0.0]),
        ([50.0, 200.0, -300.0], [50.0, 127.0, -128.0]),
        ([50.0, inf, -inf], [50.0, 127.0, -128.0]),
        ([nan, 0.0, 0.0], [0.0, 0.0, 0.0]),
        ([50.0, nan, 0.0], [50.0, -128.0, 0.0]),
    ];
    for (lab, end) in clipped {
        assert_eq!(
            link.from_lab(lab).unwrap(),
            link.from_lab(end).unwrap(),
            "{lab:?} as {end:?}"
        );
    }
}

/// `to_lab` reads the PCSLAB words back by ICC.1:2022 §6.3.4.2, Tables 12 and 13 (white (100, 0,
/// 0), black (0, 0, 0)), and `from_lab` of it is the colour itself on the grid {0, 17, …, 255}³
/// and for every grey (probe `s190_t2grid`).
#[test]
fn srgb_lab_round_trip() {
    let link = SrgbLink::new(&Profiles::default()).unwrap();
    assert_eq!(link.to_lab([255, 255, 255]).unwrap(), [100.0, 0.0, 0.0]);
    assert_eq!(link.to_lab([0, 0, 0]).unwrap(), [0.0, 0.0, 0.0]);
    let levels: Vec<u8> = (0..=255).step_by(17).collect();
    let mut colours = Vec::new();
    for &r in &levels {
        for &g in &levels {
            colours.extend(levels.iter().map(|&b| [r, g, b]));
        }
    }
    colours.extend((0..=255u8).map(|v| [v, v, v]));
    assert_eq!(colours.len(), 4096 + 256);
    let off: Vec<_> = colours
        .into_iter()
        .filter_map(|c| {
            let back = link.from_lab(link.to_lab(c).unwrap()).unwrap();
            (back != c).then_some((c, back))
        })
        .collect();
    assert!(
        off.is_empty(),
        "{} colours do not come back (colour, back), the first: {:?}",
        off.len(),
        off.iter().take(8).collect::<Vec<_>>()
    );
}

/// Each link builds its Lab links from its own set, never process-wide. The default set's links
/// are built first in both directions; then sRGB red's Lab goes elsewhere through a wide-gamut
/// `rgb`, whose own red has an a beyond PCSLAB, clipped to 127 by the words (ICC.1:2022 §6.4).
///
#[test]
fn lab_links_follow_the_set() {
    let default = SrgbLink::new(&Profiles::default()).unwrap();
    let red = default.to_lab([255, 0, 0]).unwrap();
    assert_eq!(default.from_lab(red).unwrap(), [255, 0, 0]);
    let set = Profiles::default();
    let bytes = set.bytes();
    let wide = Profiles::new(
        Arc::from(bytes.gray),
        Arc::from(&include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc")[..]),
        Arc::from(bytes.cmyk),
        Arc::from(bytes.output),
    );
    let wide = SrgbLink::new(&wide).unwrap();
    assert_ne!(wide.from_lab(red).unwrap(), [255, 0, 0]);
    assert_eq!(wide.to_lab([255, 0, 0]).unwrap()[1], 127.0);
}

// ---------- the KP family ----------

/// An unused `/OP true` on every KP page: the `png16m /simulate` path is switched on; `GS0`, `GS1`
/// — overprint with OPM 0 and 1.
const EXT: &str = "/ExtGState << /OPon << /OP true >> /GS0 << /OP true /op true /OPM 0 >> \
                   /GS1 << /OP true /op true /OPM 1 >> >>";

fn sep(name: &str, alt: &str, c0: &str, c1: &str) -> String {
    format!(
        "[/Separation /{name} {alt} << /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 \
         >>]"
    )
}

fn cmyk_sep(name: &str, c1: &str) -> String {
    sep(name, "/DeviceCMYK", "0 0 0 0", c1)
}

fn kp(content: &str, spaces: &[(String, String)], objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 120 80", content);
    let cs: Vec<String> = spaces.iter().map(|(k, v)| format!("/{k} {v}")).collect();
    pdf.resources = format!("{EXT} /ColorSpace << {} >>", cs.join(" "));
    pdf.objects = objects;
    pdf.bytes()
}

/// A grid of squares of 20 pt: 6 × 4.
fn grid(colors: &[String]) -> String {
    let mut out = String::new();
    for (i, color) in colors.iter().enumerate() {
        let (x, y) = (20 * (i % 6), 20 * (i / 6));
        out.push_str(&format!("{color} {x} {y} 20 20 re f\n"));
    }
    out
}

fn random_cmyk(seed: u64) -> String {
    let mut rng = Lcg(seed);
    let colors: Vec<String> = (0..24)
        .map(|_| {
            let c: Vec<String> = (0..4).map(|_| rng.decimal(0.0, 1.0)).collect();
            format!("{} k", c.join(" "))
        })
        .collect();
    grid(&colors)
}

const SPOT_C1: [&str; 8] = [
    "0 0.6 1 0",
    "0.9 0 0.2 0.1",
    "0 0 0 1",
    "0.3 0.3 0 0",
    "0.05 0.1 0.8 0",
    "0.7 0.9 0 0.2",
    "0 0.35 0.2 0.05",
    "1 0.5 0 0.4",
];

fn spots(n: usize) -> Vec<u8> {
    let spaces: Vec<(String, String)> = (0..n)
        .map(|s| (format!("S{s}"), cmyk_sep(&format!("Spot{s}"), SPOT_C1[s])))
        .collect();
    let tints = [1.0, 0.75, 0.5, 0.3, 0.15, 0.05];
    let mut colors = Vec::new();
    for i in 0..24 {
        let s = i % n;
        colors.push(format!("/S{s} cs {} scn", tints[(i / n) % tints.len()]));
    }
    let mut content = grid(&colors);
    // Overlaps of spot inks (knockout without overprint) over a process one.
    content.push_str("0.2 0.1 0 0 k 5 5 50 30 re f\n");
    for s in 0..n {
        content.push_str(&format!(
            "/S{s} cs 0.8 scn {} {} 30 20 re f\n",
            10 + 8 * s,
            30 + 4 * s
        ));
    }
    kp(&content, &spaces, Vec::new())
}

fn kp_cases() -> Vec<(String, Vec<u8>)> {
    let mut cases: Vec<(String, Vec<u8>)> = vec![
        (
            "КП-process".into(),
            kp(&random_cmyk(0x5121_0001), &[], Vec::new()),
        ),
        (
            "КП-process_b".into(),
            kp(&random_cmyk(0x5121_0002), &[], Vec::new()),
        ),
    ];
    for n in 1..=8 {
        cases.push((format!("КП-spots{n}"), spots(n)));
    }
    // `All` over a process one; `Gold` is declared and does not paint: a free place, the common
    // buffer.
    cases.push((
        "КП-all".into(),
        kp(
            "0.6 0 0 0 k 10 10 50 50 re f\n/All cs 0.5 scn 30 20 60 40 re f\n",
            &[
                ("Gold".into(), cmyk_sep("Gold", "0 0.2 0.9 0.1")),
                ("All".into(), cmyk_sep("All", "1 1 1 1")),
            ],
            Vec::new(),
        ),
    ));
    cases.push((
        "КП-none".into(),
        kp(
            "0 0.5 0 0 k 10 10 50 50 re f\n/N0 cs 1 scn 30 20 60 40 re f\n",
            &[("N0".into(), cmyk_sep("None", "1 0 0 0"))],
            Vec::new(),
        ),
    ));
    for (opm, gs) in [(0, "GS0"), (1, "GS1")] {
        cases.push((
            format!("КП-op_opm{opm}"),
            kp(
                &format!(
                    "0.8 0 0.3 0 k 10 10 60 40 re f\n/{gs} gs 0 0.7 0 0 k 30 20 60 40 re f\n\
                     0 0 0.4 0.2 k 50 5 30 30 re f\n"
                ),
                &[],
                Vec::new(),
            ),
        ));
    }
    cases.push((
        "КП-op_spot".into(),
        kp(
            "0.5 0.1 0 0.1 k 10 10 60 40 re f\n/GS0 gs /S0 cs 0.9 scn 30 20 60 40 re f\n\
             /S1 cs 0.6 scn 40 30 40 40 re f\n",
            &[
                ("S0".into(), cmyk_sep("Orange", SPOT_C1[0])),
                ("S1".into(), cmyk_sep("Teal", SPOT_C1[1])),
            ],
            Vec::new(),
        ),
    ));
    // DeviceN of two spot inks: a type 4 function (c, m, y, k) = (0.1·t1, 0.9·t2, 0.5·t1, 0).
    let tint = "{ exch dup 0.1 mul 3 1 roll 0.5 mul exch 0.9 mul exch 0 }";
    let dn_fn = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        tint.as_bytes(),
    );
    cases.push((
        "КП-devicen".into(),
        kp(
            "/DN cs 1 0 scn 10 10 40 40 re f\n/DN cs 0 1 scn 40 20 40 40 re f\n\
             /DN cs 0.6 0.3 scn 70 30 40 40 re f\n",
            &[(
                "DN".into(),
                "[/DeviceN [/Gold /Silver] /DeviceCMYK 5 0 R]".into(),
            )],
            vec![dn_fn],
        ),
    ));
    cases.push((
        "КП-devicen_process".into(),
        kp(
            "/DN cs 0.3 0.6 0.1 0.2 scn 10 10 60 40 re f\n/DN cs 0 0 1 0 scn 40 30 50 40 re f\n",
            &[(
                "DN".into(),
                "[/DeviceN [/Cyan /Magenta /Yellow /Black] /DeviceCMYK 5 0 R]".into(),
            )],
            vec![stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ }",
            )],
        ),
    ));
    let mut ramp = String::new();
    for i in 0..=23 {
        ramp.push_str(&format!(
            "/S0 cs {} scn {} 0 5 80 re f\n",
            fmt(f64::from(i) / 23.0),
            5 * i
        ));
    }
    cases.push((
        "КП-tints".into(),
        kp(
            &ramp,
            &[("S0".into(), cmyk_sep("Ramp", SPOT_C1[5]))],
            Vec::new(),
        ),
    ));
    let gray: Vec<String> = (0..24)
        .map(|i| format!("{} g", fmt(f64::from(i) / 23.0)))
        .collect();
    cases.push(("КП-gray".into(), kp(&grid(&gray), &[], Vec::new())));
    let mut rng = Lcg(0x5121_0003);
    let rgb: Vec<String> = (0..24)
        .map(|_| {
            let c: Vec<String> = (0..3).map(|_| rng.decimal(0.0, 1.0)).collect();
            format!("{} rg", c.join(" "))
        })
        .collect();
    cases.push(("КП-rgb".into(), kp(&grid(&rgb), &[], Vec::new())));
    cases.push((
        "КП-spot_gray_alt".into(),
        kp(
            "/S0 cs 1 scn 10 10 50 50 re f\n/S0 cs 0.4 scn 40 20 60 40 re f\n",
            &[("S0".into(), sep("Silver", "/DeviceGray", "1", "0.3"))],
            Vec::new(),
        ),
    ));
    cases.push((
        "КП-spot_lab_alt".into(),
        kp(
            "/S0 cs 1 scn 10 10 50 50 re f\n/S0 cs 0.5 scn 40 20 60 40 re f\n",
            &[(
                "S0".into(),
                sep(
                    "LabSpot",
                    "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]",
                    "100 0 0",
                    "50 60 40",
                ),
            )],
            Vec::new(),
        ),
    ));
    // Varnish: equivalent 0 — empty in the composite, ink in alpha.
    cases.push((
        "КП-spot_zero".into(),
        kp(
            "0 0 0 1 k 70 10 40 40 re f\n/V cs 1 scn 10 10 50 50 re f\n",
            &[("V".into(), cmyk_sep("Varnish", "0 0 0 0"))],
            Vec::new(),
        ),
    ));
    // A white fill is transparent (R5 item 6).
    cases.push((
        "КП-white".into(),
        kp(
            "1 g 0 0 120 80 re f\n0 0 0 0 k 5 5 30 30 re f\n0 0 0 1 k 50 20 40 40 re f\n",
            &[],
            Vec::new(),
        ),
    ));
    cases.push((
        "КП-spots_op".into(),
        kp(
            "/GS0 gs /S0 cs 0.7 scn 10 10 60 50 re f\n/S1 cs 0.5 scn 40 20 60 50 re f\n\
             0 0 0 0.3 k 20 40 80 20 re f\n",
            &[
                ("S0".into(), cmyk_sep("Red", SPOT_C1[0])),
                ("S1".into(), cmyk_sep("Blue", SPOT_C1[1])),
            ],
            Vec::new(),
        ),
    ));
    cases
}

/// Pages of only `DeviceCMYK` without overprint (R5 item 5).
const PLAIN_CMYK: [&str; 2] = ["КП-process", "КП-process_b"];

/// Where `png16m /simulate` differs from the `tiffsep` composite of gs itself (measurement
/// Z4b): the preview is compared with the `tiffsep` composite, here — only a count.
///
const SIMULATE_DIFFERS: [(&str, &str); 2] = [
    (
        "КП-rgb",
        "DeviceRGB: буфер /simulate получает CMYK иначе, чем пластины tiffsep",
    ),
    (
        "КП-spot_gray_alt",
        "плашка с запасным DeviceGray: перевод в буфере /simulate иначе, чем композит tiffsep",
    ),
];

fn options() -> PreviewOptions {
    let mut render = common::gs_options(72);
    render.profiles = Set::Gsref.render();
    PreviewOptions {
        render,
        antialias: false,
        transparent: true,
        keep_faint: false,
        target: None,
    }
}

fn own(pdf: &[u8]) -> Preview {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    preview(&doc, &page, &options()).expect("preview")
}

fn hex_hash(bytes: &[u8]) -> String {
    gsref::hex(&gsref::sha256(bytes))
}

fn composite_hash(w: u32, h: u32, cmyk: &[u8]) -> String {
    gsref::hex(&gsref::composite_hash(&gsref::Composite {
        width: w,
        height: h,
        cmyk: cmyk.to_vec(),
        colors: Vec::new(),
    }))
}

/// A file line: size, composite hash, alpha hash.
fn line_of(w: u32, h: u32, cmyk: &[u8], alpha: &[u8]) -> (String, String, String) {
    (
        format!("{w}x{h}"),
        composite_hash(w, h, cmyk),
        hex_hash(alpha),
    )
}

type Row = (String, String, String, String);

fn read_file() -> BTreeMap<String, Row> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let [name, sha, size, composite, alpha] = cols[..] else {
                panic!("line of {FILE}: {line}")
            };
            (
                name.to_string(),
                (
                    sha.to_string(),
                    size.to_string(),
                    composite.to_string(),
                    alpha.to_string(),
                ),
            )
        })
        .collect()
}

fn regen() -> bool {
    std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1")
}

#[test]
fn kp_family_is_complete() {
    let cases = kp_cases();
    assert!(cases.len() >= 20, "KP — {} cases", cases.len());
    let mut names: Vec<&String> = cases.iter().map(|(n, _)| n).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), cases.len(), "a repeated name");
}

/// Our composite and alpha of KP against the file (without gs).
#[test]
fn kp_hashes() {
    if regen() {
        eprintln!("kp_hashes: skipped — the file is being regenerated");
        return;
    }
    let file = read_file();
    let mut errors = Vec::new();
    for (name, pdf) in kp_cases() {
        let p = own(&pdf);
        let (size, composite, alpha) =
            line_of(p.width, p.height, &p.cmyk, p.alpha.as_deref().unwrap());
        let sha = hex_hash(&pdf);
        match file.get(&name) {
            None => errors.push(format!("{name}: no row; {HINT}")),
            Some((s, ..)) if *s != sha => errors.push(format!("{name}: вход изменился; {HINT}")),
            Some((_, fs, fc, fa)) => {
                if (fs, fc, fa) != (&size, &composite, &alpha) {
                    errors.push(format!("{name}: our own ≠ the file"));
                }
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// The reference recipe of the preview: the set's profiles and the engine's map of non-embedded
/// fonts for all devices — `png16m` has none by default (Hayro base), and the preview draws
/// non-embedded fonts by it (`crates/ifpdf-content/data/fontmap.txt`).
fn recipe(device: gsref::Device) -> gsref::Recipe {
    let mut r = gsref::Recipe::new(device, 72);
    r.profiles = Some(Set::Gsref.recipe());
    r.fonts = true;
    r
}

/// The preview RGB by the `gsref` side: the channel plane of `gsref` is 255 − v, as when reading
/// PNG (`gsref::read::png`).
fn rgb_rendered(w: u32, h: u32, rgb: &[u8]) -> gsref::Rendered {
    let channel = |k: usize, name: &[u8]| gsref::Plane {
        name: name.to_vec(),
        ink: gsref::Samples::U8(rgb.iter().skip(k).step_by(3).map(|v| 255 - v).collect()),
    };
    gsref::Rendered {
        width: w,
        height: h,
        bits: gsref::Bits::Eight,
        plates: Vec::new(),
        rgb: Some(vec![channel(0, b"R"), channel(1, b"G"), channel(2, b"B")]),
        composite: None,
    }
}

/// The RGB of the reference by pixels (the `gsref` plane is 255 − v).
fn rgb_of(r: &gsref::Rendered) -> Vec<u8> {
    let planes = r.rgb.as_ref().expect("reference RGB");
    let get = |k: usize| match &planes[k].ink {
        gsref::Samples::U8(v) => v.clone(),
        gsref::Samples::U16(_) => panic!("16 bit"),
    };
    let (r, g, b) = (get(0), get(1), get(2));
    r.iter()
        .zip(&g)
        .zip(&b)
        .flat_map(|((r, g), b)| [255 - r, 255 - g, 255 - b])
        .collect()
}

/// A4 with gs: the composite, alpha, the preview from the `tiffsep` composite, `png16m /simulate`
/// and a sanity check.
#[test]
fn kp_with_gs() {
    if !gs_ready("kp_with_gs") {
        assert!(!regen(), "regenerating the file — only with gs on macOS");
        return;
    }
    let cache = cache();
    let inputs = Temp::new("s121-kp");
    let file = read_file();
    let profiles = Set::Gsref.render();
    let mut errors = Vec::new();
    let mut lines = Vec::new();
    let mut simulate_stats = Vec::new();
    for (name, pdf) in kp_cases() {
        let input = input(&inputs.0, &name, &pdf);
        let mut fail = |e: String| errors.push(format!("{name}: {e}"));
        let (tiffsep, complaint) =
            gsref::reference_full(&cache, &input, 1, &recipe(gsref::Device::Tiffsep))
                .expect("tiffsep reference");
        if complaint {
            fail("gs complaint at tiffsep".into());
        }
        let theirs = tiffsep.composite.as_ref().expect("tiffsep composite");
        let (w, h) = (tiffsep.width, tiffsep.height);
        // gs alpha: at least one plate > 0.
        let area = (w * h) as usize;
        let mut alpha = vec![0u8; area];
        for plate in &tiffsep.plates {
            let gsref::Samples::U8(ink) = &plate.ink else {
                panic!("16 bit")
            };
            for (a, &v) in alpha.iter_mut().zip(ink) {
                if v > 0 {
                    *a = 255;
                }
            }
        }
        let p = own(&pdf);
        if (p.width, p.height) != (w, h) {
            fail(format!("размер {}x{} ≠ {w}x{h}", p.width, p.height));
            continue;
        }
        let diff = |a: &[u8], b: &[u8], n: usize| {
            a.chunks(n).zip(b.chunks(n)).filter(|(x, y)| x != y).count()
        };
        let d = diff(&p.cmyk, &theirs.cmyk, 4);
        if d > 0 {
            fail(format!("the composite ≠ tiffsep in {d} pixels"));
        }
        let own_alpha = p.alpha.clone().unwrap();
        let d = diff(&own_alpha, &alpha, 1);
        if d > 0 {
            fail(format!("the alpha ≠ the tiffsep plates in {d} pixels"));
        }
        if own_alpha.iter().any(|&a| a != 0 && a != 255) {
            fail("alpha without antialiasing — neither 0 nor 255".into());
        }
        let from_gs = srgb_from_composite(&theirs.cmyk, &profiles).unwrap();
        let d = diff(&p.rgb, &from_gs, 3);
        if d > 0 {
            fail(format!(
                "the preview ≠ sRGB of the tiffsep composite in {d} pixels"
            ));
        }
        // `png16m /simulate` — classes (R5 item 4; Z4: process ±1).
        let mut sim = recipe(gsref::Device::Png16m);
        sim.simulate = true;
        let (png, complaint) = gsref::reference(&cache, &input, 1, &sim).expect("png16m reference");
        if complaint {
            fail("gs complaint at png16m".into());
        }
        let results = gsref::compare(
            &rgb_rendered(w, h, &p.rgb),
            &png,
            &gsref::Thresholds::default(),
        );
        let verdict = results.verdict();
        let unit = results.units.first();
        let differs = SIMULATE_DIFFERS.iter().find(|(n, _)| *n == name);
        simulate_stats.push(format!(
            "{name}: png16m /simulate — {} (отличий {}, округление {}, сдвиг {}, настоящих {} \
             до {}){}",
            verdict.russian(),
            unit.map_or(0, |u| u.diff),
            unit.map_or(0, |u| u.rounding),
            unit.map_or(0, |u| u.shift),
            unit.map_or(0, |u| u.real),
            unit.map_or(0, |u| u.real_maxd),
            differs
                .map(|(_, why)| format!("; {why}"))
                .unwrap_or_default()
        ));
        if verdict < gsref::Verdict::Tolerance && differs.is_none() {
            fail(format!("png16m /simulate: {}", verdict.russian()));
        }
        // The sanity check (R5 item 5): `png16m` by default — not more than ±2.
        if PLAIN_CMYK.contains(&name.as_str()) {
            let (plain, _) = gsref::reference(&cache, &input, 1, &recipe(gsref::Device::Png16m))
                .expect("png16m reference");
            let worst = rgb_of(&plain)
                .iter()
                .zip(&p.rgb)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            simulate_stats.push(format!("{name}: png16m by default — up to ±{worst}"));
            if worst > 2 {
                fail(format!("png16m by default: difference {worst} > 2"));
            }
        }
        let sha = hex_hash(&pdf);
        let (size, composite, alpha_hash) = line_of(w, h, &theirs.cmyk, &alpha);
        if !regen() {
            match file.get(&name) {
                None => fail(format!("no row; {HINT}")),
                Some((s, ..)) if *s != sha => fail(format!("вход изменился; {HINT}")),
                Some((_, fs, fc, fa)) if (fs, fc, fa) != (&size, &composite, &alpha_hash) => {
                    fail(format!("gs reference ≠ file; {HINT}"))
                }
                _ => {}
            }
        }
        lines.push(format!("{name}\t{sha}\t{size}\t{composite}\t{alpha_hash}"));
    }
    if regen() {
        let mut text = String::from(
            "# КП: имя\tsha256 входа\tразмер\tхеш композита tiffsep\t\
             sha256 альфы «пластина tiffsep > 0». Пересчёт — только из эталонов gs.\n",
        );
        for line in &lines {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("{FILE} regenerated");
    }
    for line in &simulate_stats {
        eprintln!("{line}");
    }
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    assert!(
        errors.is_empty(),
        "KP with gs{kept}:\n{}",
        errors.join("\n")
    );
    eprintln!("KP with gs: {} of {}", lines.len(), lines.len());
}

// ---------- composite: without an equivalent, free places ----------

fn plane(name: &str, samples: Vec<u8>, equivalent: Option<[u16; 4]>) -> Plane {
    Plane {
        name: Name::new(name),
        samples: Samples::U8(samples),
        equivalent,
    }
}

/// R5 item 2: a plane without an equivalent ('draft') does not enter the composite — a warning; the
/// common buffer of free places does not enter the composite. Alpha sees both.
#[test]
fn left_out_of_composite() {
    let cyan = vec![0, 255, 128, 0];
    let mut planes = vec![plane("Cyan", cyan.clone(), Some([FULL, 0, 0, 0]))];
    for (name, e) in [
        ("Magenta", [0, FULL, 0, 0]),
        ("Yellow", [0, 0, FULL, 0]),
        ("Black", [0, 0, 0, FULL]),
    ] {
        planes.push(plane(name, vec![0; 4], Some(e)));
    }
    planes.push(plane("Gold", vec![0, 0, 200, 90], None));
    let plates = Plates {
        width: 4,
        height: 1,
        bits: Bits::Eight,
        planes,
        capacity: 2,
        free: 1,
        shared: Some(Samples::U8(vec![60, 0, 0, 0])),
    };
    let out = compose(&plates, 1, 4, 1, true);
    let want: Vec<u8> = cyan.iter().flat_map(|&c| [c, 0, 0, 0]).collect();
    assert_eq!(out.cmyk, want);
    assert_eq!(out.alpha.as_deref(), Some(&[255, 255, 255, 255][..]));
    let codes: Vec<&str> = out.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["preview.equivalent"]);
}

// ---------- PNG and JPEG ----------

fn chunks(png: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let mut out = Vec::new();
    let mut pos = 8;
    while pos + 8 <= png.len() {
        let n = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = png[pos + 4..pos + 8].try_into().unwrap();
        out.push((kind, png[pos + 8..pos + 8 + n].to_vec()));
        pos += 12 + n;
    }
    out
}

/// R5 item 7: the PNG decompresses to the same bytes (RGB and RGBA); `pHYs` by ppi, without `tIME`
/// and text; two runs are byte for byte equal.
#[test]
fn png_decodes_to_same_bytes() {
    let pdf = kp_cases().remove(0).1;
    let with_alpha = own(&pdf);
    let mut opaque = with_alpha.clone();
    opaque.alpha = None;
    for (p, channels) in [(&opaque, 3usize), (&with_alpha, 4)] {
        let bytes = p.png(72).unwrap();
        let mut fresh = own(&pdf);
        if channels == 3 {
            fresh.alpha = None;
        }
        assert_eq!(bytes, fresh.png(72).unwrap(), "two runs");
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes.clone()));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (p.width, p.height));
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        let want: Vec<u8> = match &p.alpha {
            None => p.rgb.clone(),
            Some(a) => p
                .rgb
                .chunks(3)
                .zip(a)
                .flat_map(|(rgb, &a)| [rgb[0], rgb[1], rgb[2], a])
                .collect(),
        };
        assert_eq!(buf.len(), want.len());
        assert_eq!(buf, want, "{channels} channels");
        let kinds: Vec<[u8; 4]> = chunks(&bytes).into_iter().map(|(k, _)| k).collect();
        for banned in [b"tIME", b"tEXt", b"zTXt", b"iTXt", b"gAMA", b"iCCP"] {
            assert!(
                !kinds.contains(banned),
                "{}",
                String::from_utf8_lossy(banned)
            );
        }
        let phys = chunks(&bytes)
            .into_iter()
            .find(|(k, _)| k == b"pHYs")
            .expect("pHYs")
            .1;
        let ppm = (72u32 * 10_000 + 127) / 254;
        let mut want_phys = ppm.to_be_bytes().to_vec();
        want_phys.extend_from_slice(&ppm.to_be_bytes());
        want_phys.push(1);
        assert_eq!(phys, want_phys);
    }
}

/// R5 item 7: JPEG — a direct call of `ifpdf_jpeg::encode` (RGB, `S420`); with alpha — a refusal.
#[test]
fn jpeg_is_direct_encode() {
    let pdf = kp_cases().remove(0).1;
    let mut p = own(&pdf);
    assert!(p.jpeg(72, 75).is_err());
    p.alpha = None;
    let direct = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: p.width,
            height: p.height,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &p.rgb,
        },
        &ifpdf_jpeg::EncodeOptions {
            quality: 75,
            subsampling: ifpdf_jpeg::Subsampling::S420,
            ycc: None,
            ppi: Some(72),
        },
    )
    .unwrap();
    assert_eq!(p.jpeg(72, 75).unwrap(), direct);
}
