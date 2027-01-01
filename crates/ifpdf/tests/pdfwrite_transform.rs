//! `pdfwrite`, `-sColorConversionStrategy=Gray` and `=RGB` in gs mode: one road with the direct
//! `ifpdf_transform::run` (T1), key → `ColorTarget` field (T2), refusals (T3), PDF/X and PDF/A
//! claims (T4), annotations (T5), the table and determinism (T6).
//!
//!
//!

mod common;

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use common::{dir, open, raws};
use ifpdf::pdfwrite::keys::{KEYS, State};
use ifpdf::{GsEnv, run};
use ifpdf_color::Intent;
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Document, ObjId, Object, SaveOptions};
use ifpdf_transform::{
    Blend, ColorTarget, ImageEncode, InksScope, Limits, Model, OutputIntentRule, Overprint, Plan,
    Sources,
};

/// The outcome of an in-process run.
struct Ran {
    code: i32,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite -o {d}/out.pdf … {d}/in.pdf` in process; `{d}` is the test folder,
/// `{g18}`, `{wide}`, `{pso}` are the repository profiles.
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    let _ = std::fs::remove_file(d.join("out.pdf"));
    let dir = d.to_str().expect("UTF-8 path");
    let mut all = vec!["-q", "-sDEVICE=pdfwrite", "-o", "{d}/out.pdf"];
    all.extend_from_slice(args);
    all.push("{d}/in.pdf");
    let all: Vec<OsString> = all
        .iter()
        .map(|a| {
            OsString::from(
                a.replace("{d}", dir)
                    .replace("{g18}", &repo(G18))
                    .replace("{wide}", &repo(WIDE))
                    .replace("{pso}", &repo(PSO)),
            )
        })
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

const G18: &str = "ifpdf-transform/tests/data/s172_gray_g18.icc";
const WIDE: &str = "ifpdf-color/src/group/WideGamutCompat-v4.icc";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";

/// The repository file path from `crates/`.
fn repo(rel: &str) -> String {
    format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"))
}

fn bytes_of(rel: &str) -> Vec<u8> {
    let path = repo(rel);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A stream with the dictionary `dict` and the data `data`.
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// One page 20 × 20 pt: 1 — catalog (`catalog` beyond `/Pages`), 2 — pages, 3 —
/// the page (`resources`, `page` beyond them), 4 — content, then `extra` from number 5.
fn synth(content: &str, resources: &str, page: &str, catalog: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Contents 4 0 R /Resources << {resources} >> {page} >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend_from_slice(extra);
    ifpdf_cos::testing::document(&objects)
}

/// The T1 input: RGB, gray, CMYK and ICCBased (the built-in WideGamut, object 5) on a page with a
/// group `/CS /DeviceRGB`; a catalog intent with a CMYK profile (object 6).
fn t1_input() -> Vec<u8> {
    synth(
        "1 0 0 rg 0 0 4 4 re f 0.5 g 4 0 4 4 re f 0.1 0.2 0.3 0.4 k 8 0 4 4 re f \
         /CS0 cs 0.2 0.4 0.6 sc 12 0 4 4 re f",
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>",
        "/Group << /S /Transparency /CS /DeviceRGB >>",
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA) /DestOutputProfile 6 0 R >>]",
        &[
            stream("/N 3", &bytes_of(WIDE)),
            stream("/N 4", &bytes_of(PSO)),
        ],
    )
}

fn write(d: &Path, bytes: &[u8]) {
    std::fs::write(d.join("in.pdf"), bytes).expect("input");
}

fn output(d: &Path) -> Vec<u8> {
    std::fs::read(d.join("out.pdf")).expect("output")
}

/// The CLI output with the keys `args` over the input `input`: code 0.
fn converted(d: &Path, input: &[u8], args: &[&str]) -> Vec<u8> {
    write(d, input);
    let r = pdfwrite(d, args);
    assert_eq!(r.code, 0, "{args:?}: {}", r.err);
    output(d)
}

/// The built-in bytes `ifpdf_render::Profiles`, `bpc`, `Blend::Replace`, `Overprint::Visible`,
/// `Drop`, `Flate`, claim confirmation; `edit` is the key field.
///
fn target(model: Model, edit: impl FnOnce(&mut ColorTarget)) -> ColorTarget {
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let destination: Arc<[u8]> = Arc::from(match model {
        Model::Gray => b.gray,
        Model::Rgb => b.rgb,
        Model::Cmyk => b.output,
    });
    let sources = Sources::new(Arc::from(b.gray), Arc::from(b.rgb), Arc::from(b.cmyk));
    let mut t = ColorTarget::new(destination, sources);
    t.model = model;
    t.bpc = true;
    t.blend = Some(Blend::Replace);
    t.overprint = Overprint::Visible;
    t.output_intent = Some(OutputIntentRule::Drop);
    t.image_encode = Some(ImageEncode::Flate);
    t.claims_guarded = true;
    edit(&mut t);
    t
}

/// A direct `ifpdf_transform::run` on the input with the target `target`, the default write.
fn direct(input: &[u8], target: ColorTarget) -> Vec<u8> {
    let mut doc = open(input);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    ifpdf_transform::run(&mut doc, &plan, &Limits::default()).expect("run");
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        other => format!("{other:?}"),
    }
}

/// The operators of the decompressed content of page 1: `<operands> <name>`.
fn ops(bytes: &[u8]) -> Vec<String> {
    ops_of(bytes, 1)
}

/// [`ops`] of page `number`.
fn ops_of(bytes: &[u8], number: usize) -> Vec<String> {
    let doc = open(bytes);
    let page = doc.page(number).expect("page").expect("page");
    operators(&doc, OpTarget::Page(&page))
        .expect("operators")
        .iter()
        .map(|op| {
            let mut parts: Vec<String> = op.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&op.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

/// The decompressed stream data.
fn decoded(doc: &Document, s: &ifpdf_model::Stream) -> Vec<u8> {
    let budget = 1 << 26;
    let mut out = Vec::new();
    doc.decode(s, budget, &mut Work::new(budget), |b| {
        out.extend_from_slice(b)
    })
    .expect("decode");
    out
}

/// The dereferenced tree of a value: references expanded, streams — a dictionary without write keys
/// and the decompressed data; object numbers are not in the tree.
fn tree(doc: &Document, object: &Object, seen: &mut Vec<ObjId>) -> String {
    match object {
        Object::Ref(id) => {
            if seen.contains(id) {
                return "<cycle>".to_owned();
            }
            seen.push(*id);
            let parsed = doc.get(*id).expect("get");
            let text = match parsed.as_deref().map(|p| &p.body) {
                None => "null".to_owned(),
                Some(Body::Object(o)) => tree(doc, o, seen),
                Some(Body::Stream(s)) => {
                    let dict: Vec<String> = s
                        .dict
                        .iter()
                        .filter(|(k, _)| {
                            !matches!(k.as_bytes(), b"Length" | b"Filter" | b"DecodeParms")
                        })
                        .map(|(k, v)| {
                            format!("{} {}", show(&Object::Name(k.clone())), tree(doc, v, seen))
                        })
                        .collect();
                    format!("<<{}>> stream {:?}", dict.join(" "), decoded(doc, s))
                }
            };
            seen.pop();
            text
        }
        Object::Dict(d) => {
            let entries: Vec<String> = d
                .iter()
                .map(|(k, v)| format!("{} {}", show(&Object::Name(k.clone())), tree(doc, v, seen)))
                .collect();
            format!("<<{}>>", entries.join(" "))
        }
        Object::Array(a) => {
            let items: Vec<String> = a.iter().map(|o| tree(doc, o, seen)).collect();
            format!("[{}]", items.join(" "))
        }
        other => show(other),
    }
}

/// Page 1 for comparison: the content operators and the `/Resources`, `/Group` trees.
fn page(bytes: &[u8]) -> (Vec<String>, String, String) {
    let doc = open(bytes);
    let page = doc.page(1).expect("page").expect("page");
    let entry = |key: &[u8]| {
        page.dict()
            .get(key)
            .map(|o| tree(&doc, o, &mut Vec::new()))
            .unwrap_or_default()
    };
    (ops(bytes), entry(b"Resources"), entry(b"Group"))
}

/// The `/CS` of the page 1 group.
fn group_cs(bytes: &[u8]) -> String {
    page(bytes).2
}

/// T1. Both forms `=Gray` and `=RGB` — code 0, the page equals the direct `run`; no intents,
/// the group is of the target model, no operators of a foreign model, at RGB `0.5 g` in place (V1).
#[test]
fn t1_one_road() {
    let d = dir("s172-t1");
    let input = t1_input();
    for (model, forms) in [
        (
            Model::Gray,
            [
                "-sColorConversionStrategy=Gray",
                "-dColorConversionStrategy=/Gray",
            ],
        ),
        (
            Model::Rgb,
            [
                "-sColorConversionStrategy=RGB",
                "-dColorConversionStrategy=/RGB",
            ],
        ),
    ] {
        let want = page(&direct(&input, target(model, |_| {})));
        for form in forms {
            let out = converted(&d, &input, &[form]);
            assert_eq!(page(&out), want, "{form}");
            assert!(
                open(&out).catalog().get(b"OutputIntents").is_none(),
                "{form}: /OutputIntents"
            );
            let ops = ops(&out);
            let has = |names: &[&str]| {
                ops.iter()
                    .any(|op| names.iter().any(|n| op.ends_with(&format!(" {n}"))))
            };
            match model {
                Model::Gray => {
                    assert!(group_cs(&out).contains("/CS /DeviceGray"), "{form}");
                    assert!(!has(&["rg", "RG", "k", "K"]), "{form}: {ops:?}");
                }
                _ => {
                    assert!(group_cs(&out).contains("/CS /DeviceRGB"), "{form}");
                    assert!(!has(&["k", "K"]), "{form}: {ops:?}");
                    assert!(ops.iter().any(|op| op == "0.5 g"), "{form}: {ops:?}");
                }
            }
        }
    }
}

/// T2. Key → field: the output (a) ≠ the output without the key, (b) = the direct `run` with this
/// field.
#[test]
fn t2_switch_to_field() {
    let d = dir("s172-t2");
    let input = t1_input();
    let gray = "-sColorConversionStrategy=Gray";
    let rgb = "-sColorConversionStrategy=RGB";
    type Edit = Box<dyn Fn(&mut ColorTarget)>;
    let cases: Vec<(&str, Model, &str, Edit)> = vec![
        (
            gray,
            Model::Gray,
            "-sOutputICCProfile={g18}",
            Box::new(|t| t.destination = Arc::from(bytes_of(G18))),
        ),
        (
            rgb,
            Model::Rgb,
            "-sOutputICCProfile={wide}",
            Box::new(|t| t.destination = Arc::from(bytes_of(WIDE))),
        ),
        (
            gray,
            Model::Gray,
            "-sDefaultCMYKProfile={pso}",
            Box::new(|t| t.sources.cmyk = Arc::from(bytes_of(PSO))),
        ),
        (
            gray,
            Model::Gray,
            "-dRenderIntent=0",
            Box::new(|t| t.intent = Some(Intent::Perceptual)),
        ),
        (
            gray,
            Model::Gray,
            "-dRenderIntent=3",
            Box::new(|t| t.intent = Some(Intent::AbsoluteColorimetric)),
        ),
        (
            gray,
            Model::Gray,
            "-dRenderIntent=2",
            Box::new(|t| t.intent = Some(Intent::Saturation)),
        ),
        (
            gray,
            Model::Gray,
            "-sDefaultRGBProfile={wide}",
            Box::new(|t| t.sources.rgb = Arc::from(bytes_of(WIDE))),
        ),
        (
            gray,
            Model::Gray,
            "-dBlackPtComp=0",
            Box::new(|t| t.bpc = false),
        ),
        (
            gray,
            Model::Gray,
            "-dOverrideICC",
            Box::new(|t| t.override_embedded = true),
        ),
        (
            gray,
            Model::Gray,
            "-sBlendConversionStrategy=None",
            Box::new(|t| t.blend = Some(Blend::Keep)),
        ),
    ];
    for (strategy, model, switch, edit) in cases {
        let without = page(&converted(&d, &input, &[strategy]));
        let with = page(&converted(&d, &input, &[strategy, switch]));
        assert_ne!(with, without, "{switch}: the output as without the key");
        let want = page(&direct(&input, target(model, |t| edit(t))));
        assert_eq!(with, want, "{switch}: not equal to the direct run");
    }
    // `-sDefaultGrayProfile`: DeviceGray is not converted by the gray and RGB target, the key acts
    // on ICCBased N = 1 under `-dOverrideICC` (the link `sources.gray` → P).
    let icc_gray = synth(
        "/CS1 cs 0.5 sc 0 0 4 4 re f",
        "/ColorSpace << /CS1 [/ICCBased 5 0 R] >>",
        "",
        "",
        &[stream("/N 1", &bytes_of(G18))],
    );
    let without = page(&converted(&d, &icc_gray, &[gray, "-dOverrideICC"]));
    let switches = [gray, "-dOverrideICC", "-sDefaultGrayProfile={g18}"];
    let with = page(&converted(&d, &icc_gray, &switches));
    assert_ne!(
        with, without,
        "-sDefaultGrayProfile: the output as without the key"
    );
    let want = page(&direct(
        &icc_gray,
        target(Model::Gray, |t| {
            t.override_embedded = true;
            t.sources.gray = Arc::from(bytes_of(G18));
        }),
    ));
    assert_eq!(
        with, want,
        "-sDefaultGrayProfile: not equal to the direct run"
    );
    // The group stays `/DeviceRGB` at `Gray` and `None`.
    let out = converted(&d, &input, &[gray, "-sBlendConversionStrategy=None"]);
    assert!(
        group_cs(&out).contains("/CS /DeviceRGB"),
        "{}",
        group_cs(&out)
    );
}

/// A refusal: code 1, no file, `Error: <code>: ` in stderr, no `conform.dropped` lines.
fn fails(d: &Path, input: &[u8], args: &[&str], code: &str) -> String {
    write(d, input);
    let r = pdfwrite(d, args);
    assert_eq!(r.code, 1, "{args:?}: {}", r.err);
    assert!(
        r.err.starts_with(&format!("Error: {code}: ")),
        "{args:?}: {}",
        r.err
    );
    assert!(!r.err.contains("conform.dropped"), "{args:?}: {}", r.err);
    assert!(!d.join("out.pdf").exists(), "{args:?}: the output file");
    r.err
}

/// A DeviceRGB 1×1 image (object 5).
fn image_input() -> Vec<u8> {
    synth(
        "q 10 0 0 10 0 0 cm /Im0 Do Q",
        "/XObject << /Im0 5 0 R >>",
        "",
        "",
        &[stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
            &[255, 0, 0],
        )],
    )
}

/// T3. Refusals under conversion — code 1; the same keys without conversion — code 0 (a case per
/// row), except `=sRGB` and `Managed`; `-dKPreserve=2` with `=Gray` — no action.
#[test]
fn t3_refusals() {
    let d = dir("s172-t3");
    let input = t1_input();
    let folder = d.to_str().expect("UTF-8 path").to_owned();
    let profiles_dir = format!("-sICCProfilesDir={folder}");
    let gray = "-sColorConversionStrategy=Gray";
    for switch in [
        "-dUseFastColor",
        "-sProofProfile={pso}",
        "-dVectorIntent=1",
        profiles_dir.as_str(),
    ] {
        let err = fails(&d, &input, &[gray, switch], "switch.unsupported");
        // The text names the strategy of the run.
        assert!(
            err.contains("with -sColorConversionStrategy=Gray: "),
            "{err}"
        );
        // Without conversion — no action.
        converted(&d, &input, &[switch]);
    }
    // A refusal — by the last value of the key.
    converted(
        &d,
        &input,
        &[gray, "-dUseFastColor", "-dUseFastColor=false"],
    );
    for (switch, code) in [
        ("-sDefaultRGBProfile={pso}", "profile.space"),
        ("-sOutputICCProfile={pso}", "transform.destination"),
    ] {
        fails(&d, &input, &[gray, switch], code);
        converted(&d, &input, &[switch]);
    }
    // An earlier value of another space is not checked, only the last one acts.
    //
    let twice = ["-sDefaultRGBProfile={pso}", "-sDefaultRGBProfile={wide}"];
    assert_eq!(
        converted(&d, &input, &[gray, twice[0], twice[1]]),
        converted(&d, &input, &[gray, twice[1]])
    );
    //
    //
    converted(&d, &input, &[gray, "-dBlackText"]);
    converted(
        &d,
        &input,
        &[gray, "-dBlackText", "-sOutputICCProfile={g18}"],
    );
    // An RGB image converts: the page of `run` at gray.
    assert_eq!(
        page(&converted(&d, &image_input(), &[gray])),
        page(&direct(&image_input(), target(Model::Gray, |_| {})))
    );
    converted(&d, &image_input(), &[]);
    let err = fails(
        &d,
        &input,
        &["-sColorConversionStrategy=sRGB"],
        "switch.unsupported",
    );
    assert!(err.contains("device-independent colour"), "{err}");
    // `-dUsePDFX3Profile` names the destination of `=CMYK` in the first input.
    let rgb = Claim::x4().on(RED, "", "", &bytes_of(WIDE), &[]);
    let intents = "[ {Catalog} << /OutputIntents [ << /S /GTS_PDFX >> ] >> /PUT pdfmark";
    let key = "-dUsePDFX3Profile";
    let cases: [(&[u8], &[&str], &str); 8] = [
        (
            &input,
            &[CMYK, key, "-sOutputICCProfile={pso}"],
            "names another destination",
        ),
        (
            &input,
            &[CMYK, key, "-c", intents, "-f"],
            "names another destination",
        ),
        (&rgb, &[CMYK, key], "is not CMYK"),
        (&input, &[key], "nothing to convert"),
        (&input, &[gray, "-dUsePDFX3Profile=0"], "nothing to convert"),
        (&input, &["-dUsePDFX3Profile=-1"], "nothing to convert"),
        (&input, &["-sUseOutputIntent=X"], "not supported yet"),
        (&input, &[CMYK, "-sUseOutputIntent=X"], "not supported yet"),
    ];
    for (input, args, text) in cases {
        let err = fails(&d, input, args, "switch.unsupported");
        assert!(err.contains(text), "{args:?}: {err}");
    }
    for more in [&[][..], &[gray], &[CMYK, "-sOutputICCProfile={pso}"]] {
        converted(&d, &rgb, &[more, &["-dUsePDFX3Profile=false"]].concat());
    }
    let err = fails(
        &d,
        &input,
        &["-sBlendConversionStrategy=Managed"],
        "switch.unsupported",
    );
    assert!(err.contains("ICC-managed blending"), "{err}");
    assert_eq!(
        converted(&d, &input, &[gray, "-dKPreserve=2"]),
        converted(&d, &input, &[gray]),
        "-dKPreserve=2"
    );
}

/// T6. Table rows, determinism: two `=Gray` runs are byte-equal (principle 5).
#[test]
fn t6_table_and_determinism() {
    let rows: Vec<_> = KEYS
        .iter()
        .filter(|k| k.names.contains(&"ColorConversionStrategy"))
        .filter(|k| {
            matches!(k.when, ifpdf::gs::switches::When::Names(v) if v.contains(&"Gray") || v.contains(&"RGB"))
        })
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, State::Base);
    assert_eq!(rows[0].owner, "gray-rgb");
    let d = dir("s172-t6");
    let input = t1_input();
    let first = converted(&d, &input, &["-sColorConversionStrategy=Gray"]);
    let second = converted(&d, &input, &["-sColorConversionStrategy=Gray"]);
    assert_eq!(first, second);
}

const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";
const PDFAID: &str = "http://www.aiim.org/pdfa/ns/id/";

/// An intent `/S /<subtype>` with the CMYK profile of object 5.
fn intent(subtype: &str) -> String {
    format!(
        "<< /Type /OutputIntent /S /{subtype} /OutputConditionIdentifier (FOGRA) /DestOutputProfile 5 0 R >>"
    )
}

/// A claim: catalog intents, the `rdf:Description` attributes of the catalog XMP, the `/Info` keys.
#[derive(Clone, Default)]
struct Claim {
    intents: Vec<String>,
    xmp: Vec<String>,
    info: String,
}

impl Claim {
    fn x4() -> Claim {
        Claim {
            intents: vec![intent("GTS_PDFX")],
            xmp: vec![format!(
                "xmlns:pdfxid='{PDFXID}' pdfxid:GTS_PDFXVersion='PDF/X-4'"
            )],
            ..Claim::default()
        }
    }

    /// An old PDF/X part in `/Info`.
    fn info(version: &str) -> Claim {
        Claim {
            intents: vec![intent("GTS_PDFX")],
            info: format!("/GTS_PDFXVersion ({version})"),
            ..Claim::default()
        }
    }

    /// Keys of `/Info`, no claim.
    fn info_only(keys: &str) -> Claim {
        Claim {
            info: keys.to_owned(),
            ..Claim::default()
        }
    }

    fn a2b() -> Claim {
        Claim {
            intents: vec![intent("GTS_PDFA1")],
            xmp: vec![format!(
                "xmlns:pdfaid='{PDFAID}' pdfaid:part='2' pdfaid:conformance='B'"
            )],
            ..Claim::default()
        }
    }

    /// XMP and `/Info` dates: the guard maintains the claim also without conversion, so under
    /// conversion it can be dropped only by the preliminary drop.
    fn dates() -> Claim {
        Claim {
            xmp: vec![
                "xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:CreateDate='2020-01-01T10:00:00Z' \
                 xmp:ModifyDate='2020-01-02T10:00:00Z' xmp:MetadataDate='2020-01-02T10:00:00Z'"
                    .to_owned(),
            ],
            info: "/CreationDate (D:20200101100000Z) /ModDate (D:20200102100000Z)".to_owned(),
            ..Claim::default()
        }
    }

    fn and(mut self, other: Claim) -> Claim {
        self.intents.extend(other.intents);
        self.xmp.extend(other.xmp);
        self.info = format!("{} {}", self.info, other.info);
        self
    }

    /// Bytes: page `0 0 0 1 k 0 0 10 10 re f`, 5 — the CMYK profile, 6 — XMP, 7 — `/Info`.
    fn bytes(&self) -> Vec<u8> {
        self.on("0 0 0 1 k 0 0 10 10 re f", "", "", &bytes_of(PSO), &[])
    }

    /// [`Claim::bytes`] with another page and profile of object 5; `extra` are the objects from 8.
    fn on(
        &self,
        content: &str,
        resources: &str,
        page: &str,
        profile: &[u8],
        extra: &[Vec<u8>],
    ) -> Vec<u8> {
        let intents = if self.intents.is_empty() {
            String::new()
        } else {
            format!("/OutputIntents [{}]", self.intents.join(" "))
        };
        let packet = format!(
            "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' {}/></rdf:RDF></x:xmpmeta>",
            self.xmp.join(" ")
        );
        let mut objects = vec![
            stream("/N 4", profile),
            stream("/Type /Metadata /Subtype /XML", packet.as_bytes()),
            format!("<< /Producer (synth) {} >>", self.info).into_bytes(),
        ];
        objects.extend_from_slice(extra);
        let catalog = format!("{intents} /Metadata 6 0 R");
        let mut bytes = synth(content, resources, page, &catalog, &objects);
        let root = b"/Root 1 0 R";
        let at = bytes
            .windows(root.len())
            .rposition(|w| w == root)
            .expect("trailer");
        bytes.splice(at..at + root.len(), *b"/Root 1 0 R /Info 7 0 R");
        bytes
    }
}

/// The catalog XMP packet, decompressed.
fn xmp_text(doc: &Document) -> String {
    let Some(id) = doc.catalog().get(b"Metadata").and_then(Object::as_ref_id) else {
        return String::new();
    };
    let parsed = doc.get(id).expect("XMP").expect("XMP");
    let Body::Stream(s) = &parsed.body else {
        panic!("XMP is not a stream");
    };
    String::from_utf8_lossy(&decoded(doc, s)).into_owned()
}

/// The claims of the output by the PDF/X and PDF/A sets: part names.
fn parts(doc: &Document) -> Vec<&'static str> {
    use ifpdf_conform::RuleSet;
    let sets: [&dyn RuleSet; 2] = [&ifpdf_pdfx::SET, &ifpdf_pdfa::SET];
    sets.iter()
        .flat_map(|set| {
            set.identify(doc, &ifpdf_conform::Limits::default())
                .expect("identify")
                .claims
        })
        .map(|claim| claim.part.name)
        .collect()
}

/// `conform.dropped` lines in stderr.
fn dropped(err: &str) -> Vec<&str> {
    err.lines()
        .filter(|l| l.contains("conform.dropped"))
        .collect()
}

/// T4. Claims (with dates) at `=Gray`: code 0, no claims in any carrier, no intents,
/// a `conform.dropped` line with the conversion cause per claim in order (PDF/X, then PDF/A).
/// Claims of unknown parts go the same way, each with its line, and the rest of the packet
/// stays. Without conversion the X-4 claim is kept.
#[test]
fn t4_claims() {
    let d = dir("s172-t4");
    let gray = "-sColorConversionStrategy=Gray";
    let mut two = Claim::x4();
    two.intents.push(intent("GTS_PDFX"));
    let mut bare = Claim::x4();
    bare.intents.clear();
    let cases: [(&str, Claim, &[&str]); 7] = [
        ("X-4", Claim::x4(), &["PDF/X-4"]),
        (
            "X-1a:2003",
            Claim::info("PDF/X-1a:2003"),
            &["PDF/X-1a:2003"],
        ),
        ("X-2:2003", Claim::info("PDF/X-2:2003"), &["PDF/X-2:2003"]),
        ("X-4, два /GTS_PDFX", two, &["PDF/X-4"]),
        ("X-4 без намерений", bare, &["PDF/X-4"]),
        ("PDF/A-2b", Claim::a2b(), &["PDF/A-2b"]),
        (
            "X-4 + PDF/A-2b",
            Claim::x4().and(Claim::a2b()),
            &["PDF/X-4", "PDF/A-2b"],
        ),
    ];
    for (name, claim, want) in cases {
        let input = claim.and(Claim::dates()).bytes();
        assert_eq!(parts(&open(&input)), want, "{name}: input");
        write(&d, &input);
        let r = pdfwrite(&d, &[gray]);
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        let out = open(&output(&d));
        assert!(parts(&out).is_empty(), "{name}: {:?}", parts(&out));
        assert!(out.catalog().get(b"OutputIntents").is_none(), "{name}");
        assert!(
            out.info()
                .is_none_or(|info| info.get(b"GTS_PDFXVersion").is_none()),
            "{name}: /Info"
        );
        let packet = xmp_text(&out);
        assert!(
            !packet.contains("pdfxid:GTS_PDFXVersion") && !packet.contains("pdfaid:part"),
            "{name}: {packet}"
        );
        let lines = dropped(&r.err);
        assert_eq!(lines.len(), want.len(), "{name}: {}", r.err);
        for (line, part) in lines.iter().zip(want) {
            assert!(
                line.starts_with("Warning: conform.dropped: ")
                    && line.contains(&format!(
                        "claim {part} dropped: colour conversion drops output intents"
                    )),
                "{name}: {line}"
            );
        }
    }
    // Under -dPDFA too, where the conversion writes instead of the guard.
    write(&d, &Claim::x4().and(Claim::dates()).bytes());
    let r = pdfwrite(&d, &[gray, "-dPDFA=2"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let lines = dropped(&r.err);
    assert!(
        lines.len() == 1 && lines[0].contains("claim PDF/X-4 dropped: "),
        "{}",
        r.err
    );
    // Unknown parts: X-9 in both carriers, PDF/A part 9.
    let mut unknown = Claim::info("PDF/X-9").and(Claim::dates());
    unknown.xmp.push(format!(
        "xmlns:pdfxid='{PDFXID}' pdfxid:GTS_PDFXVersion='PDF/X-9' \
         xmlns:pdfaid='{PDFAID}' pdfaid:part='9'"
    ));
    let input = unknown.bytes();
    assert!(parts(&open(&input)).is_empty());
    write(&d, &input);
    let r = pdfwrite(&d, &[gray]);
    assert_eq!(r.code, 0, "{}", r.err);
    let out = open(&output(&d));
    assert!(out.catalog().get(b"OutputIntents").is_none());
    assert!(
        out.info()
            .is_none_or(|info| info.get(b"GTS_PDFXVersion").is_none())
    );
    let packet = xmp_text(&out);
    assert!(
        !packet.contains("pdfxid:GTS_PDFXVersion") && !packet.contains("pdfaid:part"),
        "{packet}"
    );
    assert!(
        packet.contains("xmp:CreateDate='2020-01-01T10:00:00Z'"),
        "{packet}"
    );
    let lines = dropped(&r.err);
    let want = [
        "claim PDF/X \"PDF/X-9\" dropped: colour conversion drops output intents",
        "claim PDF/A part \"9\" dropped: colour conversion drops output intents",
    ];
    assert_eq!(lines.len(), want.len(), "{}", r.err);
    for (line, want) in lines.iter().zip(want) {
        assert!(
            line.starts_with("Warning: conform.dropped: ") && line.ends_with(want),
            "{line}"
        );
    }
    // Three different values in one packet (broken): a carrier gives its first one only, yet none
    // may stay, the known one least of all.
    let next = format!("/><rdf:Description rdf:about='' xmlns:pdfxid='{PDFXID}'");
    let mut several = Claim::x4();
    several.xmp = vec![format!(
        "xmlns:pdfxid='{PDFXID}' pdfxid:GTS_PDFXVersion='PDF/X-9' \
         {next} pdfxid:GTS_PDFXVersion='PDF/X-8' {next} pdfxid:GTS_PDFXVersion='PDF/X-4'"
    )];
    write(&d, &several.bytes());
    let r = pdfwrite(&d, &[gray]);
    assert_eq!(r.code, 0, "{}", r.err);
    let packet = xmp_text(&open(&output(&d)));
    assert!(!packet.contains("GTS_PDFXVersion"), "{packet}");
    let lines = dropped(&r.err);
    let want = ["PDF/X-4", "PDF/X \"PDF/X-9\"", "PDF/X \"PDF/X-8\""];
    assert_eq!(lines.len(), want.len(), "{}", r.err);
    for (line, want) in lines.iter().zip(want) {
        assert!(line.contains(&format!("claim {want} dropped: ")), "{line}");
    }
    // Without conversion the guard maintains X-4 with dates: the edit does not break the
    // claim.
    write(&d, &Claim::x4().and(Claim::dates()).bytes());
    let r = pdfwrite(&d, &[]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(dropped(&r.err).is_empty(), "{}", r.err);
    assert_eq!(parts(&open(&output(&d))), ["PDF/X-4"]);
}

/// A page with the annotation `annot` (object 5) and the rest of the catalog `catalog`.
fn annotated(annot: &str, catalog: &str) -> Vec<u8> {
    synth(
        "0 0 0 1 k 0 0 10 10 re f",
        "",
        "/Annots [5 0 R]",
        catalog,
        &[annot.as_bytes().to_vec()],
    )
}

/// T5. Annotation records at `=Gray` are not touched (V2); a widget with `/NeedAppearances true`,
/// whose appearance would be rebuilt into a colour outside the model — a `run` refusal; with
/// `-dShowAnnots=false` (`Widget` outside `keep`) the annotation step removes `/AcroForm`, no
/// refusal.
#[test]
fn t5_annotations() {
    let d = dir("s172-t5");
    let gray = "-sColorConversionStrategy=Gray";
    let square = annotated(
        "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /C [1 0 0] >>",
        "",
    );
    let out = open(&converted(&d, &square, &[gray]));
    let page = out.page(1).expect("page").expect("page");
    let annots = page.dict().get(b"Annots").expect("/Annots");
    let tree = tree(&out, annots, &mut Vec::new());
    assert!(tree.contains("/C [1 0 0]"), "{tree}");
    let widget = annotated(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [0 0 10 10] /F 4 \
         /DA (/Helv 12 Tf 0 0 1 rg) >>",
        "/AcroForm << /Fields [5 0 R] /NeedAppearances true >>",
    );
    let err = fails(&d, &widget, &[gray], "transform.not_ready");
    assert!(err.contains("AcroForm"), "{err}");
    let out = open(&converted(&d, &widget, &[gray, "-dShowAnnots=false"]));
    assert!(out.catalog().get(b"AcroForm").is_none());
}

/// A direct `run` with the target `target` and the inks step `scope` (all inks), the default write.
fn direct_inks(input: &[u8], target: ColorTarget, scope: InksScope) -> Vec<u8> {
    let mut doc = open(input);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan.inks = Some(ifpdf_transform::InksConvert {
        inks: vec!["*".to_string()],
        ..Default::default()
    });
    plan.inks_scope = scope;
    ifpdf_transform::run(&mut doc, &plan, &Limits::default()).expect("run");
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn scope(separation: bool, device_n: bool) -> InksScope {
    let mut scope = InksScope::default();
    scope.separation = separation;
    scope.device_n = device_n;
    scope.cmyk_alternate_only = true;
    scope
}

const CMYK: &str = "-sColorConversionStrategy=CMYK";

/// `=CMYK` in both forms is one road with `run` and the gs-mode `ColorTarget`: `1 0 0 rg`
/// leaves as `k`, the output intent is gone; an RGB image converts (code 0; its plates are
/// held by the `ifpdf-transform` image tests on the same `run`); a key gives its field;
/// profile keys without the strategy change nothing; refusals.
///
#[test]
fn p_cmyk_one_road() {
    let d = dir("s152-cmyk");
    let input = t1_input();
    let want = direct(&input, target(Model::Cmyk, |_| {}));
    for form in [CMYK, "-dColorConversionStrategy=/CMYK"] {
        let out = converted(&d, &input, &[form]);
        assert_eq!(page(&out), page(&want), "{form}");
        assert!(open(&out).catalog().get(b"OutputIntents").is_none());
        let ops = ops(&out);
        assert!(!ops.iter().any(|op| op.ends_with(" rg")), "{ops:?}");
        assert!(ops.iter().any(|op| op.ends_with(" k")), "{ops:?}");
    }
    let image = converted(&d, &image_input(), &[CMYK]);
    assert_eq!(
        page(&image),
        page(&direct(&image_input(), target(Model::Cmyk, |_| {})))
    );
    assert_ne!(page(&image), page(&converted(&d, &image_input(), &[])));
    type Edit = Box<dyn Fn(&mut ColorTarget)>;
    let cases: Vec<(&str, Edit)> = vec![
        (
            "-dRenderIntent=3",
            Box::new(|t| t.intent = Some(Intent::AbsoluteColorimetric)),
        ),
        ("-dBlackPtComp=0", Box::new(|t| t.bpc = false)),
        (
            "-sOutputICCProfile={pso}",
            Box::new(|t| t.destination = Arc::from(bytes_of(PSO))),
        ),
    ];
    let plain = page(&converted(&d, &input, &[CMYK]));
    let copy = converted(&d, &input, &[]);
    for (switch, edit) in cases {
        let out = page(&converted(&d, &input, &[CMYK, switch]));
        assert_ne!(out, plain, "{switch}");
        assert_eq!(
            out,
            page(&direct(&input, target(Model::Cmyk, edit))),
            "{switch}"
        );
        // Without the strategy the key changes nothing.
        assert_eq!(converted(&d, &input, &[switch]), copy, "{switch}");
    }
    // Refusals with the strategy named; a gray P at CMYK is `transform.destination`.
    for switch in ["-dUseFastColor", "-dVectorIntent=1"] {
        let err = fails(&d, &input, &[CMYK, switch], "switch.unsupported");
        assert!(
            err.contains("with -sColorConversionStrategy=CMYK: "),
            "{err}"
        );
        converted(&d, &input, &[switch]);
    }
    fails(
        &d,
        &input,
        &[CMYK, "-sOutputICCProfile={g18}"],
        "transform.destination",
    );
}

/// Overprint mode 1 at `=CMYK` goes by the standard: a colour that gets a zero is written in
/// DeviceN of the four process inks, as by the direct `run` with `Overprint::Visible`, with one
/// line.
#[test]
fn p_cmyk_overprint_by_the_standard() {
    let d = dir("s1427-overprint");
    let states = "/ExtGState << /G1 << /OP true /op true /OPM 1 >> >>";
    let input = synth(
        "1 0 0 0 k 0 0 20 20 re f /G1 gs 1 0 0 rg 0 0 10 10 re f",
        states,
        "",
        "",
        &[],
    );
    write(&d, &input);
    let ran = pdfwrite(&d, &[CMYK]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = output(&d);
    assert_eq!(
        page(&out),
        page(&direct(&input, target(Model::Cmyk, |_| {})))
    );
    assert!(
        ops(&out).iter().any(|op| op == "/DN0 cs"),
        "{:?}",
        ops(&out)
    );
    let lines: Vec<&str> = ran
        .err
        .lines()
        .filter(|l| l.contains("Warning: "))
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("Warning: pdf.by_standard: ")
            && lines[0].contains("in.pdf: ISO 32000-2, 8.6.7: colours "),
        "{lines:?}"
    );
    // The line speaks for the document, which has pages of other inputs, and comes once for the
    // files of `%d`.
    std::fs::write(d.join("other.pdf"), synth(RED, "", "", "", &[])).expect("input");
    for (args, label) in [
        (&[CMYK, "{d}/other.pdf"][..], "other.pdf and 1 more input: "),
        (
            &[CMYK, "-o", "{d}/page%d.pdf", "{d}/in.pdf"],
            "in.pdf: ISO ",
        ),
    ] {
        let ran = pdfwrite(&d, args);
        assert_eq!(ran.code, 0, "{}", ran.err);
        told("8.6.7", &ran.err, &[label]);
    }
}

/// Spots for the pair rows: Separation with a DeviceCMYK alternate (`/CS1`), with a Lab
/// alternate (`/CS2`), with a DeviceGray alternate (`/CS4`), DeviceN `[/SpotA /Cyan]` with
/// a DeviceCMYK alternate (`/CS3`); `names` — the spaces the page paints with.
fn spots_input(names: &[&str]) -> Vec<u8> {
    let content: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let tint = if *name == "CS3" { "0.5 0.25" } else { "0.5" };
            format!("/{name} cs {tint} scn {} 0 4 4 re f", 4 * i)
        })
        .collect();
    let f = |c1: &str| {
        let c0 = vec!["0"; c1.split_whitespace().count()].join(" ");
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
    };
    synth(
        &content.join(" "),
        &format!(
            "/ColorSpace << /CS1 [/Separation /SpotA /DeviceCMYK {}] \
             /CS2 [/Separation /SpotB [/Lab << /WhitePoint [0.9505 1 1.089] >>] {}] \
             /CS3 [/DeviceN [/SpotA /Cyan] /DeviceCMYK 5 0 R] \
             /CS4 [/Separation /SpotC /DeviceGray {}] >>",
            f("0.1 0.8 0 0.05"),
            f("55 60 20"),
            f("0.6"),
        ),
        "",
        "",
        &[stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0.5 mul exch 0 0.1 }",
        )],
    )
}

/// The pair rows (decision 7; ruling 5b): with a strategy the output is `run` with the
/// inks step over all inks and the scope of the keys; each key converts only its kind; a
/// Lab spot stays a spot; without a strategy: code 1.
#[test]
fn p_preserve_pair() {
    let d = dir("s152-pair");
    let sep = "-dPreserveSeparation=false";
    let dn = "-dPreserveDeviceN=false";
    let input = spots_input(&["CS1", "CS2", "CS3"]);
    let kept = page(&converted(&d, &input, &[CMYK]));
    for (switches, separation, device_n) in [
        (vec![sep], true, false),
        (vec![dn], false, true),
        (vec![sep, dn], true, true),
        // The last value of a key counts.
        (vec![sep, dn, "-dPreserveDeviceN=true"], true, false),
    ] {
        let mut args = vec![CMYK];
        args.extend(&switches);
        let out = converted(&d, &input, &args);
        let want = direct_inks(
            &input,
            target(Model::Cmyk, |_| {}),
            scope(separation, device_n),
        );
        assert_eq!(page(&out), page(&want), "{switches:?}");
        assert_ne!(page(&out), kept, "{switches:?}");
        // The Lab spot stays a spot at every scope; a kind outside the scope stays too.
        let (_, resources, _) = page(&out);
        assert!(resources.contains("/SpotB"), "{switches:?}: {resources}");
        assert_eq!(resources.contains("/Cyan"), !device_n, "{switches:?}");
        assert_eq!(
            resources.contains("/Separation /SpotA"),
            !separation,
            "{switches:?}: {resources}"
        );
    }
    // `=Gray`: a spot with a DeviceGray alternate leaves in DeviceGray, as `run` writes it.
    let gray = "-sColorConversionStrategy=Gray";
    let input = spots_input(&["CS4"]);
    let out = converted(&d, &input, &[gray, sep]);
    assert_eq!(
        page(&out),
        page(&direct_inks(
            &input,
            target(Model::Gray, |_| {}),
            scope(true, false)
        ))
    );
    assert!(!page(&out).1.contains("/SpotC"));
    assert!(page(&converted(&d, &input, &[gray])).1.contains("/SpotC"));
    // Without a strategy (and with the default one named): code 1, no file.
    for args in [
        vec![sep],
        vec![dn],
        vec!["-sColorConversionStrategy=LeaveColorUnchanged", sep],
    ] {
        let err = fails(&d, &input, &args, "switch.unsupported");
        assert!(
            err.contains("spots of this kind without -sColorConversionStrategy"),
            "{err}"
        );
    }
    // The gs default, `true`, stays without action.
    assert_eq!(
        converted(&d, &input, &["-dPreserveSeparation=true"]),
        converted(&d, &input, &[])
    );
}

/// K1's file of `ifpdf-transform` `tests/refusals.rs`: two pages share the resource dictionary 7
/// with the RGB ICCBased space 8; page 1 also paints with the DeviceN 10 over it, whose `/Process`
/// has no `/ColorSpace`. Without `-difPDFKeepUnconverted` the run fails; with it page 1 is left as
/// written, named in a warning.
#[test]
fn c1_keep_unconverted() {
    let d = dir("s263-c1");
    let page1: &[u8] = b"/CS0 cs 1 0 0 sc 0 0 1 1 re f /DN0 cs 1 sc 0 0 1 1 re f";
    let input = ifpdf_cos::testing::document(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Contents 4 0 R /Resources 7 0 R >>"
            .to_vec(),
        stream("", page1),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Contents 6 0 R /Resources 7 0 R >>"
            .to_vec(),
        stream("", b"/CS0 cs 0 1 0 sc 0 0 1 1 re f"),
        b"<< /ColorSpace << /CS0 8 0 R /DN0 10 0 R >> >>".to_vec(),
        b"[/ICCBased 9 0 R]".to_vec(),
        stream("/N 3", &bytes_of(WIDE)),
        b"[/DeviceN [/Spot] 8 0 R << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >> \
          << /Subtype /NChannel /Process << /Components [/Red /Green /Blue] >> >>]"
            .to_vec(),
    ]);
    let cmyk = "-sColorConversionStrategy=CMYK";
    let err = fails(&d, &input, &[cmyk], "transform.not_ready");
    assert!(err.contains("DeviceN /Process"), "{err}");
    let output = converted(&d, &input, &[cmyk, "-difPDFKeepUnconverted=true"]);
    let r = pdfwrite(&d, &[cmyk, "-difPDFKeepUnconverted=true"]);
    let line = r
        .err
        .lines()
        .find(|l| l.starts_with("Warning: transform.not_ready: "))
        .unwrap_or_else(|| panic!("{}", r.err));
    assert!(
        line.contains("DeviceN /Process") && line.contains("; left as written: page 1 [obj "),
        "{line}"
    );
    let doc = open(&output);
    let page = doc.page(1).expect("page").expect("page");
    let Some(Object::Ref(id)) = page.dict().get(b"Contents").cloned() else {
        panic!("page 1 /Contents");
    };
    let parsed = doc.get(id).expect("contents").expect("contents");
    let Body::Stream(contents) = &parsed.body else {
        panic!("page 1 /Contents is not a stream");
    };
    assert_eq!(decoded(&doc, contents), page1);
}

/// The images of a file: width, height, colour space and decoded samples.
fn rasters(bytes: &[u8]) -> Vec<(i64, i64, String, Vec<u8>)> {
    let doc = open(bytes);
    let mut found = Vec::new();
    for number in raws(bytes).into_keys() {
        let parsed = doc.get(ObjId::new(number, 0)).expect("object");
        let Some(Body::Stream(s)) = parsed.map(|p| p.body.clone()) else {
            continue;
        };
        if s.dict.get(b"Subtype").and_then(Object::as_name) != Some(b"Image") {
            continue;
        }
        let side = |key: &[u8]| match s.dict.get(key) {
            Some(Object::Int(n)) => *n,
            other => panic!("a side {other:?}"),
        };
        let space = show(s.dict.get(b"ColorSpace").expect("/ColorSpace"));
        found.push((side(b"Width"), side(b"Height"), space, decoded(&doc, &s)));
    }
    found
}

/// The `/Filter` of each image of a file.
fn filters(bytes: &[u8]) -> Vec<String> {
    let doc = open(bytes);
    let of = |number| {
        let parsed = doc.get(ObjId::new(number, 0)).expect("object")?;
        let Body::Stream(s) = &parsed.body else {
            return None;
        };
        let image = s.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image");
        image.then(|| s.dict.get(b"Filter").map(show).unwrap_or_default())
    };
    raws(bytes).into_keys().filter_map(of).collect()
}

const FLATTEN: &str = "-dHaveTransparency=false";
/// Half the pixels of a page flattened at 72 ppi, where the image step sees it.
const HALF: [&str; 3] = [
    "-r72",
    "-dDownsampleColorImages=true",
    "-dColorImageResolution=36",
];
/// A process colour over the left half of the page.
const SOLID: &str = "0.2 0.4 0.6 rg 0 0 10 20 re f";

/// Two pages of 20 × 20 pt: an opaque one with [`SOLID`]; [`SOLID`], half-transparent paint, a
/// layer, a printed stamp and a link of border width 0. `/OutputIntents` holds `intents`, object 5
/// is a CMYK profile.
fn two_pages(intents: &str) -> Vec<u8> {
    two_pages_with(intents, &[])
}

/// [`two_pages`] with the objects `extra` from number 12.
fn two_pages_with(intents: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let page = |rest: &str| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] {rest} >>").into_bytes()
    };
    let content = format!("{SOLID} /A gs 0 g 10 0 5 5 re f /OC /L BDC 1 0 0 rg 10 10 3 3 re f EMC");
    let objects = [
        format!(
            "<< /Type /Catalog /Pages 2 0 R /OutputIntents [{intents}] \
             /OCProperties << /OCGs [8 0 R] /D << /ON [8 0 R] >> >> >>"
        )
        .into_bytes(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>".to_vec(),
        page("/Contents 4 0 R /Resources << >>"),
        stream("", SOLID.as_bytes()),
        stream("/N 4", &bytes_of(PSO)),
        page(
            "/Contents 7 0 R /Annots [9 0 R 11 0 R] /Resources << \
             /ExtGState << /A << /ca 0.5 >> >> /Properties << /L 8 0 R >> >>",
        ),
        stream("", content.as_bytes()),
        b"<< /Type /OCG /Name (a) >>".to_vec(),
        b"<< /Type /Annot /Subtype /Stamp /Rect [14 14 18 18] /F 4 /AP << /N 10 0 R >> >>".to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 4 4] /Resources << >>",
            b"0 0 1 rg 0 0 4 4 re f",
        ),
        b"<< /Type /Annot /Subtype /Link /Rect [1 1 4 4] /F 4 /Border [0 0 0] \
          /Dest [3 0 R /Fit] >>"
            .to_vec(),
    ];
    ifpdf_cos::testing::document(&[&objects, extra].concat())
}

/// `-dHaveTransparency=false`, the branches of the choice of colour, on the two pages of
/// [`two_pages`]. Catches a wrong branch or order, a second conversion of a converted page, an
/// opaque page rastered, annotations kept beside the raster, layers lost without a line, the raster
/// hidden from the image step, two resolutions found only after the input is read.
#[test]
fn flattening_and_its_colour() {
    let d = dir("s394-t5");
    let plain = two_pages("");
    let declared = two_pages(&intent("GTS_PDFX"));
    // No key more: DeviceRGB.
    write(&d, &plain);
    let r = pdfwrite(&d, &[FLATTEN, "-r72x72"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.err.matches("Warning: flatten.layers: ").count(),
        1,
        "{}",
        r.err
    );
    let out = output(&d);
    let images = rasters(&out);
    let [(20, 20, space, data)] = &images[..] else {
        panic!("one image of the size of the second page");
    };
    assert_eq!(space, "/DeviceRGB");
    // The solid of the page, 255 · (0.2 0.4 0.6).
    assert_eq!(data[..3], [51, 102, 153]);
    assert_eq!(ops(&out), ops(&plain), "the opaque page");
    let doc = open(&out);
    let page = doc.page(2).expect("page").expect("page");
    let annots = page.dict().get(b"Annots").expect("/Annots");
    let annots = tree(&doc, annots, &mut vec![page.id().expect("a page object")]);
    assert!(
        annots.contains("/Link") && !annots.contains("/Stamp"),
        "{annots}"
    );
    // A CMYK output condition.
    let space = |out: &[u8]| -> Vec<String> { rasters(out).into_iter().map(|i| i.2).collect() };
    let out = converted(&d, &declared, &[FLATTEN, "-r72x72"]);
    assert_eq!(space(&out), ["/DeviceCMYK"]);
    // The PDF/X intent is the condition, whatever stands before it, in the file and in a definition.
    //
    let alone = rasters(&out);
    let both = format!("{} {}", intent_of("GTS_PDFA1", 12), intent("GTS_PDFX"));
    let linear = [stream("/N 4", &bytes_of(LINEAR))];
    let out = converted(&d, &two_pages_with(&both, &linear), &[FLATTEN, "-r72x72"]);
    assert!(rasters(&out) == alone, "two intents of the file");
    let pdfx = mark(&repo(PSO));
    let pdfa = "<< /Type /OutputIntent /S /GTS_PDFA1 /DestOutputProfile {other} >> <<";
    let both = format!(
        "[ /_objdef {{other}} /type /stream /OBJ pdfmark [ {{other}} ({}) (r) file /PUT pdfmark {}",
        repo(LINEAR).replace('\\', "/"),
        pdfx.replace("/OutputIntents [ <<", &format!("/OutputIntents [ {pdfa}"))
    );
    std::fs::write(d.join("def.ps"), format!("%!\n{both}\n")).expect("definition");
    let linear = format!("--permit-file-read={}", repo(LINEAR));
    let keys = [
        FLATTEN,
        "-r72x72",
        "--permit-file-read={pso}",
        &linear,
        "{d}/def.ps",
    ];
    let out = converted(&d, &plain, &keys);
    assert_eq!(open(&out).output_intents().expect("intents").value.len(), 2);
    assert!(rasters(&out) == alone, "two intents of a definition");
    // A conversion is asked before the condition, and gives its own profile.
    let gray = [
        FLATTEN,
        "-r72x72",
        "-sColorConversionStrategy=Gray",
        "-sOutputICCProfile={g18}",
    ];
    let out = converted(&d, &declared, &gray);
    assert_eq!(space(&out), ["/DeviceGray"]);
    let drawn = ops(&out);
    let level: f64 = drawn
        .iter()
        .find_map(|op| op.strip_suffix(" g"))
        .unwrap_or_else(|| panic!("no gray: {drawn:?}"))
        .parse()
        .expect("a number");
    let sample = f64::from(rasters(&out)[0].3[0]);
    assert!(
        (sample - level * 255.0).abs() <= 1.0,
        "{sample} for {level}"
    );
    // The image step sees the raster.
    let coarse = [
        FLATTEN,
        "-r144x144",
        "-dDownsampleColorImages=true",
        "-dColorImageResolution=72",
    ];
    for (keys, side) in [(&coarse[..2], 40), (&coarse[..], 20)] {
        let out = converted(&d, &plain, keys);
        let sides: Vec<_> = rasters(&out).iter().map(|i| (i.0, i.1)).collect();
        assert_eq!(sides, [(side, side)], "{keys:?}");
    }
    // Two different resolutions are refused before the input is opened.
    std::fs::remove_file(d.join("in.pdf")).expect("the input");
    let r = pdfwrite(&d, &[FLATTEN, "-r72x36"]);
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(
        r.err.starts_with("Error: switch.unsupported: "),
        "{}",
        r.err
    );
}

/// The CMYK raster follows `-dBlackPtComp` as the conversion of a vector page to the same profile
/// does, on every way that flattens, `-dPDFX` and `-dPDFA` included, and has the compensation
/// without the key. Catches a key that does not reach the CMYK raster of one way.
#[test]
fn cmyk_raster_follows_black_point_compensation() {
    let d = dir("s394-bpc");
    let input = two_pages(&format!("{} {}", intent("GTS_PDFX"), intent("GTS_PDFA1")));
    let level = "-dCompatibilityLevel=1.3";
    let solid = |keys: &[&str]| -> Vec<u8> {
        let images = rasters(&converted(&d, &input, keys));
        let [(_, _, space, data)] = &images[..] else {
            panic!("{keys:?}: one image");
        };
        assert_eq!(space, "/DeviceCMYK", "{keys:?}");
        data[..4].to_vec()
    };
    let [with, without] = ["-dBlackPtComp=1", "-dBlackPtComp=0"].map(|key| {
        let vector = ops(&converted(
            &d,
            &input,
            &[
                "-sColorConversionStrategy=CMYK",
                "-sOutputICCProfile={pso}",
                key,
            ],
        ));
        let vector: Vec<f64> = vector
            .iter()
            .find_map(|op| op.strip_suffix(" k"))
            .unwrap_or_else(|| panic!("no CMYK colour: {vector:?}"))
            .split(' ')
            .map(|n| n.parse().expect("a number"))
            .collect();
        let raster = solid(&[FLATTEN, "-r72", key]);
        for (sample, tint) in raster.iter().zip(&vector) {
            assert!(
                (f64::from(*sample) - tint * 255.0).abs() <= 1.0,
                "{key}: {raster:?} for {vector:?}"
            );
        }
        assert_eq!(solid(&["-r72", level, key]), raster, "{key}: a lowering");
        raster
    });
    assert_ne!(with, without);
    assert_eq!(solid(&[FLATTEN, "-r72"]), with, "without the key");
    for keys in [
        &["-dPDFX=3"][..],
        &["-dPDFA=1"],
        &["-dPDFX=4", FLATTEN],
        &["-dPDFA=2", FLATTEN],
    ] {
        for (key, want) in [
            (&["-dBlackPtComp=1"][..], &with),
            (&["-dBlackPtComp=0"], &without),
            (&[], &with),
        ] {
            let keys = [keys, key, &["-r72"]].concat();
            assert_eq!(&solid(&keys), want, "{keys:?}");
        }
    }
}

/// PDF/X-3, PDF/A-1 and a level below 1.4 give the raster of `-dHaveTransparency=false` under every
/// colour key, and each key moves the marks it is about. The image step sees the raster on every
/// way, and a kind of marks has a black point and a black of its own. Catches a key lost on one
/// way, a kind of marks under the key of another, a key of the page that wins over one of a kind,
/// an image made after the image keys.
#[test]
fn flattening_ways_give_one_raster() {
    let d = dir("s421-ways");
    // Marks of 4 x 4 pt on the bottom row: DeviceRGB, DeviceGray, ICCBased CMYK of mixed inks
    // under `/Perceptual ri`, of K only, an image of the same space.
    let input = synth(
        "0.9 0.2 0.1 rg 0 0 4 4 re f 0.4 g 4 0 4 4 re f \
         q /Perceptual ri /C cs 0.7 0.5 0.2 0.1 sc 8 0 4 4 re f Q \
         /C cs 0 0 0 0.8 sc 12 0 4 4 re f q 4 0 0 4 16 0 cm /I Do Q \
         /A gs 0 g 0 10 5 5 re f",
        "/ColorSpace << /C [/ICCBased 6 0 R] >> /XObject << /I 7 0 R >> \
         /ExtGState << /A << /ca 0.5 /TR << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1] /C1 [0] >> >> >>",
        "",
        &format!(
            "/OutputIntents [{} {}]",
            intent("GTS_PDFX"),
            intent("GTS_PDFA1")
        ),
        &[
            stream("/N 4", &bytes_of(PSO)),
            stream(
                "/N 4",
                &bytes_of("ifpdf-color/profiles/ISOcoated_v2_bas.ICC"),
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace [/ICCBased 6 0 R]",
                &[150, 60, 200, 30],
            ),
        ],
    );
    let raster = |way: &str, keys: &[&str]| -> Vec<u8> {
        let mut images = rasters(&converted(&d, &input, &[&[way, "-r72"], keys].concat()));
        let image = images.pop().unwrap_or_else(|| panic!("{way} {keys:?}"));
        assert_eq!((image.0, image.1, &*image.2), (20, 20, "/DeviceCMYK"));
        image.3
    };
    let marks = |data: &[u8]| -> Vec<Vec<u8>> {
        let last = data.len() - 80;
        (0..5)
            .map(|n| data[last + 16 * n + 8..][..4].to_vec())
            .collect()
    };
    // DeviceGray is the black plate, 255 · (1 - 0.4), whatever the key.
    let plain = marks(&raster(FLATTEN, &[]));
    assert_eq!(plain[1], [0, 0, 0, 153]);
    let level = "-dCompatibilityLevel=1.3";
    let cases: [(&[&str], &[usize]); 9] = [
        (&[], &[]),
        (&["-dRenderIntent=0"], &[0, 3, 4]),
        (&["-dRenderIntent=3"], &[0, 2, 3, 4]),
        (&["-dVectorIntent=3"], &[0, 2, 3]),
        (&["-dImageIntent=3"], &[4]),
        (&["-dKPreserve=1"], &[3]),
        (&["-sDefaultRGBProfile={wide}"], &[0]),
        // The perceptual tables of the two profiles end at one black.
        (&["-dVectorBlackPt=0"], &[0, 3]),
        (&["-dKPreserve=2", "-dImageKPreserve=0"], &[2, 3]),
    ];
    for (keys, moved) in cases {
        let want = raster(FLATTEN, keys);
        let now = marks(&want);
        // More than the level by which another grid of the same profile may round.
        let changed: Vec<_> = (0..5)
            .filter(|&n| {
                now[n]
                    .iter()
                    .zip(&plain[n])
                    .any(|(a, b)| a.abs_diff(*b) > 1)
            })
            .collect();
        assert_eq!(changed, moved, "{keys:?}: {plain:?} -> {now:?}");
        for way in ["-dPDFX=3", "-dPDFA=1"] {
            assert!(raster(way, keys) == want, "{way} {keys:?}");
        }
    }
    let absolute = ["-dRenderIntent=3"];
    assert!(raster(level, &absolute) == raster(FLATTEN, &absolute));
    let half = |way: &str| {
        let out = converted(&d, &input, &[&HALF[..], &[way]].concat());
        (rasters(&out), filters(&out))
    };
    let want = half(FLATTEN);
    assert_eq!((want.0[0].0, want.0[0].1), (10, 10));
    for way in ["-dPDFX=1", "-dPDFX=3", "-dPDFA=1"] {
        assert!(half(way) == want, "{way}");
    }
}

/// The condition of a page that is an image before the image step. Each of `-dPDFX=3`, `-dPDFA=1`
/// and `-dPDFA=1` with a level below 1.4 takes the profile of its own intent, whatever the order,
/// of the document and of a definition; without one the later step refuses; beside a strategy only
/// its destination serves, any other is left to the later step. Catches one choice for all keys,
/// two colours in one run, intents taken for dropped, a page drawn before the refusal of PDF 2.0.
#[test]
fn condition_of_an_early_image() {
    const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
    let d = dir("s450-condition");
    let page = |intents: &str, profiles: [&str; 2]| {
        let profiles = profiles.map(|profile| stream("/N 4", &bytes_of(profile)));
        synth(
            "/A gs 0.9 0.2 0.1 rg 0 0 20 20 re f",
            "/ExtGState << /A << /ca 0.5 >> >>",
            "",
            &format!("/OutputIntents [{intents}]"),
            &profiles,
        )
    };
    let run = |input: &[u8], keys: &[&str]| {
        write(&d, input);
        let r = pdfwrite(&d, &[&HALF[..], keys].concat());
        assert_eq!(r.code, 0, "{keys:?}: {}", r.err);
        let out = output(&d);
        let mut images = rasters(&out);
        let image = images.pop().unwrap_or_else(|| panic!("{keys:?}"));
        assert_eq!(image.2, "/DeviceCMYK", "{keys:?}");
        ((image.0, image.3), r.err, out)
    };
    let (x, a) = (intent_of("GTS_PDFX", 5), intent_of("GTS_PDFA1", 6));
    let both = [PSO, ISO];
    let [pso, iso] = both.map(|profile| run(&page(&x, [profile; 2]), &[FLATTEN]).0);
    assert_eq!(pso.0, 10);
    assert_ne!(pso, iso);

    // Definitions: the intents of `subtypes` with their profiles.
    let define = |name: &str, subtypes: &[(&str, &str)]| {
        let mut text = String::from("%!\n");
        let mut list = String::new();
        for (n, (subtype, profile)) in subtypes.iter().enumerate() {
            let path = repo(profile).replace('\\', "/");
            text += &format!(
                "[ /_objdef {{icc{n}}} /type /stream /OBJ pdfmark [ {{icc{n}}} << /N 4 >> /PUT pdfmark \
                 [ {{icc{n}}} ({path}) (r) file /PUT pdfmark\n"
            );
            list += &format!(
                "<< /Type /OutputIntent /S /{subtype} /OutputConditionIdentifier (Own) \
                 /DestOutputProfile {{icc{n}}} >> "
            );
        }
        text += &format!("[ {{Catalog}} << /OutputIntents [ {list}] >> /PUT pdfmark\n");
        std::fs::write(d.join(name), text).expect("definition");
    };
    define("xa.ps", &[("GTS_PDFX", PSO), ("GTS_PDFA1", ISO)]);
    define("ax.ps", &[("GTS_PDFA1", ISO), ("GTS_PDFX", PSO)]);
    define("x.ps", &[("GTS_PDFX", PSO)]);
    define("a.ps", &[("GTS_PDFA1", ISO)]);
    let permits = [PSO, ISO].map(|profile| format!("--permit-file-read={}", repo(profile)));
    let plain = page("", both);
    let forms = [
        (page(&format!("{x} {a}"), both), None),
        (page(&format!("{a} {x}"), both), None),
        (plain.clone(), Some("{d}/xa.ps")),
        (plain.clone(), Some("{d}/ax.ps")),
    ];
    let permits = [&*permits[0], &*permits[1]];
    for (at, (input, definition)) in forms.iter().enumerate() {
        for (keys, want, code) in [
            (&["-dPDFX=3"][..], &pso, Some("pdfx.fixed")),
            (&["-dPDFA=1"], &iso, Some("pdfa.fixed")),
            (&["-dPDFA=1", "-dCompatibilityLevel=1.3"], &pso, None),
        ] {
            let keys = [&permits[..], keys, definition.as_slice()].concat();
            let (image, err, _) = run(input, &keys);
            assert!(image == *want, "{at} {keys:?}");
            let lines: Vec<_> = err.lines().filter(|l| l.contains("flatten: ")).collect();
            match code {
                Some(code) => assert!(
                    matches!(&lines[..], [line] if line.contains(code)
                        && line.ends_with("flatten: 1 object(s)")),
                    "{at} {keys:?}: {err}"
                ),
                None => assert_eq!(lines, [""; 0], "{at} {keys:?}"),
            }
        }
    }
    // The intent is another key's: no condition. PDF/X-3 refuses, PDF/A-1 keeps the transparency.
    let keys = [&permits[..], &["-dPDFX=3", "{d}/a.ps"]].concat();
    fails(&d, &plain, &keys, "version.lower");
    let keys = [&permits[..], &["-dPDFA=1", "{d}/x.ps"]].concat();
    assert_eq!(rasters(&converted(&d, &plain, &keys)).len(), 0);

    // Beside a strategy: the later step, with the intent of the definition; the last row the early.
    let own = format!("-sOutputICCProfile={}", repo(ISO));
    let rgb = "-sColorConversionStrategy=RGB";
    for keys in [
        &["-dPDFX=3", rgb, "{d}/x.ps"][..],
        &["-dPDFX=3", CMYK, &own, "{d}/x.ps"],
    ] {
        let (image, ..) = run(&plain, &[&permits[..], keys].concat());
        assert_eq!(image.0, 20, "{keys:?}");
    }
    let same = page(&format!("{x} {a}"), [ISO, ISO]);
    let (image, _, out) = run(&same, &["-dPDFA=1", CMYK, &own]);
    assert_eq!(image.0, 10);
    let doc = open(&out);
    let kept = doc.output_intents().expect("intents").value;
    let kept = kept.iter().filter_map(|i| i.subtype.as_ref());
    assert!(kept.clone().any(|s| s.as_bytes() == b"GTS_PDFA1"));

    // Five spot inks: more than the image of PDF 1.3 holds.
    let (mut spots, mut marks) = (String::new(), String::from("/A gs"));
    for n in 0..5 {
        spots += &format!(
            "/S{n} [/Separation /Ink{n} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /N 1 \
             /C0 [0 0 0 0] /C1 [0 1 0 0] >>] "
        );
        marks += &format!(" /S{n} cs 1 scn {n} 0 1 9 re f");
    }
    let mut two = synth(
        &marks,
        &format!("/ExtGState << /A << /ca 0.5 >> >> /ColorSpace << {spots} >>"),
        "",
        &format!("/OutputIntents [{x}]"),
        &[stream("/N 4", &bytes_of(PSO))],
    );
    let way = ["-dPDFX=3", "-r72"];
    fails(&d, &two, &way, "flatten.spots");
    two.splice(..8, *b"%PDF-2.0");
    fails(&d, &two, &way, "pdfx.version");
}

/// A lowering that must flatten and has no CMYK profile: DeviceRGB, the model of a conversion if
/// there is one; under PDF/X-3 and PDF/A-1 the refusal stays. Catches the last resort given to
/// nobody or to everybody, and an RGB raster in a gray file.
#[test]
fn lowering_without_a_cmyk_profile() {
    let d = dir("s394-t6");
    let input = synth(
        "/A gs 0 0 1 rg 0 0 9 9 re f",
        "/ExtGState << /A << /ca 0.5 >> >>",
        "",
        "",
        &[],
    );
    let level = "-dCompatibilityLevel=1.3";
    let gray = "-sColorConversionStrategy=Gray";
    for (keys, space) in [
        (&["-r72", level][..], "/DeviceRGB"),
        (&["-r72", level, gray], "/DeviceGray"),
    ] {
        let out = converted(&d, &input, keys);
        assert!(out.starts_with(b"%PDF-1.3"), "{keys:?}");
        let spaces: Vec<_> = rasters(&out).into_iter().map(|i| i.2).collect();
        assert_eq!(spaces, [space], "{keys:?}");
    }
    for part in ["-dPDFX=3", "-dPDFA=1"] {
        fails(&d, &input, &["-r72", level, part], "version.lower");
    }
}

/// The messages of a version change name the page and the object, on both roads of the program.
#[test]
fn a_version_message_names_its_place() {
    let d = dir("s439-place");
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 16 /ColorSpace /DeviceGray",
        &[1, 2],
    );
    let unit = synth("0 g 0 0 9 9 re f", "", "/UserUnit 2", "", &[]);
    let deep = synth(
        "q 9 0 0 9 0 0 cm /I Do Q",
        "/XObject << /I 5 0 R >>",
        "",
        "",
        &[image],
    );
    let level = "-dCompatibilityLevel=1.4";
    for (input, key, code, place) in [
        (
            &unit,
            level,
            "Error: version.lower: ",
            "(page 1, object 3 0)",
        ),
        (
            &unit,
            "-dPDFX=3",
            "Error: version.lower: ",
            "(page 1) (object 3 0)",
        ),
        (&deep, level, "Warning: version.changed: ", "(object 5 0)"),
        (
            &deep,
            "-dPDFX=3",
            "Warning: version.changed: ",
            "(object 5 0)",
        ),
    ] {
        write(&d, input);
        let ran = pdfwrite(&d, &[key]);
        let line = ran.err.lines().find(|line| line.starts_with(code));
        assert!(
            line.is_some_and(|l| l.ends_with(place)),
            "{key}: {}",
            ran.err
        );
    }
}

/// The page turn and `-dHaveTransparency=false` go by the pages of the mended tree: `/Count` is
/// wrong, an item of `/Kids` is no page, the second page is a stream object. Catches a step before
/// the mend: a page that is a stream left lying or left transparent.
#[test]
fn turn_and_flattening_on_a_mended_page_tree() {
    let d = dir("s394-mended");
    let page = "/Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Contents 5 0 R /Resources << \
                /Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
                /ExtGState << /A << /ca 0.5 >> >> >>";
    let input = ifpdf_cos::testing::document(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 7 /Kids [3 0 R 12 4 0 R] >>".to_vec(),
        format!("<< {page} >>").into_bytes(),
        stream(page, b"x"),
        stream(
            "",
            b"BT /H 4 Tf 0 1 -1 0 10 2 Tm (abc) Tj ET /A gs 0 g 10 0 5 5 re f",
        ),
    ]);
    write(&d, &input);
    let r = pdfwrite(&d, &["-dAutoRotatePages=/PageByPage"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let doc = open(&output(&d));
    let turns: Vec<_> = (1..=doc.page_count())
        .map(|n| doc.page(n).expect("page").expect("reads").rotate())
        .collect();
    assert_eq!(turns, [90, 90], "{}", r.err);
    let r = pdfwrite(&d, &[FLATTEN, "-r72"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let out = output(&d);
    assert_eq!(open(&out).page_count(), 2, "{}", r.err);
    let sides: Vec<_> = rasters(&out).iter().map(|i| (i.0, i.1)).collect();
    assert_eq!(sides, [(20, 20), (20, 20)], "{}", r.err);
}

/// The subtypes of the annotations of page 1.
fn annotations(doc: &Document) -> Vec<String> {
    let page = doc.page(1).expect("page").expect("page");
    let annotations = page.annotations().expect("/Annots").value;
    let name =
        |a: &ifpdf_model::Annotation| String::from_utf8_lossy(a.subtype.as_bytes()).into_owned();
    annotations.iter().map(name).collect()
}

/// A transparent highlight, object `at`, printed or not; its appearance is object `at` + 1.
fn highlight(at: u32, flags: u32) -> [Vec<u8>; 2] {
    [
        format!(
            "<< /Type /Annot /Subtype /Highlight /Rect [2 2 8 8] /QuadPoints [2 8 8 8 2 2 8 2] \
             /F {flags} /AP << /N {} 0 R >> >>",
            at + 1
        )
        .into_bytes(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [2 2 8 8] /Resources << /ExtGState << /M << \
             /BM /Multiply >> >> >>",
            b"/M gs 1 1 0 rg 2 2 6 6 re f",
        ),
    ]
}

/// A text field, object `at`, and its appearance, object `at` + 1.
fn field(at: u32) -> [Vec<u8>; 2] {
    [
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [10 10 18 18] /F 4 \
             /DA (/Helv 6 Tf 0 g) /AP << /N {} 0 R >> >>",
            at + 1
        )
        .into_bytes(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Resources << >>",
            b"0 0 8 8 re f",
        ),
    ]
}

/// A level below 1.4 makes the image of a transparent page before the image keys, as
/// `-dHaveTransparency=false`, and draws its printed annotations into it; an opaque page keeps its
/// annotations. Catches the image made after the steps that must see it, a verdict without the
/// views the engine draws, and the way taken by a file it is not for: one without a transparent
/// page, or a conversion that leaves objects as written.
#[test]
fn lowered_page_as_flattened() {
    let d = dir("s421-lowered");
    let level = "-dCompatibilityLevel=1.3";
    let [mark, view] = highlight(5, 4);
    let [widget, widget_view] = field(7);
    let input = synth(
        "q 20 0 0 20 0 0 cm /I Do Q",
        "/XObject << /I 9 0 R >>",
        "/Annots [5 0 R 7 0 R]",
        "/AcroForm << /Fields [7 0 R] /NeedAppearances true >>",
        &[
            mark,
            view,
            widget,
            widget_view,
            stream(
                "/Type /XObject /Subtype /Image /Width 3 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace /DeviceRGB",
                &[200, 100, 50, 0, 0, 0, 10, 20, 30],
            ),
        ],
    );
    let half = [
        level,
        "-r72",
        "-dDownsampleColorImages=true",
        "-dColorImageResolution=36",
    ];
    for strategy in [&[][..], &[CMYK]] {
        let out = converted(&d, &input, &[&half[..], strategy].concat());
        let sides: Vec<_> = rasters(&out).iter().map(|i| (i.0, i.1)).collect();
        assert_eq!(sides, [(10, 10)], "{strategy:?}");
        let doc = open(&out);
        assert!(doc.catalog().get(b"AcroForm").is_none(), "{strategy:?}");
        assert_eq!(annotations(&doc), [""; 0], "{strategy:?}");
    }
    // The view the engine draws for an annotation without `/AP` counts.
    let square = annotated(
        "<< /Type /Annot /Subtype /Square /Rect [2 2 9 9] /F 4 /IC [0 0 1] /CA 0.5 >>",
        "",
    );
    let out = converted(&d, &square, &[level, "-r72"]);
    assert_eq!(rasters(&out).len(), 1);
    assert_eq!(annotations(&open(&out)), [""; 0]);
    // Not the way of these two: no transparent page, a conversion that keeps what it cannot convert.
    let [mark, view] = highlight(5, 0);
    let opaque = synth(SOLID, "", "/Annots [5 0 R]", "", &[mark, view]);
    let out = converted(&d, &opaque, &[level, "-r72"]);
    assert_eq!(rasters(&out).len(), 0);
    assert_eq!(annotations(&open(&out)), ["Highlight"]);
    let keep = [level, "-r72", CMYK, "-difPDFKeepUnconverted=true"];
    let out = converted(&d, &two_pages(""), &keep);
    assert_eq!(rasters(&out).len(), 1);
}

/// `-r` of two values and `-dOverrideICC=true` reach a flattened page as one line each, on the ways
/// that learn of the page from different reports, and a file without such a page has no line; so
/// does the output profile of a kind of marks. Catches a silent loss and noise.
#[test]
fn two_resolutions() {
    let d = dir("s421-resolutions");
    let input = two_pages(&format!("{} {}", intent("GTS_PDFX"), intent("GTS_PDFA1")));
    let line = "Warning: switch.ignored: ";
    let run = |input: &[u8], keys: &[&str]| -> (Vec<u8>, Vec<String>) {
        write(&d, input);
        let r = pdfwrite(&d, keys);
        assert_eq!(r.code, 0, "{keys:?}: {}", r.err);
        let lines = r.err.lines().filter_map(|l| l.strip_prefix(line));
        (output(&d), lines.map(str::to_owned).collect())
    };
    let level = "-dCompatibilityLevel=1.3";
    for way in [level, "-dPDFX=3", "-dPDFA=1"] {
        let (out, lines) = run(&input, &[way, "-r36x72"]);
        let sides: Vec<_> = rasters(&out).iter().map(|i| (i.0, i.1)).collect();
        assert_eq!(sides, [(20, 20)], "{way}");
        let [text] = &lines[..] else {
            panic!("{way}: {lines:?}");
        };
        assert!(
            text.starts_with("-r36x72: ") && text.contains(" 72 "),
            "{text}"
        );
    }
    let (_, lines) = run(&input, &["-dPDFX=3", "-r72", "-dOverrideICC=true"]);
    assert!(
        matches!(&lines[..], [text] if text.starts_with("-dOverrideICC=true: ")),
        "{lines:?}"
    );
    let own = "-sVectorICCProfile={pso}";
    let (_, lines) = run(&input, &["-dPDFX=3", "-r72", own]);
    assert!(
        matches!(&lines[..], [text] if text.starts_with("-sVectorICCProfile=")),
        "{lines:?}"
    );
    for (key, start) in [("-r36x72", "-r36x72"), (own, "-sVectorICCProfile=")] {
        let r = pdfwrite(&d, &["-dPDFX=3", key, "-difPDFStrict"]);
        assert_eq!(r.code, 1, "{}", r.err);
        let start = format!("Error: switch.ignored: {start}");
        assert!(r.err.contains(&start), "{}", r.err);
    }
    // The annotation is dropped, and the count of the conversion to PDF/A-1 has it.
    let [mark, view] = highlight(6, 0);
    let opaque = synth(
        "0.5 g 0 0 9 9 re f",
        "",
        "/Annots [6 0 R]",
        &format!(
            "/OutputIntents [{}]",
            intent("GTS_PDFA1").replace("5 0 R", "8 0 R")
        ),
        &[b"null".to_vec(), mark, view, stream("/N 4", &bytes_of(PSO))],
    );
    for way in [level, "-dPDFA=1"] {
        let (out, lines) = run(&opaque, &[way, "-r36x72"]);
        assert_eq!((rasters(&out).len(), lines), (0, Vec::new()), "{way}");
    }
}

/// PDF/X-3 and PDF/A-1 draw the printed annotations of a transparent page into its image and tell
/// of the field that left the form; a page that is an image under PDF/A-1 for its group alone keeps
/// them. Catches the refusal of a transparent annotation, a warning lost in `ifpdf-pdfa`, a form
/// lost for the sake of a group, annotations drawn before told as removed or kept.
#[test]
fn annotations_of_a_condition() {
    let d = dir("s421-condition");
    let intents = format!(
        "/OutputIntents [{} {}]",
        intent("GTS_PDFX"),
        intent("GTS_PDFA1")
    );
    let profile = || stream("/N 4", &bytes_of(PSO));
    let [mark, view] = highlight(6, 4);
    let [widget, widget_view] = field(8);
    // A type PDF/A-1 forbids, printed or not, with the appearance of the field.
    let movie = |flags: u32| {
        let rest = "/Rect [0 10 8 18] /Movie << /F (a) >> /AP << /N 9 0 R >>";
        format!("<< /Type /Annot /Subtype /Movie /F {flags} {rest} >>").into_bytes()
    };
    let marked = |list: &str| {
        synth(
            "0.5 g 0 0 9 9 re f",
            "",
            &format!("/Annots [6 0 R 8 0 R {list}]"),
            &format!("{intents} /AcroForm << /Fields [8 0 R] >>"),
            &[
                profile(),
                mark.clone(),
                view.clone(),
                widget.clone(),
                widget_view.clone(),
                movie(4),
                movie(0),
            ],
        )
    };
    let input = marked("10 0 R");
    let [widget, widget_view] = field(6);
    let mut claimed = synth(
        "/A gs 0.5 g 0 0 9 9 re f",
        "/ExtGState << /A 8 0 R >>",
        "/Annots [6 0 R] /TrimBox [0 0 20 20]",
        &format!("{intents} /AcroForm << /Fields [6 0 R] >>"),
        &[
            profile(),
            widget,
            widget_view,
            b"<< /ca 0.5 >>".to_vec(),
            b"<< /GTS_PDFXVersion (PDF/X-3:2003) /Title (t) /Trapped /False \
              /CreationDate (D:20200101000000Z) /ModDate (D:20200101000000Z) >>"
                .to_vec(),
        ],
    );
    let root = b"/Root 1 0 R";
    let at = claimed.windows(root.len()).rposition(|w| w == root);
    let at = at.expect("trailer");
    claimed.splice(at..at + root.len(), *b"/Root 1 0 R /Info 9 0 R");
    for (input, keys) in [
        (&input, &["-dPDFX=3"][..]),
        (&claimed, &["-dPDFX=3", "-dPDFACompatibilityPolicy=1"]),
        (&claimed, &["-dPDFX=3"]),
        (&input, &["-dPDFA=1"]),
    ] {
        write(&d, input);
        let r = pdfwrite(&d, &[keys, &["-r72"]].concat());
        assert_eq!(r.code, 0, "{keys:?}: {}", r.err);
        assert!(
            r.err.contains("Warning: flatten.form: "),
            "{keys:?}: {}",
            r.err
        );
        for told in ["pdfx.removed", "pdfx.annot.outside", "pdfa1:6.5.2-1"] {
            assert!(!r.err.contains(told), "{keys:?}: {}", r.err);
        }
        let out = output(&d);
        assert_eq!(rasters(&out).len(), 1, "{keys:?}");
        let doc = open(&out);
        assert_eq!(annotations(&doc), [""; 0], "{keys:?}");
        assert!(doc.catalog().get(b"AcroForm").is_none(), "{keys:?}");
    }
    // Alone on the page, transparent only by the view the engine draws or by the key.
    let mark = "/Rect [2 2 8 8] /QuadPoints [2 8 8 8 2 2 8 2] /C [1 1 0]";
    for annotation in [
        format!("/Subtype /Highlight {mark}"),
        "/Subtype /Square /Rect [2 2 8 8] /IC [0 0 1] /BM /Multiply".to_owned(),
    ] {
        let annotation = format!("<< /Type /Annot /F 4 {annotation} >>").into_bytes();
        let input = synth(
            "0.5 g 0 0 9 9 re f",
            "",
            "/Annots [6 0 R]",
            &intents,
            &[profile(), annotation],
        );
        for way in ["-dPDFX=3", "-dPDFA=1"] {
            let out = converted(&d, &input, &[way, "-r72"]);
            let images = rasters(&out);
            let [(20, 20, _, data)] = &images[..] else {
                panic!("{way}: no image of the page");
            };
            // Row 15 from the top is 4.5 pt from the bottom: in the annotation, beside it.
            let at = |x: usize| &data[(15 * 20 + x) * 4..][..4];
            assert_ne!(at(4), at(0), "{way}");
            assert_eq!(annotations(&open(&out)), [""; 0], "{way}");
        }
    }
    write(&d, &marked("10 0 R 11 0 R"));
    let r = pdfwrite(&d, &["-dPDFA=1", "-r72"]);
    assert_eq!(annotations(&open(&output(&d))), ["Movie"]);
    let told = "pdfa1:6.5.2-1: 1 kept; first: annotation type 'Movie'";
    assert!(r.err.contains(told), "{}", r.err);
    let [widget, widget_view] = field(6);
    let grouped = synth(
        "0.5 g 0 0 9 9 re f",
        "",
        "/Annots [6 0 R] /Group << /S /Transparency /CS /DeviceCMYK >>",
        &format!("{intents} /AcroForm << /Fields [6 0 R] >>"),
        &[profile(), widget, widget_view],
    );
    let out = converted(&d, &grouped, &["-dPDFA=1", "-r72"]);
    assert_eq!(rasters(&out).len(), 1);
    let doc = open(&out);
    assert_eq!(annotations(&doc), ["Widget"]);
    assert!(doc.catalog().get(b"AcroForm").is_some());
}

/// DeviceRGB, which is converted.
const RED: &str = "1 0 0 rg 0 0 10 10 re f";
const LINEAR: &str = "ifpdf-transform/tests/data/s152_cmyk_linear.icc";

/// An intent with the profile of object `profile`.
fn intent_of(subtype: &str, profile: u32) -> String {
    intent(subtype).replace("5 0 R", &format!("{profile} 0 R"))
}

/// The profiles of the output intents of the catalog and of page 1, `None` without the key; an
/// intent without a profile is empty.
fn intents(doc: &Document) -> [Option<Vec<Vec<u8>>>; 2] {
    let page = doc.page(1).expect("page").expect("page");
    let catalog = doc.output_intents().expect("intents").value;
    let own = doc.page_output_intents(&page).expect("intents").value;
    let profile = |id: Option<ObjId>| {
        let Some(id) = id else { return Vec::new() };
        let parsed = doc.get(id).expect("profile").expect("profile");
        let Body::Stream(s) = &parsed.body else {
            panic!("a profile is not a stream");
        };
        decoded(doc, s)
    };
    [
        (doc.catalog().get(b"OutputIntents"), catalog),
        (page.dict().get(b"OutputIntents"), own),
    ]
    .map(|(key, list)| key.map(|_| list.iter().map(|intent| profile(intent.profile)).collect()))
}

/// The lines of stderr, one per text of `want`, each with its text; what `-dPDFX` mended aside.
fn told(name: &str, err: &str, want: &[&str]) {
    let lines: Vec<&str> = err
        .lines()
        .filter(|l| !l.starts_with("Warning: pdfx.fixed: "))
        .collect();
    assert_eq!(lines.len(), want.len(), "{name}: {err}");
    for (line, want) in lines.iter().zip(want) {
        assert!(line.contains(want), "{name}: no {want:?} in {line}");
    }
}

/// What stays of the output intents and the claims where the destination is the profile P of
/// `-sOutputICCProfile`. Only the intents with P stay, on a page too; a page for another condition
/// takes them all away.
#[test]
fn intents_with_the_destination_stay() {
    let d = dir("s1427-intents");
    let p = bytes_of(PSO);
    let other = ifpdf_render::Profiles::default().bytes().output.to_vec();
    let srgb = ifpdf_render::Profiles::default().bytes().rgb.to_vec();
    let of = |list: &[String], claim: Claim| Claim {
        intents: list.to_vec(),
        ..claim.and(Claim::dates())
    };
    let (own, foreign) = (intent("GTS_PDFX"), intent_of("GTS_PDFX", 8));
    let bare = "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) >>".to_owned();
    let pages = |list: &str| format!("/OutputIntents [{list}]");
    let both = pages(&format!("{foreign} {own}"));
    let one = || Some(vec![p.clone()]);
    type Row<'a> = (
        &'a str,
        Claim,
        String,
        (&'a str, &'a [u8]),
        [Option<Vec<Vec<u8>>>; 2],
        &'a [&'a str],
        &'a [&'a str],
    );
    let rows: [Row<'_>; 4] = [
        (
            "two PDF/X intents",
            of(&[foreign.clone(), own.clone()], Claim::x4()),
            String::new(),
            ("/N 4", &other),
            [one(), None],
            &["PDF/X-4"],
            &[],
        ),
        (
            "PDF/A of sRGB",
            of(
                &[intent_of("GTS_PDFA1", 8), own.clone()],
                Claim::x4().and(Claim::a2b()),
            ),
            String::new(),
            ("/N 3", &srgb),
            [one(), None],
            &["PDF/X-4"],
            &["Warning: conform.dropped: {in}: claim PDF/A-2b is dropped: "],
        ),
        (
            "the page too",
            of(&[bare, own.clone()], Claim::default()),
            both,
            ("/N 4", &other),
            [one(), one()],
            &[],
            &[],
        ),
        (
            "a page for another condition",
            of(&[own], Claim::default()),
            pages(&foreign),
            ("/N 4", &other),
            [None, None],
            &[],
            &["Warning: pdf.output_intent: {in}: page 1: its output intent names another profile"],
        ),
    ];
    for (name, claim, page, (keys, profile), want, claims, lines) in rows {
        write(&d, &claim.on(RED, "", &page, &p, &[stream(keys, profile)]));
        let r = pdfwrite(&d, &[CMYK, "-sOutputICCProfile={pso}"]);
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        // As `pdfwrite` names it, on Windows too.
        let input = format!("{}/in.pdf", d.display());
        let lines: Vec<String> = lines.iter().map(|l| l.replace("{in}", &input)).collect();
        told(
            name,
            &r.err,
            &lines.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let out = open(&output(&d));
        assert!(intents(&out) == want, "{name}: the intents");
        assert_eq!(parts(&out), claims, "{name}");
    }
}

/// Under `%d` the files of one input go different ways. Page 1 has an output intent of its own for
/// another CMYK profile, so its file loses the claim; the file of page 2 has it, with the output
/// intent. Each file is the output of `-sPageList` of its page.
#[test]
fn claims_of_each_file_of_an_input_are_its_own() {
    let d = dir("s1430-claims");
    let pso = bytes_of(PSO);
    let other = ifpdf_render::Profiles::default().bytes().output.to_vec();
    let own = format!("/OutputIntents [{}]", intent_of("GTS_PDFX", 8));
    let claim = Claim::x4().and(Claim::dates());
    let one = claim.on(
        "1 0 0 rg 0 0 10 10 re f",
        "",
        &own,
        &pso,
        &[stream("/N 4", &other)],
    );
    let mut doc = open(&one);
    let (mut page, _, _) = doc.page_dict(1).expect("page").expect("page");
    page.remove(b"OutputIntents");
    let node = page.get(b"Parent").and_then(Object::as_ref_id);
    doc.batch(|batch| {
        let second = batch.add(ifpdf_model::Put::Object(Object::Dict(page)))?;
        batch.edit(node.expect("a node"), |put| {
            if let ifpdf_model::Put::Object(Object::Dict(node)) = put {
                let Some(Object::Array(mut kids)) = node.remove(b"Kids") else {
                    panic!("/Kids");
                };
                kids.push(Object::Ref(second));
                node.insert(ifpdf_model::Name::new("Kids"), Object::Array(kids));
                node.insert(ifpdf_model::Name::new("Count"), Object::Int(2));
            }
            Ok(())
        })
    })
    .expect("a second page");
    let two = doc
        .save(&ifpdf_model::SaveOptions::default())
        .expect("saved");
    write(&d, &two.bytes);
    let r = pdfwrite(&d, &[CMYK, "-o", "{d}/page%d.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let read = |name: &str| std::fs::read(d.join(name)).expect("output");
    let files = [read("page1.pdf"), read("page2.pdf")];
    assert_eq!(parts(&open(&files[0])), [""; 0]);
    assert_eq!(parts(&open(&files[1])), ["PDF/X-4"]);
    assert!(intents(&open(&files[1])) == [Some(vec![pso]), None]);
    for (n, file) in (1..).zip(&files) {
        let list = format!("-sPageList={n}");
        let r = pdfwrite(&d, &[CMYK, &list]);
        assert_eq!(r.code, 0, "{}", r.err);
        assert!(output(&d) == *file, "page {n}");
    }
}

/// The marks of an output intent with the profile file `path`. In a PostScript string `\` escapes, so
/// a path of Windows is written with `/`.
fn mark(path: &str) -> String {
    let path = path.replace('\\', "/");
    format!(
        "[ /_objdef {{icc}} /type /stream /OBJ pdfmark [ {{icc}} << /N 4 >> /PUT pdfmark \
         [ {{icc}} ({path}) (r) file /PUT pdfmark \
         [ {{Catalog}} << /OutputIntents [ << /Type /OutputIntent /S /GTS_PDFX \
         /OutputConditionIdentifier (Own) /DestOutputProfile {{icc}} >> ] >> /PUT pdfmark"
    )
}

/// The destination, the output intent, the claim and the lines of `=CMYK` for each way the
/// condition is given. The page is that of the direct `run` with that destination.
#[test]
fn destination_of_the_file() {
    let d = dir("s1427-destination");
    let builtin = ifpdf_render::Profiles::default().bytes().output.to_vec();
    let pso = bytes_of(PSO);
    // The class of an output profile (ICC.1:2022, 7.2.5: bytes 12 to 15).
    let mut wide = bytes_of(WIDE);
    wide[12..16].copy_from_slice(b"prtr");
    // `-dPDFX=4` needs `/Trapped` for its claim.
    let dates = || Claim::dates().and(Claim::info_only("/Trapped /False"));
    let x4 = || Claim::x4().and(dates());
    let mut unclaimed = x4();
    unclaimed.xmp = dates().xmp;
    let mut x6 = x4();
    x6.xmp[0] = x6.xmp[0].replace("PDF/X-4", "PDF/X-6");
    let red = |claim: &Claim, profile: &[u8]| claim.on(RED, "", "", profile, &[]);
    let main = red(&x4(), &pso);
    std::fs::write(d.join("first.pdf"), &main).expect("input");
    std::fs::write(d.join("def.ps"), format!("%!\n{}\n", mark(&repo(PSO)))).expect("definition");

    let clean = |content: &str, resources: &str| synth(content, resources, "", "", &[]);
    let to = |profile: &[u8]| {
        let profile: Arc<[u8]> = Arc::from(profile);
        target(Model::Cmyk, |t| {
            t.sources.cmyk = Arc::clone(&profile);
            t.destination = profile;
        })
    };
    let by = |profile: &[u8]| page(&direct(&clean(RED, ""), to(profile)));
    let (own, plain) = (by(&pso), by(&builtin));
    assert_ne!(own, plain);
    let mut from_file = to(&builtin);
    from_file.sources.rgb = Arc::from(wide.as_slice());
    let from_file = page(&direct(&clean(RED, ""), from_file));
    assert_ne!(from_file, plain);
    // Black by the PSO profile, white by the built-in one.
    let light = "BT /F1 8 Tf 0.06 0 0.06 0 k 2 2 Td (A) Tj ET 1 0 0 rg 0 0 5 5 re f";
    let font = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let black = |profile: &[u8]| {
        let mut plan = Plan::default();
        let t = to(profile);
        plan.black = Some(ifpdf_transform::BlackPaint {
            text: true,
            vector: false,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources: Arc::new(ifpdf_color::Profiles::new(
                t.sources.gray.clone(),
                t.sources.rgb.clone(),
                t.sources.cmyk.clone(),
                Arc::from(pso.as_slice()),
            )),
        });
        plan.colors = Some(to(&pso));
        let mut doc = open(&clean(light, font));
        ifpdf_transform::run(&mut doc, &plan, &Limits::default()).expect("run");
        page(&doc.save(&SaveOptions::default()).expect("save").bytes)
    };
    assert_ne!(black(&pso), black(&builtin));

    let taken = "Warning: pdf.by_standard: {d}/in.pdf: ISO 15930: ";
    let gone = "Warning: conform.dropped: {d}/in.pdf: claim PDF/X-4 dropped: colour conversion";
    let permit = ["--permit-file-read={pso}", "--permit-file-read={iso}"];
    let put = mark(&repo("ifpdf-color/profiles/ISOcoated_v2_bas.ICC"));
    let claims: &[&str] = &["PDF/X-4"];
    type Row<'a> = (
        &'a str,
        &'a [&'a str],
        Vec<u8>,
        &'a (Vec<String>, String, String),
        Option<&'a [u8]>,
        &'a [&'a str],
        &'a [&'a str],
    );
    let no_intent = red(&dates(), &pso);
    let black_page = black(&pso);
    let linear = by(&bytes_of(LINEAR));
    let rows: [Row<'_>; 14] = [
        (
            "none",
            &[],
            main.clone(),
            &own,
            Some(&pso),
            claims,
            &[taken],
        ),
        (
            "the same profile by its key",
            &["-sOutputICCProfile={pso}"],
            main.clone(),
            &own,
            Some(&pso),
            claims,
            &[],
        ),
        (
            "another profile",
            &["-sOutputICCProfile={linear}"],
            main.clone(),
            &linear,
            None,
            &[],
            &[gone],
        ),
        (
            "=false",
            &["-dUsePDFX3Profile=false"],
            main.clone(),
            &plain,
            None,
            &[],
            &[gone],
        ),
        (
            "the key, no claim",
            &["-dUsePDFX3Profile"],
            red(&unclaimed, &pso),
            &own,
            Some(&pso),
            &[],
            &[],
        ),
        (
            "no claim",
            &[],
            red(&unclaimed, &pso),
            &plain,
            None,
            &[],
            &[],
        ),
        (
            "no claim, the built-in profile",
            &[],
            red(&unclaimed, &builtin),
            &plain,
            Some(&builtin),
            &[],
            &[],
        ),
        (
            "an RGB condition",
            &[],
            red(&x4(), &wide),
            &from_file,
            None,
            &[],
            &[taken, gone],
        ),
        (
            "a definition",
            &["-dPDFX=4", permit[0], "{d}/def.ps"],
            no_intent,
            &own,
            Some(&pso),
            claims,
            &["Warning: pdf.by_standard: {d}/in.pdf: ISO 32000-2, 14.11.5: "],
        ),
        (
            "-c with the built-in profile",
            &[permit[1], "-c", &put, "-f"],
            main.clone(),
            &plain,
            Some(&builtin),
            &[],
            &[gone],
        ),
        (
            "-dPDFX=4",
            &["-dPDFX=4"],
            main.clone(),
            &own,
            Some(&pso),
            claims,
            &[taken],
        ),
        (
            "PDF/X-6",
            &[],
            red(&x6, &pso),
            &own,
            Some(&pso),
            &[],
            &[
                taken,
                "Warning: conform.dropped: {d}/in.pdf: claim PDF/X \"PDF/X-6\" dropped: the engine \
                 does not know",
            ],
        ),
        (
            "two inputs",
            &["{d}/first.pdf"],
            red(&x4(), &builtin),
            &own,
            None,
            &[],
            &[
                "Warning: pdf.by_standard: {d}/first.pdf: ISO 15930: ",
                "Warning: pdf.output_intent: {d}/in.pdf: page 1: ",
                "Warning: conform.dropped: {d}/first.pdf: claim PDF/X-4 dropped: ",
            ],
        ),
        (
            "-dBlackText",
            &["-dBlackText"],
            x4().on(light, font, "", &pso, &[]),
            &black_page,
            Some(&pso),
            claims,
            &[taken],
        ),
    ];
    let here = |text: &str| text.replace("{d}", d.to_str().expect("UTF-8 path"));
    let args = |more: &[&str]| -> Vec<String> {
        let paths = |a: &&str| {
            a.replace("{linear}", &repo(LINEAR))
                .replace("{iso}", &repo("ifpdf-color/profiles/ISOcoated_v2_bas.ICC"))
        };
        std::iter::once(&CMYK).chain(more).map(paths).collect()
    };
    for (name, more, input, want, kept, claims, lines) in rows {
        write(&d, &input);
        let args = args(more);
        let r = pdfwrite(&d, &args.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        let lines: Vec<String> = lines.iter().map(|l| here(l)).collect();
        told(
            name,
            &r.err,
            &lines.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let out = output(&d);
        assert_eq!(&page(&out), want, "{name}");
        let doc = open(&out);
        let kept = kept.map(|profile| vec![profile.to_vec()]);
        assert!(intents(&doc) == [kept, None], "{name}: the intents");
        assert_eq!(parts(&doc), claims, "{name}");
        if name == "two inputs" {
            let page = doc.page(2).expect("page 2").expect("page 2");
            let two: Vec<String> = operators(&doc, OpTarget::Page(&page))
                .expect("operators")
                .iter()
                .map(|op| op.operands.iter().map(show).collect::<Vec<_>>().join(" "))
                .collect();
            let one: Vec<String> = want.0.iter().map(|op| operands(op)).collect();
            assert_eq!(two, one, "{name}: page 2");
        }
    }

    // With `%d` each input gives the condition of its own files, not the first one alone.
    write(&d, &main);
    std::fs::write(d.join("other.pdf"), red(&x4(), &builtin)).expect("input");
    let r = pdfwrite(&d, &[CMYK, "-o", "{d}/page%d.pdf", "{d}/other.pdf"]);
    assert_eq!(r.code, 0, "%d: {}", r.err);
    for (file, want, profile) in [("page1.pdf", &plain, &builtin), ("page2.pdf", &own, &pso)] {
        let out = std::fs::read(d.join(file)).expect("output");
        assert_eq!(&page(&out), want, "%d: {file}");
        let kept = Some(vec![profile.clone()]);
        assert!(
            intents(&open(&out)) == [kept, None],
            "%d: {file}: the intents"
        );
    }

    // The flattening takes the same destination.
    let shade = "/ExtGState << /A << /ca 0.5 >> >>";
    let input = x4().on("/A gs 1 0 0 rg 0 0 10 10 re f", shade, "", &pso, &[]);
    let raster = |key: &[&str]| {
        write(&d, &input);
        let r = pdfwrite(&d, &[&[CMYK, FLATTEN, "-r72"], key].concat());
        assert_eq!(r.code, 0, "{key:?}: {}", r.err);
        (rasters(&output(&d)), r.err)
    };
    let (flat, err) = raster(&[]);
    assert_eq!(flat.len(), 1);
    assert_eq!(flat, raster(&["-sOutputICCProfile={pso}"]).0);
    assert_ne!(flat, raster(&["-dUsePDFX3Profile=false"]).0);
    told("flattened", &err, &[&here(taken)]);
}

/// An operator of [`ops`] without its name.
fn operands(op: &str) -> String {
    op.rsplit_once(' ')
        .map_or("", |(operands, _)| operands)
        .to_owned()
}

/// A profile with the class of an output profile (ICC.1:2022, 7.2.5: bytes 12 to 15).
fn prtr(rel: &str) -> Vec<u8> {
    let mut profile = bytes_of(rel);
    profile[12..16].copy_from_slice(b"prtr");
    profile
}

/// `{d}` is the test folder, `{linear}` a profile of the repository.
///
fn placed(d: &Path, text: &str) -> String {
    text.replace("{d}", d.to_str().expect("UTF-8 path"))
        .replace("{linear}", &repo(LINEAR))
}

/// At `=RGB` and `=Gray` the condition of a PDF/X file is the source of its colours, never the
/// destination, and the first page gives it for the whole output. The page is that of the direct
/// `run` with the sources named.
#[test]
fn sources_of_the_file_at_rgb_and_gray() {
    const RGB: &str = "-sColorConversionStrategy=RGB";
    const GRAY: &str = "-sColorConversionStrategy=Gray";
    let d = dir("s1440-sources");
    let content = "0.1 0.2 0.3 0.4 k 0 0 10 10 re f 1 0 0 rg 10 0 10 10 re f";
    let (linear, pso, wide) = (bytes_of(LINEAR), bytes_of(PSO), prtr(WIDE));
    let x4 = |profile: &[u8]| Claim::x4().on(content, "", "", profile, &[]);
    let clean = synth(content, "", "", "", &[]);
    let by = |model: Model, edit: &dyn Fn(&mut ColorTarget)| {
        page(&direct(&clean, target(model, |t| edit(t))))
    };
    let own = by(Model::Rgb, &|t| t.sources.cmyk = linear.as_slice().into());
    let plain = by(Model::Rgb, &|_| {});
    assert_ne!(own, plain);
    let to_wide = by(Model::Rgb, &|t| {
        t.sources.cmyk = linear.as_slice().into();
        t.destination = bytes_of(WIDE).into();
    });
    let by_key = by(Model::Rgb, &|t| t.sources.cmyk = pso.as_slice().into());
    let gray = by(Model::Gray, &|t| t.sources.rgb = wide.as_slice().into());
    assert_ne!(gray, by(Model::Gray, &|_| {}));

    let first = x4(&linear);
    std::fs::write(d.join("first.pdf"), &first).expect("input");
    let definition = mark(&repo(WIDE)).replace("/N 4", "/N 3");
    std::fs::write(d.join("def.ps"), format!("%!\n{definition}\n")).expect("definition");
    let taken = "Warning: pdf.by_standard: {d}/in.pdf: ISO 15930: a PDF/X file goes through ";
    let gone = "Warning: conform.dropped: {d}/in.pdf: claim PDF/X-4 dropped: colour conversion";
    let of_first = [taken, gone].map(|line| line.replace("in.pdf", "first.pdf"));
    let other = "Warning: pdf.output_intent: {d}/in.pdf: page 1: its output intent is not used: ";
    type Row<'a> = (
        &'a str,
        &'a [&'a str],
        Vec<u8>,
        &'a (Vec<String>, String, String),
        &'a [&'a str],
    );
    let rows: [Row<'_>; 10] = [
        ("=RGB", &[RGB], first.clone(), &own, &[taken, gone]),
        (
            "=false",
            &[RGB, "-dUsePDFX3Profile=false"],
            first.clone(),
            &plain,
            &[gone],
        ),
        (
            "a destination by its key",
            &[RGB, "-sOutputICCProfile={wide}"],
            first.clone(),
            &to_wide,
            &[taken, gone],
        ),
        (
            "a source by its key",
            &[RGB, "-sDefaultCMYKProfile={pso}"],
            first.clone(),
            &by_key,
            &[gone],
        ),
        (
            "a definition with an RGB intent",
            &[RGB, "--permit-file-read={wide}", "{d}/def.ps"],
            first,
            &own,
            &[taken, gone],
        ),
        (
            "=Gray, an RGB condition",
            &[GRAY],
            x4(&wide),
            &gray,
            &[taken, gone],
        ),
        ("=RGB, an RGB condition", &[RGB], x4(&wide), &plain, &[gone]),
        (
            "two conditions",
            &[RGB, "{d}/first.pdf"],
            x4(&pso),
            &own,
            &[&of_first[0], other, &of_first[1]],
        ),
        (
            "a second input with an RGB condition",
            &[RGB, "{d}/first.pdf"],
            x4(&wide),
            &own,
            &[&of_first[0], &of_first[1]],
        ),
        (
            "a second input without one",
            &[RGB, "{d}/first.pdf"],
            clean.clone(),
            &own,
            &[&of_first[0], &of_first[1]],
        ),
    ];
    for (name, args, input, want, lines) in rows {
        write(&d, &input);
        let r = pdfwrite(&d, args);
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        let lines: Vec<String> = lines.iter().map(|l| placed(&d, l)).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        told(name, &r.err, &lines);
        let out = output(&d);
        assert_eq!(&page(&out), want, "{name}");
        if args.contains(&"{d}/first.pdf") {
            assert_eq!(ops_of(&out, 2), want.0, "{name}: page 2");
        }
    }
}

/// The black keys judge by the set of the file or of a definition, without a conversion and at
/// `=RGB`. The text is white by the built-in profiles and black by [`LINEAR`]; without a conversion
/// no colour goes anywhere, and the output intent and the claim stay.
#[test]
fn black_keys_judge_by_the_set_of_the_file() {
    let d = dir("s1440-black");
    let light = "BT /F1 8 Tf 0.06 0 0.06 0 k 2 2 Td (A) Tj ET 1 0 0 rg 0 0 5 5 re f";
    let font = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let linear = bytes_of(LINEAR);
    let builtin = ifpdf_render::Profiles::default().bytes().output.to_vec();
    let x4 = |profile: &[u8]| {
        Claim::x4()
            .and(Claim::dates())
            .on(light, font, "", profile, &[])
    };
    let by = |cmyk: Option<&[u8]>, conversion: Option<ColorTarget>| {
        let mut sources = target(Model::Cmyk, |_| {});
        if let Some(cmyk) = cmyk {
            sources.sources.cmyk = cmyk.into();
        }
        let Sources { gray, rgb, cmyk } = sources.sources;
        let mut plan = Plan::default();
        plan.black = Some(ifpdf_transform::BlackPaint {
            text: true,
            vector: false,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources: Arc::new(ifpdf_color::Profiles::new(
                gray,
                rgb,
                cmyk,
                sources.destination,
            )),
        });
        plan.colors = conversion;
        let mut doc = open(&synth(light, font, "", "", &[]));
        ifpdf_transform::run(&mut doc, &plan, &Limits::default()).expect("run");
        page(&doc.save(&SaveOptions::default()).expect("save").bytes)
    };
    let (black, white) = (by(Some(&linear), None), by(None, None));
    assert_ne!(black, white);
    let converted = by(
        Some(&linear),
        Some(target(Model::Rgb, |t| {
            t.sources.cmyk = linear.as_slice().into();
        })),
    );
    std::fs::write(d.join("def.ps"), format!("%!\n{}\n", mark(&repo(LINEAR)))).expect("definition");
    let judge =
        "Warning: pdf.by_standard: {d}/in.pdf: ISO 15930: the black keys judge a PDF/X file by ";
    let defined =
        "Warning: pdf.by_standard: {d}/in.pdf: ISO 32000-2, 14.11.5: the black keys judge by ";
    let permit = placed(&d, "--permit-file-read={linear}");
    let claim: &[&str] = &["PDF/X-4"];
    type Row<'a> = (
        &'a str,
        &'a [&'a str],
        Vec<u8>,
        &'a (Vec<String>, String, String),
        Option<&'a [u8]>,
        &'a [&'a str],
        &'a [&'a str],
    );
    let rows: [Row<'_>; 4] = [
        (
            "the file",
            &[],
            x4(&linear),
            &black,
            Some(&linear),
            claim,
            &[judge],
        ),
        (
            "=false",
            &["-dUsePDFX3Profile=false"],
            x4(&linear),
            &white,
            Some(&linear),
            claim,
            &[],
        ),
        (
            "=RGB",
            &["-sColorConversionStrategy=RGB"],
            x4(&linear),
            &converted,
            None,
            &[],
            &[
                "Warning: pdf.by_standard: {d}/in.pdf: ISO 15930: a PDF/X file goes through ",
                "Warning: conform.dropped: {d}/in.pdf: claim PDF/X-4 dropped: colour conversion",
            ],
        ),
        (
            "a definition beside the condition of the file",
            &[&permit, "{d}/def.ps"],
            x4(&builtin),
            &black,
            Some(&linear),
            &[],
            &[
                defined,
                "Warning: conform.dropped: {d}/in.pdf: claim PDF/X-4 is dropped: the edit breaks ",
            ],
        ),
    ];
    for (name, more, input, want, kept, claims, lines) in rows {
        write(&d, &input);
        let r = pdfwrite(&d, &[&["-dBlackText"], more].concat());
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        let lines: Vec<String> = lines.iter().map(|l| placed(&d, l)).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        told(name, &r.err, &lines);
        let out = output(&d);
        assert_eq!(&page(&out), want, "{name}");
        let doc = open(&out);
        assert_eq!(parts(&doc), claims, "{name}");
        let kept = kept.map(|profile| vec![profile.to_vec()]);
        assert!(intents(&doc) == [kept, None], "{name}: the intents");
    }
}

/// A join of files for different print conditions, without a conversion, has neither the output
/// intent of the first file nor its claim; the numbers of the pages stay. Where nothing false is
/// said, both stay. The flattening goes to the intent that was there.
#[test]
fn a_join_for_two_conditions_states_none() {
    const PAGE: &str = "0.1 0.2 0.3 0.4 k 0 0 10 10 re f";
    let d = dir("s1440-join");
    let (linear, pso) = (bytes_of(LINEAR), bytes_of(PSO));
    let x4 = || Claim::x4().and(Claim::dates());
    let of = |claim: &Claim, profile: &[u8]| claim.on(PAGE, "", "", profile, &[]);
    let clean = synth("0 0 1 0 k 5 5 5 5 re f", "", "", "", &[]);
    let mut archive = x4();
    archive.intents = vec![intent("GTS_PDFA1")];
    archive.xmp = Claim::dates().xmp;
    let mut x6 = x4();
    x6.xmp[0] = x6.xmp[0].replace("PDF/X-4", "PDF/X-6");
    let own = format!("/OutputIntents [{}]", intent_of("GTS_PDFX", 8));
    let own = x6.on(PAGE, "", &own, &linear, &[stream("/N 4", &pso)]);
    let (first, second) = (of(&x4(), &linear), of(&x4(), &pso));
    std::fs::write(d.join("def.ps"), format!("%!\n{}\n", mark(&repo(PSO)))).expect("definition");

    let another = "Warning: pdf.output_intent: {d}/in.pdf: page 1: its output intent names another \
                   print condition than that of {d}/first.pdf; the output has no output intent";
    let gone = "Warning: conform.dropped: {d}/first.pdf: claim PDF/X-4 dropped: the joined pages were \
                made for different print conditions";
    let claim: &[&str] = &["PDF/X-4"];
    let permit = "--permit-file-read={pso}";
    type Row<'a> = (
        &'a str,
        &'a [&'a str],
        [&'a [u8]; 2],
        Option<&'a [u8]>,
        &'a [&'a str],
        &'a [&'a str],
    );
    let archive = of(&archive, &linear);
    let paged = of(&x6, &linear);
    let rows: [Row<'_>; 5] = [
        ("two", &[], [&first, &second], None, &[], &[another, gone]),
        (
            "the second states nothing",
            &[],
            [&first, &clean],
            Some(&linear),
            claim,
            &[],
        ),
        (
            "the first states nothing",
            &[],
            [&archive, &second],
            Some(&linear),
            &[],
            &[],
        ),
        (
            "a definition",
            &[permit, "{d}/def.ps"],
            [&first, &second],
            Some(&pso),
            claim,
            &[],
        ),
        (
            "a page that speaks for itself",
            &[],
            [&paged, &own],
            Some(&linear),
            &[],
            &[],
        ),
    ];
    let join = |inputs: [&[u8]; 2], args: &[&str]| {
        std::fs::write(d.join("first.pdf"), inputs[0]).expect("input");
        write(&d, inputs[1]);
        pdfwrite(&d, &[args, &["{d}/first.pdf"]].concat())
    };
    for (name, args, inputs, kept, claims, lines) in rows {
        let r = join(inputs, args);
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        let lines: Vec<String> = lines.iter().map(|l| placed(&d, l)).collect();
        told(
            name,
            &r.err,
            &lines.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let out = output(&d);
        for (number, input) in (1..).zip(inputs) {
            assert_eq!(ops_of(&out, number), ops(input), "{name}: page {number}");
        }
        let doc = open(&out);
        assert_eq!(parts(&doc), claims, "{name}");
        let [catalog, _] = intents(&doc);
        assert!(
            catalog == kept.map(|profile| vec![profile.to_vec()]),
            "{name}: the intents"
        );
        if inputs[1] == own {
            assert!(xmp_text(&doc).contains("PDF/X-6"), "{name}");
            let page = doc.page(2).expect("page").expect("page");
            let list = doc.page_output_intents(&page).expect("intents").value;
            assert_eq!(list.len(), 1, "{name}: the list of the page");
        }
    }

    // With `%d` no output has pages of two inputs.
    let r = join([&first, &second], &["-o", "{d}/page%d.pdf"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    for (file, profile) in [("page1.pdf", &linear), ("page2.pdf", &pso)] {
        let doc = open(&std::fs::read(d.join(file)).expect("output"));
        assert_eq!(parts(&doc), claim, "{file}");
        assert!(
            intents(&doc)[0] == Some(vec![profile.clone()]),
            "{file}: the intents"
        );
    }

    // Each way that flattens finds the profile it would find in the catalog.
    let shade = "/ExtGState << /A << /ca 0.5 >> >>";
    let clear = |claim: &Claim| claim.on("/A gs 1 0 0 rg 0 0 10 10 re f", shade, "", &linear, &[]);
    let clear_first = clear(&x4());
    let r = join([&clear_first, &second], &[FLATTEN, "-r72"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let joined = rasters(&output(&d));
    let alone = rasters(&converted(&d, &clear_first, &[FLATTEN, "-r72"]));
    assert_eq!(alone[0].2, "/DeviceCMYK");
    assert!(joined == alone, "the raster of the first file alone");

    let r = join([&clear_first, &second], &["-dPDFX=3", "-r72"]);
    assert_eq!(r.code, 0, "-dPDFX=3: {}", r.err);
    let out = output(&d);
    assert_eq!(rasters(&out).len(), 1, "-dPDFX=3");
    assert_eq!(parts(&open(&out)), [""; 0], "-dPDFX=3");

    let mut both = x4();
    both.intents.push(intent("GTS_PDFA1"));
    for (claim, images) in [(&x4(), 0), (&both, 1)] {
        let r = join([&clear(claim), &second], &["-dPDFA=1", "-r72"]);
        assert_eq!(r.code, 0, "-dPDFA=1: {}", r.err);
        assert_eq!(rasters(&output(&d)).len(), images, "-dPDFA=1: {}", r.err);
    }

    // No false claim under a target that asks for a conforming file or none; the line says why.
    let r = join(
        [&of(&both, &linear), &second],
        &["-dPDFA=2", "-dPDFACompatibilityPolicy=1"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    let at = |text: &str| {
        r.err
            .find(text)
            .unwrap_or_else(|| panic!("no {text:?}: {}", r.err))
    };
    assert!(at(&placed(&d, another)) < at("Error: pdfa.cannot_conform: "));
}

/// A definition whose output intent names another profile than the one the colours went to is told,
/// and the intent is written as asked.
#[test]
fn a_definition_that_misses_the_colours_is_told() {
    let d = dir("s1440-definition");
    write(&d, &synth(RED, "", "", "", &[]));
    let of_rgb = mark(&repo(WIDE)).replace("/N 4", "/N 3");
    for (name, marks) in [("cmyk.ps", mark(&repo(LINEAR))), ("rgb.ps", of_rgb)] {
        std::fs::write(d.join(name), format!("%!\n{marks}\n")).expect("definition");
    }
    let permit = placed(&d, "--permit-file-read={linear}");
    let same = placed(&d, "-sOutputICCProfile={linear}");
    let srgb = format!(
        "-sOutputICCProfile={}",
        repo("ifpdf-color/profiles/sRGB.icc")
    );
    let line = "Warning: pdf.output_intent: {d}/in.pdf: the output intent of the definition names \
                another profile than the one the colours went to";
    let line = placed(&d, line);
    let rows: [(&str, &str, &[&str], bool); 7] = [
        ("cmyk.ps", "CMYK", &["-sOutputICCProfile={pso}"], true),
        ("cmyk.ps", "CMYK", &[&same], false),
        ("cmyk.ps", "CMYK", &["-dUsePDFX3Profile=false"], true),
        ("cmyk.ps", "RGB", &[], true),
        ("cmyk.ps", "Gray", &[], false),
        ("rgb.ps", "CMYK", &[], true),
        ("rgb.ps", "RGB", &[&srgb], true),
    ];
    for (file, model, keys, misses) in rows {
        let strategy = format!("-sColorConversionStrategy={model}");
        let definition = format!("{{d}}/{file}");
        let more = [
            &strategy,
            &permit,
            "--permit-file-read={wide}",
            definition.as_str(),
        ];
        let r = pdfwrite(&d, &[keys, &more].concat());
        let name = format!("{file} {model} {keys:?}");
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        told(&name, &r.err, &vec![line.as_str(); usize::from(misses)]);
        let profile = match file {
            "cmyk.ps" => bytes_of(LINEAR),
            _ => bytes_of(WIDE),
        };
        let kept = intents(&open(&output(&d)));
        assert!(kept == [Some(vec![profile]), None], "{name}: the intents");
    }
}
