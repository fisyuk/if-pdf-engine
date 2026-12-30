//! `pdfwrite -sColorConversionStrategy=CMYK -dKPreserve=1|2`. Expectations: the written colour
//! data are K only, and the output rendered by the engine (`pamcmyk32`, 72 ppi, without
//! `-sOutputICCProfile`, so DeviceCMYK goes as written) equals at the probes the render of gs
//! 10.08.0 `pdfwrite` with the same keys, ±1; the other keys by relations between runs.
//!
//!
//!

mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{dir, open};
use ifpdf::{GsEnv, run};
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Dict, Document, Object};

const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const CGATS: &str = "ifpdf-color/tests/fixtures/CGATS001Compat-v2-micro.icc";
const CMYK: &str = "-sColorConversionStrategy=CMYK";
const OUTPUT: &str = "-sOutputICCProfile={iso}";

/// Probes of `kp_pdfwrite.json` (x, y in pixels at 72 ppi).
const PROBES: [(usize, usize); 2] = [(25, 50), (75, 50)];

/// gs 10.08.0 `pw1` = `pw2` at the probes (C, M, Y, K), «measure kp_pdfwrite»; `None`
/// — not gated here (`sh`, `spot` at x = 75: numbers in step 4).
const GS: [(&str, [Option<[u8; 4]>; 2]); 5] = [
    ("vec", [Some([0, 0, 0, 255]), Some([0, 0, 0, 139])]),
    ("idx", [Some([0, 0, 0, 255]), Some([0, 0, 0, 139])]),
    ("img", [Some([0, 0, 0, 255]), Some([0, 0, 0, 140])]),
    ("sh", [None, None]),
    ("spot", [Some([0, 0, 0, 255]), None]),
];

struct Ran {
    code: i32,
    err: String,
}

/// Path of a repository file from `crates/`.
fn repo(rel: &str) -> String {
    format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"))
}

/// `gs -q <args>` in process; `{d}` is the test folder, `{iso}` the output profile `P`.
fn gs(d: &Path, args: &[&str]) -> Ran {
    let dir = d.to_str().expect("UTF-8 path");
    let all: Vec<OsString> = args
        .iter()
        .map(|a| OsString::from(a.replace("{d}", dir).replace("{iso}", &repo(ISO))))
        .collect();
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

/// `pdfwrite` of `{d}/in.pdf` into `{d}/out.pdf` with `args`: the output bytes, or the code
/// and the error text.
fn pdfwrite(d: &Path, input: &[u8], args: &[&str]) -> Result<Vec<u8>, (i32, String)> {
    std::fs::write(d.join("in.pdf"), input).expect("input");
    let _ = std::fs::remove_file(d.join("out.pdf"));
    let mut all = vec!["-q", "-sDEVICE=pdfwrite", "-o", "{d}/out.pdf"];
    all.extend_from_slice(args);
    all.push("{d}/in.pdf");
    let r = gs(d, &all);
    if r.code == 0 {
        Ok(std::fs::read(d.join("out.pdf")).expect("output"))
    } else {
        assert!(
            !d.join("out.pdf").exists(),
            "{args:?}: a file on code {}",
            r.code
        );
        Err((r.code, r.err))
    }
}

/// The engine's `pamcmyk32` of `pdf` at 72 ppi without an output profile: the probes.
fn render(d: &Path, pdf: &[u8]) -> [[u8; 4]; 2] {
    std::fs::write(d.join("render.pdf"), pdf).expect("render input");
    let r = gs(
        d,
        &[
            "-q",
            "-sDEVICE=pamcmyk32",
            "-r72",
            "-o",
            "{d}/render.pam",
            "{d}/render.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let bytes = std::fs::read(d.join("render.pam")).expect("pam");
    let end = bytes
        .windows(7)
        .position(|w| w == b"ENDHDR\n")
        .expect("PAM header")
        + 7;
    let head = String::from_utf8_lossy(&bytes[..end]);
    let width: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("WIDTH "))
        .and_then(|w| w.trim().parse().ok())
        .expect("WIDTH");
    assert_eq!(width, 100, "100 pt at 72 ppi");
    PROBES.map(|(x, y)| {
        let at = end + (y * width + x) * 4;
        [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
    })
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    common::stream_bytes(dict, data)
}

/// A page of `kp_pdfwrite_gen.py`: 100 × 100 pt, `/C0` ICCBased over CGATS (object 5, here
/// not compressed), `spaces` and `resources` beside it, `extra` from object 6.
fn case_pdf(content: &str, resources: &str, extra: Vec<Vec<u8>>, spaces: &str) -> Vec<u8> {
    let icc = std::fs::read(repo(CGATS)).expect("CGATS");
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources \
             << /ColorSpace << /C0 [/ICCBased 5 0 R] {spaces} >> {resources} >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
        stream("/N 4", &icc),
    ];
    objects.extend(extra);
    common::raw(&objects)
}

/// The five pages by name.
fn input(case: &str) -> Vec<u8> {
    match case {
        "vec" => case_pdf(
            "/C0 cs 0 0 0 1 sc 0 0 50 100 re f 0 0 0 0.5 sc 50 0 50 100 re f",
            "",
            vec![],
            "",
        ),
        "img" => case_pdf(
            "q 100 0 0 100 0 0 cm /Im Do Q",
            "/XObject << /Im 6 0 R >>",
            vec![stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace [/ICCBased 5 0 R]",
                &[0, 0, 0, 255, 0, 0, 0, 128],
            )],
            "",
        ),
        "sh" => case_pdf(
            "0 0 100 100 re W n /Sh sh",
            "/Shading << /Sh 6 0 R >>",
            vec![
                b"<< /ShadingType 2 /ColorSpace [/ICCBased 5 0 R] /Coords [0 0 100 0] \
                  /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] \
                  /C0 [0 0 0 1] /C1 [0 0 0 0.5] /N 1 >> >>"
                    .to_vec(),
            ],
            "",
        ),
        "idx" => case_pdf(
            "/I0 cs 0 sc 0 0 50 100 re f 1 sc 50 0 50 100 re f",
            "",
            vec![],
            "/I0 [/Indexed [/ICCBased 5 0 R] 1 <000000FF00000080>]",
        ),
        "spot" => case_pdf(
            "/S0 cs 1 sc 0 0 50 100 re f 0.5 sc 50 0 50 100 re f",
            "",
            vec![],
            "/S0 [/Separation /Spot [/ICCBased 5 0 R] << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>]",
        ),
        other => panic!("case {other}"),
    }
}

fn number(o: &Object) -> f64 {
    match o {
        Object::Int(i) => *i as f64,
        Object::Real(r) => r.value(),
        other => panic!("not a number: {other:?}"),
    }
}

fn numbers(o: Option<&Object>) -> Vec<f64> {
    match o {
        Some(Object::Array(a)) => a.iter().map(number).collect(),
        other => panic!("not an array: {other:?}"),
    }
}

/// A value with references resolved: an object, or a stream (dictionary, decoded data).
enum Val {
    Obj(Object),
    Stream(Dict, Vec<u8>),
}

fn get(doc: &Document, o: &Object) -> Val {
    match o {
        Object::Ref(id) => {
            let parsed = doc.get(*id).expect("get").expect("object");
            match &parsed.body {
                Body::Object(o) => get(doc, o),
                Body::Stream(s) => {
                    let budget = 1 << 26;
                    let mut out = Vec::new();
                    doc.decode(s, budget, &mut Work::new(budget), |b| {
                        out.extend_from_slice(b)
                    })
                    .expect("decode");
                    Val::Stream(s.dict.clone(), out)
                }
            }
        }
        other => Val::Obj(other.clone()),
    }
}

fn obj(doc: &Document, o: &Object) -> Object {
    match get(doc, o) {
        Val::Obj(o) => o,
        Val::Stream(..) => panic!("a stream where an object was expected"),
    }
}

/// The page resource `/<category> /<name>`.
fn resource(doc: &Document, category: &[u8], name: &[u8]) -> Object {
    let page = doc.page(1).expect("page").expect("page");
    let resources = obj(doc, page.dict().get(b"Resources").expect("/Resources"));
    let entries = obj(
        doc,
        resources
            .as_dict()
            .and_then(|r| r.get(category))
            .expect("category"),
    );
    entries
        .as_dict()
        .and_then(|e| e.get(name))
        .cloned()
        .expect("entry")
}

/// The output values of a function at its written points (type 2: `C0`, `C1`; type 0: every
/// sample through `/Decode`; type 3: those of its functions), each split into tuples of `n`.
fn function_values(doc: &Document, f: &Object, n: usize) -> Vec<Vec<f64>> {
    let (dict, data) = match get(doc, f) {
        Val::Obj(Object::Dict(d)) => (d, None),
        Val::Stream(d, data) => (d, Some(data)),
        Val::Obj(other) => panic!("function {other:?}"),
    };
    match dict.get(b"FunctionType").and_then(Object::as_int) {
        Some(2) => [b"C0".as_slice(), b"C1"]
            .iter()
            .map(|k| numbers(dict.get(k)))
            .inspect(|v| assert_eq!(v.len(), n))
            .collect(),
        Some(0) => {
            let data = data.expect("type 0 is a stream");
            let range = numbers(dict.get(b"Range"));
            let decode = dict
                .get(b"Decode")
                .map_or(range.clone(), |d| numbers(Some(d)));
            assert_eq!(decode.len(), 2 * n);
            let bits = dict.get(b"BitsPerSample").and_then(Object::as_int);
            let samples: Vec<f64> = match bits {
                Some(8) => data.iter().map(|&b| f64::from(b) / 255.0).collect(),
                Some(16) => data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| f64::from(u16::from_be_bytes(*c)) / 65535.0)
                    .collect(),
                other => panic!("BitsPerSample {other:?}"),
            };
            samples
                .chunks_exact(n)
                .map(|s| {
                    s.iter()
                        .enumerate()
                        .map(|(i, v)| decode[2 * i] + v * (decode[2 * i + 1] - decode[2 * i]))
                        .collect()
                })
                .collect()
        }
        Some(3) => match dict.get(b"Functions") {
            Some(Object::Array(fs)) => fs.iter().flat_map(|f| function_values(doc, f, n)).collect(),
            other => panic!("/Functions {other:?}"),
        },
        other => panic!("FunctionType {other:?}"),
    }
}

/// 8-bit CMYK samples as tuples (0…1).
fn tuples(data: &[u8]) -> Vec<Vec<f64>> {
    assert_eq!(data.len() % 4, 0, "whole CMYK samples");
    data.as_chunks::<4>()
        .0
        .iter()
        .map(|c| c.iter().map(|&b| f64::from(b) / 255.0).collect())
        .collect()
}

/// The colour data the output writes for `case`, as CMYK tuples (0…1).
fn written(case: &str, pdf: &[u8]) -> Vec<Vec<f64>> {
    let doc = open(pdf);
    let cmyk = |o: &Object| assert_eq!(o.as_name(), Some(b"DeviceCMYK".as_slice()), "{o:?}");
    match case {
        "vec" => {
            let page = doc.page(1).expect("page").expect("page");
            let ops = operators(&doc, OpTarget::Page(&page)).expect("operators");
            ops.iter()
                .filter(|op| matches!(&op.name[..], b"k" | b"K" | b"sc" | b"scn" | b"SC" | b"SCN"))
                .map(|op| op.operands.iter().map(number).collect::<Vec<_>>())
                .inspect(|v| assert_eq!(v.len(), 4, "{v:?}"))
                .collect()
        }
        "idx" => {
            let Object::Array(space) = obj(&doc, &resource(&doc, b"ColorSpace", b"I0")) else {
                panic!("Indexed array");
            };
            cmyk(&obj(&doc, &space[1]));
            let table = match get(&doc, &space[3]) {
                Val::Obj(Object::Str(s)) => s,
                Val::Stream(_, data) => data,
                Val::Obj(other) => panic!("lookup {other:?}"),
            };
            assert_eq!(table.len(), 8);
            tuples(&table)
        }
        "img" => {
            let Val::Stream(dict, data) = get(&doc, &resource(&doc, b"XObject", b"Im")) else {
                panic!("image stream");
            };
            cmyk(dict.get(b"ColorSpace").expect("/ColorSpace"));
            assert_eq!(
                dict.get(b"BitsPerComponent").and_then(Object::as_int),
                Some(8)
            );
            tuples(&data)
        }
        "sh" => {
            let sh = resource(&doc, b"Shading", b"Sh");
            let dict = match get(&doc, &sh) {
                Val::Obj(Object::Dict(d)) | Val::Stream(d, _) => d,
                Val::Obj(other) => panic!("shading {other:?}"),
            };
            cmyk(&obj(&doc, dict.get(b"ColorSpace").expect("/ColorSpace")));
            function_values(&doc, dict.get(b"Function").expect("/Function"), 4)
        }
        "spot" => {
            let Object::Array(space) = obj(&doc, &resource(&doc, b"ColorSpace", b"S0")) else {
                panic!("Separation array");
            };
            cmyk(&obj(&doc, &space[2]));
            function_values(&doc, &space[3], 4)
        }
        other => panic!("case {other}"),
    }
}

/// `=CMYK -sOutputICCProfile=P -dKPreserve=1` and `=2`: K only in the written data of every
/// kind; the engine's render at the probes = gs's `pw1` = `pw2` ±1 where gated, K only
/// elsewhere; the key acts (the output differs from that without it).
#[test]
fn kpreserve_keeps_k_in_every_kind() {
    let d = dir("pdfwrite_kpreserve_kinds");
    for (case, expected) in GS {
        let doc = input(case);
        let plain = pdfwrite(&d, &doc, &[CMYK, OUTPUT]).expect("without the key");
        for value in ["-dKPreserve=1", "-dKPreserve=2"] {
            let out = pdfwrite(&d, &doc, &[CMYK, OUTPUT, value])
                .unwrap_or_else(|e| panic!("{case} {value}: {e:?}"));
            assert_ne!(out, plain, "{case} {value}: the key acts");
            let data = written(case, &out);
            assert!(!data.is_empty(), "{case} {value}");
            for v in &data {
                assert_eq!(&v[..3], &[0.0; 3], "{case} {value}: {data:?}");
            }
            let pixels = render(&d, &out);
            for ((pixel, gs), (x, _)) in pixels.iter().zip(expected).zip(PROBES) {
                assert_eq!(&pixel[..3], &[0; 3], "{case} {value} x = {x}: {pixel:?}");
                assert!(pixel[3] > 0, "{case} {value} x = {x}: {pixel:?}");
                if let Some(gs) = gs {
                    let diff = pixel.iter().zip(gs).map(|(a, b)| a.abs_diff(b)).max();
                    assert!(
                        diff <= Some(1),
                        "{case} {value} x = {x}: {pixel:?} against gs {gs:?}"
                    );
                }
            }
            eprintln!("{case} {value}: {pixels:?}");
        }
    }
}

/// The last value counts; `-dRenderIntent=3` turns the modes off: the same outcome as
/// without the key.
#[test]
fn kpreserve_last_value_and_absolute_intent() {
    let d = dir("pdfwrite_kpreserve_last");
    for case in ["vec", "img", "spot"] {
        let doc = input(case);
        let plain = pdfwrite(&d, &doc, &[CMYK, OUTPUT]);
        assert!(plain.is_ok(), "{case}: {plain:?}");
        let last = pdfwrite(&d, &doc, &[CMYK, OUTPUT, "-dKPreserve=1", "-dKPreserve=0"]);
        assert_eq!(last, plain, "{case}: 1 then 0");
        let absolute = pdfwrite(&d, &doc, &[CMYK, OUTPUT, "-dRenderIntent=3"]);
        let with_key = pdfwrite(
            &d,
            &doc,
            &[CMYK, OUTPUT, "-dRenderIntent=3", "-dKPreserve=1"],
        );
        assert_eq!(with_key, absolute, "{case}: -dRenderIntent=3");
        let kept = pdfwrite(&d, &doc, &[CMYK, OUTPUT, "-dKPreserve=0", "-dKPreserve=2"]);
        assert_ne!(kept, plain, "{case}: 0 then 2");
    }
}

/// `=RGB` and no strategy: the key changes nothing (the same bytes or the same refusal);
/// `=Gray` is a row of `pdfwrite_transform.rs`.
#[test]
fn kpreserve_without_cmyk_no_effect() {
    let d = dir("pdfwrite_kpreserve_other");
    let doc = input("vec");
    for strategy in [&["-sColorConversionStrategy=RGB"][..], &[]] {
        let plain = pdfwrite(&d, &doc, strategy);
        for value in ["-dKPreserve=1", "-dKPreserve=2"] {
            let args = [strategy, &[value]].concat();
            assert_eq!(pdfwrite(&d, &doc, &args), plain, "{args:?}");
        }
    }
}

/// Beside `-dBlackVector` the key acts on a shading, which the black step leaves: its data are those
/// of the key alone (gs: measure `gs_black`). The image is in `pdfwrite_black.rs`.
#[test]
fn kpreserve_beside_black_paint() {
    let d = dir("pdfwrite_kpreserve_black");
    let doc = input("sh");
    let data = |args: &[&str]| {
        let args = [&[CMYK, OUTPUT], args].concat();
        let out = pdfwrite(&d, &doc, &args).unwrap_or_else(|e| panic!("{args:?}: {e:?}"));
        written("sh", &out)
    };
    let black = data(&["-dBlackVector"]);
    for value in ["-dKPreserve=1", "-dKPreserve=2"] {
        let both = data(&["-dBlackVector", value]);
        assert_eq!(both, data(&[value]), "{value}");
        assert_ne!(both, black, "{value}: the key acts");
    }
}
