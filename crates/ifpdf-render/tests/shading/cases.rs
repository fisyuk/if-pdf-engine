//! The A3 cases of S1-19: `research/26` §17 (types 2 and 3) follow the legend of §17, the `sha` of
//! the §17 row is a check of the build (R15); own families are below.

use crate::common::{Pdf, stream};

/// The expectation of a case.
#[derive(Clone, Debug)]
pub enum Expect {
    /// 'Matched' with gs.
    Match,
    /// A `NotReady` refusal, the task label is in the list.
    NotReady(&'static str),
    /// By the standard against gs (decision of 2026-11-29): inside `window` (pixels `[x0, y0, x1,
    /// y1)`) as gs on `equivalent`, where gs draws by the standard; outside, as gs on the case
    /// itself.
    Standard {
        equivalent: Vec<u8>,
        window: [u32; 4],
    },
    /// Families: 'matched'; if the own render writes `pdf.by_standard`, by the standard, without a
    /// comparison with gs (the file holds the own hash with the size `std`).
    MatchOrStandard,
    /// Types 1, 4–7 (brief R12, A3): 'matched' or 'matched within tolerance' in the 'smooth colour'
    /// class with the side's mask M; `twin` is the same geometry with solid colours (against gs:
    /// 'matched'), `blank` is the same page without shading (M in gs is the pixels where the gs
    /// page of the twin differs from it; the side's M must equal it). The file holds the own hash
    /// of the plates, the mask and the twin: `smooth:<plates>:<mask>:<twin>`.
    Smooth { twin: Vec<u8>, blank: Vec<u8> },
    /// Types 1, 4–7 'by the standard' (brief S1-28, R4: Lab and ICC wider than the encoding): like
    /// [`Expect::Smooth`], but the reference is gs on `equivalent` (a twin where the output is
    /// limited and gs does not wrap); in the file, as for [`Expect::Smooth`].
    SmoothStandard {
        equivalent: Vec<u8>,
        twin: Vec<u8>,
        blank: Vec<u8>,
    },
    /// Types 1, 4–7: like [`Expect::Smooth`], but where the own render writes `pdf.by_standard` (gs
    /// colour errors at the ends of the lists, `research/26` §20.4 item 4, we do not repeat them),
    /// the size in the file is `std`, and a difference from gs is allowed only in the jobs
    /// `allowed` (device, ppi) from the measurement; in the others it is a stand error (brief
    /// S1-28: cases where a trial repeat of the gs error gives 'matched', `measurements.md` §8, §9;
    /// diff review, item 4).
    SmoothOrStandard {
        twin: Vec<u8>,
        blank: Vec<u8>,
        allowed: Vec<(&'static str, u32)>,
    },
    /// A gs complaint kind (R8, 'Ilya') whose shading is left out with its record since S1-263 P5
    /// (the ruling on its step 4 stop, option A): a gap where gs draws, named in its `result.md`.
    /// The file holds the own hash; the render keeps a record, and the gs reference differs.
    LeftOut,
}

impl Expect {
    /// The label of a refusal of the normal mode.
    pub fn not_ready(&self) -> Option<&'static str> {
        match self {
            Expect::NotReady(label) => Some(label),
            _ => None,
        }
    }

    /// The twin and the page without shading, if the job is compared by 'smooth colour'.
    pub fn smooth(&self, draft: bool) -> Option<(&[u8], &[u8])> {
        match self {
            Expect::Smooth { twin, blank }
            | Expect::SmoothStandard { twin, blank, .. }
            | Expect::SmoothOrStandard { twin, blank, .. }
                if !draft =>
            {
                Some((twin, blank))
            }
            _ => None,
        }
    }
}

/// The `Expect::Standard` window over the whole page at any resolution.
pub const WHOLE: [u32; 4] = [0, 0, u32::MAX, u32::MAX];

#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub pdf: Vec<u8>,
    pub ppis: Vec<u32>,
    pub expect: Expect,
    /// The warning that the own render must have (a code).
    pub warning: Option<&'static str>,
    /// Check of the build (§17): the plate and the first 12 characters of the sha256 of the
    /// colourant by rows.
    pub built: Option<(&'static str, &'static str)>,
    /// The 'draft' is compared with gs (brief A3: the R8 kinds and the R11 branch (b)) by separate
    /// jobs `<name>:draft`.
    pub draft: bool,
    /// At 16 bits (`psdcmyk16`): `NotReady` with this label instead of the expectation `expect`.
    /// Now it is set for no case: S1-30 removed the 16-bit label of the compositor of S1-20 (R8);
    /// the compositor draws at 16 bits too.
    pub sixteen: Option<&'static str>,
}

// ---------- legend §17 ----------

pub const F01: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>";
pub const FN2: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 2 >>";
pub const FN05: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 0.5 >>";
pub const FL: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [.2 0 0 0] /C1 [.8 0 0 0] /N 1 >>";
pub const FST: &str = "<< /FunctionType 3 /Domain [0 1] /Functions [\
    << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.9 0 0 0] /N 1 >> \
    << /FunctionType 2 /Domain [0 1] /C0 [0.9 0 0 0] /C1 [0.1 0 0 0] /N 1 >>] \
    /Bounds [0.37] /Encode [0 1 0 1] >>";
pub const FD: &str = "<< /FunctionType 2 /Domain [0 10] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>";
pub const FS1: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>";
pub const FM: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 .2 0 0] /C1 [0 .8 0 0] /N 1 >>";
pub const SEP: &str = "[/Separation /Spot1 /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
    /C0 [0 0 0 0] /C1 [0 .5 1 0] /N 1 >>]";

/// Type 0 of cases 8, 15: one output with four components.
fn sampled_one() -> Vec<u8> {
    stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [5] /BitsPerSample 8",
        &[0, 255, 64, 200, 30],
    )
}

fn s3(size: u32, c: &[u8]) -> Vec<u8> {
    let data: Vec<u8> = c.iter().flat_map(|&v| [v, 0, 0, 0]).collect();
    stream(
        &format!(
            "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [{size}] /BitsPerSample 8"
        ),
        &data,
    )
}

fn calc(program: &str) -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    )
}

const ST3: &str = "<< /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [\
    << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.196078 0 0 0] /N 1 >> \
    << /FunctionType 2 /Domain [0 1] /C0 [0.196078 0 0 0] /C1 [1 0 0 0] /N 1 >>] >>";
const P3: &str = "{ dup 0.5 lt { 2 mul 0.196078 mul } { 0.5 sub 2 mul 0.803922 mul 0.196078 add } ifelse 0 0 0 }";
const PSQ: &str = "{ dup mul 0 0 0 }";

/// Axial: `T2 [coords] E[extend] F=…` and the other keys.
pub fn t2(space: &str, coords: &str, extend: &str, function: &str, extra: &str) -> String {
    format!(
        "<< /ShadingType 2 /ColorSpace {space} /Coords [{coords}] /Extend [{extend}] \
         /Function {function}{extra} >>"
    )
}

/// Radial.
pub fn t3(space: &str, coords: &str, extend: &str, function: &str, extra: &str) -> String {
    format!(
        "<< /ShadingType 3 /ColorSpace {space} /Coords [{coords}] /Extend [{extend}] \
         /Function {function}{extra} >>"
    )
}

/// A §17 page: `MediaBox`, the environment + `/Sh0 sh` (if the environment has no drawing of its
/// own), the shading is object 5, then `objects`.
pub fn sh_page(media: &str, env: &str, shading: &str, objects: Vec<Vec<u8>>, ext: &str) -> Vec<u8> {
    let content = if env.contains(" f") || env.contains(" S") || env.ends_with("sh") {
        env.to_string()
    } else if env.is_empty() {
        "/Sh0 sh".to_string()
    } else {
        format!("{env} /Sh0 sh")
    };
    let mut pdf = Pdf::new(media, &content);
    pdf.resources = format!("/Shading << /Sh0 5 0 R >>{ext}");
    pdf.objects.push(shading.as_bytes().to_vec());
    pdf.objects.extend(objects);
    pdf.bytes()
}

/// A §17 pattern: the pattern is object 5, the shading is 6.
pub fn pattern_page(media: &str, content: &str, pattern_extra: &str, shading: &str) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = "/Pattern << /P0 5 0 R >>".into();
    pdf.objects
        .push(format!("<< /PatternType 2 /Shading 6 0 R{pattern_extra} >>").into_bytes());
    pdf.objects.push(shading.as_bytes().to_vec());
    pdf.bytes()
}

const MB: &str = "0 0 200 200";
const CMYK: &str = "/DeviceCMYK";

fn case(n: u32, ppi: u32, pdf: Vec<u8>, plate: &'static str, sha: &'static str) -> Case {
    Case {
        name: format!("r26-{n:03}"),
        pdf,
        ppis: vec![ppi],
        expect: Expect::Match,
        warning: None,
        built: Some((plate, sha)),
        sixteen: None,
        draft: false,
    }
}

/// A refusal; for a gs complaint (R8, 'Ilya') the 'draft' is compared with gs.
fn not_ready(mut c: Case, label: &'static str) -> Case {
    c.expect = Expect::NotReady(label);
    c.draft = label == "Ilya";
    c
}

/// The §17 cases of types 2 and 3 (brief A3): 1–73, 113–121, 123, 125–133, 135–165.
pub fn research26() -> Vec<Case> {
    let mut out = Vec::new();
    let s2 = |coords: &str, ext: &str, f: &str| t2(CMYK, coords, ext, f, "");
    let s3x = |coords: &str, ext: &str, f: &str| t3(CMYK, coords, ext, f, "");
    let page = |shading: String| sh_page(MB, "", &shading, Vec::new(), "");
    let env = |e: &str, shading: String| sh_page(MB, e, &shading, Vec::new(), "");
    let s1 = |sm: &str| format!(" /ExtGState << /S1 << {sm} >> >>");
    let with_s1 = |sm: &str, shading: String| sh_page(MB, "/S1 gs", &shading, Vec::new(), &s1(sm));
    let ff = "false false";
    // 1–4
    for (n, ppi, sha) in [
        (1, 72, "993287d03081"),
        (2, 150, "3b50b7842599"),
        (3, 300, "78c6566c770c"),
        (4, 600, "d2c7f1dd16cb"),
    ] {
        out.push(case(n, ppi, page(s2("0 0 200 0", ff, F01)), "Cyan", sha));
    }
    for (n, ppi, sha, coords, f) in [
        (5, 72, "4b3ddc41eed1", "0 0 200 0", FN2),
        (6, 72, "327adf12c6d0", "10 0 190 0", FN05),
        (7, 72, "15f4883911cd", "10 0 190 0", FST),
        (9, 72, "7b1c365d0b03", "0 50 0 150", FL),
        (10, 72, "dd13b52e5935", "0 0 200 200", FN2),
        (11, 72, "84405a764aee", "190 10 30 150", FN2),
        (12, 300, "fc92e84b34bf", "0 0 200 0", FN2),
        (13, 300, "839e4bda293c", "10 0 190 0", FN05),
        (14, 300, "02981d095847", "10 0 190 0", FST),
        (16, 300, "202a15feb847", "0 50 0 150", FL),
        (17, 300, "5a18562d0a1f", "0 0 200 200", FN2),
        (18, 300, "79e6fe3de810", "190 10 30 150", FN2),
        (19, 72, "4f95be2e38bc", "50.3 0 150.6 0", FL),
        (20, 72, "6040cecb9fee", "50 0 150 0", FL),
        (21, 72, "e758bf4e1f93", "50.5 0 150.5 0", FL),
        (22, 72, "d750722046e6", "49.9 0 150.1 0", FL),
        (31, 300, "2b82e856651a", "200 0 0 0", FN2),
        (46, 300, "b3ea564280b3", "-900 0 1100 0", FN2),
    ] {
        out.push(case(n, ppi, page(s2(coords, ff, f)), "Cyan", sha));
    }
    // 8, 15: a table function with one output is a gs complaint (R8).
    for (n, ppi, sha) in [(8, 72, "e7e2dcff542d"), (15, 300, "90a7ff19515b")] {
        let pdf = sh_page(
            MB,
            "",
            &s2("10 0 190 0", ff, "6 0 R"),
            vec![sampled_one()],
            "",
        );
        out.push(not_ready(case(n, ppi, pdf, "Cyan", sha), "Ilya"));
    }
    for (n, ppi, sha, coords, e) in [
        (23, 72, "d5ce99f108ca", "50 0 150 0", "true true"),
        (24, 300, "47898232265e", "50 50 150 150", "true true"),
        (25, 72, "868fbae05a30", "50 0 150 0", "true false"),
        (26, 300, "aeb63985f31e", "50 50 150 150", "true false"),
        (27, 72, "084baa0d3098", "50 0 150 0", "false true"),
        (28, 300, "5d081eae157e", "50 50 150 150", "false true"),
    ] {
        out.push(case(n, ppi, page(s2(coords, e, FL)), "Cyan", sha));
    }
    out.push(case(
        29,
        72,
        page(t2(CMYK, "0 0 200 0", ff, FD, " /Domain [0 10]")),
        "Cyan",
        "3a733b86b788",
    ));
    out.push(case(
        30,
        72,
        page(t2(CMYK, "0 0 200 0", ff, FD, " /Domain [2 8]")),
        "Cyan",
        "e2ce7238a89a",
    ));
    out.push(case(
        32,
        72,
        page(s2("100 100 100 100", "true true", FL)),
        "Cyan",
        "e7e2dcff542d",
    ));
    out.push(case(
        33,
        72,
        page(s2("100 100 100 100", ff, FL)),
        "Cyan",
        "e7e2dcff542d",
    ));
    out.push(case(
        34,
        300,
        env("30 40 140 120 re W n", s2("0 0 200 0", ff, FN2)),
        "Cyan",
        "980ff3aeff7e",
    ));
    out.push(case(
        35,
        300,
        env(
            "119.272 18.521 17.613 12.551 re W n",
            s2("16.313 84.238 -42.643 251.196", "true true", F01),
        ),
        "Cyan",
        "90a7ff19515b",
    ));
    out.push(case(
        36,
        72,
        env("2 0 0 1 0 0 cm", s2("0 0 100 0", ff, FL)),
        "Cyan",
        "67adae97244f",
    ));
    out.push(case(
        37,
        72,
        env("0 1 -1 0 200 0 cm", s2("0 0 200 0", ff, FN2)),
        "Cyan",
        "3ded02fe716b",
    ));
    out.push(case(
        38,
        72,
        sh_page(
            "100 100 300 300",
            "",
            &s2("100 0 300 0", ff, FN2),
            Vec::new(),
            "",
        ),
        "Cyan",
        "4b3ddc41eed1",
    ));
    out.push(case(
        39,
        150,
        sh_page("0 0 200 100", "", &s2("0 0 200 0", ff, FN2), Vec::new(), ""),
        "Cyan",
        "ea9a63f42857",
    ));
    out.push(case(
        40,
        72,
        page(t2(CMYK, "0 0 200 0", ff, FL, " /BBox [50.3 60 150.6 140]")),
        "Cyan",
        "5996c29bc8a8",
    ));
    out.push(case(
        41,
        72,
        page(t2(CMYK, "0 0 200 0", ff, FN2, " /AntiAlias true")),
        "Cyan",
        "4b3ddc41eed1",
    ));
    out.push(case(
        42,
        72,
        page(t2(CMYK, "50 0 150 0", ff, FL, " /Background [0 1 0 0]")),
        "Magenta",
        "e7e2dcff542d",
    ));
    out.push(case(
        43,
        72,
        with_s1("/SM 0.2", s2("0 0 200 0", ff, FN2)),
        "Cyan",
        "d04661ed6ba5",
    ));
    out.push(case(
        44,
        72,
        with_s1("/SM 0.001", s2("0 0 200 0", ff, FN2)),
        "Cyan",
        "562db1af7838",
    ));
    out.push(case(
        45,
        300,
        with_s1("/FL 20", s2("0 0 200 200", ff, FN2)),
        "Cyan",
        "5a18562d0a1f",
    ));
    // Type 3.
    for (n, ppi, sha, coords, e, f) in [
        (47, 72, "765924298911", "100 100 0 100 100 90", ff, F01),
        (48, 72, "2bacafa45e83", "100 100 20 100 100 90", ff, FN2),
        (
            49,
            72,
            "9d374ab0e208",
            "80 100 10 110 100 70",
            "true true",
            FL,
        ),
        (
            50,
            72,
            "e65b4f934e89",
            "50 100 10 140 100 40",
            "true true",
            FL,
        ),
        (51, 300, "f2428c2e23ad", "100 100 0 100 100 90", ff, F01),
        (52, 300, "4e11003a459b", "100 100 20 100 100 90", ff, FN2),
        (
            53,
            300,
            "4e53254b4522",
            "80 100 10 110 100 70",
            "true true",
            FL,
        ),
        (
            54,
            300,
            "326c423c7c4a",
            "50 100 10 140 100 40",
            "true true",
            FL,
        ),
        (55, 72, "f6ba7dac1626", "100.4 100 0 100.4 100 50.3", ff, FL),
        (56, 72, "b065202aff47", "100 100 0 100 100 50", ff, FL),
        (
            57,
            72,
            "c5e02ccc2f7e",
            "100 100 0 100 100 50",
            "false true",
            FL,
        ),
        (58, 72, "6fc810fc47b1", "100 100 50 100 100 20", ff, FL),
        (
            59,
            72,
            "14c776cff446",
            "100 100 50 100 100 20",
            "true true",
            FL,
        ),
        (
            60,
            72,
            "e7e2dcff542d",
            "100 100 0 100 100 0",
            "true true",
            FL,
        ),
        (
            61,
            72,
            "e7e2dcff542d",
            "50 100 0 150 100 0",
            "true true",
            FL,
        ),
        (62, 72, "b118437baf5a", "50 100 30 150 100 30", ff, FL),
        (
            63,
            72,
            "423b3b481d68",
            "50 100 30 150 100 30",
            "true true",
            FL,
        ),
        (
            64,
            72,
            "a87482f8382d",
            "100 100 30 100 100 30",
            "true true",
            FL,
        ),
        (
            67,
            72,
            "329a5727ad4e",
            "60 100 10 100 100 60",
            "true true",
            FL,
        ),
        (
            68,
            72,
            "e418ae2a0989",
            "60 100 10 120 100 70",
            "true true",
            FL,
        ),
        (
            69,
            72,
            "5e501a4a4770",
            "70 100 0 110 100 60",
            "true true",
            FL,
        ),
        (70, 150, "e657b98d8449", "-100 100 0 -100 100 400", ff, FN2),
    ] {
        out.push(case(n, ppi, page(s3x(coords, e, f)), "Cyan", sha));
    }
    for (n, coords) in [
        (65, "100 100 -20 100 100 50"),
        (66, "100 100 20 100 100 -50"),
    ] {
        out.push(not_ready(
            case(n, 72, page(s3x(coords, ff, FL)), "Cyan", "e7e2dcff542d"),
            "Ilya",
        ));
    }
    out.push(case(
        71,
        72,
        page(t3(CMYK, "100 100 0 100 100 90", ff, FD, " /Domain [0 10]")),
        "Cyan",
        "572651de4ec9",
    ));
    out.push(case(
        72,
        300,
        env("40 40 80 120 re W n", s3x("100 100 0 100 100 90", ff, FN2)),
        "Cyan",
        "ac0047279662",
    ));
    out.push(case(
        73,
        72,
        page(t3(SEP, "100 100 0 100 100 90", ff, FS1, "")),
        "Spot1",
        "765924298911",
    ));
    // Patterns.
    out.push(case(
        113,
        72,
        pattern_page(
            MB,
            "/Pattern cs /P0 scn 20 20 160 160 re f",
            "",
            &s2("0 0 100 0", ff, FL),
        ),
        "Cyan",
        "6b362793c2d4",
    ));
    out.push(case(
        114,
        72,
        pattern_page(
            MB,
            "/Pattern cs /P0 scn 0 0 200 200 re f",
            " /Matrix [2 0 0 1 10 0]",
            &s2("0 0 100 0", ff, FL),
        ),
        "Cyan",
        "cbd44de290f8",
    ));
    out.push(case(
        115,
        72,
        pattern_page(
            MB,
            "2 0 0 1 0 0 cm /Pattern cs /P0 scn 0 0 100 200 re f",
            "",
            &s2("0 0 100 0", ff, FL),
        ),
        "Cyan",
        "35613ad2e3ee",
    ));
    out.push(case(
        116,
        72,
        pattern_page(
            MB,
            "/Pattern cs /P0 scn 20 20 160 160 re f",
            "",
            &t2(CMYK, "50 0 150 0", ff, FL, " /Background [0 1 0 0]"),
        ),
        "Magenta",
        "5f718f39532f",
    ));
    out.push(case(
        117,
        72,
        pattern_page(
            MB,
            "/Pattern cs /P0 scn 0 0 200 200 re f",
            " /Matrix [1 0 0 1 20 0]",
            &t2(CMYK, "0 0 200 0", ff, FL, " /BBox [50.3 60 150.6 140]"),
        ),
        "Cyan",
        "d664574648b1",
    ));
    out.push(case(
        118,
        300,
        pattern_page(
            MB,
            "/Pattern cs /P0 scn 20.7 30.2 100.1 120.6 re f",
            "",
            &s2("0 0 200 0", "true true", FL),
        ),
        "Cyan",
        "5cb37d5db941",
    ));
    out.push(case(
        119,
        72,
        pattern_page(
            MB,
            "/Pattern cs /P0 scn 20 20 160 160 re 60 60 80 80 re f*",
            "",
            &s2("0 0 200 0", "true true", FL),
        ),
        "Cyan",
        "b009ebf090db",
    ));
    // Stroking with a shading pattern: the stroke area of S1-24 (`stroke_area`) is the area of the
    // pattern (§3.4; the coordinator's addition of 2026-11-28).
    out.push(case(
        120,
        72,
        pattern_page(
            MB,
            "/Pattern CS /P0 SCN 10 w 20 100 m 180 120 l S",
            "",
            &s2("0 0 200 0", "true true", FL),
        ),
        "Cyan",
        "cbeb251a0f03",
    ));
    out.push(case(
        121,
        300,
        pattern_page(
            MB,
            "/Pattern cs /P0 scn 10 10 180 180 re f",
            "",
            &s3x("100 100 0 100 100 90", ff, FN2),
        ),
        "Cyan",
        "ac60e8d5a17a",
    ));
    out.push(case(
        123,
        72,
        env(
            "100 100 m 150 100 l 150 150 100 150 100 100 c h W n",
            s2("0 0 200 0", ff, FL),
        ),
        "Cyan",
        "1ea8030507ac",
    ));
    out.push(case(
        125,
        72,
        env(
            "20 20 160 160 re 60 60 80 80 re W* n",
            s2("0 0 200 0", ff, FL),
        ),
        "Cyan",
        "b009ebf090db",
    ));
    out.push(case(
        126,
        300,
        env(
            "20 20 160 160 re W n 50 0 100 200 re W n",
            s2("0 0 200 0", ff, FN2),
        ),
        "Cyan",
        "519dc50eeed1",
    ));
    let op1 = " /ExtGState << /OP1 << /OP true /op true /OPM 1 >> >>";
    out.push(case(
        127,
        72,
        sh_page(
            MB,
            "1 0 0 0 k 0 0 200 200 re f /OP1 gs /Sh0 sh",
            &s2("0 0 200 0", ff, FM),
            Vec::new(),
            op1,
        ),
        "Cyan",
        "e7e2dcff542d",
    ));
    out.push(case(
        128,
        72,
        sh_page(
            MB,
            "1 0 0 0 k 0 0 200 200 re f /OP1 gs /Sh0 sh",
            &t2(SEP, "0 0 200 0", ff, FS1, ""),
            Vec::new(),
            op1,
        ),
        "Cyan",
        "e2ce7238a89a",
    ));
    out.push(case(
        129,
        72,
        sh_page(
            MB,
            "1 0 0 0 k 0 0 200 200 re f /Sh0 sh",
            &t2(SEP, "0 0 200 0", ff, FS1, ""),
            Vec::new(),
            "",
        ),
        "Spot1",
        "993287d03081",
    ));
    out.push(case(
        130,
        72,
        sh_page(
            MB,
            "",
            &t2(
                "[/DeviceN [/Spot1 /Spot2] /DeviceCMYK 6 0 R]",
                "0 0 200 0",
                ff,
                "<< /FunctionType 2 /Domain [0 1] /C0 [0 1] /C1 [1 0] /N 2 >>",
                "",
            ),
            vec![stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ pop pop 0 0 0 0 }",
            )],
            "",
        ),
        "Spot2",
        "e85d38483211",
    ));
    let rgb = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";
    out.push(case(
        131,
        72,
        page(t2("/DeviceRGB", "0 0 200 0", ff, rgb, "")),
        "Yellow",
        "caaf3de420bc",
    ));
    let lab = "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]";
    let labf = "<< /FunctionType 2 /Domain [0 1] /C0 [90 -60 40] /C1 [30 60 -40] /N 1 >>";
    // The R11 branch (a) is lifted (S1-28 R4): L-r1.
    out.push(case(
        132,
        72,
        page(t2(lab, "0 0 200 0", ff, labf, "")),
        "Magenta",
        "021a16e279ef",
    ));
    let gray = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    out.push(case(
        133,
        72,
        page(t2("/DeviceGray", "0 0 200 0", ff, gray, "")),
        "Black",
        "993287d03081",
    ));
    // Second pass.
    let six = |f: Vec<u8>, sm: Option<&str>, ppi: u32| {
        let (e, x) = match sm {
            Some(sm) => ("/S1 gs", s1(sm)),
            None => ("", String::new()),
        };
        let _ = ppi;
        sh_page(MB, e, &t2(CMYK, "0 0 200 0", ff, "6 0 R", ""), vec![f], &x)
    };
    out.push(case(
        135,
        72,
        six(s3(3, &[0, 50, 255]), None, 72),
        "Cyan",
        "9db48ac07ced",
    ));
    out.push(case(
        136,
        72,
        six(s3(3, &[0, 50, 255]), Some("/SM 0.2"), 72),
        "Cyan",
        "993287d03081",
    ));
    out.push(case(
        137,
        72,
        with_s1("/SM 0.2", s2("0 0 200 0", ff, ST3)),
        "Cyan",
        "9db48ac07ced",
    ));
    out.push(case(
        138,
        72,
        six(calc(P3), None, 72),
        "Cyan",
        "9c25c26c8bd1",
    ));
    out.push(case(
        139,
        72,
        six(calc(P3), Some("/SM 0.2"), 72),
        "Cyan",
        "2269dc5664c6",
    ));
    out.push(case(
        140,
        72,
        six(calc(PSQ), None, 72),
        "Cyan",
        "c02dd34e9846",
    ));
    out.push(case(
        141,
        72,
        six(calc(PSQ), Some("/SM 0.2"), 72),
        "Cyan",
        "da9a6e6f5270",
    ));
    out.push(case(
        142,
        300,
        six(calc(PSQ), None, 300),
        "Cyan",
        "cae280c22840",
    ));
    out.push(case(
        143,
        72,
        six(s3(4, &[0, 255, 128, 0]), None, 72),
        "Cyan",
        "fa12c772f313",
    ));
    out.push(case(
        144,
        72,
        six(s3(4, &[0, 255, 128, 0]), Some("/SM 0.2"), 72),
        "Cyan",
        "9ee5111e78ce",
    ));
    out.push(case(
        145,
        300,
        six(s3(4, &[0, 255, 128, 0]), None, 300),
        "Cyan",
        "d46c48e4791c",
    ));
    // 146–148: `/No` instead of `/Spot1` (A3): a colourant not on the device (`unavailable` of the
    // set, S1-50 Ts5a) goes through the alternate.
    let tt = |n: u32| {
        format!(
            "[/Separation /No /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N {n} >>]"
        )
    };
    let f1 = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>";
    out.push(nobuild(case(
        146,
        72,
        page(t2(&tt(2), "0 0 200 0", ff, f1, "")),
        "Cyan",
        "4b3ddc41eed1",
    )));
    out.push(nobuild(case(
        147,
        72,
        with_s1("/SM 0.2", t2(&tt(2), "0 0 200 0", ff, f1, "")),
        "Cyan",
        "d04661ed6ba5",
    )));
    out.push(nobuild(case(
        148,
        72,
        page(t2(&tt(1), "0 0 200 0", ff, f1, "")),
        "Cyan",
        "993287d03081",
    )));
    out.push(case(
        149,
        72,
        with_s1("/SM 0.2", t2("/DeviceRGB", "0 0 200 0", ff, rgb, "")),
        "Cyan",
        "55725cf5277b",
    ));
    out.push(case(
        150,
        72,
        with_s1("/SM 0.2", t2(lab, "0 0 200 0", ff, labf, "")),
        "Magenta",
        "4f1161a81756",
    ));
    out.push(case(
        151,
        72,
        with_s1("/SM 0.2", t2("/DeviceGray", "0 0 200 0", ff, gray, "")),
        "Black",
        "993287d03081",
    ));
    out.push(case(
        152,
        72,
        env("95 95 10 10 re W n", s3x("100 100 50 100 100 1000", ff, FL)),
        "Cyan",
        "903d26504042",
    ));
    out.push(case(
        153,
        72,
        env(
            "95 95 10 10 re W n",
            s3x("100 100 50 100 100 1000", "true false", FL),
        ),
        "Cyan",
        "903d26504042",
    ));
    out.push(case(
        154,
        72,
        env("140 140 10 10 re W n", s3x("100 100 10 100 100 50", ff, FL)),
        "Cyan",
        "ac6775450980",
    ));
    out.push(case(
        155,
        72,
        env("140 140 25 25 re W n", s3x("100 100 10 100 100 50", ff, FL)),
        "Cyan",
        "e7e2dcff542d",
    ));
    out.push(case(
        156,
        72,
        env("160 95 10 10 re W n", s3x("100 100 10 100 100 50", ff, FL)),
        "Cyan",
        "e7e2dcff542d",
    ));
    out.push(case(
        157,
        72,
        env(
            "160 95 10 10 re W n",
            s3x("100 100 10 100 100 50", "false true", FL),
        ),
        "Cyan",
        "1d59546ba2d0",
    ));
    out.push(case(
        158,
        72,
        env("150 95 10 10 re W n", s3x("100 100 0 100 100 400", ff, FN2)),
        "Cyan",
        "35d49c54a857",
    ));
    out.push(case(
        159,
        72,
        env("150 0 10 200 re W n", s3x("100 100 0 100 100 400", ff, FN2)),
        "Cyan",
        "2f4008ec4c49",
    ));
    out.push(case(
        160,
        72,
        page(s3x("70 70 10 100 100 52.4264069", "false true", FL)),
        "Cyan",
        "956c99993fe2",
    ));
    out.push(case(
        161,
        72,
        sh_page(
            "0 0 60 920",
            "",
            &s3x("30 900 20 38.66025 905 10", "true false", FL),
            Vec::new(),
            "",
        ),
        "Cyan",
        "2500acb4326d",
    ));
    out.push(not_ready(
        case(
            162,
            72,
            page(t3(
                CMYK,
                "100 100 0 100 100 90",
                ff,
                FL,
                " /Domain [0.5 0.5]",
            )),
            "Cyan",
            "e7e2dcff542d",
        ),
        "Ilya",
    ));
    out.push(case(
        163,
        72,
        page(t2(CMYK, "0 0 200 0", ff, FL, " /Domain [0.5 0.5]")),
        "Cyan",
        "47d0e665d5b2",
    ));
    out.push(not_ready(
        case(
            164,
            72,
            page(t2(CMYK, "0 0 200 0", ff, FL, " /Domain [0 2]")),
            "Cyan",
            "e7e2dcff542d",
        ),
        "Ilya",
    ));
    let bad = format!(
        "<< /FunctionType 3 /Domain [0 1] /Functions [{F01} {F01}] /Bounds [0.5] /Encode [0 2 0 1] >>"
    );
    out.push(not_ready(
        case(
            165,
            72,
            page(s2("0 0 200 0", ff, &bad)),
            "Cyan",
            "e7e2dcff542d",
        ),
        "Ilya",
    ));
    // R7 and the decision of 2026-11-29 'The standard is stronger than gs' (`measurements.md` §9).
    for c in &mut out {
        match c.name.as_str() {
            "r26-032" | "r26-033" | "r26-064" => c.warning = Some("pdf.gs_reading"),
            "r26-152" => {
                c.expect = Expect::Standard {
                    equivalent: page(s3x("100 100 50 100 100 1000", ff, FL)),
                    window: [95, 95, 105, 105],
                };
                c.warning = Some("pdf.by_standard");
            }
            "r26-154" => {
                c.expect = Expect::Standard {
                    equivalent: page(s3x("100 100 10 100 100 50", ff, FL)),
                    window: [140, 50, 150, 60],
                };
                c.warning = Some("pdf.by_standard");
            }
            "r26-161" => {
                c.expect = Expect::Standard {
                    equivalent: sh_page(
                        "0 -100 60 920",
                        "",
                        &s3x("30 900 20 38.66025 905 10", "true false", FL),
                        Vec::new(),
                        "",
                    ),
                    window: [0, 0, 60, 920],
                };
                c.warning = Some("pdf.by_standard");
            }
            _ => {}
        }
    }
    out
}

/// Cases 146–148 were removed by the describer with `-dMaxSpots=0`: the check of the build is not
/// here.
fn nobuild(mut c: Case) -> Case {
    c.built = None;
    c
}

/// §7.6 (huge coordinates; measurement in `research/26` §7.6): a CTM with large mutually cancelling
/// terms; the summands of §1.1 are outside `fixed`, the sum is on the page. Outside the A3 stand
/// until the describer has analysed the measurement (`measurements.md` §11).
#[allow(dead_code)]
pub fn far() -> Vec<Case> {
    let list: [(&str, &str, &str, &str); 4] = [
        ("1000000 0 -1000000 1 0 0 cm", "0 0 0 200", "true true", ""),
        (
            "1000000 0 -1000000 1 0 0 cm",
            "0 50 0 150",
            "false false",
            "20 30 100 120 re W n ",
        ),
        (
            "1000000 1000000 -1000000 -999999 0 0 cm",
            "0 0 0 200",
            "true true",
            "",
        ),
        (
            "1000000 1000000 -1000000 -999999 0 0 cm",
            "0 20 0 180",
            "false true",
            "35.5 10 120 150.25 re W n ",
        ),
    ];
    list.iter()
        .enumerate()
        .map(|(i, &(cm, coords, extend, clip))| Case {
            name: format!("s76-{:03}", i + 1),
            pdf: sh_page(
                MB,
                &format!("{clip}{cm} /Sh0 sh"),
                &t2(CMYK, coords, extend, FL, ""),
                Vec::new(),
                "",
            ),
            ppis: vec![72],
            expect: Expect::Match,
            warning: None,
            built: None,
            sixteen: None,
            draft: false,
        })
        .collect()
}

/// Cases of the third round of the describer (`research/26` §20; the coordinator's decisions on
/// it):
/// - `fl-001`: §19.2 item 2 (row wedges v = 0, 3), the input of §20.7 item 1: nested circles with
///   `/FL 10`;
/// - `rot-004`, `rot-010`: a CTM rotation with division down to the pixel (§19.9, §20.2), shortened
///   repeats of pages 556–559 of the corpus (`method/a4_rotated.py` v4 and v10, 300 ppi).
pub fn third_round() -> Vec<Case> {
    let plain = |name: &str, pdf: Vec<u8>, ppi: u32| Case {
        name: name.into(),
        pdf,
        ppis: vec![ppi],
        expect: Expect::Match,
        warning: None,
        built: None,
        sixteen: None,
        draft: false,
    };
    let fl = sh_page(
        MB,
        "/S1 gs",
        &t3(
            CMYK,
            "100 100 20 100 100 95",
            "false false",
            "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0 0 0] /N 1 >>",
            "",
        ),
        Vec::new(),
        " /ExtGState << /S1 << /FL 10 >> >>",
    );
    // A rounded rectangle 242 × 48 pt filled with a type 2 pattern with a rotated `/Matrix`; the
    // function is type 4: division down to the pixel.
    let rounded = "q /Pattern cs /P1 scn\n\
        10.956997 48 m 231.042999 48 l \
        237.094391 48 242 43.094383 242 37.043003 c 242 10.956997 l \
        242 4.905617 237.094391 0 231.042999 0 c 10.956997 0 l \
        4.905615 0 0 4.905617 0 10.956997 c 0 37.043003 l \
        0 43.094383 4.905615 48 10.956997 48 c h f Q";
    let rotated = |coords: &str, matrix: &str| {
        let mut pdf = Pdf::new("0 0 242 48", rounded);
        pdf.resources = format!(
            "/Pattern << /P1 << /Type /Pattern /PatternType 2 /Matrix [{matrix}] /Shading \
             << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [{coords}] /Domain [0 1] \
             /Extend [true true] /Function 5 0 R >> >> >>"
        );
        pdf.objects.push(stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 1 exch sub dup 0.2 mul exch 0.1 mul 0 0 }",
        ));
        pdf.bytes()
    };
    vec![
        plain("fl-001", fl, 72),
        plain(
            "rot-004",
            rotated(
                "0 0 1 0",
                "29.701689 -25.031977 25.031977 29.701689 -34.055412 25.90378",
            ),
            300,
        ),
        plain(
            "rot-010",
            rotated("0 0 160 0", "0.764323 -0.644155 0.644155 0.764323 20 30"),
            300,
        ),
        order3_small(),
    ]
}

/// `/Order 3` with `/Size [3]` (repeated diff review of part 2, item 4): by the standard (ISO
/// 32000-1 §7.10.2) it does not apply, the function is linear; gs computes a cubic. The twin is the
/// same function with `/Order 1`.
fn order3_small() -> Case {
    let function = |order: &str| {
        stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [3] \
                 /BitsPerSample 8{order}"
            ),
            &[0, 255, 0, 0, 200, 0, 60, 0, 30, 0, 255, 0],
        )
    };
    let shading = t2(CMYK, "10 0 190 0", "true true", "6 0 R", "");
    let page = |order: &str| sh_page(MB, "", &shading, vec![function(order)], "");
    Case {
        name: "o3-001".into(),
        pdf: page(" /Order 3"),
        ppis: vec![72, 300],
        expect: Expect::Standard {
            equivalent: page(""),
            window: WHOLE,
        },
        warning: Some("pdf.by_standard"),
        built: None,
        sixteen: None,
        draft: false,
    }
}

pub fn all() -> Vec<Case> {
    let mut out = research26();
    out.extend(third_round());
    out
}

/// The start of a shading pattern (brief S1-73 P1, T3; scenes s1–s3 are
/// `docs/tasks/S1-73/method/s173_syn.py`, a page of 100 × 100 pt, 72 ppi): the intent of the
/// pattern is taken from the start of the frame where it is set as a colour (ISO 32000-2 §8.7.4.1,
/// Table 75); for `sh` it is the current state. 'Matched' with gs.
pub fn starts() -> Vec<Case> {
    const MEDIA: &str = "0 0 100 100";
    let sh = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << \
              /FunctionType 2 /Domain [0 1] /C0 [0.2 0.6 0.3] /C1 [0.2 0.6 0.3] /N 1 >> \
              /Extend [true true] >>";
    let pattern = format!("<< /PatternType 2 /Shading {sh} >>").into_bytes();
    let form = |res: &str, content: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {res} >>"),
            content.as_bytes(),
        )
    };
    let mut s1 = Pdf::new(
        MEDIA,
        "/AbsoluteColorimetric ri /Pattern cs /S scn 0 0 100 100 re f",
    );
    s1.resources = "/Pattern << /S 5 0 R >>".into();
    s1.objects.push(pattern.clone());
    let mut s2 = Pdf::new(MEDIA, "/AbsoluteColorimetric ri /Fm Do");
    s2.resources = "/XObject << /Fm 5 0 R >>".into();
    s2.objects.push(form(
        "/Pattern << /S 6 0 R >>",
        "/RelativeColorimetric ri /Pattern cs /S scn 0 0 100 100 re f",
    ));
    s2.objects.push(pattern);
    let mut s3 = Pdf::new(MEDIA, "/AbsoluteColorimetric ri /Fm Do");
    s3.resources = "/Shading << /S 5 0 R >> /XObject << /Fm 6 0 R >>".into();
    s3.objects.push(sh.as_bytes().to_vec());
    s3.objects.push(form(
        "/Shading << /S 5 0 R >>",
        "/RelativeColorimetric ri /S sh",
    ));
    [("s1", s1), ("s2", s2), ("s3", s3)]
        .into_iter()
        .map(|(name, pdf)| Case {
            name: format!("start-{name}"),
            pdf: pdf.bytes(),
            ppis: vec![72],
            expect: Expect::Match,
            warning: None,
            built: None,
            draft: false,
            sixteen: None,
        })
        .collect()
}

/// Text with a shading pattern (brief S1-73 P2, step 1; scenes
/// `docs/tasks/S1-73/method/s173_p2.py`, `tests/fixtures/s173_p2/`; Helvetica 60 pt, 'HH', `3 w`,
/// Ph is an axial C 0 → 1). The area is as for a solid colour (T1), the layout box of the shading
/// is by the gs measurement (`measurements.md`, 'P2, step 1'): a5, h1, c2, e3 are 'matched' at 72
/// and 300 ppi. b3, b5 (`Tr` 2): fill and stroke by glyph (ISO 32000-2 §9.3.6, T2) are by the
/// standard, the own render writes `pdf.by_standard`; the gs mode = gs is
/// `text_pattern.rs::fill_stroke_gs_mode_is_gs`.
pub fn text_patterns() -> Vec<Case> {
    let scene = |name: &str| {
        let path = format!(
            "{}/tests/fixtures/s173_p2/{name}.pdf",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    [
        ("a5_shade", Expect::Match),
        ("h1_fill_shade", Expect::Match),
        ("c2_clipsh", Expect::Match),
        ("e3_op_shade", Expect::Match),
        ("b3_shade", Expect::MatchOrStandard),
        ("b5_shfill", Expect::MatchOrStandard),
        // The compositor (step 2, T4): the `S` path with `CA` 0.5 and 1, the `B` path with a K
        // fill.
        ("p2_path_shade_ca", Expect::Match),
        ("p3_path_shade_cmp", Expect::Match),
        // 72 ppi is by the standard by the stroke rule of S1-24 (Table 52 `/SA`), 300 is 'matched'.
        ("p4_path_B_shade", Expect::MatchOrStandard),
        // Text (T4): `CA` 0.5 with `Tr` 1; `Tr` 0 with `ca` 0.5; `TK` true with overlap; b3 in the
        // compositor (as b3 is by glyph, T2). f6 (`TK` false, overlap) is by the standard: the
        // glyphs are composited with each other (§9.3.8, T6).
        ("d3_shade_ca", Expect::Match),
        ("d5_fill_shade_ca", Expect::Match),
        ("f3_shade_tk", Expect::Match),
        ("f6_shade_nk", Expect::MatchOrStandard),
        ("p5_text_shade_cmp", Expect::MatchOrStandard),
        // `Tr` 2 in the implicit group §11.7.4.4 (`ca` = `CA` = 0.5) with a shading pattern
        // (brief S1-85, R4): one group per glyph by the standard (§9.3.6), per show in gs
        // mode (`text_pattern.rs::fill_stroke_gs_mode_is_gs`).
        ("d4_shade_ca2", Expect::MatchOrStandard),
        ("d6_shfill_ca", Expect::MatchOrStandard),
    ]
    .into_iter()
    .map(|(name, expect)| Case {
        name: format!("s173p2-{name}"),
        pdf: scene(name),
        ppis: vec![72, 300],
        expect,
        warning: None,
        built: None,
        draft: false,
        sixteen: None,
    })
    .collect()
}

/// Scenes of brief S1-85 (`docs/tasks/S1-85/method/`, `tests/fixtures/s185/`): a `B` with a
/// shading part in the implicit group §11.7.4.4 (left) beside its explicit twin (right), case
/// `<state>_<fill><stroke>` as in `fill_stroke_pattern.rs`. At 300 ppi: at 72 the solid twin
/// is "by the standard" by the stroke rule S1-24 (table 52 `/SA`). "Match"; SU by the
/// standard with the record of its solid twin (`ca` ≠ `CA` under a mask,
/// `FILL_STROKE_MASK_CA`).
pub fn fill_strokes() -> Vec<Case> {
    let scene = |name: &str| {
        let path = format!(
            "{}/tests/fixtures/s185/{name}.pdf",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    let mut names = Vec::new();
    for state in ["A", "U", "M", "O", "S", "SU", "SM", "G1", "G2"] {
        for pair in ["hK", "Ch", "hh"] {
            names.push(format!("{state}_{pair}"));
        }
    }
    for op in ["opb", "opE", "opJ"] {
        names.push(format!("{op}_hK"));
    }
    names
        .into_iter()
        .map(|name| Case {
            name: format!("s185-{name}"),
            pdf: scene(&name),
            ppis: vec![300],
            expect: if name.starts_with("SU_") {
                Expect::MatchOrStandard
            } else {
                Expect::Match
            },
            warning: None,
            built: None,
            draft: false,
            sixteen: None,
        })
        .collect()
}
